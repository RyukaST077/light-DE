# M-021 win32_window

← FNC-001、FNC-002、FNC-005、FNC-024、FNC-034、SCR-001、SCR-019、IF-008、FR-001、FR-041、FR-069、NFR-001、NFR-004、ADR-002、ADR-018、03 §6.2（起動予算）、仮置き M-06、I-01 ／ → [M-020](M-020_platform.md)、[M-022](M-022_win32_render.md)、[M-023](M-023_win32_ime.md)、M-001、M-029

## 1. 概要
メインウィンドウの作成、ウィンドウプロシージャ、メッセージループ、タイマー、DPI 変更、UI スレッドへの通知（`UiWaker`）を実装する。受け取った入力・イベントは OS に依存しない形（`WinEvent`）に変換して `WindowHandler`（`ui` 側が実装：M-029）へ渡す。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/window.rs`、`input.rs`（キー・マウスの変換）、`theme.rs`（アプリモードの取得・タイトルバー）

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_UI_WindowsAndMessaging`、`Win32_UI_HiDpi`、`Win32_Graphics_Dwm`、`Win32_Graphics_Gdi`、`Win32_System_Registry`（`RegGetValueW` のみ：I-02）、`Win32_System_Threading`）
- M-022（描画の作成・リサイズ・DPI 変更）、M-023（`WM_IME_*` の処理）

