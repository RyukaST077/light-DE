//! GDI メモリ DC への帯状描画（T012）。phase0 の `DwGdi`・`ensure_dw_target`・`render_dwgdi`・
//! `paint_dwgdi` の band 分岐を移植したもの（M-022 §4.2、M-42）。
//!
//! 表示前の 1 枚目だけクライアント全体のメモリ DC に描き（`prerender`）、以降は
//! クライアント幅 × 128 px の帯ごとに描いて転送する（画面 1 枚分のバッファを持たない）。

use std::cell::RefCell;
use std::rc::Rc;

use ulide_platform::ui::{
    Color, ColorRun, FontRole, PointDip, RectDip, Renderer, ShapedLine, SizeDip,
};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::perf::{Count, Stage, prof_count, prof_time};
use crate::text::{
    ColorEffects, GdiTextRenderer, TextEngine, apply_runs, colorref, draw_context, runs_hash,
};

/// 帯の高さ（px）。
pub(crate) const BAND_PX: i32 = 128;
/// ブラシ・ペンのキャッシュの個数の上限（超えたら全部作り直す）。
const GDI_CACHE_MAX: usize = 48;

pub(crate) fn internal(e: windows_core::Error) -> PlatformError {
    PlatformError {
        kind: ErrorKind::Internal,
        code: e.code().0 as u32,
        path: None,
        backup: None,
    }
}

// ---------------------------------------------------------------------------
// 純粋な補助（単体テスト対象）

/// DIP → px（四捨五入）。
pub(crate) fn px(v: f32, scale: f32) -> i32 {
    (v * scale).round() as i32
}

/// 矩形 DIP → (left, top, right, bottom) px。隣り合う矩形が隙間なく接するよう、辺ごとに丸める。
pub(crate) fn rect_px(r: RectDip, scale: f32) -> (i32, i32, i32, i32) {
    (
        px(r.x, scale),
        px(r.y, scale),
        px(r.right(), scale),
        px(r.bottom(), scale),
    )
}

/// `[top, bottom)` を高さ `band` の帯 `(y0, y1)` に分ける。
pub(crate) fn bands(top: i32, bottom: i32, band: i32) -> impl Iterator<Item = (i32, i32)> {
    std::iter::successors(Some(top).filter(move |t| *t < bottom), move |&y| {
        Some(y + band).filter(|n| *n < bottom)
    })
    .map(move |y| (y, (y + band).min(bottom)))
}

/// `[top, bottom)` を、クライアントの上端からの `band` px の格子に揃えた帯 `(原点, y0, y1)` に分ける
/// （`y0` は `原点` と `top` の大きい方）。帯の原点が無効領域の上端に依らないので、同じ行はいつも同じ原点で描かれる。
pub(crate) fn grid_bands(
    top: i32,
    bottom: i32,
    band: i32,
) -> impl Iterator<Item = (i32, i32, i32)> {
    bands(top - top.rem_euclid(band), bottom, band)
        .map(move |(g, b)| (g, g.max(top), b))
        .filter(|&(_, y, b)| y < b)
}

/// dpi → 倍率（0 は 96 とみなす）。
pub(crate) fn scale_of(dpi: u32) -> f32 {
    (if dpi == 0 { 96 } else { dpi }) as f32 / 96.0
}

/// 描画の間だけ使う作業用の領域（抜けるときに消す）
struct Rgn(HRGN);

