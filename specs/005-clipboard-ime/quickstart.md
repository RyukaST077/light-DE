# Quickstart: クリップボードと日本語 IME 入力（単位 #5）の確認手順

前提：単位 #1〜#4 が実装済み（`cargo test --workspace` と単位 #1〜#4 の E2E が合格）。基準機（DEP-001）、Windows 11 標準の日本語 IME（ローマ字入力）が入っていること。Rust は `~/.cargo/bin`。
詳細な判定は [contracts/perf-cli.md](contracts/perf-cli.md)、表駆動テストは [contracts/core-ui-clipboard-ime.md](contracts/core-ui-clipboard-ime.md)。

## 1. 単体テスト（OS なし・Fake）

```powershell
cargo test -p ulide-core            # P01〜P15、I01〜I06、N01〜N07、S01〜S05
cargo test -p ulide-ui              # U01〜U14、K01
cargo test -p ulide-app             # G01〜G18
cargo test -p ulide-platform-win32  # W01〜W06（純関数）
cargo clippy --workspace -- -D warnings
```

期待：すべて合格。

## 2. E2E（Release の実アプリ）

```powershell
cargo build --release -p ulide-app -p ulide-perf
target\release\ulide-perf.exe e2e --only clip      # E80〜E90
target\release\ulide-perf.exe e2e --only ime       # E91〜E99（日本語 IME が必要）
target\release\ulide-perf.exe ime --cycles 30 --shots target\ulide-perf\ime-shots
target\release\ulide-perf.exe e2e                  # 全体（E01〜E99）の後退がないこと
```

期待：各ステップ `pass`。`ime`：`commit_ok` 30、`double_insert` 0、`candidate_below_line` 30、`ime_latency_ms.p95 ≤ 16.7`、`pws_mb.delta ≤ 1.0`、`idle_cpu_pct ≤ 0.1`。
測定中はマウス・キーボードに触らない。終了後、IME の状態とクリップボードは元に戻る。

## 3. 後退の確認（NFR-001〜004）

```powershell
target\release\ulide-perf.exe startup --runs 20     # 中央値 ≤ 100 ms
target\release\ulide-perf.exe idle                  # PWS ≤ 30 MB、CPU ≤ 0.1%
(Get-Item target\release\ulide.exe).Length          # ≤ 10 MB（単位 #4 からの増加を記録）
```

## 4. 手動確認（自動化しない部分）

| 手順 | 期待 |
| -- | -- |
| IDE で日本語・絵文字を含む 3 行を選択して Ctrl+C → メモ帳に Ctrl+V | 同じ文字列・同じ行の分かれ方（AC-030 の目視） |
| メモ帳で日本語を含む複数行をコピー → IDE で Ctrl+V | 同じ文字列（AC-030 の目視） |
| 表示スケール 100%・150%・200% のそれぞれで `ulide-perf ime --cycles 3 --shots <dir>`、または手で「にほんご」→ Space → Space | 変換中の文字列がキャレットの位置に下線付きで描かれ、候補の一覧がキャレットの行の直下に出る（SC-009、ASM-060） |
| 変換中にウィンドウを別のモニター（拡大率が違う）へ移す | 変換中の文字列と候補の位置がカーソルに追従する（FR-019） |
| 変換中に Alt+Tab で別のアプリへ切り替えて戻る | 変換中の文字列が確定している（A-004。R-07 の確認結果を e2e-report.md に記録） |

## 5. 記録

結果を `specs/005-clipboard-ime/e2e-report.md` に記録する（E80〜E99 の合否、`ime` の JSON、startup・idle・exe サイズ、手動確認の結果、R-07 の `CPS_COMPLETE` の同期性の確認結果）。
