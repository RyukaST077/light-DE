//! タブバー（M-029 §4.2、data-model §7、research R-08〜R-11、contracts/core-tabs.md §7）。
//!
//! - 配置と当たり判定は純関数（[`layout`]・[`TabBarLayout::hit`]・[`TabBarLayout::ensure_visible`]・
//!   [`TabBarLayout::step`]）。タブ幅は表示名の幅 ＋ 40 を 80〜240 DIP に収める（名前が 200 DIP を超えたら
//!   末尾を「…」で切る）。合計がバーの幅を超えたときだけ両端に 20 DIP の矢印を出す。
//! - 表示名の幅は名前（と読み取り専用の印）が変わったタブだけ測り直す（`Slot` のキャッシュ）。
//! - 描画器にクリップが無いので、表示域からはみ出したタブは背景だけ表示域に切り、文字は全部収まる
//!   ときだけ描く（A-011 の `step` で隠れたタブは全部見える位置まで動く）。
//! - 閉じるボタンの当たり判定（[`TabHit::Close`]）は、描いていない状態（保存済みの非アクティブな
//!   タブ）でも常に有効（マウスを乗せると `×` が出る：FR-008）。
//! - ツールチップはクライアント領域に自前で描く（R-10）。`Hover` で出て、`Leave`・別のタブへの移動・
//!   クリック・キー入力で消える。出す／消すときの無効化は表示位置が描画の時にしか決まらない
//!   （文字の幅が要る）ので、出すときは「ウィンドウ幅 × タブの下 4 DIP から 1 行分」の保守的な帯を返し、
//!   描画で実際の矩形に置き換える（消すときは実際の矩形）。
//! - タイマーは使わない（ホバーの時間計測は OS の `TME_HOVER`）。

use super::{TABBAR_H, fit_text};
use crate::command::Command;
use crate::messages;
use crate::theme::Theme;
use ulide_platform::ui::{
    Color, FontRole, MouseButton, MouseEvent, PointDip, PopupEntry, PopupMenu, RectDip, Renderer,
};

/// タブバーの高さ（= `Shell` のタブバー領域の高さ）。
pub const TAB_H: f32 = TABBAR_H;
/// スクロール矢印の幅（左右とも）。
pub const ARROW_W: f32 = 20.0;
/// タブ幅の下限・上限・余白（表示名の幅に足す）。
pub const TAB_MIN_W: f32 = 80.0;
pub const TAB_MAX_W: f32 = 240.0;
pub const TAB_PAD: f32 = 40.0;
/// 表示名（と読み取り専用の印）に使える幅の上限。これを超えたら名前の末尾を「…」で切る。
pub const NAME_MAX_W: f32 = TAB_MAX_W - TAB_PAD;
/// 閉じるボタン（正方形）の一辺と、タブの右端からの距離。
pub const CLOSE_SIZE: f32 = 16.0;
pub const CLOSE_RIGHT_PAD: f32 = 8.0;
/// 表示名の左の余白。
const NAME_LEFT: f32 = 12.0;
/// 表示名と `[読み取り専用]` の間隔。
const RO_GAP: f32 = 6.0;
/// ツールチップの余白（枠の内側）と、タブの下端からの距離。
const TIP_PAD_X: f32 = 6.0;
const TIP_PAD_Y: f32 = 3.0;
const TIP_GAP: f32 = 4.0;

/// タブバーに出す 1 つのタブ（`Tabs` から作る：data-model §7）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabItem {
    /// `TabId` の値。
    pub id: u32,
    /// 表示名（同名のタブは「名前 — 親フォルダ」まで含む：S-16）。
    pub name: String,
    /// ツールチップ：フルパス、または「無題-n（未保存）」。
    pub tooltip: String,
    pub dirty: bool,
    pub ro: bool,
    /// 保存済み（パスがある）か。「パスのコピー」の有効・無効に使う（単位 #5：FR-013）。
    pub has_path: bool,
    /// ディスク上に無い（`TabDisplay.missing`）：表示名の前に `[ディスク上に無し]`、表示名に取り消し線
    /// （単位 #9：FR-018、R-08）。
    pub missing: bool,
    pub conflict: bool,
}

/// 当たり判定の結果（添字は `items` の並び）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabHit {
    Tab(usize),
    Close(usize),
    ArrowLeft,
    ArrowRight,
    Empty,
}

/// `step` の向き。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
}

/// ポップアップメニューの持ち主（`menu_result` の振り分け：R-11）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupOwner {
    MenuBar,
    Tab(u32),
    /// エディタの右クリック・Shift+F10 のメニュー（単位 #5：R-13、data-model §5）。
    Editor,
    /// ファイルツリーの右クリック・Shift+F10 のメニュー（単位 #9：R-10、CM06〜CM08）。
    Tree,
    /// ターミナルの右クリックメニュー（単位 #12：SCR-001 §4.5）。
    Terminal,
    /// ソース管理パネルの右クリックメニュー（単位 #23）。
    SourceControl,
}

/// タブ幅：表示名（と印）の幅 ＋ 40 を 80〜240 に収める。
pub fn tab_width(content_w: f32) -> f32 {
    (content_w + TAB_PAD).clamp(TAB_MIN_W, TAB_MAX_W)
}

/// タブの矩形の中の閉じるボタンの矩形（右端から 8 DIP、縦中央の 16 DIP 四方）。
pub fn close_rect(tab: RectDip) -> RectDip {
    RectDip {
        x: tab.right() - CLOSE_RIGHT_PAD - CLOSE_SIZE,
        y: tab.y + ((tab.h - CLOSE_SIZE) / 2.0).max(0.0),
        w: CLOSE_SIZE,
        h: CLOSE_SIZE,
    }
}

/// タブバーの配置（純関数 [`layout`] の結果）。
#[derive(Clone, Debug, PartialEq)]
pub struct TabBarLayout {
    pub bar: RectDip,
    /// タブを並べる表示域（矢印があるときはバーの両端 20 DIP を除く）。
    pub view: RectDip,
    pub arrows: bool,
    pub left_arrow: RectDip,
    pub right_arrow: RectDip,
    /// タブ幅の合計。
    pub total: f32,
    pub max_scroll: f32,
    /// 範囲に収めたスクロール量。
    pub scroll: f32,
    /// 各タブの矩形（表示域の外にスクロールで隠れたものも計算する）。
    pub tabs: Vec<RectDip>,
}

/// `widths`（タブ幅。[`tab_width`] の結果）を `bar` に並べる。`scroll` は `0..=max_scroll` に収める。
pub fn layout(widths: &[f32], bar: RectDip, scroll: f32) -> TabBarLayout {
    let total: f32 = widths.iter().sum();
    let arrows = total > bar.w;
    let (view, left_arrow, right_arrow) = if arrows {
        let aw = ARROW_W.min(bar.w / 2.0);
        (
            RectDip {
                x: bar.x + aw,
                y: bar.y,
                w: (bar.w - 2.0 * aw).max(0.0),
                h: bar.h,
            },
            RectDip {
                x: bar.x,
                y: bar.y,
                w: aw,
                h: bar.h,
            },
            RectDip {
                x: bar.right() - aw,
                y: bar.y,
                w: aw,
                h: bar.h,
            },
        )
    } else {
        let none = RectDip {
            x: bar.x,
            y: bar.y,
            w: 0.0,
            h: 0.0,
        };
        (bar, none, none)
    };
    let max_scroll = (total - view.w).max(0.0);
    let scroll = if scroll.is_finite() {
        scroll.clamp(0.0, max_scroll)
    } else {
        0.0
    };
    let mut x = view.x - scroll;
    let tabs = widths
        .iter()
        .map(|&w| {
            let r = RectDip {
                x,
                y: bar.y,
                w,
                h: bar.h,
            };
            x += w;
            r
        })
        .collect();
    TabBarLayout {
        bar,
        view,
        arrows,
        left_arrow,
        right_arrow,
        total,
        max_scroll,
        scroll,
        tabs,
    }
}

/// `a` と `b` の共通部分（面積があるときだけ）。
pub(super) fn clip(a: RectDip, b: RectDip) -> Option<RectDip> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let r = a.right().min(b.right());
    let btm = a.bottom().min(b.bottom());
    (r > x && btm > y).then_some(RectDip {
        x,
        y,
        w: r - x,
        h: btm - y,
    })
}

/// 2 つの矩形を含む最小の矩形。
pub(super) fn union_rect(a: RectDip, b: RectDip) -> RectDip {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    RectDip {
        x,
        y,
        w: a.right().max(b.right()) - x,
        h: a.bottom().max(b.bottom()) - y,
    }
}

/// `Option` 同士の和。
pub(super) fn union_opt(a: Option<RectDip>, b: Option<RectDip>) -> Option<RectDip> {
    match (a, b) {
        (Some(a), Some(b)) => Some(union_rect(a, b)),
        (a, None) => a,
        (None, b) => b,
    }
}

impl TabBarLayout {
    /// `p` の当たり判定。表示域の外（矢印の内側ではなく）にスクロールで隠れたタブは当たらない（B14）。
    /// 矢印は `arrows` のときだけ。バーの外は `Empty`。
    pub fn hit(&self, p: PointDip) -> TabHit {
        if !self.bar.contains(p) {
            return TabHit::Empty;
        }
        if self.arrows {
            if self.left_arrow.contains(p) {
                return TabHit::ArrowLeft;
            }
            if self.right_arrow.contains(p) {
                return TabHit::ArrowRight;
            }
        }
        if self.view.contains(p) {
            for (i, t) in self.tabs.iter().enumerate() {
                if t.contains(p) {
                    return if close_rect(*t).contains(p) {
                        TabHit::Close(i)
                    } else {
                        TabHit::Tab(i)
                    };
                }
            }
        }
        TabHit::Empty
    }

    /// タブ `i` の表示域に対する範囲 `[左, 右)`（スクロール量を引く前の、先頭タブの左端が 0）。
    fn span(&self, i: usize) -> (f32, f32) {
        let t = self.tabs[i];
        let l = t.x - self.view.x + self.scroll;
        (l, l + t.w)
    }

    /// タブ `i` が表示域に全部入るようにした後のスクロール量（はみ出した側の端に合わせる：FR-021）。
    pub fn ensure_visible(&self, i: usize) -> f32 {
        if i >= self.tabs.len() {
            return self.scroll;
        }
        let (l, r) = self.span(i);
        let mut s = self.scroll;
        if l < s {
            s = l;
        } else if r > s + self.view.w {
            s = r - self.view.w;
        }
        s.clamp(0.0, self.max_scroll)
    }

    /// 矢印 1 回のスクロール後のスクロール量（A-011）：その方向に一部でも隠れている最初のタブが
    /// 全部見える位置。端なら変わらない。
    pub fn step(&self, dir: Dir) -> f32 {
        const EPS: f32 = 0.01;
        let s = self.scroll;
        let new = match dir {
            // 右に一部隠れているタブを全部見える位置へ（表示域より広いタブは左端を合わせる。
            // それでも進まないなら次のタブへ）
            Dir::Right => (0..self.tabs.len())
                .map(|i| self.span(i))
                .filter(|&(_, r)| r > s + self.view.w + EPS)
                .map(|(l, r)| (r - self.view.w).min(l))
                .find(|&to| to > s + EPS),
            Dir::Left => (0..self.tabs.len())
                .map(|i| self.span(i))
                .rev()
                .find(|&(l, _)| l < s - EPS)
                .map(|(l, _)| l),
        };
        new.map_or(s, |v| v.clamp(0.0, self.max_scroll))
    }
}

