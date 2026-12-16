# Contract: `ulide-core::git` & `ulide-core::settings`（純ロジック）

**Feature**: `specs/021-git-status-indicators`

## 1. `porcelain=v2` パーサ（`parse_status`）

入力：
- `bytes: &[u8]`（`git status --porcelain=v2 --branch --ignored=matching -unormal -z` の stdout）
- `ws_prefix: &str`（`rev-parse --show-prefix` の出力。`/` 区切り、空または末尾 `/`）
- `operation: RepoOperation`
- `truncated: bool`

規則（テーブル駆動テスト `GS01〜GS18`）：
- **GS01**: `# branch.head main` + `# branch.oid <40桁>` → `branch.name = "main"`, `detached = false`, `initial = false`。
- **GS02**: `# branch.oid (initial)` → `branch.initial = true`。
- **GS03**: `# branch.head (detached)` + `# branch.oid 1234567890...` → `branch.detached = true`, `branch.name = "1234567"`（先頭 7 文字）。
- **GS04**: `# branch.ab +3 -2` → `ahead = 3`, `behind = 2`。ヘッダー無ければ `0, 0`。
- **GS05**: `1 .M ... src/main.rs` → `files["src/main.rs"] = Modified`, `dirty_count += 1`, 祖先フォルダ `dirs["src"] = Changed`, `dirs[""] = Changed`。
- **GS06**: `1 A. ... src/new.rs` → `Added`。`1 AM ... src/new.rs` → `Modified`。
- **GS07**: `2 R. ... new.rs\0old.rs\0` → 2 つ目の NUL 終端（`old.rs`）を正しく消費し、`files["new.rs"] = Renamed`（`2 RM` なら `Modified`）。
- **GS08**: `u UU ... src/conflict.rs` → `Conflict`。祖先フォルダは `DirStatus::Conflict` で `Changed` を上書き。
- **GS09**: `1 D. ... gone.rs` / `1 .D ... gone.rs` → `dirty_count += 1`、祖先フォルダに `Changed` を伝播、ツリーファイル行用 `files` には登録しない（ディスク不在のため）。
- **GS10**: `? untracked.txt` → `files["untracked.txt"] = Untracked`, `dirty_count += 1`。
- **GS11**: `? newdir/` → `dirs["newdir"] = Untracked`, `untracked_dirs` に `"newdir/"`、祖先へ `Changed` 伝播、`dirty_count += 1`。`file_status("newdir/a.rs")` は `Some(Untracked)` を返す。
- **GS12**: `! target/` → `dirs["target"] = Ignored`, `ignored_dirs` に `"target/"`。`dirty_count` には**含めない**。祖先へ `Changed` も伝播しない。`file_status("target/debug/app.exe")` は `Some(Ignored)`。
- **GS13**: 優先度 `Conflict > Modified > Added/Renamed > Untracked`。大文字小文字（Windows 環境）は `search::fold` 等で正規化比較し、同一パス衝突時は優先度の高い方を保持。
- **GS14**: サブフォルダワークスペース（`ws_prefix = "crates/app/"`）：
  - `crates/app/src/main.rs` → ワークスペース相対 `"src/main.rs"` として `files` に登録。
  - `crates/core/src/lib.rs`（ワークスペース外）→ `files` には入れないが、`dirty_count` には含める（リポジトリ全体の変更件数）。
- **GS15**: 日本語・空白・記号を含むパス（`-z`）が破損せず保持される。
- **GS16**: 不正・途切れバイト列や非 UTF-8 混入でもパニックせず処理可能な項目を返す。

## 2. `diff --unified=0` ハンクパーサ（`parse_diff_hunks`）

入力：`bytes: &[u8]`（`git diff --unified=0` の stdout）

規則（テーブル駆動テスト `GD01〜GD10`）：
- **GD01**: 空出力 → 空 Vec。
- **GD02**: `@@ -5,0 +6,3 @@` → `Added { start: 5, count: 3 }`（0 始まり 5, 6, 7 行目）。
- **GD03**: `@@ -5,0 +6 @@`（`,1` 省略）→ `Added { start: 5, count: 1 }`。
- **GD04**: `@@ -10,2 +10,0 @@` → `Deleted { start: 10, count: 0 }`（9 行目＝1 始まり 10 行目の直後）。
- **GD05**: `@@ -1,3 +0,0 @@` → `Deleted { start: 0, count: 0 }`（ファイル先頭で削除）。
- **GD06**: `@@ -3,2 +3,4 @@` → `Modified { start: 2, count: 4 }`。
- **GD07**: `@@ -3 +3 @@`（両方 `,1` 省略）→ `Modified { start: 2, count: 1 }`。
- **GD08**: `Binary files ... differ` や通常の `+`/`-` 本文行（`@@` で始まる本文行 `+@@ ...` 等）を誤認識しない（行頭が正確に `@@ -` のみパース）。
- **GD09**: ハンク移動 `jump_target`：次へ・前へ・末尾から先頭へ循環・先頭から末尾へ循環・`Deleted` 境界（0 と >0）・空で `None`。
- **GD10**: 行編集追従 `shift_hunks`：挿入・削除・範囲内挿入・範囲内削除・`delta == 0` 無変更・境界アンダーフロー防止。

## 3. `.git` 主要状態パス判定（`is_git_trigger_path`）

入力：`rel_in_git_dir: &str`（`.git` ディレクトリからの相対パス、`\` は `/` に正規化、大文字小文字区別なし）

規則（`GT01〜GT06`）：
- **GT01**: `HEAD`, `index`, `MERGE_HEAD`, `REBASE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `packed-refs` → `true`
- **GT02**: `refs/heads/main`, `refs/remotes/origin/main`, `refs/tags/v1` → `true`
- **GT03**: `rebase-merge/msgnum`, `rebase-apply/next` → `true`
- **GT04**: `objects/ab/cdef...`, `logs/HEAD`, `COMMIT_EDITMSG`, `index.lock`, `config`, `FETCH_HEAD` → `false`（`index.lock` は一時ロックのため無視し、実体の `index` 置換だけ拾う！）
- **GT05**: ワークスペース相対パスからのヘルパ `is_dot_git_trigger(ws_rel)`：先頭が `.git/` のとき内部判定へ委譲。
- **GT06**: ステータスバー文字列整形 `format_status_bar(&BranchInfo, dirty_count)`：制御文字無害化、`*n`、`↑a ↓b`、`(detached)`、`(マージ中)` / `(リベース中)` / `(チェリーピック中)` / `(リバート中)`。

## 4. 設定 `git.status`（`ulide-core::settings`）

規則（`SG01〜SG05`）：
- **SG01**: `git.status` 省略時 → `Settings.git_status == true`, `Notice::None`。
- **SG02**: `[git]\nstatus = false` → `git_status == false`, `Notice::None`。
- **SG03**: `[git]\nstatus = true` → `git_status == true`, `Notice::None`。
- **SG04**: `[git]\nstatus = "no"` や `1` → 不正項目 `W002(["git.status"])`、`git_status == true`。
- **SG05**: `write_toml`：`git_status == true` は従来と同一出力、`git_status == false` は `[git]\nstatus = false\n` を含み、往復 `load(write_toml(s)) == s` を満たす。
