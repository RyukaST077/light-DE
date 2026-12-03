//! GR01〜GR25（contracts/term-core.md §3）。表駆動。
mod common;

use common::*;
use ulide_term::attr::{Attr, Color};
use ulide_term::grid::*;

fn text(g: &Grid, row: usize) -> String {
    g.visible_rows(0)[row].text.clone()
}

fn pos(g: &Grid, row: u16, col: u16) -> GridPos {
    GridPos {
        line_id: g.line_id(row).unwrap(),
        col,
    }
}

#[test]
fn cell_is_8_bytes() {
    assert_eq!(std::mem::size_of::<Cell>(), 8);
}

#[test]
fn gr01_wide_char_takes_two_cells() {
    let mut g = Grid::new(20, 3);
    put_str(&mut g, "あ");
    let (a, b) = (g.cell(0, 0).unwrap(), g.cell(0, 1).unwrap());
    assert_eq!((a.ch, a.flags), ('あ', WIDE_HEAD));
    assert_eq!(b.flags, WIDE_TAIL);
    assert_eq!(g.cursor().col, 2);
    let rv = &g.visible_rows(0)[0];
    assert_eq!((rv.text.as_str(), rv.cells.as_slice()), ("あ", &[2u8][..]));
}

#[test]
fn gr02_wide_char_at_last_cell_wraps_with_blank() {
    let mut g = Grid::new(20, 3);
    put_str(&mut g, &"a".repeat(19));
    put_str(&mut g, "あ");
    let rows = g.visible_rows(0);
    assert_eq!(rows[0].text, "a".repeat(19));
    assert!(rows[0].wrapped);
    assert_eq!(rows[1].text, "あ");
    assert_eq!(g.cell(0, 19).unwrap().ch, ' ');
    assert_eq!((g.cursor().row, g.cursor().col), (1, 2));
}

#[test]
fn gr03_combining_char_stays_in_text() {
    let mut g = Grid::new(20, 3);
    put_str(&mut g, "e\u{301}x");
    let rv = &g.visible_rows(0)[0];
    assert_eq!(rv.text, "e\u{301}x");
    assert_eq!(rv.cells, vec![1, 0, 1]);
    assert_eq!(g.cursor().col, 2, "結合文字はセルを進めない");
    // 行頭の結合文字は捨てる
    let mut g = Grid::new(20, 3);
    put_str(&mut g, "\u{301}");
    assert_eq!(text(&g, 0), "");
}

#[test]
fn gr04_overwriting_half_of_wide_blanks_the_other_half() {
    // (入力, 上書きの桁, 上書きする文字, 期待のテキスト)
    let table: &[(&str, u16, &str, &str)] = &[
        ("あい", 1, "x", " xい"),  // 右半分への上書きで左半分が空白
        ("あい", 0, "x", "x い"),  // 左半分への上書きで右半分が空白
        ("あい", 2, "y", "あy"),   // 次の全角の左半分
        ("あい", 1, "う", " う"),  // 全角を右半分に重ねる
        ("あい", 0, "う", "うい"), // 全角を同じ位置に
    ];
    for &(input, col, over, want) in table {
        let mut g = Grid::new(20, 3);
        put_str(&mut g, input);
        g.move_to(0, col);
        put_str(&mut g, over);
        assert_eq!(text(&g, 0), want, "{input}/{col}/{over}");
        // 孤立した半分は残らない
        for c in 0..20 {
            let f = g.cell(0, c).unwrap().flags;
            if f & WIDE_HEAD != 0 {
                assert_eq!(
                    g.cell(0, c + 1).unwrap().flags,
                    WIDE_TAIL,
                    "{input}/{col}/{over}"
                );
            }
            if f & WIDE_TAIL != 0 {
                assert_eq!(
                    g.cell(0, c - 1).unwrap().flags,
                    WIDE_HEAD,
                    "{input}/{col}/{over}"
                );
            }
        }
    }
}

