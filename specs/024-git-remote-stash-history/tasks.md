# Tasks: Git のリモート同期・Stash・ファイル履歴（明示 Fetch/Pull/Push・Stash・オンデマンド履歴／Blame）

**Input**: Design documents from `/specs/024-git-remote-stash-history/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/, quickstart.md

**Organization**: Tasks are grouped by user story to enable independent implementation and testing of each story.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies)
- **[Story]**: Which user story this task belongs to (e.g., US1, US2, US3, US4)
- Include exact file paths in descriptions

---

## Phase 1: Setup (Baseline & Verification Prep)

**Purpose**: 変更前ベースライン Release バイナリの確認と準備

- [X] T001 Capture unit #23 baseline Release executable at `target/ulide-perf/baseline-unit24-ulide.exe` (`2,593,792 B`) for `gitperf` GP1/GP4/GP6 comparison

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: 全ユーザーストーリーの土台となる `core`・`platform`・`platform-win32`・`ui` 共通定義・`workers` を整備する

**⚠️ CRITICAL**: No user story work can begin until this phase is complete

- [X] T002 Implement `CommitOid`, extended `DiffScope` (`History`/`Blame`/`Commit(CommitOid)`), `StashEntry`, `FileLogEntry`, `BlameLine`, validators (`validate_stash_ref`, `validate_stash_message`), parsers (`parse_stash_list`, `filter_stashes`, `parse_file_log`, `parse_blame_porcelain`, `unix_secs_to_ymd`), formatters (`format_file_history`, `format_blame`), and unit tests (OID01〜06, ST01〜08, HL01〜06, BL01〜08) in `crates/core/src/git.rs`
- [X] T003 Extend `DiffTabData` (`line_oids: Vec<CommitOid>`), `diff_display_name`, `Tab::from_diff`, `Tabs::open_or_update_diff`, and unit tests (TB01〜06) in `crates/core/src/tabs.rs`
- [X] T004 [P] Add 11 `GitOp` variants (`Fetch`, `Pull`, `Push`, `ListStashes`, `StashPush`, `StashApply`, `StashPop`, `StashDrop`, `FileLog`, `Blame`, `ShowCommitDiff`) in `crates/platform/src/git.rs` and update mock handling in `crates/platform/src/fake.rs`
- [X] T005 [P] Add `layout_owner::STASH_PICKER_INPUT` and extend `GitProbe` with unit #24 telemetry fields in `crates/platform/src/ui.rs` and JSON serialization in `crates/platform-win32/src/perf.rs` and `crates/perf/src/probe.rs`
- [X] T006 Implement Win32 command-line building, strict input validation (`validate_stash_ref`, `validate_stash_message`, `validate_commit_oid`), `-c core.hooksPath=NUL`, `-c credential.interactive=never`, `merge_stderr`, output caps, and unit/real-git tests (GP15〜GP22) in `crates/platform-win32/src/git.rs`
- [X] T007 [P] Add 6 new commands (`GitFetch`, `GitPull`, `GitPush`, `GitStash`, `GitFileHistory`, `GitBlame`, `Command::ALL` 74 items) in `crates/ui/src/command.rs`, shortcuts `Ctrl+Alt+H`/`Ctrl+Alt+B` and updated `GIT_ITEMS` (28 items, unique access keys) in `crates/ui/src/keymap.rs`, and update tests in `crates/ui/tests/keymap.rs` and `crates/ui/tests/menus.rs`
- [X] T008 [P] Add unit #24 messages (`C-012`, `E-407`, `E-408`, `I-423`〜`I-435`, tags 27〜29, `BTN_GIT_STASH_DROP`, error causes, `StashPicker` labels) and unit tests in `crates/ui/src/messages.rs`
- [X] T009 Extend `Workers` with `GIT_REMOTE_TIMEOUT` (30 s), extended `GitOpErrorKind` & `classify_git_error`, extended `GitWriteOp`, new `Job`/`Notify` variants (`GitListStashes`/`GitStashes`, `GitFileHistory`/`GitFileHistory`, `GitBlame`/`GitBlame`, `GitShowCommitDiff` → `GitDiffUnified`), and worker unit tests in `crates/app/src/workers.rs`

**Checkpoint**: Foundation ready — `cargo test --workspace` passes and all 4 user stories can be implemented cleanly

---

## Phase 3: User Story 1 - 明示操作でリモート同期（Fetch / Pull / Push）を行う (Priority: P1) 🎯 MVP

**Goal**: 利用者の明示操作のみで Fetch / Pull (`--ff-only`) / Push をバックグラウンド実行し、進行・完了通知、状態自動更新、差分タブ閉鎖、原因別エラー表示（`E-407`）、排他・タイムアウト・キャンセルを実現する

**Independent Test**: ローカル bare リモート接続のリポジトリで未要求通信 0 を確認したうえで Fetch / Pull / Push 正常系と Detached HEAD / 初期コミット前 / コンフリクト中 / 分岐 / 上流未設定 / 排他異常系を結合テストで確認する

- [X] T010 [P] [US1] Add Pull (`↓`) and Push (`↑`) header buttons (`ScAction::Pull`, `ScAction::Push`) with hover/click/busy handling and unit tests in `crates/ui/src/source_control_view.rs`
- [X] T011 [US1] Implement `plan_remote_sync`, `on_write_done` remote handling, `remote_busy` / `remote_ops_completed` state and unit tests in `crates/app/src/git_flow.rs`
- [X] T012 [US1] Wire `Command::GitFetch` / `GitPull` / `GitPush`, `ScAction::Pull` / `Push`, progress notice (`I-423`), completion notices (`I-424`〜`I-426`), `E-407` error dialog, virtual diff auto-close on Pull, and integration tests in `crates/app/src/controller.rs` and `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: User Story 1 independently functional and tested

