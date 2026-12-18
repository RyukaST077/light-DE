//! Stash 保存・一覧・適用・ポップ・削除オーバーレイ `StashPicker`（単位 #24）。
//!
//! 画面上部中央に表示し、現在の変更の Stash 保存と既存 Stash の絞り込み・適用・ポップ・削除を
//! 受け付ける。起動時には生成しない（開いたときに作り、閉じたら捨てる：原則 III）。
//! 描画は表示中の行（最大 12）だけとし、入力や Stash 内容に依存する動的テキスト・件数ラベルは
//! すべて `draw_transient_text` / `measure_transient_text` で処理して DirectWrite レイアウト
//! キャッシュの肥大を防ぐ（INC-20261204-001）。

use std::borrow::Cow;

use ulide_core::git::{StashEntry, filter_stashes};
use ulide_core::workspace::escape_display;
use ulide_platform::ui::{
    Clipboard, Color, CursorShape, FontRole, ImeEvent, KeyEvent, MouseButton, MouseEvent,
    MouseKind, PointDip, RectDip, Renderer, SizeDip, TextShaper, layout_owner,
};

use super::text_input::{TextInput, TextInputResult};
use crate::keymap::vk;
use crate::messages::{
    SP_EMPTY, SP_FOOTER_HINT, SP_LOADING, SP_NO_MATCH, SP_PLACEHOLDER, SP_SAVE_DEFAULT,
    sp_save_with_msg,
};
use crate::shell::Area;
use crate::theme::Theme;

/// 画面の最大幅（DIP）。クライアント幅 − `SIDE_MARGIN` が上限。
pub const MAX_W: f32 = 560.0;
/// クライアントの左右に空ける幅の合計（DIP）。
pub const SIDE_MARGIN: f32 = 32.0;
/// エディタ領域の上端から画面の上端までの距離（DIP）。
pub const TOP_GAP: f32 = 8.0;
/// 入力欄の段の高さ（DIP）。
pub const INPUT_ROW_H: f32 = 30.0;
/// 候補 1 行の高さ（DIP）。
pub const ROW_H: f32 = 26.0;
/// 表示する候補の最大行数。
pub const MAX_ROWS: usize = 12;
/// フッター欄（操作案内・件数）の高さ（DIP）。
pub const FOOTER_H: f32 = 22.0;
/// 影の大きさ（DIP）。
pub const SHADOW: f32 = 2.0;

const INPUT_MAX_CHARS: usize = 500;
const PAD: f32 = 4.0;
const INPUT_H: f32 = 22.0;
const TEXT_PAD: f32 = 8.0;
/// ホイール 1 ノッチ（120）で動かす行数。
const WHEEL_ROWS: i32 = 3;
/// インライン操作ボタンの寸法（DIP）。
const BTN_H: f32 = 20.0;
const POP_BTN_W: f32 = 34.0;
const DROP_BTN_W: f32 = 22.0;
const BTN_GAP: f32 = 4.0;
const BTN_RIGHT_PAD: f32 = 6.0;
const MIN_ROW_W_FOR_BTNS: f32 = 140.0;
/// 1 文字の幅の上限見積もり（DIP）。収まる場合は計測を省く。
const MAX_CHAR_W: f32 = 14.0;

const POP_BTN_LABEL: &str = "Pop";
const DROP_BTN_LABEL: &str = "×";

/// `StashPicker` が呼び出し側（app）へ返す動作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StashPickerAction {
    /// 現在の変更を Stash に保存する（入力が空なら `None`、それ以外はトリム済みメッセージ）。
    Save(Option<String>),
    /// 指定の `stash@{n}` を適用する（非破壊）。
    Apply(String),
    /// 指定の `stash@{n}` をポップする（適用して削除）。
    Pop(String),
    /// 指定の `stash@{n}` の削除を要求する（確認ダイアログ `C-012` 経由）。
    Drop { stash_ref: String, message: String },
    /// 何もせず閉じる（Esc）。
    Close,
    /// 閉じて、同じマウス押下イベントを従来の経路へ渡す（画面外クリック）。
    CloseAndPass,
}

/// テスト・測定用の要約（Stash メッセージ・入力文字列そのものは含めない：原則 V）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StashPickerProbe {
    pub open: bool,
    pub loading: bool,
    pub query_chars: usize,
    /// 絞り込み後の Stash 件数（保存行は数えない）。
    pub count: usize,
    pub selected: usize,
    pub can_save: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoverTarget {
    Row(usize),
    Pop(usize),
    Drop(usize),
}

/// `max_w` に収まるよう末尾を「…」で切る（動的文字列専用：キャッシュ汚染防止）。
#[inline(never)]
fn fit_transient<'a>(r: &mut dyn Renderer, s: &'a str, max_w: f32) -> Cow<'a, str> {
    if s.is_empty() || max_w <= 0.0 {
        return Cow::Borrowed("");
    }
    let n_chars = s.chars().count();
    if n_chars as f32 * MAX_CHAR_W <= max_w || r.measure_transient_text(s, FontRole::Ui).w <= max_w
    {
        return Cow::Borrowed(s);
    }
    let (mut lo, mut hi) = (0usize, n_chars.saturating_sub(1));
    let mut cand = String::with_capacity(s.len() + 3);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cut = s.char_indices().nth(mid).map_or(s.len(), |(i, _)| i);
        cand.clear();
        cand.push_str(&s[..cut]);
        cand.push('…');
        if r.measure_transient_text(&cand, FontRole::Ui).w <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let cut = s.char_indices().nth(lo).map_or(s.len(), |(i, _)| i);
    cand.clear();
    cand.push_str(&s[..cut]);
    cand.push('…');
    Cow::Owned(cand)
}

