//! ターミナルの見出しのタブ（019 research R-08、data-model §5、contracts/ui-app.md §2：TB01〜TB10）。
//!
//! - 見出しの矩形（高さ 22 DIP）の右端 24 DIP は追加ボタン（＋）で固定。残りにタブを並べる。
//!   配置・当たり判定・スクロールは [`tabbar`] の純関数（`layout`・`hit`・`ensure_visible`・`step`・
//!   `close_rect`）をそのまま使う。合計が残りの幅を超えたときだけ両端に矢印を出す。
//! - 表示は「1: cmd.exe」、終了済みは末尾に `[終了済み]`（色を変える）。前面のタブは背景色で見分ける。
//! - 幅は表示が変わったタブだけ測り直す。DPI・フォントが変わったら [`TermBar::dpi_changed`] で捨てる。
//! - 描画器にクリップが無いので、表示域からはみ出したタブは背景だけ表示域に切り、文字は全部収まる
//!   ときだけ描く（`tabbar` と同じ）。
//! - ツールチップ・右クリックメニュー・タイマーは持たない（`TabBar` をそのまま 2 つ持たない理由：R-08）。
//! - × の押下は常に有効で、押しただけではタブを前面にしない（TB10）。閉じる操作（TB04・TB05）は
//!   `Press` で押した対象と離した対象を照合する（`Shell::on_mouse` が配線する）。

use super::tabbar::{
    Dir, NAME_MAX_W, TabBarLayout, TabHit, close_rect, fit_name, layout, tab_width,
};
use super::tabbar::{clip, union_opt};
use crate::command::Command;
use crate::messages;
use crate::theme::Theme;
use ulide_platform::ui::{Color, FontRole, MouseButton, MouseEvent, PointDip, RectDip, Renderer};

/// 見出しの高さ（= `Shell` の `TERM_HEADER_H`）。
pub const TERM_BAR_H: f32 = super::TERM_HEADER_H;
/// 追加ボタンの幅（右端に固定）。
pub const ADD_W: f32 = 24.0;
/// 名前の左の余白と、名前と `[終了済み]` の間隔。
const NAME_LEFT: f32 = 12.0;
const TAG_GAP: f32 = 6.0;
/// 見出し（タブが無いとき）の左余白。
const HEADING_PAD: f32 = 8.0;
/// 追加ボタンの記号。
const ADD_MARK: &str = "+";

/// 見出しに出す 1 つのタブ。`label` は「{number}: {シェルのファイル名}」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermTabItem {
    pub id: u32,
    pub label: String,
    pub exited: bool,
}

/// 測定用の要約（DIP）。
#[derive(Clone, Debug, PartialEq)]
pub struct TermBarProbe {
    /// (ターミナルの ID, 計算上の矩形。スクロールで表示域の外に出たものも含む)。並びの順。
    pub tabs: Vec<(u32, RectDip)>,
    /// 追加ボタンの矩形。
    pub add: RectDip,
}

/// ポインタの下の対象。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Tab(u32),
    Close(u32),
    Add,
}

/// 押した対象（`Up` で照合する）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    id: u32,
    /// × を押したか（中クリックはタブ全体）。
    close: bool,
    button: MouseButton,
}

/// マウス入力の結果（`Shell` が `MouseResult` に写す）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct TermMouse {
    pub command: Option<Command>,
    pub invalidate: Option<RectDip>,
    pub track_hover: bool,
}

#[derive(Clone, Debug)]
struct Slot {
    item: TermTabItem,
    /// 内容（名前＋印）の幅。`None`＝未測定（当たり判定は下限の幅）。
    content_w: Option<f32>,
    /// 描く名前（長ければ末尾「…」）とその幅。
    shown: String,
    shown_w: f32,
}

