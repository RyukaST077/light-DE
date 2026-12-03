# E2E・測定の記録：ターミナル（単位 #12）

## §1 開始時点（2026-12-03）

- HEAD：`287f53bfcae8aab6b2cd255b4538b2e545b4c28b`
- `cargo test --workspace`：16 バイナリ、2,183 件合格・失敗 0
- `cargo clippy --workspace --all-targets -- -D warnings`：合格
- 比較用のビルド：`target/unit12-baseline/ulide.exe`（2,057,216 バイト）
- 番号の確認（T004）：タイマー ID 1・2・3・4・5 は使用中で 6 は空き。ダイアログの tag は 8〜15 が使用中で 16・17 は空き。
  ボタンは 101〜107・121・122 が使用中で 131 は空き。`WM_APP + 0x50〜0x54` が使用中で 0x55 は空き。
  `layout_owner` は 0x01〜0x03 と予約域 0xFFFF_FF00〜で 0x04 は空き。E2E の最大は E242（E243〜E264 は空き）。

## §2 解釈の速さ（termbench、SC-005）

`ulide-perf termbench --runs 5`（Release、120 × 40 のモデルに 16 KiB ずつ）：

```json
{"kind":"termbench","bytes":9999926,"runs":5,"median_ms":90.09,"p95_ms":95.26,"max_ms":95.26,"pass":true}
```

中央値 90 ms ≤ 500 ms で合格。単体テストの測定（T009）：10 MB の流し込み 184 ms（release）、GR20 2.2 MB（≤ 3 MB）、GR21 5.1 MB（≤ 10 MB）、VT23 の増加 0 B（≤ 4 KiB）。
R-18 の確認（T013・T014）：`ClosePseudoConsole` は 13〜77 µs ですぐ戻る（Windows 11 26200）、シェルの終了 → `ended` は約 3〜5 ms。PW14 の全角・絵文字の格子のずれは 0.0 DIP。

## §3 E2E（`ulide-perf e2e --only terminal`、E243〜E264）

Release（`target\release\ulide.exe`）、Windows 11 26200、ライトのテーマ、表示倍率 100%（セル 8.59 × 17.00 DIP、本体 147 桁 × 11 行）。
**22/22 合格**（2026-12-03）。

| ID | 結果（detail の要約） |
| -- | -- |
| E243 | パネル非表示、子孫 0、ターミナルのスレッド（`ulide-pty-`）0 |
| E244 | 183 ms で running、プロンプトの位置 (3, 15)、cmd.exe 1、見出し chrome_bg 4/4、フォーカス枠 2,990 px |
| E245・E246 | `cd` の出力＝ホーム・ワークスペースのパス |
| E247 | `hello` の行と次のプロンプト |
| E248 | 見本 53 区間（16 色・256 色・RGB の前景・背景、太字・下線・反転）すべて期待の色。白に近い 2 区間（37・97 の前景）は判定の対象外 |
| E249 | DONE の上が `100%`、`0%`〜`90%` の行は残らない |
| E250 | コマンドの次の行が `OK`、クリップボード `keep` のまま、タイトル不変 |
| E251 | `aあb漢c` の c の左端が期待の x ＋1 px、桁 8 に文字の画素なし |
| E252 | スクロールバック 10,000、最古の行 4,992（＝15,000 − 10,000 − 表示内の位置 8）、Shift+PageUp・ホイールとも先頭が一致、新しい出力で表示位置が内容に付いて動く（offset 90 → 92） |
| E253・E254 | ドラッグのコピー `abc def`、ダブルクリック `abc`、貼り付けの `echo test` → `test` |
| E255 | 桁数 147 → 128、本体 1,116 DIP ÷ セル 8.594 = 128、`mode con` の表示も 128 |
| E256 | 隠す・表示で同じ PID、プロンプトのまま |
| E257 | 変換中にカーソルのセルへ描画（文字の画素 26）、確定後の出力に `あ` |
| E258 | `exit` から 124 ms で exited（コード 0）、［終了済み］、最終行が I-301、出力が残る、エディタの入力と Ctrl+S が成功 |
| E259 | `TerminateProcess` から 40 ms で exited（コード 1）、エディタの入力が反映 |
| E260 | 新しい PID、古い出力なし |
| E261 | (a) 確認なしで閉じ、4 秒後の残り 0。(b) C-009 → キャンセルで ping 継続 → 閉じる(C) で 4 秒後の残り 0、probe の応答 0.1 ms |
| E262 | E-301、パネル非表示、子孫 0、ターミナルのスレッド 0、OK の後エディタに入力、もう一度開くと正常に起動 |
| E263 | `ping` 中の Ctrl+C でプロンプトへ戻る、F6 でフォーカスが移りシェルへは何も送らない |
| E264 | `ignore-close` 中に Alt+F4：IDE は 122 ms で終了、4 秒後に conhost・cmd・termchild の残り 0 |

