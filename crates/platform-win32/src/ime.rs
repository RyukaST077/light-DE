//! 日本語 IME（IMM32）の処理（M-023、research R-06・R-07・R-10・R-11、contracts/platform-ime-clipboard.md §4）。
//!
//! phase0 `prototype/phase0/src/main.rs` の `ImeContext`・`ime_set_windows`・`on_ime_composition`・
//! `ime_query_char_position`・`ime_open` を `ImeState` の形に移したもの。変換中の文字列は自分で描く
//! （`WM_IME_SETCONTEXT` で IME 標準の変換ウィンドウを出さない）。スレッド・タイマー・ポーリングは使わない。
//!
//! **借用の規則**：`ImeState` は `Inner` が `RefCell` で持つ。`out`（→ ハンドラー → `ImeControl::set_caret`
//! → `ImeState` の借用）と、同期でメッセージを送り返す IMM32 の呼び出し（`ImmNotifyIME`・
//! `ImmAssociateContextEx` など）の間は、`ImeState` を借用したままにしない。このため状態を触る関数は
//! `&RefCell<ImeState>` を受け取り、フィールドの読み書きの間だけ短く借用する。

use std::cell::RefCell;
use std::ffi::c_void;

use ulide_platform::ui::{Clause, Composition, ImeEvent, RectDip};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetClientRect, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_REQUEST,
    WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION,
};

// ---------------------------------------------------------------------------
// 純粋な変換（単体テスト：W04〜W06）

/// UTF-16 の位置 `i`（0..=len）→ `String::from_utf16_lossy` した UTF-8 のバイト位置。`len + 1` 個。
/// サロゲートペアの途中（2 つ目の単位）は、次の文字の先頭へ丸める。孤立したサロゲートは U+FFFD（3 バイト）。
pub(crate) fn utf16_to_utf8_offsets(text16: &[u16]) -> Vec<usize> {
    let mut v = Vec::with_capacity(text16.len() + 1);
    let mut byte = 0usize;
    for r in char::decode_utf16(text16.iter().copied()) {
        let (units, bytes) = match r {
            Ok(c) => (c.len_utf16(), c.len_utf8()),
            Err(_) => (1, 3),
        };
        v.push(byte);
        byte += bytes;
        if units == 2 {
            v.push(byte); // ペアの 2 つ目 → 次の文字の先頭
        }
    }
    v.push(byte);
    v
}

/// 文節の区切り（`GCS_COMPCLAUSE`：UTF-16 の位置）と属性（`GCS_COMPATTR`：UTF-16 の単位ごと）から、
/// UTF-8 のバイト範囲で隙間なく覆う昇順の文節を作る。区切りが無ければ全体で 1 つ。範囲外の区切りは丸める。
/// `target` は文節の先頭の単位の属性が `ATTR_TARGET_CONVERTED`／`ATTR_TARGET_NOTCONVERTED`。
pub(crate) fn clauses_from(attr: &[u8], clause: &[u32], text16: &[u16]) -> Vec<Clause> {
    let n = text16.len();
    let offsets = utf16_to_utf8_offsets(text16);
    // 区切り（UTF-16）：[0, ..（丸めて単調増加）.., n]
    let mut bounds: Vec<usize> = vec![0];
    let mut last = 0usize;
    for &c in clause {
        last = last.max((c as usize).min(n));
        bounds.push(last);
    }
    bounds.push(n);
    let is_target = |i: usize| {
        attr.get(i).is_some_and(|&a| {
            u32::from(a) == ATTR_TARGET_CONVERTED || u32::from(a) == ATTR_TARGET_NOTCONVERTED
        })
    };
    let mut out: Vec<Clause> = Vec::new();
    for w in bounds.windows(2) {
        let (s, e) = (offsets[w[0]], offsets[w[1]]);
        if e > s {
            out.push(Clause {
                range: s..e,
                target: is_target(w[0]),
            });
        }
    }
    if out.is_empty() {
        out.push(Clause {
            range: 0..offsets[n],
            target: is_target(0),
        });
    }
    out
}

/// 変換中の文字列（UTF-16）・属性・文節・カーソル（UTF-16 の位置）→ `Composition`。
pub(crate) fn composition_from(
    text16: &[u16],
    attr: &[u8],
    clause: &[u32],
    cursor16: usize,
) -> Composition {
    let offsets = utf16_to_utf8_offsets(text16);
    Composition {
        text: String::from_utf16_lossy(text16),
        clauses: clauses_from(attr, clause, text16),
        cursor: offsets[cursor16.min(text16.len())],
    }
}

