---
description: "Task list for 010-external-change（外部変更の検知・反映）"
---

# Tasks: 外部変更の検知・反映

**Input**: Design documents from `specs/010-external-change/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1〜#8 の全タスクが完了し `ulide-perf e2e` の E01〜E158 が合格していること**、単位 #9 は完了しているのが望ましい（E01〜E183）。単位 #9 が未実装なら `Tab.missing` は T006 でこの単位が作る（A-001）。Phase 2 の platform（`FsWatch`・`Win32FsWatch`・`FakeWatch`）、core の判定（`external_change::decide`・タブの遷移・`wanted_folders`・`SelfChanges`）、ui の競合のバー、app の `ExternalFlow` は単位 #3〜#7 のコードだけに依存するので、単位 #8・#9 の完了を待たずに書いてよい（plan「実装の要点」1）。ツリー・名前一覧・echo の記録（US4・US5・US6 の一部）は単位 #8・#9 の後。

**Tests**: 含める。憲章 原則 IV、spec FR-031・SC-010（BRL-005 は NFR-019 の対象）。表駆動テストの正は [contracts/core-external.md](contracts/core-external.md)（EC01〜EC18、TR01〜TR14、WT01〜WT12、SE01〜SE08、TP01〜TP14、IP01〜IP10）、[contracts/platform-fswatch.md](contracts/platform-fswatch.md)（FW01〜FW04、FW10〜FW26）、[contracts/ui-app-external.md](contracts/ui-app-external.md)（K68〜K71、CB01〜CB10、XF01〜XF20、AX01〜AX24）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ probe、**E184〜E208**）と `watchperf`（WP1〜WP9）で確かめる。

**Organization**: ユーザーストーリー（US1＝保存済みの自動再読み込み、US2＝未保存の競合、US3＝削除・名前変更のタブの保持、US4＝ツリー・一覧への反映、US5＝IDE 自身の変更を二重に扱わない、US6＝大量の変更・あふれ、US7＝監視できない場合、US8＝何も起きていない間は何もしない）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32`（`fswatch.rs`・`window.rs`／`perf.rs` の追加分）と `ulide-perf` だけ。
- 新しい crate（dev-dependency を含む）と `windows` の feature を追加しない（`Win32_Storage_FileSystem`・`Win32_System_IO` は既存）。**UI のタイマー（`set_timer`）・ポーリング・定期の描画を足さない**：150 ms のまとめは監視スレッドの `GetQueuedCompletionStatus` の待ち時間だけで行う。タイマー ID・ダイアログの tag・`layout_owner` を新しく使わない（C-006 は既存の tag 6）。
- UI スレッドでディスク I/O を呼ばない：stat は `Job::StatTabs`（**必ず `Lane::Io`**：保存との順序 R-04）、種類の判定は `Job::ClassifyPaths`（`Lane::Scan`）、再読み込みは既存の `Job::Load`（`Lane::Io`）、列挙は単位 #8 の `Job::ListDir`。
- **未保存のタブの内容とディスクを、利用者が競合のバーで選ぶまで変えない**（BRL-005 C2、例外承認の対象外）。再読み込みの結果は依頼時の `undo.state_id()` と照合し、違えば置き換えない（A-006）。
- パス・ファイル名・内容を probe・ログ・測定記録・ディスクに書かない（原則 V、FR-033）。
- 単位 #1〜#9 の既存の契約は変えない。トレイト・構造体への追加は既定値付き。既存のテストが通ることを毎回確かめる。`specs/001`〜`009` のファイルは編集しない。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US8

---

## Phase 1: Setup（前提の確認と試作）

**Purpose**: 既存の構成と単位 #8・#9 の実装を確かめ、OS の監視の振る舞いを製品コードの前に試作で測り、空のモジュールを用意する

- [X] T001 `cargo build --release` と `cargo test --workspace` が通り、`ulide-perf e2e` が合格（E01〜E158、単位 #9 があれば E01〜E183）していることを確かめ、次の現在の形を読んで差し込み位置を決める：`crates/app/src/controller.rs` の `AppState`・`ctx()`・`dispatch`・`notified`／`on_notify`・`dialog_done`・`on_save_finished`・`close_tab`・`close_requested`・タブを開く経路、`crates/app/src/workers.rs` の `Job`・`Notify`・`Workers::submit`、`crates/app/src/file_flow.rs` の `DialogTag::ConfirmExternal`（tag 6）・`on_saved` の `ExternallyModified`・`on_answer`、`crates/core/src/fileio.rs` の `plan_save`・`SaveDecision`、`crates/core/src/tabs.rs` の `Tab`・`on_saved`・`needs_close_confirm`・`display`（単位 #9 の `missing`・`tabs_under`・`mark_missing` の有無）、`crates/platform-win32/src/fs/atomic.rs` の一時ファイルの名前の生成、`crates/ui/src/shell.rs` のレイアウト・`Notice`・`show_notice_timed`、`crates/ui/src/shell/tabbar.rs` の `TabItem`、`crates/platform/src/ui.rs` の probe の型と `WM_APP` の番号（0x50〜0x52 が使用済みで 0x53 が空いていること：A-021）、単位 #8 の `crates/app/src/workspace_flow.rs`（`open`・`on_dir_listed`・`note_created`）・`crates/core/src/workspace/{tree,index}.rs`（`reload_begin`・`node_by_path`・`insert`・`remove`・`remove_dir`）、単位 #9 の `crates/app/src/tree_ops.rs`（`on_op_done`）
- [X] T002 `prototype/fswatch/`（配布物に含めない新しい試作。`prototype/phase0` と同じく workspace の外）で `CreateFileW(FILE_LIST_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS|OVERLAPPED)`＋`ReadDirectoryChangesW`＋完了ポート 1 つ＋スレッド 1 本の最小の監視を作り、次を測って `prototype/fswatch/RESULTS.md` に記録し、結果を [research.md](research.md) の R-01・R-02・R-10・R-14 に反映する：(a) `GetQueuedCompletionStatus` の待ち時間だけで 150 ms のまとめができ、変更が無い間の CPU 時間が 0 であること (b) 10,000 ファイルの作成・削除での 64 KiB のバッファのあふれ（転送 0 バイト・`ERROR_NOTIFY_ENUM_DIR`）の起き方とスレッドの CPU 時間 (c) 単位 #3 の原子的な保存（`<名前>.tmp-<8 桁>` の作成 → 書き込み → `MoveFileExW`）が生む通知の並び（150 ms の内・外） (d) 監視中のフォルダ自体の削除・名前変更での完了コード（5・`ERROR_NOTIFY_CLEANUP`） (e) 4 KiB のバッファの非再帰の監視で 1 フォルダに 1,000 ファイルを作ったときの結果 (f) 監視のスレッド（スタック 64 KiB）とバッファの PWS の増加
- [X] T003 [P] 空のモジュールを作ってビルドを通す：`crates/platform/src/watch.rs`（`crates/platform/src/lib.rs` に `pub mod watch;`）、`crates/platform-win32/src/fswatch.rs`（`crates/platform-win32/src/lib.rs` に `mod fswatch; pub use fswatch::Win32FsWatch;`）、`crates/core/src/external_change.rs`（`crates/core/src/lib.rs` に `pub mod external_change;`）、`crates/core/src/workspace/fs_apply.rs`（単位 #8 の後。`crates/core/src/workspace.rs` に `pub mod fs_apply;`）、`crates/ui/src/overlays/conflict_bar.rs`（`crates/ui/src/overlays.rs` に `pub mod conflict_bar;`）、`crates/app/src/external_flow.rs`・`crates/app/src/watch_flow.rs`（`crates/app/src/main.rs` に `mod`）、`crates/perf/src/e2e_watch.rs`・`crates/perf/src/watchperf.rs`（`crates/perf/src/main.rs` に `mod`）