E2E で見つけて直したこと：

- **Ctrl+C が効かない**（E263）：IDE が「Ctrl+C を無視する」の印つきで起動されると（測定ツール・ランチャー）、その印がシェルと子に引き継がれる。
  シェルを作る前に `SetConsoleCtrlHandler(None, false)` で外すようにした（`crates/platform-win32/src/pty.rs`）。
- **`termchild unsupported` の `OK` が消える**（E250）：代替画面（`?1049`）は ConPTY 自身が扱い、戻すと元の画面を描き直すため、
  代替画面の中で出した `OK` は表示に残らない。`OK` を戻した後に出すよう `termchild` を直した（contracts/perf-cli.md §1 に注記）。
- 既存の E13（IDE の終了で子が残らない）は、E04 で開いて E05 で隠しただけのシェルが動いたままなので、「終了の前の子が終了の後に残らない」
  に直した。

## §4 測定（T043、2026-12-03、Release・Windows 11 26200・12 論理 CPU・表示倍率 100%）

最終のビルド（`target\release\ulide.exe` 2,260,480 バイト）で `ulide-perf termperf --warm other`（TM1〜TM8・TM10）：

```json
{"kind":"termperf","warm":"other","echo_p95_ms":9.08,"echo_ide_p95_ms":0.31,"echo_samples":100,"h2_input_p95_ms":0.61,"h2_samples":300,"h2_hangs":0,"flood_hangs":0,"flood_paints":37,"flood_paint_cap":41,"s4_delta_mb":0.23,"shell_mem_mb":3.68,"idle_cpu_pct":0.00,"idle_paints":0,"idle_timer_fires":0,"sb_color_mb":2.61,"sb_worst_mb":5.91,"after_close_delta_mb":0.30,"kill100_crashes":0,"kill100_missed":0,"kill100_pws_growth_mb":1.79,"kill100_editor_control_mb":0.87,"kill100_terminal_mb":0.91,"orphans":0,"input_p95_ms":2.68,"input_p95_term_ms":3.70,"input_p95_base_ms":3.60,"errors":0,"pass":true}
```

`--warm none --only tm1`（冷えた CPU、参考）：`echo_p95_cold_ms` 11.61、`echo_ide_p95_ms` 2.07。