/// ターミナル見出しのタブの状態（`Shell` が 1 つ持つ）。
#[derive(Debug)]
pub(super) struct TermBar {
    slots: Vec<Slot>,
    active: Option<u32>,
    scroll: f32,
    lay: TabBarLayout,
    /// 追加ボタンの矩形。
    add: RectDip,
    /// `[終了済み]` の幅（初回だけ測る）。
    tag_w: Option<f32>,
    /// 記号・矢印の幅のキャッシュ（描画で測る）。
    glyph_w: [f32; 4],
    hover: Option<Target>,
    pressed: Option<Press>,
    ptr: Option<PointDip>,
}

const G_CLOSE: usize = 0;
const G_ADD: usize = 1;
const G_LEFT: usize = 2;
const G_RIGHT: usize = 3;

fn glyph_str(g: usize) -> &'static str {
    match g {
        G_CLOSE => messages::TAB_CLOSE_MARK,
        G_ADD => ADD_MARK,
        G_LEFT => messages::TAB_ARROW_LEFT,
        _ => messages::TAB_ARROW_RIGHT,
    }
}

/// 見出しの矩形 `bar` を (タブを並べる領域, 追加ボタン) に分ける。
fn split_bar(bar: RectDip) -> (RectDip, RectDip) {
    let aw = ADD_W.min(bar.w.max(0.0));
    (
        RectDip {
            x: bar.x,
            y: bar.y,
            w: bar.w - aw,
            h: bar.h,
        },
        RectDip {
            x: bar.right() - aw,
            y: bar.y,
            w: aw,
            h: bar.h,
        },
    )
}

impl TermBar {
    pub(super) fn new(bar: RectDip) -> Self {
        let (tabs_area, add) = split_bar(bar);
        Self {
            slots: Vec::new(),
            active: None,
            scroll: 0.0,
            lay: layout(&[], tabs_area, 0.0),
            add,
            tag_w: None,
            glyph_w: [0.0; 4],
            hover: None,
            pressed: None,
            ptr: None,
        }
    }

    /// 見出し全体の矩形。
    fn bar(&self) -> RectDip {
        RectDip {
            x: self.lay.bar.x,
            y: self.lay.bar.y,
            w: self.lay.bar.w + self.add.w,
            h: self.lay.bar.h,
        }
    }

    fn relayout(&mut self) {
        let widths: Vec<f32> = self
            .slots
            .iter()
            .map(|s| tab_width(s.content_w.unwrap_or(0.0)))
            .collect();
        self.lay = layout(&widths, self.lay.bar, self.scroll);
        self.scroll = self.lay.scroll;
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.slots.iter().position(|s| s.item.id == id)
    }

    /// 前面のタブを表示域に全部入れる。スクロールが動いたら true。
    fn reveal_active(&mut self) -> bool {
        let Some(i) = self.active.and_then(|id| self.index_of(id)) else {
            return false;
        };
        let s = self.lay.ensure_visible(i);
        if s == self.scroll {
            return false;
        }
        self.scroll = s;
        self.relayout();
        true
    }

    /// 見出しの矩形が変わった（リサイズ・パネルの開閉・分割線）。前面のタブは見える位置に保つ。
    pub(super) fn set_bar(&mut self, bar: RectDip) {
        if bar == self.bar() {
            return;
        }
        let (tabs_area, add) = split_bar(bar);
        self.lay.bar = tabs_area;
        self.add = add;
        self.relayout();
        self.reveal_active();
    }

    fn tag_width(&mut self, m: &mut dyn FnMut(&str) -> f32) -> f32 {
        *self
            .tag_w
            .get_or_insert_with(|| m(messages::TERMINAL_EXITED_TAG))
    }

    /// タブ 1 つの測定結果：(内容の幅、描く名前、その幅)。
    fn measure_item(
        item: &TermTabItem,
        tag_w: f32,
        m: &mut dyn FnMut(&str) -> f32,
    ) -> (f32, String, f32) {
        let extra = if item.exited { TAG_GAP + tag_w } else { 0.0 };
        let label_w = m(&item.label);
        let content = label_w + extra;
        if content <= NAME_MAX_W {
            (content, item.label.clone(), label_w)
        } else {
            let (s, w) = fit_name(&item.label, (NAME_MAX_W - extra).max(0.0), m);
            (content, s, w)
        }
    }

