//! ファイルツリーの表示（M-031、R-08）。
//!
//! モデルは core の [`Tree`]。ここは「展開済みを深さ優先で平らにした表示行」（`rows`）・選択・スクロール・
//! 縦スクロールバー・ルート行のツールチップだけを持つ。表示行はツリーが変わったとき（展開・折りたたみ・
//! 読み込み結果）だけ作り直し、描画は見えている行だけ（行のレイアウトのキャッシュは使わない）。タイマーは使わない。
//! 選択とスクロールはこの中で完結させ、アプリへは [`TreeAction`] だけを返す（A-016）。

use std::borrow::Cow;

use ulide_core::git::{DirStatus, FileStatus, RepoStatus};
use ulide_core::search::fold;
use ulide_core::workspace::{DirState, NodeId, NodeKind, ROOT, Tree, escape_display};
use ulide_platform::ui::{
    Color, FontRole, ImeEvent, KeyEvent, MonoShaper, MouseButton, MouseEvent, MouseKind,
    NameEditProbe, NoClipboard, PointDip, RectDip, Renderer, TextShaper, TreeProbe, TreeRowProbe,
    Window, layout_owner,
};

use crate::command::TreeSel;
use crate::editor_view::{BAR_W, THUMB_MIN};
use crate::messages;
use crate::overlays::text_input::{TextInput, TextInputResult};
use crate::theme::Theme;

/// 行の高さ（DIP：M-50）。
pub const ROW_H: f32 = 22.0;
/// 1 段の字下げ（DIP）。
pub const INDENT: f32 = 16.0;
/// 左の余白。展開記号の箱の x は `rect.x + PAD_X + depth * INDENT`。
pub const PAD_X: f32 = 4.0;
/// 展開記号（▸／▾）の箱の幅。名前の x は箱の x + `EXPANDER_W`。
pub const EXPANDER_W: f32 = 16.0;

/// 案内文（ワークスペースなし）の余白（シェルの `TEXT_PAD` と同じ）。
const HINT_PAD: f32 = 8.0;
/// 展開記号を箱の中で右へずらす量。
const GLYPH_DX: f32 = 4.0;
const GLYPH_COLLAPSED: &str = "▸";
const GLYPH_EXPANDED: &str = "▾";
/// 1 文字の幅の上限の見積もり（DIP）。これで収まる名前は測らずに描く。
const MAX_CHAR_W: f32 = 14.0;
/// ツールチップの余白（タブバーのツールチップと同じ値）。
const TIP_PAD_X: f32 = 6.0;
const TIP_PAD_Y: f32 = 3.0;
const TIP_GAP: f32 = 2.0;
const TIP_MAX_W: f32 = 600.0;
/// 表示するまでの無効化用の矩形の高さ（実際の高さより大きく見積もる）。
const TIP_EST_H: f32 = 32.0;
/// Git 状態バッジの左右の余白（DIP：contracts/ui-app.md §3.2）。
const BADGE_PAD: f32 = 4.0;

/// 読み込み中の疑似行（`node` は読み込み中のフォルダ、字下げは子の位置）。
const F_LOADING: u16 = 1;
/// 新規の名前入力の仮の行（`node` は作成先のフォルダ、字下げは子の位置：単位 #9、R-09）。
const F_EDIT: u16 = 2;
/// 名前の長さの上限（文字数：A-005）。
const NAME_MAX_CHARS: usize = 255;

/// 仮想キーコード。
mod key {
    pub const RETURN: u16 = 0x0D;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const APPS: u16 = 0x5D;
    pub const F10: u16 = 0x79;
}

/// ツリーの入力の結果としてアプリが行う操作（A-016、R-08）。
#[derive(Clone, Debug, PartialEq)]
pub enum TreeAction {
    /// フォルダを展開する（未読み込みなら読み込みも）。
    Expand(NodeId),
    /// フォルダを折りたたむ。
    Collapse(NodeId),
    /// ファイルを開く。
    Open(NodeId),
    /// 「フォルダを開く」ダイアログ（ワークスペースなしのときのクリック）。
    OpenFolderDialog,
    /// 名前入力の確定（Enter・フォーカス喪失）。入力は結果が来るまで出したまま（`end_edit` はアプリ：R-09）。
    CommitName { target: EditTarget, name: String },
    /// 名前入力の取り消し（Esc・空／未変更のままフォーカス喪失）。仮の行は外し済み。
    CancelName,
    /// コンテキストメニューを出す位置（クライアント座標：R-10）。
    ContextMenu(PointDip),
}

/// 名前入力の対象（単位 #9、data-model §3.1）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTarget {
    /// `parent` の下に新しいファイル。
    NewFile { parent: NodeId },
    /// `parent` の下に新しいフォルダ。
    NewFolder { parent: NodeId },
    /// `node` の名前変更。
    Rename { node: NodeId },
}

impl EditTarget {
    fn probe_kind(self) -> &'static str {
        match self {
            Self::NewFile { .. } => "new_file",
            Self::NewFolder { .. } => "new_folder",
            Self::Rename { .. } => "rename",
        }
    }

    /// ツリーを作り直した後の番号に付け替える（落ちた項目は None）。
    fn remapped(self, remap: &[u32]) -> Option<Self> {
        let map = |n: NodeId| remap.get(n as usize).copied().filter(|&m| m != u32::MAX);
        Some(match self {
            Self::NewFile { parent } => Self::NewFile {
                parent: map(parent)?,
            },
            Self::NewFolder { parent } => Self::NewFolder {
                parent: map(parent)?,
            },
            Self::Rename { node } => Self::Rename { node: map(node)? },
        })
    }
}

/// 名前入力の状態（R-09）。
struct NameEdit {
    target: EditTarget,
    input: TextInput,
    /// 名前変更の元の名前（未変更の判定用。新規は空）
    orig: String,
}

/// ツリーへの入力の処理結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeInput {
    /// ツリーが処理した（呼び出し側は他へ渡さない）。
    pub handled: bool,
    /// アプリが行う操作。
    pub action: Option<TreeAction>,
}

impl TreeInput {
    fn handled(action: Option<TreeAction>) -> Self {
        Self {
            handled: true,
            action,
        }
    }
}

/// 表示行 1 つ（8 バイト：R-08）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowRef {
    node: u32,
    depth: u16,
    flags: u16,
}

impl RowRef {
    fn is_loading(self) -> bool {
        self.flags & F_LOADING != 0
    }

    fn is_edit(self) -> bool {
        self.flags & F_EDIT != 0
    }

    /// 項目の行ではない行（読み込み中・仮の名前入力）。選択・移動の対象にしない。
    fn is_virtual(self) -> bool {
        self.flags & (F_LOADING | F_EDIT) != 0
    }
}

/// ファイルツリーのビュー（M-031、R-08）。
pub struct TreeView {
    rows: Vec<RowRef>,
    root_missing: bool,
    scroll_top: usize,
    selected: Option<NodeId>,
    /// つまみをつかんだ位置（つまみの上端からの距離）
    drag: Option<f32>,
    rect: RectDip,
    /// ポインタがルート行の上にある（`track_mouse` の要求を 1 回にするため）
    hover_root: bool,
    /// ツールチップを出している（矩形は最後に描いたもの。無効化に使う）
    tip: Option<RectDip>,
    /// ホイールの端数（1 ノッチ＝120）
    wheel_rem: i32,
    /// 名前入力（単位 #9、R-09）
    editing: Option<NameEdit>,
    /// 測定用：名前入力中でないときの操作の状態（`"none"|"confirm"|"running"`。アプリが `set_op` で決める）
    op: &'static str,
}

impl Default for TreeView {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            root_missing: false,
            scroll_top: 0,
            selected: None,
            drag: None,
            rect: RectDip {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            hover_root: false,
            tip: None,
            wheel_rem: 0,
            editing: None,
            op: "none",
        }
    }
}

/// `root` を先頭に、展開済みのフォルダの子を深さ優先で `out` に足す。読み込み中で子がまだ無いフォルダには
/// 疑似行を 1 つ足す。
fn flatten(tree: &Tree, id: NodeId, depth: u16, out: &mut Vec<RowRef>) {
    out.push(RowRef {
        node: id,
        depth,
        flags: 0,
    });
    if tree.kind(id) == NodeKind::File || !tree.is_expanded(id) {
        return;
    }
    let kids = tree.children(id);
    let child_depth = depth.saturating_add(1);
    if kids.is_empty() {
        if tree.state(id) == DirState::Loading {
            out.push(RowRef {
                node: id,
                depth: child_depth,
                flags: F_LOADING,
            });
        }
        return;
    }
    for &c in kids {
        flatten(tree, c, child_depth, out);
    }
}

/// 収まる幅 `max_w` に合わせて、末尾を「…」で切った文字列。
fn fit<'a>(r: &mut dyn Renderer, s: &'a str, max_w: f32) -> Cow<'a, str> {
    fit_with(s, max_w, |text| r.measure_text(text, FontRole::Ui).w)
}

fn fit_with(s: &str, max_w: f32, mut width: impl FnMut(&str) -> f32) -> Cow<'_, str> {
    if s.is_empty() || s.chars().count() as f32 * MAX_CHAR_W <= max_w || width(s) <= max_w {
        return Cow::Borrowed(s);
    }
    let cuts: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    // 収まる最大の文字数を二分探索（0 文字なら「…」だけ）
    let (mut lo, mut hi) = (0usize, cuts.len().saturating_sub(1));
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cand = format!("{}…", &s[..cuts[mid]]);
        if width(&cand) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Cow::Owned(format!("{}…", &s[..cuts[lo]]))
}

/// 1 行の Git 装飾（文字色・右端バッジ・無視フラグ：contracts/ui-app.md §3.2）。
fn git_row_style(
    tree: &Tree,
    id: NodeId,
    kind: NodeKind,
    theme: &Theme,
    git: Option<&RepoStatus>,
) -> (Color, Option<&'static str>, bool) {
    let Some(status) = git else {
        return (theme.chrome_fg, None, false);
    };
    if id == ROOT {
        return (theme.chrome_fg, None, false);
    }
    let ws_rel = tree.rel_dir_of(id);
    if kind == NodeKind::File {
        match status.file_status(&ws_rel) {
            Some(FileStatus::Conflict) => (theme.git_deleted, Some("C"), false),
            Some(FileStatus::Modified) => (theme.git_modified, Some("M"), false),
            Some(FileStatus::Added) => (theme.git_added, Some("A"), false),
            Some(FileStatus::Renamed) => (theme.git_modified, Some("R"), false),
            Some(FileStatus::Untracked) => (theme.git_added, Some("U"), false),
            Some(FileStatus::Ignored) => (theme.git_ignored, None, true),
            None => (theme.chrome_fg, None, false),
        }
    } else {
        match status.dir_status(&ws_rel) {
            Some(DirStatus::Conflict) => (theme.git_deleted, Some("C"), false),
            Some(DirStatus::Changed) => (theme.git_modified, Some("●"), false),
            Some(DirStatus::Untracked) => (theme.git_added, Some("U"), false),
            Some(DirStatus::Ignored) => (theme.git_ignored, None, true),
            None => (theme.chrome_fg, None, false),
        }
    }
}

/// 表示用のルートのパス（`\\?\C:\…` の接頭辞は外す）。S-13 の置き換え済み。
fn display_root_path(tree: &Tree) -> String {
    let full = tree.root_path().to_string_lossy();
    let s: &str = &full;
    let s = match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest,
        _ => s,
    };
    escape_display(s).into_owned()
}

impl TreeView {
    pub fn new() -> Self {
        Self::default()
    }

    // ---- 幾何 ----

    /// 描画領域（呼び出し側が内側に縮めたもの）を決める。スクロール位置を範囲に収める。
    pub fn set_rect(&mut self, r: RectDip) {
        self.rect = r;
        self.clamp_scroll();
    }

    /// 描画領域。
    pub fn rect(&self) -> RectDip {
        self.rect
    }

    /// 点が描画領域の中か。
    pub fn contains(&self, p: PointDip) -> bool {
        self.rect.contains(p)
    }

    /// 全体が見える行数（`floor(h / ROW_H)`）。
    fn visible(&self) -> usize {
        (self.rect.h / ROW_H).floor().max(0.0) as usize
    }

    fn max_scroll(&self) -> usize {
        self.rows.len().saturating_sub(self.visible())
    }

    fn clamp_scroll(&mut self) {
        self.scroll_top = self.scroll_top.min(self.max_scroll());
    }

    /// 1 ページの行数（表示行数 − 1、最低 1）。
    fn page(&self) -> usize {
        self.visible().saturating_sub(1).max(1)
    }

    fn has_bar(&self) -> bool {
        self.rows.len() > self.visible()
    }

    fn track(&self) -> RectDip {
        let w = BAR_W.min(self.rect.w).max(0.0);
        RectDip {
            x: self.rect.right() - w,
            y: self.rect.y,
            w,
            h: self.rect.h,
        }
    }

    /// つまみの矩形（エディタと同じ式：A-013）。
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

    /// 行 `i` の上端（`i` は表示範囲の中）。
    fn row_y(&self, i: usize) -> f32 {
        self.rect.y + (i as f32 - self.scroll_top as f32) * ROW_H
    }

    /// 点の下の表示行の番号（全体が見えている行だけ）。
    fn row_at(&self, p: PointDip) -> Option<usize> {
        if !self.rect.contains(p) {
            return None;
        }
        let k = ((p.y - self.rect.y) / ROW_H).floor();
        if k < 0.0 || k as usize >= self.visible() {
            return None;
        }
        let i = self.scroll_top + k as usize;
        (i < self.rows.len()).then_some(i)
    }

    /// 点がルート行（先頭が見えているとき）の上か。
    fn on_root_row(&self, p: PointDip) -> bool {
        self.scroll_top == 0
            && !self.rows.is_empty()
            && self.row_at(p) == Some(0)
            && !(self.has_bar() && self.track().contains(p))
    }

    // ---- 状態 ----

    /// 監視中のルートがディスク上で消失したことを表示する（M-031）。
    pub fn set_root_missing(&mut self) {
        self.root_missing = true;
    }

