# Contract: `ulide-ui` / `ulide-app` 差分ビュー・コンフリクト補助・変更破棄（単位 #22）

**Modules**: `crates/ui/src/{command,keymap,messages,theme,editor_view,shell/menu}.rs`, `crates/app/src/{git_flow,workers,controller,file_flow,workspace_flow}.rs`

## 1. コマンド・ショートカット・メニュー契約

### 新規 `Command`（7 件、`Command::ALL` 53 → 60）
| Variant | 内部名 | ショートカット | スコープ | 有効条件（`CommandContext`） |
|---|---|---|---|---|
| `GitShowDiff` | `"git.show_diff"` | `Ctrl+Shift+D` | `EditorOrTree` | `has_tabs` |
| `GitNextConflict` | `"git.next_conflict"` | `Alt+F7` | `EditorOrTree` | `has_tabs` |
| `GitPrevConflict` | `"git.prev_conflict"` | `Shift+Alt+F7` | `EditorOrTree` | `has_tabs` |
| `GitAcceptCurrent` | `"git.accept_current"` | なし | `EditorOrTree` | `has_tabs` |
| `GitAcceptIncoming` | `"git.accept_incoming"` | なし | `EditorOrTree` | `has_tabs` |
| `GitAcceptBoth` | `"git.accept_both"` | なし | `EditorOrTree` | `has_tabs` |
| `GitDiscardFile` | `"git.discard_file"` | なし | `EditorOrTree` | `has_tabs` |

- `CommandContext` に `pub active_is_diff: bool` を追加し、`active_is_diff == true` のとき `Command::Save` / `Command::SaveAs` を無効（`is_enabled == false`）にする。
- ターミナル専用のウィンドウ（SCR-019）には［Git(G)］メニューを追加せず、上記ショートカットもシェルへ透過する（既存 `Scope::EditorOrTree` 規則どおり）。

### ［Git(G)］メニュー（13 項目：コマンド 10 ＋ セパレータ 3）
1. `状態の更新(R)` (`R`, `GitRefresh`)
2. ──
3. `差分を表示(D)` (`D`, `Ctrl+Shift+D`, `GitShowDiff`)
4. `次の変更箇所へ移動(N)` (`N`, `Alt+F5`, `GitNextChange`)
5. `前の変更箇所へ移動(P)` (`P`, `Shift+Alt+F5`, `GitPrevChange`)
6. ──
7. `次のコンフリクトへ移動(C)` (`C`, `Alt+F7`, `GitNextConflict`)
8. `前のコンフリクトへ移動(V)` (`V`, `Shift+Alt+F7`, `GitPrevConflict`)
9. `現在の変更を採用(1)` (`1`, `GitAcceptCurrent`)
10. `取り込む変更を採用(2)` (`2`, `GitAcceptIncoming`)
11. `両方の変更を採用(3)` (`3`, `GitAcceptBoth`)
12. ──
13. `このファイルの変更を破棄(X)...` (`X`, `GitDiscardFile`)

## 2. メッセージ・ダイアログ契約（`ulide-ui::messages`）

- ダイアログ Tag：`GIT_DISCARD_CONFIRM_TAG: u32 = 22`、`GIT_DISCARD_ERROR_TAG: u32 = 23`
- ボタン ID：`BTN_GIT_DISCARD: u32 = 151`（既存 `BTN_CANCEL = 103` を再利用）
- **確認ダイアログ `C-011`**：
  - `TaskIcon::Warning`
  - 主文：`「{name}」の変更を破棄しますか？`
  - 補足：`変更は HEAD の状態に戻り、元に戻せません。`（未保存編集がある場合は改行して `保存されていない編集も失われます。` を追記）
  - ボタン：`[(BTN_GIT_DISCARD, "変更を破棄(&D)"), (BTN_CANCEL, "キャンセル")]`
  - 既定ボタン：`BTN_CANCEL`、`on_cancel: Some(BTN_CANCEL)`
