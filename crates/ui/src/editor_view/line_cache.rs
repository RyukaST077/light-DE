//! 行の整形結果のキャッシュ（M-030 §4.2、data-model §6.2、research R-06）。
//!
//! - 見えている行 ± 64 行だけを持つ（[`LineCache::trim`]）。内容が変わった行は
//!   [`LineCache::invalidate_lines`] で捨てる（`EditOutcome` から）。
//! - 表示用テキスト：タブ以外の C0 制御文字・0x7F を U+2400 台の記号に置き換える
//!   （0x7F → U+2421、CR → U+240D）。置き換えた行だけバイト位置の対応表を持つ（S-09）。
//! - 4,096 バイトを超える行は、表示位置の前後 1,024 バイト（書記素境界に合わせる）だけを整形する。
//!   窓の左端の x は「窓より前の文字数 × 半角幅」で近似する（A-014、FR-031）。
//! - `x_of`／`pos_at_x` は `stops` の二分探索。書記素境界が DirectWrite のクラスタの内側なら、
//!   そのクラスタの左端に寄せる（R-05）。

use std::collections::HashMap;
use ulide_core::{Buffer, RopeSlice};
use ulide_platform::ui::{FontRole, LayoutKey, ShapedLine, TextShaper};

/// これを超える長さ（バイト）の行は窓だけを整形する（M-49）。
pub const WINDOW_THRESHOLD: usize = 4096;
/// 窓の半幅（バイト）。
pub const WINDOW_HALF: usize = 1024;
/// 見えている行の外に残す行数（R-06）。
pub const KEEP_LINES: usize = 64;
/// `LayoutKey::owner` の割り当ては `ulide_platform::ui::layout_owner` の 1 か所で決める（単位 #4、A-017）。
pub use ulide_platform::ui::layout_owner::{
    NUMBER as OWNER_NUMBER, TEXT as OWNER_TEXT, text_owner,
};

/// 整形に必要な環境（呼び出しごとに作る）。
pub struct Ctx<'a> {
    /// 対象のバッファ（`apply` の前後で別のものを渡してよい）
    pub buf: &'a Buffer,
    /// 整形器
    pub shaper: &'a dyn TextShaper,
    /// 半角幅（DIP。窓の左端の近似に使う：A-014）
    pub space_w: f32,
}

/// 行のどの部分が要るか（長い行の窓の位置を決める）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    /// 行頭からの x の範囲（DIP、横スクロール前）
    X(f32, f32),
    /// 行頭からのバイト位置
    Pos(usize),
}

/// 長い行の窓（行内のバイト範囲）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// 窓の先頭（行頭からのバイト）
    pub start: usize,
    /// 窓の末尾（行頭からのバイト）
    pub end: usize,
    /// 窓の左端の x（窓より前の文字数 × 半角幅）
    pub left_x: f32,
    /// 窓より後ろの推定の幅（文字数 × 半角幅）
    pub tail_x: f32,
}

/// キャッシュの 1 行（data-model §6.2 `LineEntry`）。
#[derive(Clone, Debug)]
pub struct LineEntry {
    /// 整形したときのバッファの revision（`LayoutKey::revision`）
    pub revision: u64,
    /// 行のバイト数（食い違いの検出用）
    pub len: usize,
    /// 整形結果（表示用テキストに対する）
    pub shaped: ShapedLine,
    /// 制御文字を記号にした行だけ：`(元のバイト位置, 表示のバイト位置)`（窓の先頭からの相対）
    pub map: Option<Vec<(u32, u32)>>,
    /// 4,096 バイトを超える行だけ
    pub window: Option<Window>,
}

/// 制御文字の記号は元の 1 バイトが 3 バイトになる。
const SYMBOL_EXTRA: usize = 2;

impl LineEntry {
    /// 窓の先頭（窓がなければ 0）。
    pub fn win_start(&self) -> usize {
        self.window.map_or(0, |w| w.start)
    }

    /// 窓の左端の x（窓がなければ 0）。
    pub fn left_x(&self) -> f32 {
        self.window.map_or(0.0, |w| w.left_x)
    }