    fn display_name<'t>(&self, tree: &'t Tree, id: NodeId) -> Cow<'t, str> {
        let name = tree.display_name(id);
        if id == ROOT && self.root_missing {
            Cow::Owned(format!("{name} {}", messages::ROOT_MISSING))
        } else {
            name
        }
    }

    /// 別のワークスペースに替えた：行・選択・スクロールを忘れる。
    pub fn clear(&mut self) {
        self.rows = Vec::new();
        self.root_missing = false;
        self.scroll_top = 0;
        self.selected = None;
        self.drag = None;
        self.hover_root = false;
        self.tip = None;
        self.wheel_rem = 0;
        self.editing = None;
        self.op = "none";
    }

    /// つまみをつかんでいる間 true。
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// 選択中の項目。
    pub fn selected(&self) -> Option<NodeId> {
        self.selected
    }

    /// 表示行の数（読み込み中の疑似行を含む）。
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// 先頭の表示行。
    pub fn scroll_top(&self) -> usize {
        self.scroll_top
    }

    /// 選択の種類（`CommandContext.tree_selection` 用：FR-020）。
    pub fn selection_kind(&self) -> TreeSel {
        match self.selected {
            None => TreeSel::None,
            Some(ROOT) => TreeSel::Root,
            Some(_) => TreeSel::Item,
        }
    }

    /// 選択中の項目の表示行（全体の中の位置）。
    fn sel_row(&self) -> Option<usize> {
        self.selected.and_then(|id| self.row_of(id))
    }

    /// 項目の表示行（疑似行・仮の名前入力の行は除く）。
    fn row_of(&self, id: NodeId) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.node == id && !r.is_virtual())
    }

    /// 選択行が全体見えているときの、画面の先頭からの行数。
    fn screen_offset(&self) -> Option<usize> {
        let i = self.sel_row()?;
        (i >= self.scroll_top && i < self.scroll_top + self.visible().max(1))
            .then(|| i - self.scroll_top)
    }

    /// 行を作り直した後の整え：消えた選択は捨て、画面にあった選択は同じ位置に留める（TV22）。
    fn settle(&mut self, anchor: Option<usize>) {
        let row = self.sel_row();
        if row.is_none() {
            self.selected = None;
        }
        if let (Some(off), Some(i)) = (anchor, row) {
            self.scroll_top = i.saturating_sub(off);
        }
        self.clamp_scroll();
        if anchor.is_some()
            && let Some(i) = row
        {
            self.ensure_visible(i);
        }
    }

    /// 展開済みを深さ優先で平らにして作り直す。読み込み中のフォルダには「読み込み中」の疑似行を 1 つ。
    /// 選択は、まだ見えていれば残す。画面にあった選択は同じ位置に留める（R-08、TV22）。
    pub fn rebuild_rows(&mut self, tree: &Tree) {
        let anchor = self.screen_offset();
        self.rows.clear();
        flatten(tree, ROOT, 0, &mut self.rows);
        self.refresh_edit_row();
        self.settle(anchor);
    }

    /// `node` の部分木の行だけを差し替える（R-08、TV22）。`node` の行が無ければ全体を作り直す。
    pub fn rebuild_range(&mut self, tree: &Tree, node: NodeId) {
        let Some(i) = self.row_of(node) else {
            self.rebuild_rows(tree);
            return;
        };
        let anchor = self.screen_offset();
        let depth = self.rows[i].depth;
        let end = i
            + 1
            + self.rows[i + 1..]
                .iter()
                .take_while(|r| r.depth > depth)
                .count();
        let mut fresh = Vec::new();
        flatten(tree, node, depth, &mut fresh);
        self.rows.splice(i..end, fresh);
        self.refresh_edit_row();
        self.settle(anchor);
    }

    /// ツリーを作り直した後（`remap[古い番号] = 新しい番号`、落ちた項目は `u32::MAX`）：選択を付け替え、
    /// 行を作り直す。
    pub fn remap(&mut self, remap: &[u32], tree: &Tree) {
        let anchor = self.screen_offset();
        self.selected = self
            .selected
            .and_then(|s| remap.get(s as usize).copied())
            .filter(|&n| n != u32::MAX);
        self.editing = match self.editing.take() {
            Some(mut ed) => ed.target.remapped(remap).map(|t| {
                ed.target = t;
                ed
            }),
            None => None,
        };
        self.rows.clear();
        flatten(tree, ROOT, 0, &mut self.rows);
        self.refresh_edit_row();
        self.settle(anchor);
    }

    /// 行が全体見えるようにスクロールする。見える行が無ければ false（単位 #9 用）。
    pub fn reveal(&mut self, node: NodeId) -> bool {
        match self.row_of(node) {
            Some(i) => {
                self.ensure_visible(i);
                true
            }
            None => false,
        }
    }

    fn ensure_visible(&mut self, i: usize) {
        let vis = self.visible().max(1);
        if i < self.scroll_top {
            self.scroll_top = i;
        } else if i >= self.scroll_top + vis {
            self.scroll_top = i + 1 - vis;
        }
        self.clamp_scroll();
    }

    /// 見える行がある項目を選んで見える位置へ（単位 #9 用）。無ければ false。再描画は呼び出し側。
    pub fn select(&mut self, node: NodeId, _tree: &Tree) -> bool {
        if self.row_of(node).is_none() {
            return false;
        }
        self.selected = Some(node);
        self.reveal(node);
        true
    }

    /// 行の画面上の矩形（画面に全体が見えていなければ None。名前入力を重ねる位置：単位 #9 用）。
    pub fn row_rect(&self, node: NodeId) -> Option<RectDip> {
        let i = self.row_of(node)?;
        if i < self.scroll_top || i >= self.scroll_top + self.visible() {
            return None;
        }
        let bar = if self.has_bar() { BAR_W } else { 0.0 };
        Some(RectDip {
            x: self.rect.x,
            y: self.row_y(i),
            w: (self.rect.w - bar).max(0.0),
            h: ROW_H,
        })
    }

    fn scroll_to(&mut self, top: usize, win: &dyn Window) {
        let top = top.min(self.max_scroll());
        if top != self.scroll_top {
            self.scroll_top = top;
            self.hide_tip(win);
            win.invalidate(Some(self.rect));
        }
    }

    // ---- 名前入力（単位 #9、R-09） ----

    /// 名前入力中か。
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// 名前入力の対象。
    pub fn editing_target(&self) -> Option<EditTarget> {
        self.editing.as_ref().map(|e| e.target)
    }

    /// 測定用：名前入力中でないときの操作の状態（`"none"|"confirm"|"running"`）を決める。名前入力中の probe は
    /// 常に `"editing"`。
    pub fn set_op(&mut self, op: &'static str) {
        self.op = op;
    }

    fn new_input() -> TextInput {
        TextInput::new(layout_owner::TREE_NAME_INPUT, NAME_MAX_CHARS)
    }

    /// `parent` の下に新しいファイル（`kind` が `File`）かフォルダの名前入力を始める。`parent` の子の先頭に
    /// 仮の行（字下げは子の位置）を差し込んで見える位置へスクロールする（TN01・TN19）。`parent` がファイル・
    /// 見える行が無いときは何もせず false。再描画は呼び出し側。
    pub fn begin_new(&mut self, parent: NodeId, kind: NodeKind, tree: &Tree) -> bool {
        self.end_edit();
        if tree.kind(parent) == NodeKind::File {
            return false;
        }
        let Some(i) = self.row_of(parent) else {
            return false;
        };
        let depth = self.rows[i].depth.saturating_add(1);
        self.rows.insert(
            i + 1,
            RowRef {
                node: parent,
                depth,
                flags: F_EDIT,
            },
        );
        let target = if kind == NodeKind::File {
            EditTarget::NewFile { parent }
        } else {
            EditTarget::NewFolder { parent }
        };
        self.editing = Some(NameEdit {
            target,
            input: Self::new_input(),
            orig: String::new(),
        });
        self.ensure_visible(i + 1);
        true
    }

    /// `node` の名前変更を始める。名前の位置に入力を重ね、現在の名前を入れて、ファイルは最後の `.` の前まで・
    /// 先頭の `.` だけの名前とフォルダは全体を選択する（A-003、TN04・TN05）。ルート・見える行が無いときは
    /// 何もせず false。
    pub fn begin_rename(&mut self, node: NodeId, tree: &Tree) -> bool {
        self.end_edit();
        if node == ROOT {
            return false;
        }
        let Some(i) = self.row_of(node) else {
            return false;
        };
        let name = tree.name(node);
        let mut input = Self::new_input();
        input.set_text(name);
        select_stem(&mut input, name, tree.kind(node) == NodeKind::File);
        self.editing = Some(NameEdit {
            target: EditTarget::Rename { node },
            input,
            orig: name.to_string(),
        });
        self.ensure_visible(i);
        true
    }

    /// E-202 の後に入力を保ったまま戻す（TN12）：`target` の名前入力を `text` で開き直す（キャレットは末尾）。
    pub fn restore_edit(&mut self, target: EditTarget, text: &str, tree: &Tree) -> bool {
        let ok = match target {
            EditTarget::NewFile { parent } => self.begin_new(parent, NodeKind::File, tree),
            EditTarget::NewFolder { parent } => self.begin_new(parent, NodeKind::Dir, tree),
            EditTarget::Rename { node } => self.begin_rename(node, tree),
        };
        if ok && let Some(ed) = self.editing.as_mut() {
            ed.input.set_text(text);
        }
        ok
    }

    /// 名前入力を閉じて仮の行を外す（結果が来たとき・取り消し）。何も無ければ何もしない。
    pub fn end_edit(&mut self) {
        if self.editing.take().is_none() {
            return;
        }
        if let Some(i) = self.rows.iter().position(|r| r.is_edit()) {
            self.rows.remove(i);
        }
        self.clamp_scroll();
    }

    /// 別の領域へフォーカスが移った（A-002）：新規で空・名前変更で未変更なら `CancelName`（入力は閉じる）、
    /// それ以外は `CommitName`（入力は結果まで出したまま）。名前入力中でなければ None（TN06〜TN08）。
    pub fn commit_on_blur(&mut self) -> Option<TreeAction> {
        let ed = self.editing.as_ref()?;
        let text = ed.input.text();
        let unchanged = match ed.target {
            EditTarget::Rename { .. } => text == ed.orig,
            _ => text.is_empty(),
        };
        if unchanged {
            self.end_edit();
            return Some(TreeAction::CancelName);
        }
        Some(TreeAction::CommitName {
            target: ed.target,
            name: text.to_string(),
        })
    }

    /// 行を作り直した後：新規の仮の行を対象フォルダの行の直後へ戻す。対象の行が無くなっていたら名前入力を捨てる。
    fn refresh_edit_row(&mut self) {
        let Some(target) = self.editing.as_ref().map(|e| e.target) else {
            return;
        };
        match target {
            EditTarget::NewFile { parent } | EditTarget::NewFolder { parent } => {
                self.rows.retain(|r| !r.is_edit());
                match self.row_of(parent) {
                    Some(i) => {
                        let depth = self.rows[i].depth.saturating_add(1);
                        self.rows.insert(
                            i + 1,
                            RowRef {
                                node: parent,
                                depth,
                                flags: F_EDIT,
                            },
                        );
                    }
                    None => self.editing = None,
                }
            }
            EditTarget::Rename { node } => {
                if self.row_of(node).is_none() {
                    self.editing = None;
                }
            }
        }
    }

    /// 入力の行（仮の行、または名前変更の行）の番号。
    fn edit_row_index(&self) -> Option<usize> {
        match self.editing.as_ref()?.target {
            EditTarget::Rename { node } => self.row_of(node),
            _ => self.rows.iter().position(|r| r.is_edit()),
        }
    }

    /// 入力欄の矩形（行の名前の位置から右端まで。全体が見えていなければ None）。
    pub fn input_rect(&self) -> Option<RectDip> {
        let i = self.edit_row_index()?;
        if i < self.scroll_top || i >= self.scroll_top + self.visible() {
            return None;
        }
        let bar = if self.has_bar() { BAR_W } else { 0.0 };
        let x = self.rect.x + PAD_X + f32::from(self.rows[i].depth) * INDENT + EXPANDER_W;
        let w = self.rect.right() - bar - x;
        (w > 0.0).then(|| RectDip {
            x,
            y: self.row_y(i),
            w,
            h: ROW_H,
        })
    }

    /// IME の候補窓の位置合わせ用：入力のキャレットの矩形（名前入力中で行が見えているときだけ）。
    pub fn ime_caret_rect(&self) -> Option<RectDip> {
        let ed = self.editing.as_ref()?;
        Some(ed.input.caret_rect(self.input_rect()?))
    }

    /// IME の位置合わせ用：入力の `byte` の文字の矩形（TN20。まだ整形していなければ None）。
    pub fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        let ed = self.editing.as_ref()?;
        ed.input.char_rect(byte, self.input_rect()?)
    }

    /// IME の通知（名前入力中だけ。処理したら true。再描画は呼び出し側）。
    pub fn on_ime(&mut self, ev: &ImeEvent) -> bool {
        let Some(ed) = self.editing.as_mut() else {
            return false;
        };
        ed.input.on_ime(ev);
        true
    }

    fn select_row(&mut self, idx: usize, win: &dyn Window) {
        let node = self.rows[idx].node;
        let changed = self.selected != Some(node);
        let old_top = self.scroll_top;
        self.selected = Some(node);
        self.ensure_visible(idx);
        if changed || old_top != self.scroll_top {
            win.invalidate(Some(self.rect));
        }
    }

    fn hide_tip(&mut self, win: &dyn Window) {
        if let Some(r) = self.tip.take() {
            win.invalidate(Some(r));
        }
    }

    // ---- 描画 ----

    /// 描画（名前入力を整形する `Window::shaper` を渡さない版：入力は等幅の見積もりで描く）。実際の描画は
    /// [`TreeView::paint_with`] を使う。
    pub fn paint(
        &mut self,
        r: &mut dyn Renderer,
        tree: Option<&Tree>,
        theme: &Theme,
        focused: bool,
    ) {
        self.paint_with(r, &MonoShaper, tree, theme, focused);
    }

    /// 描画。`tree` が `None` なら案内文だけ（TV01）。見えている行だけを描く（TV03）。名前入力の行には
    /// `TextInput::paint`（枠は `focus_border`、キャレットは `focused` のとき：TN13）、削除中の行には
    /// 「削除中…」（TN14）。選択行の色はフォーカスの有無で変えない（単純さのため）。
    pub fn paint_with(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        tree: Option<&Tree>,
        theme: &Theme,
        focused: bool,
    ) {
        self.paint_with_git(r, shaper, tree, theme, focused, None);
    }

    /// Git 状態装飾つきで描画する（単位 #21：contracts/ui-app.md §3.2）。`git` が `None` のときは
    /// [`TreeView::paint_with`] と同じ。見えている行だけを対象に相対パスから色と右端バッジを引く（CON-004）。
    pub fn paint_with_git(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        tree: Option<&Tree>,
        theme: &Theme,
        focused: bool,
        git: Option<&RepoStatus>,
    ) {
        let rect = self.rect;
        r.fill_rect(rect, theme.chrome_bg);
        let Some(tree) = tree else {
            let o = PointDip {
                x: rect.x + HINT_PAD,
                y: rect.y + HINT_PAD,
            };
            r.draw_text(messages::TREE_HINT, FontRole::Ui, o, theme.chrome_fg);
            return;
        };
        let vis = self.visible();
        let bar = self.rows.len() > vis;
        let text_right = rect.right() - if bar { BAR_W } else { 0.0 };
        let dy = ((ROW_H - r.measure_text("A", FontRole::Ui).h) / 2.0).max(0.0);
        let end = (self.scroll_top + vis).min(self.rows.len());
        for (k, row) in self.rows[self.scroll_top.min(end)..end].iter().enumerate() {
            let y = rect.y + k as f32 * ROW_H;
            if !row.is_virtual() && self.selected == Some(row.node) {
                let bg = RectDip {
                    x: rect.x,
                    y,
                    w: (text_right - rect.x).max(0.0),
                    h: ROW_H,
                };
                r.fill_rect(bg, theme.tree_selected_bg);
            }
            let bx = rect.x + PAD_X + f32::from(row.depth) * INDENT;
            let nx = bx + EXPANDER_W;
            let avail = text_right - nx;
            if avail <= 0.0 {
                continue;
            }
            let ty = y + dy;
            if row.is_loading() {
                let s = fit(r, messages::TREE_LOADING, avail);
                r.draw_text(
                    &s,
                    FontRole::Ui,
                    PointDip { x: nx, y: ty },
                    theme.line_number,
                );
                continue;
            }
            if row.is_edit() {
                if let Some(ed) = self.editing.as_mut() {
                    let ir = RectDip {
                        x: nx,
                        y,
                        w: avail,
                        h: ROW_H,
                    };
                    ed.input
                        .paint(r, shaper, theme, ir, focused, theme.focus_border);
                }
                continue;
            }
            let id = row.node;
            let kind = tree.kind(id);
            let is_renaming = self
                .editing
                .as_ref()
                .is_some_and(|e| e.target == EditTarget::Rename { node: id });
            let is_deleting = tree.is_deleting(id);
            let is_unreadable = kind != NodeKind::File && tree.state(id) == DirState::Unreadable;
            let (row_color, badge, ignored) = if is_renaming || is_deleting || is_unreadable {
                (theme.chrome_fg, None, false)
            } else {
                git_row_style(tree, id, kind, theme, git)
            };
            if kind != NodeKind::File {
                let glyph = if tree.is_expanded(id) {
                    GLYPH_EXPANDED
                } else {
                    GLYPH_COLLAPSED
                };
                let o = PointDip {
                    x: bx + GLYPH_DX,
                    y: ty,
                };
                let glyph_color = if ignored {
                    theme.git_ignored
                } else {
                    theme.chrome_fg
                };
                r.draw_text(glyph, FontRole::Ui, o, glyph_color);
            }
            let name = self.display_name(tree, id);
            let o = PointDip { x: nx, y: ty };
            let renaming = self
                .editing
                .as_mut()
                .filter(|e| e.target == EditTarget::Rename { node: id });
            if let Some(ed) = renaming {
                let ir = RectDip {
                    x: nx,
                    y,
                    w: avail,
                    h: ROW_H,
                };
                ed.input
                    .paint(r, shaper, theme, ir, focused, theme.focus_border);
            } else if is_deleting {
                let full = format!("{name} {}", messages::TREE_DELETING);
                let s = fit_with(&full, avail, |text| {
                    r.measure_transient_text(text, FontRole::Ui).w
                });
                r.draw_transient_text(&s, FontRole::Ui, o, theme.line_number);
            } else if is_unreadable {
                let full = format!("{name} {}", messages::TREE_UNREADABLE);
                let s = fit(r, &full, avail);
                r.draw_text(&s, FontRole::Ui, o, theme.line_number);
            } else {
                // バッジは名前の右端。名前に 1 文字も割けない幅なら出さない。
                let mut name_avail = avail;
                let mut badge_at = None;
                if let Some(b) = badge {
                    let bw = r.measure_text(b, FontRole::Ui).w;
                    let bx_badge = text_right - BADGE_PAD - bw;
                    if bx_badge > nx {
                        badge_at = Some((b, bx_badge));
                        name_avail = (bx_badge - BADGE_PAD - nx).max(0.0);
                    }
                }
                if name_avail > 0.0 {
                    let s = fit(r, &name, name_avail);
                    if badge_at.is_none()
                        || s.as_ref() != "…"
                        || r.measure_text("…", FontRole::Ui).w <= name_avail
                    {
                        r.draw_text(&s, FontRole::Ui, o, row_color);
                    }
                }
                if let Some((b, bx_badge)) = badge_at {
                    r.draw_text(b, FontRole::Ui, PointDip { x: bx_badge, y: ty }, row_color);
                }
            }
        }
        if bar {
            let t = self.track();
            r.fill_rect(t, theme.chrome_bg);
            r.fill_rect(self.thumb(), theme.line_number);
        }
        self.paint_tip(r, tree, theme);
    }

    /// ルート行のツールチップ（フルパス：S-13 の置き換え済み）。最後に描いてほかの上に重ねる。
    fn paint_tip(&mut self, r: &mut dyn Renderer, tree: &Tree, theme: &Theme) {
        if self.tip.is_none() {
            return;
        }
        if self.scroll_top != 0 {
            self.tip = None;
            return;
        }
        let text = display_root_path(tree);
        let max_text = TIP_MAX_W - 2.0 * (TIP_PAD_X + 1.0);
        let text = fit(r, &text, max_text);
        let sz = r.measure_text(&text, FontRole::Ui);
        let rect = RectDip {
            x: self.rect.x + PAD_X + EXPANDER_W,
            y: self.rect.y + ROW_H + TIP_GAP,
            w: sz.w + 2.0 * (TIP_PAD_X + 1.0),
            h: sz.h + 2.0 * (TIP_PAD_Y + 1.0),
        };
        self.tip = Some(rect);
        r.fill_rect(rect, theme.chrome_bg);
        r.stroke_rect(rect, theme.focus_border, 1.0);
        let o = PointDip {
            x: rect.x + 1.0 + TIP_PAD_X,
            y: rect.y + 1.0 + TIP_PAD_Y,
        };
        r.draw_text(&text, FontRole::Ui, o, theme.chrome_fg);
    }

    // ---- キー ----

    /// キー入力（飾りなしのキーだけ：Ctrl・Alt 付きは処理しない。Shift は無視）。↑↓ Home End PageUp
    /// PageDown で選択を動かし、→ ← Enter で展開・折りたたみ・開く（A-008）。
    pub fn on_key(&mut self, e: &KeyEvent, tree: &Tree, win: &dyn Window) -> TreeInput {
        if self.editing.is_some() {
            return self.edit_key(e, win);
        }
        if e.ctrl || e.alt || e.composing {
            return TreeInput::default();
        }
        let action = match e.vk {
            // Shift+F10・アプリケーションキー：選択行の左下にコンテキストメニュー（TN17）
            key::F10 if e.shift => return self.context_key(win),
            key::APPS => return self.context_key(win),
            key::UP | key::DOWN | key::HOME | key::END | key::PRIOR | key::NEXT => {
                self.move_selection(e.vk, win);
                None
            }
            key::RIGHT => self.key_right(tree, win),
            key::LEFT => self.key_left(tree, win),
            key::RETURN => self.key_enter(tree),
            _ => return TreeInput::default(),
        };
        self.hide_tip(win);
        TreeInput::handled(action)
    }

    /// 名前入力中のキー：まず入力欄へ。Enter → `CommitName`（入力は結果まで出したまま）、Esc → `CancelName`
    /// （仮の行を外す）。IME の変換中の Enter は IME のもの（TN11）。折りたたみ・展開・開くは返さない（TN09）。
    /// 飾りなしのキーは入力欄が使わなくても処理済みにし、Ctrl・Alt 付きの使わないキーだけ呼び出し側へ返す。
    fn edit_key(&mut self, e: &KeyEvent, win: &dyn Window) -> TreeInput {
        let Some(ed) = self.editing.as_mut() else {
            return TreeInput::default();
        };
        if e.vk == key::RETURN && (e.composing || ed.input.is_composing()) {
            return TreeInput::handled(None);
        }
        let action = match ed.input.on_key(e, win.clipboard()) {
            TextInputResult::Commit => Some(TreeAction::CommitName {
                target: ed.target,
                name: ed.input.text().to_string(),
            }),
            TextInputResult::Cancel => {
                self.end_edit();
                Some(TreeAction::CancelName)
            }
            TextInputResult::Changed | TextInputResult::Moved => None,
            TextInputResult::Ignored if e.ctrl || e.alt => return TreeInput::default(),
            TextInputResult::Ignored => None,
        };
        win.invalidate(Some(self.rect));
        TreeInput::handled(action)
    }

    /// Shift+F10・アプリケーションキー：選択行（無ければルート）を見える位置へ出し、その左下を位置にする（TN17）。
    fn context_key(&mut self, win: &dyn Window) -> TreeInput {
        if self.rows.is_empty() {
            return TreeInput::handled(None);
        }
        self.hide_tip(win);
        let i = match self.sel_row() {
            Some(i) => i,
            None => {
                self.select_row(0, win);
                0
            }
        };
        let old_top = self.scroll_top;
        self.ensure_visible(i);
        if old_top != self.scroll_top {
            win.invalidate(Some(self.rect));
        }
        let at = self.row_rect(self.rows[i].node).map(|r| PointDip {
            x: r.x,
            y: r.bottom(),
        });
        TreeInput::handled(at.map(TreeAction::ContextMenu))
    }

    /// 疑似行を飛ばして `i` から `down`（true＝下）へ最初の選べる行。
    fn selectable(&self, mut i: usize, down: bool) -> Option<usize> {
        loop {
            let r = self.rows.get(i)?;
            if !r.is_virtual() {
                return Some(i);
            }
            if down {
                i += 1;
            } else {
                i = i.checked_sub(1)?;
            }
        }
    }

    fn move_selection(&mut self, vk: u16, win: &dyn Window) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let target = match self.sel_row() {
            // 選択なし：Home・End 以外はルート（TV04）
            None => match vk {
                key::END => self.selectable(last, false),
                _ => Some(0),
            },
            Some(cur) => match vk {
                key::UP => cur.checked_sub(1).and_then(|i| self.selectable(i, false)),
                key::DOWN => self.selectable(cur + 1, true),
                key::HOME => Some(0),
                key::END => self.selectable(last, false),
                key::PRIOR => self.selectable(cur.saturating_sub(self.page()), false),
                _ => self.selectable((cur + self.page()).min(last), false),
            },
        };
        if let Some(i) = target {
            self.select_row(i, win);
        }
    }

    fn key_right(&mut self, tree: &Tree, win: &dyn Window) -> Option<TreeAction> {
        let i = self.sel_row()?;
        let id = self.rows[i].node;
        if tree.kind(id) == NodeKind::File || tree.state(id) == DirState::Unreadable {
            return None;
        }
        if !tree.is_expanded(id) {
            return Some(TreeAction::Expand(id));
        }
        // 展開済み：最初の子へ（Expand は返さない）
        let depth = self.rows[i].depth;
        if let Some(n) = self.rows.get(i + 1)
            && n.depth > depth
            && !n.is_virtual()
        {
            self.select_row(i + 1, win);
        }
        None
    }

    fn key_left(&mut self, tree: &Tree, win: &dyn Window) -> Option<TreeAction> {
        let i = self.sel_row()?;
        let id = self.rows[i].node;
        if tree.kind(id) != NodeKind::File && tree.is_expanded(id) {
            return Some(TreeAction::Collapse(id));
        }
        let parent = tree.parent(id)?;
        if let Some(p) = self.rows[..i]
            .iter()
            .rposition(|r| r.node == parent && !r.is_virtual())
        {
            self.select_row(p, win);
        }
        None
    }

    fn key_enter(&mut self, tree: &Tree) -> Option<TreeAction> {
        let i = self.sel_row()?;
        toggle_or_open(tree, self.rows[i].node)
    }

    // ---- 文字（頭文字ジャンプ：M-51） ----

    /// 頭文字ジャンプ（M-51）：選択中の項目の兄弟（何も選んでいなければルートの子）のうち、選択の次から
    /// `fold` した名前の頭文字が入力の最初の 1 文字と等しい最初の項目を選ぶ。末尾の次は先頭へ戻る（TV16）。
    /// 状態は持たない。印字できる文字なら true。
    pub fn on_char(&mut self, s: &str, tree: &Tree, win: &dyn Window) -> bool {
        // 名前入力中は入力欄へ（頭文字ジャンプはしない。256 文字目以降は入らない：TN10）
        if let Some(ed) = self.editing.as_mut() {
            if ed.input.on_char(s) == TextInputResult::Changed {
                win.invalidate(Some(self.rect));
            }
            return true;
        }
        let Some(c) = s.chars().next() else {
            return false;
        };
        if c.is_control() {
            return false;
        }
        let want = fold(c);
        let sel = self.selected.filter(|&id| id != ROOT);
        let (list, start) = match sel.and_then(|id| tree.parent(id).map(|p| (id, p))) {
            Some((id, p)) => {
                let l = tree.children(p);
                (l, l.iter().position(|&x| x == id).map_or(0, |k| k + 1))
            }
            None => (tree.children(ROOT), 0),
        };
        let n = list.len();
        for k in 0..n {
            let id = list[(start + k) % n];
            if tree.name(id).chars().next().map(fold) == Some(want) {
                if let Some(i) = self.row_of(id) {
                    self.select_row(i, win);
                }
                break;
            }
        }
        true
    }

    // ---- マウス ----

    /// マウス入力。`tree` が `None` なら左の押下で `OpenFolderDialog`（TV01）。
    pub fn on_mouse(&mut self, e: &MouseEvent, tree: Option<&Tree>, win: &dyn Window) -> TreeInput {
        let Some(tree) = tree else {
            return match e.kind {
                MouseKind::Down | MouseKind::DoubleClick
                    if e.button == MouseButton::Left && self.rect.contains(e.pos) =>
                {
                    let act = (e.kind == MouseKind::Down).then_some(TreeAction::OpenFolderDialog);
                    TreeInput::handled(act)
                }
                _ => TreeInput::default(),
            };
        };
        let inside = self.rect.contains(e.pos);
        if self.editing.is_some()
            && let Some(out) = self.edit_mouse(e, win)
        {
            return out;
        }
        match e.kind {
            MouseKind::Wheel { delta, horizontal } => {
                if horizontal || !inside {
                    return TreeInput::default();
                }
                self.wheel(delta, win);
                TreeInput::handled(None)
            }
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                if !inside {
                    return TreeInput::default();
                }
                self.mouse_down(e, tree, win)
            }
            // 右クリック：行を選択してメニュー、行が無ければルート（A-007）。名前入力中は出さない（TN18）
            MouseKind::Down
                if e.button == MouseButton::Right && inside && self.editing.is_none() =>
            {
                self.context_click(e.pos, win)
            }
            MouseKind::Down | MouseKind::DoubleClick => TreeInput {
                handled: inside,
                action: None,
            },
            MouseKind::Move => self.mouse_move(e.pos, inside, win),
            MouseKind::Up => {
                if self.drag.take().is_some() {
                    win.capture(false);
                    return TreeInput::handled(None);
                }
                TreeInput {
                    handled: inside && e.button == MouseButton::Left,
                    action: None,
                }
            }
            MouseKind::Hover => {
                if !self.on_root_row(e.pos) {
                    return TreeInput {
                        handled: inside,
                        action: None,
                    };
                }
                self.hover_root = true;
                if self.tip.is_none() {
                    let est = RectDip {
                        x: self.rect.x + PAD_X + EXPANDER_W,
                        y: self.rect.y + ROW_H + TIP_GAP,
                        w: TIP_MAX_W,
                        h: TIP_EST_H,
                    };
                    self.tip = Some(est);
                    win.invalidate(Some(est));
                }
                TreeInput::handled(None)
            }
            MouseKind::Leave => {
                self.hover_root = false;
                self.hide_tip(win);
                TreeInput::default()
            }
        }
    }

    /// 名前入力中のマウス：入力欄の上の押下（左は入力欄へ、右はメニューなしで処理済み：TN18）と、入力欄の
    /// ドラッグ中の移動・解放は入力欄へ。それ以外は None（スクロール・行の選択は従来どおり）。
    fn edit_mouse(&mut self, e: &MouseEvent, win: &dyn Window) -> Option<TreeInput> {
        let ir = self.input_rect()?;
        let ed = self.editing.as_mut()?;
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick if ir.contains(e.pos) => {
                if e.button == MouseButton::Left {
                    ed.input.on_mouse(e, ir, win.shaper());
                    win.invalidate(Some(self.rect));
                }
                Some(TreeInput::handled(None))
            }
            MouseKind::Move | MouseKind::Up if ed.input.on_mouse(e, ir, win.shaper()) => {
                win.invalidate(Some(self.rect));
                Some(TreeInput::handled(None))
            }
            _ => None,
        }
    }

    /// 右クリック：行を選択（疑似行・行の無い位置はルート）して `ContextMenu(マウスの位置)`（TN15・TN16）。
    fn context_click(&mut self, p: PointDip, win: &dyn Window) -> TreeInput {
        self.hide_tip(win);
        self.hover_root = false;
        if self.rows.is_empty() || (self.has_bar() && self.track().contains(p)) {
            return TreeInput::handled(None);
        }
        match self.row_at(p).filter(|&i| !self.rows[i].is_virtual()) {
            Some(i) => self.select_row(i, win),
            None => {
                if self.selected != Some(ROOT) {
                    self.selected = Some(ROOT);
                    win.invalidate(Some(self.rect));
                }
            }
        }
        TreeInput::handled(Some(TreeAction::ContextMenu(p)))
    }

    /// `WM_CAPTURECHANGED`：つまみのドラッグを終える。通常の解放の後に来ても無害。
    pub fn capture_lost(&mut self) {
        self.drag = None;
    }

    fn wheel(&mut self, delta: i16, win: &dyn Window) {
        let lines = win.wheel_scroll_lines();
        let unit = if lines == u32::MAX {
            self.page() as i32
        } else {
            lines.min(1000) as i32
        };
        let total = self.wheel_rem + i32::from(delta) * unit;
        self.wheel_rem = total % 120;
        let n = total / 120;
        let top = if n >= 0 {
            self.scroll_top.saturating_sub(n as usize)
        } else {
            self.scroll_top.saturating_add(n.unsigned_abs() as usize)
        };
        self.scroll_to(top, win);
    }

    fn mouse_down(&mut self, e: &MouseEvent, tree: &Tree, win: &dyn Window) -> TreeInput {
        let p = e.pos;
        self.hide_tip(win);
        self.hover_root = false;
        if self.has_bar() && self.track().contains(p) {
            let t = self.thumb();
            if t.contains(p) {
                self.drag = Some(p.y - t.y);
                win.capture(true);
            } else {
                // 溝のクリック：1 ページ（A-013）
                let page = self.page();
                let top = if p.y < t.y {
                    self.scroll_top.saturating_sub(page)
                } else {
                    self.scroll_top + page
                };
                self.scroll_to(top, win);
            }
            return TreeInput::handled(None);
        }
        let Some(i) = self.row_at(p) else {
            return TreeInput::handled(None);
        };
        let row = self.rows[i];
        if row.is_virtual() {
            return TreeInput::handled(None);
        }
        self.select_row(i, win);
        // 名前入力中は展開・折りたたみ・開くを返さない（TN09、A-001）
        if self.editing.is_some() {
            return TreeInput::handled(None);
        }
        let id = row.node;
        let is_dir = tree.kind(id) != NodeKind::File;
        let bx = self.rect.x + PAD_X + f32::from(row.depth) * INDENT;
        let on_expander = is_dir && p.x >= bx && p.x < bx + EXPANDER_W;
        let action = if e.kind == MouseKind::DoubleClick {
            // 展開記号の上の 2 回目は、1 回目で切り替え済みなので何もしない
            if on_expander {
                None
            } else {
                toggle_or_open(tree, id)
            }
        } else if on_expander {
            toggle_or_open(tree, id)
        } else {
            None
        };
        TreeInput::handled(action)
    }

    fn mouse_move(&mut self, p: PointDip, inside: bool, win: &dyn Window) -> TreeInput {
        if let Some(grab) = self.drag {
            let t = self.track();
            let span = (t.h - self.thumb().h).max(1.0);
            let ratio = ((p.y - grab - t.y) / span).clamp(0.0, 1.0);
            let top = (ratio * self.max_scroll() as f32).round() as usize;
            self.scroll_to(top, win);
            return TreeInput::handled(None);
        }
        let on_root = self.on_root_row(p);
        if on_root != self.hover_root {
            self.hover_root = on_root;
            if on_root {
                win.track_mouse(true);
            } else {
                self.hide_tip(win);
            }
        }
        TreeInput {
            handled: inside,
            action: None,
        }
    }

    // ---- 測定 ----

    /// 測定用の要約（パスは含めない：原則 V）。表示中の行だけ。
    pub fn probe(
        &self,
        tree: &Tree,
        focus: bool,
        listings: u64,
        index: &'static str,
        index_len: usize,
    ) -> TreeProbe {
        let end = (self.scroll_top + self.visible()).min(self.rows.len());
        let start = self.scroll_top.min(end);
        let rows = self.rows[start..end]
            .iter()
            .enumerate()
            .map(|(k, row)| {
                let y = self.rect.y + k as f32 * ROW_H;
                if row.is_loading() {
                    return TreeRowProbe {
                        name: messages::TREE_LOADING.to_string(),
                        depth: row.depth,
                        kind: "loading",
                        state: "none",
                        expanded: false,
                        y,
                    };
                }
                if row.is_edit() {
                    // 仮の行：入力した名前は載せない（原則 V）
                    let new_dir = matches!(
                        self.editing.as_ref().map(|e| e.target),
                        Some(EditTarget::NewFolder { .. })
                    );
                    return TreeRowProbe {
                        name: String::new(),
                        depth: row.depth,
                        kind: if new_dir { "dir" } else { "file" },
                        state: "none",
                        expanded: false,
                        y,
                    };
                }
                let id = row.node;
                let kind = tree.kind(id);
                TreeRowProbe {
                    name: self.display_name(tree, id).into_owned(),
                    depth: row.depth,
                    kind: match kind {
                        NodeKind::File => "file",
                        NodeKind::Dir => "dir",
                        NodeKind::DirLink => "link",
                    },
                    state: if tree.is_deleting(id) {
                        "deleting"
                    } else if kind == NodeKind::File {
                        "none"
                    } else {
                        match tree.state(id) {
                            DirState::NotLoaded => "notloaded",
                            DirState::Loading => "loading",
                            DirState::Loaded => "loaded",
                            DirState::Unreadable => "unreadable",
                        }
                    },
                    expanded: kind != NodeKind::File && tree.is_expanded(id),
                    y,
                }
            })
            .collect();
        TreeProbe {
            root: Some(self.display_name(tree, ROOT).into_owned()),
            rows,
            selected: self.sel_row(),
            scroll: self.scroll_top,
            rect: self.rect,
            row_h: ROW_H,
            listings,
            index,
            index_len,
            focus,
            op: if self.editing.is_some() {
                "editing"
            } else {
                self.op
            },
            editing: self.editing.as_ref().map(|ed| {
                let t = ed.input.text();
                let sel = ed.input.selection();
                NameEditProbe {
                    kind: ed.target.probe_kind(),
                    chars: t.chars().count(),
                    sel: (t[..sel.start].chars().count(), t[..sel.end].chars().count()),
                    y: self.edit_row_index().map_or(self.rect.y, |i| self.row_y(i)),
                }
            }),
        }
    }
}

