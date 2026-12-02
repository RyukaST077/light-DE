# Contract: タブ一覧・閉じる流れ・FileFlow の変更・タブバーの規則（表駆動テストの正）

SC-003・FR-018 の正。各表の 1 行を 1 ケース以上のテストにする。
テストの置き場所：`crates/core/src/tabs.rs`・`close_flow.rs` の `#[cfg(test)]`（`FakePaths`）、`crates/app/src/file_flow.rs` と `crates/app/src/controller.rs` の `#[cfg(test)]`（`FakeWindow`・`FakeWorkers`）、`crates/ui/src/shell/tabbar.rs` の `#[cfg(test)]`（`FakeShaper`）、`crates/ui/src/keymap.rs` の既存の表テスト。

## 1. 公開 API（ulide-core）

```rust
// tabs.rs（M-010。単位 #3 の Tab・UntitledCounter・TabDisplay に追加）
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)] pub struct TabId(pub u32);
#[derive(Clone, Copy, Default, PartialEq, Debug)] pub struct TabView { pub top_line: usize, pub scroll_x: f32 }
impl Tab { pub fn id(&self) -> TabId; pub fn needs_close_confirm(&self) -> bool; pub fn tooltip(&self) -> String; }
pub struct Tabs { /* data-model §2 */ }
impl Tabs {
    pub fn with_startup(new_eol: Eol) -> Tabs;                       // 「無題-1」1 つ（S-04）
    pub fn new_untitled(&mut self, new_eol: Eol) -> TabId;
    pub fn find_by_path(&self, p: &Path, paths: &dyn Paths) -> Option<TabId>;
    pub fn open_loaded(&mut self, path: PathBuf, l: Loaded) -> TabId;
    pub fn activate(&mut self, id: TabId) -> bool;
    pub fn next(&mut self) -> bool; pub fn prev(&mut self) -> bool;
    pub fn close(&mut self, id: TabId) -> Option<Tab>;
    pub fn on_edited(&mut self, id: TabId);
    pub fn get(&self, id: TabId) -> Option<&Tab>; pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab>;
    pub fn active(&self) -> Option<&Tab>; pub fn active_mut(&mut self) -> Option<&mut Tab>;
    pub fn active_id(&self) -> Option<TabId>; pub fn len(&self) -> usize; pub fn iter(&self) -> impl Iterator<Item=&Tab>;
    pub fn display_names(&self) -> Vec<String>;
}
// close_flow.rs（M-016 の部分集合）
pub enum Step { AskTabClose(TabId), SaveTab(TabId), CloseNow(TabId), Abort }
pub enum Answer { SaveAnd, DiscardAnd, Cancel, Saved { still_dirty: bool }, SaveFailed, SaveCancelled }
pub struct TabCloseFlow { /* data-model §4 */ }
impl TabCloseFlow { pub fn start(tab: TabId, needs_confirm: bool) -> (TabCloseFlow, Step);
                    pub fn on_answer(&mut self, a: Answer) -> Step; pub fn is_done(&self) -> bool; }
```

## 2. Tabs（`tabs.rs`）

表記：`[A* B C]` は並び順と、`*` がアクティブ。`u1` は起動時の「無題-1」（未編集）、`u1'` は一度編集した無題-1。

