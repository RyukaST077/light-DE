//! grid：画面（表示中の行のセル配列）・スクロールバック（圧縮表現）・選択（M-018、data-model §2.2〜§2.3）。
//!
//! - 画面は `rows` 行の [`Line`]（セルは 8 バイト）。出力は直接セルに書く。
//! - 画面から押し出された行は圧縮表現（UTF-8 のテキスト＋属性の切り替え。[`crate::scrollback`]）にして最大 [`SCROLLBACK_MAX`] 行の輪へ。
//! - 行には作られた順の通し番号（`id`、R-11）を振る。描画のキャッシュのキー・選択の端点に使う。
//!   番号は「スクロールバックの古い順 → 画面の上から下」で常に単調増加する。
//! - 座標はすべて 0 始まり。範囲外は端に丸める（失敗しない）。

use std::collections::VecDeque;
use std::ops::Range;

use crate::attr::{ATTRS_MAX, Attr, AttrTable, PackedAttr};
use crate::scrollback::{PackedRef, Scrollback};

/// スクロールバックの最大の行数（BRL-008）。
pub const SCROLLBACK_MAX: usize = 10_000;
/// 1 行の属性の切り替えの最大数（超えた分は最後の属性のまま：A-010）。
pub const RUNS_MAX: usize = 32;
pub const COLS_MIN: u16 = 20;
pub const COLS_MAX: u16 = 1_000;
pub const ROWS_MIN: u16 = 2;
pub const ROWS_MAX: u16 = 500;

/// 全角文字の左半分（文字を持つ）。
pub const WIDE_HEAD: u8 = 1;
/// 全角文字の右半分（文字は空白、テキストには出さない）。
pub const WIDE_TAIL: u8 = 2;
/// 全角文字が行末の 1 セルに収まらず、空白を置いて次の行へ折り返したときの、その空白（行の最終桁だけ）。
/// 折り返した行のテキストには出さない（コピーで余計な空白が入らない）。
pub const WRAP_PAD: u8 = 4;

/// 1 つのセルに付ける結合文字の最大バイト数（際限のない結合文字の列でメモリを使わない）。
const COMBINING_MAX_BYTES: usize = 32;

/// セル（8 バイト）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    /// 属性の表（[`AttrTable`]）の番号。
    pub attr: u16,
    /// [`WIDE_HEAD`]・[`WIDE_TAIL`]・[`WRAP_PAD`]。
    pub flags: u8,
}

impl Cell {
    const fn blank(attr: u16) -> Cell {
        Cell {
            ch: ' ',
            attr,
            flags: 0,
        }
    }
}

/// 画面の 1 行。
#[derive(Clone, Debug)]
pub struct Line {
    /// 通し番号（R-11）。
    pub id: u64,
    /// 長さ＝cols。
    pub cells: Vec<Cell>,
    /// 結合文字（基底のセルの桁 → 文字列）。ほとんど空。
    pub combining: Vec<(u16, Box<str>)>,
    /// 次の行へ自動で折り返した。
    pub wrapped: bool,
}

/// 描画用の 1 行（表示のときだけ展開する）。
///
/// 位置の単位はすべて「`text` の文字（`chars()`）の添字」。桁は `cells` の累積で求める：
/// 文字 i の桁 ＝ `cells[0..i]` の合計（`cells[i] == 0` の結合文字は直前の文字と同じ桁）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowView {
    pub id: u64,
    /// 行末の空白（目に見えない属性のもの）を除いた文字列。全角の右半分は含まない。
    pub text: String,
    /// `text` の文字ごとのセル数（0＝結合文字、1、2＝全角）。`text.chars().count()` と同じ長さ。
    pub cells: Vec<u8>,
    /// （属性の開始の文字の添字, 属性）。次の要素の添字の手前まで有効。`text` が空なら空、そうでなければ先頭は添字 0。
    /// 添字は文字の位置であってセルの位置ではない。
    pub attrs: Vec<(u16, Attr)>,
    /// 次の行へ自動で折り返した（コピーで行をつなぐ）。
    pub wrapped: bool,
}

impl RowView {
    /// 桁 `col` を含む文字の添字（`text` の長さ以降の桁は `None`）。全角の右半分の桁はその文字。
    pub fn char_at_col(&self, col: usize) -> Option<usize> {
        let mut c = 0usize;
        let mut hit = None;
        for (i, &w) in self.cells.iter().enumerate() {
            if w == 0 {
                continue;
            }
            if col < c + usize::from(w) {
                hit = Some(i);
                break;
            }
            c += usize::from(w);
        }
        hit
    }

    /// 行のセル数の合計（文字の幅の和）。
    pub fn width_cells(&self) -> usize {
        self.cells.iter().map(|&w| usize::from(w)).sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: u16,
    /// 0..cols。行末に書いた直後は最終桁のまま `pending_wrap` が立つ。
    pub col: u16,
    pub visible: bool,
    /// 次の印字文字で折り返す。
    pub pending_wrap: bool,
}

/// 変化のあった表示行の範囲。`all` なら全体。そうでなければ `min..max`（`max` は含まない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRows {
    pub all: bool,
    pub min: u16,
    pub max: u16,
}

