# Contract: UI & App 連携（単位 #23）

## 1. 新規コマンド（`crates/ui/src/command.rs`）

`Command::ALL` は 60 → 68 件へ拡張する。

| コマンド | 内部名 | 有効条件（`is_enabled`） |
| -- | -- | -- |
| `ViewSourceControl` | `view.source_control` | 常に有効 |
| `ViewExplorer` | `view.explorer` | 常に有効 |
| `GitStageFile` | `git.stage_file` | `cx.has_tabs` |
| `GitUnstageFile` | `git.unstage_file` | `cx.has_tabs` |
| `GitStageAll` | `git.stage_all` | `cx.workspace_open` |
| `GitUnstageAll` | `git.unstage_all` | `cx.workspace_open` |
| `GitCommit` | `git.commit` | `cx.workspace_open` |
| `GitSwitchBranch` | `git.switch_branch` | `cx.workspace_open` |

## 2. キーボードショートカット（`crates/ui/src/keymap.rs`）

| キー | コマンド | 対象（Scope） |
| -- | -- | -- |
| `Ctrl+Shift+G` | `ViewSourceControl` | `EditorOrTree`（ターミナル・専用ウィンドウではシェルへ渡す） |
| `Ctrl+Shift+E` | `ViewExplorer` | `EditorOrTree` |
| `Ctrl+Shift+B` | `GitSwitchBranch` | `EditorOrTree` |

## 3. メニュー構成（`crates/ui/src/keymap.rs`）

- **［表示(V)］**（9 項目、区切り線 `[3, 6]`）：
  - `ファイルツリー(T)` `Ctrl+B` ／ `ソース管理(G)` `Ctrl+Shift+G` ／ `ターミナル(M)` `Ctrl+@` ／ `──` ／ `次のタブ(N)` ／ `前のタブ(P)` ／ `──` ／ `次の領域へ(F)` ／ `前の領域へ(B)`
- **［Git(G)］**（21 項目、区切り線 `[3, 9, 13, 19]`）：
  - `ソース管理を表示(S)` `Ctrl+Shift+G` ／ `ブランチの切替／作成(B)...` `Ctrl+Shift+B` ／ `状態の更新(R)` ／ `──` ／ `このファイルをステージ(A)` ／ `このファイルをアンステージ(U)` ／ `すべての変更をステージ(E)` ／ `すべての変更をアンステージ(L)` ／ `コミット(M)...` ／ `──` ／ `差分を表示(D)` `Ctrl+Shift+D` ／ `次の変更箇所へ移動(N)` `Alt+F5` ／ `前の変更箇所へ移動(P)` `Shift+Alt+F5` ／ `──` ／ `次のコンフリクトへ移動(C)` `Alt+F7` ／ `前のコンフリクトへ移動(V)` `Shift+Alt+F7` ／ `現在の変更を採用(1)` ／ `取り込む変更を採用(2)` ／ `両方の変更を採用(3)` ／ `──` ／ `このファイルの変更を破棄(X)...`
- **ターミナル専用ウィンドウ（SCR-019）**：［ターミナル(T)］のみ不変。

## 4. メッセージ・ダイアログ（`crates/ui/src/messages.rs`）

| ID | 種別 | tag | 文言 |
| -- | -- | --: | -- |
| `E-404` | エラー（SCR-018） | 24 | コミットを作成できませんでした。／{原因分類文} |
| `E-405` | エラー（SCR-018） | 25 | ブランチを切り替え／作成できませんでした。／{原因分類文} |
| `E-406` | エラー（SCR-018） | 26 | 変更のステージ／アンステージに失敗しました。／{原因分類文} |
| `I-414` | 情報（5 秒） | — | コミットメッセージを入力してください。 |
| `I-415` | 情報（5 秒） | — | ステージ済みの変更がありません。先に変更をステージしてください。 |
| `I-416` | 情報（5 秒） | — | 未解決のコンフリクトがあるためコミットできません。 |
| `I-417` | 情報（5 秒） | — | コミットを作成しました。 |
| `I-418` | 情報（5 秒） | — | ブランチ「{name}」へ切り替えました。 |
| `I-419` | 情報（5 秒） | — | 新しいブランチ「{name}」を作成して切り替えました。 |
| `I-420` | 情報（5 秒） | — | このファイルはステージ／アンステージの対象外です。 |
| `I-421` | 情報（5 秒） | — | 現在別の Git 操作を実行中です。完了までお待ちください。 |
| `I-422` | 情報（5 秒） | — | 対象の変更はありません。 |

## 5. `SourceControlView` コンテキストメニュー（`PopupOwner::SourceControl`）

- 項目（ID 1〜6、エントリの状態に応じて有効／無効）：
  1. `差分を表示(D)`（追跡済み変更行で有効）
  2. `ファイルを開く(O)`（削除・ディレクトリ以外で有効）
  3. `ステージ(S)`（`Unstaged`・`Conflict` で有効）
  4. `アンステージ(U)`（`Staged` で有効）
  5. `変更を破棄(X)...`（`Unstaged` かつ `tracked_in_head` で有効）

## 6. App 結合動作契約（`controller/tests/git_tests.rs`）

- 起動時は `SidebarMode::Explorer`・`source_control.is_none()`・`branch_picker.is_none()`・`runner_calls == 0`。
- `ViewSourceControl` で遅延生成・表示・フォーカス、`ViewExplorer` でツリーへ復帰。
- パネル上のステージ／アンステージ／一括操作／コミット／ブランチ切替・作成が `Lane::Git` 経由で非同期完結し、書き込み中は二重実行を `I-421` で排他する。
- コミット成功時のみ入力欄クリア＋状態更新＋`I-417`、失敗時は入力保持＋`E-404`。
- ブランチ切替成功時は全仮想差分タブを自動クローズ＋状態更新＋`I-418`/`I-419`、失敗時は `E-405` でタブ・ファイル不変。
- ステータスバーの Git 表示クリックで `GitSwitchBranch` が起動する。
- ワークスペース切替でソース管理入力・変更一覧・ブランチオーバーレイ・進行中操作がリセットされる。
