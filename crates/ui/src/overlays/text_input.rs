//! 1 行の入力欄 `TextInput`（M-033 §4.4、research R-08）。
//!
//! OS に依存しない部品。検索バー（単位 #7）のほか、単位 #8・#9 の入力欄でも使う。見つけ方・置換のような
//! 用途の知識は持たない。整形は `serial` が変わったときの 1 回だけで、キャレット・クリック位置・IME の
//! 矩形は保持した `ShapedLine::stops` から求める。

use std::ops::Range;

use ulide_core::{Buffer, Eol};
use ulide_platform::ui::{
    Clipboard, Color, Composition, FontRole, ImeEvent, KeyEvent, LayoutKey, MouseButton,
    MouseEvent, MouseKind, PointDip, RectDip, Renderer, ShapedLine, TextShaper,
};

use crate::keymap::vk;
use crate::theme::Theme;

/// 欄の左右の余白（DIP）。
const PAD: f32 = 4.0;
const VK_BACK: u16 = 0x08;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_A: u16 = 0x41;
const VK_C: u16 = 0x43;
const VK_V: u16 = 0x56;
const VK_X: u16 = 0x58;
const VK_Y: u16 = 0x59;
const VK_Z: u16 = 0x5A;

/// 入力 1 回の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputResult {
    /// 内容が変わった。
    Changed,
    /// キャレット・選択・変換中の文字列だけが変わった（処理はしたが内容は不変もここに含む）。
    Moved,
    /// Enter。
    Commit,
    /// Esc。
    Cancel,
    /// この部品では処理しない（呼び出し側が他へ渡してよい。Ctrl+Z で段が無い等）。
    Ignored,
}

/// 1 行の入力欄。
#[derive(Debug)]
pub struct TextInput {
    text: String,
    /// バイト位置（書記素境界）。
    caret: usize,
    anchor: usize,
    max_chars: usize,
    /// 直前の 1 段（編集前の `(text, caret)`）。
    undo: Option<(String, usize)>,
    redo: Option<(String, usize)>,
    /// 直前の編集が文字入力か（連続する文字入力を 1 段にまとめる）。
    merging: bool,
    composition: Option<Composition>,
    owner: u32,
    /// 内容・変換中の文字列が変わるたびに増える（`LayoutKey.revision`）。
    serial: u64,
    scroll_x: f32,
    /// 最後の整形結果（`handle.key.revision` が整形時の `serial`）。
    shaped: Option<ShapedLine>,
    drag: bool,
}

impl TextInput {
    /// 空の入力欄。`owner` は `LayoutKey.owner`、`max_chars` は文字数の上限。
    pub fn new(owner: u32, max_chars: usize) -> Self {
        Self {
            text: String::new(),
            caret: 0,
            anchor: 0,
            max_chars,
            undo: None,
            redo: None,
            merging: false,
            composition: None,
            owner,
            serial: 0,
            scroll_x: 0.0,
            shaped: None,
            drag: false,
        }
    }

    /// 内容を置き換える（最初の `\r`／`\n` の前まで、`max_chars` 文字まで）。キャレットは末尾。履歴は変えない。
    pub fn set_text(&mut self, s: &str) {
        let s = s.split(['\r', '\n']).next().unwrap_or("");
        self.text = s.chars().take(self.max_chars).collect();
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.composition = None;
        self.merging = false;
        self.serial += 1;
    }

    /// 全体を選択する（キャレットは末尾）。
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// 内容。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// キャレットのバイト位置。
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// 選択範囲（バイト。空ならキャレット位置）。
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    /// IME の変換中か。
    pub fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    /// 横のずれ（DIP）。
    pub fn scroll_x(&self) -> f32 {
        self.scroll_x
    }

    /// Undo／Redo の履歴を捨てる（置換の実行時：A-010）。
    pub fn clear_history(&mut self) {
        self.undo = None;
        self.redo = None;
        self.merging = false;
    }

    // ---- 内部 ----

    fn gb(&self) -> Buffer {
        Buffer::from_text(&self.text, Eol::Lf)
    }

