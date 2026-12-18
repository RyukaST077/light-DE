//! キー対応表とメニュー定義（M-034 §4、data-model §6・§7、contracts/keymap.md）。
//!
//! すべて静的な表。`lookup` は割り当てを行わない（キー入力の経路）。
//! Alt 単独・F10・Alt＋英字・Shift+F10 は `lookup` を通らず `Shell` が先に処理する。

use crate::command::{Command, CommandContext};
use crate::messages;
use crate::shell::Area;
use ulide_platform::ui::KeyEvent;

/// 競合バーのキーはエディタにフォーカスがあるときだけ使える（SCR-010）。
pub fn conflict_shortcut(area: Area, event: &KeyEvent, ctx: &CommandContext) -> Option<Command> {
    if area != Area::Editor || event.ctrl || event.shift || !event.alt || event.composing {
        return None;
    }
    let command = match event.vk {
        0x4B => Command::ConflictKeep,
        0x52 => Command::ConflictReload,
        _ => return None,
    };
    command.is_enabled(ctx).then_some(command)
}

/// Win32 の仮想キーコード（windows クレートに依存しないため、使うものだけ持つ）。
pub mod vk {
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    /// Alt（`VK_MENU`）。
    pub const MENU: u16 = 0x12;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    /// PageUp（`VK_PRIOR`）。
    pub const PRIOR: u16 = 0x21;
    /// PageDown（`VK_NEXT`）。
    pub const NEXT: u16 = 0x22;
    pub const DELETE: u16 = 0x2E;
    pub const B: u16 = 0x42;
    pub const D: u16 = 0x44;
    pub const E: u16 = 0x45;
    pub const G: u16 = 0x47;
    pub const H: u16 = 0x48;
    pub const F2: u16 = 0x71;
    pub const F4: u16 = 0x73;
    pub const F5: u16 = 0x74;
    pub const F6: u16 = 0x75;
    pub const F7: u16 = 0x76;
    pub const F10: u16 = 0x79;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5;
    /// JIS 配列の `@`（US 配列では `` ` ``）。
    pub const OEM_3: u16 = 0xC0;
    /// `/`（`VK_OEM_2`）。
    pub const OEM_2: u16 = 0xBF;
    /// `,`（`VK_OEM_COMMA`）。
    pub const OEM_COMMA: u16 = 0xBC;
    /// `[`（`VK_OEM_4`）。
    pub const OEM_4: u16 = 0xDB;
    /// `]`（`VK_OEM_6`）。
    pub const OEM_6: u16 = 0xDD;

    /// 修飾キー単独（Shift・Ctrl・Alt の左右違いを含む）。
    pub const fn is_modifier(v: u16) -> bool {
        matches!(
            v,
            SHIFT | CONTROL | MENU | LSHIFT | RSHIFT | LCONTROL | RCONTROL | LMENU | RMENU
        )
    }

    /// Alt キー単独（`VK_MENU`・左右）。
    pub const fn is_alt(v: u16) -> bool {
        matches!(v, MENU | LMENU | RMENU)
    }
}

/// キーの組み合わせ（修飾は完全一致で比較する）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChord {
    pub vk: u16,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyChord {
    pub const fn new(vk: u16, ctrl: bool, shift: bool, alt: bool) -> Self {
        Self {
            vk,
            ctrl,
            shift,
            alt,
        }
    }

    pub const fn from_event(e: &KeyEvent) -> Self {
        Self::new(e.vk, e.ctrl, e.shift, e.alt)
    }

    /// ショートカットの表示文字列（「Ctrl+Alt+Shift+N」「Shift+Alt+F5」「Ctrl+@」の順・表記）。
    /// 名前を持たないキーは `None`。
    pub fn display(&self) -> Option<String> {
        let key = key_name(self.vk)?;
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
            if self.alt {
                s.push_str("Alt+");
            }
            if self.shift {
                s.push_str("Shift+");
            }
        } else {
            if self.shift {
                s.push_str("Shift+");
            }
            if self.alt {
                s.push_str("Alt+");
            }
        }
        s.push_str(&key);
        Some(s)
    }
}