---

## Phase 2: Foundational（監視の仕組み・タブの状態・ジョブの往復）

**Purpose**: すべてのストーリーが使う、OS の監視・監視の対象の管理・タブの新しい状態のビット・stat の往復を用意する

**⚠️ CRITICAL**: このフェーズが終わるまでストーリーの作業に入らない

### Tests（先に書き、失敗することを確かめる）

- [X] T004 [P] `crates/platform/src/fake.rs` の tests に FW01〜FW04（[contracts/platform-fswatch.md](contracts/platform-fswatch.md) §2：`FakeWatch` の記録・失敗・`emit`、`is_atomic_temp_name` の 4 例）を書く
- [X] T005 [P] `crates/core/src/external_change.rs` の tests に WT01〜WT12（[contracts/core-external.md](contracts/core-external.md) §3：`wanted_folders`・`diff`、`FakePaths` の大文字小文字を区別しない比較）を書く
- [X] T006 [P] `crates/core/src/tabs.rs` の tests に TR12・TR13（`set_baseline_only`、`needs_close_confirm` の 4 状態）を書く。単位 #9 の `missing`・`mark_missing`・`clear_missing`・`tabs_under` が無ければ、009 data-model §2.3 の定義どおりにこのタスクで足し（`on_saved` で解除、`TabDisplay.missing`）、単位 #9 の TT の該当行と同じ期待のテストを付ける（A-001）

### Implementation