#[inline(never)]
fn push_usize(out: &mut String, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if let Ok(s) = std::str::from_utf8(&buf[i..]) {
        out.push_str(s);
    }
}

#[inline(never)]
fn format_stash_row(entry: &StashEntry) -> String {
    let r_esc = escape_display(&entry.reference);
    let d_esc = escape_display(&entry.date);
    let m_esc = escape_display(&entry.message);
    let mut out = String::with_capacity(r_esc.len() + d_esc.len() + m_esc.len() + 4);
    out.push_str(&r_esc);
    if !d_esc.is_empty() {
        out.push_str("  ");
        out.push_str(&d_esc);
    }
    if !m_esc.is_empty() {
        out.push_str("  ");
        out.push_str(&m_esc);
    }
    out
}

#[inline(never)]
fn draw_centered_static(r: &mut dyn Renderer, rect: RectDip, label: &'static str, fg: Color) {
    let sz = r.measure_text(label, FontRole::Ui);
    r.draw_text(
        label,
        FontRole::Ui,
        PointDip {
            x: rect.x + ((rect.w - sz.w) / 2.0).max(0.0),
            y: rect.y + ((rect.h - sz.h) / 2.0).max(0.0),
        },
        fg,
    );
}

/// Stash 保存・一覧・適用・ポップ・削除オーバーレイ。
#[derive(Debug)]
pub struct StashPicker {
    input: TextInput,
    loading: bool,
    can_save: bool,
    stashes: Vec<StashEntry>,
    filtered: Vec<usize>,
    selected: usize,
    scroll: usize,
    hover: Option<HoverTarget>,
    prev_area: Area,
    rect: RectDip,
    client: SizeDip,
    editor_top: f32,
    wheel_rem: i32,
    drag: bool,
}

impl StashPicker {
    /// オーバーレイを開く。初期状態は読み込み中（`loading = true`）。
    #[inline(never)]
    pub fn open(prev_area: Area, can_save: bool) -> Self {
        Self {
            input: TextInput::new(layout_owner::STASH_PICKER_INPUT, INPUT_MAX_CHARS),
            loading: true,
            can_save,
            stashes: Vec::new(),
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
            hover: None,
            prev_area,
            rect: RectDip::default(),
            client: SizeDip { w: 0.0, h: 0.0 },
            editor_top: 0.0,
            wheel_rem: 0,
            drag: false,
        }
    }

    /// 開いたときのフォーカス領域（閉じたら戻す）。
    pub fn prev_area(&self) -> Area {
        self.prev_area
    }

    /// 入力欄のドラッグ選択中か。
    pub fn is_dragging(&self) -> bool {
        self.drag
    }

    /// 現在の絞り込み／保存メッセージ入力文字列。
    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// Stash 一覧を反映する（読み込み完了）。現在の入力で絞り込みを再計算し配置し直す。
    #[inline(never)]
    pub fn set_stashes(&mut self, stashes: Vec<StashEntry>, can_save: bool) {
        self.loading = false;
        self.stashes = stashes;
        self.can_save = can_save;
        self.recompute();
        self.relayout();
    }

    // ---- 配置 ----

    fn total_rows(&self) -> usize {
        if self.loading {
            0
        } else {
            usize::from(self.can_save) + self.filtered.len()
        }
    }

    fn shown_rows(&self) -> usize {
        self.total_rows().min(MAX_ROWS)
    }

    fn list_h(&self) -> f32 {
        if self.loading || self.total_rows() == 0 {
            ROW_H
        } else {
            self.shown_rows() as f32 * ROW_H
        }
    }

    fn footer_h(&self) -> f32 {
        if self.loading || self.total_rows() == 0 {
            0.0
        } else {
            FOOTER_H
        }
    }

    /// 配置する。幅 = `min(560, client.w − 32)`、x は中央、y = `editor_top + 8`。
    pub fn layout(&mut self, client: SizeDip, editor_top: f32) {
        self.client = client;
        self.editor_top = editor_top;
        self.relayout();
    }

    #[inline(never)]
    fn relayout(&mut self) {
        let w = MAX_W.min(self.client.w - SIDE_MARGIN).max(0.0);
        self.rect = RectDip {
            x: ((self.client.w - w) / 2.0).max(0.0),
            y: self.editor_top + TOP_GAP,
            w,
            h: INPUT_ROW_H + self.list_h() + self.footer_h(),
        };
    }

    /// 画面の矩形。
    pub fn rect(&self) -> RectDip {
        self.rect
    }

    /// 点が画面の中か。
    pub fn contains(&self, p: PointDip) -> bool {
        self.rect.contains(p)
    }

    /// 入力欄の矩形。
    pub fn input_rect(&self) -> RectDip {
        RectDip {
            x: self.rect.x + PAD,
            y: self.rect.y + PAD,
            w: (self.rect.w - 2.0 * PAD).max(0.0),
            h: INPUT_H,
        }
    }

    fn list_top(&self) -> f32 {
        self.rect.y + INPUT_ROW_H
    }

    fn row_rect(&self, slot: usize) -> RectDip {
        RectDip {
            x: self.rect.x + 1.0,
            y: self.list_top() + slot as f32 * ROW_H,
            w: (self.rect.w - 2.0).max(0.0),
            h: ROW_H,
        }
    }

    fn drop_btn_rect(&self, slot: usize) -> Option<RectDip> {
        let row = self.row_rect(slot);
        if row.w < MIN_ROW_W_FOR_BTNS {
            return None;
        }
        let h = BTN_H.min(row.h);
        Some(RectDip {
            x: row.right() - BTN_RIGHT_PAD - DROP_BTN_W,
            y: row.y + ((row.h - h) / 2.0).max(0.0),
            w: DROP_BTN_W,
            h,
        })
    }