    fn move_to(&mut self, pos: usize, shift: bool) -> TextInputResult {
        self.caret = pos;
        if !shift {
            self.anchor = pos;
        }
        TextInputResult::Moved
    }

    /// `r` を `ins` に置き換える（`max_chars` を超える分は捨てる）。内容が変わったら true。
    fn edit(&mut self, r: Range<usize>, ins: &str, merge: bool) -> bool {
        let room = self
            .max_chars
            .saturating_sub(self.text.chars().count() - self.text[r.clone()].chars().count());
        let ins: String = ins.chars().take(room).collect();
        if r.is_empty() && ins.is_empty() {
            return false;
        }
        if !(merge && self.merging) {
            self.undo = Some((self.text.clone(), self.caret));
        }
        self.merging = merge;
        self.redo = None;
        self.text.replace_range(r.clone(), &ins);
        self.caret = r.start + ins.len();
        self.anchor = self.caret;
        self.serial += 1;
        true
    }

    fn edited(changed: bool) -> TextInputResult {
        if changed {
            TextInputResult::Changed
        } else {
            TextInputResult::Moved
        }
    }

    /// Backspace／Delete：選択があればそれを、無ければ前／次の書記素を消す。
    fn delete(&mut self, forward: bool) -> TextInputResult {
        let mut r = self.selection();
        if r.is_empty() {
            let gb = self.gb();
            r = if forward {
                self.caret..gb.next_grapheme(self.caret)
            } else {
                gb.prev_grapheme(self.caret)..self.caret
            };
        }
        Self::edited(self.edit(r, "", false))
    }

    /// 取り替え（Undo／Redo）。段が無ければ `Ignored`。
    fn swap_history(&mut self, redo: bool) -> TextInputResult {
        let slot = if redo { &mut self.redo } else { &mut self.undo };
        let Some((t, c)) = slot.take() else {
            return TextInputResult::Ignored;
        };
        let cur = (std::mem::replace(&mut self.text, t), self.caret);
        *(if redo { &mut self.undo } else { &mut self.redo }) = Some(cur);
        self.caret = c.min(self.text.len());
        self.anchor = self.caret;
        self.merging = false;
        self.serial += 1;
        TextInputResult::Changed
    }

    /// 表示用のテキスト（変換中の文字列を選択の先頭に差し込む）。
    fn display_text(&self) -> String {
        match &self.composition {
            Some(c) => {
                let at = self.selection().start;
                format!("{}{}{}", &self.text[..at], c.text, &self.text[at..])
            }
            None => self.text.clone(),
        }
    }

    /// 表示テキスト内のバイト位置 `d` の x（DIP、ずれ前）。
    fn x_at(&self, d: usize) -> f32 {
        let Some(s) = &self.shaped else { return 0.0 };
        let i = s.stops.partition_point(|&(o, _)| o as usize <= d);
        i.checked_sub(1).map_or(0.0, |i| s.stops[i].1)
    }

    /// キャレット（変換中は変換中の文字列のカーソル）の表示テキスト内のバイト位置。
    fn caret_disp(&self) -> usize {
        match &self.composition {
            Some(c) => self.selection().start + c.cursor.min(c.text.len()),
            None => self.caret,
        }
    }

    fn caret_x(&self) -> f32 {
        self.x_at(self.caret_disp())
    }

    /// 欄の x から最も近い書記素境界のバイト位置（`text` 内）。
    fn byte_at(&self, x: f32, rect: RectDip) -> usize {
        let Some(s) = &self.shaped else { return 0 };
        let lx = x - rect.x - PAD + self.scroll_x;
        let d = s
            .stops
            .iter()
            .min_by(|a, b| (a.1 - lx).abs().total_cmp(&(b.1 - lx).abs()))
            .map_or(0, |&(o, _)| o as usize);
        let b = match &self.composition {
            Some(c) => {
                let lo = self.selection().start;
                let n = c.text.len();
                if d >= lo + n { d - n } else { d.min(lo) }
            }
            None => d,
        };
        self.gb().grapheme_floor(b)
    }

