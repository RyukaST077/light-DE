---
description: "Task list for 004-tab-management（タブ管理）"
---

# Tasks: タブ管理

**Input**: Design documents from `specs/004-tab-management/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1〜#3（`specs/001-app-shell-skeleton/`、`specs/002-text-editing-basics/`、`specs/003-file-open-save/` の tasks.md）の全タスクが完了し、`ulide-perf e2e` の E01〜E59 が合格していること**。Phase 2 の純粋な部分（core の `Tabs`・`TabCloseFlow`、ui の `tabbar::layout`）は単位 #3 の `Tab` の定義ができた後なら並行してよい。

**Tests**: 含める。憲章 原則 IV と NFR-019（BRL-006 のタブの部分）、spec FR-018・SC-003 が要求している。表駆動テストの正は [contracts/core-tabs.md](contracts/core-tabs.md)（T01〜T26、C01〜C09、G01〜G16、H01〜H08、K48〜K51、B01〜B20）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ EditorProbe ＋ ファイルのハッシュ）で確かめる。

**Organization**: ユーザーストーリー（US1＝複数のファイルをタブで開いて切り替える、US2＝未保存のタブが一目で分かる、US3＝未保存のタブを閉じるときに確認される、US4＝タブ 0 個と多数のタブ、US5＝タブの右クリックメニュー）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` と `ulide-perf` だけ。`ulide-core` は `ulide-platform`（トレイト）以外の OS・GUI に依存しない。
- 単位 #1〜#3 の既存の契約は変えない。トレイトへの追加はデフォルト実装付き（contracts/platform-ui-tabs.md）。既存テストが通ることを毎回確かめる（単位 #3 の FileFlow のテストのうち置き換えに関わる行は contracts/core-tabs.md §4 のとおり差し替える）。
- 新しい crate を追加しない（A-013）。スレッド・常駐の処理・常時動くタイマーを足さない（FR-028）。子ウィンドウを作らない（ADR-018）。
- タブの切り替え・追加・閉じるで、ディスク I/O・内容全体の再計算をしない（FR-027）。無効化は変わった矩形だけ。
- probe・ログ・測定記録にファイルの内容・パスを含めない（表示名のみ：原則 V）。文言は `crates/ui/src/messages.rs` に置く。
- `specs/001`〜`003` のファイルは編集しない（単位 #3 の E2E の期待値の変更は本単位の e2e-report.md に記録：A-016）。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US5

---

## Phase 1: Setup（前提の確認）

**Purpose**: 単位 #1〜#3 の到達点とキー対応・feature の確認（research R-09、R-12）

- [X] T001 `cargo test --workspace` と `cargo run -p ulide-perf --release -- e2e` を実行し、単位 #1〜#3 の全テスト・E01〜E59 が合格していることを確認する。結果の 1 行 JSON を `specs/004-tab-management/e2e-report.md`（新規）の「開始時点」に記録する
- [X] T002 [P] `crates/platform-win32/Cargo.toml` の `windows` の feature に `Win32_UI_Input_KeyboardAndMouse` があることを確認し、無ければ追加する（`TrackMouseEvent`、contracts/platform-ui-tabs.md §3。新しい crate は追加しない：A-013）
- [X] T003 [P] `crates/ui/src/keymap.rs` の `BINDINGS` で Ctrl+W・Ctrl+Tab・Ctrl+Shift+Tab が `Scope::Global`、ターミナルの IDE 処理キー（M-034 §4.3）に Ctrl+Tab／Ctrl+Shift+Tab があり Ctrl+W が無いことを確認し、表テストに K48〜K51（contracts/core-tabs.md §6）を追加する。違っていれば表を直す（R-12、A-009）

---

## Phase 2: Foundational（タブ一覧・閉じる流れ・OS 抽象・コマンドの骨組み）

**Purpose**: 全ストーリーが使う core の `Tabs`・`TabCloseFlow`、platform のマウス追跡、ui のコマンド、app の `AppState.tabs` への置き換え

**⚠️ CRITICAL**: この Phase が終わるまでユーザーストーリーの作業を始めない

### Tests（先に書き、失敗することを確認する）

