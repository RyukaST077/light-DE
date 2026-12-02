# E2E・測定の記録：ファイル内検索・置換（単位 #7）

**日付**：2026-11-30 ／ **状態**：実アプリの E2E は全合格（find 19/19、E01〜E133 の全体 122/122）。測定は SC-005（`findperf` の sync p95）だけ未達で **PO 判断待ち**（§4.3）。ほかの測定はすべて合格。

## 1. 自動テスト・静的検査（実施済み）

| 検査 | 結果 |
| -- | -- |
| `cargo fmt --check` | 差分なし |
| `cargo clippy --workspace --all-targets -- -D warnings` | 警告なし |
| `cargo test --workspace` | 1,238 件合格、0 件失敗、4 件無視（測定用の `#[ignore]`）。単位 #6 の後は 1,041 件 |
| `cargo build --workspace --release` | 成功 |
| 実アプリの修正の後（2026-11-30） | `cargo fmt --check` 差分なし、`cargo clippy --workspace --all-targets -- -D warnings` 警告なし、`cargo test --workspace` 1,380 件合格・0 件失敗・4 件無視（単位 #8 の途中のコードを含む） |
| 契約の表 | core：S01〜S30・N01〜N16・B01〜B17（＋密な置換の同値テスト）／ui：T01〜T16・V01〜V12・M01〜M06・K05〜K23 のバーの部分／app：K01〜K24・F01〜F22・IME の振り分け・T031（2 MB の 1 件置換）／perf：E115〜E133 の表・`--only find`・`findperf` の引数・JSON |

## 2. 画面を使わない測定（実施済み）

`cargo test --release -p ulide-core editor::tests::bench_find_replace_10mb -- --ignored --nocapture`（5 回の最良値）。

| 項目 | 予算・見積もり | 実測 |
| -- | -- | -- |
| 1 MB の検索（区別あり／区別なし） | 入力の p95 ≤ 16.7 ms の内訳（R-01：1〜7 ms） | 0.46 ms／2.05 ms |
| 10 MB の検索（ワーカー、100,000 件で打ち切り） | 結果まで ≤ 1,000 ms（デバウンス 150 ms を含む） | 3.72 ms（区別あり）／7.69 ms（区別なし） |
| 10 MB・1,351,350 件のすべて置換（UI スレッド） | 応答なし 0 回（SC-007） | 39.6 ms、Undo 17.6 ms（密な区間の置き換え：A-030。以前の 1 件ずつでは 2,064 ms／1,688 ms） |
| exe の増分 | +40〜80 KB（R-14）、100 KB 未満 | +62,976 B（1,124,352 → 1,187,328 B） |

exe の大きさは、`target/release` を読まない取り決めのため、同じ設定で別の target ディレクトリへ Release ビルドして測った。単位 #6 の後の基準は harness の `exe_bytes`（1,124,352 B）。

## 3. PC が空いているときの手順（2026-11-30 に実行済み：結果は §4）

入力を送り最前面を取るため、この実行では行っていない。Release ビルドの後、測定中は PC に触らずに次を実行する。

| タスク | コマンド | 確かめること |
| -- | -- | -- |
| T043〜T048 | `target\release\ulide-perf.exe e2e --only find --shots target\ulide-perf\shots` | E115〜E133 の全合格（AC-036・AC-037、読み取り専用、10 MB、追従、入力欄、IME、放置） |
| T046 | `target\release\ulide-perf.exe findperf` | sync_p95 ≤ 16.7 ms、async_p95 ≤ 100 ms、hangs 0、settle ≤ 1,000 ms、replace_all_ms と replaced、undo_ok（SC-005〜SC-007） |
| T049 | `target\release\ulide-perf.exe startup --runs 20` と `target\release\ulide-perf.exe idle` | 起動の中央値 ≤ 100 ms、PWS ≤ 30 MB、CPU ≤ 0.1 %（SC-008）。exe の大きさは `startup` の `exe_bytes` で上の値を確かめる |
| T050 | `target\release\ulide-perf.exe e2e` | E01〜E133 の全合格（後退なし）。結果をこのファイルの §4 に書く |

