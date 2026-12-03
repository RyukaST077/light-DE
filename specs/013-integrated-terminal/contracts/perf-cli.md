# Contract: 測定ツール（E2E・termperf・termbench・termchild）

対象：`crates/perf`。すべて Release の `target\release\ulide.exe` を起動して測る（憲章「開発フローと品質ゲート」：SendInput・画面の取り込み・プロセスの計測）。基準機（DEP-001）で判定する。

## 1. 試験用の子プログラム：`ulide-perf termchild <mode>`

ターミナルの中で実行される。外部のツール（cargo・git）に依存しない（A-012）。

| mode | 出力・動作 |
| -- | -- |
| `colors` | 16 色（30〜37・90〜97）・背景（40〜47・100〜107）・`38;5;n`・`48;5;n`・`38;2;r;g;b`・`48;2;r;g;b`・太字・下線・反転の見本を各 1 行。最後に `DONE` |
| `progress` | `  0%`〜`100%` を `\r\x1b[K` で 10 回書き換え、最後に改行と `DONE` |
| `unsupported` | `\x1b[?1049h`・`\x1b[?1000h`・`\x1b]0;T\x07`・`\x1b]52;c;dGVzdA==\x07`・`\x1bPq#0\x1b\\` 、元に戻す `[?1049l[?1000l` の後に `OK`（実装の注記：代替画面は ConPTY 自身が扱い、戻すと元の画面を描き直すので、`OK` は戻した後に出す） |
| `wide` | `aあb漢c` と、全角 40 文字の行、絵文字を含む行 |
| `seq <n>` | `1`〜`n` を 1 行ずつ |
| `flood <bytes>` | 120 桁の色付きの行（6 色の切り替え）を合計 `bytes` まで。最後の行は `END <bytes>` |
| `ignore-close` | `SetConsoleCtrlHandler` で閉じる合図を無視し、`READY` を出して 120 秒眠る |
| `echo-ready` | `READY` を出して標準入力を 1 行ずつエコー（遅延の測定の対照） |

## 2. E2E：`ulide-perf e2e --only terminal`（E243〜E264）

判定は画素（画面の取り込み）、probe の `TerminalProbe`（行のハッシュ・状態・カーソル）、プロセスの一覧（`CreateToolhelp32Snapshot`。IDE の子孫を数える）。

| ID | 手順 | 合格の条件 | spec |
| -- | -- | -- | -- |
| E243 | 起動して 2 秒 | パネル非表示、IDE の子プロセス 0、スレッド数が単位 #16 の起動と同じ | US1-1、SC-009 |
| E244 | Ctrl+Shift+T | 2 秒以内に state=running、見出しの位置の画素が chrome_bg・「ターミナル — cmd.exe」の行のハッシュ一致、プロンプトの行がある、子に cmd.exe 1 つ、フォーカス枠がターミナル | US1-2・5 |
| E245 | ワークスペースなしで `cd` Enter | 出力の行のハッシュ＝ホームフォルダのパス | AC-063 後半 |
| E246 | 一時フォルダをワークスペースとして開き、閉じた状態から開いて `cd` | 出力＝ワークスペースのパス | AC-063 前半 |
| E247 | `echo hello` | `hello` の行と新しいプロンプト | US1-4 |
| E248 | `termchild colors` | 見本の各セルの画素の色が期待（16 色は term_ansi、256・RGB は指定）、下線の画素、反転の背景 | US2-1、AC-066 |
| E249 | `termchild progress` | 最後の行が `100%`、`0%`〜`90%` の行が残っていない | US2-2、AC-066 |
| E250 | クリップボードに `keep` を置き `termchild unsupported` | 表示は `OK` の行だけ（制御の文字が表示されない）、クリップボードは `keep` のまま、ウィンドウのタイトルが変わらない | US2-3、AC-067、SC-015 |
| E251 | `termchild wide` | 全角の後の半角の開始の x が `col × cell_w`（±1 px）、カーソルの桁が期待どおり | US2-4、FR-012 |
| E252 | `termchild seq 15000` | スクロールバック 10,000、Shift+PageUp を繰り返して先頭 → 先頭の行のハッシュ＝最古の行（`15000 −（10,000 ＋ 表示の中の 15000 の行の位置）`。実装の注記：スクロールバックは画面の行と別に数える：GR05）、ホイールでも同じ。新しい出力で表示位置が動かない | US4-1・2、AC-070 |
| E253 | `echo abc def` の出力の `abc def` をドラッグで選択 → Ctrl+Shift+C | クリップボード＝`abc def`。ダブルクリックで `abc` | US4-3・4、AC-069 前半 |
| E254 | クリップボードに `echo test` → Ctrl+Shift+V → Enter | `test` の行 | US4-5、AC-069 後半 |
| E255 | ウィンドウの幅を変えて `mode con` | 表示される桁数 ＝ probe の cols ＝ floor(本体の幅 ÷ セル幅) | US5-1、AC-068 |
| E256 | Ctrl+@（メニューの［表示］→［ターミナル］）で隠す → 表示 | シェルの PID が同じ、表示は最新 | US1-6、S-22 |
| E257 | IME をオン（`WM_APP+0x52`）、`echo ` の後に「あ」を確定 → Enter | 変換中は下線つきでカーソルの位置に表示、確定後の出力に `あ` | US9-1・2 |
| E258 | `exit` | 1 秒以内に state=exited、見出しの「[終了済み]」、最終行のハッシュ＝I-301（コード 0）、出力が残る。エディタで入力して Ctrl+S が成功 | US6-1、AC-073 (1)、SC-012 |
| E259 | 開き直して、シェルを `TerminateProcess` | 1 秒以内に exited（コード 1）、エディタの入力が反映 | US6-2、AC-073 (2) |
| E260 | ［ターミナル］→［ターミナルを開く］ | 新しい PID、古い出力が無い | US6-4、S-26 |
| E261 | (a) 何もしないターミナルを［閉じる］ → 確認なし、子 0（4 秒後）。(b) `ping -n 60 127.0.0.1` 中に［閉じる］→ C-009 の画面 → キャンセル → ping が動いている → もう一度［閉じる］→［閉じる(C)］ | (b) 4 秒後にシェル・ping が 0、操作から UI が戻るまで ≤ 50 ms（probe の応答） | US7-1〜3、AC-071、SC-011 |
| E262 | `WM_APP+0x55`（wParam 1）→ Ctrl+Shift+T | E-301 の画面、パネル非表示、子 0、ターミナルのスレッド 0、OK の後エディタで入力できる。もう一度 Ctrl+Shift+T で正常に起動 | US8、AC-072 |
| E263 | `ping -n 60 127.0.0.1` 中に Ctrl+C、F6 | ping が止まりプロンプトに戻る、F6 でフォーカスがエディタへ移り F6 の文字列はシェルへ行かない | US4-9、US9-4 |
| E264 | `termchild ignore-close` 中に IDE を閉じる（Alt+F4） | 確定から 4 秒後に IDE・cmd.exe・termchild・conhost のいずれも無い | US7-4、AC-007、SC-011 |

