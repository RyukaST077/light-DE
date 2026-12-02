# Contract: ulide-perf への追加（編集の E2E・入力遅延・DPI）

単位 #1 の `specs/001-app-shell-skeleton/contracts/perf-cli.md`（`startup`／`idle`／`e2e`）に追加する。共通の約束（Release exe、1 行 JSON を標準出力、終了コード 0／1／2、測定中は触らない）は同じ。

## 1. `ulide-perf e2e`（ステップの追加）

単位 #1 の E01〜E13 の後に、IDE を **起動し直して** 次を行う（E13 で終了しているため）。内容の入力は `SendInput` の `KEYEVENTF_UNICODE`（1 回の呼び出しで最大 64 文字分）で送る（A-001）。各ステップの後は 200 ms 待ち、`probe`（§3）と画面の取り込みで判定する。

| ステップ | 操作 | 判定 | 対応 |
| -- | -- | -- | -- |
| E20 | （エディタにフォーカスが無ければ F6 で移す：ASSUMPTION A-028）「abc」→ BackSpace → Home → Delete | probe：内容のハッシュ＝`fnv1a("b")`、カーソル (1,1)。画面：本文の左端付近に文字の画素がある | AC-028 |
| E21 | Ctrl+A → Delete → 100 行（`line 001`〜`line 100`、各行末で Enter。最終行は Enter なし）を入力 → Ctrl+Home | probe：行数 100、カーソル (1,1)。画面：行番号の欄に文字の画素、1 行目の背景が `current_line` | 準備、AC-033 の前提 |
| E22 | ↓ ／ → ／ End ／ Home ／ PageDown ／ PageUp ／ Ctrl+End ／ Ctrl+Home ／ ↑ を順に 1 回ずつ | 各キーの後の probe のカーソルが期待値（例：PageDown → (1 + 表示行数 − 1, ..)、Ctrl+End → (100, 9)） | AC-029 |
| E23 | Ctrl+Home → Shift+↓ ×3 | probe：選択 1 行目先頭〜4 行目先頭。画面：1〜3 行目の本文の背景が `selection` | AC-029 |
| E24 | 5 行目の本文をクリック → 3 行分下までドラッグ（押下・移動・離し） | probe：選択が 5 行目〜8 行目の同じ x の位置。画面：5〜7 行目に `selection` | AC-029、FR-008 |
| E25 | Ctrl+G 相当は無いため、Ctrl+Home → ↓ ×49 | probe：カーソル (50,1)、先頭行は 50 行目が見える位置。画面：50 行目の行の背景が `current_line`、他の行が `bg`。50 行目の行番号の画素の色が `line_number_current`、49 行目は `line_number` | AC-033 |
| E26 | Ctrl+End → Enter → 「    foo」→ Enter | probe：最終行の先頭 4 バイトが空白（行の内容のハッシュで判定：probe の `line_hash`） | AC-034 |
| E27 | Enter（空行）→ Tab →「bar」→ Enter | 新しい行の先頭がタブ 1 つ（自動インデントで引き継いだ空白の後にタブがある形も合格：A-008、ASSUMPTION A-028） | AC-034 |
| E28 | Ctrl+Z ×6 → Ctrl+Y ×6（E26・E27 の直後、各操作の間に 1.2 秒。6＝E26・E27 の操作数で、改行ごとに 1 操作：M-07。実装は目標のハッシュに戻るまで最大 8 回押し、押した回数だけ Redo する） | 6 回の Undo の後のハッシュが E26 の前と一致、Redo 6 回の後が E27 の後と一致（ASSUMPTION A-028） | AC-031 |
| E29 | 内容を消してから（ASSUMPTION A-028）1 行目に「が（か＋U+3099）👍🏽👨‍👩‍👧漢字」を入力（サロゲートペアは 2 単位で送る）→ Home → → ×5 | 各 → の後の probe の列が 2,3,4,5,6 と 1 ずつ増える。画面：絵文字の位置に `fg`・`bg` 以外の色の画素がある（カラー絵文字） | AC-051 |
| E30 | End → BackSpace ×5 | 各 BackSpace の後で、行のバイト数が 3,3,18,8,6 の順に減る（字・漢・👨‍👩‍👧・👍🏽・が） | AC-051 |
| E31 | 行番号が 999 行 → 1,000 行になる直前・直後のガターの幅（Ctrl+A → Delete → 999 行入力 → 本文の左端の x を記録 → Enter）。99 → 100 行の移動量も記録する（ガターは max(3, 桁数) なので 100 行では動かない）。入力の処理が溜まっているので、各判定の前に処理の完了を待つ | 1,000 行目ができた後、本文の左端が 1 桁分（`digit_w`）右へ移る（ASSUMPTION A-028） | US4-5、FR-019 |
| E32 | （溜まった入力の処理を待ってから：ASSUMPTION A-028）本文をドラッグしてエディタの下端より 40 DIP 外まで移動し、1 秒保持してから離す | probe：先頭行が増えている（自動スクロール）。離した 1 秒後に先頭行が変わらない（タイマーが止まった） | FR-009 |
| E33 | ホイールを下へ 1 ノッチ | probe：先頭行が `wheel_scroll_lines` だけ増え、カーソルは変わらない | FR-012 |
| E34 | 文字を入力しない 10 秒間 | IDE の CPU 時間の増加 0（タイマーが動いていない） | FR-033 |

