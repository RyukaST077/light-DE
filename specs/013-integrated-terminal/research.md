# Research: ターミナル（単位 #12）

Phase 0 の調査の結果。情報源は設計書（spec の Source Documents）、`prototype/phase0`（第 5 回）、既存のコード、ConPTY・vte・unicode-width・DirectWrite の調査（2026-12-01。出典は各項）。

---

## R-01 スレッドの持ち方：読み取りと制御の 2 本、どちらも platform-win32 が持つ

- **Decision**: ターミナルが開いている間だけ、platform-win32 の中に 2 本のスレッドを作る。
  - **読み取りスレッド**（`ulide-pty-read`、スタック 64 KiB）：出力パイプを 64 KiB ずつ同期の `ReadFile` で読み、受け取ったバイト列を `PtySink::output` に渡す。`ReadFile` の失敗・0 バイトで終わる。
  - **制御スレッド**（`ulide-pty-ctl`、スタック 64 KiB）：起動（シェルのパスの解決・パイプ・疑似コンソール・プロセス・ジョブ）を行い、その後は `WaitForMultipleObjects([入力の合図, シェルのプロセス, 閉じる合図])` で待つ。入力の書き込み・大きさの変更のまとめ（R-06）・シェルの終了の検知・閉じる手順（R-04）をこのスレッドで行う。
  - `term` crate はスレッドを持たない。`PtySink` の実装（`TermSink`）がモデルを更新して UI を起こす（R-03）。
- **Rationale**:
  - 読み取りは ConPTY の仕組み上ブロックする `ReadFile` しかない（匿名パイプは重ねた I/O ができない）。専用のスレッドが要る（ADR-005、IF-001 §2）。
  - 入力の書き込みは、シェルが入力を読まないと匿名パイプ（既定 4 KiB）が詰まり `WriteFile` が戻らない（microsoft/terminal #17384）。UI スレッドで書けないので別のスレッドが要る（FR-008）。
  - シェルが自ら終わっても、疑似コンソールのハンドルを持っている間は出力パイプに EOF が来ない（24H2 より前は常に。24H2 でも `ReleasePseudoConsole` を呼ばない限り同じ：conpty-oxide の pitfalls、MS docs `ReleasePseudoConsole`）。終了はプロセスのハンドルで待つしかない。書き込みのスレッドが `WaitForMultipleObjects` でプロセスのハンドルも待てば、3 本目のスレッド（node-pty 方式）もスレッドプールの待機（Alacritty の `RegisterWaitForSingleObject`：プールのスレッドがプロセスに残る）も要らない。
  - スレッドと ConPTY の手順（閉じる順序・ハンドルの寿命）を 1 か所にまとめると、`term` は OS なしで表駆動テストできる（原則 IV）。M-019 は読み取りスレッドを `term` に置いていたが、ConPTY の癖（EOF が来ない、Close の順序）と切り離せないので platform-win32 に移す（設計書の差分：plan §設計書との差分）。
  - 待機中は 2 本とも OS の待ちで止まっていて CPU 0（CON-004）。ターミナルを開くまでスレッドは 0（CON-005・006）。
- **Alternatives considered**:
  - スレッド 3 本（読み取り・書き込み・終了の待機）：1 本多い。
  - `RegisterWaitForSingleObject`：自前のスレッドは増えないが、OS のスレッドプールの待機スレッド・作業スレッドがプロセスに作られ、ターミナルを閉じた後も残りうる（CON-006 と相性が悪い）。
  - `ReleasePseudoConsole`（26100 以降）で EOF を来させる：シェルの孫プロセスが残ると EOF が来ず、シェルの終了を 1 秒以内に示せない（FR-029）。古い版では使えない。
  - 起動を `Workers` の `Lane::Io` で行う：50 MB の読み込み中は起動が待たされる。制御スレッドで起動すれば Io を使わない（シェルのパスの解決のファイルの存在確認も UI の外：原則 III）。

## R-02 起動の手順と標準ハンドル