/// DIP → 物理ピクセル：`round(v × dpi / 96)`。
pub(crate) fn dip_to_px(v: f32, dpi: u32) -> i32 {
    (f64::from(v) * f64::from(dpi) / 96.0).round() as i32
}

/// 矩形 DIP → 物理ピクセル。幅・高さを個別に丸める（probe の `[x,y,w,h]` と同じ丸め）。
pub(crate) fn rect_to_px(r: RectDip, dpi: u32) -> RECT {
    let (x, y) = (dip_to_px(r.x, dpi), dip_to_px(r.y, dpi));
    RECT {
        left: x,
        top: y,
        right: x + dip_to_px(r.w, dpi),
        bottom: y + dip_to_px(r.h, dpi),
    }
}

// ---------------------------------------------------------------------------
// IMM32 の入力コンテキスト

/// `ImmGetContext` で取った入力コンテキスト（`Drop` で `ImmReleaseContext`）。
struct ImeContext(HWND, HIMC);

impl ImeContext {
    fn get(hwnd: HWND) -> Option<ImeContext> {
        // SAFETY: `hwnd` はこのスレッドのウィンドウ。取れなければ無効なハンドル。
        let himc = unsafe { ImmGetContext(hwnd) };
        (!himc.is_invalid()).then_some(ImeContext(hwnd, himc))
    }

    /// 負の値（`IMM_ERROR_*`）なら None。
    fn string(&self, kind: IME_COMPOSITION_STRING) -> Option<Vec<u8>> {
        // SAFETY: 1 回目は長さの問い合わせ、2 回目は確保した `n` バイトの領域に書かせる。
        unsafe {
            let n = ImmGetCompositionStringW(self.1, kind, None, 0);
            if n < 0 {
                return None;
            }
            let mut buf = vec![0u8; n as usize];
            if n > 0 {
                let m = ImmGetCompositionStringW(
                    self.1,
                    kind,
                    Some(buf.as_mut_ptr() as *mut c_void),
                    n as u32,
                );
                if m < 0 {
                    return None;
                }
                buf.truncate(m as usize);
            }
            Some(buf)
        }
    }

    fn wide(&self, kind: IME_COMPOSITION_STRING) -> Option<Vec<u16>> {
        let b = self.string(kind)?;
        Some(
            b.as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect(),
        )
    }

    fn dwords(&self, kind: IME_COMPOSITION_STRING) -> Option<Vec<u32>> {
        let b = self.string(kind)?;
        Some(
            b.as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect(),
        )
    }

    /// `GCS_CURSORPOS`（UTF-16 の位置）。負なら None。
    fn cursor(&self) -> Option<usize> {
        // SAFETY: 長さ 0・バッファなしの問い合わせ（戻り値がカーソル位置）。
        let v = unsafe { ImmGetCompositionStringW(self.1, GCS_CURSORPOS, None, 0) };
        (v >= 0).then_some(v as usize)
    }
}

impl Drop for ImeContext {
    fn drop(&mut self) {
        // SAFETY: `get` で取った `HIMC` を、同じウィンドウで 1 回だけ解放する。
        unsafe {
            let _ = ImmReleaseContext(self.0, self.1);
        }
    }
}

/// 候補ウィンドウ・変換位置を合わせる（`ImmSetCompositionWindow(CFS_POINT)`＝キャレットの左上、
/// `ImmSetCandidateWindow(CFS_EXCLUDE)`＝キャレットの左下と行の矩形）。呼び出し側は `ImeState` を借用しない。
fn position_windows(hwnd: HWND, caret: RECT, line: RECT) {
    let Some(ctx) = ImeContext::get(hwnd) else {
        return;
    };
    let cf = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT {
            x: caret.left,
            y: caret.top,
        },
        rcArea: RECT::default(),
    };
    let cand = CANDIDATEFORM {
        dwIndex: 0,
        dwStyle: CFS_EXCLUDE,
        ptCurrentPos: POINT {
            x: caret.left,
            y: caret.bottom,
        },
        rcArea: line,
    };
    // SAFETY: `cf`・`cand` はこの呼び出しの間だけ有効なローカル変数。
    unsafe {
        let _ = ImmSetCompositionWindow(ctx.1, &cf);
        let _ = ImmSetCandidateWindow(ctx.1, &cand);
    }
}

