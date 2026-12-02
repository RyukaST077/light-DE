//! M-008 syntax：Rust の構文ハイライト（行単位の字句解析と行状態キャッシュ）。
//!
//! - [`lex_line`]：1 行の純関数。開始状態と本文から、色付きの範囲と終了状態を返す（R-01）。
//! - [`RustCache`]：行ごとの開始状態（4 バイト）を、解析した最も深い行までだけ持つ（R-02、FR-020）。
//! - [`Highlighter`]：`Plain`（状態なし）か `Rust`。`Tab` が 1 つ持つ。
//!
//! 依存は std と [`crate::buffer`] だけ。スレッドは作らない。位置はすべて行頭からの UTF-8 バイト。

use std::path::Path;
use std::time::{Duration, Instant};

use crate::buffer::Buffer;

/// 1 行の解析の上限（バイト）。これを超えた分は解析せず、その時点の状態の色で塗る（A-003、03 §6.2）。
pub const LEX_LIMIT: usize = 10_000;

/// 色の種類。色そのものは持たない（M-035 が決める）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// キーワード。
    Keyword,
    /// 文字列（接頭辞・`#` を含む全体）。
    String,
    /// 文字リテラル。
    Char,
    /// コメント。
    Comment,
    /// 数値。
    Number,
    /// 上記以外（範囲としては出さない）。
    Plain,
}

/// 色付きの範囲。行頭からのバイト位置（UTF-8 の文字境界）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// 範囲の先頭（行頭からのバイト）。
    pub start: u32,
    /// 範囲の長さ（バイト）。
    pub len: u32,
    /// 色の種類（`Plain` は出さない）。
    pub kind: TokenKind,
}

/// 文字列の接頭辞の種類（`"…"`／`b"…"`／`c"…"`。生文字列の `r`・`br`・`cr` も同じ 3 種）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrKind {
    /// 接頭辞なし。
    Plain,
    /// `b`。
    Byte,
    /// `c`。
    C,
}

/// 行をまたぐ字句の状態（行の開始状態・終了状態）。4 バイト（FR-020）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineState {
    /// どの構造の中にもいない。
    Normal,
    /// 入れ子のブロックコメントの中（`depth >= 1`、65,535 で飽和）。
    BlockComment {
        /// 入れ子の深さ。
        depth: u16,
    },
    /// 閉じていない通常の文字列の中。
    Str {
        /// 接頭辞の種類。
        kind: StrKind,
    },
    /// 閉じていない生文字列の中。
    RawStr {
        /// 接頭辞の種類。
        kind: StrKind,
        /// 開きの `#` の数（65,535 で飽和）。
        hashes: u16,
    },
}

const KEYWORD_MAX: usize = 8;

fn is_keyword(w: &str) -> bool {
    if w.len() > KEYWORD_MAX {
        return false;
    }
    matches!(
        w,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "gen"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "macro"
            | "override"
            | "priv"
            | "try"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
    )
}

/// UTF-8 の先頭バイトから文字の長さ。
fn utf8_len(b: u8) -> usize {
    if b >= 0xF0 {
        4
    } else if b >= 0xE0 {
        3
    } else if b >= 0xC0 {
        2
    } else {
        1
    }
}

/// `text[i..]` が識別子の先頭の文字か（R-13：`_` か alphabetic）。`i` は文字境界。
fn ident_start(text: &str, i: usize) -> bool {
    let Some(&c) = text.as_bytes().get(i) else {
        return false;
    };
    if c < 0x80 {
        c == b'_' || c.is_ascii_alphabetic()
    } else {
        text[i..].chars().next().is_some_and(char::is_alphabetic)
    }
}

/// `i` から識別子の文字（`_` か alphanumeric）が続く限り進めた位置。
fn ident_end(text: &str, mut i: usize) -> usize {
    let b = text.as_bytes();
    while i < b.len() {
        let c = b[i];
        if c < 0x80 {
            if c == b'_' || c.is_ascii_alphanumeric() {
                i += 1;
            } else {
                break;
            }
        } else {
            match text[i..].chars().next() {
                Some(ch) if ch.is_alphanumeric() => i += ch.len_utf8(),
                _ => break,
            }
        }
    }
    i
}

fn push(out: &mut Vec<Span>, start: usize, end: usize, kind: TokenKind) {
    if end > start {
        out.push(Span {
            start: start as u32,
            len: (end - start) as u32,
            kind,
        });
    }
}

/// ブロックコメントの本体を `i` から読む。戻り値は（終わりの位置、読み終えた後の深さ。0＝閉じた）。
fn scan_block(b: &[u8], mut i: usize, depth: u16) -> (usize, u16) {
    let n = b.len();
    let mut d = depth.max(1);
    while i < n {
        if b[i] == b'/' && i + 1 < n && b[i + 1] == b'*' {
            d = d.saturating_add(1);
            i += 2;
        } else if b[i] == b'*' && i + 1 < n && b[i + 1] == b'/' {
            i += 2;
            d -= 1;
            if d == 0 {
                return (i, 0);
            }
        } else {
            i += 1;
        }
    }
    (n, d)
}

/// 通常の文字列の本体を `i` から読む。`\` の次の 1 文字は読み飛ばす。戻り値は（終わり、閉じたか）。
fn scan_str(b: &[u8], mut i: usize) -> (usize, bool) {
    let n = b.len();
    while i < n {
        match b[i] {
            b'\\' => {
                i += 2;
                while i < n && (b[i] & 0xC0) == 0x80 {
                    i += 1;
                }
            }
            b'"' => return (i + 1, true),
            _ => i += 1,
        }
    }
    (n, false)
}

/// 生文字列の本体を `i` から読む（`"` の後に `#` が `hashes` 個で閉じる）。戻り値は（終わり、閉じたか）。
fn scan_raw(b: &[u8], mut i: usize, hashes: usize) -> (usize, bool) {
    let n = b.len();
    while i < n {
        if b[i] == b'"' {
            let mut k = 0;
            while k < hashes && i + 1 + k < n && b[i + 1 + k] == b'#' {
                k += 1;
            }
            if k == hashes {
                return (i + 1 + hashes, true);
            }
        }
        i += 1;
    }
    (n, false)
}

/// `q` の `'` から始まる文字リテラルの終わり（排他）。文字リテラルでなければ `None`（ライフタイムなど）。
fn scan_char(b: &[u8], q: usize) -> Option<usize> {
    let n = b.len();
    let c = *b.get(q + 1)?;
    if c == b'\\' {
        // エスケープ：`\` と次の 1 文字を読み飛ばし、`\u{10FFFF}` に足りる範囲で閉じを探す。
        let mut j = q + 2;
        if j >= n {
            return None;
        }
        j += utf8_len(b[j]);
        let lim = (j + 12).min(n);
        while j < lim {
            if b[j] == b'\'' {
                return Some(j + 1);
            }
            j += 1;
        }
        None
    } else {
        let j = q + 1 + utf8_len(c);
        (j < n && b[j] == b'\'').then_some(j + 1)
    }
}

/// 数値の終わり（排他）。`i` は数字。小数点は直後が数字のときだけ含める（A-005）。
fn scan_number(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    let n = b.len();
    let mut j = i;
    if b[j] == b'0' && j + 1 < n && matches!(b[j + 1], b'x' | b'o' | b'b') {
        j += 2;
        while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
            j += 1;
        }
        return j;
    }
    let digits = |mut j: usize| {
        while j < n && (b[j].is_ascii_digit() || b[j] == b'_') {
            j += 1;
        }
        j
    };
    j = digits(j);
    if j + 1 < n && b[j] == b'.' && b[j + 1].is_ascii_digit() {
        j = digits(j + 1);
    }
    if j < n && (b[j] == b'e' || b[j] == b'E') {
        let mut k = j + 1;
        if k < n && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        if k < n && b[k].is_ascii_digit() {
            j = digits(k);
        }
    }
    ident_end(text, j)
}

