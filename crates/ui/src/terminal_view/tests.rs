//! `TerminalView` のテスト（TV01〜TV12・TV14・TV20。`FakeShaper`／`RecordingRenderer`）。
//!
//! 幾何（FakeShaper）：セル 8 × 20、本文 `(100, 50, 956, 203)` → 118 桁 × 10 行（スクロールバー 10 DIP を除く）。

use super::*;
use ulide_platform::fake::{DrawOp, FakeShaper, FakeWindow, RecordingRenderer};
use ulide_term::grid::{GridPos, Selection};

use crate::theme::LIGHT;

const BODY: RectDip = RectDip {
    x: 100.0,
    y: 50.0,
    w: 956.0,
    h: 203.0,
};

fn view() -> TerminalView {
    let mut v = TerminalView::new();
    v.ensure_metrics(&FakeShaper);
    v.set_body(BODY);
    v
}

fn model_for(v: &TerminalView, text: &str) -> Model {
    let (c, r) = v.size();
    let mut m = Model::new(c, r);
    m.feed(text.as_bytes(), &mut Vec::new());
    m
}

fn paint_with(v: &mut TerminalView, m: &Model, dirty: RectDip, focused: bool) -> Vec<DrawOp> {
    let snap = v.snapshot(m, v.rows_for_dirty(dirty));
    let mut r = RecordingRenderer::new();
    v.paint(&mut r, &FakeShaper, &snap, &LIGHT, dirty, focused, None);
    r.ops
}

fn paint_all(v: &mut TerminalView, m: &Model, focused: bool) -> Vec<DrawOp> {
    paint_with(v, m, BODY, focused)
}

fn fills(ops: &[DrawOp]) -> Vec<(RectDip, u32)> {
    ops.iter()
        .filter_map(|o| match o {
            DrawOp::FillRect { r, c } => Some((*r, c.0)),
            _ => None,
        })
        .collect()
}

/// 行の背景（全幅）と余白・スクロールバーを除いた塗り。
fn small_fills(ops: &[DrawOp]) -> Vec<(RectDip, u32)> {
    fills(ops)
        .into_iter()
        .filter(|(r, _)| r.w < BODY.w - 1.0)
        .collect()
}

