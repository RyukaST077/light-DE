//! ブランチ切替・作成オーバーレイ `BranchPicker`（Ctrl+Shift+B、単位 #23）。
//!
//! 画面上部中央に表示し、ローカルブランチ一覧の絞り込み・切替、および入力した名前での
//! 新規ブランチ作成と切替を受け付ける。起動時には生成しない（開いたときに作り、閉じたら捨てる：原則 III）。
//! 描画は表示中の行（最大 12）だけとし、入力ごとに変わる新規作成ラベル・フッターは
//! `draw_transient_text` で描いてレイアウトキャッシュの肥大を防ぐ（INC-20261204-001）。

use ulide_core::git::{BranchItem, filter_branches, validate_branch_name};
use ulide_core::workspace::escape_display;
use ulide_platform::ui::{
    Clipboard, CursorShape, FontRole, ImeEvent, KeyEvent, MouseButton, MouseEvent, MouseKind,
    PointDip, RectDip, Renderer, SizeDip, TextShaper, layout_owner,
};

use super::text_input::{TextInput, TextInputResult};
use crate::keymap::vk;
use crate::messages::{
    BP_EMPTY, BP_INVALID_NAME, BP_LOADING, BP_NO_MATCH, BP_PLACEHOLDER, bp_create_label,
};
use crate::shell::Area;
use crate::theme::Theme;

/// 画面の最大幅（DIP）。クライアント幅 − `SIDE_MARGIN` が上限。
pub const MAX_W: f32 = 520.0;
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
/// フッター欄（件数・エラー案内）の高さ（DIP）。
pub const FOOTER_H: f32 = 22.0;
/// 影の大きさ（DIP）。
pub const SHADOW: f32 = 2.0;

const INPUT_MAX_CHARS: usize = 255;
const PAD: f32 = 4.0;
const INPUT_H: f32 = 22.0;
const TEXT_PAD: f32 = 8.0;
/// ホイール 1 ノッチ（120）で動かす行数。
const WHEEL_ROWS: i32 = 3;

/// `BranchPicker` が呼び出し側（app）へ返す動作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchPickerAction {
    /// 既存のローカルブランチへ切り替える（現在ブランチと同じ場合は `Close` を返し、`Switch` は返さない）。
    Switch(String),
    /// 新しいブランチを作成して切り替える。
    Create(String),
    /// 何もせず閉じる（Esc・Ctrl+Shift+B・現在ブランチ選択）。
    Close,
    /// 閉じて、同じマウス押下イベントを従来の経路へ渡す（画面外クリック）。
    CloseAndPass,
}

/// テスト・測定用の要約（ブランチ名・入力文字列そのものは含めない：原則 V）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchPickerProbe {
    pub open: bool,
    pub loading: bool,
    pub query_chars: usize,
    pub count: usize,
    pub selected: usize,
    pub can_create: bool,
    pub invalid_name: bool,
}

/// ローカルブランチ切替・新規作成オーバーレイ。
#[derive(Debug)]
pub struct BranchPicker {
    input: TextInput,
    loading: bool,
    branches: Vec<BranchItem>,
    filtered: Vec<usize>,
    can_create: bool,
    invalid_name: bool,
    selected: usize,
    scroll: usize,
    prev_area: Area,
    rect: RectDip,
    client: SizeDip,
    editor_top: f32,
    wheel_rem: i32,
    drag: bool,
}

