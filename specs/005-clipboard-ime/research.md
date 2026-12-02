# Research: クリップボードと日本語 IME 入力（単位 #5）

番号は R-01〜。各項目は Decision／Rationale／Alternatives の順。前提は単位 #1 の実装（`crates/`）と単位 #2〜#4 の plan・data-model・contracts（合意済みの境界）、`prototype/phase0`（第 4 回：IMM32 の試作）。

## R-01 依存：新しい crate を足さず、`windows` の feature だけを足す

- **Decision**: `ulide-platform-win32` の `windows` 0.61 に `Win32_UI_Input_Ime`（`ImmGetContext` 等）、`Win32_Globalization`（`HIMC` の型）、`Win32_System_DataExchange`（`OpenClipboard` 等。単位 #2 が測定用に追加済みならそのまま）、`Win32_System_Memory`（`GlobalAlloc`／`GlobalLock`）、`Win32_System_Ole`（`CF_UNICODETEXT`）を足す。`ulide-perf` にも同じクリップボード系と `Win32_UI_Input_Ime`（IME 言語の確認に `GetKeyboardLayoutList` は KeyboardAndMouse で足りる）を足す（ASSUMPTION A-013）。
- **Rationale**: 原則 II（OS の機能で足りるものは OS を直接使う）。`imm32.dll`・`msctf.dll` は起動時から既に読み込まれている（Phase 0 第 4 回：起動時の 30 DLL に含まれる）ので、起動時間・DLL ロードは増えない。クリップボードの API は `user32.dll`（既存）。feature の追加はコンパイル対象の束縛が増えるだけで、使った関数の分しか exe に入らない。
- **Alternatives**: `clipboard-win`／`arboard` crate（依存追加、arboard は画像・他 OS の分が重い）／TSF（ADR-004 で不採用）／依存なし・feature なし（`windows` の関数宣言を自前で書く。保守が重く、原則 II の「windows crate で呼ぶ」に反する）。

## R-02 クリップボード：`Window::clipboard()` が返す `&dyn Clipboard`（M-020・M-024）

- **Decision**: `ulide_platform::ui` に `trait Clipboard { fn get_text(&self) -> Result<Option<String>, PlatformError>; fn set_text(&self, s: &str) -> Result<(), PlatformError>; }` を足し、`Window::clipboard(&self) -> &dyn Clipboard`（既定の実装は「何もしない」：`get_text` は `Ok(None)`、`set_text` は `Err(Internal)`）を足す。platform-win32 は `crates/platform-win32/src/clipboard.rs`（M-024）に `Win32Clipboard` 相当の処理を置き、`Inner`（ウィンドウ）が所有ウィンドウの `HWND` で実装する。UI スレッドから同期で呼ぶ（IF-003 §2）。
  - `set_text`：`to_crlf_utf16`（LF→CRLF、CRLF はそのまま、単独の CR はそのまま、末尾に NUL：M-44）→ `GlobalAlloc(GMEM_MOVEABLE)` → コピー → `open_with_retry` → `EmptyClipboard` → `SetClipboardData(CF_UNICODETEXT)`（成功で所有権は OS へ。失敗なら `GlobalFree`）→ `ClipboardGuard` の `Drop` で `CloseClipboard`。
  - `get_text`：`IsClipboardFormatAvailable(CF_UNICODETEXT)` が偽なら `Ok(None)` → `open_with_retry` → `GetClipboardData` → `GlobalLock` → `GlobalSize / 2` の範囲で最初の NUL まで → `String::from_utf16_lossy`（不正なサロゲート → U+FFFD）→ `GlobalUnlock` → `Drop` で閉じる。改行は変換しない（貼り付け先が変換：M-44）。
  - `open_with_retry`：`OpenClipboard(hwnd)` を最大 3 回、間に `Sleep(10)`（I-03。最悪 20 ms＋呼び出し時間で 30 ms 以内）。だめなら `Locked`。
- **Rationale**: クリップボードは所有ウィンドウの `HWND` が要るので、ウィンドウ（`Window`）から取り出すのが自然で、ui・app はトレイト越しに使える（原則 IV：Fake で試験）。内容を IDE 内に保持しない（FR-026）。`set_text` の中で改行をそろえるのは M-44（変換を 1 か所に集める）。
- **Alternatives**: 遅延レンダリング（`SetClipboardData(.., NULL)` ＋ `WM_RENDERFORMAT`：IDE が終了すると内容が消える・終了時に全形式を描く処理が要る）／ワーカースレッドで読み書き（クリップボードはスレッドのウィンドウに結び付き、1 MB でも数 ms のため不要）。

