# Contract: Perf & E2E（単位 #23、E387〜E398）

## 1. `GitProbe` 拡張（`crates/platform/src/ui.rs`・`crates/platform-win32/src/perf.rs`・`crates/perf/src/probe.rs`）

パス・ファイル本文・コミット本文を含めず、状態・件数・回数・矩形のみを JSON 出力する（原則 V）：

- `sidebar_sc` (bool)
- `sc_focused` (bool)
- `sc_input_focused` (bool)
- `staged_count` (usize)
- `unstaged_count` (usize)
- `conflict_count` (usize)
- `commit_chars` (usize)
- `commits_completed` (u64)
- `stage_ops_completed` (u64)
- `branch_switches_completed` (u64)
- `branch_picker_open` (bool)
- `branch_picker_count` (usize)
- `branch_picker_can_create` (bool)
- `branch_picker_invalid` (bool)
- `status_git_rect` (`[x, y, w, h]`)

## 2. E2E シナリオ（`crates/perf/src/e2e_git.rs`：E387〜E398、計 40 件）

| ID | 検証対象 | 主な確認内容 |
| -- | -- | -- |
| E387 | US1：パネル表示・切替・グループ別件数 | `Ctrl+Shift+G` でソース管理パネル表示＆フォーカス、`staged_count`/`unstaged_count`/`conflict_count` の一致、`Ctrl+Shift+E` でファイルツリーへ復帰、`Ctrl+B` で開閉 |
| E388 | US1：非 Git／無効時の案内表示 | 非 Git フォルダおよび `git.status = false` で `Ctrl+Shift+G` を開いてもエラーダイアログが出ず、案内表示のみで安定動作 |
| E389 | US1：パネルからのステージ差分・作業差分・元ファイル表示 | `MM` ファイルで「ステージ済みの変更」からステージ差分タブ（`（ステージ差分）`）、「変更」から作業差分タブ（`（作業差分）`）が併存し、`O` キーで元ファイルが開ける |
| E390 | US2：ファイル単位ステージ／アンステージ | パネルで `Space` による個別ステージ・個別アンステージを実行し、`staged_count`/`unstaged_count` と実 `git status` が一致する |
| E391 | US2：一括ステージ／アンステージ・初期コミット前・メニュー単体操作 | 一括ステージ・一括アンステージ（初期コミット前 unborn HEAD の `rm --cached` 含む）および［Git(G)］メニューからのアクティブファイルステージ／アンステージ |
| E392 | US2：パネルからの変更破棄確認（キャンセル＋承認） | パネル「変更」セクションで追跡済みファイルに `Delete` → `C-011` 確認ダイアログ、`Esc` キャンセルで不変、再実行承認で HEAD 復元＆一覧から消去；未追跡ではダイアログなしで `I-410` |
| E393 | US3：コミット作成（日本語含む）と自動同期 | 変更をステージ → パネルでコミットメッセージ入力 → `Ctrl+Enter` でコミット実行 → `commits_completed == 1`・`commit_chars == 0`・`dirty_count == 0`・`I-417`・実 `git log -1` メッセージ一致 |
| E394 | US3：コミット事前検証（空・ステージ 0 件・コンフリクト中） | 空メッセージ→`I-414`、ステージ 0 件→`I-415`（入力保持）、マージコンフリクト中→`I-416` |
| E395 | US3：コミット失敗時（`user.name` 未設定）のエラー表示と入力保持 | 作成者未設定リポジトリでコミット → `E-404` ダイアログ表示、`Esc` 後も入力メッセージとステージ状態が保持される |
| E396 | US4：ブランチ一覧・絞り込み・既存ブランチ切替・ステータスバークリック | ステータスバーの `status_git_rect` クリックでオーバーレイが開き、絞り込み→`Enter` で別ブランチへ切替、`branch_switches_completed == 1`・開いていた差分タブ自動クローズ・`I-418` |
| E397 | US4：新規ブランチ作成・不正名拒否・競合切替失敗の非破壊保護 | `Ctrl+Shift+B` で不正名（`bad..name`）は `branch_picker_invalid == true`・作成不可、有効名（`feature/e2e-new`）で新規作成＋切替（`I-419`）、未コミット競合時は `E-405` で非破壊維持 |
| E398 | 共通：テーマ切替・ワークスペース切替・専用ウィンドウ非波及・残存プロセス 0 | ダークテーマでパネル＆オーバーレイが正しく描画され、ワークスペース切替で入力＆オーバーレイがリセット、ターミナル専用ウィンドウへ非波及、終了 4 秒後の残存子プロセス 0 |

## 3. 性能・サイズ検証（`ulide-perf gitperf`・`run --kind auto --quick`）

- ベースライン：`target/ulide-perf/baseline-unit23-ulide.exe`（単位 #22 Release ビルド `2,732,032 B`）。
- 合格基準：
  - `GP1`〜`GP5`：既存基準すべて PASS（起動・非 Git アイドル・入力 +10% 以内、S2 Git PWS 増 ≤ 1 MB、アイドル CPU ≤ 0.1%・再描画 0、反映 ≤ 2 秒）。
  - `GP6`：exe 増加 ≤ `120 KiB`（`122,880 B`、全体 ≤ 10 MB）。
  - `soak --minutes 3`：比 ≤ 1.10、失敗 0。
  - `termperf --only tm6,tm7`：PASS。
  - `run --kind auto --quick --no-push`：予算超過・回帰 0 件。
