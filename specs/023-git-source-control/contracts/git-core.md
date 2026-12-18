# Contract: Core Git & Tabs（単位 #23、SC01〜SC10 / BR01〜BR12）

## 1. `core::git` 変更一覧抽出（`parse_status` 拡張）

| ID | 条件 | 期待される結果 |
| -- | -- | -- |
| SC01 | クリーンなリポジトリ（変更なし） | `changes` は空（`capacity == 0`）、`staged_count() == 0`、`unstaged_count() == 0`、`conflict_count() == 0` |
| SC02 | type `1 M.`（ステージのみ変更） | `Staged` に 1 件（`Modified`, `tracked_in_head = true`）、`Unstaged` に 0 件 |
| SC03 | type `1 .M`（作業ツリーのみ変更） | `Unstaged` に 1 件（`Modified`, `tracked_in_head = true`）、`Staged` に 0 件 |
| SC04 | type `1 MM`（ステージ＋作業ツリー両方変更） | `Staged` と `Unstaged` の両方に同一パスで 1 件ずつ出現（`tracked_in_head = true`） |
| SC05 | type `1 A.` / `1 AM`（新規追加） | `A.` は `Staged`（`Added`, `tracked_in_head = false`）。`AM` は `Staged`（`Added`）と `Unstaged`（`Modified`）の両方に出現し、ともに `tracked_in_head = false` |
| SC06 | type `1 D.` / `1 .D`（削除） | `D.` は `Staged`（`Deleted`, `tracked_in_head = true`）。`.D` は `Unstaged`（`Deleted`, `tracked_in_head = true`） |
| SC07 | type `2 R.` / `2 RM`（名前変更） | `R.` は `Staged`（`Renamed`, `tracked_in_head = false`）。`RM` は `Staged`（`Renamed`）＋`Unstaged`（`Modified`） |
| SC08 | type `u UU`（コンフリクト） | `Conflict` セクションに 1 件（`Conflict`, `tracked_in_head = false`） |
| SC09 | `? new.rs` および `? dir/`（未追跡）＋ `! ignored.log` | `? new.rs` は `Unstaged`（`Untracked`, `is_dir = false`, `tracked_in_head = false`）、`? dir/` は `Unstaged`（`Untracked`, `is_dir = true`, `ws_rel = "dir"`）。`!` は `changes` に含めない |
| SC10 | サブフォルダワークスペース（`ws_prefix = "sub/"`） | `sub/` 配下のみ `changes` に含み、`ws_rel` は `sub/` を除いた相対パス、`repo_rel` は `sub/...` を保持する。初期コミット前（`branch.initial = true`）は全項目 `tracked_in_head = false` |

## 2. `core::git` ブランチ一覧解析・検証・絞り込み・コミット検証

| ID | 対象 | 期待される結果 |
| -- | -- | -- |
| BR01 | `parse_branches`：通常複数ブランチ（`*\tmain\n \tfeat/a\n \tAlpha\n`） | `current == true` の `main` が先頭、残りは大文字小文字非区別昇順（`Alpha`, `feat/a`） |
| BR02 | `parse_branches`：空出力（初期コミット前）および Detached HEAD（`*` なし） | 空入力は空 `Vec`。`*` なしは全件 `current = false` で昇順整列 |
| BR03 | `parse_branches`：`\r\n` 改行・タブ欠損行・空行 | CRLF を正しく処理し、壊れた行は安全に無視 |
| BR04 | `validate_branch_name`：正常系 | `main`, `feature/login`, `fix-123`, `v0.1.0`, `日本語ブランチ` → `true` |
| BR05 | `validate_branch_name`：先頭 `-`・単独 `@`・空・256 B 超 | `-b`, `--force`, `@`, `""`, 256 文字 → `false`（オプションインジェクション防止） |
| BR06 | `validate_branch_name`：禁止記号 | 空白・制御文字（`\0`/`\n`/`\t`）・`~`・`^`・`:`・`?`・`*`・`[`・`\`・`@{`・`..`・`//` → `false` |
| BR07 | `validate_branch_name`：`/` と `.` と `.lock` 境界 | `/a`, `a/`, `.a`, `a.`, `a/.b`, `a.lock`, `a/b.lock` → `false`、`a/b.lock2` → `true` |
| BR08 | `filter_branches`：空クエリ・大文字小文字非区別部分一致・0 件 | 空クエリは全件、`"FEAT"` は `"feature/login"` に一致、不一致は空 `Vec` |
| BR09 | `validate_commit_message`：正常・前後空白・空・改行・NUL・501 文字 | `"  fix bug  "` → `Some("fix bug")`、`"   "` / `""` / `"a\nb"` / `"a\0b"` / 501 文字 → `None` |
| BR10 | `DiffScope::tab_suffix` | `Head => "（差分）"`, `Staged => "（ステージ差分）"`, `Unstaged => "（作業差分）"` |
| BR11 | `Tabs::open_or_update_diff`（`DiffScope` 別管理） | 同一ファイルで `Staged` と `Unstaged` を開くと別タブとして 2 つ併存し、同一 `(source_path, scope)` の再実行は既存タブを更新再利用する |
| BR12 | `Tabs::close_diff_tabs_for` / `close_all_diff_tabs` | 変更破棄時は対象ファイルの全 `DiffScope` タブを閉じ他ファイルの差分タブは残す。ブランチ切替・ワークスペース切替時は全差分タブを閉じる |