impl DirtyRows {
    pub const EMPTY: DirtyRows = DirtyRows {
        all: false,
        min: u16::MAX,
        max: 0,
    };

    pub fn is_empty(&self) -> bool {
        !self.all && self.min >= self.max
    }

    /// 画面の行数 `rows` に対する行の範囲（`all` なら `0..rows`）。
    pub fn range(&self, rows: u16) -> Range<u16> {
        if self.all {
            0..rows
        } else if self.is_empty() {
            0..0
        } else {
            self.min.min(rows)..self.max.min(rows)
        }
    }

    fn mark(&mut self, row: u16) {
        if row < self.min {
            self.min = row;
        }
        if row + 1 > self.max {
            self.max = row + 1;
        }
    }
}

/// グリッド上の位置：行の通し番号＋桁（セルの桁）。順序は（行の番号, 桁）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GridPos {
    pub line_id: u64,
    pub col: u16,
}

/// 選択（行をまたぐ連続選択）。端点のセルを含む（`anchor` と `head` はどちらが先でもよい）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: GridPos,
    pub head: GridPos,
}

#[derive(Clone, Copy, Debug)]
struct Saved {
    row: u16,
    col: u16,
    pending_wrap: bool,
    attr: Attr,
}

/// 行の展開の作業領域（スクロールのたびに確保しないよう使い回す）。
#[derive(Default)]
struct Scratch {
    text: String,
    cells: Vec<u8>,
    /// （文字の添字, 属性の番号）
    runs: Vec<(u16, u16)>,
    /// 全部 1 でない（全角・結合がある）。
    irregular: bool,
}

enum Loc {
    Scroll(usize),
    Screen(usize),
}

pub struct Grid {
    /// 桁数（20..=1000）。書き換えない（変更は [`Grid::resize`]）。
    pub cols: u16,
    /// 行数（2..=500）。書き換えない（変更は [`Grid::resize`]）。
    pub rows: u16,
    lines: VecDeque<Line>,
    scrollback: Scrollback,
    attrs: AttrTable,
    cursor: Cursor,
    saved: Option<Saved>,
    cur_attr: Attr,
    /// `cur_attr` の番号。
    attr_id: u16,
    /// 消去・挿入で埋めるセルの属性の番号（現在の背景色だけを持つ）。
    blank_id: u16,
    next_id: u64,
    dirty: DirtyRows,
    view_offset: usize,
    selection: Option<Selection>,
    scratch: Scratch,
}

fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (
        cols.clamp(COLS_MIN, COLS_MAX),
        rows.clamp(ROWS_MIN, ROWS_MAX),
    )
}

impl Line {
    fn new(id: u64, cols: u16, attr: u16) -> Line {
        Line {
            id,
            cells: vec![Cell::blank(attr); usize::from(cols)],
            combining: Vec::new(),
            wrapped: false,
        }
    }

    fn reset(&mut self, id: u64, attr: u16) {
        self.id = id;
        self.cells.fill(Cell::blank(attr));
        self.combining.clear();
        self.wrapped = false;
    }

    fn remove_combining(&mut self, col: usize) {
        if !self.combining.is_empty() {
            self.combining.retain(|e| usize::from(e.0) != col);
        }
    }

    /// 全角の半分が孤立しないようにする（全角の左右の片方だけが残ったら空白にする）。
    fn sanitize_wide(&mut self) {
        let n = self.cells.len();
        for i in 0..n {
            let f = self.cells[i].flags;
            if f == 0 {
                continue;
            }
            if f & WIDE_HEAD != 0 && !(i + 1 < n && self.cells[i + 1].flags & WIDE_TAIL != 0) {
                self.cells[i].flags = 0;
                self.cells[i].ch = ' ';
                self.remove_combining(i);
            } else if f & WIDE_TAIL != 0 && !(i > 0 && self.cells[i - 1].flags & WIDE_HEAD != 0) {
                self.cells[i].flags = 0;
                self.cells[i].ch = ' ';
            } else if f & WRAP_PAD != 0 && i + 1 != n {
                self.cells[i].flags = 0;
            }
        }
    }

    /// 桁 `col` のセルを上書きするとき、全角の相方を空白にする（GR04）。
    fn break_wide_at(&mut self, col: usize) {
        let f = self.cells[col].flags;
        if f & WIDE_TAIL != 0 && col > 0 {
            let c = &mut self.cells[col - 1];
            c.ch = ' ';
            c.flags = 0;
            self.remove_combining(col - 1);
        } else if f & WIDE_HEAD != 0 && col + 1 < self.cells.len() {
            let c = &mut self.cells[col + 1];
            c.ch = ' ';
            c.flags = 0;
        }
    }
}

/// 目に見えない空白（行末で捨ててよい）か。
fn is_trim_blank(c: &Cell, attrs: &AttrTable) -> bool {
    c.ch == ' ' && c.flags == 0 && (c.attr == 0 || !attrs.get(c.attr).blank_visible())
}

