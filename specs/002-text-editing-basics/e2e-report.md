# E2E・性能の記録：002-text-editing-basics

## 条件

| 項目 | 内容 |
| -- | -- |
| 日時 | 2026-11-28 08:00〜10:30（JST。最終ビルドでの再実行を含む） |
| 機器 | 単位 #1 と同じ開発機（Intel Core i5-12400、12 論理 CPU、RAM 32 GB）、Windows 11 Home ビルド 10.0.26200.9974、144 Hz、表示スケール 100%（96 DPI）、テーマ：ダーク。**基準機 DEP-001 ではない** |
| キーボード | 日本語 IME（レイアウト 0x0411）＋ 101 配列 |
| ビルド | `cargo build --release --workspace`（Rust 1.100.0、fat LTO、codegen-units 1、strip、CRT 静的リンク） |
| 道具 | `target\release\ulide-perf.exe`（SendInput ＋ GDI の画面取り込み ＋ EditorProbe ＋ Desktop Duplication。contracts/perf-cli.md） |
| 注意 | 利用者が同じ PC を使用中の可能性がある状態で測定した |

## 静的検査・単体テスト

| 項目 | 結果 |
| -- | -- |
| `cargo test --workspace` | 395 件合格・0 件失敗（core 53：E01〜E44・B01〜B08・C1〜C8 を表駆動で網羅、ui 110＋結合 65、app 34、platform-win32 52、perf 74、platform 7） |
| `cargo clippy --workspace --all-targets -- -D warnings` | 警告 0 |
| `cargo fmt --all --check` | 差分なし |
| `cargo tree -p ulide-core` | ropey 1.6.1（MIT）、smallvec 1.16.6・str_indices 0.4.4・unicode-segmentation 1.13.3（MIT OR Apache-2.0）だけ |

## E2E（`ulide-perf e2e --exe target\release\ulide.exe`、最終ビルド）

結果：**28/28 合格、終了コード 0**（単位 #1 の E01〜E13 に後退なし）

| ID | 結果 | 判定の内容（抜粋） |
| -- | -- | -- |
| E01〜E13 | PASS | 単位 #1 と同じ（E01 エディタ中央＝`bg`、E08 フォーカス枠 Tree→Editor→Tree、E12 未実装コマンドで画面の変化 0 など） |
| E20 | PASS | 「abc」→ BS → Home → Delete：ハッシュ＝fnv1a("b")、カーソル (1,1)（AC-028） |
| E21 | PASS | 100 行入力 → Ctrl+Home：行数 100、1 行目の背景＝`current_line` |
| E22 | PASS | ↓ → End Home PageDown(→41 行) PageUp Ctrl+End(100,9) Ctrl+Home ↑（AC-029、表示 40 行・ページ 39 行：A-009） |
| E23 | PASS | Shift+↓ ×3：選択 [0,27]、1〜3 行目が `selection`（AC-029） |
| E24 | PASS | 5 行目から 3 行ドラッグ：選択 [39,66]、5〜7 行目が `selection`（FR-008） |
| E25 | PASS | 50 行目：背景＝`current_line`、49 行目＝`bg`、行番号の色＝`line_number_current`／`line_number`（AC-033） |
| E26・E27 | PASS | 自動インデント：空白 4 つ・タブを引き継ぐ（AC-034、A-008） |
| E28 | PASS | Undo ×6 で E26 の前、Redo ×6 で E27 の後に一致（AC-031。操作数は改行ごとに 1：A-028） |
| E29 | PASS | 「が👍🏽👨‍👩‍👧漢字」で → の列が 2,3,4,5,6、カラー絵文字の画素 291（AC-051） |
| E30 | PASS | BackSpace ×5 で行のバイト数が 3,3,18,8,6 ずつ減る（AC-051） |
| E31 | PASS | 本文の左端：99→100 行で +0.00 DIP、999→1,000 行で +8.60 DIP（＝数字 1 桁。ガター幅＝max(3, 桁数)：FR-019、A-028） |
| E32 | PASS | エディタの下 40 DIP で 1 秒保持 → 先頭行 1→33、離した後は 1 秒で変化なし（FR-009） |
| E33 | PASS | ホイール 1 ノッチで先頭行 +3、カーソル不変（FR-012） |
| E34 | PASS | 入力なしの 10 秒間で IDE の CPU 時間 0 µs（FR-033） |