- [X] T004 [P] `crates/core/src/tabs.rs` の `#[cfg(test)]` に T01〜T26（contracts/core-tabs.md §2）を表駆動で書く（`FakePaths` で大小文字を区別しない比較、`Loaded` は単位 #3 のテスト用の作成関数を使う）
- [X] T005 [P] `crates/core/src/close_flow.rs`（新規）の `#[cfg(test)]` に C01〜C09（contracts/core-tabs.md §3）を表駆動で書く

### Implementation

- [X] T006 `crates/core/src/tabs.rs` に `TabId`・`TabView`、`Tab` の `id`・`view`・`ever_edited`・`needs_close_confirm()`・`is_replaceable_startup()`・`tooltip()` を追加し、`Tab::new_untitled`／`from_loaded` に `TabId` を渡すよう変更する（data-model §1）
- [X] T007 `crates/core/src/tabs.rs` に `Tabs`（`Vec<Tab>`、`active`、`next_id`、`untitled`）と `with_startup`・`new_untitled`・`insert_pos`・`find_by_path`・`open_loaded`（S-04 の置き換え）・`activate`（前のタブの `undo.seal()`）・`next`・`prev`・`close`・`on_edited`・`get`・`get_mut`・`active`・`active_mut`・`active_id`・`len`・`iter`・`display_names`（S-16）を実装し、T004 を通す（data-model §2・§3、R-01）
- [X] T008 [P] `crates/core/src/close_flow.rs` に `Step`・`Answer`・`TabCloseFlow`（`start`、`on_answer`、`is_done`）を実装し、`crates/core/src/lib.rs` に `pub mod close_flow;` を追加して T005 を通す（data-model §4、R-03）
- [X] T009 [P] `crates/platform/src/ui.rs` に `MouseKind::Leave`・`MouseKind::Hover` と `Window::track_mouse(&self, hover: bool)`（デフォルト実装は何もしない）を追加し、`crates/platform/src/fake.rs` の `FakeWindow` に `track_mouse` の呼び出し記録を追加する（contracts/platform-ui-tabs.md §1・§2・§4）
- [X] T010 `crates/platform-win32/src/window.rs` と `crates/platform-win32/src/input.rs` に、`WM_MOUSEMOVE` での `TrackMouseEvent(TME_LEAVE)`（追跡の印が無いときだけ）、`track_mouse(true)` での `TME_HOVER | TME_LEAVE`（`HOVER_DEFAULT`）、`WM_MOUSELEAVE` → `mouse(Leave)`（印を下ろす）、`WM_MOUSEHOVER` → `mouse(Hover)`（lParam をクライアント DIP に）を実装し、`input.rs` の既存テストに `WM_MOUSELEAVE`／`WM_MOUSEHOVER` の変換を追加する（contracts/platform-ui-tabs.md §3、R-09）
- [X] T011 [P] `crates/ui/src/command.rs` に `TabActivate(u32)`・`TabCloseId(u32)`・`TabSaveId(u32)`・`TabSaveAsId(u32)`・`TabCopyPath(u32)` を追加し、`is_available`（`TabClose`・`TabNext`・`TabPrev` と新しいもの、`TabCopyPath` は false）と `is_enabled`（`has_tabs`、`TabNext`／`TabPrev` は `tab_count >= 2`）、`CommandContext.tab_count` を追加する。`crates/ui/src/keymap.rs` のメニューの有効項目のテスト（単位 #1 keymap.md §3）の期待値に［タブを閉じる］［次のタブ］［前のタブ］を加える（R-11、FR-024）
- [X] T012 `crates/app/src/controller.rs` の `AppState.doc: Tab` と無題の採番を `tabs: Tabs`（`Tabs::with_startup`）に置き換え、「今の文書」の参照をすべて `tabs.active()`／`active_mut()` にする（タブ 0 個なら何もしない）。`CommandContext` の `has_tabs`・`tab_count`・`active_read_only` を `tabs` から作る。編集の後に `tabs.on_edited(id)` を呼ぶ（R-02、data-model §6）
- [X] T013 `crates/app/src/controller.rs` で `Tabs` の変化（追加・閉じる・切り替え・別名保存・dirty の変化）を `Shell` に知らせる関数 `tabs_changed(&mut self, win)` を作り、タブバー・ステータスバーの矩形だけを無効化し、タイトルは文字列が変わったときだけ `set_title` する（data-model §6、FR-027）

