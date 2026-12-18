# Tasks: Git のソース管理パネルと基本操作（変更一覧・ステージング・コミット・ブランチ切替／作成）

**Input**: Design documents from `specs/023-git-source-control/`

**Prerequisites**: `plan.md`, `spec.md`, `research.md`, `data-model.md`, `contracts/`

**Organization**: Tasks are grouped by user story to enable independent implementation and testing of each story.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies)
- **[Story]**: Which user story this task belongs to (`US1`, `US2`, `US3`, `US4`)

---

## Phase 1: Setup (Baseline & Verification Prep)

**Purpose**: 変更前の Release ビルド（単位 #22）を性能・サイズ比較のベースラインとして固定する。

- [X] T001 Save Unit #22 Release binary (`target/release/ulide.exe`) to `target/ulide-perf/baseline-unit23-ulide.exe` and verify baseline byte size

---

## Phase 2: Foundational (Core, Platform, UI Common & Workers)

**Purpose**: 全ユーザーストーリーが共有する純ロジック・安全な `git.exe` 実行層・コマンド／キー／メニュー／メッセージ基盤・ワーカー定義を整備する。

- [X] T002 Implement `DiffScope`, `ChangeSection`, `ChangeKind`, `ChangeEntry`, `RepoStatus.changes` extraction in `parse_status`, `BranchItem`, `parse_branches`, `validate_branch_name`, `filter_branches`, and `validate_commit_message` with SC01〜SC10 & BR01〜BR09 unit tests in `crates/core/src/git.rs`
- [X] T003 Extend `DiffTabData` with `scope: DiffScope`, key reuse by `(source_path, scope)`, and `close_diff_tabs_for` with BR10〜BR12 unit tests in `crates/core/src/tabs.rs`
- [X] T004 [P] Extend `GitOp` with 10 new closed variants (`DiffUnifiedStaged`, `DiffUnifiedUnstaged`, `StageFile`, `StageAll`, `UnstageFile`, `UnstageAll`, `Commit`, `ListBranches`, `SwitchBranch`, `CreateBranch`) in `crates/platform/src/git.rs` and update `FakeGitRunner` in `crates/platform/src/fake.rs`
- [X] T005 [P] Add `layout_owner::SC_COMMIT_INPUT` / `BRANCH_PICKER_INPUT` and extend `GitProbe` fields in `crates/platform/src/ui.rs` and JSON serialization in `crates/platform-win32/src/perf.rs`
- [X] T006 Implement new `GitOp` command-line building, strict `validate_op` (path/branch/message), stderr merge to stdout pipe for write ops, and GP09〜GP14 unit/integration tests in `crates/platform-win32/src/git.rs`
- [X] T007 [P] Add 8 new commands (`ViewSourceControl`, `ViewExplorer`, `GitStageFile`, `GitUnstageFile`, `GitStageAll`, `GitUnstageAll`, `GitCommit`, `GitSwitchBranch`) in `crates/ui/src/command.rs`, shortcuts (`Ctrl+Shift+G`, `Ctrl+Shift+E`, `Ctrl+Shift+B`) and menus in `crates/ui/src/keymap.rs`, `PopupOwner::SourceControl` in `crates/ui/src/shell/tabbar.rs`, context menu & tests in `crates/ui/src/shell/menu.rs`, `crates/ui/tests/menus.rs`, and `crates/ui/tests/keymap.rs`
- [X] T008 [P] Add `E-404`〜`E-406` (tags 24〜26), `I-414`〜`I-422`, and Source Control / Branch Picker UI labels with unit tests in `crates/ui/src/messages.rs`
- [X] T009 Extend `Job`, `Notify`, `GitOpErrorKind` stderr classification, and `Lane::Git` handlers for `DiffScope` unified diff, stage/unstage, commit, list/switch/create branch in `crates/app/src/workers.rs`

**Checkpoint**: Core・Platform・UI 共通・Workers がコンパイル・単体テスト全合格し、各ユーザーストーリーの実装へ進める状態。

---

## Phase 3: User Story 1 - ソース管理パネル表示・切替・差分／元ファイル表示 (Priority: P1) 🎯 MVP

**Goal**: 左サイドバーを `Explorer` / `SourceControl` で切り替え（起動時未生成）、3 セクション仮想化一覧からステージ差分・作業差分・元ファイルを開けるようにする。

**Independent Test**: `Ctrl+Shift+G` でパネルが開き、3 セクションと件数が正確に表示され、`Enter` でステージ差分／作業差分、`O` で元ファイルが開き、`Ctrl+Shift+E` でツリーへ戻り、非 Git・無効時は案内文のみ表示される。

