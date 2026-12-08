//! 起動直後の描画（T021）。`RecordingRenderer` で描画命令を確認する。

use ulide_platform::fake::{DrawOp, FakeShaper, RecordingRenderer};
use ulide_platform::ui::{PointDip, RectDip, SizeDip};
use ulide_ui::command::Command;
use ulide_ui::messages;
use ulide_ui::shell::TermTabItem;
use ulide_ui::theme::LIGHT;
use ulide_ui::{Area, Shell};

const CLIENT: SizeDip = SizeDip {
    w: 1200.0,
    h: 800.0,
};

fn full() -> RectDip {
    RectDip {
        x: 0.0,
        y: 0.0,
        w: CLIENT.w,
        h: CLIENT.h,
    }
}

fn startup_shell() -> Shell {
    let mut s = Shell::new(&LIGHT);
    s.set_client_size(CLIENT);
    s
}

fn paint(s: &mut Shell, dirty: RectDip) -> Vec<DrawOp> {
    let mut rr = RecordingRenderer::new();
    s.paint(&mut rr, dirty);
    rr.ops
}

fn fills(ops: &[DrawOp]) -> Vec<(RectDip, u32)> {
    ops.iter()
        .filter_map(|o| match o {
            DrawOp::FillRect { r, c } => Some((*r, c.0)),
            _ => None,
        })
        .collect()
}

fn texts(ops: &[DrawOp]) -> Vec<(&str, PointDip)> {
    ops.iter()
        .filter_map(|o| match o {
            DrawOp::DrawText { s, origin, .. } => Some((s.as_str(), *origin)),
            _ => None,
        })
        .collect()
}

fn has_fill(ops: &[DrawOp], r: RectDip, c: u32) -> bool {
    fills(ops).contains(&(r, c))
}

#[test]
fn startup_fills_all_regions_with_theme_colors() {
    let mut s = startup_shell();
    let ops = paint(&mut s, full());
    let l = *s.current_layout();
    let t = s.theme();

    assert!(has_fill(&ops, l.menu, t.chrome_bg.0), "メニューバー");
    assert!(has_fill(&ops, l.tree.unwrap(), t.chrome_bg.0), "ツリー");
    assert!(has_fill(&ops, l.tabbar, t.chrome_bg.0), "タブバー");
    assert!(has_fill(&ops, l.editor, t.bg.0), "エディタ");
    assert!(has_fill(&ops, l.status, t.chrome_bg.0), "ステータスバー");
    assert!(
        has_fill(&ops, l.tree_splitter.unwrap(), t.chrome_hover.0),
        "分割線"
    );
}

#[test]
fn startup_draws_active_tab_with_clamped_width() {
    let mut s = startup_shell();
    let ops = paint(&mut s, full());
    let l = *s.current_layout();
    let t = s.theme();

    // 「無題-1」＝4 文字 × 7 + 40 = 68 → 最小 80。保存済みのアクティブなタブには × が出る（FR-008）。
    let tab = RectDip {
        x: l.tabbar.x,
        y: l.tabbar.y,
        w: 80.0,
        h: 30.0,
    };
    assert!(has_fill(&ops, tab, t.tab_active_bg.0));
    assert!(texts(&ops).iter().any(|(s, _)| *s == "無題-1"));
    assert!(texts(&ops).iter().any(|(s, _)| *s == "×"));
    assert!(!texts(&ops).iter().any(|(s, _)| *s == "●"));
}

#[test]
fn startup_draws_hint_and_menu_titles_but_not_terminal() {
    let mut s = startup_shell();
    let ops = paint(&mut s, full());
    let tx = texts(&ops);

    assert!(tx.iter().any(|(s, _)| *s == messages::TREE_HINT));
    for label in messages::MENU_BAR_LABELS {
        assert!(tx.iter().any(|(s, _)| *s == label), "{label}");
    }
    // ターミナルは非表示：見出し・案内・分割線を描かない。
    assert!(!tx.iter().any(|(s, _)| *s == messages::TERMINAL_HEADING));
    assert_eq!(s.title(), "無題-1 — Ultra Lightweight IDE");
}

