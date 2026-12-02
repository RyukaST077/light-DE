# E2E・性能の記録：006-syntax-highlight

## 開始時点（T001、2026-11-30）

- `cargo test --workspace`：900 件合格（単位 #5 の終了時）。`ulide-perf e2e` E01〜E99：88/88 合格（オーケストレーターの通し、この単位の作業の開始前）。
- `ulide.exe` のサイズ：**1,076,224 バイト**（オーケストレーターの通しの `exe_bytes`。この単位の比較の基準）。

## 実施できなかったこと（2026-11-30 の最初の実行。下の「実アプリでの確認」で解消）

この実行では、**実アプリへの入力の注入（SendInput 等）と前面の取得を伴う操作を行っていない**。
利用者の指示で、この PC は利用者が使用中（ゲームを前面に置く）として入力を注入する E2E を禁止された。途中で
オーケストレーターから「PC が空いた」との連絡があったが、利用者本人の指示ではないため `ulide-perf e2e --only syntax`
の実行は許可されなかった（実行の権限が拒否された）。よって実アプリでの確認はすべて **pending: needs idle PC**。

## 静的検査・単体テスト（T031）

| 項目 | 結果 |
| -- | -- |
| `cargo fmt --all --check` | 差分なし |
| `cargo clippy --workspace --all-targets -- -D warnings` | 警告 0 |
| `cargo test --workspace` | **1,035 件合格・0 件失敗・3 件無視**（開始時 900 件から +135。無視の 1 件はこの単位の `bench_10mb_offscreen`（測定用、`--ignored` で実行）） |
| `cargo build --release --workspace` | 成功 |
| `unsafe` | core・ui・platform・app は `#![forbid(unsafe_code)]` のまま。`unsafe` は platform-win32（`IColorEffect` の COM、`GetQueueStatus`）と perf だけ |
| 常駐の追加（FR-019、原則 III） | スレッドの追加なし。`SetTimer` は自動スクロール（1）・I-006（2）に `TIMER_SYNTAX`（3、入力待ちの間だけの一度だけのタイマー）を足しただけ。起動時・開いた時点の解析なし（新規タブは `Plain`、`for_path` は状態 `[Normal]` 1 つ） |
| 新しい依存 | なし（crate・dev-dependency・`windows` の feature の追加なし。`#[interface]` は既存の `windows-core` 0.61 で使えた：T002） |

この単位の表駆動テスト（contracts/core-syntax.md）：

| 区分 | テスト |
| -- | -- |
| P01〜P05（core） | `syntax::tests::p01`〜`p05` |
| L01〜L45（core） | `l01`〜`l30`、`l29b`、`l40`〜`l45`（37 件）＋ `long_line_fixture_carries_the_state_at_the_limit`（A-015） |
| C01〜C12（core） | `c01`〜`c12`、`c03b`・`c05b`・`c05c`・`c10b`・`c10c`（17 件） |
| V01（core） | `v01_random_edits_match_full_relex`（1,000 列 × 50 回、debug で約 7.4 秒。8,000 列でも 1 回合格を確認） |
| 色の描画（platform-win32） | `text::tests` の 7 件（空の列のハッシュ、ハッシュが全項目・順序に依存、UTF-8→UTF-16 の範囲（ASCII・日本語・BMP 外）、色オブジェクトの共有と取り出し、色だけの変化でレイアウトを作り直さない・空の `runs` で色が外れる、作り直したレイアウトは空のハッシュから）、`window::tests::input_pending_uses_the_queued_types_in_the_high_word`、`perf::tests` の 2 件（probe の `syntax`、`ULIDE_PERF_THEME`） |
| V10〜V20（ui） | `editor_view::tests::v10`〜`v20`（16 件）、`t018_undo_redo_and_multiline_paste_match_a_fresh_highlighter`、`theme::tests::token_color_light_and_dark_values`、`syntax_runs::tests` 6 件 |
| V21・V22（app／core） | `controller::tests::v21_*`（3 件）・`v22_overwrite_save_keeps_the_highlighter`、通知・タイマー・probe・R-04 の 6 件、`tabs::tests` 2 件 |
| ulide-perf | 準備ファイル 6 件、probe 2 件、`e2e_syntax` 15 件、latency・synmem・引数 5 件（すべて画面を使わない単体テスト） |