/// 1 行の解析（純関数）。`text` は改行を含まない行の本文。`out` は空にしてから書く。
///
/// 範囲は昇順・重ならず、文字境界に揃い、`Plain` は出さない。10,000 バイト（[`LEX_LIMIT`]、
/// 文字の途中なら文字の先頭まで）に達したら解析をやめ、残りは終了時の状態の色の範囲にする（A-003）。
/// どの入力でも失敗しない。
pub fn lex_line(text: &str, start: LineState, out: &mut Vec<Span>) -> LineState {
    let mut lim = text.len().min(LEX_LIMIT);
    while !text.is_char_boundary(lim) {
        lim -= 1;
    }
    lex_core(&text[..lim], text.len(), start, out)
}

/// `text`（先頭 `LEX_LIMIT` バイト以内に切り詰め済み）を解析する。`full_len` は元の行の長さ。
fn lex_core(text: &str, full_len: usize, start: LineState, out: &mut Vec<Span>) -> LineState {
    out.clear();
    let b = text.as_bytes();
    let n = b.len();
    let mut state = LineState::Normal;
    let mut i = 0;

    match start {
        LineState::Normal => {}
        LineState::BlockComment { depth } => {
            let (end, d) = scan_block(b, 0, depth);
            push(out, 0, end, TokenKind::Comment);
            i = end;
            state = if d == 0 {
                LineState::Normal
            } else {
                LineState::BlockComment { depth: d }
            };
        }
        LineState::Str { kind } => {
            let (end, closed) = scan_str(b, 0);
            push(out, 0, end, TokenKind::String);
            i = end;
            if !closed {
                state = LineState::Str { kind };
            }
        }
        LineState::RawStr { kind, hashes } => {
            let (end, closed) = scan_raw(b, 0, hashes as usize);
            push(out, 0, end, TokenKind::String);
            i = end;
            if !closed {
                state = LineState::RawStr { kind, hashes };
            }
        }
    }

    while i < n {
        let c = b[i];
        if c == b'/' {
            match b.get(i + 1) {
                Some(b'/') => {
                    push(out, i, n, TokenKind::Comment);
                    i = n;
                }
                Some(b'*') => {
                    let (end, d) = scan_block(b, i + 2, 1);
                    push(out, i, end, TokenKind::Comment);
                    i = end;
                    if d > 0 {
                        state = LineState::BlockComment { depth: d };
                    }
                }
                _ => i += 1,
            }
            continue;
        }
        if c == b'"' {
            let (end, closed) = scan_str(b, i + 1);
            push(out, i, end, TokenKind::String);
            i = end;
            if !closed {
                state = LineState::Str {
                    kind: StrKind::Plain,
                };
            }
            continue;
        }
        if c == b'\'' {
            if let Some(end) = scan_char(b, i) {
                push(out, i, end, TokenKind::Char);
                i = end;
            } else {
                // ライフタイム・ラベル：`'` と続く識別子は Plain（キーワードにしない）。
                i += 1;
                if ident_start(text, i) {
                    i = ident_end(text, i);
                }
            }
            continue;
        }
        if c.is_ascii_digit() {
            let end = scan_number(text, i);
            push(out, i, end, TokenKind::Number);
            i = end;
            continue;
        }
        if ident_start(text, i) {
            // 文字列・文字の接頭辞（`b"` `c"` `b'` `r#"` `br#"` `cr#"`）と生識別子（`r#fn`）。
            let c1 = b.get(i + 1).copied();
            let mut kind = StrKind::Plain;
            let mut raw_at = (c == b'r').then_some(i);
            if c == b'b' || c == b'c' {
                kind = if c == b'b' { StrKind::Byte } else { StrKind::C };
                if c1 == Some(b'"') {
                    let (end, closed) = scan_str(b, i + 2);
                    push(out, i, end, TokenKind::String);
                    i = end;
                    if !closed {
                        state = LineState::Str { kind };
                    }
                    continue;
                }
                if c == b'b'
                    && c1 == Some(b'\'')
                    && let Some(end) = scan_char(b, i + 1)
                {
                    push(out, i, end, TokenKind::Char);
                    i = end;
                    continue;
                }
                if c1 == Some(b'r') {
                    raw_at = Some(i + 1);
                }
            }
            if let Some(r) = raw_at {
                let mut h = 0;
                while b.get(r + 1 + h) == Some(&b'#') {
                    h += 1;
                }
                if b.get(r + 1 + h) == Some(&b'"') {
                    let hashes = h.min(u16::MAX as usize);
                    let (end, closed) = scan_raw(b, r + h + 2, hashes);
                    push(out, i, end, TokenKind::String);
                    i = end;
                    if !closed {
                        state = LineState::RawStr {
                            kind,
                            hashes: hashes as u16,
                        };
                    }
                    continue;
                }
                if c == b'r' && h == 1 && ident_start(text, r + 2) {
                    i = ident_end(text, r + 2);
                    continue;
                }
            }
            let end = ident_end(text, i);
            if is_keyword(&text[i..end]) {
                push(out, i, end, TokenKind::Keyword);
            }
            i = end;
            continue;
        }
        i += utf8_len(c);
    }

    if full_len > n {
        // 打ち切りの後ろ：その時点の状態の色で 1 つの範囲にする（直前の同じ色の範囲とは 1 つにまとめる）。
        let kind = match state {
            LineState::Normal => None,
            LineState::BlockComment { .. } => Some(TokenKind::Comment),
            LineState::Str { .. } | LineState::RawStr { .. } => Some(TokenKind::String),
        };
        if let Some(kind) = kind {
            match out.last_mut() {
                Some(last) if last.kind == kind && (last.start + last.len) as usize == n => {
                    last.len = (full_len - last.start as usize) as u32;
                }
                _ => push(out, n, full_len, kind),
            }
        }
    }
    state
}

/// 解析の予算。行数（テスト用・決定的）か時間（製品）で切る。
///
/// 予算を消費するのは、行の開始状態を求めるために解析した行だけ（要求された行そのものは消費しない）。
/// 時刻の確認は 32 行または 64 KB ごとに 1 回（A-012）。
#[derive(Clone, Debug)]
pub struct Budget {
    deadline: Option<Instant>,
    lines_left: u32,
    since_check: u32,
    bytes_since: usize,
}

impl Budget {
    /// 時間の予算。
    pub fn time(d: Duration) -> Self {
        Budget {
            deadline: Some(Instant::now() + d),
            lines_left: u32::MAX,
            since_check: 0,
            bytes_since: 0,
        }
    }

    /// 行数の予算（解析してよい行数）。
    pub fn lines(n: u32) -> Self {
        Budget {
            deadline: None,
            lines_left: n,
            since_check: 0,
            bytes_since: 0,
        }
    }

    /// 無制限。
    pub fn unlimited() -> Self {
        Budget::lines(u32::MAX)
    }

    /// 1 行ぶんの予算を使う。`false`＝使い切った（その行は解析しない）。
    fn spend_line(&mut self) -> bool {
        if self.lines_left == 0 {
            return false;
        }
        if let Some(dl) = self.deadline {
            self.since_check += 1;
            if self.since_check >= 32 || self.bytes_since >= 64 * 1024 {
                self.since_check = 0;
                self.bytes_since = 0;
                if Instant::now() >= dl {
                    self.lines_left = 0;
                    return false;
                }
            }
        }
        self.lines_left = self.lines_left.saturating_sub(1);
        true
    }

