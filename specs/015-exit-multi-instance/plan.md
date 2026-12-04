# Implementation Plan: 終了処理と複数起動

**Branch**: `015-exit-multi-instance` | **Date**: 2026-12-04 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/015-exit-multi-instance/spec.md`（単位 #14、FNC-003・FNC-005）

## Summary

終了の指示（×・Alt+F4・メニュー［終了］）に BRL-006 の確認を足す。未保存のタブがあれば C-001（保存して終了／保存せずに終了／キャンセル）、
ターミナルでコマンドが実行中なら C-002（終了する／キャンセル）を、この順で出す。状態機械 `ExitFlow` を `ulide-core::close_flow` に置き
（M-016 §4.1〜§4.4）、controller は Step を実行するだけにする。保存は既存の「保存して閉じる」の経路（`AfterSave::CloseFlow`）、
終了そのものは既存の `Controller::close`（ターミナルの終了要求 → 3 秒 → 強制終了、`main` の最大 3.5 秒の待ち）を使い、
「保存せずに終了」のときだけ退避のフォルダを消す。複数起動は既存の部品（プロセスごとの退避・外部変更の検知・設定の原子的な書き込み）で
成り立っているので、コードは変えず E2E で組み合わせを確かめる（R-09）。

## Technical Context

**Language/Version**: Rust stable（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: `windows` crate（既存）。追加なし

**Storage**: 変更なし（`%LOCALAPPDATA%\UltraLightIDE\` の退避・設定・エラーログ。形式は同じ）

**Testing**: `cargo test`（core の表駆動 X01〜X16、ui の messages、app の controller の EF テスト）、`ulide-perf e2e --only exit`（E285〜E299）、`exitperf`

**Target Platform**: Windows 11 x86_64

**Project Type**: デスクトップアプリ（Cargo workspace）

**Performance Goals**: 確認なしの終了でウィンドウが消えるまで ≤ 100 ms・プロセスの終了 ≤ 1 s（SC-003）、AC-007 の 4 秒で 0 個（SC-002）

**Constraints**: 起動 +3 ms 以内、アイドルの PWS +0.2 MB 以内・CPU ≤ 0.1%、入力の p95 +1.0 ms 以内、exe +30 KiB 以内（SC-006〜SC-009）

**Scale/Scope**: 状態機械 1 つ、ダイアログ 2 種、controller の入口 2 つと入力の止め方、E2E 15 件、測定 1 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動時：何も足さない（終了の指示まで何も作らない）。メモリ：終了の流れの間だけ `ExitFlow`（タブ数 × 8 B）。入力経路：保存中かの判定（`Option` の確認 1 回）だけ。exe ≈ +10〜20 KB（≤ 30 KiB）。`exitperf`・`startup`・`idle`・`latency` で実測して記録 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 追加なし |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | タイマー・スレッド・監視なし。確認は終了の指示のときだけ。実行中の判定もそのときだけ（既存の `is_running`） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | 決定表は `ulide-core::close_flow`（OS・GUI なし）に置き、X01〜X16 で BRL-006 の C1〜C4 と M-016 §4.2 の全行を網羅（NFR-019）。文言は `ulide-ui::messages`。`unsafe` の追加なし（win32 は変えない） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込みは既存の保存と退避のフォルダの削除だけ。終了後にプロセスを残さない（AC-007、E295〜E297 で確認）。「保存せずに終了」以外では退避を消さない（キャンセル後も異常終了に備える） |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-003・004・005、FR-003〜005・007・069、AC-003〜007・082、BRL-006・007・015、EX-001・004・005・011、ASM-029・038・049・050、SCR-005・006・017・018、C-001・C-002、S-21・S-40・S-41・M-22・M-32、M-001・M-002・M-014・M-016・M-019・M-036・M-037 |

**設計書との差分（原則 VI。要件（FR／AC／BRL）と食い違うものは無い。実装と同じ変更で設計書に注記する）**：
- M-016 §5：`Step` を 1 つにせず、終了用の `ExitStep`・`ExitAnswer` を分ける。`AskUnsaved` はタブの ID の列（要約は controller が作る）、`AskRunning` は引数なし（名前は controller が `running_children()` で取る）（R-01）。
- M-016 §4.3：「ウィンドウを非表示にする」は `win.close()`（ウィンドウの破棄）で満たす。ターミナルの終了待ちは既存の `main` の `wait_active(3_500)`（R-03）。
- M-016 §4.2「保存せずに終了」の `discard_on_exit` はタブごとの印ではなく流れの `discard` 1 つで持ち、`Terminate` のときだけ退避のフォルダを消す（R-08）。
- probe の `TabsProbe.exiting`（M-037）。E2E の番号 E285〜E299、ダイアログの tag 19・20、ボタンの ID 141〜143。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。起動時・アイドル時に動くものは無い。
新しい依存は無い。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/015-exit-multi-instance/
├── spec.md
├── plan.md              # この文書
├── research.md          # R-01〜R-10
├── data-model.md        # ExitFlow・一覧・probe
├── quickstart.md
├── contracts/
│   ├── core-exit.md     # ExitFlow の API と X01〜X16
│   ├── ui-app-exit.md   # 文言・tag・controller の入口と EF テスト
│   └── perf-cli.md      # E285〜E299、exitperf
├── checklists/requirements.md
└── tasks.md             # /feature-tasks が作る
```

