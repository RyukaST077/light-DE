//! M-004 buffer：rope によるテキストと、位置・行・書記素・単語の計算。
//!
//! - 位置はすべて UTF-8 のバイトオフセット（data-model §1、research R-03）。
//! - 行区切りは LF のみ（`ropey` は `default-features = false`）。CRLF は「LF の行区切り ＋ 行末の CR」
//!   として保持し、[`Buffer::line_text`]・[`Buffer::line_end`] は CR を除く（SCR-001 §2.3、E17〜E19）。
//! - 書記素の境界は `GraphemeCursor` を rope のチャンクに対して使う（全体を走査しない。NFR-005）。
//! - 単語の境界は対象の 1 行だけを取り出して `split_word_bound_indices` で求める（R-03、A-007）。

use std::borrow::Cow;
use std::ops::Range;

use ropey::{Rope, RopeSlice, iter::Chunks};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};

/// 改行コード（BRL-002）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Eol {
    /// `\n`
    #[default]
    Lf,
    /// `\r\n`
    CrLf,
}

impl Eol {
    /// 改行コードの文字列（`"\n"` または `"\r\n"`）。
    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::CrLf => "\r\n",
        }
    }
}

/// 改行の内訳（ステータスバー用：単位 #3）。`lf` は CR を伴わない LF、`crlf` は CR LF の数。
/// 行数 = `lf + crlf + 1`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EolSummary {
    /// CR を伴わない LF の数
    pub lf: usize,
    /// CR LF の数
    pub crlf: usize,
}

/// 1 回の挿入または削除（M-004 §5、data-model §2）。Undo が保持する。内容全体の複製は持たない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// 変更の位置（バイト）
    pub at: usize,
    /// 取り除かれたテキスト（挿入だけなら空）
    pub removed: String,
    /// 入れられたテキスト（削除だけなら空）
    pub inserted: String,
    /// この編集を適用した後の `Buffer::revision`
    pub revision: u64,
}

/// ある時点の内容（O(1) で作れる。保存の別スレッドへ渡す用：M-004、単位 #3）。
#[derive(Clone, Debug)]
pub struct BufferSnapshot {
    rope: Rope,
    revision: u64,
    bom: bool,
    new_eol: Eol,
    eol: EolSummary,
}

impl BufferSnapshot {
    /// 内容のバイト数。
    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }
    /// 空か。
    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }
    /// 取得時点の `Buffer::revision`。
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// BOM 付きで読み込んだか。
    pub fn bom(&self) -> bool {
        self.bom
    }
    /// 新しく入れる改行コード。
    pub fn new_eol(&self) -> Eol {
        self.new_eol
    }
    /// 改行の内訳。
    pub fn eol_summary(&self) -> EolSummary {
        self.eol
    }
    /// 内容を連続したチャンクで返す（保存時に順に書き出す）。
    pub fn chunks(&self) -> impl Iterator<Item = &str> {
        self.rope.chunks()
    }

    /// 保存するバイト列（M-004 §4.6、BRL-002）。`bom` なら `EF BB BF` を先頭に付け、続けて rope のチャンクを順に連結する。
    /// 改行は rope にある表記のまま（開いたときの内容を変えない）。ワーカー上で呼ぶ。
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.len() + 3);
        if self.bom {
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        for c in self.rope.chunks() {
            out.extend_from_slice(c.as_bytes());
        }
        out
    }
}

/// 複数の編集が触れた範囲（編集後のバイト位置）を 1 つにまとめる（`EditOutcome::changed` 用）。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Span(pub(crate) Option<(usize, usize)>);

impl Span {
    /// `at` から `removed_len` バイトを取り除き `inserted_len` バイトを入れた編集を記録する。
    pub(crate) fn note(&mut self, at: usize, removed_len: usize, inserted_len: usize) {
        let new_hi = at + inserted_len;
        self.0 = Some(match self.0 {
            None => (at, new_hi),
            Some((lo, hi)) => {
                let removed_end = at + removed_len;
                let shifted = if hi >= removed_end {
                    hi + inserted_len - removed_len
                } else {
                    new_hi
                };
                (lo.min(at), shifted.max(new_hi))
            }
        });
    }
}

/// FNV-1a 64 ビットの初期値（`fnv1a_update` の最初の `h`）。
pub const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a 64 ビットの逐次更新。`FNV_OFFSET` から断片を順に畳み込むと `fnv1a(全体)` に等しい。
pub fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

/// FNV-1a 64 ビット（測定の `EditorProbe` 用：data-model §9）。
pub fn fnv1a(bytes: &[u8]) -> u64 {
    fnv1a_update(FNV_OFFSET, bytes)
}

/// 複数の断片をつなげたときの (CR を伴わない LF, CRLF) の数。断片の先頭の LF の直前は「CR ではない」とみなす。
pub(crate) fn count_eols(parts: &[&[u8]]) -> (usize, usize) {
    let (mut lf, mut crlf) = (0, 0);
    let mut prev = 0u8;
    for part in parts {
        for &b in *part {
            if b == b'\n' {
                if prev == b'\r' {
                    crlf += 1;
                } else {
                    lf += 1;
                }
            }
            prev = b;
        }
    }
    (lf, crlf)
}

fn is_ws_segment(seg: &str) -> bool {
    seg.chars().all(char::is_whitespace)
}

/// `RopeSlice` の書記素の終端（スライス内のバイトオフセット）を順に返す（ropey の公式の例と同じ方法）。
struct Graphemes<'a> {
    text: RopeSlice<'a>,
    chunks: Chunks<'a>,
    cur_chunk: &'a str,
    cur_start: usize,
    cursor: GraphemeCursor,
}

impl<'a> Graphemes<'a> {
    fn new(text: RopeSlice<'a>) -> Self {
        let mut chunks = text.chunks();
        let cur_chunk = chunks.next().unwrap_or("");
        Graphemes {
            text,
            chunks,
            cur_chunk,
            cur_start: 0,
            cursor: GraphemeCursor::new(0, text.len_bytes(), true),
        }
    }
}

impl Iterator for Graphemes<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        loop {
            match self.cursor.next_boundary(self.cur_chunk, self.cur_start) {
                Ok(None) => return None,
                Ok(Some(n)) => return Some(n),
                Err(GraphemeIncomplete::NextChunk) => {
                    self.cur_start += self.cur_chunk.len();
                    self.cur_chunk = self.chunks.next().unwrap_or("");
                }
                Err(GraphemeIncomplete::PreContext(idx)) => {
                    let (chunk, byte_idx, _, _) = self.text.chunk_at_byte(idx.saturating_sub(1));
                    self.cursor
                        .provide_context(&chunk[..idx - byte_idx], byte_idx);
                }
                Err(_) => return None,
            }
        }
    }
}

/// テキストの本体（M-004）。
#[derive(Clone, Debug)]
pub struct Buffer {
    rope: Rope,
    bom: bool,
    new_eol: Eol,
    lf_count: usize,
    crlf_count: usize,
    revision: u64,
}

impl Buffer {
    /// 空の新規バッファ。`new_eol` は設定の既定値（A-005、BRL-002 4）。
    pub fn new_untitled(new_eol: Eol) -> Buffer {
        Buffer {
            rope: Rope::new(),
            bom: false,
            new_eol,
            lf_count: 0,
            crlf_count: 0,
            revision: 0,
        }
    }

