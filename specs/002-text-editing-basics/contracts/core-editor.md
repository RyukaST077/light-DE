# Contract: ulide-core の編集 API（M-004〜M-006）と表駆動テストの正

`crates/core`（`ulide-core`、`#![forbid(unsafe_code)]`、依存は `ropey`・`unicode-segmentation`・std のみ）。
ui・app から使う公開 API と、単体テスト（`crates/core/src/*.rs` の `#[cfg(test)]`、表駆動）が網羅すべき条件。SC-003 の正。

## 1. 公開 API

```rust
// buffer.rs（M-004）
pub enum Eol { Lf, CrLf }
pub struct Buffer { /* data-model §1 */ }
impl Buffer {
    pub fn new_untitled(new_eol: Eol) -> Buffer;
    pub fn from_loaded(text: String, bom: bool, lf: usize, crlf: usize, new_file_eol: Eol) -> Buffer; // 単位 #3 が使う。BRL-002 の決定表
    pub fn len(&self) -> usize;                       // バイト数
    pub fn line_count(&self) -> usize;
    pub fn line_text(&self, line: usize) -> ropey::RopeSlice<'_>;   // 改行と CRLF の CR を除く
    pub fn line_start(&self, line: usize) -> usize;   // バイト位置
    pub fn line_end(&self, line: usize) -> usize;     // 改行の直前（CRLF なら CR の前）
    pub fn line_eol(&self, line: usize) -> Option<Eol>;
    pub fn line_of(&self, pos: usize) -> usize;
    pub fn pos_to_line_col(&self, pos: usize) -> (usize, usize);   // col＝書記素数（0 始まり）
    pub fn line_col_to_pos(&self, line: usize, col: usize) -> usize; // 超えたら行末
    pub fn next_grapheme(&self, pos: usize) -> usize;  // 末尾ならそのまま
    pub fn prev_grapheme(&self, pos: usize) -> usize;  // 先頭ならそのまま
    pub fn next_word(&self, pos: usize) -> usize;      // R-03 の規則
    pub fn prev_word(&self, pos: usize) -> usize;
    pub fn word_at(&self, pos: usize) -> std::ops::Range<usize>; // ダブルクリック
    pub fn leading_ws(&self, line: usize) -> std::ops::Range<usize>; // 先頭のスペース・タブ
    pub fn insert(&mut self, at: usize, text: &str) -> Edit;   // at は文字境界でよい。書記素境界は editor が保証（ASSUMPTION A-027）
    pub fn remove(&mut self, range: std::ops::Range<usize>) -> Edit;  // 同上
    pub fn new_eol(&self) -> Eol;
    pub fn eol_summary(&self) -> EolSummary;           // 単位 #3 のステータスバー用。この単位では単体テストのみ
    pub fn revision(&self) -> u64;
    pub fn snapshot(&self) -> BufferSnapshot;          // O(1)
    pub fn content_hash(&self) -> u64;                 // FNV-1a（測定の EditorProbe 用。全体を走査するので入力経路では呼ばない）
}

// undo.rs（M-005）— data-model §4
pub const UNDO_LIMIT: usize = 10_000;
pub const MERGE_WINDOW: std::time::Duration = std::time::Duration::from_secs(1);
impl UndoHistory {
    pub fn record(&mut self, edit: Edit, kind: EditKind, now: Instant, cursor_before: Selection);
    pub fn seal(&mut self);
    pub fn begin_group(&mut self); pub fn end_group(&mut self);
    pub fn undo(&mut self, buf: &mut Buffer) -> Option<Selection>;
    pub fn redo(&mut self, buf: &mut Buffer) -> Option<Selection>;
    pub fn clear(&mut self);
    pub fn undo_len(&self) -> usize; pub fn redo_len(&self) -> usize;
}

// editor.rs（M-006）
pub enum MoveDir { Left, Right, Up, Down, LineStart, LineEnd, PageUp, PageDown, DocStart, DocEnd, WordLeft, WordRight }
pub enum EditCmd {
    Insert(String), Newline, Tab, ShiftTab,
    DeleteBack, DeleteForward, DeleteWordBack, DeleteWordForward,
    Move { dir: MoveDir, extend: bool },
    Mouse { pos: usize, clicks: u8, shift: bool }, MouseDrag { pos: usize },
    SelectAll, Undo, Redo,
}
pub struct ViewMetrics<'a> {
    pub page_lines: usize,
    pub x_of: &'a dyn Fn(usize /*line*/, usize /*pos：Buffer 全体の絶対バイト位置*/) -> f32,  // 行の本文の左端からの x（DIP、横スクロール前）（ASSUMPTION A-025）
    pub pos_at_x: &'a dyn Fn(usize /*line*/, f32) -> usize, // 書記素境界の絶対バイト位置を返す。行の範囲外は core が行内へ丸める（ASSUMPTION A-025）
}
pub struct EditOutcome { pub changed: Option<std::ops::Range<usize>>, pub lines_delta: isize,
                         pub cursor_moved: bool, pub text_changed: bool }
pub enum EditRejected { ReadOnly }
impl EditorState {
    pub fn new_untitled() -> EditorState;
    pub fn apply(&mut self, cmd: EditCmd, view: &ViewMetrics, now: Instant) -> Result<EditOutcome, EditRejected>;
    pub fn cursor_line_col(&self) -> (usize, usize);   // ステータスバー用（0 始まり）
}
```