- **Decision**: IF-001 §3.1 の手順に、Phase 0 の発見（`STARTUPINFOEX` に `STARTF_USESTDHANDLES` と空の標準ハンドルを明示）を加える。パイプの大きさは `CreatePipe` の既定（0）。疑似コンソールのフラグは 0（`PSEUDOCONSOLE_INHERIT_CURSOR` は使わない）。ジョブはウィンドウに 1 つで、最初の起動のときに制御スレッドが作り、プロセスの終了まで持つ（`OnceLock`）。
- **Rationale**: Phase 0 第 5 回：指定しないと IDE がコンソール・パイプから起動されたときシェルの出力がそちらへ漏れた（FR-006）。`INHERIT_CURSOR` はカーソル位置の問い合わせに答えないと Close・入力が止まる（MS docs）。疑似コンソールの補助プロセス（conhost）は IDE の子で、シェルを入れたジョブには入らない（ジョブ内のプロセス数＝シェル＋子孫：BRL-015 1 のまま）。IDE の終了でジョブのハンドルが閉じれば `KILL_ON_JOB_CLOSE` でシェル側が、IDE のプロセスの終了で conhost が終わる。
- **Alternatives considered**: パイプを 64 KiB にする（貼り付けの詰まりは減るが、FR-008 は書き込みのスレッドで満たしている。既定で足りる）。

## R-03 出力の知らせのまとめ（アイドル 0・UI の待ち行列に 1 つまで・16 ms に 1 回まで）

- **Decision**:
  - `TermSink::output` は、モデルのロックを 16 KiB ずつ取って解釈する（FR-022）。変化があれば `dirty` を立て、知らせの状態（`AtomicU8`：`Idle`／`Posted`／`Held`）が `Idle` のときだけ `Posted` にして `UiWaker::wake()`（既存の `WM_APP_NOTIFY`）を 1 回呼ぶ。`Posted`・`Held` の間は起こさない（UI の待ち行列に溜まらない）。
  - UI は `notified` で `Posted` を見たら `Held` にして、パネルが表示中なら変化のあった行を無効化する。前回のターミナルの描き直しから 16 ms 未満なら、無効化の代わりに残りの時間で一回限りのタイマー（ID 6 `TERMINAL_FRAME_TIMER`）を張る。
  - ターミナルを描き終えたら `Idle` に戻し、その間に新しい変化（`dirty`）があれば同じ処理をすぐ繰り返す（自分で起こす）。
  - パネルが非表示なら `Held` のまま（読み取り側は起こさない）。表示したときにターミナル全体を無効化して `Idle` に戻す。
  - 終了・起動の結果・閉じた結果は別のイベント（`TermEvent`）として `mpsc` に積み、常に `wake()` する（数は 1 セッションで数個）。
- **Rationale**: 03 §6.2「前回の描画以降に変更ありの時だけ送り、約 16 ms に 1 回以下にまとめる。止まれば止まる」と CON-004 を満たす。知らせの数が出力の量に比例しない（10 MB の出力でも UI の起床は描き直しの回数＋数回）。`WM_PAINT` は入力より優先度が低いので、大量の出力の間もキー入力が先に処理される（NFR-009）。タイマーは出力が続いて間隔が詰まったときだけの一回限りで、止まれば無い。
- **Alternatives considered**: 16 ms の定期タイマー（アイドルでも動く）。読み取り側で 16 ms 待つ（`ReadFile` で止まっている間は待てない。制御スレッドへ合図して時間を測らせる案は、書き込みが詰まると描画も止まる）。間隔の制限なし（見えない描き直しで UI の CPU を使う：1 回 2〜4 ms × 数百回／秒）。

## R-04 閉じる・終了の順序（3 秒・強制終了・UI を止めない）

- **Decision**: `PtyControl::close()` は合図を送るだけで戻る（UI は待たない）。制御スレッドが次を行う。
  1. `ClosePseudoConsole`（シェルへ `CTRL_CLOSE_EVENT`）。読み取りスレッドは出力を最後まで読み続ける（Close が出力の読み切りを待つ版でも詰まらない）。
  2. シェルのプロセスを最大 3,000 ms 待つ（BRL-015 2）。
  3. 時間切れなら `TerminateJobObject(job, 1)`、`ForceKilled` とする。
  4. 読み取りスレッドの終了を待ち（Close の後は出力パイプが閉じて `ReadFile` が失敗する）、パイプ・プロセスのハンドルを閉じ、`PtySink::ended(PtyEnd)` を呼んで終わる。
  - シェルが自ら終わったとき（プロセスのハンドルが合図）：終了コードを取り、`ClosePseudoConsole` を呼んで読み取りスレッドに EOF を届け、同じく片付けて `ended(Exited(code))`。
  - UI は `TermEvent::Ended` を受け取ってから `join`（その時点でスレッドは終わっているので待たない）。
  - IDE の終了（単位 #14 が確認を足すまで）：ウィンドウを閉じるときに `close()` を呼び、メッセージループの後で `wait(3_500 ms)`（ウィンドウは非表示）。戻らなければそのままプロセスを終える（ジョブのハンドルが閉じて OS が終了させる：M-001 §4.x、S-41）。
