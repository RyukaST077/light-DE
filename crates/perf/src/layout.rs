//! data-model.md §2 のレイアウト（DIP）。E2E のプローブ座標の元になる（ui::shell::layout の独自の写し）。

pub const MENU_H: f32 = 26.0;
pub const STATUS_H: f32 = 24.0;
pub const TABBAR_H: f32 = 30.0;
pub const SPLITTER: f32 = 4.0;
pub const TERM_HEADER_H: f32 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Panels {
    pub tree_visible: bool,
    pub tree_width: f32,
    pub term_visible: bool,
    pub term_height: Option<f32>,
}

impl Default for Panels {
    fn default() -> Panels {
        Panels {
            tree_visible: true,
            tree_width: 240.0,
            term_visible: false,
            term_height: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect {
            x,
            y,
            w: w.max(0.0),
            h: h.max(0.0),
        }
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub client_w: f32,
    pub client_h: f32,
    pub body_h: f32,
    pub menu: Rect,
    pub status: Rect,
    pub tree: Option<Rect>,
    pub tree_splitter: Option<Rect>,
    pub tabbar: Rect,
    pub editor: Rect,
    pub term_splitter: Option<Rect>,
    pub term_header: Option<Rect>,
    pub terminal: Option<Rect>,
}

/// `min <= max` でなくても落ちない clamp（min を優先）
fn clamp(v: f32, min: f32, max: f32) -> f32 {
    v.min(max).max(min)
}

/// ツリーの実効幅：`clamp(tree_width, 120, client.w × 0.6)`
pub fn tree_w(client_w: f32, tree_width: f32) -> f32 {
    clamp(tree_width, 120.0, client_w * 0.6)
}

pub fn layout(client_w: f32, client_h: f32, p: &Panels) -> Layout {
    let body_h = (client_h - MENU_H - STATUS_H).max(0.0);
    let tw = tree_w(client_w, p.tree_width);
    let ex = if p.tree_visible { tw + SPLITTER } else { 0.0 };
    let ew = (client_w - ex).max(0.0);
    let th = clamp(p.term_height.unwrap_or(body_h * 0.3), 80.0, client_h * 0.8);

    let tree = p.tree_visible.then(|| Rect::new(0.0, MENU_H, tw, body_h));
    let tree_splitter = p
        .tree_visible
        .then(|| Rect::new(tw, MENU_H, SPLITTER, body_h));
    let tabbar = Rect::new(ex, MENU_H, ew, TABBAR_H);
    let eh = body_h - TABBAR_H - if p.term_visible { th + SPLITTER } else { 0.0 };
    let editor = Rect::new(ex, MENU_H + TABBAR_H, ew, eh);
    let (mut term_splitter, mut term_header, mut terminal) = (None, None, None);
    if p.term_visible {
        let sp = Rect::new(ex, editor.bottom(), ew, SPLITTER);
        let hd = Rect::new(ex, sp.bottom(), ew, TERM_HEADER_H);
        let tm = Rect::new(ex, hd.bottom(), ew, th - TERM_HEADER_H);
        term_splitter = Some(sp);
        term_header = Some(hd);
        terminal = Some(tm);
    }
    Layout {
        client_w,
        client_h,
        body_h,
        menu: Rect::new(0.0, 0.0, client_w, MENU_H),
        status: Rect::new(0.0, client_h - STATUS_H, client_w, STATUS_H),
        tree,
        tree_splitter,
        tabbar,
        editor,
        term_splitter,
        term_header,
        terminal,
    }
}

/// DIP → 物理ピクセル
pub fn px(dip: f32, scale: f32) -> i32 {
    (dip * scale).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_layout_1600x1000() {
        let l = layout(1600.0, 1000.0, &Panels::default());
        assert_eq!(l.body_h, 950.0);
        assert_eq!(l.tree, Some(Rect::new(0.0, 26.0, 240.0, 950.0)));
        assert_eq!(l.tree_splitter, Some(Rect::new(240.0, 26.0, 4.0, 950.0)));
        assert_eq!(l.editor, Rect::new(244.0, 56.0, 1356.0, 920.0));
        assert_eq!(l.status, Rect::new(0.0, 976.0, 1600.0, 24.0));
        assert!(l.terminal.is_none());
        assert_eq!(l.editor.bottom(), l.status.y);
    }

    #[test]
    fn terminal_shown_is_30_percent_of_body() {
        let p = Panels {
            term_visible: true,
            ..Panels::default()
        };
        let l = layout(1600.0, 1000.0, &p);
        // th = 285 → editor 920 − 289 = 631
        assert_eq!(l.editor.h, 631.0);
        assert_eq!(l.term_splitter.unwrap().y, 687.0);
        assert_eq!(l.term_header.unwrap().y, 691.0);
        assert_eq!(l.term_header.unwrap().h, 22.0);
        assert_eq!(l.terminal.unwrap().y, 713.0);
        assert_eq!(l.terminal.unwrap().bottom(), 976.0);
    }

    #[test]
    fn tree_hidden_editor_starts_at_zero() {
        let p = Panels {
            tree_visible: false,
            ..Panels::default()
        };
        let l = layout(1600.0, 1000.0, &p);
        assert_eq!(l.editor.x, 0.0);
        assert_eq!(l.editor.w, 1600.0);
        assert!(l.tree.is_none());
    }

    #[test]
    fn tree_width_is_clamped() {
        assert_eq!(tree_w(1600.0, 240.0), 240.0);
        assert_eq!(tree_w(1600.0, 50.0), 120.0);
        assert_eq!(tree_w(500.0, 352.0), 300.0); // 500 × 0.6
        assert_eq!(tree_w(100.0, 240.0), 120.0); // 範囲が矛盾しても落ちない
    }

    #[test]
    fn never_negative() {
        let p = Panels {
            term_visible: true,
            ..Panels::default()
        };
        let l = layout(300.0, 100.0, &p);
        assert!(l.editor.h >= 0.0 && l.editor.w >= 0.0 && l.body_h >= 0.0);
    }

    #[test]
    fn dip_to_px_rounds() {
        assert_eq!(px(240.0, 1.0), 240);
        assert_eq!(px(240.0, 1.25), 300);
        assert_eq!(px(13.0, 1.5), 20); // 19.5 → 20
        assert_eq!(px(32.0, 2.0), 64);
    }
}
