# Data Model: Git のソース管理パネルと基本操作（単位 #23、GT-02 基礎）

**Date**: 2026-12-17 | **Spec**: [spec.md](spec.md)

## 1. Core 層（`crates/core/src/git.rs`・`crates/core/src/tabs.rs`）

### 1.1 `DiffScope`（比較種別）

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiffScope {
    #[default]
    Head,
    Staged,
    Unstaged,
}
```

- `tab_suffix(self) -> &'static str`:
  - `Head` → `"（差分）"`
  - `Staged` → `"（ステージ差分）"`
  - `Unstaged` → `"（作業差分）"`
- `DiffTabData`（`core::tabs`）へ `pub scope: DiffScope` を追加。
- 仮想差分タブの同一性判定は `paths.same(&d.source_path, source_path) && d.scope == scope`。

### 1.2 `ChangeSection` / `ChangeKind` / `ChangeEntry`（変更一覧エントリ）

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeSection {
    Conflict,
    Staged,
    Unstaged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub section: ChangeSection,
    pub kind: ChangeKind,
    /// リポジトリルートからの相対パス（`/` 区切り、元の大文字小文字を保持、`GitOp` へ渡す値）。
    pub repo_rel: String,
    /// ワークスペースルートからの相対パス（`/` 区切り、表示用）。
    pub ws_rel: String,
    /// 未追跡ディレクトリ（`? dir/`）の場合 `true`。
    pub is_dir: bool,
    /// HEAD に存在する追跡済みファイルで変更破棄（`checkout HEAD --`）可能か。
    pub tracked_in_head: bool,
}
```

- `ChangeKind::badge(self) -> &'static str`: `Modified => "M"`, `Added => "A"`, `Deleted => "D"`, `Renamed => "R"`, `Untracked => "U"`, `Conflict => "C"`.
- `RepoStatus` への追加フィールド：`pub changes: Vec<ChangeEntry>`（`section` 昇順 → `ws_rel` 畳み込み昇順）。
- `parse_status` での抽出規則（ワークスペース範囲内のみ）：
  - `tag == b'u'` → `Conflict` セクション、`ChangeKind::Conflict`、`tracked_in_head = false`。
  - `tag == b'1' | b'2'`：
    - `X != b'.'` → `Staged` セクションへ追加（`A => Added`, `D => Deleted`, `R | C => Renamed`, その他 `Modified`）。`tracked_in_head = !branch.initial && tag == b'1' && X != b'A'`。
    - `Y != b'.'` → `Unstaged` セクションへ追加（`D => Deleted`, その他 `Modified`）。`tracked_in_head = !branch.initial && tag == b'1' && X != b'A'`。
  - `? <path>` → `Unstaged` セクション、`ChangeKind::Untracked`、`is_dir = raw_path.ends_with('/')`、`tracked_in_head = false`（`repo_rel` / `ws_rel` は末尾 `/` を除いたパス）。
  - `! <path>`（無視）→ `changes` に含めない。

