//! 行へ移動 `GotoLine`（Ctrl+G：specs/017-vscode-keybindings research R-05）。
//!
//! `QuickOpen` の入力の段と同じ位置・幅・配色に、1 行の入力欄と案内（1 行）だけを重ねて出す。
//! Ctrl+G で作り、閉じたら捨てる（起動時には何も作らない：原則 III）。案内・エラーの文字列は開いたときと
//! Enter のときしか変わらないが、キャッシュには入れない（`draw_transient_text`）。

use ulide_platform::ui::{
    Clipboard, CursorShape, FontRole, ImeEvent, KeyEvent, MouseButton, MouseEvent, MouseKind,
    PointDip, RectDip, Renderer, SizeDip, TextShaper, layout_owner,
};

use super::quick_open::{INPUT_ROW_H, MAX_W, SHADOW, SIDE_MARGIN, TOP_GAP};
use super::text_input::{TextInput, TextInputResult};
use crate::keymap::vk;
use crate::messages::{goto_error, goto_hint};
use crate::shell::Area;
use crate::theme::Theme;

/// 入力欄の文字数の上限（「行:列」に十分な長さ）。
const INPUT_MAX_CHARS: usize = 24;
/// 案内（エラー）の段の高さ（DIP）。
const HINT_H: f32 = 22.0;
const PAD: f32 = 4.0;
const INPUT_H: f32 = 22.0;
const TEXT_PAD: f32 = 8.0;
const VK_G: u16 = 0x47;

/// `GotoLine` が呼び出し側（app）へ返す動作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GotoAction {
    /// 移動する（Enter）。`line`・`col` は 0 始まり（`col` は「行:列」の列）。
    Go { line: usize, col: Option<usize> },
    /// 何もせず閉じる（Esc・Ctrl+G）。
    Close,
    /// 閉じて、同じマウスイベントを従来の経路へ渡す（画面外のクリック）。
    CloseAndPass,
}

/// 10 進の ASCII 数字だけの文字列を数にする（桁あふれは最大値に丸める）。空・数字以外は `None`。
fn parse_num(s: &str) -> Option<usize> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(s.bytes().fold(0usize, |n, b| {
        n.saturating_mul(10).saturating_add(usize::from(b - b'0'))
    }))
}

/// 入力を解釈する。「N」または「N:M」（前後の空白は無視）。N は 1 以上（`total` を超えたら `total`）、
/// M は 1 以上。戻り値は 0 始まりの（行, 列）。正しくなければ `None`。
pub fn parse_target(text: &str, total: usize) -> Option<(usize, Option<usize>)> {
    let t = text.trim();
    let (l, c) = match t.split_once(':') {
        Some((l, c)) => (l.trim(), Some(c.trim())),
        None => (t, None),
    };
    let line = parse_num(l).filter(|&n| n >= 1)?;
    let col = match c {
        Some(c) => Some(parse_num(c).filter(|&n| n >= 1)? - 1),
        None => None,
    };
    Some((line.min(total.max(1)) - 1, col))
}

/// 行へ移動の部品。
#[derive(Debug)]
pub struct GotoLine {
    input: TextInput,
    /// 開いたときの領域（閉じたら戻す）
    prev_area: Area,
    /// 現在の行（1 始まり）と全行数（案内用）
    cur: usize,
    total: usize,
    /// Enter で入力が正しくなかった（次の入力で消える）
    error: bool,
    rect: RectDip,
    client: SizeDip,
    editor_top: f32,
    drag: bool,
}