    /// 解析した行のバイト数（時刻確認の間隔用）。
    fn note_bytes(&mut self, n: usize) {
        if self.deadline.is_some() {
            self.bytes_since += n;
        }
    }
}

/// [`Highlighter::settle`] の結果（R-10）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settle {
    /// 変更範囲の後ろの色は変わらない（打ち切れた。または後ろに解析済みの行が無い）。
    Stopped,
    /// この行以降の開始状態が変わった（変更範囲の直後の行）。
    Changed(usize),
    /// 予算切れ・キャッシュの破棄で分からない。
    Unknown,
}

/// 行の本文を（必要なら `scratch` に写して）解析する。10,000 バイトを超える行は先頭だけを読む。
/// 戻り値は（終了状態、行の元の長さ）。
fn lex_buf_line(
    scratch: &mut String,
    buf: &Buffer,
    line: usize,
    st: LineState,
    out: &mut Vec<Span>,
) -> (LineState, usize) {
    let slice = buf.line_text(line);
    let full = slice.len_bytes();
    let slice = if full > LEX_LIMIT {
        let lim = slice.char_to_byte(slice.byte_to_char(LEX_LIMIT));
        slice.byte_slice(..lim)
    } else {
        slice
    };
    let state = match slice.as_str() {
        Some(t) => lex_core(t, full, st, out),
        None => {
            scratch.clear();
            for chunk in slice.chunks() {
                scratch.push_str(chunk);
            }
            lex_core(scratch, full, st, out)
        }
    };
    (state, full)
}

/// 行状態の列がこの数に達して満杯になったら、倍々ではなく文書の残りの行数ぶんを一度に確保する（SC-007）。
const RESERVE_EXACT_FROM: usize = 4096;

/// Rust の行状態キャッシュ（R-02）。
///
/// `start[i]`＝行 i の開始状態。`start[..valid]` は正しい。`start[valid..trusted]` は編集前の値の候補
/// （伝播の打ち切りに使う）。候補を計算した後に変わった行はすべて `dirty_end` より手前にある。
/// `start.len() == trusted`、`valid <= trusted`。解析した最も深い行＋1 までしか伸ばさない。
#[derive(Debug)]
pub struct RustCache {
    start: Vec<LineState>,
    valid: usize,
    trusted: usize,
    dirty_end: usize,
    revision: u64,
    /// 行が rope の複数の塊にまたがるときの写し（再利用）。
    scratch: String,
    /// 開始状態を求めるための解析で捨てる範囲（再利用）。
    tmp: Vec<Span>,
    /// テスト用：解析した行数。
    #[cfg(test)]
    lexed: usize,
}

impl RustCache {
    fn new(revision: u64) -> Self {
        RustCache {
            start: vec![LineState::Normal],
            valid: 1,
            trusted: 1,
            dirty_end: 0,
            revision,
            scratch: String::new(),
            tmp: Vec::new(),
            #[cfg(test)]
            lexed: 0,
        }
    }

    fn reset(&mut self, revision: u64) {
        self.start.clear();
        self.start.push(LineState::Normal);
        self.valid = 1;
        self.trusted = 1;
        self.dirty_end = 0;
        self.revision = revision;
    }

    /// 入口の照合（R-04）。違えば破棄して `true`。
    fn sync(&mut self, buf: &Buffer) -> bool {
        let rev = buf.revision();
        if rev != self.revision {
            self.reset(rev);
            true
        } else {
            false
        }
    }

    fn invalidate(&mut self, first: usize, end: usize, delta: isize, revision: u64) {
        self.revision = revision;
        if first >= self.start.len() {
            return;
        }
        let end = end.max(first + 1);
        if self.valid < self.trusted && first + 1 < self.valid {
            // 解析済みの手前の編集：正しい行（`..valid`）は 1 本の連鎖だが、`valid..trusted` の候補は
            // 別の時点の連鎖で、つながっていない。混ぜると誤って打ち切るので候補を捨てる。
            self.trusted = self.valid;
        }
        self.start.truncate(self.trusted);
        if self.valid >= self.trusted {
            // 穴が無い：全体を候補にして、変更範囲の後ろから打ち切れるようにする。
            self.trusted = self.start.len();
            self.dirty_end = 0;
        }
        let p = first + 1;
        if delta > 0 {
            self.start
                .splice(p..p, std::iter::repeat_n(LineState::Normal, delta as usize));
        } else if delta < 0 {
            let cnt = delta.unsigned_abs().min(self.start.len() - p);
            self.start.drain(p..p + cnt);
        }
        if first < self.dirty_end {
            self.dirty_end = (self.dirty_end as isize + delta).max(0) as usize;
        }
        self.dirty_end = self.dirty_end.max(end);
        self.valid = self.valid.min(first + 1);
        self.trusted = self.start.len();
    }

    /// 行 `target` の開始状態まで求める（`start[..=target]` を正しくする）。予算切れなら `false`。
    fn ensure_start(&mut self, buf: &Buffer, target: usize, budget: &mut Budget) -> bool {
        while self.valid <= target {
            if !budget.spend_line() {
                return false;
            }
            self.step(buf, budget);
        }
        true
    }

    /// 行 `valid - 1` を解析して、次の行の開始状態を 1 つ進める。打ち切れたら `true`。
    fn step(&mut self, buf: &Buffer, budget: &mut Budget) -> bool {
        let k = self.valid - 1;
        let (s, bytes) = lex_buf_line(&mut self.scratch, buf, k, self.start[k], &mut self.tmp);
        #[cfg(test)]
        {
            self.lexed += 1;
        }
        budget.note_bytes(bytes);
        let n = k + 1;
        if n >= self.dirty_end && n < self.trusted && s == self.start[n] {
            self.valid = self.trusted;
            return true;
        }
        if n < self.start.len() {
            self.start[n] = s;
        } else {
            let len = self.start.len();
            if len == self.start.capacity() && len >= RESERVE_EXACT_FROM {
                // 倍々の伸長は古い確保（合計で今の大きさ近く）をヒープに残し PWS を倍にする（SC-007）。
                // 大きな文書の深い行まで進んだら、残りの行数ぶんを一度に確保する
                self.start
                    .reserve_exact((buf.line_count() + 1).saturating_sub(len));
            }
            self.start.push(s);
        }
        self.valid = n + 1;
        if self.valid > self.trusted {
            self.trusted = self.valid;
        }
        false
    }

    fn spans(
        &mut self,
        buf: &Buffer,
        line: usize,
        budget: &mut Budget,
        out: &mut Vec<Span>,
    ) -> bool {
        out.clear();
        self.sync(buf);
        if line >= buf.line_count() {
            return true;
        }
        if !self.ensure_start(buf, line, budget) {
            return false;
        }
        lex_buf_line(&mut self.scratch, buf, line, self.start[line], out);
        #[cfg(test)]
        {
            self.lexed += 1;
        }
        true
    }

    fn advance(&mut self, buf: &Buffer, upto_line: usize, budget: &mut Budget) -> bool {
        self.sync(buf);
        let upto = upto_line.min(buf.line_count() - 1);
        self.ensure_start(buf, upto, budget)
    }

    fn settle(&mut self, buf: &Buffer, budget: &mut Budget) -> Settle {
        if self.sync(buf) {
            return Settle::Unknown;
        }
        let boundary = self.dirty_end;
        if self.valid >= self.trusted || boundary >= self.trusted {
            // 変更範囲の後ろに候補が無い：後ろの行の色は（これまでの解析では）変わらない。
            return Settle::Stopped;
        }
        while self.valid <= boundary {
            if !budget.spend_line() {
                return Settle::Unknown;
            }
            if self.step(buf, budget) {
                return Settle::Stopped;
            }
        }
        Settle::Changed(boundary)
    }
}

