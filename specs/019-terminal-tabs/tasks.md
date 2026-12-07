---
description: "Task list for 019-terminal-tabs（複数ターミナルのタブ、backlog 単位 #19）"
---

# Tasks: 複数ターミナルのタブ

**Input**: `specs/019-terminal-tabs/`（plan.md、spec.md、research.md、data-model.md、contracts/、quickstart.md）

**Tests**: 契約の試験（TL・SN・PW・TB・MT・キー表）を各段階で先に書き、失敗を確かめてから実装する。最終確認は Playwright ではなく `ulide-perf e2e`。

## Phase 1: Setup

- [X] T001 変更前の Release ビルドを作り、`ulide.exe` を `baseline/unit19/` に置いて大きさを控える（比較用。git には入れない）

## Phase 2: Foundational（全ストーリーの前提）

**Purpose**: 1 つのターミナルの動きを保ったまま、複数を安全に持てるようにする

- [X] T002 PW20〜PW26 を `crates/platform-win32/src/pty.rs` の試験に書き、今の実装で PW20〜PW23・PW25 が失敗することを確かめる（contracts/term-platform.md §3）
- [X] T003 `WindowJob` を `Job` に改め、外側（`kill_on_close`）と内側（`plain`）を作り分ける（`crates/platform-win32/src/job.rs`）
- [X] T004 シェルを外側 → 内側のジョブに入れ、数・名前・強制終了を内側だけにする。利用者が閉じたときは残った子も 3 秒の期限で終わらせる（R-01・R-02、`crates/platform-win32/src/pty.rs`）
- [X] T005 `wait_active` を、全セッションを 1 つの期限で待つ `wait_all` に替える（R-03、`crates/platform-win32/src/pty.rs`、`crates/app/src/main.rs`）。PW20〜PW26 と既存の PW が合格
- [X] T006 Release ビルドで既存の `e2e --only terminal`・`--only exit` を実行し、1 つのターミナルの動きが変わらないことを確かめる
- [X] T007 [P] `TermList` と TL01〜TL10 を `crates/term/src/list.rs` に作り、`crates/term/src/lib.rs` に足す
- [X] T008 [P] `TerminalOpen` を `TerminalNew` に改め、`TerminalActivate`・`TerminalCloseId`・`TerminalNext`・`TerminalPrev` を足す。名前・有効の条件・試験も直す（`crates/ui/src/command.rs`）

**Checkpoint**: ジョブがセッションごとに分かれ、既存の E2E が合格

## Phase 3: User Story 1 - 別のターミナルを開いて使う (P1) 🎯 MVP

**Goal**: 追加とタブでの切り替え

**Independent Test**: 1 で ping、2 で echo、1 に戻ると続きが見える

- [X] T009 [P] [US1] TB01〜TB03・TB06〜TB09 と `TermTabItem`・`termbar` を `crates/ui/src/shell/termbar.rs` に作る（R-08）
- [X] T010 [US1] 見出しの描画・マウスの振り分けを `termbar` に替え、`set_terminal_header` を並びの受け渡しに替える（`crates/ui/src/shell.rs`）
- [X] T011 [US1] MT01〜MT09・MT17〜MT19・MT23 を `crates/app/src/terminal_flow/tests.rs` に書く
- [X] T012 [US1] `TerminalState` を `Terminals` に替え、追加・切り替え・入力・描画・知らせ・大きさ・ドラッグを前面に働かせる（data-model §2、R-05・R-06、`crates/app/src/terminal_flow.rs`、`crates/app/src/controller.rs`）
- [X] T013 [US1] 同じ変更で `Session` の開き直しと `ForgetLayouts` を消し、終了待ちを `closing` に移す。SN13・SN13b・SN14・SN21 を直す（R-07、`crates/term/src/session.rs`、`crates/term/tests/session.rs`）
- [X] T014 [US1] 変換の持ち主を覚え、切り替えの前に確定させて元へ送る（R-10、`crates/app/src/terminal_flow.rs`）
- [X] T015 [US1] メニューを［新しいターミナル(N)］に替える（`crates/ui/src/keymap.rs`、`crates/ui/tests/menus.rs`）

**Checkpoint**: US1 が単独で動く

## Phase 4: User Story 2 - 要らないターミナルだけを閉じる (P1)

**Goal**: 対象の 1 つだけを閉じる

**Independent Test**: 3 つの真ん中を閉じ、残り 2 つに入力できる

- [X] T016 [P] [US2] TB04・TB05・TB10 と、× ・中クリックを `crates/ui/src/shell/termbar.rs` に足す
- [X] T017 [US2] MT10〜MT16 を `crates/app/src/terminal_flow/tests.rs` に書く
- [X] T018 [US2] ID で対象を持つ閉じる処理・確認・最後の 1 つ・起動の失敗を実装する（R-07・R-11、`crates/app/src/terminal_flow.rs`、`crates/app/src/controller.rs`）

## Phase 5: User Story 4 - 終了してもシェルが残らない (P1)