**Checkpoint**: `cargo test --workspace` が通る（単位 #3 の E2E はまだ「1 文書」の挙動のまま）

---

## Phase 3: User Story 1 - 複数のファイルをタブで開いて切り替える (Priority: P1) 🎯 MVP

**Goal**: 開くたびに右隣にタブが増え、クリック・Ctrl+Tab で切り替わり、タブごとにカーソル・選択・スクロール・Undo を保つ。同じファイルは既存のタブを表示する（FR-001〜007、FR-025、FR-026）

**Independent Test**: 3 つのファイルを開いてタブが 3 つ並ぶこと、クリック・Ctrl+Tab で表示が切り替わること、1 つを再び開いてもタブが 3 つのままであることを E2E の E60〜E64 で確かめる

### Tests

- [X] T014 [P] [US1] `crates/app/src/file_flow.rs` の `#[cfg(test)]` で、単位 #3 の F01・F04〜F08・F10〜F12・F14・F15 を削除し、G01〜G10・G15・G16（contracts/core-tabs.md §4）を追加する。残す F 行は `TabId` を付けて書き直す
- [X] T015 [P] [US1] `crates/app/src/controller.rs` の `#[cfg(test)]` に H05（切り替え時の `TabView` の書き戻し・読み込みと無効化の範囲）を追加する
- [X] T016 [P] [US1] `crates/ui/src/shell/tabbar.rs`（新規）の `#[cfg(test)]` に B01〜B14（配置・矢印・`ensure_visible`・`step`・当たり判定：contracts/core-tabs.md §7）を `FakeShaper` で書く

### Implementation

- [X] T017 [US1] `crates/app/src/file_flow.rs` を変更する：`loading` を `Vec<LoadReq>`（取り消さない・同じパスは追加しない）、`pending_replace` と `DialogTag::ConfirmReplace` を削除、`Effect::ReplaceWithNew`／`ReplaceWithLoaded` を `OpenNewTab`／`OpenLoadedTab` に変更、`Effect::ActivateTab` を追加、`CmdOpenPath` で `tabs.find_by_path` を見て `ActivateTab`、`Loaded` の時点で同じファイルのタブがあれば `ActivateTab`、I-002 は最後に依頼した読み込みについて表示する。T014 の G01〜G07・G16 を通す（data-model §5、R-02、R-05、A-001、A-005）
- [X] T018 [US1] `crates/app/src/file_flow.rs` の保存の状態をタブ単位にする：`saving: Vec<SaveReq { tab, .. }>`、`save_again: Vec<TabId>`、`FlowIn::CmdSave`／`CmdSaveAs` に `(TabId, AfterSave)`、`DialogTag` の `PickSave`・`ConfirmOverwrite`・`ConfirmExternal` に `tab`、`Effect::ApplySaved` に `tab`。結果は `req` からタブを引いて反映し、タブが無ければ捨てる。T014 の G08〜G10・G15 を通す（R-04、FR-011）
- [X] T019 [US1] `crates/app/src/controller.rs` で `Effect::OpenNewTab`（`tabs.new_untitled`）・`OpenLoadedTab`（`tabs.open_loaded`）・`ActivateTab`（切り替えの手順）を実行し、`Command::FileNew` は確認なしで新しいタブを追加する（FR-002、FR-004、FR-025）
- [X] T020 [US1] `crates/app/src/controller.rs` に切り替えの手順を実装する：`EditorView` の `top_line`・`scroll_x` を前のタブの `view` に書き戻す → ドラッグ・自動スクロールのタイマー（TimerId 1）を止める → `tabs.activate`／`next`／`prev` → 新しいタブの `view` を `EditorView` に読み込む（`top_line` を行数で丸める）→ `tabs_changed`。`Command::TabNext`・`TabPrev`・`TabActivate(id)` をこれに結ぶ。T015 を通す（R-06、R-07、FR-005、FR-006）
- [X] T021 [P] [US1] `crates/ui/src/editor_view.rs` に `TabView` の書き戻し・読み込みの関数（`save_view() -> TabView`、`load_view(TabView, line_count)`）を追加し、行のレイアウトの `LayoutKey.owner` にアクティブなタブの `TabId` の値を使う（R-06、R-07）
- [X] T022 [US1] `crates/ui/src/shell/tabbar.rs` に `TabItem`、`TabBarLayout`、純関数 `layout`・`hit`・`ensure_visible`・`step` と、表示名の幅のキャッシュ（名前が変わったタブだけ `TextShaper::measure`）を実装し、T016 を通す（data-model §7、R-08）
- [X] T023 [US1] `crates/ui/src/shell/tabbar.rs` にタブバーの描画を実装する：各タブの背景（アクティブ `tab_active_bg`、ホバー `chrome_hover`、その他 `chrome_bg`）、表示名（240 DIP を超えたら末尾「…」）、`[読み取り専用]`（`line_number` 色）、矢印（はみ出したときだけ）。`crates/ui/src/shell.rs` の単位 #1 の「無題-1」だけのタブバーの描画をこれに置き換える（M-029 §4.2、FR-010、FR-019、FR-020）
- [X] T024 [US1] `crates/ui/src/shell.rs` でタブバーのマウス入力を振り分ける：`Down(Left)` がタブ本体なら `TabActivate`、矢印なら `step` して矩形を無効化。アクティブが変わったら `ensure_visible`（FR-005、FR-021、R-11）

