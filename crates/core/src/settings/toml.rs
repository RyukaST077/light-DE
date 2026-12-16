//! 設定ファイル用の小さな TOML 1.0 読み取り（R-01）。
//!
//! 外部の `toml` クレートは使わない（バイナリが +216 KB になるため）。キーはドットで連結して
//! ファイルの出現順に返す。インライン表と表の配列は中身を平らにせず `Other` 1 件にまとめる。
//! どんな入力でも panic しない（不正は `SyntaxError`）。

use std::collections::HashSet;
use std::fmt::Write as _;

/// 読み取った値。設定が使わない型は `Other`（"float"・"datetime"・"table"・"array-table"）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Str(String),
    Int(i64),
    Bool(bool),
    Array(Vec<Value>),
    Other(&'static str),
}

/// 構文の誤り。`line` は 1 始まり。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub line: u32,
}

type R<T> = Result<T, SyntaxError>;

/// 値の入れ子の上限（再帰によるスタック枯渇を防ぐ）
const MAX_DEPTH: u32 = 64;

/// TOML を `(ドット連結のキー, 値)` の一覧（出現順）にする。
pub fn parse(src: &str) -> Result<Vec<(String, Value)>, SyntaxError> {
    let mut p = P {
        s: src,
        b: src.as_bytes(),
        pos: 0,
    };
    p.document()
}

/// 基本文字列（引用符つき）として書く。`\`・`"`・制御文字をエスケープする。
pub fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if is_ctl(c) => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// タブ以外の制御文字（文字列・コメントでは不可）
fn is_ctl(c: char) -> bool {
    (c < ' ' && c != '\t') || c == '\x7f'
}

fn is_bare(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

struct P<'a> {
    s: &'a str,
    b: &'a [u8],
    pos: usize,
}

/// 表の定義状況（重複・再定義の検出用）
#[derive(Default)]
struct Seen {
    /// 値を持つキー（完全なキー）
    values: HashSet<String>,
    /// 明示した `[a.b]` の見出し
    tables: HashSet<String>,
    /// `a.b = 1` のドット付きキーが暗黙に作った表
    dotted: HashSet<String>,
    /// `[[t]]` の名前
    arrays: HashSet<String>,
}

impl Seen {
    /// `path` の真の接頭辞（自身を除く）に値のキーがあるか
    fn prefix_is_value(&self, path: &[String]) -> bool {
        (1..path.len()).any(|n| self.values.contains(&path[..n].join(".")))
    }
    /// `path` 自身か、その接頭辞が表の配列か
    fn in_array_table(&self, path: &[String], include_self: bool) -> bool {
        let end = if include_self {
            path.len()
        } else {
            path.len() - 1
        };
        (1..=end).any(|n| self.arrays.contains(&path[..n].join(".")))
    }
}

