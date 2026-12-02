---
description: "Task list for 009-tree-file-ops（ツリーからのファイル操作：作成・名前変更・削除）"
---

# Tasks: ツリーからのファイル操作：作成・名前変更・削除

**Input**: Design documents from `specs/009-tree-file-ops/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1〜#8 の全タスクが完了し、`ulide-perf e2e` の E01〜E158 が合格していること**（単位 #7 の `TextInput`、#8 の `Tree`・`TreeView`・`TreeAction`・`NameIndex`・`Workspace`・`Job::ListDir`・`ULIDE_PERF_WORKSPACE`・probe の `tree` を使う）。Phase 2 の core（`name`・`delete`・`tabs`）と platform の 4 メソッド・`Recycle`・`FakeRecycle`・`Win32Recycle` は単位 #2〜#4 のコードだけに依存するので、単位 #7・#8 の完了を待たずに書いてよい（plan「実装の要点」1）。

**Tests**: 含める。憲章 原則 IV、spec FR-031・SC-007（BRL-009 は NFR-019 の対象）。表駆動テストの正は [contracts/core-fileops.md](contracts/core-fileops.md)（NV01〜NV26、DL01〜DL12、TT01〜TT12、W17〜W20、Q23〜Q27）、[contracts/platform-fileops-recycle.md](contracts/platform-fileops-recycle.md)（FX01〜FX14、RB01〜RB08）、[contracts/ui-app-fileops.md](contracts/ui-app-fileops.md)（K62〜K67、CM01〜CM09、TN01〜TN20、WF01〜WF28）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ probe、**E159〜E183**）で確かめる。

**Organization**: ユーザーストーリー（US1＝作成、US2＝使えない名前の拒否、US3＝名前変更とタブの追従、US4＝確認してごみ箱へ、US5＝完全削除の再確認、US6＝OS の拒否とツリーの一致、US7＝コンテキストメニュー・パスのコピー、US8＝止まらず何も残らない）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32`（`fs.rs` の 4 メソッド・`recycle.rs`）と `ulide-perf` だけ。
- 新しい crate（dev-dependency を含む）を追加しない。`windows` の feature の追加は T003 で不足が分かった場合だけ、判定記録（`docs/decisions/`）と一緒に行う。常駐のスレッド・タイマーを足さない（ごみ箱への移動の STA スレッドは操作の間だけで `join` する）。
- UI スレッドでディスク I/O を呼ばない（作成・名前変更・削除・`stat` は `Lane::Io`、読み込み直しは `Lane::Scan`）。
- **確認なしの完全削除を起こさない**：`delete_permanent` を呼ぶ経路は SCR-013（タグ 13）の承認の後だけ。`Win32Recycle` は「ごみ箱へ移動できない」と判定したら何も削除せずに `CannotRecycle` を返す（ASM-022、FR-015）。
- 名前・パス・確認の文言を probe・ログ・測定記録・ディスクに書かない（原則 V、FR-030）。エラーログは種類と OS のコードだけ。
- 単位 #1〜#8 の既存の契約は変えない。トレイトへの追加は既定の実装付き（`FsOps` の 4 メソッドは既存の実装すべてに足す）。既存のテストが通ることを毎回確かめる。
- `specs/001`〜`008` のファイルは編集しない。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US8

---

## Phase 1: Setup（前提の確認と試作）

**Purpose**: 既存の構成と単位 #7・#8 の実装を確かめ、実機に依存する 2 点を製品コードの前に試作で決め、空のモジュールを用意する

- [X] T001 `cargo build --release` と `cargo test --workspace` が通り、`ulide-perf e2e` の E01〜E158 が合格していることを確かめ、次の現在の形を読んで差し込み位置を決める：`crates/app/src/controller.rs` の `ctx()`・`dispatch`・`key_down`・`char_input`・`ime`・`mouse`・`notified`・`dialog_done`・`on_save_finished`・フォーカスの変化の扱い、`crates/app/src/workers.rs` の `Job`・`Notify`・`Workers::new`、`crates/app/src/workspace_flow.rs`（単位 #8：`on_dir_listed`・`note_created`・`expand`）、`crates/app/src/file_flow.rs` の `DialogTag::to_u32`（使用済みのタグ。11〜14 が空いていること：A-028）、`crates/core/src/workspace/tree.rs` の `reload_begin`（同じ名前の子を項目ごと引き継ぐか：R-04）、`crates/core/src/workspace/index.rs` の `insert`・`remove`、`crates/ui/src/tree_view.rs` の `TreeAction`・`select`・`reveal`・`row_rect`、`crates/ui/src/overlays/text_input.rs`（単位 #7）、`crates/ui/src/shell.rs` の `PopupOwner`・`on_menu_result`、`crates/platform/src/ui.rs` の `layout_owner`（`0xFFFF_FF04` が予約のまま空いていること）
- [X] T002 `prototype/tree-ops/`（配布物に含めない新しい試作。`prototype/phase0` と同じく workspace の外）で次を試し、`prototype/tree-ops/RESULTS.md` に記録し、結果を [research.md](research.md) の R-02・R-12 と [contracts/perf-cli.md](contracts/perf-cli.md) §1 に反映する：(1) `subst X: <一時フォルダ>` のドライブで `SHQueryRecycleBinW("X:\")` が失敗するか、`IFileOperation` の `PreDeleteItem` に `TSF_DELETE_RECYCLE_IF_POSSIBLE` が立たないか（どちらかで `CannotRecycle` にできれば E172・E173 で使う。できなければ SKIP の方針を確定）(2) スタック 256 KiB の STA スレッドで 10,000 ファイルのフォルダをごみ箱へ移動できるか（だめなら 1 MiB）(3) 初回の移動の前後のプライベートワーキングセットの差と、移動後のスレッドの数（TO8・TO9 の見通し）(4) ごみ箱フォルダの列挙・元の場所の取得・「元に戻す」・完全な削除で後始末できるか（R-12）。試作の後に試験用の項目がごみ箱に残っていないこと、`subst /d` で外したことを確かめる
- [X] T003 `crates/platform-win32/src/recycle.rs` の骨組み（`IFileOperation`・`IFileOperationProgressSink`・`SHQueryRecycleBinW`・`SHCreateItemFromParsingName` の `use` と `#[implement(IFileOperationProgressSink)] struct ProgressSink` の空の実装）で `cargo check -p ulide-platform-win32` を通し、既存の `windows` の feature で足りることを確かめる。足りなければ必要な feature だけを `crates/platform-win32/Cargo.toml` に足し、`docs/decisions/` に BP-102 の判定記録（exe の大きさ・起動時間への影響、OS 直接利用であること）を書く（R-01、A-021）
- [X] T004 [P] 空のモジュールを作ってビルドを通す：`crates/core/src/workspace/name.rs`・`crates/core/src/workspace/delete.rs`（`crates/core/src/workspace.rs` に `pub mod name; pub mod delete;`）、`crates/app/src/tree_ops.rs`（`crates/app/src/main.rs` に `mod tree_ops;`）、`crates/perf/src/recyclebin.rs`・`crates/perf/src/e2e_ops.rs`・`crates/perf/src/treeopperf.rs`（`crates/perf/src/main.rs` に `mod`）