/// キーの表示名（英数字・F1〜F24・主な特殊キー）。
fn key_name(v: u16) -> Option<String> {
    Some(match v {
        0x30..=0x39 | 0x41..=0x5A => char::from(u8::try_from(v).ok()?).to_string(),
        0x70..=0x87 => format!("F{}", v - 0x6F),
        vk::TAB => "Tab".into(),
        vk::RETURN => "Enter".into(),
        vk::ESCAPE => "Esc".into(),
        vk::SPACE => "Space".into(),
        vk::DELETE => "Delete".into(),
        vk::LEFT => "←".into(),
        vk::UP => "↑".into(),
        vk::RIGHT => "→".into(),
        vk::DOWN => "↓".into(),
        vk::OEM_3 => "@".into(),
        vk::OEM_2 => "/".into(),
        vk::OEM_4 => "[".into(),
        vk::OEM_6 => "]".into(),
        vk::OEM_COMMA => ",".into(),
        vk::PRIOR => "PageUp".into(),
        vk::NEXT => "PageDown".into(),
        _ => return None,
    })
}

/// 束縛の対象領域（M-034 §4.2 の「対象」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Editor,
    Tree,
    Terminal,
    TreeOrTerminal,
    /// エディタとツリー（Ctrl+G の行へ移動：ターミナルではシェルへ渡す）。
    EditorOrTree,
}

