//! M-003 `Workers`（単位 #3 の部分集合：research R-06）。重い処理（読み込み・保存・保存先の存在確認）を
//! UI スレッドの外で実行する。
//!
//! - レーン（`Lane::Io`／`Lane::Scan`／`Lane::Git`）ごとに **最初の `submit` でスレッドを作る**（M-03：起動予算を使わない）。
//!   `Scan` のスレッドは最初の検索（`Job::Find`、単位 #7）まで、`Git` のスレッドは最初の Git 状態・差分要求
//!   （単位 #21）まで作られない。スタック 256 KiB、名前 `ulide-worker-io`／`ulide-worker-scan`／`ulide-worker-git`。
//!   待機中はチャネルの受信で止まっているだけ（CPU 0）。
//! - ジョブは `catch_unwind` で囲み、パニックは `CoreError::Internal`（E-901）にして結果を返す。
//! - 結果は `mpsc` に送って `UiWaker::wake()`。UI 側は `try_recv`／`drain` で空になるまで処理する（M-16）。
//! - 取り消しは `Arc<AtomicBool>`。`load` が区切りで確認する（R-04）。取り消した読み込みは `Cancelled` を返す。
//! - ツリーのファイル操作（単位 #9：作成・名前変更・ごみ箱・完全削除）も `Io` レーン（読み込み・保存と同じ FIFO：R-03、
//!   A-023）。操作の後に `check` のパスを `stat` して実在を `affected` に入れる（A-011）。
//! - 進み具合（I-002、FR-013）：1 MB を超えるファイルだけ、1 MiB ごとに `Notify::Progress`。

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

use ulide_core::CoreError;
use ulide_core::buffer::{BufferSnapshot, Eol};
use ulide_core::fileio::{self, Loaded, SaveJob};
use ulide_core::git::{
    BlameLine, BranchItem, CommitOid, DiffHunk, DiffScope, FileLogEntry, RepoOperation, RepoStatus,
    StashEntry, UnifiedDiff, parse_blame_porcelain, parse_branches, parse_diff_hunks,
    parse_file_log, parse_rev_parse, parse_stash_list, parse_status, parse_unified_diff,
};
use ulide_core::recovery::store::{
    BatchResult, Candidate, RestoreError, Restored, ScanResult, SnapItem, SnapOutcome, Store,
};
use ulide_core::search::{Matches, Query, find_all};
use ulide_core::workspace::index::{self, IndexChunk, IndexCursor, QueryResult};
use ulide_core::workspace::{ExcludeRules, NodeId, natural};
use ulide_platform::fs::{DirEntry, FileStat, FsOps, Recycle, RecycleOutcome, SaveOutcome};
use ulide_platform::git::{GitError, GitOp, GitRunner, NoGitRunner};
use ulide_platform::ui::UiWaker;
use ulide_platform::watch::WatchEvent;
use ulide_platform::{ErrorKind, PlatformError};

/// ワーカーのスタック（M-003：256 KiB）。
const WORKER_STACK: usize = 256 * 1024;
/// 進み具合を出す最小のファイルの大きさ（1 MB：I-002）。
const PROGRESS_MIN_TOTAL: u64 = 1_000_000;
/// 進み具合の間隔（1 MiB）。
const PROGRESS_STEP: u64 = 1024 * 1024;
/// `shutdown` が待つ最大の時間（M-003：1 秒）。
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);
/// Git コマンド 1 回あたりのタイムアウト（単位 #21：5 秒）。
pub const GIT_TIMEOUT: Duration = Duration::from_secs(5);
/// リモート同期コマンド（Fetch / Pull / Push）のタイムアウト（単位 #24：30 秒）。
pub const GIT_REMOTE_TIMEOUT: Duration = Duration::from_secs(30);

/// ジョブを実行するレーン（M-003 §4.1）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// 読み込み・保存・保存先の存在確認
    Io,
    /// 列挙・名前一覧・検索（単位 #7 の `Find` が最初の利用者。スレッドは最初の `Find` で作る）
    Scan,
    /// Git の状態・差分取得（単位 #21。最初の Git ジョブまでスレッドを作らない）
    Git,
}

impl Lane {
    fn index(self) -> usize {
        match self {
            Lane::Io => 0,
            Lane::Scan => 1,
            Lane::Git => 2,
        }
    }

    fn thread_name(self) -> &'static str {
        match self {
            Lane::Io => "ulide-worker-io",
            Lane::Scan => "ulide-worker-scan",
            Lane::Git => "ulide-worker-git",
        }
    }
}

/// `Job::GitStatus` の結果種別（単位 #21）。
#[derive(Debug)]
pub enum GitStatusOutcome {
    Ready(Box<RepoStatus>),
    NotARepo,
    NotInstalled,
    TimedOut,
    Cancelled,
    Failed,
}

/// Git 書き込み・ブランチ／Stash 一覧操作のエラー分類（単位 #23・#24）。
/// 生のコマンド出力を UI へ流さず定型エラーへ写像する。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitOpErrorKind {
    IdentityMissing,
    CheckoutConflict,
    BranchAlreadyExists,
    IndexLocked,
    NoUpstream,
    NoRemote,
    Diverged,
    NonFastForward,
    AuthFailed,
    NetworkError,
    NothingToStash,
    StashConflict,
    TimedOut,
    Cancelled,
    Other,
}

/// Git コマンド失敗時の出力バイト列からエラー種別を判定する（出力内容はログしない）。
pub fn classify_git_error(output: &[u8]) -> GitOpErrorKind {
    let lower = String::from_utf8_lossy(output).to_ascii_lowercase();
    if lower.contains("please tell me who you are")
        || lower.contains("author identity unknown")
        || lower.contains("unable to auto-detect email")
    {
        GitOpErrorKind::IdentityMissing
    } else if lower.contains("index.lock")
        || (lower.contains("unable to create") && lower.contains("lock"))
    {
        GitOpErrorKind::IndexLocked
    } else if lower.contains("no local changes to save") {
        GitOpErrorKind::NothingToStash
    } else if lower.contains("no tracking information")
        || lower.contains("has no upstream branch")
        || lower.contains("no upstream configured")
        || lower.contains("specify which branch you want to merge")
    {
        GitOpErrorKind::NoUpstream
    } else if lower.contains("no configured push destination")
        || lower.contains("no such remote")
        || lower.contains("does not appear to be a git repository")
    {
        GitOpErrorKind::NoRemote
    } else if lower.contains("not possible to fast-forward") || lower.contains("diverging branches")
    {
        GitOpErrorKind::Diverged
    } else if lower.contains("non-fast-forward")
        || lower.contains("fetch first")
        || lower.contains("[rejected]")
    {
        GitOpErrorKind::NonFastForward
    } else if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("permission denied (publickey)")
        || lower.contains("terminal prompts disabled")
    {
        GitOpErrorKind::AuthFailed
    } else if lower.contains("could not resolve host")
        || lower.contains("failed to connect")
        || lower.contains("unable to access")
        || lower.contains("connection timed out")
        || lower.contains("network is unreachable")
        || lower.contains("could not read from remote repository")
    {
        GitOpErrorKind::NetworkError
    } else if lower.contains("could not restore untracked")
        || lower.contains("merge conflict")
        || lower.contains("conflict (")
    {
        GitOpErrorKind::StashConflict
    } else if lower.contains("would be overwritten")
        || lower.contains("local changes to the following files")
        || lower.contains("needs merge")
        || lower.contains("unmerged")
    {
        GitOpErrorKind::CheckoutConflict
    } else if lower.contains("already exists") {
        GitOpErrorKind::BranchAlreadyExists
    } else {
        GitOpErrorKind::Other
    }
}

/// `Job::GitWrite` が実行する書き込み系 Git 操作（単位 #23・#24）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitWriteOp {
    StageFile {
        repo_rel: String,
    },
    StageAll {
        scope_rel: Option<String>,
    },
    UnstageFile {
        repo_rel: String,
        initial: bool,
    },
    UnstageAll {
        scope_rel: Option<String>,
        initial: bool,
    },
    Commit {
        message: String,
    },
    SwitchBranch {
        name: String,
    },
    CreateBranch {
        name: String,
    },
    Fetch,
    Pull,
    Push,
    StashPush {
        message: Option<String>,
    },
    StashApply {
        stash_ref: String,
    },
    StashPop {
        stash_ref: String,
    },
    StashDrop {
        stash_ref: String,
    },
}

impl GitWriteOp {
    /// リモート同期操作（Fetch / Pull / Push）か。
    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Fetch | Self::Pull | Self::Push)
    }

    /// 操作に応じたタイムアウト（リモート同期は 30 秒、ローカル操作は 5 秒）。
    pub fn timeout(&self) -> Duration {
        if self.is_remote() {
            GIT_REMOTE_TIMEOUT
        } else {
            GIT_TIMEOUT
        }
    }

    fn to_git_op(&self) -> GitOp {
        match self {
            GitWriteOp::StageFile { repo_rel } => GitOp::StageFile {
                repo_rel: repo_rel.clone(),
            },
            GitWriteOp::StageAll { scope_rel } => GitOp::StageAll {
                scope_rel: scope_rel.clone(),
            },
            GitWriteOp::UnstageFile { repo_rel, initial } => GitOp::UnstageFile {
                repo_rel: repo_rel.clone(),
                initial: *initial,
            },
            GitWriteOp::UnstageAll { scope_rel, initial } => GitOp::UnstageAll {
                scope_rel: scope_rel.clone(),
                initial: *initial,
            },
            GitWriteOp::Commit { message } => GitOp::Commit {
                message: message.clone(),
            },
            GitWriteOp::SwitchBranch { name } => GitOp::SwitchBranch { name: name.clone() },
            GitWriteOp::CreateBranch { name } => GitOp::CreateBranch { name: name.clone() },
            GitWriteOp::Fetch => GitOp::Fetch,
            GitWriteOp::Pull => GitOp::Pull,
            GitWriteOp::Push => GitOp::Push,
            GitWriteOp::StashPush { message } => GitOp::StashPush {
                message: message.clone(),
            },
            GitWriteOp::StashApply { stash_ref } => GitOp::StashApply {
                stash_ref: stash_ref.clone(),
            },
            GitWriteOp::StashPop { stash_ref } => GitOp::StashPop {
                stash_ref: stash_ref.clone(),
            },
            GitWriteOp::StashDrop { stash_ref } => GitOp::StashDrop {
                stash_ref: stash_ref.clone(),
            },
        }
    }
}

/// `Job::CreateEntry` が作るものの種類（単位 #9）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
}

/// 退避ストアのジョブ（単位 #11、data-model §3.2）。すべて `Lane::Io`（`Job::Recovery` が強制する）。
/// `idx` は `ScanResult.candidates` の番号。`Candidate` は `Clone` なので、ジョブに載せて渡す
/// （ワーカー側に候補の一覧を持たない）。
#[derive(Debug)]
pub enum RecoveryJob {
    SnapshotBatch {
        items: Vec<SnapItem>,
        now_ms: u64,
    },
    Remove {
        tabs: Vec<u32>,
    },
    Finish {
        keep: bool,
    },
    Scan,
    ReadEntry {
        idx: usize,
        cand: Candidate,
    },
    Discard {
        idx: usize,
        cand: Candidate,
    },
    Release,
    /// 試験専用（`WM_APP + 0x54` wParam 2）：本体は `panic!`。
    PerfPanic,
}

/// 退避ストアのジョブの結果（`Notify::Recovery`）。
#[derive(Debug)]
pub enum RecoveryNote {
    Batch {
        result: BatchResult,
        worker_ms: f32,
    },
    /// `Remove` の失敗数（0 なら全部成功）
    Removed(usize),
    Found(ScanResult),
    EntryRead {
        idx: usize,
        result: Result<Restored, RestoreError>,
    },
    Discarded {
        idx: usize,
        ok: bool,
    },
    Released,
    /// 試験専用の `PerfPanic` がパニックした（E-901 を出す：contracts/perf-cli.md E229）
    Panicked,
}

/// ワーカーへ渡すジョブ（data-model §7）。所有権を移した値だけを持つ。`req` は controller が振る通し番号。
pub enum Job {
    Load {
        req: u64,
        path: PathBuf,
        new_file_eol: Eol,
    },
    Save {
        req: u64,
        job: SaveJob,
    },
    /// 別名保存の保存先の存在確認（C-005／AlreadyExists の判定用）
    Stat {
        req: u64,
        path: PathBuf,
    },
    /// 変更通知を受けたタブを保存と同じ順序で確認する（M-003 §4、R-04）。
    StatTabs {
        req: u64,
        items: Vec<(u32, PathBuf)>,
    },
    /// 変更された名前を名前索引に反映する前に種類を分類する（M-003 §4、R-09）。
    ClassifyPaths {
        req: u64,
        rev: u64,
        root: PathBuf,
        rels: Vec<String>,
    },
    /// 検索（`Lane::Scan`）。`snapshot` の内容から `query` の一致を最大 `limit` 件探す（単位 #7、R-03）。
    Find {
        req: u64,
        tab: u32,
        snapshot: BufferSnapshot,
        query: Query,
        limit: usize,
    },
    /// フォルダの直下の列挙（`Lane::Scan`、単位 #8 の R-01・R-04）。塊ごとに除外 → 並べ替えて
    /// `DirListed { last: false }` を送り、最後に `last: true` と結果を送る。`rel_dir` は `path` のルートからの
    /// 相対パス（`/` 区切り）。
    ListDir {
        req: u64,
        rev: u64,
        node: NodeId,
        path: PathBuf,
        rel_dir: String,
        rules: Arc<ExcludeRules>,
    },
    /// 名前一覧の作成の 1 区切り（最長 `SLICE_BUDGET`：R-01）。続きは UI が結果を受けてから出し直す。
    IndexSlice {
        req: u64,
        rev: u64,
        rules: Arc<ExcludeRules>,
        cursor: IndexCursor,
        /// 残りの件数（`INDEX_CAP - len`）
        cap: usize,
    },
    /// 10 万件を超える名前一覧の検索（S-32、FR-029a）。塊は `Arc` の複製だけで共有する。
    QueryIndex {
        req: u64,
        chunks: Vec<Arc<IndexChunk>>,
        term: String,
    },
    /// 空のファイル・フォルダを作る（`Lane::Io`、単位 #9：R-03）。結果は `Notify::OpDone`（`affected` は空）。
    CreateEntry {
        req: u64,
        path: PathBuf,
        kind: EntryKind,
    },
    /// 名前変更（`Lane::Io`）。`check` は配下のタブ（操作の後に実在を確かめる：A-011）。結果は `Notify::OpDone`。
    RenameEntry {
        req: u64,
        from: PathBuf,
        to: PathBuf,
        check: Vec<PathBuf>,
    },
    /// ごみ箱へ移す（`Lane::Io`）。結果は `Notify::RecycleDone`。
    RecycleEntry {
        req: u64,
        path: PathBuf,
        check: Vec<PathBuf>,
    },
    /// ごみ箱を通さず削除する（`Lane::Io`）。結果は `Notify::OpDone`。
    DeletePermanent {
        req: u64,
        path: PathBuf,
        check: Vec<PathBuf>,
    },
    /// 削除を待つ間に先行の読み込みで判明した実パスを確かめる（A-011、A-020）。
    VerifyRemoved {
        req: u64,
        check: Vec<PathBuf>,
    },
    /// 退避ストアの操作（`Lane::Io` 固定：Save と同じ FIFO）。結果は `Notify::Recovery`。
    Recovery {
        store: Arc<Mutex<Store>>,
        job: RecoveryJob,
    },
    /// Git リポジトリ検出・状態取得（`Lane::Git` 固定、単位 #21）。結果は `Notify::GitStatus`。
    GitStatus {
        req: u64,
        repo_gen: u64,
        ws_root: PathBuf,
        manual: bool,
        known_repo: Option<(PathBuf, PathBuf, String)>,
        cancel: Arc<AtomicBool>,
    },
    /// ガター行差分の取得（`Lane::Git` 固定、単位 #21）。結果は `Notify::GitDiff`。
    GitDiff {
        req: u64,
        repo_gen: u64,
        tab: u32,
        doc_rev: u64,
        repo_root: PathBuf,
        repo_rel: String,
        cancel: Arc<AtomicBool>,
    },
    /// ユニファイド差分（`--unified=3`、HEAD／ステージ／作業ツリー）の取得（`Lane::Git` 固定、単位 #22・#23）。
    /// 結果は `Notify::GitDiffUnified`。
    GitDiffUnified {
        req: u64,
        repo_gen: u64,
        repo_root: PathBuf,
        repo_rel: String,
        source_path: PathBuf,
        scope: DiffScope,
        warn_unsaved: bool,
        cancel: Arc<AtomicBool>,
    },
    /// 確認付き変更破棄（`worktree_only = false`: `checkout HEAD --` 単位 #22、
    /// `worktree_only = true`: `checkout --` 単位 #23 A-001）と復元直後の再読み込み（`Lane::Git` 固定）。
    /// 結果は `Notify::GitDiscard`。
    GitDiscard {
        req: u64,
        repo_gen: u64,
        tab_id: u32,
        repo_root: PathBuf,
        repo_rel: String,
        path: PathBuf,
        worktree_only: bool,
        cancel: Arc<AtomicBool>,
    },
    /// 書き込み系 Git 操作（ステージ・アンステージ・コミット・ブランチ切替／作成：`Lane::Git` 固定、単位 #23）。
    /// 結果は `Notify::GitWriteDone`。
    GitWrite {
        req: u64,
        repo_gen: u64,
        repo_root: PathBuf,
        op: GitWriteOp,
        cancel: Arc<AtomicBool>,
    },
    /// ローカルブランチ一覧取得（`for-each-ref`：`Lane::Git` 固定、単位 #23）。
    /// 結果は `Notify::GitBranches`。
    GitListBranches {
        req: u64,
        repo_gen: u64,
        repo_root: PathBuf,
        cancel: Arc<AtomicBool>,
    },
    /// Stash 一覧取得（`stash list`：`Lane::Git` 固定、単位 #24）。
    /// 結果は `Notify::GitStashes`。
    GitListStashes {
        req: u64,
        repo_gen: u64,
        repo_root: PathBuf,
        cancel: Arc<AtomicBool>,
    },
    /// ファイルのコミット履歴取得（`log --follow`：`Lane::Git` 固定、単位 #24）。
    /// 結果は `Notify::GitFileHistory`。
    GitFileHistory {
        req: u64,
        repo_gen: u64,
        repo_root: PathBuf,
        repo_rel: String,
        source_path: PathBuf,
        cancel: Arc<AtomicBool>,
    },
    /// ファイルの Blame 取得（`blame --porcelain`：`Lane::Git` 固定、単位 #24）。
    /// 結果は `Notify::GitBlame`。
    GitBlame {
        req: u64,
        repo_gen: u64,
        repo_root: PathBuf,
        repo_rel: String,
        source_path: PathBuf,
        target_line: usize,
        cancel: Arc<AtomicBool>,
    },
    /// 指定コミットの対象ファイル差分取得（`show`：`Lane::Git` 固定、単位 #24）。
    /// 結果は `Notify::GitDiffUnified`（`scope: DiffScope::Commit(oid)`、`warn_unsaved: false`）。
    GitShowCommitDiff {
        req: u64,
        repo_gen: u64,
        repo_root: PathBuf,
        repo_rel: String,
        source_path: PathBuf,
        oid: CommitOid,
        cancel: Arc<AtomicBool>,
    },
    Shutdown,
}

impl std::fmt::Debug for Job {
    /// `Store` は `Debug` を持たないので、`Recovery` だけジョブの内容を出す（残りは `Shutdown` 以外ほぼ使わない）。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Job::Recovery { job, .. } => f.debug_struct("Recovery").field("job", job).finish(),
            Job::Shutdown => f.write_str("Shutdown"),
            _ => f.write_str("Job(..)"),
        }
    }
}

