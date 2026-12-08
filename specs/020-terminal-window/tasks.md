---
description: "Task list for 020-terminal-window（ターミナル専用のウィンドウ、backlog 単位 #20）"
---

# Tasks: ターミナル専用のウィンドウ

**Input**: `specs/020-terminal-window/`（plan.md、spec.md、research.md、data-model.md、contracts/、quickstart.md）

**Tests**: 契約の試験（ST・LA・KW・MW・SW・TW）を各段階で先に書き、失敗を確かめてから実装する。最終確認は Playwright ではなく `ulide-perf e2e`。

## Phase 1: Setup

- [X] T001 変更前の Release ビルドの `ulide.exe` を `baseline/unit20/` に置いて大きさを控える（比較用。git には入れない。PO 承認 2026-12-08）。Release ビルドを作り直す前に行う

## Phase 2: Foundational（全ストーリーの前提）

**Purpose**: 「ターミナルだけ」の形と、自分を起動する口を、IDE の動きを変えずに用意する

- [X] T002 [P] `WindowLauncher` を `crates/platform/src/launch.rs` に、`FakeLauncher` を `crates/platform/src/fake.rs` に作り、`crates/platform/src/lib.rs` に足す（data-model §2）
- [X] T003 [P] `StartMode` と `parse` を ST01・ST03 の試験とともに `crates/app/src/startup.rs` に作る（data-model §1）
- [X] T004 `Win32Launcher` を ST02・LA01〜LA04 の試験とともに `crates/platform-win32/src/launcher.rs` に作り、`crates/app/tests/no_exec.rs` に許す数を足す（R-02・R-03）
- [X] T005 `TerminalNewWindow`、IDE のキー・メニュー、専用ウィンドウのキー表・メニューを KW01・KW02 の試験とともに足す（R-05、`crates/ui/src/command.rs`、`crates/ui/src/keymap.rs`、`crates/ui/tests/keymap.rs`、`crates/ui/tests/menus.rs`）
- [X] T006 `Shell` に `term_only` のレイアウト・描画・フォーカス・キー・メニューバーを、KW03・KW04・MW01〜MW03・SW01〜SW04 の試験とともに足す（R-04・R-05、`crates/ui/src/shell.rs`、`crates/ui/src/shell/menu.rs`）

**Checkpoint**: 既存の試験が変更なしで合格（SW04）

## Phase 3: User Story 1 - ターミナルを別のウィンドウで開く (P1) 🎯 MVP

**Goal**: IDE から開き、ワークスペースのフォルダで使える

**Independent Test**: 開いたウィンドウで `cd` を実行し、ワークスペースのフォルダが出る

- [X] T007 [US1] TW01〜TW05・TW13〜TW15 の試験を `crates/app/src/terminal_flow/tests.rs` に書く
- [X] T008 [US1] 専用ウィンドウの起動（空のタブ、最初の `resized` でターミナル 1 つ、`term_cwd`、本文の描画を飛ばす、タイトル）を実装する（R-01・R-06、`crates/app/src/controller.rs`、`crates/app/src/terminal_flow.rs`、`crates/ui/src/messages.rs`）
- [X] T009 [US1] `TerminalNewWindow` の配線と、失敗の E-302（tag 21）を実装する（R-03、contracts/launch.md §3、`crates/app/src/controller.rs`、`crates/app/src/terminal_flow.rs`、`crates/ui/src/messages.rs`）
- [X] T010 [US1] `main` で `StartMode` を分け、専用ウィンドウの位置と大きさを足す（R-09・R-10、`crates/app/src/main.rs`、`crates/platform-win32/src/window.rs`）

**Checkpoint**: US1 が単独で動く

## Phase 4: User Story 2 - 専用ウィンドウの中で、複数のターミナルを使う (P1)

**Goal**: タブの操作が IDE と同じで、最後の 1 つでウィンドウが閉じる

**Independent Test**: 3 つ開いて切り替え、真ん中を閉じ、残りに入力できる

- [X] T011 [US2] TW06〜TW10 の試験を書き、閉じる判定を 1 か所に実装する（R-07、`crates/app/src/terminal_flow.rs`、`crates/app/src/controller.rs`、`crates/app/src/terminal_flow/tests.rs`）

