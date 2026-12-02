# E2E・性能の記録：005-clipboard-ime

## 開始時点（T001、2026-11-29）

- `cargo test --workspace`：単位 #4 の終了時の記録で 804 件合格・0 件失敗・1 件無視（この単位の作業はそのコードから開始）。
- `ulide-perf e2e`（Release、単位 #4 の終了時点のコード、変更前に `cargo build --release --workspace` 済み）：**67/68 合格、終了コード 1**。
  不合格は E79 の 1 件のみで、内容は「10 秒のアイドルで CPU 時間 +0・画面更新 0」は満たしたうえで、**対照（1 文字入力）の画面更新を
  Desktop Duplication が 0 回と数えた**（`the update counter did not see a known repaint`）。測定の対照が成立しなかったという
  環境側の失敗（同じ PC を並行して利用中）で、IDE の後退ではない。最終の通しで再確認する（下記「E2E」）。
- `ulide.exe` のサイズ：単位 #4 の終了時の記録 1,019,904 バイト（この単位の比較の基準）。

## 環境

| 項目 | 内容 |
| -- | -- |
| 日時 | 2026-11-29 20:00〜20:55（JST） |
| 機器 | 単位 #1〜#4 と同じ開発機（12 論理 CPU、1920×1080、96 DPI）、Windows 11 Home 10.0.26200。**基準機 DEP-001 ではない** |
| ビルド | `cargo build --release --workspace` |
| 道具 | `ulide-perf`（SendInput ＋ 画面取り込み ＋ EditorProbe ＋ perf のクリップボード操作） |
| **注意** | **利用者が同じ PC を使用中（VS Code、途中からゲーム VALORANT が最前面）**。この間、**注入したマウス入力（SendInput／mouse_event）が OS 側で捨てられる**ことを別の小さな検査（`SetCursorPos` は効くが `mouse_event` の移動が反映されない）で確認した。キーボードの注入は届く。マウスを使うステップの不合格はこのためで、IDE の後退とは判定できない（下記） |

## 静的検査・単体テスト（T040・T041）

| 項目 | 結果 |
| -- | -- |
| `cargo fmt --all --check` | 差分なし |
| `cargo clippy --workspace --all-targets -- -D warnings` | 警告 0（再開時に `e2e_clip.rs` の `vec_init_then_push` 1 件を直した） |
| `cargo test --workspace` | **900 件合格・0 件失敗・2 件無視**（単位 #4 の終了時 804 件から +96） |
| `cargo build --release --workspace` | 成功 |
| `unsafe` | core・ui・platform・app は `#![forbid(unsafe_code)]`。`unsafe` は platform-win32 と perf だけ |
| 常駐の追加（FR-026） | `SetTimer` は単位 #2 の自動スクロールの 1 か所のまま。`thread::spawn` は perf の `clip_hold` だけ。`AddClipboardFormatListener`・`SetClipboardViewer` なし |

この単位の表駆動テスト（contracts/core-ui-clipboard-ime.md）：

| 区分 | テスト |
| -- | -- |
| N01〜N07・S01〜S05（core） | `editor::tests::n01_n07_normalize_eol`、`s01_s05_sanitize_ime` |
| P01〜P15・I01〜I06（core） | `p01_p03_p13_copy_text`、`p04_p05_cut_commit`、`p06_p15_paste_table`、`p10_paste_not_merged_with_typing`、`p12_i05_read_only_rejected`、`p14_paste_1mb_20k_lines`、`i01_i06_commit_ime` |
| W01〜W06（platform-win32） | `clipboard::tests::w01`〜`w03`、`ime::tests::w04`〜`w06` ＋ `perf::tests` の IME 3 件 |
| U01〜U14（ui） | `editor_view::tests::u01`〜`u08`（13 件）、`shell::tests::u09`〜`u12`・`u14`（6 件）、`shell::tabbar::tests::u13` |
| K01（ui） | `command::tests::k01_clipboard_commands_available` |
| G01〜G18（app） | `controller::tests::g01`〜`g18`（19 件） |

## E2E（`ulide-perf e2e`、Release）

### E80〜E90（`--only clip`）：9/11 合格

