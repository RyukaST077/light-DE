//! ターミナルの表示（M-032 §4.1、単位 #12 の data-model §5・research R-10）。
//!
//! 描画は 2 段：(1) `Mutex<Model>` をロックした呼び出し側が [`TerminalView::snapshot`] で表示行の写し
//! （[`TermSnapshot`]）だけを作ってすぐ放す。(2) ロックの外で [`TerminalView::paint`] が写しだけを見て描く
//! （TV20：ロックの保持は行の写しの間だけ。FR-022）。
//!
//! 1 行 1 レイアウト（`FontRole::Terminal`、`layout_owner::terminal_owner(0)`、`line` は表示の行の位置）。
//! カーソルの点滅のタイマーは張らない（A-004）。マウス・キーは後のタスク（T0xx）。

use std::ops::Range;

use ulide_platform::ui::{
    Color, ColorRun, Composition, FontRole, LayoutKey, PointDip, RectDip, Renderer, TextShaper,
    TimerId, layout_owner,
};
use ulide_term::attr::{Attr, Color as TermColor};
use ulide_term::grid::{COLS_MAX, COLS_MIN, Cursor, ROWS_MAX, ROWS_MIN, RowView};
use ulide_term::model::Model;

use crate::editor_view::{BAR_W, THUMB_MIN};
use crate::theme::Theme;

/// 出力が速いときの描き直しの間隔を保つタイマー（R-15。1 つだけ、`kill_timer` で止める）。
pub const TERMINAL_FRAME_TIMER: TimerId = 6;

/// 測定前の仮の値（`MonoShaper`／`EditorView` と同じ）。
const FALLBACK_CELL_W: f32 = 8.0;
const FALLBACK_CELL_H: f32 = 20.0;
const FALLBACK_ASCENT: f32 = 15.0;

/// 選択のうち、ある表示行のセルの範囲 `from..to`（桁、`to` は含まない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelSpan {
    pub row: u16,
    pub from: u16,
    pub to: u16,
}

/// ロックの中で作る、描画に必要なものの写し（TV20）。`rows` は `need` に入る表示行だけ。
#[derive(Clone, Debug)]
pub struct TermSnapshot {
    /// （表示行, 行の写し）。表示行の昇順。
    pub rows: Vec<(u16, RowView)>,
    /// モデルの桁数・行数。
    pub cols: u16,
    pub total_rows: u16,
    pub cursor: Cursor,
    /// シェルがカーソルを見せているか（`Cursor::visible`）。
    pub cursor_visible: bool,
    /// 0＝最新の画面。
    pub view_offset: usize,
    pub scrollback_len: usize,
    /// 選択（表示行ごとのセルの範囲。`rows` に入っている行の分だけ）。無ければ空。
    pub selection: Vec<SelSpan>,
}

/// 文字 `col` を含む文字のセルの範囲（開始桁, セル数）。文字の外（行末より右）は `(col, 1)`。
fn cell_span(rv: &RowView, col: u16) -> (u16, u16) {
    let mut c = 0u32;
    for &w in &rv.cells {
        if w == 0 {
            continue;
        }
        let e = c + u32::from(w);
        if u32::from(col) < e {
            return (c as u16, u16::from(w));
        }
        c = e;
    }
    (col, 1)
}

/// xterm の 256 色の表（16〜231 は 6×6×6、232〜255 はグレー）。0〜15 は呼び出し側（テーマ）。
fn xterm_256(i: u8) -> Color {
    if i >= 232 {
        let g = 8 + 10 * u32::from(i - 232);
        return Color((g << 16) | (g << 8) | g);
    }
    let n = u32::from(i.saturating_sub(16));
    let level = |v: u32| if v == 0 { 0 } else { 55 + 40 * v };
    let (r, g, b) = (level(n / 36), level((n / 6) % 6), level(n % 6));
    Color((r << 16) | (g << 8) | b)
}

