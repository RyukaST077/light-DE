//! ソース管理パネル（単位 #23：変更一覧・ステージング・コミット入力・ブランチ切替起点）。
//!
//! 起動時は遅延生成され（`Option<SourceControlView>`）、タイマー・ポーリング・アニメーションを
//! 一切持たない。変更一覧は可視行のみを描画する仮想化リストであり、件数・ブランチ名・コミットボタン・
//! 動的パスなど変化する文字列はすべて `draw_transient_text` / `measure_transient_text` で描画して
//! DirectWrite レイアウトキャッシュを肥大化させない（INC-20261204-001）。

use std::borrow::Cow;

use ulide_core::git::{ChangeEntry, ChangeKind, ChangeSection, DiffScope};
use ulide_core::workspace::escape_display;
use ulide_platform::ui::{
    Clipboard, Color, CursorShape, FontRole, ImeEvent, KeyEvent, MouseButton, MouseEvent,
    MouseKind, PointDip, RectDip, Renderer, TextShaper, layout_owner,
};

use crate::editor_view::{BAR_W, THUMB_MIN};
use crate::keymap::vk;
use crate::messages;
use crate::overlays::text_input::{TextInput, TextInputResult};
use crate::theme::Theme;

/// ヘッダーバーの高さ（DIP）。
pub const HEADER_H: f32 = 24.0;
/// コミット入力欄＋コミットボタン領域の高さ（DIP）。
pub const COMMIT_AREA_H: f32 = 60.0;
/// 変更一覧の 1 行の高さ（DIP：`TreeView::ROW_H` と揃える）。
pub const ROW_H: f32 = 22.0;

/// コミットメッセージの文字数上限（文字数）。
const COMMIT_MAX_CHARS: usize = 500;
/// 左右の基本余白（DIP）。
const PAD_X: f32 = 6.0;
/// 案内文の余白（DIP）。
const HINT_PAD: f32 = 8.0;
/// ヘッダー右端ボタンの大きさ（DIP）。
const HEADER_BTN_W: f32 = 22.0;
const HEADER_BTN_H: f32 = 20.0;
const HEADER_BTN_GAP: f32 = 2.0;
/// コミット領域の配置（`4 + 24 + 4 + 24 + 4 = 60.0 = COMMIT_AREA_H`）。
const COMMIT_TOP_PAD: f32 = 4.0;
const INPUT_H: f32 = 24.0;
const COMMIT_GAP: f32 = 4.0;
const COMMIT_BTN_H: f32 = 24.0;
/// 変更行のインライン操作ボタン・バッジ（DIP）。
const INLINE_BTN_W: f32 = 18.0;
const INLINE_BTN_H: f32 = 18.0;
const INLINE_BTN_GAP: f32 = 2.0;
const BADGE_W: f32 = 14.0;
const BADGE_PAD: f32 = 4.0;
const ENTRY_INDENT: f32 = 6.0;
const DIR_GAP: f32 = 6.0;
const DIR_MIN_W: f32 = 20.0;
/// ホイール 1 ノッチ（120）あたりのスクロール行数。
const WHEEL_ROWS: i32 = 3;
/// 1 文字の幅の上限見積もり（DIP）。収まる場合は計測を省く。
const MAX_CHAR_W: f32 = 14.0;

/// 仮想キーコード（`keymap::vk` に無いものだけ）。
mod key {
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const O: u16 = 0x4F;
    pub const APPS: u16 = 0x5D;
}

/// ソース管理パネル内のサブフォーカス。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScFocus {
    CommitInput,
    #[default]
    List,
}

/// ソース管理パネルの空状態・有効状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScEmptyState {
    #[default]
    NoWorkspace,
    NotARepo,
    NotInstalled,
    Disabled,
    Active,
}

/// ソース管理パネルの操作結果としてアプリへ返すアクション。
#[derive(Clone, Debug, PartialEq)]
pub enum ScAction {
    SwitchToExplorer,
    Refresh,
    Pull,
    Push,
    SwitchBranch,
    Commit(String),
    StageFile(String),
    UnstageFile(String),
    StageAll,
    UnstageAll,
    OpenDiff {
        repo_rel: String,
        ws_rel: String,
        scope: DiffScope,
    },
    OpenFile(String),
    DiscardFile {
        ws_rel: String,
        section: ChangeSection,
    },
    FocusEditor,
    ContextMenu {
        pos: PointDip,
        entry_idx: usize,
    },
}

/// フラット化した表示行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScRow {
    Section {
        section: ChangeSection,
        count: usize,
    },
    Entry(usize),
}

/// ヘッダーバー上のホバー対象。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderPart {
    Branch,
    Pull,
    Push,
    Refresh,
    Explorer,
}

/// 行内のインライン操作ボタン。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InlineBtnKind {
    Stage,
    Unstage,
    Discard,
}

impl InlineBtnKind {
    fn glyph(self) -> &'static str {
        match self {
            Self::Stage => "+",
            Self::Unstage => "−",
            Self::Discard => "↺",
        }
    }
}

/// ソース管理パネルのビュー。
pub struct SourceControlView {
    rect: RectDip,
    empty_state: ScEmptyState,
    sub_focus: ScFocus,
    branch_label: String,
    entries: Vec<ChangeEntry>,
    rows: Vec<ScRow>,
    /// `(staged, unstaged, conflict)`
    counts: (usize, usize, usize),
    /// 選択中の行（必ず `ScRow::Entry(_)` を指す）。
    selected_row: Option<usize>,
    hover_row: Option<usize>,
    hover_header: Option<HeaderPart>,
    hover_commit_btn: bool,
    scroll_top: usize,
    wheel_rem: i32,
    /// スクロールバーのつまみドラッグ中（つまみ上端からの距離 DIP）。
    scroll_drag: Option<f32>,
    busy: bool,
    commit_input: TextInput,
}

impl Default for SourceControlView {
    fn default() -> Self {
        Self::new()
    }
}

/// `max_w` に収まるよう末尾を「…」で切る。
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
fn draw_centered_glyph(r: &mut dyn Renderer, rect: RectDip, glyph: &str, fg: Color) {
    let sz = r.measure_text(glyph, FontRole::Ui);
    r.draw_text(
        glyph,
        FontRole::Ui,
        PointDip {
            x: rect.x + ((rect.w - sz.w) / 2.0).max(0.0),
            y: rect.y + ((rect.h - sz.h) / 2.0).max(0.0),
        },
        fg,
    );
}

/// スタック確保のインラインボタン一覧（最大 2 件）。
struct InlineBtns {
    items: [(InlineBtnKind, RectDip); 2],
    len: usize,
}

impl std::ops::Deref for InlineBtns {
    type Target = [(InlineBtnKind, RectDip)];

    fn deref(&self) -> &Self::Target {
        &self.items[..self.len]
    }
}

fn kind_color(kind: ChangeKind, theme: &Theme) -> Color {
    match kind {
        ChangeKind::Conflict | ChangeKind::Deleted => theme.git_deleted,
        ChangeKind::Modified | ChangeKind::Renamed => theme.git_modified,
        ChangeKind::Added | ChangeKind::Untracked => theme.git_added,
    }
}

fn section_title(section: ChangeSection) -> &'static str {
    match section {
        ChangeSection::Conflict => messages::SC_SEC_CONFLICTS,
        ChangeSection::Staged => messages::SC_SEC_STAGED,
        ChangeSection::Unstaged => messages::SC_SEC_CHANGES,
    }
}

/// `ws_rel` を表示用の `(ファイル名, 親相対ディレクトリ)` に分解し、制御文字を無害化する。
#[inline(never)]
fn split_display_path(entry: &ChangeEntry) -> (String, Option<String>) {
    let trimmed = entry.ws_rel.trim_end_matches('/');
    let (raw_dir, raw_name) = match trimmed.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, trimmed),
    };
    let mut name = escape_display(raw_name).into_owned();
    if entry.is_dir && !name.ends_with('/') {
        name.push('/');
    }
    let dir = raw_dir.map(|d| escape_display(d).into_owned());
    (name, dir)
}

impl SourceControlView {
    /// 空のソース管理ビューを作る（既定：`sub_focus = List`、`empty_state = NoWorkspace`）。
    #[inline(never)]
    pub fn new() -> Self {
        Self {
            rect: RectDip::default(),
            empty_state: ScEmptyState::NoWorkspace,
            sub_focus: ScFocus::List,
            branch_label: String::new(),
            entries: Vec::new(),
            rows: Vec::new(),
            counts: (0, 0, 0),
            selected_row: None,
            hover_row: None,
            hover_header: None,
            hover_commit_btn: false,
            scroll_top: 0,
            wheel_rem: 0,
            scroll_drag: None,
            busy: false,
            commit_input: TextInput::new(layout_owner::SC_COMMIT_INPUT, COMMIT_MAX_CHARS),
        }
    }

    // ---- 幾何 ----

    /// パネル全体の矩形を設定し、スクロール位置を範囲内に収める。
    pub fn layout(&mut self, rect: RectDip) {
        self.rect = rect;
        self.clamp_scroll();
    }

    /// パネル全体の矩形。
    pub fn rect(&self) -> RectDip {
        self.rect
    }

    /// 点がパネル内か。
    pub fn contains(&self, p: PointDip) -> bool {
        self.rect.contains(p)
    }

    /// 変更一覧（または案内文）の領域。
    pub fn list_rect(&self) -> RectDip {
        let top = self.rect.y
            + HEADER_H
            + if self.empty_state == ScEmptyState::Active {
                COMMIT_AREA_H
            } else {
                0.0
            };
        RectDip {
            x: self.rect.x,
            y: top,
            w: self.rect.w.max(0.0),
            h: (self.rect.bottom() - top).max(0.0),
        }
    }

    fn header_rect(&self) -> RectDip {
        RectDip {
            x: self.rect.x,
            y: self.rect.y,
            w: self.rect.w.max(0.0),
            h: HEADER_H.min(self.rect.h.max(0.0)),
        }
    }

    fn explorer_btn_rect(&self) -> RectDip {
        let hr = self.header_rect();
        let w = HEADER_BTN_W.min(hr.w);
        let h = HEADER_BTN_H.min(hr.h);
        RectDip {
            x: (hr.right() - PAD_X - w).max(hr.x),
            y: hr.y + ((hr.h - h) / 2.0).max(0.0),
            w,
            h,
        }
    }