    /// 行全体の幅（窓があれば、窓の外は半角幅で見積もる：A-012、A-014）。
    pub fn full_width(&self) -> f32 {
        match self.window {
            Some(w) => w.left_x + self.shaped.width + w.tail_x,
            None => self.shaped.width,
        }
    }

    /// 要求 `want` をこの整形結果で満たせるか。
    fn covers(&self, want: &Want) -> bool {
        let Some(w) = self.window else { return true };
        match *want {
            Want::Pos(p) => w.start <= p && p <= w.end,
            Want::X(lo, hi) => {
                (w.start == 0 || lo >= w.left_x)
                    && (w.end == self.len || hi <= w.left_x + self.shaped.width)
            }
        }
    }

    /// 元のバイト位置（窓の先頭からの相対）→ 表示のバイト位置。
    pub fn disp_of_orig(&self, orig: usize) -> usize {
        match &self.map {
            None => orig,
            Some(m) => {
                let n = m.partition_point(|&(o, _)| (o as usize) < orig);
                orig + SYMBOL_EXTRA * n
            }
        }
    }

    /// 表示のバイト位置 → 元のバイト位置（記号の内側なら、その記号の元の位置）。
    pub fn orig_of_disp(&self, disp: usize) -> usize {
        match &self.map {
            None => disp,
            Some(m) => {
                // 記号が表示位置 `disp` までに収まっているものの数
                let k = m.partition_point(|&(_, d)| d as usize + 3 <= disp);
                if let Some(&(o, d)) = m.get(k)
                    && (d as usize) < disp
                {
                    return o as usize;
                }
                disp - SYMBOL_EXTRA * k
            }
        }
    }

    /// 窓の先頭からの相対バイト位置 → 窓の左端からの x（DIP）。
    /// `stops` の最後の `offset <= 表示位置` の x（クラスタの内側なら左端）。
    pub fn x_local(&self, rel: usize) -> f32 {
        let d = self.disp_of_orig(rel);
        let stops = &self.shaped.stops;
        let i = stops.partition_point(|s| s.0 as usize <= d);
        match i {
            0 => 0.0,
            i => stops[i - 1].1,
        }
    }

    /// 行頭からのバイト位置 → 行頭からの x。窓の外は窓の端に丸める（描画用）。
    pub fn x_clamped(&self, rel: usize) -> f32 {
        let Some(w) = self.window else {
            return self.x_local(rel);
        };
        if rel <= w.start {
            w.left_x
        } else if rel >= w.end {
            w.left_x + self.shaped.width
        } else {
            w.left_x + self.x_local(rel - w.start)
        }
    }

    /// 窓の左端からの x → 最も近い `stops` の境界の、窓の先頭からの相対バイト位置。
    pub fn pos_local(&self, x: f32) -> usize {
        let stops = &self.shaped.stops;
        let i = stops.partition_point(|s| s.1 <= x);
        let d = if i == 0 {
            stops[0].0
        } else if i == stops.len() {
            stops[i - 1].0
        } else {
            let (a, b) = (stops[i - 1], stops[i]);
            if x - a.1 < b.1 - x { a.0 } else { b.0 }
        };
        self.orig_of_disp(d as usize)
    }
}

/// 行の `LineEntry` を持つキャッシュ。
#[derive(Debug, Default)]
pub struct LineCache {
    map: HashMap<usize, LineEntry>,
    /// 本文の `LayoutKey::owner`（0＝既定の `OWNER_TEXT`。[`LineCache::set_owner`]）。
    owner: u32,
}

impl LineCache {
    /// 空のキャッシュ。
    pub fn new() -> Self {
        Self::default()
    }

    /// 本文の `LayoutKey::owner` を設定する（タブの切り替え：[`text_owner`]）。キャッシュは変えない
    /// （呼び出し側が `clear` する）。0 は `OWNER_TEXT`。
    pub fn set_owner(&mut self, owner: u32) {
        self.owner = owner;
    }