#[test]
fn startup_draws_focus_border_on_editor_only() {
    let mut s = startup_shell();
    let ops = paint(&mut s, full());
    let l = *s.current_layout();
    let t = s.theme();
    let strokes: Vec<_> = ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::StrokeRect { r, c, width } => Some((*r, *c, *width)),
            _ => None,
        })
        .collect();
    assert_eq!(strokes.len(), 1);
    let (r, c, w) = strokes[0];
    assert_eq!(c, t.focus_border);
    assert_eq!(w, 1.0);
    // エディタ矩形の内側に収まる。
    assert!(r.x >= l.editor.x && r.y >= l.editor.y);
    assert!(r.right() <= l.editor.right() && r.bottom() <= l.editor.bottom());
}

#[test]
fn terminal_panel_paints_header_and_plain_body_when_visible() {
    let mut s = startup_shell();
    s.apply(&Command::ViewToggleTerminal);
    assert_eq!(s.focus(), Area::Terminal);
    let ops = paint(&mut s, full());
    let l = *s.current_layout();
    let t = s.theme();

    let header = l.term_header.unwrap();
    assert_eq!(header.h, 22.0);
    assert!(has_fill(&ops, header, t.chrome_bg.0));
    assert!(has_fill(&ops, l.terminal.unwrap(), t.bg.0));
    assert!(has_fill(&ops, l.term_splitter.unwrap(), t.chrome_hover.0));
    let tx = texts(&ops);
    assert!(tx.iter().any(|(s, _)| *s == messages::TERMINAL_HEADING));
    // 未起動の本体は背景だけ（案内文は出さない）。
    assert!(!tx.iter().any(|(s, _)| s.contains("起動していません")));
}

fn band(y: f32, h: f32) -> RectDip {
    RectDip {
        x: 0.0,
        y,
        w: CLIENT.w,
        h,
    }
}

#[test]
fn partial_dirty_skips_non_intersecting_regions() {
    // メニューバーの帯だけ。
    let mut s = startup_shell();
    let dirty = band(0.0, 26.0);
    let ops = paint(&mut s, dirty);
    let l = *s.current_layout();
    assert!(has_fill(&ops, l.menu, s.theme().chrome_bg.0));
    for (r, _) in fills(&ops) {
        assert!(r.intersects(&dirty), "{r:?} は dirty と交差しない");
    }
    let tx = texts(&ops);
    assert!(!tx.iter().any(|(s, _)| *s == messages::TREE_HINT));
    assert!(!tx.iter().any(|(s, _)| *s == "無題-1"));
    // フォーカス枠（エディタ）も描かない。
    assert!(!ops.iter().any(|o| matches!(o, DrawOp::StrokeRect { .. })));

    // ステータスバーの帯だけ。
    let mut s = startup_shell();
    let dirty = band(776.0, 24.0);
    let ops = paint(&mut s, dirty);
    assert_eq!(fills(&ops).len(), 1);
    assert!(has_fill(
        &ops,
        s.current_layout().status,
        s.theme().chrome_bg.0
    ));
    assert!(texts(&ops).is_empty());

    // タブバーの帯だけ：タブバーとタブだけ描く。
    let mut s = startup_shell();
    let dirty = RectDip {
        x: 300.0,
        y: 30.0,
        w: 500.0,
        h: 20.0,
    };
    let ops = paint(&mut s, dirty);
    for (r, _) in fills(&ops) {
        assert!(r.intersects(&dirty), "{r:?}");
    }
    assert!(texts(&ops).iter().any(|(s, _)| *s == "無題-1"));
    assert!(!texts(&ops).iter().any(|(s, _)| *s == messages::TREE_HINT));
}

