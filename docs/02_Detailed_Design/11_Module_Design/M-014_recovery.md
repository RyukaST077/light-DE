# M-014 recovery

← FNC-001、FNC-003、FNC-006、FNC-007、BAT-002、SCR-001、SCR-007、IF-009、TBL-002、TBL-003、FR-006〜008、BRL-007、EX-002、EX-006、SC-004、ADR-011、ASM-108、NFR-011 ／ → [M-009 fileio](M-009_fileio.md)、[M-010 tabs](M-010_tabs.md)、[M-016 close_flow](M-016_close_flow.md)、[M-028 win32_fs](M-028_win32_fs.md)、[M-025 win32_dialogs](M-025_win32_dialogs.md)

## 1. 概要
未保存タブの退避（BAT-002：最後の編集から 5 秒後）、退避内容の削除、起動時の異常終了の検出と復元（SCR-007）を行う。自プロセスの退避フォルダ `recovery\<instance_id>\` とロックファイルを管理する（TBL-002、TBL-003、ADR-011）。

## 2. パッケージ/配置
- **Package**: `ulide-core`
- **File**: `crates/core/src/recovery.rs`（目録の読み書きは `recovery/manifest.rs`）

## 3. 依存関係
- `platform::FsOps`：フォルダ作成、ロックの取得（共有なしで開く）、列挙、読み込み、削除（M-028）
- `platform::Window::set_timer`／`kill_timer`（M-020、実装 M-021。すべて 1 回だけ動くタイマー）
- `platform::FsOps::create_lock`／`try_claim_lock`（M-020）：自フォルダのロックの作成、他フォルダのロックの確保（TBL-002 §4）
- `fileio::write_atomic`（M-009）、`toml`（目録）
- `tabs`（M-010）：タブの状態、`dirty_since_snapshot`

## 4. 公開メソッド/関数定義
### 4.1 `Recovery::init(fs, data_dir, instance_id) -> Recovery`
起動時（FNC-001）に呼ぶ。`recovery\<instance_id>\` を作り、`lock` を `CREATE_NEW`・共有なしで開いて保持し、`pid=<PID> started=<UTC>` を書く（TBL-002 §2.1）。失敗したら退避を無効（`enabled=false`）にし、W-101 を通知して起動を続ける（TBL-002 §4）。

### 4.2 `on_edited(tab, now)`
#### 概要
未保存タブの内容が変わるたびに UI スレッドから呼ぶ（BRL-007 1）。
#### 処理フロー
1. `tab.snapshot_deadline = now + 5 秒`、`tab.dirty_since_snapshot = true`。
2. 全タブの期限の最小値にワンショットタイマーを設定し直す（`Window::set_timer(TIMER_SNAPSHOT, delay)`）。

### 4.3 `on_timer(tabs, now) -> Vec<SnapshotJob>`
1. 期限を過ぎ、`dirty_since_snapshot` の未保存タブを選ぶ。
2. タブごとに rope の複製（O(1)：ADR-006）、`revision`、メタ情報（元のパス・表示名・BOM・改行の集計・新規か・読み取り専用・基準値）を取り、ジョブにする。
3. まだ期限前のタブがあれば次の期限でタイマーを設定、無ければタイマーを止める（NFR-004）。
4. 目録のエントリが 1,000 件に達している場合は、新しいタブの退避をしないで W-102（TBL-002 §2.2）。

### 4.4 `write_snapshot(job, fs) -> Result<SnapshotDone, CoreError>`（ワーカー）
1. rope をバイト列にし、FNV-1a 64 を計算する。
2. `tab-<tab_id>.bin` を原子的置換で書く（TBL-003）。
3. 目録を「メモリ上の目録の写し＋このエントリ」で作り直し、原子的置換で書く（順序：内容 → 目録：TBL-002 §4）。目録の写しは UI スレッドの `Recovery.manifest` からジョブに入れ、書き込みはワーカー 1 本に順に流す（仮置き M-29: 2 本のワーカーが同時に目録を書いて古い内容で上書きするのを防ぐため、退避と目録の書き込みは常にワーカー 0 に送る）。
4. UI で結果を受けたら、`revision` が変わっていなければ `dirty_since_snapshot = false`。W-104 を表示中なら消す。

### 4.5 `remove_entry(tab_id) -> Job`
保存成功・「保存せずに閉じる／終了」・競合の再読み込みで呼ぶ（BRL-007 3）。目録からエントリを除いて書き → `tab-<id>.bin` を削除（TBL-002 §4）。

### 4.6 `shutdown_clean()`
正常終了（FNC-003）の最後に、`lock` を閉じて自フォルダごと削除する。

### 4.7 `scan(fs, data_dir, own_id) -> Job<ScanResult>`
#### 概要
起動後、初回描画の後にワーカーで行う（ASM-108）。
#### 処理フロー
1. `recovery\` 直下の自分以外のフォルダごとに、`lock` を共有なしで開く：
   - `ERROR_SHARING_VIOLATION` → 実行中のウィンドウ。対象外（SC-004、AC-011）。
   - 開けた、または `lock` が無い（無ければ作って開く）→ 異常終了したウィンドウ。ハンドルを保持して確保する（他のウィンドウの対象から外す：SCR-007 §4）。
2. `manifest.toml` を検証する：1 MiB 以下、TOML として解釈できる、`instance_id` がフォルダ名と一致。各エントリの `tab-<id>.bin` の存在・`byte_len`・`fnv1a64` を確認し、一致しないものは除いて件数を数える（W-103。ファイルは消さない）。
3. 有効なエントリが 0 件で、検証失敗も無いフォルダは削除する。
4. 有効なエントリを `saved_at` の古い順に並べ、`Notify::RecoveryFound` で返す（0 件なら返さない）。

### 4.8 `restore(entry, tabs) -> Result<TabId, CoreError>` / `discard(entry)`
- `restore`（SCR-007「復元する」、仮置き D-10）：(1) 退避内容を読み、TBL-002 の属性（元のパス・BOM・改行の集計・新規か・読み取り専用・基準値）を持つ未保存のタブを作る。元のパスのタブが既にあれば、パスを持たない新規タブ「{表示名}（復元）」にする（仮置き S-42）。元のパスが存在しなければ「ディスク上に無し」 (2) 直ちに自フォルダへ退避（`write_snapshot`） (3) 成功したら元のエントリを削除（目録 → 内容）。(2) が失敗したら元のエントリを残し W-104（SCR-007 §5）。
- `discard`：元のエントリを削除。
- 全エントリの処理後、空になったフォルダを削除し、ロックのハンドルを閉じる。「後で確認する」（仮置き S-43）では処理せずハンドルを閉じる。

### 4.9 `snapshot_all_now(tabs, fs)`
OS のシャットダウン（`WM_QUERYENDSESSION`、仮置き S-29）で、未保存の全タブを UI スレッドで同期に退避する（期限を待たない）。

## 5. 内部構造
```rust
pub struct Recovery {
    enabled: bool,
    dir: PathBuf,                       // recovery\<instance_id>
    lock: Option<FileHandle>,           // 共有なしで保持
    manifest: Manifest,                 // メモリ上の目録（正本）
    failing: bool,                      // W-104 表示中
    claimed: Vec<ClaimedFolder>,        // 復元確認中の他フォルダ（lock を保持）
}
pub struct Manifest { instance_id: String, app_version: String, entries: Vec<SnapshotEntry> }
pub struct SnapshotEntry {
    tab_id: u32, byte_len: u64, fnv1a64: u64, original_path: Option<String>,
    display_name: String, bom: bool, lf_count: u64, crlf_count: u64,
    new_file: bool, read_only: bool, disk_mtime: Option<String>, disk_size: Option<u64>,
    saved_at: String,
}
const SNAPSHOT_DELAY: Duration = Duration::from_secs(5);
const MAX_ENTRIES: usize = 1000;
```

## 6. エラーハンドリング
- 退避の書き込み失敗（EX-006）：W-104、そのタブの期限を `now + 5 秒` にして再試行（仮置き M-12）。記録は TBL-004 の重複抑止で 1 回（TBL-003 §4）。編集は続けられる。
- ロック・フォルダの作成失敗：退避を無効にし W-101。
- 目録・退避内容の検証失敗：そのエントリを復元対象から外し W-103（ファイルは残す）。
- 他フォルダの削除失敗：WARN を記録し、次回起動時に再試行される（ロックが開けるため）。
