# Data Model: Git の状態表示（単位 #21）

**Feature**: `specs/021-git-status-indicators` | **Date**: 2026-12-09

## 1. コア層（`ulide-core::git`、OS・GUI 非依存）

### 1.1 `RepoOperation`（進行中の操作状態）

```rust
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepoOperation {
    #[default]
    None,
    Merge,
    Rebase,
    CherryPick,
    Revert,
}
```

優先判定順（複数ファイルが同時に残存する稀なケース）：`Rebase > Merge > CherryPick > Revert > None`。

### 1.2 `BranchInfo`（ブランチ・上流の要約）

| フィールド | 型 | 説明 |
|---|---|---|
| `name` | `String` | ブランチ名。Detached HEAD 時は短縮 OID（7〜8 文字） |
| `detached` | `bool` | Detached HEAD かどうか |
| `initial` | `bool` | 初期コミット前（`branch.oid == "(initial)"`）かどうか |
| `ahead` | `u32` | 上流ブランチより先行しているコミット数（未設定時は 0） |
| `behind` | `u32` | 上流ブランチより遅れているコミット数（未設定時は 0） |
| `operation` | `RepoOperation` | 進行中の操作状態 |

### 1.3 `FileStatus`（ファイル単位の代表状態）

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileStatus {
    /// 優先度の低い順（値が高いほど優先：C > M > A/R > U）
    Ignored,
    Untracked,
    Renamed,
    Added,
    Modified,
    Conflict,
}
```

- 表示 1 文字記号：`Conflict => 'C'`, `Modified => 'M'`, `Added => 'A'`, `Renamed => 'R'`, `Untracked => 'U'`, `Ignored => (なし)`。
- 状態変換規則（`porcelain=v2` の `XY` 2 文字から）：
  - レコード種別 `u` → `Conflict`
  - レコード種別 `2` → `Renamed`（ただし作業ツリー側が変更 `M` なら `Modified`）
  - レコード種別 `1`：
    - `X == 'D' || Y == 'D'` のみでディスク上から消えている項目 → 変更件数・親フォルダ伝播には含めるがツリーファイル行の直接装飾対象にはならない（削除済みとして扱う）
    - `X == 'M' || Y == 'M' || X == 'T' || Y == 'T'` → `Modified`
    - `X == 'A'`（かつ `Y == '.'`）→ `Added`
    - `X == 'A'` かつ `Y == 'M'` → `Modified`
    - `X == 'R'` → `Renamed`
  - レコード種別 `?` → `Untracked`（末尾 `/` なら未追跡ディレクトリ集合 `untracked_dirs` にも登録）
  - レコード種別 `!` → `Ignored`（末尾 `/` なら無視ディレクトリ集合 `ignored_dirs` にも登録）

### 1.4 `DirStatus`（親フォルダ伝播状態）

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirStatus {
    /// 子孫に変更・追加・削除・未追跡がある
    Changed,
    /// 子孫に競合ファイルがある（Changed より優先）
    Conflict,
    /// フォルダ自体が未追跡（? dir/）
    Untracked,
    /// フォルダ自体が無視対象（! dir/）
    Ignored,
}
```

- 優先度：`Conflict > Changed > Untracked > Ignored`。

### 1.5 `RepoStatus`（ワークスペース基準に正規化された状態スナップショット）

| フィールド | 型 | 説明 |
|---|---|---|
| `repo_root` | `PathBuf` | `rev-parse --show-toplevel` の絶対パス |
| `git_dir` | `PathBuf` | `rev-parse --git-dir` を絶対パス解決した場所 |
| `ws_prefix` | `String` | ワークスペースのリポジトリ内相対プレフィックス（`/` 区切り、ルート一致時は `""`、サブフォルダ時は `"sub/"`） |
| `branch` | `BranchInfo` | ブランチ・先行/遅れ・進行中状態 |
| `dirty_count` | `usize` | リポジトリ全体の未コミット変更件数（Ignored を除く全エントリ数。同一パスは 1 件） |
| `files` | `HashMap<String, FileStatus>` | ワークスペース基準の相対パス（`/` 区切り、小文字畳み込み済みまたは比較用正規化キー）→ 状態 |
| `dirs` | `HashMap<String, DirStatus>` | ワークスペース基準のフォルダ相対パス（`""` はルート）→ 集約状態 |
| `untracked_dirs` | `Vec<String>` | ワークスペース基準の未追跡ディレクトリ接頭辞（配下ファイルへの `Untracked` 継承用） |
| `ignored_dirs` | `Vec<String>` | ワークスペース基準の無視ディレクトリ接頭辞（配下への `Ignored` 継承用） |
| `truncated` | `bool` | 出力上限に達し一部切り詰めた場合 `true` |

