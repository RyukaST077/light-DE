//! `EditorView` のテスト（T020・T031・T039・T046。`FakeWindow`／`FakeShaper`／`RecordingRenderer`）。
//!
//! 幾何（FakeShaper：半角 8 DIP、line_h 20、digit_w 8）：`rect = (100, 50, 600, 410)` →
//! ガター 40、本文 `(140, 50, 550, 400)`＝20 行、ページ量 19 行。

use super::*;
use std::time::Duration;
use ulide_core::{Buffer, Eol};
use ulide_platform::fake::{DrawOp, FakeShaper, FakeWindow, RecordingRenderer};
use ulide_platform::ui::{FontMetrics, FontRole, LayoutKey, ShapedLine, SizeDip};

use crate::theme::LIGHT;

const RECT: RectDip = RectDip {
    x: 100.0,
    y: 50.0,
    w: 600.0,
    h: 410.0,
};

fn pt(x: f32, y: f32) -> PointDip {
    PointDip { x, y }
}

fn doc(text: &str) -> EditorState {
    EditorState::from_buffer(Buffer::from_text(text, Eol::Lf))
}

/// `n` 行（各行 `x`）。
fn lines(n: usize) -> String {
    vec!["x"; n].join("\n")
}

fn setup(text: &str) -> (EditorView, EditorState, FakeWindow) {
    let mut v = EditorView::new();
    v.set_rect(RECT);
    let w = FakeWindow::default();
    v.ensure_metrics(&FakeShaper);
    let ed = doc(text);
    paint_all(&mut v, &ed, true);
    w.invalidations.borrow_mut().clear();
    (v, ed, w)
}

fn full() -> RectDip {
    RectDip {
        x: 0.0,
        y: 0.0,
        w: 2000.0,
        h: 2000.0,
    }
}

fn paint_all(v: &mut EditorView, ed: &EditorState, focused: bool) -> RecordingRenderer {
    paint_in(v, ed, full(), focused)
}

fn paint_in(
    v: &mut EditorView,
    ed: &EditorState,
    dirty: RectDip,
    focused: bool,
) -> RecordingRenderer {
    let mut r = RecordingRenderer::new();
    v.paint(
        &mut r,
        &FakeShaper,
        ed,
        &mut Highlighter::Plain,
        None,
        &LIGHT,
        dirty,
        focused,
    );
    r
}

fn run(v: &mut EditorView, ed: &mut EditorState, w: &FakeWindow, cmd: EditCmd) -> EditOutcome {
    v.apply(ed, cmd, w, Instant::now()).expect("not read-only")
}

fn mv(dir: MoveDir) -> EditCmd {
    EditCmd::Move { dir, extend: false }
}

fn ins(s: &str) -> EditCmd {
    EditCmd::Insert(s.to_owned())
}

fn row_rect(row: usize) -> RectDip {
    RectDip {
        x: RECT.x,
        y: RECT.y + row as f32 * 20.0,
        w: RECT.w,
        h: 20.0,
    }
}

fn invalidated(w: &FakeWindow) -> Vec<Option<RectDip>> {
    w.invalidations.borrow().clone()
}

fn mouse(kind: MouseKind, p: PointDip, ms: u32) -> MouseEvent {
    MouseEvent {
        kind,
        button: MouseButton::Left,
        pos: p,
        ctrl: false,
        shift: false,
        time_ms: ms,
    }
}

fn wheel(delta: i16, horizontal: bool, shift: bool, p: PointDip) -> MouseEvent {
    MouseEvent {
        kind: MouseKind::Wheel { delta, horizontal },
        button: MouseButton::Middle,
        pos: p,
        ctrl: false,
        shift,
        time_ms: 0,
    }
}

fn fills(r: &RecordingRenderer, c: Color) -> Vec<RectDip> {
    r.ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::FillRect { r, c: cc } if *cc == c => Some(*r),
            _ => None,
        })
        .collect()
}

fn shaped(r: &RecordingRenderer) -> Vec<(String, PointDip, Color)> {
    r.ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::DrawShaped {
                text, origin, c, ..
            } => Some((text.clone(), *origin, *c)),
            _ => None,
        })
        .collect()
}

// ---- 幾何 ----

#[test]
fn geometry_follows_data_model() {
    let (v, _, _) = setup("");
    assert_eq!(v.gutter_width(), 40.0);
    assert_eq!(
        v.text_rect(),
        RectDip {
            x: 140.0,
            y: 50.0,
            w: 550.0,
            h: 400.0
        }
    );
    assert_eq!(
        v.vbar_rect(),
        RectDip {
            x: 690.0,
            y: 50.0,
            w: 10.0,
            h: 400.0
        }
    );
    assert_eq!(
        v.hbar_rect(),
        RectDip {
            x: 140.0,
            y: 450.0,
            w: 550.0,
            h: 10.0
        }
    );
    assert_eq!(v.page_lines(), 19);
    assert_eq!(
        (v.text_left(), v.text_top(), v.line_h()),
        (140.0, 50.0, 20.0)
    );
}

// ---- T020 ----

#[test]
fn t020a_typing_invalidates_only_the_cursor_row() {
    let (mut v, mut ed, w) = setup("");
    run(&mut v, &mut ed, &w, ins("a"));
    assert_eq!(invalidated(&w), vec![Some(row_rect(0))]);
    assert_eq!(ed.buffer.line_text(0).to_string(), "a");
    // 2 行目以降の行がある内容の途中への入力も、その行だけ
    let (mut v, mut ed, w) = setup(&lines(10));
    run(&mut v, &mut ed, &w, mv(MoveDir::Down));
    run(&mut v, &mut ed, &w, mv(MoveDir::Down));
    w.invalidations.borrow_mut().clear();
    run(&mut v, &mut ed, &w, ins("z"));
    assert_eq!(invalidated(&w), vec![Some(row_rect(2))]);
}

#[test]
fn t020a_newline_invalidates_from_the_changed_row_to_the_bottom() {
    let (mut v, mut ed, w) = setup(&lines(10));
    run(&mut v, &mut ed, &w, mv(MoveDir::Down));
    w.invalidations.borrow_mut().clear();
    run(&mut v, &mut ed, &w, EditCmd::Newline);
    let inv = invalidated(&w);
    // 行 1（改行を入れた行）から下すべて。縦つまみも変わる
    let body = inv[0].expect("rect");
    assert_eq!(body.y, row_rect(1).y);
    assert_eq!(body.bottom(), RECT.y + 400.0);
    assert!(inv.iter().all(|r| r.is_some()), "全体の無効化はしない");
}

#[test]
fn t020b_vertical_scroll_is_minimal() {
    let (mut v, mut ed, w) = setup(&lines(100));
    // 20 行見えている（0..=19）。19 行目までは動かない
    for _ in 0..19 {
        run(&mut v, &mut ed, &w, mv(MoveDir::Down));
    }
    assert_eq!(v.top_line(), 0);
    run(&mut v, &mut ed, &w, mv(MoveDir::Down));
    assert_eq!(v.top_line(), 1, "20 行目へ → 最小量の 1 行");
    run(&mut v, &mut ed, &w, mv(MoveDir::DocEnd));
    assert_eq!(v.top_line(), 99 + 1 - 20);
    run(&mut v, &mut ed, &w, mv(MoveDir::DocStart));
    assert_eq!(v.top_line(), 0);
    // スクロールしたら全体（表示領域）を無効化
    assert!(invalidated(&w).contains(&Some(RECT)));
}

#[test]
fn t020b_horizontal_keeps_a_four_column_margin() {
    let (mut v, mut ed, w) = setup(&"a".repeat(100));
    run(&mut v, &mut ed, &w, mv(MoveDir::LineEnd));
    // キャレット x = 800。右に 4 桁（32）の余白を残す
    assert_eq!(v.x_offset(), 800.0 + 32.0 - 550.0);
    // 左へ戻ると、左に 4 桁分の余白を残す位置まで
    let o = v.x_offset();
    for _ in 0..30 {
        run(&mut v, &mut ed, &w, mv(MoveDir::Left));
    }
    assert_eq!(v.x_offset(), o, "見える範囲の中では動かない");
    for _ in 0..40 {
        run(&mut v, &mut ed, &w, mv(MoveDir::Left));
    }
    let caret_x = 8.0 * 30.0;
    assert_eq!(v.x_offset(), caret_x - 32.0);
    run(&mut v, &mut ed, &w, mv(MoveDir::LineStart));
    assert_eq!(v.x_offset(), 0.0);
}

#[test]
fn t020c_wheel_scrolls_three_lines_per_notch_without_moving_the_cursor() {
    let (mut v, mut ed, w) = setup(&lines(100));
    let sel = ed.sel;
    assert!(v.on_mouse(&wheel(-120, false, false, pt(300.0, 100.0)), &mut ed, &w));
    assert_eq!(v.top_line(), 3);
    assert_eq!(ed.sel, sel, "カーソルは不変");
    v.on_mouse(&wheel(120, false, false, pt(300.0, 100.0)), &mut ed, &w);
    assert_eq!(v.top_line(), 0);
    v.on_mouse(&wheel(120, false, false, pt(300.0, 100.0)), &mut ed, &w);
    assert_eq!(v.top_line(), 0, "上端で止まる");
    // 範囲外のホイールは処理しない
    assert!(!v.on_mouse(&wheel(-120, false, false, pt(10.0, 10.0)), &mut ed, &w));
    // WHEEL_PAGESCROLL：1 画面（19 行）
    w.wheel_lines.set(u32::MAX);
    v.on_mouse(&wheel(-120, false, false, pt(300.0, 100.0)), &mut ed, &w);
    assert_eq!(v.top_line(), 19);
    // 行数の設定が反映される
    w.wheel_lines.set(5);
    v.on_mouse(&wheel(-120, false, false, pt(300.0, 100.0)), &mut ed, &w);
    assert_eq!(v.top_line(), 24);
    // 最終行が先頭に来るまで
    for _ in 0..40 {
        v.on_mouse(&wheel(-120, false, false, pt(300.0, 100.0)), &mut ed, &w);
    }
    assert_eq!(v.top_line(), 99);
}

#[test]
fn t020c_horizontal_wheel_scrolls_columns() {
    let (mut v, mut ed, w) = setup(&"a".repeat(200));
    // 横ホイール：右へ（正）、1 ノッチ 3 行 × 4 桁 × 8 DIP
    v.on_mouse(&wheel(120, true, false, pt(300.0, 100.0)), &mut ed, &w);
    assert_eq!(v.x_offset(), 3.0 * 4.0 * 8.0);
    // Shift＋縦ホイール（上＝正）：左へ
    v.on_mouse(&wheel(120, true, true, pt(300.0, 100.0)), &mut ed, &w);
    assert_eq!(v.x_offset(), 0.0);
    // 範囲の上限は h_extent − 本文の幅
    for _ in 0..100 {
        v.on_mouse(&wheel(120, true, false, pt(300.0, 100.0)), &mut ed, &w);
    }
    assert_eq!(v.x_offset(), 1600.0 + 32.0 - 550.0);
    assert_eq!(ed.sel, ulide_core::Selection::caret(0));
}

#[test]
fn t020d_page_down_moves_cursor_and_view_by_page_lines() {
    let (mut v, mut ed, w) = setup(&lines(100));
    run(&mut v, &mut ed, &w, mv(MoveDir::PageDown));
    assert_eq!(ed.cursor_line_col().0, 19);
    assert_eq!(v.top_line(), 19);
    run(&mut v, &mut ed, &w, mv(MoveDir::PageDown));
    assert_eq!(ed.cursor_line_col().0, 38);
    assert_eq!(v.top_line(), 38);
    run(&mut v, &mut ed, &w, mv(MoveDir::PageUp));
    assert_eq!(ed.cursor_line_col().0, 19);
    assert_eq!(v.top_line(), 19);
    // 端ではカーソルだけ最終行へ
    for _ in 0..10 {
        run(&mut v, &mut ed, &w, mv(MoveDir::PageDown));
    }
    assert_eq!(ed.cursor_line_col().0, 99);
}

#[test]
fn t020e_no_timers_at_idle() {
    let (mut v, mut ed, w) = setup(&lines(50));
    paint_all(&mut v, &ed, true);
    run(&mut v, &mut ed, &w, ins("abc"));
    run(&mut v, &mut ed, &w, mv(MoveDir::PageDown));
    v.on_mouse(&wheel(-120, false, false, pt(300.0, 100.0)), &mut ed, &w);
    assert!(w.timers.borrow().is_empty());
    assert!(w.timer_log.borrow().is_empty());
    assert!(!v.autoscroll_active());
}

// ---- 入力の翻訳（M-030 §4.3） ----

fn ke(vk: u16, mods: &str) -> KeyEvent {
    KeyEvent {
        vk,
        ctrl: mods.contains('C'),
        shift: mods.contains('S'),
        alt: mods.contains('A'),
        repeat: false,
        composing: false,
    }
}

fn indent(outdent: bool) -> EditCmd {
    EditCmd::Indent {
        outdent,
        unit: ulide_core::editor::lines::Indent::Tab,
    }
}

#[test]
fn key_translation_table() {
    let v = EditorView::new();
    let m = |dir, extend| Some(EditCmd::Move { dir, extend });
    let cases: Vec<(u16, &str, Option<EditCmd>)> = vec![
        (0x25, "", m(MoveDir::Left, false)),
        (0x27, "S", m(MoveDir::Right, true)),
        (0x25, "C", m(MoveDir::WordLeft, false)),
        (0x27, "CS", m(MoveDir::WordRight, true)),
        (0x26, "", m(MoveDir::Up, false)),
        (0x28, "S", m(MoveDir::Down, true)),
        (0x24, "", m(MoveDir::LineStart, false)),
        (0x23, "S", m(MoveDir::LineEnd, true)),
        (0x24, "C", m(MoveDir::DocStart, false)),
        (0x23, "CS", m(MoveDir::DocEnd, true)),
        (0x21, "", m(MoveDir::PageUp, false)),
        (0x22, "S", m(MoveDir::PageDown, true)),
        (0x0D, "", Some(EditCmd::Newline)),
        (0x09, "", Some(EditCmd::Tab)),
        (0x09, "S", Some(EditCmd::ShiftTab)),
        (0x08, "", Some(EditCmd::DeleteBack)),
        (0x2E, "", Some(EditCmd::DeleteForward)),
        (0x08, "C", Some(EditCmd::DeleteWordBack)),
        (0x2E, "C", Some(EditCmd::DeleteWordForward)),
        // 割り当てなし
        (0x26, "C", None),
        (0x28, "C", None),
        (0x2D, "", None), // Insert
        (0x41, "", None),
        (0x25, "A", None),
        (0x4B, "C", None),
        (0x26, "CA", None),
        // 行の操作（US3）
        (0x26, "A", Some(EditCmd::MoveLines { down: false })),
        (0x28, "A", Some(EditCmd::MoveLines { down: true })),
        (0x26, "SA", Some(EditCmd::CopyLines { down: false })),
        (0x28, "SA", Some(EditCmd::CopyLines { down: true })),
        (0x4B, "CS", Some(EditCmd::DeleteLines)),
        (0x4C, "C", Some(EditCmd::SelectLine)),
        (0x0D, "C", Some(EditCmd::InsertLine { above: false })),
        (0x0D, "CS", Some(EditCmd::InsertLine { above: true })),
        (0xDD, "C", Some(indent(false))),
        (0xDB, "C", Some(indent(true))),
    ];
    for (vk, mods, want) in cases {
        assert_eq!(v.on_key(&ke(vk, mods)), want, "vk={vk:#X} {mods}");
    }
    let mut e = ke(0x25, "");
    e.composing = true;
    assert_eq!(v.on_key(&e), None);
    assert_eq!(v.on_char("あ"), Some(ins("あ")));
    assert_eq!(v.on_char(""), None);
}

