# Contract: `ulide-core` Git 差分ビュー・コンフリクト解析（単位 #22）

**Module**: `crates/core/src/git.rs`, `crates/core/src/tabs.rs`, `crates/core/src/editor.rs`

## 1. ユニファイド差分パース（`core::git`）

```rust
pub fn parse_unified_diff(bytes: &[u8], truncated: bool) -> UnifiedDiff;
pub fn jump_line_list(lines: &[usize], cur_line: usize, next: bool) -> Option<usize>;
```

- **空出力**：`bytes` が空（または改行のみ）なら `UnifiedDiff::Empty`。
- **バイナリ判定**：
  - `bytes.contains(&0)` が真、または
  - 行頭が `Binary files ` で末尾が ` differ`、または `GIT binary patch` を含む場合 → `UnifiedDiff::Binary`。
- **行分類規則**：
  - `@@ ` で始まり ` @@` を含む行 → `DiffLineKind::Hunk`（`hunk_lines` にも行番号を追加）
  - ファイルヘッダ（`diff --git `, `index `, `--- `, `+++ `, `new file mode `, `deleted file mode `, `old mode `, `new mode `, `rename from `, `rename to `, `similarity index `, `copy from `, `copy to `, `\ No newline at end of file`）→ `DiffLineKind::Header`
  - 上記ヘッダ以外の `+` 始まり → `DiffLineKind::Added`
  - 上記ヘッダ以外の `-` 始まり → `DiffLineKind::Deleted`
  - その他 → `DiffLineKind::Context`
- **改行正規化**：表示用テキストは `\r\n` → `\n` に正規化してエディタバッファへ渡す。末尾の単独改行は空行を増やさないようトリムする。
- **打ち切り処理**：`truncated == true` の場合、末尾の不完全な UTF-8 バイト列を安全に切り捨てた後、末尾に `\n... (差分が大きいため 4 MiB で打ち切りました)` を `DiffLineKind::Header` として 1 行付加する。
- **ハンク移動 `jump_line_list`**：昇順の行番号列に対して、現在行より後の最初（`next == true`）または前の最後（`next == false`）を返し、端では先頭／末尾へ循環する。空スライスなら `None`。

### テーブル駆動テスト（UD01〜UD08）
| ID | 条件 | 期待結果 |
|---|---|---|
| UD01 | 空バイト列 | `UnifiedDiff::Empty` |
| UD02 | 通常 unified diff（ヘッダ・2 ハンク・追加/削除/文脈） | `Text`、各行 `DiffLineKind` と `hunk_lines` が厳密一致 |
| UD03 | `--- a/x` / `+++ b/x` と本文 `+`/`-` | ヘッダは `Header`、本文は `Added`/`Deleted` |
| UD04 | `Binary files a/x and b/x differ` | `UnifiedDiff::Binary` |
| UD05 | NUL バイト混入出力 | `UnifiedDiff::Binary` |
| UD06 | `truncated = true`（末尾が途中バイト） | 末尾に打ち切り案内行（`Header`）、パニックなし |
| UD07 | `\r\n` 混在の差分出力 | `\n` に正規化され `line_kinds.len() == lines` |
| UD08 | `jump_line_list` の順方向・逆方向・循環・空・1 件 | 期待行番号または `None` |

## 2. コンフリクト検出・行種別・移動・解決（`core::git`）

```rust
pub fn line_might_be_conflict_marker(line: &str) -> bool;
pub fn scan_conflicts(buffer: &Buffer) -> Vec<ConflictBlock>;
pub fn conflict_row_kind(blocks: &[ConflictBlock], line: usize) -> Option<ConflictRowKind>;
pub fn conflict_at_line(blocks: &[ConflictBlock], line: usize) -> Option<&ConflictBlock>;
pub fn jump_conflict(blocks: &[ConflictBlock], cur_line: usize, next: bool) -> Option<usize>;
pub fn resolve_conflict_edit(
    buffer: &Buffer,
    block: &ConflictBlock,
    choice: ConflictChoice,
) -> (usize, usize, String);
```

- **マーカー判定規則**（行末の `\r`/`\n` を除いた文字列で判定）：
  - `<<<<<<<`：`"<<<<<<<"` 完全一致または `"<<<<<<< "` / `"<<<<<<<\t"` で始まる
  - `|||||||`：`"|||||||"` 完全一致または `"||||||| "` / `"|||||||\t"` で始まる
  - `=======`：`"======="` 完全一致（末尾の空白を許さない標準形式）
  - `>>>>>>>`：`">>>>>>>"` 完全一致または `">>>>>>> "` / `">>>>>>>\t"` で始まる
