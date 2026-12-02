# Contract: 描き直しの経路の変更（platform・platform-win32・ui・app、単位 #16）

この文書は R-08 の対策の**入れる形**を決める。どの対策を入れるかは Phase 0 の結果で決まる（R-07）。入れない対策の節は実装しない。表の DP 番号は単体テスト（表駆動）の正。

## 1. 測定の計測点（必ず入れる：FR-001〜FR-003）

| 場所 | 計測点 |
| -- | -- |
| `window.rs` `WM_PAINT` | 入口で `t0`・較正（測定時だけ）・`QueryThreadCycleTime`、`EndPaint` と `GdiFlush` の後で `t1`・`flush_us`・`cyc`、記録の確定 |
| `window.rs` `WM_KEYDOWN`／`WM_CHAR` | ハンドラーの前後でキー処理の時間を足す（既存の `InputLog::on_key` の隣） |
| `render.rs` | `fill_px`（`FillRect`）、`BitBlt`、`draw_layout`（`Draw`）、`apply_runs` の呼び出し、`brush`・`pen` の作成、帯の数、`draw_shaped` の回数 |
| `text.rs` | `build_line`・`layout` の `CreateTextLayout`（＋`GetClusterMetrics`）、`apply_runs` の中の `SetDrawingEffect` の回数、`DrawGlyphRun` の中の `TranslateColorGlyphRun` と `DrawGlyphRun` |

- 計測点は `perf::prof_enabled()`（`thread_local` の `Cell<bool>` を読むだけ）が false なら何もしない。
- ui・app・core には計測点を入れない（原則 IV）。

| ID | 対象 | 条件 | 期待 |
| -- | -- | -- | -- |
| DP01 | `PaintProf::from_env` | `ULIDE_PERF_READY` なし／`ULIDE_PERF_PAINT_LOG` なし／両方あり | None／None／Some |
| DP02 | `PaintProf::record` | 10,000 件を超えて記録 | 件数は 10,000、`dropped` が超えた数 |
| DP03 | `PaintRecord::to_json` | 既定値・各項目に値 | §1 のキーの順、改行なし、文字列の値を含まない |
| DP04 | 書き出し | 書き出し先のフォルダが無い | エラーを返さず（`debug_out` に 1 行）何も作らない |
| DP05 | 段階の時間の足し込み | 同じ描き直しで `fill` を 3 回 | `fill_n` 3、`fill_us` は 3 回の和 |
| DP06 | 較正のループ | 同じ入力で 2 回 | 演算の結果（最適化で消えないよう `black_box`）が同じ |

## 2. 測定ツールの集計（必ず入れる：FR-003〜FR-005）

| ID | 対象 | 条件 | 期待 |
| -- | -- | -- | -- |
| DP15 | 入力と記録の組 | 入力 3、記録 2（2 つの入力が同じ記録） | 組が 3 つ、2 つが同じ記録 |
| DP16 | `queued` | 前の記録の `t0`〜`t1` の間に届いた入力 | queued |
| DP17 | `queued` | 前の描き直しが終わった後で、次の描き直しの前に 2 つ目の入力 | 1 つ目が queued |
| DP18 | 遅い標本 | 中央値 5 ms、10.1 ms と 9.9 ms の記録 | 10.1 は遅い、9.9 は速い |
| DP19 | `run` | `cyc／(t1−t0)` の最大が 2.5e3／µs、ある記録で 1.25e3 | 0.5 |
| DP20 | `calib_corr` | 完全に同じ順位／逆順 | 1.0／−1.0 |
| DP21 | `paintprof` の引数 | `--scenario` なし、`--warm foo`、`--gap 0`、`--no-dup` と `find` | エラー／エラー／エラー／受け付ける（find は無視） |
| DP22 | `PaintProfReport::json` | 固定の値 | contracts/perf-cli.md §2 のキーの順、`pass:null` |
| DP23 | 論理 CPU の組の選び方 | `GetLogicalProcessorInformationEx` の結果の例（6 コア × 2） | `sibling` は同じコアの 2 つ、`other` は別のコア |

## 3. F1：1 回の描き直しにつき 1 回の準備（入れる条件：R-08）

```rust
// crates/platform/src/ui.rs
pub trait WindowHandler {
    /// 帯に分けて `paint` を呼ぶ前に、1 回の WM_PAINT につき 1 回だけ呼ばれる。`dirty` は無効領域の全体。
    /// 既定は何もしない（今と同じ）。
    fn prepare_paint(&mut self, _win: &dyn Window, _dirty: RectDip) {}
    fn paint(&mut self, win: &dyn Window, r: &mut dyn Renderer, dirty: RectDip);
    // …既存
}
```

- `GdiRenderer::paint_frame` は帯のループの前に 1 回 `prepare_paint` を呼ぶ（呼ぶのは `window.rs` の `on_paint` から渡す閉包。1 枚目の転送・prerender でも呼んでよい）。
- `AppHandler::prepare_paint` は `sync_view_rect`・`Shell::prepare_chrome`（`measure_menu`・`ensure_measured`）・`EditorView::prepare(…)` を呼ぶ。
- `EditorView::prepare` は data-model §3 の `FramePrep` を作る。`paint` は `FramePrep.valid` なら使い、そうでなければ今の計算（テストのフェイク・`prepare_paint` を呼ばない経路のため）。
- 準備の中で整形・構文の予算・目印の計算を行い、`paint` では行わない。

