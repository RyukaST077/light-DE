//! シェル（M-029）：領域の配置・パネルの開閉・フォーカス・分割線・描画。
//!
//! 純ロジック。画面（`Renderer`）には「`dirty` に交差する領域だけ」描く（CON-004）。
//! クライアント領域の大きさは [`Shell::set_client_size`] で受ける（リサイズごとに呼ぶ。
//! 最初の `paint` の前にも呼ぶこと。`Shell::new` の既定値は 800 × 600 DIP）。
//!
//! キー・メニュー（US3）：
//! - [`Shell::on_key_down`]／[`Shell::on_key_up`]／[`Shell::on_menu_result`] が入力を受け、
//!   [`InputResult`] を返す。メニューバーの状態と描画は `src/shell/menu.rs`。
//! - `ViewFocusNext`／`ViewFocusPrev`（F6／Shift+F6、メニュー「次の領域へ」「前の領域へ」）は
//!   シェル内で巡回を適用し、`InputResult::commands` には**含めない**（二重適用の防止）。
//!   それ以外のコマンドは返すだけで適用しない（呼び出し側が `apply` する）。

use crate::command::{Command, CommandContext};
use crate::editor_view::EditorView;
use crate::keymap::{self, KeyAction, KeyChord, vk};
use crate::messages;
use crate::theme::Theme;
use ulide_platform::ui::{
    CursorShape, FontRole, KeyEvent, LayoutKey, MouseButton, MouseEvent, MouseKind, PointDip,
    PopupMenu, RectDip, Renderer, ShapedLine, SizeDip, TextShaper, TimerId, Window, layout_owner,
};

mod menu;
pub mod tabbar;
pub mod termbar;
pub use menu::{MenuBarState, popup_probe, source_control_context_menu, tree_context_menu};
pub use tabbar::{PopupOwner, TabBarProbe, TabItem};
pub use termbar::{TermBarProbe, TermTabItem};

// 寸法（00_Screen_Common §3.1、data-model §2）。
const MENU_H: f32 = 26.0;
const STATUS_H: f32 = 24.0;
const SPLITTER_W: f32 = 4.0;
const TABBAR_H: f32 = 30.0;
const TERM_HEADER_H: f32 = 22.0;
const TREE_MIN: f32 = 120.0;
const TREE_MAX_RATIO: f32 = 0.6;
const TERM_MIN: f32 = 80.0;
const TERM_MAX_RATIO: f32 = 0.8;
const TERM_DEFAULT_RATIO: f32 = 0.3;
/// メニュー見出しの左右の余白。
const MENU_PAD: f32 = 8.0;
/// 本文の左余白・上余白。
const TEXT_PAD: f32 = 8.0;
/// アプリケーションキー（`VK_APPS`）：フォーカス中の領域のコンテキストメニュー（単位 #5：R-13）。
const VK_APPS: u16 = 0x5D;
/// ステータスバーの右余白（カーソル位置：00_Screen_Common §3.3 No.6）。
const STATUS_PAD: f32 = 8.0;
/// ステータスバーの項目の間隔（DIP）。
const STATUS_GAP: f32 = 16.0;
/// ステータスバーの Git 表示クリック判定の左右余白（DIP）。
const STATUS_GIT_HIT_PAD: f32 = 4.0;

/// 通知（I-006 など）を消すワンショットタイマーの番号。1＝エディタの自動スクロール
/// （`editor_view::AUTOSCROLL_TIMER`）。表示中だけ動く（S-03、NFR-004）。
pub const NOTICE_TIMER: TimerId = 2;
/// I-006 を出しておく時間（ms。S-03）。
pub const NOTICE_MS: u32 = 5000;

/// ステータスバーに出すアクティブな文書の状態（00_Screen_Common §3.3 No.2〜5）。
/// `eol`・`enc` が空文字なら描かない（タブが無いとき）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusDoc {
    pub read_only: bool,
    pub dirty: bool,
    pub eol: &'static str,
    pub enc: &'static str,
}

/// ステータスバー左端に出す Git の状態（ブランチ名・変更件数・先行／遅れ・進行中操作）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusGit {
    /// 整形済みの表示文字列（例: "main", "main *3 ↑2 ↓1", "a1b2c3d (detached)"）。空＝非表示。
    pub text: String,
    /// 競合または進行中操作あり
    pub has_conflict: bool,
}

/// ステータスバー左端の通知（W-／I-。この単位では I- だけ）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// メッセージ ID（probe の `notice`。`messages::NOTICE_I006` など）。
    pub id: &'static str,
    pub text: String,
    pub warning: bool,
}

/// パネルの状態（data-model §1）。実行中だけ保持し保存しない（ASM-107）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelState {
    pub tree_visible: bool,
    pub tree_width: f32,
    pub term_visible: bool,
    /// None＝初回表示時にクライアント本体高さの 30%。
    pub term_height: Option<f32>,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            tree_visible: true,
            tree_width: 240.0,
            term_visible: false,
            term_height: None,
        }
    }
}

/// 各領域の矩形（DIP）。非表示のパネルは `None`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub menu: RectDip,
    pub tree: Option<RectDip>,
    pub tree_splitter: Option<RectDip>,
    pub tabbar: RectDip,
    pub conflict: Option<RectDip>,
    pub editor: RectDip,
    pub term_splitter: Option<RectDip>,
    pub term_header: Option<RectDip>,
    pub terminal: Option<RectDip>,
    pub status: RectDip,
}

/// フォーカスのある領域（data-model §3）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Tree,
    Editor,
    Terminal,
    MenuBar,
}

/// 左サイドバーの表示モード（単位 #23）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarMode {
    #[default]
    Explorer,
    SourceControl,
}

/// ドラッグ中の分割線。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Splitter {
    /// ツリーとエディタの間（縦線）。
    Tree,
    /// エディタとターミナルの間（横線）。
    Term,
}

/// 分割線のドラッグ中の状態。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitterDrag {
    pub which: Splitter,
    /// 開始時のマウス位置（Tree は x、Term は y）。
    pub start_pos: f32,
    /// 開始時のパネルの大きさ（Tree は幅、Term は高さ）。
    pub start_size: f32,
}

/// `Shell::on_mouse` の結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MouseResult {
    /// `Some(true)`＝マウスをキャプチャする、`Some(false)`＝解放する、`None`＝そのまま。
    pub capture: Option<bool>,
    /// 再描画が要るか（フォーカス枠・レイアウトが変わった）。
    pub repaint: bool,
    /// メニュー見出しがクリックされた（0 始まりの見出し番号）。呼び出し側が
    /// [`Shell::open_menu_at`] で開く。
    pub open_menu: Option<usize>,
    /// 呼び出し側が実行するコマンド（タブのクリック・閉じる：`TabActivate`／`TabCloseId`。単位 #4）。
    pub command: Option<Command>,
    /// 部分的な再描画が要る矩形（タブバー・ツールチップ。`repaint` が true なら全体なので無視してよい）。
    pub invalidate: Option<RectDip>,
    /// 呼び出し側が `Window::track_mouse(true)` を呼ぶ（マウスが別のタブに入ったとき：R-09、B20）。
    pub track_hover: bool,
    /// タブの右クリックメニュー（`Window::popup_menu(m, shell.menu_style())` へ。結果は
    /// `on_menu_result` で返す。R-11、B17）。
    pub tab_menu: Option<PopupMenu>,
}

/// `Shell::on_key_down`／`on_key_up`／`on_menu_result` の結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputResult {
    /// 呼び出し側（controller）が実行するコマンド。空なら何もしない。
    /// 実行できない（`is_available` が false の）コマンドも含む：捨てるのは呼び出し側（FR-027）。
    pub commands: Vec<Command>,
    /// 開くポップアップメニュー（`Window::popup_menu` へ。結果は `on_menu_result` で返す）。
    pub open_menu: Option<PopupMenu>,
    /// 再描画が要るか。
    pub repaint: bool,
    /// キーを消費したか。`false` なら `DefWindowProc` に渡す（`PassToView`／`PassToShell`・Alt+Space 等）。
    pub handled: bool,
    /// 5 秒だけ出す通知（2 段階のキーの第 2 キーに割り当てが無いとき：017 R-03）。
    /// 呼び出し側が `Shell::show_notice_timed(win, n, NOTICE_MS)` で出す（Shell は Window を持たない）。
    pub timed_notice: Option<Notice>,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectDip {
    RectDip { x, y, w, h }
}

/// `v` を `lo..=hi` に収める。`lo > hi` のときは `hi` を優先（panic しない）。
fn clamp_to(v: f32, lo: f32, hi: f32) -> f32 {
    v.max(lo).min(hi.max(0.0))
}

/// `max_w` DIP に収まるように末尾を「…」で切った文字列（収まるならそのまま）。
pub(crate) fn fit_text(r: &mut dyn Renderer, text: &str, max_w: f32) -> String {
    if r.measure_text(text, FontRole::Ui).w <= max_w {
        return text.to_string();
    }
    let mut cut: Vec<char> = text.chars().collect();
    while cut.pop().is_some() {
        let s: String = cut.iter().collect::<String>() + "…";
        if r.measure_text(&s, FontRole::Ui).w <= max_w {
            return s;
        }
    }
    String::new()
}

/// `max_w` DIP に収まるように末尾を「…」で切った文字列と幅（収まるならそのまま）。
/// 頻繁に変わる文字列をレイアウトキャッシュに入れないよう `measure_transient_text` のみ使う（INC-20261204-001）。
fn fit_transient_text(r: &mut dyn Renderer, text: &str, max_w: f32) -> (String, f32) {
    let w = r.measure_transient_text(text, FontRole::Ui).w;
    if w <= max_w {
        return (text.to_string(), w);
    }
    let mut cut: Vec<char> = text.chars().collect();
    while cut.pop().is_some() {
        let s: String = cut.iter().collect::<String>() + "…";
        let sw = r.measure_transient_text(&s, FontRole::Ui).w;
        if sw <= max_w {
            return (s, sw);
        }
    }
    (String::new(), 0.0)
}

fn body_height(client_h: f32) -> f32 {
    (client_h - MENU_H - STATUS_H).max(0.0)
}

/// ツリー幅（範囲内に収めたもの）。
fn tree_w(p: &PanelState, client_w: f32) -> f32 {
    clamp_to(p.tree_width, TREE_MIN, client_w * TREE_MAX_RATIO)
}

/// ターミナル高さ（見出しを含む。範囲内に収めたもの）。
fn term_h(p: &PanelState, client: SizeDip) -> f32 {
    let h = p
        .term_height
        .unwrap_or(body_height(client.h) * TERM_DEFAULT_RATIO);
    clamp_to(h, TERM_MIN, client.h * TERM_MAX_RATIO)
}

pub struct Shell {
    theme: &'static Theme,
    client: SizeDip,
    panels: PanelState,
    layout: Layout,
    conflict_bar: Option<crate::overlays::conflict_bar::ConflictBar>,
    focus: Area,
    drag: Option<SplitterDrag>,
    /// タブバーの状態（`shell/tabbar.rs`）。表示名・ホバー・ツールチップ・スクロール。
    tabs: tabbar::TabBar,
    /// ポップアップメニューの持ち主（`on_menu_result` の振り分け：R-11）。
    popup_owner: PopupOwner,
    /// 文書（タブ）があるか。false だとステータスバー右側の文書の項目を出さない（FR-022）。
    doc_visible: bool,
    /// メニュー見出しの x 範囲 [左, 右)（`measure_text` で測る。最初の `paint` で確定）。
    menu_ranges: [(f32, f32); 6],
    /// UI フォントの行の高さ（0＝未測定）。
    line_h: f32,
    /// メニューバーの状態（`menu.rs`）。
    menubar: menu::MenuBar,
    /// ステータスバーに出すカーソル位置の文字列（`行 {l}, 列 {c}`。エディタにフォーカスがあるときだけ：FR-013）。
    status_cursor: Option<String>,
    /// `status_cursor` が変わるたびに 1 増やす（整形済みの行のキーの `revision`）。
    status_cursor_rev: u64,
    /// `status_cursor` を整形した行（[`Shell::shape_status`] が描画の前に作る。枠は 1 つで使い回す）。
    status_cursor_shaped: Option<ShapedLine>,
    /// ステータスバー右側の文書の状態（文字コード・改行コード・未保存・読み取り専用）。
    status_doc: StatusDoc,
    /// ステータスバー左端の Git 状態（ブランチ名・変更概要）。空なら非表示。
    status_git: StatusGit,
    /// 直近の描画でステータスバーに描かれた Git 表示のクリック当たり判定矩形（非表示・省略時は `None`）。
    status_git_rect: Option<RectDip>,
    /// 左サイドバーの表示モード（単位 #23：既定は `Explorer`）。
    sidebar_mode: SidebarMode,
    /// ステータスバー左端の通知。
    notice: Option<Notice>,
    /// 表示中の通知が `NOTICE_TIMER` で消えるものか。
    notice_timed: bool,
    /// エディタのキャレットの矩形（Shift+F10・アプリケーションキーのメニューの位置：単位 #5）。
    caret_rect: Option<RectDip>,
    /// ツリー領域に背景と案内文を描くか（ワークスペースがあるときは `TreeView` が描くので false：単位 #8 の R-09）。
    tree_hint: bool,
    /// ターミナルの見出しのタブ（`shell/termbar.rs`：019）。パネルが非表示の間は大きさ 0 の矩形を持つ。
    termbar: termbar::TermBar,
    /// ターミナルの本文を `TerminalView` が描く（true の間、`paint_chrome` は本文を塗らない）。
    term_attached: bool,
    /// Ctrl+K を押して第 2 キーを待っている（017 R-03。タイマーは使わない）。
    chord_pending: bool,
    /// ターミナル専用のウィンドウ（020）。作るときに決め、変わらない。メニューバー・見出し・本体だけの
    /// 配置にし、パネルの開閉・フォーカスの巡回・Ctrl+K を受けず、専用のキーの表を引く。
    term_only: bool,
}

impl Shell {
    pub fn new(theme: &'static Theme) -> Self {
        Self::build(theme, false)
    }

    /// ターミナル専用のウィンドウのシェル（020 R-01）。ツリー・エディタ・ステータスバーは無く、
    /// フォーカスは常にターミナル（メニューバーの操作中を除く）。
    pub fn new_terminal_only(theme: &'static Theme) -> Self {
        Self::build(theme, true)
    }

    /// ターミナル専用のウィンドウか。
    pub fn term_only(&self) -> bool {
        self.term_only
    }

    fn build(theme: &'static Theme, term_only: bool) -> Self {
        let client = SizeDip { w: 800.0, h: 600.0 };
        let panels = if term_only {
            PanelState {
                tree_visible: false,
                term_visible: true,
                ..PanelState::default()
            }
        } else {
            PanelState::default()
        };
        let layout = if term_only {
            Self::layout_term_only(client)
        } else {
            Self::layout(client, &panels)
        };
        Self {
            theme,
            client,
            panels,
            layout,
            conflict_bar: None,
            focus: if term_only {
                Area::Terminal
            } else {
                Area::Editor
            },
            drag: None,
            tabs: tabbar::TabBar::new(layout.tabbar, client.w),
            popup_owner: PopupOwner::MenuBar,
            doc_visible: true,
            menu_ranges: [(0.0, 0.0); 6],
            line_h: 0.0,
            menubar: menu::MenuBar::new(),
            status_cursor: None,
            status_cursor_rev: 0,
            status_cursor_shaped: None,
            status_doc: StatusDoc::default(),
            status_git: StatusGit::default(),
            status_git_rect: None,
            sidebar_mode: SidebarMode::Explorer,
            notice: None,
            notice_timed: false,
            caret_rect: None,
            tree_hint: true,
            termbar: termbar::TermBar::new(layout.term_header.unwrap_or_default()),
            term_attached: false,
            chord_pending: false,
            term_only,
        }
    }

    /// 各領域の矩形を求める純関数（data-model §2、M-029 §4.1）。
    pub fn layout(client: SizeDip, panels: &PanelState) -> Layout {
        let w = client.w.max(0.0);
        let h = client.h.max(0.0);
        let body_h = body_height(h);

        let (tree, tree_splitter, ex) = if panels.tree_visible {
            let tw = tree_w(panels, w);
            (
                Some(rect(0.0, MENU_H, tw, body_h)),
                Some(rect(tw, MENU_H, SPLITTER_W, body_h)),
                tw + SPLITTER_W,
            )
        } else {
            (None, None, 0.0)
        };
        let ew = (w - ex).max(0.0);
        let editor_y = MENU_H + TABBAR_H;

        let (editor_h, term_splitter, term_header, terminal) = if panels.term_visible {
            // 範囲が両立しない小さなウィンドウでは、エディタを 0 まで縮める。
            let th = term_h(panels, client).min((body_h - TABBAR_H - SPLITTER_W).max(0.0));
            let editor_h = (body_h - TABBAR_H - (th + SPLITTER_W)).max(0.0);
            let sp_y = editor_y + editor_h;
            let hd_y = sp_y + SPLITTER_W;
            (
                editor_h,
                Some(rect(ex, sp_y, ew, SPLITTER_W)),
                Some(rect(ex, hd_y, ew, TERM_HEADER_H.min(th))),
                Some(rect(
                    ex,
                    hd_y + TERM_HEADER_H,
                    ew,
                    (th - TERM_HEADER_H).max(0.0),
                )),
            )
        } else {
            ((body_h - TABBAR_H).max(0.0), None, None, None)
        };

        Layout {
            menu: rect(0.0, 0.0, w, MENU_H),
            tree,
            tree_splitter,
            tabbar: rect(ex, MENU_H, ew, TABBAR_H),
            conflict: None,
            editor: rect(ex, editor_y, ew, editor_h),
            term_splitter,
            term_header,
            terminal,
            status: rect(0.0, (h - STATUS_H).max(0.0), w, STATUS_H),
        }
    }

    /// ターミナル専用のウィンドウの配置（020 R-04）：メニューバー → 見出し → 本体（残り全部）。
    /// ツリー・分割線は `None`、タブバー・エディタ・ステータスバーは大きさ 0。
    fn layout_term_only(client: SizeDip) -> Layout {
        let w = client.w.max(0.0);
        let h = client.h.max(0.0);
        let body_h = (h - MENU_H).max(0.0);
        let head_h = TERM_HEADER_H.min(body_h);
        Layout {
            menu: rect(0.0, 0.0, w, MENU_H),
            tree: None,
            tree_splitter: None,
            tabbar: rect(0.0, 0.0, 0.0, 0.0),
            conflict: None,
            editor: rect(0.0, 0.0, 0.0, 0.0),
            term_splitter: None,
            term_header: Some(rect(0.0, MENU_H, w, head_h)),
            terminal: Some(rect(0.0, MENU_H + head_h, w, body_h - head_h)),
            status: rect(0.0, 0.0, 0.0, 0.0),
        }
    }

    /// クライアント領域の大きさを受ける（リサイズごと・最初の `paint` の前に呼ぶ）。
    /// パネルの値（DIP）は変えず、レイアウトだけ範囲に収め直す。呼び出し側が全体を無効化する。
    pub fn set_client_size(&mut self, size: SizeDip) {
        self.client = size;
        self.relayout();
    }

    fn relayout(&mut self) {
        self.layout = if self.term_only {
            Self::layout_term_only(self.client)
        } else {
            Self::layout(self.client, &self.panels)
        };
        if let Some(bar) = self.conflict_bar.as_mut() {
            let editor = &mut self.layout.editor;
            let height = crate::overlays::conflict_bar::HEIGHT.min(editor.h);
            let rect = RectDip {
                h: height,
                ..*editor
            };
            self.layout.conflict = Some(rect);
            editor.y += height;
            editor.h -= height;
            if bar.rect != rect {
                *bar = crate::overlays::conflict_bar::ConflictBar::layout(rect, bar.busy);
            }
        }
        self.tabs.set_bar(self.layout.tabbar, self.client.w);
        // パネルが非表示なら大きさ 0 の矩形にして、前の位置を当たり判定に使わない
        self.termbar
            .set_bar(self.layout.term_header.unwrap_or_default());
    }