- [X] T007 `crates/platform/src/watch.rs` に `WatchId`・`ChangeKind`・`Change`・`WatchEvent`・`WatchSink`・`WatchFilter`・`trait FsWatch`（`watch`・`unwatch`・`set_filter`・`shutdown`・`thread_running`）を data-model §1.1 のとおりに定義する。`crates/platform/src/fs.rs` に `pub fn is_atomic_temp_name(name: &OsStr) -> bool`（`.tmp-`＋ASCII の 16 進数字 8 桁で終わる：data-model §1.1）を足し、`crates/platform-win32/src/fs/atomic.rs` の一時ファイルの名前の生成がこの規則に当たることを atomic.rs のテストに 1 行足す（R-10）。`crates/platform/src/fake.rs` に `FakeWatch`（`calls`・`fail_next`・`emit`・`active`）を実装して T004 を通す
- [X] T008 `crates/platform-win32/src/fswatch.rs` に `Win32FsWatch` を実装する（R-01・R-02・R-14・R-15、M-027 §4）：`new(sink, filter)` はスレッドを作らない、最初の `watch` で完了ポートとスレッド `ulide-fswatch`（スタック 64 KiB）を作る、`watch` は `CreateFileW(FILE_LIST_DIRECTORY, FILE_SHARE_READ|WRITE|DELETE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OVERLAPPED)` を呼び出し側のスレッドで開き、`PostQueuedCompletionStatus` の予約キー（追加・削除・終了）でスレッドへ渡し、スレッドが `CreateIoCompletionPort`＋最初の `ReadDirectoryChangesW`（再帰は `recursive`、フィルター `FILE_NAME|DIR_NAME|SIZE|LAST_WRITE`、バッファは再帰 64 KiB・非再帰 4 KiB、`DWORD` 境界）を発行して結果をチャネルで返す。スレッドのループ：待ち時間は まとめ表が空なら `INFINITE`、空でなければ最初の変更から 150 ms までの残り／完了で **先に次の `ReadDirectoryChangesW` を発行してから** `FILE_NOTIFY_INFORMATION` を解析（T058 で改定：次の発行は完了から 50 ms 後。A-026）、`is_atomic_temp_name` とフィルターで捨て、data-model §1.1 の規則でまとめ表に入れる（4,096 項目超えで表を捨て overflow）／転送 0・`ERROR_NOTIFY_ENUM_DIR` は overflow／`ERROR_ACCESS_DENIED`・`ERROR_NOTIFY_CLEANUP` は `Gone`／次の発行の失敗は `Failed`／150 ms が来たら空でないまとめだけをシンクへ／`unwatch` は `CancelIoEx` → `ERROR_OPERATION_ABORTED` の完了を待ってハンドル・バッファを解放し、0 件ならスレッドを終える（M-48）／`shutdown` は全監視を外して最大 1 秒 `join`。スレッドの本体は `catch_unwind` で囲み、パニックは全監視の `Failed`。`unsafe` はこのファイルに閉じ込める
- [X] T009 `crates/platform-win32/src/fswatch.rs` の tests に FW10〜FW26（[contracts/platform-fswatch.md](contracts/platform-fswatch.md) §3。一時フォルダは `std::env::temp_dir()` の下に作り、テストの終わりに消す）を書いて通す
- [X] T010 `crates/core/src/external_change.rs` に `wanted_folders`・`diff`・`WatchSet`（R-06、data-model §2.3）を実装して T005 を通す。単位 #8 の `ExcludeRules` が未実装の間は `rules: None`（除外なし）で動く形にする
- [X] T011 `crates/core/src/tabs.rs` の `Tab` に `conflict: bool`・`confirm_on_next_save: bool`・`ack: Option<Baseline>` を足し（既定 false／None）、`set_baseline_only`、`needs_close_confirm = is_dirty() || conflict || missing`、`on_saved` での `conflict`・`confirm_on_next_save`・`ack`・`missing` の解除、`TabDisplay.conflict` を実装して T006 を通す（R-11、data-model §2.2）
- [X] T012 `crates/app/src/workers.rs` に `Job::StatTabs { req, items }`（`Lane::Io`。各 `FsOps::stat` の結果を `ErrorKind` 付きで集める）・`Job::ClassifyPaths`（`Lane::Scan`。単位 #8 の後に中身を入れる）、`Notify::TabsStat`・`Notify::Classified`・`Notify::FsChanged(WatchEvent)`、`Workers::notifier() -> (Sender<Notify>, Arc<dyn UiWaker>)` を足し、`StatTabs` が先に依頼した `Save` の後に実行される（FIFO）ことのテストを `workers.rs` の tests に足す（R-03・R-04）
- [X] T013 `crates/app/src/watch_flow.rs` に `WatchFlow`（data-model §4.3）の骨組みを実装する：`watch: Option<Box<dyn FsWatch>>` はファクトリ（`Box<dyn Fn(WatchSink, WatchFilter) -> Box<dyn FsWatch>>`）から最初の監視の依頼で作る、シンクは `Workers::notifier()` で `Notify::FsChanged` を送って `wake`、`sync(root, rules, tabs, paths)` は `wanted_folders`・`diff` で `watch`／`unwatch` を呼び `set` を更新、`shutdown()`。`crates/app/src/controller.rs` の `AppHandler::new` にファクトリを渡す口を足し（テストは `FakeWatch`）、`crates/app/src/main.rs` で `Win32FsWatch::new` を渡す（`ULIDE_PERF_READY` があり `ULIDE_PERF_WATCH_OFF=1` なら監視を作らないファクトリ：A-021）。タブを開いた・閉じた・別名保存の成功・（単位 #9 の）名前変更の追従・（単位 #8 の）ワークスペースを開いた／置き換えたの直後に `WatchFlow::sync` を呼び、`close_requested` の終了の流れの最後で `shutdown` を呼ぶ。`crates/app/src/controller.rs` の tests に AX01〜AX05・AX21 を書いて通す

**Checkpoint**: 監視の対象がタブ・ワークスペースに合わせて付け外しされ、変更が `Notify::FsChanged` として UI スレッドに届く（まだ何も反映しない）

---

## Phase 3: User Story 1 - 保存済みのタブが外部の変更に自動で追従する (Priority: P1) 🎯 MVP

**Goal**: 保存済み（読み取り専用を含む）のタブのファイルが外部で変わったら、2 秒以内に再読み込みして I-001 を出し、カーソルの行・列を保つ（BRL-005 C1、FR-049）

**Independent Test**: ワークスペース内・外の保存済みのタブのファイルを別のプロセスで書き換え、2 秒以内に内容が一致し I-001 が出ることを確かめる（E190〜E193・E206）

### Tests for User Story 1

- [X] T014 [P] [US1] `crates/core/src/external_change.rs` の tests に EC01・EC02・EC13・EC17・EC18（`brl005_c1_*` の名前）を書く
- [X] T015 [P] [US1] `crates/core/src/tabs.rs` の tests に TR01〜TR06（`reload` のカーソル・表示位置・Undo・読み取り専用・`Highlighter`）を書く
- [X] T016 [P] [US1] `crates/app/src/external_flow.rs` の tests に XF01〜XF06・XF09〜XF11・XF16〜XF20 を書く

### Implementation for User Story 1