- **ブロック構築状態機械**：
  - `Idle` → `<<<<<<<` で `InCurrent { start }`
  - `InCurrent` → 最初の `|||||||` で `InBase { start, base }`、`=======` で `InIncoming { start, base: None, sep }`、再度の `<<<<<<<` で前の未完結を破棄して新しい `InCurrent`
  - `InBase` → `=======` で `InIncoming { start, base: Some(base), sep }`、再度の `<<<<<<<` でやり直し
  - `InIncoming` → `>>>>>>>` で `ConflictBlock` 確定し `Idle`、再度の `<<<<<<<` で前の未完結を破棄して新しい `InCurrent`
  - EOF 到達時に未完結なら破棄。
- **`conflict_row_kind`**：昇順の `blocks` を二分探索して `line` を含むブロックを探し、`Marker` / `Current` / `Base` / `Incoming` を返す（O(log K)、表示行のみの描画で超高速）。
- **`resolve_conflict_edit`**：
  - 返却値：置換範囲の UTF-8 バイトオフセット `(start, end)` と置換後文字列 `String`（`EditorState::apply_replace_range` へそのまま渡す）。
  - 範囲：原則 `start = buffer.line_start(block.start_line)`、`end = buffer.line_start(block.end_line + 1)`（`block.end_line + 1 >= buffer.line_count()`、すなわち最終行かつ末尾改行なしの場合は `buffer.len()`）。
  - 置換文字列：
    - `Current`：`block.start_line + 1 .. block.base_line.unwrap_or(block.sep_line)` の各行（各行が持つ改行コードをそのまま連結）
    - `Incoming`：`block.sep_line + 1 .. block.end_line` の各行
    - `Both`：`Current` 本文 + `Incoming` 本文
  - **最終行（末尾改行なし）境界**：`block.end_line + 1 >= buffer.line_count()` の場合：
    - 置換後文字列が空でなく、末尾に改行が付いている場合は最終改行 1 つ（`\r\n` または `\n`）を取り除いて元の「末尾改行なし」を維持する。
    - 置換後文字列が空で、かつ `block.start_line > 0` の場合：`start = buffer.line_end(block.start_line - 1)` として直前行の末尾改行も含めて削除し、不要な末尾空行を残さない（テスト CF12 で固定）。

### テーブル駆動テスト（CF01〜CF14）
| ID | 条件 | 期待結果 |
|---|---|---|
| CF01 | コンフリクトなしファイル | 空 `Vec` |
| CF02 | 標準 2-way コンフリクト 1 件 | 正しい `start_line`, `base_line: None`, `sep_line`, `end_line` |
| CF03 | `diff3` 形式（`|||||||` あり） | `base_line: Some(...)`、`conflict_row_kind` が `Base` を返す |
| CF04 | 複数コンフリクト（2 件以上） | 昇順・互いに素、`jump_conflict` の前後移動と循環 |
| CF05 | 閉じ忘れ（`>>>>>>>` なし） | ブロックとして認識しない（空 `Vec`） |
| CF06 | 未完結 `<<<<<<<` の後に正常なブロック | 前の未完結を破棄し後ろの正常ブロックのみ認識 |
| CF07 | 行中やインデント付きの `<<<<<<<` | マーカーとして誤認識しない |
| CF08 | `resolve_conflict_edit`（Current / Incoming / Both、LF） | 期待本文と完全一致 |
| CF09 | `resolve_conflict_edit`（Current / Incoming / Both、CRLF） | CRLF を完全維持 |
| CF10 | `resolve_conflict_edit`（`diff3` 形式） | `|||||||` 領域が 3 種すべてで除去される |
| CF11 | 空側（Current が 0 行 / Incoming が 0 行）の解決 | 余分な空行を残さず解決 |
| CF12 | ファイル先頭・最終行（末尾改行あり／なし）の解決 | 改行崩れ・パニックなし |
| CF13 | `EditorState::apply_replace_range` 経由での解決＋`Undo` 1 回 | 解決前テキストへ完全復元、さらに `Redo` で再適用 |
| CF14 | `line_might_be_conflict_marker` | 4 種マーカーで true、通常行で false |

## 3. 仮想差分タブ契約（`core::tabs`）

- `Tabs::open_or_update_diff(source_path, repo_rel, text, line_kinds, hunk_lines, truncated) -> TabId`：
  - 同一 `source_path` の既存差分タブがあれば内容を置換してアクティブ化しその `TabId` を返す（重複作成しない）。
  - 無ければ新規仮想タブ（`display_override: Some("{name}（差分）")`, `read_only = true`, `saved_state = state_id`, `path = None`）を作成してアクティブ化する（起動時の空「無題-1」は置き換えない：元ファイルが開いているため通常は不要、万一開いていても仮想タブが置換対象にならないようにする）。
- `Tabs::close_diff_for_source(&mut self, source: &Path) -> Option<TabId>`：変更破棄後に該当ファイルの差分タブを閉じる。
- `Tabs::close_all_diffs(&mut self) -> Vec<TabId>`：ワークスペース切替時に全差分タブを閉じる。