fn runs_of(ops: &[DrawOp]) -> Vec<Vec<ColorRun>> {
    ops.iter()
        .filter_map(|o| match o {
            DrawOp::DrawShaped { runs, .. } => Some(runs.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn tv01_grid_size_excludes_scrollbar_and_has_minimum() {
    let v = view();
    // (956 - 10) / 8 = 118.25 → 118、203 / 20 = 10.15 → 10
    assert_eq!(v.grid_size(BODY), (118, 10));
    assert_eq!(v.size(), (118, 10));
    let small = RectDip {
        x: 0.0,
        y: 0.0,
        w: 60.0,
        h: 15.0,
    };
    assert_eq!(v.grid_size(small), (20, 2));
    // 境界：ちょうど割り切れる
    assert_eq!(
        v.grid_size(RectDip {
            x: 0.0,
            y: 0.0,
            w: 170.0,
            h: 40.0
        }),
        (20, 2)
    );
    assert_eq!(
        v.grid_size(RectDip {
            x: 0.0,
            y: 0.0,
            w: 178.0,
            h: 60.0
        }),
        (21, 3)
    );
}

#[test]
fn tv01_set_body_returns_new_size_and_refresh_remeasures() {
    let mut v = TerminalView::new();
    assert_eq!(v.set_body(BODY), (118, 10));
    assert_eq!(v.refresh_metrics(&FakeShaper, 144), (118, 10));
    assert_eq!(
        v.set_body(RectDip {
            x: 0.0,
            y: 0.0,
            w: 506.0,
            h: 100.0
        }),
        (62, 5)
    );
}

#[test]
fn rows_for_dirty_and_row_rect_agree() {
    let v = view();
    let rr = v.row_rect(2);
    assert_eq!(
        rr,
        RectDip {
            x: 100.0,
            y: 90.0,
            w: 956.0,
            h: 20.0
        }
    );
    let dirty = RectDip {
        x: 100.0,
        y: 90.0,
        w: 956.0,
        h: 60.0,
    };
    assert_eq!(v.rows_for_dirty(dirty), 2..5);
    assert_eq!(
        v.rows_for_dirty(RectDip {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 50.0
        }),
        0..0
    );
    assert_eq!(v.rows_for_dirty(BODY), 0..10);
    // 1 行の矩形の一部 → その行だけ
    assert_eq!(
        v.rows_for_dirty(RectDip {
            x: 300.0,
            y: 93.0,
            w: 5.0,
            h: 5.0
        }),
        2..3
    );
}

#[test]
fn tv03_background_runs_are_filled_once_and_default_is_not() {
    let mut v = view();
    let m = model_for(&v, "\x1b[41mab\x1b[0mc\x1b[42md\x1b[43me");
    let ops = paint_all(&mut v, &m, true);
    let f = small_fills(&ops);
    let red = LIGHT.term_ansi[1].0;
    let green = LIGHT.term_ansi[2].0;
    let yellow = LIGHT.term_ansi[3].0;
    // 赤（2 セル）1 回、緑・黄は別の色なので 1 回ずつ。既定の背景のセル c は塗らない。
    assert!(f.contains(&(
        RectDip {
            x: 100.0,
            y: 50.0,
            w: 16.0,
            h: 20.0
        },
        red
    )));
    assert!(f.contains(&(
        RectDip {
            x: 124.0,
            y: 50.0,
            w: 8.0,
            h: 20.0
        },
        green
    )));
    assert!(f.contains(&(
        RectDip {
            x: 132.0,
            y: 50.0,
            w: 8.0,
            h: 20.0
        },
        yellow
    )));
    assert_eq!(f.iter().filter(|(_, c)| *c == red).count(), 1);
    assert!(!f.iter().any(|(r, _)| r.x == 116.0 && r.y == 50.0));
}

#[test]
fn tv03_same_background_with_different_attrs_is_merged() {
    let mut v = view();
    let m = model_for(&v, "\x1b[41ma\x1b[1mb\x1b[4mc");
    let ops = paint_all(&mut v, &m, false);
    let red = LIGHT.term_ansi[1].0;
    let reds: Vec<_> = small_fills(&ops)
        .into_iter()
        .filter(|(_, c)| *c == red)
        .collect();
    assert_eq!(reds.len(), 1);
    assert_eq!(reds[0].0.w, 24.0);
}

#[test]
fn tv04_foreground_colors_ansi_256_rgb_and_default() {
    let mut v = view();
    let m = model_for(
        &v,
        "\x1b[31ma\x1b[0mb\x1b[38;5;196mc\x1b[38;5;21md\x1b[38;5;244me\x1b[38;2;1;2;3mf\x1b[91mg",
    );
    let ops = paint_all(&mut v, &m, false);
    let runs = &runs_of(&ops)[0];
    let col = |at: usize| {
        runs.iter()
            .find(|r| r.from as usize <= at && at < r.to as usize)
            .map(|r| r.color.0)
    };
    assert_eq!(col(0), Some(LIGHT.term_ansi[1].0));
    assert_eq!(col(1), None, "既定の文字色は範囲を作らない");
    assert_eq!(col(2), Some(0xFF0000)); // 196 = 5,0,0
    assert_eq!(col(3), Some(0x0000FF)); // 21 = 0,0,5
    assert_eq!(col(4), Some(0x808080)); // 244 = 8 + 10 * 12
    assert_eq!(col(5), Some(0x010203));
    assert_eq!(col(6), Some(LIGHT.term_ansi[9].0));
}

#[test]
fn xterm_table_corners() {
    assert_eq!(xterm_256(16), Color(0x000000));
    assert_eq!(xterm_256(17), Color(0x00005F));
    assert_eq!(xterm_256(231), Color(0xFFFFFF));
    assert_eq!(xterm_256(232), Color(0x080808));
    assert_eq!(xterm_256(255), Color(0xEEEEEE));
}

#[test]
fn tv05_inverse_swaps_even_default_colors() {
    let mut v = view();
    let m = model_for(&v, "\x1b[7mA\x1b[0m\x1b[31;7mB");
    let ops = paint_all(&mut v, &m, false);
    let f = small_fills(&ops);
    // 既定同士の反転：背景＝テーマの fg、文字＝テーマの bg
    assert!(f.contains(&(
        RectDip {
            x: 100.0,
            y: 50.0,
            w: 8.0,
            h: 20.0
        },
        LIGHT.fg.0
    )));
    // 赤の文字の反転：背景＝赤、文字＝テーマの bg
    assert!(f.contains(&(
        RectDip {
            x: 108.0,
            y: 50.0,
            w: 8.0,
            h: 20.0
        },
        LIGHT.term_ansi[1].0
    )));
    let runs = &runs_of(&ops)[0];
    assert_eq!(runs.len(), 1);
    assert_eq!((runs[0].from, runs[0].to, runs[0].color), (0, 2, LIGHT.bg));
}

#[test]
fn tv06_underline_is_one_physical_pixel_per_run() {
    let mut v = view();
    let m = model_for(&v, "\x1b[4mab\x1b[0mc\x1b[4;31md");
    let ops = paint_all(&mut v, &m, false);
    let f = small_fills(&ops);
    assert!(f.contains(&(
        RectDip {
            x: 100.0,
            y: 69.0,
            w: 16.0,
            h: 1.0
        },
        LIGHT.fg.0
    )));
    assert!(f.contains(&(
        RectDip {
            x: 124.0,
            y: 69.0,
            w: 8.0,
            h: 1.0
        },
        LIGHT.term_ansi[1].0
    )));
    assert_eq!(f.len(), 2);
    // 150% の DPI：1 物理ピクセル = 1 / 1.5 DIP
    v.set_dpi(144);
    let ops = paint_all(&mut v, &m, false);
    let f = small_fills(&ops);
    assert!(f.iter().all(|(r, _)| (r.h - 1.0 / 1.5).abs() < 1e-4));
    assert_eq!(f.len(), 2);
}

#[test]
fn tv07_bold_ranges_reach_the_shaper_in_utf8_bytes() {
    FakeShaper::clear_grid_calls();
    let mut v = view();
    let m = model_for(&v, "\x1b[1mab\x1b[0mc\x1b[1m漢d");
    paint_all(&mut v, &m, false);
    let calls = FakeShaper::grid_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].text, "abc漢d");
    assert_eq!(calls[0].bold, vec![(0, 2), (3, 7)]);
    assert_eq!(calls[0].cells, vec![1, 1, 1, 2, 1]);
    assert_eq!(calls[0].cell_w, 8.0);
}

#[test]
fn tv08_shape_grid_line_keyed_by_terminal_owner_and_view_row() {
    FakeShaper::clear_grid_calls();
    let mut v = view();
    let m = model_for(&v, "one\r\ntwo");
    paint_all(&mut v, &m, false);
    let calls = FakeShaper::grid_calls();
    assert_eq!(calls.len(), 2);
    for (i, c) in calls.iter().enumerate() {
        assert_eq!(c.key.owner, layout_owner::terminal_owner(0));
        // 表示の行の位置（レイアウトは表示の行数まで：TM6）
        assert_eq!(c.key.line, i as u64);
    }
    assert_eq!(calls[1].text, "two");
}

#[test]
fn tv08_scrolling_keeps_the_same_key_for_the_same_line() {
    FakeShaper::clear_grid_calls();
    let mut v = view();
    let mut m = model_for(&v, "first\r\n");
    let id = m.grid().line_id(0).unwrap();
    paint_all(&mut v, &m, false);
    let before = FakeShaper::grid_calls()
        .iter()
        .find(|c| c.text == "first")
        .unwrap()
        .key;
    assert_eq!(before.line, id);
    // 画面を出力で押し上げ、スクロールバックへ入った行を上へさかのぼって見る
    let more: String = (0..20).map(|i| format!("l{i}\r\n")).collect();
    m.feed(more.as_bytes(), &mut Vec::new());
    let sb = m.grid().scrollback_len();
    m.grid_mut().set_view_offset(sb);
    FakeShaper::clear_grid_calls();
    paint_all(&mut v, &m, false);
    let after = FakeShaper::grid_calls()
        .iter()
        .find(|c| c.text == "first")
        .unwrap()
        .key;
    assert_eq!(after, before);
}

#[test]
fn tv09_only_rows_in_the_dirty_region_are_drawn() {
    FakeShaper::clear_grid_calls();
    let mut v = view();
    let text = (0..10)
        .map(|i| format!("row{i}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let m = model_for(&v, &text);
    let dirty = RectDip {
        x: 100.0,
        y: 90.0,
        w: 956.0,
        h: 60.0,
    };
    let ops = paint_with(&mut v, &m, dirty, false);
    let calls = FakeShaper::grid_calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
        ["row2", "row3", "row4"]
    );
    assert_eq!(runs_of(&ops).len(), 3);
    // 行の背景も 3 回だけ
    assert_eq!(fills(&ops).len(), 3);
}

#[test]
fn tv09_paint_outside_the_body_does_nothing() {
    let mut v = view();
    let m = model_for(&v, "x");
    let ops = paint_with(
        &mut v,
        &m,
        RectDip {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 40.0,
        },
        true,
    );
    assert!(ops.is_empty());
    assert_eq!(v.paints, 0);
}

#[test]
fn tv09_paints_counter_and_bottom_strip() {
    let mut v = view();
    let m = model_for(&v, "x");
    let ops = paint_all(&mut v, &m, false);
    assert_eq!(v.paints, 1);
    // 10 行 × 20 = 200、本文は 203：下の余白 3 DIP も背景で塗る
    assert!(fills(&ops).contains(&(
        RectDip {
            x: 100.0,
            y: 250.0,
            w: 956.0,
            h: 3.0
        },
        LIGHT.bg.0
    )));
}

#[test]
fn tv10_cursor_filled_when_focused_and_char_redrawn_in_background_color() {
    let mut v = view();
    let m = model_for(&v, "ab\r");
    let ops = paint_all(&mut v, &m, true);
    assert!(small_fills(&ops).contains(&(
        RectDip {
            x: 100.0,
            y: 50.0,
            w: 8.0,
            h: 20.0
        },
        LIGHT.caret.0
    )));
    let runs = &runs_of(&ops)[0];
    assert_eq!(runs.len(), 1);
    assert_eq!((runs[0].from, runs[0].to, runs[0].color), (0, 1, LIGHT.bg));
    assert!(!ops.iter().any(|o| matches!(o, DrawOp::StrokeRect { .. })));
}

#[test]
fn tv10_cursor_on_blank_cell_after_text() {
    let mut v = view();
    let m = model_for(&v, "ab");
    let ops = paint_all(&mut v, &m, true);
    assert!(small_fills(&ops).contains(&(
        RectDip {
            x: 116.0,
            y: 50.0,
            w: 8.0,
            h: 20.0
        },
        LIGHT.caret.0
    )));
    assert!(runs_of(&ops)[0].is_empty());
}

#[test]
fn tv10_cursor_on_wide_char_is_two_cells() {
    let mut v = view();
    let m = model_for(&v, "漢a\r");
    let ops = paint_all(&mut v, &m, true);
    assert!(small_fills(&ops).contains(&(
        RectDip {
            x: 100.0,
            y: 50.0,
            w: 16.0,
            h: 20.0
        },
        LIGHT.caret.0
    )));
    let runs = &runs_of(&ops)[0];
    assert_eq!((runs[0].from, runs[0].to), (0, 3));
}

#[test]
fn tv10_cursor_over_colored_text_splits_the_run() {
    let mut v = view();
    let m = model_for(&v, "\x1b[31mabc\x1b[0m\r\x1b[C");
    let ops = paint_all(&mut v, &m, true);
    let runs = &runs_of(&ops)[0];
    let red = LIGHT.term_ansi[1];
    assert_eq!(
        runs.iter()
            .map(|r| (r.from, r.to, r.color))
            .collect::<Vec<_>>(),
        vec![(0, 1, red), (1, 2, LIGHT.bg), (2, 3, red)]
    );
}

#[test]
fn tv10_unfocused_cursor_is_a_frame() {
    let mut v = view();
    let m = model_for(&v, "ab");
    let ops = paint_all(&mut v, &m, false);
    let strokes: Vec<_> = ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::StrokeRect { r, c, width } => Some((*r, *c, *width)),
            _ => None,
        })
        .collect();
    assert_eq!(
        strokes,
        vec![(
            RectDip {
                x: 116.0,
                y: 50.0,
                w: 8.0,
                h: 20.0
            },
            LIGHT.caret,
            1.0
        )]
    );
    assert!(!fills(&ops).iter().any(|(_, c)| *c == LIGHT.caret.0));
}

#[test]
fn tv10_no_cursor_when_scrolled_back_or_hidden() {
    let mut v = view();
    let text: String = (0..30).map(|i| format!("l{i}\r\n")).collect();
    let mut m = model_for(&v, &text);
    m.grid_mut().set_view_offset(2);
    for focused in [true, false] {
        let ops = paint_all(&mut v, &m, focused);
        assert!(!fills(&ops).iter().any(|(_, c)| *c == LIGHT.caret.0));
        assert!(!ops.iter().any(|o| matches!(o, DrawOp::StrokeRect { .. })));
    }
    let mut m = model_for(&v, "ab");
    m.grid_mut().set_cursor_visible(false);
    for focused in [true, false] {
        let ops = paint_all(&mut v, &m, focused);
        assert!(!fills(&ops).iter().any(|(_, c)| *c == LIGHT.caret.0));
        assert!(!ops.iter().any(|o| matches!(o, DrawOp::StrokeRect { .. })));
    }
}

#[test]
fn tv11_no_blink_timer() {
    // 描画は `Window` を受け取らないので、タイマーを張る手段がない。測定・描画の後も 0 件のまま
    let w = FakeWindow::default();
    let mut v = view();
    let m = model_for(&v, "ab");
    paint_all(&mut v, &m, true);
    paint_all(&mut v, &m, false);
    assert!(w.timers.borrow().is_empty());
    assert_eq!(TERMINAL_FRAME_TIMER, 6);
}

#[test]
fn tv12_selection_is_painted_under_the_text() {
    let mut v = view();
    let mut m = model_for(&v, "abcdef\r\nghi");
    let id0 = m.grid().line_id(0).unwrap();
    let id1 = m.grid().line_id(1).unwrap();
    m.grid_mut().set_selection(Selection {
        anchor: GridPos {
            line_id: id0,
            col: 2,
        },
        head: GridPos {
            line_id: id1,
            col: 1,
        },
    });
    let ops = paint_all(&mut v, &m, false);
    let sel = LIGHT.selection.0;
    let f = small_fills(&ops);
    // 1 行目：桁 2 から行末まで（全桁）、2 行目：桁 0〜1（端点を含む）
    assert!(f.contains(&(
        RectDip {
            x: 116.0,
            y: 50.0,
            w: 116.0 * 8.0,
            h: 20.0
        },
        sel
    )));
    assert!(f.contains(&(
        RectDip {
            x: 100.0,
            y: 70.0,
            w: 16.0,
            h: 20.0
        },
        sel
    )));
    // 文字より前に塗る
    let sel_pos = ops
        .iter()
        .position(|o| matches!(o, DrawOp::FillRect { c, .. } if c.0 == sel))
        .unwrap();
    let text_pos = ops
        .iter()
        .position(|o| matches!(o, DrawOp::DrawShaped { .. }))
        .unwrap();
    assert!(sel_pos < text_pos);
}

#[test]
fn tv12_selection_end_on_wide_char_covers_both_cells() {
    let mut v = view();
    let mut m = model_for(&v, "a漢b");
    let id = m.grid().line_id(0).unwrap();
    m.grid_mut().set_selection(Selection {
        head: GridPos {
            line_id: id,
            col: 1,
        },
        anchor: GridPos {
            line_id: id,
            col: 2,
        }, // 全角の右半分
    });
    let snap = v.snapshot(&m, 0..10);
    assert_eq!(
        snap.selection,
        vec![SelSpan {
            row: 0,
            from: 1,
            to: 3
        }]
    );
    let ops = paint_all(&mut v, &m, false);
    assert!(small_fills(&ops).contains(&(
        RectDip {
            x: 108.0,
            y: 50.0,
            w: 16.0,
            h: 20.0
        },
        LIGHT.selection.0
    )));
}

#[test]
fn tv14_scrollbar_absent_without_scrollback_and_thumb_tracks_offset() {
    let mut v = view();
    let m = model_for(&v, "x");
    let ops = paint_all(&mut v, &m, false);
    assert!(
        !fills(&ops)
            .iter()
            .any(|(_, c)| *c == LIGHT.chrome_bg.0 || *c == LIGHT.line_number.0)
    );

    let text: String = (0..110).map(|i| format!("l{i}\r\n")).collect();
    let mut m = model_for(&v, &text);
    assert_eq!(m.grid().scrollback_len(), 101);
    let track = v.scrollbar_track();
    assert_eq!(
        track,
        RectDip {
            x: 1046.0,
            y: 50.0,
            w: 10.0,
            h: 203.0
        }
    );
    let ops = paint_all(&mut v, &m, false);
    let f = fills(&ops);
    assert!(f.contains(&(track, LIGHT.chrome_bg.0)));
    // 最新：つまみは一番下、長さ＝溝の高さ × 10 / (101 + 10)（最小 24）
    let thumb = v.scrollbar_thumb(101, 0);
    assert!(f.contains(&(thumb, LIGHT.line_number.0)));
    assert!((thumb.bottom() - track.bottom()).abs() < 1e-3);
    assert!((thumb.h - 203.0 * 10.0 / 111.0).abs() < 1e-3 || thumb.h == THUMB_MIN);
    // 一番上までさかのぼる：つまみは上端
    m.grid_mut().set_view_offset(101);
    let top = v.scrollbar_thumb(101, 101);
    assert!((top.y - track.y).abs() < 1e-3);
    let mid = v.scrollbar_thumb(100, 50);
    assert!(mid.y > top.y && mid.bottom() < track.bottom());
    let ops = paint_all(&mut v, &m, false);
    assert!(fills(&ops).contains(&(top, LIGHT.line_number.0)));
}

#[test]
fn tv20_snapshot_copies_only_the_needed_rows_and_paint_needs_no_model() {
    let mut v = view();
    let text = (0..10)
        .map(|i| format!("row{i}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let m = model_for(&v, &text);
    let snap = v.snapshot(&m, 2..4);
    assert_eq!(
        snap.rows.iter().map(|(r, _)| *r).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(snap.rows[0].1.text, "row2");
    assert_eq!((snap.cols, snap.total_rows), (118, 10));
    assert_eq!(snap.cursor, m.grid().cursor());
    drop(m); // モデル（ロックの中身）が無くても、写しだけで描ける
    FakeShaper::clear_grid_calls();
    let mut r = RecordingRenderer::new();
    v.paint(&mut r, &FakeShaper, &snap, &LIGHT, BODY, false, None);
    assert_eq!(FakeShaper::grid_calls().len(), 2);
}

#[test]
fn ime_composition_is_drawn_at_the_cursor_with_clause_underlines() {
    let mut v = view();
    let m = model_for(&v, "ab");
    let comp = Composition {
        text: "あい".into(),
        clauses: vec![
            ulide_platform::ui::Clause {
                range: 0..3,
                target: false,
            },
            ulide_platform::ui::Clause {
                range: 3..6,
                target: true,
            },
        ],
        cursor: 6,
    };
    let snap = v.snapshot(&m, 0..10);
    let mut r = RecordingRenderer::new();
    v.paint(&mut r, &FakeShaper, &snap, &LIGHT, BODY, true, Some(&comp));
    let drawn: Vec<_> = r
        .ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::DrawShaped { text, origin, .. } => Some((text.clone(), origin.x)),
            _ => None,
        })
        .collect();
    assert_eq!(
        drawn,
        vec![("ab".to_string(), 100.0), ("あい".to_string(), 116.0)]
    );
    // 変換中は塗りつぶしのカーソルを出さない
    assert!(!fills(&r.ops).iter().any(|(_, c)| *c == LIGHT.caret.0));
    let f = fills(&r.ops);
    assert!(f.contains(&(
        RectDip {
            x: 116.0,
            y: 69.0,
            w: 16.0,
            h: 1.0
        },
        LIGHT.fg.0
    )));
    assert!(f.contains(&(
        RectDip {
            x: 132.0,
            y: 68.0,
            w: 16.0,
            h: 2.0
        },
        LIGHT.fg.0
    )));
}

#[test]
fn tv13_ime_composition_is_drawn_at_the_cursor_with_underlines() {
    use ulide_platform::ui::{Clause, Composition};
    let mut v = view();
    let m = model_for(&v, "ab");
    let ime = Composition {
        text: "かな".into(),
        clauses: vec![Clause {
            range: 0..6,
            target: true,
        }],
        cursor: 6,
    };
    let snap = v.snapshot(&m, v.rows_for_dirty(BODY));
    let mut r = RecordingRenderer::new();
    v.paint(&mut r, &FakeShaper, &snap, &LIGHT, BODY, true, Some(&ime));
    let at = r.ops.iter().find_map(|o| match o {
        DrawOp::DrawShaped { text, origin, .. } if text == "かな" => Some(*origin),
        _ => None,
    });
    // カーソルは桁 2（"ab" の後）
    assert_eq!(at, Some(PointDip { x: 116.0, y: 50.0 }));
    // 変換対象の文節の下線（2 DIP）
    assert!(
        fills(&r.ops)
            .iter()
            .any(|(rc, c)| *c == LIGHT.fg.0 && rc.x == 116.0 && (rc.h - 2.0).abs() < 0.01)
    );
    // 表示位置が過去（view_offset > 0）なら描かない
    let mut m2 = model_for(&v, &"x\r\n".repeat(40));
    m2.grid_mut().set_view_offset(5);
    let snap = v.snapshot(&m2, v.rows_for_dirty(BODY));
    let mut r = RecordingRenderer::new();
    v.paint(&mut r, &FakeShaper, &snap, &LIGHT, BODY, true, Some(&ime));
    assert!(
        !r.ops
            .iter()
            .any(|o| matches!(o, DrawOp::DrawShaped { text, .. } if text == "かな"))
    );
}
