//! VT01〜VT29、GR26（contracts/term-core.md §2）。表駆動。VT30 は `vt30.rs`、VT23 のメモリは `vt23_memory.rs`。
mod common;

use common::*;
use ulide_term::attr::{Attr, Color};
use ulide_term::model::Model;

fn run(input: &[u8]) -> (Model, Vec<u8>) {
    let mut m = model(30, 6);
    let r = feed(&mut m, input);
    (m, r)
}

fn cur(m: &Model) -> (u16, u16) {
    let c = m.grid().cursor();
    (c.row, c.col)
}

#[test]
fn vt01_vt02_vt03_basic_text() {
    // (入力, 期待の行, カーソル)
    let table: &[(&str, &[&str], (u16, u16))] = &[
        ("hello\r\nworld", &["hello", "world"], (1, 5)),
        ("abc\rX", &["Xbc"], (0, 1)),
        ("50%\r\x1b[K100%", &["100%"], (0, 4)),
        ("a\nb", &["a", " b"], (1, 2)), // LF は桁を戻さない
        ("abc\x08\x08X", &["aXc"], (0, 2)),
        ("日本\r\nx", &["日本", "x"], (1, 1)),
    ];
    for &(input, want, c) in table {
        let (m, r) = run(input.as_bytes());
        let got = rows(&m);
        for (i, w) in want.iter().enumerate() {
            assert_eq!(&got[i], w, "{input:?} 行 {i}");
        }
        assert!(got[want.len()..].iter().all(String::is_empty), "{input:?}");
        assert_eq!(cur(&m), c, "{input:?}");
        assert!(r.is_empty());
    }
}

#[test]
fn vt04_to_vt09_sgr() {
    use Color::*;
    let a = |fg, bg, bold, underline, inverse| Attr {
        fg,
        bg,
        bold,
        underline,
        inverse,
    };
    // (入力, 調べるセルの桁, 期待の属性)
    let table: &[(&str, u16, Attr)] = &[
        (
            "\x1b[31mR\x1b[0mx",
            0,
            a(Indexed(1), Default, false, false, false),
        ),
        ("\x1b[31mR\x1b[0mx", 1, Attr::default()),
        ("\x1b[31mR\x1b[mx", 1, Attr::default()), // 引数なしは 0
        (
            "\x1b[38;5;208mX",
            0,
            a(Indexed(208), Default, false, false, false),
        ),
        (
            "\x1b[38:5:208mX",
            0,
            a(Indexed(208), Default, false, false, false),
        ),
        (
            "\x1b[38;2;1;2;3mX",
            0,
            a(Rgb(1, 2, 3), Default, false, false, false),
        ),
        (
            "\x1b[38:2::1:2:3mX",
            0,
            a(Rgb(1, 2, 3), Default, false, false, false),
        ),
        (
            "\x1b[38:2:1:2:3mX",
            0,
            a(Rgb(1, 2, 3), Default, false, false, false),
        ),
        (
            "\x1b[48;2;9;9;9mX",
            0,
            a(Default, Rgb(9, 9, 9), false, false, false),
        ),
        (
            "\x1b[48;5;17mX",
            0,
            a(Default, Indexed(17), false, false, false),
        ),
        ("\x1b[101mX", 0, a(Default, Indexed(9), false, false, false)),
        ("\x1b[41mX", 0, a(Default, Indexed(1), false, false, false)),
        ("\x1b[91mX", 0, a(Indexed(9), Default, false, false, false)),
        ("\x1b[97mX", 0, a(Indexed(15), Default, false, false, false)),
        (
            "\x1b[1;4;7mX\x1b[22;24;27mY",
            0,
            a(Default, Default, true, true, true),
        ),
        ("\x1b[1;4;7mX\x1b[22;24;27mY", 1, Attr::default()),
        ("\x1b[2;3mX", 0, Attr::default()), // 淡色・斜体は無視
        ("\x1b[5mX", 0, Attr::default()),   // 点滅は無視
        ("\x1b[31;1mX", 0, a(Indexed(1), Default, true, false, false)),
        ("\x1b[31;42;39;49mX", 0, Attr::default()),
        ("\x1b[38;5;300mX", 0, Attr::default()), // 範囲外は無視
        ("\x1b[38;2;1;2mX", 0, Attr::default()), // 足りない引数は無視
        (
            "\x1b[38;2;999;2;3mX",
            0,
            a(Rgb(255, 2, 3), Default, false, false, false),
        ),
        ("\x1b[38;9mX", 0, Attr::default()),
        ("\x1b[4:3mX", 0, a(Default, Default, false, true, false)),
        ("\x1b[4:0mX", 0, Attr::default()),
        (
            "\x1b[58;2;1;2;3;1mX",
            0,
            a(Default, Default, true, false, false),
        ), // 58（下線色）は無視、後ろの 1 は効く
        (
            "\x1b[38;5;1;4mX",
            0,
            a(Indexed(1), Default, false, true, false),
        ), // 38;5;n の後ろの引数も読む
    ];
    for &(input, col, want) in table {
        let (m, _) = run(input.as_bytes());
        assert_eq!(attr_at(m.grid(), 0, col), want, "{input:?} 桁 {col}");
    }
}