**Checkpoint**: E60〜E64 に相当する操作が手で通る。単体テストがすべて通る

---

## Phase 4: User Story 2 - 未保存のタブが一目で分かる (Priority: P1)

**Goal**: 未保存のタブに `●`（ホバーで `×`）、アクティブなタブが未保存ならステータスバー「● 未保存」とタイトルの「●」。保存で消える。ツールチップでフルパス（FR-008〜011、FR-020）

**Independent Test**: E2E の E65・E66 で、入力後の `●` の画素・タイトル・ステータスバー、保存後に消えること、別のタブに切り替えても `●` が残ること、ホバーで `×` とツールチップが出ることを確かめる

### Tests

- [X] T025 [P] [US2] `crates/ui/src/shell/tabbar.rs` の `#[cfg(test)]` に B18〜B20（`●`／`×` の描画、保存済みの非アクティブなタブに閉じるボタンを描かない、ホバーとツールチップと `track_mouse` の呼び出し）を `RecordingRenderer`・`FakeWindow` で書く

### Implementation

- [X] T026 [US2] `crates/ui/src/shell/tabbar.rs` に閉じるボタンの位置の描画を実装する：dirty なら `●`、ホバー中なら `×`、保存済みはアクティブかホバー中だけ `×`。ホバーの変化でそのタブの矩形だけ無効化する（FR-008、data-model §7）
- [X] T027 [US2] `crates/ui/src/shell/tabbar.rs` と `crates/ui/src/shell.rs` にホバーとツールチップを実装する：`Move` で `hover` を更新し、別のタブに入ったときだけ `win.track_mouse(true)`、`Hover` でツールチップ（タブの下端から 4 DIP、ウィンドウ右端で左へずらす、`chrome_bg`＋`focus_border` の枠＋`chrome_fg`、`FontRole::Ui`）を表示、`Leave`・別のタブへの移動・クリック・キー入力で消す（矩形だけ無効化）。キャプチャ中はホバーを更新しない。T025 を通す（R-09、R-10、A-010、FR-020）
- [X] T028 [US2] `crates/app/src/controller.rs` で、編集・Undo・Redo・保存結果（`ApplySaved{tab}`）の後に対象のタブの dirty が変わったら `tabs_changed` を呼び、ステータスバーの「● 未保存」・タイトルの「●」はアクティブなタブの値で更新する。保存結果は保存を始めたタブにだけ反映する（FR-009、FR-011）

**Checkpoint**: E65・E66 に相当する操作が手で通る

---

## Phase 5: User Story 3 - 未保存のタブを閉じるときに確認される (Priority: P1)

**Goal**: すべての閉じる経路で、未保存なら C-004（保存して閉じる／保存せずに閉じる／キャンセル）、保存済みは確認なしで閉じる。閉じた後は右隣（無ければ左隣）（FR-012〜018）