---

## Phase 2: Foundational（判定・タブ・OS の操作・ジョブ・文言・コマンド・測定の土台）

**Purpose**: すべてのストーリーが使う core の判定とデータの更新、`FsOps` の 4 メソッド・`Recycle`、Io レーンのジョブ、文言、コマンドの有効・無効、probe

**⚠️ CRITICAL**: この Phase が終わるまでストーリーの作業を始めない

### Tests（先に書き、失敗することを確認する）

- [X] T005 [P] `crates/core/src/workspace/name.rs` の `#[cfg(test)] mod tests` に contracts/core-fileops.md §1 の NV01〜NV26 を表駆動で書く
- [X] T006 [P] `crates/core/src/workspace/delete.rs` の tests に contracts/core-fileops.md §2 の DL01〜DL08 を書く（偽の `Paths` と小さな `Tabs`）
- [X] T007 [P] `crates/core/src/tabs.rs` の tests に contracts/core-fileops.md §3 の TT01〜TT12 を書く
- [X] T008 [P] `crates/platform/src/fake.rs` の tests に contracts/platform-fileops-recycle.md の FX01〜FX06・RB01〜RB03 を書く

### Implementation

- [X] T009 [P] `crates/core/src/workspace/name.rs` に `NameReason`・`validate(siblings, name, renaming_from, parent_path_utf16)`（data-model §2.1 の順：空 → 使えない文字 → 予約名 → 末尾 → 重複（`search::fold`、`renaming_from` と fold が同じなら許す）→ 長さ（UTF-16 で 255、フルパス 32,767）。前後の空白は取り除かない）を実装して T005 を通す（research R-05、A-016、M-24）
- [X] T010 [P] `crates/core/src/workspace/delete.rs` に `DeletePlan`・`plan(target, is_dir, &Tabs, &dyn Paths)`（未保存のタブを区切り文字までの前方一致で数える）・`DeleteStep`・`decide(confirmed, recyclable)` を実装して T006 を通す（data-model §2.2、research R-06、BRL-010）
- [X] T011 [P] `crates/core/src/tabs.rs` に `Tab.missing`・`TabDisplay.missing`・`Tabs::on_path_renamed(old, new, paths)`・`tabs_under`・`mark_missing`・`clear_missing` を足し、`on_saved` で `missing = false`、`Tab::needs_close_confirm` を `is_dirty() || missing` にして T007 と既存の t24 を通す（data-model §2.3、research R-08、M-22、A-005）
- [X] T012 `crates/platform/src/fs.rs` に `FsOps::create_file`・`create_dir`・`rename`・`delete_permanent` と `RecycleOutcome`・`trait Recycle` を足し（既存の全実装に足す）、`crates/platform/src/fake.rs` の `FakeFs` に 4 メソッド・`set_readonly`・`lock`・`fail_op`、`FakeRecycle`（台本・`recycled()`・`calls()`）を実装して T008 を通す（data-model §1.1〜§1.3）
- [X] T013 `crates/platform-win32/src/fs.rs` に 4 メソッド（`CreateFileW(CREATE_NEW)`・`CreateDirectoryW`・`MoveFileExW(…, 0)`・明示的なスタックの深さ優先の `delete_permanent`：再解析ポイントは中へ進まずリンク自体を消す、読み取り専用の属性は外さない、最初の失敗で止める）と `crates/platform-win32/src/error.rs` の `map_error` の追加（`ERROR_FILE_EXISTS`・`ERROR_ALREADY_EXISTS` → `AlreadyExists`、`ERROR_SHARING_VIOLATION`・`ERROR_LOCK_VIOLATION` → `Locked`、`COPYENGINE_E_*`：IF-004 §4）を実装し、tests に FX07〜FX14（一時フォルダ。FX14 の `icacls /deny (W)` は必ず外す）を書いて通す（contracts/platform-fileops-recycle.md §1、I-13）（T012 の後）
- [X] T014 `crates/platform-win32/src/recycle.rs` に `Win32Recycle::move_to_recycle`（`SHQueryRecycleBinW` の事前検査 → T002 で決めたスタックの STA スレッドで `IFileOperation`（IF-004 §3 のフラグ）・`ProgressSink::PreDeleteItem` の検出 → `CoUninitialize` → `join`、パニックは `Internal`）を実装し、tests に RB04〜RB08（RB04・RB05 はごみ箱の試験用の項目を後始末する補助をテスト内に持つ。RB07 は T002 で `subst` が使えた場合だけ、使えなければ `#[ignore]` と理由）を書いて通す（contracts/platform-fileops-recycle.md §2、research R-01・R-02、A-021・A-022）（T002・T003・T012 の後）
- [X] T015 `crates/app/src/workers.rs` に `Job::CreateEntry`・`RenameEntry`・`RecycleEntry`・`DeletePermanent` と `Notify::OpDone`・`RecycleDone`（`Lane::Io`。操作の後に `check` のパスを `stat` して `affected` を作る：A-011）を足し、`Workers::new` に `Arc<dyn Recycle>` を足す（`crates/app/src/main.rs` で `Win32Recycle`、テストは `FakeRecycle`）。workers の tests に「作成・名前変更・削除の結果」「`affected` の実在」「Io レーンで `Load` → `RenameEntry` の順に通知が届く」「パニックで `Internal`」を書く（data-model §4.1、research R-03、A-023）（T012 の後）
- [X] T016 [P] `crates/ui/src/messages.rs` に `e202(name, reason)`（§3.2.4 の理由、`TooLong`＝「名前が長すぎます。」）・`e203(name, op, kind, code)`・`c007(&DeletePlan)`・`c008(&DeletePlan)`・`TREE_DELETING`（「削除中…」）・`TAB_MISSING`（「[ディスク上に無し]」）・ツリーのメニューの 6 項目の文言・確認のボタン（「ごみ箱へ移動(&D)」「完全に削除する(&D)」「キャンセル」）を足し、contracts/core-fileops.md §2 の DL09〜DL12 と文言のテストを書いて通す（data-model §3.3、research R-13）
- [X] T017 [P] `crates/platform/src/ui.rs` に `layout_owner::TREE_NAME_INPUT = 0xFFFF_FF04`（表の予約の行を「単位 #9：ツリーの名前入力」にし、`text_owners_never_collide_with_other_owners` に足す）、`PerfMark::TreeOp`、`TreeProbe.op`・`editing: Option<NameEditProbe>`、`TreeRowProbe.state` の `"deleting"`、`TabProbe.missing`・`tooltip_dir`、ポップアップの probe（`owner`・項目の ID と有効）を足す（data-model §1.4、contracts/perf-cli.md §5）
- [X] T018 `crates/platform-win32/src/perf.rs` に probe の JSON の追加（`tree.op`・`editing`・行の `deleting`・`tabs[].missing`・`tooltip_dir`・`popup`・`dialog_folder`・`dialog_unsaved`・`dialog_reason`・`clipboard_len`・`marks.treeop`）と `crates/platform-win32/src/window.rs` の `mark_perf(TreeOp)` を足し、JSON のテストを書く（T017 の後）
- [X] T019 [P] `crates/ui/src/command.rs` に `Command::TreeOpen`・`TreeCopyPath`（`ALL` は 39、名前 `tree.open`・`tree.copy_path`）、`CommandContext.tree_busy`・`tree_selection_is_file` を足し、`TreeNewFile`・`TreeNewFolder`・`TreeRename`・`TreeDelete`・`TreeOpen`・`TreeCopyPath` を `is_available` に入れ、`is_enabled` を data-model §3.2 の表にする。contracts/ui-app-fileops.md の CM01〜CM04・CM09 を `command.rs` の tests に、K62〜K67 を `crates/ui/tests/keymap.rs` に、CM05（メニュー［ワークスペース］の 4 項目）を `crates/ui/tests/menus.rs` に書いて通す（既存の `enabled_set_for_this_unit` などの期待も更新）（research R-10・R-11、A-001・A-015・A-027）
- [X] T020 `crates/core/src/workspace/tree.rs` の tests に contracts/core-fileops.md §4 の W17〜W20 を書き、`rename_node`（名前だけ付け替え、古い名前は `garbage`、親の子を並べ直す）・`set_deleting`・`sibling_after_removal` を実装する。T001 で `reload_begin` が同じ名前の項目を子・展開状態ごと引き継がないと分かった場合は、引き継ぎを足して W17 を通す（data-model §2.4、research R-04、A-024）