注意：

- 日本語 IME（0x0411）が無いと E131 は測定失敗（2）になる（単位 #5 と同じ扱い）。
- E2E の IME の開始・終了は `WM_APP + 0x52`（A-027）。
- `findperf` のすべて置換は、区別ありの `e` で行う（A-029）。
- E115〜E133 と `findperf` のコードは単体テストでだけ確かめた。実アプリで初めて動かすので、harness 側の待ち時間・座標の調整が要るかもしれない。

## 4. 実アプリの結果（2026-11-30、Release、144 Hz・96 DPI の開発機、日本語 IME あり）

§3 の保留はこの実行で済ませた。単位 #8 は UI 未接続の途中の状態（probe は `"tree":null,"quick_open":null,"marks":{...}`）なので、tree の群・`treeperf`・`idle --s2`・`latency --s2` は実行していない。

### 4.1 E2E

| 群 | 結果 |
| -- | -- |
| `--only find`（E115〜E133） | **19/19 合格**（初回 14/19 → 下の 2 件の修正の後） |
| shell | 13/13 |
| edit | 15/15 |
| file | 20/20 |
| tab | 20/20 |
| clip | 11/11 |
| ime | 9/9 |
| syntax | 15/15 |
| 合計（E01〜E133、tree を除く） | **122/122**（単位 #6 の後の 103 ＋ 19。後退なし） |

`e2e` の全範囲は tree の群を含み、単位 #8 の UI が未接続のため失敗するので、群ごとに `--only` で実行した。

主な値：E125 入力が止まってから件数まで 96〜157 ms（≤ 1,000）、応答なし 0／E126 10 MB の `e` で 100,000 件の打ち切りまで 175〜196 ms／E129 目印の帯 3・173・343（347 帯）／E131 IME「にほん」で 2 件／E133 バーを開いたまま 5 秒で CPU +0.00 ms。

#### 見つかった不具合と修正

1. **IDE の不具合：バーで Alt+C を押すと、Alt の離しでメニューバーへフォーカスが移る**（E117 の 2 回目の Alt+C が効かず、続く Ctrl+A・`bar` がエディタに入って本文が置き換わった）。controller の `key_down` は Shell より先にバーへキーを渡すため、Alt の押下で立った Shell の「Alt 単独」の待機が、バーが処理した C で取り消されず、Alt の離しで `enter_bar` していた。修正：`Shell::key_taken(vk)`（`menubar.disarm`）を足し、バーがキーを処理したら呼ぶ（`crates/ui/src/shell.rs`、`crates/app/src/controller.rs`）。単体テスト `f02_alt_c_with_a_real_alt_press_keeps_the_bar_focused`（Alt の押下 → C → C の離し → Alt の離しを 2 回。修正の前は失敗することを確かめた）。
2. **harness：E115 の「現在でない一致に枠がある」の誤検出**。1 行目の上辺にエディタのペインのフォーカス枠（1 px の横線、`focus_border`）が重なり、`4..7` の矩形を ±2 px 広げた範囲に 30 px 入っていた。現在でない一致の枠は、矩形の左右の縦辺（上下は内側 2 px）だけで数えるようにした（`side_frame_px`）。単体テストに「上辺の横線は数えない／2 件目の縦辺の枠は検出する」を追加。
3. **harness：大文字小文字の区別の持ち越し**。区別はセッション中保持される（spec「検索条件」）ので、E116 で入れた区別が E117〜E120 に残り、期待の 3 件にならなかった。`open_search`・`select_then_find` でバーを開いた後に区別を切る `case_off` を足した。

### 4.2 測定