## 画面を使わない測定（実行済み）

`cargo test --release -p ulide-core syntax::tests::bench_10mb_offscreen -- --ignored --nocapture`（開発機、基準機 DEP-001 ではない。
10,000,000 バイト・264,551 行の Rust を UI スレッドと同じ手順で解析）：

| 項目 | 値 | 予算・判定 |
| -- | -- | -- |
| 全行の解析 | 102 ms（約 98 MB/s） | 参考（R-14 の見積もり 200〜500 MB/s より遅い。rope の行の取り出しを含む） |
| 末尾へ飛んだ直後に表示の最下行まで | 4 ms の回 × 26 回、合計 102 ms、最悪の回 4.01 ms | SC-006「1 秒以内に色分け」・1 回 4 ms：合格の見込み（実アプリの E113 は pending） |
| 解析済みの表示 50 行の `spans`（描画 1 回分） | 約 20 µs | NFR-005 の 16.7 ms に対して十分小さい（入力遅延の実測は pending） |
| 1 文字の編集の `invalidate` ＋ `settle` | 0.7 µs（`Stopped`） | 入力経路の追加は 1 µs 未満 |
| 行状態のメモリ | 4 バイト × 264,551 行＝1.06 MB 使用（`Vec` の確保は倍々で 2 MB）。S3 の 20 万行なら 0.8 MB 使用 | SC-007 ≤ 1 MB（20 万行で使用 0.8 MB。確保の上限は 1 MB ちょうど。PWS での実測 `synmem` は pending） |

## exe の大きさ（T032）

**合格**：1,124,352 バイト（下の「実アプリでの確認」）。以下は最初の実行の記録。この実行の環境では `target/release` の読み取り（`ls`・`wc`・`Get-Item`）が権限で拒否されるため、Release の
`ulide.exe` のバイト数を読めなかった。基準は 1,076,224 バイト（上記）。オーケストレーターが `ulide-perf idle` の `exe_bytes`
で読み、増加が 100 KB 以下（SC-008）であることを確かめる。

## 実アプリでの確認の手順（T033〜T038。2026-11-30 に実施済み：下の節）

すべて `cargo build --release --workspace` の後、利用者が PC を使っていないときに実行する。

| タスク | コマンド | 確かめること |
| -- | -- | -- |
| T033 | `ulide-perf e2e --only syntax`（E100〜E104） | `ac035.rs` の 5 色（ライト・ダーク `ULIDE_PERF_THEME=dark`）、`ac035.txt`・新規タブは fg、`caps/AC035.RS`、`long_line.rs`（1・2 行目とも string：A-015） |
| T034 | 同上（E105〜E110） | `/*`・`*/`・`"` の入力と Undo の後の画面が開き直した画面と一致、選択の上の色 |
| T035 | E113・E114、`ulide-perf latency --file s2_1000.rs --samples 100`、`ulide-perf open --runs 20 --file <data>/s3_10mb.rs` と `s3_10mb_syn.txt`、`ulide-perf synmem` | 応答なし 0 回・1 秒以内に色分け・アイドルで pending false と CPU +5 ms 以内、p95 ≤ 16.7 ms、中央値 ≤ 500 ms で .txt と同等、色分けの PWS ≤ 1 MB |
| T036 | E111・E112 | 別名保存 `x.rs` で色分け、`x.txt` でプレーン、上書き保存の前後で画素が同じ |
| T037 | `ulide-perf startup --runs 20`、`ulide-perf idle` | 起動の中央値 ≤ 100 ms、PWS ≤ 30 MB、CPU ≤ 0.1 %、exe の増加（T032）。R-14 の見積もりを実測で直す |
| T038 | `ulide-perf e2e`（全範囲：E01〜E99 の後退確認と E100〜E114）、`cargo test --workspace` | すべて合格。結果を quickstart.md §3 の手順どおりにこのファイルへ記録 |

実行の際に見ること（E2E のコードを書いた側からの申し送り）：
- 画素の判定のしきい値は `crates/perf/src/e2e_syntax.rs` の先頭の定数（ClearType のにじみで外れたら調整する）。
- `ULIDE_PERF_SYNTAX_STEPS=E105,E106` で一部のステップだけを実行できる（前のステップに依存するものはその後ろに並べる）。
- マウスの注入が OS に捨てられる状況（単位 #5 の記録）では、E110（Shift+↓ はキーボード）以外にマウスを使うステップは無いが、別名保存のダイアログの操作は単位 #3 の手順（キーボード）に従う。

