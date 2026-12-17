#![forbid(unsafe_code)]
//! ulide-ui：画面の状態とロジック（M-029・M-034・M-035）。

pub mod command;
pub mod editor_view;
pub mod keymap;
pub mod messages;
pub mod overlays;
pub mod shell;
pub mod source_control_view;
pub mod terminal_view;
pub mod theme;
pub mod tree_view;

pub use command::{Command, CommandContext, TreeSel};
pub use editor_view::EditorView;
pub use keymap::{
    BINDINGS, KeyAction, KeyBinding, KeyChord, MENUS, MenuDef, MenuItem, Scope, lookup,
    shortcut_text,
};
pub use overlays::{
    FIND_TIMER, FindHighlights, OWNER_FIND_QUERY, OWNER_FIND_REPLACE,
    find_bar::{FindAction, FindBar, FindInit, FindItem, FindMode, FindOutcome},
    goto_line::{GotoAction, GotoLine},
    quick_open::{QoRefresh, QuickOpen, QuickOpenAction},
    text_input::{TextInput, TextInputResult},
};
pub use shell::{
    Area, InputResult, Layout, MenuBarState, MouseResult, NOTICE_MS, NOTICE_TIMER, Notice,
    PanelState, PopupOwner, Shell, Splitter, SplitterDrag, StatusDoc, StatusGit, TabBarProbe,
    TabItem,
};
pub use source_control_view::{ScAction, ScEmptyState, ScFocus, SourceControlView};
pub use terminal_view::{SelSpan, TERMINAL_FRAME_TIMER, TermSnapshot, TerminalView};
pub use theme::{DARK, LIGHT, Theme, ThemeSetting, resolve_theme};
pub use tree_view::{EditTarget, TreeAction, TreeInput, TreeView};
