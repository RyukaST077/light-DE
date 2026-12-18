//! メニューバー（data-model §4、M-029 §4.2・§4.4、contracts/keymap.md §2）。
//!
//! 状態：`Inactive`／`Focused { index }`／`Open { index }`。`Focused`・`Open` の間は
//! `Shell::focus == Area::MenuBar` で、入る直前の領域を `return_focus` に覚えて戻る。
//! Alt 単独の判定：Alt の押下で「待機」、離したとき待機のままなら `Focused { 0 }`
//! （間に他のキーが 1 つでも来たら待機は解除）。タイマーは使わない（原則 III）。

use super::{InputResult, MENU_PAD, PopupOwner, Shell, rect, tabbar};
use crate::command::{Command, CommandContext};
use crate::keymap::{self, MENUS, MenuDef, MenuItem, TERM_WINDOW_MENUS, vk};
use crate::messages;
use ulide_platform::ui::{
    Color, FontRole, KeyEvent, MenuOutcome, MenuStyle, PointDip, PopupEntry, PopupItemProbe,
    PopupMenu, PopupProbe, Renderer,
};

use super::Area;

/// エディタの右クリックメニューの項目（ID、コマンド、ラベル、アクセスキー、ショートカットの表示）。
/// 3 番目と 4 番目の間に区切りを入れる（［編集］メニューと同じ文言：FR-012）。
const EDITOR_MENU: [(u32, Command, &str, char, &str); 4] = [
    (1, Command::EditCut, "切り取り(T)", 'T', "Ctrl+X"),
    (2, Command::EditCopy, "コピー(C)", 'C', "Ctrl+C"),
    (3, Command::EditPaste, "貼り付け(P)", 'P', "Ctrl+V"),
    (4, Command::EditSelectAll, "すべて選択(A)", 'A', "Ctrl+A"),
];

/// `TREE_MENU` の 1 項目：（ID、ラベル、アクセスキー）、コマンド、ショートカットの表示。
type TreeMenuItem = ((u32, &'static str, char), Command, Option<&'static str>);

/// ツリーの右クリックメニューの項目（ラベル・ID・アクセスキー、コマンド、ショートカットの表示）。
/// 区切りは「開く」の後と「名前の変更」の前（CM06）。表示は［ワークスペース］メニューと同じ文言。
const TREE_MENU: [TreeMenuItem; 6] = [
    (messages::TREE_MENU_OPEN, Command::TreeOpen, None),
    (
        messages::TREE_MENU_NEW_FILE,
        Command::TreeNewFile,
        Some("Ctrl+Alt+N"),
    ),
    (
        messages::TREE_MENU_NEW_FOLDER,
        Command::TreeNewFolder,
        Some("Ctrl+Alt+Shift+N"),
    ),
    (messages::TREE_MENU_RENAME, Command::TreeRename, Some("F2")),
    (
        messages::TREE_MENU_DELETE,
        Command::TreeDelete,
        Some("Delete"),
    ),
    (messages::TREE_MENU_COPY_PATH, Command::TreeCopyPath, None),
];

/// ツリーの右クリックメニューを作る（`anchor`＝マウスの位置・選択行の左下）。有効・無効は
/// `Command::is_enabled`（A-001：操作中は作成・名前変更・削除が無効）。
/// ターミナルの右クリックメニューの項目（（ID、ラベル、アクセスキー）、コマンド）。
const TERMINAL_MENU: [((u32, &str, char), Command); 2] = [
    (messages::TERM_MENU_COPY, Command::TerminalCopy),
    (messages::TERM_MENU_PASTE, Command::TerminalPaste),
];

/// ターミナルの右クリックメニュー（TV17）。［コピー］は選択があり有効なとき、［貼り付け］は有効なとき。
pub fn terminal_context_menu(
    anchor: PointDip,
    ctx: &CommandContext,
    has_selection: bool,
) -> PopupMenu {
    let items = TERMINAL_MENU
        .iter()
        .map(|&((id, label, access), cmd)| PopupEntry::Item {
            id,
            label: label.to_owned(),
            access: Some(access),
            shortcut: Some(
                match cmd {
                    Command::TerminalCopy => "Ctrl+Shift+C",
                    _ => "Ctrl+Shift+V",
                }
                .to_owned(),
            ),
            enabled: cmd.is_enabled(ctx) && (cmd != Command::TerminalCopy || has_selection),
        })
        .collect();
    PopupMenu { items, anchor }
}

pub fn tree_context_menu(anchor: PointDip, ctx: &CommandContext) -> PopupMenu {
    tree_menu_with(anchor, |c| c.is_enabled(ctx))
}

/// ソース管理パネルの右クリックメニューを作る（単位 #23：contracts/ui-app.md §5）。
/// 項目 ID は 1〜5（差分を表示・ファイルを開く｜ステージ・アンステージ｜変更を破棄）。
pub fn source_control_context_menu(
    pos: PointDip,
    can_diff: bool,
    can_open: bool,
    can_stage: bool,
    can_unstage: bool,
    can_discard: bool,
) -> PopupMenu {
    let entries = [
        (messages::SC_MENU_DIFF, can_diff),
        (messages::SC_MENU_OPEN, can_open),
        (messages::SC_MENU_STAGE, can_stage),
        (messages::SC_MENU_UNSTAGE, can_unstage),
        (messages::SC_MENU_DISCARD, can_discard),
    ];
    let mut items = Vec::with_capacity(entries.len() + 2);
    for (n, &((id, label, access), enabled)) in entries.iter().enumerate() {
        if n == 2 || n == 4 {
            items.push(PopupEntry::Separator);
        }
        items.push(PopupEntry::Item {
            id,
            label: label.to_owned(),
            access: Some(access),
            shortcut: None,
            enabled,
        });
    }
    PopupMenu { items, anchor: pos }
}

/// `tree_context_menu` の本体。`enabled` で項目の有効・無効を決める（コマンドの配線の有無に依らず
/// 構造を確かめるため分けてある）。
fn tree_menu_with(anchor: PointDip, enabled: impl Fn(Command) -> bool) -> PopupMenu {
    let mut items = Vec::with_capacity(TREE_MENU.len() + 2);
    for (n, &((id, label, access), cmd, shortcut)) in TREE_MENU.iter().enumerate() {
        if n == 1 || n == 3 {
            items.push(PopupEntry::Separator);
        }
        items.push(PopupEntry::Item {
            id,
            label: label.to_owned(),
            access: Some(access),
            shortcut: shortcut.map(str::to_owned),
            enabled: enabled(cmd),
        });
    }
    PopupMenu { items, anchor }
}

/// ポップアップの項目 ID → コマンド（ツリーのメニュー。不明な ID は `None`）。
fn tree_menu_command(id: u32) -> Option<Command> {
    TREE_MENU.iter().find(|m| m.0.0 == id).map(|m| m.1)
}

/// 測定用：ポップアップの要約（`owner` ＝ `"tree"` など。区切りを除く項目の ID と有効・無効だけ：
/// ラベルは含めない。`Window::probe_popup` へ渡す）。
pub fn popup_probe(owner: &'static str, menu: &PopupMenu) -> PopupProbe {
    PopupProbe {
        owner,
        items: menu
            .items
            .iter()
            .filter_map(|e| match e {
                PopupEntry::Item { id, enabled, .. } => Some(PopupItemProbe {
                    id: *id,
                    enabled: *enabled,
                }),
                PopupEntry::Separator => None,
            })
            .collect(),
    }
}

/// メニューバーの状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuBarState {
    Inactive,
    /// メニューバーにフォーカス（見出しを選択中。アクセスキーに下線）。
    Focused {
        index: usize,
    },
    /// ポップアップを開いている。
    Open {
        index: usize,
    },
}

