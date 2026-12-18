//! 許可された Git 操作の Win32 実装（単位 #21・#22・#23・#24、contracts/git-platform.md §2、ASM-031・BRL-017）。
//!
//! 許可された `GitOp` のみを、カレントディレクトリを参照しない `PATH` 探索で見つけた `git.exe` の絶対パスで
//! 非表示起動する。`PROC_THREAD_ATTRIBUTE_HANDLE_LIST` で継承ハンドルを `NUL` と stdout パイプ書き込み端だけに
//! 厳格限定し、専用 Job Object（`KILL_ON_JOB_CLOSE`）へ割り当ててから再開することで、タイムアウト・キャンセル・
//! 異常終了時の子孫プロセス残存 0 を保証する。

use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ulide_platform::git::{GitError, GitOp, GitOutput, GitRunner};
use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_INVALID_PARAMETER, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation, TRUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows_core::{PCWSTR, PWSTR, w};

use crate::error::win32_code;
use crate::job::Job;

const READER_STACK: usize = 64 * 1024;
const READ_CHUNK: usize = 16 * 1024;
const CAP_REV_PARSE: usize = 64 * 1024;
const CAP_BRANCHES: usize = 256 * 1024;
const CAP_STATUS: usize = 8 * 1024 * 1024;
const CAP_DIFF_HEAD: usize = 4 * 1024 * 1024;
const WAIT_SLICE: Duration = Duration::from_millis(50);

/// すべての Git 実行の先頭へ必ず付与する読み取り専用・安全オーバーライド引数（GP02、FR-003）。
const SAFE_PREFIX_ARGS: &str = "--no-optional-locks -c core.fsmonitor=false -c core.pager=cat -c diff.external= -c core.quotePath=false";

/// `GitRunner` の Win32 実装。状態を持たず、アイドル時のスレッド・タイマーは 0。
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32GitRunner;

impl Win32GitRunner {
    pub fn new() -> Self {
        Self
    }
}

impl GitRunner for Win32GitRunner {
    fn run(
        &self,
        cwd: &Path,
        op: &GitOp,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<GitOutput, GitError> {
        run_op_with_env(cwd, op, std::env::vars_os(), timeout, cancel)
    }
}

fn run_op_with_env<I>(
    cwd: &Path,
    op: &GitOp,
    vars: I,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<GitOutput, GitError>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    validate_op(op)?;
    let git_exe = resolve_git_exe().ok_or(GitError::NotInstalled)?;
    let mut app_wide = encode_wide_no_nul(git_exe.as_os_str())?;
    app_wide.push(0);
    let mut cwd_wide = encode_wide_no_nul(cwd.as_os_str())?;
    cwd_wide.push(0);
    let mut cmdline = build_command_line(&git_exe, op)?;
    let env_block = build_env_block(vars);
    run_process(
        &app_wide,
        &mut cmdline,
        &cwd_wide,
        &env_block,
        output_cap(op),
        merge_stderr(op),
        timeout,
        cancel,
    )
}

fn output_cap(op: &GitOp) -> usize {
    match op {
        GitOp::RevParse
        | GitOp::DiscardFile { .. }
        | GitOp::DiscardWorktree { .. }
        | GitOp::StageFile { .. }
        | GitOp::StageAll { .. }
        | GitOp::UnstageFile { .. }
        | GitOp::UnstageAll { .. }
        | GitOp::Commit { .. }
        | GitOp::SwitchBranch { .. }
        | GitOp::CreateBranch { .. }
        | GitOp::Fetch
        | GitOp::Pull
        | GitOp::Push
        | GitOp::StashPush { .. }
        | GitOp::StashApply { .. }
        | GitOp::StashPop { .. }
        | GitOp::StashDrop { .. } => CAP_REV_PARSE,
        GitOp::ListBranches | GitOp::ListStashes | GitOp::FileLog { .. } => CAP_BRANCHES,
        GitOp::Status => CAP_STATUS,
        GitOp::DiffHead { .. }
        | GitOp::DiffUnifiedHead { .. }
        | GitOp::DiffUnifiedStaged { .. }
        | GitOp::DiffUnifiedUnstaged { .. }
        | GitOp::Blame { .. }
        | GitOp::ShowCommitDiff { .. } => CAP_DIFF_HEAD,
    }
}

/// 書き込み・ブランチ・リモート・スタッシュ更新操作のみ stderr を既存の stdout パイプへ合流させる（GP14）。
/// 読み取り専用の構造化出力操作は `NUL` へ捨て、パース対象を汚さない。
fn merge_stderr(op: &GitOp) -> bool {
    match op {
        GitOp::RevParse
        | GitOp::Status
        | GitOp::DiffHead { .. }
        | GitOp::DiffUnifiedHead { .. }
        | GitOp::DiffUnifiedStaged { .. }
        | GitOp::DiffUnifiedUnstaged { .. }
        | GitOp::ListBranches
        | GitOp::ListStashes
        | GitOp::FileLog { .. }
        | GitOp::Blame { .. }
        | GitOp::ShowCommitDiff { .. } => false,
        GitOp::DiscardFile { .. }
        | GitOp::DiscardWorktree { .. }
        | GitOp::StageFile { .. }
        | GitOp::StageAll { .. }
        | GitOp::UnstageFile { .. }
        | GitOp::UnstageAll { .. }
        | GitOp::Commit { .. }
        | GitOp::SwitchBranch { .. }
        | GitOp::CreateBranch { .. }
        | GitOp::Fetch
        | GitOp::Pull
        | GitOp::Push
        | GitOp::StashPush { .. }
        | GitOp::StashApply { .. }
        | GitOp::StashPop { .. }
        | GitOp::StashDrop { .. } => true,
    }
}

/// リポジトリ相対パスの安全検証（GP08・GP12、contracts/git-platform.md §2）。
/// 空文字・NUL・先頭 `/` または `\`・`:`・`..` 要素を拒否する。
fn validate_repo_rel(repo_rel: &str) -> bool {
    if repo_rel.is_empty()
        || repo_rel.contains('\0')
        || repo_rel.starts_with('/')
        || repo_rel.starts_with('\\')
        || repo_rel.contains(':')
    {
        return false;
    }
    !repo_rel.split(['/', '\\']).any(|comp| comp == "..")
}

/// ブランチ名の厳格検証（`git check-ref-format --branch` 準拠 + 先頭 `-` 拒否、GP11）。
fn validate_branch_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name == "@"
        || name.starts_with('-')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.starts_with('.')
        || name.ends_with('.')
        || name.contains("..")
        || name.contains("@{")
        || name.contains("//")
    {
        return false;
    }
    if name.chars().any(|c| {
        c < '\x20'
            || c == '\x7f'
            || c.is_whitespace()
            || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return false;
    }
    name.split('/')
        .all(|comp| !comp.is_empty() && !comp.starts_with('.') && !comp.ends_with(".lock"))
}

/// コミットメッセージの厳格検証（GP10）。NUL・改行・空/空白のみ・500 文字超を拒否する。
fn validate_commit_message(msg: &str) -> bool {
    if msg.contains(['\0', '\r', '\n']) {
        return false;
    }
    let trimmed = msg.trim();
    !trimmed.is_empty() && trimmed.chars().count() <= 500
}

/// スタッシュ参照の厳格検証（GP17）。`stash@{<1..=6 ASCII digits>}` のみを許可する。
fn validate_stash_ref(s: &str) -> bool {
    let Some(inner) = s.strip_prefix("stash@{").and_then(|r| r.strip_suffix('}')) else {
        return false;
    };
    (1..=6).contains(&inner.len()) && inner.bytes().all(|b| b.is_ascii_digit())
}

/// スタッシュメッセージの厳格検証（GP18）。NUL・改行・500 文字超を拒否する（空文字は許可し `-m` を省略）。
fn validate_stash_message(msg: &str) -> bool {
    !msg.contains(['\0', '\r', '\n']) && msg.trim().chars().count() <= 500
}

/// コミット OID の厳格検証（GP19）。7〜40 桁の ASCII 16 進数かつ全 0 でないことのみ許可する。
fn validate_commit_oid(oid: &str) -> bool {
    (7..=40).contains(&oid.len())
        && oid.bytes().all(|b| b.is_ascii_hexdigit())
        && oid.bytes().any(|b| b != b'0')
}

fn validate_op(op: &GitOp) -> Result<(), GitError> {
    let ok = match op {
        GitOp::RevParse
        | GitOp::Status
        | GitOp::ListBranches
        | GitOp::Fetch
        | GitOp::Pull
        | GitOp::Push
        | GitOp::ListStashes => true,
        GitOp::DiffHead { repo_rel }
        | GitOp::DiffUnifiedHead { repo_rel }
        | GitOp::DiffUnifiedStaged { repo_rel }
        | GitOp::DiffUnifiedUnstaged { repo_rel }
        | GitOp::DiscardFile { repo_rel }
        | GitOp::DiscardWorktree { repo_rel }
        | GitOp::StageFile { repo_rel }
        | GitOp::UnstageFile { repo_rel, .. }
        | GitOp::FileLog { repo_rel }
        | GitOp::Blame { repo_rel } => validate_repo_rel(repo_rel),
        GitOp::StageAll { scope_rel } | GitOp::UnstageAll { scope_rel, .. } => {
            scope_rel.as_deref().is_none_or(validate_repo_rel)
        }
        GitOp::Commit { message } => validate_commit_message(message),
        GitOp::SwitchBranch { name } | GitOp::CreateBranch { name } => validate_branch_name(name),
        GitOp::StashPush { message } => message.as_deref().is_none_or(validate_stash_message),
        GitOp::StashApply { stash_ref }
        | GitOp::StashPop { stash_ref }
        | GitOp::StashDrop { stash_ref } => validate_stash_ref(stash_ref),
        GitOp::ShowCommitDiff { oid, repo_rel } => {
            validate_commit_oid(oid) && validate_repo_rel(repo_rel)
        }
    };
    if ok {
        Ok(())
    } else {
        Err(GitError::Failed(ERROR_INVALID_PARAMETER.0))
    }
}

fn handle_of(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}

fn owned(h: HANDLE) -> OwnedHandle {
    // SAFETY: 呼び出し側は、いま作られた一意のハンドルだけを渡す。
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}

fn win32_err(e: windows_core::Error) -> GitError {
    GitError::Failed(win32_code(e.code().0 as u32))
}

/// ジョブを終了して閉じ、リーダースレッドの終了を待つ（失敗・タイムアウト・キャンセル共通の後始末）。
fn reap(job: Job, reader: thread::JoinHandle<ReadResult>) {
    job.terminate(1);
    drop(job);
    let _ = reader.join();
}

fn last_win32_code() -> u32 {
    // SAFETY: 引数なしでスレッドのエラー値を読むだけ。
    win32_code(unsafe { GetLastError().0 })
}

// ---------------------------------------------------------------------------
// GP01: 安全な git.exe 探索

/// `PATH` の絶対パス要素だけを走査して `git.exe` を探す（カレントディレクトリ・相対パスは除外）。
fn resolve_git_exe_in_path_with<F: Fn(&Path) -> bool>(
    path_var: &OsStr,
    is_file: F,
) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join("git.exe");
        if is_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn resolve_git_exe_in_path(path_var: &OsStr) -> Option<PathBuf> {
    resolve_git_exe_in_path_with(path_var, |p| p.is_file())
}

fn resolve_git_exe() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    resolve_git_exe_in_path(&path_var)
}

// ---------------------------------------------------------------------------
// GP02: 安全な固定引数・エスケープ・環境変数ブロック

fn encode_wide_no_nul(s: &OsStr) -> Result<Vec<u16>, GitError> {
    let mut wide = Vec::with_capacity(s.len());
    for unit in s.encode_wide() {
        if unit == 0 {
            return Err(GitError::Failed(ERROR_INVALID_PARAMETER.0));
        }
        wide.push(unit);
    }
    Ok(wide)
}

/// Windows のコマンドライン引用規則（MSVCRT / `CommandLineToArgvW`）に従って引数を `"..."` で囲む。
fn push_quoted_wide(out: &mut Vec<u16>, arg: &[u16]) {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    out.push(QUOTE);
    let mut backslashes = 0usize;
    for &unit in arg {
        if unit == BACKSLASH {
            backslashes += 1;
        } else if unit == QUOTE {
            out.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2 + 1));
            out.push(QUOTE);
            backslashes = 0;
        } else {
            if backslashes > 0 {
                out.extend(std::iter::repeat_n(BACKSLASH, backslashes));
                backslashes = 0;
            }
            out.push(unit);
        }
    }
    if backslashes > 0 {
        out.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2));
    }
    out.push(QUOTE);
}

#[inline(never)]
fn push_utf16(out: &mut Vec<u16>, s: &str) {
    out.extend(s.encode_utf16());
}

#[inline(never)]
fn push_quoted_str(out: &mut Vec<u16>, s: &str) {
    let wide: Vec<u16> = s.encode_utf16().collect();
    push_quoted_wide(out, &wide);
}