- **Rationale**: 24H2（26100）以降は `ClosePseudoConsole` がすぐ戻る（MS docs）。それより前の版では出力を読み切るまで戻らないので、読み取りスレッド以外から呼び、読み取りを止めない（microsoft/terminal discussion #17716）。Windows 11 の現行のサービス対象（2026-12 時点）は 24H2 以降なので、3 秒の上限はこの順序で守れる。古い版で Close が戻らない場合も、IDE の終了ではジョブのハンドルの解放で必ず終わる（BRL-015 3）。
- **Alternatives considered**: 入力パイプを先に閉じる（クライアントが 0xC000013A で終わる：conpty-oxide）。出力パイプのハンドルを読み取り中に閉じる（同期 `ReadFile` 中のハンドルを閉じるのは危険）。UI で 3 秒待つ（FR-032 違反）。

## R-05 実行中の判定とプログラム名

- **Decision**: `PtyControl::process_count()` は `QueryInformationJobObject(JobObjectBasicProcessIdList)`（64 件分の固定の配列、足りなければ 1 回だけ広げる）を UI スレッドで呼ぶ（数 µs、ディスク I/O ではない）。失敗は `None` → 実行中とみなす（Edge Cases）。`child_names(3)` はシェル以外の PID の `QueryFullProcessImageNameW` のファイル名（SCR-014 の表示のときだけ）。定期的な確認・ジョブの完了ポートの待ち受けはしない（A-015）。
- **Rationale**: BRL-015 1・ASM-049・M-026 §4.4 のとおり。閉じる操作のときだけ呼ぶので費用は無視できる。
- **Alternatives considered**: 制御スレッドで判定（結果を待つ UI の往復が要る）。

## R-06 大きさの変更のまとめ（50 ms）

- **Decision**: UI は桁数・行数が変わるたびにモデル（グリッド）を直ちに合わせ（描画が崩れない）、`PtyControl::resize(cols, rows)` で値を制御スレッドへ渡す。制御スレッドは最後の値を覚え、`WaitForMultipleObjects` の待ち時間を「最後の変更から 50 ms」にして、時間切れで 1 回だけ `ResizePseudoConsole` を呼ぶ。保留が無ければ待ち時間は `INFINITE`。起動前に来た値は起動に使う。
- **Rationale**: IF-001 §3.3。ConPTY は大きさの変更のたびに画面を出力し直す（conpty-oxide、wezterm #1265）ので、ドラッグ中に連続で送ると出力の嵐になる。UI のタイマー ID を使わず、待ち時間は変更の直後だけ（CON-004）。
- **Alternatives considered**: UI のタイマー（ID が要る、UI が起きる）、`WM_EXITSIZEMOVE` で送る（分割線のドラッグ・キーの操作では来ない）。

## R-07 VT の解釈：`vte` 0.15（`default-features = false`）