    fn pop_btn_rect(&self, slot: usize) -> Option<RectDip> {
        let drop = self.drop_btn_rect(slot)?;
        Some(RectDip {
            x: drop.x - BTN_GAP - POP_BTN_W,
            y: drop.y,
            w: POP_BTN_W,
            h: drop.h,
        })
    }

    fn footer_rect(&self) -> RectDip {
        RectDip {
            x: self.rect.x + 1.0,
            y: self.list_top() + self.list_h(),
            w: (self.rect.w - 2.0).max(0.0),
            h: FOOTER_H,
        }
    }

    fn slot_and_row_at(&self, p: PointDip) -> Option<(usize, usize)> {
        (0..self.shown_rows())
            .find(|&s| self.row_rect(s).contains(p))
            .map(|s| (s, self.scroll + s))
    }

    fn stash_at_row(&self, row: usize) -> Option<&StashEntry> {
        if self.loading {
            return None;
        }
        let offset = usize::from(self.can_save);
        let fi = row.checked_sub(offset)?;
        let &idx = self.filtered.get(fi)?;
        self.stashes.get(idx)
    }

    fn hit_test_hover(&self, p: PointDip) -> Option<HoverTarget> {
        let (slot, idx) = self.slot_and_row_at(p)?;
        if self.stash_at_row(idx).is_some() {
            if self.drop_btn_rect(slot).is_some_and(|r| r.contains(p)) {
                return Some(HoverTarget::Drop(idx));
            }
            if self.pop_btn_rect(slot).is_some_and(|r| r.contains(p)) {
                return Some(HoverTarget::Pop(idx));
            }
        }
        Some(HoverTarget::Row(idx))
    }

    fn hover_is_row(&self, idx: usize) -> bool {
        matches!(
            self.hover,
            Some(HoverTarget::Row(i) | HoverTarget::Pop(i) | HoverTarget::Drop(i)) if i == idx
        )
    }

    // ---- 絞り込み・選択 ----

    fn max_scroll(&self) -> usize {
        self.total_rows().saturating_sub(MAX_ROWS)
    }