### 1.1 上の一覧に加えて実装が公開しているもの

- `Buffer`：`from_text(&str, Eol)`、`is_empty`、`text_range(range) -> String`、`char_count(range)`、`is_grapheme_boundary(pos)`、`grapheme_floor(pos)`、`line_len_hash(line) -> (バイト数, FNV-1a)`（EditorProbe 用）、`apply(&Edit) -> bool`／`unapply(&Edit) -> bool`（Undo が使う）、`bom()`。自由関数 `fnv1a(&[u8]) -> u64`。
- `Buffer::insert`／`remove` の位置が要求するのは **文字境界だけ**。書記素境界は editor が保証する（Undo で CRLF の CR だけを戻すなど、書記素の内側の位置が正当に生じる：ASSUMPTION A-027）。
- `EditorState` の公開フィールド：`buffer`・`undo`・`sel`・`preferred_x: Option<f32>`・`read_only`（`composition` は単位 #5）。ほかに `from_buffer(Buffer)`、`undo_len()`／`redo_len()`。

## 2. EditCmd の決定表（表駆動テスト：1 行 1 ケース以上）

表記：`|` はカーソル、`[ ]` は選択（anchor→head）。内容は LF 区切り。「Undo」は直後に Undo 1 回した結果。

| # | 前の状態 | コマンド | 後の状態 | Undo 後 | 根拠 |
| -- | -- | -- | -- | -- | -- |
| E01 | `|` | Insert("abc") ×3 文字（1 文字ずつ、0.1 秒間隔） | `abc|` | `|`（1 操作） | AC-028、M-07 |
| E02 | `abc|` | DeleteBack → Move(LineStart) → DeleteForward | `|b` | — | AC-028 |
| E03 | `ab[c]`（anchor=2, head=3） | Insert("x") | `abx|` | `ab[c]` | FR-001、US2-3 |
| E04 | `[ab]c` | DeleteBack | `|c` | `[ab]c` | FR-002 |
| E05 | `|`（空） | DeleteBack ／ DeleteForward | `|`、`text_changed=false` | — | Edge |
| E06 | `a|b` | Newline | `a\n|b` | `a|b` | FR-004 |
| E07 | `    foo|` | Newline | `    foo\n    |` | `    foo|`（1 操作） | AC-034、FR-021 |
| E08 | `\tfoo|` | Newline | `\tfoo\n\t|` | — | AC-034 |
| E09 | `  |  foo`（インデント途中） | Newline | `  \n    |  foo`（先頭の空白全体を引き継ぐ） | — | A-008 |
| E10 | `[a\nb]` | Newline | `\n|` | `[a\nb]` | Edge（選択＋Enter） |
| E11 | `a|` | Tab | `a\t|` | — | FR-005 |
| E12 | `a|` | ShiftTab | `a|`（変化なし） | — | S-06 |
| E13 | `か゛|`（U+304B U+3099） | DeleteBack | `|` | — | AC-051 |
| E14 | `|👍🏽` | Move(Right) | `👍🏽|`（8 バイト進む） | — | AC-051 |
| E15 | `|👨‍👩‍👧` | Move(Right) ／ `👨‍👩‍👧|` DeleteBack | 1 書記素（18 バイト）単位 | — | AC-051 |
| E16 | `漢|字` | Move(Left) | `|漢字` | — | FR-027 |
| E17 | `a\r\n|b`（CRLF） | DeleteBack | `a|b`（CR と LF をまとめて削除） | — | M-004 §4.5 |
| E18 | `a|\r\nb` | Move(Right) | `a\r\n|b`（CR と LF の間に止まらない） | — | Edge |
| E19 | `a\rb`（単独の CR） | `line_count()` | 1 行 | — | SCR-001 §2.3 |
| E20 | `|abc` | Move(Right, extend) ×2 | `[ab]c` | — | FR-007 |
| E21 | `a[bc]`（head=3） | Move(Left, extend=false) | `a|bc` | — | A-010 |
| E22 | `a[bc]`（anchor=1, head=3） | Move(Right, extend=false) | `abc|` | — | A-010 |
| E23 | 3 行・2 行目 | Move(Up)／Move(Down) | `x_of` で同じ x の位置。短い行を通過しても `preferred_x` を保ち、長い行で戻る | — | Edge |
| E24 | 1 行目の途中 | Move(Up) | 行頭 | — | Edge |
| E25 | 最終行の途中 | Move(Down) | 行末 | — | Edge |
| E26 | `    fo|o` | Move(LineStart) ×2 | `    |foo` → `|    foo` → | — | M-006 §4.1 |
| E27 | 100 行・1 行目、page_lines=20 | Move(PageDown) | 21 行目（同じ x） | — | FR-006、A-009 |
| E28 | 任意 | Move(DocStart)／Move(DocEnd) | 先頭／末尾 | — | FR-006 |
| E29 | `foo bar| baz` | Move(WordRight)／Move(WordLeft) | `foo bar |baz` ／ `foo |bar baz` | — | R-03 |
| E30 | `foo bar|` | DeleteWordBack | `foo |` | — | FR-003 |
| E31 | `foo b|ar` | Mouse{clicks:2} | `foo [bar]` | — | S-25 |
| E32 | 2 行目の途中 | Mouse{clicks:3} | 2 行目全体（改行を含む）を選択 | — | S-25 |
| E33 | `a|bc` | Mouse{pos:3, shift:true} | `a[bc]` | — | S-25 |
| E34 | Mouse 押下 → MouseDrag(pos) | — | anchor＝押下位置、head＝pos | — | FR-008 |
| E35 | `abc` | SelectAll | `[abc]` | — | FR-010 |
| E36 | 3 回の区切られた編集 | Undo ×3 → Redo ×3 | 元 → 3 回目の後 | — | AC-031 |
| E37 | Undo の後 | Insert("z") → Redo | Redo は何もしない（`redo_len()==0`） | — | FR-017 |
| E38 | 10,001 回の区切られた編集 | Undo ×10,001 | 10,000 回まで戻り、10,001 回目は `None`。内容は 1 回目の編集後 | — | AC-032 |
| E39 | 「hello」を 0.1 秒間隔で入力 → 1.5 秒空けて「x」 | Undo | `hello|` | — | M-07 C3 |
| E40 | `ab|` を入力 → Move(Left) → Insert("c") | Undo | `a|b`（移動で区切る） | — | FR-015 |
| E41 | read_only=true | Insert／DeleteBack／Newline／Tab／Undo／Redo | `Err(ReadOnly)`、内容・履歴不変 | — | A-002、S-27 |
| E42 | read_only=true | Move／Mouse／SelectAll | 受け付ける | — | M-006 §4.1 |
| E43 | 範囲外の pos（リリース） | Mouse{pos: len+5} | 末尾に丸める、パニックしない | — | M-004 §6 |
| E44 | `a|` | Insert("\r\n") ／ Newline（new_eol=CrLf の Buffer） | 改行は `new_eol` で挿入 | — | BRL-002 |