#[test]
fn vt10_vt11_cursor_movement() {
    let (m, _) = run(b"\x1b[5;10H*");
    assert_eq!(m.grid().cell(4, 9).unwrap().ch, '*');
    assert_eq!(cur(&m), (4, 10));
    // 開始位置 (2,4)（30 桁 × 6 行）から
    let table: &[(&str, (u16, u16))] = &[
        ("\x1b[A", (1, 4)),
        ("\x1b[0A", (1, 4)),
        ("\x1b[2A", (0, 4)),
        ("\x1b[99A", (0, 4)),
        ("\x1b[B", (3, 4)),
        ("\x1b[99B", (5, 4)),
        ("\x1b[C", (2, 5)),
        ("\x1b[99C", (2, 29)),
        ("\x1b[D", (2, 3)),
        ("\x1b[99D", (2, 0)),
        ("\x1b[E", (3, 0)),
        ("\x1b[99E", (5, 0)),
        ("\x1b[F", (1, 0)),
        ("\x1b[99F", (0, 0)),
        ("\x1b[10G", (2, 9)),
        ("\x1b[G", (2, 0)),
        ("\x1b[999G", (2, 29)),
        ("\x1b[2d", (1, 4)),
        ("\x1b[999d", (5, 4)),
        ("\x1b[H", (0, 0)),
        ("\x1b[;5H", (0, 4)),
        ("\x1b[3H", (2, 0)),
        ("\x1b[2;3f", (1, 2)),
        ("\x1b[0;0H", (0, 0)),
    ];
    for &(seq, want) in table {
        let (m, _) = run(format!("\x1b[3;5H{seq}").as_bytes());
        assert_eq!(cur(&m), want, "{seq:?}");
        assert!(
            rows(&m).iter().all(String::is_empty),
            "移動は何も書かない {seq:?}"
        );
    }
}

fn filled() -> Model {
    let mut m = model(20, 4);
    for r in 0..4 {
        feed_str(&mut m, &format!("\x1b[{};1HAAAAAA", r + 1));
    }
    m
}