/// 画面の行を、テキスト・セル数・属性の区切りに展開する。
fn expand_line(line: &Line, attrs: &AttrTable, out: &mut Scratch) {
    out.text.clear();
    out.cells.clear();
    out.runs.clear();
    out.irregular = false;
    let cells = &line.cells;
    let mut end = cells.len();
    if line.wrapped {
        // 折り返した行は末尾の空白も内容（次の行へつながる）。全角の折り返しの詰め物だけ除く
        if end > 0 && cells[end - 1].flags & WRAP_PAD != 0 {
            end -= 1;
        }
    } else {
        while end > 0 && is_trim_blank(&cells[end - 1], attrs) {
            end -= 1;
        }
    }
    if !line.combining.is_empty() {
        let m = line
            .combining
            .iter()
            .map(|e| usize::from(e.0) + 1)
            .max()
            .unwrap_or(0);
        end = end.max(m.min(cells.len()));
    }
    let mut cur: i32 = -1;
    let mut idx: u16 = 0;
    for (col, c) in cells[..end].iter().enumerate() {
        if c.flags & WIDE_TAIL != 0 {
            continue;
        }
        if cur != i32::from(c.attr) {
            cur = i32::from(c.attr);
            out.runs.push((idx, c.attr));
        }
        out.text.push(c.ch);
        if c.flags & WIDE_HEAD != 0 {
            out.cells.push(2);
            out.irregular = true;
        } else {
            out.cells.push(1);
        }
        idx = idx.saturating_add(1);
        if !line.combining.is_empty() {
            for (cc, s) in &line.combining {
                if usize::from(*cc) == col {
                    for ch in s.chars() {
                        out.text.push(ch);
                        out.cells.push(0);
                        out.irregular = true;
                        idx = idx.saturating_add(1);
                    }
                }
            }
        }
    }
}

fn row_view_from_scratch(id: u64, wrapped: bool, s: Scratch, attrs: &AttrTable) -> RowView {
    RowView {
        id,
        wrapped,
        attrs: s.runs.iter().map(|&(p, a)| (p, attrs.attr(a))).collect(),
        text: s.text,
        cells: s.cells,
    }
}

fn row_view_from_packed(p: PackedRef<'_>) -> RowView {
    let text = p.text().to_string();
    let n = text.chars().count();
    let packed_cells = p.cells();
    let cells = if packed_cells.is_empty() {
        vec![1; n]
    } else {
        packed_cells.to_vec()
    };
    let mut attrs: Vec<(u16, Attr)> = p.runs().map(|(pos, a)| (pos, a.unpack())).collect();
    if attrs.is_empty() && n > 0 {
        attrs.push((0, Attr::default()));
    }
    RowView {
        id: p.id,
        text,
        cells,
        attrs,
        wrapped: p.wrapped,
    }
}

impl Grid {
    pub fn new(cols: u16, rows: u16) -> Grid {
        let (cols, rows) = clamp_size(cols, rows);
        let lines: VecDeque<Line> = (0..rows)
            .map(|r| Line::new(u64::from(r), cols, 0))
            .collect();
        Grid {
            cols,
            rows,
            lines,
            scrollback: Scrollback::new(SCROLLBACK_MAX),
            attrs: AttrTable::new(),
            cursor: Cursor {
                row: 0,
                col: 0,
                visible: true,
                pending_wrap: false,
            },
            saved: None,
            cur_attr: Attr::default(),
            attr_id: 0,
            blank_id: 0,
            next_id: u64::from(rows),
            dirty: DirtyRows {
                all: true,
                ..DirtyRows::EMPTY
            },
            view_offset: 0,
            selection: None,
            scratch: Scratch::default(),
        }
    }

    // ------------------------------------------------------------------
    // 参照

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    /// 現在の書き込み用の属性（SGR）。
    pub fn attr(&self) -> Attr {
        self.cur_attr
    }

    /// 表示中の画面の（行, 桁）のセル。範囲外は `None`。
    pub fn cell(&self, row: u16, col: u16) -> Option<Cell> {
        self.lines
            .get(usize::from(row))?
            .cells
            .get(usize::from(col))
            .copied()
    }

    /// セルの属性の番号から属性。
    pub fn attr_of(&self, id: u16) -> Attr {
        self.attrs.attr(id)
    }

    /// 表示中の画面の行の通し番号。
    pub fn line_id(&self, row: u16) -> Option<u64> {
        self.lines.get(usize::from(row)).map(|l| l.id)
    }

    pub fn view_offset(&self) -> usize {
        self.view_offset
    }

    /// 0（最新）〜スクロールバックの長さに丸めて設定する。変わったら全体を dirty にする。戻り値は設定後の値。
    pub fn set_view_offset(&mut self, n: usize) -> usize {
        let n = n.min(self.scrollback.len());
        if n != self.view_offset {
            self.view_offset = n;
            self.dirty.all = true;
        }
        n
    }

    /// 前回の取得以降に変化のあった表示行を返して空にする。
    pub fn take_dirty(&mut self) -> DirtyRows {
        std::mem::replace(&mut self.dirty, DirtyRows::EMPTY)
    }

    /// 表示行 `rows` を変化ありに戻す（描けなかった行を次の描き直しへ回す）。
    pub fn mark_dirty_rows(&mut self, rows: Range<u16>) {
        if !rows.is_empty() {
            self.dirty.mark(rows.start);
            self.dirty.mark(rows.end - 1);
        }
    }

    pub fn mark_all_dirty(&mut self) {
        self.dirty.all = true;
    }