- [X] T017 [US1] `crates/core/src/external_change.rs` に `TabFacts`・`StatResult`・`Decision`・`decide`（R-05 の 8 段の順序。この時点で全段を実装し、US2・US3 のテストもこの関数で通す）を実装して T014 を通す
- [X] T018 [US1] `crates/core/src/tabs.rs` に `Tabs::reload(id, Loaded) -> Option<ReloadApplied>`（内容の置き換え、カーソル (行,列) の保持と切り詰め、選択の解除、`view.top_line` の切り詰め、Undo の消去、`saved_state`・`baseline`・`read_only`・`final_path`、新しい `Highlighter`、`conflict`・`missing`・`confirm_on_next_save`・`ack` の解除）を実装して T015 を通す（R-11、A-005）
- [X] T019 [US1] `crates/app/src/external_flow.rs` に `ExternalFlow`（data-model §4.2：`FsTabs` → `SubmitStat`、`TabsStat` → `decide` → `SubmitLoad`／その他の `XEffect`、`Loaded` の `req` の照合と `state_id` の照合（違えば `MarkConflict`：A-006）、自動の再読み込みの失敗は `ShowError`＋`SetBaselineOnly`（M-27）、タブごとに再読み込み 1 つと `recheck`（A-015）、同じ処理の I-001 は 1 件（アクティブ優先：A-008）、1 MB 超の `Progress` は I-002（A-016）、閉じたタブの結果は捨てる）を副作用なしの状態機械として実装して T016 を通す
- [X] T020 [US1] `crates/app/src/watch_flow.rs` に `Changed` のタブへの振り分けを実装する：監視の id からルートを引いて変更の絶対パスを作り、`path`・`final_path` が一致するタブ、または変更のパスの配下にあるタブ（区切り文字までの前方一致、`same_path` の規則）を集めて `ExternalFlow` へ `FsTabs`。1 回のまとまりが 2,000 件を超えたら照合せず範囲内の全タブにする（R-08）
- [X] T021 [US1] `crates/app/src/controller.rs` に `AppState.external: ExternalFlow` を足し、`on_notify` で `FsChanged` → `WatchFlow`、`TabsStat` → `ExternalFlow`、`Loaded` は `ExternalFlow` の `req` なら先にそちらへ（XF20）振り分け、`XEffect` を実行する（`StatTabs`・`Load` の依頼、`Tabs::reload` の後に `EditorView` へ内容の置き換えと `notify_highlighter`、`find_flow::sync`、タイトル・タブバーの更新、I-001 は `show_notice_timed(NOTICE_MS)`、E-101〜E-103 は既存のエラー表示の待ち行列）。`crates/ui/src/messages.rs` に `i001(name)`（「「{name}」を IDE の外での変更に合わせて再読み込みしました。」）を足す。`crates/app/src/controller.rs` の tests に AX09（自分の保存の echo で再読み込みしない）と AX22（UI スレッドで `stat` を呼ばない、8 ms 以内）を書いて通す

**Checkpoint**: 保存済みのタブが外部の変更に追従する（ワークスペースなしでも外のファイルで動く）

---

## Phase 4: User Story 2 - 未保存のタブは勝手に変えず、利用者が選ぶ (Priority: P1)

**Goal**: 未保存のタブの外部の変更で競合（`⚠`・競合のバー）にし、保持（次の保存で C-006）／再読み込みを利用者が選ぶ（BRL-005 C2、FR-050、SCR-010、SCR-011）

**Independent Test**: 未保存のタブのファイルを外部で書き換え、タブとディスクが変わらずバーが出ること、Alt+K → Ctrl+S で C-006、Alt+R でディスクの内容になることを確かめる（E194〜E200）

### Tests for User Story 2

- [X] T022 [P] [US2] `crates/core/src/external_change.rs` の tests に EC03・EC04・EC14〜EC16（`brl005_c2_*`）、`crates/core/src/tabs.rs` の tests に TR07・TR08・TR10・TR11、`crates/core/src/fileio.rs` の tests に TR14 を書く
- [X] T023 [P] [US2] `crates/ui/tests/keymap.rs` に K68〜K71、`crates/ui/src/overlays/conflict_bar.rs` と `crates/ui/src/shell.rs`・`crates/ui/src/shell/tabbar.rs`・`crates/ui/src/messages.rs` の tests に CB01〜CB10 を書く
- [X] T024 [P] [US2] `crates/app/src/external_flow.rs` の tests に XF07・XF12〜XF15、`crates/app/src/controller.rs` の tests に AX18〜AX20・AX24 を書く

### Implementation for User Story 2

- [X] T025 [US2] `crates/core/src/tabs.rs` に `mark_conflict`・`keep_mine(id, ack)` を、`crates/core/src/fileio.rs` の `plan_save` に `SaveDecision::NeedConfirmExternal`（`Overwrite` かつ `confirm_on_next_save`）を実装して T022 を通す（R-11・R-12）
- [X] T026 [US2] `crates/ui/src/overlays/conflict_bar.rs` に `ConflictBar`（`layout`・`paint`・`hit`、高さ 32、背景 `conflict_bar_bg`、左端 3 DIP の `warning`、文言 C-010、右寄せのボタン 2 つ、幅不足では文言を省略記号、`busy` でボタン無効、ホバー）を、`crates/ui/src/shell.rs` にレイアウトの `conflict: Option<RectDip>`（タブバーの直下）・描画・クリックの振り分けを、`crates/ui/src/shell/tabbar.rs` に `TabItem.conflict` の `⚠`（warning 色）を、`crates/ui/src/messages.rs` に `C010_TEXT`・`BTN_KEEP`・`BTN_RELOAD` を、`crates/ui/src/command.rs`・`crates/ui/src/keymap.rs` に `Command::ConflictKeep`・`ConflictReload`（Alt+K／Alt+R、エディタ領域、`CommandContext.active_conflict && !conflict_busy` のときだけ）を実装して T023 を通す（R-13）。テーマに `conflict_bar_bg` が無ければ `crates/ui/src/theme.rs` に 00_Screen_Common の値で足す
- [X] T027 [US2] `crates/app/src/external_flow.rs` に `ConflictKeep`（`KeepMine(id, ack=最後の stat の値)`：A-013）・`ConflictReload`（`from_bar` の `SubmitLoad`、`busy`、成功で `ApplyReload`＋`DiscardRecovery`（単位 #11 までは何もしない口）、失敗で `ShowError` と競合のまま）と `MarkConflict` を、`crates/app/src/file_flow.rs` に `NeedConfirmExternal` → C-006（tag 6 を再利用）→［上書きする］で `check_external=false` の保存、［キャンセル］で `Cancelled`（閉じる・終了の流れの中止：BRL-006）を、`crates/app/src/controller.rs` に `dispatch(ConflictKeep|ConflictReload)`・競合のバーのクリック・`ctx()` の `active_conflict`／`conflict_busy`・`Shell` への `conflict_bar` の受け渡し（アクティブなタブの切り替えでも更新し、エディタの矩形の変化を `EditorView` へ知らせる）を実装して T024 を通す