// ---- T031 ----

#[test]
fn t031a_click_count_by_time_and_distance() {
    let size = SizeDip { w: 4.0, h: 4.0 };
    let mut t = ClickTracker::default();
    let p = pt(100.0, 100.0);
    assert_eq!(t.register(1000, p, 500, size), 1);
    assert_eq!(t.register(1300, pt(101.0, 101.0), 500, size), 2);
    assert_eq!(t.register(1600, p, 500, size), 3);
    // 3 の次は 1 に戻る
    assert_eq!(t.register(1700, p, 500, size), 1);
    // 時間切れ（直前から 501 ms）
    assert_eq!(
        t.register(1700 + 500, p, 500, size),
        2,
        "ちょうど 500 ms は続き"
    );
    assert_eq!(t.register(1700 + 500 + 501, p, 500, size), 1);
    // 距離（矩形の全幅 4 → 中心から ±2 まで）
    assert_eq!(t.register(4000, p, 500, size), 1);
    assert_eq!(t.register(4100, pt(102.0, 100.0), 500, size), 2);
    assert_eq!(t.register(4200, pt(105.1, 100.0), 500, size), 1);
    assert_eq!(t.register(4300, pt(105.1, 102.5), 500, size), 1);
    // ms の巻き戻り（u32 のあふれ）でも落ちない
    assert_eq!(t.register(u32::MAX - 10, p, 500, size), 1);
    assert_eq!(t.register(5, p, 500, size), 2);
}

#[test]
fn t031a_double_and_triple_click_select_word_and_line() {
    let (mut v, mut ed, w) = setup("hello world\nsecond line\nthird");
    // 7 文字目（"w" の 2 つ目の文字付近）：x = 140 + 8 * 7 + 1
    let p = pt(140.0 + 57.0, 55.0);
    v.on_mouse(&mouse(MouseKind::Down, p, 1000), &mut ed, &w);
    assert!(w.captured.get());
    assert_eq!(ed.sel, ulide_core::Selection::caret(7));
    v.on_mouse(&mouse(MouseKind::Up, p, 1050), &mut ed, &w);
    assert!(!w.captured.get());
    v.on_mouse(&mouse(MouseKind::DoubleClick, p, 1200), &mut ed, &w);
    assert_eq!(ed.sel.range(), 6..11, "ダブルクリックで単語");
    v.on_mouse(&mouse(MouseKind::Up, p, 1250), &mut ed, &w);
    v.on_mouse(&mouse(MouseKind::Down, p, 1400), &mut ed, &w);
    assert_eq!(ed.sel.range(), 0..12, "トリプルクリックで行（改行を含む）");
    v.on_mouse(&mouse(MouseKind::Up, p, 1450), &mut ed, &w);
    // Shift+クリックで拡張
    let mut e = mouse(MouseKind::Down, pt(140.0 + 8.0, 95.0), 9000);
    e.shift = true;
    v.on_mouse(&e, &mut ed, &w);
    assert_eq!(ed.sel.anchor, 0);
    assert_eq!(ed.cursor_line_col(), (2, 1));
}

#[test]
fn gutter_click_goes_to_line_start() {
    let (mut v, mut ed, w) = setup("hello\nworld");
    // ガター（x 100..140）の 2 行目
    v.on_mouse(&mouse(MouseKind::Down, pt(120.0, 75.0), 0), &mut ed, &w);
    assert_eq!(ed.sel, ulide_core::Selection::caret(6));
    // 2 回目の素早いクリックでも単語選択にはならない（A-011）
    v.on_mouse(&mouse(MouseKind::Up, pt(120.0, 75.0), 10), &mut ed, &w);
    v.on_mouse(
        &mouse(MouseKind::DoubleClick, pt(120.0, 75.0), 50),
        &mut ed,
        &w,
    );
    assert!(ed.sel.is_empty());
}

#[test]
fn drag_selects_and_clamps_to_visible_rows() {
    let (mut v, mut ed, w) = setup("abc\ndef\nghi");
    v.on_mouse(&mouse(MouseKind::Down, pt(140.0, 55.0), 0), &mut ed, &w);
    assert!(v.is_dragging());
    v.on_mouse(
        &mouse(MouseKind::Move, pt(140.0 + 16.0, 95.0), 0),
        &mut ed,
        &w,
    );
    assert_eq!(ed.sel.anchor, 0);
    assert_eq!(ed.cursor_line_col(), (2, 2));
    assert!(w.timers.borrow().is_empty(), "本文の中ではタイマーなし");
    v.on_mouse(&mouse(MouseKind::Up, pt(0.0, 0.0), 0), &mut ed, &w);
    assert!(!v.is_dragging() && !w.captured.get());
}

#[test]
fn t031b_autoscroll_timer_follows_the_pointer() {
    let (mut v, mut ed, w) = setup(&lines(100));
    v.on_mouse(&mouse(MouseKind::Down, pt(150.0, 55.0), 0), &mut ed, &w);
    // 本文の下（本文の下端は 450）へ出る → タイマー 1 つ（id 1、50 ms）
    v.on_mouse(&mouse(MouseKind::Move, pt(150.0, 470.0), 0), &mut ed, &w);
    assert_eq!(*w.timers.borrow(), vec![(1, 50)]);
    v.on_mouse(&mouse(MouseKind::Move, pt(150.0, 490.0), 0), &mut ed, &w);
    assert_eq!(
        w.timer_log.borrow().iter().filter(|e| e.1).count(),
        1,
        "外にいる間は 1 回だけ設定"
    );
    // 1 回の自動スクロール：1 行、選択は新しい端の行まで
    assert!(v.on_timer(1, &mut ed, &w));
    assert_eq!(v.top_line(), 2, "距離 40 DIP → 2 行");
    assert_eq!(ed.cursor_line_col().0, 2 + 19);
    // 戻る → kill
    v.on_mouse(&mouse(MouseKind::Move, pt(150.0, 300.0), 0), &mut ed, &w);
    assert!(w.timers.borrow().is_empty());
    // もう一度出て、離す → kill
    v.on_mouse(&mouse(MouseKind::Move, pt(150.0, 10.0), 0), &mut ed, &w);
    assert_eq!(*w.timers.borrow(), vec![(1, 50)]);
    v.on_timer(1, &mut ed, &w);
    assert_eq!(v.top_line(), 0, "上へ：距離 40 → 2 行（先頭で止まる）");
    v.on_mouse(&mouse(MouseKind::Up, pt(150.0, 10.0), 0), &mut ed, &w);
    assert!(w.timers.borrow().is_empty());
    assert!(!w.captured.get());
}

#[test]
fn t031b_capture_lost_kills_the_timer_and_is_harmless_afterwards() {
    let (mut v, mut ed, w) = setup(&lines(100));
    v.on_mouse(&mouse(MouseKind::Down, pt(150.0, 55.0), 0), &mut ed, &w);
    v.on_mouse(&mouse(MouseKind::Move, pt(150.0, 470.0), 0), &mut ed, &w);
    assert_eq!(w.timers.borrow().len(), 1);
    v.capture_lost(&w);
    assert!(w.timers.borrow().is_empty());
    assert!(!v.is_dragging());
    // タイマーが遅れて届いても何も起きない
    let top = v.top_line();
    assert!(v.on_timer(1, &mut ed, &w));
    assert_eq!(v.top_line(), top);
    // 通常の解放の後に capture_lost が来ても kill_timer を重ねない
    v.on_mouse(&mouse(MouseKind::Down, pt(150.0, 55.0), 0), &mut ed, &w);
    v.on_mouse(&mouse(MouseKind::Up, pt(150.0, 55.0), 0), &mut ed, &w);
    let n = w.timer_log.borrow().len();
    v.capture_lost(&w);
    assert_eq!(w.timer_log.borrow().len(), n);
    // 他のタイマー番号は処理しない
    assert!(!v.on_timer(2, &mut ed, &w));
}

#[test]
fn t031c_selection_fills_and_extends_past_line_end() {
    let (mut v, mut ed, w) = setup("abc\ndef\nghi");
    ed.sel = ulide_core::Selection { anchor: 1, head: 9 };
    let r = paint_all(&mut v, &ed, true);
    let sel = fills(&r, LIGHT.selection);
    let at = |row: usize, x: f32, wd: f32| RectDip {
        x,
        y: 50.0 + row as f32 * 20.0,
        w: wd,
        h: 20.0,
    };
    assert_eq!(
        sel,
        vec![
            at(0, 148.0, 16.0 + 8.0), // "bc" ＋ 行末の改行（半角 1 つ分）
            at(1, 140.0, 24.0 + 8.0), // "def" ＋ 改行
            at(2, 140.0, 8.0),        // "g"
        ]
    );
    // 選択が空なら selection 色の矩形はない
    ed.sel = ulide_core::Selection::caret(2);
    assert!(fills(&paint_all(&mut v, &ed, true), LIGHT.selection).is_empty());
    let _ = w;
}

#[test]
fn selection_in_an_empty_line_shows_one_column() {
    let (mut v, mut ed, _w) = setup("a\n\nb");
    ed.sel = ulide_core::Selection { anchor: 0, head: 4 };
    let sel = fills(&paint_all(&mut v, &ed, true), LIGHT.selection);
    assert_eq!(sel[1].w, 8.0, "{sel:?}");
}

#[test]
fn scrollbar_thumb_drag_and_groove_click() {
    let (mut v, mut ed, w) = setup(&lines(100));
    // 溝のクリック：つまみより下 → 1 画面（19 行）進む
    v.on_mouse(&mouse(MouseKind::Down, pt(695.0, 440.0), 0), &mut ed, &w);
    assert_eq!(v.top_line(), 19);
    assert!(!v.is_dragging());
    v.on_mouse(&mouse(MouseKind::Down, pt(695.0, 51.0), 0), &mut ed, &w);
    assert_eq!(v.top_line(), 0, "つまみより上 → 1 画面戻る");
    // つまみのドラッグ（つまみの上端付近を押して下へ）
    v.on_mouse(&mouse(MouseKind::Down, pt(695.0, 55.0), 0), &mut ed, &w);
    assert!(v.is_dragging() && w.captured.get());
    v.on_mouse(&mouse(MouseKind::Move, pt(695.0, 450.0), 0), &mut ed, &w);
    assert_eq!(v.top_line(), 99, "下端まで");
    v.on_mouse(&mouse(MouseKind::Up, pt(695.0, 450.0), 0), &mut ed, &w);
    assert!(!v.is_dragging());
    assert_eq!(
        ed.sel,
        ulide_core::Selection::caret(0),
        "カーソルは動かない"
    );
}

#[test]
fn scrollbars_are_drawn_with_theme_colors_and_min_thumb() {
    let (mut v, ed, _w) = setup(&lines(5000));
    let r = paint_all(&mut v, &ed, true);
    let tracks = fills(&r, LIGHT.chrome_bg);
    assert!(tracks.contains(&v.vbar_rect()) && tracks.contains(&v.hbar_rect()));
    let thumbs = fills(&r, LIGHT.line_number);
    // 5000 行：縦つまみは最小の 24 DIP
    assert!(
        thumbs
            .iter()
            .any(|t| t.x == 692.0 && t.w == 8.0 && t.h == 24.0)
    );
}

// ---- T039 ----

#[test]
fn t039a_gutter_width_by_line_count() {
    for (n, want) in [(1usize, 40.0f32), (999, 40.0), (1000, 48.0), (10_000, 56.0)] {
        let (v, _, _) = setup(&lines(n));
        assert_eq!(v.gutter_width(), want, "{n} 行");
    }
}

#[test]
fn t039b_current_line_and_number_colors() {
    let (mut v, mut ed, w) = setup(&lines(100));
    ed.sel = ulide_core::Selection::caret(ed.buffer.line_start(49));
    run(&mut v, &mut ed, &w, mv(MoveDir::LineStart));
    assert_eq!(v.top_line(), 30, "50 行目が最下行に見える");
    let r = paint_all(&mut v, &ed, true);
    // 現在行（49 行目＝画面の 19 行目）の背景はガターを含む行全体
    assert_eq!(
        fills(&r, LIGHT.current_line),
        vec![RectDip {
            x: 100.0,
            y: 50.0 + 19.0 * 20.0,
            w: 590.0,
            h: 20.0
        }]
    );
    let nums: Vec<_> = shaped(&r)
        .into_iter()
        .filter(|(t, _, _)| t.chars().all(|c| c.is_ascii_digit()))
        .collect();
    assert_eq!(nums.len(), 20);
    for (t, o, c) in &nums {
        let n: usize = t.parse().unwrap();
        let want = if n == 50 {
            LIGHT.line_number_current
        } else {
            LIGHT.line_number
        };
        assert_eq!(*c, want, "行 {n}");
        // 右寄せ：ガターの右端から 8 DIP
        assert_eq!(o.x + 8.0 * t.len() as f32, 100.0 + 40.0 - 8.0, "行 {n}");
        assert_eq!(o.y, 50.0 + (n - 31) as f32 * 20.0);
    }
    // 本文は fg
    assert!(
        shaped(&r)
            .iter()
            .any(|(t, o, c)| t == "x" && *c == LIGHT.fg && o.x == 140.0)
    );
    // キャレットは focused のときだけ
    assert_eq!(fills(&r, LIGHT.caret).len(), 1);
    assert!(fills(&paint_all(&mut v, &ed, false), LIGHT.caret).is_empty());
}