| 測定 | 予算 | 実測 | 判定 |
| -- | -- | -- | -- |
| `findperf` sync p95（1 MB、検索語の入力：SC-005） | ≤ 16.7 ms | 44.84／53.41／47.58／46.22／46.44／51.47 ms（6 回。p50 9.0〜14.3 ms） | **FAIL（PO 判断：§4.3）** |
| `findperf` async p95（10 MB：SC-006） | ≤ 100 ms | 14.97〜30.13 ms | PASS |
| `findperf` hangs（SC-006） | 0 | 0 | PASS |
| `findperf` settle（SC-006） | ≤ 1,000 ms | 176〜196 ms | PASS |
| `findperf` すべて置換（10 MB、`e` 区別あり：SC-007） | 応答なし 0・置換・Undo | 194〜218 ms、211,245 件、`undo_ok` true | PASS |
| `startup --runs 20`（SC-008） | 中央値 ≤ 100 ms | 中央値 30.81 ms（warm、p95 101.29、max 127.93） | PASS |
| `idle`（SC-008） | PWS ≤ 30 MB、CPU ≤ 0.1 % | PWS 1.50 MB、CPU 0.00 % | PASS |
| exe（`idle` の `exe_bytes`） | 増分 < 100 KB（R-14） | 1,203,200 B（単位 #6 の後 1,124,352 B から +78,848 B。単位 #7 の +62,976 B と単位 #8 の途中のコード ≈ +15,872 B） | PASS |
| `latency --samples 100`（NFR-005） | p95 ≤ 16.7 ms | p95 4.14 ms（p50 1.39） | PASS |
| `latency --tab-switch`（PO 基準） | ≤ 33.3 ms | p95 21.77／24.75 ms | PASS |
| `latency --page`（対照：1 画面の描き直し） | （比較用 16.7） | p95 23.00 ms（p50 8.58） | 参考 |
| `ime --cycles 30` | PWS の増加 ≤ 1.0 MB | +0.38 MB（2.30 → 2.68）、p95 7.67 ms、二重挿入 0 | PASS |
| `idle --tabs 10 --dirty 3` | CPU ≤ 0.1 % | CPU 0.0022 %、PWS 2.53 MB（記録のみ） | PASS |
| `tabmem` | Ctrl+N × 100 ≤ +2 MB、10 MB の開閉 × 10 < +5 MB | +1.80 MB／+3.29 MB（m0 1.6・m1 3.4・m2 11.3・m3 14.6 MB） | PASS |
| `synmem` | ≤ 1 MB | 構文 0.97 MB（.rs +1.17、.txt +0.20） | PASS |

### 4.3 SC-005（sync p95）の未達：PO 判断が必要

- 1 MB の `find_1mb.txt` では `n` が全行（12,500 行）の `line` に一致するので、検索語の 1 文字ごとに **エディタ全体の描き直し**（強調がすべての表示行で変わる）になる。入力ログの区間は `WM_KEYDOWN` の受信 → 次の `WM_PAINT` の完了（ASM-082）。
- 内訳（一時的な計測コードで確認し、削除済み）：キー処理（同期の検索 1 MB・12,500 件）は約 2 ms。描画は 6 帯で、速い標本 4〜6 ms／遅い標本 20〜45 ms。遅い標本では本文・バー・周りの領域（検索と無関係の `paint_chrome` も）が一様に 3〜7 倍遅く、単位 #4（e2e-report §タブの切り替え）で見た「CPU がアイドルから戻る間の遅さ」と同じ形。測定中の PC の負荷は 5 % 程度。
- 対照：同じ日の PageDown（1 画面の描き直しだけ）は p95 23.00 ms で、16.7 ms を満たしていない（単位 #4 の PO 判断 2026-11-29・DEP-001 と同じ状況）。検索語の入力はこれに同期の検索（約 2 ms）と強調の描画（帯ごとに +0.2〜0.4 ms）が加わる。
- 試したこと：スクロールバーの目印を描画の帯に重なる分だけにする（GDI の呼び出しを約 1/6 に）→ p95 46.44／51.47 ms で変わらず、元に戻した。
- 予算は変えていない。選択肢の例：(a) タブの切り替えと同じく「1 画面の描き直し（PageDown）の p95 以下」を基準にする（現状は約 2 倍で、これも未達）、(b) 描き直しの費用そのものを下げる（帯の描画・GDI の経路の見直し。単位 #4 の 768 px の 1 帯の試験では −25 % で分布の幅は不変）、(c) DEP-001 の基準機で再測定する。