| ID | 結果 | 内容 |
| -- | -- | -- |
| E80 | PASS | IDE → クリップボード：CRLF の 32 バイト、本文の hash 不変（AC-030） |
| E81 | PASS | クリップボード（LF）→ IDE：hash ＝ h(入力 ＋ 改行をそろえた文字列)、カーソル 5 行 1 列、貼り付けた行に文字の画素 72 |
| E82 | PASS | Ctrl+X：クリップボード＝1 行目、1 行目が空。Ctrl+Z で E81 の状態に戻る |
| E83 | PASS | 選択を貼り付けで置き換え、Ctrl+Z 1 回で戻る |
| E84 | PASS | 不正なサロゲート → U+FFFD、NUL の後ろは入らない |
| E85 | PASS | `clip_hold` 2 秒の間の probe の最悪応答 0 ms（≤ 200）、内容不変・通知なし、解放後の貼り付けは成功 |
| E86 | PASS | テキストなしで Ctrl+V：不変。選択なしで Ctrl+C：`clip_seq` 不変 |
| E87 | PASS | 読み取り専用：Ctrl+C は成功、Ctrl+X・Ctrl+V は不変・I-006・クリップボードに触れない |
| E88 | **FAIL（環境）** | エディタの右クリックメニューが出ない ── 右クリックの注入が届かない（上記） |
| E89 | **FAIL（環境）** | タブの右クリックメニューが出ない ── 同上 |
| E90 | PASS | 20,001 行・1,040,000 バイト：**貼り付け 11.5 ms、コピー 4.7 ms**（各 ≤ 500 ms）、内容一致（SC-004） |

### E91〜E99（`--only ime`）：最後の完走で 6/9 合格

| ID | 結果 | 内容 |
| -- | -- | -- |
| E91 | PASS | 変換中（comp_len 12）、本文の hash・dirty 不変、カーソル位置から下線 49 px（≥ 40）、文字の画素 103、IME 標準の変換ウィンドウなし（AC-050 前半） |
| E92 | **未確認** | 候補の一覧はキャレットの行の直下（帯の上端 111 ≥ 行の下端 74、x 276..408 がキャレット x 342 を含む。画面でも行に重ならないことを目視）。判定の「行の上端・下端は IDE の色だけ」が変換中の文字・下線・キャレットで必ず崩れていたため判定を直した（A-022）。直した後の実行は利用者の操作中で測定できず（`typed text did not reach the editor`） |
| E93 | PASS | 選択を変換の確定で置き換え、確定は 1 回 |
| E94 | **FAIL（環境）** | 変換中のクリック ── 左クリックの注入が届かない |
| E95 | **FAIL（環境）** | 変換中のタブのクリック ── 同上 |
| E96 | PASS | Esc 1 回で変換を取り消し、本文不変 |
| E97 | PASS | 変換中に perf のウィンドウを前面に：`WM_KILLFOCUS` で確定 1 回、下線が残らない。**R-07（`CPS_COMPLETE` の確定が同期で届く）を WM_KILLFOCUS について確認**（A-004・A-015 は維持） |
| E98 | PASS | 読み取り専用で確定 → 内容不変・I-006 |
| E99 | PASS | `ime.enabled`：F6 → false、F6 → true、全タブを閉じる → false、Ctrl+N → true（A-009） |

再開時に直した E2E の不具合（IDE のコードの変更ではない）：
- E92 は E91 の変換を引き継ぐが、ステップの間の `recover()` が変換中を Esc で取り消すため、Space が空白として入っていた。変換が無ければ入力し直す。
- E96〜E98 が E94・E95 の結果（`st.doc`・IME の状態）に依存していた。E96 は新しい空のタブで始め、E98 はファイルのダイアログの前に IME を元に戻す。

### E01〜E79 の後退の確認：未完（環境）

| 区分 | 結果 | 不合格の内容 |
| -- | -- | -- |
| shell（E01〜E13） | 12/13 | E07（分割線のドラッグ +80 DIP が反映されない）。同じ実行の E06 のドラッグは合格 ── マウスの注入が途中から届かなくなった |
| tab（E60〜E79） | 7/20（3 回とも同じ傾向） | E61〜E70・E72・E73・E75・E78：**すべてタブのクリック・ホイール・右クリック**。キーボードだけのステップ（E62・E71・E74・E76・E77）と E60 の画素判定、E79（10 タブで 10 秒アイドル）は 2/3 回合格（CPU +0、画面更新 0。1 回目は CPU +15.6 ms・画面更新 60 で不合格。利用者の操作中で、続く 2 回は合格） |
| edit・file | 未実行 | 利用者の操作中のため打ち切り |

