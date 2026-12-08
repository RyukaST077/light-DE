# M-010 tabs

← FNC-012、FNC-013、FNC-014、FNC-022、FNC-028、FR-015、FR-020、FR-030、FR-031、FR-033、FR-038、FR-049〜051、BRL-004、BRL-005、BRL-006、EX-012、EX-019、EX-035、SCR-001（タブバー・ステータスバー）、SCR-008、SCR-010、SCR-011、SCR-017、02 §7.3 ／ 仮置き S-04、S-16 ／ → [M-006 editor](M-006_editor.md)、[M-008 syntax](M-008_syntax.md)、[M-009 fileio](M-009_fileio.md)、[M-012 external_change](M-012_external_change.md)、[M-014 recovery](M-014_recovery.md)、[M-016 close_flow](M-016_close_flow.md)

## 1. 概要
ウィンドウ内のタブの一覧と、タブごとの状態（BRL-004：保存済み／未保存／競合／ディスク上に存在しない／読み取り専用）を管理する。新規タブの採番（「無題-n」）、同じファイルの重複タブの防止（FR-030）、表示名の重複時の親フォルダ併記（仮置き S-16）、保存結果の反映、状態の表示用の値（タブの記号・ステータスバー）を提供する。

## 2. パッケージ/配置
- **Package**：`ulide-core`
- **File**：`crates/core/src/tabs.rs`

## 3. 依存関係 (Dependencies)
- `editor::EditorState`（M-006）、`syntax::Highlighter`（M-008）
- `fileio::{Loaded, Baseline, plan_save, SaveDecision}`（M-009）
- `ulide_platform::paths_equal`（M-020）：パスの比較（大文字小文字を区別しない `CompareStringOrdinal` 相当：08 共通 §2.4）

## 4. 公開メソッド/関数定義
### 4.1 Tabs::new_untitled
#### 概要
新規タブ（`file.new`、起動時の「無題-1」）を作る（FR-015）。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| eol | `Eol` | 〇 | 設定の新規ファイルの改行（FR-037） |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `TabId` | 追加したタブ（アクティブにする）。表示名は「無題-n」、n はウィンドウ内の連番（1 から増やすだけで再利用しない） |

- 単位 #20 の注記（specs/020-terminal-window）：`Tabs::empty()` を足す。タブが 0 個（`active` なし、連番は 1 から）で、「無題-1」を作らない。ターミナル専用のウィンドウ（M-002 §4.6）がエディタのタブを持たないために使う。起動時の「無題-1」を作る `Tabs::with_startup` は変えない。

### 4.2 Tabs::find_by_path / Tabs::open_loaded
#### 概要
`find_by_path(path)`：`path` または開いた時の最終パス（`final_path`）が一致するタブを返す（FR-030）。`open_loaded(path, Loaded)`：読み込み結果からタブを作る。アクティブなタブが「無題-1」で未編集（`revision==0` かつ一度も編集されていない）なら、それを閉じて置き換える（仮置き S-04）。
#### 処理フロー/ロジック
1. 状態：`read_only` なら読み取り専用、そうでなければ保存済み（02 §7.3）。
2. `Highlighter::for_path(path)`（M-008）。
3. 新しいタブを、アクティブなタブの右隣に挿入してアクティブにする（仮置き M-23: 一般的なエディタの挙動。関連するファイルが近くに並ぶ）。
4. 表示名を付け直す（§4.6）。

- 実装の注記：「一度も編集されていない」は `Tab.ever_edited` の 1 つの印で判定する。編集して Undo で戻した「無題-1」は置き換えない（S-04）。表示名は `display_names()` が付け、同名が複数あるときは「name — 親フォルダ名」、親がドライブ直下なら「C:」にする（S-16）。（単位 #4 で実装：specs/004-tab-management data-model §1・R-01）

### 4.3 Tabs::on_edited
#### 概要
編集（M-006 の `changed`）の後に呼ぶ。保存済み → 未保存。退避の予約は呼び出し側（M-002）が M-014 の `on_edit` を呼ぶ。

### 4.4 Tabs::save_plan / Tabs::on_saved
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| id | `TabId` | 〇 | |
| target | `SaveTarget` | 〇（save_plan） | M-009 |
| result | `Result<Baseline, CoreError>`、`saved_rev`、`path` | 〇（on_saved） | 保存結果、保存時の `revision`、保存したパス |
#### 処理フロー/ロジック（on_saved）
1. 失敗：状態を変えない（未保存のまま：BRL-003）。`Conflict` の場合は呼び出し側が SCR-011 を出す。
2. 成功：基準値を更新。`saved_rev == buffer.revision` なら保存済みへ（違えば保存中に編集されたので未保存のまま）。`confirm_on_next_save` の印を消す。「ディスク上に無し」も保存済みへ（FR-051）。
3. 別名保存：パスを新しいパスに置き換え、読み取り専用を解除（02 §7.3）、表示名を付け直し、拡張子が変わったら `Highlighter` を作り直す。元のパスの監視の参照を外し、新しいパスを登録する（M-012 経由で M-027）。

### 4.5 状態遷移（BRL-004）
| 関数 | 遷移 |
| -- | -- |
| `on_edited` | 保存済み → 未保存 |
| `on_saved(Ok)` | 未保存／競合後の未保存／ディスク上に無し → 保存済み |
| `mark_conflict` | 未保存 → 競合（M-012、BRL-005 C2） |
| `keep_mine` | 競合 → 未保存、`confirm_on_next_save = true`（SCR-010 保持） |
| `reload(Loaded)` | 競合・保存済み → 保存済み（内容を置き換え、Undo を `clear`、退避の削除は呼び出し側） |
| `mark_missing` | 保存済み／未保存／競合 → ディスク上に無し（BRL-005 C3。編集内容と未保存の有無は保つ） |
| `close` | 任意 → 削除（確認の要否は §4.7） |