#[test]
fn t039c_digit_count_change_invalidates_everything() {
    let (mut v, mut ed, w) = setup(&lines(999));
    ed.sel = ulide_core::Selection::caret(1);
    run(&mut v, &mut ed, &w, EditCmd::Newline);
    assert_eq!(ed.buffer.line_count(), 1000);
    assert!(
        invalidated(&w).contains(&Some(RECT)),
        "{:?}",
        invalidated(&w)
    );
    assert_eq!(v.gutter_width(), 48.0);
    // 999 に戻ると元の幅
    w.invalidations.borrow_mut().clear();
    run(&mut v, &mut ed, &w, EditCmd::Undo);
    assert_eq!(ed.buffer.line_count(), 999);
    assert!(invalidated(&w).contains(&Some(RECT)));
    assert_eq!(v.gutter_width(), 40.0);
}

#[test]
fn t039d_cursor_line_change_invalidates_old_and_new_rows_only() {
    let (mut v, mut ed, w) = setup(&lines(10));
    run(&mut v, &mut ed, &w, mv(MoveDir::Down));
    let inv = invalidated(&w);
    assert_eq!(inv.len(), 1);
    let r = inv[0].unwrap();
    assert_eq!((r.y, r.h), (50.0, 40.0), "行 0〜1 だけ");
    // 離れた行へ：2 つの矩形、それぞれ 1 行
    w.invalidations.borrow_mut().clear();
    run(&mut v, &mut ed, &w, mv(MoveDir::DocEnd));
    assert_eq!(invalidated(&w), vec![Some(row_rect(1)), Some(row_rect(9))]);
    // 同じ行の中の移動：その行だけ
    w.invalidations.borrow_mut().clear();
    run(&mut v, &mut ed, &w, mv(MoveDir::LineStart));
    assert_eq!(invalidated(&w), vec![Some(row_rect(9))]);
}

#[test]
fn selection_change_invalidates_rows_between_heads() {
    let (mut v, mut ed, w) = setup(&lines(10));
    run(
        &mut v,
        &mut ed,
        &w,
        EditCmd::Move {
            dir: MoveDir::Down,
            extend: true,
        },
    );
    run(
        &mut v,
        &mut ed,
        &w,
        EditCmd::Move {
            dir: MoveDir::Down,
            extend: true,
        },
    );
    w.invalidations.borrow_mut().clear();
    // 3 行目から 5 行目へ伸ばす：行 2〜4 の変化
    run(
        &mut v,
        &mut ed,
        &w,
        EditCmd::Move {
            dir: MoveDir::Down,
            extend: true,
        },
    );
    run(
        &mut v,
        &mut ed,
        &w,
        EditCmd::Move {
            dir: MoveDir::Down,
            extend: true,
        },
    );
    let covered: f32 = invalidated(&w).iter().flatten().map(|r| r.h).sum();
    assert!(covered <= 4.0 * 40.0, "{:?}", invalidated(&w));
    assert!(
        invalidated(&w)
            .iter()
            .flatten()
            .all(|r| r.y >= 50.0 + 40.0 && r.bottom() <= 50.0 + 6.0 * 20.0)
    );
}

// ---- T046 ----

struct Scaled;

impl TextShaper for Scaled {
    fn font_metrics(&self, _f: FontRole) -> FontMetrics {
        FontMetrics {
            line_h: 30.0,
            ascent: 23.0,
            digit_w: 12.0,
            space_w: 12.0,
        }
    }
    fn shape_line(&self, k: LayoutKey, t: &str, f: FontRole) -> ShapedLine {
        FakeShaper.shape_line(k, t, f)
    }
    fn measure(&self, t: &str, f: FontRole) -> SizeDip {
        FakeShaper.measure(t, f)
    }
}

#[test]
fn t046_dpi_change_refetches_metrics_and_clears_the_cache() {
    let (mut v, mut ed, w) = setup(&lines(100));
    ed.sel = ulide_core::Selection {
        anchor: 4,
        head: 20,
    };
    v.scroll_to(&ed, &w, 5, 0.0);
    paint_all(&mut v, &ed, true);
    assert!(v.cache_len() > 0);
    let (top, sel) = (v.top_line(), ed.sel);
    w.invalidations.borrow_mut().clear();
    w.dpi.set(144);
    v.dpi_changed(&w);
    assert_eq!(v.cache_len(), 0, "LineCache は空");
    assert_eq!((v.top_line(), ed.sel), (top, sel));
    assert_eq!(invalidated(&w), vec![None], "全体を無効化");
    // 測定値の取り直し（行の高さ・ガター幅が変わる）
    v.refresh_metrics(&Scaled);
    assert_eq!(v.metrics().unwrap().line_h, 30.0);
    assert_eq!(v.line_h(), 30.0);
    assert_eq!(v.gutter_width(), 3.0 * 12.0 + 16.0);
    assert_eq!(v.top_line(), top);
    // 再描画できる
    let r = paint_all(&mut v, &ed, true);
    assert!(!r.ops.is_empty());
}

// ---- 長い行（T026 の統合） ----

#[test]
fn long_line_is_shaped_as_a_window_only() {
    let text: String = (0..40_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    let (mut v, mut ed, w) = setup(&text);
    run(&mut v, &mut ed, &w, mv(MoveDir::LineEnd));
    // 末尾のキャレットが見える
    assert_eq!(v.x_offset(), 40_000.0 * 8.0 + 32.0 - 550.0);
    let r = paint_all(&mut v, &ed, true);
    let body: Vec<_> = shaped(&r)
        .into_iter()
        .filter(|(t, _, _)| t.len() > 100)
        .collect();
    assert_eq!(body.len(), 1);
    assert!(body[0].0.len() <= 2100, "{}", body[0].0.len());
    // 原点：窓の左端 x − 横スクロール量
    assert!(body[0].1.x < 140.0 && body[0].1.x + body[0].0.len() as f32 * 8.0 > 140.0);
    assert_eq!(fills(&r, LIGHT.caret).len(), 1);
    // 入力後も窓だけ
    run(&mut v, &mut ed, &w, ins("Z"));
    let r = paint_all(&mut v, &ed, true);
    assert!(shaped(&r).iter().all(|(t, _, _)| t.len() <= 2100));
}

// ---- 描画の範囲 ----

#[test]
fn paint_only_rows_intersecting_dirty() {
    let (mut v, ed, _w) = setup(&lines(30));
    let r = paint_in(&mut v, &ed, row_rect(3), true);
    let bodies = shaped(&r);
    // 3 行目だけ：本文 "x" と行番号 "4"
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(bodies.iter().any(|(t, _, _)| t == "4"));
    // 表示領域の外は何も描かない
    let r = paint_in(
        &mut v,
        &ed,
        RectDip {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 50.0,
        },
        true,
    );
    assert!(r.ops.is_empty());
}

#[test]
fn control_characters_are_drawn_as_symbols() {
    let (mut v, ed, _w) = setup("a\u{1}b");
    let r = paint_all(&mut v, &ed, true);
    assert!(shaped(&r).iter().any(|(t, _, _)| t == "a\u{2401}b"));
}

#[test]
fn horizontal_scroll_repaints_the_gutter_over_the_overflow() {
    let (mut v, mut ed, w) = setup(&"a".repeat(100));
    run(&mut v, &mut ed, &w, mv(MoveDir::LineEnd));
    let r = paint_all(&mut v, &ed, true);
    // 本文の描画の後に、ガターの背景（現在行の色）が塗り直される
    let ops = &r.ops;
    let body = ops
        .iter()
        .position(|o| matches!(o, DrawOp::DrawShaped { text, .. } if text.len() == 100))
        .unwrap();
    let gutter = ops
        .iter()
        .rposition(
            |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.current_line && r.w == 40.0),
        )
        .unwrap();
    assert!(gutter > body);
}

#[test]
fn read_only_rejects_edits_but_not_moves() {
    let (mut v, mut ed, w) = setup("abc");
    ed.read_only = true;
    assert!(v.apply(&mut ed, ins("x"), &w, Instant::now()).is_err());
    assert!(
        v.apply(&mut ed, mv(MoveDir::LineEnd), &w, Instant::now())
            .is_ok()
    );
    assert_eq!(ed.buffer.len(), 3);
}

#[test]
fn undo_scrolls_to_the_restored_cursor() {
    let (mut v, mut ed, w) = setup(&lines(100));
    run(&mut v, &mut ed, &w, mv(MoveDir::DocEnd));
    let base = Instant::now();
    v.apply(&mut ed, ins("q"), &w, base).unwrap();
    run(&mut v, &mut ed, &w, mv(MoveDir::DocStart));
    assert_eq!(v.top_line(), 0);
    v.apply(&mut ed, EditCmd::Undo, &w, base + Duration::from_secs(1))
        .unwrap();
    assert_eq!(ed.buffer.len(), 199);
    assert_eq!(v.top_line(), 80);
}

// ---- 単位 #4：タブの切り替え（T021・T036） ----

/// `shape_line` のキーを記録する整形器。
#[derive(Default)]
struct KeyLog {
    keys: RefCell<Vec<LayoutKey>>,
}