**Checkpoint**: 競合の表示と 2 つの選択、保持の後の上書き確認が動く

---

## Phase 5: User Story 3 - 削除・名前変更されたファイルのタブを守る (Priority: P1)

**Goal**: 外部の削除・名前変更（含むフォルダを含む）でタブを「ディスク上に無し」にし、戻ってきたら解除・再読み込み・競合にする（BRL-005 C3、FR-051、M-26）

**Independent Test**: 未保存のタブのファイルを削除して `[ディスク上に無し]` と内容の保持、保存で元のパスにタブの内容ができることを確かめる（E201〜E203）

### Tests for User Story 3

- [X] T028 [P] [US3] `crates/core/src/external_change.rs` の tests に EC05〜EC12（`brl005_c3_*` と復帰）、`crates/core/src/tabs.rs` の tests に TR09、`crates/app/src/external_flow.rs` の tests に XF08、`crates/app/src/controller.rs` の tests に AX10（フォルダの削除で配下の 2 タブを stat）・AX14（外のフォルダの `Gone`）を書く

### Implementation for User Story 3

- [X] T029 [US3] `crates/core/src/tabs.rs` の `mark_missing` が `conflict` も解くようにし（単位 #9 のものなら追記）、`crates/app/src/external_flow.rs` に `MarkMissing`・`ClearMissing` と、`Reload`／`Conflict` の際の `missing` の解除を、`crates/app/src/watch_flow.rs` に外のフォルダの `Gone(id)`（そのフォルダのタブの `StatTabs`、`unwatch`、W-201 は出さない）を実装し、`crates/app/src/controller.rs` で競合のバーを閉じ、タブバー（単位 #9 の `[ディスク上に無し]`）を更新して T028 を通す

**Checkpoint**: US1〜US3 で BRL-005 C1〜C3 のすべてがタブに反映される

---

## Phase 6: User Story 4 - ワークスペースのツリーとファイル名の一覧がディスクと一致する (Priority: P1)

**Goal**: ワークスペース内の外部の作成・削除・名前変更を、読み込み済みのフォルダと名前一覧に 2 秒以内に反映する（BRL-005 C4、FR-048）。**単位 #8 が前提**

**Independent Test**: 展開した状態で別のプロセスがファイルを作成・名前変更・削除し、2 秒以内にツリーと Ctrl+P の候補がディスクと一致することを確かめる（E185〜E189・E204）

### Tests for User Story 4

- [X] T030 [P] [US4] `crates/core/src/workspace/fs_apply.rs` の tests に TP01〜TP12・IP01〜IP04・IP07〜IP10、`crates/core/src/workspace/index.rs` の tests に IP09（`insert_if_absent`）を書く
- [X] T031 [P] [US4] `crates/app/src/controller.rs`（または `crates/app/src/watch_flow.rs`）の tests に AX06・AX13 を書く

### Implementation for User Story 4

- [X] T032 [US4] `crates/core/src/workspace/fs_apply.rs` に `plan_tree`（冪等：既にある作成・無い削除は空振り、`Modified` は無視、未読み込みのフォルダは無視、overflow は Loaded すべて、ルートの消失）と `plan_index`（Complete／Truncated は `remove`・`remove_dirs`・`classify`、Building は `stale_after_build`、除外対象は捨てる）を、`crates/core/src/workspace/index.rs` に `NameIndex::insert_if_absent` を実装して T030 を通す（R-07・R-09、A-004・A-018）
- [X] T033 [US4] `crates/app/src/watch_flow.rs` にルートの監視の `Changed` の処理を実装する：`plan_tree` の `reload` を単位 #8 の `Tree::reload_begin`＋`Job::ListDir` で出す、`plan_index` を当てる（`ClassifyPaths` の結果のファイルは `insert_if_absent`、フォルダは単位 #8 の `IndexSlice` をそのフォルダから始めて `insert_if_absent` で足す）、読み直しの完了で選択していた項目が消えていれば単位 #9 の `sibling_after_removal` の規則で選択を移す、ルートの `Gone` は `Workspace.root_missing = true`（ツリーのルートに「（ディスク上に無し）」：`crates/ui/src/tree_view.rs`・`crates/ui/src/messages.rs`）と範囲内の全タブの `StatTabs` と `unwatch`。`crates/app/src/workers.rs` の `ClassifyPaths` の中身（`FsOps::stat` で種類を返す）を入れる。フィルター（`WatchFilter`）を単位 #8 の `ExcludeRules`（`.git` は常に除外）から作って `set_filter` で渡す（I-10）。T031 を通す

**Checkpoint**: ツリーと名前一覧が外部の変更に追従する

---

## Phase 7: User Story 5 - IDE 自身の変更を外部変更として二重に扱わない (Priority: P1)

**Goal**: IDE 自身の保存・一時ファイル・ツリーの操作（単位 #9）・名前を付けて保存（単位 #8）の通知で、再読み込み・競合・I-001・重複・余分な読み直しを起こさない（FR-021〜FR-023）

**Independent Test**: 監視中に保存 20 回とツリーの操作を行い、再読み込み 0、一時ファイルの行 0、重複 0、操作あたりの読み直し ≤ 1 を確かめる（E205）

### Tests for User Story 5

- [X] T034 [P] [US5] `crates/core/src/external_change.rs` の tests に SE01〜SE08、`crates/app/src/controller.rs` の tests に AX08 を書く

### Implementation for User Story 5

- [X] T035 [US5] `crates/core/src/external_change.rs` に `SelfChanges`（`record`・`take_matching`、寿命 2 秒は次のまとまりの処理のときに掃除、上限 256：R-10）を実装して SE を通す。`crates/app/src/watch_flow.rs` で `plan_tree`・`plan_index` の前に一致する変更を取り除き（タブへの振り分けには使わない：SE08）、単位 #9 の `crates/app/src/tree_ops.rs` の成功時（作成・名前変更の前後・削除）と単位 #8 の `crates/app/src/workspace_flow.rs` の `note_created`（ワークスペース内への名前を付けて保存）で `record` を呼ぶ。T034 を通す