**Independent Test**: E2E の E67〜E72 で、C-004 の 3 つの選択肢それぞれのファイルのハッシュとタブの有無、保存済みのタブが確認なしで閉じること、新規タブの保存先キャンセルで閉じないこと、非アクティブなタブの中クリック・× を確かめる

### Tests

- [X] T029 [P] [US3] `crates/app/src/file_flow.rs` の `#[cfg(test)]` に G11〜G14（`then=CloseFlow` の保存の結果 `SaveFinished`）を追加する
- [X] T030 [P] [US3] `crates/app/src/controller.rs` の `#[cfg(test)]` に H01〜H04・H06・H07 を `FakeWindow`（ダイアログの台本）・`FakeWorkers` で追加する
- [X] T031 [P] [US3] `crates/ui/src/shell/tabbar.rs` の `#[cfg(test)]` に B15・B16（押した対象と離した対象の照合、中クリックで `TabCloseId`）を追加する

### Implementation

- [X] T032 [US3] `crates/app/src/file_flow.rs` に `AfterSave::CloseFlow` と `Effect::SaveFinished { tab, outcome: Saved | Failed | Cancelled }` を追加する（保存先の選択・C-005・C-006 のキャンセルは `Cancelled`、E-104 は `Failed`）。T029 を通す（data-model §5、S-21）
- [X] T033 [P] [US3] `crates/ui/src/messages.rs` の C-004 の組み立てを、タブの表示名とフルパス（新規はパスなし）を受け取る形にする（単位 #3 の置き換えの確認から流用。ボタン ID：保存して閉じる＝既定、保存せずに閉じる、キャンセル＝Esc・×）（SCR-008、FR-013）
- [X] T034 [US3] `crates/app/src/controller.rs` に `close_flow: Option<TabCloseFlow>` と閉じる処理を実装する：`TabClose`（アクティブ）・`TabCloseId(id)` → 実行中のフローがある・対象が保存中なら無視 → `TabCloseFlow::start(id, tabs.needs_close_confirm(id))` → `AskTabClose` は C-004 を `request_dialog`（`dialog_target` に記録）、`SaveTab` は `FileFlow::CmdSave(id, AfterSave::CloseFlow)`、`SaveFinished` を `Answer::Saved{still_dirty}`／`SaveFailed`／`SaveCancelled` に変換して `on_answer`、`CloseNow` は `tabs.close(id)` の戻り値をその場で drop して `tabs_changed`、`Abort` は何もしない。アクティブなタブは閉じる前後で（対象がアクティブでなければ）変えない。T030 を通す（R-03、R-13、FR-012〜017、A-012、A-015）
- [X] T035 [US3] `crates/ui/src/shell.rs` と `crates/ui/src/shell/tabbar.rs` で、閉じるボタンの `Down(Left)`→`Up(Left)`（同じ対象）と中クリックの `Down(Middle)`→`Up(Middle)`（同じタブ）を `TabCloseId(id)` にする。T031 を通す（FR-012、R-11）

**Checkpoint**: E67〜E72 に相当する操作が手で通る。BRL-006 のタブの部分（C01〜C09）がすべて合格

---

## Phase 6: User Story 4 - タブを全部閉じた状態と多数のタブ (Priority: P2)

**Goal**: タブ 0 個で空状態の案内・タイトル「Ultra Lightweight IDE」・タブが要る操作は何もしない。多数のタブでスクロール矢印とアクティブの可視化。同名ファイルの親フォルダ併記（FR-019、FR-021、FR-022）

**Independent Test**: E2E の E74〜E76 で、空状態の画素・タイトル・Ctrl+S 等が何もしないこと、30 タブでの矢印とアクティブの可視、同名ファイルの表示名を確かめる

### Implementation

