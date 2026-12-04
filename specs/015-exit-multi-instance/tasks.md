---
description: "Task list for 015-exit-multi-instance（終了処理と複数起動、backlog 単位 #14）"
---

# Tasks: 終了処理と複数起動

**Input**: Design documents from `specs/015-exit-multi-instance/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、
[contracts/core-exit.md](contracts/core-exit.md)、[contracts/ui-app-exit.md](contracts/ui-app-exit.md)、[contracts/perf-cli.md](contracts/perf-cli.md)、[quickstart.md](quickstart.md)。
単位 #1〜#13・#16 が完了していること（`ulide-perf e2e` の既存の 273 件が合格）。

**Tests**: 含める（憲章 原則 IV・NFR-019：BRL-006 の決定表を表駆動で網羅）。正は contracts の **X01〜X16**（core-exit.md）、**MS**・**EF**（ui-app-exit.md）。
画面の動作は最終フェーズの E2E（Release ＋ SendInput ＋ probe ＋ プロセスの一覧、**E285〜E299**、`--only exit`）と測定（`exitperf`、`startup`・`idle`・`latency`）で確かめる。
Win32 ネイティブのアプリでブラウザを使わないため、Playwright の代わりに既存の `ulide-perf e2e` を使う（単位 #1〜#13 と同じ）。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。`/target` の読み取りは権限設定で禁止されているので、比較用は `baseline/unit14`。
- 新しい crate は入れない。`unsafe` の追加は `ulide-perf` だけ（win32 の probe の書き出しの 1 項目を除く）。
- 番号：ダイアログの tag 19・20、ボタン 141〜143、E2E は E285〜E299。タイマー・スレッド・`WM_APP` は足さない。
- 起動時・アイドル時に動くものを足さない。
- `specs/001`〜`014` のファイルは編集しない。コミットは利用者の指示があるときだけ。

## Format: `[ID] [P?] [Story] Description`

---

## Phase 1: Setup

- [X] T001 比較用のビルドを `baseline/unit14/release/ulide.exe` に作る（research.md「開始時点」：2,424,832 B）

---

## Phase 2: Foundational（全ストーリーが使う）

- [X] T002 `crates/core/src/close_flow.rs` に `ExitFlow`・`ExitStep`・`ExitAnswer`・`ExitPhase` と表駆動テスト X01〜X16 を実装する（contracts/core-exit.md、data-model §1.3）
- [X] T003 [P] `crates/ui/src/messages.rs` に `EXIT_UNSAVED_TAG`(19)・`EXIT_RUNNING_TAG`(20)・`BTN_SAVE_EXIT`/`BTN_DISCARD_EXIT`/`BTN_EXIT`(141〜143)・`C001_MAIN`・`C002_MAIN`/`C002_SUB`・`exit_unsaved_lines`・`c001_task`・`c002_task` と MS テストを足す（contracts/ui-app-exit.md §1）
- [X] T004 [P] `crates/platform/src/ui.rs` の `TabsProbe` に `exiting: u8` を足し、`crates/platform-win32/src/perf.rs` の書き出しと `crates/perf/src/probe.rs` の解析を合わせる（行の末尾に足す）
- [X] T005 `crates/app/src/exit_flow.rs`（新規）と `crates/app/src/controller.rs`：`AppState.exit_flow`、`start_exit`（排他：exit_flow・close_flow・dialogs・設定画面）、Step の実行、`dialog_done` の tag 19・20、`AppExit`・`close_requested` の入口を差し替え、`close(win, discard)`、probe の `exiting`

---

## Phase 3: User Story 1 - 未保存のまま終了しても内容を失わない (P1)

**Goal**: C-001 と 3 つの選択肢。**Independent Test**: EF テスト、E286〜E291。

- [X] T006 [US1] `crates/app/src/exit_flow.rs`：C-001 の行（`needs_close_confirm` のタブ、並び順、表示名 — 親フォルダ）を作る
- [X] T007 [US1] `crates/app/src/controller.rs`：`on_save_finished` で `exit_flow.saving()` を先に見て `Saved`/`SaveFailed`/`SaveCancelled` を渡す。`SaveTab` は `FlowIn::CmdSave(id, AfterSave::CloseFlow)`
- [X] T008 [US1] `crates/app/src/recovery_flow.rs`：`before_close(tabs, workers, now_ms, discard)`。`discard` なら `Finish{keep:false}` だけ（既存の RF17・RF18 は discard=false）
- [X] T009 [US1] `crates/app/src/controller.rs`：保存中（`ExitPhase::Saving`）は `key_down`・`key_up`・`char_input`・`mouse`・`menu_result`・`ime` の入力を捨てる
- [X] T010 [US1] EF テスト（C1・C-001 の表示と行・保存して終了の順序・保存せずに終了でフォルダが消える・キャンセル・2 回目の指示の無視・保存中の入力の破棄・タブを閉じる流れの最中の無視・`session_ending` で確認なし）を `crates/app/src/exit_flow.rs` に書く

## Phase 4: User Story 2 - 保存に失敗したら終了しない (P1)

- [X] T011 [US2] EF テスト：保存失敗（読み取り専用の偽 FS）で `close` されず、タブは dirty、退避のフォルダが残る。2 タブ目で失敗したとき 1 タブ目は保存済み

## Phase 5: User Story 3 - 実行中のコマンドの確認 (P1)

- [X] T012 [US3] `crates/app/src/terminal_flow.rs`：`running_now(st) -> bool`（Running なら `is_running().unwrap_or(true)`）と `running_names(st)` を足し、`AskRunning` で C-002 を出す
- [X] T013 [US3] EF テスト：実行中の偽セッションで C-002 → キャンセル（閉じない）・終了する（`close` 1 回）、プロンプト待ちでは C-002 を出さない

## Phase 6: User Story 4 - 確認の順序 (P2)

- [X] T014 [US4] EF テスト：C4 の順序（C-001 → 保存せずに終了 → C-002）、C-002 のキャンセルで退避のフォルダとタブが残る、間にコマンドが終わったら C-002 を出さない

## Phase 7: User Story 5 - 複数起動 (P2)

- [X] T015 [US5] 単一インスタンスの仕組みが無いこと・退避の走査が他のウィンドウのフォルダを対象外にすることをコードで確かめ、research.md R-09 に結果を書く（変更が要れば最小限で直す）

## Phase 8: User Story 6 - 重くしない (P2)

- [X] T016 [US6] `crates/perf/src/exitperf.rs`（新規）に EX1・EX2 を実装し `crates/perf/src/main.rs` に登録する（contracts/perf-cli.md §2）

---

## Phase 9: Polish

- [X] T017 `cargo test --workspace`・`cargo clippy --workspace --all-targets -- -D warnings`・`cargo fmt --all --check` を通す
- [X] T018 設計書に差分の注記を入れる（plan.md「設計書との差分」：M-016 §4.2・§4.3・§5、M-002、M-037）

---

## Phase 10: Final Verification（E2E と測定。Playwright の代わりに `ulide-perf`）

- [X] T019 `crates/perf/src/e2e_exit.rs`（新規）に E285〜E299 を実装し、`crates/perf/src/e2e.rs` の `--only exit` と全群に登録する
- [X] T020 [US1] E285〜E291 を実行して合格を確かめる
- [X] T021 [US2] E292〜E294 を実行して合格を確かめる
- [X] T022 [US3] E295〜E297 を実行して合格を確かめる
- [X] T023 [US4] E298 を実行して合格を確かめる
- [X] T024 [US5] E299 と既存の E206 を実行して合格を確かめる
- [X] T025 [US6] `exitperf`・`startup --runs 20`・`idle`・`latency --samples 100 --warm none`（前のビルドと交互）と exe のサイズを測り、SC-002〜SC-009 を `specs/015-exit-multi-instance/e2e-report.md` に記録する
- [X] T026 `ulide-perf e2e`（全群）で E01〜E299 が全合格することを確かめ e2e-report.md に件数を書く。`specs/backlog.md` の単位 #14 の Implement を ✅ にする

---

## Dependencies & Execution Order

- T002 → T005 → US の各フェーズ。T003・T004 は T002 と並行可。
- US1（T006〜T010）が US2〜US4 の前提。US5・US6 は T005 の後なら独立。
- Final Verification は T019 → T020〜T024（並行可）→ T025 → T026。

## Parallel Example

```text
T002 core/src/close_flow.rs ｜ T003 ui/src/messages.rs ｜ T004 probe（platform・win32・perf）
```

## Implementation Strategy

MVP は US1〜US3（P1：確認と保存失敗での中止・実行中の確認）。US4 は US1・US3 の組み合わせ、US5 は検証が中心、US6 は測定。