    pub fn conflict_bar(&self) -> Option<&crate::overlays::conflict_bar::ConflictBar> {
        self.conflict_bar.as_ref()
    }

    pub fn set_conflict_bar(&mut self, busy: Option<bool>) -> bool {
        if self.conflict_bar.as_ref().map(|bar| bar.busy) == busy {
            return false;
        }
        self.conflict_bar = busy.map(|busy| {
            crate::overlays::conflict_bar::ConflictBar::layout(self.layout.editor, busy)
        });
        self.relayout();
        true
    }

    /// テーマを差し替える（設定の適用：SCR-004）。色に依存するキャッシュは持たない。
    /// 再描画は呼び出し側が全体を無効化して行う。
    pub fn set_theme(&mut self, theme: &'static Theme) {
        self.theme = theme;
    }

    pub fn theme(&self) -> &'static Theme {
        self.theme
    }

    pub fn current_layout(&self) -> &Layout {
        &self.layout
    }

    pub fn panels(&self) -> &PanelState {
        &self.panels
    }

    pub fn focus(&self) -> Area {
        self.focus
    }

    /// ターミナルの見出しのタブの並びと前面のタブを置き換える（019：`set_tabs` と同じ形）。表示が変わった
    /// タブだけ幅を測り直す。見た目が変わり、かつパネルが表示中のときだけ、無効化する矩形を返す。
    pub fn set_terminal_tabs(
        &mut self,
        shaper: &dyn TextShaper,
        items: Vec<TermTabItem>,
        active: Option<u32>,
    ) -> Option<RectDip> {
        let r = self
            .termbar
            .set_items(items, active, &mut |s| shaper.measure(s, FontRole::Ui).w);
        self.layout.term_header.and(r)
    }

    /// 測定用：ターミナルの見出しのタブの要約（DIP）。
    pub fn termbar_probe(&self) -> TermBarProbe {
        self.termbar.probe()
    }

    /// ターミナルの本文を `TerminalView` が描くか。true の間、`paint_chrome` は本文を塗らない
    /// （app が `paint_chrome` の前に `TerminalView::paint` で描く。フォーカス枠は従来どおり最後に上から重ねる）。
    pub fn set_terminal_attached(&mut self, on: bool) {
        self.term_attached = on;
    }

    /// ツリー領域の背景と案内文を描くか（単位 #8、R-09）。ワークスペースを開いたら false にして、
    /// ツリー領域は `TreeView` に任せる。
    pub fn set_tree_hint(&mut self, on: bool) {
        self.tree_hint = on;
    }

    /// ツリー領域の矩形（非表示なら None：単位 #8）。
    pub fn tree_rect(&self) -> Option<RectDip> {
        self.layout.tree
    }

    /// 現在の左サイドバー表示モード（単位 #23）。
    pub fn sidebar_mode(&self) -> SidebarMode {
        self.sidebar_mode
    }

    /// 左サイドバーの表示モードを切り替える（変わったら true。ターミナル専用ウィンドウでは常に `Explorer` のまま false）。
    pub fn set_sidebar_mode(&mut self, mode: SidebarMode) -> bool {
        if self.term_only || self.sidebar_mode == mode {
            return false;
        }
        self.sidebar_mode = mode;
        true
    }

    /// ソース管理パネルが現在表示中か（単位 #23）。
    pub fn is_source_control_visible(&self) -> bool {
        !self.term_only
            && self.panels.tree_visible
            && self.sidebar_mode == SidebarMode::SourceControl
    }

    /// ステータスバーに描かれた Git 表示のクリック当たり判定矩形（非表示・省略時は `None`）。
    pub fn status_git_rect(&self) -> Option<RectDip> {
        self.status_git_rect
    }

    /// フォーカスを直接移す（US3 のメニューバーの出入り用）。
    pub fn set_focus(&mut self, area: Area) {
        // 専用ウィンドウにエディタ・ツリーは無い
        let area = if self.term_only && matches!(area, Area::Editor | Area::Tree) {
            Area::Terminal
        } else {
            area
        };
        if area != self.focus {
            self.cancel_chord();
        }
        self.focus = area;
    }

    /// 2 段階のキー（Ctrl+K）の待機を取り消し、待機中の表示を消す（017 R-03）。
    /// フォーカスの変更・マウスの押下・IME の変換開始・ウィンドウの非アクティブ化で呼ぶ。
    /// 表示を消したときだけ、再描画する矩形（ステータスバー）を返す。
    pub fn cancel_chord(&mut self) -> Option<RectDip> {
        if !self.chord_pending {
            return None;
        }
        self.chord_pending = false;
        self.clear_chord_notice()
    }

    /// 2 段階のキーの待機中か（テスト・確認用）。
    pub fn chord_pending(&self) -> bool {
        self.chord_pending
    }

    /// 待機中の通知だけを消す（別の通知に置き換わっていたら触らない）。
    fn clear_chord_notice(&mut self) -> Option<RectDip> {
        if self.notice_id() == Some(messages::NOTICE_CHORD_PENDING) {
            self.set_notice(None)
        } else {
            None
        }
    }

    /// 2 段階のキーの処理（`on_key_down` の先頭付近から）。キーを消費したら true。
    fn chord_key_down(&mut self, e: &KeyEvent, out: &mut InputResult) -> bool {
        if !self.chord_pending {
            let lead = KeyChord::from_event(e) == keymap::CHORD_LEAD;
            if !lead
                || self.focus == Area::Terminal
                || self.menu_bar_state() != MenuBarState::Inactive
            {
                return false;
            }
            self.chord_pending = true;
            self.set_notice(Some(Notice {
                id: messages::NOTICE_CHORD_PENDING,
                text: messages::CHORD_PENDING_TEXT.to_string(),
                warning: false,
            }));
            self.menubar.disarm(e.vk);
            out.repaint = true;
            return true;
        }
        // 待機中：修飾キー単独は無視して待ち続ける
        if vk::is_modifier(e.vk) {
            return true;
        }
        self.chord_pending = false;
        self.clear_chord_notice();
        out.repaint = true;
        self.menubar.disarm(e.vk);
        let chord = KeyChord::from_event(e);
        if e.vk == vk::ESCAPE && !e.ctrl && !e.shift && !e.alt {
            return true;
        }
        match keymap::chord2_lookup(chord) {
            Some(cmd) => self.run_or_queue(cmd, out),
            None => {
                let key = chord.display().unwrap_or_else(|| "?".to_string());
                out.timed_notice = Some(Notice {
                    id: messages::NOTICE_CHORD_UNASSIGNED,
                    text: messages::chord_unassigned(&key),
                    warning: false,
                });
            }
        }
        true
    }

    /// メニュー見出しの x 範囲 [左, 右)。最初の `paint` の後に有効。
    pub fn menu_title_ranges(&self) -> &[(f32, f32); 6] {
        &self.menu_ranges
    }

    /// ステータスバーのカーソル位置（1 始まりの `(行, 列)`。`None`＝非表示）を設定する。
    /// 表示する文字列が変わったときだけ、ステータスバーの矩形を返す（呼び出し側が無効化する：FR-013）。
    /// M-029、FR-013。
    pub fn set_status_cursor(&mut self, pos: Option<(usize, usize)>) -> Option<RectDip> {
        let new = pos.map(|(l, c)| messages::cursor_pos(l, c));
        if new == self.status_cursor {
            return None;
        }
        self.status_cursor = new;
        self.status_cursor_rev += 1;
        Some(self.layout.status)
    }

    /// カーソル位置の文字列を整形しておく（描画の前に呼ぶ。変わっていなければ何もしない）。
    /// 打鍵ごとに変わる文字列を文字列のキャッシュに入れないよう、[`layout_owner::STATUS_CURSOR`] の枠 1 つを使い回す。
    pub fn shape_status(&mut self, shaper: &dyn TextShaper) {
        let Some(text) = self.status_cursor.as_deref() else {
            self.status_cursor_shaped = None;
            return;
        };
        if self
            .status_cursor_shaped
            .as_ref()
            .is_some_and(|s| s.handle.key.revision == self.status_cursor_rev)
        {
            return;
        }
        let key = LayoutKey {
            owner: layout_owner::STATUS_CURSOR,
            line: 0,
            revision: self.status_cursor_rev,
        };
        self.status_cursor_shaped = Some(shaper.shape_line(key, text, FontRole::Ui));
    }

    /// `status_cursor` を整形した最新の行（無い・古ければ None）。
    fn shaped_status(&self) -> Option<&ShapedLine> {
        self.status_cursor_shaped
            .as_ref()
            .filter(|s| s.handle.key.revision == self.status_cursor_rev)
    }

    /// ステータスバー右側の文書の状態を設定する。前回と違うときだけ、ステータスバーの矩形を返す
    /// （呼び出し側が無効化する。項目の幅は描画時にしか分からないので、無効化はバー全体の 24 DIP 高）。
    pub fn set_status_doc(&mut self, d: StatusDoc) -> Option<RectDip> {
        if d == self.status_doc {
            return None;
        }
        self.status_doc = d;
        Some(self.layout.status)
    }

    /// 表示中の文書の状態（テスト・確認用）。
    pub fn status_doc(&self) -> StatusDoc {
        self.status_doc
    }

    /// ステータスバー左端の Git 状態を設定する。前回と違うときだけ、ステータスバーの矩形を返す
    /// （ターミナル専用ウィンドウにはステータスバーが無いので `None`）。
    pub fn set_status_git(&mut self, git: StatusGit) -> Option<RectDip> {
        if git == self.status_git {
            return None;
        }
        self.status_git = git;
        if self.status_git.text.is_empty() {
            self.status_git_rect = None;
        }
        if self.term_only {
            return None;
        }
        Some(self.layout.status)
    }

    /// 表示中の Git 状態（テスト・確認用）。
    pub fn status_git(&self) -> &StatusGit {
        &self.status_git
    }

    /// 左端の通知を置き換える（`None`＝消す）。内容が変わったときだけ矩形を返す。
    /// タイマーは動かさない（I-002・I-009 は完了まで表示。消し忘れのタイマーは `on_timer` が
    /// 通知を消さずに止める）。
    pub fn set_notice(&mut self, n: Option<Notice>) -> Option<RectDip> {
        self.notice_timed = false;
        if n == self.notice {
            return None;
        }
        self.notice = n;
        Some(self.layout.status)
    }

    /// 表示中の通知の ID。
    pub fn notice_id(&self) -> Option<&'static str> {
        self.notice.as_ref().map(|n| n.id)
    }

    /// 表示中の通知の文言（テスト・確認用）。
    pub fn notice_text(&self) -> Option<&str> {
        self.notice.as_ref().map(|n| n.text.as_str())
    }

    /// 通知を `ms` ミリ秒だけ表示する（I-006：5 秒。S-03）。表示中だけ `NOTICE_TIMER` が動く。
    /// 表示中に再度呼ぶとタイマーを延ばす（`set_timer` は同じ ID を置き換える）。
    pub fn show_notice_timed(&mut self, win: &dyn Window, n: Notice, ms: u32) {
        if n.warning {
            self.show_warning(win, n);
            return;
        }
        self.notice_timed = true;
        win.set_timer(NOTICE_TIMER, ms);
        if self.notice.as_ref() != Some(&n) {
            self.notice = Some(n);
            win.invalidate(Some(self.layout.status));
        }
    }

    /// 次の通知で置き換わるまで警告を表示する（S-02）。
    pub fn show_warning(&mut self, win: &dyn Window, notice: Notice) {
        if self.notice_timed {
            win.kill_timer(NOTICE_TIMER);
        }
        if let Some(rect) = self.set_notice(Some(notice)) {
            win.invalidate(Some(rect));
        }
    }

    /// `WM_TIMER`：`NOTICE_TIMER` なら通知を消してタイマーを止める。処理したら true。
    /// 通知が既に別のもの（I-002 など）に置き換わっていたら、消さずにタイマーだけ止める。
    pub fn on_timer(&mut self, win: &dyn Window, id: TimerId) -> bool {
        if id != NOTICE_TIMER {
            return false;
        }
        win.kill_timer(NOTICE_TIMER);
        if self.notice_timed {
            self.notice_timed = false;
            if self.notice.take().is_some() {
                win.invalidate(Some(self.layout.status));
            }
        }
        true
    }

    /// アクティブなタブの表示名だけを設定する（単位 #3 の互換。`set_tabs` を使わない呼び出し側用）。
    /// 変わったときだけ、タブバーの矩形を返す。
    pub fn set_tab_name(&mut self, name: &str) -> Option<RectDip> {
        self.tabs.rename_active(name).then_some(self.layout.tabbar)
    }

    /// タブの一覧とアクティブなタブを置き換える（単位 #4：data-model §7）。表示名・印が変わったタブだけ
    /// 幅を測り直す。アクティブが変わった、またはタブが増えたときはそのタブを表示域に入れる。
    /// 見た目が変わったときだけ、無効化する矩形（タブバーと、消したツールチップの和）を返す。
    /// ホバー・押下・ツールチップのうち、無くなったタブのものは捨てる。
    pub fn set_tabs(
        &mut self,
        shaper: &dyn TextShaper,
        items: Vec<TabItem>,
        active: Option<u32>,
    ) -> Option<RectDip> {
        self.tabs
            .set_items(items, active, &mut |s| shaper.measure(s, FontRole::Ui).w)
    }

    /// 文書（タブ）があるか（タブ 0 個の空状態：FR-022）。false の間、ステータスバーの右側
    /// （カーソル位置・文字コード・改行コード・未保存・読み取り専用）を描かない。
    /// 変わったときだけ、ステータスバーの矩形を返す。
    pub fn set_doc_visible(&mut self, v: bool) -> Option<RectDip> {
        if self.doc_visible == v {
            return None;
        }
        self.doc_visible = v;
        Some(self.layout.status)
    }

    /// ツールチップを消す（キー・文字の入力のとき呼び出し側が呼ぶ：A-010）。消したときだけ矩形を返す。
    pub fn dismiss_tooltip(&mut self) -> Option<RectDip> {
        self.tabs.hide_tooltip()
    }

    /// 測定用：タブバーの状態の要約（DIP）。
    pub fn tabbar_probe(&self) -> TabBarProbe {
        self.tabs.probe()
    }

    /// 表示中のカーソル位置の文字列（テスト・確認用）。
    pub fn status_cursor_text(&self) -> Option<&str> {
        self.status_cursor.as_deref()
    }

    /// `WM_DPICHANGED` の後：UI フォントの測定値（メニュー見出しの幅・行の高さ）を捨てて、
    /// 次の `paint` で測り直す（M-021 §4.3、R-07。単位 #2）。呼び出し側が全体を無効化する。
    pub fn dpi_changed(&mut self) {
        self.menu_ranges = [(0.0, 0.0); 6];
        self.line_h = 0.0;
        self.tabs.dpi_changed();
        self.termbar.dpi_changed();
    }

    /// ウィンドウのタイトル：「無題-1 — Ultra Lightweight IDE」。タブが 0 個のときは製品名だけ（FR-022）。
    pub fn title(&self) -> String {
        match self.tabs.active_name() {
            Some(name) => messages::title(name),
            None => messages::PRODUCT_NAME.to_string(),
        }
    }

    // ---- 描画 ----

    /// `dirty` に交差する領域だけを描く（エディタ領域は背景のみ。単位 #2 の `EditorView` は
    /// [`Shell::paint_editor_base`] と [`Shell::paint_chrome`] の間に描く）。
    pub fn paint(&mut self, r: &mut dyn Renderer, dirty: RectDip) {
        self.paint_editor_base(r, dirty);
        self.paint_chrome(r, dirty);
    }

    /// エディタ領域の背景だけを塗る。エディタの本文はこの後に描き、その上に
    /// [`Shell::paint_chrome`] が周りの領域とフォーカス枠を重ねる（横スクロールで左へはみ出した
    /// 本文がツリー・分割線を汚さないようにするため。描画器にクリップが無い）。
    pub fn paint_editor_base(&self, r: &mut dyn Renderer, dirty: RectDip) {
        let l = &self.layout;
        if l.editor.intersects(&dirty) {
            r.fill_rect(l.editor, self.theme.bg);
        }
    }

    /// エディタ領域の背景以外（メニュー・ツリー・タブ・ターミナル・ステータスバー・フォーカス枠）を描く。
    pub fn paint_chrome(&mut self, r: &mut dyn Renderer, dirty: RectDip) {
        self.measure_menu(r);
        self.tabs
            .ensure_measured(&mut |s| r.measure_text(s, FontRole::Ui).w);
        if self.layout.term_header.is_some() {
            self.termbar
                .ensure_measured(&mut |s| r.measure_text(s, FontRole::Ui).w);
        }
        let t = self.theme;
        let l = self.layout;

        if l.menu.intersects(&dirty) {
            self.paint_menu_bar(r);
        }
        if let Some(tree) = l.tree
            && self.sidebar_mode == SidebarMode::Explorer
            && self.tree_hint
            && tree.intersects(&dirty)
        {
            r.fill_rect(tree, t.chrome_bg);
            let o = PointDip {
                x: tree.x + TEXT_PAD,
                y: tree.y + TEXT_PAD,
            };
            r.draw_text(messages::TREE_HINT, FontRole::Ui, o, t.chrome_fg);
        }
        for sp in [l.tree_splitter, l.term_splitter].into_iter().flatten() {
            if sp.intersects(&dirty) {
                r.fill_rect(sp, t.chrome_hover);
            }
        }
        if l.tabbar.intersects(&dirty) {
            self.tabs.paint(r, t, dirty, self.line_h);
        }
        if let Some(bar) = &self.conflict_bar
            && bar.rect.intersects(&dirty)
        {
            bar.paint(r, t);
        }
        if let Some(hd) = l.term_header
            && hd.intersects(&dirty)
        {
            self.termbar.paint(r, t, dirty, self.line_h);
        }
        // 本文：`TerminalView` が描く間（attached）は塗らない。未起動は背景だけ（案内文は出さない：A-004）
        if let Some(body) = l.terminal
            && !self.term_attached
            && body.intersects(&dirty)
        {
            r.fill_rect(body, t.bg);
        }
        if l.status.intersects(&dirty) {
            self.paint_status(r);
        }

        // フォーカス枠（領域の内側に 1 DIP）。
        if let Some(fr) = self.focus_rect()
            && fr.intersects(&dirty)
            && fr.w >= 2.0
            && fr.h >= 2.0
        {
            // stroke_rect は矩形の内側に線を引く（Renderer の契約）。領域の矩形をそのまま渡す。
            r.stroke_rect(fr, t.focus_border, 1.0);
        }
        // ツールチップは最後（エディタ・周りの領域・フォーカス枠の上に重ねる：A-010）
        self.tabs.paint_tooltip(r, t, dirty, self.line_h);
    }

    /// ステータスバー：右端から カーソル位置 → 文字コード → 改行コード → 未保存 → 読み取り専用
    /// （00_Screen_Common §3.3）。左端に Git 状態と通知（通知を優先し、入りきらなければ末尾を「…」で切る）。
    fn paint_status(&mut self, r: &mut dyn Renderer) {
        self.status_git_rect = None;
        let t = self.theme;
        let st = self.layout.status;
        r.fill_rect(st, t.chrome_bg);
        let d = &self.status_doc;
        // タブが 0 個のときは右側の文書の項目を出さない（FR-022）
        let items = if self.doc_visible {
            [
                self.status_cursor.as_deref(),
                Some(d.enc),
                Some(d.eol),
                d.dirty.then_some(messages::STATUS_DIRTY),
                d.read_only.then_some(messages::STATUS_READ_ONLY),
            ]
        } else {
            [None; 5]
        };
        // 右寄せ（右余白 8 DIP）・縦中央。UI フォント、chrome_fg。
        // カーソル位置（先頭の項目）は 1 打鍵ごとに変わるので、文字列のキャッシュに入れない
        // （入れると打鍵ごとに数 KB ずつ UI のキャッシュが増える：backlog の調査項目）。
        // `shape_status` で整形した枠 1 つの行を描く。整形されていなければ（試験の描画など）キャッシュしない描画
        let mut right = st.right() - STATUS_PAD;
        for (i, text) in items.into_iter().enumerate() {
            let Some(text) = text.filter(|s| !s.is_empty()) else {
                continue;
            };
            let shaped = if i == 0 { self.shaped_status() } else { None };
            let w = match shaped {
                Some(s) => s.width,
                None if i == 0 => r.measure_transient_text(text, FontRole::Ui).w,
                None => r.measure_text(text, FontRole::Ui).w,
            };
            let mut o = self.centered_text_origin(r, text, st, 0.0);
            o.x = (right - w).max(st.x);
            match shaped {
                Some(s) => r.draw_shaped(s, o, t.chrome_fg, &[]),
                None if i == 0 => r.draw_transient_text(text, FontRole::Ui, o, t.chrome_fg),
                None => r.draw_text(text, FontRole::Ui, o, t.chrome_fg),
            }
            right = o.x - STATUS_GAP;
        }
        let left = st.x + STATUS_PAD;
        let avail = right - left;
        if avail <= 0.0 {
            return;
        }
        let git_color = if self.status_git.has_conflict {
            t.warning
        } else {
            t.chrome_fg
        };
        let has_git = !self.status_git.text.is_empty();
        let mut git_rect = None;
        match &self.notice {
            None => {
                if has_git {
                    // ブランチ・変更件数・先行/遅れは頻繁に変わるため transient 描画のみ（INC-20261204-001）
                    let (text, gw) = fit_transient_text(r, &self.status_git.text, avail);
                    if !text.is_empty() {
                        let o = self.centered_transient_origin(r, &text, st, left);
                        r.draw_transient_text(&text, FontRole::Ui, o, git_color);
                        let git_x = (left - STATUS_GIT_HIT_PAD).max(st.x);
                        let git_right = (left + gw + STATUS_GIT_HIT_PAD).min(st.right());
                        git_rect = Some(RectDip {
                            x: git_x,
                            y: st.y,
                            w: (git_right - git_x).max(0.0),
                            h: st.h,
                        });
                    }
                }
            }
            Some(n) => {
                let mut notice_x = left;
                let mut notice_max_w = avail;
                if has_git {
                    let gw = r
                        .measure_transient_text(&self.status_git.text, FontRole::Ui)
                        .w;
                    let reserve = gw + STATUS_GAP;
                    if reserve <= avail * 0.4 && avail - reserve >= 80.0 {
                        let o = self.centered_transient_origin(r, &self.status_git.text, st, left);
                        r.draw_transient_text(&self.status_git.text, FontRole::Ui, o, git_color);
                        let git_x = (left - STATUS_GIT_HIT_PAD).max(st.x);
                        let git_right = (left + gw + STATUS_GIT_HIT_PAD).min(st.right());
                        git_rect = Some(RectDip {
                            x: git_x,
                            y: st.y,
                            w: (git_right - git_x).max(0.0),
                            h: st.h,
                        });
                        notice_x = left + reserve;
                        notice_max_w = right - notice_x;
                    }
                }
                let text = fit_text(r, &n.text, notice_max_w);
                if !text.is_empty() {
                    let mut o = self.centered_text_origin(r, &text, st, STATUS_PAD);
                    o.x = notice_x;
                    r.draw_text(
                        &text,
                        FontRole::Ui,
                        o,
                        if n.warning { t.warning } else { t.chrome_fg },
                    );
                }
            }
        }
        self.status_git_rect = git_rect;
    }

    /// メニュー見出しの x 範囲と行の高さを測る（初回だけ）。
    fn measure_menu(&mut self, r: &mut dyn Renderer) {
        if self.line_h > 0.0 {
            return;
        }
        let mut x = MENU_PAD / 2.0;
        for (i, label) in self.menu_labels().iter().enumerate() {
            let sz = r.measure_text(label, FontRole::Ui);
            self.line_h = sz.h.max(1.0);
            let w = sz.w + MENU_PAD * 2.0;
            self.menu_ranges[i] = (x, x + w);
            x += w;
        }
    }

    /// 矩形の縦中央・左端から `pad` の位置（文字の左上）。
    fn centered_text_origin(
        &self,
        r: &mut dyn Renderer,
        s: &str,
        area: RectDip,
        pad: f32,
    ) -> PointDip {
        let h = if self.line_h > 0.0 {
            self.line_h
        } else {
            r.measure_text(s, FontRole::Ui).h
        };
        PointDip {
            x: area.x + pad,
            y: area.y + ((area.h - h) / 2.0).max(0.0),
        }
    }

    /// 矩形の縦中央・指定した `x` の位置（文字の左上）。キャッシュを汚さない測定のみ使う。
    fn centered_transient_origin(
        &self,
        r: &mut dyn Renderer,
        s: &str,
        area: RectDip,
        x: f32,
    ) -> PointDip {
        let h = if self.line_h > 0.0 {
            self.line_h
        } else {
            r.measure_transient_text(s, FontRole::Ui).h
        };
        PointDip {
            x,
            y: area.y + ((area.h - h) / 2.0).max(0.0),
        }
    }

    /// フォーカス中の領域の矩形（`MenuBar` は枠なし）。
    fn focus_rect(&self) -> Option<RectDip> {
        let l = &self.layout;
        match self.focus {
            Area::Tree => l.tree,
            Area::Editor => Some(l.editor),
            Area::Terminal => match (l.term_header, l.terminal) {
                (Some(h), Some(b)) => Some(rect(h.x, h.y, h.w, b.bottom() - h.y)),
                (Some(h), None) => Some(h),
                _ => None,
            },
            Area::MenuBar => None,
        }
    }

    // ---- コマンド ----

    /// パネル・フォーカスのコマンドを適用する。状態が変わったら true（呼び出し側が再描画）。
    pub fn apply(&mut self, cmd: &Command) -> bool {
        // 専用ウィンドウはパネルの開閉・大きさ・フォーカスの巡回をしない
        if self.term_only {
            return false;
        }
        match *cmd {
            Command::ViewToggleTree => {
                self.panels.tree_visible = !self.panels.tree_visible;
                // 表示してもフォーカスは動かさない（A-011）。隠したときだけ退避（FR-019）。
                if !self.panels.tree_visible && self.focus == Area::Tree {
                    self.focus = Area::Editor;
                }
                self.relayout();
                true
            }
            Command::ViewToggleTerminal => {
                if self.panels.term_visible {
                    self.panels.term_visible = false;
                    if self.focus == Area::Terminal {
                        self.focus = Area::Editor;
                    }
                } else {
                    // 初回表示で高さを決め、以後は DIP の絶対値を保つ（§3.4）。
                    if self.panels.term_height.is_none() {
                        self.panels.term_height = Some(term_h(&self.panels, self.client));
                    }
                    self.panels.term_visible = true;
                    self.focus = Area::Terminal; // A-011
                }
                self.relayout();
                true
            }
            Command::ViewResizePanel(d) => self.resize_focused(f32::from(d)),
            Command::ViewFocusNext => self.cycle_focus(true),
            Command::ViewFocusPrev => self.cycle_focus(false),
            _ => false,
        }
    }

    /// フォーカス中のパネルの大きさを `d` DIP 変える（ツリー：幅、ターミナル：高さ）。
    fn resize_focused(&mut self, d: f32) -> bool {
        match self.focus {
            Area::Tree if self.panels.tree_visible => {
                let old = tree_w(&self.panels, self.client.w);
                let new = clamp_to(old + d, TREE_MIN, self.client.w * TREE_MAX_RATIO);
                if new == old {
                    return false;
                }
                self.panels.tree_width = new;
            }
            Area::Terminal if self.panels.term_visible => {
                let old = term_h(&self.panels, self.client);
                let new = clamp_to(old + d, TERM_MIN, self.client.h * TERM_MAX_RATIO);
                if new == old {
                    return false;
                }
                self.panels.term_height = Some(new);
            }
            _ => return false,
        }
        self.relayout();
        true
    }

    /// 表示中の [Tree, Editor, Terminal] を巡回する。
    fn cycle_focus(&mut self, forward: bool) -> bool {
        let order = [
            (Area::Tree, self.panels.tree_visible),
            (Area::Editor, true),
            (Area::Terminal, self.panels.term_visible),
        ];
        let mut visible = [Area::Editor; 3];
        let mut n = 0;
        for (a, v) in order {
            if v {
                visible[n] = a;
                n += 1;
            }
        }
        let visible = &visible[..n];
        let next = match visible.iter().position(|&a| a == self.focus) {
            Some(i) if forward => visible[(i + 1) % n],
            Some(i) => visible[(i + n - 1) % n],
            // メニューバーなど巡回の外から：先頭／末尾へ。
            None if forward => visible[0],
            None => visible[n - 1],
        };
        let changed = next != self.focus;
        self.focus = next;
        changed
    }

    // ---- キー ----

    /// キー押下（M-029 §4.3）。順序：IME 変換中は素通し → Alt+F4（`AppExit`）→ メニューバー
    /// （Alt 単独・F10・Alt＋英字・`Focused` 中の ←→↓↑Enter Esc）→ エディタのメニュー
    /// （フォーカスがエディタのときの Shift+F10・アプリケーションキー：`open_menu`）→ `keymap::lookup`。
    ///
    /// `PassToView`／`PassToShell` は何もせず `handled == false`（送信は後続の単位）。
    /// `Run(ViewFocusNext／Prev)` はここで巡回を適用し、コマンドとしては返さない。
    /// Shell より先に別の部品（検索・置換バーなど）がキーを処理したことを伝える。Alt の後に他のキーが来たので
    /// Alt 単独の待機を取り消す（Alt+C の Alt の離しでメニューバーへ入らないように）。
    pub fn key_taken(&mut self, vk: u16) {
        self.menubar.disarm(vk);
    }

    pub fn on_key_down(&mut self, e: &KeyEvent, ctx: &CommandContext) -> InputResult {
        let mut out = InputResult::default();
        if e.composing {
            self.menubar.disarm(e.vk);
            return out;
        }
        if e.alt && !e.ctrl && !e.shift && e.vk == vk::F4 {
            self.menubar.disarm(e.vk);
            out.commands.push(Command::AppExit);
            out.handled = true;
            return out;
        }
        if !self.term_only && self.chord_key_down(e, &mut out) {
            out.handled = true;
            return out;
        }
        if !self.term_only
            && self.menu_bar_state() == MenuBarState::Inactive
            && let Some(command) = keymap::conflict_shortcut(self.focus, e, ctx)
        {
            self.menubar.disarm(e.vk);
            out.commands.push(command);
            out.handled = true;
            return out;
        }
        if self.menubar_key_down(e, ctx, &mut out) {
            out.handled = true;
            return out;
        }
        // Shift+F10・アプリケーションキー：フォーカスがエディタなら右クリックと同じメニュー（U10・U11）
        if self.focus == Area::Editor
            && !e.ctrl
            && !e.alt
            && (e.vk == VK_APPS || (e.shift && e.vk == vk::F10))
        {
            let anchor = self.caret_rect.map_or(
                PointDip {
                    x: self.layout.editor.x,
                    y: self.layout.editor.y,
                },
                |c| PointDip {
                    x: c.x,
                    y: c.bottom(),
                },
            );
            out.open_menu = Some(self.editor_menu(anchor, ctx));
            out.handled = true;
            return out;
        }
        let chord = KeyChord::from_event(e);
        let action = if self.term_only {
            keymap::term_window_lookup(chord, false)
        } else {
            keymap::lookup(self.focus, chord, false)
        };
        if let KeyAction::Run(cmd) = action {
            out.handled = true;
            // 押し続けで専用ウィンドウを次々に開かない（KW03）
            if e.repeat && cmd == Command::TerminalNewWindow {
                return out;
            }
            self.run_or_queue(cmd, &mut out);
        }
        out
    }

    /// キー解放。Alt の解放だけを見る（Alt 単独でメニューバーへ。`handled` は常に true）。
    pub fn on_key_up(&mut self, e: &KeyEvent, _ctx: &CommandContext) -> InputResult {
        self.menubar_key_up(e)
    }

    // ---- マウス ----

    /// どの分割線の上か（当たり判定は分割線の矩形＝幅 4 DIP）。
    fn splitter_at(&self, p: PointDip) -> Option<Splitter> {
        if self.layout.tree_splitter.is_some_and(|s| s.contains(p)) {
            Some(Splitter::Tree)
        } else if self.layout.term_splitter.is_some_and(|s| s.contains(p)) {
            Some(Splitter::Term)
        } else {
            None
        }
    }

    /// メニュー見出しの番号（`p` がメニューバー内で見出しの上のとき）。
    pub fn menu_title_at(&self, p: PointDip) -> Option<usize> {
        if !self.layout.menu.contains(p) {
            return None;
        }
        self.menu_ranges[..self.menus().len()]
            .iter()
            .position(|&(x0, x1)| p.x >= x0 && p.x < x1)
    }

    fn area_at(&self, p: PointDip) -> Option<Area> {
        let l = &self.layout;
        if l.tree.is_some_and(|r| r.contains(p)) {
            Some(Area::Tree)
        } else if l.tabbar.contains(p) || l.editor.contains(p) {
            Some(Area::Editor)
        } else if l.term_header.is_some_and(|r| r.contains(p))
            || l.terminal.is_some_and(|r| r.contains(p))
        {
            Some(Area::Terminal)
        } else {
            None
        }
    }

    /// マウス入力。分割線のドラッグ・メニュー見出し・領域のフォーカスに加えて、タブバーの操作
    /// （単位 #4：R-09〜R-11）を受ける：
    /// - 左 `Down`：タブ本体は `command = TabActivate`、閉じるボタンは押下を覚えて `Up` が同じ閉じる
    ///   ボタンの上なら `TabCloseId`、矢印は `step`。中ボタンは `Down`・`Up` が同じタブなら `TabCloseId`。
    ///   右 `Down` はタブのメニュー（`tab_menu`）。
    /// - `Move`・`Hover`・`Leave`：ホバーとツールチップ（分割線のドラッグ中は更新しない）。
    ///
    /// タブバーのクリックはエディタへは渡さない（呼び出し側は `EditorView::contains(pos)` で判定する。
    /// エディタの領域にタブバーは含まれない）。
    pub fn on_mouse(&mut self, e: &MouseEvent) -> MouseResult {
        let mut res = MouseResult::default();
        // クリックでツールチップを消す（どの領域でも）
        if matches!(e.kind, MouseKind::Down | MouseKind::DoubleClick) {
            res.invalidate = self.tabs.hide_tooltip();
            if self.cancel_chord().is_some() {
                res.repaint = true;
            }
        }
        if self.drag.is_none()
            && let Some(bar) = self.conflict_bar.as_mut()
        {
            let hit = bar.hit(e.pos);
            if matches!(e.kind, MouseKind::Move | MouseKind::Leave) {
                let hover = if e.kind == MouseKind::Leave {
                    None
                } else {
                    hit
                };
                if bar.hover != hover {
                    bar.hover = hover;
                    res.invalidate = tabbar::union_opt(res.invalidate, Some(bar.rect));
                    res.track_hover = hover.is_some();
                }
            }
            if e.button == MouseButton::Left {
                match e.kind {
                    MouseKind::Down if bar.rect.contains(e.pos) => {
                        bar.pressed = hit;
                        return res;
                    }
                    MouseKind::Up if bar.pressed.is_some() => {
                        let press = bar.pressed.take();
                        if press == hit {
                            res.command = hit.map(|button| button.command());
                        }
                        return res;
                    }
                    _ => {}
                }
            }
        }
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                if let Some(which) = self.splitter_at(e.pos) {
                    let (start_pos, start_size) = match which {
                        Splitter::Tree => (e.pos.x, tree_w(&self.panels, self.client.w)),
                        Splitter::Term => (e.pos.y, term_h(&self.panels, self.client)),
                    };
                    self.drag = Some(SplitterDrag {
                        which,
                        start_pos,
                        start_size,
                    });
                    res.capture = Some(true);
                } else if let Some(i) = self.menu_title_at(e.pos) {
                    res.open_menu = Some(i);
                } else if !self.term_only
                    && e.kind == MouseKind::Down
                    && self.status_git_rect.is_some_and(|r| r.contains(e.pos))
                {
                    res.command = Some(Command::GitSwitchBranch);
                } else {
                    let mut keep_focus = false;
                    if self.layout.tabbar.contains(e.pos) {
                        let m = self.tabs.down(e, e.kind == MouseKind::DoubleClick);
                        self.merge_tab(&mut res, m, e.pos);
                    } else if self.in_term_header(e.pos) {
                        // ＋ と × の押下ではフォーカスを動かさない（＋は app が移す。TB06・TB10）
                        let m = self.termbar.down(e);
                        keep_focus =
                            m.command == Some(Command::TerminalNew) || self.termbar.has_press();
                        self.merge_term(&mut res, m);
                    }
                    if !keep_focus
                        && let Some(a) = self.area_at(e.pos)
                        && a != self.focus
                    {
                        self.focus = a;
                        res.repaint = true;
                    }
                }
            }
            MouseKind::Down if self.layout.tabbar.contains(e.pos) => {
                // 中・右ボタン
                let m = self.tabs.down(e, false);
                self.merge_tab(&mut res, m, e.pos);
            }
            MouseKind::Down if self.in_term_header(e.pos) => {
                // 中・右ボタン：フォーカスは変えない（TB10）
                let m = self.termbar.down(e);
                self.merge_term(&mut res, m);
            }
            MouseKind::Move => {
                if let Some(d) = self.drag {
                    res.repaint = self.drag_to(d, e.pos);
                } else {
                    let m = self.tabs.moved(e.pos);
                    self.merge_tab(&mut res, m, e.pos);
                    let m = self.termbar.moved(e.pos);
                    self.merge_term(&mut res, m);
                }
            }
            MouseKind::Up if e.button == MouseButton::Left && self.drag.is_some() => {
                self.drag = None;
                res.capture = Some(false);
            }
            MouseKind::Up if matches!(e.button, MouseButton::Left | MouseButton::Middle) => {
                let m = self.tabs.up(e);
                self.merge_tab(&mut res, m, e.pos);
                // 見出しの外で離しても `pressed` を残さない
                let m = self.termbar.up(e);
                self.merge_term(&mut res, m);
            }
            MouseKind::Hover if self.drag.is_none() => {
                let m = self.tabs.hover_event(e.pos);
                self.merge_tab(&mut res, m, e.pos);
            }
            MouseKind::Leave => {
                let m = self.tabs.leave();
                self.merge_tab(&mut res, m, e.pos);
                let m = self.termbar.leave();
                self.merge_term(&mut res, m);
            }
            _ => {}
        }
        res
    }

    /// タブバーの結果を `MouseResult` に写す。右クリックならメニューを作って持ち主を覚える。
    fn merge_tab(&mut self, res: &mut MouseResult, m: tabbar::TabMouse, pos: PointDip) {
        if m.command.is_some() {
            res.command = m.command;
        }
        res.invalidate = tabbar::union_opt(res.invalidate, m.invalidate);
        res.track_hover |= m.track_hover;
        if let Some(id) = m.menu_for {
            self.popup_owner = PopupOwner::Tab(id);
            res.tab_menu = Some(tabbar::tab_menu(pos, self.tabs.has_path(id)));
        }
    }

    /// ターミナルの見出しの結果を `MouseResult` に写す。
    fn merge_term(&mut self, res: &mut MouseResult, m: termbar::TermMouse) {
        if m.command.is_some() {
            res.command = m.command;
        }
        res.invalidate = tabbar::union_opt(res.invalidate, m.invalidate);
        res.track_hover |= m.track_hover;
    }

    /// `p` がターミナルの見出し（パネル表示中のみ）の中か。
    fn in_term_header(&self, p: PointDip) -> bool {
        self.layout.term_header.is_some_and(|r| r.contains(p))
    }

    /// ドラッグ位置に合わせてパネルの大きさを更新する。変わったら true。
    fn drag_to(&mut self, d: SplitterDrag, pos: PointDip) -> bool {
        match d.which {
            Splitter::Tree => {
                let new = clamp_to(
                    d.start_size + (pos.x - d.start_pos),
                    TREE_MIN,
                    self.client.w * TREE_MAX_RATIO,
                );
                if new == self.panels.tree_width {
                    return false;
                }
                self.panels.tree_width = new;
            }
            Splitter::Term => {
                // 上へ動かすと高くなる。
                let new = clamp_to(
                    d.start_size - (pos.y - d.start_pos),
                    TERM_MIN,
                    self.client.h * TERM_MAX_RATIO,
                );
                if self.panels.term_height == Some(new) {
                    return false;
                }
                self.panels.term_height = Some(new);
            }
        }
        self.relayout();
        true
    }

    /// エディタのキャレットの矩形を覚える（Shift+F10・アプリケーションキーのメニューの位置。
    /// `EditorView::caret_rects().0`。ハンドラーの呼び出しの後に毎回渡してよい。変換中は変換中のカーソル）。
    pub fn set_caret_rect(&mut self, caret: Option<RectDip>) {
        self.caret_rect = caret;
    }

    /// エディタの本文での右ボタンの押下なら、右クリックメニュー（切り取り・コピー・貼り付け・
    /// すべて選択）を作って返す（`anchor` ＝マウスの位置。カーソル・選択・フォーカスは動かさない：
    /// U09、A-003）。呼び出し側が `Window::popup_menu(m, shell.menu_style())` へ渡す。結果は
    /// `on_menu_result` で返す。本文の外・他のボタン・他のイベントなら `None`。
    pub fn editor_context_menu(
        &mut self,
        view: &EditorView,
        e: &MouseEvent,
        ctx: &CommandContext,
    ) -> Option<PopupMenu> {
        view.wants_context_menu(e)
            .then(|| self.editor_menu(e.pos, ctx))
    }

    /// 位置に応じたマウスカーソル（ドラッグ中は分割線の向きを保つ）。
    pub fn cursor_at(&self, p: PointDip) -> CursorShape {
        let which = match self.drag {
            Some(d) => Some(d.which),
            None => self.splitter_at(p),
        };
        match which {
            Some(Splitter::Tree) => CursorShape::SizeWE,
            Some(Splitter::Term) => CursorShape::SizeNS,
            None => CursorShape::Arrow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::LIGHT;

    const C1200: SizeDip = SizeDip {
        w: 1200.0,
        h: 800.0,
    };

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[track_caller]
    fn assert_rect(got: RectDip, x: f32, y: f32, w: f32, h: f32) {
        assert!(
            near(got.x, x) && near(got.y, y) && near(got.w, w) && near(got.h, h),
            "got {got:?}, want ({x}, {y}, {w}, {h})"
        );
    }

    fn pt(x: f32, y: f32) -> PointDip {
        PointDip { x, y }
    }

    fn panels(tree_width: f32, term: Option<f32>, term_visible: bool) -> PanelState {
        PanelState {
            tree_visible: true,
            tree_width,
            term_visible,
            term_height: term,
        }
    }

    // ---- T020：Layout ----

    #[test]
    fn layout_default_tree_only() {
        let l = Shell::layout(C1200, &PanelState::default());
        assert_rect(l.menu, 0.0, 0.0, 1200.0, 26.0);
        assert_rect(l.status, 0.0, 776.0, 1200.0, 24.0);
        assert_rect(l.tree.unwrap(), 0.0, 26.0, 240.0, 750.0);
        assert_rect(l.tree_splitter.unwrap(), 240.0, 26.0, 4.0, 750.0);
        assert_rect(l.tabbar, 244.0, 26.0, 956.0, 30.0);
        assert_rect(l.editor, 244.0, 56.0, 956.0, 720.0);
        assert!(l.term_splitter.is_none() && l.term_header.is_none() && l.terminal.is_none());
    }

    #[test]
    fn layout_tree_width_range() {
        let l = Shell::layout(C1200, &panels(119.0, None, false));
        assert_rect(l.tree.unwrap(), 0.0, 26.0, 120.0, 750.0);
        let l = Shell::layout(C1200, &panels(120.0, None, false));
        assert_rect(l.tree.unwrap(), 0.0, 26.0, 120.0, 750.0);
        // 上限は幅の 0.6 倍（720）。
        let l = Shell::layout(C1200, &panels(720.0, None, false));
        assert_rect(l.tree.unwrap(), 0.0, 26.0, 720.0, 750.0);
        let l = Shell::layout(C1200, &panels(721.0, None, false));
        assert_rect(l.tree.unwrap(), 0.0, 26.0, 720.0, 750.0);
        assert_rect(l.editor, 724.0, 56.0, 476.0, 720.0);
    }

    #[test]
    fn layout_terminal_default_30_percent() {
        let l = Shell::layout(C1200, &panels(240.0, None, true));
        // th = 750 × 0.3 = 225。エディタ = 750 − 30 − 229 = 491。
        assert_rect(l.editor, 244.0, 56.0, 956.0, 491.0);
        assert_rect(l.term_splitter.unwrap(), 244.0, 547.0, 956.0, 4.0);
        assert_rect(l.term_header.unwrap(), 244.0, 551.0, 956.0, 22.0);
        assert_rect(l.terminal.unwrap(), 244.0, 573.0, 956.0, 203.0);
        // 下端はステータスバーの上端。
        assert!(near(l.terminal.unwrap().bottom(), l.status.y));
    }

    #[test]
    fn layout_terminal_height_range() {
        // 下限 80。
        let l = Shell::layout(C1200, &panels(240.0, Some(50.0), true));
        let (h, b) = (l.term_header.unwrap(), l.terminal.unwrap());
        assert!(near(b.bottom() - h.y, 80.0));
        // 上限は client.h × 0.8 = 640。
        let l = Shell::layout(C1200, &panels(240.0, Some(2000.0), true));
        let (h, b) = (l.term_header.unwrap(), l.terminal.unwrap());
        assert!(near(b.bottom() - h.y, 640.0));
        assert_rect(l.editor, 244.0, 56.0, 956.0, 750.0 - 30.0 - 644.0);
    }

    #[test]
    fn layout_hidden_panels_expand_editor() {
        let mut p = PanelState {
            tree_visible: false,
            ..PanelState::default()
        };
        let l = Shell::layout(C1200, &p);
        assert!(l.tree.is_none() && l.tree_splitter.is_none());
        assert_rect(l.tabbar, 0.0, 26.0, 1200.0, 30.0);
        assert_rect(l.editor, 0.0, 56.0, 1200.0, 720.0);
        assert!(near(l.editor.bottom(), l.status.y));
        // ターミナルだけ表示。
        p.term_visible = true;
        let l = Shell::layout(C1200, &p);
        assert_rect(l.editor, 0.0, 56.0, 1200.0, 491.0);
        assert_rect(l.terminal.unwrap(), 0.0, 573.0, 1200.0, 203.0);
    }

    #[test]
    fn layout_minimum_size_has_no_negative_values() {
        let min = SizeDip { w: 480.0, h: 320.0 };
        for p in [
            PanelState::default(),
            panels(1000.0, Some(1000.0), true),
            panels(120.0, Some(80.0), true),
            PanelState {
                tree_visible: false,
                tree_width: 240.0,
                term_visible: true,
                term_height: Some(256.0),
            },
        ] {
            let l = Shell::layout(min, &p);
            let all = [
                Some(l.menu),
                l.tree,
                l.tree_splitter,
                Some(l.tabbar),
                Some(l.editor),
                l.term_splitter,
                l.term_header,
                l.terminal,
                Some(l.status),
            ];
            for r in all.into_iter().flatten() {
                assert!(
                    r.x >= 0.0 && r.y >= 0.0 && r.w >= 0.0 && r.h >= 0.0,
                    "{r:?}"
                );
                assert!(r.right() <= 480.01 && r.bottom() <= 320.01, "{r:?}");
            }
        }
        // 極端に小さくても panic しない。
        let _ = Shell::layout(SizeDip { w: 10.0, h: 10.0 }, &panels(240.0, None, true));
        let _ = Shell::layout(SizeDip { w: 0.0, h: 0.0 }, &PanelState::default());
    }

    // ---- T027：パネル操作 ----

    fn shell() -> Shell {
        let mut s = Shell::new(&LIGHT);
        s.set_client_size(C1200);
        s
    }

    #[test]
    fn initial_state() {
        let s = shell();
        assert_eq!(s.focus(), Area::Editor);
        assert_eq!(*s.panels(), PanelState::default());
        assert_eq!(s.title(), "無題-1 — Ultra Lightweight IDE");
    }

    #[test]
    fn toggle_tree_restores_previous_width() {
        let mut s = shell();
        s.panels.tree_width = 300.0;
        assert!(s.apply(&Command::ViewToggleTree));
        assert!(s.current_layout().tree.is_none());
        assert!(s.apply(&Command::ViewToggleTree));
        assert_rect(s.current_layout().tree.unwrap(), 0.0, 26.0, 300.0, 750.0);
        assert_eq!(s.panels().tree_width, 300.0);
    }

    #[test]
    fn hiding_focused_panel_moves_focus_to_editor() {
        let mut s = shell();
        s.set_focus(Area::Tree);
        s.apply(&Command::ViewToggleTree);
        assert_eq!(s.focus(), Area::Editor);
        // エディタにフォーカスがあるなら閉じても動かない。
        s.apply(&Command::ViewToggleTree);
        s.apply(&Command::ViewToggleTree);
        assert_eq!(s.focus(), Area::Editor);
        // ターミナル。
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.focus(), Area::Terminal);
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn showing_terminal_focuses_it_but_showing_tree_does_not() {
        let mut s = shell();
        s.apply(&Command::ViewToggleTree); // 隠す
        assert_eq!(s.focus(), Area::Editor);
        s.apply(&Command::ViewToggleTree); // 表示
        assert_eq!(s.focus(), Area::Editor);
        s.apply(&Command::ViewToggleTerminal);
        assert!(s.panels().term_visible);
        assert_eq!(s.focus(), Area::Terminal);
    }

    #[test]
    fn terminal_remembers_height_and_first_show_is_30_percent() {
        let mut s = shell();
        assert_eq!(s.panels().term_height, None);
        s.apply(&Command::ViewToggleTerminal);
        assert!(near(s.panels().term_height.unwrap(), 225.0));
        s.apply(&Command::ViewResizePanel(16));
        s.apply(&Command::ViewToggleTerminal);
        s.apply(&Command::ViewToggleTerminal);
        assert!(near(s.panels().term_height.unwrap(), 241.0));
    }

    #[test]
    fn resize_tree_with_keys_and_stops_at_range() {
        let mut s = shell();
        s.set_focus(Area::Tree);
        assert!(s.apply(&Command::ViewResizePanel(16)));
        assert_eq!(s.panels().tree_width, 256.0);
        assert!(s.apply(&Command::ViewResizePanel(-16)));
        assert!(s.apply(&Command::ViewResizePanel(-16)));
        assert_eq!(s.panels().tree_width, 224.0);
        // 下限 120。
        s.panels.tree_width = 120.0;
        assert!(!s.apply(&Command::ViewResizePanel(-16)));
        assert_eq!(s.panels().tree_width, 120.0);
        s.panels.tree_width = 125.0;
        assert!(s.apply(&Command::ViewResizePanel(-16)));
        assert_eq!(s.panels().tree_width, 120.0);
        // 上限 720。
        s.panels.tree_width = 710.0;
        assert!(s.apply(&Command::ViewResizePanel(16)));
        assert_eq!(s.panels().tree_width, 720.0);
        assert!(!s.apply(&Command::ViewResizePanel(16)));
    }

    #[test]
    fn resize_terminal_with_keys_and_stops_at_range() {
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal); // フォーカスはターミナル
        let h0 = s.panels().term_height.unwrap();
        assert!(s.apply(&Command::ViewResizePanel(16)));
        assert!(near(s.panels().term_height.unwrap(), h0 + 16.0));
        assert!(s.apply(&Command::ViewResizePanel(-16)));
        assert!(near(s.panels().term_height.unwrap(), h0));
        s.panels.term_height = Some(80.0);
        assert!(!s.apply(&Command::ViewResizePanel(-16)));
        assert_eq!(s.panels().term_height, Some(80.0));
        s.panels.term_height = Some(635.0);
        assert!(s.apply(&Command::ViewResizePanel(16)));
        assert_eq!(s.panels().term_height, Some(640.0));
        assert!(!s.apply(&Command::ViewResizePanel(16)));
    }

    #[test]
    fn resize_does_nothing_when_editor_focused() {
        let mut s = shell();
        assert_eq!(s.focus(), Area::Editor);
        let before = *s.panels();
        assert!(!s.apply(&Command::ViewResizePanel(16)));
        assert!(!s.apply(&Command::ViewResizePanel(-16)));
        assert_eq!(*s.panels(), before);
    }

    #[test]
    fn shrinking_window_keeps_values_but_fits_layout() {
        let mut s = shell();
        s.panels.tree_width = 700.0;
        s.set_client_size(SizeDip { w: 480.0, h: 320.0 });
        assert_eq!(s.panels().tree_width, 700.0);
        // 480 × 0.6 = 288 に収まる。
        assert_rect(s.current_layout().tree.unwrap(), 0.0, 26.0, 288.0, 270.0);
        // 戻すと元の幅。
        s.set_client_size(C1200);
        assert_rect(s.current_layout().tree.unwrap(), 0.0, 26.0, 700.0, 750.0);
    }

    #[test]
    fn focus_cycles_over_visible_areas() {
        let mut s = shell();
        // [Tree, Editor]（ターミナル非表示）
        assert!(s.apply(&Command::ViewFocusNext));
        assert_eq!(s.focus(), Area::Tree);
        assert!(s.apply(&Command::ViewFocusNext));
        assert_eq!(s.focus(), Area::Editor);
        assert!(s.apply(&Command::ViewFocusPrev));
        assert_eq!(s.focus(), Area::Tree);
        assert!(s.apply(&Command::ViewFocusPrev));
        assert_eq!(s.focus(), Area::Editor);
        // [Tree, Editor, Terminal]
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.focus(), Area::Terminal);
        s.apply(&Command::ViewFocusNext);
        assert_eq!(s.focus(), Area::Tree);
        s.apply(&Command::ViewFocusPrev);
        assert_eq!(s.focus(), Area::Terminal);
        // ツリー非表示なら飛ばす：[Editor, Terminal]
        s.apply(&Command::ViewToggleTree);
        s.apply(&Command::ViewFocusNext);
        assert_eq!(s.focus(), Area::Editor);
        s.apply(&Command::ViewFocusPrev);
        assert_eq!(s.focus(), Area::Terminal);
        // メニューバーからは先頭／末尾へ。
        s.set_focus(Area::MenuBar);
        s.apply(&Command::ViewFocusNext);
        assert_eq!(s.focus(), Area::Editor);
        s.set_focus(Area::MenuBar);
        s.apply(&Command::ViewFocusPrev);
        assert_eq!(s.focus(), Area::Terminal);
    }

    #[test]
    fn unrelated_commands_change_nothing() {
        let mut s = shell();
        let before = *s.panels();
        assert!(!s.apply(&Command::FileNew));
        assert!(!s.apply(&Command::AppExit));
        assert_eq!(*s.panels(), before);
        assert_eq!(s.focus(), Area::Editor);
    }

    // ---- T028：マウス ----

    fn ev(kind: MouseKind, x: f32, y: f32) -> MouseEvent {
        MouseEvent {
            kind,
            button: MouseButton::Left,
            pos: pt(x, y),
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    #[test]
    fn cursor_over_splitters() {
        let mut s = shell();
        // ツリーの分割線は x = 240..244。
        assert_eq!(s.cursor_at(pt(242.0, 300.0)), CursorShape::SizeWE);
        assert_eq!(s.cursor_at(pt(240.0, 300.0)), CursorShape::SizeWE);
        assert_eq!(s.cursor_at(pt(244.0, 300.0)), CursorShape::Arrow);
        assert_eq!(s.cursor_at(pt(239.9, 300.0)), CursorShape::Arrow);
        assert_eq!(s.cursor_at(pt(600.0, 300.0)), CursorShape::Arrow);
        // ターミナルの分割線（y = 547..551）は表示時だけ。
        assert_eq!(s.cursor_at(pt(600.0, 549.0)), CursorShape::Arrow);
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.cursor_at(pt(600.0, 549.0)), CursorShape::SizeNS);
        assert_eq!(s.cursor_at(pt(600.0, 551.0)), CursorShape::Arrow);
        // ツリー非表示なら分割線は無い。
        s.apply(&Command::ViewToggleTree);
        assert_eq!(s.cursor_at(pt(242.0, 300.0)), CursorShape::Arrow);
    }

    #[test]
    fn drag_tree_splitter() {
        let mut s = shell();
        let r = s.on_mouse(&ev(MouseKind::Down, 242.0, 300.0));
        assert_eq!(r.capture, Some(true));
        // ドラッグ中はカーソルが分割線の外でも保たれる。
        let r = s.on_mouse(&ev(MouseKind::Move, 322.0, 300.0));
        assert!(r.repaint);
        assert_eq!(r.capture, None);
        assert_eq!(s.panels().tree_width, 320.0);
        assert_eq!(s.cursor_at(pt(600.0, 100.0)), CursorShape::SizeWE);
        let r = s.on_mouse(&ev(MouseKind::Up, 322.0, 300.0));
        assert_eq!(r.capture, Some(false));
        assert_eq!(s.panels().tree_width, 320.0);
        assert_eq!(s.cursor_at(pt(600.0, 100.0)), CursorShape::Arrow);
        // ドラッグ後の Move は何もしない。
        let r = s.on_mouse(&ev(MouseKind::Move, 500.0, 300.0));
        assert!(!r.repaint);
        assert_eq!(s.panels().tree_width, 320.0);
    }

    #[test]
    fn drag_stops_at_range() {
        let mut s = shell();
        s.on_mouse(&ev(MouseKind::Down, 242.0, 300.0));
        s.on_mouse(&ev(MouseKind::Move, 5.0, 300.0));
        assert_eq!(s.panels().tree_width, 120.0);
        s.on_mouse(&ev(MouseKind::Move, 1190.0, 300.0));
        assert_eq!(s.panels().tree_width, 720.0);
        // 開始位置に戻せば元の幅。
        let r = s.on_mouse(&ev(MouseKind::Move, 242.0, 300.0));
        assert!(r.repaint);
        assert_eq!(s.panels().tree_width, 240.0);
    }

    #[test]
    fn drag_terminal_splitter_up_grows() {
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal);
        let h0 = s.panels().term_height.unwrap();
        let r = s.on_mouse(&ev(MouseKind::Down, 600.0, 549.0));
        assert_eq!(r.capture, Some(true));
        s.on_mouse(&ev(MouseKind::Move, 600.0, 509.0));
        assert!(near(s.panels().term_height.unwrap(), h0 + 40.0));
        s.on_mouse(&ev(MouseKind::Move, 600.0, 700.0));
        assert_eq!(s.panels().term_height, Some(80.0)); // 下限で止まる
        s.on_mouse(&ev(MouseKind::Up, 600.0, 700.0));
        assert_eq!(s.cursor_at(pt(0.0, 0.0)), CursorShape::Arrow);
    }

    #[test]
    fn clicking_areas_moves_focus() {
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.focus(), Area::Terminal);
        let r = s.on_mouse(&ev(MouseKind::Down, 100.0, 300.0));
        assert!(r.repaint && r.capture.is_none());
        assert_eq!(s.focus(), Area::Tree);
        // エディタ本体。
        s.on_mouse(&ev(MouseKind::Down, 600.0, 300.0));
        assert_eq!(s.focus(), Area::Editor);
        // ターミナルの見出し・本体。
        s.set_focus(Area::Tree);
        s.on_mouse(&ev(MouseKind::Down, 600.0, 560.0));
        assert_eq!(s.focus(), Area::Terminal);
        s.set_focus(Area::Tree);
        s.on_mouse(&ev(MouseKind::Down, 600.0, 650.0));
        assert_eq!(s.focus(), Area::Terminal);
        // タブバーはエディタ。
        let r = s.on_mouse(&ev(MouseKind::Down, 600.0, 40.0));
        assert!(r.repaint);
        assert_eq!(s.focus(), Area::Editor);
        // 既にフォーカスのある領域のクリックは再描画不要。
        let r = s.on_mouse(&ev(MouseKind::Down, 600.0, 300.0));
        assert!(!r.repaint);
        // ステータスバーでは動かない。
        s.on_mouse(&ev(MouseKind::Down, 600.0, 790.0));
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn right_click_does_not_move_focus_or_drag() {
        let mut s = shell();
        let mut e = ev(MouseKind::Down, 100.0, 300.0);
        e.button = MouseButton::Right;
        assert_eq!(s.on_mouse(&e), MouseResult::default());
        e.pos = pt(242.0, 300.0);
        assert_eq!(s.on_mouse(&e), MouseResult::default());
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn menu_title_click_is_reported() {
        use ulide_platform::fake::RecordingRenderer;
        let mut s = shell();
        let mut rr = RecordingRenderer::new();
        s.paint(&mut rr, rect(0.0, 0.0, 1200.0, 800.0));
        // 各見出しの範囲は連続し、クリックで番号が返る。
        let ranges = *s.menu_title_ranges();
        for (i, (x0, x1)) in ranges.iter().enumerate() {
            assert!(x1 > x0);
            let mid = (x0 + x1) / 2.0;
            let r = s.on_mouse(&ev(MouseKind::Down, mid, 13.0));
            assert_eq!(r.open_menu, Some(i));
            assert!(!r.repaint && r.capture.is_none());
        }
        assert_eq!(s.menu_title_at(pt(ranges[5].1 + 1.0, 13.0)), None);
        assert_eq!(s.menu_title_at(pt(ranges[0].0 + 1.0, 30.0)), None);
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn tree_hint_off_leaves_the_tree_area_to_the_tree_view() {
        // 単位 #8（R-09）：ワークスペースがあるときはツリー領域の背景・案内文を描かない
        use ulide_platform::fake::{DrawOp, RecordingRenderer};
        let mut s = shell();
        let hint_drawn = |s: &mut Shell| {
            let mut rr = RecordingRenderer::new();
            s.paint(&mut rr, rect(0.0, 0.0, 1200.0, 800.0));
            rr.ops
                .iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == messages::TREE_HINT))
        };
        assert!(hint_drawn(&mut s));
        assert_eq!(s.tree_rect(), s.current_layout().tree);
        s.set_tree_hint(false);
        assert!(!hint_drawn(&mut s));
        s.set_tree_hint(true);
        assert!(hint_drawn(&mut s));
        assert!(s.apply(&Command::ViewToggleTree));
        assert_eq!(s.tree_rect(), None);
    }

    // ---- T036：キー入力とフォーカス巡回 ----

    use crate::command::CommandContext;
    use ulide_platform::ui::KeyEvent;

    const CX: CommandContext = CommandContext::for_this_unit();

    fn key(v: u16, mods: &str) -> KeyEvent {
        KeyEvent {
            vk: v,
            ctrl: mods.contains('C'),
            shift: mods.contains('S'),
            alt: mods.contains('A'),
            repeat: false,
            composing: false,
        }
    }

    const F6: u16 = 0x75;

    #[test]
    fn f6_cycles_over_visible_areas_only() {
        let mut s = shell();
        // [Tree, Editor]（ターミナル非表示）：Editor → Tree → Editor。
        for want in [Area::Tree, Area::Editor, Area::Tree] {
            let r = s.on_key_down(&key(F6, ""), &CX);
            assert!(r.handled && r.repaint);
            assert_eq!(s.focus(), want);
        }
        // 巡回はシェル内で適用し、コマンドとしては返さない。
        assert!(s.on_key_down(&key(F6, ""), &CX).commands.is_empty());
        assert_eq!(s.focus(), Area::Editor);
        // Shift+F6 は逆順。
        for want in [Area::Tree, Area::Editor] {
            let r = s.on_key_down(&key(F6, "S"), &CX);
            assert!(r.handled && r.repaint && r.commands.is_empty());
            assert_eq!(s.focus(), want);
        }
        // [Tree, Editor, Terminal]
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.focus(), Area::Terminal);
        for want in [Area::Tree, Area::Editor, Area::Terminal, Area::Tree] {
            s.on_key_down(&key(F6, ""), &CX);
            assert_eq!(s.focus(), want);
        }
        for want in [Area::Terminal, Area::Editor, Area::Tree] {
            s.on_key_down(&key(F6, "S"), &CX);
            assert_eq!(s.focus(), want);
        }
        // ツリー非表示：[Editor, Terminal]。
        s.apply(&Command::ViewToggleTree);
        s.set_focus(Area::Editor);
        s.on_key_down(&key(F6, ""), &CX);
        assert_eq!(s.focus(), Area::Terminal);
        s.on_key_down(&key(F6, ""), &CX);
        assert_eq!(s.focus(), Area::Editor);
        s.on_key_down(&key(F6, "S"), &CX);
        assert_eq!(s.focus(), Area::Terminal);
    }

    #[test]
    fn f6_works_from_terminal_focus() {
        // K42：ターミナルにフォーカスがあっても IDE が処理する。
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal);
        let r = s.on_key_down(&key(F6, ""), &CX);
        assert!(r.handled);
        assert_eq!(s.focus(), Area::Tree);
    }

    #[test]
    fn composing_keys_never_become_commands() {
        let mut s = shell();
        for (v, mods) in [
            (0x4E, "C"), // Ctrl+N
            (0x42, "C"), // Ctrl+B
            (0xC0, "C"), // Ctrl+@
            (F6, ""),    // F6
            (0x73, "A"), // Alt+F4
            (0x79, ""),  // F10
            (0x46, "A"), // Alt+F
            (0x12, "A"), // Alt
        ] {
            let mut e = key(v, mods);
            e.composing = true;
            let r = s.on_key_down(&e, &CX);
            assert_eq!(r, InputResult::default(), "vk={v:#X} mods={mods}");
        }
        assert_eq!(s.focus(), Area::Editor);
        assert_eq!(*s.panels(), PanelState::default());
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
    }

    #[test]
    fn composing_key_cancels_pending_alt() {
        let mut s = shell();
        s.on_key_down(&key(0x12, "A"), &CX);
        let mut e = key(0xE5, "A"); // VK_PROCESSKEY
        e.composing = true;
        s.on_key_down(&e, &CX);
        s.on_key_up(&key(0x12, ""), &CX);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
    }

    #[test]
    fn handled_flag_follows_key_action() {
        let mut s = shell();
        // Run(cmd) は、この単位で未実装のコマンドでも handled（FR-027：OS に渡さない）。
        let r = s.on_key_down(&key(0x4E, "C"), &CX);
        assert_eq!(r.commands, vec![Command::FileNew]);
        assert!(r.handled && !r.repaint && r.open_menu.is_none());
        // 実装済み：コマンドとして返し、適用は呼び出し側（`apply`）。
        let r = s.on_key_down(&key(0x42, "C"), &CX);
        assert_eq!(r.commands, vec![Command::ViewToggleTree]);
        assert!(r.handled);
        assert!(s.panels().tree_visible, "on_key_down 自身は適用しない");
        // PassToView（未定義キー・エディタの Delete）は OS に任せる。
        for (v, mods) in [(0x4D, "C"), (0x2E, ""), (0x41, ""), (0x25, "CS")] {
            let r = s.on_key_down(&key(v, mods), &CX);
            assert_eq!(r, InputResult::default(), "vk={v:#X}");
        }
        // PassToShell（ターミナルの Ctrl+C）も false。
        s.apply(&Command::ViewToggleTerminal);
        let r = s.on_key_down(&key(0x43, "C"), &CX);
        assert_eq!(r, InputResult::default());
        // ターミナルの Ctrl+Shift+← はサイズ変更コマンド。
        let r = s.on_key_down(&key(0x25, "CS"), &CX);
        assert_eq!(r.commands, vec![Command::ViewResizePanel(-16)]);
        // Alt+F4。
        let r = s.on_key_down(&key(0x73, "A"), &CX);
        assert_eq!(r.commands, vec![Command::AppExit]);
        assert!(r.handled);
    }

    #[test]
    fn key_up_other_than_alt_is_ignored() {
        let mut s = shell();
        assert_eq!(s.on_key_up(&key(0x41, ""), &CX), InputResult::default());
        assert_eq!(s.on_key_up(&key(F6, ""), &CX), InputResult::default());
    }

    // ---- 単位 #2：ステータスバーのカーソル位置（T027）・DPI（T048） ----

    fn paint_ops_full(s: &mut Shell) -> Vec<ulide_platform::fake::DrawOp> {
        use ulide_platform::fake::RecordingRenderer;
        let mut rr = RecordingRenderer::new();
        s.paint(
            &mut rr,
            RectDip {
                x: 0.0,
                y: 0.0,
                w: 1200.0,
                h: 800.0,
            },
        );
        rr.ops
    }

    #[test]
    fn status_cursor_invalidates_only_when_the_string_changes() {
        let mut s = shell();
        let status = s.current_layout().status;
        assert_eq!(s.set_status_cursor(None), None, "最初から非表示");
        assert_eq!(s.set_status_cursor(Some((1, 1))), Some(status));
        assert_eq!(s.status_cursor_text(), Some("行 1, 列 1"));
        assert_eq!(s.set_status_cursor(Some((1, 1))), None, "同じ文字列");
        assert_eq!(s.set_status_cursor(Some((2, 1))), Some(status));
        assert_eq!(s.set_status_cursor(Some((2, 10))), Some(status));
        assert_eq!(s.set_status_cursor(None), Some(status), "隠すときも");
        assert_eq!(s.status_cursor_text(), None);
        assert_eq!(s.set_status_cursor(None), None);
    }

    #[test]
    fn status_cursor_is_drawn_right_aligned_in_chrome_fg() {
        use ulide_platform::fake::DrawOp;
        let mut s = shell();
        let none = paint_ops_full(&mut s);
        assert!(
            !none
                .iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s.starts_with("行 ")))
        );
        s.set_status_cursor(Some((12, 345)));
        let ops = paint_ops_full(&mut s);
        let st = s.current_layout().status;
        let text = "行 12, 列 345";
        // RecordingRenderer は 1 文字 7 DIP、高さ 16。右余白 8 DIP、縦は中央
        let w = text.chars().count() as f32 * 7.0;
        let found = ops.iter().find_map(|o| match o {
            DrawOp::DrawText {
                s: t, origin, c, ..
            } if t == text => Some((*origin, *c)),
            _ => None,
        });
        let (o, c) = found.expect("カーソル位置が描かれる");
        assert!(near(o.x, st.right() - 8.0 - w), "{o:?}");
        assert!(near(o.y, st.y + (st.h - 16.0) / 2.0), "{o:?}");
        assert_eq!(c, LIGHT.chrome_fg);
    }

    #[test]
    fn status_cursor_is_drawn_without_caching_but_fixed_items_are_cached() {
        // カーソル位置は 1 打鍵ごとに変わる。キャッシュに入れると打鍵ごとに UI のキャッシュが増える
        use ulide_platform::fake::RecordingRenderer;
        let mut s = shell();
        s.set_status_cursor(Some((3, 7)));
        let mut rr = RecordingRenderer::new();
        s.paint(
            &mut rr,
            RectDip {
                x: 0.0,
                y: 0.0,
                w: 1200.0,
                h: 800.0,
            },
        );
        assert_eq!(rr.transient, ["行 3, 列 7"]);
    }

    #[test]
    fn shaped_status_cursor_reuses_one_slot_and_reshapes_only_on_change() {
        use ulide_platform::fake::{DrawOp, RecordingRenderer};
        use ulide_platform::ui::MonoShaper;
        let paint = |s: &mut Shell| {
            let mut rr = RecordingRenderer::new();
            s.paint(
                &mut rr,
                RectDip {
                    x: 0.0,
                    y: 0.0,
                    w: 1200.0,
                    h: 800.0,
                },
            );
            rr
        };
        let mut s = shell();
        s.set_status_cursor(Some((3, 7)));
        s.shape_status(&MonoShaper);
        let first = s.status_cursor_shaped.as_ref().unwrap().handle.key;
        assert_eq!(first.owner, layout_owner::STATUS_CURSOR);
        let rr = paint(&mut s);
        assert!(rr.transient.is_empty(), "整形済みなら文字列として描かない");
        let st = s.current_layout().status;
        let drawn = rr.ops.iter().find_map(|o| match o {
            DrawOp::DrawShaped { text, origin, .. } if text == "行 3, 列 7" => Some(*origin),
            _ => None,
        });
        // MonoShaper は 1 文字 8 DIP。右余白 8 DIP で右寄せ
        let w = "行 3, 列 7".chars().count() as f32 * 8.0;
        assert!(near(
            drawn.expect("整形した行を描く").x,
            st.right() - 8.0 - w
        ));
        // 変わらなければ整形し直さない。変われば同じ枠（owner・line）の新しい revision
        s.shape_status(&MonoShaper);
        assert_eq!(s.status_cursor_shaped.as_ref().unwrap().handle.key, first);
        s.set_status_cursor(Some((3, 8)));
        assert!(s.shaped_status().is_none(), "古い整形は使わない");
        s.shape_status(&MonoShaper);
        let next = s.status_cursor_shaped.as_ref().unwrap().handle.key;
        assert_eq!((next.owner, next.line), (first.owner, first.line));
        assert!(next.revision > first.revision);
        s.set_status_cursor(None);
        s.shape_status(&MonoShaper);
        assert!(s.status_cursor_shaped.is_none());
    }

    #[test]
    fn ui06_set_theme_switches_paint_colors() {
        use crate::theme::DARK;
        use ulide_platform::fake::DrawOp;
        let mut s = shell();
        let st = s.current_layout().status;
        let fills = |ops: &[DrawOp]| {
            ops.iter()
                .any(|o| matches!(o, DrawOp::FillRect { r, c } if *r == st && *c == DARK.chrome_bg))
        };
        assert!(!fills(&paint_ops_full(&mut s)));
        s.set_theme(&DARK);
        assert!(std::ptr::eq(s.theme(), &DARK));
        assert!(fills(&paint_ops_full(&mut s)));
    }

    #[test]
    fn paint_is_split_into_editor_base_and_chrome() {
        use ulide_platform::fake::{DrawOp, RecordingRenderer};
        let mut s = shell();
        let dirty = RectDip {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 800.0,
        };
        let mut a = RecordingRenderer::new();
        s.paint_editor_base(&mut a, dirty);
        assert_eq!(
            a.ops,
            vec![DrawOp::FillRect {
                r: s.current_layout().editor,
                c: LIGHT.bg
            }]
        );
        // 分けて描いても、まとめて描いたのと同じ命令が（順序を除き）出る
        let mut b = RecordingRenderer::new();
        s.paint_chrome(&mut b, dirty);
        assert!(!b.ops.contains(&a.ops[0]));
        let whole = paint_ops_full(&mut s);
        assert_eq!(whole.len(), a.ops.len() + b.ops.len());
    }

    #[test]
    fn dpi_changed_makes_the_next_paint_remeasure_the_menu() {
        let mut s = shell();
        paint_ops_full(&mut s);
        assert!(s.menu_title_ranges()[0].1 > 0.0);
        s.dpi_changed();
        assert_eq!(s.menu_title_ranges()[0], (0.0, 0.0));
        paint_ops_full(&mut s);
        assert!(s.menu_title_ranges()[0].1 > 0.0);
    }

    // ---- 単位 #3：文書の状態・通知・タブの表示名（T021、T054） ----

    fn doc(read_only: bool, dirty: bool) -> StatusDoc {
        StatusDoc {
            read_only,
            dirty,
            eol: "LF",
            enc: "UTF-8",
        }
    }

    /// 描かれた文字列と原点（描画順）。
    fn texts(ops: &[ulide_platform::fake::DrawOp]) -> Vec<(String, PointDip)> {
        use ulide_platform::fake::DrawOp;
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::DrawText { s, origin, .. } => Some((s.clone(), *origin)),
                _ => None,
            })
            .collect()
    }

    fn status_texts(s: &mut Shell) -> Vec<(String, PointDip)> {
        let st = s.current_layout().status;
        texts(&paint_ops_full(s))
            .into_iter()
            .filter(|(_, o)| o.y >= st.y && o.y < st.bottom())
            .collect()
    }

    fn status_names(s: &mut Shell) -> Vec<String> {
        status_texts(s).into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn initial_status_draws_no_doc_items() {
        let mut s = shell();
        assert_eq!(s.status_doc(), StatusDoc::default());
        assert!(status_texts(&mut s).is_empty());
        assert_eq!(s.notice_id(), None);
    }

    #[test]
    fn status_doc_invalidates_only_when_something_changes() {
        let mut s = shell();
        let status = s.current_layout().status;
        assert_eq!(s.set_status_doc(StatusDoc::default()), None);
        assert_eq!(s.set_status_doc(doc(false, false)), Some(status));
        assert_eq!(s.set_status_doc(doc(false, false)), None);
        assert_eq!(s.set_status_doc(doc(false, true)), Some(status));
        assert_eq!(s.set_status_doc(doc(true, true)), Some(status));
        assert_eq!(s.set_status_doc(doc(true, true)), None);
        let crlf = StatusDoc {
            eol: "CRLF",
            ..doc(true, true)
        };
        assert_eq!(s.set_status_doc(crlf), Some(status));
        assert_eq!(s.status_doc(), crlf);
    }

    #[test]
    fn status_items_are_drawn_right_to_left_in_design_order() {
        let mut s = shell();
        s.set_status_cursor(Some((1, 1)));
        s.set_status_doc(doc(true, true));
        let got = status_texts(&mut s);
        let names: Vec<&str> = got.iter().map(|(t, _)| t.as_str()).collect();
        // 描画順は右端から：カーソル位置 → 文字コード → 改行コード → 未保存 → 読み取り専用
        assert_eq!(
            names,
            ["行 1, 列 1", "UTF-8", "LF", "● 未保存", "読み取り専用"]
        );
        let st = s.current_layout().status;
        // RecordingRenderer は 1 文字 7 DIP。右余白 8、項目の間 16
        let mut right = st.right() - 8.0;
        for (t, o) in &got {
            let w = t.chars().count() as f32 * 7.0;
            assert!(near(o.x, right - w), "{t}: {o:?} right={right}");
            right = o.x - 16.0;
        }
    }

    #[test]
    fn status_items_follow_the_flags() {
        let mut s = shell();
        s.set_status_doc(doc(false, false));
        assert_eq!(status_names(&mut s), ["UTF-8", "LF"]);
        s.set_status_doc(doc(false, true));
        assert_eq!(status_names(&mut s), ["UTF-8", "LF", "● 未保存"]);
        s.set_status_doc(doc(true, false));
        assert_eq!(status_names(&mut s), ["UTF-8", "LF", "読み取り専用"]);
        // タブが無い（文字コード・改行コードが空）ときは出さない
        s.set_status_doc(StatusDoc::default());
        assert!(status_texts(&mut s).is_empty());
    }

    #[test]
    fn notice_is_drawn_at_the_left_and_invalidates_on_change() {
        let mut s = shell();
        let st = s.current_layout().status;
        let n = Notice {
            warning: false,
            id: messages::NOTICE_I009,
            text: messages::i009_saving("a.txt"),
        };
        assert_eq!(s.set_notice(Some(n.clone())), Some(st));
        assert_eq!(s.set_notice(Some(n.clone())), None, "同じ通知");
        assert_eq!(s.notice_id(), Some("I-009"));
        assert_eq!(s.notice_text(), Some("「a.txt」を保存しています…"));
        let got = status_texts(&mut s);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "「a.txt」を保存しています…");
        assert!(near(got[0].1.x, st.x + 8.0), "{:?}", got[0].1);
        let n2 = Notice {
            warning: false,
            id: messages::NOTICE_I002,
            text: messages::i002_loading("a.txt", 10),
        };
        assert_eq!(s.set_notice(Some(n2)), Some(st), "別の通知");
        assert_eq!(s.set_notice(None), Some(st));
        assert_eq!(s.set_notice(None), None);
        assert!(status_texts(&mut s).is_empty());
    }

    #[test]
    fn long_notice_is_cut_with_an_ellipsis_before_the_right_items() {
        let mut s = shell();
        s.set_client_size(SizeDip { w: 360.0, h: 300.0 });
        s.set_status_doc(doc(true, true));
        s.set_notice(Some(Notice {
            warning: false,
            id: messages::NOTICE_I006,
            text: messages::I006_READ_ONLY.to_string(),
        }));
        let st = s.current_layout().status;
        let got = texts(&{
            use ulide_platform::fake::RecordingRenderer;
            let mut rr = RecordingRenderer::new();
            s.paint(
                &mut rr,
                RectDip {
                    x: 0.0,
                    y: 0.0,
                    w: 700.0,
                    h: 300.0,
                },
            );
            rr.ops
        });
        let got: Vec<_> = got
            .into_iter()
            .filter(|(_, o)| o.y >= st.y && o.y < st.bottom())
            .collect();
        let (text, o) = got
            .iter()
            .find(|(t, _)| t.ends_with('…'))
            .expect("切り詰めた通知");
        let notice_right = o.x + text.chars().count() as f32 * 7.0;
        let leftmost_item = got
            .iter()
            .filter(|(t, _)| t != text)
            .map(|(_, o)| o.x)
            .fold(f32::MAX, f32::min);
        assert!(
            notice_right <= leftmost_item - 16.0 + 0.01,
            "{notice_right} {leftmost_item}"
        );
        assert!(o.x >= st.x);
    }

    #[test]
    fn tab_name_is_drawn_and_invalidates_the_tab_bar_on_change() {
        let mut s = shell();
        let bar = s.current_layout().tabbar;
        assert_eq!(s.set_tab_name("無題-1"), None);
        assert_eq!(s.set_tab_name("main.rs"), Some(bar));
        assert_eq!(s.set_tab_name("main.rs"), None);
        let names: Vec<String> = texts(&paint_ops_full(&mut s))
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        assert!(names.contains(&"main.rs".to_string()));
        assert!(!names.contains(&"無題-1".to_string()));
    }

    // ---- 2 段階のキー（Ctrl+K → Ctrl+O：017 R-03） ----

    fn kd(s: &mut Shell, v: u16, mods: &str) -> InputResult {
        s.on_key_down(&key(v, mods), &CommandContext::default())
    }

    #[test]
    fn chord_ctrl_k_waits_and_shows_the_notice() {
        let mut s = shell();
        let r = kd(&mut s, 0x4B, "C");
        assert!(r.handled && r.repaint && r.commands.is_empty());
        assert!(s.chord_pending());
        assert_eq!(s.notice_id(), Some(messages::NOTICE_CHORD_PENDING));
        assert_eq!(s.notice_text(), Some(messages::CHORD_PENDING_TEXT));
    }

    #[test]
    fn chord_ignores_modifier_only_keys_and_keeps_waiting() {
        let mut s = shell();
        kd(&mut s, 0x4B, "C");
        for v in [vk::CONTROL, vk::LCONTROL, vk::SHIFT, vk::MENU] {
            let r = kd(&mut s, v, "C");
            assert!(r.handled && r.commands.is_empty());
            assert!(s.chord_pending(), "{v:#X}");
        }
    }

    #[test]
    fn chord_ctrl_k_ctrl_o_runs_open_folder() {
        let mut s = shell();
        kd(&mut s, 0x4B, "C");
        let r = kd(&mut s, 0x4F, "C");
        assert!(r.handled);
        assert_eq!(r.commands, vec![Command::FileOpenFolder]);
        assert!(!s.chord_pending());
        assert_eq!(s.notice_id(), None);
    }

    #[test]
    fn chord_unknown_second_key_is_swallowed_with_a_timed_notice() {
        let mut s = shell();
        kd(&mut s, 0x4B, "C");
        let r = kd(&mut s, 0x58, "");
        assert!(r.handled && r.commands.is_empty());
        assert!(!s.chord_pending());
        assert_eq!(s.notice_id(), None, "待機中の表示は消える");
        let n = r.timed_notice.expect("割り当て無しの通知");
        assert_eq!(n.text, "(Ctrl+K, X) にコマンドは割り当てられていません");
        let win = fake_win();
        s.show_notice_timed(&win, n, NOTICE_MS);
        assert_eq!(*win.timers.borrow(), vec![(2, 5000)]);
    }

    #[test]
    fn chord_esc_cancels_without_a_notice() {
        let mut s = shell();
        kd(&mut s, 0x4B, "C");
        let r = kd(&mut s, vk::ESCAPE, "");
        assert!(r.handled && r.timed_notice.is_none() && r.commands.is_empty());
        assert!(!s.chord_pending());
        assert_eq!(s.notice_id(), None);
    }

    #[test]
    fn chord_does_not_start_in_the_terminal() {
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.focus(), Area::Terminal);
        let r = kd(&mut s, 0x4B, "C");
        assert!(!r.handled && !s.chord_pending());
        assert_eq!(s.notice_id(), None);
    }

    #[test]
    fn chord_is_cancelled_by_focus_change_and_mouse_down() {
        let mut s = shell();
        kd(&mut s, 0x4B, "C");
        s.set_focus(Area::Tree);
        assert!(!s.chord_pending());
        assert_eq!(s.notice_id(), None);
        kd(&mut s, 0x4B, "C");
        let r = s.on_mouse(&ev(MouseKind::Down, 600.0, 300.0));
        assert!(r.repaint && !s.chord_pending());
        kd(&mut s, 0x4B, "C");
        assert!(s.cancel_chord().is_some());
        assert!(s.cancel_chord().is_none());
        assert_eq!(s.notice_id(), None);
    }

    #[test]
    fn chord_cancel_leaves_other_notices_alone() {
        let mut s = shell();
        kd(&mut s, 0x4B, "C");
        s.set_notice(Some(i006()));
        s.cancel_chord();
        assert_eq!(s.notice_id(), Some(messages::NOTICE_I006));
    }

    #[test]
    fn alt_arrow_after_alt_does_not_activate_the_menu_bar() {
        let mut s = shell();
        kd(&mut s, vk::MENU, "A");
        let r = kd(&mut s, vk::UP, "A");
        assert!(!r.handled, "Alt+↑ はエディタへ渡す");
        let up = s.on_key_up(&key(vk::MENU, ""), &CommandContext::default());
        assert!(up.open_menu.is_none());
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Editor);
    }

    fn fake_win() -> ulide_platform::fake::FakeWindow {
        ulide_platform::fake::FakeWindow::new(C1200, 96)
    }

    fn i006() -> Notice {
        Notice {
            warning: false,
            id: messages::NOTICE_I006,
            text: messages::I006_READ_ONLY.to_string(),
        }
    }

    #[test]
    fn w201_warning_stays_until_the_next_notice_without_a_timer() {
        let mut shell = Shell::new(&LIGHT);
        let win = ulide_platform::fake::FakeWindow::default();
        shell.show_warning(
            &win,
            Notice {
                id: messages::NOTICE_W201,
                text: messages::W201_TEXT.to_string(),
                warning: true,
            },
        );
        assert_eq!(shell.notice_id(), Some(messages::NOTICE_W201));
        assert!(win.timers.borrow().is_empty());
        shell.show_notice_timed(&win, i006(), NOTICE_MS);
        assert_eq!(shell.notice_id(), Some(messages::NOTICE_I006));
        assert_eq!(&*win.timers.borrow(), &[(NOTICE_TIMER, NOTICE_MS)]);
    }

    #[test]
    fn warning_notice_is_drawn_as_text_in_the_warning_colour() {
        // FR-006：警告は色だけでなく文言でも分かる
        use ulide_platform::fake::DrawOp;
        let mut s = shell();
        s.set_notice(Some(Notice {
            id: messages::NOTICE_W201,
            text: messages::W201_TEXT.to_string(),
            warning: true,
        }));
        let ops = paint_ops_full(&mut s);
        assert!(ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s, c, .. } if s == messages::W201_TEXT && *c == LIGHT.warning
        )));
    }

    #[test]
    fn i006_shows_for_five_seconds_then_clears_and_kills_the_timer() {
        let mut s = shell();
        let win = fake_win();
        let st = s.current_layout().status;
        s.show_notice_timed(&win, i006(), NOTICE_MS);
        assert_eq!(s.notice_id(), Some("I-006"));
        assert_eq!(*win.timers.borrow(), vec![(2, 5000)]);
        assert_eq!(*win.invalidations.borrow(), vec![Some(st)]);
        // 他の ID のタイマーは無視（自動スクロールは 1）
        assert!(!s.on_timer(&win, 1));
        assert_eq!(s.notice_id(), Some("I-006"));
        assert_eq!(*win.timers.borrow(), vec![(2, 5000)]);
        // 発火：消える・タイマーが止まる・再描画
        assert!(s.on_timer(&win, NOTICE_TIMER));
        assert_eq!(s.notice_id(), None);
        assert!(win.timers.borrow().is_empty());
        assert_eq!(win.timer_log.borrow().last(), Some(&(2, false)));
        assert_eq!(win.invalidations.borrow().last(), Some(&Some(st)));
        assert_eq!(win.invalidations.borrow().len(), 2);
    }

    #[test]
    fn showing_i006_again_restarts_the_timer_without_extra_repaint() {
        let mut s = shell();
        let win = fake_win();
        s.show_notice_timed(&win, i006(), NOTICE_MS);
        s.show_notice_timed(&win, i006(), NOTICE_MS);
        assert_eq!(*win.timers.borrow(), vec![(2, 5000)], "同じ ID は置き換え");
        assert_eq!(
            win.invalidations.borrow().len(),
            1,
            "同じ通知は再描画しない"
        );
    }

    #[test]
    fn timer_does_not_clear_a_notice_that_replaced_i006() {
        let mut s = shell();
        let win = fake_win();
        s.show_notice_timed(&win, i006(), NOTICE_MS);
        s.set_notice(Some(Notice {
            warning: false,
            id: messages::NOTICE_I002,
            text: messages::i002_loading("big.txt", 50),
        }));
        assert!(s.on_timer(&win, NOTICE_TIMER));
        assert_eq!(s.notice_id(), Some("I-002"), "I-002 は完了まで残る");
        assert!(win.timers.borrow().is_empty(), "タイマーは止まる");
        // もう一度来ても何も起きない
        assert!(s.on_timer(&win, NOTICE_TIMER));
        assert_eq!(s.notice_id(), Some("I-002"));
    }

    #[test]
    fn untimed_notices_never_start_a_timer() {
        let mut s = shell();
        let win = fake_win();
        s.set_notice(Some(Notice {
            warning: false,
            id: messages::NOTICE_I009,
            text: messages::i009_saving("a.txt"),
        }));
        assert!(win.timers.borrow().is_empty());
        assert!(win.timer_log.borrow().is_empty());
    }

    // ---- 単位 #5：エディタの右クリック・Shift+F10 のメニュー（U09〜U12・U14、T035） ----

    use crate::editor_view::EditorView;
    use ulide_platform::ui::{MenuOutcome, PopupEntry};

    const APPS: u16 = 0x5D;

    fn view() -> EditorView {
        let mut v = EditorView::new();
        v.set_rect(RectDip {
            x: 100.0,
            y: 50.0,
            w: 600.0,
            h: 410.0,
        });
        v
    }

    fn right_down(x: f32, y: f32) -> MouseEvent {
        MouseEvent {
            button: MouseButton::Right,
            ..ev(MouseKind::Down, x, y)
        }
    }

    /// (id, ラベル, アクセスキー, ショートカット, enabled)。区切りは id 0。
    type Row = (u32, String, Option<char>, Option<String>, bool);

    fn entries(m: &PopupMenu) -> Vec<Row> {
        m.items
            .iter()
            .map(|e| match e {
                PopupEntry::Item {
                    id,
                    label,
                    access,
                    shortcut,
                    enabled,
                } => (*id, label.clone(), *access, shortcut.clone(), *enabled),
                PopupEntry::Separator => (0, String::new(), None, None, false),
            })
            .collect()
    }

    fn editor_items(enabled: [bool; 4]) -> Vec<Row> {
        let it = |id: u32, l: &str, a: char, sc: &str, en: bool| {
            (id, l.to_owned(), Some(a), Some(sc.to_owned()), en)
        };
        vec![
            it(1, "切り取り(T)", 'T', "Ctrl+X", enabled[0]),
            it(2, "コピー(C)", 'C', "Ctrl+C", enabled[1]),
            it(3, "貼り付け(P)", 'P', "Ctrl+V", enabled[2]),
            (0, String::new(), None, None, false),
            it(4, "すべて選択(A)", 'A', "Ctrl+A", enabled[3]),
        ]
    }

    #[test]
    fn u09_right_click_in_the_text_opens_the_editor_menu_at_the_pointer() {
        let mut s = shell();
        let v = view();
        let m = s
            .editor_context_menu(&v, &right_down(300.0, 100.0), &CX)
            .expect("メニュー");
        assert_eq!(m.anchor, pt(300.0, 100.0));
        assert_eq!(entries(&m), editor_items([true; 4]));
        assert_eq!(s.popup_owner, PopupOwner::Editor);
        assert_eq!(s.focus(), Area::Editor, "フォーカスは動かさない");
        // 本文の外（ガター・スクロールバー）・左ボタン・Up は開かない
        for e in [
            right_down(110.0, 100.0),
            right_down(695.0, 100.0),
            ev(MouseKind::Down, 300.0, 100.0),
            MouseEvent {
                button: MouseButton::Right,
                ..ev(MouseKind::Up, 300.0, 100.0)
            },
        ] {
            let mut s = shell();
            assert!(s.editor_context_menu(&v, &e, &CX).is_none(), "{e:?}");
            assert_eq!(s.popup_owner, PopupOwner::MenuBar);
        }
        // Shell::on_mouse 自体は右クリックで何も起こさない（メニューは上の関数経由）
        assert_eq!(
            s.on_mouse(&right_down(300.0, 100.0)),
            MouseResult::default()
        );
    }

    #[test]
    fn u09_menu_results_become_edit_commands_and_reset_the_owner() {
        for (id, want) in [
            (1, Some(Command::EditCut)),
            (2, Some(Command::EditCopy)),
            (3, Some(Command::EditPaste)),
            (4, Some(Command::EditSelectAll)),
            (5, None),
            (0, None),
        ] {
            let mut s = shell();
            s.editor_menu(pt(0.0, 0.0), &CX);
            let out = s.on_menu_result(MenuOutcome::Selected(id), &CX);
            assert_eq!(
                out.commands,
                want.into_iter().collect::<Vec<_>>(),
                "id {id}"
            );
            assert!(out.handled);
            assert_eq!(s.popup_owner, PopupOwner::MenuBar);
            assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        }
        let mut s = shell();
        s.editor_menu(pt(0.0, 0.0), &CX);
        let out = s.on_menu_result(MenuOutcome::Cancelled, &CX);
        assert!(out.commands.is_empty());
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
    }

    #[test]
    fn u10_shift_f10_and_apps_open_the_menu_below_the_caret() {
        let caret = RectDip {
            x: 156.0,
            y: 50.0,
            w: 2.0,
            h: 20.0,
        };
        for (v, mods) in [(vk::F10, "S"), (APPS, ""), (APPS, "S")] {
            let mut s = shell();
            s.set_caret_rect(Some(caret));
            let r = s.on_key_down(&key(v, mods), &CX);
            assert!(r.handled, "vk={v:#X} {mods}");
            let m = r.open_menu.expect("メニュー");
            assert_eq!(m.anchor, pt(156.0, 70.0), "キャレットの左下");
            assert_eq!(entries(&m), editor_items([true; 4]));
            assert_eq!(s.popup_owner, PopupOwner::Editor);
            assert!(r.commands.is_empty());
        }
        // キャレットの位置が未設定ならエディタ領域の左上
        let mut s = shell();
        let r = s.on_key_down(&key(APPS, ""), &CX);
        let l = s.current_layout().editor;
        assert_eq!(r.open_menu.expect("メニュー").anchor, pt(l.x, l.y));
        // Ctrl／Alt 付き・Shift なしの F10 では開かない
        for (v, mods) in [(vk::F10, "SC"), (APPS, "C"), (APPS, "A")] {
            let mut s = shell();
            assert!(s.on_key_down(&key(v, mods), &CX).open_menu.is_none());
        }
    }

    #[test]
    fn u11_not_in_the_tree_or_terminal() {
        for area in [Area::Tree, Area::Terminal] {
            let mut s = shell();
            s.apply(&Command::ViewToggleTerminal);
            s.set_focus(area);
            for (v, mods) in [(vk::F10, "S"), (APPS, "")] {
                let r = s.on_key_down(&key(v, mods), &CX);
                assert!(r.open_menu.is_none() && !r.handled, "{area:?}");
                assert_eq!(s.popup_owner, PopupOwner::MenuBar);
            }
        }
    }

    #[test]
    fn u12_read_only_and_no_tab_disable_the_menu_items() {
        let ro = CommandContext {
            active_read_only: true,
            ..CX
        };
        let mut s = shell();
        let m = s.editor_menu(pt(0.0, 0.0), &ro);
        assert_eq!(entries(&m), editor_items([false, true, false, true]));
        // グレーの項目の結果が届いても実行しない
        for id in [1, 3] {
            s.editor_menu(pt(0.0, 0.0), &ro);
            assert!(
                s.on_menu_result(MenuOutcome::Selected(id), &ro)
                    .commands
                    .is_empty()
            );
        }
        s.editor_menu(pt(0.0, 0.0), &ro);
        assert_eq!(
            s.on_menu_result(MenuOutcome::Selected(2), &ro).commands,
            vec![Command::EditCopy]
        );
        let none = CommandContext {
            has_tabs: false,
            ..CX
        };
        let m = s.editor_menu(pt(0.0, 0.0), &none);
        assert_eq!(entries(&m), editor_items([false; 4]));
    }

    #[test]
    fn u14_composing_keys_do_not_open_the_menu() {
        let mut s = shell();
        for (v, mods) in [(vk::F10, "S"), (APPS, "")] {
            let mut e = key(v, mods);
            e.composing = true;
            assert_eq!(s.on_key_down(&e, &CX), InputResult::default());
        }
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
    }

    // ---- 019：ターミナルの見出しのタブ（TB03・TB06・TB10） ----

    use ulide_platform::fake::FakeShaper;

    fn term_items(n: u32) -> Vec<TermTabItem> {
        (1..=n)
            .map(|id| TermTabItem {
                id,
                label: format!("{id}: cmd.exe"),
                exited: false,
            })
            .collect()
    }

    /// ターミナルを表示し、タブを `n` 個（前面は 1）にして、フォーカスをエディタに戻す。
    fn term_shell(n: u32) -> Shell {
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal);
        s.set_terminal_tabs(&FakeShaper, term_items(n), Some(1));
        s.set_focus(Area::Editor);
        s
    }

    fn mev(kind: MouseKind, button: MouseButton, p: PointDip) -> MouseEvent {
        MouseEvent {
            kind,
            button,
            pos: p,
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn mid_of(r: RectDip) -> PointDip {
        pt(r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    fn tab_body(s: &Shell, id: u32) -> PointDip {
        let r = s.termbar_probe().tabs.iter().find(|t| t.0 == id).unwrap().1;
        pt(r.x + 20.0, r.y + r.h / 2.0)
    }

    #[test]
    fn tb03_left_press_on_a_tab_body_activates_and_focuses_the_terminal() {
        let mut s = term_shell(2);
        let res = s.on_mouse(&mev(MouseKind::Down, MouseButton::Left, tab_body(&s, 2)));
        assert_eq!(res.command, Some(Command::TerminalActivate(2)));
        assert_eq!(s.focus(), Area::Terminal);
        // 速い連打（DoubleClick）も同じ
        s.set_focus(Area::Editor);
        let res = s.on_mouse(&mev(
            MouseKind::DoubleClick,
            MouseButton::Left,
            tab_body(&s, 1),
        ));
        assert_eq!(res.command, Some(Command::TerminalActivate(1)));
        assert_eq!(s.focus(), Area::Terminal);
    }

    #[test]
    fn tb06_add_button_emits_new_without_moving_focus() {
        let mut s = term_shell(1);
        let p = mid_of(s.termbar_probe().add);
        let res = s.on_mouse(&mev(MouseKind::Down, MouseButton::Left, p));
        assert_eq!(res.command, Some(Command::TerminalNew));
        assert_eq!(s.focus(), Area::Editor, "フォーカスは app が移す");
    }

    #[test]
    fn tb10_close_press_and_middle_press_keep_focus_and_close_on_up() {
        let mut s = term_shell(2);
        let r2 = s.termbar_probe().tabs[1].1;
        let x = mid_of(tabbar::close_rect(r2));
        let res = s.on_mouse(&mev(MouseKind::Down, MouseButton::Left, x));
        assert_eq!(res.command, None);
        assert_eq!(s.focus(), Area::Editor);
        let res = s.on_mouse(&mev(MouseKind::Up, MouseButton::Left, x));
        assert_eq!(res.command, Some(Command::TerminalCloseId(2)));
        // 見出しの外で離せば閉じず、押下も残らない
        s.on_mouse(&mev(MouseKind::Down, MouseButton::Left, x));
        let res = s.on_mouse(&mev(MouseKind::Up, MouseButton::Left, pt(600.0, 300.0)));
        assert_eq!(res.command, None);
        let res = s.on_mouse(&mev(MouseKind::Up, MouseButton::Left, x));
        assert_eq!(res.command, None, "pressed が残っていない");
        // 中ボタン
        let b = tab_body(&s, 2);
        let res = s.on_mouse(&mev(MouseKind::Down, MouseButton::Middle, b));
        assert_eq!(res.command, None);
        assert_eq!(s.focus(), Area::Editor);
        let res = s.on_mouse(&mev(MouseKind::Up, MouseButton::Middle, b));
        assert_eq!(res.command, Some(Command::TerminalCloseId(2)));
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn empty_header_press_still_focuses_the_terminal() {
        let mut s = term_shell(0);
        let hd = s.current_layout().term_header.unwrap();
        let res = s.on_mouse(&mev(
            MouseKind::Down,
            MouseButton::Left,
            pt(hd.x + 300.0, hd.y + 5.0),
        ));
        assert_eq!(res.command, None);
        assert_eq!(s.focus(), Area::Terminal);
        // 1 個あるときの空きも同じ
        let mut s = term_shell(1);
        let hd = s.current_layout().term_header.unwrap();
        s.on_mouse(&mev(
            MouseKind::Down,
            MouseButton::Left,
            pt(hd.x + 400.0, hd.y + 5.0),
        ));
        assert_eq!(s.focus(), Area::Terminal);
    }

    #[test]
    fn hidden_panel_ignores_the_old_header_position() {
        let mut s = term_shell(2);
        let add = mid_of(s.termbar_probe().add);
        let body = tab_body(&s, 2);
        s.apply(&Command::ViewToggleTerminal);
        assert!(s.current_layout().term_header.is_none());
        for p in [add, body] {
            let res = s.on_mouse(&mev(MouseKind::Down, MouseButton::Left, p));
            assert_eq!(res.command, None);
            s.on_mouse(&mev(MouseKind::Up, MouseButton::Left, p));
            let res = s.on_mouse(&mev(MouseKind::Move, MouseButton::Left, p));
            assert_eq!((res.invalidate, res.track_hover), (None, false));
        }
        let res = s.on_mouse(&mev(MouseKind::Down, MouseButton::Middle, body));
        assert_eq!(res.command, None);
        // パネルが非表示の間はタブを更新しても矩形を返さない
        assert_eq!(
            s.set_terminal_tabs(&FakeShaper, term_items(3), Some(1)),
            None
        );
    }

    #[test]
    fn header_hover_invalidates_and_tracks_then_leave_clears() {
        let mut s = term_shell(2);
        let res = s.on_mouse(&mev(MouseKind::Move, MouseButton::Left, tab_body(&s, 2)));
        assert!(res.invalidate.is_some() && res.track_hover);
        let res = s.on_mouse(&mev(MouseKind::Move, MouseButton::Left, tab_body(&s, 2)));
        assert_eq!(res.invalidate, None);
        let res = s.on_mouse(&mev(MouseKind::Leave, MouseButton::Left, pt(0.0, 0.0)));
        assert!(res.invalidate.is_some());
    }

    #[test]
    fn splitter_drag_wins_over_the_header() {
        let mut s = term_shell(1);
        let sp = s.current_layout().term_splitter.unwrap();
        let res = s.on_mouse(&mev(MouseKind::Down, MouseButton::Left, mid_of(sp)));
        assert_eq!(res.capture, Some(true));
        assert_eq!(res.command, None);
    }

    #[test]
    fn dpi_change_remeasures_the_header_and_hidden_start_never_touches_it() {
        use ulide_platform::fake::RecordingRenderer;
        // 非表示のまま描いても、見出しの文字は測らず・描かない
        let mut s = shell();
        let mut rr = RecordingRenderer::new();
        s.paint(
            &mut rr,
            RectDip {
                x: 0.0,
                y: 0.0,
                w: 1200.0,
                h: 800.0,
            },
        );
        assert!(
            !texts(&rr.ops)
                .iter()
                .any(|(t, _)| t == messages::TERMINAL_HEADING)
        );
        assert!(s.termbar_probe().tabs.is_empty());
        // 表示中：DPI 変更の後の最初の描画で測り直して、当たり判定の幅が戻る
        let mut s = term_shell(2);
        let before = s.termbar_probe().tabs[1].1;
        s.dpi_changed();
        let unmeasured = s.termbar_probe().tabs[1].1;
        assert!(unmeasured.w < before.w);
        let mut rr = RecordingRenderer::new();
        s.paint(
            &mut rr,
            RectDip {
                x: 0.0,
                y: 0.0,
                w: 1200.0,
                h: 800.0,
            },
        );
        let after = s.termbar_probe().tabs[1].1;
        assert!(after.w > 0.0 && after.x > unmeasured.x);
    }

    // ---- 020：ターミナル専用のウィンドウ（contracts/ui-app.md §3） ----

    fn tshell() -> Shell {
        let mut s = Shell::new_terminal_only(&LIGHT);
        s.set_client_size(C1200);
        s
    }

    fn kev(v: u16, mods: &str, repeat: bool) -> KeyEvent {
        KeyEvent {
            repeat,
            ..key(v, mods)
        }
    }

    #[test]
    fn sw01_layout_is_menu_header_body() {
        assert!(!shell().term_only() && tshell().term_only());
        for size in [
            C1200,
            SizeDip { w: 480.0, h: 320.0 },
            SizeDip { w: 10.0, h: 10.0 },
            SizeDip { w: 0.0, h: 0.0 },
        ] {
            let mut s = Shell::new_terminal_only(&LIGHT);
            s.set_client_size(size);
            let l = *s.current_layout();
            assert!(l.tree.is_none() && l.tree_splitter.is_none() && l.term_splitter.is_none());
            assert!(l.conflict.is_none());
            for r in [l.tabbar, l.editor, l.status] {
                assert!(r.w == 0.0 || r.h == 0.0, "{r:?}");
            }
            let (hd, body) = (l.term_header.unwrap(), l.terminal.unwrap());
            for r in [l.menu, hd, body, l.tabbar, l.editor, l.status] {
                assert!(
                    r.x >= 0.0 && r.y >= 0.0 && r.w >= 0.0 && r.h >= 0.0,
                    "{r:?}"
                );
            }
            if size.h >= MENU_H + TERM_HEADER_H {
                assert_rect(hd, 0.0, MENU_H, size.w, TERM_HEADER_H);
                assert_rect(body, 0.0, MENU_H + TERM_HEADER_H, size.w, size.h - 48.0);
                assert!(near(body.bottom(), size.h));
            }
        }
        let l = *tshell().current_layout();
        assert_rect(l.menu, 0.0, 0.0, 1200.0, 26.0);
        assert_rect(l.term_header.unwrap(), 0.0, 26.0, 1200.0, 22.0);
        assert_rect(l.terminal.unwrap(), 0.0, 48.0, 1200.0, 752.0);
    }

    #[test]
    fn sw02_paints_only_menu_header_and_body_over_the_whole_client() {
        use ulide_platform::fake::DrawOp;
        let mut s = tshell();
        // エディタの案内・ステータス・ツリーの文字は、設定されていても描かない
        s.set_status_cursor(Some((1, 1)));
        s.set_notice(Some(Notice {
            id: "X",
            text: "通知".into(),
            warning: false,
        }));
        s.set_status_doc(StatusDoc {
            read_only: true,
            dirty: true,
            eol: "LF",
            enc: "UTF-8",
        });
        for attached in [false, true] {
            s.set_terminal_attached(attached);
            let ops = paint_ops_full(&mut s);
            for o in &ops {
                if let DrawOp::DrawText { s: t, .. } = o {
                    assert!(
                        t != messages::TREE_HINT && t != "通知" && t != "UTF-8" && t != "LF",
                        "{t}"
                    );
                    assert!(!t.starts_with("行 ") && !t.starts_with("Ctrl+N"), "{t}");
                }
            }
            // 塗り残しなし：メニュー・見出し・本体（attached のときは app が描く）が全面を覆う
            let fills: Vec<RectDip> = ops
                .iter()
                .filter_map(|o| match o {
                    DrawOp::FillRect { r, .. } => Some(*r),
                    _ => None,
                })
                .collect();
            let body = s.current_layout().terminal.unwrap();
            let mut y = 0.5;
            while y < 800.0 {
                let mut x = 0.5;
                while x < 1200.0 {
                    let p = pt(x, y);
                    let covered = fills.iter().any(|r| r.contains(p));
                    assert!(covered || (attached && body.contains(p)), "{x},{y}");
                    x += 37.0;
                }
                y += 29.0;
            }
        }
    }

    #[test]
    fn sw03_focus_stays_on_the_terminal_or_menu_bar() {
        let mut s = tshell();
        assert_eq!(s.focus(), Area::Terminal);
        let t = s.panels();
        assert!(!t.tree_visible && t.term_visible);
        for a in [Area::Editor, Area::Tree, Area::Terminal] {
            s.set_focus(a);
            assert_eq!(s.focus(), Area::Terminal);
        }
        for (x, y) in [
            (5.0, 5.0),
            (600.0, 37.0),
            (600.0, 400.0),
            (1199.0, 799.0),
            (2000.0, 2000.0),
        ] {
            s.on_mouse(&ev(MouseKind::Down, x, y));
            assert!(
                matches!(s.focus(), Area::Terminal | Area::MenuBar),
                "{x},{y}"
            );
        }
        // パネルの開閉・大きさ・巡回は何もしない
        let before = *s.panels();
        for c in [
            Command::ViewToggleTree,
            Command::ViewToggleTerminal,
            Command::ViewResizePanel(16),
            Command::ViewFocusNext,
            Command::ViewFocusPrev,
        ] {
            assert!(!s.apply(&c), "{c:?}");
        }
        assert_eq!(*s.panels(), before);
        assert_eq!(s.focus(), Area::Terminal);
        // メニューバーを出ると、入る前の領域（ターミナル）へ戻る
        s.on_key_down(&key(0x79, ""), &CX);
        assert_eq!(s.focus(), Area::MenuBar);
        s.on_key_down(&key(0x1B, ""), &CX);
        assert_eq!(s.focus(), Area::Terminal);
    }

    #[test]
    fn sw04_ide_shape_is_unchanged() {
        let s = shell();
        assert!(!s.term_only());
        assert_eq!(s.focus(), Area::Editor);
        assert_eq!(*s.panels(), PanelState::default());
        assert_eq!(
            *s.current_layout(),
            Shell::layout(C1200, &PanelState::default())
        );
    }

    #[test]
    fn kw03_holding_the_new_window_key_does_nothing() {
        for term_only in [false, true] {
            let mut s = if term_only { tshell() } else { shell() };
            s.set_focus(Area::Terminal);
            let first = s.on_key_down(&kev(0xC0, "CAS", false), &CX);
            assert_eq!(first.commands, vec![Command::TerminalNewWindow]);
            let held = s.on_key_down(&kev(0xC0, "CAS", true), &CX);
            assert!(
                held.handled && held.commands.is_empty(),
                "term_only={term_only}"
            );
            // ほかのコマンドの押し続けは変えない
            let other = s.on_key_down(&kev(0xC0, "CS", true), &CX);
            assert_eq!(other.commands, vec![Command::TerminalNew]);
        }
    }

    #[test]
    fn kw04_ide_only_keys_go_to_the_shell_in_the_term_window() {
        let mut s = tshell();
        for (v, mods) in [
            (0x4B, "C"),
            (F6, ""),
            (F6, "S"),
            (0x25, "CS"),
            (0x27, "CS"),
            (0x4A, "C"),
        ] {
            let r = s.on_key_down(&key(v, mods), &CX);
            assert_eq!(r, InputResult::default(), "vk={v:#X} {mods}");
            assert!(!s.chord_pending());
            assert_eq!(s.focus(), Area::Terminal);
        }
        // Ctrl+K → Ctrl+O もフォルダを開かない
        s.on_key_down(&key(0x4B, "C"), &CX);
        let r = s.on_key_down(&key(0x4F, "C"), &CX);
        assert!(r.commands.is_empty() && !r.handled);
        // 専用の表のキーと Alt+F4 は働く
        let r = s.on_key_down(&key(0x22, "C"), &CX);
        assert_eq!(r.commands, vec![Command::TerminalNext]);
        let r = s.on_key_down(&key(0x73, "A"), &CX);
        assert_eq!(r.commands, vec![Command::AppExit]);
    }

    #[test]
    fn git_alt_f5_and_shift_alt_f5_dispatch_in_editor_and_tree_only() {
        for area in [Area::Editor, Area::Tree] {
            let mut s = shell();
            s.set_focus(area);
            // Alt を押してから F5 → メニューバーへ入らず GitNextChange を発行
            s.on_key_down(&key(vk::MENU, "A"), &CX);
            let r = s.on_key_down(&key(vk::F5, "A"), &CX);
            assert!(r.handled && r.open_menu.is_none());
            assert_eq!(r.commands, vec![Command::GitNextChange]);
            let up = s.on_key_up(&key(vk::MENU, ""), &CX);
            assert!(up.open_menu.is_none());
            assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
            assert_eq!(s.focus(), area);

            // Shift+Alt+F5 → GitPrevChange
            let r = s.on_key_down(&key(vk::F5, "SA"), &CX);
            assert!(r.handled && r.open_menu.is_none());
            assert_eq!(r.commands, vec![Command::GitPrevChange]);
            assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        }
        // メインウィンドウのターミナルではシェルへ渡す
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal);
        assert_eq!(s.focus(), Area::Terminal);
        for mods in ["A", "SA"] {
            assert_eq!(
                s.on_key_down(&key(vk::F5, mods), &CX),
                InputResult::default()
            );
        }
        // ターミナル専用ウィンドウでは Alt+F5 / Shift+Alt+F5 / Alt+G をすべてシェルへ渡す（FR-016）
        let mut ts = tshell();
        paint_ops_full(&mut ts);
        for (v, mods) in [(vk::F5, "A"), (vk::F5, "SA"), (0x47, "A")] {
            let r = ts.on_key_down(&key(v, mods), &CX);
            assert_eq!(r, InputResult::default(), "vk={v:#X} mods={mods}");
            assert_eq!(ts.menu_bar_state(), MenuBarState::Inactive);
            assert_eq!(ts.focus(), Area::Terminal);
        }
    }

    #[test]
    fn git_alt_g_opens_sixth_menu_in_main_window_and_runs_enabled_items() {
        let mut s = shell();
        paint_ops_full(&mut s);
        let ws = CommandContext {
            workspace_open: true,
            ..CX
        };
        let r = s.on_key_down(&key(0x47, "A"), &ws);
        assert!(r.handled && r.repaint);
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 5 });
        let m = r.open_menu.expect("Git メニュー");
        assert_eq!(m.items.len(), 28);
        assert_eq!(
            m.items
                .iter()
                .filter(|e| matches!(e, PopupEntry::Separator))
                .count(),
            5
        );
        assert_eq!(m.anchor.x, s.menu_title_ranges()[5].0);
        // 項目 1（ソース管理を表示）を実行してメニューを閉じる
        let out = s.on_menu_result(MenuOutcome::Selected(1), &ws);
        assert_eq!(out.commands, vec![Command::ViewSourceControl]);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);

        // ワークスペース必須の項目（2, 3, 4, 5, 6, 9, 10, 11, 12）は workspace_open == false で無効
        for id in [2, 3, 4, 5, 6, 9, 10, 11, 12] {
            s.on_key_down(&key(0x47, "A"), &CX);
            let out = s.on_menu_result(MenuOutcome::Selected(id), &CX);
            assert!(
                out.commands.is_empty(),
                "id={id} はワークスペース未選択で無効"
            );
        }

        // 項目 1〜23 すべて（workspace_open == true）
        for (id, cmd) in [
            (1, Command::ViewSourceControl),
            (2, Command::GitSwitchBranch),
            (3, Command::GitRefresh),
            (4, Command::GitFetch),
            (5, Command::GitPull),
            (6, Command::GitPush),
            (7, Command::GitStageFile),
            (8, Command::GitUnstageFile),
            (9, Command::GitStageAll),
            (10, Command::GitUnstageAll),
            (11, Command::GitCommit),
            (12, Command::GitStash),
            (13, Command::GitShowDiff),
            (14, Command::GitFileHistory),
            (15, Command::GitBlame),
            (16, Command::GitNextChange),
            (17, Command::GitPrevChange),
            (18, Command::GitNextConflict),
            (19, Command::GitPrevConflict),
            (20, Command::GitAcceptCurrent),
            (21, Command::GitAcceptIncoming),
            (22, Command::GitAcceptBoth),
            (23, Command::GitDiscardFile),
        ] {
            s.on_key_down(&key(0x47, "A"), &ws);
            let out = s.on_menu_result(MenuOutcome::Selected(id), &ws);
            assert_eq!(out.commands, vec![cmd], "id={id}");
        }
    }

    // ---- 021：ステータスバーの Git 状態表示（T011） ----

    fn paint_full_rr(s: &mut Shell) -> ulide_platform::fake::RecordingRenderer {
        let mut rr = ulide_platform::fake::RecordingRenderer::new();
        let size = s.client;
        s.paint(
            &mut rr,
            RectDip {
                x: 0.0,
                y: 0.0,
                w: size.w,
                h: size.h,
            },
        );
        rr
    }

    #[test]
    fn status_git_invalidates_only_on_change_and_ignores_term_only() {
        let mut s = shell();
        let st = s.current_layout().status;
        assert_eq!(*s.status_git(), StatusGit::default());
        assert_eq!(s.set_status_git(StatusGit::default()), None);

        let clean = StatusGit {
            text: "main".into(),
            has_conflict: false,
        };
        assert_eq!(s.set_status_git(clean.clone()), Some(st));
        assert_eq!(s.status_git(), &clean);
        assert_eq!(s.set_status_git(clean), None);

        let conflict = StatusGit {
            text: "main (MERGING)".into(),
            has_conflict: true,
        };
        assert_eq!(s.set_status_git(conflict.clone()), Some(st));
        assert_eq!(s.status_git(), &conflict);
        assert_eq!(s.set_status_git(conflict), None);

        assert_eq!(s.set_status_git(StatusGit::default()), Some(st));
        assert_eq!(s.set_status_git(StatusGit::default()), None);

        // ターミナル専用ウィンドウにはステータスバーが無いため None を返し、描画もしない
        let mut ts = tshell();
        assert_eq!(
            ts.set_status_git(StatusGit {
                text: "main *2".into(),
                has_conflict: false,
            }),
            None
        );
        let rr = paint_full_rr(&mut ts);
        assert!(rr.transient.is_empty());
    }

    #[test]
    fn status_git_uses_transient_renderer_apis_only() {
        use ulide_platform::fake::{DrawOp, RecordingRenderer};
        use ulide_platform::ui::{Color, ColorRun};

        struct CacheGuardRenderer {
            inner: RecordingRenderer,
            measured_persistent: Vec<String>,
            measured_transient: Vec<String>,
            drawn_persistent: Vec<String>,
        }

        impl CacheGuardRenderer {
            fn new() -> Self {
                Self {
                    inner: RecordingRenderer::new(),
                    measured_persistent: Vec::new(),
                    measured_transient: Vec::new(),
                    drawn_persistent: Vec::new(),
                }
            }
        }

        impl Renderer for CacheGuardRenderer {
            fn fill_rect(&mut self, r: RectDip, c: Color) {
                self.inner.fill_rect(r, c);
            }
            fn draw_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color) {
                self.drawn_persistent.push(s.to_owned());
                self.inner.draw_text(s, font, origin, c);
            }
            fn measure_text(&mut self, s: &str, font: FontRole) -> SizeDip {
                self.measured_persistent.push(s.to_owned());
                self.inner.measure_text(s, font)
            }
            fn draw_transient_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color) {
                self.inner.draw_transient_text(s, font, origin, c);
            }
            fn measure_transient_text(&mut self, s: &str, font: FontRole) -> SizeDip {
                self.measured_transient.push(s.to_owned());
                self.inner.measure_transient_text(s, font)
            }
            fn draw_line(&mut self, a: PointDip, b: PointDip, c: Color, width: f32) {
                self.inner.draw_line(a, b, c, width);
            }
            fn stroke_rect(&mut self, r: RectDip, c: Color, width: f32) {
                self.inner.stroke_rect(r, c, width);
            }
            fn draw_shaped(
                &mut self,
                line: &ShapedLine,
                origin: PointDip,
                default: Color,
                runs: &[ColorRun],
            ) {
                self.inner.draw_shaped(line, origin, default, runs);
            }
        }

        // 通常幅（切り詰めなし）と狭幅（fit_transient_text で切り詰め）の両方でキャッシュ経路を通らない
        for (w, git_text) in [
            (1200.0, "main *3 ↑2 ↓1"),
            (120.0, "feature/very-long-branch-name *9"),
        ] {
            let mut s = shell();
            s.set_client_size(SizeDip { w, h: 300.0 });
            s.set_status_git(StatusGit {
                text: git_text.into(),
                has_conflict: false,
            });
            let mut r = CacheGuardRenderer::new();
            s.paint(
                &mut r,
                RectDip {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h: 300.0,
                },
            );
            assert_eq!(r.inner.transient.len(), 1, "w={w}");
            let drawn = &r.inner.transient[0];
            assert!(
                !r.measured_persistent
                    .iter()
                    .any(|m| m.starts_with("main") || m.starts_with("feature")),
                "永続 measure_text に Git 文字列が入った: {:?}",
                r.measured_persistent
            );
            assert!(
                !r.drawn_persistent
                    .iter()
                    .any(|d| d.starts_with("main") || d.starts_with("feature")),
                "永続 draw_text に Git 文字列が入った: {:?}",
                r.drawn_persistent
            );
            assert!(
                r.measured_transient.iter().any(|m| m == git_text),
                "transient 測定が呼ばれていない: {:?}",
                r.measured_transient
            );
            let st = s.current_layout().status;
            let op = r
                .inner
                .ops
                .iter()
                .find_map(|o| match o {
                    DrawOp::DrawText {
                        s: t, origin, c, ..
                    } if t == drawn => Some((*origin, *c)),
                    _ => None,
                })
                .expect("Git 文字列が描かれる");
            assert!(near(op.0.x, st.x + STATUS_PAD), "{:?}", op.0);
            assert!(near(op.0.y, st.y + (st.h - 16.0) / 2.0), "{:?}", op.0);
            assert_eq!(op.1, LIGHT.chrome_fg);
        }
    }

    #[test]
    fn status_git_truncates_on_narrow_width_without_overlapping_right_items() {
        let mut s = shell();
        s.set_client_size(SizeDip { w: 360.0, h: 300.0 });
        s.set_status_doc(doc(true, true));
        s.set_status_git(StatusGit {
            text: "feature/very-long-branch-name *12 ↑3 ↓4".into(),
            has_conflict: false,
        });
        let st = s.current_layout().status;
        let rr = paint_full_rr(&mut s);
        assert_eq!(rr.transient.len(), 1);
        let git_drawn = &rr.transient[0];
        assert!(git_drawn.ends_with('…'), "省略記号: {git_drawn}");

        let status_ops: Vec<_> = texts(&rr.ops)
            .into_iter()
            .filter(|(_, o)| o.y >= st.y && o.y < st.bottom())
            .collect();
        let (_, git_origin) = status_ops
            .iter()
            .find(|(t, _)| t == git_drawn)
            .expect("切り詰めた Git 状態");
        let git_right = git_origin.x + git_drawn.chars().count() as f32 * 7.0;
        let leftmost_item = status_ops
            .iter()
            .filter(|(t, _)| t != git_drawn)
            .map(|(_, o)| o.x)
            .fold(f32::MAX, f32::min);
        assert!(near(git_origin.x, st.x + STATUS_PAD), "{git_origin:?}");
        assert!(
            git_right <= leftmost_item - STATUS_GAP + 0.01,
            "git_right={git_right} leftmost_item={leftmost_item}"
        );

        // 右側の項目だけで幅を使い切る極端な狭幅では描かずパニックしない
        s.set_client_size(SizeDip { w: 120.0, h: 300.0 });
        let rr = paint_full_rr(&mut s);
        assert!(rr.transient.is_empty());
    }

    #[test]
    fn status_git_coexists_with_notice_on_wide_bar_and_yields_on_narrow_bar() {
        let notice = Notice {
            id: messages::NOTICE_I009,
            text: messages::i009_saving("a.txt"),
            warning: false,
        };

        // 広いバー：左端に Git、その右（+ STATUS_GAP）に通知が共存
        let mut s = shell();
        s.set_status_git(StatusGit {
            text: "main *3 ↑2 ↓1".into(),
            has_conflict: false,
        });
        s.set_notice(Some(notice.clone()));
        let st = s.current_layout().status;
        let rr = paint_full_rr(&mut s);
        assert_eq!(rr.transient, ["main *3 ↑2 ↓1"]);
        let status_ops: Vec<_> = texts(&rr.ops)
            .into_iter()
            .filter(|(_, o)| o.y >= st.y && o.y < st.bottom())
            .collect();
        let (_, git_o) = status_ops
            .iter()
            .find(|(t, _)| t == "main *3 ↑2 ↓1")
            .expect("Git 状態");
        let (_, notice_o) = status_ops
            .iter()
            .find(|(t, _)| t == &notice.text)
            .expect("通知");
        let gw = "main *3 ↑2 ↓1".chars().count() as f32 * 7.0;
        assert!(near(git_o.x, st.x + STATUS_PAD), "{git_o:?}");
        assert!(
            near(notice_o.x, st.x + STATUS_PAD + gw + STATUS_GAP),
            "{notice_o:?}"
        );

        // 狭いバー（40% 上限を超過：avail=224, avail*0.4=89.6 < 91+16=107）→ Git を一時省略し通知を左端へ
        let mut s = shell();
        s.set_client_size(SizeDip { w: 240.0, h: 300.0 });
        s.set_status_git(StatusGit {
            text: "main *3 ↑2 ↓1".into(),
            has_conflict: false,
        });
        s.set_notice(Some(notice.clone()));
        let st = s.current_layout().status;
        let rr = paint_full_rr(&mut s);
        assert!(rr.transient.is_empty(), "40% 超過時は Git を省略");
        let status_ops: Vec<_> = texts(&rr.ops)
            .into_iter()
            .filter(|(_, o)| o.y >= st.y && o.y < st.bottom())
            .collect();
        assert_eq!(status_ops.len(), 1);
        assert!(near(status_ops[0].1.x, st.x + STATUS_PAD));

        // 狭いバー（40% 以内でも通知の残幅 < 80 DIP：avail=110, reserve=28+16=44 <= 44, 残 66 < 80）→ Git を省略
        let mut s = shell();
        s.set_client_size(SizeDip { w: 126.0, h: 300.0 });
        s.set_status_git(StatusGit {
            text: "main".into(),
            has_conflict: false,
        });
        s.set_notice(Some(notice));
        let st = s.current_layout().status;
        let rr = paint_full_rr(&mut s);
        assert!(rr.transient.is_empty(), "通知残幅 80 未満時は Git を省略");
        let status_ops: Vec<_> = texts(&rr.ops)
            .into_iter()
            .filter(|(_, o)| o.y >= st.y && o.y < st.bottom())
            .collect();
        assert_eq!(status_ops.len(), 1);
        assert!(near(status_ops[0].1.x, st.x + STATUS_PAD));
    }

    #[test]
    fn status_git_conflict_uses_warning_color() {
        use crate::theme::DARK;
        use ulide_platform::fake::DrawOp;

        let mut s = shell();
        s.set_status_git(StatusGit {
            text: "main (MERGING) *2".into(),
            has_conflict: true,
        });
        let rr = paint_full_rr(&mut s);
        assert_eq!(rr.transient, ["main (MERGING) *2"]);
        assert!(rr.ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s: t, c, .. } if t == "main (MERGING) *2" && *c == LIGHT.warning
        )));

        // 通知と共存していても競合時は warning 色、通常の通知は chrome_fg のまま
        s.set_notice(Some(Notice {
            id: messages::NOTICE_I009,
            text: messages::i009_saving("a.txt"),
            warning: false,
        }));
        let rr = paint_full_rr(&mut s);
        assert!(rr.ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s: t, c, .. } if t == "main (MERGING) *2" && *c == LIGHT.warning
        )));
        assert!(rr.ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s: t, c, .. } if t == &messages::i009_saving("a.txt") && *c == LIGHT.chrome_fg
        )));

        // テーマ切替にも追従
        s.set_theme(&DARK);
        let rr = paint_full_rr(&mut s);
        assert!(rr.ops.iter().any(|o| matches!(
            o,
            DrawOp::DrawText { s: t, c, .. } if t == "main (MERGING) *2" && *c == DARK.warning
        )));
    }

    // ---- 023：SidebarMode とステータスバー Git クリック（T010） ----

    #[test]
    fn sidebar_mode_defaults_to_explorer_and_toggles_cleanly() {
        let mut s = shell();
        assert_eq!(s.sidebar_mode(), SidebarMode::Explorer);
        assert!(!s.is_source_control_visible());
        assert!(!s.set_sidebar_mode(SidebarMode::Explorer));

        assert!(s.set_sidebar_mode(SidebarMode::SourceControl));
        assert_eq!(s.sidebar_mode(), SidebarMode::SourceControl);
        assert!(s.is_source_control_visible());
        assert!(!s.set_sidebar_mode(SidebarMode::SourceControl));

        // サイドバー非表示中は is_source_control_visible が false になり、再表示で戻る
        assert!(s.apply(&Command::ViewToggleTree));
        assert!(!s.is_source_control_visible());
        assert_eq!(s.sidebar_mode(), SidebarMode::SourceControl);
        assert!(s.apply(&Command::ViewToggleTree));
        assert!(s.is_source_control_visible());

        assert!(s.set_sidebar_mode(SidebarMode::Explorer));
        assert_eq!(s.sidebar_mode(), SidebarMode::Explorer);
        assert!(!s.is_source_control_visible());

        // ターミナル専用ウィンドウは常に Explorer のまま切替を無視する
        let mut ts = tshell();
        assert_eq!(ts.sidebar_mode(), SidebarMode::Explorer);
        assert!(!ts.set_sidebar_mode(SidebarMode::SourceControl));
        assert_eq!(ts.sidebar_mode(), SidebarMode::Explorer);
        assert!(!ts.is_source_control_visible());
    }

    #[test]
    fn source_control_mode_skips_tree_hint_while_keeping_border_and_splitter() {
        use ulide_platform::fake::DrawOp;

        let mut s = shell();
        s.set_focus(Area::Tree);
        let explorer_ops = paint_ops_full(&mut s);
        assert!(
            explorer_ops
                .iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == messages::TREE_HINT))
        );

        assert!(s.set_sidebar_mode(SidebarMode::SourceControl));
        let sc_ops = paint_ops_full(&mut s);
        assert!(
            !sc_ops
                .iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == messages::TREE_HINT)),
            "SourceControl モードでは TREE_HINT を描かない"
        );
        let tree_rect = s.current_layout().tree.unwrap();
        let splitter_rect = s.current_layout().tree_splitter.unwrap();
        assert!(sc_ops.iter().any(|o| matches!(
            o,
            DrawOp::FillRect { r, c } if *r == splitter_rect && *c == LIGHT.chrome_hover
        )));
        assert!(sc_ops.iter().any(|o| matches!(
            o,
            DrawOp::StrokeRect { r, c, .. } if *r == tree_rect && *c == LIGHT.focus_border
        )));

        // Explorer に戻すと元の描画と完全一致
        assert!(s.set_sidebar_mode(SidebarMode::Explorer));
        assert_eq!(paint_ops_full(&mut s), explorer_ops);
    }

    #[test]
    fn status_git_rect_tracks_drawn_git_text_and_clicks_emit_switch_branch() {
        let mut s = shell();
        assert_eq!(s.status_git_rect(), None);
        paint_full_rr(&mut s);
        assert_eq!(s.status_git_rect(), None);

        // Git 状態を描画すると当たり判定矩形が記録される
        s.set_status_git(StatusGit {
            text: "main *2".into(),
            has_conflict: false,
        });
        paint_full_rr(&mut s);
        let st = s.current_layout().status;
        let git_rect = s.status_git_rect().expect("Git 表示の当たり判定矩形");
        assert!(near(git_rect.y, st.y) && near(git_rect.h, st.h));
        let gw = "main *2".chars().count() as f32 * 7.0;
        assert!(near(git_rect.x, st.x + STATUS_PAD - STATUS_GIT_HIT_PAD));
        assert!(near(git_rect.w, gw + STATUS_GIT_HIT_PAD * 2.0));

        // 左クリックで GitSwitchBranch を発行（フォーカス・ドラッグは変えない）
        let hit_pos = mid_of(git_rect);
        assert_eq!(s.cursor_at(hit_pos), CursorShape::Arrow);
        let res = s.on_mouse(&ev(MouseKind::Down, hit_pos.x, hit_pos.y));
        assert_eq!(
            res,
            MouseResult {
                command: Some(Command::GitSwitchBranch),
                ..MouseResult::default()
            }
        );
        assert_eq!(s.focus(), Area::Editor);
        assert!(s.drag.is_none());

        // 右クリックや矩形外クリックは何も発行しない
        assert_eq!(
            s.on_mouse(&right_down(hit_pos.x, hit_pos.y)),
            MouseResult::default()
        );
        assert_eq!(
            s.on_mouse(&ev(MouseKind::Down, git_rect.right() + 20.0, hit_pos.y)),
            MouseResult::default()
        );

        // 通知と共存する広いバーでも当たり判定が維持され通知と重ならない
        let notice = Notice {
            id: messages::NOTICE_I009,
            text: messages::i009_saving("a.txt"),
            warning: false,
        };
        s.set_notice(Some(notice.clone()));
        paint_full_rr(&mut s);
        let coexist_rect = s.status_git_rect().expect("共存時も記録");
        let notice_start = st.x + STATUS_PAD + gw + STATUS_GAP;
        assert!(coexist_rect.right() < notice_start);
        let res = s.on_mouse(&ev(
            MouseKind::Down,
            mid_of(coexist_rect).x,
            mid_of(coexist_rect).y,
        ));
        assert_eq!(res.command, Some(Command::GitSwitchBranch));

        // 狭いバーで通知優先により Git が省略されたら None にクリアされる
        // avail = 160 - 16 = 144, avail * 0.4 = 57.6 < reserve (49 + 16 = 65)
        s.set_client_size(SizeDip { w: 160.0, h: 300.0 });
        paint_full_rr(&mut s);
        assert_eq!(s.status_git_rect(), None);
        let narrow_st = s.current_layout().status;
        assert_eq!(
            s.on_mouse(&ev(
                MouseKind::Down,
                narrow_st.x + STATUS_PAD + 5.0,
                narrow_st.y + 10.0
            )),
            MouseResult::default()
        );

        // 空の StatusGit に戻すとクリアされる
        s.set_client_size(C1200);
        s.set_notice(None);
        paint_full_rr(&mut s);
        assert!(s.status_git_rect().is_some());
        s.set_status_git(StatusGit::default());
        assert_eq!(s.status_git_rect(), None);
        paint_full_rr(&mut s);
        assert_eq!(s.status_git_rect(), None);

        // ターミナル専用ウィンドウでは常に None
        let mut ts = tshell();
        ts.set_status_git(StatusGit {
            text: "main".into(),
            has_conflict: false,
        });
        paint_full_rr(&mut ts);
        assert_eq!(ts.status_git_rect(), None);
    }
}