    // ------------------------------------------------------------------
    // 属性

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// 属性の番号（満杯なら参照されていない番号を回収、それでも入らなければ 0：GR08）。
    fn intern_attr(&mut self, a: &Attr) -> u16 {
        let p = PackedAttr::pack(a);
        if let Some(id) = self.attrs.intern(p) {
            return id;
        }
        let mut used = vec![false; ATTRS_MAX];
        for l in &self.lines {
            for c in &l.cells {
                used[usize::from(c.attr)] = true;
            }
        }
        used[usize::from(self.attr_id)] = true;
        used[usize::from(self.blank_id)] = true;
        self.attrs.gc(|id| used[usize::from(id)]);
        self.attrs.intern(p).unwrap_or(0)
    }

    /// 以降に書く文字の属性。消去・挿入で埋める空白は、この背景色だけを持つ（GR25）。
    pub fn set_attr(&mut self, a: Attr) {
        if a == self.cur_attr {
            return;
        }
        self.cur_attr = a;
        self.attr_id = self.intern_attr(&a);
        let blank = Attr {
            bg: a.bg,
            ..Attr::default()
        };
        self.blank_id = self.intern_attr(&blank);
    }

    // ------------------------------------------------------------------
    // カーソル

    fn set_cursor(&mut self, row: u16, col: u16) {
        if self.cursor.row != row {
            self.dirty.mark(self.cursor.row);
        }
        self.cursor.row = row;
        self.cursor.col = col;
        self.cursor.pending_wrap = false;
        self.dirty.mark(row);
    }

    /// 絶対位置（0 始まり）へ。範囲外は端に丸める。
    pub fn move_to(&mut self, row: u16, col: u16) {
        self.set_cursor(row.min(self.rows - 1), col.min(self.cols - 1));
    }

    /// 相対移動。端で止まる（スクロールしない）。
    pub fn move_rel(&mut self, drow: i32, dcol: i32) {
        let row = (i32::from(self.cursor.row) + drow).clamp(0, i32::from(self.rows) - 1);
        let col = (i32::from(self.cursor.col) + dcol).clamp(0, i32::from(self.cols) - 1);
        self.set_cursor(row as u16, col as u16);
    }

    pub fn carriage_return(&mut self) {
        let row = self.cursor.row;
        self.set_cursor(row, 0);
    }

    pub fn backspace(&mut self) {
        let (row, col) = (self.cursor.row, self.cursor.col);
        self.set_cursor(row, col.saturating_sub(1));
    }

    /// 次の 8 の倍数の桁へ（最終桁で止まる）。
    pub fn tab(&mut self) {
        let col = self.cursor.col;
        let next = ((col / 8 + 1) * 8).min(self.cols - 1);
        if next != col {
            let row = self.cursor.row;
            self.set_cursor(row, next);
        }
    }

    /// 改行（LF／index）：最下行ならスクロール。桁は変えない。
    pub fn newline(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row + 1 >= self.rows {
            self.scroll_up();
        } else {
            let row = self.cursor.row;
            self.set_cursor(row + 1, self.cursor.col);
        }
    }

    /// 逆改行（ESC M）：最上行なら画面を 1 行下げる。
    pub fn reverse_index(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row == 0 {
            self.insert_lines_at(0, 1);
        } else {
            let (row, col) = (self.cursor.row, self.cursor.col);
            self.set_cursor(row - 1, col);
        }
    }

    pub fn set_cursor_visible(&mut self, visible: bool) {
        if self.cursor.visible != visible {
            self.cursor.visible = visible;
            self.dirty.mark(self.cursor.row);
        }
    }

    pub fn save_cursor(&mut self) {
        self.saved = Some(Saved {
            row: self.cursor.row,
            col: self.cursor.col,
            pending_wrap: self.cursor.pending_wrap,
            attr: self.cur_attr,
        });
    }

    /// 保存が無ければ左上・既定の属性へ（xterm と同じ）。
    pub fn restore_cursor(&mut self) {
        match self.saved {
            Some(s) => {
                self.set_attr(s.attr);
                self.set_cursor(s.row.min(self.rows - 1), s.col.min(self.cols - 1));
                self.cursor.pending_wrap = s.pending_wrap && self.cursor.col == self.cols - 1;
            }
            None => {
                self.set_attr(Attr::default());
                self.set_cursor(0, 0);
            }
        }
    }

    // ------------------------------------------------------------------
    // 文字の書き込み

    fn wrap(&mut self) {
        let row = usize::from(self.cursor.row);
        self.lines[row].wrapped = true;
        self.cursor.col = 0;
        self.newline();
    }

