# M-006 editor

← FNC-016、FNC-017、FNC-018、FNC-019、FNC-023、FNC-024、FR-020〜024、FR-026、FR-039、FR-040、BRL-002、SCR-001（エディタ）、IF-003、IF-005、ASM-063、NFR-005 ／ 07 共通 §3.6、§3.8、仮置き S-06、S-25、S-27、I-11 ／ → [M-004 buffer](M-004_buffer.md)、[M-005 undo](M-005_undo.md)、[M-010 tabs](M-010_tabs.md)、[M-030 ui_editor_view](M-030_ui_editor_view.md)

## 1. 概要
1 タブの編集状態（バッファ＋カーソル・選択＋Undo）に対する操作を実装する。文字入力・削除・改行（自動インデント）・カーソル移動・範囲選択・コピー／切り取り／貼り付けのテキスト変換・Undo／Redo を、書記素単位（FR-040）で行う。読み取り専用のタブでは内容を変える操作を拒否する（FR-020、仮置き S-27）。UI スレッドで同期に実行し、1 回の操作はマイクロ秒〜数ミリ秒で終える（NFR-005）。

## 2. パッケージ/配置
- **Package**：`ulide-core`
- **File**：`crates/core/src/editor.rs`

## 3. 依存関係 (Dependencies)
- `buffer::Buffer`（M-004）：内容と位置変換
- `undo::UndoHistory`（M-005）：履歴
- クリップボード（IF-003）は使わない。コピー・貼り付けの文字列の変換だけを行い、OS との受け渡しは M-030 が M-024 を使って行う

## 4. 公開メソッド/関数定義
### 4.1 EditorState::apply
#### 概要
1 つの編集コマンド（`editor.input`／`edit.*`）を適用する。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| cmd | `EditCmd` | 〇 | §5 の列挙 |
| view | `ViewMetrics` | 〇 | 表示行数（PageUp／PageDown の移動量）と、上下移動の基準となる表示上の桁（M-030 が渡す） |
| now | `Instant` | 〇 | Undo のまとめに使う |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Result<EditOutcome, EditRejected>` | `EditOutcome { changed: Option<Range<line>>, cursor_moved: bool }`。読み取り専用で拒否した場合は `EditRejected::ReadOnly`（呼び出し側が I-006 を出す） |
#### 処理フロー/ロジック
1. **読み取り専用の判定**：`read_only` かつ内容を変えるコマンド（`Insert`、`Delete*`、`Newline`、`Tab`、`Paste`、`Cut`、`Undo`、`Redo`）なら `EditRejected::ReadOnly`。移動・選択・コピーは受け付ける。
2. **選択範囲がある状態での入力**：選択範囲を削除してから挿入し、Undo では 1 操作にまとめる（`begin_group`／`end_group`）。
3. **コマンド別**：

| コマンド | 処理 |
| -- | -- |
| `Insert(text)` | IME 確定・`WM_CHAR` の文字列を挿入（`EditKind::Type`。IME 確定は `Other`） |
| `Newline` | `new_eol` の改行 ＋ 直前の行（カーソルのある行）の先頭の空白（スペース・タブの連続）を挿入（FR-026）。1 操作 |
| `Tab` | タブ文字 1 つを挿入（仮置き S-06）。Shift+Tab は何もしない |
| `DeleteBack` / `DeleteForward` | 選択があれば削除。無ければ前／次の書記素 1 つ（CRLF は 1 つとして削除） |
| `DeleteWordBack` / `DeleteWordForward` | 前／次の単語境界まで削除 |
| `Move(dir, extend)` | 左右：書記素、上下：表示上の桁を保って隣の行、Home：行頭の空白の後 ⇄ 行頭の切り替え、End：行末、PageUp/Down：表示行数ぶん、Ctrl+Home/End：先頭・末尾、Ctrl+←→：単語。`extend` なら選択を伸ばす（FR-022）。Undo を `seal` |
| `Mouse(pos, clicks, shift)` | 1 回：カーソル移動（Shift なら選択の拡張）、2 回：単語選択、3 回：行選択（仮置き S-25）。ドラッグは `MouseDrag(pos)` で選択を伸ばす |
| `SelectAll` | 全体を選択 |
| `Undo` / `Redo` | M-005 |
| `Select { anchor, head }` | 単位 #7 の注記（specs/007-find-replace、R-04）：検索の一致を選ぶ。内容を変えない（編集ではない）ので読み取り専用でも受け付ける。位置は書記素ではなく文字境界に丸める（書記素の途中から始まる一致も選べる）。Undo を `seal` |
| `ReplaceRanges { ranges, text }` | 単位 #7 の注記（R-04）：複数の範囲を同じ文字列に置き換える（1 件置換・すべて置換）。Undo は 1 グループ（`EditKind::Other`）、置換は末尾の範囲から先頭へ。読み取り専用は `ReadOnly` で拒否（検索側は I-006 を出さない：F21）。`ranges` が空なら何もしない 一致が密（64 件以上・区間 ÷ 件数 ≤ 48 バイト）なら区間を 1 つの `Edit` で置き換える（結果は同じ。10 MB・135 万件で 40 ms：A-030）。 |

4. 変更があれば `changed` に影響した行の範囲を入れる（構文ハイライト・再レイアウトの対象：M-008、M-030）。

### 4.2 EditorState::copy_text
#### 概要
選択範囲の文字列をクリップボード用に作る。
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Option<String>` | 選択が無ければ `None`。改行は LF・CRLF とも CRLF にそろえる（仮置き I-11） |
- 実装の注記（単位 #5、specs/005-clipboard-ime、A-018）：`copy_text` は選択範囲の生の文字列をそのまま返す。CRLF へのそろえは `set_text`（M-024）だけで行う（仮置き M-44）。貼り付け・切り取りは Undo の 1 操作（A-007）。

