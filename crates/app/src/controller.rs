//! アプリ全体の状態（AppState）とウィンドウのイベント受け口（AppHandler）。M-002 の部分集合。
//!
//! 単位 #2：エディタの入力はコマンド表を通さず、`EditorView` が `EditCmd` へ翻訳したものを
//! ここで直接実行する（`Command` は `Copy + Eq` の表で、`String` を持てないため）。
//!
//! 単位 #3：ファイル操作は `FileFlow`（副作用なしの状態機械）に `FlowIn` を渡し、返ってきた `Effect` を
//! `run_effects` が順に実行する（ダイアログ・ワーカー・タブの追加）。ワーカー（`Workers`）は最初の
//! 依頼まで作らない（起動に新しい処理を足さない：M-03）。
//!
//! 単位 #4：文書は複数のタブ（`Tabs`）。「今の文書」は必ず `tabs.active()` を通す（タブが 0 個のときは
//! 編集・キー・描画の本文・probe は何もしない：A-006）。タブの切り替えは `switch_to` の 1 か所
//! （前のアクティブの表示位置を `tab.view` へ書き戻してから切り替える：R-06）。タブを閉じる流れは core の
//! `TabCloseFlow` が決め、controller は `Step` を実行して `Answer` を返すだけ（確認 C-004 は
//! `CLOSE_CONFIRM_TAG` で出す。同時に 1 つ：M-32）。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ulide_core::close_flow::{Answer, Step, TabCloseFlow};
use ulide_core::editor::Selection;
use ulide_core::errlog::{ErrLog, Level, Record};
use ulide_core::fileio::{Loaded, SaveDecision, SaveTarget, plan_save};
use ulide_core::git::{
    BlameLine, BranchItem, ChangeKind, ChangeSection, CommitOid, ConflictChoice, DiffScope,
    FileLogEntry, StashEntry, UnifiedDiff, jump_line_list, resolve_conflict_edit,
};
use ulide_core::settings::{LoadResult, Notice as SettingsNotice, Settings};
use ulide_core::tabs::{Tab, TabId, TabView, Tabs};
use ulide_core::{CoreError, EditCmd, EditOutcome, EditRejected, EditorState, Eol};
use ulide_platform::clock::{Clock, UtcClock};
use ulide_platform::fs::{FsOps, Paths, Recycle};
use ulide_platform::git::{GitError, GitRunner, NoGitRunner};
use ulide_platform::launch::WindowLauncher;
use ulide_platform::pty::Pty;
use ulide_platform::ui::{
    CursorShape, DialogRequest, DialogResult, Display, DocProbe, EditorProbe, FindProbe, GitProbe,
    ImeEvent, ImeProbe, KeyEvent, MenuOutcome, MouseButton, MouseEvent, MouseKind, PerfMark,
    PointDip, PopupProbe, QuickOpenProbe, RectDip, Renderer, SettingsForm, SettingsProbe,
    SettingsReply, SizeDip, SyntaxProbe, TabProbeItem, TabsProbe, TimerId, TreeProbe, Window,
    WindowHandler,
};
use ulide_platform::{ErrorKind, PlatformError};
use ulide_ui::editor_view::{GitEditorOverlay, ImeAction, TIMER_SYNTAX, notify_highlighter};
use ulide_ui::messages::{self, BTN_DISCARD_CLOSE, BTN_SAVE_CLOSE, ConfirmId, FileOp};
use ulide_ui::overlays::find_bar::{FindBar, FindMode};
use ulide_ui::overlays::{
    BranchPicker, BranchPickerAction, FIND_TIMER, StashPicker, StashPickerAction,
};
use ulide_ui::shell::SidebarMode;
use ulide_ui::{
    Area, Command, CommandContext, EditorView, GotoLine, InputResult, MenuBarState, NOTICE_MS,
    NOTICE_TIMER, Notice, PopupOwner, QuickOpen, ScAction, ScEmptyState, ScFocus, Shell,
    SourceControlView, StatusDoc, StatusGit, TabItem, Theme, TreeView,
};

use crate::exit_flow;
use crate::file_flow::{
    AfterSave, CLOSE_CONFIRM_TAG, DialogTag, Effect, FileFlow, FlowIn, OpenFrom, SaveOutcomeKind,
};
use crate::find_flow::{self, FindJob, FindMemory};
use crate::git_flow::{
    BlameOutcome, BranchesPlan, DiscardOutcome, DiscardPlan, GIT_DEBOUNCE_MS, GitAvailability,
    GitFlow, GitStatusUpdate, HistoryOutcome, RefreshAction, RemoteSyncKind, StashOpKind,
    StashesPlan, TIMER_GIT_REFRESH, UnifiedOutcome, UnifiedPlan, WriteOutcome, WritePlan,
    error_cause_text,
};
use crate::goto_flow;
use crate::recovery_flow::{Out, RECOVERY_TAG, RecoveryFlow, TIMER_SNAPSHOT};
use crate::settings_flow;
use crate::terminal_flow::{self, NowFn, Terminals};
use crate::tree_ops::{self, TreeOpState, TreeOpsAux};
use crate::workers::{
    EntryKind, GitOpErrorKind, GitStatusOutcome, GitWriteOp, Job, Notify, RecoveryNote, Workers,
};
use crate::workspace_flow::{self, WorkspaceState};

/// エディタの表示領域は `Shell` のエディタ領域をこの量だけ内側へ縮める
/// （`Shell` の 1 DIP のフォーカス枠を残す）。
/// `Ctrl+]`／`Ctrl+[` が空白字下げの文書で使う幅（設定項目は無い）。
const INDENT_WIDTH: u8 = 4;
const VIEW_INSET: f32 = 1.0;

/// `notified` が 1 回に結果を処理する時間の上限（M-16）。超えたら残りは次の通知へ回す。
const NOTIFY_BUDGET: Duration = Duration::from_millis(8);

/// 要求したダイアログ（`request_dialog` の FIFO と同じ順）。`dialog_done` で先頭から外す。
#[derive(Debug)]
struct PendingDialog {
    tag: u32,
    /// C-／E- の ID（ファイル選択は `None`）
    id: Option<&'static str>,
    /// E- のときの `ErrorKind` の名前
    kind: Option<&'static str>,
    /// エラーの重複を判定する表示名（S-49）
    name: String,
    tree: TreeDialogDetails,
}

/// 削除の確認と名前の検証の測定用情報（単位 #9、perf-cli §5）。
#[derive(Debug, Default)]
pub(crate) struct TreeDialogDetails {
    pub folder: Option<bool>,
    pub unsaved: Option<usize>,
    pub reason: Option<&'static str>,
}

/// 起動から終了まで 1 つだけ持つ状態。
/// 設定まわりの計数（probe 用。単位 #14）。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SettingsStats {
    pub applies: u32,
    pub saves: u32,
    pub save_failures: u32,
    pub dialog_open: bool,
    pub load_us: u32,
    pub font_sets: u32,
    pub full_invalidations: u32,
}

/// `with_display` が無いとき（テスト）の Display：OS のテーマは読めない（→ライト）。
struct NoDisplay;
impl Display for NoDisplay {
    fn apps_use_light_theme(&self) -> Option<bool> {
        None
    }
}

pub struct AppState {
    /// 現在の設定（起動時に読み込む。ファイルが無ければ既定値）。
    pub(crate) settings: Settings,
    /// 設定の変更を保存できていないか。
    pub(crate) settings_unsaved: bool,
    /// 起動時の読み込みの通知（設定ダイアログ／通知で後から出す）。
    pub(crate) settings_notice: SettingsNotice,
    pub(crate) settings_stats: SettingsStats,
    /// フォントの有無・テーマの問い合わせ先。
    pub(crate) display: Arc<dyn Display>,
    pub(crate) external: crate::external_flow::ExternalFlow,
    perf_hashes: std::cell::RefCell<std::collections::HashMap<TabId, (u64, u64)>>,
    pub(crate) watch: crate::watch_flow::WatchFlow,
    /// Git の状態表示（単位 #21）。起動時は空で外部実行 0。
    pub(crate) git: GitFlow,
    /// Git 実行器（既定は `NoGitRunner`、製品は `Win32GitRunner`、テストは `FakeGitRunner`）。
    pub(crate) git_runner: Arc<dyn GitRunner>,
    pub shell: Shell,
    /// 開いているタブ（data-model §6）。起動時は「無題-1」1 つ。
    pub tabs: Tabs,
    /// タブを閉じる流れ。同時に 1 つ（M-32）。実行中の `TabClose*` は無視する。
    pub close_flow: Option<TabCloseFlow>,
    /// アプリの終了の確認の流れ（単位 #14：C-001・C-002）。同時に 1 つ。
    pub(crate) exit_flow: Option<ulide_core::close_flow::ExitFlow>,
    /// 表示中の C-004 の対象のタブ（probe の `dialog_target`）。
    pub dialog_target: Option<TabId>,
    /// ファイル操作の状態機械。
    pub flow: FileFlow,
    /// 最初の依頼で作る（`win.waker()` がハンドラーの呼び出しの中でしか得られないため）。
    pub workers: Option<Workers>,
    /// 未保存の内容の退避（単位 #11）。`Store` は最初の退避の発火まで作らない。
    pub(crate) recovery: RecoveryFlow,
    pub(crate) fs: Arc<dyn FsOps>,
    pub(crate) paths: Arc<dyn Paths>,
    /// ごみ箱への移動（`Workers` を作るときに渡す：単位 #9）。
    pub(crate) recycle: Arc<dyn Recycle>,
    /// エラーログ（M-015）。記録するまでスレッドもファイルも作らない。
    pub(crate) errlog: Arc<ErrLog>,
    /// 時刻の入口（既定は `UtcClock`。製品は `Win32Clock`）。
    pub(crate) clock: Arc<dyn Clock>,
    /// エディタの表示状態（M-030）。
    pub view: EditorView,
    /// ウィンドウに設定済みのタイトル。空＝まだ設定していない。
    pub title: String,
    /// 要求中・表示中のダイアログ。
    dialogs: VecDeque<PendingDialog>,
    /// `ULIDE_PERF_OPEN`（最初の描画の後に 1 回だけ開く：M-54）。
    pending_perf_open: Option<PathBuf>,
    /// `notified` の時間の上限（テストで差し替える）。
    notify_budget: Duration,
    /// タブバーへ最初の一覧を渡したか（起動時の「無題-1」を最初の `resized` で 1 回だけ渡す）。
    tabs_synced: bool,
    /// 前回 `ImeControl::set_caret` に渡した値（変わったときだけ呼ぶ：R-10）。
    last_caret: Option<(RectDip, RectDip)>,
    /// 前回 `ImeControl::enable` に渡した値（platform の初期値は true：R-11）。
    ime_enabled: bool,
    /// 持ち主のタブ・ターミナルが閉じた変換の途中（`End` まで、届く `Commit` は捨てる：R-08、019 R-10）。
    pub(crate) ime_orphan: bool,
    /// 検索・置換バー（単位 #7）。Ctrl+F／Ctrl+H で作り、閉じたら捨てる（起動時は `None`：原則 III）。
    pub find: Option<FindBar>,
    /// 前回の検索語・置換語・区別（セッション中だけ。ディスクに書かない：A-005）。
    pub find_memory: FindMemory,
    /// ワーカーでの検索（1 MB 超）の依頼番号と、結果を反映するときの基準（単位 #7、R-03）。
    pub find_job: FindJob,
    /// ワークスペース（単位 #8）。起動時は空（CON-005）。
    pub ws: WorkspaceState,
    /// ファイルツリーの表示状態（単位 #8、M-031）。ワークスペースが無ければ案内文だけ。
    pub tree_view: TreeView,
    /// ファイルツリーからの作成・名前変更・削除（単位 #9）。
    pub(crate) tree_op: Option<TreeOpState>,
    pub(crate) tree_aux: TreeOpsAux,
    tree_popup: Option<PopupProbe>,
    clipboard_path_len: Option<usize>,
    /// ファイル名検索（Ctrl+P、単位 #8）。表示中だけ（起動時は `None`：原則 III）。
    pub quick_open: Option<QuickOpen>,
    /// 行へ移動（Ctrl+G）。表示中だけ（起動時は `None`：原則 III）。
    pub(crate) goto: Option<GotoLine>,
    /// ソース管理パネル（単位 #23）。最初に開くまで `None`（起動時 0 B：原則 I・III）。
    pub(crate) source_control: Option<SourceControlView>,
    /// ブランチ切替・作成オーバーレイ（単位 #23）。表示中だけ（起動時は `None`：原則 III）。
    pub(crate) branch_picker: Option<BranchPicker>,
    /// Stash 保存・一覧オーバーレイ（単位 #24）。表示中だけ（起動時は `None`：原則 III）。
    pub(crate) stash_picker: Option<StashPicker>,
    /// 表示中のソース管理パネル右クリックメニューの対象エントリ添字。
    sc_menu_entry: Option<usize>,
    /// ソース管理パネル上で左ボタン押下中（つまみ・入力欄のドラッグ継続用）。
    sc_mouse_down: bool,
    /// 閉じたタブの履歴（新しいものが末尾。起動時は空で確保なし）。
    pub(crate) closed_tabs: Vec<ClosedTab>,
    /// 開き直し中のタブの位置（読み込みが終わってタブを表示したときに戻す。失敗したら捨てる）。
    pub(crate) pending_restore: Option<ClosedTab>,
    /// ターミナル（単位 #12）。最初に開くまで `None`（起動に新しい処理を足さない：SC-009、TF01）。
    pub(crate) terminal: Option<Terminals>,
    /// ターミナルの疑似コンソール。`None` なら開かない（テスト・`with_pty` を呼ばない起動）。
    pub(crate) pty: Option<Arc<dyn Pty>>,
    /// 単調なマイクロ秒（`Session` の出力の時刻・ターミナルの描き直しの間隔。テストで差し替える）。
    pub(crate) term_now: NowFn,
    /// ターミナル専用のウィンドウの作業フォルダ（020）。`Some` なら専用。空ならホーム。
    pub(crate) term_cwd: Option<PathBuf>,
    /// 専用ウィンドウの状態（最初の起動の後・閉じる途中。IDE では使わない）。
    pub(crate) term_life: terminal_flow::WindowLife,
    /// 新しいターミナルウィンドウの起動口。`None`（テスト）なら何もしない。
    pub(crate) launcher: Option<Arc<dyn WindowLauncher>>,
    /// 起動の失敗（別スレッドから積み、`notified` で取り出して E-302）。
    pub(crate) launch_errors: Arc<Mutex<Vec<PlatformError>>>,
}

impl AppState {
    /// 現在の UTC（unix ミリ秒）。ログの記録に使う。
    pub(crate) fn now_ms(&self) -> u64 {
        self.clock.now_unix_ms()
    }

    /// ダイアログが要求中・表示中か（終了の要求を受けるかの判断：単位 #14）。
    pub(crate) fn has_any_dialog(&self) -> bool {
        !self.dialogs.is_empty()
    }

    /// ダイアログを要求し、probe 用の記録（`PendingDialog`）を積む（`AppHandler::request_dialog` と同じ。単位 #12）。
    pub(crate) fn push_dialog(
        &mut self,
        win: &dyn Window,
        req: DialogRequest,
        id: Option<&'static str>,
        kind: Option<&'static str>,
    ) {
        self.dialogs.push_back(PendingDialog {
            tag: req.tag(),
            id,
            kind,
            name: String::new(),
            tree: TreeDialogDetails::default(),
        });
        win.request_dialog(req);
    }

    /// エラーログへ 1 件（ブロックしない：重複抑止とスレッドは `ErrLog` が持つ）。種類・コード・パスだけで、
    /// 内容・文言は載せない（原則 V）。
    pub(crate) fn log(
        &self,
        level: Level,
        module: &'static str,
        event: &'static str,
        kind: Option<ErrorKind>,
        code: Option<u32>,
        path: Option<PathBuf>,
    ) {
        let mut r = Record::new(level, module, event, self.now_ms());
        r.kind = kind;
        r.code = code;
        r.path = path;
        self.errlog.record(r);
    }

    /// ファイルの操作の失敗の記録（03 §10.1、A-010）：保存の失敗は ERROR（`Internal` を除く）、読み込みの
    /// 失敗は `PermissionDenied`・`Locked`・`Io` だけ WARN。UTF-8 でない・大きすぎる・無いは記録しない。
    fn log_file_error(&self, op: FileOp, err: &CoreError) {
        let CoreError::Platform(e) = err else {
            return;
        };
        let (level, event) = match op {
            FileOp::Save if e.kind != ErrorKind::Internal => (Level::Error, "save_failed"),
            FileOp::Open
                if matches!(
                    e.kind,
                    ErrorKind::PermissionDenied | ErrorKind::Locked | ErrorKind::Io
                ) =>
            {
                (Level::Warn, "load_failed")
            }
            _ => return,
        };
        self.log(
            level,
            "fileio",
            event,
            Some(e.kind),
            Some(e.code),
            e.path.clone(),
        );
    }

    pub fn new(
        theme: &'static Theme,
        fs: Arc<dyn FsOps>,
        paths: Arc<dyn Paths>,
        recycle: Arc<dyn Recycle>,
    ) -> Self {
        Self {
            settings: Settings::default(),
            settings_unsaved: false,
            settings_notice: SettingsNotice::None,
            settings_stats: SettingsStats::default(),
            display: Arc::new(NoDisplay),
            external: crate::external_flow::ExternalFlow::default(),
            perf_hashes: Default::default(),
            watch: crate::watch_flow::WatchFlow::default(),
            git: GitFlow::new(),
            git_runner: Arc::new(NoGitRunner),
            shell: Shell::new(theme),
            tabs: Tabs::with_startup(Eol::Lf),
            close_flow: None,
            exit_flow: None,
            dialog_target: None,
            flow: FileFlow::new(paths.clone()),
            workers: None,
            recovery: RecoveryFlow::new(fs.clone(), paths.clone()),
            // テストでは実際のデータ領域に触れない（`dir` を持たない ErrLog）
            #[cfg(test)]
            errlog: Arc::new(ErrLog::new(fs.clone(), || None)),
            #[cfg(not(test))]
            errlog: crate::diag::errlog_arc(),
            clock: Arc::new(UtcClock),
            fs,
            paths,
            recycle,
            view: EditorView::new(),
            title: String::new(),
            dialogs: VecDeque::new(),
            pending_perf_open: None,
            notify_budget: NOTIFY_BUDGET,
            tabs_synced: false,
            last_caret: None,
            ime_enabled: true,
            ime_orphan: false,
            find: None,
            find_memory: FindMemory::default(),
            find_job: FindJob::default(),
            ws: WorkspaceState::default(),
            tree_view: TreeView::new(),
            tree_op: None,
            tree_aux: TreeOpsAux::default(),
            tree_popup: None,
            clipboard_path_len: None,
            quick_open: None,
            goto: None,
            source_control: None,
            branch_picker: None,
            stash_picker: None,
            sc_menu_entry: None,
            sc_mouse_down: false,
            closed_tabs: Vec::new(),
            pending_restore: None,
            terminal: None,
            pty: None,
            term_now: terminal_flow::default_now(),
            term_cwd: None,
            term_life: terminal_flow::WindowLife::default(),
            launcher: None,
            launch_errors: Arc::default(),
        }
    }

    /// `GitRunner` を差し替える（製品は `Win32GitRunner`、テストは `FakeGitRunner`。単位 #21）。
    pub fn with_git_runner(mut self, runner: Arc<dyn GitRunner>) -> Self {
        if let Some(w) = self.workers.as_mut() {
            w.set_git_runner(Arc::clone(&runner));
        }
        self.git_runner = runner;
        self
    }

    /// ワーカーを初回依頼時にだけ生成して返す（`git_runner` も必ず引き継ぐ）。
    pub(crate) fn ensure_workers(&mut self, win: &dyn Window) -> &mut Workers {
        let fs = self.fs.clone();
        let recycle = self.recycle.clone();
        let git_runner = self.git_runner.clone();
        self.workers.get_or_insert_with(|| {
            Workers::new(fs, recycle, win.waker()).with_git_runner(git_runner)
        })
    }
}

/// ガター差分キャッシュの版番号（未保存編集中は変えず、保存・再読み込みで進む）。
fn tab_doc_rev(tab: &ulide_core::tabs::Tab) -> u64 {
    let base = tab.baseline.map_or(0, |b| {
        b.mtime.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.size.rotate_left(17)
    });
    base ^ tab.saved_state.rotate_left(31)
}

/// パスの表示名（ファイル名。無ければパス全体）。
fn file_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or(p.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// `ws_root` へ `/` または `\` 区切りの相対パスを結合する。
fn join_ws_rel_path(ws_root: &Path, ws_rel: &str) -> PathBuf {
    let mut path = ws_root.to_path_buf();
    for part in ws_rel.split(['/', '\\']) {
        if !part.is_empty() {
            path.push(part);
        }
    }
    path
}

/// ソース管理パネルのコミット入力欄にフォーカス中、メニューやグローバル操作へ通すキーか。
fn is_sc_input_shell_key(e: &KeyEvent, chord_pending: bool) -> bool {
    use ulide_ui::keymap::vk;
    if chord_pending {
        return true;
    }
    if vk::is_alt(e.vk) {
        return true;
    }
    if e.vk == vk::F10 && !e.ctrl && !e.shift && !e.alt {
        return true;
    }
    if e.alt && !e.ctrl && !e.shift && (matches!(e.vk, 0x41..=0x5A) || e.vk == vk::F4) {
        return true;
    }
    if e.vk == vk::F6 && !e.ctrl && !e.alt {
        return true;
    }
    if e.ctrl && !e.alt {
        return matches!(
            (e.vk, e.shift),
            (vk::B, false)
                | (vk::E, true)
                | (vk::G, true)
                | (vk::B, true)
                | (0x50, false)
                | (vk::TAB, _)
                | (0x53, _)
                | (0x57, false)
                | (vk::OEM_3, _)
                | (0x4A, false)
                | (0x4B, false)
        );
    }
    false
}

/// ソース管理パネルの変更一覧にフォーカス中、`Shell` より先にパネルへ直接渡すキーか。
fn is_sc_list_direct_key(e: &KeyEvent) -> bool {
    use ulide_ui::keymap::vk;
    const KEY_END: u16 = 0x23;
    const KEY_HOME: u16 = 0x24;
    const KEY_O: u16 = 0x4F;
    const KEY_APPS: u16 = 0x5D;
    if e.composing {
        return true;
    }
    if e.ctrl && !e.alt && !e.shift && e.vk == vk::RETURN {
        return true;
    }
    if !e.ctrl && !e.alt {
        if e.vk == vk::TAB {
            return true;
        }
        if e.shift && e.vk == vk::F10 {
            return true;
        }
        if !e.shift {
            return matches!(
                e.vk,
                vk::UP
                    | vk::DOWN
                    | vk::PRIOR
                    | vk::NEXT
                    | KEY_HOME
                    | KEY_END
                    | vk::SPACE
                    | vk::RETURN
                    | KEY_O
                    | vk::DELETE
                    | vk::ESCAPE
                    | KEY_APPS
            );
        }
    }
    false
}

/// 閉じたタブの履歴 1 件（Ctrl+Shift+T で開き直す：specs/017 R-06）。内容は持たない（パスと位置だけ）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClosedTab {
    pub path: PathBuf,
    /// キャレットのバイト位置
    pub sel_head: usize,
    pub top_line: usize,
    pub scroll_x: f32,
}

/// 閉じたタブの履歴の最大件数（超えたら古いものから捨てる）。
pub(crate) const CLOSED_TABS_MAX: usize = 20;

pub struct AppHandler {
    pub(crate) state: AppState,
}

impl AppHandler {
    pub fn new(
        theme: &'static Theme,
        fs: Arc<dyn FsOps>,
        paths: Arc<dyn Paths>,
        recycle: Arc<dyn Recycle>,
    ) -> Self {
        Self {
            state: AppState::new(theme, fs, paths, recycle),
        }
    }

    /// エラーログを差し替える（テスト用）。
    #[allow(dead_code)]
    pub fn with_errlog(mut self, errlog: Arc<ErrLog>) -> Self {
        self.state.errlog = errlog;
        self
    }

    /// 起動時に読んだ設定を取り込む。起動時の無題タブの新規改行コードも設定に合わせる。
    pub fn with_settings(mut self, loaded: LoadResult, load_us: u32) -> Self {
        // 専用ウィンドウのタブは空のまま（呼ぶ順序に関係なく無題を作らない：020）
        if loaded.settings.new_file_eol != Eol::Lf && self.state.term_cwd.is_none() {
            // この時点のタブは起動直後の無題 1 つだけなので、作り直すのが最も単純
            self.state.tabs = Tabs::with_startup(loaded.settings.new_file_eol);
        }
        self.state.settings = loaded.settings;
        self.state.settings_notice = loaded.notice;
        self.state.settings_stats.load_us = load_us;
        self
    }

    /// ターミナル専用のウィンドウにする（020 R-01）。`cwd` が作業フォルダ（空ならホーム）。エディタのタブは
    /// 空で、最初の `resized` でターミナルを 1 つ起動する。`Shell` もこの形のものに替える。
    pub fn with_terminal_window(mut self, cwd: PathBuf) -> Self {
        let st = &mut self.state;
        st.shell = Shell::new_terminal_only(st.shell.theme());
        st.tabs = Tabs::empty();
        st.term_cwd = Some(cwd);
        self
    }

    /// 新しいターミナルウィンドウの起動口を渡す（製品は `Win32Launcher`。020）。
    pub fn with_launcher(mut self, launcher: Arc<dyn WindowLauncher>) -> Self {
        self.state.launcher = Some(launcher);
        self
    }

    /// `GitRunner` を渡す（製品は `Win32GitRunner`、テストは `FakeGitRunner`。専用ウィンドウには渡さない）。
    pub fn with_git_runner(self, runner: Arc<dyn GitRunner>) -> Self {
        Self {
            state: self.state.with_git_runner(runner),
        }
    }

    /// フォントの有無・テーマの問い合わせ先を渡す（製品は `Win32Display`）。
    pub fn with_display(mut self, display: Arc<dyn Display>) -> Self {
        self.state.display = display;
        self
    }

    /// 時刻の入口を差し替える（製品は `Win32Clock`）。
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.state.clock = clock;
        self
    }

    /// 測定用：最初の描画の後に開くファイル（`ULIDE_PERF_OPEN`。M-54）。
    pub fn with_perf_open(mut self, path: Option<PathBuf>) -> Self {
        self.state.pending_perf_open = path;
        self
    }

    /// ターミナルの疑似コンソールを渡す（製品は `Win32Pty`。単位 #12）。最初に開くまで何も作らない。
    pub fn with_pty(mut self, pty: Arc<dyn Pty>) -> Self {
        self.state.pty = Some(pty);
        self
    }

    /// ターミナルの時刻の関数を差し替える（テスト用）。
    #[cfg(test)]
    pub(crate) fn with_term_clock(mut self, now: NowFn) -> Self {
        self.state.term_now = now;
        self
    }

    pub(crate) fn with_watch_factory(mut self, factory: crate::watch_flow::WatchFactory) -> Self {
        self.state.watch.set_factory(factory);
        self
    }

    pub(crate) fn sync_watches(&mut self, win: &dyn Window) {
        let st = &mut self.state;
        if !st.watch.enabled() {
            return;
        }
        let has_root = st.ws.workspace.as_ref().is_some_and(|ws| !ws.root_missing);
        if !has_root && st.tabs.iter().all(|tab| tab.path.is_none()) && st.watch.watch.is_none() {
            return;
        }
        let _ = st.ensure_workers(win);
        let root = st
            .ws
            .workspace
            .as_ref()
            .filter(|ws| !ws.root_missing)
            .map(|ws| (ws.tree.root_path(), &ws.rules));
        let workers = st.workers.as_ref().expect("ensured");
        st.watch.sync(root, &st.tabs, &*st.paths, workers);
        let errors = std::mem::take(&mut st.watch.registration_errors);
        for (workspace, _) in errors {
            self.watch_warning(win, workspace);
        }
    }

    /// Git 監視の有効／無効と外部 `git_dir` 補助監視を `WatchFlow` へ同期する（単位 #21）。
    fn sync_git_watch(&mut self, active: bool, external_git_dir: Option<&Path>) {
        let st = &mut self.state;
        let root = st
            .ws
            .workspace
            .as_ref()
            .filter(|ws| !ws.root_missing)
            .map(|ws| (ws.tree.root_path(), &ws.rules));
        st.watch
            .set_git_watch(active, external_git_dir, root, &*st.paths);
    }

    /// 閉じた仮想差分タブに紐づくキャッシュ・IME 所有権・レイアウトキャッシュを清掃する（単位 #22）。
    fn cleanup_closed_diff_tab(&mut self, id: TabId, win: &dyn Window) {
        if self.state.view.ime_owner() == Some(id) {
            win.ime().complete();
            self.state.view.ime_owner_closed(id);
            self.state.ime_orphan = true;
        }
        self.state.git.on_tab_closed(id);
        self.state.perf_hashes.get_mut().remove(&id);
        self.state.external.close_tab(id);
        win.shaper()
            .forget_owner(ulide_platform::ui::layout_owner::text_owner(id.0));
    }

    /// Git 関連の情報通知を 5 秒間ステータスバーへ表示する。
    fn show_git_notice(&mut self, win: &dyn Window, id: &'static str, text: &str) {
        self.state.shell.show_notice_timed(
            win,
            Notice {
                id,
                text: text.to_owned(),
                warning: false,
            },
            NOTICE_MS,
        );
    }

    /// 指定タブのマージコンフリクトキャッシュを同期し、アクティブタブに変化があれば再描画を要求する。
    fn sync_conflicts_for(&mut self, id: TabId, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        let enabled = self.state.settings.git_status;
        let changed = self
            .state
            .tabs
            .get(id)
            .is_some_and(|tab| self.state.git.sync_conflicts_for_tab(enabled, tab));
        if changed && self.state.tabs.active_id() == Some(id) {
            win.invalidate(Some(self.state.shell.current_layout().editor));
        }
    }

    /// アクティブタブのマージコンフリクトキャッシュを同期する。
    fn sync_active_conflicts(&mut self, win: &dyn Window) {
        if let Some(id) = self.state.tabs.active_id() {
            self.sync_conflicts_for(id, win);
        }
    }

    /// ワークスペース切替・喪失・`git.status` 設定変更時に Git 状態と監視をリセットし、必要なら初回取得を依頼する。
    pub(crate) fn on_workspace_changed(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        if self.state.git.disarm_debounce() {
            win.kill_timer(TIMER_GIT_REFRESH);
        }
        let prev_active = self.state.tabs.active_id();
        let closed_diffs = self.state.tabs.close_all_diffs();
        let active_diff_closed = prev_active.is_some_and(|id| closed_diffs.contains(&id));
        for &id in &closed_diffs {
            self.cleanup_closed_diff_tab(id, win);
        }
        let had_status = self.state.git.status().is_some();
        let had_active_overlay = self.state.tabs.active_id().is_some_and(|id| {
            !self.state.git.hunks_for(id).is_empty()
                || !self.state.git.conflicts_for_tab(id).is_empty()
        });
        if let Some(r) = self.state.shell.set_status_git(StatusGit::default()) {
            win.invalidate(Some(r));
        }
        self.sync_git_watch(false, None);
        if let Some(sc) = self.state.source_control.as_mut() {
            sc.reset_for_workspace();
        }
        let closed_bp = self.state.branch_picker.take().is_some();
        let closed_sp = self.state.stash_picker.take().is_some();
        self.state.sc_menu_entry = None;
        self.state.sc_mouse_down = false;
        let ws_root = self
            .state
            .ws
            .workspace
            .as_ref()
            .filter(|ws| !ws.root_missing)
            .map(|ws| ws.tree.root_path().to_path_buf());
        let req = self
            .state
            .git
            .reset_workspace(ws_root, self.state.settings.git_status);
        self.sync_source_control();
        if closed_bp || closed_sp {
            win.invalidate(None);
        } else if (had_status || self.state.shell.is_source_control_visible())
            && let Some(r) = self.state.shell.tree_rect()
        {
            win.invalidate(Some(r));
        }
        if active_diff_closed {
            self.after_active_changed_inner(win, false);
        } else {
            if !closed_diffs.is_empty() {
                self.tabs_changed(win);
            }
            self.sync_active_conflicts(win);
            if had_active_overlay {
                win.invalidate(Some(self.state.shell.current_layout().editor));
            }
        }
        if let Some(req) = req {
            self.submit_git(win, req.into_job());
        }
    }

    /// 保存・ツリー操作・監視通知からの 200 ms ワンショットデバウンスタイマーを予約する。
    pub(crate) fn arm_git_debounce(&mut self, win: &dyn Window, dot_git_event: bool) {
        if self.state.shell.term_only()
            || !self.state.settings.git_status
            || self
                .state
                .ws
                .workspace
                .as_ref()
                .is_none_or(|w| w.root_missing)
        {
            return;
        }
        if self
            .state
            .git
            .should_arm_debounce(self.state.settings.git_status, dot_git_event)
        {
            win.set_timer(TIMER_GIT_REFRESH, GIT_DEBOUNCE_MS);
        }
    }

    /// 手動または畳み込み再発行による Git 状態の更新を実行する。
    fn dispatch_git_refresh(&mut self, win: &dyn Window, manual: bool) {
        if self.state.shell.term_only() {
            return;
        }
        if self.state.git.disarm_debounce() {
            win.kill_timer(TIMER_GIT_REFRESH);
        }
        match self
            .state
            .git
            .request_refresh(manual, self.state.settings.git_status)
        {
            RefreshAction::Dispatch(req) => self.submit_git(win, req.into_job()),
            RefreshAction::Notice(id, text) => self.state.shell.show_notice_timed(
                win,
                Notice {
                    id,
                    text: text.to_owned(),
                    warning: false,
                },
                NOTICE_MS,
            ),
            RefreshAction::Coalesced | RefreshAction::None => {}
        }
    }

    /// アクティブタブのガター行差分（`Job::GitDiff`）が必要なら `Lane::Git` へ依頼する。
    fn request_active_git_diff(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() || !self.state.settings.git_status {
            return;
        }
        let Some(tab) = self.state.tabs.active() else {
            return;
        };
        let id = tab.id;
        let doc_rev = tab_doc_rev(tab);
        let byte_len = tab.editor.buffer.len();
        let path = tab.path.clone();
        let had_hunks = !self.state.git.hunks_for(id).is_empty();
        let req =
            self.state
                .git
                .plan_diff(id, path.as_deref(), doc_rev, byte_len, &*self.state.paths);
        if had_hunks && self.state.git.hunks_for(id).is_empty() {
            win.invalidate(Some(self.state.shell.current_layout().editor));
        }
        if let Some(req) = req {
            self.submit_git(win, req.into_job());
        }
    }

    fn on_git_status_done(
        &mut self,
        win: &dyn Window,
        repo_gen: u64,
        manual: bool,
        outcome: GitStatusOutcome,
        runner_calls: u64,
    ) {
        let update = self.state.git.on_status_done(
            repo_gen,
            manual,
            outcome,
            runner_calls,
            &*self.state.paths,
        );
        let GitStatusUpdate::Updated {
            repaint_tree,
            repaint_editor,
            status_git,
            need_diff,
            git_dir_external,
            notice,
            retrigger,
            retrigger_manual,
        } = update
        else {
            return;
        };
        self.sync_source_control();
        if let Some(r) = self.state.shell.set_status_git(status_git) {
            win.invalidate(Some(r));
        }
        if (repaint_tree || self.state.shell.is_source_control_visible())
            && let Some(r) = self.state.shell.tree_rect()
        {
            win.invalidate(Some(r));
        }
        if repaint_editor {
            win.invalidate(Some(self.state.shell.current_layout().editor));
        }
        let git_active = self.state.git.status().is_some();
        self.sync_git_watch(git_active, git_dir_external.as_deref());
        if let Some((id, text)) = notice {
            self.state.shell.show_notice_timed(
                win,
                Notice {
                    id,
                    text: text.to_owned(),
                    warning: false,
                },
                NOTICE_MS,
            );
        }
        if need_diff {
            self.request_active_git_diff(win);
        }
        if retrigger {
            self.dispatch_git_refresh(win, retrigger_manual);
        }
    }

    fn on_git_diff_done(
        &mut self,
        win: &dyn Window,
        repo_gen: u64,
        tab: TabId,
        doc_rev: u64,
        hunks: Option<Vec<ulide_core::git::DiffHunk>>,
        runner_calls: u64,
    ) {
        // 既に閉じたタブや保存・再読み込みで版が進んだタブには古いハンクを載せない（呼び出し回数のみ計上）。
        let valid = self
            .state
            .tabs
            .get(tab)
            .is_some_and(|t| tab_doc_rev(t) == doc_rev);
        let hunks = valid.then_some(hunks).flatten();
        if self
            .state
            .git
            .on_diff_done(repo_gen, tab, doc_rev, hunks, runner_calls)
            && self.state.tabs.active_id() == Some(tab)
        {
            win.invalidate(Some(self.state.shell.current_layout().editor));
        }
    }

    /// 次／前の変更箇所へカーソルを移動する（0 件なら I-402 を 5 秒表示：FR-012）。
    /// 仮想差分タブ上ではハンクヘッダ行（`@@ ... @@`）を循環移動する（単位 #22）。
    fn jump_git_change(&mut self, next: bool, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        let Some(tab) = self.state.tabs.active() else {
            return;
        };
        let cur_line = tab.editor.buffer.line_of(tab.editor.sel.head);
        let target = if let Some(diff) = &tab.diff_view {
            jump_line_list(&diff.hunk_lines, cur_line, next)
        } else {
            self.state.git.jump_change(tab.id, cur_line, next)
        };
        match target {
            Some(line) => {
                if self.state.shell.focus() != Area::Editor {
                    self.state.shell.set_focus(Area::Editor);
                    win.invalidate(None);
                    tree_ops::check_blur(self, win);
                }
                self.edit(EditCmd::GotoLine { line, col: Some(0) }, win);
                win.invalidate(Some(self.state.shell.current_layout().editor));
            }
            None => self.show_git_notice(win, messages::NOTICE_I402, messages::I402_TEXT),
        }
    }

    /// アクティブファイルの HEAD とのユニファイド差分を仮想差分タブで表示する（Ctrl+Shift+D：単位 #22）。
    fn show_git_diff(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        let Some(tab) = self.state.tabs.active() else {
            return;
        };
        let plan = self.state.git.plan_unified_diff(
            self.state.settings.git_status,
            tab,
            &*self.state.paths,
        );
        match plan {
            UnifiedPlan::Dispatch(job) => self.submit_git(win, job),
            UnifiedPlan::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_git_diff_unified_done(
        &mut self,
        win: &dyn Window,
        (req, repo_gen): (u64, u64),
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        warn_unsaved: bool,
        result: Result<UnifiedDiff, GitError>,
    ) {
        let Some(outcome) = self.state.git.on_unified_diff_done(
            req,
            repo_gen,
            source_path,
            repo_rel,
            scope,
            warn_unsaved,
            result,
        ) else {
            return;
        };
        match outcome {
            UnifiedOutcome::OpenDiff {
                source_path,
                repo_rel,
                scope,
                text,
                line_kinds,
                hunk_lines,
                truncated,
                warn_unsaved,
            } => {
                self.save_active_view();
                let id = self.state.tabs.open_or_update_diff(
                    source_path,
                    repo_rel,
                    scope,
                    &text,
                    line_kinds,
                    hunk_lines,
                    truncated,
                );
                win.shaper()
                    .forget_owner(ulide_platform::ui::layout_owner::text_owner(id.0));
                if self.state.shell.focus() != Area::Editor {
                    self.state.shell.set_focus(Area::Editor);
                    win.invalidate(None);
                    tree_ops::check_blur(self, win);
                }
                self.after_active_changed_inner(win, false);
                if warn_unsaved {
                    self.show_git_notice(win, messages::NOTICE_I406, messages::I406_TEXT);
                }
            }
            UnifiedOutcome::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    /// 次／前のマージコンフリクト箇所へ移動する（Alt+F7 / Shift+Alt+F7：単位 #22）。
    fn jump_git_conflict(&mut self, next: bool, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        if !self.state.settings.git_status {
            self.show_git_notice(win, messages::NOTICE_I403, messages::I403_TEXT);
            return;
        }
        let Some(tab) = self.state.tabs.active() else {
            return;
        };
        let id = tab.id;
        let cur_line = tab.editor.buffer.line_of(tab.editor.sel.head);
        if self.state.git.sync_conflicts_for_tab(true, tab) {
            win.invalidate(Some(self.state.shell.current_layout().editor));
        }
        match self.state.git.jump_conflict(id, cur_line, next) {
            Some(line) => {
                if self.state.shell.focus() != Area::Editor {
                    self.state.shell.set_focus(Area::Editor);
                    win.invalidate(None);
                    tree_ops::check_blur(self, win);
                }
                self.edit(EditCmd::GotoLine { line, col: Some(0) }, win);
                win.invalidate(Some(self.state.shell.current_layout().editor));
            }
            None => self.show_git_notice(win, messages::NOTICE_I408, messages::I408_TEXT),
        }
    }

    /// カーソル位置のマージコンフリクトを 1 操作で簡易解決する（自動保存はしない：単位 #22）。
    fn resolve_git_conflict(&mut self, choice: ConflictChoice, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        if !self.state.settings.git_status {
            self.show_git_notice(win, messages::NOTICE_I403, messages::I403_TEXT);
            return;
        }
        let Some(tab) = self.state.tabs.active() else {
            return;
        };
        if tab.editor.read_only {
            self.notify_read_only(win);
            return;
        }
        let id = tab.id;
        let cur_line = tab.editor.buffer.line_of(tab.editor.sel.head);
        if self.state.git.sync_conflicts_for_tab(true, tab) {
            win.invalidate(Some(self.state.shell.current_layout().editor));
        }
        let Some(block) = self.state.git.conflict_at(id, cur_line) else {
            self.show_git_notice(win, messages::NOTICE_I409, messages::I409_TEXT);
            return;
        };
        let (start, end, replacement) = resolve_conflict_edit(&tab.editor.buffer, &block, choice);
        if self.state.shell.focus() != Area::Editor {
            self.state.shell.set_focus(Area::Editor);
            win.invalidate(None);
            tree_ops::check_blur(self, win);
        }
        self.edit_tab_inner(id, win, true, true, |v, e, _| {
            v.edit_with(e, win, |e| {
                e.apply_replace_range(start, end, &replacement, Instant::now())
            })
        });
    }

    /// アクティブファイルの変更破棄を確認ダイアログ（C-011）付きで開始する（単位 #22）。
    fn discard_git_file(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() || self.has_dialog(messages::GIT_DISCARD_CONFIRM_TAG) {
            return;
        }
        let Some(tab) = self.state.tabs.active() else {
            return;
        };
        match self
            .state
            .git
            .plan_discard(self.state.settings.git_status, tab, &*self.state.paths)
        {
            DiscardPlan::Confirm(target) => {
                let spec = messages::c011_task(&target.file_name, target.dirty);
                let req = DialogRequest::Task {
                    spec,
                    tag: messages::GIT_DISCARD_CONFIRM_TAG,
                };
                self.request_dialog(win, req, Some("C-011"), None, &target.file_name);
            }
            DiscardPlan::Notice(id, text) => self.show_git_notice(win, id, text),
            DiscardPlan::Busy => {}
        }
    }

    fn on_git_discard_done(
        &mut self,
        win: &dyn Window,
        req: u64,
        repo_gen: u64,
        tab_id: TabId,
        path: PathBuf,
        result: Result<Box<Loaded>, GitError>,
    ) {
        let Some(outcome) = self
            .state
            .git
            .on_discard_done(req, repo_gen, tab_id, path, result)
        else {
            return;
        };
        self.sync_source_control();
        if self.state.shell.is_source_control_visible()
            && let Some(r) = self.state.shell.tree_rect()
        {
            win.invalidate(Some(r));
        }
        match outcome {
            DiscardOutcome::Succeeded {
                tab_id,
                path,
                file_name,
                loaded,
            } => {
                let target_matches = tab_id != TabId(0)
                    && self
                        .state
                        .tabs
                        .get(tab_id)
                        .is_some_and(|t| t.path.as_deref() == Some(path.as_path()));
                let target_active = target_matches && self.state.tabs.active_id() == Some(tab_id);
                if target_matches {
                    if target_active {
                        self.save_active_view();
                    }
                    if self.state.tabs.reload(tab_id, *loaded).is_some() {
                        self.state.git.invalidate_tab(tab_id);
                        self.state.external.close_tab(tab_id);
                        win.shaper()
                            .forget_owner(ulide_platform::ui::layout_owner::text_owner(tab_id.0));
                        let out = self.state.recovery.on_saved(tab_id, &self.state.tabs);
                        self.apply_recovery(out, win);
                        if target_active {
                            self.after_active_changed_inner(win, false);
                            self.state.view.set_highlighter_changed(win);
                        } else {
                            self.sync_conflicts_for(tab_id, win);
                        }
                    }
                }

                let prev_active = self.state.tabs.active_id();
                let closed_diffs = self.state.tabs.close_diff_for_source(&path);
                let diff_was_active = prev_active.is_some_and(|id| closed_diffs.contains(&id));
                for &diff_id in &closed_diffs {
                    self.cleanup_closed_diff_tab(diff_id, win);
                }
                if diff_was_active {
                    self.after_active_changed_inner(win, false);
                }

                self.tabs_changed(win);
                self.sync_status(win);
                self.show_git_notice(win, messages::NOTICE_I411, &messages::i411(&file_name));
                self.dispatch_git_refresh(win, false);
            }
            DiscardOutcome::Failed { file_name } => {
                let req = DialogRequest::Task {
                    spec: messages::e403_task(&file_name),
                    tag: messages::GIT_DISCARD_ERROR_TAG,
                };
                self.request_dialog(win, req, Some("E-403"), None, &file_name);
            }
        }
    }

    // ---- ソース管理パネル・ブランチ切替・Git 基本操作（単位 #23）---------------------------

    fn workspace_root_opt(&self) -> Option<&Path> {
        self.state
            .ws
            .workspace
            .as_ref()
            .filter(|w| !w.root_missing)
            .map(|w| w.tree.root_path())
    }

    /// ソース管理パネルが生成済みの場合のみ Git 状態・ビジー状態・レイアウトを同期する（未生成なら作らない）。
    fn sync_source_control(&mut self) {
        let Some(sc) = self.state.source_control.as_mut() else {
            return;
        };
        if let Some(t) = self.state.shell.tree_rect() {
            sc.layout(RectDip {
                x: t.x + VIEW_INSET,
                y: t.y + VIEW_INSET,
                w: (t.w - 2.0 * VIEW_INSET).max(0.0),
                h: (t.h - 2.0 * VIEW_INSET).max(0.0),
            });
        }
        let ws_open = self
            .state
            .ws
            .workspace
            .as_ref()
            .is_some_and(|w| !w.root_missing);
        if !self.state.settings.git_status {
            sc.set_empty_state(ScEmptyState::Disabled);
        } else if !ws_open {
            sc.set_empty_state(ScEmptyState::NoWorkspace);
        } else {
            match self.state.git.availability() {
                GitAvailability::Disabled => sc.set_empty_state(ScEmptyState::Disabled),
                GitAvailability::NotARepo => sc.set_empty_state(ScEmptyState::NotARepo),
                GitAvailability::NotInstalled => sc.set_empty_state(ScEmptyState::NotInstalled),
                GitAvailability::Active => sc.set_status(
                    self.state.git.branch_label(),
                    self.state.git.changes().to_vec(),
                ),
                GitAvailability::Idle => {
                    if self.state.git.status().is_some() {
                        sc.set_status(
                            self.state.git.branch_label(),
                            self.state.git.changes().to_vec(),
                        );
                    } else {
                        sc.set_status(String::new(), Vec::new());
                    }
                }
            }
        }
        sc.set_busy(self.state.git.is_write_busy());
    }

    /// ソース管理パネルを表示してフォーカスする（初回のみ `SourceControlView` を生成）。
    fn open_source_control(&mut self, win: &dyn Window, sub_focus: ScFocus) {
        if self.state.shell.term_only() {
            return;
        }
        if self.state.tree_view.is_editing()
            && let Some(a) = self.state.tree_view.commit_on_blur()
        {
            workspace_flow::on_tree_action(self, win, a);
        }
        if !self.state.shell.panels().tree_visible {
            self.state.shell.apply(&Command::ViewToggleTree);
        }
        self.state
            .shell
            .set_sidebar_mode(SidebarMode::SourceControl);
        self.state
            .source_control
            .get_or_insert_with(SourceControlView::new);
        self.sync_view_rect();
        self.sync_source_control();
        if let Some(sc) = self.state.source_control.as_mut() {
            sc.set_sub_focus(sub_focus);
        }
        self.state.shell.set_focus(Area::Tree);
        self.update_status();
        find_flow::after_focus_change(self, win);
        win.invalidate(None);
        self.sync_ime(win);
    }

    /// ファイルツリーを表示してフォーカスする（Ctrl+Shift+E）。
    fn open_explorer_sidebar(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        if !self.state.shell.panels().tree_visible {
            self.state.shell.apply(&Command::ViewToggleTree);
        }
        self.state.shell.set_sidebar_mode(SidebarMode::Explorer);
        self.state.shell.set_focus(Area::Tree);
        self.sync_view_rect();
        self.update_status();
        find_flow::after_focus_change(self, win);
        win.invalidate(None);
        self.sync_ime(win);
    }

    fn apply_git_write_plan(&mut self, win: &dyn Window, plan: WritePlan) {
        match plan {
            WritePlan::Dispatch(job) => {
                self.submit_git(win, job);
                self.sync_source_control();
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
            }
            WritePlan::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    fn close_all_git_diffs(&mut self, win: &dyn Window) {
        let prev_active = self.state.tabs.active_id();
        let closed_diffs = self.state.tabs.close_all_diffs();
        let active_diff_closed = prev_active.is_some_and(|id| closed_diffs.contains(&id));
        for &id in &closed_diffs {
            self.cleanup_closed_diff_tab(id, win);
        }
        if active_diff_closed {
            self.after_active_changed_inner(win, false);
        } else if !closed_diffs.is_empty() {
            self.tabs_changed(win);
        }
    }

    fn toggle_branch_picker(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        if self.state.branch_picker.is_some() {
            self.close_branch_picker(win, true);
            self.sync_ime(win);
            return;
        }
        match self.state.git.plan_list_branches() {
            BranchesPlan::Notice(id, text) => self.show_git_notice(win, id, text),
            BranchesPlan::Dispatch(job) => {
                workspace_flow::close_quick_open(self, win, true);
                goto_flow::close(self, win, true);
                self.close_stash_picker(win, false);
                if self.state.view.is_composing() {
                    win.ime().complete();
                }
                self.submit_git(win, job);
                let mut bp = BranchPicker::open(self.state.shell.focus());
                let top = self.state.shell.current_layout().editor.y;
                bp.layout(win.client_size(), top);
                self.state.branch_picker = Some(bp);
                win.invalidate(None);
                self.sync_ime(win);
            }
        }
    }

    fn close_branch_picker(&mut self, win: &dyn Window, restore: bool) {
        let Some(bp) = self.state.branch_picker.take() else {
            return;
        };
        if restore {
            self.state.shell.set_focus(bp.prev_area());
        }
        win.invalidate(None);
    }

    fn handle_bp_action(&mut self, win: &dyn Window, action: BranchPickerAction) {
        match action {
            BranchPickerAction::Close | BranchPickerAction::CloseAndPass => {
                self.close_branch_picker(win, true);
            }
            BranchPickerAction::Switch(name) => {
                self.close_branch_picker(win, true);
                let plan = self.state.git.plan_switch_branch(&name);
                self.apply_git_write_plan(win, plan);
            }
            BranchPickerAction::Create(name) => {
                self.close_branch_picker(win, true);
                let plan = self.state.git.plan_create_branch(&name);
                self.apply_git_write_plan(win, plan);
            }
        }
    }

    fn bp_key(&mut self, win: &dyn Window, e: &KeyEvent) -> bool {
        if self.state.branch_picker.is_none() {
            return false;
        }
        if (e.alt && e.vk == ulide_ui::keymap::vk::F4) || e.vk == ulide_ui::keymap::vk::F6 {
            return false;
        }
        let before = self.state.branch_picker.as_ref().map(BranchPicker::rect);
        let action = self
            .state
            .branch_picker
            .as_mut()
            .and_then(|bp| bp.on_key(e, win.clipboard()));
        if let Some(r) = before {
            win.invalidate(Some(r));
        }
        if let Some(r) = self.state.branch_picker.as_ref().map(BranchPicker::rect) {
            win.invalidate(Some(r));
        }
        if let Some(action) = action {
            self.handle_bp_action(win, action);
        }
        true
    }

    fn bp_char(&mut self, win: &dyn Window, text: &str) -> bool {
        let Some(bp) = self.state.branch_picker.as_mut() else {
            return false;
        };
        let before = bp.rect();
        if bp.on_char(text) {
            win.invalidate(Some(before));
            win.invalidate(Some(bp.rect()));
        }
        true
    }

    fn bp_ime(&mut self, win: &dyn Window, ev: &ImeEvent) -> bool {
        let Some(bp) = self.state.branch_picker.as_mut() else {
            return false;
        };
        let before = bp.rect();
        if bp.on_ime(ev) {
            win.invalidate(Some(before));
            win.invalidate(Some(bp.rect()));
        }
        true
    }

    fn bp_mouse(&mut self, win: &dyn Window, e: &MouseEvent) -> bool {
        let Some(bp) = self.state.branch_picker.as_mut() else {
            return false;
        };
        let before = bp.rect();
        let inside = bp.contains(e.pos) || bp.is_dragging();
        let action = bp.on_mouse(e, win.shaper());
        match action {
            Some(BranchPickerAction::CloseAndPass) => {
                win.invalidate(Some(before));
                self.close_branch_picker(win, true);
                false
            }
            Some(action) => {
                win.invalidate(Some(before));
                self.handle_bp_action(win, action);
                true
            }
            None => {
                if inside {
                    win.invalidate(Some(before));
                    if let Some(bp) = self.state.branch_picker.as_ref() {
                        win.invalidate(Some(bp.rect()));
                    }
                }
                inside
            }
        }
    }

    // ---- リモート同期・Stash・ファイル履歴・Blame（単位 #24）-----------------------------

    fn run_git_remote_sync(&mut self, win: &dyn Window, kind: RemoteSyncKind) {
        if self.state.shell.term_only() {
            return;
        }
        match self
            .state
            .git
            .plan_remote_sync(kind, self.state.settings.git_status)
        {
            WritePlan::Dispatch(job) => {
                self.submit_git(win, job);
                self.sync_source_control();
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
                let progress = match kind {
                    RemoteSyncKind::Fetch => messages::I423_FETCHING,
                    RemoteSyncKind::Pull => messages::I423_PULLING,
                    RemoteSyncKind::Push => messages::I423_PUSHING,
                };
                self.show_git_notice(win, messages::NOTICE_I423, progress);
            }
            WritePlan::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    fn toggle_stash_picker(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        if self.state.stash_picker.is_some() {
            self.close_stash_picker(win, true);
            self.sync_ime(win);
            return;
        }
        match self
            .state
            .git
            .plan_list_stashes(self.state.settings.git_status)
        {
            StashesPlan::Notice(id, text) => self.show_git_notice(win, id, text),
            StashesPlan::Dispatch(job) => {
                workspace_flow::close_quick_open(self, win, true);
                goto_flow::close(self, win, true);
                self.close_branch_picker(win, false);
                if self.state.view.is_composing() {
                    win.ime().complete();
                }
                self.submit_git(win, job);
                let mut sp =
                    StashPicker::open(self.state.shell.focus(), self.state.git.can_save_stash());
                let top = self.state.shell.current_layout().editor.y;
                sp.layout(win.client_size(), top);
                self.state.stash_picker = Some(sp);
                win.invalidate(None);
                self.sync_ime(win);
            }
        }
    }

    fn close_stash_picker(&mut self, win: &dyn Window, restore: bool) {
        let Some(sp) = self.state.stash_picker.take() else {
            return;
        };
        self.state.git.cancel_stashes();
        if restore {
            self.state.shell.set_focus(sp.prev_area());
        }
        win.invalidate(None);
    }

    fn handle_stash_picker_action(&mut self, win: &dyn Window, action: StashPickerAction) {
        let enabled = self.state.settings.git_status;
        match action {
            StashPickerAction::Close | StashPickerAction::CloseAndPass => {
                self.close_stash_picker(win, true);
            }
            StashPickerAction::Save(msg) => {
                self.close_stash_picker(win, true);
                let plan = self.state.git.plan_stash_push(msg, enabled);
                self.apply_git_write_plan(win, plan);
            }
            StashPickerAction::Apply(stash_ref) => {
                self.close_stash_picker(win, true);
                let plan = self.state.git.plan_stash_apply(&stash_ref, enabled);
                self.apply_git_write_plan(win, plan);
            }
            StashPickerAction::Pop(stash_ref) => {
                self.close_stash_picker(win, true);
                let plan = self.state.git.plan_stash_pop(&stash_ref, enabled);
                self.apply_git_write_plan(win, plan);
            }
            StashPickerAction::Drop { stash_ref, message } => {
                self.close_stash_picker(win, true);
                if self.has_dialog(messages::GIT_STASH_CONFIRM_TAG) {
                    return;
                }
                match self
                    .state
                    .git
                    .begin_stash_drop_confirm(stash_ref, message, enabled)
                {
                    Ok((r, m)) => {
                        let spec = messages::c012_stash_drop_task(&r, &m);
                        let req = DialogRequest::Task {
                            spec,
                            tag: messages::GIT_STASH_CONFIRM_TAG,
                        };
                        self.request_dialog(win, req, Some("C-012"), None, &r);
                    }
                    Err((id, text)) => self.show_git_notice(win, id, text),
                }
            }
        }
    }

    fn sp_key(&mut self, win: &dyn Window, e: &KeyEvent) -> bool {
        if self.state.stash_picker.is_none() {
            return false;
        }
        if (e.alt && e.vk == ulide_ui::keymap::vk::F4) || e.vk == ulide_ui::keymap::vk::F6 {
            return false;
        }
        let before = self.state.stash_picker.as_ref().map(StashPicker::rect);
        let action = self
            .state
            .stash_picker
            .as_mut()
            .and_then(|sp| sp.on_key(e, win.clipboard()));
        if let Some(r) = before {
            win.invalidate(Some(r));
        }
        if let Some(r) = self.state.stash_picker.as_ref().map(StashPicker::rect) {
            win.invalidate(Some(r));
        }
        if let Some(action) = action {
            self.handle_stash_picker_action(win, action);
        }
        true
    }

    fn sp_char(&mut self, win: &dyn Window, text: &str) -> bool {
        let Some(sp) = self.state.stash_picker.as_mut() else {
            return false;
        };
        let before = sp.rect();
        if sp.on_char(text) {
            win.invalidate(Some(before));
            win.invalidate(Some(sp.rect()));
        }
        true
    }

    fn sp_ime(&mut self, win: &dyn Window, ev: &ImeEvent) -> bool {
        let Some(sp) = self.state.stash_picker.as_mut() else {
            return false;
        };
        let before = sp.rect();
        if sp.on_ime(ev) {
            win.invalidate(Some(before));
            win.invalidate(Some(sp.rect()));
        }
        true
    }

    fn sp_mouse(&mut self, win: &dyn Window, e: &MouseEvent) -> bool {
        let Some(sp) = self.state.stash_picker.as_mut() else {
            return false;
        };
        let before = sp.rect();
        let inside = sp.contains(e.pos) || sp.is_dragging();
        let action = sp.on_mouse(e, win.shaper());
        match action {
            Some(StashPickerAction::CloseAndPass) => {
                win.invalidate(Some(before));
                self.close_stash_picker(win, true);
                false
            }
            Some(action) => {
                win.invalidate(Some(before));
                self.handle_stash_picker_action(win, action);
                true
            }
            None => {
                if inside {
                    win.invalidate(Some(before));
                    if let Some(sp) = self.state.stash_picker.as_ref() {
                        win.invalidate(Some(sp.rect()));
                    }
                }
                inside
            }
        }
    }

    fn show_git_file_history(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        match self.state.git.plan_file_history(
            self.state.tabs.active(),
            self.state.settings.git_status,
            &*self.state.paths,
        ) {
            UnifiedPlan::Dispatch(job) => self.submit_git(win, job),
            UnifiedPlan::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    fn show_git_blame(&mut self, win: &dyn Window) {
        if self.state.shell.term_only() {
            return;
        }
        match self.state.git.plan_blame(
            self.state.tabs.active(),
            self.state.settings.git_status,
            &*self.state.paths,
        ) {
            UnifiedPlan::Dispatch(job) => self.submit_git(win, job),
            UnifiedPlan::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    fn try_open_commit_at_cursor(&mut self, win: &dyn Window) -> bool {
        if self.state.shell.term_only() {
            return false;
        }
        let Some((source_path, repo_rel, oid)) = self.state.tabs.active().and_then(|tab| {
            let diff = tab.diff_view.as_ref()?;
            if !diff.scope.supports_commit_drilldown() {
                return None;
            }
            let line = tab.editor.cursor_line_col().0;
            let oid = diff
                .line_oids
                .get(line)
                .copied()
                .unwrap_or(CommitOid::EMPTY);
            Some((diff.source_path.clone(), diff.repo_rel.clone(), oid))
        }) else {
            return false;
        };
        match self.state.git.plan_commit_diff(
            source_path,
            repo_rel,
            oid,
            self.state.settings.git_status,
        ) {
            UnifiedPlan::Dispatch(job) => self.submit_git(win, job),
            UnifiedPlan::Notice(id, text) => self.show_git_notice(win, id, text),
        }
        true
    }

    /// ソース管理パネルへフォーカスがあるときのキー前処理（`Shell::on_key_down` より前）。
    fn sc_key(&mut self, win: &dyn Window, e: &KeyEvent) -> bool {
        if self.state.shell.focus() != Area::Tree || !self.state.shell.is_source_control_visible() {
            return false;
        }
        let Some(sc) = self.state.source_control.as_ref() else {
            return false;
        };
        let take = match sc.sub_focus() {
            ScFocus::CommitInput => {
                e.composing
                    || sc.is_composing()
                    || !is_sc_input_shell_key(e, self.state.shell.chord_pending())
            }
            ScFocus::List => is_sc_list_direct_key(e),
        };
        if !take {
            return false;
        }
        let action = self
            .state
            .source_control
            .as_mut()
            .and_then(|sc| sc.on_key(e, win.clipboard()));
        if let Some(r) = self.state.shell.tree_rect() {
            win.invalidate(Some(r));
        }
        if let Some(action) = action {
            self.handle_sc_action(win, action);
        }
        true
    }

    fn handle_sc_action(&mut self, win: &dyn Window, action: ScAction) {
        match action {
            ScAction::SwitchToExplorer => self.open_explorer_sidebar(win),
            ScAction::Refresh => self.dispatch_git_refresh(win, true),
            ScAction::Pull => self.run_git_remote_sync(win, RemoteSyncKind::Pull),
            ScAction::Push => self.run_git_remote_sync(win, RemoteSyncKind::Push),
            ScAction::SwitchBranch => self.toggle_branch_picker(win),
            ScAction::Commit(msg) => {
                let plan = self.state.git.plan_commit(&msg);
                self.apply_git_write_plan(win, plan);
            }
            ScAction::StageFile(repo_rel) => {
                let plan = self.state.git.plan_stage_repo_rel(&repo_rel);
                self.apply_git_write_plan(win, plan);
            }
            ScAction::UnstageFile(repo_rel) => {
                let plan = self.state.git.plan_unstage_repo_rel(&repo_rel);
                self.apply_git_write_plan(win, plan);
            }
            ScAction::StageAll => {
                let plan = self.state.git.plan_stage_all();
                self.apply_git_write_plan(win, plan);
            }
            ScAction::UnstageAll => {
                let plan = self.state.git.plan_unstage_all();
                self.apply_git_write_plan(win, plan);
            }
            ScAction::OpenDiff {
                repo_rel,
                ws_rel,
                scope,
            } => {
                let ws_root = self.workspace_root_opt().map(Path::to_path_buf);
                let dirty = ws_root.as_deref().is_some_and(|root| {
                    let full = join_ws_rel_path(root, &ws_rel);
                    let norm = self.state.paths.normalize(&full).unwrap_or(full);
                    self.state
                        .tabs
                        .find_by_path(&norm, &*self.state.paths)
                        .and_then(|id| self.state.tabs.get(id))
                        .is_some_and(Tab::is_dirty)
                });
                let plan = self.state.git.plan_panel_diff(
                    ws_root.as_deref(),
                    &repo_rel,
                    &ws_rel,
                    scope,
                    dirty,
                    &*self.state.paths,
                );
                match plan {
                    UnifiedPlan::Dispatch(job) => self.submit_git(win, job),
                    UnifiedPlan::Notice(id, text) => self.show_git_notice(win, id, text),
                }
            }
            ScAction::OpenFile(ws_rel) => {
                if let Some(root) = self.workspace_root_opt().map(Path::to_path_buf) {
                    let full = join_ws_rel_path(&root, &ws_rel);
                    let path = self.state.paths.normalize(&full).unwrap_or(full);
                    self.flow_in(FlowIn::CmdOpenPath(path, OpenFrom::Tree), win);
                }
            }
            ScAction::DiscardFile { ws_rel, section } => {
                self.discard_panel_file(win, &ws_rel, section);
            }
            ScAction::FocusEditor => {
                if self.state.shell.focus() != Area::Editor {
                    self.state.shell.set_focus(Area::Editor);
                    self.update_status();
                    win.invalidate(None);
                    self.sync_ime(win);
                }
            }
            ScAction::ContextMenu { pos, entry_idx } => {
                self.open_sc_context_menu(win, pos, entry_idx);
            }
        }
    }

    fn discard_panel_file(&mut self, win: &dyn Window, ws_rel: &str, section: ChangeSection) {
        if self.state.shell.term_only() || self.has_dialog(messages::GIT_DISCARD_CONFIRM_TAG) {
            return;
        }
        let ws_root = self.workspace_root_opt().map(Path::to_path_buf);
        let open_tab = ws_root.as_deref().and_then(|root| {
            let full = join_ws_rel_path(root, ws_rel);
            let norm = self.state.paths.normalize(&full).unwrap_or(full);
            let id = self.state.tabs.find_by_path(&norm, &*self.state.paths)?;
            let dirty = self.state.tabs.get(id).is_some_and(Tab::is_dirty);
            Some((id, dirty))
        });
        match self.state.git.plan_panel_discard(
            ws_root.as_deref(),
            ws_rel,
            section,
            open_tab,
            &*self.state.paths,
        ) {
            DiscardPlan::Confirm(target) => {
                let spec = messages::c011_worktree_task(&target.file_name, target.dirty);
                let req = DialogRequest::Task {
                    spec,
                    tag: messages::GIT_DISCARD_CONFIRM_TAG,
                };
                self.request_dialog(win, req, Some("C-011"), None, &target.file_name);
            }
            DiscardPlan::Notice(id, text) => self.show_git_notice(win, id, text),
            DiscardPlan::Busy => {
                self.show_git_notice(win, messages::NOTICE_I421, messages::I421_TEXT);
            }
        }
    }

    fn open_sc_context_menu(&mut self, win: &dyn Window, pos: PointDip, entry_idx: usize) {
        let Some(entry) = self
            .state
            .source_control
            .as_ref()
            .and_then(|sc| sc.entry(entry_idx))
            .cloned()
        else {
            return;
        };
        let can_diff = entry.section == ChangeSection::Staged
            || (entry.section == ChangeSection::Unstaged && entry.kind != ChangeKind::Untracked);
        let can_open = !entry.is_dir && entry.kind != ChangeKind::Deleted;
        let can_stage = entry.section != ChangeSection::Staged;
        let can_unstage = entry.section == ChangeSection::Staged;
        let can_discard =
            entry.section == ChangeSection::Unstaged && entry.kind != ChangeKind::Untracked;
        let menu = ulide_ui::shell::source_control_context_menu(
            pos,
            can_diff,
            can_open,
            can_stage,
            can_unstage,
            can_discard,
        );
        self.state.tree_popup = Some(ulide_ui::shell::popup_probe("source_control", &menu));
        let menu = self.state.shell.open_source_control_menu(menu);
        self.state.sc_menu_entry = Some(entry_idx);
        win.popup_menu(menu, self.state.shell.menu_style());
    }

    fn apply_sc_menu_item(&mut self, win: &dyn Window, id: u32, entry_idx: usize) {
        let Some(entry) = self
            .state
            .source_control
            .as_ref()
            .and_then(|sc| sc.entry(entry_idx))
            .cloned()
        else {
            return;
        };
        let action = match id {
            x if x == messages::SC_MENU_DIFF.0 => match entry.section {
                ChangeSection::Staged => Some(ScAction::OpenDiff {
                    repo_rel: entry.repo_rel,
                    ws_rel: entry.ws_rel,
                    scope: DiffScope::Staged,
                }),
                ChangeSection::Unstaged if entry.kind != ChangeKind::Untracked => {
                    Some(ScAction::OpenDiff {
                        repo_rel: entry.repo_rel,
                        ws_rel: entry.ws_rel,
                        scope: DiffScope::Unstaged,
                    })
                }
                _ => None,
            },
            x if x == messages::SC_MENU_OPEN.0 => (!entry.is_dir
                && entry.kind != ChangeKind::Deleted)
                .then_some(ScAction::OpenFile(entry.ws_rel)),
            x if x == messages::SC_MENU_STAGE.0 => (entry.section != ChangeSection::Staged)
                .then_some(ScAction::StageFile(entry.repo_rel)),
            x if x == messages::SC_MENU_UNSTAGE.0 => (entry.section == ChangeSection::Staged)
                .then_some(ScAction::UnstageFile(entry.repo_rel)),
            x if x == messages::SC_MENU_DISCARD.0 => Some(ScAction::DiscardFile {
                ws_rel: entry.ws_rel,
                section: entry.section,
            }),
            _ => None,
        };
        if let Some(action) = action {
            self.handle_sc_action(win, action);
        }
    }

    fn on_git_branches_done(
        &mut self,
        win: &dyn Window,
        req: u64,
        repo_gen: u64,
        result: Result<Vec<BranchItem>, GitOpErrorKind>,
    ) {
        let Some(result) = self.state.git.apply_branches(req, repo_gen, result) else {
            return;
        };
        match result {
            Ok(branches) => {
                if let Some(bp) = self.state.branch_picker.as_mut() {
                    let before = bp.rect();
                    bp.set_branches(branches);
                    win.invalidate(Some(before));
                    win.invalidate(Some(bp.rect()));
                }
            }
            Err(GitOpErrorKind::Cancelled) => {
                self.close_branch_picker(win, true);
            }
            Err(err) => {
                self.close_branch_picker(win, true);
                let cause = error_cause_text(err);
                let req = DialogRequest::Task {
                    spec: messages::e405_task(cause),
                    tag: messages::GIT_BRANCH_ERROR_TAG,
                };
                self.request_dialog(win, req, Some("E-405"), None, "");
            }
        }
    }

    fn on_git_stashes_done(
        &mut self,
        win: &dyn Window,
        req: u64,
        repo_gen: u64,
        result: Result<Vec<StashEntry>, GitOpErrorKind>,
    ) {
        let Some(result) = self.state.git.on_stashes_done(req, repo_gen, result) else {
            return;
        };
        match result {
            Ok(stashes) => {
                let can_save = self.state.git.can_save_stash();
                if let Some(sp) = self.state.stash_picker.as_mut() {
                    let before = sp.rect();
                    sp.set_stashes(stashes, can_save);
                    win.invalidate(Some(before));
                    win.invalidate(Some(sp.rect()));
                }
            }
            Err(GitOpErrorKind::Cancelled) => {
                self.close_stash_picker(win, true);
            }
            Err(err) => {
                self.close_stash_picker(win, true);
                let cause = error_cause_text(err);
                let req = DialogRequest::Task {
                    spec: messages::e408_stash_task(cause),
                    tag: messages::GIT_STASH_ERROR_TAG,
                };
                self.request_dialog(win, req, Some("E-408"), None, "");
            }
        }
    }

    fn on_git_file_history_done(
        &mut self,
        win: &dyn Window,
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        result: Result<(Vec<FileLogEntry>, bool), GitError>,
    ) {
        let Some(outcome) =
            self.state
                .git
                .on_file_history_done(req, repo_gen, source_path, repo_rel, result)
        else {
            return;
        };
        match outcome {
            HistoryOutcome::OpenHistory {
                source_path,
                repo_rel,
                text,
                line_oids,
                truncated,
            } => {
                self.save_active_view();
                let id = self.state.tabs.open_or_update_git_view(
                    source_path,
                    repo_rel,
                    DiffScope::History,
                    &text,
                    Vec::new(),
                    Vec::new(),
                    line_oids,
                    truncated,
                );
                win.shaper()
                    .forget_owner(ulide_platform::ui::layout_owner::text_owner(id.0));
                if self.state.shell.focus() != Area::Editor {
                    self.state.shell.set_focus(Area::Editor);
                    win.invalidate(None);
                    tree_ops::check_blur(self, win);
                }
                self.after_active_changed_inner(win, false);
            }
            HistoryOutcome::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_git_blame_done(
        &mut self,
        win: &dyn Window,
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        target_line: usize,
        result: Result<(Vec<BlameLine>, bool), GitError>,
    ) {
        let Some(outcome) =
            self.state
                .git
                .on_blame_done(req, repo_gen, source_path, repo_rel, target_line, result)
        else {
            return;
        };
        match outcome {
            BlameOutcome::OpenBlame {
                source_path,
                repo_rel,
                text,
                line_oids,
                target_line,
                truncated,
            } => {
                self.save_active_view();
                let id = self.state.tabs.open_or_update_git_view(
                    source_path,
                    repo_rel,
                    DiffScope::Blame,
                    &text,
                    Vec::new(),
                    Vec::new(),
                    line_oids,
                    truncated,
                );
                win.shaper()
                    .forget_owner(ulide_platform::ui::layout_owner::text_owner(id.0));
                if self.state.shell.focus() != Area::Editor {
                    self.state.shell.set_focus(Area::Editor);
                    win.invalidate(None);
                    tree_ops::check_blur(self, win);
                }
                self.after_active_changed_inner(win, false);
                let line = self.state.tabs.get(id).map_or(0, |t| {
                    target_line.min(t.editor.buffer.line_count().saturating_sub(1))
                });
                self.edit(EditCmd::GotoLine { line, col: Some(0) }, win);
                win.invalidate(Some(self.state.shell.current_layout().editor));
            }
            BlameOutcome::Notice(id, text) => self.show_git_notice(win, id, text),
        }
    }

    fn on_git_write_done(
        &mut self,
        win: &dyn Window,
        req: u64,
        repo_gen: u64,
        op: GitWriteOp,
        result: Result<(), GitOpErrorKind>,
    ) {
        let Some(outcome) = self.state.git.apply_write_done(req, repo_gen, op, result) else {
            return;
        };
        self.sync_source_control();
        match outcome {
            WriteOutcome::StageOk => {
                self.dispatch_git_refresh(win, false);
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
            }
            WriteOutcome::CommitOk => {
                if let Some(sc) = self.state.source_control.as_mut() {
                    sc.clear_commit_input();
                }
                self.show_git_notice(win, messages::NOTICE_I417, messages::I417_TEXT);
                self.dispatch_git_refresh(win, false);
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
            }
            WriteOutcome::BranchSwitched { name, created } => {
                self.close_all_git_diffs(win);
                if created {
                    self.show_git_notice(win, messages::NOTICE_I419, &messages::i419(&name));
                } else {
                    self.show_git_notice(win, messages::NOTICE_I418, &messages::i418(&name));
                }
                self.dispatch_git_refresh(win, false);
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
            }
            WriteOutcome::RemoteOk(kind) => {
                if kind == RemoteSyncKind::Pull {
                    self.close_all_git_diffs(win);
                }
                let (id, text) = match kind {
                    RemoteSyncKind::Fetch => (messages::NOTICE_I424, messages::I424_TEXT),
                    RemoteSyncKind::Pull => (messages::NOTICE_I425, messages::I425_TEXT),
                    RemoteSyncKind::Push => (messages::NOTICE_I426, messages::I426_TEXT),
                };
                self.show_git_notice(win, id, text);
                self.dispatch_git_refresh(win, false);
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
            }
            WriteOutcome::StashOk(kind) => {
                if matches!(
                    kind,
                    StashOpKind::Push | StashOpKind::Apply | StashOpKind::Pop
                ) {
                    self.close_all_git_diffs(win);
                }
                let (id, text) = match kind {
                    StashOpKind::Push => (messages::NOTICE_I429, messages::I429_TEXT),
                    StashOpKind::Apply => (messages::NOTICE_I430, messages::I430_TEXT),
                    StashOpKind::Pop => (messages::NOTICE_I431, messages::I431_TEXT),
                    StashOpKind::Drop => (messages::NOTICE_I432, messages::I432_TEXT),
                };
                self.show_git_notice(win, id, text);
                self.dispatch_git_refresh(win, false);
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
            }
            WriteOutcome::Failed { op, err } => {
                let cause = error_cause_text(err);
                let refresh_on_fail = matches!(
                    op,
                    GitWriteOp::StashPush { .. }
                        | GitWriteOp::StashApply { .. }
                        | GitWriteOp::StashPop { .. }
                        | GitWriteOp::StashDrop { .. }
                );
                let (tag, code, spec) = match op {
                    GitWriteOp::Commit { .. } => (
                        messages::GIT_COMMIT_ERROR_TAG,
                        "E-404",
                        messages::e404_task(cause),
                    ),
                    GitWriteOp::SwitchBranch { .. } | GitWriteOp::CreateBranch { .. } => (
                        messages::GIT_BRANCH_ERROR_TAG,
                        "E-405",
                        messages::e405_task(cause),
                    ),
                    GitWriteOp::StageFile { .. }
                    | GitWriteOp::StageAll { .. }
                    | GitWriteOp::UnstageFile { .. }
                    | GitWriteOp::UnstageAll { .. } => (
                        messages::GIT_STAGE_ERROR_TAG,
                        "E-406",
                        messages::e406_task(cause),
                    ),
                    GitWriteOp::Fetch => (
                        messages::GIT_REMOTE_ERROR_TAG,
                        "E-407",
                        messages::e407_remote_task("フェッチ", cause),
                    ),
                    GitWriteOp::Pull => (
                        messages::GIT_REMOTE_ERROR_TAG,
                        "E-407",
                        messages::e407_remote_task("プル", cause),
                    ),
                    GitWriteOp::Push => (
                        messages::GIT_REMOTE_ERROR_TAG,
                        "E-407",
                        messages::e407_remote_task("プッシュ", cause),
                    ),
                    GitWriteOp::StashPush { .. }
                    | GitWriteOp::StashApply { .. }
                    | GitWriteOp::StashPop { .. }
                    | GitWriteOp::StashDrop { .. } => (
                        messages::GIT_STASH_ERROR_TAG,
                        "E-408",
                        messages::e408_stash_task(cause),
                    ),
                };
                if refresh_on_fail {
                    self.dispatch_git_refresh(win, false);
                }
                self.request_dialog(win, DialogRequest::Task { spec, tag }, Some(code), None, "");
                if self.state.shell.is_source_control_visible()
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
            }
        }
    }

    pub(crate) fn watch_warning(&mut self, win: &dyn Window, workspace: bool) {
        let rev = if workspace {
            self.state.ws.workspace.as_ref().map(|ws| ws.rev)
        } else {
            None
        };
        if self.state.watch.should_warn(rev) {
            self.state.shell.show_warning(
                win,
                Notice {
                    warning: true,
                    id: messages::NOTICE_W201,
                    text: messages::W201_TEXT.to_string(),
                },
            );
        }
    }

    /// 測定用：最初の描画の後に開くフォルダ（`ULIDE_PERF_WORKSPACE`。M-54：単位 #8）。
    pub fn with_perf_workspace(mut self, path: Option<PathBuf>) -> Self {
        self.state.ws.perf_workspace = path;
        self
    }

    pub(crate) fn with_perf_excludes(mut self, excludes: Vec<String>) -> Self {
        self.state.ws.perf_excludes = excludes;
        self
    }

    fn probe_tab_hash(&self, tab: &ulide_core::tabs::Tab) -> u64 {
        let revision = tab.editor.buffer.revision();
        let mut hashes = self.state.perf_hashes.borrow_mut();
        let entry = hashes
            .entry(tab.id)
            .or_insert_with(|| (revision, tab.editor.buffer.content_hash()));
        if entry.0 != revision {
            *entry = (revision, tab.editor.buffer.content_hash());
        }
        entry.1
    }

    #[cfg(test)]
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// コマンドの有効・無効を決める文脈（メニュー・キー）。タブの状態から毎回作る。
    pub(crate) fn ctx(&self) -> CommandContext {
        let t = &self.state.tabs;
        let (terminal_running, terminal_exited, terminal_count) =
            terminal_flow::ctx_flags(&self.state);
        CommandContext {
            has_tabs: !t.is_empty(),
            active_read_only: t.active().is_some_and(|a| a.editor.read_only),
            active_is_diff: t.active().is_some_and(|a| a.is_diff_view()),
            tab_count: t.len(),
            workspace_open: self.state.ws.workspace.is_some(),
            tree_selection: workspace_flow::tree_selection(self),
            tree_selection_is_file: self
                .state
                .ws
                .workspace
                .as_ref()
                .zip(self.state.tree_view.selected())
                .is_some_and(|(w, id)| w.tree.kind(id) == ulide_core::workspace::NodeKind::File),
            tree_busy: tree_ops::busy(self),
            active_conflict: t.active().is_some_and(|tab| tab.conflict && !tab.missing),
            conflict_busy: t.active_id().is_some_and(|id| self.state.external.busy(id)),
            terminal_running,
            terminal_exited,
            terminal_count,
        }
    }

    /// アクティブな文書の表示用の値（ステータスバー・タイトル）を合わせる。変わったものだけ無効化・設定する
    /// （R-12。`set_status_doc` は同じ値なら何もしない）。`invalidate` が false なら呼び出し側が全体を
    /// 無効化する。タブが無いときのタイトルは製品名だけ（A-006）。タブバーは触らない（`tabs_sync`）。
    pub(crate) fn sync_doc(&mut self, win: &dyn Window, invalidate: bool) {
        let st = &mut self.state;
        // 専用ウィンドウのタイトルは前面のターミナルから決める（ステータスバーは無い：020）
        if st.term_cwd.is_some() {
            terminal_flow::sync_title(st, win);
            return;
        }
        let (doc, title) = match st.tabs.active() {
            Some(t) => {
                let d = t.display();
                let doc = StatusDoc {
                    read_only: d.read_only,
                    dirty: d.is_dirty,
                    eol: d.eol_label,
                    enc: d.encoding_label,
                };
                (doc, d.title)
            }
            None => (StatusDoc::default(), messages::PRODUCT_NAME.to_string()),
        };
        if let Some(r) = st.shell.set_status_doc(doc)
            && invalidate
        {
            win.invalidate(Some(r));
        }
        if title != st.title {
            win.set_title(&title);
            st.title = title;
        }
    }

    /// タブの一覧（表示名・ツールチップ・● ・読み取り専用）とアクティブを `Shell` へ渡し、空状態の表示
    /// （ステータスバーの右側）とタイトル・ステータスの文書の値を合わせる（T013）。`invalidate` が false なら
    /// 呼び出し側が全体を無効化する。表示名の計算は全タブ分（O(n)）なので、タブの追加・閉じる・切り替え・
    /// 名前を付けて保存・未保存の印の変化のときだけ呼ぶ（キー入力ごとには呼ばない：FR-027）。
    fn tabs_sync(&mut self, win: &dyn Window, invalidate: bool) {
        let st = &mut self.state;
        let items: Vec<TabItem> = st
            .tabs
            .iter()
            .zip(st.tabs.display_names())
            .map(|(t, name)| TabItem {
                id: t.id.0,
                name,
                tooltip: t.tooltip(),
                dirty: t.is_dirty(),
                ro: t.editor.read_only,
                has_path: t.path.is_some(),
                missing: t.missing,
                conflict: t.conflict,
            })
            .collect();
        let active = st.tabs.active_id().map(|t| t.0);
        let rects = [
            st.shell.set_tabs(win.shaper(), items, active),
            st.shell.set_doc_visible(!st.tabs.is_empty()),
        ];
        st.tabs_synced = true;
        if invalidate {
            for r in rects.into_iter().flatten() {
                win.invalidate(Some(r));
            }
        }
        self.sync_doc(win, invalidate);
    }

    /// `tabs_sync(win, true)`：変わったところだけ無効化する。
    pub(crate) fn tabs_changed(&mut self, win: &dyn Window) {
        self.tabs_sync(win, true);
        let conflict = self
            .state
            .tabs
            .active()
            .filter(|tab| tab.conflict && !tab.missing)
            .map(|tab| self.state.external.busy(tab.id));
        if self.state.shell.set_conflict_bar(conflict) {
            self.sync_view_rect();
            win.invalidate(None);
        }
    }

    /// `Shell` のエディタ領域に表示領域を合わせる（リサイズ・パネルの開閉・分割線のドラッグの後）。
    pub(crate) fn sync_view_rect(&mut self) {
        // ツリー・ソース管理パネルはツリー領域を 1 DIP 内側に（フォーカス枠を残す：単位 #8 の R-09）
        if let Some(t) = self.state.shell.tree_rect() {
            let inset = RectDip {
                x: t.x + VIEW_INSET,
                y: t.y + VIEW_INSET,
                w: (t.w - 2.0 * VIEW_INSET).max(0.0),
                h: (t.h - 2.0 * VIEW_INSET).max(0.0),
            };
            self.state.tree_view.set_rect(inset);
            if let Some(sc) = self.state.source_control.as_mut() {
                sc.layout(inset);
            }
        }
        let l = *self.state.shell.current_layout();
        let e = l.editor;
        self.state.view.set_rect(RectDip {
            x: e.x + VIEW_INSET,
            y: e.y + VIEW_INSET,
            w: (e.w - 2.0 * VIEW_INSET).max(0.0),
            h: (e.h - 2.0 * VIEW_INSET).max(0.0),
        });
        if let Some(bp) = self.state.branch_picker.as_mut()
            && l.menu.w > 0.0
        {
            bp.layout(
                SizeDip {
                    w: l.menu.w,
                    h: l.status.bottom(),
                },
                e.y,
            );
        }
        if let Some(sp) = self.state.stash_picker.as_mut()
            && l.menu.w > 0.0
        {
            sp.layout(
                SizeDip {
                    w: l.menu.w,
                    h: l.status.bottom(),
                },
                e.y,
            );
        }
        find_flow::layout_bar(&mut self.state); // バーは表示領域の右上に重ねる（SCR-003）
        terminal_flow::sync_body(&mut self.state); // 桁数・行数が変わったら resize（TF30）
    }

    /// ステータスバーのカーソル位置を合わせる（エディタにフォーカスがあるときだけ表示：FR-013。
    /// タブが無いときは出さない）。文字列が変わったときだけステータスバーの矩形を返す。
    fn update_status(&mut self) -> Option<RectDip> {
        let focused = self.state.shell.focus() == Area::Editor;
        let pos = self.state.tabs.active().filter(|_| focused).map(|t| {
            let (l, c) = t.editor.cursor_line_col();
            (l + 1, c + 1)
        });
        self.state.shell.set_status_cursor(pos)
    }

    /// `update_status` ＋ 変わったときだけステータスバーを無効化する。
    fn sync_status(&mut self, win: &dyn Window) {
        if let Some(r) = self.update_status() {
            win.invalidate(Some(r));
        }
    }

    /// 編集コマンドを実行する（スクロール・無効化は `EditorView::apply`）。タブが無ければ何もしない。
    /// 読み取り専用で拒否されたら I-006 を 5 秒出す（FR-010、A-002）。
    /// 検索・置換の `ReplaceRanges` は、読み取り専用の拒否でも I-006 を出さない（部品が無効の表示で
    /// 分かる：F21）。
    pub(crate) fn edit(&mut self, cmd: EditCmd, win: &dyn Window) {
        if let Some(id) = self.state.tabs.active_id() {
            let notify = !matches!(cmd, EditCmd::ReplaceRanges { .. });
            let full_conflict_sync = matches!(
                cmd,
                EditCmd::Undo | EditCmd::Redo | EditCmd::ReplaceRanges { .. }
            );
            self.edit_tab_inner(id, win, notify, full_conflict_sync, |v, e, _| {
                v.apply(e, cmd, win, Instant::now())
            });
        }
    }

    /// タブ `id`（閉じていれば何もしない）に編集 `f` を行い、後始末（`after_edit`）をする。`f` には
    /// 表示の `EditorView`・そのタブの `EditorState`・アクティブなタブか、が渡る（アクティブでないタブへの
    /// IME の確定は表示を通さず直接入れる）。
    fn edit_tab<F>(&mut self, id: TabId, win: &dyn Window, f: F)
    where
        F: FnOnce(&mut EditorView, &mut EditorState, bool) -> Result<EditOutcome, EditRejected>,
    {
        self.edit_tab_inner(id, win, true, false, f);
    }

    /// `edit_tab`。`notify_ro` が false なら読み取り専用の拒否で I-006 を出さない。
    /// `full_conflict_sync` が true ならコンフリクトキャッシュを全同期する（Undo / Redo / 置換 / 簡易解決）。
    fn edit_tab_inner<F>(
        &mut self,
        id: TabId,
        win: &dyn Window,
        notify_ro: bool,
        full_conflict_sync: bool,
        f: F,
    ) where
        F: FnOnce(&mut EditorView, &mut EditorState, bool) -> Result<EditOutcome, EditRejected>,
    {
        let st = &mut self.state;
        let active = st.tabs.active_id() == Some(id);
        let Some(tab) = st.tabs.get_mut(id) else {
            return;
        };
        let was_dirty = tab.is_dirty();
        let before_line = tab.editor.buffer.line_of(tab.editor.sel.range().start);
        let key = (tab.editor.undo.state_id(), tab.editor.buffer.revision());
        let res = f(&mut st.view, &mut tab.editor, active);
        let mut git_overlay_changed = false;
        let git_enabled = !st.shell.term_only() && st.settings.git_status;
        // 構文ハイライトを追従させる（アクティブなら表示の無効化も。そうでなければキャッシュだけ）
        if let Ok(out) = &res {
            if active {
                st.view
                    .after_edit_syntax(&mut tab.highlighter, &tab.editor, out, win);
            } else {
                notify_highlighter(&mut tab.highlighter, tab.editor.buffer.revision(), out);
            }
            if out.lines_delta != 0 {
                let after_line = tab.editor.buffer.line_of(tab.editor.sel.range().start);
                let edit_line = out
                    .changed
                    .as_ref()
                    .map_or_else(|| before_line.min(after_line), |r| r.start);
                git_overlay_changed |= st.git.on_tab_edited(id, edit_line, out.lines_delta);
            }
            if out.text_changed {
                let multi_line_in_place = out
                    .changed
                    .as_ref()
                    .is_some_and(|r| out.lines_delta == 0 && r.end > r.start.saturating_add(1));
                if full_conflict_sync || out.changed.is_none() || multi_line_in_place {
                    git_overlay_changed |= st.git.sync_conflicts_for_tab(git_enabled, tab);
                } else {
                    let after_line = tab.editor.buffer.line_of(tab.editor.sel.range().start);
                    let edit_line = out
                        .changed
                        .as_ref()
                        .map_or_else(|| before_line.min(after_line), |r| r.start);
                    git_overlay_changed |= st.git.on_tab_edited_conflicts(
                        git_enabled,
                        tab,
                        edit_line,
                        out.lines_delta,
                    );
                }
            }
        }
        let after = (tab.editor.undo.state_id(), tab.editor.buffer.revision());
        let dirty_flipped = tab.is_dirty() != was_dirty;
        if git_overlay_changed && active {
            win.invalidate(Some(st.shell.current_layout().editor));
        }
        match res {
            Err(EditRejected::ReadOnly) if notify_ro => self.notify_read_only(win),
            // 内容が変わった編集だけ退避の対象（IME の変換中の更新・読み取り専用の拒否は来ない：A-013）
            Ok(_) if after != key => {
                st.tabs.on_edited(id);
                st.recovery.on_edited(id, st.recovery.now(), win);
            }
            _ => {}
        }
        // 未保存の印（タブの ●）が変わったときだけタブバーを求め直す。それ以外は状態バーの文書の値（改行・
        // 文字コード）だけを、内容が変わったときに求め直す（軽量：キー入力ごとに全タブは作らない：FR-027）
        if dirty_flipped {
            self.tabs_changed(win);
        } else if after != key {
            self.sync_doc(win, true);
        }
        self.sync_status(win);
        // 内容が変わったら検索し直す（バーが開いているときだけ。変わっていなければ O(1)：R-11）
        find_flow::sync(self, win);
    }

    /// 読み取り専用の編集の拒否：I-006 を 5 秒出す（FR-010、A-002）。
    fn notify_read_only(&mut self, win: &dyn Window) {
        let n = Notice {
            warning: false,
            id: messages::NOTICE_I006,
            text: messages::I006_READ_ONLY.to_string(),
        };
        self.state.shell.show_notice_timed(win, n, NOTICE_MS);
    }

    /// コピー：選択があればクリップボードへ。失敗は無視する（FR-008）。タブが無ければ触れない。
    fn clip_copy(&self, win: &dyn Window) {
        if let Some(s) = self.state.tabs.active().and_then(|t| t.editor.copy_text()) {
            self.clip_set(win, &s);
        }
    }

    /// クリップボードへ置く。成功したか。確保の失敗（`Internal`）だけ WARN で記録する（A-010、単位 #5）。
    fn clip_set(&self, win: &dyn Window, s: &str) -> bool {
        match win.clipboard().set_text(s) {
            Ok(()) => true,
            Err(e) => {
                if e.kind == ErrorKind::Internal {
                    self.state.log(
                        Level::Warn,
                        "clipboard",
                        "alloc_failed",
                        Some(e.kind),
                        None,
                        None,
                    );
                }
                false
            }
        }
    }

    /// 切り取り：読み取り専用なら I-006（クリップボードは変えない：A-002）。選択があり、設定に成功した
    /// ときだけ削除する。
    fn clip_cut(&mut self, win: &dyn Window) {
        let Some(t) = self.state.tabs.active() else {
            return;
        };
        if t.editor.read_only {
            return self.notify_read_only(win);
        }
        let id = t.id;
        let Some(s) = t.editor.copy_text() else {
            return;
        };
        if self.clip_set(win, &s) {
            self.edit_tab(id, win, |v, e, _| {
                v.edit_with(e, win, |e| e.cut_commit(Instant::now()))
            });
        }
    }

    /// 貼り付け：読み取り専用なら I-006（クリップボードは読まない）。取得できたテキストだけ入れる。
    fn clip_paste(&mut self, win: &dyn Window) {
        let Some(t) = self.state.tabs.active() else {
            return;
        };
        if t.editor.read_only {
            return self.notify_read_only(win);
        }
        let id = t.id;
        if let Ok(Some(text)) = win.clipboard().get_text() {
            self.edit_tab(id, win, |v, e, _| {
                v.edit_with(e, win, |e| e.paste(&text, Instant::now()))
            });
        }
    }

    /// タブのパスをクリップボードへ（新規タブ・閉じたタブは何もしない：FR-013）。
    fn clip_copy_path(&self, id: TabId, win: &dyn Window) {
        if let Some(p) = self.state.tabs.get(id).and_then(|t| t.path.as_deref()) {
            self.clip_set(win, &p.to_string_lossy());
        }
    }

    /// コマンドを実行する。この単位で中身のないコマンドは何もしない（FR-027）。
    pub fn dispatch(&mut self, cmd: Command, win: &dyn Window) {
        if !cmd.is_available() {
            return;
        }
        let active = self.state.tabs.active_id();
        match cmd {
            Command::AppExit => exit_flow::start(self, win),
            Command::AppSettings => settings_flow::open_dialog(self, win),
            Command::FileNew => self.flow_in(FlowIn::CmdNew, win),
            Command::FileOpen => self.flow_in(FlowIn::CmdOpen, win),
            Command::ConflictKeep | Command::ConflictReload => {
                if let Some(id) = self.state.tabs.active_id() {
                    let effects = if cmd == Command::ConflictKeep {
                        self.state.external.keep(&self.state.tabs, id)
                    } else {
                        self.state.external.reload_from_bar(&self.state.tabs, id)
                    };
                    self.apply_external(win, effects);
                }
            }
            Command::FileSave => {
                if let Some(id) = active
                    && !self.state.tabs.get(id).is_some_and(Tab::is_diff_view)
                {
                    self.flow_in(FlowIn::CmdSave(id, AfterSave::Nothing), win);
                }
            }
            Command::FileSaveAs => {
                if let Some(id) = active
                    && !self.state.tabs.get(id).is_some_and(Tab::is_diff_view)
                {
                    self.flow_in(FlowIn::CmdSaveAs(id, AfterSave::Nothing), win);
                }
            }
            // タブの右クリックメニュー：対象のタブを保存する（アクティブは変えない：FR-023）
            Command::TabSaveId(id) => {
                if !self
                    .state
                    .tabs
                    .get(TabId(id))
                    .is_some_and(Tab::is_diff_view)
                {
                    self.flow_in(FlowIn::CmdSave(TabId(id), AfterSave::Nothing), win);
                }
            }
            Command::TabSaveAsId(id) => {
                if !self
                    .state
                    .tabs
                    .get(TabId(id))
                    .is_some_and(Tab::is_diff_view)
                {
                    self.flow_in(FlowIn::CmdSaveAs(TabId(id), AfterSave::Nothing), win);
                }
            }
            Command::TabClose => {
                if let Some(id) = active {
                    self.start_close(id, win);
                }
            }
            Command::TabCloseId(id) => self.start_close(TabId(id), win),
            Command::TabNext => self.switch_to(win, Tabs::next),
            Command::TabPrev => self.switch_to(win, Tabs::prev),
            Command::TabActivate(id) => self.switch_to(win, |t| t.activate(TabId(id))),
            Command::EditUndo if self.state.shell.focus() != Area::Tree => {
                self.edit(EditCmd::Undo, win);
            }
            Command::EditRedo => self.edit(EditCmd::Redo, win),
            Command::EditSelectAll => self.edit(EditCmd::SelectAll, win),
            // タブが無ければ何もしない（K24、FR-020）
            Command::EditFind if active.is_some() => find_flow::open(self, win, FindMode::Find),
            Command::EditReplace if active.is_some() => {
                find_flow::open(self, win, FindMode::Replace);
            }
            Command::FileOpenFolder => workspace_flow::open_folder(self, win),
            Command::FileQuickOpen => workspace_flow::toggle_quick_open(self, win),
            Command::TreeNewFile
            | Command::TreeNewFolder
            | Command::TreeRename
            | Command::TreeDelete
                if !self.state.shell.is_source_control_visible() && cmd.is_enabled(&self.ctx()) =>
            {
                tree_ops::focus_tree(self, win);
                match cmd {
                    Command::TreeNewFile => tree_ops::begin_create(self, win, EntryKind::File),
                    Command::TreeNewFolder => tree_ops::begin_create(self, win, EntryKind::Dir),
                    Command::TreeRename => tree_ops::begin_rename(self, win),
                    Command::TreeDelete => tree_ops::begin_delete(self, win),
                    _ => unreachable!(),
                }
            }
            Command::TreeOpen
                if !self.state.shell.is_source_control_visible() && cmd.is_enabled(&self.ctx()) =>
            {
                if let Some(id) = self.state.tree_view.selected() {
                    workspace_flow::on_tree_action(self, win, ulide_ui::TreeAction::Open(id));
                }
            }
            Command::TreeCopyPath
                if !self.state.shell.is_source_control_visible() && cmd.is_enabled(&self.ctx()) =>
            {
                if let Some(path) = tree_ops::selected_path(self) {
                    let display = tree_ops::display_path(&path);
                    if self.clip_set(win, &display) {
                        self.state.clipboard_path_len = Some(display.chars().count());
                    }
                }
            }
            Command::EditCopy => self.clip_copy(win),
            Command::EditCut => self.clip_cut(win),
            Command::EditPaste => self.clip_paste(win),
            Command::TabCopyPath(id) => self.clip_copy_path(TabId(id), win),
            Command::ViewToggleTree
            | Command::ViewToggleTerminal
            | Command::ViewResizePanel(_)
            | Command::ViewFocusNext
            | Command::ViewFocusPrev
                if self.state.shell.apply(&cmd) =>
            {
                self.sync_view_rect();
                if cmd == Command::ViewToggleTerminal {
                    terminal_flow::on_toggled(&mut self.state, win); // 表示で未起動なら開く（TF02）
                }
                self.update_status(); // 全体を無効化するので矩形は要らない
                win.invalidate(None);
                tree_ops::check_blur(self, win);
            }
            // ［新しいターミナル］・＋：非表示なら表示してフォーカスをターミナルへ。常に 1 つ加えて前面にする
            Command::TerminalNew if terminal_flow::on_open_command(&mut self.state, win) => {
                self.sync_view_rect();
                self.update_status();
                win.invalidate(None);
                tree_ops::check_blur(self, win);
            }
            // ［ターミナルを閉じる］・タブの ×：実行中なら C-009、そうでなければすぐ閉じる
            // （最後の 1 つならパネルを隠す：TF22・TF23）
            Command::TerminalClose if terminal_flow::on_close_command(&mut self.state, win) => {
                self.sync_view_rect();
                self.update_status();
                tree_ops::check_blur(self, win);
            }
            Command::TerminalCloseId(id)
                if terminal_flow::on_close_id(&mut self.state, win, id) =>
            {
                self.sync_view_rect();
                self.update_status();
                tree_ops::check_blur(self, win);
            }
            // 見出しのタブのクリック：前面を替える（レイアウトは変わらない。IME の位置だけ合わせる）
            Command::TerminalActivate(id)
                if terminal_flow::on_activate(&mut self.state, win, id) =>
            {
                self.sync_ime(win);
            }
            // Ctrl+PageDown／PageUp（ターミナル）：端では反対の端へ。1 つ以下なら何もしない（シェルにも渡らない）
            Command::TerminalNext if terminal_flow::on_next(&mut self.state, win) => {
                self.sync_ime(win);
            }
            Command::TerminalPrev if terminal_flow::on_prev(&mut self.state, win) => {
                self.sync_ime(win);
            }
            // 拡張子から行コメントの記号を決める（無題・未対応の種類は何もしない：R-07）
            Command::EditToggleComment => {
                let token = self
                    .state
                    .tabs
                    .active()
                    .and_then(|t| t.path.as_deref())
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .and_then(ulide_core::editor::lines::comment_token);
                if let Some(token) = token {
                    self.edit(EditCmd::ToggleComment { token }, win);
                }
            }
            // 上下 1 行ずつスクロール（カーソルは動かさない）
            Command::ViewScrollLine(d) => {
                if let Some(tab) = self.state.tabs.active() {
                    self.state
                        .view
                        .scroll_lines(isize::from(d), &tab.editor, win);
                }
            }
            Command::EditGotoLine => goto_flow::toggle(self, win),
            Command::TabReopenClosed => self.reopen_closed_tab(win),
            Command::TerminalCopy => terminal_flow::copy(&mut self.state, win),
            Command::TerminalPaste => terminal_flow::paste_clipboard(&mut self.state, win),
            // 新しいターミナルウィンドウ：依頼を 1 回出すだけ（パネル・フォーカス・タブは変えない：020）
            Command::TerminalNewWindow => terminal_flow::new_window(&mut self.state, win),
            // Git の状態表示・差分ビュー・コンフリクト補助・変更破棄・ソース管理パネル・基本操作（単位 #21・#22・#23）
            Command::ViewSourceControl => self.open_source_control(win, ScFocus::List),
            Command::ViewExplorer => self.open_explorer_sidebar(win),
            Command::GitCommit => self.open_source_control(win, ScFocus::CommitInput),
            Command::GitStageFile => {
                if !self.state.shell.term_only() {
                    let ws_root = self.workspace_root_opt().map(Path::to_path_buf);
                    let plan = self.state.git.plan_stage_active_tab(
                        ws_root.as_deref(),
                        self.state.tabs.active(),
                        &*self.state.paths,
                    );
                    self.apply_git_write_plan(win, plan);
                }
            }
            Command::GitUnstageFile => {
                if !self.state.shell.term_only() {
                    let ws_root = self.workspace_root_opt().map(Path::to_path_buf);
                    let plan = self.state.git.plan_unstage_active_tab(
                        ws_root.as_deref(),
                        self.state.tabs.active(),
                        &*self.state.paths,
                    );
                    self.apply_git_write_plan(win, plan);
                }
            }
            Command::GitStageAll => {
                if !self.state.shell.term_only() {
                    let plan = self.state.git.plan_stage_all();
                    self.apply_git_write_plan(win, plan);
                }
            }
            Command::GitUnstageAll => {
                if !self.state.shell.term_only() {
                    let plan = self.state.git.plan_unstage_all();
                    self.apply_git_write_plan(win, plan);
                }
            }
            Command::GitSwitchBranch => self.toggle_branch_picker(win),
            Command::GitFetch => self.run_git_remote_sync(win, RemoteSyncKind::Fetch),
            Command::GitPull => self.run_git_remote_sync(win, RemoteSyncKind::Pull),
            Command::GitPush => self.run_git_remote_sync(win, RemoteSyncKind::Push),
            Command::GitStash => self.toggle_stash_picker(win),
            Command::GitFileHistory => self.show_git_file_history(win),
            Command::GitBlame => self.show_git_blame(win),
            Command::GitRefresh => self.dispatch_git_refresh(win, true),
            Command::GitNextChange => self.jump_git_change(true, win),
            Command::GitPrevChange => self.jump_git_change(false, win),
            Command::GitShowDiff => self.show_git_diff(win),
            Command::GitNextConflict => self.jump_git_conflict(true, win),
            Command::GitPrevConflict => self.jump_git_conflict(false, win),
            Command::GitAcceptCurrent => self.resolve_git_conflict(ConflictChoice::Current, win),
            Command::GitAcceptIncoming => self.resolve_git_conflict(ConflictChoice::Incoming, win),
            Command::GitAcceptBoth => self.resolve_git_conflict(ConflictChoice::Both, win),
            Command::GitDiscardFile => self.discard_git_file(win),
            _ => {}
        }
        self.close_term_window_if_empty(win);
    }

    /// 専用ウィンドウで、最後のターミナルが無くなったらウィンドウを閉じる（020 R-07）。コマンドと
    /// ダイアログの答えの後の 1 か所。確認（C-009）には答え済みなので、終了の確認（C-002）は重ねない。
    fn close_term_window_if_empty(&mut self, win: &dyn Window) {
        if terminal_flow::window_should_close(&self.state) {
            self.close(win, false);
        }
    }

    /// ワーカーを止めてからウィンドウを閉じる（確認は `exit_flow` が済ませている）。
    /// `discard`：「保存せずに終了」。退避を残さず自分のフォルダを消す（BRL-006）。
    pub(crate) fn close(&mut self, win: &dyn Window, discard: bool) {
        self.state.term_life = terminal_flow::WindowLife::Closing; // 専用ウィンドウが 2 回閉じないように
        if self.state.git.disarm_debounce() {
            win.kill_timer(TIMER_GIT_REFRESH);
        }
        self.state.git.cancel_all();
        self.state.watch.shutdown();
        // 実行中のターミナルへ終了を頼む（待つのは `main` のループの後：A-006、TF28）
        terminal_flow::shutdown(&mut self.state);
        // 退避の後始末を `shutdown` の前に Io へ（FIFO なので先に処理される：R-10、A-005）。
        // ワーカーが無く未保存も無ければ何もしない。
        let st = &mut self.state;
        let (workers, now_ms) = (st.workers.is_some(), st.now_ms());
        let jobs = st.recovery.before_close(&st.tabs, workers, now_ms, discard);
        for job in jobs {
            self.submit(win, job);
        }
        if let Some(w) = self.state.workers.as_mut() {
            w.shutdown();
        }
        win.close();
        // ログのスレッドがあるときだけ、書き終えるのを待つ（data-model §3.3）
        if self.state.errlog.stats().thread {
            self.state.errlog.flush(Duration::from_millis(200));
        }
    }

    // ---- タブの切り替え（単位 #4） -----------------------------------------------------------

    /// アクティブなタブの表示位置（`EditorView` の作業コピー）をそのタブの `view` へ書き戻す（R-06）。
    /// タブを追加・切り替えする前に呼ぶ。
    fn save_active_view(&mut self) {
        let st = &mut self.state;
        let view = st.view.save_view();
        if let Some(t) = st.tabs.active_mut() {
            t.view = view;
        }
    }

    /// タブを切り替える唯一の入口：表示位置を書き戻し → `f` で切り替え → 変わったら表示を合わせて描き直す。
    /// `f` が false（同じタブ・存在しない・タブが 2 個未満）なら何もしない。
    fn switch_to(&mut self, win: &dyn Window, f: impl FnOnce(&mut Tabs) -> bool) {
        self.save_active_view();
        if f(&mut self.state.tabs) {
            self.after_active_changed(win);
        }
    }

    /// アクティブなタブが変わった後：エディタの表示をそのタブの `view` へ合わせ（ドラッグ・自動スクロールを
    /// 終え、行のキャッシュを捨てる：R-06・R-07・R-13）、タブバー・タイトル・ステータスを求め直す。
    /// 内容全体は走査しない（見えている行のレイアウトだけ：T059）。無効化は全体ではなく、エディタ領域・
    /// タブバー（ツールチップを含む）・ステータスバーだけ。タブが 0 個なら読み込む表示は無い（空状態）。
    fn after_active_changed(&mut self, win: &dyn Window) {
        self.after_active_changed_inner(win, true);
    }

    fn after_active_changed_inner(&mut self, win: &dyn Window, request_diff: bool) {
        let st = &mut self.state;
        // 変換中なら確定を依頼する（後回し。確定文字列は持ち主のタブへ届く：R-08）
        if st.view.is_composing() {
            win.ime().complete();
        }
        match st.tabs.active() {
            Some(t) => st
                .view
                .load_view(win, t.view, t.editor.buffer.line_count(), t.id.0),
            None => st.view.reset_document(win),
        }
        self.tabs_changed(win);
        win.invalidate(Some(self.state.shell.current_layout().editor));
        self.sync_status(win);
        // 新しいタブで検索し直し・置換の可否を写す。タブが無くなったらバーを閉じる（F14・F15）
        find_flow::sync(self, win);
        self.sync_active_conflicts(win);
        if request_diff {
            self.request_active_git_diff(win);
        }
    }

    // ---- タブを閉じる（単位 #4） -------------------------------------------------------------

    /// 閉じる流れを始める。閉じる流れの実行中・そのタブの保存中・存在しないタブは無視する（FR-017、M-32）。
    fn start_close(&mut self, id: TabId, win: &dyn Window) {
        let st = &self.state;
        if st.close_flow.is_some() || st.tabs.get(id).is_none() || st.flow.is_saving_tab(id) {
            return;
        }
        let (flow, step) = TabCloseFlow::start(id, st.tabs.needs_close_confirm(id));
        self.state.close_flow = (!flow.is_done()).then_some(flow);
        self.run_close_step(step, win);
    }

    /// 閉じる流れの応答を渡し、次の `Step` を実行する。流れが終わったら破棄する。
    fn close_answer(&mut self, a: Answer, win: &dyn Window) {
        let Some(f) = self.state.close_flow.as_mut() else {
            return;
        };
        let step = f.on_answer(a);
        if f.is_done() {
            self.state.close_flow = None;
        }
        self.run_close_step(step, win);
    }

    /// `Step` を実行する。続きは応答（C-004 の答え・`SaveFinished`）が来たときに `close_answer` が進める。
    fn run_close_step(&mut self, step: Step, win: &dyn Window) {
        match step {
            Step::AskTabClose(id) => self.ask_tab_close(id, win),
            Step::SaveTab(id) => self.flow_in(FlowIn::CmdSave(id, AfterSave::CloseFlow), win),
            Step::CloseNow(id) => self.close_tab(id, win),
            Step::Abort => self.state.close_flow = None,
        }
    }

    /// C-004（SCR-008）：表示名はタブの表示名（重複時は親フォルダ付き）、パスはフルパス（新規は無し）。
    fn ask_tab_close(&mut self, id: TabId, win: &dyn Window) {
        let st = &self.state;
        let Some(i) = st.tabs.iter().position(|t| t.id == id) else {
            self.state.close_flow = None;
            return;
        };
        let name = st.tabs.display_names().swap_remove(i);
        let path = st.tabs.get(id).and_then(|t| t.path.as_deref());
        let spec = messages::confirm_task(ConfirmId::C004, &name, path);
        self.state.dialog_target = Some(id);
        let req = DialogRequest::Task {
            spec,
            tag: CLOSE_CONFIRM_TAG,
        };
        self.request_dialog(win, req, Some("C-004"), None, "");
    }

    /// タブを取り除く。アクティブでないタブならアクティブは変わらない（FR-016）。
    fn close_tab(&mut self, id: TabId, win: &dyn Window) {
        let was_active = self.state.tabs.active_id() == Some(id);
        // 持ち主のタブが閉じる：変換中の文字列を捨て、確定を依頼する（届く Commit は捨てられる）
        if self.state.view.ime_owner() == Some(id) {
            win.ime().complete();
            self.state.view.ime_owner_closed(id);
            self.state.ime_orphan = true;
        }
        self.record_closed_tab(id);
        let Some(closed) = self.state.tabs.close(id) else {
            return;
        };
        drop(closed); // 内容を解放する（R-13）
        self.state.git.on_tab_closed(id);
        // 閉じたタブの退避内容を消す（RF09、R-10）
        let out = self.state.recovery.on_tab_closed(id);
        self.apply_recovery(out, win);
        self.state.perf_hashes.get_mut().remove(&id);
        self.state.external.close_tab(id);
        self.sync_watches(win);
        // 閉じたタブの行の整形結果もキャッシュから捨てる（R-13 の代替案を採用：A-019）
        win.shaper()
            .forget_owner(ulide_platform::ui::layout_owner::text_owner(id.0));
        if was_active {
            self.after_active_changed(win);
        } else {
            self.tabs_changed(win);
        }
    }

    /// 閉じるタブの履歴を積む（パスの無いタブは積まない。20 件を超えたら古いものを捨てる：R-06）。
    fn record_closed_tab(&mut self, id: TabId) {
        let st = &mut self.state;
        let Some(tab) = st.tabs.get(id) else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            return;
        };
        let view = if st.tabs.active_id() == Some(id) {
            st.view.save_view()
        } else {
            tab.view
        };
        if st.closed_tabs.len() >= CLOSED_TABS_MAX {
            st.closed_tabs.remove(0);
        }
        st.closed_tabs.push(ClosedTab {
            path,
            sel_head: tab.editor.sel.head,
            top_line: view.top_line,
            scroll_x: view.scroll_x,
        });
    }

    /// Ctrl+Shift+T：最後に閉じたタブを開き直す。いま開いている・ディスクに無いものは捨てて次へ（R-06）。
    pub(crate) fn reopen_closed_tab(&mut self, win: &dyn Window) {
        while let Some(c) = self.state.closed_tabs.pop() {
            let open = self
                .state
                .tabs
                .find_by_path(&c.path, &*self.state.paths)
                .is_some();
            // ディスクの有無は `FsOps::stat` で見る（1 回だけ・利用者の操作のときだけ。テストでは偽のファイル系）
            let missing = self.state.fs.stat(&c.path).map_or(true, |s| !s.exists);
            if open || missing {
                continue;
            }
            let path = c.path.clone();
            self.state.pending_restore = Some(c);
            self.flow_in(FlowIn::CmdOpenPath(path, OpenFrom::Reopen), win);
            return;
        }
    }

    // ---- ファイル操作（単位 #3） -------------------------------------------------------------

    /// 入力を状態機械に渡し、返ってきた `Effect` を実行する。
    pub(crate) fn flow_in(&mut self, input: FlowIn, win: &dyn Window) {
        if let FlowIn::CmdSave(tab, then) = &input
            && tree_ops::defer_save(self, *tab, *then)
        {
            return;
        }
        let fx = self.state.flow.step(&self.state.tabs, input);
        self.run_effects(fx, win);
    }

    /// `Effect` を順に実行する。実行がさらに入力を生むもの（`SaveNeedsPath`）は、その場で続きを処理する。
    fn run_effects(&mut self, effects: Vec<Effect>, win: &dyn Window) {
        let mut queue: VecDeque<Effect> = effects.into();
        while let Some(e) = queue.pop_front() {
            for f in self.run_effect(e, win).into_iter().rev() {
                queue.push_front(f);
            }
        }
        self.sync_doc(win, true);
    }

    fn run_effect(&mut self, e: Effect, win: &dyn Window) -> Vec<Effect> {
        match e {
            Effect::ShowPick { spec, tag } => {
                let tag = tag.to_u32();
                self.request_dialog(win, DialogRequest::Pick { spec, tag }, None, None, "");
            }
            Effect::ShowTask { spec, tag } => {
                let id = match tag {
                    DialogTag::ConfirmOverwrite { .. } => Some("C-005"),
                    DialogTag::ConfirmExternal { .. } => Some("C-006"),
                    _ => None,
                };
                let req = DialogRequest::Task {
                    spec,
                    tag: tag.to_u32(),
                };
                self.request_dialog(win, req, id, None, "");
            }
            Effect::SubmitLoad { req, path } => self.submit(
                win,
                Job::Load {
                    req,
                    path,
                    new_file_eol: self.state.settings.new_file_eol,
                },
            ),
            Effect::SubmitSave {
                req,
                tab,
                target,
                check_external,
            } => {
                if matches!(target, SaveTarget::Overwrite)
                    && self.state.tree_op.is_some()
                    && let Some(then) = self.state.flow.save_continuation(req)
                    && tree_ops::defer_save(self, tab, then)
                {
                    return self.state.flow.defer_unsubmitted_save(req);
                }
                let decision = self
                    .state
                    .tabs
                    .get_mut(tab)
                    .map(|t| plan_save(t, target, check_external));
                match decision {
                    Some(SaveDecision::Ready(job)) => self.submit(win, Job::Save { req, job }),
                    Some(SaveDecision::NeedConfirmExternal) => {
                        return self
                            .state
                            .flow
                            .step(&self.state.tabs, FlowIn::SaveNeedsExternalConfirmation(req));
                    }
                    // 想定外（保存先を選ばせる）・タブが無い：`SaveNeedsPath` を状態機械へ戻す
                    Some(SaveDecision::NeedPath) | None => {
                        return self
                            .state
                            .flow
                            .step(&self.state.tabs, FlowIn::SaveNeedsPath(req));
                    }
                }
            }
            Effect::StatTarget { req, path } => self.submit(win, Job::Stat { req, path }),
            Effect::OpenNewTab => {
                self.save_active_view();
                self.state
                    .tabs
                    .new_untitled(self.state.settings.new_file_eol);
                self.after_active_changed(win);
            }
            Effect::OpenLoadedTab(loaded, path) => {
                self.save_active_view();
                // 開き直しなら位置を戻す（`after_active_changed` の `load_view` が表示位置を読む）
                let restore = self.state.pending_restore.take_if(|c| c.path == path);
                self.state.tabs.open_loaded(path, *loaded);
                if let (Some(c), Some(tab)) = (restore, self.state.tabs.active_mut()) {
                    let buf = &tab.editor.buffer;
                    let head = buf.grapheme_floor(c.sel_head.min(buf.len()));
                    tab.editor.sel = Selection::caret(head);
                    tab.view = TabView {
                        top_line: c.top_line.min(buf.line_count() - 1),
                        scroll_x: c.scroll_x.max(0.0),
                    };
                }
                self.sync_watches(win);
                self.after_active_changed(win);
            }
            Effect::ActivateTab(id) => self.switch_to(win, |t| t.activate(id)),
            Effect::ApplySaved {
                tab,
                path,
                baseline,
                state_id,
                save_as,
            } => {
                if let Some(t) = self.state.tabs.get_mut(tab) {
                    let created = (save_as || t.missing).then(|| path.clone());
                    let hl_changed = t.on_saved(path, baseline, state_id, save_as);
                    if let Some(path) = created {
                        // 別名保存・削除後の保存でできたファイルをツリーと名前一覧へ（単位 #9、FR-018）。
                        workspace_flow::note_created(self, win, &path);
                        self.sync_watches(win);
                    }
                    // ● の消去・名前の変更（名前を付けて保存）。保存したタブがアクティブでなくても
                    // タブバーは更新する（タイトル・ステータスはアクティブのものだけ）
                    self.tabs_changed(win);
                    // 別名保存で Rust か否かが変わったら、本文を描き直す（FR-002。上書きでは何もしない）
                    if hl_changed && self.state.tabs.active_id() == Some(tab) {
                        self.state.view.set_highlighter_changed(win);
                    }
                    // 保存した内容と同じになったので、退避内容を消す（RF08、R-10）
                    let st = &mut self.state;
                    let out = st.recovery.on_saved(tab, &st.tabs);
                    self.apply_recovery(out, win);
                    let had_hunks = !self.state.git.hunks_for(tab).is_empty();
                    self.state.git.invalidate_tab(tab);
                    if self.state.tabs.active_id() == Some(tab) {
                        self.sync_conflicts_for(tab, win);
                    }
                    if had_hunks && save_as && self.state.tabs.active_id() == Some(tab) {
                        win.invalidate(Some(self.state.shell.current_layout().editor));
                    }
                    self.arm_git_debounce(win, false);
                }
            }
            Effect::SaveFinished { tab, outcome } => self.on_save_finished(tab, outcome, win),
            Effect::ShowError { op, err, name } => {
                if matches!(op, FileOp::Open) {
                    self.state.pending_restore = None; // 開き直しの読み込みが失敗した
                }
                self.show_error(win, op, &err, &name)
            }
            Effect::SetNotice(n) => {
                if let Some(r) = self.state.shell.set_notice(n) {
                    win.invalidate(Some(r));
                }
            }
            Effect::SignalOpened => win.signal_opened(),
            // ツリー・ファイル名検索から開いたタブを表示した：エディタへ（単位 #8、A-004）
            Effect::FocusEditor => {
                if self.state.shell.focus() != Area::Editor {
                    self.state.shell.set_focus(Area::Editor);
                    win.invalidate(None); // フォーカス枠
                    tree_ops::check_blur(self, win);
                }
            }
        }
        Vec::new()
    }

    /// 「保存して閉じる」の保存が終わった：閉じる流れへ応答する（保存中の編集が残っていれば閉じない：C07）。
    fn on_save_finished(&mut self, tab: TabId, outcome: SaveOutcomeKind, win: &dyn Window) {
        if exit_flow::on_save_finished(self, win, tab, outcome) {
            return;
        }
        if self.state.close_flow.is_none_or(|f| f.tab() != tab) {
            return;
        }
        let answer = match outcome {
            SaveOutcomeKind::Saved => Answer::Saved {
                still_dirty: self.state.tabs.get(tab).is_some_and(|t| t.is_dirty()),
            },
            SaveOutcomeKind::Failed => Answer::SaveFailed,
            SaveOutcomeKind::Cancelled => Answer::SaveCancelled,
        };
        self.close_answer(answer, win);
    }

    /// E-101〜E-104・E-901 を要求する。同じ ID・同じ名前のエラーが要求中・表示中なら出さない（S-49）。
    fn show_error(&mut self, win: &dyn Window, op: FileOp, err: &CoreError, name: &str) {
        self.state.log_file_error(op, err);
        let id = messages::error_id(op, err);
        if self
            .state
            .dialogs
            .iter()
            .any(|p| p.id == Some(id) && p.name == name)
        {
            return;
        }
        let req = DialogRequest::Task {
            spec: messages::error_task(op, err, name),
            tag: DialogTag::Error.to_u32(),
        };
        self.request_dialog(win, req, Some(id), Some(err.kind().name()), name);
    }

    /// 指定の tag のダイアログが要求中・表示中か。
    pub(crate) fn has_dialog(&self, tag: u32) -> bool {
        self.state.dialogs.iter().any(|p| p.tag == tag)
    }

    pub(crate) fn request_dialog(
        &mut self,
        win: &dyn Window,
        req: DialogRequest,
        id: Option<&'static str>,
        kind: Option<&'static str>,
        name: &str,
    ) {
        self.state.dialogs.push_back(PendingDialog {
            tag: req.tag(),
            id,
            kind,
            name: name.to_string(),
            tree: TreeDialogDetails::default(),
        });
        win.request_dialog(req);
    }

    pub(crate) fn request_tree_dialog(
        &mut self,
        win: &dyn Window,
        req: DialogRequest,
        id: &'static str,
        kind: Option<&'static str>,
        details: TreeDialogDetails,
    ) {
        self.state.dialogs.push_back(PendingDialog {
            tag: req.tag(),
            id: Some(id),
            kind,
            name: String::new(),
            tree: details,
        });
        win.request_dialog(req);
    }

    pub(crate) fn open_tree_menu(&mut self, win: &dyn Window, anchor: PointDip) {
        tree_ops::focus_tree(self, win);
        let ctx = self.ctx();
        let shell = &mut self.state.shell;
        let menu = shell.tree_menu(anchor, &ctx);
        self.state.tree_popup = Some(ulide_ui::shell::popup_probe("tree", &menu));
        win.popup_menu(menu, shell.menu_style());
    }

    /// ワーカーへ依頼する。ワーカーは最初の依頼で作る（`win.waker()` を渡すため）。
    pub(crate) fn submit(&mut self, win: &dyn Window, job: Job) {
        self.state.ensure_workers(win).submit_io(job);
    }

    /// Git レーンへ依頼する（単位 #21）。
    pub(crate) fn submit_git(&mut self, win: &dyn Window, job: Job) {
        self.state.ensure_workers(win).submit_git(job);
    }

    /// 測定用の `ULIDE_PERF_OPEN` が残っているか。
    pub(crate) fn has_perf_open(&self) -> bool {
        self.state.pending_perf_open.is_some()
    }

    /// 最初の描画の後に 1 回だけ、`ULIDE_PERF_OPEN` のファイルを開く（M-54）。`ULIDE_PERF_WORKSPACE` が
    /// あれば、そのルートの列挙の後に開く（単位 #8、AW22）。
    pub(crate) fn fire_perf_open(&mut self, win: &dyn Window) {
        if self.state.ws.is_opening() {
            return;
        }
        let Some(p) = self.state.pending_perf_open.take() else {
            return;
        };
        match self.state.paths.normalize(&p) {
            Ok(n) => self.flow_in(FlowIn::CmdOpenPath(n, OpenFrom::Perf), win),
            Err(e) => {
                let fx = vec![Effect::ShowError {
                    op: FileOp::Open,
                    err: CoreError::Platform(e),
                    name: file_name(&p),
                }];
                self.run_effects(fx, win);
            }
        }
    }

    /// タブのツールチップを消す（キー・文字の入力：A-010）。消したときだけ、その矩形を無効化する。
    fn dismiss_tooltip(&mut self, win: &dyn Window) {
        if let Some(r) = self.state.shell.dismiss_tooltip() {
            win.invalidate(Some(r));
        }
    }

    /// IME へ、入力の領域（有効・無効）とキャレットの位置を合わせる。各ハンドラーの呼び出しの終わりに呼ぶ。
    /// 値が変わったときだけ OS（`win.ime()`）を呼ぶ（R-10・R-11）。Shift+F10 のメニューの位置のために、
    /// `Shell` にはキャレットの矩形を毎回渡す（メモリへの代入だけ）。
    pub(crate) fn sync_ime(&mut self, win: &dyn Window) {
        let st = &mut self.state;
        // ブランチ切替・Stash・行へ移動・ファイル名検索の表示中は入力欄（領域・タブの有無によらない）
        if let Some(bp) = st.branch_picker.as_ref() {
            if !st.ime_enabled {
                st.ime_enabled = true;
                win.ime().enable(true);
            }
            let rects = (bp.ime_caret_rect(), bp.input_rect());
            if st.last_caret != Some(rects) {
                st.last_caret = Some(rects);
                win.ime().set_caret(rects.0, rects.1);
            }
            return;
        }
        if let Some(sp) = st.stash_picker.as_ref() {
            if !st.ime_enabled {
                st.ime_enabled = true;
                win.ime().enable(true);
            }
            let rects = (sp.ime_caret_rect(), sp.input_rect());
            if st.last_caret != Some(rects) {
                st.last_caret = Some(rects);
                win.ime().set_caret(rects.0, rects.1);
            }
            return;
        }
        if let Some(g) = st.goto.as_ref() {
            if !st.ime_enabled {
                st.ime_enabled = true;
                win.ime().enable(true);
            }
            let rects = (g.ime_caret_rect(), g.input_rect());
            if st.last_caret != Some(rects) {
                st.last_caret = Some(rects);
                win.ime().set_caret(rects.0, rects.1);
            }
            return;
        }
        if let Some(qo) = st.quick_open.as_ref() {
            if !st.ime_enabled {
                st.ime_enabled = true;
                win.ime().enable(true);
            }
            let rects = (qo.ime_caret_rect(), qo.input_rect());
            if st.last_caret != Some(rects) {
                st.last_caret = Some(rects);
                win.ime().set_caret(rects.0, rects.1);
            }
            return;
        }
        if st.shell.is_source_control_visible() && st.shell.focus() == Area::Tree {
            let caret = st
                .source_control
                .as_ref()
                .and_then(SourceControlView::ime_caret_rect);
            let on = caret.is_some();
            if on != st.ime_enabled {
                st.ime_enabled = on;
                win.ime().enable(on);
            }
            st.shell.set_caret_rect(caret);
            if let (Some(c), Some(sc)) = (caret, st.source_control.as_ref()) {
                let excl = RectDip {
                    x: sc.rect().x,
                    y: c.y,
                    w: sc.rect().w,
                    h: c.h,
                };
                let rects = (c, excl);
                if st.last_caret != Some(rects) {
                    st.last_caret = Some(rects);
                    win.ime().set_caret(rects.0, rects.1);
                }
            }
            return;
        }
        if st.tree_view.is_editing() && st.shell.focus() == Area::Tree {
            if !st.ime_enabled {
                st.ime_enabled = true;
                win.ime().enable(true);
            }
            let caret = st.tree_view.ime_caret_rect();
            st.shell.set_caret_rect(caret);
            if let Some(rects) = caret.zip(st.tree_view.input_rect())
                && st.last_caret != Some(rects)
            {
                st.last_caret = Some(rects);
                win.ime().set_caret(rects.0, rects.1);
            }
            return;
        }
        // ターミナルにフォーカスがあるとき：IME を有効にし、カーソルのセルの位置へ（値が変わったときだけ：TF10）
        if st.shell.focus() == Area::Terminal && terminal_flow::has_front(st) {
            if !st.ime_enabled {
                st.ime_enabled = true;
                win.ime().enable(true);
            }
            st.shell.set_caret_rect(None);
            if let Some(rects) = terminal_flow::ime_rects(st)
                && st.last_caret != Some(rects)
            {
                st.last_caret = Some(rects);
                win.ime().set_caret(rects.0, rects.1);
            }
            return;
        }
        let on = st.shell.focus() == Area::Editor && !st.tabs.is_empty();
        if on != st.ime_enabled {
            st.ime_enabled = on;
            win.ime().enable(on);
        }
        let Some(tab) = st.tabs.active() else {
            st.shell.set_caret_rect(None);
            return;
        };
        let editor = st.view.caret_rects(&tab.editor, win.shaper());
        st.shell.set_caret_rect(Some(editor.0));
        // バーの入力欄にフォーカスがある間は、IME の位置合わせは入力欄のキャレットと欄の矩形（契約 §6）。
        // エディタが変換中ならエディタのまま（確定の文字列がバーへ流れ込まない）
        let bar = st
            .find
            .as_ref()
            .filter(|_| !st.view.is_composing())
            .and_then(|b| Some((b.ime_caret_rect()?, b.input_rect()?)));
        let rects = bar.unwrap_or(editor);
        if on && st.last_caret != Some(rects) {
            st.last_caret = Some(rects);
            win.ime().set_caret(rects.0, rects.1);
        }
    }

    /// 確定文字列を持ち主のタブへ入れる（閉じていれば捨てる：R-08）。読み取り専用なら I-006（FR-022）。
    fn commit_ime(&mut self, owner: TabId, text: &str, win: &dyn Window) {
        self.edit_tab(owner, win, |v, e, active| {
            if active {
                v.edit_with(e, win, |e| e.commit_ime(text, Instant::now()))
            } else {
                e.commit_ime(text, Instant::now())
            }
        });
    }

    /// `Ctrl+]`／`Ctrl+[` の字下げの単位を、アクティブな文書の既存の字下げから決める（R-08）。
    /// 既定の幅は 4（設定項目は無い）。
    fn resolve_indent_unit(&self, cmd: EditCmd) -> EditCmd {
        match (cmd, self.state.tabs.active()) {
            (EditCmd::Indent { outdent, .. }, Some(tab)) => EditCmd::Indent {
                outdent,
                unit: ulide_core::editor::lines::indent_unit(&tab.editor.buffer, INDENT_WIDTH),
            },
            (cmd, _) => cmd,
        }
    }

    /// Shell の入力結果を実行する：コマンド → メニュー表示 → 再描画。キーを消費したかを返す。
    fn apply_input(&mut self, res: InputResult, win: &dyn Window) -> bool {
        for cmd in res.commands {
            self.dispatch(cmd, win);
        }
        // 2 打鍵の組み合わせの割り当て無し等：数秒の通知
        if let Some(n) = res.timed_notice {
            self.state.shell.show_notice_timed(win, n, NOTICE_MS);
        }
        if let Some(m) = res.open_menu {
            win.popup_menu(m, self.state.shell.menu_style());
        }
        if res.repaint {
            win.invalidate(None);
            self.update_status();
        } else {
            self.sync_status(win);
        }
        res.handled
    }
}

impl WindowHandler for AppHandler {
    fn paint(&mut self, win: &dyn Window, r: &mut dyn Renderer, dirty: RectDip) {
        self.sync_view_rect();
        let st = &mut self.state;
        let theme = st.shell.theme();
        // バーの入力欄にフォーカスがある間は、エディタのキャレットを出さない（`focused` を false に）
        let focused = st.shell.focus() == Area::Editor
            && st.find.as_ref().is_none_or(|b| b.focus.is_none())
            && st.branch_picker.is_none()
            && st.stash_picker.is_none();
        // 本文が左へはみ出してもツリー等を汚さないよう、背景 → 本文 → 周りの領域の順に描く。
        // 専用ウィンドウにエディタは無いので、本文も案内も描かない（020）
        if st.term_cwd.is_none() {
            st.shell.paint_editor_base(r, dirty);
            let git_enabled = st.settings.git_status;
            match st.tabs.active_mut() {
                Some(tab) => {
                    let overlay = GitEditorOverlay {
                        hunks: if git_enabled {
                            st.git.hunks_for(tab.id)
                        } else {
                            &[]
                        },
                        diff_lines: tab
                            .diff_view
                            .as_ref()
                            .filter(|d| d.scope.uses_diff_colors())
                            .map(|d| d.line_kinds.as_slice()),
                        conflicts: if git_enabled {
                            st.git.conflicts_for_tab(tab.id)
                        } else {
                            &[]
                        },
                    };
                    st.view.paint_with_git_overlay(
                        r,
                        win.shaper(),
                        &tab.editor,
                        &mut tab.highlighter,
                        st.find.as_ref().and_then(FindBar::highlights),
                        overlay,
                        theme,
                        dirty,
                        focused,
                    );
                    // 予算切れの行があれば、続きの解析を予約する（R-11）
                    st.view.schedule_syntax(win);
                }
                None => st.view.paint_empty(r, theme, dirty), // タブが 0 個の案内（A-006）
            }
        }
        // 検索・置換バーは本文の後・周りの領域（`paint_chrome`）の前（実装の要点 6）
        if let Some(bar) = st.find.as_mut()
            && bar.rect().intersects(&dirty)
        {
            bar.paint(r, win.shaper(), theme);
        }
        // ファイルツリーまたはソース管理パネル（周りの領域の前に描く）
        if let Some(tr) = st.shell.tree_rect()
            && tr.intersects(&dirty)
        {
            let focused = st.shell.focus() == Area::Tree
                && st.quick_open.is_none()
                && st.goto.is_none()
                && st.branch_picker.is_none()
                && st.stash_picker.is_none();
            if st.shell.is_source_control_visible() {
                if let Some(sc) = st.source_control.as_mut() {
                    sc.paint(r, win.shaper(), theme, focused);
                }
            } else if let Some(w) = st.ws.workspace.as_ref() {
                st.tree_view.paint_with_git(
                    r,
                    win.shaper(),
                    Some(&w.tree),
                    theme,
                    focused,
                    st.git.status(),
                );
            }
        }
        // ターミナルの本体（開いた後だけ）。ツリーと同じく周りの領域の前に描く（`paint_chrome` は本体を塗らない）
        terminal_flow::paint(st, win, r, dirty);
        st.shell.shape_status(win.shaper()); // カーソル位置は枠 1 つを使い回す（キャッシュを増やさない）
        st.shell.paint_chrome(r, dirty);
        // ファイル名検索・行へ移動・ブランチ切替はツリーとエディタにまたがるので最後（R-09）
        if let Some(qo) = st.quick_open.as_mut()
            && qo.rect().intersects(&dirty)
        {
            qo.paint(r, win.shaper(), theme);
        }
        if let Some(g) = st.goto.as_mut()
            && g.rect().intersects(&dirty)
        {
            g.paint(r, win.shaper(), theme);
        }
        if let Some(bp) = st.branch_picker.as_mut()
            && bp.rect().intersects(&dirty)
        {
            bp.paint(r, win.shaper(), theme);
        }
        if let Some(sp) = st.stash_picker.as_mut()
            && sp.rect().intersects(&dirty)
        {
            sp.paint(r, win.shaper(), theme);
        }
        // 最初の描画が終わってから測定用のフォルダ・ファイルを開く（M-54）
        workspace_flow::fire_perf_workspace(self, win);
        self.fire_perf_open(win);
        // 退避の跡の確認も最初の描画の後に 1 回だけ（`stat` 1 回。あれば走査をワーカーへ：R-04）
        // 専用ウィンドウは退避に触らない（020 R-08）
        if self.state.term_cwd.is_none() {
            let out = self.state.recovery.after_first_paint();
            self.apply_recovery(out, win);
        }
    }

    fn resized(&mut self, win: &dyn Window, size: SizeDip) {
        self.state.shell.set_client_size(size);
        self.sync_view_rect();
        let term_window = self.state.term_cwd.is_some();
        if term_window {
            // 専用ウィンドウ：最初の大きさでターミナルを 1 つ起動する（描画の前。2 回目以降は何もしない：R-06）
            terminal_flow::start_window(&mut self.state, win);
        } else {
            goto_flow::relayout(self, win);
            if let Some(bp) = self.state.branch_picker.as_mut() {
                let top = self.state.shell.current_layout().editor.y;
                bp.layout(size, top);
            }
            if let Some(sp) = self.state.stash_picker.as_mut() {
                let top = self.state.shell.current_layout().editor.y;
                sp.layout(size, top);
            }
            self.state.view.ensure_metrics(win.shaper());
        }
        if !self.state.tabs_synced {
            self.tabs_sync(win, false); // 起動時のタブを最初に 1 回だけタブバーへ渡す
        }
        self.sync_doc(win, false); // 直後に全体を無効化する
        self.update_status();
        win.invalidate(None);
        self.sync_ime(win);
        settings_flow::show_startup_notice(self, win); // 最初の 1 回だけ（通知は取り出して空にする）
    }

    fn key_down(&mut self, win: &dyn Window, e: KeyEvent) -> bool {
        if exit_flow::blocks_input(&self.state) {
            return true;
        }
        self.dismiss_tooltip(win);
        // ブランチ切替・Stash・行へ移動・ファイル名検索の表示中は最優先で受ける（Alt+F4・F6 だけ従来へ）
        if self.bp_key(win, &e) {
            self.state.shell.key_taken(e.vk);
            self.sync_status(win);
            self.sync_ime(win);
            return true;
        }
        if self.sp_key(win, &e) {
            self.state.shell.key_taken(e.vk);
            self.sync_status(win);
            self.sync_ime(win);
            return true;
        }
        if goto_flow::on_key(self, win, &e) {
            self.state.shell.key_taken(e.vk);
            self.sync_ime(win);
            return true;
        }
        if workspace_flow::qo_key(self, win, &e) {
            self.state.shell.key_taken(e.vk);
            self.sync_status(win);
            self.sync_ime(win);
            return true;
        }
        if !self.state.shell.is_source_control_visible() && tree_ops::edit_key(self, win, &e) {
            self.state.shell.key_taken(e.vk);
            self.sync_ime(win);
            return true;
        }
        // 検索・置換バーが先に処理する（処理しなかったキーは従来の経路：R-07）
        if find_flow::on_key(self, win, &e) {
            self.state.shell.key_taken(e.vk);
            self.sync_status(win);
            self.sync_ime(win);
            return true;
        }
        // ソース管理パネルにフォーカスがあるとき、パネル専用・入力欄のキーは Shell より先に受ける
        if self.sc_key(win, &e) {
            self.state.shell.key_taken(e.vk);
            self.sync_status(win);
            self.sync_ime(win);
            return true;
        }
        let ctx = self.ctx();
        let mut ctx = ctx;
        if self
            .state
            .find
            .as_ref()
            .is_some_and(|bar| bar.focus.is_some())
        {
            ctx.conflict_busy = true;
        }
        let res = self.state.shell.on_key_down(&e, &ctx);
        let mut handled = self.apply_input(res, win);
        if !handled
            && !e.composing
            && !e.ctrl
            && !e.shift
            && !e.alt
            && e.vk == ulide_ui::keymap::vk::RETURN
            && self.state.shell.focus() == Area::Editor
            && self.try_open_commit_at_cursor(win)
        {
            handled = true;
        }
        if !handled
            && !e.composing
            && self.state.shell.focus() == Area::Editor
            && !self.state.tabs.is_empty()
            && let Some(cmd) = self.state.view.on_key(&e)
        {
            let cmd = self.resolve_indent_unit(cmd);
            self.edit(cmd, win);
            handled = true;
        }
        // ツリーのキー（↑↓・→←・Enter 等：`Shell` は `PassToView`。単位 #8）
        if !handled
            && !e.composing
            && self.state.shell.focus() == Area::Tree
            && !self.state.shell.is_source_control_visible()
            && workspace_flow::tree_key(self, win, &e)
        {
            handled = true;
        }
        // ターミナルにフォーカスがあるとき、`PassToShell` のキーはシェルへ（TF07）。送ったら `WM_CHAR` を作らせない
        if !handled && terminal_flow::on_key(&mut self.state, win, &e) {
            handled = true;
        }
        find_flow::after_focus_change(self, win); // F6 でほかの領域へ移ったらバーのフォーカスを外す
        tree_ops::check_blur(self, win);
        self.sync_ime(win);
        handled
    }

    fn key_up(&mut self, win: &dyn Window, e: KeyEvent) -> bool {
        if exit_flow::blocks_input(&self.state) {
            return true;
        }
        let ctx = self.ctx();
        let res = self.state.shell.on_key_up(&e, &ctx);
        let handled = self.apply_input(res, win);
        self.sync_ime(win);
        handled
    }

    fn char_input(&mut self, win: &dyn Window, text: &str) {
        if exit_flow::blocks_input(&self.state) {
            return;
        }
        self.dismiss_tooltip(win);
        if self.bp_char(win, text) {
            self.sync_ime(win);
            return;
        }
        if self.sp_char(win, text) {
            self.sync_ime(win);
            return;
        }
        if goto_flow::on_char(self, win, text) {
            self.sync_ime(win);
            return;
        }
        if workspace_flow::qo_char(self, win, text) {
            self.sync_ime(win);
            return;
        }
        // ソース管理パネルのコミット入力欄・ツリーの頭文字ジャンプ（M-51：単位 #8・#23）
        if self.state.shell.focus() == Area::Tree
            && self.state.shell.menu_bar_state() == MenuBarState::Inactive
        {
            if self.state.shell.is_source_control_visible() {
                if let Some(sc) = self.state.source_control.as_mut()
                    && sc.sub_focus() == ScFocus::CommitInput
                    && sc.on_char(text)
                    && let Some(r) = self.state.shell.tree_rect()
                {
                    win.invalidate(Some(r));
                }
                self.sync_ime(win);
                return;
            }
            workspace_flow::tree_char(self, win, text);
            self.sync_ime(win);
            return;
        }
        if find_flow::on_char(self, win, text) {
            self.sync_ime(win);
            return;
        }
        // ターミナルにフォーカスがあるときは文字をシェルへ（制御文字は捨てる：TF08）
        terminal_flow::on_char(&mut self.state, win, text);
        // フォーカスがエディタのときだけ（F6 でツリー・ターミナルへ移したら入力しない。
        // メニューバーのフォーカス中は `Area::MenuBar`）。タブが無ければ何もしない
        if self.state.shell.focus() == Area::Editor
            && self.state.shell.menu_bar_state() == MenuBarState::Inactive
            && !self.state.tabs.is_empty()
            && let Some(cmd) = self.state.view.on_char(text)
        {
            self.edit(cmd, win);
        }
        self.sync_ime(win);
    }

    fn mouse(&mut self, win: &dyn Window, e: MouseEvent) {
        if exit_flow::blocks_input(&self.state) {
            return;
        }
        // ブランチ切替・Stash・行へ移動・ファイル名検索の表示中：画面の上はこの画面。外の押下は閉じてから従来の経路へ
        if self.bp_mouse(win, &e) {
            self.sync_ime(win);
            return;
        }
        if self.sp_mouse(win, &e) {
            self.sync_ime(win);
            return;
        }
        if goto_flow::on_mouse(self, win, &e) {
            self.sync_ime(win);
            return;
        }
        if workspace_flow::qo_mouse(self, win, &e) {
            self.sync_ime(win);
            return;
        }
        // ソース管理パネルのつまみ・コミット入力欄のドラッグ中は `Move`／`Up` をパネルへ
        if self.state.sc_mouse_down
            && self.state.shell.is_source_control_visible()
            && matches!(e.kind, MouseKind::Move | MouseKind::Up)
        {
            if e.kind == MouseKind::Up {
                self.state.sc_mouse_down = false;
            }
            let action = self
                .state
                .source_control
                .as_mut()
                .and_then(|sc| sc.on_mouse(&e, win.shaper()));
            if let Some(r) = self.state.shell.tree_rect() {
                win.invalidate(Some(r));
            }
            if let Some(action) = action {
                self.handle_sc_action(win, action);
            }
            self.sync_status(win);
            if e.kind == MouseKind::Up {
                self.sync_ime(win);
            }
            return;
        }
        // ツリーのつまみのドラッグ中は `Move`／`Up` をツリーへ
        if !self.state.shell.is_source_control_visible()
            && self.state.tree_view.is_dragging()
            && matches!(e.kind, MouseKind::Move | MouseKind::Up)
        {
            workspace_flow::tree_mouse(self, win, &e);
            return;
        }
        // バーの上（と入力欄のドラッグ）はバーへ。エディタの本文のクリックはバーのフォーカスを外して続きへ
        if find_flow::on_mouse(self, win, &e) {
            self.sync_status(win);
            self.sync_ime(win);
            return;
        }
        // 選択・つまみのドラッグ中は `Move`／`Up` をエディタへ（`Shell` には渡さない）
        if self.state.view.is_dragging() && matches!(e.kind, MouseKind::Move | MouseKind::Up) {
            let st = &mut self.state;
            if let Some(tab) = st.tabs.active_mut() {
                st.view.on_mouse(&e, &mut tab.editor, win);
            }
            self.sync_status(win);
            self.sync_ime(win);
            return;
        }
        // ターミナルの選択・つまみのドラッグ中は `Move`／`Up` をターミナルへ（TV15・TV16）
        if terminal_flow::is_dragging(&self.state)
            && matches!(e.kind, MouseKind::Move | MouseKind::Up)
        {
            terminal_flow::on_mouse(&mut self.state, win, &e);
            return;
        }
        let res = self.state.shell.on_mouse(&e);
        tree_ops::check_blur(self, win);
        if let Some(on) = res.capture {
            win.capture(on);
        }
        // 分割線のドラッグで領域の大きさが変わる
        self.sync_view_rect();
        if res.repaint {
            win.invalidate(None);
            self.update_status();
        } else if let Some(r) = res.invalidate {
            win.invalidate(Some(r)); // タブバー・ツールチップだけ
        }
        if res.track_hover {
            win.track_mouse(true); // マウスがタブバーから出たら `Leave` が来る（R-09）
        }
        if let Some(m) = res.tab_menu {
            win.popup_menu(m, self.state.shell.menu_style());
        }
        // エディタの本文での右クリック：切り取り・コピー・貼り付け・すべて選択のメニュー（FR-012）
        if e.kind == MouseKind::Down && e.button == MouseButton::Right {
            let ctx = self.ctx();
            let st = &mut self.state;
            if let Some(m) = st.shell.editor_context_menu(&st.view, &e, &ctx) {
                win.popup_menu(m, st.shell.menu_style());
            } else if let Some(m) = terminal_flow::context_menu(st, &e, &ctx) {
                // ターミナルの本体での右クリック：コピー・貼り付け（TV17）
                win.popup_menu(m, st.shell.menu_style());
            }
        }
        // タブのクリック・閉じる（中ボタン含む）：タブバーはエディタの外なのでエディタへは渡らない
        if let Some(cmd) = res.command {
            self.dispatch(cmd, win);
        }
        if let Some(index) = res.open_menu {
            let ctx = self.ctx();
            if let Some(m) = self.state.shell.open_menu_at(index, &ctx) {
                win.popup_menu(m, self.state.shell.menu_style());
                win.invalidate(None);
            }
        } else if res.capture != Some(true) {
            // ホイール・左ボタンの押下は、エディタの領域の上ならエディタへ
            let for_view = match e.kind {
                MouseKind::Wheel { .. } => true,
                MouseKind::Down | MouseKind::DoubleClick => e.button == MouseButton::Left,
                _ => false,
            };
            if for_view && self.state.view.contains(e.pos) {
                let st = &mut self.state;
                if let Some(tab) = st.tabs.active_mut() {
                    st.view.on_mouse(&e, &mut tab.editor, win);
                }
                if e.kind == MouseKind::DoubleClick && e.button == MouseButton::Left {
                    self.try_open_commit_at_cursor(win);
                }
            } else if for_view {
                // ターミナルの本体：ホイールでスクロールバック、左ドラッグ・ダブルクリックで選択（TV14〜TV16）
                terminal_flow::on_mouse(&mut self.state, win, &e);
            }
        }
        // ツリー・ソース管理領域の上の押下・ホイール・ホバー（`Shell` がフォーカスを移した後）。`Leave` も渡す
        let over_tree = self
            .state
            .shell
            .tree_rect()
            .is_some_and(|r| r.contains(e.pos));
        if res.capture != Some(true)
            && res.open_menu.is_none()
            && (over_tree || e.kind == MouseKind::Leave)
        {
            if self.state.shell.is_source_control_visible() {
                if matches!(e.kind, MouseKind::Down | MouseKind::DoubleClick)
                    && matches!(e.button, MouseButton::Left | MouseButton::Right)
                    && over_tree
                    && self.state.shell.focus() != Area::Tree
                {
                    self.state.shell.set_focus(Area::Tree);
                    win.invalidate(None);
                }
                if e.kind == MouseKind::Down && e.button == MouseButton::Left && over_tree {
                    self.state.sc_mouse_down = true;
                } else if e.kind == MouseKind::Up {
                    self.state.sc_mouse_down = false;
                }
                let action = self
                    .state
                    .source_control
                    .as_mut()
                    .and_then(|sc| sc.on_mouse(&e, win.shaper()));
                if let Some(r) = self.state.shell.tree_rect() {
                    win.invalidate(Some(r));
                }
                if let Some(action) = action {
                    self.handle_sc_action(win, action);
                }
            } else {
                workspace_flow::tree_mouse(self, win, &e);
            }
        }
        find_flow::after_focus_change(self, win); // ツリー等のクリックで領域が移ったらバーのフォーカスを外す
        self.sync_status(win);
        // ホバーだけではキャレット・フォーカス・タブは変わらない（OS を呼ばない）
        if !matches!(
            e.kind,
            MouseKind::Move | MouseKind::Hover | MouseKind::Leave
        ) {
            self.sync_ime(win);
        }
    }

    fn cursor_at(&self, p: PointDip) -> CursorShape {
        if let Some(c) = self
            .state
            .branch_picker
            .as_ref()
            .and_then(|b| b.cursor_at(p))
        {
            return c;
        }
        if let Some(c) = self
            .state
            .stash_picker
            .as_ref()
            .and_then(|s| s.cursor_at(p))
        {
            return c;
        }
        if let Some(c) = self.state.goto.as_ref().and_then(|g| g.cursor_at(p)) {
            return c;
        }
        if let Some(c) = self.state.quick_open.as_ref().and_then(|q| q.cursor_at(p)) {
            return c;
        }
        // バーの上は入力欄で I ビーム、それ以外は矢印（M06）
        if let Some(c) = self.state.find.as_ref().and_then(|b| b.cursor_at(p)) {
            return c;
        }
        if self.state.shell.is_source_control_visible()
            && let Some(c) = self
                .state
                .source_control
                .as_ref()
                .and_then(|sc| sc.cursor_at(p))
        {
            return c;
        }
        if !self.state.shell.is_source_control_visible()
            && self
                .state
                .tree_view
                .input_rect()
                .is_some_and(|r| r.contains(p))
        {
            return CursorShape::IBeam;
        }
        match self.state.shell.cursor_at(p) {
            CursorShape::Arrow
                if !self.state.tabs.is_empty() && self.state.view.in_text_area(p) =>
            {
                CursorShape::IBeam
            }
            c => c,
        }
    }

    fn timer(&mut self, win: &dyn Window, id: TimerId) {
        // ターミナルの描き直しの間隔のタイマー（一回限り：R-03）
        if terminal_flow::on_timer(&mut self.state, win, id) {
            return;
        }
        // Git 状態の 200 ms ワンショットデバウンス（単位 #21）
        if id == TIMER_GIT_REFRESH {
            win.kill_timer(TIMER_GIT_REFRESH);
            if let RefreshAction::Dispatch(req) = self
                .state
                .git
                .on_debounce_timer(self.state.settings.git_status)
            {
                self.submit_git(win, req.into_job());
            }
            return;
        }
        // 1 MB 超の検索語の入力のデバウンス（150 ms の一度だけ：A-020）
        if id == FIND_TIMER {
            find_flow::on_timer(self, win);
            self.sync_ime(win);
            return;
        }
        // 退避の期限（最後の編集から 5 秒：単位 #11）
        if id == TIMER_SNAPSHOT {
            let st = &mut self.state;
            let (now, now_ms) = (st.recovery.now(), st.now_ms());
            let out = st.recovery.on_timer(win, &st.tabs, now, now_ms);
            self.apply_recovery(out, win);
            return;
        }
        // I-006 の 5 秒（`NOTICE_TIMER`）はシェルへ、それ以外（自動スクロール）はエディタへ
        if id == NOTICE_TIMER {
            self.state.shell.on_timer(win, id);
            return;
        }
        let st = &mut self.state;
        // 続きの構文解析（入力待ちの間だけ動くタイマー：R-11）
        if id == TIMER_SYNTAX {
            if let Some(tab) = st.tabs.active_mut() {
                st.view
                    .on_syntax_timer(id, &mut tab.highlighter, &tab.editor, win);
            }
            return;
        }
        if let Some(tab) = st.tabs.active_mut() {
            st.view.on_timer(id, &mut tab.editor, win);
        }
        self.sync_status(win);
        self.sync_ime(win);
    }

    fn ime(&mut self, win: &dyn Window, ev: ImeEvent) {
        if exit_flow::blocks_input(&self.state) {
            return;
        }
        let st = &mut self.state;
        // 持ち主が閉じた変換：確定は捨てる。`End` で終わり
        if st.ime_orphan {
            match ev {
                ImeEvent::Commit(_) => return,
                ImeEvent::End => {
                    st.ime_orphan = false;
                    return;
                }
                ImeEvent::Composition(_) => st.ime_orphan = false,
            }
        }
        // ブランチ切替・Stash・行へ移動・ファイル名検索の入力欄（タブが無くても使える）
        if self.bp_ime(win, &ev) {
            self.sync_ime(win);
            return;
        }
        if self.sp_ime(win, &ev) {
            self.sync_ime(win);
            return;
        }
        if goto_flow::on_ime(self, win, &ev) {
            self.sync_ime(win);
            return;
        }
        if workspace_flow::qo_ime(self, win, &ev) {
            self.sync_ime(win);
            return;
        }
        if !self.state.view.is_composing()
            && self.state.shell.focus() == Area::Tree
            && self.state.shell.is_source_control_visible()
        {
            if let Some(sc) = self.state.source_control.as_mut()
                && sc.on_ime(&ev)
                && let Some(r) = self.state.shell.tree_rect()
            {
                win.invalidate(Some(r));
            }
            self.sync_ime(win);
            return;
        }
        if !self.state.view.is_composing() && tree_ops::edit_ime(self, win, &ev) {
            self.sync_ime(win);
            return;
        }
        // ターミナルにフォーカスがあるとき（確定は UTF-8 でシェルへ：FR-036、TF09）。エディタで始めた変換は渡さない
        if !self.state.view.is_composing() && terminal_flow::on_ime(&mut self.state, win, &ev) {
            self.sync_ime(win);
            return;
        }
        let st = &mut self.state;
        // タブが無いときは IME が無効（変換中のものがあれば持ち主が閉じたときに捨てている）
        if st.tabs.is_empty() {
            return;
        }
        // バーの入力欄にフォーカスがあれば入力欄へ（確定は `Search`：契約 §6）
        if find_flow::on_ime(self, win, &ev) {
            self.sync_ime(win);
            return;
        }
        let st = &mut self.state;
        let Some(tab) = st.tabs.active() else {
            return;
        };
        // 変換の開始で、待っている 2 打鍵目は取り消す
        if let ImeEvent::Composition(_) = ev
            && !st.view.is_composing()
            && let Some(r) = st.shell.cancel_chord()
        {
            win.invalidate(Some(r));
        }
        let action = st.view.on_ime(ev, tab.id, &tab.editor, win);
        if let ImeAction::Commit { owner, text } = action {
            self.commit_ime(owner, &text, win);
        }
        self.sync_ime(win);
    }

    fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        let st = &self.state;
        if let Some(bp) = st.branch_picker.as_ref() {
            return bp.ime_char_rect(byte);
        }
        if let Some(sp) = st.stash_picker.as_ref() {
            return sp.ime_char_rect(byte);
        }
        if let Some(g) = st.goto.as_ref() {
            return g.ime_char_rect(byte);
        }
        if let Some(qo) = st.quick_open.as_ref() {
            return qo.ime_char_rect(byte);
        }
        if !st.view.is_composing()
            && st.shell.focus() == Area::Tree
            && st.shell.is_source_control_visible()
        {
            return st
                .source_control
                .as_ref()
                .and_then(|sc| sc.ime_char_rect(byte));
        }
        if !st.view.is_composing() && tree_ops::editing_focused(self) {
            return st.tree_view.ime_char_rect(byte);
        }
        // バーの入力欄にフォーカスがあれば入力欄の `char_rect`（エディタが変換中ならエディタ）
        if let Some(b) = st.find.as_ref().filter(|_| !st.view.is_composing())
            && let Some(r) = b.ime_char_rect(byte)
        {
            return Some(r);
        }
        st.view.ime_char_rect(byte)
    }

    fn focus_changed(&mut self, win: &dyn Window, focused: bool) {
        let st = &mut self.state;
        if !focused && let Some(r) = st.shell.cancel_chord() {
            win.invalidate(Some(r));
        }
        st.view
            .focus_changed(focused, st.tabs.active().map(|t| &t.editor), win);
        self.sync_ime(win);
    }

    fn capture_lost(&mut self, win: &dyn Window) {
        self.state.view.capture_lost(win);
        self.state.tree_view.capture_lost();
        self.state.sc_mouse_down = false;
        if let Some(sc) = self.state.source_control.as_mut() {
            sc.capture_lost();
        }
    }

    fn dpi_changed(&mut self, win: &dyn Window, _dpi: u32) {
        // UI フォントの測定値とエディタの測定値を取り直す（R-07）。状態は保つ
        self.state.shell.dpi_changed();
        if self.state.term_cwd.is_some() {
            win.invalidate(None); // 専用ウィンドウにエディタは無い
        } else {
            self.state.view.dpi_changed(win); // 全体を無効化する
        }
        terminal_flow::dpi_changed(&mut self.state, win); // セルを測り直し、桁数・行数が変われば resize（TV19）
        self.sync_ime(win);
    }

    fn settings_apply(&mut self, win: &dyn Window, form: SettingsForm) -> SettingsReply {
        let r = settings_flow::apply(self, win, form);
        self.sync_ime(win);
        r
    }

    fn settings_reset(&mut self, win: &dyn Window) -> SettingsReply {
        let r = settings_flow::reset(self, win);
        self.sync_ime(win);
        r
    }

    fn probe_settings(&self) -> Option<SettingsProbe> {
        Some(settings_flow::probe(self))
    }

    fn probe(&self, line: usize) -> Option<EditorProbe> {
        let tab = self.state.tabs.active()?;
        let ed = &tab.editor;
        let v = &self.state.view;
        let (l, c) = ed.cursor_line_col();
        let r = ed.sel.range();
        let (line_len, line_hash) = match line.checked_sub(1) {
            Some(i) if i < ed.buffer.line_count() => ed.buffer.line_len_hash(i),
            _ => (0, 0),
        };
        // 内容そのものは返さない（原則 V）。`dpi` は呼び出し側が埋める
        Some(EditorProbe {
            hash: self.probe_tab_hash(tab),
            len: ed.buffer.len(),
            lines: ed.buffer.line_count(),
            line: l + 1,
            col: c + 1,
            sel: (r.start, r.end),
            top: v.top_line() + 1,
            dpi: 0,
            line_len,
            line_hash,
            text_left: v.text_left(),
            text_top: v.text_top(),
            line_h: v.line_h(),
            ime: {
                let (comp_len, comp_hash, cursor) = v.ime_probe();
                ImeProbe {
                    comp_len,
                    comp_hash,
                    cursor,
                    ..ImeProbe::default()
                }
            },
            syntax: SyntaxProbe {
                rust: tab.highlighter.is_rust(),
                pending: v.syntax_pending().is_some(),
            },
        })
    }

    fn probe_recovery(&self) -> Option<ulide_platform::ui::RecoveryProbe> {
        Some(self.state.recovery.probe(&self.state.tabs))
    }

    fn probe_errlog(&self) -> Option<ulide_platform::ui::ErrlogProbe> {
        Some(self.state.errlog.stats())
    }

    fn probe_terminal(&self) -> Option<ulide_platform::ui::TerminalProbe> {
        terminal_flow::probe(&self.state)
    }

    fn probe_git(&self) -> Option<GitProbe> {
        if self.state.shell.term_only() {
            return Some(self.state.git.probe_for_tab(false, None));
        }
        let mut p = self
            .state
            .git
            .probe_for_tab(self.state.settings.git_status, self.state.tabs.active());
        p.sidebar_sc = self.state.shell.is_source_control_visible();
        p.sc_focused = p.sidebar_sc && self.state.shell.focus() == Area::Tree;
        p.sc_input_focused = p.sc_focused
            && self
                .state
                .source_control
                .as_ref()
                .is_some_and(|sc| sc.sub_focus() == ScFocus::CommitInput);
        p.commit_chars = self
            .state
            .source_control
            .as_ref()
            .map_or(0, SourceControlView::commit_chars);
        if let Some(bp) = self.state.branch_picker.as_ref() {
            let bpp = bp.probe();
            p.branch_picker_open = bpp.open;
            p.branch_picker_count = bpp.count;
            p.branch_picker_can_create = bpp.can_create;
            p.branch_picker_invalid = bpp.invalid_name;
        }
        if let Some(sp) = self.state.stash_picker.as_ref() {
            let spp = sp.probe();
            p.stash_picker_open = spp.open;
            p.stash_picker_count = spp.count;
            p.stash_picker_can_save = spp.can_save;
        }
        p.status_git_rect = self
            .state
            .shell
            .status_git_rect()
            .map_or((0.0, 0.0, 0.0, 0.0), |r| (r.x, r.y, r.w, r.h));
        Some(p)
    }

    fn perf_term(&mut self, code: u32) {
        terminal_flow::perf_term(&mut self.state, code);
    }

    fn probe_doc(&self) -> Option<DocProbe> {
        let st = &self.state;
        let front = st.dialogs.front();
        let d = st.tabs.active().map(|tab| tab.display());
        if d.is_none() && front.is_none() && st.clipboard_path_len.is_none() {
            return None;
        }
        // パス・内容は出さない（原則 V）
        Some(DocProbe {
            name: d.as_ref().map(|d| d.name.clone()).unwrap_or_default(),
            dirty: d.as_ref().is_some_and(|d| d.is_dirty),
            ro: d.as_ref().is_some_and(|d| d.read_only),
            enc: d.as_ref().map_or("", |d| d.encoding_label),
            eol: d.as_ref().map_or("", |d| d.eol_label),
            loading: st.flow.is_loading(),
            saving: st.flow.is_saving(),
            dialog: front.and_then(|p| p.id),
            dialog_kind: front.and_then(|p| p.kind),
            notice: st.shell.notice_id(),
            dialog_folder: front.and_then(|p| p.tree.folder),
            dialog_unsaved: front.and_then(|p| p.tree.unsaved),
            dialog_reason: front.and_then(|p| p.tree.reason),
            clipboard_len: st.clipboard_path_len,
        })
    }

    fn probe_popup(&self) -> Option<PopupProbe> {
        self.state.tree_popup.clone()
    }

    /// 検索・置換バーの要約（件数・状態・矩形だけ。検索語・置換語・本文は返さない：原則 V）。
    fn probe_find(&self) -> Option<FindProbe> {
        self.state.find.as_ref().map(FindBar::probe)
    }

    /// ファイルツリーの要約（表示用の名前・状態・矩形だけ。パスは返さない：原則 V）。
    fn probe_tree(&self) -> Option<TreeProbe> {
        workspace_flow::probe_tree(self)
    }

    /// ファイル名検索の要約（検索語・パスは返さない：原則 V）。
    fn probe_quick_open(&self) -> Option<QuickOpenProbe> {
        self.state.quick_open.as_ref().map(QuickOpen::probe)
    }

    fn probe_watch(&self) -> Option<ulide_platform::ui::WatchProbe> {
        let watch = &self.state.watch;
        Some(ulide_platform::ui::WatchProbe {
            thread: watch
                .watch
                .as_ref()
                .is_some_and(|watch| watch.thread_running()),
            targets: watch.target_count(),
            root_ok: watch.set.root.is_some(),
            batches: watch.batches,
            overflows: watch.overflows,
            stat_jobs: watch.stat_jobs,
            reloads: watch.reloads,
            dir_reloads: watch.dir_reloads,
        })
    }

    fn probe_conflict_bar(&self) -> Option<ulide_platform::ui::ConflictBarProbe> {
        use ulide_platform::ui::ConflictBarProbe;
        Some(
            self.state
                .shell
                .conflict_bar()
                .map_or_else(ConflictBarProbe::default, |bar| ConflictBarProbe {
                    visible: true,
                    busy: bar.busy,
                    keep: bar.keep,
                    reload: bar.reload,
                }),
        )
    }

    fn perf_force_overflow(&mut self) {
        self.state.watch.force_overflow = true;
    }

    fn probe_tabs(&self) -> Option<TabsProbe> {
        let st = &self.state;
        let bar = st.shell.tabbar_probe();
        // 表示名だけ（パス・内容は出さない：原則 V）。矩形はタブバーの計算上の位置（DIP）
        let tabs = st
            .tabs
            .iter()
            .zip(st.tabs.display_names())
            .filter_map(|(t, name)| {
                let rect = bar.tabs.iter().find(|(id, _)| *id == t.id.0)?.1;
                Some(TabProbeItem {
                    conflict: t.conflict,
                    confirm_next: t.confirm_on_next_save,
                    hash: Some(self.probe_tab_hash(t)),
                    id: t.id.0,
                    name,
                    dirty: t.is_dirty(),
                    ro: t.editor.read_only,
                    rect,
                    missing: t.missing,
                    tooltip_dir: t
                        .path
                        .as_deref()
                        .and_then(Path::parent)
                        .and_then(Path::file_name)
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                })
            })
            .collect();
        Some(TabsProbe {
            tabs,
            active: st.tabs.active_id().map(|t| t.0),
            scroll: bar.scroll,
            max_scroll: bar.max_scroll,
            arrows: bar.arrows,
            view: bar.view,
            arrow_left: bar.arrow_rects.map(|(l, _)| l),
            arrow_right: bar.arrow_rects.map(|(_, r)| r),
            hover: bar.hover,
            tooltip: bar.tooltip,
            dialog_target: st.dialog_target.map(|t| t.0),
            exiting: exit_flow::probe_code(st),
        })
    }

    fn menu_result(&mut self, win: &dyn Window, r: MenuOutcome) {
        if exit_flow::blocks_input(&self.state) {
            return;
        }
        self.state.tree_popup = None;
        // 変換中なら確定を依頼する（後回し。確定文字列は持ち主のタブへ届く：FR-020）
        if self.state.view.is_composing() {
            win.ime().complete();
        }
        let sc_owner = self.state.shell.popup_owner() == PopupOwner::SourceControl;
        let sc_entry = self.state.sc_menu_entry.take();
        let ctx = self.ctx();
        let res = self.state.shell.on_menu_result(r, &ctx);
        if sc_owner {
            if let (MenuOutcome::Selected(id), Some(entry_idx)) = (r, sc_entry) {
                self.apply_sc_menu_item(win, id, entry_idx);
            }
            self.sync_ime(win);
            return;
        }
        self.apply_input(res, win);
        self.sync_ime(win);
    }

    fn close_requested(&mut self, win: &dyn Window) {
        exit_flow::start(self, win);
    }

    /// `WM_QUERYENDSESSION`（S-29、M-021）：ダイアログなしで、まだ退避していない未保存のタブを UI スレッドで
    /// 同期に書く（ドキュメント済みの I/O の例外）。戻れば win32 が `TRUE` を返す。
    fn session_ending(&mut self, win: &dyn Window) {
        let st = &mut self.state;
        if st.term_cwd.is_some() {
            return; // 専用ウィンドウは退避に触らない（020 R-08）
        }
        let now = st.recovery.now();
        let out = st.recovery.session_ending(&st.tabs, now, win, &*st.clock);
        self.apply_recovery(out, win);
    }

    /// 測定時だけ（win32 が `ULIDE_PERF_READY` で絞る）：1＝UI スレッドでパニック、2＝ワーカーでパニック。
    fn perf_fault(&mut self, win: &dyn Window, kind: u32) {
        match kind {
            1 => panic!("perf fault (expected in test)"),
            2 => {
                let job = self.state.recovery.perf_panic_job();
                self.submit(win, job);
            }
            _ => {}
        }
    }

    fn dialog_done(&mut self, win: &dyn Window, tag: u32, result: DialogResult) {
        if let Some(i) = self.state.dialogs.iter().position(|p| p.tag == tag) {
            self.state.dialogs.remove(i);
        }
        // Git 変更破棄・Stash 削除確認・書き込みエラーダイアログ（単位 #22〜#24：tag 22〜29）
        if tag == messages::GIT_DISCARD_CONFIRM_TAG {
            match result {
                DialogResult::Button(messages::BTN_GIT_DISCARD) => {
                    if let Some(job) = self.state.git.confirm_discard() {
                        self.submit_git(win, job);
                        self.sync_source_control();
                        if self.state.shell.is_source_control_visible()
                            && let Some(r) = self.state.shell.tree_rect()
                        {
                            win.invalidate(Some(r));
                        }
                    }
                }
                _ => self.state.git.cancel_discard(),
            }
            self.sync_ime(win);
            return;
        }
        if tag == messages::GIT_STASH_CONFIRM_TAG {
            match result {
                DialogResult::Button(messages::BTN_GIT_STASH_DROP) => {
                    if let Some(plan) = self
                        .state
                        .git
                        .confirm_stash_drop(self.state.settings.git_status)
                    {
                        self.apply_git_write_plan(win, plan);
                    }
                }
                _ => self.state.git.cancel_stash_drop(),
            }
            self.sync_ime(win);
            return;
        }
        if matches!(
            tag,
            messages::GIT_DISCARD_ERROR_TAG
                | messages::GIT_COMMIT_ERROR_TAG
                | messages::GIT_BRANCH_ERROR_TAG
                | messages::GIT_STAGE_ERROR_TAG
                | messages::GIT_REMOTE_ERROR_TAG
                | messages::GIT_STASH_ERROR_TAG
        ) {
            self.sync_ime(win);
            return;
        }
        // 終了の確認（単位 #14：tag 19・20）
        if exit_flow::dialog_done(self, win, tag, &result) {
            return;
        }
        // 設定画面（単位 #14：tag 18）
        if tag == messages::SETTINGS_TAG {
            settings_flow::dialog_done(self);
            self.sync_ime(win);
            return;
        }
        // ターミナル（単位 #12：tag 16・17）
        if terminal_flow::on_dialog_done(&mut self.state, win, tag, &result) {
            self.sync_view_rect();
            self.update_status();
            self.sync_ime(win);
            self.close_term_window_if_empty(win); // E-301 の OK・C-009 の後（専用ウィンドウ）
            return;
        }
        // フォルダ選択・E-201（単位 #8：tag 9・10）
        if tree_ops::dialog_done(self, win, tag, &result)
            || workspace_flow::dialog_done(self, win, tag, &result)
        {
            self.sync_ime(win);
            return;
        }
        // 復元確認（C-003）は `RecoveryFlow` の流れ
        if tag == RECOVERY_TAG {
            let st = &mut self.state;
            let out = st.recovery.dialog_done(&result, &st.tabs, &*st.clock);
            self.apply_recovery(out, win);
            self.sync_ime(win);
            return;
        }
        // タブを閉じる確認（C-004）は controller の流れ（`FileFlow` は関与しない）
        if tag == CLOSE_CONFIRM_TAG {
            self.state.dialog_target = None;
            let answer = match result {
                DialogResult::Button(BTN_SAVE_CLOSE) => Answer::SaveAnd,
                DialogResult::Button(BTN_DISCARD_CLOSE) => Answer::DiscardAnd,
                _ => Answer::Cancel, // 失敗・取り消し・他のボタンは最も安全なキャンセル
            };
            self.close_answer(answer, win);
            self.sync_doc(win, true);
            self.sync_ime(win);
            return;
        }
        let mut fx = Vec::new();
        let mut result = result;
        // 選ばれたパスは正規化してから状態機械へ（状態機械は正規化しない）。失敗は選択の取り消しとして
        // 流れを終え、E-103（開く）／E-104（保存）を出す。
        if let DialogResult::Picked(p) = &result
            && let Some(cur) = self.state.flow.dialog()
            && cur.to_u32() == tag
        {
            match self.state.paths.normalize(p) {
                Ok(n) => result = DialogResult::Picked(n),
                Err(e) => {
                    let op = match cur {
                        DialogTag::PickSave { .. } => FileOp::Save,
                        _ => FileOp::Open,
                    };
                    fx.push(Effect::ShowError {
                        op,
                        err: CoreError::Platform(e),
                        name: file_name(p),
                    });
                    result = DialogResult::Cancelled;
                }
            }
        }
        fx.extend(
            self.state
                .flow
                .on_dialog_done(&self.state.tabs, tag, result),
        );
        self.run_effects(fx, win);
        self.sync_ime(win);
    }

    fn notified(&mut self, win: &dyn Window) {
        let start = Instant::now();
        loop {
            let Some(n) = self.state.workers.as_mut().and_then(Workers::try_recv) else {
                break;
            };
            self.on_notify(n, win);
            // 1 回の処理を 8 ms で切り上げ、残りは次の通知で（入力を待たせない：M-16）
            if start.elapsed() >= self.state.notify_budget {
                win.waker().wake();
                break;
            }
        }
        terminal_flow::on_launch_errors(&mut self.state, win); // 新しいウィンドウの起動の失敗（E-302）
        // ターミナルのイベントと出力の知らせ（ターミナルが無ければ何もしない：TF01）
        if terminal_flow::on_notified(&mut self.state, win)
            && self.state.shell.focus() == Area::Terminal
        {
            self.sync_ime(win); // カーソルのセルが動いたら IME の位置も（値が変わったときだけ OS を呼ぶ：TF10）
        }
        // 続きの構文解析（チャネルが空でも行う：`notified` は「起こされた」の意味：R-11）
        let st = &mut self.state;
        if let Some(tab) = st.tabs.active_mut() {
            st.view
                .continue_syntax(&mut tab.highlighter, &tab.editor, win);
        }
        // ファイルの読み込み・保存の完了で内容・読み取り専用が変わったときの検索し直し（R-11）
        find_flow::sync(self, win);
        self.sync_ime(win);
    }
}

impl AppHandler {
    fn apply_external(&mut self, win: &dyn Window, effects: Vec<crate::external_flow::XEffect>) {
        use crate::external_flow::XEffect;
        let mut tabs_changed = false;
        for effect in effects {
            match effect {
                XEffect::Job(job) => {
                    if matches!(job, Job::StatTabs { .. }) {
                        self.state.watch.stat_jobs += 1;
                    }
                    self.submit(win, job);
                }
                XEffect::ApplyReload(id, loaded) => {
                    let active = self.state.tabs.active_id() == Some(id);
                    if active {
                        self.save_active_view();
                    }
                    if self.state.tabs.reload(id, *loaded).is_some() {
                        self.state.git.invalidate_tab(id);
                        self.state.watch.reloads += 1;
                        win.mark_perf(PerfMark::FsApply);
                        win.shaper()
                            .forget_owner(ulide_platform::ui::layout_owner::text_owner(id.0));
                        if active {
                            self.after_active_changed(win);
                            self.state.view.set_highlighter_changed(win);
                        } else {
                            tabs_changed = true;
                        }
                    }
                }
                XEffect::Conflict(id) => {
                    self.state.tabs.mark_conflict(id);
                    tabs_changed = true;
                }
                XEffect::Missing(id) => {
                    self.state.tabs.mark_missing(&[id]);
                    tabs_changed = true;
                }
                XEffect::ClearMissing(id) => {
                    self.state.tabs.clear_missing(id);
                    tabs_changed = true;
                }
                XEffect::SetBaselineOnly(id, baseline) => {
                    self.state.tabs.set_baseline_only(id, baseline)
                }
                XEffect::KeepMine(id, baseline) => {
                    self.state.tabs.keep_mine(id, baseline);
                    tabs_changed = true;
                }
                XEffect::Notice(name) => self.state.shell.show_notice_timed(
                    win,
                    Notice {
                        warning: false,
                        id: messages::NOTICE_I001,
                        text: messages::i001(&name),
                    },
                    NOTICE_MS,
                ),
                XEffect::Progress(name, percent) => {
                    if let Some(rect) = self.state.shell.set_notice(Some(Notice {
                        warning: false,
                        id: messages::NOTICE_I002,
                        text: messages::i002_loading(&name, percent),
                    })) {
                        win.invalidate(Some(rect));
                    }
                }
                XEffect::ClearProgress => {
                    if self.state.shell.notice_id() == Some(messages::NOTICE_I002)
                        && let Some(rect) = self.state.shell.set_notice(None)
                    {
                        win.invalidate(Some(rect));
                    }
                }
                XEffect::Error(name, err) => self.show_error(win, FileOp::Open, &err, &name),
                // 競合の再読み込みでディスクと同じになった：退避内容を消す（M-014 §4.5）
                XEffect::DiscardRecovery(tab) => {
                    let st = &mut self.state;
                    let out = st.recovery.on_saved(tab, &st.tabs);
                    self.apply_recovery(out, win);
                }
                XEffect::Invalidate => tabs_changed = true,
            }
        }
        if tabs_changed {
            win.mark_perf(PerfMark::FsApply);
            self.tabs_changed(win);
        }
    }

    /// 復元の流れ（`RecoveryFlow`）が頼む作業を行う。C-003 は他のダイアログと同じ FIFO（`request_dialog`）に並ぶ。
    fn apply_recovery(&mut self, out: Vec<Out>, win: &dyn Window) {
        for o in out {
            match o {
                Out::Job(job) => self.submit(win, job),
                Out::Dialog(spec) => {
                    let req = DialogRequest::Task {
                        spec,
                        tag: RECOVERY_TAG,
                    };
                    self.request_dialog(win, req, Some("C-003"), None, "");
                }
                Out::Notice(n) => {
                    if let Some(r) = self.state.shell.set_notice(Some(n)) {
                        win.invalidate(Some(r));
                    }
                }
                Out::Log(r) => self.state.errlog.record(r),
                Out::TabAdded => {
                    self.sync_watches(win);
                    self.after_active_changed(win);
                }
                Out::Activate(id) => self.switch_to(win, |t| t.activate(id)),
                Out::CloseTab(id) => self.close_tab(id, win),
                // 自分が出した W-10x がまだ表示中のときだけ消す（他の通知に置き換わっていれば何もしない）
                Out::ClearNotice(id) => {
                    if self.state.shell.notice_id() == Some(id)
                        && let Some(r) = self.state.shell.set_notice(None)
                    {
                        win.invalidate(Some(r));
                    }
                }
            }
        }
    }

    /// ワーカーの結果を状態機械へ渡す。
    pub(crate) fn on_notify(&mut self, n: Notify, win: &dyn Window) {
        // ワークスペースの列挙・名前一覧・検索（単位 #8）
        let n = match n {
            Notify::DirListed {
                req,
                rev,
                node,
                chunk,
                last,
                result,
            } => {
                workspace_flow::on_dir_listed(self, win, (req, rev, node), chunk, last, result);
                return;
            }
            Notify::IndexChunk {
                req,
                rev,
                chunk,
                cursor,
                truncated,
            } => {
                workspace_flow::on_index_chunk(self, win, (req, rev), chunk, cursor, truncated);
                return;
            }
            Notify::QueryDone { req, result } => {
                workspace_flow::on_query_done(self, win, req, result);
                return;
            }
            Notify::OpDone {
                req,
                result,
                affected,
            } => {
                tree_ops::on_op_done(self, win, req, result, affected);
                return;
            }
            Notify::RecycleDone {
                req,
                result,
                affected,
            } => {
                tree_ops::on_recycle_done(self, win, req, result, affected);
                return;
            }
            Notify::RemovedVerified { req, result } => {
                tree_ops::on_removed_verified(self, win, req, result);
                return;
            }
            Notify::FsChanged(event) => {
                use ulide_platform::watch::WatchEvent;
                let (id, changes, mut all): (_, &[_], _) = match &event {
                    WatchEvent::Changed {
                        id,
                        changes,
                        overflow,
                    } => (*id, changes, *overflow),
                    WatchEvent::Gone(id) => (*id, &[], true),
                    WatchEvent::Failed(id, _) => {
                        if self.state.watch.is_git_dir_watch(*id) {
                            self.state.watch.retire(*id);
                        } else if let Some((_, workspace)) = self.state.watch.target_path(*id) {
                            self.state.watch.retire(*id);
                            self.watch_warning(win, workspace);
                        }
                        return;
                    }
                };
                if self.state.watch.is_git_dir_watch(id) {
                    match &event {
                        WatchEvent::Gone(_) => {
                            self.state.watch.retire(id);
                            self.arm_git_debounce(win, true);
                        }
                        WatchEvent::Changed {
                            changes, overflow, ..
                        } => {
                            if *overflow
                                || changes.iter().any(|c| {
                                    ulide_core::git::is_git_dir_trigger_path(
                                        &c.rel.to_string_lossy(),
                                    )
                                })
                            {
                                self.arm_git_debounce(win, false);
                            }
                        }
                        WatchEvent::Failed(_, _) => {}
                    }
                    return;
                }
                if let Some((root, workspace)) = self.state.watch.target_path(id) {
                    if matches!(event, WatchEvent::Changed { .. }) {
                        all |= std::mem::take(&mut self.state.watch.force_overflow);
                        self.state.watch.batches += 1;
                        self.state.watch.overflows += u64::from(all);
                        if all {
                            // 監視のあふれ（種類・コード・パスなし：重複は 1 分に 1 回）
                            self.state.log(
                                Level::Warn,
                                "watch",
                                "watch_overflow",
                                None,
                                None,
                                None,
                            );
                        }
                    }
                    if matches!(event, WatchEvent::Gone(_)) {
                        self.state.watch.retire(id);
                        if workspace {
                            workspace_flow::watched_root_gone(self, win);
                        }
                    }
                    let filtered;
                    let effective_changes: &[ulide_platform::watch::Change] =
                        if workspace && matches!(event, WatchEvent::Changed { .. }) {
                            if all {
                                self.arm_git_debounce(win, false);
                            }
                            let rules = self
                                .state
                                .ws
                                .workspace
                                .as_ref()
                                .map(|ws| Arc::clone(&ws.rules));
                            if let Some(rules) = rules {
                                let (non_excluded, git_trigger) =
                                    crate::watch_flow::split_git_changes(changes, &rules);
                                if git_trigger {
                                    let dot_git = self.state.git.status().is_none()
                                        && changes.iter().any(|c| {
                                            ulide_core::git::is_dot_git_trigger(
                                                &c.rel.to_string_lossy(),
                                            )
                                        });
                                    self.arm_git_debounce(win, dot_git);
                                }
                                filtered = non_excluded;
                                &filtered
                            } else {
                                changes
                            }
                        } else {
                            changes
                        };
                    if all || !effective_changes.is_empty() {
                        let ids = crate::watch_flow::affected_tabs(
                            &self.state.tabs,
                            &*self.state.paths,
                            &root,
                            effective_changes,
                            all,
                        );
                        let ids: Vec<TabId> = ids
                            .into_iter()
                            .filter(|&tab_id| !self.state.git.is_discarding(tab_id))
                            .collect();
                        let effects = self.state.external.fs_tabs(&self.state.tabs, ids);
                        self.apply_external(win, effects);
                        if workspace && matches!(event, WatchEvent::Changed { .. }) {
                            let names = self.state.watch.external_names(
                                &*self.state.paths,
                                &root,
                                effective_changes,
                            );
                            workspace_flow::apply_watch_changes(self, win, &names, all);
                        }
                    }
                }
                return;
            }
            Notify::TabsStat { req, results } => {
                let effects = self
                    .state
                    .external
                    .stat_done(&self.state.tabs, req, results);
                self.apply_external(win, effects);
                return;
            }
            Notify::Progress { req, done, total }
                if crate::external_flow::ExternalFlow::owns_reload(req) =>
            {
                if let Some(effect) =
                    self.state
                        .external
                        .progress(&self.state.tabs, req, done, total)
                {
                    self.apply_external(win, vec![effect]);
                }
                return;
            }
            Notify::Loaded { req, result }
                if crate::external_flow::ExternalFlow::owns_reload(req) =>
            {
                let effects = self.state.external.loaded(&self.state.tabs, req, result);
                self.apply_external(win, effects);
                return;
            }
            Notify::Classified {
                req,
                rev,
                files,
                dirs,
            } => {
                workspace_flow::on_classified(self, win, req, rev, files, dirs);
                return;
            }
            Notify::Recovery(RecoveryNote::Panicked) => {
                // 試験用のワーカーのパニック（`WM_APP + 0x54`(2)）：他のジョブのパニックと同じく E-901
                let err = CoreError::Platform(ulide_platform::PlatformError::new(
                    ErrorKind::Internal,
                    0,
                    None,
                ));
                self.show_error(win, FileOp::Save, &err, "");
                return;
            }
            Notify::Recovery(note) => {
                // 復元のタブはアクティブになるので、先に今のタブの表示位置を書き戻す
                if matches!(note, RecoveryNote::EntryRead { .. }) {
                    self.save_active_view();
                }
                let st = &mut self.state;
                let now = st.recovery.now();
                let out = st
                    .recovery
                    .on_note(note, now, &mut st.tabs, win, &*st.clock);
                self.apply_recovery(out, win);
                return;
            }
            Notify::GitStatus {
                repo_gen,
                manual,
                outcome,
                runner_calls,
                ..
            } => {
                self.on_git_status_done(win, repo_gen, manual, outcome, runner_calls);
                return;
            }
            Notify::GitDiff {
                repo_gen,
                tab,
                doc_rev,
                hunks,
                runner_calls,
                ..
            } => {
                self.on_git_diff_done(win, repo_gen, TabId(tab), doc_rev, hunks, runner_calls);
                return;
            }
            Notify::GitDiffUnified {
                req,
                repo_gen,
                source_path,
                repo_rel,
                scope,
                warn_unsaved,
                result,
            } => {
                self.on_git_diff_unified_done(
                    win,
                    (req, repo_gen),
                    source_path,
                    repo_rel,
                    scope,
                    warn_unsaved,
                    result,
                );
                return;
            }
            Notify::GitDiscard {
                req,
                repo_gen,
                tab_id,
                path,
                result,
            } => {
                self.on_git_discard_done(win, req, repo_gen, TabId(tab_id), path, result);
                return;
            }
            Notify::GitWriteDone {
                req,
                repo_gen,
                op,
                result,
            } => {
                self.on_git_write_done(win, req, repo_gen, op, result);
                return;
            }
            Notify::GitBranches {
                req,
                repo_gen,
                result,
            } => {
                self.on_git_branches_done(win, req, repo_gen, result);
                return;
            }
            Notify::GitStashes {
                req,
                repo_gen,
                result,
            } => {
                self.on_git_stashes_done(win, req, repo_gen, result);
                return;
            }
            Notify::GitFileHistory {
                req,
                repo_gen,
                source_path,
                repo_rel,
                result,
            } => {
                self.on_git_file_history_done(win, req, repo_gen, source_path, repo_rel, result);
                return;
            }
            Notify::GitBlame {
                req,
                repo_gen,
                source_path,
                repo_rel,
                target_line,
                result,
            } => {
                self.on_git_blame_done(
                    win,
                    req,
                    repo_gen,
                    source_path,
                    repo_rel,
                    target_line,
                    result,
                );
                return;
            }
            n => n,
        };
        if let Notify::Found {
            req,
            tab,
            revision,
            result,
        } = n
        {
            find_flow::on_found(self, win, req, tab, revision, result);
            return;
        }
        if matches!(n, Notify::Loaded { .. }) {
            win.mark_load_done(); // 測定時だけ意味がある（それ以外は何もしない）
        }
        self.flow_in(FlowIn::from(n), win);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_platform::fake::{FakeFs, FakePaths, FakeRecycle, FakeWindow, RecordingRenderer};
    use ulide_platform::ui::{FontRole, MouseButton, MouseKind, PopupEntry};
    use ulide_ui::{Area, LIGHT};

    use crate::file_flow::CLOSE_CONFIRM_TAG;

    // 単位 #21：Git 状態表示の結線テスト（`FakeGitRunner` を注入）
    mod git_tests;

    type FakeWatchSlot = std::rc::Rc<std::cell::RefCell<Option<ulide_platform::fake::FakeWatch>>>;

    fn with_test_watcher(h: AppHandler) -> (AppHandler, FakeWatchSlot) {
        test_watch_factory(h, false)
    }

    fn test_watch_factory(h: AppHandler, fail_first: bool) -> (AppHandler, FakeWatchSlot) {
        let slot: FakeWatchSlot = Default::default();
        let capture = slot.clone();
        let handler = h.with_watch_factory(Box::new(move |sink, _| {
            let watch = ulide_platform::fake::FakeWatch::new(sink);
            if fail_first {
                watch.fail_next(ulide_platform::ErrorKind::PermissionDenied);
            }
            *capture.borrow_mut() = Some(watch.clone());
            Box::new(watch)
        }));
        (handler, slot)
    }

    fn open_test_workspace(h: &mut AppHandler, w: &FakeWindow, root: &str) {
        workspace_flow::open_folder(h, w);
        h.dialog_done(
            w,
            workspace_flow::WS_PICK_TAG,
            DialogResult::Picked(PathBuf::from(root)),
        );
        wait(h, w, |h| {
            h.state
                .ws
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.tree.root_path() == Path::new(root) && ws.pending.is_empty())
        });
    }

    #[test]
    fn ax01_startup_does_not_construct_a_watcher() {
        let (h, w) = setup();
        let (mut h, slot) = with_test_watcher(h);
        h.sync_watches(&w);
        assert!(h.state.watch.watch.is_none());
        assert!(slot.borrow().is_none());
    }

    #[test]
    fn ax02_opening_a_workspace_registers_one_filtered_recursive_watch() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        fs.put("C:/ws/main.rs", "");
        open_test_workspace(&mut h, &w, "C:/ws");
        let watch = slot.borrow().clone().unwrap();
        let active = watch.active();
        assert_eq!(watch.calls().len(), 1);
        assert_eq!(active.len(), 1);
        assert!(active[0].2);
        assert!(!watch.accepts(active[0].0, Path::new(".git/HEAD")));
        assert!(watch.accepts(active[0].0, Path::new("main.rs")));
    }

    #[test]
    fn ax03_external_file_uses_its_parent_and_emits_a_worker_notice() {
        use ulide_platform::watch::WatchEvent;
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        open_text(&mut h, &w, &fs, "C:/a/x.txt", "body");
        let watch = slot.borrow().clone().unwrap();
        let active = watch.active();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].1, Path::new("C:/a"));
        assert!(!active[0].2);
        let event = WatchEvent::Gone(active[0].0);
        watch.emit(event.clone());
        let Some(Notify::FsChanged(received)) = h.state.workers.as_mut().unwrap().try_recv() else {
            panic!("expected watcher notification")
        };
        assert_eq!(received, event);
    }

    #[test]
    fn ax04_last_tab_in_a_folder_releases_the_shared_watch() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        open_text(&mut h, &w, &fs, "C:/a/x.txt", "one");
        let first = h.state.tabs.active_id().unwrap();
        open_text(&mut h, &w, &fs, "C:/a/y.txt", "two");
        let second = h.state.tabs.active_id().unwrap();
        let watch = slot.borrow().clone().unwrap();
        assert_eq!(watch.calls().len(), 1);
        let id = watch.active()[0].0;
        h.close_tab(first, &w);
        assert!(watch.removed().is_empty());
        h.close_tab(second, &w);
        assert_eq!(watch.removed(), [id]);
        assert!(watch.active().is_empty());
    }

    #[test]
    fn ax05_replacing_the_workspace_keeps_tabs_under_the_old_root_watched() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        fs.put("C:/new/main.rs", "");
        open_text(&mut h, &w, &fs, "C:/old/a.rs", "body");
        open_test_workspace(&mut h, &w, "C:/old");
        let watch = slot.borrow().clone().unwrap();
        let old_root = watch.active()[0].0;
        assert!(watch.active()[0].2);
        open_test_workspace(&mut h, &w, "C:/new");
        let active = watch.active();
        assert!(watch.removed().contains(&old_root));
        assert!(
            active
                .iter()
                .any(|(_, path, recursive)| path == Path::new("C:/new") && *recursive)
        );
        assert!(
            active
                .iter()
                .any(|(_, path, recursive)| path == Path::new("C:/old") && !*recursive)
        );
    }

    #[test]
    fn ax09_ide_save_echo_does_not_reload_the_document() {
        use ulide_platform::watch::{Change, ChangeKind, WatchEvent};
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        open_text(&mut h, &w, &fs, "C:/a/a.txt", "before");
        h.char_input(&w, "edit ");
        h.dispatch(Command::FileSave, &w);
        wait(&mut h, &w, |h| !h.state.tabs.active().unwrap().is_dirty());
        let revision = h.state.tabs.active().unwrap().editor.buffer.revision();
        let watch = slot.borrow().clone().unwrap();
        let before = fs.stat_threads().len();
        watch.emit(WatchEvent::Changed {
            id: watch.active()[0].0,
            changes: vec![Change {
                rel: PathBuf::from("a.txt"),
                kind: ChangeKind::RenamedTo,
            }],
            overflow: false,
        });
        wait(&mut h, &w, |_| fs.stat_threads().len() > before);
        h.notified(&w);
        let tab = h.state.tabs.active().unwrap();
        assert_eq!(tab.editor.buffer.revision(), revision);
        assert!(!tab.conflict);
        assert_ne!(h.state.shell.notice_id(), Some(messages::NOTICE_I001));
    }

    fn watcher_event(
        h: &mut AppHandler,
        w: &FakeWindow,
        slot: &FakeWatchSlot,
        names: &[&str],
        overflow: bool,
    ) {
        use ulide_platform::watch::{Change, ChangeKind, WatchEvent};
        let root = slot
            .borrow()
            .as_ref()
            .unwrap()
            .active()
            .into_iter()
            .find(|(_, _, recursive)| *recursive)
            .unwrap()
            .0;
        let changes = names
            .iter()
            .map(|name| Change {
                rel: PathBuf::from(name),
                kind: ChangeKind::Added,
            })
            .collect();
        h.on_notify(
            Notify::FsChanged(WatchEvent::Changed {
                id: root,
                changes,
                overflow,
            }),
            w,
        );
    }

    fn setup_watched_source() -> (
        AppHandler,
        FakeWindow,
        Arc<FakeFs>,
        FakeWatchSlot,
        ulide_core::workspace::NodeId,
    ) {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        fs.put("C:/ws/src/a.rs", "body");
        open_test_workspace(&mut h, &w, "C:/ws");
        let dir = h
            .state
            .ws
            .workspace
            .as_ref()
            .unwrap()
            .tree
            .node_by_path(Path::new("C:/ws/src"))
            .unwrap();
        workspace_flow::expand(&mut h, &w, dir);
        wait(&mut h, &w, |h| {
            h.state.ws.workspace.as_ref().unwrap().pending.is_empty()
        });
        (h, w, fs, slot, dir)
    }

    #[test]
    fn ax06_change_in_loaded_source_reloads_it_once() {
        let (mut h, w, fs, slot, dir) = setup_watched_source();
        let prior = h.state.ws.listings;
        fs.put("C:/ws/src/b.rs", "");
        watcher_event(&mut h, &w, &slot, &["src/b.rs"], false);
        assert_eq!(h.state.ws.listings, prior + 1);
        assert!(
            h.state
                .ws
                .workspace
                .as_ref()
                .unwrap()
                .pending
                .values()
                .any(|node| *node == dir)
        );
        wait(&mut h, &w, |h| {
            h.state.ws.workspace.as_ref().unwrap().pending.is_empty()
        });
        assert!(
            h.state
                .ws
                .workspace
                .as_ref()
                .unwrap()
                .tree
                .node_by_path(Path::new("C:/ws/src/b.rs"))
                .is_some()
        );
    }

    #[test]
    fn ax07_notifications_during_reload_request_only_one_followup() {
        let (mut h, w, fs, slot, _) = setup_watched_source();
        let prior = h.state.ws.listings;
        for name in ["b.rs", "c.rs", "d.rs"] {
            fs.put(format!("C:/ws/src/{name}"), "");
            let relative = format!("src/{name}");
            watcher_event(&mut h, &w, &slot, &[&relative], false);
        }
        assert_eq!(h.state.ws.listings, prior + 1);
        wait(&mut h, &w, |h| {
            h.state.ws.workspace.as_ref().unwrap().pending.is_empty()
        });
        assert_eq!(h.state.ws.listings, prior + 2);
    }

    #[test]
    fn ax08_ide_creation_echo_does_not_repeat_directory_listing() {
        let (mut h, w, fs, slot, dir) = setup_watched_source();
        let ws = h.state.ws.workspace.as_ref().unwrap();
        h.state.tree_view.select(dir, &ws.tree);
        h.state.shell.set_focus(Area::Tree);
        let prior = h.state.ws.listings;
        h.dispatch(Command::TreeNewFolder, &w);
        h.char_input(&w, "local");
        h.key_down(
            &w,
            KeyEvent {
                vk: 0x0D,
                ctrl: false,
                shift: false,
                alt: false,
                repeat: false,
                composing: false,
            },
        );
        wait(&mut h, &w, |h| {
            fs.file(Path::new("C:/ws/src/local")).is_some()
                && h.state.tree_op.is_none()
                && h.state.ws.workspace.as_ref().unwrap().pending.is_empty()
        });
        assert_eq!(h.state.ws.listings, prior + 1);
        watcher_event(&mut h, &w, &slot, &["src/local"], false);
        assert_eq!(h.state.ws.listings, prior + 1);
    }

    #[test]
    fn ax11_overflow_refreshes_loaded_directories_and_discards_closed_index() {
        let (mut h, w, fs, slot, _) = setup_watched_source();
        open_file(&mut h, &w, "C:/ws/src/a.rs");
        workspace_flow::toggle_quick_open(&mut h, &w);
        wait(&mut h, &w, |h| {
            h.state
                .ws
                .workspace
                .as_ref()
                .unwrap()
                .index
                .as_ref()
                .is_some_and(|index| index.state() == ulide_core::workspace::IndexState::Complete)
        });
        workspace_flow::close_quick_open(&mut h, &w, true);
        let prior = h.state.ws.listings;
        let stats = fs.stat_threads().len();
        watcher_event(&mut h, &w, &slot, &[], true);
        assert_eq!(h.state.ws.listings, prior + 2);
        assert!(h.state.ws.workspace.as_ref().unwrap().index.is_none());
        wait(&mut h, &w, |_| fs.stat_threads().len() > stats);
    }

    #[test]
    fn ax12_overflow_restarts_the_index_while_quick_open_is_visible() {
        let (mut h, w, fs, slot, _) = setup_watched_source();
        workspace_flow::toggle_quick_open(&mut h, &w);
        wait(&mut h, &w, |h| {
            h.state
                .ws
                .workspace
                .as_ref()
                .unwrap()
                .index
                .as_ref()
                .is_some_and(|index| index.state() == ulide_core::workspace::IndexState::Complete)
        });
        fs.put("C:/ws/b.rs", "");
        watcher_event(&mut h, &w, &slot, &[], true);
        assert!(h.state.quick_open.is_some());
        let current = |h: &AppHandler| {
            h.state
                .ws
                .workspace
                .as_ref()
                .unwrap()
                .index
                .as_ref()
                .unwrap()
                .state()
        };
        assert_eq!(current(&h), ulide_core::workspace::IndexState::Building);
        wait(&mut h, &w, |h| {
            current(h) == ulide_core::workspace::IndexState::Complete
        });
        assert_eq!(
            h.state
                .ws
                .workspace
                .as_ref()
                .unwrap()
                .index
                .as_ref()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn ax13_lost_workspace_marks_root_and_checks_open_tabs() {
        use ulide_platform::watch::WatchEvent;
        let (mut h, w, fs, slot, _) = setup_watched_source();
        open_file(&mut h, &w, "C:/ws/src/a.rs");
        let tab = h.state.tabs.active_id().unwrap();
        let id = slot.borrow().as_ref().unwrap().active()[0].0;
        assert!(fs.delete_permanent(Path::new("C:/ws")).is_ok());
        h.on_notify(Notify::FsChanged(WatchEvent::Gone(id)), &w);
        wait(&mut h, &w, |h| h.state.tabs.get(tab).unwrap().missing);
        assert!(h.state.ws.workspace.as_ref().unwrap().root_missing);
        assert!(
            workspace_flow::probe_tree(&h)
                .unwrap()
                .root
                .unwrap()
                .contains(messages::ROOT_MISSING)
        );
        assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_W201));
        assert!(slot.borrow().as_ref().unwrap().removed().contains(&id));
    }

    #[test]
    fn ax10_deleted_directory_stats_all_descendant_tabs() {
        use ulide_platform::watch::{Change, ChangeKind, WatchEvent};
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        open_text(&mut h, &w, &fs, "C:/ws/src/a.rs", "one");
        let a = h.state.tabs.active_id().unwrap();
        open_text(&mut h, &w, &fs, "C:/ws/src/b.rs", "two");
        let b = h.state.tabs.active_id().unwrap();
        open_test_workspace(&mut h, &w, "C:/ws");
        let watch = slot.borrow().clone().unwrap();
        let id = watch.active()[0].0;
        assert!(watch.active()[0].2);
        assert!(fs.delete_permanent(Path::new("C:/ws/src")).is_ok());
        watch.emit(WatchEvent::Changed {
            id,
            changes: vec![Change {
                rel: PathBuf::from("src"),
                kind: ChangeKind::Removed,
            }],
            overflow: false,
        });
        wait(&mut h, &w, |h| {
            [a, b]
                .iter()
                .all(|id| h.state.tabs.get(*id).unwrap().missing)
        });
        assert_eq!(tab_text(&h, a), "one");
        assert_eq!(tab_text(&h, b), "two");
    }

    #[test]
    fn ax14_lost_individual_folder_releases_watch_and_sets_missing() {
        use ulide_platform::watch::WatchEvent;
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        let tab = open_conflict(&mut h, &w, &fs, &slot);
        let local = tab_text(&h, tab);
        let watch = slot.borrow().clone().unwrap();
        let id = watch.active()[0].0;
        assert!(fs.delete_permanent(Path::new("C:/a")).is_ok());
        watch.emit(WatchEvent::Gone(id));
        wait(&mut h, &w, |h| h.state.tabs.get(tab).unwrap().missing);
        let tab_state = h.state.tabs.get(tab).unwrap();
        assert!(!tab_state.conflict);
        assert_eq!(tab_text(&h, tab), local);
        assert!(h.state.shell.conflict_bar().is_none());
        assert_ne!(h.state.shell.notice_id(), Some(messages::NOTICE_W201));
        assert_eq!(watch.removed(), [id]);
    }

    #[test]
    fn ax15_failed_root_watch_warns_but_keeps_workspace_open() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = test_watch_factory(h, true);
        fs.put("C:/ws/file.txt", "");
        open_test_workspace(&mut h, &w, "C:/ws");
        assert!(h.state.ws.workspace.is_some());
        assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_W201));
        let watch = slot.borrow().clone().unwrap();
        assert!(watch.active().is_empty());
        h.state.shell.set_notice(None);
        watch.fail_next(ulide_platform::ErrorKind::PermissionDenied);
        h.sync_watches(&w);
        assert_eq!(h.state.shell.notice_id(), None);
    }

    #[test]
    fn ax16_failure_on_another_workspace_warns_again() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = test_watch_factory(h, true);
        fs.put("C:/ws/file.txt", "");
        fs.put("C:/other/file.txt", "");
        open_test_workspace(&mut h, &w, "C:/ws");
        h.state.shell.set_notice(None);
        slot.borrow()
            .as_ref()
            .unwrap()
            .fail_next(ulide_platform::ErrorKind::PermissionDenied);
        open_test_workspace(&mut h, &w, "C:/other");
        assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_W201));
    }

    #[test]
    fn ax17_outside_watch_warns_only_once_per_run() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = test_watch_factory(h, true);
        open_text(&mut h, &w, &fs, "C:/a/a.txt", "body");
        assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_W201));
        h.state.shell.set_notice(None);
        slot.borrow()
            .as_ref()
            .unwrap()
            .fail_next(ulide_platform::ErrorKind::PermissionDenied);
        open_text(&mut h, &w, &fs, "C:/b/b.txt", "body");
        assert_eq!(h.state.shell.notice_id(), None);
    }

    #[test]
    fn watch_failure_notification_releases_watch_and_preserves_tab() {
        use ulide_platform::{ErrorKind, PlatformError, watch::WatchEvent};
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        open_text(&mut h, &w, &fs, "C:/a/a.txt", "body");
        let watch = slot.borrow().clone().unwrap();
        let id = watch.active()[0].0;
        h.on_notify(
            Notify::FsChanged(WatchEvent::Failed(
                id,
                PlatformError::new(ErrorKind::Io, 1, None),
            )),
            &w,
        );
        assert!(watch.active().is_empty());
        assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_W201));
        assert!(!h.state.tabs.active().unwrap().missing);
    }

    #[test]
    fn ax23_idle_watch_has_no_timers_or_redraws_and_closes_cleanly() {
        let (mut h, w, _, slot, _) = setup_watched_source();
        let watch = slot.borrow().clone().unwrap();
        w.timer_log.borrow_mut().clear();
        w.invalidations.borrow_mut().clear();
        let before = h.probe_watch().unwrap().batches;
        std::thread::sleep(Duration::from_secs(5));
        h.notified(&w);
        assert_eq!(h.probe_watch().unwrap().batches, before);
        assert!(w.timer_log.borrow().is_empty());
        assert!(w.invalidations.borrow().is_empty());
        h.close_requested(&w);
        assert!(watch.active().is_empty());
        assert!(!h.probe_watch().unwrap().thread);
    }

    #[test]
    fn ax22_many_changes_submit_stat_off_the_ui_thread() {
        use ulide_platform::watch::{Change, ChangeKind, WatchEvent};
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        for n in 0..50 {
            let path = format!("C:/watch/file-{n}.txt");
            fs.put(path.clone(), "text");
            h.state.tabs.open_loaded(
                PathBuf::from(&path),
                ulide_core::fileio::Loaded {
                    buffer: ulide_core::buffer::Buffer::from_text("text", Eol::Lf),
                    baseline: ulide_platform::fs::Baseline::default(),
                    final_path: PathBuf::from(path),
                    read_only: false,
                },
            );
        }
        h.sync_watches(&w);
        let watch = slot.borrow().clone().unwrap();
        let changes = (0..2_000)
            .map(|n| Change {
                rel: PathBuf::from(format!("file-{n}.txt")),
                kind: ChangeKind::Modified,
            })
            .collect();
        let start = Instant::now();
        h.on_notify(
            Notify::FsChanged(WatchEvent::Changed {
                id: watch.active()[0].0,
                changes,
                overflow: false,
            }),
            &w,
        );
        let elapsed = start.elapsed();
        assert!(
            elapsed <= Duration::from_millis(8),
            "UI work took {elapsed:?}"
        );
        wait(&mut h, &w, |_| fs.stat_threads().len() >= 50);
        assert!(
            fs.stat_threads()
                .iter()
                .all(|thread| *thread != std::thread::current().id())
        );
    }

    #[test]
    fn ax21_closing_the_window_shuts_down_the_watcher() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        open_text(&mut h, &w, &fs, "C:/a/x.txt", "body");
        let watch = slot.borrow().clone().unwrap();
        assert!(!watch.active().is_empty());
        h.close_requested(&w);
        assert!(watch.active().is_empty());
        assert!(h.state.watch.watch.is_none());
    }

    fn open_conflict(
        h: &mut AppHandler,
        w: &FakeWindow,
        fs: &FakeFs,
        slot: &FakeWatchSlot,
    ) -> TabId {
        use ulide_platform::watch::{Change, ChangeKind, WatchEvent};
        open_text(h, w, fs, "C:/a/a.txt", "original");
        let id = h.state.tabs.active_id().unwrap();
        h.char_input(w, "local ");
        fs.put("C:/a/a.txt", "external");
        let watch = slot.borrow().clone().unwrap();
        watch.emit(WatchEvent::Changed {
            id: watch.active()[0].0,
            changes: vec![Change {
                rel: PathBuf::from("a.txt"),
                kind: ChangeKind::Modified,
            }],
            overflow: false,
        });
        wait(h, w, |h| h.state.tabs.get(id).unwrap().conflict);
        id
    }

    #[test]
    fn ax18_saving_a_conflict_prompts_before_writing_and_can_cancel() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        let id = open_conflict(&mut h, &w, &fs, &slot);
        let local = tab_text(&h, id);
        h.dispatch(Command::FileSave, &w);
        assert_eq!(last_dialog_tag(&w), 6);
        assert!(fs.writes().is_empty());
        h.dialog_done(&w, 6, DialogResult::Cancelled);
        assert!(h.state.tabs.get(id).unwrap().conflict);
        assert_eq!(tab_text(&h, id), local);
        assert!(fs.writes().is_empty());
    }

    #[test]
    fn ax19_keep_then_confirm_overwrite_saves_the_local_edit() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        let id = open_conflict(&mut h, &w, &fs, &slot);
        h.dispatch(Command::ConflictKeep, &w);
        let tab = h.state.tabs.get(id).unwrap();
        assert!(!tab.conflict && tab.confirm_on_next_save);
        let local = tab_text(&h, id);
        h.dispatch(Command::FileSave, &w);
        assert_eq!(last_dialog_tag(&w), 6);
        assert!(fs.writes().is_empty());
        h.dialog_done(&w, 6, DialogResult::Button(messages::BTN_OVERWRITE));
        wait(&mut h, &w, |h| !h.state.tabs.get(id).unwrap().is_dirty());
        let tab = h.state.tabs.get(id).unwrap();
        assert!(!tab.confirm_on_next_save && tab.ack.is_none());
        assert_eq!(fs.writes()[0].bytes, local.as_bytes());
    }

    #[test]
    fn ax20_canceling_overwrite_aborts_save_and_close() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        let id = open_conflict(&mut h, &w, &fs, &slot);
        h.dispatch(Command::ConflictKeep, &w);
        h.dispatch(Command::TabClose, &w);
        assert_eq!(last_dialog_tag(&w), CLOSE_CONFIRM_TAG);
        h.dialog_done(&w, CLOSE_CONFIRM_TAG, DialogResult::Button(BTN_SAVE_CLOSE));
        assert_eq!(last_dialog_tag(&w), 6);
        h.dialog_done(&w, 6, DialogResult::Cancelled);
        assert!(h.state.tabs.get(id).is_some());
        assert!(h.state.close_flow.is_none());
        assert!(fs.writes().is_empty());
    }

    #[test]
    fn ax24_bar_and_command_context_follow_the_active_tab() {
        let (h, w, fs) = setup_fs();
        let (mut h, slot) = with_test_watcher(h);
        let conflict = open_conflict(&mut h, &w, &fs, &slot);
        assert!(h.state.shell.conflict_bar().is_some() && h.ctx().active_conflict);
        open_text(&mut h, &w, &fs, "C:/a/b.txt", "other");
        assert!(h.state.shell.conflict_bar().is_none() && !h.ctx().active_conflict);
        h.dispatch(Command::TabActivate(conflict.0), &w);
        assert!(h.state.shell.conflict_bar().is_some() && h.ctx().active_conflict);
        h.dispatch(Command::ConflictReload, &w);
        wait(&mut h, &w, |h| {
            !h.state.tabs.get(conflict).unwrap().conflict
        });
        assert_eq!(tab_text(&h, conflict), "external");
        assert!(h.state.shell.conflict_bar().is_none());
    }

    fn setup() -> (AppHandler, FakeWindow) {
        let (h, w, _fs) = setup_fs();
        (h, w)
    }

    fn setup_fs() -> (AppHandler, FakeWindow, Arc<FakeFs>) {
        let fs = Arc::new(FakeFs::new());
        let h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::new()),
            Arc::new(FakeRecycle::new(fs.clone())),
        );
        (h, FakeWindow::default(), fs)
    }

    fn size() -> SizeDip {
        SizeDip { w: 800.0, h: 600.0 }
    }

    #[test]
    fn close_without_errors_creates_no_log_thread() {
        let fs = Arc::new(FakeFs::new());
        let log = Arc::new(ErrLog::new(fs.clone(), || None));
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::new()),
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_errlog(log.clone())
        .with_clock(Arc::new(UtcClock));
        let w = FakeWindow::default();
        h.close(&w, false);
        assert!(!log.stats().thread);
        assert_eq!(log.stats().records, 0);
        assert!(h.state.now_ms() > 0);
    }

    #[test]
    fn app_exit_requests_close() {
        let (mut h, w) = setup();
        h.dispatch(Command::AppExit, &w);
        assert_eq!(w.close_requests.get(), 1);
    }

    #[test]
    fn toggle_tree_invalidates_and_changes_state() {
        let (mut h, w) = setup();
        let before = h.state().shell.panels().tree_visible;
        h.dispatch(Command::ViewToggleTree, &w);
        assert_eq!(w.invalidations.borrow().as_slice(), &[None]);
        assert_ne!(h.state().shell.panels().tree_visible, before);
    }

    #[test]
    fn unavailable_command_does_nothing() {
        let (mut h, w) = setup();
        // ターミナルが無いときの `TerminalCopy` は何もしない（利用可能でも対象が無い）
        h.dispatch(Command::TerminalCopy, &w);
        assert!(w.invalidations.borrow().is_empty());
        assert_eq!(w.close_requests.get(), 0);
    }

    #[test]
    fn resized_sets_size_invalidates_and_sets_title_once() {
        let (mut h, w) = setup();
        h.resized(&w, size());
        assert_eq!(w.invalidations.borrow().as_slice(), &[None]);
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("無題-1 — Ultra Lightweight IDE")
        );
        // 2 回目以降はタイトルを触らない
        *w.title.borrow_mut() = None;
        h.resized(&w, SizeDip { w: 900.0, h: 700.0 });
        assert_eq!(w.invalidations.borrow().len(), 2);
        assert_eq!(*w.title.borrow(), None);
    }

    #[test]
    fn close_requested_closes() {
        let (mut h, w) = setup();
        h.close_requested(&w);
        assert_eq!(w.close_requests.get(), 1);
    }

    #[test]
    fn paint_draws_after_resize() {
        let (mut h, w) = setup();
        h.resized(&w, size());
        let mut r = RecordingRenderer::new();
        let dirty = RectDip {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
        };
        h.paint(&w, &mut r, dirty);
        assert!(!r.ops.is_empty());
    }

    #[test]
    fn mouse_outside_splitter_is_harmless_and_keys_unhandled() {
        let (mut h, w) = setup();
        h.resized(&w, size());
        w.invalidations.borrow_mut().clear();
        h.mouse(
            &w,
            MouseEvent {
                kind: MouseKind::Move,
                button: MouseButton::Left,
                pos: PointDip { x: 400.0, y: 300.0 },
                ctrl: false,
                shift: false,
                time_ms: 0,
            },
        );
        assert!(!w.captured.get());
        let k = KeyEvent {
            vk: 0x41,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        };
        assert!(!h.key_down(&w, k));
        assert!(!h.key_up(&w, k));
    }

    fn key(vk: u16, ctrl: bool, alt: bool) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl,
            shift: false,
            alt,
            repeat: false,
            composing: false,
        }
    }

    fn ready() -> (AppHandler, FakeWindow) {
        let (mut h, w) = setup();
        h.resized(&w, size());
        w.invalidations.borrow_mut().clear();
        (h, w)
    }

    #[test]
    fn ctrl_b_toggles_tree() {
        let (mut h, w) = ready();
        assert!(h.state().shell.panels().tree_visible);
        assert!(h.key_down(&w, key(0x42, true, false)));
        assert!(!h.state().shell.panels().tree_visible);
        assert!(!w.invalidations.borrow().is_empty());
    }

    #[test]
    fn ctrl_backquote_shows_terminal() {
        let (mut h, w) = ready();
        assert!(!h.state().shell.panels().term_visible);
        assert!(h.key_down(&w, key(0xC0, true, false)));
        assert!(h.state().shell.panels().term_visible);
        assert!(!w.invalidations.borrow().is_empty());
    }

    #[test]
    fn alt_f4_requests_close() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x73, false, true)));
        assert_eq!(w.close_requests.get(), 1);
    }

    #[test]
    fn alt_v_opens_view_menu_and_selection_hides_tree() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x56, false, true)));
        let id = {
            let reqs = w.popup_requests.borrow();
            assert_eq!(reqs.len(), 1);
            reqs[0]
                .0
                .items
                .iter()
                .find_map(|e| match e {
                    PopupEntry::Item {
                        id,
                        label,
                        enabled: true,
                        ..
                    } if label.contains("ファイルツリー") => Some(*id),
                    _ => None,
                })
                .expect("enabled file tree item")
        };
        assert!(h.state().shell.panels().tree_visible);
        h.menu_result(&w, MenuOutcome::Selected(id));
        assert!(!h.state().shell.panels().tree_visible);
    }

    #[test]
    fn unbound_key_is_not_handled() {
        let (mut h, w) = ready();
        assert!(!h.key_down(&w, key(0x41, false, false)));
        assert!(w.popup_requests.borrow().is_empty());
        assert_eq!(w.close_requests.get(), 0);
    }

    #[test]
    fn alt_tap_is_handled_and_repaints() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x12, false, true)));
        assert!(h.key_up(&w, key(0x12, false, false)));
        assert!(!w.invalidations.borrow().is_empty());
    }

    #[test]
    fn f6_moves_focus_and_invalidates() {
        let (mut h, w) = ready();
        let before: Area = h.state().shell.focus();
        assert!(h.key_down(&w, key(0x75, false, false)));
        assert_ne!(h.state().shell.focus(), before);
        assert!(!w.invalidations.borrow().is_empty());
    }

    // ---- 単位 #2：エディタの入力・描画・probe ----

    use ulide_platform::fake::DrawOp;

    fn mouse_at(kind: MouseKind, x: f32, y: f32, ms: u32) -> MouseEvent {
        MouseEvent {
            kind,
            button: MouseButton::Left,
            pos: PointDip { x, y },
            ctrl: false,
            shift: false,
            time_ms: ms,
        }
    }

    fn text(h: &AppHandler) -> String {
        let b = &h.state().tabs.active().unwrap().editor.buffer;
        b.text_range(0..b.len())
    }

    /// 全タブの表示名（並び順）。
    fn names(h: &AppHandler) -> Vec<String> {
        h.state().tabs.display_names()
    }

    fn ids(h: &AppHandler) -> Vec<TabId> {
        h.state().tabs.iter().map(|t| t.id).collect()
    }

    fn active_name(h: &AppHandler) -> String {
        h.state()
            .tabs
            .active()
            .map(|t| t.display().name)
            .unwrap_or_default()
    }

    fn paint_full(h: &mut AppHandler, w: &FakeWindow) -> RecordingRenderer {
        let mut r = RecordingRenderer::new();
        let dirty = RectDip {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
        };
        h.paint(w, &mut r, dirty);
        r
    }

    #[test]
    fn view_rect_is_the_editor_area_inset_by_one_dip() {
        let (h, _w) = ready();
        let e = h.state().shell.current_layout().editor;
        let v = h.state().view.rect();
        assert_eq!(
            v,
            RectDip {
                x: e.x + 1.0,
                y: e.y + 1.0,
                w: e.w - 2.0,
                h: e.h - 2.0
            }
        );
    }

    #[test]
    fn view_rect_follows_panel_toggles() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x42, true, false))); // Ctrl+B：ツリーを隠す
        let e = h.state().shell.current_layout().editor;
        assert_eq!(e.x, 0.0);
        assert_eq!(h.state().view.rect().x, 1.0);
        assert!(h.key_down(&w, key(0xC0, true, false))); // ターミナルを開く
        let e = h.state().shell.current_layout().editor;
        assert_eq!(h.state().view.rect().h, e.h - 2.0);
    }

    #[test]
    fn typing_via_char_input_changes_content_and_invalidates_one_row() {
        let (mut h, w) = ready();
        h.char_input(&w, "a");
        assert_eq!(text(&h), "a");
        let inv = w.invalidations.borrow().clone();
        let v = h.state().view.rect();
        let row = RectDip {
            x: v.x,
            y: v.y,
            w: v.w,
            h: h.state().view.line_h(),
        };
        // エディタの行の矩形 1 つと、ステータスバー（行 1, 列 1 → 行 1, 列 2）だけ。最初の 1 文字は未保存の
        // 印（タブの ●）が付くのでタブバーも
        let l = h.state().shell.current_layout();
        let (status, tabbar) = (l.status, l.tabbar);
        assert!(inv.contains(&Some(row)), "{inv:?}");
        assert!(
            inv.iter()
                .all(|r| *r == Some(row) || *r == Some(status) || *r == Some(tabbar)),
            "{inv:?}"
        );
        assert_eq!(h.state().shell.status_cursor_text(), Some("行 1, 列 2"));
        // 2 文字目以降は未保存の印が変わらない：タブバーは求め直さない・無効化しない（FR-027）
        w.invalidations.borrow_mut().clear();
        h.char_input(&w, "b");
        assert!(!w.invalidations.borrow().contains(&Some(tabbar)));
        // IME 確定の文字列・サロゲートペア
        h.char_input(&w, "日本");
        h.char_input(&w, "\u{1F44D}");
        assert_eq!(text(&h), "ab日本\u{1F44D}");
        assert_eq!(h.state().shell.status_cursor_text(), Some("行 1, 列 6"));
    }

    #[test]
    fn editing_keys_are_handled_when_the_editor_has_focus() {
        let (mut h, w) = ready();
        h.char_input(&w, "abc");
        assert!(h.key_down(&w, key(0x08, false, false))); // BackSpace
        assert_eq!(text(&h), "ab");
        assert!(h.key_down(&w, key(0x24, false, false))); // Home
        assert!(h.key_down(&w, key(0x2E, false, false))); // Delete
        assert_eq!(text(&h), "b");
        assert!(h.key_down(&w, key(0x0D, false, false))); // Enter
        assert_eq!(text(&h), "\nb");
        assert_eq!(h.state().shell.status_cursor_text(), Some("行 2, 列 1"));
        // IME 変換中は渡さない
        let mut e = key(0x08, false, false);
        e.composing = true;
        assert!(!h.key_down(&w, e));
        assert_eq!(text(&h), "\nb");
    }

    #[test]
    fn ctrl_z_undoes_and_ctrl_y_redoes_via_key_down() {
        let (mut h, w) = ready();
        h.char_input(&w, "hello");
        assert_eq!(text(&h), "hello");
        assert!(h.key_down(&w, key(0x5A, true, false))); // Ctrl+Z
        assert_eq!(text(&h), "");
        assert!(h.key_down(&w, key(0x59, true, false))); // Ctrl+Y
        assert_eq!(text(&h), "hello");
        // Ctrl+Shift+Z も Redo
        assert!(h.key_down(&w, key(0x5A, true, false)));
        assert_eq!(text(&h), "");
        let mut e = key(0x5A, true, false);
        e.shift = true;
        assert!(h.key_down(&w, e));
        assert_eq!(text(&h), "hello");
    }

    #[test]
    fn ctrl_a_selects_all_and_typing_replaces() {
        let (mut h, w) = ready();
        h.char_input(&w, "abc");
        assert!(h.key_down(&w, key(0x41, true, false)));
        assert_eq!(h.state().tabs.active().unwrap().editor.sel.range(), 0..3);
        h.char_input(&w, "x");
        assert_eq!(text(&h), "x");
        assert!(h.key_down(&w, key(0x5A, true, false)));
        assert_eq!(text(&h), "abc");
    }

    #[test]
    fn edit_menu_enables_undo_redo_and_select_all() {
        let (mut h, w) = ready();
        h.char_input(&w, "abc");
        assert!(h.key_down(&w, key(0x45, false, true))); // Alt+E
        let id = {
            let reqs = w.popup_requests.borrow();
            let enabled: Vec<String> = reqs[0]
                .0
                .items
                .iter()
                .filter_map(|e| match e {
                    PopupEntry::Item {
                        label,
                        enabled: true,
                        ..
                    } => Some(label.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                enabled,
                [
                    "元に戻す(U)",
                    "やり直し(R)",
                    "切り取り(T)",
                    "コピー(C)",
                    "貼り付け(P)",
                    "すべて選択(A)",
                    // 単位 #7：タブがあれば［検索］［置換］も有効（contracts/ui-findbar.md K24、tasks T013）
                    "検索(F)",
                    "置換(H)",
                    "行へ移動(G)…",
                    "行コメントの切り替え(M)"
                ]
            );
            match &reqs[0].0.items[6] {
                PopupEntry::Item { id, label, .. } => {
                    assert_eq!(label, "すべて選択(A)");
                    *id
                }
                _ => unreachable!(),
            }
        };
        // メニューから［すべて選択］
        h.menu_result(&w, MenuOutcome::Selected(id));
        assert_eq!(h.state().tabs.active().unwrap().editor.sel.range(), 0..3);
    }

    #[test]
    fn f6_away_from_the_editor_stops_char_input() {
        let (mut h, w) = ready();
        h.char_input(&w, "a");
        assert!(h.key_down(&w, key(0x75, false, false))); // F6：ツリーへ
        assert_ne!(h.state().shell.focus(), Area::Editor);
        h.char_input(&w, "b");
        // BackSpace もエディタへは届かない
        assert!(!h.key_down(&w, key(0x08, false, false)));
        assert_eq!(text(&h), "a");
        // ステータスバーのカーソル位置は消える
        assert_eq!(h.state().shell.status_cursor_text(), None);
        // F6 でエディタへ戻ると入力できる
        assert!(h.key_down(&w, key(0x75, false, false)));
        assert_eq!(h.state().shell.focus(), Area::Editor);
        h.char_input(&w, "c");
        assert_eq!(text(&h), "ac");
        assert_eq!(h.state().shell.status_cursor_text(), Some("行 1, 列 3"));
    }

    #[test]
    fn menu_bar_focus_blocks_char_input() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x12, false, true)));
        assert!(h.key_up(&w, key(0x12, false, false))); // Alt 単独でメニューバーへ
        h.char_input(&w, "x");
        assert_eq!(text(&h), "");
    }

    #[test]
    fn probe_reports_state_without_content() {
        let (mut h, w) = ready();
        h.char_input(&w, "ab");
        h.key_down(&w, key(0x0D, false, false));
        h.char_input(&w, "日本");
        let p = h.probe(1).expect("probe");
        assert_eq!(p.len, 2 + 1 + 6);
        assert_eq!(p.lines, 2);
        assert_eq!((p.line, p.col), (2, 3));
        assert_eq!(p.sel, (9, 9));
        assert_eq!(p.top, 1);
        let ab = ulide_core::Buffer::from_text("ab", ulide_core::Eol::Lf);
        assert_eq!((p.line_len, p.line_hash), ab.line_len_hash(0));
        assert_eq!(
            p.hash,
            h.state()
                .tabs
                .active()
                .unwrap()
                .editor
                .buffer
                .content_hash()
        );
        assert_eq!(p.line_h, 20.0);
        // 本文の左端 = ビューの x + ガター（3 桁 × 8 + 16）、上端 = ビューの y
        let v = h.state().view.rect();
        assert_eq!(p.text_left, v.x + 40.0);
        assert_eq!(p.text_top, v.y);
        // 行 0 は「なし」、範囲外も 0
        let p0 = h.probe(0).unwrap();
        assert_eq!((p0.line_len, p0.line_hash), (0, 0));
        assert_eq!(h.probe(99).unwrap().line_len, 0);
        assert_eq!(h.probe(2).unwrap().line_len, 6);
        // 選択は from ≤ to（Shift+← で head が anchor より前へ）
        let mut e = key(0x25, false, false);
        e.shift = true;
        h.key_down(&w, e);
        assert_eq!(h.probe(1).unwrap().sel, (6, 9));
    }

    #[test]
    fn click_and_drag_in_the_editor_move_the_cursor_and_capture() {
        let (mut h, w) = ready();
        h.char_input(&w, "hello\nworld");
        let v = h.state().view.rect();
        let tx = v.x + 40.0;
        // 2 行目の 3 文字目の左
        h.mouse(&w, mouse_at(MouseKind::Down, tx + 17.0, v.y + 25.0, 100));
        assert!(w.captured.get());
        assert_eq!(
            h.state().tabs.active().unwrap().editor.cursor_line_col(),
            (1, 2)
        );
        assert_eq!(h.state().shell.status_cursor_text(), Some("行 2, 列 3"));
        // ドラッグ中の Move は Shell に渡らない
        h.mouse(&w, mouse_at(MouseKind::Move, tx + 32.0, v.y + 5.0, 110));
        assert_eq!(h.state().tabs.active().unwrap().editor.sel.anchor, 8);
        assert_eq!(
            h.state().tabs.active().unwrap().editor.cursor_line_col(),
            (0, 4)
        );
        h.mouse(&w, mouse_at(MouseKind::Up, tx + 32.0, v.y + 5.0, 120));
        assert!(!w.captured.get());
        // capture_lost は通常の解放の後でも無害
        h.capture_lost(&w);
        assert!(w.timers.borrow().iter().all(|t| t.0 == TIMER_SNAPSHOT));
    }

    #[test]
    fn click_in_the_editor_moves_focus_to_the_editor() {
        let (mut h, w) = ready();
        h.key_down(&w, key(0x75, false, false));
        assert_ne!(h.state().shell.focus(), Area::Editor);
        let v = h.state().view.rect();
        h.mouse(&w, mouse_at(MouseKind::Down, v.x + 60.0, v.y + 5.0, 0));
        h.mouse(&w, mouse_at(MouseKind::Up, v.x + 60.0, v.y + 5.0, 5));
        assert_eq!(h.state().shell.focus(), Area::Editor);
        assert_eq!(h.state().shell.status_cursor_text(), Some("行 1, 列 1"));
    }

    #[test]
    fn splitter_drag_still_works_and_resizes_the_view() {
        let (mut h, w) = ready();
        let sp = h.state().shell.current_layout().tree_splitter.unwrap();
        let x0 = h.state().view.rect().x;
        h.mouse(&w, mouse_at(MouseKind::Down, sp.x + 1.0, 200.0, 0));
        assert!(w.captured.get());
        h.mouse(&w, mouse_at(MouseKind::Move, sp.x + 41.0, 200.0, 10));
        assert_eq!(h.state().view.rect().x, x0 + 40.0);
        h.mouse(&w, mouse_at(MouseKind::Up, sp.x + 41.0, 200.0, 20));
        assert!(!w.captured.get());
        assert!(!h.state().view.is_dragging());
    }

    #[test]
    fn wheel_over_the_editor_scrolls_without_moving_the_cursor() {
        let (mut h, w) = ready();
        let big: String = (0..200).map(|i| format!("line{i}\n")).collect();
        h.char_input(&w, &big);
        let cur = h.state().tabs.active().unwrap().editor.sel;
        let v = h.state().view.rect();
        let top = h.state().view.top_line();
        assert!(top > 0);
        let wheel = |d: i16, x: f32, y: f32| MouseEvent {
            kind: MouseKind::Wheel {
                delta: d,
                horizontal: false,
            },
            button: MouseButton::Middle,
            pos: PointDip { x, y },
            ctrl: false,
            shift: false,
            time_ms: 0,
        };
        h.mouse(&w, wheel(120, v.x + 100.0, v.y + 100.0));
        assert_eq!(h.state().view.top_line(), top - 3);
        assert_eq!(h.state().tabs.active().unwrap().editor.sel, cur);
        // ツリーの上のホイールは何もしない
        h.mouse(&w, wheel(120, 50.0, 100.0));
        assert_eq!(h.state().view.top_line(), top - 3);
    }

    #[test]
    fn cursor_is_ibeam_over_the_text_only() {
        let (h, _w) = ready();
        let v = h.state().view.rect();
        let in_text = PointDip {
            x: v.x + 60.0,
            y: v.y + 30.0,
        };
        assert_eq!(h.cursor_at(in_text), CursorShape::IBeam);
        // ガター・ツリー・スクロールバー
        let gutter = PointDip {
            x: v.x + 10.0,
            y: v.y + 30.0,
        };
        assert_eq!(h.cursor_at(gutter), CursorShape::Arrow);
        assert_eq!(
            h.cursor_at(PointDip { x: 50.0, y: 100.0 }),
            CursorShape::Arrow
        );
        let bar = PointDip {
            x: v.right() - 5.0,
            y: v.y + 30.0,
        };
        assert_eq!(h.cursor_at(bar), CursorShape::Arrow);
        // 分割線の上はサイズ変更のまま
        let sp = h.state().shell.current_layout().tree_splitter.unwrap();
        let on_splitter = PointDip {
            x: sp.x + 1.0,
            y: 200.0,
        };
        assert_eq!(h.cursor_at(on_splitter), CursorShape::SizeWE);
    }

    #[test]
    fn paint_draws_caret_gutter_and_status_text() {
        let (mut h, w) = ready();
        h.char_input(&w, "ab");
        let r = paint_full(&mut h, &w);
        let t = h.state().shell.theme();
        let v = h.state().view.rect();
        // キャレット（幅 2、行の高さ）。行番号「1」。本文「ab」
        assert!(r.ops.iter().any(|o| matches!(o,
            DrawOp::FillRect { r, c } if *c == t.caret && r.w == 2.0 && r.h == 20.0
                && r.x == v.x + 40.0 + 16.0)));
        assert!(r.ops.iter().any(|o| matches!(o,
            DrawOp::DrawShaped { text, c, .. } if text == "1" && *c == t.line_number_current)));
        assert!(r.ops.iter().any(|o| matches!(o,
            DrawOp::DrawShaped { text, origin, c, .. }
                if text == "ab" && *c == t.fg && origin.x == v.x + 40.0 && origin.y == v.y)));
        // ステータスバー：右寄せ（右余白 8 DIP）、chrome_fg。カーソル位置は整形した行（枠 1 つを使い回す）で描く
        let st = h.state().shell.current_layout().status;
        let want = "行 1, 列 3";
        let x = st.right() - 8.0 - w.shaper().measure(want, FontRole::Ui).w;
        assert!(r.ops.iter().any(|o| matches!(o,
            DrawOp::DrawShaped { text, origin, c, .. }
                if text == want && *c == t.chrome_fg && (origin.x - x).abs() < 0.01)));
        // フォーカスがなければキャレットもカーソル位置もない
        h.key_down(&w, key(0x75, false, false));
        let r = paint_full(&mut h, &w);
        assert!(!r.ops.iter().any(|o| matches!(o,
            DrawOp::FillRect { c, r } if *c == t.caret && r.w == 2.0)));
        assert!(!r.ops.iter().any(|o| matches!(o,
            DrawOp::DrawText { s: text, .. } | DrawOp::DrawShaped { text, .. }
                if text.starts_with("行 "))));
    }

    #[test]
    fn paint_order_keeps_the_focus_border_on_top_of_the_editor() {
        let (mut h, w) = ready();
        let r = paint_full(&mut h, &w);
        let e = h.state().shell.current_layout().editor;
        let border = r
            .ops
            .iter()
            .rposition(|o| matches!(o, DrawOp::StrokeRect { r, .. } if *r == e))
            .expect("フォーカス枠");
        let last_text = r
            .ops
            .iter()
            .rposition(|o| matches!(o, DrawOp::DrawShaped { text, .. } if !text.starts_with("行 ")))
            .expect("本文・行番号");
        assert!(border > last_text);
        // 背景 → 本文 → 周りの領域の順（ツリーの案内は本文より後）
        let tree_hint = r
            .ops
            .iter()
            .rposition(|o| matches!(o, DrawOp::DrawText { s, .. } if s.contains("フォルダ")))
            .unwrap();
        assert!(tree_hint > last_text);
    }

    #[test]
    fn dpi_changed_keeps_state_and_invalidates_everything() {
        let (mut h, w) = ready();
        h.char_input(&w, "abc");
        let sel = h.state().tabs.active().unwrap().editor.sel;
        paint_full(&mut h, &w);
        w.invalidations.borrow_mut().clear();
        w.dpi.set(144);
        h.dpi_changed(&w, 144);
        assert_eq!(w.invalidations.borrow().as_slice(), &[None]);
        assert_eq!(h.state().tabs.active().unwrap().editor.sel, sel);
        assert_eq!(text(&h), "abc");
        // メニュー見出しの測定は取り直される（次の paint で）
        assert!(paint_full(&mut h, &w).ops.len() > 5);
    }

    #[test]
    fn rejected_edit_leaves_the_content_alone() {
        let (mut h, w) = ready();
        h.state.tabs.active_mut().unwrap().editor.read_only = true;
        h.char_input(&w, "a");
        assert_eq!(text(&h), "");
    }

    // ---- 単位 #3：ファイルの新規・開く・保存 ----

    use crate::workers::Lane;
    use ulide_core::buffer::Buffer;
    use ulide_core::fileio::Loaded;
    use ulide_platform::ErrorKind;
    use ulide_platform::fs::Baseline;
    use ulide_platform::ui::PickKind;

    fn shift_key(vk: u16, ctrl: bool) -> KeyEvent {
        KeyEvent {
            shift: true,
            ..key(vk, ctrl, false)
        }
    }

    /// ワーカーの結果が届くまで `notified` を呼び続ける（5 秒で失敗）。
    fn wait(h: &mut AppHandler, w: &FakeWindow, mut cond: impl FnMut(&AppHandler) -> bool) {
        let t = Instant::now();
        while !cond(h) {
            assert!(t.elapsed() < Duration::from_secs(5), "timeout");
            h.notified(w);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn last_dialog_tag(w: &FakeWindow) -> u32 {
        w.dialogs.borrow().last().expect("dialog").tag()
    }

    /// Ctrl+O → 選択（`path`）→ 読み込みの完了まで。
    fn open_file(h: &mut AppHandler, w: &FakeWindow, path: &str) {
        assert!(h.key_down(w, key(0x4F, true, false)));
        let tag = last_dialog_tag(w);
        h.dialog_done(w, tag, DialogResult::Picked(PathBuf::from(path)));
        wait(h, w, |h| {
            h.state().tabs.active().unwrap().path.as_deref() == Some(Path::new(path))
        });
    }

    /// 読み込み済みのタブを直接足す（起動直後の未編集の「無題-1」は置き換わる）。
    fn open_loaded_tab(h: &mut AppHandler, text: &str, lf: usize, crlf: usize, read_only: bool) {
        let l = Loaded {
            buffer: Buffer::from_loaded(text.to_owned(), false, lf, crlf, Eol::Lf),
            read_only,
            baseline: Baseline { mtime: 1, size: 1 },
            final_path: PathBuf::from("C:/t/x.txt"),
        };
        h.state.tabs.open_loaded(PathBuf::from("C:/t/x.txt"), l);
    }

    #[test]
    fn sf13_new_file_eol_setting_applies_to_new_tabs_and_loads_only() {
        let (mut h, w, fs) = setup_fs();
        fs.put("C:/t/plain.txt", "abc");
        let first = h.state().tabs.active().unwrap().id;
        let old = h.state.settings.clone();
        let mut new = old.clone();
        new.new_file_eol = Eol::CrLf;
        crate::settings_flow::apply_changes(&mut h, &w, &old, new);
        // 既存タブは変わらない
        assert_eq!(
            h.state().tabs.get(first).unwrap().editor.buffer.new_eol(),
            Eol::Lf
        );
        h.dispatch(Command::FileNew, &w);
        assert_eq!(
            h.state().tabs.active().unwrap().editor.buffer.new_eol(),
            Eol::CrLf
        );
        // 改行の無いファイルを開くと設定の改行（Job::Load に配られる）
        open_file(&mut h, &w, "C:/t/plain.txt");
        assert_eq!(
            h.state().tabs.active().unwrap().editor.buffer.new_eol(),
            Eol::CrLf
        );
    }

    #[test]
    fn ctrl_o_requests_a_pick_dialog() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x4F, true, false)));
        let d = w.dialogs.borrow();
        assert_eq!(d.len(), 1);
        let DialogRequest::Pick { spec, tag } = &d[0] else {
            panic!("pick expected");
        };
        assert_eq!(spec.kind, PickKind::OpenFile);
        assert_eq!(*tag, DialogTag::PickOpen.to_u32());
        // ファイルを選ぶまで文書は変わらない・ワーカーも作らない（起動・待機に新しい処理を足さない）
        assert!(h.state().workers.is_none());
        assert_eq!(h.state().tabs.active().unwrap().display().name, "無題-1");
    }

    #[test]
    fn ctrl_s_on_untitled_requests_a_save_dialog() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x53, true, false)));
        let d = w.dialogs.borrow();
        assert_eq!(d.len(), 1);
        let DialogRequest::Pick { spec, tag } = &d[0] else {
            panic!("pick expected");
        };
        assert_eq!(spec.kind, PickKind::SaveFile);
        assert_eq!(spec.file_name, None);
        assert_eq!(*tag, 2);
    }

    #[test]
    fn ctrl_shift_s_requests_a_save_dialog() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, shift_key(0x53, true)));
        let d = w.dialogs.borrow();
        assert!(matches!(
            &d[0],
            DialogRequest::Pick { spec, .. } if spec.kind == PickKind::SaveFile
        ));
    }

    #[test]
    fn ctrl_n_adds_a_tab_next_to_the_active_one_with_the_next_number() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x4E, true, false)));
        assert_eq!(names(&h), ["無題-1", "無題-2"]);
        assert_eq!(active_name(&h), "無題-2");
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("無題-2 — Ultra Lightweight IDE")
        );
        assert_eq!(h.state().shell.title(), "無題-2 — Ultra Lightweight IDE");
        assert!(w.dialogs.borrow().is_empty());
        let p = h.probe_doc().unwrap();
        assert_eq!(
            (p.name.as_str(), p.dirty, p.dialog),
            ("無題-2", false, None)
        );
        // アクティブの右隣に入る（M-23）
        h.dispatch(Command::TabActivate(ids(&h)[0].0), &w);
        h.dispatch(Command::FileNew, &w);
        assert_eq!(names(&h), ["無題-1", "無題-3", "無題-2"]);
    }

    #[test]
    fn ctrl_n_on_a_dirty_tab_adds_a_tab_without_confirmation() {
        let (mut h, w) = ready();
        h.char_input(&w, "x");
        assert!(h.key_down(&w, key(0x4E, true, false)));
        assert!(w.dialogs.borrow().is_empty(), "C-004 は出ない（FR-025）");
        assert_eq!(h.probe_doc().unwrap().dialog, None);
        assert_eq!(names(&h), ["無題-1", "無題-2"]);
        assert_eq!(text(&h), "");
        // 前のタブは未保存のまま残っている
        h.dispatch(Command::TabPrev, &w);
        assert_eq!(active_name(&h), "無題-1");
        assert_eq!(text(&h), "x");
        assert!(h.probe_doc().unwrap().dirty);
    }

    #[test]
    fn open_on_the_startup_untitled_shows_the_file_and_updates_status_tab_and_title() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", "日本\nabc".as_bytes());
        open_file(&mut h, &w, "C:/t/a.txt");
        assert_eq!(text(&h), "日本\nabc");
        let st = h.state();
        assert_eq!(
            st.shell.status_doc(),
            StatusDoc {
                read_only: false,
                dirty: false,
                eol: "LF",
                enc: "UTF-8"
            }
        );
        assert_eq!(st.shell.title(), "a.txt — Ultra Lightweight IDE");
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("a.txt — Ultra Lightweight IDE")
        );
        assert_eq!(st.view.top_line(), 0);
        assert_eq!(st.tabs.active().unwrap().editor.sel.range(), 0..0);
        let p = h.probe_doc().unwrap();
        assert_eq!(
            (p.name.as_str(), p.enc, p.eol, p.loading, p.saving, p.dialog),
            ("a.txt", "UTF-8", "LF", false, false, None)
        );
        // 読み込みの結果を受け取ったことを測定用に知らせる（T059）
        assert_eq!(w.mark_load_done_count.get(), 1);
        assert_eq!(w.signal_opened_count.get(), 0);
        // ワーカーはここで初めて作られる
        assert!(h.state().workers.as_ref().unwrap().is_started(Lane::Io));
    }

    #[test]
    fn typing_marks_dirty_in_title_and_status_and_ctrl_s_clears_it() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"abc".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        h.char_input(&w, "x");
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("a.txt● — Ultra Lightweight IDE")
        );
        assert!(h.state().shell.status_doc().dirty);
        assert!(h.probe_doc().unwrap().dirty);
        // 2 文字目はタイトルを触らない
        *w.title.borrow_mut() = None;
        h.char_input(&w, "y");
        assert_eq!(*w.title.borrow(), None);
        // Ctrl+S（パスがあるので保存先は聞かない）
        w.dialogs.borrow_mut().clear();
        assert!(h.key_down(&w, key(0x53, true, false)));
        assert!(w.dialogs.borrow().is_empty());
        wait(&mut h, &w, |h| !h.state().tabs.active().unwrap().is_dirty());
        assert_eq!(fs.get(Path::new("C:/t/a.txt")).unwrap(), b"xyabc");
        assert!(!h.state().shell.status_doc().dirty);
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("a.txt — Ultra Lightweight IDE")
        );
        assert!(!h.probe_doc().unwrap().saving);
    }

    #[test]
    fn save_as_from_untitled_names_the_tab_after_the_file() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        h.char_input(&w, "ab");
        assert!(h.key_down(&w, key(0x53, true, false)));
        h.dialog_done(&w, 2, DialogResult::Picked(PathBuf::from("C:/t/new.txt")));
        wait(&mut h, &w, |h| {
            h.state().tabs.active().unwrap().path.is_some()
        });
        assert_eq!(fs.get(Path::new("C:/t/new.txt")).unwrap(), b"ab");
        let d = h.state().tabs.active().unwrap().display();
        assert_eq!((d.name.as_str(), d.is_dirty), ("new.txt", false));
        assert_eq!(h.state().shell.title(), "new.txt — Ultra Lightweight IDE");
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("new.txt — Ultra Lightweight IDE")
        );
    }

    #[test]
    fn open_error_shows_one_dialog_and_duplicates_are_merged() {
        let (mut h, w, _fs) = setup_fs();
        h.resized(&w, size());
        for _ in 0..2 {
            assert!(h.key_down(&w, key(0x4F, true, false)));
            let tag = last_dialog_tag(&w);
            h.dialog_done(
                &w,
                tag,
                DialogResult::Picked(PathBuf::from("C:/t/missing.txt")),
            );
            wait(&mut h, &w, |h| !h.state().flow.is_loading());
        }
        // 2 回目は同じ ID・同じ名前なので出さない（S-49）。Pick が 2 件、エラーは 1 件
        let errors = w
            .dialogs
            .borrow()
            .iter()
            .filter(|d| d.tag() == DialogTag::Error.to_u32())
            .count();
        assert_eq!(errors, 1);
        let p = h.probe_doc().unwrap();
        assert_eq!(p.dialog, Some("E-103"));
        assert_eq!(p.dialog_kind, Some("NotFound"));
        assert_eq!(p.name, "無題-1");
        // 閉じると何も残らない
        h.dialog_done(&w, 7, DialogResult::Button(ulide_ui::messages::BTN_OK));
        assert_eq!(h.probe_doc().unwrap().dialog, None);
    }

    #[test]
    fn invalid_encoding_is_e101_and_leaves_the_document_alone() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/sjis.txt", vec![0x82, 0xA0, 0x82]);
        assert!(h.key_down(&w, key(0x4F, true, false)));
        h.dialog_done(&w, 1, DialogResult::Picked(PathBuf::from("C:/t/sjis.txt")));
        wait(&mut h, &w, |h| h.probe_doc().unwrap().dialog.is_some());
        let p = h.probe_doc().unwrap();
        assert_eq!(p.dialog, Some("E-101"));
        assert_eq!(p.dialog_kind, Some("InvalidEncoding"));
        assert_eq!(p.name, "無題-1");
        // 確認（C-004）は出さない（A-008）：Pick と E-101 だけ
        assert_eq!(w.dialogs.borrow().len(), 2);
    }

    #[test]
    fn picked_path_that_fails_to_normalize_shows_e103_and_ends_the_flow() {
        let fs = Arc::new(FakeFs::new());
        let paths = Arc::new(FakePaths::new());
        paths.inject_normalize_error("C:/t/NUL", Some(ErrorKind::InvalidName));
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            paths,
            Arc::new(FakeRecycle::new(fs.clone())),
        );
        let w = FakeWindow::default();
        h.resized(&w, size());
        assert!(h.key_down(&w, key(0x4F, true, false)));
        h.dialog_done(&w, 1, DialogResult::Picked(PathBuf::from("C:/t/NUL")));
        let p = h.probe_doc().unwrap();
        assert_eq!(p.dialog, Some("E-103"));
        assert_eq!(p.dialog_kind, Some("InvalidName"));
        assert!(!p.loading);
        assert!(h.state().workers.is_none());
        // 流れは終わっているので、もう一度 Ctrl+O を出せる
        h.dialog_done(&w, 7, DialogResult::Button(ulide_ui::messages::BTN_OK));
        assert!(h.key_down(&w, key(0x4F, true, false)));
        assert_eq!(w.dialogs.borrow().len(), 3);
    }

    #[test]
    fn read_only_file_rejects_edits_with_i006_that_expires_and_save_as_clears_it() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/ro.txt", b"abc".to_vec());
        fs.set_readonly(Path::new("C:/t/ro.txt"), true);
        open_file(&mut h, &w, "C:/t/ro.txt");
        assert!(h.state().shell.status_doc().read_only);
        assert!(h.probe_doc().unwrap().ro);
        let before = h
            .state()
            .tabs
            .active()
            .unwrap()
            .editor
            .buffer
            .content_hash();
        h.char_input(&w, "z");
        assert_eq!(
            h.state()
                .tabs
                .active()
                .unwrap()
                .editor
                .buffer
                .content_hash(),
            before
        );
        assert_eq!(h.probe_doc().unwrap().notice, Some("I-006"));
        assert!(w.timers.borrow().contains(&(ulide_ui::NOTICE_TIMER, 5000)));
        // BackSpace も同じ
        assert!(h.key_down(&w, key(0x08, false, false)));
        assert_eq!(
            h.state()
                .tabs
                .active()
                .unwrap()
                .editor
                .buffer
                .content_hash(),
            before
        );
        // 5 秒後に消える
        h.timer(&w, ulide_ui::NOTICE_TIMER);
        assert_eq!(h.probe_doc().unwrap().notice, None);
        assert!(w.timers.borrow().is_empty());
        // Ctrl+S は保存先を聞く（M-21）。別名で保存すると読み取り専用が外れる
        w.dialogs.borrow_mut().clear();
        assert!(h.key_down(&w, key(0x53, true, false)));
        assert_eq!(last_dialog_tag(&w), 2);
        h.dialog_done(&w, 2, DialogResult::Picked(PathBuf::from("C:/t/copy.txt")));
        wait(&mut h, &w, |h| {
            h.state().tabs.active().unwrap().path.as_deref() == Some(Path::new("C:/t/copy.txt"))
        });
        assert!(!h.state().shell.status_doc().read_only);
        assert!(!h.state().tabs.active().unwrap().editor.read_only);
        assert_eq!(fs.get(Path::new("C:/t/copy.txt")).unwrap(), b"abc");
        assert_eq!(fs.get(Path::new("C:/t/ro.txt")).unwrap(), b"abc");
    }

    #[test]
    fn eol_label_changes_only_when_edits_change_it() {
        let (mut h, w) = setup();
        open_loaded_tab(
            &mut h, "a
b
c", 1, 1, false,
        );
        h.resized(&w, size());
        let mixed = h.state().shell.status_doc();
        assert!(mixed.eol.starts_with("混在"), "{}", mixed.eol);
        // 文字の入力・カーソル移動では変わらない
        h.char_input(&w, "x");
        assert_eq!(h.state().shell.status_doc().eol, mixed.eol);
        assert!(h.key_down(&w, key(0x23, true, false))); // Ctrl+End
        assert!(h.key_down(&w, key(0x24, false, false))); // Home
        assert_eq!(h.state().shell.status_doc().eol, mixed.eol);
        // 最後の LF を消すと CRLF だけになる
        assert!(h.key_down(&w, key(0x08, false, false)));
        assert_eq!(h.state().shell.status_doc().eol, "CRLF");
        assert_eq!(h.probe_doc().unwrap().eol, "CRLF");
        // Undo で混在に戻る
        assert!(h.key_down(&w, key(0x5A, true, false)));
        assert_eq!(h.state().shell.status_doc().eol, mixed.eol);
    }

    #[test]
    fn perf_open_runs_once_after_the_first_paint_and_signals_opened() {
        let fs = Arc::new(FakeFs::new());
        fs.put("C:/t/p.txt", b"hello".to_vec());
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::new()),
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_perf_open(Some(PathBuf::from("C:/t/p.txt")));
        let w = FakeWindow::default();
        h.resized(&w, size());
        // 描画の前には何も起きない（起動を遅らせない）
        assert!(h.state().workers.is_none());
        assert!(!h.state().flow.is_loading());
        paint_full(&mut h, &w);
        wait(&mut h, &w, |h| {
            h.state().tabs.active().unwrap().path.is_some()
        });
        assert_eq!(text(&h), "hello");
        assert_eq!(w.signal_opened_count.get(), 1);
        assert_eq!(w.mark_load_done_count.get(), 1);
        // 2 回目の描画では開き直さない
        paint_full(&mut h, &w);
        assert!(!h.state().flow.is_loading());
        assert_eq!(w.signal_opened_count.get(), 1);
    }

    #[test]
    fn perf_open_with_a_bad_path_shows_e103() {
        let fs = Arc::new(FakeFs::new());
        let paths = Arc::new(FakePaths::new());
        paths.inject_normalize_error("C:/t/NUL", Some(ErrorKind::InvalidName));
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            paths,
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_perf_open(Some("C:/t/NUL".into()));
        let w = FakeWindow::default();
        h.resized(&w, size());
        paint_full(&mut h, &w);
        assert_eq!(h.probe_doc().unwrap().dialog, Some("E-103"));
    }

    #[test]
    fn adding_a_tab_resets_the_view_to_the_top() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        let big: String = (0..300).map(|i| format!("line{i}\n")).collect();
        fs.put("C:/t/big.txt", big.into_bytes());
        open_file(&mut h, &w, "C:/t/big.txt");
        paint_full(&mut h, &w);
        let v = h.state().view.rect();
        h.mouse(
            &w,
            MouseEvent {
                kind: MouseKind::Wheel {
                    delta: -120,
                    horizontal: false,
                },
                button: MouseButton::Middle,
                pos: PointDip {
                    x: v.x + 100.0,
                    y: v.y + 100.0,
                },
                ctrl: false,
                shift: false,
                time_ms: 0,
            },
        );
        assert!(h.state().view.top_line() > 0);
        assert!(h.state().view.cache_len() > 0);
        w.invalidations.borrow_mut().clear();
        assert!(h.key_down(&w, key(0x4E, true, false))); // Ctrl+N（読み込み直後は未保存でない）
        assert_eq!(h.state().tabs.active().unwrap().display().name, "無題-2");
        assert_eq!(h.state().view.top_line(), 0);
        // キャッシュは捨てられる（キャレットの行の整形だけが `sync_ime` で入る：IME の位置合わせ）
        assert!(h.state().view.cache_len() <= 1);
        // 全体ではなく、エディタ領域とタブバーだけを無効化する
        let l = h.state().shell.current_layout();
        let inv = w.invalidations.borrow();
        assert!(!inv.contains(&None), "{inv:?}");
        assert!(inv.contains(&Some(l.editor)) && inv.contains(&Some(l.tabbar)));
    }

    #[test]
    fn notified_stops_after_its_budget_and_wakes_for_the_rest() {
        let (mut h, w, _fs) = setup_fs();
        h.state.notify_budget = Duration::ZERO;
        // 古い req の結果（状態機械は無視する）を 2 件、ワーカーに作らせる
        for req in [101, 102] {
            h.submit(
                &w,
                Job::Stat {
                    req,
                    path: PathBuf::from("C:/t/x"),
                },
            );
        }
        let t = Instant::now();
        while w.waker.wake_count() < 2 {
            assert!(t.elapsed() < Duration::from_secs(5), "timeout");
            std::thread::sleep(Duration::from_millis(2));
        }
        h.notified(&w);
        // 1 件で打ち切って、残りのために自分を起こす
        assert_eq!(w.waker.wake_count(), 3);
        assert!(h.state.workers.as_mut().unwrap().try_recv().is_some());
        assert!(h.state.workers.as_mut().unwrap().try_recv().is_none());
        // 予算内で空になるなら起こさない
        h.state.notify_budget = Duration::from_secs(60);
        h.notified(&w);
        assert_eq!(w.waker.wake_count(), 3);
    }

    #[test]
    fn closing_shuts_the_workers_down_before_closing_the_window() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"a".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        assert!(h.state().workers.as_ref().unwrap().is_started(Lane::Io));
        h.close_requested(&w);
        assert_eq!(w.close_requests.get(), 1);
        assert!(!h.state().workers.as_ref().unwrap().is_started(Lane::Io));
    }

    // ---- 単位 #4：タブ管理（contracts/core-tabs.md §5：G16・H01〜H08） ----

    use ulide_core::tabs::Tab;
    use ulide_platform::ui::TaskSpec;

    /// 表示中・要求中のタブを閉じる確認（C-004）。
    fn c004_specs(w: &FakeWindow) -> Vec<TaskSpec> {
        w.dialogs
            .borrow()
            .iter()
            .filter_map(|d| match d {
                DialogRequest::Task { spec, tag } if *tag == CLOSE_CONFIRM_TAG => {
                    Some(spec.clone())
                }
                _ => None,
            })
            .collect()
    }

    fn answer_c004(h: &mut AppHandler, w: &FakeWindow, button: u32) {
        h.dialog_done(w, CLOSE_CONFIRM_TAG, DialogResult::Button(button));
    }

    /// `[A* B]`：A は「x」を入力して未保存の「無題-1」、B は「無題-2」。アクティブは A。
    fn two_tabs() -> (AppHandler, FakeWindow, Arc<FakeFs>, TabId, TabId) {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        h.char_input(&w, "x");
        h.dispatch(Command::FileNew, &w);
        let (a, b) = (ids(&h)[0], ids(&h)[1]);
        h.dispatch(Command::TabActivate(a.0), &w);
        w.dialogs.borrow_mut().clear();
        (h, w, fs, a, b)
    }

    /// `[a.txt b.txt*]`（`b.txt` は「x」を入力して未保存）。アクティブは `a.txt`。
    fn two_files() -> (AppHandler, FakeWindow, Arc<FakeFs>, TabId, TabId) {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"a".to_vec());
        fs.put("C:/t/b.txt", b"b".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        open_file(&mut h, &w, "C:/t/b.txt");
        h.char_input(&w, "x");
        let (a, b) = (ids(&h)[0], ids(&h)[1]);
        h.dispatch(Command::TabActivate(a.0), &w);
        w.dialogs.borrow_mut().clear();
        (h, w, fs, a, b)
    }

    #[test]
    fn h01_tab_close_on_a_dirty_tab_asks_c004_for_that_tab() {
        let (mut h, w, _fs, a, _b) = two_tabs();
        h.dispatch(Command::TabClose, &w);
        let specs = c004_specs(&w);
        assert_eq!(specs.len(), 1);
        assert!(specs[0].main.contains("無題-1"), "{}", specs[0].main);
        assert_eq!(specs[0].content, "", "新規タブはパス無し");
        assert_eq!(last_dialog_tag(&w), CLOSE_CONFIRM_TAG);
        assert_eq!(h.probe_doc().unwrap().dialog, Some("C-004"));
        assert_eq!(h.state().dialog_target, Some(a));
        assert!(h.state().close_flow.is_some());
        // キャンセルでタブは残り、流れも終わる
        answer_c004(&mut h, &w, messages::BTN_CANCEL);
        assert_eq!(h.state().dialog_target, None);
        assert!(h.state().close_flow.is_none());
        assert_eq!(names(&h), ["無題-1", "無題-2"]);
        assert_eq!(h.probe_doc().unwrap().dialog, None);
    }

    #[test]
    fn h01_c004_shows_the_display_name_and_the_full_path_of_a_file_tab() {
        let (mut h, w, _fs, _a, b) = two_files();
        h.dispatch(Command::TabCloseId(b.0), &w);
        let specs = c004_specs(&w);
        assert!(specs[0].main.contains("b.txt"), "{}", specs[0].main);
        assert!(
            specs[0].content.contains("C:/t/b.txt"),
            "{}",
            specs[0].content
        );
        assert_eq!(h.state().dialog_target, Some(b));
        // 閉じるのを始めただけではアクティブは変わらない
        assert_ne!(h.state().tabs.active_id(), Some(b));
    }

    #[test]
    fn h02_close_requests_while_the_confirmation_is_up_are_ignored() {
        let (mut h, w, _fs, a, b) = two_tabs();
        h.dispatch(Command::TabClose, &w);
        h.dispatch(Command::TabCloseId(b.0), &w);
        h.dispatch(Command::TabClose, &w);
        assert_eq!(c004_specs(&w).len(), 1, "ダイアログは 1 つのまま");
        assert_eq!(h.state().dialog_target, Some(a));
        assert_eq!(h.state().close_flow.map(|f| f.tab()), Some(a));
        assert_eq!(names(&h), ["無題-1", "無題-2"]);
    }

    #[test]
    fn h03_discard_closes_a_background_tab_keeps_the_active_one_and_writes_nothing() {
        let (mut h, w, fs, a, b) = two_files();
        h.dispatch(Command::TabCloseId(b.0), &w);
        answer_c004(&mut h, &w, messages::BTN_DISCARD_CLOSE);
        assert_eq!(names(&h), ["a.txt"]);
        assert_eq!(h.state().tabs.active_id(), Some(a), "アクティブは A のまま");
        assert!(h.state().close_flow.is_none() && h.state().dialog_target.is_none());
        assert_eq!(fs.get(Path::new("C:/t/b.txt")).unwrap(), b"b");
        assert!(!h.state().flow.is_saving());
    }

    #[test]
    fn h04_close_is_ignored_while_the_tab_is_saving() {
        let (mut h, w, _fs, a, b) = two_files();
        h.dispatch(Command::TabActivate(b.0), &w);
        h.dispatch(Command::FileSave, &w);
        assert!(h.state().flow.is_saving_tab(b));
        h.dispatch(Command::TabClose, &w);
        h.dispatch(Command::TabCloseId(b.0), &w);
        assert!(c004_specs(&w).is_empty());
        assert!(h.state().close_flow.is_none());
        assert_eq!(ids(&h), [a, b]);
        // 保存が終われば閉じられる（保存済みなので確認なし）
        wait(&mut h, &w, |h| !h.state().flow.is_saving());
        h.dispatch(Command::TabClose, &w);
        assert_eq!(ids(&h), [a]);
    }

    #[test]
    fn h07_edit_during_save_and_close_keeps_the_tab_open_and_dirty() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"abc".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        h.char_input(&w, "x");
        h.dispatch(Command::TabClose, &w);
        answer_c004(&mut h, &w, messages::BTN_SAVE_CLOSE);
        assert!(h.state().flow.is_saving());
        assert!(h.state().close_flow.is_some());
        h.char_input(&w, "y"); // 保存中の入力
        wait(&mut h, &w, |h| !h.state().flow.is_saving());
        assert_eq!(fs.get(Path::new("C:/t/a.txt")).unwrap(), b"xabc");
        assert_eq!(names(&h), ["a.txt"], "閉じない");
        assert!(h.probe_doc().unwrap().dirty, "保存中の編集は未保存のまま");
        assert!(h.state().close_flow.is_none());
        assert_eq!(text(&h), "xyabc");
    }

    #[test]
    fn save_and_close_saves_then_closes_and_the_last_tab_leaves_the_empty_state() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"abc".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        h.char_input(&w, "x");
        h.dispatch(Command::TabClose, &w);
        answer_c004(&mut h, &w, messages::BTN_SAVE_CLOSE);
        wait(&mut h, &w, |h| h.state().tabs.is_empty());
        assert_eq!(fs.get(Path::new("C:/t/a.txt")).unwrap(), b"xabc");
        assert!(h.state().close_flow.is_none());
        // H06：空の状態
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("Ultra Lightweight IDE"),
            "タイトルは製品名だけ"
        );
        let cx = h.ctx();
        assert!(!cx.has_tabs && cx.tab_count == 0);
        assert!(h.probe(1).is_none() && h.probe_doc().is_none());
        assert_eq!(h.state().shell.status_cursor_text(), None);
        w.dialogs.borrow_mut().clear();
        h.dispatch(Command::FileSave, &w);
        h.dispatch(Command::FileSaveAs, &w);
        assert!(w.dialogs.borrow().is_empty());
    }

    #[test]
    fn save_and_close_pick_cancel_keeps_the_tab() {
        let (mut h, w, _fs, a, _b) = two_tabs();
        h.dispatch(Command::TabClose, &w);
        answer_c004(&mut h, &w, messages::BTN_SAVE_CLOSE);
        // 新規タブなので保存先を聞く（タイトルは閉じる操作用）
        let pick = w
            .dialogs
            .borrow()
            .iter()
            .find_map(|d| match d {
                DialogRequest::Pick { spec, tag } if *tag == 3 => Some(spec.title.clone()),
                _ => None,
            })
            .expect("pick");
        assert_eq!(pick, "「無題-1」を保存");
        assert!(h.state().close_flow.is_some());
        h.dialog_done(&w, 3, DialogResult::Cancelled);
        assert!(h.state().close_flow.is_none());
        assert_eq!(ids(&h)[0], a);
        assert_eq!(h.state().tabs.len(), 2);
    }

    #[test]
    fn closing_a_clean_background_tab_needs_no_confirmation_and_keeps_the_active_tab() {
        let (mut h, w) = ready();
        h.dispatch(Command::FileNew, &w);
        h.dispatch(Command::FileNew, &w);
        let v = ids(&h);
        assert_eq!(v.len(), 3);
        assert_eq!(h.state().tabs.active_id(), Some(v[2]));
        h.dispatch(Command::TabCloseId(v[0].0), &w);
        assert!(w.dialogs.borrow().is_empty());
        assert_eq!(ids(&h), [v[1], v[2]]);
        assert_eq!(h.state().tabs.active_id(), Some(v[2]));
        assert!(h.state().close_flow.is_none());
        // 存在しない ID は無視
        h.dispatch(Command::TabCloseId(999), &w);
        assert_eq!(h.state().tabs.len(), 2);
    }

    #[test]
    fn closing_the_active_tab_activates_the_right_neighbour_else_the_left() {
        let (mut h, w) = ready();
        h.dispatch(Command::FileNew, &w);
        h.dispatch(Command::FileNew, &w);
        let v = ids(&h);
        h.dispatch(Command::TabActivate(v[1].0), &w);
        h.char_input(&w, "mid");
        w.invalidations.borrow_mut().clear();
        // 真ん中（未保存）を破棄して閉じる → 右隣がアクティブ
        h.dispatch(Command::TabClose, &w);
        answer_c004(&mut h, &w, messages::BTN_DISCARD_CLOSE);
        assert_eq!(ids(&h), [v[0], v[2]]);
        assert_eq!(h.state().tabs.active_id(), Some(v[2]));
        assert_eq!(active_name(&h), "無題-3");
        assert!(
            w.invalidations
                .borrow()
                .contains(&Some(h.state().shell.current_layout().editor)),
            "エディタも描き直す"
        );
        // 右端を閉じる → 左隣
        h.dispatch(Command::TabClose, &w);
        assert_eq!(h.state().tabs.active_id(), Some(v[0]));
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("無題-1 — Ultra Lightweight IDE")
        );
    }

    #[test]
    fn h05_tab_switching_writes_back_the_view_and_updates_title_and_status() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        let big: String = (0..300).map(|i| format!("line{i}\n")).collect();
        fs.put("C:/t/big.txt", big.into_bytes());
        open_file(&mut h, &w, "C:/t/big.txt");
        paint_full(&mut h, &w);
        assert!(h.key_down(&w, key(0x23, true, false))); // Ctrl+End：カーソルは最終行（ステータスが変わる）
        let top = h.state().view.top_line();
        assert!(top > 0);
        let big_id = h.state().tabs.active_id().unwrap();
        w.invalidations.borrow_mut().clear();
        h.dispatch(Command::FileNew, &w);
        // 切り替え前の表示位置が元のタブの `view` に残る
        assert_eq!(h.state().tabs.get(big_id).unwrap().view.top_line, top);
        assert_eq!(active_name(&h), "無題-2");
        {
            let l = h.state().shell.current_layout();
            let inv = w.invalidations.borrow();
            assert!(!inv.contains(&None), "全体は無効化しない: {inv:?}");
            assert!(inv.contains(&Some(l.editor)), "エディタ領域");
            assert!(inv.contains(&Some(l.tabbar)), "タブバー");
            assert!(inv.contains(&Some(l.status)), "ステータスバー");
        }
        // 新しいタブは先頭から。作業コピーは新しいタブのもの
        assert_eq!(h.state().view.top_line(), 0);
        let new_id = h.state().tabs.active_id().unwrap();
        assert_eq!(h.state().view.owner_tab(), new_id.0);
        w.invalidations.borrow_mut().clear();
        h.dispatch(Command::TabPrev, &w);
        // 戻ると、書き戻した表示位置が復元される
        assert_eq!(h.state().view.top_line(), top);
        assert_eq!(h.state().view.owner_tab(), big_id.0);
        let editor = h.state().shell.current_layout().editor;
        assert!(w.invalidations.borrow().contains(&Some(editor)));
        assert_eq!(h.state().tabs.active_id(), Some(big_id));
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("big.txt — Ultra Lightweight IDE")
        );
        assert_eq!(h.state().shell.title(), "big.txt — Ultra Lightweight IDE");
    }

    #[test]
    fn tab_next_prev_wrap_and_activate_unknown_does_nothing() {
        let (mut h, w) = ready();
        // 1 個のときは何も起きない
        w.invalidations.borrow_mut().clear();
        h.dispatch(Command::TabNext, &w);
        h.dispatch(Command::TabPrev, &w);
        assert!(w.invalidations.borrow().is_empty());
        h.dispatch(Command::FileNew, &w);
        h.dispatch(Command::FileNew, &w);
        let v = ids(&h);
        assert_eq!(h.state().tabs.active_id(), Some(v[2]));
        h.dispatch(Command::TabNext, &w);
        assert_eq!(h.state().tabs.active_id(), Some(v[0]), "折り返す");
        h.dispatch(Command::TabPrev, &w);
        assert_eq!(h.state().tabs.active_id(), Some(v[2]));
        w.invalidations.borrow_mut().clear();
        h.dispatch(Command::TabActivate(v[2].0), &w); // 同じタブ
        h.dispatch(Command::TabActivate(999), &w); // 無い ID
        assert!(w.invalidations.borrow().is_empty());
        assert_eq!(h.state().tabs.active_id(), Some(v[2]));
    }

    #[test]
    fn open_while_dirty_adds_a_tab_without_confirmation() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"abc".to_vec());
        h.char_input(&w, "x");
        open_file(&mut h, &w, "C:/t/a.txt");
        // 未保存の「無題-1」は置き換えられず、C-004 も出ない
        assert_eq!(names(&h), ["無題-1", "a.txt"]);
        assert_eq!(active_name(&h), "a.txt");
        assert!(w.dialogs.borrow().iter().all(|d| d.tag() == 1));
        h.dispatch(Command::TabPrev, &w);
        assert_eq!(text(&h), "x");
    }

    #[test]
    fn open_on_an_edited_then_undone_startup_tab_still_keeps_it() {
        // S-04：一度でも編集した「無題-1」は、Undo で空に戻っても置き換えない
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"abc".to_vec());
        h.char_input(&w, "x");
        assert!(h.key_down(&w, key(0x5A, true, false))); // Ctrl+Z
        assert!(h.state().tabs.active().unwrap().ever_edited);
        open_file(&mut h, &w, "C:/t/a.txt");
        assert_eq!(names(&h), ["無題-1", "a.txt"]);
    }

    #[test]
    fn opening_an_open_file_activates_its_tab_without_loading() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"abc".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        let a = h.state().tabs.active_id().unwrap();
        h.dispatch(Command::FileNew, &w);
        assert_ne!(h.state().tabs.active_id(), Some(a));
        assert!(h.key_down(&w, key(0x4F, true, false)));
        let tag = last_dialog_tag(&w);
        h.dialog_done(&w, tag, DialogResult::Picked(PathBuf::from("c:/T/A.TXT")));
        assert!(!h.state().flow.is_loading());
        assert_eq!(h.state().tabs.active_id(), Some(a));
        assert_eq!(h.state().tabs.len(), 2);
    }

    #[test]
    fn h08_tab_save_id_saves_that_tab_and_keeps_the_active_tab() {
        let (mut h, w, fs, a, b) = two_files();
        h.dispatch(Command::TabSaveId(b.0), &w);
        wait(&mut h, &w, |h| !h.state().tabs.get(b).unwrap().is_dirty());
        assert_eq!(fs.get(Path::new("C:/t/b.txt")).unwrap(), b"xb");
        assert_eq!(h.state().tabs.active_id(), Some(a));
        assert!(w.dialogs.borrow().is_empty());
        // 保存結果は保存したタブだけに反映される
        assert!(!h.state().tabs.get(a).unwrap().is_dirty());
    }

    #[test]
    fn tab_save_as_id_asks_for_a_path_for_that_tab_only() {
        let (mut h, w, fs, a, b) = two_files();
        h.dispatch(Command::TabSaveAsId(b.0), &w);
        let tag = last_dialog_tag(&w);
        assert_eq!(tag, 2);
        h.dialog_done(&w, tag, DialogResult::Picked(PathBuf::from("C:/t/c.txt")));
        wait(&mut h, &w, |h| {
            h.state().tabs.get(b).unwrap().path.as_deref() == Some(Path::new("C:/t/c.txt"))
        });
        assert_eq!(fs.get(Path::new("C:/t/c.txt")).unwrap(), b"xb");
        assert_eq!(
            h.state().tabs.get(a).unwrap().path.as_deref(),
            Some(Path::new("C:/t/a.txt"))
        );
        assert_eq!(h.state().tabs.active_id(), Some(a));
        assert_eq!(names(&h), ["a.txt", "c.txt"]);
    }

    #[test]
    fn g16_no_tabs_save_keys_do_nothing_and_no_dialog_opens() {
        let (mut h, w) = ready();
        h.dispatch(Command::TabClose, &w); // 未編集の「無題-1」は確認なしで閉じる
        assert!(h.state().tabs.is_empty());
        w.dialogs.borrow_mut().clear();
        // キーを通しても、コマンドを直接呼んでも何も出ない
        h.key_down(&w, key(0x53, true, false));
        h.key_down(&w, shift_key(0x53, true));
        h.dispatch(Command::FileSave, &w);
        h.dispatch(Command::FileSaveAs, &w);
        h.dispatch(Command::TabNext, &w);
        h.dispatch(Command::TabClose, &w);
        assert!(w.dialogs.borrow().is_empty());
        assert!(!h.state().flow.is_saving());
        // 新規作成はできる
        h.dispatch(Command::FileNew, &w);
        assert_eq!(names(&h), ["無題-2"]);
    }

    #[test]
    fn no_tabs_editing_painting_and_probe_are_inert() {
        let (mut h, w) = ready();
        h.dispatch(Command::TabClose, &w);
        assert!(h.state().tabs.is_empty());
        assert_eq!(w.title.borrow().as_deref(), Some("Ultra Lightweight IDE"));
        h.char_input(&w, "a");
        assert!(!h.key_down(&w, key(0x08, false, false)));
        assert!(!h.key_down(&w, key(0x25, false, false)));
        h.dispatch(Command::EditUndo, &w);
        h.dispatch(Command::EditSelectAll, &w);
        assert!(h.probe(1).is_none() && h.probe_doc().is_none());
        // 本文は描かないが、周りの領域は描く
        let r = paint_full(&mut h, &w);
        assert!(!r.ops.is_empty());
        assert!(!r.ops.iter().any(|o| matches!(o, DrawOp::DrawShaped { .. })));
        assert_eq!(h.state().shell.status_cursor_text(), None);
        let v = h.state().view.rect();
        h.mouse(&w, mouse_at(MouseKind::Down, v.x + 60.0, v.y + 5.0, 0));
        h.mouse(&w, mouse_at(MouseKind::Up, v.x + 60.0, v.y + 5.0, 5));
        assert_eq!(
            h.cursor_at(PointDip {
                x: v.x + 60.0,
                y: v.y + 30.0
            }),
            CursorShape::Arrow
        );
    }

    #[test]
    fn ctx_follows_the_tabs() {
        let (mut h, w) = ready();
        let cx = h.ctx();
        assert_eq!(
            (cx.has_tabs, cx.tab_count, cx.active_read_only),
            (true, 1, false)
        );
        h.dispatch(Command::FileNew, &w);
        h.state.tabs.active_mut().unwrap().editor.read_only = true;
        let cx = h.ctx();
        assert_eq!(
            (cx.has_tabs, cx.tab_count, cx.active_read_only),
            (true, 2, true)
        );
    }

    #[test]
    fn a_stray_close_confirmation_result_is_harmless() {
        // C-004 のタグ（8）の結果は FileFlow に渡らない。閉じる流れが無ければ何も起きない
        let (mut h, w) = ready();
        answer_c004(&mut h, &w, messages::BTN_DISCARD_CLOSE);
        assert_eq!(h.state().tabs.len(), 1);
        assert!(h.state().close_flow.is_none());
    }

    #[test]
    fn save_result_for_a_tab_closed_meanwhile_is_dropped() {
        // 保存中のタブは閉じられない（H04）が、結果が来る前にタブが無くなる異常でも壊れない（G10）
        let (mut h, w, _fs, _a, b) = two_files();
        h.dispatch(Command::TabActivate(b.0), &w);
        h.dispatch(Command::FileSave, &w);
        assert!(h.state().flow.is_saving_tab(b));
        let closed: Option<Tab> = h.state.tabs.close(b);
        assert!(closed.is_some());
        wait(&mut h, &w, |h| !h.state().flow.is_saving());
        assert_eq!(h.state().tabs.len(), 1);
    }

    // ---- 単位 #4：タブバー・空状態・マウス・probe（T013・T020・T024〜T040・T042） ----

    fn mouse_btn(kind: MouseKind, button: MouseButton, p: PointDip, ms: u32) -> MouseEvent {
        MouseEvent {
            button,
            ..mouse_at(kind, p.x, p.y, ms)
        }
    }

    /// タブバー上のタブ `id` の矩形の中心付近（`tabbar_probe` の計算上の位置。閉じるボタンは避ける）。
    fn tab_center(h: &AppHandler, id: TabId) -> PointDip {
        let (_, r) = h
            .state()
            .shell
            .tabbar_probe()
            .tabs
            .into_iter()
            .find(|(i, _)| *i == id.0)
            .expect("tab in the bar");
        PointDip {
            x: r.x + r.w / 2.0 - 12.0,
            y: r.y + r.h / 2.0,
        }
    }

    /// タブバーが見せている（ID、● の有無）。
    fn bar(h: &AppHandler) -> Vec<(u32, bool)> {
        h.probe_tabs()
            .unwrap()
            .tabs
            .iter()
            .map(|t| (t.id, t.dirty))
            .collect()
    }

    #[test]
    fn t013_the_startup_tab_reaches_the_tab_bar_on_the_first_resize() {
        let (mut h, w) = setup();
        assert!(!h.state().tabs_synced);
        h.resized(&w, size());
        assert!(h.state().tabs_synced);
        let p = h.probe_tabs().unwrap();
        assert_eq!(p.tabs.len(), 1);
        assert_eq!(p.tabs[0].name, "無題-1");
        assert_eq!(p.active, Some(p.tabs[0].id));
        assert!(p.tabs[0].rect.w > 0.0);
        assert!(!p.arrows && p.hover.is_none() && p.tooltip.is_none());
        assert_eq!(p.dialog_target, None);
        // 2 回目以降のリサイズはタブバーの一覧を作り直さない（無効化は全体の 1 回だけ）
        w.invalidations.borrow_mut().clear();
        h.resized(&w, SizeDip { w: 900.0, h: 700.0 });
        assert_eq!(w.invalidations.borrow().as_slice(), &[None]);
    }

    #[test]
    fn t028_the_dirty_mark_in_the_bar_follows_edits_undo_and_save() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"a".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        let a = h.state().tabs.active_id().unwrap();
        assert_eq!(bar(&h), [(a.0, false)]);
        h.char_input(&w, "x");
        assert_eq!(bar(&h), [(a.0, true)]);
        assert!(h.key_down(&w, key(0x5A, true, false))); // Ctrl+Z：保存した状態へ戻る
        assert_eq!(bar(&h), [(a.0, false)]);
        h.char_input(&w, "y");
        assert!(h.key_down(&w, key(0x53, true, false))); // Ctrl+S
        wait(&mut h, &w, |h| !h.state().tabs.active().unwrap().is_dirty());
        assert_eq!(bar(&h), [(a.0, false)]);
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("a.txt — Ultra Lightweight IDE")
        );
    }

    #[test]
    fn t028_saving_a_background_tab_clears_its_mark_but_not_the_active_title() {
        let (mut h, w, _fs, a, b) = two_files();
        assert_eq!(bar(&h), [(a.0, false), (b.0, true)]);
        h.dispatch(Command::TabSaveId(b.0), &w);
        wait(&mut h, &w, |h| !h.state().tabs.get(b).unwrap().is_dirty());
        assert_eq!(bar(&h), [(a.0, false), (b.0, false)]);
        assert_eq!(h.state().tabs.active_id(), Some(a));
        assert_eq!(
            w.title.borrow().as_deref(),
            Some("a.txt — Ultra Lightweight IDE")
        );
    }

    #[test]
    fn t028_save_as_renames_the_tab_in_the_bar() {
        let (mut h, w, _fs, _a, b) = two_files();
        h.dispatch(Command::TabSaveAsId(b.0), &w);
        let tag = last_dialog_tag(&w);
        h.dialog_done(&w, tag, DialogResult::Picked(PathBuf::from("C:/t/c.txt")));
        wait(&mut h, &w, |h| {
            h.state().tabs.get(b).unwrap().path.as_deref() == Some(Path::new("C:/t/c.txt"))
        });
        let names: Vec<String> = h
            .probe_tabs()
            .unwrap()
            .tabs
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["a.txt", "c.txt"]);
    }

    #[test]
    fn t020_switching_kills_the_autoscroll_timer_and_the_drag() {
        let (mut h, w) = ready();
        let line: String = (0..300).map(|i| format!("line{i}\n")).collect();
        h.char_input(&w, &line);
        let v = h.state().view.rect();
        h.mouse(&w, mouse_at(MouseKind::Down, v.x + 60.0, v.y + 5.0, 0));
        assert!(h.state().view.is_dragging());
        // 表示域の外へドラッグ → 自動スクロールのタイマー
        h.mouse(
            &w,
            mouse_at(MouseKind::Move, v.x + 60.0, v.y + v.h + 30.0, 10),
        );
        assert!(h.state().view.autoscroll_active());
        assert!(!w.timers.borrow().is_empty());
        h.dispatch(Command::FileNew, &w);
        assert!(!h.state().view.autoscroll_active());
        assert!(!h.state().view.is_dragging());
        assert!(w.timers.borrow().iter().all(|t| t.0 == TIMER_SNAPSHOT));
    }

    #[test]
    fn h05_the_view_of_each_tab_survives_a_round_trip_and_is_clamped() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        let big: String = (0..300).map(|i| format!("line{i}\n")).collect();
        fs.put("C:/t/big.txt", big.into_bytes());
        fs.put("C:/t/small.txt", b"one\ntwo".to_vec());
        open_file(&mut h, &w, "C:/t/big.txt");
        let big_id = h.state().tabs.active_id().unwrap();
        open_file(&mut h, &w, "C:/t/small.txt");
        let small_id = h.state().tabs.active_id().unwrap();
        // 行数より大きい位置が入っていても、読み込むときに丸める
        h.state.tabs.get_mut(big_id).unwrap().view.top_line = 120;
        h.dispatch(Command::TabActivate(big_id.0), &w);
        assert_eq!(h.state().view.top_line(), 120);
        h.state.tabs.get_mut(small_id).unwrap().view.top_line = 500;
        h.dispatch(Command::TabActivate(small_id.0), &w);
        assert_eq!(h.state().view.top_line(), 1);
        h.dispatch(Command::TabActivate(big_id.0), &w);
        assert_eq!(h.state().view.top_line(), 120);
    }

    #[test]
    fn h06_closing_the_last_tab_shows_the_empty_state() {
        let (mut h, w) = ready();
        h.dispatch(Command::TabClose, &w);
        assert!(h.state().tabs.is_empty());
        assert_eq!(w.title.borrow().as_deref(), Some("Ultra Lightweight IDE"));
        assert_eq!(h.state().shell.title(), "Ultra Lightweight IDE");
        assert!(!h.ctx().has_tabs);
        // 保存は何も起こさない
        w.dialogs.borrow_mut().clear();
        h.dispatch(Command::FileSave, &w);
        assert!(w.dialogs.borrow().is_empty());
        // タブバーは空・文書の probe は null
        let p = h.probe_tabs().unwrap();
        assert!(p.tabs.is_empty() && p.active.is_none());
        assert!(h.probe_doc().is_none());
        // 案内が描かれる（`line_number` 色・エディタ領域の中央付近）
        let r = paint_full(&mut h, &w);
        let hint = r
            .ops
            .iter()
            .find_map(|o| match o {
                DrawOp::DrawText { s, origin, c, .. } if s == messages::EMPTY_HINT => {
                    Some((*origin, *c))
                }
                _ => None,
            })
            .expect("empty hint");
        let v = h.state().view.rect();
        assert!(hint.0.x > v.x && hint.0.x < v.x + v.w);
        assert!(hint.0.y > v.y && hint.0.y < v.y + v.h);
        assert_eq!(hint.1, h.state().shell.theme().line_number);
        // 新規作成で戻る：案内は消え、タブバーに 1 つ
        h.dispatch(Command::FileNew, &w);
        assert_eq!(h.probe_tabs().unwrap().tabs.len(), 1);
        let r = paint_full(&mut h, &w);
        assert!(
            !r.ops
                .iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == messages::EMPTY_HINT))
        );
    }

    #[test]
    fn h08_right_click_menu_save_saves_that_tab_and_keeps_the_active_tab() {
        let (mut h, w, fs, a, b) = two_files();
        paint_full(&mut h, &w);
        let p = tab_center(&h, b);
        h.mouse(&w, mouse_btn(MouseKind::Down, MouseButton::Right, p, 0));
        // メニューが要求される（アクティブは変わらない）
        assert_eq!(w.popup_requests.borrow().len(), 1);
        let ids: Vec<u32> = w.popup_requests.borrow()[0]
            .0
            .items
            .iter()
            .filter_map(|e| match e {
                PopupEntry::Item {
                    id, enabled: true, ..
                } => Some(*id),
                _ => None,
            })
            .collect();
        assert!(ids.contains(&messages::TAB_MENU_SAVE.0), "{ids:?}");
        assert_eq!(h.state().tabs.active_id(), Some(a));
        h.menu_result(&w, MenuOutcome::Selected(messages::TAB_MENU_SAVE.0));
        wait(&mut h, &w, |h| !h.state().tabs.get(b).unwrap().is_dirty());
        assert_eq!(fs.get(Path::new("C:/t/b.txt")).unwrap(), b"xb");
        assert_eq!(h.state().tabs.active_id(), Some(a));
        assert_eq!(bar(&h), [(a.0, false), (b.0, false)]);
        // メニューを取り消した場合は何も起きない
        h.mouse(&w, mouse_btn(MouseKind::Down, MouseButton::Right, p, 5));
        h.menu_result(&w, MenuOutcome::Cancelled);
        assert_eq!(h.state().tabs.len(), 2);
        assert!(w.dialogs.borrow().is_empty());
    }

    #[test]
    fn h08_right_click_menu_close_asks_c004_for_that_dirty_tab() {
        let (mut h, w, _fs, a, b) = two_files();
        paint_full(&mut h, &w);
        let p = tab_center(&h, b);
        h.mouse(&w, mouse_btn(MouseKind::Down, MouseButton::Right, p, 0));
        h.menu_result(&w, MenuOutcome::Selected(messages::TAB_MENU_CLOSE.0));
        assert_eq!(h.state().dialog_target, Some(b));
        assert_eq!(h.probe_tabs().unwrap().dialog_target, Some(b.0));
        assert_eq!(h.state().tabs.active_id(), Some(a));
    }

    #[test]
    fn middle_click_closes_the_tab_under_the_mouse() {
        let (mut h, w) = ready();
        h.dispatch(Command::FileNew, &w);
        h.dispatch(Command::FileNew, &w);
        paint_full(&mut h, &w);
        let v = ids(&h);
        let p = tab_center(&h, v[0]);
        h.mouse(&w, mouse_btn(MouseKind::Down, MouseButton::Middle, p, 0));
        assert_eq!(h.state().tabs.len(), 3, "押しただけでは閉じない");
        h.mouse(&w, mouse_btn(MouseKind::Up, MouseButton::Middle, p, 10));
        assert_eq!(ids(&h), [v[1], v[2]]);
        assert_eq!(h.state().tabs.active_id(), Some(v[2]));
        assert!(w.popup_requests.borrow().is_empty());
    }

    #[test]
    fn left_click_on_a_tab_activates_it_without_touching_the_editor() {
        let (mut h, w) = ready();
        h.char_input(&w, "abc");
        h.dispatch(Command::FileNew, &w);
        paint_full(&mut h, &w);
        let v = ids(&h);
        let p = tab_center(&h, v[0]);
        h.mouse(&w, mouse_btn(MouseKind::Down, MouseButton::Left, p, 0));
        h.mouse(&w, mouse_btn(MouseKind::Up, MouseButton::Left, p, 10));
        assert_eq!(h.state().tabs.active_id(), Some(v[0]));
        assert!(!h.state().view.is_dragging());
        assert_eq!(text(&h), "abc");
        let cur = h.state().tabs.active().unwrap().editor.cursor_line_col();
        assert_eq!(cur, (0, 3));
    }

    #[test]
    fn hover_over_a_tab_tracks_the_mouse_shows_the_tooltip_and_keys_dismiss_it() {
        let (mut h, w) = ready();
        h.dispatch(Command::FileNew, &w);
        paint_full(&mut h, &w);
        let v = ids(&h);
        let p = tab_center(&h, v[0]);
        w.invalidations.borrow_mut().clear();
        h.mouse(&w, mouse_btn(MouseKind::Move, MouseButton::Left, p, 0));
        assert_eq!(w.track_mouse_calls(), [true]);
        assert!(
            w.invalidations.borrow().iter().all(|r| r.is_some()),
            "タブバーだけ（全体ではない）"
        );
        assert_eq!(h.probe_tabs().unwrap().hover, Some((v[0].0, false)));
        // マウスが止まるとツールチップ
        h.mouse(&w, mouse_btn(MouseKind::Hover, MouseButton::Left, p, 800));
        assert_eq!(h.probe_tabs().unwrap().tooltip, Some(v[0].0));
        // キー入力で消え、その矩形が無効化される
        w.invalidations.borrow_mut().clear();
        h.key_down(&w, key(0x41, false, false));
        assert_eq!(h.probe_tabs().unwrap().tooltip, None);
        assert!(!w.invalidations.borrow().is_empty());
        // マウスが出ると hover が消える
        h.mouse(&w, mouse_btn(MouseKind::Leave, MouseButton::Left, p, 900));
        assert_eq!(h.probe_tabs().unwrap().hover, None);
        // 文字入力でも消える
        h.mouse(&w, mouse_btn(MouseKind::Move, MouseButton::Left, p, 1000));
        h.mouse(&w, mouse_btn(MouseKind::Hover, MouseButton::Left, p, 1800));
        assert!(h.probe_tabs().unwrap().tooltip.is_some());
        h.char_input(&w, "z");
        assert_eq!(h.probe_tabs().unwrap().tooltip, None);
    }

    #[test]
    fn probe_tabs_reports_names_flags_and_rects_without_paths() {
        let (mut h, w, _fs, a, b) = two_files();
        paint_full(&mut h, &w);
        let p = h.probe_tabs().unwrap();
        assert_eq!(p.active, Some(a.0));
        let got: Vec<(u32, &str, bool, bool)> = p
            .tabs
            .iter()
            .map(|t| (t.id, t.name.as_str(), t.dirty, t.ro))
            .collect();
        assert_eq!(
            got,
            [(a.0, "a.txt", false, false), (b.0, "b.txt", true, false)]
        );
        // タブは左から順に並び、矢印は無い
        assert!(p.tabs[0].rect.right() <= p.tabs[1].rect.x + 0.01);
        assert!(p.view.w > 0.0 && !p.arrows);
        assert!(p.arrow_left.is_none() && p.arrow_right.is_none());
        assert_eq!(p.scroll, 0.0);
        // `doc` はアクティブなタブ
        assert_eq!(h.probe_doc().unwrap().name, "a.txt");
    }

    // ---- 単位 #5：クリップボードと日本語 IME（contracts/core-ui-clipboard-ime.md §5：G01〜G18） ----

    use ulide_core::Selection;
    use ulide_platform::ui::{Clause, Composition};

    /// 内容 `s`、選択 `sel`（バイト位置：anchor, head）のアクティブなタブ。
    fn with_text(h: &mut AppHandler, w: &FakeWindow, s: &str, sel: (usize, usize)) {
        h.char_input(w, s);
        h.state.tabs.active_mut().unwrap().editor.sel = Selection {
            anchor: sel.0,
            head: sel.1,
        };
    }

    fn notice(h: &AppHandler) -> Option<&'static str> {
        h.probe_doc().unwrap().notice
    }

    fn comp(s: &str) -> Composition {
        Composition {
            text: s.to_string(),
            clauses: vec![Clause {
                range: 0..s.len(),
                target: true,
            }],
            cursor: s.len(),
        }
    }

    /// 読み取り専用のファイル「abc」を開いた状態。
    fn read_only_tab() -> (AppHandler, FakeWindow) {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/ro.txt", b"abc".to_vec());
        fs.set_readonly(Path::new("C:/t/ro.txt"), true);
        open_file(&mut h, &w, "C:/t/ro.txt");
        assert!(h.state().tabs.active().unwrap().editor.read_only);
        (h, w)
    }

    fn tab_text(h: &AppHandler, id: TabId) -> String {
        let b = &h.state().tabs.get(id).unwrap().editor.buffer;
        b.text_range(0..b.len())
    }

    #[test]
    fn g01_copy_sets_the_clipboard_and_keeps_the_content() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "abcd", (1, 3));
        h.dispatch(Command::EditCopy, &w);
        assert_eq!(w.clipboard.text.borrow().as_deref(), Some("bc"));
        assert_eq!(text(&h), "abcd");
    }

    #[test]
    fn g02_no_selection_does_not_touch_the_clipboard() {
        for cmd in [Command::EditCopy, Command::EditCut] {
            let (mut h, w) = ready();
            with_text(&mut h, &w, "abcd", (2, 2));
            h.dispatch(cmd, &w);
            assert!(w.clipboard.set_calls.borrow().is_empty(), "{cmd:?}");
            assert_eq!(text(&h), "abcd", "{cmd:?}");
        }
    }

    #[test]
    fn g03_cut_sets_the_clipboard_and_deletes_the_selection() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "abcd", (1, 3));
        h.dispatch(Command::EditCut, &w);
        assert_eq!(w.clipboard.text.borrow().as_deref(), Some("bc"));
        assert_eq!(text(&h), "ad");
        assert!(h.state().tabs.active().unwrap().is_dirty());
        h.dispatch(Command::EditUndo, &w);
        assert_eq!(text(&h), "abcd");
    }

    #[test]
    fn g04_cut_with_a_locked_clipboard_changes_nothing() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "abcd", (1, 3));
        w.clipboard.set_err.set(Some(ErrorKind::Locked));
        h.dispatch(Command::EditCut, &w);
        assert_eq!(text(&h), "abcd");
        assert_eq!(notice(&h), None);
        assert_eq!(h.state().tabs.active().unwrap().editor.sel.range(), 1..3);
    }

    #[test]
    fn g05_paste_inserts_with_the_buffer_eol() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "ab", (2, 2));
        *w.clipboard.text.borrow_mut() = Some("X\r\nY".to_string());
        h.dispatch(Command::EditPaste, &w);
        assert_eq!(text(&h), "abX\nY");
        assert_eq!(h.state().tabs.active().unwrap().editor.sel.head, 5);
        assert!(h.state().tabs.active().unwrap().is_dirty());
    }

    #[test]
    fn g06_paste_without_text_or_with_an_error_does_nothing() {
        // (クリップボードのテキスト, 注入する失敗)
        let cases = [(None, None), (Some("zz"), Some(ErrorKind::Locked))];
        for (clip, err) in cases {
            let (mut h, w) = ready();
            with_text(&mut h, &w, "ab", (2, 2));
            *w.clipboard.text.borrow_mut() = clip.map(str::to_string);
            w.clipboard.get_err.set(err);
            h.dispatch(Command::EditPaste, &w);
            assert_eq!(text(&h), "ab", "{clip:?} {err:?}");
            assert_eq!(notice(&h), None, "{clip:?} {err:?}");
        }
    }

    #[test]
    fn g07_read_only_cut_and_paste_show_i006_and_leave_the_clipboard() {
        for cmd in [Command::EditCut, Command::EditPaste] {
            let (mut h, w) = read_only_tab();
            h.state.tabs.active_mut().unwrap().editor.sel = Selection { anchor: 0, head: 2 };
            *w.clipboard.text.borrow_mut() = Some("Z".to_string());
            h.dispatch(cmd, &w);
            assert_eq!(text(&h), "abc", "{cmd:?}");
            assert!(w.clipboard.set_calls.borrow().is_empty(), "{cmd:?}");
            assert_eq!(w.clipboard.text.borrow().as_deref(), Some("Z"), "{cmd:?}");
            assert_eq!(notice(&h), Some("I-006"), "{cmd:?}");
        }
    }

    #[test]
    fn g08_read_only_copy_works() {
        let (mut h, w) = read_only_tab();
        h.state.tabs.active_mut().unwrap().editor.sel = Selection { anchor: 0, head: 2 };
        h.dispatch(Command::EditCopy, &w);
        assert_eq!(w.clipboard.text.borrow().as_deref(), Some("ab"));
        assert_eq!(notice(&h), None);
    }

    #[test]
    fn g09_no_tabs_clipboard_commands_do_nothing() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x57, true, false))); // Ctrl+W：タブが 0 個に
        assert!(h.state().tabs.is_empty());
        *w.clipboard.text.borrow_mut() = Some("Q".to_string());
        for cmd in [Command::EditCopy, Command::EditCut, Command::EditPaste] {
            h.dispatch(cmd, &w);
            assert!(w.clipboard.set_calls.borrow().is_empty(), "{cmd:?}");
            assert_eq!(w.clipboard.text.borrow().as_deref(), Some("Q"), "{cmd:?}");
        }
        assert!(h.state().tabs.is_empty());
    }

    #[test]
    fn clipboard_keys_reach_the_commands() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "abcd", (1, 3));
        assert!(h.key_down(&w, key(0x43, true, false))); // Ctrl+C
        assert_eq!(w.clipboard.text.borrow().as_deref(), Some("bc"));
        assert!(h.key_down(&w, key(0x58, true, false))); // Ctrl+X
        assert_eq!(text(&h), "ad");
        assert!(h.key_down(&w, key(0x56, true, false))); // Ctrl+V
        assert_eq!(text(&h), "abcd");
    }

    #[test]
    fn right_click_in_the_text_opens_the_editor_menu() {
        let (mut h, w) = ready();
        paint_full(&mut h, &w);
        let p = PointDip { x: 400.0, y: 200.0 };
        assert!(h.state().view.in_text_area(p));
        h.mouse(&w, mouse_btn(MouseKind::Down, MouseButton::Right, p, 10));
        assert_eq!(w.popup_requests.borrow().len(), 1);
        assert_eq!(h.state().shell.focus(), Area::Editor);
    }

    #[test]
    fn g10_copy_path_sets_the_full_path() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"a".to_vec());
        open_file(&mut h, &w, "C:/t/a.txt");
        let tab = h.state().tabs.active().unwrap();
        let want = tab.path.as_ref().unwrap().to_string_lossy().into_owned();
        let id = tab.id;
        h.dispatch(Command::TabCopyPath(id.0), &w);
        assert_eq!(w.clipboard.text.borrow().as_deref(), Some(want.as_str()));
    }

    #[test]
    fn g11_copy_path_of_an_untitled_tab_does_nothing() {
        let (mut h, w) = ready();
        let id = h.state().tabs.active_id().unwrap();
        h.dispatch(Command::TabCopyPath(id.0), &w);
        assert!(w.clipboard.set_calls.borrow().is_empty());
        // 存在しないタブも何もしない
        h.dispatch(Command::TabCopyPath(999), &w);
        assert!(w.clipboard.set_calls.borrow().is_empty());
    }

    #[test]
    fn g12_load_completion_during_composition_completes_and_commits_to_the_owner() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        h.char_input(&w, "z"); // 起動直後の未編集の「無題-1」は置き換わるので、編集しておく
        let a = h.state().tabs.active_id().unwrap();
        h.ime(&w, ImeEvent::Composition(comp("に")));
        assert!(h.state().view.is_composing());
        fs.put("C:/t/b.txt", Vec::new());
        open_file(&mut h, &w, "C:/t/b.txt");
        assert_eq!(h.state().tabs.len(), 2);
        assert_ne!(h.state().tabs.active_id(), Some(a));
        assert_eq!(w.ime.complete_calls.get(), 1);
        // 後から届く確定は持ち主 A へ。B は空のまま
        h.ime(&w, ImeEvent::Commit("x".to_string()));
        h.ime(&w, ImeEvent::End);
        assert_eq!(tab_text(&h, a), "zx");
        assert_eq!(text(&h), "");
        assert!(!h.state().view.is_composing());
    }

    #[test]
    fn g13_commit_after_the_owner_closed_is_dropped() {
        let (mut h, w) = ready();
        h.dispatch(Command::FileNew, &w);
        let a = h.state().tabs.iter().next().unwrap().id;
        h.dispatch(Command::TabActivate(a.0), &w);
        h.ime(&w, ImeEvent::Composition(comp("に")));
        h.dispatch(Command::TabClose, &w); // 持ち主 A を閉じる
        assert_eq!(h.state().tabs.len(), 1);
        assert!(!h.state().view.is_composing());
        assert_eq!(w.ime.complete_calls.get(), 1);
        h.ime(&w, ImeEvent::Commit("x".to_string()));
        h.ime(&w, ImeEvent::End);
        assert_eq!(text(&h), "");
        // タブが 0 個になった後でも落ちない
        h.dispatch(Command::TabClose, &w);
        h.ime(&w, ImeEvent::Commit("y".to_string()));
        h.ime(&w, ImeEvent::End);
        assert!(h.state().tabs.is_empty());
    }

    #[test]
    fn g14_read_only_commit_shows_i006() {
        let (mut h, w) = read_only_tab();
        h.ime(&w, ImeEvent::Composition(comp("日本語")));
        h.ime(&w, ImeEvent::Commit("日本語".to_string()));
        h.ime(&w, ImeEvent::End);
        assert_eq!(text(&h), "abc");
        assert_eq!(notice(&h), Some("I-006"));
    }

    #[test]
    fn commit_inserts_at_the_cursor_marks_dirty_and_probe_reports_the_composition() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "ab", (1, 1));
        h.ime(&w, ImeEvent::Composition(comp("にほんご")));
        h.ime(&w, ImeEvent::Commit("日本語".to_string()));
        h.ime(&w, ImeEvent::End);
        assert_eq!(text(&h), "a日本語b");
        assert!(h.state().tabs.active().unwrap().is_dirty());
        assert!(!h.state().view.is_composing());
        assert_eq!(h.probe(1).unwrap().ime.comp_len, 0);
        // 変換中は probe に長さ・カーソルが出る
        h.ime(&w, ImeEvent::Composition(comp("あ")));
        let p = h.probe(1).unwrap().ime;
        assert_eq!((p.comp_len, p.cursor), (3, 3));
        assert_ne!(p.comp_hash, 0);
    }

    #[test]
    fn g15_focus_area_toggles_ime_enable_once_each() {
        let (mut h, w) = ready();
        assert!(w.ime.enable_calls.borrow().is_empty());
        assert!(h.key_down(&w, key(0x75, false, false))); // F6：ツリーへ
        assert_eq!(w.ime.enable_calls.borrow().as_slice(), &[false]);
        assert!(h.key_down(&w, key(0x75, false, false))); // F6：エディタへ
        assert_eq!(w.ime.enable_calls.borrow().as_slice(), &[false, true]);
    }

    #[test]
    fn g16_tab_count_toggles_ime_enable() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x57, true, false))); // Ctrl+W：0 個
        assert_eq!(w.ime.enable_calls.borrow().as_slice(), &[false]);
        assert!(h.key_down(&w, key(0x4E, true, false))); // Ctrl+N
        assert_eq!(w.ime.enable_calls.borrow().as_slice(), &[false, true]);
    }

    #[test]
    fn g17_set_caret_only_when_the_rect_changes() {
        let (mut h, w) = ready();
        let n = |w: &FakeWindow| w.ime.set_caret_calls.borrow().len();
        assert_eq!(n(&w), 1); // 最初の位置合わせ
        h.char_input(&w, "a");
        assert_eq!(n(&w), 2); // カーソルが動いた
        assert!(h.key_down(&w, key(0x25, false, false))); // ←
        assert_eq!(n(&w), 3);
        assert!(h.key_down(&w, key(0x25, false, false))); // ← 先頭なので同じ位置
        assert_eq!(n(&w), 3);
        h.mouse(&w, mouse_at(MouseKind::Move, 400.0, 300.0, 5)); // ホバーでは触らない
        assert_eq!(n(&w), 3);
        h.resized(&w, SizeDip { w: 900.0, h: 700.0 }); // 行の本文の幅が変わる
        assert_eq!(n(&w), 4);
        h.resized(&w, SizeDip { w: 900.0, h: 700.0 }); // 同じ大きさ
        assert_eq!(n(&w), 4);
    }

    #[test]
    fn g18_composition_commit_end_sets_no_timers() {
        let (mut h, w) = ready();
        h.ime(&w, ImeEvent::Composition(comp("に")));
        h.ime(&w, ImeEvent::Composition(comp("にほ")));
        h.ime(&w, ImeEvent::Commit("日本".to_string()));
        h.ime(&w, ImeEvent::End);
        assert_eq!(text(&h), "日本");
        assert!(w.timer_log.borrow().iter().all(|t| t.0 == TIMER_SNAPSHOT));
        assert!(w.timers.borrow().iter().all(|t| t.0 == TIMER_SNAPSHOT));
    }

    #[test]
    fn focus_loss_ends_the_composition_and_menu_commands_request_completion() {
        let (mut h, w) = ready();
        h.ime(&w, ImeEvent::Composition(comp("に")));
        h.focus_changed(&w, false);
        assert!(!h.state().view.is_composing());
        // メニューの結果の前に、変換中なら確定を依頼する
        h.ime(&w, ImeEvent::Composition(comp("に")));
        h.menu_result(&w, MenuOutcome::Cancelled);
        assert_eq!(w.ime.complete_calls.get(), 1);
        // 変換中でなければ呼ばない
        h.ime(&w, ImeEvent::End);
        h.menu_result(&w, MenuOutcome::Cancelled);
        assert_eq!(w.ime.complete_calls.get(), 1);
    }

    #[test]
    fn ime_char_rect_delegates_to_the_view() {
        let (mut h, w) = ready();
        assert!(h.ime_char_rect(0).is_none());
        paint_full(&mut h, &w);
        h.ime(&w, ImeEvent::Composition(comp("にほ")));
        paint_full(&mut h, &w);
        assert!(h.ime_char_rect(0).is_some());
    }

    #[test]
    fn tab_menu_copy_path_follows_the_tab_path() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/a.txt", b"a".to_vec());
        h.char_input(&w, "z"); // 「無題-1」を編集して、開いても置き換わらないように
        open_file(&mut h, &w, "C:/t/a.txt");
        let ids = ids(&h);
        let enabled = |h: &mut AppHandler, w: &FakeWindow, id: TabId| {
            w.popup_requests.borrow_mut().clear();
            paint_full(h, w);
            let c = tab_center(h, id);
            h.mouse(w, mouse_btn(MouseKind::Down, MouseButton::Right, c, 10));
            let reqs = w.popup_requests.borrow();
            reqs[0].0.items.iter().find_map(|e| match e {
                PopupEntry::Item { id: 4, enabled, .. } => Some(*enabled),
                _ => None,
            })
        };
        assert_eq!(enabled(&mut h, &w, ids[0]), Some(false));
        assert_eq!(enabled(&mut h, &w, ids[1]), Some(true));
    }

    // ---- 構文ハイライト（単位 #6：T016・T020・T023〜T025、V17〜V19・V21・V22） ----

    use ulide_platform::ui::ColorRun;
    use ulide_ui::editor_view::TIMER_SYNTAX;

    const RS6: &str = "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\nfn e() {}\nfn f() {}";

    fn open_text(h: &mut AppHandler, w: &FakeWindow, fs: &FakeFs, path: &str, text: &str) {
        fs.put(path, text.as_bytes().to_vec());
        open_file(h, w, path);
    }

    /// Ctrl+Shift+S → 選択（`path`）→ そのパスになるまで。
    fn save_as_to(h: &mut AppHandler, w: &FakeWindow, path: &str) {
        w.dialogs.borrow_mut().clear();
        assert!(h.key_down(w, shift_key(0x53, true)));
        let tag = last_dialog_tag(w);
        h.dialog_done(w, tag, DialogResult::Picked(PathBuf::from(path)));
        wait(h, w, |h| {
            h.state().tabs.active().unwrap().path.as_deref() == Some(Path::new(path))
        });
    }

    /// 描いた本文のうち、テキストが `text` の行の色の範囲（行番号は対象外：テキストが違う）。
    fn runs_of_line(r: &RecordingRenderer, text: &str) -> Vec<Vec<ColorRun>> {
        r.ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::DrawShaped { text: t, runs, .. } if t == text => Some(runs.clone()),
                _ => None,
            })
            .collect()
    }

    fn is_rust(h: &AppHandler) -> bool {
        h.state().tabs.active().unwrap().highlighter.is_rust()
    }

    fn text_rect_invalidated(h: &AppHandler, w: &FakeWindow) -> bool {
        let t = h.state().view.text_rect();
        w.invalidations.borrow().contains(&Some(t))
    }

    #[test]
    fn highlighter_follows_the_tab_kind_and_probe_reports_it() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        assert!(!is_rust(&h), "新規タブは Plain");
        assert_eq!(h.probe(1).unwrap().syntax, SyntaxProbe::default());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        assert!(is_rust(&h));
        assert_eq!(
            h.probe(1).unwrap().syntax,
            SyntaxProbe {
                rust: true,
                pending: false
            }
        );
        let r = paint_full(&mut h, &w);
        let k = h.state().shell.theme().syntax_keyword;
        assert_eq!(
            runs_of_line(&r, "fn a() {}"),
            vec![vec![ColorRun {
                from: 0,
                to: 2,
                color: k
            }]]
        );
        // .txt は色なし
        fs.put("C:/t/b.txt", b"fn a() {}".to_vec());
        open_file(&mut h, &w, "C:/t/b.txt");
        assert!(!is_rust(&h));
        let r = paint_full(&mut h, &w);
        assert_eq!(runs_of_line(&r, "fn a() {}"), vec![Vec::<ColorRun>::new()]);
        assert!(!h.probe(1).unwrap().syntax.rust);
    }

    #[test]
    fn v21_save_as_txt_to_rs_turns_highlighting_on_and_repaints() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.txt", "fn a() {}");
        assert!(!is_rust(&h));
        paint_full(&mut h, &w);
        w.invalidations.borrow_mut().clear();
        save_as_to(&mut h, &w, "C:/t/b.rs");
        assert!(is_rust(&h));
        assert!(text_rect_invalidated(&h, &w), "本文が無効化される");
        let r = paint_full(&mut h, &w);
        assert_eq!(runs_of_line(&r, "fn a() {}")[0].len(), 1);
        assert!(h.probe(1).unwrap().syntax.rust);
    }

    #[test]
    fn v21_save_as_rs_to_txt_turns_highlighting_off_and_repaints() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", "fn a() {}");
        paint_full(&mut h, &w);
        w.invalidations.borrow_mut().clear();
        save_as_to(&mut h, &w, "C:/t/b.txt");
        assert!(!is_rust(&h));
        assert!(text_rect_invalidated(&h, &w));
        let r = paint_full(&mut h, &w);
        assert_eq!(runs_of_line(&r, "fn a() {}"), vec![Vec::<ColorRun>::new()]);
        assert!(!h.probe(1).unwrap().syntax.rust);
    }

    #[test]
    fn v21_save_as_rs_to_another_rs_keeps_the_highlighter() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        paint_full(&mut h, &w);
        w.invalidations.borrow_mut().clear();
        save_as_to(&mut h, &w, "C:/t/b.RS");
        assert!(is_rust(&h));
        assert!(
            !text_rect_invalidated(&h, &w),
            "作り直さない・本文は無効化しない"
        );
        let r = paint_full(&mut h, &w);
        assert_eq!(runs_of_line(&r, "fn a() {}")[0].len(), 1);
    }

    #[test]
    fn v22_overwrite_save_keeps_the_highlighter() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        paint_full(&mut h, &w);
        h.char_input(&w, "x");
        paint_full(&mut h, &w);
        w.invalidations.borrow_mut().clear();
        assert!(h.key_down(&w, key(0x53, true, false)));
        wait(&mut h, &w, |h| !h.state().tabs.active().unwrap().is_dirty());
        assert!(is_rust(&h));
        assert!(!text_rect_invalidated(&h, &w));
        assert!(!h.probe(1).unwrap().syntax.pending);
    }

    #[test]
    fn budget_exhausted_paint_is_continued_by_notified_then_goes_idle() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        h.state.view.set_syntax_budget_lines(Some(0));
        let wakes = w.waker.wake_count();
        let r = paint_full(&mut h, &w);
        let plain = runs_of_line(&r, "fn f() {}");
        assert_eq!(
            plain,
            vec![Vec::<ColorRun>::new()],
            "予算切れの行はプレーン"
        );
        assert!(h.probe(1).unwrap().syntax.pending);
        assert_eq!(w.waker.wake_count(), wakes + 1, "続きを 1 回だけ予約");
        // 再描画しても二重に予約しない
        paint_full(&mut h, &w);
        assert_eq!(w.waker.wake_count(), wakes + 1);
        // notified（チャネルが空でも続きをする）
        h.state.view.set_syntax_budget_lines(None);
        w.invalidations.borrow_mut().clear();
        h.notified(&w);
        assert!(!h.probe(1).unwrap().syntax.pending);
        assert!(!w.invalidations.borrow().is_empty(), "プレーンの行を無効化");
        assert_eq!(w.waker.wake_count(), wakes + 1, "続きの予約なし");
        let r = paint_full(&mut h, &w);
        assert_eq!(runs_of_line(&r, "fn f() {}")[0].len(), 1);
        // V19：アイドル
        w.invalidations.borrow_mut().clear();
        w.timer_log.borrow_mut().clear();
        for _ in 0..3 {
            h.notified(&w);
            paint_full(&mut h, &w);
        }
        w.invalidations.borrow_mut().clear();
        h.notified(&w);
        assert_eq!(w.waker.wake_count(), wakes + 1);
        assert!(w.timer_log.borrow().is_empty());
        assert!(w.invalidations.borrow().is_empty());
    }

    #[test]
    fn syntax_timer_is_routed_to_the_editor_view() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        h.state.view.set_syntax_budget_lines(Some(0));
        w.input_pending.set(true);
        let wakes = w.waker.wake_count();
        paint_full(&mut h, &w);
        assert!(w.timers.borrow().contains(&(TIMER_SYNTAX, 1)));
        assert_eq!(
            w.waker.wake_count(),
            wakes,
            "入力待ちは wake ではなくタイマー"
        );
        w.input_pending.set(false);
        h.state.view.set_syntax_budget_lines(None);
        h.timer(&w, TIMER_SYNTAX);
        assert!(
            w.timer_log.borrow().contains(&(TIMER_SYNTAX, false)),
            "kill_timer"
        );
        assert!(!w.timers.borrow().iter().any(|t| t.0 == TIMER_SYNTAX));
        assert!(!h.probe(1).unwrap().syntax.pending);
        // NOTICE_TIMER は今までどおりシェルへ
        h.timer(&w, NOTICE_TIMER);
    }

    #[test]
    fn typing_a_block_comment_start_invalidates_down_the_view_and_recolors() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        paint_full(&mut h, &w);
        w.invalidations.borrow_mut().clear();
        h.char_input(&w, "/*");
        let v = &h.state().view;
        let (y1, lh) = (v.text_top() + v.line_h(), v.line_h());
        assert!(
            w.invalidations
                .borrow()
                .iter()
                .flatten()
                .any(|r| r.y == y1 && r.h >= 5.0 * lh),
            "行 2 から下の矩形"
        );
        let r = paint_full(&mut h, &w);
        let c = h.state().shell.theme().syntax_comment;
        assert_eq!(
            runs_of_line(&r, "fn f() {}"),
            vec![vec![ColorRun {
                from: 0,
                to: 9,
                color: c
            }]]
        );
    }

    #[test]
    fn mutation_without_notification_is_still_rendered_correctly() {
        // R-04：通知（`after_edit_syntax`）を通らない変更でも、revision の照合で正しい色になる
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        paint_full(&mut h, &w);
        let tab = h.state.tabs.active_mut().unwrap();
        tab.editor.paste("/*", Instant::now()).unwrap(); // 表示も Highlighter も通さない
        let r = paint_full(&mut h, &w);
        let c = h.state().shell.theme().syntax_comment;
        let all = |t: &str, n: u32| {
            assert_eq!(
                runs_of_line(&r, t),
                vec![vec![ColorRun {
                    from: 0,
                    to: n,
                    color: c
                }]],
                "{t}"
            )
        };
        all("/*fn a() {}", 11);
        all("fn f() {}", 9);
    }

    #[test]
    fn ime_commit_to_an_inactive_tab_keeps_its_highlighter_correct() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", RS6);
        fs.put("C:/t/b.rs", RS6.as_bytes().to_vec());
        open_file(&mut h, &w, "C:/t/b.rs");
        let (a, b) = {
            let v = ids(&h);
            (v[0], v[1])
        };
        paint_full(&mut h, &w); // b を描く
        h.dispatch(Command::TabActivate(a.0), &w);
        paint_full(&mut h, &w);
        // b（アクティブでない）へ確定：表示は触らず、Highlighter だけ追従
        w.invalidations.borrow_mut().clear();
        h.commit_ime(b, "/*", &w);
        assert!(!text_rect_invalidated(&h, &w));
        h.dispatch(Command::TabActivate(b.0), &w);
        let r = paint_full(&mut h, &w);
        let c = h.state().shell.theme().syntax_comment;
        assert_eq!(
            runs_of_line(&r, "fn f() {}"),
            vec![vec![ColorRun {
                from: 0,
                to: 9,
                color: c
            }]]
        );
    }

    // ---- 検索・置換（単位 #7：contracts/ui-findbar.md §1 K・§3 F・§5 M） ------------------------

    use crate::find_flow;
    use ulide_platform::ui::FindProbe;
    use ulide_ui::overlays::find_bar::FindAction;

    const VK_F: u16 = 0x46;
    const VK_H: u16 = 0x48;
    const VK_Z: u16 = 0x5A;
    const VK_C: u16 = 0x43;
    const VK_A: u16 = 0x41;
    const VK_ESC: u16 = 0x1B;
    const VK_F3: u16 = 0x72;

    fn ctrl_f(h: &mut AppHandler, w: &FakeWindow) -> bool {
        h.key_down(w, key(VK_F, true, false))
    }

    fn ctrl_h(h: &mut AppHandler, w: &FakeWindow) -> bool {
        h.key_down(w, key(VK_H, true, false))
    }

    fn type_str(h: &mut AppHandler, w: &FakeWindow, s: &str) {
        for c in s.chars() {
            h.char_input(w, &c.to_string());
        }
    }

    fn fp(h: &AppHandler) -> FindProbe {
        h.probe_find().expect("バーが開いている")
    }

    fn find_sel(h: &AppHandler) -> (usize, usize) {
        let r = h.state().tabs.active().unwrap().editor.sel.range();
        (r.start, r.end)
    }

    fn undo_len(h: &AppHandler) -> usize {
        h.state().tabs.active().unwrap().editor.undo_len()
    }

    fn run_find(h: &mut AppHandler, w: &FakeWindow, a: FindAction) {
        find_flow::run(h, w, &[a]);
    }

    /// 内容 `s`、選択 `sel` のタブで Ctrl+F（検索モード）を開いた状態。
    fn find_with(s: &str, sel: (usize, usize)) -> (AppHandler, FakeWindow) {
        let (mut h, w) = ready();
        with_text(&mut h, &w, s, sel);
        assert!(ctrl_f(&mut h, &w));
        (h, w)
    }

    /// 内容 `s` のタブで、置換語 `rep` を持つ置換モードを開き、検索語 `q` を入力した状態。
    fn replace_with(s: &str, q: &str, rep: &str) -> (AppHandler, FakeWindow) {
        let (mut h, w) = ready();
        with_text(&mut h, &w, s, (0, 0));
        h.state.find_memory.replace = rep.to_string();
        assert!(ctrl_h(&mut h, &w));
        type_str(&mut h, &w, q);
        (h, w)
    }

    #[test]
    fn k01_ctrl_f_opens_the_find_bar_with_the_query_focused_and_selected() {
        let (mut h, w) = ready();
        assert!(h.state().find.is_none(), "起動時は作らない");
        assert!(h.probe_find().is_none());
        h.state.find_memory.query = "abc".to_string();
        assert!(ctrl_f(&mut h, &w));
        let b = h.state().find.as_ref().unwrap();
        assert_eq!(b.mode(), FindMode::Find);
        assert_eq!(fp(&h).focus, "query");
        assert_eq!(b.query_text(), "abc");
        // 全選択：入力すると置き換わる
        type_str(&mut h, &w, "x");
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "x");
        // 本文には入らない
        assert_eq!(text(&h), "");
    }

    #[test]
    fn k02_ctrl_h_opens_the_replace_mode() {
        let (mut h, w) = ready();
        assert!(ctrl_h(&mut h, &w));
        assert_eq!(h.state().find.as_ref().unwrap().mode(), FindMode::Replace);
        assert!(fp(&h).replace_mode);
        assert_eq!(fp(&h).focus, "query");
    }

    #[test]
    fn k03_ctrl_f_in_the_replace_mode_goes_back_to_find_with_the_query_selected() {
        let (mut h, w) = ready();
        assert!(ctrl_h(&mut h, &w));
        type_str(&mut h, &w, "ab");
        // 置換語へ移ってから Ctrl+F
        for _ in 0..5 {
            assert!(h.key_down(&w, key(0x09, false, false)));
        }
        assert_eq!(fp(&h).focus, "replace");
        assert!(ctrl_f(&mut h, &w));
        assert_eq!(h.state().find.as_ref().unwrap().mode(), FindMode::Find);
        assert_eq!(fp(&h).focus, "query");
        type_str(&mut h, &w, "z");
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "z");
    }

    #[test]
    fn k04_ctrl_h_with_the_editor_focused_switches_mode_and_retakes_the_anchor() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        h.state.find.as_mut().unwrap().blur();
        h.state.tabs.active_mut().unwrap().editor.sel = Selection { anchor: 8, head: 8 };
        assert!(ctrl_h(&mut h, &w));
        let b = h.state().find.as_ref().unwrap();
        assert_eq!(b.mode(), FindMode::Replace);
        assert_eq!(b.anchor, 8);
        assert_eq!(fp(&h).focus, "query");
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "foo");
    }

    #[test]
    fn k07_f3_and_shift_f3_move_between_matches_when_the_editor_has_focus() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        assert_eq!(find_sel(&h), (0, 3));
        h.state.find.as_mut().unwrap().blur();
        assert!(h.key_down(&w, key(VK_F3, false, false)));
        assert_eq!(find_sel(&h), (4, 7));
        assert_eq!(fp(&h).current, 2);
        let shift = KeyEvent {
            shift: true,
            ..key(VK_F3, false, false)
        };
        assert!(h.key_down(&w, shift));
        assert_eq!(find_sel(&h), (0, 3));
        // 折り返し（前へ）
        assert!(h.key_down(&w, shift));
        assert_eq!(find_sel(&h), (8, 11));
    }

    #[test]
    fn k08_f3_with_the_bar_closed_does_nothing() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "foo foo", (0, 0));
        assert!(!h.key_down(&w, key(VK_F3, false, false)));
        assert!(h.state().find.is_none());
        assert_eq!(find_sel(&h), (0, 0));
    }

    #[test]
    fn k09_esc_closes_the_bar_keeps_the_selection_and_remembers_the_query() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        w.invalidations.borrow_mut().clear();
        assert!(h.key_down(&w, key(VK_ESC, false, false)));
        assert!(h.state().find.is_none());
        assert_eq!(find_sel(&h), (0, 3));
        assert_eq!(h.state().find_memory.query, "foo");
        // バーとエディタの表示領域を無効化している
        let view = h.state().view.rect();
        assert!(w.invalidations.borrow().contains(&Some(view)));
        assert_eq!(h.state().shell.focus(), Area::Editor);
        // エディタにフォーカスがあるときの Esc も閉じる（A-007）
        assert!(ctrl_f(&mut h, &w));
        // 選択（現在の一致「Foo」）が 1 行以内なので、その文字列が初期値になる（FR-002）
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "Foo");
        h.state.find.as_mut().unwrap().blur();
        assert!(h.key_down(&w, key(VK_ESC, false, false)));
        assert!(h.state().find.is_none());
    }

    #[test]
    fn k10_esc_with_the_bar_closed_is_not_handled() {
        let (mut h, w) = ready();
        assert!(!h.key_down(&w, key(VK_ESC, false, false)));
    }

    #[test]
    fn k24_no_tabs_ctrl_f_and_ctrl_h_do_nothing() {
        let (mut h, w) = ready();
        h.dispatch(Command::TabClose, &w);
        assert!(h.state().tabs.is_empty());
        ctrl_f(&mut h, &w);
        ctrl_h(&mut h, &w);
        h.dispatch(Command::EditFind, &w);
        h.dispatch(Command::EditReplace, &w);
        assert!(h.state().find.is_none());
    }

    #[test]
    fn k21_f6_away_from_the_editor_blurs_the_bar_but_keeps_it_open() {
        let (mut h, w) = find_with("foo", (0, 0));
        assert_eq!(fp(&h).focus, "query");
        assert!(h.key_down(&w, key(0x75, false, false)));
        assert_ne!(h.state().shell.focus(), Area::Editor);
        assert_eq!(fp(&h).focus, "editor");
        // 文字はバーにもエディタにも入らない
        h.char_input(&w, "x");
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "");
        assert_eq!(text(&h), "foo");
    }

    #[test]
    fn k21_ctrl_s_passes_through_the_bar() {
        let (mut h, w) = find_with("foo", (0, 0));
        assert!(
            h.key_down(&w, key(0x53, true, false)),
            "Ctrl+S は従来どおり"
        );
        assert!(!w.dialogs.borrow().is_empty(), "無題は保存先を選ぶ");
    }

    #[test]
    fn f01_typing_the_query_searches_synchronously_and_selects_the_first_match() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        w.invalidations.borrow_mut().clear();
        type_str(&mut h, &w, "foo");
        let p = fp(&h);
        assert_eq!((p.total, p.current), (3, 1));
        assert!(!p.pending && !p.no_match);
        assert_eq!(find_sel(&h), (0, 3));
        let view = h.state().view.rect();
        assert!(w.invalidations.borrow().contains(&Some(view)));
        // 同期：タイマー・ワーカーは使わない
        assert!(w.timers.borrow().iter().all(|t| t.0 == TIMER_SNAPSHOT));
        assert!(h.state().workers.is_none());
    }

    #[test]
    fn f02_alt_c_toggles_case_sensitivity_and_searches_again() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        assert!(h.key_down(&w, key(VK_C, false, true)));
        let p = fp(&h);
        assert!(p.case_sensitive);
        assert_eq!((p.total, p.current), (1, 1));
        assert_eq!(find_sel(&h), (4, 7));
    }

    #[test]
    fn f02_alt_c_with_a_real_alt_press_keeps_the_bar_focused() {
        // 実機の順：Alt の押下 → C（Alt 付き）→ C の離し → Alt の離し。Alt 単独と見なしてメニューバーへ入らない
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        for _ in 0..2 {
            assert!(h.key_down(&w, key(0x12, false, true)));
            assert!(h.key_down(&w, key(VK_C, false, true)));
            h.key_up(&w, key(VK_C, false, true));
            h.key_up(&w, key(0x12, false, false));
            assert_eq!(h.state().shell.menu_bar_state(), MenuBarState::Inactive);
            assert_eq!(fp(&h).focus, "query");
        }
        let p = fp(&h);
        assert!(!p.case_sensitive, "2 回で元へ戻る");
        assert_eq!(p.total, 3);
    }

    #[test]
    fn f03_no_match_shows_no_match_and_keeps_the_selection() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        assert!(h.key_down(&w, key(VK_A, true, false)));
        type_str(&mut h, &w, "bar");
        let p = fp(&h);
        assert_eq!((p.total, p.current), (0, 0));
        assert!(p.no_match);
        assert_eq!(find_sel(&h), (0, 3), "選択は変えない");
    }

    #[test]
    fn f04_the_anchor_stays_where_the_bar_was_opened_while_typing() {
        let (mut h, w) = find_with("Foo foo FOO", (4, 4));
        assert_eq!(h.state().find.as_ref().unwrap().anchor, 4);
        type_str(&mut h, &w, "f");
        assert_eq!(find_sel(&h), (4, 5));
        type_str(&mut h, &w, "o");
        assert_eq!(find_sel(&h), (4, 6)); // カーソルが 5 でも基準は 4 のまま
        type_str(&mut h, &w, "o");
        assert_eq!(find_sel(&h), (4, 7));
    }

    #[test]
    fn f05_a_single_line_selection_becomes_the_query_and_is_searched_at_once() {
        let (h, _w) = find_with("Foo foo FOO", (4, 7));
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "foo");
        let p = fp(&h);
        assert_eq!((p.total, p.current, p.query_chars), (3, 2, 3));
        assert_eq!(find_sel(&h), (4, 7));
    }

    #[test]
    fn f06_a_multi_line_selection_falls_back_to_the_previous_query() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "foo\nfoo", (0, 7));
        h.state.find_memory.query = "zzz".to_string();
        assert!(ctrl_f(&mut h, &w));
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "zzz");
        // 開いて閉じると前回の値が残る（区別も）
        type_str(&mut h, &w, "oo");
        h.key_down(&w, key(VK_C, false, true));
        h.key_down(&w, key(VK_ESC, false, false));
        assert_eq!(h.state().find_memory.query, "oo");
        assert!(h.state().find_memory.case_sensitive);
        h.state.tabs.active_mut().unwrap().editor.sel = Selection::caret(0);
        assert!(ctrl_f(&mut h, &w));
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "oo");
        assert!(fp(&h).case_sensitive);
    }

    #[test]
    fn f06_a_long_selection_is_cut_at_1000_chars() {
        let (mut h, w) = ready();
        let s = "あ".repeat(1500);
        with_text(&mut h, &w, &s, (0, s.len()));
        assert!(ctrl_f(&mut h, &w));
        assert_eq!(fp(&h).query_chars, 1000);
    }

    #[test]
    fn m01_clicking_the_query_field_focuses_the_bar() {
        let (mut h, w) = find_with("foo", (0, 0));
        h.state.find.as_mut().unwrap().blur();
        assert_eq!(fp(&h).focus, "editor");
        let r = fp(&h).items[0];
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        h.mouse(&w, mouse_at(MouseKind::Down, x, y, 10));
        h.mouse(&w, mouse_at(MouseKind::Up, x, y, 20));
        assert_eq!(fp(&h).focus, "query");
        // クリックはエディタの選択を動かさない
        assert_eq!(find_sel(&h), (0, 0));
    }

    #[test]
    fn m02_clicking_the_editor_text_blurs_the_bar_and_moves_the_cursor() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        assert_eq!(find_sel(&h), (0, 3));
        let t = h.state().view.text_rect();
        let (x, y) = (t.x + 1.0, t.y + 2.0);
        h.mouse(&w, mouse_at(MouseKind::Down, x, y, 10));
        h.mouse(&w, mouse_at(MouseKind::Up, x, y, 20));
        assert!(h.state().find.is_some(), "バーは開いたまま");
        assert_eq!(fp(&h).focus, "editor");
        assert_eq!(find_sel(&h), (0, 0));
        // 以降の文字はエディタへ
        h.char_input(&w, "x");
        assert_eq!(text(&h), "xFoo foo FOO");
    }

    #[test]
    fn m06_the_cursor_is_an_ibeam_over_the_query_field_and_an_arrow_on_the_buttons() {
        let (h, _w) = find_with("foo", (0, 0));
        let p = fp(&h);
        let q = p.items[0];
        let at = |r: RectDip| PointDip {
            x: r.x + 2.0,
            y: r.y + 2.0,
        };
        assert_eq!(h.cursor_at(at(q)), CursorShape::IBeam);
        assert_eq!(h.cursor_at(at(p.items[4])), CursorShape::Arrow); // ×
    }

    #[test]
    fn f12_editing_in_the_editor_searches_again_without_moving_the_selection() {
        let (mut h, w) = find_with("foo foo foo", (11, 11));
        type_str(&mut h, &w, "foo");
        assert_eq!(fp(&h).total, 3);
        h.state.find.as_mut().unwrap().blur();
        h.state.tabs.active_mut().unwrap().editor.sel = Selection::caret(11);
        h.char_input(&w, "foo");
        assert_eq!(fp(&h).total, 4);
        assert_eq!(find_sel(&h), (14, 14), "選択は動かさない");
        // F13：Undo で戻る
        assert!(h.key_down(&w, key(VK_Z, true, false)));
        assert_eq!(fp(&h).total, 3);
    }

    #[test]
    fn f14_switching_tabs_searches_the_new_tab() {
        let (mut h, w) = ready();
        with_text(&mut h, &w, "foo", (0, 0));
        h.dispatch(Command::FileNew, &w);
        with_text(&mut h, &w, "foo foo foo foo foo", (0, 0));
        h.dispatch(Command::TabPrev, &w);
        assert!(ctrl_f(&mut h, &w));
        type_str(&mut h, &w, "foo");
        assert_eq!(fp(&h).total, 1);
        h.dispatch(Command::TabNext, &w);
        assert_eq!(fp(&h).total, 5);
    }

    #[test]
    fn f15_closing_the_last_tab_closes_the_bar() {
        let (mut h, w) = find_with("foo", (0, 0));
        type_str(&mut h, &w, "foo");
        h.dispatch(Command::TabClose, &w);
        // 未保存のタブなので C-004 で「保存しないで閉じる」
        answer_c004(&mut h, &w, messages::BTN_DISCARD_CLOSE);
        assert!(h.state().tabs.is_empty());
        assert!(h.state().find.is_none());
        assert_eq!(h.state().find_memory.query, "foo");
    }

    #[test]
    fn f16_replace_one_replaces_the_current_match_and_selects_the_next() {
        let (mut h, w) = replace_with("foo foo foo", "foo", "bar");
        assert_eq!(find_sel(&h), (0, 3));
        let u = undo_len(&h);
        run_find(&mut h, &w, FindAction::ReplaceOne);
        assert_eq!(text(&h), "bar foo foo");
        assert_eq!(undo_len(&h), u + 1);
        assert_eq!(find_sel(&h), (4, 7));
        let p = fp(&h);
        assert_eq!((p.total, p.current), (2, 1));
    }

    #[test]
    fn f17_replace_one_with_the_cursor_elsewhere_only_selects_the_match() {
        let (mut h, w) = replace_with("foo foo foo", "foo", "bar");
        h.state.tabs.active_mut().unwrap().editor.sel = Selection::caret(8);
        let u = undo_len(&h);
        run_find(&mut h, &w, FindAction::ReplaceOne);
        assert_eq!(text(&h), "foo foo foo");
        assert_eq!(undo_len(&h), u);
        assert_eq!(find_sel(&h), (8, 11));
        assert_eq!(fp(&h).current, 3);
    }

    #[test]
    fn f18_replacing_the_last_match_leaves_the_caret_after_it_and_no_match() {
        let (mut h, w) = replace_with("foo", "foo", "bar");
        run_find(&mut h, &w, FindAction::ReplaceOne);
        assert_eq!(text(&h), "bar");
        assert_eq!(find_sel(&h), (3, 3));
        let p = fp(&h);
        assert_eq!(p.total, 0);
        assert!(p.no_match);
    }

    #[test]
    fn a009_replacing_does_not_search_the_new_text_again() {
        // 「a」→「aa」：置換でできた文字列は次の対象にしない
        let (mut h, w) = replace_with("a a", "a", "aa");
        run_find(&mut h, &w, FindAction::ReplaceOne);
        assert_eq!(text(&h), "aa a");
        assert_eq!(find_sel(&h), (3, 4), "置換後の直後から探す（3 つ目の a）");
    }

    #[test]
    fn f19_replace_all_is_one_undo_step_and_shows_i008() {
        let (mut h, w) = replace_with("foo foo foo", "foo", "bar");
        let u = undo_len(&h);
        run_find(&mut h, &w, FindAction::ReplaceAll);
        assert_eq!(text(&h), "bar bar bar");
        assert_eq!(undo_len(&h), u + 1);
        assert_eq!(notice(&h), Some("I-008"));
        assert_eq!(h.state().shell.notice_text(), Some("3 件を置換しました。"));
        let p = fp(&h);
        assert_eq!(p.total, 0);
        assert!(p.no_match);
        // K19：バーにフォーカスのまま Ctrl+Z → エディタの Undo で置換前に戻る
        assert_eq!(fp(&h).focus, "query");
        assert!(h.key_down(&w, key(VK_Z, true, false)));
        assert_eq!(text(&h), "foo foo foo");
        assert_eq!(fp(&h).total, 3);
    }

    #[test]
    fn f20_replace_all_with_no_match_changes_nothing_and_shows_zero() {
        let (mut h, w) = replace_with("foo foo", "zzz", "bar");
        let u = undo_len(&h);
        run_find(&mut h, &w, FindAction::ReplaceAll);
        assert_eq!(text(&h), "foo foo");
        assert_eq!(undo_len(&h), u);
        assert_eq!(h.state().shell.notice_text(), Some("0 件を置換しました。"));
    }

    #[test]
    fn k17_the_query_undo_step_comes_before_the_editor_undo() {
        let (mut h, w) = find_with("foo", (0, 0));
        type_str(&mut h, &w, "fo");
        // 入力欄に取り消しの段がある：入力欄を戻す（エディタは不変）
        assert!(h.key_down(&w, key(VK_Z, true, false)));
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "");
        assert_eq!(text(&h), "foo");
    }

    #[test]
    fn k12_enter_in_the_replace_field_replaces_one() {
        let (mut h, w) = replace_with("foo foo", "foo", "bar");
        for _ in 0..5 {
            h.key_down(&w, key(0x09, false, false)); // Aa ↑ ↓ × 置換語
        }
        assert_eq!(fp(&h).focus, "replace");
        assert!(h.key_down(&w, key(0x0D, false, false)));
        assert_eq!(text(&h), "bar foo");
    }

    #[test]
    fn f21_read_only_replace_does_nothing_and_shows_no_notice() {
        let (mut h, w) = read_only_tab();
        h.state.find_memory.replace = "X".to_string();
        assert!(ctrl_h(&mut h, &w));
        type_str(&mut h, &w, "b");
        assert!(!fp(&h).replace_enabled);
        let u = undo_len(&h);
        run_find(&mut h, &w, FindAction::ReplaceOne);
        run_find(&mut h, &w, FindAction::ReplaceAll);
        assert_eq!(text(&h), "abc");
        assert_eq!(undo_len(&h), u);
        assert_eq!(notice(&h), None);
        // `edit()` も読み取り専用の `ReplaceRanges` で I-006 を出さない
        h.edit(
            EditCmd::ReplaceRanges {
                ranges: std::iter::once(0..1).collect(),
                text: "x".to_string(),
            },
            &w,
        );
        assert_eq!(text(&h), "abc");
        assert_eq!(notice(&h), None);
        // 検索と選択は読み取り専用でも働く
        assert_eq!((fp(&h).total, fp(&h).current), (1, 1));
        assert_eq!(find_sel(&h), (1, 2));
    }

    #[test]
    fn f22_an_open_bar_costs_nothing_while_idle() {
        let (mut h, w) = find_with("foo foo", (0, 0));
        type_str(&mut h, &w, "foo");
        w.invalidations.borrow_mut().clear();
        w.timer_log.borrow_mut().clear();
        h.notified(&w);
        assert!(w.invalidations.borrow().is_empty());
        assert!(w.timer_log.borrow().is_empty());
        assert!(h.state().workers.is_none());
    }

    #[test]
    fn probe_find_has_counts_and_rects_but_never_the_text() {
        let (mut h, w) = find_with("foo foo", (0, 0));
        type_str(&mut h, &w, "foo");
        let p = fp(&h);
        assert!(p.open && !p.replace_mode);
        assert_eq!(
            (p.total, p.current, p.query_chars, p.replace_chars),
            (2, 1, 3, 0)
        );
        assert!(p.bar.w > 0.0 && p.bar.h > 0.0);
        // 右上：エディタの上端 + 4、右端はスクロールバーの左
        let v = h.state().view.rect();
        assert_eq!(p.bar.y, v.y + 4.0);
        assert_eq!(p.bar.x + p.bar.w, v.x + v.w - h.state().view.vbar_rect().w);
    }

    #[test]
    fn paint_draws_the_bar_after_the_text_and_highlights_the_matches() {
        let (mut h, w) = find_with("Foo foo FOO", (0, 0));
        type_str(&mut h, &w, "foo");
        let r = paint_full(&mut h, &w);
        let theme = h.state().shell.theme();
        // 件数欄 `1/3`
        assert!(
            r.ops
                .iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == "1/3"))
        );
        // 現在の一致の枠（V03）
        assert!(r.ops.iter().any(|o| matches!(o,
            DrawOp::StrokeRect { c, width, .. } if *c == theme.focus_border && *width == 1.0)));
        // バーは本文の後
        let bar_bg = fp(&h).bar;
        let i_bar = r
            .ops
            .iter()
            .position(
                |o| matches!(o, DrawOp::FillRect { r, c } if *r == bar_bg && *c == theme.chrome_bg),
            )
            .unwrap();
        let i_text = r
            .ops
            .iter()
            .position(|o| matches!(o, DrawOp::DrawShaped { .. }))
            .unwrap();
        assert!(i_text < i_bar);
        // 閉じるとバーは消える
        h.key_down(&w, key(VK_ESC, false, false));
        let r2 = paint_full(&mut h, &w);
        assert!(
            !r2.ops
                .iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s == "1/3"))
        );
    }

    #[test]
    fn ime_commit_goes_to_the_focused_query_field() {
        let (mut h, w) = find_with("日本語 日本語", (0, 0));
        h.ime(&w, ImeEvent::Commit("日本".to_string()));
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "日本");
        assert_eq!(fp(&h).total, 2);
        assert_eq!(text(&h), "日本語 日本語", "本文には入らない");
    }

    // ---- 1 MB 超（ワーカー：F07〜F11、N08、T031）と入力欄の操作（K18〜K20・K22・K23、契約 §6） ----

    use ulide_ui::overlays::find_bar::FindItem;

    fn kev(vk: u16, ctrl: bool, shift: bool) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl,
            shift,
            alt: false,
            repeat: false,
            composing: false,
        }
    }

    fn find_timer_set(w: &FakeWindow) -> bool {
        w.timers.borrow().iter().any(|(id, _)| *id == FIND_TIMER)
    }

    /// 2 MB 超の内容（`ab\n` × 700,000）。`ab` は 700,000 件で打ち切り（100,000 件）になる。
    fn big_ab() -> String {
        "ab\n".repeat(700_000)
    }

    fn text_starts_with(h: &AppHandler, p: &str) -> bool {
        let b = &h.state().tabs.active().unwrap().editor.buffer;
        b.text_range(0..p.len().min(b.len())) == p
    }

    #[test]
    fn f07_to_f10_a_large_tab_debounces_then_searches_on_the_scan_worker() {
        let (mut h, w) = find_with(&big_ab(), (0, 0));
        w.timer_log.borrow_mut().clear();
        // F07：同期では探さない。「検索中…」、FIND_TIMER を 150 ms で張る
        type_str(&mut h, &w, "a");
        assert!(fp(&h).pending);
        assert_eq!(fp(&h).total, 0);
        assert!(w.timers.borrow().contains(&(FIND_TIMER, 150)));
        assert!(h.state().workers.is_none(), "満了まではワーカーへ出さない");
        // F08：入力でタイマーを張り直す（1 つだけ）
        type_str(&mut h, &w, "b");
        let n = w
            .timers
            .borrow()
            .iter()
            .filter(|(id, _)| *id == FIND_TIMER)
            .count();
        assert_eq!(n, 1);
        assert_eq!(w.timer_log.borrow().len(), 2);
        assert!(h.state().workers.is_none());
        // F09：満了で kill_timer → Job::Find（Scan）
        h.timer(&w, FIND_TIMER);
        assert!(!find_timer_set(&w));
        assert!(h.state().workers.as_ref().unwrap().is_started(Lane::Scan));
        assert!(!h.state().workers.as_ref().unwrap().is_started(Lane::Io));
        assert_ne!(h.state().find.as_ref().unwrap().req, 0);
        // F10：結果を反映、pending を下ろし、検索語の変更による検索なので現在の一致を選ぶ
        wait(&mut h, &w, |h| !fp(h).pending);
        let p = fp(&h);
        assert_eq!((p.total, p.current, p.truncated), (100_000, 1, true));
        assert_eq!(find_sel(&h), (0, 2));
        // N08：打ち切った一覧の件数欄は「1/100,000+」、前へで一覧の末尾へ折り返す
        let bar = h.state().find.as_ref().unwrap();
        assert_eq!(
            messages::count_text(bar.state.count_label()).as_deref(),
            Some("1/100,000+")
        );
        run_find(&mut h, &w, FindAction::SelectPrev);
        assert_eq!(fp(&h).current, 100_000);
        assert_eq!(find_sel(&h), (299_997, 299_999));
    }

    #[test]
    fn f11_stale_requests_and_other_revisions_are_dropped() {
        let (mut h, w) = find_with(&big_ab(), (0, 0));
        type_str(&mut h, &w, "ab");
        h.timer(&w, FIND_TIMER);
        wait(&mut h, &w, |h| !fp(h).pending);
        let before = fp(&h);
        let (tab, rev) = {
            let t = h.state().tabs.active().unwrap();
            (t.id.0, t.editor.buffer.revision())
        };
        let other = ulide_core::search::Matches {
            ranges: vec![ulide_core::search::MatchRange { start: 3, end: 5 }],
            truncated: false,
        };
        // 古い（今の依頼でない）req の結果
        h.state.find.as_mut().unwrap().req = 900;
        find_flow::on_found(&mut h, &w, 899, tab, rev, Some(other.clone()));
        let after = fp(&h);
        assert_eq!((after.total, after.current), (before.total, before.current));
        // req は合うが版が違う結果
        find_flow::on_found(&mut h, &w, 900, tab, rev + 1, Some(other.clone()));
        assert_eq!(
            (fp(&h).total, fp(&h).current),
            (before.total, before.current)
        );
        assert!(!fp(&h).pending);
        // 違うタブの結果
        h.state.find.as_mut().unwrap().req = 902;
        find_flow::on_found(&mut h, &w, 902, tab + 1, rev, Some(other.clone()));
        assert_eq!(fp(&h).total, before.total);
        // 取り消し（None）も状態を変えない
        h.state.find.as_mut().unwrap().req = 901;
        find_flow::on_found(&mut h, &w, 901, tab, rev, None);
        assert_eq!(
            (fp(&h).total, fp(&h).current),
            (before.total, before.current)
        );
        assert_eq!(find_sel(&h), (0, 2));
    }

    #[test]
    fn f09_a_new_request_cancels_the_previous_one_and_close_kills_the_timer() {
        let (mut h, w) = find_with(&big_ab(), (0, 0));
        type_str(&mut h, &w, "a");
        h.timer(&w, FIND_TIMER);
        let first = h.state().find.as_ref().unwrap().req;
        type_str(&mut h, &w, "b");
        h.timer(&w, FIND_TIMER);
        let second = h.state().find.as_ref().unwrap().req;
        assert!(second > first);
        wait(&mut h, &w, |h| !fp(h).pending);
        assert_eq!(fp(&h).total, 100_000);
        // 入力中に閉じたらタイマーを止める
        type_str(&mut h, &w, "x");
        assert!(find_timer_set(&w));
        assert!(h.key_down(&w, key(VK_ESC, false, false)));
        assert!(h.state().find.is_none());
        assert!(!find_timer_set(&w));
    }

    #[test]
    fn t031_replace_one_on_a_large_tab_selects_the_next_match_then_the_worker_fixes_the_count() {
        // 1 行 101 バイト × 20,000 行 ≈ 2 MB、各ブロックの先頭に foo
        let block = format!("foo\n{}\n", "y".repeat(96));
        let (mut h, w) = replace_with(&block.repeat(20_000), "foo", "bar");
        h.timer(&w, FIND_TIMER);
        wait(&mut h, &w, |h| !fp(h).pending);
        assert_eq!((fp(&h).total, fp(&h).current), (20_000, 1));
        assert_eq!(find_sel(&h), (0, 3));
        run_find(&mut h, &w, FindAction::ReplaceOne);
        assert!(text_starts_with(&h, "bar\n"));
        // 手元の一覧をずらして次の一致を選ぶ（A-018）。デバウンスなしでワーカーへ
        assert_eq!(find_sel(&h), (101, 104));
        assert!(fp(&h).pending);
        assert!(!find_timer_set(&w));
        wait(&mut h, &w, |h| !fp(h).pending);
        assert_eq!((fp(&h).total, fp(&h).current), (19_999, 1));
        assert_eq!(find_sel(&h), (101, 104), "ワーカーの結果で選択は動かさない");
        // 続けて 1 件置換できる
        run_find(&mut h, &w, FindAction::ReplaceOne);
        assert_eq!(find_sel(&h), (202, 205));
    }

    #[test]
    fn k18_ctrl_z_without_an_input_undo_level_undoes_the_editor() {
        let (mut h, w) = find_with("foo", (3, 3));
        assert_eq!(
            h.state().find.as_ref().unwrap().focus,
            Some(FindItem::Query)
        );
        assert!(h.key_down(&w, key(VK_Z, true, false)));
        assert_eq!(text(&h), "", "エディタの Undo");
        assert!(h.state().find.is_some());
    }

    #[test]
    fn k19_ctrl_z_right_after_replace_all_undoes_the_replacement() {
        let (mut h, w) = replace_with("foo foo", "foo", "bar");
        run_find(&mut h, &w, FindAction::ReplaceAll);
        assert_eq!(text(&h), "bar bar");
        // 置換で入力欄の段は消えている（A-010）ので、Ctrl+Z はエディタへ
        assert!(h.key_down(&w, key(VK_Z, true, false)));
        assert_eq!(text(&h), "foo foo");
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "foo");
    }

    #[test]
    fn k20_ctrl_a_c_x_v_work_on_the_input_and_leave_the_editor_alone() {
        let (mut h, w) = find_with("foo bar", (0, 0));
        type_str(&mut h, &w, "foo");
        let sel = find_sel(&h);
        assert!(h.key_down(&w, key(VK_A, true, false)));
        assert!(h.key_down(&w, key(VK_C, true, false)));
        assert_eq!(w.clipboard.text.borrow().as_deref(), Some("foo"));
        assert!(h.key_down(&w, kev(0x58, true, false))); // Ctrl+X
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "");
        assert!(h.key_down(&w, kev(0x56, true, false))); // Ctrl+V
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "foo");
        assert_eq!(text(&h), "foo bar");
        assert_eq!(find_sel(&h), sel);
    }

    #[test]
    fn k22_caret_keys_and_deletes_edit_the_input_only() {
        let (mut h, w) = find_with("foo bar", (2, 2));
        type_str(&mut h, &w, "foo");
        let sel = find_sel(&h);
        assert!(h.key_down(&w, kev(0x24, false, false))); // Home
        assert!(h.key_down(&w, kev(0x2E, false, false))); // Delete
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "oo");
        assert!(h.key_down(&w, kev(0x23, false, false))); // End
        assert!(h.key_down(&w, kev(0x08, false, false))); // BackSpace
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "o");
        // 検索語が変わると現在の一致（基準 2 以降の最初の `o`）を選ぶ。キーそのものはエディタに届かない
        assert_ne!(find_sel(&h), sel);
        let sel = find_sel(&h);
        assert!(h.key_down(&w, kev(0x25, false, true))); // Shift+←
        assert_eq!(text(&h), "foo bar");
        assert_eq!(find_sel(&h), sel);
    }

    #[test]
    fn k23_keys_while_composing_are_left_to_the_ime() {
        let (mut h, w) = find_with("foo", (0, 0));
        type_str(&mut h, &w, "fo");
        let mut e = kev(0x08, false, false);
        e.composing = true;
        assert!(!h.key_down(&w, e));
        assert_eq!(h.state().find.as_ref().unwrap().query_text(), "fo");
    }

    #[test]
    fn ime_position_follows_the_focused_input_and_returns_to_the_editor() {
        let (mut h, w) = find_with("日本語", (0, 0));
        h.ime(&w, ImeEvent::Composition(comp("にほん")));
        paint_full(&mut h, &w); // 欄の整形は描画で行い、IME の矩形はその結果から答える（再整形しない）
        let bar = h.state().find.as_ref().unwrap().rect();
        let inside = |r: RectDip| r.y >= bar.y && r.y < bar.y + bar.h && r.x >= bar.x;
        let r = h.ime_char_rect(0).expect("入力欄の文字の矩形");
        assert!(inside(r), "{r:?} {bar:?}");
        let (caret, field) = *w.ime.set_caret_calls.borrow().last().unwrap();
        assert!(inside(caret) && inside(field), "{caret:?} {field:?}");
        assert_eq!(text(&h), "日本語", "変換中は本文を変えない");
        h.ime(&w, ImeEvent::Commit("日本".to_string()));
        h.ime(&w, ImeEvent::End);
        assert_eq!(fp(&h).total, 1);
        // バーのフォーカスが外れたらエディタのキャレットへ戻る
        h.state.find.as_mut().unwrap().blur();
        h.sync_ime(&w);
        let (caret, _) = *w.ime.set_caret_calls.borrow().last().unwrap();
        assert!(!inside(caret), "{caret:?}");
        assert_eq!(h.ime_char_rect(0), h.state().view.ime_char_rect(0));
    }

    // ---- 単位 #11：エラーログの呼び出し（LG01〜LG10、A-010）と測定用の故障（T035） ----

    /// ログ付きのハンドラー。ログは `FakeFs` に追記する（本物の `%LOCALAPPDATA%` には触れない）。
    fn logged() -> (AppHandler, FakeWindow, Arc<FakeFs>, Arc<ErrLog>) {
        let fs = Arc::new(FakeFs::new());
        fs.put_dir("C:/d");
        let log = Arc::new(ErrLog::new(fs.clone(), || {
            Some(PathBuf::from("C:/d/UltraLightIDE/logs"))
        }));
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::with_data_dir("C:/d/UltraLightIDE")),
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_errlog(log.clone())
        .with_clock(Arc::new(UtcClock));
        let w = FakeWindow::default();
        h.resized(&w, size());
        (h, w, fs, log)
    }

    /// ログの全文（書き終えるまで待つ）。
    fn log_text(fs: &FakeFs, log: &ErrLog) -> String {
        log.flush(Duration::from_millis(500));
        fs.appended().join("")
    }

    /// 記録が `n` 件になるまで待つ。
    fn wait_records(h: &mut AppHandler, w: &FakeWindow, log: &ErrLog, n: u64) {
        wait(h, w, |_| log.stats().records >= n);
    }

    /// Ctrl+O → 選択（結果は待たない）。
    fn pick_open(h: &mut AppHandler, w: &FakeWindow, path: &str) {
        assert!(h.key_down(w, key(0x4F, true, false)));
        let tag = last_dialog_tag(w);
        h.dialog_done(w, tag, DialogResult::Picked(PathBuf::from(path)));
    }

    fn error_dialogs(w: &FakeWindow) -> usize {
        let tag = DialogTag::Error.to_u32();
        w.dialogs.borrow().iter().filter(|d| d.tag() == tag).count()
    }

    /// LG01：保存の失敗 → `ERROR [fileio] save_failed kind=… code=0x… path="…"` が 1 行。内容は書かない（LG07）。
    #[test]
    fn lg01_save_failure_is_logged_with_kind_code_and_path() {
        let (mut h, w, fs, log) = logged();
        fs.put("C:/w/a.rs", "a");
        open_file(&mut h, &w, "C:/w/a.rs");
        h.char_input(&w, "SECRET-TEXT");
        fs.inject_write_error("C:/w/a.rs", Some(ErrorKind::PermissionDenied));
        h.dispatch(Command::FileSave, &w);
        wait_records(&mut h, &w, &log, 1);
        let text = log_text(&fs, &log);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "{text}");
        assert!(
            lines[0].contains(
                r#" ERROR [fileio] save_failed kind=PermissionDenied code=0x00000005 path="C:/w/a.rs""#
            ),
            "{text}"
        );
        assert!(!text.contains("SECRET"), "内容は書かない: {text}");
        assert!(h.state().tabs.active().unwrap().is_dirty(), "未保存のまま");
    }

    /// LG02：読み込みの失敗 `Locked`（`PermissionDenied`・`Io` も同じ）→ `WARN [fileio] load_failed`。
    #[test]
    fn lg02_load_failure_is_logged_as_warn() {
        let (mut h, w, fs, log) = logged();
        fs.put("C:/w/b.rs", "b");
        fs.inject_read_error("C:/w/b.rs", Some(ErrorKind::Locked));
        pick_open(&mut h, &w, "C:/w/b.rs");
        wait_records(&mut h, &w, &log, 1);
        let text = log_text(&fs, &log);
        assert!(
            text.contains(
                r#" WARN [fileio] load_failed kind=Locked code=0x00000020 path="C:/w/b.rs""#
            ),
            "{text}"
        );
        assert_eq!(text.lines().count(), 1, "{text}");
        for (i, kind) in [ErrorKind::PermissionDenied, ErrorKind::Io]
            .into_iter()
            .enumerate()
        {
            let p = format!("C:/w/c{i}.rs");
            fs.put(p.as_str(), "c");
            fs.inject_read_error(p.as_str(), Some(kind));
            pick_open(&mut h, &w, &p);
            wait_records(&mut h, &w, &log, 2 + i as u64);
        }
        let text = log_text(&fs, &log);
        assert!(
            text.contains("WARN [fileio] load_failed kind=PermissionDenied"),
            "{text}"
        );
        assert!(text.contains("WARN [fileio] load_failed kind=Io"), "{text}");
    }

    /// LG03：`InvalidEncoding`・`TooLarge`・`NotFound` の読み込みの失敗は記録しない（03 §10.1）。
    #[test]
    fn lg03_expected_load_failures_are_not_logged() {
        let (mut h, w, fs, log) = logged();
        fs.put("C:/w/bin.dat", vec![0xFF, 0xFE, 0xFD]); // UTF-8 でない
        fs.put("C:/w/big.txt", "x");
        fs.inject_read_error("C:/w/big.txt", Some(ErrorKind::TooLarge));
        for (i, path) in ["C:/w/bin.dat", "C:/w/big.txt", "C:/w/none.txt"]
            .into_iter()
            .enumerate()
        {
            pick_open(&mut h, &w, path);
            wait(&mut h, &w, |_| error_dialogs(&w) == i + 1);
        }
        assert_eq!(log.stats().records, 0);
        assert!(!log.stats().thread, "スレッドも作らない");
        assert!(fs.appended().is_empty());
    }

    /// LG05：同じ保存の失敗を 30 秒以内に 2 回 → 1 行（重複抑止）。
    #[test]
    fn lg05_the_same_save_failure_twice_is_logged_once() {
        let (mut h, w, fs, log) = logged();
        fs.put("C:/w/a.rs", "a");
        open_file(&mut h, &w, "C:/w/a.rs");
        h.char_input(&w, "x");
        fs.inject_write_error("C:/w/a.rs", Some(ErrorKind::PermissionDenied));
        h.dispatch(Command::FileSave, &w);
        wait_records(&mut h, &w, &log, 1);
        h.dispatch(Command::FileSave, &w);
        wait_records(&mut h, &w, &log, 2);
        let text = log_text(&fs, &log);
        assert_eq!(
            text.lines().filter(|l| l.contains("save_failed")).count(),
            1,
            "{text}"
        );
        assert_eq!(log.stats().suppressed, 1);
    }

    /// LG07：秘密の文字列を含むタブで LG01・LG04（退避の失敗）→ `appended` のどこにも秘密が無い。
    /// （LG06 のワーカーのパニックは `tests/panic_hook.rs`。）
    #[test]
    fn lg07_no_secret_text_reaches_the_log() {
        let (mut h, w, fs, log) = logged();
        fs.put("C:/w/a.rs", "a");
        open_file(&mut h, &w, "C:/w/a.rs");
        h.char_input(&w, "TOP-SECRET-xyz");
        // LG04：退避の失敗
        fs.fail_next(
            ulide_platform::fake::FailOp::WriteParts,
            ErrorKind::DiskFull,
        );
        h.state.recovery.skew += Duration::from_secs(5);
        h.timer(&w, TIMER_SNAPSHOT);
        wait_records(&mut h, &w, &log, 1);
        // LG01：保存の失敗
        fs.inject_write_error("C:/w/a.rs", Some(ErrorKind::PermissionDenied));
        h.dispatch(Command::FileSave, &w);
        wait_records(&mut h, &w, &log, 2);
        let text = log_text(&fs, &log);
        assert!(
            text.contains("snapshot_failed") && text.contains("save_failed"),
            "{text}"
        );
        assert!(!text.contains("SECRET") && !text.contains("xyz"), "{text}");
        assert!(
            text.lines()
                .find(|l| l.contains("snapshot_failed"))
                .is_some_and(|l| l.contains(r#"path="C:/w/a.rs""#) && !l.contains(".bin")),
            "退避の失敗のパスはタブのパス: {text}"
        );
    }

    /// LG08：クリップボードの確保の失敗（`Internal`）→ `WARN [clipboard] alloc_failed kind=Internal`。
    /// `Locked`（他のアプリが開いている）は記録しない。
    #[test]
    fn lg08_clipboard_alloc_failure_is_logged() {
        let (mut h, w, fs, log) = logged();
        with_text(&mut h, &w, "abcd", (1, 3));
        w.clipboard.set_err.set(Some(ErrorKind::Locked));
        h.dispatch(Command::EditCopy, &w);
        assert_eq!(log.stats().records, 0);
        w.clipboard.set_err.set(Some(ErrorKind::Internal));
        h.dispatch(Command::EditCopy, &w);
        let logs = log_text(&fs, &log);
        assert!(
            logs.contains(" WARN [clipboard] alloc_failed kind=Internal"),
            "{logs}"
        );
        assert!(!logs.contains("bc"), "コピーした内容は書かない: {logs}");
        // 切り取りは失敗したので内容は変わらない
        h.dispatch(Command::EditCut, &w);
        assert_eq!(text(&h), "abcd");
    }

    /// LG09：エラー無しで終了 → ログのスレッド 0、`appended` 0。
    #[test]
    fn lg09_clean_exit_creates_no_log_thread_and_writes_nothing() {
        let (mut h, w, fs, log) = logged();
        h.char_input(&w, "hello");
        h.close_requested(&w);
        assert!(!log.stats().thread);
        assert_eq!(log.stats().records, 0);
        assert!(fs.appended().is_empty());
    }

    /// LG10：正常終了でログのスレッドがあるとき、書き終えるのを待ってから戻る（`flush`）。
    #[test]
    fn lg10_close_flushes_the_log_thread() {
        let (mut h, w, fs, log) = logged();
        with_text(&mut h, &w, "abcd", (1, 3));
        w.clipboard.set_err.set(Some(ErrorKind::Internal));
        h.dispatch(Command::EditCopy, &w);
        assert!(log.stats().thread);
        h.close_requested(&w);
        h.dialog_done(
            &w,
            messages::EXIT_UNSAVED_TAG,
            DialogResult::Button(messages::BTN_DISCARD_EXIT),
        );
        // `close` が待つので、ここでは待たずに追記されている
        assert!(
            fs.appended().join("").contains("alloc_failed"),
            "{:?}",
            fs.appended()
        );
    }

    /// 監視のあふれ（単位 #10）は `WARN [watch] watch_overflow` で記録する（種類・コード・パスなし）。
    #[test]
    fn watch_overflow_is_logged() {
        let (mut h, w, _fs, slot, _) = setup_watched_source();
        let log = Arc::new(ErrLog::new(Arc::new(FakeFs::new()), || None));
        h.state.errlog = log.clone();
        watcher_event(&mut h, &w, &slot, &[], true);
        assert_eq!(log.stats().records, 1);
    }

    /// T035：`perf_fault(2)` → ワーカーでパニック（`Lane::Io`）しても IDE は続き、次のジョブも動く。
    #[test]
    fn perf_fault_2_panics_the_io_worker_and_the_app_continues() {
        let (mut h, w, fs, _log) = logged();
        assert!(h.state().workers.is_none());
        h.perf_fault(&w, 2);
        assert!(h.state().workers.as_ref().unwrap().is_started(Lane::Io));
        fs.put("C:/w/a.rs", "a");
        open_file(&mut h, &w, "C:/w/a.rs");
        assert_eq!(h.state().tabs.len(), 1);
    }

    /// T035：`perf_fault(1)` → その場で `panic!`。未知の番号は何もしない。
    #[test]
    #[should_panic(expected = "perf fault")]
    fn perf_fault_1_panics_on_the_ui_thread() {
        let (mut h, w) = setup();
        h.perf_fault(&w, 0);
        h.perf_fault(&w, 3);
        h.perf_fault(&w, 1);
    }

    // ---- VS Code 風キー割り当て（017：行の操作・コメント・スクロール・2 打鍵） ----

    fn alt_up() -> KeyEvent {
        key(0x26, false, true)
    }

    #[test]
    fn alt_up_moves_the_line_up() {
        let (mut h, w) = ready();
        h.char_input(
            &w, "a
b",
        );
        assert!(h.key_down(&w, alt_up()));
        assert_eq!(
            text(&h),
            "b
a"
        );
    }

    #[test]
    fn ctrl_bracket_indents_with_the_documents_unit() {
        let (mut h, w) = ready();
        h.char_input(
            &w, "x
    y",
        );
        assert!(h.key_down(&w, key(0xDD, true, false)));
        assert_eq!(
            text(&h),
            "x
        y"
        );
        assert!(h.key_down(&w, key(0xDB, true, false)));
        assert_eq!(
            text(&h),
            "x
    y"
        );
    }

    #[test]
    fn toggle_comment_uses_the_extension_and_ignores_untitled() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        open_text(&mut h, &w, &fs, "C:/t/a.rs", "let a;");
        h.dispatch(Command::EditToggleComment, &w);
        assert_eq!(text(&h), "// let a;");
        h.dispatch(Command::FileNew, &w);
        h.char_input(&w, "plain");
        h.dispatch(Command::EditToggleComment, &w);
        assert_eq!(text(&h), "plain");
    }

    #[test]
    fn view_scroll_line_moves_top_not_the_caret() {
        let (mut h, w) = ready();
        let big: String = (0..200)
            .map(|i| {
                format!(
                    "line{i}
"
                )
            })
            .collect();
        h.char_input(&w, &big);
        let cur = h.state().tabs.active().unwrap().editor.sel;
        let top = h.state().view.top_line();
        assert!(top > 0);
        h.dispatch(Command::ViewScrollLine(-1), &w);
        assert_eq!(h.state().view.top_line(), top - 1);
        h.dispatch(Command::ViewScrollLine(1), &w);
        assert_eq!(h.state().view.top_line(), top);
        assert_eq!(h.state().tabs.active().unwrap().editor.sel, cur);
    }

    #[test]
    fn unassigned_chord_shows_a_timed_notice() {
        let (mut h, w) = ready();
        assert!(h.key_down(&w, key(0x4B, true, false)));
        assert!(h.key_down(&w, key(0x58, false, false)));
        assert!(
            h.state()
                .shell
                .notice_text()
                .is_some_and(|t| t.contains("割り当てられていません"))
        );
        assert!(w.timers.borrow().iter().any(|(id, _)| *id == NOTICE_TIMER));
    }

    // ---- 単位 #17：行へ移動（Ctrl+G）・閉じたタブを開き直す（Ctrl+Shift+T） ----

    fn lines_text(n: usize) -> String {
        (0..n).map(|i| format!("line{i}\n")).collect()
    }

    fn head_line(h: &AppHandler) -> usize {
        let e = &h.state().tabs.active().unwrap().editor;
        e.buffer.line_of(e.sel.head)
    }

    fn type_text(h: &mut AppHandler, w: &FakeWindow, s: &str) {
        h.char_input(w, s);
    }

    #[test]
    fn goto_line_is_absent_at_startup_and_opens_on_ctrl_g() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        assert!(h.state.goto.is_none());
        fs.put("C:/t/g.txt", lines_text(100).into_bytes());
        open_file(&mut h, &w, "C:/t/g.txt");
        assert!(h.key_down(&w, key(0x47, true, false)));
        assert!(h.state.goto.is_some());
        // Esc で閉じて捨てる
        assert!(h.key_down(&w, key(0x1B, false, false)));
        assert!(h.state.goto.is_none());
    }

    #[test]
    fn goto_line_enter_moves_the_caret_and_scrolls_it_into_view() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/g.txt", lines_text(300).into_bytes());
        open_file(&mut h, &w, "C:/t/g.txt");
        h.key_down(&w, key(0x47, true, false));
        type_text(&mut h, &w, "250");
        assert!(h.key_down(&w, key(0x0D, false, false)));
        assert!(h.state.goto.is_none());
        assert_eq!(head_line(&h), 249);
        assert_eq!(h.state().shell.focus(), Area::Editor);
        let top = h.state.view.top_line();
        assert!(top <= 249 && 249 < top + 100 && top > 0, "top {top}");
        // 行:列、行数を超えた値は最終行へ
        h.key_down(&w, key(0x47, true, false));
        type_text(&mut h, &w, "3:4");
        h.key_down(&w, key(0x0D, false, false));
        let e = &h.state().tabs.active().unwrap().editor;
        assert_eq!(
            (
                e.buffer.line_of(e.sel.head),
                e.sel.head - e.buffer.line_start(2)
            ),
            (2, 3)
        );
        h.key_down(&w, key(0x47, true, false));
        type_text(&mut h, &w, "99999");
        h.key_down(&w, key(0x0D, false, false));
        assert_eq!(head_line(&h), 300); // 末尾の空行（行数は改行の後ろも 1 行）
    }

    #[test]
    fn goto_line_invalid_input_stays_open_with_an_error() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/g.txt", lines_text(10).into_bytes());
        open_file(&mut h, &w, "C:/t/g.txt");
        h.key_down(&w, key(0x47, true, false));
        type_text(&mut h, &w, "0");
        h.key_down(&w, key(0x0D, false, false));
        assert!(h.state.goto.as_ref().unwrap().has_error());
        let r = paint_full(&mut h, &w);
        assert!(r.ops.iter().any(|o| matches!(o,
            DrawOp::DrawText { s, .. } if s.starts_with("1〜"))));
        // 外のクリックで閉じる
        h.mouse(&w, mouse_at(MouseKind::Down, 5.0, 580.0, 0));
        assert!(h.state.goto.is_none());
    }

    fn open_n(h: &mut AppHandler, w: &FakeWindow, fs: &FakeFs, n: usize) -> Vec<String> {
        let mut paths = Vec::new();
        for i in 0..n {
            let p = format!("C:/t/f{i}.txt");
            fs.put(&p, lines_text(50).into_bytes());
            open_file(h, w, &p);
            paths.push(p);
        }
        paths
    }

    fn close_active(h: &mut AppHandler, w: &FakeWindow) {
        let id = h.state().tabs.active_id().unwrap();
        h.close_tab(id, w);
    }

    #[test]
    fn closed_tabs_are_empty_at_startup_and_untitled_is_never_recorded() {
        let (mut h, w) = ready();
        assert!(h.state.closed_tabs.is_empty());
        assert_eq!(h.state.closed_tabs.capacity(), 0);
        close_active(&mut h, &w);
        assert!(h.state.closed_tabs.is_empty());
    }

    #[test]
    fn closed_tabs_keep_the_latest_20_and_reopen_in_lifo_order() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        let paths = open_n(&mut h, &w, &fs, 22);
        let mut order = Vec::new();
        for _ in 0..22 {
            order.push(h.state().tabs.active().unwrap().path.clone().unwrap());
            close_active(&mut h, &w);
        }
        assert_eq!(h.state.closed_tabs.len(), CLOSED_TABS_MAX);
        assert_eq!(paths.len(), 22);
        // 最初に閉じた 2 つは捨てられ、残りは閉じた順（末尾が最新）
        let kept: Vec<PathBuf> = h.state.closed_tabs.iter().map(|c| c.path.clone()).collect();
        assert_eq!(kept, order[2..]);
        // 最後に閉じたものから開き直す（閉じた順は f21 → f0 の逆：f0 が最後）
        let last = h.state.closed_tabs.last().unwrap().path.clone();
        h.dispatch(Command::TabReopenClosed, &w);
        wait(&mut h, &w, |h| {
            h.state()
                .tabs
                .active()
                .is_some_and(|t| t.path.as_deref() == Some(last.as_path()))
        });
        assert_eq!(h.state.closed_tabs.len(), CLOSED_TABS_MAX - 1);
        assert_eq!(h.state().shell.focus(), Area::Editor);
    }

    #[test]
    fn reopen_skips_open_and_missing_files() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        let paths = open_n(&mut h, &w, &fs, 3);
        for _ in 0..3 {
            close_active(&mut h, &w);
        }
        // 閉じた順：f2, f1, f0。末尾は f0。f0 は既に開き直してある・f1 は消えた状況にする
        assert!(h.key_down(&w, key(0x4F, true, false)));
        let tag = last_dialog_tag(&w);
        h.dialog_done(&w, tag, DialogResult::Picked(PathBuf::from(&paths[0])));
        wait(&mut h, &w, |h| {
            h.state().tabs.len() == 1 && h.state().tabs.active().is_some_and(|t| t.path.is_some())
        });
        fs.remove(Path::new(&paths[1]));
        h.dispatch(Command::TabReopenClosed, &w);
        wait(&mut h, &w, |h| {
            h.state()
                .tabs
                .active()
                .is_some_and(|t| t.path.as_deref() == Some(Path::new(&paths[2])))
        });
        assert!(h.state.closed_tabs.is_empty());
        // 履歴が空なら何もしない
        let n = h.state().tabs.len();
        h.dispatch(Command::TabReopenClosed, &w);
        assert_eq!(h.state().tabs.len(), n);
    }

    #[test]
    fn reopen_restores_the_caret_and_scroll_position() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        fs.put("C:/t/r.txt", lines_text(300).into_bytes());
        open_file(&mut h, &w, "C:/t/r.txt");
        h.key_down(&w, key(0x47, true, false));
        type_text(&mut h, &w, "200");
        h.key_down(&w, key(0x0D, false, false));
        let (head, top) = (
            h.state().tabs.active().unwrap().editor.sel.head,
            h.state.view.top_line(),
        );
        assert!(top > 0);
        fs.put("C:/t/other.txt", "x");
        open_file(&mut h, &w, "C:/t/other.txt");
        let id = h
            .state()
            .tabs
            .find_by_path(Path::new("C:/t/r.txt"), &*h.state.paths);
        // 非アクティブなタブを閉じる（保存済みの表示位置を使う）
        h.close_tab(id.unwrap(), &w);
        assert_eq!(h.state.closed_tabs.last().unwrap().sel_head, head);
        h.dispatch(Command::TabReopenClosed, &w);
        wait(&mut h, &w, |h| {
            h.state()
                .tabs
                .active()
                .is_some_and(|t| t.path.as_deref() == Some(Path::new("C:/t/r.txt")))
        });
        assert_eq!(h.state().tabs.active().unwrap().editor.sel.head, head);
        assert_eq!(h.state.view.top_line(), top);
        assert!(h.state.pending_restore.is_none());
    }

    #[test]
    fn failed_reopen_drops_the_pending_restore() {
        let (mut h, w, fs) = setup_fs();
        h.resized(&w, size());
        let paths = open_n(&mut h, &w, &fs, 1);
        close_active(&mut h, &w);
        h.dispatch(Command::TabReopenClosed, &w);
        // 読み込みが終わる前に消えたことにする（結果はエラー）
        fs.remove(Path::new(&paths[0]));
        for _ in 0..200 {
            h.notified(&w);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(h.state.pending_restore.is_none());
    }
}