    /// 全部捨てる（DPI の変更：R-07）。
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// 持っている行の数。
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// 空か。
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `line` を持っているか（テスト用）。
    pub fn contains(&self, line: usize) -> bool {
        self.map.contains_key(&line)
    }

    /// `first` 行以降（`last_excl` が `Some` ならその手前まで）を捨てる（R-10）。
    pub fn invalidate_lines(&mut self, first: usize, last_excl: Option<usize>) {
        self.map
            .retain(|&l, _| l < first || last_excl.is_some_and(|e| l >= e));
    }

    /// 表示行 `top..bottom_excl` の前後 [`KEEP_LINES`] 行を超えるものを捨てる。
    pub fn trim(&mut self, top: usize, bottom_excl: usize) {
        let lo = top.saturating_sub(KEEP_LINES);
        let hi = bottom_excl.saturating_add(KEEP_LINES);
        self.map.retain(|&l, _| l >= lo && l < hi);
    }

    /// 行の整形結果（必要なら作る）。`want` は長い行の窓の位置を決める。
    pub fn entry(&mut self, ctx: &Ctx, line: usize, want: Want) -> &LineEntry {
        use std::collections::hash_map::Entry;
        let len = ctx.buf.line_end(line) - ctx.buf.line_start(line);
        let owner = if self.owner == 0 {
            OWNER_TEXT
        } else {
            self.owner
        };
        match self.map.entry(line) {
            Entry::Occupied(mut o) => {
                if !(o.get().len == len && o.get().covers(&want)) {
                    o.insert(build(ctx, owner, line, len, want));
                }
                o.into_mut()
            }
            Entry::Vacant(v) => v.insert(build(ctx, owner, line, len, want)),
        }
    }

    /// `line` 行の絶対位置 `abs_pos` の x（行頭から、DIP。横スクロール前）。
    /// 書記素境界がクラスタの内側なら、そのクラスタの左端。
    pub fn x_of(&mut self, ctx: &Ctx, line: usize, abs_pos: usize) -> f32 {
        let start = ctx.buf.line_start(line);
        let len = ctx.buf.line_end(line) - start;
        let rel = abs_pos.saturating_sub(start).min(len);
        let e = self.entry(ctx, line, Want::Pos(rel));
        e.left_x() + e.x_local(rel.saturating_sub(e.win_start()))
    }

    /// `line` 行の行頭からの x に最も近い境界の絶対位置（行の範囲に収まる）。
    pub fn pos_at_x(&mut self, ctx: &Ctx, line: usize, x: f32) -> usize {
        let start = ctx.buf.line_start(line);
        let len = ctx.buf.line_end(line) - start;
        let e = self.entry(ctx, line, Want::X(x, x));
        let rel = e.win_start() + e.pos_local(x - e.left_x());
        start + rel.min(len)
    }
}

/// 表示用テキストと、制御文字があれば対応表を作る（S-09）。
pub fn to_display(src: RopeSlice<'_>) -> (String, Option<Vec<(u32, u32)>>) {
    let mut out = String::with_capacity(src.len_bytes());
    let mut map: Option<Vec<(u32, u32)>> = None;
    let mut orig = 0usize;
    for chunk in src.chunks() {
        let needs = chunk.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7F);
        if !needs {
            out.push_str(chunk);
            orig += chunk.len();
            continue;
        }
        for c in chunk.chars() {
            let sym = match c as u32 {
                0x09 => None,
                0x7F => Some('\u{2421}'),
                u @ 0..=0x1F => char::from_u32(0x2400 + u),
                _ => None,
            };
            match sym {
                Some(s) => {
                    map.get_or_insert_with(Vec::new)
                        .push((orig as u32, out.len() as u32));
                    out.push(s);
                }
                None => out.push(c),
            }
            orig += c.len_utf8();
        }
    }
    (out, map)
}

