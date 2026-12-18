//! M-006 editor：カーソル・選択・編集コマンドの実行（contracts/core-editor.md の決定表が正）。
//!
//! 入力の解釈（キー → `EditCmd`）は ui・app の役目。ここは OS にも描画にも依存せず、
//! 位置はバイトオフセット、上下移動で保つ列は表示上の x（DIP）で扱う（data-model §3、§5）。

use std::borrow::Cow;
use std::ops::Range;
use std::time::Instant;

use crate::buffer::{Buffer, Eol, Span};
use crate::editor::lines::{Indent, line_span};
use crate::undo::{EditKind, UndoHistory};

pub mod lines;

/// 選択範囲（M-006 §5）。`anchor == head` ならカーソルだけ。`head` がカーソルの位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// 選択の起点（バイト位置）
    pub anchor: usize,
    /// カーソル（バイト位置）
    pub head: usize,
}

impl Selection {
    /// `pos` にカーソルだけを置く。
    pub fn caret(pos: usize) -> Selection {
        Selection {
            anchor: pos,
            head: pos,
        }
    }

    /// `min..max`。
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// 選択が空（カーソルだけ）か。
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// カーソル移動の向き（FR-006、FR-007、FR-027）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveDir {
    /// ←（書記素単位：AC-051）
    Left,
    /// →
    Right,
    /// ↑（表示上の x を保つ）
    Up,
    /// ↓
    Down,
    /// Home：最初の非空白 ⇄ 行頭（E26）
    LineStart,
    /// End
    LineEnd,
    /// PageUp（`ViewMetrics::page_lines` 行）
    PageUp,
    /// PageDown
    PageDown,
    /// Ctrl+Home
    DocStart,
    /// Ctrl+End
    DocEnd,
    /// Ctrl+←（R-03）
    WordLeft,
    /// Ctrl+→
    WordRight,
}

/// すべて置換を 1 つの区間の置き換えにする最小の件数（`EditCmd::ReplaceRanges`）。
pub const DENSE_MIN: usize = 64;
/// すべて置換を 1 つの区間の置き換えにする密度（区間の長さ ÷ 件数の上限、バイト）。
pub const DENSE_BYTES: usize = 48;

/// 編集コマンド（M-006 §3。contracts/core-editor.md §2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditCmd {
    /// 文字列の挿入（選択があれば置き換え。改行は `Buffer::new_eol` に揃える：E44）
    Insert(String),
    /// Enter（`new_eol` ＋ 行頭の空白をそのまま引き継ぐ：FR-021、A-008）
    Newline,
    /// Tab（`\t` を挿入：FR-005）
    Tab,
    /// Shift+Tab（この単位では何もしない：S-06）
    ShiftTab,
    /// BackSpace（選択があれば選択を削除。なければ 1 書記素）
    DeleteBack,
    /// Delete
    DeleteForward,
    /// Ctrl+BackSpace
    DeleteWordBack,
    /// Ctrl+Delete
    DeleteWordForward,
    /// カーソル移動（`extend` は Shift 付き）
    Move {
        /// 向き
        dir: MoveDir,
        /// 選択を伸ばすか
        extend: bool,
    },
    /// マウスのクリック（`clicks` は 1〜3。`shift` は選択の拡張）
    Mouse {
        /// クリック位置（バイト。範囲外は丸める：E43）
        pos: usize,
        /// 連続クリック回数
        clicks: u8,
        /// Shift 付きか
        shift: bool,
    },
    /// マウスのドラッグ（カーソルだけ動かす）
    MouseDrag {
        /// ドラッグ先（バイト）
        pos: usize,
    },
    /// 全選択（FR-010）
    SelectAll,
    /// 元に戻す
    Undo,
    /// やり直す
    Redo,
    /// 選択を `anchor`→`head` にする（検索で一致を選ぶ：単位 #7、R-04）。内容を変えない（読み取り専用でも可）。
    /// 範囲外は末尾へ、文字の途中は前の文字境界へ丸める。書記素の途中は丸めない（結合文字の途中の一致も選べる：M-18）。
    Select {
        /// 選択の起点（バイト）
        anchor: usize,
        /// カーソル側（バイト）
        head: usize,
    },
    /// 昇順・重ならない `ranges` をすべて `text` に置き換え、Undo の 1 操作にする（単位 #7、R-04）。
    /// 読み取り専用は拒否。`ranges` が空なら何もしない（履歴も積まない：A-003）。
    /// 選択は、1 件なら置換後の文字列の直後のカーソル、複数なら元のカーソルを長さの差だけずらした位置（A-017）。
    /// 改行の正規化はしない（置換語は改行を含まない：S-35）。
    ReplaceRanges {
        /// 置き換える範囲（昇順・重ならない。範囲外・順序違いの要素は捨てる）
        ranges: Vec<Range<usize>>,
        /// 置換語
        text: String,
    },
    /// Alt+↑／↓：選択がかかる行を 1 行上／下へ動かす（選択も一緒に動く）。文書の先頭／末尾では何もしない。
    MoveLines {
        /// 下へ動かすか
        down: bool,
    },
    /// Shift+Alt+↑／↓：選択がかかる行を複製する（下：選択は複製側へ。上：選択は上側の複製に残る）。
    CopyLines {
        /// 下へ複製するか
        down: bool,
    },
    /// Ctrl+Shift+K：選択がかかる行を改行ごと削除する。カーソルは次の行の行頭（最終行なら新しい最終行の行頭）。
    DeleteLines,
    /// Ctrl+L：選択を行全体（次の行の行頭まで）に広げる。内容を変えない。
    SelectLine,
    /// Ctrl+Enter／Ctrl+Shift+Enter：行を分けずに、行頭の空白を引き継いだ空行を下／上に挿入する。
    InsertLine {
        /// 上に挿入するか
        above: bool,
    },
    /// Ctrl+]／Ctrl+[：選択がかかる空でない行の字下げを増やす／減らす。
    Indent {
        /// 字下げを減らすか
        outdent: bool,
        /// 字下げの単位
        unit: Indent,
    },
    /// Ctrl+/：選択がかかる行の行コメントを切り替える。
    ToggleComment {
        /// コメント記号（`lines::comment_token` の値）
        token: &'static str,
    },
    /// 指定の行・列へカーソルを置く。内容を変えない。範囲外は丸める。
    GotoLine {
        /// 行（0 始まり）
        line: usize,
        /// 列（0 始まり、書記素単位。`None` は 0）
        col: Option<usize>,
    },
}

impl EditCmd {
    /// 内容や履歴を変えうるコマンドか（読み取り専用では拒否：A-002）。
    fn is_edit(&self) -> bool {
        !matches!(
            self,
            EditCmd::Move { .. }
                | EditCmd::Mouse { .. }
                | EditCmd::MouseDrag { .. }
                | EditCmd::SelectAll
                | EditCmd::Select { .. }
                | EditCmd::SelectLine
                | EditCmd::GotoLine { .. }
        )
    }
}

/// ui が渡す表示の情報（上下移動で表示上の x を保つため：data-model §5.1）。
pub struct ViewMetrics<'a> {
    /// PageUp／PageDown で動く行数（ui は `floor(表示行数) - 1`、最小 1 を渡す）
    pub page_lines: usize,
    /// `(行, バイト位置)` → 行頭からの x（DIP）。位置は `Buffer` 全体の絶対位置
    pub x_of: &'a dyn Fn(usize, usize) -> f32,
    /// `(行, x)` → その x に最も近い書記素境界の絶対位置（`Buffer` 全体の絶対バイト位置）。
    /// 行の範囲に収まらない値は core が行内へ丸める
    pub pos_at_x: &'a dyn Fn(usize, f32) -> usize,
}

/// `apply` の結果（描画の無効化に使う：data-model §5.1）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditOutcome {
    /// 内容が変わった行の範囲（編集後のバッファでの行番号）。内容が変わらなければ `None`
    pub changed: Option<Range<usize>>,
    /// 行数の増減（編集後 − 編集前）
    pub lines_delta: isize,
    /// 選択（カーソル）が変わったか
    pub cursor_moved: bool,
    /// 内容が変わったか
    pub text_changed: bool,
}

/// 編集の拒否の理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditRejected {
    /// 読み取り専用（A-002、S-27）
    ReadOnly,
}

/// 1 つのバッファの編集状態（M-006 §5）。
#[derive(Debug)]
pub struct EditorState {
    /// テキスト
    pub buffer: Buffer,
    /// Undo／Redo の履歴
    pub undo: UndoHistory,
    /// 選択（`head` がカーソル）
    pub sel: Selection,
    /// 上下移動で保つ表示上の x（DIP）。左右移動・編集・クリックで `None`
    pub preferred_x: Option<f32>,
    /// 読み取り専用（A-002）。編集・Undo・Redo を拒否し、移動・選択は受け付ける
    pub read_only: bool,
}

/// 挿入するテキストの改行（CRLF・単独の CR・LF）を `eol` に揃える（I-11、data-model §1.2）。
/// `\r\n` は 1 つの改行として数える。改行が無ければ借用のまま（確保しない）。
pub fn normalize_eol(text: &str, eol: Eol) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let Some(first) = bytes.iter().position(|&b| b == b'\r' || b == b'\n') else {
        return Cow::Borrowed(text);
    };
    let nl = eol.as_str();
    let mut out = String::with_capacity(text.len() + text.len() / 16 + 8);
    let mut start = 0;
    let mut i = first;
    while i < bytes.len() {
        if bytes[i] == b'\r' || bytes[i] == b'\n' {
            // CR・LF は ASCII なので、ここは必ず文字の境界
            out.push_str(&text[start..i]);
            out.push_str(nl);
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            start = i + 1;
        }
        i += 1;
    }
    out.push_str(&text[start..]);
    Cow::Owned(out)
}

/// `EditCmd::Insert` 用：`\r\n`・`\n` だけを `eol` に揃える（単独の CR はそのまま：E44c）。
fn unify_lf(text: &str, eol: Eol) -> Cow<'_, str> {
    if !text.contains('\n') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => out.push_str(eol.as_str()),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// IME の確定文字列を挿入できる形にする（A-012、data-model §1.3）：改行は `eol` に揃え、
/// TAB は残し、それ以外の C0 制御文字（NUL を含む）と DEL は捨てる。
pub fn sanitize_ime(text: &str, eol: Eol) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(eol.as_str());
            }
            '\n' => out.push_str(eol.as_str()),
            '\t' => out.push('\t'),
            c if (c as u32) < 0x20 || c == '\u{7F}' => {}
            c => out.push(c),
        }
    }
    out
}

impl EditorState {
    /// 「無題」の空の状態（`Buffer::new_untitled(Eol::Lf)`、カーソルは先頭）。
    pub fn new_untitled() -> EditorState {
        EditorState::from_buffer(Buffer::new_untitled(Eol::Lf))
    }

    /// 既存のバッファから作る（開いたファイル：単位 #3）。カーソルは先頭。
    pub fn from_buffer(buffer: Buffer) -> EditorState {
        EditorState {
            buffer,
            undo: UndoHistory::new(),
            sel: Selection::caret(0),
            preferred_x: None,
            read_only: false,
        }
    }

    /// 開いたファイルから作る（M-009、BRL-001 C4：`read_only` なら編集・Undo・Redo を拒否）。カーソルは先頭。
    pub fn from_loaded(buffer: Buffer, read_only: bool) -> EditorState {
        let mut e = EditorState::from_buffer(buffer);
        e.read_only = read_only;
        e
    }

    /// カーソルの (行, 列)（0 始まり。列は書記素数。ステータスバー用）。
    pub fn cursor_line_col(&self) -> (usize, usize) {
        self.buffer.pos_to_line_col(self.sel.head)
    }

    /// Undo できる操作の数。
    pub fn undo_len(&self) -> usize {
        self.undo.undo_len()
    }

    /// Redo できる操作の数。
    pub fn redo_len(&self) -> usize {
        self.undo.redo_len()
    }

    /// コマンドを 1 つ実行する（M-006 §4）。`now` は Undo のまとめ判定に使う（呼び出し側が渡す）。
    pub fn apply(
        &mut self,
        cmd: EditCmd,
        view: &ViewMetrics,
        now: Instant,
    ) -> Result<EditOutcome, EditRejected> {
        if self.read_only && cmd.is_edit() {
            return Err(EditRejected::ReadOnly);
        }
        let old_sel = self.sel;
        let old_lines = self.buffer.line_count();
        let old_rev = self.buffer.revision();
        let mut span = Span::default();
        let mut from_history = false;

        match cmd {
            EditCmd::Insert(text) => {
                let text = unify_lf(&text, self.buffer.new_eol()).into_owned();
                self.replace_selection(&text, EditKind::Type, now, &mut span);
            }
            EditCmd::Tab => self.replace_selection("\t", EditKind::Type, now, &mut span),
            EditCmd::ShiftTab => {}
            EditCmd::Newline => self.newline(now, &mut span),
            EditCmd::DeleteBack => {
                let before = self.sel;
                if !before.is_empty() {
                    self.delete_selection(now, &mut span);
                } else if before.head > 0 {
                    let start = self.buffer.prev_grapheme(before.head);
                    self.remove(
                        start..before.head,
                        EditKind::DeleteBack,
                        now,
                        before,
                        &mut span,
                    );
                    self.sel = Selection::caret(start);
                }
                self.preferred_x = None;
            }
            EditCmd::DeleteForward => {
                let before = self.sel;
                if !before.is_empty() {
                    self.delete_selection(now, &mut span);
                } else if before.head < self.buffer.len() {
                    let end = self.buffer.next_grapheme(before.head);
                    self.remove(
                        before.head..end,
                        EditKind::DeleteForward,
                        now,
                        before,
                        &mut span,
                    );
                }
                self.preferred_x = None;
            }
            EditCmd::DeleteWordBack => {
                let before = self.sel;
                if !before.is_empty() {
                    self.delete_selection(now, &mut span);
                } else {
                    let start = self.buffer.prev_word(before.head);
                    self.remove(start..before.head, EditKind::Other, now, before, &mut span);
                    self.sel = Selection::caret(start.min(before.head));
                }
                self.preferred_x = None;
            }
            EditCmd::DeleteWordForward => {
                let before = self.sel;
                if !before.is_empty() {
                    self.delete_selection(now, &mut span);
                } else {
                    let end = self.buffer.next_word(before.head);
                    self.remove(before.head..end, EditKind::Other, now, before, &mut span);
                }
                self.preferred_x = None;
            }
            EditCmd::Move { dir, extend } => {
                self.undo.seal();
                self.do_move(dir, extend, view);
            }
            EditCmd::Mouse { pos, clicks, shift } => {
                self.undo.seal();
                self.mouse(pos, clicks, shift);
            }
            EditCmd::MouseDrag { pos } => {
                self.undo.seal();
                let pos = self.buffer.grapheme_floor(pos);
                self.sel.head = pos;
                self.preferred_x = None;
            }
            EditCmd::SelectAll => {
                self.undo.seal();
                self.sel = Selection {
                    anchor: 0,
                    head: self.buffer.len(),
                };
                self.preferred_x = None;
            }
            EditCmd::Select { anchor, head } => {
                self.undo.seal();
                self.sel = Selection {
                    anchor: self.buffer.clamp(anchor),
                    head: self.buffer.clamp(head),
                };
                self.preferred_x = None;
            }
            EditCmd::ReplaceRanges { ranges, text } => {
                self.replace_ranges(&ranges, &text, now, &mut span);
            }
            EditCmd::MoveLines { down } => self.move_lines(down, now, &mut span),
            EditCmd::CopyLines { down } => self.copy_lines(down, now, &mut span),
            EditCmd::DeleteLines => self.delete_lines(now, &mut span),
            EditCmd::SelectLine => {
                self.undo.seal();
                let (first, last) = line_span(&self.buffer, self.sel);
                self.sel = Selection {
                    anchor: self.buffer.line_start(first),
                    head: self.line_after(last),
                };
                self.preferred_x = None;
            }
            EditCmd::InsertLine { above } => self.insert_line(above, now, &mut span),
            EditCmd::Indent { outdent, unit } => self.indent_lines(outdent, unit, now, &mut span),
            EditCmd::ToggleComment { token } => self.toggle_comment(token, now, &mut span),
            EditCmd::GotoLine { line, col } => {
                self.undo.seal();
                let line = line.min(self.buffer.line_count() - 1);
                self.sel = Selection::caret(self.buffer.line_col_to_pos(line, col.unwrap_or(0)));
                self.preferred_x = None;
            }
            EditCmd::Undo => {
                from_history = true;
                if let Some(s) = self.undo.undo(&mut self.buffer) {
                    self.sel = self.clamp_sel(s);
                }
                self.preferred_x = None;
            }
            EditCmd::Redo => {
                from_history = true;
                if let Some(s) = self.undo.redo(&mut self.buffer) {
                    self.sel = self.clamp_sel(s);
                }
                self.preferred_x = None;
            }
        }

        let span = if from_history {
            self.undo.last_span()
        } else {
            span.0
        };
        Ok(self.outcome(old_sel, old_lines, old_rev, span))
    }