impl BranchPicker {
    /// オーバーレイを開く。初期状態は読み込み中（`loading = true`）。
    #[inline(never)]
    pub fn open(prev_area: Area) -> Self {
        Self {
            input: TextInput::new(layout_owner::BRANCH_PICKER_INPUT, INPUT_MAX_CHARS),
            loading: true,
            branches: Vec::new(),
            filtered: Vec::new(),
            can_create: false,
            invalid_name: false,
            selected: 0,
            scroll: 0,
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

    /// 現在の絞り込み入力文字列。
    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// ブランチ一覧を反映する（読み込み完了）。現在の入力で絞り込み・検証を再計算し配置し直す。
    #[inline(never)]
    pub fn set_branches(&mut self, branches: Vec<BranchItem>) {
        self.loading = false;
        self.branches = branches;
        self.recompute();
        self.relayout();
    }

    // ---- 配置 ----

    fn total_rows(&self) -> usize {
        if self.loading {
            0
        } else {
            self.filtered.len() + usize::from(self.can_create)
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

    /// 配置する。幅 = `min(520, client.w − 32)`、x は中央、y = `editor_top + 8`。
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

    fn footer_rect(&self) -> RectDip {
        RectDip {
            x: self.rect.x + 1.0,
            y: self.list_top() + self.list_h(),
            w: (self.rect.w - 2.0).max(0.0),
            h: FOOTER_H,
        }
    }

    fn row_at(&self, p: PointDip) -> Option<usize> {
        (0..self.shown_rows())
            .find(|&s| self.row_rect(s).contains(p))
            .map(|s| self.scroll + s)
    }

    // ---- 絞り込み・検証・選択 ----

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
            self.can_create = false;
            self.invalid_name = false;
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let raw = self.input.text();
        self.filtered = filter_branches(&self.branches, raw);
        let trimmed = raw.trim();
        if trimmed.is_empty() || self.branches.iter().any(|b| b.name == trimmed) {
            self.can_create = false;
            self.invalid_name = false;
        } else if validate_branch_name(trimmed) {
            self.can_create = true;
            self.invalid_name = false;
        } else {
            self.can_create = false;
            self.invalid_name = true;
        }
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
    fn confirm(&self) -> Option<BranchPickerAction> {
        if self.loading {
            return None;
        }
        if let Some(&branch_idx) = self.filtered.get(self.selected) {
            let branch = &self.branches[branch_idx];
            return Some(if branch.current {
                BranchPickerAction::Close
            } else {
                BranchPickerAction::Switch(branch.name.clone())
            });
        }
        if self.can_create && self.selected == self.filtered.len() {
            let name = self.input.text().trim();
            if !name.is_empty() {
                return Some(BranchPickerAction::Create(name.to_string()));
            }
        }
        None
    }

    // ---- 入力 ----

    /// キー押下。IME 変換中のキー（Enter・Esc を含む）は入力欄へ渡して確定・閉鎖しない。
    #[inline(never)]
    pub fn on_key(&mut self, e: &KeyEvent, clip: &dyn Clipboard) -> Option<BranchPickerAction> {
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
        let plain = !e.ctrl && !e.alt;
        let page = self.shown_rows().saturating_sub(1).max(1) as i64;
        let sel = self.selected as i64;
        match e.vk {
            vk::UP if plain => self.move_selection(sel - 1),
            vk::DOWN if plain => self.move_selection(sel + 1),
            vk::PRIOR if plain => self.move_selection(sel - page),
            vk::NEXT if plain => self.move_selection(sel + page),
            vk::RETURN if plain => return self.confirm(),
            vk::ESCAPE if plain => return Some(BranchPickerAction::Close),
            vk::B if e.ctrl && e.shift && !e.alt => return Some(BranchPickerAction::Close),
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

    /// マウス。画面外の左押下は `CloseAndPass`、候補行のクリックは選択して確定、入力欄はドラッグ選択対応、
    /// ホイールは候補のスクロール。
    #[inline(never)]
    pub fn on_mouse(
        &mut self,
        e: &MouseEvent,
        shaper: &dyn TextShaper,
    ) -> Option<BranchPickerAction> {
        let input = self.input_rect();
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                if !self.contains(e.pos) {
                    return (e.kind == MouseKind::Down).then_some(BranchPickerAction::CloseAndPass);
                }
                if let Some(i) = self.row_at(e.pos) {
                    self.selected = i;
                    return self.confirm();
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

    /// 描く。動的に変わる作成ラベル・フッターは `draw_transient_text` を使う（INC-20261204-001）。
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
            r.draw_text(BP_PLACEHOLDER, FontRole::Ui, po, theme.line_number);
        }

        let text_y = |row: RectDip| row.y + ((row.h - lh) / 2.0).max(0.0);

        if self.loading {
            let row = self.row_rect(0);
            let o = PointDip {
                x: row.x + TEXT_PAD,
                y: text_y(row),
            };
            r.draw_text(BP_LOADING, FontRole::Ui, o, theme.line_number);
        } else if self.total_rows() == 0 {
            let row = self.row_rect(0);
            let o = PointDip {
                x: row.x + TEXT_PAD,
                y: text_y(row),
            };
            let (msg, color) = if self.invalid_name {
                (BP_INVALID_NAME, theme.error)
            } else if self.branches.is_empty() {
                (BP_EMPTY, theme.line_number)
            } else {
                (BP_NO_MATCH, theme.line_number)
            };
            r.draw_text(msg, FontRole::Ui, o, color);
        } else {
            let trimmed = self.input.text().trim();
            for slot in 0..self.shown_rows() {
                let idx = self.scroll + slot;
                let row = self.row_rect(slot);
                if idx == self.selected {
                    r.fill_rect(row, theme.tree_selected_bg);
                }
                let o = PointDip {
                    x: row.x + TEXT_PAD,
                    y: text_y(row),
                };
                if let Some(&branch_idx) = self.filtered.get(idx) {
                    let b = &self.branches[branch_idx];
                    let prefix = if b.current { "* " } else { "  " };
                    let escaped = escape_display(&b.name);
                    let mut label = String::with_capacity(2 + escaped.len());
                    label.push_str(prefix);
                    label.push_str(&escaped);
                    r.draw_text(&label, FontRole::Ui, o, theme.chrome_fg);
                } else if self.can_create && idx == self.filtered.len() {
                    let label = bp_create_label(trimmed);
                    // 入力のたびに変わるのでキャッシュに入れない
                    r.draw_transient_text(&label, FontRole::Ui, o, theme.focus_border);
                }
            }
        }

        if self.footer_h() > 0.0 {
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
            let o = PointDip {
                x: f.x + TEXT_PAD,
                y: text_y(f),
            };
            if self.invalid_name {
                r.draw_transient_text(BP_INVALID_NAME, FontRole::Ui, o, theme.error);
            } else {
                let mut text = String::with_capacity(16);
                let mut n = self.filtered.len();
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
                    text.push_str(s);
                }
                text.push_str(" 件");
                r.draw_transient_text(&text, FontRole::Ui, o, theme.chrome_fg);
            }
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

    /// テスト・測定用の要約（ブランチ名・入力文字列は含めない：原則 V）。
    #[inline(never)]
    pub fn probe(&self) -> BranchPickerProbe {
        BranchPickerProbe {
            open: true,
            loading: self.loading,
            query_chars: self.input.text().chars().count(),
            count: self.filtered.len(),
            selected: self.selected,
            can_create: self.can_create,
            invalid_name: self.invalid_name,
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

    fn branch(name: &str, current: bool) -> BranchItem {
        BranchItem {
            name: name.to_string(),
            current,
        }
    }

    fn sample_branches() -> Vec<BranchItem> {
        vec![
            branch("main", true),
            branch("develop", false),
            branch("feat/Login", false),
            branch("fix/crash", false),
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

    fn press(bp: &mut BranchPicker, e: KeyEvent) -> Option<BranchPickerAction> {
        bp.on_key(&e, &FakeClipboard::default())
    }

    fn opened_loading() -> BranchPicker {
        let mut bp = BranchPicker::open(Area::Editor);
        bp.layout(CLIENT, TOP);
        bp
    }

    fn opened_with(branches: Vec<BranchItem>) -> BranchPicker {
        let mut bp = opened_loading();
        bp.set_branches(branches);
        bp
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

    fn center(r: RectDip) -> PointDip {
        PointDip {
            x: r.x + r.w / 2.0,
            y: r.y + r.h / 2.0,
        }
    }

    fn paint_with(bp: &mut BranchPicker, theme: &Theme) -> RecordingRenderer {
        let mut r = RecordingRenderer::new();
        bp.paint(&mut r, &MonoShaper, theme);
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
    fn loading_then_set_branches_and_case_insensitive_filter() {
        let mut bp = opened_loading();
        assert_eq!(bp.prev_area(), Area::Editor);
        let r = bp.rect();
        assert_eq!((r.x, r.y, r.w), (252.0, TOP + TOP_GAP, MAX_W));
        assert_eq!(r.h, INPUT_ROW_H + ROW_H);

        let p = bp.probe();
        assert_eq!(
            p,
            BranchPickerProbe {
                open: true,
                loading: true,
                query_chars: 0,
                count: 0,
                selected: 0,
                can_create: false,
                invalid_name: false,
            }
        );
        // 読み込み中は Enter で何も起きない
        assert_eq!(press(&mut bp, key(vk::RETURN)), None);
        let rec = paint_with(&mut bp, &LIGHT);
        assert!(texts(&rec.ops).iter().any(|(s, _)| s == BP_LOADING));

        // 読み込み完了
        bp.set_branches(sample_branches());
        assert_eq!(
            bp.probe(),
            BranchPickerProbe {
                open: true,
                loading: false,
                query_chars: 0,
                count: 4,
                selected: 0,
                can_create: false,
                invalid_name: false,
            }
        );
        assert_eq!(bp.rect().h, INPUT_ROW_H + 4.0 * ROW_H + FOOTER_H);

        // 大文字小文字非区別の部分一致絞り込み
        assert!(bp.on_char("login"));
        let p = bp.probe();
        assert_eq!(p.query_chars, 5);
        assert_eq!(p.count, 1);
        assert!(p.can_create);
        assert!(!p.invalid_name);
        assert_eq!(p.selected, 0);
        // 0 番目は既存ブランチ feat/Login
        assert_eq!(
            press(&mut bp, key(vk::RETURN)),
            Some(BranchPickerAction::Switch("feat/Login".to_string()))
        );
    }

    #[test]
    fn selecting_current_branch_closes_and_other_branch_switches() {
        let mut bp = opened_with(sample_branches());
        // 先頭は current = true（main）→ Switch ではなく Close
        assert_eq!(
            press(&mut bp, key(vk::RETURN)),
            Some(BranchPickerAction::Close)
        );

        // ↓ で develop を選んで Enter → Switch("develop")
        assert_eq!(press(&mut bp, key(vk::DOWN)), None);
        assert_eq!(bp.probe().selected, 1);
        assert_eq!(
            press(&mut bp, key(vk::RETURN)),
            Some(BranchPickerAction::Switch("develop".to_string()))
        );

        // Ctrl+Shift+B / Esc で Close
        assert_eq!(
            press(&mut bp, key(vk::ESCAPE)),
            Some(BranchPickerAction::Close)
        );
        let ctrl_shift_b = KeyEvent {
            ctrl: true,
            shift: true,
            ..key(vk::B)
        };
        assert_eq!(
            press(&mut bp, ctrl_shift_b),
            Some(BranchPickerAction::Close)
        );
    }

    #[test]
    fn typing_new_valid_branch_enables_create_and_confirms() {
        let mut bp = opened_with(sample_branches());
        assert!(bp.on_char("feat/new-branch"));
        let p = bp.probe();
        assert_eq!(p.count, 0);
        assert!(p.can_create);
        assert!(!p.invalid_name);
        assert_eq!(p.selected, 0);
        assert_eq!(
            press(&mut bp, key(vk::RETURN)),
            Some(BranchPickerAction::Create("feat/new-branch".to_string()))
        );

        // 既存に部分一致しつつ新規作成も可能な場合、↓ で作成行を選んで確定できる
        let mut bp2 = opened_with(sample_branches());
        assert!(bp2.on_char("feat"));
        assert_eq!(bp2.probe().count, 1);
        assert!(bp2.probe().can_create);
        assert_eq!(press(&mut bp2, key(vk::DOWN)), None);
        assert_eq!(bp2.probe().selected, 1);
        assert_eq!(
            press(&mut bp2, key(vk::RETURN)),
            Some(BranchPickerAction::Create("feat".to_string()))
        );
    }

    #[test]
    fn typing_exact_existing_branch_disables_create() {
        let mut bp = opened_with(sample_branches());
        assert!(bp.on_char("develop"));
        let p = bp.probe();
        assert_eq!(p.count, 1);
        assert!(!p.can_create);
        assert!(!p.invalid_name);
        assert_eq!(
            press(&mut bp, key(vk::RETURN)),
            Some(BranchPickerAction::Switch("develop".to_string()))
        );

        // 現在ブランチの完全一致も作成不可で、確定は Close
        let mut bp_cur = opened_with(sample_branches());
        assert!(bp_cur.on_char("main"));
        assert!(!bp_cur.probe().can_create);
        assert!(!bp_cur.probe().invalid_name);
        assert_eq!(
            press(&mut bp_cur, key(vk::RETURN)),
            Some(BranchPickerAction::Close)
        );
    }

    #[test]
    fn invalid_branch_names_reject_create_and_enter_is_noop() {
        for bad in ["-bad", "a..b", "a b", "a.lock"] {
            let mut bp = opened_with(sample_branches());
            assert!(bp.on_char(bad), "input {bad:?}");
            let p = bp.probe();
            assert!(!p.can_create, "can_create must be false for {bad:?}");
            assert!(p.invalid_name, "invalid_name must be true for {bad:?}");
            assert_eq!(p.count, 0, "count for {bad:?}");
            assert_eq!(
                press(&mut bp, key(vk::RETURN)),
                None,
                "Enter must do nothing for {bad:?}"
            );
            // リスト行に 1 回だけエラー文言が出ること（フッターで重複しない）
            let rec = paint_with(&mut bp, &LIGHT);
            let err_hits: Vec<_> = texts(&rec.ops)
                .into_iter()
                .filter(|(s, _)| s == BP_INVALID_NAME)
                .collect();
            assert_eq!(err_hits.len(), 1, "no duplication for {bad:?}");
            assert_eq!(err_hits[0].1, LIGHT.error);
        }

        // 既存ブランチに部分一致しつつ入力自体は不正ブランチ名（例: "feat/"）の場合、
        // フッターに BP_INVALID_NAME を transient で表示し重複しない
        let mut bp = opened_with(sample_branches());
        assert!(bp.on_char("feat/"));
        assert_eq!(bp.probe().count, 1);
        assert!(!bp.probe().can_create);
        assert!(bp.probe().invalid_name);
        let rec = paint_with(&mut bp, &DARK);
        let err_hits: Vec<_> = texts(&rec.ops)
            .into_iter()
            .filter(|(s, _)| s == BP_INVALID_NAME)
            .collect();
        assert_eq!(err_hits.len(), 1);
        assert_eq!(err_hits[0].1, DARK.error);
        assert!(rec.transient.iter().any(|s| s == BP_INVALID_NAME));
    }

    #[test]
    fn empty_repo_shows_guidance_and_allows_creating_branch() {
        let mut bp = opened_with(Vec::new());
        let p = bp.probe();
        assert!(!p.loading);
        assert_eq!(p.count, 0);
        assert!(!p.can_create);
        assert!(!p.invalid_name);
        assert_eq!(press(&mut bp, key(vk::RETURN)), None);

        let rec = paint_with(&mut bp, &LIGHT);
        assert!(texts(&rec.ops).iter().any(|(s, _)| s == BP_EMPTY));

        assert!(bp.on_char("main"));
        let p = bp.probe();
        assert_eq!(p.count, 0);
        assert!(p.can_create);
        assert!(!p.invalid_name);
        assert_eq!(
            press(&mut bp, key(vk::RETURN)),
            Some(BranchPickerAction::Create("main".to_string()))
        );
    }

    #[test]
    fn mouse_outside_closes_and_passes_and_ime_composing_protects_keys() {
        let mut bp = opened_with(sample_branches());
        // 画面外クリック → CloseAndPass
        let outside = PointDip { x: 4.0, y: 4.0 };
        assert!(!bp.contains(outside));
        assert_eq!(
            bp.on_mouse(&click(outside), &MonoShaper),
            Some(BranchPickerAction::CloseAndPass)
        );
        assert_eq!(bp.cursor_at(outside), None);
        assert_eq!(
            bp.cursor_at(center(bp.input_rect())),
            Some(CursorShape::IBeam)
        );
        assert_eq!(
            bp.cursor_at(center(bp.row_rect(1))),
            Some(CursorShape::Arrow)
        );

        // 2 行目クリック → Switch("develop")
        assert_eq!(
            bp.on_mouse(&click(center(bp.row_rect(1))), &MonoShaper),
            Some(BranchPickerAction::Switch("develop".to_string()))
        );

        // IME 変換中は Enter・Esc で確定も閉鎖もしない
        let comp = Composition {
            text: "にほん".into(),
            clauses: vec![],
            cursor: 9,
        };
        assert!(bp.on_ime(&ImeEvent::Composition(comp)));
        let composing_enter = KeyEvent {
            composing: true,
            ..key(vk::RETURN)
        };
        let composing_esc = KeyEvent {
            composing: true,
            ..key(vk::ESCAPE)
        };
        assert_eq!(press(&mut bp, composing_enter), None);
        assert_eq!(press(&mut bp, composing_esc), None);
        // composing フラグが落ちた合成イベントでも input.is_composing() で保護される
        assert_eq!(press(&mut bp, key(vk::RETURN)), None);
        assert_eq!(press(&mut bp, key(vk::ESCAPE)), None);

        // 確定でクエリ更新
        assert!(bp.on_ime(&ImeEvent::Commit("feat/ime".into())));
        assert_eq!(bp.query(), "feat/ime");
        assert!(bp.probe().can_create);
    }

    #[test]
    fn paint_uses_transient_for_dynamic_create_and_footer_labels() {
        let mut bp = opened_with(sample_branches());
        // 既存一覧の現在ブランチには "* "、他は "  "
        let rec = paint_with(&mut bp, &LIGHT);
        let t = texts(&rec.ops);
        assert!(t.iter().any(|(s, _)| s == "* main"));
        assert!(t.iter().any(|(s, _)| s == "  develop"));
        assert!(rec.transient.iter().any(|s| s == "4 件"));

        // 新規作成ラベルも transient で描かれる
        assert!(bp.on_char("feat/x"));
        let rec2 = paint_with(&mut bp, &LIGHT);
        let want_create = bp_create_label("feat/x");
        assert!(
            rec2.transient.iter().any(|s| s == &want_create),
            "create label must be transient: {:?}",
            rec2.transient
        );
        assert!(
            rec2.transient.iter().any(|s| s == "0 件"),
            "footer count must be transient: {:?}",
            rec2.transient
        );
    }

    #[test]
    fn scrolling_pagination_wheel_and_narrow_client_work() {
        let branches: Vec<BranchItem> = (0..20)
            .map(|i| branch(&format!("b-{i:02}"), i == 0))
            .collect();
        let mut bp = opened_with(branches);
        assert_eq!(
            bp.rect().h,
            INPUT_ROW_H + MAX_ROWS as f32 * ROW_H + FOOTER_H
        );

        // PageDown / PageUp
        press(&mut bp, key(vk::NEXT));
        assert_eq!(bp.probe().selected, 11);
        press(&mut bp, key(vk::NEXT));
        assert_eq!(bp.probe().selected, 19);
        assert_eq!(bp.scroll, 20 - MAX_ROWS);
        press(&mut bp, key(vk::PRIOR));
        assert_eq!(bp.probe().selected, 8);

        // ホイールスクロール（上方向 = 正 delta）
        let wheel_up = MouseEvent {
            kind: MouseKind::Wheel {
                delta: 120,
                horizontal: false,
            },
            button: MouseButton::Middle,
            pos: center(bp.rect()),
            ctrl: false,
            shift: false,
            time_ms: 0,
        };
        let before = bp.scroll;
        bp.on_mouse(&wheel_up, &MonoShaper);
        assert_eq!(bp.scroll, before.saturating_sub(WHEEL_ROWS as usize));

        // 狭いクライアント幅では幅が縮む
        bp.layout(SizeDip { w: 320.0, h: 600.0 }, 40.0);
        assert_eq!(bp.rect().w, 320.0 - SIDE_MARGIN);
        assert_eq!(bp.rect().x, SIDE_MARGIN / 2.0);
        assert_eq!(bp.rect().y, 40.0 + TOP_GAP);
    }

    #[test]
    fn typing_while_loading_filters_once_branches_arrive() {
        let mut bp = opened_loading();
        assert!(bp.on_char("dev"));
        assert!(bp.probe().loading);
        assert!(!bp.probe().can_create);
        assert_eq!(bp.probe().query_chars, 3);

        bp.set_branches(sample_branches());
        let p = bp.probe();
        assert!(!p.loading);
        assert_eq!(p.count, 1);
        assert!(p.can_create);
        assert_eq!(
            press(&mut bp, key(vk::RETURN)),
            Some(BranchPickerAction::Switch("develop".to_string()))
        );
    }
}