タブのクリックの経路（platform-win32 の `WM_*BUTTONDOWN` → `complete_composition`（変換中でなければ何もしない）→ `Shell::on_mouse` → `TabBar::down` → `TabActivate`）はコードを読んで変わっていないことを確かめ、`shell::tabbar` の単体テスト（B01〜B20）は合格。**ただし実機での回帰は、利用者のいない状態での再実行が必要**。

## 性能（T048）

| 項目 | 結果 | 基準 | 判定 |
| -- | -- | -- | -- |
| 起動（ウォーム中央値、`startup --runs 20`） | 41.36 ms（p95 54.02） | — | 参考（単位 #4：29.2 ms。利用者の操作中・ゲーム実行中の値） |
| 起動（コールド、NFR-001） | **未測定** | ≤ 100 ms | 単位 #1〜#4 と同じく管理者権限・RAMMap なし |
| アイドル PWS（NFR-002） | 1.55 MB（コミット 2.21 MB） | ≤ 30 MB | 合格 |
| アイドル CPU（NFR-004） | 0.00% | ≤ 0.1% | 合格 |
| exe（NFR-003） | 1,076,224 バイト（単位 #4 から +56,320） | ≤ 10 MB | 合格 |
| 1 MB の貼り付け／コピー（SC-004、A-008） | 11.5 ms ／ 4.7 ms | 各 ≤ 500 ms | 合格 |
| 入力遅延 p95（NFR-005）・IME の表示遅延 p95（SC-003） | **未測定** | ≤ 16.7 ms | `latency`・`ime --cycles 30` はキー入力と最前面が必要で、利用者の操作中のため実行せず |
| IME 30 回（SC-002・SC-005） | **未測定** | 確定 30・二重入力 0・候補 30、PWS +≤ 1 MB | 同上 |
| 10 MB を開く（NFR-007） | 未測定（この単位で読み込みの経路は変えていない） | ≤ 500 ms | — |

## 再実行（2026-11-30、利用者の操作なし）

### 環境

| 項目 | 内容 |
| -- | -- |
| 日時 | 2026-11-29 23:35 〜 2026-11-30 00:40（JST） |
| 機器 | 上と同じ開発機（12 論理 CPU、1920×1080、96 DPI、**144 Hz**）。**基準機 DEP-001 ではない** |
| 前提の確認 | 最前面は Discord（ゲームは起動していない）。`SetCursorPos` の後の `mouse_event` の相対移動が反映されること、物理マウスが動いていないこと（1.5 秒間座標不変・最後の入力から 7.5 秒）を確かめてから開始 |
| ビルド | `cargo build --release --workspace`（IDE のコードは前回から変更なし。変えたのは perf だけ） |

### E2E（`ulide-perf e2e`、E01〜E99）：**88/88 合格**（1 回目 87/88 → E2E の不具合を直して最後の通しで 88/88）

| 区分 | 1 回目 | 最後の通し |
| -- | -- | -- |
| shell（E01〜E13） | 13/13 | 13/13（E07 の分割線のドラッグ +80 DIP も合格） |
| edit（E20〜E34） | 15/15 | 15/15 |
| file（E40〜E59） | 20/20 | 20/20 |
| tab（E60〜E79） | 20/20 | 20/20（E79：10 タブ・未保存 3 で 10 秒、CPU 時間 +0・画面更新 0、対照の 1 文字で 1 回） |
| clip（E80〜E90） | 11/11 | 11/11（E88・E89 の右クリックのメニューも合格。E90：貼り付け 24.7 ms・コピー 4.0 ms） |
| ime（E91〜E99） | 8/9（E94 が不合格） | 9/9 |

- 前回マウスで落ちていた E07・E61〜E70・E72・E73・E75・E78・E88・E89・E95 はすべて合格。前回の不合格は環境（ゲームが注入したマウス入力を捨てていた）によるもので、**IDE の後退はない**。
- E92（A-022 で直した判定）：候補の帯の上端 111 ≥ 行の下端 74、x 276..408 がキャレット x 342 を含み、行の端は IDE の色だけ。確定 1 回。合格。