## R-03 `copy_text` は生の文字列を返し、CRLF への変換は `set_text`（M-44 を M-006 §4.2 より優先）

- **Decision**: core の `EditorState::copy_text()` は選択範囲の文字列をバッファのまま（CRLF の行は CRLF、LF の行は LF）返す。CRLF へのそろえは platform-win32 の `to_crlf_utf16` が UTF-16 に変換しながら 1 回の走査で行う（ASSUMPTION A-018）。
- **Rationale**: 00_Module_Common の仮置き M-44（後から決めた横断ルール）が「`set_text` の中で行い、呼び出し元ごとに書かない」と定める。M-006 §4.2 の「copy_text で CRLF にそろえる」と二重に変換しない。タブの「パスのコピー」・将来のターミナルのコピーも同じ経路になる。M-006 §4.2 に注記する（原則 VI）。
- **Alternatives**: M-006 §4.2 のとおり core で変換（コピーで文字列を 2 回作る・M-44 と食い違う）。

## R-04 貼り付け・切り取りの Undo（A-007）と改行のそろえ（I-11）

- **Decision**: core に `EditorState::paste(&mut self, text: &str, now) -> Result<EditOutcome, EditRejected>` と `cut_commit(&mut self, now)` を足す。
  - `paste`：`read_only` なら `Err(ReadOnly)`。`normalize_eol(text, buffer.new_eol())`（CRLF・CR・LF → `new_eol`。変わらなければ `Cow::Borrowed`）→ `undo.seal()` → `begin_group` → 選択があれば `remove` → `insert` → `end_group` → `undo.seal()`（`EditKind::Other`）→ カーソルを挿入の終端へ。空文字列なら何もしない（`text_changed=false`）。
  - `cut_commit`：`read_only` なら `Err(ReadOnly)`。選択が無ければ何もしない。`seal` → `remove`（`Other`）→ `seal`。
  - 単位 #2 の `EditCmd` には足さず、別のメソッドにする（クリップボードは app が取り出す必要があり、`apply` の決定表に OS の結果を混ぜない）。
- **Rationale**: M-006 §4.3・§4.4、IF-003 §3（切り取りは設定に成功した後だけ削除）。前後を `seal` することで、単位 #2 の決定表（data-model §4.1）の「まとめる」に入らない（`Other` は常に新しい Op）。I-11 は BRL-002 の `new_eol` を使う。
- **Alternatives**: `EditCmd::Paste(String)` として `apply` に入れる（決定表が増え、ui が文字列を作る責務が曖昧になる）。

## R-05 IME の確定文字列の挿入（A-012）と「二重入力なし」

- **Decision**: core に `EditorState::commit_ime(&mut self, text: &str, now) -> Result<EditOutcome, EditRejected>` を足す。`sanitize_ime(text, new_eol)`（CR・LF・CRLF → `new_eol`、`\t` はそのまま、他の 0x00〜0x1F と 0x7F を捨てる）の結果が空なら何もしない。それ以外は単位 #2 の文字入力と同じ経路（選択の置き換え、`EditKind::Type` のまとめの規則、改行を含めば新しい Op）で挿入する。platform-win32 は `WM_IME_COMPOSITION` を `DefWindowProcW` に渡さない（`WM_IME_CHAR`／`WM_CHAR` が重ねて届かない：Phase 0 で 30 回とも二重入力 0 件）。
- **Rationale**: FR-017、IF-005 §4、AC-050。文字入力（`WM_CHAR` は 0x20 未満・0x7F を捨てる：単位 #2 R-08）と貼り付け（I-11）の規則にそろえる。
- **Alternatives**: `EditCmd::Insert` をそのまま使う（改行・制御文字の扱いが単位 #2 の `WM_CHAR` 前提で、IME の結果には適さない）。

## R-06 IMM32 の処理（M-023）：`crates/platform-win32/src/ime.rs`

