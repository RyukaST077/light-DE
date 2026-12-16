//! `Win32Window`（T013）。phase0 の `run()` と `handle_message` を分解して移植したもの。
//!
//! ハンドラーは `RefCell` に入れ、借用は 1 メッセージの処理の間だけにする。借用中に再入した
//! メッセージ（`ShowWindow` 中の `WM_SIZE` など）は、パニックせずハンドラーを呼ばずに進める
//! （`WM_PAINT` は検証だけして描画の連鎖を防ぐ）。`popup_menu`・`close` は後回しの処理として積み、
//! ハンドラーの借用を外した後に実行する（research R-07、A-019）。
//!
//! 単位 #3（M-025、IF-007、contracts/platform-fs-dialogs.md §2〜§4）：`request_dialog` も同じ後回しの処理で、
//! 待ち行列（FIFO）から 1 件ずつ `dialogs::run` を実行し、結果を `WindowHandler::dialog_done` で返す。
//! ダイアログのモーダルループが配送する `WM_PAINT`・`WM_APP_NOTIFY`・`WM_APP + 0x50` には、ハンドラーの
//! 借用が無いので応答できる。ワーカーからは `UiWaker`（`WM_APP_NOTIFY` の `PostMessageW`）で UI スレッドを起こす。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;

use ulide_platform::PlatformError;
use ulide_platform::ui::*;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, HOVER_DEFAULT, MEASUREITEMSTRUCT, ODT_MENU, WM_MOUSEHOVER, WM_MOUSELEAVE,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, ReleaseCapture, SetCapture, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, PCWSTR, w};

use crate::clipboard;
use crate::dialogs;
use crate::ime::{self, ImeState};
use crate::input;
use crate::menu;
use crate::perf;
use crate::render::{GdiRenderer, internal, scale_of};
use crate::settings_dialog;
use crate::text::{Shaper, TextEngine};

/// 初期ウィンドウの大きさの上限（DIP）と、作業領域に対する割合。
const MAX_W_DIP: i32 = 1600;
const MAX_H_DIP: i32 = 1000;
/// クライアント領域の最小の大きさ（DIP）。
const MIN_W_DIP: i32 = 480;
const MIN_H_DIP: i32 = 320;

/// ワーカーの結果がチャネルにあることを UI スレッドへ知らせる（M-021：`WM_APP + 0x01`）。
pub(crate) const WM_APP_NOTIFY: u32 = 0x8000 + 0x01;

/// ダーク／ライトの背景色（ハンドラーが全体を塗るまでの下地）。
const BG_DARK: u32 = 0x1E1E1E;
const BG_LIGHT: u32 = 0xFFFFFF;

/// 実行ファイルに埋め込んだアプリケーションアイコンのグループリソース ID（`crates/app/build.rs` と一致）。
const APP_ICON_ID: u16 = 1;

