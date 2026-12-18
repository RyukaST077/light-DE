//! コマンド（M-034 §5、data-model §5）。

/// ツリーの選択状態（M-034 §4.5）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeSel {
    /// ワークスペース未選択、またはツリーで何も選択していない。
    None,
    /// ルートを選択中（名前の変更・削除は無効）。
    Root,
    /// ルート以外の項目を選択中。
    Item,
}

/// `is_enabled` の入力（A-018：app の AppState を ui から参照しないための写し）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandContext {
    pub has_tabs: bool,
    pub active_read_only: bool,
    pub workspace_open: bool,
    pub tree_selection: TreeSel,
    /// ターミナルのセッションがある（Running または Exited：単位 #12）。［閉じる］［コピー］の有効条件。
    pub terminal_running: bool,
    /// ターミナルのシェルが終了済み（Exited）。［貼り付け］を無効にする（TF29）。
    pub terminal_exited: bool,
    /// 開いているターミナルの数（`TerminalNext`／`TerminalPrev` は 2 個以上で有効：019）。
    pub terminal_count: usize,
    /// 開いているタブの数（`TabNext`／`TabPrev` はタブ 2 個以上で有効：単位 #4）。
    pub tab_count: usize,
    /// ツリーの操作中（名前入力・確認・実行中）。作成・名前変更・削除を無効にする（単位 #9：A-001、R-11）。
    pub tree_busy: bool,
    /// ツリーの選択がファイル（`TreeOpen` 用：単位 #9、data-model §3.2）。
    pub tree_selection_is_file: bool,
    pub active_conflict: bool,
    pub conflict_busy: bool,
    /// アクティブタブが仮想差分タブ（022）。保存・名前を付けて保存を無効にする。
    pub active_is_diff: bool,
}

/// 単位 #9 のツリーの操作（作成・名前変更・削除・開く・パスのコピー）が app に配線済みか。
/// T025 で配線済み（A-032）。`false` に戻すとメニュー・キーから届かず、単位 #8 の動作になる。
pub const TREE_OPS_WIRED: bool = true;

impl CommandContext {
    /// この単位の状態：タブ「無題-1」が 1 つ、ワークスペースもターミナルも無い。
    pub const fn for_this_unit() -> Self {
        Self {
            has_tabs: true,
            active_read_only: false,
            workspace_open: false,
            tree_selection: TreeSel::None,
            terminal_running: false,
            terminal_exited: false,
            terminal_count: 0,
            tab_count: 1,
            tree_busy: false,
            tree_selection_is_file: false,
            active_conflict: false,
            conflict_busy: false,
            active_is_diff: false,
        }
    }
}