impl Scope {
    /// フォーカス中の `area` がこの対象に含まれるか（`Global` は常に含む）。
    const fn covers(self, area: Area) -> bool {
        match self {
            Scope::Global => true,
            Scope::Editor => matches!(area, Area::Editor),
            Scope::Tree => matches!(area, Area::Tree),
            Scope::Terminal => matches!(area, Area::Terminal),
            Scope::TreeOrTerminal => matches!(area, Area::Tree | Area::Terminal),
            Scope::EditorOrTree => matches!(area, Area::Editor | Area::Tree),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    pub chord: KeyChord,
    pub cmd: Command,
    pub scope: Scope,
}

/// `lookup` の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// コマンドを実行する。
    Run(Command),
    /// ビュー（エディタ・ツリー）の入力として処理する。
    PassToView,
    /// ターミナルのシェルへ送る（送信は単位 #12）。
    PassToShell,
}

const fn b(v: u16, ctrl: bool, shift: bool, alt: bool, cmd: Command, scope: Scope) -> KeyBinding {
    KeyBinding {
        chord: KeyChord::new(v, ctrl, shift, alt),
        cmd,
        scope,
    }
}

/// キー対応表（M-034 §4.2、contracts/keymap.md §1）。同じコマンドに複数あるときは先頭を表示に使う。
pub static BINDINGS: [KeyBinding; 53] = [
    // 全体
    b(0x4E, true, false, false, Command::FileNew, Scope::Global),
    b(0x4F, true, false, false, Command::FileOpen, Scope::Global),
    b(
        0x50,
        true,
        false,
        false,
        Command::FileQuickOpen,
        Scope::Global,
    ),
    b(0x53, true, false, false, Command::FileSave, Scope::Global),
    b(0x53, true, true, false, Command::FileSaveAs, Scope::Global),
    b(0x57, true, false, false, Command::TabClose, Scope::Global),
    b(vk::TAB, true, false, false, Command::TabNext, Scope::Global),
    b(vk::TAB, true, true, false, Command::TabPrev, Scope::Global),
    b(0x46, true, false, false, Command::EditFind, Scope::Global),
    b(
        0x48,
        true,
        false,
        false,
        Command::EditReplace,
        Scope::Global,
    ),
    b(
        vk::OEM_3,
        true,
        false,
        false,
        Command::ViewToggleTerminal,
        Scope::Global,
    ),
    // Ctrl+@ の代替（101 配列＋日本語 IME では Ctrl+@ が IME に奪われて届かない：M-034 §4.2、PO 判断 2026-11-28）。
    // VS Code と同じ Ctrl+J。表示は先頭の Ctrl+@ を使う。ターミナルでも IDE が処理する（019 R-09）。
    b(
        0x4A,
        true,
        false,
        false,
        Command::ViewToggleTerminal,
        Scope::Global,
    ),
    // 新しいターミナル（019 R-09：旧 Ctrl+Shift+@ の開閉は Ctrl+J に移した）。
    b(
        vk::OEM_3,
        true,
        true,
        false,
        Command::TerminalNew,
        Scope::Global,
    ),
    // 新しいターミナルウィンドウ（020）。ターミナルでも IDE が処理する。
    b(
        vk::OEM_3,
        true,
        true,
        true,
        Command::TerminalNewWindow,
        Scope::Global,
    ),
    // VS Code 互換：閉じたタブを開き直す・タブの前後・設定（017）。
    b(
        0x54,
        true,
        true,
        false,
        Command::TabReopenClosed,
        Scope::Global,
    ),
    b(
        vk::PRIOR,
        true,
        false,
        false,
        Command::TabPrev,
        Scope::Global,
    ),
    b(
        vk::NEXT,
        true,
        false,
        false,
        Command::TabNext,
        Scope::Global,
    ),
    b(
        vk::OEM_COMMA,
        true,
        false,
        false,
        Command::AppSettings,
        Scope::Global,
    ),
    b(
        0x42,
        true,
        false,
        false,
        Command::ViewToggleTree,
        Scope::Global,
    ),
    b(
        vk::F6,
        false,
        false,
        false,
        Command::ViewFocusNext,
        Scope::Global,
    ),
    b(
        vk::F6,
        false,
        true,
        false,
        Command::ViewFocusPrev,
        Scope::Global,
    ),
    b(vk::F4, false, false, true, Command::AppExit, Scope::Global),
    // エディタ
    b(0x5A, true, false, false, Command::EditUndo, Scope::Editor),
    b(0x59, true, false, false, Command::EditRedo, Scope::Editor),
    b(0x5A, true, true, false, Command::EditRedo, Scope::Editor),
    b(0x58, true, false, false, Command::EditCut, Scope::Editor),
    b(0x43, true, false, false, Command::EditCopy, Scope::Editor),
    b(0x56, true, false, false, Command::EditPaste, Scope::Editor),
    b(
        0x41,
        true,
        false,
        false,
        Command::EditSelectAll,
        Scope::Editor,
    ),
    b(
        0x47,
        true,
        false,
        false,
        Command::EditGotoLine,
        Scope::EditorOrTree,
    ),
    b(
        vk::OEM_2,
        true,
        false,
        false,
        Command::EditToggleComment,
        Scope::Editor,
    ),
    b(
        vk::UP,
        true,
        false,
        false,
        Command::ViewScrollLine(-1),
        Scope::Editor,
    ),
    b(
        vk::DOWN,
        true,
        false,
        false,
        Command::ViewScrollLine(1),
        Scope::Editor,
    ),
    // ターミナル
    b(
        0x43,
        true,
        true,
        false,
        Command::TerminalCopy,
        Scope::Terminal,
    ),
    b(
        0x56,
        true,
        true,
        false,
        Command::TerminalPaste,
        Scope::Terminal,
    ),
    // 前後のターミナル（019 R-09）。ターミナル以外の Ctrl+PageUp／PageDown はエディタのタブ（全体）のまま。
    // 1 つだけのときは無効なコマンドなので何も起きず、シェルにも渡らない。
    b(
        vk::PRIOR,
        true,
        false,
        false,
        Command::TerminalPrev,
        Scope::Terminal,
    ),
    b(
        vk::NEXT,
        true,
        false,
        false,
        Command::TerminalNext,
        Scope::Terminal,
    ),
    // ツリー・ターミナル（Ctrl+Shift+←→ はエディタでは単語選択なので束縛しない）
    b(
        vk::LEFT,
        true,
        true,
        false,
        Command::ViewResizePanel(-16),
        Scope::TreeOrTerminal,
    ),
    b(
        vk::RIGHT,
        true,
        true,
        false,
        Command::ViewResizePanel(16),
        Scope::TreeOrTerminal,
    ),
    // ツリー
    b(
        vk::F2,
        false,
        false,
        false,
        Command::TreeRename,
        Scope::Tree,
    ),
    b(
        vk::DELETE,
        false,
        false,
        false,
        Command::TreeDelete,
        Scope::Tree,
    ),
    b(0x4E, true, false, true, Command::TreeNewFile, Scope::Tree),
    b(0x4E, true, true, true, Command::TreeNewFolder, Scope::Tree),
    // Git（021・022）：エディタとツリーで差分表示・変更箇所／コンフリクト移動。ターミナル・専用ウィンドウではシェルへ渡す
    b(
        vk::D,
        true,
        true,
        false,
        Command::GitShowDiff,
        Scope::EditorOrTree,
    ),
    b(
        vk::F5,
        false,
        false,
        true,
        Command::GitNextChange,
        Scope::EditorOrTree,
    ),
    b(
        vk::F5,
        false,
        true,
        true,
        Command::GitPrevChange,
        Scope::EditorOrTree,
    ),
    b(
        vk::F7,
        false,
        false,
        true,
        Command::GitNextConflict,
        Scope::EditorOrTree,
    ),
    b(
        vk::F7,
        false,
        true,
        true,
        Command::GitPrevConflict,
        Scope::EditorOrTree,
    ),
    // Git ソース管理パネル・ブランチ切替（023）：ターミナル・専用ウィンドウではシェルへ渡す
    b(
        vk::G,
        true,
        true,
        false,
        Command::ViewSourceControl,
        Scope::EditorOrTree,
    ),
    b(
        vk::E,
        true,
        true,
        false,
        Command::ViewExplorer,
        Scope::EditorOrTree,
    ),
    b(
        vk::B,
        true,
        true,
        false,
        Command::GitSwitchBranch,
        Scope::EditorOrTree,
    ),
    // Git ファイル履歴・Blame（024）：ターミナル・専用ウィンドウではシェルへ渡す
    b(
        vk::H,
        true,
        false,
        true,
        Command::GitFileHistory,
        Scope::EditorOrTree,
    ),
    b(
        vk::B,
        true,
        false,
        true,
        Command::GitBlame,
        Scope::EditorOrTree,
    ),
];

/// ターミナルにフォーカスがあっても IDE が処理する「全体」の束縛（M-034 §4.3）。
/// これ以外の「全体」の束縛はシェルへの入力として渡す（S-07）。
const fn terminal_keeps(cmd: Command) -> bool {
    matches!(
        cmd,
        Command::ViewToggleTerminal
            | Command::TerminalNew
            | Command::TerminalNewWindow
            | Command::TabNext
            | Command::TabPrev
            | Command::ViewFocusNext
            | Command::ViewFocusPrev
            | Command::AppExit
            | Command::TabReopenClosed
            | Command::AppSettings
    )
}

/// 2 段階のキー（Ctrl+K → 第 2 キー）の第 2 キーの表（017 R-03）。今は Ctrl+K Ctrl+O だけ。
pub static CHORD2: [(KeyChord, Command); 1] = [(
    KeyChord::new(0x4F, true, false, false),
    Command::FileOpenFolder,
)];

/// 2 段階のキーの 1 つ目（Ctrl+K）。
pub const CHORD_LEAD: KeyChord = KeyChord::new(0x4B, true, false, false);

/// 第 2 キー `chord` に束縛されたコマンド。
pub fn chord2_lookup(chord: KeyChord) -> Option<Command> {
    CHORD2
        .iter()
        .find(|(c, _)| *c == chord)
        .map(|(_, cmd)| *cmd)
}

/// `area` で `chord` に束縛されたコマンド（領域専用 → 全体の順に探す）。
fn find(area: Area, chord: KeyChord) -> Option<Command> {
    let in_terminal = area == Area::Terminal;
    let specific = BINDINGS
        .iter()
        .find(|k| k.chord == chord && k.scope != Scope::Global && k.scope.covers(area));
    if let Some(k) = specific {
        return Some(k.cmd);
    }
    BINDINGS
        .iter()
        .find(|k| {
            k.chord == chord && k.scope == Scope::Global && (!in_terminal || terminal_keeps(k.cmd))
        })
        .map(|k| k.cmd)
}

/// キーからコマンドへ（data-model §6 の判定順）。割り当てなしの表引きのみ。
///
/// 1. IME 変換中 → `PassToView`。
/// 2. 領域専用の束縛 → 全体の束縛。ターミナルでは IDE が処理するキー（§4.3）だけ。
/// 3. 一致なし → ターミナルなら `PassToShell`、それ以外は `PassToView`。
pub fn lookup(area: Area, chord: KeyChord, composing: bool) -> KeyAction {
    if composing {
        return KeyAction::PassToView;
    }
    match find(area, chord) {
        Some(cmd) => KeyAction::Run(cmd),
        None if area == Area::Terminal => KeyAction::PassToShell,
        None => KeyAction::PassToView,
    }
}

/// ターミナル専用のウィンドウの表（020 R-05）。ここに無いキーはシェルへ渡す
/// （IDE に束縛を足しても漏れない：FR-007）。Alt+F4・Alt・F10・Alt+T は表より前に `Shell` が処理する。
pub static TERM_WINDOW_BINDINGS: [(KeyChord, Command); 8] = [
    (
        KeyChord::new(vk::OEM_3, true, true, false),
        Command::TerminalNew,
    ),
    (
        KeyChord::new(vk::OEM_3, true, true, true),
        Command::TerminalNewWindow,
    ),
    (
        KeyChord::new(vk::NEXT, true, false, false),
        Command::TerminalNext,
    ),
    (
        KeyChord::new(vk::TAB, true, false, false),
        Command::TerminalNext,
    ),
    (
        KeyChord::new(vk::PRIOR, true, false, false),
        Command::TerminalPrev,
    ),
    (
        KeyChord::new(vk::TAB, true, true, false),
        Command::TerminalPrev,
    ),
    (
        KeyChord::new(0x43, true, true, false),
        Command::TerminalCopy,
    ),
    (
        KeyChord::new(0x56, true, true, false),
        Command::TerminalPaste,
    ),
];

/// ターミナル専用のウィンドウでのキーからコマンドへ。`TERM_WINDOW_BINDINGS` だけを引く。
/// 変換中は `PassToView`、表に無ければ `PassToShell`。
pub fn term_window_lookup(chord: KeyChord, composing: bool) -> KeyAction {
    if composing {
        return KeyAction::PassToView;
    }
    match TERM_WINDOW_BINDINGS.iter().find(|(c, _)| *c == chord) {
        Some((_, cmd)) => KeyAction::Run(*cmd),
        None => KeyAction::PassToShell,
    }
}

/// コマンドのショートカット表示（`BINDINGS` の先頭の束縛。無ければ `None`）。
pub fn shortcut_text(cmd: Command) -> Option<String> {
    if CHORD2.iter().any(|(_, c)| *c == cmd) {
        return Some("Ctrl+K Ctrl+O".to_string());
    }
    BINDINGS
        .iter()
        .find(|k| k.cmd == cmd)
        .and_then(|k| k.chord.display())
}

// ---- メニュー定義（00_Screen_Common §3.7、contracts/keymap.md §3） ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    /// `label` はアクセスキー付き（「新規作成(N)」）。`shortcut` は `BINDINGS` と一致する表示文字列。
    Item {
        label: &'static str,
        access: char,
        shortcut: Option<&'static str>,
        cmd: Command,
    },
    Separator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuDef {
    pub title: &'static str,
    pub access: char,
    pub items: &'static [MenuItem],
}

impl MenuDef {
    /// ポップアップの項目 id（コマンド項目の通し番号、1 始まり）からコマンドを引く。
    pub fn command_for_id(&self, id: u32) -> Option<Command> {
        let n = usize::try_from(id).ok()?.checked_sub(1)?;
        self.items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Item { cmd, .. } => Some(*cmd),
                MenuItem::Separator => None,
            })
            .nth(n)
    }
}