**Checkpoint**: 名前の検証（NV）・削除の判定（DL）・タブ（TT）・OS の操作（FX・RB）・ジョブ・文言・コマンド・probe・ツリーの更新（W17〜W20）が揃った

---

## Phase 3: User Story 1 - ツリーで新しいファイル・フォルダを作る (Priority: P1) 🎯 MVP

**Goal**: Ctrl+Alt+N／Ctrl+Alt+Shift+N で選択中のフォルダの子の先頭に名前入力を出し、Enter で空のファイル・フォルダを作ってツリーに表示・選択し、ファイルはタブで開く

**Independent Test**: TN01〜TN03・TN07・TN08・TN10・TN11・TN13・TN19・TN20、WF01〜WF03・WF20・WF26・WF27、E159〜E162

### Tests

- [X] T021 [P] [US1] `crates/ui/src/tree_view.rs` の tests に contracts/ui-app-fileops.md §3 の TN01〜TN03・TN07・TN08・TN10・TN11・TN13・TN19・TN20 を書く
- [X] T022 [P] [US1] `crates/app/src/tree_ops.rs` の tests（または controller の tests）に WF01〜WF03・WF20・WF26・WF27 を `FakeFs`・`FakeRecycle`・`FakeWindow` で書く

### Implementation

- [X] T023 [US1] `crates/ui/src/tree_view.rs` に `NameEdit`・`EditTarget`・仮の行（`RowRef.flags` の `EDIT_ROW`）、`begin_new(parent, kind, &Tree)`（仮の行を差し込み `reveal`、`TextInput::new(TREE_NAME_INPUT, 255)`）、名前入力中の `on_key`／`on_char`／`on_ime`／`on_mouse` の振り分け（Enter → `TreeAction::CommitName`、Esc → `CancelName`、IME の変換中は入力欄）、`commit_on_blur`（空なら `CancelName`：A-002）、`end_edit`、`ime_char_rect`、`paint`（名前入力の行に `TextInput::paint`）を実装して T021 を通す（data-model §3.1、research R-09）（T019 の後）
- [X] T024 [US1] `crates/app/src/tree_ops.rs` に `TreeOpState`・`begin_create(kind)`（選択中のフォルダ（ファイルなら親）を展開し、未読み込みなら単位 #8 の `expand` の読み込みの完了を待ってから `begin_new`：A-008）、`commit_name`（`Paths::normalize` したパスで `name::validate` → `Job::CreateEntry`、`tree_op = Running`、`select_after` を記録）、`on_op_done`（作成の成功：名前一覧が作成済みなら `insert`、親の `reload_begin`＋`ListDir`、`tree_op = None`、読み込み直しの完了で `node_by_path(select_after)` を `select`・`reveal`、ファイルなら `CmdOpenPath(_, OpenFrom::Tree)` でタブを開いてエディタへ（A-004、S-30）、フォルダならツリーにフォーカス。作成した名前が除外の対象なら選択は作成先のまま：A-009）、`win.mark_perf(TreeOp)` を実装する（data-model §4.1・§4.2、research R-03・R-04）（T015・T020・T023 の後）
- [X] T025 [US1] `crates/app/src/controller.rs` に `AppState.tree_op` を足し、`ctx()` に `tree_busy`・`tree_selection_is_file` を入れ、`dispatch(TreeNewFile／TreeNewFolder)` → `tree_ops::begin_create`、`key_down`・`char_input`・`ime`・`ime_char_rect`・`mouse` の「ツリー」の枝の先頭で名前入力中なら `TreeView` の名前入力へ、`TreeAction::CommitName`／`CancelName` を `tree_ops` へ、`Shell` のフォーカスが `Tree` から離れたら `commit_on_blur`（`focus_changed(false)` では何もしない：A-002）、`notified` の `Notify::OpDone` を `tree_ops::on_op_done` へ、`probe_tree` の `op`・`editing` を実装して T022 を通す（research R-09・R-11）（T024 の後）

