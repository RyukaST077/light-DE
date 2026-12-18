# Contract: `ulide-core` Git 拡張（単位 #24）

OS・GUI 非依存（原則 IV）。すべてテーブル駆動単体テストで網羅する。

## 1. `CommitOid`（OID01〜OID06）

- `CommitOid::EMPTY`（`len == 0`、`is_empty() == true`、`as_str() == ""`）
- `CommitOid::parse(s: &str) -> Option<Self>`：
  - 長さ `7..=40`、全バイトが ASCII 16 進数（`0-9`, `a-f`, `A-F`）
  - 全 `'0'`（未コミット Blame マーカー）は `None`
  - 6 文字以下、41 文字以上、空白・`-`・改行・非 ASCII を含む場合は `None`
- `short(&self) -> &str`：先頭最大 8 バイト

## 2. `StashEntry`・検証・絞り込み（ST01〜ST08）

- `validate_stash_ref(s: &str) -> bool`：`stash@{<1..=6 ASCII digits>}` のみ `true`（`-` 始まり・空・負数・非数字・`stash@{}`・`stash@{0} extra` 等はすべて `false`）。
- `validate_stash_message(msg: &str) -> bool`：`\0`/`\r`/`\n` を含まず、trim 後 500 文字以下（空文字は `true`＝既定メッセージ使用）。
- `parse_stash_list(bytes: &[u8]) -> Vec<StashEntry>`：`%gd\t%ci\t%gs` の各行を解析。`validate_stash_ref` を満たさない不正行は無視。`date` は先頭 16 文字（`YYYY-MM-DD HH:MM`）に整形。
- `filter_stashes(stashes: &[StashEntry], query: &str) -> Vec<usize>`：`query.trim()` が空なら全インデックス、非空なら `reference` または `message` に対する大文字小文字非区別部分一致。

## 3. `FileLogEntry`・履歴整形（HL01〜HL06）

- `parse_file_log(bytes: &[u8]) -> Vec<FileLogEntry>`：`%H\t%h\t%ad\t%an\t%s` の各行を解析。`CommitOid::parse(full_oid)` に通らない行は除外。
- `format_file_history(repo_rel: &str, entries: &[FileLogEntry], truncated: bool) -> (String, Vec<CommitOid>)`：
  - 出力行数と `line_oids.len()` が一致する。
  - ヘッダ行（0..=2 行目）と末尾打ち切り案内行の `line_oids` は `CommitOid::EMPTY`。
  - コミット行（3 行目以降）の `line_oids` は対応する `entry.oid`。
  - `repo_rel`・`author`・`subject` の制御文字・Bidi 制御文字を `escape_display` で無害化する。

## 4. `BlameLine`・`--porcelain` 解析・日付変換・整形（BL01〜BL08）

- `unix_secs_to_ymd(unix_secs: i64, tz_offset_secs: i64) -> String`：Howard Hinnant アルゴリズムで `YYYY-MM-DD` へ変換（1970-01-01、うるう年 2000-02-29 / 2024-02-29、タイムゾーン `+0900` での日付繰り上がり、負タイムスタンプ等を網羅テスト）。
- `parse_blame_porcelain(bytes: &[u8]) -> Vec<BlameLine>`：
  - 同一コミットの 2 回目以降の出現（メタ行省略）でキャッシュから `author`・`date` を復元する。
  - 全 `'0'` ハッシュ行は `oid = CommitOid::EMPTY` として未コミット行にする。
  - `\t` 始まりの本文行の末尾 `\r` を除去する。
- `format_blame(lines: &[BlameLine], truncated: bool) -> (String, Vec<CommitOid>)`：
  - 元ファイルの i 行目（0 始まり）が出力の i 行目と 1 対 1 一致し、`line_oids[i]` が `lines[i].oid` に一致する。
  - 未コミット行は `00000000 (未コミット)` を表示し `line_oids[i] == CommitOid::EMPTY`。
  - 制御文字・Bidi 制御文字は無害化する。

## 5. `DiffScope`・`DiffTabData`・`Tabs`（TB01〜TB06）

- `DiffScope::History`・`DiffScope::Blame`・`DiffScope::Commit(CommitOid)` の表示名（`{name}（履歴）` / `{name}（Blame）` / `{name}（{short_oid}）`）とツールチップ。
- `Tabs::open_or_update_diff`（または `open_or_update_git_view`）：`(source_path, scope)` 単位で重複再利用し、`line_oids` を保持する。
- `DiffScope::uses_diff_colors()` が `Head | Staged | Unstaged | Commit(_)` のみ `true`、`History | Blame` は `false`。
- `Tabs::close_all_diffs()` が `History` / `Blame` / `Commit` 仮想タブもすべて閉じる。