- **Decision**: phase0 の `ImeContext`・`on_ime_composition`・`ime_set_windows`・`ime_query_char_position`・`ime_open`（`prototype/phase0/src/main.rs` 1181〜1364 行、`WM_IME_*` の振り分けは 1882〜1913 行）を、M-023 の `ImeState` の形に移植する。
  - `ImeState { caret_px: RECT, line_px: RECT, composing: bool, enabled: bool, last_comp: Vec<u16> }`（`Inner` が `RefCell` で持つ）。
  - `handle_message(hwnd, msg, wp, lp, &mut dyn FnMut(ImeEvent)) -> Option<LRESULT>`：
    1. `WM_IME_SETCONTEXT`：`lParam` から `ISC_SHOWUICOMPOSITIONWINDOW` を外して `DefWindowProcW`（IME 標準の変換ウィンドウを出さない：FR-014）。
    2. `WM_IME_STARTCOMPOSITION`：`composing = true`、保持しているキャレット矩形で `ImmSetCompositionWindow(CFS_POINT)`・`ImmSetCandidateWindow(CFS_EXCLUDE, 左下, 行の矩形)` → `Some(0)`。
    3. `WM_IME_COMPOSITION`：`GCS_RESULTSTR` → `ImeEvent::Commit(String::from_utf16_lossy)`。`GCS_COMPSTR` → 文字列・`GCS_COMPATTR`・`GCS_COMPCLAUSE`・`GCS_CURSORPOS` を取り、UTF-16 の位置を UTF-8 のバイト位置へ変換（`utf16_to_utf8_offsets`：純関数、単体テスト）して `ImeEvent::Composition`。結果だけで変換中の文字列が無ければ（確定で終わり）`Composition` は送らない。どちらでも `Some(0)`。`ImmGetCompositionStringW` が負なら捨てる（FR-025）。
    4. `WM_IME_ENDCOMPOSITION`：`composing = false` → `ImeEvent::End` → `Some(0)`。
    5. `WM_IME_NOTIFY`：`None`（候補ウィンドウは IME が描く）。
    6. `WM_IME_REQUEST`：`IMR_QUERYCHARPOSITION` → `dwCharPos`（UTF-16）を `last_comp` で UTF-8 のバイト位置に直し、`WindowHandler::ime_char_rect(byte)` で DIP の矩形を得て、物理ピクセル → スクリーン座標で `IMECHARPOSITION` を埋めて `Some(1)`。答えが無ければ `Some(0)`。`IMR_RECONVERTSTRING` → `Some(0)`（I-14）。他は `None`。
  - 文節の属性：`ATTR_TARGET_CONVERTED`／`ATTR_TARGET_NOTCONVERTED` を含む文節を `target: true`（太線）。`GCS_COMPCLAUSE` が無ければ全体を 1 文節（`target` は属性から）。
- **Rationale**: Phase 0 で FR-039 の全動作（インライン表示・二重入力なし・候補位置）を 30 回とも確認した実装の移植で、新しい技術的な不明点が無い。`ImeContext` の RAII で `ImmReleaseContext` を必ず呼ぶ。
- **Alternatives**: TSF（ADR-004 で不採用）。

## R-07 変換中の文字列を確定させる場所：platform-win32 がマウスの押下とフォーカスの喪失の前に行う（I-22、A-004）

- **Decision**: platform-win32 の `handle` で、`WM_LBUTTONDOWN`／`WM_RBUTTONDOWN`／`WM_MBUTTONDOWN`（とそれぞれの `DBLCLK`）と `WM_KILLFOCUS` を受けたとき、`ImeState.composing` なら **ハンドラーを呼ぶ前に** `ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0)` を呼ぶ。確定文字列は同期的に届く `WM_IME_COMPOSITION(GCS_RESULTSTR)` → `ImeEvent::Commit` で、マウスの処理より先にハンドラーへ渡る。`ImeControl::complete()` は「後回しの処理」（`run_deferred`）として実装し、キー以外の経路（ワーカーの完了でタブが切り替わる等）で controller が使う（ASSUMPTION A-015）。
- **Rationale**: 単位 #1 の `with_handler` は再入時に何もしない（`try_borrow_mut` 失敗 → None）。ハンドラーの中から `ImmNotifyIME` を同期で呼ぶと、届いた確定文字列が捨てられる。マウスの押下の前に platform が確定させれば、クリック・タブの切り替え・メニューバー・右クリックメニュー（すべてマウスの押下から始まる）をまとめて満たせる（FR-020）。キーによる操作は変換中は IME に渡る（FR-021）ので対象外。フォーカスの喪失（A-004）も同じ場所で扱える。
- **確認が必要な点**: Phase 0 は `CPS_COMPLETE` を試作していない（RESULTS 第 4 回「制約」）。`WM_KILLFOCUS` の中での `CPS_COMPLETE` が同期で結果を返すかは、実装の最初に E2E（E94・E97）で確かめ、結果を `prototype/phase0/RESULTS.md` ではなくこの単位の e2e-report.md と M-023 §4.2 に記録する。返らない場合は「フォーカスの喪失ではインライン表示を消すだけ（IME が保持）」に落とし、A-004 を Rejected として報告する。
- **Alternatives**: controller が `complete()` を同期で呼ぶ（再入で結果が捨てられる）／取り消し（`CPS_CANCEL`：I-22 で不採用）。