    /// タブの並びを置き換える。表示が変わったタブだけ幅を測り直す。アクティブが変わった、または
    /// タブが増えたときは前面のタブを表示域に入れる。見た目が変わったら見出しの矩形を返す。
    pub(super) fn set_items(
        &mut self,
        items: Vec<TermTabItem>,
        active: Option<u32>,
        m: &mut dyn FnMut(&str) -> f32,
    ) -> Option<RectDip> {
        let same = self.active == active
            && self.slots.len() == items.len()
            && self.slots.iter().zip(&items).all(|(s, i)| s.item == *i);
        let added = items
            .iter()
            .any(|i| !self.slots.iter().any(|s| s.item.id == i.id));
        let active_changed = self.active != active;
        let old_scroll = self.scroll;

        let old = std::mem::take(&mut self.slots);
        let mut slots = Vec::with_capacity(items.len());
        for (idx, it) in items.into_iter().enumerate() {
            let same_slot = |s: &&Slot| s.content_w.is_some() && s.item == it;
            let reuse = old
                .get(idx)
                .filter(same_slot)
                .or_else(|| old.iter().find(same_slot));
            let (content_w, shown, shown_w) = match reuse {
                Some(s) => (s.content_w, s.shown.clone(), s.shown_w),
                None => {
                    let tag_w = if it.exited { self.tag_width(m) } else { 0.0 };
                    let (c, sh, sw) = Self::measure_item(&it, tag_w, m);
                    (Some(c), sh, sw)
                }
            };
            slots.push(Slot {
                item: it,
                content_w,
                shown,
                shown_w,
            });
        }
        self.slots = slots;
        self.active = active;
        self.relayout();
        if active_changed || added {
            self.reveal_active();
        }
        if let Some(p) = self.pressed
            && self.index_of(p.id).is_none()
        {
            self.pressed = None;
        }
        self.hover = self.ptr.and_then(|p| self.target_at(p));
        (!same || self.scroll != old_scroll).then(|| self.bar())
    }

    /// 未測定のタブを測る（`dpi_changed` の後の最初の描画の前）。
    pub(super) fn ensure_measured(&mut self, m: &mut dyn FnMut(&str) -> f32) {
        if self.slots.iter().all(|s| s.content_w.is_some()) {
            return;
        }
        for i in 0..self.slots.len() {
            if self.slots[i].content_w.is_some() {
                continue;
            }
            let tag_w = if self.slots[i].item.exited {
                self.tag_width(m)
            } else {
                0.0
            };
            let (c, sh, sw) = Self::measure_item(&self.slots[i].item, tag_w, m);
            let s = &mut self.slots[i];
            s.content_w = Some(c);
            s.shown = sh;
            s.shown_w = sw;
        }
        self.relayout();
        self.reveal_active();
    }

    /// DPI・フォントの変更：測定値を全部捨てる（次の描画の前に `ensure_measured` で測り直す）。
    pub(super) fn dpi_changed(&mut self) {
        for s in &mut self.slots {
            s.content_w = None;
            s.shown = s.item.label.clone();
            s.shown_w = 0.0;
        }
        self.tag_w = None;
        self.glyph_w = [0.0; 4];
        self.relayout();
    }

    /// `×`・中ボタンの押下を覚えているか（`Up` で照合する間）。
    pub(super) fn has_press(&self) -> bool {
        self.pressed.is_some()
    }

    /// 測定用の要約。
    pub(super) fn probe(&self) -> TermBarProbe {
        TermBarProbe {
            tabs: self
                .slots
                .iter()
                .zip(&self.lay.tabs)
                .map(|(s, r)| (s.item.id, *r))
                .collect(),
            add: self.add,
        }
    }

    // ---- マウス ----

    /// `p` の下の対象。矢印・空き・見出しの外は `None`。
    fn target_at(&self, p: PointDip) -> Option<Target> {
        if self.add.contains(p) {
            return Some(Target::Add);
        }
        match self.lay.hit(p) {
            TabHit::Tab(i) => Some(Target::Tab(self.slots[i].item.id)),
            TabHit::Close(i) => Some(Target::Close(self.slots[i].item.id)),
            _ => None,
        }
    }

