# Contract: `ulide-platform` / `ulide-platform-win32` Git 実行拡張（単位 #22）

**Modules**: `crates/platform/src/git.rs`, `crates/platform-win32/src/git.rs`, `crates/platform/src/fake.rs`

## 1. `GitOp` 拡張（`ulide-platform::git`）

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitOp {
    RevParse,
    Status,
    DiffHead { repo_rel: String },
    DiffUnifiedHead { repo_rel: String },
    DiscardFile { repo_rel: String },
}
```

- 任意コマンド文字列を受け取らない閉じた enum 設計を維持する。

## 2. `Win32GitRunner` の引数構築・安全性契約

- 全操作共通プレフィックス（`SAFE_PREFIX_ARGS`）：
  `--no-optional-locks`, `-c`, `core.fsmonitor=false`, `-c`, `core.pager=cat`, `-c`, `diff.external=`, `-c`, `core.quotePath=false`
- 全操作共通環境変数：`GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`
- **新規バリアントの引数と出力上限**：
  - `GitOp::DiffUnifiedHead { repo_rel }`：
    - 引数：`<SAFE_PREFIX_ARGS> diff --no-ext-diff --no-color --unified=3 HEAD -- <repo_rel>`
    - 出力上限：`CAP_DIFF_HEAD`（4 MiB）
    - パス検証：`validate_repo_rel(&repo_rel)`（空・NUL・先頭 `/` or `\`・`:`・`..` 要素を拒否）
  - `GitOp::DiscardFile { repo_rel }`：
    - 引数：`<SAFE_PREFIX_ARGS> -c core.hooksPath=NUL checkout HEAD -- <repo_rel>`（Windows でディレクトリとして存在し得ない予約デバイス名 `NUL` を `core.hooksPath` に上書き指定してリポジトリ内・設定由来の任意フック実行を抑止し、実 `git.exe` テスト GP07 で固定）
    - 出力上限：`CAP_REV_PARSE`（64 KiB）
    - パス検証：`validate_repo_rel(&repo_rel)` を必須とし、違反時はプロセスを起動せず `Err(GitError::Failed(ERROR_INVALID_PARAMETER))` を返す。
- **プロセス管理**：
  - 従来どおり `CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT`、`PROC_THREAD_ATTRIBUTE_HANDLE_LIST` によるハンドル限定、`Job::kill_on_close()`、タイムアウト 5 秒＋50 ms 刻みキャンセル監視をすべて適用。

## 3. `FakeGitRunner` 契約（`crates/platform/src/fake.rs`）

- 既存の `FakeGitRunner` で `DiffUnifiedHead` と `DiscardFile` に対しても応答設定・呼び出し履歴記録・副作用フック（テスト用ファイル復元等）を行えるようにする。

## 4. `Win32GitRunner` 実 `git` テスト（GP06〜GP08）

| ID | 検証内容 |
|---|---|
| GP06 | 実リポジトリで `DiffUnifiedHead` が `--unified=3` のユニファイド差分を返し、バイナリ・変更なしでも安全終了する |
| GP07 | 実リポジトリで `DiscardFile` が作業ツリーおよびステージ済み変更を HEAD の内容に復元し、子プロセスを残さない |
| GP08 | `validate_repo_rel` が `../escape`・`a/../b`・`/abs`・`C:foo`・NUL 含むパス・空文字をプロセス起動前に拒否し、`--` で先頭 `-` ファイル名を安全に扱う |