/// 埋め込みアイコンを指定サイズで読み込む（`LR_SHARED` のため破棄不要）。
/// アイコンを持たないテストバイナリ等では `HICON::default()`（なし）を返す。
unsafe fn load_app_icon(hinst: HINSTANCE, cx: i32, cy: i32) -> HICON {
    unsafe {
        LoadImageW(
            Some(hinst),
            PCWSTR(APP_ICON_ID as usize as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_SHARED,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// 純粋な補助

/// 作業領域 `(left, top, right, bottom)` の 80%（最大 1,600 × 1,000 DIP）を中央に置いた
/// 外形 `(x, y, w, h)` px。
pub(crate) fn initial_rect(work: (i32, i32, i32, i32), dpi: u32) -> (i32, i32, i32, i32) {
    let dpi = if dpi == 0 { 96 } else { dpi as i32 };
    let (ww, wh) = (work.2 - work.0, work.3 - work.1);
    let w = (ww * 8 / 10).min(MAX_W_DIP * dpi / 96);
    let h = (wh * 8 / 10).min(MAX_H_DIP * dpi / 96);
    (work.0 + (ww - w) / 2, work.1 + (wh - h) / 2, w, h)
}

/// ターミナル専用のウィンドウの既定の大きさ（DIP：020 R-09）。
const TERM_W_DIP: i32 = 960;
const TERM_H_DIP: i32 = 600;

/// ターミナル専用のウィンドウの外形の大きさ `(w, h)` px：960 × 600 DIP。作業領域の 80% を超えない。
/// `dpi` は作った後のウィンドウの DPI。
pub(crate) fn term_window_size(work: (i32, i32, i32, i32), dpi: u32) -> (i32, i32) {
    let dpi = if dpi == 0 { 96 } else { dpi as i32 };
    let (ww, wh) = (work.2 - work.0, work.3 - work.1);
    (
        (TERM_W_DIP * dpi / 96).min(ww * 8 / 10).max(0),
        (TERM_H_DIP * dpi / 96).min(wh * 8 / 10).max(0),
    )
}

/// 矩形 DIP → 無効化する px 矩形（外側に丸める）。
pub(crate) fn invalid_rect_px(r: RectDip, scale: f32) -> RECT {
    RECT {
        left: (r.x * scale).floor() as i32,
        top: (r.y * scale).floor() as i32,
        right: (r.right() * scale).ceil() as i32,
        bottom: (r.bottom() * scale).ceil() as i32,
    }
}

/// `SPI_GETWHEELSCROLLLINES` の結果：取得に失敗したら 3、`WHEEL_PAGESCROLL`（u32::MAX）などはそのまま。
pub(crate) fn wheel_lines_or_default(ok: bool, v: u32) -> u32 {
    if ok { v } else { 3 }
}

/// `WM_APP + 0x50` の `lParam`（1 始まりの行番号。0 または負は「行の情報なし」）。
pub(crate) fn probe_line(lp: isize) -> usize {
    lp.max(0) as usize
}

/// `GetQueueStatus` の戻り値の上位 16 ビット（キューにある種類）が 0 でなければ真。
pub(crate) fn input_pending_from_status(status: u32) -> bool {
    (status >> 16) != 0
}

/// `WM_DPICHANGED` の `wParam` の下位 16 ビット（新しい X 方向の DPI）。
pub(crate) fn dpi_from_wparam(wp: usize) -> u32 {
    (wp & 0xFFFF) as u32
}

fn guard<R>(f: impl FnOnce() -> R) -> R {
    // extern "system" の境界をまたいで巻き戻すと未定義動作になる（R-11、A-024）
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| std::process::abort())
}

fn cursor_slot(c: CursorShape) -> usize {
    match c {
        CursorShape::Arrow => 0,
        CursorShape::SizeWE => 1,
        CursorShape::SizeNS => 2,
        CursorShape::IBeam => 3,
    }
}

// ---------------------------------------------------------------------------

/// ウィンドウプロシージャとハンドラーが共有する状態（このスレッドだけ）。
struct Inner {
    hwnd: Cell<HWND>,
    handler: RefCell<Box<dyn WindowHandler>>,
    renderer: RefCell<Option<GdiRenderer>>,
    /// 後回しの処理（`popup_menu`／`close`／`request_dialog`）
    popup: RefCell<Option<(PopupMenu, MenuStyle)>>,
    close: Cell<bool>,
    /// 表示待ちのダイアログ（FIFO、1 件ずつ：S-49）
    dialogs: RefCell<VecDeque<DialogRequest>>,
    /// ダイアログのモーダルループの中か（再入して次の 1 件を始めない）
    dialog_active: Cell<bool>,
    /// `signal_opened` 済みで、次の `EndPaint` の後に `.opened` を立てる（測定時だけ）
    opened_pending: Cell<bool>,
    /// 最後の読み込みの結果を受け取った QPC（測定時だけ。0＝未記録）
    load_done_qpc: Cell<i64>,
    /// `Window::mark_perf` の要求と記録（測定時だけ使う：単位 #8）
    perf_marks: perf::PerfMarks,
    /// 最初の `EndPaint` を済ませたか（`ULIDE_PERF_READY` を 1 回だけ送る）
    painted: Cell<bool>,
    /// 直近の `WM_SYSKEYDOWN` をハンドラーが処理したか（`WM_SYSCHAR` の既定のビープを抑える）
    sys_handled: Cell<bool>,
    /// ハンドラーに最後に伝えたクライアントの大きさ（px）
    last_size: Cell<(u32, u32)>,
    cursors: [Cell<Option<HCURSOR>>; 4],
    /// 保持している DPI（`Window::dpi` の唯一の出どころ。0＝作成中で未設定）。
    /// 作成後に `GetDpiForWindow`、以降は `WM_DPICHANGED` の `wParam` だけで更新する
    dpi: Cell<u32>,
    /// `GdiRenderer` と共有するテキストエンジン（`Window::shaper` の実体）
    shaper: Shaper,
    /// `WM_CHAR` の上位サロゲート（下位サロゲートが来るまで保持）
    high_surrogate: Cell<Option<u16>>,
    /// `TrackMouseEvent` で `WM_MOUSELEAVE` を待っている最中か（1 回きりの要求の二重発行を避ける）
    mouse_tracking: Cell<bool>,
    /// 最後に見たマウスの位置（DIP）。`WM_MOUSELEAVE` は座標を持たないので `Leave` の `pos` に使う
    last_mouse: Cell<PointDip>,
    /// 測定時だけ（`ULIDE_PERF_READY`・`ULIDE_PERF_INPUT_LOG` の両方があるとき）
    input_log: RefCell<Option<perf::InputLog>>,
    /// `ULIDE_PERF_READY` があるか（`WM_APP + 0x50` に応答するか）
    probe_enabled: bool,
    /// IME の状態（単位 #5：data-model §6）。`ImeState` の関数は借用を短く保つ（ime.rs の冒頭）
    ime: RefCell<ImeState>,
    /// `ImeControl::complete()` の後回しの印（`run_deferred` で `CPS_COMPLETE`：R-07）
    ime_complete: Cell<bool>,
}

thread_local! {
    static INNER: RefCell<Option<Rc<Inner>>> = const { RefCell::new(None) };
}

impl Inner {
    fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    fn scale(&self) -> f32 {
        scale_of(Window::dpi(self))
    }

    /// 保持 DPI。作成中（未設定）は `GetDpiForWindow` を使う。
    fn dpi_or_query(&self) -> u32 {
        match self.dpi.get() {
            0 => match unsafe { GetDpiForWindow(self.hwnd()) } {
                0 => 96,
                d => d,
            },
            d => d,
        }
    }

    fn client_px(&self) -> (u32, u32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd(), &mut rc);
        }
        (
            (rc.right - rc.left).max(0) as u32,
            (rc.bottom - rc.top).max(0) as u32,
        )
    }

    /// `TrackMouseEvent`（R-09）。`hover`＝`TME_HOVER` も要求する。成功したら追跡中の印を立てる。
    fn request_track(&self, hover: bool) {
        let mut flags = TME_LEAVE;
        if hover {
            flags |= TME_HOVER;
        }
        let mut t = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: flags,
            hwndTrack: self.hwnd(),
            dwHoverTime: if hover { HOVER_DEFAULT } else { 0 },
        };
        // SAFETY: `t` はこの呼び出しの間だけ有効なローカル変数で、`cbSize` は構造体の大きさ。
        // `hwndTrack` はこのスレッドが作った自分のウィンドウ。
        if unsafe { TrackMouseEvent(&mut t) }.is_ok() {
            self.mouse_tracking.set(true);
        }
    }

    /// 変換中か（`KeyEvent.composing`）。借用中（再入）なら false。
    fn composing(&self) -> bool {
        self.ime.try_borrow().is_ok_and(|s| s.composing)
    }

    /// 変換中なら `CPS_COMPLETE`。呼ぶ前に `ImeState` の借用は外れている（同期で `WM_IME_*` が再入する）。
    fn complete_composition(&self) {
        if self.composing() {
            ime::notify_complete(self.hwnd());
        }
    }

    fn cursor(&self, c: CursorShape) -> Option<HCURSOR> {
        let slot = &self.cursors[cursor_slot(c)];
        if slot.get().is_none() {
            let id = match c {
                CursorShape::Arrow => IDC_ARROW,
                CursorShape::SizeWE => IDC_SIZEWE,
                CursorShape::SizeNS => IDC_SIZENS,
                CursorShape::IBeam => IDC_IBEAM,
            };
            slot.set(unsafe { LoadCursorW(None, id) }.ok());
        }
        slot.get()
    }
}

impl Window for Inner {
    fn invalidate(&self, rect: Option<RectDip>) {
        unsafe {
            match rect {
                None => {
                    let _ = InvalidateRect(Some(self.hwnd()), None, false);
                }
                Some(r) => {
                    let rc = invalid_rect_px(r, self.scale());
                    let _ = InvalidateRect(Some(self.hwnd()), Some(&rc), false);
                }
            }
        }
    }

    fn client_size(&self) -> SizeDip {
        let (w, h) = self.client_px();
        let s = self.scale();
        SizeDip {
            w: w as f32 / s,
            h: h as f32 / s,
        }
    }

    fn dpi(&self) -> u32 {
        match self.dpi.get() {
            0 => 96,
            d => d,
        }
    }