impl Default for CommandContext {
    fn default() -> Self {
        Self::for_this_unit()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    FileNew,
    FileOpen,
    FileOpenFolder,
    FileQuickOpen,
    FileSave,
    FileSaveAs,
    TabClose,
    TabNext,
    TabPrev,
    /// タブ ID（`TabId` の値）を指定する版（タブのクリック・右クリックメニュー用：単位 #4）。
    TabActivate(u32),
    TabCloseId(u32),
    TabSaveId(u32),
    TabSaveAsId(u32),
    /// パスをコピー（中身は単位 #5）。
    TabCopyPath(u32),
    AppExit,
    AppSettings,
    EditUndo,
    EditRedo,
    EditCut,
    EditCopy,
    EditPaste,
    EditSelectAll,
    EditFind,
    EditReplace,
    /// 行へ移動（Ctrl+G：017）。
    EditGotoLine,
    /// 行コメントの切り替え（Ctrl+/：017）。
    EditToggleComment,
    /// 閉じたタブを開き直す（Ctrl+Shift+T：017）。
    TabReopenClosed,
    /// エディタを引数の行数だけスクロール（Ctrl+↑／↓：-1／1。017）。
    ViewScrollLine(i8),
    ConflictKeep,
    ConflictReload,
    ViewToggleTree,
    /// ソース管理パネルを表示・フォーカスする（Ctrl+Shift+G：023）。
    ViewSourceControl,
    /// ファイルツリーを表示・フォーカスする（Ctrl+Shift+E：023）。
    ViewExplorer,
    ViewToggleTerminal,
    ViewFocusNext,
    ViewFocusPrev,
    /// 引数は DIP（→ +16、← −16：A-010）。
    ViewResizePanel(i16),
    TreeNewFile,
    TreeNewFolder,
    TreeRename,
    TreeDelete,
    /// ツリーの選択中のファイルを開く（ツリーのポップアップ：単位 #9、R-10）。
    TreeOpen,
    /// ツリーの選択中の項目のフルパスをコピー（単位 #9、R-10）。
    TreeCopyPath,
    /// ターミナルを新しく開く（旧 `TerminalOpen`：019）。
    TerminalNew,
    /// ターミナルだけの新しいウィンドウを開く（020）。
    TerminalNewWindow,
    TerminalClose,
    /// ターミナル ID を指定する版（タブのクリック・×・中クリック用：019）。
    TerminalActivate(u32),
    TerminalCloseId(u32),
    TerminalNext,
    TerminalPrev,
    TerminalCopy,
    TerminalPaste,
    /// Git の状態を手動で更新する（021）。
    GitRefresh,
    /// 次の変更箇所（差分ハンク）へ移動する（Alt+F5：021）。
    GitNextChange,
    /// 前の変更箇所（差分ハンク）へ移動する（Shift+Alt+F5：021）。
    GitPrevChange,
    /// アクティブファイルの HEAD との差分を仮想差分タブで表示する（Ctrl+Shift+D：022）。
    GitShowDiff,
    /// 次のコンフリクト箇所へ移動する（Alt+F7：022）。
    GitNextConflict,
    /// 前のコンフリクト箇所へ移動する（Shift+Alt+F7：022）。
    GitPrevConflict,
    /// カーソル位置のコンフリクトで現在の変更を採用する（022）。
    GitAcceptCurrent,
    /// カーソル位置のコンフリクトで取り込む変更を採用する（022）。
    GitAcceptIncoming,
    /// カーソル位置のコンフリクトで両方の変更を採用する（022）。
    GitAcceptBoth,
    /// アクティブファイルの変更を破棄して HEAD に戻す（022）。
    GitDiscardFile,
    /// アクティブファイルをステージする（023）。
    GitStageFile,
    /// アクティブファイルをアンステージする（023）。
    GitUnstageFile,
    /// すべての変更をステージする（023）。
    GitStageAll,
    /// すべての変更をアンステージする（023）。
    GitUnstageAll,
    /// ソース管理パネルを開いてコミット入力欄へフォーカスする（023）。
    GitCommit,
    /// ローカルブランチの切替／作成オーバーレイを開く（Ctrl+Shift+B：023）。
    GitSwitchBranch,
    /// リモートからフェッチする（024）。
    GitFetch,
    /// リモートから早送りプルする（024）。
    GitPull,
    /// リモートへプッシュする（024）。
    GitPush,
    /// Stash の保存／一覧オーバーレイを開く（024）。
    GitStash,
    /// アクティブファイルのコミット履歴を表示する（Ctrl+Alt+H：024）。
    GitFileHistory,
    /// アクティブファイルの Blame を表示する（Ctrl+Alt+B：024）。
    GitBlame,
}

impl Command {
    /// 全列挙子（`ViewResizePanel`・`Tab*Id` は引数 0 の代表）。表駆動テスト・メニュー定義用。
    pub const ALL: [Command; 74] = [
        Command::FileNew,
        Command::FileOpen,
        Command::FileOpenFolder,
        Command::FileQuickOpen,
        Command::FileSave,
        Command::FileSaveAs,
        Command::TabClose,
        Command::TabNext,
        Command::TabPrev,
        Command::TabActivate(0),
        Command::TabCloseId(0),
        Command::TabSaveId(0),
        Command::TabSaveAsId(0),
        Command::TabCopyPath(0),
        Command::AppExit,
        Command::AppSettings,
        Command::EditUndo,
        Command::EditRedo,
        Command::EditCut,
        Command::EditCopy,
        Command::EditPaste,
        Command::EditSelectAll,
        Command::EditFind,
        Command::EditReplace,
        Command::EditGotoLine,
        Command::EditToggleComment,
        Command::TabReopenClosed,
        Command::ViewScrollLine(0),
        Command::ConflictKeep,
        Command::ConflictReload,
        Command::ViewToggleTree,
        Command::ViewSourceControl,
        Command::ViewExplorer,
        Command::ViewToggleTerminal,
        Command::ViewFocusNext,
        Command::ViewFocusPrev,
        Command::ViewResizePanel(0),
        Command::TreeNewFile,
        Command::TreeNewFolder,
        Command::TreeRename,
        Command::TreeDelete,
        Command::TreeOpen,
        Command::TreeCopyPath,
        Command::TerminalNew,
        Command::TerminalNewWindow,
        Command::TerminalClose,
        Command::TerminalActivate(0),
        Command::TerminalCloseId(0),
        Command::TerminalNext,
        Command::TerminalPrev,
        Command::TerminalCopy,
        Command::TerminalPaste,
        Command::GitRefresh,
        Command::GitNextChange,
        Command::GitPrevChange,
        Command::GitShowDiff,
        Command::GitNextConflict,
        Command::GitPrevConflict,
        Command::GitAcceptCurrent,
        Command::GitAcceptIncoming,
        Command::GitAcceptBoth,
        Command::GitDiscardFile,
        Command::GitStageFile,
        Command::GitUnstageFile,
        Command::GitStageAll,
        Command::GitUnstageAll,
        Command::GitCommit,
        Command::GitSwitchBranch,
        Command::GitFetch,
        Command::GitPull,
        Command::GitPush,
        Command::GitStash,
        Command::GitFileHistory,
        Command::GitBlame,
    ];