const fn it(
    label: &'static str,
    access: char,
    shortcut: Option<&'static str>,
    cmd: Command,
) -> MenuItem {
    MenuItem::Item {
        label,
        access,
        shortcut,
        cmd,
    }
}

const SEP: MenuItem = MenuItem::Separator;

static FILE_ITEMS: [MenuItem; 13] = [
    it("新規作成(N)", 'N', Some("Ctrl+N"), Command::FileNew),
    it("ファイルを開く(O)…", 'O', Some("Ctrl+O"), Command::FileOpen),
    it(
        "フォルダを開く(F)…",
        'F',
        Some("Ctrl+K Ctrl+O"),
        Command::FileOpenFolder,
    ),
    it(
        "ファイル名で開く(P)…",
        'P',
        Some("Ctrl+P"),
        Command::FileQuickOpen,
    ),
    SEP,
    it("保存(S)", 'S', Some("Ctrl+S"), Command::FileSave),
    it(
        "名前を付けて保存(A)…",
        'A',
        Some("Ctrl+Shift+S"),
        Command::FileSaveAs,
    ),
    it("タブを閉じる(C)", 'C', Some("Ctrl+W"), Command::TabClose),
    it(
        "閉じたタブを開き直す(R)",
        'R',
        Some("Ctrl+Shift+T"),
        Command::TabReopenClosed,
    ),
    SEP,
    it("設定(T)…", 'T', Some("Ctrl+,"), Command::AppSettings),
    SEP,
    it("終了(X)", 'X', Some("Alt+F4"), Command::AppExit),
];