/// `Shell` が持つメニューバーの状態一式。
#[derive(Debug)]
pub(super) struct MenuBar {
    state: MenuBarState,
    /// メニューバーに入る直前の領域（出るときに戻す）。
    return_focus: Area,
    /// Alt を押して、まだ他のキーが来ていない（離したら `Focused` に入る）。
    alt_armed: bool,
    /// Alt を押している間（アクセスキーの下線を出す）。
    alt_held: bool,
}

impl MenuBar {
    pub(super) const fn new() -> Self {
        Self {
            state: MenuBarState::Inactive,
            return_focus: Area::Editor,
            alt_armed: false,
            alt_held: false,
        }
    }

    /// 下線を出すか（`Focused`／`Open` の間、または Alt を押している間）。
    const fn underline(&self) -> bool {
        self.alt_held || !matches!(self.state, MenuBarState::Inactive)
    }

    /// 待機中の Alt 単独の判定を取り消す。
    pub(super) fn disarm(&mut self, v: u16) {
        if !vk::is_alt(v) {
            self.alt_armed = false;
        }
    }
}

impl Shell {
    /// メニューの並び（IDE は 6 つ、ターミナル専用は 1 つ）。
    pub(super) fn menus(&self) -> &'static [MenuDef] {
        if self.term_only {
            &TERM_WINDOW_MENUS
        } else {
            &MENUS
        }
    }

    /// メニューバーの見出しの文言（`menus()` と同じ並び）。
    pub(super) fn menu_labels(&self) -> &'static [&'static str] {
        if self.term_only {
            &messages::TERM_WINDOW_MENU_LABELS
        } else {
            &messages::MENU_BAR_LABELS
        }
    }

    pub fn menu_bar_state(&self) -> MenuBarState {
        self.menubar.state
    }

    /// ポップアップメニューの配色（bg＝chrome_bg、fg＝chrome_fg、hover＝chrome_hover、
    /// disabled＝line_number：A-020）。
    pub fn menu_style(&self) -> MenuStyle {
        let t = self.theme;
        MenuStyle {
            bg: t.chrome_bg,
            fg: t.chrome_fg,
            hover: t.chrome_hover,
            disabled: t.line_number,
        }
    }

    /// メニューバーに入る（`state` は `Focused`／`Open`）。入る直前の領域を覚える。
    fn enter_bar(&mut self, state: MenuBarState) {
        if self.focus != Area::MenuBar {
            self.menubar.return_focus = self.focus;
            self.focus = Area::MenuBar;
        }
        self.menubar.state = state;
    }

    /// メニューバーから出て、入る直前の領域へ戻る。
    fn leave_bar(&mut self) {
        self.menubar.state = MenuBarState::Inactive;
        if self.focus == Area::MenuBar {
            let back = self.menubar.return_focus;
            let hidden = (back == Area::Tree && !self.panels.tree_visible)
                || (back == Area::Terminal && !self.panels.term_visible);
            self.focus = if self.term_only {
                Area::Terminal
            } else if hidden {
                Area::Editor
            } else {
                back
            };
        }
    }

    /// `index` 番のメニューを開き、ポップアップの記述を返す（メニュー見出しのクリック用）。
    pub fn open_menu_at(&mut self, index: usize, ctx: &CommandContext) -> Option<PopupMenu> {
        if index >= self.menus().len() {
            return None;
        }
        self.popup_owner = PopupOwner::MenuBar;
        self.enter_bar(MenuBarState::Open { index });
        Some(self.popup_for(index, ctx))
    }

    /// エディタの右クリックメニュー（切り取り・コピー・貼り付け・──・すべて選択）を作り、持ち主を
    /// `Editor` にする（`on_menu_result` で `EditCut`／`EditCopy`／`EditPaste`／`EditSelectAll` へ）。
    /// `enabled` は `Command::is_enabled`（FR-011）。`anchor` はマウスの位置・キャレットの左下。
    pub fn editor_menu(&mut self, anchor: PointDip, ctx: &CommandContext) -> PopupMenu {
        self.popup_owner = PopupOwner::Editor;
        let mut items = Vec::with_capacity(EDITOR_MENU.len() + 1);
        for (n, &(id, cmd, label, access, shortcut)) in EDITOR_MENU.iter().enumerate() {
            if n == 3 {
                items.push(PopupEntry::Separator);
            }
            items.push(PopupEntry::Item {
                id,
                label: label.to_owned(),
                access: Some(access),
                shortcut: Some(shortcut.to_owned()),
                enabled: cmd.is_enabled(ctx),
            });
        }
        PopupMenu { items, anchor }
    }

    /// ファイルツリーの右クリックメニュー（開く｜新しいファイル・新しいフォルダ｜名前の変更・削除・
    /// パスのコピー）を作り、持ち主を `Tree` にする（`on_menu_result` で `TreeOpen` ほかへ。単位 #9：R-10）。
    /// `anchor` はマウスの位置、Shift+F10・アプリケーションキーでは選択行の左下（`TreeView::row_rect`）。
    pub fn tree_menu(&mut self, anchor: PointDip, ctx: &CommandContext) -> PopupMenu {
        self.popup_owner = PopupOwner::Tree;
        tree_context_menu(anchor, ctx)
    }

    /// ターミナルの右クリックメニュー（［コピー］［貼り付け］：SCR-001 §4.5、TV17）を作り、持ち主を `Terminal` にする。
    /// 選択が無ければ［コピー］、終了済みなら［貼り付け］が無効（`has_selection` と `is_enabled(ctx)`）。
    pub fn terminal_menu(
        &mut self,
        anchor: PointDip,
        ctx: &CommandContext,
        has_selection: bool,
    ) -> PopupMenu {
        self.popup_owner = PopupOwner::Terminal;
        terminal_context_menu(anchor, ctx, has_selection)
    }

    /// 現在のポップアップメニューの持ち主を返す（単位 #23）。
    pub fn popup_owner(&self) -> PopupOwner {
        self.popup_owner
    }

    /// ソース管理パネルの右クリックメニューの持ち主を `PopupOwner::SourceControl` に設定して返す
    /// （単位 #23：呼び出し側が `Window::popup_menu(m, shell.menu_style())` へ渡す）。
    pub fn open_source_control_menu(&mut self, menu: PopupMenu) -> PopupMenu {
        self.popup_owner = PopupOwner::SourceControl;
        menu
    }

    /// `MenuDef` → `PopupMenu`：`id`＝コマンド項目の通し番号（1 始まり、0＝取り消し）、
    /// `enabled`＝`is_enabled(ctx)`、`anchor`＝見出しの左下。
    fn popup_for(&self, index: usize, ctx: &CommandContext) -> PopupMenu {
        let def = &self.menus()[index];
        let mut next = 1;
        let items = def
            .items
            .iter()
            .map(|i| match i {
                MenuItem::Separator => PopupEntry::Separator,
                MenuItem::Item {
                    label,
                    access,
                    shortcut,
                    cmd,
                } => {
                    let id = next;
                    next += 1;
                    PopupEntry::Item {
                        id,
                        label: (*label).to_owned(),
                        access: Some(*access),
                        shortcut: shortcut.map(str::to_owned),
                        enabled: cmd.is_enabled(ctx),
                    }
                }
            })
            .collect();
        PopupMenu {
            items,
            anchor: PointDip {
                x: self.menu_ranges[index].0,
                y: self.layout.menu.bottom(),
            },
        }
    }

    /// キー押下のうちメニューバーに関わるものを処理する。処理したら true（`out` を更新）。
    /// false のときは呼び出し側が通常のキー対応（`keymap::lookup`）へ進む
    /// （`Focused` 中に他のキーが来た場合は、ここでメニューバーを抜けた上で false）。
    pub(super) fn menubar_key_down(
        &mut self,
        e: &KeyEvent,
        ctx: &CommandContext,
        out: &mut InputResult,
    ) -> bool {
        // Alt 単独：押下で待機。Ctrl・Shift と一緒のときは待機しない（IME・言語切替との衝突回避）。
        if vk::is_alt(e.vk) {
            let was_underlined = self.menubar.underline();
            self.menubar.alt_held = true;
            self.menubar.alt_armed = !e.ctrl && !e.shift;
            out.repaint = !was_underlined;
            return true;
        }
        self.menubar.alt_armed = false;
        // Alt の離しがポップアップのモーダルループに吸われると alt_held が残り、下線が消えなくなる。
        // Alt 修飾の無いキーが来たら Alt は押されていない。
        if !e.alt && self.menubar.alt_held {
            self.menubar.alt_held = false;
            out.repaint = true;
        }

        let plain = !e.ctrl && !e.shift && !e.alt;
        // F10：メニューバーの出入り（Shift+F10 はコンテキストメニューなので対象外）。
        if e.vk == vk::F10 && plain {
            match self.menubar.state {
                MenuBarState::Inactive => self.enter_bar(MenuBarState::Focused { index: 0 }),
                _ => self.leave_bar(),
            }
            out.repaint = true;
            return true;
        }
        // Alt＋アクセスキー：そのメニューを開く。
        if e.alt
            && !e.ctrl
            && !e.shift
            && let Some(index) = keymap::menu_for_access_vk(self.menus(), e.vk)
        {
            out.open_menu = self.open_menu_at(index, ctx);
            out.repaint = true;
            return true;
        }
        let MenuBarState::Focused { index } = self.menubar.state else {
            return false;
        };
        let n = self.menus().len();
        // 以降は `Focused` 中。修飾キーだけの押下では抜けない。
        if vk::is_modifier(e.vk) {
            return false;
        }
        if plain {
            match e.vk {
                vk::LEFT => {
                    self.menubar.state = MenuBarState::Focused {
                        index: (index + n - 1) % n,
                    };
                    out.repaint = true;
                    return true;
                }
                vk::RIGHT => {
                    self.menubar.state = MenuBarState::Focused {
                        index: (index + 1) % n,
                    };
                    out.repaint = true;
                    return true;
                }
                vk::DOWN | vk::UP | vk::RETURN => {
                    out.open_menu = self.open_menu_at(index, ctx);
                    out.repaint = true;
                    return true;
                }
                vk::ESCAPE => {
                    self.leave_bar();
                    out.repaint = true;
                    return true;
                }
                v => {
                    if let Some(i) = keymap::menu_for_access_vk(self.menus(), v) {
                        out.open_menu = self.open_menu_at(i, ctx);
                        out.repaint = true;
                        return true;
                    }
                }
            }
        }
        // それ以外のキー：メニューバーを抜けて、そのキーを通常どおり処理する。
        self.leave_bar();
        out.repaint = true;
        false
    }

    /// Alt を離したときの処理（それ以外のキー解放は何もしない）。
    pub(super) fn menubar_key_up(&mut self, e: &KeyEvent) -> InputResult {
        let mut out = InputResult::default();
        if !vk::is_alt(e.vk) {
            return out;
        }
        // OS の既定処理（システムメニューの起動）に渡さない。
        out.handled = true;
        let was_underlined = self.menubar.underline();
        self.menubar.alt_held = false;
        if self.menubar.alt_armed {
            self.menubar.alt_armed = false;
            match self.menubar.state {
                MenuBarState::Inactive => self.enter_bar(MenuBarState::Focused { index: 0 }),
                MenuBarState::Focused { .. } => self.leave_bar(),
                MenuBarState::Open { .. } => {}
            }
            out.repaint = true;
        } else {
            out.repaint = was_underlined != self.menubar.underline();
        }
        out
    }

    /// ポップアップの結果を受ける。
    ///
    /// - `Selected(id)`：メニューバーを抜けて（元の領域へ）項目のコマンドを返す。無効な項目・不明な id は
    ///   何も実行しない。`ViewFocusNext`／`Prev` は `on_key_down` と同じくシェル内で適用する。
    /// - `Cancelled`（と `Selected(0)`）：`Focused` に戻る。
    /// - `MoveLeft`／`MoveRight`：隣のメニュー（端で折り返す）を開き、新しいポップアップを返す。
    ///
    /// `Open` でないときの結果は無視する（`handled == false`）。
    pub fn on_menu_result(&mut self, r: MenuOutcome, ctx: &CommandContext) -> InputResult {
        // ポップアップ表示中の Alt の離しはメニューのループが受け取り、ここには来ない
        self.menubar.alt_held = false;
        // タブの右クリックメニュー（単位 #4：R-11）：メニューバーの状態は変えない
        if let PopupOwner::Tab(tab) = self.popup_owner {
            self.popup_owner = PopupOwner::MenuBar;
            let mut out = InputResult {
                handled: true,
                ..InputResult::default()
            };
            if let MenuOutcome::Selected(id) = r
                && let Some(cmd) = tabbar::menu_command(id, tab)
                && cmd.is_enabled(ctx)
                // パスの無いタブの「パスのコピー」は無効（FR-013）
                && (!matches!(cmd, Command::TabCopyPath(_)) || self.tabs.has_path(tab))
            {
                out.commands.push(cmd);
            }
            return out;
        }
        // エディタの右クリック・Shift+F10 のメニュー（単位 #5：data-model §5）：項目 ID → 編集コマンド
        if self.popup_owner == PopupOwner::Editor {
            self.popup_owner = PopupOwner::MenuBar;
            let mut out = InputResult {
                handled: true,
                ..InputResult::default()
            };
            if let MenuOutcome::Selected(id) = r
                && let Some(&(_, cmd, ..)) = EDITOR_MENU.iter().find(|m| m.0 == id)
                && cmd.is_enabled(ctx)
            {
                out.commands.push(cmd);
            }
            return out;
        }
        // ターミナルの右クリックメニュー（単位 #12）：項目 ID → コピー・貼り付け
        if self.popup_owner == PopupOwner::Terminal {
            self.popup_owner = PopupOwner::MenuBar;
            let mut out = InputResult {
                handled: true,
                ..InputResult::default()
            };
            if let MenuOutcome::Selected(id) = r
                && let Some(&(_, cmd)) = TERMINAL_MENU.iter().find(|m| m.0.0 == id)
                && cmd.is_enabled(ctx)
            {
                out.commands.push(cmd);
            }
            return out;
        }
        // ファイルツリーの右クリック・Shift+F10 のメニュー（単位 #9：R-10）：項目 ID → ツリーのコマンド
        if self.popup_owner == PopupOwner::Tree {
            self.popup_owner = PopupOwner::MenuBar;
            let mut out = InputResult {
                handled: true,
                ..InputResult::default()
            };
            if let MenuOutcome::Selected(id) = r
                && let Some(cmd) = tree_menu_command(id)
                && cmd.is_enabled(ctx)
            {
                out.commands.push(cmd);
            }
            return out;
        }
        // ソース管理パネルの右クリックメニュー（単位 #23）：項目 ID の適用は呼び出し側が行う。
        // ここでは持ち主を戻して消費済みとして返す（メニューバーの状態は変えない）。
        if self.popup_owner == PopupOwner::SourceControl {
            self.popup_owner = PopupOwner::MenuBar;
            return InputResult {
                handled: true,
                ..InputResult::default()
            };
        }
        let MenuBarState::Open { index } = self.menubar.state else {
            return InputResult::default();
        };
        let mut out = InputResult {
            handled: true,
            repaint: true,
            ..InputResult::default()
        };
        match r {
            MenuOutcome::Selected(0) | MenuOutcome::Cancelled => {
                self.menubar.state = MenuBarState::Focused { index };
            }
            MenuOutcome::Selected(id) => {
                self.leave_bar();
                if let Some(cmd) = self.menus()[index].command_for_id(id)
                    && cmd.is_enabled(ctx)
                {
                    self.run_or_queue(cmd, &mut out);
                }
            }
            MenuOutcome::MoveLeft | MenuOutcome::MoveRight => {
                let n = self.menus().len();
                let next = if r == MenuOutcome::MoveLeft {
                    (index + n - 1) % n
                } else {
                    (index + 1) % n
                };
                out.open_menu = self.open_menu_at(next, ctx);
            }
        }
        out
    }

    /// 領域の巡回はシェル内で適用し、それ以外のコマンドは呼び出し側へ返す。
    pub(super) fn run_or_queue(&mut self, cmd: Command, out: &mut InputResult) {
        if matches!(cmd, Command::ViewFocusNext | Command::ViewFocusPrev) {
            out.repaint |= self.apply(&cmd);
        } else {
            out.commands.push(cmd);
        }
    }

    /// メニューバーの描画：背景、選択中の見出しの背景（`chrome_hover`）、見出し、アクセスキーの下線。
    pub(super) fn paint_menu_bar(&self, r: &mut dyn Renderer) {
        let t = self.theme;
        let bar = self.layout.menu;
        r.fill_rect(bar, t.chrome_bg);
        let selected = match self.menubar.state {
            MenuBarState::Focused { index } | MenuBarState::Open { index } => Some(index),
            MenuBarState::Inactive => None,
        };
        let underline = self.menubar.underline();
        let y = bar.y + ((bar.h - self.line_h) / 2.0).max(0.0);
        let menus = self.menus();
        for (i, (label, &(x0, x1))) in self.menu_labels().iter().zip(&self.menu_ranges).enumerate()
        {
            if selected == Some(i) {
                r.fill_rect(rect(x0, bar.y, x1 - x0, bar.h), t.chrome_hover);
            }
            let o = PointDip {
                x: x0 + MENU_PAD,
                y,
            };
            r.draw_text(label, FontRole::Ui, o, t.chrome_fg);
            if underline {
                paint_access_underline(r, label, menus[i].access, o, self.line_h, t.chrome_fg);
            }
        }
    }
}