/// 1 つのタブの構文ハイライト。`Plain` は状態を持たない。
#[derive(Debug)]
pub enum Highlighter {
    /// 色分けなし。
    Plain,
    /// Rust（拡張子 `.rs`）。
    Rust(RustCache),
}

impl Highlighter {
    /// パスから決める（FR-001、M-008 §4.1）。拡張子が `rs`（ASCII の大文字小文字を区別しない）なら Rust。
    pub fn for_path(path: Option<&Path>, revision: u64) -> Self {
        let is_rs = path
            .and_then(Path::extension)
            .is_some_and(|e| e.eq_ignore_ascii_case("rs"));
        if is_rs {
            Highlighter::Rust(RustCache::new(revision))
        } else {
            Highlighter::Plain
        }
    }

    /// Rust の色分けか。
    pub fn is_rust(&self) -> bool {
        matches!(self, Highlighter::Rust(_))
    }

    /// キャッシュを捨てる（内容の丸ごとの置き換え：FR-016）。
    pub fn reset(&mut self, revision: u64) {
        if let Highlighter::Rust(c) = self {
            c.reset(revision);
        }
    }

    /// 編集の通知。`first..end`＝編集後の変わった行（`EditOutcome::changed`）、`delta`＝`EditOutcome::lines_delta`。
    /// 解析済みの範囲より後ろの編集ならキャッシュは変わらない。
    pub fn invalidate(&mut self, first: usize, end: usize, delta: isize, revision: u64) {
        if let Highlighter::Rust(c) = self {
            c.invalidate(first, end, delta, revision);
        }
    }

    /// 行の色付きの範囲を `out` に入れる。`false`＝予算内に開始状態が求まらない（`out` は空）。
    /// 入口で `buf.revision()` を照合し、違えば `reset` してから行う（R-04）。
    pub fn spans(
        &mut self,
        buf: &Buffer,
        line: usize,
        budget: &mut Budget,
        out: &mut Vec<Span>,
    ) -> bool {
        match self {
            Highlighter::Plain => {
                out.clear();
                true
            }
            Highlighter::Rust(c) => c.spans(buf, line, budget, out),
        }
    }

    /// `upto_line` の開始状態まで求める。`true`＝求まった（途中までの結果はキャッシュに残る）。
    pub fn advance(&mut self, buf: &Buffer, upto_line: usize, budget: &mut Budget) -> bool {
        match self {
            Highlighter::Plain => true,
            Highlighter::Rust(c) => c.advance(buf, upto_line, budget),
        }
    }