| # | 前提 | 操作 | 期待 | 根拠 |
| -- | -- | -- | -- | -- |
| T01 | `with_startup` | — | `[u1*]`、名前「無題-1」 | S-04 |
| T02 | `[u1*]` | `open_loaded(A)` | `[A*]`（置き換え、len 1） | S-04、FR-002 |
| T03 | `[u1'*]`（入力→Undo で空） | `open_loaded(A)` | `[u1' A*]` | Edge Cases |
| T04 | `[u1 A*]`（u1 は非アクティブ） | `open_loaded(B)` | `[u1 A B*]`（非アクティブの u1 は置き換えない） | M-010 §4.2 |
| T05 | `[A* B]` | `open_loaded(C)` | `[A C* B]`（右隣に挿入） | M-23 |
| T06 | `[A B*]` | `new_untitled` | `[A B 無題-2*]`。もう一度で「無題-3」 | FR-004 |
| T07 | `[]` | `new_untitled` | `[無題-n*]`（先頭） | FR-004 |
| T08 | `[A B 無題-2]` → 無題-2 を閉じる → `new_untitled` | — | 「無題-3」（番号を再利用しない） | M-010 §4.1 |
| T09 | `[A B C]`、A=`C:\w\a.txt` | `find_by_path("c:\W\A.TXT")` | `Some(A)` | FR-003 |
| T10 | A の `final_path`=`C:\real\a.txt`、`path`=リンク | `find_by_path("C:\real\a.txt")` | `Some(A)` | M-010 §4.2 |
| T11 | `[A B C*]` | `next` | `[A* B C]`（折り返し） | S-05 |
| T12 | `[A* B C]` | `prev` | `[A B C*]` | S-05 |
| T13 | `[A*]` | `next`／`prev` | false、変化なし | FR-005 |
| T14 | `[A B* C]` | `close(B)` | `[A C*]`（右隣） | FR-016 |
| T15 | `[A B C*]` | `close(C)` | `[A B*]`（左隣） | FR-016 |
| T16 | `[A* B C]` | `close(C)` | `[A* B]`（非アクティブを閉じても不変） | FR-016 |
| T17 | `[A*]` | `close(A)` | `[]`、`active()` None、戻り値 `Some(A)` | A-006 |
| T18 | `[A* B]` | `close(TabId(99))` | None、変化なし | M-010 §6 |
| T19 | `[A* B]`、A に未封印の Op | `activate(B)` | A の `undo` が seal 済み（次の入力が別の Op になる） | FR-006、M-010 §4.8 |
| T20 | `[A* B]` | `activate(A)` | false、seal しない | — |
| T21 | `x\main.rs`、`y\MAIN.rs`、`z\lib.rs`、無題-2 | `display_names` | `main.rs — x`、`MAIN.rs — y`、`lib.rs`、`無題-2` | S-16 |
| T22 | T21 から `y\MAIN.rs` を閉じる | `display_names` | `main.rs`、`lib.rs`、`無題-2` | S-16 |
| T23 | `C:\main.rs` と `D:\main.rs` | `display_names` | `main.rs — C:`、`main.rs — D:` | S-16 |
| T24 | 保存済み／未保存／読み取り専用（保存済み） | `needs_close_confirm` | false／true／false | BRL-006、FR-013 |
| T25 | 未保存のタブを Undo で保存時の版へ戻した | `needs_close_confirm` | false | 単位 #3 A-010 |
| T26 | パスあり | `tooltip` | フルパス。新規は「無題-n（未保存）」 | FR-020 |

## 3. TabCloseFlow（`close_flow.rs`：BRL-006 のタブの部分の決定表）

| # | 未保存 | 応答の列 | Step の列 | 根拠 |
| -- | -- | -- | -- | -- |
| C01 | N | — | `CloseNow` | BRL-006、AC-049 後半 |
| C02 | Y | `SaveAnd` → `Saved{false}` | `AskTabClose` → `SaveTab` → `CloseNow` | AC-049 (1) |
| C03 | Y | `DiscardAnd` | `AskTabClose` → `CloseNow` | AC-049 (2) |
| C04 | Y | `Cancel` | `AskTabClose` → `Abort` | AC-049 (3) |
| C05 | Y | `SaveAnd` → `SaveFailed` | … → `Abort` | EX-011 |
| C06 | Y | `SaveAnd` → `SaveCancelled` | … → `Abort` | S-21 |
| C07 | Y | `SaveAnd` → `Saved{true}` | … → `Abort` | Edge Cases（保存中の編集） |
| C08 | Y | `Saved{false}`（Asking 中に不正な入力） | `AskTabClose` → `Abort` | 防御 |
| C09 | — | Done の後に `Cancel` | `Abort`、`is_done` true のまま | 防御 |

## 4. FileFlow の変更（`file_flow.rs`。単位 #3 の F01〜F24 のうち置き換えに関わる行を次で置き換える）

単位 #3 の F01・F04〜F08・F10〜F12・F14・F15 は削除または下の行に置き換え、F02・F03・F09・F13・F16〜F24 は `TabId` を付けて残す。

