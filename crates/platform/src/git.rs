//! Git 実行の抽象（単位 #21、contracts/git-platform.md §1）。std のみ。

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// 許可された Git 操作のみ（任意コマンド実行の口を作らない：FR-003、ASM-031、単位 #22・#23・#24）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOp {
    /// `rev-parse --show-toplevel --git-dir --show-prefix`
    RevParse,
    /// `status --porcelain=v2 --branch --ignored=matching -unormal -z`
    Status,
    /// `diff --no-color --no-ext-diff --no-textconv --unified=0 HEAD -- <repo_rel>`
    DiffHead { repo_rel: String },
    /// `diff --no-ext-diff --no-color --unified=3 HEAD -- <repo_rel>`（単位 #22）
    DiffUnifiedHead { repo_rel: String },
    /// `checkout HEAD -- <repo_rel>`（確認付き変更破棄：単位 #22）
    DiscardFile { repo_rel: String },
    /// `checkout -- <repo_rel>`（パネル「変更」セクションからの作業ツリー変更破棄・ステージ済み保持：単位 #23 A-001）
    DiscardWorktree { repo_rel: String },
    /// `diff --no-ext-diff --no-color --unified=3 --cached -- <repo_rel>`（単位 #23）
    DiffUnifiedStaged { repo_rel: String },
    /// `diff --no-ext-diff --no-color --unified=3 -- <repo_rel>`（単位 #23）
    DiffUnifiedUnstaged { repo_rel: String },
    /// `add -- <repo_rel>`（単位 #23）
    StageFile { repo_rel: String },
    /// `add -A [-- <scope_rel>]`（単位 #23）
    StageAll { scope_rel: Option<String> },
    /// `reset HEAD -- <repo_rel>` または初期コミット前 `rm --cached -- <repo_rel>`（単位 #23）
    UnstageFile { repo_rel: String, initial: bool },
    /// `reset HEAD [-- <scope_rel>]` または初期コミット前 `rm --cached -r -- <scope_rel or ".">`（単位 #23）
    UnstageAll {
        scope_rel: Option<String>,
        initial: bool,
    },
    /// `commit --no-edit -m <message>`（単位 #23）
    Commit { message: String },
    /// `for-each-ref --format=%(HEAD)%09%(refname:short) refs/heads`（単位 #23）
    ListBranches,
    /// `checkout <name>`（単位 #23）
    SwitchBranch { name: String },
    /// `checkout -b <name>`（単位 #23）
    CreateBranch { name: String },
    /// `fetch`（単位 #24）
    Fetch,
    /// `pull --ff-only`（単位 #24）
    Pull,
    /// `push`（単位 #24）
    Push,
    /// `stash list --format=%gd%x09%ci%x09%gs`（単位 #24）
    ListStashes,
    /// `stash push [-m <message>]`（単位 #24）
    StashPush { message: Option<String> },
    /// `stash apply <stash_ref>`（単位 #24）
    StashApply { stash_ref: String },
    /// `stash pop <stash_ref>`（単位 #24）
    StashPop { stash_ref: String },
    /// `stash drop <stash_ref>`（単位 #24）
    StashDrop { stash_ref: String },
    /// `log --follow --max-count=100 --date=short --format=%H%x09%h%x09%ad%x09%an%x09%s -- <repo_rel>`（単位 #24）
    FileLog { repo_rel: String },
    /// `blame --porcelain -- <repo_rel>`（単位 #24）
    Blame { repo_rel: String },
    /// `show --no-ext-diff --no-color --unified=3 --format=medium <oid> -- <repo_rel>`（単位 #24）
    ShowCommitDiff { oid: String, repo_rel: String },
}

/// Git コマンドの標準出力結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitOutput {
    pub exit_code: u32,
    pub stdout: Vec<u8>,
    pub truncated: bool,
}

impl GitOutput {
    /// 終了コード 0・切り詰めなしの正常出力を作る。
    pub fn ok(stdout: impl Into<Vec<u8>>) -> Self {
        Self {
            exit_code: 0,
            stdout: stdout.into(),
            truncated: false,
        }
    }
}

/// Git 実行時のエラー。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitError {
    /// `git.exe` が PATH に見つからない
    NotInstalled,
    /// タイムアウト超過で中断
    TimedOut,
    /// キャンセルフラグにより中断
    Cancelled,
    /// 起動・パイプ I/O 失敗
    Failed(u32),
}

/// 許可された Git 操作を実行する入口。
pub trait GitRunner: Send + Sync {
    fn run(
        &self,
        cwd: &Path,
        op: &GitOp,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<GitOutput, GitError>;
}

/// 常に `Err(GitError::NotInstalled)` を返す軽量な `GitRunner`（Git を使わないテストの既定用）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NoGitRunner;

impl GitRunner for NoGitRunner {
    fn run(
        &self,
        _cwd: &Path,
        _op: &GitOp,
        _timeout: Duration,
        _cancel: &AtomicBool,
    ) -> Result<GitOutput, GitError> {
        Err(GitError::NotInstalled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_git_runner_returns_not_installed_and_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NoGitRunner>();
        let runner: &dyn GitRunner = &NoGitRunner;
        let cancel = AtomicBool::new(false);
        let err = runner
            .run(
                Path::new("."),
                &GitOp::RevParse,
                Duration::from_secs(5),
                &cancel,
            )
            .unwrap_err();
        assert_eq!(err, GitError::NotInstalled);
    }

    #[test]
    fn git_output_ok_sets_zero_exit_and_not_truncated() {
        let out = GitOutput::ok(b"main\n".to_vec());
        assert_eq!(
            out,
            GitOutput {
                exit_code: 0,
                stdout: b"main\n".to_vec(),
                truncated: false,
            }
        );
    }
}
