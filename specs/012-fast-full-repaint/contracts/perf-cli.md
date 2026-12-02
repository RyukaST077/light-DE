# Contract: 測定ツールへの追加（`ulide-perf`、単位 #16）

M-037 の測定ツールに足すもの。**既存のコマンド（`latency`・`latency --page`・`latency --tab-switch`・`findperf`・`idle`・`startup`・`e2e`）の引数・既定値・判定は変えない**（FR-013）。

## 1. IDE 側の測定モード

| 環境変数 | 意味 |
| -- | -- |
| `ULIDE_PERF_READY` | 既存。これが無ければ測定の機能は何も動かない |
| `ULIDE_PERF_PAINT_LOG=<path>` | 新規。`WM_PAINT` ごとの `PaintRecord`（data-model §1）を集め、終了時に `<path>` へ JSON Lines で書く |

- 環境変数が無いとき：記録の構造を作らず、計測点は 1 回の分岐だけ。ファイルを作らない（SC-009、E240）。
- 1 行の例（キーの順はこのとおり）：
  `{"t0":123,"t1":456,"key":100,"key_us":210,"bands":6,"shaped":88,"fill_n":120,"fill_us":410,"layout_n":0,"layout_us":0,"effects_n":0,"effects_us":0,"effects_set":0,"draw_n":88,"draw_us":2100,"xlate_n":88,"xlate_us":380,"xlate_skip":0,"glyph_n":88,"glyph_us":1500,"blit_n":6,"blit_us":350,"flush_us":40,"prep_us":0,"brush_new":0,"pen_new":0,"calib_us":21.40,"cyc":12345678}`
- 最後の行は `{"dropped":n}`（上限 10,000 件を超えて捨てた数。0 でも書く）。

## 2. `ulide-perf paintprof`

```
ulide-perf paintprof --scenario find|page|tab [--samples 100] [--gap <ms>] [--warm none|pin|sibling|other] [--no-dup] [--exe <path>]
```

| 引数 | 既定 | 意味 |
| -- | -- | -- |
| `--scenario` | （必須） | `find`＝`findperf` の sync と同じ準備・入力（`find_1mb.txt`、検索語の欄に `n`／BackSpace）、`page`＝`latency --page` と同じ、`tab`＝`latency --tab-switch` と同じ |
| `--samples` | 100 | 標本数 |
| `--gap` | find 30、page・tab 200（＋0〜16 の揺らぎ） | 入力の間隔（ms） |
| `--warm` | `none` | R-04：`pin`＝IDE を論理 CPU を 1 つに固定、`sibling`＝固定＋同じ物理コアのもう 1 つの論理 CPU で測定ツールが空回し、`other`＝固定＋別の物理コアで空回し。同じコアの組が無い機器では `sibling` はエラー終了（終了コード 2） |
| `--no-dup` | なし | page・tab で Desktop Duplication を使わず、入力ごとに 120 ms 待つ（find はもともと使わない） |

- 出力（標準出力に 1 行、キーの順）：
  `{"kind":"paintprof","scenario":"find","warm":"none","gap_ms":30,"dup":false,"samples":100,"latency":{"p50":..,"p95":..,"max":..},"queued":n,"p95_unqueued":..,"slow_frac":..,"fast":{..},"slow":{..},"ratio":{..},"calib_corr":..,"gdi_objects":[before,after],"pass":null}`
  `fast`・`slow` の中のキーの順：`total`・`ui`・`fill`・`layout`・`effects`・`draw`・`xlate`・`glyph`・`blit`・`flush`・`prep`・`calib`・`run`・`bands`・`shaped`・`glyph_n`・`effects_set`・`layout_n`。`ratio` は `total` から `calib` まで。
- 終了コード：0（測定できた）、2（測定の失敗：前面が変わった、IDE が起動しない、記録が空）。合否の判定はしない（`pass` は常に `null`）。
- 測定の後、IDE のプロセスの固定（affinity）は IDE の終了で消える。空回しのスレッドは測定の終わりで必ず止める（`Drop` で止める）。
- 記録のファイルは測定ツールの作業フォルダ（既存の入力ログと同じ一時フォルダ）に作り、読み終えたら消す。

### 集計の規則（単体テスト DP15〜DP22）