impl TextShaper for KeyLog {
    fn font_metrics(&self, font: FontRole) -> FontMetrics {
        FakeShaper.font_metrics(font)
    }
    fn shape_line(&self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine {
        self.keys.borrow_mut().push(key);
        FakeShaper.shape_line(key, text, font)
    }
    fn measure(&self, text: &str, font: FontRole) -> SizeDip {
        FakeShaper.measure(text, font)
    }
}

#[test]
fn save_view_returns_the_working_copy_and_load_view_restores_it() {
    let (mut v, ed, w) = setup(&lines(200));
    v.scroll_to(&ed, &w, 30, 0.0);
    assert_eq!(v.top_line(), 30);
    let saved = v.save_view();
    assert_eq!(saved.top_line, 30);
    assert_eq!(saved.scroll_x, v.x_offset());
    // 別のタブ（先頭）に切り替えてから戻す
    v.load_view(&w, TabView::default(), 200, 2);
    assert_eq!((v.top_line(), v.x_offset()), (0, 0.0));
    v.load_view(
        &w,
        TabView {
            top_line: 30,
            scroll_x: 12.5,
        },
        200,
        1,
    );
    assert_eq!((v.top_line(), v.x_offset()), (30, 12.5));
    assert_eq!(v.owner_tab(), 1);
}

#[test]
fn load_view_clamps_the_top_line_and_cleans_up_like_reset_document() {
    let (mut v, ed, w) = setup(&lines(5));
    assert!(v.cache_len() > 0);
    v.load_view(
        &w,
        TabView {
            top_line: 999,
            scroll_x: -3.0,
        },
        5,
        3,
    );
    assert_eq!(v.top_line(), 4, "行数 − 1 に丸める");
    assert_eq!(v.x_offset(), 0.0);
    assert_eq!(v.cache_len(), 0, "行のキャッシュは空");
    assert!(!v.is_dragging());
    // 行数 0 でも panic しない
    v.load_view(&w, TabView::default(), 0, 3);
    assert_eq!(v.top_line(), 0);
    let _ = ed;
}

#[test]
fn load_view_ends_a_drag_and_stops_the_autoscroll_timer() {
    let (mut v, mut ed, w) = setup(&lines(100));
    v.on_mouse(&mouse(MouseKind::Down, pt(150.0, 55.0), 0), &mut ed, &w);
    v.on_mouse(&mouse(MouseKind::Move, pt(150.0, 470.0), 0), &mut ed, &w);
    assert!(v.is_dragging() && v.autoscroll_active());
    v.load_view(&w, TabView::default(), 100, 2);
    assert!(!v.is_dragging() && !v.autoscroll_active());
    assert!(w.timers.borrow().is_empty());
}

#[test]
fn text_lines_use_the_active_tab_in_the_layout_owner() {
    let (mut v, ed, w) = setup(&lines(5));
    v.load_view(&w, TabView::default(), 5, 7);
    let log = KeyLog::default();
    let mut r = RecordingRenderer::new();
    v.paint(
        &mut r,
        &log,
        &ed,
        &mut Highlighter::Plain,
        None,
        &LIGHT,
        full(),
        true,
    );
    let keys = log.keys.borrow();
    let text: Vec<u32> = keys
        .iter()
        .filter(|k| k.owner != OWNER_NUMBER)
        .map(|k| k.owner)
        .collect();
    assert!(!text.is_empty());
    assert!(text.iter().all(|&o| o == text_owner(7)), "{text:?}");
    // 行番号は常に OWNER_NUMBER
    assert!(keys.iter().any(|k| k.owner == OWNER_NUMBER));
    // タブごとに別のキー
    assert_ne!(text_owner(7), text_owner(8));
    assert_ne!(text_owner(7), OWNER_NUMBER);
    // 既定のタブ（1）でも OWNER_TEXT とは別の値（低 8 ビットは OWNER_TEXT）
    assert_eq!(text_owner(1) & 0xFF, OWNER_TEXT);
}

#[test]
fn default_owner_tab_is_one() {
    let v = EditorView::new();
    assert_eq!(v.owner_tab(), 1);
}

#[test]
fn paint_empty_draws_the_hint_centered_in_the_line_number_colour() {
    let mut v = EditorView::new();
    v.set_rect(RECT);
    let mut r = RecordingRenderer::new();
    v.paint_empty(&mut r, &LIGHT, full());
    // 背景 bg → 案内
    assert!(matches!(
        r.ops.first(),
        Some(DrawOp::FillRect { r: rc, c }) if *rc == RECT && *c == LIGHT.bg
    ));
    let (text, font, origin, c) = r
        .ops
        .iter()
        .find_map(|o| match o {
            DrawOp::DrawText { s, font, origin, c } => Some((s.clone(), *font, *origin, *c)),
            _ => None,
        })
        .expect("案内");
    assert_eq!(text, crate::messages::EMPTY_HINT);
    assert_eq!(
        text,
        "Ctrl+N で新規作成、Ctrl+O でファイルを開く、Ctrl+K Ctrl+O でフォルダを開く"
    );
    assert_eq!(font, FontRole::Ui);
    assert_eq!(c, LIGHT.line_number);
    // 描画器の測定（7 DIP × 文字数、高さ 16）で中央
    let w = text.chars().count() as f32 * 7.0;
    assert!((origin.x - (RECT.x + (RECT.w - w) / 2.0)).abs() < 0.01);
    assert!((origin.y - (RECT.y + (RECT.h - 16.0) / 2.0)).abs() < 0.01);
    // dirty に交差しなければ何も描かない
    let mut r2 = RecordingRenderer::new();
    v.paint_empty(
        &mut r2,
        &LIGHT,
        RectDip {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        },
    );
    assert!(r2.ops.is_empty());
}

// ---- 単位 #5：IME のインライン表示（T022・T030。FakeShaper：半角 8、かな・漢字 16 DIP） ----

use std::cell::Cell;
use ulide_core::tabs::TabId;
use ulide_platform::ui::{Clause, Composition, ImeEvent, TextShaper, layout_owner};

const T1: TabId = TabId(1);

fn comp(text: &str, clauses: &[(usize, usize, bool)], cursor: usize) -> Composition {
    Composition {
        text: text.to_owned(),
        clauses: clauses
            .iter()
            .map(|&(a, b, target)| Clause {
                range: a..b,
                target,
            })
            .collect(),
        cursor,
    }
}

fn on_comp(v: &mut EditorView, ed: &EditorState, w: &FakeWindow, c: Composition) -> ImeAction {
    v.on_ime(ImeEvent::Composition(c), T1, ed, w)
}

/// `text` の `pos` にカーソルを置いた状態（描画済み・無効化の記録は空）。
fn setup_at(text: &str, pos: usize) -> (EditorView, EditorState, FakeWindow) {
    let (mut v, mut ed, w) = setup(text);
    for _ in 0..pos {
        run(&mut v, &mut ed, &w, mv(MoveDir::Right));
    }
    paint_all(&mut v, &ed, true);
    w.invalidations.borrow_mut().clear();
    (v, ed, w)
}

/// 変換中の行の下線（本文色で高さ 2 DIP 以下の矩形）。
fn underlines(r: &RecordingRenderer) -> Vec<RectDip> {
    fills(r, LIGHT.fg)
        .into_iter()
        .filter(|b| b.h <= 2.0)
        .collect()
}

fn line0(ed: &EditorState) -> String {
    ed.buffer.line_text(0).to_string()
}

/// `shape_line` の呼び出しを数える整形器（`owner` が IME の行だけ別に数える）。
struct Counting {
    all: Cell<usize>,
    ime: Cell<usize>,
}

impl Counting {
    fn new() -> Self {
        Self {
            all: Cell::new(0),
            ime: Cell::new(0),
        }
    }
}

impl TextShaper for Counting {
    fn font_metrics(&self, font: FontRole) -> FontMetrics {
        FakeShaper.font_metrics(font)
    }
    fn shape_line(&self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine {
        self.all.set(self.all.get() + 1);
        if key.owner == layout_owner::IME {
            self.ime.set(self.ime.get() + 1);
        }
        FakeShaper.shape_line(key, text, font)
    }
    fn measure(&self, text: &str, font: FontRole) -> SizeDip {
        FakeShaper.measure(text, font)
    }
}

#[test]
fn u01_first_composition_draws_inline_with_a_thin_underline() {
    let (mut v, ed, w) = setup_at("abc", 2);
    let act = on_comp(&mut v, &ed, &w, comp("にほんご", &[(0, 12, false)], 12));
    assert_eq!(act, ImeAction::None);
    assert_eq!(v.ime_owner(), Some(T1));
    assert!(v.is_composing());
    assert_eq!(
        invalidated(&w),
        vec![Some(row_rect(0))],
        "キャレットの行だけ"
    );
    // 内容は変わらない（FR-016）
    assert_eq!(line0(&ed), "abc");
    let r = paint_all(&mut v, &ed, true);
    let drawn = shaped(&r);
    assert_eq!(
        drawn.iter().filter(|(t, ..)| t == "abにほんごc").count(),
        1,
        "行のテキストが差し込み後の文字列で draw_shaped 1 回"
    );
    assert!(!drawn.iter().any(|(t, ..)| t == "abc"), "元の行は描かない");
    // 下線：「にほんご」の左右（ab＝16、4 文字＝64）、高さ 1、行の下端から 2 DIP 上
    assert_eq!(
        underlines(&r),
        vec![RectDip {
            x: 156.0,
            y: 50.0 + 20.0 - 2.0,
            w: 64.0,
            h: 1.0
        }]
    );
    // キャレットは comp.cursor（「ab にほんご」の右端）
    let caret = fills(&r, LIGHT.caret);
    assert_eq!(
        caret,
        vec![RectDip {
            x: 220.0,
            y: 50.0,
            w: CARET_W,
            h: 20.0
        }]
    );
}

#[test]
fn u02_target_clause_has_a_thick_underline_and_serial_increments() {
    let (mut v, ed, w) = setup_at("abc", 2);
    on_comp(&mut v, &ed, &w, comp("にほんご", &[(0, 12, false)], 12));
    assert_eq!(v.ime().expect("composing").serial(), 1);
    w.invalidations.borrow_mut().clear();
    on_comp(&mut v, &ed, &w, comp("日本語", &[(0, 9, true)], 9));
    assert_eq!(v.ime().expect("composing").serial(), 2);
    assert_eq!(invalidated(&w), vec![Some(row_rect(0))]);
    let r = paint_all(&mut v, &ed, true);
    assert_eq!(
        underlines(&r),
        vec![RectDip {
            x: 156.0,
            y: 50.0 + 20.0 - 2.0,
            w: 48.0,
            h: 2.0
        }]
    );
    let caret = fills(&r, LIGHT.caret);
    assert_eq!(caret[0].x, 140.0 + 16.0 + 48.0, "「ab日本語」の右端");
    // 2 文節：対象 2 DIP と未変換 1 DIP
    on_comp(
        &mut v,
        &ed,
        &w,
        comp("日本語です", &[(0, 9, true), (9, 15, false)], 9),
    );
    let u = underlines(&paint_all(&mut v, &ed, true));
    assert_eq!(u.len(), 2);
    assert_eq!((u[0].x, u[0].w, u[0].h), (156.0, 48.0, 2.0));
    assert_eq!((u[1].x, u[1].w, u[1].h), (204.0, 32.0, 1.0));
}

#[test]
fn u02_underline_thickness_follows_the_scale_with_a_one_pixel_floor() {
    let (mut v, ed, w) = setup_at("abc", 2);
    w.dpi.set(144); // 150%
    on_comp(
        &mut v,
        &ed,
        &w,
        comp("あい", &[(0, 3, false), (3, 6, true)], 6),
    );
    let u = underlines(&paint_all(&mut v, &ed, true));
    // 1 DIP＝1.5 px → 2 px＝1.333… DIP、2 DIP＝3 px＝2 DIP
    assert!((u[0].h - 2.0 / 1.5).abs() < 1e-4, "{}", u[0].h);
    assert!((u[1].h - 2.0).abs() < 1e-4);
}

#[test]
fn u03_char_rect_does_not_reshape() {
    let (mut v, ed, w) = setup_at("abc", 2);
    let s = Counting::new();
    v.on_ime_with(
        ImeEvent::Composition(comp("にほんご", &[(0, 12, false)], 12)),
        T1,
        &ed,
        &w,
        &s,
    );
    assert_eq!(s.ime.get(), 1, "Composition 1 回につき 1 回だけ整形");
    v.on_ime_with(
        ImeEvent::Composition(comp("日本語", &[(0, 9, true)], 9)),
        T1,
        &ed,
        &w,
        &s,
    );
    assert_eq!(s.ime.get(), 2);
    let before = s.all.get();
    for _ in 0..10 {
        let r = v.ime_char_rect(0).expect("composing");
        assert_eq!((r.x, r.y, r.h), (156.0, 50.0, 20.0), "x＝「ab」の右端");
        assert_eq!(v.ime_char_rect(3).expect("composing").x, 172.0, "2 文字目");
    }
    assert_eq!(s.all.get(), before, "ime_char_rect は整形しない");
    // 同じ serial のまま描き直しても IME の行は整形し直さない
    let mut r = RecordingRenderer::new();
    v.paint(
        &mut r,
        &s,
        &ed,
        &mut Highlighter::Plain,
        None,
        &LIGHT,
        full(),
        true,
    );
    v.paint(
        &mut r,
        &s,
        &ed,
        &mut Highlighter::Plain,
        None,
        &LIGHT,
        full(),
        true,
    );
    assert_eq!(s.ime.get(), 2);
}

#[test]
fn u04_commit_goes_to_the_owner_then_end_clears() {
    let (mut v, mut ed, w) = setup_at("abc", 2);
    on_comp(&mut v, &ed, &w, comp("日本語", &[(0, 9, true)], 9));
    let act = v.on_ime(ImeEvent::Commit("日本語".to_owned()), T1, &ed, &w);
    let ImeAction::Commit { owner, text } = act else {
        panic!("Commit のはず: {act:?}");
    };
    assert_eq!((owner, text.as_str()), (T1, "日本語"));
    assert!(v.is_composing(), "End まで消さない");
    // app が owner のタブへ入れる
    let out = v
        .edit_with(&mut ed, &w, |e| e.commit_ime(&text, Instant::now()))
        .expect("not read-only");
    assert!(out.text_changed);
    assert_eq!(line0(&ed), "ab日本語c");
    assert_eq!(v.on_ime(ImeEvent::End, T1, &ed, &w), ImeAction::None);
    assert!(!v.is_composing() && v.ime_owner().is_none());
    // 次の描画に変換中の文字列は残らない
    let r = paint_all(&mut v, &ed, true);
    assert!(underlines(&r).is_empty());
    assert!(shaped(&r).iter().any(|(t, ..)| t == "ab日本語c"));
}

#[test]
fn u04_commit_without_composition_goes_to_the_active_tab() {
    let (mut v, ed, w) = setup_at("abc", 2);
    let act = v.on_ime(ImeEvent::Commit("x".to_owned()), TabId(7), &ed, &w);
    assert_eq!(
        act,
        ImeAction::Commit {
            owner: TabId(7),
            text: "x".to_owned()
        }
    );
    assert!(!v.is_composing());
}

#[test]
fn u04_commit_then_new_composition_anchors_after_the_inserted_text() {
    let (mut v, mut ed, w) = setup_at("abc", 2);
    on_comp(&mut v, &ed, &w, comp("に", &[(0, 3, true)], 3));
    v.on_ime(ImeEvent::Commit("日".to_owned()), T1, &ed, &w);
    v.edit_with(&mut ed, &w, |e| e.commit_ime("日", Instant::now()))
        .expect("ok");
    // 同じメッセージで続きの変換が始まる
    on_comp(&mut v, &ed, &w, comp("ほ", &[(0, 3, true)], 3));
    let r = paint_all(&mut v, &ed, true);
    assert!(
        shaped(&r).iter().any(|(t, ..)| t == "ab日ほc"),
        "{:?}",
        shaped(&r)
    );
}

#[test]
fn u05_end_without_commit_leaves_the_content() {
    let (mut v, ed, w) = setup_at("abc", 2);
    on_comp(&mut v, &ed, &w, comp("に", &[(0, 3, false)], 3));
    w.invalidations.borrow_mut().clear();
    assert_eq!(v.on_ime(ImeEvent::End, T1, &ed, &w), ImeAction::None);
    assert!(!v.is_composing());
    assert_eq!(line0(&ed), "abc");
    assert_eq!(invalidated(&w), vec![Some(row_rect(0))]);
    // 何も無いときの End は何もしない
    w.invalidations.borrow_mut().clear();
    v.on_ime(ImeEvent::End, T1, &ed, &w);
    assert!(invalidated(&w).is_empty());
}

#[test]
fn u06_focus_loss_clears_the_composition_and_invalidates_the_line() {
    let (mut v, ed, w) = setup_at("abc", 2);
    on_comp(&mut v, &ed, &w, comp("日本語", &[(0, 9, true)], 9));
    w.invalidations.borrow_mut().clear();
    v.focus_changed(true, Some(&ed), &w);
    assert!(v.is_composing(), "フォーカスを得ても変わらない");
    v.focus_changed(false, Some(&ed), &w);
    assert!(v.ime_owner().is_none());
    assert_eq!(invalidated(&w), vec![Some(row_rect(0))]);
    assert_eq!(line0(&ed), "abc");
}

#[test]
fn u06_closing_the_owner_tab_clears_the_composition() {
    let (mut v, ed, w) = setup_at("abc", 2);
    on_comp(&mut v, &ed, &w, comp("に", &[(0, 3, false)], 3));
    v.ime_owner_closed(TabId(9));
    assert!(v.is_composing(), "別のタブが閉じても変わらない");
    v.ime_owner_closed(T1);
    assert!(!v.is_composing());
}

#[test]
fn u07_long_composition_scrolls_the_minimum_to_show_the_cursor() {
    let (mut v, mut ed, w) = setup("a".repeat(60).as_str());
    run(&mut v, &mut ed, &w, mv(MoveDir::LineEnd));
    assert_eq!(v.x_offset(), 0.0);
    w.invalidations.borrow_mut().clear();
    // 8 文字（16 DIP × 8 = 128）：カーソルの x＝480 + 128 = 608、右に 4 桁（32）の余白
    on_comp(
        &mut v,
        &ed,
        &w,
        comp("にほんごにほんご", &[(0, 24, false)], 24),
    );
    assert_eq!(v.x_offset(), 608.0 + 32.0 - 550.0);
    assert_eq!(
        invalidated(&w),
        vec![Some(RECT)],
        "横スクロールしたので全体"
    );
    // 見える範囲の中に収まる変換では動かない（カーソルが左へ戻っても最小量のまま）
    let o = v.x_offset();
    paint_all(&mut v, &ed, true);
    w.invalidations.borrow_mut().clear();
    on_comp(
        &mut v,
        &ed,
        &w,
        comp("にほんごにほんご", &[(0, 24, false)], 12),
    );
    assert_eq!(v.x_offset(), o);
    assert_eq!(invalidated(&w), vec![Some(row_rect(0))]);
    // 変換が終わったら、元の内容で範囲に収まる
    v.on_ime(ImeEvent::End, T1, &ed, &w);
    assert_eq!(v.x_offset(), 0.0);
}

#[test]
fn u08_selection_stays_and_the_text_is_inserted_at_the_head() {
    // 前向き（head が右）：選択は挿入位置の左
    let (mut v, mut ed, w) = setup("abc");
    for _ in 0..2 {
        run(
            &mut v,
            &mut ed,
            &w,
            EditCmd::Move {
                dir: MoveDir::Right,
                extend: true,
            },
        );
    }
    assert_eq!((ed.sel.anchor, ed.sel.head), (0, 2));
    on_comp(&mut v, &ed, &w, comp("に", &[(0, 3, false)], 3));
    assert_eq!(ed.sel.range(), 0..2, "選択は変えない");
    let r = paint_all(&mut v, &ed, true);
    assert!(shaped(&r).iter().any(|(t, ..)| t == "abにc"));
    assert_eq!(
        fills(&r, LIGHT.selection),
        vec![RectDip {
            x: 140.0,
            y: 50.0,
            w: 16.0,
            h: 20.0
        }]
    );
    // 後ろ向き（head が左）：「に」は選択の左に入り、選択は元の文字の上に残る
    let (mut v, mut ed, w) = setup_at("abc", 2);
    for _ in 0..2 {
        run(
            &mut v,
            &mut ed,
            &w,
            EditCmd::Move {
                dir: MoveDir::Left,
                extend: true,
            },
        );
    }
    assert_eq!((ed.sel.anchor, ed.sel.head), (2, 0));
    on_comp(&mut v, &ed, &w, comp("に", &[(0, 3, false)], 3));
    let r = paint_all(&mut v, &ed, true);
    assert!(shaped(&r).iter().any(|(t, ..)| t == "にabc"));
    assert_eq!(
        fills(&r, LIGHT.selection),
        vec![RectDip {
            x: 156.0,
            y: 50.0,
            w: 16.0,
            h: 20.0
        }]
    );
}

#[test]
fn ime_empty_composition_rules() {
    let (mut v, ed, w) = setup_at("abc", 2);
    // None＋空 → None のまま、何も無効化しない
    on_comp(&mut v, &ed, &w, comp("", &[], 0));
    assert!(!v.is_composing());
    assert!(invalidated(&w).is_empty());
    // Some＋空（BackSpace で全部消した）→ Some のまま、変換中の文字列なしで描く
    on_comp(&mut v, &ed, &w, comp("に", &[(0, 3, false)], 3));
    on_comp(&mut v, &ed, &w, comp("", &[], 0));
    assert!(v.is_composing());
    let r = paint_all(&mut v, &ed, true);
    assert!(shaped(&r).iter().any(|(t, ..)| t == "abc"));
    assert!(underlines(&r).is_empty());
    assert_eq!(v.ime_probe(), (0, ulide_core::fnv1a(b""), 0));
}

#[test]
fn ime_is_drawn_only_for_the_owner_tab() {
    let (mut v, ed, w) = setup_at("abc", 2);
    on_comp(&mut v, &ed, &w, comp("に", &[(0, 3, false)], 3));
    // 表示しているタブが変わった（owner は 1、表示は 2）：変換中の文字列は描かない
    v.load_view(&w, TabView::default(), 1, 2);
    let r = paint_all(&mut v, &ed, true);
    assert!(shaped(&r).iter().any(|(t, ..)| t == "abc"));
    assert!(underlines(&r).is_empty());
    assert!(v.ime_char_rect(0).is_none());
    assert!(v.is_composing(), "owner の変換は続く");
    // 戻ると描く
    v.load_view(&w, TabView::default(), 1, 1);
    let r = paint_all(&mut v, &ed, true);
    assert!(shaped(&r).iter().any(|(t, ..)| t == "abにc"));
}

#[test]
fn ime_probe_exposes_length_hash_and_cursor_only() {
    let (mut v, ed, w) = setup_at("abc", 2);
    assert_eq!(v.ime_probe(), (0, 0, 0));
    on_comp(&mut v, &ed, &w, comp("にほんご", &[(0, 12, false)], 6));
    assert_eq!(
        v.ime_probe(),
        (12, ulide_core::fnv1a("にほんご".as_bytes()), 6)
    );
}

#[test]
fn caret_rects_follow_the_caret_and_the_composition_cursor() {
    let (mut v, ed, w) = setup_at("abc", 2);
    let (caret, line) = v.caret_rects(&ed, &FakeShaper);
    assert_eq!(
        caret,
        RectDip {
            x: 156.0,
            y: 50.0,
            w: CARET_W,
            h: 20.0
        }
    );
    assert_eq!(
        line,
        RectDip {
            x: 140.0,
            y: 50.0,
            w: 550.0,
            h: 20.0
        }
    );
    on_comp(&mut v, &ed, &w, comp("にほ", &[(0, 6, false)], 3));
    let (caret, line2) = v.caret_rects(&ed, &FakeShaper);
    assert_eq!(caret.x, 156.0 + 16.0, "comp.cursor の位置");
    assert_eq!(line2, line);
}

#[test]
fn context_menu_hit_is_a_right_down_in_the_text_area() {
    let (v, _, _) = setup("abc");
    let right = |kind, p| MouseEvent {
        button: MouseButton::Right,
        ..mouse(kind, p, 0)
    };
    assert!(v.wants_context_menu(&right(MouseKind::Down, pt(300.0, 100.0))));
    assert!(!v.wants_context_menu(&right(MouseKind::Up, pt(300.0, 100.0))));
    assert!(!v.wants_context_menu(&mouse(MouseKind::Down, pt(300.0, 100.0), 0)));
    // ガター・スクロールバー・範囲外は対象外
    assert!(!v.wants_context_menu(&right(MouseKind::Down, pt(110.0, 100.0))));
    assert!(!v.wants_context_menu(&right(MouseKind::Down, pt(695.0, 100.0))));
    assert!(!v.wants_context_menu(&right(MouseKind::Down, pt(10.0, 10.0))));
}

// ---- 構文ハイライト（単位 #6：V10〜V20、T018。contracts/core-syntax.md §5） ----

use crate::theme::{DARK, Theme};
use std::path::Path;
use ulide_platform::ui::Color as Col;

fn rs_hl(ed: &EditorState) -> Highlighter {
    Highlighter::for_path(Some(Path::new("a.rs")), ed.buffer.revision())
}

fn paint_hl(
    v: &mut EditorView,
    ed: &EditorState,
    hl: &mut Highlighter,
    theme: &Theme,
) -> RecordingRenderer {
    let mut r = RecordingRenderer::new();
    v.paint(&mut r, &FakeShaper, ed, hl, None, theme, full(), true);
    r
}

type BodyLine = (String, Col, Vec<(u32, u32, Col)>);

/// 本文の行（x が本文の左端以降のもの：横スクロールなし）の（テキスト、既定の色、色の範囲）。
fn body(r: &RecordingRenderer) -> Vec<BodyLine> {
    r.ops
        .iter()
        .filter_map(|op| match op {
            DrawOp::DrawShaped {
                text,
                origin,
                c,
                runs,
                ..
            } if origin.x >= 140.0 => Some((
                text.clone(),
                *c,
                runs.iter().map(|x| (x.from, x.to, x.color)).collect(),
            )),
            _ => None,
        })
        .collect()
}

fn runs_of(r: &RecordingRenderer, text: &str) -> Vec<(u32, u32, Col)> {
    let all: Vec<_> = body(r).into_iter().filter(|b| b.0 == text).collect();
    assert_eq!(all.len(), 1, "{text:?} は 1 回描かれる");
    all[0].2.clone()
}

const SAMPLE: &str = "fn main() {}\nlet s = \"a\";\nlet c = 'x';\n// hi\nlet n = 12;";

fn ten_fns() -> String {
    ["fn a() {}"; 10].join("\n")
}

fn click(v: &mut EditorView, ed: &mut EditorState, w: &FakeWindow, line: usize, col: usize) {
    let pos = ed.buffer.line_start(line) + col;
    run(
        v,
        ed,
        w,
        EditCmd::Mouse {
            pos,
            clicks: 1,
            shift: false,
        },
    );
}

/// 編集して、`after_edit_syntax` まで行う。
fn edit_syn(
    v: &mut EditorView,
    ed: &mut EditorState,
    hl: &mut Highlighter,
    w: &FakeWindow,
    cmd: EditCmd,
) -> EditOutcome {
    let out = run(v, ed, w, cmd);
    v.after_edit_syntax(hl, ed, &out, w);
    out
}

/// 今の `hl` で描いた結果が、同じ内容を新しい `Highlighter` で描いた結果と同じ。
fn assert_matches_fresh(v: &mut EditorView, ed: &EditorState, hl: &mut Highlighter, what: &str) {
    let a = body(&paint_hl(v, ed, hl, &LIGHT));
    let b = body(&paint_hl(v, ed, &mut rs_hl(ed), &LIGHT));
    assert_eq!(a, b, "{what}");
}

#[test]
fn v10_rust_tab_draws_five_colors_over_the_default_fg() {
    let (mut v, ed, _w) = setup(SAMPLE);
    let mut hl = rs_hl(&ed);
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    let t = &LIGHT;
    let lines = body(&r);
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|l| l.1 == t.fg), "default＝fg");
    assert_eq!(runs_of(&r, "fn main() {}"), vec![(0, 2, t.syntax_keyword)]);
    assert_eq!(
        runs_of(&r, "let s = \"a\";"),
        vec![(0, 3, t.syntax_keyword), (8, 11, t.syntax_string)]
    );
    assert_eq!(
        runs_of(&r, "let c = 'x';"),
        vec![(0, 3, t.syntax_keyword), (8, 11, t.syntax_char)]
    );
    assert_eq!(runs_of(&r, "// hi"), vec![(0, 5, t.syntax_comment)]);
    assert_eq!(
        runs_of(&r, "let n = 12;"),
        vec![(0, 3, t.syntax_keyword), (8, 10, t.syntax_number)]
    );
    // Plain の範囲は無い（`fg` の run は出さない）
    assert!(lines.iter().flat_map(|l| &l.2).all(|x| x.2 != t.fg));
    assert!(v.syntax_pending().is_none());
}

