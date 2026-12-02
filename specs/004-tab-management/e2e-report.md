# E2E・性能の記録：004-tab-management

## 開始時点（T001、2026-11-29）

- `cargo test --workspace`：646 件合格・0 件失敗・1 件無視（単位 #3 の終了時と同じ）。
- `ulide-perf e2e`（Release、単位 #3 の終了時点のコード）：**48/48 合格、終了コード 0**。
  出力 `{"kind":"e2e","steps":[E01…E59],"pass":true}`（E01〜E13・E20〜E34・E40〜E59 がすべて `pass:true`）。
- T002：`Win32_UI_Input_KeyboardAndMouse` は単位 #1 から有効（追加なし）。`WM_MOUSEHOVER`・`WM_MOUSELEAVE`・`HOVER_DEFAULT` は windows 0.61 では `Win32_UI_Controls`（既に有効）。
- T003：`BINDINGS` の Ctrl+W／Ctrl+Tab／Ctrl+Shift+Tab は `Scope::Global`、ターミナルの IDE 処理キーは Tab の次・前を含み Ctrl+W を含まない（表の修正なし）。既存の表で K48〜K52 が Ctrl+Shift+T の行に使われていたため、contracts の K48〜K51 は `k53`〜`k56` として追加した。

## 条件

| 項目 | 内容 |
| -- | -- |
| 日時 | 2026-11-29（JST） |
| 機器 | 単位 #1〜#3 と同じ開発機（Intel Core i5-12400、12 論理 CPU、RAM 32 GB）、Windows 11 Home 10.0.26200、144 Hz、96 DPI。**基準機 DEP-001 ではない** |
| ビルド | `cargo build --release --workspace`（Rust 1.100.0、fat LTO、codegen-units 1、strip、CRT 静的リンク） |
| 道具 | `ulide-perf`（SendInput ＋ 画面取り込み ＋ EditorProbe ＋ ファイルのハッシュ） |
| 注意 | 利用者が同じ PC を使用中の可能性がある状態で測定した |

## 静的検査・単体テスト（T049）

| 項目 | 結果 |
| -- | -- |
| `cargo test --workspace` | **804 件合格・0 件失敗・1 件無視**（開始時 646 件。core 134：T01〜T26・C01〜C09 ほか、ui 196＋結合 75：B01〜B20・K53〜K56（contracts の K48〜K51）ほか、app 150＋no_exec 3：G01〜G16・H01〜H08 ほか、platform 14、platform-win32 123、perf 110） |
| `cargo clippy --workspace --all-targets -- -D warnings` | 警告 0 |
| `cargo fmt --all --check` | 差分なし |
| `cargo tree -p ulide-core -e normal` | `windows`・`ulide-platform-win32` を含まない |
| `unsafe` | core・ui・app に無し（`#![forbid(unsafe_code)]` のみ） |
| exe サイズ | 1,019,904 バイト（単位 #3：946,176。+73,728 バイト。plan の見込み +20〜40 KB を超えるが NFR-003 ≤ 10 MB は合格） |

## E2E（`ulide-perf e2e`、E01〜E79 の通し、T051・T053〜T056・T058）

結果：**68/68 合格、終了コード 0**（2 回連続。最後の実行はすべてのコード変更の後）。スクリーンショットは作業用の一時フォルダ（`--shots`）に保存（E01〜E11・E60・E65・E66・E74 ほか）。