- 既存の E04・E05（メニューからのターミナルの開閉）は、本体に案内文ではなくプロンプトが出ることに合わせて期待を直す（見出しとフォーカス枠の判定は同じ）。E05 の後にシェルが残らないことは E243〜E264 の後片付けで確かめる。
- 次の単位の E2E は **E265** から。

## 3. `ulide-perf termperf [--warm none|other] [--runs N]`（TM1〜TM10）

| ID | 測り方 | 合格 | spec |
| -- | -- | -- | -- |
| TM1 エコー | プロンプト（`echo-ready` の後）で 1 文字ずつ 100 回 SendInput（間隔 150 ms）。区間 A＝WM_KEYDOWN の受信（`PerfMark`）→ エコーを含む行を描いた画面の転送完了（probe の `last_paint_qpc` が出力の受信の後）。区間 B＝出力の受信（`last_output_qpc`）→ 転送完了 | `--warm other` で A の p95 ≤ 50 ms、B の p95 ≤ 16.7 ms。`--warm none` の値も記録 | SC-002、A-009 |
| TM2 H2 | ターミナルで `for /L %i in (1,1,100000) do @echo %i` の間にエディタで 100 回の文字入力（M-037 の H2） | 「応答なし」0（`IsHungAppWindow`・`SendMessageTimeout` 1 秒）、入力 p95 ≤ 100 ms、3 回とも | SC-003、NFR-009 |
| TM3 大量 | `termchild flood 10000000`、`type` で 10 MB のテキスト、`dir /s` を一時フォルダ（10,000 項目）で | 各回 応答なし 0、終了後 1 秒以内に最終行のハッシュ一致、`paints ≤ 出力の時間 / 16 ms + 2` | SC-004 |
| TM4 S4 | 起動 → 10 秒 → 60 秒の PWS の最大 → Ctrl+Shift+T → プロンプト → 10 秒 → 60 秒の最大 | 差 ≤ 10 MB（目安 2 MB）。シェル・conhost のメモリを記録 | SC-006、NFR-008 |
| TM5 アイドル | TM4 の後の 60 秒 | IDE の CPU ≤ 0.1%、`paints`・`notifies`・`frame_timer_fires` の増加 0、IDE のタイマーの発火 0 | SC-008 |
| TM6 スクロールバック | `termchild flood` で 10,000 行（120 桁・色付き）→ 10 秒後の PWS − プロンプトだけの PWS。1 文字ごとの色の版も。閉じた 10 秒後の PWS | 色付き ≤ 3 MB、1 文字ごと ≤ 12 MB、閉じた後 ≤ 開く前 + 0.5 MB | SC-007 |
| TM7 強制終了の繰り返し | 起動 → プロンプト → `TerminateProcess` → exited を待つ → エディタに 1 文字 を 100 回。同じ起動で先に、対照として「エディタに 1 文字」だけを 100 回 | IDE の異常終了 0、毎回の入力の反映、ターミナルの分の増加（全体の 100 回目 − 1 回目 から対照の増加を引いた値）≤ 1 MB | SC-010、AC-095 |
| TM8 残存 | 閉じる（`ping` 中）・IDE の終了（`ignore-close` 中）・IDE の強制終了（`TerminateProcess(ulide)`、`ping` 中） | それぞれ 4 秒後に子孫・conhost 0 | SC-011 |
| TM9 起動・アイドルの後退 | `startup --runs 20`（コールド）と `idle` を単位 #16 のビルド（`target/unit12-baseline`）と同じ時間帯に交互に | 起動 +1 ms 以内かつ ≤ 100、PWS +0.2 MB 以内、CPU ≤ 0.1%、スレッド数が同じ | SC-009 |
| TM10 入力の後退 | `latency --samples 100`（`--warm` なし。注記）をターミナル未起動と、プロンプトで待機中（パネルを表示したまま Shift+F6 でエディタへ戻す）の 2 条件で、前のビルドと交互に 2 回ずつ | p95 の差（2 回の平均）≤ 1.0 ms、どちらも ≤ 16.7、画面に出なかった標本 0 | SC-014 |