    fn ensure_visible(&mut self) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + MAX_ROWS {
            self.scroll = self.selected + 1 - MAX_ROWS;
        }
        self.scroll = self.scroll.min(self.max_scroll());
    }

    #[inline(never)]
    fn recompute(&mut self) {
        if self.loading {
            self.filtered.clear();
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        self.filtered = filter_stashes(&self.stashes, self.input.text());
        let total = self.total_rows();
        if total == 0 {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(total - 1);
            self.ensure_visible();
        }
    }

    fn on_query_changed(&mut self) {
        self.selected = 0;
        self.scroll = 0;
        self.recompute();
        self.relayout();
    }

    fn move_selection(&mut self, to: i64) {
        let total = self.total_rows();
        if total == 0 {
            return;
        }
        self.selected = to.clamp(0, total as i64 - 1) as usize;
        self.ensure_visible();
    }

    #[inline(never)]
    fn confirm_apply_or_save(&self) -> Option<StashPickerAction> {
        if self.loading {
            return None;
        }
        if self.can_save && self.selected == 0 {
            let trimmed = self.input.text().trim();
            let msg = (!trimmed.is_empty()).then(|| trimmed.to_string());
            return Some(StashPickerAction::Save(msg));
        }
        self.stash_at_row(self.selected)
            .map(|entry| StashPickerAction::Apply(entry.reference.clone()))
    }

    #[inline(never)]
    fn confirm_pop(&self) -> Option<StashPickerAction> {
        self.stash_at_row(self.selected)
            .map(|entry| StashPickerAction::Pop(entry.reference.clone()))
    }

    #[inline(never)]
    fn confirm_drop(&self) -> Option<StashPickerAction> {
        self.stash_at_row(self.selected)
            .map(|entry| StashPickerAction::Drop {
                stash_ref: entry.reference.clone(),
                message: entry.message.clone(),
            })
    }

    // ---- 入力 ----

    /// キー押下。IME 変換中のキー（Enter・Esc・Delete を含む）は入力欄へ渡して確定・閉鎖・削除しない。
    #[inline(never)]
    pub fn on_key(&mut self, e: &KeyEvent, clip: &dyn Clipboard) -> Option<StashPickerAction> {
        if e.composing || self.input.is_composing() {
            let mut ce = *e;
            ce.composing = true;
            if self.input.on_key(&ce, clip) == TextInputResult::Changed {
                self.on_query_changed();
            }
            return None;
        }
        if vk::is_modifier(e.vk) {
            return None;
        }
        let no_ctrl_alt = !e.ctrl && !e.alt;
        let plain = no_ctrl_alt && !e.shift;
        let page = self.shown_rows().saturating_sub(1).max(1) as i64;
        let sel = self.selected as i64;
        match e.vk {
            vk::UP if plain => self.move_selection(sel - 1),
            vk::DOWN if plain => self.move_selection(sel + 1),
            vk::PRIOR if plain => self.move_selection(sel - page),
            vk::NEXT if plain => self.move_selection(sel + page),
            vk::RETURN if plain => return self.confirm_apply_or_save(),
            vk::RETURN if no_ctrl_alt && e.shift => return self.confirm_pop(),
            vk::DELETE if no_ctrl_alt && (e.shift || self.input.text().is_empty()) => {
                return self.confirm_drop();
            }
            vk::ESCAPE if no_ctrl_alt => return Some(StashPickerAction::Close),
            _ => {
                if self.input.on_key(e, clip) == TextInputResult::Changed {
                    self.on_query_changed();
                }
            }
        }
        None
    }

    /// WM_CHAR の文字列。入力が変わったら再計算し `true` を返す。
    #[inline(never)]
    pub fn on_char(&mut self, s: &str) -> bool {
        if self.input.on_char(s) == TextInputResult::Changed {
            self.on_query_changed();
            return true;
        }
        false
    }

    /// IME の通知。確定で内容が変わったら再計算する。表示更新が必要なら `true`。
    #[inline(never)]
    pub fn on_ime(&mut self, ev: &ImeEvent) -> bool {
        let r = self.input.on_ime(ev);
        if r == TextInputResult::Changed {
            self.on_query_changed();
        }
        r != TextInputResult::Ignored
    }

    fn wheel(&mut self, delta: i16) {
        let total = self.wheel_rem + i32::from(delta) * WHEEL_ROWS;
        self.wheel_rem = total % 120;
        let n = total / 120;
        let top = if n >= 0 {
            self.scroll.saturating_sub(n as usize)
        } else {
            self.scroll.saturating_add(n.unsigned_abs() as usize)
        };
        self.scroll = top.min(self.max_scroll());
    }

    /// マウス。画面外の左押下は `CloseAndPass`、保存行クリックは `Save`、
    /// Stash 行クリックは `Apply`、右端の `Pop`／`×` ボタンはそれぞれ `Pop`／`Drop`、
    /// 入力欄はドラッグ選択対応、ホイールは候補のスクロール。
    #[inline(never)]
    pub fn on_mouse(
        &mut self,
        e: &MouseEvent,
        shaper: &dyn TextShaper,
    ) -> Option<StashPickerAction> {
        let input = self.input_rect();
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                if !self.contains(e.pos) {
                    return (e.kind == MouseKind::Down).then_some(StashPickerAction::CloseAndPass);
                }
                if let Some((slot, idx)) = self.slot_and_row_at(e.pos) {
                    self.selected = idx;
                    if let Some(entry) = self.stash_at_row(idx) {
                        if self.drop_btn_rect(slot).is_some_and(|r| r.contains(e.pos)) {
                            return Some(StashPickerAction::Drop {
                                stash_ref: entry.reference.clone(),
                                message: entry.message.clone(),
                            });
                        }
                        if self.pop_btn_rect(slot).is_some_and(|r| r.contains(e.pos)) {
                            return Some(StashPickerAction::Pop(entry.reference.clone()));
                        }
                        return Some(StashPickerAction::Apply(entry.reference.clone()));
                    }
                    return self.confirm_apply_or_save();
                }
                if input.contains(e.pos) {
                    self.drag = self.input.on_mouse(e, input, shaper);
                }
                None
            }
            MouseKind::Move | MouseKind::Up if self.drag => {
                self.input.on_mouse(e, input, shaper);
                if e.kind == MouseKind::Up {
                    self.drag = false;
                }
                None
            }
            MouseKind::Move => {
                self.hover = self.hit_test_hover(e.pos);
                None
            }
            MouseKind::Leave => {
                self.hover = None;
                None
            }
            MouseKind::Wheel {
                delta,
                horizontal: false,
            } if self.contains(e.pos) => {
                self.wheel(delta);
                None
            }
            _ => None,
        }
    }

    /// 画面の上のカーソルの形（入力欄は I ビーム、ほかは矢印）。画面の外は `None`。
    pub fn cursor_at(&self, p: PointDip) -> Option<CursorShape> {
        if !self.contains(p) {
            return None;
        }
        Some(if self.input_rect().contains(p) {
            CursorShape::IBeam
        } else {
            CursorShape::Arrow
        })
    }

    /// キャレットの矩形（クライアント座標。整形しない）。
    pub fn ime_caret_rect(&self) -> RectDip {
        self.input.caret_rect(self.input_rect())
    }

    /// `byte` の文字の矩形（`ime_char_rect`。まだ整形していなければ `None`）。
    pub fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        self.input.char_rect(byte, self.input_rect())
    }

    // ---- 描画・測定 ----

    /// 描く。動的に変わる Stash 行・メッセージ付き保存行・件数ラベルはすべて
    /// `draw_transient_text` を使う（INC-20261204-001）。
    #[inline(never)]
    pub fn paint(&mut self, r: &mut dyn Renderer, shaper: &dyn TextShaper, theme: &Theme) {
        let rect = self.rect;
        let lh = shaper.font_metrics(FontRole::Ui).line_h;
        r.fill_rect(
            RectDip {
                x: rect.x + SHADOW,
                y: rect.y + SHADOW,
                ..rect
            },
            theme.chrome_hover,
        );
        r.fill_rect(rect, theme.chrome_bg);
        let input = self.input_rect();
        self.input
            .paint(r, shaper, theme, input, true, theme.focus_border);
        if self.input.text().is_empty() && !self.input.is_composing() && input.w >= 48.0 {
            let po = PointDip {
                x: input.x + PAD + 2.0,
                y: input.y + ((input.h - lh) / 2.0).max(0.0),
            };
            r.draw_text(SP_PLACEHOLDER, FontRole::Ui, po, theme.line_number);
        }

        let text_y = |row: RectDip| row.y + ((row.h - lh) / 2.0).max(0.0);

        if self.loading {
            let row = self.row_rect(0);
            let o = PointDip {
                x: row.x + TEXT_PAD,
                y: text_y(row),
            };
            r.draw_text(SP_LOADING, FontRole::Ui, o, theme.line_number);
        } else if self.total_rows() == 0 {
            let row = self.row_rect(0);
            let o = PointDip {
                x: row.x + TEXT_PAD,
                y: text_y(row),
            };
            let msg = if self.stashes.is_empty() {
                SP_EMPTY
            } else {
                SP_NO_MATCH
            };
            r.draw_text(msg, FontRole::Ui, o, theme.line_number);
        } else {
            self.paint_rows(r, theme, lh);
        }

        if self.footer_h() > 0.0 {
            self.paint_footer(r, theme, lh);
        }

        if rect.h > INPUT_ROW_H {
            let y = rect.y + INPUT_ROW_H;
            r.draw_line(
                PointDip { x: rect.x, y },
                PointDip { x: rect.right(), y },
                theme.line_number,
                1.0,
            );
        }
        r.stroke_rect(rect, theme.focus_border, 1.0);
    }

    #[inline(never)]
    fn paint_rows(&self, r: &mut dyn Renderer, theme: &Theme, lh: f32) {
        let text_y = |row: RectDip| row.y + ((row.h - lh) / 2.0).max(0.0);
        let trimmed = self.input.text().trim();
        for slot in 0..self.shown_rows() {
            let idx = self.scroll + slot;
            let row = self.row_rect(slot);
            let selected = idx == self.selected;
            if selected {
                r.fill_rect(row, theme.tree_selected_bg);
            } else if self.hover_is_row(idx) {
                r.fill_rect(row, theme.chrome_hover);
            }
            let o = PointDip {
                x: row.x + TEXT_PAD,
                y: text_y(row),
            };
            if self.can_save && idx == 0 {
                let max_w = (row.w - 2.0 * TEXT_PAD).max(0.0);
                if trimmed.is_empty() {
                    if r.measure_text(SP_SAVE_DEFAULT, FontRole::Ui).w <= max_w {
                        r.draw_text(SP_SAVE_DEFAULT, FontRole::Ui, o, theme.focus_border);
                    } else {
                        let fitted = fit_transient(r, SP_SAVE_DEFAULT, max_w);
                        r.draw_transient_text(&fitted, FontRole::Ui, o, theme.focus_border);
                    }
                } else {
                    let label = sp_save_with_msg(trimmed);
                    let fitted = fit_transient(r, &label, max_w);
                    r.draw_transient_text(&fitted, FontRole::Ui, o, theme.focus_border);
                }
            } else if let Some(entry) = self.stash_at_row(idx) {
                let pop_rect = self.pop_btn_rect(slot);
                let drop_rect = self.drop_btn_rect(slot);
                let text_right = pop_rect.map_or(row.right() - TEXT_PAD, |b| b.x - BTN_GAP);
                let max_w = (text_right - o.x).max(0.0);
                let raw_label = format_stash_row(entry);
                let fitted = fit_transient(r, &raw_label, max_w);
                r.draw_transient_text(&fitted, FontRole::Ui, o, theme.chrome_fg);

                if let Some(pop_r) = pop_rect {
                    let hovered = self.hover == Some(HoverTarget::Pop(idx));
                    if hovered {
                        let bg = if selected {
                            theme.chrome_bg
                        } else {
                            theme.chrome_hover
                        };
                        r.fill_rect(pop_r, bg);
                    }
                    let fg = if hovered || selected {
                        theme.chrome_fg
                    } else {
                        theme.line_number
                    };
                    draw_centered_static(r, pop_r, POP_BTN_LABEL, fg);
                }
                if let Some(drop_r) = drop_rect {
                    let hovered = self.hover == Some(HoverTarget::Drop(idx));
                    if hovered {
                        let bg = if selected {
                            theme.chrome_bg
                        } else {
                            theme.chrome_hover
                        };
                        r.fill_rect(drop_r, bg);
                    }
                    let fg = if hovered || selected {
                        theme.error
                    } else {
                        theme.line_number
                    };
                    draw_centered_static(r, drop_r, DROP_BTN_LABEL, fg);
                }
            }
        }
    }

    #[inline(never)]
    fn paint_footer(&self, r: &mut dyn Renderer, theme: &Theme, lh: f32) {
        let f = self.footer_rect();
        r.draw_line(
            PointDip { x: f.x, y: f.y },
            PointDip {
                x: f.right(),
                y: f.y,
            },
            theme.line_number,
            1.0,
        );
        let y = f.y + ((f.h - lh) / 2.0).max(0.0);

        let mut count_text = String::with_capacity(16);
        push_usize(&mut count_text, self.filtered.len());
        count_text.push_str(" 件");
        let count_w = r.measure_transient_text(&count_text, FontRole::Ui).w;
        let count_x = (f.right() - TEXT_PAD - count_w).max(f.x + TEXT_PAD);
        r.draw_transient_text(
            &count_text,
            FontRole::Ui,
            PointDip { x: count_x, y },
            theme.chrome_fg,
        );

        let hint_x = f.x + TEXT_PAD;
        let avail_hint_w = (count_x - TEXT_PAD - hint_x).max(0.0);
        if avail_hint_w > 0.0 {
            let ho = PointDip { x: hint_x, y };
            if r.measure_text(SP_FOOTER_HINT, FontRole::Ui).w <= avail_hint_w {
                r.draw_text(SP_FOOTER_HINT, FontRole::Ui, ho, theme.line_number);
            } else {
                let fitted = fit_transient(r, SP_FOOTER_HINT, avail_hint_w);
                r.draw_transient_text(&fitted, FontRole::Ui, ho, theme.line_number);
            }
        }
    }

    /// テスト・測定用の要約（Stash メッセージ・入力文字列は含めない：原則 V）。
    #[inline(never)]
    pub fn probe(&self) -> StashPickerProbe {
        StashPickerProbe {
            open: true,
            loading: self.loading,
            query_chars: self.input.text().chars().count(),
            count: self.filtered.len(),
            selected: self.selected,
            can_save: self.can_save,
        }
    }
}