    /// 内部コマンド名（07 共通 §5。ログ・テスト表示用）。
    pub const fn name(&self) -> &'static str {
        match self {
            Command::FileNew => "file.new",
            Command::FileOpen => "file.open",
            Command::FileOpenFolder => "file.open_folder",
            Command::FileQuickOpen => "file.quick_open",
            Command::FileSave => "file.save",
            Command::FileSaveAs => "file.save_as",
            Command::TabClose => "tab.close",
            Command::TabNext => "tab.next",
            Command::TabPrev => "tab.prev",
            Command::TabActivate(_) => "tab.activate",
            Command::TabCloseId(_) => "tab.close_id",
            Command::TabSaveId(_) => "tab.save_id",
            Command::TabSaveAsId(_) => "tab.save_as_id",
            Command::TabCopyPath(_) => "tab.copy_path",
            Command::AppExit => "app.exit",
            Command::AppSettings => "app.settings",
            Command::EditUndo => "edit.undo",
            Command::EditRedo => "edit.redo",
            Command::EditCut => "edit.cut",
            Command::EditCopy => "edit.copy",
            Command::EditPaste => "edit.paste",
            Command::EditSelectAll => "edit.select_all",
            Command::EditFind => "edit.find",
            Command::EditReplace => "edit.replace",
            Command::EditGotoLine => "edit.goto_line",
            Command::EditToggleComment => "edit.toggle_comment",
            Command::TabReopenClosed => "tab.reopen_closed",
            Command::ViewScrollLine(_) => "view.scroll_line",
            Command::ConflictKeep => "conflict.keep",
            Command::ConflictReload => "conflict.reload",
            Command::ViewToggleTree => "view.toggle_tree",
            Command::ViewSourceControl => "view.source_control",
            Command::ViewExplorer => "view.explorer",
            Command::ViewToggleTerminal => "view.toggle_terminal",
            Command::ViewFocusNext => "view.focus_next",
            Command::ViewFocusPrev => "view.focus_prev",
            Command::ViewResizePanel(_) => "view.resize_panel",
            Command::TreeNewFile => "tree.new_file",
            Command::TreeNewFolder => "tree.new_folder",
            Command::TreeRename => "tree.rename",
            Command::TreeDelete => "tree.delete",
            Command::TreeOpen => "tree.open",
            Command::TreeCopyPath => "tree.copy_path",
            Command::TerminalNew => "terminal.new",
            Command::TerminalNewWindow => "terminal.new_window",
            Command::TerminalClose => "terminal.close",
            Command::TerminalActivate(_) => "terminal.activate",
            Command::TerminalCloseId(_) => "terminal.close_id",
            Command::TerminalNext => "terminal.next",
            Command::TerminalPrev => "terminal.prev",
            Command::TerminalCopy => "terminal.copy",
            Command::TerminalPaste => "terminal.paste",
            Command::GitRefresh => "git.refresh",
            Command::GitNextChange => "git.next_change",
            Command::GitPrevChange => "git.prev_change",
            Command::GitShowDiff => "git.show_diff",
            Command::GitNextConflict => "git.next_conflict",
            Command::GitPrevConflict => "git.prev_conflict",
            Command::GitAcceptCurrent => "git.accept_current",
            Command::GitAcceptIncoming => "git.accept_incoming",
            Command::GitAcceptBoth => "git.accept_both",
            Command::GitDiscardFile => "git.discard_file",
            Command::GitStageFile => "git.stage_file",
            Command::GitUnstageFile => "git.unstage_file",
            Command::GitStageAll => "git.stage_all",
            Command::GitUnstageAll => "git.unstage_all",
            Command::GitCommit => "git.commit",
            Command::GitSwitchBranch => "git.switch_branch",
            Command::GitFetch => "git.fetch",
            Command::GitPull => "git.pull",
            Command::GitPush => "git.push",
            Command::GitStash => "git.stash",
            Command::GitFileHistory => "git.file_history",
            Command::GitBlame => "git.blame",
        }
    }

