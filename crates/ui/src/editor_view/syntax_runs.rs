//! 色付きの範囲（`Span`）→ 表示用テキストの色の範囲（`ColorRun`）の変換（research R-09、FR-010・FR-011）。
//!
//! `Span` は行頭からの元のバイト位置、`ColorRun` は整形した表示用テキスト（長い行は窓の先頭からの相対、
//! 制御文字は 3 バイトの記号）のバイト位置。窓の外は切り捨てる。

use super::LineEntry;
use crate::theme::Theme;
use ulide_core::syntax::Span;
use ulide_platform::ui::ColorRun;

/// `spans`（昇順・重ならない）を `entry` の表示用テキストの位置に直して `out` に入れる（先に空にする）。
///
/// - `Plain`・空・窓の外の範囲は出さない（`Plain` は既定の色）。
/// - 制御文字の記号は、それを含む範囲に含まれる（記号も文字列・コメントの色で描かれる）。
/// - 隣り合う（接する）同じ色の範囲は 1 つにまとめる。
/// - `out` の容量は再利用する。
pub fn color_runs(entry: &LineEntry, spans: &[Span], theme: &Theme, out: &mut Vec<ColorRun>) {
    out.clear();
    let ws = entry.win_start();
    let we = entry.window.map_or(usize::MAX, |w| w.end);
    let text_len = entry.shaped.handle.text.len();
    for s in spans {
        let Some(color) = theme.token_color(s.kind) else {
            continue;
        };
        let a = (s.start as usize).max(ws);
        let b = (s.start as usize + s.len as usize).min(we);
        if a >= b {
            continue;
        }
        let from = entry.disp_of_orig(a - ws).min(text_len);
        let to = entry.disp_of_orig(b - ws).min(text_len);
        if from >= to {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.color == color && last.to as usize >= from => {
                last.to = last.to.max(to as u32);
            }
            _ => out.push(ColorRun {
                from: from as u32,
                to: to as u32,
                color,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, LineCache, Want};
    use super::*;
    use crate::theme::{DARK, LIGHT};
    use ulide_core::syntax::TokenKind::{self, Comment, Keyword, Number, Plain, String as Str};
    use ulide_core::{Buffer, Eol};
    use ulide_platform::fake::FakeShaper;
    use ulide_platform::ui::Color;

    fn sp(start: u32, len: u32, kind: TokenKind) -> Span {
        Span { start, len, kind }
    }

    fn entry_of(text: &str, want: Want) -> LineEntry {
        let buf = Buffer::from_text(text, Eol::Lf);
        let ctx = Ctx {
            buf: &buf,
            shaper: &FakeShaper,
            space_w: 8.0,
        };
        LineCache::new().entry(&ctx, 0, want).clone()
    }

    fn runs(e: &LineEntry, spans: &[Span], t: &Theme) -> Vec<(u32, u32, Color)> {
        let mut out = vec![ColorRun {
            from: 9,
            to: 99,
            color: Color(0),
        }];
        color_runs(e, spans, t, &mut out);
        out.iter().map(|r| (r.from, r.to, r.color)).collect()
    }

    #[test]
    fn maps_plain_text_and_skips_plain_spans() {
        let e = entry_of("fn x 1", Want::X(0.0, 100.0));
        let spans = [sp(0, 2, Keyword), sp(3, 1, Plain), sp(5, 1, Number)];
        assert_eq!(
            runs(&e, &spans, &LIGHT),
            vec![(0, 2, LIGHT.syntax_keyword), (5, 6, LIGHT.syntax_number)]
        );
        // テーマの色に従う
        assert_eq!(runs(&e, &spans, &DARK)[0].2, DARK.syntax_keyword);
    }

    #[test]
    fn empty_spans_clear_out() {
        let e = entry_of("abc", Want::X(0.0, 100.0));
        assert!(runs(&e, &[], &LIGHT).is_empty());
        assert!(runs(&e, &[sp(1, 0, Keyword)], &LIGHT).is_empty());
    }

    #[test]
    fn merges_touching_runs_of_the_same_color_only() {
        let e = entry_of("abcdefgh", Want::X(0.0, 100.0));
        let same = [sp(0, 2, Comment), sp(2, 3, Comment), sp(6, 1, Comment)];
        assert_eq!(
            runs(&e, &same, &LIGHT),
            vec![(0, 5, LIGHT.syntax_comment), (6, 7, LIGHT.syntax_comment)]
        );
        let diff = [sp(0, 2, Comment), sp(2, 3, Str)];
        assert_eq!(
            runs(&e, &diff, &LIGHT),
            vec![(0, 2, LIGHT.syntax_comment), (2, 5, LIGHT.syntax_string)]
        );
    }

    /// V12：文字列の中の NUL は記号（3 バイト）になり、文字列の範囲に含まれる。
    #[test]
    fn control_symbol_is_inside_the_string_run() {
        let e = entry_of("\"a\0b\"", Want::X(0.0, 100.0));
        assert_eq!(e.shaped.handle.text.len(), 7);
        assert_eq!(
            runs(&e, &[sp(0, 5, Str)], &LIGHT),
            vec![(0, 7, LIGHT.syntax_string)]
        );
    }

    #[test]
    fn control_symbol_before_a_span_shifts_it() {
        // 「\0fn」：NUL の記号が 3 バイト、`fn` は表示では 3..5
        let e = entry_of("\0fn", Want::X(0.0, 100.0));
        assert_eq!(
            runs(&e, &[sp(1, 2, Keyword)], &LIGHT),
            vec![(3, 5, LIGHT.syntax_keyword)]
        );
        // 記号そのものが範囲の先頭・末尾に接する場合
        let e = entry_of("a\0b", Want::X(0.0, 100.0));
        assert_eq!(
            runs(&e, &[sp(0, 1, Keyword)], &LIGHT),
            vec![(0, 1, LIGHT.syntax_keyword)],
            "記号は手前の範囲に入らない"
        );
        assert_eq!(
            runs(&e, &[sp(1, 1, Keyword)], &LIGHT),
            vec![(1, 4, LIGHT.syntax_keyword)],
            "記号だけの範囲は 3 バイト"
        );
    }

    /// V13：長い行は窓の内側だけ、窓の先頭からの相対位置。
    #[test]
    fn long_line_is_clipped_to_the_window() {
        let text = "x".repeat(6000);
        let e = entry_of(&text, Want::Pos(3000));
        let w = e.window.expect("window");
        assert!(w.start > 0 && w.end < 6000);
        let len = e.shaped.handle.text.len();
        assert_eq!(len, w.end - w.start);
        // 窓の外だけ：何も出さない
        assert!(runs(&e, &[sp(0, w.start as u32, Comment)], &LIGHT).is_empty());
        assert!(runs(&e, &[sp(w.end as u32, 10, Comment)], &LIGHT).is_empty());
        // 窓の先頭をまたぐ範囲は 0 から、末尾をまたぐ範囲は窓の長さまで
        assert_eq!(
            runs(&e, &[sp(0, w.start as u32 + 10, Comment)], &LIGHT),
            vec![(0, 10, LIGHT.syntax_comment)]
        );
        assert_eq!(
            runs(&e, &[sp(w.end as u32 - 5, 100, Comment)], &LIGHT),
            vec![(len as u32 - 5, len as u32, LIGHT.syntax_comment)]
        );
        // 行全体の範囲（10,000 バイト以降も同じ色：L28）は窓の全体
        assert_eq!(
            runs(&e, &[sp(0, 6000, Comment)], &LIGHT),
            vec![(0, len as u32, LIGHT.syntax_comment)]
        );
        // 窓の中の範囲は窓の先頭からの相対
        assert_eq!(
            runs(&e, &[sp(w.start as u32 + 3, 4, Keyword)], &LIGHT),
            vec![(3, 7, LIGHT.syntax_keyword)]
        );
    }
}