#[cfg(test)]
mod tests {
    use ulide_platform::fake::{DrawOp, FakeClipboard, RecordingRenderer};
    use ulide_platform::ui::{Color, Composition, MonoShaper};

    use super::*;
    use crate::theme::{DARK, LIGHT};

    const CLIENT: SizeDip = SizeDip {
        w: 1024.0,
        h: 800.0,
    };
    const TOP: f32 = 56.0;

    fn stash(idx: usize, date: &str, message: &str) -> StashEntry {
        StashEntry {
            reference: format!("stash@{{{idx}}}"),
            date: date.to_string(),
            message: message.to_string(),
        }
    }

    fn sample_stashes() -> Vec<StashEntry> {
        vec![
            stash(0, "2026-12-18 12:30", "On main: fix Login crash"),
            stash(1, "2026-12-17 09:15", "WIP on develop: refactor parser"),
            stash(2, "2026-12-16 18:00", "On feat/ui: polish buttons"),
        ]
    }

    fn key(vk: u16) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        }
    }

    fn press(sp: &mut StashPicker, e: KeyEvent) -> Option<StashPickerAction> {
        sp.on_key(&e, &FakeClipboard::default())
    }

    fn opened_loading(can_save: bool) -> StashPicker {
        let mut sp = StashPicker::open(Area::Editor, can_save);
        sp.layout(CLIENT, TOP);
        sp
    }

    fn opened_with(stashes: Vec<StashEntry>, can_save: bool) -> StashPicker {
        let mut sp = opened_loading(can_save);
        sp.set_stashes(stashes, can_save);
        sp
    }

    fn click(p: PointDip) -> MouseEvent {
        MouseEvent {
            kind: MouseKind::Down,
            button: MouseButton::Left,
            pos: p,
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn move_to(p: PointDip) -> MouseEvent {
        MouseEvent {
            kind: MouseKind::Move,
            button: MouseButton::Left,
            pos: p,
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn center(r: RectDip) -> PointDip {
        PointDip {
            x: r.x + r.w / 2.0,
            y: r.y + r.h / 2.0,
        }
    }

    fn paint_with(sp: &mut StashPicker, theme: &Theme) -> RecordingRenderer {
        let mut r = RecordingRenderer::new();
        sp.paint(&mut r, &MonoShaper, theme);
        r
    }

    fn texts(ops: &[DrawOp]) -> Vec<(String, Color)> {
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::DrawText { s, c, .. } => Some((s.clone(), *c)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn loading_state_and_set_stashes_with_can_save_true_and_false() {
        let mut sp = opened_loading(true);
        assert_eq!(sp.prev_area(), Area::Editor);
        let r = sp.rect();
        assert_eq!((r.x, r.y, r.w), (232.0, TOP + TOP_GAP, MAX_W));
        assert_eq!(r.h, INPUT_ROW_H + ROW_H);
        assert_eq!(
            sp.probe(),
            StashPickerProbe {
                open: true,
                loading: true,
                query_chars: 0,
                count: 0,
                selected: 0,
                can_save: true,
            }
        );
        // 読み込み中は Enter / Shift+Enter / Delete で何も起きないが Esc は閉じる
        assert_eq!(press(&mut sp, key(vk::RETURN)), None);
        assert_eq!(
            press(
                &mut sp,
                KeyEvent {
                    shift: true,
                    ..key(vk::RETURN)
                }
            ),
            None
        );
        assert_eq!(press(&mut sp, key(vk::DELETE)), None);
        assert_eq!(
            press(&mut sp, key(vk::ESCAPE)),
            Some(StashPickerAction::Close)
        );

        let rec_loading = paint_with(&mut sp, &LIGHT);
        assert!(texts(&rec_loading.ops).iter().any(|(s, _)| s == SP_LOADING));

        // can_save = true で読み込み完了（保存行 + 3 件 = 4 行、probe.count は 3）
        sp.set_stashes(sample_stashes(), true);
        assert_eq!(
            sp.probe(),
            StashPickerProbe {
                open: true,
                loading: false,
                query_chars: 0,
                count: 3,
                selected: 0,
                can_save: true,
            }
        );
        assert_eq!(sp.rect().h, INPUT_ROW_H + 4.0 * ROW_H + FOOTER_H);

        // can_save = false で読み込み完了（3 行のみ、probe.count は 3）
        let sp_no_save = opened_with(sample_stashes(), false);
        assert_eq!(
            sp_no_save.probe(),
            StashPickerProbe {
                open: true,
                loading: false,
                query_chars: 0,
                count: 3,
                selected: 0,
                can_save: false,
            }
        );
        assert_eq!(sp_no_save.rect().h, INPUT_ROW_H + 3.0 * ROW_H + FOOTER_H);
    }

    #[test]
    fn save_row_with_empty_and_non_empty_message() {
        let mut sp = opened_with(sample_stashes(), true);
        // 先頭行は保存行。空入力で Enter → Save(None)
        assert_eq!(
            press(&mut sp, key(vk::RETURN)),
            Some(StashPickerAction::Save(None))
        );
        // 保存行での Shift+Enter や Delete は無効
        assert_eq!(
            press(
                &mut sp,
                KeyEvent {
                    shift: true,
                    ..key(vk::RETURN)
                }
            ),
            None
        );
        assert_eq!(press(&mut sp, key(vk::DELETE)), None);

        // 空白のみも None 扱い
        assert!(sp.on_char("   "));
        assert_eq!(
            press(&mut sp, key(vk::RETURN)),
            Some(StashPickerAction::Save(None))
        );

        // メッセージ入力あり（前後空白はトリム）→ Save(Some("work in progress"))
        let mut sp2 = opened_with(sample_stashes(), true);
        assert!(sp2.on_char("  work in progress  "));
        assert_eq!(
            press(&mut sp2, key(vk::RETURN)),
            Some(StashPickerAction::Save(Some(
                "work in progress".to_string()
            )))
        );
        // 保存行（メッセージあり）は transient 描画される
        let rec = paint_with(&mut sp2, &LIGHT);
        let want_save = sp_save_with_msg("work in progress");
        assert!(
            rec.transient.iter().any(|s| s == &want_save),
            "save label with message must be transient: {:?}",
            rec.transient
        );
    }

    #[test]
    fn filter_stashes_by_message_and_ref_case_insensitive() {
        let mut sp = opened_with(sample_stashes(), false);
        // メッセージの大文字小文字非区別部分一致
        assert!(sp.on_char("login"));
        assert_eq!(sp.probe().count, 1);
        assert_eq!(sp.probe().query_chars, 5);
        assert_eq!(
            press(&mut sp, key(vk::RETURN)),
            Some(StashPickerAction::Apply("stash@{0}".to_string()))
        );

        // 参照文字列（stash@{2}）による大文字小文字非区別絞り込み
        let mut sp2 = opened_with(sample_stashes(), true);
        assert!(sp2.on_char("STASH@{2}"));
        assert_eq!(sp2.probe().count, 1);
        // can_save = true なので 0 が保存行、1 が stash@{2}
        assert_eq!(press(&mut sp2, key(vk::DOWN)), None);
        assert_eq!(sp2.probe().selected, 1);
        assert_eq!(
            press(&mut sp2, key(vk::RETURN)),
            Some(StashPickerAction::Apply("stash@{2}".to_string()))
        );
    }

    #[test]
    fn keyboard_apply_pop_drop_and_delete_edits_non_empty_input() {
        let mut sp = opened_with(sample_stashes(), true);
        // ↓ で stash@{0}（行 1）を選択
        assert_eq!(press(&mut sp, key(vk::DOWN)), None);
        assert_eq!(sp.probe().selected, 1);

        // Enter → Apply
        assert_eq!(
            press(&mut sp, key(vk::RETURN)),
            Some(StashPickerAction::Apply("stash@{0}".to_string()))
        );

        // Shift+Enter → Pop
        let shift_enter = KeyEvent {
            shift: true,
            ..key(vk::RETURN)
        };
        assert_eq!(
            press(&mut sp, shift_enter),
            Some(StashPickerAction::Pop("stash@{0}".to_string()))
        );

        // 入力欄が空のときの Delete → Drop
        assert_eq!(
            press(&mut sp, key(vk::DELETE)),
            Some(StashPickerAction::Drop {
                stash_ref: "stash@{0}".to_string(),
                message: "On main: fix Login crash".to_string(),
            })
        );

        // 入力欄が空でないとき、通常の Delete はテキスト編集になり Drop しない
        assert!(sp.on_char("parser"));
        assert_eq!(sp.query(), "parser");
        // ↓ で stash@{1}（行 1）を選択し、左矢印でキャレットを 1 文字戻してから Delete
        assert_eq!(press(&mut sp, key(vk::DOWN)), None);
        assert_eq!(sp.probe().selected, 1);
        assert_eq!(press(&mut sp, key(vk::LEFT)), None);
        assert_eq!(press(&mut sp, key(vk::DELETE)), None);
        assert_eq!(sp.query(), "parse");

        // 入力欄が空でなくても Shift+Delete なら Drop できる
        assert_eq!(press(&mut sp, key(vk::DOWN)), None);
        assert_eq!(sp.probe().selected, 1);
        let shift_del = KeyEvent {
            shift: true,
            ..key(vk::DELETE)
        };
        assert_eq!(
            press(&mut sp, shift_del),
            Some(StashPickerAction::Drop {
                stash_ref: "stash@{1}".to_string(),
                message: "WIP on develop: refactor parser".to_string(),
            })
        );
    }

    #[test]
    fn ime_composing_suppresses_enter_esc_and_delete() {
        let mut sp = opened_with(sample_stashes(), false);
        let comp = Composition {
            text: "にほん".into(),
            clauses: vec![],
            cursor: 9,
        };
        assert!(sp.on_ime(&ImeEvent::Composition(comp)));

        for vk_code in [vk::RETURN, vk::ESCAPE, vk::DELETE] {
            let composing_ev = KeyEvent {
                composing: true,
                ..key(vk_code)
            };
            assert_eq!(press(&mut sp, composing_ev), None);
            // composing フラグが落ちたイベントでも input.is_composing() で保護される
            assert_eq!(press(&mut sp, key(vk_code)), None);
        }
        let shift_enter = KeyEvent {
            shift: true,
            ..key(vk::RETURN)
        };
        assert_eq!(press(&mut sp, shift_enter), None);

        // 確定でクエリ反映
        assert!(sp.on_ime(&ImeEvent::Commit("polish".into())));
        assert_eq!(sp.query(), "polish");
        assert_eq!(sp.probe().count, 1);
        assert_eq!(
            press(&mut sp, key(vk::RETURN)),
            Some(StashPickerAction::Apply("stash@{2}".to_string()))
        );
    }

    #[test]
    fn mouse_clicks_apply_pop_drop_save_and_outside_close() {
        let mut sp = opened_with(sample_stashes(), true);

        // 画面外クリック → CloseAndPass
        let outside = PointDip { x: 4.0, y: 4.0 };
        assert!(!sp.contains(outside));
        assert_eq!(sp.cursor_at(outside), None);
        assert_eq!(
            sp.on_mouse(&click(outside), &MonoShaper),
            Some(StashPickerAction::CloseAndPass)
        );

        // カーソル形状
        assert_eq!(
            sp.cursor_at(center(sp.input_rect())),
            Some(CursorShape::IBeam)
        );
        assert_eq!(
            sp.cursor_at(center(sp.row_rect(1))),
            Some(CursorShape::Arrow)
        );

        // slot 0（保存行）クリック → Save(None)
        assert_eq!(
            sp.on_mouse(&click(center(sp.row_rect(0))), &MonoShaper),
            Some(StashPickerAction::Save(None))
        );

        // slot 1（stash@{0}）本文側クリック → Apply
        let row1 = sp.row_rect(1);
        let apply_pt = PointDip {
            x: row1.x + 24.0,
            y: row1.y + row1.h / 2.0,
        };
        assert_eq!(
            sp.on_mouse(&click(apply_pt), &MonoShaper),
            Some(StashPickerAction::Apply("stash@{0}".to_string()))
        );

        // slot 2（stash@{1}）Pop ボタンクリック → Pop
        let pop_r = sp.pop_btn_rect(2).expect("pop button rect");
        assert_eq!(sp.on_mouse(&move_to(center(pop_r)), &MonoShaper), None);
        assert_eq!(
            sp.on_mouse(&click(center(pop_r)), &MonoShaper),
            Some(StashPickerAction::Pop("stash@{1}".to_string()))
        );

        // slot 3（stash@{2}）Drop ボタンクリック → Drop
        let drop_r = sp.drop_btn_rect(3).expect("drop button rect");
        assert_eq!(sp.on_mouse(&move_to(center(drop_r)), &MonoShaper), None);
        assert_eq!(
            sp.on_mouse(&click(center(drop_r)), &MonoShaper),
            Some(StashPickerAction::Drop {
                stash_ref: "stash@{2}".to_string(),
                message: "On feat/ui: polish buttons".to_string(),
            })
        );
    }

    #[test]
    fn paint_smoke_light_dark_loading_empty_no_match_and_transient_rows() {
        // Loading
        let mut sp_load = opened_loading(false);
        let rec_load = paint_with(&mut sp_load, &DARK);
        assert!(texts(&rec_load.ops).iter().any(|(s, _)| s == SP_LOADING));
        assert!(
            texts(&rec_load.ops)
                .iter()
                .any(|(s, _)| s == SP_PLACEHOLDER)
        );

        // Empty (can_save = false, stashes = [])
        let mut sp_empty = opened_with(Vec::new(), false);
        let rec_empty = paint_with(&mut sp_empty, &LIGHT);
        assert!(texts(&rec_empty.ops).iter().any(|(s, _)| s == SP_EMPTY));

        // No match (can_save = false, query doesn't match)
        let mut sp_nomatch = opened_with(sample_stashes(), false);
        assert!(sp_nomatch.on_char("zzz_no_such_stash"));
        let rec_nomatch = paint_with(&mut sp_nomatch, &DARK);
        assert!(
            texts(&rec_nomatch.ops)
                .iter()
                .any(|(s, _)| s == SP_NO_MATCH)
        );

        // Populated list: Light & Dark theme smoke + transient check
        for theme in [&LIGHT, &DARK] {
            let mut sp = opened_with(sample_stashes(), true);
            let rec = paint_with(&mut sp, theme);
            let t = texts(&rec.ops);
            assert!(t.iter().any(|(s, _)| s == SP_SAVE_DEFAULT));
            assert!(t.iter().any(|(s, _)| s == SP_FOOTER_HINT));
            assert!(t.iter().any(|(s, _)| s == POP_BTN_LABEL));
            assert!(t.iter().any(|(s, _)| s == DROP_BTN_LABEL));
            assert!(
                rec.transient.iter().any(|s| s == "3 件"),
                "footer count must be transient: {:?}",
                rec.transient
            );
            assert!(
                rec.transient.iter().any(|s| s.contains("stash@{0}")),
                "stash row must be transient: {:?}",
                rec.transient
            );
            assert!(
                rec.transient.iter().any(|s| s.contains("fix Login crash")),
                "stash message must be transient: {:?}",
                rec.transient
            );
        }
    }

    #[test]
    fn scrolling_pagination_wheel_and_narrow_client_work() {
        let stashes: Vec<StashEntry> = (0..18)
            .map(|i| stash(i, "2026-12-18 10:00", &format!("change {i:02}")))
            .collect();
        let mut sp = opened_with(stashes, true);
        // 19 行（保存 + 18 件）だが最大 MAX_ROWS 表示
        assert_eq!(
            sp.rect().h,
            INPUT_ROW_H + MAX_ROWS as f32 * ROW_H + FOOTER_H
        );

        press(&mut sp, key(vk::NEXT));
        assert_eq!(sp.probe().selected, 11);
        press(&mut sp, key(vk::NEXT));
        assert_eq!(sp.probe().selected, 18);
        assert_eq!(sp.scroll, 19 - MAX_ROWS);
        press(&mut sp, key(vk::PRIOR));
        assert_eq!(sp.probe().selected, 7);

        let wheel_up = MouseEvent {
            kind: MouseKind::Wheel {
                delta: 120,
                horizontal: false,
            },
            button: MouseButton::Middle,
            pos: center(sp.rect()),
            ctrl: false,
            shift: false,
            time_ms: 0,
        };
        let before = sp.scroll;
        sp.on_mouse(&wheel_up, &MonoShaper);
        assert_eq!(sp.scroll, before.saturating_sub(WHEEL_ROWS as usize));

        // 狭いクライアント幅でも破綻せず描画できる
        sp.layout(SizeDip { w: 200.0, h: 600.0 }, 40.0);
        assert_eq!(sp.rect().w, 200.0 - SIDE_MARGIN);
        let rec = paint_with(&mut sp, &LIGHT);
        assert!(!rec.ops.is_empty());
    }
}