| # | 前提 | 入力の列 | 期待（Effect） | 根拠 |
| -- | -- | -- | -- | -- |
| G01 | `[u1*]` | CmdOpen → Picked(p) → Loaded(ok) | ShowPick → SubmitLoad → OpenLoadedTab（確認なし） | S-04、FR-002 |
| G02 | `[A*]`（dirty） | CmdOpenPath(p) → Loaded(ok) | SubmitLoad → OpenLoadedTab（C-004 は出ない） | FR-025、A-001 |
| G03 | `[A* B]`、B のパス＝p | CmdOpenPath(P（大小文字違い）) | ActivateTab(B)。SubmitLoad しない | FR-003 |
| G04 | 読み込み中(req=1, p) | CmdOpenPath(q) | SubmitLoad(req=2)。CancelLoad は出ない。Loaded(1)・Loaded(2) の順に OpenLoadedTab ×2 | A-005 |
| G05 | 読み込み中(req=1, p) | CmdOpenPath(p) | 何もしない | A-005 |
| G06 | 読み込み中(p) | CmdNew | OpenNewTab（読み込みは続く） | FR-004 |
| G07 | 読み込み中(p)、その間に別経路で p のタブ X ができた | Loaded(ok, p) | ActivateTab(X)（新しいタブを作らない） | FR-003 |
| G08 | `[A* B]` | CmdSave(A) と CmdSave(B)（どちらも保存中） | SubmitSave(A) → SubmitSave(B)。Saved(B) は B にだけ ApplySaved | FR-011、R-04 |
| G09 | A 保存中 | CmdSave(A) ×3 → Saved(A, ok) | 完了後に SubmitSave(A) を 1 回だけ追加 | 単位 #3 A-011 |
| G10 | A 保存中に A が閉じられた（あり得ないが防御） | Saved(A, ok) | 何もしない | M-010 §6 |
| G11 | 新規タブ N（dirty） | CmdSave(N, then=CloseFlow) → Picked(None) | ShowPick(save) → SaveFinished{N, Cancelled} | S-21 |
| G12 | A（dirty、パスあり） | CmdSave(A, then=CloseFlow) → Saved(err) | ShowError(E-104) → SaveFinished{A, Failed} | EX-011 |
| G13 | A（dirty、パスあり） | CmdSave(A, then=CloseFlow) → Saved(ok) | ApplySaved{A} → SaveFinished{A, Saved} | AC-049 (1) |
| G14 | A（パスあり） | CmdSave(A, then=CloseFlow) → Saved(ExternallyModified) → Answer(キャンセル) | ShowTask(C-006) → SaveFinished{A, Cancelled} | 単位 #3 A-004、S-21 |
| G15 | 読み取り専用 R（dirty にはならない）| CmdSave(R, Nothing) | ShowPick(save)（単位 #3 M-21 のまま） | FR-007 |
| G16 | `[]` | CmdSave／CmdSaveAs（タブなし） | controller が FileFlow に渡さない（何もしない） | A-006 |

## 5. controller の組み立て（`controller.rs` の `#[cfg(test)]`、`FakeWindow` の台本）

| # | 前提 | 操作 | 期待 | 根拠 |
| -- | -- | -- | -- | -- |
| H01 | `[A* B]`、A dirty | `TabClose` | `request_dialog(C-004, name=A の表示名, path=A のフルパス)`、`dialog_target`=A | FR-013 |
| H02 | H01 の表示中 | `TabCloseId(B)`（別の閉じる指示） | 無視（ダイアログは 1 つのまま） | FR-017、M-32 |
| H03 | `[A* B]`、B dirty | `TabCloseId(B)` → Answer(保存せずに閉じる) | `[A*]`、アクティブは A のまま、B のファイルに書き込みなし | FR-016、A-012 |
| H04 | `[A* B]`、A 保存中 | `TabClose` | 何もしない | FR-017、SCR-008 §5 |
| H05 | `[A* B]` | `TabActivate(B)` | `EditorView` の `top_line` を A の `view` に書き戻し、B の `view` を読み込む。無効化はタブバー・エディタ・ステータスバー、タイトルが変わる | FR-006、R-07 |
| H06 | `[A*]` を閉じて `[]` | — | タイトル「Ultra Lightweight IDE」、`has_tabs` false、`FileSave` は何もしない | A-006 |
| H07 | `[A*]`、A dirty | `TabClose` → 保存して閉じる → 保存中に文字入力 → Saved(ok) | タブは閉じない（dirty のまま） | C07 |
| H08 | 右クリックメニュー（B） | `TabSaveId(B)` | B を保存、アクティブは不変 | FR-023 |