**Checkpoint**: 自分の変更が外部変更として扱われない

---

## Phase 8: User Story 6 - 大量の変更や通知の取りこぼしでも止まらずに追いつく (Priority: P2)

**Goal**: 10,000 ファイル規模の変更で応答を止めず、あふれでは読み込み済みの範囲とタブを確かめ直して一致させる（FR-024、FR-025、IF-002 §5）

**Independent Test**: 展開済みのフォルダへの大量の作成・削除の間の入力遅延と応答なし、終わってからの一致、強制のあふれでの一致を確かめる（E207、WP3）

### Tests for User Story 6

- [X] T036 [P] [US6] `crates/core/src/workspace/fs_apply.rs` の tests に TP13・TP14・IP05・IP06、`crates/app/src/controller.rs` の tests に AX07・AX11・AX12 を書く

### Implementation for User Story 6

- [X] T037 [US6] `crates/core/src/workspace/fs_apply.rs` に `DirReloadState`（フォルダごとに実行中 1 ＋ 追加 1）を実装し、`crates/app/src/watch_flow.rs` で `ListDir` の依頼・完了に使う。overflow は `plan_tree` の全 Loaded・範囲内の全タブの `StatTabs`・名前一覧の作り直しの扱い（`index = None`、Ctrl+P の一覧が開いていればすぐ `IndexSlice` を始める：A-009）、2,000 件超えも一覧は作り直しの扱い。T036 を通す
- [X] T038 [US6] 測定用の強制のあふれを実装する：`crates/platform/src/ui.rs` に `WindowHandler::perf_force_overflow`（既定は何もしない）、`crates/platform-win32/src/window.rs`・`crates/platform-win32/src/perf.rs` に `WM_APP + 0x53`（`ULIDE_PERF_READY` があるときだけ応答）、`crates/app/src/watch_flow.rs` の `force_overflow`（次の `Changed` を overflow として扱う）（A-021）

**Checkpoint**: 大量の変更でも止まらず、あふれから回復する

---

## Phase 9: User Story 7 - 監視できない場所でも保存の前に競合を見逃さない (Priority: P2)

**Goal**: 監視の開始・継続の失敗で W-201 を出して他の機能を続け、保存前の確認で競合を見逃さない（FR-026、FR-027、RSK-103、ASM-109）

**Independent Test**: 監視を失敗させて W-201 が 1 回だけ出ること、外部で変えたファイルの保存で C-006 が出ることを確かめる（E208）

### Tests for User Story 7

- [X] T039 [P] [US7] `crates/app/src/controller.rs` の tests に AX15〜AX17（`FakeWatch::fail_next`）と、`Failed(id)` で W-201・`unwatch`・タブが残ることのテストを書く。`crates/ui/src/shell.rs` の tests に W- の通知がタイマーなしで表示され次の通知で置き換わること（S-02）を書く

### Implementation for User Story 7

- [X] T040 [US7] `crates/ui/src/shell.rs` の `Notice` に `warning: bool` を足し、W- をタイマーなしで表示する経路（次の `show_notice*` で置き換え）を、`crates/ui/src/messages.rs` に `NOTICE_W201` を、`crates/app/src/watch_flow.rs` に W-201 の回数の規則（ワークスペースは開くたびに 1 回、外のフォルダは実行中に 1 回：A-012）・`Failed` の処理・`watch` の失敗の処理を、`crates/app/src/main.rs` に `ULIDE_PERF_READY` かつ `ULIDE_PERF_WATCH_FAIL=1` のとき `watch` が常に失敗するファクトリ（測定用）を実装して T039 を通す

**Checkpoint**: 監視できない場所でも編集・保存が続き、保存前の確認が効く

---

## Phase 10: User Story 8 - 何も起きていない間は何もしない (Priority: P2)

**Goal**: 監視中も変更が無ければ CPU 0・メモリ増加なし、監視の対象が無ければスレッドなし（FR-028、NFR-004、M-48）

**Independent Test**: S2 と外のファイル 3 つで 10 秒後から 5 秒の CPU 時間 ≤ 5 ms、変更の処理 0 回、全部閉じるとスレッド 0（E184、WP5〜WP9）

### Tests for User Story 8

- [X] T041 [P] [US8] `crates/app/src/controller.rs` の tests に AX23（監視中に何も起きない間の `set_timer` 0・無効化 0）と、全タブ・ワークスペースを閉じた後に `FakeWatch` の `active()` が空で `shutdown` 相当（スレッドなし）になることのテストを書く

### Implementation for User Story 8

- [X] T042 [US8] `crates/app/src/watch_flow.rs` と `crates/app/src/controller.rs` を見直し、監視の対象が 0 になる経路（最後の外のタブを閉じる、ワークスペースを閉じる・置き換える）で必ず `unwatch` が呼ばれ `Win32FsWatch` のスレッドが終わること、`SelfChanges` の掃除がタイマーではなく次のまとまりの処理で行われることを確かめ、T041 を通す。`crates/platform/src/ui.rs` に `WatchProbe`・`ConflictBarProbe`・`TabProbeItem.conflict`／`confirm_next`・`PerfMark::FsApply`・`WindowHandler::probe_watch`／`probe_conflict_bar` を、`crates/platform-win32/src/perf.rs` に probe の JSON の `watch`・`conflict_bar`・`tabs[].conflict`／`confirm_next`・`marks.fsapply` を、`crates/app/src/controller.rs` に計数（`batches`・`overflows`・`stat_jobs`・`reloads`・`dir_reloads`）と、変更の反映の後の最初の描画での `mark_perf(FsApply)` を実装する（パス・名前は出さない）