impl Drop for Rgn {
    fn drop(&mut self) {
        // SAFETY: CreateRectRgn で作ったこの構造体だけが持つハンドル。
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

fn client_size_px(hwnd: HWND) -> (u32, u32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    (
        (rc.right - rc.left).max(0) as u32,
        (rc.bottom - rc.top).max(0) as u32,
    )
}

// ---------------------------------------------------------------------------

pub(crate) struct GdiRenderer {
    hwnd: HWND,
    /// `Win32Window`（`Window::shaper`）と共有する。借用は 1 回の呼び出しの間だけ（`Draw` の前に外す）
    text: Rc<RefCell<TextEngine>>,
    /// メモリ DC（IDWriteBitmapRenderTarget）。`paint` の間と、prerender 後だけ存在する
    target: Option<IDWriteBitmapRenderTarget>,
    text_renderer: Option<IDWriteTextRenderer>,
    /// メモリ DC の大きさ（px）
    size: (u32, u32),
    /// メモリ DC が画面 1 枚分の内容を保持しているか（prerender の後、最初の paint まで）
    full_frame: bool,
    /// 描画に使っている dpi。値の出どころは `Win32Window` が保持する DPI（呼び出しごとに渡される）。
    /// `full_frame` の有効性の判定にも使う
    dpi: u32,
    scale: f32,
    /// 今描いている帯の上端（クライアント座標 px）
    top_px: i32,
    bg: u32,
    brushes: Vec<(u32, HBRUSH)>,
    /// (色, 太さ px, 内側に寄せる枠線か)
    pens: Vec<((u32, i32), HPEN)>,
    /// 色の範囲の色オブジェクト（COLORREF ごとに 1 つ。`SetDrawingEffect` が参照を持つので、破棄まで解放しない）
    effects: ColorEffects,
}

impl GdiRenderer {
    pub(crate) fn new(
        hwnd: HWND,
        bg: Color,
        text: Rc<RefCell<TextEngine>>,
        dpi: u32,
    ) -> Result<Self, PlatformError> {
        crate::perf::set_render_backend(hwnd);
        let dpi = if dpi == 0 { 96 } else { dpi };
        Ok(Self {
            hwnd,
            text,
            target: None,
            text_renderer: None,
            size: (0, 0),
            full_frame: false,
            dpi,
            scale: scale_of(dpi),
            top_px: 0,
            bg: bg.0,
            brushes: Vec::new(),
            pens: Vec::new(),
            effects: Vec::new(),
        })
    }

    /// 背景色を替える（`set_dark_titlebar` から。無効化は呼び出し側）。
    pub(crate) fn set_bg(&mut self, bg: Color) {
        self.bg = bg.0;
    }

    /// 描画に使う dpi を、`Win32Window` が保持する値に合わせる（単一の出どころ）。
    fn sync_dpi(&mut self, dpi: u32) {
        self.dpi = if dpi == 0 { 96 } else { dpi };
        self.scale = scale_of(self.dpi);
    }

    /// `WM_DPICHANGED` の手順 (3)：倍率を更新し、モニターの描画パラメータを作り直す
    /// （作り直しに失敗したら前の描画面・パラメータで描き続ける）。1 枚目（画面 1 枚分）は古いので捨てる。
    /// レイアウトのキャッシュは `TextEngine::set_dpi` が空にする（呼び出し側が行う）。
    pub(crate) fn set_dpi(&mut self, dpi: u32) {
        self.sync_dpi(dpi);
        if self.full_frame {
            self.release_target();
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        let Ok(factory) = self.factory() else {
            return;
        };
        let params = unsafe {
            factory.CreateMonitorRenderingParams(MonitorFromWindow(
                self.hwnd,
                MONITOR_DEFAULTTONEAREST,
            ))
        };
        match params {
            Ok(params) => {
                self.text_renderer = Some(GdiTextRenderer::create(factory, target, params));
            }
            Err(e) => crate::debug_out(&format!("ULIDE: rendering params update failed: {e}")),
        }
    }

    fn factory(&self) -> windows_core::Result<IDWriteFactory2> {
        self.text
            .try_borrow()
            .map(|t| t.factory().clone())
            .map_err(|_| windows_core::Error::from(windows::Win32::Foundation::E_UNEXPECTED))
    }

    fn release_target(&mut self) {
        self.target = None;
        self.text_renderer = None;
        self.full_frame = false;
    }

    /// メモリ DC を作る、または大きさを合わせる。リサイズの失敗は前の大きさのまま続ける（M-43、A-012）。
    fn ensure_target(&mut self, w: u32, h: u32) -> windows_core::Result<()> {
        let size = (w.max(1), h.max(1));
        unsafe {
            match &self.target {
                None => {
                    let factory = self.factory()?;
                    let target = factory
                        .GetGdiInterop()?
                        .CreateBitmapRenderTarget(None, size.0, size.1)?;
                    let params = factory.CreateMonitorRenderingParams(MonitorFromWindow(
                        self.hwnd,
                        MONITOR_DEFAULTTONEAREST,
                    ))?;
                    self.text_renderer =
                        Some(GdiTextRenderer::create(factory, target.clone(), params));
                    self.target = Some(target);
                    self.size = size;
                }
                Some(t) if self.size != size => match t.Resize(size.0, size.1) {
                    Ok(()) => self.size = size,
                    Err(e) => crate::debug_out(&format!("ULIDE: render target resize failed: {e}")),
                },
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// ウィンドウの大きさが変わった（WM_SIZE）。失敗は前の大きさのまま続ける。
    pub(crate) fn resize(&mut self, w: u32, h: u32) {
        if self.full_frame {
            if self.size != (w.max(1), h.max(1)) {
                // 用意しておいた 1 枚目は古い。次の paint で帯状に描く
                self.release_target();
            }
        } else if self.target.is_some()
            && let Err(e) = self.ensure_target(w, BAND_PX as u32)
        {
            crate::debug_out(&format!("ULIDE: render target resize failed: {e}"));
        }
    }

    fn brush(&mut self, rgb: u32) -> HBRUSH {
        if let Some((_, b)) = self.brushes.iter().find(|(c, _)| *c == rgb) {
            return *b;
        }
        if self.brushes.len() >= GDI_CACHE_MAX {
            for (_, b) in self.brushes.drain(..) {
                unsafe {
                    let _ = DeleteObject(b.into());
                }
            }
        }
        prof_count(Count::BrushNew, 1);
        let b = unsafe { CreateSolidBrush(colorref(rgb)) };
        self.brushes.push((rgb, b));
        b
    }

    fn pen(&mut self, rgb: u32, width_px: i32) -> HPEN {
        let key = (rgb, width_px);
        if let Some((_, p)) = self.pens.iter().find(|(k, _)| *k == key) {
            return *p;
        }
        if self.pens.len() >= GDI_CACHE_MAX {
            for (_, p) in self.pens.drain(..) {
                unsafe {
                    let _ = DeleteObject(p.into());
                }
            }
        }
        prof_count(Count::PenNew, 1);
        // 端を平らにする（CreatePen の太い線は端が丸くなる）
        let lb = LOGBRUSH {
            lbStyle: BS_SOLID,
            lbColor: colorref(rgb),
            lbHatch: 0,
        };
        let p = unsafe {
            ExtCreatePen(
                PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_FLAT,
                width_px as u32,
                &lb,
                None,
            )
        };
        self.pens.push((key, p));
        p
    }

    fn memory_dc(&self) -> Option<HDC> {
        self.target.as_ref().map(|t| unsafe { t.GetMemoryDC() })
    }

    /// クライアント全体のメモリ DC に 1 枚目を描く（ウィンドウが非表示でもよい）。
    pub(crate) fn prerender(
        &mut self,
        dpi: u32,
        f: &mut dyn FnMut(&mut dyn Renderer, RectDip),
    ) -> Result<(), PlatformError> {
        self.prerender_impl(dpi, f).map_err(internal)
    }

    fn prerender_impl(
        &mut self,
        dpi: u32,
        f: &mut dyn FnMut(&mut dyn Renderer, RectDip),
    ) -> windows_core::Result<()> {
        self.sync_dpi(dpi);
        let (w, h) = client_size_px(self.hwnd);
        let (w, h) = (w.max(1), h.max(1));
        self.ensure_target(w, h)?;
        // リサイズに失敗したときは前の大きさのままなので、大きさが合わなければ 1 枚目として使わない
        if self.size != (w, h) {
            return Ok(());
        }
        let target = self
            .target
            .clone()
            .ok_or_else(|| windows_core::Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
        unsafe { target.SetPixelsPerDip(self.scale)? };
        self.top_px = 0;
        self.fill_px(0, 0, w as i32, h as i32, self.bg);
        let full = RectDip {
            x: 0.0,
            y: 0.0,
            w: w as f32 / self.scale,
            h: h as f32 / self.scale,
        };
        f(self, full);
        self.full_frame = true;
        Ok(())
    }

    /// `WM_PAINT`：`full_frame` なら 1 枚目を転送して解放する。以降は帯ごとに背景を塗り、
    /// 原点を帯の上端だけずらして `f` に描かせ、転送する。`update` が無効領域（`GetUpdateRgn`）なら、
    /// それに掛からない帯は描かない（`rc` は無効領域を囲む矩形なので、離れた 2 か所の無効化
    /// ［エディタの行とステータスバーなど］で間の帯まで描き直さない。転送は無効領域で切り取られるので
    /// 見た目は変わらない）。
    pub(crate) fn paint_frame(
        &mut self,
        hdc: HDC,
        rc: RECT,
        update: Option<HRGN>,
        dpi: u32,
        f: &mut dyn FnMut(&mut dyn Renderer, RectDip),
    ) -> Result<(), PlatformError> {
        self.paint_impl(hdc, rc, update, dpi, f).map_err(internal)
    }

    fn paint_impl(
        &mut self,
        hdc: HDC,
        rc: RECT,
        update: Option<HRGN>,
        dpi: u32,
        f: &mut dyn FnMut(&mut dyn Renderer, RectDip),
    ) -> windows_core::Result<()> {
        let old_dpi = self.dpi;
        self.sync_dpi(dpi);
        let (cw, ch) = client_size_px(self.hwnd);
        if self.full_frame {
            if let Some(dc) = self.memory_dc()
                && self.size == (cw.max(1), ch.max(1))
                && self.dpi == old_dpi
            {
                // 表示前に用意した 1 枚目を転送し、画面 1 枚分のメモリ DC を解放する
                prof_time(Stage::Blit, || unsafe {
                    BitBlt(hdc, 0, 0, cw as i32, ch as i32, Some(dc), 0, 0, SRCCOPY)
                })?;
                self.release_target();
                return Ok(());
            }
            self.release_target();
        }
        let (left, right) = (rc.left.max(0), rc.right.min(cw as i32));
        let (top, bottom) = (rc.top.max(0), rc.bottom.min(ch as i32));
        if left >= right || top >= bottom {
            return Ok(());
        }
        // 帯状に描いて、帯ごとに転送する
        self.ensure_target(cw, BAND_PX as u32)?;
        // 大きさの変更に失敗したときは前の幅のまま続ける（M-43）。メモリ DC の外を転送しない
        let right = right.min(self.size.0 as i32);
        if left >= right {
            return Ok(());
        }
        let target = self
            .target
            .clone()
            .ok_or_else(|| windows_core::Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
        unsafe { target.SetPixelsPerDip(self.scale)? };
        let dc = unsafe { target.GetMemoryDC() };
        // 帯の原点はクライアントの上端からの 128 px の格子に揃える（無効領域の上端に依らない）。帯の原点で
        // 引く DIP の丸め誤差が描くたびに同じになり、整数でない倍率でも部分の描き直しと全体の描き直しが
        // 同じ画素になる（E238）。メモリ DC の大きさは同じ（幅 × 128 px）
        // 無効領域が複数の矩形のとき：帯ごとに「帯 ∩ 無効領域」の外接矩形だけを塗り・描き・転送する。
        // 無効領域の外接矩形で切ると、離れた 2 か所（編集行とステータスバー）の間にある
        // ターミナルの行まで描き直す（TM10）
        let scratch = update.map(|_| Rgn(unsafe { CreateRectRgn(0, 0, 0, 0) }));
        for (gy, y, yb) in grid_bands(top, bottom, BAND_PX) {
            let (mut l, mut y, mut r, mut yb) = (left, y, right, yb);
            if let (Some(rgn), Some(sc)) = (update, scratch.as_ref()) {
                let mut b = RECT::default();
                // SAFETY: rgn は呼び出し側が WM_PAINT の間だけ生かしている領域。sc はこの関数が持つ。
                let kind = unsafe {
                    let _ = SetRectRgn(sc.0, l, y, r, yb);
                    let k = CombineRgn(Some(sc.0), Some(sc.0), Some(rgn), RGN_AND);
                    if k != NULLREGION && k != RGN_ERROR {
                        GetRgnBox(sc.0, &mut b);
                    }
                    k
                };
                if kind == NULLREGION {
                    continue;
                }
                if kind != RGN_ERROR {
                    (l, y, r, yb) = (
                        b.left.max(l),
                        b.top.max(y),
                        b.right.min(r),
                        b.bottom.min(yb),
                    );
                    if l >= r || y >= yb {
                        continue;
                    }
                }
            }
            self.top_px = gy;
            prof_count(Count::Bands, 1);
            self.fill_px(l, y, r, yb, self.bg);
            let dirty = RectDip {
                x: l as f32 / self.scale,
                y: y as f32 / self.scale,
                w: (r - l) as f32 / self.scale,
                h: (yb - y) as f32 / self.scale,
            };
            f(self, dirty);
            prof_time(Stage::Blit, || unsafe {
                BitBlt(hdc, l, y, r - l, yb - y, Some(dc), l, y - gy, SRCCOPY)
            })?;
        }
        self.top_px = 0;
        Ok(())
    }

    /// クライアント座標 px の矩形をメモリ DC に塗る（帯の原点を引く）。
    fn fill_px(&mut self, l: i32, t: i32, r: i32, b: i32, rgb: u32) {
        let Some(dc) = self.memory_dc() else { return };
        let br = self.brush(rgb);
        let rc = RECT {
            left: l,
            top: t - self.top_px,
            right: r,
            bottom: b - self.top_px,
        };
        prof_time(Stage::Fill, || unsafe {
            FillRect(dc, &rc, br);
        });
    }
}

impl GdiRenderer {
    fn paint_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color, transient: bool) {
        if s.is_empty() {
            return;
        }
        let (Some(_), Some(renderer)) = (self.target.as_ref(), self.text_renderer.clone()) else {
            return;
        };
        // 借用はレイアウトの取得だけ（Draw の前に外す）
        let layout = match self.text.try_borrow_mut() {
            Ok(t) if transient => t.transient_layout(s, font),
            Ok(mut t) => t.layout(s, font),
            Err(_) => return,
        };
        let Ok(layout) = layout else {
            return;
        };
        self.draw_layout(&layout, &renderer, origin, c);
    }
}

impl Renderer for GdiRenderer {
    fn fill_rect(&mut self, r: RectDip, c: Color) {
        let (l, t, rr, b) = rect_px(r, self.scale);
        self.fill_px(l, t, rr, b, c.0);
    }

    fn draw_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color) {
        self.paint_text(s, font, origin, c, false);
    }

    fn draw_transient_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color) {
        self.paint_text(s, font, origin, c, true);
    }

    fn measure_text(&mut self, s: &str, font: FontRole) -> SizeDip {
        match self.text.try_borrow_mut() {
            Ok(mut t) => t.measure(s, font),
            Err(_) => SizeDip { w: 0.0, h: 0.0 },
        }
    }

    fn measure_transient_text(&mut self, s: &str, font: FontRole) -> SizeDip {
        match self.text.try_borrow() {
            Ok(t) => t.measure_transient(s, font),
            Err(_) => SizeDip { w: 0.0, h: 0.0 },
        }
    }

    fn draw_line(&mut self, a: PointDip, b: PointDip, c: Color, width: f32) {
        let Some(dc) = self.memory_dc() else { return };
        let w = px(width, self.scale).max(1);
        let pen = self.pen(c.0, w);
        let dy = self.top_px;
        unsafe {
            let old = SelectObject(dc, pen.into());
            let _ = MoveToEx(dc, px(a.x, self.scale), px(a.y, self.scale) - dy, None);
            let _ = LineTo(dc, px(b.x, self.scale), px(b.y, self.scale) - dy);
            SelectObject(dc, old);
        }
    }

    fn stroke_rect(&mut self, r: RectDip, c: Color, width: f32) {
        // 矩形の内側に枠を引く。幾何ペンの Rectangle は右端・下端を r・b の位置に引いて
        // 1 px はみ出すため（E2E で確認）、4 辺を FillRect で塗る（[l, r) × [t, b) に正確に収まる）。
        let w = px(width, self.scale).max(1);
        let (l, t, rr, b) = rect_px(r, self.scale);
        if rr - l <= 0 || b - t <= 0 {
            return;
        }
        let rgb = c.0;
        self.fill_px(l, t, rr, (t + w).min(b), rgb);
        self.fill_px(l, (b - w).max(t), rr, b, rgb);
        self.fill_px(l, t, (l + w).min(rr), b, rgb);
        self.fill_px((rr - w).max(l), t, rr, b, rgb);
    }

    /// 整形済みの 1 行を描く。`origin`＝行の左上（DIP）。キャッシュに無い・テキストが違うときは
    /// `handle.text` から作り直す。`runs`（`handle.text` の UTF-8 の色の範囲）は、キャッシュのレイアウトに
    /// 最後に設定した範囲と違うときだけ `SetDrawingEffect` で設定し直す（レイアウトは作り直さない）。
    fn draw_shaped(
        &mut self,
        line: &ShapedLine,
        origin: PointDip,
        default: Color,
        runs: &[ColorRun],
    ) {
        let h = &line.handle;
        if h.text.is_empty() {
            return;
        }
        let (Some(_), Some(renderer)) = (self.target.as_ref(), self.text_renderer.clone()) else {
            return;
        };
        // IDWriteTextLayout の参照を複製（AddRef）してから借用を外し、Draw する
        let got = match self.text.try_borrow_mut() {
            Ok(mut t) => t.keyed_layout(h.key, &h.text, h.font),
            Err(_) => return,
        };
        let Ok((layout, stored)) = got else {
            return;
        };
        prof_count(Count::Shaped, 1);
        let hash = runs_hash(runs);
        if hash != stored {
            prof_time(Stage::Effects, || {
                apply_runs(&layout, &h.text, runs, &mut self.effects)
            });
            if let Ok(mut t) = self.text.try_borrow_mut() {
                t.set_runs(&h.key, &h.text, hash, runs.len());
            }
        }
        self.draw_layout(&layout, &renderer, origin, default);
    }
}

impl GdiRenderer {
    /// 帯の原点を引いて `Draw` する。`origin` はレイアウトの左上（DIP、クライアント座標）。
    fn draw_layout(
        &self,
        layout: &IDWriteTextLayout,
        renderer: &IDWriteTextRenderer,
        origin: PointDip,
        c: Color,
    ) {
        let color: COLORREF = colorref(c.0);
        let y = origin.y - self.top_px as f32 / self.scale;
        let r = prof_time(Stage::Draw, || unsafe {
            layout.Draw(Some(draw_context(&color)), renderer, origin.x, y)
        });
        if let Err(e) = r {
            crate::debug_out(&format!("ULIDE: draw failed: {e}"));
        }
    }
}

impl Drop for GdiRenderer {
    fn drop(&mut self) {
        // COM（DirectWrite）は DLL が生きているうちに解放する。GDI オブジェクトも解放する
        self.release_target();
        for (_, b) in self.brushes.drain(..) {
            unsafe {
                let _ = DeleteObject(b.into());
            }
        }
        for (_, p) in self.pens.drain(..) {
            unsafe {
                let _ = DeleteObject(p.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dip_to_px() {
        assert_eq!(px(10.0, 1.0), 10);
        assert_eq!(px(10.0, 1.5), 15);
        assert_eq!(px(10.3, 1.25), 13);
        assert_eq!(px(-0.4, 1.0), 0);
        assert_eq!(scale_of(0), 1.0);
        assert_eq!(scale_of(144), 1.5);
    }

    #[test]
    fn adjacent_rects_have_no_gap() {
        let a = RectDip {
            x: 0.0,
            y: 0.0,
            w: 10.3,
            h: 5.0,
        };
        let b = RectDip {
            x: 10.3,
            y: 0.0,
            w: 5.0,
            h: 5.0,
        };
        let (_, _, ar, _) = rect_px(a, 1.25);
        let (bl, _, _, _) = rect_px(b, 1.25);
        assert_eq!(ar, bl);
    }

    #[test]
    fn band_iteration() {
        let v: Vec<_> = bands(0, 300, 128).collect();
        assert_eq!(v, vec![(0, 128), (128, 256), (256, 300)]);
        let v: Vec<_> = bands(100, 228, 128).collect();
        assert_eq!(v, vec![(100, 228)]);
        let v: Vec<_> = bands(100, 229, 128).collect();
        assert_eq!(v, vec![(100, 228), (228, 229)]);
        assert_eq!(bands(5, 5, 128).count(), 0);
        assert_eq!(bands(9, 5, 128).count(), 0);
    }

    #[test]
    fn grid_band_iteration() {
        // 原点は 128 の倍数。最初の帯は無効領域の上端から
        let v: Vec<_> = grid_bands(100, 300, 128).collect();
        assert_eq!(v, vec![(0, 100, 128), (128, 128, 256), (256, 256, 300)]);
        let v: Vec<_> = grid_bands(0, 128, 128).collect();
        assert_eq!(v, vec![(0, 0, 128)]);
        // 1 行（格子の中）は 1 帯、格子をまたぐ行は 2 帯
        assert_eq!(grid_bands(130, 150, 128).count(), 1);
        assert_eq!(grid_bands(120, 140, 128).count(), 2);
        assert_eq!(grid_bands(5, 5, 128).count(), 0);
        // 帯の和集合は [top, bottom)、重なりなし
        let v: Vec<_> = grid_bands(37, 777, 128).collect();
        assert_eq!(v.first().unwrap().1, 37);
        assert_eq!(v.last().unwrap().2, 777);
        assert!(v.windows(2).all(|w| w[0].2 == w[1].1));
        assert!(
            v.iter()
                .all(|&(g, y, b)| g % 128 == 0 && y >= g && b - g <= 128)
        );
    }
}