/// 端末の色をテーマの色にする。`default` は `Default` の代わり。
fn resolve(c: TermColor, default: Color, theme: &Theme) -> Color {
    match c {
        TermColor::Default => default,
        TermColor::Indexed(i) if i < 16 => theme.term_ansi[usize::from(i)],
        TermColor::Indexed(i) => xterm_256(i),
        TermColor::Rgb(r, g, b) => Color((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)),
    }
}

/// 属性の実際の（前景, 背景）。反転は入れ替える（既定同士でも入れ替わる：TV05）。
/// 背景は `None`＝塗らない（既定の背景で反転なし：TV03）。
fn effective(a: &Attr, theme: &Theme) -> (Color, Option<Color>) {
    let fg = resolve(a.fg, theme.fg, theme);
    if a.inverse {
        (resolve(a.bg, theme.bg, theme), Some(fg))
    } else if a.bg == TermColor::Default {
        (fg, None)
    } else {
        (fg, Some(resolve(a.bg, theme.bg, theme)))
    }
}

/// ターミナルの表示状態。
#[derive(Debug)]
pub struct TerminalView {
    cell_w: f32,
    cell_h: f32,
    ascent: f32,
    /// 画面の拡大率（DPI / 96。下線を 1 物理ピクセルにするため）。
    scale: f32,
    measured: bool,
    cols: u16,
    rows: u16,
    body: RectDip,
    /// 測定用：`paint` で実際に描いた回数。
    pub paints: u32,
    // ---- 行の描画の作業領域（行ごとに使い回す）----
    offs: Vec<u32>,
    cols_at: Vec<u32>,
    pieces: Vec<(u32, u32, Color)>,
    runs: Vec<ColorRun>,
    bold: Vec<(u32, u32)>,
    unders: Vec<(u32, u32, Color)>,
}

impl Default for TerminalView {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalView {
    pub fn new() -> Self {
        Self {
            cell_w: FALLBACK_CELL_W,
            cell_h: FALLBACK_CELL_H,
            ascent: FALLBACK_ASCENT,
            scale: 1.0,
            measured: false,
            cols: COLS_MIN,
            rows: ROWS_MIN,
            body: RectDip::default(),
            paints: 0,
            offs: Vec::new(),
            cols_at: Vec::new(),
            pieces: Vec::new(),
            runs: Vec::new(),
            bold: Vec::new(),
            unders: Vec::new(),
        }
    }

    /// セルの大きさ（DIP）。
    pub fn cell_size(&self) -> (f32, f32) {
        (self.cell_w, self.cell_h)
    }

    pub fn ascent(&self) -> f32 {
        self.ascent
    }

    /// 本文の矩形。
    pub fn body(&self) -> RectDip {
        self.body
    }

    /// 本文に合わせた桁数・行数（`set_body`・メトリクスの更新で更新）。
    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// 測定値を取得していなければ取得する（`FontRole::Terminal`：単位 #13 でターミナル専用のフォントに分けた）。
    pub fn ensure_metrics(&mut self, shaper: &dyn TextShaper) {
        if !self.measured {
            self.measure(shaper);
        }
    }

    /// 測定値を取り直す（DPI の変更：TV19）。戻り値は新しい `grid_size`（変わったかは呼び出し側が比べる）。
    pub fn refresh_metrics(&mut self, shaper: &dyn TextShaper, dpi: u32) -> (u16, u16) {
        self.set_dpi(dpi);
        self.measure(shaper);
        (self.cols, self.rows)
    }

    /// 画面の拡大率を設定する（DPI。0 は 96 とみなす）。
    pub fn set_dpi(&mut self, dpi: u32) {
        self.scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    }

    fn measure(&mut self, shaper: &dyn TextShaper) {
        let m = shaper.font_metrics(FontRole::Terminal);
        // 半角の送り幅＝セル幅（等幅フォント）。0 以下は仮の値のまま
        if m.space_w > 0.0 {
            self.cell_w = m.space_w;
        }
        if m.line_h > 0.0 {
            self.cell_h = m.line_h;
        }
        self.ascent = m.ascent;
        self.measured = true;
        (self.cols, self.rows) = self.grid_size(self.body);
    }