/// ワーカーから UI スレッドへの結果（data-model §7）。
#[derive(Debug)]
pub enum Notify {
    Progress {
        req: u64,
        done: u64,
        total: u64,
    },
    Loaded {
        req: u64,
        result: Result<Loaded, CoreError>,
    },
    Saved {
        req: u64,
        result: Result<SaveOutcome, CoreError>,
        state_id: u64,
    },
    Stat {
        req: u64,
        result: Result<FileStat, CoreError>,
    },
    TabsStat {
        req: u64,
        results: Vec<(u32, Result<FileStat, ErrorKind>)>,
    },
    Classified {
        req: u64,
        rev: u64,
        files: Vec<(String, String)>,
        dirs: Vec<String>,
    },
    FsChanged(WatchEvent),
    /// 検索の結果。`revision` は検索した `snapshot` の版。`None` は取り消し（またはジョブの失敗）。
    Found {
        req: u64,
        tab: u32,
        revision: u64,
        result: Option<Matches>,
    },
    /// 列挙の塊（並べ済み：`(項目, 名前の UTF-8 表現)`）。`last` の通知は塊が空で `result` を持つ
    /// （`last: false` の `result` は常に `Ok`）。
    DirListed {
        req: u64,
        rev: u64,
        node: NodeId,
        chunk: Vec<(DirEntry, String)>,
        last: bool,
        result: Result<(), PlatformError>,
    },
    /// 名前一覧の 1 区切りの結果。`cursor` が None なら完了（または打ち切り・取り消し）。
    IndexChunk {
        req: u64,
        rev: u64,
        chunk: IndexChunk,
        cursor: Option<IndexCursor>,
        truncated: bool,
    },
    /// `QueryIndex` の結果。
    QueryDone {
        req: u64,
        result: QueryResult,
    },
    /// 作成・名前変更・完全削除の結果（単位 #9）。`affected` は `check` の各タブのパスが操作の後も実在するか。
    OpDone {
        req: u64,
        result: Result<(), CoreError>,
        affected: Vec<(PathBuf, bool)>,
    },
    /// ごみ箱への移動の結果（単位 #9）。`CannotRecycle` は何も削除していない（IF-004 §5）。
    RecycleDone {
        req: u64,
        result: Result<RecycleOutcome, CoreError>,
        affected: Vec<(PathBuf, bool)>,
    },
    /// 削除の後に、先行の読み込みで判明した実パスが残っているかの確認結果（単位 #9、A-011・A-020）。
    RemovedVerified {
        req: u64,
        result: Result<Vec<(PathBuf, bool)>, CoreError>,
    },
    /// 退避ストアの結果（単位 #11）。
    Recovery(RecoveryNote),
    /// Git 状態取得の結果（単位 #21）。
    GitStatus {
        req: u64,
        repo_gen: u64,
        manual: bool,
        outcome: GitStatusOutcome,
        runner_calls: u64,
    },
    /// ガター行差分取得の結果（単位 #21）。
    GitDiff {
        req: u64,
        repo_gen: u64,
        tab: u32,
        doc_rev: u64,
        hunks: Option<Vec<DiffHunk>>,
        runner_calls: u64,
    },
    /// ユニファイド差分取得の結果（単位 #22・#23）。
    GitDiffUnified {
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        warn_unsaved: bool,
        result: Result<UnifiedDiff, GitError>,
    },
    /// 変更破棄および最新ファイル再読み込みの結果（単位 #22）。
    GitDiscard {
        req: u64,
        repo_gen: u64,
        tab_id: u32,
        path: PathBuf,
        result: Result<Box<Loaded>, GitError>,
    },
    /// 書き込み系 Git 操作の結果（単位 #23）。
    GitWriteDone {
        req: u64,
        repo_gen: u64,
        op: GitWriteOp,
        result: Result<(), GitOpErrorKind>,
    },
    /// ローカルブランチ一覧取得の結果（単位 #23）。
    GitBranches {
        req: u64,
        repo_gen: u64,
        result: Result<Vec<BranchItem>, GitOpErrorKind>,
    },
    /// Stash 一覧取得の結果（単位 #24）。
    GitStashes {
        req: u64,
        repo_gen: u64,
        result: Result<Vec<StashEntry>, GitOpErrorKind>,
    },
    /// ファイルのコミット履歴取得の結果（単位 #24）。
    GitFileHistory {
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        result: Result<(Vec<FileLogEntry>, bool), GitError>,
    },
    /// ファイルの Blame 取得の結果（単位 #24）。
    GitBlame {
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        target_line: usize,
        result: Result<(Vec<BlameLine>, bool), GitError>,
    },
}

/// ワーカーのスレッド 1 本（レーン 1 つ）。
struct LaneThread {
    tx: Sender<(Job, Arc<AtomicBool>)>,
    handle: JoinHandle<()>,
}

/// ワーカー群（M-003 の部分集合）。UI スレッドだけが持つ。
pub struct Workers {
    fs: Arc<dyn FsOps>,
    recycle: Arc<dyn Recycle>,
    git: Arc<Mutex<Arc<dyn GitRunner>>>,
    waker: Arc<dyn UiWaker>,
    tx: Sender<Notify>,
    rx: Receiver<Notify>,
    lanes: [Option<LaneThread>; 3],
    /// 読み込み・検索・Git 実行中の依頼の取り消しフラグ（`req` → フラグ）。結果を受け取ったら外す。
    cancels: HashMap<u64, Arc<AtomicBool>>,
}

impl Workers {
    /// スレッドは作らない（最初の `submit` まで）。
    pub fn new(fs: Arc<dyn FsOps>, recycle: Arc<dyn Recycle>, waker: Arc<dyn UiWaker>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            fs,
            recycle,
            git: Arc::new(Mutex::new(Arc::new(NoGitRunner))),
            waker,
            tx,
            rx,
            lanes: [None, None, None],
            cancels: HashMap::new(),
        }
    }

    /// `GitRunner` を差し替えた `Workers` を返す（ビルダー形式、単位 #21）。
    pub fn with_git_runner(self, runner: Arc<dyn GitRunner>) -> Self {
        *self.git.lock().unwrap_or_else(|e| e.into_inner()) = runner;
        self
    }

    /// 実行に使用する `GitRunner` を差し替える（`Lane::Git` 起動後でも次回ジョブから反映される）。
    pub fn set_git_runner(&mut self, runner: Arc<dyn GitRunner>) {
        *self.git.lock().unwrap_or_else(|e| e.into_inner()) = runner;
    }

    /// そのレーンのスレッドが作られているか（テスト・probe 用）。
    pub fn is_started(&self, lane: Lane) -> bool {
        self.lanes[lane.index()].is_some()
    }

    /// 監視スレッドから UI の通知キューへ送るためのハンドル（R-03）。
    pub fn notifier(&self) -> (Sender<Notify>, Arc<dyn UiWaker>) {
        (self.tx.clone(), self.waker.clone())
    }

    /// `Io` レーンへ依頼する（単位 #3 の呼び出しはこれだけ）。
    pub fn submit_io(&mut self, job: Job) {
        self.submit(Lane::Io, job);
    }

    /// `Git` レーンへ依頼する（単位 #21）。
    pub fn submit_git(&mut self, job: Job) {
        self.submit(Lane::Git, job);
    }

    /// ジョブを待ち行列に入れる。UI スレッドは待たない。レーンのスレッドが無ければここで作る（M-003 §4.1）。
    /// スレッドを作れない・送れないときは、そのジョブの結果を `CoreError::Internal` で返す。
    pub fn submit(&mut self, lane: Lane, job: Job) {
        let lane = match job {
            Job::StatTabs { .. } => Lane::Io,
            Job::ClassifyPaths { .. } => Lane::Scan,
            Job::Recovery { .. } => Lane::Io,
            Job::GitStatus { .. }
            | Job::GitDiff { .. }
            | Job::GitDiffUnified { .. }
            | Job::GitDiscard { .. }
            | Job::GitWrite { .. }
            | Job::GitListBranches { .. }
            | Job::GitListStashes { .. }
            | Job::GitFileHistory { .. }
            | Job::GitBlame { .. }
            | Job::GitShowCommitDiff { .. } => Lane::Git,
            _ => lane,
        };
        let cancel = match &job {
            Job::GitStatus { cancel, .. }
            | Job::GitDiff { cancel, .. }
            | Job::GitDiffUnified { cancel, .. }
            | Job::GitDiscard { cancel, .. }
            | Job::GitWrite { cancel, .. }
            | Job::GitListBranches { cancel, .. }
            | Job::GitListStashes { cancel, .. }
            | Job::GitFileHistory { cancel, .. }
            | Job::GitBlame { cancel, .. }
            | Job::GitShowCommitDiff { cancel, .. } => cancel.clone(),
            _ => Arc::new(AtomicBool::new(false)),
        };
        if let Job::Load { req, .. }
        | Job::Find { req, .. }
        | Job::ListDir { req, .. }
        | Job::IndexSlice { req, .. }
        | Job::GitStatus { req, .. }
        | Job::GitDiff { req, .. }
        | Job::GitDiffUnified { req, .. }
        | Job::GitDiscard { req, .. }
        | Job::GitWrite { req, .. }
        | Job::GitListBranches { req, .. }
        | Job::GitListStashes { req, .. }
        | Job::GitFileHistory { req, .. }
        | Job::GitBlame { req, .. }
        | Job::GitShowCommitDiff { req, .. } = &job
        {
            self.cancels.insert(*req, cancel.clone());
        }
        if self.lanes[lane.index()].is_none() {
            self.lanes[lane.index()] = self.spawn_lane(lane);
        }
        let failed = match &self.lanes[lane.index()] {
            Some(t) => t.tx.send((job, cancel)).err().map(|e| e.0.0),
            None => Some(job),
        };
        if let Some(job) = failed {
            fail_job(&job, &self.tx, self.waker.as_ref());
        }
    }

    fn spawn_lane(&self, lane: Lane) -> Option<LaneThread> {
        let (jtx, jrx) = mpsc::channel::<(Job, Arc<AtomicBool>)>();
        let fs = self.fs.clone();
        let recycle = self.recycle.clone();
        let git = self.git.clone();
        let waker = self.waker.clone();
        let tx = self.tx.clone();
        let handle = Builder::new()
            .name(lane.thread_name().to_string())
            .stack_size(WORKER_STACK)
            .spawn(move || {
                worker_loop(
                    &jrx,
                    fs.as_ref(),
                    recycle.as_ref(),
                    git.as_ref(),
                    &tx,
                    waker.as_ref(),
                );
            })
            .ok()?;
        Some(LaneThread { tx: jtx, handle })
    }

    /// 読み込み・検索・Git 実行を取り消す（M-003 §4.2）。実行中なら区切りで気づき `Cancelled` を返す
    /// （検索は `result: None`）。未着手でも開始時に気づく。無い `req` は無視。
    pub fn cancel(&mut self, req: u64) {
        if let Some(flag) = self.cancels.get(&req) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// 結果を 1 件取り出す（無ければ `None`）。UI スレッドの `notified` で空になるまで呼ぶ。
    pub fn try_recv(&mut self) -> Option<Notify> {
        let n = self.rx.try_recv().ok()?;
        if let Notify::Loaded { req, .. }
        | Notify::Found { req, .. }
        | Notify::DirListed {
            req, last: true, ..
        }
        | Notify::IndexChunk { req, .. }
        | Notify::GitStatus { req, .. }
        | Notify::GitDiff { req, .. }
        | Notify::GitDiffUnified { req, .. }
        | Notify::GitDiscard { req, .. }
        | Notify::GitWriteDone { req, .. }
        | Notify::GitBranches { req, .. }
        | Notify::GitStashes { req, .. }
        | Notify::GitFileHistory { req, .. }
        | Notify::GitBlame { req, .. } = &n
        {
            self.cancels.remove(req);
        }
        Some(n)
    }

    /// 溜まっている結果をすべて取り出す。
    pub fn drain(&mut self) -> Vec<Notify> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }

    /// 進行中の取り消し可能なジョブをキャンセルし、全レーンへ `Shutdown` を送って最大 1 秒だけ終了を待つ。
    /// 間に合わなければ切り離す（待たない）。
    pub fn shutdown(&mut self) {
        for flag in self.cancels.values() {
            flag.store(true, Ordering::Relaxed);
        }
        self.cancels.clear();
        let mut threads: Vec<LaneThread> = self.lanes.iter_mut().filter_map(Option::take).collect();
        for t in &threads {
            let _ = t.tx.send((Job::Shutdown, Arc::new(AtomicBool::new(false))));
        }
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        while !threads.is_empty() && Instant::now() < deadline {
            let (done, rest): (Vec<_>, Vec<_>) =
                threads.into_iter().partition(|t| t.handle.is_finished());
            for t in done {
                let _ = t.handle.join();
            }
            threads = rest;
            if !threads.is_empty() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        // 残りは切り離す（`JoinHandle` を捨てる）。
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// スレッドを作れない・送れなかったジョブに `Internal` の結果を返す。
fn fail_job(job: &Job, tx: &Sender<Notify>, waker: &dyn UiWaker) {
    if let Some(n) = internal_result(job) {
        let _ = tx.send(n);
        waker.wake();
    }
}

/// M-003 §4.3 `worker_loop`：ジョブを 1 つずつ実行して結果を送る。`Shutdown`・チャネルの切断で終わる。
fn worker_loop(
    jobs: &Receiver<(Job, Arc<AtomicBool>)>,
    fs: &dyn FsOps,
    recycle: &dyn Recycle,
    git: &Mutex<Arc<dyn GitRunner>>,
    tx: &Sender<Notify>,
    waker: &dyn UiWaker,
) {
    while let Ok((job, cancel)) = jobs.recv() {
        if matches!(job, Job::Shutdown) {
            break;
        }
        // `catch_unwind` の後は結果（または Internal）だけを使い、パニックしたジョブの状態は捨てる。
        let note = catch_unwind(AssertUnwindSafe(|| {
            run_git_job(&job, fs, git)
                .or_else(|| run_entry_job(&job, fs, recycle))
                .or_else(|| run_job(&job, fs, &cancel, tx, waker))
        }))
        .unwrap_or_else(|_| internal_result(&job));
        if let Some(n) = note {
            let _ = tx.send(n);
            waker.wake();
        }
    }
}

/// ジョブ失敗（パニック・送信失敗）のときの結果。
fn internal_result(job: &Job) -> Option<Notify> {
    match job {
        Job::Load { req, .. } => Some(Notify::Loaded {
            req: *req,
            result: Err(CoreError::Internal),
        }),
        Job::Save { req, job } => Some(Notify::Saved {
            req: *req,
            result: Err(CoreError::Internal),
            state_id: job.state_id,
        }),
        Job::Stat { req, .. } => Some(Notify::Stat {
            req: *req,
            result: Err(CoreError::Internal),
        }),
        Job::StatTabs { req, items } => Some(Notify::TabsStat {
            req: *req,
            results: items
                .iter()
                .map(|(id, _)| (*id, Err(ErrorKind::Internal)))
                .collect(),
        }),
        Job::ClassifyPaths { req, rev, .. } => Some(Notify::Classified {
            req: *req,
            rev: *rev,
            files: Vec::new(),
            dirs: Vec::new(),
        }),
        Job::Find {
            req, tab, snapshot, ..
        } => Some(Notify::Found {
            req: *req,
            tab: *tab,
            revision: snapshot.revision(),
            result: None,
        }),
        Job::ListDir {
            req,
            rev,
            node,
            path,
            ..
        } => Some(Notify::DirListed {
            req: *req,
            rev: *rev,
            node: *node,
            chunk: Vec::new(),
            last: true,
            result: Err(PlatformError::new(
                ulide_platform::ErrorKind::Internal,
                0,
                Some(path.clone()),
            )),
        }),
        Job::IndexSlice { req, rev, .. } => Some(Notify::IndexChunk {
            req: *req,
            rev: *rev,
            chunk: IndexChunk::default(),
            cursor: None,
            truncated: false,
        }),
        Job::QueryIndex { req, .. } => Some(Notify::QueryDone {
            req: *req,
            result: QueryResult::default(),
        }),
        Job::CreateEntry { req, .. }
        | Job::RenameEntry { req, .. }
        | Job::DeletePermanent { req, .. } => Some(Notify::OpDone {
            req: *req,
            result: Err(CoreError::Internal),
            affected: Vec::new(),
        }),
        Job::RecycleEntry { req, .. } => Some(Notify::RecycleDone {
            req: *req,
            result: Err(CoreError::Internal),
            affected: Vec::new(),
        }),
        Job::VerifyRemoved { req, .. } => Some(Notify::RemovedVerified {
            req: *req,
            result: Err(CoreError::Internal),
        }),
        Job::Recovery { job, .. } => Some(Notify::Recovery(match job {
            RecoveryJob::SnapshotBatch { items, .. } => RecoveryNote::Batch {
                result: BatchResult::Done(
                    items
                        .iter()
                        .map(|it| SnapOutcome::Failed {
                            tab_id: it.tab_id,
                            err: PlatformError::new(ErrorKind::Internal, 0, None),
                        })
                        .collect(),
                    0,
                ),
                worker_ms: 0.0,
            },
            RecoveryJob::Remove { .. } => RecoveryNote::Removed(0),
            RecoveryJob::Scan => RecoveryNote::Found(ScanResult::default()),
            RecoveryJob::ReadEntry { idx, .. } => RecoveryNote::EntryRead {
                idx: *idx,
                result: Err(RestoreError::Io(PlatformError::new(
                    ErrorKind::Internal,
                    0,
                    None,
                ))),
            },
            RecoveryJob::Discard { idx, .. } => RecoveryNote::Discarded {
                idx: *idx,
                ok: false,
            },
            RecoveryJob::Release => RecoveryNote::Released,
            // 試験専用の `PerfPanic` は E-901 の元になる結果を返す（他のジョブのパニックと同じ扱い）。
            RecoveryJob::PerfPanic => RecoveryNote::Panicked,
            // 結果を持たないジョブ（`Finish`）は、失敗しても何も返さない。
            RecoveryJob::Finish { .. } => return None,
        })),
        Job::GitStatus {
            req,
            repo_gen,
            manual,
            ..
        } => Some(Notify::GitStatus {
            req: *req,
            repo_gen: *repo_gen,
            manual: *manual,
            outcome: GitStatusOutcome::Failed,
            runner_calls: 0,
        }),
        Job::GitDiff {
            req,
            repo_gen,
            tab,
            doc_rev,
            ..
        } => Some(Notify::GitDiff {
            req: *req,
            repo_gen: *repo_gen,
            tab: *tab,
            doc_rev: *doc_rev,
            hunks: None,
            runner_calls: 0,
        }),
        Job::GitDiffUnified {
            req,
            repo_gen,
            source_path,
            repo_rel,
            scope,
            warn_unsaved,
            ..
        } => Some(Notify::GitDiffUnified {
            req: *req,
            repo_gen: *repo_gen,
            source_path: source_path.clone(),
            repo_rel: repo_rel.clone(),
            scope: *scope,
            warn_unsaved: *warn_unsaved,
            result: Err(GitError::Failed(1)),
        }),
        Job::GitDiscard {
            req,
            repo_gen,
            tab_id,
            path,
            ..
        } => Some(Notify::GitDiscard {
            req: *req,
            repo_gen: *repo_gen,
            tab_id: *tab_id,
            path: path.clone(),
            result: Err(GitError::Failed(1)),
        }),
        Job::GitWrite {
            req, repo_gen, op, ..
        } => Some(Notify::GitWriteDone {
            req: *req,
            repo_gen: *repo_gen,
            op: op.clone(),
            result: Err(GitOpErrorKind::Other),
        }),
        Job::GitListBranches { req, repo_gen, .. } => Some(Notify::GitBranches {
            req: *req,
            repo_gen: *repo_gen,
            result: Err(GitOpErrorKind::Other),
        }),
        Job::GitListStashes { req, repo_gen, .. } => Some(Notify::GitStashes {
            req: *req,
            repo_gen: *repo_gen,
            result: Err(GitOpErrorKind::Other),
        }),
        Job::GitFileHistory {
            req,
            repo_gen,
            source_path,
            repo_rel,
            ..
        } => Some(Notify::GitFileHistory {
            req: *req,
            repo_gen: *repo_gen,
            source_path: source_path.clone(),
            repo_rel: repo_rel.clone(),
            result: Err(GitError::Failed(1)),
        }),
        Job::GitBlame {
            req,
            repo_gen,
            source_path,
            repo_rel,
            target_line,
            ..
        } => Some(Notify::GitBlame {
            req: *req,
            repo_gen: *repo_gen,
            source_path: source_path.clone(),
            repo_rel: repo_rel.clone(),
            target_line: *target_line,
            result: Err(GitError::Failed(1)),
        }),
        Job::GitShowCommitDiff {
            req,
            repo_gen,
            source_path,
            repo_rel,
            oid,
            ..
        } => Some(Notify::GitDiffUnified {
            req: *req,
            repo_gen: *repo_gen,
            source_path: source_path.clone(),
            repo_rel: repo_rel.clone(),
            scope: DiffScope::Commit(*oid),
            warn_unsaved: false,
            result: Err(GitError::Failed(1)),
        }),
        Job::Shutdown => None,
    }
}

/// 退避ストアのジョブの本体。`Mutex` が毒されていても続ける（直前のパニックで中断した操作の状態は
/// `Store` が次の呼び出しで揃える：WK04）。
fn run_recovery(store: &Mutex<Store>, job: &RecoveryJob) -> Option<Notify> {
    if matches!(job, RecoveryJob::PerfPanic) {
        panic!("PerfPanic (expected in test)");
    }
    let mut store = store.lock().unwrap_or_else(|e| e.into_inner());
    let note = match job {
        RecoveryJob::SnapshotBatch { items, now_ms } => {
            let start = Instant::now();
            let result = store.snapshot_batch(items, *now_ms);
            RecoveryNote::Batch {
                result,
                worker_ms: start.elapsed().as_secs_f32() * 1000.0,
            }
        }
        RecoveryJob::Remove { tabs } => RecoveryNote::Removed(store.remove(tabs)),
        RecoveryJob::Finish { keep } => {
            store.finish(*keep);
            return None;
        }
        RecoveryJob::Scan => RecoveryNote::Found(store.scan()),
        RecoveryJob::ReadEntry { idx, cand } => RecoveryNote::EntryRead {
            idx: *idx,
            result: store.read_entry(cand),
        },
        RecoveryJob::Discard { idx, cand } => RecoveryNote::Discarded {
            idx: *idx,
            ok: store.discard(cand).is_ok(),
        },
        RecoveryJob::Release => {
            store.release();
            RecoveryNote::Released
        }
        RecoveryJob::PerfPanic => return None,
    };
    Some(Notify::Recovery(note))
}

fn run_job(
    job: &Job,
    fs: &dyn FsOps,
    cancel: &AtomicBool,
    tx: &Sender<Notify>,
    waker: &dyn UiWaker,
) -> Option<Notify> {
    match job {
        Job::Load {
            req,
            path,
            new_file_eol,
        } => {
            let req = *req;
            let result = if cancel.load(Ordering::Relaxed) {
                Err(CoreError::Cancelled)
            } else {
                let last = std::cell::Cell::new(0u64);
                let progress = |done: u64, total: u64| {
                    if total > PROGRESS_MIN_TOTAL
                        && (done >= total || done >= last.get().saturating_add(PROGRESS_STEP))
                    {
                        last.set(done);
                        let _ = tx.send(Notify::Progress { req, done, total });
                        waker.wake();
                    }
                };
                fileio::load(fs, path, *new_file_eol, &progress, cancel)
            };
            Some(Notify::Loaded { req, result })
        }
        Job::Save { req, job } => Some(Notify::Saved {
            req: *req,
            result: fileio::save(fs, job),
            state_id: job.state_id,
        }),
        Job::Stat { req, path } => Some(Notify::Stat {
            req: *req,
            result: fs.stat(path).map_err(CoreError::from),
        }),
        Job::StatTabs { req, items } => Some(Notify::TabsStat {
            req: *req,
            results: items
                .iter()
                .map(|(id, path)| (*id, fs.stat(path).map_err(|e| e.kind)))
                .collect(),
        }),
        Job::ClassifyPaths {
            req,
            rev,
            root,
            rels,
        } => {
            let mut files = Vec::new();
            let mut dirs = Vec::new();
            for rel in rels {
                let Ok(stat) = fs.stat(&root.join(rel)) else {
                    continue;
                };
                if stat.exists && stat.is_dir {
                    dirs.push(rel.clone());
                } else if stat.exists {
                    let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
                    files.push((dir.to_string(), file.to_string()));
                }
            }
            Some(Notify::Classified {
                req: *req,
                rev: *rev,
                files,
                dirs,
            })
        }
        Job::Find {
            req,
            tab,
            snapshot,
            query,
            limit,
        } => Some(Notify::Found {
            req: *req,
            tab: *tab,
            revision: snapshot.revision(),
            result: find_all(snapshot.chunks(), query, Some(*limit), Some(cancel)),
        }),
        Job::ListDir {
            req,
            rev,
            node,
            path,
            rel_dir,
            rules,
        } => Some(list_dir_job(
            fs,
            (*req, *rev, *node),
            path,
            rel_dir,
            rules,
            cancel,
            tx,
            waker,
        )),
        Job::IndexSlice {
            req,
            rev,
            rules,
            cursor,
            cap,
        } => {
            let (chunk, cursor, truncated) =
                index::scan_slice(fs, rules, cursor.clone(), index::SLICE_BUDGET, *cap, cancel);
            Some(Notify::IndexChunk {
                req: *req,
                rev: *rev,
                chunk,
                cursor,
                truncated,
            })
        }
        Job::QueryIndex { req, chunks, term } => Some(Notify::QueryDone {
            req: *req,
            result: index::query_chunks(chunks, term, index::CANDIDATE_LIMIT),
        }),
        Job::Recovery { store, job } => run_recovery(store, job),
        // ファイル操作・Git 操作のジョブはそれぞれ `run_entry_job` / `run_git_job`（`worker_loop` が先に呼ぶ）。
        Job::CreateEntry { .. }
        | Job::RenameEntry { .. }
        | Job::RecycleEntry { .. }
        | Job::DeletePermanent { .. }
        | Job::VerifyRemoved { .. }
        | Job::GitStatus { .. }
        | Job::GitDiff { .. }
        | Job::GitDiffUnified { .. }
        | Job::GitDiscard { .. }
        | Job::GitWrite { .. }
        | Job::GitListBranches { .. }
        | Job::GitListStashes { .. }
        | Job::GitFileHistory { .. }
        | Job::GitBlame { .. }
        | Job::GitShowCommitDiff { .. }
        | Job::Shutdown => None,
    }
}

/// Git 操作のジョブ（単位 #21）。他のジョブなら `None`。
fn run_git_job(job: &Job, fs: &dyn FsOps, git: &Mutex<Arc<dyn GitRunner>>) -> Option<Notify> {
    match job {
        Job::GitStatus {
            req,
            repo_gen,
            ws_root,
            manual,
            known_repo,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let (outcome, runner_calls) =
                run_git_status(fs, runner.as_ref(), ws_root, known_repo.as_ref(), cancel);
            Some(Notify::GitStatus {
                req: *req,
                repo_gen: *repo_gen,
                manual: *manual,
                outcome,
                runner_calls,
            })
        }
        Job::GitDiff {
            req,
            repo_gen,
            tab,
            doc_rev,
            repo_root,
            repo_rel,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let (hunks, runner_calls) = run_git_diff(runner.as_ref(), repo_root, repo_rel, cancel);
            Some(Notify::GitDiff {
                req: *req,
                repo_gen: *repo_gen,
                tab: *tab,
                doc_rev: *doc_rev,
                hunks,
                runner_calls,
            })
        }
        Job::GitDiffUnified {
            req,
            repo_gen,
            repo_root,
            repo_rel,
            source_path,
            scope,
            warn_unsaved,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_git_diff_unified(runner.as_ref(), repo_root, repo_rel, *scope, cancel);
            Some(Notify::GitDiffUnified {
                req: *req,
                repo_gen: *repo_gen,
                source_path: source_path.clone(),
                repo_rel: repo_rel.clone(),
                scope: *scope,
                warn_unsaved: *warn_unsaved,
                result,
            })
        }
        Job::GitDiscard {
            req,
            repo_gen,
            tab_id,
            repo_root,
            repo_rel,
            path,
            worktree_only,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_git_discard(
                fs,
                runner.as_ref(),
                repo_root,
                repo_rel,
                path,
                *worktree_only,
                cancel,
            );
            Some(Notify::GitDiscard {
                req: *req,
                repo_gen: *repo_gen,
                tab_id: *tab_id,
                path: path.clone(),
                result,
            })
        }
        Job::GitWrite {
            req,
            repo_gen,
            repo_root,
            op,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_git_write(runner.as_ref(), repo_root, op, cancel);
            Some(Notify::GitWriteDone {
                req: *req,
                repo_gen: *repo_gen,
                op: op.clone(),
                result,
            })
        }
        Job::GitListBranches {
            req,
            repo_gen,
            repo_root,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_git_list_branches(runner.as_ref(), repo_root, cancel);
            Some(Notify::GitBranches {
                req: *req,
                repo_gen: *repo_gen,
                result,
            })
        }
        Job::GitListStashes {
            req,
            repo_gen,
            repo_root,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_git_list_stashes(runner.as_ref(), repo_root, cancel);
            Some(Notify::GitStashes {
                req: *req,
                repo_gen: *repo_gen,
                result,
            })
        }
        Job::GitFileHistory {
            req,
            repo_gen,
            repo_root,
            repo_rel,
            source_path,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_git_file_history(runner.as_ref(), repo_root, repo_rel, cancel);
            Some(Notify::GitFileHistory {
                req: *req,
                repo_gen: *repo_gen,
                source_path: source_path.clone(),
                repo_rel: repo_rel.clone(),
                result,
            })
        }
        Job::GitBlame {
            req,
            repo_gen,
            repo_root,
            repo_rel,
            source_path,
            target_line,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_git_blame(runner.as_ref(), repo_root, repo_rel, cancel);
            Some(Notify::GitBlame {
                req: *req,
                repo_gen: *repo_gen,
                source_path: source_path.clone(),
                repo_rel: repo_rel.clone(),
                target_line: *target_line,
                result,
            })
        }
        Job::GitShowCommitDiff {
            req,
            repo_gen,
            repo_root,
            repo_rel,
            source_path,
            oid,
            cancel,
        } => {
            let runner = git.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result =
                run_git_show_commit_diff(runner.as_ref(), repo_root, repo_rel, *oid, cancel);
            Some(Notify::GitDiffUnified {
                req: *req,
                repo_gen: *repo_gen,
                source_path: source_path.clone(),
                repo_rel: repo_rel.clone(),
                scope: DiffScope::Commit(*oid),
                warn_unsaved: false,
                result,
            })
        }
        _ => None,
    }
}

fn map_git_error(err: GitError) -> GitStatusOutcome {
    match err {
        GitError::NotInstalled => GitStatusOutcome::NotInstalled,
        GitError::TimedOut => GitStatusOutcome::TimedOut,
        GitError::Cancelled => GitStatusOutcome::Cancelled,
        GitError::Failed(_) => GitStatusOutcome::Failed,
    }
}

fn git_path_exists(fs: &dyn FsOps, path: &Path) -> bool {
    fs.stat(path).is_ok_and(|st| st.exists)
}

/// `git_dir` 内の標準状態ファイル／ディレクトリから進行中操作を判定する（追加の git プロセスなし：R-02）。
fn detect_repo_operation(fs: &dyn FsOps, git_dir: &Path) -> RepoOperation {
    if git_path_exists(fs, &git_dir.join("rebase-merge"))
        || git_path_exists(fs, &git_dir.join("rebase-apply"))
    {
        RepoOperation::Rebase
    } else if git_path_exists(fs, &git_dir.join("MERGE_HEAD")) {
        RepoOperation::Merge
    } else if git_path_exists(fs, &git_dir.join("CHERRY_PICK_HEAD")) {
        RepoOperation::CherryPick
    } else if git_path_exists(fs, &git_dir.join("REVERT_HEAD")) {
        RepoOperation::Revert
    } else {
        RepoOperation::None
    }
}

fn run_git_status(
    fs: &dyn FsOps,
    runner: &dyn GitRunner,
    ws_root: &Path,
    known_repo: Option<&(PathBuf, PathBuf, String)>,
    cancel: &AtomicBool,
) -> (GitStatusOutcome, u64) {
    let mut runner_calls = 0u64;
    if cancel.load(Ordering::Relaxed) {
        return (GitStatusOutcome::Cancelled, runner_calls);
    }

    let (repo_root, git_dir, ws_prefix) = if let Some(known) = known_repo {
        known.clone()
    } else {
        runner_calls += 1;
        match runner.run(ws_root, &GitOp::RevParse, GIT_TIMEOUT, cancel) {
            Ok(out) => {
                if out.exit_code != 0 {
                    return (GitStatusOutcome::NotARepo, runner_calls);
                }
                let Some(parsed) = parse_rev_parse(&out.stdout, ws_root) else {
                    return (GitStatusOutcome::NotARepo, runner_calls);
                };
                parsed
            }
            Err(err) => return (map_git_error(err), runner_calls),
        }
    };

    if cancel.load(Ordering::Relaxed) {
        return (GitStatusOutcome::Cancelled, runner_calls);
    }

    let operation = detect_repo_operation(fs, &git_dir);

    runner_calls += 1;
    match runner.run(&repo_root, &GitOp::Status, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => {
            let status = parse_status(
                &out.stdout,
                repo_root,
                git_dir,
                &ws_prefix,
                operation,
                out.truncated,
            );
            (GitStatusOutcome::Ready(Box::new(status)), runner_calls)
        }
        Ok(_) => {
            if known_repo.is_some() {
                if cancel.load(Ordering::Relaxed) {
                    return (GitStatusOutcome::Cancelled, runner_calls);
                }
                runner_calls += 1;
                match runner.run(ws_root, &GitOp::RevParse, GIT_TIMEOUT, cancel) {
                    Ok(out) => {
                        if out.exit_code != 0 || parse_rev_parse(&out.stdout, ws_root).is_none() {
                            (GitStatusOutcome::NotARepo, runner_calls)
                        } else {
                            (GitStatusOutcome::Failed, runner_calls)
                        }
                    }
                    Err(err) => (map_git_error(err), runner_calls),
                }
            } else {
                (GitStatusOutcome::Failed, runner_calls)
            }
        }
        Err(err) => (map_git_error(err), runner_calls),
    }
}

fn run_git_diff(
    runner: &dyn GitRunner,
    repo_root: &Path,
    repo_rel: &str,
    cancel: &AtomicBool,
) -> (Option<Vec<DiffHunk>>, u64) {
    if cancel.load(Ordering::Relaxed) {
        return (None, 0);
    }
    let op = GitOp::DiffHead {
        repo_rel: repo_rel.to_owned(),
    };
    match runner.run(repo_root, &op, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => (Some(parse_diff_hunks(&out.stdout)), 1),
        _ => (None, 1),
    }
}

fn run_git_diff_unified(
    runner: &dyn GitRunner,
    repo_root: &Path,
    repo_rel: &str,
    scope: DiffScope,
    cancel: &AtomicBool,
) -> Result<UnifiedDiff, GitError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    let op = match scope {
        DiffScope::Head => GitOp::DiffUnifiedHead {
            repo_rel: repo_rel.to_owned(),
        },
        DiffScope::Staged => GitOp::DiffUnifiedStaged {
            repo_rel: repo_rel.to_owned(),
        },
        DiffScope::Unstaged => GitOp::DiffUnifiedUnstaged {
            repo_rel: repo_rel.to_owned(),
        },
        DiffScope::Commit(oid) => GitOp::ShowCommitDiff {
            oid: oid.as_str().to_owned(),
            repo_rel: repo_rel.to_owned(),
        },
        DiffScope::History | DiffScope::Blame => return Err(GitError::Failed(1)),
    };
    match runner.run(repo_root, &op, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => Ok(parse_unified_diff(&out.stdout, out.truncated)),
        Ok(out) => Err(GitError::Failed(out.exit_code)),
        Err(e) => Err(e),
    }
}

fn map_git_op_error(err: GitError) -> GitOpErrorKind {
    match err {
        GitError::TimedOut => GitOpErrorKind::TimedOut,
        GitError::Cancelled => GitOpErrorKind::Cancelled,
        GitError::NotInstalled | GitError::Failed(_) => GitOpErrorKind::Other,
    }
}

fn run_git_write(
    runner: &dyn GitRunner,
    repo_root: &Path,
    op: &GitWriteOp,
    cancel: &AtomicBool,
) -> Result<(), GitOpErrorKind> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitOpErrorKind::Cancelled);
    }
    let git_op = op.to_git_op();
    match runner.run(repo_root, &git_op, op.timeout(), cancel) {
        Ok(out) if out.exit_code == 0 => Ok(()),
        Ok(out) => Err(classify_git_error(&out.stdout)),
        Err(err) => Err(map_git_op_error(err)),
    }
}