#[test]
fn gr05_scrollback_keeps_10000_lines() {
    let rows = 24usize;
    let mut g = Grid::new(20, rows as u16);
    for i in 1..=15_000u32 {
        put_str(&mut g, &i.to_string());
        if i != 15_000 {
            crlf(&mut g);
        }
    }
    assert_eq!(g.scrollback_len(), SCROLLBACK_MAX);
    let oldest = 15_000 - rows - SCROLLBACK_MAX + 1;
    let all = g.visible_rows(SCROLLBACK_MAX);
    assert_eq!(all[0].text, oldest.to_string());
    for (k, r) in all.iter().enumerate() {
        assert_eq!(r.text, (oldest + k).to_string());
    }
    let last = g.visible_rows(0);
    assert_eq!(last[rows - 1].text, "15000");
    assert_eq!(last[0].text, (15_000 - rows + 1).to_string());
}

#[test]
fn gr06_scrollback_line_expands_to_original() {
    let mut g = Grid::new(20, 3);
    g.set_attr(fg(1));
    put_str(&mut g, "red");
    g.set_attr(Attr {
        fg: Color::Rgb(1, 2, 3),
        bg: Color::Indexed(4),
        bold: true,
        underline: true,
        inverse: true,
    });
    put_str(&mut g, "あe\u{301}z");
    g.set_attr(Attr::default());
    put_str(&mut g, &"w".repeat(30)); // 折り返す
    let before = g.visible_rows(0);
    assert!(before[0].wrapped);
    for _ in 0..5 {
        crlf(&mut g);
    }
    assert!(g.scrollback_len() >= 2);
    let after = g.visible_rows(g.scrollback_len());
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1], before[1]);
    // 属性なしの行は属性も復元される
    let mut g = Grid::new(20, 2);
    put_str(&mut g, "plain");
    let b = g.visible_rows(0)[0].clone();
    crlf(&mut g);
    crlf(&mut g);
    assert_eq!(g.visible_rows(g.scrollback_len())[0], b);
}

#[test]
fn gr07_runs_are_capped_but_text_is_complete() {
    let mut g = Grid::new(120, 3);
    let s: String = (0..120)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    for (i, c) in s.chars().enumerate() {
        g.set_attr(Attr {
            fg: Color::Rgb(i as u8, 1, 1),
            ..Attr::default()
        });
        put_str(&mut g, &c.to_string());
    }
    let live = g.visible_rows(0)[0].clone();
    assert_eq!(live.attrs.len(), 120, "画面の行は切り詰めない");
    for _ in 0..4 {
        crlf(&mut g);
    }
    let packed = g.visible_rows(g.scrollback_len())[0].clone();
    assert_eq!(packed.text, s);
    assert_eq!(packed.attrs.len(), RUNS_MAX);
    assert_eq!(&packed.attrs[..RUNS_MAX], &live.attrs[..RUNS_MAX]);
}

#[test]
fn gr08_attr_table_full_does_not_panic() {
    let mut g = Grid::new(100, 50); // 5,000 セル
    for i in 0..5_000u32 {
        g.set_attr(Attr {
            fg: Color::Rgb((i >> 8) as u8, i as u8, 7),
            ..Attr::default()
        });
        put_str(&mut g, "x");
    }
    for r in 0..50 {
        for c in 0..100 {
            let cell = g.cell(r, c).unwrap();
            assert!(usize::from(cell.attr) < 4096);
            assert!(cell.ch == 'x' || cell.ch == ' ');
        }
    }
    // 画面を空にして参照が無くなれば、新しい属性はまた入る
    g.erase_display(2);
    g.move_to(0, 0);
    g.set_attr(Attr {
        fg: Color::Rgb(250, 250, 250),
        ..Attr::default()
    });
    put_str(&mut g, "z");
    assert_eq!(
        attr_at(&g, 0, 0),
        Attr {
            fg: Color::Rgb(250, 250, 250),
            ..Attr::default()
        }
    );
}

#[test]
fn gr09_view_offset_follows_output() {
    let mut g = Grid::new(20, 5);
    for i in 0..300 {
        put_str(&mut g, &i.to_string());
        crlf(&mut g);
    }
    assert_eq!(g.set_view_offset(100), 100);
    let before = g.visible_rows(g.view_offset());
    crlf(&mut g);
    assert_eq!(g.view_offset(), 101);
    let after = g.visible_rows(g.view_offset());
    assert_eq!(before, after, "表示している行が動かない");
    // 0 のままなら増えない
    g.set_view_offset(0);
    crlf(&mut g);
    assert_eq!(g.view_offset(), 0);
    // 上限はスクロールバックの長さ
    assert_eq!(g.set_view_offset(1_000_000), g.scrollback_len());
}