**Checkpoint**: ツリーで新しいファイル・フォルダを作り、ファイルはそのまま編集できる（AC-053）

---

## Phase 4: User Story 2 - 使えない名前を理由付きで拒否する (Priority: P1)

**Goal**: BRL-009 に当たる名前は OS に渡さず E-202 で理由を示し、OK の後は入力を保ったまま名前入力に戻る

**Independent Test**: NV01〜NV26、TN12、WF04・WF05、E163〜E165

- [X] T026 [P] [US2] `crates/ui/src/tree_view.rs` の tests に TN12、`crates/app/src/tree_ops.rs` の tests に WF04・WF05 を書く
- [X] T027 [US2] `crates/app/src/tree_ops.rs` の `commit_name` で検証の失敗を `request_dialog(Task { icon: Error, main: e202(name, reason) })`・タグ `NAME_ERROR_TAG = 11`・probe の `dialog="E-202"`・`dialog_reason` にし（Job は出さない）、`pending_edit_error` に入力を残す。`crates/app/src/controller.rs` の `dialog_done` のタグ 11 で `TreeView::restore_edit`（入力を保ちフォーカスを名前入力へ）を呼び、`crates/ui/src/tree_view.rs` に `restore_edit` を実装して T026 を通す（FR-010・011、research R-13、A-028）

**Checkpoint**: AC-055 の 6 つの名前が理由付きで拒否され、直してやり直せる

---

## Phase 5: User Story 3 - 名前を変更し、開いているタブが追従する (Priority: P1)

**Goal**: F2 で現在の名前を入れた名前入力（拡張子の前までを選択）を出し、確定でディスクの名前を変え、ツリー・タブ・名前一覧を追従させる。未保存の内容は保つ

**Independent Test**: TN04〜TN06・TN09、TT01〜TT05、Q23〜Q27、WF06〜WF08・WF18・WF19、E166〜E168

### Tests

- [X] T028 [P] [US3] `crates/ui/src/tree_view.rs` の tests に TN04〜TN06・TN09、`crates/app/src/tree_ops.rs` の tests に WF06〜WF08・WF18・WF19 を書く
- [X] T029 [P] [US3] `crates/core/src/workspace/index.rs` の tests に contracts/core-fileops.md §5 の Q23〜Q27 を書く

### Implementation