#[test]
fn vt12_vt13_vt14_erase() {
    let table: &[(&str, [&str; 4])] = &[
        ("\x1b[J", ["AAAAAA", "AA", "", ""]),
        ("\x1b[0J", ["AAAAAA", "AA", "", ""]),
        ("\x1b[1J", ["", "   AAA", "AAAAAA", "AAAAAA"]),
        ("\x1b[2J", ["", "", "", ""]),
        ("\x1b[K", ["AAAAAA", "AA", "AAAAAA", "AAAAAA"]),
        ("\x1b[0K", ["AAAAAA", "AA", "AAAAAA", "AAAAAA"]),
        ("\x1b[1K", ["AAAAAA", "   AAA", "AAAAAA", "AAAAAA"]),
        ("\x1b[2K", ["AAAAAA", "", "AAAAAA", "AAAAAA"]),
        ("\x1b[9K", ["AAAAAA", "AAAAAA", "AAAAAA", "AAAAAA"]),
        ("\x1b[9J", ["AAAAAA", "AAAAAA", "AAAAAA", "AAAAAA"]),
    ];
    for &(seq, want) in table {
        let mut m = filled();
        feed_str(&mut m, &format!("\x1b[2;3H{seq}"));
        assert_eq!(rows(&m), want, "{seq:?}");
        assert_eq!(cur(&m), (1, 2), "消去でカーソルは動かない {seq:?}");
    }
    // VT13：3J でスクロールバックが空（画面はそのまま）
    let mut m = model(20, 3);
    for i in 0..10 {
        feed_str(&mut m, &format!("l{i}\r\n"));
    }
    assert!(m.grid().scrollback_len() > 0);
    let before = rows(&m);
    feed_str(&mut m, "\x1b[3J");
    assert_eq!(m.grid().scrollback_len(), 0);
    assert_eq!(rows(&m), before);
}

#[test]
fn vt15_insert_delete_erase() {
    let table: &[(&str, &[&str])] = &[
        ("abcdef\r\x1b[2@", &["  abcdef"]),
        ("abcdef\r\x1b[@", &[" abcdef"]),
        ("abcdef\r\x1b[2P", &["cdef"]),
        ("abcdef\r\x1b[P", &["bcdef"]),
        ("abcdef\r\x1b[2X", &["  cdef"]),
        ("abcdef\r\x1b[X", &[" bcdef"]),
        ("abcdef\r\x1b[99P", &[""]),
        ("abcdef\r\x1b[99@", &[""]),
        ("a\r\nb\r\nc\x1b[2;1H\x1b[L", &["a", "", "b", "c"]),
        ("a\r\nb\r\nc\x1b[2;1H\x1b[2L", &["a", "", "", "b", "c"]),
        ("a\r\nb\r\nc\x1b[2;1H\x1b[M", &["a", "c"]),
        ("a\r\nb\r\nc\x1b[1;1H\x1b[2M", &["c"]),
        ("a\r\nb\r\nc\x1b[99M", &["a", "b", ""]),
    ];
    for &(input, want) in table {
        let (m, _) = run(input.as_bytes());
        let got = rows(&m);
        for (i, w) in want.iter().enumerate() {
            assert_eq!(&got[i], w, "{input:?} 行 {i}");
        }
    }
}

#[test]
fn vt16_save_restore() {
    let table: &[(&str, (u16, u16), Attr)] = &[
        ("\x1b[2;3H\x1b7\x1b[5;9H\x1b8", (1, 2), Attr::default()),
        ("\x1b[2;3H\x1b[s\x1b[5;9H\x1b[u", (1, 2), Attr::default()),
        (
            "\x1b[2;3H\x1b[31m\x1b7\x1b[0m\x1b[5;9H\x1b8",
            (1, 2),
            Attr {
                fg: Color::Indexed(1),
                ..Attr::default()
            },
        ),
        ("\x1b[3;3H\x1b8", (0, 0), Attr::default()), // 保存なし：左上
    ];
    for &(input, c, attr) in table {
        let (m, _) = run(input.as_bytes());
        assert_eq!(cur(&m), c, "{input:?}");
        assert_eq!(m.grid().attr(), attr, "{input:?}");
    }
}

#[test]
fn vt17_vt18_vt19_modes() {
    let (m, _) = run(b"");
    assert!(m.grid().cursor().visible);
    assert_eq!(m.modes(), Default::default());
    let table: &[(&str, bool, bool, bool)] = &[
        // (入力, カーソル表示, app_cursor, bracketed_paste)
        ("\x1b[?25l", false, false, false),
        ("\x1b[?25l\x1b[?25h", true, false, false),
        ("\x1b[?1h", true, true, false),
        ("\x1b[?1h\x1b[?1l", true, false, false),
        ("\x1b[?2004h", true, false, true),
        ("\x1b[?2004h\x1b[?2004l", true, false, false),
        ("\x1b[?1;25;2004h", true, true, true),
        ("\x1b[?25;1;2004l", false, false, false),
        ("\x1b[?2004h\x1bc", true, false, false), // ESC c でリセット
        ("\x1b[1h", true, false, false),          // ? の無い h は別のモード：捨てる
    ];
    for &(input, vis, app, bp) in table {
        let (m, r) = run(input.as_bytes());
        assert_eq!(m.grid().cursor().visible, vis, "{input:?}");
        assert_eq!(
            (m.modes().app_cursor, m.modes().bracketed_paste),
            (app, bp),
            "{input:?}"
        );
        assert!(r.is_empty());
    }
}