    /// 対象の見えている矩形（無効化用）。
    fn target_rect(&self, t: Target) -> Option<RectDip> {
        match t {
            Target::Add => Some(self.add),
            Target::Tab(id) | Target::Close(id) => {
                clip(self.lay.tabs[self.index_of(id)?], self.lay.view)
            }
        }
    }

    /// 押下（見出しの中）。左の本体は前面化、＋は追加、矢印はスクロール。× と中ボタンは `Up` で照合する。
    pub(super) fn down(&mut self, e: &MouseEvent) -> TermMouse {
        let mut out = TermMouse::default();
        self.ptr = Some(e.pos);
        self.pressed = None;
        if self.add.contains(e.pos) {
            if e.button == MouseButton::Left {
                out.command = Some(Command::TerminalNew);
            }
            return out;
        }
        let hit = self.lay.hit(e.pos);
        let target = match hit {
            TabHit::Tab(i) => Some((self.slots[i].item.id, false)),
            TabHit::Close(i) => Some((self.slots[i].item.id, true)),
            _ => None,
        };
        match (e.button, hit) {
            (MouseButton::Left, TabHit::Tab(_)) => {
                out.command = target.map(|(id, _)| Command::TerminalActivate(id));
            }
            // × は押しただけでは何も起きない（前面も変わらない：TB10）
            (MouseButton::Left, TabHit::Close(_)) => {
                self.pressed = target.map(|(id, _)| Press {
                    id,
                    close: true,
                    button: MouseButton::Left,
                });
            }
            (MouseButton::Left, TabHit::ArrowLeft | TabHit::ArrowRight) => {
                let dir = if hit == TabHit::ArrowLeft {
                    Dir::Left
                } else {
                    Dir::Right
                };
                let s = self.lay.step(dir);
                if s != self.scroll {
                    self.scroll = s;
                    self.relayout();
                    out.invalidate = Some(self.bar());
                    self.refresh_hover(&mut out);
                }
            }
            (MouseButton::Middle, _) => {
                self.pressed = target.map(|(id, _)| Press {
                    id,
                    close: false,
                    button: MouseButton::Middle,
                });
            }
            _ => {}
        }
        out
    }

    /// 離した（どこでも）。押した対象と同じ対象の上なら閉じる（TB04・TB05）。
    pub(super) fn up(&mut self, e: &MouseEvent) -> TermMouse {
        let mut out = TermMouse::default();
        let Some(p) = self.pressed else {
            return out;
        };
        if p.button != e.button {
            return out;
        }
        self.pressed = None;
        let hit = match self.target_at(e.pos) {
            Some(Target::Tab(id)) => id == p.id && !p.close,
            Some(Target::Close(id)) => id == p.id,
            _ => false,
        };
        if hit {
            out.command = Some(Command::TerminalCloseId(p.id));
        }
        out
    }

    /// ポインタの移動。別の対象に入ったときだけ `track_hover`。
    pub(super) fn moved(&mut self, p: PointDip) -> TermMouse {
        let mut out = TermMouse::default();
        self.ptr = self.bar().contains(p).then_some(p);
        self.refresh_hover(&mut out);
        out
    }

    /// `Leave`：ウィンドウから出た。
    pub(super) fn leave(&mut self) -> TermMouse {
        let mut out = TermMouse::default();
        self.ptr = None;
        self.pressed = None;
        self.refresh_hover(&mut out);
        out
    }

    fn refresh_hover(&mut self, out: &mut TermMouse) {
        let new = self.ptr.and_then(|p| self.target_at(p));
        let old = self.hover;
        self.hover = new;
        let id = |t: Option<Target>| match t {
            Some(Target::Tab(i) | Target::Close(i)) => (Some(i), false),
            Some(Target::Add) => (None, true),
            None => (None, false),
        };
        if id(old) == id(new) {
            return;
        }
        let a = old.and_then(|t| self.target_rect(t));
        let b = new.and_then(|t| self.target_rect(t));
        out.invalidate = union_opt(out.invalidate, union_opt(a, b));
        out.track_hover |= new.is_some();
    }