#[test]
fn v11_plain_tab_has_no_runs_and_no_syntax_work() {
    let (mut v, ed, w) = setup(SAMPLE);
    let mut hl = Highlighter::Plain;
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    let lines = body(&r);
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|l| l.2.is_empty()), "runs は常に空");
    // 予算が 0 でも何も起きない（Plain は構文の処理をしない）
    v.set_syntax_budget_lines(Some(0));
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    assert!(body(&r).iter().all(|l| l.2.is_empty()));
    assert!(v.syntax_pending().is_none());
    v.schedule_syntax(&w);
    assert_eq!(w.waker.wake_count(), 0);
    assert!(w.timer_log.borrow().is_empty());
    assert_eq!(v.spans_buf.capacity(), 0, "Plain は作業用の領域も使わない");
    assert_eq!(v.runs_buf.capacity(), 0);
}

#[test]
fn v12_control_symbol_is_inside_the_string_run() {
    let (mut v, ed, _w) = setup("\"a\0b\"");
    let mut hl = rs_hl(&ed);
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    let lines = body(&r);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].0.len(), 7, "NUL は記号（3 バイト）");
    assert_eq!(lines[0].2, vec![(0, 7, LIGHT.syntax_string)]);
}

#[test]
fn v13_long_line_runs_are_relative_to_the_window() {
    let text = format!("{}\"{}\"", "a".repeat(3000), "b".repeat(3000));
    let (mut v, ed, w) = setup(&text);
    let mut hl = rs_hl(&ed);
    // 横にスクロールして、文字列の開始（3000 バイト）が窓の中ほどに来るようにする
    v.scroll_to(&ed, &w, 0, 3000.0 * 8.0);
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    let long: Vec<_> = r
        .ops
        .iter()
        .filter_map(|op| match op {
            DrawOp::DrawShaped { text, runs, .. } if text.len() > 100 => {
                Some((text.clone(), runs.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(long.len(), 1);
    let (shown, runs) = &long[0];
    assert!(shown.len() < text.len(), "窓だけを整形する");
    assert_eq!(runs.len(), 1);
    let (from, to) = (runs[0].from as usize, runs[0].to as usize);
    assert_eq!(runs[0].color, LIGHT.syntax_string);
    assert!(from > 0, "文字列の途中から：窓の先頭からの相対");
    assert_eq!(shown.as_bytes()[from], b'"', "範囲の先頭は開きの引用符");
    // 窓の外へ出る文字列は、窓の末尾で切り捨てる（行末の引用符は窓の外）
    assert_eq!(to, shown.len());
}

#[test]
fn v14_selection_does_not_change_runs() {
    let (mut v, mut ed, w) = setup(SAMPLE);
    let mut hl = rs_hl(&ed);
    let plain = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    run(&mut v, &mut ed, &w, EditCmd::SelectAll);
    let sel = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    assert!(
        sel.ops
            .iter()
            .any(|op| matches!(op, DrawOp::FillRect { c, .. } if *c == LIGHT.selection)),
        "背景は selection"
    );
    assert_eq!(body(&plain), body(&sel));
    assert!(body(&sel).iter().any(|l| !l.2.is_empty()));
}

#[test]
fn v15_block_comment_open_invalidates_to_the_bottom() {
    let (mut v, mut ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    click(&mut v, &mut ed, &w, 2, 0);
    w.invalidations.borrow_mut().clear();
    let out = run(&mut v, &mut ed, &w, ins("/*"));
    let n = w.invalidations.borrow().len();
    v.after_edit_syntax(&mut hl, &ed, &out, &w);
    let added: Vec<_> = w.invalidations.borrow()[n..].to_vec();
    assert_eq!(added.len(), 1, "行 3 から下を 1 つの矩形で");
    let r = added[0].expect("rect");
    assert_eq!(r.y, 50.0 + 3.0 * 20.0, "編集した行の次の行から");
    assert_eq!(r.bottom(), 50.0 + 20.0 * 20.0, "表示の下端まで");
    // 編集した行そのものは `apply` が無効化している
    let applied: Vec<_> = w.invalidations.borrow()[..n].to_vec();
    assert!(applied.iter().flatten().any(|r| r.y == 50.0 + 2.0 * 20.0));
    // 描き直した結果は「開き直した」結果と同じで、下の行は全部コメント
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    assert_matches_fresh(&mut v, &ed, &mut hl, "after /*");
    assert_eq!(
        body(&r)
            .iter()
            .filter(|l| l.2 == vec![(0, 9, LIGHT.syntax_comment)])
            .count(),
        7
    );
}

#[test]
fn v15_unknown_settle_invalidates_from_the_edit() {
    let (mut v, mut ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    click(&mut v, &mut ed, &w, 2, 0);
    // 予算 0 行：後続の確認ができない → 変更の先頭（行 2）から下を無効化
    v.set_syntax_budget_lines(Some(0));
    let out = run(&mut v, &mut ed, &w, ins("/*"));
    let n = w.invalidations.borrow().len();
    v.after_edit_syntax(&mut hl, &ed, &out, &w);
    let added: Vec<_> = w.invalidations.borrow()[n..].to_vec();
    assert_eq!(added.len(), 1);
    let r = added[0].expect("rect");
    assert_eq!(r.y, 50.0 + 2.0 * 20.0);
    assert_eq!(r.bottom(), 50.0 + 20.0 * 20.0);
    v.set_syntax_budget_lines(None);
    assert_matches_fresh(&mut v, &ed, &mut hl, "unknown settle");
}

#[test]
fn v16_mid_token_edit_invalidates_only_its_own_row() {
    let (mut v, mut ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    click(&mut v, &mut ed, &w, 2, 1);
    let out = run(&mut v, &mut ed, &w, ins("x"));
    let n = w.invalidations.borrow().len();
    v.after_edit_syntax(&mut hl, &ed, &out, &w);
    assert_eq!(
        w.invalidations.borrow().len(),
        n,
        "追加の無効化なし（単位 #2 と同じ）"
    );
    assert_matches_fresh(&mut v, &ed, &mut hl, "after x");
    // 内容が変わらないコマンドでも何もしない
    let out = run(&mut v, &mut ed, &w, mv(MoveDir::Left));
    let n = w.invalidations.borrow().len();
    v.after_edit_syntax(&mut hl, &ed, &out, &w);
    assert_eq!(w.invalidations.borrow().len(), n);
}

#[test]
fn v17_budget_zero_paints_plain_then_continue_invalidates_the_rows() {
    let (mut v, ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    v.set_syntax_budget_lines(Some(0));
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    let lines = body(&r);
    assert_eq!(
        lines[0].2,
        vec![(0, 2, LIGHT.syntax_keyword)],
        "行 0 は開始状態が既知"
    );
    assert!(
        lines[1..].iter().all(|l| l.2.is_empty()),
        "予算切れの行はプレーン"
    );
    assert_eq!(v.syntax_pending(), Some((1, 9)));
    v.schedule_syntax(&w);
    v.schedule_syntax(&w);
    assert_eq!(w.waker.wake_count(), 1, "予約は 1 回");
    assert!(w.timer_log.borrow().is_empty());
    // notified → continue_syntax
    v.set_syntax_budget_lines(None);
    w.invalidations.borrow_mut().clear();
    v.continue_syntax(&mut hl, &ed, &w);
    assert_eq!(v.syntax_pending(), None);
    let inv = w.invalidations.borrow().clone();
    assert_eq!(inv.len(), 1);
    let rr = inv[0].expect("rect");
    assert_eq!((rr.y, rr.h), (50.0 + 20.0, 9.0 * 20.0));
    assert_eq!(w.waker.wake_count(), 1, "続きの予約は 0 回");
    assert!(w.timer_log.borrow().is_empty());
    // 描き直すと全部色が付く
    let r = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    assert!(body(&r).iter().all(|l| l.2.len() == 1));
    assert!(v.syntax_pending().is_none());
}

#[test]
fn v17_continue_that_cannot_finish_wakes_again() {
    let (mut v, ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    v.set_syntax_budget_lines(Some(0));
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    v.schedule_syntax(&w);
    assert_eq!(w.waker.wake_count(), 1);
    // 4 行ずつ：行 9 の開始状態には 9 行の解析が要る（4 + 4 + 1）
    v.set_syntax_budget_lines(Some(4));
    w.invalidations.borrow_mut().clear();
    for i in 1..=2 {
        v.continue_syntax(&mut hl, &ed, &w);
        assert_eq!(v.syntax_pending(), Some((1, 9)), "まだ続く");
        assert_eq!(w.waker.wake_count(), 1 + i, "再び予約");
    }
    assert!(w.invalidations.borrow().is_empty());
    v.continue_syntax(&mut hl, &ed, &w);
    assert_eq!(v.syntax_pending(), None);
    assert_eq!(w.waker.wake_count(), 3);
    assert_eq!(w.invalidations.borrow().len(), 1);
}

#[test]
fn v18_input_pending_uses_the_timer_instead_of_wake() {
    let (mut v, ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    v.set_syntax_budget_lines(Some(0));
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    w.input_pending.set(true);
    v.schedule_syntax(&w);
    v.schedule_syntax(&w);
    assert_eq!(w.waker.wake_count(), 0, "wake ではなく");
    assert_eq!(*w.timers.borrow(), vec![(TIMER_SYNTAX, 1)]);
    assert!(v.syntax_timer_on());
    // 入力が待っている間は notified が来ても解析せず、タイマーも増やさない
    v.set_syntax_budget_lines(None);
    w.invalidations.borrow_mut().clear();
    v.continue_syntax(&mut hl, &ed, &w);
    assert_eq!(v.syntax_pending(), Some((1, 9)));
    assert_eq!(*w.timer_log.borrow(), vec![(TIMER_SYNTAX, true)]);
    assert!(w.invalidations.borrow().is_empty());
    assert_eq!(w.waker.wake_count(), 0);
    // 入力が済んでタイマーが鳴る：kill_timer → 続き
    w.input_pending.set(false);
    assert!(v.on_syntax_timer(TIMER_SYNTAX, &mut hl, &ed, &w));
    assert_eq!(
        *w.timer_log.borrow(),
        vec![(TIMER_SYNTAX, true), (TIMER_SYNTAX, false)]
    );
    assert!(w.timers.borrow().is_empty());
    assert!(!v.syntax_timer_on());
    assert_eq!(v.syntax_pending(), None);
    assert_eq!(w.invalidations.borrow().len(), 1);
    assert_eq!(w.waker.wake_count(), 0);
    // 自動スクロールのタイマーは扱わない
    assert!(!v.on_syntax_timer(AUTOSCROLL_TIMER, &mut hl, &ed, &w));
}

#[test]
fn v18_timer_while_input_is_still_pending_rearms_once() {
    let (mut v, ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    v.set_syntax_budget_lines(Some(0));
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    w.input_pending.set(true);
    v.schedule_syntax(&w);
    v.set_syntax_budget_lines(None);
    // 入力がまだ待っていて、タイマーが鳴った：解析せずに（一度だけ使うので）タイマーを張り直す
    assert!(v.on_syntax_timer(TIMER_SYNTAX, &mut hl, &ed, &w));
    assert_eq!(
        *w.timer_log.borrow(),
        vec![
            (TIMER_SYNTAX, true),
            (TIMER_SYNTAX, false),
            (TIMER_SYNTAX, true)
        ]
    );
    assert_eq!(v.syntax_pending(), Some((1, 9)));
    // 入力が無くなって notified が来たら、解析してタイマーを止める
    w.input_pending.set(false);
    v.continue_syntax(&mut hl, &ed, &w);
    assert!(!v.syntax_timer_on());
    assert!(w.timers.borrow().is_empty());
    assert_eq!(v.syntax_pending(), None);
    assert_eq!(w.waker.wake_count(), 0);
}

#[test]
fn v19_idle_after_completion_calls_nothing() {
    let (mut v, ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    v.set_syntax_budget_lines(Some(0));
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    v.schedule_syntax(&w);
    v.set_syntax_budget_lines(None);
    v.continue_syntax(&mut hl, &ed, &w);
    assert!(v.syntax_pending().is_none());
    let wakes = w.waker.wake_count();
    w.invalidations.borrow_mut().clear();
    w.timer_log.borrow_mut().clear();
    for _ in 0..5 {
        paint_hl(&mut v, &ed, &mut hl, &LIGHT);
        v.schedule_syntax(&w);
        v.continue_syntax(&mut hl, &ed, &w);
    }
    let out = EditOutcome::default();
    v.after_edit_syntax(&mut hl, &ed, &out, &w);
    assert_eq!(w.waker.wake_count(), wakes, "wake 0 回");
    assert!(
        w.timer_log.borrow().is_empty(),
        "set_timer・kill_timer 0 回"
    );
    assert!(w.invalidations.borrow().is_empty(), "invalidate 0 回");
}

#[test]
fn v20_theme_switch_changes_run_colors() {
    let (mut v, ed, _w) = setup(SAMPLE);
    let mut hl = rs_hl(&ed);
    let l = paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    let d = paint_hl(&mut v, &ed, &mut hl, &DARK);
    assert_eq!(runs_of(&l, "// hi"), vec![(0, 5, LIGHT.syntax_comment)]);
    assert_eq!(runs_of(&d, "// hi"), vec![(0, 5, DARK.syntax_comment)]);
    assert_eq!(
        runs_of(&d, "let s = \"a\";"),
        vec![(0, 3, DARK.syntax_keyword), (8, 11, DARK.syntax_string)]
    );
    assert!(body(&d).iter().all(|l| l.1 == DARK.fg));
}

#[test]
fn highlighter_swap_and_document_reset_drop_the_pending_state() {
    let (mut v, ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    v.set_syntax_budget_lines(Some(0));
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    w.input_pending.set(true);
    v.schedule_syntax(&w);
    assert!(v.syntax_timer_on());
    w.invalidations.borrow_mut().clear();
    v.set_highlighter_changed(&w);
    assert_eq!(v.syntax_pending(), None);
    assert!(!v.syntax_timer_on());
    assert_eq!(w.timer_log.borrow().last(), Some(&(TIMER_SYNTAX, false)));
    assert_eq!(*w.invalidations.borrow(), vec![Some(v.text_rect())]);
    // 文書の差し替え（タブの切り替え）でも同じ
    w.input_pending.set(false);
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    v.schedule_syntax(&w);
    assert!(v.syntax_pending().is_some());
    v.load_view(&w, TabView::default(), 10, 2);
    assert_eq!(v.syntax_pending(), None);
    assert!(!v.syntax_timer_on());
    // 予約の印が無いので、次に予算切れになれば新しく予約する
    let before = w.waker.wake_count();
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    v.schedule_syntax(&w);
    assert_eq!(w.waker.wake_count(), before + 1);
}

#[test]
fn t018_undo_redo_and_multiline_paste_match_a_fresh_highlighter() {
    let text = "fn a() {}\nlet s = \"x\";\n// c\nlet n = 1;\nfn b() {}\nlet t = 'y';\nfn c() {}\nlet u = 2;";
    let (mut v, mut ed, w) = setup(text);
    let mut hl = rs_hl(&ed);
    assert_matches_fresh(&mut v, &ed, &mut hl, "initial");
    click(&mut v, &mut ed, &w, 1, 0);
    edit_syn(&mut v, &mut ed, &mut hl, &w, ins("/*"));
    assert_matches_fresh(&mut v, &ed, &mut hl, "insert /*");
    click(&mut v, &mut ed, &w, 3, 0);
    edit_syn(&mut v, &mut ed, &mut hl, &w, ins("*/"));
    assert_matches_fresh(&mut v, &ed, &mut hl, "insert */");
    click(&mut v, &mut ed, &w, 4, 0);
    edit_syn(&mut v, &mut ed, &mut hl, &w, ins("\""));
    assert_matches_fresh(&mut v, &ed, &mut hl, "insert quote");
    edit_syn(&mut v, &mut ed, &mut hl, &w, EditCmd::DeleteBack);
    assert_matches_fresh(&mut v, &ed, &mut hl, "delete quote");
    for (i, c) in [EditCmd::Undo, EditCmd::Undo, EditCmd::Redo, EditCmd::Redo]
        .into_iter()
        .enumerate()
    {
        edit_syn(&mut v, &mut ed, &mut hl, &w, c);
        assert_matches_fresh(&mut v, &ed, &mut hl, &format!("undo/redo {i}"));
    }
    click(&mut v, &mut ed, &w, 0, 0);
    edit_syn(&mut v, &mut ed, &mut hl, &w, ins("/* a\nb */\n\"q\nr\""));
    assert_matches_fresh(&mut v, &ed, &mut hl, "multi-line paste");
    for i in 0..3 {
        edit_syn(&mut v, &mut ed, &mut hl, &w, EditCmd::Undo);
        assert_matches_fresh(&mut v, &ed, &mut hl, &format!("undo {i}"));
    }
    // 全選択して置き換える
    run(&mut v, &mut ed, &w, EditCmd::SelectAll);
    edit_syn(&mut v, &mut ed, &mut hl, &w, ins("/*\n\n\nfn z"));
    assert_matches_fresh(&mut v, &ed, &mut hl, "replace all");
}

#[test]
fn edits_without_notification_are_still_correct_by_revision_check() {
    // R-04：`after_edit_syntax` を呼び忘れても、revision の照合で作り直される
    let (mut v, mut ed, w) = setup(&ten_fns());
    let mut hl = rs_hl(&ed);
    paint_hl(&mut v, &ed, &mut hl, &LIGHT);
    click(&mut v, &mut ed, &w, 2, 0);
    run(&mut v, &mut ed, &w, ins("/*")); // 通知しない
    assert_matches_fresh(&mut v, &ed, &mut hl, "no notification");
}

// ---- 単位 #7：検索の強調（V01〜V07。ui-findbar.md §4） ----

use crate::overlays::FindHighlights;
use ulide_core::search::MatchRange;

fn mr(start: usize, end: usize) -> MatchRange {
    MatchRange {
        start: start as u32,
        end: end as u32,
    }
}

fn paint_find(
    v: &mut EditorView,
    ed: &EditorState,
    ranges: &[MatchRange],
    current: Option<usize>,
) -> RecordingRenderer {
    let mut r = RecordingRenderer::new();
    v.paint(
        &mut r,
        &FakeShaper,
        ed,
        &mut Highlighter::Plain,
        Some(FindHighlights { ranges, current }),
        &LIGHT,
        full(),
        true,
    );
    r
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectDip {
    RectDip { x, y, w, h }
}

fn index_of(r: &RecordingRenderer, f: impl Fn(&DrawOp) -> bool) -> usize {
    r.ops.iter().position(f).expect("op")
}

#[test]
fn v01_match_backgrounds_use_the_mix_and_come_before_the_text() {
    // 行 0 は "x"（現在行）、行 1 に 2 件、行 2 に 1 件
    let (mut v, ed, _w) = setup("x\nab ab\nab");
    let ranges = [mr(2, 4), mr(5, 7), mr(8, 10)];
    let r = paint_find(&mut v, &ed, &ranges, None);
    let mix = LIGHT.find_match_bg(LIGHT.bg);
    assert_eq!(mix, Color(0xD6EBFF));
    assert_eq!(
        fills(&r, mix),
        [
            rect(140.0, 70.0, 16.0, 20.0),
            rect(164.0, 70.0, 16.0, 20.0),
            rect(140.0, 90.0, 16.0, 20.0),
        ]
    );
    let first_fill = index_of(&r, |o| matches!(o, DrawOp::FillRect { c, .. } if *c == mix));
    let text = index_of(
        &r,
        |o| matches!(o, DrawOp::DrawShaped { text, .. } if text == "ab ab"),
    );
    assert!(first_fill < text, "一致の背景は本文より前");
}

#[test]
fn v02_match_on_the_current_line_mixes_with_current_line() {
    let (mut v, ed, _w) = setup("ab ab\nx");
    let r = paint_find(&mut v, &ed, &[mr(0, 2), mr(3, 5)], None);
    let mix = LIGHT.find_match_bg(LIGHT.current_line);
    assert_eq!(mix, Color(0xD1E7FD));
    assert_eq!(
        fills(&r, mix),
        [rect(140.0, 50.0, 16.0, 20.0), rect(164.0, 50.0, 16.0, 20.0)]
    );
    assert!(fills(&r, LIGHT.find_match_bg(LIGHT.bg)).is_empty());
}

#[test]
fn v03_current_match_gets_a_one_dip_focus_border_frame_after_the_text() {
    let (mut v, ed, _w) = setup("x\nab ab");
    let r = paint_find(&mut v, &ed, &[mr(2, 4), mr(5, 7)], Some(1));
    let frames: Vec<_> = r
        .ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::StrokeRect { r, c, width } => Some((*r, *c, *width)),
            _ => None,
        })
        .collect();
    assert_eq!(
        frames,
        [(rect(164.0, 70.0, 16.0, 20.0), LIGHT.focus_border, 1.0)]
    );
    let text = index_of(
        &r,
        |o| matches!(o, DrawOp::DrawShaped { text, .. } if text == "ab ab"),
    );
    let frame = index_of(&r, |o| matches!(o, DrawOp::StrokeRect { .. }));
    assert!(text < frame, "枠は本文より後");
    // 現在の一致が無ければ枠は無い
    let r = paint_find(&mut v, &ed, &[mr(2, 4)], None);
    assert!(!r.ops.iter().any(|o| matches!(o, DrawOp::StrokeRect { .. })));
}

#[test]
fn v04_matches_outside_the_viewport_draw_nothing() {
    let (mut v, ed, _w) = setup(&lines(100));
    // 行 90（1 行 2 バイト："x\n"）に一致。表示は先頭 20 行
    let at = ed.buffer.line_start(90);
    let r = paint_find(&mut v, &ed, &[mr(at, at + 1)], Some(0));
    assert!(fills(&r, LIGHT.find_match_bg(LIGHT.bg)).is_empty());
    assert!(fills(&r, LIGHT.find_match_bg(LIGHT.current_line)).is_empty());
    assert!(!r.ops.iter().any(|o| matches!(o, DrawOp::StrokeRect { .. })));
}

#[test]
fn v05_none_and_empty_ranges_give_the_same_commands() {
    let (mut v, ed, _w) = setup("ab ab\nab");
    let none = paint_all(&mut v, &ed, true);
    let empty = paint_find(&mut v, &ed, &[], None);
    assert_eq!(none.ops, empty.ops);
    let empty_cur = paint_find(&mut v, &ed, &[], Some(0));
    assert_eq!(none.ops, empty_cur.ops);
}

/// 縦スクロールバーの溝（`rect = (100, 50, 600, 410)`：x 690、y 50、幅 10、高さ 400）の目印。
fn markers(r: &RecordingRenderer) -> Vec<RectDip> {
    fills(r, LIGHT.focus_border)
        .into_iter()
        .filter(|b| b.x == 690.0 && b.w == 2.0 && b.h == 2.0)
        .collect()
}

#[test]
fn v06_scrollbar_markers_are_proportional_to_the_line() {
    let (mut v, ed, _w) = setup(&lines(1000));
    let ranges: Vec<MatchRange> = [10, 500, 990]
        .iter()
        .map(|&l| {
            let at = ed.buffer.line_start(l);
            mr(at, at + 1)
        })
        .collect();
    let r = paint_find(&mut v, &ed, &ranges, None);
    // 溝の高さ 400 → 200 帯（1 帯＝5 行）。帯 k の y ＝ 50 + 2k
    let ys: Vec<f32> = markers(&r).iter().map(|b| b.y).collect();
    assert_eq!(ys, [54.0, 250.0, 446.0]);
    // 目印は溝の描画（つまみ）より後
    let thumb = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { c, r } if *c == LIGHT.line_number && r.x == 692.0),
    );
    let mk = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { c, r } if *c == LIGHT.focus_border && r.x == 690.0 && r.w == 2.0),
    );
    assert!(thumb < mk);
    // 検索なしなら目印は無い
    assert!(markers(&paint_all(&mut v, &ed, true)).is_empty());
}

#[test]
fn v06b_painted_thumb_leaves_the_marker_band_free_but_vthumb_is_full_width() {
    let (mut v, ed, _w) = setup(&lines(1000));
    let at = ed.buffer.line_start(10);
    let r = paint_find(&mut v, &ed, &[mr(at, at + 1)], None);
    let full = v.vthumb(1000);
    assert_eq!((full.x, full.w), (690.0, 10.0), "当たり判定は全幅");
    let thumb = fills(&r, LIGHT.line_number)
        .into_iter()
        .find(|t| t.x >= 690.0 && t.h == full.h)
        .unwrap();
    assert_eq!((thumb.x, thumb.w), (692.0, 8.0));
    let mk = markers(&r);
    assert!(!mk.is_empty());
    for m in mk {
        assert!(m.x + m.w <= thumb.x, "目印とつまみは横に重ならない");
    }
}

#[test]
fn v07_marker_draws_are_bounded_by_the_groove_height() {
    let (mut v, ed, _w) = setup(&lines(100_000));
    let ranges: Vec<MatchRange> = (0..100_000)
        .map(|l| {
            let at = ed.buffer.line_start(l);
            mr(at, at + 1)
        })
        .collect();
    let r = paint_find(&mut v, &ed, &ranges, Some(0));
    let n = markers(&r).len();
    assert!(n > 0 && n <= 200, "{n}");
}

#[test]
fn long_line_highlights_stay_inside_the_text_area() {
    let (mut v, ed, _w) = setup(&"ab".repeat(3000));
    let ranges: Vec<MatchRange> = (0..3000).map(|i| mr(i * 2, i * 2 + 1)).collect();
    let r = paint_find(&mut v, &ed, &ranges, None);
    let mix = LIGHT.find_match_bg(LIGHT.current_line); // 行 0 が現在行
    let f = fills(&r, mix);
    assert!(!f.is_empty() && f.len() <= 40, "{}", f.len());
    assert!(f.iter().all(|b| b.x >= 140.0 && b.x + b.w <= 690.0));
}

// ---- Git ガター差分（単位 #21、T016、contracts/ui-app.md §3.3） ----

fn hunk(kind: HunkKind, start: usize, count: usize) -> DiffHunk {
    DiffHunk { kind, start, count }
}

fn paint_git(
    v: &mut EditorView,
    ed: &EditorState,
    hunks: &[DiffHunk],
    theme: &Theme,
    dirty: RectDip,
    focused: bool,
) -> RecordingRenderer {
    let mut r = RecordingRenderer::new();
    v.paint_with_git(
        &mut r,
        &FakeShaper,
        ed,
        &mut Highlighter::Plain,
        None,
        hunks,
        theme,
        dirty,
        focused,
    );
    r
}

#[test]
fn git_gutter_width_is_unchanged_and_empty_hunks_match_paint() {
    let hunks = [
        hunk(HunkKind::Deleted, 0, 0),
        hunk(HunkKind::Added, 1, 3),
        hunk(HunkKind::Modified, 5, 2),
        hunk(HunkKind::Deleted, 8, 0),
    ];
    for (n, expected_w) in [(10usize, 40.0f32), (1000, 48.0)] {
        let (mut v, ed, _w) = setup(&lines(n));
        let before_w = v.gutter_width();
        assert_eq!(before_w, expected_w);
        let plain = paint_all(&mut v, &ed, true);
        let empty = paint_git(&mut v, &ed, &[], &LIGHT, full(), true);
        assert_eq!(plain.ops, empty.ops, "空ハンクは通常 paint と完全一致");
        let _with = paint_git(&mut v, &ed, &hunks, &LIGHT, full(), true);
        assert_eq!(v.gutter_width(), before_w, "ガター幅は不変（{n} 行）");
    }
}

#[test]
fn git_gutter_draws_added_modified_and_deleted_in_light_and_dark() {
    let (mut v, ed, _w) = setup(&lines(10));
    let hunks = [
        hunk(HunkKind::Deleted, 0, 0),
        hunk(HunkKind::Added, 1, 2),
        hunk(HunkKind::Modified, 4, 1),
        hunk(HunkKind::Deleted, 6, 0),
    ];
    // rect = (100, 50, 600, 410), gutter_w = 40, line_h = 20
    // bar x = 100 + 40 - 4 = 136, w = 3, h = 20
    // del x = 100 + 40 - 6 = 134, w = 5, h = 3
    for theme in [&LIGHT, &DARK] {
        let r = paint_git(&mut v, &ed, &hunks, theme, full(), true);
        assert_eq!(
            fills(&r, theme.git_added),
            vec![rect(136.0, 70.0, 3.0, 20.0), rect(136.0, 90.0, 3.0, 20.0)]
        );
        assert_eq!(
            fills(&r, theme.git_gutter_modified),
            vec![rect(136.0, 130.0, 3.0, 20.0)]
        );
        assert_eq!(
            fills(&r, theme.git_deleted),
            vec![
                rect(134.0, 50.0, 5.0, 3.0),         // start == 0: 0 行目の上端
                rect(134.0, 150.0 + 17.0, 5.0, 3.0), // start == 6: 5 行目の下端
            ]
        );
    }
}

#[test]
fn git_gutter_deleted_markers_draw_after_bars_on_same_line() {
    let (mut v, ed, _w) = setup(&lines(10));
    let hunks = [
        hunk(HunkKind::Deleted, 0, 0),
        hunk(HunkKind::Added, 0, 1),
        hunk(HunkKind::Deleted, 1, 0),
        hunk(HunkKind::Modified, 2, 2),
        hunk(HunkKind::Deleted, 4, 0),
    ];
    let r = paint_git(&mut v, &ed, &hunks, &LIGHT, full(), true);
    let added_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_added && *r == rect(136.0, 50.0, 3.0, 20.0)),
    );
    let del_top_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_deleted && *r == rect(134.0, 50.0, 5.0, 3.0)),
    );
    let del_bot0_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_deleted && *r == rect(134.0, 67.0, 5.0, 3.0)),
    );
    assert!(added_idx < del_top_idx, "削除上端印は追加帯より後");
    assert!(added_idx < del_bot0_idx, "削除下端印は追加帯より後");

    let mod3_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_gutter_modified && *r == rect(136.0, 110.0, 3.0, 20.0)),
    );
    let del_bot3_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_deleted && *r == rect(134.0, 127.0, 5.0, 3.0)),
    );
    assert!(mod3_idx < del_bot3_idx, "削除下端印は変更帯より後");
}

