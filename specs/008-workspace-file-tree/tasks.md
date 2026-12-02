---
description: "Task list for 008-workspace-file-tree（ワークスペース・ファイルツリー・ファイル名検索）"
---

# Tasks: ワークスペース・ファイルツリー・ファイル名検索

**Input**: Design documents from `specs/008-workspace-file-tree/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1〜#7 の全タスクが完了し、`ulide-perf e2e` の E01〜E133 が合格していること**（単位 #5 のクリップボード・IME、#7 の `TextInput`・`search::fold`・`crates/ui/src/overlays.rs`・`Lane::Scan` の最初の利用を使う）。Phase 2 の core（exclude・natural・tree）と platform の `list_dir`・`FakeFs` は単位 #2〜#4 のコードだけに依存するので、単位 #5〜#7 の完了を待たずに書いてよい（plan「実装の要点」1）。

**Tests**: 含める。憲章 原則 IV、spec FR-035・SC-007（BRL-011 は 05 §3.2 で自動テストの対象）。表駆動テストの正は [contracts/core-workspace.md](contracts/core-workspace.md)（X01〜X20、O01〜O12、W01〜W16、Q01〜Q22）、[contracts/platform-fs-listdir.md](contracts/platform-fs-listdir.md)（D01〜D12）、[contracts/ui-tree-quickopen.md](contracts/ui-tree-quickopen.md)（K57〜K61、TV01〜TV22、QO01〜QO17、AW01〜AW22）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ probe、**E134〜E158**）で確かめる。

**Organization**: ユーザーストーリー（US1＝フォルダを開いてツリーで見る、US2＝ツリーを操作してファイルを開く、US3＝ファイル名で探して開く、US4＝別のフォルダに切り替える・開けないフォルダ、US5＝読み取り不可のフォルダ、US6＝大きなフォルダでも止まらず使わなければ何もしない、US7＝IDE で保存した新しいファイルが現れる）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32`（`list_dir`）と `ulide-perf` だけ。`ulide-core::workspace` は std と `ulide-platform` のトレイト・`search::fold` 以外に依存しない。
- 新しい crate（dev-dependency を含む）・`windows` の feature を追加しない。shlwapi（`StrCmpLogicalW`）を使わない（R-04）。スレッドを足さない（既存の `Lane::Scan`）。タイマーを足さない。
- UI スレッドで `list_dir`・ディスク I/O を呼ばない。並べ替えはワーカー、UI はマージだけ（R-04）。検索語の 1 文字で大きな確保をしない（上位 200 件のヒープ：R-07）。
- 起動時に `Workspace`・`QuickOpen`・名前一覧を作らない（CON-005）。パス・検索語・ファイルの内容を probe・ログ・測定記録・ディスクに書かない（原則 V、FR-034。probe は表示用の名前だけ）。
- 単位 #1〜#7 の既存の契約は変えない。トレイトへの追加は既定の実装付き。既存のテストが通ることを毎回確かめる。
- `specs/001`〜`007` のファイルは編集しない。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US7

---

## Phase 1: Setup（前提の確認）

**Purpose**: 既存の構成と単位 #5〜#7 の実装状況を確かめ、空のモジュールを用意する

- [X] T001 `cargo build --release` と `cargo test --workspace` が通り、`ulide-perf e2e` の E01〜E133 が合格していることを確かめ、次の現在の形を読んで差し込み位置を決める：`crates/app/src/controller.rs` の `ctx()`・`dispatch`・`key_down`・`char_input`・`ime`・`mouse`・`paint`・`notified`・`on_save_finished`・`fire_perf_open`、`crates/app/src/workers.rs` の `Job`・`Notify`・`submit`・`cancels`・`try_recv`（単位 #7 の `Job::Find` の登録の仕方）、`crates/app/src/file_flow.rs` の `OpenFrom`・`Effect`・`cmd_open_path`・`DialogTag::to_u32`（使用済みの tag。9・10 が空いていること：A-018）、`crates/ui/src/overlays.rs`（単位 #7 の入れ物・`TextInput`）、`crates/core/src/search.rs` の `fold`（無ければ R-06 のとおり `crates/core/src/text.rs` に置く）、`crates/platform/src/ui.rs` の `layout_owner` の表（`0xFFFF_FF03`・`0xFFFF_FF04` が空いていること）
- [X] T002 [P] 空のモジュールを作ってビルドを通す：`crates/core/src/workspace.rs`・`crates/core/src/workspace/{exclude,natural,tree,index}.rs`（`crates/core/src/lib.rs` に `pub mod workspace;`）、`crates/ui/src/tree_view.rs`・`crates/ui/src/overlays/quick_open.rs`（`crates/ui/src/lib.rs`・`overlays.rs` に `mod`）、`crates/app/src/workspace_flow.rs`（`crates/app/src/main.rs` に `mod workspace_flow;`）、`crates/perf/src/e2e_tree.rs`・`crates/perf/src/treeperf.rs`（`crates/perf/src/main.rs` に `mod`）

---

## Phase 2: Foundational（除外・並び順・ツリーのモデル・列挙・ワーカー・測定の土台）

**Purpose**: すべてのストーリーが使う core の判定とデータ構造、`FsOps::list_dir`、Scan レーンのジョブ、文言、probe・`mark_perf`

**⚠️ CRITICAL**: この Phase が終わるまでストーリーの作業を始めない

### Tests（先に書き、失敗することを確認する）

