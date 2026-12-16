# Contract: `ulide-platform::git` & `ulide-platform-win32::git`

**Feature**: `specs/021-git-status-indicators`

## 1. Platform Trait（`crates/platform/src/git.rs`）

```rust
/// 許可された読み取り専用の Git 操作のみ（任意コマンド実行の口を作らない：FR-003、ASM-031）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOp {
    /// `rev-parse --show-toplevel --git-dir --show-prefix`
    RevParse,
    /// `status --porcelain=v2 --branch --ignored=matching -unormal -z`
    Status,
    /// `diff --no-color --no-ext-diff --no-textconv --unified=0 HEAD -- <repo_rel>`
    DiffHead { repo_rel: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitOutput {
    pub exit_code: u32,
    pub stdout: Vec<u8>,
    pub truncated: bool,
}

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

pub trait GitRunner: Send + Sync {
    fn run(
        &self,
        cwd: &Path,
        op: &GitOp,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<GitOutput, GitError>;
}
```

## 2. Win32 実装仕様（`crates/platform-win32/src/git.rs`）

- **GP01（安全な実行ファイル探索）**:
  - `PATH` 環境変数の各ディレクトリから `git.exe` の存在を確認する（カレントディレクトリは探索しない）。
  - 見つからない場合は `Err(GitError::NotInstalled)` を返し、プロセスを起動しない。
- **GP02（安全な固定引数と環境変数）**:
  - 常に先頭へ `--no-optional-locks -c core.fsmonitor=false -c core.pager=cat -c diff.external= -c core.quotePath=false` を付与する。
  - `DiffHead` の `<repo_rel>` は必ず `--` の後ろに引用符エスケープして渡す（先頭 `-` のファイル名をオプションとして誤解釈させない）。
  - 環境変数ブロックは現在プロセスの環境を引き継ぎ、`GIT_TERMINAL_PROMPT=0` と `GIT_OPTIONAL_LOCKS=0` を上書き追加する。
- **GP03（非表示起動＋Job Object 終了保証）**:
  - `CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT` で起動し、即座に `Job::kill_on_close()` へ割り当ててから `ResumeThread` する。
  - `stdout` は匿名パイプの書き込み端を継承（`bInheritHandle = true`、読み取り端は `SetHandleInformation(..., HANDLE_FLAG_INHERIT, 0)` で非継承）。`stdin` / `stderr` は `NUL` デバイスへ接続。
- **GP04（出力上限・タイムアウト・キャンセル）**:
  - 出力上限：`Status` = 8 MiB、`DiffHead` = 4 MiB、`RevParse` = 64 KiB。上限到達時は `truncated = true` とし読み捨てまたは終了。
  - 読み取り・終了待ちは `timeout`（既定 5 秒）と `cancel.load(Ordering::Relaxed)` を監視（パイプ読み取りスレッドまたは非同期ポーリング間隔 20 ms ではなく、別スレッドでパイプ読み込み＋メイン待機スレッドで `WaitForSingleObject` 50 ms 刻みでタイムアウト・キャンセル監視 → 超過時に `job.terminate(1)` して即パイプ EOF で終了）。※アイドル時は一切動かない。
  - プロセス終了・タイムアウト・キャンセル後は必ず `job` と全ハンドルを閉じ、子プロセス残存 0 個を保証する。
- **GP05（`no_exec.rs` / `scan-rules.toml` 整合）**:
  - `crates/app/tests/no_exec.rs` の `SOURCES` と `ALLOWED` に `platform-win32/src/git.rs`（`CreateProcess` の出現回数厳格一致）を追加。
  - `xtask/scan-rules.toml` の `[rules.process-exec].allow` に `crates/platform-win32/src/git.rs` を追加。

## 3. Fake 実装（`crates/platform/src/fake.rs`）

- `FakeGitRunner` を提供し、呼び出し履歴（`(cwd, op)`）の記録、登録済み応答の返却、`NotInstalled`・`TimedOut`・遅延応答のシミュレーションを GUI なしテストで検証可能にする。
