# Quickstart: テキスト編集の基本（単位 #2）の確認手順

前提：単位 #1（`specs/001-app-shell-skeleton`）の実装が完了し、その quickstart が通っていること。基準機（DEP-001）、表示スケール 100%、他のアプリを閉じた状態。
コマンドは Git Bash（`export PATH="$HOME/.cargo/bin:$PATH"`）。

## 1. ビルドと静的検査

```bash
cargo build --release
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

期待：すべて成功。`cargo test -p ulide-core` に contracts/core-editor.md の E01〜E44・B01〜B08 が含まれ、全件合格（SC-003）。`cargo tree -p ulide-core` の外部依存が `ropey`・`unicode-segmentation`（とその推移的依存）だけ。

## 2. 編集の E2E（SC-002）

```bash
target/release/ulide-perf e2e --only edit --shots target/e2e-shots
```

期待：E20〜E34 がすべて `pass: true`（contracts/perf-cli.md §1）。終了コード 0。取り込み画像は `target/e2e-shots/`（コミットしない）。
単位 #1 の E01〜E13 も続けて通ること：`ulide-perf e2e`（`--only` なし）。

## 3. 入力遅延（SC-001、NFR-005）

```bash
target/release/ulide-perf latency --samples 100 --lines 1000
```

期待：`input_latency_ms.p95 ≤ 16.7`、`failures` 0、`input_latency_e2e_ms` が記録されている。結果の JSON を `e2e-report.md` に貼る（この単位では暫定記録：A-001）。

## 4. 高 DPI（SC-004、AC-052）

1. 表示スケール 100% で `ulide-perf dpi` を実行（初回は `target/ulide-perf/dpi-baseline.json` を作る）。
2. Windows の［設定］→［システム］→［ディスプレイ］→［拡大/縮小］を 125% にし、`ulide-perf dpi` を実行。150%・175%・200% でも同じ。
3. 表示中の変更：100% で IDE を起動し、数行入力してカーソルを 3 行目に置く → 拡大率を 150% に変える → `ulide-perf dpi --attach`。期待：`pass: true`、ウィンドウが新しい大きさで描き直され、内容・カーソル・先頭行が変わっていない（目視と probe）。
4. 最後に 100% に戻す。

期待：5 段階すべてで `awareness_pmv2: true`、`line_pitch_px` が `expected_px` ±1、`edge_contrast` が基準の 80% 以上。

## 5. 性能の後退がないこと（SC-005）

```bash
target/release/ulide-perf startup --runs 20            # ウォーム（参考）
target/release/ulide-perf startup --runs 20 --rammap <RAMMap64.exe のパス>   # コールド（管理者）
target/release/ulide-perf idle
ls -l target/release/ulide.exe
```

期待：コールド中央値 ≤ 100 ms、`pws_max_mb ≤ 30`、`cpu_avg_pct ≤ 0.1`、`children` 0、exe ≤ 10,000,000 バイト。単位 #1 の記録と比べて大きく悪化していないこと。

## 6. 手で触る確認（目視）

| 操作 | 期待 |
| -- | -- |
| 日本語 IME をオンにして「にほんご」→ 変換 → 確定 | 確定した文字列が挿入される（変換中の表示は IME の既定のウィンドウ。インライン表示は単位 #5） |
| 長い行（1 行 10,000 文字以上）を入力して End・Home・横スクロール | 入力・移動が遅くならない。横スクロールで行の右側が見える |
| `Ctrl+A` → 文字入力 → `Ctrl+Z` | 全体が置き換わり、Undo 1 回で元に戻る |
| ダーク／ライトの各テーマ（OS のアプリモードを切り替えて再起動） | 現在行・選択・行番号・キャレット・スクロールバーの色がテーマに合う |

## 7. 記録

`specs/002-text-editing-basics/e2e-report.md` に、2〜5 の出力（JSON）と実行日時・Windows のビルド番号・表示スケールを残す。完了前に `quality-gate` を通す。