#[test]
fn vt20_vt21_replies() {
    let table: &[(&str, &str)] = &[
        ("\x1b[3;4H\x1b[6n", "\x1b[3;4R"),
        ("\x1b[6n", "\x1b[1;1R"),
        ("ab\x1b[6n", "\x1b[1;3R"),
        ("\x1b[5n", "\x1b[0n"),
        ("\x1b[c", "\x1b[?1;0c"),
        ("\x1b[0c", "\x1b[?1;0c"),
        ("\x1b[1c", ""),
        ("\x1b[>c", ""),
        ("\x1b[>0c", ""),
        ("\x1b[?6n", ""),
        ("\x1b[7n", ""),
        ("\x1b[6n\x1b[c", "\x1b[1;1R\x1b[?1;0c"),
    ];
    for &(input, want) in table {
        let (m, r) = run(input.as_bytes());
        assert_eq!(String::from_utf8(r).unwrap(), want, "{input:?}");
        assert!(rows(&m).iter().all(String::is_empty) || input.starts_with("ab"));
    }
    // reply は追記される
    let mut m = model(20, 3);
    let mut reply = b"x".to_vec();
    m.feed(b"\x1b[5n", &mut reply);
    assert_eq!(reply, b"x\x1b[0n");
}

#[test]
fn vt22_unsupported_sequences_are_dropped() {
    let table: &[&str] = &[
        "\x1b[?1049hOK",
        "\x1b[?1049lOK",
        "\x1b[?47hOK",
        "\x1b[?1047hOK",
        "\x1b[?1000hOK",
        "\x1b[?1006hOK",
        "\x1b[1;5rOK",
        "\x1b]0;title\x07OK",
        "\x1b]0;title\x1b\\OK",
        "\x1b]52;c;YWJj\x07OK",
        "\x1b]8;;http://example.com\x07OK",
        "\x1bPq#0\x1b\\OK",
        "\x1b_Gf=24\x1b\\OK",
        "\x1b^pm\x1b\\OK",
        "\x1bXsos\x1b\\OK",
        "\x1b(BOK",
        "\x1b=OK",
        "\x1b>OK",
        "\x1b[2 qOK",
        "\x1b[>4;1mOK",
        "\x1b[?7hOK",
        "\x1b[?12lOK",
        "\x1b[!pOK",
        "\x07\x07OK",
    ];
    for &input in table {
        let (m, r) = run(input.as_bytes());
        let got = rows(&m);
        assert_eq!(got[0], "OK", "{input:?}");
        assert!(got[1..].iter().all(String::is_empty), "{input:?}");
        assert!(r.is_empty(), "{input:?}");
        assert_eq!(cur(&m), (0, 2), "{input:?}");
        assert_eq!(m.modes(), Default::default(), "{input:?}");
        assert!(m.grid().cursor().visible, "{input:?}");
        assert_eq!(m.grid().attr(), Attr::default(), "{input:?}");
    }
}

#[test]
fn vt23_unterminated_osc_does_not_swallow_following_output() {
    let mut m = model(20, 3);
    let mut input = b"\x1b]52;".to_vec();
    input.extend(std::iter::repeat_n(b'A', 1 << 20));
    for c in input.chunks(16 * 1024) {
        feed(&mut m, c);
    }
    feed_str(&mut m, "\x07OK");
    assert_eq!(row(&m, 0), "OK");
}