- [X] T003 [P] `crates/core/src/workspace/exclude.rs` の `#[cfg(test)] mod tests` に contracts/core-workspace.md §1 の X01〜X20 を表駆動で書く
- [X] T004 [P] `crates/core/src/workspace/natural.rs` の tests に contracts/core-workspace.md §2 の O01〜O12 を書く
- [X] T005 [P] `crates/platform/src/fake.rs` の tests に contracts/platform-fs-listdir.md §1 の D01〜D06 を書く（`put_dir`・`deny_dir`・`put_link_dir`・`fail_dir`・`list_calls` を使う形で）
- [X] T006 [P] `crates/core/src/workspace/tree.rs` の tests に contracts/core-workspace.md §3 の W01〜W15 を `FakeFs` で書く（W15 は 20,000 項目・名前平均 12 バイトで `heap_bytes()/20_000 ≤ 64`）

### Implementation

- [X] T007 [P] `crates/core/src/workspace/exclude.rs` に `ExcludeRules`・`Pattern`・`GlobPart`、`from_list`（不正な要素を捨てる、`.git` を先頭に、重複除去）、`is_excluded(rel_dir, name)`（`fold` 後の比較、`*` は 1 階層内の後退つき照合）を実装して T003 を通す（data-model §2.1、research R-03、A-001）
- [X] T008 [P] `crates/core/src/workspace/natural.rs` に `cmp(a, b)`（ASCII の数字の並びを桁数 → 数字列 → 先頭の 0 の数で比較、他は `fold` 後、最後は元の文字列）と `sort_entries(&mut Vec<(DirEntry, String)>)`（フォルダ・リンクのフォルダが先 → `cmp`）を実装して T004 を通す（data-model §2.2、research R-04、A-015）
- [X] T009 `crates/platform/src/fs.rs` に `DirEntry { name, is_dir, is_reparse }` と `FsOps::list_dir(&self, p, chunk) -> Result<(), PlatformError>` を足し（既存の実装を壊さないよう、既定の実装は `Err(Io)` にせず全実装に足す）、`crates/platform/src/fake.rs` の `FakeFs` に `put_dir`・`deny_dir`・`put_link_dir`・`fail_dir`・`list_dir`（5,000 件区切り）・`list_calls` を実装して T005 を通す（data-model §1.1、research R-02）
- [X] T010 `crates/platform-win32/src/fs.rs` に `list_dir`（`FindFirstFileExW(<p>\*, FindExInfoBasic, FindExSearchNameMatch, FIND_FIRST_EX_LARGE_FETCH)` → `FindNextFileW`、`Drop` で `FindClose`、`.`・`..` を除く、5,000 件区切り、`ERROR_ACCESS_DENIED`→`PermissionDenied`、`ERROR_FILE_NOT_FOUND`（項目 0）→`Ok`、`ERROR_PATH_NOT_FOUND`・`ERROR_DIRECTORY`→`NotFound`、他→`Io`）と、tests に D07〜D12（一時フォルダ、D08 は `icacls /deny <user>:(RD)` を付けて必ず外す、D10 は 300 文字の `\\?\` パス）を実装する（contracts/platform-fs-listdir.md §1、research R-02）（T009 の後）
- [X] T011 `crates/core/src/workspace/tree.rs` に `Tree`・`Node`・`NodeKind`・`DirState`（`new`・`begin_load`・`append_sorted`（並べ済みの塊を既存の子とマージ、名前は `names` に追記、UTF-8 でない名前は `odd`）・`finish_load`（Err は `Unreadable`：A-005）・`toggle`・`set_expanded`・`children`・`name`・`display_name`（S-13 の `\u{XXXX}` 置き換え）・`path_of`・`rel_dir_of`・`heap_bytes`）を実装して T006 の W01〜W11・W15 を通す（data-model §2.3、research R-05、A-014）（T008・T009 の後）
- [X] T012 `crates/core/src/workspace.rs` に `Workspace { rev, tree, rules: Arc<ExcludeRules>, index: Option<NameIndex>, pending }`、`new(root, rules, rev)`・`accept(rev)` を実装し、W16 のテストを足して通す（data-model §2.4）（T011 の後）
- [X] T013 `crates/app/src/workers.rs` に `Job::ListDir { req, rev, node, path, rel_dir, rules }` と `Notify::DirListed { req, rev, node, chunk, last, result }` を足す：Scan レーンで `fs.list_dir` を呼び、`chunk` ごとに除外（`rules.is_excluded(rel_dir, name)`）→ 表示名を作る → `natural::sort_entries` → `Notify::DirListed { last: false }` を送り、最後に `last: true` と結果を送る。`cancels` に `req` を登録し 5,000 件ごとに確認、`try_recv` の `last` で外す。workers の tests に「空のフォルダ」「12,000 件で 3 通知＋最後」「除外」「取り消し」を `FakeFs` で足す（data-model §4.1、research R-01）（T007〜T009 の後）
- [X] T014 [P] `crates/ui/src/messages.rs` に `E201_MAIN`（「フォルダ「{path}」を開けません。」＋ `cause_text`）・`I003_NO_FILE`（「該当するファイルはありません」）・`i005_building(n)`（「ファイル一覧を作成しています…（{n} 件）」、n は 3 桁区切り）・`I007_NO_WORKSPACE`・`NOTICE_I007`・`TREE_UNREADABLE`（「（読み取り不可）」）・`TREE_LOADING`（「読み込み中…」）・`count_label(n)`（「{n} 件」／「200 件以上（上位 200 件を表示）」）・`OPEN_FOLDER_TITLE`（「フォルダを開く」）と文言のテストを足す（data-model §5）
- [X] T015 [P] `crates/platform/src/ui.rs` に `layout_owner::QUICK_OPEN_INPUT = 0xFFFF_FF03` と表の行（`0xFFFF_FF03` ファイル名検索の入力欄・単位 #8、`0xFFFF_FF04` 予約：ツリーの名前入力・単位 #9）を足し、`text_owners_never_collide_with_other_owners` に `QUICK_OPEN_INPUT` を足す。同じファイルに `PerfMark { TreeListed, IndexDone, Candidates }`・`Window::mark_perf(&self, _m)`（既定は何もしない）、`TreeProbe`・`TreeRowProbe`・`QuickOpenProbe`、`WindowHandler::probe_tree`・`probe_quick_open`（既定 `None`）を足す（data-model §1.2、contracts/platform-fs-listdir.md §2、A-017）
- [X] T016 `crates/platform-win32/src/window.rs` に `mark_perf`（`ULIDE_PERF_READY` のときだけ。種類ごとに「次の `EndPaint` の直後の QPC」を記録）、`crates/platform-win32/src/perf.rs` に probe の JSON の `"tree"`・`"quick_open"`・`"marks"`（contracts/perf-cli.md §5、無いときは `null`）と JSON の文字列のエスケープのテストを足す（T015 の後）
- [X] T017 [P] `crates/ui/src/command.rs` の `is_available` に `FileOpenFolder`・`FileQuickOpen` を足し（`is_enabled` は常に true）、`enabled_set_for_this_unit`・`unavailable_is_never_enabled` の期待を更新、`crates/ui/tests/keymap.rs` に K57〜K61（contracts/ui-tree-quickopen.md §1）、`crates/ui/tests/menus.rs` にメニュー［ファイル］→［フォルダを開く］［ファイル名で開く］が有効・［ワークスペース］の 4 項目が無効のままのテストを足す（A-003）

**Checkpoint**: core の判定（X・O・W）・列挙（D）・ワーカーの列挙・文言・測定の窓口が揃った

---

## Phase 3: User Story 1 - フォルダを開いてファイルツリーで構成を見る (Priority: P1) 🎯 MVP

**Goal**: Ctrl+Shift+O でフォルダを選ぶとツリーにルートと直下が並び（フォルダが先・自然順・`.git` なし）、フォルダを展開すると直下だけ読み込まれる

**Independent Test**: `FakeFs` の AW01〜AW03 と、E134・E135（ダイアログで `ws_a` を開いて `src` を展開）

### Tests

- [X] T018 [P] [US1] `crates/ui/src/tree_view.rs` の tests に TV01〜TV03・TV13・TV15・TV19・TV21・TV22 を `RecordingRenderer`・`FakeWindow` で書く（contracts/ui-tree-quickopen.md §3）
- [X] T019 [P] [US1] `crates/app/src/workspace_flow.rs` の tests（または `controller.rs` の tests）に AW01〜AW03・AW08・AW18・AW22 を書く（contracts/ui-tree-quickopen.md §5）

### Implementation

- [X] T020 [US1] `crates/ui/src/tree_view.rs` に `TreeView`（`rows: Vec<RowRef>`・`scroll_top`・`selected`、`rebuild_rows(&Tree)`（展開済みを深さ優先で平らに、読み込み中の行を `flags` で）、`rebuild_range(&Tree, node)`（変更のあったフォルダの範囲だけ差し替え、選択を同じ項目に保つ）、`paint(r, Option<&Tree>, rect, theme, focused)`（案内文／表示行だけ：▸▾・字下げ 16・行 22・`display_name`・「読み込み中…」、選択行は `tree_selected_bg`）、`selection_kind()`、ルート行の `Hover` でフルパスのツールチップ（単位 #4 のタブバーと同じ描き方））を実装して T018 を通す（data-model §3.1、research R-08、A-016）
- [X] T021 [US1] `crates/ui/src/shell.rs` に `set_tree_hint(bool)`（false ならツリー領域の背景・案内文を描かない）と `tree_rect()` を足し、既存の shell のテストが変わらないことを確かめる（research R-09）
- [X] T022 [US1] `crates/app/src/workspace_flow.rs` に `open_folder`（`DialogRequest::Pick { kind: OpenFolder, title: OPEN_FOLDER_TITLE, initial_folder: 現在のルートの親 }`、tag `WS_PICK_TAG = 9`）、`on_picked(path)`（`Paths::normalize` → `ws_next_rev += 1` → `Job::ListDir(ROOT)`、`ws_opening` を記録）、`on_dir_listed`（開く途中の最初の `Ok` の塊で `Workspace::new` に置き換え・`shell.set_tree_hint(false)`・ツリーを表示（非表示なら `ViewToggleTree`）・フォーカス `Area::Tree`・ルートを選択（A-011）、以降の塊は `Tree::append_sorted`、`last` で `finish_load`・`TreeView::rebuild_range`・`win.mark_perf(TreeListed)`・無効化はツリー領域だけ）、`expand(node)`（`begin_load` が true なら `Job::ListDir`、それ以外は `set_expanded`）、`collapse(node)` を実装する（research R-12、data-model §4）（T013・T020 の後）
- [X] T023 [US1] `crates/app/src/controller.rs` に `AppState.workspace`・`ws_next_rev`・`ws_opening`・`tree_view` を足し、`dispatch(FileOpenFolder)` → `workspace_flow::open_folder`、`dialog_done` の tag 9 → `on_picked`／キャンセルは何もしない、`notified` の `Notify::DirListed` → `on_dir_listed`、`paint` の順を「`paint_editor_base` → エディタ → `TreeView::paint`（ワークスペースがあるとき、ツリー領域を 1 DIP 内側に）→ `paint_chrome` → 検索バー」に、ツリー領域のクリックで案内文なら `open_folder`、`ctx()` に `workspace_open`・`tree_selection` を入れる。`probe_tree` を実装する。T019 を通す（research R-09、R-12）（T021・T022 の後）
- [X] T024 [US1] `crates/app/src/main.rs` で `ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_WORKSPACE` を読み、`AppHandler::with_perf_workspace(path)` で最初の描画の後に `on_picked` と同じ流れで開く。`ULIDE_PERF_OPEN` はルートの列挙の後に開き、無ければルートを描いた最初の描画の後に `signal_opened`（M-54、AW22）（T023 の後）

**Checkpoint**: フォルダを開いてツリーを見て、マウスで ▸ をクリックして展開できる（MVP）

---

## Phase 4: User Story 2 - ツリーをキーボード・マウスで操作してファイルを開く (Priority: P1)

**Goal**: ↑↓・Home・End・PageUp・PageDown・→←・Enter・ダブルクリック・頭文字・ホイール・スクロールバーで操作し、ファイルをタブで開いてエディタへフォーカスを移す

**Independent Test**: TV04〜TV12・TV14・TV16〜TV18・TV20、AW14・AW15・AW21、E136〜E141

### Tests

- [X] T025 [P] [US2] `crates/ui/src/tree_view.rs` の tests に TV04〜TV12・TV14・TV16〜TV18・TV20 を書く
- [X] T026 [P] [US2] `crates/app/src/file_flow.rs` の tests に「`CmdOpenPath(p, Tree)` の読み込み完了で `OpenLoadedTab` の後に `FocusEditor`」「既に開いているなら `ActivateTab` の後に `FocusEditor`」「エラーなら `FocusEditor` なし」「`OpenFrom::User` では出さない」を、controller の tests に AW14・AW15・AW21 を書く

### Implementation

- [X] T027 [US2] `crates/ui/src/tree_view.rs` に `on_key(&KeyEvent, &Tree) -> Option<TreeAction>`（↑↓・Home・End・PageUp・PageDown で選択と `reveal`、→ は展開／最初の子、← は折りたたみ／親、Enter はフォルダの切り替え（A-008）・ファイルの `Open`、`Unreadable` は展開しない）、`on_char(&str, &Tree)`（頭文字ジャンプ：次の兄弟から `fold` で先頭一致、折り返し：M-51）、`on_mouse(&MouseEvent, &Tree, &dyn Window) -> Option<TreeAction>`（クリックで選択、▸▾ の上なら切り替え、ダブルクリックでフォルダの切り替え／ファイルの `Open`、ホイールは `wheel_scroll_lines` 行、縦スクロールバーのつまみのドラッグ・溝のクリック（単位 #2 のエディタと同じ見た目））、`select`・`reveal`・`row_rect` を実装して T025 を通す（research R-08、A-008、A-016）
- [X] T028 [US2] `crates/app/src/file_flow.rs` に `OpenFrom::Tree`・`OpenFrom::QuickOpen` と `Effect::FocusEditor`（`from` が `Tree`／`QuickOpen` の読み込み完了・既存タブの表示の後だけ）を足し、controller の `run_effect` で `shell.set_focus(Area::Editor)` と無効化を行う。T026 の file_flow の部分を通す（research R-11、A-004）
- [X] T029 [US2] `crates/app/src/workspace_flow.rs` に `on_tree_action(TreeAction)`（`Expand`／`Collapse` は T022 の関数、`Open(node)` は `FlowIn::CmdOpenPath(tree.path_of(node), OpenFrom::Tree)`、`OpenFolderDialog` は `open_folder`）を足し、controller の `key_down`（`Shell::on_key_down` が処理しなかったキーでフォーカスが `Area::Tree` なら `TreeView::on_key`）・`char_input`（`Area::Tree` なら `on_char`）・`mouse`（ツリー領域なら `TreeView::on_mouse`、つまみのドラッグ中の `Move`／`Up` もツリーへ）・`cursor_at` を振り分けて T026 の残りを通す（research R-09）（T027・T028 の後）

**Checkpoint**: キーボードだけでツリーを辿ってファイルを開き、そのまま編集できる

---

## Phase 5: User Story 3 - ファイル名で探して開く (Priority: P1)

**Goal**: Ctrl+P で名前一覧を初回に作りながら、ファイル名の部分一致（区別なし）の候補を上位 200 件表示し、Enter で開く。0 件は I-003、ワークスペースなしは I-007

**Independent Test**: Q01〜Q15・Q20・Q22、QO01〜QO15・QO17、AW09〜AW11・AW13・AW19、E142〜E147

### Tests

- [X] T030 [P] [US3] `crates/core/src/workspace/index.rs` の tests に contracts/core-workspace.md §4 の Q01〜Q15・Q17・Q20・Q22 を `FakeFs` で書く（Q22 はテスト内の xorshift で名前 2,000 件 × 検索語 500 個、素朴な全探索と比較）
- [X] T031 [P] [US3] `crates/ui/src/overlays/quick_open.rs` の tests に QO01〜QO15・QO17 を書く
- [X] T032 [P] [US3] controller の tests に AW09〜AW11・AW13・AW19 を書く

### Implementation

- [X] T033 [US3] `crates/core/src/workspace/index.rs` に `NameIndex`・`IndexChunk`・`IndexEntry`・`IndexCursor`・`IndexState`・`Candidate`・`QueryResult`、`scan_slice(fs, rules, cursor, budget, cap)`（幅優先、`is_reparse` のフォルダへ進まない、除外・列挙の失敗を飛ばす、ファイルだけ（A-006）、予算を過ぎたら 1 フォルダの区切りで返す）、`push`（`INDEX_CAP = 1_000_000` で `Truncated`）、`query`／`query_chunks`（`fold` → `str::find`、大きさ 200 の `BinaryHeap` で鍵（前方一致でない・名前の文字数・相対パス）の上位を保つ、`total` は 201 で頭打ち、`hit` は文字の範囲）、`heap_bytes` と定数（`SYNC_QUERY_MAX`・`SLICE_BUDGET`・`CANDIDATE_LIMIT`・`QUERY_MAX_CHARS`）を実装して T030 を通す（data-model §2.5、research R-06・R-07、A-014）
- [X] T034 [US3] `crates/app/src/workers.rs` に `Job::IndexSlice { rev, rules, cursor }`・`Notify::IndexChunk { rev, chunk, cursor, truncated }`（`scan_slice(…, SLICE_BUDGET, …)`、`cancels` に登録しフォルダごとに確認）と `Job::QueryIndex { req, chunks, term }`・`Notify::QueryDone { req, result }` を足し、workers の tests に「スライスが予算で返る」「取り消し」「QueryIndex の結果が query と同じ」を書く（data-model §4.1、research R-01）（T033 の後）
- [X] T035 [US3] `crates/ui/src/overlays/quick_open.rs` に `QuickOpen`（`input: TextInput::new(QUICK_OPEN_INPUT, 260)`、`open`・`set_results(QueryResult, &NameIndex, reason: QueryChanged|IndexGrew)`（選択の扱い：A-012）・`set_status`・`on_key`（↑↓・PageUp・PageDown・Enter・Esc・Ctrl+P、それ以外は入力欄へ。IME の変換中は入力欄）・`on_char`・`ime`・`on_mouse`（候補のクリックで `Open`、画面外の `Down` で `CloseAndPass`：A-010）・`paint`（矩形：幅 `min(600, クライアント幅 − 32)`・エディタ上端 + 8・中央、影 2 DIP・枠 `focus_border`・背景 `chrome_bg`、候補 26 DIP × 最大 12 行、名前の一致部分は `focus_border` の色（A-007）・相対フォルダは `line_number`、件数欄 22 DIP、0 件は I-003）・`probe`）と `QuickOpenAction = Open(CandidateRef) | Close | CloseAndPass | QueryChanged(String)` を実装して T031 を通す（data-model §3.2、research R-10）
- [X] T036 [US3] `crates/app/src/workspace_flow.rs` に `quick_open`（ワークスペースが無ければ `NOTICE_I007` をステータスバーに 5 秒、あれば `QuickOpen::open`・`prev_area` を記録・名前一覧が無ければ `NameIndex::new` と最初の `IndexSlice`）、`on_index_chunk`（`rev` が一致すれば `push`、表示中なら候補を求め直し（`IndexGrew`）・`mark_perf(Candidates)`、`cursor` があり `Truncated` でなければ次の `IndexSlice`、完了で `mark_perf(IndexDone)`。画面を閉じていても続ける：A-009）、`query(term)`（`len ≤ SYNC_QUERY_MAX` なら同期、超えたら `QueryIndex` と最新の `req`）、`on_query_done`（古い `req` を捨てる）、`open_candidate`（ルート＋相対フォルダ＋名前 → `CmdOpenPath(_, QuickOpen)`）を実装する（research R-07、R-10）（T033〜T035 の後）
- [X] T037 [US3] `crates/app/src/controller.rs` に `AppState.quick_open` を足し、`dispatch(FileQuickOpen)` → 表示中なら閉じる／でなければ `workspace_flow::quick_open`、`key_down` の先頭（単位 #7 の検索バーより前）で表示中なら `QuickOpen::on_key`（Alt+F4・F6 だけ従来へ通し、他は捨てる）、`char_input`・`ime`・`ime_char_rect`・`mouse`（`CloseAndPass` は閉じた後に同じイベントを従来の経路へ）の振り分け、閉じたら `prev_area` へフォーカスを戻す、`paint` の最後で `QuickOpen::paint`、`notified` の `IndexChunk`・`QueryDone`、`probe_quick_open` を実装して T032 を通す（research R-09）（T036 の後）

**Checkpoint**: Ctrl+P で「main」と打って Enter で開ける（AC-019）

---

## Phase 6: User Story 4 - 別のフォルダに切り替える・開けないフォルダ (Priority: P2)

**Goal**: 別のフォルダを開くとツリーと名前一覧が置き換わりタブは残る。開けなければ E-201 で元のまま。同じフォルダは読み込み直し

**Independent Test**: AW04〜AW07、E148〜E150

- [X] T038 [P] [US4] controller の tests に AW04〜AW07 を書く
- [X] T039 [US4] `crates/app/src/workspace_flow.rs` の `on_dir_listed` に、開く途中のルートの `Err` → E-201（`request_dialog(Task { icon: Error, main: E201_MAIN(path), content: cause_text(kind, code) })`、tag `WS_ERROR_TAG = 10`、probe の `dialog="E-201"`・`dialog_kind`）で `workspace` を変えない処理、置き換え時に前のワークスペースの `ListDir`・`IndexSlice` の `cancels` を立てて `rev` の違う結果を捨てる処理（FR-005）、同じフォルダの選択で作り直す処理（展開状態を保たない、名前一覧を捨てる：FR-004）、置き換え時に表示中の `QuickOpen` を閉じる処理を足して T038 を通す（research R-12、FR-002〜005）
- [X] T040 [US4] `crates/app/src/controller.rs` の `dialog_done` に tag 10（E-201 の OK）を足し、ダイアログの FIFO（`PendingDialog`）に `id = "E-201"` を積む（既存の E-10x と同じ）（T039 の後）

**Checkpoint**: A → B → 開けないフォルダ → A の順に切り替えても、タブとツリーが期待どおり

---

## Phase 7: User Story 5 - 読み取り権限の無いフォルダを含むワークスペース (Priority: P2)

**Goal**: 読めないフォルダは「（読み取り不可）」のグレーで展開できず、名前一覧の作成は飛ばして続く

**Independent Test**: W04・W05・Q09・TV14、E151

- [X] T041 [P] [US5] `crates/app/src/controller.rs` の tests に「`deny_dir` のフォルダを展開 → `Unreadable`・行に『（読み取り不可）』・2 回目の展開で列挙しない」「同じワークスペースで Ctrl+P → `Complete` まで進み、読めないフォルダの中は候補にならない」を書く
- [X] T042 [US5] `crates/app/src/workspace_flow.rs` の `on_dir_listed` で、ルート以外の `Err(PermissionDenied|NotFound|Io)` を `Tree::finish_load(Err)` に渡して `Unreadable` にし、ダイアログを出さない（A-005）。`crates/ui/src/tree_view.rs` の描画で `Unreadable` の行を `line_number` の色＋ `TREE_UNREADABLE` にする（T020 で未対応なら）。T041 を通す（FR-012、FR-014）

**Checkpoint**: 読めないフォルダがあっても他の表示・検索が続く（AC-020）

---

## Phase 8: User Story 6 - 大きなフォルダでも止まらず、使わなければ何もしない (Priority: P2)

**Goal**: 20,000 項目の展開・10 万ファイルの一覧の作成の間も入力が止まらず、一覧の作成中もツリーの展開を待たせない。起動時・放置時は何もしない。メモリは 1 件 64 バイト以下

**Independent Test**: W03・Q16・Q21・AW12・AW20、E153・E155・E156・E158、treeperf の TP2〜TP5

- [X] T043 [P] [US6] `crates/core/src/workspace/index.rs` の tests に Q16（`FakeFs` で 2,000,000 件相当：フォルダ 2,000 × 1,000 件を遅延生成する `FakeFs` の補助で作り、`len == 1_000_000`・`Truncated`）と Q21（10 万件・名前平均 12 バイト・1,000 フォルダで `heap_bytes()/100_000 ≤ 64`）を書いて通す（T033 の実装を必要なら直す）
- [X] T044 [P] [US6] controller の tests に AW12（一覧の作成中に展開した `ListDir` が次の `IndexSlice` より先に処理される：Scan レーンの FIFO と、UI が結果を受けてから次のスライスを出すこと）と AW20（101,000 件の一覧で入力 → `QueryIndex`、古い `req` の `QueryDone` は捨てる）を書いて通す
- [X] T045 [US6] `crates/app/src/workspace_flow.rs` の `on_dir_listed` で、1 回の `notified` が処理する塊の量を既存の `NOTIFY_BUDGET`（8 ms）に収める（塊の途中で予算を超えたら残りの通知は次の `notified` へ回す）ことと、塊を足すたびに無効化するのはツリー領域だけであることを確かめ、20,000 項目の `FakeFs` で `notified` 1 回あたりの時間をテストで記録する（NFR-009、R-04）
- [X] T046 [US6] `crates/app/src/controller.rs` の tests に AW18 の続き（ワークスペースを開いただけで名前一覧が作られない、`IndexSlice` が出ない、Scan レーンは `ListDir` の後に待機のみ）と「一覧の完了後に追加のジョブ・無効化が無い」を書いて通す（FR-033、A-009）

**Checkpoint**: 大きな規模でも応答し、使わなければ何もしない

---

## Phase 9: User Story 7 - IDE で保存した新しいファイルがツリーと一覧に現れる (Priority: P3)

**Goal**: 名前を付けて保存でワークスペース内に作ったファイルが、読み込み済みの親フォルダと作成済みの名前一覧に反映される。単位 #9 が使う反映の部品を公開する

**Independent Test**: W12〜W14・Q18・Q19、AW16・AW17、E154

- [X] T047 [P] [US7] `crates/core/src/workspace/tree.rs` の tests に W12〜W14、`crates/core/src/workspace/index.rs` の tests に Q18・Q19 を書く
- [X] T048 [US7] `crates/core/src/workspace/tree.rs` に `reload_begin`・読み込み直しの完了（子の一覧の差し替え、展開状態と選択の引き継ぎ、`garbage` の計数と半分を超えたら作り直し）・`node_by_path` を、`crates/core/src/workspace/index.rs` に `insert(rel_dir, name)`・`remove(rel_dir, name)`（`Arc::make_mut`、削除は墓標）を実装して T047 を通す（data-model §2.3・§2.5、research R-13）
- [X] T049 [US7] controller の tests に AW16・AW17 を書き、`crates/app/src/workspace_flow.rs` に `note_created(path)`（ルートの中で、親が `Loaded` なら `Job::ListDir` で読み込み直し、名前一覧があれば `insert`）、`crates/app/src/controller.rs` の `on_save_finished` で `save_as` のときに呼ぶ処理を足して通す（FR-031、A-002）（T048 の後）

**Checkpoint**: 保存直後にツリーと Ctrl+P の候補に新しいファイルが出る

---

## Phase 10: Polish & Cross-Cutting Concerns

- [X] T050 [P] 設計書に plan「設計書との差分」を 1〜2 行ずつ注記する：`docs/02_Detailed_Design/11_Module_Design/M-003_workers.md` §4（スライス）、`M-011_workspace.md` §4.2・§4.7・§5・§6、`M-020_platform.md` §5（`DirEntry`、`mark_perf`、probe）、`M-028_win32_fs.md` §4.4、`M-031_ui_tree_view.md` §4.2・§5（`TreeAction`）、`M-033_ui_overlays.md` §4.1、`M-037_perf_harness.md` §3・§4.5、`docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md` §2.1（自然順）、`SCR-002_ファイル名検索.md` §1（強調の色：A-007）、`docs/02_Detailed_Design/11_Module_Design/00_Module_Common.md`（M-54 の実装）
- [X] T051 [P] `cargo clippy --workspace -- -D warnings` と `cargo fmt --check` を通し、`crates/core/src/workspace*`・`crates/ui/src/tree_view.rs`・`crates/ui/src/overlays/quick_open.rs`・`crates/app/src/workspace_flow.rs` の公開項目に設計書の ID を含む短い doc コメントを付ける
- [X] T052 `cargo test --workspace` を通し、件数を記録する（開始時の件数との差：X・O・W・Q・D・TV・QO・K・AW の合計）
- [X] T053 quickstart.md §4 の手動確認を行い、結果を `specs/008-workspace-file-tree/e2e-report.md` に記録する（2026-11-30：6 項目とも E2E の同等のステップ E134〜E158 で自動化して PASS。このリポジトリそのものは開いていない。e2e-report.md §4.3）

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを起動し、`SendInput` で操作して画面の取り込み・probe・プロセスの計測値で受入条件を確かめる（憲章「開発フローと品質ゲート」：Playwright は使わない）。手順と期待は [contracts/perf-cli.md](contracts/perf-cli.md) §2〜§5。

- [X] T054 [P] `crates/perf/src/fixtures.rs` に `ws_a`・`ws_b`・`ws_deny`・`ws_noaccess`・`ws_link`（`cmd /c mklink /J`）・`ws_100k`（初回だけ、内容のハッシュで再利用）・`s2`（M-037 §4.5：シード `0x5EED_0001`、`.rs` 100 個・約 10,000 行・3 階層・1,000 行の `src\big.rs`、生成物のハッシュを記録）の生成を、`crates/perf/src/probe.rs` に `"tree"`・`"quick_open"`・`"marks"` の読み取りを、`crates/perf/src/dialog.rs` にフォルダ選択の Enter の再送（500 ms 後もダイアログが残っていればもう一度 Enter：R-14）を、`crates/perf/src/main.rs` に `e2e --only tree`・`treeperf`・`idle --s2`・`latency --s2` の引数とその解析のテストを足す
- [X] T055 [P] [US1] `crates/perf/src/e2e_tree.rs` に E134・E135（AC-015・AC-018 の既定の部分、US1-1・2・6）を実装する
- [X] T056 [P] [US2] `crates/perf/src/e2e_tree.rs` に E136〜E141（US2-1〜4・7・8、A-004・A-008）を実装する
- [X] T057 [P] [US3] `crates/perf/src/e2e_tree.rs` に E142〜E147（AC-019、AC-018 の既定の部分、US3-1〜6・9、A-007・A-010）を実装する
- [X] T058 [P] [US4] `crates/perf/src/e2e_tree.rs` に E148〜E150・E157（AC-016・AC-017、US4-1〜4、A-011。E149 は `DenyGuard` で必ず ACL を戻す）を実装する
- [X] T059 [P] [US5] `crates/perf/src/e2e_tree.rs` に E151（AC-020、US5-1・2）と E152（S-13）を実装する
- [X] T060 [P] [US6] `crates/perf/src/e2e_tree.rs` に E153・E155・E156・E158（US6-1〜5、NFR-009 の応答なし 0 回、放置の CPU 時間 ≤ 5 ms、A-009）を実装する
- [X] T061 [P] [US7] `crates/perf/src/e2e_tree.rs` に E154（US7-1・2）を実装する
- [X] T062 [P] [US6] `crates/perf/src/treeperf.rs` に TP1〜TP5（contracts/perf-cli.md §3：`marks` と `SendInput` 直前の QPC の差、`ULIDE_PERF_INPUT_LOG` の入力遅延、`SendMessageTimeout(WM_NULL, 100 ms)`、PWS）と、`crates/perf/src/latency.rs`・`main.rs` に `idle --s2`・`latency --s2`（`ULIDE_PERF_WORKSPACE=s2`、`ULIDE_PERF_OPEN=s2\src\big.rs`）を実装する
- [X] T063 Release ビルドで `ulide-perf e2e --only tree`（E134〜E158）と `ulide-perf e2e`（E01〜E158）を実行し、すべて合格することを確かめる。失敗したら原因を直して再実行し、結果（各ステップの合否・取り込み画像の場所）を `specs/008-workspace-file-tree/e2e-report.md` に記録する（2026-11-30：tree 25/25、全体 147/147。harness の修正：フォルダ選択の名前欄・E154 の F6・E155・E156 の温かいキャッシュ・E12 の対象キー。IDE 本体の修正なし。e2e-report.md §4.1）
- [X] T064 基準機で `ulide-perf treeperf`・`idle --s2`・`latency --s2`・`startup`・`idle`（S1）と exe の大きさを測り、spec SC-008〜SC-014 の合否と値（`tree_expand_small_p95_ms`・`tree_first_chunk_ms`・`tree_full_ms`・`index_build_ms`・`index_build_cold_ms`・`query_p95_ms`・`tree_20k_delta_mb`・`index_100k_delta_mb`・`after_replace_mb`・S2 の PWS・CPU・入力 p95・コールド起動の中央値・exe の増分）を `specs/008-workspace-file-tree/e2e-report.md` に記録する。基準を超えたら憲章 原則 I の削減策の順で直す（基準を緩めない）（2026-11-30：すべて合格。TP5 はフォルダ選択ダイアログが残す PWS を基準に含めるよう harness を直した。exe 1,385,472 B。e2e-report.md §4.2）
- [X] T065 `quality-gate` を通し、`NOT READY` なら直して再実行する（2026-11-30：READY WITH UNCHECKED ITEMS。fmt・clippy・test は PASS、関連する過去の教訓なし、差分が大きく別セッションのレビューは実行できず未確認。実アプリの E2E の後にもう一度通し、同じく READY WITH UNCHECKED ITEMS。e2e-report.md §1）

**Checkpoint**: 全ストーリーの受入条件と性能の基準が実アプリで確かめられた

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**：単位 #1〜#7 の完了が前提。
- **Foundational (Phase 2)**：Setup の後。core（T003〜T008、T011、T012）と platform（T009、T010）は単位 #5〜#7 の完了を待たずに書ける。すべてのストーリーを止める。
- **US1 (Phase 3)**：Foundational の後。MVP。
- **US2 (Phase 4)**：US1 の `TreeView`・`workspace_flow`（T020〜T023）の後。
- **US3 (Phase 5)**：Foundational と US1 の T023（`AppState.workspace`）の後。US2 とは独立（T028 の `OpenFrom::QuickOpen` を共有するので、先に入れた側が足す）。
- **US4・US5 (Phase 6・7)**：US1 の後（US3 があると AW04〜AW07 の名前一覧の部分を確かめられる。無ければその部分は後で）。
- **US6 (Phase 8)**：US1・US3 の後。
- **US7 (Phase 9)**：US1 の後（名前一覧への追加は US3 の後）。
- **Polish (Phase 10)**：全ストーリーの後。
- **Verification（最終）**：Polish の後。T054 は Phase 2 の T015・T016 の後なら先に書いてよい。

### Within Each User Story

- テストを先に書いて失敗を確かめる → core → ui → app（workers → workspace_flow → controller）の順。

### Parallel Opportunities

- Phase 2：T003・T004・T005・T006（別ファイルのテスト）、T007・T008（別ファイル）、T014・T015・T017。
- US1：T018・T019。US2：T025・T026。US3：T030・T031・T032。
- Final：T054〜T062（`e2e_tree.rs` の関数は 1 ファイルなので、並行するなら関数ごとに担当を分けて最後にまとめる）。

---

## Parallel Example: User Story 3

```text
Task: "T030 [US3] Q01〜Q15・Q17・Q20・Q22 in crates/core/src/workspace/index.rs"
Task: "T031 [US3] QO01〜QO15・QO17 in crates/ui/src/overlays/quick_open.rs"
Task: "T032 [US3] AW09〜AW11・AW13・AW19 in crates/app/src/controller.rs の tests"
```

---

## Implementation Strategy

### MVP First（User Story 1）

1. Phase 1・2 を終える（core の判定・列挙・ワーカー・測定の窓口）。
2. Phase 3（US1）：フォルダを開いてツリーを見て、▸ のクリックで展開できる。
3. **STOP and VALIDATE**：AW01〜AW03、E134・E135。

### Incremental Delivery

1. US1 → US2（キーボードでツリーを辿って開く）→ US3（Ctrl+P）で P1 がそろう（AC-015・AC-018 の既定・AC-019）。
2. US4・US5（AC-016・AC-017・AC-020）→ US6（規模と軽さ：TP1〜TP5、S2）→ US7（保存の反映、単位 #9 の土台）。
3. 各ストーリーの後に `cargo test --workspace` と対応する E2E を回し、既存の E01〜E133 が後退していないことを確かめる。

---

## Notes

- [P] は別ファイル・未完了タスクへの依存なし。
- E2E の番号は E134〜E158（単位 #1〜#4：E01〜E79、#5：E80〜E99、#6：E100〜E114、#7：E115〜E133）。次の単位は E159 から。
- 単位 #9 が使う部品（`Tree::reload_begin`・`node_by_path`、`NameIndex::insert`／`remove`、`TreeView::select`／`reveal`／`row_rect`、`CommandContext.tree_selection`、`layout_owner` の `0xFFFF_FF04` の予約）はこの単位で公開する。ツリーの作成・名前変更・削除・コンテキストメニュー・名前入力は作らない（A-003）。
- 除外の設定（`workspace.exclude`）の読み込みは単位 #13（A-001）。外部変更の反映は単位 #10（A-002）。
- コミットはタスクの論理的なまとまりごと（利用者の指示があるとき）。