#### E94 の不合格の原因（E2E の不具合。IDE のコードは変えていない）

1 回目の E94 は「変換中のまま・カーソル (1,2) のまま・本文不変」で、クリックが IDE に届いていなかった。クリックの位置（2 行目の本文の左から 60 DIP）が、**IME の予測候補の窓（`Windows.UI.Core.CoreWindow`）に覆われていた**ことを `WindowFromPoint` で確かめた（変換中の文字列のすぐ下＝2 行目に出る）。
`crates/perf/src/e2e_ime.rs` の E94 を、2 行目の中で `WindowFromPoint` が IDE のウィンドウを返す位置（60 DIP → 本文の右端 −40 DIP → 中央 → 4 DIP の順）を選んでクリックするように直し、選んだ位置と覆われていた位置を detail に出すようにした（不合格のときは変換中か・カーソルも出す）。
直した後は 2 回とも合格（E91〜E94 だけの実行と最後の通し）：`clicked x 1182 DIP on line 2; skipped: x 60 DIP covered by Windows.UI.Core.CoreWindow`。

### R-07 の確認（T034）

| 経路 | ステップ | 結果 |
| -- | -- | -- |
| マウスの押下（`WM_LBUTTONDOWN` の前の `CPS_COMPLETE`） | E94 | **同期で届く**：確定した文字列は元の位置（1 行目の「a」の右）に 1 回だけ入り、その後でクリックが処理されてカーソルは 2 行目 |
| タブのクリック | E95 | 同期で届く：確定は元のタブに 1 回、切り替え先（tab_a）の内容は不変 |
| フォーカスの喪失（`WM_KILLFOCUS`） | E97 | 同期で届く：確定 1 回、下線が残らない |

→ **A-004（フォーカスを失ったら確定してからインライン表示を消す）・A-015 は維持**。「インライン表示を消すだけ」への変更は不要。

### IME の 30 回（`ulide-perf ime --cycles 30`、SC-002・SC-003・SC-005）：**不合格（PWS の増加だけ。PO の判断が必要）**

```json
{"kind":"ime","cycles":30,"commit_ok":30,"double_insert":0,"candidate_below_line":30,"ime_latency_ms":{"p50":0.82,"p95":4.24,"max":14.19},"pws_mb":{"before":2.34,"after":3.38,"delta":1.04},"idle_cpu_pct":0.0000,"dpi":96,"pass":false}
{"kind":"ime","cycles":30,"commit_ok":30,"double_insert":0,"candidate_below_line":30,"ime_latency_ms":{"p50":0.86,"p95":5.74,"max":16.15},"pws_mb":{"before":2.29,"after":3.36,"delta":1.07},"idle_cpu_pct":0.0000,"dpi":96,"pass":false}
```

- SC-002（確定 30・二重入力 0・候補がキャレットの行の下 30）：**合格**。SC-003（IME の表示の遅延 p95 ≤ 16.7 ms）：**合格**（4.24／5.74 ms）。SC-005 のアイドル CPU（≤ 0.1%）：**合格**（0.0000%）。
- SC-005 の PWS の増加（≤ 1.0 MB）：**1.04／1.07 MB で不合格**（3 回の測定とも 1.0 を超えた）。回数を変えた測定：

| cycles | PWS の増加 |
| -- | -- |
| 3 | 0.39 MB（合格） |
| 30 | 1.04 ／ 1.07 MB |
| 60 | 1.66 MB |

  固定分 約 0.3 MB ＋ 1 回あたり 約 0.02 MB で、60 回でもまだ増えている。
- 調べたこと：
  - IME の行の整形結果（`LayoutKey { owner: IME, revision: serial }`、変換の更新ごとに revision が変わる）がキャッシュに残る分を疑い、変換の更新・終了で `forget_owner(IME)` するよう試しに変えて測ったが **1.07 MB で変わらなかった**。効果が無いので変更は戻した（IDE のコードはこの再実行の前と同じ）。
  - 有力な原因：platform-win32 の行のレイアウトのキャッシュ（`text.rs` の `keyed`：`(owner, line, revision)` をキーにする FIFO、推定 2.5 MB が上限：M-11）。1 回の変換ごとに同じ行が 4 回（確定 1・BackSpace 3）書き換わり、**古い revision の同じ行のレイアウトは上限まで残る**。単位 #2 からの設計どおりの挙動で、この単位の後退ではない。上限までは IME を使わない入力でも同じように増える。