**Goal**: 確認は 1 回、プロセスは残らない

**Independent Test**: 3 つで終了に応じないプログラムを動かして終了し、4 秒後に 0

- [X] T019 [P] [US4] `Session::running_count` と試験を足す（`crates/term/src/session.rs`、`crates/term/tests/session.rs`）
- [X] T020 [P] [US4] `c009_task`・`c002_task` に総数を渡し「ほか n 件」を出す（`crates/ui/src/messages.rs`）
- [X] T021 [US4] MT20〜MT22 を書き、全ターミナルの判定・名前・終了の要求を実装する（`crates/app/src/terminal_flow.rs`、`crates/app/src/terminal_flow/tests.rs`、`crates/app/src/exit_flow.rs`）

## Phase 6: User Story 3 - キーボードだけで操作する (P2)

**Goal**: VS Code と同じキー

**Independent Test**: キーボードだけで 3 つ開き、切り替え、閉じる

- [X] T022 [US3] キー表の試験を contracts/ui-app.md §1 に合わせて書き、失敗を確かめる（`crates/ui/tests/keymap.rs`）
- [X] T023 [US3] Ctrl+Shift+@・Ctrl+J・Ctrl+PageUp／PageDown の束縛、`terminal_keeps`、メニューの表示を直す（R-09、`crates/ui/src/keymap.rs`）
- [X] T024 [US3] `TerminalNext`・`TerminalPrev` の配線と試験（`crates/app/src/controller.rs`、`crates/app/src/terminal_flow/tests.rs`）

## Phase 7: Polish & Cross-Cutting

- [X] T025 `TerminalProbe` に `tabs`・`active_number`・`closing`・`add_rect` を足し、書き出しと解析を合わせる。MT24（`crates/platform/src/ui.rs`、`crates/platform-win32/src/perf.rs`、`crates/perf/src/probe.rs`、`crates/app/src/terminal_flow.rs`）
- [X] T026 測定ツールと既存の E2E を新しい動きに直す：メニューの O → N、終了済みからの開き直し、E308、見出し（`crates/perf/src/e2e_term.rs`、`e2e_settings.rs`、`e2e_keys.rs`、`termperf.rs`）
- [X] T027 TM8 の拡張と TM11〜TM15 を `crates/perf/src/termperf.rs` に足す（標本が届いたことを確かめる）
- [X] T028 [P] 要件・基本設計・アーキテクチャを直す：TM-04 の展開、ASM-059、ASM-110、ADR-008（`docs/01_Project_Design/01_Requirements.md`、`03_Architecture.md`、`04_Basic_Design.md`）
- [X] T029 [P] 詳細設計を直す：00 共通 §3.6・§3.7、SCR-001・006・014、M-019・026・029・032・034・037（`docs/02_Detailed_Design/`）
- [X] T030 `cargo xtask ci` に合格し、exe の増加が 64 KiB 以内（SC-008）

## Phase 8: Final Verification（`ulide-perf e2e`、Release ビルド）

- [X] T031 [US1] E323〜E326・E339・E340 を `crates/perf/src/e2e_termtabs.rs` に作り、`--only termtabs` を `crates/perf/src/e2e.rs` に登録する
- [X] T032 [US2] E327〜E331・E338 を `crates/perf/src/e2e_termtabs.rs` に足す
- [X] T033 [US4] E335〜E337 を `crates/perf/src/e2e_termtabs.rs` に足す
- [X] T034 [US3] E332〜E334 を `crates/perf/src/e2e_termtabs.rs` に足し、`docs/test-records/AC-076_AC-105.md` を直す
- [X] T035 `ulide-perf e2e` の全群を実行して全合格を確かめ、`specs/019-terminal-tabs/e2e-report.md` に記録する
- [X] T036 `termperf`（TM8・TM11〜TM15）と `run --kind auto --quick` を実行し、SC-002〜SC-008 の値を `specs/019-terminal-tabs/e2e-report.md` に記録して、04 §8.1 と `specs/backlog.md` に反映する

## Dependencies

- T001 → T002 → T003 → T004 → T005 → T006。T007・T008 は T002〜T006 と独立。
- US1（T007・T008 の後）→ US2 → US4。US3 は US1 の後ならよい。T012 と T013 は同じ変更にする。
- Polish は全ストーリーの後。T025・T026 → T027・T031〜T034 → T035 → T036。

## Parallel Examples

- Foundational：T007（`term`）と T008（`ui`）。
- US1：T009 と T011。US2：T016 と T017。US4：T019 と T020。
- Polish：T028 と T029。
- 実際の画面を使う T006・T035・T036 は、ほかの作業と同時に行わない。

## Implementation Strategy

1. MVP は Phase 1〜3（追加と切り替え）。ただし閉じる・終了が未完成なので、配布は US2・US4 まで終えてから。
2. 各 Checkpoint で `cargo test --workspace` を通す。
3. 予算を超えたら基準を緩めず、憲章 I の順（遅延初期化 → 上限の縮小 → …）で直す。
