# Quickstart: 全画面の描き直しの高速化（単位 #16）の確認手順

測定は開発機（i5-12400、144 Hz、96 DPI）の Release ビルドで、**測定中は PC に触らない**（入力は最前面のウィンドウに送られる）。コマンドは `target\release\ulide-perf.exe`（以下 `ulide-perf`）。結果は `e2e-report.md` に貼る。

## 1. 前提

- `cargo build --release --workspace` が通る。日本語 IME（0x0411）があること（既存の ime 群のため）。
- 単位 #8 の UI が接続済みかを probe（`"tree":null` かどうか）で確かめ、記録に書く（tree の群を含めるか決める）。
- 基準値（Phase 0）は、この単位の変更を入れる前のビルドで取る（A-006）。同じ日に最後の判定も行うのが望ましい。

## 2. Phase 0：基準値（この単位の変更の前）

| 測るもの | コマンド | 記録する値 |
| -- | -- | -- |
| 文字入力 | `ulide-perf latency --samples 100` × 3 | `input_latency_ms.p95` |
| PageDown | `ulide-perf latency --page --samples 100` × 3 | `input_latency_ms.p95` |
| タブの切り替え | `ulide-perf latency --tab-switch --samples 100` × 3 | `input_latency_ms.p95` |
| 検索語の入力 | `ulide-perf findperf` × 3 | `sync_p95_ms`（ほかの項目も） |
| アイドル | `ulide-perf idle`、`ulide-perf idle --tabs 10 --dirty 3` | `pws_max_mb`・`cpu_avg_pct`・`exe_bytes` |
| 起動 | `ulide-perf startup --runs 20` | `median_ms` |

## 3. Phase 0：原因の特定（計測点と `paintprof` を入れた後）

各シナリオ（`find`・`page`・`tab`）で次を実行し、出力の 1 行を貼る。

```
ulide-perf paintprof --scenario find
ulide-perf paintprof --scenario find --warm pin
ulide-perf paintprof --scenario find --warm sibling
ulide-perf paintprof --scenario find --warm other
ulide-perf paintprof --scenario find --gap 200
ulide-perf paintprof --scenario page
ulide-perf paintprof --scenario page --warm sibling
ulide-perf paintprof --scenario page --gap 30
ulide-perf paintprof --scenario page --no-dup
ulide-perf paintprof --scenario tab
ulide-perf paintprof --scenario tab --warm sibling
ulide-perf paintprof --scenario tab --no-dup
```

見ること（research.md R-02 の「採る条件」）：

- `slow.calib ÷ fast.calib` と `calib_corr`、`--warm sibling` での `slow_frac` と `latency.p95` → H1（CPU のアイドル復帰）。
- `fast` の段階の割合（`ui`・`fill`・`draw`・`xlate`・`glyph`・`effects`・`layout`・`blit`・`flush` ÷ `total`）→ H2〜H6。
- `slow.run`（< 0.6 なら待ち）→ H3・H8。`gdi_objects` の前後、`brush_new`・`pen_new` → H7。
- `queued` と `p95_unqueued`、`--gap` の違い、`--no-dup` の違い → H9・H8。

結果は research.md R-20 に「採る／退ける／未確定」と数値で書く。

## 4. 人の手順（任意。PO が行う）

- **電源プラン**：`powercfg /getactivescheme` で今の GUID を控え、`powercfg /setactive SCHEME_MIN` の後に `ulide-perf paintprof --scenario find`・`page`・`tab` を測り、`powercfg /setactive <控えた GUID>` で戻す。
- **ETW**（任意）：`wpr -start CPU -start GeneralProfile` → `ulide-perf paintprof --scenario find` → `wpr -stop paint.etl` → WPA で UI スレッドの待ちと CPU の周波数を見る。

## 5. 対策ごと（research.md R-07 の 3）

対策を 1 つ入れるたびに、`ulide-perf paintprof --scenario find|page|tab`（`--warm none`）を測り、research.md R-21 に前後の `fast`・`slow` の `total` と段階、`latency.p95` を書く。効かなければ戻す。

## 6. 受入（最後。同じ日に交互に 3 回ずつ）

| SC | コマンド | 合格の条件 |
| -- | -- | -- |
| SC-001 | `ulide-perf findperf` | `sync_p95_ms` ≤ 16.7（3 回とも）。async p95 ≤ 100、hangs 0、settle ≤ 1,000、`undo_ok` true |
| SC-002 | `ulide-perf latency --page --samples 100` | `input_latency_ms.p95` ≤ 16.7（3 回とも） |
| SC-003 | `ulide-perf latency --tab-switch --samples 100` | `input_latency_ms.p95` ≤ 16.7（3 回とも。出力の `pass` ではなく値で判定：A-004） |
| SC-004 | `ulide-perf latency --samples 100` | p95 ≤ 16.7 かつ ≤ 基準値 + 1.0 ms |
| SC-005 | `ulide-perf idle`、`ulide-perf idle --tabs 10 --dirty 3`、`ulide-perf startup --runs 20` | CPU ≤ 0.1%（両方）、PWS ≤ 基準値 + 0.2 MB、起動の中央値 ≤ 100 ms |
| SC-006 | `ulide-perf idle` の `exe_bytes` | 基準値からの増加 ≤ 16,384 B |
| SC-007 | `ulide-perf e2e --only repaint` と既存の群（`shell`・`edit`・`file`・`tab`・`clip`・`ime`・`syntax`・`find`、#8 が接続済みなら `tree`） | すべて合格（E233〜E242 を含む） |
| SC-008 | research.md R-20・R-21、e2e-report.md §Phase 0 | 9 つの仮説の採否と数値がある |
| SC-009 | E240・E241 | 合格 |

すべての候補を入れても SC-001〜SC-003 に届かなければ、受入の条件を変えずに blocked.md に測定値と原因の証拠を書く（A-005）。