/// 行の窓の範囲（行頭からのバイト）。書記素境界に合わせる。
fn window_bounds(
    ctx: &Ctx,
    line: usize,
    len: usize,
    slice: &RopeSlice<'_>,
    want: Want,
) -> (usize, usize) {
    let start_abs = ctx.buf.line_start(line);
    let center = match want {
        Want::Pos(p) => slice.char_to_byte(slice.byte_to_char(p.min(len))),
        Want::X(lo, hi) => {
            let cx = ((lo + hi) / 2.0).max(0.0);
            let idx = ((cx / ctx.space_w.max(1.0)) as usize).min(slice.len_chars());
            slice.char_to_byte(idx)
        }
    };
    let floor_g = |rel: usize| ctx.buf.grapheme_floor(start_abs + rel) - start_abs;
    let ceil_g = |rel: usize| {
        let f = floor_g(rel);
        if f == rel {
            rel
        } else {
            (ctx.buf.next_grapheme(start_abs + f) - start_abs).min(len)
        }
    };
    let lo = center.saturating_sub(WINDOW_HALF);
    let hi = (center + WINDOW_HALF).min(len);
    let ws = if lo == 0 { 0 } else { floor_g(lo) };
    let we = if hi >= len { len } else { ceil_g(hi) };
    (ws, we)
}

