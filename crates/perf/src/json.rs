//! 小さな JSON の読み取り（単位 #15：R-06）。`serde_json` を使わない。
//!
//! 測定記録（TBL-005）の行、`cargo metadata`・`cargo deny --format json` の出力を読むのに使う。
//! `xtask` からも `#[path]` で同じファイルを使う（二重管理を避ける）。どんな入力でも panic しない。

#![allow(dead_code)] // perf と xtask で使う関数が異なる

/// JSON の値。オブジェクトはキーの出現順を保つ
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

/// 入れ子の上限（再帰によるスタック枯渇を防ぐ）
const MAX_DEPTH: u32 = 64;

impl Json {
    /// オブジェクトのキーの値（最初に現れたもの）
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// `a.b.c` の形でたどる
    pub fn path(&self, dotted: &str) -> Option<&Json> {
        dotted.split('.').try_fold(self, |v, k| v.get(k))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }

    /// キーの文字列値（無い・型違いは None）
    pub fn str_of(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Json::as_str)
    }

    /// キーの数値（無い・null・型違いは None）
    pub fn num_of(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Json::as_f64)
    }
}

/// 文書全体を 1 つの値として読む（前後の空白は許す。後ろに余りがあれば誤り）
pub fn parse(src: &str) -> Result<Json, String> {
    let mut p = P {
        b: src.as_bytes(),
        pos: 0,
    };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.pos != p.b.len() {
        return Err(format!("trailing data at byte {}", p.pos));
    }
    Ok(v)
}