## R-08 変換中の文字列の持ち場所：ui の `EditorView` に `ImeView`（持ち主のタブ付き）

- **Decision**: 変換中の文字列は core の `EditorState`（M-006 §4.5）ではなく、ui の `EditorView` に `ime: Option<ImeView { owner: TabId, comp: Composition, shaped: Option<ShapedLine>, serial: u64 }>` として持つ（ASSUMPTION A-014）。
  - `Composition` を受けたとき、`ime` が無ければ `owner` = アクティブなタブ。表示は `owner == active` のときだけ。
  - `Commit` は `owner` のタブ（アクティブでなくてもよい。閉じていれば捨てる）の `commit_ime` に渡す。`End` とフォーカスの喪失で `ime = None`。
  - タブの切り替え・閉じる・ワーカーの完了によるアクティブの変化の前に、`ime` があれば `win.ime().complete()`（R-07 の後回し）を依頼する。確定文字列は `owner` に入るので、どの順で届いても元のタブ・元の位置に入る（FR-020、US3-2）。
- **Rationale**: 変換中の文字列は表示専用で（IF-005 §4）、存在するのはアクティブなタブに 1 つだけ。core に置くと `Tab` の数だけ持つことになり、core が IME の型（文節・下線）を知る必要が出る。`owner` を持てば、確定の届く順序に依存しない。M-006 §4.5・M-030 §4.1 に注記する（原則 VI）。
- **Alternatives**: M-006 のとおり `EditorState.composition`（タブごと。切り替え時の扱いが同じ問題を残す）。

## R-09 インライン表示（M-030、00_Screen_Common §3.8、A-010）

- **Decision**: `EditorView::paint` でキャレットの行を描くとき、`ime` があればその行の表示テキストのカーソルの位置（選択があっても `sel.head`：A-005）に `comp.text` を差し込んだ文字列を `TextShaper::shape_line(LayoutKey { owner: 3 /*IME 行*/, line, revision: serial }, ..)` で 1 回だけ整形し（`ImeView.shaped` に保持）、通常の行の代わりに描く。下線は `stops` から各文節の左右の x を求め、行の下端から 2 DIP 上に `fill_rect`（未変換 1 DIP、変換対象 2 DIP。物理ピクセルで最低 1）を本文の文字色（`fg`）で描く。キャレットは `comp.cursor` の位置。`serial` は `Composition` を受けるたびに +1 し、`shaped` を作り直すのはその時だけ（実装では整形を `EditorView::on_ime` の中で行い、横スクロール（A-006）の判定に使う。`paint` は DPI の変更の後など `shaped` が無いときだけ作り直す：ASSUMPTION A-021）。
  - `IMR_QUERYCHARPOSITION`：`ime_char_rect(byte)` は `shaped.stops` から x を引き（再整形しない：FR-027、Phase 0 で p95 7.1 ms の原因になった作り直しを避ける）、`(x, 行の y, 1, line_h)` を返す。
  - 表示範囲の右端を越える場合は `comp.cursor` の x が見えるように `x_offset` を最小量だけ動かす（A-006）。
  - 無効化はキャレットの行だけ（横スクロールが変わったときだけ本文全体）。
- **Rationale**: FR-014・FR-015・FR-027。単位 #2 の `LayoutKey.owner`（1＝本文、2＝行番号）に 3 を足すだけでキャッシュの LRU 上限（4 MB）を共有する。下線の色は既存の `fg` で、配色を増やさない（A-010）。
- **Alternatives**: IME 標準の変換ウィンドウ（FR-014 で不可）／変換中の文字列を別のオーバーレイとして描く（行の後ろの文字と重なる）。