static EDIT_ITEMS: [MenuItem; 13] = [
    it("元に戻す(U)", 'U', Some("Ctrl+Z"), Command::EditUndo),
    it("やり直し(R)", 'R', Some("Ctrl+Y"), Command::EditRedo),
    SEP,
    it("切り取り(T)", 'T', Some("Ctrl+X"), Command::EditCut),
    it("コピー(C)", 'C', Some("Ctrl+C"), Command::EditCopy),
    it("貼り付け(P)", 'P', Some("Ctrl+V"), Command::EditPaste),
    it("すべて選択(A)", 'A', Some("Ctrl+A"), Command::EditSelectAll),
    SEP,
    it("検索(F)", 'F', Some("Ctrl+F"), Command::EditFind),
    it("置換(H)", 'H', Some("Ctrl+H"), Command::EditReplace),
    SEP,
    it("行へ移動(G)…", 'G', Some("Ctrl+G"), Command::EditGotoLine),
    it(
        "行コメントの切り替え(M)",
        'M',
        Some("Ctrl+/"),
        Command::EditToggleComment,
    ),
];

static WORKSPACE_ITEMS: [MenuItem; 4] = [
    it(
        "新しいファイル(N)…",
        'N',
        Some("Ctrl+Alt+N"),
        Command::TreeNewFile,
    ),
    it(
        "新しいフォルダ(D)…",
        'D',
        Some("Ctrl+Alt+Shift+N"),
        Command::TreeNewFolder,
    ),
    it("名前の変更(R)", 'R', Some("F2"), Command::TreeRename),
    it("削除(L)", 'L', Some("Delete"), Command::TreeDelete),
];

