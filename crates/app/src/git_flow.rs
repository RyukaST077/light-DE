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
    ConflictBlock, DiffHunk, DiffLineKind, FileStatus, HunkKind, RepoOperation, RepoStatus,
    UnifiedDiff, conflict_at_line, format_status_bar, jump_conflict as core_jump_conflict,
    jump_target, line_might_be_conflict_marker, scan_conflicts, shift_hunks,
};
use ulide_core::tabs::{DiffTabData, Tab, TabId};
use ulide_platform::fs::Paths;
use ulide_platform::git::GitError;
use ulide_platform::ui::{GitProbe, TimerId};
use ulide_ui::StatusGit;
use ulide_ui::messages::{
    I401_TEXT, I403_TEXT, I404_TEXT, I405_TEXT, I407_TEXT, I410_TEXT, I412_TEXT, I413_TEXT,
    NOTICE_I401, NOTICE_I403, NOTICE_I404, NOTICE_I405, NOTICE_I407, NOTICE_I410, NOTICE_I412,
    NOTICE_I413,
};

use crate::workers::{GitStatusOutcome, Job};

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

/// `Notify::GitDiffUnified` を適用した結果（単位 #22）。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UnifiedOutcome {
    /// 仮想差分タブを開く（または同一元ファイルの既存差分タブを更新する）。
    OpenDiff {
        source_path: PathBuf,
        repo_rel: String,
        text: String,
        line_kinds: Vec<DiffLineKind>,
        hunk_lines: Vec<usize>,
        truncated: bool,
        warn_unsaved: bool,
    },
    /// 差分タブを開かずステータスバーへ 5 秒情報通知を出す `(notice_id, text)`。
    Notice(&'static str, &'static str),
}

/// 変更破棄確認ダイアログ（C-011）へ渡す対象情報（単位 #22）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiscardTarget {
    pub(crate) tab_id: TabId,
    pub(crate) path: PathBuf,
    pub(crate) repo_rel: String,
    pub(crate) file_name: String,
    pub(crate) dirty: bool,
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
            cancel: Arc::new(AtomicBool::new(false)),
            debounce_armed: false,
            pending_dot_git: false,
            tab_hunks: Vec::new(),
            conflicts_by_tab: Vec::new(),
            refreshes: 0,
            diff_runs: 0,
            runner_calls: 0,
            discard_completed_count: 0,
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
    #[cfg(test)]
    pub(crate) fn availability(&self) -> GitAvailability {
        self.last_state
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

    /// `git.status` 無効化時に全進行中ジョブをキャンセルし、キャッシュを解放して `Disabled` へ遷移する。
    #[cfg(test)]
    pub(crate) fn on_disabled(&mut self) {
        self.cancel_all();
        self.last_state = GitAvailability::Disabled;
    }

    fn cancel_unit22_ops(&mut self) {
        if let Some(u) = self.in_flight_unified.take() {
            u.cancel.store(true, Ordering::Relaxed);
        }
        self.pending_discard = None;
        if let Some(d) = self.in_flight_discard.take() {
            d.cancel.store(true, Ordering::Relaxed);
        }
    }

    // ---- ユニファイド差分表示（T010 / 単位 #22）----------------------------------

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

        // 仮想差分タブ上で再実行された場合は元ファイルの最新差分を再取得する（ASSUMPTION A-001）。
        if let Some(diff) = &tab.diff_view {
            if st.branch.initial || diff.repo_rel.is_empty() {
                return UnifiedPlan::Notice(NOTICE_I413, I413_TEXT);
            }
            let repo_root = st.repo_root.clone();
            let source_path = diff.source_path.clone();
            let repo_rel = diff.repo_rel.clone();
            return self.dispatch_unified_diff(repo_root, repo_rel, source_path, false);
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
                self.dispatch_unified_diff(repo_root, repo_rel, source_path, warn_unsaved)
            }
        }
    }

    fn dispatch_unified_diff(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        source_path: PathBuf,
        warn_unsaved: bool,
    ) -> UnifiedPlan {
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
        UnifiedPlan::Dispatch(Job::GitDiffUnified {
            req,
            repo_gen: self.repo_gen,
            repo_root,
            repo_rel,
            source_path,
            warn_unsaved,
            cancel,
        })
    }

    /// `Notify::GitDiffUnified` の世代・要求 ID を照合して結果へ変換する。
    pub(crate) fn on_unified_diff_done(
        &mut self,
        req: u64,
        repo_gen: u64,
        source_path: PathBuf,
        repo_rel: String,
        warn_unsaved: bool,
        result: Result<UnifiedDiff, GitError>,
    ) -> Option<UnifiedOutcome> {
        if repo_gen != self.repo_gen {
            return None;
        }
        let matches = self
            .in_flight_unified
            .as_ref()
            .is_some_and(|u| u.req_id == req && u.repo_gen == repo_gen);
        if !matches {
            return None;
        }
        self.in_flight_unified = None;

        match result {
            Ok(UnifiedDiff::Empty) => Some(UnifiedOutcome::Notice(NOTICE_I405, I405_TEXT)),
            Ok(UnifiedDiff::Binary) => Some(UnifiedOutcome::Notice(NOTICE_I407, I407_TEXT)),
            Ok(UnifiedDiff::Text {
                text,
                line_kinds,
                hunk_lines,
                truncated,
            }) => Some(UnifiedOutcome::OpenDiff {
                source_path,
                repo_rel,
                text,
                line_kinds,
                hunk_lines,
                truncated,
                warn_unsaved,
            }),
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
        if self.in_flight_discard.is_some() {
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
        if self.in_flight_discard.is_some() {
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

        let (active_is_diff, diff_hunk_count, diff_truncated) = match diff_view {
            Some(d) => (true, d.hunk_lines.len(), d.truncated),
            None => (false, 0, false),
        };
        let active_conflict_count = if enabled {
            active_tab.map_or(0, |t| self.conflicts_for_tab(t).len())
        } else {
            0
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
        Tab::from_diff(
            TabId(id),
            PathBuf::from(source),
            repo_rel.to_string(),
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

        // 通常 Modified（未保存なし）→ Dispatch(warn_unsaved = false)
        let UnifiedPlan::Dispatch(Job::GitDiffUnified {
            req: req1,
            repo_gen: gen1,
            repo_root,
            repo_rel,
            source_path,
            warn_unsaved,
            cancel: cancel1,
        }) = flow.plan_unified_diff(true, &mod_tab, &paths)
        else {
            panic!("expected Dispatch for modified file");
        };
        assert_eq!(repo_root, PathBuf::from(r"C:\work\repo"));
        assert_eq!(repo_rel, "src/main.rs");
        assert_eq!(source_path, PathBuf::from(r"C:\work\repo\src\main.rs"));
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

        // 仮想差分タブ上で再実行 → source_path / repo_rel を使って warn_unsaved = false で最新化
        let diff_tab = make_diff_tab(5, r"C:\work\repo\src\main.rs", "src/main.rs", false);
        assert!(matches!(
            flow.plan_unified_diff(true, &diff_tab, &paths),
            UnifiedPlan::Dispatch(Job::GitDiffUnified {
                ref repo_rel,
                ref source_path,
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
            cancel: discard_cancel,
        }) = flow.confirm_discard()
        else {
            panic!("expected Job::GitDiscard");
        };
        assert_eq!(tab_id, 10);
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
}