#[test]
fn vt24_too_many_params_are_ignored() {
    let params = vec!["1"; 40].join(";");
    let (m, _) = run(format!("a\x1b[{params}Hb\x1b[{params}mc\x1b[{params};5Hd").as_bytes());
    assert_eq!(row(&m, 0), "abcd", "カーソルは動かず、続きは表示される");
    assert_eq!(m.grid().attr(), Attr::default());
    // ちょうど 32 個は有効
    let p32 = vec!["0"; 31].join(";") + ";1";
    let (m, _) = run(format!("\x1b[{p32}m").as_bytes());
    assert!(m.grid().attr().bold);
}

#[test]
fn vt25_huge_values_are_clamped() {
    let table: &[(&str, (u16, u16))] = &[
        ("\x1b[99999999H", (5, 0)),
        ("\x1b[99999999;99999999H", (5, 29)),
        ("\x1b[99999999A", (0, 0)),
        ("\x1b[99999999B", (5, 0)),
        ("\x1b[99999999C", (0, 29)),
        ("\x1b[99999999G", (0, 29)),
        ("\x1b[99999999@", (0, 0)),
        ("\x1b[99999999P", (0, 0)),
        ("\x1b[99999999X", (0, 0)),
        ("\x1b[99999999L", (0, 0)),
        ("\x1b[99999999M", (0, 0)),
    ];
    for &(input, want) in table {
        let (m, _) = run(input.as_bytes());
        assert_eq!(cur(&m), want, "{input:?}");
    }
}

#[test]
fn vt26_invalid_utf8() {
    let (m, _) = run(b"a\xff\xfeb\xe3\x81c");
    let t = row(&m, 0);
    assert!(t.starts_with("a\u{FFFD}\u{FFFD}b"), "{t:?}");
    assert!(t.ends_with('c'), "{t:?}");
    assert!(t.contains('\u{FFFD}'));
    // 続きも表示される
    let (m, _) = run(b"\xff\xfe\r\nok");
    assert_eq!(row(&m, 0), "\u{FFFD}\u{FFFD}");
    assert_eq!(row(&m, 1), "ok");
}

#[test]
fn vt27_tab() {
    let table: &[(&str, u16)] = &[
        ("\t", 8),
        ("a\t", 8),
        ("1234567\t", 8),
        ("12345678\t", 16),
        ("\t\t\t", 24),
        ("\t\t\t\t\t", 29),
    ];
    for &(input, col) in table {
        let (m, _) = run(input.as_bytes());
        assert_eq!(cur(&m), (0, col), "{input:?}");
    }
}

#[test]
fn vt28_bell_does_nothing() {
    let (m, r) = run(b"a\x07b");
    assert_eq!(row(&m, 0), "ab");
    assert!(r.is_empty());
}

#[test]
fn vt29_long_line_wraps() {
    let mut m = model(20, 5);
    let long: String = (0..25).map(|i| char::from(b'a' + i as u8)).collect();
    feed_str(&mut m, &long);
    let v = m.grid().visible_rows(0);
    assert_eq!(v[0].text, &long[..20]);
    assert!(v[0].wrapped);
    assert_eq!(v[1].text, &long[20..]);
    assert!(!v[1].wrapped);
    assert_eq!(cur(&m), (1, 5));
    // ちょうど cols 文字では折り返さない（次の文字まで保留）
    let mut m = model(20, 5);
    feed_str(&mut m, &"x".repeat(20));
    assert_eq!(cur(&m), (0, 19));
    assert!(row(&m, 1).is_empty());
}

#[test]
fn esc_index_next_line_reverse_index_and_reset() {
    let (m, _) = run(b"ab\x1bDc");
    assert_eq!((row(&m, 0), row(&m, 1)), ("ab".into(), "  c".into()));
    let (m, _) = run(b"ab\x1bEc");
    assert_eq!((row(&m, 0), row(&m, 1)), ("ab".into(), "c".into()));
    let (m, _) = run(b"ab\r\ncd\x1b[1;1H\x1bMx");
    assert_eq!(
        (row(&m, 0), row(&m, 1), row(&m, 2)),
        ("x".into(), "ab".into(), "cd".into())
    );
    let (m, _) = run(b"a\r\nb\x1b[31m\x1b[?25l\x1bcz");
    assert_eq!((row(&m, 0), row(&m, 1)), ("z".into(), "".into()));
    assert!(m.grid().cursor().visible);
    assert_eq!(m.grid().attr(), Attr::default());
}