- **Decision**: `vte = { version = "0.15", default-features = false }`。`Parser::advance(&mut perf, bytes)` に 16 KiB ずつ渡す。`Perform` の `print`・`execute`・`csi_dispatch`・`esc_dispatch`・`osc_dispatch` を M-017 §4.2 の表のとおりに実装し、`hook`／`put`／`unhook`（DCS）と OSC は捨てる。`csi_dispatch` の `ignore == true`（引数が 32 個を超えた）も捨てる。
- **Rationale**:
  - ADR-008 で決定済み。Phase 0 で 0.15.0 を使って動作を確かめた。
  - 依存は `arrayvec`（MIT／Apache-2.0）と `memchr`（Unlicense／MIT）で、許可の範囲（原則 II）。`ansi` の機能は使わない（`bitflags`・`log`・`cursor-icon` を入れない）。
  - **`std` を切る理由**：`std` 版は OSC の内部のバッファが上限の無い `Vec` で、終端の無い `ESC ] 52;…` を流されると際限なく伸びる。`no_std` 版は 1,024 バイトの `ArrayVec` で切り詰める。OSC はすべて捨てるので、1 KiB で十分（03 §3.4 信頼境界 2、Edge Cases）。
  - 引数は最大 32 個（`MAX_PARAMS`）・各値 65,535 で飽和する。M-017 §4.2 の上限（仮置き M-34）を vte がそのまま満たす。
  - 不正な UTF-8 は U+FFFD を `print` する（FR-012 の Edge Cases）。`38:2:r:g:b`（コロン区切り）と `38;2;r;g;b` の両方を受ける。
  - 大きさ：試作の計測で +10.2 KB（no_std、LTO・strip）。
- **Alternatives considered**: 自前の VT の状態機械（数百行、テストの負担が大きく、vte の方が実績がある）、`vte` の `ansi` 機能（大きい、不要）、`alacritty_terminal`（ADR-008 で不採用、大きい）。依存なし（自前）も含め ASSUMPTION A-019。

## R-08 文字の幅：`unicode-width` 0.2（`default-features = false`）

- **Decision**: `unicode-width = { version = "0.2", default-features = false }`。`print(c)` で `c.width().unwrap_or(0)`。0 は直前のセルに結合（M-018 §4.2）、2 は全角。曖昧幅は 1（狭い）。ConPTY との差を減らすため、U+2500〜259F（罫線・ブロック）は 1、U+4DC0〜4DFF（易の卦）は 1、U+FE20〜FE2F は 0 に上書きする小さな表を持つ（conhost の `unicode_width_overrides.xml` と合わせる）。
- **Rationale**: ConPTY（conhost）は自分の幅の表でカーソルを動かすので、IDE の格子が conhost と食い違うと表示が崩れる。conhost の表は Unicode の East Asian Width に基づき、曖昧幅は狭い（microsoft/terminal#2066）。試作の手書きの表（`prototype/phase0/src/term.rs` の `is_wide`）は絵文字・記号の多くを落とし、一部を誤って全角にし、結合文字を扱えない。`unicode-width` は表 8〜9 KB・+8.7 KB の実測で、依存なし・`no_std`・MIT／Apache-2.0。03 §7 が既に候補に挙げている。
- **Alternatives considered**: 手書きの表（+1.5 KB だが不正確：崩れの原因になる）、`GetStringTypeW`（East Asian Width を返さない）。ASSUMPTION A-020。

## R-09 画面のモデル（グリッド・スクロールバック）のメモリ

- **Decision**（data-model §2）:
  - セルは 8 バイト（`ch: char`、`attr: u16`（属性の表の番号）、`flags: u8`（全角の左・右、下線などは属性側））。結合文字は行ごとの小さな表（`Vec<(u16, Box<str>)>`、ほとんどの行で空）。200 × 60 の画面で 96 KB。
  - 属性の表は画面ごとに最大 4,096 種（仮置き M-36）。超えたら参照されていない属性を再利用、それも無ければ既定の属性に寄せる。
  - スクロールバックの行（`PackedLine`）：行末の空白を除いた UTF-8 の文字列（`Box<str>`）＋属性の切り替え（`Box<[(u16 桁, PackedAttr)]>`、`PackedAttr` は 8 バイト：前景・背景を各 u32 の「種類＋値」、太字・下線・反転のビット）＋折り返しの印＋行の番号（`u64`、R-11）。1 行の切り替えは 32 個まで、超えた分は最後の属性のまま（文字は失わない：A-010）。
  - 輪は `VecDeque<PackedLine>`（最大 10,000、先頭から捨てる、O(1)）。
  - 見積もり：120 桁の色付きの行（文字 100 バイト＋切り替え 6 個 × 12 バイト＋固定 56 バイト ≈ 230 バイト）× 10,000 ≈ **2.3 MB**。1 文字ごとに色が変わる 120 桁の行（文字 120＋切り替え 32 × 12＋56 ≈ 560 バイト、確保の端数を含めて ≈ 0.6〜0.8 KB）× 10,000 ≈ **6〜8 MB**。どちらも SC-007 の上限内。