    // ---- 描画 ----

    fn glyph(&mut self, r: &mut dyn Renderer, g: usize) -> f32 {
        if self.glyph_w[g] <= 0.0 {
            self.glyph_w[g] = r.measure_text(glyph_str(g), FontRole::Ui).w;
        }
        self.glyph_w[g]
    }

    fn draw_glyph(
        &mut self,
        r: &mut dyn Renderer,
        g: usize,
        area: RectDip,
        line_h: f32,
        color: Color,
    ) {
        let w = self.glyph(r, g);
        let o = PointDip {
            x: area.x + ((area.w - w) / 2.0).max(0.0),
            y: area.y + ((area.h - line_h) / 2.0).max(0.0),
        };
        r.draw_text(glyph_str(g), FontRole::Ui, o, color);
    }

    /// 見出しを描く（`dirty` に交差する部分だけ）。タブが無いときは「ターミナル」の見出し。
    pub(super) fn paint(&mut self, r: &mut dyn Renderer, t: &Theme, dirty: RectDip, line_h: f32) {
        let bar = self.bar();
        r.fill_rect(bar, t.chrome_bg);
        let view = self.lay.view;
        if self.slots.is_empty() {
            let w = r.measure_text(messages::TERMINAL_HEADING, FontRole::Ui).w;
            // 描画器にクリップが無い：全部入るときだけ描く
            if HEADING_PAD + w <= self.lay.bar.w {
                let o = PointDip {
                    x: bar.x + HEADING_PAD,
                    y: bar.y + ((bar.h - line_h) / 2.0).max(0.0),
                };
                r.draw_text(messages::TERMINAL_HEADING, FontRole::Ui, o, t.chrome_fg);
            }
        }
        for i in 0..self.slots.len() {
            let tab = self.lay.tabs[i];
            let Some(vis) = clip(tab, view) else { continue };
            if !vis.intersects(&dirty) {
                continue;
            }
            let id = self.slots[i].item.id;
            let exited = self.slots[i].item.exited;
            let active = self.active == Some(id);
            let hovered = matches!(self.hover, Some(Target::Tab(h) | Target::Close(h)) if h == id);
            if active {
                r.fill_rect(vis, t.tab_active_bg);
            } else if hovered {
                r.fill_rect(vis, t.chrome_hover);
            }
            // 描画器にクリップが無い：全部が表示域に入っているタブだけ文字を描く
            if tab.x < view.x - 0.01 || tab.right() > view.right() + 0.01 {
                continue;
            }
            let ty = tab.y + ((tab.h - line_h) / 2.0).max(0.0);
            let nx = tab.x + NAME_LEFT;
            let (shown, shown_w) = (self.slots[i].shown.clone(), self.slots[i].shown_w);
            r.draw_text(&shown, FontRole::Ui, PointDip { x: nx, y: ty }, t.chrome_fg);
            if exited {
                let o = PointDip {
                    x: nx + shown_w + TAG_GAP,
                    y: ty,
                };
                r.draw_text(
                    messages::TERMINAL_EXITED_TAG,
                    FontRole::Ui,
                    o,
                    t.line_number,
                );
            }
            // × は前面かホバー中のタブだけ
            if active || hovered {
                self.draw_glyph(r, G_CLOSE, close_rect(tab), line_h, t.chrome_fg);
            }
        }
        if self.lay.arrows {
            for (g, a) in [
                (G_LEFT, self.lay.left_arrow),
                (G_RIGHT, self.lay.right_arrow),
            ] {
                if a.intersects(&dirty) {
                    r.fill_rect(a, t.chrome_bg);
                    self.draw_glyph(r, g, a, line_h, t.chrome_fg);
                }
            }
        }
        if self.add.intersects(&dirty) {
            let bg = if self.hover == Some(Target::Add) {
                t.chrome_hover
            } else {
                t.chrome_bg
            };
            r.fill_rect(self.add, bg);
            self.draw_glyph(r, G_ADD, self.add, line_h, t.chrome_fg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::LIGHT;
    use ulide_platform::fake::{DrawOp, RecordingRenderer};
    use ulide_platform::ui::MouseKind;

    const BAR: RectDip = RectDip {
        x: 100.0,
        y: 300.0,
        w: 400.0,
        h: TERM_BAR_H,
    };

    /// 半角 8 DIP 相当（文字数 × 8）。
    fn m(s: &str) -> f32 {
        s.chars().count() as f32 * 8.0
    }

    fn item(id: u32, exited: bool) -> TermTabItem {
        TermTabItem {
            id,
            label: format!("{id}: cmd.exe"),
            exited,
        }
    }

    fn bar_with(items: Vec<TermTabItem>, active: Option<u32>, bar: RectDip) -> TermBar {
        let mut b = TermBar::new(bar);
        b.set_items(items, active, &mut m);
        b
    }

    fn ev(kind: MouseKind, button: MouseButton, p: PointDip) -> MouseEvent {
        MouseEvent {
            kind,
            button,
            pos: p,
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn mid(r: RectDip) -> PointDip {
        PointDip {
            x: r.x + r.w / 2.0,
            y: r.y + r.h / 2.0,
        }
    }

    fn body(b: &TermBar, id: u32) -> PointDip {
        let r = b.probe().tabs.iter().find(|t| t.0 == id).unwrap().1;
        PointDip {
            x: r.x + 20.0,
            y: r.y + r.h / 2.0,
        }
    }

    fn paint_ops(b: &mut TermBar) -> Vec<DrawOp> {
        let mut r = RecordingRenderer::new();
        let all = RectDip {
            x: 0.0,
            y: 0.0,
            w: 2000.0,
            h: 2000.0,
        };
        b.paint(&mut r, &LIGHT, all, 16.0);
        r.ops
    }

    fn has_text(ops: &[DrawOp], text: &str) -> bool {
        ops.iter()
            .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == text))
    }

    fn has_fill(ops: &[DrawOp], rect: RectDip, color: Color) -> bool {
        ops.iter()
            .any(|o| matches!(o, DrawOp::FillRect { r, c } if *r == rect && *c == color))
    }

    #[test]
    fn tb01_one_tab_and_add_button_at_22_dip() {
        let b = bar_with(vec![item(1, false)], Some(1), BAR);
        let p = b.probe();
        assert_eq!(p.tabs.len(), 1);
        assert_eq!(p.tabs[0].1.h, 22.0);
        assert_eq!(p.tabs[0].1.x, BAR.x);
        assert_eq!(p.add.w, 24.0);
        assert_eq!(p.add.h, 22.0);
        assert_eq!(p.add.right(), BAR.right());
        assert!(p.tabs[0].1.right() <= p.add.x);
    }

    #[test]
    fn tb02_active_by_background_and_exited_by_text() {
        let mut b = bar_with(vec![item(1, false), item(2, true)], Some(1), BAR);
        let tabs = b.probe().tabs;
        let ops = paint_ops(&mut b);
        assert!(has_fill(&ops, tabs[0].1, LIGHT.tab_active_bg));
        assert!(!has_fill(&ops, tabs[1].1, LIGHT.tab_active_bg));
        assert!(has_text(&ops, messages::TERMINAL_EXITED_TAG));
        // 終了済みが無ければ印は出ない
        let mut b = bar_with(vec![item(1, false)], Some(1), BAR);
        assert!(!has_text(&paint_ops(&mut b), messages::TERMINAL_EXITED_TAG));
    }

    #[test]
    fn tb03_left_press_on_body_activates() {
        let mut b = bar_with(vec![item(1, false), item(2, false)], Some(1), BAR);
        let out = b.down(&ev(MouseKind::Down, MouseButton::Left, body(&b, 2)));
        assert_eq!(out.command, Some(Command::TerminalActivate(2)));
    }

    #[test]
    fn tb06_add_button_creates_terminal() {
        let mut b = bar_with(vec![item(1, false)], Some(1), BAR);
        let p = mid(b.probe().add);
        let out = b.down(&ev(MouseKind::Down, MouseButton::Left, p));
        assert_eq!(out.command, Some(Command::TerminalNew));
    }

    #[test]
    fn tb04_close_button_closes_only_when_released_on_the_same_close_button() {
        let mut b = bar_with(vec![item(1, false), item(2, false)], Some(1), BAR);
        let tabs = b.probe().tabs;
        let x2 = mid(close_rect(tabs[1].1));
        // 押しただけでは閉じない。同じ × の上で離すと閉じる
        let out = b.down(&ev(MouseKind::Down, MouseButton::Left, x2));
        assert_eq!(out.command, None);
        let out = b.up(&ev(MouseKind::Up, MouseButton::Left, x2));
        assert_eq!(out.command, Some(Command::TerminalCloseId(2)));
        // 外（別のタブの ×・本体・見出しの外）で離せば何もしない
        for away in [
            mid(close_rect(tabs[0].1)),
            body(&b, 1),
            PointDip { x: 0.0, y: 0.0 },
        ] {
            b.down(&ev(MouseKind::Down, MouseButton::Left, x2));
            let out = b.up(&ev(MouseKind::Up, MouseButton::Left, away));
            assert_eq!(out.command, None);
        }
        // 押下は残らない
        let out = b.up(&ev(MouseKind::Up, MouseButton::Left, x2));
        assert_eq!(out.command, None);
    }

    #[test]
    fn tb05_middle_button_closes_the_tab_it_was_pressed_and_released_on() {
        let mut b = bar_with(vec![item(1, false), item(2, false)], Some(1), BAR);
        let out = b.down(&ev(MouseKind::Down, MouseButton::Middle, body(&b, 2)));
        assert_eq!(out.command, None);
        let out = b.up(&ev(MouseKind::Up, MouseButton::Middle, body(&b, 2)));
        assert_eq!(out.command, Some(Command::TerminalCloseId(2)));
        // 別のタブの上で離せば閉じない
        b.down(&ev(MouseKind::Down, MouseButton::Middle, body(&b, 2)));
        let out = b.up(&ev(MouseKind::Up, MouseButton::Middle, body(&b, 1)));
        assert_eq!(out.command, None);
    }

    #[test]
    fn tb10_pressing_a_back_tabs_close_button_does_not_change_the_active_tab() {
        let mut b = bar_with(vec![item(1, false), item(2, false)], Some(1), BAR);
        let tabs = b.probe().tabs;
        let x2 = mid(close_rect(tabs[1].1));
        let out = b.down(&ev(MouseKind::Down, MouseButton::Left, x2));
        assert_eq!(
            out.command, None,
            "押しただけでは TerminalActivate も出ない"
        );
        assert!(b.has_press());
        let ops = paint_ops(&mut b);
        assert!(has_fill(&ops, tabs[0].1, LIGHT.tab_active_bg));
        assert!(!has_fill(&ops, tabs[1].1, LIGHT.tab_active_bg));
    }

    fn many(n: u32) -> Vec<TermTabItem> {
        (1..=n).map(|i| item(i, false)).collect()
    }

    #[test]
    fn tb07_overflow_shows_arrows_and_active_is_fully_visible() {
        let mut b = bar_with(many(8), Some(1), BAR);
        assert!(b.lay.arrows);
        // 末尾を前面にすると全部見える位置まで動く
        b.set_items(many(8), Some(8), &mut m);
        let p = b.probe();
        let last = p.tabs[7].1;
        assert!(last.x >= b.lay.view.x - 0.01 && last.right() <= b.lay.view.right() + 0.01);
        // 追加ボタンは矢印・表示域と重ならない
        assert!(b.lay.view.right() <= p.add.x);
        assert!(b.lay.right_arrow.right() <= p.add.x + 0.01);
        // 追加で増えたタブが前面なら見える
        let mut items = many(9);
        items[8].label = "9: cmd.exe".into();
        b.set_items(items, Some(9), &mut m);
        let last = b.probe().tabs[8].1;
        assert!(last.right() <= b.lay.view.right() + 0.01);
    }

    #[test]
    fn tb08_arrow_scrolls_until_hidden_neighbour_is_fully_visible() {
        let mut b = bar_with(many(8), Some(1), BAR);
        let before = b.probe().tabs[0].1.x;
        let right = mid(b.lay.right_arrow);
        let out = b.down(&ev(MouseKind::Down, MouseButton::Left, right));
        assert_eq!(out.command, None);
        assert!(out.invalidate.is_some());
        assert!(b.probe().tabs[0].1.x < before);
        // 隠れていた隣のタブが全部見える
        let hidden = b
            .probe()
            .tabs
            .iter()
            .find(|(_, r)| r.right() > b.lay.view.right() + 0.01)
            .map(|t| t.0);
        assert!(hidden.is_some());
        let first_visible_right = b
            .probe()
            .tabs
            .iter()
            .filter(|(_, r)| r.right() <= b.lay.view.right() + 0.01)
            .count();
        assert!(first_visible_right >= 1);
        // 左矢印で戻る
        let left = mid(b.lay.left_arrow);
        b.down(&ev(MouseKind::Down, MouseButton::Left, left));
        assert_eq!(b.probe().tabs[0].1.x, before);
    }

    #[test]
    fn tb09_empty_shows_heading() {
        let mut b = bar_with(vec![], None, BAR);
        assert!(has_text(&paint_ops(&mut b), messages::TERMINAL_HEADING));
        let mut b = bar_with(vec![item(1, false)], Some(1), BAR);
        assert!(!has_text(&paint_ops(&mut b), messages::TERMINAL_HEADING));
    }

    #[test]
    fn close_press_does_not_activate_and_up_closes_only_on_same_target() {
        let mut b = bar_with(vec![item(1, false), item(2, false)], Some(1), BAR);
        let r2 = b.probe().tabs[1].1;
        let x = mid(close_rect(r2));
        let out = b.down(&ev(MouseKind::Down, MouseButton::Left, x));
        assert_eq!(out.command, None);
        let out = b.up(&ev(MouseKind::Up, MouseButton::Left, x));
        assert_eq!(out.command, Some(Command::TerminalCloseId(2)));
        // 外で離せば何もしない
        b.down(&ev(MouseKind::Down, MouseButton::Left, x));
        let out = b.up(&ev(MouseKind::Up, MouseButton::Left, body(&b, 1)));
        assert_eq!(out.command, None);
        // 中クリックは同じタブの上で閉じる
        b.down(&ev(MouseKind::Down, MouseButton::Middle, body(&b, 2)));
        let out = b.up(&ev(MouseKind::Up, MouseButton::Middle, body(&b, 2)));
        assert_eq!(out.command, Some(Command::TerminalCloseId(2)));
    }

    #[test]
    fn remeasures_only_changed_labels_and_after_dpi_change() {
        let calls = std::cell::Cell::new(0);
        let mut counting = |s: &str| {
            calls.set(calls.get() + 1);
            m(s)
        };
        let mut b = TermBar::new(BAR);
        b.set_items(many(3), Some(1), &mut counting);
        let first = calls.get();
        assert_eq!(first, 3);
        b.set_items(many(3), Some(2), &mut counting);
        assert_eq!(calls.get(), first);
        b.dpi_changed();
        b.ensure_measured(&mut counting);
        assert_eq!(calls.get(), first + 3);
    }

    #[test]
    fn hover_invalidates_and_requests_tracking() {
        let mut b = bar_with(vec![item(1, false), item(2, false)], Some(1), BAR);
        let out = b.moved(body(&b, 2));
        assert!(out.invalidate.is_some() && out.track_hover);
        assert_eq!(b.moved(body(&b, 2)).invalidate, None);
        assert!(b.leave().invalidate.is_some());
    }
}