    /// 本文の矩形を設定する。戻り値は新しい `grid_size`。
    pub fn set_body(&mut self, rect: RectDip) -> (u16, u16) {
        self.body = rect;
        (self.cols, self.rows) = self.grid_size(rect);
        (self.cols, self.rows)
    }

    /// 本文 `body` に入る桁数・行数（TV01）：floor((幅 − スクロールバーの幅) ÷ cell_w)・floor(高さ ÷ cell_h)、
    /// 最小 20 × 2（`COLS_MIN`・`ROWS_MIN`）、最大は `COLS_MAX`・`ROWS_MAX`。
    pub fn grid_size(&self, body: RectDip) -> (u16, u16) {
        let cols = ((body.w - BAR_W).max(0.0) / self.cell_w + 1e-4).floor() as u32;
        let rows = (body.h.max(0.0) / self.cell_h + 1e-4).floor() as u32;
        (
            cols.clamp(u32::from(COLS_MIN), u32::from(COLS_MAX)) as u16,
            rows.clamp(u32::from(ROWS_MIN), u32::from(ROWS_MAX)) as u16,
        )
    }

    /// 表示行 `row` の矩形（本文の左端から全幅。スクロールバーの上も含む）。
    pub fn row_rect(&self, row: u16) -> RectDip {
        RectDip {
            x: self.body.x,
            y: self.body.y + f32::from(row) * self.cell_h,
            w: self.body.w,
            h: self.cell_h,
        }
    }

    /// 無効領域 `dirty` に（一部でも）かかる表示行の範囲。app が変化のあった行だけを無効化するのと対。
    pub fn rows_for_dirty(&self, dirty: RectDip) -> Range<u16> {
        if !self.body.intersects(&dirty) {
            return 0..0;
        }
        let top = ((dirty.y - self.body.y) / self.cell_h + 1e-3)
            .floor()
            .max(0.0);
        let bottom = ((dirty.bottom() - self.body.y) / self.cell_h - 1e-3)
            .ceil()
            .max(0.0);
        let r0 = (top as u32).min(u32::from(self.rows));
        let r1 = (bottom as u32).min(u32::from(self.rows));
        r0 as u16..r1.max(r0) as u16
    }

    /// 表示行の写しを作る（呼び出し側が `Mutex<Model>` をロックして呼び、すぐ放す：TV20）。
    /// `need` に入る表示行だけを写す。選択は表示行ごとのセルの範囲にしておく。
    pub fn snapshot(&self, model: &Model, need: Range<u16>) -> TermSnapshot {
        let g = model.grid();
        let view_offset = g.view_offset();
        let all = g.visible_rows(view_offset);
        let sel = g.selection().map(|s| {
            if s.anchor <= s.head {
                (s.anchor, s.head)
            } else {
                (s.head, s.anchor)
            }
        });
        let mut selection = Vec::new();
        let mut rows = Vec::with_capacity(need.len());
        for (i, rv) in all.into_iter().enumerate() {
            let Ok(row) = u16::try_from(i) else { break };
            if !need.contains(&row) {
                continue;
            }
            if let Some((s, e)) = sel
                && rv.id >= s.line_id
                && rv.id <= e.line_id
            {
                let from = if rv.id == s.line_id {
                    cell_span(&rv, s.col).0
                } else {
                    0
                };
                let to = if rv.id == e.line_id {
                    let (c, w) = cell_span(&rv, e.col);
                    c + w
                } else {
                    g.cols
                };
                if to > from {
                    selection.push(SelSpan { row, from, to });
                }
            }
            rows.push((row, rv));
        }
        let cursor = g.cursor();
        TermSnapshot {
            rows,
            cols: g.cols,
            total_rows: g.rows,
            cursor,
            cursor_visible: cursor.visible,
            view_offset,
            scrollback_len: g.scrollback_len(),
            selection,
        }
    }