## 4. 公開メソッド/関数定義
### 4.1 `create_main_window`
#### 概要
起動手順の「ウィンドウ生成」区間（予算 10 ms：03 §6.2）。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| handler | `Box<dyn WindowHandler>` | 〇 | イベントの受け手（M-029） |
| dark | `bool` | 〇 | タイトルバーをダークにするか（M-035 で決定済みのテーマ） |
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Result<Win32Window, PlatformError>` | ウィンドウ（`Window`・`UiWaker` を実装） |
#### 処理フロー
1. `RegisterClassExW`（`CS_DBLCLKS`、背景ブラシなし、アイコンはリソース）。ウィンドウクラス名は `ULIDE.Main`（単位 #1 の実装）。
2. `MonitorFromPoint(カーソル位置)` → `GetMonitorInfoW` の作業領域の 80%（最大 1,600 × 1,000 DIP、`GetDpiForMonitor` で物理ピクセルへ）を中央に置く（07 共通 §3.1）。
3. `CreateWindowExW(WS_OVERLAPPEDWINDOW)` を **非表示のまま** 作る（仮置き M-38: 最初のフレームを描く前に表示すると白い画面が一瞬出る）。
4. `DwmSetWindowAttribute(DWMWA_USE_IMMERSIVE_DARK_MODE, dark)`。
5. `GWLP_USERDATA` に `WindowState`（handler・タイマー表など）を結び付ける。

- 単位 #20 の注記（specs/020-terminal-window、R-09）：ターミナル専用のウィンドウ用に `Win32Window::create_terminal_window(handler, dark, fonts)` を足す（`create` と同じ処理で、手順 2 の位置・大きさだけが違う）。位置は `CW_USEDEFAULT`（OS に任せる。IDE や前の専用ウィンドウにぴったり重ならない）、大きさも `CW_USEDEFAULT` で作る。大きさは 960 × 600 DIP（作業領域の 80% まで）で、作った後のウィンドウの DPI で `term_window_size(作業領域, dpi)` を計算し、`SetWindowPos(SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE)` で表示の前に 1 回だけ合わせる。作業領域は `MonitorFromWindow` のモニターのもの。
  - **順序（変えない）**：`CreateWindowExW`（非表示）→ 保持 DPI の設定（`GetDpiForWindow`、整形器の `set_dpi`）→ タイトルバー → 描画器（M-022）の作成 → 大きさの調整。大きさの調整は `WM_SIZE` をその場で送り、ハンドラーの `resized` が最初のターミナルを起動する（M-002 §4.6）。このとき DPI と描画器が未設定だと、桁数・行数が誤ったまま起動する（あるいは描けない）ので、最後に行う。
  - 作成は 1 回だけ（`create` と同様、スレッドごとのウィンドウの状態 `INNER` は 1 つ）。
  - 単体試験：`term_window_size`（96 dpi で 960 × 600、144 dpi で 1440 × 900、作業領域が小さければ 80%、DPI 0 は 96、空でも負にならない）。

### 4.2 `show_and_first_paint`
#### 概要
03 §6.2 の「1 枚目の描画（10 ms）」と「表示・アクティブ化（35 ms）」の区間。編集可能状態（NFR-001 の終点）を作る。M-022 の描画器は、M-001 の手順 6 で作成済み。
#### 処理フロー
1. 非表示のまま、先にハンドラーへ最初のクライアントサイズを `resized` で通知してから（単位 #1 の実装：レイアウトを確定させるため）、M-022 の `prerender(|r, rect| handler.paint(r, rect))` で、1 枚目を画面 1 枚分のメモリ DC に描き終える（仮置き M-38）。
2. `DwmSetWindowAttribute(DWMWA_TRANSITIONS_FORCEDISABLED, TRUE)` で DWM の表示アニメーションを止める（M-38）。
3. `ShowWindow(SW_SHOWNORMAL)`。
   - この中でウィンドウがアクティブ化される。フォーカスの設定と入力の仕組みの初期化で、Phase 0 では約 25〜35 ms かかった。
   - 表示をアクティブ化より先に行う方式（`SW_SHOWNA` の後で `SetForegroundWindow`）は使わない（M-38）。
4. `UpdateWindow`：`WM_PAINT` を同期で処理する。M-022 は表示前に描いた画面 1 枚分のメモリ DC を `BitBlt` し、その後に解放して帯状の描画に切り替える（M-022 §4.2、仮置き M-42）。
5. 最初の `WM_PAINT` の `EndPaint` の直後に、環境変数 `ULIDE_PERF_READY` があれば、その名前の名前付きイベントを `OpenEventW(EVENT_MODIFY_STATE)` → `SetEvent` → `CloseHandle`（仮置き M-06。変数が無ければ何もしない）。
6. `DwmSetWindowAttribute(DWMWA_TRANSITIONS_FORCEDISABLED, FALSE)` に戻す。最小化・最大化のアニメーションは OS の設定どおりにする。

### 4.3 `run_message_loop`
- `GetMessageW` → `TranslateMessage` → `DispatchMessageW`。アイドル時は `GetMessageW` で待つだけで、タイマー・ポーリングを持たない（NFR-004）。
- `WM_QUIT` で戻り値を返す。

### 4.4 ウィンドウプロシージャ（`WinEvent` への変換）
| メッセージ | 扱い |
| -- | -- |
| `WM_PAINT` | `BeginPaint` → M-022 の `paint_frame(hdc, rcPaint, |r, band| handler.paint(r, band))` → `EndPaint`。M-022 が無効領域を帯に分け、帯ごとに `handler.paint` を呼んで描き、転送する。`ULIDE_PERF_INPUT_LOG` があれば（M-05）、`EndPaint` の後に `GdiFlush` → QPC を取り、待っている入力の受信時刻と組にして記録する。単位 #16（specs/012-fast-full-repaint）：`ULIDE_PERF_READY` と `ULIDE_PERF_PAINT_LOG` の両方があるときだけ（`perf::prof_enabled()` の 1 回の分岐）、`BeginPaint` の前に `prof_paint_begin`（QPC・較正のループ・`QueryThreadCycleTime`）、`EndPaint` → `GdiFlush` の後に `prof_paint_end(t1, flush)` で 1 回の描き直しの段階別の記録を残す（入力ログの `done` と同じ `t1`）。`WM_KEYDOWN`・`WM_CHAR` の処理時間も記録に足す。`WM_DESTROY` で JSON Lines に書き出す（上限 10,000 件） |
| `WM_ERASEBKGND` | 1 を返す（消去しない） |
| `WM_SIZE` | M-022 のリサイズ → `handler.resized(size_dip)`（単位 #1 の実装：その後、プラットフォーム側でも全体を無効化する） |
| `WM_DPICHANGED` | 推奨矩形（`lParam`）へ `SetWindowPos` → M-022 の DPI 変更 → `handler.dpi_changed(dpi)`（FR-041）。単位 #1 では提示された矩形の適用と全体の無効化だけを行う（フォント・レイアウトの追従は単位 #2） |
| `WM_GETMINMAXINFO` | 最小 480 × 320 DIP（現在の DPI で物理ピクセルへ） |
| `WM_KEYDOWN`／`WM_SYSKEYDOWN` | `KeyEvent { vk, ctrl, shift, alt, repeat }`。`handler.key()` が処理済みを返したら 0 を返す。Alt 単独の押下→離しで他のキーを挟まなかった場合と F10 は `MenuActivate`（07 共通 §3.6）。Alt+F4・Alt+Space は `DefWindowProcW` へ。`ULIDE_PERF_INPUT_LOG` があれば（M-05）、`WM_KEYDOWN` の受信時の QPC を「待っている入力」に加える |
| `WM_CHAR` | 上位サロゲートは保持し、次の下位サロゲートと結合して `TextInput(String)`。制御文字（0x00〜0x1F、0x7F）はキーで処理済みのため捨てる |
| `WM_IME_*` | M-023 へ委譲 |
| マウス（`WM_*BUTTON*`、`WM_MOUSEMOVE`、`WM_MOUSEWHEEL`、`WM_MOUSEHWHEEL`） | 座標を DIP に変換して `MouseEvent`。クリック回数は `WM_LBUTTONDBLCLK` を 2、その後 `GetDoubleClickTime` 以内・`SM_CXDOUBLECLK` 内の 3 回目を 3 とする（仮置き M-39: Win32 は 3 回目を通知しないため、S-25 のトリプルクリックを自前で数える） |
| `WM_SETCURSOR` | クライアント領域では `handler.cursor_at(pt)`（I ビーム・左右／上下の矢印・矢印）を `SetCursor` |
| `WM_SETFOCUS`／`WM_KILLFOCUS` | `handler.focus(bool)`（IME の変換中表示を消す：IF-005 §5） |
| `WM_TIMER` | 該当タイマーを `KillTimer`（すべて 1 回だけ動くタイマー）→ `handler.timer(id)` |
| `WM_APP_NOTIFY`（`WM_APP + 1`） | `handler.notified()`（チャネルを空になるまで読む：M-002） |
| `WM_CLOSE` | `handler.close_requested()`（`app.exit`）。`DefWindowProcW` へ渡さない |
| `WM_QUERYENDSESSION` | `handler.session_ending()`（未保存タブの即時退避：仮置き S-29）→ `TRUE` |
| `WM_ENDSESSION`（`wParam=TRUE`） | 外部プロセスの終了（M-026）と退避フォルダの扱いを `handler` に任せ、戻ったら 0 |
| `WM_DESTROY` | `PostQuitMessage(0)` |

- 実装の注記（単位 #2）：
  - `WM_CHAR`：上位サロゲートを保持して結合し、0x20 未満・0x7F を捨てて `char_input` へ（R-08）。`VK_PROCESSKEY`（0xE5）の key-down／key-up は `key_down`／`key_up` に渡さない（IME が処理中：A-029）。
  - `WM_MOUSEWHEEL`／`WM_MOUSEHWHEEL`：画面座標をクライアントの DIP に直し、`MouseKind::Wheel` で渡す（Shift＋縦は `horizontal: true`）。`WM_TIMER`：`handler.timer(id)`。
  - `WM_CAPTURECHANGED`（自分以外へ移った場合）：左ボタンの `Up` を合成して `mouse` に渡した後、`capture_lost` を呼ぶ。
  - `WM_DPICHANGED` の全手順：(1) 保持 DPI を更新 → (2) 推奨矩形へ `SetWindowPos`（`SWP_NOZORDER｜SWP_NOACTIVATE`）→ (3) 描画器・テキストエンジンの `set_dpi` とレイアウトのキャッシュ・測定値の破棄 → (4) `handler.dpi_changed` → (5) 全体を無効化。単位 #1 の最小の処理（矩形の適用と無効化だけ）を完成させる（単位 #1 の A-025）。
  - 測定時だけ（`ULIDE_PERF_READY`）：ウィンドウのプロパティ `ULIDE.EditorProbe` を付け、`WM_APP + 0x50`（`wParam`＝要求側の HWND、`lParam`＝行）で `handler.probe(line)` の結果を `WM_COPYDATA`（`dwData = 0x554C4944`）で返す。送信は `SendMessageTimeoutW(SMTO_ABORTIFHUNG, 1000 ms)`（測定側が止まっても IDE が止まらない：A-017、A-029）。入力ログ（`ULIDE_PERF_INPUT_LOG`）は `WM_KEYDOWN` の受信と `WM_PAINT` の転送完了を組にする（R-11）。
  - 測定時だけ：`WM_APP + 0x51`（wParam＝DPI、lParam＝推奨矩形を i16 × 4）で `WM_DPICHANGED` と同じ処理を呼ぶ（`WM_DPICHANGED` はポインターを運ぶため別プロセスから送れない。perf の `dpi --simulate` が使う：specs/002 A-032）。
- 実装の注記（単位 #3）：
  - 後回しのダイアログ（`request_dialog`）は待ち行列（FIFO）に積み、ハンドラーの借用を外してから 1 件ずつ実行する。ダイアログの表示中は次を出さない（終わってから次を実行）。
  - `WM_APP_NOTIFY`（`WM_APP + 0x01`）→ `handler.notified()`。ハンドラーを借用中に届いた場合は、その場で呼ばず再ポストする。
  - `.opened` イベント（測定用）は `EndPaint` の直後に出す。
- 実装の注記（単位 #4：specs/004-tab-management R-09）：マウスの出入りとホバー。`WM_MOUSEMOVE` で `TrackMouseEvent(TME_LEAVE)` を一度だけ開始する（フラグ）。`track_mouse(true)` が呼ばれたときは `TME_HOVER｜TME_LEAVE`（`HOVER_DEFAULT`）。`WM_MOUSELEAVE` は最後の位置で `mouse(Leave)`、`WM_MOUSEHOVER` は `mouse(Hover)` を渡す。タイマーは使わない。
- 実装の注記（単位 #5：specs/005-clipboard-ime）：
  - 変換中の文字列の確定（仮置き I-22）：`WM_LBUTTONDOWN`／`WM_RBUTTONDOWN`／`WM_MBUTTONDOWN` と `WM_KILLFOCUS` では、ハンドラーを呼ぶ**前**に、変換中なら `ImmNotifyIME(CPS_COMPLETE)` で確定する（A-015）。controller が `complete()` を呼ぶ形にはしない。
  - `WM_SETFOCUS`／`WM_KILLFOCUS` は `handler.focus_changed(win, bool)` を呼ぶ（上表の `handler.focus` に代わる：M-020 §4.1）。`WM_IME_*` は `ime.rs`（M-023）へ委譲し、`handler.ime(win, ImeEvent)`・`ime_char_rect` に変換する。
  - `ImeControl::complete()` は後回し処理：フラグ `ime_complete` を立て、`run_deferred` の**最初**に処理する（ハンドラーの借用中に `ImmNotifyIME` を呼んで `WM_IME_*` が再入するのを避ける：A-015）。
  - 測定時だけ：`WM_APP + 0x52`（`WM_IME_OPEN`：wParam＝1 で IME をオン、0 で元に戻す。perf の `ime` と E91〜E99 が使う）。`0x51` は上の DPI の模擬（`WM_SIM_DPI`）が使っているため `0x52` にした（A-019：specs/005-clipboard-ime/assumptions.md）。
- 実装の注記（単位 #11：specs/011-recovery-errlog R-13、R-16、A-011、A-030）：
  - `WM_QUERYENDSESSION` は `handler.session_ending(win)`（M-020）を呼んでから `TRUE` を返す。ハンドラーを借用できないときは何もせず、ダイアログも出さずに `TRUE`。`WM_ENDSESSION(TRUE)` では退避をしない（ロックはプロセスの終了で外れ、退避フォルダは残る：M-014 §4.9）。
  - 測定時だけ（`ULIDE_PERF_READY`）：`WM_APP + 0x54`（内部エラーの注入。wParam 1＝画面の処理（ハンドラーの中）で `panic!`、2＝Io のワーカーで `panic!` するジョブを出す）→ `handler.perf_fault(win, wParam)`。AC-013 の内部エラー（E-901 とパニックの記録：M-015 §4.4）を決定的に再現するために使う。測定時でなければ既定の処理に渡す。`0x53` までは使用済みのため `0x54`。

### 4.5 `Window` トレイトの実装
| メソッド | 実装 |
| -- | -- |
| `invalidate(rect_dip)` | 物理ピクセルへ変換して `InvalidateRect(FALSE)` |
| `set_timer(id, ms)`／`kill_timer(id)` | `SetTimer`／`KillTimer`。タイマー ID は §5 の `TimerId` |
| `set_title(&str)` | `SetWindowTextW` |
| `capture(bool)` | `SetCapture`／`ReleaseCapture`（ドラッグ選択・分割線） |
| `dpi()` | `GetDpiForWindow`（0 なら 96：IF-008 §4） |
| `set_dark_titlebar(bool)` | `DwmSetWindowAttribute`（失敗は無視） |

### 4.6 `apps_use_light_theme`（`Display` の一部）
- IF-008 §3 の `RegGetValueW`。失敗時は `true`（ライト）。起動時に 1 回だけ呼ぶ（I-16）。

### 4.7 `Win32Waker::wake`
- `PostMessageW(hwnd, WM_APP_NOTIFY, 0, 0)`。キューに同じメッセージが既にある場合も重複して送る（受け手がチャネルを空にするので害はない）。`Send + Sync`（`HWND` の値だけを持つ）。

## 5. 内部構造 (Struct/Member)
```rust
pub const WM_APP_NOTIFY: u32 = WM_APP + 1;