### 4.3 EditorState::cut_commit
#### 概要
切り取り：M-030 がクリップボードへの設定に成功した後に呼び、選択範囲を削除する（IF-003 §3：失敗したら内容を変えない）。読み取り専用なら `EditRejected::ReadOnly`。

### 4.4 EditorState::paste
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| text | `&str` | 〇 | クリップボードの文字列（M-024 が UTF-16 → UTF-8 に変換済み、不正なサロゲートは U+FFFD） |
#### 処理フロー/ロジック
1. CRLF・CR・LF を `new_eol` にそろえる（仮置き I-11）。
2. 選択範囲を置き換えて挿入（1 操作）。

### 4.5 EditorState::set_composition / clear_composition
#### 概要
IME の変換中文字列を保持する（表示専用。バッファは変えない：IF-005 §4）。`set_composition(text, attrs, clauses, cursor)`、`clear_composition()`。カーソル移動・タブ切り替え時は呼び出し側が先に IME を確定させる（仮置き I-22）。
- 実装の注記（単位 #5、specs/005-clipboard-ime、A-014）：変換中の文字列は core の `EditorState.composition` ではなく、ui の `EditorView.ime`（持ち主のタブ付き：M-030 §4.1）に置く。そのため `set_composition`／`clear_composition` は core には無い。確定（`commit_ime`）は文字入力と同じ経路（`EditKind::Type` のまとめ）で挿入する。`normalize_eol`（改行のそろえ）と `sanitize_ime`（変換結果の制御文字の除去）は core の純粋関数。

## 5. 内部構造 (Struct/Member)
```rust
pub struct EditorState {
    pub buffer: Buffer,                 // M-004
    pub undo: UndoHistory,              // M-005
    pub sel: Selection,
    pub preferred_col: Option<u32>,     // 上下移動で保つ表示上の桁
    pub read_only: bool,
    pub composition: Option<Composition>,
}

#[derive(Clone, Copy)]
pub struct Selection { pub anchor: usize, pub head: usize }   // バイト位置。anchor == head ならカーソルのみ

pub enum EditCmd {
    Insert(String), Newline, Tab, ShiftTab,
    DeleteBack, DeleteForward, DeleteWordBack, DeleteWordForward,
    Move { dir: MoveDir, extend: bool },
    Mouse { pos: usize, clicks: u8, shift: bool }, MouseDrag { pos: usize },
    SelectAll, Undo, Redo,
    MoveLines { down: bool }, CopyLines { down: bool }, DeleteLines, SelectLine,
    InsertLine { above: bool }, Indent { outdent: bool, unit: Indent },
    ToggleComment { token: &'static str }, GotoLine { line: usize, col: Option<usize> },
}

// 行の編集（specs/017、2026-12-06）。対象は選択にかかる行（選択が無ければカーソルの行）。改行コードは保つ。
// MoveLines：行を 1 行上／下へ。先頭・末尾では何もしない。 CopyLines：行を上／下に複製。
// DeleteLines：行を削除。 SelectLine：行全体を選択（内容は変えない）。
// InsertLine：行の下／上に空行を挿入しカーソルを置く。 Indent：行頭に unit を足す／外す（unit＝Tab か Spaces(n)）。
// ToggleComment：全行がコメントなら外し、そうでなければ付ける。 GotoLine：行（と列）へカーソルを移す（内容は変えない）。
// 取り消し：内容を変える編集は 1 回の置換にして履歴に 1 件だけ記録する（1 操作＝元に戻す 1 回）。

pub enum MoveDir { Left, Right, Up, Down, LineStart, LineEnd, PageUp, PageDown, DocStart, DocEnd, WordLeft, WordRight }

pub enum EditRejected { ReadOnly }
```
- 実装の注記（単位 #2、A-025）：`preferred_col` は表示上の x（DIP）の `preferred_x: Option<f32>` で持つ（全角・絵文字でも保てる。左右移動・編集・クリックで `None`）。`ViewMetrics` の `x_of`／`pos_at_x` が受け渡す位置は `Buffer` 全体の絶対バイト位置（行内の相対位置ではない）、x は行の本文の左端からの値（横スクロール前）。
- 実装の注記（単位 #2）：`composition` は単位 #5 で加える（A-003）。この単位の `EditorState` は `buffer`・`undo`・`sel`・`preferred_x`・`read_only`。
- 実装の注記（単位 #5、A-014）：上の `composition` は結局 core には加えず、ui の `EditorView.ime` に置いた（§4.5）。`EditorState` は単位 #2 のままの構成。

## 6. エラーハンドリング
- 読み取り専用：`EditRejected::ReadOnly`（I-006）。
- その他の失敗は無い（メモリ確保の失敗は Rust の既定どおり中断）。範囲外の位置は M-004 が丸める。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #2 の実装に合わせた注記（`preferred_x`、`ViewMetrics` の絶対位置 A-025、`composition` の送り） | — |
| 1.2 | 2026-11-29 | 単位 #5（specs/005-clipboard-ime）の実装に合わせた注記（`copy_text` は生の文字列 A-018、変換中の文字列は ui の `EditorView.ime` A-014、貼り付け・切り取りは 1 操作 A-007） | — |
| 1.3 | 2026-11-30 | 単位 #7（specs/007-find-replace）の実装に合わせた注記（`EditCmd::Select`・`EditCmd::ReplaceRanges` R-04） | — |
| 1.4 | 2026-12-06 | specs/017-vscode-keybindings：`EditCmd` に行の編集を追加（1 操作は 1 回の置換で履歴に 1 件） | — |