- **Rationale**: 03 §6.2（圧縮表現、1 行約 150 バイト）・M-018 §5。行数の上限（BRL-008）を下げずに上限を保つには属性の側を丸める（A-010）。
- **Alternatives considered**: スクロールバックもセルの配列（10,000 × 120 × 8 = 9.6 MB）、バイト数の上限で古い行を早く捨てる（BRL-008 違反）。

## R-10 描画：1 行 1 レイアウト、桁の格子への合わせ込みは文字間隔の調整

- **Decision**:
  - 1 行（表示中の 1 行）を 1 つの DirectWrite のレイアウトにする（`FontRole::Editor`：A-003）。文字色は既存の `ColorRun`（`SetDrawingEffect`）で、反転は前景・背景を入れ替えてから色を決める。
  - 背景：既定の背景と違う連続したセルを 1 つの `fill_rect` にまとめて先に塗る（帯は既にテーマの背景で塗られている）。下線：同じ属性の連続ごとに 1 物理ピクセルの `fill_rect`（`DrawUnderline` は今は何もしないので `SetUnderline` は使わない。editor の `paint_underlines` と同じ方法）。
  - **桁の格子**：新しいメソッド `TextShaper::shape_grid_line(key, text, font, cell_w, cells: &[u8], bold: &[(u32, u32)]) -> ShapedLine`（既定の実装は `shape_line` を呼ぶ）。Win32 の実装は、ASCII だけの行はそのまま（等幅フォントの送り幅＝セル幅）、それ以外の行はレイアウトを作った後に `GetClusterMetrics` の幅を見て、セルの数 × セル幅と違うクラスタに `IDWriteTextLayout1::SetCharacterSpacing(leading, trailing, 0, range)` で差を付ける（前後に半分ずつ。広すぎるフォールバックの絵文字は負の値で詰める）。太字は `SetFontWeight(BOLD, range)`。セル幅・セルの数・太字は「書式のハッシュ」としてキャッシュの項目に持ち、当たりの判定に含める（`runs_hash` と同じ扱い）。
  - レイアウトのキャッシュの `owner` は新しい種類のタグ `0x04`（`layout_owner::TERMINAL`、`terminal_owner(n) = (n << 8) | 0x04`、1 ウィンドウ 1 つなので n = 0）。`line` は行の番号（R-11：行が生まれた順の通し番号）。スクロールしても同じ行は同じキーなので作り直さない。閉じたら `forget_owner`。
    - 実装の注記（T043 の測定で変更）：`line` は表示の行の位置にした。通し番号のキーでは 10 MB の出力の後に流れ去った行のレイアウトが上限まで残り（約 280 個）、閉じた後の PWS が戻りきらなかった（TM6 の閉じた後 +0.55 MB）。スクロールのたびに表示行を作り直す（E252 のスクロールで確認）。
  - カーソルはブロック（セル 1 つ分を `cursor` 色で塗り、その上に文字を背景色で描く。全角は 2 セル）。点滅しない（A-004）。最新の画面を表示中・フォーカスがあるときは塗りつぶし、無いときは枠だけ（`stroke_rect`）。
  - 変化のあった行の矩形だけを `invalidate` し、`paint` は無効領域に入る行だけを描く（FR-021）。行を描く前にその行の矩形を背景で塗る。
- **Rationale**: 既存の色分け（単位 #6）・帯状の描画（#16）・キャッシュ（M-11）をそのまま使える。1 行 1 レイアウトなら、表示 40 行で 40 個（大量の出力中でも、スクロールした行はキャッシュに当たる）。文字間隔の調整はレイアウトを作るときの 1 回だけで、キャッシュに当たった行は費用 0。フォールバックの CJK は 1 em ≈ 1.7 セルなので、調整しないと 1 文字ごとに約 0.17 em ずれる（調査の見積もり）。
- **Alternatives considered**: (a) 属性・幅の境目で行を区切り、区切りごとに描く（全角が続く区切りの中はずれる）。(b) 独自の描画器の `DrawGlyphRun` で送り幅を書き換える（最も正確だが、描画の文脈を構造体に変え、色の絵文字の分解にも手を入れる大きな変更）。(d) 全角を 1 文字ずつ描く（レイアウトが文字の数だけ増える）。調整の効果は E251 と画素の判定で確かめ、絵文字で足りなければ (b) を検討する（research の残課題）。

