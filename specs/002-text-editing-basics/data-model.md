# Data Model: テキスト編集の基本（単位 #2）

永続化するデータは無い（保存は単位 #3、退避は単位 #11）。以下はすべて UI スレッドのメモリ上の状態。
位置は UTF-8 のバイトオフセット（core）、座標は DIP（ui）。物理ピクセルへの換算は `platform-win32` だけが行う。

## 1. Buffer（ulide-core `buffer.rs`、M-004）

| フィールド | 型 | 初期値（新規） | 規則 |
| -- | -- | -- | -- |
| `rope` | `ropey::Rope` | 空 | 行区切りは LF のみ（`default-features = false`）。CRLF は LF の行区切り ＋ 行末の CR として保持し、`line_text` は CR を除いて返す |
| `bom` | bool | false | この単位では常に false（開く・保存は単位 #3） |
| `new_eol` | `Eol` | `Lf` | BRL-002 4（新規 = 設定の既定値 LF：A-005） |
| `lf_count` ／ `crlf_count` | usize | 0 | `Edit` ごとに増減（全体を数え直さない） |
| `revision` | u64 | 0 | 編集・Undo・Redo のたびに +1 |

- 不変条件：すべての公開位置は文字（char）境界。`insert`／`remove` の位置が要求するのは文字境界だけ（`debug_assert`、リリースは最も近い境界へ丸める）。書記素境界は editor が保証する（Undo で CRLF の CR だけを戻すなど、書記素の内側の位置が正当に生じるため：ASSUMPTION A-027）。
- 行数 = LF の数 + 1（空でも 1 行）。

## 2. Edit（M-004 §5）

`{ at: usize, removed: String, inserted: String, revision: u64 }`。`Buffer::insert`／`remove` が返し、Undo が保持する。内容全体の複製は持たない。

## 3. Selection（M-006 §5）

`{ anchor: usize, head: usize }`（バイト位置）。`anchor == head` ならカーソルだけ。`range()` は `min..max`。
`EditorState.preferred_x: Option<f32>`：上下移動・PageUp／Down で保つ **表示上の x（DIP）**（M-006 の `preferred_col` を、全角・絵文字でも正しく保てるよう表示の x で持つ。ui が `ViewMetrics` で渡す）。左右移動・編集・クリックで None に戻す。

## 4. UndoHistory（ulide-core `undo.rs`、M-005）

| フィールド | 型 | 規則 |
| -- | -- | -- |
| `undo` | `VecDeque<Op>` | 最大 `UNDO_LIMIT = 10_000`。超えたら先頭を捨てる（EX-016） |
| `redo` | `Vec<Op>` | 新しい `record` で空にする |
| `open` | bool | 直前の Op にまとめてよいか。`seal()` で false |
| `group_depth` | u32 | `begin_group`／`end_group` の入れ子 |

`Op { edits: Vec<Edit>, kind: EditKind, cursor_before: Selection, last_at: Instant }`、`EditKind = Type | DeleteBack | DeleteForward | Other`。

選択範囲の置き換え・改行のグループは `Other` として記録する（直後の入力は新しい操作）。まとめた入力・削除は、操作内で 1 つの `Edit` に畳む（メモリは入力量に比例するだけ：ASSUMPTION A-027）。

### 4.1 まとめる条件（決定表：表駆動テストの正。M-07）

| 条件 | C1 | C2 | C3 | C4 | C5 | C6 | C7 | C8 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| 直前の Op がある・`open` | Y | Y | Y | Y | Y | Y | N | Y |
| `kind` が直前と同じで `Type`／`DeleteBack`／`DeleteForward` | Y | Y | Y | Y | N | Y | - | Y |
| 位置が連続（Type：直前の挿入の終端＝`at`／DeleteBack：直前の `at`＝今回の終端／DeleteForward：同じ `at`） | Y | N | Y | Y | - | Y | - | Y |
| 前回から 1 秒以内（`MERGE_WINDOW`） | Y | - | N | Y | - | Y | - | Y |
| 挿入に改行を含まない | Y | - | - | N | - | Y | - | Y |
| グループ中（`group_depth > 0`） | N | N | N | N | N | Y | N | N |
| **結果** | まとめる | 新しい Op | 新しい Op | 新しい Op | 新しい Op | グループの Op に追加 | 新しい Op | まとめる |

（C8 は C1 の DeleteBack／DeleteForward 版としてテストで両方確かめる。`Other` は常に新しい Op。）

### 4.2 Undo／Redo

- `undo(&mut Buffer) -> Option<Selection>`：最新の Op の `edits` を逆順に逆適用し `redo` へ移す。`cursor_before` を返す。`seal()` する。
- `redo(&mut Buffer) -> Option<Selection>`：`redo` の最新を順に適用して `undo` へ戻す。最後の `Edit` の終端（`at + inserted.len()`）をカーソルとして返す。
- 適用で食い違い（不具合）を検出したら `debug_assert`、リリースでは `clear()` して内容を守る（M-005 §6）。

## 5. EditorState（ulide-core `editor.rs`、M-006）

| フィールド | 型 | 初期値 |
| -- | -- | -- |
| `buffer` | `Buffer` | `Buffer::new_untitled(Eol::Lf)` |
| `undo` | `UndoHistory` | 空 |
| `sel` | `Selection` | `{0, 0}` |
| `preferred_x` | `Option<f32>` | None |
| `read_only` | bool | false（この単位では常に false：A-002） |

`composition` は単位 #5 で追加する。

### 5.1 EditCmd と結果（contracts/core-editor.md に全表）