    /// 1 文字を書く。`width` は [`crate::width::cells`] の値：0＝直前のセルに結合、1、2＝全角。
    /// 行末で折り返す（次の印字文字のときに：`pending_wrap`）。
    pub fn put_char(&mut self, c: char, width: u8) {
        if width == 0 {
            self.put_combining(c);
            return;
        }
        let wide = width >= 2;
        if self.cursor.pending_wrap {
            self.wrap();
        }
        let cols = usize::from(self.cols);
        if wide && usize::from(self.cursor.col) + 1 >= cols {
            // 行末の 1 セルに全角は入らない：空白を置いて次の行へ（GR02）
            let row = usize::from(self.cursor.row);
            let col = usize::from(self.cursor.col);
            let attr = self.attr_id;
            let line = &mut self.lines[row];
            line.break_wide_at(col);
            line.remove_combining(col);
            line.cells[col] = Cell {
                ch: ' ',
                attr,
                flags: WRAP_PAD,
            };
            self.dirty.mark(self.cursor.row);
            self.wrap();
        }
        let row = usize::from(self.cursor.row);
        let col = usize::from(self.cursor.col);
        let attr = self.attr_id;
        let line = &mut self.lines[row];
        if line.cells[col].flags != 0
            || (wide && line.cells[col + 1].flags != 0)
            || !line.combining.is_empty()
        {
            line.break_wide_at(col);
            line.remove_combining(col);
            if wide {
                line.break_wide_at(col + 1);
                line.remove_combining(col + 1);
            }
        }
        if wide {
            line.cells[col] = Cell {
                ch: c,
                attr,
                flags: WIDE_HEAD,
            };
            line.cells[col + 1] = Cell {
                ch: ' ',
                attr,
                flags: WIDE_TAIL,
            };
        } else {
            line.cells[col] = Cell {
                ch: c,
                attr,
                flags: 0,
            };
        }
        self.dirty.mark(self.cursor.row);
        let next = col + if wide { 2 } else { 1 };
        if next >= cols {
            self.cursor.col = self.cols - 1;
            self.cursor.pending_wrap = true;
        } else {
            self.cursor.col = next as u16;
        }
    }

    /// 結合文字：直前に書いたセルの結合文字の表に足す（GR03）。直前のセルが無ければ捨てる。
    fn put_combining(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        let mut col = if self.cursor.pending_wrap {
            usize::from(self.cursor.col)
        } else if self.cursor.col > 0 {
            usize::from(self.cursor.col) - 1
        } else {
            return;
        };
        let row = usize::from(self.cursor.row);
        let line = &mut self.lines[row];
        if line.cells[col].flags & WIDE_TAIL != 0 && col > 0 {
            col -= 1;
        }
        if let Some(e) = line.combining.iter_mut().find(|e| usize::from(e.0) == col) {
            if e.1.len() + c.len_utf8() <= COMBINING_MAX_BYTES {
                let mut s = String::with_capacity(e.1.len() + c.len_utf8());
                s.push_str(&e.1);
                s.push(c);
                e.1 = s.into_boxed_str();
            }
        } else {
            line.combining
                .push((col as u16, c.to_string().into_boxed_str()));
        }
        self.dirty.mark(self.cursor.row);
    }

    // ------------------------------------------------------------------
    // 消去・挿入・削除

    /// 行 `row` の桁 `a..b` を現在の背景色の空白にする。全角の半分が残らないようにする。
    fn erase_cells(&mut self, row: usize, a: usize, b: usize) {
        let blank = Cell::blank(self.blank_id);
        let line = &mut self.lines[row];
        let n = line.cells.len();
        let (a, b) = (a.min(n), b.min(n));
        if a >= b {
            return;
        }
        if line.cells[a].flags & WIDE_TAIL != 0 && a > 0 {
            line.cells[a - 1].ch = ' ';
            line.cells[a - 1].flags = 0;
            line.remove_combining(a - 1);
        }
        if line.cells[b - 1].flags & WIDE_HEAD != 0 && b < n {
            line.cells[b].ch = ' ';
            line.cells[b].flags = 0;
        }
        line.cells[a..b].fill(blank);
        if !line.combining.is_empty() {
            line.combining
                .retain(|e| !(a..b).contains(&usize::from(e.0)));
        }
        self.dirty.mark(row as u16);
    }

    fn blank_line(&mut self, row: usize) {
        let blank = self.blank_id;
        let line = &mut self.lines[row];
        line.cells.fill(Cell::blank(blank));
        line.combining.clear();
        line.wrapped = false;
        self.dirty.mark(row as u16);
    }

    /// 画面の消去（ED）：0＝カーソルから末尾、1＝先頭からカーソルまで、2＝全体、3＝スクロールバック。
    /// 他の値は何もしない。
    pub fn erase_display(&mut self, mode: u16) {
        let (row, col) = (usize::from(self.cursor.row), usize::from(self.cursor.col));
        let rows = usize::from(self.rows);
        let cols = usize::from(self.cols);
        match mode {
            0 => {
                self.erase_cells(row, col, cols);
                self.lines[row].wrapped = false;
                for r in row + 1..rows {
                    self.blank_line(r);
                }
            }
            1 => {
                for r in 0..row {
                    self.blank_line(r);
                }
                self.erase_cells(row, 0, col + 1);
            }
            2 => {
                for r in 0..rows {
                    self.blank_line(r);
                }
            }
            3 => self.clear_scrollback(),
            _ => {}
        }
    }

    /// 行の消去（EL）：0＝カーソルから行末、1＝行頭からカーソルまで、2＝行全体。
    pub fn erase_line(&mut self, mode: u16) {
        let (row, col) = (usize::from(self.cursor.row), usize::from(self.cursor.col));
        let cols = usize::from(self.cols);
        match mode {
            0 => {
                self.erase_cells(row, col, cols);
                self.lines[row].wrapped = false;
            }
            1 => self.erase_cells(row, 0, col + 1),
            2 => self.blank_line(row),
            _ => {}
        }
    }