/// 「ファイル(F)」の `F` の下に線を引く（括弧までの幅を測って位置を決める）。
fn paint_access_underline(
    r: &mut dyn Renderer,
    label: &str,
    access: char,
    origin: PointDip,
    line_h: f32,
    color: Color,
) {
    let Some(p) = label.find('(') else { return };
    let prefix_w = r.measure_text(&label[..=p], FontRole::Ui).w;
    let mut buf = [0u8; 4];
    let key_w = r.measure_text(access.encode_utf8(&mut buf), FontRole::Ui).w;
    let y = origin.y + line_h - 1.0;
    let x = origin.x + prefix_w;
    r.draw_line(PointDip { x, y }, PointDip { x: x + key_w, y }, color, 1.0);
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::command::CommandContext;
    use crate::keymap::vk;
    use crate::theme::LIGHT;
    use ulide_platform::fake::{DrawOp, RecordingRenderer};
    use ulide_platform::ui::{KeyEvent, MenuOutcome, PopupEntry};

    const CX: CommandContext = CommandContext::for_this_unit();

    fn full() -> RectDip {
        RectDip {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 800.0,
        }
    }

    fn shell() -> Shell {
        let mut s = Shell::new(&LIGHT);
        s.set_client_size(SizeDip {
            w: 1200.0,
            h: 800.0,
        });
        let mut rr = RecordingRenderer::new();
        s.paint(&mut rr, full());
        s
    }

    fn ke(v: u16, mods: &str) -> KeyEvent {
        KeyEvent {
            vk: v,
            ctrl: mods.contains('C'),
            shift: mods.contains('S'),
            alt: mods.contains('A'),
            repeat: false,
            composing: false,
        }
    }

    fn down(s: &mut Shell, v: u16, mods: &str) -> InputResult {
        s.on_key_down(&ke(v, mods), &CX)
    }

    fn up(s: &mut Shell, v: u16, mods: &str) -> InputResult {
        s.on_key_up(&ke(v, mods), &CX)
    }

    /// Alt の押下→離し。
    fn tap_alt(s: &mut Shell) {
        down(s, vk::MENU, "A");
        up(s, vk::MENU, "");
    }

    fn paint_ops(s: &mut Shell) -> Vec<DrawOp> {
        let mut rr = RecordingRenderer::new();
        s.paint(&mut rr, full());
        rr.ops
    }

    fn lines(s: &mut Shell) -> Vec<(PointDip, PointDip)> {
        paint_ops(s)
            .iter()
            .filter_map(|o| match o {
                DrawOp::DrawLine { a, b, .. } => Some((*a, *b)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn m01_alt_press_release_focuses_menu_bar() {
        let mut s = shell();
        s.set_focus(Area::Tree);
        let r = down(&mut s, vk::MENU, "A");
        assert!(r.handled && r.commands.is_empty() && r.open_menu.is_none());
        // 押している間はまだ入らない。
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        let r = up(&mut s, vk::MENU, "");
        assert!(r.handled && r.repaint);
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 0 });
        assert_eq!(s.focus(), Area::MenuBar);
    }

    #[test]
    fn m01_alt_with_another_key_does_not_enter() {
        let mut s = shell();
        down(&mut s, vk::MENU, "A");
        // 割り当てのない Alt+A（間に他のキー）。
        let r = down(&mut s, 0x41, "A");
        assert!(!r.handled);
        up(&mut s, 0x41, "A");
        up(&mut s, vk::MENU, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Editor);
        // Alt+Space（システムメニュー）は OS に任せる。
        down(&mut s, vk::MENU, "A");
        assert!(!down(&mut s, vk::SPACE, "A").handled);
        up(&mut s, vk::MENU, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        // Ctrl が間に入っても入らない。
        down(&mut s, vk::MENU, "A");
        down(&mut s, vk::CONTROL, "CA");
        up(&mut s, vk::MENU, "C");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
    }

    #[test]
    fn m01_alt_does_not_arm_with_ctrl_or_shift_held() {
        let mut s = shell();
        down(&mut s, vk::MENU, "CA");
        up(&mut s, vk::MENU, "C");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        down(&mut s, vk::MENU, "SA");
        up(&mut s, vk::MENU, "S");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
    }

    #[test]
    fn m01_alt_again_leaves_menu_bar() {
        let mut s = shell();
        tap_alt(&mut s);
        assert_eq!(s.focus(), Area::MenuBar);
        tap_alt(&mut s);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn m02_f10_focuses_menu_bar_and_toggles() {
        let mut s = shell();
        let r = down(&mut s, vk::F10, "");
        assert!(r.handled && r.repaint);
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 0 });
        assert_eq!(s.focus(), Area::MenuBar);
        let r = down(&mut s, vk::F10, "");
        assert!(r.handled);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Editor);
        // Shift+F10 はコンテキストメニュー（単位 #5：エディタにフォーカスがあるとき開く。メニューバーは動かない）。
        let r = down(&mut s, vk::F10, "S");
        assert!(r.handled && r.open_menu.is_some());
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn m03_alt_f_opens_file_menu() {
        let mut s = shell();
        down(&mut s, vk::MENU, "A");
        let r = down(&mut s, 0x46, "A");
        assert!(r.handled && r.repaint);
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 0 });
        assert_eq!(s.focus(), Area::MenuBar);
        let m = r.open_menu.expect("ポップアップ");
        assert_eq!(m.items.len(), 13);
        assert_eq!(m.anchor.x, s.menu_title_ranges()[0].0);
        // Alt を離しても Focused には入らない。
        up(&mut s, vk::MENU, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 0 });
    }

    #[test]
    fn m04_alt_e_w_v_t_g_open_their_menus() {
        for (v, index, n) in [
            (0x45, 1, 13),
            (0x57, 2, 4),
            (0x56, 3, 9),
            (0x54, 4, 6),
            (0x47, 5, 28),
        ] {
            let mut s = shell();
            let r = down(&mut s, v, "A");
            assert!(r.handled, "vk={v:#X}");
            assert_eq!(s.menu_bar_state(), MenuBarState::Open { index });
            assert_eq!(r.open_menu.expect("ポップアップ").items.len(), n);
        }
    }

    #[test]
    fn m05_right_left_wrap_in_menu_bar() {
        let mut s = shell();
        tap_alt(&mut s);
        for want in [1, 2, 3, 4, 5, 0] {
            let r = down(&mut s, vk::RIGHT, "");
            assert!(r.handled && r.repaint);
            assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: want });
        }
        let r = down(&mut s, vk::LEFT, "");
        assert!(r.handled);
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 5 });
        down(&mut s, vk::LEFT, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 4 });
    }

    #[test]
    fn m06_escape_returns_to_previous_area() {
        for area in [Area::Tree, Area::Editor] {
            let mut s = shell();
            s.set_focus(area);
            tap_alt(&mut s);
            assert_eq!(s.focus(), Area::MenuBar);
            let r = down(&mut s, vk::ESCAPE, "");
            assert!(r.handled && r.repaint);
            assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
            assert_eq!(s.focus(), area);
        }
        // ターミナルから F10 で入っても戻る。
        let mut s = shell();
        s.apply(&Command::ViewToggleTerminal);
        down(&mut s, vk::F10, "");
        down(&mut s, vk::ESCAPE, "");
        assert_eq!(s.focus(), Area::Terminal);
    }

    #[test]
    fn m07_alt_f4_is_app_exit_and_opens_no_menu() {
        let mut s = shell();
        down(&mut s, vk::MENU, "A");
        let r = down(&mut s, vk::F4, "A");
        assert_eq!(r.commands, vec![Command::AppExit]);
        assert!(r.handled && r.open_menu.is_none());
        up(&mut s, vk::F4, "A");
        up(&mut s, vk::MENU, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn down_and_enter_open_the_selected_menu() {
        for v in [vk::DOWN, vk::RETURN, vk::UP] {
            let mut s = shell();
            tap_alt(&mut s);
            down(&mut s, vk::RIGHT, "");
            let r = down(&mut s, v, "");
            assert!(r.handled && r.repaint);
            assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 1 });
            assert_eq!(r.open_menu.expect("ポップアップ").items.len(), 13);
        }
    }

    #[test]
    fn access_letter_in_focused_state_opens_menu() {
        let mut s = shell();
        tap_alt(&mut s);
        let r = down(&mut s, 0x56, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 3 });
        assert!(r.open_menu.is_some());
    }

    #[test]
    fn other_key_in_focused_state_leaves_and_is_processed() {
        let mut s = shell();
        s.set_focus(Area::Tree);
        tap_alt(&mut s);
        let r = down(&mut s, 0x42, "C"); // Ctrl+B
        assert_eq!(r.commands, vec![Command::ViewToggleTree]);
        assert!(r.handled && r.repaint);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Tree);
        // 修飾キーだけでは抜けない。
        tap_alt(&mut s);
        let r = down(&mut s, vk::CONTROL, "C");
        assert!(!r.handled);
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 0 });
    }

    #[test]
    fn cancelled_returns_to_focused() {
        let mut s = shell();
        down(&mut s, 0x56, "A"); // Alt+V
        let r = s.on_menu_result(MenuOutcome::Cancelled, &CX);
        assert!(r.handled && r.repaint && r.commands.is_empty() && r.open_menu.is_none());
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 3 });
        assert_eq!(s.focus(), Area::MenuBar);
        // さらに Esc で Inactive。
        down(&mut s, vk::ESCAPE, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Editor);
    }

    #[test]
    fn move_left_right_open_the_neighbor_and_wrap() {
        let mut s = shell();
        down(&mut s, 0x54, "A"); // Alt+T（index 4）
        let r = s.on_menu_result(MenuOutcome::MoveRight, &CX);
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 5 });
        assert_eq!(r.open_menu.expect("次のポップアップ").items.len(), 28);
        let r = s.on_menu_result(MenuOutcome::MoveRight, &CX);
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 0 });
        assert_eq!(r.open_menu.expect("次のポップアップ").items.len(), 13);
        let r = s.on_menu_result(MenuOutcome::MoveLeft, &CX);
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 5 });
        assert_eq!(r.open_menu.expect("前のポップアップ").items.len(), 28);
        let r = s.on_menu_result(MenuOutcome::MoveLeft, &CX);
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 4 });
        assert_eq!(r.open_menu.expect("前のポップアップ").items.len(), 6);
    }

    #[test]
    fn selected_runs_command_and_leaves_menu_bar() {
        let mut s = shell();
        s.set_focus(Area::Tree);
        down(&mut s, 0x56, "A"); // 表示(V)
        // 1＝ファイルツリー。
        let r = s.on_menu_result(MenuOutcome::Selected(1), &CX);
        assert_eq!(r.commands, vec![Command::ViewToggleTree]);
        assert!(r.handled && r.repaint);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        assert_eq!(s.focus(), Area::Tree);
        // 終了（ファイルの 10 番）。
        down(&mut s, 0x46, "A");
        let r = s.on_menu_result(MenuOutcome::Selected(10), &CX);
        assert_eq!(r.commands, vec![Command::AppExit]);
    }

    #[test]
    fn selected_focus_command_is_applied_inside_shell() {
        let mut s = shell();
        down(&mut s, 0x56, "A");
        // 表示(V) のコマンド項目：ツリー 1、ソース管理 2、ターミナル 3、次のタブ 4、前のタブ 5、次の領域 6、前の領域 7。
        let r = s.on_menu_result(MenuOutcome::Selected(6), &CX);
        assert!(r.commands.is_empty());
        assert_eq!(s.focus(), Area::Tree); // Editor → Tree
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
    }

    #[test]
    fn selected_disabled_or_unknown_runs_nothing() {
        let mut s = shell();
        down(&mut s, 0x46, "A");
        // 9＝設定（機能 014 から常に有効）。
        let r = s.on_menu_result(MenuOutcome::Selected(9), &CX);
        assert_eq!(r.commands, vec![Command::AppSettings]);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        // Open でないときの結果は無視。
        let r = s.on_menu_result(MenuOutcome::MoveRight, &CX);
        assert!(!r.handled && r.open_menu.is_none());
        // id 0（取り消し）と範囲外。
        down(&mut s, 0x46, "A");
        let r = s.on_menu_result(MenuOutcome::Selected(0), &CX);
        assert!(r.commands.is_empty());
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 0 });
        down(&mut s, vk::DOWN, "");
        let r = s.on_menu_result(MenuOutcome::Selected(99), &CX);
        assert!(r.commands.is_empty());
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
    }

    #[test]
    fn mouse_click_opens_menu_via_open_menu_at() {
        let mut s = shell();
        s.set_focus(Area::Tree);
        let m = s.open_menu_at(2, &CX).expect("ポップアップ");
        assert_eq!(m.items.len(), 4);
        assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 2 });
        assert_eq!(s.focus(), Area::MenuBar);
        assert!(s.open_menu_at(6, &CX).is_none());
        s.on_menu_result(MenuOutcome::Cancelled, &CX);
        s.on_menu_result(MenuOutcome::Cancelled, &CX); // 無視される
        down(&mut s, vk::ESCAPE, "");
        assert_eq!(s.focus(), Area::Tree);
    }

    #[test]
    fn popup_marks_disabled_items() {
        let mut s = shell();
        let r = down(&mut s, 0x56, "A");
        let m = r.open_menu.expect("ポップアップ");
        let enabled: Vec<bool> = m
            .items
            .iter()
            .filter_map(|e| match e {
                PopupEntry::Item { enabled, .. } => Some(*enabled),
                PopupEntry::Separator => None,
            })
            .collect();
        // ツリー・ソース管理・ターミナル有効、タブ移動 2 つ無効、領域移動 2 つ有効。
        assert_eq!(enabled, [true, true, true, false, false, true, true]);
    }

    // ---- 描画 ----

    #[test]
    fn underline_only_while_focused_open_or_alt_held() {
        let mut s = shell();
        assert!(lines(&mut s).is_empty(), "通常時は下線なし");
        // Alt 押下中。
        down(&mut s, vk::MENU, "A");
        let l = lines(&mut s);
        assert_eq!(l.len(), 6, "6 つの見出しすべて");
        // 「ファイル(F)」：先頭「ファイル(」は 5 文字×7 DIP、F は 7 DIP。
        let x0 = s.menu_title_ranges()[0].0 + MENU_PAD + 35.0;
        let (a, b) = l[0];
        assert!(
            (a.x - x0).abs() < 0.01 && (b.x - (x0 + 7.0)).abs() < 0.01,
            "{a:?} {b:?}"
        );
        assert_eq!(a.y, b.y);
        up(&mut s, vk::MENU, "");
        // Focused。
        assert_eq!(lines(&mut s).len(), 6);
        down(&mut s, vk::ESCAPE, "");
        assert!(lines(&mut s).is_empty(), "Esc の後は下線なし");
        // Open。
        down(&mut s, 0x45, "A");
        assert_eq!(lines(&mut s).len(), 6);
        up(&mut s, vk::MENU, "");
        s.on_menu_result(MenuOutcome::Selected(0), &CX);
        down(&mut s, vk::ESCAPE, "");
        assert!(lines(&mut s).is_empty());
    }

    #[test]
    fn underline_cleared_when_alt_release_was_swallowed_by_popup() {
        // Alt+V でポップアップ → Alt の離しはメニューのループが受け取り、こちらに来ない（E2E で発見）。
        let mut s = shell();
        down(&mut s, vk::MENU, "A");
        down(&mut s, 0x56, "A");
        s.on_menu_result(MenuOutcome::Selected(1), &CX);
        assert!(lines(&mut s).is_empty(), "項目の実行後は下線なし");
        // 結果が来ない経路でも、Alt 修飾の無いキーで消える。
        let mut s = shell();
        down(&mut s, vk::MENU, "A");
        down(&mut s, 0x56, "A");
        s.on_menu_result(MenuOutcome::Cancelled, &CX);
        down(&mut s, vk::ESCAPE, "");
        let r = down(&mut s, vk::F6, "");
        assert!(r.handled);
        assert!(lines(&mut s).is_empty(), "Alt を離した後は下線なし");
    }

    #[test]
    fn alt_release_without_entering_repaints_to_hide_underline() {
        let mut s = shell();
        let r = down(&mut s, vk::MENU, "A");
        assert!(r.repaint, "下線が出る");
        down(&mut s, 0x41, "A"); // 他のキー
        let r = up(&mut s, vk::MENU, "");
        assert!(r.handled && r.repaint, "下線が消える");
    }

    #[test]
    fn selected_title_uses_chrome_hover_background() {
        let mut s = shell();
        let title_fills = |s: &mut Shell| {
            paint_ops(s)
                .iter()
                .filter_map(|o| match o {
                    DrawOp::FillRect { r, c } if r.y == 0.0 && r.h == 26.0 && r.w < 1000.0 => {
                        Some((*r, c.0))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(title_fills(&mut s).is_empty());
        tap_alt(&mut s);
        down(&mut s, vk::RIGHT, "");
        let f = title_fills(&mut s);
        let (x0, x1) = s.menu_title_ranges()[1];
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].1, LIGHT.chrome_hover.0);
        assert!((f[0].0.x - x0).abs() < 0.01 && (f[0].0.w - (x1 - x0)).abs() < 0.01);
    }

    #[test]
    fn menu_style_uses_theme_tokens() {
        let s = shell();
        let st = s.menu_style();
        assert_eq!(st.bg, LIGHT.chrome_bg);
        assert_eq!(st.fg, LIGHT.chrome_fg);
        assert_eq!(st.hover, LIGHT.chrome_hover);
        assert_eq!(st.disabled, LIGHT.line_number);
    }

    // ---- 単位 #9：ツリーのポップアップ（CM06〜CM08、R-10） ----

    use super::{source_control_context_menu, tree_menu_command, tree_menu_with};
    use crate::command::TreeSel;

    fn pt(x: f32, y: f32) -> PointDip {
        PointDip { x, y }
    }

    /// 区切りを `None`、項目を `Some((id, enabled))` にした並び。
    fn shape(m: &PopupMenu) -> Vec<Option<(u32, bool)>> {
        m.items
            .iter()
            .map(|e| match e {
                PopupEntry::Item { id, enabled, .. } => Some((*id, *enabled)),
                PopupEntry::Separator => None,
            })
            .collect()
    }

    fn ws(sel: TreeSel, is_file: bool) -> CommandContext {
        CommandContext {
            workspace_open: true,
            tree_selection: sel,
            tree_selection_is_file: is_file,
            ..CX
        }
    }

    #[test]
    fn cm06_tree_menu_has_six_items_and_two_separators() {
        // 配線の有無に依らない構造の確認（有効・無効は closure で全部有効にする）
        let m = tree_menu_with(pt(5.0, 6.0), |_| true);
        assert_eq!(m.anchor, pt(5.0, 6.0));
        assert_eq!(
            shape(&m),
            [
                Some((1, true)),
                None,
                Some((2, true)),
                Some((3, true)),
                None,
                Some((4, true)),
                Some((5, true)),
                Some((6, true)),
            ]
        );
        // ラベル・アクセスキー・ショートカット
        let labels: Vec<(String, Option<char>, Option<String>)> = m
            .items
            .iter()
            .filter_map(|e| match e {
                PopupEntry::Item {
                    label,
                    access,
                    shortcut,
                    ..
                } => Some((label.clone(), *access, shortcut.clone())),
                PopupEntry::Separator => None,
            })
            .collect();
        let want = [
            ("開く(O)", 'O', None),
            ("新しいファイル(N)…", 'N', Some("Ctrl+Alt+N")),
            ("新しいフォルダ(D)…", 'D', Some("Ctrl+Alt+Shift+N")),
            ("名前の変更(R)", 'R', Some("F2")),
            ("削除(L)", 'L', Some("Delete")),
            ("パスのコピー(P)", 'P', None),
        ];
        for ((label, access, sc), (wl, wa, ws)) in labels.iter().zip(want) {
            assert_eq!(label, wl);
            assert_eq!(*access, Some(wa));
            assert_eq!(sc.as_deref(), ws);
        }
    }

    #[test]
    fn cm06_tree_menu_for_a_file_enables_everything() {
        let m = tree_context_menu(pt(0.0, 0.0), &ws(TreeSel::Item, true));
        assert!(shape(&m).into_iter().flatten().all(|(_, e)| e), "{m:?}");
    }

    #[test]
    fn cm07_folder_disables_only_open_and_root_disables_open_rename_delete() {
        let m = tree_context_menu(pt(0.0, 0.0), &ws(TreeSel::Item, false));
        let en: Vec<_> = shape(&m).into_iter().flatten().collect();
        assert_eq!(
            en,
            [
                (1, false),
                (2, true),
                (3, true),
                (4, true),
                (5, true),
                (6, true)
            ]
        );
        let m = tree_context_menu(pt(0.0, 0.0), &ws(TreeSel::Root, false));
        let en: Vec<_> = shape(&m).into_iter().flatten().collect();
        assert_eq!(
            en,
            [
                (1, false),
                (2, true),
                (3, true),
                (4, false),
                (5, false),
                (6, true)
            ]
        );
    }

    #[test]
    fn cm08_menu_ids_map_to_tree_commands() {
        let want = [
            (1, Command::TreeOpen),
            (2, Command::TreeNewFile),
            (3, Command::TreeNewFolder),
            (4, Command::TreeRename),
            (5, Command::TreeDelete),
            (6, Command::TreeCopyPath),
        ];
        for (id, cmd) in want {
            assert_eq!(tree_menu_command(id), Some(cmd), "{id}");
        }
        assert_eq!(tree_menu_command(0), None);
        assert_eq!(tree_menu_command(7), None);
    }

    #[test]
    fn tree_menu_takes_the_popup_owner_and_cancel_runs_nothing() {
        let mut s = shell();
        let m = s.tree_menu(pt(10.0, 20.0), &ws(TreeSel::Item, true));
        assert_eq!(s.popup_owner, PopupOwner::Tree);
        assert_eq!(m.anchor, pt(10.0, 20.0));
        let out = s.on_menu_result(MenuOutcome::Cancelled, &ws(TreeSel::Item, true));
        assert!(out.handled && out.commands.is_empty());
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
        // 不明な ID も何も実行しない
        s.tree_menu(pt(0.0, 0.0), &CX);
        let out = s.on_menu_result(MenuOutcome::Selected(99), &CX);
        assert!(out.handled && out.commands.is_empty());
        assert_eq!(s.popup_owner, PopupOwner::MenuBar);
    }

    #[test]
    fn cm08_tree_menu_result_runs_the_command_when_enabled() {
        let cx = ws(TreeSel::Item, true);
        for (id, cmd) in [
            (1, Command::TreeOpen),
            (6, Command::TreeCopyPath),
            (5, Command::TreeDelete),
        ] {
            let mut s = shell();
            s.tree_menu(pt(0.0, 0.0), &cx);
            let out = s.on_menu_result(MenuOutcome::Selected(id), &cx);
            assert_eq!(out.commands, vec![cmd], "{id}");
            assert_eq!(s.popup_owner, PopupOwner::MenuBar);
        }
        // 無効な項目（フォルダの「開く」）は実行しない
        let dir = ws(TreeSel::Item, false);
        let mut s = shell();
        s.tree_menu(pt(0.0, 0.0), &dir);
        assert!(
            s.on_menu_result(MenuOutcome::Selected(1), &dir)
                .commands
                .is_empty()
        );
    }

    #[test]
    fn popup_probe_lists_ids_and_enabled_without_labels() {
        let m = tree_menu_with(pt(0.0, 0.0), |c| c != Command::TreeOpen);
        let p = popup_probe("tree", &m);
        assert_eq!(p.owner, "tree");
        let got: Vec<(u32, bool)> = p.items.iter().map(|i| (i.id, i.enabled)).collect();
        assert_eq!(
            got,
            [
                (1, false),
                (2, true),
                (3, true),
                (4, true),
                (5, true),
                (6, true)
            ]
        );
    }

    #[test]
    fn git_menu_popup_preserves_numeric_access_keys_and_dispatches_all_twenty_three_commands() {
        let cx = CommandContext {
            workspace_open: true,
            ..CX
        };
        let mut s = shell();
        let m = s.open_menu_at(5, &cx).expect("Git ポップアップ");
        assert_eq!(m.items.len(), 28);
        let accesses: Vec<Option<char>> = m
            .items
            .iter()
            .filter_map(|e| match e {
                PopupEntry::Item { access, .. } => Some(*access),
                PopupEntry::Separator => None,
            })
            .collect();
        assert_eq!(
            accesses,
            [
                Some('S'),
                Some('B'),
                Some('R'),
                Some('F'),
                Some('I'),
                Some('O'),
                Some('A'),
                Some('U'),
                Some('E'),
                Some('L'),
                Some('M'),
                Some('T'),
                Some('D'),
                Some('H'),
                Some('W'),
                Some('N'),
                Some('P'),
                Some('C'),
                Some('V'),
                Some('1'),
                Some('2'),
                Some('3'),
                Some('X'),
            ]
        );
        assert!(accesses.iter().flatten().all(|c| c.is_ascii_alphanumeric()));

        let want = [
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
        ];
        for (id, cmd) in want {
            let mut s = shell();
            let r = s.on_key_down(&ke(0x47, "A"), &cx);
            assert!(r.open_menu.is_some());
            let out = s.on_menu_result(MenuOutcome::Selected(id), &cx);
            assert_eq!(out.commands, vec![cmd], "id={id}");
            assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
        }
    }

    #[test]
    fn source_control_context_menu_builds_five_items_with_flags() {
        let m = source_control_context_menu(pt(12.0, 34.0), true, true, true, false, true);
        assert_eq!(m.anchor, pt(12.0, 34.0));
        assert_eq!(
            shape(&m),
            [
                Some((1, true)),
                Some((2, true)),
                None,
                Some((3, true)),
                Some((4, false)),
                None,
                Some((5, true)),
            ]
        );
        let items: Vec<(String, Option<char>, Option<String>)> = m
            .items
            .iter()
            .filter_map(|e| match e {
                PopupEntry::Item {
                    label,
                    access,
                    shortcut,
                    ..
                } => Some((label.clone(), *access, shortcut.clone())),
                PopupEntry::Separator => None,
            })
            .collect();
        let want = [
            ("差分を表示(D)", 'D'),
            ("ファイルを開く(O)", 'O'),
            ("ステージ(S)", 'S'),
            ("アンステージ(U)", 'U'),
            ("変更を破棄(X)...", 'X'),
        ];
        assert_eq!(items.len(), want.len());
        for ((label, access, sc), (wl, wa)) in items.iter().zip(want) {
            assert_eq!(label, wl);
            assert_eq!(*access, Some(wa));
            assert_eq!(*sc, None);
        }
        // Staged 行の例：アンステージのみ有効、ステージ・破棄は無効
        let staged = source_control_context_menu(pt(0.0, 0.0), true, true, false, true, false);
        let probe = popup_probe("source_control", &staged);
        let flags: Vec<(u32, bool)> = probe.items.iter().map(|i| (i.id, i.enabled)).collect();
        assert_eq!(
            flags,
            [(1, true), (2, true), (3, false), (4, true), (5, false)]
        );
    }

    #[test]
    fn open_source_control_menu_sets_owner_and_resets_on_result() {
        let mut s = shell();
        assert_eq!(s.popup_owner(), PopupOwner::MenuBar);
        let m = s.open_source_control_menu(source_control_context_menu(
            pt(15.0, 25.0),
            true,
            true,
            true,
            false,
            true,
        ));
        assert_eq!(m.anchor, pt(15.0, 25.0));
        assert_eq!(s.popup_owner(), PopupOwner::SourceControl);
        let out = s.on_menu_result(MenuOutcome::Selected(1), &CX);
        assert!(out.handled && out.commands.is_empty());
        assert_eq!(s.popup_owner(), PopupOwner::MenuBar);
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);

        s.open_source_control_menu(source_control_context_menu(
            pt(0.0, 0.0),
            false,
            true,
            false,
            false,
            false,
        ));
        assert_eq!(s.popup_owner(), PopupOwner::SourceControl);
        let out = s.on_menu_result(MenuOutcome::Cancelled, &CX);
        assert!(out.handled && out.commands.is_empty());
        assert_eq!(s.popup_owner(), PopupOwner::MenuBar);
    }

    #[test]
    fn diff_tab_disables_file_save_and_save_as_in_file_menu() {
        let cx = CommandContext {
            active_is_diff: true,
            ..CX
        };
        let mut s = shell();
        let m = s.open_menu_at(0, &cx).expect("ファイルポップアップ");
        let enabled_for = |target: u32| -> bool {
            m.items
                .iter()
                .find_map(|e| match e {
                    PopupEntry::Item { id, enabled, .. } if *id == target => Some(*enabled),
                    _ => None,
                })
                .expect("項目あり")
        };
        // ファイルメニューのコマンド項目：5=保存、6=名前を付けて保存
        assert!(!enabled_for(5));
        assert!(!enabled_for(6));
    }
}
