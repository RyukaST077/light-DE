# Implementation Plan: ターミナル専用のウィンドウ

**Branch**: `020-terminal-window` | **Date**: 2026-12-08 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/020-terminal-window/spec.md`（単位 #20）

## Summary

IDE から `ulide.exe --terminal-window "<作業フォルダ>"` を別プロセスで起動し、ターミナルだけのウィンドウを開く。中身は単位 #19 の `terminal_flow` と今の
`AppHandler`・`Shell` を使い回し、レイアウト・キー・メニューだけを「ターミナルだけ」の形に切り替える。開いた後は IDE とのつながりを持たないので、どちらを閉じても影響しない。

## Technical Context

**Language/Version**: Rust stable（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: `windows`・`vte` ほか既存のもの。追加なし

**Storage**: なし（設定は読むだけ。退避には触らない）

**Testing**: `cargo test`（ST・LA・KW・MW・SW・TW）、`ulide-perf e2e --only termwin`（E341〜E358）、`termperf`（TM16〜TM19）

**Target Platform**: Windows 11 x86_64

**Project Type**: デスクトップアプリ（Cargo workspace）

**Performance Goals**: 開くまでの中央値 ≤ 100 ms、専用ウィンドウの入力 p95 ≤ 16.7 ms、閉じて 4 秒で残るプロセス 0

**Constraints**: 専用ウィンドウ ≤ 5 MB、待機 CPU ≤ 0.1%、IDE の起動・アイドル・入力は変更前 +10% 以内、開閉の後に IDE に残る増加 ≤ 0.5 MB、exe +32 KiB 以内

**Scale/Scope**: 新しい製品のファイル 3 つ（小さい）、E2E 18 件、測定 4 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目 | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 性能予算の枠と見積もり（原則 I） | PASS | 専用ウィンドウは別プロセスなので、起動 100 ms・メモリ 30 MB の枠をそれ自身に使う。見積もり 50〜70 ms、2〜3 MB（R-11）。IDE の枠は引数を 1 回読む分だけ。TM16〜TM19 で測る |
| 2 | 依存と判定記録（原則 II） | PASS | 追加なし |
| 3 | 起動時・アイドル時に動くもの（原則 III） | PASS | IDE は何も足さない。専用ウィンドウは利用者が求めたシェルだけを起動し（CON-006）、退避の確認・監視・ワーカーを動かさない。プロセスの作成は短命のスレッドで行う（R-03） |
| 4 | 依存方向と `unsafe`（原則 IV） | PASS | 引数の判定は純関数、起動は `platform` の trait。`unsafe` は `platform-win32` だけ |
| 5 | 通信・書き込み先・常駐物（原則 V） | PASS | 追加なし。先に起動しておくプロセスは無い。全部閉じれば 0（E348・E352・E353） |
| 6 | 設計書の ID（原則 VI） | PASS | FR-001・004・005・052〜069、NFR-001〜005・008・010・018・020、BRL-006・013・015〜017、ASM-013・029・031・059・110、ADR-008、SCR-001・006・014・018、M-001・002・020・021・026・029・034・036・037 |

「単一プロセス・単一実行ファイル」（憲章の技術的制約、03 §2）：1 プロセス＝1 ウィンドウのまま、複数起動（FR-069、ASM-029）の 1 つとして動く。実行ファイルも 1 つのまま。違反ではない。

**設計書との差分（実装と同じ変更で直す。PO が 2026-12-08 に承認した仕様と計画による）**：
- 01：§7.3.1 の末尾（未実装）を規則の表に改める。ASM-013 に「製品が自分を起動するときだけの引数」を注記する。ASM-059 にキーを足す。
- 02 BRL-017・01 ASM-031：「実行は、利用者がターミナルでコマンドを入力した場合のみ」に、「新しいターミナルウィンドウの操作で、動いている製品自身を起動する場合」を足す。
  ファイルを開く操作・ツリーの操作で何も実行しない規則は変えない。PO が 2026-12-08 に、計画と合わせて承認した（憲章 VI）。M-026・IF-001 も合わせる。
- 04：ASM-110、§8.1。画面の一覧に SCR-019。
- SCR-019（新規：ターミナルウィンドウ）、SCR-018（E-302）、00 共通 §3.6・§3.7、SCR-001（メニュー）。
- M-001・M-002・M-020・M-021・M-026・M-029・M-034・M-036・M-037、`docs/test-records/AC-076_AC-105.md`。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart を含めて 1〜6 を再確認し、すべて PASS。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/020-terminal-window/
├── spec.md
├── plan.md                    # この文書
├── research.md                # R-01〜R-11
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── launch.md              # 引数、起動、E-302（ST・LA）
│   ├── ui-app.md              # キー、メニュー、レイアウト、app（KW・MW・SW・TW）
│   └── perf-cli.md            # E341〜E358、TM16〜TM19
├── checklists/requirements.md
└── tasks.md                   # /feature-tasks が作る
```

### Source Code (repository root)

```text
crates/platform/src/launch.rs             # 新規：WindowLauncher（fake.rs に FakeLauncher）
crates/platform-win32/src/launcher.rs     # 新規：自分の実行ファイルを起動する
crates/platform-win32/src/window.rs       # 専用ウィンドウの位置と大きさ
crates/ui/src/command.rs・keymap.rs       # コマンド、専用ウィンドウのキー表とメニュー
crates/ui/src/messages.rs                 # E-302、タイトル
crates/ui/src/shell.rs・shell/menu.rs     # term_only のレイアウト・描画・メニュー
crates/app/src/startup.rs                 # 新規：引数の判定
crates/app/src/main.rs・controller.rs・terminal_flow.rs
crates/term/src/keys.rs                   # F6 をシェルへ送る（E357 で見つかった）
crates/app/tests/no_exec.rs               # 起動を許す場所を 1 つ足す
xtask/scan-rules.toml                     # 同じ例外（launcher.rs）を process-exec に足す
crates/perf/src/e2e_termwin.rs            # 新規：E341〜E358
crates/perf/src/termperf.rs・proc.rs・main.rs
docs/                                     # 上の「設計書との差分」
```

**Structure Decision**: 既存の workspace のまま。crate は足さない。

## 実装の順序と注意

1. **比較用のビルド**：変更前の `ulide.exe` を `baseline/unit20/` に置く（git の対象外）。
2. **起動**：引数の判定（ST）と `WindowLauncher`（LA）。パスの往復は、実際に OS の分解を通して確かめる。
3. **ui**：`term_only` のレイアウト・キー・メニュー。SW04（IDE の形が変わらない）を先に通す。
4. **app**：専用ウィンドウの起動・閉じる・タイトル。閉じる判定は 1 つの関数にまとめ、コマンドの後とターミナルのダイアログの後に呼ぶ（R-07）。
5. **IDE 側**：メニュー・キー・E-302。
6. **perf と実機**：`termwin` → 全群 → 測定。子の PID を記録してから操作する。
7. **記録**：`e2e-report.md` と設計書。

過去の教訓（`knowledge/`）：
- 子プロセスを作る前に、引き継ぐ状態を決める（INC-20261203-001）。専用ウィンドウが Ctrl+C 無視の印つきで起動されても、シェルの起動前に外す今の処理が効くことを E350 の ping への Ctrl+C で確かめる。
- 遅延の測定は、標本が目的のウィンドウに届いたことを確かめる（TM18）。