---

## Phase 4: User Story 2 - Stash で作業途中の変更を一時退避・復元・削除する (Priority: P1)

**Goal**: 遅延生成・閉鎖時即解放の軽量 `StashPicker` オーバーレイから、Stash の保存・一覧絞り込み・Apply（非破壊）・Pop・確認付き Drop（`C-012`）をキーボード完結で実行できるようにする

**Independent Test**: `StashPicker` の単体テストと、保存／一覧／Apply／Pop／Drop（キャンセル・承認）／変更なし／競合失敗（`E-408`）の結合テストで確認する

- [X] T013 [P] [US2] Create `StashPicker` overlay (`StashPickerAction`, `StashPickerProbe`, lazy open/close, filter/message `TextInput`, IME support, Save/Apply/Pop/Drop keyboard & mouse handling, transient text rendering, theme support, unit tests) in `crates/ui/src/overlays/stash_picker.rs`, export in `crates/ui/src/overlays.rs`, and register in `crates/app/tests/no_exec.rs`
- [X] T014 [US2] Implement `plan_list_stashes`, `on_stashes_done`, `plan_stash_push`, `plan_stash_apply`, `plan_stash_pop`, `plan_stash_drop_confirm`, `confirm_stash_drop`, `cancel_stash_drop`, `on_write_done` stash handling, and unit tests in `crates/app/src/git_flow.rs`
- [X] T015 [US2] Wire `Command::GitStash`, `StashPicker` lifecycle/input/IME/paint/cursor/workspace-reset, `C-012` confirmation dialog, `E-408` error dialog, `I-429`〜`I-432` notices, virtual diff auto-close, and integration tests in `crates/app/src/controller.rs` and `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: User Stories 1 and 2 independently functional and tested

---

## Phase 5: User Story 3 - オンデマンドでファイル履歴と各コミットの差分を閲覧する (Priority: P2)

**Goal**: 追跡済みファイルから `Ctrl+Alt+H`／メニューで最新 100 件のリネーム追従ファイル履歴を仮想タブで開き、コミット行の `Enter`／ダブルクリックで該当コミットの差分タブへ遷移できるようにする

**Independent Test**: ファイル履歴取得・重複再利用・対象外通知（`I-433`）・コミット行からの差分タブ遷移・ヘッダ行での `I-435` 通知を結合テストで確認する

- [X] T016 [US3] Implement `plan_file_history`, `on_file_history_done`, `plan_commit_diff`, `on_unified_done` (`DiffScope::Commit`) and unit tests in `crates/app/src/git_flow.rs`
- [X] T017 [US3] Wire `Command::GitFileHistory`, `DiffScope::History` tab open/update, `Enter` and left double-click commit drilldown on virtual `History` tabs, `I-433` / `I-435` notices, `active_git_view` probe, and integration tests in `crates/app/src/controller.rs` and `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: User Stories 1, 2, and 3 independently functional and tested

---

## Phase 6: User Story 4 - オンデマンドでファイルの Blame（行ごとの変更履歴）を閲覧する (Priority: P2)