struct P<'a> {
    b: &'a [u8],
    pos: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while let Some(&c) = self.b.get(self.pos) {
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what} at byte {}", self.pos))
    }

    fn lit(&mut self, word: &[u8], v: Json) -> Result<Json, String> {
        if self.b.get(self.pos..self.pos + word.len()) == Some(word) {
            self.pos += word.len();
            Ok(v)
        } else {
            self.err("invalid literal")
        }
    }

    fn value(&mut self, depth: u32) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return self.err("nesting too deep");
        }
        match self.b.get(self.pos) {
            None => self.err("unexpected end"),
            Some(b'n') => self.lit(b"null", Json::Null),
            Some(b't') => self.lit(b"true", Json::Bool(true)),
            Some(b'f') => self.lit(b"false", Json::Bool(false)),
            Some(b'"') => self.string().map(Json::Str),
            Some(b'[') => {
                self.pos += 1;
                let mut a = Vec::new();
                self.ws();
                if self.b.get(self.pos) == Some(&b']') {
                    self.pos += 1;
                    return Ok(Json::Arr(a));
                }
                loop {
                    self.ws();
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.b.get(self.pos) {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(Json::Arr(a));
                        }
                        _ => return self.err("expected , or ]"),
                    }
                }
            }
            Some(b'{') => {
                self.pos += 1;
                let mut kv = Vec::new();
                self.ws();
                if self.b.get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                    return Ok(Json::Obj(kv));
                }
                loop {
                    self.ws();
                    if self.b.get(self.pos) != Some(&b'"') {
                        return self.err("expected key");
                    }
                    let k = self.string()?;
                    self.ws();
                    if self.b.get(self.pos) != Some(&b':') {
                        return self.err("expected :");
                    }
                    self.pos += 1;
                    self.ws();
                    let v = self.value(depth + 1)?;
                    kv.push((k, v));
                    self.ws();
                    match self.b.get(self.pos) {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(Json::Obj(kv));
                        }
                        _ => return self.err("expected , or }"),
                    }
                }
            }
            Some(c) if *c == b'-' || c.is_ascii_digit() => self.number(),
            Some(_) => self.err("unexpected character"),
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.b.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digits = |p: &mut P| {
            let s = p.pos;
            while p.b.get(p.pos).is_some_and(u8::is_ascii_digit) {
                p.pos += 1;
            }
            p.pos > s
        };
        if !digits(self) {
            return self.err("invalid number");
        }
        if self.b.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if !digits(self) {
                return self.err("invalid number");
            }
        }
        if matches!(self.b.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.b.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !digits(self) {
                return self.err("invalid number");
            }
        }
        // 範囲は ASCII だけなので UTF-8 として必ず正しい
        let s = std::str::from_utf8(&self.b[start..self.pos]).unwrap_or("x");
        s.parse::<f64>()
            .map(Json::Num)
            .or_else(|_| self.err("invalid number"))
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let Some(h) = self.b.get(self.pos..self.pos + 4) else {
            return self.err("short \\u escape");
        };
        let mut v = 0u32;
        for &c in h {
            let d = (c as char).to_digit(16);
            match d {
                Some(d) => v = v * 16 + d,
                None => return self.err("invalid \\u escape"),
            }
        }
        self.pos += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, String> {
        self.pos += 1; // "
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.pos) else {
                return self.err("unterminated string");
            };
            self.pos += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let Some(&e) = self.b.get(self.pos) else {
                        return self.err("unterminated escape");
                    };
                    self.pos += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) {
                                // サロゲートの組
                                if self.b.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                    return self.err("lone surrogate");
                                }
                                self.pos += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return self.err("invalid surrogate");
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            match char::from_u32(cp) {
                                Some(c) => c,
                                None => return self.err("invalid code point"),
                            }
                        }
                        _ => return self.err("invalid escape"),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                c if c < 0x20 => return self.err("control character in string"),
                c => out.push(c),
            }
        }
        // 入力は &str なので、エスケープ以外のバイト列も UTF-8 として正しい
        String::from_utf8(out).or_else(|_| self.err("invalid utf-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // J01：各型
    #[test]
    fn j01_types() {
        let v = parse(r#" {"a":null,"b":true,"c":false,"d":-1.5e2,"e":"x","f":[1,2],"g":{}} "#)
            .unwrap();
        assert!(v.get("a").unwrap().is_null());
        assert_eq!(v.get("b").unwrap().as_bool(), Some(true));
        assert_eq!(v.get("c").unwrap().as_bool(), Some(false));
        assert_eq!(v.num_of("d"), Some(-150.0));
        assert_eq!(v.str_of("e"), Some("x"));
        assert_eq!(v.get("f").unwrap().as_arr().unwrap().len(), 2);
        assert_eq!(v.get("g"), Some(&Json::Obj(vec![])));
        assert_eq!(parse("[]").unwrap(), Json::Arr(vec![]));
        assert_eq!(parse("0").unwrap(), Json::Num(0.0));
    }

    // J02：エスケープ・サロゲート・日本語
    #[test]
    fn j02_escapes() {
        let v = parse(r#""a\"b\\c\/\n\té😀日本""#).unwrap();
        assert_eq!(v.as_str(), Some("a\"b\\c/\n\té😀日本"));
        assert!(parse(r#""\ud83d""#).is_err());
        assert!(parse(r#""\ud83dx""#).is_err());
        assert!(parse(r#""\q""#).is_err());
        assert!(parse("\"a\nb\"").is_err());
    }

    // J03：入れ子の上限
    #[test]
    fn j03_depth() {
        let ok = format!("{}{}", "[".repeat(60), "]".repeat(60));
        assert!(parse(&ok).is_ok());
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert!(parse(&deep).is_err());
    }

    // J04：不正な入力で panic しない
    #[test]
    fn j04_garbage_does_not_panic() {
        for s in [
            "",
            "{",
            "}",
            "[1,",
            "{\"a\"",
            "{\"a\":}",
            "tru",
            "-",
            "1.",
            "1e",
            "\"",
            "\"\\u12",
            "[1 2]",
            "{\"a\":1,}",
            "nul",
            "1 2",
            "\u{feff}{}",
        ] {
            assert!(parse(s).is_err(), "{s:?}");
        }
    }

    // J05：path・str_of の型違い
    #[test]
    fn j05_path() {
        let v = parse(r#"{"verdict":{"overall":"pass","baseline_id":null}}"#).unwrap();
        assert_eq!(
            v.path("verdict.overall").and_then(Json::as_str),
            Some("pass")
        );
        assert!(v.path("verdict.baseline_id").unwrap().is_null());
        assert_eq!(v.path("verdict.none"), None);
        assert_eq!(v.str_of("verdict"), None);
        assert_eq!(v.num_of("verdict"), None);
    }

    // J06：キーの順序を保つ・重複は最初を返す
    #[test]
    fn j06_order() {
        let v = parse(r#"{"b":1,"a":2,"b":3}"#).unwrap();
        match &v {
            Json::Obj(kv) => assert_eq!(kv[0].0, "b"),
            _ => panic!(),
        }
        assert_eq!(v.num_of("b"), Some(1.0));
    }
}