出力：`{"kind":"termperf","echo_p95_ms":..,"echo_ide_p95_ms":..,"echo_p95_cold_ms":..,"h2_input_p95_ms":..,"h2_hangs":0,"flood_hangs":0,"flood_paints":..,"flood_paint_cap":..,"s4_delta_mb":..,"shell_mem_mb":..,"idle_cpu_pct":..,"idle_paints":0,"idle_timer_fires":0,"sb_color_mb":..,"sb_worst_mb":..,"after_close_delta_mb":..,"kill100_crashes":0,"kill100_missed":0,"kill100_pws_growth_mb":..,"kill100_editor_control_mb":..,"kill100_terminal_mb":..,"orphans":0,"input_p95_ms":..,"input_p95_term_ms":..,"input_p95_base_ms":..,"pass":..}`。ターミナルの入出力の文字列は出さない（SC-015）。

## 4. `ulide-perf termbench [--bytes 10000000] [--runs 20]`

`termchild flood` と同じ生成器のバイト列（10 MB）を `ulide_term::Model::feed` に 16 KiB ずつ流し込む（画面なし）。合格：中央値 ≤ 500 ms（SC-005）。

## 5. 実行ファイル

`idle` の出力の `exe_bytes` を単位 #16 のビルドと比べる。合格：増加 ≤ 204,800 バイト、合計 ≤ 10 MB（SC-013）。`cargo tree -p ulide-app -e normal` で新しい crate が `ulide-term`・`vte`・`arrayvec`・`memchr`・`unicode-width` だけ。ライセンスは `cargo metadata` の `license` で許可の範囲（原則 II）を確かめ、判定の記録（`docs/decisions/`）に書く（`cargo-deny` の設定は単位 #15 が入れる。それまでは手で確かめる）。

- TM7 の対照（2026-12-03、T043 の測定で追加）：行末に 1 文字ずつ足すエディタの入力だけで、ターミナルと関係なく IDE の PWS が 100 文字で約 0.9 MB 増える
  （単位 #12 より前のビルド `target/unit12-baseline/ulide.exe` でも同じ増え方。ターミナルの起動・強制終了だけの 100 回は 30 回目以降で横ばい）。
  SC-010 の目的（シェルの起動・強制終了の繰り返しで IDE のメモリが増え続けない）を測るため、同じ起動で対照を測って差し引く。
  エディタ側の増加は backlog の調査項目に記録した。
- TM6 の「開く前の値」（2026-12-03、T043 の測定で追加）：閉じるのに使う［ターミナル］メニューを先に 1 回開いて閉じてから測る。
  メニューの初回の表示はターミナルと関係なく約 0.3 MB を残す（メニューを温めない場合、シェルを起動してプロンプトで閉じるだけで +0.39 MB、
  温めると +0.09 MB）。
- TM10 の条件（2026-12-03、T043 の測定で追加）：エディタの文字入力は単位 #16 の判断（同じ時間帯の A/B で判定し `--warm` を付けない）に合わせる。
  F6 はターミナルの次（ツリー）へ進むので、エディタへ戻すのは Shift+F6。パネルが開くとエディタの高さが縮み 500 行目のカーソルがパネルの下に隠れるので、
  ← End で見える位置へ動かしてから監視領域を決める（`latency::run_before` の準備の処理）。画面に出なかった標本があれば測定を無効にする。