**Goal**: 追跡済みファイルから `Ctrl+Alt+B`／メニューで行別 Blame を仮想タブで開いて元カーソル行へ自動移動し、コミット済み行の `Enter`／ダブルクリックで該当コミットの差分タブへ遷移できるようにする

**Independent Test**: Blame 取得・元カーソル行同期・未コミット行表示＆`I-435` 通知・コミット済み行からの差分タブ遷移・重複再利用・対象外通知（`I-434`）を結合テストで確認する

- [X] T018 [US4] Implement `plan_blame`, `on_blame_done` (preserving source cursor line) and unit tests in `crates/app/src/git_flow.rs`
- [X] T019 [US4] Wire `Command::GitBlame`, `DiffScope::Blame` tab open/update + cursor/scroll jump to source line, `Enter` and left double-click commit drilldown (`I-435` on uncommitted lines), `I-434` notices, and integration tests in `crates/app/src/controller.rs` and `crates/app/src/controller/tests/git_tests.rs`

**Checkpoint**: All 4 user stories independently functional and tested

---

## Phase 7: Polish & Cross-Cutting Concerns

**Purpose**: 設計書同期・CI 品質ゲート・横断確認

- [X] T020 [P] Synchronize project design docs per Constitution VI: `docs/01_Project_Design/01_Requirements.md` (§7.3, §7.3.4, ASM-031, ASM-059), `docs/01_Project_Design/02_Business_Process.md` (BRL-017), `docs/01_Project_Design/04_Basic_Design.md` (§2.3, §8.1), `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`, `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`, and `docs/test-records/AC-076_AC-105.md`
- [X] T021 Run `cargo xtask ci` and confirm all 9 stages pass with zero warnings/errors

---

## Final Phase: Verification (E2E & Performance) — ALWAYS INCLUDED

**Purpose**: Release ビルドに対する実アプリ E2E（`SendInput` + 画面・プローブ検証）および性能・メモリ・サイズ測定を完了し、証跡を記録する

- [X] T022 [US1] Add E2E tests E399〜E402 (explicit Fetch/Pull/Push with local bare remote, error handling, zero unsolicited remote calls) in `crates/perf/src/e2e_git.rs`
- [X] T023 [US2] Add E2E tests E403〜E406 (StashPicker save, filter, Apply, Pop, Drop with C-012 cancel/confirm, empty & conflict handling) in `crates/perf/src/e2e_git.rs`
- [X] T024 [US3] Add E2E tests E407〜E408 (on-demand File History virtual tab, deduplication, Enter commit diff drilldown, non-tracked/non-Git notices) in `crates/perf/src/e2e_git.rs`
- [X] T025 [US4] Add E2E tests E409〜E410 (on-demand Blame virtual tab + cursor line sync + commit diff + uncommitted line notice, dark theme, workspace switch reset, SCR-019 isolation, 0 orphan processes after exit) in `crates/perf/src/e2e_git.rs`
- [X] T026 Build Release `ulide-app` and run `ulide-perf e2e --only git` (52/52) and full `ulide-perf e2e` suite confirming all pass
- [X] T027 Run `ulide-perf gitperf --baseline target\ulide-perf\baseline-unit24-ulide.exe`, `ulide-perf run --kind auto --quick --no-push`, `ulide-perf soak --minutes 3`, and `ulide-perf termperf --only tm6,tm7`, confirming all budgets PASS
- [X] T028 Record full E2E and performance results in `specs/024-git-remote-stash-history/e2e-report.md` and update `specs/backlog.md`

---

## Dependencies & Execution Order

- **Phase 1 → Phase 2**: Baseline already captured (T001 `[X]`). Phase 2 foundational tasks complete before US1〜US4.
- **Phase 2 parallelism**: T004 (`platform/git`), T005 (`GitProbe`), T007 (`command`/`keymap`), T008 (`messages`) touch distinct files and can run in parallel after or alongside T002→T003; T006 (`platform-win32/git`) depends on T004; T009 (`workers`) depends on T002, T004.
- **Phase 3〜6 (User Stories)**: Ordered by priority (US1 → US2 → US3 → US4). Within US1/US2, UI tasks (T010, T013) are `[P]` with `git_flow.rs` tasks (T011, T014).
- **Phase 7 → Final Phase**: Polish & `cargo xtask ci` before Release E2E & perf verification.