- [X] T030 [US3] `crates/core/src/workspace/index.rs` に `rename_dir(old_rel, new_rel)`（各塊の相対フォルダ表の一致・配下を書き換え、`Arc::make_mut`）と `remove_dir(rel)`（一致・配下の項目を墓標に）を実装して T029 を通す（data-model §2.5、research R-07、A-025）
- [X] T031 [US3] `crates/ui/src/tree_view.rs` に `begin_rename(node, &Tree)`（現在の名前を入れ、最後の `.` の前まで・先頭の `.` だけの名前とフォルダは全体を選択：A-003）と、名前入力中は折りたたみ・展開・開く・ダブルクリックを返さない処理（A-001）を実装して T028 の TN を通す
- [X] T032 [US3] `crates/app/src/tree_ops.rs` に `begin_rename`（`dispatch(TreeRename)` から）、`commit_name` の名前変更（完全に同じ名前なら何もせず閉じる：A-002、検証は `renaming_from` 付き → `Job::RenameEntry`）、`on_op_done` の名前変更の成功（`Tree::rename_node` → `Tabs::on_path_renamed` → タブバー・タイトルの更新（拡張子が変わったら表示の言語を判定し直す：A-012、単位 #6 が入っていれば）→ 名前一覧：ファイルは `remove`＋`insert`、フォルダは作成済みなら `rename_dir`・作成中なら `index = None`（A-010）→ 親の読み込み直し → 完了で改名した項目を選択）を実装する（research R-04・R-07・R-08）（T030・T031 の後）
- [X] T033 [US3] `crates/app/src/controller.rs` の保存の入口（`dispatch(FileSave)`・タブの保存・閉じるときの保存）で、`tree_op` が `Running` かつタブが操作の対象（配下）なら `deferred_saves` に積んで戻り、`tree_ops::on_op_done`／`on_recycle_done` の反映の後に積んだタブを `save_plan` からやり直す処理を足して T028 の WF18・WF19 を通す（data-model §4.4、research R-03、A-006・A-020）

**Checkpoint**: 未保存の `a.rs` を `b.rs` に名前変更しても、タブ・内容・未保存の印が保たれ、保存は `b.rs` に行く（AC-054）

---

## Phase 6: User Story 4 - 確認してからごみ箱へ移動する (Priority: P1)

**Goal**: Delete で C-007（配下・未保存のタブの数・パス）を出し、承認でごみ箱へ移動してツリーから除き、開いていたタブを「[ディスク上に無し]」にする

**Independent Test**: DL01〜DL12、TT06〜TT11、TN14、WF09〜WF11・WF24、E169〜E171

### Tests

- [X] T034 [P] [US4] `crates/ui/src/tree_view.rs` の tests に TN14、`crates/ui/src/shell/tabbar.rs` の tests に「`missing` のタブは表示名の前に `[ディスク上に無し]`、表示名に取り消し線の `draw_line`」、`crates/app/src/tree_ops.rs` の tests に WF09〜WF11・WF24 と「`missing` の未編集のタブを閉じると確認が出る」を書く

### Implementation

- [X] T035 [US4] `crates/app/src/tree_ops.rs` に `begin_delete`（`dispatch(TreeDelete)` から。`delete::plan` → `request_dialog(Task { icon: Warning, c007(plan), buttons: [1 ごみ箱へ移動(&D), 2 キャンセル], default: 2, on_cancel: 2 })`・タグ `DELETE_CONFIRM_TAG = 12`・`tree_op = ConfirmDelete`、probe の `dialog="C-007"`・`dialog_folder`・`dialog_unsaved`）、確認の結果（2 → 何もしない：C1、1 → `Tree::set_deleting` ＋ `Job::RecycleEntry { check: tabs_under の各パス }`・`tree_op = Running`）、`on_recycle_done`（`Recycled`：`affected` の実在しないタブを `mark_missing`、名前一覧はファイルなら `remove`・フォルダは作成済みなら `remove_dir`／作成中なら `index = None`、削除の前に求めた `sibling_after_removal` の名前を `select_after` にして親を読み込み直し、`tree_op = None`）を実装する。`crates/app/src/controller.rs` の `dialog_done` にタグ 12、`notified` に `Notify::RecycleDone` を足す（data-model §4.2・§4.3、BRL-010 C1・C2、FR-012〜014・017、A-005・A-011）（T010・T015・T016 の後）
- [X] T036 [US4] `crates/ui/src/shell/tabbar.rs` に `missing` のタブの表示（`TAB_MISSING` を表示名の前に、表示名に 1 DIP の取り消し線）、`crates/ui/src/tree_view.rs` の `paint` に削除中の行の「削除中…」、probe の `tabs[].missing` を実装する。保存の成功（`on_saved`）で `missing` が外れて表示が戻ること、「無し」のタブと同じパスへの作成で `clear_missing`（A-013）を `tree_ops::on_op_done` に足して T034 を通す（FR-018、research R-08）

**Checkpoint**: 削除の確認・キャンセル・ごみ箱への移動・「[ディスク上に無し]」・保存での作り直しが動く（AC-056）

---

## Phase 7: User Story 5 - ごみ箱へ移動できないときは完全削除を再確認する (Priority: P2)

**Goal**: `CannotRecycle` なら何も消さずに C-008 を出し、承認のときだけ完全に削除する。途中で拒否されたら止めて E-203、ツリーはディスクどおり

**Independent Test**: WF12〜WF14、RB02・RB07、FX05・FX10・FX11、E172〜E174

- [X] T037 [P] [US5] `crates/app/src/tree_ops.rs` の tests に WF12〜WF14 と「`CannotRecycle` のあと C-008 を出すまでに `delete_permanent` が 1 度も呼ばれない」「C-008 のキャンセルで `delete_permanent` が呼ばれない」（`FakeFs` の呼び出しの記録で確かめる）を書く
- [X] T038 [US5] `crates/app/src/tree_ops.rs` の `on_recycle_done` の `CannotRecycle` で `request_dialog(Task { icon: Warning, c008(plan), buttons: [1 完全に削除する(&D), 2 キャンセル], default: 2, on_cancel: 2 })`・タグ `PERMANENT_CONFIRM_TAG = 13`・`tree_op = ConfirmPermanent`（`set_deleting` を外す）、承認で `Job::DeletePermanent`、`on_op_done` の完全削除（成功・途中の失敗とも `affected` の実在しないタブだけ `mark_missing`、親を読み込み直し、失敗は E-203（T040））を実装する。`crates/app/src/controller.rs` の `dialog_done` にタグ 13 を足して T037 を通す（BRL-010 C3、FR-015・016、ASM-022、A-011）