- **PO の判断が必要**：(a) SC-005 の基準を「上限のあるキャッシュの増加を除く」等に改める、(b) キャッシュに入れるときに同じ `(owner, line)` の古い revision を捨てる（M-11 の変更。行の入力すべてに効く）、のどちらか。予算（1.0 MB）は変えていない。
- **PO 判断 2026-11-30：(b) を採用。fix applied, live re-measure pending（修正は適用済み・実機での再測定は未実施）**（→ 2026-11-30 に再測定済み：30 回で 0.41 MB、合格。下の「M-11 の修正の後の再測定」）（A-023、M-022 §4.4）。
  - 原因：`keyed` のキーが `(owner, line, revision)` で、行を編集するたびに buffer の revision が変わるため、同じ行の古いレイアウトが別のキーとして FIFO に残り、推定 2.5 MB の上限まで追い出されなかった（IME の行も変換の更新ごとに serial が変わるが、短いため `forget_owner(IME)` では差が出なかった）。
  - 修正（`crates/platform-win32/src/text.rs`・`render.rs`）：キーを `(owner, line)` の枠にし、同じ枠に入れると古いレイアウトを置き換えてその場で解放する。当たりは枠・役割・テキストの一致（revision は見ない）。挿入順の列の古い印は追い出しで読み飛ばし、増えたら詰める（償却 O(1)）。上限・コストの見積もり・`forget_owner`・色の範囲のハッシュでの再着色は維持。単体テスト 6 件を追加（同じ行の N 回の編集で 1 個、バイトの合計、`forget_owner`、色のハッシュの再着色、古い印の読み飛ばしと詰め）。
  - 検査：`cargo fmt --all --check`・`cargo clippy --workspace --all-targets -- -D warnings`・`cargo test --workspace`（1,041 件合格）・`cargo build --release --workspace` すべて PASS。
  - **再測定で見ること**：`ulide-perf ime --cycles 30` の `pws_mb.delta ≤ 1.0`（期待：固定分の約 0.3 MB に近づき、3・30・60 回で増え方が平らになる）。SC-002・SC-003・アイドル CPU が変わらないこと。`e2e` の全体（88/88）と `latency`（入力の遅延 p95）に後退がないこと。

### 入力の遅延（NFR-005）・IME の表示の遅延（SC-003）

```json
{"kind":"latency","samples":100,"lines":1000,"input_latency_ms":{"p50":1.34,"p95":4.16,"max":5.20},"input_latency_e2e_ms":{"p50":10.51,"p95":23.11},"breakdown_ms":{"send_to_recv_p95":9.88,"done_to_present_p95":11.04},"failures":0,"refresh_hz":144,"dpi":96,"budget_ms":16.7,"pass":true}
```

- 入力の遅延 p95 **4.16 ms ≤ 16.7 ms：合格**（単位 #4：4.28 ms）。IME の表示の遅延は `ime` の `ime_latency_ms`（上：p95 4.24〜6.84 ms、合格）。

### 単位 #4 の SC-002 の再確認（タブの切り替え p95 ≤ PageDown p95：PO 判断 2026-11-29）：**未達（PO の判断が必要）**

PageDown の遅延は、単位 #4 では一時的な計測コードで測っていたため、`ulide-perf latency --page` を足した（`latency` と同じ 1,000 行・500 行目で PageDown／PageUp を交互に送り、`--tab-switch` と同じ上から 10 行の領域を監視する。kind は `latency_page`）。

| 回 | タブの切り替え p95（p50） | PageDown p95（p50） |
| -- | -- | -- |
| 1 | 22.58 ms（9.10） | 20.52 ms（7.31） |
| 2 | 25.66 ms（8.29） | 18.03 ms（7.35） |
| 3 | 25.51 ms（9.50） | 20.65 ms（6.45） |