| ID | 結果 | 判定の内容（最後の実行の抜粋） |
| -- | -- | -- |
| E57 | PASS | **期待値を読み替え（A-016）**：未保存の utf8_ja.txt があるときに run.bat を開くと、C-004 は出ずに新しいタブで開き（13 → 14 タブ）、utf8_ja.txt は未保存のまま残る |
| E12 | PASS | **対象キーから Ctrl+W を外した**（この単位でタブを閉じるコマンドになったため。Ctrl+P・Ctrl+Shift+O は残す） |
| E60 | PASS | tabs [tab_a, tab_b, tab_c]（無題-1 は置き換え済み）、active tab_c、hash 一致、tab_c の矩形に tab_active_bg 2312/2520 画素（AC-038 前半、S-04） |
| E61 | PASS | クリックで tab_a・tab_b の hash に切り替わる |
| E62 | PASS | `TAB_A.TXT` で既存の tab_a がアクティブ、3 タブのまま（AC-038 後半、FR-003） |
| E63 | PASS | Ctrl+Tab で tab_c → tab_a（折り返し）、Ctrl+Shift+Tab で tab_a → tab_c（FR-005） |
| E64 | PASS | 行・選択・先頭行が切り替えの前後で同じ (50, (442,442), 19)。Ctrl+Z で lines100 の「x」だけが消え、tab_a は不変（FR-006） |
| E65 | PASS | タイトル「tab_a.txt● — Ultra Lightweight IDE」、閉じるボタンの位置に chrome_fg 19 画素（●）。保存で ● が消える（AC-039） |
| E66 | PASS | tab_b 表示中も tab_a の ● が残る。タイトル・ステータスは tab_b。ホバーで {tab_a, close}、約 405 ms でツールチップ、離すと消える（FR-008〜010、FR-020） |
| E67〜E69 | PASS | C-004：Esc でファイル不変・タブ残る／Alt+N で保存せずに閉じ右隣がアクティブ／Enter で保存して閉じ、ファイル＝IDE の内容（AC-049） |
| E70 | PASS | 保存済みの tab_c は確認なしで閉じる（AC-049 後半） |
| E71 | PASS | 新規タブの保存先ダイアログを Esc でタブは残り dirty（S-21）、2 回目で n1.txt＝「n」を保存して閉じる（FR-014） |
| E72 | PASS | 中クリックで tab_b の確認（active は tab_a のまま）、× で tab_c が確認なしで閉じる（FR-012、FR-016） |
| E73 | PASS | 右クリック → 保存(S) で tab_b だけ保存、active は tab_a のまま（FR-023） |
| E74 | PASS | 全部閉じるとタイトル「Ultra Lightweight IDE」、中央付近に line_number 色 770 画素、Ctrl+S／W／Tab は何もしない、Ctrl+N で 1 タブ（FR-022） |
| E75 | PASS | 31 タブで矢印あり、30 回の Ctrl+Tab すべてでアクティブが表示域の内側、› で scroll 0.0 → 59.6（B07 の値 60.0。DIP の丸め）（FR-021） |
| E76 | PASS | 「main.rs — a」「main.rs — b」→ 1 つ閉じて「main.rs」（FR-019、S-16） |
| E77 | PASS | ツリーにフォーカスがあっても Ctrl+W でアクティブなタブが閉じる（A-009） |
| E78 | PASS | 50 MB の max.txt の読み込み中に tab_a を開いても両方のタブができる（A-005、FR-026） |
| E79 | PASS | 未保存 3 つを含む 10 タブで 10 秒：CPU 時間 +0、クライアント領域の画面更新 0（WM_PAINT の代わりに Desktop Duplication の更新を数える。対照の 1 文字入力で 1 回）（FR-028、SC-004） |

E01〜E11・E13・E20〜E34・E40〜E56・E58・E59 も合格（後退なし）。

## タブの切り替えの遅延（SC-002、T052）：**合格（PO 判断 2026-11-29：基準は「PageDown の p95 以下」。27.34 ms ≤ 28.73 ms。16.7 ms に対しては未達で、DEP-001 で再測定）**

```json
{"kind":"latency_tab_switch","samples":100,"input_latency_ms":{"p50":7.62,"p95":27.34,"max":29.91},"input_latency_e2e_ms":{"p50":16.02,"p95":32.38},"failures":0,"budget_ms":16.7,"pass":false}
```