**Checkpoint**: すべてのストーリーが動き、アイドル時に監視が何もしない

---

## Phase 11: Polish & Cross-Cutting Concerns

- [X] T043 [P] 設計書に plan「設計書との差分」を 1〜2 行ずつ注記する：`docs/02_Detailed_Design/08_Interface_Design/IF-002_ファイル変更通知.md` §3（外のフォルダのバッファ 4 KiB：A-019、まとめ表の上限：A-020、除外対象の中のタブ：A-003）、`docs/02_Detailed_Design/11_Module_Design/M-003_workers.md` §4（`StatTabs` は Io・`ClassifyPaths` は Scan）、`M-009_fileio.md` §4.2（`NeedConfirmExternal` の実装）、`M-010_tabs.md` §5（`conflict`・`confirm_on_next_save`・`ack` のビット）、`M-011_workspace.md` §4.8（読み込み済みのフォルダ、冪等な計画、作り直しの扱い：A-004・A-009・A-018）、`M-012_external_change.md` §4.1・§4.4（stat はワーカー、集合の差、`ack`、再読み込み中の編集：A-006・A-013・A-015）、`M-020_platform.md`（`FsWatch`・`WatchSink`・`FakeWatch`）、`M-027_win32_fswatch.md` §4・§5（シンク、一時ファイルの除外、上限）、`M-029_ui_shell.md`・`M-033_ui_overlays.md` §4.3（`draw_text` で描く）、`M-037_perf_harness.md` §3（`--only watch`・`watchperf`・`WM_APP + 0x53`・`ULIDE_PERF_WATCH_*`：A-021）、`00_Module_Common.md` §1.6（監視スレッドの寿命）
- [X] T044 [P] `cargo clippy --workspace -- -D warnings` と `cargo fmt --check` を通し、`crates/core/src/external_change.rs`・`crates/core/src/workspace/fs_apply.rs`・`crates/platform-win32/src/fswatch.rs`・`crates/app/src/{external_flow,watch_flow}.rs` の公開項目に設計書の ID を含む短い doc コメントを付ける。`grep` で `set_timer` の呼び出しがこの単位で増えていないこと、`FsOps::stat`・`read_file` の呼び出しが UI スレッドの経路に無いことを確かめる
- [X] T045 `cargo test --workspace` を通し、件数を記録する（開始時の件数との差：EC・TR・WT・SE・TP・IP・FW・K・CB・XF・AX の合計）
- [X] T046 quickstart.md §4 の手動確認（メモ帳・エクスプローラー・ごみ箱からの復元・`git checkout`・タスクマネージャー・可能ならネットワークドライブ）を行い、結果を `specs/010-external-change/e2e-report.md` に記録する

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを起動し、`SendInput` で操作し、外部の変更は道具（別プロセス）が行い、画面の取り込み・probe・ディスクの状態・プロセスの計測値で受入条件を確かめる（憲章「開発フローと品質ゲート」：Playwright は使わない）。手順と期待は [contracts/perf-cli.md](contracts/perf-cli.md) §1〜§5。

- [X] T047 `crates/perf/src/fixtures.rs` に `xw`（実行ごとの `xw-<乱数>`）・`outside`（10 フォルダ）と 2 つ目のウィンドウの起動（`Drop` で必ず終了）を、`crates/perf/src/probe.rs` に `tabs[].conflict`／`confirm_next`・`conflict_bar`・`watch`・`marks.fsapply` の読み取りを、`crates/perf/src/main.rs` に `e2e --only watch`・`watchperf` の引数とその解析のテストを足す。外部の変更は `std::fs` で書いて閉じた直後の QPC を起点にする（A-017）
- [X] T048 [P] [US8] `crates/perf/src/e2e_watch.rs` に E184（起動直後に監視なし・スレッドの数が同じ）を実装する
- [X] T049 [P] [US4] `crates/perf/src/e2e_watch.rs` に E185〜E189・E204（AC-059、US4-1〜5・8、FR-003・018・019、A-003・A-004）を実装する
- [X] T050 [P] [US1] `crates/perf/src/e2e_watch.rs` に E190〜E193・E206（AC-060・AC-082、US1-1〜4・6、FR-002・006・016）を実装する
- [X] T051 [P] [US2] `crates/perf/src/e2e_watch.rs` に E194〜E200（AC-061、US2-1〜5・7・8、FR-008〜010、A-016。バーの画素は `capture`）を実装する
- [X] T052 [P] [US3] `crates/perf/src/e2e_watch.rs` に E201〜E203（AC-062、US3-1〜4・6・7、FR-012・013、M-26。保存後のファイルのハッシュとタブの内容の比較）を実装する
- [X] T053 [P] [US5] `crates/perf/src/e2e_watch.rs` に E205（US5-1〜5、FR-021〜023、SC-005。20 ms ごとの probe で `.tmp-` の行を数える。単位 #9 が未実装ならツリーの操作の部分を SKIP と記録）を実装する
- [X] T054 [P] [US6] `crates/perf/src/e2e_watch.rs` に E207（US6-2、FR-024。`WM_APP + 0x53`）を実装する
- [X] T055 [P] [US7] `crates/perf/src/e2e_watch.rs` に E208（US7-1・2、FR-026、SC-012。`ULIDE_PERF_WATCH_FAIL=1`）を実装する
- [X] T056 [P] [US8] `crates/perf/src/watchperf.rs` に WP1〜WP9（contracts/perf-cli.md §3：外部操作の QPC と `marks.fsapply` の差、`ULIDE_PERF_INPUT_LOG` の入力遅延、`SendMessageTimeout(WM_NULL, 100 ms)`、`ULIDE_PERF_WATCH_OFF=1` を基準にした PWS の差、`CreateToolhelp32Snapshot` での監視のスレッドの数、CPU 時間）を実装する
- [X] T057 Release ビルドで `ulide-perf e2e --only watch`（E184〜E208）と `ulide-perf e2e`（E01〜E208）を実行し、すべて合格（SKIP は理由付き）することを確かめる。失敗したら原因を直して再実行し、結果（各ステップの合否・取り込み画像の場所・後始末の記録）を `specs/010-external-change/e2e-report.md` に記録する
- [X] T058 基準機で `ulide-perf watchperf`・`startup`・`idle`（S1）・`idle --s2`・`latency --s2` と exe の大きさを測り、spec SC-001・SC-002・SC-005〜SC-009・SC-011 の合否と値（`tree_apply_p50_ms`・`tree_apply_max_ms`・`reload_in_p50_ms`・`reload_out_p50_ms`・`reload_win2_p50_ms`・`reload_max_ms`・`burst_input_p95_ms`・`hangs`・`burst_settle_ms`・`overflows`・`self_reloads`・`temp_rows`・`idle_cpu_ms`・`idle_batches`・`idle_cpu_pct`・`watch_on_delta_mb`・`burst100_delta_mb`・`watch_threads`・`excluded_batches`・`excluded_cpu_ms`・コールド起動の中央値・S1／S2 の PWS・CPU・入力 p95・exe の増分）を `specs/010-external-change/e2e-report.md` に記録する。基準を超えたら憲章 原則 I の削減策の順で直す（基準を緩めない）（2026-12-02：コールド起動は最終の exe・RAMMap で中央値 64.7 ms（基準 100 ms）。最終の exe で watchperf 全 PASS・E2E 207/207。exe 1,816,064 B（+279,040 B）の内訳とともに e2e-report.md に記録）
- [X] T059 `quality-gate` を通し、`NOT READY` なら直して再実行する（2026-12-02：関連する過去の教訓は 0 件。fmt・clippy・test は合格。別セッションの fork は結論を返せなかったため、製品のコードを別のエージェントがレビューして READY・欠陥 0 件）