impl P<'_> {
    fn err<T>(&self) -> R<T> {
        let end = self.pos.min(self.b.len());
        let line = 1 + self.b[..end].iter().filter(|&&c| c == b'\n').count();
        Err(SyntaxError {
            line: u32::try_from(line).unwrap_or(u32::MAX),
        })
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }

    fn cur_char(&self) -> Option<char> {
        self.s.get(self.pos..).and_then(|r| r.chars().next())
    }

    fn starts(&self, pat: &str) -> bool {
        self.b[self.pos..].starts_with(pat.as_bytes())
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    fn at_newline(&self) -> bool {
        self.peek() == Some(b'\n') || self.starts("\r\n")
    }

    fn eat_newline(&mut self) -> bool {
        if self.peek() == Some(b'\n') {
            self.pos += 1;
            true
        } else if self.starts("\r\n") {
            self.pos += 2;
            true
        } else {
            false
        }
    }

    /// `#` から行末まで（改行は残す）。制御文字は不可。
    fn skip_comment(&mut self) -> R<()> {
        while let Some(c) = self.peek() {
            match c {
                b'\n' => break,
                b'\r' if self.starts("\r\n") => break,
                b'\r' => return self.err(),
                c if (c < 0x20 && c != b'\t') || c == 0x7f => return self.err(),
                _ => self.pos += 1,
            }
        }
        Ok(())
    }

    /// 空白・改行・コメント（配列の中）
    fn skip_blank(&mut self) -> R<()> {
        loop {
            self.skip_ws();
            if self.peek() == Some(b'#') {
                self.skip_comment()?;
            } else if !self.eat_newline() {
                return Ok(());
            }
        }
    }

    /// 文の終わり：空白、コメント、改行か終端。
    fn end_of_line(&mut self) -> R<()> {
        self.skip_ws();
        if self.peek() == Some(b'#') {
            self.skip_comment()?;
        }
        if self.peek().is_none() || self.eat_newline() {
            Ok(())
        } else {
            self.err()
        }
    }

    fn document(&mut self) -> R<Vec<(String, Value)>> {
        let mut out: Vec<(String, Value)> = Vec::new();
        let mut seen = Seen::default();
        let mut cur: Vec<String> = Vec::new();
        let mut skip = false;
        loop {
            self.skip_ws();
            match self.peek() {
                None => break,
                Some(b'#') => self.skip_comment()?,
                Some(b'[') => {
                    let array = self.starts("[[");
                    self.pos += if array { 2 } else { 1 };
                    let path = self.key_path()?;
                    self.skip_ws();
                    if !self.starts(if array { "]]" } else { "]" }) {
                        return self.err();
                    }
                    self.pos += if array { 2 } else { 1 };
                    skip = self.header(&path, array, &mut seen, &mut out)?;
                    cur = path;
                    self.end_of_line()?;
                }
                Some(_) if self.eat_newline() => {}
                Some(_) => {
                    let key = self.key_path()?;
                    self.skip_ws();
                    if self.peek() != Some(b'=') {
                        return self.err();
                    }
                    self.pos += 1;
                    self.skip_ws();
                    let v = self.value(0)?;
                    if !skip {
                        let mut full = cur.clone();
                        full.extend(key);
                        if !self.register_key(&full, cur.len(), &mut seen) {
                            return self.err();
                        }
                        out.push((full.join("."), v));
                    }
                    self.end_of_line()?;
                }
            }
        }
        Ok(out)
    }

    /// 見出しの登録。表の配列の中身なら `true`（以降のキーは捨てる）。
    fn header(
        &self,
        path: &[String],
        array: bool,
        seen: &mut Seen,
        out: &mut Vec<(String, Value)>,
    ) -> R<bool> {
        let name = path.join(".");
        if seen.prefix_is_value(path) || seen.values.contains(&name) || seen.dotted.contains(&name)
        {
            return self.err();
        }
        if array {
            if seen.tables.contains(&name) {
                return self.err();
            }
            if seen.arrays.insert(name.clone()) {
                out.push((name, Value::Other("array-table")));
            }
            return Ok(true);
        }
        if seen.arrays.contains(&name) || !seen.tables.insert(name) {
            return self.err();
        }
        Ok(seen.in_array_table(path, false))
    }

    /// キーの登録。重複・表の再定義なら `false`。
    fn register_key(&self, full: &[String], base: usize, seen: &mut Seen) -> bool {
        let name = full.join(".");
        if full.is_empty()
            || seen.prefix_is_value(full)
            || seen.values.contains(&name)
            || seen.tables.contains(&name)
            || seen.dotted.contains(&name)
            || seen.arrays.contains(&name)
        {
            return false;
        }
        for n in base + 1..full.len() {
            seen.dotted.insert(full[..n].join("."));
        }
        seen.values.insert(name);
        true
    }

    /// `a.b."c d"` のようなキーの並び。
    fn key_path(&mut self) -> R<Vec<String>> {
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            let part = match self.peek() {
                Some(b'"') => {
                    self.pos += 1;
                    self.basic_line()?
                }
                Some(b'\'') => {
                    self.pos += 1;
                    self.literal_line()?
                }
                Some(c) if is_bare(c) => {
                    let start = self.pos;
                    while self.peek().is_some_and(is_bare) {
                        self.pos += 1;
                    }
                    self.s[start..self.pos].to_string()
                }
                _ => return self.err(),
            };
            out.push(part);
            self.skip_ws();
            if self.peek() == Some(b'.') {
                self.pos += 1;
            } else {
                return Ok(out);
            }
        }
    }

    fn value(&mut self, depth: u32) -> R<Value> {
        if depth > MAX_DEPTH {
            return self.err();
        }
        match self.peek() {
            None | Some(b'\n' | b'\r') => self.err(),
            Some(b'"') => {
                if self.starts("\"\"\"") {
                    self.pos += 3;
                    self.basic_multi().map(Value::Str)
                } else {
                    self.pos += 1;
                    self.basic_line().map(Value::Str)
                }
            }
            Some(b'\'') => {
                if self.starts("'''") {
                    self.pos += 3;
                    self.literal_multi().map(Value::Str)
                } else {
                    self.pos += 1;
                    self.literal_line().map(Value::Str)
                }
            }
            Some(b'[') => self.array(depth),
            Some(b'{') => self.inline_table(depth),
            Some(_) => self.scalar(),
        }
    }

    fn array(&mut self, depth: u32) -> R<Value> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_blank()?;
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(Value::Array(items));
            }
            items.push(self.value(depth + 1)?);
            self.skip_blank()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {}
                _ => return self.err(),
            }
        }
    }

    fn inline_table(&mut self, depth: u32) -> R<Value> {
        self.pos += 1;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Other("table"));
        }
        let mut keys: Vec<String> = Vec::new();
        loop {
            let k = self.key_path()?.join(".");
            if keys.contains(&k) {
                return self.err();
            }
            keys.push(k);
            self.skip_ws();
            if self.peek() != Some(b'=') {
                return self.err();
            }
            self.pos += 1;
            self.skip_ws();
            self.value(depth + 1)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Other("table"));
                }
                _ => return self.err(),
            }
        }
    }

    // ---- 文字列 ----

    /// 開き引用符の後から。1 行の基本文字列。
    fn basic_line(&mut self) -> R<String> {
        let mut out = String::new();
        loop {
            let Some(c) = self.cur_char() else {
                return self.err();
            };
            match c {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    self.escape(&mut out)?;
                }
                '\n' | '\r' => return self.err(),
                c if is_ctl(c) => return self.err(),
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn literal_line(&mut self) -> R<String> {
        let start = self.pos;
        loop {
            let Some(c) = self.cur_char() else {
                return self.err();
            };
            match c {
                '\'' => {
                    let r = self.s[start..self.pos].to_string();
                    self.pos += 1;
                    return Ok(r);
                }
                '\n' | '\r' => return self.err(),
                c if is_ctl(c) => return self.err(),
                c => self.pos += c.len_utf8(),
            }
        }
    }

    /// `"""` の後から。先頭の改行を除き、行末の `\` は次の非空白まで詰める。
    fn basic_multi(&mut self) -> R<String> {
        let mut out = String::new();
        self.eat_newline();
        loop {
            let Some(c) = self.cur_char() else {
                return self.err();
            };
            match c {
                '"' => {
                    if self.quote_run('"', &mut out)? {
                        return Ok(out);
                    }
                }
                '\\' => {
                    self.pos += 1;
                    let save = self.pos;
                    self.skip_ws();
                    if self.at_newline() {
                        loop {
                            self.skip_ws();
                            if !self.eat_newline() {
                                break;
                            }
                        }
                    } else {
                        self.pos = save;
                        self.escape(&mut out)?;
                    }
                }
                '\r' => {
                    if self.starts("\r\n") {
                        self.pos += 2;
                        out.push('\n');
                    } else {
                        return self.err();
                    }
                }
                '\n' => {
                    self.pos += 1;
                    out.push('\n');
                }
                c if is_ctl(c) => return self.err(),
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn literal_multi(&mut self) -> R<String> {
        let mut out = String::new();
        self.eat_newline();
        loop {
            let Some(c) = self.cur_char() else {
                return self.err();
            };
            match c {
                '\'' => {
                    if self.quote_run('\'', &mut out)? {
                        return Ok(out);
                    }
                }
                '\r' => {
                    if self.starts("\r\n") {
                        self.pos += 2;
                        out.push('\n');
                    } else {
                        return self.err();
                    }
                }
                '\n' => {
                    self.pos += 1;
                    out.push('\n');
                }
                c if is_ctl(c) => return self.err(),
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    /// 複数行文字列の中の引用符の連なり。3 つ以上なら閉じる（`true`。最大 5 つまで）。
    fn quote_run(&mut self, q: char, out: &mut String) -> R<bool> {
        let mut n = 0;
        while self.b.get(self.pos + n).copied() == Some(q as u8) {
            n += 1;
        }
        if n >= 3 {
            if n > 5 {
                return self.err();
            }
            for _ in 0..n - 3 {
                out.push(q);
            }
            self.pos += n;
            Ok(true)
        } else {
            for _ in 0..n {
                out.push(q);
            }
            self.pos += n;
            Ok(false)
        }
    }

    /// `\` の後から。
    fn escape(&mut self, out: &mut String) -> R<()> {
        let Some(c) = self.peek() else {
            return self.err();
        };
        self.pos += 1;
        let ch = match c {
            b'b' => '\x08',
            b't' => '\t',
            b'n' => '\n',
            b'f' => '\x0c',
            b'r' => '\r',
            b'"' => '"',
            b'\\' => '\\',
            b'u' => self.hex_char(4)?,
            b'U' => self.hex_char(8)?,
            _ => return self.err(),
        };
        out.push(ch);
        Ok(())
    }

    fn hex_char(&mut self, n: usize) -> R<char> {
        let Some(h) = self.b.get(self.pos..self.pos + n) else {
            return self.err();
        };
        let mut v: u32 = 0;
        for &d in h {
            let Some(x) = (d as char).to_digit(16) else {
                return self.err();
            };
            v = (v << 4) | x;
        }
        match char::from_u32(v) {
            Some(c) => {
                self.pos += n;
                Ok(c)
            }
            None => self.err(),
        }
    }

    // ---- 数値・真偽・日時 ----

    fn token_end(&self, mut p: usize) -> usize {
        while let Some(&c) = self.b.get(p) {
            if matches!(c, b' ' | b'\t' | b',' | b']' | b'}' | b'#' | b'\n' | b'\r') {
                break;
            }
            p += 1;
        }
        p
    }

    fn scalar(&mut self) -> R<Value> {
        let start = self.pos;
        let mut end = self.token_end(start);
        if end == start {
            return self.err();
        }
        // `1979-05-27 07:32:00`（日付と時刻を空白で区切る形）
        if end - start == 10
            && is_date(&self.b[start..end])
            && self.b.get(end) == Some(&b' ')
            && self.b.get(end + 1).is_some_and(u8::is_ascii_digit)
            && self.b.get(end + 2).is_some_and(u8::is_ascii_digit)
            && self.b.get(end + 3) == Some(&b':')
        {
            end = self.token_end(end + 1);
        }
        let tok = &self.s[start..end];
        match classify(tok) {
            Some(v) => {
                self.pos = end;
                Ok(v)
            }
            None => {
                self.pos = start;
                self.err()
            }
        }
    }
}

fn classify(t: &str) -> Option<Value> {
    if t == "true" {
        return Some(Value::Bool(true));
    }
    if t == "false" {
        return Some(Value::Bool(false));
    }
    if is_datetime(t) {
        return Some(Value::Other("datetime"));
    }
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
    if unsigned == "inf" || unsigned == "nan" {
        return Some(Value::Other("float"));
    }
    let signed = unsigned.len() != t.len();
    if !signed && t.len() > 2 {
        let radix = match &t.as_bytes()[..2] {
            b"0x" => 16,
            b"0o" => 8,
            b"0b" => 2,
            _ => 0,
        };
        if radix != 0 {
            let d = &t[2..];
            if !digits_ok(d, radix, true) {
                return None;
            }
            let clean: String = d.chars().filter(|&c| c != '_').collect();
            return i64::from_str_radix(&clean, radix).ok().map(Value::Int);
        }
    }
    let int_end = unsigned.find(['.', 'e', 'E']).unwrap_or(unsigned.len());
    let (ip, mut rest) = unsigned.split_at(int_end);
    if !digits_ok(ip, 10, false) {
        return None;
    }
    if rest.is_empty() {
        let mut clean: String = ip.chars().filter(|&c| c != '_').collect();
        if t.starts_with('-') {
            clean.insert(0, '-');
        }
        return clean.parse::<i64>().ok().map(Value::Int);
    }
    if let Some(r) = rest.strip_prefix('.') {
        let e = r.find(['e', 'E']).unwrap_or(r.len());
        if !digits_ok(&r[..e], 10, true) {
            return None;
        }
        rest = &r[e..];
    }
    if !rest.is_empty() {
        let exp = rest.strip_prefix(['e', 'E'])?;
        let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if !digits_ok(exp, 10, true) {
            return None;
        }
    }
    Some(Value::Other("float"))
}

/// 数字の並び（`_` は数字の間だけ）。10 進の整数部は先頭の 0 不可。
fn digits_ok(s: &str, radix: u32, allow_leading_zero: bool) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return false;
    }
    let digit = |c: u8| (c as char).is_digit(radix);
    if !digit(b[0]) || !digit(b[b.len() - 1]) {
        return false;
    }
    if !allow_leading_zero && b.len() > 1 && b[0] == b'0' {
        return false;
    }
    b.iter().enumerate().all(|(i, &c)| {
        digit(c) || (c == b'_' && digit(b[i - 1]) && b.get(i + 1).is_some_and(|&n| digit(n)))
    })
}

fn num2(b: &[u8], i: usize) -> Option<u32> {
    let (a, c) = (*b.get(i)?, *b.get(i + 1)?);
    if a.is_ascii_digit() && c.is_ascii_digit() {
        Some(u32::from(a - b'0') * 10 + u32::from(c - b'0'))
    } else {
        None
    }
}

/// `YYYY-MM-DD`
fn is_date(b: &[u8]) -> bool {
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !b[..4].iter().all(u8::is_ascii_digit) {
        return false;
    }
    matches!((num2(b, 5), num2(b, 8)), (Some(1..=12), Some(1..=31)))
}

/// `HH:MM:SS(.fff)?`（`offset` が真なら `Z`・`±HH:MM` も可）
fn is_time(b: &[u8], offset: bool) -> bool {
    if b.len() < 8 || b[2] != b':' || b[5] != b':' {
        return false;
    }
    if !matches!(
        (num2(b, 0), num2(b, 3), num2(b, 6)),
        (Some(0..=23), Some(0..=59), Some(0..=60))
    ) {
        return false;
    }
    let mut r = &b[8..];
    if let Some(f) = r.strip_prefix(b".") {
        let n = f.iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return false;
        }
        r = &f[n..];
    }
    if r.is_empty() {
        return true;
    }
    if !offset {
        return false;
    }
    if r == b"Z" || r == b"z" {
        return true;
    }
    r.len() == 6
        && (r[0] == b'+' || r[0] == b'-')
        && r[3] == b':'
        && matches!((num2(r, 1), num2(r, 4)), (Some(0..=23), Some(0..=59)))
}

fn is_datetime(t: &str) -> bool {
    let b = t.as_bytes();
    if b.len() >= 10 && is_date(&b[..10]) {
        return b.len() == 10 || (matches!(b[10], b'T' | b't' | b' ') && is_time(&b[11..], true));
    }
    is_time(b, false)
}