### 1.3 `BranchItem` と検証規則

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchItem {
    pub name: String,
    pub current: bool,
}
```

- `parse_branches(bytes: &[u8]) -> Vec<BranchItem>`:
  - `git for-each-ref --format=%(HEAD)%09%(refname:short) refs/heads` の各行を解析。
  - `current == true` を先頭、それ以外を名前の大文字小文字非区別昇順（同順なら辞書順）で整列。
- `validate_branch_name(name: &str) -> bool`:
  - 非空、`name.len() <= 255`、`name != "@"`、先頭が `-` でない、`..`・`@{`・`//` を含まない、先頭・末尾が `/` または `.` でない、`/` で分割した各要素が空でなく先頭 `.`・末尾 `.lock` でない、ASCII 制御文字（`< 0x20` または `0x7F`）・空白・`~`・`^`・`:`・`?`・`*`・`[`・`\` を含まない。
- `validate_commit_message(raw: &str) -> Option<String>`:
  - 前後空白を `trim()` し、空でない・500 文字以下・`\0`/`\r`/`\n` を含まない場合に `Some(trimmed.to_string())`。

## 2. Platform 層（`crates/platform/src/git.rs`・`crates/platform/src/ui.rs`）

### 2.1 `GitOp` 拡張

```rust
pub enum GitOp {
    RevParse,
    Status,
    DiffHead { repo_rel: String },
    DiffUnifiedHead { repo_rel: String },
    DiffUnifiedStaged { repo_rel: String },
    DiffUnifiedUnstaged { repo_rel: String },
    DiscardFile { repo_rel: String },
    DiscardWorktree { repo_rel: String },
    StageFile { repo_rel: String },
    StageAll { scope_rel: Option<String> },
    UnstageFile { repo_rel: String, initial: bool },
    UnstageAll { scope_rel: Option<String>, initial: bool },
    Commit { message: String },
    ListBranches,
    SwitchBranch { name: String },
    CreateBranch { name: String },
}
```

### 2.2 `layout_owner` 追加

- `SC_COMMIT_INPUT: u32 = 0xFFFF_FF06`（ソース管理パネルのコミットメッセージ入力欄）
- `BRANCH_PICKER_INPUT: u32 = 0xFFFF_FF07`（ブランチ切替オーバーレイの入力欄）

### 2.3 プローブ拡張（`crates/platform/src/ui.rs`）

`GitProbe` に以下を追加（パス・ファイル内容・コミット本文は含めない：原則 V）：

- `sidebar_sc: bool`（ソース管理パネルが表示中か）
- `sc_focused: bool`（ソース管理パネルにフォーカスがあるか）
- `sc_input_focused: bool`（コミット入力欄にフォーカスがあるか）
- `staged_count: usize`
- `unstaged_count: usize`
- `conflict_count: usize`
- `commit_chars: usize`（コミット入力欄の文字数）
- `commits_completed: u64`（コミット成功累計回数）
- `stage_ops_completed: u64`（ステージ／アンステージ成功累計回数）
- `branch_switches_completed: u64`（ブランチ切替／作成成功累計回数）
- `branch_picker_open: bool`
- `branch_picker_count: usize`
- `branch_picker_can_create: bool`
- `branch_picker_invalid: bool`
- `status_git_rect: (f32, f32, f32, f32)`（ステータスバー Git 表示矩形、E2E クリック用）

## 3. UI 層（`crates/ui/src/`）

### 3.1 `SidebarMode`（`shell.rs`）

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarMode {
    #[default]
    Explorer,
    SourceControl,
}
```

- `Shell` が `sidebar_mode: SidebarMode` と `status_git_rect: Option<RectDip>` を保持。
- `PopupOwner` へ `SourceControl` を追加。

### 3.2 `SourceControlView`（`source_control_view.rs`）

- 状態：
  - `sub_focus: ScFocus`（`CommitInput` | `List`）
  - `commit_input: TextInput`（`SC_COMMIT_INPUT`, max 500 chars）
  - `entries: Vec<ChangeEntry>`（表示中のフラットな変更配列）
  - `rows: Vec<ScRow>`（`SectionHeader { section, count }` | `Entry(usize)`）
  - `selected: Option<usize>`（`rows` の添字、常に `Entry` を指す）
  - `scroll: usize`
  - `hover_row: Option<usize>`
  - `branch_label: String`
  - `empty_state: ScEmptyState`（`Active` | `NoWorkspace` | `NotARepo` | `NotInstalled` | `Disabled`）
  - `busy: bool`
  - `rect: RectDip`
- 返すアクション `ScAction`：
  - `SwitchToExplorer` / `Refresh` / `SwitchBranch`
  - `Commit(String)`
  - `StageFile(String)` / `UnstageFile(String)` / `StageAll` / `UnstageAll`
  - `OpenDiff { repo_rel, ws_rel, scope }` / `OpenFile(String)` / `DiscardFile(String)`
  - `FocusEditor` / `ContextMenu { pos, entry_idx }`

### 3.3 `BranchPicker`（`overlays/branch_picker.rs`）

- 状態：
  - `input: TextInput`（`BRANCH_PICKER_INPUT`, max 255 chars）
  - `branches: Vec<BranchItem>`
  - `filtered: Vec<usize>`（`branches` の添字）
  - `loading: bool`
  - `selected: usize`（`0..filtered.len()` は既存ブランチ、`filtered.len()` は新規作成行（有効時））
  - `scroll: usize`
  - `prev_area: Area`
  - `rect: RectDip`
- 返すアクション `BranchPickerAction`：
  - `Switch(String)` / `Create(String)` / `Close` / `CloseAndPass`

## 4. App 層状態遷移（`crates/app/src/git_flow.rs`）

- `GitWriteKind`: `StageFile` / `StageAll` / `UnstageFile` / `UnstageAll` / `Commit` / `SwitchBranch` / `CreateBranch` / `DiscardFile`
- 同時書き込み排他：`in_flight_write: Option<InFlightWrite>`（`None` のときのみ開始、実行中は `I-421`）。
- エラー分類 `GitOpErrorKind`:
  - `IdentityMissing`（`user.name` / `user.email` 未設定）
  - `CheckoutConflict`（未コミット変更と競合）
  - `BranchAlreadyExists`（同名ブランチ既存）
  - `IndexLocked`（`.git/index.lock` 競合）
  - `TimedOut`
  - `Other`
- ブランチ一覧取得：`in_flight_branches: Option<InFlightBranches>`（世代一致時のみ `BranchPicker::set_branches` へ反映）。