初回の実行（同じ日の先行ビルド）は 13/15：E31 は 899 個の Enter を送った直後に行数を問い合わせたため（入力は失われず IDE が順に処理中だった）、E32 はその処理中に Ctrl+Home の結果を待たずに基準値を取ったため。測定側を「行数・先頭行が揃うまで待つ」に直して以降はすべて合格（A-028）。

## 入力遅延（NFR-005、SC-001。暫定記録：A-001）

`ulide-perf latency --samples 100 --lines 1000`（最終ビルド）

```json
{"kind":"latency","samples":100,"lines":1000,"input_latency_ms":{"p50":1.55,"p95":2.53,"max":4.33},"input_latency_e2e_ms":{"p50":10.85,"p95":17.94},"breakdown_ms":{"send_to_recv_p95":6.40,"done_to_present_p95":10.47},"failures":0,"refresh_hz":144,"dpi":96,"budget_ms":16.7,"pass":true}
```

- 合否（ASM-082 の区間：受信 → 転送完了）p95 **2.53 ms ≤ 16.7 ms：合格**。先行ビルドでも p95 3.01 ms。
- 参考：SendInput → 画面表示（e2e）p95 17.94 ms。うち SendInput → 受信 p95 6.40 ms、転送完了 → 表示 p95 10.47 ms（144 Hz の合成待ち）は OS 側の区間。

## 高 DPI（AC-052、SC-004）

| 測定 | 結果 |
| -- | -- |
| `ulide-perf dpi`（100%） | `{"dpi":96,"awareness_pmv2":true,"monitor_dpi":96,"line_pitch_px":17.00,"expected_px":17,"edge_contrast":1.00,"pass":true}`（基準値を `target/ulide-perf/dpi-baseline.json` に保存） |
| `ulide-perf dpi --simulate 120`（125% 相当） | 合格：行の高さ 16.8 DIP（21 px の格子）、行の間隔 21 px、数字の高さ 10→12 px、状態・推奨矩形・100% への復帰すべて合格 |
| `--simulate 144`（150%） | 合格：17.33 DIP（26 px）、行の間隔 26 px、数字 10→15 px |
| `--simulate 168`（175%） | 合格（全 11 項目） |
| `--simulate 192`（200%） | 合格：17 DIP（34 px）、行の間隔 34 px、数字 10→20 px |

`--simulate` は測定時だけ IDE が受ける `WM_APP + 0x51` で WM_DPICHANGED と同じ処理を IDE の中で呼ばせる（A-032。WM_DPICHANGED 自体は別プロセスから送れない：OS が ERROR_MESSAGE_SYNC_ONLY で拒否することを実測）。判定項目：保持 DPI、行の高さが物理ピクセルの格子に乗る、行の高さ（DIP）がほぼ不変、内容・カーソル・選択・先頭行の保持、推奨矩形へのウィンドウの移動、画面上の行の間隔（px）、96 への復帰（DPI・行の高さ・状態・矩形・行の間隔）。

## 性能の後退がないこと（SC-005、NFR-001〜004）

| NFR | 測定 | 値 | 基準 | 判定 |
| -- | -- | -- | -- | -- |
| NFR-001 起動（コールド） | 未測定 | — | 中央値 ≤ 100 ms | **未測定**（単位 #1 と同じ：管理者権限・RAMMap なし） |
| 起動（ウォーム、参考） | `startup --runs 20` | 中央値 29.5 ms、p95 52.0 ms、最大 55.4 ms、失敗 0/20（単位 #1：中央値 28.4 ms） | （記録のみ） | — |
| NFR-002 アイドル PWS | `idle` | 最大 1.53 MB（コミット 2.14 MB）（単位 #1：1.47 MB） | ≤ 30 MB | 合格 |
| NFR-004 アイドル CPU | `idle` | 0.00%（1 回目の測定は 0.03%＝1 コア比 0.40%：利用者の操作と重なったとみられ、再測定で 0.00%） | ≤ 0.1% | 合格 |
| 子プロセス | `idle` | 0 | 0 | 合格 |
| NFR-003 exe サイズ | `idle` の `exe_bytes` | 666,624 バイト（単位 #1：316,928。+349,696 バイト。R-02 の見込み +0.2〜0.3 MB をやや超える） | ≤ 10,000,000 | 合格 |

