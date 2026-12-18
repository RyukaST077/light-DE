# Data Model: Git のリモート同期・Stash・ファイル履歴（単位 #24）

## 1. `core::git` のデータ型

### 1.1 `CommitOid`

固定長（41 B、`Copy`、ヒープ確保 0）の検証済みコミット ID。

- フィールド：`bytes: [u8; 40]`、`len: u8`（`0`＝空／未コミット、`7..=40`＝有効な ASCII 16 進小文字/大文字）。
- `CommitOid::EMPTY`：`len == 0`（`is_empty() == true`）。
- `CommitOid::parse(s: &str) -> Option<Self>`：長さ `7..=40`、全文字 `is_ascii_hexdigit()`、全 `'0'` ではない（全 `'0'` は未コミット扱い）こと。
- `as_str(&self) -> &str`、`short(&self) -> &str`（最大 8 文字、表示用）。

### 1.2 `DiffScope`（拡張）

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiffScope {
    #[default]
    Head,
    Staged,
    Unstaged,
    History,
    Blame,
    Commit(CommitOid),
}
```

- `tab_suffix(self)`：`Head`→`（差分）`、`Staged`→`（ステージ差分）`、`Unstaged`→`（作業差分）`、`History`→`（履歴）`、`Blame`→`（Blame）`、`Commit(oid)`→`（{oid.short()}）`（`format_tab_name` で生成）。
- `uses_diff_colors(self) -> bool`：`Head | Staged | Unstaged | Commit(_)` のみ `true`。
- `supports_commit_drilldown(self) -> bool`：`History | Blame` のみ `true`。

### 1.3 `StashEntry`

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashEntry {
    /// 例: `"stash@{0}"`（`validate_stash_ref` 通過済み）
    pub reference: String,
    /// 例: `"2026-12-18 12:34"`（`%ci` 先頭 16 文字）
    pub date: String,
    /// 例: `"WIP on main: ..."` または `"On main: my msg"`
    pub message: String,
}
```

- 検証関数：`validate_stash_ref(s: &str) -> bool`（`stash@{` + ASCII 数字 1〜6 桁 + `}`）、`validate_stash_message(msg: &str) -> bool`（NUL・`\r`・`\n` なし、trim 後 0〜500 文字。空文字は既定メッセージとして許可）。
- 絞り込み関数：`filter_stashes(stashes: &[StashEntry], query: &str) -> Vec<usize>`（`reference` または `message` に対する大文字小文字非区別部分一致）。

### 1.4 `FileLogEntry` と履歴整形

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLogEntry {
    pub oid: CommitOid,
    pub short_oid: String,
    pub date: String,
    pub author: String,
    pub subject: String,
}
```

- `parse_file_log(bytes: &[u8]) -> Vec<FileLogEntry>`：`%H\t%h\t%ad\t%an\t%s` の各行を解析し、不正行・空行を安全にスキップ。
- `format_file_history(repo_rel: &str, entries: &[FileLogEntry], truncated: bool) -> (String, Vec<CommitOid>)`：
  - 先頭 3 行はヘッダ案内（`line_oids` は `CommitOid::EMPTY`）。
  - 4 行目以降が 1 コミット 1 行（`line_oids` に対応する `entry.oid` を格納）。
  - 制御文字・Bidi 制御文字は `escape_display` で無害化。

### 1.5 `BlameLine` と Blame 整形

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    /// 未コミット行は `CommitOid::EMPTY`。
    pub oid: CommitOid,
    pub date: String,
    pub author: String,
    pub content: String,
}
```

- `parse_blame_porcelain(bytes: &[u8]) -> Vec<BlameLine>`：`git blame --porcelain` の出力を行単位で解析（OID メタキャッシュ、Unix 秒＋タイムゾーン→`YYYY-MM-DD` 変換、全 `'0'` は未コミット判定）。
- `format_blame(lines: &[BlameLine], truncated: bool) -> (String, Vec<CommitOid>)`：
  - 元ファイルの 1 行目〜N 行目と厳密に 1 対 1 対応する行配列を生成（ヘッダ行を入れないため、元ファイルの `line` がそのまま Blame タブの `line` になる！）。
  - フォーマット：
    - コミット済み：`{oid8} {YYYY-MM-DD} {author_padded_12} | {content}`
    - 未コミット：`00000000 (未コミット)             | {content}`
  - 打ち切り時は末尾に案内 1 行（`CommitOid::EMPTY`）を追加。

## 2. `core::tabs::DiffTabData`（拡張）

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffTabData {
    pub source_path: PathBuf,
    pub repo_rel: String,
    pub scope: DiffScope,
    pub line_kinds: Vec<DiffLineKind>,
    pub hunk_lines: Vec<usize>,
    /// History / Blame タブの各行に対応するコミット OID（通常差分タブは空 Vec＝0 B）。
    pub line_oids: Vec<CommitOid>,
    pub truncated: bool,
}
```

## 3. `platform::git::GitOp`（11 バリアント追加）

- リモート同期：`Fetch`, `Pull`, `Push`
- Stash：`ListStashes`, `StashPush { message: Option<String> }`, `StashApply { stash_ref: String }`, `StashPop { stash_ref: String }`, `StashDrop { stash_ref: String }`
- 履歴／Blame／コミット差分：`FileLog { repo_rel: String }`, `Blame { repo_rel: String }`, `ShowCommitDiff { oid: String, repo_rel: String }`

## 4. `app::git_flow::GitFlow` 状態拡張

- リモート同期・Stash 操作は既存の `in_flight_write: Option<InFlightWrite>` と排他共有する（書き込み／同期の同時実行を 1 件に制限しロック競合を完全防止）。
- Stash 一覧取得：`in_flight_stashes: Option<InFlightStashes>`（キャンセル可能、ワークスペース切替・オーバーレイ閉鎖でキャンセル）。
- 履歴／Blame／コミット差分取得：既存の `in_flight_unified: Option<InFlightUnified>` と同じ読み取り単発スロット（または `in_flight_history: Option<InFlightHistory>`）で管理し、連打時は古い要求をキャンセルして最新のみ反映。
- Stash Drop 確認待ち：`pending_stash_drop: Option<String>`（`C-012` 表示中に対象 `stash@{n}` を保持）。
- 観測カウンタ（`GitProbe` 用）：
  - `remote_ops_completed: u64`（Fetch / Pull / Push の完了累計）
  - `stash_ops_completed: u64`（Stash Push / Apply / Pop / Drop の完了累計）
  - `history_opens_completed: u64`（履歴／Blame／コミット差分表示の完了累計）
  - `remote_busy: bool`（リモート同期実行中か）
  - `stash_picker_open: bool`、`stash_picker_count: usize`、`stash_picker_can_save: bool`
  - `active_git_view: &'static str`（`"none" | "diff" | "history" | "blame" | "commit_diff"`）