static VIEW_ITEMS: [MenuItem; 9] = [
    it(
        "ファイルツリー(T)",
        'T',
        Some("Ctrl+B"),
        Command::ViewToggleTree,
    ),
    it(
        "ソース管理(G)",
        'G',
        Some("Ctrl+Shift+G"),
        Command::ViewSourceControl,
    ),
    it(
        "ターミナル(M)",
        'M',
        Some("Ctrl+@"),
        Command::ViewToggleTerminal,
    ),
    SEP,
    it("次のタブ(N)", 'N', Some("Ctrl+Tab"), Command::TabNext),
    it("前のタブ(P)", 'P', Some("Ctrl+Shift+Tab"), Command::TabPrev),
    SEP,
    it("次の領域へ(F)", 'F', Some("F6"), Command::ViewFocusNext),
    it(
        "前の領域へ(B)",
        'B',
        Some("Shift+F6"),
        Command::ViewFocusPrev,
    ),
];

static TERMINAL_ITEMS: [MenuItem; 6] = [
    it(
        "新しいターミナル(N)",
        'N',
        Some("Ctrl+Shift+@"),
        Command::TerminalNew,
    ),
    it(
        "新しいターミナルウィンドウ(W)",
        'W',
        Some("Ctrl+Alt+Shift+@"),
        Command::TerminalNewWindow,
    ),
    it("ターミナルを閉じる(C)", 'C', None, Command::TerminalClose),
    SEP,
    it(
        "コピー(Y)",
        'Y',
        Some("Ctrl+Shift+C"),
        Command::TerminalCopy,
    ),
    it(
        "貼り付け(P)",
        'P',
        Some("Ctrl+Shift+V"),
        Command::TerminalPaste,
    ),
];

static GIT_ITEMS: [MenuItem; 28] = [
    it(
        "ソース管理を表示(S)",
        'S',
        Some("Ctrl+Shift+G"),
        Command::ViewSourceControl,
    ),
    it(
        "ブランチの切替／作成(B)...",
        'B',
        Some("Ctrl+Shift+B"),
        Command::GitSwitchBranch,
    ),
    it("状態の更新(R)", 'R', None, Command::GitRefresh),
    SEP,
    it("フェッチ(F)", 'F', None, Command::GitFetch),
    it("プル(I)", 'I', None, Command::GitPull),
    it("プッシュ(O)", 'O', None, Command::GitPush),
    SEP,
    it(
        "このファイルをステージ(A)",
        'A',
        None,
        Command::GitStageFile,
    ),
    it(
        "このファイルをアンステージ(U)",
        'U',
        None,
        Command::GitUnstageFile,
    ),
    it("すべての変更をステージ(E)", 'E', None, Command::GitStageAll),
    it(
        "すべての変更をアンステージ(L)",
        'L',
        None,
        Command::GitUnstageAll,
    ),
    it("コミット(M)...", 'M', None, Command::GitCommit),
    it("Stash の保存／一覧(T)...", 'T', None, Command::GitStash),
    SEP,
    it(
        "差分を表示(D)",
        'D',
        Some("Ctrl+Shift+D"),
        Command::GitShowDiff,
    ),
    it(
        "このファイルの履歴を表示(H)",
        'H',
        Some("Ctrl+Alt+H"),
        Command::GitFileHistory,
    ),
    it(
        "このファイルの Blame を表示(W)",
        'W',
        Some("Ctrl+Alt+B"),
        Command::GitBlame,
    ),
    it(
        "次の変更箇所へ移動(N)",
        'N',
        Some("Alt+F5"),
        Command::GitNextChange,
    ),
    it(
        "前の変更箇所へ移動(P)",
        'P',
        Some("Shift+Alt+F5"),
        Command::GitPrevChange,
    ),
    SEP,
    it(
        "次のコンフリクトへ移動(C)",
        'C',
        Some("Alt+F7"),
        Command::GitNextConflict,
    ),
    it(
        "前のコンフリクトへ移動(V)",
        'V',
        Some("Shift+Alt+F7"),
        Command::GitPrevConflict,
    ),
    it("現在の変更を採用(1)", '1', None, Command::GitAcceptCurrent),
    it(
        "取り込む変更を採用(2)",
        '2',
        None,
        Command::GitAcceptIncoming,
    ),
    it("両方の変更を採用(3)", '3', None, Command::GitAcceptBoth),
    SEP,
    it(
        "このファイルの変更を破棄(X)...",
        'X',
        None,
        Command::GitDiscardFile,
    ),
];