## Phase 5: User Story 3 - IDE と専用ウィンドウが互いに影響しない (P1)

**Goal**: 終了の範囲がウィンドウごとに分かれ、退避に触らない

**Independent Test**: IDE を終了しても ping が続き、専用ウィンドウを閉じると 4 秒後に 0

- [X] T012 [US3] TW11・TW12 の試験を書き、退避の確認を飛ばす（R-08、`crates/app/src/controller.rs`、`crates/app/src/terminal_flow/tests.rs`）

## Phase 6: User Story 4 - キーボードだけで開いて使う (P2)

**Goal**: 開く・加える・切り替える・閉じるがキーボードでできる

**Independent Test**: マウスなしで一通り操作する

- [X] T013 [US4] 専用ウィンドウのキーが app まで届くこと（Ctrl+Tab、開くキーの押し続け、Ctrl+J・Ctrl+W がシェルへ渡る）の試験を足し、足りない配線を直す（`crates/app/src/terminal_flow/tests.rs`、`crates/app/src/controller.rs`）

## Phase 7: Polish & Cross-Cutting

- [X] T014 専用ウィンドウの PID・ウィンドウを見つけて操作する道具と、引数つきの直接起動を足す（`crates/perf/src/proc.rs`、`crates/perf/src/e2e_termwin.rs`）
- [X] T015 TM16〜TM19 を `crates/perf/src/termperf.rs` に足す（標本が届いたことを確かめる）
- [X] T016 [P] 要件・業務・基本設計を直す：§7.3.1、ASM-013・031・059・110、BRL-017、§8.1、画面の一覧（`docs/01_Project_Design/`）
- [X] T017 [P] 詳細設計を直す：SCR-019（新規）、SCR-001・018、00 共通 §3.6・§3.7、IF-001、M-001・002・020・021・026・029・034・036・037（`docs/02_Detailed_Design/`）
- [X] T018 `cargo xtask ci` に合格し、exe の増加が 32 KiB 以内（SC-007）

## Phase 8: Final Verification（`ulide-perf e2e`、Release ビルド）

- [X] T019 [US1] E341〜E345・E358 を `crates/perf/src/e2e_termwin.rs` に作り、`--only termwin` を `crates/perf/src/main.rs` に登録する
- [X] T020 [US2] E346〜E349 を `crates/perf/src/e2e_termwin.rs` に足す
- [X] T021 [US3] E350〜E354 を `crates/perf/src/e2e_termwin.rs` に足す
- [X] T022 [US4] E355〜E357 を `crates/perf/src/e2e_termwin.rs` に足し、`docs/test-records/AC-076_AC-105.md` を直す
- [X] T023 `ulide-perf e2e` の全群を実行して全合格を確かめ、`specs/020-terminal-window/e2e-report.md` に記録する
- [X] T024 `termperf`（TM16〜TM19）、`run --kind auto --quick`、変更前のビルドとの比較を実行し、SC-002〜SC-007 の値を `specs/020-terminal-window/e2e-report.md` に記録して、04 §8.1 と `specs/backlog.md` に反映する

## Dependencies

- T001 は Release ビルドを作り直す前（T018・T019 より前）。T002 → T004。T005 → T006。T002〜T006 → US1 → US2 → US3・US4。
- T008〜T013 は同じファイルを触るので順に行う。
- Polish は全ストーリーの後。T014 → T015・T019〜T022 → T018 → T023 → T024。

## Parallel Examples

- Foundational：T002（`platform`）と T003（`app/startup.rs`）。T004 と T005（`platform-win32` と `ui`）。
- Polish：T016 と T017。
- 実際の画面を使う T023・T024 は、ほかの作業と同時に行わない。

## Implementation Strategy

1. MVP は Phase 1〜3。ただし閉じる・終了が未完成なので、配布は US2・US3 まで終えてから。
2. 各 Checkpoint で `cargo test --workspace` を通す。
3. 予算を超えたら基準を緩めず、憲章 I の順（遅延初期化 → 上限の縮小 → …）で直す。