    fn refresh_btn_rect(&self) -> RectDip {
        let hr = self.header_rect();
        let ex = self.explorer_btn_rect();
        let w = HEADER_BTN_W.min((ex.x - HEADER_BTN_GAP - hr.x).max(0.0));
        RectDip {
            x: (ex.x - HEADER_BTN_GAP - w).max(hr.x),
            y: ex.y,
            w,
            h: ex.h,
        }
    }

    fn push_btn_rect(&self) -> RectDip {
        let hr = self.header_rect();
        let rf = self.refresh_btn_rect();
        let w = HEADER_BTN_W.min((rf.x - HEADER_BTN_GAP - hr.x).max(0.0));
        RectDip {
            x: (rf.x - HEADER_BTN_GAP - w).max(hr.x),
            y: rf.y,
            w,
            h: rf.h,
        }
    }

    fn pull_btn_rect(&self) -> RectDip {
        let hr = self.header_rect();
        let ps = self.push_btn_rect();
        let w = HEADER_BTN_W.min((ps.x - HEADER_BTN_GAP - hr.x).max(0.0));
        RectDip {
            x: (ps.x - HEADER_BTN_GAP - w).max(hr.x),
            y: ps.y,
            w,
            h: ps.h,
        }
    }

    fn branch_btn_rect(&self) -> RectDip {
        let hr = self.header_rect();
        let right_anchor = if self.empty_state == ScEmptyState::Active {
            self.pull_btn_rect().x
        } else {
            self.refresh_btn_rect().x
        };
        let x = hr.x + 2.0;
        let w = (right_anchor - HEADER_BTN_GAP - x).max(0.0);
        RectDip {
            x,
            y: hr.y + 1.0,
            w,
            h: (hr.h - 2.0).max(0.0),
        }
    }

    fn commit_area_rect(&self) -> Option<RectDip> {
        if self.empty_state != ScEmptyState::Active {
            return None;
        }
        let top = self.rect.y + HEADER_H;
        let avail_h = (self.rect.bottom() - top).max(0.0);
        Some(RectDip {
            x: self.rect.x,
            y: top,
            w: self.rect.w.max(0.0),
            h: COMMIT_AREA_H.min(avail_h),
        })
    }

    fn commit_input_rect(&self) -> Option<RectDip> {
        let ca = self.commit_area_rect()?;
        Some(RectDip {
            x: ca.x + PAD_X,
            y: ca.y + COMMIT_TOP_PAD,
            w: (ca.w - 2.0 * PAD_X).max(0.0),
            h: INPUT_H.min((ca.h - COMMIT_TOP_PAD).max(0.0)),
        })
    }

    fn commit_btn_rect(&self) -> Option<RectDip> {
        let ca = self.commit_area_rect()?;
        let y = ca.y + COMMIT_TOP_PAD + INPUT_H + COMMIT_GAP;
        Some(RectDip {
            x: ca.x + PAD_X,
            y,
            w: (ca.w - 2.0 * PAD_X).max(0.0),
            h: COMMIT_BTN_H.min((ca.bottom() - y).max(0.0)),
        })
    }

    fn visible_rows(&self) -> usize {
        (self.list_rect().h / ROW_H).floor().max(0.0) as usize
    }

    fn max_scroll(&self) -> usize {
        self.rows.len().saturating_sub(self.visible_rows())
    }

    fn clamp_scroll(&mut self) {
        self.scroll_top = self.scroll_top.min(self.max_scroll());
    }

    fn page(&self) -> usize {
        self.visible_rows().saturating_sub(1).max(1)
    }

    fn has_bar(&self) -> bool {
        self.rows.len() > self.visible_rows()
    }

    fn track(&self) -> RectDip {
        let lr = self.list_rect();
        let w = BAR_W.min(lr.w).max(0.0);
        RectDip {
            x: lr.right() - w,
            y: lr.y,
            w,
            h: lr.h,
        }
    }

    fn thumb(&self) -> RectDip {
        let t = self.track();
        let max = self.max_scroll();
        let vis = (t.h / ROW_H).max(0.0);
        let total = max as f32 + vis.max(1.0);
        let len = (t.h * vis / total).clamp(THUMB_MIN.min(t.h), t.h);
        let y = if max == 0 {
            t.y
        } else {
            t.y + (t.h - len) * self.scroll_top.min(max) as f32 / max as f32
        };
        RectDip {
            x: t.x,
            y,
            w: t.w,
            h: len,
        }
    }

    fn content_right(&self) -> f32 {
        let lr = self.list_rect();
        lr.right() - if self.has_bar() { BAR_W } else { 0.0 }
    }

    fn row_y(&self, row_idx: usize) -> f32 {
        self.list_rect().y + (row_idx as f32 - self.scroll_top as f32) * ROW_H
    }

    fn row_at(&self, p: PointDip) -> Option<usize> {
        let lr = self.list_rect();
        if !lr.contains(p) {
            return None;
        }
        let k = ((p.y - lr.y) / ROW_H).floor() as usize;
        if k >= self.visible_rows() {
            return None;
        }
        let idx = self.scroll_top + k;
        (idx < self.rows.len()).then_some(idx)
    }

    fn section_btn_rect(&self, y: f32) -> RectDip {
        let right = self.content_right();
        RectDip {
            x: (right - PAD_X - INLINE_BTN_W).max(self.rect.x),
            y: y + ((ROW_H - INLINE_BTN_H) / 2.0).max(0.0),
            w: INLINE_BTN_W,
            h: INLINE_BTN_H,
        }
    }

    /// エントリ行のインラインボタン一覧（右から左の順で返す）。
    #[inline(never)]
    fn entry_inline_buttons(&self, entry: &ChangeEntry, y: f32) -> InlineBtns {
        let right = self.content_right();
        let btn_y = y + ((ROW_H - INLINE_BTN_H) / 2.0).max(0.0);
        let btn_right = right - BADGE_PAD - BADGE_W - INLINE_BTN_GAP;
        let mut out = InlineBtns {
            items: [
                (InlineBtnKind::Stage, RectDip::default()),
                (InlineBtnKind::Stage, RectDip::default()),
            ],
            len: 0,
        };
        let mut push_btn = |kind: InlineBtnKind, slot: usize| {
            let x = btn_right - (slot + 1) as f32 * INLINE_BTN_W - slot as f32 * INLINE_BTN_GAP;
            if x >= self.rect.x + PAD_X {
                out.items[out.len] = (
                    kind,
                    RectDip {
                        x,
                        y: btn_y,
                        w: INLINE_BTN_W,
                        h: INLINE_BTN_H,
                    },
                );
                out.len += 1;
            }
        };
        match entry.section {
            ChangeSection::Staged => push_btn(InlineBtnKind::Unstage, 0),
            ChangeSection::Conflict => push_btn(InlineBtnKind::Stage, 0),
            ChangeSection::Unstaged => {
                push_btn(InlineBtnKind::Stage, 0);
                if entry.kind != ChangeKind::Untracked {
                    push_btn(InlineBtnKind::Discard, 1);
                }
            }
        }
        out
    }

    fn ensure_visible(&mut self, row_idx: usize) {
        let vis = self.visible_rows();
        if vis == 0 {
            return;
        }
        if row_idx < self.scroll_top {
            self.scroll_top = row_idx;
        } else if row_idx >= self.scroll_top + vis {
            self.scroll_top = row_idx + 1 - vis;
        }
        self.clamp_scroll();
    }

    // ---- 状態管理 ----

    /// 空状態／有効状態を切り替える。`Active` 以外ではエントリ・行・ブランチ名を消去する。
    #[inline(never)]
    pub fn set_empty_state(&mut self, state: ScEmptyState) {
        self.empty_state = state;
        if state != ScEmptyState::Active {
            self.branch_label.clear();
            self.entries.clear();
            self.rows.clear();
            self.counts = (0, 0, 0);
            self.selected_row = None;
            self.hover_row = None;
            if matches!(
                self.hover_header,
                Some(HeaderPart::Branch | HeaderPart::Pull | HeaderPart::Push)
            ) {
                self.hover_header = None;
            }
            self.hover_commit_btn = false;
            self.scroll_top = 0;
            self.wheel_rem = 0;
            self.scroll_drag = None;
            self.sub_focus = ScFocus::List;
        } else {
            self.clamp_scroll();
        }
    }

    /// 現在の空状態／有効状態。
    pub fn empty_state(&self) -> ScEmptyState {
        self.empty_state
    }

    /// リポジトリ状態（ブランチ名・変更一覧）を反映する。
    ///
    /// 直前に選択していた `(section, ws_rel)` が残っていれば選択を維持し、無ければ最初の変更行を選ぶ。
    #[inline(never)]
    pub fn set_status(&mut self, branch_label: String, entries: Vec<ChangeEntry>) {
        let prev_key = self
            .selected_entry()
            .map(|(_, e)| (e.section, e.ws_rel.clone()));
        self.empty_state = ScEmptyState::Active;
        self.branch_label = branch_label;
        self.entries = entries;
        self.rebuild_rows();

        self.selected_row = prev_key
            .and_then(|(sec, rel)| {
                self.rows.iter().position(|&row| {
                    matches!(row, ScRow::Entry(idx)
                        if self.entries[idx].section == sec && self.entries[idx].ws_rel == rel)
                })
            })
            .or_else(|| self.rows.iter().position(|r| matches!(r, ScRow::Entry(_))));

        if self.hover_row.is_some_and(|r| r >= self.rows.len()) {
            self.hover_row = None;
        }
        self.clamp_scroll();
    }