- [X] T010 [US1] Implement `SidebarMode` (`Explorer` / `SourceControl`) and `status_git_rect` tracking in `crates/ui/src/shell.rs`
- [X] T011 [US1] Create lazy `SourceControlView` (header, commit box, 3-section virtualized change list, scrollbar, inline actions, keyboard/mouse/IME, context menu, unit tests) in `crates/ui/src/source_control_view.rs` and export it in `crates/ui/src/lib.rs`
- [X] T012 [US1] Extend `GitFlow` for `DiffScope` (`Head`/`Staged`/`Unstaged`) unified diff planning/application and change list accessors in `crates/app/src/git_flow.rs`
- [X] T013 [US1] Wire lazy `Option<SourceControlView>`, `ViewSourceControl`/`ViewExplorer`, painting, mouse/keyboard/IME routing, context menu, diff/file open, and workspace-switch reset in `crates/app/src/controller.rs`
- [X] T014 [US1] Add US1 integration tests (lazy init, sidebar toggle, empty/non-git guidance, `DiffScope::Staged`/`Unstaged` dual diff tabs, open file) in `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: User Story 1 が単独で動作し結合テスト合格。

---

## Phase 4: User Story 2 - ファイル単位・一括ステージング／アンステージングと変更破棄連携 (Priority: P1)

**Goal**: パネルの行操作・`Space`・一括操作・コンテキストメニュー・［Git(G)］メニューからステージ／アンステージ（初期コミット前・サブフォルダ対応）およびパネルからの確認付き変更破棄（`C-011`）を排他制御付きで実行する。

**Independent Test**: 個別ステージ・アンステージ、一括ステージ・アンステージ（初期コミット前含む）、アクティブタブメニュー操作、およびパネルからの確認付き変更破棄が動作し、同時書き込み排他（`I-421`）とエラー通知（`E-406`）が機能する。

- [X] T015 [US2] Implement single/all stage & unstage planning, `in_flight_write` mutual exclusion (`I-421`), initial-commit & subfolder scope handling, and panel discard target planning in `crates/app/src/git_flow.rs`
- [X] T016 [US2] Wire `ScAction::{StageFile, UnstageFile, StageAll, UnstageAll, DiscardFile}`, `Command::{GitStageFile, GitUnstageFile, GitStageAll, GitUnstageAll}`, `PopupOwner::SourceControl`, and `Notify::GitWriteDone` (`E-406` / auto-refresh) in `crates/app/src/controller.rs`
- [X] T017 [US2] Add US2 integration tests (single/all stage & unstage, initial commit `rm --cached`, subfolder scope, busy lock `I-421`, panel discard `C-011` cancel/approve/untracked guard) in `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: User Story 1・2 が結合テスト含め完全動作。

---

## Phase 5: User Story 3 - ソース管理パネルからのコミット作成 (Priority: P1)

**Goal**: コミットメッセージ入力（IME 対応）＋［コミット］／`Ctrl+Enter` で事前検証付きローカルコミットを実行し、成功時クリア＆同期、失敗時入力保持＆`E-404` 表示を実現する。

**Independent Test**: ステージ済み変更あり＋メッセージ入力でコミットが作成され入力欄がクリア・状態同期され、空／ステージ 0 件／コンフリクト中／作成者未設定失敗の各異常系で期待どおり通知され入力内容が保持される。