#[repr(usize)]
pub enum TimerId {               // すべて 1 回だけ動く（アイドル時は 0 個：NFR-004）
    Snapshot = 1,                // 退避（TBL-003 §4、M-014）
    StatusClear = 2,             // I- の 5 秒（S-03）
    PtyResize = 3,               // 50 ms（IF-001 §3.3）
    FindDebounce = 4,            // 150 ms（S-18）
    DragAutoScroll = 5,          // ドラッグ中だけ 50 ms ごとに再設定
}

pub trait WindowHandler {
    fn paint(&mut self, r: &mut dyn Renderer, dirty: RectDip);
    fn resized(&mut self, size: SizeDip);
    fn dpi_changed(&mut self, dpi: u32);
    fn key(&mut self, e: KeyEvent) -> bool;
    fn text(&mut self, s: &str);
    fn ime(&mut self, e: ImeEvent);
    fn mouse(&mut self, e: MouseEvent);
    fn cursor_at(&self, p: PointDip) -> CursorShape;
    fn focus(&mut self, gained: bool);
    fn timer(&mut self, id: TimerId);
    fn notified(&mut self);
    fn close_requested(&mut self);
    fn session_ending(&mut self);
}

struct WindowState {
    handler: Box<dyn WindowHandler>,
    renderer: crate::render::D2dRenderer,
    ime: crate::ime::ImeState,
    pending_high_surrogate: Option<u16>,
    alt_alone: bool,
    clicks: ClickCounter,        // 3 回クリックの判定（M-39）
    dpi: u32,
}
```
- 実装の注記（単位 #1：A-017）：`WindowHandler` は `ulide-platform` の `ui` モジュールに置く（M-020 §4.1）。各メソッドは `win: &dyn Window` を引数で受け取る（`ui` が `platform-win32` に依存しないため）。上のシグネチャは概念を示し、実際の引数は `win` が加わる。
- 実装の注記（単位 #1：A-019）：`popup_menu`・`close` は、ハンドラーの借用を外した後に実行する後回し処理（deferred action）とする。`TrackPopupMenuEx`・`DestroyWindow` はメッセージを同期で送り返すため、借用中に呼ぶと再入するのを避ける。

## 6. エラーハンドリング
- `RegisterClassExW`・`CreateWindowExW` の失敗：`Internal` を返し、M-001 が `MessageBoxW` で示して終了（描画できないため：I-23 と同じ扱い）。
- ウィンドウプロシージャ内のパニックはフックでエラーログを書いて終了する（UI スレッドのパニック：00_Module_Common §1.3）。ウィンドウプロシージャを越えて巻き戻さないよう、各ハンドラ呼び出しを `catch_unwind` で囲み、捕まえたら `std::process::abort` の前にログを書く。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #1（001-app-shell-skeleton）の実装に合わせて具体化を注記（ウィンドウクラス名、show_and_first_paint、WM_SIZE・WM_DPICHANGED、A-017、A-019） | — |
| 1.2 | 2026-11-28 | 単位 #2 の実装に合わせた注記（WM_CHAR・ホイール・タイマー・WM_CAPTURECHANGED・WM_DPICHANGED の全手順・EditorProbe・入力ログ） | — |
| 1.3 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（後回しのダイアログの待ち行列、WM_APP_NOTIFY の再ポスト、.opened の位置） | — |
| 1.4 | 2026-11-29 | 単位 #5（specs/005-clipboard-ime）の実装に合わせて注記（マウス押下・WM_KILLFOCUS の前の CPS_COMPLETE、focus_changed、ime_complete の後回し、`WM_APP + 0x52` A-019） | — |
| 1.5 | 2026-11-30 | 単位 #16（specs/012-fast-full-repaint）の実装に合わせて注記：`WM_PAINT` の段階別の記録（`ULIDE_PERF_PAINT_LOG`、測定モードだけ） | — |
| 1.6 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（`WM_QUERYENDSESSION` の `session_ending`、測定時だけの `WM_APP + 0x54`＝内部エラーの注入 A-011・A-030） | — |
| 1.7 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：`create_terminal_window`（位置は OS 任せ、大きさは DPI と描画器の用意の後に 960 × 600 DIP に合わせる。§4.1 の注記） | PO（2026-12-08、specs/020 の承認） |