    /// この単位で中身があるか（A-018）。単位 #2 で `EditUndo`／`EditRedo`／`EditSelectAll` が加わり（FR-018）、
    /// 単位 #3 で `FileNew`／`FileOpen`／`FileSave`／`FileSaveAs` が、
    /// 単位 #4 で `TabClose`／`TabNext`／`TabPrev` と `Tab*Id`、
    /// 単位 #5 で `EditCut`／`EditCopy`／`EditPaste`／`TabCopyPath`、
    /// 単位 #7 で `EditFind`／`EditReplace`、
    /// 単位 #9 で `TreeNewFile`／`TreeNewFolder`／`TreeRename`／`TreeDelete`／`TreeOpen`／`TreeCopyPath`、
    /// 単位 #12 で `TerminalNew`／`TerminalClose`／`TerminalCopy`／`TerminalPaste` が、019 で `TerminalActivate`／`TerminalCloseId`／`TerminalNext`／`TerminalPrev` が加わった。ない場合のメニュー項目はグレー、実行は何もしない。
    pub const fn is_available(&self) -> bool {
        matches!(
            self,
            Command::FileNew
                | Command::FileOpen
                | Command::FileOpenFolder
                | Command::FileQuickOpen
                | Command::FileSave
                | Command::FileSaveAs
                | Command::TabClose
                | Command::TabNext
                | Command::TabPrev
                | Command::TabActivate(_)
                | Command::TabCloseId(_)
                | Command::TabSaveId(_)
                | Command::TabSaveAsId(_)
                | Command::ViewToggleTree
                | Command::ViewSourceControl
                | Command::ViewExplorer
                | Command::ViewToggleTerminal
                | Command::ViewFocusNext
                | Command::ViewFocusPrev
                | Command::ViewResizePanel(_)
                | Command::AppExit
                | Command::AppSettings
                | Command::EditUndo
                | Command::EditRedo
                | Command::EditSelectAll
                | Command::EditCut
                | Command::EditCopy
                | Command::EditPaste
                | Command::EditFind
                | Command::EditReplace
                | Command::EditGotoLine
                | Command::EditToggleComment
                | Command::TabReopenClosed
                | Command::ViewScrollLine(_)
                | Command::ConflictKeep
                | Command::ConflictReload
                | Command::TabCopyPath(_)
                | Command::TerminalNew
                | Command::TerminalNewWindow
                | Command::TerminalClose
                | Command::TerminalActivate(_)
                | Command::TerminalCloseId(_)
                | Command::TerminalNext
                | Command::TerminalPrev
                | Command::TerminalCopy
                | Command::TerminalPaste
                | Command::GitRefresh
                | Command::GitNextChange
                | Command::GitPrevChange
                | Command::GitShowDiff
                | Command::GitNextConflict
                | Command::GitPrevConflict
                | Command::GitAcceptCurrent
                | Command::GitAcceptIncoming
                | Command::GitAcceptBoth
                | Command::GitDiscardFile
                | Command::GitStageFile
                | Command::GitUnstageFile
                | Command::GitStageAll
                | Command::GitUnstageAll
                | Command::GitCommit
                | Command::GitSwitchBranch
                | Command::GitFetch
                | Command::GitPull
                | Command::GitPush
                | Command::GitStash
                | Command::GitFileHistory
                | Command::GitBlame
        ) || (TREE_OPS_WIRED
            && matches!(
                self,
                Command::TreeNewFile
                    | Command::TreeNewFolder
                    | Command::TreeRename
                    | Command::TreeDelete
                    | Command::TreeOpen
                    | Command::TreeCopyPath
            ))
    }

    /// `is_available()` かつ M-034 §4.5 の条件（ツリーは data-model §3.2 の表）。
    pub fn is_enabled(&self, cx: &CommandContext) -> bool {
        if !self.is_available() {
            return false;
        }
        match self {
            Command::FileSave => cx.has_tabs && !cx.active_read_only && !cx.active_is_diff,
            Command::FileSaveAs => cx.has_tabs && !cx.active_is_diff,
            Command::ConflictKeep | Command::ConflictReload => {
                cx.active_conflict && !cx.conflict_busy
            }
            Command::TabNext | Command::TabPrev => cx.tab_count >= 2,
            Command::TabClose
            | Command::TabActivate(_)
            | Command::TabCloseId(_)
            | Command::TabSaveId(_)
            | Command::TabSaveAsId(_)
            | Command::TabCopyPath(_)
            | Command::EditCopy
            | Command::EditSelectAll
            | Command::EditFind
            | Command::EditReplace
            | Command::EditGotoLine
            | Command::ViewScrollLine(_) => cx.has_tabs,
            Command::EditUndo
            | Command::EditRedo
            | Command::EditCut
            | Command::EditPaste
            | Command::EditToggleComment => cx.has_tabs && !cx.active_read_only,
            Command::TreeNewFile | Command::TreeNewFolder => {
                cx.workspace_open && cx.tree_selection != TreeSel::None && !cx.tree_busy
            }
            Command::TreeRename | Command::TreeDelete => {
                cx.workspace_open && cx.tree_selection == TreeSel::Item && !cx.tree_busy
            }
            Command::TreeOpen => cx.tree_selection == TreeSel::Item && cx.tree_selection_is_file,
            Command::TreeCopyPath => cx.tree_selection != TreeSel::None,
            // TF29：未起動は［ターミナルを開く］だけ。Exited は［閉じる］［コピー］まで（貼り付けても送れない）
            Command::TerminalNext | Command::TerminalPrev => cx.terminal_count >= 2,
            // 前面が起動中でも、閉じる・ほかのタブへの操作はできる（数で決める：019）
            Command::TerminalActivate(_) | Command::TerminalCloseId(_) => cx.terminal_count >= 1,
            Command::TerminalClose => cx.terminal_running || cx.terminal_count >= 1,
            Command::TerminalCopy => cx.terminal_running,
            Command::TerminalPaste => cx.terminal_running && !cx.terminal_exited,
            Command::GitRefresh
            | Command::GitStageAll
            | Command::GitUnstageAll
            | Command::GitCommit
            | Command::GitSwitchBranch
            | Command::GitFetch
            | Command::GitPull
            | Command::GitPush
            | Command::GitStash => cx.workspace_open,
            Command::GitNextChange
            | Command::GitPrevChange
            | Command::GitShowDiff
            | Command::GitNextConflict
            | Command::GitPrevConflict
            | Command::GitAcceptCurrent
            | Command::GitAcceptIncoming
            | Command::GitAcceptBoth
            | Command::GitDiscardFile
            | Command::GitStageFile
            | Command::GitUnstageFile
            | Command::GitFileHistory
            | Command::GitBlame => cx.has_tabs,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = Command::ALL.iter().map(Command::name).collect();
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n);
        assert_eq!(Command::ViewToggleTree.name(), "view.toggle_tree");
        assert_eq!(Command::FileNew.name(), "file.new");
        assert_eq!(Command::ViewResizePanel(16).name(), "view.resize_panel");
    }

