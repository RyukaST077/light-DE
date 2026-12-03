//! 貼り付けるテキスト → シェルへ送るバイト列（R-13、contracts/term-core.md §4 の PS01〜PS08）。
//!
//! 改行は CR にそろえ、ブラケットペーストなら `ESC[200~`…`ESC[201~` で囲む。1 MiB 以下。

/// 送るバイト列の上限（囲みを含む）。
pub const PASTE_MAX: usize = 1_048_576;

const START: &[u8] = b"\x1b[200~";
const END: &[u8] = b"\x1b[201~";

/// 貼り付けるテキストを送るバイト列にする。空（または囲みの本文が空）なら空を返す（送らない）。
///
/// - CRLF・LF → CR（CR だけのものはそのまま）。
/// - `bracketed` なら本文の `ESC[201~` を取り除いてから囲む（A-011）。非 bracketed の ESC はそのまま。
/// - 全体を [`PASTE_MAX`] バイト以下に収める（本文を UTF-8 の文字境界で切る）。
pub fn prepare(text: &str, bracketed: bool) -> Vec<u8> {
    let mut body = String::with_capacity(text.len().min(PASTE_MAX + 4));
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                body.push('\r');
            }
            '\n' => body.push('\r'),
            c => body.push(c),
        }
    }
    let limit = if bracketed {
        // 取り除くと新しい `ESC[201~` ができることがあるので、無くなるまで繰り返す。
        while let Some(i) = body.find("\x1b[201~") {
            body.replace_range(i..i + END.len(), "");
        }
        PASTE_MAX - START.len() - END.len()
    } else {
        PASTE_MAX
    };
    if body.len() > limit {
        let mut cut = limit;
        while !body.is_char_boundary(cut) {
            cut -= 1;
        }
        body.truncate(cut);
    }
    if body.is_empty() {
        return Vec::new();
    }
    if !bracketed {
        return body.into_bytes();
    }
    let mut out = Vec::with_capacity(body.len() + START.len() + END.len());
    out.extend_from_slice(START);
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(END);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps01_newlines_to_cr() {
        assert_eq!(prepare("a\r\nb\nc", false), b"a\rb\rc");
        assert_eq!(prepare("a\r\n\r\nb", false), b"a\r\rb");
        assert_eq!(prepare("a\n\nb", true), b"\x1b[200~a\r\rb\x1b[201~");
    }

    #[test]
    fn ps02_bracketed() {
        assert_eq!(prepare("x", true), b"\x1b[200~x\x1b[201~");
        assert_eq!(prepare("x", false), b"x");
    }

    #[test]
    fn ps03_strip_end_marker() {
        assert_eq!(prepare("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
        // 取り除いた結果にできる並びも取り除く。
        assert_eq!(prepare("\x1b[2\x1b[201~01~x", true), b"\x1b[200~x\x1b[201~");
        // 非 bracketed では触らない。
        assert_eq!(prepare("a\x1b[201~b", false), b"a\x1b[201~b");
    }

    #[test]
    fn ps04_limit_and_char_boundary() {
        let s = "a".repeat(PASTE_MAX + 10);
        assert_eq!(prepare(&s, false).len(), PASTE_MAX);
        assert_eq!(prepare(&s, true).len(), PASTE_MAX);
        // 3 バイトの文字で境界をまたぐ。
        let s = "あ".repeat(PASTE_MAX / 3 + 10);
        for b in [false, true] {
            let out = prepare(&s, b);
            assert!(out.len() <= PASTE_MAX);
            let body = if b {
                &out[START.len()..out.len() - END.len()]
            } else {
                &out[..]
            };
            assert!(std::str::from_utf8(body).is_ok());
        }
        let s = "x".repeat(PASTE_MAX - 1) + "あ";
        let out = prepare(&s, false);
        assert_eq!(out.len(), PASTE_MAX - 1);
        assert!(std::str::from_utf8(&out).is_ok());
        // ちょうど上限は切らない。
        assert_eq!(prepare(&"a".repeat(PASTE_MAX), false).len(), PASTE_MAX);
        let exact = PASTE_MAX - START.len() - END.len();
        assert_eq!(prepare(&"a".repeat(exact), true).len(), PASTE_MAX);
    }

    #[test]
    fn ps05_empty() {
        assert!(prepare("", false).is_empty());
        assert!(prepare("", true).is_empty());
        assert!(prepare("\x1b[201~", true).is_empty());
    }

    #[test]
    fn ps06_fullwidth_utf8() {
        assert_eq!(prepare("全角あ", false), "全角あ".as_bytes());
        assert_eq!(
            prepare("全角", true),
            [START, "全角".as_bytes(), END].concat()
        );
    }

    #[test]
    fn ps07_esc_kept_when_not_bracketed() {
        assert_eq!(prepare("a\x1b[31mb\x1b", false), b"a\x1b[31mb\x1b");
    }

    #[test]
    fn ps08_lone_cr_kept() {
        assert_eq!(prepare("a\rb", false), b"a\rb");
        assert_eq!(prepare("\r", false), b"\r");
    }
}