    /// 編集後の `EditOutcome`（`span` は変わったバイト範囲）。
    fn outcome(
        &self,
        old_sel: Selection,
        old_lines: usize,
        old_rev: u64,
        span: Option<(usize, usize)>,
    ) -> EditOutcome {
        let text_changed = self.buffer.revision() != old_rev;
        let changed = match span {
            Some((lo, hi)) if text_changed => {
                let first = self.buffer.line_of(lo);
                let last = self.buffer.line_of(hi);
                Some(first..last + 1)
            }
            _ => None,
        };
        EditOutcome {
            changed,
            lines_delta: self.buffer.line_count() as isize - old_lines as isize,
            cursor_moved: self.sel != old_sel,
            text_changed,
        }
    }

    /// 選択範囲の文字列をバッファのまま返す（CRLF は CRLF のまま：R-03）。選択が無ければ `None`。
    /// 読み取り専用でも使える（FR-010）。
    pub fn copy_text(&self) -> Option<String> {
        if self.sel.is_empty() {
            return None;
        }
        Some(self.buffer.text_range(self.sel.range()))
    }

    /// 切り取りの確定（クリップボードへの設定に成功した後だけ呼ぶ）。選択を削除し、カーソルは削除位置。
    /// 前後を `seal` し、`Other` の 1 操作にする（A-007）。
    pub fn cut_commit(&mut self, now: Instant) -> Result<EditOutcome, EditRejected> {
        if self.read_only {
            return Err(EditRejected::ReadOnly);
        }
        let old = (self.sel, self.buffer.line_count(), self.buffer.revision());
        let mut span = Span::default();
        if !self.sel.is_empty() {
            self.undo.seal();
            self.delete_selection(now, &mut span);
            self.undo.seal();
            self.preferred_x = None;
        }
        Ok(self.outcome(old.0, old.1, old.2, span.0))
    }

    /// 貼り付け：改行を `new_eol` に揃え、選択を置き換える（無ければカーソル位置に挿入）。
    /// 削除＋挿入を前後と独立した `Other` の 1 操作にする（A-007）。カーソルは挿入の終端。
    pub fn paste(&mut self, text: &str, now: Instant) -> Result<EditOutcome, EditRejected> {
        if self.read_only {
            return Err(EditRejected::ReadOnly);
        }
        let text = normalize_eol(text, self.buffer.new_eol());
        let old = (self.sel, self.buffer.line_count(), self.buffer.revision());
        let mut span = Span::default();
        if !text.is_empty() {
            let before = self.sel;
            let r = before.range();
            self.undo.seal();
            self.undo.begin_group();
            self.remove(r.clone(), EditKind::Other, now, before, &mut span);
            self.insert(r.start, &text, EditKind::Other, now, before, &mut span);
            self.undo.end_group();
            self.undo.seal();
            self.sel = Selection::caret(r.start + text.len());
            self.preferred_x = None;
        }
        Ok(self.outcome(old.0, old.1, old.2, span.0))
    }

    /// IME の確定文字列の挿入（A-012）。`sanitize_ime` の結果が空なら何もしない。
    /// それ以外は文字入力（`Type`、選択は置き換え）と同じ経路なので、直前の入力とのまとめ方も同じ。
    pub fn commit_ime(&mut self, text: &str, now: Instant) -> Result<EditOutcome, EditRejected> {
        if self.read_only {
            return Err(EditRejected::ReadOnly);
        }
        let text = sanitize_ime(text, self.buffer.new_eol());
        let old = (self.sel, self.buffer.line_count(), self.buffer.revision());
        let mut span = Span::default();
        if !text.is_empty() {
            self.replace_selection(&text, EditKind::Type, now, &mut span);
        }
        Ok(self.outcome(old.0, old.1, old.2, span.0))
    }

    /// 指定バイト範囲 `start_byte..end_byte` を `text` で置き換え、単一の Undo 操作にする（単位 #22）。
    ///
    /// 改行コードの正規化は行わない（呼び出し側が元の改行を維持した文字列を渡す）。
    /// 適用後、カーソルを置換開始位置 `start_byte`（バッファ長以下へクランプ）に置き、選択を解除する。
    pub fn apply_replace_range(
        &mut self,
        start_byte: usize,
        end_byte: usize,
        text: &str,
        now: Instant,
    ) -> Result<EditOutcome, EditRejected> {
        if self.read_only {
            return Err(EditRejected::ReadOnly);
        }
        let old = (self.sel, self.buffer.line_count(), self.buffer.revision());
        let mut span = Span::default();
        if start_byte <= end_byte {
            let start = self.buffer.clamp(start_byte);
            let end = self.buffer.clamp(end_byte);
            if start < end || !text.is_empty() {
                self.replace_ranges(std::slice::from_ref(&(start..end)), text, now, &mut span);
                self.sel = Selection::caret(self.buffer.clamp(start));
                self.preferred_x = None;
            }
        }
        Ok(self.outcome(old.0, old.1, old.2, span.0))
    }

    fn clamp_sel(&self, s: Selection) -> Selection {
        let len = self.buffer.len();
        Selection {
            anchor: s.anchor.min(len),
            head: s.head.min(len),
        }
    }

    /// 削除して `Edit` を履歴へ記録する。空の範囲は何もしない。
    fn remove(
        &mut self,
        r: Range<usize>,
        kind: EditKind,
        now: Instant,
        before: Selection,
        span: &mut Span,
    ) {
        if r.is_empty() {
            return;
        }
        let e = self.buffer.remove(r);
        span.note(e.at, e.removed.len(), 0);
        self.undo.record(e, kind, now, before);
    }

    /// 挿入して `Edit` を履歴へ記録する。
    fn insert(
        &mut self,
        at: usize,
        text: &str,
        kind: EditKind,
        now: Instant,
        before: Selection,
        span: &mut Span,
    ) {
        if text.is_empty() {
            return;
        }
        let e = self.buffer.insert(at, text);
        span.note(e.at, 0, e.inserted.len());
        self.undo.record(e, kind, now, before);
    }

    /// `EditCmd::ReplaceRanges`：末尾の範囲から先頭へ `Buffer::replace` し、1 つの Undo の操作にする。
    /// 一致が密なとき（[`DENSE_MIN`] 件以上で、先頭から末尾までが 1 件あたり [`DENSE_BYTES`] 以下）は、その区間を
    /// 1 つの `Edit` で置き換える（時間・Undo のメモリの節約。内容・選択・Undo の結果は同じ）。
    /// 範囲外・重なり・順序違いの要素は捨てる（末尾側から見て、直前に処理した範囲の先頭より前に収まるものだけを使う）。
    fn replace_ranges(
        &mut self,
        ranges: &[Range<usize>],
        text: &str,
        now: Instant,
        span: &mut Span,
    ) {
        if ranges.is_empty() {
            return; // A-003：履歴にも触れない（直前の入力とのまとめも保つ）
        }
        let before = self.sel;
        // 使える範囲だけを末尾側から集める（範囲外・重なり・逆順・空の範囲＋空の置換語は捨てる）
        let mut limit = self.buffer.len();
        let mut done: Vec<&Range<usize>> = Vec::new();
        for r in ranges.iter().rev() {
            if r.start > r.end || r.end > limit || (r.is_empty() && text.is_empty()) {
                continue;
            }
            limit = r.start;
            done.push(r);
        }
        let (Some(head_r), Some(tail_r)) = (done.last(), done.first()) else {
            return;
        };
        let (first, last) = (head_r.start, tail_r.end);
        self.undo.begin_group();
        if done.len() >= DENSE_MIN && last - first <= done.len() * DENSE_BYTES {
            // 一致が密：先頭の一致から末尾の一致までを 1 つの `Edit` で置き換える（1 件ずつの rope の編集と
            // 記録を避ける。10 MB・135 万件で数秒 → 数十 ms、Undo の記録も一致ごとの約 100 バイトより小さい）
            let old = self.buffer.text_range(first..last);
            let mut new = String::with_capacity(old.len() + done.len() * text.len());
            let mut pos = first;
            for r in done.iter().rev() {
                new.push_str(&old[pos - first..r.start - first]);
                new.push_str(text);
                pos = r.end;
            }
            new.push_str(&old[pos - first..]);
            let e = self.buffer.replace(first..last, &new);
            span.note(e.at, e.removed.len(), e.inserted.len());
            self.undo.record(e, EditKind::Other, now, before);
        } else {
            for r in &done {
                let e = self.buffer.replace((*r).clone(), text);
                span.note(e.at, e.removed.len(), e.inserted.len());
                self.undo.record(e, EditKind::Other, now, before);
            }
        }
        self.undo.end_group();
        // 選択：1 件は置換後の直後、複数は元のカーソルを長さの差だけずらす（範囲の中なら、その範囲の置換後の直後）
        let caret = if let [r] = done.as_slice() {
            r.start + text.len()
        } else {
            let head = before.head;
            let mut shift = 0isize;
            let mut inside = None;
            for r in done.iter().rev() {
                // done は末尾側から。先頭側から数えるため逆順にたどる
                if r.end <= head {
                    shift += text.len() as isize - r.len() as isize;
                } else if r.start < head {
                    inside = Some((r.start as isize + shift) as usize + text.len());
                    break;
                } else {
                    break;
                }
            }
            inside.unwrap_or((head as isize + shift) as usize)
        };
        self.sel = Selection::caret(caret.min(self.buffer.len()));
        self.preferred_x = None;
    }

    /// 行 `line` の次の行の行頭（最終行なら文書の末尾）。
    fn line_after(&self, line: usize) -> usize {
        if line + 1 < self.buffer.line_count() {
            self.buffer.line_start(line + 1)
        } else {
            self.buffer.len()
        }
    }

    /// 行単位の編集の確定：`range` を `new` に 1 回で置き換え、前後を `seal` した 1 つの Undo の操作にする。
    /// Undo で `before`（編集前の選択）に戻る。
    fn commit_lines(
        &mut self,
        range: Range<usize>,
        new: &str,
        new_sel: Selection,
        before: Selection,
        now: Instant,
        span: &mut Span,
    ) {
        self.undo.seal();
        let e = self.buffer.replace(range, new);
        span.note(e.at, e.removed.len(), e.inserted.len());
        self.undo.record(e, EditKind::Other, now, before);
        self.undo.seal();
        self.sel = new_sel;
        self.preferred_x = None;
    }

    /// `EditCmd::MoveLines`：隣の行と入れ替える。改行は位置ごとに残す（最終行の改行なしも保つ）。
    fn move_lines(&mut self, down: bool, now: Instant, span: &mut Span) {
        let before = self.sel;
        let (first, last) = line_span(&self.buffer, before);
        let (lo, hi) = if down {
            if last + 1 >= self.buffer.line_count() {
                return;
            }
            (first, last + 1)
        } else {
            if first == 0 {
                return;
            }
            (first - 1, last)
        };
        // (行頭, 内容の終端, 次の行の行頭)
        let info: Vec<(usize, usize, usize)> = (lo..=hi)
            .map(|i| {
                (
                    self.buffer.line_start(i),
                    self.buffer.line_end(i),
                    self.line_after(i),
                )
            })
            .collect();
        let n = info.len();
        let contents: Vec<String> = info
            .iter()
            .map(|l| self.buffer.text_range(l.0..l.1))
            .collect();
        let eols: Vec<String> = info
            .iter()
            .map(|l| self.buffer.text_range(l.1..l.2))
            .collect();
        // 入れ替え後の k 番目に来る元の番号／元の j 番目が行く先
        let old_of = |k: usize| if down { (k + n - 1) % n } else { (k + 1) % n };
        let new_of = |j: usize| if down { (j + 1) % n } else { (j + n - 1) % n };
        let base = info[0].0;
        let mut new = String::new();
        let mut new_cs = Vec::with_capacity(n);
        for k in 0..n {
            new_cs.push(base + new.len());
            new.push_str(&contents[old_of(k)]);
            if k + 1 < n {
                new.push_str(&eols[k]);
            }
        }
        let block_end = if down {
            new_cs[n - 1] + contents[old_of(n - 1)].len() + eols[n - 1].len()
        } else {
            new_cs[n - 1]
        };
        let block = if down { 0..n - 1 } else { 1..n };
        let map = |p: usize| {
            for j in block.clone() {
                if p >= info[j].0 && p <= info[j].1 {
                    return new_cs[new_of(j)] + (p - info[j].0);
                }
            }
            block_end
        };
        let new_sel = Selection {
            anchor: map(before.anchor),
            head: map(before.head),
        };
        self.commit_lines(base..info[n - 1].1, &new, new_sel, before, now, span);
    }

    /// `EditCmd::CopyLines`：行を複製する。最終行に改行が無いときは、間に `new_eol` を入れる。
    fn copy_lines(&mut self, down: bool, now: Instant, span: &mut Span) {
        let before = self.sel;
        let (first, last) = line_span(&self.buffer, before);
        let s = self.buffer.line_start(first);
        let e = self.line_after(last);
        let blk = self.buffer.text_range(s..e);
        let has_eol = last + 1 < self.buffer.line_count();
        let eol = self.buffer.new_eol().as_str();
        if down {
            let text = if has_eol { blk } else { format!("{eol}{blk}") };
            let shift = text.len();
            let sel = Selection {
                anchor: before.anchor + shift,
                head: before.head + shift,
            };
            self.commit_lines(e..e, &text, sel, before, now, span);
        } else {
            let text = if has_eol { blk } else { format!("{blk}{eol}") };
            self.commit_lines(s..s, &text, before, before, now, span);
        }
    }