    #[test]
    fn enabled_set_for_this_unit() {
        let cx = CommandContext::for_this_unit();
        assert_eq!(cx, CommandContext::default());
        let enabled: Vec<Command> = Command::ALL
            .iter()
            .copied()
            .filter(|c| c.is_enabled(&cx))
            .collect();
        assert_eq!(
            enabled,
            vec![
                Command::FileNew,
                Command::FileOpen,
                Command::FileOpenFolder,
                Command::FileQuickOpen,
                Command::FileSave,
                Command::FileSaveAs,
                Command::TabClose,
                Command::TabActivate(0),
                Command::TabCloseId(0),
                Command::TabSaveId(0),
                Command::TabSaveAsId(0),
                Command::TabCopyPath(0),
                Command::AppExit,
                Command::AppSettings,
                Command::EditUndo,
                Command::EditRedo,
                Command::EditCut,
                Command::EditCopy,
                Command::EditPaste,
                Command::EditSelectAll,
                Command::EditFind,
                Command::EditReplace,
                Command::EditGotoLine,
                Command::EditToggleComment,
                Command::TabReopenClosed,
                Command::ViewScrollLine(0),
                Command::ViewToggleTree,
                Command::ViewSourceControl,
                Command::ViewExplorer,
                Command::ViewToggleTerminal,
                Command::ViewFocusNext,
                Command::ViewFocusPrev,
                Command::ViewResizePanel(0),
                Command::TerminalNew,
                Command::TerminalNewWindow,
                Command::GitNextChange,
                Command::GitPrevChange,
                Command::GitShowDiff,
                Command::GitNextConflict,
                Command::GitPrevConflict,
                Command::GitAcceptCurrent,
                Command::GitAcceptIncoming,
                Command::GitAcceptBoth,
                Command::GitDiscardFile,
                Command::GitStageFile,
                Command::GitUnstageFile,
                Command::GitFileHistory,
                Command::GitBlame,
            ]
        );
        assert!(enabled.iter().all(Command::is_available));
    }

    #[test]
    fn tab_next_prev_need_two_tabs() {
        // 単位 #4：次のタブ・前のタブはタブ 2 個以上で有効、タブを閉じるは 1 個以上
        let one = CommandContext::for_this_unit();
        assert!(Command::TabClose.is_enabled(&one));
        assert!(!Command::TabNext.is_enabled(&one) && !Command::TabPrev.is_enabled(&one));
        let two = CommandContext {
            tab_count: 2,
            ..one
        };
        assert!(Command::TabNext.is_enabled(&two) && Command::TabPrev.is_enabled(&two));
        let none = CommandContext {
            has_tabs: false,
            tab_count: 0,
            ..one
        };
        for c in [
            Command::TabClose,
            Command::TabNext,
            Command::TabPrev,
            Command::TabActivate(1),
            Command::TabCloseId(1),
            Command::TabSaveId(1),
            Command::TabSaveAsId(1),
        ] {
            assert!(!c.is_enabled(&none), "{}", c.name());
        }
        assert!(Command::TabCopyPath(1).is_enabled(&two));
    }

    #[test]
    fn save_is_greyed_in_the_menu_for_read_only_but_save_as_stays() {
        // M-034 §4.5：メニューの［保存］は読み取り専用でグレー。Ctrl+S（キー）は `is_enabled` を見ずに
        // `Command::FileSave` を返し、app が読み取り専用なら名前を付けて保存へ回す（FR-015）。
        let cx = CommandContext {
            active_read_only: true,
            ..CommandContext::for_this_unit()
        };
        assert!(!Command::FileSave.is_enabled(&cx));
        assert!(Command::FileSave.is_available());
        assert!(Command::FileSaveAs.is_enabled(&cx));
    }