    #[inline(never)]
    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let mut staged = 0usize;
        let mut unstaged = 0usize;
        let mut conflict = 0usize;
        for section in [
            ChangeSection::Conflict,
            ChangeSection::Staged,
            ChangeSection::Unstaged,
        ] {
            let count = self.entries.iter().filter(|e| e.section == section).count();
            match section {
                ChangeSection::Staged => staged = count,
                ChangeSection::Unstaged => unstaged = count,
                ChangeSection::Conflict => conflict = count,
            }
            if count == 0 {
                continue;
            }
            self.rows.push(ScRow::Section { section, count });
            for (idx, e) in self.entries.iter().enumerate() {
                if e.section == section {
                    self.rows.push(ScRow::Entry(idx));
                }
            }
        }
        self.counts = (staged, unstaged, conflict);
    }

    /// Git 書き込み操作の実行中フラグを設定する。
    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    /// Git 書き込み操作が実行中か。
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// パネル内の現在のサブフォーカス。
    pub fn sub_focus(&self) -> ScFocus {
        self.sub_focus
    }

    /// パネル内のサブフォーカスを設定する（非 `Active` 時は常に `List`）。
    pub fn set_sub_focus(&mut self, focus: ScFocus) {
        self.sub_focus = if self.empty_state == ScEmptyState::Active {
            focus
        } else {
            ScFocus::List
        };
    }

    /// コミット入力欄の現在の文字列。
    pub fn commit_text(&self) -> &str {
        self.commit_input.text()
    }

    /// コミット入力欄の文字数。
    pub fn commit_chars(&self) -> usize {
        self.commit_input.text().chars().count()
    }

    /// コミット入力欄を空にし、Undo/Redo 履歴も消去する。
    pub fn clear_commit_input(&mut self) {
        self.commit_input.set_text("");
        self.commit_input.clear_history();
    }

    /// ワークスペース切替時の全リセット。
    #[inline(never)]
    pub fn reset_for_workspace(&mut self) {
        self.clear_commit_input();
        self.empty_state = ScEmptyState::NoWorkspace;
        self.sub_focus = ScFocus::List;
        self.branch_label.clear();
        self.entries.clear();
        self.rows.clear();
        self.counts = (0, 0, 0);
        self.selected_row = None;
        self.hover_row = None;
        self.hover_header = None;
        self.hover_commit_btn = false;
        self.scroll_top = 0;
        self.wheel_rem = 0;
        self.scroll_drag = None;
        self.busy = false;
    }

    /// `idx` 番目の変更エントリを返す。
    pub fn entry(&self, idx: usize) -> Option<&ChangeEntry> {
        self.entries.get(idx)
    }

    /// 選択中の変更エントリとインデックスを返す。
    pub fn selected_entry(&self) -> Option<(usize, &ChangeEntry)> {
        let row = self.selected_row.and_then(|r| self.rows.get(r))?;
        if let ScRow::Entry(idx) = *row {
            self.entries.get(idx).map(|e| (idx, e))
        } else {
            None
        }
    }

    /// `(staged, unstaged, conflict)` の件数。
    pub fn counts(&self) -> (usize, usize, usize) {
        self.counts
    }

    /// `WM_CAPTURECHANGED`：スクロールバーのつまみドラッグを解除する。
    pub fn capture_lost(&mut self) {
        self.scroll_drag = None;
    }

    /// コミット入力欄が IME 変換中か。
    pub fn is_composing(&self) -> bool {
        self.commit_input.is_composing()
    }

    // ---- 選択・アクション補助 ----

    fn next_entry_row(&self, mut i: usize, down: bool) -> Option<usize> {
        loop {
            match self.rows.get(i)? {
                ScRow::Entry(_) => return Some(i),
                ScRow::Section { .. } => {
                    if down {
                        i += 1;
                    } else {
                        i = i.checked_sub(1)?;
                    }
                }
            }
        }
    }

    fn first_entry_row(&self) -> Option<usize> {
        self.rows.iter().position(|r| matches!(r, ScRow::Entry(_)))
    }

    fn last_entry_row(&self) -> Option<usize> {
        self.rows.iter().rposition(|r| matches!(r, ScRow::Entry(_)))
    }

    #[inline(never)]
    fn move_selection(&mut self, vk_code: u16) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let target = match self.selected_row {
            None => match vk_code {
                key::END => self.last_entry_row(),
                _ => self.first_entry_row(),
            },
            Some(cur) => match vk_code {
                vk::UP => cur
                    .checked_sub(1)
                    .and_then(|i| self.next_entry_row(i, false)),
                vk::DOWN => self.next_entry_row(cur + 1, true),
                key::HOME => self.first_entry_row(),
                key::END => self.last_entry_row(),
                vk::PRIOR => {
                    let cand = cur.saturating_sub(self.page());
                    self.next_entry_row(cand, false)
                        .or_else(|| self.next_entry_row(cand, true))
                }
                vk::NEXT => {
                    let cand = (cur + self.page()).min(last);
                    self.next_entry_row(cand, true)
                        .or_else(|| self.next_entry_row(cand, false))
                }
                _ => None,
            },
        };
        if let Some(row_idx) = target {
            self.selected_row = Some(row_idx);
            if vk_code == key::HOME {
                self.scroll_top = 0;
            } else {
                self.ensure_visible(row_idx);
            }
        }
    }

    #[inline(never)]
    fn open_action_for(&self, entry_idx: usize) -> Option<ScAction> {
        let entry = self.entries.get(entry_idx)?;
        match entry.section {
            ChangeSection::Staged => Some(ScAction::OpenDiff {
                repo_rel: entry.repo_rel.clone(),
                ws_rel: entry.ws_rel.clone(),
                scope: DiffScope::Staged,
            }),
            ChangeSection::Unstaged => {
                if entry.kind != ChangeKind::Untracked {
                    Some(ScAction::OpenDiff {
                        repo_rel: entry.repo_rel.clone(),
                        ws_rel: entry.ws_rel.clone(),
                        scope: DiffScope::Unstaged,
                    })
                } else if !entry.is_dir {
                    Some(ScAction::OpenFile(entry.ws_rel.clone()))
                } else {
                    None
                }
            }
            ChangeSection::Conflict => {
                if !entry.is_dir {
                    Some(ScAction::OpenFile(entry.ws_rel.clone()))
                } else {
                    None
                }
            }
        }
    }

    #[inline(never)]
    fn inline_action_for(&self, entry_idx: usize, kind: InlineBtnKind) -> Option<ScAction> {
        let entry = self.entries.get(entry_idx)?;
        match kind {
            InlineBtnKind::Stage => Some(ScAction::StageFile(entry.repo_rel.clone())),
            InlineBtnKind::Unstage => Some(ScAction::UnstageFile(entry.repo_rel.clone())),
            InlineBtnKind::Discard => Some(ScAction::DiscardFile {
                ws_rel: entry.ws_rel.clone(),
                section: entry.section,
            }),
        }
    }

    // ---- キーボード・文字・IME ----

    /// キー入力を処理する。IME 変換中はコミット入力欄以外へ流さない。
    #[inline(never)]
    pub fn on_key(&mut self, e: &KeyEvent, clip: &dyn Clipboard) -> Option<ScAction> {
        // IME 変換中保護
        if e.composing
            || (self.sub_focus == ScFocus::CommitInput && self.commit_input.is_composing())
        {
            if self.sub_focus == ScFocus::CommitInput && self.empty_state == ScEmptyState::Active {
                let _ = self.commit_input.on_key(e, clip);
            }
            return None;
        }

        // Ctrl+Enter：Active 時は CommitInput / List どちらからもコミット
        if e.ctrl
            && !e.alt
            && !e.shift
            && e.vk == vk::RETURN
            && self.empty_state == ScEmptyState::Active
        {
            return Some(ScAction::Commit(self.commit_text().to_string()));
        }

        // Tab / Shift+Tab：Active 時は CommitInput ⇔ List 切替
        if !e.ctrl && !e.alt && e.vk == vk::TAB {
            if self.empty_state == ScEmptyState::Active {
                self.sub_focus = match self.sub_focus {
                    ScFocus::CommitInput => ScFocus::List,
                    ScFocus::List => ScFocus::CommitInput,
                };
            }
            return None;
        }

        // Esc：エディタへフォーカスを戻す
        if !e.ctrl && !e.alt && !e.shift && e.vk == vk::ESCAPE {
            return Some(ScAction::FocusEditor);
        }

        if self.empty_state != ScEmptyState::Active {
            return None;
        }

        if self.sub_focus == ScFocus::CommitInput {
            let _ = self.commit_input.on_key(e, clip);
            return None;
        }

        // List フォーカス時のキー操作
        if e.ctrl || e.alt {
            return None;
        }

        // コンテキストメニュー（Shift+F10 / VK_APPS）
        if (e.vk == vk::F10 && e.shift) || (e.vk == key::APPS && !e.shift) {
            let row_idx = match self.selected_row {
                Some(r) => r,
                None => {
                    let first = self.first_entry_row()?;
                    self.selected_row = Some(first);
                    first
                }
            };
            self.ensure_visible(row_idx);
            let ScRow::Entry(entry_idx) = self.rows[row_idx] else {
                return None;
            };
            let lr = self.list_rect();
            let pos = PointDip {
                x: lr.x + PAD_X,
                y: self.row_y(row_idx) + ROW_H,
            };
            return Some(ScAction::ContextMenu { pos, entry_idx });
        }

        match e.vk {
            vk::UP | vk::DOWN | key::HOME | key::END | vk::PRIOR | vk::NEXT => {
                self.move_selection(e.vk);
                None
            }
            vk::SPACE if !e.shift => {
                let (_, entry) = self.selected_entry()?;
                match entry.section {
                    ChangeSection::Staged => Some(ScAction::UnstageFile(entry.repo_rel.clone())),
                    ChangeSection::Unstaged | ChangeSection::Conflict => {
                        Some(ScAction::StageFile(entry.repo_rel.clone()))
                    }
                }
            }
            vk::RETURN if !e.shift => {
                let (idx, _) = self.selected_entry()?;
                self.open_action_for(idx)
            }
            key::O if !e.shift => {
                let (_, entry) = self.selected_entry()?;
                if !entry.is_dir && entry.kind != ChangeKind::Deleted {
                    Some(ScAction::OpenFile(entry.ws_rel.clone()))
                } else {
                    None
                }
            }
            vk::DELETE if !e.shift => {
                let (_, entry) = self.selected_entry()?;
                Some(ScAction::DiscardFile {
                    ws_rel: entry.ws_rel.clone(),
                    section: entry.section,
                })
            }
            _ => None,
        }
    }

    /// 文字入力（コミット入力欄にフォーカスがある Active 時のみ）。内容が変わったら `true`。
    pub fn on_char(&mut self, s: &str) -> bool {
        if self.sub_focus != ScFocus::CommitInput || self.empty_state != ScEmptyState::Active {
            return false;
        }
        self.commit_input.on_char(s) == TextInputResult::Changed
    }

    /// IME 通知（コミット入力欄にフォーカスがある Active 時のみ）。処理したら `true`。
    pub fn on_ime(&mut self, ev: &ImeEvent) -> bool {
        if self.sub_focus != ScFocus::CommitInput || self.empty_state != ScEmptyState::Active {
            return false;
        }
        let _ = self.commit_input.on_ime(ev);
        true
    }

    /// IME 候補窓の位置合わせ用キャレット矩形。
    pub fn ime_caret_rect(&self) -> Option<RectDip> {
        if self.sub_focus != ScFocus::CommitInput || self.empty_state != ScEmptyState::Active {
            return None;
        }
        Some(self.commit_input.caret_rect(self.commit_input_rect()?))
    }

    /// `IMR_QUERYCHARPOSITION` 用の文字矩形（再整形はしない）。
    pub fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        if self.sub_focus != ScFocus::CommitInput || self.empty_state != ScEmptyState::Active {
            return None;
        }
        self.commit_input.char_rect(byte, self.commit_input_rect()?)
    }

    // ---- マウス・カーソル ----

    /// マウス入力を処理する。
    #[inline(never)]
    pub fn on_mouse(&mut self, e: &MouseEvent, shaper: &dyn TextShaper) -> Option<ScAction> {
        // スクロールバーつまみのドラッグ中
        if let Some(grab) = self.scroll_drag {
            match e.kind {
                MouseKind::Move => {
                    self.drag_scroll_to(e.pos.y, grab);
                    return None;
                }
                MouseKind::Up => {
                    self.scroll_drag = None;
                    return None;
                }
                _ => {}
            }
        }

        // コミット入力欄のドラッグ継続（移動・解放）
        if matches!(e.kind, MouseKind::Move | MouseKind::Up)
            && let Some(ir) = self.commit_input_rect()
            && self.commit_input.on_mouse(e, ir, shaper)
        {
            return None;
        }

        match e.kind {
            MouseKind::Leave => {
                self.hover_row = None;
                self.hover_header = None;
                self.hover_commit_btn = false;
                None
            }
            MouseKind::Wheel { delta, horizontal } => {
                if horizontal || !self.list_rect().contains(e.pos) {
                    return None;
                }
                let total = self.wheel_rem + i32::from(delta) * WHEEL_ROWS;
                self.wheel_rem = total % 120;
                let n = total / 120;
                let top = if n >= 0 {
                    self.scroll_top.saturating_sub(n as usize)
                } else {
                    self.scroll_top.saturating_add(n.unsigned_abs() as usize)
                };
                self.scroll_top = top.min(self.max_scroll());
                None
            }
            MouseKind::Move => {
                self.update_hover(e.pos);
                None
            }
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                self.mouse_left(e, shaper)
            }
            MouseKind::Down if e.button == MouseButton::Right => self.mouse_right(e.pos),
            _ => None,
        }
    }

    #[inline(never)]
    fn drag_scroll_to(&mut self, py: f32, grab: f32) {
        let track = self.track();
        let thumb = self.thumb();
        let span = track.h - thumb.h;
        let max = self.max_scroll();
        if span <= 0.0 || max == 0 {
            self.scroll_top = 0;
            return;
        }
        let ratio = ((py - grab - track.y) / span).clamp(0.0, 1.0);
        self.scroll_top = (ratio * max as f32).round() as usize;
    }

    #[inline(never)]
    fn update_hover(&mut self, p: PointDip) {
        self.hover_header = None;
        self.hover_commit_btn = false;
        self.hover_row = None;
        if !self.rect.contains(p) {
            return;
        }
        if self.explorer_btn_rect().contains(p) {
            self.hover_header = Some(HeaderPart::Explorer);
        } else if self.refresh_btn_rect().contains(p) {
            self.hover_header = Some(HeaderPart::Refresh);
        } else if self.empty_state == ScEmptyState::Active && self.push_btn_rect().contains(p) {
            self.hover_header = Some(HeaderPart::Push);
        } else if self.empty_state == ScEmptyState::Active && self.pull_btn_rect().contains(p) {
            self.hover_header = Some(HeaderPart::Pull);
        } else if self.empty_state == ScEmptyState::Active && self.branch_btn_rect().contains(p) {
            self.hover_header = Some(HeaderPart::Branch);
        } else if self.commit_btn_rect().is_some_and(|r| r.contains(p)) {
            self.hover_commit_btn = true;
        } else if self.empty_state == ScEmptyState::Active
            && (!self.has_bar() || !self.track().contains(p))
        {
            self.hover_row = self.row_at(p);
        }
    }

    #[inline(never)]
    fn mouse_left(&mut self, e: &MouseEvent, shaper: &dyn TextShaper) -> Option<ScAction> {
        let p = e.pos;
        if !self.rect.contains(p) {
            return None;
        }

        // ヘッダーバー
        if self.header_rect().contains(p) {
            if e.kind != MouseKind::Down {
                return None;
            }
            if self.explorer_btn_rect().contains(p) {
                return Some(ScAction::SwitchToExplorer);
            }
            if self.refresh_btn_rect().contains(p) {
                return Some(ScAction::Refresh);
            }
            if self.empty_state == ScEmptyState::Active {
                if self.push_btn_rect().contains(p) {
                    return Some(ScAction::Push);
                }
                if self.pull_btn_rect().contains(p) {
                    return Some(ScAction::Pull);
                }
                if self.branch_btn_rect().contains(p) {
                    return Some(ScAction::SwitchBranch);
                }
            }
            return None;
        }

        if self.empty_state != ScEmptyState::Active {
            return None;
        }

        // コミット入力欄
        if let Some(ir) = self.commit_input_rect()
            && ir.contains(p)
        {
            self.sub_focus = ScFocus::CommitInput;
            self.commit_input.on_mouse(e, ir, shaper);
            return None;
        }

        // コミットボタン
        if let Some(br) = self.commit_btn_rect()
            && br.contains(p)
        {
            if e.kind == MouseKind::Down {
                return Some(ScAction::Commit(self.commit_text().to_string()));
            }
            return None;
        }

        // 変更一覧
        if !self.list_rect().contains(p) {
            return None;
        }
        self.sub_focus = ScFocus::List;

        // スクロールバー
        if self.has_bar() && self.track().contains(p) {
            if e.kind == MouseKind::Down {
                let thumb = self.thumb();
                if thumb.contains(p) {
                    self.scroll_drag = Some(p.y - thumb.y);
                } else {
                    let page = self.page();
                    let top = if p.y < thumb.y {
                        self.scroll_top.saturating_sub(page)
                    } else {
                        self.scroll_top + page
                    };
                    self.scroll_top = top.min(self.max_scroll());
                }
            }
            return None;
        }

        let row_idx = self.row_at(p)?;
        let y = self.row_y(row_idx);
        match self.rows[row_idx] {
            ScRow::Section { section, .. } => {
                if e.kind == MouseKind::Down && self.section_btn_rect(y).contains(p) {
                    match section {
                        ChangeSection::Staged => Some(ScAction::UnstageAll),
                        ChangeSection::Unstaged => Some(ScAction::StageAll),
                        ChangeSection::Conflict => None,
                    }
                } else {
                    None
                }
            }
            ScRow::Entry(entry_idx) => {
                self.selected_row = Some(row_idx);
                if let Some(entry) = self.entries.get(entry_idx) {
                    for &(kind, btn_rect) in &*self.entry_inline_buttons(entry, y) {
                        if btn_rect.contains(p) {
                            return if e.kind == MouseKind::Down {
                                self.inline_action_for(entry_idx, kind)
                            } else {
                                None
                            };
                        }
                    }
                }
                if e.kind == MouseKind::DoubleClick {
                    self.open_action_for(entry_idx)
                } else {
                    None
                }
            }
        }
    }

    #[inline(never)]
    fn mouse_right(&mut self, p: PointDip) -> Option<ScAction> {
        if self.empty_state != ScEmptyState::Active || !self.list_rect().contains(p) {
            return None;
        }
        if self.has_bar() && self.track().contains(p) {
            return None;
        }
        self.sub_focus = ScFocus::List;
        let row_idx = self.row_at(p)?;
        let ScRow::Entry(entry_idx) = self.rows[row_idx] else {
            return None;
        };
        self.selected_row = Some(row_idx);
        Some(ScAction::ContextMenu { pos: p, entry_idx })
    }

    /// 指定座標のマウスカーソル形状。パネル外なら `None`。
    pub fn cursor_at(&self, p: PointDip) -> Option<CursorShape> {
        if !self.rect.contains(p) {
            return None;
        }
        if self.commit_input_rect().is_some_and(|r| r.contains(p)) {
            Some(CursorShape::IBeam)
        } else {
            Some(CursorShape::Arrow)
        }
    }

    // ---- 描画 ----

    /// パネル全体を描画する。一覧は可視行のみ描画し、変化する文字列は `draw_transient_text` を使う。
    #[inline(never)]
    pub fn paint(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        theme: &Theme,
        focused: bool,
    ) {
        if self.rect.w <= 0.0 || self.rect.h <= 0.0 {
            return;
        }
        r.fill_rect(self.rect, theme.chrome_bg);
        self.paint_header(r, theme);
        if self.empty_state == ScEmptyState::Active {
            self.paint_commit_area(r, shaper, theme, focused);
        }
        self.paint_list(r, theme, focused);
    }

    #[inline(never)]
    fn paint_header(&self, r: &mut dyn Renderer, theme: &Theme) {
        let hr = self.header_rect();
        if hr.h <= 0.0 {
            return;
        }
        let line_h = r.measure_text("A", FontRole::Ui).h;

        // 左：ブランチ名（または「ソース管理」）
        let br = self.branch_btn_rect();
        if br.w > 0.0 {
            if self.hover_header == Some(HeaderPart::Branch)
                && self.empty_state == ScEmptyState::Active
            {
                r.fill_rect(br, theme.chrome_hover);
            }
            let avail = (br.w - 2.0 * PAD_X).max(0.0);
            let ty = br.y + ((br.h - line_h) / 2.0).max(0.0);
            let ox = br.x + PAD_X;
            if self.empty_state == ScEmptyState::Active && !self.branch_label.is_empty() {
                let sanitized = escape_display(&self.branch_label);
                let text = fit_transient(r, &sanitized, avail);
                if !text.is_empty() {
                    r.draw_transient_text(
                        &text,
                        FontRole::Ui,
                        PointDip { x: ox, y: ty },
                        theme.chrome_fg,
                    );
                }
            } else {
                let text = fit_transient(r, messages::SC_HEADING, avail);
                if !text.is_empty() {
                    r.draw_transient_text(
                        &text,
                        FontRole::Ui,
                        PointDip { x: ox, y: ty },
                        theme.chrome_fg,
                    );
                }
            }
        }

        // 右：プル（↓）・プッシュ（↑）・更新（↻）・ツリーへ戻る（←）
        let draw_icon_btn =
            |r: &mut dyn Renderer, rect: RectDip, glyph: &str, hovered: bool, fg: Color| {
                if rect.w <= 0.0 || rect.h <= 0.0 {
                    return;
                }
                if hovered {
                    r.fill_rect(rect, theme.chrome_hover);
                }
                draw_centered_glyph(r, rect, glyph, fg);
            };
        if self.empty_state == ScEmptyState::Active {
            let sync_fg = if self.busy {
                theme.line_number
            } else {
                theme.chrome_fg
            };
            draw_icon_btn(
                r,
                self.pull_btn_rect(),
                "↓",
                !self.busy && self.hover_header == Some(HeaderPart::Pull),
                sync_fg,
            );
            draw_icon_btn(
                r,
                self.push_btn_rect(),
                "↑",
                !self.busy && self.hover_header == Some(HeaderPart::Push),
                sync_fg,
            );
        }
        draw_icon_btn(
            r,
            self.refresh_btn_rect(),
            "↻",
            self.hover_header == Some(HeaderPart::Refresh),
            theme.chrome_fg,
        );
        draw_icon_btn(
            r,
            self.explorer_btn_rect(),
            "←",
            self.hover_header == Some(HeaderPart::Explorer),
            theme.chrome_fg,
        );

        // 下端区切り線
        let sep_y = hr.bottom() - 1.0;
        r.draw_line(
            PointDip { x: hr.x, y: sep_y },
            PointDip {
                x: hr.right(),
                y: sep_y,
            },
            theme.chrome_hover,
            1.0,
        );
    }

    #[inline(never)]
    fn paint_commit_area(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        theme: &Theme,
        focused: bool,
    ) {
        let Some(ca) = self.commit_area_rect() else {
            return;
        };
        if ca.h <= 0.0 {
            return;
        }
        let input_focused = focused && self.sub_focus == ScFocus::CommitInput;
        if let Some(ir) = self.commit_input_rect()
            && ir.w > 0.0
            && ir.h > 0.0
        {
            let frame = if input_focused {
                theme.focus_border
            } else {
                theme.line_number
            };
            self.commit_input
                .paint(r, shaper, theme, ir, input_focused, frame);
            if self.commit_input.text().is_empty() && !self.commit_input.is_composing() {
                let avail = (ir.w - 8.0).max(0.0);
                let ph = fit_transient(r, messages::SC_COMMIT_PLACEHOLDER, avail);
                if !ph.is_empty() {
                    let lh = shaper.font_metrics(FontRole::Ui).line_h;
                    let y = ir.y + ((ir.h - lh) / 2.0).max(0.0);
                    r.draw_transient_text(
                        &ph,
                        FontRole::Ui,
                        PointDip { x: ir.x + 4.0, y },
                        theme.line_number,
                    );
                }
            }
        }

        if let Some(br) = self.commit_btn_rect()
            && br.w > 0.0
            && br.h > 0.0
        {
            let staged = self.counts.0;
            let active_style = staged > 0 && !self.busy;
            let bg = if self.hover_commit_btn {
                theme.chrome_hover
            } else {
                theme.bg
            };
            let border = if active_style {
                theme.focus_border
            } else {
                theme.line_number
            };
            let fg = if active_style {
                theme.chrome_fg
            } else {
                theme.line_number
            };
            r.fill_rect(br, bg);
            r.stroke_rect(br, border, 1.0);

            let label = if staged > 0 {
                messages::sc_commit_btn_count(staged)
            } else {
                messages::SC_COMMIT_BTN.to_string()
            };
            let avail = (br.w - 8.0).max(0.0);
            let text = fit_transient(r, &label, avail);
            if !text.is_empty() {
                let sz = r.measure_transient_text(&text, FontRole::Ui);
                let origin = PointDip {
                    x: br.x + ((br.w - sz.w) / 2.0).max(0.0),
                    y: br.y + ((br.h - sz.h) / 2.0).max(0.0),
                };
                r.draw_transient_text(&text, FontRole::Ui, origin, fg);
            }
        }

        // 下端区切り線
        let sep_y = ca.bottom() - 1.0;
        r.draw_line(
            PointDip { x: ca.x, y: sep_y },
            PointDip {
                x: ca.right(),
                y: sep_y,
            },
            theme.chrome_hover,
            1.0,
        );
    }

    #[inline(never)]
    fn paint_list(&self, r: &mut dyn Renderer, theme: &Theme, focused: bool) {
        let lr = self.list_rect();
        if lr.w <= 0.0 || lr.h <= 0.0 {
            return;
        }
        let avail_hint = (lr.w - 2.0 * HINT_PAD).max(0.0);
        if self.empty_state != ScEmptyState::Active {
            let msg = match self.empty_state {
                ScEmptyState::NoWorkspace => messages::SC_EMPTY_NO_WS,
                ScEmptyState::NotARepo => messages::SC_EMPTY_NOT_REPO,
                ScEmptyState::NotInstalled => messages::SC_EMPTY_NOT_INSTALLED,
                ScEmptyState::Disabled => messages::SC_EMPTY_DISABLED,
                ScEmptyState::Active => unreachable!(),
            };
            let text = fit_transient(r, msg, avail_hint);
            if !text.is_empty() {
                r.draw_text(
                    &text,
                    FontRole::Ui,
                    PointDip {
                        x: lr.x + HINT_PAD,
                        y: lr.y + HINT_PAD,
                    },
                    theme.line_number,
                );
            }
            return;
        }

        if self.entries.is_empty() {
            let text = fit_transient(r, messages::SC_EMPTY_CLEAN, avail_hint);
            if !text.is_empty() {
                r.draw_text(
                    &text,
                    FontRole::Ui,
                    PointDip {
                        x: lr.x + HINT_PAD,
                        y: lr.y + HINT_PAD,
                    },
                    theme.line_number,
                );
            }
            return;
        }

        let vis = self.visible_rows();
        let bar = self.has_bar();
        let content_right = self.content_right();
        let line_h = r.measure_text("A", FontRole::Ui).h;
        let dy = ((ROW_H - line_h) / 2.0).max(0.0);
        let start = self.scroll_top.min(self.rows.len());
        let end = (start + vis).min(self.rows.len());

        for (k, &row) in self.rows[start..end].iter().enumerate() {
            let row_idx = start + k;
            let y = lr.y + k as f32 * ROW_H;
            let ty = y + dy;
            let row_w = (content_right - lr.x).max(0.0);

            match row {
                ScRow::Section { section, count } => {
                    let has_btn =
                        matches!(section, ChangeSection::Staged | ChangeSection::Unstaged);
                    let btn_rect = self.section_btn_rect(y);
                    let label_right = if has_btn {
                        btn_rect.x - INLINE_BTN_GAP
                    } else {
                        content_right - PAD_X
                    };
                    let avail = (label_right - (lr.x + PAD_X)).max(0.0);
                    let title = section_title(section);
                    let mut header = String::with_capacity(title.len() + 12);
                    header.push_str(title);
                    header.push_str(" (");
                    push_usize(&mut header, count);
                    header.push(')');
                    let text = fit_transient(r, &header, avail);
                    if !text.is_empty() {
                        r.draw_transient_text(
                            &text,
                            FontRole::Ui,
                            PointDip {
                                x: lr.x + PAD_X,
                                y: ty,
                            },
                            theme.line_number,
                        );
                    }
                    if has_btn {
                        let glyph = match section {
                            ChangeSection::Staged => "−",
                            ChangeSection::Unstaged => "+",
                            ChangeSection::Conflict => unreachable!(),
                        };
                        if self.hover_row == Some(row_idx) {
                            r.fill_rect(btn_rect, theme.chrome_hover);
                        }
                        draw_centered_glyph(r, btn_rect, glyph, theme.chrome_fg);
                    }
                }
                ScRow::Entry(entry_idx) => {
                    let Some(entry) = self.entries.get(entry_idx) else {
                        continue;
                    };
                    let selected = self.selected_row == Some(row_idx);
                    let hovered = self.hover_row == Some(row_idx);
                    if selected {
                        r.fill_rect(
                            RectDip {
                                x: lr.x,
                                y,
                                w: row_w,
                                h: ROW_H,
                            },
                            theme.tree_selected_bg,
                        );
                        if focused && self.sub_focus == ScFocus::List {
                            r.fill_rect(
                                RectDip {
                                    x: lr.x,
                                    y,
                                    w: 2.0_f32.min(row_w),
                                    h: ROW_H,
                                },
                                theme.focus_border,
                            );
                        }
                    } else if hovered {
                        r.fill_rect(
                            RectDip {
                                x: lr.x,
                                y,
                                w: row_w,
                                h: ROW_H,
                            },
                            theme.chrome_hover,
                        );
                    }

                    // 右端 1 文字バッジ
                    let badge = entry.kind.badge();
                    let badge_color = kind_color(entry.kind, theme);
                    let badge_w = r.measure_text(badge, FontRole::Ui).w;
                    let badge_x = content_right - BADGE_PAD - badge_w;
                    let mut text_right = content_right - BADGE_PAD - BADGE_W - INLINE_BTN_GAP;

                    // 選択行またはホバー行のインラインボタン
                    if selected || hovered {
                        let btns = self.entry_inline_buttons(entry, y);
                        for &(kind, br) in &*btns {
                            text_right = text_right.min(br.x - INLINE_BTN_GAP);
                            draw_centered_glyph(r, br, kind.glyph(), theme.chrome_fg);
                        }
                    }

                    // ファイル名と任意の相対ディレクトリ
                    let name_x = lr.x + PAD_X + ENTRY_INDENT;
                    let name_avail = (text_right - name_x).max(0.0);
                    if name_avail > 0.0 {
                        let (name, dir) = split_display_path(entry);
                        let fitted_name = fit_transient(r, &name, name_avail);
                        if !fitted_name.is_empty() {
                            r.draw_transient_text(
                                &fitted_name,
                                FontRole::Ui,
                                PointDip { x: name_x, y: ty },
                                theme.chrome_fg,
                            );
                            if let Some(d) = dir {
                                let nw = r.measure_transient_text(&fitted_name, FontRole::Ui).w;
                                let dir_x = name_x + nw + DIR_GAP;
                                let dir_avail = text_right - dir_x;
                                if dir_avail >= DIR_MIN_W {
                                    let fitted_dir = fit_transient(r, &d, dir_avail);
                                    if !fitted_dir.is_empty() {
                                        r.draw_transient_text(
                                            &fitted_dir,
                                            FontRole::Ui,
                                            PointDip { x: dir_x, y: ty },
                                            theme.line_number,
                                        );
                                    }
                                }
                            }
                        }
                    }

                    if badge_x > name_x {
                        r.draw_text(
                            badge,
                            FontRole::Ui,
                            PointDip { x: badge_x, y: ty },
                            badge_color,
                        );
                    }
                }
            }
        }

        if bar {
            let t = self.track();
            r.fill_rect(t, theme.chrome_bg);
            r.fill_rect(self.thumb(), theme.line_number);
        }
    }
}