    fn rect_at(&self, x: f32, w: f32, rect: RectDip) -> RectDip {
        RectDip {
            x: rect.x + PAD - self.scroll_x + x,
            y: rect.y + 1.0,
            w,
            h: (rect.h - 2.0).max(0.0),
        }
    }

    // ---- 入力 ----

    /// キー入力。上に無い組み合わせは `Ignored`。クリップボードを開けない・空のときは何もしない（`Moved`）。
    pub fn on_key(&mut self, e: &KeyEvent, clip: &dyn Clipboard) -> TextInputResult {
        use TextInputResult::{Cancel, Commit, Ignored, Moved};
        self.merging = false;
        if e.composing {
            return Moved;
        }
        if e.alt {
            return Ignored;
        }
        let len = self.text.len();
        if e.ctrl {
            return match e.vk {
                VK_A => {
                    self.select_all();
                    Moved
                }
                VK_C | VK_X => {
                    let r = self.selection();
                    if r.is_empty() || clip.set_text(&self.text[r.clone()]).is_err() {
                        return Moved;
                    }
                    if e.vk == VK_X {
                        Self::edited(self.edit(r, "", false))
                    } else {
                        Moved
                    }
                }
                VK_V => {
                    if let Ok(Some(s)) = clip.get_text() {
                        let s = s.split(['\r', '\n']).next().unwrap_or("");
                        return Self::edited(self.edit(self.selection(), s, false));
                    }
                    Moved
                }
                VK_Z => self.swap_history(false),
                VK_Y => self.swap_history(true),
                _ => Ignored,
            };
        }
        match e.vk {
            vk::RETURN => Commit,
            vk::ESCAPE => Cancel,
            VK_BACK => self.delete(false),
            vk::DELETE => self.delete(true),
            VK_HOME => self.move_to(0, e.shift),
            VK_END => self.move_to(len, e.shift),
            vk::LEFT | vk::RIGHT => {
                let sel = self.selection();
                let left = e.vk == vk::LEFT;
                if !e.shift && !sel.is_empty() {
                    return self.move_to(if left { sel.start } else { sel.end }, false);
                }
                let gb = self.gb();
                let to = if left {
                    gb.prev_grapheme(self.caret)
                } else {
                    gb.next_grapheme(self.caret)
                };
                self.move_to(to, e.shift)
            }
            _ => Ignored,
        }
    }

    /// WM_CHAR の文字列。制御文字（U+0000〜U+001F・U+007F）は捨て、選択があれば置き換える。
    /// 連続する文字入力は Undo の 1 段にまとまる。何も入らなければ `Ignored`。
    pub fn on_char(&mut self, s: &str) -> TextInputResult {
        let s: String = s.chars().filter(|c| !c.is_ascii_control()).collect();
        if self.edit(self.selection(), &s, true) {
            TextInputResult::Changed
        } else {
            TextInputResult::Ignored
        }
    }

    /// IME の通知。変換中は `Moved`（内容は不変・`serial` は増える）、確定は `Changed`。
    pub fn on_ime(&mut self, ev: &ImeEvent) -> TextInputResult {
        self.serial += 1;
        match ev {
            ImeEvent::Composition(c) => {
                self.composition = Some(c.clone()).filter(|c| !c.text.is_empty())
            }
            ImeEvent::End => self.composition = None,
            ImeEvent::Commit(s) => {
                self.composition = None;
                let s: String = s.chars().filter(|c| !c.is_ascii_control()).collect();
                return Self::edited(self.edit(self.selection(), &s, false));
            }
        }
        TextInputResult::Moved
    }