    /// `EditCmd::DeleteLines`：行を改行ごと削除する。最終行を含むときは直前の改行も消す。
    fn delete_lines(&mut self, now: Instant, span: &mut Span) {
        let before = self.sel;
        let (first, last) = line_span(&self.buffer, before);
        let (range, caret) = if last + 1 < self.buffer.line_count() {
            let s = self.buffer.line_start(first);
            (s..self.buffer.line_start(last + 1), s)
        } else if first > 0 {
            (
                self.buffer.line_end(first - 1)..self.buffer.len(),
                self.buffer.line_start(first - 1),
            )
        } else {
            (0..self.buffer.len(), 0)
        };
        if range.is_empty() {
            return;
        }
        self.commit_lines(range, "", Selection::caret(caret), before, now, span);
    }

    /// `EditCmd::InsertLine`：行を分けずに、行頭の空白を引き継いだ空行を上／下に入れる。
    fn insert_line(&mut self, above: bool, now: Instant, span: &mut Span) {
        let before = self.sel;
        let line = self.buffer.line_of(before.head);
        let ws = self.buffer.text_range(self.buffer.leading_ws(line));
        let eol = self.buffer.new_eol().as_str();
        let (at, text, caret) = if above {
            let at = self.buffer.line_start(line);
            (at, format!("{ws}{eol}"), at + ws.len())
        } else {
            let at = self.buffer.line_end(line);
            let text = format!("{eol}{ws}");
            let caret = at + text.len();
            (at, text, caret)
        };
        self.commit_lines(at..at, &text, Selection::caret(caret), before, now, span);
    }

    /// `EditCmd::Indent`。
    fn indent_lines(&mut self, outdent: bool, unit: Indent, now: Instant, span: &mut Span) {
        let (first, last) = line_span(&self.buffer, self.sel);
        let unit_text = unit.as_text();
        let max_spaces = match unit {
            Indent::Spaces(n) => n as usize,
            Indent::Tab => 4,
        };
        let mut edits = Vec::new();
        for i in first..=last {
            let (cs, ce) = (self.buffer.line_start(i), self.buffer.line_end(i));
            if ce == cs {
                continue;
            }
            if !outdent {
                edits.push((cs, 0, unit_text.clone()));
                continue;
            }
            let line = self.buffer.line_text(i);
            let rem = if line.byte(0) == b'\t' {
                1
            } else {
                let mut k = 0;
                while k < max_spaces && k < ce - cs && line.byte(k) == b' ' {
                    k += 1;
                }
                k
            };
            if rem > 0 {
                edits.push((cs, rem, String::new()));
            }
        }
        self.commit_edits(&edits, now, span);
    }

    /// `EditCmd::ToggleComment`。
    fn toggle_comment(&mut self, token: &'static str, now: Instant, span: &mut Span) {
        let (first, last) = line_span(&self.buffer, self.sel);
        // (行頭, 先頭の空白のバイト数, 記号で始まるか, 記号の直後が空白か)
        let mut lines = Vec::new();
        for i in first..=last {
            let (cs, ce) = (self.buffer.line_start(i), self.buffer.line_end(i));
            let content = self.buffer.text_range(cs..ce);
            let rest = content.trim_start_matches([' ', '\t']);
            if rest.is_empty() {
                continue;
            }
            let has = rest.starts_with(token);
            let space = has && rest[token.len()..].starts_with(' ');
            lines.push((cs, content.len() - rest.len(), has, space));
        }
        let edits: Vec<(usize, usize, String)> = if lines.is_empty() {
            Vec::new()
        } else if lines.iter().all(|l| l.2) {
            lines
                .iter()
                .map(|l| (l.0 + l.1, token.len() + usize::from(l.3), String::new()))
                .collect()
        } else {
            let min = lines.iter().map(|l| l.1).min().unwrap_or(0);
            let ins = format!("{token} ");
            lines.iter().map(|l| (l.0 + min, 0, ins.clone())).collect()
        };
        self.commit_edits(&edits, now, span);
    }

    /// 行ごとの小さな編集 `(位置, 消す長さ, 入れる文字列)`（昇順・重ならない）をまとめて 1 回の置き換えにする。
    /// 選択は、それぞれの編集の分だけずらす（消された範囲の中は、その位置へ）。
    fn commit_edits(&mut self, edits: &[(usize, usize, String)], now: Instant, span: &mut Span) {
        let (Some(head), Some(tail)) = (edits.first(), edits.last()) else {
            return;
        };
        let before = self.sel;
        let (lo, hi) = (head.0, tail.0 + tail.1);
        let mut new = String::new();
        let mut pos = lo;
        for (at, rem, ins) in edits {
            new.push_str(&self.buffer.text_range(pos..*at));
            new.push_str(ins);
            pos = at + rem;
        }
        // 選択（空でない）の始端が挿入位置にあるときは動かさない（挿入した文字も選択に含める）
        let start = (!before.is_empty()).then(|| before.range().start);
        let map = |p: usize| {
            let mut shift = 0isize;
            for (at, rem, ins) in edits {
                if *rem == 0 && Some(p) == start && p == *at {
                    break;
                }
                if p >= at + rem {
                    shift += ins.len() as isize - *rem as isize;
                } else if p > *at {
                    return (*at as isize + shift) as usize;
                } else {
                    break;
                }
            }
            (p as isize + shift) as usize
        };
        let new_sel = Selection {
            anchor: map(before.anchor),
            head: map(before.head),
        };
        self.commit_lines(lo..hi, &new, new_sel, before, now, span);
    }

    /// 選択範囲を削除する（1 操作。Undo で選択が戻る：E04）。
    fn delete_selection(&mut self, now: Instant, span: &mut Span) {
        let before = self.sel;
        let r = before.range();
        self.remove(r.clone(), EditKind::Other, now, before, span);
        self.sel = Selection::caret(r.start);
    }

    /// 選択があれば置き換え、なければカーソルに挿入する（1 操作：E03）。
    fn replace_selection(&mut self, text: &str, kind: EditKind, now: Instant, span: &mut Span) {
        let before = self.sel;
        let r = before.range();
        if r.is_empty() {
            self.insert(r.start, text, kind, now, before, span);
        } else {
            self.undo.begin_group();
            self.remove(r.clone(), EditKind::Other, now, before, span);
            self.insert(r.start, text, EditKind::Other, now, before, span);
            self.undo.end_group();
        }
        self.sel = Selection::caret(r.start + text.len());
        self.preferred_x = None;
    }

    /// Enter：選択を消し、`new_eol` ＋ カーソル行の行頭の空白全体を入れる（1 操作：E06〜E10、A-008）。
    fn newline(&mut self, now: Instant, span: &mut Span) {
        let before = self.sel;
        let r = before.range();
        self.undo.begin_group();
        self.remove(r.clone(), EditKind::Other, now, before, span);
        let ws = self.buffer.leading_ws(self.buffer.line_of(r.start));
        let mut text = String::from(self.buffer.new_eol().as_str());
        text.push_str(&self.buffer.text_range(ws));
        self.insert(r.start, &text, EditKind::Other, now, before, span);
        self.undo.end_group();
        self.sel = Selection::caret(r.start + text.len());
        self.preferred_x = None;
    }

    /// ↑↓・PageUp／Down の移動先（絶対位置）と、保つ x。`n` は動く行数。
    fn vertical(&self, view: &ViewMetrics, up: bool, n: usize) -> (usize, f32) {
        let b = &self.buffer;
        let head = self.sel.head;
        let line = b.line_of(head);
        let px = self.preferred_x.unwrap_or_else(|| (view.x_of)(line, head));
        let last = b.line_count() - 1;
        let target_line = if up {
            if line == 0 {
                return (0, px); // E24：先頭行の ↑ は文書の先頭
            }
            line.saturating_sub(n)
        } else {
            if line == last {
                return (b.len(), px); // E25：最終行の ↓ は文書の末尾
            }
            (line + n).min(last)
        };
        let pos = (view.pos_at_x)(target_line, px)
            .clamp(b.line_start(target_line), b.line_end(target_line));
        (b.grapheme_floor(pos), px)
    }

    fn do_move(&mut self, dir: MoveDir, extend: bool, view: &ViewMetrics) {
        let b = &self.buffer;
        let head = self.sel.head;
        let collapse = !extend && !self.sel.is_empty();
        let mut keep_x = None;
        let target = match dir {
            MoveDir::Left if collapse => self.sel.range().start, // A-010
            MoveDir::Right if collapse => self.sel.range().end,
            MoveDir::Left => b.prev_grapheme(head),
            MoveDir::Right => b.next_grapheme(head),
            MoveDir::WordLeft => b.prev_word(head),
            MoveDir::WordRight => b.next_word(head),
            MoveDir::LineStart => {
                // E26：最初の非空白 ⇄ 行頭
                let line = b.line_of(head);
                let first = b.leading_ws(line).end;
                if head == first {
                    b.line_start(line)
                } else {
                    first
                }
            }
            MoveDir::LineEnd => b.line_end(b.line_of(head)),
            MoveDir::DocStart => 0,
            MoveDir::DocEnd => b.len(),
            MoveDir::Up | MoveDir::Down | MoveDir::PageUp | MoveDir::PageDown => {
                let (up, n) = match dir {
                    MoveDir::Up => (true, 1),
                    MoveDir::Down => (false, 1),
                    MoveDir::PageUp => (true, view.page_lines.max(1)),
                    _ => (false, view.page_lines.max(1)),
                };
                let (pos, px) = self.vertical(view, up, n);
                keep_x = Some(px);
                pos
            }
        };
        self.sel = if extend {
            Selection {
                anchor: self.sel.anchor,
                head: target,
            }
        } else {
            Selection::caret(target)
        };
        self.preferred_x = keep_x;
    }