/// 変換中の文字列を確定させる（`NI_COMPOSITIONSTR`／`CPS_COMPLETE`）。確定文字列は同期で届く
/// `WM_IME_COMPOSITION(GCS_RESULTSTR)`・`WM_IME_ENDCOMPOSITION` で渡るので、`ImeState` を借用したまま
/// 呼んではならない（R-07）。
pub(crate) fn notify_complete(hwnd: HWND) {
    if let Some(ctx) = ImeContext::get(hwnd) {
        // SAFETY: 有効な `HIMC` への通知。
        unsafe {
            let _ = ImmNotifyIME(ctx.1, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
        }
    }
}

/// `WM_IME_SETCONTEXT`：IME 標準の変換ウィンドウを出さない（FR-014）。状態を使わない。
pub(crate) fn on_setcontext(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let lp = LPARAM(lp.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
    // SAFETY: 受け取ったメッセージをそのまま既定の処理へ渡す。
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

// ---------------------------------------------------------------------------
// 状態

/// 測定用に `ImmSetOpenStatus` する前の元の状態（open・変換モード・文モード）。
pub(crate) type SavedIme = (bool, IME_CONVERSION_MODE, IME_SENTENCE_MODE);

/// `Inner` が `RefCell` で持つ IME の状態（data-model §6）。
pub(crate) struct ImeState {
    /// `set_caret` に最後に渡されたキャレットの矩形（クライアント座標の物理ピクセル）
    pub(crate) caret_px: RECT,
    /// 同、キャレットの行の本文の矩形
    pub(crate) line_px: RECT,
    /// `WM_IME_STARTCOMPOSITION` 〜 `WM_IME_ENDCOMPOSITION` の間
    pub(crate) composing: bool,
    /// 文字入力を受け付ける領域か（`ImmAssociateContextEx` の現在の状態）
    pub(crate) enabled: bool,
    /// 直近の変換中の文字列（`IMR_QUERYCHARPOSITION` の UTF-16 → UTF-8 の変換用）
    pub(crate) last_comp: Vec<u16>,
    /// 測定時だけ：`WM_APP + 0x52`（wParam 1）の前の状態
    saved: Option<SavedIme>,
}

impl ImeState {
    pub(crate) fn new() -> Self {
        Self {
            caret_px: RECT::default(),
            line_px: RECT::default(),
            composing: false,
            enabled: true,
            last_comp: Vec::new(),
            saved: None,
        }
    }

    /// 保持しているキャレットで候補ウィンドウ等を合わせる（変換中のときだけ OS を呼ぶ）。
    fn reposition(cell: &RefCell<ImeState>, hwnd: HWND) {
        let (caret, line, composing) = {
            let s = cell.borrow();
            (s.caret_px, s.line_px, s.composing)
        };
        if composing {
            position_windows(hwnd, caret, line);
        }
    }

    /// `ImeControl::set_caret`：保持し、変換中だけ OS へ伝える（R-10）。
    pub(crate) fn set_caret(cell: &RefCell<ImeState>, hwnd: HWND, caret: RECT, line: RECT) {
        let composing = {
            let mut s = cell.borrow_mut();
            s.caret_px = caret;
            s.line_px = line;
            s.composing
        };
        if composing {
            position_windows(hwnd, caret, line);
        }
    }

    /// `ImeControl::enable`：前回と違うときだけ `ImmAssociateContextEx`（R-11）。
    pub(crate) fn enable(cell: &RefCell<ImeState>, hwnd: HWND, on: bool) {
        {
            let mut s = cell.borrow_mut();
            if s.enabled == on {
                return;
            }
            s.enabled = on;
        }
        // SAFETY: 自分のウィンドウに既定の入力コンテキストを付ける／外す。
        // 同期で届く `WM_IME_*` のため、借用は外してある。
        unsafe {
            let _ = ImmAssociateContextEx(hwnd, HIMC::default(), if on { IACE_DEFAULT } else { 0 });
        }
    }

    /// 変換中なら確定させる（`run_deferred` から。借用は外してから OS を呼ぶ）。
    pub(crate) fn complete(cell: &RefCell<ImeState>, hwnd: HWND) {
        if cell.borrow().composing {
            notify_complete(hwnd);
        }
    }

    /// `WM_IME_*`（`SETCONTEXT`・`STARTCOMPOSITION`・`COMPOSITION`・`ENDCOMPOSITION`・`REQUEST`）の処理。
    /// `None` は「既定の処理に任せる」（`NOTIFY` を含む）。`out` は `ImeState` を借用していない状態で呼ぶ。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_message(
        cell: &RefCell<ImeState>,
        hwnd: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        out: &mut dyn FnMut(ImeEvent),
        char_rect: &dyn Fn(usize) -> Option<RectDip>,
        dpi: u32,
    ) -> Option<LRESULT> {
        match msg {
            WM_IME_SETCONTEXT => Some(on_setcontext(hwnd, msg, wp, lp)),
            WM_IME_STARTCOMPOSITION => {
                {
                    let mut s = cell.borrow_mut();
                    s.composing = true;
                    s.last_comp.clear();
                }
                Self::reposition(cell, hwnd);
                Some(LRESULT(0)) // 既定の処理（標準の変換ウィンドウ）に渡さない
            }
            WM_IME_COMPOSITION => {
                Self::on_composition(cell, hwnd, lp.0 as u32, out);
                Some(LRESULT(0)) // DefWindowProcW に渡さない（WM_IME_CHAR／WM_CHAR の二重入力を防ぐ）
            }
            WM_IME_ENDCOMPOSITION => {
                {
                    let mut s = cell.borrow_mut();
                    s.composing = false;
                    s.last_comp.clear();
                }
                out(ImeEvent::End);
                Some(LRESULT(0))
            }
            WM_IME_REQUEST => match wp.0 as u32 {
                IMR_QUERYCHARPOSITION => {
                    if lp.0 == 0 {
                        return Some(LRESULT(0));
                    }
                    // SAFETY: `IMR_QUERYCHARPOSITION` の `lParam` は IME が渡す `IMECHARPOSITION` へのポインター。
                    let q = unsafe { &mut *(lp.0 as *mut IMECHARPOSITION) };
                    Some(LRESULT(isize::from(Self::query_char_position(
                        cell, hwnd, q, char_rect, dpi,
                    ))))
                }
                IMR_RECONVERTSTRING => Some(LRESULT(0)), // 再変換は対応しない（I-14）
                _ => None,
            },
            _ => None,
        }
    }

    fn on_composition(
        cell: &RefCell<ImeState>,
        hwnd: HWND,
        flags: u32,
        out: &mut dyn FnMut(ImeEvent),
    ) {
        let mut result: Option<Vec<u16>> = None;
        let mut comp: Option<(Vec<u16>, Composition)> = None;
        if let Some(ctx) = ImeContext::get(hwnd) {
            if flags & GCS_RESULTSTR.0 != 0 {
                result = ctx.wide(GCS_RESULTSTR);
            }
            if flags & GCS_COMPSTR.0 != 0
                && let Some(text) = ctx.wide(GCS_COMPSTR)
            {
                let attr = if flags & GCS_COMPATTR.0 != 0 {
                    ctx.string(GCS_COMPATTR).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let clause = if flags & GCS_COMPCLAUSE.0 != 0 {
                    ctx.dwords(GCS_COMPCLAUSE).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let cursor = if flags & GCS_CURSORPOS.0 != 0 {
                    ctx.cursor().unwrap_or(text.len())
                } else {
                    text.len()
                };
                let c = composition_from(&text, &attr, &clause, cursor);
                comp = Some((text, c));
            }
        }
        // 状態を先に更新して借用を外し、それからハンドラーへ渡す
        {
            let mut s = cell.borrow_mut();
            match &comp {
                Some((text, _)) => {
                    s.last_comp.clear();
                    s.last_comp.extend_from_slice(text);
                }
                None if result.is_some() => s.last_comp.clear(), // 確定だけで終わった
                None => {}
            }
        }
        if let Some(r) = result.filter(|r| !r.is_empty()) {
            out(ImeEvent::Commit(String::from_utf16_lossy(&r)));
        }
        if let Some((_, c)) = comp {
            out(ImeEvent::Composition(c));
        }
        // ハンドラーが `set_caret` で保持を更新したかもしれないので、最後に位置を合わせる
        Self::reposition(cell, hwnd);
    }

    /// `IMR_QUERYCHARPOSITION`：変換中の `dwCharPos` 文字目の矩形（スクリーン座標）。答えがあれば true。
    fn query_char_position(
        cell: &RefCell<ImeState>,
        hwnd: HWND,
        q: &mut IMECHARPOSITION,
        char_rect: &dyn Fn(usize) -> Option<RectDip>,
        dpi: u32,
    ) -> bool {
        let byte = {
            let s = cell.borrow();
            if !s.composing {
                return false;
            }
            let offsets = utf16_to_utf8_offsets(&s.last_comp);
            offsets[(q.dwCharPos as usize).min(s.last_comp.len())]
        };
        let Some(r) = char_rect(byte) else {
            return false;
        };
        let px = rect_to_px(r, dpi);
        let mut pt = POINT {
            x: px.left,
            y: px.top,
        };
        let mut client = RECT::default();
        // SAFETY: `hwnd` はこのスレッドのウィンドウ。引数は有効なローカル変数。
        unsafe {
            let _ = ClientToScreen(hwnd, &mut pt);
            let _ = GetClientRect(hwnd, &mut client);
        }
        let mut tl = POINT {
            x: client.left,
            y: client.top,
        };
        let mut br = POINT {
            x: client.right,
            y: client.bottom,
        };
        // SAFETY: 同上。
        unsafe {
            let _ = ClientToScreen(hwnd, &mut tl);
            let _ = ClientToScreen(hwnd, &mut br);
        }
        q.pt = pt;
        q.cLineHeight = (px.bottom - px.top).max(0) as u32;
        q.rcDocument = RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        };
        true
    }

    /// 測定用（`WM_APP + 0x52`）：`on` = 元の状態を（初回だけ）保存して IME をオン・ひらがな・ローマ字にする。
    /// `!on` = 保存した状態に戻す。成功したら true。借用は IMM32 の呼び出しの前に外す。
    pub(crate) fn perf_open(cell: &RefCell<ImeState>, hwnd: HWND, on: bool) -> bool {
        let Some(ctx) = ImeContext::get(hwnd) else {
            return false;
        };
        if on {
            let mut cur = IME_CONVERSION_MODE::default();
            let mut sentence = IME_SENTENCE_MODE::default();
            // SAFETY: 有効な `HIMC` と、この呼び出しの間だけ有効な出力先。
            let (was_open, got) = unsafe {
                (
                    ImmGetOpenStatus(ctx.1).as_bool(),
                    ImmGetConversionStatus(ctx.1, Some(&mut cur), Some(&mut sentence)).as_bool(),
                )
            };
            if !got {
                return false;
            }
            {
                let mut s = cell.borrow_mut();
                if s.saved.is_none() {
                    s.saved = Some((was_open, cur, sentence));
                }
            }
            let mode = IME_CMODE_NATIVE | IME_CMODE_FULLSHAPE | IME_CMODE_ROMAN;
            // SAFETY: 有効な `HIMC`。
            unsafe {
                let open = ImmSetOpenStatus(ctx.1, true).as_bool();
                let conv = ImmSetConversionStatus(ctx.1, mode, sentence).as_bool();
                open && conv
            }
        } else {
            let saved = cell.borrow_mut().saved.take();
            let Some((open, conv, sentence)) = saved else {
                return false;
            };
            // SAFETY: 有効な `HIMC`。
            unsafe {
                let c = ImmSetConversionStatus(ctx.1, conv, sentence).as_bool();
                let o = ImmSetOpenStatus(ctx.1, open).as_bool();
                c && o
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn cl(range: std::ops::Range<usize>, target: bool) -> Clause {
        Clause { range, target }
    }

    /// W04
    #[test]
    fn w04_utf16_to_utf8_offsets() {
        let cases: &[(&str, &[usize])] = &[
            ("", &[0]),
            ("abc", &[0, 1, 2, 3]),
            ("あいう", &[0, 3, 6, 9]),
            // 😀 は UTF-16 で 2 単位（位置 1・2）、UTF-8 で 4 バイト。位置 2（ペアの途中）は次の文字の先頭へ
            ("a😀b", &[0, 1, 5, 5, 6]),
            ("日本😀", &[0, 3, 6, 10, 10]),
        ];
        for (s, want) in cases {
            assert_eq!(utf16_to_utf8_offsets(&u16s(s)), *want, "{s}");
        }
        // 孤立した上位サロゲートは U+FFFD（3 バイト）
        assert_eq!(utf16_to_utf8_offsets(&[0x61, 0xD800, 0x62]), [0, 1, 4, 5]);
    }

    /// W05
    #[test]
    fn w05_clauses_from() {
        let t = u16s("日本語は"); // 各 3 バイト、UTF-16 で 4 単位
        // 区切りなし：全体で 1 つ
        assert_eq!(clauses_from(&[], &[], &t), [cl(0..12, false)]);
        assert_eq!(clauses_from(&[0, 0, 0, 0], &[], &t), [cl(0..12, false)]);
        assert_eq!(
            clauses_from(&[1, 1, 1, 1], &[], &t),
            [cl(0..12, true)] // ATTR_TARGET_CONVERTED
        );
        assert_eq!(
            clauses_from(&[3, 3, 3, 3], &[], &t),
            [cl(0..12, true)] // ATTR_TARGET_NOTCONVERTED
        );
        // 2 文節：2 つ目が変換対象
        assert_eq!(
            clauses_from(&[2, 2, 2, 1], &[0, 3, 4], &t),
            [cl(0..9, false), cl(9..12, true)]
        );
        assert_eq!(
            clauses_from(&[2, 2, 2, 3], &[0, 3, 4], &t),
            [cl(0..9, false), cl(9..12, true)]
        );
        // 1 つ目が対象
        assert_eq!(
            clauses_from(&[1, 1, 1, 2], &[0, 3, 4], &t),
            [cl(0..9, true), cl(9..12, false)]
        );
        // 範囲外・不揃いの区切り：丸める（隙間なく、昇順）
        assert_eq!(
            clauses_from(&[2, 2, 2, 2], &[0, 2, 99], &t),
            [cl(0..6, false), cl(6..12, false)]
        );
        assert_eq!(clauses_from(&[], &[0, 7, 4], &t), [cl(0..12, false)]);
        assert_eq!(
            clauses_from(&[], &[0, 2], &t), // 末尾の区切りが無い
            [cl(0..6, false), cl(6..12, false)]
        );
        assert_eq!(
            clauses_from(&[], &[2, 4], &t), // 先頭の区切りが無い
            [cl(0..6, false), cl(6..12, false)]
        );
        assert_eq!(clauses_from(&[], &[0, 0, 4, 4], &t), [cl(0..12, false)]); // 空の文節は作らない
        // サロゲートペアの途中の区切りは次の文字の先頭へ
        assert_eq!(
            clauses_from(&[], &[0, 2, 4], &u16s("a😀b")),
            [cl(0..5, false), cl(5..6, false)]
        );
        // 空の文字列
        assert_eq!(clauses_from(&[], &[0, 0], &[]), [cl(0..0, false)]);
        // 文節は常に全体を隙間なく覆う
        for clause in [&[][..], &[0, 1][..], &[5, 1, 9][..], &[0, 2, 3, 4][..]] {
            let v = clauses_from(&[], clause, &t);
            assert_eq!(v.first().unwrap().range.start, 0);
            assert_eq!(v.last().unwrap().range.end, 12);
            assert!(v.windows(2).all(|w| w[0].range.end == w[1].range.start));
        }
    }

    #[test]
    fn composition_cursor_is_utf8_and_clamped() {
        let t = u16s("にほ😀");
        let c = composition_from(&t, &[], &[], 2);
        assert_eq!((c.text.as_str(), c.cursor), ("にほ😀", 6));
        assert_eq!(composition_from(&t, &[], &[], 4).cursor, 10); // 末尾
        assert_eq!(composition_from(&t, &[], &[], 99).cursor, 10); // 範囲外は末尾
        assert_eq!(composition_from(&t, &[], &[], 0).cursor, 0);
        assert_eq!(c.clauses, [cl(0..10, false)]);
    }

    /// W06：DIP → 物理ピクセル（96／144／192 DPI）
    #[test]
    fn w06_dip_to_px() {
        let caret = RectDip {
            x: 10.0,
            y: 20.0,
            w: 1.0,
            h: 17.0,
        };
        let line = RectDip {
            x: 48.5,
            y: 20.0,
            w: 600.0,
            h: 17.0,
        };
        let rc = |l, t, r, b| RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        // (dpi, caret の期待, line の期待)
        let cases = [
            (96, rc(10, 20, 11, 37), rc(49, 20, 649, 37)),
            (144, rc(15, 30, 17, 56), rc(73, 30, 973, 56)),
            (192, rc(20, 40, 22, 74), rc(97, 40, 1297, 74)),
        ];
        for (dpi, c, l) in cases {
            assert_eq!(rect_to_px(caret, dpi), c, "caret {dpi} dpi");
            assert_eq!(rect_to_px(line, dpi), l, "line {dpi} dpi");
        }
        assert_eq!(dip_to_px(0.0, 144), 0);
        assert_eq!(dip_to_px(1.0, 144), 2); // 1.5 は切り上げ
        assert_eq!(dip_to_px(-1.0, 144), -2);
    }

    #[test]
    fn new_state_starts_enabled_and_idle() {
        let s = ImeState::new();
        assert!(s.enabled && !s.composing && s.last_comp.is_empty());
    }
}