- [X] T036 [P] [US4] `crates/ui/src/editor_view.rs` に、アクティブなタブが無いときの描画（背景 `bg`、中央に「Ctrl+N で新規作成、Ctrl+O でファイルを開く、Ctrl+Shift+O でフォルダを開く」を `FontRole::Ui`・`line_number` 色）を追加し、文言を `crates/ui/src/messages.rs` に置く（data-model §8、FR-022）
- [X] T037 [US4] `crates/ui/src/shell.rs` で、タブ 0 個のときタイトルを「Ultra Lightweight IDE」、ステータスバーの右側の文書の項目を空にし、エディタ向けのキー・文字入力を何もしないようにする。`crates/app/src/controller.rs` の H06 を通す（A-006、FR-022）
- [X] T038 [US4] `crates/ui/src/shell/tabbar.rs` と `crates/app/src/controller.rs` で、タブの追加・閉じる・別名保存の後に `tabs.display_names()` を取り直し、名前が変わったタブだけ幅を測り直す。アクティブの変化・タブの追加で `ensure_visible` を呼ぶ（S-16、FR-019、FR-021）

**Checkpoint**: E74〜E76 に相当する操作が手で通る

---

## Phase 7: User Story 5 - タブの右クリックメニュー (Priority: P3)

**Goal**: タブの右クリックで「閉じる／保存／名前を付けて保存／──／パスのコピー（グレー）」を出し、そのタブに対して実行する（FR-023）

**Independent Test**: E2E の E73 で、非アクティブなタブを右クリック → 保存で、そのタブだけが保存されアクティブが変わらないことを確かめる

### Tests

- [X] T039 [P] [US5] `crates/ui/src/shell/tabbar.rs` の `#[cfg(test)]` に B17、`crates/app/src/controller.rs` の `#[cfg(test)]` に H08 を追加する

### Implementation

- [X] T040 [US5] `crates/ui/src/shell.rs` に `popup_owner: PopupOwner { MenuBar, Tab(u32) }` を追加し、タブの `Down(Right)` で `PopupMenu`（閉じる(C)・保存(S)・名前を付けて保存(A)・区切り・パスのコピー(P)＝`enabled: false`、`anchor` はマウス位置）を `popup_menu` で依頼する。`menu_result` は `popup_owner` で振り分け、タブのメニューの結果を `TabCloseId`・`TabSaveId`・`TabSaveAsId` にする（メニューバーの処理は変えない）（R-11、A-004）
- [X] T041 [US5] `crates/app/src/controller.rs` で `TabSaveId(id)`・`TabSaveAsId(id)` を `FileFlow::CmdSave(id, Nothing)`／`CmdSaveAs(id, Nothing)` に結び、アクティブなタブは変えない。T039 を通す（FR-023、FR-011）

**Checkpoint**: E73 に相当する操作が手で通る

---

## Phase 8: E2E・測定ツールの拡張（ulide-perf）

**Purpose**: 最終フェーズで使う E2E・測定の道具（contracts/perf-cli.md、R-14）

- [X] T042 [P] `crates/platform-win32/src/perf.rs` と `crates/app/src/controller.rs` の probe の応答に `tabs`（`id`・`name`・`dirty`・`ro`・`rect`：物理ピクセル）、`active`、`tabbar`（`scroll`・`max_scroll`・`arrows`・`view`）、`hover`、`tooltip`、`dialog_target` を追加し、タブ 0 個なら `doc` を null にする（contracts/perf-cli.md §4。パス・内容は返さない）
- [X] T043 [P] `crates/perf/src/fixtures.rs` に `tab_a.txt`〜`tab_c.txt`、`lines100.txt`、`lines1000_a.rs`／`lines1000_b.rs`、`dup\a\main.rs`／`dup\b\main.rs` の生成を追加する（contracts/perf-cli.md §1）
- [X] T044 `crates/perf/src/e2e_tab.rs`（新規）に E60〜E79 を実装し、`crates/perf/src/e2e.rs` に `--only tab` を追加する。タブの位置は probe の `tabs[i].rect` から画面座標に変換してクリック・中クリック・右クリック・ホバーを送る。単位 #3 の E57 の期待値を「新しいタブが開き C-004 が出ない」に、E40 以降の `doc` の判定をアクティブなタブに読み替える（contracts/perf-cli.md §2、A-016）
- [X] T045 [P] `crates/perf/src/latency.rs` に `--tab-switch` を追加する（2 つの 1,000 行ファイルを開き、Ctrl+Tab ×100 を Desktop Duplication の本文領域の監視と入力ログで測る。出力 `latency_tab_switch`）（contracts/perf-cli.md §3.1、A-007）
- [X] T046 [P] `crates/perf/src/tabmem.rs`（新規）に `tabmem` を実装し、`crates/perf/src/main.rs` にサブコマンドを登録する（Ctrl+N ×100 の PWS 増加、10 MB の開閉 10 回の増加）（contracts/perf-cli.md §3.2）
- [X] T047 [P] `crates/perf/src/idle.rs`（単位 #1 の `idle` の実装ファイル）に `--tabs <n> --dirty <k>` を追加する（contracts/perf-cli.md §3.3）

