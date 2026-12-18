//! Git の状態表示（単位 #21、data-model §4・contracts/ui-app.md §4）の純アプリ層状態機械。
//!
//! Win32・UI 描画・ワーカー起動には直接触れず、世代番号（`repo_gen`）・状態版（`status_rev`）・
//! キャンセルフラグ・重複排除（`in_flight_status` / `pending_status`）・200 ms デバウンス管理・
//! タブ別のガター行差分キャッシュ（`TabDiffEntry`）と編集追従（`shift_hunks`）・変更箇所移動
//! （`jump_target`）・観測用 `GitProbe` の組み立てを担う。
//!
//! 軽さの約束（原則 I・III・V）：
//! - 起動時（`GitFlow::new`）はヒープ確保 0・外部呼び出し 0。
//! - 非 Git・未導入・無効ワークスペースでは自動更新・デバウンスタイマーを起動しない。
//! - クリーン・未追跡・無視・初期コミット前・無題・ワークスペース外・10 MB 超のファイルでは
//!   `GitDiff` を要求しない。
//! - ワークスペース切替・無効化・終了時は進行中の処理をキャンセルし、保持メモリを即座に解放する。

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ulide_core::buffer::Buffer;
use ulide_core::fileio::Loaded;
use ulide_core::git::{
    BlameLine, BranchItem, ChangeEntry, ChangeKind, ChangeSection, CommitOid, ConflictBlock,
    DiffHunk, DiffLineKind, DiffScope, FileLogEntry, FileStatus, HunkKind, RepoOperation,
    RepoStatus, StashEntry, UnifiedDiff, conflict_at_line, format_blame, format_file_history,
    format_status_bar, jump_conflict as core_jump_conflict, jump_target,
    line_might_be_conflict_marker, scan_conflicts, shift_hunks, validate_branch_name,
    validate_commit_message, validate_stash_message, validate_stash_ref,
};
use ulide_core::tabs::{DiffTabData, Tab, TabId};
use ulide_core::workspace::escape_display;
use ulide_platform::fs::Paths;
use ulide_platform::git::GitError;
use ulide_platform::ui::{GitProbe, TimerId};
use ulide_ui::StatusGit;
use ulide_ui::messages::{
    GIT_ERR_AUTH_FAILED, GIT_ERR_BRANCH_EXISTS, GIT_ERR_CHECKOUT_CONFLICT, GIT_ERR_DIVERGED,
    GIT_ERR_GENERIC, GIT_ERR_IDENTITY, GIT_ERR_INDEX_LOCKED, GIT_ERR_NETWORK, GIT_ERR_NO_REMOTE,
    GIT_ERR_NO_UPSTREAM, GIT_ERR_NON_FAST_FORWARD, GIT_ERR_NOTHING_TO_STASH,
    GIT_ERR_STASH_CONFLICT, GIT_ERR_TIMEOUT, I401_TEXT, I403_TEXT, I404_TEXT, I405_TEXT, I407_TEXT,
    I410_TEXT, I412_TEXT, I413_TEXT, I414_TEXT, I415_TEXT, I416_TEXT, I420_TEXT, I421_TEXT,
    I422_TEXT, I427_TEXT, I428_TEXT, I433_TEXT, I434_TEXT, I435_TEXT, NOTICE_I401, NOTICE_I403,
    NOTICE_I404, NOTICE_I405, NOTICE_I407, NOTICE_I410, NOTICE_I412, NOTICE_I413, NOTICE_I414,
    NOTICE_I415, NOTICE_I416, NOTICE_I420, NOTICE_I421, NOTICE_I422, NOTICE_I427, NOTICE_I428,
    NOTICE_I433, NOTICE_I434, NOTICE_I435,
};

use crate::workers::{GitOpErrorKind, GitStatusOutcome, GitWriteOp, Job};

/// Git 状態自動更新のデバウンス用ワンショットタイマー ID。
/// 既存 ID：1=オートスクロール、2=通知、3=構文解析、4=退避スナップショット、5=検索、6=ターミナル描画。
pub const TIMER_GIT_REFRESH: TimerId = 7;

/// 保存・ツリー操作・監視通知からの自動更新デバウンス遅延（ms）。
pub const GIT_DEBOUNCE_MS: u32 = 200;

/// ガター行差分（`git diff HEAD`）をスキップするファイルサイズ上限（10 MB）。
pub const MAX_DIFF_FILE_BYTES: usize = 10 * 1024 * 1024;

/// Git ジョブの依頼番号の始まり（既存：`External` 1<<59、`TreeOp` 1<<60、`Workspace` 1<<61、`Find` 1<<62）。
const GIT_REQ_BASE: u64 = 1 << 58;

/// 現在のワークスペースにおける Git 利用可否の直近状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GitAvailability {
    #[default]
    Idle,
    Active,
    NotARepo,
    NotInstalled,
    Disabled,
}

/// タブ単位のガター行差分キャッシュ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabDiffEntry {
    /// この差分を計算した時点の `GitFlow::status_rev`。
    pub(crate) status_gen: u64,
    /// この差分を計算した時点の文書保存版（`doc_rev`）。
    pub(crate) doc_rev: u64,
    /// ワークスペース相対パス（`Ready` 更新時にクリーン化したタブを即座に破棄するため保持）。
    pub(crate) ws_rel: Option<String>,
    /// 0 始まり行番号の昇順ハンク列。
    pub(crate) hunks: Vec<DiffHunk>,
}

/// `Lane::Git` へ渡す `Job::GitStatus` の発行パラメータ。
#[derive(Debug)]
pub(crate) struct GitStatusReq {
    pub(crate) req: u64,
    pub(crate) repo_gen: u64,
    pub(crate) ws_root: PathBuf,
    pub(crate) manual: bool,
    pub(crate) known_repo: Option<(PathBuf, PathBuf, String)>,
    pub(crate) cancel: Arc<AtomicBool>,
}

impl GitStatusReq {
    /// ワーカーへ投入する `Job::GitStatus` へ変換する。
    pub(crate) fn into_job(self) -> Job {
        Job::GitStatus {
            req: self.req,
            repo_gen: self.repo_gen,
            ws_root: self.ws_root,
            manual: self.manual,
            known_repo: self.known_repo,
            cancel: self.cancel,
        }
    }
}

/// `Lane::Git` へ渡す `Job::GitDiff` の発行パラメータ。
#[derive(Debug)]
pub(crate) struct GitDiffReq {
    pub(crate) req: u64,
    pub(crate) repo_gen: u64,
    pub(crate) tab: TabId,
    pub(crate) doc_rev: u64,
    pub(crate) repo_root: PathBuf,
    pub(crate) repo_rel: String,
    pub(crate) cancel: Arc<AtomicBool>,
}

impl GitDiffReq {
    /// ワーカーへ投入する `Job::GitDiff` へ変換する。
    pub(crate) fn into_job(self) -> Job {
        Job::GitDiff {
            req: self.req,
            repo_gen: self.repo_gen,
            tab: self.tab.0,
            doc_rev: self.doc_rev,
            repo_root: self.repo_root,
            repo_rel: self.repo_rel,
            cancel: self.cancel,
        }
    }
}

/// 更新要求（手動／自動／デバウンス発火）に対するアクション。
#[derive(Debug)]
pub(crate) enum RefreshAction {
    /// 何もしない（無効・未選択・非 Git／未導入の自動イベント等）。
    None,
    /// 既に状態取得が実行中のため保留フラグへ畳み込んだ。
    Coalesced,
    /// `Lane::Git` へ状態取得ジョブを発行する。
    Dispatch(GitStatusReq),
    /// ステータスバーへ 5 秒情報通知を出す（無効時の手動更新 `I-403`）。
    Notice(&'static str, &'static str),
}

/// `Notify::GitStatus` を適用した結果。controller が画面反映・監視更新・再実行を行う。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GitStatusUpdate {
    /// 世代不一致（古いワークスペース・キャンセル済みの応答）のため無視。
    Ignored,
    /// 現在世代の応答を反映した。
    Updated {
        /// ファイルツリーの再描画が必要か。
        repaint_tree: bool,
        /// クリーン化・非リポジトリ化等で既存ハンクを破棄したためエディタの再描画が必要か。
        repaint_editor: bool,
        /// ステータスバーへ設定する Git 表示（失敗・タイムアウト時は前回値を維持）。
        status_git: StatusGit,
        /// アクティブタブのガター差分確認（`plan_diff`）が必要か。
        need_diff: bool,
        /// ワークスペース外にある `git_dir`（サブフォルダ・worktree 用の補助監視先）。
        git_dir_external: Option<PathBuf>,
        /// 手動更新時に表示する情報通知（`I-401` / `I-404`）。自動取得時は常に `None`。
        notice: Option<(&'static str, &'static str)>,
        /// 実行中に畳み込まれた後続更新を即座に再発行すべきか。
        retrigger: bool,
        /// 再発行時の `manual` フラグ。
        retrigger_manual: bool,
    },
}

/// 複数行挿入（ペースト等）時にコンフリクト未検出タブで O(1) 早期スキップを適用する最大増加行数。
const CONFLICT_FAST_SKIP_MAX_DELTA: usize = 16;

/// ユニファイド差分要求（`Ctrl+Shift+D`）の判定結果（単位 #22）。
#[derive(Debug)]
pub(crate) enum UnifiedPlan {
    /// `Lane::Git` へ投入する `Job::GitDiffUnified`。
    Dispatch(Job),
    /// ステータスバーへ 5 秒情報通知を出す `(notice_id, text)`。
    Notice(&'static str, &'static str),
}

/// `Notify::GitDiffUnified` を適用した結果（単位 #22・#23）。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UnifiedOutcome {
    /// 仮想差分タブを開く（または同一元ファイル・同一比較種別の既存差分タブを更新する）。
    OpenDiff {
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        text: String,
        line_kinds: Vec<DiffLineKind>,
        hunk_lines: Vec<usize>,
        truncated: bool,
        warn_unsaved: bool,
    },
    /// 差分タブを開かずステータスバーへ 5 秒情報通知を出す `(notice_id, text)`。
    Notice(&'static str, &'static str),
}

/// 書き込み系 Git 操作（ステージ・アンステージ・コミット・ブランチ切替／作成）の判定結果（単位 #23）。
#[derive(Debug)]
pub(crate) enum WritePlan {
    /// `Lane::Git` へ投入する `Job::GitWrite`。
    Dispatch(Job),
    /// ステータスバーへ 5 秒情報通知を出す `(notice_id, text)`。
    Notice(&'static str, &'static str),
}

/// ローカルブランチ一覧取得の判定結果（単位 #23）。
#[derive(Debug)]
pub(crate) enum BranchesPlan {
    /// `Lane::Git` へ投入する `Job::GitListBranches`。
    Dispatch(Job),
    /// ステータスバーへ 5 秒情報通知を出す `(notice_id, text)`。
    Notice(&'static str, &'static str),
}

/// Stash 一覧取得の判定結果（単位 #24）。
#[derive(Debug)]
pub(crate) enum StashesPlan {
    /// `Lane::Git` へ投入する `Job::GitListStashes`。
    Dispatch(Job),
    /// ステータスバーへ 5 秒情報通知を出す `(notice_id, text)`。
    Notice(&'static str, &'static str),
}

/// リモート同期操作の種別（単位 #24）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteSyncKind {
    Fetch,
    Pull,
    Push,
}

/// Stash 書き込み操作の種別（単位 #24）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StashOpKind {
    Push,
    Apply,
    Pop,
    Drop,
}

/// `Notify::GitFileHistory` を適用した結果（単位 #24）。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HistoryOutcome {
    OpenHistory {
        source_path: PathBuf,
        repo_rel: String,
        text: String,
        line_oids: Vec<CommitOid>,
        truncated: bool,
    },
    Notice(&'static str, &'static str),
}

/// `Notify::GitBlame` を適用した結果（単位 #24）。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BlameOutcome {
    OpenBlame {
        source_path: PathBuf,
        repo_rel: String,
        text: String,
        line_oids: Vec<CommitOid>,
        target_line: usize,
        truncated: bool,
    },
    Notice(&'static str, &'static str),
}

/// `Notify::GitWriteDone` を適用した結果（単位 #23・#24）。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WriteOutcome {
    StageOk,
    CommitOk,
    BranchSwitched { name: String, created: bool },
    RemoteOk(RemoteSyncKind),
    StashOk(StashOpKind),
    Failed { op: GitWriteOp, err: GitOpErrorKind },
}

/// `GitOpErrorKind` を定型エラー原因文（`messages::GIT_ERR_*`）へ写像する（単位 #23・#24）。
pub(crate) fn error_cause_text(err: GitOpErrorKind) -> &'static str {
    match err {
        GitOpErrorKind::IdentityMissing => GIT_ERR_IDENTITY,
        GitOpErrorKind::CheckoutConflict => GIT_ERR_CHECKOUT_CONFLICT,
        GitOpErrorKind::BranchAlreadyExists => GIT_ERR_BRANCH_EXISTS,
        GitOpErrorKind::IndexLocked => GIT_ERR_INDEX_LOCKED,
        GitOpErrorKind::NoUpstream => GIT_ERR_NO_UPSTREAM,
        GitOpErrorKind::NoRemote => GIT_ERR_NO_REMOTE,
        GitOpErrorKind::Diverged => GIT_ERR_DIVERGED,
        GitOpErrorKind::NonFastForward => GIT_ERR_NON_FAST_FORWARD,
        GitOpErrorKind::AuthFailed => GIT_ERR_AUTH_FAILED,
        GitOpErrorKind::NetworkError => GIT_ERR_NETWORK,
        GitOpErrorKind::NothingToStash => GIT_ERR_NOTHING_TO_STASH,
        GitOpErrorKind::StashConflict => GIT_ERR_STASH_CONFLICT,
        GitOpErrorKind::TimedOut => GIT_ERR_TIMEOUT,
        GitOpErrorKind::Cancelled | GitOpErrorKind::Other => GIT_ERR_GENERIC,
    }
}

/// 変更破棄確認ダイアログ（C-011）へ渡す対象情報（単位 #22・#23）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiscardTarget {
    pub(crate) tab_id: TabId,
    pub(crate) path: PathBuf,
    pub(crate) repo_rel: String,
    pub(crate) file_name: String,
    pub(crate) dirty: bool,
    /// `true`: パネル「変更」セクションからの作業ツリー破棄（`checkout --`、ステージ済み保持）。
    /// `false`: ［Git(G)］メニューからの HEAD 基準破棄（`checkout HEAD --`）。
    pub(crate) worktree_only: bool,
}

/// 変更破棄コマンドの判定結果（単位 #22）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DiscardPlan {
    /// 確認ダイアログ（C-011）を表示する。
    Confirm(DiscardTarget),
    /// 確認ダイアログを出さずステータスバーへ 5 秒情報通知を出す `(notice_id, text)`。
    Notice(&'static str, &'static str),
    /// 既に変更破棄が実行中のため多重実行を抑止する。
    Busy,
}

/// `Notify::GitDiscard` を適用した結果（単位 #22）。
#[derive(Debug)]
pub(crate) enum DiscardOutcome {
    /// HEAD への復元と再読み込みが完了した。
    Succeeded {
        tab_id: TabId,
        path: PathBuf,
        file_name: String,
        loaded: Box<Loaded>,
    },
    /// 変更破棄または再読み込みに失敗した（E-403 を表示）。
    Failed { file_name: String },
}

#[derive(Debug)]
struct InFlightDiffMeta {
    tab: TabId,
    doc_rev: u64,
    status_gen: u64,
    ws_rel: String,
}

#[derive(Debug)]
struct InFlightUnified {
    req_id: u64,
    repo_gen: u64,
    cancel: Arc<AtomicBool>,
}

/// タブ単位のマージコンフリクトキャッシュ（空 `blocks` はヒープ確保 0 B：INC-20261203-003）。
#[derive(Clone, Debug, PartialEq, Eq)]
struct ConflictEntry {
    rev: u64,
    blocks: Vec<ConflictBlock>,
}

#[derive(Debug)]
struct InFlightDiscard {
    req_id: u64,
    repo_gen: u64,
    tab_id: TabId,
    file_name: String,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
struct InFlightWrite {
    req_id: u64,
    repo_gen: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
struct InFlightBranches {
    req_id: u64,
    repo_gen: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
struct InFlightStashes {
    req_id: u64,
    repo_gen: u64,
    cancel: Arc<AtomicBool>,
}

/// アプリ層の Git 状態機械。UI スレッド専有。
pub(crate) struct GitFlow {
    seq: u64,
    repo_gen: u64,
    status_rev: u64,
    ws_root: Option<PathBuf>,
    status: Option<RepoStatus>,
    last_state: GitAvailability,
    in_flight_status: bool,
    pending_status: bool,
    pending_manual: bool,
    pending_force_reprobe: bool,
    in_flight_diff: Option<(TabId, u64)>,
    in_flight_meta: VecDeque<InFlightDiffMeta>,
    in_flight_unified: Option<InFlightUnified>,
    pending_discard: Option<DiscardTarget>,
    in_flight_discard: Option<InFlightDiscard>,
    in_flight_write: Option<InFlightWrite>,
    remote_busy: bool,
    in_flight_branches: Option<InFlightBranches>,
    in_flight_stashes: Option<InFlightStashes>,
    pending_stash_drop: Option<(String, String)>,
    cancel: Arc<AtomicBool>,
    debounce_armed: bool,
    pending_dot_git: bool,
    /// タブごとのハンクキャッシュ（開いているタブは少数なので線形探索。HashMap の単相化を避ける）。
    tab_hunks: Vec<(TabId, TabDiffEntry)>,
    /// タブごとのマージコンフリクトキャッシュ（開いているタブは少数なので線形探索）。
    conflicts_by_tab: Vec<(TabId, ConflictEntry)>,
    refreshes: u64,
    diff_runs: u64,
    runner_calls: u64,
    discard_completed_count: u64,
    commits_completed: u64,
    stage_ops_completed: u64,
    branch_switches_completed: u64,
    remote_ops_completed: u64,
    stash_ops_completed: u64,
    history_opens_completed: u64,
    #[cfg(test)]
    conflict_scans: u64,
}

impl Default for GitFlow {
    fn default() -> Self {
        Self::new()
    }
}

impl GitFlow {
    /// 初期状態（ワークスペース未選択・ヒープ確保なし・呼び出し 0 回）。
    pub(crate) fn new() -> Self {
        Self {
            seq: 0,
            repo_gen: 0,
            status_rev: 0,
            ws_root: None,
            status: None,
            last_state: GitAvailability::Idle,
            in_flight_status: false,
            pending_status: false,
            pending_manual: false,
            pending_force_reprobe: false,
            in_flight_diff: None,
            in_flight_meta: VecDeque::new(),
            in_flight_unified: None,
            pending_discard: None,
            in_flight_discard: None,
            in_flight_write: None,
            remote_busy: false,
            in_flight_branches: None,
            in_flight_stashes: None,
            pending_stash_drop: None,
            cancel: Arc::new(AtomicBool::new(false)),
            debounce_armed: false,
            pending_dot_git: false,
            tab_hunks: Vec::new(),
            conflicts_by_tab: Vec::new(),
            refreshes: 0,
            diff_runs: 0,
            runner_calls: 0,
            discard_completed_count: 0,
            commits_completed: 0,
            stage_ops_completed: 0,
            branch_switches_completed: 0,
            remote_ops_completed: 0,
            stash_ops_completed: 0,
            history_opens_completed: 0,
            #[cfg(test)]
            conflict_scans: 0,
        }
    }

    fn next_req(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        GIT_REQ_BASE + self.seq
    }

    /// 現在のリポジトリ状態スナップショット。
    pub(crate) fn status(&self) -> Option<&RepoStatus> {
        self.status.as_ref()
    }

    /// 現在の利用可否状態。
    pub(crate) fn availability(&self) -> GitAvailability {
        self.last_state
    }

    /// 現在の変更一覧スライス（状態未取得時は空）。
    pub(crate) fn changes(&self) -> &[ChangeEntry] {
        self.status.as_ref().map_or(&[], |st| st.changes.as_slice())
    }

    /// パネル見出し用の現在ブランチ表記（例：`main` / `a1b2c3d (detached)` / `""`）。
    pub(crate) fn branch_label(&self) -> String {
        let Some(st) = &self.status else {
            return String::new();
        };
        let mut out = escape_display(&st.branch.name).into_owned();
        if st.branch.detached {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str("(detached)");
        }
        out
    }

    /// ステージ済み変更の件数。
    #[cfg(test)]
    pub(crate) fn staged_count(&self) -> usize {
        self.status.as_ref().map_or(0, RepoStatus::staged_count)
    }

    /// 未ステージ変更の件数。
    #[cfg(test)]
    pub(crate) fn unstaged_count(&self) -> usize {
        self.status.as_ref().map_or(0, RepoStatus::unstaged_count)
    }

    /// 未解決マージコンフリクトの件数。
    #[cfg(test)]
    pub(crate) fn conflict_count(&self) -> usize {
        self.status.as_ref().map_or(0, RepoStatus::conflict_count)
    }

    /// 書き込み系 Git 操作または変更破棄が現在実行中か（多重実行排他用）。
    pub(crate) fn is_write_busy(&self) -> bool {
        self.in_flight_write.is_some() || self.in_flight_discard.is_some()
    }

    /// リモート同期操作（Fetch / Pull / Push）が現在実行中か（単位 #24）。
    #[cfg(test)]
    pub(crate) fn is_remote_busy(&self) -> bool {
        self.remote_busy
    }

    /// 追跡済みの変更が 1 件以上あり、Stash へ保存できるか（`git stash push` の追跡ファイル対象仕様に一致）。
    pub(crate) fn can_save_stash(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|st| st.changes.iter().any(|c| c.kind != ChangeKind::Untracked))
    }

    /// リモート同期完了累計回数。
    #[cfg(test)]
    pub(crate) fn remote_ops_completed(&self) -> u64 {
        self.remote_ops_completed
    }

    /// Stash 操作完了累計回数。
    #[cfg(test)]
    pub(crate) fn stash_ops_completed(&self) -> u64 {
        self.stash_ops_completed
    }

    /// 履歴・Blame・コミット差分表示の完了累計回数。
    #[cfg(test)]
    pub(crate) fn history_opens_completed(&self) -> u64 {
        self.history_opens_completed
    }

    /// コミット完了累計回数。
    #[cfg(test)]
    pub(crate) fn commits_completed(&self) -> u64 {
        self.commits_completed
    }

    /// ステージ／アンステージ操作完了累計回数。
    #[cfg(test)]
    pub(crate) fn stage_ops_completed(&self) -> u64 {
        self.stage_ops_completed
    }

    /// ブランチ切替／作成完了累計回数。
    #[cfg(test)]
    pub(crate) fn branch_switches_completed(&self) -> u64 {
        self.branch_switches_completed
    }

    /// 現在のワークスペース世代番号。
    #[cfg(test)]
    pub(crate) fn repo_gen(&self) -> u64 {
        self.repo_gen
    }

    /// 現在の状態スナップショット版番号。
    #[cfg(test)]
    pub(crate) fn status_rev(&self) -> u64 {
        self.status_rev
    }

    /// 現在のワークスペースルート。
    #[cfg(test)]
    pub(crate) fn ws_root(&self) -> Option<&Path> {
        self.ws_root.as_deref()
    }

    /// 指定タブのキャッシュ済みガター差分ハンク列。無ければ空スライス。
    pub(crate) fn hunks_for(&self, tab: TabId) -> &[DiffHunk] {
        self.tab_hunks
            .iter()
            .find(|(t, _)| *t == tab)
            .map_or(&[], |(_, entry)| entry.hunks.as_slice())
    }

    /// 現在の `RepoStatus` からステータスバー向け `StatusGit` を生成する。
    pub(crate) fn status_git(&self) -> StatusGit {
        match &self.status {
            Some(st) => StatusGit {
                text: format_status_bar(&st.branch, st.dirty_count),
                has_conflict: st.has_conflict(),
            },
            None => StatusGit::default(),
        }
    }

    /// `git_dir` が `ws_root` の外にある場合のみ `Some(&status.git_dir)` を返す（サブフォルダ／worktree の補助監視用）。
    pub(crate) fn external_git_dir(&self, paths: &dyn Paths) -> Option<&Path> {
        let st = self.status.as_ref()?;
        let ws = self.ws_root.as_deref()?;
        if rel_under(&st.git_dir, ws, paths).is_some() {
            None
        } else {
            Some(st.git_dir.as_path())
        }
    }

