# M-012 external_change

← FNC-028、FNC-005、FNC-014、SCR-001、SCR-010、SCR-011、IF-002、IF-009、FR-049〜051、FR-069、BRL-004、BRL-005、EX-017〜019、ASM-064、ASM-109、ADR-010 ／ → [M-010 tabs](M-010_tabs.md)、[M-011 workspace](M-011_workspace.md)、[M-009 fileio](M-009_fileio.md)、[M-027 win32_fswatch](M-027_win32_fswatch.md)

## 1. 概要
IF-002 の変更通知と保存前の再確認（ASM-109）から、タブで開いているファイルの外部変更を判定し、BRL-005 の決定表に従ってタブの状態を遷移させる（再読み込み・競合・ディスク上に無し）。変更かどうかは通知ではなく、更新日時・サイズの基準値との比較で決める（仮置き I-09）。監視対象（ワークスペースと、ワークスペース外のファイルの親フォルダ）の登録も管理する。

## 2. パッケージ/配置
- **Package**: `ulide-core`
- **File**: `crates/core/src/external_change.rs`

## 3. 依存関係
- `tabs`（M-010）：タブの検索（パス）、状態遷移の適用
- `fileio`（M-009）：再読み込み（BRL-001 による判定を含む）
- `platform::FsOps::stat`：更新日時・サイズの取得（IF-009 §3.4）
- `platform::FsWatch`：ワークスペース外のファイルの親フォルダの監視の追加・削除（IF-002 §3）

## 4. 公開メソッド/関数定義
### 4.1 `on_fs_changed(changes, tabs, fs) -> Vec<Effect>`

実装では `StatTabs` を Io レーンへ渡し、結果を純関数 `decide` に渡す。保持時の `ack` を比較し、再読み込み開始後の編集は Undo ID とバッファの版で検知する（A-006・A-013・A-015）。
#### 概要
`Notify::FsChanged`（150 ms でまとめた通知：仮置き I-09）を受け、開いているタブへの影響を決める。フォルダ構成の変化は M-011 に渡す（BRL-005 C4）。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| changes | `&[FsChange]` | 〇 | パスと種類（Added／Removed／Modified／Renamed{from,to}／Overflow） |
| tabs | `&mut Tabs` | 〇 | 開いているタブ |
| fs | `&dyn FsOps` | 〇 | 状態の取得 |
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Vec<Effect>` | `Reload(tab)`（ワーカーで再読み込み）、`ShowConflict(tab)`、`MarkMissing(tab)`、`Notify(I-001)` |
#### 処理フロー
1. 通知のパスに一致するタブを探す（大文字小文字を区別しない比較）。`Overflow` なら全タブを対象にする（IF-002 §5）。
2. 対象タブごとに `fs.stat(path)` を取り、BRL-005 を判定する：

| 条件 | 判定 | 結果 |
| -- | -- | -- |
| 存在しない（Removed、Renamed の from 側、stat が NotFound） | C3 | `MarkMissing`：状態を「ディスク上に無し」（FR-051）。タブのパスは変えない |
| 存在し、更新日時・サイズが基準値と同じ | 変更なし | 何もしない（自分の保存による通知を含む） |
| 存在し、基準値と違う、タブが保存済み | C1 | `Reload`：ワーカーで読み込み、成功したら内容・基準値を置き換え、Undo 履歴を消して I-001（FR-049）。カーソルは行・列を保持（SCR-001 §4.6） |
| 存在し、基準値と違う、タブが未保存 | C2 | `ShowConflict`：状態を「競合」（SCR-010）。内容もディスクも変えない（FR-050） |
| 存在し、基準値と違う、タブが競合中 | C2（継続） | 何もしない（バーは 1 つ：SCR-010） |
| 「ディスク上に無し」のタブのパスに再び作成された | 復帰 | 保存済みなら C1 と同じく再読み込み、未保存なら競合（仮置き M-26: 削除後に同じパスへ外部で作り直された場合も、内容の食い違いを利用者に選ばせる） |

3. 読み取り専用のタブは保存済みと同じ扱い（C1：再読み込み）。
4. 自動再読み込みで BRL-001 により開けなくなった場合（UTF-8 でない・50 MB 超・読めない）は、タブの内容を変えずに E-101〜103 を表示し、状態は保存済みのまま基準値だけを更新する（仮置き M-27: 開けない内容でタブを置き換えず、同じ通知でエラーを繰り返さない）。

### 4.2 `check_before_save(tab, fs) -> SaveCheck`
#### 概要
保存の直前に呼ぶ（ASM-109、SCR-011 の起動条件）。
#### 処理フロー
1. タブに「次の保存で上書き確認」の印（`conflict.keep` で付与）があれば `NeedConfirm`。
2. タブのパスを `fs.stat`。存在しなければ `Proceed`（元のパスに作成：FR-051、SCR-011 §4）。
3. 更新日時・サイズが基準値と違えば `NeedConfirm`（SCR-011）。同じなら `Proceed`。
4. 新規タブ・別名保存の保存先（SCR-009 で確認済み）は呼ばない。

### 4.3 `conflict_keep(tab) / conflict_reload(tab) -> Effect`
- `keep`：状態を「未保存」に戻し、`confirm_on_next_save = true`（02 §7.3）。
- `reload`：`Reload` を出す。成功したら保存済み・Undo 履歴と退避内容を破棄（M-014 `remove_entry`）。開けない場合は E-101〜103 を表示して競合のまま（SCR-010 §4）。

### 4.4 `update_watch_targets(workspace_root, tabs, watch)`

監視対象は参照数ではなく「望む集合」との差だけを登録・解除する。除外先に開いたタブがある場合は親フォルダを個別に監視する（R-06・A-003）。
タブの追加・削除・パス変更のたびに呼ぶ。ワークスペース外のタブのパスの親フォルダを集め、参照数で `FsWatch::watch(dir, recursive=false, filter)`／`FsWatch::unwatch(id)` を呼ぶ（参照数 0→1 で watch、1→0 で unwatch）（IF-002 §3）。

## 5. 内部構造
```rust
pub struct Baseline { mtime: FileTime, size: u64 }      // タブが最後にディスクと一致した時点（M-010 の Tab が保持）
pub enum FsChange { Added(PathBuf), Removed(PathBuf), Modified(PathBuf),
                    Renamed { from: PathBuf, to: PathBuf }, Overflow }
pub enum Effect { Reload(TabId), ShowConflict(TabId), MarkMissing(TabId), Info(MessageId) }
pub enum SaveCheck { Proceed, NeedConfirm }
struct WatchRefs { dirs: Vec<(PathBuf, u32)> }            // 親フォルダと参照数
```

## 6. エラーハンドリング
- `stat` が NotFound 以外で失敗（PermissionDenied 等）：変更なしとして扱い、次の通知・保存前の再確認に任せる（誤って競合・再読み込みにしない）。WARN を記録。
- 再読み込みの失敗：上記 4.1 の 4。
- 監視の追加失敗：W-201（IF-002 §4）。保存前の再確認は続ける（RSK-103）。