## 3. Buffer の単体テスト（決定表・境界）

| # | 対象 | ケース |
| -- | -- | -- |
| B01 | `from_loaded` の `new_eol`（BRL-002） | LF＞CRLF → Lf ／ LF＜CRLF → CrLf ／ 同数（0,0 を含む）→ 設定値 |
| B02 | `line_count`／`line_text`／`line_eol` | 空、`a`、`a\n`、`a\r\nb`、`a\rb`、`a\n\nb` |
| B03 | `pos_to_line_col`／`line_col_to_pos` | ASCII、全角、結合文字、絵文字、col 超過で行末 |
| B04 | `next_grapheme`／`prev_grapheme` | AC-051 の 4 種、CRLF、先頭・末尾、ropey のチャンク境界をまたぐ絵文字（1 KB 超の行の中ほど） |
| B05 | `next_word`／`prev_word`／`word_at` | 英数字、記号、空白の連続、日本語（UAX #29 のまま：A-007）、行頭・行末 |
| B06 | `eol_summary` | 編集で LF・CRLF の数が増減し、全体を数え直した結果と一致（性質テスト：ランダムな 1,000 回の編集） |
| B07 | `insert`／`remove` の `Edit` | 逆適用で元に戻る（性質テスト） |
| B08 | `revision` | 編集・Undo・Redo で単調増加 |