    /// マウス。`rect` は欄の矩形。左ボタンのクリック・Shift＋クリック・ドラッグ・ダブルクリック（単語）。
    /// この部品が扱ったら true。
    pub fn on_mouse(&mut self, e: &MouseEvent, rect: RectDip, shaper: &dyn TextShaper) -> bool {
        self.ensure_shaped(shaper, rect);
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick
                if e.button == MouseButton::Left && rect.contains(e.pos) =>
            {
                self.merging = false;
                let b = self.byte_at(e.pos.x, rect);
                if e.kind == MouseKind::DoubleClick {
                    let w = self.gb().word_at(b);
                    (self.anchor, self.caret, self.drag) = (w.start, w.end, false);
                } else {
                    self.drag = true;
                    self.move_to(b, e.shift);
                }
                true
            }
            MouseKind::Move if self.drag => {
                self.caret = self.byte_at(e.pos.x, rect);
                true
            }
            MouseKind::Up => std::mem::take(&mut self.drag),
            _ => false,
        }
    }

    // ---- 整形・描画 ----

    /// 内容・変換中の文字列が変わっていれば整形し直し、キャレットが見える最小量だけ `scroll_x` をずらす。
    pub fn ensure_shaped(&mut self, shaper: &dyn TextShaper, rect: RectDip) {
        if self
            .shaped
            .as_ref()
            .is_none_or(|s| s.handle.key.revision != self.serial)
        {
            let key = LayoutKey {
                owner: self.owner,
                line: 0,
                revision: self.serial,
            };
            self.shaped = Some(shaper.shape_line(key, &self.display_text(), FontRole::Ui));
        }
        let inner = (rect.w - 2.0 * PAD).max(1.0);
        let width = self.shaped.as_ref().map_or(0.0, |s| s.width);
        let cx = self.caret_x();
        let mut s = self.scroll_x.clamp(0.0, (width + 1.0 - inner).max(0.0));
        if cx < s {
            s = cx;
        } else if cx + 1.0 > s + inner {
            s = cx + 1.0 - inner;
        }
        self.scroll_x = s.max(0.0);
    }

    /// キャレットの矩形（クライアント座標。保持した整形結果から求め、整形しない）。
    pub fn caret_rect(&self, rect: RectDip) -> RectDip {
        self.rect_at(self.caret_x(), 1.0, rect)
    }

    /// IME の位置合わせ用：変換中は変換中の文字列内、そうでなければ `text` 内の `byte` の文字の矩形。
    /// まだ整形していなければ `None`。整形しない。
    pub fn char_rect(&self, byte: usize, rect: RectDip) -> Option<RectDip> {
        self.shaped.as_ref()?;
        let d = match &self.composition {
            Some(c) => self.selection().start + byte.min(c.text.len()),
            None => byte.min(self.text.len()),
        };
        Some(self.rect_at(self.x_at(d), 1.0, rect))
    }

    /// 描く。`frame` は枠の色（通常・フォーカス・エラーは呼び出し側が選ぶ）。キャレットは `focused` のときだけ（点滅しない）。
    pub fn paint(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        theme: &Theme,
        rect: RectDip,
        focused: bool,
        frame: Color,
    ) {
        self.ensure_shaped(shaper, rect);
        r.fill_rect(rect, theme.bg);
        let lh = shaper.font_metrics(FontRole::Ui).line_h;
        let y = rect.y + ((rect.h - lh) / 2.0).max(0.0);
        let ox = rect.x + PAD - self.scroll_x;
        let (lo, hi) = (rect.x + 1.0, rect.right() - 1.0);
        let sel = self.selection();
        if !sel.is_empty() && self.composition.is_none() {
            let (a, b) = (
                (ox + self.x_at(sel.start)).max(lo),
                (ox + self.x_at(sel.end)).min(hi),
            );
            if b > a {
                r.fill_rect(
                    RectDip {
                        x: a,
                        y,
                        w: b - a,
                        h: lh,
                    },
                    theme.selection,
                );
            }
        }
        if let Some(s) = &self.shaped {
            r.draw_shaped(s, PointDip { x: ox, y }, theme.fg, &[]);
        }
        if let Some(c) = &self.composition {
            let at = sel.start;
            let all = [whole(c)];
            let clauses = if c.clauses.is_empty() {
                &all[..]
            } else {
                &c.clauses[..]
            };
            for cl in clauses {
                let (a, b) = (
                    ox + self.x_at(at + cl.range.start),
                    ox + self.x_at(at + cl.range.end),
                );
                let (a, b) = (a.max(lo), b.min(hi));
                if b > a {
                    let yy = y + lh - 1.0;
                    let w = if cl.target { 2.0 } else { 1.0 };
                    r.draw_line(
                        PointDip { x: a, y: yy },
                        PointDip { x: b, y: yy },
                        theme.fg,
                        w,
                    );
                }
            }
        }
        if focused {
            let cx = ox + self.caret_x();
            if cx >= lo && cx < hi {
                r.fill_rect(
                    RectDip {
                        x: cx,
                        y,
                        w: 1.0,
                        h: lh,
                    },
                    theme.caret,
                );
            }
        }
        r.stroke_rect(rect, frame, 1.0);
    }
}