    #[test]
    fn k01_clipboard_commands_available() {
        // 単位 #5：切り取り・コピー・貼り付け・パスをコピーは中身がある。
        let cmds = [Command::EditCut, Command::EditCopy, Command::EditPaste];
        assert!(cmds.iter().all(Command::is_available));
        assert!(Command::TabCopyPath(1).is_available());
        let one = CommandContext::for_this_unit();
        for c in cmds {
            assert!(c.is_enabled(&one), "{}", c.name());
        }
        // 読み取り専用：切り取り・貼り付けはグレー、コピーは有効
        let ro = CommandContext {
            active_read_only: true,
            ..one
        };
        assert!(!Command::EditCut.is_enabled(&ro));
        assert!(!Command::EditPaste.is_enabled(&ro));
        assert!(Command::EditCopy.is_enabled(&ro));
        // タブ 0 個：3 つとも無効
        let none = CommandContext {
            has_tabs: false,
            tab_count: 0,
            ..one
        };
        for c in cmds {
            assert!(!c.is_enabled(&none), "{}", c.name());
        }
        assert!(!Command::TabCopyPath(1).is_enabled(&none));
    }

    #[test]
    fn fk24_find_and_replace_follow_has_tabs() {
        // 単位 #7（FK24）：検索・置換は中身があり、タブがあるときだけ有効（読み取り専用でも有効）。
        let one = CommandContext::for_this_unit();
        let ro = CommandContext {
            active_read_only: true,
            ..one
        };
        let none = CommandContext {
            has_tabs: false,
            tab_count: 0,
            ..one
        };
        for c in [Command::EditFind, Command::EditReplace] {
            assert!(c.is_available(), "{}", c.name());
            assert!(c.is_enabled(&one), "{}", c.name());
            assert!(c.is_enabled(&ro), "{}", c.name());
            assert!(!c.is_enabled(&none), "{}", c.name());
        }
    }

    /// 単位 #9：ツリーの 4 つ（作成 2・名前変更・削除）。
    const TREE4: [Command; 4] = [
        Command::TreeNewFile,
        Command::TreeNewFolder,
        Command::TreeRename,
        Command::TreeDelete,
    ];

    /// ワークスペースあり・項目を選択・操作なし。
    fn ws_item() -> CommandContext {
        CommandContext {
            workspace_open: true,
            tree_selection: TreeSel::Item,
            ..CommandContext::for_this_unit()
        }
    }

    #[test]
    fn cm01_item_selected_enables_create_rename_delete() {
        let cx = ws_item();
        for c in TREE4 {
            assert!(c.is_available(), "{}", c.name());
            assert!(c.is_enabled(&cx), "{}", c.name());
        }
        assert!(Command::TreeCopyPath.is_enabled(&cx));
        // 開くはファイルのときだけ
        assert!(!Command::TreeOpen.is_enabled(&cx));
        let file = CommandContext {
            tree_selection_is_file: true,
            ..cx
        };
        assert!(Command::TreeOpen.is_enabled(&file));
    }

    #[test]
    fn cm02_root_selected_enables_only_create() {
        let cx = CommandContext {
            tree_selection: TreeSel::Root,
            ..ws_item()
        };
        assert!(Command::TreeNewFile.is_enabled(&cx));
        assert!(Command::TreeNewFolder.is_enabled(&cx));
        assert!(!Command::TreeRename.is_enabled(&cx));
        assert!(!Command::TreeDelete.is_enabled(&cx));
        assert!(!Command::TreeOpen.is_enabled(&cx));
        assert!(Command::TreeCopyPath.is_enabled(&cx));
    }

    #[test]
    fn cm03_tree_busy_disables_create_rename_delete() {
        // A-001：操作中は作成・名前変更・削除を無効。開く・パスのコピーは影響しない。
        let cx = CommandContext {
            tree_busy: true,
            tree_selection_is_file: true,
            ..ws_item()
        };
        for c in TREE4 {
            assert!(!c.is_enabled(&cx), "{}", c.name());
        }
        assert!(Command::TreeOpen.is_enabled(&cx));
        assert!(Command::TreeCopyPath.is_enabled(&cx));
    }

    #[test]
    fn cm04_no_workspace_disables_all_tree_commands() {
        let cx = CommandContext::for_this_unit();
        assert!(!cx.workspace_open && cx.tree_selection == TreeSel::None);
        for c in TREE4 {
            assert!(!c.is_enabled(&cx), "{}", c.name());
        }
        assert!(!Command::TreeCopyPath.is_enabled(&cx));
        assert!(!Command::TreeOpen.is_enabled(&cx));
    }

    #[test]
    fn cm09_all_commands_have_unique_names() {
        assert_eq!(Command::ALL.len(), 74);
        let mut names: Vec<&str> = Command::ALL.iter().map(Command::name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Command::ALL.len());
        assert_eq!(Command::TreeOpen.name(), "tree.open");
        assert_eq!(Command::TreeCopyPath.name(), "tree.copy_path");
        assert!(Command::ALL.contains(&Command::TreeOpen));
        assert!(Command::ALL.contains(&Command::TreeCopyPath));
    }