/// 名前変更の初期選択（A-003）：ファイルは最後の `.` の前まで、先頭の `.` だけの名前・`.` の無い名前・
/// フォルダは全体。`TextInput` に選択範囲の設定は無いので、先頭へ移して Shift+→ で広げる。
fn select_stem(input: &mut TextInput, name: &str, is_file: bool) {
    let stem = match name.rfind('.') {
        Some(i) if is_file && i > 0 => i.min(input.text().len()),
        _ => {
            input.select_all();
            return;
        }
    };
    let k = |vk: u16, shift: bool| KeyEvent {
        vk,
        ctrl: false,
        shift,
        alt: false,
        repeat: false,
        composing: false,
    };
    input.on_key(&k(key::HOME, false), &NoClipboard);
    while input.selection().end < stem {
        input.on_key(&k(key::RIGHT, true), &NoClipboard);
    }
}

/// Enter・ダブルクリック・展開記号：フォルダは展開と折りたたみの切り替え（A-008。読み取り不可は何もしない）、
/// ファイルは開く。
fn toggle_or_open(tree: &Tree, id: NodeId) -> Option<TreeAction> {
    if tree.kind(id) == NodeKind::File {
        return Some(TreeAction::Open(id));
    }
    if tree.state(id) == DirState::Unreadable {
        return None;
    }
    Some(if tree.is_expanded(id) {
        TreeAction::Collapse(id)
    } else {
        TreeAction::Expand(id)
    })
}

