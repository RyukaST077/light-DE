# Data Model: 全画面の描き直しの高速化（単位 #16）

この単位はファイル・設定に書く永続のデータを持たない。対象は (1) 測定モードだけの記録、(2) 測定ツールの集計、(3) 描き直しの準備のための一時的なデータ（R-08 の対策を入れたときだけ）。

## 1. `PaintRecord`（測定モードだけ。`crates/platform-win32/src/perf.rs`）

1 回の `WM_PAINT` に 1 件。`ULIDE_PERF_READY` と `ULIDE_PERF_PAINT_LOG` の両方があるときだけ集め、終了時に JSON Lines で `ULIDE_PERF_PAINT_LOG` のパスへ書く（入力ログと同じ時点・同じ失敗の扱い：書けなくても IDE は普通に終わる）。

| 項目 | 型 | 意味 |
| -- | -- | -- |
| `t0` | i64 | `WM_PAINT` を受けた時の QPC |
| `t1` | i64 | `EndPaint` の後（測定時の `GdiFlush` の後）の QPC |
| `key` | i64 | この描き直しより前で、まだ描き直しと組になっていない最後の `WM_KEYDOWN` の受信の QPC（無ければ 0） |
| `key_us` | u32 | そのキーの処理（`WM_KEYDOWN`〜`WM_CHAR` のハンドラー）に使った時間（µs） |
| `bands` | u16 | 帯の数（1 枚目の転送なら 0） |
| `shaped` | u32 | `draw_shaped` の回数 |
| `fill_n`・`fill_us` | u32 | `FillRect` の回数・時間 |
| `layout_n`・`layout_us` | u32 | レイアウトの作成（`CreateTextLayout`＋`GetClusterMetrics`）の回数・時間 |
| `effects_n`・`effects_us` | u32 | `apply_runs` の回数・時間（中の `SetDrawingEffect` の回数は `effects_set`） |
| `effects_set` | u32 | `SetDrawingEffect` の回数 |
| `draw_n`・`draw_us` | u32 | `IDWriteTextLayout::Draw` の回数・時間（`xlate`・`glyph` を含む） |
| `xlate_n`・`xlate_us` | u32 | `TranslateColorGlyphRun` の回数・時間（F3 の後は省いた回数を `xlate_skip`） |
| `xlate_skip` | u32 | カラーでないフォントとして省いた回数 |
| `glyph_n`・`glyph_us` | u32 | `IDWriteBitmapRenderTarget::DrawGlyphRun` の回数・時間 |
| `blit_n`・`blit_us` | u32 | `BitBlt` の回数・時間 |
| `flush_us` | u32 | `EndPaint` の後の `GdiFlush` の時間 |
| `prep_us` | u32 | `prepare_paint` の時間（F1 の後。前は 0） |
| `brush_new`・`pen_new` | u16 | この描き直しで作ったブラシ・ペンの数 |
| `calib_us` | f32 | 較正のループの時間（µs、小数 2 桁） |
| `cyc` | u64 | `QueryThreadCycleTime` の差 |

- `ui_us`（ハンドラーの中で描画命令以外に使った時間）は書き出さず、集計の側で `(t1 − t0) − fill − layout − effects − draw − blit − flush − prep − calib` として求める。
- 上限 10,000 件。超えたら記録せず `dropped` を数え、最後の行に `{"dropped":n}` を書く。
- 文字列（本文・ファイル名・検索語）は持たない（原則 V、SC-009）。
- 状態：無効（環境変数なし：何も作らない）→ 有効（最初の `WM_PAINT` で `Vec::with_capacity(1024)`）→ 書き出し（終了時に 1 回）。

## 2. `PaintProfReport`（`ulide-perf paintprof` の出力）

1 回の実行（1 シナリオ × 1 条件）で 1 行の JSON。キーの順は contracts/perf-cli.md §2。