| ID | 対象 | 条件 | 期待 |
| -- | -- | -- | -- |
| DP07 | `EditorView` | 同じ状態で「`prepare` → 6 つの帯で `paint`」と「`prepare` なしで 1 つの帯（全体）で `paint`」 | フェイクの描画器の命令の列を帯の範囲で切り出して合わせたものが同じ（帯の境目の行は両方の帯に出るのを許す。F2 の後は出ない） |
| DP08 | `EditorView` | `prepare` → `paint` × 6 | `shaper.shape_line` の呼び出しは表示行の数以下（帯の数に比例しない） |
| DP09 | `EditorView` | 検索の一致あり、`prepare` → `paint` × 6 | 目印の計算（`line_start` の呼び出し）は 1 回分 |
| DP10 | `EditorView` | `prepare` の後に編集・スクロールしてから `paint` | 準備は無効になり、`paint` は今の計算で正しく描く（古い準備を使わない） |
| DP11 | 構文の予算 | `prepare` → `paint` × 6、予算切れが起きる長さ | 予算の消費は 1 回分、`syntax_pending` は今と同じ範囲 |
| DP12 | `AppHandler` | `prepare_paint` → `paint` × N | `Shell` の測り直し（`measure_text`）が 1 回分 |

## 4. F2：帯の境目を行の境目に合わせる（入れる条件：R-08）

```rust
// crates/platform/src/ui.rs
pub struct BandGrid { pub origin_px: i32, pub step_px: i32, pub top_px: i32, pub bottom_px: i32 }
pub trait WindowHandler {
    /// 帯の分け方の格子（エディタの本文の行）。既定は None（128 px ごと）。
    fn band_grid(&self, _dpi: u32) -> Option<BandGrid> { None }
}
// crates/platform-win32/src/render.rs
pub(crate) fn bands_on_grid(top: i32, bottom: i32, band: i32, grid: Option<BandGrid>) -> impl Iterator<Item = (i32, i32)>;
```

| ID | 条件 | 期待 |
| -- | -- | -- |
| DP24 | 格子なし | `bands` と同じ（既存の `band_iteration` の値） |
| DP25 | 格子 origin 30・step 19、範囲 30..778、dirty 0..800 | すべての帯の高さ ≤ 128、範囲の中の境目はすべて `30 + 19k`、帯の和集合が 0..800 で重なりなし |
| DP26 | step 200（> 128） | 128 px ごと |
| DP27 | step 0／範囲が空 | 格子なしと同じ |
| DP28 | dirty が格子の範囲の一部だけ（1 行の描き直し） | 帯は 1 つ（今と同じ回数） |

- `EditorView` は `band_grid` に本文の上端（px に丸めた値）と行の高さ（px、`snap_dip` 済みで整数）を返す。行の高さが整数 px でない DPI では `None`（今と同じ）。

## 5. F3：カラーでないフォントで色の層の分解を省く（入れる条件：R-08）

- `GdiTextRenderer::DrawGlyphRun`：`run.fontFace` を `IDWriteFontFace2` に変換できて `IsColorFont() == FALSE` なら `TranslateColorGlyphRun` を呼ばずに `self.target.DrawGlyphRun(...)`。変換できない・カラーなら今と同じ。結果はフェースの参照ごとに data-model §5 の配列に覚える。

| ID | 条件 | 期待 |
| -- | -- | -- |
| DP13 | Cascadia Mono（または既定の等幅）の ASCII の行を描く | `xlate_skip` > 0、`xlate_n` 0 |
| DP14 | Segoe UI Emoji の絵文字の行を描く | `xlate_n` > 0、メモリ DC の絵文字の矩形に灰色でない画素がある |

（DP13・DP14 は `platform-win32` の既存の DirectWrite を使うテストと同じく、実際の DirectWrite で行う。）

## 6. F4・F5・F6・F8（入れる条件：R-08）

| 対策 | 形 | 確認 |
| -- | -- | -- |
| F4 背景の二重塗り | `AppHandler::paint` が帯の背景の色（`GdiRenderer` の `bg`）と `theme.bg` が同じなら `paint_editor_base` の塗りを省く。色はテーマから `Window` 経由で渡す（新しい公開の型は作らない） | DP29：同じ色なら `fill_rect(editor)` の命令が出ない、違う色なら出る。E233〜E242 の一致 |
| F5 色の範囲の設定 | `color_runs` の出力で、既定の文字色の範囲を出さず、隣り合う同じ色をまとめる | DP30：既定色だけの行は空の列、`[赤 0..3, 赤 3..5]` は `[赤 0..5]`。単位 #6 の既存の表の色の結果が同じ。E234 |
| F6 レイアウトの作り直し | Phase 0 で `layout_n` の内訳を見てから形を決め、この文書に追記する | — |
| F8 ブラシ・ペン | Phase 0 で作り直しが見えたら、上限を超えたときに全部ではなく古いものから 1 つ捨てる | — |

## 7. F7：帯の大きさの変更（PO の判断が要る）

実装しない。必要と分かったら blocked.md に、測定値（帯の数に比例する固定費、768 px の 1 帯の試験の値）、メモリの見積もり（4K・1080p）、ADR-019・M-022 の変更の文案を書いて PO に渡す。