- 再現する（30 標本で p95 27.6 ms、別の 30 標本で 31.0 ms）。
- 内訳（一時的な計測コードで確認し、計測コードは削除済み）：キー処理（`key_down`）は 0.07〜1.2 ms、**描画（`WM_PAINT`：エディタ領域とタブバーの全体、6 帯）が 3.7〜36 ms**。帯ごとの DirectWrite の描画と BitBlt が一様に 4〜9 倍遅くなる標本があり、200 ms の間隔で CPU がアイドルから戻る間の遅さ（周波数・キャッシュ）と見ている。電力スロットリングの解除では変わらず、Desktop Duplication を使わない測定でも同じ分布。
- **単位 #2 の PageDown／PageUp（エディタ全体の描き直し）も同じ分布**：入力ログで p50 8.26／p95 28.73 ms（タブの切り替えは同じ条件で p50 10.10／p95 27.14 ms）。タブの切り替えの費用は「1 画面分の描き直し」と同じ（R-07 の見込みのとおり）で、切り替え固有の重さは無い。1 行だけ描き直す入力の遅延（NFR-005）は p95 4.28 ms で合格のまま。
- 帯の高さを 768 px（1 帯）にする試験：最小 2.84 ms（−25%）で、分布の幅は変わらず（設計値 128 px に戻した）。

## タブのメモリ（SC-006、T057）

```json
{"kind":"tabmem","new100_mb":1.79,"reopen_growth_mb":3.46,"m0_mb":1.53,"m1_mb":3.32,"m2_mb":11.13,"m3_mb":14.59,"pass":true}
{"kind":"tabmem","new100_mb":1.84,"reopen_growth_mb":2.87,"m0_mb":1.50,"m1_mb":3.34,"m2_mb":11.47,"m3_mb":14.34,"pass":true}
```

- 最初の実装では `reopen_growth_mb` 6.26（不合格）・`new100_mb` 1.97〜2.05（境界）だった。原因は閉じたタブ・空のタブの整形結果がタブごとの `LayoutKey.owner` でキャッシュに積まれること。(1) タブを閉じたらそのタブの owner を `forget_owner` で捨てる（A-019）、(2) 空の行は整形しない、の 2 点で合格。
- 残りの 100 タブ分の増加の約 0.8 MB は、タブ名の UI 文字列のレイアウト（DirectWrite、上限付きの FIFO）。**余裕は 0.16〜0.21 MB と小さい**。

## アイドル・起動・サイズ（SC-004、SC-005、T057）

```json
{"kind":"idle","pws_max_mb":1.55,"commit_max_mb":2.19,"cpu_avg_pct":0.00,"cpu_core_pct":0.00,"logical_cpus":12,"children":0,"exe_bytes":1019904,"pass":{"pws":true,"cpu":true,"children":true}}
{"kind":"idle","tabs":10,"dirty":3,"pws_max_mb":2.59,"commit_max_mb":3.52,"cpu_avg_pct":0.00,"cpu_core_pct":0.00,"logical_cpus":12,"children":0,"exe_bytes":1019904,"pass":{"pws":null,"cpu":true,"children":true}}
{"kind":"startup","mode":"warm","runs":20,"median_ms":29.17,"p95_ms":80.02,"max_ms":96.15,"failures":0,"budget_ms":100,"pass":null}
{"kind":"latency","samples":100,"lines":1000,"input_latency_ms":{"p50":0.74,"p95":4.28,"max":5.25},"input_latency_e2e_ms":{"p50":8.93,"p95":22.91},"breakdown_ms":{"send_to_recv_p95":10.34,"done_to_present_p95":13.96},"failures":0,"refresh_hz":144,"dpi":96,"budget_ms":16.7,"pass":true}
```

| 項目 | 結果 | 基準 | 判定 |
| -- | -- | -- | -- |
| アイドル PWS（NFR-002） | 1.55 MB | ≤ 30 MB | 合格 |
| アイドル CPU（NFR-004）、10 タブ・未保存 3 | 0.00% | ≤ 0.1% | 合格（SC-004） |
| 起動（ウォーム中央値） | 29.2 ms | — | 参考（単位 #3：30.0 ms） |
| 起動（コールド、NFR-001） | **未測定** | ≤ 100 ms | 単位 #1〜#3 と同じく管理者権限・RAMMap なし |
| exe（NFR-003） | 1,019,904 バイト | ≤ 10 MB | 合格 |
| 入力遅延 p95（NFR-005） | 4.28 ms | ≤ 16.7 ms | 合格（後退なし） |

## 未確認の項目