`apply(cmd, &ViewMetrics, now) -> Result<EditOutcome, EditRejected>`。
`ViewMetrics { page_lines: usize, x_of: &dyn Fn(line, byte) -> f32, pos_at_x: &dyn Fn(line, f32) -> usize }`（上下移動で表示上の x を保つため、ui の LineCache が提供する。テストでは等幅の関数を渡す。位置は `Buffer` 全体の絶対バイト位置、x は行の本文の左端から：ASSUMPTION A-025）。
`EditOutcome { changed: Option<Range<usize>> /* 行 */, lines_delta: isize, cursor_moved: bool, text_changed: bool }`。

## 6. EditorView（ulide-ui `editor_view.rs`、M-030）

| フィールド | 型 | 規則 |
| -- | -- | -- |
| `top_line` | usize | `0 ..= line_count − 1`（最終行が先頭に来るまで：SCR-001 §2.3 No.6） |
| `x_offset` | f32（DIP） | `0 ..= max(0, h_extent − text_w)` |
| `h_extent` | f32 | 見えている行の最長の幅 ＋ 4 × 半角幅（A-012）。描画のたびに更新 |
| `metrics` | `EditorMetrics { line_h, digit_w, space_w, ascent }` | エディタのフォントと DPI から。`dpi_changed` で取り直す |
| `cache` | `LineCache` | 表示行 ± 64 行。キー `(line, line_revision)` |
| `click` | `ClickTracker { last_ms, last_pos, count }` | 1〜3 |
| `drag` | `Option<DragState { anchor, autoscroll: Option<(dx, dy)> }>` | ドラッグ中だけ |
| `vbar`／`hbar` | `ScrollbarState { dragging: Option<f32> }` | 自前描画のスクロールバー（A-013） |

### 6.1 レイアウト（エディタ領域 `rect` の中、DIP）

`rect`＝エディタ領域を四辺 1 DIP 内側へ縮めたもの（フォーカス枠を残す）。描画順は Shell の背景（`paint_editor_base`）→ エディタ → 他の領域・枠（`paint_chrome`）（ASSUMPTION A-026）。

| 部分 | 位置・大きさ |
| -- | -- |
| ガター（行番号） | `(rect.x, rect.y, gutter_w, rect.h − 10)`。`gutter_w = max(3, digits(line_count)) × digit_w + 16`。番号は右寄せ、右端から 8 DIP 空ける |
| 本文 | `(rect.x + gutter_w, rect.y, rect.w − gutter_w − 10, rect.h − 10)` |
| 縦スクロールバー | `(rect.right − 10, rect.y, 10, rect.h − 10)` |
| 横スクロールバー | `(rect.x + gutter_w, rect.bottom − 10, rect.w − gutter_w − 10, 10)` |
| 行 i の y | `rect.y + (i − top_line) × line_h` |
| 表示行数 | `ceil(本文の高さ / line_h)`。PageUp／Down の量は `floor(本文の高さ / line_h) − 1`（最小 1） |

### 6.2 LineCache の 1 行（R-06）

`LineEntry { revision: u64, shaped: ShapedLine, map: Option<Vec<(u32 /*元*/, u32 /*表示*/)>>, window: Option<(usize, usize, f32 /*窓の左端 x*/)> }`
- `map`：制御文字を記号に置き換えた行だけ。
- `window`：4,096 バイトを超える行だけ（前後 1,024 バイト）。

## 7. ステータスバーのカーソル位置（00_Screen_Common §3.3 No.6）

`StatusCursor { line: usize /*1 始まり*/, col: usize /*書記素、1 始まり*/ }`。エディタにフォーカスがあるときだけ表示。文字列 `行 {l}, 列 {c}` が変わったときだけステータスバーのその部分を無効化する。

## 8. AppState の追加（app::controller、M-002 の部分集合）

| フィールド | 内容 |
| -- | -- |
| `editor: ulide_core::EditorState` | 「無題-1」の内容（単位 #4 で `Tab` に入れ替える） |
| `editor_view: ulide_ui::EditorView` | 表示状態（Shell が持ってもよい。tasks で決める） |

`dispatch` の追加：`EditUndo`／`EditRedo`／`EditSelectAll` → `editor.apply` → `editor_view.after_edit(outcome)`（ensure_visible と無効化）。`Command::EditorInput`／`EditorMouse` は設けない：EditorView がキー・文字・マウスを `ulide_core::EditCmd` に変え、controller が直接 `EditorState::apply` を呼ぶ（`Command` の `Copy + Eq`・全列挙の表 `ALL` を保つため：ASSUMPTION A-024）。`Command::is_available()` に `EditUndo`・`EditRedo`・`EditSelectAll` を加える（FR-018。他の `Edit*` は単位 #5・#7）。

## 9. 測定用の状態（測定時だけ、platform-win32 `perf.rs`）

| 名前 | 内容 |
| -- | -- |
| `InputLog { pending: Vec<i64>, samples: Vec<(i64, i64)> }` | `ULIDE_PERF_READY` と `ULIDE_PERF_INPUT_LOG` の両方があるときだけ作る。上限 100,000 組 |
| `EditorProbe` 応答 | `{hash: u64 /*FNV-1a*/, len, lines, line, col, sel: (from, to), top, dpi, line_len, line_hash, text_left, text_top, line_h}`（contracts/perf-cli.md §3。`line_len`・`line_hash` は要求の行、`text_left`・`text_top`・`line_h` は本文の寸法 DIP：ASSUMPTION A-021）。内容そのものは含めない |