    /// デバウンスタイマーが予約中か。
    #[cfg(test)]
    pub(crate) fn is_debounce_armed(&self) -> bool {
        self.debounce_armed
    }

    /// 保存・ツリー操作・監視通知を受けて 200 ms デバウンスタイマーを設定すべきか判定し、状態を更新する。
    /// `dot_git_event == true` は `.git` 主要状態パスの変化（非 Git フォルダでの `git init` 検知用）。
    pub(crate) fn should_arm_debounce(&mut self, enabled: bool, dot_git_event: bool) -> bool {
        if !enabled || self.ws_root.is_none() {
            return false;
        }
        if matches!(self.last_state, GitAvailability::NotInstalled) {
            return false;
        }
        if matches!(self.last_state, GitAvailability::NotARepo) && !dot_git_event {
            return false;
        }
        self.debounce_armed = true;
        self.pending_dot_git |= dot_git_event;
        true
    }

    /// デバウンス予約を解除し、解除前に予約中だったか（`kill_timer` が必要か）を返す。
    pub(crate) fn disarm_debounce(&mut self) -> bool {
        self.pending_dot_git = false;
        std::mem::replace(&mut self.debounce_armed, false)
    }

    /// `TIMER_GIT_REFRESH` 発火時の処理。予約中だった場合のみ更新を要求する。
    pub(crate) fn on_debounce_timer(&mut self, enabled: bool) -> RefreshAction {
        if !self.debounce_armed {
            return RefreshAction::None;
        }
        self.debounce_armed = false;
        let dot_git = std::mem::take(&mut self.pending_dot_git);
        self.request_refresh_inner(false, dot_git, enabled)
    }

    /// ワークスペースの切り替え・閉鎖・設定無効化時に状態を全リセットし、必要なら初回状態取得要求を返す。
    pub(crate) fn reset_workspace(
        &mut self,
        ws_root: Option<PathBuf>,
        enabled: bool,
    ) -> Option<GitStatusReq> {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.cancel_unit22_ops();
        self.repo_gen = self.repo_gen.wrapping_add(1);
        self.status = None;
        self.tab_hunks = Vec::new();
        self.conflicts_by_tab = Vec::new();
        self.in_flight_status = false;
        self.pending_status = false;
        self.pending_manual = false;
        self.pending_force_reprobe = false;
        self.in_flight_diff = None;
        self.in_flight_meta = VecDeque::new();
        self.debounce_armed = false;
        self.pending_dot_git = false;
        self.ws_root = ws_root;

        if !enabled {
            self.last_state = GitAvailability::Disabled;
            return None;
        }
        let Some(root) = self.ws_root.clone() else {
            self.last_state = GitAvailability::Idle;
            return None;
        };

        self.last_state = GitAvailability::Idle;
        self.in_flight_status = true;
        Some(GitStatusReq {
            req: self.next_req(),
            repo_gen: self.repo_gen,
            ws_root: root,
            manual: false,
            known_repo: None,
            cancel: self.cancel.clone(),
        })
    }

    /// 状態の更新（手動または自動）を要求する。
    pub(crate) fn request_refresh(&mut self, manual: bool, enabled: bool) -> RefreshAction {
        self.request_refresh_inner(manual, false, enabled)
    }

    fn request_refresh_inner(
        &mut self,
        manual: bool,
        force_reprobe: bool,
        enabled: bool,
    ) -> RefreshAction {
        if !enabled {
            return if manual {
                RefreshAction::Notice(NOTICE_I403, I403_TEXT)
            } else {
                RefreshAction::None
            };
        }
        let Some(ws_root) = self.ws_root.clone() else {
            return RefreshAction::None;
        };
        if !manual
            && !force_reprobe
            && matches!(
                self.last_state,
                GitAvailability::NotARepo | GitAvailability::NotInstalled
            )
        {
            return RefreshAction::None;
        }
        if self.in_flight_status {
            self.pending_status = true;
            self.pending_manual |= manual;
            self.pending_force_reprobe |= force_reprobe;
            return RefreshAction::Coalesced;
        }
        let known_repo = if manual || force_reprobe {
            None
        } else {
            self.status.as_ref().map(|st| {
                (
                    st.repo_root.clone(),
                    st.git_dir.clone(),
                    st.ws_prefix.clone(),
                )
            })
        };
        self.in_flight_status = true;
        self.debounce_armed = false;
        self.pending_dot_git = false;
        RefreshAction::Dispatch(GitStatusReq {
            req: self.next_req(),
            repo_gen: self.repo_gen,
            ws_root,
            manual,
            known_repo,
            cancel: self.cancel.clone(),
        })
    }

    /// `Notify::GitStatus` の結果を状態へ反映する。
    pub(crate) fn on_status_done(
        &mut self,
        repo_gen: u64,
        manual: bool,
        outcome: GitStatusOutcome,
        runner_calls: u64,
        paths: &dyn Paths,
    ) -> GitStatusUpdate {
        self.runner_calls = self.runner_calls.saturating_add(runner_calls);
        if repo_gen != self.repo_gen {
            return GitStatusUpdate::Ignored;
        }
        self.in_flight_status = false;

        let mut repaint_tree = false;
        let mut repaint_editor = false;
        let mut need_diff = false;
        let mut notice = None;

        match outcome {
            GitStatusOutcome::Ready(st) => {
                let st = *st;
                let before_hunks = self.tab_hunks.len();
                self.tab_hunks.retain(|(_, entry)| match &entry.ws_rel {
                    Some(rel) => st.needs_diff(rel),
                    None => !st.branch.initial,
                });
                repaint_editor = self.tab_hunks.len() != before_hunks;
                need_diff = !st.branch.initial;
                self.status = Some(st);
                self.status_rev = self.status_rev.wrapping_add(1);
                self.refreshes = self.refreshes.saturating_add(1);
                self.last_state = GitAvailability::Active;
                // 新世代の HEAD に対する差分を再要求できるよう進行中スロットを解放する。
                self.in_flight_diff = None;
                repaint_tree = true;
            }
            GitStatusOutcome::NotARepo => {
                repaint_tree = self.status.is_some();
                repaint_editor = !self.tab_hunks.is_empty();
                self.status = None;
                self.tab_hunks = Vec::new();
                self.in_flight_diff = None;
                self.in_flight_meta.clear();
                self.cancel_unit22_ops();
                self.last_state = GitAvailability::NotARepo;
                if manual {
                    notice = Some((NOTICE_I404, I404_TEXT));
                }
            }
            GitStatusOutcome::NotInstalled => {
                repaint_tree = self.status.is_some();
                repaint_editor = !self.tab_hunks.is_empty();
                self.status = None;
                self.tab_hunks = Vec::new();
                self.in_flight_diff = None;
                self.in_flight_meta.clear();
                self.cancel_unit22_ops();
                self.last_state = GitAvailability::NotInstalled;
                if manual {
                    notice = Some((NOTICE_I401, I401_TEXT));
                }
            }
            GitStatusOutcome::TimedOut | GitStatusOutcome::Cancelled | GitStatusOutcome::Failed => {
                // 前回の表示とキャッシュをそのまま維持してちらつきを防ぐ。
            }
        }

        let had_pending = std::mem::take(&mut self.pending_status);
        let pending_manual = std::mem::take(&mut self.pending_manual);
        let pending_reprobe = std::mem::take(&mut self.pending_force_reprobe);
        let retrigger = had_pending
            && (pending_manual
                || pending_reprobe
                || !matches!(
                    self.last_state,
                    GitAvailability::NotARepo | GitAvailability::NotInstalled
                ));
        if retrigger && pending_reprobe && self.last_state == GitAvailability::NotARepo {
            self.last_state = GitAvailability::Idle;
        }

        GitStatusUpdate::Updated {
            repaint_tree,
            repaint_editor,
            status_git: self.status_git(),
            need_diff,
            git_dir_external: self.external_git_dir(paths).map(Path::to_path_buf),
            notice,
            retrigger,
            retrigger_manual: if retrigger { pending_manual } else { false },
        }
    }

    /// 指定タブについてガター行差分（`Job::GitDiff`）が必要か判定し、必要なら要求を返す。
    /// クリーン・未追跡・無視・初期コミット前・無題・ワークスペース外・10 MB 超ではキャッシュを消して `None` を返す。
    pub(crate) fn plan_diff(
        &mut self,
        tab: TabId,
        file_path: Option<&Path>,
        doc_rev: u64,
        byte_len: usize,
        paths: &dyn Paths,
    ) -> Option<GitDiffReq> {
        let (st, ws) = match (&self.status, &self.ws_root) {
            (Some(st), Some(ws)) => (st, ws),
            _ => return None,
        };
        let Some(file_path) = file_path else {
            self.tab_hunks.retain(|(t, _)| *t != tab);
            return None;
        };
        if byte_len > MAX_DIFF_FILE_BYTES {
            self.tab_hunks.retain(|(t, _)| *t != tab);
            return None;
        }
        let Some(ws_rel) = rel_under(file_path, ws, paths) else {
            self.tab_hunks.retain(|(t, _)| *t != tab);
            return None;
        };
        if ws_rel.is_empty() || !st.needs_diff(&ws_rel) {
            self.tab_hunks.retain(|(t, _)| *t != tab);
            return None;
        }
        if let Some((_, entry)) = self.tab_hunks.iter().find(|(t, _)| *t == tab)
            && entry.status_gen == self.status_rev
            && entry.doc_rev == doc_rev
            && entry.ws_rel.as_deref() == Some(ws_rel.as_str())
        {
            return None;
        }
        if self.in_flight_diff == Some((tab, doc_rev)) {
            return None;
        }

        let repo_root = st.repo_root.clone();
        let repo_rel = st.repo_rel_for_ws_rel(&ws_rel);
        let req = self.next_req();
        self.in_flight_diff = Some((tab, doc_rev));
        self.in_flight_meta.push_back(InFlightDiffMeta {
            tab,
            doc_rev,
            status_gen: self.status_rev,
            ws_rel,
        });
        Some(GitDiffReq {
            req,
            repo_gen: self.repo_gen,
            tab,
            doc_rev,
            repo_root,
            repo_rel,
            cancel: self.cancel.clone(),
        })
    }

    /// `Notify::GitDiff` の結果をキャッシュへ反映する。再描画が必要なら `true`。
    pub(crate) fn on_diff_done(
        &mut self,
        repo_gen: u64,
        tab: TabId,
        doc_rev: u64,
        hunks: Option<Vec<DiffHunk>>,
        runner_calls: u64,
    ) -> bool {
        self.runner_calls = self.runner_calls.saturating_add(runner_calls);
        if repo_gen != self.repo_gen {
            return false;
        }
        let meta = self
            .in_flight_meta
            .iter()
            .position(|m| m.tab == tab && m.doc_rev == doc_rev)
            .and_then(|pos| self.in_flight_meta.remove(pos));
        if self.in_flight_diff == Some((tab, doc_rev))
            && !self
                .in_flight_meta
                .iter()
                .any(|m| m.tab == tab && m.doc_rev == doc_rev)
        {
            self.in_flight_diff = None;
        }
        let Some(hunks) = hunks else {
            return false;
        };
        let (status_gen, ws_rel) = match meta {
            Some(m) => (m.status_gen, Some(m.ws_rel)),
            None => (self.status_rev, None),
        };
        self.tab_hunks.retain(|(t, _)| *t != tab);
        self.tab_hunks.push((
            tab,
            TabDiffEntry {
                status_gen,
                doc_rev,
                ws_rel,
                hunks,
            },
        ));
        self.diff_runs = self.diff_runs.saturating_add(1);
        true
    }

    /// 未保存編集で行が増減したとき、キャッシュ済みハンクの行番号を軽量追従する（アロケーションなし）。
    pub(crate) fn on_tab_edited(&mut self, tab: TabId, edit_line: usize, delta: isize) -> bool {
        if delta == 0 {
            return false;
        }
        let Some((_, entry)) = self.tab_hunks.iter_mut().find(|(t, _)| *t == tab) else {
            return false;
        };
        if entry.hunks.is_empty() {
            return false;
        }
        shift_hunks(&mut entry.hunks, edit_line, delta);
        true
    }

    /// タブが閉じられたときにハンクキャッシュ・コンフリクトキャッシュ・進行中記録を削除する。
    pub(crate) fn on_tab_closed(&mut self, tab: TabId) {
        self.invalidate_tab(tab);
        if self
            .pending_discard
            .as_ref()
            .is_some_and(|d| d.tab_id == tab)
        {
            self.pending_discard = None;
        }
    }

    /// 指定タブのキャッシュを無効化する（再読み込み・別名保存等で次回 `plan_diff` / `sync_conflicts_for_tab` に再取得させる）。
    pub(crate) fn invalidate_tab(&mut self, tab: TabId) {
        self.tab_hunks.retain(|(t, _)| *t != tab);
        self.conflicts_by_tab.retain(|(t, _)| *t != tab);
        if self.in_flight_diff.is_some_and(|(t, _)| t == tab) {
            self.in_flight_diff = None;
        }
        self.in_flight_meta.retain(|m| m.tab != tab);
    }

    /// アクティブタブの現在行（0 始まり）から次／前の変更ハンクの移動先行（0 始まり）を返す。
    pub(crate) fn jump_change(&self, tab: TabId, cur_line: usize, next: bool) -> Option<usize> {
        jump_target(self.hunks_for(tab), cur_line, next)
    }

    /// 終了・無効化時に全進行中ジョブをキャンセルし、保持している状態とキャッシュを即座に解放する（INC-20261203-003）。
    pub(crate) fn cancel_all(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.cancel_unit22_ops();
        self.repo_gen = self.repo_gen.wrapping_add(1);
        self.status = None;
        self.tab_hunks = Vec::new();
        self.conflicts_by_tab = Vec::new();
        self.in_flight_status = false;
        self.pending_status = false;
        self.pending_manual = false;
        self.pending_force_reprobe = false;
        self.in_flight_diff = None;
        self.in_flight_meta = VecDeque::new();
        self.debounce_armed = false;
        self.pending_dot_git = false;
        self.last_state = GitAvailability::Idle;
    }

    /// `git.status` 設定変更時に無効化なら全進行中ジョブをキャンセルし、`Disabled` へ遷移する。
    #[cfg(test)]
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.cancel_all();
            self.last_state = GitAvailability::Disabled;
        } else if self.last_state == GitAvailability::Disabled {
            self.last_state = GitAvailability::Idle;
        }
    }

    /// `git.status` 無効化時に全進行中ジョブをキャンセルし、キャッシュを解放して `Disabled` へ遷移する。
    #[cfg(test)]
    pub(crate) fn on_disabled(&mut self) {
        self.set_enabled(false);
    }

    fn cancel_unit22_ops(&mut self) {
        if let Some(u) = self.in_flight_unified.take() {
            u.cancel.store(true, Ordering::Relaxed);
        }
        self.pending_discard = None;
        if let Some(d) = self.in_flight_discard.take() {
            d.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(w) = self.in_flight_write.take() {
            w.cancel.store(true, Ordering::Relaxed);
        }
        self.remote_busy = false;
        if let Some(b) = self.in_flight_branches.take() {
            b.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(s) = self.in_flight_stashes.take() {
            s.cancel.store(true, Ordering::Relaxed);
        }
        self.pending_stash_drop = None;
    }

    fn check_ready(&self) -> Result<&RepoStatus, (&'static str, &'static str)> {
        match self.last_state {
            GitAvailability::Disabled => Err((NOTICE_I403, I403_TEXT)),
            GitAvailability::NotInstalled => Err((NOTICE_I401, I401_TEXT)),
            GitAvailability::NotARepo | GitAvailability::Idle => Err((NOTICE_I404, I404_TEXT)),
            GitAvailability::Active => self.status.as_ref().ok_or((NOTICE_I404, I404_TEXT)),
        }
    }

    fn check_ready_with(&self, enabled: bool) -> Result<&RepoStatus, (&'static str, &'static str)> {
        if !enabled || self.last_state == GitAvailability::Disabled {
            return Err((NOTICE_I403, I403_TEXT));
        }
        if self.last_state == GitAvailability::NotInstalled {
            return Err((NOTICE_I401, I401_TEXT));
        }
        if self.ws_root.is_none() {
            return Err((NOTICE_I404, I404_TEXT));
        }
        match self.last_state {
            GitAvailability::Active => self.status.as_ref().ok_or((NOTICE_I404, I404_TEXT)),
            _ => Err((NOTICE_I404, I404_TEXT)),
        }
    }

    // ---- ユニファイド差分表示（T010 / 単位 #22、T012 / 単位 #23）-------------------

    /// ユニファイド差分表示（`Ctrl+Shift+D`）の対象判定とジョブ計画を行う。
    pub(crate) fn plan_unified_diff(
        &mut self,
        enabled: bool,
        tab: &Tab,
        paths: &dyn Paths,
    ) -> UnifiedPlan {
        if !enabled {
            return UnifiedPlan::Notice(NOTICE_I403, I403_TEXT);
        }
        if self.last_state == GitAvailability::NotInstalled {
            return UnifiedPlan::Notice(NOTICE_I401, I401_TEXT);
        }
        let (Some(st), Some(ws)) = (&self.status, &self.ws_root) else {
            return UnifiedPlan::Notice(NOTICE_I404, I404_TEXT);
        };

        // 仮想差分タブ上で再実行された場合は元ファイル・同一比較種別の最新差分を再取得する（ASSUMPTION A-001）。
        if let Some(diff) = &tab.diff_view {
            if !diff.scope.uses_diff_colors()
                || (diff.scope == DiffScope::Head && st.branch.initial)
                || diff.repo_rel.is_empty()
            {
                return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
            }
            let repo_root = st.repo_root.clone();
            let source_path = diff.source_path.clone();
            let repo_rel = diff.repo_rel.clone();
            let scope = diff.scope;
            return self.dispatch_unified_diff(repo_root, repo_rel, source_path, scope, false);
        }

        let Some(file_path) = tab.path.as_deref() else {
            return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
        };
        if tab.editor.buffer.len() > MAX_DIFF_FILE_BYTES {
            return UnifiedPlan::Notice(NOTICE_I407, I407_TEXT);
        }
        let Some(ws_rel) = rel_under(file_path, ws, paths) else {
            return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
        };
        if ws_rel.is_empty() || st.branch.initial {
            return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
        }

        match st.file_status(&ws_rel) {
            None => UnifiedPlan::Notice(NOTICE_I405, I405_TEXT),
            Some(FileStatus::Untracked | FileStatus::Ignored) => {
                UnifiedPlan::Notice(NOTICE_I413, I413_TEXT)
            }
            Some(
                FileStatus::Modified
                | FileStatus::Added
                | FileStatus::Renamed
                | FileStatus::Conflict,
            ) => {
                let repo_root = st.repo_root.clone();
                let repo_rel = st.repo_rel_for_ws_rel(&ws_rel);
                let source_path = file_path.to_path_buf();
                let warn_unsaved = tab.is_dirty();
                self.dispatch_unified_diff(
                    repo_root,
                    repo_rel,
                    source_path,
                    DiffScope::Head,
                    warn_unsaved,
                )
            }
        }
    }

    /// ソース管理パネルからのユニファイド差分表示（`Staged` / `Unstaged` / `Head`）を計画する（T012 / 単位 #23）。
    pub(crate) fn plan_panel_diff(
        &mut self,
        ws_root: Option<&Path>,
        repo_rel: &str,
        ws_rel: &str,
        scope: DiffScope,
        active_tab_dirty: bool,
        paths: &dyn Paths,
    ) -> UnifiedPlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return UnifiedPlan::Notice(id, text),
        };
        let Some(ws) = ws_root.or(self.ws_root.as_deref()) else {
            return UnifiedPlan::Notice(NOTICE_I404, I404_TEXT);
        };
        if repo_rel.is_empty() || ws_rel.is_empty() {
            return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
        }
        if scope == DiffScope::Head && st.branch.initial {
            return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
        }
        let raw_path = join_ws_rel(ws, ws_rel);
        let source_path = paths.normalize(&raw_path).unwrap_or(raw_path);
        let repo_root = st.repo_root.clone();
        self.dispatch_unified_diff(
            repo_root,
            repo_rel.to_string(),
            source_path,
            scope,
            active_tab_dirty,
        )
    }

    fn arm_unified_slot(&mut self) -> (u64, Arc<AtomicBool>) {
        if let Some(prev) = self.in_flight_unified.take() {
            prev.cancel.store(true, Ordering::Relaxed);
        }
        let req = self.next_req();
        let cancel = Arc::new(AtomicBool::new(false));
        self.in_flight_unified = Some(InFlightUnified {
            req_id: req,
            repo_gen: self.repo_gen,
            cancel: cancel.clone(),
        });
        (req, cancel)
    }

    fn take_matching_unified(&mut self, req: u64, repo_gen: u64) -> bool {
        if repo_gen != self.repo_gen {
            return false;
        }
        let matches = self
            .in_flight_unified
            .as_ref()
            .is_some_and(|u| u.req_id == req && u.repo_gen == repo_gen);
        if !matches {
            return false;
        }
        self.in_flight_unified = None;
        true
    }

    fn dispatch_unified_diff(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        source_path: PathBuf,
        scope: DiffScope,
        warn_unsaved: bool,
    ) -> UnifiedPlan {
        let (req, cancel) = self.arm_unified_slot();
        UnifiedPlan::Dispatch(Job::GitDiffUnified {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            repo_rel,
            source_path,
            scope,
            warn_unsaved,
            cancel,
        })
    }