    /// 読み込んだ内容から作る（単位 #3：BRL-002 の決定表）。`lf` は CR を伴わない LF、`crlf` は CRLF の数。
    /// `new_eol` は LF＞CRLF なら `Lf`、LF＜CRLF なら `CrLf`、同数（0,0 を含む）なら `new_file_eol`。
    pub fn from_loaded(
        text: String,
        bom: bool,
        lf: usize,
        crlf: usize,
        new_file_eol: Eol,
    ) -> Buffer {
        let new_eol = match lf.cmp(&crlf) {
            std::cmp::Ordering::Greater => Eol::Lf,
            std::cmp::Ordering::Less => Eol::CrLf,
            std::cmp::Ordering::Equal => new_file_eol,
        };
        Buffer {
            rope: Rope::from_str(&text),
            bom,
            new_eol,
            lf_count: lf,
            crlf_count: crlf,
            revision: 0,
        }
    }

    /// 復元した内容から作る（単位 #11：A-019）。改行の集計は `text` から数え直し、`new_eol` は呼び出し側の値をそのまま持つ。
    pub fn from_restored(text: String, bom: bool, new_eol: Eol) -> Buffer {
        let (lf, crlf) = count_eols(&[text.as_bytes()]);
        Buffer {
            rope: Rope::from_str(&text),
            bom,
            new_eol,
            lf_count: lf,
            crlf_count: crlf,
            revision: 0,
        }
    }

    /// 文字列から作る（改行を数える。`new_eol` は `from_loaded` と同じ規則）。主にテスト・初期内容用。
    pub fn from_text(text: &str, new_file_eol: Eol) -> Buffer {
        let (lf, crlf) = count_eols(&[text.as_bytes()]);
        Buffer::from_loaded(text.to_owned(), false, lf, crlf, new_file_eol)
    }

    /// 内容のバイト数。
    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    /// 空か。
    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    /// 行数（LF の数 + 1。空でも 1）。
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    fn clamp_line(&self, line: usize) -> usize {
        line.min(self.rope.len_lines() - 1)
    }

    /// `pos` を末尾と char 境界に丸める（範囲外・文字の途中でも落ちない）。
    pub(crate) fn clamp(&self, pos: usize) -> usize {
        let pos = pos.min(self.rope.len_bytes());
        self.rope.char_to_byte(self.rope.byte_to_char(pos))
    }

