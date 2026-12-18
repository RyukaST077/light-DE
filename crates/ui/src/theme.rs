//! テーマ（M-035）：配色トークンの定数と、起動時のテーマ決定。
//!
//! 値は 07 共通 §3.10 の表と M-035 §5 のターミナル 16 色をそのまま定数にしたもの。

use ulide_core::syntax::TokenKind;
use ulide_platform::ui::Color;

const fn rgb(v: u32) -> Color {
    Color(v)
}

/// 設定の `appearance.theme`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeSetting {
    Light,
    Dark,
    /// OS のアプリモードに従う。
    System,
}

/// 配色トークン一式。
#[derive(Debug, PartialEq)]
pub struct Theme {
    pub is_dark: bool,
    pub bg: Color,
    pub fg: Color,
    pub chrome_bg: Color,
    pub chrome_fg: Color,
    pub chrome_hover: Color,
    pub tab_active_bg: Color,
    pub selection: Color,
    pub current_line: Color,
    pub line_number: Color,
    pub line_number_current: Color,
    pub caret: Color,
    pub focus_border: Color,
    pub tree_selected_bg: Color,
    pub warning: Color,
    pub error: Color,
    pub conflict_bar_bg: Color,
    pub syntax_keyword: Color,
    pub syntax_string: Color,
    pub syntax_char: Color,
    pub syntax_comment: Color,
    pub syntax_number: Color,
    /// Git 状態表示（単位 #21：data-model §3.2）。
    pub git_added: Color,
    pub git_modified: Color,
    pub git_gutter_modified: Color,
    pub git_deleted: Color,
    pub git_ignored: Color,
    /// Git 差分ビュー・コンフリクト強調背景（単位 #22：contracts/ui-app.md §3）。
    pub git_diff_add_bg: Color,
    pub git_diff_del_bg: Color,
    pub git_diff_hunk_bg: Color,
    pub git_conflict_current_bg: Color,
    pub git_conflict_incoming_bg: Color,
    pub git_conflict_base_bg: Color,
    pub git_conflict_marker_bg: Color,
    /// ターミナルの 16 色（0〜7 が通常、8〜15 が明るい色）。
    pub term_ansi: [Color; 16],
}

pub static LIGHT: Theme = Theme {
    is_dark: false,
    bg: rgb(0xFFFFFF),
    fg: rgb(0x1F1F1F),
    chrome_bg: rgb(0xF3F3F3),
    chrome_fg: rgb(0x1F1F1F),
    chrome_hover: rgb(0xE5E5E5),
    tab_active_bg: rgb(0xFFFFFF),
    selection: rgb(0xADD6FF),
    current_line: rgb(0xF5F7FA),
    line_number: rgb(0x8A8A8A),
    line_number_current: rgb(0x1F1F1F),
    caret: rgb(0x000000),
    focus_border: rgb(0x0067C0),
    tree_selected_bg: rgb(0xCCE4F7),
    warning: rgb(0x9D5D00),
    error: rgb(0xC42B1C),
    conflict_bar_bg: rgb(0xFFF4CE),
    syntax_keyword: rgb(0x0000FF),
    syntax_string: rgb(0xA31515),
    syntax_char: rgb(0x811F3F),
    syntax_comment: rgb(0x008000),
    syntax_number: rgb(0x098658),
    git_added: rgb(0x1E7E34),
    git_modified: rgb(0x895503),
    git_gutter_modified: rgb(0x0067C0),
    git_deleted: rgb(0xC42B1C),
    git_ignored: rgb(0x8A8A8A),
    git_diff_add_bg: rgb(0xE6FFEC),
    git_diff_del_bg: rgb(0xFFEBE9),
    git_diff_hunk_bg: rgb(0xDDF4FF),
    git_conflict_current_bg: rgb(0xDFF6DD),
    git_conflict_incoming_bg: rgb(0xDEECF9),
    git_conflict_base_bg: rgb(0xF3F2F1),
    git_conflict_marker_bg: rgb(0xFFF4CE),
    // One Half Light
    term_ansi: [
        rgb(0x383A42),
        rgb(0xE45649),
        rgb(0x50A14F),
        rgb(0xC18301),
        rgb(0x0184BC),
        rgb(0xA626A4),
        rgb(0x0997B3),
        rgb(0xFAFAFA),
        rgb(0x4F525D),
        rgb(0xDF6C75),
        rgb(0x98C379),
        rgb(0xE4C07A),
        rgb(0x61AFEF),
        rgb(0xC577DD),
        rgb(0x56B5C1),
        rgb(0xFFFFFF),
    ],
};