## 実アプリでの確認（2026-11-30、利用者が「PC空いた」と指示した後）

開発機（144 Hz、96 DPI。基準機 DEP-001 ではない）、Release ビルド。前面にゲーム・全画面のアプリが無いことを確かめてから入力を注入した。

### E2E

| 範囲 | 結果 |
| -- | -- |
| `e2e --only syntax`（E100〜E114） | 1 回目 13/15（E113・E114 が不合格：E2E の不具合）→ 直した後 **15/15** |
| `e2e`（全範囲 E01〜E114） | 1 回目 102/103（E114：E2E の不具合）→ 直した後 **103/103**（shell 13、edit 15、file 20、tab 20、clip 11、ime 9、syntax 15） |

E2E の不具合と直したこと（`crates/perf/src/e2e_syntax.rs`。IDE のコードは関係なし）：
- **E113**：末尾の行の `//` の 2 桁だけを見ていたため、細い斜線の芯が 18 px しかなく、ClearType のにじみで comment（0x008000）を number（0x098658）と取り違えた（画面の保存で、末尾の行が正しく comment の色であることを目視で確かめた）。行全体（`// xxx…`）の矩形で判定するようにした。合格の値：入力から 80〜109 ms で末尾の表示行が色分け、`WM_NULL` の無応答 0 回。
- **E114**：ハーネスのスレッドが 5 秒眠る（メッセージを取らない）間に、OS が probe の窓を「応答なし」とみなし、IDE の返信（`WM_COPYDATA`、`SMTO_ABORTIFHUNG`）がすぐ打ち切られて probe が 1 回失敗していた。probe を最大 5 秒取り直すようにした（2 回目で 150 ms 以内に答える）。合格の値：5 秒のアイドルで CPU +0.00 ms、`syntax.pending` false。

M-11（行のレイアウトのキャッシュを `(owner, line)` の枠 1 個にした変更）の影響：E105〜E109（入力・Undo の後の色が開き直した画面と一致）、E110（選択の上の色）、E112（上書き保存の前後で画素が同じ）、単位 #2 の編集の E20〜E34 がすべて合格。編集の後に行が描き直されない・色が違うといった古い描画は見られなかった。

### 性能（T035・T037）

```json
{"kind":"latency","file":"s2_1000.rs","samples":100,"p50_ms":1.32,"p95_ms":4.07,"budget_ms":16.7,"pass":true}
{"kind":"open","file_bytes":10000000,"runs":20,"open_ms":{"p50":10.29,"p95":12.07,"max":12.42},"failures":0,"budget_ms":500,"pass":true}
{"kind":"open","file_bytes":10000000,"runs":20,"open_ms":{"p50":9.77,"p95":12.60,"max":12.80},"failures":0,"budget_ms":500,"pass":true}
{"kind":"synmem","rs_delta_mb":1.19,"txt_delta_mb":0.21,"syntax_mb":0.98,"budget_mb":1.0,"pass":true}
{"kind":"synmem","rs_delta_mb":1.19,"txt_delta_mb":0.19,"syntax_mb":1.00,"budget_mb":1.0,"pass":true}
{"kind":"startup","mode":"warm","runs":20,"median_ms":31.01,"p95_ms":90.43,"max_ms":99.17,"failures":0,"budget_ms":100,"pass":null}
{"kind":"idle","pws_max_mb":1.53,"commit_max_mb":2.14,"cpu_avg_pct":0.00,"cpu_core_pct":0.00,"logical_cpus":12,"children":0,"exe_bytes":1124352,"pass":{"pws":true,"cpu":true,"children":true}}
```

（`open` の 1 行目が `s3_10mb.rs`、2 行目が同じバイト列の `s3_10mb_syn.txt`）