    /// 文字の挿入（ICH）：カーソルから右へずらし、行末からはみ出た分は捨てる。
    pub fn insert_chars(&mut self, n: u16) {
        let (row, col) = (usize::from(self.cursor.row), usize::from(self.cursor.col));
        let blank = Cell::blank(self.blank_id);
        let line = &mut self.lines[row];
        let cols = line.cells.len();
        let n = usize::from(n).min(cols - col);
        if n == 0 {
            return;
        }
        line.cells[col..].rotate_right(n);
        line.cells[col..col + n].fill(blank);
        for e in &mut line.combining {
            if usize::from(e.0) >= col {
                e.0 = e.0.saturating_add(n as u16);
            }
        }
        line.combining.retain(|e| usize::from(e.0) < cols);
        line.sanitize_wide();
        self.cursor.pending_wrap = false;
        self.dirty.mark(self.cursor.row);
    }

    /// 文字の削除（DCH）：カーソルから右を左へ詰め、右端は現在の背景色の空白。
    pub fn delete_chars(&mut self, n: u16) {
        let (row, col) = (usize::from(self.cursor.row), usize::from(self.cursor.col));
        let blank = Cell::blank(self.blank_id);
        let line = &mut self.lines[row];
        let cols = line.cells.len();
        let n = usize::from(n).min(cols - col);
        if n == 0 {
            return;
        }
        line.cells[col..].rotate_left(n);
        line.cells[cols - n..].fill(blank);
        line.combining
            .retain(|e| !(col..col + n).contains(&usize::from(e.0)));
        for e in &mut line.combining {
            if usize::from(e.0) >= col + n {
                e.0 -= n as u16;
            }
        }
        line.sanitize_wide();
        self.cursor.pending_wrap = false;
        self.dirty.mark(self.cursor.row);
    }

    /// 文字の消去（ECH）：カーソルから n 文字を空白にする（カーソルは動かない）。
    pub fn erase_chars(&mut self, n: u16) {
        let (row, col) = (usize::from(self.cursor.row), usize::from(self.cursor.col));
        self.erase_cells(row, col, col + usize::from(n.max(1)));
    }

    /// 行の挿入（IL）：カーソルの行に n 行の空行を入れ、下の行を押し下げる（はみ出た分は捨てる）。桁は 0 に戻る。
    pub fn insert_lines(&mut self, n: u16) {
        let row = self.cursor.row;
        self.insert_lines_at(row, n);
        self.set_cursor(row, 0);
    }

    /// 行の削除（DL）：カーソルの行から n 行を消し、下の行を引き上げる（下に空行）。桁は 0 に戻る。
    pub fn delete_lines(&mut self, n: u16) {
        let row = usize::from(self.cursor.row);
        let n = usize::from(n).min(usize::from(self.rows) - row);
        for _ in 0..n {
            let mut l = self.lines.remove(row).expect("row in range");
            let id = self.alloc_id();
            l.reset(id, self.blank_id);
            self.lines.push_back(l);
        }
        for r in row..usize::from(self.rows) {
            self.dirty.mark(r as u16);
        }
        self.validate_selection();
        let r = self.cursor.row;
        self.set_cursor(r, 0);
    }

    /// `row` に n 行の空行を入れて下を押し下げる。動いた行には新しい番号を振り直す（番号の単調増加を保つ）ので、選択は解除する。
    fn insert_lines_at(&mut self, row: u16, n: u16) {
        let row = usize::from(row);
        let n = usize::from(n).min(usize::from(self.rows) - row);
        if n == 0 {
            return;
        }
        for _ in 0..n {
            let mut l = self.lines.pop_back().expect("rows >= 2");
            l.reset(0, self.blank_id);
            self.lines.insert(row, l);
        }
        for r in row..usize::from(self.rows) {
            let id = self.alloc_id();
            self.lines[r].id = id;
            self.dirty.mark(r as u16);
        }
        self.selection = None;
    }

    // ------------------------------------------------------------------
    // スクロール・スクロールバック

    /// 画面の最上行を圧縮してスクロールバックへ入れ、その行（再利用する入れ物）を返す。
    fn retire_front_line(&mut self) -> Line {
        let line = self.lines.pop_front().expect("rows >= 2");
        expand_line(&line, &self.attrs, &mut self.scratch);
        let s = &self.scratch;
        // 全体が既定の属性の 1 区間なら runs を持たない
        let runs: Vec<(u16, PackedAttr)> = if s.runs.len() == 1 && s.runs[0].1 == 0 {
            Vec::new()
        } else {
            s.runs
                .iter()
                .take(RUNS_MAX)
                .map(|&(p, a)| (p, self.attrs.get(a)))
                .collect()
        };
        let cells = if s.irregular {
            Some(s.cells.as_slice())
        } else {
            None
        };
        let dropped = self
            .scrollback
            .push(line.id, line.wrapped, &s.text, &runs, cells);
        if dropped
            && let (Some(sel), Some(first)) = (self.selection, self.scrollback.front_id())
            && (sel.anchor.line_id < first || sel.head.line_id < first)
        {
            // 捨てた行にかかる選択は解除（番号は単調増加なので O(1) で判定できる）
            self.selection = None;
        }
        line
    }