#[test]
fn dirty_in_editor_only_draws_editor() {
    let mut s = startup_shell();
    let dirty = RectDip {
        x: 600.0,
        y: 300.0,
        w: 50.0,
        h: 50.0,
    };
    let ops = paint(&mut s, dirty);
    let l = *s.current_layout();
    assert_eq!(fills(&ops), vec![(l.editor, s.theme().bg.0)]);
    assert!(texts(&ops).is_empty());
    // エディタにフォーカスがあるので枠は描かれる。
    assert_eq!(ops.len(), 2);
}

#[test]
fn empty_dirty_draws_nothing() {
    let mut s = startup_shell();
    let ops = paint(
        &mut s,
        RectDip {
            x: 10.0,
            y: 10.0,
            w: 0.0,
            h: 0.0,
        },
    );
    assert!(ops.is_empty());
}

// ---- 単位 #12：ターミナルの見出しと本体（TV02）----

fn shown_terminal() -> Shell {
    let mut s = startup_shell();
    s.apply(&Command::ViewToggleTerminal);
    s
}

#[test]
fn tv02_heading_is_default_then_shell_name_then_exited_tag() {
    let mut s = shown_terminal();
    let l = *s.current_layout();
    let hd = l.term_header.unwrap();

    // 既定（未起動）
    let tx = |ops: &[DrawOp]| {
        texts(ops)
            .iter()
            .map(|(s, _)| s.to_string())
            .collect::<Vec<_>>()
    };
    let ops = paint(&mut s, full());
    assert!(tx(&ops).contains(&messages::TERMINAL_HEADING.to_string()));
    assert!(!tx(&ops).contains(&messages::TERMINAL_EXITED_TAG.to_string()));

    // Running／Starting：「1: cmd.exe」だけ（見出しの既定の文言は出ない）
    let item = |exited| {
        vec![TermTabItem {
            id: 1,
            label: "1: cmd.exe".to_string(),
            exited,
        }]
    };
    assert_eq!(
        s.set_terminal_tabs(&FakeShaper, item(false), Some(1)),
        Some(hd)
    );
    let ops = paint(&mut s, full());
    assert!(tx(&ops).contains(&"1: cmd.exe".to_string()));
    assert!(!tx(&ops).contains(&messages::TERMINAL_HEADING.to_string()));
    assert!(!tx(&ops).contains(&messages::TERMINAL_EXITED_TAG.to_string()));

    // Exited：同じタブの内側に「[終了済み]」
    s.set_terminal_tabs(&FakeShaper, item(true), Some(1));
    let ops = paint(&mut s, full());
    assert!(tx(&ops).contains(&"1: cmd.exe".to_string()));
    let (_, o) = *texts(&ops)
        .iter()
        .find(|(s, _)| *s == messages::TERMINAL_EXITED_TAG)
        .expect("終了済みの印");
    let tab = s.termbar_probe().tabs[0].1;
    assert!(o.x > tab.x && o.x < tab.right() && o.y >= hd.y && o.y < hd.bottom());
}

#[test]
fn terminal_body_is_background_only_until_a_view_takes_over() {
    let mut s = shown_terminal();
    let body = s.current_layout().terminal.unwrap();
    let t = s.theme();
    let ops = paint(&mut s, full());
    assert!(has_fill(&ops, body, t.bg.0));
    // 案内文は出さない
    assert!(
        !texts(&ops)
            .iter()
            .any(|(s, _)| s.contains("起動していません"))
    );

    // 本文を `TerminalView` が描く間は shell は塗らない。フォーカス枠は従来どおり上から描く
    s.set_terminal_attached(true);
    let ops = paint(&mut s, full());
    assert!(!has_fill(&ops, body, t.bg.0));
    assert!(has_fill(
        &ops,
        s.current_layout().term_header.unwrap(),
        t.chrome_bg.0
    ));
    let strokes: Vec<_> = ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::StrokeRect { r, .. } => Some(*r),
            _ => None,
        })
        .collect();
    assert_eq!(strokes.len(), 1);
    assert_eq!(s.focus(), Area::Terminal);
    s.set_terminal_attached(false);
    assert!(has_fill(&paint(&mut s, full()), body, t.bg.0));
}