## R-11 行の番号（キャッシュのキーとスクロールバックの選択）

- **Decision**: グリッドは行を作るたび（改行で下に足す、スクロールで押し出す、消去）に通し番号 `u64` を振る。表示中の行・スクロールバックの行はどちらも番号を持つ。レイアウトのキーの `line`、選択の端点（行の番号＋桁）に使う。
- **Rationale**: 出力でスクロールしても選択・キャッシュがずれない（Edge Cases：選択は内容と一緒に動く）。捨てられた行の番号は輪の先頭の番号より小さいので、選択の解除の判定が O(1)。

## R-12 キー・文字・IME の振り分け

- **Decision**:
  - `keymap::lookup` は変えない（PassToShell は既存）。controller は `PassToShell` のとき `TerminalView::key_bytes(vk, ctrl, shift, alt, app_cursor)` でバイト列にし、`Session::input` へ。表（M-032 §4.3）は `term::keys`（OS なし、表駆動テスト）。
  - Enter・BackSpace・Tab・Esc・Ctrl＋英字は `WM_KEYDOWN` で送り、`WM_CHAR`（`char_input`）は U+0020 未満と U+007F を捨てる（二重送信を防ぐ）。印字できる文字・IME の確定文字列は `char_input`／`ImeEvent::Commit` で UTF-8 にして送る。
  - Alt＋文字は既存の `Shell` がメニューのアクセスキーとして先に処理する（M-034 §4.3 の「Alt＋英字は IDE」）。
  - IME：`sync_ime` にターミナルの分岐を足す。フォーカスがターミナルなら IME を有効にし、`set_caret(カーソルのセルの矩形, カーソルの行の矩形)` を値が変わったときだけ呼ぶ。変換中の文字列は `layout_owner::IME` のレイアウトでカーソルの位置に描き、下線は文節ごと（editor の `ImeView` と同じ）。変換中はシェルへ送らない（`lookup` の `composing` → `PassToView`）。
- **Rationale**: 既存のキーの判定（単位 #1）と IME（単位 #5）の仕組みを再利用し、新しい分岐を最小にする。

## R-13 貼り付け・コピー

- **Decision**: コピーは `Grid::selection_text`（行末の空白を除き、行は LF、折り返しはつなぐ）→ `Clipboard::set_text`（LF を CRLF にそろえる：M-44）。貼り付けは `Clipboard::get_text` → `term::paste::prepare(text, bracketed)`：CRLF／LF → CR、ブラケットペーストなら本文の `ESC[201~` を取り除いて `ESC[200~`…`ESC[201~` で囲む（A-011）、1 MiB（1,048,576 バイト、UTF-8 の文字の途中で切らない）まで。
- **Rationale**: IF-001 §3.2・IF-003・仮置き I-21・I-11。変換は OS なしで表駆動テスト。

## R-14 測定と E2E の方法

- **Decision**:
  - 試験用の子プログラムは測定ツール自身（`ulide-perf termchild <mode>`）。モード：`colors`（16・256・RGB・太字・下線・反転）、`progress`（CR と `ESC[K` の書き換え）、`unsupported`（代替画面・マウス報告・OSC 0・OSC 52・DCS の後に `OK`）、`wide`（全角と半角の混在）、`seq <n>`（1〜n の連番）、`flood <bytes>`（色付きの行を指定のバイト数）、`ignore-close`（`SetConsoleCtrlHandler` で閉じる合図を無視して眠る）、`echo-ready`（印を出して入力を待つ）。`cargo`・`git` に依存しない（A-012）。
  - IDE の測定用の状態：`probe` に `TerminalProbe`（状態、シェルの PID、桁数・行数、カーソル、表示中の各行のテキストの FNV-1a、スクロールバックの行数、表示位置、終了コード、ターミナルの描き直しの回数、知らせの回数、フレームのタイマーの発火の回数、最後の出力の受信と最後のターミナルの描き直しの完了の QPC 時刻）を足す。行の内容そのものは出さない（FR-040）。
  - `WM_APP + 0x55`（`WM_PERF_TERM`）：wParam 1＝次の起動を失敗させる（A-008）。`ULIDE_PERF_READY` のときだけ。
  - `ulide-perf termperf`：TM1〜TM10（contracts/perf-cli.md §3）。キー入力からエコーまで（TM1）は、SendInput の後に IDE の `PerfMark`（WM_KEYDOWN の受信）と probe の「エコーを含む行を描いた画面の転送完了」の時刻で区間を求める。`--warm none|other` を受ける（PO 判断 2026-12-01）。
  - 解釈の速さ（SC-005）は `ulide-perf termbench`：`termchild flood` と同じ生成器のバイト列を `term::Model` に直接流し込む（画面なし）。