fn run_git_list_branches(
    runner: &dyn GitRunner,
    repo_root: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<BranchItem>, GitOpErrorKind> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitOpErrorKind::Cancelled);
    }
    match runner.run(repo_root, &GitOp::ListBranches, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => Ok(parse_branches(&out.stdout)),
        Ok(out) => Err(classify_git_error(&out.stdout)),
        Err(err) => Err(map_git_op_error(err)),
    }
}

fn run_git_list_stashes(
    runner: &dyn GitRunner,
    repo_root: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<StashEntry>, GitOpErrorKind> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitOpErrorKind::Cancelled);
    }
    match runner.run(repo_root, &GitOp::ListStashes, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => Ok(parse_stash_list(&out.stdout)),
        Ok(out) => Err(classify_git_error(&out.stdout)),
        Err(err) => Err(map_git_op_error(err)),
    }
}

fn run_git_file_history(
    runner: &dyn GitRunner,
    repo_root: &Path,
    repo_rel: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<FileLogEntry>, bool), GitError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    let op = GitOp::FileLog {
        repo_rel: repo_rel.to_owned(),
    };
    match runner.run(repo_root, &op, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => Ok((parse_file_log(&out.stdout), out.truncated)),
        Ok(out) => Err(GitError::Failed(out.exit_code)),
        Err(e) => Err(e),
    }
}

fn run_git_blame(
    runner: &dyn GitRunner,
    repo_root: &Path,
    repo_rel: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<BlameLine>, bool), GitError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    let op = GitOp::Blame {
        repo_rel: repo_rel.to_owned(),
    };
    match runner.run(repo_root, &op, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => Ok((parse_blame_porcelain(&out.stdout), out.truncated)),
        Ok(out) => Err(GitError::Failed(out.exit_code)),
        Err(e) => Err(e),
    }
}

fn run_git_show_commit_diff(
    runner: &dyn GitRunner,
    repo_root: &Path,
    repo_rel: &str,
    oid: CommitOid,
    cancel: &AtomicBool,
) -> Result<UnifiedDiff, GitError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    let op = GitOp::ShowCommitDiff {
        oid: oid.as_str().to_owned(),
        repo_rel: repo_rel.to_owned(),
    };
    match runner.run(repo_root, &op, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => Ok(parse_unified_diff(&out.stdout, out.truncated)),
        Ok(out) => Err(GitError::Failed(out.exit_code)),
        Err(e) => Err(e),
    }
}

fn run_git_discard(
    fs: &dyn FsOps,
    runner: &dyn GitRunner,
    repo_root: &Path,
    repo_rel: &str,
    path: &Path,
    worktree_only: bool,
    cancel: &AtomicBool,
) -> Result<Box<Loaded>, GitError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    let op = if worktree_only {
        GitOp::DiscardWorktree {
            repo_rel: repo_rel.to_owned(),
        }
    } else {
        GitOp::DiscardFile {
            repo_rel: repo_rel.to_owned(),
        }
    };
    match runner.run(repo_root, &op, GIT_TIMEOUT, cancel) {
        Ok(out) if out.exit_code == 0 => {
            let no_progress = |_: u64, _: u64| {};
            match fileio::load(fs, path, Eol::Lf, &no_progress, cancel) {
                Ok(loaded) => Ok(Box::new(loaded)),
                Err(CoreError::Cancelled) => Err(GitError::Cancelled),
                Err(_) => Err(GitError::Failed(1)),
            }
        }
        Ok(out) => Err(GitError::Failed(out.exit_code)),
        Err(e) => Err(e),
    }
}

/// ツリーのファイル操作のジョブ（単位 #9）。操作の後に `check` を `stat` して `affected` を作る（A-011）。
/// 他のジョブなら `None`。
fn run_entry_job(job: &Job, fs: &dyn FsOps, recycle: &dyn Recycle) -> Option<Notify> {
    match job {
        Job::CreateEntry { req, path, kind } => {
            let result = match kind {
                EntryKind::File => fs.create_file(path),
                EntryKind::Dir => fs.create_dir(path),
            };
            Some(Notify::OpDone {
                req: *req,
                result: result.map_err(CoreError::from),
                affected: Vec::new(),
            })
        }
        Job::RenameEntry {
            req,
            from,
            to,
            check,
        } => {
            let result = fs.rename(from, to).map_err(CoreError::from);
            Some(Notify::OpDone {
                req: *req,
                result,
                affected: affected(fs, check),
            })
        }
        Job::RecycleEntry { req, path, check } => {
            let result = recycle.move_to_recycle(path).map_err(CoreError::from);
            Some(Notify::RecycleDone {
                req: *req,
                result,
                affected: affected(fs, check),
            })
        }
        Job::DeletePermanent { req, path, check } => {
            let result = fs.delete_permanent(path).map_err(CoreError::from);
            Some(Notify::OpDone {
                req: *req,
                result,
                affected: affected(fs, check),
            })
        }
        Job::VerifyRemoved { req, check } => Some(Notify::RemovedVerified {
            req: *req,
            result: Ok(affected(fs, check)),
        }),
        _ => None,
    }
}

/// `check` の各パスが今も実在するか。`stat` が失敗したときは「在る」とする（実際に無くなったと確かめられた
/// タブだけを「無し」にする：A-011）。
fn affected(fs: &dyn FsOps, check: &[PathBuf]) -> Vec<(PathBuf, bool)> {
    check
        .iter()
        .map(|p| (p.clone(), fs.stat(p).ok().is_none_or(|st| st.exists)))
        .collect()
}