---

## Phase 9: Polish & Cross-Cutting Concerns

- [X] T048 [P] 設計書に注記する（原則 VI、plan「設計書との差分」）：`docs/02_Detailed_Design/11_Module_Design/M-010_tabs.md` §4.2・§5（`Vec<Tab>`、`ever_edited`）、`M-003_workers.md` §4.2（読み込みを取り消さない：A-005）、`M-020_platform.md` §4.1（`MouseKind::Leave`／`Hover`、`track_mouse`）、`M-021_win32_window.md` §4.3（`WM_MOUSELEAVE`・`WM_MOUSEHOVER`・`TrackMouseEvent`）、`M-029_ui_shell.md` §4.2（ツールチップの自前描画、`popup_owner`）、`M-037_perf_harness.md` §3（`latency --tab-switch`・`tabmem`・`idle --tabs`・probe の追加）、`M-016_close_flow.md` §4.5 に「ディスク上に無しの扱いは M-22 に従い単位 #10 で直す」旨
- [X] T049 `cargo clippy --workspace -- -D warnings` と `cargo test --workspace` を通し、`cargo tree -p ulide-core -e normal` に `windows`・`ulide-platform-win32` が現れないこと、`ulide-core`・`ulide-ui`・`ulide-app` に `unsafe` が無いこと（`rg "unsafe" crates/core crates/ui crates/app`）を確認する
- [X] T050 `quality-gate` を実行し、`NOT READY` の項目を解消する

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを `SendInput` で操作し、画面の取り込み・probe・ファイルのハッシュ・プロセスの計測値で受入条件を確かめる（憲章「開発フローと品質ゲート」。Playwright は使わない：ネイティブの Win32 アプリのため）。結果は `specs/004-tab-management/e2e-report.md` に記録する。

- [X] T051 [P] [US1] `cargo run -p ulide-perf --release -- e2e --only tab` の E60〜E64・E77・E78 が合格することを確認する（AC-038、FR-003、FR-005、FR-006、A-005、A-009）
- [X] T052 [P] [US1] `cargo run -p ulide-perf --release -- latency --tab-switch --samples 100` で p95 が PageDown の p95 以下であることを確認する（SC-002、PO 判断 2026-11-29。測定 27.34 ms ≤ 28.73 ms）（PO 判断 2026-11-30：同じ条件の `latency --page --two-tabs` との比較は 3 回とも未達のため、代替の基準「p95 ≤ 33.3 ms（60 Hz の 2 フレーム）」を適用。2026-11-30 の測定 26.85／27.72／24.73 ms で合格。ハーネスの `latency --tab-switch` の `budget_ms` も 33.3）
- [X] T053 [P] [US2] E65・E66 が合格すること（`●` の画素、タイトル・ステータスバー、保存で消える、ホバーの `×` とツールチップ）を確認する（AC-039、FR-008〜010、FR-020）
- [X] T054 [P] [US3] E67〜E72 が合格すること（C-004 の 3 つの選択肢のファイルのハッシュ、保存済みは確認なし、新規タブの保存先キャンセルで閉じない、非アクティブなタブの中クリック・×）を確認する（AC-049、FR-012〜017、SC-007）
- [X] T055 [P] [US4] E74〜E76 が合格すること（空状態の案内の画素・タイトル・何もしない操作、30 タブの矢印とアクティブの可視、同名ファイルの表示名）を確認する（FR-019、FR-021、FR-022）
- [X] T056 [P] [US5] E73 が合格すること（右クリック → 保存で、そのタブだけが保存されアクティブが変わらない）を確認する（FR-023）
- [X] T057 [P] `tabmem`（SC-006）、`idle --tabs 10 --dirty 3` と E79（SC-004）、`idle`・`startup --runs 20`・`target\release\ulide.exe` のサイズ（SC-005）を測り、基準を満たすことを確認する
- [X] T058 `cargo run -p ulide-perf --release -- e2e`（E01〜E79 の通し）を実行してすべて合格することを確認し、T051〜T057 の 1 行 JSON とスクリーンショットの場所、単位 #3 の E57 の期待値の読み替え（A-016）を `specs/004-tab-management/e2e-report.md` に記録する

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup（Phase 1）**：単位 #1〜#3 の完了に依存
- **Foundational（Phase 2）**：Setup に依存。全ストーリーをブロックする
- **US1（Phase 3）**：Foundational に依存。MVP
- **US2（Phase 4）**：US1 のタブバーの描画（T022〜T024）に依存
- **US3（Phase 5）**：Foundational と US1 の FileFlow のタブ単位化（T018）に依存。US2 とは独立（T035 は T024 の振り分けに乗る）
- **US4（Phase 6）**：US1 と US3（タブを閉じる）に依存
- **US5（Phase 7）**：US1（T024）と US3（T034）に依存
- **E2E 道具（Phase 8）**：T042 は Foundational の後ならいつでも。T044〜T047 は各ストーリーの実装の後に通す
- **Polish（Phase 9）**：全ストーリーの後
- **Final Verification**：Polish の後（最後のゲート）