**Checkpoint**: ごみ箱を使えない場所でも、確認なしに完全削除されることが無い（AC-057）

---

## Phase 8: User Story 6 - OS に拒否されたら原因を示し、ツリーをディスクと一致させる (Priority: P2)

**Goal**: 作成・名前変更・削除の OS の拒否を E-203（予期しない失敗は E-901）で示し、親を読み込み直してディスクの状態を表示し、タブは操作前のまま

**Independent Test**: WF15・WF16・WF25・WF27、FX06・FX09・FX13・FX14、RB03・RB06、E175〜E178

- [X] T039 [P] [US6] `crates/app/src/tree_ops.rs` の tests に WF15・WF16・WF25 と「作成の `AlreadyExists`（外部で先に作られた）→ E-203」「`Internal` → E-901」を書く
- [X] T040 [US6] `crates/app/src/tree_ops.rs` の `on_op_done`／`on_recycle_done` の `Err` で `request_dialog(Task { icon: Error, main: e203(name, op, kind, code) })`（`Internal` は E-901）・タグ `OP_ERROR_TAG = 14`・probe の `dialog="E-203"`・`dialog_kind`、`set_deleting` を外す、親（作成なら作成先）を読み込み直す、`NotFound` なら `select_after` を親にする、タブは変えない（名前変更の失敗で `on_path_renamed` を呼ばない）、ワークスペースが置き換えられていたら（`rev` の不一致）ツリーへの反映を捨ててタブへの反映だけ行う処理を実装し、エラーログに種類とコードだけを記録する。`crates/app/src/controller.rs` の `dialog_done` のタグ 14 でフォーカスをツリーへ戻して T039 を通す（FR-019・020、M-031 §6、S-47）

**Checkpoint**: 使用中・権限なし・既に無い項目の操作でも、原因が示されツリーがディスクと一致する（AC-058）

---

## Phase 9: User Story 7 - コンテキストメニューとパスのコピー (Priority: P2)

**Goal**: 右クリック・Shift+F10・アプリケーションキーでツリーのメニュー（6 項目）を出し、［開く］［パスのコピー］と作成・名前変更・削除を実行できる。メニュー［ワークスペース］はツリーが隠れていても使える

**Independent Test**: TN15〜TN18、CM06〜CM08、WF21〜WF23・WF28、E179・E180

