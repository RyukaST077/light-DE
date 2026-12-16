# Contract: UI & App 連携（`ulide-ui` / `ulide-app`）

**Feature**: `specs/021-git-status-indicators`

## 1. コマンド・メニュー・ショートカット（`ui/src/command.rs`, `keymap.rs`, `shell.rs`）

| Command | ラベル（メニュー［Git(G)］） | ショートカット | スコープ | 有効条件（`is_enabled`） |
|---|---|---|---|---|
| `Command::GitRefresh` | `状態の更新(R)` | — | — | `ctx.workspace_open` |
| `Command::GitNextChange` | `次の変更箇所へ移動(N)` | `Alt+F5` | `EditorOrTree` | `ctx.has_tabs` |
| `Command::GitPrevChange` | `前の変更箇所へ移動(P)` | `Shift+Alt+F5` | `EditorOrTree` | `ctx.has_tabs` |

- `MENUS` は 6 要素：`ファイル(F)` / `編集(E)` / `ワークスペース(W)` / `表示(V)` / `ターミナル(T)` / `Git(G)`。
- `TERM_WINDOW_MENUS` は変更しない（専用ウィンドウでは `Alt+G`・`Alt+F5`・`Shift+Alt+F5` を IDE が奪わずシェルへ渡す：FR-016）。

## 2. 通知メッセージ（`ui/src/messages.rs`）

| ID | 文言 | 種別 | 発生契機 |
|---|---|---|---|
| `I-401` | `Git が見つからないため、Git の状態を表示できません。` | 情報（5 秒） | 手動で「状態の更新」を実行し `NotInstalled` だったとき |
| `I-402` | `このファイルに変更箇所はありません。` | 情報（5 秒） | 「次／前の変更箇所へ移動」でハンクが 0 件のとき |
| `I-403` | `設定（git.status）で Git の状態表示が無効になっています。` | 情報（5 秒） | `git.status = false` の状態で手動「状態の更新」を実行したとき |
| `I-404` | `開いているフォルダは Git リポジトリではありません。` | 情報（5 秒） | 非 Git フォルダで手動「状態の更新」を実行したとき |

※自動取得時（ワークスペースを開いた直後等）は、非 Git・未導入・無効のいずれでも通知もダイアログも出さない（FR-005）。

## 3. 描画契約

### 3.1 ステータスバー（`shell.rs`）
- `Shell::set_status_git(&mut self, git: StatusGit) -> Option<RectDip>`：変化時のみステータスバー矩形を無効化。
- 左端に `git.text` を描画。通知（`self.notice`）が無いときは右端項目との空き幅に `fit_text` で描画。
- 通知があるときは、空き幅の 40% 以内で Git 表示＋`STATUS_GAP` が収まる場合のみ併記し、収まらない場合は通知を優先して Git 表示を一時省略する。

### 3.2 ファイルツリー（`tree_view.rs`）
- 各行の描画時、`RepoStatus` があればワークスペース相対パスから状態を取得：
  - ファイル行：`Conflict` (`C`, `git_deleted`), `Modified` (`M`, `git_modified`), `Added` (`A`, `git_added`), `Renamed` (`R`, `git_modified`), `Untracked` (`U`, `git_added`), `Ignored` (バッジなし, `git_ignored`)。
  - フォルダ行（ルート除く）：`Conflict` (`C`, `git_deleted`), `Changed` (`●`, `git_modified`), `Untracked` (`U`, `git_added`), `Ignored` (バッジなし, `git_ignored`)。
- バッジがある行は、右端（スクロールバー左端 − 4 DIP）にバッジを描画し、名前テキストの最大幅をバッジ幅＋4 DIP 分だけ縮めて重なりを防ぐ。
- 選択行・編集中行・削除中行・読み取り不可行の視認性と既存操作を壊さない。

### 3.3 エディタガター（`editor_view.rs`）
- `gutter_w` は変更しない。
- 各表示行の描画時（行番号描画の直後、本文クリップ領域の左側）：
  - `Added` 行：`x = rect.x + g.gutter_w - 4.0`, `w = 3.0`, `h = m.line_h`, 色 `theme.git_added`
  - `Modified` 行：同矩形、色 `theme.git_gutter_modified`
  - `Deleted` 境界：`start == 0` なら 0 行目の上端（`y`）、`start == line + 1` なら `line` 行目の下端（`y + m.line_h - 3.0`）に `x = rect.x + g.gutter_w - 6.0`, `w = 5.0`, `h = 3.0`, 色 `theme.git_deleted`
- 非表示行はループに入らず描画しない（CON-004）。

## 4. App 結合契約（`app/src/git_flow.rs`, `controller.rs`）

- 起動時（`AppState::new`・最初の描画）：`GitRunner::run` 呼び出し回数 **0 回**。
- ワークスペース開く（`git_status == true`）：`Lane::Git` へ `GitStatus` ジョブを 1 回送信。
- 結果受信（`Notify::GitStatus`）：世代一致なら反映し、ステータスバー・ツリーを無効化。リポジトリが検出され、かつアクティブタブが `needs_diff == true` なら `GitDiff` ジョブを送信。サブフォルダ等で `git_dir` がワークスペース外なら補助監視を登録。
- ファイル保存・ツリー操作・監視通知（WS 内変更 or `.git` 主要状態パス）：`TIMER_GIT_REFRESH`（200 ms ワンショット）をセット／再セット。発火時に更新実行（実行中なら `pending = true`）。
- タブ切替・ファイル読込完了：キャッシュ済みハンクが最新世代と一致していれば即表示、無ければ（かつ `needs_diff == true` なら）`GitDiff` を送信。
- `GitNextChange` / `GitPrevChange`：アクティブタブのハンクから `jump_target` を求め、カーソル移動＋スクロール＋無効化。0 件なら `I-402` を 5 秒表示。
- IDE 終了：進行中のキャンセルフラグを `true` にし、`Workers::shutdown` で確実に停止。