- **検索メソッド（ツリー描画用）**：
  - `file_status(ws_rel: &str) -> Option<FileStatus>`：`files` を引き、無ければ `untracked_dirs`（→ `Untracked`）→ `ignored_dirs`（→ `Ignored`）の順で接頭辞継承を判定。
  - `dir_status(ws_rel: &str) -> Option<DirStatus>`：`dirs` を引き、無ければ `untracked_dirs` / `ignored_dirs` の継承を判定。
  - `needs_diff(ws_rel: &str) -> bool`：`!branch.initial` かつ `files.get(key)` が `Some(Modified | Added | Renamed | Conflict)` のときのみ `true`。

### 1.6 `HunkKind` / `DiffHunk`（ガター行差分）

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub kind: HunkKind,
    /// 0 始まり開始行。`Deleted` の場合は削除境界（0＝0行目の上端、k＞0＝(k-1)行目の下端）
    pub start: usize,
    /// 行数（`Added` / `Modified` は ≥ 1、`Deleted` は 0）
    pub count: usize,
}
```

- 配列 `Vec<DiffHunk>` は `start` の昇順に整列済み・非重複。
- `jump_target(hunks, cur_line, next: bool) -> Option<usize>`：
  - `Deleted` ハンクの移動先行は `start.saturating_sub(1)`（0 のときは 0 行目）。
  - `next == true`：移動先行 `> cur_line` の最初のハンク、無ければ先頭ハンクへ循環。
  - `next == false`：移動先行 `< cur_line` の最後のハンク、無ければ末尾ハンクへ循環。
  - `hunks.is_empty()` なら `None`。
- `shift_hunks(hunks: &mut Vec<DiffHunk>, edit_line: usize, delta: isize)`：
  - `delta == 0` なら何もしない。
  - 挿入（`delta > 0`）：`h.start > edit_line` のハンクを `+delta`、`h.start <= edit_line && edit_line < h.start + h.count` のハンクは `count += delta`。
  - 削除（`delta < 0`）：削除範囲 `[edit_line, edit_line + (-delta))` より後ろのハンクを `-(-delta)`、重なるハンクは重なり分だけ縮小（0 になったら `Deleted` 境界または除去）。

## 2. 設定モデル拡張（`ulide-core::settings`）

| 項目 | TOML キー | 型 | 既定値 | 検証規則（BRL-016） |
|---|---|---|---|---|
| Git 状態表示 | `git.status` | `bool` | `true` | `Value::Bool(b)` のみ許可。それ以外は不正項目（`W002`）として既定値 `true` を使用 |

- `settings::toml::Value` に `Bool(bool)` を追加する。

## 3. UI モデル拡張（`ulide-ui`）

### 3.1 `StatusGit`（ステータスバー表示用：`shell.rs`）

```rust
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusGit {
    /// 整形済みの表示文字列（例: "main", "main *3 ↑2 ↓1", "a1b2c3d (detached)"）。空＝非表示。
    pub text: String,
    /// 競合または進行中操作あり（強調色判定用、通常は chrome_fg）
    pub has_conflict: bool,
}
```

### 3.2 テーマ配色トークン（`theme.rs`）

| トークン | 用途 | ライト | ダーク |
|---|---|---|---|
| `git_added` | ガター追加帯、ツリー `A`・`U` | `#1E7E34` | `#73C991` |
| `git_modified` | ツリー `M`・`R`、フォルダ変更伝播 | `#895503` | `#E2C08D` |
| `git_gutter_modified` | ガター変更帯 | `#0067C0` | `#3794FF` |
| `git_deleted` | ガター削除印、ツリー競合 `C`・フォルダ競合伝播 | `#C42B1C` | `#F14C4C` |
| `git_ignored` | ツリー無視項目 | `#8A8A8A` | `#858585` |

## 4. アプリ層状態遷移（`ulide-app::git_flow`）

```text
Idle (ワークスペースなし / 無効)
  │ open_workspace (git_status == true)
  ▼
Probing (rev-parse + status 実行中、repo_gen = N)
  ├─ NotARepo / GitUnavailable ──► Inactive (監視なし・表示なし)
  └─ Ok(RepoStatus) ─────────────► Active (ステータスバー・ツリー反映、必要なら .git 監視登録、アクティブタブの diff 要求)
       │
       ├─ ファイル保存 / ツリー操作 / 監視イベント(.git主要パス or WS内変更)
       │    └─► 200 ms ワンショットタイマー予約 (TIMER_GIT_REFRESH)
       │         └─► タイマー発火 → Refreshing (実行中なら pending = true に畳み込み)
       │
       ├─ タブ切替 / ファイル読込完了
       │    └─► 当該タブの diff が未取得 or 古い世代なら Diff 要求（clean なら 0 回で空設定）
       │
       └─ ワークスペース切替 / 設定無効化 / IDE 終了
            └─► repo_gen += 1、キャンセルフラグ立て、表示・キャッシュ全クリア
```
