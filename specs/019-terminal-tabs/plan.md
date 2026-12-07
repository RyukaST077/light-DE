# Implementation Plan: 複数ターミナルのタブ

**Branch**: `019-terminal-tabs` | **Date**: 2026-12-07 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/019-terminal-tabs/spec.md`（単位 #19、TM-04 の複数ターミナル）

## Summary

ターミナルパネルで複数のターミナルを開き、見出しのタブで切り替えて、個別に閉じられるようにする。並びの管理は `ulide-term` の純粋なデータ構造
`TermList` に置き、app は `Session` をターミナルの数だけ持つ。表示の部品と文字のキャッシュは 1 つを共有し、後ろのターミナルは既存の「知らせを止める」仕組みで静かにする。
土台として、ウィンドウに 1 つだったジョブをセッションごとに分ける。分けないと、1 つの強制終了で全ターミナルが終わる（R-01）。

## Technical Context

**Language/Version**: Rust stable（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: `windows`・`vte` ほか既存のもの。追加なし

**Storage**: なし（ターミナルの並びは保存しない）

**Testing**: `cargo test`（TL・SN・PW・TB・MT・キー表）、`ulide-perf e2e --only termtabs`（E323〜E340）、`termperf`（TM8 の拡張、TM11〜TM15）

**Target Platform**: Windows 11 x86_64

**Project Type**: デスクトップアプリ（Cargo workspace）

**Performance Goals**: 切り替え p95 ≤ 16.7 ms、後ろの 10 万行の間の入力 p95 ≤ 100 ms、終了から 4 秒で残るプロセス 0

**Constraints**: 追加 1 つあたり ≤ 1 MB（10 個で ≤ 10 MB）、アイドル CPU ≤ 0.1%、起動・アイドル・入力は基準値 +10% 以内、exe +64 KiB 以内

**Scale/Scope**: 10 個までを性能の確認の範囲とする（上限は設けない）。新しい製品のファイル 2 つ、E2E 18 件、測定 5 種と拡張 1 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目 | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 性能予算の枠と見積もり（原則 I） | PASS | 03 §6.2 のターミナルの枠（NFR-008 ≤ 10 MB）を使う。1 つ追加 0.2〜0.4 MB の見積もり（R-12）。TM11 で測る。起動の枠は使わない |
| 2 | 依存と判定記録（原則 II） | PASS | 追加なし |
| 3 | 起動時・アイドル時に動くもの（原則 III） | PASS | 開くまで何も作らない。後ろは UI を起こさない。プロセス数を 50 ms ごとに数えるのは、閉じている最大 3 秒の間だけで、アイドル時のポーリングではない（R-02） |
| 4 | 依存方向と `unsafe`（原則 IV） | PASS | 並びは `term`（OS・GUI なし）。`unsafe` は `platform-win32` と `perf` だけ。BRL-006・BRL-015 の判定は TL・MT・PW で網羅 |
| 5 | 通信・書き込み先・常駐物（原則 V） | PASS | 追加なし。プロセスの残留は PW22〜PW25・E336・E337・TM8 で確かめる。probe に文字の内容を出さない |
| 6 | 設計書の ID（原則 VI） | PASS | TM-04、FR-002・004・005・052〜063、NFR-001〜010・018・020、BRL-006・008・013・015、ASM-049・050・059・110、ADR-008、SCR-001・006・014、M-019・026・029・032・034・037 |

**設計書との差分（実装と同じ変更で直す。PO が 2026-12-07 に承認した仕様による）**：
- 01：TM-04 のうち複数ターミナルを FR／AC に展開する。ASM-059 のキーを改める。画面分割とシェルプロファイルは残す。
- 04：ASM-110 を「1 ウィンドウに複数」に改める。§8.1 に測定の結果を書く。
- 03 ADR-008・M-026 §4.4〜§4.6：ジョブを 2 段にし、閉じるときに残った子も終わらせる。
- M-019：開き直しを消す。M-029・M-032・SCR-001・SCR-006・SCR-014・00 共通 §3.6・§3.7・M-034：タブ、キー、メニュー、確認の対象。
- M-037、`docs/test-records/AC-076_AC-105.md`：probe・E2E・測定・キー。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart を含めて 1〜6 を再確認し、すべて PASS。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/019-terminal-tabs/
├── spec.md
├── plan.md                    # この文書
├── research.md                # R-01〜R-12
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── term-platform.md       # TL01〜TL10、Session の変更、PW20〜PW26
│   ├── ui-app.md              # コマンド・キー、TB01〜TB10、MT01〜MT24
│   └── perf-cli.md            # E323〜E340、TM8・TM11〜TM15
├── checklists/requirements.md
└── tasks.md                   # /feature-tasks が作る
```

### Source Code (repository root)

```text
crates/term/src/list.rs                  # 新規：TermList
crates/term/src/session.rs               # 開き直しを消す、running_count
crates/term/tests/session.rs             # SN13・SN13b・SN14・SN21
crates/platform-win32/src/job.rs         # Job（外側・内側）
crates/platform-win32/src/pty.rs         # 内側のジョブ、閉じる手順、wait_all
crates/platform-win32/src/perf.rs        # probe の書き出し
crates/platform/src/ui.rs                # TerminalProbe の項目
crates/ui/src/command.rs・keymap.rs      # コマンド・キー・メニュー
crates/ui/src/messages.rs                # 文言、総数
crates/ui/src/shell/termbar.rs           # 新規：見出しのタブ
crates/ui/src/shell.rs                   # 見出しの描画・マウスの振り分け
crates/app/src/terminal_flow.rs          # Terminals（複数化の本体）
crates/app/src/controller.rs・exit_flow.rs・main.rs
crates/perf/src/e2e_termtabs.rs          # 新規：E323〜E340
crates/perf/src/termperf.rs・probe.rs・e2e*.rs
docs/                                    # 上の「設計書との差分」
```

**Structure Decision**: 既存の workspace のまま。crate は足さない。

## 実装の順序と注意

1. **ジョブ（platform-win32）**：PW20〜PW26 を先に書き、失敗を確かめてから直す。1 つのターミナルの動きは変わらないので、ここまでで既存の E2E（terminal・exit）を通す。
2. **term**：`TermList` と TL。続いて `Session` の開き直しを消す（app の 3 と同じ変更にする。先に消すと、終了済みから開き直せなくなる）。
3. **app の複数化**：`Terminals` に替え、まずキー・見た目を変えずに `TerminalNew` と切り替えを通す。`AppState.terminal` を触る所はすべて `terminal_flow` の関数を通す。
4. **ui**：コマンド・キー・メニュー、`termbar`。
5. **閉じる・終了・IME・起動の失敗**：対象を必ず ID で持つ。添字で持つと、確認の間に並びが変わって別のターミナルを閉じる。
6. **perf**：probe は末尾に足す。メニューのキー O → N を全部直す。
7. **測定と記録**：前のビルドを `baseline/unit19/` に取ってから比べる。結果は `e2e-report.md`。設計書を直す。

過去の教訓（`knowledge/`）：
- 離れた 2 か所の無効化で間の行まで描かない。後ろのタブの表示だけが変わるときは、見出しだけを無効化する。
- 遅延の測定は、標本が目的の画面に届いたことを確かめる（TM12・TM13）。
- 履歴は大きな塊で確保する今の `scrollback.rs` を使い、解放後の残りを測る（TM15）。