fn build(ctx: &Ctx, owner: u32, line: usize, len: usize, want: Want) -> LineEntry {
    let slice = ctx.buf.line_text(line);
    let revision = ctx.buf.revision();
    let (ws, we) = if len > WINDOW_THRESHOLD {
        window_bounds(ctx, line, len, &slice, want)
    } else {
        (0, len)
    };
    let (display, map) = if ws == 0 && we == len {
        to_display(slice)
    } else {
        to_display(slice.byte_slice(ws..we))
    };
    let key = LayoutKey {
        owner,
        line: line as u64,
        revision,
    };
    // 空の行は整形しない（幅 0・stops [(0,0)] で `ShapedLine::empty` と同じ）。空のタブごとに空の
    // レイアウトをキャッシュへ積まない（単位 #4：SC-006 の新規タブ 100 個）
    let shaped = if display.is_empty() {
        ShapedLine::empty(key, FontRole::Editor)
    } else {
        ctx.shaper.shape_line(key, &display, FontRole::Editor)
    };
    let window = (len > WINDOW_THRESHOLD).then(|| {
        let before = slice.byte_to_char(ws);
        let after = slice.len_chars() - slice.byte_to_char(we);
        Window {
            start: ws,
            end: we,
            left_x: before as f32 * ctx.space_w,
            tail_x: after as f32 * ctx.space_w,
        }
    });
    LineEntry {
        revision,
        len,
        shaped,
        map,
        window,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_core::{Buffer, Eol};
    use ulide_platform::fake::FakeShaper;

    fn buf(text: &str) -> Buffer {
        Buffer::from_text(text, Eol::Lf)
    }

    fn ctx<'a>(b: &'a Buffer, s: &'a FakeShaper) -> Ctx<'a> {
        Ctx {
            buf: b,
            shaper: s,
            space_w: 8.0,
        }
    }

    // ---- T043 (a)(b) ----

    #[test]
    fn control_chars_become_symbols_with_a_position_map() {
        let b = buf("a\u{1}b\u{7F}c\rd\te");
        let e = LineCache::new()
            .entry(&ctx(&b, &FakeShaper), 0, Want::Pos(0))
            .clone();
        // 0x01 → U+2401、0x7F → U+2421、単独の CR → U+240D。タブはそのまま。
        assert_eq!(e.shaped.handle.text, "a\u{2401}b\u{2421}c\u{240D}d\te");
        let map = e.map.clone().expect("制御文字のある行は対応表を持つ");
        assert_eq!(map, vec![(1, 1), (3, 5), (5, 9)]);
        // 元 → 表示 → 元 の往復（すべての文字境界）
        let text = "a\u{1}b\u{7F}c\rd\te";
        for rel in 0..=text.len() {
            let d = e.disp_of_orig(rel);
            assert_eq!(e.orig_of_disp(d), rel, "rel={rel}");
        }
        assert_eq!(e.disp_of_orig(2), 4); // 記号の後ろ
        // 記号の内側は元の記号の位置へ
        assert_eq!(e.orig_of_disp(2), 1);
        assert_eq!(e.orig_of_disp(3), 1);
    }

    #[test]
    fn plain_lines_have_no_map() {
        let b = buf("hello\tworld\n日本語");
        let mut c = LineCache::new();
        assert!(
            c.entry(&ctx(&b, &FakeShaper), 0, Want::Pos(0))
                .map
                .is_none()
        );
        assert!(
            c.entry(&ctx(&b, &FakeShaper), 1, Want::Pos(0))
                .map
                .is_none()
        );
        assert!(
            c.entry(&ctx(&b, &FakeShaper), 0, Want::Pos(0))
                .window
                .is_none()
        );
    }

    // ---- T043 (c) ----

    #[test]
    fn wide_and_emoji_graphemes_step_by_16() {
        let text = "a漢\u{304B}\u{3099}\u{1F44D}\u{1F3FD}b";
        let b = buf(text);
        let sh = FakeShaper;
        let mut c = LineCache::new();
        let cx = ctx(&b, &sh);
        // a=1 バイト・漢=3・か゛=6・👍🏽=8
        let ends = [0usize, 1, 4, 10, 18, 19];
        let xs = [0.0f32, 8.0, 24.0, 40.0, 56.0, 64.0];
        for (p, x) in ends.iter().zip(xs) {
            assert_eq!(c.x_of(&cx, 0, *p), x, "pos {p}");
        }
        // クラスタの内側（濁点の前）は左端
        assert_eq!(c.x_of(&cx, 0, 7), 24.0);
        // x → 最も近い境界
        assert_eq!(c.pos_at_x(&cx, 0, 30.0), 4); // 24 と 40 の間で 24 に近い
        assert_eq!(c.pos_at_x(&cx, 0, 33.0), 10);
        assert_eq!(c.pos_at_x(&cx, 0, -5.0), 0);
        assert_eq!(c.pos_at_x(&cx, 0, 9999.0), 19);
    }

    #[test]
    fn x_and_pos_use_the_position_map() {
        // 記号（U+2401）は FakeShaper では 16 DIP。元のバイト位置 2 は 0x01 の次
        let b = buf("a\u{1}b");
        let mut c = LineCache::new();
        let cx = ctx(&b, &FakeShaper);
        assert_eq!(c.x_of(&cx, 0, 1), 8.0);
        assert_eq!(c.x_of(&cx, 0, 2), 24.0);
        assert_eq!(c.x_of(&cx, 0, 3), 32.0);
        assert_eq!(c.pos_at_x(&cx, 0, 10.0), 1);
        assert_eq!(c.pos_at_x(&cx, 0, 17.0), 2);
    }

    #[test]
    fn x_of_uses_absolute_positions_on_later_lines() {
        let b = buf("abc\nxy日");
        let mut c = LineCache::new();
        let cx = ctx(&b, &FakeShaper);
        assert_eq!(c.x_of(&cx, 1, 4), 0.0);
        assert_eq!(c.x_of(&cx, 1, 6), 16.0);
        assert_eq!(c.pos_at_x(&cx, 1, 100.0), b.line_end(1));
        assert_eq!(c.pos_at_x(&cx, 1, 9.0), 5);
    }

    // ---- T026：長い行の窓 ----

    fn long_line() -> String {
        // 40,000 バイト。窓の中に 1 バイトずつ違いが出るよう数字を混ぜる
        (0..40_000)
            .map(|i| char::from(b'a' + (i % 26) as u8))
            .collect()
    }

    #[test]
    fn long_line_shapes_about_two_kilobytes() {
        let text = long_line();
        let b = buf(&text);
        let mut c = LineCache::new();
        let cx = ctx(&b, &FakeShaper);
        // 中ほどの x（20,000 文字目 = 160,000 DIP）
        let e = c.entry(&cx, 0, Want::X(160_000.0, 160_800.0)).clone();
        let w = e.window.expect("窓がある");
        assert_eq!(e.shaped.handle.text.len(), w.end - w.start);
        assert!(
            (2040..=2056).contains(&e.shaped.handle.text.len()),
            "{}",
            e.shaped.handle.text.len()
        );
        assert_eq!(w.left_x, w.start as f32 * 8.0);
        // 窓の中で x_of / pos_at_x が正しい
        let p = 20_000;
        assert_eq!(c.x_of(&cx, 0, p), p as f32 * 8.0);
        assert_eq!(c.pos_at_x(&cx, 0, 160_000.0 + 3.0), p);
        assert_eq!(c.pos_at_x(&cx, 0, 160_000.0 + 5.0), p + 1);
        // 全体の幅は窓の外も半角幅で見積もる
        assert_eq!(c.entry(&cx, 0, Want::Pos(p)).full_width(), 40_000.0 * 8.0);
    }

    #[test]
    fn long_line_window_follows_the_request() {
        let text = long_line();
        let b = buf(&text);
        let mut c = LineCache::new();
        let cx = ctx(&b, &FakeShaper);
        // 先頭：窓は 0 から
        let e = c.entry(&cx, 0, Want::X(0.0, 800.0)).clone();
        assert_eq!(e.window.unwrap().start, 0);
        assert_eq!(e.window.unwrap().end, 1074); // 中心 50 文字目 + 1,024
        // 窓の外の位置を求めると窓が作り直される
        assert_eq!(c.x_of(&cx, 0, 30_000), 240_000.0);
        let w = c.entry(&cx, 0, Want::Pos(30_000)).window.unwrap();
        assert!(w.start <= 30_000 && 30_000 <= w.end);
        // 末尾：窓の終わりは行末
        let e = c.entry(&cx, 0, Want::Pos(40_000));
        assert_eq!(e.window.unwrap().end, 40_000);
        // 窓の中の要求は作り直さない（revision が同じ・窓が同じ）
        let w1 = c.entry(&cx, 0, Want::Pos(39_500)).window.unwrap();
        let w2 = c.entry(&cx, 0, Want::Pos(39_900)).window.unwrap();
        assert_eq!(w1, w2);
    }

    #[test]
    fn long_line_window_aligns_to_grapheme_boundaries() {
        // 3 バイトの文字（漢）の連続：窓の端は文字（書記素）の境界
        let text: String = "漢".repeat(5000);
        let b = buf(&text);
        let mut c = LineCache::new();
        let cx = ctx(&b, &FakeShaper);
        let e = c.entry(&cx, 0, Want::Pos(7500)).clone();
        let w = e.window.unwrap();
        assert_eq!(w.start % 3, 0);
        assert_eq!(w.end % 3, 0);
        assert!(e.shaped.handle.text.chars().all(|c| c == '漢'));
    }

    // ---- キャッシュの管理 ----

    #[test]
    fn invalidate_and_trim() {
        let text: String = (0..300).map(|i| format!("l{i}\n")).collect();
        let b = buf(&text);
        let mut c = LineCache::new();
        let cx = ctx(&b, &FakeShaper);
        for l in 0..300 {
            c.entry(&cx, l, Want::Pos(0));
        }
        assert_eq!(c.len(), 300);
        c.trim(100, 120);
        assert!(c.contains(36) && c.contains(183));
        assert!(!c.contains(35) && !c.contains(184));
        c.invalidate_lines(110, Some(112));
        assert!(!c.contains(110) && !c.contains(111) && c.contains(112) && c.contains(109));
        c.invalidate_lines(150, None);
        assert!(c.contains(149) && !c.contains(150) && !c.contains(183));
        c.clear();
        assert!(c.is_empty());
    }

    #[test]
    fn stale_entry_with_a_different_length_is_rebuilt() {
        let mut b = buf("abc");
        let mut c = LineCache::new();
        assert_eq!(c.entry(&ctx(&b, &FakeShaper), 0, Want::Pos(0)).len, 3);
        b.insert(3, "de");
        let e = c.entry(&ctx(&b, &FakeShaper), 0, Want::Pos(0));
        assert_eq!(e.len, 5);
        assert_eq!(e.shaped.handle.text, "abcde");
    }
}