pub static DARK: Theme = Theme {
    is_dark: true,
    bg: rgb(0x1E1E1E),
    fg: rgb(0xD4D4D4),
    chrome_bg: rgb(0x252526),
    chrome_fg: rgb(0xCCCCCC),
    chrome_hover: rgb(0x2A2D2E),
    tab_active_bg: rgb(0x1E1E1E),
    selection: rgb(0x264F78),
    current_line: rgb(0x2A2A2A),
    line_number: rgb(0x858585),
    line_number_current: rgb(0xC6C6C6),
    caret: rgb(0xAEAFAD),
    focus_border: rgb(0x4CC2FF),
    tree_selected_bg: rgb(0x37373D),
    warning: rgb(0xFCE100),
    error: rgb(0xFF99A4),
    conflict_bar_bg: rgb(0x433519),
    syntax_keyword: rgb(0x569CD6),
    syntax_string: rgb(0xCE9178),
    syntax_char: rgb(0xD7BA7D),
    syntax_comment: rgb(0x6A9955),
    syntax_number: rgb(0xB5CEA8),
    git_added: rgb(0x73C991),
    git_modified: rgb(0xE2C08D),
    git_gutter_modified: rgb(0x3794FF),
    git_deleted: rgb(0xF14C4C),
    git_ignored: rgb(0x858585),
    git_diff_add_bg: rgb(0x1E3A2A),
    git_diff_del_bg: rgb(0x3F1F22),
    git_diff_hunk_bg: rgb(0x1C3144),
    git_conflict_current_bg: rgb(0x1F3B2D),
    git_conflict_incoming_bg: rgb(0x1D324A),
    git_conflict_base_bg: rgb(0x2D2D30),
    git_conflict_marker_bg: rgb(0x433519),
    // Campbell
    term_ansi: [
        rgb(0x0C0C0C),
        rgb(0xC50F1F),
        rgb(0x13A10E),
        rgb(0xC19C00),
        rgb(0x0037DA),
        rgb(0x881798),
        rgb(0x3A96DD),
        rgb(0xCCCCCC),
        rgb(0x767676),
        rgb(0xE74856),
        rgb(0x16C60C),
        rgb(0xF9F1A5),
        rgb(0x3B78FF),
        rgb(0xB4009E),
        rgb(0x61D6D6),
        rgb(0xF2F2F2),
    ],
};

impl Theme {
    /// トークンの色（data-model §5.1）。`Plain` は範囲を作らない（既定の `fg`）ので `None`。
    pub fn token_color(&self, kind: TokenKind) -> Option<Color> {
        match kind {
            TokenKind::Keyword => Some(self.syntax_keyword),
            TokenKind::String => Some(self.syntax_string),
            TokenKind::Char => Some(self.syntax_char),
            TokenKind::Comment => Some(self.syntax_comment),
            TokenKind::Number => Some(self.syntax_number),
            TokenKind::Plain => None,
        }
    }

    /// 検索の一致の背景色：`selection` と行の背景 `row_bg` のチャンネルごとの 1:1 平均（四捨五入：R-09）。
    pub fn find_match_bg(&self, row_bg: Color) -> Color {
        let (a, b) = (self.selection.0, row_bg.0);
        let ch = |sh: u32| (((a >> sh) & 0xFF) + ((b >> sh) & 0xFF)).div_ceil(2) << sh;
        Color(ch(16) | ch(8) | ch(0))
    }
}

