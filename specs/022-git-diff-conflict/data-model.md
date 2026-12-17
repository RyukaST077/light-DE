# Data Model: Git の差分ビューとコンフリクト補助（単位 #22）

**Feature**: `specs/022-git-diff-conflict` | **Date**: 2026-12-17

## 1. コア層（`ulide_core::git`）

### `DiffLineKind`
ユニファイド差分タブの各行の種別。描画色・背景色の選択に使う。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context, // 通常文脈行（空白始まり等）
    Added,   // '+' で始まる追加行（"+++" ヘッダを除く）
    Deleted, // '-' で始まる削除行（"---" ヘッダを除く）
    Hunk,    // "@@ ... @@" ハンク見出し行
    Header,  // "diff --git", "index ", "--- ", "+++ ", "\ No newline...", 打ち切り案内等
}
```

### `UnifiedDiff`
`parse_unified_diff(bytes: &[u8], truncated: bool)` の解析結果。

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnifiedDiff {
    Empty,
    Binary,
    Text {
        text: String,                 // エディタバッファに格納する LF 区切り本文
        line_kinds: Vec<DiffLineKind>, // 行番号（0始まり）→ 行種別
        hunk_lines: Vec<usize>,       // Hunk 行の 0 始まり行番号（昇順）
        truncated: bool,
    },
}
```

- 不変条件：`line_kinds.len()` は `text` の行数と一致する（空でない限り `>= 1`）。`hunk_lines` は昇順かつ各要素 `line < line_kinds.len()` で `line_kinds[line] == DiffLineKind::Hunk`。

### `ConflictBlock`
ファイル内の 1 つの有効なマージコンフリクト領域（すべて 0 始まり行番号）。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictBlock {
    pub start_line: usize,       // "<<<<<<<" 行
    pub base_line: Option<usize>, // "|||||||" 行（diff3 形式のみ）
    pub sep_line: usize,         // "=======" 行
    pub end_line: usize,         // ">>>>>>>" 行
}
```

- 不変条件：`start_line < sep_line < end_line`。`base_line` が `Some(b)` のときは `start_line < b < sep_line`。
- ブロック同士は互いに素かつ `start_line` 昇順で並ぶ。

### `ConflictChoice`
簡易解決の選択種別。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    Current,  // start_line+1 .. (base_line または sep_line)
    Incoming, // sep_line+1 .. end_line
    Both,     // Current 本文 + Incoming 本文
}
```

### `ConflictRowKind`
エディタ描画時に 1 行の背景色を決定するための分類。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictRowKind {
    Marker,   // start_line / base_line / sep_line / end_line
    Current,  // start_line+1 .. (base_line または sep_line)
    Base,     // base_line+1 .. sep_line
    Incoming, // sep_line+1 .. end_line
}
```

## 2. タブモデル拡張（`ulide_core::tabs`）

### `DiffTabData`
仮想差分タブに紐づく付帯情報（通常のファイルタブでは `None`）。

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffTabData {
    pub source_path: PathBuf,
    pub repo_rel: String,
    pub line_kinds: Vec<DiffLineKind>,
    pub hunk_lines: Vec<usize>,
    pub truncated: bool,
}
```

### `Tab` への追加フィールド
- `pub diff_view: Option<DiffTabData>`
  - `Tab::is_diff_view(&self) -> bool { self.diff_view.is_some() }`
  - 仮想差分タブは `path: None`, `final_path: None`, `untitled_no: None`, `display_override: Some("{name}（差分）")`, `editor.read_only = true`, `saved_state = editor.undo.state_id()`。
  - `Tabs::find_diff_by_source(&self, source: &Path) -> Option<TabId>`：大文字小文字を区別しないパス比較（既存の `same_path` 相当）で重複差分タブを検出。

## 3. プラットフォーム層（`ulide_platform::git` / `ulide_platform::ui`）

### `GitOp` 拡張
```rust
pub enum GitOp {
    RevParse,
    Status,
    DiffHead { repo_rel: String },
    DiffUnifiedHead { repo_rel: String }, // 新規：--unified=3 HEAD -- <repo_rel>
    DiscardFile { repo_rel: String },     // 新規：checkout HEAD -- <repo_rel>
}
```

### `GitProbe` 拡張（`ulide_platform::ui`）
既存 18 フィールドを維持しつつ、単位 #22 の E2E 検証用カウント・状態を追加（パス・ファイル内容は一切含めない：憲章 V）：
- `active_is_diff: bool`：アクティブタブが仮想差分タブか
- `diff_hunk_count: usize`：アクティブ差分タブの `@@` ハンク数（差分タブ以外は 0）
- `diff_truncated: bool`：アクティブ差分タブが上限打ち切りされたか
- `active_conflict_count: usize`：アクティブタブの有効コンフリクトブロック数
- `discard_completed_count: u64`：変更破棄が完了した累計回数

## 4. アプリ層状態遷移（`crates/app/src/git_flow.rs`）

### 差分タブ取得・破棄・コンフリクトキャッシュ
- `conflicts_by_tab: Vec<(TabId, ConflictEntry)>`（`ConflictEntry { rev: u64, blocks: Vec<ConflictBlock> }`）
  - ファイル読込・リロード・タブ切替・解決・編集時に遅延／条件付き更新。
  - 通常編集で `blocks.is_empty()` かつ編集対象行にマーカー候補が無いときは `rev` のみ進めて O(1) スキップ。
- `in_flight_unified: Option<UnifiedReq>`（`req_id`, `repo_gen`, `source_path`, `repo_rel`, `warn_unsaved: bool`）：差分ビュー取得要求の照合。
- `pending_discard: Option<DiscardTarget>`（`tab_id`, `path`, `repo_rel`, `file_name`）：確認ダイアログ表示中の破棄対象。
- `in_flight_discard: Option<DiscardInFlight>`（`req_id`, `repo_gen`, `tab_id`, `path`, `repo_rel`, `file_name`）：`Lane::Git` 実行中の破棄。この `tab_id` への `WatchFlow` 外部変更通知は破棄完了まで抑制する。

### 状態遷移（変更破棄）
`Idle` →（メニュー実行＋対象適格）→ `Confirming(C-011)` →（キャンセル：`Idle` / 破棄承認：`Running(Job::GitDiscard)`）→（成功：`Loaded` 反映＋差分タブ閉じ＋`GitStatus` 再取得＋`I-411`→`Idle` / 失敗：`E-403`→`Idle`）