#[test]
fn git_gutter_offscreen_and_outside_dirty_emit_zero_extra_ops() {
    let (mut v, ed, w) = setup(&lines(200));
    v.scroll_to(&ed, &w, 50, 0.0);
    // 表示範囲は 50..70。範囲外ハンクだけを渡す（Deleted start==50 は 49 行目、start==71 は 70 行目）
    let offscreen = [
        hunk(HunkKind::Deleted, 0, 0),
        hunk(HunkKind::Added, 10, 15),
        hunk(HunkKind::Deleted, 50, 0),
        hunk(HunkKind::Modified, 70, 10),
        hunk(HunkKind::Deleted, 71, 0),
        hunk(HunkKind::Added, 150, 20),
    ];
    let baseline = paint_all(&mut v, &ed, true);
    let with_offscreen = paint_git(&mut v, &ed, &offscreen, &LIGHT, full(), true);
    assert_eq!(baseline.ops, with_offscreen.ops, "画面外ハンクは描画命令 0");

    // 表示範囲内のハンクも dirty 外の行なら描画されない
    let visible_elsewhere = [
        hunk(HunkKind::Added, 50, 2),
        hunk(HunkKind::Modified, 60, 2),
        hunk(HunkKind::Deleted, 65, 0),
    ];
    let dirty_row5 = row_rect(5); // 行 55 のみ
    let baseline_dirty = paint_in(&mut v, &ed, dirty_row5, true);
    let with_dirty = paint_git(&mut v, &ed, &visible_elsewhere, &LIGHT, dirty_row5, true);
    assert_eq!(
        baseline_dirty.ops, with_dirty.ops,
        "dirty 外の行は描画命令 0"
    );

    // スクロール位置 50 で大量のハンク列から表示行 50..70 の分だけ正確に描画される
    let many: Vec<DiffHunk> = (0..100).map(|i| hunk(HunkKind::Added, i * 2, 1)).collect();
    let r = paint_git(&mut v, &ed, &many, &LIGHT, full(), true);
    let bars = fills(&r, LIGHT.git_added);
    // 50, 52, ..., 68 の 10 行（row = 0, 2, ..., 18）
    assert_eq!(bars.len(), 10);
    assert_eq!(bars[0], rect(136.0, 50.0, 3.0, 20.0));
    assert_eq!(bars[9], rect(136.0, 50.0 + 18.0 * 20.0, 3.0, 20.0));
}