/// テーマを決める（起動時に 1 回だけ：S-23）。
///
/// 設定が `Light`／`Dark` ならそれを使う。`None`（省略）または `System` のときだけ
/// `os_light` を呼び、`Some(false)` ならダーク、取得できなければライト。
pub fn resolve_theme(
    setting: Option<ThemeSetting>,
    os_light: impl FnOnce() -> Option<bool>,
) -> &'static Theme {
    match setting {
        Some(ThemeSetting::Light) => &LIGHT,
        Some(ThemeSetting::Dark) => &DARK,
        Some(ThemeSetting::System) | None => match os_light() {
            Some(false) => &DARK,
            Some(true) | None => &LIGHT,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_match_bg_is_the_rounded_mix_of_selection_and_row() {
        // 明：ADD6FF と FFFFFF → D6EBFF（0xD6, 234.5→0xEB は半分切り上げ）
        assert_eq!(LIGHT.find_match_bg(LIGHT.bg), Color(0xD6EBFF));
        // 明：現在行 F5F7FA
        assert_eq!(LIGHT.find_match_bg(LIGHT.current_line), Color(0xD1E7FD));
        // 暗：264F78 と 1E1E1E → 22374B、現在行 2A2A2A → 283D51
        assert_eq!(DARK.find_match_bg(DARK.bg), Color(0x22374B));
        assert_eq!(DARK.find_match_bg(DARK.current_line), Color(0x283D51));
    }

    #[test]
    fn setting_wins_and_os_is_not_queried() {
        let t = resolve_theme(Some(ThemeSetting::Dark), || panic!("os は呼ばない"));
        assert!(std::ptr::eq(t, &DARK));
        let t = resolve_theme(Some(ThemeSetting::Light), || panic!("os は呼ばない"));
        assert!(std::ptr::eq(t, &LIGHT));
    }

    #[test]
    fn none_and_system_follow_os() {
        assert!(std::ptr::eq(resolve_theme(None, || Some(false)), &DARK));
        assert!(std::ptr::eq(resolve_theme(None, || Some(true)), &LIGHT));
        let s = Some(ThemeSetting::System);
        assert!(std::ptr::eq(resolve_theme(s, || Some(false)), &DARK));
        assert!(std::ptr::eq(resolve_theme(s, || Some(true)), &LIGHT));
    }

    #[test]
    fn os_failure_is_light() {
        assert!(std::ptr::eq(resolve_theme(None, || None), &LIGHT));
        let s = Some(ThemeSetting::System);
        assert!(std::ptr::eq(resolve_theme(s, || None), &LIGHT));
    }

    #[test]
    fn token_color_light_and_dark_values() {
        use TokenKind::*;
        let want = |t: &Theme, v: [u32; 5]| {
            let got: Vec<_> = [Keyword, String, Char, Comment, Number]
                .map(|k| t.token_color(k))
                .to_vec();
            let exp: Vec<_> = v.iter().map(|&c| Some(Color(c))).collect();
            assert_eq!(got, exp);
            assert_eq!(t.token_color(Plain), None);
        };
        want(&LIGHT, [0x0000FF, 0xA31515, 0x811F3F, 0x008000, 0x098658]);
        want(&DARK, [0x569CD6, 0xCE9178, 0xD7BA7D, 0x6A9955, 0xB5CEA8]);
    }

    #[test]
    fn tokens_match_design() {
        assert!(!LIGHT.is_dark && DARK.is_dark);
        assert_eq!(LIGHT.bg, Color(0xFFFFFF));
        assert_eq!(DARK.bg, Color(0x1E1E1E));
        assert_eq!(LIGHT.chrome_bg, Color(0xF3F3F3));
        assert_eq!(DARK.chrome_bg, Color(0x252526));
        assert_eq!(LIGHT.focus_border, Color(0x0067C0));
        assert_eq!(DARK.focus_border, Color(0x4CC2FF));
        assert_eq!(LIGHT.term_ansi[0], Color(0x383A42));
        assert_eq!(LIGHT.term_ansi[15], Color(0xFFFFFF));
        assert_eq!(DARK.term_ansi[0], Color(0x0C0C0C));
        assert_eq!(DARK.term_ansi[15], Color(0xF2F2F2));
    }

    #[test]
    fn git_tokens_match_design() {
        assert_eq!(LIGHT.git_added, Color(0x1E7E34));
        assert_eq!(LIGHT.git_modified, Color(0x895503));
        assert_eq!(LIGHT.git_gutter_modified, Color(0x0067C0));
        assert_eq!(LIGHT.git_deleted, Color(0xC42B1C));
        assert_eq!(LIGHT.git_ignored, Color(0x8A8A8A));

        assert_eq!(DARK.git_added, Color(0x73C991));
        assert_eq!(DARK.git_modified, Color(0xE2C08D));
        assert_eq!(DARK.git_gutter_modified, Color(0x3794FF));
        assert_eq!(DARK.git_deleted, Color(0xF14C4C));
        assert_eq!(DARK.git_ignored, Color(0x858585));
    }

    fn relative_luminance(c: Color) -> f64 {
        let lin = |ch: u32| {
            let v = ch as f64 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin((c.0 >> 16) & 0xFF)
            + 0.7152 * lin((c.0 >> 8) & 0xFF)
            + 0.0722 * lin(c.0 & 0xFF)
    }

    fn contrast_ratio(a: Color, b: Color) -> f64 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn git_diff_and_conflict_tokens_match_design_and_contrast() {
        assert_eq!(LIGHT.git_diff_add_bg, Color(0xE6FFEC));
        assert_eq!(LIGHT.git_diff_del_bg, Color(0xFFEBE9));
        assert_eq!(LIGHT.git_diff_hunk_bg, Color(0xDDF4FF));
        assert_eq!(LIGHT.git_conflict_current_bg, Color(0xDFF6DD));
        assert_eq!(LIGHT.git_conflict_incoming_bg, Color(0xDEECF9));
        assert_eq!(LIGHT.git_conflict_base_bg, Color(0xF3F2F1));
        assert_eq!(LIGHT.git_conflict_marker_bg, Color(0xFFF4CE));

        assert_eq!(DARK.git_diff_add_bg, Color(0x1E3A2A));
        assert_eq!(DARK.git_diff_del_bg, Color(0x3F1F22));
        assert_eq!(DARK.git_diff_hunk_bg, Color(0x1C3144));
        assert_eq!(DARK.git_conflict_current_bg, Color(0x1F3B2D));
        assert_eq!(DARK.git_conflict_incoming_bg, Color(0x1D324A));
        assert_eq!(DARK.git_conflict_base_bg, Color(0x2D2D30));
        assert_eq!(DARK.git_conflict_marker_bg, Color(0x433519));

        for t in [&LIGHT, &DARK] {
            let bgs = [
                t.git_diff_add_bg,
                t.git_diff_del_bg,
                t.git_diff_hunk_bg,
                t.git_conflict_current_bg,
                t.git_conflict_incoming_bg,
                t.git_conflict_base_bg,
                t.git_conflict_marker_bg,
            ];
            for bg in bgs {
                assert_ne!(bg, t.bg, "背景と区別できること (is_dark={})", t.is_dark);
                let ratio = contrast_ratio(t.fg, bg);
                assert!(
                    ratio >= 4.5,
                    "fg とのコントラスト不足: {ratio:.2} (is_dark={}, bg=0x{:06X})",
                    t.is_dark,
                    bg.0
                );
            }
        }
    }
}
