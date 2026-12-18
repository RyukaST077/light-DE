# Contract: Platform Git 実行層（単位 #23、GP09〜GP14）

## 1. `GitOp` 拡張（`crates/platform/src/git.rs`）

既存の閉じた enum `GitOp` に以下を追加する（任意コマンド・任意引数の口は作らない）：

| バリアント | 生成されるコマンド引数（`SAFE_PREFIX_ARGS` の直後） | 出力上限 | stderr 合流 |
| -- | -- | --: | -- |
| `DiffUnifiedStaged { repo_rel }` | `diff --no-ext-diff --no-color --unified=3 --cached -- <repo_rel>` | 4 MiB | なし（NUL） |
| `DiffUnifiedUnstaged { repo_rel }` | `diff --no-ext-diff --no-color --unified=3 -- <repo_rel>` | 4 MiB | なし（NUL） |
| `DiscardWorktree { repo_rel }` | `-c core.hooksPath=NUL checkout -- <repo_rel>`（パネル「変更」セクションからの作業ツリー破棄：A-001） | 64 KiB | あり（`pipe_write`） |
| `StageFile { repo_rel }` | `-c core.hooksPath=NUL add -- <repo_rel>` | 64 KiB | あり（`pipe_write`） |
| `StageAll { scope_rel }` | `-c core.hooksPath=NUL add -A`（`Some(s)` 時は末尾に ` -- <s>`） | 64 KiB | あり（`pipe_write`） |
| `UnstageFile { repo_rel, initial: false }` | `-c core.hooksPath=NUL reset HEAD -- <repo_rel>` | 64 KiB | あり（`pipe_write`） |
| `UnstageFile { repo_rel, initial: true }` | `-c core.hooksPath=NUL rm --cached -- <repo_rel>` | 64 KiB | あり（`pipe_write`） |
| `UnstageAll { scope_rel, initial: false }` | `-c core.hooksPath=NUL reset HEAD`（`Some(s)` 時は ` -- <s>`） | 64 KiB | あり（`pipe_write`） |
| `UnstageAll { scope_rel, initial: true }` | `-c core.hooksPath=NUL rm --cached -r -- <scope_rel or ".">` | 64 KiB | あり（`pipe_write`） |
| `Commit { message }` | `-c core.hooksPath=NUL -c core.editor=true -c commit.gpgsign=false commit --no-edit -m <message>` | 64 KiB | あり（`pipe_write`） |
| `ListBranches` | `for-each-ref --format=%(HEAD)%09%(refname:short) refs/heads` | 256 KiB | なし（NUL） |
| `SwitchBranch { name }` | `-c core.hooksPath=NUL checkout <name>` | 64 KiB | あり（`pipe_write`） |
| `CreateBranch { name }` | `-c core.hooksPath=NUL checkout -b <name>` | 64 KiB | あり（`pipe_write`） |

## 2. 入力検証・安全テスト契約（GP09〜GP14、`crates/platform-win32/src/git.rs`）

| ID | 検証内容 |
| -- | -- |
| GP09 | `StageFile` / `StageAll` / `UnstageFile` / `UnstageAll` / `DiffUnifiedStaged` / `DiffUnifiedUnstaged` のコマンドライン引数検証（`SAFE_PREFIX_ARGS`・`-c core.hooksPath=NUL`・`--`・引用符エスケープ・初期コミット時 `rm --cached`） |
| GP10 | `Commit` のコマンドライン引数検証（`-c core.hooksPath=NUL -c core.editor=true -c commit.gpgsign=false commit --no-edit -m <msg>`、日本語・空白・引用符・先頭 `-` メッセージの往復、`""` / 空白のみ / `\n` / `\r` / `\0` / 501 文字の拒否） |
| GP11 | `ListBranches` / `SwitchBranch` / `CreateBranch` のコマンドライン引数検証および `validate_branch_name` 違反（`-f`, `--`, `..`, 空白, NUL, `.lock` 等）の拒否 |
| GP12 | `StageFile` / `StageAll` / `UnstageFile` / `UnstageAll` の不正パス（`../x`, `/abs`, `C:x`, 空, NUL）拒否 |
| GP13 | 実 `git` リポジトリでの統合検証：ステージ → ステージ差分取得 → アンステージ（通常・初期コミット前両方）→ コミット作成（フックが置かれていても実行されないこと）→ `ListBranches` → `CreateBranch` → `SwitchBranch` |
| GP14 | 失敗時の `stderr` 合流取得：`user.name` 未設定での `Commit` 失敗および未コミット競合での `SwitchBranch` 失敗で非 0 終了コード＋原因判定可能な出力が得られ、作業ファイルが破壊されないこと |

## 3. `FakeGitRunner`（`crates/platform/src/fake.rs`）

- 全新 `GitOp` バリアントを既存のキュー／応答マップでモック可能にし、呼び出し履歴（`calls()`）へ記録する。