1. 入力ログの標本 `(recv, done)` と記録の `t1` を `done == t1` で組にする（同じ描き直しに組になった入力が複数あれば、それぞれ同じ記録を使う）。
2. `queued`：`recv` が、ひとつ前の記録の `t0`〜`t1` の間にある、または `recv` より後で最初の記録の `t0` より前に別の入力の `recv` がある標本。
3. 遅い標本：`t1 − t0` が、その実行のすべての記録（入力と組になったもの）の中央値の 2 倍を超えるもの。
4. `run`：`cyc ÷ ((t1 − t0) × f)`。`f` はその実行の記録の `cyc ÷ (t1 − t0)` の最大値（不変 TSC の周波数の推定）。
5. `calib_corr`：記録の `calib_us` と `t1 − t0` のスピアマンの順位相関。
6. 中央値・p95 は既存の `report::percentile`。

## 3. 人の手順として記録する測定（quickstart §4）

| 手順 | 内容 |
| -- | -- |
| 電源プラン | 管理者でない PowerShell で `powercfg /getactivescheme` を控え、`powercfg /setactive SCHEME_MIN`（高パフォーマンス）にして `paintprof` の 3 シナリオを測り、控えた GUID で `powercfg /setactive <GUID>` に戻す。**エージェントは実行しない**（システムの設定の変更） |
| ETW の記録（任意） | `wpr -start CPU -start GeneralProfile` → `paintprof --scenario find` → `wpr -stop paint.etl`。WPA で UI スレッドの待ち・CPU の周波数を見る（管理者権限が要る場合は PO が行う） |

## 4. E2E（`ulide-perf e2e --only repaint`、E233〜E242）

新しい群 `repaint`（`--only repaint`）。各ステップの「一致」は、操作の直後の取り込みと、`RedrawWindow(hwnd, NULL, NULL, RDW_INVALIDATE | RDW_UPDATENOW)` の後の取り込みが、クライアント領域で画素単位に同じであること（A-008）。取り込みは画面の更新が止まってから（Desktop Duplication で 200 ms 更新が無いことを確かめて）行う。

| ID | 準備 | 操作 | 判定 |
| -- | -- | -- | -- |
| E233 | `find_1mb.txt`、検索バー | 検索語 `n` → BackSpace → `n` | 一致。表示行すべてに一致の背景があり（`find_match_bg`）、スクロールバーの溝に目印がある |
| E234 | 構文の色のある 1,000 行の .rs、500 行目 | PageDown × 3 → PageUp × 1 | 一致。キーワードの色の画素がある（`syntax` の色） |
| E235 | `lines1000_a.rs`・`lines1000_b.rs` | Ctrl+Tab × 3 | 一致（タブバーを含む） |
| E236 | 長い行のある .rs、横スクロール 200 DIP、複数行の選択が帯の境目（クライアントの y が 128 の倍数の付近）をまたぐ、現在行が境目にかかる | PageDown → PageUp | 一致 |
| E237 | 日本語・カラー絵文字・制御文字の記号を含む .txt | PageDown → PageUp | 一致。絵文字の矩形に灰色でない画素がある（色の層の分解が残っている：F3 の確認） |
| E238 | `WM_APP + 0x51`（既存の DPI の模擬）で 144 DPI | PageDown → 検索語 `fn` | 一致 |
| E239 | ウィンドウの大きさを 2 回変える（幅 −200 px、元に戻す） | PageDown → Ctrl+Tab | 一致 |
| E240 | 測定用の `ULIDE_PERF_PAINT_LOG` を**付けずに**起動、E233〜E235 の操作 | 終了の後 | 記録のファイルが無い。続けて 5 秒の放置で CPU 時間 +0、クライアント領域の画面更新 0（新しいタイマー・定期の描画が無い） |
| E241 | `ULIDE_PERF_PAINT_LOG` を付けて起動、E233 の操作 | 終了の後 | 記録が 1 件以上・10,000 件以下、すべての行が JSON として読め、ファイルの中に検索語・ファイル名・本文の文字列（`find_1mb`・`line`・`n` の検索語の行）が無い。最後の行が `{"dropped":0}` |
| E242 | ツリーの領域とターミナルの領域を表示（Ctrl+B・Ctrl+Shift+T（Ctrl+@ の代替）。単位 #8 の UI が未接続なら既存の仮の表示）、検索バーを表示 | 検索語 `n` → Ctrl+Tab | 一致（周りの領域・バー・フォーカス枠の重なりの順が同じ） |

- 単位 #8 の UI が未接続のときも E242 は既存の仮の表示（`TREE_HINT`）で判定できる。
- 次の単位の E2E は E243 から。