- 基準機 DEP-001 での測定（すべての数値は開発機）。コールド起動。
- 高 DPI・ライトテーマでのタブバー・ツールチップの見た目（E2E は 96 DPI・ダーク）。
- 数百タブでの操作感（E75 は 31 タブまで）。

## quality-gate（T050、2026-11-29）

判定：**READY WITH UNCHECKED ITEMS**（コードの品質の判定。SC-002 は PO 判断 2026-11-29 で基準を改めて合格）

- 関係する教訓：0 件（NO_RELEVANT_LESSONS）。
- fork レビュー：差分が約 3.8 MB（単位 #1〜#4 と他単位の文書がどれも未コミット）で `QUALITY_GATE_FORK_ERROR timed out after 480000 ms`。**差分全体のコードレビューは未実施**。orchestrator が各実装の報告・主要な箇所（tabs・close_flow・controller の閉じる流れ・描画の経路）を読んで確認した。
- compact-check：`cargo fmt --all --check` PASS、`cargo clippy --workspace --all-targets -- -D warnings` PASS、`cargo test --workspace` PASS（804 件）、`cargo build --release --workspace` PASS。
- 実アプリ：`ulide-perf e2e`（E01〜E79）68/68 PASS（2 回連続）。

## 後退の確認（単位 #5 の再実行、2026-11-30）

- `ulide-perf e2e` の tab（E60〜E79）は **20/20 合格**（E01〜E59 も合格。全体 88/88）。単位 #5 の途中で落ちていたタブのクリック・ホイール・右クリックのステップは、ゲームが注入したマウス入力を捨てていたためで、後退ではなかった。
- `tabmem`：new100 1.80 MB、reopen_growth 2.12 MB（合格）。`idle --tabs 10 --dirty 3`：CPU 0.00%、PWS 2.53 MB。
- SC-002（タブの切り替え p95 ≤ PageDown p95）：3 回とも**未達**（切り替え 22.58／25.66／25.51 ms、PageDown 20.52／18.03／20.65 ms、144 Hz の開発機）。PageDown は新しい `ulide-perf latency --page`（1 タブ）で測っており、単位 #4 の一時的な計測（2 タブ）とは条件が違う。**PO の判断が必要**（詳細は specs/005-clipboard-ime/e2e-report.md「再実行」）。

## SC-002 の再測定（同じ条件の PageDown、2026-11-30）：**合格（PO 判断 2026-11-30：代替の基準 p95 ≤ 33.3 ms）**

PageDown を `--tab-switch` と同じ条件で測るため、`ulide-perf latency --page --two-tabs` を足した（同じ 2 つの 1,000 行のファイル `lines1000_a.rs`・`lines1000_b.rs` を開き、どちらも 500 行目、a をアクティブにして、同じ上から 10 行の領域を監視し、PageDown／PageUp を交互に 100 回。kind は `latency_page_two_tabs`）。交互に 3 回ずつ測った（144 Hz、96 DPI の開発機）。

| 回 | タブの切り替え p95（p50） | 同じ条件の PageDown p95（p50） |
| -- | -- | -- |
| 1 | 26.85 ms（6.90） | 22.15 ms（7.77） |
| 2 | 27.72 ms（7.98） | 23.83 ms（8.13） |
| 3 | 24.73 ms（8.25） | 21.61 ms（7.49） |

- 「切り替え p95 ≤ PageDown p95」は 3 回とも**未達**（切り替えが 3〜5 ms 遅い。タブバーも描き直すため）。
- **PO 判断 2026-11-30** の代替の基準「切り替えの p95 ≤ 33.3 ms（60 Hz の 2 フレーム）」を適用：最大 27.72 ms で**合格**（spec.md SC-002、assumptions.md A-007、tasks.md T052 に記録）。
- ハーネス：`latency --tab-switch` の判定の上限を 33.3 ms（`TAB_SWITCH_BUDGET_MS`）にした。`--page --two-tabs` は比較用で、`budget_ms` は 16.7 のまま。
- 同じ日の後退の確認：`tabmem` new100 1.84 MB・reopen_growth 2.71 MB（合格）、`idle --tabs 10 --dirty 3` CPU 0.00%・PWS 2.54 MB、`e2e` の tab（E60〜E79）20/20 合格。