- 3 回ともタブの切り替えが PageDown より 2〜7 ms 遅い（単位 #4 の記録：27.34 ≤ 28.73 ms）。どちらも 16.7 ms には未達で、単位 #4 のときより全体に速い（今回は 144 Hz）。
- 測り方の違い：単位 #4 の PageDown は 2 タブを開いた状態の一時的な計測、今回の `--page` は 1 タブ（入力で作った 1,000 行）。タブの切り替えはタブバーも描き直す。この単位でタブの切り替えの経路に足したのは `win.ime().complete()` の印（変換中でなければ何もしない）だけで、後退とは見ていない。**基準の再確認（DEP-001 での再測定を含む）は PO の判断**。予算は変えていない。

### アイドル・タブのメモリ・起動・exe

```json
{"kind":"idle","pws_max_mb":1.53,"commit_max_mb":2.19,"cpu_avg_pct":0.00,"cpu_core_pct":0.00,"logical_cpus":12,"children":0,"exe_bytes":1076224,"pass":{"pws":true,"cpu":true,"children":true}}
{"kind":"idle","tabs":10,"dirty":3,"pws_max_mb":2.53,"commit_max_mb":3.45,"cpu_avg_pct":0.00,"cpu_core_pct":0.00,"logical_cpus":12,"children":0,"exe_bytes":1076224,"pass":{"pws":null,"cpu":true,"children":true}}
{"kind":"tabmem","new100_mb":1.80,"reopen_growth_mb":2.12,"m0_mb":1.52,"m1_mb":3.32,"m2_mb":11.89,"m3_mb":14.01,"pass":true}
{"kind":"startup","mode":"warm","runs":20,"median_ms":32.17,"p95_ms":81.97,"max_ms":91.75,"failures":0,"budget_ms":100,"pass":null}
```

| 項目 | 結果 | 基準 | 判定 |
| -- | -- | -- | -- |
| アイドル PWS／CPU（NFR-002・NFR-004） | 1.53 MB ／ 0.00% | ≤ 30 MB ／ ≤ 0.1% | 合格 |
| 10 タブ・未保存 3 のアイドル | PWS 2.53 MB、CPU 0.00% | CPU ≤ 0.1% | 合格 |
| タブのメモリ（単位 #4 SC-006） | new100 1.80 MB、reopen_growth 2.12 MB | `pass` | 合格 |
| 起動（ウォーム、参考） | 中央値 32.17 ms（p95 81.97） | — | 参考（単位 #4：29.2 ms） |
| exe（NFR-003） | **1,076,224 バイト**（ハーネスの `exe_bytes`。前回の記録と同じ） | ≤ 10 MB | 合格 |

### この再実行での変更（すべて `crates/perf`。IDE のコードは変更なし）

- `e2e_ime.rs`：E94 のクリック位置を `WindowFromPoint` で選ぶ（上記）。不合格の detail に今の変換中・カーソルを出す。
- `dialog.rs`：`class_of` を E94 から使えるよう `pub` に。
- `latency.rs`・`main.rs`：`latency --page`（PageDown／PageUp の遅延、kind `latency_page`）を追加。`--tab-switch`・`--during-open` とは併用不可。単体テスト（引数・JSON）を追加。

## M-11 の修正の後の再測定（2026-11-30、PC が空いた後・利用者の許可あり）

PO 判断 2026-11-30（(b)：行のレイアウトのキャッシュを `(owner, line)` の枠 1 個にする）の後、Release ビルドで測り直した（144 Hz、96 DPI の開発機）。

```json
{"kind":"ime","cycles":30,"commit_ok":30,"double_insert":0,"candidate_below_line":30,"ime_latency_ms":{"p50":1.68,"p95":7.03,"max":17.31},"pws_mb":{"before":2.31,"after":2.72,"delta":0.41},"idle_cpu_pct":0.0000,"dpi":96,"pass":true}
{"kind":"ime","cycles":3,"commit_ok":3,"double_insert":0,"candidate_below_line":3,"ime_latency_ms":{"p50":1.59,"p95":12.32,"max":13.18},"pws_mb":{"before":2.30,"after":2.61,"delta":0.31},"idle_cpu_pct":0.0000,"dpi":96,"pass":true}
{"kind":"ime","cycles":60,"commit_ok":60,"double_insert":0,"candidate_below_line":60,"ime_latency_ms":{"p50":1.62,"p95":7.53,"max":22.20},"pws_mb":{"before":2.30,"after":2.74,"delta":0.45},"idle_cpu_pct":0.0000,"dpi":96,"pass":true}
```