#[cfg(test)]
mod tests {
    //! `TreeView` のテスト（TV01〜TV22：specs/008-workspace-file-tree/contracts/ui-tree-quickopen.md §3）。
    //! ツリー領域は `x=0, y=26, w=240, h=750`（全体が見える行は 34）。`RecordingRenderer`・`FakeWindow` を使う。

    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;
    use ulide_core::workspace::natural::sort_entries;
    use ulide_platform::ErrorKind;
    use ulide_platform::fake::{DrawOp, FakeWindow, RecordingRenderer};
    use ulide_platform::fs::DirEntry;
    use ulide_platform::ui::Color;

    use crate::theme::LIGHT;

    const RECT: RectDip = RectDip {
        x: 0.0,
        y: 26.0,
        w: 240.0,
        h: 750.0,
    };
    const VIS: usize = 34;

    fn entry(name: &str, dir: bool) -> (DirEntry, String) {
        (
            DirEntry {
                name: OsString::from(name),
                is_dir: dir,
                is_reparse: false,
            },
            name.to_string(),
        )
    }

    /// `id` の子を読み込んで展開済みにする（ワーカーと同じ手順）。
    fn load(t: &mut Tree, id: NodeId, kids: &[(&str, bool)]) {
        t.begin_load(id);
        let mut v: Vec<_> = kids.iter().map(|&(n, d)| entry(n, d)).collect();
        sort_entries(&mut v);
        t.append_sorted(id, v);
        assert!(t.finish_load(id, Ok(())).is_none());
    }

    /// ルート `C:\ws` ＋ 子（読み込み済み）。
    fn mk(kids: &[(&str, bool)]) -> Tree {
        let mut t = Tree::new(PathBuf::from(r"C:\ws"));
        load(&mut t, ROOT, kids);
        t
    }

    fn child(t: &Tree, id: NodeId, name: &str) -> NodeId {
        *t.children(id)
            .iter()
            .find(|&&c| t.name(c) == name)
            .unwrap_or_else(|| panic!("no child {name}"))
    }