| 項目 | 意味 |
| -- | -- |
| `scenario` | `find`／`page`／`tab` |
| `warm` | `none`／`pin`／`sibling`／`other` |
| `gap_ms` | 入力の間隔（既定はシナリオの既定値） |
| `dup` | 画面の取り込みを使ったか |
| `samples` | 入力の標本数 |
| `latency` | 入力ログの遅延の `p50`・`p95`・`max`（ms） |
| `queued` | 前の描き直しを待った入力の数（R-05） |
| `p95_unqueued` | `queued` を除いた p95（参考。受入には使わない） |
| `slow_frac` | 遅い標本の割合（遅い＝描き直しの時間 > その実行の描き直しの中央値 × 2） |
| `fast`・`slow` | 段階ごとの中央値（µs）：`total`・`ui`・`fill`・`layout`・`effects`・`draw`・`xlate`・`glyph`・`blit`・`flush`・`prep`・`calib`、回数の中央値：`bands`・`shaped`・`glyph_n`・`effects_set`・`layout_n`、`run`（CPU で動いていた割合の中央値） |
| `ratio` | 段階ごとの `slow ÷ fast` |
| `calib_corr` | 標本ごとの `calib_us` と `total` の順位相関（H1 の判定に使う） |
| `gdi_objects` | 測定の前後の `GetGuiResources(GR_GDIOBJECTS)` |
| `pass` | 常に `null`（判定しない測定。受入は既存のコマンドで判定する） |

## 3. `FramePrep`（対策 F1 を入れたときだけ。`crates/ui/src/editor_view.rs`）

`prepare_paint` で 1 回の描き直しにつき 1 回作り、同じ描き直しの帯ごとの `paint` が読む。`EditorView` が持ち、配列は使い回す（容量を保つ。毎回の確保をしない）。

| 項目 | 意味 |
| -- | -- |
| `valid` | この描き直しの準備が済んでいるか（`paint` の最後の帯の後、または次の入力で false） |
| `top`・`rows` | 準備した先頭の行・行数 |
| `h_extent` | 表示行の最大幅（`update_h_extent` の結果） |
| `runs[row]` | 行ごとの構文の色の範囲（`ColorRun` の列の区間。1 本の `Vec<ColorRun>` を行ごとの区間で分ける） |
| `marks` | スクロールバーの目印の y（区間の番号の列） |
| `pending` | 構文の予算切れの行の範囲（`syntax_pending` と同じ意味） |

- 規則：`paint(dirty)` は `valid` なら準備した値を使い、`valid` でなければ（`prepare_paint` を呼ばない描画器・テストのフェイク・1 枚目の prerender）今と同じく自分で求める（後方互換）。
- 構文の予算（4 ms）は準備の中で 1 回だけ使う（今は帯ごとに作り直して実質 1 回分を超えて使える）。

## 4. `BandGrid`（対策 F2 を入れたときだけ。`crates/platform/src/ui.rs` の型、`render.rs` で使う）

| 項目 | 意味 |
| -- | -- |
| `origin_px` | 格子の原点の y（クライアント座標 px。エディタの本文の上端） |
| `step_px` | 格子の間隔（行の高さ px、整数。DPI で変わる） |
| `top_px`・`bottom_px` | 格子が有効な範囲（エディタの本文の範囲） |

- `WindowHandler::band_grid() -> Option<BandGrid>`（既定は `None`＝今と同じ 128 px ごと）。
- 規則：帯の高さは常に ≤ 128 px（メモリ DC の大きさは変えない）。格子の範囲の中では、帯の下端を「`origin_px + k × step_px` のうち帯の上端 + 128 以下で最大のもの」にする（`step_px > 128` なら 128 px ごと）。範囲の外は今と同じ。`step_px == 0` は格子なし。

## 5. 色のフォントの判定のキャッシュ（対策 F3 を入れたときだけ。`crates/platform-win32/src/text.rs`）

| 項目 | 意味 |
| -- | -- |
| `faces` | `(フォントフェースのポインタ, is_color: bool)` の小さな配列（上限 16、超えたら空にして作り直す） |

- 規則：ポインタは `GdiTextRenderer` が生きている間だけ有効とみなし、DPI の変更・レンダラーの作り直しで空にする。ポインタの再利用で別のフェースが同じ値になる危険を避けるため、配列の項目は `IDWriteFontFace` の参照（AddRef）を持つ。カラーのフォントなら今と同じく `TranslateColorGlyphRun` で分解する。

## 6. 基準値の記録（Phase 0、`e2e-report.md` に書く）

| 項目 | 取り方 |
| -- | -- |
| `latency` p95 | `ulide-perf latency --samples 100`（3 回） |
| `page` p95 | `ulide-perf latency --page --samples 100`（3 回） |
| `tab` p95 | `ulide-perf latency --tab-switch --samples 100`（3 回） |
| `find` sync p95 | `ulide-perf findperf`（3 回） |
| `idle` | `ulide-perf idle`（PWS・CPU・`exe_bytes`）、`ulide-perf idle --tabs 10 --dirty 3` |
| `startup` | `ulide-perf startup --runs 20` |
| ビルドの印 | 測ったコミット（`git rev-parse HEAD`）と作業ツリーの状態（単位 #8 の途中のコードの有無） |