### User Story Dependencies

- US1 → US2、US3 → US4、US5。US2 と US3 は並行できる

### Within Each User Story

- テストを先に書いて失敗を確かめ → core → app（file_flow → controller）→ ui の順
- 各 Checkpoint で `cargo test --workspace` を通す

### Parallel Opportunities

- Phase 2：T004・T005（テスト）、T008・T009・T011（別 crate）
- Phase 3：T014・T015・T016（テスト）、T021 は T020 と別ファイル
- Phase 4 と Phase 5 は並行可能（tabbar.rs を両方が触るため、T026・T027 と T035 は順に）
- Phase 8：T042・T043・T045・T046・T047
- Final：T051〜T057

---

## Parallel Example: Phase 2

```text
Task: "T004 [P] crates/core/src/tabs.rs に T01〜T26 のテスト"
Task: "T005 [P] crates/core/src/close_flow.rs に C01〜C09 のテスト"
Task: "T009 [P] crates/platform/src/ui.rs に MouseKind::Leave/Hover と track_mouse"
Task: "T011 [P] crates/ui/src/command.rs にタブのコマンドと is_enabled"
```

## Parallel Example: User Story 3

```text
Task: "T029 [P] [US3] file_flow.rs に G11〜G14"
Task: "T030 [P] [US3] controller.rs に H01〜H04・H06・H07"
Task: "T031 [P] [US3] tabbar.rs に B15・B16"
Task: "T033 [P] [US3] messages.rs の C-004 の組み立て"
```

---

## Implementation Strategy

### MVP First（User Story 1 のみ）

1. Phase 1・2 を終える（`Tabs`・`TabCloseFlow`・`AppState.tabs`）
2. Phase 3（US1）：複数のタブで開いて切り替えられる
3. **止めて確認**：E60〜E64 と `latency --tab-switch`

### Incremental Delivery

1. US1 → 複数ファイルの並行編集
2. US2 → 未保存の印（BREQ-005 の手がかり）
3. US3 → 閉じる確認（データ保護。US1 と合わせて FNC-022 の必須部分が揃う）
4. US4 → 境界の状態（空・多数・同名）
5. US5 → 右クリックメニュー
6. Phase 8・9・Final で測定と記録、`quality-gate`

---

## Notes

- 単位 #10 で `TabState::Conflict`・`Missing` と表示（`⚠`、`[ディスク上に無し]`）、`needs_close_confirm` の拡張（M-22）を足す（A-002）。単位 #11 で「保存せずに閉じる」の退避内容の削除を `CloseNow` の後に足す（A-003）。単位 #14 で `ExitFlow` を `close_flow.rs` に足し、`SaveTab` の経路を共有する
- 単位 #5 で「パスのコピー」を有効にし、タブ切り替え時の IME の確定を足す（A-004）
- タスクの完了ごとにチェックを付け、Checkpoint で止めて確かめる