## R-10 候補ウィンドウの位置合わせ：`ImeControl::set_caret`

- **Decision**: `ulide_platform::ui` に `trait ImeControl { fn set_caret(&self, caret: RectDip, line: RectDip); fn complete(&self); fn enable(&self, on: bool); }` と `Window::ime(&self) -> &dyn ImeControl`（既定は何もしない）を足す。controller は各ハンドラーの呼び出しの終わりに、エディタにフォーカスがありタブがあるとき、`EditorView::caret_rects()`（キャレットの矩形とキャレットの行の本文の矩形、DIP）が前回と変わっていれば `set_caret` を呼ぶ。platform は物理ピクセルへ直して保持し、変換中のときだけ `ImmSetCompositionWindow`／`ImmSetCandidateWindow` を呼ぶ（M-023 §4.2）。DPI の変更・リサイズ・スクロールでも同じ経路で更新される（FR-019）。
- **Rationale**: 変換中でないときは OS を呼ばない（保持だけ）ので、入力経路の費用はほぼ 0。Windows 11 の日本語 IME は `IMR_QUERYCHARPOSITION` の答えを優先する（M-023 §4.1）が、他の IME と `WM_IME_STARTCOMPOSITION` 直後のために `set_caret` も保つ。
- **Alternatives**: 変換中の `WM_IME_*` のたびに ui に位置を問い合わせる（ハンドラーの呼び出しが増える）。

## R-11 IME の有効・無効（FR-023、A-009）

- **Decision**: controller が、フォーカスの領域またはタブの有無が変わったとき `win.ime().enable(focus == Area::Editor && tabs.len() > 0)` を呼ぶ。platform は前回の値を覚えて、変わったときだけ `ImmAssociateContextEx(hwnd, None, if on { IACE_DEFAULT } else { 0 })` を呼ぶ。起動時は有効（エディタにフォーカス、「無題-1」あり）なので呼ばない。
- **Rationale**: IF-005 §3。単一のウィンドウ（ADR-018）なので、領域ごとの切り替えはウィンドウ全体の関連付けで行う。IME のオン／オフ状態は OS のコンテキストが保つ。ターミナル（単位 #12）・1 行入力（単位 #7〜#9）は、それぞれの単位でこの条件に足す。
- **Alternatives**: 常に有効（ツリーで IME がオンだと、キーが IME に取られショートカットが効かない）。

## R-12 フォーカスの通知：`WM_SETFOCUS`／`WM_KILLFOCUS` → `WindowHandler::focus_changed`

- **Decision**: platform-win32 に `WM_SETFOCUS`／`WM_KILLFOCUS` の処理を足し、`WindowHandler::focus_changed(&mut self, win, focused: bool)`（既定は何もしない）を呼ぶ（M-021 §4.3 の `handler.focus(bool)`）。`WM_KILLFOCUS` では R-07 の確定を先に行う。ui は `focused == false` で `ime = None` とキャレットの行の無効化を行う（IF-005 §5）。
- **Rationale**: 単位 #1 の実装に `WM_SETFOCUS`／`WM_KILLFOCUS` の処理が無い。M-021 が定めている通知を最小限で足す。
- **Alternatives**: `WM_ACTIVATE` で代用（IME の確定はフォーカスの単位で起きる）。

## R-13 右クリックメニュー（A-003）と「パスのコピー」

- **Decision**: 単位 #4 の `popup_owner: PopupOwner` に `Editor` を足す。エディタの本文で右ボタンの押下（`MouseKind::Down`・`MouseButton::Right`）→ カーソル・選択を変えずに `popup_menu`（切り取り(T)／コピー(C)／貼り付け(P)／──／すべて選択(A)、`anchor` はマウスの位置、各項目の `enabled` は `Command::is_enabled`）。Shift+F10・アプリケーションキー（`VK_APPS` = 0x5D）はフォーカスがエディタのとき `Shell::on_key_down` の先頭近く（Alt の処理の後、`keymap::lookup` の前）で同じメニューを `anchor` = キャレットの左下で開く。選ばれた項目は `EditCut`／`EditCopy`／`EditPaste`／`EditSelectAll` として controller に渡す。`Command::is_available` に `EditCut`・`EditCopy`・`EditPaste`・`TabCopyPath` を足し、タブの右クリックメニューの「パスのコピー」の `enabled` を `tab.path.is_some()` にする（単位 #4 の A-004 の解除）。
- **Rationale**: 00_Screen_Common §3.6（Shift+F10・アプリケーションキーはフォーカス中の領域のコンテキストメニュー）、M-034 §4.5（無効の判定は既存の `is_enabled`）。メニューの仕組みは単位 #1 の `popup_menu`／`menu_result` をそのまま使い、新しいウィンドウを作らない。
- **Alternatives**: OS の `TrackPopupMenu`（単位 #1 の自前のメニューと見た目・処理が二重になる）。