impl GotoLine {
    /// 部品を作る。`cur` は現在の行（1 始まり）、`total` は全行数。
    pub fn open(prev_area: Area, cur: usize, total: usize) -> Self {
        Self {
            input: TextInput::new(layout_owner::QUICK_OPEN_INPUT, INPUT_MAX_CHARS),
            prev_area,
            cur,
            total,
            error: false,
            rect: RectDip {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            client: SizeDip { w: 0.0, h: 0.0 },
            editor_top: 0.0,
            drag: false,
        }
    }

    /// 開いたときの領域。
    pub fn prev_area(&self) -> Area {
        self.prev_area
    }

    /// 入力欄のドラッグ選択中か。
    pub fn is_dragging(&self) -> bool {
        self.drag
    }

    /// エラーを出しているか（テスト用）。
    pub fn has_error(&self) -> bool {
        self.error
    }

    /// 入力の内容（テスト用）。
    pub fn text(&self) -> &str {
        self.input.text()
    }

    /// 配置する：幅 = `min(600, client.w − 32)`、x は中央、y = `editor_top + 8`。
    /// 高さ = 入力の段 30 ＋ 案内の段 22。
    pub fn layout(&mut self, client: SizeDip, editor_top: f32) {
        self.client = client;
        self.editor_top = editor_top;
        let w = MAX_W.min(client.w - SIDE_MARGIN).max(0.0);
        self.rect = RectDip {
            x: ((client.w - w) / 2.0).max(0.0),
            y: editor_top + TOP_GAP,
            w,
            h: INPUT_ROW_H + HINT_H,
        };
    }

    /// 画面の矩形。
    pub fn rect(&self) -> RectDip {
        self.rect
    }

    /// 点が画面の中か。
    pub fn contains(&self, p: PointDip) -> bool {
        self.rect.contains(p)
    }

    /// 入力欄の矩形。
    pub fn input_rect(&self) -> RectDip {
        RectDip {
            x: self.rect.x + PAD,
            y: self.rect.y + PAD,
            w: (self.rect.w - 2.0 * PAD).max(0.0),
            h: INPUT_H,
        }
    }

    fn after_input(&mut self, r: TextInputResult) {
        if r == TextInputResult::Changed {
            self.error = false;
        }
    }

    /// キー押下。IME の変換中のキーは入力欄へ。Enter で正しければ `Go`、正しくなければエラーを出して開いたまま。
    pub fn on_key(&mut self, e: &KeyEvent, clip: &dyn Clipboard) -> Option<GotoAction> {
        if e.composing {
            let r = self.input.on_key(e, clip);
            self.after_input(r);
            return None;
        }
        if vk::is_modifier(e.vk) {
            return None;
        }
        let plain = !e.ctrl && !e.alt;
        match e.vk {
            vk::RETURN if plain => {
                return match parse_target(self.input.text(), self.total) {
                    Some((line, col)) => Some(GotoAction::Go { line, col }),
                    None => {
                        self.error = true;
                        None
                    }
                };
            }
            vk::ESCAPE if plain => return Some(GotoAction::Close),
            VK_G if e.ctrl && !e.alt && !e.shift => return Some(GotoAction::Close),
            _ => {
                let r = self.input.on_key(e, clip);
                self.after_input(r);
            }
        }
        None
    }

    /// WM_CHAR の文字列（入力欄へ）。
    pub fn on_char(&mut self, s: &str) {
        let r = self.input.on_char(s);
        self.after_input(r);
    }

    /// IME の通知（入力欄へ）。
    pub fn on_ime(&mut self, ev: &ImeEvent) {
        let r = self.input.on_ime(ev);
        self.after_input(r);
    }

    /// マウス。画面外の左ボタン `Down` は `CloseAndPass`。入力欄は `TextInput::on_mouse`。
    pub fn on_mouse(&mut self, e: &MouseEvent, shaper: &dyn TextShaper) -> Option<GotoAction> {
        let input = self.input_rect();
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                if !self.contains(e.pos) {
                    return (e.kind == MouseKind::Down).then_some(GotoAction::CloseAndPass);
                }
                if input.contains(e.pos) {
                    self.drag = self.input.on_mouse(e, input, shaper);
                }
            }
            MouseKind::Move | MouseKind::Up if self.drag => {
                self.input.on_mouse(e, input, shaper);
                if e.kind == MouseKind::Up {
                    self.drag = false;
                }
            }
            _ => {}
        }
        None
    }

    /// 画面の上のカーソルの形（画面の外は `None`）。
    pub fn cursor_at(&self, p: PointDip) -> Option<CursorShape> {
        if !self.contains(p) {
            return None;
        }
        Some(if self.input_rect().contains(p) {
            CursorShape::IBeam
        } else {
            CursorShape::Arrow
        })
    }

    /// キャレットの矩形。
    pub fn ime_caret_rect(&self) -> RectDip {
        self.input.caret_rect(self.input_rect())
    }

    /// `byte` の文字の矩形。
    pub fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        self.input.char_rect(byte, self.input_rect())
    }

    /// 描く（`QuickOpen` と同じ影・枠・背景）。案内の段はエラーのとき `theme.error` の色にする（通常は `line_number`）。
    pub fn paint(&mut self, r: &mut dyn Renderer, shaper: &dyn TextShaper, theme: &Theme) {
        let rect = self.rect;
        let lh = shaper.font_metrics(FontRole::Ui).line_h;
        r.fill_rect(
            RectDip {
                x: rect.x + SHADOW,
                y: rect.y + SHADOW,
                ..rect
            },
            theme.chrome_hover,
        );
        r.fill_rect(rect, theme.chrome_bg);
        let input = self.input_rect();
        self.input
            .paint(r, shaper, theme, input, true, theme.focus_border);
        let y = rect.y + INPUT_ROW_H;
        r.draw_line(
            PointDip { x: rect.x, y },
            PointDip { x: rect.right(), y },
            theme.line_number,
            1.0,
        );
        let (text, color) = if self.error {
            (goto_error(self.total), theme.error)
        } else {
            (goto_hint(self.cur, self.total), theme.line_number)
        };
        let o = PointDip {
            x: rect.x + TEXT_PAD,
            y: y + ((HINT_H - lh) / 2.0).max(0.0),
        };
        r.draw_transient_text(&text, FontRole::Ui, o, color);
        r.stroke_rect(rect, theme.focus_border, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_platform::fake::{DrawOp, FakeClipboard, FakeShaper, RecordingRenderer};

    fn key(vk: u16, ctrl: bool) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        }
    }

    fn typed(s: &str) -> GotoLine {
        let mut g = GotoLine::open(Area::Editor, 12, 340);
        g.layout(SizeDip { w: 800.0, h: 600.0 }, 50.0);
        g.on_char(s);
        g
    }

    /// 案内の段（`draw_transient_text`）の文字列と色。
    fn hint_of(g: &mut GotoLine, theme: &Theme) -> (String, ulide_platform::ui::Color) {
        let mut r = RecordingRenderer::new();
        g.paint(&mut r, &FakeShaper, theme);
        r.ops
            .iter()
            .find_map(|o| match o {
                DrawOp::DrawText { s, c, .. } if r.transient.contains(s) => Some((s.clone(), *c)),
                _ => None,
            })
            .expect("案内の段が描かれる")
    }

    #[test]
    fn hint_uses_error_colour_only_for_invalid_input() {
        let clip = FakeClipboard::default();
        for theme in [&crate::LIGHT, &crate::DARK] {
            let mut g = typed("x");
            let (_, c) = hint_of(&mut g, theme);
            assert_eq!(c, theme.line_number);
            g.on_key(&key(vk::RETURN, false), &clip);
            assert!(g.has_error());
            let (t, c) = hint_of(&mut g, theme);
            assert_eq!(c, theme.error);
            assert_eq!(t, goto_error(340));
        }
    }

    #[test]
    fn parse_accepts_line_and_line_col() {
        assert_eq!(parse_target("5", 340), Some((4, None)));
        assert_eq!(parse_target("  5 ", 340), Some((4, None)));
        assert_eq!(parse_target("12:3", 340), Some((11, Some(2))));
        assert_eq!(parse_target(" 12 : 3 ", 340), Some((11, Some(2))));
        assert_eq!(parse_target("1", 340), Some((0, None)));
    }

    #[test]
    fn parse_clamps_big_line_and_rejects_invalid() {
        assert_eq!(parse_target("999", 340), Some((339, None)));
        assert_eq!(
            parse_target("99999999999999999999999", 340),
            Some((339, None))
        );
        for bad in [
            "", "  ", "0", "0:1", "3:0", "3:", ":3", "a", "-1", "1:2:3", "１", "+3",
        ] {
            assert_eq!(parse_target(bad, 340), None, "{bad:?}");
        }
    }

    #[test]
    fn enter_valid_goes_and_invalid_keeps_open_with_error() {
        let clip = FakeClipboard::default();
        let mut g = typed("7:2");
        assert_eq!(
            g.on_key(&key(vk::RETURN, false), &clip),
            Some(GotoAction::Go {
                line: 6,
                col: Some(1)
            })
        );
        let mut g = typed("x");
        assert_eq!(g.on_key(&key(vk::RETURN, false), &clip), None);
        assert!(g.has_error());
        // 入力が変わるとエラーは消える
        g.on_char("1");
        assert!(!g.has_error());
    }

    #[test]
    fn escape_and_ctrl_g_close() {
        let clip = FakeClipboard::default();
        let mut g = typed("3");
        assert_eq!(
            g.on_key(&key(vk::ESCAPE, false), &clip),
            Some(GotoAction::Close)
        );
        assert_eq!(g.on_key(&key(VK_G, true), &clip), Some(GotoAction::Close));
    }

    #[test]
    fn layout_matches_quick_open_input_row() {
        let mut g = GotoLine::open(Area::Editor, 1, 1);
        g.layout(SizeDip { w: 800.0, h: 600.0 }, 50.0);
        let r = g.rect();
        assert_eq!((r.x, r.y, r.w), (100.0, 58.0, 600.0));
        g.layout(SizeDip { w: 400.0, h: 600.0 }, 50.0);
        assert_eq!(g.rect().w, 368.0);
    }
}