    #[test]
    fn tf29_terminal_commands_follow_the_session_state() {
        const SESSION: [Command; 3] = [
            Command::TerminalClose,
            Command::TerminalCopy,
            Command::TerminalPaste,
        ];
        assert!(SESSION.iter().all(Command::is_available) && Command::TerminalNew.is_available());
        let none = CommandContext::for_this_unit();
        assert!(Command::TerminalNew.is_enabled(&none));
        assert!(SESSION.iter().all(|c| !c.is_enabled(&none)), "未起動");
        let running = CommandContext {
            terminal_running: true,
            ..none
        };
        assert!(Command::TerminalNew.is_enabled(&running));
        assert!(SESSION.iter().all(|c| c.is_enabled(&running)), "Running");
        let exited = CommandContext {
            terminal_running: true,
            terminal_exited: true,
            ..none
        };
        assert!(Command::TerminalNew.is_enabled(&exited));
        assert!(Command::TerminalClose.is_enabled(&exited));
        assert!(Command::TerminalCopy.is_enabled(&exited));
        assert!(!Command::TerminalPaste.is_enabled(&exited), "Exited");
    }

    #[test]
    fn terminal_tabs_commands_follow_the_terminal_count() {
        // 019：新規は常に、閉じる・切り替えはターミナルがあるとき、次・前は 2 個以上
        let none = CommandContext::for_this_unit();
        let one = CommandContext {
            terminal_running: true,
            terminal_count: 1,
            ..none
        };
        let two = CommandContext {
            terminal_count: 2,
            ..one
        };
        assert_eq!(Command::TerminalNew.name(), "terminal.new");
        assert!(Command::TerminalNew.is_enabled(&none));
        for c in [Command::TerminalActivate(1), Command::TerminalCloseId(1)] {
            assert!(!c.is_enabled(&none) && c.is_enabled(&one), "{}", c.name());
        }
        // 前面が起動中（Running でも Exited でもない）
        let starting = CommandContext {
            terminal_running: false,
            ..two
        };
        for c in [
            Command::TerminalClose,
            Command::TerminalActivate(1),
            Command::TerminalCloseId(1),
        ] {
            assert!(c.is_enabled(&starting), "{}", c.name());
        }
        for c in [Command::TerminalNext, Command::TerminalPrev] {
            assert!(c.is_available() && !c.is_enabled(&none), "{}", c.name());
            assert!(!c.is_enabled(&one) && c.is_enabled(&two), "{}", c.name());
        }
    }

    #[test]
    fn kw00_new_window_is_always_available_and_enabled() {
        // 020：専用ウィンドウを開くのは状態に依らず有効
        assert_eq!(Command::TerminalNewWindow.name(), "terminal.new_window");
        assert!(Command::TerminalNewWindow.is_available());
        assert!(Command::TerminalNewWindow.is_enabled(&CommandContext::for_this_unit()));
        let none = CommandContext {
            has_tabs: false,
            tab_count: 0,
            ..CommandContext::for_this_unit()
        };
        assert!(Command::TerminalNewWindow.is_enabled(&none));
    }

    #[test]
    fn ui05_app_settings_is_always_available() {
        assert!(Command::AppSettings.is_available());
        assert!(Command::AppSettings.is_enabled(&CommandContext::for_this_unit()));
    }