#[test]
fn wide_chars_through_the_parser() {
    let (m, _) = run("a日本b\x1b[1;2H".as_bytes());
    assert_eq!(row(&m, 0), "a日本b");
    assert_eq!(cur(&m), (0, 1));
    // 全角の右半分を ECH・EL で消すと左半分も消える
    let (m, _) = run("日本\x1b[1;2H\x1b[X".as_bytes());
    assert_eq!(row(&m, 0), "  本", "右半分を消すと左半分も空白になる");
    // 結合文字
    let (m, _) = run("e\u{301}x".as_bytes());
    assert_eq!(row(&m, 0), "e\u{301}x");
    assert_eq!(cur(&m), (0, 2));
    // 絵文字は 2 セル、罫線は 1 セル
    let (m, _) = run("\u{1F600}\u{2500}".as_bytes());
    assert_eq!(cur(&m), (0, 3));
}

#[test]
fn append_notice_goes_to_a_fresh_line() {
    let mut m = model(60, 4);
    feed_str(&mut m, "\x1b[31mabc");
    m.append_notice("[プロセスは終了しました（終了コード 0）]");
    assert_eq!(row(&m, 0), "abc");
    assert_eq!(row(&m, 1), "[プロセスは終了しました（終了コード 0）]");
    assert_eq!(attr_at(m.grid(), 1, 0), Attr::default());
    // 桁 0 なら空行を入れない
    let mut m = model(30, 4);
    m.append_notice("x");
    assert_eq!((row(&m, 0), row(&m, 1)), ("x".into(), "".into()));
}

#[test]
fn chunked_feed_equals_whole_feed() {
    let input = "\x1b[1;31mred\x1b[0m 日本語 e\u{301}\r\n\x1b[38;2;1;2;3mrgb\x1b[mtab\there\x1b[2K\r\x1b]0;t\x07\x1b[?25lend".as_bytes();
    let (whole, _) = run(input);
    for size in [1usize, 2, 3, 5, 11] {
        let mut m = model(30, 6);
        for c in input.chunks(size) {
            feed(&mut m, c);
        }
        assert_eq!(
            m.grid().visible_rows(0),
            whole.grid().visible_rows(0),
            "{size}"
        );
        assert_eq!(cur(&m), cur(&whole), "{size}");
    }
}

/// GR26：解釈 10 MB（`flood`）がパニックしない（debug は 1 MB に縮める）。release の時間は `-- --nocapture` で見る。
#[test]
fn gr26_flood_does_not_panic() {
    let bytes = if cfg!(debug_assertions) {
        1 << 20
    } else {
        10 << 20
    };
    let data = flood(bytes);
    let mut m = model(120, 40);
    let mut reply = Vec::new();
    let t = std::time::Instant::now();
    for c in data.chunks(16 * 1024) {
        m.feed(c, &mut reply);
    }
    eprintln!(
        "GR26 {} bytes in {:?} (debug_assertions={})",
        data.len(),
        t.elapsed(),
        cfg!(debug_assertions)
    );
    assert!(reply.is_empty());
    assert_eq!(
        m.grid().scrollback_len(),
        ulide_term::grid::SCROLLBACK_MAX.min(m.grid().scrollback_len())
    );
    let last = m.grid().visible_rows(0);
    assert_eq!(last.len(), 40);
    assert!(
        last[38].text.len() == 100,
        "最後の行まで届いている: {:?}",
        last[38].text
    );
    // ゴミ入力（ランダム風のバイト列）でもパニックしない
    let mut junk = Vec::with_capacity(1 << 18);
    let mut x: u32 = 12345;
    for _ in 0..(1 << 18) {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        junk.push((x >> 24) as u8);
    }
    for c in junk.chunks(16 * 1024) {
        m.feed(c, &mut reply);
    }
    let _ = m.grid().visible_rows(m.grid().scrollback_len());
}