| SC | 測定 | 結果 | 判定 |
| -- | -- | -- | -- |
| SC-002 | TM1 | エコー p95 9.08 ms（≤ 50）、IDE の中 0.31 ms（≤ 16.7）。冷えた CPU 11.61／2.07 ms | 合格 |
| SC-003 | TM2 | H2 の間のエディタの入力 p95 0.61 ms（≤ 100）、応答なし 0（100 回 × 3） | 合格 |
| SC-004 | TM3 | 10 MB の `type` 4.5 s・`dir /s` 0.6 s・flood 0.6 s、応答なし 0、最終行の一致、描き直し 37 回（上限 41） | 合格 |
| SC-005 | termbench | 中央値 92.48 ms（≤ 500。§2 は 90.09 ms） | 合格 |
| SC-006 | TM4 | S4 の PWS 2.35 → 2.57 MB（+0.23、目安 ≤ 2）、シェル＋conhost 3.68 MB | 合格 |
| SC-007 | TM6 | 色付き 10,000 行 +2.61 MB（≤ 3）、1 文字ごとの色 +5.91 MB（≤ 12）、閉じた後 +0.30 MB（≤ 0.5） | 合格 |
| SC-008 | TM5 | CPU 0.000%、描き直し・知らせ 0、タイマーの発火 0 | 合格 |
| SC-009 | `startup --runs 20`・`idle`（前のビルドと交互） | 起動（ウォーム）中央値 29.93 ms／前 30.20 ms。idle PWS 1.51・1.54 MB／前 1.52・1.49 MB、CPU 0.00%、子 0。コールドの起動は RAMMap（管理者）が要るので未測定（ウォームの A/B で差なし） | 合格（コールドは未測定） |
| SC-010 | TM7 | 強制終了 × 100：異常終了 0、入力の取りこぼし 0、増加 +1.79 MB のうちエディタの入力の対照 +0.87 MB、ターミナルの分 +0.91 MB（≤ 1） | 合格（対照を差し引く。contracts/perf-cli.md §5 の注記） |
| SC-011 | TM8・E261・E264 | 閉じる・IDE の終了・IDE の強制終了のそれぞれで 4 秒後の残り 0。閉じる操作の間の probe の応答 0.1 ms | 合格 |
| SC-012 | E258・E259 | exited まで 124 ms／40 ms、I-301、出力が残る、その後の入力・保存が成功 | 合格 |
| SC-013 | `idle` の `exe_bytes` | 2,260,480 − 2,057,216 = +203,264 バイト（≤ 204,800）。新しい crate は `ulide-term`・`vte`・`arrayvec`・`memchr`・`unicode-width` だけ（`cargo tree`）。ライセンスは docs/decisions/BP-102 | 合格 |
| SC-014 | TM10 | 文字入力 p95（2 回の平均）：ターミナル未起動 2.68 ms、プロンプトで待機中 3.70 ms、前のビルド 3.60 ms（差 −0.92／+0.10、≤ 1.0） | 合格 |

SC-014 は単位 #16 の判断（文字入力は `--warm` を付けず同じ時間帯の A/B で判定）に合わせて `--warm` なしで測った（contracts/perf-cli.md §5 の注記）。

測定で見つけて直したこと：

- **出力の洪水で描き直しが多すぎる**（TM3）：描き直しの合図を「待機／依頼済み／保留」の 3 状態にし、描き終わり（`paint_done`）から 16 ms の 1 回限りのタイマー（ID 6）で次の描き直しを許すようにした。描き残した行は次のフレームへ回す。
- **スクロールバックのメモリ**（TM6）：行ごとの `Vec` ではヒープに小さな確保が数万個残り、閉じた後も OS へ返らなかった。1 MiB の塊（最初だけ 64 KiB）にまとめて詰める `scrollback.rs` にし、閉じると塊ごと返すようにした。
  行のレイアウトのキャッシュのキーを「表示の行」にし（出力で番号がずれても同じ枠を使い回す）、色の範囲の数をキャッシュの費用に足し、色のオブジェクトを 256 個までにした。
- **実行ファイルの大きさ**（SC-013）：`ulide-term` と `vte` だけ `opt-level = "s"` にした（`Cargo.toml` の `[profile.release.package]`。termbench は 90〜93 ms のまま）。
- **ターミナルを表示したままのエディタの入力が遅い**（TM10。+1.9 ms）：無効領域が編集行とステータスバーの 2 か所のとき、帯ごとの描画範囲を無効領域の外接矩形で切っていたので、間にあるターミナルの行まで毎回描き直していた。
  帯ごとに「帯 ∩ 無効領域」の外接矩形だけを描き・転送するようにした（`crates/platform-win32/src/render.rs`、M-022 の注記）。直した後は 1 打鍵で描く行が未起動と同じ 4 行。
- **測定側**：TM10 で F6 がターミナルの次（ツリー）へフォーカスを移していて標本が測れていなかったので、Shift+F6 に直し、画面に出なかった標本があれば無効にした。TM6 は［ターミナル］メニューを先に温め、TM7 はエディタの入力だけの対照を差し引く（contracts/perf-cli.md §5）。

## §5 全体の E2E と最終確認（T031・T044、2026-12-03）

- `ulide-perf e2e`（全群、最終のビルド）：**253/253 合格**（既存の E01〜E242 の 231 件 ＋ E243〜E264 の 22 件）。E238（部分と全体の描き直しの画素の一致）を含め、帯の切り方の変更（§4）の後も合格。
- `cargo test --workspace --no-fail-fast`：2,410 件合格・失敗 0・無視 11（23 バイナリ）。
- `cargo clippy --workspace --all-targets -- -D warnings`・`cargo fmt --all --check`：合格。