    /// `Notify::GitDiffUnified` の世代・要求 ID を照合して結果へ変換する。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_unified_diff_done(
        &mut self,
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        warn_unsaved: bool,
        result: Result<UnifiedDiff, GitError>,
    ) -> Option<UnifiedOutcome> {
        if !self.take_matching_unified(req, repo_gen) {
            return None;
        }

        match result {
            Ok(UnifiedDiff::Empty) => Some(UnifiedOutcome::Notice(NOTICE_I405, I405_TEXT)),
            Ok(UnifiedDiff::Binary) => Some(UnifiedOutcome::Notice(NOTICE_I407, I407_TEXT)),
            Ok(UnifiedDiff::Text {
                text,
                line_kinds,
                hunk_lines,
                truncated,
            }) => {
                if matches!(scope, DiffScope::Commit(_)) {
                    self.history_opens_completed = self.history_opens_completed.saturating_add(1);
                }
                Some(UnifiedOutcome::OpenDiff {
                    source_path,
                    repo_rel,
                    scope,
                    text,
                    line_kinds,
                    hunk_lines,
                    truncated,
                    warn_unsaved,
                })
            }
            Err(GitError::NotInstalled) => {
                self.last_state = GitAvailability::NotInstalled;
                Some(UnifiedOutcome::Notice(NOTICE_I401, I401_TEXT))
            }
            Err(GitError::Cancelled) => None,
            Err(GitError::TimedOut | GitError::Failed(_)) => {
                Some(UnifiedOutcome::Notice(NOTICE_I412, I412_TEXT))
            }
        }
    }

    // ---- タブ別マージコンフリクトキャッシュ（T013 / 単位 #22）---------------------

    /// 指定タブのキャッシュ済みコンフリクトブロック列。無ければ空スライス。
    pub(crate) fn conflicts_for_tab(&self, tab_id: TabId) -> &[ConflictBlock] {
        self.conflicts_by_tab
            .iter()
            .find(|(t, _)| *t == tab_id)
            .map_or(&[], |(_, entry)| entry.blocks.as_slice())
    }

    /// ファイル読込・タブ切替・解決後などに指定タブのコンフリクトキャッシュを同期する。
    /// 同一 `revision` なら O(1) で何もしない。ブロック列が変化した場合に `true` を返す。
    pub(crate) fn sync_conflicts_for_tab(&mut self, enabled: bool, tab: &Tab) -> bool {
        if !enabled || tab.is_diff_view() || tab.editor.buffer.len() > MAX_DIFF_FILE_BYTES {
            return self.remove_conflict_entry(tab.id);
        }
        let rev = tab.editor.buffer.revision();
        if let Some((_, entry)) = self.conflicts_by_tab.iter().find(|(t, _)| *t == tab.id)
            && entry.rev == rev
        {
            return false;
        }
        let blocks = self.run_conflict_scan(&tab.editor.buffer);
        self.store_conflict_entry(tab.id, rev, blocks)
    }

    /// 編集直後のコンフリクトキャッシュ追従。コンフリクト未検出かつマーカー候補行に触れていない
    /// 通常編集（単一行または 16 行以下の挿入）では `rev` のみ進めて O(1) 早期スキップする。
    pub(crate) fn on_tab_edited_conflicts(
        &mut self,
        enabled: bool,
        tab: &Tab,
        edit_line: usize,
        lines_delta: isize,
    ) -> bool {
        if !enabled || tab.is_diff_view() || tab.editor.buffer.len() > MAX_DIFF_FILE_BYTES {
            return self.remove_conflict_entry(tab.id);
        }
        let buf = &tab.editor.buffer;
        let rev = buf.revision();
        if let Some((_, entry)) = self.conflicts_by_tab.iter_mut().find(|(t, _)| *t == tab.id) {
            if entry.rev == rev {
                return false;
            }
            if entry.blocks.is_empty() {
                if lines_delta == 0 {
                    if !buffer_line_might_be_conflict_marker(buf, edit_line) {
                        entry.rev = rev;
                        return false;
                    }
                } else if lines_delta > 0 {
                    let delta = lines_delta as usize;
                    if delta <= CONFLICT_FAST_SKIP_MAX_DELTA {
                        let last = edit_line
                            .saturating_add(delta)
                            .min(buf.line_count().saturating_sub(1));
                        let safe = (edit_line..=last)
                            .all(|line| !buffer_line_might_be_conflict_marker(buf, line));
                        if safe {
                            entry.rev = rev;
                            return false;
                        }
                    }
                }
            }
        }
        let blocks = self.run_conflict_scan(buf);
        self.store_conflict_entry(tab.id, rev, blocks)
    }

    /// 指定タブの現在行（0 始まり）から次／前のコンフリクト開始行（0 始まり）を返す。
    pub(crate) fn jump_conflict(
        &self,
        tab_id: TabId,
        cur_line: usize,
        next: bool,
    ) -> Option<usize> {
        core_jump_conflict(self.conflicts_for_tab(tab_id), cur_line, next)
    }

    /// 指定タブの現在行（0 始まり）を含むコンフリクトブロックを返す。
    pub(crate) fn conflict_at(&self, tab_id: TabId, cur_line: usize) -> Option<ConflictBlock> {
        conflict_at_line(self.conflicts_for_tab(tab_id), cur_line).copied()
    }

    fn remove_conflict_entry(&mut self, tab_id: TabId) -> bool {
        if let Some(pos) = self.conflicts_by_tab.iter().position(|(t, _)| *t == tab_id) {
            let had = !self.conflicts_by_tab[pos].1.blocks.is_empty();
            self.conflicts_by_tab.swap_remove(pos);
            had
        } else {
            false
        }
    }

    fn store_conflict_entry(
        &mut self,
        tab_id: TabId,
        rev: u64,
        blocks: Vec<ConflictBlock>,
    ) -> bool {
        if let Some((_, entry)) = self.conflicts_by_tab.iter_mut().find(|(t, _)| *t == tab_id) {
            let changed = entry.blocks != blocks;
            entry.rev = rev;
            entry.blocks = blocks;
            changed
        } else {
            let changed = !blocks.is_empty();
            self.conflicts_by_tab
                .push((tab_id, ConflictEntry { rev, blocks }));
            changed
        }
    }

    fn run_conflict_scan(&mut self, buf: &Buffer) -> Vec<ConflictBlock> {
        #[cfg(test)]
        {
            self.conflict_scans = self.conflict_scans.saturating_add(1);
        }
        scan_conflicts(buf)
    }

    #[cfg(test)]
    pub(crate) fn conflict_scans(&self) -> u64 {
        self.conflict_scans
    }

    // ---- 確認付き変更破棄状態機械（T016 / 単位 #22）------------------------------

    /// 変更破棄コマンドの適格性を検証し、許可対象のみ確認待ち（`pending_discard`）へ遷移する。
    pub(crate) fn plan_discard(
        &mut self,
        enabled: bool,
        tab: &Tab,
        paths: &dyn Paths,
    ) -> DiscardPlan {
        if !enabled {
            return DiscardPlan::Notice(NOTICE_I403, I403_TEXT);
        }
        if self.last_state == GitAvailability::NotInstalled {
            return DiscardPlan::Notice(NOTICE_I401, I401_TEXT);
        }
        if self.is_write_busy() {
            return DiscardPlan::Busy;
        }
        let (Some(st), Some(ws)) = (&self.status, &self.ws_root) else {
            return DiscardPlan::Notice(NOTICE_I404, I404_TEXT);
        };
        if tab.is_diff_view() {
            return DiscardPlan::Notice(NOTICE_I410, I410_TEXT);
        }
        let Some(file_path) = tab.path.as_deref() else {
            return DiscardPlan::Notice(NOTICE_I410, I410_TEXT);
        };
        let Some(ws_rel) = rel_under(file_path, ws, paths) else {
            return DiscardPlan::Notice(NOTICE_I410, I410_TEXT);
        };
        if ws_rel.is_empty() || st.branch.initial {
            return DiscardPlan::Notice(NOTICE_I410, I410_TEXT);
        }
        if !matches!(
            st.file_status(&ws_rel),
            Some(FileStatus::Modified | FileStatus::Renamed)
        ) {
            return DiscardPlan::Notice(NOTICE_I410, I410_TEXT);
        }

        let repo_rel = st.repo_rel_for_ws_rel(&ws_rel);
        let file_name = file_path
            .file_name()
            .unwrap_or(file_path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let target = DiscardTarget {
            tab_id: tab.id,
            path: file_path.to_path_buf(),
            repo_rel,
            file_name,
            dirty: tab.is_dirty(),
            worktree_only: false,
        };
        self.pending_discard = Some(target.clone());
        DiscardPlan::Confirm(target)
    }

    /// 確認ダイアログ（C-011）のキャンセル時に保留対象を破棄する。
    pub(crate) fn cancel_discard(&mut self) {
        self.pending_discard = None;
    }

    /// 確認ダイアログ（C-011）承認時に保留対象を `in_flight_discard` へ移し、`Job::GitDiscard` を生成する。
    pub(crate) fn confirm_discard(&mut self) -> Option<Job> {
        if self.is_write_busy() {
            self.pending_discard = None;
            return None;
        }
        let target = self.pending_discard.take()?;
        let repo_root = self.status.as_ref()?.repo_root.clone();
        let req = self.next_req();
        let cancel = Arc::new(AtomicBool::new(false));
        self.in_flight_discard = Some(InFlightDiscard {
            req_id: req,
            repo_gen: self.repo_gen,
            tab_id: target.tab_id,
            file_name: target.file_name,
            cancel: cancel.clone(),
        });
        Some(Job::GitDiscard {
            req,
            repo_gen: self.repo_gen,
            tab_id: target.tab_id.0,
            repo_root,
            repo_rel: target.repo_rel,
            path: target.path,
            worktree_only: target.worktree_only,
            cancel,
        })
    }

    /// 指定タブの変更破棄が現在 `Lane::Git` で実行中か（`WatchFlow` 外部変更通知抑止用）。
    pub(crate) fn is_discarding(&self, tab_id: TabId) -> bool {
        self.in_flight_discard
            .as_ref()
            .is_some_and(|d| d.tab_id == tab_id)
    }

    /// 変更破棄が完了した累計回数。
    #[cfg(test)]
    pub(crate) fn discard_completed_count(&self) -> u64 {
        self.discard_completed_count
    }

    /// `Notify::GitDiscard` の世代・要求 ID を照合して結果へ変換する。
    pub(crate) fn on_discard_done(
        &mut self,
        req: u64,
        repo_gen: u64,
        tab_id: TabId,
        path: PathBuf,
        result: Result<Box<Loaded>, GitError>,
    ) -> Option<DiscardOutcome> {
        if repo_gen != self.repo_gen {
            return None;
        }
        let matches = self
            .in_flight_discard
            .as_ref()
            .is_some_and(|d| d.req_id == req && d.repo_gen == repo_gen && d.tab_id == tab_id);
        if !matches {
            return None;
        }
        let in_flight = self.in_flight_discard.take()?;

        match result {
            Ok(loaded) => {
                self.discard_completed_count = self.discard_completed_count.saturating_add(1);
                Some(DiscardOutcome::Succeeded {
                    tab_id,
                    path,
                    file_name: in_flight.file_name,
                    loaded,
                })
            }
            Err(GitError::Cancelled) => None,
            Err(GitError::NotInstalled) => {
                self.last_state = GitAvailability::NotInstalled;
                Some(DiscardOutcome::Failed {
                    file_name: in_flight.file_name,
                })
            }
            Err(GitError::TimedOut | GitError::Failed(_)) => Some(DiscardOutcome::Failed {
                file_name: in_flight.file_name,
            }),
        }
    }

    // ---- ステージング・コミット・ブランチ・パネル変更破棄（T015・T018・T022 / 単位 #23）----

    fn dispatch_write(&mut self, repo_root: PathBuf, op: GitWriteOp) -> WritePlan {
        let req = self.next_req();
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote_busy = op.is_remote();
        self.in_flight_write = Some(InFlightWrite {
            req_id: req,
            repo_gen: self.repo_gen,
            cancel: cancel.clone(),
        });
        WritePlan::Dispatch(Job::GitWrite {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            op,
            cancel,
        })
    }

    /// 指定の `repo_rel` を 1 件ステージするジョブを計画する（T015）。
    pub(crate) fn plan_stage_repo_rel(&mut self, repo_rel: &str) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if repo_rel.is_empty() {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let repo_root = st.repo_root.clone();
        self.dispatch_write(
            repo_root,
            GitWriteOp::StageFile {
                repo_rel: repo_rel.to_string(),
            },
        )
    }

    /// 指定の `repo_rel` を 1 件アンステージするジョブを計画する（初期コミット前対応：T015）。
    pub(crate) fn plan_unstage_repo_rel(&mut self, repo_rel: &str) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if repo_rel.is_empty() {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let repo_root = st.repo_root.clone();
        let initial = st.branch.initial;
        self.dispatch_write(
            repo_root,
            GitWriteOp::UnstageFile {
                repo_rel: repo_rel.to_string(),
                initial,
            },
        )
    }

    /// アクティブタブのファイルをステージするジョブを計画する（T015）。
    pub(crate) fn plan_stage_active_tab(
        &mut self,
        ws_root: Option<&Path>,
        tab: Option<&Tab>,
        paths: &dyn Paths,
    ) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        let Some(ws) = ws_root.or(self.ws_root.as_deref()) else {
            return WritePlan::Notice(NOTICE_I404, I404_TEXT);
        };
        let Some(tab) = tab else {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        };
        if tab.is_diff_view() {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let Some(file_path) = tab.path.as_deref() else {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        };
        let Some(ws_rel) = rel_under(file_path, ws, paths) else {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        };
        if ws_rel.is_empty() {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let can_stage = st.is_unstaged_ws_rel(&ws_rel)
            || has_conflict_ws_rel(st, &ws_rel)
            || matches!(
                st.file_status(&ws_rel),
                Some(FileStatus::Conflict | FileStatus::Untracked)
            );
        if !can_stage {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let repo_rel = find_change_repo_rel(st, ChangeSection::Unstaged, &ws_rel)
            .or_else(|| find_change_repo_rel(st, ChangeSection::Conflict, &ws_rel))
            .unwrap_or_else(|| st.repo_rel_for_ws_rel(&ws_rel));
        let repo_root = st.repo_root.clone();
        self.dispatch_write(repo_root, GitWriteOp::StageFile { repo_rel })
    }

    /// アクティブタブのファイルをアンステージするジョブを計画する（T015）。
    pub(crate) fn plan_unstage_active_tab(
        &mut self,
        ws_root: Option<&Path>,
        tab: Option<&Tab>,
        paths: &dyn Paths,
    ) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        let Some(ws) = ws_root.or(self.ws_root.as_deref()) else {
            return WritePlan::Notice(NOTICE_I404, I404_TEXT);
        };
        let Some(tab) = tab else {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        };
        if tab.is_diff_view() {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let Some(file_path) = tab.path.as_deref() else {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        };
        let Some(ws_rel) = rel_under(file_path, ws, paths) else {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        };
        if ws_rel.is_empty() || !st.is_staged_ws_rel(&ws_rel) {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let repo_rel = find_change_repo_rel(st, ChangeSection::Staged, &ws_rel)
            .unwrap_or_else(|| st.repo_rel_for_ws_rel(&ws_rel));
        let repo_root = st.repo_root.clone();
        let initial = st.branch.initial;
        self.dispatch_write(repo_root, GitWriteOp::UnstageFile { repo_rel, initial })
    }

    /// ワークスペース範囲内の全未ステージ・競合変更を一括ステージするジョブを計画する（T015）。
    pub(crate) fn plan_stage_all(&mut self) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if st.unstaged_count() == 0 && st.conflict_count() == 0 {
            return WritePlan::Notice(NOTICE_I422, I422_TEXT);
        }
        let scope_rel = ws_scope_rel(st);
        let repo_root = st.repo_root.clone();
        self.dispatch_write(repo_root, GitWriteOp::StageAll { scope_rel })
    }

    /// ワークスペース範囲内の全ステージ済み変更を一括アンステージするジョブを計画する（T015）。
    pub(crate) fn plan_unstage_all(&mut self) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if st.staged_count() == 0 {
            return WritePlan::Notice(NOTICE_I422, I422_TEXT);
        }
        let scope_rel = ws_scope_rel(st);
        let initial = st.branch.initial;
        let repo_root = st.repo_root.clone();
        self.dispatch_write(repo_root, GitWriteOp::UnstageAll { scope_rel, initial })
    }

    /// ソース管理パネル「変更」セクションからの確認付き変更破棄を計画する（単位 #23 A-001）。
    ///
    /// VS Code と同様にインデックス（ステージ済み）基準の `checkout --` で作業ツリー変更のみ破棄する。
    /// 競合中・未追跡・ステージ済みセクションは拒否（`I-410`）。
    pub(crate) fn plan_panel_discard(
        &mut self,
        ws_root: Option<&Path>,
        ws_rel: &str,
        section: ChangeSection,
        open_tab: Option<(TabId, bool)>,
        paths: &dyn Paths,
    ) -> DiscardPlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return DiscardPlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return DiscardPlan::Busy;
        }
        let Some(ws) = ws_root.or(self.ws_root.as_deref()) else {
            return DiscardPlan::Notice(NOTICE_I404, I404_TEXT);
        };
        if section != ChangeSection::Unstaged
            || ws_rel.is_empty()
            || !st.can_discard_worktree_ws_rel(ws_rel)
        {
            return DiscardPlan::Notice(NOTICE_I410, I410_TEXT);
        }
        let raw_path = join_ws_rel(ws, ws_rel);
        let path = paths.normalize(&raw_path).unwrap_or(raw_path);
        let repo_rel = find_change_repo_rel(st, ChangeSection::Unstaged, ws_rel)
            .unwrap_or_else(|| st.repo_rel_for_ws_rel(ws_rel));
        let file_name = ws_rel
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(ws_rel)
            .to_string();
        let (tab_id, dirty) = open_tab.unwrap_or((TabId(0), false));
        let target = DiscardTarget {
            tab_id,
            path,
            repo_rel,
            file_name,
            dirty,
            worktree_only: true,
        };
        self.pending_discard = Some(target.clone());
        DiscardPlan::Confirm(target)
    }

    /// コミット作成の事前検証（競合・ステージ有無・メッセージ）とジョブ計画を行う（T018）。
    pub(crate) fn plan_commit(&mut self, raw_message: &str) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if st.conflict_count() > 0 {
            return WritePlan::Notice(NOTICE_I416, I416_TEXT);
        }
        if !st.has_staged() {
            return WritePlan::Notice(NOTICE_I415, I415_TEXT);
        }
        let Some(message) = validate_commit_message(raw_message) else {
            return WritePlan::Notice(NOTICE_I414, I414_TEXT);
        };
        let repo_root = st.repo_root.clone();
        self.dispatch_write(repo_root, GitWriteOp::Commit { message })
    }

    /// ローカルブランチ一覧取得（`Job::GitListBranches`）を計画する（T022）。
    pub(crate) fn plan_list_branches(&mut self) -> BranchesPlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return BranchesPlan::Notice(id, text),
        };
        let repo_root = st.repo_root.clone();
        if let Some(prev) = self.in_flight_branches.take() {
            prev.cancel.store(true, Ordering::Relaxed);
        }
        let req = self.next_req();
        let cancel = Arc::new(AtomicBool::new(false));
        self.in_flight_branches = Some(InFlightBranches {
            req_id: req,
            repo_gen: self.repo_gen,
            cancel: cancel.clone(),
        });
        BranchesPlan::Dispatch(Job::GitListBranches {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            cancel,
        })
    }

    /// `Notify::GitBranches` の世代・要求 ID を照合して結果を返す（T022）。
    pub(crate) fn apply_branches(
        &mut self,
        req_id: u64,
        repo_gen: u64,
        result: Result<Vec<BranchItem>, GitOpErrorKind>,
    ) -> Option<Result<Vec<BranchItem>, GitOpErrorKind>> {
        if repo_gen != self.repo_gen {
            return None;
        }
        let matches = self
            .in_flight_branches
            .as_ref()
            .is_some_and(|b| b.req_id == req_id && b.repo_gen == repo_gen);
        if !matches {
            return None;
        }
        self.in_flight_branches = None;
        self.runner_calls = self.runner_calls.saturating_add(1);
        Some(result)
    }

    /// 既存ローカルブランチへの切替（`GitWriteOp::SwitchBranch`）を計画する（T022）。
    pub(crate) fn plan_switch_branch(&mut self, name: &str) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if !validate_branch_name(name) {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let repo_root = st.repo_root.clone();
        self.dispatch_write(
            repo_root,
            GitWriteOp::SwitchBranch {
                name: name.to_string(),
            },
        )
    }

    /// 新規ブランチ作成＋切替（`GitWriteOp::CreateBranch`）を計画する（T022）。
    pub(crate) fn plan_create_branch(&mut self, name: &str) -> WritePlan {
        let st = match self.check_ready() {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if !validate_branch_name(name) {
            return WritePlan::Notice(NOTICE_I420, I420_TEXT);
        }
        let repo_root = st.repo_root.clone();
        self.dispatch_write(
            repo_root,
            GitWriteOp::CreateBranch {
                name: name.to_string(),
            },
        )
    }

    /// `Notify::GitWriteDone` の世代・要求 ID を照合して完了結果へ変換しカウンタを更新する（T022・単位 #24）。
    pub(crate) fn apply_write_done(
        &mut self,
        req_id: u64,
        repo_gen: u64,
        op: GitWriteOp,
        result: Result<(), GitOpErrorKind>,
    ) -> Option<WriteOutcome> {
        if repo_gen != self.repo_gen {
            return None;
        }
        let matches = self
            .in_flight_write
            .as_ref()
            .is_some_and(|w| w.req_id == req_id && w.repo_gen == repo_gen);
        if !matches {
            return None;
        }
        self.in_flight_write = None;
        self.remote_busy = false;
        self.runner_calls = self.runner_calls.saturating_add(1);

        match result {
            Ok(()) => match op {
                GitWriteOp::StageFile { .. }
                | GitWriteOp::StageAll { .. }
                | GitWriteOp::UnstageFile { .. }
                | GitWriteOp::UnstageAll { .. } => {
                    self.stage_ops_completed = self.stage_ops_completed.saturating_add(1);
                    Some(WriteOutcome::StageOk)
                }
                GitWriteOp::Commit { .. } => {
                    self.commits_completed = self.commits_completed.saturating_add(1);
                    Some(WriteOutcome::CommitOk)
                }
                GitWriteOp::SwitchBranch { name } => {
                    self.branch_switches_completed =
                        self.branch_switches_completed.saturating_add(1);
                    Some(WriteOutcome::BranchSwitched {
                        name,
                        created: false,
                    })
                }
                GitWriteOp::CreateBranch { name } => {
                    self.branch_switches_completed =
                        self.branch_switches_completed.saturating_add(1);
                    Some(WriteOutcome::BranchSwitched {
                        name,
                        created: true,
                    })
                }
                GitWriteOp::Fetch => {
                    self.remote_ops_completed = self.remote_ops_completed.saturating_add(1);
                    Some(WriteOutcome::RemoteOk(RemoteSyncKind::Fetch))
                }
                GitWriteOp::Pull => {
                    self.remote_ops_completed = self.remote_ops_completed.saturating_add(1);
                    Some(WriteOutcome::RemoteOk(RemoteSyncKind::Pull))
                }
                GitWriteOp::Push => {
                    self.remote_ops_completed = self.remote_ops_completed.saturating_add(1);
                    Some(WriteOutcome::RemoteOk(RemoteSyncKind::Push))
                }
                GitWriteOp::StashPush { .. } => {
                    self.stash_ops_completed = self.stash_ops_completed.saturating_add(1);
                    Some(WriteOutcome::StashOk(StashOpKind::Push))
                }
                GitWriteOp::StashApply { .. } => {
                    self.stash_ops_completed = self.stash_ops_completed.saturating_add(1);
                    Some(WriteOutcome::StashOk(StashOpKind::Apply))
                }
                GitWriteOp::StashPop { .. } => {
                    self.stash_ops_completed = self.stash_ops_completed.saturating_add(1);
                    Some(WriteOutcome::StashOk(StashOpKind::Pop))
                }
                GitWriteOp::StashDrop { .. } => {
                    self.stash_ops_completed = self.stash_ops_completed.saturating_add(1);
                    Some(WriteOutcome::StashOk(StashOpKind::Drop))
                }
            },
            Err(GitOpErrorKind::Cancelled) => None,
            Err(err) => Some(WriteOutcome::Failed { op, err }),
        }
    }

    // ---- リモート同期（T011 / US1 / 単位 #24）-----------------------------------

    /// 明示操作によるリモート同期（Fetch / Pull / Push）の事前検証とジョブ計画を行う（T011）。
    pub(crate) fn plan_remote_sync(&mut self, kind: RemoteSyncKind, enabled: bool) -> WritePlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        match kind {
            RemoteSyncKind::Fetch => {}
            RemoteSyncKind::Pull => {
                if st.branch.detached {
                    return WritePlan::Notice(NOTICE_I427, I427_TEXT);
                }
                if st.has_conflicts_entries() {
                    return WritePlan::Notice(NOTICE_I416, I416_TEXT);
                }
            }
            RemoteSyncKind::Push => {
                if st.branch.detached {
                    return WritePlan::Notice(NOTICE_I427, I427_TEXT);
                }
                if st.branch.initial {
                    return WritePlan::Notice(NOTICE_I428, I428_TEXT);
                }
                if st.has_conflicts_entries() {
                    return WritePlan::Notice(NOTICE_I416, I416_TEXT);
                }
            }
        }
        let repo_root = st.repo_root.clone();
        let op = match kind {
            RemoteSyncKind::Fetch => GitWriteOp::Fetch,
            RemoteSyncKind::Pull => GitWriteOp::Pull,
            RemoteSyncKind::Push => GitWriteOp::Push,
        };
        self.dispatch_write(repo_root, op)
    }

    // ---- Stash 状態機械（T014 / US2 / 単位 #24）---------------------------------

    /// Stash 一覧取得（`Job::GitListStashes`）を計画する（T014）。
    pub(crate) fn plan_list_stashes(&mut self, enabled: bool) -> StashesPlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return StashesPlan::Notice(id, text),
        };
        let repo_root = st.repo_root.clone();
        if let Some(prev) = self.in_flight_stashes.take() {
            prev.cancel.store(true, Ordering::Relaxed);
        }
        let req = self.next_req();
        let cancel = Arc::new(AtomicBool::new(false));
        self.in_flight_stashes = Some(InFlightStashes {
            req_id: req,
            repo_gen: self.repo_gen,
            cancel: cancel.clone(),
        });
        StashesPlan::Dispatch(Job::GitListStashes {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            cancel,
        })
    }

    /// `Notify::GitStashes` の世代・要求 ID を照合して結果を返す（T014）。
    pub(crate) fn on_stashes_done(
        &mut self,
        req: u64,
        repo_gen: u64,
        result: Result<Vec<StashEntry>, GitOpErrorKind>,
    ) -> Option<Result<Vec<StashEntry>, GitOpErrorKind>> {
        if repo_gen != self.repo_gen {
            return None;
        }
        let matches = self
            .in_flight_stashes
            .as_ref()
            .is_some_and(|s| s.req_id == req && s.repo_gen == repo_gen);
        if !matches {
            return None;
        }
        self.in_flight_stashes = None;
        self.runner_calls = self.runner_calls.saturating_add(1);
        Some(result)
    }

    /// Stash オーバーレイ閉鎖時に進行中の Stash 一覧取得をキャンセルする（T014）。
    pub(crate) fn cancel_stashes(&mut self) {
        if let Some(s) = self.in_flight_stashes.take() {
            s.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// 現在の変更を Stash に保存するジョブを計画する（T014）。
    pub(crate) fn plan_stash_push(&mut self, message: Option<String>, enabled: bool) -> WritePlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if !self.can_save_stash() {
            return WritePlan::Notice(NOTICE_I422, I422_TEXT);
        }
        if st.has_conflicts_entries() {
            return WritePlan::Notice(NOTICE_I416, I416_TEXT);
        }
        let clean_message = match message {
            None => None,
            Some(raw) => {
                if !validate_stash_message(&raw) {
                    return WritePlan::Notice(NOTICE_I422, I422_TEXT);
                }
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
        };
        let repo_root = st.repo_root.clone();
        self.dispatch_write(
            repo_root,
            GitWriteOp::StashPush {
                message: clean_message,
            },
        )
    }

    /// 指定 Stash を非破壊適用（`git stash apply`）するジョブを計画する（T014）。
    pub(crate) fn plan_stash_apply(&mut self, stash_ref: &str, enabled: bool) -> WritePlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if !validate_stash_ref(stash_ref) {
            return WritePlan::Notice(NOTICE_I422, I422_TEXT);
        }
        let repo_root = st.repo_root.clone();
        self.dispatch_write(
            repo_root,
            GitWriteOp::StashApply {
                stash_ref: stash_ref.to_string(),
            },
        )
    }

    /// 指定 Stash をポップ（`git stash pop`）するジョブを計画する（T014）。
    pub(crate) fn plan_stash_pop(&mut self, stash_ref: &str, enabled: bool) -> WritePlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return WritePlan::Notice(id, text),
        };
        if self.is_write_busy() {
            return WritePlan::Notice(NOTICE_I421, I421_TEXT);
        }
        if !validate_stash_ref(stash_ref) {
            return WritePlan::Notice(NOTICE_I422, I422_TEXT);
        }
        let repo_root = st.repo_root.clone();
        self.dispatch_write(
            repo_root,
            GitWriteOp::StashPop {
                stash_ref: stash_ref.to_string(),
            },
        )
    }

    /// Stash 削除確認ダイアログ（C-012）開始時の検証と保留対象記録を行う（T014）。
    pub(crate) fn begin_stash_drop_confirm(
        &mut self,
        stash_ref: String,
        message: String,
        enabled: bool,
    ) -> Result<(String, String), (&'static str, &'static str)> {
        self.check_ready_with(enabled)?;
        if self.is_write_busy() {
            return Err((NOTICE_I421, I421_TEXT));
        }
        if !validate_stash_ref(&stash_ref) {
            return Err((NOTICE_I422, I422_TEXT));
        }
        self.pending_stash_drop = Some((stash_ref.clone(), message.clone()));
        Ok((stash_ref, message))
    }

    /// C-012 承認時に保留中の Stash 削除ジョブを生成する（T014）。
    pub(crate) fn confirm_stash_drop(&mut self, enabled: bool) -> Option<WritePlan> {
        let (stash_ref, _message) = self.pending_stash_drop.take()?;
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return Some(WritePlan::Notice(id, text)),
        };
        if self.is_write_busy() {
            return Some(WritePlan::Notice(NOTICE_I421, I421_TEXT));
        }
        if !validate_stash_ref(&stash_ref) {
            return Some(WritePlan::Notice(NOTICE_I422, I422_TEXT));
        }
        let repo_root = st.repo_root.clone();
        Some(self.dispatch_write(repo_root, GitWriteOp::StashDrop { stash_ref }))
    }

    /// C-012 キャンセル時に保留中の Stash 削除対象を破棄する（T014）。
    pub(crate) fn cancel_stash_drop(&mut self) {
        self.pending_stash_drop = None;
    }

    // ---- ファイル履歴・コミット差分・Blame 状態機械（T016・T018 / US3・US4 / 単位 #24）----

    /// 通常タブまたは仮想 Git ビュータブから追跡対象 `(source_path, repo_rel)` を解決する。
    fn resolve_tracked_target(
        &self,
        tab: Option<&Tab>,
        paths: &dyn Paths,
    ) -> Option<(PathBuf, String)> {
        let st = self.status.as_ref()?;
        let ws = self.ws_root.as_deref()?;
        let tab = tab?;

        if let Some(diff) = &tab.diff_view {
            if diff.repo_rel.is_empty() {
                return None;
            }
            if let Some(ws_rel) = rel_under(&diff.source_path, ws, paths)
                && matches!(
                    st.file_status(&ws_rel),
                    Some(FileStatus::Untracked | FileStatus::Ignored)
                )
            {
                return None;
            }
            return Some((diff.source_path.clone(), diff.repo_rel.clone()));
        }

        let file_path = tab.path.as_deref()?;
        let ws_rel = rel_under(file_path, ws, paths)?;
        if ws_rel.is_empty() {
            return None;
        }
        if matches!(
            st.file_status(&ws_rel),
            Some(FileStatus::Untracked | FileStatus::Ignored)
        ) {
            return None;
        }
        let repo_rel = st.repo_rel_for_ws_rel(&ws_rel);
        Some((file_path.to_path_buf(), repo_rel))
    }

    /// オンデマンドのファイル履歴表示（`Ctrl+Alt+H`）を計画する（T016）。
    pub(crate) fn plan_file_history(
        &mut self,
        tab: Option<&Tab>,
        enabled: bool,
        paths: &dyn Paths,
    ) -> UnifiedPlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return UnifiedPlan::Notice(id, text),
        };
        if st.branch.initial {
            return UnifiedPlan::Notice(NOTICE_I433, I433_TEXT);
        }
        let Some((source_path, repo_rel)) = self.resolve_tracked_target(tab, paths) else {
            return UnifiedPlan::Notice(NOTICE_I433, I433_TEXT);
        };
        let repo_root = st.repo_root.clone();
        let (req, cancel) = self.arm_unified_slot();
        UnifiedPlan::Dispatch(Job::GitFileHistory {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            repo_rel,
            source_path,
            cancel,
        })
    }

    /// `Notify::GitFileHistory` の世代・要求 ID を照合して履歴タブ表示データへ変換する（T016）。
    pub(crate) fn on_file_history_done(
        &mut self,
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        result: Result<(Vec<FileLogEntry>, bool), GitError>,
    ) -> Option<HistoryOutcome> {
        if !self.take_matching_unified(req, repo_gen) {
            return None;
        }
        self.runner_calls = self.runner_calls.saturating_add(1);

        match result {
            Ok((entries, _)) if entries.is_empty() => {
                Some(HistoryOutcome::Notice(NOTICE_I433, I433_TEXT))
            }
            Ok((entries, truncated)) => {
                let (text, line_oids) = format_file_history(&repo_rel, &entries, truncated);
                self.history_opens_completed = self.history_opens_completed.saturating_add(1);
                Some(HistoryOutcome::OpenHistory {
                    source_path,
                    repo_rel,
                    text,
                    line_oids,
                    truncated,
                })
            }
            Err(GitError::Cancelled) => None,
            Err(_) => Some(HistoryOutcome::Notice(NOTICE_I433, I433_TEXT)),
        }
    }

    /// オンデマンドのファイル Blame 表示（`Ctrl+Alt+B`）を計画する（T018）。
    pub(crate) fn plan_blame(
        &mut self,
        tab: Option<&Tab>,
        enabled: bool,
        paths: &dyn Paths,
    ) -> UnifiedPlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return UnifiedPlan::Notice(id, text),
        };
        if st.branch.initial {
            return UnifiedPlan::Notice(NOTICE_I434, I434_TEXT);
        }
        let Some(tab_ref) = tab else {
            return UnifiedPlan::Notice(NOTICE_I434, I434_TEXT);
        };
        let target_line = if let Some(diff) = &tab_ref.diff_view {
            if diff.scope == DiffScope::Blame {
                tab_ref.editor.cursor_line_col().0
            } else {
                0
            }
        } else {
            if tab_ref.path.is_none() {
                return UnifiedPlan::Notice(NOTICE_I434, I434_TEXT);
            }
            if tab_ref.editor.buffer.len() > MAX_DIFF_FILE_BYTES {
                return UnifiedPlan::Notice(NOTICE_I407, I407_TEXT);
            }
            tab_ref.editor.cursor_line_col().0
        };
        let Some((source_path, repo_rel)) = self.resolve_tracked_target(Some(tab_ref), paths)
        else {
            return UnifiedPlan::Notice(NOTICE_I434, I434_TEXT);
        };
        let repo_root = st.repo_root.clone();
        let (req, cancel) = self.arm_unified_slot();
        UnifiedPlan::Dispatch(Job::GitBlame {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            repo_rel,
            source_path,
            target_line,
            cancel,
        })
    }

    /// `Notify::GitBlame` の世代・要求 ID を照合して Blame タブ表示データへ変換する（T018）。
    pub(crate) fn on_blame_done(
        &mut self,
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        target_line: usize,
        result: Result<(Vec<BlameLine>, bool), GitError>,
    ) -> Option<BlameOutcome> {
        if !self.take_matching_unified(req, repo_gen) {
            return None;
        }
        self.runner_calls = self.runner_calls.saturating_add(1);

        match result {
            Ok((lines, _)) if lines.is_empty() => {
                Some(BlameOutcome::Notice(NOTICE_I434, I434_TEXT))
            }
            Ok((lines, truncated)) => {
                let clamped_target = target_line.min(lines.len().saturating_sub(1));
                let (text, line_oids) = format_blame(&lines, truncated);
                self.history_opens_completed = self.history_opens_completed.saturating_add(1);
                Some(BlameOutcome::OpenBlame {
                    source_path,
                    repo_rel,
                    text,
                    line_oids,
                    target_line: clamped_target,
                    truncated,
                })
            }
            Err(GitError::Cancelled) => None,
            Err(_) => Some(BlameOutcome::Notice(NOTICE_I434, I434_TEXT)),
        }
    }

    /// 履歴・Blame タブからの指定コミット差分表示（`Job::GitShowCommitDiff`）を計画する（T016）。
    pub(crate) fn plan_commit_diff(
        &mut self,
        source_path: PathBuf,
        repo_rel: String,
        oid: CommitOid,
        enabled: bool,
    ) -> UnifiedPlan {
        let st = match self.check_ready_with(enabled) {
            Ok(st) => st,
            Err((id, text)) => return UnifiedPlan::Notice(id, text),
        };
        if oid.is_empty() {
            return UnifiedPlan::Notice(NOTICE_I435, I435_TEXT);
        }
        if repo_rel.is_empty() {
            return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
        }
        let repo_root = st.repo_root.clone();
        let (req, cancel) = self.arm_unified_slot();
        UnifiedPlan::Dispatch(Job::GitShowCommitDiff {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            repo_rel,
            source_path,
            oid,
            cancel,
        })
    }

    /// 測定用プローブ `GitProbe`（既存呼び出し互換、全 23 フィールド、パス・内容は一切含めない：原則 V）を生成する。
    #[cfg(test)]
    pub(crate) fn probe(&self, enabled: bool, active_tab: Option<TabId>) -> GitProbe {
        self.build_probe(enabled, active_tab, None)
    }

    /// アクティブタブの仮想差分情報を含めた測定用プローブ `GitProbe`（全 23 フィールド）を生成する。
    pub(crate) fn probe_for_tab(&self, enabled: bool, active_tab: Option<&Tab>) -> GitProbe {
        self.build_probe(
            enabled,
            active_tab.map(|t| t.id),
            active_tab.and_then(|t| t.diff_view.as_ref()),
        )
    }

    fn build_probe(
        &self,
        enabled: bool,
        active_tab: Option<TabId>,
        diff_view: Option<&DiffTabData>,
    ) -> GitProbe {
        let active_status = if enabled { self.status.as_ref() } else { None };
        let (
            active,
            branch,
            detached,
            initial,
            operation,
            dirty_count,
            ahead,
            behind,
            status_text,
            tree_marked,
        ) = match active_status {
            Some(st) => (
                true,
                st.branch.name.clone(),
                st.branch.detached,
                st.branch.initial,
                st.branch.operation.probe_name(),
                st.dirty_count,
                st.branch.ahead,
                st.branch.behind,
                format_status_bar(&st.branch, st.dirty_count),
                st.tree_marked_count(),
            ),
            None => (
                false,
                String::new(),
                false,
                false,
                RepoOperation::None.probe_name(),
                0,
                0,
                0,
                String::new(),
                0,
            ),
        };

        let hunks_slice = if enabled {
            active_tab.map_or(&[][..], |t| self.hunks_for(t))
        } else {
            &[]
        };
        let mut hunk_added = 0usize;
        let mut hunk_modified = 0usize;
        let mut hunk_deleted = 0usize;
        for h in hunks_slice {
            match h.kind {
                HunkKind::Added => hunk_added += 1,
                HunkKind::Modified => hunk_modified += 1,
                HunkKind::Deleted => hunk_deleted += 1,
            }
        }

        let (active_is_diff, diff_hunk_count, diff_truncated, active_git_view) = match diff_view {
            Some(d) => (
                true,
                d.hunk_lines.len(),
                d.truncated,
                d.scope.probe_view_name(),
            ),
            None => (false, 0, false, "none"),
        };
        let active_conflict_count = if enabled {
            active_tab.map_or(0, |t| self.conflicts_for_tab(t).len())
        } else {
            0
        };

        let (staged_count, unstaged_count, conflict_count) = match active_status {
            Some(st) => (st.staged_count(), st.unstaged_count(), st.conflict_count()),
            None => (0, 0, 0),
        };

        GitProbe {
            enabled,
            active,
            branch,
            detached,
            initial,
            operation,
            dirty_count,
            ahead,
            behind,
            status_text,
            tree_marked,
            hunks: hunks_slice.len(),
            hunk_added,
            hunk_modified,
            hunk_deleted,
            refreshes: self.refreshes,
            diff_runs: self.diff_runs,
            runner_calls: self.runner_calls,
            active_is_diff,
            diff_hunk_count,
            diff_truncated,
            active_conflict_count,
            discard_completed_count: self.discard_completed_count,
            sidebar_sc: false,
            sc_focused: false,
            sc_input_focused: false,
            staged_count,
            unstaged_count,
            conflict_count,
            commit_chars: 0,
            commits_completed: self.commits_completed,
            stage_ops_completed: self.stage_ops_completed,
            branch_switches_completed: self.branch_switches_completed,
            branch_picker_open: false,
            branch_picker_count: 0,
            branch_picker_can_create: false,
            branch_picker_invalid: false,
            status_git_rect: (0.0, 0.0, 0.0, 0.0),
            remote_ops_completed: self.remote_ops_completed,
            remote_busy: self.remote_busy,
            stash_ops_completed: self.stash_ops_completed,
            stash_picker_open: false,
            stash_picker_count: 0,
            stash_picker_can_save: false,
            history_opens_completed: self.history_opens_completed,
            active_git_view,
        }
    }
}