- **エラーダイアログ `E-403`**：
  - `TaskIcon::Error`
  - 主文：`「{name}」の変更を破棄できませんでした。`
  - 補足：`Git の実行に失敗したか、タイムアウトしました。ファイルの状態を確認してください。`
- **情報通知（5 秒、ステータスバー）**：
  - `I-405`：`このファイルに HEAD との差分はありません。`
  - `I-406`：`保存済みの内容と HEAD の差分を表示しています（未保存の変更は含まれません）。`
  - `I-407`：`バイナリファイルまたは大容量ファイルのため差分を表示できません。`
  - `I-408`：`このファイルにコンフリクトはありません。`
  - `I-409`：`コンフリクト箇所の中にカーソルを置いてから実行してください。`
  - `I-410`：`このファイルは変更破棄の対象外です（HEAD に存在する追跡済み変更ファイルのみ破棄できます）。`
  - `I-411`：`「{name}」の変更を破棄しました。`
  - `I-412`：`差分を取得できませんでした（タイムアウトまたはエラー）。`
  - `I-413`：`このファイルは差分表示の対象外です（Git 管理下の追跡済みファイルを開いてください）。`

## 3. 配色・描画契約（`theme.rs`, `editor_view.rs`）

- `Theme` に 7 トークンを追加（`git_diff_add_bg`, `git_diff_del_bg`, `git_diff_hunk_bg`, `git_conflict_current_bg`, `git_conflict_incoming_bg`, `git_conflict_base_bg`, `git_conflict_marker_bg`）。
- `EditorView::paint_with_git` へ `diff_lines: Option<&[DiffLineKind]>` および `conflicts: &[ConflictBlock]` を渡し、表示行範囲 `top_line..end_line` のみ背景色・差分行テキスト色を適用する。
  - 差分タブ時：構文ハイライトの代わりに `DiffLineKind` に応じたテキスト色（`Added`→`git_added`, `Deleted`→`git_deleted`, `Hunk`→`git_gutter_modified`, `Header`→`git_ignored`, `Context`→`text`）と行背景色（`Added`→`git_diff_add_bg`, `Deleted`→`git_diff_del_bg`, `Hunk`→`git_diff_hunk_bg`）を描画する。ガター差分印は差分タブでは描かない。
  - 通常タブかつ `git.status = true` 時：コンフリクト行に `ConflictRowKind` に応じた背景色を描画する（現在行の `current_line` よりコンフリクト背景を優先し、選択範囲 `selection` と検索一致 `find_match_bg(row_bg)` は通常どおり重ねて描画する）。

## 4. App 連携契約（`workers.rs`, `git_flow.rs`, `controller.rs`）

- `Job::GitDiffUnified { req, repo_gen, repo_root, repo_rel, source_path, warn_unsaved, cancel }` → `Notify::GitDiffUnified { req, repo_gen, source_path, repo_rel, warn_unsaved, result: Result<UnifiedDiff, GitError> }`
- `Job::GitDiscard { req, repo_gen, tab_id, repo_root, repo_rel, path, cancel }` → `Notify::GitDiscard { req, repo_gen, tab_id, path, result: Result<Box<Loaded>, GitError> }`（ワーカー内で `DiscardFile` 成功直後に `fileio::load` 相当で最新ファイル＋`Baseline` を読み込んで返す）
- `Alt+F5` / `Shift+Alt+F5`：アクティブタブが仮想差分タブのときは `diff_view.hunk_lines` に対して `jump_line_list` で移動し、通常タブのときは従来どおりガター差分ハンクへ移動する。
- `WatchFlow` 連携：`git_flow.is_discarding(tab_id)` が真のタブに対する外部変更通知は破棄完了まで抑制し、C-010 競合バーの誤表示を防ぐ。
- ワークスペース切替時：開いている全差分タブを閉じ、進行中の差分取得／破棄をキャンセルし、コンフリクトキャッシュを再評価する。