## 6. キー（`keymap.rs` の表テストに追加。単位 #1 contracts/keymap.md §1 の続き）

| # | キー | 領域 | 期待 |
| -- | -- | -- | -- |
| K48 | Ctrl+W | Tree | Run(TabClose) |
| K49 | Ctrl+Shift+Tab | Tree | Run(TabPrev) |
| K50 | Ctrl+W | Terminal | PassToShell |
| K51 | Ctrl+Shift+Tab | Terminal | Run(TabPrev) |

メニュー：［ファイル］→［タブを閉じる］、［表示］→［次のタブ］［前のタブ］を有効項目の集合に加える（単位 #1 keymap.md §3 のテストの期待値を更新）。`TabNext`／`TabPrev` はタブ 2 個以上、`TabClose` はタブ 1 個以上で有効。

## 7. タブバーの配置と当たり判定（`shell/tabbar.rs`、`FakeShaper`：半角 8 DIP）

バーの幅 `W`、表示名の幅 `n_i`。

| # | 前提 | 操作 | 期待 | 根拠 |
| -- | -- | -- | -- | -- |
| B01 | 名前 3 文字（24 DIP） | layout | 幅 80（下限） | M-029 §4.2 |
| B02 | 名前 30 文字（240 DIP） | layout | 幅 240（上限）、名前は末尾「…」 | M-029 §4.2 |
| B03 | 名前 10 文字（80） | layout | 幅 120 | M-029 §4.2 |
| B04 | 合計 ≤ W | layout | 矢印なし、`max_scroll` 0 | FR-021 |
| B05 | 合計 > W | layout | 矢印あり（左右 20 DIP）、表示域 W−40 | FR-021 |
| B06 | B05、末尾のタブをアクティブ | `ensure_visible(last)` | 末尾のタブの右端＝表示域の右端 | FR-021 |
| B07 | B05、scroll 0 | `step(Right)` | 右側で一部隠れている最初のタブが全部見える最小の scroll | A-011 |
| B08 | B07 の後 | `step(Left)` | 左側で一部隠れている最初のタブが全部見える scroll | A-011 |
| B09 | scroll = max | `step(Right)` | 変化なし | — |
| B10 | タブ i の閉じるボタン上の点 | hit | `Close(i)` | FR-012 |
| B11 | タブ i の本体の点 | hit | `Tab(i)` | FR-005 |
| B12 | 矢印の上 | hit | `ArrowLeft`／`ArrowRight` | FR-021 |
| B13 | タブの右の空き | hit | `Empty` | — |
| B14 | 表示域の外にスクロールで隠れたタブの位置 | hit | そのタブにならない（矢印または Empty） | — |
| B15 | Down(Left) が Close(i)、Up(Left) が Tab(i) | press/release | 何もしない（同じ対象で離したときだけ） | R-11 |
| B16 | Down(Middle)・Up(Middle) が Tab(i) | press/release | `TabCloseId(i)` | FR-012 |
| B17 | Down(Right) が Tab(i) | press | `popup_menu`（閉じる／保存／名前を付けて保存／──／パスのコピー（無効））、`popup_owner`=Tab(i) | FR-023、A-004 |
| B18 | dirty のタブ、ホバーなし／ホバーあり | 描画の記録 | `●`／`×` | FR-008 |
| B19 | 保存済みの非アクティブなタブ、ホバーなし | 描画の記録 | 閉じるボタンを描かない | FR-008 |
| B20 | Hover(タブ i) → Leave | — | `tooltip` が Some → None。`track_mouse(true)` はタブが変わったときだけ呼ばれる | A-010、R-09 |