/// ターミナル専用のウィンドウの［ターミナル］（020 §2）。
static TERM_WINDOW_ITEMS: [MenuItem; 7] = [
    it(
        "新しいターミナル(N)",
        'N',
        Some("Ctrl+Shift+@"),
        Command::TerminalNew,
    ),
    it(
        "新しいターミナルウィンドウ(W)",
        'W',
        Some("Ctrl+Alt+Shift+@"),
        Command::TerminalNewWindow,
    ),
    it("ターミナルを閉じる(C)", 'C', None, Command::TerminalClose),
    it(
        "ウィンドウを閉じる(X)",
        'X',
        Some("Alt+F4"),
        Command::AppExit,
    ),
    SEP,
    it(
        "コピー(Y)",
        'Y',
        Some("Ctrl+Shift+C"),
        Command::TerminalCopy,
    ),
    it(
        "貼り付け(P)",
        'P',
        Some("Ctrl+Shift+V"),
        Command::TerminalPaste,
    ),
];

const fn menu(i: usize, items: &'static [MenuItem]) -> MenuDef {
    MenuDef {
        title: messages::MENU_TITLES[i],
        access: messages::MENU_ACCESS[i],
        items,
    }
}

/// 6 つのメニュー（メニューバーの見出しと同じ並び）。
pub static MENUS: [MenuDef; 6] = [
    menu(0, &FILE_ITEMS),
    menu(1, &EDIT_ITEMS),
    menu(2, &WORKSPACE_ITEMS),
    menu(3, &VIEW_ITEMS),
    menu(4, &TERMINAL_ITEMS),
    menu(5, &GIT_ITEMS),
];

/// ターミナル専用のウィンドウのメニュー（［ターミナル(T)］だけ）。
pub static TERM_WINDOW_MENUS: [MenuDef; 1] = [menu(4, &TERM_WINDOW_ITEMS)];