/// `git_exe` と固定の安全引数・`GitOp` から NUL 終端 UTF-16 コマンドラインを組み立てる（GP02・GP09〜GP11・GP15〜GP19）。
#[inline(never)]
fn build_command_line(git_exe: &Path, op: &GitOp) -> Result<Vec<u16>, GitError> {
    validate_op(op)?;
    let exe_wide = encode_wide_no_nul(git_exe.as_os_str())?;
    let mut cmd = Vec::with_capacity(exe_wide.len() + SAFE_PREFIX_ARGS.len() + 96);
    push_quoted_wide(&mut cmd, &exe_wide);
    cmd.push(b' ' as u16);
    push_utf16(&mut cmd, SAFE_PREFIX_ARGS);
    cmd.push(b' ' as u16);
    // リポジトリ内・設定由来の任意フック実行を封じ込めるため、書き込み系は予約デバイス名 `NUL` を core.hooksPath に指定（GP07）。
    let (prefix, arg, tail): (&str, Option<&str>, Option<(&str, &str)>) = match op {
        GitOp::RevParse => (
            "rev-parse --show-toplevel --git-dir --show-prefix",
            None,
            None,
        ),
        GitOp::Status => (
            "status --porcelain=v2 --branch --ignored=matching -unormal -z",
            None,
            None,
        ),
        GitOp::DiffHead { repo_rel } => (
            "diff --no-color --no-ext-diff --no-textconv --unified=0 HEAD -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::DiffUnifiedHead { repo_rel } => (
            "diff --no-ext-diff --no-color --unified=3 HEAD -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::DiffUnifiedStaged { repo_rel } => (
            "diff --no-ext-diff --no-color --unified=3 --cached -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::DiffUnifiedUnstaged { repo_rel } => (
            "diff --no-ext-diff --no-color --unified=3 -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::DiscardFile { repo_rel } => (
            "-c core.hooksPath=NUL checkout HEAD -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::DiscardWorktree { repo_rel } => (
            "-c core.hooksPath=NUL checkout -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::StageFile { repo_rel } => (
            "-c core.hooksPath=NUL add -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::StageAll { scope_rel } => match scope_rel {
            Some(s) => ("-c core.hooksPath=NUL add -A -- ", Some(s.as_str()), None),
            None => ("-c core.hooksPath=NUL add -A", None, None),
        },
        GitOp::UnstageFile { repo_rel, initial } => (
            if *initial {
                "-c core.hooksPath=NUL rm --cached -- "
            } else {
                "-c core.hooksPath=NUL reset HEAD -- "
            },
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::UnstageAll { scope_rel, initial } => match (*initial, scope_rel) {
            (true, Some(s)) => (
                "-c core.hooksPath=NUL rm --cached -r -- ",
                Some(s.as_str()),
                None,
            ),
            (true, None) => ("-c core.hooksPath=NUL rm --cached -r -- .", None, None),
            (false, Some(s)) => (
                "-c core.hooksPath=NUL reset HEAD -- ",
                Some(s.as_str()),
                None,
            ),
            (false, None) => ("-c core.hooksPath=NUL reset HEAD", None, None),
        },
        GitOp::Commit { message } => (
            "-c core.hooksPath=NUL -c core.editor=true -c commit.gpgsign=false commit --no-edit -m ",
            Some(message.trim()),
            None,
        ),
        GitOp::ListBranches => (
            "for-each-ref --format=%(HEAD)%09%(refname:short) refs/heads",
            None,
            None,
        ),
        GitOp::SwitchBranch { name } => {
            ("-c core.hooksPath=NUL checkout ", Some(name.as_str()), None)
        }
        GitOp::CreateBranch { name } => (
            "-c core.hooksPath=NUL checkout -b ",
            Some(name.as_str()),
            None,
        ),
        GitOp::Fetch => (
            "-c core.hooksPath=NUL -c credential.interactive=never fetch",
            None,
            None,
        ),
        GitOp::Pull => (
            "-c core.hooksPath=NUL -c credential.interactive=never pull --ff-only",
            None,
            None,
        ),
        GitOp::Push => (
            "-c core.hooksPath=NUL -c credential.interactive=never push",
            None,
            None,
        ),
        GitOp::ListStashes => ("stash list --format=%gd%x09%ci%x09%gs", None, None),
        GitOp::StashPush { message } => {
            match message.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(m) => ("-c core.hooksPath=NUL stash push -m ", Some(m), None),
                None => ("-c core.hooksPath=NUL stash push", None, None),
            }
        }
        GitOp::StashApply { stash_ref } => (
            "-c core.hooksPath=NUL stash apply ",
            Some(stash_ref.as_str()),
            None,
        ),
        GitOp::StashPop { stash_ref } => (
            "-c core.hooksPath=NUL stash pop ",
            Some(stash_ref.as_str()),
            None,
        ),
        GitOp::StashDrop { stash_ref } => (
            "-c core.hooksPath=NUL stash drop ",
            Some(stash_ref.as_str()),
            None,
        ),
        GitOp::FileLog { repo_rel } => (
            "log --follow --max-count=100 --date=short --format=%H%x09%h%x09%ad%x09%an%x09%s -- ",
            Some(repo_rel.as_str()),
            None,
        ),
        GitOp::Blame { repo_rel } => ("blame --porcelain -- ", Some(repo_rel.as_str()), None),
        GitOp::ShowCommitDiff { oid, repo_rel } => (
            "show --no-ext-diff --no-color --unified=3 --format=medium ",
            Some(oid.as_str()),
            Some((" -- ", repo_rel.as_str())),
        ),
    };
    push_utf16(&mut cmd, prefix);
    if let Some(a) = arg {
        push_quoted_str(&mut cmd, a);
    }
    if let Some((sep, b)) = tail {
        push_utf16(&mut cmd, sep);
        push_quoted_str(&mut cmd, b);
    }
    cmd.push(0);
    Ok(cmd)
}

fn fold_upper_utf16(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    for r in char::decode_utf16(units.iter().copied()) {
        match r {
            Ok(c) => {
                for uc in c.to_uppercase() {
                    let mut buf = [0u16; 2];
                    out.extend_from_slice(uc.encode_utf16(&mut buf));
                }
            }
            Err(e) => out.push(e.unpaired_surrogate()),
        }
    }
    out
}

/// 現在プロセスの環境を引き継ぎ、`GIT_TERMINAL_PROMPT=0` と `GIT_OPTIONAL_LOCKS=0` を
/// 大文字小文字非区別で上書き・重複排除・ソートした `CREATE_UNICODE_ENVIRONMENT` 用ブロックを返す（GP02）。
fn build_env_block<I>(vars: I) -> Vec<u16>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    const EQ: u16 = b'=' as u16;
    // 折り畳みキー昇順の挿入ソート済み Vec（環境変数は高々数十件。後勝ちで置換）。
    let mut map: Vec<(Vec<u16>, Vec<u16>, Vec<u16>)> = Vec::new();
    let mut put = |k_wide: Vec<u16>, v_wide: Vec<u16>| {
        let folded = fold_upper_utf16(&k_wide);
        let entry = (folded, k_wide, v_wide);
        match map.binary_search_by(|e| e.0.cmp(&entry.0)) {
            Ok(i) => map[i] = entry,
            Err(i) => map.insert(i, entry),
        }
    };
    for (k, v) in vars {
        let k_wide: Vec<u16> = k.encode_wide().collect();
        let v_wide: Vec<u16> = v.encode_wide().collect();
        if k_wide.is_empty()
            || k_wide.contains(&0)
            || v_wide.contains(&0)
            || k_wide[1..].contains(&EQ)
        {
            continue;
        }
        put(k_wide, v_wide);
    }
    for (k, v) in [("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0")] {
        let k_wide: Vec<u16> = k.encode_utf16().collect();
        let v_wide: Vec<u16> = v.encode_utf16().collect();
        put(k_wide, v_wide);
    }
    let mut block = Vec::new();
    for (_, k, v) in map {
        block.extend_from_slice(&k);
        block.push(EQ);
        block.extend_from_slice(&v);
        block.push(0);
    }
    block.push(0);
    block
}

// ---------------------------------------------------------------------------
// GP03・GP04: 非表示起動・ハンドル継承限定・Job Object・パイプ読み取り・タイムアウト・キャンセル

struct AttrListGuard(LPPROC_THREAD_ATTRIBUTE_LIST);

impl Drop for AttrListGuard {
    fn drop(&mut self) {
        // SAFETY: `InitializeProcThreadAttributeList` が成功した属性リストを 1 回だけ解放する。
        unsafe { DeleteProcThreadAttributeList(self.0) };
    }
}

struct ReadResult {
    stdout: Vec<u8>,
    truncated: bool,
    io_err: Option<u32>,
}