- 読み取り専用は他の状態と独立したフラグとして持つ（読み取り専用のタブが外部変更で再読み込みされても読み取り専用のまま。再読み込み時に属性を判定し直す）。

### 4.6 Tabs::display
#### 概要
タブバー・ステータスバー・タイトルバー用の表示値を返す（SCR-001 §2.2、§5）。
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `TabDisplay` | `name`（重複時は「ファイル名 — 親フォルダ名」：仮置き S-16）、`dirty_mark`（未保存・競合で `●`）、`read_only`、`conflict`（`⚠`）、`missing`（`[ディスク上に無し]`）、`tooltip`（フルパス） |

### 4.7 Tabs::needs_close_confirm
#### 概要
閉じる・終了の確認（SCR-005、SCR-008）の対象かを返す（BRL-006）。未保存・競合のタブは `true`。「ディスク上に無し」のタブも、保存済みの内容であっても `true` とする（仮置き M-22: ディスク上の元のファイルが無いため、閉じるとその内容の唯一の写しが失われる）。
- 単位 #9 では `Tab.missing` が `true` のタブを、保存済みでも閉じる確認の対象にする（A-005）。

### 4.8 Tabs::close / next / prev / activate
- `close(id)`：削除し、右隣（無ければ左隣）をアクティブにする。0 個になれば空状態（07 共通 §3.5）。
- `next`／`prev`：並び順で端を折り返す（仮置き S-05）。
- `activate(id)`：前のタブの Undo を `seal`、IME を確定済みであること（呼び出し側：仮置き I-22）。

### 4.9 Tabs::on_path_renamed
IDE 内の名前変更（M-011）・別名保存でパスが変わったとき、`old` と一致する（配下を含む）タブの `path`・`final_path` を `new` に置き換え、表示名を更新し、監視対象の付け替えを M-012 `update_watch_targets` に依頼する。
- 単位 #9 では `on_path_renamed` が変更したタブの ID を返す。呼び出し側がタブ表示を更新し、拡張子によって言語が変わる場合は構文ハイライトを切り替える（R-08、A-012）。

## 5. 内部構造 (Struct/Member)

`Tab` は `conflict`、`confirm_on_next_save`、`ack` を持つ。保存・再読み込みが成功すると解除する。再読み込みでは Undo を初期化し、古い検索・描画結果を再適用しないようバッファの版を進める。
```rust
pub struct Tabs {
    order: Vec<TabId>,               // タブバーの並び順
    tabs: HashMap<TabId, Tab>,
    active: Option<TabId>,
    next_id: u32,                    // tab_id（TBL-002 の tab_id）
    next_untitled: u32,              // 無題-n の n
}

pub struct Tab {
    pub id: TabId,
    pub path: Option<PathBuf>,       // None = 新規タブ
    pub final_path: Option<PathBuf>, // リンク解決後のパス（重複判定用）
    pub untitled_no: Option<u32>,
    pub editor: EditorState,         // M-006（read_only を含む）
    pub highlighter: Highlighter,    // M-008
    pub state: TabState,
    pub baseline: Option<Baseline>,  // 最後にディスクと一致した時点（ASM-109）
    pub confirm_on_next_save: bool,  // 競合で「保持」した後（M-012）
    pub snapshot_deadline: Option<Instant>, // 退避の期限＝最後の編集 + 5 秒（M-014、TBL-003 §4）
    pub dirty_since_snapshot: bool,  // 前回の退避以降に変更あり（M-014）
    pub discard_on_exit: bool,       // 「保存せずに終了」を選んだ（M-016）
    pub saved_rev: u64,              // 保存済みとみなす revision
    pub view: ViewState,             // スクロール位置等（タブごとに保持）
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TabState { Saved, Modified, Conflict, Missing }
```

- 実装の注記（単位 #3）：`saved_rev`（revision）は `saved_state`（Undo の `state_id`：M-005 §5）に置き換える。未保存の判定は、保存時の `saved_state` と現在の `state_id` の比較で行う（R-10）。
- 実装の注記（単位 #3）：タブ一覧（`Tabs`）が入る前は、1 つの文書だけを持つ単一文書の段階で動く（A-001）。
- 実装の注記：`Tabs` は `order + HashMap` ではなく `Vec<Tab>`（並び順そのもの）＋ `active: Option<TabId>` ＋ `next_id` ＋ `untitled`（無題-n の連番）で持つ。探索は線形（タブ数が少ないため：R-01）。`Tab` に `ever_edited: bool`（S-04）と `view: TabView { top_line, scroll_x }`（`ViewState` の代わり）を持つ。（単位 #4 で実装：specs/004-tab-management data-model §1）

- 単位 #9 の `Tab.missing` は削除後、ディスク上に存在しないタブに立てる。タブには［ディスク上に無し］と取り消し線を表示し、保存成功時や同じパスへの再作成時に解除する（FR-018、A-011、A-013）。

## 6. エラーハンドリング
- 存在しない `TabId`：何もしない（ワーカーの結果がタブを閉じた後に届いた場合）。
- 保存の失敗：状態を変えず、エラーは呼び出し側（M-002）が E-104 として表示する。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（`saved_rev` → `saved_state`、単一文書の段階 A-001） | — |
| 1.2 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：`Tabs::empty()`（タブ 0 個の並び）を注記（§4.1 の後） | PO（2026-12-08、specs/020 の承認） |