/// 文節の区切りが無い変換中の文字列全体を 1 つの文節として扱う。
fn whole(c: &Composition) -> ulide_platform::ui::Clause {
    ulide_platform::ui::Clause {
        range: 0..c.text.len(),
        target: false,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use ulide_platform::fake::{DrawOp, FakeClipboard, RecordingRenderer};
    use ulide_platform::ui::{Clause, FontMetrics, MonoShaper, SizeDip};

    use super::*;
    use crate::theme::LIGHT;

    const R: RectDip = RectDip {
        x: 10.0,
        y: 5.0,
        w: 100.0,
        h: 22.0,
    };
    const FRAME: Color = Color(0x123456);

    fn new() -> TextInput {
        TextInput::new(0xFFFF_FF01, 1000)
    }

    fn key(vk: u16, ctrl: bool, shift: bool) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl,
            shift,
            alt: false,
            repeat: false,
            composing: false,
        }
    }

    fn press(t: &mut TextInput, vk: u16) -> TextInputResult {
        t.on_key(&key(vk, false, false), &FakeClipboard::default())
    }

    fn ctrl(t: &mut TextInput, vk: u16, c: &FakeClipboard) -> TextInputResult {
        t.on_key(&key(vk, true, false), c)
    }

    fn typed(t: &mut TextInput, s: &str) {
        for ch in s.chars() {
            t.on_char(&ch.to_string());
        }
    }

    fn mouse(kind: MouseKind, x: f32, shift: bool) -> MouseEvent {
        MouseEvent {
            kind,
            button: MouseButton::Left,
            pos: PointDip { x, y: 15.0 },
            ctrl: false,
            shift,
            time_ms: 0,
        }
    }

    fn comp(s: &str) -> Composition {
        Composition {
            text: s.into(),
            clauses: vec![],
            cursor: s.len(),
        }
    }

    // contracts/ui-findbar.md §2 T01〜T16

    #[test]
    fn t01_typing() {
        let mut t = new();
        assert_eq!(t.on_char("a"), TextInputResult::Changed);
        typed(&mut t, "bc");
        assert_eq!((t.text(), t.caret()), ("abc", 3));
    }

    #[test]
    fn t02_backspace_and_delete() {
        let mut t = new();
        t.set_text("abc");
        assert_eq!(press(&mut t, VK_BACK), TextInputResult::Changed);
        assert_eq!(t.text(), "ab");
        t.set_text("abc");
        press(&mut t, vk::LEFT);
        press(&mut t, vk::LEFT);
        press(&mut t, vk::DELETE);
        assert_eq!(t.text(), "ac");
        press(&mut t, VK_HOME);
        assert_eq!(
            press(&mut t, VK_BACK),
            TextInputResult::Moved,
            "先頭では何も消えない"
        );
    }

    #[test]
    fn t03_home_shift_end_selects() {
        let mut t = new();
        t.set_text("abc");
        press(&mut t, VK_HOME);
        assert_eq!(
            t.on_key(&key(VK_END, false, true), &FakeClipboard::default()),
            TextInputResult::Moved
        );
        assert_eq!(t.selection(), 0..3);
        press(&mut t, vk::LEFT);
        assert_eq!((t.selection(), t.caret()), (0..0, 0), "選択を解いて左端へ");
    }

    #[test]
    fn t04_grapheme_steps_over_multibyte() {
        let mut t = new();
        t.set_text("日本語");
        press(&mut t, vk::LEFT);
        assert_eq!(t.caret(), 6);
    }

    #[test]
    fn t05_combining_mark_is_one_grapheme() {
        let mut t = new();
        t.set_text("e\u{301}x");
        press(&mut t, VK_HOME);
        press(&mut t, vk::RIGHT);
        assert_eq!(t.caret(), 3);
        press(&mut t, VK_BACK);
        assert_eq!(t.text(), "x");
    }

    #[test]
    fn t06_copy() {
        let (mut t, c) = (new(), FakeClipboard::default());
        t.set_text("abc");
        ctrl(&mut t, VK_A, &c);
        assert_eq!(ctrl(&mut t, VK_C, &c), TextInputResult::Moved);
        assert_eq!(c.text.borrow().as_deref(), Some("abc"));
        assert_eq!(t.text(), "abc");
    }

    #[test]
    fn t07_cut() {
        let (mut t, c) = (new(), FakeClipboard::default());
        t.set_text("abc");
        t.select_all();
        assert_eq!(ctrl(&mut t, VK_X, &c), TextInputResult::Changed);
        assert_eq!(c.text.borrow().as_deref(), Some("abc"));
        assert_eq!(t.text(), "");
    }

    #[test]
    fn t08_paste_stops_at_first_newline() {
        let (mut t, c) = (new(), FakeClipboard::default());
        *c.text.borrow_mut() = Some("abc\r\ndef".into());
        assert_eq!(ctrl(&mut t, VK_V, &c), TextInputResult::Changed);
        assert_eq!(t.text(), "abc");
    }

    #[test]
    fn t09_limit_counts_chars() {
        let mut t = new();
        t.set_text(&"x".repeat(999));
        assert_eq!(t.on_char("あい"), TextInputResult::Changed);
        assert_eq!(t.text().chars().count(), 1000);
        assert!(t.text().ends_with('あ'));
        assert_eq!(t.on_char("z"), TextInputResult::Ignored);
    }

    #[test]
    fn t10_paste_at_limit_is_noop() {
        let (mut t, c) = (new(), FakeClipboard::default());
        t.set_text(&"x".repeat(1000));
        *c.text.borrow_mut() = Some("xyz".into());
        ctrl(&mut t, VK_V, &c);
        assert_eq!(t.text(), "x".repeat(1000));
    }

    #[test]
    fn t10b_clipboard_failure_changes_nothing() {
        use ulide_platform::ErrorKind;
        let (mut t, c) = (new(), FakeClipboard::default());
        t.set_text("abc");
        t.select_all();
        c.set_err.set(Some(ErrorKind::Locked));
        c.get_err.set(Some(ErrorKind::Locked));
        assert_eq!(ctrl(&mut t, VK_X, &c), TextInputResult::Moved);
        assert_eq!(ctrl(&mut t, VK_V, &c), TextInputResult::Moved);
        assert_eq!(t.text(), "abc");
    }

    #[test]
    fn t11_undo_redo_merges_typing() {
        let (mut t, c) = (new(), FakeClipboard::default());
        typed(&mut t, "abc");
        assert_eq!(ctrl(&mut t, VK_Z, &c), TextInputResult::Changed);
        assert_eq!(t.text(), "");
        assert_eq!(ctrl(&mut t, VK_Y, &c), TextInputResult::Changed);
        assert_eq!((t.text(), t.caret()), ("abc", 3));
    }

    #[test]
    fn t12_no_level_is_ignored() {
        let (mut t, c) = (new(), FakeClipboard::default());
        assert_eq!(ctrl(&mut t, VK_Z, &c), TextInputResult::Ignored);
        assert_eq!(ctrl(&mut t, VK_Y, &c), TextInputResult::Ignored);
        typed(&mut t, "a");
        t.clear_history();
        assert_eq!(ctrl(&mut t, VK_Z, &c), TextInputResult::Ignored);
    }

    #[test]
    fn t13_control_chars_are_dropped() {
        let mut t = new();
        for s in ["\r", "\t", "\u{1b}", "\u{7f}", "\u{0}"] {
            assert_eq!(t.on_char(s), TextInputResult::Ignored);
        }
        assert_eq!(t.text(), "");
        t.on_char("a\tb");
        assert_eq!(t.text(), "ab");
    }

    #[test]
    fn t14_composition_does_not_touch_text() {
        let mut t = new();
        typed(&mut t, "ab");
        let before = t.serial;
        assert_eq!(
            t.on_ime(&ImeEvent::Composition(comp("にほん"))),
            TextInputResult::Moved
        );
        assert!(t.is_composing());
        assert_eq!(t.text(), "ab");
        assert!(t.serial > before);
        t.ensure_shaped(&MonoShaper, R);
        assert_eq!(t.shaped.as_ref().unwrap().handle.text, "abにほん");
    }

    #[test]
    fn t15_commit_inserts_at_caret() {
        let mut t = new();
        typed(&mut t, "ab");
        t.on_ime(&ImeEvent::Composition(comp("にほん")));
        assert_eq!(
            t.on_ime(&ImeEvent::Commit("日本".into())),
            TextInputResult::Changed
        );
        assert_eq!(
            (t.text(), t.caret(), t.is_composing()),
            ("ab日本", 8, false)
        );
        t.on_ime(&ImeEvent::Composition(comp("あ")));
        assert_eq!(t.on_ime(&ImeEvent::End), TextInputResult::Moved);
        assert!(!t.is_composing());
    }

    #[test]
    fn t16_scroll_keeps_caret_visible() {
        let mut t = new();
        t.set_text(&"a".repeat(20)); // 幅 160 > 欄の内側 92
        t.ensure_shaped(&MonoShaper, R);
        assert_eq!(t.scroll_x(), 160.0 + 1.0 - 92.0);
        press(&mut t, VK_HOME);
        t.ensure_shaped(&MonoShaper, R);
        assert_eq!(t.scroll_x(), 0.0);
        press(&mut t, VK_END);
        t.ensure_shaped(&MonoShaper, R);
        assert!(t.scroll_x() > 0.0);
        let cr = t.caret_rect(R);
        assert!(cr.x >= R.x && cr.right() <= R.right());
    }

    #[test]
    fn mouse_click_shift_drag_double() {
        let (mut t, s) = (new(), MonoShaper);
        t.set_text("abc def");
        let at = |i: f32| R.x + PAD + 8.0 * i + 1.0;
        assert!(t.on_mouse(&mouse(MouseKind::Down, at(2.0), false), R, &s));
        assert_eq!(t.selection(), 2..2);
        assert!(t.on_mouse(&mouse(MouseKind::Move, at(5.0), false), R, &s));
        assert_eq!(t.selection(), 2..5);
        assert!(t.on_mouse(&mouse(MouseKind::Up, at(5.0), false), R, &s));
        assert!(
            !t.on_mouse(&mouse(MouseKind::Move, at(1.0), false), R, &s),
            "ドラッグ中でなければ無視"
        );
        t.on_mouse(&mouse(MouseKind::Down, at(1.0), true), R, &s);
        assert_eq!(t.selection(), 1..2, "Shift＋クリックはアンカーを保つ");
        t.on_mouse(&mouse(MouseKind::DoubleClick, at(5.0), false), R, &s);
        assert_eq!(t.selection(), 4..7);
        assert!(!t.on_mouse(&mouse(MouseKind::Down, R.right() + 5.0, false), R, &s));
    }

    #[test]
    fn char_rect_follows_composition() {
        let (mut t, s) = (new(), MonoShaper);
        typed(&mut t, "ab");
        assert!(t.char_rect(0, R).is_none(), "整形前は None");
        t.on_ime(&ImeEvent::Composition(comp("にほん")));
        t.ensure_shaped(&s, R);
        let x0 = t.char_rect(0, R).unwrap().x;
        assert_eq!(t.char_rect(3, R).unwrap().x, x0 + 8.0, "2 文字目");
        assert_eq!(x0, R.x + PAD + 16.0);
        assert_eq!(
            t.caret_rect(R).x,
            R.x + PAD + 8.0 * 5.0,
            "変換中のカーソルは文字列の末尾"
        );
    }

    /// `shape_line` の呼び出し回数を数える。
    struct Counting(Cell<usize>);
    impl TextShaper for Counting {
        fn font_metrics(&self, f: FontRole) -> FontMetrics {
            MonoShaper.font_metrics(f)
        }
        fn shape_line(&self, k: LayoutKey, s: &str, f: FontRole) -> ShapedLine {
            self.0.set(self.0.get() + 1);
            MonoShaper.shape_line(k, s, f)
        }
        fn measure(&self, s: &str, f: FontRole) -> SizeDip {
            MonoShaper.measure(s, f)
        }
    }

    #[test]
    fn shapes_only_when_serial_changes() {
        let (mut t, s, mut r) = (new(), Counting(Cell::new(0)), RecordingRenderer::new());
        typed(&mut t, "abc");
        for _ in 0..3 {
            t.paint(&mut r, &s, &LIGHT, R, true, FRAME);
        }
        assert_eq!(s.0.get(), 1);
        press(&mut t, vk::LEFT); // 動かしただけ
        t.paint(&mut r, &s, &LIGHT, R, true, FRAME);
        t.caret_rect(R);
        t.char_rect(0, R);
        assert_eq!(s.0.get(), 1);
        t.on_char("d");
        t.paint(&mut r, &s, &LIGHT, R, true, FRAME);
        assert_eq!(s.0.get(), 2);
    }

    #[test]
    fn paint_draws_bg_selection_text_caret_frame() {
        let (mut t, mut r) = (new(), RecordingRenderer::new());
        t.set_text("abc");
        t.on_key(&key(VK_HOME, false, false), &FakeClipboard::default());
        t.on_key(&key(vk::RIGHT, false, true), &FakeClipboard::default());
        t.paint(&mut r, &MonoShaper, &LIGHT, R, true, FRAME);
        let o = &r.ops;
        assert!(matches!(o[0], DrawOp::FillRect { r, c } if r == R && c == LIGHT.bg));
        assert!(o.iter().any(
            |d| matches!(d, DrawOp::FillRect { r, c } if *c == LIGHT.selection && r.w == 8.0)
        ));
        assert!(o.iter().any(|d| matches!(d, DrawOp::DrawShaped { text, c, runs, .. } if text == "abc" && *c == LIGHT.fg && runs.is_empty())));
        assert!(
            o.iter()
                .any(|d| matches!(d, DrawOp::FillRect { r, c } if *c == LIGHT.caret && r.w == 1.0))
        );
        assert!(
            matches!(o.last(), Some(DrawOp::StrokeRect { r, c, width }) if *r == R && *c == FRAME && *width == 1.0)
        );
        // フォーカスが無ければキャレットは描かない
        let mut r2 = RecordingRenderer::new();
        t.paint(&mut r2, &MonoShaper, &LIGHT, R, false, FRAME);
        assert!(
            !r2.ops
                .iter()
                .any(|d| matches!(d, DrawOp::FillRect { c, .. } if *c == LIGHT.caret))
        );
    }

    #[test]
    fn paint_underlines_composition_clauses() {
        let (mut t, mut r) = (new(), RecordingRenderer::new());
        let mut c = comp("にほん");
        c.clauses = vec![
            Clause {
                range: 0..6,
                target: true,
            },
            Clause {
                range: 6..9,
                target: false,
            },
        ];
        t.on_ime(&ImeEvent::Composition(c));
        t.paint(&mut r, &MonoShaper, &LIGHT, R, true, FRAME);
        let w: Vec<f32> = r
            .ops
            .iter()
            .filter_map(|d| match d {
                DrawOp::DrawLine { width, .. } => Some(*width),
                _ => None,
            })
            .collect();
        assert_eq!(w, [2.0, 1.0]);
    }
}