    fn set_title(&self, s: &str) {
        let wide: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let _ = SetWindowTextW(self.hwnd(), PCWSTR(wide.as_ptr()));
        }
    }

    fn set_cursor(&self, c: CursorShape) {
        if let Some(h) = self.cursor(c) {
            unsafe { SetCursor(Some(h)) };
        }
    }

    fn capture(&self, on: bool) {
        unsafe {
            if on {
                SetCapture(self.hwnd());
            } else {
                let _ = ReleaseCapture();
            }
        }
    }

    fn set_dark_titlebar(&self, dark: bool) {
        crate::theme::set_dark_titlebar(self.hwnd(), dark);
        if let Ok(mut r) = self.renderer.try_borrow_mut()
            && let Some(r) = r.as_mut()
        {
            r.set_bg(Color(if dark { BG_DARK } else { BG_LIGHT }));
        }
    }

    fn popup_menu(&self, m: PopupMenu, style: MenuStyle) {
        *self.popup.borrow_mut() = Some((m, style));
    }

    fn close(&self) {
        self.close.set(true);
    }

    fn shaper(&self) -> &dyn TextShaper {
        &self.shaper
    }

    fn set_fonts(&self, f: &FontConfig) {
        // 再描画の指示は呼び出し側の仕事
        if let Ok(mut e) = self.shaper.0.try_borrow_mut() {
            e.set_fonts(f);
        }
    }

    fn set_timer(&self, id: TimerId, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd()), id as usize, ms, None);
        }
    }

    fn kill_timer(&self, id: TimerId) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), id as usize);
        }
    }

    fn track_mouse(&self, hover: bool) {
        self.request_track(hover);
    }

    fn double_click_ms(&self) -> u32 {
        unsafe { GetDoubleClickTime() }
    }

    fn double_click_size(&self) -> SizeDip {
        let dpi = Window::dpi(self);
        let s = self.scale();
        let (cx, cy) = unsafe {
            (
                GetSystemMetricsForDpi(SM_CXDOUBLECLK, dpi),
                GetSystemMetricsForDpi(SM_CYDOUBLECLK, dpi),
            )
        };
        SizeDip {
            w: cx as f32 / s,
            h: cy as f32 / s,
        }
    }

    fn request_dialog(&self, req: DialogRequest) {
        self.dialogs.borrow_mut().push_back(req);
    }

    fn waker(&self) -> Arc<dyn UiWaker> {
        Arc::new(Win32Waker {
            hwnd: self.hwnd().0 as isize,
        })
    }

    /// 入力メッセージ（キー・マウス）がキューに待っているか（`GetQueueStatus` の上位 16 ビット＝キューにある種類）。
    fn input_pending(&self) -> bool {
        input_pending_from_status(unsafe { GetQueueStatus(QS_INPUT) })
    }

    fn signal_opened(&self) {
        // 測定時（ULIDE_PERF_READY あり）だけ。次の描画が必ず起きるよう無効化もしておく
        if self.probe_enabled {
            self.opened_pending.set(true);
            Window::invalidate(self, None);
        }
    }

    fn mark_perf(&self, m: PerfMark) {
        // 測定時（ULIDE_PERF_READY あり）だけ。次の EndPaint の直後に QPC を記録する
        if self.probe_enabled {
            self.perf_marks.request(m);
        }
    }

    fn mark_load_done(&self) {
        if self.probe_enabled {
            self.load_done_qpc.set(perf::qpc_now());
        }
    }

    fn clipboard(&self) -> &dyn Clipboard {
        self
    }

    fn ime(&self) -> &dyn ImeControl {
        self
    }

    fn wheel_scroll_lines(&self) -> u32 {
        let mut lines = 0u32;
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some(&mut lines as *mut u32 as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        wheel_lines_or_default(ok, lines)
    }
}

/// `Window::clipboard` の実体：所有ウィンドウはこのウィンドウ（`clipboard.rs` の関数を呼ぶだけ）。
impl Clipboard for Inner {
    fn get_text(&self) -> Result<Option<String>, PlatformError> {
        clipboard::get_text(self.hwnd())
    }

    fn set_text(&self, s: &str) -> Result<(), PlatformError> {
        clipboard::set_text(self.hwnd(), s)
    }
}

/// `Window::ime` の実体。`complete` は印を立てるだけ（ハンドラーの中から同期で `ImmNotifyIME` を呼ぶと、
/// 届く確定文字列が再入で捨てられる：R-07）。
impl ImeControl for Inner {
    fn set_caret(&self, caret: RectDip, line: RectDip) {
        let dpi = Window::dpi(self);
        ImeState::set_caret(
            &self.ime,
            self.hwnd(),
            ime::rect_to_px(caret, dpi),
            ime::rect_to_px(line, dpi),
        );
    }

    fn complete(&self) {
        self.ime_complete.set(true);
    }

    fn enable(&self, on: bool) {
        ImeState::enable(&self.ime, self.hwnd(), on);
    }
}

/// `Window::waker` の実体：どのスレッドからでも `WM_APP_NOTIFY` を投げる。ウィンドウ破棄後の失敗は無視する。
/// `HWND` は `Send` でないので `isize` で持つ。
struct Win32Waker {
    hwnd: isize,
}

impl UiWaker for Win32Waker {
    fn wake(&self) {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut c_void)),
                WM_APP_NOTIFY,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// ハンドラーを呼ぶ。借用中（再入）なら呼ばずに None。
fn with_handler<R>(
    inner: &Inner,
    f: impl FnOnce(&mut dyn WindowHandler, &dyn Window) -> R,
) -> Option<R> {
    let mut g = inner.handler.try_borrow_mut().ok()?;
    Some(guard(|| f(&mut **g, inner)))
}

/// 後回しの処理（`popup_menu`・`request_dialog`・`close`）を、ハンドラーの借用を外した状態で実行する。
/// 借用中（再入）・ダイアログのモーダルループの中なら何もしない（外側の呼び出しが実行する）。
/// ダイアログは待ち行列から 1 件ずつ（FIFO）：結果を `dialog_done` で返してから次を出す（S-49）。
fn run_deferred(inner: &Inner) {
    loop {
        if inner.dialog_active.get() || inner.handler.try_borrow_mut().is_err() {
            return;
        }
        // 変換中の文字列の確定（popup・close・ダイアログより前：確定文字列は元のタブ・位置へ届く）
        if inner.ime_complete.replace(false) {
            ImeState::complete(&inner.ime, inner.hwnd());
        }
        let popup = inner.popup.borrow_mut().take();
        if let Some((menu, style)) = popup {
            let outcome = menu::run_popup(inner.hwnd(), &menu, &style, Window::dpi(inner));
            with_handler(inner, |h, w| h.menu_result(w, outcome));
            continue;
        }
        let req = inner.dialogs.borrow_mut().pop_front();
        if let Some(req) = req {
            let tag = req.tag();
            // 表示中は WM_PAINT・WM_APP_NOTIFY・probe が（借用なしで）配送される
            inner.dialog_active.set(true);
            let result = guard(|| match &req {
                // 設定画面：ダイアログ手続きから（借用を外した）ハンドラーを呼ぶ
                DialogRequest::Settings { form, texts, .. } => {
                    settings_dialog::run(inner.hwnd(), form, texts, &|c| {
                        with_handler(inner, |h, w| match c {
                            settings_dialog::Call::Apply(f) => h.settings_apply(w, f),
                            settings_dialog::Call::Reset => h.settings_reset(w),
                        })
                    })
                }
                _ => dialogs::run(inner.hwnd(), &req),
            });
            inner.dialog_active.set(false);
            with_handler(inner, |h, w| h.dialog_done(w, tag, result));
            continue;
        }
        if inner.close.replace(false) {
            unsafe {
                let _ = DestroyWindow(inner.hwnd());
            }
        }
        return;
    }
}