    #[test]
    fn git_commands_follow_workspace_and_tab_state() {
        // 021・022・023（contracts/ui-app.md §1）：ワークスペース対象コマンドとタブ対象コマンド、および常に有効な表示切替。
        let view_always_cmds = [
            (Command::ViewSourceControl, "view.source_control"),
            (Command::ViewExplorer, "view.explorer"),
        ];
        let git_ws_cmds = [
            (Command::GitRefresh, "git.refresh"),
            (Command::GitStageAll, "git.stage_all"),
            (Command::GitUnstageAll, "git.unstage_all"),
            (Command::GitCommit, "git.commit"),
            (Command::GitSwitchBranch, "git.switch_branch"),
            (Command::GitFetch, "git.fetch"),
            (Command::GitPull, "git.pull"),
            (Command::GitPush, "git.push"),
            (Command::GitStash, "git.stash"),
        ];
        let git_tab_cmds = [
            (Command::GitNextChange, "git.next_change"),
            (Command::GitPrevChange, "git.prev_change"),
            (Command::GitShowDiff, "git.show_diff"),
            (Command::GitNextConflict, "git.next_conflict"),
            (Command::GitPrevConflict, "git.prev_conflict"),
            (Command::GitAcceptCurrent, "git.accept_current"),
            (Command::GitAcceptIncoming, "git.accept_incoming"),
            (Command::GitAcceptBoth, "git.accept_both"),
            (Command::GitDiscardFile, "git.discard_file"),
            (Command::GitStageFile, "git.stage_file"),
            (Command::GitUnstageFile, "git.unstage_file"),
            (Command::GitFileHistory, "git.file_history"),
            (Command::GitBlame, "git.blame"),
        ];
        for (c, name) in view_always_cmds
            .into_iter()
            .chain(git_ws_cmds)
            .chain(git_tab_cmds)
        {
            assert_eq!(c.name(), name);
            assert!(c.is_available(), "{name}");
            assert!(Command::ALL.contains(&c), "{name}");
        }
        let base = CommandContext::for_this_unit(); // has_tabs = true, workspace_open = false
        for (c, name) in view_always_cmds {
            assert!(c.is_enabled(&base), "{name}");
        }
        for (c, name) in git_ws_cmds {
            assert!(!c.is_enabled(&base), "{name}");
        }
        for (c, name) in git_tab_cmds {
            assert!(c.is_enabled(&base), "{name}");
        }

        let ws_only = CommandContext {
            has_tabs: false,
            tab_count: 0,
            workspace_open: true,
            ..base
        };
        for (c, name) in view_always_cmds {
            assert!(c.is_enabled(&ws_only), "{name}");
        }
        for (c, name) in git_ws_cmds {
            assert!(c.is_enabled(&ws_only), "{name}");
        }
        for (c, name) in git_tab_cmds {
            assert!(!c.is_enabled(&ws_only), "{name}");
        }

        let empty = CommandContext {
            has_tabs: false,
            tab_count: 0,
            workspace_open: false,
            ..base
        };
        for (c, name) in view_always_cmds {
            assert!(c.is_enabled(&empty), "{name}");
        }

        let ws_ro_tab = CommandContext {
            workspace_open: true,
            active_read_only: true,
            ..base
        };
        for (c, name) in git_ws_cmds {
            assert!(c.is_enabled(&ws_ro_tab), "{name}");
        }
        for (c, name) in git_tab_cmds {
            assert!(c.is_enabled(&ws_ro_tab), "{name}");
        }
    }

    #[test]
    fn git_unit24_commands_availability_and_enabled_conditions() {
        let ws_cmds = [
            (Command::GitFetch, "git.fetch"),
            (Command::GitPull, "git.pull"),
            (Command::GitPush, "git.push"),
            (Command::GitStash, "git.stash"),
        ];
        let tab_cmds = [
            (Command::GitFileHistory, "git.file_history"),
            (Command::GitBlame, "git.blame"),
        ];
        let no_ws_with_tab = CommandContext::for_this_unit();
        let ws_no_tab = CommandContext {
            has_tabs: false,
            tab_count: 0,
            workspace_open: true,
            ..no_ws_with_tab
        };
        let neither = CommandContext {
            has_tabs: false,
            tab_count: 0,
            workspace_open: false,
            ..no_ws_with_tab
        };
        let both = CommandContext {
            workspace_open: true,
            ..no_ws_with_tab
        };
        for (cmd, name) in ws_cmds {
            assert_eq!(cmd.name(), name);
            assert!(cmd.is_available(), "{name}");
            assert!(Command::ALL.contains(&cmd), "{name}");
            assert!(!cmd.is_enabled(&no_ws_with_tab), "{name}");
            assert!(cmd.is_enabled(&ws_no_tab), "{name}");
            assert!(!cmd.is_enabled(&neither), "{name}");
            assert!(cmd.is_enabled(&both), "{name}");
        }
        for (cmd, name) in tab_cmds {
            assert_eq!(cmd.name(), name);
            assert!(cmd.is_available(), "{name}");
            assert!(Command::ALL.contains(&cmd), "{name}");
            assert!(cmd.is_enabled(&no_ws_with_tab), "{name}");
            assert!(!cmd.is_enabled(&ws_no_tab), "{name}");
            assert!(!cmd.is_enabled(&neither), "{name}");
            assert!(cmd.is_enabled(&both), "{name}");
        }
    }

    #[test]
    fn diff_tab_disables_save_and_save_as() {
        // 022（contracts/ui-app.md §1）：仮想差分タブでは保存・名前を付けて保存を無効にする。
        let cx = CommandContext {
            active_is_diff: true,
            ..CommandContext::for_this_unit()
        };
        assert!(!Command::FileSave.is_enabled(&cx));
        assert!(!Command::FileSaveAs.is_enabled(&cx));
        assert!(Command::EditCopy.is_enabled(&cx));
        assert!(Command::GitNextChange.is_enabled(&cx));
        assert!(Command::GitShowDiff.is_enabled(&cx));
    }

    #[test]
    fn unavailable_is_never_enabled() {
        let cx = CommandContext {
            has_tabs: true,
            active_read_only: false,
            workspace_open: true,
            tree_selection: TreeSel::Item,
            terminal_running: true,
            terminal_exited: false,
            terminal_count: 2,
            tab_count: 2,
            tree_busy: false,
            tree_selection_is_file: true,
            active_conflict: true,
            conflict_busy: false,
            active_is_diff: false,
        };
        for c in Command::ALL {
            assert_eq!(c.is_enabled(&cx), c.is_available(), "{}", c.name());
        }
    }
}