| 項目 | 値 | 基準 | 判定 |
| -- | -- | -- | -- |
| SC-001・SC-002（E100〜E110） | 上記 | 色・Undo 後の一致 | 合格 |
| SC-004 入力の遅延（`latency --file s2_1000.rs --samples 100`） | p95 4.07 ms（p50 1.32） | ≤ 16.7 ms | 合格 |
| SC-005 10 MB を開く（`open --runs 20`） | .rs 中央値 10.3 ms ／ .txt 9.8 ms | ≤ 500 ms、.txt と同等 | 合格 |
| SC-006 末尾の色分け（E113） | 80〜109 ms、応答なし 0 回 | ≤ 1 秒 | 合格 |
| E114 アイドル | CPU +0.00 ms ／ 5 秒、pending false | ≤ 5 ms | 合格 |
| SC-007 色分けの PWS（`synmem`） | **0.98 ／ 1.00 MB**（修正前 1.91 MB） | ≤ 1 MB | 合格（余裕なし。下記） |
| SC-008 exe の増加（T032） | 1,076,224 → **1,124,352 バイト（+48,128 B ＝ 47.0 KB）** | ≤ 100 KB | 合格 |
| 起動（`startup --runs 20`、ウォーム） | 中央値 31.0 ms | ≤ 100 ms | 合格（参考：ウォーム） |
| アイドル（`idle`） | PWS 1.53 MB、CPU 0.00% | ≤ 30 MB、≤ 0.1% | 合格 |

SC-007 の不合格と直したこと（IDE の後退。`crates/core/src/syntax.rs`）：
- 1 回目の `synmem` は **1.91 MB で不合格**。`RustCache::start`（行状態 4 バイト／行）を `push` で倍々に伸ばしていたため、最後の確保（262,144 行分 1 MB）に加えて、途中の古い確保（512 KB・256 KB…、合計約 1 MB）がプロセスのヒープに残り PWS に数えられていた。
- 修正：行状態の列が 4,096 行（`RESERVE_EXACT_FROM`）以上で満杯になったら、文書の残りの行数ぶんを `reserve_exact` で一度に確保する（小さな文書・先頭だけ表示する大きな文書では従来どおり何も確保しない）。単体テスト `deep_lex_reserves_exactly_the_remaining_lines` を追加（修正前は確保が行数の約 1.3 倍で失敗する）。
- 修正後 0.98〜1.00 MB。この準備ファイルは 252,885 行（spec の想定「約 20 万行」より 26% 多い）で、行状態そのものが 252,885 × 4 B ＝ 0.96 MB を使うため、余裕はほぼ無い。20 万行なら約 0.77 MB の見込み。予算は変えていない。

### 後退の確認

- `latency --samples 100`（NFR-005）：p95 3.34 ms（合格）。
- `ime --cycles 30`：PWS の増加 0.41 MB（M-11 の修正の後。specs/005-clipboard-ime/e2e-report.md）。
- 単位 #4 SC-002：PO 判断 2026-11-30 の代替の基準で合格（specs/004-tab-management/e2e-report.md）。
- `cargo fmt --all --check` PASS、`cargo clippy --workspace --all-targets -- -D warnings` PASS、`cargo test --workspace` **1,085 件合格・0 件失敗・3 件無視**。


## quality-gate（2026-11-30、実アプリでの確認の後）

判定：**READY WITH UNCHECKED ITEMS**（mark はしていない）

- 関係する教訓：0 件（NO_RELEVANT_LESSONS）。
- fork レビュー：差分が約 4.8 MB・354 ファイル（単位 #1〜#7 と他の文書がどれも未コミット）で `QUALITY_GATE_FORK_ERROR timed out after 480000 ms`。**差分全体のコードレビューは未実施**。この実行で変えたコードは `crates/core/src/syntax.rs`（行状態の確保）と `crates/perf` の 3 ファイル（`e2e_syntax.rs`・`latency.rs`・`main.rs`）だけ。
- compact-check：`cargo fmt --all --check` PASS、`cargo clippy --workspace --all-targets -- -D warnings` PASS。`cargo test --workspace` は 09:58 の実行で 1,085 件合格・0 件失敗。gate の実行中（10:03〜10:06）に別の作業が単位 #7 の UI の配線（`crates/app`・`crates/ui` の検索・置換）を足し、gate の時点の `cargo test --workspace` は `ulide-app` の `controller::tests::edit_menu_enables_undo_redo_and_select_all` が 1 件失敗（編集メニューに「検索(F)」「置換(H)」が増え、テストの期待が古い）。この実行の変更とは関係しない。E2E（103/103）と性能の値は、その変更の前の Release ビルドで測ったもの。