    /// `invalidate` の直後に、変わった行と次の行の境界だけを解析する（R-10）。
    pub fn settle(&mut self, buf: &Buffer, budget: &mut Budget) -> Settle {
        match self {
            Highlighter::Plain => Settle::Stopped,
            Highlighter::Rust(c) => c.settle(buf, budget),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Eol;
    use TokenKind::{Char as C, Comment as M, Keyword as K, Number as N, String as S};

    // ---- 字句の表駆動の補助 ----

    const NORMAL: LineState = LineState::Normal;

    fn run(text: &str, st: LineState) -> (Vec<(&str, TokenKind)>, LineState) {
        let mut out = vec![Span {
            start: 99,
            len: 1,
            kind: TokenKind::Number,
        }];
        let end = lex_line(text, st, &mut out);
        let mut prev_end = 0;
        for s in &out {
            assert!(s.len > 0 && s.kind != TokenKind::Plain, "{text:?}");
            assert!(s.start as usize >= prev_end, "ascending {text:?}");
            prev_end = (s.start + s.len) as usize;
        }
        let toks = out
            .iter()
            .map(|s| (&text[s.start as usize..(s.start + s.len) as usize], s.kind))
            .collect();
        (toks, end)
    }

    fn check(id: &str, text: &str, st: LineState, expect: &[(&str, TokenKind)], end: LineState) {
        let (got, e) = run(text, st);
        assert_eq!(got, expect, "{id}: tokens of {text:?}");
        assert_eq!(e, end, "{id}: end state of {text:?}");
    }

    fn norm(id: &str, text: &str, expect: &[(&str, TokenKind)]) {
        check(id, text, NORMAL, expect, NORMAL);
    }

    // ---- P：for_path ----

    fn is_rs(p: Option<&str>) -> bool {
        Highlighter::for_path(p.map(Path::new), 0).is_rust()
    }

    #[test]
    fn p01_none_is_plain() {
        assert!(!is_rs(None));
    }

    #[test]
    fn p02_rs_is_rust() {
        assert!(is_rs(Some(r"C:\a\main.rs")));
    }

    #[test]
    fn p03_case_insensitive() {
        assert!(is_rs(Some(r"C:\a\MAIN.RS")));
        assert!(is_rs(Some("x.Rs")));
    }

    #[test]
    fn p04_other_extensions_are_plain() {
        for p in ["x.txt", "x.rs.txt", "x.rsx", "x", ".rs"] {
            assert!(!is_rs(Some(p)), "{p}");
        }
    }

    #[test]
    fn p05_folder_named_rs_is_plain() {
        assert!(!is_rs(Some(r"C:\a.rs\x.txt")));
    }

    // ---- L：字句 ----

    #[test]
    fn l01_fn_main() {
        norm("L01", "fn main() {}", &[("fn", K)]);
    }

    #[test]
    fn l02_all_keywords() {
        let kws = "as async await break const continue crate dyn else enum extern false fn for gen if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while abstract become box do final macro override priv try typeof unsized virtual yield";
        let (got, end) = run(kws, NORMAL);
        let words: Vec<_> = kws.split(' ').map(|w| (w, K)).collect();
        assert_eq!(got, words, "L02");
        assert_eq!(end, NORMAL);
    }

    #[test]
    fn l03_exact_match_only() {
        norm("L03", "fnord _fn fn_ Fn SELF", &[]);
    }

    #[test]
    fn l04_weak_keywords_are_plain() {
        norm("L04", "union macro_rules raw safe", &[]);
    }

    #[test]
    fn l05_raw_identifier() {
        norm("L05", "r#fn r#match", &[]);
    }

    #[test]
    fn l06_string_escape() {
        norm("L06", r#"let s = "a\"b";"#, &[("let", K), (r#""a\"b""#, S)]);
    }

    #[test]
    fn l07_prefixed_strings() {
        norm(
            "L07",
            r##"b"x" c"y" br"z" cr#"w"#"##,
            &[
                (r#"b"x""#, S),
                (r#"c"y""#, S),
                (r#"br"z""#, S),
                (r##"cr#"w"#"##, S),
            ],
        );
    }

    #[test]
    fn l08_raw_string_hashes() {
        norm("L08", r###"r##"a"#b"##;"###, &[(r###"r##"a"#b"##"###, S)]);
    }

    #[test]
    fn l09_whole_string() {
        norm("L09", r#""{}\n""#, &[(r#""{}\n""#, S)]);
    }

    #[test]
    fn l10_char_literals() {
        norm(
            "L10",
            r"'a' '\n' '\'' '\u{1F600}' b'x' '''",
            &[
                ("'a'", C),
                (r"'\n'", C),
                (r"'\''", C),
                (r"'\u{1F600}'", C),
                ("b'x'", C),
                ("'''", C),
            ],
        );
    }

    #[test]
    fn l11_lifetimes_are_plain() {
        norm("L11", "fn f<'a>(x: &'a str) -> &'static str", &[("fn", K)]);
    }

    #[test]
    fn l12_labels_are_plain() {
        norm(
            "L12",
            "'label: loop { break 'label; }",
            &[("loop", K), ("break", K)],
        );
    }

    #[test]
    fn l13_line_comments() {
        for t in ["// doc", "/// doc", "//! x"] {
            norm("L13", t, &[(t, M)]);
        }
    }

    #[test]
    fn l14_block_comment_in_line() {
        norm("L14", "a /* b */ c", &[("/* b */", M)]);
    }

    #[test]
    fn l15_nested_block_comment() {
        norm("L15", "/* /* */ still */ x", &[("/* /* */ still */", M)]);
    }

    #[test]
    fn l16_numbers() {
        let t = "0xFF_u8 1e10 1.5f32 0b1010 0o7 1_000 2.5E-3";
        let want: Vec<_> = t.split(' ').map(|w| (w, N)).collect();
        norm("L16", t, &want);
    }

    #[test]
    fn l17_ranges_are_not_numbers() {
        norm("L17", "1..2", &[("1", N), ("2", N)]);
        norm("L17", "1..=2", &[("1", N), ("2", N)]);
    }

    #[test]
    fn l18_dot_only_before_digit() {
        norm("L18", "1.foo()", &[("1", N)]);
        norm("L18", "t.0", &[("0", N)]);
        norm("L18", "1.", &[("1", N)]);
    }

    #[test]
    fn l19_words_with_digits_are_plain() {
        norm("L19", "x1 a2b", &[]);
    }

    #[test]
    fn l20_unclosed_string() {
        check(
            "L20",
            "\"abc",
            NORMAL,
            &[("\"abc", S)],
            LineState::Str {
                kind: StrKind::Plain,
            },
        );
    }

    #[test]
    fn l21_unclosed_block_comment() {
        let bc1 = LineState::BlockComment { depth: 1 };
        check("L21", "/* abc", NORMAL, &[("/* abc", M)], bc1);
        check("L21", "/* /* x */", NORMAL, &[("/* /* x */", M)], bc1);
    }

    #[test]
    fn l22_unclosed_raw_string() {
        check(
            "L22",
            "r#\"abc",
            NORMAL,
            &[("r#\"abc", S)],
            LineState::RawStr {
                kind: StrKind::Plain,
                hashes: 1,
            },
        );
        check(
            "L22",
            "br##\"x",
            NORMAL,
            &[("br##\"x", S)],
            LineState::RawStr {
                kind: StrKind::Byte,
                hashes: 2,
            },
        );
    }

    #[test]
    fn l23_control_chars_inside_tokens() {
        norm("L23", "\"\\\0\"", &[("\"\\\0\"", S)]);
        norm("L23", "/*\u{7F}*/", &[("/*\u{7F}*/", M)]);
    }

    #[test]
    fn l24_empty_line_keeps_state() {
        let states = [
            NORMAL,
            LineState::BlockComment { depth: 2 },
            LineState::Str {
                kind: StrKind::Plain,
            },
        ];
        for st in states {
            check("L24", "", st, &[], st);
        }
    }

    #[test]
    fn l25_japanese() {
        norm(
            "L25",
            "日本語 fn 変数 = \"値\";",
            &[("fn", K), ("\"値\"", S)],
        );
    }

    #[test]
    fn l26_char_vs_lifetime_non_ascii() {
        norm("L26", "'あ'", &[("'あ'", C)]);
        norm("L26", "'あ", &[]);
    }

    #[test]
    fn l27_never_fails() {
        norm("L27", "\\", &[]);
        norm("L27", "'", &[]);
        check(
            "L27",
            "\"",
            NORMAL,
            &[("\"", S)],
            LineState::Str {
                kind: StrKind::Plain,
            },
        );
        norm("L27", "r#", &[]);
        norm("L27", "0x", &[("0x", N)]);
        norm("L27", "/", &[]);
        // 途中で終わる各種の入力でも落ちない（全接頭辞・文字境界）。
        let s = "r##\"a\"## b'\\u{1} 'あ\" /* /*\u{1F600} 0x1e+ 1.e \\\u{1F600}";
        for st in [
            NORMAL,
            LineState::BlockComment { depth: u16::MAX },
            LineState::RawStr {
                kind: StrKind::C,
                hashes: u16::MAX,
            },
            LineState::Str {
                kind: StrKind::Byte,
            },
        ] {
            for (i, _) in s.char_indices() {
                run(&s[..i], st);
                run(&s[i..], st);
            }
        }
    }

    #[test]
    fn l28_limit_inside_block_comment() {
        let text = format!("{}/*{}", "a".repeat(9_998), "x".repeat(2_000));
        assert_eq!(text.len(), 12_000);
        let (got, end) = run(&text, NORMAL);
        assert_eq!(end, LineState::BlockComment { depth: 1 });
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, M);
        assert_eq!(got[0].0.len(), 12_000 - 9_998);
    }

    #[test]
    fn l29_nothing_after_limit() {
        let text = format!("{}/*", "a".repeat(10_005));
        let (got, end) = run(&text, NORMAL);
        assert!(got.is_empty());
        assert_eq!(end, NORMAL);
    }

    #[test]
    fn l29b_limit_floors_to_char_boundary() {
        // 9,999 バイトの後に 3 バイト文字：10,000 バイト目は文字の途中。
        let text = format!("\"{}日{}", "a".repeat(9_998), "b".repeat(100));
        let mut out = Vec::new();
        let end = lex_line(&text, NORMAL, &mut out);
        assert_eq!(
            end,
            LineState::Str {
                kind: StrKind::Plain
            }
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].len as usize, text.len());
    }

    #[test]
    fn l30_line_state_is_four_bytes() {
        assert_eq!(std::mem::size_of::<LineState>(), 4);
    }

    /// SC-007：大きな文書の末尾まで解析しても、行状態の確保は行数＋1 ちょうど（倍々の余りと古い確保を残さない）
    #[test]
    fn deep_lex_reserves_exactly_the_remaining_lines() {
        let lines = RESERVE_EXACT_FROM * 3 + 123;
        let text = "let x = 1; // c\n".repeat(lines);
        let buf = Buffer::from_text(&text, Eol::Lf);
        let mut hl = Highlighter::for_path(Some(Path::new("x.rs")), buf.revision());
        assert!(hl.advance(&buf, buf.line_count() - 1, &mut Budget::unlimited()));
        let Highlighter::Rust(c) = &hl else {
            panic!("not rust")
        };
        assert!(c.start.len() >= buf.line_count());
        assert!(
            c.start.capacity() <= buf.line_count() + 1,
            "capacity {} for {} lines",
            c.start.capacity(),
            buf.line_count()
        );
        // 小さな文書は従来どおり（予約しない）
        let small = Buffer::from_text("fn a() {}\n// b\n", Eol::Lf);
        let mut hs = Highlighter::for_path(Some(Path::new("x.rs")), small.revision());
        assert!(hs.advance(&small, small.line_count() - 1, &mut Budget::unlimited()));
    }

    #[test]
    fn l40_string_continues() {
        let st = LineState::Str {
            kind: StrKind::Plain,
        };
        check("L40", "abc\" fn", st, &[("abc\"", S), ("fn", K)], NORMAL);
    }

    #[test]
    fn l41_escape_in_continued_string() {
        let st = LineState::Str {
            kind: StrKind::Plain,
        };
        check("L41", "a\\\" b", st, &[("a\\\" b", S)], st);
    }

    #[test]
    fn l42_nested_comment_closes() {
        check(
            "L42",
            "*/ x */ fn",
            LineState::BlockComment { depth: 2 },
            &[("*/ x */", M), ("fn", K)],
            NORMAL,
        );
    }

    #[test]
    fn l43_comment_stays_open() {
        let st = LineState::BlockComment { depth: 1 };
        check("L43", "/* */", st, &[("/* */", M)], st);
    }

    #[test]
    fn l44_raw_string_needs_all_hashes() {
        check(
            "L44",
            "\"# \"## fn",
            LineState::RawStr {
                kind: StrKind::Plain,
                hashes: 2,
            },
            &[("\"# \"##", S), ("fn", K)],
            NORMAL,
        );
    }

    #[test]
    fn l45_raw_string_closes() {
        check(
            "L45",
            "\"\"#",
            LineState::RawStr {
                kind: StrKind::C,
                hashes: 1,
            },
            &[("\"\"#", S)],
            NORMAL,
        );
    }

    // ---- C：キャッシュ ----

    /// 行ごとに状態をまたぐ内容（コメント・文字列を一定の周期で開閉する）。
    fn base_line(i: usize) -> String {
        match i % 11 {
            3 => format!("/* open {i}"),
            6 => format!("close */ fn f{i}()"),
            8 => format!("let s = \"abc {i}"),
            9 => format!("tail\" ; {i}"),
            _ => format!("let x{i} = f({i}, \"s{i}\"); // c{i}"),
        }
    }

    fn doc(n: usize) -> Buffer {
        let text: Vec<String> = (0..n).map(base_line).collect();
        Buffer::from_text(&text.join("\n"), Eol::Lf)
    }

    fn rust(buf: &Buffer) -> Highlighter {
        Highlighter::for_path(Some(Path::new("a.rs")), buf.revision())
    }

    /// 基準：行 0 から順に `lex_line` を当てた（開始状態の列、行ごとの範囲）。
    fn full_lex(text: &str) -> (Vec<LineState>, Vec<Vec<Span>>) {
        let mut st = NORMAL;
        let (mut states, mut toks) = (Vec::new(), Vec::new());
        for l in text.split('\n') {
            states.push(st);
            let mut out = Vec::new();
            st = lex_line(l, st, &mut out);
            toks.push(out);
        }
        (states, toks)
    }

    fn full_states(buf: &Buffer) -> Vec<LineState> {
        full_lex(&buf.text_range(0..buf.len())).0
    }

    fn cache(h: &Highlighter) -> &RustCache {
        match h {
            Highlighter::Rust(c) => c,
            Highlighter::Plain => panic!("not rust"),
        }
    }

    /// 不変条件と、`valid` までの開始状態が基準と一致することを確かめる。
    fn check_cache(h: &Highlighter, buf: &Buffer, ctx: &str) {
        let c = cache(h);
        let states = full_states(buf);
        assert!(c.valid >= 1 && c.valid <= c.trusted, "{ctx}: valid/trusted");
        assert_eq!(c.start.len(), c.trusted, "{ctx}: len == trusted");
        assert!(c.valid <= states.len(), "{ctx}: valid <= lines");
        assert!(c.start.len() <= states.len(), "{ctx}: len <= lines");
        for i in 0..c.valid {
            assert_eq!(c.start[i], states[i], "{ctx}: start[{i}]");
        }
    }

    /// 全行の範囲が基準と一致する（予算は無制限）。
    fn check_all_lines(h: &mut Highlighter, buf: &Buffer, ctx: &str) {
        let (_, toks) = full_lex(&buf.text_range(0..buf.len()));
        let mut out = Vec::new();
        for (i, want) in toks.iter().enumerate() {
            assert!(h.spans(buf, i, &mut Budget::unlimited(), &mut out), "{ctx}");
            assert_eq!(&out, want, "{ctx}: tokens of line {i}");
        }
        check_cache(h, buf, ctx);
    }

    /// `range` を `text` に置き換える。`EditOutcome` と同じ規則で `invalidate` を呼ぶ（`call` が偽なら呼ばない）。
    fn edit(
        buf: &mut Buffer,
        h: &mut Highlighter,
        range: std::ops::Range<usize>,
        text: &str,
        call: bool,
    ) {
        let old_lines = buf.line_count();
        let at = range.start;
        if range.end > range.start {
            buf.remove(range);
        }
        if !text.is_empty() {
            buf.insert(at, text);
        }
        let first = buf.line_of(at);
        let last = buf.line_of(at + text.len());
        let delta = buf.line_count() as isize - old_lines as isize;
        if call {
            h.invalidate(first, last + 1, delta, buf.revision());
        }
    }

    fn insert_at_line(buf: &mut Buffer, h: &mut Highlighter, line: usize, text: &str) {
        let at = buf.line_start(line);
        edit(buf, h, at..at, text, true);
    }

    fn lines_lexed(h: &Highlighter) -> usize {
        cache(h).lexed
    }

    #[test]
    fn c01_does_not_look_past_the_requested_line() {
        let buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        assert_eq!(cache(&h).start.len(), 51);
        check_cache(&h, &buf, "C01");
    }

    #[test]
    fn c02_block_comment_opened_above() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        insert_at_line(&mut buf, &mut h, 10, "/*");
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        assert!(out.iter().all(|s| s.kind == M) && !out.is_empty());
        check_all_lines(&mut h, &buf, "C02");
        let states = full_states(&buf);
        assert_eq!(states[11], LineState::BlockComment { depth: 1 });
    }

    #[test]
    fn c03_cut_off_after_the_closing_line() {
        // `/*`（行 10）と `*/`（行 21）を続けて入れる。解析の前に 2 つの編集が重なっても、
        // 行 21 の終わりで元の状態に戻り、そこで打ち切れる（R-02。行 10〜21 の 12 行＋行 50 で 13 行）。
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        insert_at_line(&mut buf, &mut h, 10, "/*");
        insert_at_line(&mut buf, &mut h, 21, "*/");
        let before = lines_lexed(&h);
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        let n = lines_lexed(&h) - before;
        assert!(n <= 13, "lexed {n} lines");
        check_all_lines(&mut h, &buf, "C03");
        let (_, toks) = full_lex(&buf.text_range(0..buf.len()));
        assert!(h.spans(&buf, 30, &mut Budget::lines(0), &mut out));
        assert_eq!(out, toks[30]);
    }

    #[test]
    fn c03b_comment_then_close_after_walk() {
        // C02 の後（キャッシュが `/*` の状態で埋まった後）に `*/` を入れても基準と一致する。
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        insert_at_line(&mut buf, &mut h, 10, "/*");
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        insert_at_line(&mut buf, &mut h, 20, "*/");
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        check_all_lines(&mut h, &buf, "C03b");
    }

    #[test]
    fn c04_settle_stops_at_boundary() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        // 行 30 の `fn` の先頭を変える（`let x30 = ...` の `let` を `lex` に）。
        let at = buf.line_start(30);
        edit(&mut buf, &mut h, at..at + 3, "lex", true);
        let before = lines_lexed(&h);
        assert_eq!(h.settle(&buf, &mut Budget::lines(100)), Settle::Stopped);
        assert_eq!(lines_lexed(&h) - before, 1);
        check_cache(&h, &buf, "C04");
        check_all_lines(&mut h, &buf, "C04 all");
    }

    #[test]
    fn c05_settle_reports_changed_line() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        let at = buf.line_start(30);
        edit(&mut buf, &mut h, at..at, "\"", true);
        assert_eq!(h.settle(&buf, &mut Budget::lines(100)), Settle::Changed(31));
        check_cache(&h, &buf, "C05");
        check_all_lines(&mut h, &buf, "C05 all");
    }

    #[test]
    fn c05b_settle_unknown_without_budget() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        let at = buf.line_start(30);
        edit(&mut buf, &mut h, at..at, "\"", true);
        assert_eq!(h.settle(&buf, &mut Budget::lines(0)), Settle::Unknown);
        check_all_lines(&mut h, &buf, "C05b all");
    }

    #[test]
    fn c05c_settle_without_candidates_and_plain() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 10, &mut Budget::unlimited(), &mut out));
        // 解析済みの範囲より後ろの編集：後ろに依存する行は無い。
        let at = buf.line_start(60);
        edit(&mut buf, &mut h, at..at, "\"", true);
        assert_eq!(h.settle(&buf, &mut Budget::lines(100)), Settle::Stopped);
        let mut p = Highlighter::Plain;
        assert_eq!(p.settle(&buf, &mut Budget::lines(0)), Settle::Stopped);
    }