**Checkpoint**: 全ストーリーの受入条件と性能の基準が実アプリで確かめられ、利用者の環境に痕跡が残っていない

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup（Phase 1）**：単位 #1〜#7 の完了後すぐ。T002 の試作の結果で R-01・R-02・R-10・R-14 を確定してから T008 に入る。
- **Foundational（Phase 2）**：Setup の後。すべてのストーリーを止める。T013 のワークスペースの部分（開く・置き換えでの `sync`）は単位 #8 の後。
- **US1（Phase 3）**：Foundational の後。MVP（外のファイルだけでも動く）。
- **US2（Phase 4）・US3（Phase 5）**：US1 の後（`decide`・`ExternalFlow`・`reload` を使う）。US2 と US3 は互いに独立。
- **US4（Phase 6）**：Foundational の後、**単位 #8 の完了が前提**。US1〜US3 とは独立に進められる。
- **US5（Phase 7）**：US1（自分の保存）と US4（ツリー・一覧）の後。単位 #9 の `tree_ops` の記録は単位 #9 の後。
- **US6（Phase 8）**：US4 の後。
- **US7（Phase 9）・US8（Phase 10）**：Foundational の後（US8 の probe は E2E の前に必要）。
- **Polish（Phase 11）**：全ストーリーの後。
- **Final Verification**：Polish の後。T047 が他の E2E タスクの前提。

### Within Each User Story

- テストを先に書いて失敗を確かめる → core → ui → app の順に通す。
- 判定（core）と流れ（app の状態機械）は副作用なしで、controller は `XEffect` を実行するだけ。

### Parallel Opportunities

- Phase 2 のテスト T004〜T006 は別ファイルで並行できる。
- US2 の T022〜T024、US4 の T030・T031 のテストは並行できる。
- US4（単位 #8 の後）は US1〜US3 と並行に進められる。US7・US8 も Foundational の後なら並行できる。
- Final Phase の E2E の実装 T048〜T056 は同じ `e2e_watch.rs` の別の関数で、T047 の後なら並行できる（同時の編集は衝突に注意）。

---

## Parallel Example: Phase 2 のテスト

```text
Task: "crates/platform/src/fake.rs の tests に FW01〜FW04"
Task: "crates/core/src/external_change.rs の tests に WT01〜WT12"
Task: "crates/core/src/tabs.rs の tests に TR12・TR13（A-001 の missing を含む）"
```

## Parallel Example: User Story 2 のテスト

```text
Task: "EC03・EC04・EC14〜EC16、TR07・TR08・TR10・TR11・TR14（core）"
Task: "K68〜K71、CB01〜CB10（ui）"
Task: "XF07・XF12〜XF15、AX18〜AX20・AX24（app）"
```

---

## Implementation Strategy

### MVP First（User Story 1）

1. Phase 1（試作を含む）→ Phase 2 → Phase 3。
2. **止めて確かめる**：ワークスペース外のファイルを開き、メモ帳で書き換えて 2 秒以内に再読み込みと I-001 が出る（E191 相当）。自分の保存で再読み込みしない（AX09）。
3. この時点でアイドル時の CPU（監視中）を `idle` で確かめておく（原則 III の早期確認）。

### Incremental Delivery

1. US1 → US2（競合）→ US3（ディスク上に無し）で BRL-005 C1〜C3 を揃える（単位 #8 が未完了でも外のファイルで完結）。
2. 単位 #8 の後に US4（ツリー・一覧）→ US5（echo）→ US6（大量の変更）。
3. US7（監視の失敗）・US8（アイドルと probe）→ Polish → Final Verification。

---

## Notes

- [P] は別ファイル・依存なし。[Story] はストーリーへの追跡。
- 各タスクの後で `cargo test` を通し、論理的なまとまりごとに区切る（コミットは利用者の指示があるときだけ）。
- E2E の番号は E184〜E208（次の単位は E209 から）。キーのテストは K68〜K71。新しいダイアログの tag・`layout_owner`・タイマー ID は使わない。`WM_APP` は 0x53 を測定用に使う。