- **Rationale**: 既存の測定の仕組み（probe・`PerfMark`・`--warm`）に足すだけ。外部のツールに依存しない。

## R-15 番号の割り当て（既存と重ならないことをコードで確認）

- **Decision**: タイマー ID 6（`TERMINAL_FRAME_TIMER`。1・2・3・5 は使用中、4 は単位 #11 の予定）、ダイアログの tag 16（`TERM_CLOSE_TAG`、SCR-014）・17（`TERM_ERROR_TAG`、E-301）、ボタン 131（`BTN_TERM_CLOSE`「閉じる(C)」。取り消しは既存の 103 `BTN_CANCEL`）、`WM_APP + 0x55`、レイアウトの owner のタグ `0x04`、E2E は **E243〜E264**（次の単位は E265 から）、キーマップのテストの追加なし（K72 以降は使わない）。
- **Rationale**: `crates/ui/src/{editor_view,shell,overlays}.rs` のタイマー、`file_flow.rs`・`workspace_flow.rs` の tag、`messages.rs` のボタン（101〜107）、`platform-win32/src/perf.rs` の `WM_APP`（0x50〜0x52、0x53・0x54 は単位 #10・#11 の予定）、`platform/src/ui.rs` の `layout_owner`、単位 #9〜#11・#16 の plan の予約（tag 11〜15、ボタン 121・122、E209〜E242）を確認した。ASSUMPTION A-026。

## R-16 起動・アイドルへの影響 0 の担保

- **Decision**: `AppState.terminal: Option<TerminalState>` は最初に開くまで `None`。`Win32Pty` は `OnceLock` のジョブだけを持ち、作るのは最初の起動。`term` のコードは開くまで呼ばれない。ConPTY・ジョブの関数は kernel32 にあり、新しい DLL を読み込まない（`QueryFullProcessImageNameW` も kernel32）。`windows` の feature は `Win32_System_Console`・`Win32_System_JobObjects`・`Win32_System_Pipes`（不足分だけ足す。コードの大きさは呼んだ関数だけ）。
- **Rationale**: CON-005・SC-009。Phase 0 第 5 回の起動前の値と同じ構成。

## R-17 実行ファイルの大きさの見積もり

- **Decision（見積もり）**: vte +10 KB、unicode-width +9 KB、term（解釈・グリッド・スクロールバック・選択・キー・貼り付け）≈ 40〜60 KB、platform-win32 の pty ≈ 15〜25 KB、ui のターミナルの表示・IME・入力 ≈ 20〜30 KB、app の流れ ≈ 10 KB。合計 ≈ **105〜145 KB**。上限 200 KiB（SC-013、A-013）。
- **Rationale**: 依存の実測（調査：LTO・strip の試作）と既存の単位の増分（単位 #8 で約 +100 KB）から。

## R-18 残っている検証（実装の最初に試作で確かめる）

- `SetCharacterSpacing` で CJK・絵文字のフォールバックが格子に合うこと（R-10。合わなければ (b) に切り替え、plan を更新）。
- 基準機（26300 系）で `ClosePseudoConsole` がすぐ戻ること、シェルの終了で制御スレッドが `ClosePseudoConsole` → 読み取りの EOF の順に進むこと（R-04）。
- conhost のエコーの遅れ（調査では数 ms〜約 16 ms、確かな数値なし）。TM1 の全体 p95 ≤ 50 ms（A-009）が IDE の外の遅れで満たせない場合は、IDE の中の区間の値で判断し PO に報告する。