    /// 行の内容。行末の改行と CRLF の CR を含まない（B02、E17〜E19）。
    pub fn line_text(&self, line: usize) -> RopeSlice<'_> {
        let line = self.clamp_line(line);
        self.rope
            .byte_slice(self.line_start(line)..self.line_end(line))
    }

    /// 行頭のバイト位置。`line` が範囲外なら最終行。
    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte(self.clamp_line(line))
    }

    /// 行の改行の直前（CRLF なら CR の前）。最終行は内容の末尾。
    pub fn line_end(&self, line: usize) -> usize {
        let line = self.clamp_line(line);
        if line + 1 >= self.rope.len_lines() {
            return self.rope.len_bytes();
        }
        let start = self.rope.line_to_byte(line);
        let lf = self.rope.line_to_byte(line + 1) - 1;
        if lf > start && self.rope.byte(lf - 1) == b'\r' {
            lf - 1
        } else {
            lf
        }
    }

    /// 行末の改行の種類。最終行は `None`。
    pub fn line_eol(&self, line: usize) -> Option<Eol> {
        let line = self.clamp_line(line);
        if line + 1 >= self.rope.len_lines() {
            return None;
        }
        let start = self.rope.line_to_byte(line);
        let lf = self.rope.line_to_byte(line + 1) - 1;
        Some(if lf > start && self.rope.byte(lf - 1) == b'\r' {
            Eol::CrLf
        } else {
            Eol::Lf
        })
    }

    /// 位置を含む行（O(log n)）。範囲外は最終行。
    pub fn line_of(&self, pos: usize) -> usize {
        self.rope.byte_to_line(self.clamp(pos))
    }

    /// (行, 列)。列は行頭からの書記素数（0 始まり。ステータスバーの「列」：R-03）。
    pub fn pos_to_line_col(&self, pos: usize) -> (usize, usize) {
        let pos = self.clamp(pos);
        let line = self.rope.byte_to_line(pos);
        let start = self.line_start(line);
        let end = self.line_end(line);
        let target = pos.min(end) - start;
        let col = Graphemes::new(self.rope.byte_slice(start..end))
            .take_while(|&e| e <= target)
            .count();
        (line, col)
    }

    /// (行, 列) → 位置。列が行の書記素数を超えたら行末。
    pub fn line_col_to_pos(&self, line: usize, col: usize) -> usize {
        let line = self.clamp_line(line);
        let start = self.line_start(line);
        if col == 0 {
            return start;
        }
        let end = self.line_end(line);
        match Graphemes::new(self.rope.byte_slice(start..end)).nth(col - 1) {
            Some(e) => start + e,
            None => end,
        }
    }

    /// 次の書記素境界。末尾ならそのまま（AC-051。CRLF は 1 つ）。
    pub fn next_grapheme(&self, pos: usize) -> usize {
        let len = self.len();
        let pos = self.clamp(pos);
        if pos >= len {
            return len;
        }
        let mut gc = GraphemeCursor::new(pos, len, true);
        let (mut chunk, mut cs, _, _) = self.rope.chunk_at_byte(pos);
        loop {
            match gc.next_boundary(chunk, cs) {
                Ok(Some(n)) => return n,
                Ok(None) => return len,
                Err(GraphemeIncomplete::NextChunk) => {
                    let (c, s, _, _) = self.rope.chunk_at_byte(cs + chunk.len());
                    chunk = c;
                    cs = s;
                }
                Err(GraphemeIncomplete::PreContext(n)) => {
                    let (c, s, _, _) = self.rope.chunk_at_byte(n - 1);
                    gc.provide_context(&c[..n - s], s);
                }
                Err(_) => return len,
            }
        }
    }

    /// 前の書記素境界。先頭ならそのまま。
    pub fn prev_grapheme(&self, pos: usize) -> usize {
        let len = self.len();
        let pos = self.clamp(pos);
        if pos == 0 {
            return 0;
        }
        let mut gc = GraphemeCursor::new(pos, len, true);
        let (mut chunk, mut cs, _, _) = self.rope.chunk_at_byte(pos);
        loop {
            match gc.prev_boundary(chunk, cs) {
                Ok(Some(n)) => return n,
                Ok(None) => return 0,
                Err(GraphemeIncomplete::PrevChunk) => {
                    let (c, s, _, _) = self.rope.chunk_at_byte(cs - 1);
                    chunk = c;
                    cs = s;
                }
                Err(GraphemeIncomplete::PreContext(n)) => {
                    let (c, s, _, _) = self.rope.chunk_at_byte(n - 1);
                    gc.provide_context(&c[..n - s], s);
                }
                Err(_) => return 0,
            }
        }
    }

    /// `pos` が書記素境界か（先頭・末尾は真）。範囲外は末尾に丸めて判定。
    pub fn is_grapheme_boundary(&self, pos: usize) -> bool {
        let len = self.len();
        let pos = self.clamp(pos);
        if pos == 0 || pos == len {
            return true;
        }
        let mut gc = GraphemeCursor::new(pos, len, true);
        let (chunk, cs, _, _) = self.rope.chunk_at_byte(pos);
        loop {
            match gc.is_boundary(chunk, cs) {
                Ok(b) => return b,
                Err(GraphemeIncomplete::PreContext(n)) => {
                    let (c, s, _, _) = self.rope.chunk_at_byte(n - 1);
                    gc.provide_context(&c[..n - s], s);
                }
                Err(_) => return true,
            }
        }
    }

    /// `pos` 以下で最大の書記素境界（`pos` は末尾に丸める。E43）。
    pub fn grapheme_floor(&self, pos: usize) -> usize {
        let pos = self.clamp(pos);
        if self.is_grapheme_boundary(pos) {
            pos
        } else {
            self.prev_grapheme(pos)
        }
    }

    /// 次の単語の先頭（R-03）：`pos` より後ろの、空白でない区間の始まり。行末（CRLF の途中を含む）なら次の行頭、
    /// 最終行の末尾ならそのまま。同じ行に空白しか残っていなければ行末。
    pub fn next_word(&self, pos: usize) -> usize {
        let pos = self.clamp(pos);
        let line = self.rope.byte_to_line(pos);
        let start = self.line_start(line);
        let end = self.line_end(line);
        if pos >= end {
            return if line + 1 < self.line_count() {
                self.line_start(line + 1)
            } else {
                self.len()
            };
        }
        let text: Cow<str> = self.rope.byte_slice(start..end).into();
        let rel = pos - start;
        for (i, seg) in text.split_word_bound_indices() {
            if i > rel && !is_ws_segment(seg) {
                return start + i;
            }
        }
        end
    }

    /// 前の単語の先頭（R-03）：`pos` より前の、空白でない区間の始まり。行頭なら前の行末。先頭ならそのまま。
    /// 同じ行に空白しか無ければ行頭。
    pub fn prev_word(&self, pos: usize) -> usize {
        let pos = self.clamp(pos);
        if pos == 0 {
            return 0;
        }
        let line = self.rope.byte_to_line(pos);
        let start = self.line_start(line);
        if pos <= start {
            return self.line_end(line - 1);
        }
        let end = self.line_end(line);
        let text: Cow<str> = self.rope.byte_slice(start..end).into();
        let rel = pos.min(end) - start;
        let mut found = 0;
        for (i, seg) in text.split_word_bound_indices() {
            if i >= rel {
                break;
            }
            if !is_ws_segment(seg) {
                found = i;
            }
        }
        start + found
    }

    /// `pos` を含む区間（空白の連続も 1 区間）。ダブルクリック用（S-25、A-007：UAX #29 のまま）。
    /// 行末ならその行の最後の区間、空行なら空の範囲。
    pub fn word_at(&self, pos: usize) -> Range<usize> {
        let pos = self.clamp(pos);
        let line = self.rope.byte_to_line(pos);
        let start = self.line_start(line);
        let end = self.line_end(line);
        if start == end {
            return start..start;
        }
        let text: Cow<str> = self.rope.byte_slice(start..end).into();
        let rel = pos.min(end) - start;
        let mut last = 0..0;
        for (i, seg) in text.split_word_bound_indices() {
            last = i..i + seg.len();
            if i <= rel && rel < i + seg.len() {
                break;
            }
        }
        start + last.start..start + last.end
    }

    /// 行頭のスペース・タブの範囲（A-008：自動インデント用）。
    pub fn leading_ws(&self, line: usize) -> Range<usize> {
        let line = self.clamp_line(line);
        let start = self.line_start(line);
        let n = self
            .line_text(line)
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        start..start + n
    }

    /// `at` にテキストを挿入する。`at` は末尾以下の char 境界（範囲外は debug_assert、リリースは丸める）。
    /// 書記素境界は要求しない（CR を LF の前に入れて Undo する等で途中の位置が現れるため）。
    pub fn insert(&mut self, at: usize, text: &str) -> Edit {
        let at = self.norm(at);
        if !text.is_empty() {
            let len = self.len();
            let prev = (at > 0).then(|| [self.rope.byte(at - 1)]);
            let next = (at < len).then(|| [self.rope.byte(at)]);
            let p: &[u8] = prev.as_ref().map_or(&[], |a| a);
            let n: &[u8] = next.as_ref().map_or(&[], |a| a);
            let before = count_eols(&[p, n]);
            let after = count_eols(&[p, text.as_bytes(), n]);
            self.lf_count = self.lf_count + after.0 - before.0;
            self.crlf_count = self.crlf_count + after.1 - before.1;
            let ci = self.rope.byte_to_char(at);
            self.rope.insert(ci, text);
            self.revision += 1;
        }
        Edit {
            at,
            removed: String::new(),
            inserted: text.to_owned(),
            revision: self.revision,
        }
    }

    /// 範囲を削除する（範囲外・順序違いは丸める）。
    pub fn remove(&mut self, range: Range<usize>) -> Edit {
        let start = self.norm(range.start);
        let end = self.norm(range.end).max(start);
        let removed = self.text_range(start..end);
        if end > start {
            let len = self.len();
            let prev = (start > 0).then(|| [self.rope.byte(start - 1)]);
            let next = (end < len).then(|| [self.rope.byte(end)]);
            let p: &[u8] = prev.as_ref().map_or(&[], |a| a);
            let n: &[u8] = next.as_ref().map_or(&[], |a| a);
            let before = count_eols(&[p, removed.as_bytes(), n]);
            let after = count_eols(&[p, n]);
            self.lf_count = self.lf_count + after.0 - before.0;
            self.crlf_count = self.crlf_count + after.1 - before.1;
            let (cs, ce) = (self.rope.byte_to_char(start), self.rope.byte_to_char(end));
            self.rope.remove(cs..ce);
            self.revision += 1;
        }
        Edit {
            at: start,
            removed,
            inserted: String::new(),
            revision: self.revision,
        }
    }

    /// `range` を `text` で置き換える。削除と挿入を **1 つの `Edit`**（`removed` と `inserted` の両方）にして返す。
    /// 改行の内訳は `remove`・`insert` と同じ方法で増減する。`Edit::revision` は最後の値。`apply`／`unapply` と往復できる。
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Edit {
        let at = self.norm(range.start);
        let end = self.norm(range.end).max(at);
        let removed = self.remove(at..end).removed;
        if !text.is_empty() {
            self.insert(at, text);
        }
        Edit {
            at,
            removed,
            inserted: text.to_owned(),
            revision: self.revision,
        }
    }

    /// 位置を末尾以下の char 境界へ丸める（`insert`／`remove` 用。範囲外は debug_assert）。
    fn norm(&self, pos: usize) -> usize {
        debug_assert!(
            pos <= self.len(),
            "position {pos} out of range (len {})",
            self.len()
        );
        let clamped = self.clamp(pos);
        debug_assert!(
            clamped == pos.min(self.len()),
            "position {pos} is not a char boundary"
        );
        clamped
    }

    /// `at..at+s.len()` の内容が `s` と一致するか。
    fn matches(&self, at: usize, s: &str) -> bool {
        match self.rope.get_byte_slice(at..at + s.len()) {
            Some(slice) => {
                let mut rest = s;
                for chunk in slice.chunks() {
                    match rest.strip_prefix(chunk) {
                        Some(r) => rest = r,
                        None => return false,
                    }
                }
                rest.is_empty()
            }
            None => false,
        }
    }

    /// `Edit` をもう一度適用する（Redo 用）。内容が食い違えば何も変えず `false`。
    pub fn apply(&mut self, e: &Edit) -> bool {
        if e.at + e.removed.len() > self.len()
            || (!e.removed.is_empty() && !self.matches(e.at, &e.removed))
        {
            return false;
        }
        if !e.removed.is_empty() {
            self.remove(e.at..e.at + e.removed.len());
        }
        if !e.inserted.is_empty() {
            self.insert(e.at, &e.inserted);
        }
        true
    }

    /// `Edit` を取り消す（Undo 用：逆適用）。内容が食い違えば何も変えず `false`。
    pub fn unapply(&mut self, e: &Edit) -> bool {
        if e.at + e.inserted.len() > self.len()
            || (!e.inserted.is_empty() && !self.matches(e.at, &e.inserted))
        {
            return false;
        }
        if !e.inserted.is_empty() {
            self.remove(e.at..e.at + e.inserted.len());
        }
        if !e.removed.is_empty() {
            self.insert(e.at, &e.removed);
        }
        true
    }

    /// 範囲のテキストを `String` で返す（範囲外は丸める）。
    pub fn text_range(&self, r: Range<usize>) -> String {
        let start = self.clamp(r.start);
        let end = self.clamp(r.end).max(start);
        self.rope.byte_slice(start..end).into()
    }

    /// 範囲の文字（char）数（`byte_to_char` の差：O(log n)）。
    pub fn char_count(&self, r: Range<usize>) -> usize {
        let start = self.clamp(r.start);
        let end = self.clamp(r.end).max(start);
        self.rope.byte_to_char(end) - self.rope.byte_to_char(start)
    }

    /// 行のバイト数と FNV-1a 64（改行と CRLF の CR を除く）。ui の LineCache の鍵用（M-030）。
    pub fn line_len_hash(&self, line: usize) -> (usize, u64) {
        let slice = self.line_text(line);
        let h = slice
            .chunks()
            .fold(FNV_OFFSET, |h, c| fnv1a_update(h, c.as_bytes()));
        (slice.len_bytes(), h)
    }

    /// 内容全体の FNV-1a 64（測定の `EditorProbe` 用。全体を走査するので入力経路では呼ばない）。
    pub fn content_hash(&self) -> u64 {
        self.rope
            .chunks()
            .fold(FNV_OFFSET, |h, c| fnv1a_update(h, c.as_bytes()))
    }

    /// 新しく入れる改行コード（Enter・貼り付けの正規化：BRL-002）。
    pub fn new_eol(&self) -> Eol {
        self.new_eol
    }

    /// 改行の内訳（編集のたびに増減。全体を数え直さない）。
    pub fn eol_summary(&self) -> EolSummary {
        EolSummary {
            lf: self.lf_count,
            crlf: self.crlf_count,
        }
    }

    /// 編集・Undo・Redo のたびに増える（data-model §1）。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 同じタブの本文を入れ替えたとき、描画・検索の古い結果を識別できる版にする。
    pub(crate) fn advance_from(&mut self, previous: u64) {
        self.revision = previous.wrapping_add(1);
    }

    /// BOM 付きで読み込んだか。
    pub fn bom(&self) -> bool {
        self.bom
    }

    /// 内容を連続したチャンクで返す（検索が本文を複製せずに流し読みする。`BufferSnapshot::chunks` と同じ）。
    pub fn chunks(&self) -> impl Iterator<Item = &str> {
        self.rope.chunks()
    }

    /// 現在の内容の写し（O(1)）。
    pub fn snapshot(&self) -> BufferSnapshot {
        BufferSnapshot {
            rope: self.rope.clone(),
            revision: self.revision,
            bom: self.bom,
            new_eol: self.new_eol,
            eol: self.eol_summary(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Selection;
    use crate::undo::{EditKind, UndoHistory};
    use std::time::Instant;

    fn buf(s: &str) -> Buffer {
        Buffer::from_text(s, Eol::Lf)
    }

    fn all(b: &Buffer) -> String {
        b.text_range(0..b.len())
    }

    /// 全体を数え直した (LF, CRLF)
    fn recount(b: &Buffer) -> EolSummary {
        let (lf, crlf) = count_eols(&[all(b).as_bytes()]);
        EolSummary { lf, crlf }
    }

    /// 逐次のハッシュは全体のハッシュと一致する
    #[test]
    fn fnv1a_update_chunked_equals_whole() {
        let data = "hello, 世界\r\nline2\n".as_bytes();
        let whole = fnv1a(data);
        for cut in 0..=data.len() {
            let h = fnv1a_update(fnv1a_update(FNV_OFFSET, &data[..cut]), &data[cut..]);
            assert_eq!(h, whole, "cut={cut}");
        }
        assert_eq!(fnv1a_update(FNV_OFFSET, b""), fnv1a(b""));
        let h = data.chunks(3).fold(FNV_OFFSET, fnv1a_update);
        assert_eq!(h, whole);
    }

    /// from_restored：改行は数え直し、new_eol と BOM は引き継ぐ
    #[test]
    fn from_restored_counts_and_carries() {
        let b = Buffer::from_restored("a\r\nb\r\nc\nd".to_owned(), true, Eol::Lf);
        assert_eq!(b.eol_summary(), EolSummary { lf: 1, crlf: 2 });
        assert_eq!(
            b.new_eol(),
            Eol::Lf,
            "集計が CRLF 優勢でも new_eol は渡した値"
        );
        assert!(b.bom());
        assert_eq!(all(&b), "a\r\nb\r\nc\nd");
        assert_eq!(b.revision(), 0);
        let e = Buffer::from_restored(String::new(), false, Eol::CrLf);
        assert_eq!(e.eol_summary(), EolSummary { lf: 0, crlf: 0 });
        assert_eq!(e.new_eol(), Eol::CrLf);
        assert!(!e.bom());
    }

    /// B01：from_loaded の new_eol（BRL-002）
    #[test]
    fn b01_from_loaded_new_eol() {
        let cases = [
            (5, 2, Eol::CrLf, Eol::Lf),
            (5, 2, Eol::Lf, Eol::Lf),
            (2, 5, Eol::Lf, Eol::CrLf),
            (2, 5, Eol::CrLf, Eol::CrLf),
            (3, 3, Eol::Lf, Eol::Lf),
            (3, 3, Eol::CrLf, Eol::CrLf),
            (0, 0, Eol::Lf, Eol::Lf),
            (0, 0, Eol::CrLf, Eol::CrLf),
            (1, 0, Eol::CrLf, Eol::Lf),
            (0, 1, Eol::Lf, Eol::CrLf),
        ];
        for (lf, crlf, setting, want) in cases {
            let b = Buffer::from_loaded(String::new(), false, lf, crlf, setting);
            assert_eq!(b.new_eol(), want, "lf={lf} crlf={crlf} setting={setting:?}");
            assert_eq!(b.eol_summary(), EolSummary { lf, crlf });
        }
        let b = Buffer::from_loaded("x".into(), true, 0, 0, Eol::Lf);
        assert!(b.bom());
        assert_eq!(b.revision(), 0);
        assert_eq!(Buffer::new_untitled(Eol::CrLf).new_eol(), Eol::CrLf);
        // from_text は数えて同じ規則を使う
        assert_eq!(
            Buffer::from_text("a\r\nb\r\nc\n", Eol::Lf).new_eol(),
            Eol::CrLf
        );
        assert_eq!(
            Buffer::from_text("a\r\nb\nc\n", Eol::CrLf).new_eol(),
            Eol::Lf
        );
    }

    type LineCase<'a> = (&'a str, Vec<(&'a str, Option<Eol>)>);

    /// B02（E19 を含む）：line_count／line_text／line_eol
    #[test]
    fn b02_lines() {
        let l = Some(Eol::Lf);
        let c = Some(Eol::CrLf);
        let cases: Vec<LineCase> = vec![
            ("", vec![("", None)]),
            ("a", vec![("a", None)]),
            ("a\n", vec![("a", l), ("", None)]),
            ("a\r\nb", vec![("a", c), ("b", None)]),
            ("a\rb", vec![("a\rb", None)]),
            ("a\n\nb", vec![("a", l), ("", l), ("b", None)]),
            ("\r\n", vec![("", c), ("", None)]),
            ("\r\n\r\n", vec![("", c), ("", c), ("", None)]),
            ("a\r", vec![("a\r", None)]),
            ("a\r\r\nb", vec![("a\r", c), ("b", None)]),
            (
                "a\u{85}b\u{2028}c\u{0B}d",
                vec![("a\u{85}b\u{2028}c\u{0B}d", None)],
            ),
        ];
        for (text, lines) in cases {
            let b = buf(text);
            assert_eq!(b.line_count(), lines.len(), "{text:?}");
            let mut pos = 0;
            for (i, (want, eol)) in lines.iter().enumerate() {
                assert_eq!(b.line_text(i).to_string(), *want, "{text:?} line {i}");
                assert_eq!(b.line_eol(i), *eol, "{text:?} line {i} eol");
                assert_eq!(b.line_start(i), pos, "{text:?} line {i} start");
                assert_eq!(b.line_end(i), pos + want.len(), "{text:?} line {i} end");
                assert_eq!(b.line_of(pos), i, "{text:?} line_of {pos}");
                pos += want.len() + eol.map_or(0, Eol::as_str_len);
            }
            assert_eq!(pos, b.len());
        }
        // 範囲外の行は最終行
        let b = buf("a\nb");
        assert_eq!(b.line_text(99).to_string(), "b");
        assert_eq!(b.line_start(99), 2);
        assert_eq!(b.line_of(999), 1);
        // LF の途中（CRLF の LF の位置）はその行
        assert_eq!(buf("a\r\nb").line_of(2), 0);
    }

    impl Eol {
        fn as_str_len(self) -> usize {
            self.as_str().len()
        }
    }

    /// B03：pos_to_line_col／line_col_to_pos
    #[test]
    fn b03_line_col() {
        let thumbs = "\u{1F44D}\u{1F3FD}";
        let combining = "e\u{301}";
        // (text, pos, (line, col))
        let cases: Vec<(String, usize, (usize, usize))> = vec![
            ("ab\ncd".into(), 0, (0, 0)),
            ("ab\ncd".into(), 2, (0, 2)),
            ("ab\ncd".into(), 3, (1, 0)),
            ("ab\ncd".into(), 4, (1, 1)),
            ("ab\ncd".into(), 5, (1, 2)),
            ("全角ab".into(), 3, (0, 1)),
            ("全角ab".into(), 6, (0, 2)),
            ("全角ab".into(), 8, (0, 4)),
            (format!("{combining}x"), 3, (0, 1)),
            (format!("{combining}x"), 4, (0, 2)),
            (format!("{combining}x"), 1, (0, 0)), // 書記素の途中は切り捨て
            (format!("{thumbs}x"), 8, (0, 1)),
            (format!("{thumbs}x"), 4, (0, 0)),
            (format!("{thumbs}x"), 9, (0, 2)),
            ("a\r\nb".into(), 1, (0, 1)),
            ("a\r\nb".into(), 2, (0, 1)), // CRLF の途中は行末
            ("a\r\nb".into(), 3, (1, 0)),
            ("".into(), 0, (0, 0)),
            ("ab".into(), 99, (0, 2)), // 範囲外は末尾
        ];
        for (text, pos, want) in &cases {
            let b = buf(text);
            assert_eq!(b.pos_to_line_col(*pos), *want, "{text:?} pos {pos}");
        }
        // 逆変換（書記素境界の位置は往復できる）
        for (text, pos, (line, col)) in &cases {
            let b = buf(text);
            let p = b.grapheme_floor(*pos);
            if p == (*pos).min(b.len()) && b.line_end(*line) >= p {
                assert_eq!(b.line_col_to_pos(*line, *col), p, "{text:?} -> {pos}");
            }
        }
        // 列が行の書記素数を超えたら行末（CRLF の CR の前）
        let b = buf("ab\r\ncd");
        assert_eq!(b.line_col_to_pos(0, 2), 2);
        assert_eq!(b.line_col_to_pos(0, 99), 2);
        assert_eq!(b.line_col_to_pos(1, 99), 6);
        assert_eq!(b.line_col_to_pos(99, 1), 5);
        assert_eq!(b.line_col_to_pos(1, 0), 4);
        let b = buf(&format!("a{thumbs}b"));
        assert_eq!(b.line_col_to_pos(0, 1), 1);
        assert_eq!(b.line_col_to_pos(0, 2), 9);
        assert_eq!(b.line_col_to_pos(0, 3), 10);
    }

    const FAMILY: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    const THUMBS: &str = "\u{1F44D}\u{1F3FD}";
    const KANA: &str = "\u{304B}\u{3099}";

    /// B04：AC-051 の 4 種、CRLF、先頭・末尾
    #[test]
    fn b04_graphemes_basic() {
        for (name, g) in [
            ("combining", KANA),
            ("skin tone", THUMBS),
            ("zwj family", FAMILY),
            ("kanji", "漢"),
        ] {
            let text = format!("a{g}b");
            let b = buf(&text);
            let gl = g.len();
            assert_eq!(b.next_grapheme(0), 1, "{name}");
            assert_eq!(b.next_grapheme(1), 1 + gl, "{name}");
            assert_eq!(b.next_grapheme(1 + gl), 2 + gl, "{name}");
            assert_eq!(b.prev_grapheme(2 + gl), 1 + gl, "{name}");
            assert_eq!(b.prev_grapheme(1 + gl), 1, "{name}");
            assert_eq!(b.prev_grapheme(1), 0, "{name}");
            assert!(
                b.is_grapheme_boundary(1) && b.is_grapheme_boundary(1 + gl),
                "{name}"
            );
            // 書記素の内側の char 境界は境界ではない
            for (i, _) in g.char_indices().skip(1) {
                assert!(!b.is_grapheme_boundary(1 + i), "{name} inside at {i}");
                assert_eq!(b.grapheme_floor(1 + i), 1, "{name} floor at {i}");
                assert_eq!(
                    b.next_grapheme(1 + i),
                    1 + gl,
                    "{name} next from inside {i}"
                );
                assert_eq!(b.prev_grapheme(1 + i), 1, "{name} prev from inside {i}");
            }
        }
        assert_eq!(FAMILY.len(), 18);
        assert_eq!(THUMBS.len(), 8);
        // CRLF は 1 つ（GB3）
        let b = buf("a\r\nb");
        assert_eq!(b.next_grapheme(1), 3);
        assert_eq!(b.prev_grapheme(3), 1);
        assert!(!b.is_grapheme_boundary(2));
        assert_eq!(b.grapheme_floor(2), 1);
        // 単独の CR・LF は 1 つずつ
        let b = buf("a\r\rb\n\nc");
        assert_eq!(b.next_grapheme(1), 2);
        assert_eq!(b.next_grapheme(2), 3);
        assert_eq!(b.next_grapheme(4), 5);
        // 先頭・末尾・空
        let b = buf("ab");
        assert_eq!(b.prev_grapheme(0), 0);
        assert_eq!(b.next_grapheme(2), 2);
        assert_eq!(b.next_grapheme(99), 2);
        assert_eq!(b.prev_grapheme(99), 1);
        let b = buf("");
        assert_eq!(
            (b.next_grapheme(0), b.prev_grapheme(0), b.grapheme_floor(5)),
            (0, 0, 0)
        );
        assert!(b.is_grapheme_boundary(0));
        // 範囲外・char の途中でも落ちない
        let b = buf("漢字");
        assert_eq!(b.next_grapheme(1), 3);
        assert_eq!(b.prev_grapheme(1), 0);
        assert_eq!(b.grapheme_floor(4), 3);
        assert_eq!(b.grapheme_floor(100), 6);
    }

    /// B04：ropey のチャンク境界をまたぐ絵文字（1 KB を超える行の中ほど）
    #[test]
    fn b04_graphemes_across_chunks() {
        for g in [FAMILY, THUMBS, KANA] {
            let gl = g.len();
            // 先頭の a の数を少しずつ変えて、チャンクの境界がクラスタの中のどこに来ても確かめる
            for k in (960..1100).chain([2000, 2041, 2048, 2049, 3071]) {
                let text = format!("{}{}{}", "a".repeat(k), g, "b".repeat(2500));
                let b = buf(&text);
                assert_eq!(b.next_grapheme(k), k + gl, "k={k} g={gl}");
                assert_eq!(b.prev_grapheme(k + gl), k, "k={k} g={gl}");
                assert_eq!(b.next_grapheme(k + gl), k + gl + 1);
                assert_eq!(b.prev_grapheme(k), k - 1);
                assert!(b.is_grapheme_boundary(k) && b.is_grapheme_boundary(k + gl));
                for (i, _) in g.char_indices().skip(1) {
                    assert!(!b.is_grapheme_boundary(k + i), "k={k} inside {i}");
                    assert_eq!(b.grapheme_floor(k + i), k);
                }
                // 列：絵文字は 1 列
                assert_eq!(b.pos_to_line_col(k + gl), (0, k + 1));
                assert_eq!(b.line_col_to_pos(0, k + 1), k + gl);
                assert_eq!(b.line_col_to_pos(0, k), k);
            }
        }
    }

    /// B04：小さな挿入を重ねて作った行（rope の内部の分かれ方が不規則）でも同じ
    #[test]
    fn b04_graphemes_in_built_buffer() {
        let mut b = Buffer::new_untitled(Eol::Lf);
        // 途中へ 1 文字ずつ挿入して、チャンクを不規則に割る
        for i in 0..1500 {
            let at = b.len() / 2;
            let at = b.grapheme_floor(at);
            b.insert(at, if i % 2 == 0 { "a" } else { "bc" });
        }
        let mid = b.grapheme_floor(b.len() / 2);
        let mut at = mid;
        for part in [
            "\u{1F468}",
            "\u{200D}",
            "\u{1F469}",
            "\u{200D}",
            "\u{1F467}",
        ] {
            b.insert(at, part);
            at += part.len();
        }
        assert_eq!(b.next_grapheme(mid), mid + 18);
        assert_eq!(b.prev_grapheme(mid + 18), mid);
        assert_eq!(b.line_count(), 1);
        // 行全体を数えた書記素数と、1 つずつ進めた数が一致
        let total = b.pos_to_line_col(b.len()).1;
        let (mut p, mut n) = (0, 0);
        while p < b.len() {
            p = b.next_grapheme(p);
            n += 1;
        }
        assert_eq!(n, total);
        let (mut p, mut m) = (b.len(), 0);
        while p > 0 {
            p = b.prev_grapheme(p);
            m += 1;
        }
        assert_eq!(m, total);
    }

    /// B05：next_word／prev_word（R-03）。(text, pos, next_word, prev_word)
    #[test]
    fn b05_words() {
        let cases: Vec<(&str, usize, usize, usize)> = vec![
            ("foo bar baz", 0, 4, 0),
            ("foo bar baz", 1, 4, 0),
            ("foo bar baz", 3, 4, 0),
            ("foo bar baz", 4, 8, 0),
            ("foo bar baz", 5, 8, 4),
            ("foo bar baz", 7, 8, 4),
            ("foo bar baz", 8, 11, 4),
            ("foo bar baz", 11, 11, 8),
            // 記号は 1 つの区間
            ("foo-bar", 0, 3, 0),
            ("foo-bar", 3, 4, 0),
            ("foo-bar", 4, 7, 3),
            ("foo-bar", 7, 7, 4),
            ("a+=b", 1, 2, 0),
            // 空白の連続
            ("foo   bar", 3, 6, 0),
            ("foo   bar", 5, 6, 0),
            ("foo   bar", 6, 9, 0),
            ("  foo", 0, 2, 0),
            ("  foo", 1, 2, 0),
            ("  foo", 2, 5, 0),
            ("\tfoo", 0, 1, 0),
            // 行末の空白だけ → 行末へ
            ("ab  ", 0, 4, 0),
            ("ab  ", 3, 4, 0),
            ("ab  ", 4, 4, 0),
            // 行頭・行末をまたぐ
            ("ab\ncd", 2, 3, 0),
            ("ab\ncd", 3, 5, 2),
            ("ab\ncd", 0, 2, 0),
            ("ab\ncd", 5, 5, 3),
            ("ab\n\ncd", 3, 4, 2),
            ("ab\n\ncd", 2, 3, 0),
            ("ab\r\ncd", 2, 4, 0),
            ("ab\r\ncd", 3, 4, 0),
            ("ab\r\ncd", 4, 6, 2),
            ("", 0, 0, 0),
            // 数字・英字・アンダースコアは 1 つの区間（UAX #29）
            ("foo_bar1 x", 0, 9, 0),
            ("foo_bar1 x", 9, 10, 0),
        ];
        for (text, pos, next, prev) in cases {
            let b = buf(text);
            assert_eq!(b.next_word(pos), next, "next_word {text:?} @{pos}");
            assert_eq!(b.prev_word(pos), prev, "prev_word {text:?} @{pos}");
        }
    }

    /// B05：日本語は UAX #29 のまま（A-007）。`split_word_bound_indices` の区切りがそのまま移動先になる
    #[test]
    fn b05_japanese_is_uax29_as_is() {
        for text in [
            "日本語です",
            "こんにちは世界",
            "カタカナとひらがな",
            "漢字 と ひらがな abc",
        ] {
            let b = buf(text);
            let starts: Vec<usize> = text
                .split_word_bound_indices()
                .filter(|(_, s)| !is_ws_segment(s))
                .map(|(i, _)| i)
                .collect();
            // 右へ進むと、空白でない区間の先頭を順に通り、最後は行末
            let mut p = 0;
            let mut visited = vec![];
            while p < text.len() {
                p = b.next_word(p);
                visited.push(p);
            }
            let mut expect: Vec<usize> = starts.iter().skip(1).copied().collect();
            expect.push(text.len());
            assert_eq!(visited, expect, "{text:?}");
            // 左へ戻ると逆順
            let mut p = text.len();
            let mut back = vec![];
            while p > 0 {
                p = b.prev_word(p);
                back.push(p);
            }
            let mut expect: Vec<usize> = starts.iter().rev().copied().collect();
            if expect.last() != Some(&0) {
                expect.push(0);
            }
            assert_eq!(back, expect, "{text:?}");
        }
        // ダブルクリックも同じ区間
        let b = buf("日本語です");
        let segs: Vec<(usize, &str)> = "日本語です".split_word_bound_indices().collect();
        for (i, s) in segs {
            assert_eq!(b.word_at(i), i..i + s.len());
        }
    }

    /// B05：word_at
    #[test]
    fn b05_word_at() {
        // (text, pos, range)
        let cases: Vec<(&str, usize, Range<usize>)> = vec![
            ("foo bar", 0, 0..3),
            ("foo bar", 2, 0..3),
            ("foo bar", 3, 3..4),
            ("foo bar", 5, 4..7),
            ("foo bar", 7, 4..7),
            ("a   b", 2, 1..4),
            ("foo-bar", 3, 3..4),
            ("foo-bar", 4, 4..7),
            ("ab\ncd ef", 6, 6..8),
            ("ab\ncd ef", 8, 6..8),
            ("ab\ncd ef", 3, 3..5),
            ("ab\n\ncd", 3, 3..3),
            ("ab\r\ncd", 2, 0..2),
            ("ab\r\ncd", 3, 0..2),
            ("", 0, 0..0),
            ("  ", 1, 0..2),
            ("ab", 99, 0..2),
        ];
        for (text, pos, want) in cases {
            assert_eq!(buf(text).word_at(pos), want, "{text:?} @{pos}");
        }
    }

    #[test]
    fn leading_ws_ranges() {
        let b = buf("  \t x\n\ty\nz\n   \n");
        assert_eq!(b.leading_ws(0), 0..4);
        assert_eq!(b.leading_ws(1), 6..7);
        assert_eq!(b.leading_ws(2), 9..9);
        assert_eq!(b.leading_ws(3), 11..14);
        assert_eq!(b.leading_ws(4), 15..15);
        // CRLF の CR は空白に含めない
        let b = buf(" \r\nx");
        assert_eq!(b.leading_ws(0), 0..1);
    }

    /// 小さな PRNG（xorshift64）。テストの再現性のため固定シード。
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    const PIECES: [&str; 14] = [
        "a",
        "b",
        "\n",
        "\r",
        "\r\n",
        "\n\n",
        " ",
        "\t",
        "é",
        "漢",
        THUMBS,
        "xyz\r\nq",
        "\r\r",
        "ab\ncd\r\n",
    ];

    fn floor_boundary(s: &str, mut p: usize) -> usize {
        p = p.min(s.len());
        while !s.is_char_boundary(p) {
            p -= 1;
        }
        p
    }

    /// B06：ランダムな 1,000 回の編集で eol_summary が全体の数え直しと一致（モデルの String とも一致）
    #[test]
    fn b06_eol_summary_property() {
        for seed in [0x9E37_79B9_7F4A_7C15u64, 0x1234_5678_9ABC_DEF1, 42] {
            let mut rng = Rng(seed);
            let mut b = buf("seed\r\ntext\n");
            let mut model = all(&b);
            for step in 0..1000 {
                if rng.below(3) != 0 || model.is_empty() {
                    let p = floor_boundary(&model, rng.below(model.len() + 1));
                    let piece = PIECES[rng.below(PIECES.len())];
                    b.insert(p, piece);
                    model.insert_str(p, piece);
                } else {
                    let s = floor_boundary(&model, rng.below(model.len() + 1));
                    let e = floor_boundary(&model, s + rng.below(12));
                    b.remove(s..e);
                    model.replace_range(s..e, "");
                }
                assert_eq!(b.eol_summary(), recount(&b), "seed {seed} step {step}");
                assert_eq!(all(&b), model, "seed {seed} step {step}");
                assert_eq!(b.len(), model.len());
                let es = b.eol_summary();
                assert_eq!(b.line_count(), es.lf + es.crlf + 1, "line_count vs summary");
                assert_eq!(b.line_count(), model.matches('\n').count() + 1);
            }
        }
    }

    /// B07：insert／remove の Edit を逆適用すると元に戻る（性質テスト）
    #[test]
    fn b07_edit_inverse_property() {
        let mut rng = Rng(0xDEAD_BEEF_CAFE_F00D);
        let mut b = buf("hello\r\nworld\n漢字");
        for step in 0..1000 {
            let before = all(&b);
            let sum_before = b.eol_summary();
            let edit = if rng.below(2) == 0 || before.is_empty() {
                let p = floor_boundary(&before, rng.below(before.len() + 1));
                b.insert(p, PIECES[rng.below(PIECES.len())])
            } else {
                let s = floor_boundary(&before, rng.below(before.len() + 1));
                let e = floor_boundary(&before, s + rng.below(10));
                b.remove(s..e)
            };
            let after = all(&b);
            // 逆適用で戻る
            assert!(b.unapply(&edit), "step {step}");
            assert_eq!(all(&b), before, "step {step}");
            assert_eq!(b.eol_summary(), sum_before, "step {step}");
            // もう一度適用すると進む
            assert!(b.apply(&edit), "step {step}");
            assert_eq!(all(&b), after, "step {step}");
            assert_eq!(b.eol_summary(), recount(&b));
        }
    }

    #[test]
    fn edit_apply_detects_mismatch() {
        let mut b = buf("abc");
        let e = b.insert(1, "XY");
        b.insert(0, "?");
        assert!(!b.unapply(&e), "content moved");
        assert_eq!(all(&b), "?aXYbc", "unchanged on mismatch");
        let e = Edit {
            at: 99,
            removed: String::new(),
            inserted: "x".into(),
            revision: 0,
        };
        assert!(!b.unapply(&e));
        let e = Edit {
            at: 2,
            removed: "zz".into(),
            inserted: String::new(),
            revision: 0,
        };
        assert!(!b.apply(&e));
    }

    #[test]
    fn insert_remove_return_edits() {
        let mut b = buf("abcdef");
        let e = b.insert(3, "XY");
        assert_eq!(
            (e.at, e.removed.as_str(), e.inserted.as_str()),
            (3, "", "XY")
        );
        assert_eq!(e.revision, b.revision());
        let e = b.remove(1..4);
        assert_eq!(
            (e.at, e.removed.as_str(), e.inserted.as_str()),
            (1, "bcX", "")
        );
        assert_eq!(all(&b), "aYdef");
        // 空の編集は revision を変えない
        let r = b.revision();
        b.insert(0, "");
        b.remove(2..2);
        assert_eq!(b.revision(), r);
    }

    /// B08：revision は編集・Undo・Redo で単調増加
    #[test]
    fn b08_revision_monotonic() {
        let mut b = Buffer::new_untitled(Eol::Lf);
        let mut h = UndoHistory::new();
        let t = Instant::now();
        let mut last = b.revision();
        let step = |b: &mut Buffer, what: &str, last: &mut u64| {
            assert!(b.revision() > *last, "{what}: {} > {}", b.revision(), last);
            *last = b.revision();
        };
        let e = b.insert(0, "abc");
        h.record(e, EditKind::Other, t, Selection::caret(0));
        step(&mut b, "insert", &mut last);
        let e = b.remove(1..2);
        h.record(e, EditKind::Other, t, Selection::caret(1));
        step(&mut b, "remove", &mut last);
        h.undo(&mut b);
        step(&mut b, "undo", &mut last);
        h.undo(&mut b);
        step(&mut b, "undo 2", &mut last);
        h.redo(&mut b);
        step(&mut b, "redo", &mut last);
        h.redo(&mut b);
        step(&mut b, "redo 2", &mut last);
    }

    #[test]
    fn extras_text_range_char_count_hash() {
        let b = buf("a漢\r\nb👍🏽");
        assert_eq!(b.text_range(1..4), "漢");
        assert_eq!(b.text_range(0..999), all(&b));
        let (s, e) = (5, 2);
        assert_eq!(b.text_range(s..e), "");
        assert_eq!(b.char_count(0..b.len()), 1 + 1 + 2 + 1 + 2);
        assert_eq!(b.char_count(1..4), 1);
        assert_eq!(b.char_count(3..3), 0);
        assert_eq!(b.char_count(0..9999), 7);
        // line_len_hash：改行と CR を除く
        let (n, h) = b.line_len_hash(0);
        assert_eq!((n, h), (4, fnv1a("a漢".as_bytes())));
        let (n, h) = b.line_len_hash(1);
        assert_eq!((n, h), (9, fnv1a("b👍🏽".as_bytes())));
        assert_eq!(buf("").line_len_hash(0), (0, fnv1a(b"")));
        // 長い行（複数チャンク）でも一括のハッシュと一致
        let long = "x".repeat(5000);
        assert_eq!(buf(&long).line_len_hash(0), (5000, fnv1a(long.as_bytes())));
        // FNV-1a 64（公開されている既知の値）
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(buf("b").content_hash(), fnv1a(b"b"));
        let long = "漢字\r\n".repeat(3000);
        assert_eq!(buf(&long).content_hash(), fnv1a(long.as_bytes()));
        assert_eq!(buf("").content_hash(), fnv1a(b""));
    }

    #[test]
    fn snapshot_is_independent_of_later_edits() {
        let mut b = buf("abc\r\n");
        let s = b.snapshot();
        b.insert(0, "zzz");
        assert_eq!(s.chunks().collect::<String>(), "abc\r\n");
        assert_eq!(s.len(), 5);
        assert_eq!(s.revision(), 0);
        assert_eq!(s.eol_summary(), EolSummary { lf: 0, crlf: 1 });
        assert!(!s.is_empty() && !s.bom());
        assert_eq!(s.new_eol(), Eol::CrLf);
        assert_eq!(b.revision(), 1);
    }

    #[test]
    fn span_merging() {
        let mut s = Span::default();
        s.note(5, 0, 3); // 5..8
        assert_eq!(s.0, Some((5, 8)));
        s.note(2, 1, 0); // 前を 1 バイト削る → 後ろが 1 つ前へ
        assert_eq!(s.0, Some((2, 7)));
        s.note(10, 0, 2); // 後ろの挿入
        assert_eq!(s.0, Some((2, 12)));
    }

    /// 乱数用の xorshift64（固定シード）。
    fn xorshift(x: &mut u64) -> u64 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x
    }

    /// B15：`replace` は 1 つの `Edit` で、`unapply` で元の内容・改行の内訳に戻り、`apply` で置換後に戻る。
    #[test]
    fn b15_replace_round_trip() {
        let cases = [
            ("foo bar", 0..3, "quux"),
            ("foo bar", 4..7, ""),
            ("foo bar", 3..3, "!!"),
            ("日本語", 3..6, "xy"),
            ("a\r\nb\nc", 1..4, "Z"),
            ("abc", 0..3, ""),
            ("", 0..0, "new"),
        ];
        for (text, r, with) in cases {
            let mut b = buf(text);
            let rev0 = b.revision();
            let e = b.replace(r.clone(), with);
            assert_eq!(e.at, r.start, "{text:?}");
            assert_eq!(e.removed, text[r.clone()], "{text:?}");
            assert_eq!(e.inserted, with, "{text:?}");
            let mut want = text.to_owned();
            want.replace_range(r.clone(), with);
            assert_eq!(all(&b), want, "{text:?} after replace");
            assert_eq!(b.eol_summary(), recount(&b), "{text:?} eol after replace");
            assert_eq!(
                e.revision,
                b.revision(),
                "{text:?} revision is the last value"
            );
            assert!(b.revision() > rev0 || (r.is_empty() && with.is_empty()));

            assert!(b.unapply(&e), "{text:?} unapply");
            assert_eq!(all(&b), text, "{text:?} after unapply");
            assert_eq!(b.eol_summary(), recount(&b), "{text:?} eol after unapply");
            assert!(b.apply(&e), "{text:?} apply");
            assert_eq!(all(&b), want, "{text:?} after apply");
            assert_eq!(b.eol_summary(), recount(&b), "{text:?} eol after apply");
        }
        // 何も変わらない置換は revision を進めない
        let mut b = buf("abc");
        let e = b.replace(1..1, "");
        assert_eq!((e.removed.as_str(), e.inserted.as_str()), ("", ""));
        assert_eq!(b.revision(), 0);
    }

    /// B16：改行を含む範囲の置換（CR・LF・CRLF が結合・分離する場合を含む）の後の `eol_summary` は数え直しと一致する。
    #[test]
    fn b16_replace_eol_summary_matches_recount() {
        let cases = [
            ("a\nb\nc", 1..4, "\r\n"),
            ("a\r\nb", 1..3, "\n"),
            ("a\r\nb", 2..3, ""),  // CR の後ろの LF を消す
            ("a\r\nb", 1..2, "x"), // LF の前の CR を消す
            ("a\nb", 0..1, "\r"),  // 置換で CR LF ができる
            ("\r\n\r\n", 1..3, "\n\n"),
            ("x\ny\r\nz\n", 0..7, "\r\r\n\n\n"),
        ];
        for (text, r, with) in cases {
            let mut b = buf(text);
            let e = b.replace(r.clone(), with);
            assert_eq!(b.eol_summary(), recount(&b), "{text:?} {r:?} {with:?}");
            assert!(b.unapply(&e));
            assert_eq!(all(&b), text);
            assert_eq!(b.eol_summary(), recount(&b), "{text:?} undo");
        }
        // 乱数：ASCII と改行だけの本文に、乱数の範囲・置換語で 300 回
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let alphabet = ['a', 'b', '\r', '\n', '\r', '\n'];
        for case in 0..300 {
            let len = (xorshift(&mut x) % 20) as usize;
            let text: String = (0..len)
                .map(|_| alphabet[(xorshift(&mut x) % 6) as usize])
                .collect();
            let start = (xorshift(&mut x) as usize) % (len + 1);
            let end = start + (xorshift(&mut x) as usize) % (len - start + 1);
            let rlen = (xorshift(&mut x) % 6) as usize;
            let with: String = (0..rlen)
                .map(|_| alphabet[(xorshift(&mut x) % 6) as usize])
                .collect();
            let mut b = buf(&text);
            let e = b.replace(start..end, &with);
            assert_eq!(b.eol_summary(), recount(&b), "case {case}");
            assert!(b.unapply(&e), "case {case}");
            assert_eq!(all(&b), text, "case {case} undo");
            assert_eq!(b.eol_summary(), recount(&b), "case {case} undo");
        }
    }

    /// `Buffer::chunks` は内容を順に連結すると全体になる（`BufferSnapshot::chunks` と同じ）。
    #[test]
    fn chunks_concatenate_to_content() {
        let text = "日本語\nabc".repeat(2_000);
        let b = buf(&text);
        assert_eq!(b.chunks().collect::<String>(), text);
        assert_eq!(b.snapshot().chunks().collect::<String>(), text);
    }
}