#[test]
fn git_gutter_remains_visible_after_horizontal_scroll_repaint() {
    let text = format!("{}\n{}", "a".repeat(200), "b".repeat(200));
    let (mut v, ed, w) = setup(&text);
    v.scroll_to(&ed, &w, 0, 120.0);
    assert!(v.x_offset() > 0.0);

    let hunks = [
        hunk(HunkKind::Added, 0, 1),
        hunk(HunkKind::Modified, 1, 1),
        hunk(HunkKind::Deleted, 2, 0),
    ];
    let r = paint_git(&mut v, &ed, &hunks, &LIGHT, full(), true);

    // 行 0（現在行）：横スクロールのガター塗り直し（w == 40）→ 行番号 "1" → 追加帯
    let repaint0 = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.current_line && *r == rect(100.0, 50.0, 40.0, 20.0)),
    );
    let num0 = index_of(
        &r,
        |o| matches!(o, DrawOp::DrawShaped { text, origin, .. } if text == "1" && origin.y == 50.0),
    );
    let bar0 = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_added && *r == rect(136.0, 50.0, 3.0, 20.0)),
    );
    assert!(repaint0 < num0 && num0 < bar0);

    // 行 1：横スクロールのガター塗り直し（w == 40）→ 行番号 "2" → 変更帯 → 削除下端印
    let repaint1 = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.bg && *r == rect(100.0, 70.0, 40.0, 20.0)),
    );
    let num1 = index_of(
        &r,
        |o| matches!(o, DrawOp::DrawShaped { text, origin, .. } if text == "2" && origin.y == 70.0),
    );
    let bar1 = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_gutter_modified && *r == rect(136.0, 70.0, 3.0, 20.0)),
    );
    let del1 = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_deleted && *r == rect(134.0, 87.0, 5.0, 3.0)),
    );
    assert!(repaint1 < num1 && num1 < bar1 && bar1 < del1);
}

#[test]
fn git_gutter_clamps_to_gutter_bounds_and_tracks_four_digit_gutter() {
    let hunks = [
        hunk(HunkKind::Deleted, 0, 0),
        hunk(HunkKind::Added, 0, 1),
        hunk(HunkKind::Modified, 1, 1),
    ];

    // 4 桁行番号（gutter_w = 48）：bar x = 144, del x = 142
    let (mut v, ed, _w) = setup(&lines(1000));
    let r = paint_git(&mut v, &ed, &hunks, &LIGHT, full(), true);
    assert_eq!(
        fills(&r, LIGHT.git_added),
        vec![rect(144.0, 50.0, 3.0, 20.0)]
    );
    assert_eq!(
        fills(&r, LIGHT.git_deleted),
        vec![rect(142.0, 50.0, 5.0, 3.0)]
    );

    // 狭い rect（w = 38 < gutter_w = 40）：rect.right() = 138 でクリップ
    let (mut v, ed, _w) = setup(&lines(5));
    v.set_rect(rect(100.0, 50.0, 38.0, 100.0));
    let r = paint_git(&mut v, &ed, &hunks, &LIGHT, full(), true);
    assert_eq!(
        fills(&r, LIGHT.git_added),
        vec![rect(136.0, 50.0, 2.0, 20.0)]
    );
    assert_eq!(
        fills(&r, LIGHT.git_deleted),
        vec![rect(134.0, 50.0, 4.0, 3.0)]
    );

    // さらに狭い rect（w = 20）：rect.right() = 120 なのではみ出さず 0 件
    v.set_rect(rect(100.0, 50.0, 20.0, 100.0));
    let r = paint_git(&mut v, &ed, &hunks, &LIGHT, full(), true);
    assert!(fills(&r, LIGHT.git_added).is_empty());
    assert!(fills(&r, LIGHT.git_gutter_modified).is_empty());
    assert!(fills(&r, LIGHT.git_deleted).is_empty());
}