    #[test]
    fn c06_insert_then_delete_then_spans() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 55, &mut Budget::unlimited(), &mut out));
        insert_at_line(&mut buf, &mut h, 5, "x /*\ny\nz\n");
        let a = buf.line_start(40);
        let b = buf.line_start(42);
        edit(&mut buf, &mut h, a..b, "", true);
        assert!(h.spans(&buf, 60, &mut Budget::unlimited(), &mut out));
        check_all_lines(&mut h, &buf, "C06");
    }

    #[test]
    fn c07_no_cut_off_inside_the_changed_range() {
        let mut buf = Buffer::from_text(
            &(0..30)
                .map(|i| format!("l{i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            Eol::Lf,
        );
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 20, &mut Budget::unlimited(), &mut out));
        // 行 5..8 を同じ行数で置き換える。行 5 の終了状態（＝行 6 の開始）は Normal のままだが、
        // 行 6 の `/*` が行 8 の開始状態を変える。
        let a = buf.line_start(5);
        let b = buf.line_end(7);
        edit(&mut buf, &mut h, a..b, "a\n/* x\ny", true);
        assert_eq!(buf.line_count(), 30);
        assert!(h.spans(&buf, 20, &mut Budget::unlimited(), &mut out));
        check_all_lines(&mut h, &buf, "C07");
        assert_eq!(full_states(&buf)[8], LineState::BlockComment { depth: 1 });
    }

    #[test]
    fn c08_missing_invalidate_is_caught_by_revision() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        let at = buf.line_start(10);
        edit(&mut buf, &mut h, at..at, "/*", false);
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        assert_eq!(cache(&h).revision, buf.revision());
        check_all_lines(&mut h, &buf, "C08");
        // settle も同じ（破棄したので `Unknown`）。
        let at = buf.line_start(12);
        edit(&mut buf, &mut h, at..at, "*/", false);
        assert_eq!(h.settle(&buf, &mut Budget::unlimited()), Settle::Unknown);
        check_all_lines(&mut h, &buf, "C08 settle");
    }

    #[test]
    fn c09_reset() {
        let buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 50, &mut Budget::unlimited(), &mut out));
        h.reset(buf.revision());
        let c = cache(&h);
        assert_eq!(c.start, vec![NORMAL]);
        assert_eq!((c.valid, c.trusted, c.dirty_end), (1, 1, 0));
    }

    #[test]
    fn c10_budget_split_across_calls() {
        let text = vec!["let a = 1;"; 200_000].join("\n");
        let buf = Buffer::from_text(&text, Eol::Lf);
        let mut h = rust(&buf);
        let mut out = vec![Span {
            start: 0,
            len: 1,
            kind: K,
        }];
        assert!(!h.spans(&buf, 199_999, &mut Budget::lines(1000), &mut out));
        assert!(out.is_empty());
        let mut done_at = None;
        for call in 2..=200 {
            if h.advance(&buf, 199_999, &mut Budget::lines(1000)) {
                done_at = Some(call);
                break;
            }
        }
        assert_eq!(done_at, Some(200));
        assert!(h.spans(&buf, 199_999, &mut Budget::lines(0), &mut out));
        assert_eq!(out.len(), 2);
        assert_eq!(cache(&h).start.len(), 200_000);
    }

    #[test]
    fn c10b_zero_budget_uses_cached_starts() {
        let buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(!h.spans(&buf, 5, &mut Budget::lines(0), &mut out));
        assert!(h.spans(&buf, 0, &mut Budget::lines(0), &mut out));
        assert!(h.advance(&buf, 20, &mut Budget::unlimited()));
        assert!(h.spans(&buf, 20, &mut Budget::lines(0), &mut out));
        assert!(!h.spans(&buf, 21, &mut Budget::lines(0), &mut out));
        assert!(h.spans(&buf, 21, &mut Budget::lines(1), &mut out));
    }

    #[test]
    fn c10c_time_budget_expires() {
        let text = vec!["let a = 1;"; 100_000].join("\n");
        let buf = Buffer::from_text(&text, Eol::Lf);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        let mut b = Budget::time(Duration::ZERO);
        assert!(!h.spans(&buf, 99_999, &mut b, &mut out));
        let n = cache(&h).valid;
        assert!((2..=40).contains(&n), "valid {n}");
        assert!(h.advance(&buf, 99_999, &mut Budget::unlimited()));
    }

    #[test]
    fn c11_edit_below_analysed_lines_changes_nothing() {
        let mut buf = doc(100);
        let mut h = rust(&buf);
        let mut out = Vec::new();
        assert!(h.spans(&buf, 10, &mut Budget::unlimited(), &mut out));
        let snap = (
            cache(&h).start.clone(),
            cache(&h).valid,
            cache(&h).trusted,
            cache(&h).dirty_end,
        );
        let at = buf.line_start(50);
        edit(&mut buf, &mut h, at..at, "/*\n", true);
        let c = cache(&h);
        assert_eq!((c.start.clone(), c.valid, c.trusted, c.dirty_end), snap);
        assert_eq!(c.revision, buf.revision());
        // 先頭の edit（行 11 以上）も同じ。
        assert!(h.spans(&buf, 10, &mut Budget::unlimited(), &mut out));
        check_all_lines(&mut h, &buf, "C11");
    }

    #[test]
    fn c12_plain_has_no_state() {
        let buf = doc(10);
        let mut h = Highlighter::for_path(None, buf.revision());
        let mut out = vec![Span {
            start: 0,
            len: 1,
            kind: K,
        }];
        assert!(h.spans(&buf, 3, &mut Budget::lines(0), &mut out));
        assert!(out.is_empty());
        assert!(h.advance(&buf, 9, &mut Budget::lines(0)));
        h.invalidate(2, 3, 1, 5);
        h.reset(7);
        assert!(matches!(h, Highlighter::Plain));
        assert!(!h.is_rust());
    }

    // ---- V01：ランダム編集（R-07） ----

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

    const FRAGS: &[&str] = &[
        "/*", "*/", "\"", "r#\"", "\"#", "\n", "\n", "a", "fn", " ", "//", "'", "\\", "b\"",
        "r##\"", "\"##", "0", "日", "x ", "1.5", "'a'", "*/ fn",
    ];

    fn rand_text(rng: &mut Rng, newlines: bool) -> String {
        let mut s = String::new();
        for _ in 0..1 + rng.below(4) {
            let f = FRAGS[rng.below(FRAGS.len())];
            if newlines || f != "\n" {
                s.push_str(f);
            }
        }
        s
    }

    #[test]
    fn v01_random_edits_match_full_relex() {
        let started = Instant::now();
        for seq in 0..1000u64 {
            let seed = 0x9E37_79B9_7F4A_7C15u64 ^ (seq + 1).wrapping_mul(0x2545_F491_4F6C_DD1D);
            let mut rng = Rng(seed);
            let nlines = 15 + rng.below(25);
            let text = (0..nlines)
                .map(|_| rand_text(&mut rng, false))
                .collect::<Vec<_>>()
                .join("\n");
            let mut buf = Buffer::from_text(&text, Eol::Lf);
            let mut h = rust(&buf);
            let mut last: Option<(usize, String, String)> = None;
            let mut out = Vec::new();
            for step in 0..50 {
                let ctx = format!("seed={seed:#x} seq={seq} step={step}");
                let text = buf.text_range(0..buf.len());
                let cuts: Vec<usize> = text
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain([text.len()])
                    .collect();
                let mut lo = cuts[rng.below(cuts.len())];
                let mut hi = lo;
                let mut ins = String::new();
                match rng.below(10) {
                    0..=3 => ins = rand_text(&mut rng, true),
                    4 | 5 => hi = cuts[rng.below(cuts.len())],
                    6 | 7 => {
                        hi = cuts[rng.below(cuts.len())];
                        ins = rand_text(&mut rng, true);
                    }
                    8 if last.is_some() => {
                        let (at, removed, inserted) = last.take().unwrap();
                        if at + inserted.len() <= text.len() && text[at..].starts_with(&inserted) {
                            lo = at;
                            hi = at + inserted.len();
                            ins = removed;
                        }
                    }
                    _ => {
                        // 改行の数が同じ置き換え（行数が変わらない複数行の編集）。
                        hi = cuts[rng.below(cuts.len())];
                        if hi < lo {
                            std::mem::swap(&mut lo, &mut hi);
                        }
                        for c in text[lo..hi].chars() {
                            if c == '\n' {
                                ins.push_str(&rand_text(&mut rng, false));
                                ins.push('\n');
                            }
                        }
                        ins.push_str(&rand_text(&mut rng, false));
                    }
                }
                if hi < lo {
                    std::mem::swap(&mut lo, &mut hi);
                }
                last = Some((lo, text[lo..hi].to_owned(), ins.clone()));
                let call = rng.below(8) != 0;
                edit(&mut buf, &mut h, lo..hi, &ins, call);
                if rng.below(3) == 0 {
                    let mut b = if rng.below(3) == 0 {
                        Budget::unlimited()
                    } else {
                        Budget::lines(rng.below(4) as u32)
                    };
                    h.settle(&buf, &mut b);
                    check_cache(&h, &buf, &format!("{ctx} after settle"));
                }
                let (_, toks) = full_lex(&buf.text_range(0..buf.len()));
                let count = buf.line_count();
                let from = rng.below(count);
                let to = (from + 1 + rng.below(20)).min(count);
                let mut budget = if rng.below(3) == 0 {
                    Budget::unlimited()
                } else {
                    Budget::lines(rng.below(60) as u32)
                };
                for (line, want) in toks.iter().enumerate().take(to).skip(from) {
                    if h.spans(&buf, line, &mut budget, &mut out) {
                        assert_eq!(&out, want, "{ctx}: tokens of line {line}");
                    } else {
                        assert!(out.is_empty(), "{ctx}");
                    }
                }
                if rng.below(4) == 0 {
                    h.advance(&buf, rng.below(count), &mut Budget::unlimited());
                }
                check_cache(&h, &buf, &ctx);
            }
        }
        eprintln!("V01 runtime: {:?}", started.elapsed());
    }

    /// perf の `long_line.rs`（1 行目は 20,001 バイトの文字列、2 行目 `fn x() {}`）：1 行目は 10,000 バイト目で
    /// 文字列の途中なので、閉じの `"` は解析されず、2 行目は文字列の続き（FR-013、A-003）。
    #[test]
    fn long_line_fixture_carries_the_state_at_the_limit() {
        let text = format!("let a = \"{}\";\nfn x() {{}}", "x".repeat(19_990));
        let buf = Buffer::from_text(&text, Eol::Lf);
        let mut hl = Highlighter::for_path(Some(Path::new("long_line.rs")), buf.revision());
        let mut out = Vec::new();
        assert!(hl.spans(&buf, 1, &mut Budget::unlimited(), &mut out));
        assert_eq!(
            out.first().map(|s| (s.start, s.kind)),
            Some((0, TokenKind::String))
        );
    }

    /// 測定（既定では実行しない）：10 MB・約 20 万行の Rust を UI スレッドと同じ手順で解析したときの
    /// 速さ・末尾までの 4 ms の回数・行状態のメモリ（SC-005〜SC-007 の画面を使わない見積もり）。
    /// `cargo test --release -p ulide-core syntax::tests::bench_10mb -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_10mb_offscreen() {
        use std::time::{Duration, Instant};
        let unit = [
            "/// doc comment for the item that follows below",
            "fn f_0(alpha: u32, beta: &str, gamma: &[u8]) -> u64 {",
            "    let s = \"string literal with a format {}\\n\";",
            "    let c = 'x'; let n = 0xFF_u8 + 12_345;",
            "    /* block comment starts here",
            "       and ends here */ let r = r#\"raw\"#;",
            "    if a > 1 { return 2.5e3 as u64; }",
            "    let m = \"multi line string",
            "      continues\"; // trailing comment",
            "}",
        ];
        let mut text = String::with_capacity(10_000_100);
        while text.len() < 10_000_000 {
            for l in unit {
                text.push_str(l);
                text.push('\n');
            }
        }
        text.truncate(10_000_000);
        let buf = Buffer::from_text(&text, Eol::Lf);
        let lines = buf.line_count();
        // 1) 全行を 1 度に（スループット）
        let mut hl = Highlighter::for_path(Some(Path::new("x.rs")), buf.revision());
        let t0 = Instant::now();
        assert!(hl.advance(&buf, lines - 1, &mut Budget::unlimited()));
        let full = t0.elapsed();
        // 2) 末尾へ飛んだ直後：4 ms の回を何回で表示の最下行まで届くか
        let mut hl = Highlighter::for_path(Some(Path::new("x.rs")), buf.revision());
        let (mut rounds, mut worst) = (0u32, Duration::ZERO);
        let t1 = Instant::now();
        loop {
            rounds += 1;
            let r0 = Instant::now();
            let done = hl.advance(&buf, lines - 1, &mut Budget::time(Duration::from_millis(4)));
            worst = worst.max(r0.elapsed());
            if done {
                break;
            }
        }
        let to_end = t1.elapsed();
        // 3) 表示 50 行の spans（解析済みのとき＝入力経路の描画 1 回分）
        let mut out = Vec::new();
        let t2 = Instant::now();
        for i in 0..1000 {
            let line = lines - 50 + (i % 50);
            assert!(hl.spans(
                &buf,
                line,
                &mut Budget::time(Duration::from_millis(4)),
                &mut out
            ));
        }
        let per_paint = t2.elapsed() / 20;
        // 4) 1 文字の編集の後の invalidate → settle（入力経路）
        let mut b2 = buf;
        let mut hl2 = Highlighter::for_path(Some(Path::new("x.rs")), b2.revision());
        assert!(hl2.advance(&b2, 1000, &mut Budget::unlimited()));
        let pos = b2.line_start(500);
        b2.insert(pos, "a");
        let t3 = Instant::now();
        hl2.invalidate(500, 501, 0, b2.revision());
        let st = hl2.settle(&b2, &mut Budget::time(Duration::from_millis(1)));
        let settle = t3.elapsed();
        let state_bytes = match &hl {
            Highlighter::Rust(c) => c.start.capacity() * std::mem::size_of::<LineState>(),
            Highlighter::Plain => 0,
        };
        eprintln!(
            "BENCH 10MB: lines={lines} full_lex={full:?} ({:.0} MB/s) jump_to_end rounds={rounds} total={to_end:?} worst_round={worst:?} paint50={per_paint:?} settle={settle:?} ({st:?}) state_bytes={state_bytes} ({:.2} MB)",
            10.0 / full.as_secs_f64(),
            state_bytes as f64 / 1048576.0
        );
    }
}