- [X] T018 [US3] Implement commit pre-validation (`I-414` empty, `I-415` no staged, `I-416` conflicts), `plan_commit`, and commit completion/error handling (`I-417` / `E-404`) in `crates/app/src/git_flow.rs`
- [X] T019 [US3] Wire `ScAction::Commit`, `Command::GitCommit` (open panel & focus commit input), input clear on success, input preservation on error, and `E-404` dialog in `crates/app/src/controller.rs`
- [X] T020 [US3] Add US3 integration tests (commit success & clear, empty/no-staged/conflict guards, identity-missing `E-404` keeping message) in `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: 変更確認 → ステージ → コミットの一連ワークフローが完結。

---

## Phase 6: User Story 4 - ローカルブランチの一覧表示・切替・新規作成 (Priority: P2)

**Goal**: `Ctrl+Shift+B`・メニュー・ステータスバー／パネルのブランチ名クリックで軽量オーバーレイ `BranchPicker` を開き、ローカルブランチ絞り込み・非強制切替・厳格検証付き新規作成を実現する。

**Independent Test**: ステータスバークリックまたは `Ctrl+Shift+B` でオーバーレイが開き、絞り込み→切替、新規作成＋切替、不正ブランチ名拒否、競合切替失敗時の非破壊保護（`E-405`）、および切替後の差分タブ自動クローズが動作する。

- [X] T021 [US4] Create lazy `BranchPicker` overlay (filter input, branch list with current marker, create-branch row, invalid-name hint, keyboard/mouse/IME, unit tests) in `crates/ui/src/overlays/branch_picker.rs` and export it in `crates/ui/src/overlays.rs`
- [X] T022 [US4] Implement `plan_list_branches`, `plan_switch_branch`, `plan_create_branch`, and branch completion/error handling (`I-418` / `I-419` / `E-405`) in `crates/app/src/git_flow.rs`
- [X] T023 [US4] Wire `Option<BranchPicker>`, `Command::GitSwitchBranch`, status bar Git click (`status_git_rect`), overlay paint/input/IME/close, auto-closing all diff tabs on switch success, and `E-405` dialog in `crates/app/src/controller.rs`
- [X] T024 [US4] Add US4 integration tests (list & filter, switch same-branch no-op, switch other branch closing diff tabs, create new branch, invalid name rejection, conflict failure `E-405`, status bar click) in `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: 全 4 ユーザーストーリーが単体・結合テスト含め完結。

---

## Phase 7: Polish & Cross-Cutting Concerns

**Purpose**: 観測プローブの配線、設計書同期（憲章 VI）、CI 全段合格の確認。

- [X] T025 Wire extended `GitProbe` fields in `crates/app/src/controller.rs` and extend `GitInfo` deserialization in `crates/perf/src/probe.rs`
- [X] T026 [P] Synchronize design documents (`docs/01_Project_Design/01_Requirements.md`, `docs/01_Project_Design/02_Business_Process.md`, `docs/01_Project_Design/04_Basic_Design.md`, `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`, `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`, `docs/test-records/AC-076_AC-105.md`) per Constitution Principle VI
- [X] T027 Run `cargo xtask ci` and fix any formatting, clippy, test, dependency-direction, or security scan issues

---

## Phase 8: Final Verification (E2E, Perf & Quality Gate) — ALWAYS INCLUDED

**Purpose**: 実 Release ビルドに対する E2E（E387〜E398＋全群）、性能・サイズ測定、品質ゲートを通過させ、`e2e-report.md` と `specs/backlog.md` を記録する。

- [X] T028 [US1] Implement E387〜E389 (Source Control panel toggle/counts, non-Git/disabled guidance, Staged/Unstaged diff tabs & open file) in `crates/perf/src/e2e_git.rs`
- [X] T029 [US2] Implement E390〜E392 (single/all stage & unstage, initial commit & menu stage/unstage, panel discard `C-011` cancel/approve/guard) in `crates/perf/src/e2e_git.rs`
- [X] T030 [US3] Implement E393〜E395 (commit creation & sync, empty/no-staged/conflict validation, identity-missing `E-404` & input preservation) in `crates/perf/src/e2e_git.rs`
- [X] T031 [US4] Implement E396〜E398 (status bar click & branch switch, new branch create / invalid name / conflict `E-405`, dark theme / workspace switch / SCR-019 isolation / orphan 0) in `crates/perf/src/e2e_git.rs` and update `SIZE_GROWTH_MAX` check if needed in `crates/perf/src/gitperf.rs`
- [X] T032 Build Release (`cargo build --release -p ulide-app`), run `ulide-perf e2e --only git` (40/40) and full `ulide-perf e2e`, and verify 100% pass
- [X] T033 Run performance & stability gates (`ulide-perf gitperf --baseline target/ulide-perf/baseline-unit23-ulide.exe`, `ulide-perf run --kind auto --quick --no-push`, `ulide-perf soak --minutes 3`, `ulide-perf termperf --only tm6,tm7`), record results in `specs/023-git-source-control/e2e-report.md`, update `specs/backlog.md`, pass `quality-gate`, commit, and push

---

## Dependencies & Execution Order

- **Phase 1 (T001)** → **Phase 2 (T002〜T009)** → **Phase 3〜6 (US1 → US2 → US3 → US4)** → **Phase 7 (T025〜T027)** → **Phase 8 (T028〜T033)**.
- Within Phase 2: T004/T005 and T007/T008 can proceed in parallel once T002/T003 define core types.
- MVP increment = Phase 1 + Phase 2 + Phase 3 (US1).