- [X] T041 [P] [US7] `crates/ui/src/tree_view.rs` の tests に TN15〜TN18、`crates/ui/src/shell.rs`（または `shell/menu.rs`）の tests に CM06〜CM08、`crates/app/src/tree_ops.rs` の tests に WF21〜WF23・WF28 を書く
- [X] T042 [US7] `crates/ui/src/tree_view.rs` に右クリック（行を選択、行が無ければルート：A-007）・Shift+F10・アプリケーションキー（`row_rect(selected)` の左下）で `TreeAction::ContextMenu(pos)` を返す処理（名前入力中は出さない）、`crates/ui/src/shell.rs`・`crates/ui/src/shell/menu.rs` に `PopupOwner::Tree`・`tree_context_menu(pos, &CommandContext) -> PopupMenu`（6 項目・区切り 2 つ、有効・無効は `is_enabled`）・`on_menu_result` の `Tree` の枝（ID → `TreeOpen`／`TreeNewFile`／`TreeNewFolder`／`TreeRename`／`TreeDelete`／`TreeCopyPath`）を実装して T041 の TN・CM を通す（research R-10）
- [X] T043 [US7] `crates/app/src/controller.rs` に `TreeAction::ContextMenu` → `Window::popup_menu`、`dispatch(TreeOpen)`（`CmdOpenPath(_, Tree)`）・`dispatch(TreeCopyPath)`（`Window::clipboard().set_text(表示用のフルパス)`、`\\?\` なし）、メニュー［ワークスペース］からの作成・名前変更でツリーを非表示なら表示してフォーカスをツリーへ移してから名前入力（A-019）、ツリーにフォーカスがあるときの Ctrl+Z をツリーの操作に使わない（A-017）を実装して T041 の WF を通す（FR-021〜023a）

**Checkpoint**: マウスとキーボードのどちらからでも全操作に届き、パスをコピーできる

---

## Phase 10: User Story 8 - 操作の間も止まらず、終われば何も残らない (Priority: P2)

**Goal**: 操作は同時に 1 つで、実行中も閲覧・編集が続き、終わった後にスレッド・タイマー・メモリの増加が残らない

**Independent Test**: WF17・WF26、RB08、E181・E183、treeopperf の TO1〜TO9

- [X] T044 [P] [US8] `crates/app/src/tree_ops.rs` の tests に WF17（`Running` の間の F2・Delete・Ctrl+Alt+N は無効、↓・展開・Enter（開く）は動く）と、「`ConfirmDelete`・`Editing` の間も作成・名前変更・削除が無効」を書いて通す（FR-024、A-001・A-018）
- [X] T045 [P] [US8] `crates/core/src/workspace/tree.rs` の tests に「30 項目のフォルダで作成・名前変更 100 回（毎回親の読み込み直し）の後の `heap_bytes` が、1 回目の後の 2 倍以下（`garbage` の作り直しが効く）」と、`crates/app/src/controller.rs` の tests に「操作の完了後に追加のジョブ・無効化・タイマーが無い」（FR-029、SC-012・SC-013）を書いて通す（必要なら T020・T024 を直す）

**Checkpoint**: 大きな操作でも止まらず、終われば何もしない

---

## Phase 11: Polish & Cross-Cutting Concerns

- [X] T046 [P] 設計書に plan「設計書との差分」を 1〜2 行ずつ注記する：`docs/02_Detailed_Design/11_Module_Design/M-003_workers.md` §4（Io レーンのファイル操作）、`M-010_tabs.md` §4.9・§5（`missing`）、`M-011_workspace.md` §4.4〜§4.6・§5（読み込み直し、`rename_node`、`rename_dir`・`remove_dir`）、`M-020_platform.md` §4.1・§5（`Recycle`・`FsOps` の 4 メソッド・`FakeRecycle`）、`M-028_win32_fs.md` §4.5・§4.8（スタック、エラーの対応）、`M-031_ui_tree_view.md` §4.2・§5（`TreeAction` の追加、名前入力）、`M-034_ui_keymap.md` §4.5・§5（`TreeOpen`・`TreeCopyPath`・`tree_busy`）、`M-037_perf_harness.md` §3（`--only ops`・`treeopperf`）、`docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md` §2.1・§4.2（フォーカス喪失・操作は 1 つ：A-001・A-002）
- [X] T047 [P] `cargo clippy --workspace -- -D warnings` と `cargo fmt --check` を通し、`crates/core/src/workspace/{name,delete}.rs`・`crates/platform-win32/src/recycle.rs`・`crates/app/src/tree_ops.rs` の公開項目に設計書の ID を含む短い doc コメントを付ける。`delete_permanent` の呼び出し箇所が `PERMANENT_CONFIRM_TAG` の承認の後の 1 か所だけであることを `grep` で確かめる
- [X] T048 `cargo test --workspace` を通し、件数を記録する（開始時の件数との差：NV・DL・TT・W・Q・FX・RB・K・CM・TN・WF の合計）
- [X] T049 quickstart.md §4 の手動確認を行い、結果を `specs/009-tree-file-ops/e2e-report.md` に記録する

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを起動し、`SendInput` で操作して画面の取り込み・probe・ディスクの状態・プロセスの計測値で受入条件を確かめる（憲章「開発フローと品質ゲート」：Playwright は使わない）。手順と期待は [contracts/perf-cli.md](contracts/perf-cli.md) §1〜§5。

- [X] T050 `crates/perf/src/fixtures.rs` に `ops`（実行ごとの `ops-<乱数>`）・`ops_big`・`norecycle`（T002 の結果に従い `subst`）と `SubstGuard`・`LockGuard`・`DenyGuard(W)` を、`crates/perf/src/recyclebin.rs` に `RecycleGuard`（ごみ箱フォルダの列挙・元の場所の取得・「元に戻す」・試験用の項目の完全な削除・実行後に残っていないことの記録）を、`crates/perf/src/probe.rs` に `tree.op`・`editing`・`tabs[].missing`・`popup`・`dialog_*`・`marks.treeop` の読み取りを、`crates/perf/src/main.rs` に `e2e --only ops`・`treeopperf` の引数とその解析のテストを足す（R-12、A-029）
- [X] T051 [P] [US1] `crates/perf/src/e2e_ops.rs` に E159〜E162（AC-053、US1-1〜6、A-004・A-008）を実装する
- [X] T052 [P] [US2] `crates/perf/src/e2e_ops.rs` に E163〜E165（AC-055、US2-1〜4、A-016）を実装する
- [X] T053 [P] [US3] `crates/perf/src/e2e_ops.rs` に E166〜E168（AC-054、US3-1〜6、A-002・A-003）を実装する
- [X] T054 [P] [US4] `crates/perf/src/e2e_ops.rs` に E169〜E171（AC-056、US4-1〜6。E170 はごみ箱からの「元に戻す」で復元を確かめ `RecycleGuard` で後始末）を実装する
- [X] T055 [P] [US5] `crates/perf/src/e2e_ops.rs` に E172〜E174（AC-057、US5-1〜4。`subst` で再現できない環境では E172・E173 を SKIP と記録し、E174 も同じ扱い）を実装する
- [X] T056 [P] [US6] `crates/perf/src/e2e_ops.rs` に E175〜E178（AC-058、US6-1〜5。`LockGuard`・`DenyGuard` は必ず戻す）を実装する
- [X] T057 [P] [US7] `crates/perf/src/e2e_ops.rs` に E179・E180（US7-1〜6、FR-023a、A-007・A-019。クリップボードの中身は道具が OS から読む）を実装する
- [X] T058 [P] [US8] `crates/perf/src/e2e_ops.rs` に E181〜E183（US8-1〜3、FR-024・026・029、A-001・A-010・A-017・A-018。スレッドの数は `CreateToolhelp32Snapshot`）を実装する
- [X] T059 [P] [US8] `crates/perf/src/treeopperf.rs` に TO1〜TO9（contracts/perf-cli.md §3：`marks` と `SendInput` 直前の QPC の差、`ULIDE_PERF_INPUT_LOG` の入力遅延、`SendMessageTimeout(WM_NULL, 100 ms)`、PWS、スレッドの数、CPU 時間）を実装する
- [X] T060 Release ビルドで `ulide-perf e2e --only ops`（E159〜E183）と `ulide-perf e2e`（E01〜E183）を実行し、すべて合格（SKIP は理由付き）することを確かめる。失敗したら原因を直して再実行し、結果（各ステップの合否・取り込み画像の場所・後始末の記録）を `specs/009-tree-file-ops/e2e-report.md` に記録する
- [X] T061 基準機で `ulide-perf treeopperf`・`startup`・`idle`（S1）・`idle --s2`・`latency --s2` と exe の大きさを測り、spec SC-008〜SC-014 の合否と値（`name_edit_show_p95_ms`・`name_edit_input_p95_ms`・`op_small_p50_ms`・`op_small_p95_ms`・`op_big_create_ms`・`op_big_input_p95_ms`・`recycle_first_ms`・`recycle_p50_ms`・`recycle_10k_ms`・`recycle_10k_input_p95_ms`・`permanent_1k_ms`・`recycle_first_delta_mb`・`recycle_20_delta_mb`・`recycle_80_delta_mb`・`recycle_late_growth_mb`・`ops_100_delta_mb`・`threads_after_delta`・`idle_cpu_ms`・`hangs`・コールド起動の中央値・S1／S2 の PWS・CPU・入力 p95・exe の増分）を `specs/009-tree-file-ops/e2e-report.md` に記録する。基準を超えたら憲章 原則 I の削減策の順で直す（基準を緩めない）
- [X] T062 `quality-gate` を通し、`NOT READY` なら直して再実行する（コードの品質判定は READY。基準機での受入測定は T061）

**Checkpoint**: 全ストーリーの受入条件と性能の基準が実アプリで確かめられ、利用者の環境に痕跡が残っていない

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**：単位 #1〜#8 の完了が前提（T002・T003 の試作は単位 #7・#8 を待たずにできる）。
- **Foundational (Phase 2)**：Setup の後。core（T005〜T007、T009〜T011）と platform（T008、T012〜T014）は単位 #7・#8 の完了を待たずに書ける。T014 は T002・T003 の後。T020 は単位 #8 の `Tree` が必要。すべてのストーリーを止める。
- **US1 (Phase 3)**：Foundational の後。MVP。
- **US2 (Phase 4)**：US1 の `commit_name`（T024）の後。
- **US3 (Phase 5)**：US1 の名前入力（T023〜T025）の後。US2 とは独立（E-202 の経路は共通なので、先に入れた側が足す）。
- **US4 (Phase 6)**：Foundational と US1 の T025（`AppState.tree_op`）の後。US2・US3 とは独立。
- **US5 (Phase 7)**：US4 の後。
- **US6 (Phase 8)**：US1・US3・US4 の後（作成・名前変更・削除の各経路の失敗を扱う）。
- **US7 (Phase 9)**：US1・US3・US4 の後（メニューの項目が各操作を呼ぶ）。
- **US8 (Phase 10)**：US1〜US6 の後。
- **Polish (Phase 11)**：全ストーリーの後。
- **Verification（最終）**：Polish の後。T050 は Phase 2 の T017・T018 の後なら先に書いてよい。

### Within Each User Story

- テストを先に書いて失敗を確かめる → core → ui → app（workers → tree_ops → controller）の順。

### Parallel Opportunities

- Phase 2：T005・T006・T007・T008（別ファイルのテスト）、T009・T010・T011（別ファイル）、T016・T017・T019。
- US1：T021・T022。US3：T028・T029。US4〜US7 のテスト（T034・T037・T039・T041）は各ストーリーの実装の前にまとめて書ける。
- Final：T051〜T059（`e2e_ops.rs` は 1 ファイルなので、並行するなら関数ごとに担当を分けて最後にまとめる）。

---

## Parallel Example: Phase 2 のテスト

```text
Task: "T005 NV01〜NV26 in crates/core/src/workspace/name.rs"
Task: "T006 DL01〜DL08 in crates/core/src/workspace/delete.rs"
Task: "T007 TT01〜TT12 in crates/core/src/tabs.rs"
Task: "T008 FX01〜FX06・RB01〜RB03 in crates/platform/src/fake.rs"
```

---

## Implementation Strategy

### MVP First（User Story 1）

1. Phase 1・2 を終える（試作・判定・OS の操作・ジョブ・文言・コマンド・probe）。
2. Phase 3（US1）：ツリーでファイル・フォルダを作り、ファイルはそのまま編集できる。
3. **STOP and VALIDATE**：WF01〜WF03、E159〜E162。

### Incremental Delivery

1. US1 → US2（名前の検証）→ US3（名前変更とタブの追従）→ US4（ごみ箱）で P1 がそろう（AC-053〜056）。
2. US5（完全削除の再確認：AC-057）→ US6（OS の拒否：AC-058）→ US7（メニュー・パスのコピー）→ US8（規模と後始末：TO1〜TO9）。
3. 各ストーリーの後に `cargo test --workspace` と対応する E2E を回し、既存の E01〜E158 が後退していないことを確かめる。

---

## Notes

- [P] は別ファイル・未完了タスクへの依存なし。
- E2E の番号は E159〜E183（単位 #1〜#4：E01〜E79、#5：E80〜E99、#6：E100〜E114、#7：E115〜E133、#8：E134〜E158）。次の単位は E184 から。キー対応表のテストは K62〜K67（次の単位は K68 から）。ダイアログのタグは 11〜14（次は 15 から）。
- 単位 #10 が使う部品（`Tab.missing`・`mark_missing`・`clear_missing`、`Tabs::on_path_renamed`、`NameIndex::rename_dir`／`remove_dir`、`Tree::rename_node`）はこの単位で公開する。外部変更の検知・反映は作らない（単位 #10）。IDE 自身の操作の結果が単位 #10 の通知と二重に反映されても結果が変わらない（読み込み直しは冪等、`insert` は単位 #10 で重複を避ける）ことを単位 #10 の計画で確かめる。
- コミットはタスクの論理的なまとまりごと（利用者の指示があるとき）。