fn read_pipe(pipe_read: OwnedHandle, cap: usize) -> ReadResult {
    let h = handle_of(&pipe_read);
    let mut buf = vec![0u8; READ_CHUNK];
    let mut out = Vec::new();
    let mut truncated = false;
    let mut io_err = None;
    loop {
        let mut n = 0u32;
        // SAFETY: `h` は有効なパイプの読み取り端、`buf` と `n` は呼び出しの間生きている。
        let r = unsafe { ReadFile(h, Some(&mut buf), Some(&mut n), None) };
        match r {
            Ok(()) if n > 0 => {
                let chunk = &buf[..n as usize];
                if !truncated {
                    let remaining = cap.saturating_sub(out.len());
                    if chunk.len() <= remaining {
                        out.extend_from_slice(chunk);
                    } else {
                        out.extend_from_slice(&chunk[..remaining]);
                        truncated = true;
                    }
                }
            }
            Ok(()) => break,
            Err(e) => {
                let code = win32_code(e.code().0 as u32);
                if code != ERROR_BROKEN_PIPE.0 {
                    io_err = Some(code);
                }
                break;
            }
        }
    }
    ReadResult {
        stdout: out,
        truncated,
        io_err,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_process(
    app_wide: &[u16],
    cmdline: &mut [u16],
    cwd_wide: &[u16],
    env_block: &[u16],
    cap: usize,
    merge_stderr_to_stdout: bool,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<GitOutput, GitError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }

    let sa_inherit = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: TRUE,
    };

    let (mut read_raw, mut write_raw) = (HANDLE::default(), HANDLE::default());
    // SAFETY: 出力先と `sa_inherit` は有効なローカル変数。
    unsafe { CreatePipe(&mut read_raw, &mut write_raw, Some(&sa_inherit), 0) }
        .map_err(win32_err)?;
    let pipe_read = owned(read_raw);
    let pipe_write = owned(write_raw);

    // 読み取り端は子プロセスへ継承させない（GP03）。
    // SAFETY: いま作った有効な読み取り側パイプハンドル。
    unsafe {
        SetHandleInformation(
            handle_of(&pipe_read),
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAGS(0),
        )
    }
    .map_err(win32_err)?;

    // stdin / stderr 用の NUL デバイスを開く（GP03）。
    // SAFETY: 定数ワイド文字列と有効な `sa_inherit` へのポインタを渡す。
    let nul_raw = unsafe {
        CreateFileW(
            w!("NUL"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            Some(&sa_inherit),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(win32_err)?;
    let nul = owned(nul_raw);

    // 起動前に Job Object を確保しておく（失敗時はプロセスを起動しない）。
    let job = Job::kill_on_close().map_err(|e| GitError::Failed(win32_code(e.code)))?;

    let pi = {
        // 継承するハンドルを `[nul, pipe_write]` の 2 つだけに厳格限定する（INC-20261203-001 対策）。
        // `inherit_handles` は `_attr_guard` より先に宣言して解放順序を保証する。
        let inherit_handles = [handle_of(&nul), handle_of(&pipe_write)];
        let mut bytes = 0usize;
        // SAFETY: 必要サイズ取得のため `None` を渡す。
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut bytes) };
        let mut attr_buf = vec![0usize; bytes.div_ceil(size_of::<usize>()).max(1)];
        let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut c_void);
        // SAFETY: `attr_buf` は `bytes` 以上のサイズを持ち、成功直後に `_attr_guard` へ渡す。
        unsafe { InitializeProcThreadAttributeList(Some(attrs), 1, None, &mut bytes) }
            .map_err(win32_err)?;
        let _attr_guard = AttrListGuard(attrs);
        // SAFETY: `attrs` は初期化済み、`inherit_handles` は `_attr_guard` 解放まで生存する。
        unsafe {
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(inherit_handles.as_ptr() as *const c_void),
                size_of_val(&inherit_handles),
                None,
                None,
            )
        }
        .map_err(win32_err)?;

        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = handle_of(&nul);
        si.StartupInfo.hStdOutput = handle_of(&pipe_write);
        si.StartupInfo.hStdError = if merge_stderr_to_stdout {
            handle_of(&pipe_write)
        } else {
            handle_of(&nul)
        };
        si.lpAttributeList = attrs;

        let mut pi = PROCESS_INFORMATION::default();
        let flags = CREATE_NO_WINDOW
            | CREATE_SUSPENDED
            | CREATE_UNICODE_ENVIRONMENT
            | EXTENDED_STARTUPINFO_PRESENT;
        // SAFETY: 各ワイド文字列・環境ブロック・属性リスト・`si`・`pi` は CreateProcessW 呼び出しの間生きている。
        unsafe {
            CreateProcessW(
                PCWSTR(app_wide.as_ptr()),
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                true,
                flags,
                Some(env_block.as_ptr() as *const c_void),
                PCWSTR(cwd_wide.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )
        }
        .map_err(win32_err)?;
        pi
    };

    // 子プロセスが引き継いだ端は親側ですぐ閉じる（子終了時にパイプが確実に EOF になる）。
    drop(pipe_write);
    drop(nul);

    let process = owned(pi.hProcess);
    let thread = owned(pi.hThread);

    if let Err(e) = job.assign(handle_of(&process)) {
        // SAFETY: 停止中の有効なプロセスハンドル。ジョブ割り当て失敗時は残さず終了する。
        let _ = unsafe { TerminateProcess(handle_of(&process), 1) };
        return Err(GitError::Failed(win32_code(e.code)));
    }

    let reader = match thread::Builder::new()
        .name("ulide-git-read".into())
        .stack_size(READER_STACK)
        .spawn(move || read_pipe(pipe_read, cap))
    {
        Ok(h) => h,
        Err(_) => {
            job.terminate(1);
            return Err(GitError::Failed(0));
        }
    };

    // SAFETY: 作ったばかりの停止中スレッドハンドル。
    if unsafe { ResumeThread(handle_of(&thread)) } == u32::MAX {
        let code = last_win32_code();
        reap(job, reader);
        return Err(GitError::Failed(code));
    }
    drop(thread);

    let deadline = Instant::now().checked_add(timeout);
    loop {
        if cancel.load(Ordering::Relaxed) {
            reap(job, reader);
            return Err(GitError::Cancelled);
        }
        let slice_ms = match deadline {
            Some(dl) => {
                let now = Instant::now();
                if now >= dl {
                    reap(job, reader);
                    return Err(GitError::TimedOut);
                }
                let rem = dl.saturating_duration_since(now);
                (rem.as_millis().min(WAIT_SLICE.as_millis()) as u32).max(1)
            }
            None => WAIT_SLICE.as_millis() as u32,
        };
        // SAFETY: 有効なプロセスハンドル。
        let wait = unsafe { WaitForSingleObject(handle_of(&process), slice_ms) };
        if wait == WAIT_OBJECT_0 {
            break;
        }
        if wait != WAIT_TIMEOUT {
            let code = last_win32_code();
            reap(job, reader);
            return Err(GitError::Failed(code));
        }
    }

    let mut exit_code = 0u32;
    // SAFETY: 終了済みの有効なプロセスハンドル。
    unsafe { GetExitCodeProcess(handle_of(&process), &mut exit_code) }.map_err(win32_err)?;

    // 万一孫プロセスが残っていても `KILL_ON_JOB_CLOSE` で終了させてパイプ EOF を保証する。
    drop(job);

    let read = reader.join().map_err(|_| GitError::Failed(0))?;
    if let Some(code) = read.io_err {
        return Err(GitError::Failed(code));
    }
    Ok(GitOutput {
        exit_code,
        stdout: read.stdout,
        truncated: read.truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::UI::Shell::CommandLineToArgvW;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "ulide-git-test-{}-{}-{n}",
                std::process::id(),
                label
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn split_cmdline(cmd: &[u16]) -> Vec<String> {
        let mut argc = 0;
        // SAFETY: `cmd` は NUL 終端。戻りは argc 個の NUL 終端文字列で、読み取り後に LocalFree する。
        unsafe {
            let argv = CommandLineToArgvW(PCWSTR(cmd.as_ptr()), &mut argc);
            assert!(!argv.is_null());
            let out = (0..argc as usize)
                .map(|i| {
                    let p = (*argv.add(i)).0;
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
                })
                .collect();
            LocalFree(Some(HLOCAL(argv as *mut _)));
            out
        }
    }

    fn parse_env_block(block: &[u16]) -> Vec<(String, String)> {
        assert!(block.len() >= 2);
        assert_eq!(block[block.len() - 1], 0);
        assert_eq!(block[block.len() - 2], 0);
        let mut entries = Vec::new();
        let mut start = 0;
        while start < block.len() && block[start] != 0 {
            let mut end = start;
            while block[end] != 0 {
                end += 1;
            }
            let s = String::from_utf16_lossy(&block[start..end]);
            // 先頭 `=`（例：`=C:=C:\work`）を壊さないよう、インデックス 1 以降から最初の `=` を探す。
            let eq = s[1..].find('=').expect("env entry must contain '='") + 1;
            entries.push((s[..eq].to_string(), s[eq + 1..].to_string()));
            start = end + 1;
        }
        assert_eq!(start, block.len() - 1);
        entries
    }

    /// タイムアウト・キャンセル・環境変数受け渡し試験用の子プロセス入口。
    /// 環境変数 `ULIDE_GIT_TEST_MODE` が無ければ即座に戻る。
    #[test]
    #[ignore = "helper entry for GP02/GP04 child process tests"]
    fn gp04_child_helper() {
        let Ok(mode) = std::env::var("ULIDE_GIT_TEST_MODE") else {
            return;
        };
        match mode.as_str() {
            "sleep" => thread::sleep(Duration::from_secs(30)),
            "env" => {
                println!(
                    "PROMPT={}",
                    std::env::var("GIT_TERMINAL_PROMPT").unwrap_or_default()
                );
                println!(
                    "LOCKS={}",
                    std::env::var("GIT_OPTIONAL_LOCKS").unwrap_or_default()
                );
            }
            other => panic!("unknown ULIDE_GIT_TEST_MODE: {other}"),
        }
    }

    #[test]
    fn runner_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Win32GitRunner>();
    }

    /// GP01: 相対パスやカレントディレクトリを無視し、絶対パスの PATH 要素だけから `git.exe` を解決する。
    #[test]
    fn gp01_resolve_git_exe_ignores_relative_and_cwd() {
        let tmp = TempDir::new("gp01");
        let bin1 = tmp.path().join("bin1");
        let bin2 = tmp.path().join("bin2");
        fs::create_dir_all(&bin1).unwrap();
        fs::create_dir_all(&bin2).unwrap();
        let fake_git = bin2.join("git.exe");
        fs::write(&fake_git, b"").unwrap();

        // 相対パスだけの PATH は、存在判定が true を返しても絶対に採用しない。
        let rel_only = OsString::from(".;sub\\dir;C:rel;\\drive_rel;");
        assert_eq!(resolve_git_exe_in_path_with(&rel_only, |_| true), None);

        // 空・相対・git.exe なし絶対パスを飛ばして、最初に見つかった絶対パスの git.exe を返す。
        let path_var = std::env::join_paths([
            PathBuf::new(),
            PathBuf::from("."),
            PathBuf::from("relative"),
            bin1.clone(),
            bin2.clone(),
        ])
        .unwrap();
        assert_eq!(resolve_git_exe_in_path(&path_var), Some(fake_git));

        // 存在しないディレクトリだけの PATH なら None。
        let absent = std::env::join_paths([bin1]).unwrap();
        assert_eq!(resolve_git_exe_in_path(&absent), None);
    }

    /// GP02: 安全固定引数・各 GitOp のサブコマンド・引用符エスケープ・NUL 拒否。
    #[test]
    fn gp02_command_line_safe_flags_and_quoting() {
        let exe = Path::new(r"C:\Program Files\Git\cmd\git.exe");
        let expected_prefix = [
            r"C:\Program Files\Git\cmd\git.exe",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.pager=cat",
            "-c",
            "diff.external=",
            "-c",
            "core.quotePath=false",
        ];

        let rev = split_cmdline(&build_command_line(exe, &GitOp::RevParse).unwrap());
        assert_eq!(
            rev,
            [
                &expected_prefix[..],
                &["rev-parse", "--show-toplevel", "--git-dir", "--show-prefix"],
            ]
            .concat()
        );

        let st = split_cmdline(&build_command_line(exe, &GitOp::Status).unwrap());
        assert_eq!(
            st,
            [
                &expected_prefix[..],
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--ignored=matching",
                    "-unormal",
                    "-z",
                ],
            ]
            .concat()
        );

        let tricky_paths = [
            "src/main.rs",
            "dir with spaces/file name.txt",
            "日本語 フォルダ/設定.toml",
            "-leading-dash.txt",
            "--no-ext-diff",
            "quote\"inside.txt",
            r#"bs\"quote.txt"#,
            r"trailing\",
            r"trailing\\",
            "a&b%PATH%^c.txt",
        ];
        for p in tricky_paths {
            let cmd = build_command_line(
                exe,
                &GitOp::DiffHead {
                    repo_rel: p.to_string(),
                },
            )
            .unwrap();
            let argv = split_cmdline(&cmd);
            let mut want: Vec<&str> = expected_prefix.to_vec();
            want.extend_from_slice(&[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--unified=0",
                "HEAD",
                "--",
                p,
            ]);
            assert_eq!(argv, want, "round-trip failed for DiffHead {p:?}");

            let cmd_u = build_command_line(
                exe,
                &GitOp::DiffUnifiedHead {
                    repo_rel: p.to_string(),
                },
            )
            .unwrap();
            let argv_u = split_cmdline(&cmd_u);
            let mut want_u: Vec<&str> = expected_prefix.to_vec();
            want_u.extend_from_slice(&[
                "diff",
                "--no-ext-diff",
                "--no-color",
                "--unified=3",
                "HEAD",
                "--",
                p,
            ]);
            assert_eq!(
                argv_u, want_u,
                "round-trip failed for DiffUnifiedHead {p:?}"
            );

            let cmd_d = build_command_line(
                exe,
                &GitOp::DiscardFile {
                    repo_rel: p.to_string(),
                },
            )
            .unwrap();
            let argv_d = split_cmdline(&cmd_d);
            let mut want_d: Vec<&str> = expected_prefix.to_vec();
            want_d.extend_from_slice(&["-c", "core.hooksPath=NUL", "checkout", "HEAD", "--", p]);
            assert_eq!(argv_d, want_d, "round-trip failed for DiscardFile {p:?}");
        }

        // NUL バイトを含むパスは拒否する。
        let err = build_command_line(
            exe,
            &GitOp::DiffHead {
                repo_rel: "bad\0path.txt".to_string(),
            },
        )
        .unwrap_err();
        assert_eq!(err, GitError::Failed(ERROR_INVALID_PARAMETER.0));
    }

    /// GP02: 環境変数ブロックは `GIT_TERMINAL_PROMPT=0` / `GIT_OPTIONAL_LOCKS=0` を上書きし、
    /// 大文字小文字非区別で重複排除・ソートされ、二重 NUL 終端される。
    #[test]
    fn gp02_env_block_overrides_dedups_and_sorts() {
        let vars = vec![
            (OsString::from("zeta"), OsString::from("last")),
            (OsString::from("git_terminal_prompt"), OsString::from("1")),
            (OsString::from("Git_Optional_Locks"), OsString::from("1")),
            (OsString::from("PATH"), OsString::from(r"C:\Windows")),
            (OsString::from("=C:"), OsString::from(r"C:\work")),
            (OsString::from("alpha"), OsString::from("first")),
        ];
        let block = build_env_block(vars);
        let entries = parse_env_block(&block);

        let prompt: Vec<_> = entries
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("GIT_TERMINAL_PROMPT"))
            .collect();
        assert_eq!(prompt.len(), 1);
        assert_eq!(prompt[0].1, "0");

        let locks: Vec<_> = entries
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("GIT_OPTIONAL_LOCKS"))
            .collect();
        assert_eq!(locks.len(), 1);
        assert_eq!(locks[0].1, "0");

        assert!(
            entries
                .iter()
                .any(|(k, v)| k == "PATH" && v == r"C:\Windows")
        );
        assert!(entries.iter().any(|(k, v)| k == "=C:" && v == r"C:\work"));

        // 大文字小文字非区別の昇順で並んでいること。
        let keys: Vec<Vec<u16>> = entries
            .iter()
            .map(|(k, _)| fold_upper_utf16(&k.encode_utf16().collect::<Vec<_>>()))
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }

    /// GP03: 実 `git.exe` で一時リポジトリに対し `RevParse` / `Status` / `DiffHead` を実行できる。
    #[test]
    fn gp03_real_git_rev_parse_status_and_diff_head() {
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp03");
        let repo = tmp.path().join("repo");
        let non_repo = tmp.path().join("non_repo");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&non_repo).unwrap();

        let git = |args: &[&str]| {
            let out = std::process::Command::new(&git_exe)
                .current_dir(&repo)
                .args(args)
                .output()
                .expect("spawn git for test setup");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };

        git(&["init"]);
        git(&["config", "user.name", "ULIDE Test"]);
        git(&["config", "user.email", "test@example.invalid"]);

        let dash_file = "-dash 日本語.txt";
        fs::write(repo.join("hello.txt"), "line1\nline2\n").unwrap();
        fs::write(repo.join(dash_file), "alpha\nbeta\n").unwrap();
        git(&["add", "--", "hello.txt", dash_file]);
        git(&["commit", "-m", "initial"]);

        // 変更＋未追跡を作成
        fs::write(repo.join("hello.txt"), "line1\nline2-mod\nline3\n").unwrap();
        fs::write(repo.join(dash_file), "alpha\nbeta-changed\n").unwrap();
        fs::write(repo.join("untracked.txt"), "new\n").unwrap();

        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);

        // RevParse（リポジトリ内）
        let rev = runner
            .run(&repo, &GitOp::RevParse, timeout, &cancel)
            .unwrap();
        assert_eq!(rev.exit_code, 0);
        assert!(!rev.truncated);
        let rev_txt = String::from_utf8(rev.stdout).unwrap();
        let lines: Vec<&str> = rev_txt.lines().collect();
        assert!(lines.len() >= 2, "rev-parse stdout: {rev_txt:?}");
        assert!(lines[1].ends_with(".git"), "git-dir: {:?}", lines[1]);

        // RevParse（非リポジトリ）
        let non = runner
            .run(&non_repo, &GitOp::RevParse, timeout, &cancel)
            .unwrap();
        assert_ne!(non.exit_code, 0);

        // Status
        let st = runner.run(&repo, &GitOp::Status, timeout, &cancel).unwrap();
        assert_eq!(st.exit_code, 0);
        assert!(!st.truncated);
        let st_txt = String::from_utf8_lossy(&st.stdout);
        assert!(st_txt.contains("# branch.oid "));
        assert!(st_txt.contains("hello.txt"));
        assert!(st_txt.contains(dash_file));
        assert!(st_txt.contains("? untracked.txt"));

        // DiffHead（先頭ハイフン＋日本語ファイル名も安全に渡せる）
        let diff = runner
            .run(
                &repo,
                &GitOp::DiffHead {
                    repo_rel: dash_file.to_string(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(diff.exit_code, 0);
        assert!(!diff.truncated);
        let diff_txt = String::from_utf8_lossy(&diff.stdout);
        assert!(
            diff_txt.contains("@@ -2 +2 @@"),
            "diff stdout: {diff_txt:?}"
        );
    }

    /// GP04: 事前キャンセルは起動せず `Cancelled` を返す。
    #[test]
    fn gp04_pre_cancelled_returns_cancelled() {
        let cancel = AtomicBool::new(true);
        let err = Win32GitRunner::new()
            .run(
                Path::new(r"C:\no-such-dir-ulide"),
                &GitOp::RevParse,
                Duration::from_secs(5),
                &cancel,
            )
            .unwrap_err();
        assert_eq!(err, GitError::Cancelled);
    }

    /// GP04: 0 タイムアウト・短タイムアウト・実行中キャンセルで子プロセスを確実に強制終了し、ハングしない。
    #[test]
    fn gp04_timeout_and_mid_flight_cancel() {
        let tmp = TempDir::new("gp04");
        let cancel = AtomicBool::new(false);

        if resolve_git_exe().is_some() {
            let err = Win32GitRunner::new()
                .run(tmp.path(), &GitOp::RevParse, Duration::ZERO, &cancel)
                .unwrap_err();
            assert_eq!(err, GitError::TimedOut);
        }

        let exe = std::env::current_exe().expect("current_exe");
        let mut app_wide = encode_wide_no_nul(exe.as_os_str()).unwrap();
        app_wide.push(0);
        let mut cwd_wide = encode_wide_no_nul(tmp.path().as_os_str()).unwrap();
        cwd_wide.push(0);

        let make_cmd = || {
            let mut cmd = Vec::new();
            push_quoted_wide(&mut cmd, &app_wide[..app_wide.len() - 1]);
            cmd.extend(
                " --ignored --exact git::tests::gp04_child_helper --nocapture".encode_utf16(),
            );
            cmd.push(0);
            cmd
        };

        // 実プロセスへ GIT_TERMINAL_PROMPT=0 と GIT_OPTIONAL_LOCKS=0 が確実に渡ること。
        let env_check_block = build_env_block(
            std::env::vars_os()
                .chain([(OsString::from("ULIDE_GIT_TEST_MODE"), OsString::from("env"))])
                .chain([(OsString::from("git_terminal_prompt"), OsString::from("1"))])
                .chain([(OsString::from("git_optional_locks"), OsString::from("1"))]),
        );
        let mut env_cmd = make_cmd();
        let env_out = run_process(
            &app_wide,
            &mut env_cmd,
            &cwd_wide,
            &env_check_block,
            CAP_REV_PARSE,
            false,
            Duration::from_secs(5),
            &cancel,
        )
        .unwrap();
        assert_eq!(env_out.exit_code, 0);
        let env_txt = String::from_utf8_lossy(&env_out.stdout);
        assert!(env_txt.contains("PROMPT=0"), "stdout: {env_txt:?}");
        assert!(env_txt.contains("LOCKS=0"), "stdout: {env_txt:?}");

        let sleep_env_block = build_env_block(std::env::vars_os().chain([(
            OsString::from("ULIDE_GIT_TEST_MODE"),
            OsString::from("sleep"),
        )]));

        // 短タイムアウトで強制終了されること。
        let mut cmd = make_cmd();
        let t0 = Instant::now();
        let err = run_process(
            &app_wide,
            &mut cmd,
            &cwd_wide,
            &sleep_env_block,
            CAP_REV_PARSE,
            false,
            Duration::from_millis(150),
            &cancel,
        )
        .unwrap_err();
        assert_eq!(err, GitError::TimedOut);
        assert!(t0.elapsed() < Duration::from_secs(3));

        // 実行中キャンセルで速やかに終了されること。
        let cancel_arc = Arc::new(AtomicBool::new(false));
        let cancel_trigger = cancel_arc.clone();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            cancel_trigger.store(true, Ordering::Relaxed);
        });
        let mut cmd2 = make_cmd();
        let t1 = Instant::now();
        let err = run_process(
            &app_wide,
            &mut cmd2,
            &cwd_wide,
            &sleep_env_block,
            CAP_REV_PARSE,
            false,
            Duration::from_secs(10),
            &cancel_arc,
        )
        .unwrap_err();
        handle.join().unwrap();
        assert_eq!(err, GitError::Cancelled);
        assert!(t1.elapsed() < Duration::from_secs(3));
    }

    /// GP04: 出力上限超過時は `truncated = true` かつ上限バイト数ちょうどで打ち切る。
    #[test]
    fn gp04_output_cap_truncates_cleanly() {
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp04-cap");
        let out = std::process::Command::new(&git_exe)
            .current_dir(tmp.path())
            .args(["init"])
            .output()
            .expect("git init");
        assert!(out.status.success());

        let mut app_wide = encode_wide_no_nul(git_exe.as_os_str()).unwrap();
        app_wide.push(0);
        let mut cwd_wide = encode_wide_no_nul(tmp.path().as_os_str()).unwrap();
        cwd_wide.push(0);
        let mut cmd = build_command_line(&git_exe, &GitOp::RevParse).unwrap();
        let env_block = build_env_block(std::env::vars_os());
        let cancel = AtomicBool::new(false);

        let out = run_process(
            &app_wide,
            &mut cmd,
            &cwd_wide,
            &env_block,
            8,
            false,
            Duration::from_secs(5),
            &cancel,
        )
        .unwrap();
        assert_eq!(out.exit_code, 0);
        assert!(out.truncated);
        assert_eq!(out.stdout.len(), 8);
    }

    fn init_test_repo(git_exe: &Path, repo: &Path) {
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new(git_exe)
                .current_dir(repo)
                .args(args)
                .output()
                .expect("spawn git for test setup");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init"]);
        run_git(&["config", "user.name", "ULIDE Test"]);
        run_git(&["config", "user.email", "test@example.invalid"]);
        run_git(&["config", "core.autocrlf", "false"]);
    }

    fn run_git_checked(git_exe: &Path, repo: &Path, args: &[&str]) {
        let out = std::process::Command::new(git_exe)
            .current_dir(repo)
            .args(args)
            .output()
            .expect("spawn git for test setup");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// GP06: 実リポジトリで `DiffUnifiedHead` が `--unified=3` のユニファイド差分を返し、
    /// 変更なしなら空出力、バイナリ変更なら `Binary files` を返す。
    #[test]
    fn gp06_real_git_diff_unified_head() {
        assert_eq!(
            output_cap(&GitOp::DiffUnifiedHead {
                repo_rel: "a.txt".into()
            }),
            CAP_DIFF_HEAD
        );
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp06");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_test_repo(&git_exe, &repo);

        let initial_lines = (1..=10).map(|i| format!("line{i}\n")).collect::<String>();
        fs::write(repo.join("text.txt"), &initial_lines).unwrap();
        fs::write(repo.join("same.txt"), "unchanged\n").unwrap();
        fs::write(repo.join("bin.dat"), [0x00u8, 0x01, 0x02, 0x03, 0xFF]).unwrap();
        run_git_checked(&git_exe, &repo, &["add", "text.txt", "same.txt", "bin.dat"]);
        run_git_checked(&git_exe, &repo, &["commit", "-m", "initial"]);

        // 中央の 1 行だけ変更（前後 3 行コンテキストの検証）
        let modified_lines = (1..=10)
            .map(|i| {
                if i == 5 {
                    "line5-mod\n".to_string()
                } else {
                    format!("line{i}\n")
                }
            })
            .collect::<String>();
        fs::write(repo.join("text.txt"), modified_lines).unwrap();
        fs::write(repo.join("bin.dat"), [0x00u8, 0x01, 0x99, 0x03, 0xFF]).unwrap();

        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);

        // 1) テキスト変更：--unified=3 のハンクと前後 3 行のコンテキストが含まれること
        let diff = runner
            .run(
                &repo,
                &GitOp::DiffUnifiedHead {
                    repo_rel: "text.txt".into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(diff.exit_code, 0);
        assert!(!diff.truncated);
        let diff_txt = String::from_utf8_lossy(&diff.stdout);
        let diff_lines: Vec<&str> = diff_txt.lines().collect();
        assert!(
            diff_lines.iter().any(|l| l.starts_with("@@ -2,7 +2,7 @@")),
            "expected unified=3 hunk header, got: {diff_txt:?}"
        );
        assert!(diff_lines.contains(&" line2"), "diff: {diff_txt:?}");
        assert!(diff_lines.contains(&" line4"), "diff: {diff_txt:?}");
        assert!(diff_lines.contains(&"-line5"), "diff: {diff_txt:?}");
        assert!(diff_lines.contains(&"+line5-mod"), "diff: {diff_txt:?}");
        assert!(diff_lines.contains(&" line6"), "diff: {diff_txt:?}");
        assert!(diff_lines.contains(&" line8"), "diff: {diff_txt:?}");
        assert!(!diff_lines.contains(&" line1"), "diff: {diff_txt:?}");
        assert!(!diff_lines.contains(&" line9"), "diff: {diff_txt:?}");

        // 2) 変更なし：空出力で正常終了
        let empty = runner
            .run(
                &repo,
                &GitOp::DiffUnifiedHead {
                    repo_rel: "same.txt".into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(empty.exit_code, 0);
        assert!(!empty.truncated);
        assert!(
            empty.stdout.is_empty(),
            "expected empty diff for unchanged file, got: {:?}",
            String::from_utf8_lossy(&empty.stdout)
        );

        // 3) バイナリ変更：Binary files が返ること
        let bin = runner
            .run(
                &repo,
                &GitOp::DiffUnifiedHead {
                    repo_rel: "bin.dat".into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(bin.exit_code, 0);
        assert!(!bin.truncated);
        let bin_txt = String::from_utf8_lossy(&bin.stdout);
        assert!(
            bin_txt.contains("Binary files"),
            "expected Binary files notice, got: {bin_txt:?}"
        );
    }

    /// GP07: 実リポジトリで `DiscardFile` が作業ツリーおよびステージ済み変更（`git add` 済み含む）を
    /// HEAD の内容に復元し、リポジトリ内フックを実行せず、子プロセスを残さない。
    #[test]
    fn gp07_real_git_discard_file() {
        assert_eq!(
            output_cap(&GitOp::DiscardFile {
                repo_rel: "a.txt".into()
            }),
            CAP_REV_PARSE
        );
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp07");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_test_repo(&git_exe, &repo);

        fs::write(repo.join("wt.txt"), "head-wt\n").unwrap();
        fs::write(repo.join("staged.txt"), "head-staged\n").unwrap();
        run_git_checked(&git_exe, &repo, &["add", "wt.txt", "staged.txt"]);
        run_git_checked(&git_exe, &repo, &["commit", "-m", "initial"]);

        // 既定の .git/hooks/post-checkout にフックを仕込み、DiscardFile で走らないことを検証する
        let hook_dir = repo.join(".git").join("hooks");
        fs::create_dir_all(&hook_dir).unwrap();
        fs::write(
            hook_dir.join("post-checkout"),
            "#!/bin/sh\necho RAN > hook_ran.txt\n",
        )
        .unwrap();

        // 作業ツリー変更のみ
        fs::write(repo.join("wt.txt"), "dirty-wt\n").unwrap();
        // ステージ済み + さらに作業ツリー変更
        fs::write(repo.join("staged.txt"), "staged-change\n").unwrap();
        run_git_checked(&git_exe, &repo, &["add", "staged.txt"]);
        fs::write(repo.join("staged.txt"), "staged-and-wt-change\n").unwrap();

        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);

        let out_wt = runner
            .run(
                &repo,
                &GitOp::DiscardFile {
                    repo_rel: "wt.txt".into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(out_wt.exit_code, 0);
        assert!(!out_wt.truncated);
        assert_eq!(
            fs::read_to_string(repo.join("wt.txt")).unwrap(),
            "head-wt\n"
        );
        assert!(
            !repo.join("hook_ran.txt").exists(),
            ".git/hooks/post-checkout must not run"
        );

        // リポジトリ設定 core.hooksPath のカスタムフックも無効化されることを検証する
        let custom_hooks = repo.join("custom-hooks");
        fs::create_dir_all(&custom_hooks).unwrap();
        fs::write(
            custom_hooks.join("post-checkout"),
            "#!/bin/sh\necho RAN > custom_hook_ran.txt\n",
        )
        .unwrap();
        run_git_checked(
            &git_exe,
            &repo,
            &["config", "core.hooksPath", "custom-hooks"],
        );

        let out_staged = runner
            .run(
                &repo,
                &GitOp::DiscardFile {
                    repo_rel: "staged.txt".into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(out_staged.exit_code, 0);
        assert!(!out_staged.truncated);
        assert_eq!(
            fs::read_to_string(repo.join("staged.txt")).unwrap(),
            "head-staged\n"
        );
        assert!(
            !repo.join("custom_hook_ran.txt").exists(),
            "repo core.hooksPath post-checkout must not run"
        );

        // インデックス（ステージ領域）も HEAD と一致し、wt.txt / staged.txt の変更が残っていないこと
        let st = runner.run(&repo, &GitOp::Status, timeout, &cancel).unwrap();
        assert_eq!(st.exit_code, 0);
        let st_txt = String::from_utf8_lossy(&st.stdout);
        assert!(!st_txt.contains("wt.txt"), "status still dirty: {st_txt:?}");
        assert!(
            !st_txt.contains("staged.txt"),
            "staged.txt still dirty in index or worktree: {st_txt:?}"
        );

        // A-001: DiscardWorktree（`checkout --`）は MM ファイルの作業ツリー変更のみ破棄し、ステージ済みを保持する
        fs::write(repo.join("staged.txt"), "staged-v2\n").unwrap();
        run_git_checked(&git_exe, &repo, &["add", "staged.txt"]);
        fs::write(repo.join("staged.txt"), "staged-v2-and-wt\n").unwrap();
        let out_wt_only = runner
            .run(
                &repo,
                &GitOp::DiscardWorktree {
                    repo_rel: "staged.txt".into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(out_wt_only.exit_code, 0);
        assert!(!out_wt_only.truncated);
        assert_eq!(
            fs::read_to_string(repo.join("staged.txt")).unwrap(),
            "staged-v2\n",
            "DiscardWorktree must restore worktree to index (staged) content"
        );
        assert!(
            !repo.join("custom_hook_ran.txt").exists(),
            "DiscardWorktree must also disable core.hooksPath"
        );
        let st_after_wt = runner.run(&repo, &GitOp::Status, timeout, &cancel).unwrap();
        let st_after_txt = String::from_utf8_lossy(&st_after_wt.stdout);
        assert!(
            st_after_txt.contains("1 M. ") && st_after_txt.contains("staged.txt"),
            "staged change must remain staged (M.) after DiscardWorktree: {st_after_txt:?}"
        );
    }

    /// GP08: `validate_repo_rel` が不正パスをプロセス起動前に拒否し、
    /// 先頭 `-` ファイル名は `--` により安全に扱われる。
    #[test]
    fn gp08_validate_repo_rel_and_leading_dash() {
        let invalid_paths = [
            "",
            "../escape",
            "a/../b",
            "..",
            "a/..",
            r"a\..\b",
            "/abs",
            r"\abs",
            "C:foo",
            r"C:\foo",
            "a\0b",
        ];

        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        // 存在しないディレクトリを cwd にして、プロセス起動前に拒否されることを確かめる。
        let non_existent = Path::new(r"C:\ulide-no-such-repo-dir-gp08");
        let fake_exe = Path::new(r"C:\Program Files\Git\cmd\git.exe");

        for bad in invalid_paths {
            assert!(!validate_repo_rel(bad), "should reject {bad:?}");
            for op in [
                GitOp::DiffHead {
                    repo_rel: bad.to_string(),
                },
                GitOp::DiffUnifiedHead {
                    repo_rel: bad.to_string(),
                },
                GitOp::DiscardFile {
                    repo_rel: bad.to_string(),
                },
            ] {
                assert_eq!(
                    build_command_line(fake_exe, &op).unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "build_command_line should reject {op:?}"
                );
                assert_eq!(
                    runner.run(non_existent, &op, timeout, &cancel).unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "runner.run should reject before spawn for {op:?}"
                );
            }
        }

        for ok in [
            "-dash.txt",
            "--option-like.txt",
            "a..b",
            ".gitignore",
            "src/main.rs",
            "日本語/ファイル.txt",
        ] {
            assert!(validate_repo_rel(ok), "should allow {ok:?}");
        }

        // 実リポジトリで先頭 `-` ファイル名に対して DiffUnifiedHead と DiscardFile が安全に動くこと
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp08");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_test_repo(&git_exe, &repo);

        let dash_file = "-dash.txt";
        fs::write(repo.join(dash_file), "v1\n").unwrap();
        run_git_checked(&git_exe, &repo, &["add", "--", dash_file]);
        run_git_checked(&git_exe, &repo, &["commit", "-m", "add dash file"]);

        fs::write(repo.join(dash_file), "v2\n").unwrap();

        let diff = runner
            .run(
                &repo,
                &GitOp::DiffUnifiedHead {
                    repo_rel: dash_file.into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(diff.exit_code, 0);
        let diff_txt = String::from_utf8_lossy(&diff.stdout);
        assert!(diff_txt.contains("-v1\n"), "diff: {diff_txt:?}");
        assert!(diff_txt.contains("+v2\n"), "diff: {diff_txt:?}");

        let discard = runner
            .run(
                &repo,
                &GitOp::DiscardFile {
                    repo_rel: dash_file.into(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(discard.exit_code, 0);
        assert_eq!(fs::read_to_string(repo.join(dash_file)).unwrap(), "v1\n");
    }

    const EXPECTED_SAFE_PREFIX: [&str; 10] = [
        r"C:\Program Files\Git\cmd\git.exe",
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.pager=cat",
        "-c",
        "diff.external=",
        "-c",
        "core.quotePath=false",
    ];

    fn isolated_git_env(empty_global_cfg: &Path) -> Vec<(OsString, OsString)> {
        std::env::vars_os()
            .filter(|(k, _)| {
                !k.eq_ignore_ascii_case("GIT_AUTHOR_NAME")
                    && !k.eq_ignore_ascii_case("GIT_AUTHOR_EMAIL")
                    && !k.eq_ignore_ascii_case("GIT_COMMITTER_NAME")
                    && !k.eq_ignore_ascii_case("GIT_COMMITTER_EMAIL")
                    && !k.eq_ignore_ascii_case("EMAIL")
                    && !k.eq_ignore_ascii_case("GIT_CONFIG_NOSYSTEM")
                    && !k.eq_ignore_ascii_case("GIT_CONFIG_GLOBAL")
            })
            .chain([
                (OsString::from("GIT_CONFIG_NOSYSTEM"), OsString::from("1")),
                (
                    OsString::from("GIT_CONFIG_GLOBAL"),
                    empty_global_cfg.as_os_str().to_os_string(),
                ),
            ])
            .collect()
    }

    fn run_git_isolated(git_exe: &Path, repo: &Path, empty_global_cfg: &Path, args: &[&str]) {
        let out = std::process::Command::new(git_exe)
            .current_dir(repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", empty_global_cfg)
            .env_remove("GIT_AUTHOR_NAME")
            .env_remove("GIT_AUTHOR_EMAIL")
            .env_remove("GIT_COMMITTER_NAME")
            .env_remove("GIT_COMMITTER_EMAIL")
            .env_remove("EMAIL")
            .args(args)
            .output()
            .expect("spawn git for test setup");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// GP09: ステージ／アンステージ／スコープ別差分のコマンドライン引数・出力上限・stderr 合流方針を検証する。
    #[test]
    fn gp09_stage_unstage_and_scoped_diff_command_lines() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);

        // 出力上限と stderr 合流フラグの網羅検証
        assert_eq!(output_cap(&GitOp::RevParse), CAP_REV_PARSE);
        assert!(!merge_stderr(&GitOp::RevParse));
        assert_eq!(output_cap(&GitOp::Status), CAP_STATUS);
        assert!(!merge_stderr(&GitOp::Status));
        assert_eq!(
            output_cap(&GitOp::DiffUnifiedStaged {
                repo_rel: "a.txt".into()
            }),
            CAP_DIFF_HEAD
        );
        assert!(!merge_stderr(&GitOp::DiffUnifiedStaged {
            repo_rel: "a.txt".into()
        }));
        assert_eq!(
            output_cap(&GitOp::DiffUnifiedUnstaged {
                repo_rel: "a.txt".into()
            }),
            CAP_DIFF_HEAD
        );
        assert!(!merge_stderr(&GitOp::DiffUnifiedUnstaged {
            repo_rel: "a.txt".into()
        }));
        assert!(merge_stderr(&GitOp::DiscardFile {
            repo_rel: "a.txt".into()
        }));

        for op in [
            GitOp::StageFile {
                repo_rel: "a.txt".into(),
            },
            GitOp::StageAll { scope_rel: None },
            GitOp::StageAll {
                scope_rel: Some("sub".into()),
            },
            GitOp::UnstageFile {
                repo_rel: "a.txt".into(),
                initial: false,
            },
            GitOp::UnstageFile {
                repo_rel: "a.txt".into(),
                initial: true,
            },
            GitOp::UnstageAll {
                scope_rel: None,
                initial: false,
            },
            GitOp::UnstageAll {
                scope_rel: Some("sub".into()),
                initial: true,
            },
        ] {
            assert_eq!(output_cap(&op), CAP_REV_PARSE, "cap for {op:?}");
            assert!(merge_stderr(&op), "merge_stderr for {op:?}");
        }

        let tricky_paths = [
            "src/main.rs",
            "dir with spaces/file name.txt",
            "日本語 フォルダ/設定.toml",
            "-leading-dash.txt",
            "quote\"inside.txt",
            r#"bs\"quote.txt"#,
            r"trailing\",
        ];
        for p in tricky_paths {
            let staged = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::DiffUnifiedStaged {
                        repo_rel: p.to_string(),
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                staged,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &[
                        "diff",
                        "--no-ext-diff",
                        "--no-color",
                        "--unified=3",
                        "--cached",
                        "--",
                        p,
                    ],
                ]
                .concat()
            );

            let unstaged = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::DiffUnifiedUnstaged {
                        repo_rel: p.to_string(),
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                unstaged,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &[
                        "diff",
                        "--no-ext-diff",
                        "--no-color",
                        "--unified=3",
                        "--",
                        p
                    ],
                ]
                .concat()
            );

            let stage_file = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::StageFile {
                        repo_rel: p.to_string(),
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                stage_file,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "add", "--", p],
                ]
                .concat()
            );

            let stage_all_scoped = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::StageAll {
                        scope_rel: Some(p.to_string()),
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                stage_all_scoped,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "add", "-A", "--", p],
                ]
                .concat()
            );

            let unstage_file = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::UnstageFile {
                        repo_rel: p.to_string(),
                        initial: false,
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                unstage_file,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "reset", "HEAD", "--", p],
                ]
                .concat()
            );

            let unstage_file_initial = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::UnstageFile {
                        repo_rel: p.to_string(),
                        initial: true,
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                unstage_file_initial,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "rm", "--cached", "--", p],
                ]
                .concat()
            );

            let unstage_all_scoped = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::UnstageAll {
                        scope_rel: Some(p.to_string()),
                        initial: false,
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                unstage_all_scoped,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "reset", "HEAD", "--", p],
                ]
                .concat()
            );

            let unstage_all_scoped_initial = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::UnstageAll {
                        scope_rel: Some(p.to_string()),
                        initial: true,
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                unstage_all_scoped_initial,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "rm", "--cached", "-r", "--", p],
                ]
                .concat()
            );
        }

        // scope_rel = None の一括操作
        assert_eq!(
            split_cmdline(&build_command_line(exe, &GitOp::StageAll { scope_rel: None }).unwrap()),
            [
                &EXPECTED_SAFE_PREFIX[..],
                &["-c", "core.hooksPath=NUL", "add", "-A"],
            ]
            .concat()
        );
        assert_eq!(
            split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::UnstageAll {
                        scope_rel: None,
                        initial: false,
                    },
                )
                .unwrap()
            ),
            [
                &EXPECTED_SAFE_PREFIX[..],
                &["-c", "core.hooksPath=NUL", "reset", "HEAD"],
            ]
            .concat()
        );
        assert_eq!(
            split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::UnstageAll {
                        scope_rel: None,
                        initial: true,
                    },
                )
                .unwrap()
            ),
            [
                &EXPECTED_SAFE_PREFIX[..],
                &[
                    "-c",
                    "core.hooksPath=NUL",
                    "rm",
                    "--cached",
                    "-r",
                    "--",
                    "."
                ],
            ]
            .concat()
        );
    }

    /// GP10: `Commit` のコマンドライン引数・引用符往復・不正メッセージ拒否を検証する。
    #[test]
    fn gp10_commit_command_line_and_validation() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);
        let commit_op = GitOp::Commit {
            message: "ok".into(),
        };
        assert_eq!(output_cap(&commit_op), CAP_REV_PARSE);
        assert!(merge_stderr(&commit_op));

        let max_jp = "あ".repeat(500);
        let valid_cases = [
            ("initial commit", "initial commit"),
            ("  trimmed message  ", "trimmed message"),
            ("日本語メッセージ 修正 #23", "日本語メッセージ 修正 #23"),
            (
                r#"quote "inside" and \backslash\"#,
                r#"quote "inside" and \backslash\"#,
            ),
            ("-leading-dash-msg", "-leading-dash-msg"),
            (max_jp.as_str(), max_jp.as_str()),
        ];
        for (raw, expected) in valid_cases {
            assert!(validate_commit_message(raw), "should accept {raw:?}");
            let argv = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::Commit {
                        message: raw.to_string(),
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                argv,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &[
                        "-c",
                        "core.hooksPath=NUL",
                        "-c",
                        "core.editor=true",
                        "-c",
                        "commit.gpgsign=false",
                        "commit",
                        "--no-edit",
                        "-m",
                        expected,
                    ],
                ]
                .concat(),
                "round-trip failed for {raw:?}"
            );
        }

        let too_long_ascii = "a".repeat(501);
        let too_long_jp = "あ".repeat(501);
        let invalid_cases = [
            "",
            "   \t  ",
            "line1\nline2",
            "line1\rline2",
            "line1\r\nline2",
            "has\0nul",
            too_long_ascii.as_str(),
            too_long_jp.as_str(),
        ];
        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let non_existent = Path::new(r"C:\ulide-no-such-repo-dir-gp10");
        for bad in invalid_cases {
            assert!(!validate_commit_message(bad), "should reject {bad:?}");
            let op = GitOp::Commit {
                message: bad.to_string(),
            };
            assert_eq!(
                build_command_line(exe, &op).unwrap_err(),
                GitError::Failed(ERROR_INVALID_PARAMETER.0)
            );
            assert_eq!(
                runner
                    .run(non_existent, &op, Duration::from_secs(5), &cancel)
                    .unwrap_err(),
                GitError::Failed(ERROR_INVALID_PARAMETER.0)
            );
        }
    }

    /// GP11: ブランチ一覧・切替・作成のコマンドライン引数とブランチ名厳格検証を検証する。
    #[test]
    fn gp11_branch_command_lines_and_name_validation() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);

        assert_eq!(output_cap(&GitOp::ListBranches), CAP_BRANCHES);
        assert!(!merge_stderr(&GitOp::ListBranches));
        assert_eq!(
            output_cap(&GitOp::SwitchBranch {
                name: "main".into()
            }),
            CAP_REV_PARSE
        );
        assert!(merge_stderr(&GitOp::SwitchBranch {
            name: "main".into()
        }));
        assert_eq!(
            output_cap(&GitOp::CreateBranch {
                name: "feat".into()
            }),
            CAP_REV_PARSE
        );
        assert!(merge_stderr(&GitOp::CreateBranch {
            name: "feat".into()
        }));

        assert_eq!(
            split_cmdline(&build_command_line(exe, &GitOp::ListBranches).unwrap()),
            [
                &EXPECTED_SAFE_PREFIX[..],
                &[
                    "for-each-ref",
                    "--format=%(HEAD)%09%(refname:short)",
                    "refs/heads",
                ],
            ]
            .concat()
        );

        let max_len_name = "b".repeat(255);
        for ok in [
            "main",
            "feature/unit-23",
            "release/v0.3.0",
            "fix_123",
            "日本語-branch",
            "a@b",
            max_len_name.as_str(),
        ] {
            assert!(validate_branch_name(ok), "should accept {ok:?}");
            assert_eq!(
                split_cmdline(
                    &build_command_line(
                        exe,
                        &GitOp::SwitchBranch {
                            name: ok.to_string(),
                        },
                    )
                    .unwrap()
                ),
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "checkout", ok],
                ]
                .concat()
            );
            assert_eq!(
                split_cmdline(
                    &build_command_line(
                        exe,
                        &GitOp::CreateBranch {
                            name: ok.to_string(),
                        },
                    )
                    .unwrap()
                ),
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "checkout", "-b", ok],
                ]
                .concat()
            );
        }

        let too_long_name = "b".repeat(256);
        let invalid_names = [
            "",
            "@",
            "-f",
            "--",
            "-b",
            "/leading",
            "trailing/",
            "a//b",
            ".hidden",
            "trailing.",
            "a/.hidden",
            "a..b",
            "a@{0}",
            "a.lock",
            "a/b.lock",
            "a/b.lock/c",
            "has space",
            "has\ttab",
            "has\u{3000}zenkaku",
            "has\0nul",
            "has\x1fctrl",
            "has\x7fdel",
            "a~1",
            "a^2",
            "a:b",
            "a?b",
            "a*b",
            "a[0]",
            r"a\b",
            too_long_name.as_str(),
        ];
        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let non_existent = Path::new(r"C:\ulide-no-such-repo-dir-gp11");
        for bad in invalid_names {
            assert!(!validate_branch_name(bad), "should reject {bad:?}");
            for op in [
                GitOp::SwitchBranch {
                    name: bad.to_string(),
                },
                GitOp::CreateBranch {
                    name: bad.to_string(),
                },
            ] {
                assert_eq!(
                    build_command_line(exe, &op).unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "build_command_line should reject {op:?}"
                );
                assert_eq!(
                    runner
                        .run(non_existent, &op, Duration::from_secs(5), &cancel)
                        .unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "runner.run should reject before spawn for {op:?}"
                );
            }
        }
    }

    /// GP12: `StageFile` / `StageAll` / `UnstageFile` / `UnstageAll` / スコープ別差分の不正パス拒否を検証する。
    #[test]
    fn gp12_stage_unstage_rejects_invalid_paths() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);
        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let non_existent = Path::new(r"C:\ulide-no-such-repo-dir-gp12");

        let invalid_paths = [
            "",
            "../escape",
            "a/../b",
            "..",
            r"a\..\b",
            "/abs",
            r"\abs",
            "C:foo",
            r"C:\foo",
            "a\0b",
        ];
        for bad in invalid_paths {
            for op in [
                GitOp::DiffUnifiedStaged {
                    repo_rel: bad.to_string(),
                },
                GitOp::DiffUnifiedUnstaged {
                    repo_rel: bad.to_string(),
                },
                GitOp::StageFile {
                    repo_rel: bad.to_string(),
                },
                GitOp::StageAll {
                    scope_rel: Some(bad.to_string()),
                },
                GitOp::UnstageFile {
                    repo_rel: bad.to_string(),
                    initial: false,
                },
                GitOp::UnstageFile {
                    repo_rel: bad.to_string(),
                    initial: true,
                },
                GitOp::UnstageAll {
                    scope_rel: Some(bad.to_string()),
                    initial: false,
                },
                GitOp::UnstageAll {
                    scope_rel: Some(bad.to_string()),
                    initial: true,
                },
            ] {
                assert_eq!(
                    build_command_line(exe, &op).unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "build_command_line should reject {op:?}"
                );
                assert_eq!(
                    runner
                        .run(non_existent, &op, Duration::from_secs(5), &cancel)
                        .unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "runner.run should reject before spawn for {op:?}"
                );
            }
        }
    }

    /// GP13: 実 `git` リポジトリで初期コミット前アンステージ・フック無効化・ステージ/作業差分・コミット・ブランチ操作を一貫検証する。
    #[test]
    fn gp13_real_git_stage_unstage_commit_and_branch_flow() {
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp13");
        let empty_cfg = tmp.path().join("empty.gitconfig");
        fs::write(&empty_cfg, b"").unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join("sub")).unwrap();

        run_git_isolated(&git_exe, &repo, &empty_cfg, &["init"]);
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "user.name", "ULIDE Test"],
        );
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "user.email", "test@example.invalid"],
        );
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "core.autocrlf", "false"],
        );

        // 既定フック + カスタム core.hooksPath の両方に失敗フックを仕掛け、全書き込み操作で無視されることを確かめる。
        let hook_dir = repo.join(".git").join("hooks");
        fs::create_dir_all(&hook_dir).unwrap();
        fs::write(
            hook_dir.join("pre-commit"),
            "#!/bin/sh\necho RAN > pre_commit_hook_ran.txt\nexit 1\n",
        )
        .unwrap();
        fs::write(
            hook_dir.join("post-checkout"),
            "#!/bin/sh\necho RAN > post_checkout_hook_ran.txt\nexit 1\n",
        )
        .unwrap();
        let custom_hooks = repo.join("custom-hooks");
        fs::create_dir_all(&custom_hooks).unwrap();
        fs::write(
            custom_hooks.join("pre-commit"),
            "#!/bin/sh\necho RAN > custom_pre_commit_ran.txt\nexit 1\n",
        )
        .unwrap();
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "core.hooksPath", "custom-hooks"],
        );

        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let run = |op: &GitOp| {
            run_op_with_env(&repo, op, isolated_git_env(&empty_cfg), timeout, &cancel)
                .expect("run_op_with_env")
        };

        // --- 1) 初期コミット前（unborn HEAD）のステージ／アンステージ ---
        fs::write(repo.join("first.txt"), "v1\n").unwrap();
        fs::write(repo.join("sub").join("second.txt"), "s1\n").unwrap();

        let stg = run(&GitOp::StageFile {
            repo_rel: "first.txt".into(),
        });
        assert_eq!(stg.exit_code, 0);

        let st = run(&GitOp::Status);
        assert_eq!(st.exit_code, 0);
        let st_txt = String::from_utf8_lossy(&st.stdout);
        assert!(st_txt.contains("1 A. "), "expected staged A.: {st_txt:?}");

        // 初期コミット前アンステージ（rm --cached）
        let unstg_init = run(&GitOp::UnstageFile {
            repo_rel: "first.txt".into(),
            initial: true,
        });
        assert_eq!(unstg_init.exit_code, 0);
        assert_eq!(fs::read_to_string(repo.join("first.txt")).unwrap(), "v1\n");
        let st = run(&GitOp::Status);
        let st_txt = String::from_utf8_lossy(&st.stdout);
        assert!(
            st_txt.contains("? first.txt"),
            "expected untracked first.txt after initial unstage: {st_txt:?}"
        );

        // 一括ステージ → サブフォルダ限定初期アンステージ → 全初期アンステージ → 再ステージ → 初回コミット
        assert_eq!(run(&GitOp::StageAll { scope_rel: None }).exit_code, 0);
        assert_eq!(
            run(&GitOp::UnstageAll {
                scope_rel: Some("sub".into()),
                initial: true,
            })
            .exit_code,
            0
        );
        let st_txt = String::from_utf8_lossy(&run(&GitOp::Status).stdout).into_owned();
        assert!(st_txt.contains("1 A. ") && st_txt.contains("first.txt"));
        assert!(st_txt.contains("? sub/"));

        assert_eq!(
            run(&GitOp::UnstageAll {
                scope_rel: None,
                initial: true,
            })
            .exit_code,
            0
        );
        assert_eq!(run(&GitOp::StageAll { scope_rel: None }).exit_code, 0);

        let commit1 = run(&GitOp::Commit {
            message: "  initial commit 日本語  ".into(),
        });
        assert_eq!(
            commit1.exit_code,
            0,
            "commit1 failed: {}",
            String::from_utf8_lossy(&commit1.stdout)
        );
        assert!(!repo.join("pre_commit_hook_ran.txt").exists());
        assert!(!repo.join("custom_pre_commit_ran.txt").exists());

        // --- 2) DiffUnifiedStaged / DiffUnifiedUnstaged と通常アンステージ ---
        fs::write(repo.join("first.txt"), "v2-staged\n").unwrap();
        assert_eq!(
            run(&GitOp::StageFile {
                repo_rel: "first.txt".into(),
            })
            .exit_code,
            0
        );
        fs::write(repo.join("first.txt"), "v3-worktree\n").unwrap();

        let d_staged = run(&GitOp::DiffUnifiedStaged {
            repo_rel: "first.txt".into(),
        });
        assert_eq!(d_staged.exit_code, 0);
        let d_staged_txt = String::from_utf8_lossy(&d_staged.stdout);
        assert!(d_staged_txt.contains("-v1\n"), "staged: {d_staged_txt:?}");
        assert!(
            d_staged_txt.contains("+v2-staged\n"),
            "staged: {d_staged_txt:?}"
        );
        assert!(
            !d_staged_txt.contains("v3-worktree"),
            "staged should not include unstaged worktree edit: {d_staged_txt:?}"
        );

        let d_unstaged = run(&GitOp::DiffUnifiedUnstaged {
            repo_rel: "first.txt".into(),
        });
        assert_eq!(d_unstaged.exit_code, 0);
        let d_unstaged_txt = String::from_utf8_lossy(&d_unstaged.stdout);
        assert!(
            d_unstaged_txt.contains("-v2-staged\n"),
            "unstaged: {d_unstaged_txt:?}"
        );
        assert!(
            d_unstaged_txt.contains("+v3-worktree\n"),
            "unstaged: {d_unstaged_txt:?}"
        );

        // 通常アンステージ（reset HEAD）でステージ差分が空になること
        assert_eq!(
            run(&GitOp::UnstageFile {
                repo_rel: "first.txt".into(),
                initial: false,
            })
            .exit_code,
            0
        );
        let d_staged_after = run(&GitOp::DiffUnifiedStaged {
            repo_rel: "first.txt".into(),
        });
        assert_eq!(d_staged_after.exit_code, 0);
        assert!(d_staged_after.stdout.is_empty());

        // サブフォルダ一括ステージ・通常一括アンステージ・2 回目コミット
        fs::write(repo.join("sub").join("second.txt"), "s2\n").unwrap();
        assert_eq!(
            run(&GitOp::StageAll {
                scope_rel: Some("sub".into()),
            })
            .exit_code,
            0
        );
        let d_sub_staged = run(&GitOp::DiffUnifiedStaged {
            repo_rel: "sub/second.txt".into(),
        });
        assert!(String::from_utf8_lossy(&d_sub_staged.stdout).contains("+s2\n"));
        assert!(
            run(&GitOp::DiffUnifiedStaged {
                repo_rel: "first.txt".into(),
            })
            .stdout
            .is_empty()
        );
        assert_eq!(
            run(&GitOp::UnstageAll {
                scope_rel: None,
                initial: false,
            })
            .exit_code,
            0
        );
        assert_eq!(run(&GitOp::StageAll { scope_rel: None }).exit_code, 0);
        assert_eq!(
            run(&GitOp::Commit {
                message: "second commit".into(),
            })
            .exit_code,
            0
        );

        // --- 3) ListBranches / CreateBranch / SwitchBranch ---
        let list1 = run(&GitOp::ListBranches);
        assert_eq!(list1.exit_code, 0);
        let list1_txt = String::from_utf8(list1.stdout).unwrap();
        let initial_branch = list1_txt
            .lines()
            .find_map(|l| l.strip_prefix("*\t"))
            .expect("current branch line starting with '*\\t'")
            .to_string();
        assert!(!initial_branch.is_empty());

        let create = run(&GitOp::CreateBranch {
            name: "feature/unit-23".into(),
        });
        assert_eq!(
            create.exit_code,
            0,
            "create branch failed: {}",
            String::from_utf8_lossy(&create.stdout)
        );
        assert!(!repo.join("post_checkout_hook_ran.txt").exists());

        let list2 = run(&GitOp::ListBranches);
        assert_eq!(list2.exit_code, 0);
        let list2_txt = String::from_utf8(list2.stdout).unwrap();
        assert!(
            list2_txt.lines().any(|l| l == "*\tfeature/unit-23"),
            "list2: {list2_txt:?}"
        );
        assert!(
            list2_txt
                .lines()
                .any(|l| l == format!(" \t{initial_branch}")),
            "list2: {list2_txt:?}"
        );

        let switch = run(&GitOp::SwitchBranch {
            name: initial_branch.clone(),
        });
        assert_eq!(
            switch.exit_code,
            0,
            "switch branch failed: {}",
            String::from_utf8_lossy(&switch.stdout)
        );
        assert!(!repo.join("post_checkout_hook_ran.txt").exists());

        let list3 = run(&GitOp::ListBranches);
        assert_eq!(list3.exit_code, 0);
        let list3_txt = String::from_utf8(list3.stdout).unwrap();
        assert!(
            list3_txt
                .lines()
                .any(|l| l == format!("*\t{initial_branch}")),
            "list3: {list3_txt:?}"
        );
    }

    /// GP14: stderr 合流により、作成者未設定での `Commit` 失敗および未コミット競合での `SwitchBranch` 失敗が
    /// 非 0 終了コード＋診断テキスト付きで返り、未コミットファイルが破壊されないことを検証する。
    #[test]
    fn gp14_stderr_merge_reports_commit_identity_and_checkout_conflict() {
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp14");
        let empty_cfg = tmp.path().join("empty.gitconfig");
        fs::write(&empty_cfg, b"").unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();

        run_git_isolated(&git_exe, &repo, &empty_cfg, &["init"]);
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "core.autocrlf", "false"],
        );
        // OS のホスト名・アカウント名から自動補完されないように明示して、環境非依存に未設定失敗を再現する。
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "user.useConfigOnly", "true"],
        );

        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let run = |op: &GitOp| {
            run_op_with_env(&repo, op, isolated_git_env(&empty_cfg), timeout, &cancel)
                .expect("run_op_with_env")
        };

        // 1) user.name / user.email 未設定での Commit 失敗が stderr 合流で診断テキストを返すこと
        fs::write(repo.join("a.txt"), "base\n").unwrap();
        assert_eq!(
            run(&GitOp::StageFile {
                repo_rel: "a.txt".into(),
            })
            .exit_code,
            0
        );
        let fail_commit = run(&GitOp::Commit {
            message: "no identity".into(),
        });
        assert_ne!(
            fail_commit.exit_code, 0,
            "commit without identity must fail"
        );
        let commit_diag = String::from_utf8_lossy(&fail_commit.stdout);
        let commit_diag_lc = commit_diag.to_ascii_lowercase();
        assert!(
            commit_diag_lc.contains("author identity")
                || commit_diag_lc.contains("user.name")
                || commit_diag_lc.contains("user.email")
                || commit_diag_lc.contains("tell me who you are"),
            "expected identity diagnostic in merged stdout, got: {commit_diag:?}"
        );

        // 2) 未コミット競合での SwitchBranch 失敗が診断テキストを返し、作業ファイルを破壊しないこと
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "user.name", "ULIDE Test"],
        );
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["config", "user.email", "test@example.invalid"],
        );
        assert_eq!(
            run(&GitOp::Commit {
                message: "initial".into(),
            })
            .exit_code,
            0
        );
        let list_txt = String::from_utf8(run(&GitOp::ListBranches).stdout).unwrap();
        let initial_branch = list_txt
            .lines()
            .find_map(|l| l.strip_prefix("*\t"))
            .expect("initial branch")
            .to_string();

        assert_eq!(
            run(&GitOp::CreateBranch {
                name: "other".into(),
            })
            .exit_code,
            0
        );
        fs::write(repo.join("a.txt"), "other-branch-content\n").unwrap();
        assert_eq!(
            run(&GitOp::StageFile {
                repo_rel: "a.txt".into(),
            })
            .exit_code,
            0
        );
        assert_eq!(
            run(&GitOp::Commit {
                message: "other commit".into(),
            })
            .exit_code,
            0
        );

        assert_eq!(
            run(&GitOp::SwitchBranch {
                name: initial_branch,
            })
            .exit_code,
            0
        );
        assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "base\n");

        // 作業ツリーに未コミットの競合変更を置く
        fs::write(repo.join("a.txt"), "local-uncommitted-edit\n").unwrap();
        let fail_switch = run(&GitOp::SwitchBranch {
            name: "other".into(),
        });
        assert_ne!(
            fail_switch.exit_code, 0,
            "switch with conflicting uncommitted change must fail"
        );
        let switch_diag = String::from_utf8_lossy(&fail_switch.stdout);
        let switch_diag_lc = switch_diag.to_ascii_lowercase();
        assert!(
            switch_diag_lc.contains("would be overwritten")
                || switch_diag_lc.contains("local changes"),
            "expected checkout conflict diagnostic in merged stdout, got: {switch_diag:?}"
        );
        assert_eq!(
            fs::read_to_string(repo.join("a.txt")).unwrap(),
            "local-uncommitted-edit\n",
            "uncommitted file must remain untouched on failed checkout"
        );
    }

    /// GP15: `Fetch` / `Pull` / `Push` のコマンドラインに `core.hooksPath=NUL` と
    /// `credential.interactive=never` が必ず含まれ、`--force` を含まないことを検証する。
    #[test]
    fn gp15_remote_ops_safe_flags_and_no_force() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);
        let cases: [(GitOp, &[&str]); 3] = [
            (
                GitOp::Fetch,
                &[
                    "-c",
                    "core.hooksPath=NUL",
                    "-c",
                    "credential.interactive=never",
                    "fetch",
                ],
            ),
            (
                GitOp::Pull,
                &[
                    "-c",
                    "core.hooksPath=NUL",
                    "-c",
                    "credential.interactive=never",
                    "pull",
                    "--ff-only",
                ],
            ),
            (
                GitOp::Push,
                &[
                    "-c",
                    "core.hooksPath=NUL",
                    "-c",
                    "credential.interactive=never",
                    "push",
                ],
            ),
        ];
        for (op, suffix) in cases {
            assert_eq!(output_cap(&op), CAP_REV_PARSE, "cap for {op:?}");
            assert!(merge_stderr(&op), "merge_stderr for {op:?}");
            let argv = split_cmdline(&build_command_line(exe, &op).unwrap());
            assert_eq!(argv, [&EXPECTED_SAFE_PREFIX[..], suffix].concat());
            assert!(argv.windows(2).any(|w| w == ["-c", "core.hooksPath=NUL"]));
            assert!(
                argv.windows(2)
                    .any(|w| w == ["-c", "credential.interactive=never"])
            );
            assert!(
                !argv.iter().any(|a| a == "--force" || a == "-f"),
                "remote op must never include force flag: {argv:?}"
            );
        }
    }

    /// GP16: `Pull` が必ず `--ff-only` を含み、非 fast-forward 許可フラグを含まないことを検証する。
    #[test]
    fn gp16_pull_always_includes_ff_only() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);
        let argv = split_cmdline(&build_command_line(exe, &GitOp::Pull).unwrap());
        assert!(argv.iter().any(|a| a == "--ff-only"));
        assert!(!argv.iter().any(|a| a == "--no-ff" || a == "--rebase"));
        assert_eq!(&argv[argv.len() - 2..], &["pull", "--ff-only"]);
    }

    /// GP17: `ListStashes` と `StashApply` / `StashPop` / `StashDrop` の引数構成および
    /// 不正な `stash_ref` のプロセス起動前拒否を検証する。
    #[test]
    fn gp17_stash_ref_validation_and_command_lines() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);

        assert_eq!(output_cap(&GitOp::ListStashes), CAP_BRANCHES);
        assert!(!merge_stderr(&GitOp::ListStashes));
        assert_eq!(
            split_cmdline(&build_command_line(exe, &GitOp::ListStashes).unwrap()),
            [
                &EXPECTED_SAFE_PREFIX[..],
                &["stash", "list", "--format=%gd%x09%ci%x09%gs"],
            ]
            .concat()
        );

        for ok in ["stash@{0}", "stash@{12}", "stash@{999999}"] {
            assert!(validate_stash_ref(ok), "should accept {ok:?}");
            for (op, sub) in [
                (
                    GitOp::StashApply {
                        stash_ref: ok.to_string(),
                    },
                    "apply",
                ),
                (
                    GitOp::StashPop {
                        stash_ref: ok.to_string(),
                    },
                    "pop",
                ),
                (
                    GitOp::StashDrop {
                        stash_ref: ok.to_string(),
                    },
                    "drop",
                ),
            ] {
                assert_eq!(output_cap(&op), CAP_REV_PARSE);
                assert!(merge_stderr(&op));
                let argv = split_cmdline(&build_command_line(exe, &op).unwrap());
                assert_eq!(
                    argv,
                    [
                        &EXPECTED_SAFE_PREFIX[..],
                        &["-c", "core.hooksPath=NUL", "stash", sub, ok],
                    ]
                    .concat()
                );
            }
        }

        let invalid_refs = [
            "",
            "stash@{}",
            "stash@{1234567}",
            "stash@{-1}",
            "stash@{0} && calc",
            "stash@{0};calc",
            "-p",
            "--index",
            "HEAD",
            "0",
            " stash@{0}",
            "stash@{0} ",
            "stash@{0}\0",
            "stash@{０}",
        ];
        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let non_existent = Path::new(r"C:\ulide-no-such-repo-dir-gp17");
        for bad in invalid_refs {
            assert!(!validate_stash_ref(bad), "should reject {bad:?}");
            for op in [
                GitOp::StashApply {
                    stash_ref: bad.to_string(),
                },
                GitOp::StashPop {
                    stash_ref: bad.to_string(),
                },
                GitOp::StashDrop {
                    stash_ref: bad.to_string(),
                },
            ] {
                assert_eq!(
                    build_command_line(exe, &op).unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "build_command_line should reject {op:?}"
                );
                assert_eq!(
                    runner
                        .run(non_existent, &op, Duration::from_secs(5), &cancel)
                        .unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0),
                    "runner.run should reject before spawn for {op:?}"
                );
            }
        }
    }

    /// GP18: `StashPush` のメッセージ検証と、空／空白のみメッセージ時の `-m` 省略を検証する。
    #[test]
    fn gp18_stash_push_message_validation_and_empty_omission() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);
        let op_none = GitOp::StashPush { message: None };
        assert_eq!(output_cap(&op_none), CAP_REV_PARSE);
        assert!(merge_stderr(&op_none));

        for empty_msg in [None, Some(String::new()), Some("   \t  ".to_string())] {
            let op = GitOp::StashPush { message: empty_msg };
            let argv = split_cmdline(&build_command_line(exe, &op).unwrap());
            assert_eq!(
                argv,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "stash", "push"],
                ]
                .concat()
            );
            assert!(!argv.iter().any(|a| a == "-m"));
        }

        let max_jp = "あ".repeat(500);
        let valid_cases = [
            ("wip", "wip"),
            ("  trimmed stash  ", "trimmed stash"),
            ("日本語スタッシュ #24", "日本語スタッシュ #24"),
            (
                r#"quote "inside" and \backslash\"#,
                r#"quote "inside" and \backslash\"#,
            ),
            ("-leading-dash", "-leading-dash"),
            (max_jp.as_str(), max_jp.as_str()),
        ];
        for (raw, expected) in valid_cases {
            assert!(validate_stash_message(raw), "should accept {raw:?}");
            let argv = split_cmdline(
                &build_command_line(
                    exe,
                    &GitOp::StashPush {
                        message: Some(raw.to_string()),
                    },
                )
                .unwrap(),
            );
            assert_eq!(
                argv,
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["-c", "core.hooksPath=NUL", "stash", "push", "-m", expected],
                ]
                .concat()
            );
        }

        let too_long_ascii = "a".repeat(501);
        let too_long_jp = "あ".repeat(501);
        let invalid_messages = [
            "line1\nline2",
            "line1\rline2",
            "line1\r\nline2",
            "has\0nul",
            too_long_ascii.as_str(),
            too_long_jp.as_str(),
        ];
        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let non_existent = Path::new(r"C:\ulide-no-such-repo-dir-gp18");
        for bad in invalid_messages {
            assert!(!validate_stash_message(bad), "should reject {bad:?}");
            let op = GitOp::StashPush {
                message: Some(bad.to_string()),
            };
            assert_eq!(
                build_command_line(exe, &op).unwrap_err(),
                GitError::Failed(ERROR_INVALID_PARAMETER.0)
            );
            assert_eq!(
                runner
                    .run(non_existent, &op, Duration::from_secs(5), &cancel)
                    .unwrap_err(),
                GitError::Failed(ERROR_INVALID_PARAMETER.0)
            );
        }
    }

    /// GP19: `FileLog` / `Blame` / `ShowCommitDiff` の引数構成と OID・パス厳格検証を検証する。
    #[test]
    fn gp19_history_and_commit_diff_validation() {
        let exe = Path::new(EXPECTED_SAFE_PREFIX[0]);

        let log_op = GitOp::FileLog {
            repo_rel: "src/main.rs".into(),
        };
        assert_eq!(output_cap(&log_op), CAP_BRANCHES);
        assert!(!merge_stderr(&log_op));

        let blame_op = GitOp::Blame {
            repo_rel: "src/main.rs".into(),
        };
        assert_eq!(output_cap(&blame_op), CAP_DIFF_HEAD);
        assert!(!merge_stderr(&blame_op));

        let show_op = GitOp::ShowCommitDiff {
            oid: "1234567".into(),
            repo_rel: "src/main.rs".into(),
        };
        assert_eq!(output_cap(&show_op), CAP_DIFF_HEAD);
        assert!(!merge_stderr(&show_op));

        let valid_oids = [
            "1234567",
            "abcdef0",
            "ABCDEF1",
            "0123456789abcdef0123456789abcdef01234567",
        ];
        let tricky_paths = [
            "src/main.rs",
            "dir with spaces/file name.txt",
            "日本語 フォルダ/設定.toml",
            "-leading-dash.txt",
            "quote\"inside.txt",
            r"trailing\",
        ];
        for p in tricky_paths {
            assert_eq!(
                split_cmdline(
                    &build_command_line(
                        exe,
                        &GitOp::FileLog {
                            repo_rel: p.to_string(),
                        },
                    )
                    .unwrap()
                ),
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &[
                        "log",
                        "--follow",
                        "--max-count=100",
                        "--date=short",
                        "--format=%H%x09%h%x09%ad%x09%an%x09%s",
                        "--",
                        p,
                    ],
                ]
                .concat()
            );
            assert_eq!(
                split_cmdline(
                    &build_command_line(
                        exe,
                        &GitOp::Blame {
                            repo_rel: p.to_string(),
                        },
                    )
                    .unwrap()
                ),
                [
                    &EXPECTED_SAFE_PREFIX[..],
                    &["blame", "--porcelain", "--", p]
                ]
                .concat()
            );
        }
        for oid in valid_oids {
            assert!(validate_commit_oid(oid), "should accept {oid:?}");
            for p in ["src/main.rs", "-dash file.txt"] {
                assert_eq!(
                    split_cmdline(
                        &build_command_line(
                            exe,
                            &GitOp::ShowCommitDiff {
                                oid: oid.to_string(),
                                repo_rel: p.to_string(),
                            },
                        )
                        .unwrap()
                    ),
                    [
                        &EXPECTED_SAFE_PREFIX[..],
                        &[
                            "show",
                            "--no-ext-diff",
                            "--no-color",
                            "--unified=3",
                            "--format=medium",
                            oid,
                            "--",
                            p,
                        ],
                    ]
                    .concat()
                );
            }
        }

        let too_long_oid = "a".repeat(41);
        let all_zeros_40 = "0".repeat(40);
        let invalid_oids = [
            "",
            "123456",
            too_long_oid.as_str(),
            "0000000",
            all_zeros_40.as_str(),
            "-p",
            "--exec=calc",
            "HEAD~1",
            "123456g",
            "1234 567",
            "1234567\0",
        ];
        let invalid_paths = ["", "../escape", "/abs", r"\abs", "C:foo", "a\0b"];
        let runner = Win32GitRunner::new();
        let cancel = AtomicBool::new(false);
        let non_existent = Path::new(r"C:\ulide-no-such-repo-dir-gp19");

        for bad_oid in invalid_oids {
            assert!(!validate_commit_oid(bad_oid), "should reject {bad_oid:?}");
            let op = GitOp::ShowCommitDiff {
                oid: bad_oid.to_string(),
                repo_rel: "src/main.rs".into(),
            };
            assert_eq!(
                build_command_line(exe, &op).unwrap_err(),
                GitError::Failed(ERROR_INVALID_PARAMETER.0)
            );
            assert_eq!(
                runner
                    .run(non_existent, &op, Duration::from_secs(5), &cancel)
                    .unwrap_err(),
                GitError::Failed(ERROR_INVALID_PARAMETER.0)
            );
        }
        for bad_path in invalid_paths {
            for op in [
                GitOp::FileLog {
                    repo_rel: bad_path.to_string(),
                },
                GitOp::Blame {
                    repo_rel: bad_path.to_string(),
                },
                GitOp::ShowCommitDiff {
                    oid: "1234567".into(),
                    repo_rel: bad_path.to_string(),
                },
            ] {
                assert_eq!(
                    build_command_line(exe, &op).unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0)
                );
                assert_eq!(
                    runner
                        .run(non_existent, &op, Duration::from_secs(5), &cancel)
                        .unwrap_err(),
                    GitError::Failed(ERROR_INVALID_PARAMETER.0)
                );
            }
        }
    }

    /// GP20: 実 `git` ローカル bare リモートに対して `Fetch` / `Pull`（`--ff-only` 成功と分岐時非破壊失敗）/ `Push` を検証する。
    #[test]
    fn gp20_real_git_remote_fetch_pull_push() {
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp20");
        let empty_cfg = tmp.path().join("empty.gitconfig");
        fs::write(&empty_cfg, b"").unwrap();
        let bare = tmp.path().join("remote.git");
        let repo_a = tmp.path().join("repo_a");
        let repo_b = tmp.path().join("repo_b");
        fs::create_dir_all(&bare).unwrap();
        fs::create_dir_all(&repo_a).unwrap();

        run_git_isolated(&git_exe, &bare, &empty_cfg, &["init", "--bare"]);
        run_git_isolated(&git_exe, &repo_a, &empty_cfg, &["init"]);
        for (k, v) in [
            ("user.name", "ULIDE Test"),
            ("user.email", "test@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            run_git_isolated(&git_exe, &repo_a, &empty_cfg, &["config", k, v]);
        }
        fs::write(repo_a.join("shared.txt"), "v1\n").unwrap();
        run_git_isolated(&git_exe, &repo_a, &empty_cfg, &["add", "--", "shared.txt"]);
        run_git_isolated(&git_exe, &repo_a, &empty_cfg, &["commit", "-m", "initial"]);
        let bare_str = bare.to_string_lossy().into_owned();
        run_git_isolated(
            &git_exe,
            &repo_a,
            &empty_cfg,
            &["remote", "add", "origin", &bare_str],
        );
        run_git_isolated(
            &git_exe,
            &repo_a,
            &empty_cfg,
            &["push", "-u", "origin", "HEAD"],
        );

        let repo_b_str = repo_b.to_string_lossy().into_owned();
        run_git_isolated(
            &git_exe,
            tmp.path(),
            &empty_cfg,
            &["clone", &bare_str, &repo_b_str],
        );
        for (k, v) in [
            ("user.name", "ULIDE Test"),
            ("user.email", "test@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            run_git_isolated(&git_exe, &repo_b, &empty_cfg, &["config", k, v]);
        }

        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(10);
        let run_in = |dir: &Path, op: &GitOp| {
            run_op_with_env(dir, op, isolated_git_env(&empty_cfg), timeout, &cancel)
                .expect("run_op_with_env")
        };

        // repo_a で追加コミットし、GitOp::Push で bare へ送信
        fs::write(repo_a.join("shared.txt"), "v2-from-a\n").unwrap();
        assert_eq!(
            run_in(
                &repo_a,
                &GitOp::StageFile {
                    repo_rel: "shared.txt".into(),
                }
            )
            .exit_code,
            0
        );
        assert_eq!(
            run_in(
                &repo_a,
                &GitOp::Commit {
                    message: "update from a".into(),
                }
            )
            .exit_code,
            0
        );
        let push = run_in(&repo_a, &GitOp::Push);
        assert_eq!(
            push.exit_code,
            0,
            "push failed: {}",
            String::from_utf8_lossy(&push.stdout)
        );

        // repo_b で GitOp::Fetch → GitOp::Pull (--ff-only) 成功
        let fetch = run_in(&repo_b, &GitOp::Fetch);
        assert_eq!(
            fetch.exit_code,
            0,
            "fetch failed: {}",
            String::from_utf8_lossy(&fetch.stdout)
        );
        let pull = run_in(&repo_b, &GitOp::Pull);
        assert_eq!(
            pull.exit_code,
            0,
            "pull --ff-only failed: {}",
            String::from_utf8_lossy(&pull.stdout)
        );
        assert_eq!(
            fs::read_to_string(repo_b.join("shared.txt")).unwrap(),
            "v2-from-a\n"
        );

        // 分岐を作成：repo_a から別コミットを push し、repo_b にもローカルコミットを作る
        fs::write(repo_a.join("from_a.txt"), "a-only\n").unwrap();
        assert_eq!(
            run_in(&repo_a, &GitOp::StageAll { scope_rel: None }).exit_code,
            0
        );
        assert_eq!(
            run_in(
                &repo_a,
                &GitOp::Commit {
                    message: "diverge a".into(),
                }
            )
            .exit_code,
            0
        );
        assert_eq!(run_in(&repo_a, &GitOp::Push).exit_code, 0);

        fs::write(repo_b.join("from_b.txt"), "b-only\n").unwrap();
        assert_eq!(
            run_in(&repo_b, &GitOp::StageAll { scope_rel: None }).exit_code,
            0
        );
        assert_eq!(
            run_in(
                &repo_b,
                &GitOp::Commit {
                    message: "diverge b".into(),
                }
            )
            .exit_code,
            0
        );

        // 分岐状態の GitOp::Pull (--ff-only) は非 0 で失敗し、ローカルの from_b.txt を破壊しない
        let diverged_pull = run_in(&repo_b, &GitOp::Pull);
        assert_ne!(
            diverged_pull.exit_code, 0,
            "diverged --ff-only pull must fail"
        );
        assert!(
            !diverged_pull.stdout.is_empty(),
            "merged stderr diagnostic should be present on diverged pull"
        );
        assert_eq!(
            fs::read_to_string(repo_b.join("from_b.txt")).unwrap(),
            "b-only\n"
        );
        assert!(
            !repo_b.join("from_a.txt").exists(),
            "diverged --ff-only pull must not merge remote changes"
        );
    }

    /// GP21: 実 `git` リポジトリで `StashPush` → `ListStashes` → `StashApply` → `StashPop` → `StashDrop` の一連を検証する。
    #[test]
    fn gp21_real_git_stash_lifecycle() {
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp21");
        let empty_cfg = tmp.path().join("empty.gitconfig");
        fs::write(&empty_cfg, b"").unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();

        run_git_isolated(&git_exe, &repo, &empty_cfg, &["init"]);
        for (k, v) in [
            ("user.name", "ULIDE Test"),
            ("user.email", "test@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            run_git_isolated(&git_exe, &repo, &empty_cfg, &["config", k, v]);
        }
        fs::write(repo.join("file.txt"), "v1\n").unwrap();
        run_git_isolated(&git_exe, &repo, &empty_cfg, &["add", "--", "file.txt"]);
        run_git_isolated(&git_exe, &repo, &empty_cfg, &["commit", "-m", "initial"]);

        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let run = |op: &GitOp| {
            run_op_with_env(&repo, op, isolated_git_env(&empty_cfg), timeout, &cancel)
                .expect("run_op_with_env")
        };

        // 1) メッセージ付き StashPush
        fs::write(repo.join("file.txt"), "v2-wip\n").unwrap();
        let push1 = run(&GitOp::StashPush {
            message: Some("wip feature".into()),
        });
        assert_eq!(
            push1.exit_code,
            0,
            "stash push1 failed: {}",
            String::from_utf8_lossy(&push1.stdout)
        );
        assert_eq!(fs::read_to_string(repo.join("file.txt")).unwrap(), "v1\n");

        // 2) メッセージなし StashPush
        fs::write(repo.join("file.txt"), "v3-anon\n").unwrap();
        let push2 = run(&GitOp::StashPush { message: None });
        assert_eq!(
            push2.exit_code,
            0,
            "stash push2 failed: {}",
            String::from_utf8_lossy(&push2.stdout)
        );
        assert_eq!(fs::read_to_string(repo.join("file.txt")).unwrap(), "v1\n");

        // 3) ListStashes（タブ区切り 3 列、2 件）
        let list1 = run(&GitOp::ListStashes);
        assert_eq!(list1.exit_code, 0);
        let list1_txt = String::from_utf8(list1.stdout).unwrap();
        let lines1: Vec<&str> = list1_txt.lines().collect();
        assert_eq!(lines1.len(), 2, "expected 2 stashes: {list1_txt:?}");
        assert!(lines1[0].starts_with("stash@{0}\t"));
        assert!(lines1[1].starts_with("stash@{1}\t"));
        assert!(lines1[1].contains("wip feature"));
        assert_eq!(lines1[0].split('\t').count(), 3);
        assert_eq!(lines1[1].split('\t').count(), 3);

        // 4) StashApply（stash@{1} を適用してもリスト件数は 2 のまま）
        let apply = run(&GitOp::StashApply {
            stash_ref: "stash@{1}".into(),
        });
        assert_eq!(
            apply.exit_code,
            0,
            "stash apply failed: {}",
            String::from_utf8_lossy(&apply.stdout)
        );
        assert_eq!(
            fs::read_to_string(repo.join("file.txt")).unwrap(),
            "v2-wip\n"
        );
        let list_after_apply = String::from_utf8(run(&GitOp::ListStashes).stdout).unwrap();
        assert_eq!(list_after_apply.lines().count(), 2);

        // 作業ツリーを HEAD へ戻してから StashPop（stash@{0} を復元して削除）
        assert_eq!(
            run(&GitOp::DiscardWorktree {
                repo_rel: "file.txt".into(),
            })
            .exit_code,
            0
        );
        assert_eq!(fs::read_to_string(repo.join("file.txt")).unwrap(), "v1\n");

        let pop = run(&GitOp::StashPop {
            stash_ref: "stash@{0}".into(),
        });
        assert_eq!(
            pop.exit_code,
            0,
            "stash pop failed: {}",
            String::from_utf8_lossy(&pop.stdout)
        );
        assert_eq!(
            fs::read_to_string(repo.join("file.txt")).unwrap(),
            "v3-anon\n"
        );
        let list_after_pop = String::from_utf8(run(&GitOp::ListStashes).stdout).unwrap();
        let lines_after_pop: Vec<&str> = list_after_pop.lines().collect();
        assert_eq!(lines_after_pop.len(), 1);
        assert!(lines_after_pop[0].starts_with("stash@{0}\t"));
        assert!(lines_after_pop[0].contains("wip feature"));

        // 5) StashDrop（残り 1 件を削除して空になる）
        let drop_res = run(&GitOp::StashDrop {
            stash_ref: "stash@{0}".into(),
        });
        assert_eq!(
            drop_res.exit_code,
            0,
            "stash drop failed: {}",
            String::from_utf8_lossy(&drop_res.stdout)
        );
        let list_final = run(&GitOp::ListStashes);
        assert_eq!(list_final.exit_code, 0);
        assert!(list_final.stdout.is_empty());
    }

    /// GP22: 実 `git` リポジトリで `FileLog`（リネーム追跡）・`Blame`（コミット済み＋未コミット行）・`ShowCommitDiff` を検証する。
    #[test]
    fn gp22_real_git_file_log_blame_and_show_commit_diff() {
        let Some(git_exe) = resolve_git_exe() else {
            return;
        };
        let tmp = TempDir::new("gp22");
        let empty_cfg = tmp.path().join("empty.gitconfig");
        fs::write(&empty_cfg, b"").unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();

        run_git_isolated(&git_exe, &repo, &empty_cfg, &["init"]);
        for (k, v) in [
            ("user.name", "ULIDE Test"),
            ("user.email", "test@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            run_git_isolated(&git_exe, &repo, &empty_cfg, &["config", k, v]);
        }

        // コミット 1: old_name.txt 作成
        fs::write(repo.join("old_name.txt"), "alpha\nbeta\ngamma\ndelta\n").unwrap();
        run_git_isolated(&git_exe, &repo, &empty_cfg, &["add", "--", "old_name.txt"]);
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["commit", "-m", "first commit"],
        );

        // コミット 2: new_name.txt へリネーム＋一部編集（--follow で追跡されること）
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["mv", "old_name.txt", "new_name.txt"],
        );
        fs::write(
            repo.join("new_name.txt"),
            "alpha\nbeta-edited\ngamma\ndelta\n",
        )
        .unwrap();
        run_git_isolated(&git_exe, &repo, &empty_cfg, &["add", "--", "new_name.txt"]);
        run_git_isolated(
            &git_exe,
            &repo,
            &empty_cfg,
            &["commit", "-m", "rename and edit"],
        );

        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let run = |op: &GitOp| {
            run_op_with_env(&repo, op, isolated_git_env(&empty_cfg), timeout, &cancel)
                .expect("run_op_with_env")
        };

        // 1) FileLog (--follow でリネーム前後の 2 コミットが返る)
        let log = run(&GitOp::FileLog {
            repo_rel: "new_name.txt".into(),
        });
        assert_eq!(log.exit_code, 0);
        let log_txt = String::from_utf8(log.stdout).unwrap();
        let log_lines: Vec<&str> = log_txt.lines().collect();
        assert_eq!(
            log_lines.len(),
            2,
            "expected 2 commits with --follow: {log_txt:?}"
        );
        let fields_latest: Vec<&str> = log_lines[0].split('\t').collect();
        let fields_first: Vec<&str> = log_lines[1].split('\t').collect();
        assert_eq!(fields_latest.len(), 5, "log fields: {fields_latest:?}");
        assert_eq!(fields_first.len(), 5, "log fields: {fields_first:?}");
        let latest_oid = fields_latest[0];
        let first_oid = fields_first[0];
        assert!(validate_commit_oid(latest_oid) && latest_oid.len() == 40);
        assert!(validate_commit_oid(first_oid) && first_oid.len() == 40);
        assert_eq!(fields_latest[3], "ULIDE Test");
        assert_eq!(fields_latest[4], "rename and edit");
        assert_eq!(fields_first[4], "first commit");

        // 2) Blame (--porcelain: コミット済み行 + 未コミット行の 0000...0000 が含まれる)
        fs::write(
            repo.join("new_name.txt"),
            "alpha\nbeta-edited\ngamma\ndelta\nuncommitted-line\n",
        )
        .unwrap();
        let blame = run(&GitOp::Blame {
            repo_rel: "new_name.txt".into(),
        });
        assert_eq!(blame.exit_code, 0);
        let blame_txt = String::from_utf8(blame.stdout).unwrap();
        assert!(
            blame_txt.contains(first_oid),
            "blame should reference first commit: {blame_txt:?}"
        );
        assert!(
            blame_txt.contains(latest_oid),
            "blame should reference latest commit: {blame_txt:?}"
        );
        assert!(
            blame_txt.contains("0000000000000000000000000000000000000000"),
            "blame should contain zero OID for uncommitted line: {blame_txt:?}"
        );
        assert!(blame_txt.contains("\tuncommitted-line"));

        // 3) ShowCommitDiff (特定コミットのヘッダ＋ unified=3 差分が返る)
        let show = run(&GitOp::ShowCommitDiff {
            oid: latest_oid.to_string(),
            repo_rel: "new_name.txt".into(),
        });
        assert_eq!(show.exit_code, 0);
        let show_txt = String::from_utf8(show.stdout).unwrap();
        assert!(
            show_txt.contains(&format!("commit {latest_oid}")),
            "show header missing oid: {show_txt:?}"
        );
        assert!(show_txt.contains("rename and edit"));
        assert!(show_txt.contains("+beta-edited"));
    }
}