// ---- 仮想差分タブ・コンフリクト強調描画（単位 #22、T009・T012、contracts/ui-app.md §3） ----

fn paint_overlay(
    v: &mut EditorView,
    ed: &EditorState,
    hl: &mut Highlighter,
    find: Option<FindHighlights<'_>>,
    overlay: GitEditorOverlay<'_>,
    theme: &Theme,
    dirty: RectDip,
) -> RecordingRenderer {
    let mut r = RecordingRenderer::new();
    v.paint_with_git_overlay(
        &mut r,
        &FakeShaper,
        ed,
        hl,
        find,
        overlay,
        theme,
        dirty,
        true,
    );
    r
}

fn full_row_bg(row: usize) -> RectDip {
    // rect = (100, 50, 600, 410), text.right() = 690 → w = 590
    rect(100.0, 50.0 + row as f32 * 20.0, 590.0, 20.0)
}

#[test]
fn t009_diff_tab_draws_row_bg_text_colors_suppresses_gutter_and_follows_themes() {
    let text = concat!(
        "diff --git a/a.rs b/a.rs\n",
        "@@ -1,3 +1,3 @@\n",
        " fn keep() {}\n",
        "-let old = 1;\n",
        "+let new = 2;\n",
        " // tail",
    );
    let kinds = [
        DiffLineKind::Header,
        DiffLineKind::Hunk,
        DiffLineKind::Context,
        DiffLineKind::Deleted,
        DiffLineKind::Added,
        DiffLineKind::Context,
    ];
    let hunks = [
        hunk(HunkKind::Deleted, 0, 0),
        hunk(HunkKind::Added, 1, 2),
        hunk(HunkKind::Modified, 3, 2),
    ];
    let (mut v, ed, _w) = setup(text);
    let mut hl = rs_hl(&ed);

    for theme in [&LIGHT, &DARK] {
        let overlay = GitEditorOverlay {
            hunks: &hunks,
            diff_lines: Some(&kinds),
            conflicts: &[],
        };
        let r = paint_overlay(&mut v, &ed, &mut hl, None, overlay, theme, full());

        // 行背景色：Header（現在行＝0）→ current_line、Hunk（1）→ git_diff_hunk_bg、
        // Deleted（3）→ git_diff_del_bg、Added（4）→ git_diff_add_bg、Context（2, 5）→ 塗りなし
        assert_eq!(fills(&r, theme.current_line), vec![full_row_bg(0)]);
        assert_eq!(fills(&r, theme.git_diff_hunk_bg), vec![full_row_bg(1)]);
        assert_eq!(fills(&r, theme.git_diff_del_bg), vec![full_row_bg(3)]);
        assert_eq!(fills(&r, theme.git_diff_add_bg), vec![full_row_bg(4)]);

        // 差分行テキスト色（構文ハイライトの runs は空で、行単位の fg 色のみ適用）
        let lines = body(&r);
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0].1, theme.git_ignored);
        assert_eq!(lines[1].1, theme.git_gutter_modified);
        assert_eq!(lines[2].1, theme.fg);
        assert_eq!(lines[3].1, theme.git_deleted);
        assert_eq!(lines[4].1, theme.git_added);
        assert_eq!(lines[5].1, theme.fg);
        assert!(
            lines.iter().all(|l| l.2.is_empty()),
            "差分タブでは構文 runs を付けない"
        );

        // ガター差分印は hunks が非空でも描かれない
        assert!(fills(&r, theme.git_added).is_empty());
        assert!(fills(&r, theme.git_gutter_modified).is_empty());
        assert!(fills(&r, theme.git_deleted).is_empty());
    }
}

#[test]
fn t009_diff_tab_paints_only_visible_and_dirty_rows() {
    let text = lines(100);
    let mut kinds = vec![DiffLineKind::Context; 100];
    // 表示外（0..50 と 70..100）だけに差分種別を配置する
    for kind in &mut kinds[0..20] {
        *kind = DiffLineKind::Added;
    }
    for kind in &mut kinds[70..90] {
        *kind = DiffLineKind::Deleted;
    }
    kinds[95] = DiffLineKind::Hunk;

    let (mut v, ed, w) = setup(&text);
    v.scroll_to(&ed, &w, 50, 0.0);

    let overlay = GitEditorOverlay {
        hunks: &[],
        diff_lines: Some(&kinds),
        conflicts: &[],
    };
    let r = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        None,
        overlay,
        &LIGHT,
        full(),
    );
    assert!(fills(&r, LIGHT.git_diff_add_bg).is_empty());
    assert!(fills(&r, LIGHT.git_diff_del_bg).is_empty());
    assert!(fills(&r, LIGHT.git_diff_hunk_bg).is_empty());

    // 表示範囲内（50..70）に Added を置いても dirty 外なら描かれない
    kinds[52] = DiffLineKind::Added;
    let overlay_dirty = GitEditorOverlay {
        hunks: &[],
        diff_lines: Some(&kinds),
        conflicts: &[],
    };
    let r_dirty = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        None,
        overlay_dirty,
        &LIGHT,
        row_rect(5), // 行 55 のみ
    );
    assert!(fills(&r_dirty, LIGHT.git_diff_add_bg).is_empty());

    // 行 52（row 2）を dirty に含めれば 1 行だけ描かれる
    let r_hit = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        None,
        overlay_dirty,
        &LIGHT,
        row_rect(2),
    );
    assert_eq!(fills(&r_hit, LIGHT.git_diff_add_bg), vec![full_row_bg(2)]);
}

#[test]
fn t012_conflict_highlights_two_way_and_diff3_in_light_and_dark() {
    let text = concat!(
        "before\n",
        "<<<<<<< HEAD\n",
        "cur2\n",
        "=======\n",
        "inc2\n",
        ">>>>>>> branch\n",
        "between\n",
        "<<<<<<< HEAD\n",
        "cur3\n",
        "||||||| base\n",
        "base3\n",
        "=======\n",
        "inc3\n",
        ">>>>>>> branch\n",
        "after",
    );
    let (mut v, mut ed, _w) = setup(text);
    let conflicts = ulide_core::git::scan_conflicts(&ed.buffer);
    assert_eq!(conflicts.len(), 2);
    assert_eq!(conflicts[0].base_line, None);
    assert_eq!(conflicts[1].base_line, Some(9));

    // カーソルをコンフリクト内の行（行 2: Current）へ置く → current_line よりコンフリクト背景が優先
    ed.sel = Selection::caret(ed.buffer.line_start(2));

    for theme in [&LIGHT, &DARK] {
        let overlay = GitEditorOverlay {
            hunks: &[],
            diff_lines: None,
            conflicts: &conflicts,
        };
        let r = paint_overlay(
            &mut v,
            &ed,
            &mut Highlighter::Plain,
            None,
            overlay,
            theme,
            full(),
        );

        assert!(
            fills(&r, theme.current_line).is_empty(),
            "コンフリクト行では current_line よりコンフリクト背景を優先"
        );
        assert_eq!(
            fills(&r, theme.git_conflict_marker_bg),
            vec![
                full_row_bg(1),
                full_row_bg(3),
                full_row_bg(5),
                full_row_bg(7),
                full_row_bg(9),
                full_row_bg(11),
                full_row_bg(13),
            ]
        );
        assert_eq!(
            fills(&r, theme.git_conflict_current_bg),
            vec![full_row_bg(2), full_row_bg(8)]
        );
        assert_eq!(fills(&r, theme.git_conflict_base_bg), vec![full_row_bg(10)]);
        assert_eq!(
            fills(&r, theme.git_conflict_incoming_bg),
            vec![full_row_bg(4), full_row_bg(12)]
        );
        // 現在行（行 2 = 表示行番号 "3"）の行番号色は line_number_current のまま
        assert!(
            shaped(&r)
                .iter()
                .any(|(t, _, c)| t == "3" && *c == theme.line_number_current)
        );
    }

    // カーソルを通常行（行 0）に戻すと、通常行のみ current_line が描かれる
    ed.sel = Selection::caret(0);
    let r = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        None,
        GitEditorOverlay {
            conflicts: &conflicts,
            ..Default::default()
        },
        &LIGHT,
        full(),
    );
    assert_eq!(fills(&r, LIGHT.current_line), vec![full_row_bg(0)]);
}

#[test]
fn t012_conflict_offscreen_and_empty_overlay_emit_zero_extra_ops() {
    let mut rows = vec!["plain".to_owned(); 100];
    // 表示外（行 5..9 と 行 80..84）にのみコンフリクトを配置
    rows[5] = "<<<<<<< HEAD".to_owned();
    rows[6] = "cur".to_owned();
    rows[7] = "=======".to_owned();
    rows[8] = "inc".to_owned();
    rows[9] = ">>>>>>> b".to_owned();
    rows[80] = "<<<<<<< HEAD".to_owned();
    rows[81] = "cur".to_owned();
    rows[82] = "=======".to_owned();
    rows[83] = "inc".to_owned();
    rows[84] = ">>>>>>> b".to_owned();

    let (mut v, ed, w) = setup(&rows.join("\n"));
    let conflicts = ulide_core::git::scan_conflicts(&ed.buffer);
    assert_eq!(conflicts.len(), 2);

    // デフォルトオーバーレイは通常 paint と完全一致
    let plain = paint_all(&mut v, &ed, true);
    let empty = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        None,
        GitEditorOverlay::default(),
        &LIGHT,
        full(),
    );
    assert_eq!(plain.ops, empty.ops);

    // 行 30..50 へスクロールすると両方のコンフリクトが画面外 → 通常描画と完全一致
    v.scroll_to(&ed, &w, 30, 0.0);
    let baseline = paint_all(&mut v, &ed, true);
    let with_offscreen = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        None,
        GitEditorOverlay {
            conflicts: &conflicts,
            ..Default::default()
        },
        &LIGHT,
        full(),
    );
    assert_eq!(baseline.ops, with_offscreen.ops);
}

#[test]
fn t012_conflict_preserves_gutter_on_horizontal_scroll_and_coexists_with_find_highlights() {
    let long_cur = format!("hit {}", "a".repeat(200));
    let long_base = format!("hit {}", "b".repeat(200));
    let long_inc = format!("hit {}", "c".repeat(200));
    let text = format!(
        "plain\n<<<<<<< HEAD\n{long_cur}\n||||||| base\n{long_base}\n=======\n{long_inc}\n>>>>>>> branch"
    );
    let (mut v, ed, w) = setup(&text);
    let conflicts = ulide_core::git::scan_conflicts(&ed.buffer);
    assert_eq!(conflicts.len(), 1);

    // 検索一致を Current（行 2）・Base（行 4）・Incoming（行 6）の先頭 "hit" に設定
    let hit_cur = ed.buffer.line_start(2);
    let hit_base = ed.buffer.line_start(4);
    let hit_inc = ed.buffer.line_start(6);
    let ranges = [
        mr(hit_cur, hit_cur + 3),
        mr(hit_base, hit_base + 3),
        mr(hit_inc, hit_inc + 3),
    ];

    let overlay = GitEditorOverlay {
        conflicts: &conflicts,
        ..Default::default()
    };
    let r = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        Some(FindHighlights {
            ranges: &ranges,
            current: Some(1),
        }),
        overlay,
        &LIGHT,
        full(),
    );

    // 検索一致の背景色が各コンフリクト行の背景色と混色されていること
    let cur_mix = LIGHT.find_match_bg(LIGHT.git_conflict_current_bg);
    let base_mix = LIGHT.find_match_bg(LIGHT.git_conflict_base_bg);
    let inc_mix = LIGHT.find_match_bg(LIGHT.git_conflict_incoming_bg);
    assert_eq!(fills(&r, cur_mix), vec![rect(140.0, 90.0, 24.0, 20.0)]);
    assert_eq!(fills(&r, base_mix), vec![rect(140.0, 130.0, 24.0, 20.0)]);
    assert_eq!(fills(&r, inc_mix), vec![rect(140.0, 170.0, 24.0, 20.0)]);
    // 順序：コンフリクト行背景 → 検索一致背景 → 本文 → 現在一致の枠
    let row_bg_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { r, c } if *c == LIGHT.git_conflict_base_bg && *r == full_row_bg(4)),
    );
    let match_bg_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::FillRect { c, .. } if *c == base_mix),
    );
    let text_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::DrawShaped { text, origin, .. } if origin.y == 130.0 && text.starts_with("hit ")),
    );
    let frame_idx = index_of(
        &r,
        |o| matches!(o, DrawOp::StrokeRect { r, c, width } if *r == rect(140.0, 130.0, 24.0, 20.0) && *c == LIGHT.focus_border && *width == 1.0),
    );
    assert!(row_bg_idx < match_bg_idx && match_bg_idx < text_idx && text_idx < frame_idx);

    // 横スクロール時のガター塗り直し色がコンフリクト行背景色を引き継ぐこと
    v.scroll_to(&ed, &w, 0, 120.0);
    assert!(v.x_offset() > 0.0);
    let r_scrolled = paint_overlay(
        &mut v,
        &ed,
        &mut Highlighter::Plain,
        None,
        overlay,
        &LIGHT,
        full(),
    );
    for (row, bg, line_num) in [
        (1usize, LIGHT.git_conflict_marker_bg, "2"),
        (2, LIGHT.git_conflict_current_bg, "3"),
        (4, LIGHT.git_conflict_base_bg, "5"),
        (6, LIGHT.git_conflict_incoming_bg, "7"),
    ] {
        let y = 50.0 + row as f32 * 20.0;
        let gutter_repaint = index_of(
            &r_scrolled,
            |o| matches!(o, DrawOp::FillRect { r, c } if *c == bg && *r == rect(100.0, y, 40.0, 20.0)),
        );
        let num_draw = index_of(
            &r_scrolled,
            |o| matches!(o, DrawOp::DrawShaped { text, origin, .. } if text == line_num && origin.y == y),
        );
        assert!(
            gutter_repaint < num_draw,
            "row {row}: ガター塗り直しがコンフリクト背景色で行番号より前に描かれる"
        );
    }
}