出力は単位 #1 と同じ形式（`steps` に E20〜E34 を追加）。`--only edit` で E20〜E34 だけ、`--only shell` で E01〜E13 だけを実行する。単位 #1 の `ulide-perf idle` の出力に `exe_bytes`（exe のバイト数：NFR-003）を加える（ASSUMPTION A-029）。

## 2. `ulide-perf latency [--samples 100] [--lines 1000] [--exe <path>]`

`prototype/phase0/src/bin/latency.rs` と M-037 の M-05 の手順。

1. 名前付きイベントを作り、`ULIDE_PERF_READY` と `ULIDE_PERF_INPUT_LOG=<一時ファイル>` を付けて IDE を起動し、READY を待つ。
2. `--lines` 行（`fn f0001() { let x = 1; }` 形式、約 30 文字）をキー入力で作り、`Ctrl+Home` → 500 行目の行末へ移動（`↓` ×499 → End）。2 秒待つ。
3. Desktop Duplication を作り、キャレットの行の矩形（ガターの右端からエディタの右端まで、行の高さ）を監視する。
4. 標本：QPC `t0` → `SendInput`（'a' の押下・離し）→ 監視領域が変わった最初のフレームの `LastPresentTime` を `t1`。次の標本は BackSpace。間隔 200 ms ＋ 0〜16 ms の乱数。1,000 ms 以内に変化が無ければ失敗 1 回。
5. IDE に `WM_CLOSE` → 入力ログ（`{"qpc_freq":..,"samples":[[recv,done],...]}`）を読み、内容の作成中の記録を除いた後ろから `--samples` 個を標本と対応付ける。数が合わなければ終了コード 2。
6. 出力：`{"kind":"latency","samples":100,"lines":1000,"input_latency_ms":{"p50":..,"p95":..,"max":..},"input_latency_e2e_ms":{"p50":..,"p95":..},"breakdown_ms":{"send_to_recv_p95":..,"done_to_present_p95":..},"failures":k,"refresh_hz":..,"dpi":..,"budget_ms":16.7,"pass":true|false}`
   - 合否は `input_latency_ms.p95 ≤ 16.7`（ASM-082、ASM-067）。p95 は最近傍順位法（単位 #1 と同じ）。
   - この単位の値は暫定記録（A-001）。正式な AC-090（S2：ワークスペースと 1,000 行の .rs ファイルを開いた状態）は単位 #3／#15 で同じコマンドに `--open` を足して測る。

## 3. `EditorProbe`（IDE ⇔ perf の測定用の外部契約。`ULIDE_PERF_READY` があるときだけ有効）