/// 名前を `avail` DIP に収めた末尾「…」付きの文字列とその幅（二分探索）。
pub(super) fn fit_name(name: &str, avail: f32, m: &mut dyn FnMut(&str) -> f32) -> (String, f32) {
    let chars: Vec<char> = name.chars().collect();
    let cand = |k: usize| -> String { chars[..k].iter().collect::<String>() + "…" };
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if m(&cand(mid)) <= avail {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let s = cand(lo);
    let w = m(&s);
    (s, w)
}

/// 1 つのタブの測定結果：(内容の幅（名前＋印。切る前）、描く名前、描く名前の幅)。
/// `missing_w` は `[ディスク上に無し]` の幅（`item.missing` のときだけ使う。名前の前に置く）。
fn measure_item(
    item: &TabItem,
    ro_w: f32,
    missing_w: f32,
    m: &mut dyn FnMut(&str) -> f32,
) -> (f32, String, f32) {
    let ro_extra = if item.ro { RO_GAP + ro_w } else { 0.0 };
    let missing_extra = if item.missing {
        missing_w + RO_GAP
    } else {
        0.0
    };
    let conflict_extra = if item.conflict && !item.missing {
        RO_GAP + m("⚠")
    } else {
        0.0
    };
    let extra = ro_extra + missing_extra + conflict_extra;
    let name_w = m(&item.name);
    let content = name_w + extra;
    if content <= NAME_MAX_W {
        (content, item.name.clone(), name_w)
    } else {
        let (s, w) = fit_name(&item.name, (NAME_MAX_W - extra).max(0.0), m);
        (content, s, w)
    }
}

/// タブの表示値と測定結果。
#[derive(Clone, Debug)]
struct Slot {
    item: TabItem,
    /// 名前（＋ `[読み取り専用]`）の幅。`None`＝未測定（次の描画で測る。当たり判定は下限の幅）。
    name_w: Option<f32>,
    /// 描く名前（長ければ末尾「…」）と、その幅。
    shown: String,
    shown_w: f32,
}

/// 押した対象（`Up` で照合する：R-11）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    id: u32,
    /// 閉じるボタンを押したか（中クリックはタブ全体）。
    close: bool,
    button: MouseButton,
}

/// タブバーへのマウス入力の結果（`Shell` が `MouseResult` に写す）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct TabMouse {
    pub command: Option<Command>,
    pub invalidate: Option<RectDip>,
    pub track_hover: bool,
    /// 右クリックされたタブの番号（メニューを開く）。
    pub menu_for: Option<u32>,
}

/// 測定用の状態の要約（`ULIDE_PERF_READY` があるときだけ：data-model §9）。DIP。
#[derive(Clone, Debug, PartialEq)]
pub struct TabBarProbe {
    /// (タブの番号, 計算上の矩形。スクロールで表示域の外に出たものも含む)。
    pub tabs: Vec<(u32, RectDip)>,
    pub scroll: f32,
    pub max_scroll: f32,
    pub arrows: bool,
    /// タブの表示域。
    pub view: RectDip,
    /// (左矢印, 右矢印)。矢印が無いとき `None`。
    pub arrow_rects: Option<(RectDip, RectDip)>,
    pub hover: Option<(u32, bool)>,
    pub tooltip: Option<u32>,
}

/// グリフの幅のキャッシュの添字。
const G_CLOSE: usize = 0;
const G_DIRTY: usize = 1;
const G_LEFT: usize = 2;
const G_RIGHT: usize = 3;

/// タブバーの状態（`Shell` が 1 つ持つ）。
#[derive(Debug)]
pub(super) struct TabBar {
    slots: Vec<Slot>,
    active: Option<u32>,
    scroll: f32,
    lay: TabBarLayout,
    client_w: f32,
    /// UI フォントの行の高さ（描画で更新。ツールチップの保守的な矩形に使う）。
    line_h: f32,
    ro_w: Option<f32>,
    /// `[ディスク上に無し]` の幅（初回だけ測る：単位 #9）。
    missing_w: Option<f32>,
    glyph_w: [f32; 4],
    hover: Option<(u32, bool)>,
    pressed: Option<Press>,
    tooltip: Option<(u32, RectDip)>,
    /// バーの中の最後のポインタ位置（タブが動いた後にホバーを取り直すため）。
    ptr: Option<PointDip>,
}

impl TabBar {
    /// 既定：「無題-1」のタブが 1 つ（アプリが `set_tabs` で置き換えるまでの表示）。
    pub(super) fn new(bar: RectDip, client_w: f32) -> Self {
        let item = TabItem {
            id: 1,
            name: messages::untitled(1),
            tooltip: messages::untitled_tooltip(1),
            dirty: false,
            conflict: false,
            ro: false,
            has_path: false,
            missing: false,
        };
        let shown = item.name.clone();
        let mut s = Self {
            slots: vec![Slot {
                item,
                name_w: None,
                shown,
                shown_w: 0.0,
            }],
            active: Some(1),
            scroll: 0.0,
            lay: layout(&[], bar, 0.0),
            client_w,
            line_h: 20.0,
            ro_w: None,
            missing_w: None,
            glyph_w: [0.0; 4],
            hover: None,
            pressed: None,
            tooltip: None,
            ptr: None,
        };
        s.relayout();
        s
    }

    fn relayout(&mut self) {
        let widths: Vec<f32> = self
            .slots
            .iter()
            .map(|s| tab_width(s.name_w.unwrap_or(0.0)))
            .collect();
        self.lay = layout(&widths, self.lay.bar, self.scroll);
        self.scroll = self.lay.scroll;
    }

    /// バーの矩形・クライアントの幅が変わった（リサイズ・パネルの開閉・分割線）。
    pub(super) fn set_bar(&mut self, bar: RectDip, client_w: f32) {
        self.client_w = client_w;
        if bar != self.lay.bar {
            self.lay.bar = bar;
            self.relayout();
        }
    }

    pub(super) fn active_name(&self) -> Option<&str> {
        let id = self.active?;
        self.slots
            .iter()
            .find(|s| s.item.id == id)
            .map(|s| s.item.name.as_str())
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.slots.iter().position(|s| s.item.id == id)
    }

    /// タブ `id` に保存先のパスがあるか（「パスのコピー」の有効・無効：FR-013。無いタブは false）。
    pub(super) fn has_path(&self, id: u32) -> bool {
        self.index_of(id)
            .is_some_and(|i| self.slots[i].item.has_path)
    }

    /// タブ `id` の表示域に見えている部分の矩形。
    fn visible_rect(&self, id: u32) -> Option<RectDip> {
        let i = self.index_of(id)?;
        clip(self.lay.tabs[i], self.lay.view)
    }

    /// `[読み取り専用]` の幅（初回だけ測る）。
    fn ro_width(&mut self, m: &mut dyn FnMut(&str) -> f32) -> f32 {
        *self.ro_w.get_or_insert_with(|| m(messages::TAB_READ_ONLY))
    }

    /// `[ディスク上に無し]` の幅（初回だけ測る）。
    fn missing_width(&mut self, m: &mut dyn FnMut(&str) -> f32) -> f32 {
        *self
            .missing_w
            .get_or_insert_with(|| m(messages::TAB_MISSING))
    }

    /// アクティブなタブの名前だけを置き換える（`Shell::set_tab_name`）。変わったら true。
    pub(super) fn rename_active(&mut self, name: &str) -> bool {
        let Some(id) = self.active else {
            return false;
        };
        let Some(i) = self.index_of(id) else {
            return false;
        };
        if self.slots[i].item.name == name {
            return false;
        }
        let s = &mut self.slots[i];
        s.item.name = name.to_string();
        s.name_w = None;
        s.shown = name.to_string();
        s.shown_w = 0.0;
        self.relayout();
        true
    }

    /// タブの一覧を置き換える（`Shell::set_tabs`）。名前・印が変わったタブだけ幅を測り直す。
    /// アクティブが変わった、またはタブが増えたときはアクティブなタブを表示域に入れる（FR-021）。
    /// 見た目が変わったら、バーの矩形（と消したツールチップの矩形）の和を返す。
    pub(super) fn set_items(
        &mut self,
        items: Vec<TabItem>,
        active: Option<u32>,
        m: &mut dyn FnMut(&str) -> f32,
    ) -> Option<RectDip> {
        let same = self.active == active
            && self.slots.len() == items.len()
            && self.slots.iter().zip(&items).all(|(s, i)| {
                s.item.id == i.id
                    && s.item.name == i.name
                    && s.item.dirty == i.dirty
                    && s.item.ro == i.ro
                    && s.item.missing == i.missing
                    && s.item.conflict == i.conflict
            });
        let added = items
            .iter()
            .any(|i| !self.slots.iter().any(|s| s.item.id == i.id));
        let active_changed = self.active != active;
        let old_scroll = self.scroll;

        let old = std::mem::take(&mut self.slots);
        let mut slots = Vec::with_capacity(items.len());
        for (idx, it) in items.into_iter().enumerate() {
            let same_slot = |s: &&Slot| {
                s.name_w.is_some()
                    && s.item.id == it.id
                    && s.item.name == it.name
                    && s.item.ro == it.ro
                    && s.item.missing == it.missing
                    && s.item.conflict == it.conflict
            };
            let reuse = old
                .get(idx)
                .filter(same_slot)
                .or_else(|| old.iter().find(same_slot));
            let (name_w, shown, shown_w) = match reuse {
                Some(s) => (s.name_w, s.shown.clone(), s.shown_w),
                None => {
                    let ro_w = if it.ro { self.ro_width(m) } else { 0.0 };
                    let missing_w = if it.missing {
                        self.missing_width(m)
                    } else {
                        0.0
                    };
                    let (c, sh, sw) = measure_item(&it, ro_w, missing_w, m);
                    (Some(c), sh, sw)
                }
            };
            slots.push(Slot {
                item: it,
                name_w,
                shown,
                shown_w,
            });
        }
        self.slots = slots;
        self.active = active;
        self.relayout();
        if (active_changed || added)
            && let Some(i) = active.and_then(|id| self.index_of(id))
        {
            let s = self.lay.ensure_visible(i);
            if s != self.scroll {
                self.scroll = s;
                self.relayout();
            }
        }
        if let Some(p) = self.pressed
            && self.index_of(p.id).is_none()
        {
            self.pressed = None;
        }
        self.hover = self.ptr.and_then(|p| self.hover_at(p));
        let changed = !same || self.scroll != old_scroll;
        let tip_gone = self
            .tooltip
            .is_some_and(|(id, _)| self.index_of(id).is_none());
        let tip = if changed || tip_gone {
            self.hide_tooltip()
        } else {
            None
        };
        changed.then(|| union_opt(Some(self.lay.bar), tip).unwrap_or(self.lay.bar))
    }

    /// 未測定のタブを測る（描画の最初：`Shell::new` の既定のタブ・`set_tab_name`・DPI の変更の後）。
    pub(super) fn ensure_measured(&mut self, m: &mut dyn FnMut(&str) -> f32) {
        if self.slots.iter().all(|s| s.name_w.is_some()) {
            return;
        }
        let mut ro_w = None;
        for i in 0..self.slots.len() {
            if self.slots[i].name_w.is_some() {
                continue;
            }
            if self.slots[i].item.ro && ro_w.is_none() {
                ro_w = Some(self.ro_width(m));
            }
            let missing_w = if self.slots[i].item.missing {
                self.missing_width(m)
            } else {
                0.0
            };
            let (c, sh, sw) = measure_item(&self.slots[i].item, ro_w.unwrap_or(0.0), missing_w, m);
            let s = &mut self.slots[i];
            s.name_w = Some(c);
            s.shown = sh;
            s.shown_w = sw;
        }
        self.relayout();
    }

    /// `WM_DPICHANGED`：測定値を全部捨てる（次の描画で測り直す）。
    pub(super) fn dpi_changed(&mut self) {
        for s in &mut self.slots {
            s.name_w = None;
            s.shown = s.item.name.clone();
            s.shown_w = 0.0;
        }
        self.ro_w = None;
        self.missing_w = None;
        self.glyph_w = [0.0; 4];
        self.tooltip = None;
        self.relayout();
    }

    // ---- ホバー・ツールチップ ----