#[test]
fn gr10_resize() {
    // 桁：切り詰め／空白
    let mut g = Grid::new(30, 5);
    put_str(&mut g, &"a".repeat(30));
    g.resize(20, 5);
    assert_eq!(text(&g, 0), "a".repeat(20));
    g.resize(30, 5);
    assert_eq!(text(&g, 0), "a".repeat(20), "増やした分は空白");
    assert_eq!(g.cell(0, 25).unwrap().ch, ' ');
    assert_eq!(g.visible_rows(0)[0].cells.len(), 20);
    // 行を減らす：カーソルが下にあれば上の行がスクロールバックへ
    let mut g = Grid::new(20, 5);
    for i in 0..5 {
        put_str(&mut g, &format!("L{i}"));
        if i != 4 {
            crlf(&mut g);
        }
    }
    assert_eq!(g.cursor().row, 4);
    g.resize(20, 3);
    assert_eq!(g.scrollback_len(), 2);
    assert_eq!(
        (text(&g, 0), text(&g, 1), text(&g, 2)),
        ("L2".into(), "L3".into(), "L4".into())
    );
    assert_eq!(g.cursor().row, 2, "カーソル行が残る");
    assert_eq!(g.visible_rows(2)[0].text, "L0");
    // カーソルが上にあれば下の行を捨てる
    let mut g = Grid::new(20, 5);
    for i in 0..5 {
        put_str(&mut g, &format!("L{i}"));
        if i != 4 {
            crlf(&mut g);
        }
    }
    g.move_to(0, 0);
    g.resize(20, 3);
    assert_eq!(g.scrollback_len(), 0);
    assert_eq!(text(&g, 0), "L0");
    assert_eq!(g.cursor().row, 0);
    // 行を増やす：下に空行、スクロールバックから戻さない
    let mut g = Grid::new(20, 3);
    for i in 0..6 {
        put_str(&mut g, &format!("L{i}"));
        crlf(&mut g);
    }
    let sb = g.scrollback_len();
    g.resize(20, 6);
    assert_eq!(g.scrollback_len(), sb);
    assert_eq!(g.rows, 6);
    assert_eq!(g.visible_rows(0).len(), 6);
    assert!(g.take_dirty().all);
}

#[test]
fn gr10_resize_wide_char_at_cut() {
    let mut g = Grid::new(30, 3);
    g.move_to(0, 19);
    put_str(&mut g, "あ"); // 19・20 桁
    g.resize(20, 3);
    assert_eq!(text(&g, 0).trim(), "", "切れた全角は空白になる");
}

#[test]
fn gr11_size_is_clamped() {
    type Size = (u16, u16);
    let table: &[(Size, Size)] = &[
        ((10, 1), (20, 2)),
        ((0, 0), (20, 2)),
        ((5000, 5000), (1000, 500)),
        ((80, 24), (80, 24)),
        ((20, 2), (20, 2)),
    ];
    for &((c, r), want) in table {
        let g = Grid::new(c, r);
        assert_eq!((g.cols, g.rows), want, "new({c},{r})");
        let mut g = Grid::new(80, 24);
        g.resize(c, r);
        assert_eq!((g.cols, g.rows), want, "resize({c},{r})");
        assert_eq!(g.visible_rows(0).len(), usize::from(want.1));
    }
}

#[test]
fn gr12_take_dirty_reports_changed_rows_only() {
    let mut g = Grid::new(20, 10);
    assert!(g.take_dirty().all, "最初は全体");
    assert!(g.take_dirty().is_empty(), "2 回目は空");
    g.move_to(2, 0);
    g.take_dirty();
    put_str(&mut g, "a");
    let d = g.take_dirty();
    assert_eq!((d.all, d.range(10)), (false, 2..3));
    g.move_to(2, 5);
    g.take_dirty();
    put_str(&mut g, "a");
    g.move_to(4, 0);
    put_str(&mut g, "b");
    let d = g.take_dirty();
    assert_eq!((d.all, d.range(10)), (false, 2..5));
    assert!(g.take_dirty().is_empty());
}