    fn mouse(&mut self, pos: usize, clicks: u8, shift: bool) {
        let b = &self.buffer;
        let pos = b.grapheme_floor(pos);
        let range = match clicks.clamp(1, 3) {
            1 => pos..pos,
            2 => b.word_at(pos),
            _ => {
                let line = b.line_of(pos);
                let end = if line + 1 < b.line_count() {
                    b.line_start(line + 1)
                } else {
                    b.len()
                };
                b.line_start(line)..end
            }
        };
        self.sel = if shift {
            let anchor = self.sel.anchor;
            Selection {
                anchor,
                head: if pos >= anchor {
                    range.end
                } else {
                    range.start
                },
            }
        } else {
            Selection {
                anchor: range.start,
                head: range.end,
            }
        };
        self.preferred_x = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // ---- テスト用の道具 -------------------------------------------------------------

    /// 状態の文字列表記：`|` カーソル、`[abc]` 選択（anchor→head）、`«abc»` 逆向きの選択（head→anchor）。
    fn st(s: &str) -> EditorState {
        let (mut text, mut a, mut h) = (String::new(), None, None);
        let mut caret = None;
        for c in s.chars() {
            match c {
                '|' => caret = Some(text.len()),
                '[' => a = Some(text.len()),
                ']' => h = Some(text.len()),
                '«' => h = Some(text.len()),
                '»' => a = Some(text.len()),
                c => text.push(c),
            }
        }
        let mut e = EditorState::from_buffer(Buffer::from_text(&text, Eol::Lf));
        e.sel = match (a, h, caret) {
            (Some(a), Some(h), _) => Selection { anchor: a, head: h },
            (_, _, Some(c)) => Selection::caret(c),
            _ => Selection::caret(0),
        };
        e
    }

    /// 状態を `st` と同じ表記へ戻す。
    fn show(e: &EditorState) -> String {
        let t = e.buffer.text_range(0..e.buffer.len());
        let s = e.sel;
        let mut marks: Vec<(usize, char)> = if s.is_empty() {
            vec![(s.head, '|')]
        } else if s.anchor < s.head {
            vec![(s.anchor, '['), (s.head, ']')]
        } else {
            vec![(s.head, '«'), (s.anchor, '»')]
        };
        marks.sort_by_key(|m| m.0);
        let mut out = String::new();
        let mut last = 0;
        for (p, c) in marks {
            out.push_str(&t[last..p]);
            out.push(c);
            last = p;
        }
        out.push_str(&t[last..]);
        out
    }

    fn text(e: &EditorState) -> String {
        e.buffer.text_range(0..e.buffer.len())
    }

    fn t0() -> Instant {
        Instant::now()
    }

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    /// 等幅（1 書記素 = 8 DIP）の `ViewMetrics` で実行する。
    fn run_page(
        e: &mut EditorState,
        cmd: EditCmd,
        page: usize,
        now: Instant,
    ) -> Result<EditOutcome, EditRejected> {
        let b = e.buffer.clone();
        let xf = |_l: usize, p: usize| b.pos_to_line_col(p).1 as f32 * 8.0;
        let pf = |l: usize, x: f32| b.line_col_to_pos(l, (x / 8.0).round() as usize);
        let v = ViewMetrics {
            page_lines: page,
            x_of: &xf,
            pos_at_x: &pf,
        };
        e.apply(cmd, &v, now)
    }

    fn run(e: &mut EditorState, cmd: EditCmd, now: Instant) -> EditOutcome {
        run_page(e, cmd, 20, now).expect("not read-only")
    }

    fn ins(s: &str) -> EditCmd {
        EditCmd::Insert(s.to_owned())
    }
    fn mv(dir: MoveDir) -> EditCmd {
        EditCmd::Move { dir, extend: false }
    }
    fn mvx(dir: MoveDir) -> EditCmd {
        EditCmd::Move { dir, extend: true }
    }
    fn click(pos: usize, clicks: u8) -> EditCmd {
        EditCmd::Mouse {
            pos,
            clicks,
            shift: false,
        }
    }

    /// 1 行 1 ケース：前の状態 → コマンド列（0.1 秒間隔）→ 後の状態 →（任意）Undo 1 回後の状態。
    struct Case {
        id: &'static str,
        before: &'static str,
        cmds: Vec<EditCmd>,
        after: &'static str,
        undo: Option<&'static str>,
    }

    fn case(
        id: &'static str,
        before: &'static str,
        cmds: Vec<EditCmd>,
        after: &'static str,
        undo: Option<&'static str>,
    ) -> Case {
        Case {
            id,
            before,
            cmds,
            after,
            undo,
        }
    }

    fn check(c: &Case) {
        let mut e = st(c.before);
        let base = t0();
        let mut last = base;
        for (i, cmd) in c.cmds.iter().enumerate() {
            last = ms(base, 100 * i as u64);
            run(&mut e, cmd.clone(), last);
        }
        assert_eq!(show(&e), c.after, "{} after", c.id);
        if let Some(u) = c.undo {
            run(&mut e, EditCmd::Undo, ms(last, 10));
            assert_eq!(show(&e), u, "{} after undo", c.id);
        }
    }

    // ---- 決定表 E01〜E44 -----------------------------------------------------------

    #[test]
    fn decision_table_edits() {
        let cases = vec![
            case(
                "E01",
                "|",
                vec![ins("a"), ins("b"), ins("c")],
                "abc|",
                Some("|"),
            ),
            case(
                "E02",
                "abc|",
                vec![
                    EditCmd::DeleteBack,
                    mv(MoveDir::LineStart),
                    EditCmd::DeleteForward,
                ],
                "|b",
                None,
            ),
            case("E03", "ab[c]", vec![ins("x")], "abx|", Some("ab[c]")),
            case("E03r", "ab«c»", vec![ins("x")], "abx|", Some("ab«c»")),
            case(
                "E04",
                "[ab]c",
                vec![EditCmd::DeleteBack],
                "|c",
                Some("[ab]c"),
            ),
            case(
                "E04f",
                "[ab]c",
                vec![EditCmd::DeleteForward],
                "|c",
                Some("[ab]c"),
            ),
            case("E05b", "|", vec![EditCmd::DeleteBack], "|", None),
            case("E05f", "|", vec![EditCmd::DeleteForward], "|", None),
            case("E06", "a|b", vec![EditCmd::Newline], "a\n|b", Some("a|b")),
            case(
                "E07",
                "    foo|",
                vec![EditCmd::Newline],
                "    foo\n    |",
                Some("    foo|"),
            ),
            case(
                "E08",
                "\tfoo|",
                vec![EditCmd::Newline],
                "\tfoo\n\t|",
                Some("\tfoo|"),
            ),
            case(
                "E09",
                "  |  foo",
                vec![EditCmd::Newline],
                "  \n    |  foo",
                Some("  |  foo"),
            ),
            case(
                "E10",
                "[a\nb]",
                vec![EditCmd::Newline],
                "\n|",
                Some("[a\nb]"),
            ),
            case("E11", "a|", vec![EditCmd::Tab], "a\t|", Some("a|")),
            case("E12", "a|", vec![EditCmd::ShiftTab], "a|", None),
            case(
                "E13",
                "\u{304B}\u{3099}|",
                vec![EditCmd::DeleteBack],
                "|",
                None,
            ),
            case(
                "E14",
                "|\u{1F44D}\u{1F3FD}",
                vec![mv(MoveDir::Right)],
                "\u{1F44D}\u{1F3FD}|",
                None,
            ),
            case(
                "E15r",
                "|\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
                vec![mv(MoveDir::Right)],
                "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}|",
                None,
            ),
            case(
                "E15d",
                "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}|",
                vec![EditCmd::DeleteBack],
                "|",
                None,
            ),
            case("E16", "漢|字", vec![mv(MoveDir::Left)], "|漢字", None),
            case("E17", "a\r\n|b", vec![EditCmd::DeleteBack], "a|b", None),
            case("E17f", "a|\r\nb", vec![EditCmd::DeleteForward], "a|b", None),
            case("E18", "a|\r\nb", vec![mv(MoveDir::Right)], "a\r\n|b", None),
            case("E18l", "a\r\n|b", vec![mv(MoveDir::Left)], "a|\r\nb", None),
            case(
                "E20",
                "|abc",
                vec![mvx(MoveDir::Right), mvx(MoveDir::Right)],
                "[ab]c",
                None,
            ),
            case("E21", "a[bc]", vec![mv(MoveDir::Left)], "a|bc", None),
            case("E21r", "a«bc»", vec![mv(MoveDir::Left)], "a|bc", None),
            case("E22", "a[bc]", vec![mv(MoveDir::Right)], "abc|", None),
            case("E22r", "a«bc»", vec![mv(MoveDir::Right)], "abc|", None),
            case("E24", "ab|c\nde", vec![mv(MoveDir::Up)], "|abc\nde", None),
            case("E25", "ab\nd|e", vec![mv(MoveDir::Down)], "ab\nde|", None),
            case(
                "E26",
                "    fo|o",
                vec![mv(MoveDir::LineStart)],
                "    |foo",
                None,
            ),
            case(
                "E26b",
                "    fo|o",
                vec![mv(MoveDir::LineStart), mv(MoveDir::LineStart)],
                "|    foo",
                None,
            ),
            case(
                "E26c",
                "    fo|o",
                vec![mv(MoveDir::LineStart); 3],
                "    |foo",
                None,
            ),
            case(
                "E26d",
                "fo|o",
                vec![mv(MoveDir::LineStart), mv(MoveDir::LineStart)],
                "|foo",
                None,
            ),
            case(
                "E28s",
                "a\nb|c",
                vec![mv(MoveDir::DocStart)],
                "|a\nbc",
                None,
            ),
            case("E28e", "a|\nbc", vec![mv(MoveDir::DocEnd)], "a\nbc|", None),
            case(
                "E29r",
                "foo bar| baz",
                vec![mv(MoveDir::WordRight)],
                "foo bar |baz",
                None,
            ),
            case(
                "E29l",
                "foo bar| baz",
                vec![mv(MoveDir::WordLeft)],
                "foo |bar baz",
                None,
            ),
            case(
                "E30",
                "foo bar|",
                vec![EditCmd::DeleteWordBack],
                "foo |",
                Some("foo bar|"),
            ),
            case(
                "E30f",
                "foo |bar baz",
                vec![EditCmd::DeleteWordForward],
                "foo |baz",
                Some("foo |bar baz"),
            ),
            case("E31", "foo b|ar", vec![click(5, 2)], "foo [bar]", None),
            case(
                "E32",
                "ab\ncd|ef\ngh",
                vec![click(5, 3)],
                "ab\n[cdef\n]gh",
                None,
            ),
            case(
                "E32l",
                "ab\ncd|ef\ngh",
                vec![click(8, 3)],
                "ab\ncdef\n[gh]",
                None,
            ),
            case(
                "E33",
                "a|bc",
                vec![EditCmd::Mouse {
                    pos: 3,
                    clicks: 1,
                    shift: true,
                }],
                "a[bc]",
                None,
            ),
            case(
                "E33b",
                "abc|",
                vec![EditCmd::Mouse {
                    pos: 1,
                    clicks: 1,
                    shift: true,
                }],
                "a«bc»",
                None,
            ),
            case(
                "E34",
                "abcd|",
                vec![click(1, 1), EditCmd::MouseDrag { pos: 3 }],
                "a[bc]d",
                None,
            ),
            case(
                "E34b",
                "abcd|",
                vec![click(3, 1), EditCmd::MouseDrag { pos: 1 }],
                "a«bc»d",
                None,
            ),
            case("E35", "abc|", vec![EditCmd::SelectAll], "[abc]", None),
            case("E43", "abc|", vec![click(100, 1)], "abc|", None),
            case(
                "E43b",
                "a|b",
                vec![EditCmd::MouseDrag { pos: usize::MAX }],
                "a[b]",
                None,
            ),
            case("E43c", "|", vec![click(5, 2)], "|", None),
            case("E43d", "|ab", vec![click(7, 3)], "[ab]", None),
            case("E44", "a|", vec![ins("\r\n")], "a\n|", Some("a|")),
            case(
                "E44b",
                "a|",
                vec![ins("x\r\ny\nz")],
                "ax\ny\nz|",
                Some("a|"),
            ),
            case("E44c", "a|", vec![ins("\r")], "a\r|", None),
        ];
        for c in &cases {
            check(c);
        }
    }

    #[test]
    fn e19_lone_cr_is_one_line() {
        let e = st("a\rb|");
        assert_eq!(e.buffer.line_count(), 1);
        assert_eq!(e.cursor_line_col(), (0, 3));
    }

    /// E23：短い行を通過しても `preferred_x` を保ち、長い行で戻る
    #[test]
    fn e23_preferred_x() {
        let mut e = st("abcdefgh\nab\nabcdefgh");
        e.sel = Selection::caret(6);
        let t = t0();
        run(&mut e, mv(MoveDir::Down), t);
        assert_eq!(show(&e), "abcdefgh\nab|\nabcdefgh");
        assert_eq!(e.preferred_x, Some(48.0));
        run(&mut e, mv(MoveDir::Down), ms(t, 1));
        assert_eq!(e.cursor_line_col(), (2, 6));
        run(&mut e, mv(MoveDir::Up), ms(t, 2));
        run(&mut e, mv(MoveDir::Up), ms(t, 3));
        assert_eq!(e.cursor_line_col(), (0, 6));
        // 左右移動で preferred_x は捨てる
        run(&mut e, mv(MoveDir::Left), ms(t, 4));
        assert_eq!(e.preferred_x, None);
        run(&mut e, mv(MoveDir::Down), ms(t, 5));
        assert_eq!(e.cursor_line_col(), (1, 2));
        // 全角・絵文字は x（DIP）で揃う：x_of を 1 書記素 8 DIP としたまま書記素境界に丸まる
        let mut e = st("a\u{1F44D}\u{1F3FD}b|\nxyzw");
        run(&mut e, mv(MoveDir::Down), ms(t, 6));
        assert_eq!(e.cursor_line_col(), (1, 3));
    }

    /// 上下移動の選択の伸長
    #[test]
    fn vertical_extend() {
        let mut e = st("ab|c\ndef");
        run(&mut e, mvx(MoveDir::Down), t0());
        assert_eq!(show(&e), "ab[c\nde]f");
    }

    /// E27 ほか：PageUp／PageDown は `page_lines` 行ぶん。端では端の行へ、端の行では文書の端へ
    #[test]
    fn e27_page_moves() {
        let doc: String = (0..100)
            .map(|i| format!("line{i:03}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut e = st(&doc);
        e.sel = Selection::caret(3);
        let t = t0();
        run_page(&mut e, mv(MoveDir::PageDown), 20, t).unwrap();
        assert_eq!(e.cursor_line_col(), (20, 3), "E27");
        run_page(&mut e, mv(MoveDir::PageUp), 20, ms(t, 1)).unwrap();
        assert_eq!(e.cursor_line_col(), (0, 3));
        run_page(&mut e, mv(MoveDir::PageUp), 20, ms(t, 2)).unwrap();
        assert_eq!(e.sel.head, 0, "first line -> doc start");
        // 末尾付近
        e.sel = Selection::caret(e.buffer.line_col_to_pos(90, 3));
        run_page(&mut e, mv(MoveDir::PageDown), 20, ms(t, 3)).unwrap();
        assert_eq!(
            e.cursor_line_col(),
            (99, 3),
            "clamped to last line, keeping x"
        );
        run_page(&mut e, mv(MoveDir::PageDown), 20, ms(t, 4)).unwrap();
        assert_eq!(e.sel.head, e.buffer.len(), "last line -> doc end");
        // 拡張
        e.sel = Selection::caret(3);
        run_page(&mut e, mvx(MoveDir::PageDown), 5, ms(t, 5)).unwrap();
        assert_eq!(e.sel.anchor, 3);
        assert_eq!(e.cursor_line_col(), (5, 3));
        // page_lines = 0 でも 1 行は動く
        e.sel = Selection::caret(3);
        run_page(&mut e, mv(MoveDir::PageDown), 0, ms(t, 6)).unwrap();
        assert_eq!(e.cursor_line_col(), (1, 3));
    }

    #[test]
    fn move_misc() {
        let t = t0();
        let mut e = st("ab  cd|\nxy");
        run(&mut e, mv(MoveDir::LineEnd), t);
        assert_eq!(show(&e), "ab  cd|\nxy");
        run(&mut e, mvx(MoveDir::LineStart), ms(t, 1));
        assert_eq!(show(&e), "«ab  cd»\nxy");
        // 選択を伸ばした後に WordRight（伸長）
        let mut e = st("|foo bar");
        run(&mut e, mvx(MoveDir::WordRight), t);
        assert_eq!(show(&e), "[foo ]bar");
        // 行末の WordRight は次の行頭
        let mut e = st("foo|\nbar");
        run(&mut e, mv(MoveDir::WordRight), t);
        assert_eq!(show(&e), "foo\n|bar");
        // 行頭の WordLeft は前の行末（CRLF なら CR の前）
        let mut e = st("foo\r\n|bar");
        run(&mut e, mv(MoveDir::WordLeft), t);
        assert_eq!(show(&e), "foo|\r\nbar");
        // 端では動かない
        let mut e = st("|a");
        let o = run(&mut e, mv(MoveDir::Left), t);
        assert!(!o.cursor_moved);
        let o = run(&mut e, mv(MoveDir::DocStart), t);
        assert!(!o.cursor_moved);
        // 移動は履歴を区切る
        let mut e = st("|");
        run(&mut e, ins("a"), t);
        run(&mut e, mv(MoveDir::Right), ms(t, 10));
        run(&mut e, ins("b"), ms(t, 20));
        assert_eq!(e.undo_len(), 2);
    }

    /// E36：区切られた 3 回の編集を Undo ×3 → Redo ×3
    #[test]
    fn e36_undo_redo_three() {
        let mut e = st("|");
        let t = t0();
        for (i, s) in ["a", "b", "c"].iter().enumerate() {
            run(&mut e, ins(s), ms(t, 5000 * i as u64));
        }
        assert_eq!(e.undo_len(), 3);
        for expect in ["ab|", "a|", "|"] {
            run(&mut e, EditCmd::Undo, ms(t, 20_000));
            assert_eq!(show(&e), expect);
        }
        for expect in ["a|", "ab|", "abc|"] {
            run(&mut e, EditCmd::Redo, ms(t, 20_000));
            assert_eq!(show(&e), expect);
        }
        let o = run(&mut e, EditCmd::Redo, ms(t, 20_000));
        assert!(!o.text_changed && !o.cursor_moved, "nothing to redo");
    }

    /// E37：Undo の後の入力で Redo は消える
    #[test]
    fn e37_redo_cleared_by_edit() {
        let mut e = st("|");
        let t = t0();
        run(&mut e, ins("a"), t);
        run(&mut e, EditCmd::Undo, ms(t, 10));
        assert_eq!(e.redo_len(), 1);
        run(&mut e, ins("z"), ms(t, 20));
        assert_eq!(e.redo_len(), 0);
        let o = run(&mut e, EditCmd::Redo, ms(t, 30));
        assert!(!o.text_changed);
        assert_eq!(show(&e), "z|");
    }

    /// E38：10,001 回の区切られた編集 → Undo は 10,000 回まで。内容は 1 回目の編集後
    #[test]
    fn e38_limit_through_editor() {
        let mut e = st("|");
        let t = t0();
        for i in 0..=crate::undo::UNDO_LIMIT {
            run(&mut e, ins("x"), ms(t, 2000 * i as u64));
        }
        let t_end = ms(t, 2000 * 20_000);
        let mut n = 0;
        loop {
            let o = run(&mut e, EditCmd::Undo, t_end);
            if !o.text_changed {
                break;
            }
            n += 1;
        }
        assert_eq!(n, crate::undo::UNDO_LIMIT);
        assert_eq!(text(&e), "x");
    }

    /// E39：「hello」を 0.1 秒間隔で入力 → 1.5 秒空けて「x」→ Undo で `hello|`
    #[test]
    fn e39_merge_window() {
        let mut e = st("|");
        let t = t0();
        for (i, c) in "hello".chars().enumerate() {
            run(&mut e, ins(&c.to_string()), ms(t, 100 * i as u64));
        }
        run(&mut e, ins("x"), ms(t, 400 + 1500));
        assert_eq!(text(&e), "hellox");
        run(&mut e, EditCmd::Undo, ms(t, 5000));
        assert_eq!(show(&e), "hello|");
        run(&mut e, EditCmd::Undo, ms(t, 5000));
        assert_eq!(show(&e), "|");
    }

    /// E40：入力 → 移動 → 入力 → Undo（移動で区切る）
    #[test]
    fn e40_move_seals() {
        let mut e = st("|");
        let t = t0();
        run(&mut e, ins("a"), t);
        run(&mut e, ins("b"), ms(t, 10));
        run(&mut e, mv(MoveDir::Left), ms(t, 20));
        run(&mut e, ins("c"), ms(t, 30));
        assert_eq!(show(&e), "ac|b");
        run(&mut e, EditCmd::Undo, ms(t, 40));
        assert_eq!(show(&e), "a|b");
    }

    /// マウス・全選択も履歴を区切る
    #[test]
    fn mouse_and_select_all_seal() {
        let t = t0();
        for cmd in [
            click(0, 1),
            EditCmd::SelectAll,
            EditCmd::MouseDrag { pos: 0 },
        ] {
            let mut e = st("|");
            run(&mut e, ins("a"), t);
            run(&mut e, cmd.clone(), ms(t, 10));
            run(&mut e, mv(MoveDir::DocEnd), ms(t, 15));
            run(&mut e, ins("b"), ms(t, 20));
            assert_eq!(e.undo_len(), 2, "{cmd:?}");
        }
    }

    /// 削除のまとめ：BackSpace 連打は 1 操作
    #[test]
    fn delete_back_merges_then_undo_restores() {
        let mut e = st("abc|");
        let t = t0();
        for i in 0..3 {
            run(&mut e, EditCmd::DeleteBack, ms(t, 100 * i));
        }
        assert_eq!(show(&e), "|");
        assert_eq!(e.undo_len(), 1);
        run(&mut e, EditCmd::Undo, ms(t, 500));
        assert_eq!(show(&e), "abc|");
    }

    #[test]
    fn delete_forward_merges_then_undo_restores() {
        let mut e = st("|abc");
        let t = t0();
        for i in 0..3 {
            run(&mut e, EditCmd::DeleteForward, ms(t, 100 * i));
        }
        assert_eq!(e.undo_len(), 1);
        run(&mut e, EditCmd::Undo, ms(t, 500));
        assert_eq!(show(&e), "|abc");
    }

    /// E41：読み取り専用では編集・Undo・Redo を拒否（内容・履歴は不変）
    #[test]
    fn e41_read_only_rejects_edits() {
        let t = t0();
        let cmds = [
            ins("x"),
            EditCmd::DeleteBack,
            EditCmd::DeleteForward,
            EditCmd::DeleteWordBack,
            EditCmd::DeleteWordForward,
            EditCmd::Newline,
            EditCmd::Tab,
            EditCmd::ShiftTab,
            EditCmd::Undo,
            EditCmd::Redo,
        ];
        for cmd in cmds {
            let mut e = st("a|b");
            run(&mut e, ins("q"), t); // 履歴を 1 つ作る
            run(&mut e, EditCmd::Undo, ms(t, 1));
            run(&mut e, ins("q"), ms(t, 5000));
            e.read_only = true;
            let (before_text, before_sel, u, r, rev) = (
                text(&e),
                e.sel,
                e.undo_len(),
                e.redo_len(),
                e.buffer.revision(),
            );
            let res = run_page(&mut e, cmd.clone(), 20, ms(t, 9000));
            assert_eq!(res, Err(EditRejected::ReadOnly), "{cmd:?}");
            assert_eq!(text(&e), before_text, "{cmd:?}");
            assert_eq!(
                (e.sel, e.undo_len(), e.redo_len(), e.buffer.revision()),
                (before_sel, u, r, rev),
                "{cmd:?}"
            );
        }
    }

    /// E42：読み取り専用でも移動・マウス・全選択は受け付ける
    #[test]
    fn e42_read_only_accepts_moves() {
        let t = t0();
        let mut e = st("ab|c");
        e.read_only = true;
        for cmd in [
            mv(MoveDir::Left),
            mvx(MoveDir::Right),
            click(1, 2),
            EditCmd::MouseDrag { pos: 2 },
            EditCmd::SelectAll,
        ] {
            assert!(run_page(&mut e, cmd.clone(), 20, t).is_ok(), "{cmd:?}");
        }
        assert_eq!(show(&e), "[abc]");
    }

    /// E43：範囲外・書記素の途中の位置は丸める（パニックしない）
    #[test]
    fn e43_out_of_range_positions() {
        let t = t0();
        let thumbs = "\u{1F44D}\u{1F3FD}"; // 8 バイト
        let mut e = st(&format!("a{thumbs}b|"));
        run(&mut e, click(3, 1), t); // 絵文字の途中（UTF-8 の途中ですらある）
        assert_eq!(e.sel.head, 1);
        run(&mut e, click(5, 1), t); // 肌色修飾子の直前（char 境界だが書記素の途中）
        assert_eq!(e.sel.head, 1);
        run(&mut e, click(usize::MAX, 3), t);
        assert_eq!(e.sel.head, e.buffer.len());
        run(&mut e, EditCmd::MouseDrag { pos: 1000 }, t);
        assert_eq!(e.sel.head, e.buffer.len());
    }

    /// E44：改行は `new_eol` で入る（Newline／貼り付け）
    #[test]
    fn e44_new_eol_crlf() {
        let t = t0();
        let mk = || EditorState::from_buffer(Buffer::from_text("a", Eol::CrLf));
        let mut e = mk();
        e.sel = Selection::caret(1);
        run(&mut e, EditCmd::Newline, t);
        assert_eq!(text(&e), "a\r\n");
        assert_eq!(e.sel.head, 3);
        assert_eq!(
            e.buffer.eol_summary(),
            crate::buffer::EolSummary { lf: 0, crlf: 1 }
        );
        let mut e = mk();
        e.sel = Selection::caret(1);
        run(&mut e, ins("x\ny\r\nz"), t);
        assert_eq!(text(&e), "ax\r\ny\r\nz");
        // インデントの引き継ぎも CRLF で
        let mut e = EditorState::from_buffer(Buffer::from_text("  a", Eol::CrLf));
        e.sel = Selection::caret(3);
        run(&mut e, EditCmd::Newline, t);
        assert_eq!(text(&e), "  a\r\n  ");
        assert_eq!(e.cursor_line_col(), (1, 2));
        // CRLF の Newline を Undo
        run(&mut e, EditCmd::Undo, ms(t, 10));
        assert_eq!(text(&e), "  a");
        assert_eq!(
            e.buffer.eol_summary(),
            crate::buffer::EolSummary { lf: 0, crlf: 0 }
        );
    }

    #[test]
    fn outcome_fields() {
        let t = t0();
        let mut e = st("ab\ncd|\nef");
        // 行内の挿入
        let o = run(&mut e, ins("X"), t);
        assert_eq!(
            o,
            EditOutcome {
                changed: Some(1..2),
                lines_delta: 0,
                cursor_moved: true,
                text_changed: true
            }
        );
        // 改行の挿入：行が増える
        let o = run(&mut e, EditCmd::Newline, ms(t, 5000));
        assert_eq!(
            o,
            EditOutcome {
                changed: Some(1..3),
                lines_delta: 1,
                cursor_moved: true,
                text_changed: true
            }
        );
        // 行をまたぐ選択の削除：行が減る
        e.sel = Selection { anchor: 1, head: 6 };
        let o = run(&mut e, EditCmd::DeleteBack, ms(t, 10_000));
        assert_eq!(text(&e), "a\n\nef");
        assert_eq!(
            o,
            EditOutcome {
                changed: Some(0..1),
                lines_delta: -1,
                cursor_moved: true,
                text_changed: true
            }
        );
        // 内容が変わらない
        let o = run(&mut e, mv(MoveDir::Right), ms(t, 11_000));
        assert_eq!(
            o,
            EditOutcome {
                changed: None,
                lines_delta: 0,
                cursor_moved: true,
                text_changed: false
            }
        );
        let o = run(&mut e, EditCmd::ShiftTab, ms(t, 12_000));
        assert_eq!(o, EditOutcome::default());
        // Undo／Redo も行の範囲を返す
        let o = run(&mut e, EditCmd::Undo, ms(t, 13_000));
        assert!(o.text_changed && o.changed.is_some() && o.lines_delta == 1);
        let o = run(&mut e, EditCmd::Redo, ms(t, 14_000));
        assert!(o.text_changed && o.changed.is_some() && o.lines_delta == -1);
        // 選択の置き換えは 1 つの範囲にまとまる
        let mut e = st("[ab\ncd]\nef");
        let o = run(&mut e, ins("Z\nW"), t);
        assert_eq!(text(&e), "Z\nW\nef");
        assert_eq!(o.changed, Some(0..2));
        assert_eq!(o.lines_delta, 0);
    }

    #[test]
    fn replacement_is_one_undo_step_even_when_typing_follows() {
        let mut e = st("ab[c]");
        let t = t0();
        run(&mut e, ins("x"), t);
        run(&mut e, ins("y"), ms(t, 10));
        assert_eq!(text(&e), "abxy");
        assert_eq!(e.undo_len(), 2);
        run(&mut e, EditCmd::Undo, ms(t, 20));
        assert_eq!(show(&e), "abx|");
        run(&mut e, EditCmd::Undo, ms(t, 30));
        assert_eq!(show(&e), "ab[c]");
    }

    #[test]
    fn insert_empty_and_noops() {
        let mut e = st("a|");
        let o = run(&mut e, ins(""), t0());
        assert_eq!(o, EditOutcome::default());
        assert_eq!(e.undo_len(), 0);
        let mut e = st("[a]");
        run(&mut e, ins(""), t0());
        assert_eq!(show(&e), "|", "empty insert over a selection deletes it");
        // 先頭での DeleteWordBack、末尾での DeleteWordForward
        let mut e = st("|ab");
        assert!(!run(&mut e, EditCmd::DeleteWordBack, t0()).text_changed);
        let mut e = st("ab|");
        assert!(!run(&mut e, EditCmd::DeleteWordForward, t0()).text_changed);
        assert!(!run(&mut e, EditCmd::DeleteForward, t0()).text_changed);
    }

    #[test]
    fn delete_word_across_line_join() {
        let mut e = st("foo\n|bar");
        run(&mut e, EditCmd::DeleteWordBack, t0());
        assert_eq!(show(&e), "foo|bar");
        let mut e = st("foo\r\n|bar");
        run(&mut e, EditCmd::DeleteWordBack, t0());
        assert_eq!(show(&e), "foo|bar");
        assert_eq!(
            e.buffer.eol_summary(),
            crate::buffer::EolSummary { lf: 0, crlf: 0 }
        );
        let mut e = st("foo|\nbar");
        run(&mut e, EditCmd::DeleteWordForward, t0());
        assert_eq!(show(&e), "foo|bar");
    }

    #[test]
    fn mouse_multi_click_and_shift() {
        let t = t0();
        // 2 回：空白の連続も 1 区間
        let mut e = st("a   b|");
        run(&mut e, click(2, 2), t);
        assert_eq!(show(&e), "a[   ]b");
        // 行末のダブルクリックは最後の区間
        let mut e = st("foo bar|");
        run(&mut e, click(7, 2), t);
        assert_eq!(show(&e), "foo [bar]");
        // shift + ダブルクリックで単語単位に拡張
        let mut e = st("foo |bar baz");
        run(
            &mut e,
            EditCmd::Mouse {
                pos: 9,
                clicks: 2,
                shift: true,
            },
            t,
        );
        assert_eq!(show(&e), "foo [bar baz]");
        // 3 回：CRLF の行は改行（CRLF）も含む
        let mut e = st("ab\r\ncd");
        run(&mut e, click(1, 3), t);
        assert_eq!(show(&e), "[ab\r\n]cd");
        // clicks = 0 は 1 回、4 以上は 3 回扱い
        let mut e = st("ab cd|");
        run(&mut e, click(1, 0), t);
        assert_eq!(show(&e), "a|b cd");
        run(&mut e, click(1, 9), t);
        assert_eq!(show(&e), "[ab cd]");
    }

    #[test]
    fn select_all_then_type_replaces() {
        let mut e = st("abc|");
        let t = t0();
        run(&mut e, EditCmd::SelectAll, t);
        run(&mut e, ins("z"), ms(t, 10));
        assert_eq!(show(&e), "z|");
        run(&mut e, EditCmd::Undo, ms(t, 20));
        assert_eq!(show(&e), "[abc]");
    }

    #[test]
    fn new_untitled_defaults() {
        let e = EditorState::new_untitled();
        assert_eq!(e.sel, Selection::caret(0));
        assert!(!e.read_only);
        assert_eq!(e.preferred_x, None);
        assert_eq!(e.buffer.line_count(), 1);
        assert_eq!(e.buffer.new_eol(), Eol::Lf);
        assert_eq!(e.cursor_line_col(), (0, 0));
        assert_eq!((e.undo_len(), e.redo_len()), (0, 0));
    }

    /// Undo 後の状態に、改行の内訳・行数が追従する
    #[test]
    fn undo_keeps_eol_summary() {
        let mut e = st("a|\r\nb");
        let t = t0();
        run(&mut e, EditCmd::DeleteForward, t);
        assert_eq!(text(&e), "ab");
        assert_eq!(
            e.buffer.eol_summary(),
            crate::buffer::EolSummary { lf: 0, crlf: 0 }
        );
        run(&mut e, EditCmd::Undo, ms(t, 10));
        assert_eq!(text(&e), "a\r\nb");
        assert_eq!(
            e.buffer.eol_summary(),
            crate::buffer::EolSummary { lf: 0, crlf: 1 }
        );
    }

    // ---- 単位 #5：クリップボード・IME（contracts/core-ui-clipboard-ime.md §2） ----------

    fn st_crlf(s: &str) -> EditorState {
        let mut e = st(s);
        let t = text(&e);
        e.buffer = Buffer::from_text(&t, Eol::CrLf);
        e
    }

    /// N01〜N07：`normalize_eol`（data-model §1.2 の表。Lf／CrLf の両方）
    #[test]
    fn n01_n07_normalize_eol() {
        // (ID, 入力, Lf, CrLf)
        let rows = [
            ("N01", "a\r\nb", "a\nb", "a\r\nb"),
            ("N02", "a\rb", "a\nb", "a\r\nb"),
            ("N03", "a\nb", "a\nb", "a\r\nb"),
            ("N04", "a\r\r\nb", "a\n\nb", "a\r\n\r\nb"),
            ("N05", "a\r", "a\n", "a\r\n"),
            ("N06", "日本語😀", "日本語😀", "日本語😀"),
            (
                "N07",
                "あ\r\nい\rう\nえ",
                "あ\nい\nう\nえ",
                "あ\r\nい\r\nう\r\nえ",
            ),
        ];
        for (id, input, lf, crlf) in rows {
            assert_eq!(normalize_eol(input, Eol::Lf), lf, "{id} Lf");
            assert_eq!(normalize_eol(input, Eol::CrLf), crlf, "{id} CrLf");
        }
        // 改行なしは借用のまま（確保しない）
        assert!(matches!(normalize_eol("日本語", Eol::Lf), Cow::Borrowed(_)));
        assert!(matches!(normalize_eol("", Eol::CrLf), Cow::Borrowed(_)));
    }

    /// S01〜S05：`sanitize_ime`（data-model §1.3、new_eol = Lf）
    #[test]
    fn s01_s05_sanitize_ime() {
        let rows = [
            ("S01", "日本語", "日本語"),
            ("S02", "a\r\nb", "a\nb"),
            ("S02b", "a\rb", "a\nb"),
            ("S03", "a\tb", "a\tb"),
            ("S04", "a\u{0001}b\u{007F}", "ab"),
            ("S05", "\u{0000}", ""),
        ];
        for (id, input, want) in rows {
            assert_eq!(sanitize_ime(input, Eol::Lf), want, "{id}");
        }
        assert_eq!(sanitize_ime("a\nb", Eol::CrLf), "a\r\nb", "S02 CrLf");
    }

    /// P01〜P03・P13：copy_text
    #[test]
    fn p01_p03_p13_copy_text() {
        let mut e = st("a[bc]d");
        assert_eq!(e.copy_text().as_deref(), Some("bc"), "P01");
        assert_eq!(show(&e), "a[bc]d", "P01 unchanged");
        assert_eq!(e.undo_len(), 0, "P01 history");
        assert_eq!(st("ab|c").copy_text(), None, "P02");
        assert_eq!(st("[a\r\nb]").copy_text().as_deref(), Some("a\r\nb"), "P03");
        e.read_only = true;
        e.sel = Selection { anchor: 0, head: 2 };
        assert_eq!(e.copy_text().as_deref(), Some("ab"), "P13");
    }

    /// P04・P05：cut_commit
    #[test]
    fn p04_p05_cut_commit() {
        let t = t0();
        let mut e = st("a[bc]d");
        let o = e.cut_commit(t).unwrap();
        assert_eq!(show(&e), "a|d", "P04");
        assert!(o.text_changed && o.cursor_moved, "P04 outcome");
        run(&mut e, EditCmd::Undo, ms(t, 10));
        assert_eq!(show(&e), "a[bc]d", "P04 undo");

        let mut e = st("ab|c");
        let o = e.cut_commit(t).unwrap();
        assert_eq!(show(&e), "ab|c", "P05");
        assert_eq!(o, EditOutcome::default(), "P05 outcome");
        assert_eq!(e.undo_len(), 0, "P05 history");
    }

    /// P06〜P09・P11・P15：paste の基本
    #[test]
    fn p06_p15_paste_table() {
        // (ID, 前, CrLf か, 貼り付け, 後, lines_delta, Undo 1 回後)
        let rows: [(&str, &str, bool, &str, &str, isize, &str); 7] = [
            ("P06", "ab|c", false, "XY", "abXY|c", 0, "ab|c"),
            ("P07", "a[bc]d", false, "XY", "aXY|d", 0, "a[bc]d"),
            ("P08", "a|", false, "1\r\n2\r3\n4", "a1\n2\n3\n4|", 3, "a|"),
            ("P09", "a|", true, "1\n2", "a1\r\n2|", 1, "a|"),
            ("P11", "a|", false, "", "a|", 0, "a|"),
            ("P15", "|", false, "a\u{FFFD}b😀", "a\u{FFFD}b😀|", 0, "|"),
            ("P07b", "[a\nb]c", false, "X\nY", "X\nY|c", 0, "[a\nb]c"),
        ];
        for (id, before, crlf, input, after, delta, undo) in rows {
            let mut e = if crlf { st_crlf(before) } else { st(before) };
            let t = t0();
            let o = e.paste(input, t).unwrap();
            assert_eq!(show(&e), after, "{id} after");
            assert_eq!(o.lines_delta, delta, "{id} lines_delta");
            assert_eq!(o.text_changed, !input.is_empty(), "{id} text_changed");
            if input.is_empty() {
                assert_eq!(e.undo_len(), 0, "{id} history");
                continue;
            }
            run(&mut e, EditCmd::Undo, ms(t, 10));
            assert_eq!(show(&e), undo, "{id} undo");
        }
    }

    /// P10：貼り付けは前後の入力とまとめない
    #[test]
    fn p10_paste_not_merged_with_typing() {
        let mut e = st("|");
        let base = t0();
        run(&mut e, ins("a"), ms(base, 0));
        run(&mut e, ins("b"), ms(base, 100));
        e.paste("X", ms(base, 200)).unwrap();
        run(&mut e, ins("y"), ms(base, 300));
        assert_eq!(show(&e), "abXy|", "P10");
        run(&mut e, EditCmd::Undo, ms(base, 400));
        assert_eq!(show(&e), "abX|", "P10 undo 1");
        run(&mut e, EditCmd::Undo, ms(base, 410));
        assert_eq!(show(&e), "ab|", "P10 undo 2");
        run(&mut e, EditCmd::Undo, ms(base, 420));
        assert_eq!(show(&e), "|", "P10 undo 3");
    }

    /// P12・I05：read_only は拒否し、内容・履歴・選択を変えない
    #[test]
    fn p12_i05_read_only_rejected() {
        let mut e = st("[ab]c");
        e.read_only = true;
        let t = t0();
        assert_eq!(e.cut_commit(t), Err(EditRejected::ReadOnly), "P12 cut");
        assert_eq!(e.paste("x", t), Err(EditRejected::ReadOnly), "P12 paste");
        assert_eq!(
            e.commit_ime("日本語", t),
            Err(EditRejected::ReadOnly),
            "I05"
        );
        assert_eq!(show(&e), "[ab]c", "P12 unchanged");
        assert_eq!(e.undo_len(), 0, "P12 history");
    }

    /// P14：1 MB・2 万行（CRLF）の貼り付けと Undo
    #[test]
    fn p14_paste_1mb_20k_lines() {
        // 1 行 = 48 バイト（日本語 8 文字 24 + ASCII 24）+ CRLF 2 → 50 バイト × 20,000 行 = 1 MB
        let line = "日本語のテキスト0123456789abcdefghijklmn\r\n";
        assert_eq!(line.len(), 50);
        let input = line.repeat(20_000);
        assert_eq!(input.len(), 1_000_000, "fixture size");
        let want = normalize_eol(&input, Eol::Lf).into_owned();

        let mut e = st("|");
        let t = t0();
        let o = e.paste(&input, t).unwrap();
        assert_eq!(o.lines_delta, 20_000, "P14 lines_delta");
        assert_eq!(text(&e), want, "P14 content");
        assert_eq!(e.sel, Selection::caret(want.len()), "P14 cursor");
        run(&mut e, EditCmd::Undo, ms(t, 10));
        assert_eq!(show(&e), "|", "P14 undo");
    }

    /// I01〜I04・I06：commit_ime
    #[test]
    fn i01_i06_commit_ime() {
        let base = t0();
        // I01：直前の入力が 1 秒以上前 → Undo で確定文字列だけ戻る
        let mut e = st("|");
        run(&mut e, ins("a"), ms(base, 0));
        run(&mut e, ins("b"), ms(base, 100));
        e.commit_ime("日本語", ms(base, 1500)).unwrap();
        assert_eq!(show(&e), "ab日本語|", "I01");
        run(&mut e, EditCmd::Undo, ms(base, 1600));
        assert_eq!(show(&e), "ab|", "I01 undo");

        // I02：選択の置き換え
        let mut e = st("[ab]c");
        e.commit_ime("日本語", base).unwrap();
        assert_eq!(show(&e), "日本語|c", "I02");
        run(&mut e, EditCmd::Undo, ms(base, 10));
        assert_eq!(show(&e), "[ab]c", "I02 undo");

        // I03：空・制御文字だけなら変化なし
        for s in ["", "\u{0001}"] {
            let mut e = st("a|");
            let o = e.commit_ime(s, base).unwrap();
            assert_eq!(show(&e), "a|", "I03 {s:?}");
            assert_eq!(o, EditOutcome::default(), "I03 outcome {s:?}");
            assert_eq!(e.undo_len(), 0, "I03 history {s:?}");
        }

        // I04：改行は new_eol に揃える
        let mut e = st("a|");
        let o = e.commit_ime("x\r\ny", base).unwrap();
        assert_eq!(show(&e), "ax\ny|", "I04");
        assert_eq!(o.lines_delta, 1, "I04 lines_delta");

        // I06：直前の Type（0.1 秒前）とまとまる
        let mut e = st("|");
        run(&mut e, ins("に"), ms(base, 0));
        e.commit_ime("本", ms(base, 100)).unwrap();
        assert_eq!(show(&e), "に本|", "I06");
        run(&mut e, EditCmd::Undo, ms(base, 200));
        assert_eq!(show(&e), "|", "I06 undo");
    }

    // ---- 検索・置換（単位 #7）：Select・ReplaceRanges（B01〜B14、B17）-------------------

    fn replace_cmd(ranges: &[Range<usize>], text: &str) -> EditCmd {
        EditCmd::ReplaceRanges {
            ranges: ranges.to_vec(),
            text: text.to_owned(),
        }
    }

    /// 範囲 1 つの `ReplaceRanges`。
    fn replace1(r: Range<usize>, text: &str) -> EditCmd {
        EditCmd::ReplaceRanges {
            ranges: vec![r],
            text: text.to_owned(),
        }
    }

    #[test]
    fn b01_replace_one() {
        let mut e = st("|foo foo foo");
        let o = run(&mut e, replace1(0..3, "bar"), t0());
        assert_eq!(show(&e), "bar| foo foo", "B01");
        assert_eq!(e.undo_len(), 1, "B01");
        assert_eq!(o.changed, Some(0..1), "B01");
        assert!(o.text_changed && o.cursor_moved, "B01");
        assert_eq!(o.lines_delta, 0);
    }

    #[test]
    fn b02_to_b04_replace_all_undo_redo() {
        let mut e = st("[foo] foo foo");
        let base = t0();
        let o = run(&mut e, replace_cmd(&[0..3, 4..7, 8..11], "bar"), base);
        assert_eq!(text(&e), "bar bar bar", "B02");
        assert_eq!(e.undo_len(), 1, "B02");
        assert!(o.text_changed);
        assert_eq!(o.changed, Some(0..1), "B02");
        // B03：1 回の Undo で全部戻り、選択は置換の前
        run(&mut e, EditCmd::Undo, ms(base, 10));
        assert_eq!(show(&e), "[foo] foo foo", "B03");
        assert_eq!(e.undo_len(), 0, "B03");
        // B04：Redo
        run(&mut e, EditCmd::Redo, ms(base, 20));
        assert_eq!(text(&e), "bar bar bar", "B04");
        assert_eq!(e.undo_len(), 1, "B04");
    }

    #[test]
    fn b05_replacement_is_not_searched_again() {
        let mut e = st("|a a a");
        run(&mut e, replace_cmd(&[0..1, 2..3, 4..5], "aa"), t0());
        assert_eq!(text(&e), "aa aa aa", "B05");
    }

    #[test]
    fn b06_replace_with_empty_deletes() {
        let mut e = st("|foo");
        let o = run(&mut e, replace1(0..3, ""), t0());
        assert_eq!(show(&e), "|", "B06");
        assert!(o.text_changed);
        assert_eq!(e.undo_len(), 1);
        run(&mut e, EditCmd::Undo, ms(t0(), 10));
        assert_eq!(text(&e), "foo");
    }

    #[test]
    fn b07_read_only_is_rejected() {
        let mut e = st("[foo] foo");
        e.read_only = true;
        let rev = e.buffer.revision();
        let r = run_page(&mut e, replace_cmd(&[0..3, 4..7], "x"), 20, t0());
        assert_eq!(r, Err(EditRejected::ReadOnly), "B07");
        assert_eq!(show(&e), "[foo] foo", "B07");
        assert_eq!(e.undo_len(), 0, "B07");
        assert_eq!(e.buffer.revision(), rev, "B07");
    }

    #[test]
    fn b08_empty_ranges_do_nothing() {
        let mut e = st("a|bc");
        let o = run(&mut e, replace_cmd(&[], "x"), t0());
        assert_eq!(o, EditOutcome::default(), "B08");
        assert!(!o.text_changed);
        assert_eq!(e.undo_len(), 0, "B08");
        assert_eq!(show(&e), "a|bc");
        // 直前の入力とのまとめを壊さない
        let base = t0();
        let mut e = st("|");
        run(&mut e, ins("a"), base);
        run(&mut e, replace_cmd(&[], "x"), ms(base, 10));
        run(&mut e, ins("b"), ms(base, 20));
        assert_eq!(e.undo_len(), 1, "B08 coalescing kept");
    }

    #[test]
    fn b09_multiple_shifts_caret() {
        let mut e = st("x foo y foo |z");
        run(&mut e, replace_cmd(&[2..5, 8..11], "ab"), t0());
        assert_eq!(show(&e), "x ab y ab |z", "B09");
        // カーソルが範囲の手前なら動かない
        let mut e = st("|x foo y foo z");
        run(&mut e, replace_cmd(&[2..5, 8..11], "ab"), t0());
        assert_eq!(show(&e), "|x ab y ab z");
        // 間にあれば手前の範囲の分だけ
        let mut e = st("x foo y| foo z");
        run(&mut e, replace_cmd(&[2..5, 8..11], "abcd"), t0());
        assert_eq!(show(&e), "x abcd y| abcd z");
        // 選択があるときはカーソル（head）側を基準に、選択は解除
        let mut e = st("[x foo y foo ]z");
        run(&mut e, replace_cmd(&[2..5, 8..11], "ab"), t0());
        assert_eq!(show(&e), "x ab y ab |z");
    }

    #[test]
    fn b10_caret_inside_range_goes_after_replacement() {
        let mut e = st("xf|ooy");
        run(&mut e, replace1(1..4, "Q"), t0());
        assert_eq!(show(&e), "xQ|y", "B10");
        // 複数のうち範囲の中
        let mut e = st("foo f|oo foo");
        run(&mut e, replace_cmd(&[0..3, 4..7, 8..11], "bazz"), t0());
        assert_eq!(show(&e), "bazz bazz| bazz");
    }

    #[test]
    fn b11_replace_is_its_own_undo_step() {
        let base = t0();
        let mut e = st("|foo");
        run(&mut e, ins("a"), ms(base, 0));
        run(&mut e, replace1(1..4, "X"), ms(base, 10));
        run(&mut e, ins("b"), ms(base, 20));
        assert_eq!(text(&e), "aXb", "B11");
        assert_eq!(e.undo_len(), 3, "B11");
        run(&mut e, EditCmd::Undo, ms(base, 30));
        assert_eq!(text(&e), "aX", "B11 undo 1");
        run(&mut e, EditCmd::Undo, ms(base, 40));
        assert_eq!(text(&e), "afoo", "B11 undo 2");
    }

    #[test]
    fn b12_select_sets_selection_and_seals() {
        let base = t0();
        let mut e = st("|foo foo foo");
        let rev = e.buffer.revision();
        let o = run(&mut e, EditCmd::Select { anchor: 4, head: 7 }, base);
        assert_eq!(show(&e), "foo [foo] foo", "B12");
        assert!(!o.text_changed, "B12");
        assert!(o.cursor_moved, "B12");
        assert_eq!(e.buffer.revision(), rev);
        // 開いた Type の操作を閉じる：後の入力はまとまらない
        let mut e = st("|");
        run(&mut e, ins("a"), ms(base, 0));
        run(&mut e, EditCmd::Select { anchor: 1, head: 1 }, ms(base, 10));
        run(&mut e, ins("b"), ms(base, 20));
        assert_eq!(e.undo_len(), 2, "B12 seal");
        // 逆向き
        let mut e = st("foo foo");
        run(&mut e, EditCmd::Select { anchor: 7, head: 4 }, base);
        assert_eq!(show(&e), "foo «foo»");
        // 上下移動の x は捨てる
        e.preferred_x = Some(10.0);
        run(&mut e, EditCmd::Select { anchor: 0, head: 0 }, base);
        assert_eq!(e.preferred_x, None);
    }

    #[test]
    fn b13_select_is_allowed_when_read_only() {
        let mut e = st("foo foo");
        e.read_only = true;
        let r = run_page(&mut e, EditCmd::Select { anchor: 4, head: 7 }, 20, t0());
        assert!(r.is_ok(), "B13");
        assert_eq!(show(&e), "foo [foo]", "B13");
    }

    #[test]
    fn b14_select_clamps() {
        let mut e = st("abcde");
        run(
            &mut e,
            EditCmd::Select {
                anchor: 3,
                head: 99,
            },
            t0(),
        );
        assert_eq!(show(&e), "abc[de]", "B14");
        // 文字の途中は前の文字境界へ
        let mut e = st("日本");
        run(&mut e, EditCmd::Select { anchor: 1, head: 4 }, t0());
        assert_eq!(e.sel, Selection { anchor: 0, head: 3 });
        // 書記素の途中でも選べる（結合文字の前の e：M-18）
        let mut e = st("e\u{301}x");
        run(&mut e, EditCmd::Select { anchor: 0, head: 1 }, t0());
        assert_eq!(e.sel, Selection { anchor: 0, head: 1 });
    }

    #[test]
    fn replace_ranges_discards_invalid_elements() {
        // 範囲外・重なり・逆順の要素は捨てる（落ちない）
        let mut e = st("|foo foo");
        run(&mut e, replace_cmd(&[0..3, 2..5, 4..7, 6..99], "X"), t0());
        assert_eq!(text(&e), "X X");
        // 空の範囲＋空の置換語は何もしない
        let mut e = st("|foo");
        let o = run(&mut e, replace1(1..1, ""), t0());
        assert_eq!(o, EditOutcome::default());
        assert_eq!(e.undo_len(), 0);
        // 空の範囲＋置換語は挿入
        let mut e = st("|foo");
        run(&mut e, replace1(1..1, "-"), t0());
        assert_eq!(text(&e), "f-oo");
    }

    #[test]
    fn replace_ranges_outcome_changed_and_lines() {
        // 改行をまたぐ範囲の外側の置換：changed は触れた行すべて
        let mut e = st("|foo\nbar\nfoo\n");
        let o = run(&mut e, replace_cmd(&[0..3, 8..11], "x"), t0());
        assert_eq!(text(&e), "x\nbar\nx\n");
        assert_eq!(o.changed, Some(0..3));
        assert_eq!(o.lines_delta, 0);
    }

    /// 固定シードの xorshift64。
    fn rnd(x: &mut u64) -> u64 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x
    }

    /// B17：ランダムな本文・検索語・置換語で「すべて置換 → Undo」が元の内容（`content_hash`・改行の内訳）に戻る（500 通り、SC-004）。
    #[test]
    fn b17_replace_all_then_undo_restores_content() {
        use crate::search::{Query, find_all};
        const ALPHABET: &[char] = &[
            'a', 'A', 'b', 'B', ' ', '\n', '\r', 'é', '日', '本', '\u{301}', 'K', '\u{212A}',
        ];
        let mut x = 0x1234_5678_9ABC_DEF1u64;
        let base = t0();
        let mut replaced_cases = 0;
        for case in 0..500u64 {
            let len = 1 + (rnd(&mut x) % 300) as usize;
            let width = if case % 2 == 0 { 5 } else { ALPHABET.len() };
            let body: String = (0..len)
                .map(|_| ALPHABET[(rnd(&mut x) % width as u64) as usize])
                .collect();
            let chars: Vec<char> = body.chars().collect();
            let from = (rnd(&mut x) as usize) % chars.len();
            let qlen = 1 + (rnd(&mut x) % 3) as usize;
            let query: String = chars[from..].iter().take(qlen).collect();
            let rlen = (rnd(&mut x) % 4) as usize;
            let with: String = (0..rlen)
                .map(|_| ALPHABET[(rnd(&mut x) % 4) as usize])
                .filter(|c| *c != '\n' && *c != '\r')
                .collect();
            let case_sensitive = rnd(&mut x).is_multiple_of(2);

            let mut e = EditorState::from_buffer(Buffer::from_text(&body, Eol::Lf));
            let c0 = (rnd(&mut x) as usize) % (e.buffer.len() + 1);
            e.sel = Selection::caret(e.buffer.clamp(c0));
            let (hash0, eol0, sel0) = (e.buffer.content_hash(), e.buffer.eol_summary(), e.sel);

            let q = Query::new(query.clone(), case_sensitive);
            let m = find_all(e.buffer.chunks(), &q, None, None).unwrap();
            let ranges: Vec<Range<usize>> = m.ranges.iter().map(|r| r.range()).collect();
            let n = ranges.len();
            run(&mut e, replace_cmd(&ranges, &with), base);
            assert_eq!(e.undo_len(), usize::from(n > 0), "B17 case={case}");
            if n > 0 {
                replaced_cases += 1;
                let after = text_of_replaced(&body, &ranges, &with);
                assert_eq!(text(&e), after, "B17 replaced case={case}");
                let (hash1, eol1) = (e.buffer.content_hash(), e.buffer.eol_summary());
                run(&mut e, EditCmd::Undo, ms(base, 10));
                assert_eq!(e.buffer.content_hash(), hash0, "B17 undo case={case}");
                assert_eq!(e.buffer.eol_summary(), eol0, "B17 eol case={case}");
                assert_eq!(e.sel, sel0, "B17 sel case={case}");
                run(&mut e, EditCmd::Redo, ms(base, 20));
                assert_eq!(e.buffer.content_hash(), hash1, "B17 redo case={case}");
                assert_eq!(e.buffer.eol_summary(), eol1, "B17 redo eol case={case}");
            } else {
                assert_eq!(e.buffer.content_hash(), hash0);
            }
        }
        assert!(replaced_cases > 300, "the random cases should mostly match");
    }

    /// 置換後の本文（`ranges` は昇順・重ならない）。
    fn text_of_replaced(text: &str, ranges: &[Range<usize>], with: &str) -> String {
        let mut out = String::new();
        let mut last = 0;
        for r in ranges {
            out.push_str(&text[last..r.start]);
            out.push_str(with);
            last = r.end;
        }
        out.push_str(&text[last..]);
        out
    }

    /// 密な一致の「すべて置換」（1 つの区間の置き換え）も、内容・改行の内訳・選択・Undo／Redo が 1 件ずつと同じ。
    #[test]
    fn dense_replace_all_matches_the_per_range_result() {
        use crate::search::{Query, find_all};
        let cases: [(String, &str, &str); 4] = [
            ("ab\r\n".repeat(300), "\r", ""),
            ("ab\r\n".repeat(300), "b", "B\n"),
            ("日本語 ".repeat(200), "本", "x"),
            ("e".repeat(100), "e", "EE"),
        ];
        for (body, query, with) in cases {
            let mut e = EditorState::from_buffer(Buffer::from_text(&body, Eol::Lf));
            e.sel = Selection::caret(e.buffer.len() / 2);
            let (hash0, eol0, sel0) = (e.buffer.content_hash(), e.buffer.eol_summary(), e.sel);
            let m = find_all(e.buffer.chunks(), &Query::new(query, true), None, None).unwrap();
            let ranges: Vec<Range<usize>> = m.ranges.iter().map(|r| r.range()).collect();
            assert!(ranges.len() >= DENSE_MIN);
            run(&mut e, replace_cmd(&ranges, with), t0());
            let after = text_of_replaced(&body, &ranges, with);
            assert_eq!(text(&e), after);
            assert_eq!(
                e.buffer.eol_summary(),
                Buffer::from_text(&after, Eol::Lf).eol_summary()
            );
            assert_eq!(e.undo_len(), 1);
            // 選択は 1 件ずつのときと同じ規則（元のカーソルを長さの差だけずらす）
            let shift: isize = ranges
                .iter()
                .filter(|r| r.end <= sel0.head)
                .map(|r| with.len() as isize - r.len() as isize)
                .sum();
            let inside = ranges
                .iter()
                .find(|r| r.start < sel0.head && sel0.head < r.end);
            if inside.is_none() {
                assert_eq!(e.sel.head as isize, sel0.head as isize + shift);
            }
            let h1 = e.buffer.content_hash();
            run(&mut e, EditCmd::Undo, ms(t0(), 10));
            assert_eq!(
                (e.buffer.content_hash(), e.buffer.eol_summary()),
                (hash0, eol0)
            );
            assert_eq!(e.sel, sel0);
            run(&mut e, EditCmd::Redo, ms(t0(), 20));
            assert_eq!(e.buffer.content_hash(), h1);
        }
    }

    /// 測定（既定では実行しない）：10 MB の内容で `find_all`（区別あり・なし・打ち切り）と、すべて置換・Undo の時間を
    /// UI を使わずに測る（単位 #7 の SC-005〜SC-007・R-01・R-05 の見積もりの確認）。
    /// `cargo test --release -p ulide-core editor::tests::bench_find_replace_10mb -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_find_replace_10mb_offscreen() {
        use crate::search::{MATCH_LIMIT, Query, find_all};
        let line = "the quick brown fox jumps over the lazy dog; needle 0123456789 Needle end\n";
        let mut text = String::with_capacity(10_000_100);
        while text.len() + line.len() <= 10_000_000 {
            text.push_str(line);
        }
        let mb1 = &text[..text[..1_000_000].rfind('\n').unwrap() + 1];
        let b10 = Buffer::from_text(&text, Eol::Lf);
        let b1 = Buffer::from_text(mb1, Eol::Lf);
        let best = |f: &dyn Fn() -> usize| {
            let mut best = f64::MAX;
            let mut n = 0;
            for _ in 0..5 {
                let t = Instant::now();
                n = f();
                best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            }
            (best, n)
        };
        let q = |s: &str, cs: bool| Query::new(s, cs);
        for (name, b) in [("1 MB", &b1), ("10 MB", &b10)] {
            for (label, query, cs, limit) in [
                ("needle cs", "needle", true, Some(MATCH_LIMIT)),
                ("needle ci", "needle", false, Some(MATCH_LIMIT)),
                ("e cs limit", "e", true, Some(MATCH_LIMIT)),
                ("e ci unlimited", "e", false, None),
            ] {
                let qq = q(query, cs);
                let (ms_, n) =
                    best(&|| find_all(b.chunks(), &qq, limit, None).unwrap().ranges.len());
                eprintln!("find_all {name} {label}: {ms_:.2} ms ({n} matches)");
            }
        }
        let mut e = EditorState::from_buffer(Buffer::from_text(&text, Eol::Lf));
        let hash0 = e.buffer.content_hash();
        let t = Instant::now();
        let m = find_all(e.buffer.chunks(), &q("e", true), None, None).unwrap();
        let ranges: Vec<Range<usize>> = m.ranges.iter().map(|r| r.range()).collect();
        let find_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        run(&mut e, replace_cmd(&ranges, "E"), t0());
        let replace_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        run(&mut e, EditCmd::Undo, ms(t0(), 10));
        let undo_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(e.buffer.content_hash(), hash0);
        eprintln!(
            "replace all 10 MB e->E: {} matches, find {find_ms:.1} ms + replace {replace_ms:.1} ms, undo {undo_ms:.1} ms",
            ranges.len()
        );
    }

    // ---- 行編集コマンド（MoveLines など） ---------------------------------------------

    /// `st` と同じ表記から、改行を CRLF にした状態も作る。
    fn stx(s: &str, crlf: bool) -> EditorState {
        let e = st(s);
        if !crlf {
            return e;
        }
        let plain = text(&e);
        let conv = |p: usize| p + plain[..p].matches('\n').count();
        let mut c =
            EditorState::from_buffer(Buffer::from_text(&plain.replace('\n', "\r\n"), Eol::CrLf));
        c.sel = Selection {
            anchor: conv(e.sel.anchor),
            head: conv(e.sel.head),
        };
        c
    }

    fn show_lf(e: &EditorState) -> String {
        show(e).replace("\r\n", "\n")
    }

    /// LF と CRLF の両方で `before` → `cmd` → `after`。1 回の Undo で元の文字列・選択、Redo で結果に戻る。
    /// 改行は元のまま（CRLF に単独の LF が混ざらない）。
    fn chk(before: &str, cmd: EditCmd, after: &str) {
        for crlf in [false, true] {
            let mut e = stx(before, crlf);
            let orig = show(&e);
            let out = run(&mut e, cmd.clone(), t0());
            assert_eq!(show_lf(&e), after, "crlf={crlf} cmd={cmd:?}");
            assert!(out.text_changed, "crlf={crlf} cmd={cmd:?}");
            let t = text(&e);
            if crlf {
                assert_eq!(t.matches('\n').count(), t.matches("\r\n").count());
            } else {
                assert!(!t.contains('\r'));
            }
            assert_eq!(e.undo_len(), 1);
            run(&mut e, EditCmd::Undo, t0());
            assert_eq!(show(&e), orig, "undo crlf={crlf} cmd={cmd:?}");
            run(&mut e, EditCmd::Redo, t0());
            assert_eq!(text(&e), t, "redo crlf={crlf}");
        }
    }

    /// 内容も履歴も変わらない（`e` の状態はそのまま）。
    fn chk_noop(before: &str, cmd: EditCmd) {
        for crlf in [false, true] {
            let mut e = stx(before, crlf);
            let orig = show(&e);
            let out = run(&mut e, cmd.clone(), t0());
            assert!(!out.text_changed);
            assert_eq!(show(&e), orig);
            assert_eq!(e.undo_len(), 0);
        }
    }

    fn mvl(down: bool) -> EditCmd {
        EditCmd::MoveLines { down }
    }
    fn cpl(down: bool) -> EditCmd {
        EditCmd::CopyLines { down }
    }
    fn ind(outdent: bool, unit: lines::Indent) -> EditCmd {
        EditCmd::Indent { outdent, unit }
    }
    fn cmt(token: &'static str) -> EditCmd {
        EditCmd::ToggleComment { token }
    }

    #[test]
    fn lines_move() {
        chk("a\n[b\nc]\nd", mvl(false), "[b\nc]\na\nd");
        chk("[a\nb]\nc\nd", mvl(true), "c\n[a\nb]\nd");
        chk("a\nb|\nc", mvl(false), "b|\na\nc");
        chk("a|\nb\nc", mvl(true), "b\na|\nc");
        // 最終行（改行なし）
        chk("a\n|b", mvl(false), "|b\na");
        chk("|a\nb", mvl(true), "b\n|a");
        // 逆向きの選択
        chk("a\n«b\nc»", mvl(false), "«b\nc»\na");
        // 選択の終端が次の行の行頭：その行は動かさない
        chk("x\n[a\nb\n]c", mvl(true), "x\nc\n[a\nb]");
        chk("x\ny\n[a\nb\n]c\n", mvl(false), "x\n[a\nb\n]y\nc\n");
        // 行の途中のカーソルは同じ列のまま
        chk("ab\ncd|e", mvl(false), "cd|e\nab");
    }

    #[test]
    fn lines_move_edges_are_noop() {
        chk_noop("a|\nb", mvl(false));
        chk_noop("[a\nb]", mvl(false));
        chk_noop("a\nb|", mvl(true));
        chk_noop("a\n[b\nc]", mvl(true));
        chk_noop("|", mvl(true));
    }

    #[test]
    fn lines_copy() {
        chk("a\n|b\nc", cpl(true), "a\nb\n|b\nc");
        chk("a\n|b\nc", cpl(false), "a\n|b\nb\nc");
        chk("a\nb|", cpl(true), "a\nb\nb|");
        chk("a\nb|", cpl(false), "a\nb|\nb");
        chk("[a\nb]\nc", cpl(true), "a\nb\n[a\nb]\nc");
        chk("[a\nb]\nc", cpl(false), "[a\nb]\na\nb\nc");
        chk("[a\nb\n]c", cpl(true), "a\nb\n[a\nb\n]c");
        chk("|", cpl(true), "\n|");
        chk("a|\n", cpl(true), "a\na|\n");
    }

    #[test]
    fn lines_delete() {
        chk("a\n|b\nc", EditCmd::DeleteLines, "a\n|c");
        chk("|a\nb", EditCmd::DeleteLines, "|b");
        chk("a\nb|", EditCmd::DeleteLines, "|a");
        chk("a\n|", EditCmd::DeleteLines, "|a");
        chk("[a\nb\n]c\nd", EditCmd::DeleteLines, "|c\nd");
        chk("a\n[b\nc]", EditCmd::DeleteLines, "|a");
        chk("a|", EditCmd::DeleteLines, "|");
        chk("[a\nb]", EditCmd::DeleteLines, "|");
        chk("a\nb\n|c\n", EditCmd::DeleteLines, "a\nb\n|");
        chk_noop("|", EditCmd::DeleteLines);
    }

    #[test]
    fn lines_select_line() {
        let cases = [
            ("a|b\ncd", "[ab\n]cd"),
            ("ab\nc|d", "ab\n[cd]"),
            ("a[b\nc]d\ne", "[ab\ncd\n]e"),
            ("[ab\n]cd", "[ab\n]cd"),
            ("|", "|"),
        ];
        for crlf in [false, true] {
            for (b, a) in cases {
                let mut e = stx(b, crlf);
                let out = run(&mut e, EditCmd::SelectLine, t0());
                assert_eq!(show_lf(&e), a, "crlf={crlf}");
                assert!(!out.text_changed);
                // 読み取り専用でも使える
                let mut e = stx(b, crlf);
                e.read_only = true;
                assert!(run_page(&mut e, EditCmd::SelectLine, 20, t0()).is_ok());
                assert_eq!(show_lf(&e), a);
            }
        }
    }

    #[test]
    fn lines_insert_line() {
        let below = EditCmd::InsertLine { above: false };
        let above = EditCmd::InsertLine { above: true };
        chk("  a|b\nc", below.clone(), "  ab\n  |\nc");
        chk("  a|b\nc", above.clone(), "  |\n  ab\nc");
        chk("\tx|", below.clone(), "\tx\n\t|");
        chk("x|", above.clone(), "|\nx");
        chk("|", below.clone(), "\n|");
        chk("a\n|b", below, "a\nb\n|");
        // 選択があっても行は分けない（カーソル側の行）
        chk(
            "a
«b
c»",
            above,
            "a
|
b
c",
        );
    }

    #[test]
    fn lines_indent() {
        use lines::Indent::{Spaces, Tab};
        chk("[a\n\nb]", ind(false, Tab), "[\ta\n\n\tb]");
        chk("|a", ind(false, Tab), "\t|a");
        chk("a|", ind(false, Spaces(2)), "  a|");
        chk("[a\nb\n]c", ind(false, Spaces(2)), "[  a\n  b\n]c");
        chk("«a\nb»", ind(false, Spaces(4)), "«    a\n    b»");
        // 空行だけなら何もしない
        chk_noop("|\n", ind(false, Tab));
        chk("\t\ta|", ind(true, Tab), "\ta|");
        chk("    a|", ind(true, Tab), "a|");
        chk("  a|", ind(true, Spaces(4)), "a|");
        chk("    a|", ind(true, Spaces(2)), "  a|");
        chk("\ta|", ind(true, Spaces(2)), "a|");
        chk("  |a", ind(true, Spaces(4)), "|a");
        chk(" | a", ind(true, Spaces(4)), "|a");
        chk("[  a\n b\nc]", ind(true, Spaces(4)), "[a\nb\nc]");
        chk_noop("|a", ind(true, Tab));
    }

    #[test]
    fn lines_comment() {
        chk("[a\n\nb]", cmt("//"), "[// a\n\n// b]");
        chk("[  a\n    b]", cmt("//"), "[  // a\n  //   b]");
        chk("[// a\n//b]", cmt("//"), "[a\nb]");
        chk("[// a\nb]", cmt("//"), "[// // a\n// b]");
        chk("  // a|", cmt("//"), "  a|");
        chk("a|", cmt("#"), "# a|");
        chk("|a", cmt("#"), "# |a");
        chk("[REM x\n  REM y]", cmt("REM"), "[x\n  y]");
        chk("[a\n\nb\n]c", cmt("--"), "[-- a\n\n-- b\n]c");
        chk_noop("[\n\n]", cmt("//"));
        chk_noop("  |", cmt("//"));
    }

    #[test]
    fn lines_goto() {
        for crlf in [false, true] {
            let mut e = stx(
                "ab
cd
|", crlf,
            );
            e.read_only = true;
            let r = run_page(
                &mut e,
                EditCmd::GotoLine {
                    line: 1,
                    col: Some(1),
                },
                20,
                t0(),
            );
            assert!(r.is_ok());
            assert_eq!(
                show_lf(&e),
                "ab
c|d
"
            );
        }
        let mut e = st("ab\ncd\n|");
        run(
            &mut e,
            EditCmd::GotoLine {
                line: 1,
                col: Some(1),
            },
            t0(),
        );
        assert_eq!(show(&e), "ab\nc|d\n");
        run(
            &mut e,
            EditCmd::GotoLine {
                line: 1,
                col: Some(99),
            },
            t0(),
        );
        assert_eq!(show(&e), "ab\ncd|\n");
        run(&mut e, EditCmd::GotoLine { line: 0, col: None }, t0());
        assert_eq!(show(&e), "|ab\ncd\n");
        run(
            &mut e,
            EditCmd::GotoLine {
                line: 99,
                col: None,
            },
            t0(),
        );
        assert_eq!(show(&e), "ab\ncd\n|");
        assert_eq!(e.undo_len(), 0);
    }

    #[test]
    fn lines_commands_reject_when_read_only() {
        use lines::Indent::Tab;
        let cmds = vec![
            mvl(true),
            mvl(false),
            cpl(true),
            cpl(false),
            EditCmd::DeleteLines,
            EditCmd::InsertLine { above: true },
            EditCmd::InsertLine { above: false },
            ind(false, Tab),
            ind(true, Tab),
            cmt("//"),
        ];
        for c in cmds {
            let mut e = st("a\n|b\nc");
            e.read_only = true;
            let before = show(&e);
            assert_eq!(
                run_page(&mut e, c.clone(), 20, t0()),
                Err(EditRejected::ReadOnly),
                "{c:?}"
            );
            assert_eq!(show(&e), before);
            assert_eq!(e.undo_len(), 0);
        }
    }

    #[test]
    fn lines_ops_are_not_merged_with_typing() {
        let mut e = st("|a\nb");
        let base = t0();
        run(&mut e, ins("x"), base);
        run(&mut e, mvl(true), ms(base, 10));
        run(&mut e, ins("y"), ms(base, 20));
        assert_eq!(e.undo_len(), 3);
    }

    #[test]
    fn lines_ops_on_100k_lines_are_fast() {
        let body = "let x = 1;\n".repeat(100_000);
        let mut e = EditorState::from_buffer(Buffer::from_text(&body, Eol::Lf));
        e.sel = Selection::caret(e.buffer.line_start(50_000));
        let start = Instant::now();
        let cmds = [
            mvl(true),
            mvl(false),
            cpl(true),
            cpl(false),
            EditCmd::InsertLine { above: false },
            ind(false, lines::Indent::Tab),
            cmt("//"),
            EditCmd::SelectLine,
            EditCmd::DeleteLines,
        ];
        for c in cmds {
            run(&mut e, c, t0());
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(e.buffer.line_count(), 100_003);
    }

    #[test]
    fn cf13_apply_replace_range_conflict_resolve_single_undo_redo() {
        use crate::git::{ConflictChoice, resolve_conflict_edit, scan_conflicts};

        let cases = [
            (
                "LF multibyte Current",
                "先頭\n<<<<<<< HEAD\n現在1\n現在2\n=======\n取込🎉\n>>>>>>> feat\n末尾\n",
                ConflictChoice::Current,
                "先頭\n現在1\n現在2\n末尾\n",
                1usize,
                -4isize,
            ),
            (
                "LF multibyte Incoming",
                "先頭\n<<<<<<< HEAD\n現在1\n現在2\n=======\n取込🎉\n>>>>>>> feat\n末尾\n",
                ConflictChoice::Incoming,
                "先頭\n取込🎉\n末尾\n",
                1usize,
                -5isize,
            ),
            (
                "LF multibyte Both",
                "先頭\n<<<<<<< HEAD\n現在1\n現在2\n=======\n取込🎉\n>>>>>>> feat\n末尾\n",
                ConflictChoice::Both,
                "先頭\n現在1\n現在2\n取込🎉\n末尾\n",
                1usize,
                -3isize,
            ),
            (
                "CRLF diff3 Both",
                "top\r\n<<<<<<< HEAD\r\nc1\r\n||||||| base\r\norig\r\n=======\r\ni1\r\n>>>>>>> feat\r\nbot\r\n",
                ConflictChoice::Both,
                "top\r\nc1\r\ni1\r\nbot\r\n",
                1usize,
                -5isize,
            ),
        ];

        for (label, orig, choice, expected, start_line, want_delta) in cases {
            let mut e = EditorState::from_buffer(Buffer::from_text(orig, Eol::Lf));
            let blocks = scan_conflicts(&e.buffer);
            assert_eq!(blocks.len(), 1, "{label}");
            let (start_byte, end_byte, replacement) =
                resolve_conflict_edit(&e.buffer, &blocks[0], choice);

            // 事前に選択範囲と preferred_x を持たせておく
            let init_sel = Selection {
                anchor: start_byte + 2,
                head: end_byte.saturating_sub(2),
            };
            e.sel = init_sel;
            e.preferred_x = Some(48.0);

            let out = e
                .apply_replace_range(start_byte, end_byte, &replacement, t0())
                .expect("editable");
            assert!(out.text_changed, "{label}");
            assert!(out.cursor_moved, "{label}");
            assert_eq!(out.lines_delta, want_delta, "{label}");
            assert!(out.changed.is_some(), "{label}");
            assert_eq!(e.buffer.text_range(0..e.buffer.len()), expected, "{label}");
            assert_eq!(e.sel, Selection::caret(start_byte), "{label}");
            assert!(e.sel.is_empty(), "{label}");
            assert_eq!(e.cursor_line_col(), (start_line, 0), "{label}");
            assert_eq!(e.preferred_x, None, "{label}");
            assert_eq!(e.undo_len(), 1, "{label}");
            assert_eq!(e.redo_len(), 0, "{label}");

            // Undo 1 回で元のテキスト・選択へ完全復元
            run(&mut e, EditCmd::Undo, t0());
            assert_eq!(e.buffer.text_range(0..e.buffer.len()), orig, "{label}");
            assert_eq!(e.sel, init_sel, "{label}");
            assert_eq!(e.undo_len(), 0, "{label}");
            assert_eq!(e.redo_len(), 1, "{label}");

            // Redo 1 回で解決後テキストを再適用
            run(&mut e, EditCmd::Redo, t0());
            assert_eq!(e.buffer.text_range(0..e.buffer.len()), expected, "{label}");
            assert_eq!(e.undo_len(), 1, "{label}");
            assert_eq!(e.redo_len(), 0, "{label}");
        }
    }

    #[test]
    fn apply_replace_range_read_only_eof_noop_and_no_merge() {
        use crate::git::{ConflictChoice, resolve_conflict_edit, scan_conflicts};

        // 読み取り専用では拒否し状態を変えない
        let mut ro = st("ab|cd");
        ro.read_only = true;
        assert_eq!(
            ro.apply_replace_range(0, 2, "XY", t0()),
            Err(EditRejected::ReadOnly)
        );
        assert_eq!(show(&ro), "ab|cd");
        assert_eq!(ro.undo_len(), 0);

        // 空範囲＋空文字・逆順範囲は何もせず Undo も積まない
        let mut noop = st("ab|cd");
        let out_empty = noop.apply_replace_range(2, 2, "", t0()).unwrap();
        assert!(!out_empty.text_changed);
        assert!(!out_empty.cursor_moved);
        assert_eq!(out_empty.changed, None);
        assert_eq!(noop.undo_len(), 0);
        let out_rev = noop.apply_replace_range(3, 1, "x", t0()).unwrap();
        assert!(!out_rev.text_changed);
        assert_eq!(noop.undo_len(), 0);

        // ファイル末尾（改行なし）の空採用でもカーソルをバッファ長へ安全クランプ
        let orig_eof = "top\n<<<<<<< HEAD\n=======\ninc\n>>>>>>> feat";
        let mut eof = EditorState::from_buffer(Buffer::from_text(orig_eof, Eol::Lf));
        let blocks = scan_conflicts(&eof.buffer);
        let (s, e, rep) = resolve_conflict_edit(&eof.buffer, &blocks[0], ConflictChoice::Current);
        let out = eof.apply_replace_range(s, e, &rep, t0()).unwrap();
        assert!(out.text_changed);
        assert_eq!(eof.buffer.text_range(0..eof.buffer.len()), "top");
        assert_eq!(eof.sel, Selection::caret(eof.buffer.len()));
        run(&mut eof, EditCmd::Undo, t0());
        assert_eq!(eof.buffer.text_range(0..eof.buffer.len()), orig_eof);

        // 前後の文字入力とは Undo 結合しない
        let mut m = st("|abc");
        let base = t0();
        run(&mut m, ins("1"), base);
        m.apply_replace_range(1, 2, "Z", ms(base, 10)).unwrap();
        run(&mut m, ins("2"), ms(base, 20));
        assert_eq!(m.undo_len(), 3);
    }
}