/// `Alt+<英字>` のアクセスキー（英大文字の仮想キー）に対応するメニュー番号（`menus` の中の位置）。
pub fn menu_for_access_vk(menus: &[MenuDef], v: u16) -> Option<usize> {
    menus.iter().position(|m| u16::from(m.access as u8) == v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::CommandContext;

    /// 単位 #7（FK24）：［編集］の検索・置換はタブがあるときだけ有効。
    #[test]
    fn fk24_edit_menu_find_and_replace_follow_has_tabs() {
        let with_tabs = CommandContext::for_this_unit();
        let no_tabs = CommandContext {
            has_tabs: false,
            tab_count: 0,
            ..with_tabs
        };
        let mut seen = 0;
        for it in MENUS[1].items {
            if let MenuItem::Item { cmd, .. } = it
                && matches!(cmd, Command::EditFind | Command::EditReplace)
            {
                assert!(cmd.is_enabled(&with_tabs), "{}", cmd.name());
                assert!(!cmd.is_enabled(&no_tabs), "{}", cmd.name());
                seen += 1;
            }
        }
        assert_eq!(seen, 2);
    }

    #[test]
    fn git_shortcuts_map_in_editor_and_tree_and_pass_to_shell_in_terminal() {
        let cases = [
            (
                KeyChord::new(vk::D, true, true, false),
                "Ctrl+Shift+D",
                Command::GitShowDiff,
            ),
            (
                KeyChord::new(vk::F5, false, false, true),
                "Alt+F5",
                Command::GitNextChange,
            ),
            (
                KeyChord::new(vk::F5, false, true, true),
                "Shift+Alt+F5",
                Command::GitPrevChange,
            ),
            (
                KeyChord::new(vk::F7, false, false, true),
                "Alt+F7",
                Command::GitNextConflict,
            ),
            (
                KeyChord::new(vk::F7, false, true, true),
                "Shift+Alt+F7",
                Command::GitPrevConflict,
            ),
            (
                KeyChord::new(vk::G, true, true, false),
                "Ctrl+Shift+G",
                Command::ViewSourceControl,
            ),
            (
                KeyChord::new(vk::E, true, true, false),
                "Ctrl+Shift+E",
                Command::ViewExplorer,
            ),
            (
                KeyChord::new(vk::B, true, true, false),
                "Ctrl+Shift+B",
                Command::GitSwitchBranch,
            ),
            (
                KeyChord::new(vk::H, true, false, true),
                "Ctrl+Alt+H",
                Command::GitFileHistory,
            ),
            (
                KeyChord::new(vk::B, true, false, true),
                "Ctrl+Alt+B",
                Command::GitBlame,
            ),
        ];
        for (chord, text, cmd) in cases {
            assert_eq!(chord.display().as_deref(), Some(text));
            assert_eq!(shortcut_text(cmd).as_deref(), Some(text));
            for area in [Area::Editor, Area::Tree] {
                assert_eq!(lookup(area, chord, false), KeyAction::Run(cmd));
                assert_eq!(lookup(area, chord, true), KeyAction::PassToView);
            }
            // ターミナル領域と専用ウィンドウではシェルへ渡す（FR-016）
            assert_eq!(lookup(Area::Terminal, chord, false), KeyAction::PassToShell);
            assert_eq!(term_window_lookup(chord, false), KeyAction::PassToShell);
        }
        for cmd in [
            Command::GitRefresh,
            Command::GitFetch,
            Command::GitPull,
            Command::GitPush,
            Command::GitStash,
            Command::GitStageFile,
            Command::GitUnstageFile,
            Command::GitStageAll,
            Command::GitUnstageAll,
            Command::GitCommit,
            Command::GitAcceptCurrent,
            Command::GitAcceptIncoming,
            Command::GitAcceptBoth,
            Command::GitDiscardFile,
        ] {
            assert_eq!(shortcut_text(cmd), None, "{}", cmd.name());
        }
        // Alt+F5 / Alt+F7 はメニューのアクセスキーと衝突しない
        assert_eq!(menu_for_access_vk(&MENUS, vk::F5), None);
        assert_eq!(menu_for_access_vk(&MENUS, vk::F7), None);
    }

    #[test]
    fn git_menu_is_sixth_in_main_and_absent_in_term_window() {
        assert_eq!(MENUS.len(), 6);
        assert_eq!(MENUS[5].title, "Git");
        assert_eq!(MENUS[5].access, 'G');
        assert_eq!(MENUS[5].items.len(), 28);
        assert_eq!(menu_for_access_vk(&MENUS, 0x47), Some(5));
        let want = [
            Command::ViewSourceControl,
            Command::GitSwitchBranch,
            Command::GitRefresh,
            Command::GitFetch,
            Command::GitPull,
            Command::GitPush,
            Command::GitStageFile,
            Command::GitUnstageFile,
            Command::GitStageAll,
            Command::GitUnstageAll,
            Command::GitCommit,
            Command::GitStash,
            Command::GitShowDiff,
            Command::GitFileHistory,
            Command::GitBlame,
            Command::GitNextChange,
            Command::GitPrevChange,
            Command::GitNextConflict,
            Command::GitPrevConflict,
            Command::GitAcceptCurrent,
            Command::GitAcceptIncoming,
            Command::GitAcceptBoth,
            Command::GitDiscardFile,
        ];
        for (i, cmd) in want.iter().enumerate() {
            assert_eq!(MENUS[5].command_for_id((i + 1) as u32), Some(*cmd));
        }
        assert_eq!(MENUS[5].command_for_id(24), None);
        // 専用ウィンドウでは Alt+G を奪わない
        assert_eq!(TERM_WINDOW_MENUS.len(), 1);
        assert_eq!(menu_for_access_vk(&TERM_WINDOW_MENUS, 0x47), None);
        assert_eq!(
            term_window_lookup(KeyChord::new(0x47, false, false, true), false),
            KeyAction::PassToShell
        );
    }
}