#[test]
fn gr13_scroll_dirties_everything() {
    let mut g = Grid::new(20, 5);
    g.take_dirty();
    g.scroll_up();
    let d = g.take_dirty();
    assert!(d.all);
    assert_eq!(d.range(5), 0..5);
    g.move_to(4, 0);
    g.take_dirty();
    g.newline();
    assert!(g.take_dirty().all);
}

#[test]
fn gr14_selection_text() {
    let mut g = Grid::new(20, 6);
    put_str(&mut g, "foo     "); // 行末の空白
    crlf(&mut g);
    put_str(&mut g, "bar");
    crlf(&mut g);
    put_str(&mut g, &"x".repeat(20));
    put_str(&mut g, "yy"); // 折り返し（行 2 → 3）
    crlf(&mut g);
    put_str(&mut g, "end");
    let long = "x".repeat(20);
    let end_col = |r: u16| pos(&g, r, 19);
    let table: Vec<(Selection, String)> = vec![
        (
            Selection {
                anchor: pos(&g, 0, 0),
                head: end_col(1),
            },
            "foo
bar"
            .into(),
        ),
        (
            Selection {
                anchor: end_col(1),
                head: pos(&g, 0, 0),
            },
            "foo
bar"
            .into(),
        ), // 向きは問わない
        (
            Selection {
                anchor: pos(&g, 0, 1),
                head: pos(&g, 0, 2),
            },
            "oo".into(),
        ),
        (
            Selection {
                anchor: pos(&g, 2, 0),
                head: pos(&g, 3, 1),
            },
            format!("{long}yy"),
        ), // つなぐ
        (
            Selection {
                anchor: pos(&g, 0, 0),
                head: pos(&g, 4, 2),
            },
            format!(
                "foo
bar
{long}yy
end"
            ),
        ),
        (
            Selection {
                anchor: pos(&g, 1, 1),
                head: pos(&g, 1, 1),
            },
            "a".into(),
        ),
        (
            Selection {
                anchor: pos(&g, 5, 0),
                head: pos(&g, 5, 5),
            },
            String::new(),
        ),
    ];
    for (sel, want) in table {
        g.set_selection(sel);
        assert_eq!(g.selection_text(), want, "{sel:?}");
    }
    g.clear_selection();
    assert_eq!(g.selection_text(), "");
    assert!(g.selection().is_none());
}

#[test]
fn gr15_selection_with_wide_chars_has_no_gaps_or_overlap() {
    let mut g = Grid::new(20, 3);
    put_str(&mut g, "あいうabc");
    // あ=0-1 い=2-3 う=4-5 a=6 b=7 c=8
    let table: &[(u16, u16, &str)] = &[
        (0, 5, "あいう"),
        (1, 2, "あい"), // 右半分から始まっても欠けない
        (3, 4, "いう"),
        (0, 0, "あ"),
        (1, 1, "あ"),
        (5, 6, "うa"),
        (2, 3, "い"),
        (6, 8, "abc"),
    ];
    for &(a, b, want) in table {
        g.set_selection(Selection {
            anchor: pos(&g, 0, a),
            head: pos(&g, 0, b),
        });
        assert_eq!(g.selection_text(), want, "{a}..={b}");
    }
}