    /// スクロールバーの溝（本文の右端、全高）。
    pub fn scrollbar_track(&self) -> RectDip {
        RectDip {
            x: self.body.x + (self.body.w - BAR_W).max(0.0),
            y: self.body.y,
            w: BAR_W.min(self.body.w),
            h: self.body.h,
        }
    }

    /// つまみの矩形（TV14）。`view_offset`＝0 は一番下、`scrollback_len` は一番上。長さは見えている行数の割合。
    pub fn scrollbar_thumb(&self, scrollback_len: usize, view_offset: usize) -> RectDip {
        let track = self.scrollbar_track();
        let rows = f32::from(self.rows);
        let total = scrollback_len as f32 + rows;
        let len = (track.h * rows / total.max(1.0)).clamp(THUMB_MIN.min(track.h), track.h);
        let frac = if scrollback_len == 0 {
            1.0
        } else {
            1.0 - view_offset.min(scrollback_len) as f32 / scrollback_len as f32
        };
        RectDip {
            x: track.x,
            y: track.y + (track.h - len) * frac,
            w: track.w,
            h: len,
        }
    }

    /// 無効領域 `dirty` に入る行だけを描く（TV09）。ロックは持たない（TV20）。
    /// 順序（行ごと）：行の背景 → 背景色の帯（TV03）→ 選択（TV12）→ カーソルの塗り（TV10）→
    /// `shape_grid_line` ＋ `draw_shaped`（TV04・TV05・TV07・TV08）→ 下線（TV06）→ カーソルの枠・IME。
    /// その後に本文の下の余白とスクロールバー（TV14）。
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        snap: &TermSnapshot,
        theme: &Theme,
        dirty: RectDip,
        focused: bool,
        ime: Option<&Composition>,
    ) {
        if !self.body.intersects(&dirty) {
            return;
        }
        self.ensure_metrics(shaper);
        self.paints += 1;
        for (row, rv) in &snap.rows {
            let rr = self.row_rect(*row);
            // 下に収まらない行は描かない（描画器にクリップがなく、下の領域を汚すため）
            if rr.bottom() > self.body.bottom() + 0.01 || !rr.intersects(&dirty) {
                continue;
            }
            self.paint_row(r, shaper, snap, theme, *row, rv, rr, focused, ime);
        }
        // 行の下の余白（高さが cell_h の倍数でない分）
        let used = f32::from(snap.total_rows.min(self.rows)) * self.cell_h;
        let strip = RectDip {
            x: self.body.x,
            y: self.body.y + used,
            w: self.body.w,
            h: (self.body.h - used).max(0.0),
        };
        if strip.h > 0.0 && strip.intersects(&dirty) {
            r.fill_rect(strip, theme.bg);
        }
        if snap.scrollback_len > 0 {
            let track = self.scrollbar_track();
            if track.intersects(&dirty) {
                r.fill_rect(track, theme.chrome_bg);
                r.fill_rect(
                    self.scrollbar_thumb(snap.scrollback_len, snap.view_offset),
                    theme.line_number,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        snap: &TermSnapshot,
        theme: &Theme,
        row: u16,
        rv: &RowView,
        rr: RectDip,
        focused: bool,
        ime: Option<&Composition>,
    ) {
        let (cw, ch) = (self.cell_w, self.cell_h);
        let x0 = self.body.x;
        let y = rr.y;
        r.fill_rect(rr, theme.bg);

        // 文字ごとのバイト位置・桁（作業領域を借りる）
        let mut offs = std::mem::take(&mut self.offs);
        let mut cols_at = std::mem::take(&mut self.cols_at);
        let mut pieces = std::mem::take(&mut self.pieces);
        let mut runs = std::mem::take(&mut self.runs);
        let mut bold = std::mem::take(&mut self.bold);
        let mut unders = std::mem::take(&mut self.unders);
        offs.clear();
        cols_at.clear();
        pieces.clear();
        runs.clear();
        bold.clear();
        unders.clear();
        let mut col = 0u32;
        for (i, (b, _)) in rv.text.char_indices().enumerate() {
            offs.push(b as u32);
            cols_at.push(col);
            col += u32::from(rv.cells.get(i).copied().unwrap_or(1));
        }
        offs.push(rv.text.len() as u32);
        cols_at.push(col);
        let nchars = rv.cells.len().min(offs.len() - 1);

        let default_attr = [(0u16, Attr::default())];
        let attrs: &[(u16, Attr)] = if rv.attrs.is_empty() {
            &default_attr
        } else {
            &rv.attrs
        };
        let seg_end = |k: usize| {
            attrs
                .get(k + 1)
                .map_or(nchars, |a| usize::from(a.0).min(nchars))
        };

        // 背景の帯：既定でない連続を 1 回の fill_rect（TV03）。下線は文字の後に描くので溜めておく（TV06）
        let mut band: Option<(u32, u32, Color)> = None;
        let px = 1.0 / self.scale.max(1.0);
        let flush = |r: &mut dyn Renderer, b: &mut Option<(u32, u32, Color)>| {
            if let Some((a, z, c)) = b.take() {
                r.fill_rect(
                    RectDip {
                        x: x0 + a as f32 * cw,
                        y,
                        w: (z - a) as f32 * cw,
                        h: ch,
                    },
                    c,
                );
            }
        };
        for (k, (start, a)) in attrs.iter().enumerate() {
            let (from, to) = (usize::from(*start).min(nchars), seg_end(k));
            if from >= to {
                continue;
            }
            let (fg, bg) = effective(a, theme);
            let (c0, c1) = (cols_at[from], cols_at[to]);
            match (bg, &mut band) {
                (Some(c), Some(b)) if b.1 == c0 && b.2 == c => b.1 = c1,
                (Some(c), _) => {
                    flush(r, &mut band);
                    band = Some((c0, c1, c));
                }
                (None, _) => flush(r, &mut band),
            }
            pieces.push((offs[from], offs[to], fg));
            if a.bold {
                match bold.last_mut() {
                    Some(l) if l.1 == offs[from] => l.1 = offs[to],
                    _ => bold.push((offs[from], offs[to])),
                }
            }
            if a.underline {
                match unders.last_mut() {
                    Some(u) if u.1 == c0 && u.2 == fg => u.1 = c1,
                    _ => unders.push((c0, c1, fg)),
                }
            }
        }
        flush(r, &mut band);

        // 選択（文字の下：TV12）
        for s in snap.selection.iter().filter(|s| s.row == row) {
            let (a, z) = (f32::from(s.from) * cw, f32::from(s.to.min(snap.cols)) * cw);
            if z > a {
                r.fill_rect(
                    RectDip {
                        x: x0 + a,
                        y,
                        w: z - a,
                        h: ch,
                    },
                    theme.selection,
                );
            }
        }

        // カーソル（TV10）：最新の画面で、見せる指示があるときだけ。IME の変換中は描かない
        let ime_text = ime.filter(|c| !c.text.is_empty());
        let mut cursor_chars: Option<(usize, usize)> = None;
        let mut cursor_rect = None;
        if snap.view_offset == 0
            && snap.cursor_visible
            && snap.cursor.row == row
            && ime_text.is_none()
        {
            let (cc, wcells) = cell_span(rv, snap.cursor.col);
            let ci = rv.char_at_col(usize::from(snap.cursor.col));
            if let Some(i) = ci {
                let mut e = i + 1;
                while rv.cells.get(e) == Some(&0) {
                    e += 1;
                }
                cursor_chars = Some((i, e));
            }
            let rect = RectDip {
                x: x0 + f32::from(cc) * cw,
                y,
                w: f32::from(wcells) * cw,
                h: ch,
            };
            if focused {
                r.fill_rect(rect, theme.caret);
            } else {
                cursor_rect = Some(rect);
            }
        }
        // 塗りつぶしのカーソルの上の文字は背景色で描く
        if focused && let Some((a, z)) = cursor_chars {
            let (ba, bz) = (offs[a], offs[z.min(nchars)]);
            let mut out: Vec<(u32, u32, Color)> = Vec::with_capacity(pieces.len() + 2);
            for &(f, t, c) in &pieces {
                if t <= ba || f >= bz {
                    out.push((f, t, c));
                    continue;
                }
                if f < ba {
                    out.push((f, ba, c));
                }
                out.push((f.max(ba), t.min(bz), theme.bg));
                if t > bz {
                    out.push((bz, t, c));
                }
            }
            pieces = out;
        }
        // 色の範囲：既定の文字色は省き、同じ色の連続はつなぐ
        for &(f, t, c) in &pieces {
            if c == theme.fg {
                continue;
            }
            match runs.last_mut() {
                Some(l) if l.to == f && l.color == c => l.to = t,
                _ => runs.push(ColorRun {
                    from: f,
                    to: t,
                    color: c,
                }),
            }
        }

        // 文字：整形した直後に描く（行ごとに 1 回：TV08）。空の行は整形しない。
        // キーは表示の行の位置：レイアウトは最大で表示の行数だけ（行の通し番号をキーにすると、大量の出力で
        // 流れ去った行のレイアウトがキャッシュの上限まで残り、閉じた後もメモリが戻りにくい：TM6）。
        // 同じ位置でもテキスト・書式が違えば作り直す（`shape_grid_line` の当たりの判定）
        if !rv.text.is_empty() {
            let key = LayoutKey {
                owner: layout_owner::terminal_owner(0),
                line: u64::from(row),
                revision: 0,
            };
            let sh =
                shaper.shape_grid_line(key, &rv.text, FontRole::Terminal, cw, &rv.cells, &bold);
            r.draw_shaped(&sh, PointDip { x: x0, y }, theme.fg, &runs);
        }
        for &(a, z, c) in &unders {
            r.fill_rect(
                RectDip {
                    x: x0 + a as f32 * cw,
                    y: y + ch - px,
                    w: (z - a) as f32 * cw,
                    h: px,
                },
                c,
            );
        }
        if let Some(rect) = cursor_rect {
            r.stroke_rect(rect, theme.caret, 1.0);
        }
        // IME の変換中：カーソルの位置に重ねる（TV13）
        if let Some(c) = ime_text
            && snap.view_offset == 0
            && snap.cursor.row == row
        {
            let (cc, _) = cell_span(rv, snap.cursor.col);
            let ox = x0 + f32::from(cc) * cw;
            let key = LayoutKey {
                owner: layout_owner::IME,
                line: rv.id,
                revision: c.text.len() as u64,
            };
            let sh = shaper.shape_line(key, &c.text, FontRole::Terminal);
            r.fill_rect(
                RectDip {
                    x: ox,
                    y,
                    w: sh.width,
                    h: ch,
                },
                theme.bg,
            );
            r.draw_shaped(&sh, PointDip { x: ox, y }, theme.fg, &[]);
            let x_of = |b: usize| {
                let i = sh.stops.partition_point(|st| st.0 as usize <= b);
                if i == 0 { 0.0 } else { sh.stops[i - 1].1 }
            };
            let scale = self.scale.max(1.0);
            let line = |r: &mut dyn Renderer, a: usize, z: usize, target: bool| {
                // 未変換 1・変換対象 2 DIP を物理ピクセルに丸める（editor の `paint_underlines` と同じ）
                let h = ((if target { 2.0 } else { 1.0 }) * scale).round().max(1.0) / scale;
                let (xa, xz) = (ox + x_of(a), ox + x_of(z));
                if xz > xa {
                    r.fill_rect(
                        RectDip {
                            x: xa,
                            y: y + ch - h,
                            w: xz - xa,
                            h,
                        },
                        theme.fg,
                    );
                }
            };
            if c.clauses.is_empty() {
                line(r, 0, c.text.len(), false);
            } else {
                for cl in &c.clauses {
                    line(r, cl.range.start, cl.range.end, cl.target);
                }
            }
        }

        self.offs = offs;
        self.cols_at = cols_at;
        self.pieces = pieces;
        self.runs = runs;
        self.bold = bold;
        self.unders = unders;
    }
}

#[cfg(test)]
mod tests;