    fn files(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("f{i:04}")).collect()
    }

    fn mk_files(n: usize) -> Tree {
        let names = files(n);
        let kids: Vec<(&str, bool)> = names.iter().map(|s| (s.as_str(), false)).collect();
        mk(&kids)
    }

    fn view(t: &Tree) -> TreeView {
        let mut v = TreeView::new();
        v.set_rect(RECT);
        v.rebuild_rows(t);
        v
    }

    fn kev(vk: u16) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        }
    }

    fn press(v: &mut TreeView, t: &Tree, w: &FakeWindow, vk: u16) -> TreeInput {
        v.on_key(&kev(vk), t, w)
    }

    fn me(kind: MouseKind, x: f32, y: f32) -> MouseEvent {
        MouseEvent {
            kind,
            button: MouseButton::Left,
            pos: PointDip { x, y },
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn pt(x: f32, y: f32) -> PointDip {
        PointDip { x, y }
    }

    /// 行 `i`（画面の上から）の縦の中央。
    fn row_mid(i: usize) -> f32 {
        RECT.y + i as f32 * ROW_H + ROW_H / 2.0
    }

    /// 深さ `depth` の名前の位置の x。
    fn name_x(depth: u16) -> f32 {
        PAD_X + f32::from(depth) * INDENT + EXPANDER_W + 2.0
    }

    /// 深さ `depth` の展開記号の箱の中の x。
    fn exp_x(depth: u16) -> f32 {
        PAD_X + f32::from(depth) * INDENT + 2.0
    }

    fn click(
        v: &mut TreeView,
        t: &Tree,
        w: &FakeWindow,
        kind: MouseKind,
        x: f32,
        y: f32,
    ) -> TreeInput {
        v.on_mouse(&me(kind, x, y), Some(t), w)
    }

    fn wheel(d: i16, horizontal: bool, x: f32) -> MouseEvent {
        me(
            MouseKind::Wheel {
                delta: d,
                horizontal,
            },
            x,
            100.0,
        )
    }

    fn paint(v: &mut TreeView, t: Option<&Tree>) -> Vec<DrawOp> {
        let mut r = RecordingRenderer::new();
        v.paint(&mut r, t, &LIGHT, true);
        r.ops
    }

    fn texts(ops: &[DrawOp]) -> Vec<(String, Color)> {
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::DrawText { s, c, .. } => Some((s.clone(), *c)),
                _ => None,
            })
            .collect()
    }

    fn has_text(ops: &[DrawOp], s: &str, c: Color) -> bool {
        texts(ops).iter().any(|(t, col)| t == s && *col == c)
    }

    // ---- TV01〜TV06 ----

    #[test]
    fn tv01_no_workspace_shows_the_hint_and_click_opens_the_dialog() {
        let mut v = TreeView::new();
        v.set_rect(RECT);
        let ops = paint(&mut v, None);
        assert!(has_text(&ops, messages::TREE_HINT, LIGHT.chrome_fg));
        assert_eq!(texts(&ops).len(), 1);
        let w = FakeWindow::default();
        let out = v.on_mouse(&me(MouseKind::Down, 10.0, 100.0), None, &w);
        assert_eq!(
            out,
            TreeInput {
                handled: true,
                action: Some(TreeAction::OpenFolderDialog)
            }
        );
        let out = v.on_mouse(&me(MouseKind::Down, 500.0, 100.0), None, &w);
        assert_eq!(out, TreeInput::default());
        // 2 回目のクリックの通知ではダイアログを重ねて出さない
        let out = v.on_mouse(&me(MouseKind::DoubleClick, 10.0, 100.0), None, &w);
        assert_eq!(out, TreeInput::handled(None));
    }

    #[test]
    fn tv02_rows_of_root_and_children() {
        let t = mk(&[
            ("d1", true),
            ("d2", true),
            ("a", false),
            ("b", false),
            ("c", false),
        ]);
        let mut v = view(&t);
        assert_eq!(v.row_count(), 6);
        assert_eq!(
            v.rows[0],
            RowRef {
                node: ROOT,
                depth: 0,
                flags: 0
            }
        );
        assert!(v.rows[1..].iter().all(|r| r.depth == 1 && r.flags == 0));
        let ops = paint(&mut v, Some(&t));
        assert_eq!(texts(&ops).iter().filter(|(s, _)| s == "▸").count(), 2);
        assert_eq!(texts(&ops).iter().filter(|(s, _)| s == "▾").count(), 1);
        assert!(has_text(&ops, "d1", LIGHT.chrome_fg));
        assert!(has_text(&ops, "c", LIGHT.chrome_fg));
        let root_name = ops.iter().find_map(|o| match o {
            DrawOp::DrawText { s, origin, .. } if s == "ws" => Some(*origin),
            _ => None,
        });
        assert_eq!(root_name.map(|p| p.x), Some(RECT.x + PAD_X + EXPANDER_W));
    }

    #[test]
    fn tv03_only_visible_rows_are_drawn() {
        let t = mk_files(1000);
        let mut v = view(&t);
        let ops = paint(&mut v, Some(&t));
        let n = texts(&ops).len();
        // 行（34）＋ ルートの展開記号。⌈750/22⌉＋1 = 36 を超えない
        assert!(n <= 36, "{n}");
        assert_eq!(n, VIS + 1);
        assert!(has_text(&ops, "f0031", LIGHT.chrome_fg));
        assert!(!has_text(&ops, "f0100", LIGHT.chrome_fg));
        // スクロールしたら別の行
        let w = FakeWindow::default();
        v.on_mouse(&wheel(-120, false, 10.0), Some(&t), &w);
        let ops = paint(&mut v, Some(&t));
        assert!(!has_text(&ops, "f0000", LIGHT.chrome_fg));
        assert!(has_text(&ops, "f0034", LIGHT.chrome_fg));
    }

    #[test]
    fn tv04_down_without_selection_selects_the_root_then_the_next_row() {
        let t = mk(&[("a", false), ("b", false)]);
        let mut v = view(&t);
        let w = FakeWindow::default();
        assert_eq!(v.selection_kind(), TreeSel::None);
        let out = press(&mut v, &t, &w, key::DOWN);
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.selected(), Some(ROOT));
        press(&mut v, &t, &w, key::DOWN);
        assert_eq!(v.selected(), Some(child(&t, ROOT, "a")));
        // ↑ でも選択なしならルート
        let mut v2 = view(&t);
        press(&mut v2, &t, &w, key::UP);
        assert_eq!(v2.selected(), Some(ROOT));
        press(&mut v2, &t, &w, key::UP);
        assert_eq!(v2.selected(), Some(ROOT));
    }

    #[test]
    fn tv05_last_row_does_not_move_home_and_end() {
        let t = mk(&[("a", false), ("b", false), ("c", false)]);
        let mut v = view(&t);
        let w = FakeWindow::default();
        let last = child(&t, ROOT, "c");
        press(&mut v, &t, &w, key::END);
        assert_eq!(v.selected(), Some(last));
        let out = press(&mut v, &t, &w, key::DOWN);
        assert!(out.handled && out.action.is_none());
        assert_eq!(v.selected(), Some(last));
        press(&mut v, &t, &w, key::HOME);
        assert_eq!(v.selected(), Some(ROOT));
        press(&mut v, &t, &w, key::END);
        assert_eq!(v.selected(), Some(last));
        press(&mut v, &t, &w, key::UP);
        assert_eq!(v.selected(), Some(child(&t, ROOT, "b")));
    }

    #[test]
    fn tv06_page_down_moves_by_visible_rows_minus_one_and_reveals() {
        let t = mk_files(99); // ルート＋99 = 100 行
        let mut v = view(&t);
        let w = FakeWindow::default();
        press(&mut v, &t, &w, key::DOWN); // ルート
        press(&mut v, &t, &w, key::NEXT);
        assert_eq!(v.sel_row(), Some(VIS - 1));
        assert_eq!(v.scroll_top(), 0);
        press(&mut v, &t, &w, key::NEXT);
        assert_eq!(v.sel_row(), Some(2 * (VIS - 1)));
        let sel = v.selected().unwrap();
        assert!(v.row_rect(sel).is_some());
        assert_eq!(v.scroll_top(), 2 * (VIS - 1) + 1 - VIS);
        press(&mut v, &t, &w, key::PRIOR);
        assert_eq!(v.sel_row(), Some(VIS - 1));
        assert!(v.row_rect(v.selected().unwrap()).is_some());
        // 末尾で止まる
        for _ in 0..10 {
            press(&mut v, &t, &w, key::NEXT);
        }
        assert_eq!(v.sel_row(), Some(99));
        assert_eq!(v.scroll_top(), 100 - VIS);
    }

    // ---- TV07〜TV15 ----

    /// ルート ＋ フォルダ `d`（子 `x`、展開済み）＋ ファイル `f`。
    fn tree_d() -> Tree {
        let mut t = mk(&[("d", true), ("f", false)]);
        let d = child(&t, ROOT, "d");
        load(&mut t, d, &[("x", false)]);
        t
    }

    #[test]
    fn tv07_right_expands_a_collapsed_dir_or_enters_an_expanded_one() {
        let mut t = tree_d();
        let d = child(&t, ROOT, "d");
        let x = child(&t, d, "x");
        t.set_expanded(d, false);
        let mut v = view(&t);
        let w = FakeWindow::default();
        assert!(v.select(d, &t));
        let out = press(&mut v, &t, &w, key::RIGHT);
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Expand(d))));
        t.set_expanded(d, true);
        v.rebuild_rows(&t);
        let out = press(&mut v, &t, &w, key::RIGHT);
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.selected(), Some(x));
        // ファイルでは何もしない
        let out = press(&mut v, &t, &w, key::RIGHT);
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.selected(), Some(x));
    }

    #[test]
    fn tv08_left_collapses_an_expanded_dir_or_selects_the_parent() {
        let mut t = tree_d();
        let d = child(&t, ROOT, "d");
        let x = child(&t, d, "x");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.select(d, &t);
        let out = press(&mut v, &t, &w, key::LEFT);
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Collapse(d))));
        t.set_expanded(d, false);
        v.rebuild_rows(&t);
        let out = press(&mut v, &t, &w, key::LEFT);
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.selected(), Some(ROOT));
        // ファイルの ← は親（フォルダ）を選ぶ
        t.set_expanded(d, true);
        v.rebuild_rows(&t);
        v.select(x, &t);
        press(&mut v, &t, &w, key::LEFT);
        assert_eq!(v.selected(), Some(d));
    }

    #[test]
    fn tv09_enter_on_a_dir_toggles() {
        let mut t = tree_d();
        let d = child(&t, ROOT, "d");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.select(d, &t);
        let out = press(&mut v, &t, &w, key::RETURN);
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Collapse(d))));
        t.set_expanded(d, false);
        v.rebuild_rows(&t);
        let out = press(&mut v, &t, &w, key::RETURN);
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Expand(d))));
    }

    #[test]
    fn tv10_enter_on_a_file_opens_it() {
        let t = tree_d();
        let f = child(&t, ROOT, "f");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.select(f, &t);
        let out = press(&mut v, &t, &w, key::RETURN);
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Open(f))));
        // 何も選んでいなければ何も起きない
        let mut v2 = view(&t);
        assert_eq!(
            press(&mut v2, &t, &w, key::RETURN),
            TreeInput::handled(None)
        );
    }

    #[test]
    fn tv11_double_click_on_a_dir_toggles() {
        let mut t = tree_d();
        let d = child(&t, ROOT, "d");
        let mut v = view(&t);
        let w = FakeWindow::default();
        // d は行 1（ルートの次）
        let out = click(
            &mut v,
            &t,
            &w,
            MouseKind::DoubleClick,
            name_x(1),
            row_mid(1),
        );
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Collapse(d))));
        assert_eq!(v.selected(), Some(d));
        t.set_expanded(d, false);
        v.rebuild_rows(&t);
        let out = click(
            &mut v,
            &t,
            &w,
            MouseKind::DoubleClick,
            name_x(1),
            row_mid(1),
        );
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Expand(d))));
        // 展開記号の上の 2 回目は 1 回目で切り替え済みなので何もしない
        let out = click(&mut v, &t, &w, MouseKind::DoubleClick, exp_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(None));
    }

    #[test]
    fn tv12_double_click_on_a_file_opens_it() {
        let t = tree_d();
        let f = child(&t, ROOT, "f");
        let mut v = view(&t);
        let w = FakeWindow::default();
        // 行：ルート 0、d 1、x 2、f 3
        let out = click(
            &mut v,
            &t,
            &w,
            MouseKind::DoubleClick,
            name_x(1),
            row_mid(3),
        );
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Open(f))));
        assert_eq!(v.selected(), Some(f));
    }

    #[test]
    fn tv13_click_on_the_expander_toggles_and_selects() {
        let mut t = mk(&[("d", true), ("f", false)]);
        let d = child(&t, ROOT, "d");
        let mut v = view(&t);
        let w = FakeWindow::default();
        // 名前のクリックは選択だけ
        let out = click(&mut v, &t, &w, MouseKind::Down, name_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.selected(), Some(d));
        v.clear();
        v.set_rect(RECT);
        v.rebuild_rows(&t);
        let out = click(&mut v, &t, &w, MouseKind::Down, exp_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Expand(d))));
        assert_eq!(v.selected(), Some(d));
        // 展開済みなら Collapse
        load(&mut t, d, &[("x", false)]);
        v.rebuild_rows(&t);
        let out = click(&mut v, &t, &w, MouseKind::Down, exp_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Collapse(d))));
    }

    #[test]
    fn tv14_unreadable_dir_never_expands_and_is_grey() {
        let mut t = mk(&[("u", true), ("f", false)]);
        let u = child(&t, ROOT, "u");
        t.begin_load(u);
        assert!(t.finish_load(u, Err(ErrorKind::PermissionDenied)).is_none());
        assert_eq!(t.state(u), DirState::Unreadable);
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.select(u, &t);
        assert_eq!(press(&mut v, &t, &w, key::RIGHT), TreeInput::handled(None));
        assert_eq!(press(&mut v, &t, &w, key::RETURN), TreeInput::handled(None));
        let out = click(
            &mut v,
            &t,
            &w,
            MouseKind::DoubleClick,
            name_x(1),
            row_mid(1),
        );
        assert_eq!(out, TreeInput::handled(None));
        let out = click(&mut v, &t, &w, MouseKind::Down, exp_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(None));
        let ops = paint(&mut v, Some(&t));
        let line = texts(&ops)
            .into_iter()
            .find(|(s, _)| s.contains(messages::TREE_UNREADABLE))
            .expect("unreadable row");
        assert!(line.0.starts_with('u'));
        assert_eq!(line.1, LIGHT.line_number);
        assert_eq!(v.probe(&t, true, 0, "none", 0).rows[1].state, "unreadable");
    }

    #[test]
    fn tv15_loading_dir_shows_a_loading_row_at_the_children_position() {
        let t = Tree::new(PathBuf::from(r"C:\ws")); // Loading・展開済み・子なし
        let mut v = view(&t);
        assert_eq!(v.row_count(), 2);
        assert_eq!(
            v.rows[1],
            RowRef {
                node: ROOT,
                depth: 1,
                flags: F_LOADING
            }
        );
        let ops = paint(&mut v, Some(&t));
        let o = ops.iter().find_map(|o| match o {
            DrawOp::DrawText { s, origin, c, .. } if s == messages::TREE_LOADING => {
                Some((*origin, *c))
            }
            _ => None,
        });
        let (origin, c) = o.expect("loading row");
        assert_eq!(c, LIGHT.line_number);
        assert_eq!(origin.x, RECT.x + PAD_X + INDENT + EXPANDER_W);
        // 疑似行は選べない
        let w = FakeWindow::default();
        press(&mut v, &t, &w, key::DOWN);
        press(&mut v, &t, &w, key::DOWN);
        assert_eq!(v.selected(), Some(ROOT));
        press(&mut v, &t, &w, key::END);
        assert_eq!(v.selected(), Some(ROOT));
        let out = click(&mut v, &t, &w, MouseKind::Down, name_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.selected(), Some(ROOT));
        let p = v.probe(&t, false, 0, "none", 0);
        assert_eq!(p.rows[1].kind, "loading");
        assert_eq!(p.rows[1].name, messages::TREE_LOADING);
        // 子が届けば疑似行は消える
        let mut t = t;
        load(&mut t, ROOT, &[("a", false)]);
        v.rebuild_rows(&t);
        assert_eq!(v.row_count(), 2);
        assert!(!v.rows[1].is_loading());
    }

    // ---- TV16〜TV22 ----

    #[test]
    fn tv16_first_letter_jump_wraps_among_siblings() {
        let t = mk(&[
            ("a", false),
            ("README.md", false),
            ("readme2", false),
            ("src", false),
        ]);
        let names: Vec<&str> = t.children(ROOT).iter().map(|&c| t.name(c)).collect();
        assert_eq!(names, ["a", "README.md", "readme2", "src"]);
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.select(child(&t, ROOT, "a"), &t);
        assert!(v.on_char("r", &t, &w));
        assert_eq!(v.selected(), Some(child(&t, ROOT, "README.md")));
        assert!(v.on_char("r", &t, &w));
        assert_eq!(v.selected(), Some(child(&t, ROOT, "readme2")));
        assert!(v.on_char("r", &t, &w));
        assert_eq!(v.selected(), Some(child(&t, ROOT, "README.md")));
        // 大文字でも同じ。一致が無ければ動かない（それでも処理した扱い）
        assert!(v.on_char("S", &t, &w));
        assert_eq!(v.selected(), Some(child(&t, ROOT, "src")));
        assert!(v.on_char("z", &t, &w));
        assert_eq!(v.selected(), Some(child(&t, ROOT, "src")));
        // 制御文字・空は処理しない
        assert!(!v.on_char("\u{8}", &t, &w));
        assert!(!v.on_char("", &t, &w));
        // 何も選んでいなければルートの子から
        let mut v2 = view(&t);
        assert!(v2.on_char("s", &t, &w));
        assert_eq!(v2.selected(), Some(child(&t, ROOT, "src")));
    }

    #[test]
    fn tv17_wheel_scrolls_lines_and_keeps_the_selection() {
        let t = mk_files(1000);
        let mut v = view(&t);
        let w = FakeWindow::default();
        press(&mut v, &t, &w, key::DOWN);
        let out = v.on_mouse(&wheel(-120, false, 10.0), Some(&t), &w);
        assert!(out.handled && out.action.is_none());
        assert_eq!(v.scroll_top(), 3);
        assert_eq!(v.selected(), Some(ROOT));
        v.on_mouse(&wheel(120, false, 10.0), Some(&t), &w);
        assert_eq!(v.scroll_top(), 0);
        v.on_mouse(&wheel(120, false, 10.0), Some(&t), &w);
        assert_eq!(v.scroll_top(), 0);
        // 領域の外・横ホイールは処理しない
        let out = v.on_mouse(&wheel(-120, false, 500.0), Some(&t), &w);
        assert!(!out.handled);
        let out = v.on_mouse(&wheel(-120, true, 10.0), Some(&t), &w);
        assert!(!out.handled);
        assert_eq!(v.scroll_top(), 0);
        // WHEEL_PAGESCROLL は 1 ページ
        w.wheel_lines.set(u32::MAX);
        v.on_mouse(&wheel(-120, false, 10.0), Some(&t), &w);
        assert_eq!(v.scroll_top(), VIS - 1);
        // 1 行ぶんより細かいホイールは端数をためる
        w.wheel_lines.set(3);
        let mut v = view(&t);
        for _ in 0..4 {
            v.on_mouse(&wheel(-30, false, 10.0), Some(&t), &w);
        }
        assert_eq!(v.scroll_top(), 3);
    }

    #[test]
    fn tv18_thumb_drag_and_track_click() {
        let t = mk_files(1000); // 1001 行
        let mut v = view(&t);
        let w = FakeWindow::default();
        let max = 1001 - VIS;
        let tr = v.track();
        assert_eq!(tr.w, BAR_W);
        assert_eq!(tr.right(), RECT.right());
        let th = v.thumb();
        assert!(th.h >= THUMB_MIN && th.h < tr.h);
        // つまみを押す → ドラッグ開始・キャプチャ
        let grab = 3.0;
        let out = click(&mut v, &t, &w, MouseKind::Down, tr.x + 2.0, th.y + grab);
        assert!(out.handled && out.action.is_none());
        assert!(v.is_dragging());
        assert!(w.captured.get());
        let span = tr.h - th.h;
        // 中ほどへ
        click(
            &mut v,
            &t,
            &w,
            MouseKind::Move,
            tr.x + 2.0,
            tr.y + span / 2.0 + grab,
        );
        assert_eq!(v.scroll_top(), (max as f32 / 2.0).round() as usize);
        // 領域の外へ出ても追従する（下端で止まる）
        let out = click(&mut v, &t, &w, MouseKind::Move, 900.0, 5000.0);
        assert!(out.handled);
        assert_eq!(v.scroll_top(), max);
        click(&mut v, &t, &w, MouseKind::Move, 900.0, -100.0);
        assert_eq!(v.scroll_top(), 0);
        let out = click(&mut v, &t, &w, MouseKind::Up, 900.0, -100.0);
        assert!(out.handled);
        assert!(!v.is_dragging());
        assert!(!w.captured.get());
        // 溝のクリックは 1 ページ
        let th = v.thumb();
        click(
            &mut v,
            &t,
            &w,
            MouseKind::Down,
            tr.x + 2.0,
            th.bottom() + 20.0,
        );
        assert_eq!(v.scroll_top(), VIS - 1);
        assert!(!v.is_dragging());
        let th = v.thumb();
        click(&mut v, &t, &w, MouseKind::Down, tr.x + 2.0, th.y - 2.0);
        assert_eq!(v.scroll_top(), 0);
        // 行は選ばれない
        assert_eq!(v.selected(), None);
    }

    #[test]
    fn tv19_names_are_escaped_for_display() {
        let t = mk(&[("a\u{202E}b.txt", false)]);
        let mut v = view(&t);
        let ops = paint(&mut v, Some(&t));
        let all = texts(&ops);
        assert!(all.iter().any(|(s, _)| s.contains("\\u{202E}")));
        assert!(all.iter().all(|(s, _)| !s.contains('\u{202E}')));
        let p = v.probe(&t, false, 0, "none", 0);
        assert_eq!(p.rows[1].name, "a\\u{202E}b.txt");
    }

    #[test]
    fn tv20_selection_kind() {
        let t = mk(&[("a", false)]);
        let mut v = view(&t);
        assert_eq!(v.selection_kind(), TreeSel::None);
        assert!(v.select(ROOT, &t));
        assert_eq!(v.selection_kind(), TreeSel::Root);
        assert!(v.select(child(&t, ROOT, "a"), &t));
        assert_eq!(v.selection_kind(), TreeSel::Item);
        v.clear();
        assert_eq!(v.selection_kind(), TreeSel::None);
    }

    #[test]
    fn tv21_hover_on_the_root_row_shows_the_full_path_and_leave_hides_it() {
        let t = mk(&[("a", false)]);
        let mut v = view(&t);
        let w = FakeWindow::default();
        let on_root = (name_x(0), row_mid(0));
        let shown = |v: &mut TreeView| has_text(&paint(v, Some(&t)), r"C:\ws", LIGHT.chrome_fg);
        // 動き → track_mouse（1 回だけ）
        click(&mut v, &t, &w, MouseKind::Move, on_root.0, on_root.1);
        click(&mut v, &t, &w, MouseKind::Move, on_root.0 + 5.0, on_root.1);
        assert_eq!(w.track_mouse_calls(), vec![true]);
        assert!(!shown(&mut v));
        // 別の行の Hover では出ない
        click(&mut v, &t, &w, MouseKind::Hover, name_x(1), row_mid(1));
        assert!(!shown(&mut v));
        w.invalidations.borrow_mut().clear();
        let out = click(&mut v, &t, &w, MouseKind::Hover, on_root.0, on_root.1);
        assert!(out.handled);
        assert!(!w.invalidations.borrow().is_empty());
        assert!(shown(&mut v));
        // Leave で消え、消した矩形を無効化する
        w.invalidations.borrow_mut().clear();
        click(&mut v, &t, &w, MouseKind::Leave, 0.0, 0.0);
        assert!(!w.invalidations.borrow().is_empty());
        assert!(!shown(&mut v));
        // 別の行へ動くと消える
        click(&mut v, &t, &w, MouseKind::Hover, on_root.0, on_root.1);
        assert!(shown(&mut v));
        click(&mut v, &t, &w, MouseKind::Move, name_x(1), row_mid(1));
        assert!(!shown(&mut v));
        // クリックでも消える
        click(&mut v, &t, &w, MouseKind::Hover, on_root.0, on_root.1);
        click(&mut v, &t, &w, MouseKind::Down, on_root.0, on_root.1);
        assert!(!shown(&mut v));
    }

    #[test]
    fn tv21b_tooltip_path_is_escaped_and_drops_the_verbatim_prefix() {
        let t = Tree::new(PathBuf::from("\\\\?\\C:\\w\u{202E}s"));
        let mut v = view(&t);
        let w = FakeWindow::default();
        click(&mut v, &t, &w, MouseKind::Hover, name_x(0), row_mid(0));
        let all = texts(&paint(&mut v, Some(&t)));
        assert!(all.iter().any(|(s, _)| s == "C:\\w\\u{202E}s"));
    }

    /// 100 ファイルの後ろにフォルダ `d`（フォルダは先なので行 1。画面の上へスクロールアウト）がある木と、
    /// 画面内の選択。
    fn tv22_setup() -> (Tree, TreeView, NodeId, f32) {
        let names = files(100);
        let mut kids: Vec<(&str, bool)> = names.iter().map(|s| (s.as_str(), false)).collect();
        kids.push(("d", true));
        let t = mk(&kids);
        let mut v = view(&t);
        let sel = child(&t, ROOT, "f0050");
        assert!(v.select(sel, &t));
        assert!(v.scroll_top() > 1);
        let y = v.row_rect(sel).expect("on screen").y;
        (t, v, sel, y)
    }

    const FIVE: [(&str, bool); 5] = [
        ("1", false),
        ("2", false),
        ("3", false),
        ("4", false),
        ("5", false),
    ];

    #[test]
    fn tv22_load_result_above_the_selection_keeps_it_on_screen_rebuild_rows() {
        let (mut t, mut v, sel, y) = tv22_setup();
        let d = child(&t, ROOT, "d");
        load(&mut t, d, &FIVE);
        v.rebuild_rows(&t);
        assert_eq!(v.selected(), Some(sel));
        assert_eq!(v.row_count(), 1 + 1 + 5 + 100);
        assert_eq!(v.row_rect(sel).map(|r| r.y), Some(y));
    }

    #[test]
    fn tv22_load_result_above_the_selection_keeps_it_on_screen_rebuild_range() {
        let (mut t, mut v, sel, y) = tv22_setup();
        let d = child(&t, ROOT, "d");
        load(&mut t, d, &FIVE);
        v.rebuild_range(&t, d);
        assert_eq!(v.selected(), Some(sel));
        assert_eq!(v.row_count(), 1 + 1 + 5 + 100);
        assert_eq!(v.row_rect(sel).map(|r| r.y), Some(y));
        assert_eq!(v.rows[1].node, d);
        assert_eq!(v.rows[2].depth, 2);
    }

    // ---- 追加 ----

    #[test]
    fn rebuild_range_replaces_only_the_subtree() {
        let mut t = tree_d();
        let d = child(&t, ROOT, "d");
        let mut v = view(&t);
        assert_eq!(v.row_count(), 4);
        let before: Vec<RowRef> = v.rows.clone();
        // 折りたたむ
        t.set_expanded(d, false);
        v.rebuild_range(&t, d);
        assert_eq!(v.row_count(), 3);
        assert_eq!(v.rows[0], before[0]);
        assert_eq!(v.rows[2], before[3]);
        // 行が無い状態からでも全体を作り直す
        let mut empty = TreeView::new();
        empty.set_rect(RECT);
        empty.rebuild_range(&t, ROOT);
        assert_eq!(empty.row_count(), 3);
    }

    #[test]
    fn collapsing_a_parent_of_the_selection_drops_it() {
        let mut t = tree_d();
        let d = child(&t, ROOT, "d");
        let x = child(&t, d, "x");
        let mut v = view(&t);
        v.select(x, &t);
        t.set_expanded(d, false);
        v.rebuild_rows(&t);
        assert_eq!(v.selected(), None);
        assert_eq!(v.selection_kind(), TreeSel::None);
    }

    #[test]
    fn remap_follows_the_selection_to_its_new_id() {
        let t = mk(&[("a", false), ("b", false)]);
        let mut v = view(&t);
        let b = child(&t, ROOT, "b");
        v.select(b, &t);
        // 作り直しで番号が入れ替わった想定：b（2）→ 1、a（1）→ 2
        let remap = vec![0, 2, 1];
        v.remap(&remap, &t);
        assert_eq!(v.selected(), Some(1));
        // 落とされた項目の選択は消える
        let remap = vec![0, u32::MAX, u32::MAX];
        v.remap(&remap, &t);
        assert_eq!(v.selected(), None);
    }

    #[test]
    fn select_reveal_and_row_rect() {
        let t = mk_files(200);
        let mut v = view(&t);
        let last = child(&t, ROOT, "f0199");
        assert_eq!(v.row_rect(last), None);
        assert!(v.reveal(last));
        assert_eq!(v.scroll_top(), 201 - VIS);
        let r = v.row_rect(last).unwrap();
        assert_eq!(r.h, ROW_H);
        assert_eq!(r.x, RECT.x);
        assert_eq!(r.w, RECT.w - BAR_W);
        assert!(r.bottom() <= RECT.bottom());
        assert!(v.row_rect(ROOT).is_none());
        assert!(v.select(ROOT, &t));
        assert_eq!(v.scroll_top(), 0);
        assert!(v.row_rect(ROOT).is_some());
        // 見える行が無い項目
        let mut t2 = tree_d();
        let d = child(&t2, ROOT, "d");
        let x = child(&t2, d, "x");
        t2.set_expanded(d, false);
        let mut v2 = view(&t2);
        assert!(!v2.select(x, &t2));
        assert!(!v2.reveal(x));
        assert_eq!(v2.selected(), None);
    }

    #[test]
    fn modified_and_other_keys_are_not_handled() {
        let t = mk(&[("a", false)]);
        let mut v = view(&t);
        let w = FakeWindow::default();
        let mut e = kev(key::DOWN);
        e.ctrl = true;
        assert_eq!(v.on_key(&e, &t, &w), TreeInput::default());
        let mut e = kev(key::DOWN);
        e.alt = true;
        assert_eq!(v.on_key(&e, &t, &w), TreeInput::default());
        let mut e = kev(key::DOWN);
        e.composing = true;
        assert_eq!(v.on_key(&e, &t, &w), TreeInput::default());
        assert_eq!(press(&mut v, &t, &w, 0x41), TreeInput::default());
        assert_eq!(v.selected(), None);
        // Shift は無視する
        let mut e = kev(key::DOWN);
        e.shift = true;
        assert!(v.on_key(&e, &t, &w).handled);
        assert_eq!(v.selected(), Some(ROOT));
    }

    #[test]
    fn selection_changes_invalidate_the_own_rect() {
        let t = mk(&[("a", false)]);
        let mut v = view(&t);
        let w = FakeWindow::default();
        press(&mut v, &t, &w, key::DOWN);
        assert_eq!(*w.invalidations.borrow(), vec![Some(RECT)]);
        w.invalidations.borrow_mut().clear();
        press(&mut v, &t, &w, key::UP); // 動かない
        assert!(w.invalidations.borrow().is_empty());
    }

    #[test]
    fn scrollbar_only_when_rows_exceed_the_view() {
        let t = mk_files(10);
        let mut v = view(&t);
        assert!(!v.has_bar());
        let ops = paint(&mut v, Some(&t));
        assert!(
            !ops.iter()
                .any(|o| matches!(o, DrawOp::FillRect { c, .. } if *c == LIGHT.line_number))
        );
        // バーが無いので右端のクリックは行の選択
        let w = FakeWindow::default();
        click(
            &mut v,
            &t,
            &w,
            MouseKind::Down,
            RECT.right() - 2.0,
            row_mid(1),
        );
        assert!(v.selected().is_some());
        let t = mk_files(100);
        let mut v = view(&t);
        let ops = paint(&mut v, Some(&t));
        let thumb = v.thumb();
        assert!(ops.contains(&DrawOp::FillRect {
            r: thumb,
            c: LIGHT.line_number
        }));
    }

    #[test]
    fn selected_row_is_filled_and_empty_area_click_keeps_the_selection() {
        let t = mk(&[("a", false), ("b", false)]);
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.select(child(&t, ROOT, "a"), &t);
        let ops = paint(&mut v, Some(&t));
        let bg = RectDip {
            x: RECT.x,
            y: RECT.y + ROW_H,
            w: RECT.w,
            h: ROW_H,
        };
        assert!(ops.contains(&DrawOp::FillRect {
            r: bg,
            c: LIGHT.tree_selected_bg
        }));
        let out = click(&mut v, &t, &w, MouseKind::Down, 50.0, 400.0);
        assert!(out.handled && out.action.is_none());
        assert_eq!(v.selected(), Some(child(&t, ROOT, "a")));
        // 領域の外は処理しない
        let out = click(&mut v, &t, &w, MouseKind::Down, 300.0, 100.0);
        assert!(!out.handled);
    }

    #[test]
    fn long_names_are_cut_with_an_ellipsis_to_fit() {
        let t = mk(&[("a_very_long_file_name_that_does_not_fit.txt", false)]);
        let mut v = view(&t);
        let ops = paint(&mut v, Some(&t));
        let name = texts(&ops)
            .into_iter()
            .find(|(s, _)| s.starts_with("a_very"))
            .unwrap()
            .0;
        assert!(name.ends_with('…'));
        // 描画器は 1 文字 7 DIP：名前の位置から右端までに収まる
        let avail = RECT.right() - (RECT.x + PAD_X + INDENT + EXPANDER_W);
        assert!(name.chars().count() as f32 * 7.0 <= avail);
        assert!(name.chars().count() > 10);
    }

    #[test]
    fn clear_forgets_everything_and_probe_reports_visible_rows() {
        let mut t = mk(&[("d", true), ("f", false)]);
        let d = child(&t, ROOT, "d");
        load(&mut t, d, &[("x", false)]);
        t.set_expanded(d, false);
        let mut v = view(&t);
        v.select(d, &t);
        let p = v.probe(&t, true, 7, "building", 3);
        assert_eq!(p.root.as_deref(), Some("ws"));
        assert_eq!(p.rows.len(), 3);
        assert_eq!(p.selected, Some(1));
        assert_eq!(p.scroll, 0);
        assert_eq!(p.rect, RECT);
        assert_eq!(p.row_h, ROW_H);
        assert_eq!(
            (p.listings, p.index, p.index_len, p.focus),
            (7, "building", 3, true)
        );
        let r = &p.rows[1];
        assert_eq!(
            (r.name.as_str(), r.depth, r.kind, r.state),
            ("d", 1, "dir", "loaded")
        );
        assert!(!r.expanded);
        assert_eq!(r.y, RECT.y + ROW_H);
        assert_eq!(p.rows[2].kind, "file");
        assert_eq!(p.rows[2].state, "none");
        assert!(p.rows[0].expanded);
        v.clear();
        assert_eq!(v.row_count(), 0);
        assert_eq!(v.selected(), None);
        assert_eq!(v.scroll_top(), 0);
        assert!(!v.is_dragging());
    }

    #[test]
    fn set_rect_clamps_the_scroll() {
        let t = mk_files(100);
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.on_mouse(&wheel(-120 * 50, false, 10.0), Some(&t), &w);
        assert_eq!(v.scroll_top(), 101 - VIS);
        let mut big = RECT;
        big.h = 2400.0;
        v.set_rect(big);
        assert_eq!(v.scroll_top(), 0);
        assert_eq!(v.rect(), big);
        assert!(v.contains(pt(10.0, 100.0)));
        assert!(!v.contains(pt(10.0, 10.0)));
    }

    // ---- TN01〜TN20（単位 #9：specs/009-tree-file-ops/contracts/ui-app-fileops.md §3） ----

    use ulide_platform::ui::{Clause, Composition};

    const VK_V: u16 = 0x56;

    /// ルート `ws` ＋ `src/`（展開済み。子 `lib.rs`・`main.rs`）・`b.txt`・`.gitignore`・`a.tar.gz`。
    fn mk_ws() -> Tree {
        let mut t = mk(&[
            ("src", true),
            ("b.txt", false),
            (".gitignore", false),
            ("a.tar.gz", false),
        ]);
        let src = child(&t, ROOT, "src");
        load(&mut t, src, &[("lib.rs", false), ("main.rs", false)]);
        t
    }

    fn ekey(vk: u16, ctrl: bool, shift: bool) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl,
            shift,
            alt: false,
            repeat: false,
            composing: false,
        }
    }

    fn typ(v: &mut TreeView, t: &Tree, w: &FakeWindow, s: &str) {
        assert!(v.on_char(s, t, w));
    }

    fn ed_text(v: &TreeView) -> String {
        v.editing.as_ref().unwrap().input.text().to_string()
    }

    fn probe_of(v: &TreeView, t: &Tree) -> TreeProbe {
        v.probe(t, true, 0, "none", 0)
    }

    fn paint_ed(v: &mut TreeView, t: &Tree) -> Vec<DrawOp> {
        let mut r = RecordingRenderer::new();
        v.paint_with(&mut r, &MonoShaper, Some(t), &LIGHT, true);
        r.ops
    }

    fn strokes_of(ops: &[DrawOp], c: Color) -> Vec<RectDip> {
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::StrokeRect { r, c: col, .. } if *col == c => Some(*r),
                _ => None,
            })
            .collect()
    }

    fn rclick(x: f32, y: f32) -> MouseEvent {
        MouseEvent {
            button: MouseButton::Right,
            ..me(MouseKind::Down, x, y)
        }
    }

    #[test]
    fn tn01_begin_new_inserts_a_temporary_row_after_the_folder() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let before = v.row_count();
        assert!(v.begin_new(src, NodeKind::File, &t));
        assert!(v.is_editing());
        assert_eq!(
            v.editing_target(),
            Some(EditTarget::NewFile { parent: src })
        );
        assert_eq!(v.row_count(), before + 1);
        assert_eq!(
            v.rows[2],
            RowRef {
                node: src,
                depth: 2,
                flags: F_EDIT
            }
        );
        assert_eq!(ed_text(&v), "");
        let p = probe_of(&v, &t);
        assert_eq!(p.op, "editing");
        let e = p.editing.expect("editing");
        assert_eq!((e.kind, e.chars, e.sel), ("new_file", 0, (0, 0)));
        assert_eq!(e.y, RECT.y + 2.0 * ROW_H);
        assert_eq!(p.rows[2].name, "", "入力した名前は probe に載せない");
        // 仮の行は項目の行ではない：src の行は 1 のまま
        assert_eq!(v.row_of(src), Some(1));
        // フォルダの新規
        assert!(v.begin_new(src, NodeKind::Dir, &t));
        assert_eq!(probe_of(&v, &t).editing.map(|e| e.kind), Some("new_folder"));
        assert_eq!(v.row_count(), before + 1, "仮の行は常に 1 つ");
        // ファイルの下・ルートの名前変更は始めない
        let main = child(&t, src, "main.rs");
        assert!(!v.begin_new(main, NodeKind::File, &t));
        assert!(!v.is_editing());
        assert!(!v.begin_rename(ROOT, &t));
        assert_eq!(v.row_count(), before);
    }

    #[test]
    fn tn02_enter_commits_and_keeps_the_input_until_the_app_ends_it() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.begin_new(src, NodeKind::File, &t);
        typ(&mut v, &t, &w, "new.rs");
        let out = press(&mut v, &t, &w, 0x0D);
        assert_eq!(
            out,
            TreeInput::handled(Some(TreeAction::CommitName {
                target: EditTarget::NewFile { parent: src },
                name: "new.rs".into()
            }))
        );
        assert!(v.is_editing());
        assert_eq!(v.rows[2].flags, F_EDIT);
        assert_eq!(ed_text(&v), "new.rs");
        v.end_edit();
        assert!(!v.is_editing());
        assert!(v.rows.iter().all(|r| !r.is_edit()));
    }

    #[test]
    fn tn03_escape_cancels_and_removes_the_row() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let w = FakeWindow::default();
        let before = v.row_count();
        v.begin_new(src, NodeKind::File, &t);
        typ(&mut v, &t, &w, "x");
        let out = press(&mut v, &t, &w, 0x1B);
        assert_eq!(out, TreeInput::handled(Some(TreeAction::CancelName)));
        assert!(!v.is_editing());
        assert_eq!(v.row_count(), before);
        assert!(probe_of(&v, &t).editing.is_none());
        assert_eq!(probe_of(&v, &t).op, "none");
        // 入力中でなければ Esc はツリーのものではない
        assert_eq!(press(&mut v, &t, &w, 0x1B), TreeInput::default());
    }

    #[test]
    fn tn04_begin_rename_fills_the_name_and_selects_the_stem() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let main = child(&t, src, "main.rs");
        let mut v = view(&t);
        let before = v.row_count();
        assert!(v.begin_rename(main, &t));
        assert_eq!(ed_text(&v), "main.rs");
        assert_eq!(v.editing_target(), Some(EditTarget::Rename { node: main }));
        assert_eq!(v.row_count(), before, "名前変更は行を足さない");
        let e = probe_of(&v, &t).editing.unwrap();
        assert_eq!((e.kind, e.chars, e.sel), ("rename", 7, (0, 4)));
        assert_eq!(e.y, RECT.y + 3.0 * ROW_H);
    }

    #[test]
    fn tn05_initial_selection_table() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let cases = [
            (child(&t, ROOT, "a.tar.gz"), (0, 5)),
            (child(&t, ROOT, ".gitignore"), (0, 10)),
            (src, (0, 3)),
            (child(&t, ROOT, "b.txt"), (0, 1)),
        ];
        for (node, sel) in cases {
            let mut v = view(&t);
            assert!(v.begin_rename(node, &t));
            assert_eq!(
                probe_of(&v, &t).editing.unwrap().sel,
                sel,
                "{}",
                t.name(node)
            );
        }
    }

    #[test]
    fn tn06_unchanged_rename_is_cancelled_on_blur() {
        let t = mk_ws();
        let main = child(&t, child(&t, ROOT, "src"), "main.rs");
        let mut v = view(&t);
        v.begin_rename(main, &t);
        assert_eq!(v.commit_on_blur(), Some(TreeAction::CancelName));
        assert!(!v.is_editing());
        // 変えれば確定
        v.begin_rename(main, &t);
        let w = FakeWindow::default();
        typ(&mut v, &t, &w, "x"); // 選択（main）を置き換える
        assert_eq!(ed_text(&v), "x.rs");
        assert_eq!(
            v.commit_on_blur(),
            Some(TreeAction::CommitName {
                target: EditTarget::Rename { node: main },
                name: "x.rs".into()
            })
        );
        assert!(v.is_editing(), "確定の結果が来るまで入力は残す");
        // 入力中でなければ何もない
        v.end_edit();
        assert_eq!(v.commit_on_blur(), None);
    }

    #[test]
    fn tn07_empty_new_name_is_cancelled_on_blur() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let before = v.row_count();
        v.begin_new(src, NodeKind::Dir, &t);
        assert_eq!(v.commit_on_blur(), Some(TreeAction::CancelName));
        assert!(!v.is_editing());
        assert_eq!(v.row_count(), before);
    }

    #[test]
    fn tn08_non_empty_new_name_is_committed_on_blur() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.begin_new(src, NodeKind::File, &t);
        typ(&mut v, &t, &w, "x");
        assert_eq!(
            v.commit_on_blur(),
            Some(TreeAction::CommitName {
                target: EditTarget::NewFile { parent: src },
                name: "x".into()
            })
        );
        assert!(v.is_editing());
    }

    #[test]
    fn tn09_editing_never_collapses_expands_or_opens() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let main = child(&t, src, "main.rs");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.begin_rename(main, &t);
        // ←：入力欄のキャレット（選択の先頭へ）。折りたたみ・親への移動はしない
        let out = press(&mut v, &t, &w, key::LEFT);
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.editing.as_ref().unwrap().input.caret(), 0);
        for vk in [
            key::RIGHT,
            key::DOWN,
            key::UP,
            key::HOME,
            key::END,
            key::NEXT,
        ] {
            let out = press(&mut v, &t, &w, vk);
            assert!(out.handled && out.action.is_none(), "{vk:#x}");
        }
        assert_eq!(v.selected(), None, "選択は動かない");
        // ▸ のクリック・ダブルクリック
        let out = click(&mut v, &t, &w, MouseKind::Down, exp_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(None));
        let out = click(
            &mut v,
            &t,
            &w,
            MouseKind::DoubleClick,
            name_x(1),
            row_mid(4),
        );
        assert_eq!(out, TreeInput::handled(None));
        let out = click(
            &mut v,
            &t,
            &w,
            MouseKind::DoubleClick,
            name_x(1),
            row_mid(1),
        );
        assert_eq!(out, TreeInput::handled(None));
        assert!(v.is_editing());
        // 入力が終われば従来どおり
        v.end_edit();
        let out = click(&mut v, &t, &w, MouseKind::Down, exp_x(1), row_mid(1));
        assert_eq!(out, TreeInput::handled(Some(TreeAction::Collapse(src))));
    }

    #[test]
    fn tn10_input_is_limited_to_255_chars() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.begin_new(src, NodeKind::File, &t);
        typ(&mut v, &t, &w, &"a".repeat(256));
        assert_eq!(ed_text(&v).chars().count(), 255);
        typ(&mut v, &t, &w, "b");
        assert_eq!(ed_text(&v).chars().count(), 255);
        assert_eq!(probe_of(&v, &t).editing.unwrap().chars, 255);
        // 貼り付け
        v.end_edit();
        v.begin_new(src, NodeKind::File, &t);
        *w.clipboard.text.borrow_mut() = Some("あ".repeat(256));
        let out = v.on_key(&ekey(VK_V, true, false), &t, &w);
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(ed_text(&v).chars().count(), 255);
    }

    #[test]
    fn tn11_enter_during_ime_composition_belongs_to_the_ime() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.begin_new(src, NodeKind::File, &t);
        let comp = ImeEvent::Composition(Composition {
            text: "にほん".into(),
            clauses: vec![Clause {
                range: 0..9,
                target: true,
            }],
            cursor: 9,
        });
        assert!(v.on_ime(&comp));
        // 変換中：フラグが無くても、入力が変換中なら確定しない
        let out = press(&mut v, &t, &w, 0x0D);
        assert_eq!(out, TreeInput::handled(None));
        let mut e = ekey(0x0D, false, false);
        e.composing = true;
        assert_eq!(v.on_key(&e, &t, &w), TreeInput::handled(None));
        assert_eq!(ed_text(&v), "");
        assert!(v.is_editing());
        // 確定の通知で入力に入り、次の Enter が名前の確定
        assert!(v.on_ime(&ImeEvent::Commit("日本".into())));
        assert_eq!(ed_text(&v), "日本");
        let out = press(&mut v, &t, &w, 0x0D);
        assert_eq!(
            out.action,
            Some(TreeAction::CommitName {
                target: EditTarget::NewFile { parent: src },
                name: "日本".into()
            })
        );
        // 名前入力中でなければ IME は受けない
        v.end_edit();
        assert!(!v.on_ime(&comp));
    }

    #[test]
    fn tn12_restore_edit_reopens_with_the_text_and_focus_in_the_input() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let main = child(&t, src, "main.rs");
        let mut v = view(&t);
        let w = FakeWindow::default();
        assert!(v.restore_edit(EditTarget::Rename { node: main }, "a:b", &t));
        assert!(v.is_editing());
        assert_eq!(ed_text(&v), "a:b");
        assert_eq!(v.editing_target(), Some(EditTarget::Rename { node: main }));
        // 入力にフォーカスがある：文字は入力へ（頭文字ジャンプにならない）
        typ(&mut v, &t, &w, "x");
        assert_eq!(ed_text(&v), "a:bx");
        assert_eq!(v.selected(), None);
        // 未変更の判定は元の名前との比較
        assert!(matches!(
            v.commit_on_blur(),
            Some(TreeAction::CommitName { .. })
        ));
        // 新規
        assert!(v.restore_edit(EditTarget::NewFile { parent: src }, "bad/name", &t));
        assert_eq!(ed_text(&v), "bad/name");
        assert_eq!(v.rows[2].flags, F_EDIT);
        // 消えた対象は戻せない
        assert!(!v.restore_edit(EditTarget::Rename { node: 9999 }, "x", &t));
        assert!(!v.is_editing());
    }

    #[test]
    fn tn13_paint_draws_the_input_in_the_edit_row_with_a_focus_border() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.begin_new(src, NodeKind::File, &t);
        typ(&mut v, &t, &w, "new.rs");
        let ops = paint_ed(&mut v, &t);
        let ir = v.input_rect().expect("見えている");
        assert_eq!(ir.y, RECT.y + 2.0 * ROW_H);
        assert_eq!(ir.x, RECT.x + PAD_X + 2.0 * INDENT + EXPANDER_W);
        assert_eq!(strokes_of(&ops, LIGHT.focus_border), vec![ir]);
        assert!(
            ops.iter()
                .any(|o| matches!(o, DrawOp::DrawShaped { text, .. } if text == "new.rs"))
        );
        // ほかの行は従来どおり
        assert!(has_text(&ops, "src", LIGHT.chrome_fg));
        assert!(has_text(&ops, "main.rs", LIGHT.chrome_fg));
        assert!(has_text(&ops, "b.txt", LIGHT.chrome_fg));
        // 名前変更：その行の名前は文字ではなく入力で描く
        v.end_edit();
        let main = child(&t, src, "main.rs");
        v.begin_rename(main, &t);
        let ops = paint_ed(&mut v, &t);
        assert!(!has_text(&ops, "main.rs", LIGHT.chrome_fg));
        assert!(has_text(&ops, "lib.rs", LIGHT.chrome_fg));
        assert_eq!(
            strokes_of(&ops, LIGHT.focus_border),
            vec![v.input_rect().unwrap()]
        );
        assert_eq!(v.input_rect().unwrap().y, RECT.y + 3.0 * ROW_H);
        // 入力が無ければ枠は無い
        v.end_edit();
        let ops = paint_ed(&mut v, &t);
        assert!(strokes_of(&ops, LIGHT.focus_border).is_empty());
    }

    #[test]
    fn tn14_deleting_rows_show_the_deleting_label() {
        let mut t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let ops = paint_ed(&mut v, &t);
        assert!(!texts(&ops).iter().any(|(s, _)| s.contains("削除中…")));
        t.set_deleting(src, true);
        let ops = paint_ed(&mut v, &t);
        assert!(has_text(&ops, "src 削除中…", LIGHT.line_number));
        assert!(
            has_text(&ops, "b.txt", LIGHT.chrome_fg),
            "ほかの行は従来どおり"
        );
        let n = texts(&ops)
            .iter()
            .filter(|(s, _)| s.contains("削除中…"))
            .count();
        assert_eq!(n, 1);
        let p = probe_of(&v, &t);
        assert_eq!(p.rows[1].state, "deleting");
        assert_eq!(p.rows[2].state, "none");
        t.set_deleting(src, false);
        let ops = paint_ed(&mut v, &t);
        assert!(has_text(&ops, "src", LIGHT.chrome_fg));
        assert_eq!(probe_of(&v, &t).rows[1].state, "loaded");
    }

    #[test]
    fn tn15_right_click_on_a_row_selects_it_and_asks_for_the_menu() {
        let t = mk_ws();
        let main = child(&t, child(&t, ROOT, "src"), "main.rs");
        let mut v = view(&t);
        let w = FakeWindow::default();
        let (x, y) = (name_x(2), row_mid(3));
        let out = v.on_mouse(&rclick(x, y), Some(&t), &w);
        assert_eq!(
            out,
            TreeInput::handled(Some(TreeAction::ContextMenu(pt(x, y))))
        );
        assert_eq!(v.selected(), Some(main));
        // フォルダの行（展開記号の上でも展開しない）
        let out = v.on_mouse(&rclick(exp_x(1), row_mid(1)), Some(&t), &w);
        assert_eq!(
            out.action,
            Some(TreeAction::ContextMenu(pt(exp_x(1), row_mid(1))))
        );
        assert_eq!(v.selected(), Some(child(&t, ROOT, "src")));
        // 左の押下は従来どおりメニューを出さない
        let out = click(&mut v, &t, &w, MouseKind::Down, name_x(1), row_mid(4));
        assert_eq!(out.action, None);
    }

    #[test]
    fn tn16_right_click_on_empty_space_selects_the_root() {
        let t = mk_ws();
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.select(child(&t, ROOT, "b.txt"), &t);
        let (x, y) = (100.0, row_mid(20));
        let out = v.on_mouse(&rclick(x, y), Some(&t), &w);
        assert_eq!(
            out,
            TreeInput::handled(Some(TreeAction::ContextMenu(pt(x, y))))
        );
        assert_eq!(v.selected(), Some(ROOT));
        assert_eq!(v.selection_kind(), TreeSel::Root);
        // ツリーの外は処理しない
        let out = v.on_mouse(&rclick(500.0, 100.0), Some(&t), &w);
        assert_eq!(out, TreeInput::default());
        // ワークスペースなしではメニューなし
        let out = v.on_mouse(&rclick(10.0, 100.0), None, &w);
        assert_eq!(out, TreeInput::default());
    }

    #[test]
    fn tn17_shift_f10_and_apps_key_open_the_menu_at_the_row_bottom_left() {
        let t = mk_ws();
        let main = child(&t, child(&t, ROOT, "src"), "main.rs");
        let mut v = view(&t);
        let w = FakeWindow::default();
        assert!(v.select(main, &t));
        let rr = v.row_rect(main).unwrap();
        let want = Some(TreeAction::ContextMenu(pt(rr.x, rr.bottom())));
        assert_eq!(rr.bottom(), RECT.y + 4.0 * ROW_H);
        let out = v.on_key(&ekey(0x79, false, true), &t, &w);
        assert_eq!(out, TreeInput::handled(want.clone()));
        let out = v.on_key(&ekey(0x5D, false, false), &t, &w);
        assert_eq!(out, TreeInput::handled(want));
        assert_eq!(v.selected(), Some(main));
        // Shift の無い F10 は処理しない
        assert_eq!(
            v.on_key(&ekey(0x79, false, false), &t, &w),
            TreeInput::default()
        );
        // 選択なし：ルートを選んでその行の左下
        let mut v2 = view(&t);
        let out = v2.on_key(&ekey(0x5D, false, false), &t, &w);
        assert_eq!(v2.selected(), Some(ROOT));
        assert_eq!(
            out.action,
            Some(TreeAction::ContextMenu(pt(RECT.x, RECT.y + ROW_H)))
        );
    }

    #[test]
    fn tn17b_menu_key_reveals_a_scrolled_off_selection() {
        let t = mk_files(100);
        let mut v = view(&t);
        let w = FakeWindow::default();
        let last = child(&t, ROOT, "f0099");
        assert!(v.select(last, &t));
        v.on_mouse(&wheel(120 * 200, false, 10.0), Some(&t), &w); // 先頭へ
        assert_eq!(v.scroll_top(), 0);
        let out = v.on_key(&ekey(0x5D, false, false), &t, &w);
        let rr = v.row_rect(last).expect("見える位置へ出した");
        assert_eq!(
            out.action,
            Some(TreeAction::ContextMenu(pt(rr.x, rr.bottom())))
        );
    }

    #[test]
    fn tn18_no_context_menu_while_editing() {
        let t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        let w = FakeWindow::default();
        v.begin_new(src, NodeKind::File, &t);
        let ir = v.input_rect().unwrap();
        // 入力の上
        let out = v.on_mouse(&rclick(ir.x + 10.0, ir.y + 5.0), Some(&t), &w);
        assert_eq!(out, TreeInput::handled(None));
        // 入力の外（ほかの行・空白）
        let out = v.on_mouse(&rclick(name_x(1), row_mid(5)), Some(&t), &w);
        assert_eq!(out, TreeInput::handled(None));
        let out = v.on_mouse(&rclick(100.0, row_mid(20)), Some(&t), &w);
        assert_eq!(out, TreeInput::handled(None));
        assert_eq!(v.selected(), None, "選択も変えない");
        // キーのメニューも出さない
        let out = v.on_key(&ekey(0x79, false, true), &t, &w);
        assert_eq!(out, TreeInput::handled(None));
        let out = v.on_key(&ekey(0x5D, false, false), &t, &w);
        assert_eq!(out, TreeInput::handled(None));
        assert!(v.is_editing());
    }

    #[test]
    fn tn19_begin_reveals_the_input_row() {
        let t = mk_files(100);
        let mut v = view(&t);
        let w = FakeWindow::default();
        let f0 = child(&t, ROOT, "f0000");
        v.on_mouse(&wheel(-120 * 200, false, 10.0), Some(&t), &w); // 末尾へ
        assert_eq!(v.scroll_top(), 101 - VIS);
        assert!(v.row_rect(f0).is_none());
        assert!(v.begin_rename(f0, &t));
        assert!(v.input_rect().is_some());
        assert_eq!(v.scroll_top(), 1);
        v.end_edit();
        v.on_mouse(&wheel(-120 * 200, false, 10.0), Some(&t), &w);
        assert!(v.begin_new(ROOT, NodeKind::File, &t));
        assert!(v.input_rect().is_some());
        assert_eq!(v.scroll_top(), 1, "仮の行は先頭の子の位置（1 行目）");
    }

    #[test]
    fn tn20_ime_rects_follow_the_input() {
        let t = mk_ws();
        let main = child(&t, child(&t, ROOT, "src"), "main.rs");
        let mut v = view(&t);
        assert!(v.ime_char_rect(0).is_none() && v.ime_caret_rect().is_none());
        v.begin_rename(main, &t);
        assert!(v.ime_char_rect(0).is_none(), "整形前は None");
        paint_ed(&mut v, &t);
        let ir = v.input_rect().unwrap();
        let c = v.ime_char_rect(0).expect("入力の文字の矩形");
        assert!(c.x >= ir.x && c.x < ir.right() && c.y >= ir.y && c.bottom() <= ir.bottom());
        let c2 = v.ime_char_rect(2).unwrap();
        assert!(c2.x > c.x);
        let cr = v.ime_caret_rect().expect("キャレット");
        assert!(cr.x >= ir.x && cr.x < ir.right());
        v.end_edit();
        assert!(v.ime_char_rect(0).is_none());
    }

    #[test]
    fn edit_row_survives_rebuilds_and_follows_remap() {
        let mut t = mk_ws();
        let src = child(&t, ROOT, "src");
        let mut v = view(&t);
        v.begin_new(src, NodeKind::File, &t);
        v.rebuild_rows(&t);
        assert_eq!(v.rows[2].flags, F_EDIT);
        v.rebuild_range(&t, src);
        assert_eq!(v.rows.iter().filter(|r| r.is_edit()).count(), 1);
        assert_eq!(v.rows[2].flags, F_EDIT);
        // 折りたたまれても仮の行は親の直後
        t.set_expanded(src, false);
        v.rebuild_range(&t, src);
        assert_eq!(v.rows[2].flags, F_EDIT);
        // 作り直し（番号の付け替え）：親が残れば付け替え、落ちれば入力を捨てる
        let n = t.children(ROOT).len() as u32 + 8;
        let mut remap: Vec<u32> = (0..n).collect();
        v.remap(&remap, &t);
        assert_eq!(
            v.editing_target(),
            Some(EditTarget::NewFile { parent: src })
        );
        remap[src as usize] = u32::MAX;
        v.remap(&remap, &t);
        assert!(!v.is_editing());
        assert!(v.rows.iter().all(|r| !r.is_edit()));
        // clear
        v.begin_new(ROOT, NodeKind::File, &t);
        v.set_op("running");
        v.clear();
        assert!(!v.is_editing());
        assert_eq!(v.row_count(), 0);
        assert_eq!(v.op, "none");
    }

    #[test]
    fn probe_op_is_set_by_the_app_unless_editing() {
        let t = mk_ws();
        let mut v = view(&t);
        assert_eq!(probe_of(&v, &t).op, "none");
        v.set_op("confirm");
        assert_eq!(probe_of(&v, &t).op, "confirm");
        v.begin_new(ROOT, NodeKind::File, &t);
        assert_eq!(probe_of(&v, &t).op, "editing");
        v.end_edit();
        assert_eq!(probe_of(&v, &t).op, "confirm");
    }

    // ---- Git 状態装飾（単位 #21：contracts/ui-app.md §3.2） ----

    fn paint_git(
        v: &mut TreeView,
        t: Option<&Tree>,
        theme: &Theme,
        git: Option<&RepoStatus>,
    ) -> Vec<DrawOp> {
        let mut r = RecordingRenderer::new();
        v.paint_with_git(&mut r, &MonoShaper, t, theme, true, git);
        r.ops
    }

    /// 指定した行番号 `row_idx`（画面上 0 始まり）の `DrawText` 命令一覧（`(text, origin.x, color)`）。
    fn row_texts(ops: &[DrawOp], rect_y: f32, row_idx: usize) -> Vec<(String, f32, Color)> {
        let y_lo = rect_y + row_idx as f32 * ROW_H;
        let y_hi = y_lo + ROW_H;
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::DrawText { s, origin, c, .. } if origin.y >= y_lo && origin.y < y_hi => {
                    Some((s.clone(), origin.x, *c))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn git_file_decorations_draw_exact_badges_and_colors() {
        let mut t = mk(&[
            ("src", true),
            ("a_added.rs", false),
            ("c_conflict.rs", false),
            ("clean.rs", false),
            ("i_ignored.log", false),
            ("m_mod.rs", false),
            ("r_ren.rs", false),
            ("u_untracked.rs", false),
        ]);
        let src = child(&t, ROOT, "src");
        load(&mut t, src, &[("Nested.rs", false)]);
        let mut v = view(&t);

        let mut st = RepoStatus::default();
        st.files
            .insert("c_conflict.rs".into(), FileStatus::Conflict);
        st.files.insert("m_mod.rs".into(), FileStatus::Modified);
        st.files.insert("a_added.rs".into(), FileStatus::Added);
        st.files.insert("r_ren.rs".into(), FileStatus::Renamed);
        st.files
            .insert("u_untracked.rs".into(), FileStatus::Untracked);
        st.files.insert("i_ignored.log".into(), FileStatus::Ignored);
        st.files
            .insert("src/nested.rs".into(), FileStatus::Modified);
        st.dirs.insert("src".into(), DirStatus::Changed);

        // LIGHT と DARK の両方で全ファイル状態・色・右端バッジ位置を確認
        for theme in [&LIGHT, &crate::theme::DARK] {
            let ops = paint_git(&mut v, Some(&t), theme, Some(&st));
            // バッジ幅は RecordingRenderer で 1 文字 = 7.0 DIP、スクロールバーなし
            let badge_x = RECT.right() - BADGE_PAD - 7.0;

            let cases: &[(&str, Color, Option<&str>)] = &[
                ("c_conflict.rs", theme.git_deleted, Some("C")),
                ("m_mod.rs", theme.git_modified, Some("M")),
                ("a_added.rs", theme.git_added, Some("A")),
                ("r_ren.rs", theme.git_modified, Some("R")),
                ("u_untracked.rs", theme.git_added, Some("U")),
                ("i_ignored.log", theme.git_ignored, None),
                ("clean.rs", theme.chrome_fg, None),
                ("Nested.rs", theme.git_modified, Some("M")),
            ];

            for &(fname, want_color, want_badge) in cases {
                let id = if fname == "Nested.rs" {
                    child(&t, src, fname)
                } else {
                    child(&t, ROOT, fname)
                };
                let row_idx = v.row_of(id).expect("visible row");
                let items = row_texts(&ops, RECT.y, row_idx);
                assert!(
                    items.iter().any(|(s, _, c)| s == fname && *c == want_color),
                    "{fname}: items={items:?}"
                );
                match want_badge {
                    Some(b) => {
                        assert_eq!(items.len(), 2, "{fname}: {items:?}");
                        assert!(
                            items
                                .iter()
                                .any(|(s, x, c)| s == b && *x == badge_x && *c == want_color),
                            "{fname} badge {b}: items={items:?}"
                        );
                    }
                    None => {
                        assert_eq!(items.len(), 1, "{fname} must have no badge: {items:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn git_folder_propagation_and_root_undecorated() {
        let mut t = mk(&[
            ("d_changed", true),
            ("d_clean", true),
            ("d_conflict", true),
            ("d_ignored", true),
            ("d_untracked", true),
        ]);
        let d_ignored = child(&t, ROOT, "d_ignored");
        load(&mut t, d_ignored, &[("cache.bin", false)]);
        let d_untracked = child(&t, ROOT, "d_untracked");
        load(&mut t, d_untracked, &[("draft.txt", false)]);
        let mut v = view(&t);

        let mut st = RepoStatus::default();
        // ルート "" に Conflict があっても ROOT 行は装飾しない
        st.dirs.insert(String::new(), DirStatus::Conflict);
        st.dirs.insert("d_changed".into(), DirStatus::Changed);
        st.dirs.insert("d_conflict".into(), DirStatus::Conflict);
        st.dirs.insert("d_untracked".into(), DirStatus::Untracked);
        st.untracked_dirs.push("d_untracked/".into());
        st.dirs.insert("d_ignored".into(), DirStatus::Ignored);
        st.ignored_dirs.push("d_ignored/".into());

        let ops = paint_git(&mut v, Some(&t), &LIGHT, Some(&st));
        let badge_x = RECT.right() - BADGE_PAD - 7.0;

        // ROOT 行（行 0）：展開記号とルート名のみ、装飾・バッジなし
        let root_items = row_texts(&ops, RECT.y, 0);
        assert_eq!(root_items.len(), 2, "ROOT: {root_items:?}");
        assert!(
            root_items
                .iter()
                .any(|(s, _, c)| s == "▾" && *c == LIGHT.chrome_fg)
        );
        assert!(
            root_items
                .iter()
                .any(|(s, _, c)| s == "ws" && *c == LIGHT.chrome_fg)
        );

        let dir_cases: &[(&str, &str, Color, Color, Option<&str>)] = &[
            (
                "d_changed",
                "▸",
                LIGHT.chrome_fg,
                LIGHT.git_modified,
                Some("●"),
            ),
            (
                "d_conflict",
                "▸",
                LIGHT.chrome_fg,
                LIGHT.git_deleted,
                Some("C"),
            ),
            (
                "d_untracked",
                "▾",
                LIGHT.chrome_fg,
                LIGHT.git_added,
                Some("U"),
            ),
            ("d_ignored", "▾", LIGHT.git_ignored, LIGHT.git_ignored, None),
            ("d_clean", "▸", LIGHT.chrome_fg, LIGHT.chrome_fg, None),
        ];
        for &(dname, glyph, exp_color, name_color, want_badge) in dir_cases {
            let id = child(&t, ROOT, dname);
            let row_idx = v.row_of(id).unwrap();
            let items = row_texts(&ops, RECT.y, row_idx);
            assert!(
                items.iter().any(|(s, _, c)| s == glyph && *c == exp_color),
                "{dname} expander: {items:?}"
            );
            assert!(
                items.iter().any(|(s, _, c)| s == dname && *c == name_color),
                "{dname} name: {items:?}"
            );
            match want_badge {
                Some(b) => {
                    assert_eq!(items.len(), 3, "{dname}: {items:?}");
                    assert!(
                        items
                            .iter()
                            .any(|(s, x, c)| s == b && *x == badge_x && *c == name_color),
                        "{dname} badge: {items:?}"
                    );
                }
                None => {
                    assert_eq!(items.len(), 2, "{dname} must have no badge: {items:?}");
                }
            }
        }

        // 無視フォルダ配下のファイルは Ignored 継承、未追跡フォルダ配下のファイルは Untracked 継承
        let cache_row = v.row_of(child(&t, d_ignored, "cache.bin")).unwrap();
        let cache_items = row_texts(&ops, RECT.y, cache_row);
        assert_eq!(cache_items.len(), 1);
        assert_eq!(cache_items[0].0, "cache.bin");
        assert_eq!(cache_items[0].2, LIGHT.git_ignored);

        let draft_row = v.row_of(child(&t, d_untracked, "draft.txt")).unwrap();
        let draft_items = row_texts(&ops, RECT.y, draft_row);
        assert_eq!(draft_items.len(), 2);
        assert!(
            draft_items
                .iter()
                .any(|(s, _, c)| s == "draft.txt" && *c == LIGHT.git_added)
        );
        assert!(
            draft_items
                .iter()
                .any(|(s, x, c)| s == "U" && *x == badge_x && *c == LIGHT.git_added)
        );
    }

    #[test]
    fn git_narrow_width_truncates_name_without_overlapping_badge_or_scrollbar() {
        let long_name = "a_very_long_modified_file_name_for_truncation.rs";
        let t = mk(&[(long_name, false), ("x", false)]);
        let mut st = RepoStatus::default();
        st.files.insert(long_name.into(), FileStatus::Modified);
        st.files.insert("x".into(), FileStatus::Added);

        // 狭い幅（120 DIP）：名前がバッジと重ならずに「…」で切られる
        let narrow = RectDip {
            x: 0.0,
            y: 26.0,
            w: 120.0,
            h: 200.0,
        };
        let mut v = TreeView::new();
        v.set_rect(narrow);
        v.rebuild_rows(&t);
        let ops = paint_git(&mut v, Some(&t), &LIGHT, Some(&st));

        let row1 = row_texts(&ops, narrow.y, 1);
        assert_eq!(row1.len(), 2, "{row1:?}");
        let (drawn_name, nx, nc) = &row1[0];
        let (drawn_badge, bx, bc) = &row1[1];
        assert!(drawn_name.ends_with('…'), "truncated: {drawn_name}");
        assert_eq!(*nc, LIGHT.git_modified);
        assert_eq!(drawn_badge, "M");
        assert_eq!(*bc, LIGHT.git_modified);
        let name_w = drawn_name.chars().count() as f32 * 7.0;
        let badge_w = 7.0;
        assert!(
            *nx + name_w + BADGE_PAD <= *bx,
            "name ({nx}..{}) must not overlap badge at {bx}",
            *nx + name_w
        );
        assert!(
            *bx + badge_w <= narrow.right() - BADGE_PAD,
            "badge ({bx}..{}) exceeds right pad",
            *bx + badge_w
        );

        // 極端に狭い幅（nx = 36）：パニックせず重なりも出ない
        for w in [42.0, 48.0, 50.0, 54.0, 58.0] {
            let tiny = RectDip { w, ..narrow };
            v.set_rect(tiny);
            let ops = paint_git(&mut v, Some(&t), &LIGHT, Some(&st));
            for row_idx in [1, 2] {
                let items = row_texts(&ops, tiny.y, row_idx);
                if items.len() == 2 {
                    let (n_str, n_x, _) = &items[0];
                    let (_, b_x, _) = &items[1];
                    let n_w = n_str.chars().count() as f32 * 7.0;
                    assert!(
                        *n_x + n_w <= *b_x,
                        "w={w}, row={row_idx}: overlap ({n_str} at {n_x}+{n_w} > {b_x})"
                    );
                }
            }
        }

        // スクロールバーがあるとき：バッジはスクロールバー左端 − 4 DIP に収まる
        let t_many = mk_files(100);
        let mut st_many = RepoStatus::default();
        st_many.files.insert("f0000".into(), FileStatus::Conflict);
        let mut v_many = view(&t_many);
        assert!(v_many.has_bar());
        let ops = paint_git(&mut v_many, Some(&t_many), &LIGHT, Some(&st_many));
        let f0_items = row_texts(&ops, RECT.y, 1);
        let badge = f0_items.iter().find(|(s, _, _)| s == "C").expect("badge C");
        assert_eq!(badge.1, RECT.right() - BAR_W - BADGE_PAD - 7.0);
        assert_eq!(badge.2, LIGHT.git_deleted);
    }

    #[test]
    fn git_none_matches_existing_paint_identically() {
        let mut t = mk_ws();
        let src = child(&t, ROOT, "src");
        let b = child(&t, ROOT, "b.txt");
        let mut v = view(&t);
        v.select(b, &t);

        let ops_paint = paint(&mut v, Some(&t));
        let ops_paint_with = paint_ed(&mut v, &t);
        let ops_git_none = paint_git(&mut v, Some(&t), &LIGHT, None);
        assert_eq!(ops_git_none, ops_paint);
        assert_eq!(ops_git_none, ops_paint_with);

        // ワークスペースなしでも一致
        assert_eq!(paint_git(&mut v, None, &LIGHT, None), paint(&mut v, None));
        // 読み込み中でも一致
        t.begin_load(src);
        let ops_with = paint_ed(&mut v, &t);
        let ops_none = paint_git(&mut v, Some(&t), &LIGHT, None);
        assert_eq!(ops_none, ops_with);
    }

    #[test]
    fn git_skips_virtual_renaming_deleting_unreadable_and_offscreen_rows() {
        // 1) 名前変更・削除中・読み取り不可・仮の行は既存スタイルを保持しバッジを出さない
        let mut t = mk(&[
            ("d_del", true),
            ("d_unr", true),
            ("d_load", true),
            ("ren.rs", false),
        ]);
        let d_del = child(&t, ROOT, "d_del");
        let d_unr = child(&t, ROOT, "d_unr");
        let d_load = child(&t, ROOT, "d_load");
        let ren = child(&t, ROOT, "ren.rs");

        t.set_deleting(d_del, true);
        t.begin_load(d_unr);
        t.finish_load(d_unr, Err(ErrorKind::PermissionDenied));
        t.begin_load(d_load);
        t.set_expanded(d_load, true);

        let mut st = RepoStatus::default();
        st.dirs.insert("d_del".into(), DirStatus::Ignored);
        st.dirs.insert("d_unr".into(), DirStatus::Ignored);
        st.dirs.insert("d_load".into(), DirStatus::Conflict);
        st.files.insert("ren.rs".into(), FileStatus::Conflict);

        let mut v = view(&t);
        v.begin_rename(ren, &t);
        let ops = paint_git(&mut v, Some(&t), &LIGHT, Some(&st));

        // d_del：削除中ラベル（line_number）・展開記号は chrome_fg・バッジなし
        let del_items = row_texts(&ops, RECT.y, v.row_of(d_del).unwrap());
        assert_eq!(del_items.len(), 2, "d_del: {del_items:?}");
        assert!(
            del_items
                .iter()
                .any(|(s, _, c)| s == "▸" && *c == LIGHT.chrome_fg)
        );
        assert!(
            del_items
                .iter()
                .any(|(s, _, c)| s == "d_del 削除中…" && *c == LIGHT.line_number)
        );

        // d_unr：読み取り不可（line_number）・展開記号は chrome_fg・バッジなし
        let unr_items = row_texts(&ops, RECT.y, v.row_of(d_unr).unwrap());
        assert_eq!(unr_items.len(), 2, "d_unr: {unr_items:?}");
        assert!(
            unr_items
                .iter()
                .any(|(s, _, c)| s == "▸" && *c == LIGHT.chrome_fg)
        );
        assert!(
            unr_items
                .iter()
                .any(|(s, _, c)| s.contains(messages::TREE_UNREADABLE) && *c == LIGHT.line_number)
        );

        // d_load の直後の読み込み中疑似行：line_number・バッジなし
        let load_row_idx = v.row_of(d_load).unwrap() + 1;
        let load_items = row_texts(&ops, RECT.y, load_row_idx);
        assert_eq!(load_items.len(), 1, "loading virtual: {load_items:?}");
        assert_eq!(load_items[0].0, messages::TREE_LOADING);
        assert_eq!(load_items[0].2, LIGHT.line_number);

        // ren.rs：名前変更中は DrawText なし（TextInput が DrawShaped で描く）・バッジなし
        let ren_items = row_texts(&ops, RECT.y, v.row_of(ren).unwrap());
        assert!(
            ren_items.is_empty(),
            "renaming row must not draw text/badge: {ren_items:?}"
        );

        // 仮の新規作成行でもバッジなし
        v.begin_new(ROOT, NodeKind::File, &t);
        let ops = paint_git(&mut v, Some(&t), &LIGHT, Some(&st));
        let edit_items = row_texts(&ops, RECT.y, 1);
        assert!(edit_items.is_empty(), "new-file edit row: {edit_items:?}");

        // 2) CON-004：大量の変更ファイルがあっても見えている行だけを描画する
        let t_big = mk_files(1000);
        let mut st_big = RepoStatus::default();
        for i in 0..1000 {
            st_big
                .files
                .insert(format!("f{i:04}"), FileStatus::Modified);
        }
        let mut v_big = view(&t_big);
        let ops = paint_git(&mut v_big, Some(&t_big), &LIGHT, Some(&st_big));
        // ルート（展開記号＋名前 = 2）＋ 表示ファイル 33 行 ×（名前＋バッジ = 2）= 68
        assert_eq!(texts(&ops).len(), 2 + (VIS - 1) * 2);
        assert!(has_text(&ops, "f0000", LIGHT.git_modified));
        assert!(!has_text(&ops, "f0100", LIGHT.git_modified));
    }
}
