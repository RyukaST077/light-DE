# Contract: `ulide-platform` / `ulide-platform-win32` Git 拡張（単位 #24）

## 1. `platform::git::GitOp` 追加（11 バリアント）

| バリアント | 実行コマンド（`SAFE_PREFIX_ARGS` の後） | 出力上限 | `merge_stderr` | 入力検証 |
| -- | -- | --: | -- | -- |
| `Fetch` | `-c core.hooksPath=NUL -c credential.interactive=never fetch` | 64 KiB | `true` | なし |
| `Pull` | `-c core.hooksPath=NUL -c credential.interactive=never pull --ff-only` | 64 KiB | `true` | なし |
| `Push` | `-c core.hooksPath=NUL -c credential.interactive=never push` | 64 KiB | `true` | なし |
| `ListStashes` | `stash list --format=%gd%x09%ci%x09%gs` | 256 KiB | `false` | なし |
| `StashPush { message }` | `-c core.hooksPath=NUL stash push [-m <trimmed>]` | 64 KiB | `true` | `message`: `None` または `validate_stash_message` |
| `StashApply { stash_ref }` | `-c core.hooksPath=NUL stash apply <stash_ref>` | 64 KiB | `true` | `validate_stash_ref` |
| `StashPop { stash_ref }` | `-c core.hooksPath=NUL stash pop <stash_ref>` | 64 KiB | `true` | `validate_stash_ref` |
| `StashDrop { stash_ref }` | `-c core.hooksPath=NUL stash drop <stash_ref>` | 64 KiB | `true` | `validate_stash_ref` |
| `FileLog { repo_rel }` | `log --follow --max-count=100 --date=short --format=%H%x09%h%x09%ad%x09%an%x09%s -- <repo_rel>` | 256 KiB | `false` | `validate_repo_rel` |
| `Blame { repo_rel }` | `blame --porcelain -- <repo_rel>` | 4 MiB | `false` | `validate_repo_rel` |
| `ShowCommitDiff { oid, repo_rel }` | `show --no-ext-diff --no-color --unified=3 --format=medium <oid> -- <repo_rel>` | 4 MiB | `false` | `validate_commit_oid` & `validate_repo_rel` |

## 2. 安全保証（GP15〜GP22）

- **GP15**: `Fetch` / `Pull` / `Push` のコマンドラインに `-c core.hooksPath=NUL` と `-c credential.interactive=never` が必ず含まれ、`--force` を含まない。
- **GP16**: `Pull` は必ず `--ff-only` を含む。
- **GP17**: `StashApply` / `StashPop` / `StashDrop` は `stash@{<digits>}` 以外（`-p`, `--index`, `HEAD`, `stash@{0} && calc` 等）を `ERROR_INVALID_PARAMETER` でプロセス起動前に拒否する。
- **GP18**: `StashPush` は改行・NUL・500 文字超のメッセージを拒否し、空メッセージ時は `-m` を省略する。
- **GP19**: `ShowCommitDiff` は `7..=40` 桁 ASCII 16 進数以外（`-p`, `--exec=...`, `HEAD~1` 等）および不正 `repo_rel` をプロセス起動前に拒否する。
- **GP20**: 実 `git` ローカル bare リモートに対して `Fetch` / `Pull` / `Push` が成功し、分岐時の `Pull` が非破壊で失敗する。
- **GP21**: 実 `git` リポジトリで `StashPush` → `ListStashes` → `StashApply` → `StashPop` → `StashDrop` が動作する。
- **GP22**: 実 `git` リポジトリで `FileLog`（リネーム含む）・`Blame`（コミット済み＋未コミット行）・`ShowCommitDiff` が動作する。

## 3. `platform::fake::FakeGitRunner`

上記 11 バリアントを既存の応答登録マップで完全にモック可能にする。