    /// `p` の下のタブ（本体か閉じるボタンか）。バーの外・矢印・空きは `None`。
    fn hover_at(&self, p: PointDip) -> Option<(u32, bool)> {
        match self.lay.hit(p) {
            TabHit::Tab(i) => Some((self.slots[i].item.id, false)),
            TabHit::Close(i) => Some((self.slots[i].item.id, true)),
            _ => None,
        }
    }

    /// ツールチップを消す。消した矩形（無効化する）を返す。
    pub(super) fn hide_tooltip(&mut self) -> Option<RectDip> {
        self.tooltip.take().map(|(_, r)| r)
    }

    /// ツールチップを出したときの保守的な矩形（ウィンドウ幅 × タブの下 4 DIP から 1 行 ＋ 余白）。
    fn tooltip_estimate(&self) -> RectDip {
        RectDip {
            x: 0.0,
            y: self.lay.bar.bottom() + TIP_GAP,
            w: self.client_w.max(0.0),
            h: self.line_h + 2.0 * TIP_PAD_Y + 2.0,
        }
    }

    // ---- マウス ----

    /// 押下（バーの中。左の `Down`・`DoubleClick`、中・右の `Down`）。ツールチップは呼び出し側が消す。
    pub(super) fn down(&mut self, e: &MouseEvent, double: bool) -> TabMouse {
        let mut out = TabMouse::default();
        self.ptr = Some(e.pos);
        self.pressed = None;
        let hit = self.lay.hit(e.pos);
        let target = match hit {
            TabHit::Tab(i) => Some((self.slots[i].item.id, false)),
            TabHit::Close(i) => Some((self.slots[i].item.id, true)),
            _ => None,
        };
        match (e.button, hit) {
            (MouseButton::Left, TabHit::Tab(_)) => {
                if let Some((id, _)) = target {
                    out.command = Some(Command::TabActivate(id));
                }
            }
            // ダブルクリックの 2 回目は無視（1 回目で閉じて隣のタブが下に来るため）
            (MouseButton::Left, TabHit::Close(_)) if !double => {
                if let Some((id, _)) = target {
                    self.pressed = Some(Press {
                        id,
                        close: true,
                        button: MouseButton::Left,
                    });
                }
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
                    out.invalidate = Some(self.lay.bar);
                    self.refresh_hover(&mut out);
                }
            }
            (MouseButton::Middle, _) => {
                if let Some((id, _)) = target {
                    self.pressed = Some(Press {
                        id,
                        close: false,
                        button: MouseButton::Middle,
                    });
                }
            }
            (MouseButton::Right, _) => out.menu_for = target.map(|(id, _)| id),
            _ => {}
        }
        out
    }

    /// 離した（どこでも）。押した対象と同じ対象の上なら閉じる（B15・B16）。
    pub(super) fn up(&mut self, e: &MouseEvent) -> TabMouse {
        let mut out = TabMouse::default();
        let Some(p) = self.pressed else {
            return out;
        };
        if p.button != e.button {
            return out;
        }
        self.pressed = None;
        let on = match self.lay.hit(e.pos) {
            TabHit::Tab(i) => Some((self.slots[i].item.id, false)),
            TabHit::Close(i) => Some((self.slots[i].item.id, true)),
            _ => None,
        };
        let hit = match on {
            Some((id, on_close)) if id == p.id => !p.close || on_close,
            _ => false,
        };
        if hit {
            out.command = Some(Command::TabCloseId(p.id));
        }
        out
    }

    /// ポインタの移動（キャプチャ中でないとき）。別のタブに入ったときだけ `track_hover`（B20）。
    pub(super) fn moved(&mut self, p: PointDip) -> TabMouse {
        let mut out = TabMouse::default();
        self.ptr = self.lay.bar.contains(p).then_some(p);
        self.refresh_hover(&mut out);
        out
    }

    /// ポインタの位置からホバーを取り直し、見た目が変わる矩形を `out` に足す。
    fn refresh_hover(&mut self, out: &mut TabMouse) {
        let new = self.ptr.and_then(|p| self.hover_at(p));
        let old = self.hover;
        self.hover = new;
        if old.map(|h| h.0) == new.map(|h| h.0) {
            return;
        }
        let a = old.and_then(|h| self.visible_rect(h.0));
        let b = new.and_then(|h| self.visible_rect(h.0));
        let tip = self.hide_tooltip();
        out.invalidate = union_opt(union_opt(out.invalidate, union_opt(a, b)), tip);
        out.track_hover |= new.is_some();
    }

    /// `Hover`（OS のホバー時間の経過）：タブの上ならツールチップを出す（A-010）。
    pub(super) fn hover_event(&mut self, p: PointDip) -> TabMouse {
        let mut out = TabMouse::default();
        if !self.lay.bar.contains(p) {
            return out;
        }
        self.ptr = Some(p);
        let Some((id, _)) = self.hover_at(p) else {
            return out;
        };
        if self.hover.map(|h| h.0) != Some(id) {
            self.hover = self.hover_at(p);
            out.invalidate = self.visible_rect(id);
        }
        if self.tooltip.is_some_and(|(t, _)| t == id) {
            return out;
        }
        let old = self.hide_tooltip();
        let est = self.tooltip_estimate();
        self.tooltip = Some((id, est));
        out.invalidate = union_opt(out.invalidate, union_opt(old, Some(est)));
        out
    }

    /// `Leave`：ウィンドウから出た。
    pub(super) fn leave(&mut self) -> TabMouse {
        let mut out = TabMouse::default();
        self.ptr = None;
        self.pressed = None;
        self.refresh_hover(&mut out);
        out.invalidate = union_opt(out.invalidate, self.hide_tooltip());
        out
    }

    // ---- メニュー ----

    /// 測定用の要約。
    pub(super) fn probe(&self) -> TabBarProbe {
        TabBarProbe {
            tabs: self
                .slots
                .iter()
                .zip(&self.lay.tabs)
                .map(|(s, r)| (s.item.id, *r))
                .collect(),
            scroll: self.lay.scroll,
            max_scroll: self.lay.max_scroll,
            arrows: self.lay.arrows,
            view: self.lay.view,
            arrow_rects: self
                .lay
                .arrows
                .then_some((self.lay.left_arrow, self.lay.right_arrow)),
            hover: self.hover,
            tooltip: self.tooltip.map(|(id, _)| id),
        }
    }

    // ---- 描画 ----

    /// 描く文字の幅（`r` で測ってキャッシュする）。
    fn glyph(&mut self, r: &mut dyn Renderer, g: usize) -> f32 {
        if self.glyph_w[g] <= 0.0 {
            let s = match g {
                G_CLOSE => messages::TAB_CLOSE_MARK,
                G_DIRTY => messages::TAB_DIRTY_MARK,
                G_LEFT => messages::TAB_ARROW_LEFT,
                _ => messages::TAB_ARROW_RIGHT,
            };
            self.glyph_w[g] = r.measure_text(s, FontRole::Ui).w;
        }
        self.glyph_w[g]
    }

    /// 矩形 `area` の中央にグリフを描く。
    fn draw_glyph(
        &mut self,
        r: &mut dyn Renderer,
        g: usize,
        area: RectDip,
        line_h: f32,
        color: Color,
    ) {
        let s = match g {
            G_CLOSE => messages::TAB_CLOSE_MARK,
            G_DIRTY => messages::TAB_DIRTY_MARK,
            G_LEFT => messages::TAB_ARROW_LEFT,
            _ => messages::TAB_ARROW_RIGHT,
        };
        let w = self.glyph(r, g);
        let o = PointDip {
            x: area.x + ((area.w - w) / 2.0).max(0.0),
            y: area.y + ((area.h - line_h) / 2.0).max(0.0),
        };
        r.draw_text(s, FontRole::Ui, o, color);
    }

    /// タブバーを描く（`dirty` に交差するタブだけ。背景は `chrome_bg`）。
    pub(super) fn paint(&mut self, r: &mut dyn Renderer, t: &Theme, dirty: RectDip, line_h: f32) {
        self.line_h = line_h;
        let bar = self.lay.bar;
        r.fill_rect(bar, t.chrome_bg);
        let view = self.lay.view;
        for i in 0..self.slots.len() {
            let tab = self.lay.tabs[i];
            let Some(vis) = clip(tab, view) else { continue };
            if !vis.intersects(&dirty) {
                continue;
            }
            let (id, dirty_mark, ro, missing, conflict) = {
                let it = &self.slots[i].item;
                (
                    it.id,
                    it.dirty || it.conflict,
                    it.ro,
                    it.missing,
                    it.conflict,
                )
            };
            let active = self.active == Some(id);
            let hovered = self.hover.is_some_and(|h| h.0 == id);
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
            let mut nx = tab.x + NAME_LEFT;
            let (shown, shown_w) = (self.slots[i].shown.clone(), self.slots[i].shown_w);
            if missing {
                // ディスク上に無い：名前の前に印、名前に 1 DIP の取り消し線（FR-018）
                let mw = self.missing_w.unwrap_or(0.0);
                r.draw_text(
                    messages::TAB_MISSING,
                    FontRole::Ui,
                    PointDip { x: nx, y: ty },
                    t.line_number,
                );
                nx += mw + RO_GAP;
                let y = ty + line_h / 2.0;
                r.draw_line(
                    PointDip { x: nx, y },
                    PointDip { x: nx + shown_w, y },
                    t.chrome_fg,
                    1.0,
                );
            }
            r.draw_text(&shown, FontRole::Ui, PointDip { x: nx, y: ty }, t.chrome_fg);
            let mut next_mark = nx + shown_w + RO_GAP;
            if conflict && !missing {
                r.draw_text(
                    "⚠",
                    FontRole::Ui,
                    PointDip {
                        x: next_mark,
                        y: ty,
                    },
                    t.warning,
                );
                next_mark += r.measure_text("⚠", FontRole::Ui).w + RO_GAP;
            }
            if ro {
                let o = PointDip {
                    x: next_mark,
                    y: ty,
                };
                r.draw_text(messages::TAB_READ_ONLY, FontRole::Ui, o, t.line_number);
            }
            // 閉じるボタンの位置：ホバー中は ×、未保存は ●、保存済みはアクティブだけ ×（FR-008）
            let g = if hovered || (!dirty_mark && active) {
                Some(G_CLOSE)
            } else if dirty_mark {
                Some(G_DIRTY)
            } else {
                None
            };
            if let Some(g) = g {
                self.draw_glyph(r, g, close_rect(tab), line_h, t.chrome_fg);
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
    }

    /// ツールチップを描く（`paint_chrome` の最後：エディタの上に重なる）。実際の矩形を覚える。
    pub(super) fn paint_tooltip(
        &mut self,
        r: &mut dyn Renderer,
        t: &Theme,
        dirty: RectDip,
        line_h: f32,
    ) {
        self.line_h = line_h;
        let Some((id, _)) = self.tooltip else { return };
        let Some(i) = self.index_of(id) else {
            self.tooltip = None;
            return;
        };
        let max_text = (self.client_w - 2.0 * (TIP_PAD_X + 1.0)).max(0.0);
        let text = fit_text(r, &self.slots[i].item.tooltip, max_text);
        let sz = r.measure_text(&text, FontRole::Ui);
        let w = sz.w + 2.0 * (TIP_PAD_X + 1.0);
        let h = sz.h + 2.0 * (TIP_PAD_Y + 1.0);
        let left = self.lay.tabs[i].x.max(self.lay.bar.x);
        let rect = RectDip {
            x: left.min(self.client_w - w).max(0.0),
            y: self.lay.bar.bottom() + TIP_GAP,
            w,
            h,
        };
        self.tooltip = Some((id, rect));
        if !rect.intersects(&dirty) {
            return;
        }
        r.fill_rect(rect, t.chrome_bg);
        r.stroke_rect(rect, t.focus_border, 1.0);
        let o = PointDip {
            x: rect.x + 1.0 + TIP_PAD_X,
            y: rect.y + 1.0 + TIP_PAD_Y,
        };
        r.draw_text(&text, FontRole::Ui, o, t.chrome_fg);
    }
}

/// タブの右クリックメニュー（B17、A-004）：閉じる(C)・保存(S)・名前を付けて保存(A)・区切り・
/// パスのコピー(P)＝無効。`anchor` はマウスの位置。
pub(super) fn tab_menu(anchor: PointDip, has_path: bool) -> PopupMenu {
    let item = |(id, label, access): (u32, &str, char), enabled: bool| PopupEntry::Item {
        id,
        label: label.to_string(),
        access: Some(access),
        shortcut: None,
        enabled,
    };
    PopupMenu {
        items: vec![
            item(messages::TAB_MENU_CLOSE, true),
            item(messages::TAB_MENU_SAVE, true),
            item(messages::TAB_MENU_SAVE_AS, true),
            PopupEntry::Separator,
            item(messages::TAB_MENU_COPY_PATH, has_path),
        ],
        anchor,
    }
}

/// タブのメニューの項目 ID → コマンド（不明な ID は `None`。「パスのコピー」が有効かは呼び出し側が見る）。
pub(super) fn menu_command(menu_id: u32, tab: u32) -> Option<Command> {
    match menu_id {
        id if id == messages::TAB_MENU_CLOSE.0 => Some(Command::TabCloseId(tab)),
        id if id == messages::TAB_MENU_SAVE.0 => Some(Command::TabSaveId(tab)),
        id if id == messages::TAB_MENU_SAVE_AS.0 => Some(Command::TabSaveAsId(tab)),
        id if id == messages::TAB_MENU_COPY_PATH.0 => Some(Command::TabCopyPath(tab)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::CommandContext;
    use crate::shell::Shell;
    use crate::theme::LIGHT;
    use ulide_platform::fake::{DrawOp, FakeShaper, FakeWindow, RecordingRenderer};
    use ulide_platform::ui::{MenuOutcome, MouseKind, SizeDip, Window};

    const C1200: SizeDip = SizeDip {
        w: 1200.0,
        h: 800.0,
    };

    fn pt(x: f32, y: f32) -> PointDip {
        PointDip { x, y }
    }

    fn item(id: u32, name: &str) -> TabItem {
        TabItem {
            conflict: false,
            id,
            name: name.to_string(),
            tooltip: format!("C:\\work\\{name}"),
            dirty: false,
            ro: false,
            has_path: true,
            missing: false,
        }
    }

    #[test]
    fn cb09_conflict_tab_paints_warning_and_dirty_marks() {
        let mut shell = Shell::new(&LIGHT);
        let mut tab = item(1, "file.txt");
        tab.conflict = true;
        tab.dirty = true;
        let window = FakeWindow::default();
        shell.set_tabs(window.shaper(), vec![tab], Some(1));
        let mut renderer = RecordingRenderer::new();
        let rect = shell.current_layout().tabbar;
        shell.paint_chrome(&mut renderer, rect);
        assert!(renderer.ops.iter().any(
            |op| matches!(op, DrawOp::DrawText { s, c, .. } if s == "⚠" && *c == LIGHT.warning)
        ));
        assert!(
            renderer.ops.iter().any(
                |op| matches!(op, DrawOp::DrawText { s, .. } if s == messages::TAB_DIRTY_MARK)
            )
        );
    }

    /// 名前が `n` 文字の `count` 個のタブ（id は 1 から）。FakeShaper は半角 8 DIP。
    fn items_n(count: u32, n: usize) -> Vec<TabItem> {
        (1..=count)
            .map(|i| {
                let mut name = format!("t{i}");
                while name.chars().count() < n {
                    name.push('x');
                }
                item(i, &name)
            })
            .collect()
    }

    fn shell_with(items: Vec<TabItem>, active: Option<u32>) -> Shell {
        let mut s = Shell::new(&LIGHT);
        s.set_client_size(C1200);
        s.set_tabs(&FakeShaper, items, active);
        s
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

    fn down_fn(s: &mut Shell, b: MouseButton, p: PointDip) -> crate::MouseResult {
        s.on_mouse(&ev(MouseKind::Down, b, p))
    }

    fn up_fn(s: &mut Shell, b: MouseButton, p: PointDip) -> crate::MouseResult {
        s.on_mouse(&ev(MouseKind::Up, b, p))
    }

    fn mv_fn(s: &mut Shell, p: PointDip) -> crate::MouseResult {
        s.on_mouse(&ev(MouseKind::Move, MouseButton::Left, p))
    }

    /// タブ `id` の矩形（計算上）。
    fn rect_of(s: &Shell, id: u32) -> RectDip {
        s.tabbar_probe()
            .tabs
            .iter()
            .find(|(i, _)| *i == id)
            .expect("tab")
            .1
    }

    /// タブ `id` の本文の点。
    fn body(s: &Shell, id: u32) -> PointDip {
        let r = rect_of(s, id);
        pt(r.x + 20.0, r.y + r.h / 2.0)
    }

    /// タブ `id` の閉じるボタンの中心。
    fn close_pt(s: &Shell, id: u32) -> PointDip {
        let c = close_rect(rect_of(s, id));
        pt(c.x + c.w / 2.0, c.y + c.h / 2.0)
    }

    fn paint_ops(s: &mut Shell) -> Vec<DrawOp> {
        let mut r = RecordingRenderer::new();
        s.paint(
            &mut r,
            RectDip {
                x: 0.0,
                y: 0.0,
                w: 2000.0,
                h: 2000.0,
            },
        );
        r.ops
    }

    fn texts_in(ops: &[DrawOp], area: RectDip) -> Vec<String> {
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::DrawText { s, origin, .. } if area.contains(*origin) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    macro_rules! down {
        ($s:ident, $b:expr, $p:expr) => {{
            let p = $p;
            down_fn(&mut $s, $b, p)
        }};
    }
    macro_rules! up {
        ($s:ident, $b:expr, $p:expr) => {{
            let p = $p;
            up_fn(&mut $s, $b, p)
        }};
    }
    macro_rules! mv {
        ($s:ident, $p:expr) => {{
            let p = $p;
            mv_fn(&mut $s, p)
        }};
    }
    macro_rules! feed {
        ($s:ident, $w:expr, $e:expr $(,)?) => {{
            let e = $e;
            feed_fn(&mut $s, $w, e)
        }};
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    // ---- 純関数：B01〜B09 ----

    #[test]
    fn b01_short_name_gets_the_minimum_width() {
        assert_eq!(tab_width(24.0), 80.0);
        let s = shell_with(vec![item(1, "abc")], Some(1));
        assert!(near(rect_of(&s, 1).w, 80.0));
    }

    #[test]
    fn b02_long_name_gets_the_maximum_width_and_is_cut_with_an_ellipsis() {
        assert_eq!(tab_width(240.0), 240.0);
        let name = "a".repeat(30);
        let mut s = shell_with(vec![item(1, &name)], Some(1));
        assert!(near(rect_of(&s, 1).w, 240.0));
        let tab = rect_of(&s, 1);
        let ops = paint_ops(&mut s);
        let shown = texts_in(&ops, tab);
        let cut = shown.iter().find(|t| t.ends_with('…')).expect("名前を切る");
        // 200 DIP に収まる（FakeShaper は「…」を 16 DIP と数える：半角 23 文字 ＋「…」＝200）
        assert_eq!(cut.chars().count(), 24);
        assert!(!shown.contains(&name));
    }

    #[test]
    fn b03_ten_chars_is_120() {
        assert_eq!(tab_width(80.0), 120.0);
        let s = shell_with(vec![item(1, "abcdefghij")], Some(1));
        assert!(near(rect_of(&s, 1).w, 120.0));
    }

    #[test]
    fn b04_no_arrows_when_everything_fits() {
        let s = shell_with(items_n(3, 10), Some(1));
        let p = s.tabbar_probe();
        assert!(!p.arrows);
        assert_eq!(p.max_scroll, 0.0);
        assert_eq!(p.arrow_rects, None);
        let bar = s.current_layout().tabbar;
        assert_eq!(p.view, bar);
        // 先頭のタブはバーの左端
        assert!(near(rect_of(&s, 1).x, bar.x));
        assert!(near(rect_of(&s, 2).x, bar.x + 120.0));
    }

    #[test]
    fn b05_arrows_appear_when_the_total_exceeds_the_bar() {
        // 9 × 120 = 1080 > 956
        let s = shell_with(items_n(9, 10), Some(1));
        let p = s.tabbar_probe();
        let bar = s.current_layout().tabbar;
        assert!(p.arrows);
        assert!(near(p.view.x, bar.x + 20.0) && near(p.view.w, bar.w - 40.0));
        assert!(near(p.max_scroll, 1080.0 - (bar.w - 40.0)));
        let (l, r) = p.arrow_rects.unwrap();
        assert!(near(l.w, 20.0) && near(r.w, 20.0) && near(r.right(), bar.right()));
        // ちょうど収まるときは矢印なし
        let w = layout(&[478.0, 478.0], bar, 0.0);
        assert!(!w.arrows);
        let w = layout(&[478.0, 478.1], bar, 0.0);
        assert!(w.arrows);
    }

    #[test]
    fn b06_activating_the_last_tab_scrolls_it_to_the_right_edge() {
        let s = shell_with(items_n(9, 10), Some(9));
        let p = s.tabbar_probe();
        assert!(near(p.scroll, p.max_scroll));
        assert!(near(rect_of(&s, 9).right(), p.view.right()));
    }

    #[test]
    fn b06_ensure_visible_aligns_the_edge_that_overflows() {
        let bar = RectDip {
            x: 0.0,
            y: 0.0,
            w: 500.0,
            h: 30.0,
        };
        let w = [120.0; 9];
        let l = layout(&w, bar, 0.0);
        // 右にはみ出す：右端を合わせる
        assert!(near(l.ensure_visible(5), 6.0 * 120.0 - l.view.w));
        // 見えているなら変えない
        assert!(near(l.ensure_visible(1), 0.0));
        // 左にはみ出す：左端を合わせる
        let l = layout(&w, bar, 600.0);
        assert!(near(l.ensure_visible(2), 240.0));
        // 範囲外の添字は変えない
        assert!(near(l.ensure_visible(99), 600.0));
    }

    #[test]
    fn b07_step_right_reveals_the_first_partially_hidden_tab() {
        let mut s = shell_with(items_n(9, 10), Some(1));
        let p = s.tabbar_probe();
        let (_, r) = p.arrow_rects.unwrap();
        // view 916：タブ 8 の右端 960 が最初にはみ出す → scroll = 960 − 916 = 44
        let res = down!(s, MouseButton::Left, pt(r.x + 5.0, r.y + 5.0));
        assert!(near(s.tabbar_probe().scroll, 44.0));
        assert_eq!(res.invalidate, Some(s.current_layout().tabbar));
        assert_eq!(res.command, None);
        // さらに右：タブ 9 が全部見える（＝最大）
        down!(s, MouseButton::Left, pt(r.x + 5.0, r.y + 5.0));
        assert!(near(s.tabbar_probe().scroll, s.tabbar_probe().max_scroll));
    }

    #[test]
    fn b08_step_left_reveals_the_first_partially_hidden_tab_on_the_left() {
        let mut s = shell_with(items_n(9, 10), Some(1));
        let (l, r) = s.tabbar_probe().arrow_rects.unwrap();
        down!(s, MouseButton::Left, pt(r.x + 5.0, 5.0 + r.y));
        assert!(near(s.tabbar_probe().scroll, 44.0));
        // タブ 1（0〜120）が左に一部隠れている → scroll 0
        down!(s, MouseButton::Left, pt(l.x + 5.0, l.y + 5.0));
        assert!(near(s.tabbar_probe().scroll, 0.0));
        // 左端では変わらない・無効化もしない
        let res = down!(s, MouseButton::Left, pt(l.x + 5.0, l.y + 5.0));
        assert_eq!(res.invalidate, None);
    }

    #[test]
    fn b08_step_left_stops_at_the_nearest_hidden_tab() {
        let bar = RectDip {
            x: 0.0,
            y: 0.0,
            w: 500.0,
            h: 30.0,
        };
        let l = layout(&[120.0; 9], bar, 300.0);
        // 左に隠れているのは [0,120) [120,240) [240,360)（一部）→ 最も近い 240 に合わせる
        assert!(near(l.step(Dir::Left), 240.0));
        let l = layout(&[120.0; 9], bar, 240.0);
        assert!(near(l.step(Dir::Left), 120.0));
    }

    #[test]
    fn b09_step_right_at_the_end_does_nothing() {
        let mut s = shell_with(items_n(9, 10), Some(9));
        let (_, r) = s.tabbar_probe().arrow_rects.unwrap();
        let before = s.tabbar_probe().scroll;
        let res = down!(s, MouseButton::Left, pt(r.x + 5.0, r.y + 5.0));
        assert!(near(s.tabbar_probe().scroll, before));
        assert_eq!(res.invalidate, None);
    }

    #[test]
    fn step_with_a_tab_wider_than_the_view_aligns_its_left_edge() {
        let bar = RectDip {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 30.0,
        };
        // view 60、タブ幅 80：先頭のタブは左端を合わせても進まないので、次のタブの左端へ
        let l = layout(&[80.0, 80.0, 80.0], bar, 0.0);
        assert!(near(l.step(Dir::Right), 80.0));
    }

    // ---- 当たり判定：B10〜B14 ----

    #[test]
    fn b10_a_point_on_the_close_box_hits_close() {
        let s = shell_with(items_n(3, 10), Some(1));
        let r = rect_of(&s, 2);
        // 閉じるボタン：右端から 24〜8 DIP、縦中央の 16 DIP
        let c = close_rect(r);
        assert!(near(c.right(), r.right() - 8.0) && near(c.w, 16.0) && near(c.h, 16.0));
        assert!(near(c.y, r.y + 7.0));
        let h = s.tabs.lay.hit(pt(c.x + 1.0, c.y + 1.0));
        assert_eq!(h, TabHit::Close(1));
        // 非アクティブで保存済み（描いていない）でも当たる
        let h = s.tabs.lay.hit(close_pt(&s, 3));
        assert_eq!(h, TabHit::Close(2));
    }

    #[test]
    fn b11_a_point_on_the_body_hits_the_tab() {
        let s = shell_with(items_n(3, 10), Some(1));
        let h = s.tabs.lay.hit(body(&s, 2));
        assert_eq!(h, TabHit::Tab(1));
        let r = rect_of(&s, 2);
        // 閉じるボタンの外の右端 8 DIP も本体
        assert_eq!(
            s.tabs.lay.hit(pt(r.right() - 2.0, r.y + 15.0)),
            TabHit::Tab(1)
        );
        // 境界：次のタブの左端は次のタブ
        assert_eq!(s.tabs.lay.hit(pt(r.right(), r.y + 15.0)), TabHit::Tab(2));
    }

    #[test]
    fn b12_arrows_hit_only_when_overflowing() {
        let s = shell_with(items_n(9, 10), Some(1));
        let (l, r) = s.tabbar_probe().arrow_rects.unwrap();
        assert_eq!(s.tabs.lay.hit(pt(l.x + 3.0, l.y + 3.0)), TabHit::ArrowLeft);
        assert_eq!(s.tabs.lay.hit(pt(r.x + 3.0, r.y + 3.0)), TabHit::ArrowRight);
        // 矢印が無いときは先頭のタブ
        let s = shell_with(items_n(2, 10), Some(1));
        let bar = s.current_layout().tabbar;
        assert_eq!(s.tabs.lay.hit(pt(bar.x + 3.0, bar.y + 3.0)), TabHit::Tab(0));
    }

    #[test]
    fn b13_the_blank_right_of_the_last_tab_is_empty() {
        let s = shell_with(items_n(2, 10), Some(1));
        let bar = s.current_layout().tabbar;
        assert_eq!(
            s.tabs.lay.hit(pt(bar.x + 300.0, bar.y + 10.0)),
            TabHit::Empty
        );
        // バーの外
        assert_eq!(s.tabs.lay.hit(pt(bar.x + 3.0, bar.y - 1.0)), TabHit::Empty);
        assert_eq!(
            s.tabs.lay.hit(pt(bar.x + 3.0, bar.bottom() + 1.0)),
            TabHit::Empty
        );
    }

    #[test]
    fn b14_a_tab_scrolled_out_of_the_view_is_never_hit() {
        let s = shell_with(items_n(9, 10), Some(9));
        let p = s.tabbar_probe();
        assert!(near(p.scroll, p.max_scroll));
        let bar = s.current_layout().tabbar;
        // scroll = 164：タブ 1（x = 264 − 164 = 100〜220）は完全に表示域の外
        assert!(rect_of(&s, 1).right() < p.view.x);
        let mut x = bar.x;
        while x < bar.right() {
            let h = s.tabs.lay.hit(pt(x, bar.y + 15.0));
            assert!(
                !matches!(h, TabHit::Tab(0) | TabHit::Close(0)),
                "x={x}: {h:?}"
            );
            x += 1.0;
        }
        // 一部だけ隠れているタブ 2（x = 220〜340）の見えている部分（矢印の右）は当たる
        assert_eq!(
            s.tabs.lay.hit(pt(p.view.x + 2.0, bar.y + 15.0)),
            TabHit::Tab(1)
        );
        // 矢印の下に隠れた部分は矢印
        assert_eq!(
            s.tabs.lay.hit(pt(bar.x + 2.0, bar.y + 15.0)),
            TabHit::ArrowLeft
        );
    }

    // ---- 押下・離す：B15・B16 ----

    #[test]
    fn b15_close_needs_press_and_release_on_the_same_close_box() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        // Down が閉じるボタン、Up が本文 → 何もしない
        let d = down!(s, MouseButton::Left, close_pt(&s, 2));
        assert_eq!(d.command, None, "閉じるボタンの押下ではアクティブにしない");
        let u = up!(s, MouseButton::Left, body(&s, 2));
        assert_eq!(u.command, None);
        // Down が閉じるボタン、Up が別のタブの閉じるボタン → 何もしない
        down!(s, MouseButton::Left, close_pt(&s, 2));
        let u = up!(s, MouseButton::Left, close_pt(&s, 3));
        assert_eq!(u.command, None);
        // 同じ閉じるボタン → TabCloseId
        down!(s, MouseButton::Left, close_pt(&s, 2));
        let u = up!(s, MouseButton::Left, close_pt(&s, 2));
        assert_eq!(u.command, Some(Command::TabCloseId(2)));
        // 押していない Up は何もしない
        let u = up!(s, MouseButton::Left, close_pt(&s, 2));
        assert_eq!(u.command, None);
        // Down が本文 → Up が閉じるボタンでも閉じない
        down!(s, MouseButton::Left, body(&s, 2));
        let u = up!(s, MouseButton::Left, close_pt(&s, 2));
        assert_eq!(u.command, None);
    }

    #[test]
    fn b15_press_on_the_body_activates_immediately() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let d = down!(s, MouseButton::Left, body(&s, 3));
        assert_eq!(d.command, Some(Command::TabActivate(3)));
        // フォーカスはエディタのまま（Down はタブバーでもエディタ領域扱い）
        assert_eq!(s.focus(), crate::Area::Editor);
    }

    #[test]
    fn b15_press_in_the_tab_bar_moves_focus_to_the_editor() {
        let mut s = shell_with(items_n(2, 10), Some(1));
        s.set_focus(crate::Area::Tree);
        let d = down!(s, MouseButton::Left, body(&s, 2));
        assert!(d.repaint);
        assert_eq!(s.focus(), crate::Area::Editor);
    }

    #[test]
    fn b15_double_click_on_the_close_box_does_not_arm_a_second_close() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let d = s.on_mouse(&ev(
            MouseKind::DoubleClick,
            MouseButton::Left,
            close_pt(&s, 2),
        ));
        assert_eq!(d.command, None);
        let u = up!(s, MouseButton::Left, close_pt(&s, 2));
        assert_eq!(u.command, None);
        // 本文のダブルクリックは TabActivate
        let d = s.on_mouse(&ev(MouseKind::DoubleClick, MouseButton::Left, body(&s, 2)));
        assert_eq!(d.command, Some(Command::TabActivate(2)));
    }

    #[test]
    fn b16_middle_click_on_the_same_tab_closes_it() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let d = down!(s, MouseButton::Middle, body(&s, 2));
        assert_eq!(d.command, None);
        let u = up!(s, MouseButton::Middle, body(&s, 2));
        assert_eq!(u.command, Some(Command::TabCloseId(2)));
        // 閉じるボタンの上でもそのタブ
        down!(s, MouseButton::Middle, close_pt(&s, 3));
        let u = up!(s, MouseButton::Middle, body(&s, 3));
        assert_eq!(u.command, Some(Command::TabCloseId(3)));
        // 別のタブで離したら何もしない
        down!(s, MouseButton::Middle, body(&s, 1));
        let u = up!(s, MouseButton::Middle, body(&s, 2));
        assert_eq!(u.command, None);
        // バーの外で離しても何もしない（押下は消える）
        down!(s, MouseButton::Middle, body(&s, 1));
        let u = up!(s, MouseButton::Middle, pt(10.0, 400.0));
        assert_eq!(u.command, None);
        let u = up!(s, MouseButton::Middle, body(&s, 1));
        assert_eq!(u.command, None);
        // 空きの中クリックは何もしない
        let bar = s.current_layout().tabbar;
        down!(s, MouseButton::Middle, pt(bar.x + 500.0, bar.y + 10.0));
        let u = up!(s, MouseButton::Middle, pt(bar.x + 500.0, bar.y + 10.0));
        assert_eq!(u.command, None);
    }

    // ---- 右クリックメニュー：B17 ----

    #[test]
    fn b17_right_click_opens_the_tab_menu_and_remembers_the_owner() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let p = body(&s, 2);
        let d = down!(s, MouseButton::Right, p);
        let m = d.tab_menu.expect("メニュー");
        assert_eq!(m.anchor, p);
        assert_eq!(s.popup_owner, PopupOwner::Tab(2));
        assert_eq!(d.command, None, "右クリックではアクティブにしない");
        let items: Vec<(String, Option<char>, bool)> = m
            .items
            .iter()
            .map(|e| match e {
                PopupEntry::Item {
                    label,
                    access,
                    enabled,
                    ..
                } => (label.clone(), *access, *enabled),
                PopupEntry::Separator => ("-".to_string(), None, false),
            })
            .collect();
        assert_eq!(
            items,
            vec![
                ("閉じる(C)".to_string(), Some('C'), true),
                ("保存(S)".to_string(), Some('S'), true),
                ("名前を付けて保存(A)".to_string(), Some('A'), true),
                ("-".to_string(), None, false),
                // パスのあるタブ（ツールチップ＝フルパス）では有効（単位 #5：FR-013）
                ("パスのコピー(P)".to_string(), Some('P'), true),
            ]
        );
    }

    #[test]
    fn b17_menu_results_become_tab_commands_and_reset_the_owner() {
        let ctx = CommandContext::default();
        for (id, want) in [
            (1, Some(Command::TabCloseId(2))),
            (2, Some(Command::TabSaveId(2))),
            (3, Some(Command::TabSaveAsId(2))),
            (4, Some(Command::TabCopyPath(2))),
            // 不明な ID・取り消し
            (9, None),
            (0, None),
        ] {
            let mut s = shell_with(items_n(3, 10), Some(1));
            down!(s, MouseButton::Right, body(&s, 2));
            let out = s.on_menu_result(MenuOutcome::Selected(id), &ctx);
            assert_eq!(
                out.commands,
                want.into_iter().collect::<Vec<_>>(),
                "id {id}"
            );
            assert!(out.handled);
            assert_eq!(s.popup_owner, PopupOwner::MenuBar);
            // メニューバーは動かない
            assert_eq!(s.menu_bar_state(), crate::MenuBarState::Inactive);
        }
        let mut s = shell_with(items_n(3, 10), Some(1));
        down!(s, MouseButton::Right, body(&s, 2));
        let out = s.on_menu_result(MenuOutcome::Cancelled, &ctx);
        assert!(out.commands.is_empty());
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
    }

    #[test]
    fn b17_opening_a_menubar_menu_resets_the_owner() {
        let ctx = CommandContext::default();
        let mut s = shell_with(items_n(3, 10), Some(1));
        down!(s, MouseButton::Right, body(&s, 2));
        assert_eq!(s.popup_owner, PopupOwner::Tab(2));
        // メニューが結果なしで閉じられた後にメニューバーを開いても、バーのメニューとして扱う
        assert!(s.open_menu_at(0, &ctx).is_some());
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
        let out = s.on_menu_result(MenuOutcome::Selected(1), &ctx);
        assert_eq!(out.commands, vec![Command::FileNew]);
    }

    #[test]
    fn b17_right_click_off_a_tab_opens_nothing() {
        let mut s = shell_with(items_n(2, 10), Some(1));
        let bar = s.current_layout().tabbar;
        let d = down!(s, MouseButton::Right, pt(bar.x + 600.0, bar.y + 10.0));
        assert!(d.tab_menu.is_none());
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
        // エディタ領域の右クリックも何もしない
        let d = down!(s, MouseButton::Right, pt(600.0, 300.0));
        assert!(d.tab_menu.is_none());
    }

    // ---- 描画：B18・B19 ----

    /// タブ `id` の閉じるボタンの位置に描かれたグリフ。
    fn glyph_at_close(ops: &[DrawOp], s: &Shell, id: u32) -> Vec<String> {
        let c = close_rect(rect_of(s, id));
        texts_in(ops, c)
    }

    #[test]
    fn b18_dirty_tab_shows_a_dot_and_a_cross_while_hovered() {
        let mut items = items_n(2, 10);
        items[1].dirty = true;
        let mut s = shell_with(items, Some(1));
        let ops = paint_ops(&mut s);
        assert_eq!(glyph_at_close(&ops, &s, 2), vec!["●".to_string()]);
        // ホバー：× に変わる（● は出ない）
        mv!(s, body(&s, 2));
        let ops = paint_ops(&mut s);
        assert_eq!(glyph_at_close(&ops, &s, 2), vec!["×".to_string()]);
        // 閉じるボタンの上でも ×
        mv!(s, close_pt(&s, 2));
        let ops = paint_ops(&mut s);
        assert_eq!(glyph_at_close(&ops, &s, 2), vec!["×".to_string()]);
        // 離れると ● に戻る
        mv!(s, pt(600.0, 300.0));
        let ops = paint_ops(&mut s);
        assert_eq!(glyph_at_close(&ops, &s, 2), vec!["●".to_string()]);
    }

    #[test]
    fn b18_the_dot_uses_the_chrome_foreground_colour() {
        let mut items = items_n(1, 10);
        items[0].dirty = true;
        let mut s = shell_with(items, Some(1));
        let ops = paint_ops(&mut s);
        let t = s.theme();
        assert!(ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s, c, .. } if s == "●" && *c == t.chrome_fg
        )));
    }

    #[test]
    fn b19_clean_inactive_tab_without_hover_has_no_close_button() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let ops = paint_ops(&mut s);
        // アクティブ（1）は ×、非アクティブ（2、3）は何も描かない
        assert_eq!(glyph_at_close(&ops, &s, 1), vec!["×".to_string()]);
        assert!(glyph_at_close(&ops, &s, 2).is_empty());
        assert!(glyph_at_close(&ops, &s, 3).is_empty());
        // ホバーすると × が出る
        mv!(s, body(&s, 3));
        let ops = paint_ops(&mut s);
        assert_eq!(glyph_at_close(&ops, &s, 3), vec!["×".to_string()]);
        assert!(glyph_at_close(&ops, &s, 2).is_empty());
    }

    #[test]
    fn tab_backgrounds_follow_the_theme() {
        let mut s = shell_with(items_n(3, 10), Some(2));
        mv!(s, body(&s, 3));
        let ops = paint_ops(&mut s);
        let t = s.theme();
        let fills: Vec<(RectDip, u32)> = ops
            .iter()
            .filter_map(|o| match o {
                DrawOp::FillRect { r, c } => Some((*r, c.0)),
                _ => None,
            })
            .collect();
        assert!(fills.contains(&(rect_of(&s, 2), t.tab_active_bg.0)));
        assert!(fills.contains(&(rect_of(&s, 3), t.chrome_hover.0)));
        // 非アクティブ・非ホバーのタブには専用の塗りは無い（バーの `chrome_bg` のまま）
        assert!(!fills.iter().any(|(r, _)| *r == rect_of(&s, 1)));
        assert!(fills.contains(&(s.current_layout().tabbar, t.chrome_bg.0)));
        // 名前は chrome_fg
        assert!(ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s, c, .. } if s == "t1xxxxxxxx" && *c == t.chrome_fg
        )));
    }

    #[test]
    fn read_only_tab_shows_the_label_in_the_dim_colour_and_counts_toward_the_width() {
        let mut items = items_n(2, 10);
        items[1].ro = true;
        let mut s = shell_with(items, Some(1));
        // 10 文字（80）＋ 6 ＋ [読み取り専用]（全角 6 × 16 ＋ 半角 2 × 8 ＝ 112）＋ 40 ＝ 238
        let w = rect_of(&s, 2).w;
        assert!(near(w, 80.0 + RO_GAP + 112.0 + 40.0), "{w}");
        let ops = paint_ops(&mut s);
        let t = s.theme();
        let tab = rect_of(&s, 2);
        assert!(ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s, c, origin, .. }
                if s == "[読み取り専用]" && *c == t.line_number && tab.contains(*origin)
        )));
        // 名前の右（名前の幅 ＋ 余白の後）に描く
        let origin = ops
            .iter()
            .find_map(|o| match o {
                DrawOp::DrawText { s, origin, .. } if s == "[読み取り専用]" => Some(*origin),
                _ => None,
            })
            .unwrap();
        assert!(near(origin.x, tab.x + NAME_LEFT + 80.0 + RO_GAP));
    }

    #[test]
    fn read_only_tab_cuts_the_name_to_make_room_for_the_label() {
        let mut item1 = item(1, &"a".repeat(30));
        item1.ro = true;
        let mut s = shell_with(vec![item1], Some(1));
        let tab = rect_of(&s, 1);
        assert!(near(tab.w, 240.0));
        let ops = paint_ops(&mut s);
        let cut = texts_in(&ops, tab)
            .into_iter()
            .find(|t| t.ends_with('…'))
            .unwrap();
        // 200 − 6 − 112 = 82 DIP → 半角 8 文字 ＋「…」（16）＝ 80
        assert_eq!(cut.chars().count(), 9);
    }

    #[test]
    fn missing_tab_shows_the_mark_before_the_name_and_a_strike_through_line() {
        let mut items = items_n(2, 5);
        items[1].missing = true;
        let mut s = shell_with(items, Some(1));
        let t = s.theme();
        let tab = rect_of(&s, 2);
        // 5 文字（40）＋ 6 ＋ [ディスク上に無し]（全角 8 × 16 ＋ 半角 2 × 8 ＝ 144）＋ 40 ＝ 230
        assert!(near(tab.w, 40.0 + RO_GAP + 144.0 + 40.0), "{}", tab.w);
        let ops = paint_ops(&mut s);
        let mark = ops
            .iter()
            .find_map(|o| match o {
                DrawOp::DrawText { s, origin, c, .. } if s == "[ディスク上に無し]" => {
                    Some((*origin, *c))
                }
                _ => None,
            })
            .expect("mark");
        assert!(tab.contains(mark.0));
        assert!(near(mark.0.x, tab.x + NAME_LEFT));
        assert_eq!(mark.1, t.line_number);
        // 表示名は印の後ろ
        let name = ops
            .iter()
            .find_map(|o| match o {
                DrawOp::DrawText { s, origin, .. } if s == "t2xxx" => Some(*origin),
                _ => None,
            })
            .expect("name");
        assert!(
            near(name.x, tab.x + NAME_LEFT + 144.0 + RO_GAP),
            "{}",
            name.x
        );
        // 取り消し線：表示名の幅（40）だけ、1 DIP、文字の行の中ほど
        let lines: Vec<_> = ops
            .iter()
            .filter_map(|o| match o {
                DrawOp::DrawLine { a, b, c, width } if tab.contains(*a) => {
                    Some((*a, *b, *c, *width))
                }
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let (a, b, c, w) = lines[0];
        assert!(near(a.x, name.x) && near(b.x, name.x + 40.0) && near(a.y, b.y));
        assert!(a.y > name.y && a.y < name.y + 20.0);
        assert_eq!((c, w), (t.chrome_fg, 1.0));
    }

    #[test]
    fn normal_tab_has_no_missing_mark_and_no_strike_through() {
        let mut s = shell_with(items_n(2, 5), Some(1));
        let ops = paint_ops(&mut s);
        assert!(!ops.iter().any(|o| matches!(o, DrawOp::DrawLine { .. })));
        assert!(
            !ops.iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == "[ディスク上に無し]"))
        );
        assert!(near(rect_of(&s, 2).w, 40.0 + 40.0));
    }

    #[test]
    fn missing_flag_change_remeasures_the_tab_width() {
        let mut items = items_n(1, 5);
        let mut s = shell_with(items.clone(), Some(1));
        let before = rect_of(&s, 1).w;
        items[0].missing = true;
        s.set_tabs(&FakeShaper, items.clone(), Some(1));
        assert!(near(rect_of(&s, 1).w, before + RO_GAP + 144.0));
        // 外れる（保存の成功など）と元の幅へ戻る
        items[0].missing = false;
        s.set_tabs(&FakeShaper, items, Some(1));
        assert!(near(rect_of(&s, 1).w, before));
    }

    #[test]
    fn arrows_are_drawn_only_when_overflowing() {
        let mut s = shell_with(items_n(2, 10), Some(1));
        let ops = paint_ops(&mut s);
        assert!(
            texts_in(&ops, s.current_layout().tabbar)
                .iter()
                .all(|t| t != "‹" && t != "›")
        );
        let mut s = shell_with(items_n(9, 10), Some(1));
        let ops = paint_ops(&mut s);
        let (l, r) = s.tabbar_probe().arrow_rects.unwrap();
        assert_eq!(texts_in(&ops, l), vec!["‹".to_string()]);
        assert_eq!(texts_in(&ops, r), vec!["›".to_string()]);
    }

    #[test]
    fn tabs_scrolled_out_never_paint_outside_the_view() {
        let mut s = shell_with(items_n(9, 10), Some(9));
        let ops = paint_ops(&mut s);
        let bar = s.current_layout().tabbar;
        for o in &ops {
            if let DrawOp::FillRect { r, .. } = o
                && r.y >= bar.y
                && r.bottom() <= bar.bottom() + 0.01
                && r.h <= bar.h
                && r.w < bar.w
            {
                assert!(
                    r.x >= bar.x - 0.01 && r.right() <= bar.right() + 0.01,
                    "{r:?}"
                );
            }
        }
        // 文字もバーの外へは描かない
        for o in &ops {
            if let DrawOp::DrawText { s, origin, .. } = o
                && origin.y >= bar.y
                && origin.y < bar.bottom()
                && origin.x < bar.x + bar.w
                && (s.starts_with('t') || s == "×")
            {
                assert!(origin.x >= bar.x, "{s} {origin:?}");
            }
        }
    }

    // ---- ホバー・ツールチップ：B20 ----

    /// アプリの処理を真似る：`track_hover` なら `track_mouse(true)`。
    fn feed_fn(s: &mut Shell, win: &FakeWindow, e: MouseEvent) -> crate::MouseResult {
        let res = s.on_mouse(&e);
        if res.track_hover {
            win.track_mouse(true);
        }
        if let Some(r) = res.invalidate {
            win.invalidate(Some(r));
        }
        res
    }

    fn mv_ev(p: PointDip) -> MouseEvent {
        ev(MouseKind::Move, MouseButton::Left, p)
    }

    #[test]
    fn b20_hover_shows_the_tooltip_and_leave_hides_it() {
        let win = FakeWindow::new(C1200, 96);
        let mut s = shell_with(items_n(3, 10), Some(1));
        feed!(s, &win, mv_ev(body(&s, 2)));
        assert_eq!(s.tabbar_probe().hover, Some((2, false)));
        assert_eq!(s.tabbar_probe().tooltip, None);
        feed!(
            s,
            &win,
            ev(MouseKind::Hover, MouseButton::Left, body(&s, 2)),
        );
        assert_eq!(s.tabbar_probe().tooltip, Some(2));
        let res = feed!(
            s,
            &win,
            ev(MouseKind::Leave, MouseButton::Left, body(&s, 2)),
        );
        assert_eq!(s.tabbar_probe().tooltip, None);
        assert_eq!(s.tabbar_probe().hover, None);
        // 隠した矩形（とタブ）が無効化される
        let inv = res.invalidate.expect("無効化");
        assert!(inv.intersects(&rect_of(&s, 2)));
        assert!(inv.bottom() > s.current_layout().tabbar.bottom());
    }

    #[test]
    fn b20_track_mouse_is_requested_only_when_entering_a_different_tab() {
        let win = FakeWindow::new(C1200, 96);
        let mut s = shell_with(items_n(3, 10), Some(1));
        // 1 つ目のタブに入る → 要求
        feed!(s, &win, mv_ev(body(&s, 1)));
        // 同じタブの中・閉じるボタンへ → 要求しない
        feed!(s, &win, mv_ev(pt(body(&s, 1).x + 5.0, body(&s, 1).y)));
        feed!(s, &win, mv_ev(close_pt(&s, 1)));
        assert_eq!(win.track_mouse_calls(), vec![true]);
        // 別のタブへ → 要求
        feed!(s, &win, mv_ev(body(&s, 2)));
        assert_eq!(win.track_mouse_calls(), vec![true, true]);
        // 空きへ出て同じタブに戻る → 新しく入ったので要求（OS のホバーは 1 回きり）
        let bar = s.current_layout().tabbar;
        feed!(s, &win, mv_ev(pt(bar.x + 600.0, bar.y + 10.0)));
        assert_eq!(win.track_mouse_calls(), vec![true, true]);
        feed!(s, &win, mv_ev(body(&s, 2)));
        assert_eq!(win.track_mouse_calls(), vec![true, true, true]);
        // 矢印・エディタの上では要求しない
        feed!(s, &win, mv_ev(pt(600.0, 300.0)));
        assert_eq!(win.track_mouse_calls().len(), 3);
    }

    #[test]
    fn b20_moving_to_another_tab_or_clicking_or_a_key_hides_the_tooltip() {
        let win = FakeWindow::new(C1200, 96);
        let mut s = shell_with(items_n(3, 10), Some(1));
        let hover = |s: &mut Shell, id: u32| {
            let p = body(s, id);
            feed_fn(s, &win, mv_ev(p));
            feed_fn(s, &win, ev(MouseKind::Hover, MouseButton::Left, p));
        };
        hover(&mut s, 2);
        assert_eq!(s.tabbar_probe().tooltip, Some(2));
        // 同じタブの中の移動では消えない
        feed!(s, &win, mv_ev(pt(body(&s, 2).x + 3.0, body(&s, 2).y)));
        assert_eq!(s.tabbar_probe().tooltip, Some(2));
        // 別のタブへ
        let res = feed!(s, &win, mv_ev(body(&s, 3)));
        assert_eq!(s.tabbar_probe().tooltip, None);
        assert!(res.invalidate.is_some());
        // クリック
        hover(&mut s, 3);
        assert_eq!(s.tabbar_probe().tooltip, Some(3));
        let res = down!(s, MouseButton::Left, body(&s, 3));
        assert_eq!(s.tabbar_probe().tooltip, None);
        assert!(res.invalidate.is_some());
        // クリックはエディタの上でも消す
        feed!(s, &win, mv_ev(body(&s, 3)));
        feed!(
            s,
            &win,
            ev(MouseKind::Hover, MouseButton::Left, body(&s, 3))
        );
        assert_eq!(s.tabbar_probe().tooltip, Some(3));
        down!(s, MouseButton::Left, pt(600.0, 300.0));
        assert_eq!(s.tabbar_probe().tooltip, None);
        // キー入力
        feed!(s, &win, mv_ev(body(&s, 1)));
        feed!(
            s,
            &win,
            ev(MouseKind::Hover, MouseButton::Left, body(&s, 1))
        );
        assert_eq!(s.tabbar_probe().tooltip, Some(1));
        let r = s.dismiss_tooltip();
        assert!(r.is_some());
        assert_eq!(s.tabbar_probe().tooltip, None);
        assert_eq!(s.dismiss_tooltip(), None);
    }

    #[test]
    fn hover_without_a_prior_move_still_shows_the_tooltip_and_ignores_non_tabs() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let bar = s.current_layout().tabbar;
        let res = s.on_mouse(&ev(
            MouseKind::Hover,
            MouseButton::Left,
            pt(bar.x + 600.0, bar.y + 10.0),
        ));
        assert_eq!(res.invalidate, None);
        assert_eq!(s.tabbar_probe().tooltip, None);
        let res = s.on_mouse(&ev(MouseKind::Hover, MouseButton::Left, body(&s, 2)));
        assert_eq!(s.tabbar_probe().tooltip, Some(2));
        let inv = res.invalidate.unwrap();
        // タブと、その下 4 DIP から始まる保守的な帯の和
        assert!(inv.intersects(&rect_of(&s, 2)));
        assert!(inv.bottom() > bar.bottom() + 4.0);
        // 同じタブへの 2 回目の Hover は何もしない
        let res = s.on_mouse(&ev(MouseKind::Hover, MouseButton::Left, body(&s, 2)));
        assert_eq!(res.invalidate, None);
    }

    #[test]
    fn tooltip_is_drawn_last_below_the_tab_with_a_border_and_stays_inside_the_window() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        s.on_mouse(&mv_ev(body(&s, 2)));
        s.on_mouse(&ev(MouseKind::Hover, MouseButton::Left, body(&s, 2)));
        let ops = paint_ops(&mut s);
        let t = s.theme();
        let tab = rect_of(&s, 2);
        let bar = s.current_layout().tabbar;
        // 枠（focus_border、1 DIP）が最後の方にあり、その中に chrome_bg の塗りと文字
        let (i, rect) = ops
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, o)| match o {
                DrawOp::StrokeRect { r, c, width }
                    if *c == t.focus_border && *width == 1.0 && r.y > bar.bottom() =>
                {
                    Some((i, *r))
                }
                _ => None,
            })
            .expect("ツールチップの枠");
        assert!(near(rect.y, bar.bottom() + 4.0));
        assert!(near(rect.x, tab.x));
        assert!(
            matches!(&ops[i - 1], DrawOp::FillRect { r, c } if *r == rect && *c == t.chrome_bg)
        );
        let DrawOp::DrawText {
            s: text,
            font,
            c,
            origin,
        } = &ops[i + 1]
        else {
            panic!("枠の次は文字");
        };
        assert_eq!(text, "C:\\work\\t2xxxxxxxx");
        assert_eq!(*font, FontRole::Ui);
        assert_eq!(*c, t.chrome_fg);
        assert!(rect.contains(*origin));
        assert!(i + 2 == ops.len(), "ツールチップが最後に描かれる");
    }

    #[test]
    fn tooltip_is_shifted_left_to_stay_inside_the_window() {
        // 末尾のタブをアクティブにして、右端のタブに長いパスのツールチップを出す
        let mut items = items_n(9, 10);
        items[8].tooltip = format!("C:\\very\\long\\path\\{}", "d".repeat(60));
        let mut s = shell_with(items, Some(9));
        s.on_mouse(&mv_ev(body(&s, 9)));
        s.on_mouse(&ev(MouseKind::Hover, MouseButton::Left, body(&s, 9)));
        let _ = paint_ops(&mut s);
        let (_, rect) = s.tabs.tooltip.expect("ツールチップ");
        assert!(rect.x >= 0.0 && rect.right() <= C1200.w + 0.01, "{rect:?}");
        assert!(rect.x < rect_of(&s, 9).x, "左へずらす");
    }

    #[test]
    fn tooltip_text_wider_than_the_window_is_cut() {
        let mut items = items_n(1, 10);
        items[0].tooltip = "x".repeat(400);
        let mut s = shell_with(items, Some(1));
        s.on_mouse(&mv_ev(body(&s, 1)));
        s.on_mouse(&ev(MouseKind::Hover, MouseButton::Left, body(&s, 1)));
        let _ = paint_ops(&mut s);
        let (_, rect) = s.tabs.tooltip.unwrap();
        assert!(rect.x >= 0.0 && rect.right() <= C1200.w + 0.01, "{rect:?}");
    }

    #[test]
    fn hover_is_not_updated_while_a_splitter_is_dragged() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let sp = s.current_layout().tree_splitter.unwrap();
        let d = down!(s, MouseButton::Left, pt(sp.x + 1.0, 300.0));
        assert_eq!(d.capture, Some(true));
        let res = mv!(s, body(&s, 2));
        assert_eq!(s.tabbar_probe().hover, None);
        assert!(!res.track_hover);
        let res = s.on_mouse(&ev(MouseKind::Hover, MouseButton::Left, body(&s, 2)));
        assert_eq!(s.tabbar_probe().tooltip, None);
        assert_eq!(res.invalidate, None);
        up!(s, MouseButton::Left, pt(sp.x + 1.0, 300.0));
        // ドラッグが終わればホバーを取り直す
        mv!(s, body(&s, 2));
        assert_eq!(s.tabbar_probe().hover, Some((2, false)));
    }

    #[test]
    fn hover_changes_invalidate_only_the_affected_tabs() {
        let mut s = shell_with(items_n(5, 10), Some(1));
        let res = mv!(s, body(&s, 2));
        assert_eq!(res.invalidate, Some(rect_of(&s, 2)));
        // 同じタブの中の移動は無効化しない
        let res = mv!(s, pt(body(&s, 2).x + 4.0, body(&s, 2).y));
        assert_eq!(res.invalidate, None);
        // 本文 → 閉じるボタン（同じタブ）も見た目は変わらない
        let res = mv!(s, close_pt(&s, 2));
        assert_eq!(res.invalidate, None);
        assert_eq!(s.tabbar_probe().hover, Some((2, true)));
        // 2 → 3：2 つのタブの和
        let res = mv!(s, body(&s, 3));
        let u = union_rect(rect_of(&s, 2), rect_of(&s, 3));
        assert_eq!(res.invalidate, Some(u));
        // バーを出る：そのタブだけ
        let res = mv!(s, pt(600.0, 300.0));
        assert_eq!(res.invalidate, Some(rect_of(&s, 3)));
        assert!(!res.repaint);
    }

    // ---- set_tabs ----

    #[test]
    fn new_shell_starts_with_one_untitled_tab() {
        let s = {
            let mut s = Shell::new(&LIGHT);
            s.set_client_size(C1200);
            s
        };
        let p = s.tabbar_probe();
        assert_eq!(p.tabs.len(), 1);
        assert_eq!(p.tabs[0].0, 1);
        assert_eq!(s.title(), "無題-1 — Ultra Lightweight IDE");
        assert!(near(p.tabs[0].1.w, 80.0));
    }

    #[test]
    fn set_tab_name_renames_the_active_item() {
        let mut s = shell_with(items_n(3, 10), Some(2));
        let bar = s.current_layout().tabbar;
        assert_eq!(s.set_tab_name("main.rs"), Some(bar));
        assert_eq!(s.set_tab_name("main.rs"), None);
        assert_eq!(s.title(), "main.rs — Ultra Lightweight IDE");
        let ops = paint_ops(&mut s);
        assert!(texts_in(&ops, rect_of(&s, 2)).contains(&"main.rs".to_string()));
        // 幅が測り直される（7 文字 × 8 ＋ 40 ＝ 96。描画の測定器は 7 DIP なので 89）
        assert!(rect_of(&s, 2).w < 120.0);
        // 他のタブは変わらない
        assert!(near(rect_of(&s, 1).w, 120.0));
    }

    #[test]
    fn set_tabs_returns_the_bar_only_when_something_visible_changed() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        let bar = s.current_layout().tabbar;
        // 同じ内容（ツールチップだけ違う）→ None
        let mut same = items_n(3, 10);
        same[0].tooltip = "別のパス".to_string();
        assert_eq!(s.set_tabs(&FakeShaper, same, Some(1)), None);
        // アクティブの変更
        assert_eq!(s.set_tabs(&FakeShaper, items_n(3, 10), Some(2)), Some(bar));
        // dirty の変更
        let mut d = items_n(3, 10);
        d[2].dirty = true;
        assert_eq!(s.set_tabs(&FakeShaper, d.clone(), Some(2)), Some(bar));
        assert_eq!(s.set_tabs(&FakeShaper, d, Some(2)), None);
    }

    #[test]
    fn set_tabs_measures_only_the_tabs_whose_name_changed() {
        let mut tb = TabBar::new(
            RectDip {
                x: 0.0,
                y: 0.0,
                w: 956.0,
                h: 30.0,
            },
            1200.0,
        );
        let calls: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
        let mut m = |s: &str| {
            calls.borrow_mut().push(s.to_string());
            s.chars().count() as f32 * 8.0
        };
        let a = items_n(4, 10);
        tb.set_items(a.clone(), Some(1), &mut m);
        assert_eq!(calls.borrow().len(), 4);
        calls.borrow_mut().clear();
        // 3 番目だけ名前が変わった
        let mut b = a.clone();
        b[2].name = "renamed.rs".to_string();
        tb.set_items(b.clone(), Some(1), &mut m);
        assert_eq!(*calls.borrow(), vec!["renamed.rs".to_string()]);
        calls.borrow_mut().clear();
        // 並びが変わっても（閉じて詰まる）測り直さない
        b.remove(0);
        tb.set_items(b.clone(), Some(2), &mut m);
        assert!(calls.borrow().is_empty(), "{:?}", calls.borrow());
        // dirty・ツールチップの変化も測り直さない
        b[0].dirty = true;
        b[1].tooltip = "x".to_string();
        tb.set_items(b, Some(2), &mut m);
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn set_tabs_scrolls_the_active_tab_into_view_when_it_changes_or_a_tab_is_added() {
        let mut s = shell_with(items_n(9, 10), Some(1));
        assert!(near(s.tabbar_probe().scroll, 0.0));
        // アクティブを末尾へ
        s.set_tabs(&FakeShaper, items_n(9, 10), Some(9));
        let p = s.tabbar_probe();
        assert!(near(p.scroll, p.max_scroll));
        // 手でスクロールしても（矢印）、アクティブもタブ数も変わらない更新では動かない
        let (l, _) = p.arrow_rects.unwrap();
        down!(s, MouseButton::Left, pt(l.x + 5.0, l.y + 5.0));
        let scrolled = s.tabbar_probe().scroll;
        assert!(scrolled < p.max_scroll);
        let mut d = items_n(9, 10);
        d[0].dirty = true;
        s.set_tabs(&FakeShaper, d, Some(9));
        assert!(near(s.tabbar_probe().scroll, scrolled));
        // タブが増えてアクティブになる → そのタブが見える
        let mut more = items_n(10, 10);
        more[0].dirty = true;
        s.set_tabs(&FakeShaper, more, Some(10));
        let p = s.tabbar_probe();
        assert!(near(rect_of(&s, 10).right(), p.view.right()));
    }

    #[test]
    fn closing_tabs_clamps_the_scroll_and_removes_the_arrows() {
        let mut s = shell_with(items_n(9, 10), Some(9));
        assert!(s.tabbar_probe().scroll > 0.0);
        s.set_tabs(&FakeShaper, items_n(3, 10), Some(3));
        let p = s.tabbar_probe();
        assert!(!p.arrows);
        assert_eq!(p.scroll, 0.0);
        assert_eq!(p.tabs.len(), 3);
    }

    #[test]
    fn set_tabs_drops_state_for_removed_tabs() {
        let win = FakeWindow::new(C1200, 96);
        let mut s = shell_with(items_n(3, 10), Some(1));
        // ホバー中のタブが消える
        feed!(s, &win, mv_ev(body(&s, 3)));
        feed!(
            s,
            &win,
            ev(MouseKind::Hover, MouseButton::Left, body(&s, 3))
        );
        assert_eq!(s.tabbar_probe().tooltip, Some(3));
        let p3 = body(&s, 3);
        let r = s.set_tabs(&FakeShaper, items_n(2, 10), Some(1));
        let r = r.expect("無効化");
        assert!(
            r.bottom() > s.current_layout().tabbar.bottom(),
            "ツールチップの矩形を含む"
        );
        let p = s.tabbar_probe();
        assert_eq!(p.tooltip, None);
        // ポインタはバーの上のまま：空きになったのでホバーなし
        assert_eq!(p.hover, None);
        // 押下中のタブが消えたら、離しても何も起きない
        let mut s = shell_with(items_n(3, 10), Some(1));
        down!(s, MouseButton::Left, close_pt(&s, 3));
        s.set_tabs(&FakeShaper, items_n(2, 10), Some(1));
        let u = up!(s, MouseButton::Left, p3);
        assert_eq!(u.command, None);
    }

    #[test]
    fn hover_follows_the_pointer_after_the_tabs_move() {
        let mut s = shell_with(items_n(3, 10), Some(1));
        mv!(s, body(&s, 2));
        assert_eq!(s.tabbar_probe().hover, Some((2, false)));
        // 先頭のタブが閉じて、ポインタの下には前のタブ 3 が来る
        let p = body(&s, 2);
        let mut rest = items_n(3, 10);
        rest.remove(0);
        s.set_tabs(&FakeShaper, rest, Some(2));
        assert_eq!(s.tabs.lay.hit(p), TabHit::Tab(1));
        assert_eq!(s.tabbar_probe().hover, Some((3, false)));
        // ポインタの下が空きになったらホバーなし
        s.set_tabs(&FakeShaper, items_n(3, 10)[2..].to_vec(), Some(3));
        assert_eq!(s.tabbar_probe().hover, None);
        // ウィンドウを出たら、タブが動いても取り直さない
        mv!(s, body(&s, 3));
        assert_eq!(s.tabbar_probe().hover, Some((3, false)));
        s.on_mouse(&ev(MouseKind::Leave, MouseButton::Left, p));
        s.set_tabs(&FakeShaper, items_n(3, 10), Some(1));
        assert_eq!(s.tabbar_probe().hover, None);
    }

    // ---- 空状態 ----

    #[test]
    fn empty_state_has_no_tabs_the_product_title_and_no_status_items() {
        let mut s = shell_with(items_n(2, 10), Some(1));
        s.set_status_doc(crate::StatusDoc {
            read_only: true,
            dirty: true,
            eol: "LF",
            enc: "UTF-8",
        });
        s.set_status_cursor(Some((3, 4)));
        let st = s.current_layout().status;
        assert!(texts_in(&paint_ops(&mut s), st).contains(&"UTF-8".to_string()));
        assert_eq!(s.set_doc_visible(false), Some(st));
        assert_eq!(s.set_doc_visible(false), None);
        let r = s.set_tabs(&FakeShaper, vec![], None);
        assert_eq!(r, Some(s.current_layout().tabbar));
        assert_eq!(s.title(), "Ultra Lightweight IDE");
        assert!(s.tabbar_probe().tabs.is_empty());
        let ops = paint_ops(&mut s);
        let shown = texts_in(&ops, st);
        for gone in ["UTF-8", "LF", "行 3, 列 4", "● 未保存", "読み取り専用"] {
            assert!(!shown.iter().any(|t| t == gone), "{gone}");
        }
        // タブバーにはタブが無い（背景のみ）
        let bar = s.current_layout().tabbar;
        assert!(texts_in(&ops, bar).is_empty());
        // 戻す
        assert_eq!(s.set_doc_visible(true), Some(st));
        assert!(texts_in(&paint_ops(&mut s), st).contains(&"UTF-8".to_string()));
        // タブが無いバーのクリックは何も起こさない
        let res = down!(s, MouseButton::Left, pt(bar.x + 10.0, bar.y + 10.0));
        assert_eq!(res.command, None);
        let res = down!(s, MouseButton::Right, pt(bar.x + 10.0, bar.y + 10.0));
        assert!(res.tab_menu.is_none());
        // set_tab_name はタブが無ければ何もしない
        assert_eq!(s.set_tab_name("x"), None);
    }

    #[test]
    fn dpi_change_forgets_the_measured_widths() {
        let mut s = shell_with(items_n(2, 10), Some(1));
        assert!(near(rect_of(&s, 1).w, 120.0));
        s.dpi_changed();
        // 描画で測り直す（描画器は 7 DIP／文字：70 ＋ 40 ＝ 110）
        let _ = paint_ops(&mut s);
        assert!(near(rect_of(&s, 1).w, 110.0), "{}", rect_of(&s, 1).w);
    }

    #[test]
    fn tab_bar_clicks_never_reach_the_editor_area() {
        // 呼び出し側は EditorView::contains（＝エディタ領域）で転送を判定する。タブバーは含まれない
        let s = shell_with(items_n(3, 10), Some(1));
        let l = *s.current_layout();
        assert!(l.tabbar.bottom() <= l.editor.y + 0.01);
        let p = body(&s, 2);
        assert!(l.tabbar.contains(p) && !l.editor.contains(p));
    }

    #[test]
    fn menu_command_ids_are_stable() {
        assert_eq!(menu_command(1, 7), Some(Command::TabCloseId(7)));
        assert_eq!(menu_command(2, 7), Some(Command::TabSaveId(7)));
        assert_eq!(menu_command(3, 7), Some(Command::TabSaveAsId(7)));
        assert_eq!(menu_command(4, 7), Some(Command::TabCopyPath(7)));
        assert_eq!(menu_command(5, 7), None);
    }

    /// U13：「パスのコピー」の有効・無効はタブのパスの有無（ツールチップ＝フルパス／「無題-n（未保存）」）。
    #[test]
    fn u13_copy_path_follows_the_tab_path() {
        let ctx = CommandContext::default();
        let mut items = items_n(2, 10);
        items[1].tooltip = crate::messages::untitled_tooltip(2);
        items[1].has_path = false;
        assert!(items[0].has_path && !items[1].has_path);
        let enabled = |m: &PopupMenu| {
            m.items.iter().find_map(|e| match e {
                PopupEntry::Item { id: 4, enabled, .. } => Some(*enabled),
                _ => None,
            })
        };
        let mut s = shell_with(items, Some(1));
        let with_path = down!(s, MouseButton::Right, body(&s, 1))
            .tab_menu
            .expect("メニュー");
        assert_eq!(enabled(&with_path), Some(true));
        let out = s.on_menu_result(MenuOutcome::Selected(4), &ctx);
        assert_eq!(out.commands, vec![Command::TabCopyPath(1)]);
        let without = down!(s, MouseButton::Right, body(&s, 2))
            .tab_menu
            .expect("メニュー");
        assert_eq!(enabled(&without), Some(false), "新規タブはグレー");
        // グレーの項目が届いても実行しない
        let out = s.on_menu_result(MenuOutcome::Selected(4), &ctx);
        assert!(out.commands.is_empty());
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
    }
}