| 項目 | 内容 |
| -- | -- |
| 登録 | IDE は起動時、`ULIDE_PERF_READY` があればウィンドウのプロパティ `ULIDE.EditorProbe` に `1` を付ける（無ければ何もしない） |
| 要求 | perf → IDE：`SendMessageTimeoutW(hwnd, WM_APP + 0x50, wParam = perf のメッセージ専用ウィンドウの HWND, lParam = 行番号（1 始まり。0 なら行の情報なし）, SMTO_ABORTIFHUNG, 1000 ms)` |
| 応答 | IDE → perf：`SendMessageTimeoutW(SMTO_ABORTIFHUNG, 1000 ms)` による `WM_COPYDATA`（測定側が止まっても IDE が止まらない：ASSUMPTION A-029。`dwData = 0x554C4944`）で次の UTF-8 JSON 1 行を送る。`{"hash":"<16 桁の 16 進>","len":<バイト>,"lines":<行数>,"line":<カーソルの行 1 始まり>,"col":<列 1 始まり>,"sel":[<from>,<to>],"top":<先頭行 1 始まり>,"dpi":<dpi>,"line_len":<lParam の行のバイト数>,"line_hash":"<lParam の行の FNV-1a>","text_left":<本文の左端 DIP>,"text_top":<本文の上端 DIP>,"line_h":<行の高さ DIP>}`（最後の 3 項目は E2E のクリック位置・画素の判定用：ASSUMPTION A-021） |
| 守ること | 内容の文字列そのものは送らない（原則 V）。変数が無いとき `WM_APP + 0x50` は無視する。応答の作成で内容全体のハッシュを計算する（測定時だけ。入力経路ではない） |

- 設計書への反映：M-037 §3 の環境変数の表と M-021 §4.3 のメッセージの表に `ULIDE.EditorProbe`／`WM_APP + 0x50` を追記する（原則 VI。タスクに含める）（ASSUMPTION A-017）。
- `ulide-perf dpi --simulate <dpi>`：`WM_APP + 0x51`（測定時だけ IDE が受ける）で WM_DPICHANGED の処理を IDE の中で呼ばせ、DPI の保持・行の高さの物理ピクセル格子・行の間隔（px）・内容／カーソル／先頭行の保持・推奨矩形・100% への復帰を判定する。出力 `{"kind":"dpi_sim","dpi":..,"pass":..,"checks":{..},"notes":[..]}`。実際の表示スケールの切り替え（§4）の代わりではなく補助（ASSUMPTION A-032）。

## 4. `ulide-perf dpi [--attach] [--exe <path>]`

| 手順 | 内容 |
| -- | -- |
| 1 | `--attach` なら起動中の IDE（クラス `ULIDE.Main`）を使う。無ければ起動して READY を待ち、「line 1」〜「line 30」をキー入力で作る |
| 2 | `GetDpiForWindow(hwnd)`、`GetWindowDpiAwarenessContext(hwnd)` が `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` と同じ認識か（`AreDpiAwarenessContextsEqual`）、モニターの DPI（`GetDpiForMonitor(MDT_EFFECTIVE_DPI)`）と一致するか |
| 3 | probe の `top`／`dpi` と、行番号の欄の「1」「2」…の文字の上端の y を画面の取り込みから求め、行の間隔（物理ピクセル）を出す。期待値＝`round(line_h_100 × dpi / 96)`（`line_h_100` は 100% のときの行の高さ。初回の 100% の測定値を `target/ulide-perf/dpi-baseline.json` に保存して使う）±1 |
| 4 | ぼやけの判定：行番号の「1」の縦線の列で、`fg` 系の画素と背景の画素の輝度差の最大が 100% のときの 80% 以上（ビットマップ拡大では輪郭がなめらかになり差が小さくなる） |
| 5 | 出力：`{"kind":"dpi","dpi":..,"scale_pct":..,"awareness_pmv2":true,"line_pitch_px":..,"expected_px":..,"edge_contrast":..,"pass":..}` |

- 表示スケールの切り替えは人が行う（A-006、A-018）。quickstart の手順で 100・125・150・175・200% ごとに実行し、表示中の変更（US6-2）は `--attach` で確かめる。