/// バッファの 1 行がコンフリクトマーカー候補か（チャンク内ならゼロアロケーション O(1) で判定）。
fn buffer_line_might_be_conflict_marker(buf: &Buffer, line: usize) -> bool {
    if line >= buf.line_count() {
        return false;
    }
    let slice = buf.line_text(line);
    if slice.len_bytes() < 7 {
        return false;
    }
    if !matches!(slice.byte(0), b'<' | b'|' | b'=' | b'>') {
        return false;
    }
    if let Some(s) = slice.as_str() {
        line_might_be_conflict_marker(s)
    } else {
        line_might_be_conflict_marker(&slice.to_string())
    }
}

/// `ws_root` へ `/` または `\` 区切りの `ws_rel` を安全に結合する。
fn join_ws_rel(ws_root: &Path, ws_rel: &str) -> PathBuf {
    let mut path = ws_root.to_path_buf();
    for part in ws_rel.split(['/', '\\']) {
        if !part.is_empty() {
            path.push(part);
        }
    }
    path
}

/// サブフォルダワークスペース時の `StageAll` / `UnstageAll` 用スコープ相対パスを返す。
fn ws_scope_rel(st: &RepoStatus) -> Option<String> {
    let trimmed = st.ws_prefix.trim_end_matches('/');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 指定セクション内で `ws_rel` に一致する `ChangeEntry` の元の `repo_rel` を返す。
fn find_change_repo_rel(st: &RepoStatus, section: ChangeSection, ws_rel: &str) -> Option<String> {
    let norm = RepoStatus::normalize_rel(ws_rel);
    if norm.is_empty() {
        return None;
    }
    st.changes
        .iter()
        .find(|c| c.section == section && RepoStatus::normalize_rel(&c.ws_rel) == norm)
        .map(|c| c.repo_rel.clone())
}

/// 指定のワークスペース相対パスが競合セクションに含まれるか。
fn has_conflict_ws_rel(st: &RepoStatus, ws_rel: &str) -> bool {
    let norm = RepoStatus::normalize_rel(ws_rel);
    !norm.is_empty()
        && st.changes.iter().any(|c| {
            c.section == ChangeSection::Conflict && RepoStatus::normalize_rel(&c.ws_rel) == norm
        })
}

/// パス区切り文字（`/` / `\`）をプラットフォーム標準へ揃える。
fn canon_separators(p: &Path) -> PathBuf {
    p.components().collect()
}

/// `path` が `root` と同一またはその配下にあれば、`/` 区切りの相対パス（元の大文字小文字を保持）を返す。
/// Windows の大文字小文字非区別・`\\?\` 接頭辞の違いを `Paths::same_path` で吸収する。
fn rel_under(path: &Path, root: &Path, paths: &dyn Paths) -> Option<String> {
    let p = canon_separators(path);
    let r = canon_separators(root);
    let ancestor = p.ancestors().find(|a| paths.same_path(a, &r))?;
    let rest = p.strip_prefix(ancestor).ok()?;
    let mut out = String::new();
    for comp in rest.components() {
        if let Component::Normal(seg) = comp {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(&seg.to_string_lossy());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use ulide_core::git::{BranchInfo, DirStatus, FileStatus};
    use ulide_platform::fake::FakePaths;

    fn sample_status(repo_root: &str, git_dir: &str, ws_prefix: &str) -> RepoStatus {
        let mut files = HashMap::new();
        files.insert("src/main.rs".to_string(), FileStatus::Modified);
        files.insert("src/new.rs".to_string(), FileStatus::Added);
        files.insert("notes.txt".to_string(), FileStatus::Untracked);
        files.insert("target/out.log".to_string(), FileStatus::Ignored);

        let mut dirs = HashMap::new();
        dirs.insert(String::new(), DirStatus::Changed);
        dirs.insert("src".to_string(), DirStatus::Changed);

        let repo_rel = |rel: &str| format!("{ws_prefix}{rel}");
        let changes = vec![
            ChangeEntry {
                section: ChangeSection::Staged,
                kind: ChangeKind::Added,
                repo_rel: repo_rel("src/new.rs"),
                ws_rel: "src/new.rs".to_string(),
                is_dir: false,
                tracked_in_head: false,
            },
            ChangeEntry {
                section: ChangeSection::Unstaged,
                kind: ChangeKind::Untracked,
                repo_rel: repo_rel("notes.txt"),
                ws_rel: "notes.txt".to_string(),
                is_dir: false,
                tracked_in_head: false,
            },
            ChangeEntry {
                section: ChangeSection::Unstaged,
                kind: ChangeKind::Modified,
                repo_rel: repo_rel("src/main.rs"),
                ws_rel: "src/main.rs".to_string(),
                is_dir: false,
                tracked_in_head: true,
            },
        ];

        RepoStatus {
            repo_root: PathBuf::from(repo_root),
            git_dir: PathBuf::from(git_dir),
            ws_prefix: ws_prefix.to_string(),
            branch: BranchInfo {
                name: "main".to_string(),
                detached: false,
                initial: false,
                ahead: 2,
                behind: 1,
                operation: RepoOperation::None,
            },
            dirty_count: 3,
            files,
            dirs,
            untracked_dirs: Vec::new(),
            ignored_dirs: vec!["target/".to_string()],
            changes,
            truncated: false,
        }
    }

    #[test]
    fn timer_id_is_distinct_from_all_existing_timers() {
        let existing = [
            ulide_ui::editor_view::AUTOSCROLL_TIMER,
            ulide_ui::NOTICE_TIMER,
            ulide_ui::editor_view::TIMER_SYNTAX,
            crate::recovery_flow::TIMER_SNAPSHOT,
            ulide_ui::FIND_TIMER,
            ulide_ui::TERMINAL_FRAME_TIMER,
        ];
        assert!(!existing.contains(&TIMER_GIT_REFRESH));
        assert_eq!(TIMER_GIT_REFRESH, 7);
        assert_eq!(GIT_DEBOUNCE_MS, 200);
    }

    #[test]
    fn initial_state_has_zero_activity_and_clean_probe() {
        let flow = GitFlow::new();
        assert!(flow.status().is_none());
        assert_eq!(flow.availability(), GitAvailability::Idle);
        assert_eq!(flow.repo_gen(), 0);
        assert_eq!(flow.status_git(), StatusGit::default());
        assert!(flow.hunks_for(TabId(1)).is_empty());

        let probe = flow.probe(true, Some(TabId(1)));
        assert_eq!(
            probe,
            GitProbe {
                enabled: true,
                active: false,
                branch: String::new(),
                detached: false,
                initial: false,
                operation: "none",
                dirty_count: 0,
                ahead: 0,
                behind: 0,
                status_text: String::new(),
                tree_marked: 0,
                hunks: 0,
                hunk_added: 0,
                hunk_modified: 0,
                hunk_deleted: 0,
                refreshes: 0,
                diff_runs: 0,
                runner_calls: 0,
                active_is_diff: false,
                diff_hunk_count: 0,
                diff_truncated: false,
                active_conflict_count: 0,
                discard_completed_count: 0,
                sidebar_sc: false,
                sc_focused: false,
                sc_input_focused: false,
                staged_count: 0,
                unstaged_count: 0,
                conflict_count: 0,
                commit_chars: 0,
                commits_completed: 0,
                stage_ops_completed: 0,
                branch_switches_completed: 0,
                branch_picker_open: false,
                branch_picker_count: 0,
                branch_picker_can_create: false,
                branch_picker_invalid: false,
                status_git_rect: (0.0, 0.0, 0.0, 0.0),
                remote_ops_completed: 0,
                remote_busy: false,
                stash_ops_completed: 0,
                stash_picker_open: false,
                stash_picker_count: 0,
                stash_picker_can_save: false,
                history_opens_completed: 0,
                active_git_view: "none",
            }
        );
    }

    #[test]
    fn workspace_open_ready_updates_status_git_and_probe() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let ws = PathBuf::from(r"C:\work\repo");

        let req = flow
            .reset_workspace(Some(ws.clone()), true)
            .expect("initial status request");
        assert_eq!(req.repo_gen, 1);
        assert_eq!(req.ws_root, ws);
        assert!(!req.manual);
        assert!(req.known_repo.is_none());
        assert!(!req.cancel.load(Ordering::Relaxed));

        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let upd = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );
        assert_eq!(
            upd,
            GitStatusUpdate::Updated {
                repaint_tree: true,
                repaint_editor: false,
                status_git: StatusGit {
                    text: "main *3 ↑2 ↓1".to_string(),
                    has_conflict: false,
                },
                need_diff: true,
                git_dir_external: None,
                notice: None,
                retrigger: false,
                retrigger_manual: false,
            }
        );
        assert_eq!(flow.availability(), GitAvailability::Active);
        assert!(flow.external_git_dir(&paths).is_none());

        let probe = flow.probe(true, None);
        assert!(probe.enabled);
        assert!(probe.active);
        assert_eq!(probe.branch, "main");
        assert!(!probe.detached);
        assert!(!probe.initial);
        assert_eq!(probe.operation, "none");
        assert_eq!(probe.dirty_count, 3);
        assert_eq!(probe.ahead, 2);
        assert_eq!(probe.behind, 1);
        assert_eq!(probe.status_text, "main *3 ↑2 ↓1");
        assert_eq!(probe.tree_marked, 3);
        assert_eq!(probe.refreshes, 1);
        assert_eq!(probe.diff_runs, 0);
        assert_eq!(probe.runner_calls, 2);
    }

    #[test]
    fn coalesces_in_flight_requests_and_retriggers_preserving_manual_flag() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let req1 = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("first req");

        // 自動更新と手動更新が実行中に重なると Coalesced になり、manual=true が引き継がれる。
        assert!(matches!(
            flow.request_refresh(false, true),
            RefreshAction::Coalesced
        ));
        assert!(matches!(
            flow.request_refresh(true, true),
            RefreshAction::Coalesced
        ));

        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let upd = flow.on_status_done(
            req1.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );
        assert!(matches!(
            upd,
            GitStatusUpdate::Updated {
                retrigger: true,
                retrigger_manual: true,
                ..
            }
        ));

        // 再発行時は manual=true なので known_repo は None（rev-parse から取り直す）。
        let RefreshAction::Dispatch(req2) = flow.request_refresh(true, true) else {
            panic!("expected Dispatch");
        };
        assert!(req2.manual);
        assert!(req2.known_repo.is_none());
        assert_ne!(req1.req, req2.req);

        // 完了後の自動更新は known_repo をキャッシュ再利用する。
        let st2 = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let upd2 = flow.on_status_done(
            req2.repo_gen,
            true,
            GitStatusOutcome::Ready(Box::new(st2)),
            2,
            &paths,
        );
        assert!(matches!(
            upd2,
            GitStatusUpdate::Updated {
                retrigger: false,
                retrigger_manual: false,
                ..
            }
        ));
        let RefreshAction::Dispatch(req3) = flow.request_refresh(false, true) else {
            panic!("expected Dispatch with cached repo");
        };
        assert!(!req3.manual);
        assert_eq!(
            req3.known_repo,
            Some((
                PathBuf::from(r"C:\work\repo"),
                PathBuf::from(r"C:\work\repo\.git"),
                String::new(),
            ))
        );
    }

    #[test]
    fn stale_repo_gen_is_ignored_while_accounting_runner_calls() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let req1 = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo1")), true)
            .expect("req1");
        let old_cancel = req1.cancel.clone();

        let req2 = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo2")), true)
            .expect("req2");
        assert!(old_cancel.load(Ordering::Relaxed));
        assert!(!req2.cancel.load(Ordering::Relaxed));
        assert_eq!(req2.repo_gen, req1.repo_gen + 1);

        let st1 = sample_status(r"C:\work\repo1", r"C:\work\repo1\.git", "");
        let res = flow.on_status_done(
            req1.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st1)),
            2,
            &paths,
        );
        assert_eq!(res, GitStatusUpdate::Ignored);
        assert!(flow.status().is_none());
        assert_eq!(flow.probe(true, None).runner_calls, 2);
        assert_eq!(flow.probe(true, None).refreshes, 0);
    }

    #[test]
    fn not_a_repo_not_installed_and_disabled_emit_notices_only_on_manual() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();

        // 無効設定：ワークスペースを開いても要求 0 回、自動更新なし、手動更新は I-403。
        assert!(
            flow.reset_workspace(Some(PathBuf::from(r"C:\work\repo")), false)
                .is_none()
        );
        assert_eq!(flow.availability(), GitAvailability::Disabled);
        assert!(matches!(
            flow.request_refresh(false, false),
            RefreshAction::None
        ));
        assert!(matches!(
            flow.request_refresh(true, false),
            RefreshAction::Notice(NOTICE_I403, I403_TEXT)
        ));
        assert!(!flow.should_arm_debounce(false, false));

        // 非 Git：自動取得では通知なし、以降通常の自動更新もスキップ、手動更新は I-404。
        let req = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\plain")), true)
            .expect("probe");
        let upd = flow.on_status_done(req.repo_gen, false, GitStatusOutcome::NotARepo, 1, &paths);
        assert_eq!(
            upd,
            GitStatusUpdate::Updated {
                repaint_tree: false,
                repaint_editor: false,
                status_git: StatusGit::default(),
                need_diff: false,
                git_dir_external: None,
                notice: None,
                retrigger: false,
                retrigger_manual: false,
            }
        );
        assert_eq!(flow.availability(), GitAvailability::NotARepo);
        assert!(matches!(
            flow.request_refresh(false, true),
            RefreshAction::None
        ));
        assert!(!flow.should_arm_debounce(true, false));

        // 非 Git で .git 変化（git init 等）を検知したらデバウンス経由で再検出できる。
        assert!(flow.should_arm_debounce(true, true));
        assert!(flow.is_debounce_armed());
        let RefreshAction::Dispatch(reprobe) = flow.on_debounce_timer(true) else {
            panic!("expected reprobe dispatch after .git event");
        };
        assert!(!reprobe.manual);
        assert!(reprobe.known_repo.is_none());
        let _ = flow.on_status_done(
            reprobe.repo_gen,
            false,
            GitStatusOutcome::NotARepo,
            1,
            &paths,
        );

        // 非 Git の手動更新 → I-404。
        let RefreshAction::Dispatch(manual_req) = flow.request_refresh(true, true) else {
            panic!("expected manual dispatch");
        };
        let upd = flow.on_status_done(
            manual_req.repo_gen,
            true,
            GitStatusOutcome::NotARepo,
            1,
            &paths,
        );
        assert!(matches!(
            upd,
            GitStatusUpdate::Updated {
                notice: Some((NOTICE_I404, I404_TEXT)),
                ..
            }
        ));

        // Git 未導入：自動は通知なし、手動は I-401。
        let req = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("probe");
        let upd = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::NotInstalled,
            1,
            &paths,
        );
        assert!(matches!(upd, GitStatusUpdate::Updated { notice: None, .. }));
        assert_eq!(flow.availability(), GitAvailability::NotInstalled);
        assert!(matches!(
            flow.request_refresh(false, true),
            RefreshAction::None
        ));
        let RefreshAction::Dispatch(manual_req) = flow.request_refresh(true, true) else {
            panic!("expected manual dispatch for NotInstalled");
        };
        let upd = flow.on_status_done(
            manual_req.repo_gen,
            true,
            GitStatusOutcome::NotInstalled,
            1,
            &paths,
        );
        assert!(matches!(
            upd,
            GitStatusUpdate::Updated {
                notice: Some((NOTICE_I401, I401_TEXT)),
                ..
            }
        ));
    }

    #[test]
    fn transient_failure_keeps_previous_status_without_flicker() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let req = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("req");
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let _ = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );

        let RefreshAction::Dispatch(req2) = flow.request_refresh(false, true) else {
            panic!("expected dispatch");
        };
        let upd = flow.on_status_done(req2.repo_gen, false, GitStatusOutcome::TimedOut, 1, &paths);
        assert_eq!(
            upd,
            GitStatusUpdate::Updated {
                repaint_tree: false,
                repaint_editor: false,
                status_git: StatusGit {
                    text: "main *3 ↑2 ↓1".to_string(),
                    has_conflict: false,
                },
                need_diff: false,
                git_dir_external: None,
                notice: None,
                retrigger: false,
                retrigger_manual: false,
            }
        );
        assert!(flow.status().is_some());
        assert_eq!(flow.availability(), GitAvailability::Active);
    }

    #[test]
    fn subfolder_workspace_reports_external_git_dir_and_prefixed_repo_rel() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let ws = PathBuf::from(r"C:\work\repo\sub");
        let req = flow.reset_workspace(Some(ws), true).expect("req");

        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "sub/");
        let upd = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );
        assert!(matches!(
            upd,
            GitStatusUpdate::Updated {
                git_dir_external: Some(ref p),
                ..
            } if p == Path::new(r"C:\work\repo\.git")
        ));
        assert_eq!(
            flow.external_git_dir(&paths),
            Some(Path::new(r"C:\work\repo\.git"))
        );

        let diff_req = flow
            .plan_diff(
                TabId(1),
                Some(Path::new(r"c:\WORK\repo\sub\src\Main.rs")),
                1,
                128,
                &paths,
            )
            .expect("modified file inside subfolder needs diff");
        assert_eq!(diff_req.repo_root, PathBuf::from(r"C:\work\repo"));
        assert_eq!(diff_req.repo_rel, "sub/src/Main.rs");

        // リポジトリ内でもワークスペース外のファイルはスキップする。
        assert!(
            flow.plan_diff(
                TabId(2),
                Some(Path::new(r"C:\work\repo\other.rs")),
                1,
                64,
                &paths,
            )
            .is_none()
        );
    }

    #[test]
    fn plan_diff_skips_clean_untracked_ignored_untitled_outside_and_large_files() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let req = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("req");
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let _ = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );

        // 無題タブ
        assert!(flow.plan_diff(TabId(1), None, 1, 10, &paths).is_none());
        // クリーンファイル
        assert!(
            flow.plan_diff(
                TabId(2),
                Some(Path::new(r"C:\work\repo\src\clean.rs")),
                1,
                10,
                &paths,
            )
            .is_none()
        );
        // 未追跡ファイル
        assert!(
            flow.plan_diff(
                TabId(3),
                Some(Path::new(r"C:\work\repo\notes.txt")),
                1,
                10,
                &paths,
            )
            .is_none()
        );
        // 無視ファイル
        assert!(
            flow.plan_diff(
                TabId(4),
                Some(Path::new(r"C:\work\repo\target\out.log")),
                1,
                10,
                &paths,
            )
            .is_none()
        );
        // ワークスペース外（前方文字列が似た別フォルダ）
        assert!(
            flow.plan_diff(
                TabId(5),
                Some(Path::new(r"C:\work\repo2\src\main.rs")),
                1,
                10,
                &paths,
            )
            .is_none()
        );
        // 10 MB 超
        assert!(
            flow.plan_diff(
                TabId(6),
                Some(Path::new(r"C:\work\repo\src\main.rs")),
                1,
                MAX_DIFF_FILE_BYTES + 1,
                &paths,
            )
            .is_none()
        );
    }

    #[test]
    fn diff_caching_shifting_jumping_cleanup_and_cancel_all() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let req = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("req");
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let _ = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );

        let file = Path::new(r"C:\work\repo\src\main.rs");
        let diff1 = flow
            .plan_diff(TabId(1), Some(file), 10, 500, &paths)
            .expect("first diff");
        assert_eq!(diff1.repo_rel, "src/main.rs");
        // 同じ (tab, doc_rev) が進行中なら重複発行しない。
        assert!(
            flow.plan_diff(TabId(1), Some(file), 10, 500, &paths)
                .is_none()
        );

        let hunks = vec![
            DiffHunk {
                kind: HunkKind::Added,
                start: 2,
                count: 2,
            },
            DiffHunk {
                kind: HunkKind::Modified,
                start: 10,
                count: 1,
            },
            DiffHunk {
                kind: HunkKind::Deleted,
                start: 15,
                count: 0,
            },
        ];
        assert!(flow.on_diff_done(diff1.repo_gen, TabId(1), 10, Some(hunks), 1));
        assert_eq!(flow.hunks_for(TabId(1)).len(), 3);

        // キャッシュ一致（同一 status_rev・doc_rev）なら再実行しない。
        assert!(
            flow.plan_diff(TabId(1), Some(file), 10, 500, &paths)
                .is_none()
        );

        // プローブのハンク種別カウントを検証。
        let probe = flow.probe(true, Some(TabId(1)));
        assert_eq!(probe.hunks, 3);
        assert_eq!(probe.hunk_added, 1);
        assert_eq!(probe.hunk_modified, 1);
        assert_eq!(probe.hunk_deleted, 1);
        assert_eq!(probe.diff_runs, 1);
        assert_eq!(probe.runner_calls, 3);

        // ジャンプと循環。
        assert_eq!(flow.jump_change(TabId(1), 0, true), Some(2));
        assert_eq!(flow.jump_change(TabId(1), 2, true), Some(10));
        assert_eq!(flow.jump_change(TabId(1), 10, true), Some(14));
        assert_eq!(flow.jump_change(TabId(1), 14, true), Some(2));
        assert_eq!(flow.jump_change(TabId(1), 2, false), Some(14));
        assert_eq!(flow.jump_change(TabId(99), 0, true), None);

        // 編集追従（delta == 0 は無反応、delta != 0 は後続ハンクをシフト）。
        assert!(!flow.on_tab_edited(TabId(1), 5, 0));
        assert!(flow.on_tab_edited(TabId(1), 5, 3));
        assert_eq!(flow.hunks_for(TabId(1))[0].start, 2);
        assert_eq!(flow.hunks_for(TabId(1))[1].start, 13);
        assert_eq!(flow.hunks_for(TabId(1))[2].start, 18);

        // 保存で doc_rev が進めば再計算を要求する。
        let diff2 = flow
            .plan_diff(TabId(1), Some(file), 11, 520, &paths)
            .expect("new doc_rev requires diff");
        assert!(flow.on_diff_done(diff2.repo_gen, TabId(1), 11, Some(vec![]), 1));
        assert!(flow.hunks_for(TabId(1)).is_empty());

        // クリーン化した状態が届いたらキャッシュが破棄され repaint_editor=true になる。
        let diff3 = flow
            .plan_diff(TabId(1), Some(file), 12, 520, &paths)
            .expect("re-populate");
        assert!(flow.on_diff_done(
            diff3.repo_gen,
            TabId(1),
            12,
            Some(vec![DiffHunk {
                kind: HunkKind::Added,
                start: 0,
                count: 1,
            }]),
            1,
        ));
        let RefreshAction::Dispatch(st_req) = flow.request_refresh(false, true) else {
            panic!("expected refresh");
        };
        let mut clean = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        clean.files.clear();
        clean.dirs.clear();
        clean.changes.clear();
        clean.dirty_count = 0;
        let upd = flow.on_status_done(
            st_req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(clean)),
            1,
            &paths,
        );
        assert!(matches!(
            upd,
            GitStatusUpdate::Updated {
                repaint_editor: true,
                ..
            }
        ));
        assert!(flow.hunks_for(TabId(1)).is_empty());

        // cancel_all で全クリア・世代更新・キャンセルフラグ有効化。
        let prev_gen = flow.repo_gen();
        let cancel_before = flow.cancel.clone();
        flow.cancel_all();
        assert!(cancel_before.load(Ordering::Relaxed));
        assert_eq!(flow.repo_gen(), prev_gen + 1);
        assert!(flow.status().is_none());
        assert!(flow.hunks_for(TabId(1)).is_empty());
        assert_eq!(flow.availability(), GitAvailability::Idle);
    }

    #[test]
    fn initial_commit_repo_skips_diff_and_marks_probe_initial() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let req = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\init")), true)
            .expect("req");
        let mut st = sample_status(r"C:\work\init", r"C:\work\init\.git", "");
        st.branch.initial = true;
        st.branch.ahead = 0;
        st.branch.behind = 0;

        let upd = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );
        assert!(matches!(
            upd,
            GitStatusUpdate::Updated {
                need_diff: false,
                ..
            }
        ));
        assert!(
            flow.plan_diff(
                TabId(1),
                Some(Path::new(r"C:\work\init\src\new.rs")),
                1,
                32,
                &paths,
            )
            .is_none()
        );
        let probe = flow.probe(true, Some(TabId(1)));
        assert!(probe.initial);
        assert_eq!(probe.hunks, 0);
    }

    #[test]
    fn tab_close_and_invalidate_clear_hunks() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        let req = flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("req");
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let _ = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            &paths,
        );

        let file = Path::new(r"C:\work\repo\src\main.rs");
        let d = flow
            .plan_diff(TabId(7), Some(file), 1, 100, &paths)
            .expect("diff");
        assert!(flow.on_diff_done(
            d.repo_gen,
            TabId(7),
            1,
            Some(vec![DiffHunk {
                kind: HunkKind::Modified,
                start: 1,
                count: 1,
            }]),
            1,
        ));
        assert_eq!(flow.hunks_for(TabId(7)).len(), 1);

        flow.invalidate_tab(TabId(7));
        assert!(flow.hunks_for(TabId(7)).is_empty());
        // invalidate 後は同一 doc_rev でも再度 plan_diff できる。
        let d2 = flow
            .plan_diff(TabId(7), Some(file), 1, 100, &paths)
            .expect("re-planned after invalidate");
        assert!(flow.on_diff_done(
            d2.repo_gen,
            TabId(7),
            1,
            Some(vec![DiffHunk {
                kind: HunkKind::Added,
                start: 0,
                count: 1,
            }]),
            1,
        ));
        flow.on_tab_closed(TabId(7));
        assert!(flow.hunks_for(TabId(7)).is_empty());
    }

    // ---- 単位 #22（T010・T013・T016）------------------------------------------

    fn make_loaded(path: &str, text: &str) -> Loaded {
        Loaded {
            buffer: Buffer::from_text(text, ulide_core::buffer::Eol::Lf),
            read_only: false,
            baseline: ulide_platform::fs::Baseline::default(),
            final_path: PathBuf::from(path),
        }
    }

    fn make_file_tab(id: u32, path: &str, text: &str) -> Tab {
        Tab::from_loaded(TabId(id), PathBuf::from(path), make_loaded(path, text))
    }

    fn make_diff_tab(id: u32, source: &str, repo_rel: &str, truncated: bool) -> Tab {
        make_diff_tab_scoped(id, source, repo_rel, DiffScope::Head, truncated)
    }

    fn make_diff_tab_scoped(
        id: u32,
        source: &str,
        repo_rel: &str,
        scope: DiffScope,
        truncated: bool,
    ) -> Tab {
        Tab::from_diff(
            TabId(id),
            PathBuf::from(source),
            repo_rel.to_string(),
            scope,
            "@@ -1 +1 @@\n-old\n+new",
            vec![
                DiffLineKind::Hunk,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
            ],
            vec![0],
            truncated,
        )
    }

    fn active_flow_with_status(paths: &FakePaths, st: RepoStatus, ws: &str) -> GitFlow {
        let mut flow = GitFlow::new();
        let req = flow
            .reset_workspace(Some(PathBuf::from(ws)), true)
            .expect("initial status request");
        let _ = flow.on_status_done(
            req.repo_gen,
            false,
            GitStatusOutcome::Ready(Box::new(st)),
            2,
            paths,
        );
        flow
    }

    #[test]
    fn plan_unified_diff_covers_all_branches_and_cancels_previous() {
        let paths = FakePaths::new();
        let mut st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        st.files
            .insert("src/ren.rs".to_string(), FileStatus::Renamed);
        st.files
            .insert("src/conf.rs".to_string(), FileStatus::Conflict);
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");

        // 無効設定 → I-403
        let mut mod_tab = make_file_tab(1, r"C:\work\repo\src\main.rs", "fn main() {}\n");
        assert!(matches!(
            flow.plan_unified_diff(false, &mod_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I403, I403_TEXT)
        ));

        // 通常 Modified（未保存なし）→ Dispatch(scope = Head, warn_unsaved = false)
        let UnifiedPlan::Dispatch(Job::GitDiffUnified {
            req: req1,
            repo_gen: gen1,
            repo_root,
            repo_rel,
            source_path,
            scope,
            warn_unsaved,
            cancel: cancel1,
        }) = flow.plan_unified_diff(true, &mod_tab, &paths)
        else {
            panic!("expected Dispatch for modified file");
        };
        assert_eq!(repo_root, PathBuf::from(r"C:\work\repo"));
        assert_eq!(repo_rel, "src/main.rs");
        assert_eq!(source_path, PathBuf::from(r"C:\work\repo\src\main.rs"));
        assert_eq!(scope, DiffScope::Head);
        assert!(!warn_unsaved);
        assert!(!cancel1.load(Ordering::Relaxed));

        // 未保存編集あり → warn_unsaved = true、前の進行中要求の cancel フラグを立てる
        mod_tab
            .editor
            .apply_replace_range(0, 0, "// dirty\n", std::time::Instant::now())
            .expect("edit");
        assert!(mod_tab.is_dirty());
        let UnifiedPlan::Dispatch(Job::GitDiffUnified {
            req: req2,
            repo_gen: gen2,
            warn_unsaved: warn2,
            cancel: cancel2,
            ..
        }) = flow.plan_unified_diff(true, &mod_tab, &paths)
        else {
            panic!("expected Dispatch for dirty modified file");
        };
        assert!(warn2);
        assert_ne!(req1, req2);
        assert_eq!(gen1, gen2);
        assert!(cancel1.load(Ordering::Relaxed));
        assert!(!cancel2.load(Ordering::Relaxed));

        // Added / Renamed / Conflict も対象
        for (id, p, want_rel) in [
            (2, r"C:\work\repo\src\new.rs", "src/new.rs"),
            (3, r"C:\work\repo\src\ren.rs", "src/ren.rs"),
            (4, r"C:\work\repo\src\conf.rs", "src/conf.rs"),
        ] {
            let t = make_file_tab(id, p, "x");
            assert!(matches!(
                flow.plan_unified_diff(true, &t, &paths),
                UnifiedPlan::Dispatch(Job::GitDiffUnified { ref repo_rel, .. }) if repo_rel == want_rel
            ));
        }

        // 仮想差分タブ上で再実行 → source_path / repo_rel / scope を保って warn_unsaved = false で最新化
        let diff_tab = make_diff_tab_scoped(
            5,
            r"C:\work\repo\src\main.rs",
            "src/main.rs",
            DiffScope::Staged,
            false,
        );
        assert!(matches!(
            flow.plan_unified_diff(true, &diff_tab, &paths),
            UnifiedPlan::Dispatch(Job::GitDiffUnified {
                ref repo_rel,
                ref source_path,
                scope: DiffScope::Staged,
                warn_unsaved: false,
                ..
            }) if repo_rel == "src/main.rs" && source_path == Path::new(r"C:\work\repo\src\main.rs")
        ));

        // 変更なし（クリーン）→ I-405
        let clean_tab = make_file_tab(6, r"C:\work\repo\src\clean.rs", "ok");
        assert!(matches!(
            flow.plan_unified_diff(true, &clean_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I405, I405_TEXT)
        ));

        // 未追跡・無視・無題・ワークスペース外 → I-413
        let untracked = make_file_tab(7, r"C:\work\repo\notes.txt", "u");
        let ignored = make_file_tab(8, r"C:\work\repo\target\out.log", "i");
        let untitled = Tab::new_untitled(TabId(9), 1, ulide_core::buffer::Eol::Lf);
        let outside = make_file_tab(10, r"C:\other\src\main.rs", "o");
        for tab in [&untracked, &ignored, &untitled, &outside] {
            assert!(matches!(
                flow.plan_unified_diff(true, tab, &paths),
                UnifiedPlan::Notice(NOTICE_I413, I413_TEXT)
            ));
        }

        // 10 MB 超 → I-407
        let big_text = "a".repeat(MAX_DIFF_FILE_BYTES + 1);
        let big_tab = make_file_tab(11, r"C:\work\repo\src\main.rs", &big_text);
        assert!(matches!(
            flow.plan_unified_diff(true, &big_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I407, I407_TEXT)
        ));

        // 初期コミット前 → I-413
        let mut init_st = sample_status(r"C:\work\init", r"C:\work\init\.git", "");
        init_st.branch.initial = true;
        let mut init_flow = active_flow_with_status(&paths, init_st, r"C:\work\init");
        let init_tab = make_file_tab(12, r"C:\work\init\src\new.rs", "a");
        assert!(matches!(
            init_flow.plan_unified_diff(true, &init_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I413, I413_TEXT)
        ));

        // 非 Git / ワークスペース未選択 → I-404
        let mut no_git = GitFlow::new();
        assert!(matches!(
            no_git.plan_unified_diff(true, &mod_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I404, I404_TEXT)
        ));
        let probe_req = no_git
            .reset_workspace(Some(PathBuf::from(r"C:\work\plain")), true)
            .expect("req");
        let _ = no_git.on_status_done(
            probe_req.repo_gen,
            false,
            GitStatusOutcome::NotARepo,
            1,
            &paths,
        );
        assert!(matches!(
            no_git.plan_unified_diff(true, &mod_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I404, I404_TEXT)
        ));

        // Git 未導入 → I-401
        let mut not_inst = GitFlow::new();
        let probe_req = not_inst
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("req");
        let _ = not_inst.on_status_done(
            probe_req.repo_gen,
            false,
            GitStatusOutcome::NotInstalled,
            1,
            &paths,
        );
        assert!(matches!(
            not_inst.plan_unified_diff(true, &mod_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I401, I401_TEXT)
        ));
    }

    #[test]
    fn on_unified_diff_done_validates_req_gen_and_maps_all_results() {
        let paths = FakePaths::new();
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");
        let tab = make_file_tab(1, r"C:\work\repo\src\main.rs", "a");

        // 1) 正常テキスト応答（古い req / 世代不一致は破棄される）
        let UnifiedPlan::Dispatch(Job::GitDiffUnified { req, repo_gen, .. }) =
            flow.plan_unified_diff(true, &tab, &paths)
        else {
            panic!("expected Dispatch");
        };
        assert!(
            flow.on_unified_diff_done(
                req + 99,
                repo_gen,
                PathBuf::from(r"C:\work\repo\src\main.rs"),
                "src/main.rs".into(),
                DiffScope::Head,
                false,
                Ok(UnifiedDiff::Empty),
            )
            .is_none()
        );
        assert!(
            flow.on_unified_diff_done(
                req,
                repo_gen + 1,
                PathBuf::from(r"C:\work\repo\src\main.rs"),
                "src/main.rs".into(),
                DiffScope::Head,
                false,
                Ok(UnifiedDiff::Empty),
            )
            .is_none()
        );
        let out = flow.on_unified_diff_done(
            req,
            repo_gen,
            PathBuf::from(r"C:\work\repo\src\main.rs"),
            "src/main.rs".into(),
            DiffScope::Head,
            true,
            Ok(UnifiedDiff::Text {
                text: "@@ -1 +1 @@\n+x".into(),
                line_kinds: vec![DiffLineKind::Hunk, DiffLineKind::Added],
                hunk_lines: vec![0],
                truncated: true,
            }),
        );
        assert_eq!(
            out,
            Some(UnifiedOutcome::OpenDiff {
                source_path: PathBuf::from(r"C:\work\repo\src\main.rs"),
                repo_rel: "src/main.rs".into(),
                scope: DiffScope::Head,
                text: "@@ -1 +1 @@\n+x".into(),
                line_kinds: vec![DiffLineKind::Hunk, DiffLineKind::Added],
                hunk_lines: vec![0],
                truncated: true,
                warn_unsaved: true,
            })
        );

        // 2) Empty → I-405 / Binary → I-407 / TimedOut & Failed → I-412 / Cancelled → None
        let cases: Vec<(Result<UnifiedDiff, GitError>, Option<UnifiedOutcome>)> = vec![
            (
                Ok(UnifiedDiff::Empty),
                Some(UnifiedOutcome::Notice(NOTICE_I405, I405_TEXT)),
            ),
            (
                Ok(UnifiedDiff::Binary),
                Some(UnifiedOutcome::Notice(NOTICE_I407, I407_TEXT)),
            ),
            (
                Err(GitError::TimedOut),
                Some(UnifiedOutcome::Notice(NOTICE_I412, I412_TEXT)),
            ),
            (
                Err(GitError::Failed(128)),
                Some(UnifiedOutcome::Notice(NOTICE_I412, I412_TEXT)),
            ),
            (Err(GitError::Cancelled), None),
        ];
        for (res, expected) in cases {
            let UnifiedPlan::Dispatch(Job::GitDiffUnified { req, repo_gen, .. }) =
                flow.plan_unified_diff(true, &tab, &paths)
            else {
                panic!("expected Dispatch");
            };
            let got = flow.on_unified_diff_done(
                req,
                repo_gen,
                PathBuf::from(r"C:\work\repo\src\main.rs"),
                "src/main.rs".into(),
                DiffScope::Head,
                false,
                res,
            );
            assert_eq!(got, expected);
        }

        // 3) NotInstalled → availability を NotInstalled にして I-401
        let UnifiedPlan::Dispatch(Job::GitDiffUnified { req, repo_gen, .. }) =
            flow.plan_unified_diff(true, &tab, &paths)
        else {
            panic!("expected Dispatch");
        };
        let got = flow.on_unified_diff_done(
            req,
            repo_gen,
            PathBuf::from(r"C:\work\repo\src\main.rs"),
            "src/main.rs".into(),
            DiffScope::Head,
            false,
            Err(GitError::NotInstalled),
        );
        assert_eq!(got, Some(UnifiedOutcome::Notice(NOTICE_I401, I401_TEXT)));
        assert_eq!(flow.availability(), GitAvailability::NotInstalled);
        assert!(matches!(
            flow.plan_unified_diff(true, &tab, &paths),
            UnifiedPlan::Notice(NOTICE_I401, I401_TEXT)
        ));
    }

    #[test]
    fn conflict_cache_skips_normal_edits_and_detects_markers_and_resolution() {
        let mut flow = GitFlow::new();
        let mut tab = make_file_tab(1, r"C:\work\repo\src\a.rs", "line0\nline1\nline2\n");

        // 初回同期：1 回スキャンして 0 件（空 Vec・ヒープ確保 0 B）
        assert!(!flow.sync_conflicts_for_tab(true, &tab));
        assert_eq!(flow.conflict_scans(), 1);
        assert!(flow.conflicts_for_tab(TabId(1)).is_empty());
        assert_eq!(flow.jump_conflict(TabId(1), 0, true), None);
        assert_eq!(flow.conflict_at(TabId(1), 0), None);

        // 同一 revision での再同期は O(1) スキップ
        assert!(!flow.sync_conflicts_for_tab(true, &tab));
        assert_eq!(flow.conflict_scans(), 1);

        // 通常単一行編集（非マーカー）：全行再スキャンしない（O(1) 早期スキップ）
        let line1_start = tab.editor.buffer.line_start(1);
        let out = tab
            .editor
            .apply_replace_range(
                line1_start,
                line1_start,
                "hello ",
                std::time::Instant::now(),
            )
            .expect("single-line edit");
        assert_eq!(out.lines_delta, 0);
        assert!(!flow.on_tab_edited_conflicts(true, &tab, 1, out.lines_delta));
        assert_eq!(flow.conflict_scans(), 1);

        // 通常複数行挿入（<= 16 行、非マーカー）：同じく O(1) 早期スキップ
        let line2_start = tab.editor.buffer.line_start(2);
        let out = tab
            .editor
            .apply_replace_range(
                line2_start,
                line2_start,
                "foo\nbar\nbaz\n",
                std::time::Instant::now(),
            )
            .expect("multi-line normal insert");
        assert_eq!(out.lines_delta, 3);
        assert!(!flow.on_tab_edited_conflicts(true, &tab, 2, out.lines_delta));
        assert_eq!(flow.conflict_scans(), 1);

        // コンフリクトブロック（diff3 形式含む 2 件）を挿入 → 即座にスキャン・検出
        let ins_at = tab.editor.buffer.line_start(1);
        let conflict_text = concat!(
            "<<<<<<< HEAD\n",
            "ours1\n",
            "||||||| base\n",
            "anc1\n",
            "=======\n",
            "theirs1\n",
            ">>>>>>> feat\n",
            "middle\n",
            "<<<<<<< HEAD\n",
            "ours2\n",
            "=======\n",
            "theirs2\n",
            ">>>>>>> feat\n",
        );
        let out = tab
            .editor
            .apply_replace_range(ins_at, ins_at, conflict_text, std::time::Instant::now())
            .expect("insert conflicts");
        assert!(flow.on_tab_edited_conflicts(true, &tab, 1, out.lines_delta));
        assert_eq!(flow.conflict_scans(), 2);
        let blocks = flow.conflicts_for_tab(TabId(1));
        assert_eq!(blocks.len(), 2);
        assert_eq!(
            blocks[0],
            ConflictBlock {
                start_line: 1,
                base_line: Some(3),
                sep_line: 5,
                end_line: 7,
            }
        );
        assert_eq!(
            blocks[1],
            ConflictBlock {
                start_line: 9,
                base_line: None,
                sep_line: 11,
                end_line: 13,
            }
        );

        // jump_conflict 循環と conflict_at
        assert_eq!(flow.jump_conflict(TabId(1), 0, true), Some(1));
        assert_eq!(flow.jump_conflict(TabId(1), 1, true), Some(9));
        assert_eq!(flow.jump_conflict(TabId(1), 9, true), Some(1));
        assert_eq!(flow.jump_conflict(TabId(1), 1, false), Some(9));
        assert_eq!(flow.conflict_at(TabId(1), 4), Some(blocks[0]));
        assert_eq!(flow.conflict_at(TabId(1), 8), None);
        assert_eq!(flow.conflict_at(TabId(1), 13), Some(blocks[1]));

        // コンフリクト解決（全マーカー除去）→ 空キャッシュへ戻り、その後の通常編集は再び O(1) スキップ
        let end = tab.editor.buffer.len();
        let out = tab
            .editor
            .apply_replace_range(0, end, "resolved\n", std::time::Instant::now())
            .expect("resolve all");
        assert!(flow.on_tab_edited_conflicts(true, &tab, 0, out.lines_delta));
        assert_eq!(flow.conflict_scans(), 3);
        assert!(flow.conflicts_for_tab(TabId(1)).is_empty());

        let out = tab
            .editor
            .apply_replace_range(0, 0, "ok ", std::time::Instant::now())
            .expect("post-resolve edit");
        assert!(!flow.on_tab_edited_conflicts(true, &tab, 0, out.lines_delta));
        assert_eq!(flow.conflict_scans(), 3);

        // 仮想差分タブ・無効時・タブ閉じ時はキャッシュに残らない
        let diff_tab = Tab::from_diff(
            TabId(2),
            PathBuf::from(r"C:\work\repo\src\a.rs"),
            "src/a.rs".into(),
            DiffScope::Head,
            "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> feat\n",
            vec![DiffLineKind::Context; 6],
            vec![],
            false,
        );
        assert!(!flow.sync_conflicts_for_tab(true, &diff_tab));
        assert!(flow.conflicts_for_tab(TabId(2)).is_empty());

        // 無効化でコンフリクトキャッシュがクリアされる
        let conf_tab = make_file_tab(
            3,
            r"C:\work\repo\src\c.rs",
            "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> feat\n",
        );
        assert!(flow.sync_conflicts_for_tab(true, &conf_tab));
        assert_eq!(flow.conflicts_for_tab(TabId(3)).len(), 1);
        flow.on_tab_closed(TabId(3));
        assert!(flow.conflicts_for_tab(TabId(3)).is_empty());

        assert!(flow.sync_conflicts_for_tab(true, &conf_tab));
        assert!(flow.sync_conflicts_for_tab(false, &conf_tab));
        assert!(flow.conflicts_for_tab(TabId(3)).is_empty());
    }

    #[test]
    fn discard_state_machine_and_probe_fields_cover_all_transitions() {
        let paths = FakePaths::new();
        let mut st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        st.files
            .insert("src/ren.rs".to_string(), FileStatus::Renamed);
        st.files
            .insert("src/conf.rs".to_string(), FileStatus::Conflict);
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");

        // Modified（dirty = true）→ Confirm
        let mut mod_tab = make_file_tab(10, r"C:\work\repo\src\main.rs", "old\n");
        mod_tab
            .editor
            .apply_replace_range(0, 0, "dirty\n", std::time::Instant::now())
            .expect("dirty edit");
        assert_eq!(
            flow.plan_discard(true, &mod_tab, &paths),
            DiscardPlan::Confirm(DiscardTarget {
                tab_id: TabId(10),
                path: PathBuf::from(r"C:\work\repo\src\main.rs"),
                repo_rel: "src/main.rs".into(),
                file_name: "main.rs".into(),
                dirty: true,
                worktree_only: false,
            })
        );
        // キャンセルすると confirm_discard は None
        flow.cancel_discard();
        assert!(flow.confirm_discard().is_none());
        assert!(!flow.is_discarding(TabId(10)));

        // Renamed も許可
        let ren_tab = make_file_tab(11, r"C:\work\repo\src\ren.rs", "x\n");
        assert!(matches!(
            flow.plan_discard(true, &ren_tab, &paths),
            DiscardPlan::Confirm(DiscardTarget {
                tab_id: TabId(11),
                dirty: false,
                ..
            })
        ));
        flow.cancel_discard();

        // Untracked / Added / Conflict / Ignored / Clean / Untitled / DiffTab / Outside → I-410
        let rejected = [
            make_file_tab(20, r"C:\work\repo\notes.txt", "u"),
            make_file_tab(21, r"C:\work\repo\src\new.rs", "a"),
            make_file_tab(22, r"C:\work\repo\src\conf.rs", "c"),
            make_file_tab(23, r"C:\work\repo\target\out.log", "i"),
            make_file_tab(24, r"C:\work\repo\src\clean.rs", "clean"),
            Tab::new_untitled(TabId(25), 1, ulide_core::buffer::Eol::Lf),
            make_diff_tab(26, r"C:\work\repo\src\main.rs", "src/main.rs", false),
            make_file_tab(27, r"C:\other\src\main.rs", "out"),
        ];
        for tab in &rejected {
            assert_eq!(
                flow.plan_discard(true, tab, &paths),
                DiscardPlan::Notice(NOTICE_I410, I410_TEXT)
            );
        }

        // 無効 → I-403、初期コミット前 → I-410
        assert_eq!(
            flow.plan_discard(false, &mod_tab, &paths),
            DiscardPlan::Notice(NOTICE_I403, I403_TEXT)
        );
        let mut init_st = sample_status(r"C:\work\init", r"C:\work\init\.git", "");
        init_st.branch.initial = true;
        let mut init_flow = active_flow_with_status(&paths, init_st, r"C:\work\init");
        let init_tab = make_file_tab(28, r"C:\work\init\src\main.rs", "x");
        assert_eq!(
            init_flow.plan_discard(true, &init_tab, &paths),
            DiscardPlan::Notice(NOTICE_I410, I410_TEXT)
        );

        // 非 Git → I-404、未導入 → I-401
        let mut empty_flow = GitFlow::new();
        assert_eq!(
            empty_flow.plan_discard(true, &mod_tab, &paths),
            DiscardPlan::Notice(NOTICE_I404, I404_TEXT)
        );
        let r = empty_flow
            .reset_workspace(Some(PathBuf::from(r"C:\work\repo")), true)
            .expect("req");
        let _ =
            empty_flow.on_status_done(r.repo_gen, false, GitStatusOutcome::NotInstalled, 1, &paths);
        assert_eq!(
            empty_flow.plan_discard(true, &mod_tab, &paths),
            DiscardPlan::Notice(NOTICE_I401, I401_TEXT)
        );

        // 承認 → Job::GitDiscard 生成・is_discarding == true・多重実行 Busy
        assert!(matches!(
            flow.plan_discard(true, &mod_tab, &paths),
            DiscardPlan::Confirm(_)
        ));
        let Some(Job::GitDiscard {
            req,
            repo_gen,
            tab_id,
            repo_root,
            repo_rel,
            path,
            worktree_only,
            cancel: discard_cancel,
        }) = flow.confirm_discard()
        else {
            panic!("expected Job::GitDiscard");
        };
        assert_eq!(tab_id, 10);
        assert!(!worktree_only);
        assert_eq!(repo_root, PathBuf::from(r"C:\work\repo"));
        assert_eq!(repo_rel, "src/main.rs");
        assert_eq!(path, PathBuf::from(r"C:\work\repo\src\main.rs"));
        assert!(!discard_cancel.load(Ordering::Relaxed));
        assert!(flow.is_discarding(TabId(10)));
        assert!(!flow.is_discarding(TabId(11)));
        assert_eq!(flow.plan_discard(true, &ren_tab, &paths), DiscardPlan::Busy);

        // 不一致応答は無視され is_discarding を維持
        assert!(
            flow.on_discard_done(
                req + 1,
                repo_gen,
                TabId(10),
                path.clone(),
                Err(GitError::Failed(1)),
            )
            .is_none()
        );
        assert!(flow.is_discarding(TabId(10)));

        // 成功応答 → is_discarding 解除・discard_completed_count == 1
        let outcome = flow.on_discard_done(
            req,
            repo_gen,
            TabId(10),
            path.clone(),
            Ok(Box::new(make_loaded(r"C:\work\repo\src\main.rs", "head\n"))),
        );
        assert!(matches!(
            outcome,
            Some(DiscardOutcome::Succeeded {
                tab_id: TabId(10),
                ref file_name,
                ..
            }) if file_name == "main.rs"
        ));
        assert!(!flow.is_discarding(TabId(10)));
        assert_eq!(flow.discard_completed_count(), 1);

        // 失敗応答 → Failed（カウントは増えない）
        assert!(matches!(
            flow.plan_discard(true, &mod_tab, &paths),
            DiscardPlan::Confirm(_)
        ));
        let Some(Job::GitDiscard { req, repo_gen, .. }) = flow.confirm_discard() else {
            panic!("expected second discard");
        };
        let failed = flow.on_discard_done(
            req,
            repo_gen,
            TabId(10),
            path.clone(),
            Err(GitError::TimedOut),
        );
        assert!(matches!(
            failed,
            Some(DiscardOutcome::Failed { ref file_name }) if file_name == "main.rs"
        ));
        assert!(!flow.is_discarding(TabId(10)));
        assert_eq!(flow.discard_completed_count(), 1);

        // GitProbe 新規 5 フィールド出力の検証（通常タブ＋コンフリクト / 仮想差分タブ / 無効時）
        let conf_tab = make_file_tab(
            30,
            r"C:\work\repo\src\conf.rs",
            "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> feat\n",
        );
        assert!(flow.sync_conflicts_for_tab(true, &conf_tab));
        let p_norm = flow.probe_for_tab(true, Some(&conf_tab));
        assert!(!p_norm.active_is_diff);
        assert_eq!(p_norm.diff_hunk_count, 0);
        assert!(!p_norm.diff_truncated);
        assert_eq!(p_norm.active_conflict_count, 1);
        assert_eq!(p_norm.discard_completed_count, 1);

        let diff_tab = make_diff_tab(31, r"C:\work\repo\src\main.rs", "src/main.rs", true);
        let p_diff = flow.probe_for_tab(true, Some(&diff_tab));
        assert!(p_diff.active_is_diff);
        assert_eq!(p_diff.diff_hunk_count, 1);
        assert!(p_diff.diff_truncated);
        assert_eq!(p_diff.active_conflict_count, 0);
        assert_eq!(p_diff.discard_completed_count, 1);

        let p_disabled = flow.probe_for_tab(false, Some(&conf_tab));
        assert_eq!(p_disabled.active_conflict_count, 0);
        assert_eq!(p_disabled.discard_completed_count, 1);

        // 進行中の破棄と差分は on_disabled / reset_workspace でキャンセルされる
        assert!(matches!(
            flow.plan_discard(true, &mod_tab, &paths),
            DiscardPlan::Confirm(_)
        ));
        let Some(Job::GitDiscard {
            cancel: discard_c, ..
        }) = flow.confirm_discard()
        else {
            panic!("expected discard job");
        };
        let UnifiedPlan::Dispatch(Job::GitDiffUnified {
            cancel: unified_c, ..
        }) = flow.plan_unified_diff(true, &mod_tab, &paths)
        else {
            panic!("expected unified diff job");
        };
        flow.on_disabled();
        assert!(discard_c.load(Ordering::Relaxed));
        assert!(unified_c.load(Ordering::Relaxed));
        assert!(!flow.is_discarding(TabId(10)));
        assert!(flow.conflicts_for_tab(TabId(30)).is_empty());
        assert_eq!(flow.availability(), GitAvailability::Disabled);
    }

    // ---- 単位 #23（T012・T015・T018・T022）------------------------------------

    #[test]
    fn panel_diff_and_accessors_handle_scopes_detached_and_initial() {
        let paths = FakePaths::new();
        let mut flow = GitFlow::new();
        assert!(flow.changes().is_empty());
        assert_eq!(flow.branch_label(), "");
        assert_eq!(flow.staged_count(), 0);
        assert_eq!(flow.unstaged_count(), 0);
        assert_eq!(flow.conflict_count(), 0);
        assert!(!flow.is_write_busy());

        // 未取得・非 Git → I-404
        assert!(matches!(
            flow.plan_panel_diff(
                Some(Path::new(r"C:\work\repo")),
                "src/main.rs",
                "src/main.rs",
                DiffScope::Unstaged,
                false,
                &paths,
            ),
            UnifiedPlan::Notice(NOTICE_I404, I404_TEXT)
        ));

        let mut st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        st.branch.name = "a1b2c3d".to_string();
        st.branch.detached = true;
        st.changes.push(ChangeEntry {
            section: ChangeSection::Conflict,
            kind: ChangeKind::Conflict,
            repo_rel: "src/conf.rs".to_string(),
            ws_rel: "src/conf.rs".to_string(),
            is_dir: false,
            tracked_in_head: false,
        });
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");
        assert_eq!(flow.branch_label(), "a1b2c3d (detached)");
        assert_eq!(flow.changes().len(), 4);
        assert_eq!(flow.staged_count(), 1);
        assert_eq!(flow.unstaged_count(), 2);
        assert_eq!(flow.conflict_count(), 1);

        // Staged 差分発行（削除済み等ディスク不在ファイルでも拒否しない）
        let UnifiedPlan::Dispatch(Job::GitDiffUnified {
            req: req1,
            repo_gen: gen1,
            repo_root,
            repo_rel,
            source_path,
            scope,
            warn_unsaved,
            cancel: cancel1,
        }) = flow.plan_panel_diff(
            Some(Path::new(r"C:\work\repo")),
            "src/deleted.rs",
            "src/deleted.rs",
            DiffScope::Staged,
            false,
            &paths,
        )
        else {
            panic!("expected Dispatch for staged diff");
        };
        assert_eq!(repo_root, PathBuf::from(r"C:\work\repo"));
        assert_eq!(repo_rel, "src/deleted.rs");
        assert_eq!(source_path, PathBuf::from(r"C:\work\repo\src\deleted.rs"));
        assert_eq!(scope, DiffScope::Staged);
        assert!(!warn_unsaved);

        // 後続の Unstaged 差分発行は前の Staged 差分をキャンセルし scope を保持して返す
        let UnifiedPlan::Dispatch(Job::GitDiffUnified {
            req: req2,
            repo_gen: gen2,
            scope: scope2,
            warn_unsaved: warn2,
            ..
        }) = flow.plan_panel_diff(
            Some(Path::new(r"C:\work\repo")),
            "src/main.rs",
            "src/main.rs",
            DiffScope::Unstaged,
            true,
            &paths,
        )
        else {
            panic!("expected Dispatch for unstaged diff");
        };
        assert!(cancel1.load(Ordering::Relaxed));
        assert_ne!(req1, req2);
        assert_eq!(gen1, gen2);
        assert_eq!(scope2, DiffScope::Unstaged);
        assert!(warn2);

        let out = flow.on_unified_diff_done(
            req2,
            gen2,
            PathBuf::from(r"C:\work\repo\src\main.rs"),
            "src/main.rs".to_string(),
            DiffScope::Unstaged,
            true,
            Ok(UnifiedDiff::Text {
                text: "@@ -1 +1 @@\n-a\n+b".into(),
                line_kinds: vec![
                    DiffLineKind::Hunk,
                    DiffLineKind::Deleted,
                    DiffLineKind::Added,
                ],
                hunk_lines: vec![0],
                truncated: false,
            }),
        );
        assert!(matches!(
            out,
            Some(UnifiedOutcome::OpenDiff {
                scope: DiffScope::Unstaged,
                warn_unsaved: true,
                ..
            })
        ));

        // 初期コミット前でも Staged 差分は許可、Head 差分は I-413
        let mut init_st = sample_status(r"C:\work\init", r"C:\work\init\.git", "");
        init_st.branch.initial = true;
        let mut init_flow = active_flow_with_status(&paths, init_st, r"C:\work\init");
        assert!(matches!(
            init_flow.plan_panel_diff(
                Some(Path::new(r"C:\work\init")),
                "src/new.rs",
                "src/new.rs",
                DiffScope::Staged,
                false,
                &paths,
            ),
            UnifiedPlan::Dispatch(Job::GitDiffUnified {
                scope: DiffScope::Staged,
                ..
            })
        ));
        assert!(matches!(
            init_flow.plan_panel_diff(
                Some(Path::new(r"C:\work\init")),
                "src/new.rs",
                "src/new.rs",
                DiffScope::Head,
                false,
                &paths,
            ),
            UnifiedPlan::Notice(NOTICE_I413, I413_TEXT)
        ));

        // 無効化時は I-403
        flow.set_enabled(false);
        assert!(matches!(
            flow.plan_panel_diff(
                Some(Path::new(r"C:\work\repo")),
                "src/main.rs",
                "src/main.rs",
                DiffScope::Unstaged,
                false,
                &paths,
            ),
            UnifiedPlan::Notice(NOTICE_I403, I403_TEXT)
        ));
    }

    #[test]
    fn stage_unstage_all_active_tab_initial_subfolder_and_busy_lock() {
        let paths = FakePaths::new();

        // 1) 通常リポジトリ：個別ステージ・多重排他（I-421）・完了
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");
        let WritePlan::Dispatch(Job::GitWrite {
            req,
            repo_gen,
            repo_root,
            op,
            ..
        }) = flow.plan_stage_repo_rel("src/main.rs")
        else {
            panic!("expected Dispatch for stage");
        };
        assert_eq!(repo_root, PathBuf::from(r"C:\work\repo"));
        assert_eq!(
            op,
            GitWriteOp::StageFile {
                repo_rel: "src/main.rs".to_string()
            }
        );
        assert!(flow.is_write_busy());
        // 実行中は別操作・変更破棄すべて排他される
        assert!(matches!(
            flow.plan_unstage_repo_rel("src/new.rs"),
            WritePlan::Notice(NOTICE_I421, I421_TEXT)
        ));
        assert!(matches!(
            flow.plan_stage_all(),
            WritePlan::Notice(NOTICE_I421, I421_TEXT)
        ));
        assert_eq!(
            flow.plan_panel_discard(
                Some(Path::new(r"C:\work\repo")),
                "src/main.rs",
                ChangeSection::Unstaged,
                None,
                &paths,
            ),
            DiscardPlan::Busy
        );
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::StageOk)
        );
        assert!(!flow.is_write_busy());
        assert_eq!(flow.stage_ops_completed(), 1);

        // 2) アクティブタブのステージ／アンステージ
        let unstaged_tab = make_file_tab(1, r"C:\work\repo\src\main.rs", "x");
        let staged_tab = make_file_tab(2, r"C:\work\repo\src\new.rs", "y");
        let clean_tab = make_file_tab(3, r"C:\work\repo\src\clean.rs", "z");
        let diff_tab = make_diff_tab(4, r"C:\work\repo\src\main.rs", "src/main.rs", false);
        let untitled = Tab::new_untitled(TabId(5), 1, ulide_core::buffer::Eol::Lf);

        // クリーン・ステージ済みのみ・差分・無題・None はステージ対象外 → I-420
        for tab in [
            None,
            Some(&clean_tab),
            Some(&staged_tab),
            Some(&diff_tab),
            Some(&untitled),
        ] {
            assert!(matches!(
                flow.plan_stage_active_tab(Some(Path::new(r"C:\work\repo")), tab, &paths),
                WritePlan::Notice(NOTICE_I420, I420_TEXT)
            ));
        }
        // 未ステージタブはステージ可
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_stage_active_tab(
            Some(Path::new(r"C:\work\repo")),
            Some(&unstaged_tab),
            &paths,
        )
        else {
            panic!("expected StageFile for unstaged active tab");
        };
        assert_eq!(
            op,
            GitWriteOp::StageFile {
                repo_rel: "src/main.rs".to_string()
            }
        );
        let _ = flow.apply_write_done(req, repo_gen, op, Ok(()));

        // 未ステージのみのタブはアンステージ対象外 → I-420、ステージ済みタブはアンステージ可
        assert!(matches!(
            flow.plan_unstage_active_tab(
                Some(Path::new(r"C:\work\repo")),
                Some(&unstaged_tab),
                &paths
            ),
            WritePlan::Notice(NOTICE_I420, I420_TEXT)
        ));
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_unstage_active_tab(
            Some(Path::new(r"C:\work\repo")),
            Some(&staged_tab),
            &paths,
        )
        else {
            panic!("expected UnstageFile for staged active tab");
        };
        assert_eq!(
            op,
            GitWriteOp::UnstageFile {
                repo_rel: "src/new.rs".to_string(),
                initial: false,
            }
        );
        let _ = flow.apply_write_done(req, repo_gen, op, Ok(()));

        // 3) サブフォルダワークスペース + 初期コミット前の一括操作（scope_rel / initial）
        let mut sub_st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "sub/pkg/");
        sub_st.branch.initial = true;
        let mut sub_flow = active_flow_with_status(&paths, sub_st, r"C:\work\repo\sub\pkg");

        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = sub_flow.plan_stage_all()
        else {
            panic!("expected StageAll");
        };
        assert_eq!(
            op,
            GitWriteOp::StageAll {
                scope_rel: Some("sub/pkg".to_string())
            }
        );
        let _ = sub_flow.apply_write_done(req, repo_gen, op, Ok(()));

        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = sub_flow.plan_unstage_all()
        else {
            panic!("expected UnstageAll");
        };
        assert_eq!(
            op,
            GitWriteOp::UnstageAll {
                scope_rel: Some("sub/pkg".to_string()),
                initial: true,
            }
        );
        let _ = sub_flow.apply_write_done(req, repo_gen, op, Ok(()));

        let WritePlan::Dispatch(Job::GitWrite { op, .. }) =
            sub_flow.plan_unstage_repo_rel("sub/pkg/src/new.rs")
        else {
            panic!("expected UnstageFile with initial=true");
        };
        assert_eq!(
            op,
            GitWriteOp::UnstageFile {
                repo_rel: "sub/pkg/src/new.rs".to_string(),
                initial: true,
            }
        );

        // 4) 変更ゼロの一括操作 → I-422
        let mut clean_st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        clean_st.changes.clear();
        let mut clean_flow = active_flow_with_status(&paths, clean_st, r"C:\work\repo");
        assert!(matches!(
            clean_flow.plan_stage_all(),
            WritePlan::Notice(NOTICE_I422, I422_TEXT)
        ));
        assert!(matches!(
            clean_flow.plan_unstage_all(),
            WritePlan::Notice(NOTICE_I422, I422_TEXT)
        ));
    }

    #[test]
    fn panel_discard_enforces_section_tracked_and_mutual_exclusion() {
        let paths = FakePaths::new();
        let mut st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        st.changes.push(ChangeEntry {
            section: ChangeSection::Conflict,
            kind: ChangeKind::Conflict,
            repo_rel: "src/conf.rs".to_string(),
            ws_rel: "src/conf.rs".to_string(),
            is_dir: false,
            tracked_in_head: false,
        });
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");

        // 追跡済み Unstaged（開いていないタブ）→ TabId(0) で Confirm
        assert_eq!(
            flow.plan_panel_discard(
                Some(Path::new(r"C:\work\repo")),
                "src/main.rs",
                ChangeSection::Unstaged,
                None,
                &paths,
            ),
            DiscardPlan::Confirm(DiscardTarget {
                tab_id: TabId(0),
                path: PathBuf::from(r"C:\work\repo\src\main.rs"),
                repo_rel: "src/main.rs".to_string(),
                file_name: "main.rs".to_string(),
                dirty: false,
                worktree_only: true,
            })
        );
        flow.cancel_discard();

        // 追跡済み Unstaged（開いている未保存タブあり）→ TabId・dirty 反映・worktree_only = true
        assert_eq!(
            flow.plan_panel_discard(
                Some(Path::new(r"C:\work\repo")),
                "src/main.rs",
                ChangeSection::Unstaged,
                Some((TabId(7), true)),
                &paths,
            ),
            DiscardPlan::Confirm(DiscardTarget {
                tab_id: TabId(7),
                path: PathBuf::from(r"C:\work\repo\src\main.rs"),
                repo_rel: "src/main.rs".to_string(),
                file_name: "main.rs".to_string(),
                dirty: true,
                worktree_only: true,
            })
        );
        // 承認して破棄実行中 → WritePlan が I-421 で排他される
        let Some(Job::GitDiscard {
            req,
            repo_gen,
            path,
            worktree_only,
            ..
        }) = flow.confirm_discard()
        else {
            panic!("expected Job::GitDiscard");
        };
        assert!(worktree_only);
        assert!(flow.is_write_busy());
        assert!(matches!(
            flow.plan_stage_repo_rel("src/main.rs"),
            WritePlan::Notice(NOTICE_I421, I421_TEXT)
        ));
        let _ = flow.on_discard_done(
            req,
            repo_gen,
            TabId(7),
            path,
            Ok(Box::new(make_loaded(r"C:\work\repo\src\main.rs", "ok"))),
        );
        assert!(!flow.is_write_busy());

        // Staged / Untracked / Conflict はすべて I-410 で拒否
        assert_eq!(
            flow.plan_panel_discard(
                Some(Path::new(r"C:\work\repo")),
                "src/new.rs",
                ChangeSection::Staged,
                None,
                &paths,
            ),
            DiscardPlan::Notice(NOTICE_I410, I410_TEXT)
        );
        assert_eq!(
            flow.plan_panel_discard(
                Some(Path::new(r"C:\work\repo")),
                "notes.txt",
                ChangeSection::Unstaged,
                None,
                &paths,
            ),
            DiscardPlan::Notice(NOTICE_I410, I410_TEXT)
        );
        assert_eq!(
            flow.plan_panel_discard(
                Some(Path::new(r"C:\work\repo")),
                "src/conf.rs",
                ChangeSection::Conflict,
                None,
                &paths,
            ),
            DiscardPlan::Notice(NOTICE_I410, I410_TEXT)
        );
        assert_eq!(
            flow.plan_panel_discard(
                Some(Path::new(r"C:\work\repo")),
                "src/conf.rs",
                ChangeSection::Unstaged,
                None,
                &paths,
            ),
            DiscardPlan::Notice(NOTICE_I410, I410_TEXT)
        );

        // 初期コミット前でも AM（ステージ済み + 作業ツリー編集）は worktree_only 破棄を許可（A-001）
        let mut init_st = sample_status(r"C:\work\init", r"C:\work\init\.git", "");
        init_st.branch.initial = true;
        init_st.changes = vec![
            ChangeEntry {
                section: ChangeSection::Staged,
                kind: ChangeKind::Added,
                repo_rel: "src/am.rs".to_string(),
                ws_rel: "src/am.rs".to_string(),
                is_dir: false,
                tracked_in_head: false,
            },
            ChangeEntry {
                section: ChangeSection::Unstaged,
                kind: ChangeKind::Modified,
                repo_rel: "src/am.rs".to_string(),
                ws_rel: "src/am.rs".to_string(),
                is_dir: false,
                tracked_in_head: false,
            },
        ];
        let mut init_flow = active_flow_with_status(&paths, init_st, r"C:\work\init");
        assert!(matches!(
            init_flow.plan_panel_discard(
                Some(Path::new(r"C:\work\init")),
                "src/am.rs",
                ChangeSection::Unstaged,
                None,
                &paths,
            ),
            DiscardPlan::Confirm(DiscardTarget {
                worktree_only: true,
                ..
            })
        ));
    }

    #[test]
    fn plan_commit_validates_conflicts_staged_message_and_busy() {
        let paths = FakePaths::new();

        // 1) コンフリクトあり → I-416
        let mut conf_st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        conf_st.changes.push(ChangeEntry {
            section: ChangeSection::Conflict,
            kind: ChangeKind::Conflict,
            repo_rel: "src/conf.rs".to_string(),
            ws_rel: "src/conf.rs".to_string(),
            is_dir: false,
            tracked_in_head: false,
        });
        let mut conf_flow = active_flow_with_status(&paths, conf_st, r"C:\work\repo");
        assert!(matches!(
            conf_flow.plan_commit("fix"),
            WritePlan::Notice(NOTICE_I416, I416_TEXT)
        ));

        // 2) ステージ 0 件 → I-415
        let mut unstaged_only = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        unstaged_only
            .changes
            .retain(|c| c.section != ChangeSection::Staged);
        let mut no_staged_flow = active_flow_with_status(&paths, unstaged_only, r"C:\work\repo");
        assert!(matches!(
            no_staged_flow.plan_commit("fix"),
            WritePlan::Notice(NOTICE_I415, I415_TEXT)
        ));

        // 3) メッセージ空・空白・改行混入 → I-414
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");
        for bad in ["", "   \t ", "line1\nline2", "a\0b"] {
            assert!(matches!(
                flow.plan_commit(bad),
                WritePlan::Notice(NOTICE_I414, I414_TEXT)
            ));
        }

        // 4) 有効メッセージは前後空白を除去して Commit 発行・実行中は I-421
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_commit("  feat: ソース管理パネル  ")
        else {
            panic!("expected Commit dispatch");
        };
        assert_eq!(
            op,
            GitWriteOp::Commit {
                message: "feat: ソース管理パネル".to_string()
            }
        );
        assert!(matches!(
            flow.plan_commit("second"),
            WritePlan::Notice(NOTICE_I421, I421_TEXT)
        ));
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::CommitOk)
        );
        assert_eq!(flow.commits_completed(), 1);
    }

    #[test]
    fn branches_write_outcomes_stale_gen_cancel_and_error_classification() {
        let paths = FakePaths::new();
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");

        // 1) ブランチ一覧取得・前の要求キャンセル・世代照合・runner_calls 加算
        let BranchesPlan::Dispatch(Job::GitListBranches {
            req: b_req1,
            cancel: b_cancel1,
            ..
        }) = flow.plan_list_branches()
        else {
            panic!("expected first GitListBranches");
        };
        let BranchesPlan::Dispatch(Job::GitListBranches {
            req: b_req2,
            repo_gen: b_gen2,
            ..
        }) = flow.plan_list_branches()
        else {
            panic!("expected second GitListBranches");
        };
        assert!(b_cancel1.load(Ordering::Relaxed));
        // 古い req / 世代不一致は無視
        assert!(flow.apply_branches(b_req1, b_gen2, Ok(vec![])).is_none());
        assert!(
            flow.apply_branches(b_req2, b_gen2 + 1, Ok(vec![]))
                .is_none()
        );
        let items = vec![
            BranchItem {
                name: "main".to_string(),
                current: true,
            },
            BranchItem {
                name: "feat/sc".to_string(),
                current: false,
            },
        ];
        assert_eq!(
            flow.apply_branches(b_req2, b_gen2, Ok(items.clone())),
            Some(Ok(items))
        );

        // 2) 不正ブランチ名 → I-420
        for invalid in ["", "-flag", "a..b", "foo bar", "bad.lock"] {
            assert!(matches!(
                flow.plan_switch_branch(invalid),
                WritePlan::Notice(NOTICE_I420, I420_TEXT)
            ));
            assert!(matches!(
                flow.plan_create_branch(invalid),
                WritePlan::Notice(NOTICE_I420, I420_TEXT)
            ));
        }

        // 3) ブランチ切替・作成成功・失敗・キャンセル・古い世代無視
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_switch_branch("feat/sc")
        else {
            panic!("expected SwitchBranch");
        };
        // 古い世代や req 不一致は無視
        assert!(
            flow.apply_write_done(req + 1, repo_gen, op.clone(), Ok(()))
                .is_none()
        );
        assert!(
            flow.apply_write_done(req, repo_gen + 1, op.clone(), Ok(()))
                .is_none()
        );
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::BranchSwitched {
                name: "feat/sc".to_string(),
                created: false,
            })
        );
        assert_eq!(flow.branch_switches_completed(), 1);

        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_create_branch("feat/new")
        else {
            panic!("expected CreateBranch");
        };
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::BranchSwitched {
                name: "feat/new".to_string(),
                created: true,
            })
        );
        assert_eq!(flow.branch_switches_completed(), 2);

        // エラー応答は Failed を返しカウンタを増やさない
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_switch_branch("main")
        else {
            panic!("expected SwitchBranch");
        };
        assert_eq!(
            flow.apply_write_done(
                req,
                repo_gen,
                op.clone(),
                Err(GitOpErrorKind::CheckoutConflict),
            ),
            Some(WriteOutcome::Failed {
                op,
                err: GitOpErrorKind::CheckoutConflict,
            })
        );
        assert_eq!(flow.branch_switches_completed(), 2);

        // Cancelled は None を返す
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_switch_branch("main")
        else {
            panic!("expected SwitchBranch");
        };
        assert!(
            flow.apply_write_done(req, repo_gen, op, Err(GitOpErrorKind::Cancelled))
                .is_none()
        );

        // GitProbe に単位 #23 の件数・カウンタが反映される
        let probe = flow.probe(true, None);
        assert_eq!(probe.staged_count, 1);
        assert_eq!(probe.unstaged_count, 2);
        assert_eq!(probe.conflict_count, 0);
        assert_eq!(probe.branch_switches_completed, 2);
        assert_eq!(probe.runner_calls, 7); // initial status(2) + branches(1) + 4 write_done(4)

        // set_enabled(false) で進行中の書き込み・ブランチ一覧がキャンセルされる
        let WritePlan::Dispatch(Job::GitWrite {
            cancel: w_cancel, ..
        }) = flow.plan_stage_repo_rel("src/main.rs")
        else {
            panic!("expected StageFile");
        };
        let BranchesPlan::Dispatch(Job::GitListBranches {
            cancel: b_cancel, ..
        }) = flow.plan_list_branches()
        else {
            panic!("expected GitListBranches");
        };
        flow.set_enabled(false);
        assert!(w_cancel.load(Ordering::Relaxed));
        assert!(b_cancel.load(Ordering::Relaxed));
        assert!(!flow.is_write_busy());
        assert!(matches!(
            flow.plan_list_branches(),
            BranchesPlan::Notice(NOTICE_I403, I403_TEXT)
        ));

        // error_cause_text の全分類
        assert_eq!(
            error_cause_text(GitOpErrorKind::IdentityMissing),
            GIT_ERR_IDENTITY
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::CheckoutConflict),
            GIT_ERR_CHECKOUT_CONFLICT
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::BranchAlreadyExists),
            GIT_ERR_BRANCH_EXISTS
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::IndexLocked),
            GIT_ERR_INDEX_LOCKED
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::NoUpstream),
            GIT_ERR_NO_UPSTREAM
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::NoRemote),
            GIT_ERR_NO_REMOTE
        );
        assert_eq!(error_cause_text(GitOpErrorKind::Diverged), GIT_ERR_DIVERGED);
        assert_eq!(
            error_cause_text(GitOpErrorKind::NonFastForward),
            GIT_ERR_NON_FAST_FORWARD
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::AuthFailed),
            GIT_ERR_AUTH_FAILED
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::NetworkError),
            GIT_ERR_NETWORK
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::NothingToStash),
            GIT_ERR_NOTHING_TO_STASH
        );
        assert_eq!(
            error_cause_text(GitOpErrorKind::StashConflict),
            GIT_ERR_STASH_CONFLICT
        );
        assert_eq!(error_cause_text(GitOpErrorKind::TimedOut), GIT_ERR_TIMEOUT);
        assert_eq!(error_cause_text(GitOpErrorKind::Cancelled), GIT_ERR_GENERIC);
        assert_eq!(error_cause_text(GitOpErrorKind::Other), GIT_ERR_GENERIC);
    }

    // ---- 単位 #24（T011・T014・T016・T018）------------------------------------

    #[test]
    fn remote_sync_plan_prechecks_busy_completion_and_cancel() {
        let paths = FakePaths::new();
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");

        // 1) 利用不可チェック（無効 I-403 / ワークスペース未選択 I-404 / 非 Git I-404 / 未導入 I-401）
        assert!(matches!(
            flow.plan_remote_sync(RemoteSyncKind::Fetch, false),
            WritePlan::Notice(NOTICE_I403, I403_TEXT)
        ));
        let mut idle = GitFlow::new();
        assert!(matches!(
            idle.plan_remote_sync(RemoteSyncKind::Pull, true),
            WritePlan::Notice(NOTICE_I404, I404_TEXT)
        ));
        let req_nr = idle
            .reset_workspace(Some(PathBuf::from(r"C:\work\plain")), true)
            .expect("not a repo");
        let _ = idle.on_status_done(
            req_nr.repo_gen,
            false,
            GitStatusOutcome::NotARepo,
            1,
            &paths,
        );
        assert!(matches!(
            idle.plan_remote_sync(RemoteSyncKind::Push, true),
            WritePlan::Notice(NOTICE_I404, I404_TEXT)
        ));
        let req_ni = idle
            .reset_workspace(Some(PathBuf::from(r"C:\work\nogit")), true)
            .expect("not installed");
        let _ = idle.on_status_done(
            req_ni.repo_gen,
            false,
            GitStatusOutcome::NotInstalled,
            1,
            &paths,
        );
        assert!(matches!(
            idle.plan_remote_sync(RemoteSyncKind::Fetch, true),
            WritePlan::Notice(NOTICE_I401, I401_TEXT)
        ));

        // 2) Fetch / Pull / Push 正常系・排他 I-421・remote_busy・完了カウンタ
        for (kind, expected_op) in [
            (RemoteSyncKind::Fetch, GitWriteOp::Fetch),
            (RemoteSyncKind::Pull, GitWriteOp::Pull),
            (RemoteSyncKind::Push, GitWriteOp::Push),
        ] {
            let WritePlan::Dispatch(Job::GitWrite {
                req,
                repo_gen,
                repo_root,
                op,
                ..
            }) = flow.plan_remote_sync(kind, true)
            else {
                panic!("expected Dispatch for {kind:?}");
            };
            assert_eq!(repo_root, PathBuf::from(r"C:\work\repo"));
            assert_eq!(op, expected_op);
            assert!(flow.is_write_busy());
            assert!(flow.is_remote_busy());
            assert!(flow.probe(true, None).remote_busy);

            // 実行中は別リモート同期・書き込みとも I-421 で排他
            assert!(matches!(
                flow.plan_remote_sync(RemoteSyncKind::Fetch, true),
                WritePlan::Notice(NOTICE_I421, I421_TEXT)
            ));
            assert!(matches!(
                flow.plan_stage_repo_rel("src/main.rs"),
                WritePlan::Notice(NOTICE_I421, I421_TEXT)
            ));

            // 古い req / 世代は無視し、remote_busy は維持される
            assert!(
                flow.apply_write_done(req + 1, repo_gen, op.clone(), Ok(()))
                    .is_none()
            );
            assert!(
                flow.apply_write_done(req, repo_gen + 1, op.clone(), Ok(()))
                    .is_none()
            );
            assert!(flow.is_remote_busy());

            assert_eq!(
                flow.apply_write_done(req, repo_gen, op, Ok(())),
                Some(WriteOutcome::RemoteOk(kind))
            );
            assert!(!flow.is_write_busy());
            assert!(!flow.is_remote_busy());
        }
        assert_eq!(flow.remote_ops_completed(), 3);
        assert_eq!(flow.probe(true, None).remote_ops_completed, 3);
        assert!(!flow.probe(true, None).remote_busy);

        // 3) 失敗・キャンセルでも remote_busy が解除されカウンタは増えない
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_remote_sync(RemoteSyncKind::Pull, true)
        else {
            panic!("expected Pull");
        };
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op.clone(), Err(GitOpErrorKind::Diverged)),
            Some(WriteOutcome::Failed {
                op,
                err: GitOpErrorKind::Diverged,
            })
        );
        assert!(!flow.is_remote_busy());
        assert_eq!(flow.remote_ops_completed(), 3);

        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_remote_sync(RemoteSyncKind::Push, true)
        else {
            panic!("expected Push");
        };
        assert!(
            flow.apply_write_done(req, repo_gen, op, Err(GitOpErrorKind::Cancelled))
                .is_none()
        );
        assert!(!flow.is_remote_busy());
        assert_eq!(flow.remote_ops_completed(), 3);

        // 4) cancel_all / reset_workspace で進行中リモート操作がキャンセルされ remote_busy も解除
        let WritePlan::Dispatch(Job::GitWrite { cancel, .. }) =
            flow.plan_remote_sync(RemoteSyncKind::Fetch, true)
        else {
            panic!("expected Fetch");
        };
        assert!(flow.is_remote_busy());
        flow.set_enabled(false);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(!flow.is_remote_busy());
        assert!(!flow.is_write_busy());

        // 5) Detached HEAD：Pull / Push は I-427、Fetch は許可
        let mut det_st = sample_status(r"C:\work\det", r"C:\work\det\.git", "");
        det_st.branch.detached = true;
        let mut det_flow = active_flow_with_status(&paths, det_st, r"C:\work\det");
        assert!(matches!(
            det_flow.plan_remote_sync(RemoteSyncKind::Pull, true),
            WritePlan::Notice(NOTICE_I427, I427_TEXT)
        ));
        assert!(matches!(
            det_flow.plan_remote_sync(RemoteSyncKind::Push, true),
            WritePlan::Notice(NOTICE_I427, I427_TEXT)
        ));
        assert!(matches!(
            det_flow.plan_remote_sync(RemoteSyncKind::Fetch, true),
            WritePlan::Dispatch(Job::GitWrite {
                op: GitWriteOp::Fetch,
                ..
            })
        ));

        // 6) 初期コミット前：Push は I-428、Fetch / Pull は許可
        let mut init_st = sample_status(r"C:\work\init", r"C:\work\init\.git", "");
        init_st.branch.initial = true;
        let mut init_flow = active_flow_with_status(&paths, init_st, r"C:\work\init");
        assert!(matches!(
            init_flow.plan_remote_sync(RemoteSyncKind::Push, true),
            WritePlan::Notice(NOTICE_I428, I428_TEXT)
        ));
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = init_flow.plan_remote_sync(RemoteSyncKind::Fetch, true)
        else {
            panic!("expected Fetch on initial repo");
        };
        let _ = init_flow.apply_write_done(req, repo_gen, op, Ok(()));
        assert!(matches!(
            init_flow.plan_remote_sync(RemoteSyncKind::Pull, true),
            WritePlan::Dispatch(Job::GitWrite {
                op: GitWriteOp::Pull,
                ..
            })
        ));

        // 7) 未解決コンフリクトあり：Pull / Push は I-416、Fetch は許可
        let mut conf_st = sample_status(r"C:\work\conf", r"C:\work\conf\.git", "");
        conf_st.changes.push(ChangeEntry {
            section: ChangeSection::Conflict,
            kind: ChangeKind::Conflict,
            repo_rel: "src/conf.rs".to_string(),
            ws_rel: "src/conf.rs".to_string(),
            is_dir: false,
            tracked_in_head: false,
        });
        let mut conf_flow = active_flow_with_status(&paths, conf_st, r"C:\work\conf");
        assert!(matches!(
            conf_flow.plan_remote_sync(RemoteSyncKind::Pull, true),
            WritePlan::Notice(NOTICE_I416, I416_TEXT)
        ));
        assert!(matches!(
            conf_flow.plan_remote_sync(RemoteSyncKind::Push, true),
            WritePlan::Notice(NOTICE_I416, I416_TEXT)
        ));
        assert!(matches!(
            conf_flow.plan_remote_sync(RemoteSyncKind::Fetch, true),
            WritePlan::Dispatch(Job::GitWrite {
                op: GitWriteOp::Fetch,
                ..
            })
        ));
    }

    #[test]
    fn stash_list_push_apply_pop_drop_confirm_and_cancel() {
        let paths = FakePaths::new();

        // 1) can_save_stash：追跡済み変更ありのみ true、未追跡のみ／クリーン／未初期化は false
        assert!(!GitFlow::new().can_save_stash());

        let mut untracked_only = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        untracked_only
            .changes
            .retain(|c| c.kind == ChangeKind::Untracked);
        let mut untracked_flow = active_flow_with_status(&paths, untracked_only, r"C:\work\repo");
        assert!(!untracked_flow.can_save_stash());
        assert!(matches!(
            untracked_flow.plan_stash_push(Some("wip".to_string()), true),
            WritePlan::Notice(NOTICE_I422, I422_TEXT)
        ));

        // コンフリクトあり → I-416
        let mut conf_st = sample_status(r"C:\work\conf", r"C:\work\conf\.git", "");
        conf_st.changes.push(ChangeEntry {
            section: ChangeSection::Conflict,
            kind: ChangeKind::Conflict,
            repo_rel: "src/conf.rs".to_string(),
            ws_rel: "src/conf.rs".to_string(),
            is_dir: false,
            tracked_in_head: false,
        });
        let mut conf_flow = active_flow_with_status(&paths, conf_st, r"C:\work\conf");
        assert!(conf_flow.can_save_stash());
        assert!(matches!(
            conf_flow.plan_stash_push(None, true),
            WritePlan::Notice(NOTICE_I416, I416_TEXT)
        ));

        // 2) Stash 一覧取得・前の要求キャンセル・cancel_stashes・世代照合・runner_calls
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");
        assert!(flow.can_save_stash());
        assert!(matches!(
            flow.plan_list_stashes(false),
            StashesPlan::Notice(NOTICE_I403, I403_TEXT)
        ));

        let StashesPlan::Dispatch(Job::GitListStashes {
            req: s_req1,
            cancel: s_cancel1,
            ..
        }) = flow.plan_list_stashes(true)
        else {
            panic!("expected first GitListStashes");
        };
        let StashesPlan::Dispatch(Job::GitListStashes {
            req: s_req2,
            repo_gen: s_gen2,
            ..
        }) = flow.plan_list_stashes(true)
        else {
            panic!("expected second GitListStashes");
        };
        assert!(s_cancel1.load(Ordering::Relaxed));
        assert!(flow.on_stashes_done(s_req1, s_gen2, Ok(vec![])).is_none());
        assert!(
            flow.on_stashes_done(s_req2, s_gen2 + 1, Ok(vec![]))
                .is_none()
        );
        let entries = vec![StashEntry {
            reference: "stash@{0}".to_string(),
            date: "2026-12-18 10:00".to_string(),
            message: "On main: wip".to_string(),
        }];
        assert_eq!(
            flow.on_stashes_done(s_req2, s_gen2, Ok(entries.clone())),
            Some(Ok(entries))
        );

        let StashesPlan::Dispatch(Job::GitListStashes {
            req: s_req3,
            repo_gen: s_gen3,
            cancel: s_cancel3,
            ..
        }) = flow.plan_list_stashes(true)
        else {
            panic!("expected third GitListStashes");
        };
        flow.cancel_stashes();
        assert!(s_cancel3.load(Ordering::Relaxed));
        assert!(flow.on_stashes_done(s_req3, s_gen3, Ok(vec![])).is_none());

        // 3) plan_stash_push：メッセージ検証・トリム・完了カウンタ
        for bad in ["line1\nline2", "a\0b", &"x".repeat(501)] {
            assert!(matches!(
                flow.plan_stash_push(Some(bad.to_string()), true),
                WritePlan::Notice(NOTICE_I422, I422_TEXT)
            ));
        }
        // 空白のみは None に正規化
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_stash_push(Some("   \t  ".to_string()), true)
        else {
            panic!("expected StashPush");
        };
        assert_eq!(op, GitWriteOp::StashPush { message: None });
        assert!(!flow.is_remote_busy());
        assert!(flow.is_write_busy());
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::StashOk(StashOpKind::Push))
        );

        // 非空メッセージは前後空白除去
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_stash_push(Some("  save wip  ".to_string()), true)
        else {
            panic!("expected StashPush with message");
        };
        assert_eq!(
            op,
            GitWriteOp::StashPush {
                message: Some("save wip".to_string())
            }
        );
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::StashOk(StashOpKind::Push))
        );

        // 4) Apply / Pop：不正 ref は I-422、正当 ref は Dispatch & 完了カウンタ
        for bad_ref in ["", "stash@{}", "stash@{abc}", "-p", "HEAD~1"] {
            assert!(matches!(
                flow.plan_stash_apply(bad_ref, true),
                WritePlan::Notice(NOTICE_I422, I422_TEXT)
            ));
            assert!(matches!(
                flow.plan_stash_pop(bad_ref, true),
                WritePlan::Notice(NOTICE_I422, I422_TEXT)
            ));
        }
        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_stash_apply("stash@{0}", true)
        else {
            panic!("expected StashApply");
        };
        assert_eq!(
            op,
            GitWriteOp::StashApply {
                stash_ref: "stash@{0}".to_string()
            }
        );
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::StashOk(StashOpKind::Apply))
        );

        let WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        }) = flow.plan_stash_pop("stash@{1}", true)
        else {
            panic!("expected StashPop");
        };
        assert_eq!(
            op,
            GitWriteOp::StashPop {
                stash_ref: "stash@{1}".to_string()
            }
        );
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::StashOk(StashOpKind::Pop))
        );

        // 5) Drop 確認フロー（不正 ref / キャンセル / 承認・実行 / リセット時の破棄）
        assert_eq!(
            flow.begin_stash_drop_confirm("bad".to_string(), "msg".to_string(), true),
            Err((NOTICE_I422, I422_TEXT))
        );
        assert_eq!(
            flow.begin_stash_drop_confirm("stash@{0}".to_string(), "msg".to_string(), false),
            Err((NOTICE_I403, I403_TEXT))
        );
        assert!(flow.confirm_stash_drop(true).is_none());

        assert_eq!(
            flow.begin_stash_drop_confirm(
                "stash@{0}".to_string(),
                "On main: wip".to_string(),
                true
            ),
            Ok(("stash@{0}".to_string(), "On main: wip".to_string()))
        );
        flow.cancel_stash_drop();
        assert!(flow.confirm_stash_drop(true).is_none());

        assert!(
            flow.begin_stash_drop_confirm(
                "stash@{2}".to_string(),
                "On main: old".to_string(),
                true
            )
            .is_ok()
        );
        let Some(WritePlan::Dispatch(Job::GitWrite {
            req, repo_gen, op, ..
        })) = flow.confirm_stash_drop(true)
        else {
            panic!("expected StashDrop dispatch");
        };
        assert_eq!(
            op,
            GitWriteOp::StashDrop {
                stash_ref: "stash@{2}".to_string()
            }
        );
        // 実行中は次の drop 確認開始も I-421
        assert_eq!(
            flow.begin_stash_drop_confirm("stash@{0}".to_string(), "m".to_string(), true),
            Err((NOTICE_I421, I421_TEXT))
        );
        assert_eq!(
            flow.apply_write_done(req, repo_gen, op, Ok(())),
            Some(WriteOutcome::StashOk(StashOpKind::Drop))
        );
        assert_eq!(flow.stash_ops_completed(), 5);
        assert_eq!(flow.probe(true, None).stash_ops_completed, 5);

        // ワークスペースリセットで pending_stash_drop と in_flight_stashes が解放される
        assert!(
            flow.begin_stash_drop_confirm("stash@{0}".to_string(), "m".to_string(), true)
                .is_ok()
        );
        let StashesPlan::Dispatch(Job::GitListStashes { cancel: sc, .. }) =
            flow.plan_list_stashes(true)
        else {
            panic!("expected list stashes");
        };
        let _ = flow.reset_workspace(None, true);
        assert!(sc.load(Ordering::Relaxed));
        assert!(flow.confirm_stash_drop(true).is_none());
    }

    #[test]
    fn file_history_blame_commit_diff_and_probe_view_telemetry() {
        let paths = FakePaths::new();
        let st = sample_status(r"C:\work\repo", r"C:\work\repo\.git", "");
        let mut flow = active_flow_with_status(&paths, st, r"C:\work\repo");

        let clean_tab = make_file_tab(1, r"C:\work\repo\src\clean.rs", "line0\nline1\nline2\n");
        let untitled_tab = Tab::new_untitled(TabId(2), 1, ulide_core::buffer::Eol::Lf);
        let outside_tab = make_file_tab(3, r"C:\other\ext.rs", "x\n");
        let untracked_tab = make_file_tab(4, r"C:\work\repo\notes.txt", "note\n");
        let ignored_tab = make_file_tab(5, r"C:\work\repo\target\out.log", "log\n");
        let diff_tab = make_diff_tab(6, r"C:\work\repo\src\main.rs", "src/main.rs", false);

        // 1) plan_file_history：利用不可・対象外・クリーン追跡・仮想タブからの解決
        assert!(matches!(
            flow.plan_file_history(Some(&clean_tab), false, &paths),
            UnifiedPlan::Notice(NOTICE_I403, I403_TEXT)
        ));
        for bad_tab in [
            None,
            Some(&untitled_tab),
            Some(&outside_tab),
            Some(&untracked_tab),
            Some(&ignored_tab),
        ] {
            assert!(matches!(
                flow.plan_file_history(bad_tab, true, &paths),
                UnifiedPlan::Notice(NOTICE_I433, I433_TEXT)
            ));
        }

        // 初期コミット前は History / Blame とも対象外
        let mut init_st = sample_status(r"C:\work\init", r"C:\work\init\.git", "");
        init_st.branch.initial = true;
        let mut init_flow = active_flow_with_status(&paths, init_st, r"C:\work\init");
        let init_tab = make_file_tab(10, r"C:\work\init\src\main.rs", "a\n");
        assert!(matches!(
            init_flow.plan_file_history(Some(&init_tab), true, &paths),
            UnifiedPlan::Notice(NOTICE_I433, I433_TEXT)
        ));
        assert!(matches!(
            init_flow.plan_blame(Some(&init_tab), true, &paths),
            UnifiedPlan::Notice(NOTICE_I434, I434_TEXT)
        ));

        // クリーン追跡ファイルで History 発行 → 続けて仮想 Diff タブから発行すると前の要求がキャンセルされる
        let UnifiedPlan::Dispatch(Job::GitFileHistory {
            req: h_req1,
            repo_rel: h_rel1,
            cancel: h_cancel1,
            ..
        }) = flow.plan_file_history(Some(&clean_tab), true, &paths)
        else {
            panic!("expected GitFileHistory for clean tracked file");
        };
        assert_eq!(h_rel1, "src/clean.rs");

        let UnifiedPlan::Dispatch(Job::GitFileHistory {
            req: h_req2,
            repo_gen: h_gen2,
            source_path: h_src2,
            repo_rel: h_rel2,
            ..
        }) = flow.plan_file_history(Some(&diff_tab), true, &paths)
        else {
            panic!("expected GitFileHistory from virtual diff tab");
        };
        assert!(h_cancel1.load(Ordering::Relaxed));
        assert_eq!(h_src2, PathBuf::from(r"C:\work\repo\src\main.rs"));
        assert_eq!(h_rel2, "src/main.rs");

        // 2) on_file_history_done：古い req 無視・空→I-433・成功→OpenHistory・失敗／キャンセル
        assert!(
            flow.on_file_history_done(
                h_req1,
                h_gen2,
                h_src2.clone(),
                h_rel2.clone(),
                Ok((vec![], false))
            )
            .is_none()
        );
        let oid1 = CommitOid::parse("1234567890abcdef1234567890abcdef12345678").expect("oid1");
        let log_entries = vec![FileLogEntry {
            oid: oid1,
            short_oid: "12345678".to_string(),
            date: "2026-12-18".to_string(),
            author: "Alice".to_string(),
            subject: "init".to_string(),
        }];
        let Some(HistoryOutcome::OpenHistory {
            source_path,
            repo_rel,
            text,
            line_oids,
            truncated,
        }) = flow.on_file_history_done(
            h_req2,
            h_gen2,
            h_src2.clone(),
            h_rel2.clone(),
            Ok((log_entries, true)),
        )
        else {
            panic!("expected OpenHistory");
        };
        assert_eq!(source_path, h_src2);
        assert_eq!(repo_rel, "src/main.rs");
        assert!(truncated);
        assert_eq!(text.split('\n').count(), line_oids.len());
        assert_eq!(line_oids[3], oid1);
        assert_eq!(flow.history_opens_completed(), 1);

        // 空結果 → I-433、キャンセル → None、エラー → I-433
        let UnifiedPlan::Dispatch(Job::GitFileHistory { req, repo_gen, .. }) =
            flow.plan_file_history(Some(&clean_tab), true, &paths)
        else {
            panic!("expected GitFileHistory");
        };
        assert_eq!(
            flow.on_file_history_done(
                req,
                repo_gen,
                PathBuf::from(r"C:\work\repo\src\clean.rs"),
                "src/clean.rs".to_string(),
                Ok((vec![], false)),
            ),
            Some(HistoryOutcome::Notice(NOTICE_I433, I433_TEXT))
        );
        let UnifiedPlan::Dispatch(Job::GitFileHistory { req, repo_gen, .. }) =
            flow.plan_file_history(Some(&clean_tab), true, &paths)
        else {
            panic!("expected GitFileHistory");
        };
        assert!(
            flow.on_file_history_done(
                req,
                repo_gen,
                PathBuf::from(r"C:\work\repo\src\clean.rs"),
                "src/clean.rs".to_string(),
                Err(GitError::Cancelled),
            )
            .is_none()
        );
        let UnifiedPlan::Dispatch(Job::GitFileHistory { req, repo_gen, .. }) =
            flow.plan_file_history(Some(&clean_tab), true, &paths)
        else {
            panic!("expected GitFileHistory");
        };
        assert_eq!(
            flow.on_file_history_done(
                req,
                repo_gen,
                PathBuf::from(r"C:\work\repo\src\clean.rs"),
                "src/clean.rs".to_string(),
                Err(GitError::TimedOut),
            ),
            Some(HistoryOutcome::Notice(NOTICE_I433, I433_TEXT))
        );

        // 3) plan_blame & on_blame_done：対象外・大容量 I-407・カーソル行維持＆クランプ・仮想タブ
        for bad_tab in [
            None,
            Some(&untitled_tab),
            Some(&outside_tab),
            Some(&untracked_tab),
            Some(&ignored_tab),
        ] {
            assert!(matches!(
                flow.plan_blame(bad_tab, true, &paths),
                UnifiedPlan::Notice(NOTICE_I434, I434_TEXT)
            ));
        }
        let big_tab = make_file_tab(
            7,
            r"C:\work\repo\src\big.rs",
            &"a".repeat(MAX_DIFF_FILE_BYTES + 1),
        );
        assert!(matches!(
            flow.plan_blame(Some(&big_tab), true, &paths),
            UnifiedPlan::Notice(NOTICE_I407, I407_TEXT)
        ));

        // 通常タブのカーソルを 2 行目へ移動して Blame 発行
        let mut cursor_tab =
            make_file_tab(8, r"C:\work\repo\src\clean.rs", "line0\nline1\nline2\n");
        let line2_pos = cursor_tab.editor.buffer.line_start(2);
        cursor_tab.editor.sel = ulide_core::editor::Selection::caret(line2_pos);
        assert_eq!(cursor_tab.editor.cursor_line_col().0, 2);

        let UnifiedPlan::Dispatch(Job::GitBlame {
            req: b_req,
            repo_gen: b_gen,
            target_line: b_target,
            ..
        }) = flow.plan_blame(Some(&cursor_tab), true, &paths)
        else {
            panic!("expected GitBlame");
        };
        assert_eq!(b_target, 2);

        // 2 行しか返らなければ target_line=2 は 1 へクランプされる
        let blame_lines = vec![
            BlameLine {
                oid: oid1,
                date: "2026-12-18".to_string(),
                author: "Alice".to_string(),
                content: "line0".to_string(),
            },
            BlameLine {
                oid: CommitOid::EMPTY,
                date: String::new(),
                author: String::new(),
                content: "line1".to_string(),
            },
        ];
        let Some(BlameOutcome::OpenBlame {
            text: blame_text,
            line_oids: blame_oids,
            target_line,
            truncated,
            ..
        }) = flow.on_blame_done(
            b_req,
            b_gen,
            PathBuf::from(r"C:\work\repo\src\clean.rs"),
            "src/clean.rs".to_string(),
            b_target,
            Ok((blame_lines, false)),
        )
        else {
            panic!("expected OpenBlame");
        };
        assert_eq!(target_line, 1);
        assert!(!truncated);
        assert_eq!(blame_oids, vec![oid1, CommitOid::EMPTY]);
        assert!(blame_text.contains("(未コミット)"));
        assert_eq!(flow.history_opens_completed(), 2);

        // 仮想 Blame タブからの再 Blame はカーソル行を維持、他仮想タブ（Diff）からは 0 行目
        let mut blame_tab = Tab::from_git_view(
            TabId(9),
            PathBuf::from(r"C:\work\repo\src\clean.rs"),
            "src/clean.rs".to_string(),
            DiffScope::Blame,
            &blame_text,
            Vec::new(),
            Vec::new(),
            blame_oids,
            false,
        );
        let b_pos1 = blame_tab.editor.buffer.line_start(1);
        blame_tab.editor.sel = ulide_core::editor::Selection::caret(b_pos1);
        let UnifiedPlan::Dispatch(Job::GitBlame { target_line, .. }) =
            flow.plan_blame(Some(&blame_tab), true, &paths)
        else {
            panic!("expected GitBlame from Blame tab");
        };
        assert_eq!(target_line, 1);

        let UnifiedPlan::Dispatch(Job::GitBlame {
            req,
            repo_gen,
            target_line,
            ..
        }) = flow.plan_blame(Some(&diff_tab), true, &paths)
        else {
            panic!("expected GitBlame from Diff tab");
        };
        assert_eq!(target_line, 0);
        // 空結果 → I-434
        assert_eq!(
            flow.on_blame_done(
                req,
                repo_gen,
                PathBuf::from(r"C:\work\repo\src\main.rs"),
                "src/main.rs".to_string(),
                0,
                Ok((vec![], false)),
            ),
            Some(BlameOutcome::Notice(NOTICE_I434, I434_TEXT))
        );

        // History / Blame 仮想タブ上で plan_unified_diff は I-413（非対応スコープ送信防止）
        assert!(matches!(
            flow.plan_unified_diff(true, &blame_tab, &paths),
            UnifiedPlan::Notice(NOTICE_I413, I413_TEXT)
        ));

        // 4) plan_commit_diff & on_unified_diff_done（DiffScope::Commit のみ history_opens_completed 加算）
        assert!(matches!(
            flow.plan_commit_diff(
                PathBuf::from(r"C:\work\repo\src\main.rs"),
                "src/main.rs".to_string(),
                CommitOid::EMPTY,
                true,
            ),
            UnifiedPlan::Notice(NOTICE_I435, I435_TEXT)
        ));
        let UnifiedPlan::Dispatch(Job::GitShowCommitDiff {
            req, repo_gen, oid, ..
        }) = flow.plan_commit_diff(
            PathBuf::from(r"C:\work\repo\src\main.rs"),
            "src/main.rs".to_string(),
            oid1,
            true,
        )
        else {
            panic!("expected GitShowCommitDiff");
        };
        assert_eq!(oid, oid1);
        let commit_out = flow.on_unified_diff_done(
            req,
            repo_gen,
            PathBuf::from(r"C:\work\repo\src\main.rs"),
            "src/main.rs".to_string(),
            DiffScope::Commit(oid1),
            false,
            Ok(UnifiedDiff::Text {
                text: "@@ -1 +1 @@\n+hi".to_string(),
                line_kinds: vec![DiffLineKind::Hunk, DiffLineKind::Added],
                hunk_lines: vec![0],
                truncated: false,
            }),
        );
        assert!(matches!(
            commit_out,
            Some(UnifiedOutcome::OpenDiff {
                scope: DiffScope::Commit(o),
                ..
            }) if o == oid1
        ));
        assert_eq!(flow.history_opens_completed(), 3);

        // 5) GitProbe の単位 #24 フィールド（active_git_view の全 5 値・カウンタ）
        let history_tab = Tab::from_git_view(
            TabId(11),
            PathBuf::from(r"C:\work\repo\src\main.rs"),
            "src/main.rs".to_string(),
            DiffScope::History,
            &text,
            Vec::new(),
            Vec::new(),
            line_oids,
            false,
        );
        let commit_tab = make_diff_tab_scoped(
            12,
            r"C:\work\repo\src\main.rs",
            "src/main.rs",
            DiffScope::Commit(oid1),
            false,
        );
        let p_norm = flow.probe_for_tab(true, Some(&clean_tab));
        assert_eq!(p_norm.active_git_view, "none");
        assert_eq!(p_norm.history_opens_completed, 3);
        assert!(!p_norm.stash_picker_open);
        assert_eq!(p_norm.stash_picker_count, 0);
        assert!(!p_norm.stash_picker_can_save);

        assert_eq!(
            flow.probe_for_tab(true, Some(&diff_tab)).active_git_view,
            "diff"
        );
        assert_eq!(
            flow.probe_for_tab(true, Some(&history_tab)).active_git_view,
            "history"
        );
        assert_eq!(
            flow.probe_for_tab(true, Some(&blame_tab)).active_git_view,
            "blame"
        );
        assert_eq!(
            flow.probe_for_tab(true, Some(&commit_tab)).active_git_view,
            "commit_diff"
        );
    }
}