## R-14 E2E と測定（原則「開発フローと品質ゲート」）：他のアプリの代わりに perf がクリップボードを読み書きする

- **Decision**: `ulide-perf e2e --only clip`（E80〜E90）と `--only ime`（E91〜E99）、`ulide-perf ime`（phase0 `src/bin/ime.rs` の移植：30 回の繰り返し・候補一覧の画素判定・アプリ内の遅延・PWS）を足す。AC-030 の「メモ帳」の役は perf 自身が `OpenClipboard`／`SetClipboardData`／`GetClipboardData` で担い、メモ帳での目視は quickstart の手動確認に残す（ASSUMPTION A-016）。IME は IDE に測定用のメッセージ `WM_APP + 0x52`（`ULIDE_PERF_READY` があるときだけ有効。`wParam` = 1 でオン（ひらがな・ローマ字）、0 で元の状態に戻す）で IME をオンにさせる（phase0 `WM_APP_IME_OPEN` と同じ。他のプロセスのウィンドウの IME は perf から操作できないため）（ASSUMPTION A-017）。日本語 IME（`0x0411` のキーボード配列）が無い環境では、`--only ime` と `ime` は終了コード 2（環境の不備）で終わる。
  - EditorProbe に `ime`（`composing`、`comp_len`、`comp_hash`、`cursor`、`caret`／`line` の物理ピクセル矩形、`enabled`）と `notice`（単位 #3 のまま）を足す。文字列そのものは返さない（原則 V）。
  - 入力ログ（単位 #2 R-11）に `WM_IME_COMPOSITION` の受信 → 描画完了の組を足し、`ime` サブコマンドがアプリ内の遅延（ASM-082 の区間）を出す（SC-003）。
  - 101 配列＋日本語 IME では `VK_OEM_3`（Ctrl+@）を送らない（単位 #1 の E04 の注記・M-034 §4.2）。IME をオンにした後に送るキーは英字・Space・数字・Enter・Esc・BackSpace だけにする。
- **Rationale**: 自動の E2E で他のアプリ（メモ帳）を操作すると、メモ帳の版・タブ機能・保存確認に左右されて不安定になる。クリップボードの内容の一致は OS の API で直接確かめる方が厳密。phase0 の方式は基準機で 30 回とも成功している。
- **Alternatives**: メモ帳を起動して SendInput で操作（不安定）／IME の操作を利用者に頼む（自動化できない）。

## R-15 性能予算（原則 I、03 §6.2）

- **Decision**:
  - 起動：新しい初期化なし（`ImeState`・クリップボードはフィールドの初期値だけ。`ImmGetContext` は IME のメッセージが来たときだけ）。`imm32.dll` は既に読み込まれている（R-01）。
  - メモリ：IME を使うと約 0.65 MB（Phase 0）→ 03 §6.2 の「予備 13 MB」で吸収（設計書に記載済み）。変換中の行のレイアウト 1 つ（数 KB）。クリップボードの内容は保持しない（貼り付けで一時的に文字列 2 つ分：UTF-16 と UTF-8。1 MB なら 3 MB 程度で、操作の後に解放）。
  - 入力経路：変換中の文字列の更新ごとに、キャレットの行の整形 1 回＋その行の描画（単位 #2 のキー入力と同じ費用）。`IMR_QUERYCHARPOSITION`（更新あたり約 9.5 回）は保持した `stops` を引くだけ。
  - exe：+約 30〜60 KB（ime.rs・clipboard.rs・core の 3 関数・メニュー）。
  - アイドル：スレッド・タイマー・ポーリングを足さない。
- **Rationale**: 03 §6.2 の枠の範囲。測定は `ime`（PWS の増加 ≤ 1 MB、遅延 p95 ≤ 16.7 ms）、`clip` の E90（1 MB ≤ 500 ms）、単位 #1 の `startup`・`idle` と exe サイズで確かめる。