| cycles | PWS の増加（修正前） | PWS の増加（修正後） |
| -- | -- | -- |
| 3 | 0.39 MB | 0.31 MB |
| 30 | 1.04 ／ 1.07 MB | **0.41 MB** |
| 60 | 1.66 MB | 0.45 MB |

- SC-005 の PWS の増加 ≤ 1.0 MB：**合格**（30 回で 0.41 MB）。固定分 約 0.3 MB の後はほぼ平ら（3→30→60 回で +0.10・+0.04 MB）。文字列をキーにする `draw_text` の FIFO を調べる必要は無かった。
- SC-002（確定 30・二重入力 0・候補がキャレットの行の下 30）・SC-003（IME の表示の遅延 p95 7.03 ms ≤ 16.7）・アイドル CPU（0.0000% ≤ 0.1）：**合格**のまま。
- 入力の遅延（NFR-005）：`latency --samples 100` p95 3.34 ms（合格）。`e2e` の全体（E01〜E114）も合格（specs/006-syntax-highlight/e2e-report.md）。
- 単位 #4 の SC-002：同じ条件の PageDown との比較は未達のまま、PO 判断 2026-11-30 の代替の基準（p95 ≤ 33.3 ms）で合格（specs/004-tab-management/e2e-report.md）。
- これで T050 の自動の項目はすべて合格（tasks.md の T050 を完了にした）。T046・T047・T049 は人の確認が残る。

## 未確認の項目（2026-11-30 の再実行の後）

- **人の確認が必要**：T046・T047 の記録上の確認と T049 の手動確認（メモ帳との往復の目視、表示スケール 150%・200% での `ulide-perf ime --cycles 3 --shots`、拡大率の違うモニターへの移動、変換中の Alt+Tab）。自動の E95・E88・E89 は合格済み。
- ~~再測定が必要：SC-005 の PWS の増加~~ → 2026-11-30 の M-11 の修正の後の再測定で 0.41 MB（合格。上の節）。
- ~~PO の判断が必要：単位 #4 の SC-002~~ → PO 判断 2026-11-30 の代替の基準（p95 ≤ 33.3 ms）で合格（specs/004-tab-management/e2e-report.md）。
- 基準機 DEP-001 での測定、コールド起動（管理者権限・RAMMap なし）。

（2026-11-29 の時点の未確認：E88・E89・E94・E95 と E01〜E79 のマウスのステップ、E92、edit・file、`ime --cycles 30`、`latency` は、上の再実行ですべて実行済み）

## quality-gate（2026-11-29）

判定：**READY WITH UNCHECKED ITEMS**（コードの品質。E2E の未了分は上記「未確認の項目」。T050 の完了条件は満たしていないため、状態の mark はしていない）

- 関係する教訓：0 件（NO_RELEVANT_LESSONS）。
- fork レビュー：差分が約 4.2 MB・333 ファイル（単位 #1〜#5 と他単位の文書がどれも未コミット）で `QUALITY_GATE_FORK_ERROR Claude exited code=1`。**差分全体のコードレビューは未実施**。
- compact-check：`cargo fmt --all --check` PASS、`cargo clippy --workspace --all-targets -- -D warnings` PASS、`cargo test --workspace` PASS（900 件）。`cargo build --release --workspace` PASS。

## quality-gate（2026-11-30、再実行の後）

判定：**READY WITH UNCHECKED ITEMS**（T050 の完了条件のうち `ime` の `pws_mb.delta ≤ 1.0` を満たさないため、状態の mark はしていない）

- 関係する教訓：0 件（NO_RELEVANT_LESSONS）。
- fork レビュー：差分が約 4.4 MB・345 ファイル（単位 #1〜#5 と他単位の文書がどれも未コミット）で `QUALITY_GATE_FORK_ERROR Claude returned no valid compact verdict`。**差分全体のコードレビューは未実施**。この再実行で変えたのは perf の 4 ファイル（上記「この再実行での変更」）だけ。
- compact-check：`cargo fmt --all --check` PASS、`cargo clippy --workspace --all-targets -- -D warnings` PASS、`cargo test --workspace` PASS（900 件合格・0 件失敗・2 件無視）。