    /// 画面を 1 行上へ：最上行をスクロールバックへ押し出し、最下行に空行を足す。全体を dirty にする。
    /// `view_offset > 0`（遡って見ている）なら 1 増やして、見ている行を動かさない（GR09）。
    pub fn scroll_up(&mut self) {
        let mut line = self.retire_front_line();
        let id = self.alloc_id();
        line.reset(id, self.blank_id);
        self.lines.push_back(line);
        self.dirty.all = true;
        if self.view_offset > 0 {
            self.view_offset = (self.view_offset + 1).min(self.scrollback.len());
        }
    }

    fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.view_offset = 0;
        self.dirty.all = true;
        self.validate_selection();
    }

    /// 画面の大きさを変える（リフローしない：M-018 §4.4）。桁が減った行は切り詰め、増えた行は空白で埋める。
    /// 行が減ったら、カーソル行が残るように上の行をスクロールバックへ押し出す。増えたら下に空行を足す。
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = clamp_size(cols, rows);
        if cols == self.cols && rows == self.rows {
            return;
        }
        if cols != self.cols {
            let n = usize::from(cols);
            for l in &mut self.lines {
                l.cells.resize(n, Cell::blank(0));
                if !l.combining.is_empty() {
                    l.combining.retain(|e| usize::from(e.0) < n);
                }
                l.sanitize_wide();
            }
            self.cols = cols;
            if self.cursor.col >= cols {
                self.cursor.col = cols - 1;
                self.cursor.pending_wrap = false;
            }
        }
        if rows < self.rows {
            let shrink = usize::from(self.rows - rows);
            let top = shrink.min(usize::from(self.cursor.row));
            for _ in 0..top {
                self.retire_front_line();
            }
            self.cursor.row -= top as u16;
            for _ in 0..shrink - top {
                self.lines.pop_back();
            }
        } else {
            while self.lines.len() < usize::from(rows) {
                let id = self.alloc_id();
                self.lines.push_back(Line::new(id, cols, 0));
            }
        }
        self.rows = rows;
        self.cursor.row = self.cursor.row.min(rows - 1);
        if let Some(s) = &mut self.saved {
            s.row = s.row.min(rows - 1);
            s.col = s.col.min(cols - 1);
        }
        self.view_offset = self.view_offset.min(self.scrollback.len());
        self.validate_selection();
        self.dirty.all = true;
    }

    /// 閉じる・開き直すときの破棄：画面・スクロールバック・選択・属性を空にする。行の番号は続きから振る（GR19）。
    pub fn clear(&mut self) {
        self.scrollback.clear();
        self.attrs = AttrTable::new();
        self.cur_attr = Attr::default();
        self.attr_id = 0;
        self.blank_id = 0;
        self.saved = None;
        self.selection = None;
        self.view_offset = 0;
        self.cursor = Cursor {
            row: 0,
            col: 0,
            visible: true,
            pending_wrap: false,
        };
        for r in 0..usize::from(self.rows) {
            let id = self.alloc_id();
            self.lines[r].reset(id, 0);
        }
        self.dirty.all = true;
    }

    /// ESC c（RIS）：画面を空にして左上へ、属性・カーソルの表示・保存位置を初期化する。スクロールバックは残す。
    pub fn reset(&mut self) {
        self.attrs = AttrTable::new();
        self.cur_attr = Attr::default();
        self.attr_id = 0;
        self.blank_id = 0;
        self.saved = None;
        for r in 0..usize::from(self.rows) {
            self.blank_line(r);
        }
        self.cursor = Cursor {
            row: 0,
            col: 0,
            visible: true,
            pending_wrap: false,
        };
        self.dirty.all = true;
    }

    // ------------------------------------------------------------------
    // 表示

    /// 表示する `rows` 行。`view_offset`＝0 が最新、n＝n 行さかのぼる（スクロールバックの長さに丸める：GR23）。
    /// スクロールバックの行はここで展開する。
    pub fn visible_rows(&self, view_offset: usize) -> Vec<RowView> {
        let sb = self.scrollback.len();
        let start = sb - view_offset.min(sb);
        (start..start + usize::from(self.rows))
            .map(|i| self.row_view_at(i))
            .collect()
    }

    /// スクロールバックと画面をつないだ通し位置（0＝スクロールバックの最古）の行。
    fn row_view_at(&self, i: usize) -> RowView {
        let sb = self.scrollback.len();
        if i < sb {
            row_view_from_packed(self.scrollback.get(i).expect("i < len"))
        } else {
            let line = &self.lines[i - sb];
            let mut s = Scratch::default();
            expand_line(line, &self.attrs, &mut s);
            row_view_from_scratch(line.id, line.wrapped, s, &self.attrs)
        }
    }

    // ------------------------------------------------------------------
    // 選択

    pub fn selection(&self) -> Option<Selection> {
        self.selection
    }

    pub fn set_selection(&mut self, sel: Selection) {
        self.selection = Some(sel);
        self.dirty.all = true;
    }

    pub fn clear_selection(&mut self) {
        if self.selection.take().is_some() {
            self.dirty.all = true;
        }
    }

    /// 行の番号から位置を探す（番号は単調増加なので二分探索）。
    fn locate(&self, id: u64) -> Option<Loc> {
        if let Some(i) = self.scrollback.index_of(id) {
            return Some(Loc::Scroll(i));
        }
        self.lines
            .binary_search_by_key(&id, |l| l.id)
            .ok()
            .map(Loc::Screen)
    }

    fn global_index(&self, id: u64) -> Option<usize> {
        self.locate(id).map(|l| match l {
            Loc::Scroll(i) => i,
            Loc::Screen(i) => self.scrollback.len() + i,
        })
    }

    /// 端点の行が無くなっていたら選択を解除する。
    fn validate_selection(&mut self) {
        if let Some(sel) = self.selection
            && (self.locate(sel.anchor.line_id).is_none()
                || self.locate(sel.head.line_id).is_none())
        {
            self.selection = None;
        }
    }

    /// 選択範囲の文字列（M-018 §4.7）。端点のセルを含む。行末の空白を除き、行の区切りは LF、
    /// `wrapped` の行は改行を入れずにつなぐ（その行の末尾の空白は残す）。選択が無ければ空。
    pub fn selection_text(&self) -> String {
        let Some(sel) = self.selection else {
            return String::new();
        };
        let (s, e) = if sel.anchor <= sel.head {
            (sel.anchor, sel.head)
        } else {
            (sel.head, sel.anchor)
        };
        let (Some(first), Some(last)) =
            (self.global_index(s.line_id), self.global_index(e.line_id))
        else {
            return String::new();
        };
        let mut out = String::new();
        for i in first..=last {
            let rv = self.row_view_at(i);
            let c0 = if i == first { usize::from(s.col) } else { 0 };
            let c1 = if i == last {
                usize::from(e.col)
            } else {
                usize::MAX
            };
            let start = out.len();
            slice_cols(&rv, c0, c1, &mut out);
            if !rv.wrapped {
                let kept = out[start..].trim_end_matches(' ').len();
                out.truncate(start + kept);
                if i != last {
                    out.push('\n');
                }
            }
        }
        out
    }

    /// ダブルクリックの単語選択（M-018 §4.8）。区切りは空白・`()[]{}<>"'`・制御文字。`\ / . : - _` は単語の一部。
    /// 区切りの上なら、その文字だけ。行が無い・桁が文字の外ならそのまま `(pos, pos)`。同じ行の中だけ。
    pub fn word_at(&self, pos: GridPos) -> (GridPos, GridPos) {
        let Some(i) = self.global_index(pos.line_id) else {
            return (pos, pos);
        };
        let rv = self.row_view_at(i);
        let Some(hit) = rv.char_at_col(usize::from(pos.col)) else {
            return (pos, pos);
        };
        let chars: Vec<char> = rv.text.chars().collect();
        // 文字ごとの（開始桁, 終了桁）。結合文字は基底と同じ
        let mut spans: Vec<(usize, usize)> = Vec::with_capacity(chars.len());
        let mut col = 0usize;
        for &w in &rv.cells {
            if w == 0 {
                let last = spans.last().copied().unwrap_or((0, 0));
                spans.push(last);
            } else {
                spans.push((col, col + usize::from(w) - 1));
                col += usize::from(w);
            }
        }
        let is_word = |c: char| !(c.is_whitespace() || c.is_control() || "()[]{}<>\"'".contains(c));
        let (mut lo, mut hi) = (hit, hit);
        if is_word(chars[hit]) {
            while lo > 0 && is_word(chars[lo - 1]) {
                lo -= 1;
            }
            while hi + 1 < chars.len() && is_word(chars[hi + 1]) {
                hi += 1;
            }
        }
        let mk = |col: usize| GridPos {
            line_id: pos.line_id,
            col: col as u16,
        };
        (mk(spans[lo].0), mk(spans[hi].1))
    }

    // ------------------------------------------------------------------
    // メモリ

    /// 使用量の見積もり（バイト）：画面のセル・スクロールバック（ブロックごとの管理領域 16 バイトを含む）・属性の表。
    pub fn approx_bytes(&self) -> usize {
        let mut n = std::mem::size_of::<Grid>() + self.attrs.approx_bytes();
        for l in &self.lines {
            n += std::mem::size_of::<Line>() + l.cells.capacity() * std::mem::size_of::<Cell>();
            n += l.combining.capacity() * std::mem::size_of::<(u16, Box<str>)>();
            n += l.combining.iter().map(|e| e.1.len()).sum::<usize>();
        }
        n += self.scrollback.approx_bytes();
        n
    }
}

/// 行の桁 `c0..=c1` にかかる文字を `out` へ（全角は片方の桁だけでも全体を含める。結合文字は基底に付いていく）。
fn slice_cols(rv: &RowView, c0: usize, c1: usize, out: &mut String) {
    let mut col = 0usize;
    let mut included = false;
    for (ch, &w) in rv.text.chars().zip(&rv.cells) {
        if w == 0 {
            if included {
                out.push(ch);
            }
            continue;
        }
        let end = col + usize::from(w); // 文字が占める桁は col..end
        included = end > c0 && col <= c1;
        if included {
            out.push(ch);
        }
        col = end;
    }
}