### Source Code (repository root)

```text
crates/core/src/close_flow.rs        # ExitFlow・ExitStep・ExitAnswer・ExitPhase ＋ X01〜X16
crates/ui/src/messages.rs            # C-001・C-002 の文言・tag・ボタン、exit_unsaved_lines ＋ MS テスト
crates/app/src/exit_flow.rs          # 新規：controller の終了の流れ（start・dialog_done・save_finished・入力の止め方の判定）＋ EF テスト
crates/app/src/controller.rs         # AppExit・close_requested の入口、close(win, discard)、on_save_finished の振り分け、入力の入口のガード、probe
crates/app/src/recovery_flow.rs      # before_close(.., discard)
crates/app/src/terminal_flow.rs      # running_now()・running_names()（終了用の判定）
crates/platform/src/ui.rs            # TabsProbe.exiting
crates/platform-win32/src/perf.rs    # probe の書き出しに exiting
crates/perf/src/probe.rs             # exiting の解析
crates/perf/src/e2e_exit.rs          # 新規：E285〜E299
crates/perf/src/exitperf.rs          # 新規：EX1・EX2
crates/perf/src/e2e.rs・main.rs       # --only exit、exitperf の登録
docs/02_Detailed_Design/11_Module_Design/M-016_close_flow.md ほか   # 設計書との差分の注記
```

**Structure Decision**: 既存の workspace の構成のまま。新しいファイルは app の `exit_flow.rs`（controller.rs が大きいため、`settings_flow.rs` と同じく流れごとに分ける）と perf の 2 つだけ。

## 実装の要点（順序と注意）

1. **core**：`ExitFlow` と X01〜X16 を先に作る（表のとおり。`running` は応答ごとに受け取る）。
2. **ui**：`c001_task`・`c002_task`・`exit_unsaved_lines`。C-002 のプロセス名の行は `c009_running` を共用する。
3. **app**：
   - `start_exit`：排他の判定（`exit_flow`・`close_flow`・`dialogs`・設定画面）→ `ExitFlow::start`。
   - `on_save_finished` は `exit_flow.saving() == Some(tab)` を `close_flow` より先に見る。
   - `close(win, discard)`：`before_close(.., discard)`。既存の呼び出し（テスト）は `discard=false`。
   - 入力の入口（`key_down` など）の先頭で `exit_flow` が `Saving` なら捨てる。
   - `ExitStep::Abort` で `exit_flow = None`。`sync_doc`・`sync_ime` で画面を戻す。
4. **probe**：`exiting` を TabsProbe に足し、win32 の書き出しと perf の解析を合わせる（既存の probe の行の末尾に足して互換を保つ）。
5. **perf**：E285〜E299、`exitperf`。TaskDialog はアクセスキーで押す。強制終了は `TerminateProcess`、プロセスの数え方は既存の `proc.rs`（IDE の子孫）。
6. **測定と記録**：`e2e-report.md` に E2E・測定・exe の差を書き、設計書の注記（M-016・M-002・M-037）を入れる。