// ---------------------------------------------------------------------------
// ウィンドウプロシージャ

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let inner = INNER.with(|c| c.borrow().clone());
    let Some(inner) = inner else {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    if inner.hwnd.get().0.is_null() {
        inner.hwnd.set(hwnd);
    }
    let r = guard(|| handle(&inner, hwnd, msg, wp, lp));
    run_deferred(&inner);
    r
}

fn def(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn handle(inner: &Inner, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            // 測定時だけ（ULIDE_PERF_PAINT_LOG）：入口の時刻・較正・サイクル数
            let prof = perf::prof_enabled();
            if prof {
                perf::prof_paint_begin();
            }
            // 無効領域（BeginPaint の前に取る。離れた 2 か所の無効化で間の帯を描かないため：render.rs）
            // SAFETY: 空の領域を作って無効領域を写す。EndPaint の後に解放する。
            let rgn = unsafe { CreateRectRgn(0, 0, 0, 0) };
            let update = (!rgn.is_invalid()
                && unsafe { GetUpdateRgn(hwnd, rgn, false) } == COMPLEXREGION)
                .then_some(rgn);
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let painted = on_paint(inner, hdc, ps.rcPaint, update);
            // 再入で描けなかったときも検証する（描画の連鎖を防ぐ）
            unsafe {
                let _ = EndPaint(hwnd, &ps);
                if !rgn.is_invalid() {
                    let _ = DeleteObject(rgn.into());
                }
            }
            // 測定時だけ：mark_perf で待っている印に、EndPaint の直後の QPC を記録する（描けたときだけ）
            if painted {
                inner.perf_marks.on_painted(perf::qpc_now);
            }
            // 測定時だけ：EndPaint → GdiFlush の後の時刻を、待っている入力と組にする
            if prof {
                // 段階の記録があるときは GdiFlush を 1 回にまとめ、同じ時刻を記録の t1 と入力ログに使う
                let f0 = perf::qpc_now();
                unsafe {
                    let _ = GdiFlush();
                }
                let t1 = perf::qpc_now();
                if let Ok(mut log) = inner.input_log.try_borrow_mut()
                    && let Some(log) = log.as_mut()
                {
                    log.on_painted_at(t1);
                }
                perf::prof_paint_end(t1, t1 - f0);
            } else if let Ok(mut log) = inner.input_log.try_borrow_mut()
                && let Some(log) = log.as_mut()
            {
                log.on_painted();
            }
            if !inner.painted.replace(true) {
                perf::signal_ready();
            }
            // 測定時だけ：signal_opened の後の最初の描画（EndPaint の直後）で `.opened` を立てる（M-54）
            if painted && inner.opened_pending.replace(false) {
                perf::signal_opened();
            }
            LRESULT(0)
        }
        WM_APP_NOTIFY => {
            // ワーカーの結果がチャネルにある。借用中（再入）で渡せなかったときは、通知を失わないよう投げ直す
            if with_handler(inner, |h, w| h.notified(w)).is_none() {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_APP_NOTIFY, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1), // 背景は WM_PAINT で塗る（ちらつき防止）
        WM_SIZE => {
            if wp.0 as u32 != SIZE_MINIMIZED {
                on_size(inner);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            // クライアントの最小（480×320 DIP）に対応する外形
            let dpi = inner.dpi_or_query();
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: MIN_W_DIP * dpi as i32 / 96,
                bottom: MIN_H_DIP * dpi as i32 / 96,
            };
            unsafe {
                let _ = AdjustWindowRectExForDpi(
                    &mut rc,
                    WS_OVERLAPPEDWINDOW,
                    false,
                    WINDOW_EX_STYLE(0),
                    dpi,
                );
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                mmi.ptMinTrackSize = POINT {
                    x: rc.right - rc.left,
                    y: rc.bottom - rc.top,
                };
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            on_dpi_changed(inner, hwnd, dpi_from_wparam(wp.0), lp);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // 測定時だけ：受信時刻を記録（分岐 1 回。変数が無ければ None）
            if let Ok(mut log) = inner.input_log.try_borrow_mut()
                && let Some(log) = log.as_mut()
            {
                log.on_key();
            }
            if perf::prof_enabled() {
                let k0 = perf::qpc_now();
                perf::prof_key_recv(k0);
                let r = on_key_down(inner, hwnd, msg, wp, lp);
                perf::prof_key_add(perf::qpc_now() - k0);
                return r;
            }
            on_key_down(inner, hwnd, msg, wp, lp)
        }
        WM_KEYUP | WM_SYSKEYUP => {
            let mut e = input::key_event(wp, lp);
            e.composing = inner.composing();
            if input::is_process_key(e.vk) {
                return def(hwnd, msg, wp, lp);
            }
            let handled = with_handler(inner, |h, w| h.key_up(w, e)).unwrap_or(false);
            if handled || input::always_handled(e.vk) {
                LRESULT(0)
            } else {
                def(hwnd, msg, wp, lp)
            }
        }
        WM_CHAR => {
            let k0 = perf::prof_enabled().then(perf::qpc_now);
            // サロゲートペアを結合し、0x20 未満・0x7F を捨てて渡す（R-08）
            let (high, c) = input::assemble_char(inner.high_surrogate.get(), wp.0 as u16);
            inner.high_surrogate.set(high);
            if let Some(c) = c {
                let mut buf = [0u8; 4];
                let text: &str = c.encode_utf8(&mut buf);
                with_handler(inner, |h, w| h.char_input(w, text));
            }
            if let Some(k0) = k0 {
                perf::prof_key_add(perf::qpc_now() - k0);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            // lParam は画面座標
            let (x, y) = input::lparam_point(lp.0);
            let mut pt = POINT { x, y };
            if unsafe { ScreenToClient(hwnd, &mut pt) }.as_bool() {
                let pos = input::point_dip(pt.x, pt.y, inner.scale());
                let e = input::wheel_event(msg, wp.0, pos, input::message_time());
                with_handler(inner, |h, w| h.mouse(w, e));
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            with_handler(inner, |h, w| h.focus_changed(w, true));
            def(hwnd, msg, wp, lp)
        }
        WM_KILLFOCUS => {
            // 変換中なら、ハンドラーに伝える前に確定させる（確定文字列は同期で届く：R-07・R-12、A-004）
            inner.complete_composition();
            with_handler(inner, |h, w| h.focus_changed(w, false));
            def(hwnd, msg, wp, lp)
        }
        // IME（M-023）。`WM_IME_NOTIFY` は既定の処理（候補ウィンドウは IME が描く）
        WM_IME_SETCONTEXT => ime::on_setcontext(hwnd, msg, wp, lp),
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION | WM_IME_REQUEST => {
            on_ime(inner, hwnd, msg, wp, lp)
        }
        WM_TIMER => {
            let id = wp.0 as TimerId;
            with_handler(inner, |h, w| h.timer(w, id));
            LRESULT(0)
        }
        WM_SYSCHAR => {
            // ハンドラーが処理した Alt+文字は、既定のビープを鳴らさない
            if inner.sys_handled.get() {
                LRESULT(0)
            } else {
                def(hwnd, msg, wp, lp)
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK | WM_MOUSEMOVE
        | WM_MOUSEHOVER => {
            if msg == WM_MOUSEMOVE && !inner.mouse_tracking.get() {
                // ウィンドウに入った最初の移動で `WM_MOUSELEAVE` を要求する（R-09。1 回きり）
                inner.request_track(false);
            }
            // 変換中の文字列は、マウスの押下をハンドラーに渡す前に確定させる（R-07、I-22）
            if matches!(
                msg,
                WM_LBUTTONDOWN
                    | WM_LBUTTONDBLCLK
                    | WM_RBUTTONDOWN
                    | WM_RBUTTONDBLCLK
                    | WM_MBUTTONDOWN
                    | WM_MBUTTONDBLCLK
            ) {
                inner.complete_composition();
            }
            if let Some(e) = input::mouse_event(msg, wp, lp, inner.scale()) {
                if matches!(e.kind, MouseKind::Move | MouseKind::Hover) {
                    inner.last_mouse.set(e.pos);
                }
                with_handler(inner, |h, w| h.mouse(w, e));
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            inner.mouse_tracking.set(false);
            let e = input::leave_event(inner.last_mouse.get(), input::message_time());
            with_handler(inner, |h, w| h.mouse(w, e));
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // ドラッグ中にキャプチャーを失った（Alt+Tab 等）：WM_LBUTTONUP が来ないので、
            // 左ボタンの離しとしてハンドラーに伝え、分割線のドラッグを終わらせる。
            if lp.0 != hwnd.0 as isize {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                let s = inner.scale();
                let e = MouseEvent {
                    kind: MouseKind::Up,
                    button: MouseButton::Left,
                    pos: PointDip {
                        x: pt.x as f32 / s,
                        y: pt.y as f32 / s,
                    },
                    ctrl: false,
                    shift: false,
                    time_ms: input::message_time(),
                };
                with_handler(inner, |h, w| h.mouse(w, e));
                with_handler(inner, |h, w| h.capture_lost(w));
            }
            LRESULT(0)
        }
        perf::WM_PROBE => {
            // 測定時だけ（perf-cli.md §3）。変数が無いときは無視する
            if inner.probe_enabled && on_probe(inner, hwnd, wp, lp) {
                LRESULT(1)
            } else {
                LRESULT(0)
            }
        }
        perf::WM_IME_OPEN => {
            // 測定時だけ：IME のオン（wParam 1）／元に戻す（0）（A-017、A-019）
            match perf::ime_open_arg(inner.probe_enabled, wp.0) {
                Some(on) => LRESULT(isize::from(ImeState::perf_open(&inner.ime, hwnd, on))),
                None => LRESULT(0),
            }
        }
        perf::WM_FORCE_WATCH_OVERFLOW => {
            if inner.probe_enabled && wp.0 == 1 {
                with_handler(inner, |handler, _| handler.perf_force_overflow());
                LRESULT(1)
            } else {
                LRESULT(0)
            }
        }
        perf::WM_SIM_DPI => {
            // 測定時だけ：WM_DPICHANGED は別プロセスから送れない（ポインターを運ぶため）ので、
            // wParam＝DPI、lParam＝推奨矩形（i16 × 4）を受けて同じ処理を呼ぶ（A-032）
            match perf::sim_dpi_args(inner.probe_enabled, wp.0, lp.0) {
                Some((dpi, rc)) => {
                    on_dpi_changed(inner, hwnd, dpi, LPARAM(&rc as *const RECT as isize));
                    LRESULT(1)
                }
                None => LRESULT(0),
            }
        }
        perf::WM_PERF_FAULT => {
            // 測定時だけ：故障の注入（A-011）。測定時でなければ既定の処理
            if inner.probe_enabled {
                with_handler(inner, |h, w| h.perf_fault(w, wp.0 as u32));
                LRESULT(0)
            } else {
                def(hwnd, msg, wp, lp)
            }
        }
        perf::WM_PERF_TERM => {
            // 測定時だけ：ターミナルの測定の入口（単位 #12。wParam 1＝次の起動を失敗させる）。測定時でなければ既定の処理
            if inner.probe_enabled {
                with_handler(inner, |h, _| h.perf_term(wp.0 as u32));
                LRESULT(0)
            } else {
                def(hwnd, msg, wp, lp)
            }
        }
        WM_QUERYENDSESSION => {
            // セッションの終了の前の退避（R-13）。借用できなければ何もせず、ダイアログも出さずに TRUE
            with_handler(inner, |h, w| h.session_ending(w));
            LRESULT(1)
        }
        WM_SETCURSOR => {
            if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                let mut pt = POINT::default();
                let ok = unsafe {
                    GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool()
                };
                let shape = if ok {
                    let p = input::point_dip(pt.x, pt.y, inner.scale());
                    inner
                        .handler
                        .try_borrow()
                        .ok()
                        .map(|h| guard(|| h.cursor_at(p)))
                } else {
                    None
                };
                if let Some(h) = shape.and_then(|s| inner.cursor(s)) {
                    unsafe { SetCursor(Some(h)) };
                    return LRESULT(1);
                }
            }
            def(hwnd, msg, wp, lp)
        }
        WM_MEASUREITEM => {
            let mis = unsafe { &mut *(lp.0 as *mut MEASUREITEMSTRUCT) };
            if mis.CtlType == ODT_MENU && menu::measure(hwnd, mis) {
                return LRESULT(1);
            }
            def(hwnd, msg, wp, lp)
        }
        WM_DRAWITEM => {
            let dis = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
            if dis.CtlType == ODT_MENU && menu::draw(dis) {
                return LRESULT(1);
            }
            def(hwnd, msg, wp, lp)
        }
        WM_MENUCHAR => {
            // オーナードローのメニューのアクセスキー（MNC_EXECUTE = 2）
            let ch = char::from_u32((wp.0 & 0xFFFF) as u32).unwrap_or(' ');
            match menu::find_accel(ch) {
                Some(i) => LRESULT(((2 << 16) | (i & 0xFFFF)) as isize),
                None => def(hwnd, msg, wp, lp),
            }
        }
        WM_CLOSE => {
            // DefWindowProc（＝DestroyWindow）には渡さない。閉じるかどうかはハンドラーが決める
            with_handler(inner, |h, w| h.close_requested(w));
            LRESULT(0)
        }
        WM_DESTROY => {
            inner.dialogs.borrow_mut().clear();
            perf::remove_render_backend(hwnd);
            if inner.probe_enabled {
                perf::remove_editor_probe(hwnd);
            }
            if let Ok(log) = inner.input_log.try_borrow()
                && let Some(log) = log.as_ref()
            {
                log.write();
            }
            perf::prof_write();
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => def(hwnd, msg, wp, lp),
    }
}

/// `WM_KEYDOWN`／`WM_SYSKEYDOWN` の処理（入力ログの記録の後）。
fn on_key_down(inner: &Inner, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let mut e = input::key_event(wp, lp);
    e.composing = inner.composing();
    if input::is_process_key(e.vk) {
        // IME が処理中のキー：エディタには渡さない（R-08）
        return def(hwnd, msg, wp, lp);
    }
    let handled = with_handler(inner, |h, w| h.key_down(w, e)).unwrap_or(false);
    let always = input::always_handled(e.vk);
    if msg == WM_SYSKEYDOWN {
        inner.sys_handled.set(handled || always);
    }
    if handled || always {
        LRESULT(0)
    } else {
        def(hwnd, msg, wp, lp)
    }
}

/// `WM_IME_STARTCOMPOSITION`／`COMPOSITION`／`ENDCOMPOSITION`／`REQUEST`。`ImeState` は借用しないまま
/// ハンドラーを呼ぶ（ハンドラーは `ime().set_caret()` を呼ぶ）。確定・変換中の通知は `WindowHandler::ime` へ。
fn on_ime(inner: &Inner, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_IME_COMPOSITION
        && let Ok(mut log) = inner.input_log.try_borrow_mut()
        && let Some(log) = log.as_mut()
    {
        log.on_ime_composition(); // 測定時だけ（kind = 1）
    }
    let r = ImeState::handle_message(
        &inner.ime,
        hwnd,
        msg,
        wp,
        lp,
        &mut |ev| {
            with_handler(inner, |h, w| h.ime(w, ev));
        },
        // 保持した整形結果を引くだけ（`&self`）。借用中（再入）なら答えなし
        &|byte| {
            inner
                .handler
                .try_borrow()
                .ok()
                .and_then(|h| guard(|| h.ime_char_rect(byte)))
        },
        Window::dpi(inner),
    );
    r.unwrap_or_else(|| def(hwnd, msg, wp, lp))
}

/// 描けたら true。再入（借用中）で描かなかったときは false。
fn on_paint(inner: &Inner, hdc: HDC, rc: RECT, update: Option<HRGN>) -> bool {
    // 再入のときは描かない（検証だけ）
    let Ok(mut handler) = inner.handler.try_borrow_mut() else {
        return false;
    };
    let Ok(mut renderer) = inner.renderer.try_borrow_mut() else {
        return false;
    };
    let Some(renderer) = renderer.as_mut() else {
        return false;
    };
    let dpi = Window::dpi(inner);
    let r = renderer.paint_frame(hdc, rc, update, dpi, &mut |r, dirty| {
        handler.paint(inner, r, dirty)
    });
    if let Err(e) = r {
        crate::debug_out(&format!("ULIDE: paint failed: {e}"));
    }
    true
}

fn on_size(inner: &Inner) {
    let (w, h) = inner.client_px();
    if let Ok(mut r) = inner.renderer.try_borrow_mut()
        && let Some(r) = r.as_mut()
    {
        r.resize(w, h);
    }
    notify_size(inner);
    // 大きさが変わると配置が変わる。CS_HREDRAW／CS_VREDRAW は使わないので、全体を無効化する
    Window::invalidate(inner, None);
}

/// クライアントの大きさが前回伝えたものと違えば、ハンドラーに伝える。
fn notify_size(inner: &Inner) {
    let now = inner.client_px();
    if inner.last_size.get() == now {
        return;
    }
    let size = Window::client_size(inner);
    if with_handler(inner, |h, w| h.resized(w, size)).is_some() {
        inner.last_size.set(now);
    }
}

/// `WM_DPICHANGED`（R-07、T047）：(1) 保持 DPI を更新 → (2) 推奨矩形へ `SetWindowPos` →
/// (3) `GdiRenderer::set_dpi` とレイアウトのキャッシュ・フォントの測定値の更新 →
/// (4) `handler.dpi_changed` → (5) 全体を無効化。
fn on_dpi_changed(inner: &Inner, hwnd: HWND, dpi: u32, lp: LPARAM) {
    if dpi == 0 {
        return;
    }
    // (1) 以降の WM_SIZE・paint・shaper は、すべてこの値を見る
    inner.dpi.set(dpi);
    // (2) 中で届く WM_SIZE は、借用が各メッセージの間だけなのでそのまま処理される
    if lp.0 != 0 {
        let rc = unsafe { &*(lp.0 as *const RECT) };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    // (3) 描画面の作り直しに失敗したときは前の描画面で描き続ける（GdiRenderer::set_dpi 内）
    match inner.shaper.0.try_borrow_mut() {
        Ok(mut e) => e.set_dpi(dpi),
        Err(_) => crate::debug_out("ULIDE: text engine busy at WM_DPICHANGED"),
    }
    if let Ok(mut r) = inner.renderer.try_borrow_mut()
        && let Some(r) = r.as_mut()
    {
        r.set_dpi(dpi);
    }
    // (4)
    with_handler(inner, |h, w| h.dpi_changed(w, dpi));
    // モニター倍率に合わせてタイトルバー・タスクバーのアイコンも更新する
    unsafe {
        if let Ok(hinst) = GetModuleHandleW(None) {
            let hinst: HINSTANCE = hinst.into();
            let big = load_app_icon(
                hinst,
                GetSystemMetricsForDpi(SM_CXICON, dpi),
                GetSystemMetricsForDpi(SM_CYICON, dpi),
            );
            if !big.is_invalid() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(big.0 as isize)),
                );
            }
            let small = load_app_icon(
                hinst,
                GetSystemMetricsForDpi(SM_CXSMICON, dpi),
                GetSystemMetricsForDpi(SM_CYSMICON, dpi),
            );
            if !small.is_invalid() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(small.0 as isize)),
                );
            }
        }
    }
    // (5)
    Window::invalidate(inner, None);
}

/// `WM_APP + 0x50`：`handler.probe(line)` の結果を `WM_COPYDATA` で `wParam` のウィンドウへ返す。
/// 送れたら true。ハンドラーの借用は送信の前に外す。
fn on_probe(inner: &Inner, hwnd: HWND, wp: WPARAM, lp: LPARAM) -> bool {
    let line = probe_line(lp.0);
    let probe = inner.handler.try_borrow().ok().and_then(|h| {
        guard(|| {
            // タブが 0 個でも応答する（E74：`probe` は None・`tabs` は空・`doc` は null）
            let tabs = h.probe_tabs();
            h.probe(line)
                .or_else(|| tabs.as_ref().map(|_| EditorProbe::default()))
                .map(|p| {
                    (
                        p,
                        h.probe_doc(),
                        tabs,
                        h.probe_find(),
                        h.probe_tree(),
                        h.probe_quick_open(),
                        h.probe_popup(),
                        h.probe_watch(),
                        h.probe_conflict_bar(),
                        (
                            h.probe_recovery(),
                            h.probe_errlog(),
                            h.probe_terminal(),
                            h.probe_settings(),
                            h.probe_git(),
                        ),
                    )
                })
        })
    });
    let Some((
        mut p,
        doc,
        tabs,
        find,
        tree,
        quick_open,
        popup,
        watch,
        conflict_bar,
        (recovery, errlog, terminal, settings, git),
    )) = probe
    else {
        return false;
    };
    p.dpi = Window::dpi(inner);
    if let Ok(s) = inner.ime.try_borrow() {
        p.ime.composing = s.composing;
        p.ime.caret = perf::rect_xywh(&s.caret_px);
        p.ime.line = perf::rect_xywh(&s.line_px);
        p.ime.enabled = s.enabled;
    }
    let requester = HWND(wp.0 as *mut c_void);
    let json = perf::probe_json_full(
        &p,
        doc.as_ref(),
        tabs.as_ref(),
        find.as_ref(),
        inner.load_done_qpc.get(),
        &perf::Unit8Probe {
            tree: tree.as_ref(),
            quick_open: quick_open.as_ref(),
            popup: popup.as_ref(),
            watch,
            conflict_bar,
            recovery,
            errlog,
            terminal: terminal.as_ref(),
            settings: settings.as_ref(),
            git: git.as_ref(),
            marks: inner.perf_marks.values(),
        },
    );
    perf::send_probe(hwnd, requester, &json)
}

// ---------------------------------------------------------------------------
// 公開

pub struct Win32Window {
    inner: Rc<Inner>,
}

impl Win32Window {
    /// 非表示でウィンドウと描画器を作る。作業領域の 80%（最大 1,600×1,000 DIP）を、
    /// カーソルのあるモニターの中央に置く。タイトルは空（`Window::set_title` で付ける）。
    pub fn create(
        handler: Box<dyn WindowHandler>,
        dark: bool,
        fonts: &FontConfig,
    ) -> Result<Win32Window, PlatformError> {
        Self::create_with(handler, dark, fonts, false)
    }

    /// ターミナル専用のウィンドウ（020 R-09）：位置は OS 任せ（`CW_USEDEFAULT`）、大きさは作った後の
    /// ウィンドウの DPI で 960×600 DIP（作業領域の 80% まで）。表示の前に 1 回だけ合わせる。
    pub fn create_terminal_window(
        handler: Box<dyn WindowHandler>,
        dark: bool,
        fonts: &FontConfig,
    ) -> Result<Win32Window, PlatformError> {
        Self::create_with(handler, dark, fonts, true)
    }

    fn create_with(
        handler: Box<dyn WindowHandler>,
        dark: bool,
        fonts: &FontConfig,
        term_window: bool,
    ) -> Result<Win32Window, PlatformError> {
        // DPI はウィンドウを作ってから確定する（作成直後に `set_dpi` する）
        let text = Rc::new(RefCell::new(
            TextEngine::with_fonts(96, fonts).map_err(internal)?,
        ));
        let inner = Rc::new(Inner {
            hwnd: Cell::new(HWND::default()),
            handler: RefCell::new(handler),
            renderer: RefCell::new(None),
            popup: RefCell::new(None),
            close: Cell::new(false),
            dialogs: RefCell::new(VecDeque::new()),
            dialog_active: Cell::new(false),
            opened_pending: Cell::new(false),
            load_done_qpc: Cell::new(0),
            perf_marks: perf::PerfMarks::default(),
            painted: Cell::new(false),
            sys_handled: Cell::new(false),
            last_size: Cell::new((0, 0)),
            cursors: [
                Cell::new(None),
                Cell::new(None),
                Cell::new(None),
                Cell::new(None),
            ],
            dpi: Cell::new(0),
            shaper: Shaper(text),
            high_surrogate: Cell::new(None),
            mouse_tracking: Cell::new(false),
            last_mouse: Cell::new(PointDip { x: 0.0, y: 0.0 }),
            input_log: RefCell::new({
                perf::prof_init();
                perf::InputLog::from_env()
            }),
            probe_enabled: perf::perf_enabled(),
            ime: RefCell::new(ImeState::new()),
            ime_complete: Cell::new(false),
        });
        INNER.with(|c| *c.borrow_mut() = Some(inner.clone()));
        let win = Win32Window { inner };
        win.create_window(dark, term_window)?;
        Ok(win)
    }

    fn create_window(&self, dark: bool, term_window: bool) -> Result<(), PlatformError> {
        unsafe { self.create_window_unsafe(dark, term_window) }
    }

    unsafe fn create_window_unsafe(
        &self,
        dark: bool,
        term_window: bool,
    ) -> Result<(), PlatformError> {
        unsafe {
            // カーソルのあるモニターの作業領域（無ければ主モニター）と DPI を先に取得し、
            // ウィンドウアイコンにも表示倍率に合ったサイズを割り当てる
            let mut cur = POINT::default();
            let _ = GetCursorPos(&mut cur);
            let mon = MonitorFromPoint(cur, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);

            let hinst = GetModuleHandleW(None).map_err(internal)?;
            let h_icon = load_app_icon(
                hinst.into(),
                GetSystemMetricsForDpi(SM_CXICON, dx),
                GetSystemMetricsForDpi(SM_CYICON, dx),
            );
            let h_icon_sm = load_app_icon(
                hinst.into(),
                GetSystemMetricsForDpi(SM_CXSMICON, dx),
                GetSystemMetricsForDpi(SM_CYSMICON, dx),
            );
            let class = w!("ULIDE.Main");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                hIcon: h_icon,
                hIconSm: h_icon_sm,
                hCursor: LoadCursorW(None, IDC_ARROW).map_err(internal)?,
                lpszClassName: class,
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err(internal(windows_core::Error::from_win32()));
            }
            let work = (
                mi.rcWork.left,
                mi.rcWork.top,
                mi.rcWork.right,
                mi.rcWork.bottom,
            );
            // 専用ウィンドウは位置も大きさも OS 任せで作り、DPI が決まってから大きさだけ合わせる
            let (x, y, w, h) = if term_window {
                (CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT)
            } else {
                initial_rect(work, dx)
            };

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!(""),
                WS_OVERLAPPEDWINDOW, // WS_VISIBLE なし：非表示で作る
                x,
                y,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(internal)?;
            self.inner.hwnd.set(hwnd);
            // 保持 DPI の初期値（以降は WM_DPICHANGED だけが更新する）
            let dpi = match GetDpiForWindow(hwnd) {
                0 => 96,
                d => d,
            };
            self.inner.dpi.set(dpi);
            if let Ok(mut e) = self.inner.shaper.0.try_borrow_mut() {
                e.set_dpi(dpi);
            }
            if self.inner.probe_enabled {
                perf::set_editor_probe(hwnd);
            }
            crate::theme::set_dark_titlebar(hwnd, dark);
            let bg = Color(if dark { BG_DARK } else { BG_LIGHT });
            let renderer = GdiRenderer::new(hwnd, bg, self.inner.shaper.0.clone(), dpi)
                .inspect_err(|_| {
                    let _ = DestroyWindow(hwnd);
                })?;
            *self.inner.renderer.borrow_mut() = Some(renderer);
            if term_window {
                // 作った後のウィンドウの DPI と、そのウィンドウのいるモニターの作業領域で 1 回だけ（表示の前）。
                // `WM_SIZE` がその場で届いて最初のターミナルを起動するので、DPI と描画器の用意の後に行う
                let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
                let mut mi = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let _ = GetMonitorInfoW(mon, &mut mi);
                let work = (
                    mi.rcWork.left,
                    mi.rcWork.top,
                    mi.rcWork.right,
                    mi.rcWork.bottom,
                );
                let (w, h) = term_window_size(work, dpi);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    w,
                    h,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        Ok(())
    }

    /// 1 枚目をメモリ DC に描いてから表示する（M-021 §4.2、M-38）：
    /// prerender → `DWMWA_TRANSITIONS_FORCEDISABLED` → `ShowWindow(SW_SHOWNORMAL)` → `UpdateWindow`
    /// （最初の `EndPaint` の直後に `ULIDE_PERF_READY`）→ TRANSITIONS を戻す。
    pub fn show_and_first_paint(&mut self) {
        let inner = &*self.inner;
        let hwnd = inner.hwnd();
        // 描く前に、ハンドラーに最初の大きさを伝える
        notify_size(inner);
        {
            let mut handler = inner.handler.borrow_mut();
            let mut renderer = inner.renderer.borrow_mut();
            if let Some(r) = renderer.as_mut() {
                let dpi = Window::dpi(inner);
                let res =
                    guard(|| r.prerender(dpi, &mut |r, dirty| handler.paint(inner, r, dirty)));
                if let Err(e) = res {
                    crate::debug_out(&format!("ULIDE: prerender failed: {e}"));
                }
            }
        }
        set_transitions_disabled(hwnd, true);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = UpdateWindow(hwnd); // WM_PAINT を同期的に処理させる
        }
        set_transitions_disabled(hwnd, false);
        run_deferred(inner);
    }

    /// `GetMessageW` で待つだけ。`WM_QUIT` で終了コードを返す。
    /// 戻る前に描画器（COM）を明示的に解放する（スレッドローカルに残すとプロセス終了時＝DLL 切り離し後に
    /// 解放され、終了コードが壊れる：phase0 L2066〜2069）。
    pub fn run_message_loop(self) -> i32 {
        let mut msg = MSG::default();
        unsafe {
            // GetMessageW は失敗で -1 を返すので、as_bool() ではなく > 0 で判定する
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let code = msg.wParam.0 as i32;
        drop(self);
        code
    }
}

impl Drop for Win32Window {
    fn drop(&mut self) {
        // COM（DirectWrite）と GDI オブジェクトを、ここで確実に解放する
        let _ = INNER.try_with(|c| {
            if let Ok(mut c) = c.try_borrow_mut() {
                c.take();
            }
        });
        if let Ok(mut r) = self.inner.renderer.try_borrow_mut() {
            r.take();
        }
    }
}

fn set_transitions_disabled(hwnd: HWND, on: bool) {
    let v = BOOL::from(on);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &v as *const BOOL as *const c_void,
            size_of::<BOOL>() as u32,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_pending_uses_the_queued_types_in_the_high_word() {
        // 下位 16 ビット＝新しく来た種類、上位 16 ビット＝キューにある種類（QS_INPUT = 0x407）
        assert!(!input_pending_from_status(0));
        assert!(!input_pending_from_status(0x0000_0407));
        assert!(input_pending_from_status(0x0001_0000));
        assert!(input_pending_from_status(0x0407_0407));
    }

    #[test]
    fn initial_size_is_80_percent_centered() {
        // 1920×1040 の作業領域（96 dpi）：80% = 1536×832
        let (x, y, w, h) = initial_rect((0, 0, 1920, 1040), 96);
        assert_eq!((w, h), (1536, 832));
        assert_eq!((x, y), (192, 104));
    }

    #[test]
    fn initial_size_is_capped_in_dip() {
        // 4K・150%（3840×2120 の作業領域）：上限は 1600×1000 DIP = 2400×1500 px
        let (x, y, w, h) = initial_rect((0, 0, 3840, 2120), 144);
        assert_eq!((w, h), (2400, 1500));
        assert_eq!((x, y), (720, 310));
        // 副モニター（左上が負）
        let (x, _, w, _) = initial_rect((-1920, 0, 0, 1080), 96);
        assert_eq!(w, 1536);
        assert_eq!(x, -1920 + 192);
    }

    #[test]
    fn term_window_is_960x600_dip_within_80_percent() {
        // 1920×1040・96 dpi：960×600（80% は 1536×832 なので収まる）
        assert_eq!(term_window_size((0, 0, 1920, 1040), 96), (960, 600));
        // 150%：1440×900 px（作業領域 3840×2120 の 80% の内側）
        assert_eq!(term_window_size((0, 0, 3840, 2120), 144), (1440, 900));
        // 小さい作業領域：80% で切る（左上が負でも幅・高さだけで決まる）
        assert_eq!(term_window_size((-1024, 0, 0, 600), 96), (819, 480));
        // DPI 0 は 96 とみなす。作業領域が空でも負にならない
        assert_eq!(term_window_size((0, 0, 1920, 1040), 0), (960, 600));
        assert_eq!(term_window_size((0, 0, 0, 0), 96), (0, 0));
    }

    #[test]
    fn invalidation_rounds_outward() {
        let r = RectDip {
            x: 10.2,
            y: 20.2,
            w: 10.0,
            h: 10.0,
        };
        let rc = invalid_rect_px(r, 1.0);
        assert_eq!((rc.left, rc.top, rc.right, rc.bottom), (10, 20, 21, 31));
    }

    #[test]
    fn wheel_lines_default_and_page_scroll() {
        assert_eq!(wheel_lines_or_default(true, 5), 5);
        assert_eq!(wheel_lines_or_default(false, 0), 3);
        assert_eq!(wheel_lines_or_default(true, u32::MAX), u32::MAX);
        assert_eq!(wheel_lines_or_default(true, 0), 0);
    }

    #[test]
    fn probe_line_is_clamped() {
        assert_eq!(probe_line(0), 0);
        assert_eq!(probe_line(12), 12);
        assert_eq!(probe_line(-1), 0);
    }

    #[test]
    fn dpi_comes_from_low_word() {
        // wParam: LOWORD＝X の DPI、HIWORD＝Y の DPI
        assert_eq!(dpi_from_wparam((144 << 16) | 144), 144);
        assert_eq!(dpi_from_wparam((96 << 16) | 192), 192);
    }

    #[test]
    fn cursor_slots_are_distinct() {
        let s = [
            CursorShape::Arrow,
            CursorShape::SizeWE,
            CursorShape::SizeNS,
            CursorShape::IBeam,
        ]
        .map(cursor_slot);
        assert_eq!(s, [0, 1, 2, 3]);
    }
}