```json
{"kind":"startup","mode":"warm","runs":20,"median_ms":29.49,"p95_ms":52.04,"max_ms":55.42,"failures":0,"budget_ms":100,"pass":null}
{"kind":"idle","pws_max_mb":1.53,"commit_max_mb":2.14,"cpu_avg_pct":0.00,"cpu_core_pct":0.00,"logical_cpus":12,"children":0,"exe_bytes":666624,"pass":{"pws":true,"cpu":true,"children":true}}
```

## 未検証（人の操作が要るもの）

| 項目 | 理由・代わりに確かめたこと |
| -- | -- |
| OS の表示スケールを 125〜200% に実際に切り替えた `ulide-perf dpi`、表示中の変更の `dpi --attach`（T063、AC-052） | 表示スケールを変える公開 API が無く、利用者の設定を変えない（A-018）。WM_DPICHANGED の処理全体は `--simulate` で確認済み |
| 日本語 IME の確定文字の入力（quickstart §6、T057） | 利用者の IME 状態を変えるため実施しない。WM_CHAR → `char_input` の経路は SendInput の KEYEVENTF_UNICODE（E20〜E30）で確認 |
| ライトテーマでの配色の目視（T057） | OS のアプリモードを切り替える必要がある。配色トークンは単位 #1 と同じ表（ui の単体テストで描画命令の色を確認） |
| 私用面の文字（U+10FFFD）が □ で描かれること（T045、00_Screen_Common §3.8） | 目視のみの項目。フォールバック（Segoe UI Emoji）は E29 の取り込み画像で確認 |
| コールド起動（NFR-001） | 管理者権限・RAMMap なし（単位 #1 と同じ） |
| 基準機 DEP-001 での測定 | 開発機での値 |

## quality-gate

判定：**NOT READY（同時進行の他単位の変更で止まっている）**。

- fork レビューは差分が約 1.7 MB（単位 #1 と #2 がどちらも未コミット）で 480 秒の時間切れになった。そこで当てはまる教訓 0 件のまま、その場で compact-check を実行した。
- `cargo clippy --workspace --all-targets -D warnings`：PASS。`cargo build --release --workspace`：PASS。
- `cargo fmt --all --check`：FAIL。対象は `crates/core/src/error.rs` のテストと `undo.rs` の `state_id` テスト。
- `cargo test --workspace`：FAIL。`undo::tests::state_id_table` が「position 2 out of range (len 1)」（buffer.rs:598）で止まる。
- 失敗した箇所はどれも 2026-11-28 10:23 以降に別のセッションが単位 #3 として加えたものだった（`error.rs`、`fileio.rs`、`tabs.rs`、`platform-win32/src/{dialogs,paths,error,fs}.rs`、`state_id` まわりの変更）。単位 #2 の担当外なので手を入れていない。
- それより前、単位 #2 だけの状態では fmt・clippy・395 件のテストがすべて通っていた。単位 #3 の変更が落ち着いたら、ゲートを掛け直す必要がある。
- backlog の #2 の Implement 欄は ☐ に戻した。


### 再判定（2026-11-28、単位 #3 の実装セッション）

- 単位 #3 の途中のコードを直した（`undo::tests::state_id_table` の挿入位置の誤り（バッファ長 1 に位置 2）を修正、`cargo fmt`）。
- ワークスペース全体で `cargo fmt --all --check`：PASS、`cargo clippy --workspace --all-targets -- -D warnings`：PASS、`cargo test --workspace`：645 件合格・0 件失敗（単位 #2 の 395 件を含む）、`cargo build --release --workspace`：PASS。
- `ulide-perf e2e`（Release）で E20〜E34 は単位 #3 のコードの上でも 15/15 合格（単位 #3 の e2e-report.md）。
- NOT READY の理由（単位 #3 の壊れた途中のコード）が解消したため、backlog の #2 の Implement 欄を ✅ にした。