#[test]
fn gr16_word_at() {
    let mut g = Grid::new(60, 3);
    put_str(&mut g, r#"C:\work\src\main.rs:12:5 foo (bar) "q" a_b-c"#);
    let id = g.line_id(0).unwrap();
    let p = |c: u16| GridPos {
        line_id: id,
        col: c,
    };
    // 実際の桁は文字列から求める
    let s = r#"C:\work\src\main.rs:12:5 foo (bar) "q" a_b-c"#;
    let find = |needle: &str| s.find(needle).unwrap() as u16;
    let path_end = find(" foo") - 1;
    assert_eq!(g.word_at(p(0)), (p(0), p(path_end)));
    assert_eq!(g.word_at(p(10)), (p(0), p(path_end)));
    assert_eq!(g.word_at(p(path_end)), (p(0), p(path_end)));
    let foo = find("foo");
    assert_eq!(g.word_at(p(foo + 1)), (p(foo), p(foo + 2)));
    let bar = find("bar");
    assert_eq!(g.word_at(p(bar)), (p(bar), p(bar + 2)), "(bar) の bar");
    assert_eq!(
        g.word_at(p(bar - 1)),
        (p(bar - 1), p(bar - 1)),
        "'(' は区切り：その文字だけ"
    );
    let q = find("\"q\"") + 1;
    assert_eq!(g.word_at(p(q)), (p(q), p(q)));
    let abc = find("a_b-c");
    assert_eq!(g.word_at(p(abc + 2)), (p(abc), p(abc + 4)));
    // 文字の外の桁・無い行
    assert_eq!(g.word_at(p(55)), (p(55), p(55)));
    let ghost = GridPos {
        line_id: 9_999_999,
        col: 3,
    };
    assert_eq!(g.word_at(ghost), (ghost, ghost));
}

#[test]
fn gr16_word_at_wide_text() {
    let mut g = Grid::new(30, 2);
    put_str(&mut g, "ab 日本語 cd");
    let id = g.line_id(0).unwrap();
    let p = |c: u16| GridPos {
        line_id: id,
        col: c,
    };
    // a=0 b=1 ' '=2 日=3-4 本=5-6 語=7-8 ' '=9
    assert_eq!(g.word_at(p(6)), (p(3), p(8)));
    assert_eq!(g.word_at(p(3)), (p(3), p(8)));
}

#[test]
fn gr17_selection_follows_scroll_and_dies_with_dropped_lines() {
    let mut g = Grid::new(20, 5);
    put_str(&mut g, "keep");
    let sel = Selection {
        anchor: pos(&g, 0, 0),
        head: pos(&g, 0, 3),
    };
    g.set_selection(sel);
    for _ in 0..10 {
        crlf(&mut g);
    }
    assert_eq!(g.selection(), Some(sel), "同じ行（番号）を指す");
    assert_eq!(g.selection_text(), "keep", "スクロールバックへ移った行");
    // 輪から捨てられると解除
    for _ in 0..SCROLLBACK_MAX + 10 {
        crlf(&mut g);
    }
    assert!(g.selection().is_none());
    assert_eq!(g.selection_text(), "");
    // 画面の行にかかる選択は、輪が溢れても残る
    let mut g = Grid::new(20, 5);
    for _ in 0..SCROLLBACK_MAX + 20 {
        crlf(&mut g);
    }
    put_str(&mut g, "live");
    let sel = Selection {
        anchor: pos(&g, 4, 0),
        head: pos(&g, 4, 3),
    };
    g.set_selection(sel);
    crlf(&mut g);
    crlf(&mut g);
    assert_eq!(g.selection(), Some(sel));
    assert_eq!(g.selection_text(), "live");
}

#[test]
fn gr18_line_ids_are_monotonic_and_unique() {
    let mut g = Grid::new(20, 5);
    for i in 0..200 {
        put_str(&mut g, &i.to_string());
        crlf(&mut g);
        if i % 50 == 0 {
            g.move_to(1, 0);
            g.insert_lines(1);
            g.delete_lines(1);
            g.move_to(4, 0);
        }
    }
    g.resize(20, 3);
    g.resize(20, 8);
    g.move_to(0, 0);
    g.insert_lines(2);
    let ids: Vec<u64> = g
        .visible_rows(g.scrollback_len())
        .iter()
        .map(|r| r.id)
        .collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
}

#[test]
fn gr19_clear_keeps_numbering() {
    let mut g = Grid::new(20, 4);
    for _ in 0..30 {
        put_str(&mut g, "x");
        crlf(&mut g);
    }
    g.set_selection(Selection {
        anchor: pos(&g, 0, 0),
        head: pos(&g, 1, 0),
    });
    let last = g.visible_rows(0).iter().map(|r| r.id).max().unwrap();
    g.clear();
    assert_eq!(g.scrollback_len(), 0);
    assert!(g.selection().is_none());
    assert_eq!(g.view_offset(), 0);
    assert_eq!((g.cursor().row, g.cursor().col), (0, 0));
    assert!(g.visible_rows(0).iter().all(|r| r.text.is_empty()));
    assert!(
        g.visible_rows(0).iter().all(|r| r.id > last),
        "番号は続きから"
    );
    assert!(g.take_dirty().all);
}

#[test]
fn gr20_gr21_scrollback_memory_estimate() {
    // GR20：120 桁・色付き（flood）10,000 行
    let mut m = model(120, 40);
    let n = SCROLLBACK_MAX + 40;
    for chunk in flood_lines(n).chunks(16 * 1024) {
        feed(&mut m, chunk);
    }
    assert_eq!(m.grid().scrollback_len(), SCROLLBACK_MAX);
    let bytes = m.grid().approx_bytes();
    eprintln!("GR20 approx_bytes = {bytes}");
    assert!(bytes <= 3 * 1024 * 1024, "{bytes}");

    // GR21：1 文字ごとに色が変わる 120 桁
    let mut line = Vec::new();
    for i in 0..120u32 {
        line.extend_from_slice(
            format!(
                "\x1b[38;5;{}m{}",
                16 + (i % 200),
                char::from(b'a' + (i % 26) as u8)
            )
            .as_bytes(),
        );
    }
    line.extend_from_slice(b"\x1b[0m\r\n");
    let mut m = model(120, 40);
    for _ in 0..SCROLLBACK_MAX + 40 {
        feed(&mut m, &line);
    }
    assert_eq!(m.grid().scrollback_len(), SCROLLBACK_MAX);
    let bytes = m.grid().approx_bytes();
    eprintln!("GR21 approx_bytes = {bytes}");
    assert!(bytes <= 10 * 1024 * 1024, "{bytes}");
}

#[test]
fn gr23_visible_rows_bounds() {
    let mut g = Grid::new(20, 5);
    for i in 0..50 {
        put_str(&mut g, &i.to_string());
        crlf(&mut g);
    }
    let sb = g.scrollback_len();
    assert!(sb > 0);
    let table: &[(usize, &str)] = &[
        (0, "n0"),
        (1, "n1"),
        (sb, "max"),
        (sb + 1, "over"),
        (usize::MAX, "huge"),
    ];
    let max = g.visible_rows(sb);
    for &(off, why) in table {
        let v = g.visible_rows(off);
        assert_eq!(v.len(), 5, "{why}");
        if off >= sb {
            assert_eq!(v, max, "{why}：最大に丸める");
        }
    }
    assert_eq!(g.visible_rows(0)[0].text, "46");
    assert_eq!(g.visible_rows(1)[0].text, "45");
    assert_eq!(max[0].text, "0");
}

#[test]
fn gr24_pending_wrap_then_crlf_adds_no_blank_line() {
    let mut g = Grid::new(20, 5);
    put_str(&mut g, &"a".repeat(20));
    assert!(g.cursor().pending_wrap);
    assert_eq!((g.cursor().row, g.cursor().col), (0, 19));
    crlf(&mut g);
    put_str(&mut g, "b");
    let rows = g.visible_rows(0);
    assert_eq!(
        (rows[0].text.as_str(), rows[1].text.as_str()),
        ("aaaaaaaaaaaaaaaaaaaa", "b")
    );
    assert!(!rows[0].wrapped, "CRLF で改行したので折り返しではない");
    // 次の印字文字では折り返す
    let mut g = Grid::new(20, 5);
    put_str(&mut g, &"a".repeat(21));
    let rows = g.visible_rows(0);
    assert!(rows[0].wrapped);
    assert_eq!(rows[1].text, "a");
}

#[test]
fn gr25_erase_and_insert_fill_with_current_background() {
    let blue = Attr {
        bg: Color::Indexed(4),
        fg: Color::Indexed(1),
        bold: true,
        ..Attr::default()
    };
    let want = Attr {
        bg: Color::Indexed(4),
        ..Attr::default()
    };
    // (操作の名前, 操作, 調べる桁)
    type Op = fn(&mut Grid);
    let table: &[(&str, Op, u16)] = &[
        ("erase_line(0)", |g| g.erase_line(0), 10),
        ("erase_line(1)", |g| g.erase_line(1), 2),
        ("erase_line(2)", |g| g.erase_line(2), 19),
        ("erase_chars", |g| g.erase_chars(5), 6),
        ("insert_chars", |g| g.insert_chars(3), 5),
        ("delete_chars", |g| g.delete_chars(3), 19),
        ("erase_display(0)", |g| g.erase_display(0), 19),
        ("erase_display(2)", |g| g.erase_display(2), 0),
    ];
    for &(name, op, col) in table {
        let mut g = Grid::new(20, 3);
        put_str(&mut g, &"x".repeat(20));
        g.move_to(0, 5);
        g.set_attr(blue);
        op(&mut g);
        assert_eq!(attr_at(&g, 0, col), want, "{name}");
        assert_eq!(g.cell(0, col).unwrap().ch, ' ', "{name}");
    }
    // 行の挿入・削除・スクロールで入る空行も同じ
    let mut g = Grid::new(20, 3);
    g.set_attr(blue);
    g.move_to(0, 0);
    g.insert_lines(1);
    assert_eq!(attr_at(&g, 0, 7), want);
    g.move_to(2, 0);
    g.newline();
    assert_eq!(attr_at(&g, 2, 7), want, "スクロールで入る行");
    // 色の付いた空白は行末でも消えない（背景が見える）
    let rv = &g.visible_rows(g.scrollback_len())[0];
    assert_eq!(
        rv.text.len(),
        20,
        "背景の付いた空白は行末でも残る（スクロールバックでも）"
    );
}

#[test]
fn erase_display_modes() {
    let mut g = Grid::new(20, 4);
    for r in 0..4 {
        g.move_to(r, 0);
        put_str(&mut g, &format!("row{r}"));
    }
    let snap = |g: &Grid| (0..4).map(|r| text(g, r)).collect::<Vec<_>>();
    g.move_to(1, 2);
    g.erase_display(0);
    assert_eq!(snap(&g), ["row0", "ro", "", ""]);
    g.move_to(0, 0);
    put_str(&mut g, "row0");
    g.move_to(2, 0);
    put_str(&mut g, "row2");
    g.move_to(2, 1);
    g.erase_display(1);
    assert_eq!(snap(&g), ["", "", "  w2", ""]);
    g.erase_display(2);
    assert_eq!(snap(&g), ["", "", "", ""]);
    g.erase_display(9); // 不明は何もしない
}

#[test]
fn insert_delete_chars_and_lines() {
    let mut g = Grid::new(20, 4);
    put_str(&mut g, "abcdef");
    g.move_to(0, 2);
    g.insert_chars(2);
    assert_eq!(text(&g, 0), "ab  cdef");
    g.delete_chars(2);
    assert_eq!(text(&g, 0), "abcdef");
    g.erase_chars(2);
    assert_eq!(text(&g, 0), "ab  ef");
    g.insert_chars(1000);
    assert_eq!(text(&g, 0), "ab");
    // 行
    let mut g = Grid::new(20, 4);
    for r in 0..4 {
        g.move_to(r, 0);
        put_str(&mut g, &format!("L{r}"));
    }
    g.move_to(1, 0);
    g.insert_lines(1);
    assert_eq!(
        (text(&g, 0), text(&g, 1), text(&g, 2), text(&g, 3)),
        ("L0".into(), "".into(), "L1".into(), "L2".into())
    );
    g.delete_lines(2);
    assert_eq!((text(&g, 1), text(&g, 2)), ("L2".into(), "".into()));
    assert_eq!(
        g.scrollback_len(),
        0,
        "挿入・削除ではスクロールバックへ行かない"
    );
}

#[test]
fn cursor_save_restore_and_tab() {
    let mut g = Grid::new(30, 4);
    g.move_to(2, 7);
    g.set_attr(fg(3));
    g.save_cursor();
    g.move_to(0, 0);
    g.set_attr(Attr::default());
    g.restore_cursor();
    assert_eq!((g.cursor().row, g.cursor().col), (2, 7));
    assert_eq!(g.attr(), fg(3));
    for (from, to) in [(0u16, 8u16), (7, 8), (8, 16), (25, 29), (29, 29)] {
        g.move_to(0, from);
        g.tab();
        assert_eq!(g.cursor().col, to, "tab from {from}");
    }
    g.move_to(0, 3);
    g.backspace();
    assert_eq!(g.cursor().col, 2);
    g.move_to(0, 0);
    g.backspace();
    assert_eq!(g.cursor().col, 0);
}

#[test]
fn combining_cap_and_wide_pad_not_in_text() {
    let mut g = Grid::new(20, 2);
    put_str(&mut g, "a");
    for _ in 0..1000 {
        g.put_char('\u{301}', 0);
    }
    let t = text(&g, 0);
    assert!(t.len() <= 1 + 32, "結合文字は上限で止まる: {}", t.len());
}