#[cfg(test)]
mod tests {
    use ulide_platform::fake::{DrawOp, FakeClipboard, RecordingRenderer};
    use ulide_platform::ui::{Clause, Composition, MonoShaper};

    use super::*;
    use crate::theme::{DARK, LIGHT};

    const PANEL: RectDip = RectDip {
        x: 0.0,
        y: 24.0,
        w: 260.0,
        h: 400.0,
    };

    fn entry(
        section: ChangeSection,
        kind: ChangeKind,
        ws_rel: &str,
        tracked_in_head: bool,
    ) -> ChangeEntry {
        ChangeEntry {
            section,
            kind,
            repo_rel: ws_rel.to_string(),
            ws_rel: ws_rel.to_string(),
            is_dir: false,
            tracked_in_head,
        }
    }

    fn key_ev(vk_code: u16, ctrl: bool, shift: bool, alt: bool, composing: bool) -> KeyEvent {
        KeyEvent {
            vk: vk_code,
            ctrl,
            shift,
            alt,
            repeat: false,
            composing,
        }
    }

    fn click(x: f32, y: f32) -> MouseEvent {
        MouseEvent {
            kind: MouseKind::Down,
            button: MouseButton::Left,
            pos: PointDip { x, y },
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn dblclick(x: f32, y: f32) -> MouseEvent {
        MouseEvent {
            kind: MouseKind::DoubleClick,
            button: MouseButton::Left,
            pos: PointDip { x, y },
            ctrl: false,
            shift: false,
            time_ms: 100,
        }
    }

    fn rclick(x: f32, y: f32) -> MouseEvent {
        MouseEvent {
            kind: MouseKind::Down,
            button: MouseButton::Right,
            pos: PointDip { x, y },
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn center(r: RectDip) -> (f32, f32) {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    fn drawn_texts(r: &RecordingRenderer) -> Vec<&str> {
        r.ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::DrawText { s, .. } => Some(s.as_str()),
                _ => None,
            })
            .collect()
    }

    // ---- セクション構築・件数・空状態 ----

    #[test]
    fn sections_counts_and_dual_mm_entry() {
        let mut v = SourceControlView::new();
        v.layout(PANEL);
        // あえて逆順で渡しても Conflict -> Staged -> Unstaged に並ぶ
        let entries = vec![
            entry(
                ChangeSection::Unstaged,
                ChangeKind::Modified,
                "src/a.rs",
                true,
            ),
            entry(
                ChangeSection::Unstaged,
                ChangeKind::Untracked,
                "new.txt",
                false,
            ),
            entry(
                ChangeSection::Staged,
                ChangeKind::Modified,
                "src/a.rs",
                true,
            ),
            entry(
                ChangeSection::Conflict,
                ChangeKind::Conflict,
                "conf.rs",
                true,
            ),
        ];
        v.set_status("main".into(), entries);

        assert_eq!(v.empty_state(), ScEmptyState::Active);
        assert_eq!(v.counts(), (1, 2, 1)); // (staged, unstaged, conflict)
        assert_eq!(v.rows.len(), 3 + 4);
        assert_eq!(
            v.rows[0],
            ScRow::Section {
                section: ChangeSection::Conflict,
                count: 1
            }
        );
        assert_eq!(
            v.rows[2],
            ScRow::Section {
                section: ChangeSection::Staged,
                count: 1
            }
        );
        assert_eq!(
            v.rows[4],
            ScRow::Section {
                section: ChangeSection::Unstaged,
                count: 2
            }
        );
        // 最初の変更行（Conflict）が選択されている
        let (_, sel) = v.selected_entry().expect("first entry selected");
        assert_eq!(sel.ws_rel, "conf.rs");
        assert_eq!(sel.section, ChangeSection::Conflict);

        // 選択維持：Unstaged の src/a.rs を選んだ状態で更新しても同じセクションの選択を保つ
        v.selected_row = Some(5);
        assert_eq!(
            v.selected_entry().unwrap().1.section,
            ChangeSection::Unstaged
        );
        let next = vec![
            entry(
                ChangeSection::Staged,
                ChangeKind::Modified,
                "src/a.rs",
                true,
            ),
            entry(
                ChangeSection::Unstaged,
                ChangeKind::Modified,
                "src/a.rs",
                true,
            ),
        ];
        v.set_status("main".into(), next);
        let (_, kept) = v.selected_entry().unwrap();
        assert_eq!(kept.section, ChangeSection::Unstaged);
        assert_eq!(kept.ws_rel, "src/a.rs");
    }

    #[test]
    fn empty_states_and_clean_repo_guidance() {
        let mut v = SourceControlView::new();
        v.layout(PANEL);

        for (state, want) in [
            (ScEmptyState::NoWorkspace, messages::SC_EMPTY_NO_WS),
            (ScEmptyState::NotARepo, messages::SC_EMPTY_NOT_REPO),
            (ScEmptyState::NotInstalled, messages::SC_EMPTY_NOT_INSTALLED),
            (ScEmptyState::Disabled, messages::SC_EMPTY_DISABLED),
        ] {
            v.set_empty_state(state);
            let mut r = RecordingRenderer::new();
            v.paint(&mut r, &MonoShaper, &LIGHT, true);
            let texts = drawn_texts(&r);
            assert!(texts.contains(&want), "{state:?}: {texts:?}");
            assert!(!texts.contains(&messages::SC_COMMIT_BTN));
        }

        // Active かつ変更 0 件
        v.set_status("main".into(), Vec::new());
        let mut r = RecordingRenderer::new();
        v.paint(&mut r, &MonoShaper, &DARK, true);
        let texts = drawn_texts(&r);
        assert!(texts.contains(&messages::SC_EMPTY_CLEAN), "{texts:?}");
        assert!(texts.contains(&messages::SC_COMMIT_BTN), "{texts:?}");
    }

    // ---- キーボード・IME ----

    #[test]
    fn keyboard_navigation_skips_sections_and_emits_actions() {
        let mut v = SourceControlView::new();
        v.layout(PANEL);
        let clip = FakeClipboard::default();
        v.set_status(
            "main".into(),
            vec![
                entry(ChangeSection::Conflict, ChangeKind::Conflict, "c.rs", true),
                entry(ChangeSection::Staged, ChangeKind::Added, "s.rs", false),
                entry(ChangeSection::Unstaged, ChangeKind::Modified, "m.rs", true),
                entry(
                    ChangeSection::Unstaged,
                    ChangeKind::Untracked,
                    "u.txt",
                    false,
                ),
                entry(ChangeSection::Unstaged, ChangeKind::Deleted, "d.rs", true),
            ],
        );

        // 初期選択は Conflict (c.rs)
        assert_eq!(v.selected_entry().unwrap().1.ws_rel, "c.rs");
        // Conflict で Enter → OpenFile、Space → StageFile
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, false, false, false, false), &clip),
            Some(ScAction::OpenFile("c.rs".into()))
        );
        assert_eq!(
            v.on_key(&key_ev(vk::SPACE, false, false, false, false), &clip),
            Some(ScAction::StageFile("c.rs".into()))
        );

        // Down で Staged セクション見出しを飛ばして s.rs へ
        assert_eq!(
            v.on_key(&key_ev(vk::DOWN, false, false, false, false), &clip),
            None
        );
        assert_eq!(v.selected_entry().unwrap().1.ws_rel, "s.rs");
        // Staged で Enter → OpenDiff(Staged)、Space → UnstageFile
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, false, false, false, false), &clip),
            Some(ScAction::OpenDiff {
                repo_rel: "s.rs".into(),
                ws_rel: "s.rs".into(),
                scope: DiffScope::Staged,
            })
        );
        assert_eq!(
            v.on_key(&key_ev(vk::SPACE, false, false, false, false), &clip),
            Some(ScAction::UnstageFile("s.rs".into()))
        );
        // Staged で Delete → DiscardFile(section: Staged) を返して controller が I-410 判定可能
        assert_eq!(
            v.on_key(&key_ev(vk::DELETE, false, false, false, false), &clip),
            Some(ScAction::DiscardFile {
                ws_rel: "s.rs".into(),
                section: ChangeSection::Staged,
            })
        );

        // Down で Unstaged セクション見出しを飛ばして m.rs へ
        v.on_key(&key_ev(vk::DOWN, false, false, false, false), &clip);
        assert_eq!(v.selected_entry().unwrap().1.ws_rel, "m.rs");
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, false, false, false, false), &clip),
            Some(ScAction::OpenDiff {
                repo_rel: "m.rs".into(),
                ws_rel: "m.rs".into(),
                scope: DiffScope::Unstaged,
            })
        );
        assert_eq!(
            v.on_key(&key_ev(key::O, false, false, false, false), &clip),
            Some(ScAction::OpenFile("m.rs".into()))
        );
        assert_eq!(
            v.on_key(&key_ev(vk::DELETE, false, false, false, false), &clip),
            Some(ScAction::DiscardFile {
                ws_rel: "m.rs".into(),
                section: ChangeSection::Unstaged,
            })
        );

        // Down で u.txt (Untracked) → Enter で OpenFile
        v.on_key(&key_ev(vk::DOWN, false, false, false, false), &clip);
        assert_eq!(v.selected_entry().unwrap().1.ws_rel, "u.txt");
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, false, false, false, false), &clip),
            Some(ScAction::OpenFile("u.txt".into()))
        );

        // End で d.rs (Deleted) → 'O' は開けない（None）
        v.on_key(&key_ev(key::END, false, false, false, false), &clip);
        assert_eq!(v.selected_entry().unwrap().1.ws_rel, "d.rs");
        assert_eq!(
            v.on_key(&key_ev(key::O, false, false, false, false), &clip),
            None
        );

        // Home で先頭 c.rs へ戻る
        v.on_key(&key_ev(key::HOME, false, false, false, false), &clip);
        assert_eq!(v.selected_entry().unwrap().1.ws_rel, "c.rs");

        // Shift+F10 で ContextMenu
        let ctx = v.on_key(&key_ev(vk::F10, false, true, false, false), &clip);
        assert!(matches!(
            ctx,
            Some(ScAction::ContextMenu { entry_idx: 0, .. })
        ));

        // Esc で FocusEditor
        assert_eq!(
            v.on_key(&key_ev(vk::ESCAPE, false, false, false, false), &clip),
            Some(ScAction::FocusEditor)
        );
    }

    #[test]
    fn tab_commit_input_ctrl_enter_and_ime_protection() {
        let mut v = SourceControlView::new();
        v.layout(PANEL);
        let clip = FakeClipboard::default();
        v.set_status(
            "main".into(),
            vec![entry(
                ChangeSection::Staged,
                ChangeKind::Modified,
                "a.rs",
                true,
            )],
        );
        assert_eq!(v.sub_focus(), ScFocus::List);

        // List フォーカス時は on_char 無視
        assert!(!v.on_char("x"));
        assert_eq!(v.commit_text(), "");

        // Tab で CommitInput へ切替
        assert_eq!(
            v.on_key(&key_ev(vk::TAB, false, false, false, false), &clip),
            None
        );
        assert_eq!(v.sub_focus(), ScFocus::CommitInput);
        assert!(v.on_char("feat: test"));
        assert_eq!(v.commit_text(), "feat: test");
        assert_eq!(v.commit_chars(), 10);

        // 単独 Enter はコミットしない
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, false, false, false, false), &clip),
            None
        );

        // IME 変換中は Ctrl+Enter / Tab / Esc を奪わない
        assert!(v.on_ime(&ImeEvent::Composition(Composition {
            text: "にほん".into(),
            clauses: vec![Clause {
                range: 0.."にほん".len(),
                target: true,
            }],
            cursor: "にほん".len(),
        })));
        assert!(v.is_composing());
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, true, false, false, true), &clip),
            None
        );
        assert_eq!(
            v.on_key(&key_ev(vk::TAB, false, false, false, false), &clip),
            None
        );
        assert_eq!(v.sub_focus(), ScFocus::CommitInput);
        assert_eq!(
            v.on_key(&key_ev(vk::ESCAPE, false, false, false, false), &clip),
            None
        );

        // IME 確定
        assert!(v.on_ime(&ImeEvent::Commit("日本".into())));
        assert!(!v.is_composing());
        assert_eq!(v.commit_text(), "feat: test日本");

        // IME 矩形が取れる
        let mut r = RecordingRenderer::new();
        v.paint(&mut r, &MonoShaper, &LIGHT, true);
        assert!(v.ime_caret_rect().is_some());
        assert!(v.ime_char_rect(0).is_some());

        // Ctrl+Enter で Commit 発行
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, true, false, false, false), &clip),
            Some(ScAction::Commit("feat: test日本".into()))
        );

        // clear_commit_input と reset_for_workspace
        v.clear_commit_input();
        assert_eq!(v.commit_text(), "");
        assert_eq!(v.commit_chars(), 0);
        v.set_busy(true);
        assert!(v.is_busy());
        v.reset_for_workspace();
        assert!(!v.is_busy());
        assert_eq!(v.empty_state(), ScEmptyState::NoWorkspace);
        assert_eq!(v.counts(), (0, 0, 0));
    }

    // ---- マウス操作 ----

    #[test]
    fn mouse_header_commit_sections_inline_dblclick_context_and_wheel() {
        let mut v = SourceControlView::new();
        v.layout(PANEL);
        v.set_status(
            "feat/sc".into(),
            vec![
                entry(ChangeSection::Staged, ChangeKind::Modified, "s.rs", true),
                entry(ChangeSection::Unstaged, ChangeKind::Modified, "m.rs", true),
                entry(
                    ChangeSection::Unstaged,
                    ChangeKind::Untracked,
                    "u.txt",
                    false,
                ),
            ],
        );

        // ヘッダーボタン
        let (bx, by) = center(v.branch_btn_rect());
        assert_eq!(
            v.on_mouse(&click(bx, by), &MonoShaper),
            Some(ScAction::SwitchBranch)
        );
        let (rx, ry) = center(v.refresh_btn_rect());
        assert_eq!(
            v.on_mouse(&click(rx, ry), &MonoShaper),
            Some(ScAction::Refresh)
        );
        let (ex, ey) = center(v.explorer_btn_rect());
        assert_eq!(
            v.on_mouse(&click(ex, ey), &MonoShaper),
            Some(ScAction::SwitchToExplorer)
        );

        // コミット入力欄クリック → IBeam カーソル & CommitInput フォーカス
        let ir = v.commit_input_rect().unwrap();
        let (ix, iy) = center(ir);
        assert_eq!(
            v.cursor_at(PointDip { x: ix, y: iy }),
            Some(CursorShape::IBeam)
        );
        assert_eq!(
            v.cursor_at(PointDip { x: ex, y: ey }),
            Some(CursorShape::Arrow)
        );
        assert_eq!(v.cursor_at(PointDip { x: 500.0, y: 500.0 }), None);
        assert_eq!(v.on_mouse(&click(ix, iy), &MonoShaper), None);
        assert_eq!(v.sub_focus(), ScFocus::CommitInput);
        v.on_char("msg");

        // コミットボタン
        let (cx, cy) = center(v.commit_btn_rect().unwrap());
        assert_eq!(
            v.on_mouse(&click(cx, cy), &MonoShaper),
            Some(ScAction::Commit("msg".into()))
        );

        // セクション一括ボタン：row 0 = Staged section (-), row 2 = Unstaged section (+)
        let y_staged_sec = v.row_y(0);
        let (sx, sy) = center(v.section_btn_rect(y_staged_sec));
        assert_eq!(
            v.on_mouse(&click(sx, sy), &MonoShaper),
            Some(ScAction::UnstageAll)
        );
        let y_unstaged_sec = v.row_y(2);
        let (ux, uy) = center(v.section_btn_rect(y_unstaged_sec));
        assert_eq!(
            v.on_mouse(&click(ux, uy), &MonoShaper),
            Some(ScAction::StageAll)
        );

        // 行のインラインボタン：row 1 = s.rs (Staged -> -), row 3 = m.rs (Unstaged tracked -> +, ↺)
        let y_s = v.row_y(1);
        let s_btns = v.entry_inline_buttons(&v.entries[0], y_s);
        assert_eq!(s_btns.len(), 1);
        let (sbx, sby) = center(s_btns[0].1);
        assert_eq!(
            v.on_mouse(&click(sbx, sby), &MonoShaper),
            Some(ScAction::UnstageFile("s.rs".into()))
        );

        let y_m = v.row_y(3);
        let m_btns = v.entry_inline_buttons(&v.entries[1], y_m);
        assert_eq!(m_btns.len(), 2);
        let (mb0x, mb0y) = center(m_btns[0].1);
        assert_eq!(
            v.on_mouse(&click(mb0x, mb0y), &MonoShaper),
            Some(ScAction::StageFile("m.rs".into()))
        );
        let (mb1x, mb1y) = center(m_btns[1].1);
        assert_eq!(
            v.on_mouse(&click(mb1x, mb1y), &MonoShaper),
            Some(ScAction::DiscardFile {
                ws_rel: "m.rs".into(),
                section: ChangeSection::Unstaged,
            })
        );

        // ダブルクリックで差分を開く
        assert_eq!(
            v.on_mouse(&dblclick(20.0, y_m + 10.0), &MonoShaper),
            Some(ScAction::OpenDiff {
                repo_rel: "m.rs".into(),
                ws_rel: "m.rs".into(),
                scope: DiffScope::Unstaged,
            })
        );

        // 右クリックでコンテキストメニュー
        assert_eq!(
            v.on_mouse(&rclick(20.0, y_m + 10.0), &MonoShaper),
            Some(ScAction::ContextMenu {
                pos: PointDip {
                    x: 20.0,
                    y: y_m + 10.0,
                },
                entry_idx: 1,
            })
        );

        // 大量エントリでホイールスクロール（1 ノッチ = 3 行）
        let many: Vec<ChangeEntry> = (0..50)
            .map(|i| {
                entry(
                    ChangeSection::Unstaged,
                    ChangeKind::Modified,
                    &format!("f{i:02}.rs"),
                    true,
                )
            })
            .collect();
        v.set_status("main".into(), many);
        let lr = v.list_rect();
        let wheel = MouseEvent {
            kind: MouseKind::Wheel {
                delta: -120,
                horizontal: false,
            },
            button: MouseButton::Middle,
            pos: PointDip {
                x: lr.x + 10.0,
                y: lr.y + 10.0,
            },
            ctrl: false,
            shift: false,
            time_ms: 0,
        };
        v.on_mouse(&wheel, &MonoShaper);
        assert_eq!(v.scroll_top, 3);
    }

    // ---- 描画：仮想化・transient テキスト・制御文字サニタイズ ----

    #[test]
    fn paint_uses_transient_for_dynamic_labels_and_virtualizes_rows() {
        let mut v = SourceControlView::new();
        // Active 時の list_rect の高さ = 200 - 24 - 60 = 116 DIP -> 可視行 = floor(116 / 22) = 5 行
        v.layout(RectDip {
            x: 0.0,
            y: 0.0,
            w: 260.0,
            h: 200.0,
        });

        let mut entries = vec![entry(
            ChangeSection::Staged,
            ChangeKind::Added,
            "staged_0.rs",
            false,
        )];
        for i in 0..40 {
            entries.push(entry(
                ChangeSection::Unstaged,
                ChangeKind::Modified,
                &format!("dir/file_{i:02}.rs"),
                true,
            ));
        }
        v.set_status("feat/\u{202E}branch".into(), entries);
        assert_eq!(v.visible_rows(), 5);

        let mut r = RecordingRenderer::new();
        v.paint(&mut r, &MonoShaper, &LIGHT, true);

        // 動的ラベル（ブランチ名・コミットボタン・セクション件数・プレースホルダ）は transient 経由
        assert!(
            r.transient
                .iter()
                .any(|s| s.contains(r"\u{202E}") && !s.contains('\u{202E}')),
            "branch must be sanitized & transient: {:?}",
            r.transient
        );
        assert!(
            r.transient.iter().any(|s| s == "コミット (1)"),
            "commit button count must be transient: {:?}",
            r.transient
        );
        assert!(
            r.transient.iter().any(|s| s == "ステージ済みの変更 (1)"),
            "staged section header must be transient: {:?}",
            r.transient
        );
        assert!(
            r.transient.iter().any(|s| s == "変更 (40)"),
            "unstaged section header must be transient: {:?}",
            r.transient
        );
        assert!(
            r.transient
                .iter()
                .any(|s| s.starts_with("コミットメッセージ")),
            "placeholder must be transient: {:?}",
            r.transient
        );

        // 仮想化：可視 5 行（Staged見出し, staged_0.rs, Unstaged見出し, file_00.rs, file_01.rs）のみ描画
        let texts = drawn_texts(&r);
        assert!(texts.contains(&"staged_0.rs"), "{texts:?}");
        assert!(texts.contains(&"file_00.rs"), "{texts:?}");
        assert!(texts.contains(&"file_01.rs"), "{texts:?}");
        assert!(
            !texts.contains(&"file_02.rs") && !texts.contains(&"file_39.rs"),
            "off-screen rows must NOT be painted: {texts:?}"
        );
    }

    #[test]
    fn untracked_dir_display_and_page_navigation_and_scrollbar() {
        let mut v = SourceControlView::new();
        v.layout(RectDip {
            x: 0.0,
            y: 0.0,
            w: 260.0,
            h: 200.0,
        });
        let clip = FakeClipboard::default();

        let mut entries = vec![ChangeEntry {
            section: ChangeSection::Unstaged,
            kind: ChangeKind::Untracked,
            repo_rel: "new_dir/".into(),
            ws_rel: "new_dir/".into(),
            is_dir: true,
            tracked_in_head: false,
        }];
        for i in 0..20 {
            entries.push(entry(
                ChangeSection::Unstaged,
                ChangeKind::Modified,
                &format!("f{i:02}.rs"),
                true,
            ));
        }
        v.set_status("main".into(), entries);

        // is_dir の行は Enter / O で開かず、描画時に末尾 `/` が付く
        assert_eq!(
            v.on_key(&key_ev(vk::RETURN, false, false, false, false), &clip),
            None
        );
        assert_eq!(
            v.on_key(&key_ev(key::O, false, false, false, false), &clip),
            None
        );
        let mut r = RecordingRenderer::new();
        v.paint(&mut r, &MonoShaper, &LIGHT, true);
        let texts = drawn_texts(&r);
        assert!(texts.contains(&"new_dir/"), "{texts:?}");

        // PageDown / PageUp / VK_APPS
        v.on_key(&key_ev(vk::NEXT, false, false, false, false), &clip);
        assert!(v.selected_row.unwrap() > 1);
        let ctx = v.on_key(&key_ev(key::APPS, false, false, false, false), &clip);
        assert!(matches!(ctx, Some(ScAction::ContextMenu { .. })));
        v.on_key(&key_ev(vk::PRIOR, false, false, false, false), &clip);
        assert_eq!(v.selected_row, Some(1));

        // スクロールバーの溝クリック（ページ送り）とつまみドラッグ
        assert!(v.has_bar());
        let track = v.track();
        let thumb = v.thumb();
        v.on_mouse(&click(track.x + 2.0, track.bottom() - 4.0), &MonoShaper);
        assert!(v.scroll_top > 0);
        let thumb2 = v.thumb();
        v.on_mouse(&click(thumb2.x + 2.0, thumb2.y + 2.0), &MonoShaper);
        assert!(v.scroll_drag.is_some());
        v.on_mouse(
            &MouseEvent {
                kind: MouseKind::Move,
                button: MouseButton::Left,
                pos: PointDip {
                    x: thumb.x + 2.0,
                    y: track.y + 2.0,
                },
                ctrl: false,
                shift: false,
                time_ms: 10,
            },
            &MonoShaper,
        );
        assert_eq!(v.scroll_top, 0);
        v.capture_lost();
        assert!(v.scroll_drag.is_none());
    }

    // ---- ヘッダー同期ボタン（Pull / Push）----

    #[test]
    fn header_pull_push_buttons_active_layout_paint_hover_busy_and_click() {
        let mut v = SourceControlView::new();
        v.layout(PANEL);
        v.set_status("feature/very-long-branch-name".into(), Vec::new());

        // 右端ボタン配置：Branch < Pull < Push < Refresh < Explorer（重なりなし）
        let br = v.branch_btn_rect();
        let pull_r = v.pull_btn_rect();
        let push_r = v.push_btn_rect();
        let ref_r = v.refresh_btn_rect();
        let exp_r = v.explorer_btn_rect();
        assert!(br.right() <= pull_r.x);
        assert!(pull_r.right() <= push_r.x);
        assert!(push_r.right() <= ref_r.x);
        assert!(ref_r.right() <= exp_r.x);

        // 通常状態での描画：↓ と ↑ が chrome_fg で描画される
        let mut r = RecordingRenderer::new();
        v.paint(&mut r, &MonoShaper, &LIGHT, true);
        let texts = drawn_texts(&r);
        assert!(texts.contains(&"↓"), "{texts:?}");
        assert!(texts.contains(&"↑"), "{texts:?}");
        assert!(r.ops.iter().any(|op| matches!(
            op,
            DrawOp::DrawText { s, c, .. } if s == "↓" && *c == LIGHT.chrome_fg
        )));
        assert!(r.ops.iter().any(|op| matches!(
            op,
            DrawOp::DrawText { s, c, .. } if s == "↑" && *c == LIGHT.chrome_fg
        )));

        // ホバー＆カーソル形状
        let (pull_x, pull_y) = center(pull_r);
        let (push_x, push_y) = center(push_r);
        assert_eq!(
            v.cursor_at(PointDip {
                x: pull_x,
                y: pull_y
            }),
            Some(CursorShape::Arrow)
        );
        assert_eq!(
            v.cursor_at(PointDip {
                x: push_x,
                y: push_y
            }),
            Some(CursorShape::Arrow)
        );
        v.on_mouse(
            &MouseEvent {
                kind: MouseKind::Move,
                button: MouseButton::Left,
                pos: PointDip {
                    x: pull_x,
                    y: pull_y,
                },
                ctrl: false,
                shift: false,
                time_ms: 0,
            },
            &MonoShaper,
        );
        assert_eq!(v.hover_header, Some(HeaderPart::Pull));
        let mut r_hover = RecordingRenderer::new();
        v.paint(&mut r_hover, &MonoShaper, &LIGHT, true);
        assert!(r_hover.ops.iter().any(|op| matches!(
            op,
            DrawOp::FillRect { r, c } if *r == pull_r && *c == LIGHT.chrome_hover
        )));

        v.on_mouse(
            &MouseEvent {
                kind: MouseKind::Move,
                button: MouseButton::Left,
                pos: PointDip {
                    x: push_x,
                    y: push_y,
                },
                ctrl: false,
                shift: false,
                time_ms: 1,
            },
            &MonoShaper,
        );
        assert_eq!(v.hover_header, Some(HeaderPart::Push));

        // クリックで Pull / Push アクション発行
        assert_eq!(
            v.on_mouse(&click(pull_x, pull_y), &MonoShaper),
            Some(ScAction::Pull)
        );
        assert_eq!(
            v.on_mouse(&click(push_x, push_y), &MonoShaper),
            Some(ScAction::Push)
        );

        // busy 中：line_number でミュート描画し、ホバー背景は塗らない。クリック時は app 側 I-421 用にアクション発行
        v.set_busy(true);
        let mut r_busy = RecordingRenderer::new();
        v.paint(&mut r_busy, &MonoShaper, &LIGHT, true);
        assert!(r_busy.ops.iter().any(|op| matches!(
            op,
            DrawOp::DrawText { s, c, .. } if s == "↓" && *c == LIGHT.line_number
        )));
        assert!(r_busy.ops.iter().any(|op| matches!(
            op,
            DrawOp::DrawText { s, c, .. } if s == "↑" && *c == LIGHT.line_number
        )));
        assert!(!r_busy.ops.iter().any(|op| matches!(
            op,
            DrawOp::FillRect { r, c } if *r == push_r && *c == LIGHT.chrome_hover
        )));
        assert_eq!(
            v.on_mouse(&click(pull_x, pull_y), &MonoShaper),
            Some(ScAction::Pull)
        );
        assert_eq!(
            v.on_mouse(&click(push_x, push_y), &MonoShaper),
            Some(ScAction::Push)
        );
    }

    #[test]
    fn header_pull_push_buttons_hidden_and_inactive_outside_active_state() {
        let mut v = SourceControlView::new();
        v.layout(PANEL);
        v.set_status("main".into(), Vec::new());
        let active_branch_w = v.branch_btn_rect().w;
        let pull_center = center(v.pull_btn_rect());
        let push_center = center(v.push_btn_rect());

        for state in [
            ScEmptyState::NoWorkspace,
            ScEmptyState::NotARepo,
            ScEmptyState::NotInstalled,
            ScEmptyState::Disabled,
        ] {
            v.set_empty_state(state);

            // 非 Active ではブランチ領域が Refresh の左まで広がる
            let br = v.branch_btn_rect();
            assert!(br.w > active_branch_w, "{state:?}");
            assert!(br.right() <= v.refresh_btn_rect().x, "{state:?}");

            // ↓ / ↑ は描画されない
            let mut r = RecordingRenderer::new();
            v.paint(&mut r, &MonoShaper, &LIGHT, true);
            let texts = drawn_texts(&r);
            assert!(!texts.contains(&"↓"), "{state:?}: {texts:?}");
            assert!(!texts.contains(&"↑"), "{state:?}: {texts:?}");

            // ホバー・クリックしても Pull / Push に反応しない
            for (x, y) in [pull_center, push_center] {
                v.on_mouse(
                    &MouseEvent {
                        kind: MouseKind::Move,
                        button: MouseButton::Left,
                        pos: PointDip { x, y },
                        ctrl: false,
                        shift: false,
                        time_ms: 0,
                    },
                    &MonoShaper,
                );
                assert_eq!(v.hover_header, None, "{state:?}");
                assert_eq!(v.on_mouse(&click(x, y), &MonoShaper), None, "{state:?}");
            }
        }
    }
}