/// `Job::ListDir` の本体（R-01・R-04）：塊ごとに除外 → 名前の UTF-8 表現 → 自然順に並べて送る。
/// 取り消されたら以降の塊を送らない（`list_dir` は最後まで回るが結果は捨てる）。最後の通知を返す。
#[allow(clippy::too_many_arguments)]
fn list_dir_job(
    fs: &dyn FsOps,
    (req, rev, node): (u64, u64, NodeId),
    path: &std::path::Path,
    rel_dir: &str,
    rules: &ExcludeRules,
    cancel: &AtomicBool,
    tx: &Sender<Notify>,
    waker: &dyn UiWaker,
) -> Notify {
    let result = if cancel.load(Ordering::Relaxed) {
        Ok(())
    } else {
        fs.list_dir(path, &mut |entries| {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let mut chunk: Vec<(DirEntry, String)> = entries
                .into_iter()
                .filter_map(|e| {
                    let name = e.name.to_string_lossy().into_owned();
                    (!rules.is_excluded(rel_dir, &name)).then_some((e, name))
                })
                .collect();
            if chunk.is_empty() {
                return;
            }
            natural::sort_entries(&mut chunk);
            let _ = tx.send(Notify::DirListed {
                req,
                rev,
                node,
                chunk,
                last: false,
                result: Ok(()),
            });
            waker.wake();
        })
    };
    Notify::DirListed {
        req,
        rev,
        node,
        chunk: Vec::new(),
        last: true,
        result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_core::buffer::Buffer;
    use ulide_core::git::{DiffLineKind, FileStatus, HunkKind};
    use ulide_platform::fake::{FakeFs, FakeGitRunner, FakeOp, FakeRecycle, FakeWaker};
    use ulide_platform::fs::{Baseline, FileRead};
    use ulide_platform::git::GitOutput;

    fn p() -> PathBuf {
        PathBuf::from("C:/t/a.txt")
    }

    fn setup() -> (Arc<FakeFs>, Arc<FakeWaker>, Workers) {
        let fs = Arc::new(FakeFs::new());
        let waker = Arc::new(FakeWaker::default());
        let w = Workers::new(
            fs.clone(),
            Arc::new(FakeRecycle::new(fs.clone())),
            waker.clone(),
        );
        (fs, waker, w)
    }

    /// 結果が来るまで最大 5 秒待つ。
    fn wait_one(w: &mut Workers) -> Notify {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(n) = w.try_recv() {
                return n;
            }
            assert!(Instant::now() < end, "timed out waiting for a notify");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn no_thread_before_first_submit_and_lazy_per_lane() {
        let (fs, _wk, mut w) = setup();
        assert!(!w.is_started(Lane::Io));
        assert!(!w.is_started(Lane::Scan));
        assert!(!w.is_started(Lane::Git));
        fs.put(p(), b"x".to_vec());
        w.submit_io(Job::Stat { req: 1, path: p() });
        assert!(w.is_started(Lane::Io));
        assert!(!w.is_started(Lane::Scan), "Scan は作らない");
        assert!(!w.is_started(Lane::Git), "Git は作らない");
        let _ = wait_one(&mut w);
    }

    #[test]
    fn load_round_trip_wakes_ui() {
        let (fs, waker, mut w) = setup();
        fs.put(p(), b"hello\n".to_vec());
        w.submit_io(Job::Load {
            req: 7,
            path: p(),
            new_file_eol: Eol::Lf,
        });
        match wait_one(&mut w) {
            Notify::Loaded { req, result } => {
                assert_eq!(req, 7);
                let l = result.expect("loaded");
                assert_eq!(l.buffer.len(), 6);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
    }

    #[test]
    fn load_error_is_returned_not_panicked() {
        let (_fs, _wk, mut w) = setup();
        w.submit_io(Job::Load {
            req: 1,
            path: p(),
            new_file_eol: Eol::Lf,
        });
        match wait_one(&mut w) {
            Notify::Loaded { result, .. } => {
                assert!(matches!(result, Err(CoreError::Platform(_))));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn stat_round_trip() {
        let (fs, _wk, mut w) = setup();
        fs.put(p(), b"abc".to_vec());
        w.submit_io(Job::Stat { req: 3, path: p() });
        match wait_one(&mut w) {
            Notify::Stat { req, result } => {
                assert_eq!(req, 3);
                let st = result.expect("stat");
                assert!(st.exists && !st.is_dir && st.size == 3);
            }
            other => panic!("unexpected {other:?}"),
        }
        w.submit_io(Job::Stat {
            req: 4,
            path: PathBuf::from("C:/t/none.txt"),
        });
        match wait_one(&mut w) {
            Notify::Stat { result, .. } => assert!(!result.expect("stat").exists),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn stat_tabs_runs_after_the_earlier_save_on_the_io_lane() {
        let (_fs, _wake, mut workers) = setup();
        let buffer = Buffer::from_text("new text", Eol::Lf);
        workers.submit_io(Job::Save {
            req: 1,
            job: SaveJob {
                path: p(),
                snapshot: buffer.snapshot(),
                state_id: 1,
                expected: None,
            },
        });
        workers.submit(
            Lane::Scan,
            Job::StatTabs {
                req: 2,
                items: vec![(9, p())],
            },
        );
        let Notify::Saved {
            req: 1,
            result: Ok(SaveOutcome::Saved(saved)),
            ..
        } = wait_one(&mut workers)
        else {
            panic!("save must complete before stat")
        };
        let Notify::TabsStat { req: 2, results } = wait_one(&mut workers) else {
            panic!("expected tab stat")
        };
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, 9);
        assert_eq!(results[0].1.unwrap().baseline(), saved);
        assert!(!workers.is_started(Lane::Scan));
    }

    #[test]
    fn save_round_trip_writes_and_reports_state_id() {
        let (fs, _wk, mut w) = setup();
        let buf = Buffer::from_text("abc", Eol::Lf);
        let job = SaveJob {
            path: p(),
            snapshot: buf.snapshot(),
            state_id: 42,
            expected: None,
        };
        w.submit_io(Job::Save { req: 9, job });
        match wait_one(&mut w) {
            Notify::Saved {
                req,
                result,
                state_id,
            } => {
                assert_eq!((req, state_id), (9, 42));
                assert!(matches!(result, Ok(SaveOutcome::Saved(_))));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(fs.get(&p()).as_deref(), Some(&b"abc"[..]));
    }

    /// `read_file` の入り口で止まり、合図があるまで進まない FsOps（取り消しの決定的なテスト用）。
    struct Gate {
        inner: FakeFs,
        entered: Arc<AtomicBool>,
        release: Mutex<Receiver<()>>,
    }
    impl FsOps for Gate {
        fn read_file(
            &self,
            q: &Path,
            limit: u64,
            progress: &dyn Fn(u64, u64),
        ) -> Result<FileRead, PlatformError> {
            self.entered.store(true, Ordering::SeqCst);
            let _ = self.release.lock().unwrap().recv();
            self.inner.read_file(q, limit, progress)
        }
        fn stat(&self, q: &Path) -> Result<FileStat, PlatformError> {
            self.inner.stat(q)
        }
        fn write_atomic(
            &self,
            q: &Path,
            b: &[u8],
            e: Option<Baseline>,
        ) -> Result<SaveOutcome, PlatformError> {
            self.inner.write_atomic(q, b, e)
        }
        fn list_dir(
            &self,
            q: &Path,
            c: &mut dyn FnMut(Vec<ulide_platform::fs::DirEntry>),
        ) -> Result<(), PlatformError> {
            self.inner.list_dir(q, c)
        }
    }

    #[test]
    fn cancel_during_load_returns_cancelled() {
        let inner = FakeFs::new();
        inner.put(p(), b"x".to_vec());
        let entered = Arc::new(AtomicBool::new(false));
        let (rel_tx, rel_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            inner,
            entered: entered.clone(),
            release: Mutex::new(rel_rx),
        });
        let mut w = Workers::new(
            gate,
            Arc::new(FakeRecycle::new(Arc::new(FakeFs::new()))),
            Arc::new(FakeWaker::default()),
        );
        w.submit_io(Job::Load {
            req: 5,
            path: p(),
            new_file_eol: Eol::Lf,
        });
        while !entered.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        w.cancel(5);
        rel_tx.send(()).unwrap();
        match wait_one(&mut w) {
            Notify::Loaded { req: 5, result } => {
                assert_eq!(result.err(), Some(CoreError::Cancelled));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(w.cancels.is_empty(), "結果を受け取ったらフラグを外す");
        w.cancel(999); // 未知の req は無害
    }

    #[test]
    fn load_cancelled_before_start_is_cancelled() {
        let fs = FakeFs::new();
        fs.put(p(), b"x".to_vec());
        let flag = AtomicBool::new(true);
        let (tx, _rx) = mpsc::channel();
        let n = run_job(
            &Job::Load {
                req: 1,
                path: p(),
                new_file_eol: Eol::Lf,
            },
            &fs,
            &flag,
            &tx,
            &ulide_platform::ui::NoopWaker,
        );
        assert!(matches!(
            n,
            Some(Notify::Loaded {
                result: Err(CoreError::Cancelled),
                ..
            })
        ));
    }

    /// パニックする FsOps。
    struct Panicky;
    impl FsOps for Panicky {
        fn read_file(
            &self,
            _: &Path,
            _: u64,
            _: &dyn Fn(u64, u64),
        ) -> Result<FileRead, PlatformError> {
            panic!("boom (expected in test)");
        }
        fn stat(&self, _: &Path) -> Result<FileStat, PlatformError> {
            panic!("boom (expected in test)");
        }
        fn write_atomic(
            &self,
            _: &Path,
            _: &[u8],
            _: Option<Baseline>,
        ) -> Result<SaveOutcome, PlatformError> {
            panic!("boom (expected in test)");
        }
        fn list_dir(
            &self,
            _: &Path,
            _: &mut dyn FnMut(Vec<ulide_platform::fs::DirEntry>),
        ) -> Result<(), PlatformError> {
            panic!("boom (expected in test)");
        }
        fn create_file(&self, _: &Path) -> Result<(), PlatformError> {
            panic!("boom (expected in test)");
        }
        fn create_dir(&self, _: &Path) -> Result<(), PlatformError> {
            panic!("boom (expected in test)");
        }
        fn rename(&self, _: &Path, _: &Path) -> Result<(), PlatformError> {
            panic!("boom (expected in test)");
        }
        fn delete_permanent(&self, _: &Path) -> Result<(), PlatformError> {
            panic!("boom (expected in test)");
        }
    }

    /// パニックする Recycle。
    struct PanickyRecycle;
    impl Recycle for PanickyRecycle {
        fn move_to_recycle(&self, _: &Path) -> Result<RecycleOutcome, PlatformError> {
            panic!("boom (expected in test)");
        }
    }

    #[test]
    fn panic_becomes_internal_and_worker_survives() {
        let waker = Arc::new(FakeWaker::default());
        let mut w = Workers::new(Arc::new(Panicky), Arc::new(PanickyRecycle), waker.clone());
        w.submit_io(Job::Load {
            req: 1,
            path: p(),
            new_file_eol: Eol::Lf,
        });
        match wait_one(&mut w) {
            Notify::Loaded { req: 1, result } => {
                assert_eq!(result.err(), Some(CoreError::Internal))
            }
            other => panic!("unexpected {other:?}"),
        }
        // 同じワーカーが次のジョブも処理できる。
        w.submit_io(Job::Stat { req: 2, path: p() });
        match wait_one(&mut w) {
            Notify::Stat { req: 2, result } => assert_eq!(result.err(), Some(CoreError::Internal)),
            other => panic!("unexpected {other:?}"),
        }
        let buf = Buffer::from_text("a", Eol::Lf);
        w.submit_io(Job::Save {
            req: 3,
            job: SaveJob {
                path: p(),
                snapshot: buf.snapshot(),
                state_id: 8,
                expected: None,
            },
        });
        match wait_one(&mut w) {
            Notify::Saved {
                req: 3,
                result,
                state_id: 8,
            } => assert_eq!(result.err(), Some(CoreError::Internal)),
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 3);
    }

    #[test]
    fn progress_only_for_files_over_1mb_and_in_steps() {
        let (fs, _wk, mut w) = setup();
        let big = PathBuf::from("C:/t/big.txt");
        fs.put(big.clone(), vec![b'a'; 1_500_000]);
        w.submit_io(Job::Load {
            req: 1,
            path: big,
            new_file_eol: Eol::Lf,
        });
        let mut progress = Vec::new();
        loop {
            match wait_one(&mut w) {
                Notify::Progress { req, done, total } => {
                    assert_eq!((req, total), (1, 1_500_000));
                    progress.push(done);
                }
                Notify::Loaded { result, .. } => {
                    assert!(result.is_ok());
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(progress, vec![1_048_576]);
        // 小さいファイルでは送らない。
        fs.put(p(), vec![b'a'; 900_000]);
        w.submit_io(Job::Load {
            req: 2,
            path: p(),
            new_file_eol: Eol::Lf,
        });
        assert!(matches!(wait_one(&mut w), Notify::Loaded { req: 2, .. }));
        assert!(w.try_recv().is_none());
    }

    fn find_job(req: u64, tab: u32, text: &str, query: &str, limit: usize) -> (Job, u64) {
        let snapshot = Buffer::from_text(text, Eol::Lf).snapshot();
        let revision = snapshot.revision();
        let job = Job::Find {
            req,
            tab,
            snapshot,
            query: Query::new(query, true),
            limit,
        };
        (job, revision)
    }

    #[test]
    fn find_round_trip_on_scan_lane() {
        let (_fs, waker, mut w) = setup();
        let (job, revision) = find_job(11, 3, "ab ab ab", "ab", 2);
        w.submit(Lane::Scan, job);
        assert!(w.is_started(Lane::Scan));
        assert!(
            !w.is_started(Lane::Io),
            "Find は Scan だけ（Io は作らない）"
        );
        match wait_one(&mut w) {
            Notify::Found {
                req,
                tab,
                revision: rev,
                result,
            } => {
                assert_eq!((req, tab, rev), (11, 3, revision));
                let m = result.expect("matches");
                let got: Vec<_> = m.ranges.iter().map(|r| (r.start, r.end)).collect();
                assert_eq!(got, vec![(0, 2), (3, 5)]);
                assert!(m.truncated, "limit 2 を超える一致がある");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        assert!(w.cancels.is_empty(), "結果を受け取ったらフラグを外す");
    }

    #[test]
    fn find_cancel_before_run_returns_none() {
        let (job, revision) = find_job(5, 1, "abc", "b", 10);
        let flag = AtomicBool::new(true);
        let (tx, _rx) = mpsc::channel();
        let n = run_job(
            &job,
            &FakeFs::new(),
            &flag,
            &tx,
            &ulide_platform::ui::NoopWaker,
        );
        match n {
            Some(Notify::Found {
                req: 5,
                tab: 1,
                revision: rev,
                result: None,
            }) => assert_eq!(rev, revision),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn find_cancel_via_workers_registers_and_cleans_flag() {
        let (_fs, _wk, mut w) = setup();
        let (job, _) = find_job(8, 0, "abc", "b", 10);
        w.submit(Lane::Scan, job);
        assert!(w.cancels.contains_key(&8), "Find も取り消し対象");
        w.cancel(8); // 実行が先でも後でも、結果は Found（Some か None）で 1 件返る
        assert!(matches!(wait_one(&mut w), Notify::Found { req: 8, .. }));
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn panicked_find_becomes_found_none() {
        let (job, revision) = find_job(2, 4, "abc", "b", 10);
        match internal_result(&job) {
            Some(Notify::Found {
                req: 2,
                tab: 4,
                revision: rev,
                result: None,
            }) => assert_eq!(rev, revision),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn shutdown_joins_and_drop_is_safe() {
        let (fs, _wk, mut w) = setup();
        fs.put(p(), b"x".to_vec());
        w.submit_io(Job::Stat { req: 1, path: p() });
        let _ = wait_one(&mut w);
        let t = Instant::now();
        w.shutdown();
        assert!(t.elapsed() < Duration::from_millis(900));
        assert!(!w.is_started(Lane::Io));
        w.shutdown(); // 二重呼び出しも安全
    }

    // ---- 単位 #8（T013・T034）：列挙・名前一覧の区切り・名前一覧の検索 ----

    /// `last: true` まで集める（塊の数、全項目の名前、結果）。
    fn collect_listing(
        w: &mut Workers,
        req: u64,
    ) -> (usize, Vec<String>, Result<(), PlatformError>) {
        let mut chunks = 0;
        let mut names = Vec::new();
        loop {
            match wait_one(w) {
                Notify::DirListed {
                    req: r,
                    chunk,
                    last,
                    result,
                    ..
                } => {
                    assert_eq!(r, req);
                    if last {
                        assert!(chunk.is_empty());
                        return (chunks, names, result);
                    }
                    assert!(result.is_ok());
                    chunks += 1;
                    names.extend(chunk.into_iter().map(|(_, n)| n));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    fn list_job(req: u64, path: &str, rel_dir: &str) -> Job {
        Job::ListDir {
            req,
            rev: 1,
            node: 0,
            path: PathBuf::from(path),
            rel_dir: rel_dir.to_string(),
            rules: Arc::new(ExcludeRules::default()),
        }
    }

    #[test]
    fn list_dir_empty_folder_sends_only_the_last_notify() {
        let (fs, _wk, mut w) = setup();
        fs.put_dir(r"C:\w\empty");
        w.submit(Lane::Scan, list_job(1, r"C:\w\empty", "empty"));
        assert!(w.is_started(Lane::Scan) && !w.is_started(Lane::Io));
        let (chunks, names, result) = collect_listing(&mut w, 1);
        assert_eq!((chunks, names.len()), (0, 0));
        assert!(result.is_ok());
        assert!(w.cancels.is_empty(), "最後の通知でフラグを外す");
    }

    #[test]
    fn list_dir_12000_items_come_in_three_sorted_chunks_then_last() {
        let (fs, _wk, mut w) = setup();
        for i in 0..12_000 {
            fs.put(format!(r"C:\w\many\f{i}.txt"), "");
        }
        w.submit(Lane::Scan, list_job(2, r"C:\w\many", "many"));
        let (chunks, names, result) = collect_listing(&mut w, 2);
        assert_eq!(chunks, 3);
        assert_eq!(names.len(), 12_000);
        assert!(result.is_ok());
        // 各塊は自然順（f2 < f10）
        let first = &names[..5_000];
        assert!(first.windows(2).all(|p| natural::cmp(&p[0], &p[1]).is_lt()));
    }

    #[test]
    fn list_dir_excludes_dot_git_and_puts_folders_first() {
        let (fs, _wk, mut w) = setup();
        fs.put(r"C:\w\.git\HEAD", "x");
        fs.put(r"C:\w\b10.txt", "");
        fs.put(r"C:\w\b2.txt", "");
        fs.put(r"C:\w\src\main.rs", "");
        w.submit(Lane::Scan, list_job(3, r"C:\w", ""));
        let (_, names, _) = collect_listing(&mut w, 3);
        assert_eq!(names, ["src", "b2.txt", "b10.txt"]);
    }

    #[test]
    fn list_dir_error_is_the_last_result() {
        let (fs, _wk, mut w) = setup();
        fs.deny_dir(r"C:\w\locked");
        w.submit(Lane::Scan, list_job(4, r"C:\w\locked", "locked"));
        let (chunks, _, result) = collect_listing(&mut w, 4);
        assert_eq!(chunks, 0);
        assert_eq!(
            result.unwrap_err().kind,
            ulide_platform::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn list_dir_cancelled_before_start_sends_no_chunk() {
        let fs = FakeFs::new();
        fs.put(r"C:\w\a.txt", "");
        let flag = AtomicBool::new(true);
        let (tx, rx) = mpsc::channel();
        let n = run_job(
            &list_job(5, r"C:\w", ""),
            &fs,
            &flag,
            &tx,
            &ulide_platform::ui::NoopWaker,
        );
        assert!(matches!(n, Some(Notify::DirListed { last: true, .. })));
        assert!(rx.try_recv().is_err(), "取り消したら塊を送らない");
        assert_eq!(fs.list_calls(), 0);
    }

    fn index_ws(fs: &FakeFs) {
        fs.put(r"C:\w\src\main.rs", "");
        fs.put(r"C:\w\src\lib.rs", "");
        fs.put(r"C:\w\docs\MAIN_notes.txt", "");
        fs.put(r"C:\w\.git\HEAD", "");
        fs.put(r"C:\w\README.md", "");
    }

    #[test]
    fn index_slice_returns_a_chunk_and_completes() {
        let (fs, _wk, mut w) = setup();
        index_ws(&fs);
        w.submit(
            Lane::Scan,
            Job::IndexSlice {
                req: 7,
                rev: 3,
                rules: Arc::new(ExcludeRules::default()),
                cursor: IndexCursor::new(PathBuf::from(r"C:\w")),
                cap: index::INDEX_CAP,
            },
        );
        match wait_one(&mut w) {
            Notify::IndexChunk {
                req: 7,
                rev: 3,
                chunk,
                cursor,
                truncated,
            } => {
                assert_eq!(chunk.len(), 4, "ファイルだけ・.git を除く");
                assert!(cursor.is_none() && !truncated);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn index_slice_cancelled_stops_with_no_cursor() {
        let fs = FakeFs::new();
        index_ws(&fs);
        let flag = AtomicBool::new(true);
        let (tx, _rx) = mpsc::channel();
        let n = run_job(
            &Job::IndexSlice {
                req: 8,
                rev: 1,
                rules: Arc::new(ExcludeRules::default()),
                cursor: IndexCursor::new(PathBuf::from(r"C:\w")),
                cap: index::INDEX_CAP,
            },
            &fs,
            &flag,
            &tx,
            &ulide_platform::ui::NoopWaker,
        );
        match n {
            Some(Notify::IndexChunk { cursor, .. }) => assert!(cursor.is_none()),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn query_index_matches_the_ui_thread_query() {
        let (fs, _wk, mut w) = setup();
        index_ws(&fs);
        let flag = AtomicBool::new(false);
        let (chunk, _, _) = index::scan_slice(
            fs.as_ref(),
            &ExcludeRules::default(),
            IndexCursor::new(PathBuf::from(r"C:\w")),
            index::SLICE_BUDGET,
            index::INDEX_CAP,
            &flag,
        );
        let mut idx = ulide_core::workspace::NameIndex::new();
        idx.push(chunk);
        idx.finish(false);
        let expected = idx.query("main", index::CANDIDATE_LIMIT);
        w.submit(
            Lane::Scan,
            Job::QueryIndex {
                req: 9,
                chunks: idx.chunks().to_vec(),
                term: "main".into(),
            },
        );
        match wait_one(&mut w) {
            Notify::QueryDone { req: 9, result } => {
                assert_eq!(result, expected);
                assert_eq!(result.total, 2);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    // ---- 単位 #9（T015）：作成・名前変更・ごみ箱・完全削除 ----

    fn setup_ops() -> (Arc<FakeFs>, Arc<FakeRecycle>, Workers) {
        let fs = Arc::new(FakeFs::new());
        let recycle = Arc::new(FakeRecycle::new(fs.clone()));
        let w = Workers::new(fs.clone(), recycle.clone(), Arc::new(FakeWaker::default()));
        (fs, recycle, w)
    }

    fn op_result(n: Notify, want_req: u64) -> (Result<(), CoreError>, Vec<(PathBuf, bool)>) {
        match n {
            Notify::OpDone {
                req,
                result,
                affected,
            } => {
                assert_eq!(req, want_req);
                (result, affected)
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    fn platform_kind(r: Result<(), CoreError>) -> ErrorKind {
        match r {
            Err(CoreError::Platform(e)) => e.kind,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn create_file_and_dir_report_ok_then_already_exists() {
        let (fs, _r, mut w) = setup_ops();
        fs.put_dir(r"C:\w");
        for (req, kind, path) in [
            (1, EntryKind::File, r"C:\w\a.txt"),
            (2, EntryKind::Dir, r"C:\w\sub"),
        ] {
            w.submit_io(Job::CreateEntry {
                req,
                path: PathBuf::from(path),
                kind,
            });
            let (result, affected) = op_result(wait_one(&mut w), req);
            assert!(result.is_ok() && affected.is_empty());
            assert!(fs.exists(Path::new(path)));
        }
        assert_eq!(fs.get(Path::new(r"C:\w\a.txt")).as_deref(), Some(&b""[..]));
        // 既にあれば AlreadyExists（中身は変えない）。
        w.submit_io(Job::CreateEntry {
            req: 3,
            path: PathBuf::from(r"C:\w\a.txt"),
            kind: EntryKind::File,
        });
        let (result, _) = op_result(wait_one(&mut w), 3);
        assert_eq!(platform_kind(result), ErrorKind::AlreadyExists);
        // 台本の失敗（PermissionDenied）がそのまま返る。
        fs.fail_op(
            r"C:\w\b",
            FakeOp::CreateDir,
            Some(ErrorKind::PermissionDenied),
        );
        w.submit_io(Job::CreateEntry {
            req: 4,
            path: PathBuf::from(r"C:\w\b"),
            kind: EntryKind::Dir,
        });
        let (result, _) = op_result(wait_one(&mut w), 4);
        assert_eq!(platform_kind(result), ErrorKind::PermissionDenied);
        assert!(!fs.exists(Path::new(r"C:\w\b")));
    }

    #[test]
    fn rename_reports_result_and_whether_tab_paths_still_exist() {
        let (fs, _r, mut w) = setup_ops();
        fs.put(r"C:\w\old\x.txt", "x");
        let check = vec![
            PathBuf::from(r"C:\w\old\x.txt"),
            PathBuf::from(r"C:\w\old\gone.txt"),
        ];
        w.submit_io(Job::RenameEntry {
            req: 1,
            from: PathBuf::from(r"C:\w\old"),
            to: PathBuf::from(r"C:\w\new"),
            check,
        });
        let (result, affected) = op_result(wait_one(&mut w), 1);
        assert!(result.is_ok());
        // 古いパスはどちらも無い。
        assert_eq!(
            affected,
            vec![
                (PathBuf::from(r"C:\w\old\x.txt"), false),
                (PathBuf::from(r"C:\w\old\gone.txt"), false)
            ]
        );
        assert!(fs.exists(Path::new(r"C:\w\new\x.txt")));

        // 失敗（共有違反）のとき、古いパスのタブは実在のまま。
        fs.lock(Path::new(r"C:\w\new\x.txt"));
        w.submit_io(Job::RenameEntry {
            req: 2,
            from: PathBuf::from(r"C:\w\new"),
            to: PathBuf::from(r"C:\w\again"),
            check: vec![PathBuf::from(r"C:\w\new\x.txt")],
        });
        let (result, affected) = op_result(wait_one(&mut w), 2);
        assert_eq!(platform_kind(result), ErrorKind::Locked);
        assert_eq!(affected, vec![(PathBuf::from(r"C:\w\new\x.txt"), true)]);
    }

    #[test]
    fn delete_permanent_reports_only_the_really_missing_tabs() {
        let (fs, _r, mut w) = setup_ops();
        fs.put(r"C:\w\d\a.txt", "a");
        fs.put(r"C:\w\d\b.txt", "b");
        fs.put(r"C:\w\keep.txt", "k");
        let check = vec![
            PathBuf::from(r"C:\w\d\a.txt"),
            PathBuf::from(r"C:\w\keep.txt"),
        ];
        w.submit_io(Job::DeletePermanent {
            req: 1,
            path: PathBuf::from(r"C:\w\d"),
            check,
        });
        let (result, affected) = op_result(wait_one(&mut w), 1);
        assert!(result.is_ok());
        assert_eq!(
            affected,
            vec![
                (PathBuf::from(r"C:\w\d\a.txt"), false),
                (PathBuf::from(r"C:\w\keep.txt"), true)
            ]
        );

        // 読み取り専用で止まる：配下は残り、実在のまま。
        fs.put(r"C:\w\ro\f.txt", "f");
        fs.set_readonly(Path::new(r"C:\w\ro\f.txt"), true);
        w.submit_io(Job::DeletePermanent {
            req: 2,
            path: PathBuf::from(r"C:\w\ro"),
            check: vec![PathBuf::from(r"C:\w\ro\f.txt")],
        });
        let (result, affected) = op_result(wait_one(&mut w), 2);
        assert_eq!(platform_kind(result), ErrorKind::PermissionDenied);
        assert_eq!(affected, vec![(PathBuf::from(r"C:\w\ro\f.txt"), true)]);
        assert_eq!(fs.op_count(FakeOp::DeletePermanent), 2);
    }

    #[test]
    fn recycle_entry_reports_outcome_and_affected() {
        let (fs, recycle, mut w) = setup_ops();
        fs.put(r"C:\w\a.txt", "a");
        fs.put(r"C:\w\b.txt", "b");
        let job = |req: u64, p: &str| Job::RecycleEntry {
            req,
            path: PathBuf::from(p),
            check: vec![PathBuf::from(p)],
        };
        w.submit_io(job(1, r"C:\w\a.txt"));
        match wait_one(&mut w) {
            Notify::RecycleDone {
                req: 1,
                result,
                affected,
            } => {
                assert_eq!(result.ok(), Some(RecycleOutcome::Recycled));
                assert_eq!(affected, vec![(PathBuf::from(r"C:\w\a.txt"), false)]);
            }
            other => panic!("unexpected {other:?}"),
        }
        // CannotRecycle：何も消えず、実在のまま。
        recycle.script(r"C:\w\b.txt", Ok(RecycleOutcome::CannotRecycle));
        w.submit_io(job(2, r"C:\w\b.txt"));
        match wait_one(&mut w) {
            Notify::RecycleDone {
                req: 2,
                result,
                affected,
            } => {
                assert_eq!(result.ok(), Some(RecycleOutcome::CannotRecycle));
                assert_eq!(affected, vec![(PathBuf::from(r"C:\w\b.txt"), true)]);
            }
            other => panic!("unexpected {other:?}"),
        }
        // エラー（Locked）はそのまま返る。
        recycle.script(r"C:\w\b.txt", Err(ErrorKind::Locked));
        w.submit_io(job(3, r"C:\w\b.txt"));
        match wait_one(&mut w) {
            Notify::RecycleDone {
                req: 3,
                result: Err(CoreError::Platform(e)),
                affected,
            } => {
                assert_eq!(e.kind, ErrorKind::Locked);
                assert_eq!(affected, vec![(PathBuf::from(r"C:\w\b.txt"), true)]);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(recycle.calls().len(), 3);
        assert_eq!(recycle.recycled(), vec![PathBuf::from(r"C:\w\a.txt")]);
    }

    #[test]
    fn io_lane_keeps_load_then_rename_order() {
        let (fs, _r, mut w) = setup_ops();
        fs.put(r"C:\w\a.txt", "hello");
        w.submit_io(Job::Load {
            req: 1,
            path: PathBuf::from(r"C:\w\a.txt"),
            new_file_eol: Eol::Lf,
        });
        w.submit_io(Job::RenameEntry {
            req: 2,
            from: PathBuf::from(r"C:\w\a.txt"),
            to: PathBuf::from(r"C:\w\b.txt"),
            check: Vec::new(),
        });
        w.submit_io(Job::Stat {
            req: 3,
            path: PathBuf::from(r"C:\w\b.txt"),
        });
        match wait_one(&mut w) {
            Notify::Loaded { req: 1, result } => assert!(result.is_ok(), "改名の前に読み込めた"),
            other => panic!("unexpected {other:?}"),
        }
        let (result, _) = op_result(wait_one(&mut w), 2);
        assert!(result.is_ok());
        match wait_one(&mut w) {
            Notify::Stat { req: 3, result } => assert!(result.unwrap().exists),
            other => panic!("unexpected {other:?}"),
        }
        assert!(!w.is_started(Lane::Scan), "Scan のスレッドは作らない");
    }

    #[test]
    fn panic_in_entry_jobs_becomes_internal_and_worker_survives() {
        let mut w = Workers::new(
            Arc::new(Panicky),
            Arc::new(PanickyRecycle),
            Arc::new(FakeWaker::default()),
        );
        let jobs = [
            Job::CreateEntry {
                req: 1,
                path: p(),
                kind: EntryKind::File,
            },
            Job::CreateEntry {
                req: 2,
                path: p(),
                kind: EntryKind::Dir,
            },
            Job::RenameEntry {
                req: 3,
                from: p(),
                to: p(),
                check: vec![p()],
            },
            Job::DeletePermanent {
                req: 4,
                path: p(),
                check: Vec::new(),
            },
        ];
        for job in jobs {
            w.submit_io(job);
        }
        for want in 1..=4 {
            let (result, affected) = op_result(wait_one(&mut w), want);
            assert_eq!(result.err(), Some(CoreError::Internal));
            assert!(affected.is_empty());
        }
        w.submit_io(Job::RecycleEntry {
            req: 5,
            path: p(),
            check: Vec::new(),
        });
        match wait_one(&mut w) {
            Notify::RecycleDone { req: 5, result, .. } => {
                assert_eq!(result.err(), Some(CoreError::Internal));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    // ---- 単位 #11（T014）：退避ストアのジョブ（WK01〜WK05） ----

    use ulide_core::recovery::manifest::SnapshotEntry;
    use ulide_core::recovery::store::EntryMeta;

    fn snap_item(tab_id: u32, text: &str) -> SnapItem {
        SnapItem {
            tab_id,
            rev: 1,
            snapshot: Buffer::from_text(text, Eol::Lf).snapshot(),
            meta: EntryMeta {
                original_path: None,
                display_name: format!("t{tab_id}"),
                lf_count: 0,
                crlf_count: 0,
                new_eol: Eol::Lf,
                new_file: true,
                read_only: false,
                baseline: None,
            },
        }
    }

    fn store_on(fs: Arc<dyn FsOps>) -> Arc<Mutex<Store>> {
        Arc::new(Mutex::new(Store::new(
            fs,
            Some(PathBuf::from(r"C:\data")),
            "0.1.0",
        )))
    }

    fn rec(store: &Arc<Mutex<Store>>, job: RecoveryJob) -> Job {
        Job::Recovery {
            store: store.clone(),
            job,
        }
    }

    fn fake_candidate() -> Candidate {
        Candidate {
            folder: 0,
            entry: SnapshotEntry {
                tab_id: 5,
                byte_len: 0,
                fnv1a64: 0,
                original_path: None,
                display_name: "x".into(),
                bom: false,
                lf_count: 0,
                crlf_count: 0,
                new_eol: None,
                new_file: true,
                read_only: false,
                disk_mtime: None,
                disk_size: None,
                saved_at_ms: 0,
            },
        }
    }

    #[test]
    fn wk01_save_then_recovery_remove_keep_fifo_order() {
        let (fs, _wk, mut w) = setup();
        let store = store_on(fs.clone());
        let buf = Buffer::from_text("abc", Eol::Lf);
        w.submit_io(Job::Save {
            req: 1,
            job: SaveJob {
                path: p(),
                snapshot: buf.snapshot(),
                state_id: 1,
                expected: None,
            },
        });
        w.submit_io(rec(&store, RecoveryJob::Remove { tabs: vec![1] }));
        w.submit_io(rec(&store, RecoveryJob::Release));
        assert!(matches!(wait_one(&mut w), Notify::Saved { req: 1, .. }));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Removed(0))
        ));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Released)
        ));
    }

    #[test]
    fn recovery_batch_scan_read_discard_round_trip() {
        let (fs, waker, mut w) = setup();
        fs.put_dir(r"C:\data");
        let store = store_on(fs.clone());
        w.submit_io(rec(
            &store,
            RecoveryJob::SnapshotBatch {
                items: vec![snap_item(1, "one"), snap_item(2, "two")],
                now_ms: 1_000,
            },
        ));
        match wait_one(&mut w) {
            Notify::Recovery(RecoveryNote::Batch {
                result: BatchResult::Done(outcomes, entries),
                worker_ms,
            }) => {
                assert_eq!(entries, 2);
                assert!(worker_ms >= 0.0);
                assert!(matches!(
                    outcomes[..],
                    [
                        SnapOutcome::Written { tab_id: 1, rev: 1 },
                        SnapOutcome::Written { tab_id: 2, rev: 1 }
                    ]
                ));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        // 自分のフォルダは `scan` の対象外。別の Store（次の起動）で見つかる。
        w.submit_io(rec(&store, RecoveryJob::Finish { keep: true }));
        let next = store_on(fs.clone());
        w.submit_io(rec(&next, RecoveryJob::Scan));
        let Notify::Recovery(RecoveryNote::Found(found)) = wait_one(&mut w) else {
            panic!("expected Found")
        };
        assert_eq!(found.candidates.len(), 2);
        let first = found.candidates[0].clone();
        w.submit_io(rec(
            &next,
            RecoveryJob::ReadEntry {
                idx: 0,
                cand: first.clone(),
            },
        ));
        match wait_one(&mut w) {
            Notify::Recovery(RecoveryNote::EntryRead { idx: 0, result }) => {
                assert_eq!(result.expect("read").entry.tab_id, first.entry.tab_id);
            }
            other => panic!("unexpected {other:?}"),
        }
        w.submit_io(rec(
            &next,
            RecoveryJob::Discard {
                idx: 0,
                cand: first,
            },
        ));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Discarded { idx: 0, ok: true })
        ));
    }

    #[test]
    fn wk02_panicking_snapshot_batch_becomes_failed_internal_and_worker_survives() {
        let mut w = Workers::new(
            Arc::new(Panicky),
            Arc::new(PanickyRecycle),
            Arc::new(FakeWaker::default()),
        );
        let store = store_on(Arc::new(Panicky));
        w.submit_io(rec(
            &store,
            RecoveryJob::SnapshotBatch {
                items: vec![snap_item(3, "a"), snap_item(4, "b")],
                now_ms: 1,
            },
        ));
        match wait_one(&mut w) {
            Notify::Recovery(RecoveryNote::Batch {
                result: BatchResult::Done(outcomes, _),
                ..
            }) => {
                assert_eq!(outcomes.len(), 2);
                for (o, want) in outcomes.iter().zip([3, 4]) {
                    match o {
                        SnapOutcome::Failed { tab_id, err } => {
                            assert_eq!(*tab_id, want);
                            assert_eq!(err.kind, ErrorKind::Internal);
                        }
                        other => panic!("unexpected {other:?}"),
                    }
                }
            }
            other => panic!("unexpected {other:?}"),
        }
        // 同じワーカーが次のジョブも処理できる。
        w.submit_io(Job::Stat { req: 2, path: p() });
        assert!(matches!(wait_one(&mut w), Notify::Stat { req: 2, .. }));
    }

    #[test]
    fn perf_panic_returns_panicked_and_worker_survives() {
        let (_fs, _wk, mut w) = setup();
        let store = store_on(Arc::new(FakeFs::new()));
        w.submit_io(rec(&store, RecoveryJob::PerfPanic));
        w.submit_io(rec(&store, RecoveryJob::Release));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Panicked)
        ));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Released)
        ));
    }

    #[test]
    fn wk03_panicked_read_entry_becomes_io_internal() {
        let store = store_on(Arc::new(FakeFs::new()));
        let job = rec(
            &store,
            RecoveryJob::ReadEntry {
                idx: 7,
                cand: fake_candidate(),
            },
        );
        match internal_result(&job) {
            Some(Notify::Recovery(RecoveryNote::EntryRead {
                idx: 7,
                result: Err(RestoreError::Io(e)),
            })) => assert_eq!(e.kind, ErrorKind::Internal),
            other => panic!("unexpected {other:?}"),
        }
        let job = rec(
            &store,
            RecoveryJob::Discard {
                idx: 2,
                cand: fake_candidate(),
            },
        );
        assert!(matches!(
            internal_result(&job),
            Some(Notify::Recovery(RecoveryNote::Discarded {
                idx: 2,
                ok: false
            }))
        ));
        assert!(matches!(
            internal_result(&rec(&store, RecoveryJob::PerfPanic)),
            Some(Notify::Recovery(RecoveryNote::Panicked))
        ));
        assert!(internal_result(&rec(&store, RecoveryJob::Finish { keep: true })).is_none());
    }

    #[test]
    fn wk04_poisoned_store_mutex_does_not_stop_remove() {
        let (fs, _wk, mut w) = setup();
        let store = store_on(fs);
        let poison = store.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison (expected in test)");
        })
        .join();
        assert!(store.is_poisoned());
        w.submit_io(rec(&store, RecoveryJob::Remove { tabs: vec![1, 2] }));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Removed(0))
        ));
    }

    #[test]
    fn wk05_recovery_jobs_run_on_io_and_never_start_scan() {
        let (fs, _wk, mut w) = setup();
        let store = store_on(fs);
        // `Scan` を指定して渡しても `Io` になる。
        w.submit(Lane::Scan, rec(&store, RecoveryJob::Scan));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Found(_))
        ));
        w.submit_io(rec(&store, RecoveryJob::Release));
        assert!(matches!(
            wait_one(&mut w),
            Notify::Recovery(RecoveryNote::Released)
        ));
        assert!(w.is_started(Lane::Io));
        assert!(!w.is_started(Lane::Scan));
    }

    // ---- 単位 #21（T010）：遅延起動レーン Lane::Git と GitStatus / GitDiff ----

    fn setup_git() -> (Arc<FakeFs>, Arc<FakeWaker>, Arc<FakeGitRunner>, Workers) {
        let fs = Arc::new(FakeFs::new());
        let waker = Arc::new(FakeWaker::default());
        let runner = Arc::new(FakeGitRunner::new());
        let w = Workers::new(
            fs.clone(),
            Arc::new(FakeRecycle::new(fs.clone())),
            waker.clone(),
        )
        .with_git_runner(runner.clone());
        (fs, waker, runner, w)
    }

    #[test]
    fn git_lane_is_lazy_routes_strictly_and_defaults_to_not_installed() {
        let (fs, _wk, mut w) = setup();
        fs.put(p(), b"x".to_vec());
        w.submit_io(Job::Stat { req: 1, path: p() });
        let _ = wait_one(&mut w);
        let (find, _) = find_job(2, 0, "abc", "a", 10);
        w.submit(Lane::Scan, find);
        let _ = wait_one(&mut w);
        assert!(w.is_started(Lane::Io));
        assert!(w.is_started(Lane::Scan));
        assert!(!w.is_started(Lane::Git), "Git ジョブ前は起動しない");

        // `Lane::Io` を渡しても `Lane::Git` へ強制ルーティングされ、既定の NoGitRunner は NotInstalled を返す。
        w.submit(
            Lane::Io,
            Job::GitStatus {
                req: 3,
                repo_gen: 1,
                ws_root: PathBuf::from(r"C:\repo"),
                manual: true,
                known_repo: None,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        match wait_one(&mut w) {
            Notify::GitStatus {
                req: 3,
                repo_gen: 1,
                manual: true,
                outcome: GitStatusOutcome::NotInstalled,
                runner_calls: 1,
            } => {}
            other => panic!("unexpected {other:?}"),
        }
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn git_status_happy_path_runs_rev_parse_status_and_detects_merge_head() {
        let (fs, waker, runner, mut w) = setup_git();
        let ws_root = PathBuf::from(r"C:\repo");
        runner.set_rev_parse(Ok(GitOutput::ok(b"C:/repo\n.git\n\n")));
        let status_bytes = concat!(
            "# branch.oid 0123456789abcdef\0",
            "# branch.head main\0",
            "# branch.ab +2 -1\0",
            "1 .M N... 100644 100644 100644 1111111 2222222 src/main.rs\0",
        );
        runner.set_status(Ok(GitOutput::ok(status_bytes.as_bytes())));
        fs.put(r"C:\repo\.git\MERGE_HEAD", "deadbeef");

        w.submit_git(Job::GitStatus {
            req: 10,
            repo_gen: 4,
            ws_root: ws_root.clone(),
            manual: false,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Io));
        assert!(!w.is_started(Lane::Scan));

        match wait_one(&mut w) {
            Notify::GitStatus {
                req: 10,
                repo_gen: 4,
                manual: false,
                outcome: GitStatusOutcome::Ready(status),
                runner_calls: 2,
            } => {
                assert_eq!(status.repo_root, ws_root);
                assert_eq!(status.git_dir, PathBuf::from(r"C:\repo\.git"));
                assert_eq!(status.ws_prefix, "");
                assert_eq!(status.branch.name, "main");
                assert_eq!(status.branch.ahead, 2);
                assert_eq!(status.branch.behind, 1);
                assert_eq!(status.branch.operation, RepoOperation::Merge);
                assert_eq!(status.dirty_count, 1);
                assert_eq!(
                    status.file_status("src/main.rs"),
                    Some(FileStatus::Modified)
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        assert!(w.cancels.is_empty());
        assert_eq!(
            runner.calls(),
            vec![(ws_root.clone(), GitOp::RevParse), (ws_root, GitOp::Status),]
        );
    }

    #[test]
    fn detect_repo_operation_respects_priority_and_nonexistent_files() {
        let fs = FakeFs::new();
        let git_dir = PathBuf::from(r"C:\repo\.git");
        assert_eq!(detect_repo_operation(&fs, &git_dir), RepoOperation::None);

        fs.put(r"C:\repo\.git\REVERT_HEAD", "1");
        assert_eq!(detect_repo_operation(&fs, &git_dir), RepoOperation::Revert);

        fs.put(r"C:\repo\.git\CHERRY_PICK_HEAD", "2");
        assert_eq!(
            detect_repo_operation(&fs, &git_dir),
            RepoOperation::CherryPick
        );

        fs.put(r"C:\repo\.git\MERGE_HEAD", "3");
        assert_eq!(detect_repo_operation(&fs, &git_dir), RepoOperation::Merge);

        fs.put_dir(r"C:\repo\.git\rebase-apply");
        assert_eq!(detect_repo_operation(&fs, &git_dir), RepoOperation::Rebase);

        fs.remove(Path::new(r"C:\repo\.git\rebase-apply"));
        fs.put_dir(r"C:\repo\.git\rebase-merge");
        assert_eq!(detect_repo_operation(&fs, &git_dir), RepoOperation::Rebase);
    }

    #[test]
    fn git_status_known_repo_skips_rev_parse_and_rechecks_when_status_fails() {
        let (_fs, _wk, runner, mut w) = setup_git();
        let repo_root = PathBuf::from(r"C:\repo");
        let git_dir = PathBuf::from(r"C:\repo\.git");
        let known = (repo_root.clone(), git_dir.clone(), String::new());
        runner.set_status(Ok(GitOutput::ok(b"# branch.head dev\0")));

        w.submit_git(Job::GitStatus {
            req: 20,
            repo_gen: 2,
            ws_root: repo_root.clone(),
            manual: false,
            known_repo: Some(known.clone()),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        match wait_one(&mut w) {
            Notify::GitStatus {
                req: 20,
                outcome: GitStatusOutcome::Ready(status),
                runner_calls: 1,
                ..
            } => assert_eq!(status.branch.name, "dev"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(runner.calls(), vec![(repo_root.clone(), GitOp::Status)]);
        runner.clear_calls();

        // `.git` が消えた等で `status` が非 0 のときは `rev-parse` で再確認し `NotARepo` にする。
        runner.set_status(Ok(GitOutput {
            exit_code: 128,
            stdout: Vec::new(),
            truncated: false,
        }));
        runner.set_rev_parse(Ok(GitOutput {
            exit_code: 128,
            stdout: Vec::new(),
            truncated: false,
        }));
        w.submit_git(Job::GitStatus {
            req: 21,
            repo_gen: 2,
            ws_root: repo_root.clone(),
            manual: true,
            known_repo: Some(known.clone()),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 21,
                outcome: GitStatusOutcome::NotARepo,
                runner_calls: 2,
                ..
            }
        ));

        // `rev-parse` は通るが `status` が失敗するときは `Failed`。
        runner.set_rev_parse(Ok(GitOutput::ok(b"C:/repo\n.git\n\n")));
        w.submit_git(Job::GitStatus {
            req: 22,
            repo_gen: 2,
            ws_root: repo_root,
            manual: false,
            known_repo: Some(known),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 22,
                outcome: GitStatusOutcome::Failed,
                runner_calls: 2,
                ..
            }
        ));
    }

    #[test]
    fn git_status_reports_not_a_repo_not_installed_timed_out_failed_and_cancelled() {
        let (_fs, _wk, runner, mut w) = setup_git();
        let ws = PathBuf::from(r"C:\plain");

        // 1. NotARepo（FakeGitRunner の既定は exit_code 128）
        w.submit_git(Job::GitStatus {
            req: 30,
            repo_gen: 1,
            ws_root: ws.clone(),
            manual: false,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 30,
                outcome: GitStatusOutcome::NotARepo,
                runner_calls: 1,
                ..
            }
        ));

        // 2. Cancelled（開始前に取り消し済み → runner を呼ばない）
        runner.clear_calls();
        w.submit_git(Job::GitStatus {
            req: 31,
            repo_gen: 1,
            ws_root: ws.clone(),
            manual: false,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 31,
                outcome: GitStatusOutcome::Cancelled,
                runner_calls: 0,
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);

        // 3. TimedOut
        runner.set_rev_parse(Err(GitError::TimedOut));
        w.submit_git(Job::GitStatus {
            req: 32,
            repo_gen: 1,
            ws_root: ws.clone(),
            manual: false,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 32,
                outcome: GitStatusOutcome::TimedOut,
                runner_calls: 1,
                ..
            }
        ));

        // 4. Failed
        runner.set_rev_parse(Err(GitError::Failed(5)));
        w.submit_git(Job::GitStatus {
            req: 33,
            repo_gen: 1,
            ws_root: ws.clone(),
            manual: false,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 33,
                outcome: GitStatusOutcome::Failed,
                runner_calls: 1,
                ..
            }
        ));

        // 5. NotInstalled（`set_git_runner` で起動後に差し替えても反映される）
        let fresh = Arc::new(FakeGitRunner::new());
        fresh.set_not_installed();
        w.set_git_runner(fresh);
        w.submit_git(Job::GitStatus {
            req: 34,
            repo_gen: 1,
            ws_root: ws,
            manual: true,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 34,
                manual: true,
                outcome: GitStatusOutcome::NotInstalled,
                runner_calls: 1,
                ..
            }
        ));
    }

    #[test]
    fn git_diff_parses_hunks_and_handles_cancel_and_errors() {
        let (_fs, _wk, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        let diff_out = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "@@ -2,0 +3,2 @@\n",
            "+added1\n",
            "+added2\n",
            "@@ -10 +12 @@\n",
            "-old\n",
            "+new\n",
            "@@ -20,2 +21,0 @@\n",
            "-del1\n",
            "-del2\n",
        );
        runner.set_diff("src/lib.rs", Ok(GitOutput::ok(diff_out.as_bytes())));

        // `Lane::Scan` を指定しても `Lane::Git` へルーティングされる。
        w.submit(
            Lane::Scan,
            Job::GitDiff {
                req: 40,
                repo_gen: 3,
                tab: 7,
                doc_rev: 11,
                repo_root: repo.clone(),
                repo_rel: "src/lib.rs".to_owned(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Scan));
        match wait_one(&mut w) {
            Notify::GitDiff {
                req: 40,
                repo_gen: 3,
                tab: 7,
                doc_rev: 11,
                hunks: Some(hunks),
                runner_calls: 1,
            } => {
                assert_eq!(
                    hunks,
                    vec![
                        DiffHunk {
                            kind: HunkKind::Added,
                            start: 2,
                            count: 2,
                        },
                        DiffHunk {
                            kind: HunkKind::Modified,
                            start: 11,
                            count: 1,
                        },
                        DiffHunk {
                            kind: HunkKind::Deleted,
                            start: 21,
                            count: 0,
                        },
                    ]
                );
            }
            other => panic!("unexpected {other:?}"),
        }

        // 実行エラー時は `hunks: None`（`runner_calls: 1`）。
        runner.set_diff("src/err.rs", Err(GitError::TimedOut));
        w.submit_git(Job::GitDiff {
            req: 41,
            repo_gen: 3,
            tab: 7,
            doc_rev: 12,
            repo_root: repo.clone(),
            repo_rel: "src/err.rs".to_owned(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiff {
                req: 41,
                hunks: None,
                runner_calls: 1,
                ..
            }
        ));

        // 終了コード非 0 でも `hunks: None`（`runner_calls: 1`）。
        runner.set_diff(
            "src/nonzero.rs",
            Ok(GitOutput {
                exit_code: 128,
                stdout: b"@@ -1 +1 @@\n".to_vec(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitDiff {
            req: 42,
            repo_gen: 3,
            tab: 7,
            doc_rev: 13,
            repo_root: repo.clone(),
            repo_rel: "src/nonzero.rs".to_owned(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiff {
                req: 42,
                hunks: None,
                runner_calls: 1,
                ..
            }
        ));

        // 開始前キャンセル時は `hunks: None` かつ `runner_calls: 0`。
        runner.clear_calls();
        w.submit_git(Job::GitDiff {
            req: 43,
            repo_gen: 3,
            tab: 7,
            doc_rev: 14,
            repo_root: repo,
            repo_rel: "src/lib.rs".to_owned(),
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiff {
                req: 43,
                hunks: None,
                runner_calls: 0,
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);
        assert!(w.cancels.is_empty());
    }

    struct PanickyGitRunner;
    impl GitRunner for PanickyGitRunner {
        fn run(
            &self,
            _cwd: &Path,
            _op: &GitOp,
            _timeout: Duration,
            _cancel: &AtomicBool,
        ) -> Result<GitOutput, GitError> {
            panic!("git boom (expected in test)");
        }
    }

    #[test]
    fn git_panic_becomes_failed_or_none_and_worker_survives() {
        let (_fs, _wk, mut w) = setup();
        w.set_git_runner(Arc::new(PanickyGitRunner));
        w.submit_git(Job::GitStatus {
            req: 50,
            repo_gen: 1,
            ws_root: PathBuf::from(r"C:\repo"),
            manual: true,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 50,
                repo_gen: 1,
                manual: true,
                outcome: GitStatusOutcome::Failed,
                runner_calls: 0,
            }
        ));
        w.submit_git(Job::GitDiff {
            req: 51,
            repo_gen: 1,
            tab: 2,
            doc_rev: 9,
            repo_root: PathBuf::from(r"C:\repo"),
            repo_rel: "a.rs".to_owned(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiff {
                req: 51,
                repo_gen: 1,
                tab: 2,
                doc_rev: 9,
                hunks: None,
                runner_calls: 0,
            }
        ));

        // 差し替え後も同じワーカーで次のジョブを処理できる。
        let ok_runner = Arc::new(FakeGitRunner::new());
        ok_runner.set_rev_parse(Ok(GitOutput::ok(b"C:/repo\n.git\n\n")));
        ok_runner.set_status(Ok(GitOutput::ok(b"# branch.head main\0")));
        w.set_git_runner(ok_runner);
        w.submit_git(Job::GitStatus {
            req: 52,
            repo_gen: 2,
            ws_root: PathBuf::from(r"C:\repo"),
            manual: false,
            known_repo: None,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStatus {
                req: 52,
                outcome: GitStatusOutcome::Ready(_),
                runner_calls: 2,
                ..
            }
        ));
    }

    #[test]
    fn shutdown_cancels_in_flight_git_job_and_joins_cleanly() {
        let entered = Arc::new(AtomicBool::new(false));
        let entered_in = entered.clone();
        let runner = Arc::new(FakeGitRunner::with_handler(
            move |_cwd, _op, timeout, cancel| {
                entered_in.store(true, Ordering::SeqCst);
                let start = Instant::now();
                while !cancel.load(Ordering::Relaxed) {
                    if start.elapsed() >= timeout {
                        return Err(GitError::TimedOut);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(GitError::Cancelled)
            },
        ));
        let fs = Arc::new(FakeFs::new());
        let mut w = Workers::new(
            fs.clone(),
            Arc::new(FakeRecycle::new(fs)),
            Arc::new(FakeWaker::default()),
        )
        .with_git_runner(runner);

        let cancel = Arc::new(AtomicBool::new(false));
        w.submit_git(Job::GitStatus {
            req: 60,
            repo_gen: 1,
            ws_root: PathBuf::from(r"C:\repo"),
            manual: false,
            known_repo: None,
            cancel: cancel.clone(),
        });
        let wait_start = Instant::now();
        while !entered.load(Ordering::SeqCst) {
            assert!(wait_start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(2));
        }

        let t = Instant::now();
        w.shutdown();
        assert!(
            cancel.load(Ordering::Relaxed),
            "shutdown が取り消しを立てる"
        );
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "キャンセルにより即座に終了・join する"
        );
        assert!(!w.is_started(Lane::Git));
    }

    // ---- 単位 #22（T008）：GitDiffUnified / GitDiscard ----

    #[test]
    fn git_diff_unified_routes_to_git_lane_and_handles_text_binary_empty_and_errors() {
        let (_fs, waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        let diff_out = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "@@ -1,2 +1,2 @@\n",
            " keep\n",
            "-old\n",
            "+new\n",
        );
        runner.set_unified_diff("src/lib.rs", Ok(GitOutput::ok(diff_out.as_bytes())));

        // `Lane::Scan` を指定しても `Lane::Git` へ固定ルーティングされる。
        let src_path = PathBuf::from(r"C:\repo\src\lib.rs");
        w.submit(
            Lane::Scan,
            Job::GitDiffUnified {
                req: 70,
                repo_gen: 5,
                repo_root: repo.clone(),
                repo_rel: "src/lib.rs".to_owned(),
                source_path: src_path.clone(),
                scope: DiffScope::Head,
                warn_unsaved: true,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Scan));
        assert!(!w.is_started(Lane::Io));

        match wait_one(&mut w) {
            Notify::GitDiffUnified {
                req: 70,
                repo_gen: 5,
                source_path,
                repo_rel,
                scope: DiffScope::Head,
                warn_unsaved: true,
                result:
                    Ok(UnifiedDiff::Text {
                        text,
                        line_kinds,
                        hunk_lines,
                        truncated: false,
                    }),
            } => {
                assert_eq!(source_path, src_path);
                assert_eq!(repo_rel, "src/lib.rs");
                assert_eq!(
                    text,
                    "diff --git a/src/lib.rs b/src/lib.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new"
                );
                assert_eq!(
                    line_kinds,
                    vec![
                        DiffLineKind::Header,
                        DiffLineKind::Hunk,
                        DiffLineKind::Context,
                        DiffLineKind::Deleted,
                        DiffLineKind::Added,
                    ]
                );
                assert_eq!(hunk_lines, vec![1]);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);

        // truncated == true が保持されること。
        runner.set_unified_diff(
            "src/big.rs",
            Ok(GitOutput {
                exit_code: 0,
                stdout: b"@@ -1 +1 @@\n+line\n".to_vec(),
                truncated: true,
            }),
        );
        w.submit_git(Job::GitDiffUnified {
            req: 71,
            repo_gen: 5,
            repo_root: repo.clone(),
            repo_rel: "src/big.rs".to_owned(),
            source_path: PathBuf::from(r"C:\repo\src\big.rs"),
            scope: DiffScope::Head,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        match wait_one(&mut w) {
            Notify::GitDiffUnified {
                req: 71,
                result:
                    Ok(UnifiedDiff::Text {
                        line_kinds,
                        truncated: true,
                        ..
                    }),
                ..
            } => {
                assert_eq!(line_kinds.last(), Some(&DiffLineKind::Header));
            }
            other => panic!("unexpected {other:?}"),
        }

        // Binary 判定。
        runner.set_unified_diff(
            "assets/logo.png",
            Ok(GitOutput::ok(
                b"Binary files a/assets/logo.png and b/assets/logo.png differ\n",
            )),
        );
        w.submit_git(Job::GitDiffUnified {
            req: 72,
            repo_gen: 5,
            repo_root: repo.clone(),
            repo_rel: "assets/logo.png".to_owned(),
            source_path: PathBuf::from(r"C:\repo\assets\logo.png"),
            scope: DiffScope::Head,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 72,
                result: Ok(UnifiedDiff::Binary),
                ..
            }
        ));

        // Empty 判定（FakeGitRunner 既定は空の exit_code=0）。
        w.submit_git(Job::GitDiffUnified {
            req: 73,
            repo_gen: 5,
            repo_root: repo.clone(),
            repo_rel: "src/clean.rs".to_owned(),
            source_path: PathBuf::from(r"C:\repo\src\clean.rs"),
            scope: DiffScope::Head,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 73,
                result: Ok(UnifiedDiff::Empty),
                ..
            }
        ));

        // 終了コード非 0 は Err(GitError::Failed(code))。
        runner.set_unified_diff(
            "src/nonzero.rs",
            Ok(GitOutput {
                exit_code: 128,
                stdout: b"@@ -1 +1 @@\n".to_vec(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitDiffUnified {
            req: 74,
            repo_gen: 5,
            repo_root: repo.clone(),
            repo_rel: "src/nonzero.rs".to_owned(),
            source_path: PathBuf::from(r"C:\repo\src\nonzero.rs"),
            scope: DiffScope::Head,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 74,
                result: Err(GitError::Failed(128)),
                ..
            }
        ));

        // ランナーエラーはそのまま返る。
        runner.set_unified_diff("src/timeout.rs", Err(GitError::TimedOut));
        w.submit_git(Job::GitDiffUnified {
            req: 75,
            repo_gen: 5,
            repo_root: repo.clone(),
            repo_rel: "src/timeout.rs".to_owned(),
            source_path: PathBuf::from(r"C:\repo\src\timeout.rs"),
            scope: DiffScope::Head,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 75,
                result: Err(GitError::TimedOut),
                ..
            }
        ));

        // 開始前キャンセル時は runner を呼ばず Err(GitError::Cancelled)。
        runner.clear_calls();
        w.submit_git(Job::GitDiffUnified {
            req: 76,
            repo_gen: 5,
            repo_root: repo,
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src_path,
            scope: DiffScope::Head,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 76,
                result: Err(GitError::Cancelled),
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);
        assert!(w.cancels.is_empty());
    }

    /// `read_file` の呼び出し回数を数える `FsOps` ラッパー（`GitDiscard` 失敗時に読まない検証用）。
    struct CountingReadFs {
        inner: Arc<FakeFs>,
        read_calls: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl FsOps for CountingReadFs {
        fn read_file(
            &self,
            q: &Path,
            limit: u64,
            progress: &dyn Fn(u64, u64),
        ) -> Result<FileRead, PlatformError> {
            self.read_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.read_file(q, limit, progress)
        }
        fn stat(&self, q: &Path) -> Result<FileStat, PlatformError> {
            self.inner.stat(q)
        }
        fn write_atomic(
            &self,
            q: &Path,
            b: &[u8],
            e: Option<Baseline>,
        ) -> Result<SaveOutcome, PlatformError> {
            self.inner.write_atomic(q, b, e)
        }
        fn list_dir(
            &self,
            q: &Path,
            c: &mut dyn FnMut(Vec<ulide_platform::fs::DirEntry>),
        ) -> Result<(), PlatformError> {
            self.inner.list_dir(q, c)
        }
    }

    #[test]
    fn git_discard_reloads_latest_file_on_success_and_skips_read_on_failure() {
        let inner_fs = Arc::new(FakeFs::new());
        let read_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fs: Arc<dyn FsOps> = Arc::new(CountingReadFs {
            inner: inner_fs.clone(),
            read_calls: read_calls.clone(),
        });
        let runner = Arc::new(FakeGitRunner::new());
        let waker = Arc::new(FakeWaker::default());
        let mut w = Workers::new(
            fs,
            Arc::new(FakeRecycle::new(inner_fs.clone())),
            waker.clone(),
        )
        .with_git_runner(runner.clone());

        let repo = PathBuf::from(r"C:\repo");
        let file_path = PathBuf::from(r"C:\repo\src\a.rs");
        inner_fs.put(&file_path, b"modified\n");
        let fs_hook = inner_fs.clone();
        let hook_path = file_path.clone();
        runner.set_discard_hook(move |_cwd, repo_rel| {
            if repo_rel == "src/a.rs" {
                fs_hook.put(&hook_path, b"restored\n");
            }
        });

        // `Lane::Io` を渡しても `Lane::Git` へ固定ルーティングされ、DiscardFile 成功後に最新内容を読む。
        w.submit(
            Lane::Io,
            Job::GitDiscard {
                req: 80,
                repo_gen: 7,
                tab_id: 4,
                repo_root: repo.clone(),
                repo_rel: "src/a.rs".to_owned(),
                path: file_path.clone(),
                worktree_only: false,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Io));

        match wait_one(&mut w) {
            Notify::GitDiscard {
                req: 80,
                repo_gen: 7,
                tab_id: 4,
                path,
                result: Ok(loaded),
            } => {
                assert_eq!(path, file_path);
                assert_eq!(
                    loaded.buffer.text_range(0..loaded.buffer.len()),
                    "restored\n"
                );
                assert_eq!(loaded.baseline.size, 9);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(read_calls.load(Ordering::SeqCst), 1);
        assert!(waker.wake_count() >= 1);

        // DiscardFile が非 0 終了のときはファイルを読まず Err(GitError::Failed(code))。
        runner.set_discard_result(
            "src/fail.rs",
            Ok(GitOutput {
                exit_code: 128,
                stdout: Vec::new(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitDiscard {
            req: 81,
            repo_gen: 7,
            tab_id: 4,
            repo_root: repo.clone(),
            repo_rel: "src/fail.rs".to_owned(),
            path: file_path.clone(),
            worktree_only: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiscard {
                req: 81,
                result: Err(GitError::Failed(128)),
                ..
            }
        ));
        assert_eq!(read_calls.load(Ordering::SeqCst), 1);

        // DiscardFile がエラーのときもファイルを読まずそのまま Err を返す。
        runner.set_discard_result("src/timeout.rs", Err(GitError::TimedOut));
        w.submit_git(Job::GitDiscard {
            req: 82,
            repo_gen: 7,
            tab_id: 4,
            repo_root: repo.clone(),
            repo_rel: "src/timeout.rs".to_owned(),
            path: file_path.clone(),
            worktree_only: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiscard {
                req: 82,
                result: Err(GitError::TimedOut),
                ..
            }
        ));
        assert_eq!(read_calls.load(Ordering::SeqCst), 1);

        // DiscardFile 成功後の読み込みに失敗した場合は Err(GitError::Failed(1))。
        let missing_path = PathBuf::from(r"C:\repo\src\missing.rs");
        w.submit_git(Job::GitDiscard {
            req: 83,
            repo_gen: 7,
            tab_id: 5,
            repo_root: repo.clone(),
            repo_rel: "src/missing.rs".to_owned(),
            path: missing_path,
            worktree_only: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiscard {
                req: 83,
                tab_id: 5,
                result: Err(GitError::Failed(1)),
                ..
            }
        ));
        assert_eq!(read_calls.load(Ordering::SeqCst), 2);

        // 開始前キャンセル時は runner も fs も呼ばず Err(GitError::Cancelled)。
        runner.clear_calls();
        w.submit_git(Job::GitDiscard {
            req: 84,
            repo_gen: 7,
            tab_id: 4,
            repo_root: repo.clone(),
            repo_rel: "src/a.rs".to_owned(),
            path: file_path.clone(),
            worktree_only: false,
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiscard {
                req: 84,
                result: Err(GitError::Cancelled),
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);
        assert_eq!(read_calls.load(Ordering::SeqCst), 2);
        assert!(w.cancels.is_empty());

        // worktree_only = true のときは GitOp::DiscardWorktree（`checkout --`）を呼ぶ（A-001）。
        runner.clear_calls();
        w.submit_git(Job::GitDiscard {
            req: 85,
            repo_gen: 7,
            tab_id: 4,
            repo_root: repo,
            repo_rel: "src/a.rs".to_owned(),
            path: file_path,
            worktree_only: true,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiscard {
                req: 85,
                result: Ok(_),
                ..
            }
        ));
        assert!(runner.calls().iter().any(|(_, op)| *op
            == GitOp::DiscardWorktree {
                repo_rel: "src/a.rs".to_owned()
            }));
    }

    #[test]
    fn git_diff_unified_and_discard_panic_becomes_failed_and_worker_survives() {
        let (_fs, _wk, mut w) = setup();
        w.set_git_runner(Arc::new(PanickyGitRunner));
        let src_path = PathBuf::from(r"C:\repo\a.rs");
        w.submit_git(Job::GitDiffUnified {
            req: 90,
            repo_gen: 3,
            repo_root: PathBuf::from(r"C:\repo"),
            repo_rel: "a.rs".to_owned(),
            source_path: src_path.clone(),
            scope: DiffScope::Head,
            warn_unsaved: true,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        match wait_one(&mut w) {
            Notify::GitDiffUnified {
                req: 90,
                repo_gen: 3,
                source_path,
                repo_rel,
                scope: DiffScope::Head,
                warn_unsaved: true,
                result: Err(GitError::Failed(1)),
            } => {
                assert_eq!(source_path, src_path);
                assert_eq!(repo_rel, "a.rs");
            }
            other => panic!("unexpected {other:?}"),
        }

        w.submit_git(Job::GitDiscard {
            req: 91,
            repo_gen: 3,
            tab_id: 9,
            repo_root: PathBuf::from(r"C:\repo"),
            repo_rel: "a.rs".to_owned(),
            path: src_path.clone(),
            worktree_only: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        match wait_one(&mut w) {
            Notify::GitDiscard {
                req: 91,
                repo_gen: 3,
                tab_id: 9,
                path,
                result: Err(GitError::Failed(1)),
            } => assert_eq!(path, src_path),
            other => panic!("unexpected {other:?}"),
        }

        // パニック後もワーカーが生存していること。
        let ok_runner = Arc::new(FakeGitRunner::new());
        w.set_git_runner(ok_runner);
        w.submit_git(Job::GitDiffUnified {
            req: 92,
            repo_gen: 4,
            repo_root: PathBuf::from(r"C:\repo"),
            repo_rel: "a.rs".to_owned(),
            source_path: src_path,
            scope: DiffScope::Head,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 92,
                scope: DiffScope::Head,
                result: Ok(UnifiedDiff::Empty),
                ..
            }
        ));
    }

    // ---- 単位 #23（T009）：DiffScope / classify_git_error / GitWrite / GitListBranches ----

    #[test]
    fn classify_git_error_categorizes_all_error_kinds() {
        assert_eq!(
            classify_git_error(b"Author identity unknown\n*** Please tell me who you are.\n"),
            GitOpErrorKind::IdentityMissing
        );
        assert_eq!(
            classify_git_error(b"FATAL: UNABLE TO AUTO-DETECT EMAIL ADDRESS"),
            GitOpErrorKind::IdentityMissing
        );
        assert_eq!(
            classify_git_error(
                b"error: Your local changes to the following files would be overwritten by checkout:"
            ),
            GitOpErrorKind::CheckoutConflict
        );
        assert_eq!(
            classify_git_error(b"error: file.rs: needs merge\n"),
            GitOpErrorKind::CheckoutConflict
        );
        assert_eq!(
            classify_git_error(b"fatal: cannot do a partial commit during a merge (unmerged)"),
            GitOpErrorKind::CheckoutConflict
        );
        assert_eq!(
            classify_git_error(b"fatal: a branch named 'feat/a' already exists\n"),
            GitOpErrorKind::BranchAlreadyExists
        );
        assert_eq!(
            classify_git_error(
                b"fatal: Unable to create 'C:/repo/.git/index.lock': File exists.\n"
            ),
            GitOpErrorKind::IndexLocked
        );
        assert_eq!(
            classify_git_error(b"Unable to create lockfile for ref"),
            GitOpErrorKind::IndexLocked
        );
        assert_eq!(
            classify_git_error(b"fatal: not a valid object name"),
            GitOpErrorKind::Other
        );
        assert_eq!(classify_git_error(b""), GitOpErrorKind::Other);
        assert_eq!(classify_git_error(&[0xff, 0xfe]), GitOpErrorKind::Other);
    }

    #[test]
    fn git_diff_unified_dispatches_staged_and_unstaged_scopes() {
        let (_fs, _waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        let src_path = PathBuf::from(r"C:\repo\src\lib.rs");

        runner.set_unified_staged_diff(
            "src/lib.rs",
            Ok(GitOutput::ok(b"@@ -1 +1 @@\n-old\n+staged\n")),
        );
        runner.set_unified_unstaged_diff(
            "src/lib.rs",
            Ok(GitOutput::ok(b"@@ -1 +1 @@\n-staged\n+work\n")),
        );

        w.submit_git(Job::GitDiffUnified {
            req: 100,
            repo_gen: 1,
            repo_root: repo.clone(),
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src_path.clone(),
            scope: DiffScope::Staged,
            warn_unsaved: false,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        match wait_one(&mut w) {
            Notify::GitDiffUnified {
                req: 100,
                scope: DiffScope::Staged,
                result: Ok(UnifiedDiff::Text { text, .. }),
                ..
            } => assert!(text.contains("+staged")),
            other => panic!("unexpected {other:?}"),
        }

        w.submit_git(Job::GitDiffUnified {
            req: 101,
            repo_gen: 1,
            repo_root: repo.clone(),
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src_path,
            scope: DiffScope::Unstaged,
            warn_unsaved: true,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        match wait_one(&mut w) {
            Notify::GitDiffUnified {
                req: 101,
                scope: DiffScope::Unstaged,
                warn_unsaved: true,
                result: Ok(UnifiedDiff::Text { text, .. }),
                ..
            } => assert!(text.contains("+work")),
            other => panic!("unexpected {other:?}"),
        }

        assert_eq!(
            runner.calls(),
            vec![
                (
                    repo.clone(),
                    GitOp::DiffUnifiedStaged {
                        repo_rel: "src/lib.rs".to_owned(),
                    },
                ),
                (
                    repo,
                    GitOp::DiffUnifiedUnstaged {
                        repo_rel: "src/lib.rs".to_owned(),
                    },
                ),
            ]
        );
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn git_write_routes_to_git_lane_executes_ops_and_classifies_errors() {
        let (_fs, waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");

        let ops = vec![
            (
                GitWriteOp::StageFile {
                    repo_rel: "src/a.rs".to_owned(),
                },
                GitOp::StageFile {
                    repo_rel: "src/a.rs".to_owned(),
                },
            ),
            (
                GitWriteOp::StageAll {
                    scope_rel: Some("sub".to_owned()),
                },
                GitOp::StageAll {
                    scope_rel: Some("sub".to_owned()),
                },
            ),
            (
                GitWriteOp::UnstageFile {
                    repo_rel: "src/a.rs".to_owned(),
                    initial: true,
                },
                GitOp::UnstageFile {
                    repo_rel: "src/a.rs".to_owned(),
                    initial: true,
                },
            ),
            (
                GitWriteOp::UnstageAll {
                    scope_rel: None,
                    initial: false,
                },
                GitOp::UnstageAll {
                    scope_rel: None,
                    initial: false,
                },
            ),
            (
                GitWriteOp::Commit {
                    message: "feat: panel".to_owned(),
                },
                GitOp::Commit {
                    message: "feat: panel".to_owned(),
                },
            ),
            (
                GitWriteOp::SwitchBranch {
                    name: "develop".to_owned(),
                },
                GitOp::SwitchBranch {
                    name: "develop".to_owned(),
                },
            ),
            (
                GitWriteOp::CreateBranch {
                    name: "feat/new".to_owned(),
                },
                GitOp::CreateBranch {
                    name: "feat/new".to_owned(),
                },
            ),
        ];

        for (i, (write_op, _)) in ops.iter().enumerate() {
            let req = 110 + i as u64;
            // `Lane::Io` を渡しても `Lane::Git` へ固定ルーティングされる。
            w.submit(
                Lane::Io,
                Job::GitWrite {
                    req,
                    repo_gen: 9,
                    repo_root: repo.clone(),
                    op: write_op.clone(),
                    cancel: Arc::new(AtomicBool::new(false)),
                },
            );
            match wait_one(&mut w) {
                Notify::GitWriteDone {
                    req: got_req,
                    repo_gen: 9,
                    op: got_op,
                    result: Ok(()),
                } => {
                    assert_eq!(got_req, req);
                    assert_eq!(&got_op, write_op);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Io));
        assert!(!w.is_started(Lane::Scan));
        assert!(waker.wake_count() >= ops.len());

        let expected_calls: Vec<(PathBuf, GitOp)> = ops
            .into_iter()
            .map(|(_, git_op)| (repo.clone(), git_op))
            .collect();
        assert_eq!(runner.calls(), expected_calls);

        // 各種エラー分類（終了コード非 0 と GitError）
        runner.set_commit_result(Ok(GitOutput {
            exit_code: 128,
            stdout: b"Author identity unknown\n*** Please tell me who you are.\n".to_vec(),
            truncated: false,
        }));
        w.submit_git(Job::GitWrite {
            req: 120,
            repo_gen: 9,
            repo_root: repo.clone(),
            op: GitWriteOp::Commit {
                message: "msg".to_owned(),
            },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 120,
                result: Err(GitOpErrorKind::IdentityMissing),
                ..
            }
        ));

        runner.set_switch_branch_result(
            "main",
            Ok(GitOutput {
                exit_code: 1,
                stdout: b"error: Your local changes to the following files would be overwritten"
                    .to_vec(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitWrite {
            req: 121,
            repo_gen: 9,
            repo_root: repo.clone(),
            op: GitWriteOp::SwitchBranch {
                name: "main".to_owned(),
            },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 121,
                result: Err(GitOpErrorKind::CheckoutConflict),
                ..
            }
        ));

        runner.set_create_branch_result(
            "dup",
            Ok(GitOutput {
                exit_code: 128,
                stdout: b"fatal: a branch named 'dup' already exists\n".to_vec(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitWrite {
            req: 122,
            repo_gen: 9,
            repo_root: repo.clone(),
            op: GitWriteOp::CreateBranch {
                name: "dup".to_owned(),
            },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 122,
                result: Err(GitOpErrorKind::BranchAlreadyExists),
                ..
            }
        ));

        runner.set_stage_result(
            "locked.rs",
            Ok(GitOutput {
                exit_code: 128,
                stdout: b"fatal: Unable to create 'C:/repo/.git/index.lock': File exists.".to_vec(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitWrite {
            req: 123,
            repo_gen: 9,
            repo_root: repo.clone(),
            op: GitWriteOp::StageFile {
                repo_rel: "locked.rs".to_owned(),
            },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 123,
                result: Err(GitOpErrorKind::IndexLocked),
                ..
            }
        ));

        runner.set_stage_result("timeout.rs", Err(GitError::TimedOut));
        w.submit_git(Job::GitWrite {
            req: 124,
            repo_gen: 9,
            repo_root: repo.clone(),
            op: GitWriteOp::StageFile {
                repo_rel: "timeout.rs".to_owned(),
            },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 124,
                result: Err(GitOpErrorKind::TimedOut),
                ..
            }
        ));

        runner.set_stage_result("fail.rs", Err(GitError::Failed(1)));
        w.submit_git(Job::GitWrite {
            req: 125,
            repo_gen: 9,
            repo_root: repo.clone(),
            op: GitWriteOp::StageFile {
                repo_rel: "fail.rs".to_owned(),
            },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 125,
                result: Err(GitOpErrorKind::Other),
                ..
            }
        ));

        // 開始前キャンセルは runner を呼ばず Cancelled。
        runner.clear_calls();
        w.submit_git(Job::GitWrite {
            req: 126,
            repo_gen: 9,
            repo_root: repo.clone(),
            op: GitWriteOp::StageAll { scope_rel: None },
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 126,
                result: Err(GitOpErrorKind::Cancelled),
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);

        // パニック時は Err(GitOpErrorKind::Other) を返し、ワーカーは生存する。
        w.set_git_runner(Arc::new(PanickyGitRunner));
        w.submit_git(Job::GitWrite {
            req: 127,
            repo_gen: 9,
            repo_root: repo,
            op: GitWriteOp::StageAll { scope_rel: None },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 127,
                result: Err(GitOpErrorKind::Other),
                ..
            }
        ));
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn git_list_branches_routes_to_git_lane_parses_and_handles_errors() {
        let (_fs, waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        runner.set_list_branches(Ok(GitOutput::ok(b" \tfeat/b\n*\tmain\n \tdevelop\n")));

        // `Lane::Scan` を指定しても `Lane::Git` へ固定ルーティングされる。
        w.submit(
            Lane::Scan,
            Job::GitListBranches {
                req: 130,
                repo_gen: 2,
                repo_root: repo.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Scan));
        assert!(!w.is_started(Lane::Io));

        match wait_one(&mut w) {
            Notify::GitBranches {
                req: 130,
                repo_gen: 2,
                result: Ok(branches),
            } => {
                assert_eq!(
                    branches,
                    vec![
                        BranchItem {
                            name: "main".to_owned(),
                            current: true,
                        },
                        BranchItem {
                            name: "develop".to_owned(),
                            current: false,
                        },
                        BranchItem {
                            name: "feat/b".to_owned(),
                            current: false,
                        },
                    ]
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        assert_eq!(runner.calls(), vec![(repo.clone(), GitOp::ListBranches)]);

        // ランナーエラー（TimedOut）の写像。
        runner.set_list_branches(Err(GitError::TimedOut));
        w.submit_git(Job::GitListBranches {
            req: 131,
            repo_gen: 2,
            repo_root: repo.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitBranches {
                req: 131,
                result: Err(GitOpErrorKind::TimedOut),
                ..
            }
        ));

        // 終了コード非 0 は classify_git_error 経由。
        runner.set_list_branches(Ok(GitOutput {
            exit_code: 128,
            stdout: b"fatal: not a git repository".to_vec(),
            truncated: false,
        }));
        w.submit_git(Job::GitListBranches {
            req: 132,
            repo_gen: 2,
            repo_root: repo.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitBranches {
                req: 132,
                result: Err(GitOpErrorKind::Other),
                ..
            }
        ));

        // 開始前キャンセル時は runner を呼ばず Cancelled。
        runner.clear_calls();
        w.submit_git(Job::GitListBranches {
            req: 133,
            repo_gen: 2,
            repo_root: repo.clone(),
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitBranches {
                req: 133,
                result: Err(GitOpErrorKind::Cancelled),
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);

        // パニック時は Err(GitOpErrorKind::Other)。
        w.set_git_runner(Arc::new(PanickyGitRunner));
        w.submit_git(Job::GitListBranches {
            req: 134,
            repo_gen: 2,
            repo_root: repo,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitBranches {
                req: 134,
                result: Err(GitOpErrorKind::Other),
                ..
            }
        ));
        assert!(w.cancels.is_empty());
    }

    // ---- 単位 #24（T009）：リモート同期・Stash・ファイル履歴・Blame・コミット差分 ----

    #[test]
    fn classify_git_error_categorizes_unit24_remote_and_stash_errors() {
        // NothingToStash
        assert_eq!(
            classify_git_error(b"No local changes to save\n"),
            GitOpErrorKind::NothingToStash
        );

        // NoUpstream
        assert_eq!(
            classify_git_error(
                b"There is no tracking information for the current branch.\nPlease specify which branch you want to merge with."
            ),
            GitOpErrorKind::NoUpstream
        );
        assert_eq!(
            classify_git_error(b"fatal: The current branch feat/x has no upstream branch.\n"),
            GitOpErrorKind::NoUpstream
        );
        assert_eq!(
            classify_git_error(b"fatal: no upstream configured for branch 'main'\n"),
            GitOpErrorKind::NoUpstream
        );
        assert_eq!(
            classify_git_error(b"Please specify which branch you want to merge with.\n"),
            GitOpErrorKind::NoUpstream
        );

        // NoRemote (takes precedence over "could not read from remote repository")
        assert_eq!(
            classify_git_error(b"fatal: No configured push destination.\n"),
            GitOpErrorKind::NoRemote
        );
        assert_eq!(
            classify_git_error(b"fatal: No such remote 'origin'\n"),
            GitOpErrorKind::NoRemote
        );
        assert_eq!(
            classify_git_error(
                b"fatal: 'origin' does not appear to be a git repository\nfatal: Could not read from remote repository.\n"
            ),
            GitOpErrorKind::NoRemote
        );

        // Diverged
        assert_eq!(
            classify_git_error(b"fatal: Not possible to fast-forward, aborting.\n"),
            GitOpErrorKind::Diverged
        );
        assert_eq!(
            classify_git_error(b"fatal: Need to specify how to reconcile diverging branches.\n"),
            GitOpErrorKind::Diverged
        );

        // NonFastForward
        assert_eq!(
            classify_git_error(b"! [rejected] main -> main (non-fast-forward)\n"),
            GitOpErrorKind::NonFastForward
        );
        assert_eq!(
            classify_git_error(b"! [rejected] main -> main (fetch first)\n"),
            GitOpErrorKind::NonFastForward
        );
        assert_eq!(
            classify_git_error(b" ! [REJECTED] main -> main (remote rejected)\n"),
            GitOpErrorKind::NonFastForward
        );

        // AuthFailed (takes precedence over "could not read from remote repository" / "unable to access")
        assert_eq!(
            classify_git_error(
                b"fatal: Authentication failed for 'https://example.com/repo.git'\n"
            ),
            GitOpErrorKind::AuthFailed
        );
        assert_eq!(
            classify_git_error(
                b"fatal: could not read Username for 'https://example.com': terminal prompts disabled\n"
            ),
            GitOpErrorKind::AuthFailed
        );
        assert_eq!(
            classify_git_error(b"fatal: could not read Password for 'https://user@example.com'\n"),
            GitOpErrorKind::AuthFailed
        );
        assert_eq!(
            classify_git_error(
                b"git@example.com: Permission denied (publickey).\nfatal: Could not read from remote repository.\n"
            ),
            GitOpErrorKind::AuthFailed
        );
        assert_eq!(
            classify_git_error(b"error: terminal prompts disabled\n"),
            GitOpErrorKind::AuthFailed
        );

        // NetworkError
        assert_eq!(
            classify_git_error(
                b"fatal: unable to access 'https://example.com/r.git/': Could not resolve host: example.com\n"
            ),
            GitOpErrorKind::NetworkError
        );
        assert_eq!(
            classify_git_error(b"fatal: Failed to connect to example.com port 443\n"),
            GitOpErrorKind::NetworkError
        );
        assert_eq!(
            classify_git_error(b"fatal: unable to access 'https://example.com/r.git/'\n"),
            GitOpErrorKind::NetworkError
        );
        assert_eq!(
            classify_git_error(b"ssh: connect to host example.com port 22: Connection timed out\n"),
            GitOpErrorKind::NetworkError
        );
        assert_eq!(
            classify_git_error(b"fatal: Network is unreachable\n"),
            GitOpErrorKind::NetworkError
        );
        assert_eq!(
            classify_git_error(b"fatal: Could not read from remote repository.\n"),
            GitOpErrorKind::NetworkError
        );

        // StashConflict (takes precedence over BranchAlreadyExists "already exists")
        assert_eq!(
            classify_git_error(
                b"a.txt already exists, no checkout\nerror: could not restore untracked files from stash\n"
            ),
            GitOpErrorKind::StashConflict
        );
        assert_eq!(
            classify_git_error(
                b"Auto-merging src/lib.rs\nCONFLICT (content): Merge conflict in src/lib.rs\n"
            ),
            GitOpErrorKind::StashConflict
        );
        assert_eq!(
            classify_git_error(b"CONFLICT (modify/delete): src/old.rs deleted in HEAD\n"),
            GitOpErrorKind::StashConflict
        );
    }

    #[test]
    fn git_write_op_timeout_uses_remote_timeout_only_for_fetch_pull_push() {
        assert_eq!(GIT_TIMEOUT, Duration::from_secs(5));
        assert_eq!(GIT_REMOTE_TIMEOUT, Duration::from_secs(30));

        let remote_ops = [GitWriteOp::Fetch, GitWriteOp::Pull, GitWriteOp::Push];
        for op in &remote_ops {
            assert!(op.is_remote(), "{op:?} should be remote");
            assert_eq!(op.timeout(), GIT_REMOTE_TIMEOUT, "{op:?}");
        }

        let local_ops = [
            GitWriteOp::StageFile {
                repo_rel: "a.rs".to_owned(),
            },
            GitWriteOp::StageAll { scope_rel: None },
            GitWriteOp::UnstageFile {
                repo_rel: "a.rs".to_owned(),
                initial: false,
            },
            GitWriteOp::UnstageAll {
                scope_rel: None,
                initial: false,
            },
            GitWriteOp::Commit {
                message: "msg".to_owned(),
            },
            GitWriteOp::SwitchBranch {
                name: "main".to_owned(),
            },
            GitWriteOp::CreateBranch {
                name: "feat/a".to_owned(),
            },
            GitWriteOp::StashPush {
                message: Some("wip".to_owned()),
            },
            GitWriteOp::StashApply {
                stash_ref: "stash@{0}".to_owned(),
            },
            GitWriteOp::StashPop {
                stash_ref: "stash@{0}".to_owned(),
            },
            GitWriteOp::StashDrop {
                stash_ref: "stash@{0}".to_owned(),
            },
        ];
        for op in &local_ops {
            assert!(!op.is_remote(), "{op:?} should be local");
            assert_eq!(op.timeout(), GIT_TIMEOUT, "{op:?}");
        }
    }

    #[test]
    fn git_write_remote_and_stash_ops_pass_expected_timeouts_and_ops() {
        let recorded: Arc<Mutex<Vec<(GitOp, Duration)>>> = Arc::new(Mutex::new(Vec::new()));
        let rec_clone = recorded.clone();
        let runner = Arc::new(FakeGitRunner::with_handler(
            move |_cwd, op, timeout, _cancel| {
                rec_clone
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((op.clone(), timeout));
                Ok(GitOutput::ok(Vec::new()))
            },
        ));
        let (_fs, _wk, mut w) = setup();
        w.set_git_runner(runner);
        let repo = PathBuf::from(r"C:\repo");

        let cases = vec![
            (GitWriteOp::Fetch, GitOp::Fetch, GIT_REMOTE_TIMEOUT),
            (GitWriteOp::Pull, GitOp::Pull, GIT_REMOTE_TIMEOUT),
            (GitWriteOp::Push, GitOp::Push, GIT_REMOTE_TIMEOUT),
            (
                GitWriteOp::StashPush {
                    message: Some("save wip".to_owned()),
                },
                GitOp::StashPush {
                    message: Some("save wip".to_owned()),
                },
                GIT_TIMEOUT,
            ),
            (
                GitWriteOp::StashPush { message: None },
                GitOp::StashPush { message: None },
                GIT_TIMEOUT,
            ),
            (
                GitWriteOp::StashApply {
                    stash_ref: "stash@{0}".to_owned(),
                },
                GitOp::StashApply {
                    stash_ref: "stash@{0}".to_owned(),
                },
                GIT_TIMEOUT,
            ),
            (
                GitWriteOp::StashPop {
                    stash_ref: "stash@{1}".to_owned(),
                },
                GitOp::StashPop {
                    stash_ref: "stash@{1}".to_owned(),
                },
                GIT_TIMEOUT,
            ),
            (
                GitWriteOp::StashDrop {
                    stash_ref: "stash@{2}".to_owned(),
                },
                GitOp::StashDrop {
                    stash_ref: "stash@{2}".to_owned(),
                },
                GIT_TIMEOUT,
            ),
        ];

        for (i, (write_op, _, _)) in cases.iter().enumerate() {
            let req = 200 + i as u64;
            w.submit_git(Job::GitWrite {
                req,
                repo_gen: 5,
                repo_root: repo.clone(),
                op: write_op.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
            });
            match wait_one(&mut w) {
                Notify::GitWriteDone {
                    req: got_req,
                    repo_gen: 5,
                    op: got_op,
                    result: Ok(()),
                } => {
                    assert_eq!(got_req, req);
                    assert_eq!(&got_op, write_op);
                }
                other => panic!("unexpected {other:?}"),
            }
        }

        let expected: Vec<(GitOp, Duration)> = cases
            .into_iter()
            .map(|(_, git_op, timeout)| (git_op, timeout))
            .collect();
        assert_eq!(*recorded.lock().unwrap(), expected);

        // エラー分類がリモート・Stash 操作でも機能すること。
        let fake = Arc::new(FakeGitRunner::new());
        fake.set_pull_result(Ok(GitOutput {
            exit_code: 128,
            stdout: b"fatal: Not possible to fast-forward, aborting.\n".to_vec(),
            truncated: false,
        }));
        fake.set_stash_push_result(Ok(GitOutput {
            exit_code: 1,
            stdout: b"No local changes to save\n".to_vec(),
            truncated: false,
        }));
        fake.set_stash_apply_result(
            "stash@{0}",
            Ok(GitOutput {
                exit_code: 1,
                stdout: b"CONFLICT (content): Merge conflict in src/lib.rs\n".to_vec(),
                truncated: false,
            }),
        );
        w.set_git_runner(fake);

        w.submit_git(Job::GitWrite {
            req: 210,
            repo_gen: 5,
            repo_root: repo.clone(),
            op: GitWriteOp::Pull,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 210,
                result: Err(GitOpErrorKind::Diverged),
                ..
            }
        ));

        w.submit_git(Job::GitWrite {
            req: 211,
            repo_gen: 5,
            repo_root: repo.clone(),
            op: GitWriteOp::StashPush { message: None },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 211,
                result: Err(GitOpErrorKind::NothingToStash),
                ..
            }
        ));

        w.submit_git(Job::GitWrite {
            req: 212,
            repo_gen: 5,
            repo_root: repo,
            op: GitWriteOp::StashApply {
                stash_ref: "stash@{0}".to_owned(),
            },
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitWriteDone {
                req: 212,
                result: Err(GitOpErrorKind::StashConflict),
                ..
            }
        ));
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn git_list_stashes_routes_to_git_lane_parses_and_handles_errors() {
        let (_fs, waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        runner.set_list_stashes(Ok(GitOutput::ok(
            b"stash@{0}\t2026-12-18 12:34:56 +0900\tOn main: work in progress\n\
              stash@{1}\t2026-12-17 09:00:00 +0900\tWIP on feat: draft\n",
        )));

        // `Lane::Io` を渡しても `Lane::Git` へ固定ルーティングされる。
        w.submit(
            Lane::Io,
            Job::GitListStashes {
                req: 220,
                repo_gen: 3,
                repo_root: repo.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Io));
        assert!(!w.is_started(Lane::Scan));

        match wait_one(&mut w) {
            Notify::GitStashes {
                req: 220,
                repo_gen: 3,
                result: Ok(stashes),
            } => {
                assert_eq!(
                    stashes,
                    vec![
                        StashEntry {
                            reference: "stash@{0}".to_owned(),
                            date: "2026-12-18 12:34".to_owned(),
                            message: "On main: work in progress".to_owned(),
                        },
                        StashEntry {
                            reference: "stash@{1}".to_owned(),
                            date: "2026-12-17 09:00".to_owned(),
                            message: "WIP on feat: draft".to_owned(),
                        },
                    ]
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        assert_eq!(runner.calls(), vec![(repo.clone(), GitOp::ListStashes)]);

        // TimedOut
        runner.set_list_stashes(Err(GitError::TimedOut));
        w.submit_git(Job::GitListStashes {
            req: 221,
            repo_gen: 3,
            repo_root: repo.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStashes {
                req: 221,
                result: Err(GitOpErrorKind::TimedOut),
                ..
            }
        ));

        // 開始前キャンセルは runner を呼ばず Cancelled。
        runner.clear_calls();
        w.submit_git(Job::GitListStashes {
            req: 222,
            repo_gen: 3,
            repo_root: repo.clone(),
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStashes {
                req: 222,
                result: Err(GitOpErrorKind::Cancelled),
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);

        // パニック時は Err(GitOpErrorKind::Other)。
        w.set_git_runner(Arc::new(PanickyGitRunner));
        w.submit_git(Job::GitListStashes {
            req: 223,
            repo_gen: 3,
            repo_root: repo,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitStashes {
                req: 223,
                result: Err(GitOpErrorKind::Other),
                ..
            }
        ));
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn git_file_history_routes_to_git_lane_parses_truncated_and_handles_errors() {
        let (_fs, waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        let src = PathBuf::from(r"C:\repo\src\lib.rs");
        let oid_str = "0123456789abcdef0123456789abcdef01234567";
        let expected_oid = CommitOid::parse(oid_str).expect("valid oid");

        runner.set_file_log(
            "src/lib.rs",
            Ok(GitOutput {
                exit_code: 0,
                stdout: format!("{oid_str}\t0123456\t2026-12-18\tAlice\tfeat: add history\n")
                    .into_bytes(),
                truncated: true,
            }),
        );

        w.submit(
            Lane::Scan,
            Job::GitFileHistory {
                req: 230,
                repo_gen: 4,
                repo_root: repo.clone(),
                repo_rel: "src/lib.rs".to_owned(),
                source_path: src.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Scan));

        match wait_one(&mut w) {
            Notify::GitFileHistory {
                req: 230,
                repo_gen: 4,
                source_path,
                repo_rel,
                result: Ok((entries, truncated)),
            } => {
                assert_eq!(source_path, src);
                assert_eq!(repo_rel, "src/lib.rs");
                assert!(truncated);
                assert_eq!(
                    entries,
                    vec![FileLogEntry {
                        oid: expected_oid,
                        short_oid: "0123456".to_owned(),
                        date: "2026-12-18".to_owned(),
                        author: "Alice".to_owned(),
                        subject: "feat: add history".to_owned(),
                    }]
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        assert_eq!(
            runner.calls(),
            vec![(
                repo.clone(),
                GitOp::FileLog {
                    repo_rel: "src/lib.rs".to_owned()
                }
            )]
        );

        // 非 0 終了コード
        runner.set_file_log(
            "src/lib.rs",
            Ok(GitOutput {
                exit_code: 128,
                stdout: Vec::new(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitFileHistory {
            req: 231,
            repo_gen: 4,
            repo_root: repo.clone(),
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitFileHistory {
                req: 231,
                result: Err(GitError::Failed(128)),
                ..
            }
        ));

        // 開始前キャンセル
        runner.clear_calls();
        w.submit_git(Job::GitFileHistory {
            req: 232,
            repo_gen: 4,
            repo_root: repo.clone(),
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src.clone(),
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitFileHistory {
                req: 232,
                result: Err(GitError::Cancelled),
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);

        // パニック時は Err(GitError::Failed(1))
        w.set_git_runner(Arc::new(PanickyGitRunner));
        w.submit_git(Job::GitFileHistory {
            req: 233,
            repo_gen: 4,
            repo_root: repo,
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitFileHistory {
                req: 233,
                result: Err(GitError::Failed(1)),
                ..
            }
        ));
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn git_blame_routes_to_git_lane_parses_preserves_target_line_and_handles_errors() {
        let (_fs, waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        let src = PathBuf::from(r"C:\repo\src\main.rs");
        let oid_str = "fedcba9876543210fedcba9876543210fedcba98";
        let expected_oid = CommitOid::parse(oid_str).expect("valid oid");

        let porcelain = format!(
            "{oid_str} 1 1 1\n\
             author Bob\n\
             author-time 1700000000\n\
             author-tz +0000\n\
             filename src/main.rs\n\
             \tfn main() {{}}\n"
        );
        runner.set_blame(
            "src/main.rs",
            Ok(GitOutput {
                exit_code: 0,
                stdout: porcelain.into_bytes(),
                truncated: false,
            }),
        );

        w.submit(
            Lane::Io,
            Job::GitBlame {
                req: 240,
                repo_gen: 6,
                repo_root: repo.clone(),
                repo_rel: "src/main.rs".to_owned(),
                source_path: src.clone(),
                target_line: 42,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Io));

        match wait_one(&mut w) {
            Notify::GitBlame {
                req: 240,
                repo_gen: 6,
                source_path,
                repo_rel,
                target_line: 42,
                result: Ok((lines, truncated)),
            } => {
                assert_eq!(source_path, src);
                assert_eq!(repo_rel, "src/main.rs");
                assert!(!truncated);
                assert_eq!(lines.len(), 1);
                assert_eq!(lines[0].oid, expected_oid);
                assert_eq!(lines[0].author, "Bob");
                assert_eq!(lines[0].date, "2023-11-14");
                assert_eq!(lines[0].content, "fn main() {}");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        assert_eq!(
            runner.calls(),
            vec![(
                repo.clone(),
                GitOp::Blame {
                    repo_rel: "src/main.rs".to_owned()
                }
            )]
        );

        // エラー・キャンセル・パニック
        runner.set_blame("src/main.rs", Err(GitError::TimedOut));
        w.submit_git(Job::GitBlame {
            req: 241,
            repo_gen: 6,
            repo_root: repo.clone(),
            repo_rel: "src/main.rs".to_owned(),
            source_path: src.clone(),
            target_line: 5,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitBlame {
                req: 241,
                target_line: 5,
                result: Err(GitError::TimedOut),
                ..
            }
        ));

        runner.clear_calls();
        w.submit_git(Job::GitBlame {
            req: 242,
            repo_gen: 6,
            repo_root: repo.clone(),
            repo_rel: "src/main.rs".to_owned(),
            source_path: src.clone(),
            target_line: 5,
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitBlame {
                req: 242,
                result: Err(GitError::Cancelled),
                ..
            }
        ));
        assert_eq!(runner.call_count(), 0);

        w.set_git_runner(Arc::new(PanickyGitRunner));
        w.submit_git(Job::GitBlame {
            req: 243,
            repo_gen: 6,
            repo_root: repo,
            repo_rel: "src/main.rs".to_owned(),
            source_path: src,
            target_line: 9,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitBlame {
                req: 243,
                target_line: 9,
                result: Err(GitError::Failed(1)),
                ..
            }
        ));
        assert!(w.cancels.is_empty());
    }

    #[test]
    fn git_show_commit_diff_reuses_git_diff_unified_notify_with_commit_scope() {
        let (_fs, waker, runner, mut w) = setup_git();
        let repo = PathBuf::from(r"C:\repo");
        let src = PathBuf::from(r"C:\repo\src\lib.rs");
        let oid_str = "abcdef0123456789abcdef0123456789abcdef01";
        let oid = CommitOid::parse(oid_str).expect("valid oid");

        runner.set_commit_diff(
            oid_str,
            "src/lib.rs",
            Ok(GitOutput::ok(
                b"commit abcdef0123456789abcdef0123456789abcdef01\n\
                  diff --git a/src/lib.rs b/src/lib.rs\n\
                  @@ -1 +1 @@\n\
                  -old\n\
                  +commit_new\n",
            )),
        );

        w.submit(
            Lane::Scan,
            Job::GitShowCommitDiff {
                req: 250,
                repo_gen: 7,
                repo_root: repo.clone(),
                repo_rel: "src/lib.rs".to_owned(),
                source_path: src.clone(),
                oid,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(w.is_started(Lane::Git));
        assert!(!w.is_started(Lane::Scan));

        match wait_one(&mut w) {
            Notify::GitDiffUnified {
                req: 250,
                repo_gen: 7,
                source_path,
                repo_rel,
                scope,
                warn_unsaved: false,
                result: Ok(UnifiedDiff::Text { text, .. }),
            } => {
                assert_eq!(source_path, src);
                assert_eq!(repo_rel, "src/lib.rs");
                assert_eq!(scope, DiffScope::Commit(oid));
                assert!(text.contains("+commit_new"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(waker.wake_count() >= 1);
        assert_eq!(
            runner.calls(),
            vec![(
                repo.clone(),
                GitOp::ShowCommitDiff {
                    oid: oid_str.to_owned(),
                    repo_rel: "src/lib.rs".to_owned(),
                }
            )]
        );

        // 非 0 終了コード
        runner.set_commit_diff(
            oid_str,
            "src/lib.rs",
            Ok(GitOutput {
                exit_code: 128,
                stdout: Vec::new(),
                truncated: false,
            }),
        );
        w.submit_git(Job::GitShowCommitDiff {
            req: 251,
            repo_gen: 7,
            repo_root: repo.clone(),
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src.clone(),
            oid,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 251,
                scope,
                warn_unsaved: false,
                result: Err(GitError::Failed(128)),
                ..
            } if scope == DiffScope::Commit(oid)
        ));

        // 開始前キャンセル
        runner.clear_calls();
        w.submit_git(Job::GitShowCommitDiff {
            req: 252,
            repo_gen: 7,
            repo_root: repo.clone(),
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src.clone(),
            oid,
            cancel: Arc::new(AtomicBool::new(true)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 252,
                scope,
                result: Err(GitError::Cancelled),
                ..
            } if scope == DiffScope::Commit(oid)
        ));
        assert_eq!(runner.call_count(), 0);

        // パニック時は Err(GitError::Failed(1))
        w.set_git_runner(Arc::new(PanickyGitRunner));
        w.submit_git(Job::GitShowCommitDiff {
            req: 253,
            repo_gen: 7,
            repo_root: repo,
            repo_rel: "src/lib.rs".to_owned(),
            source_path: src,
            oid,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert!(matches!(
            wait_one(&mut w),
            Notify::GitDiffUnified {
                req: 253,
                scope,
                warn_unsaved: false,
                result: Err(GitError::Failed(1)),
                ..
            } if scope == DiffScope::Commit(oid)
        ));
        assert!(w.cancels.is_empty());
    }
}
