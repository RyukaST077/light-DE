//! 行単位の編集コマンドの下ごしらえ（純粋関数）：選択がかかる行の範囲、字下げ単位、コメント記号。

use crate::buffer::Buffer;
use crate::editor::Selection;

/// 字下げの単位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indent {
    /// タブ 1 文字
    Tab,
    /// 空白 n 個
    Spaces(u8),
}

impl Indent {
    /// 挿入する文字列。
    pub fn as_text(&self) -> String {
        match self {
            Indent::Tab => "\t".to_owned(),
            Indent::Spaces(n) => " ".repeat(*n as usize),
        }
    }
}

/// 選択がかかる行の範囲 `(最初の行, 最後の行)`（0 始まり、両端を含む）。
/// 選択が空でなく、終端が行頭（列 0）で、複数行にまたがるときは、終端の行を数えない（VS Code と同じ）。
pub fn line_span(buf: &Buffer, sel: Selection) -> (usize, usize) {
    let r = sel.range();
    let first = buf.line_of(r.start);
    let mut last = buf.line_of(r.end);
    if !sel.is_empty() && last > first && buf.line_start(last) == r.end {
        last -= 1;
    }
    (first, last)
}

/// 先頭の最大 1000 行から字下げの単位を決める。空白で始まる最初の行が決め手
/// （空白 → `Spaces(tab_size)`、タブ → `Tab`）。見つからなければ `Tab`。
pub fn indent_unit(buf: &Buffer, tab_size: u8) -> Indent {
    let n = buf.line_count().min(1000);
    for i in 0..n {
        let line = buf.line_text(i);
        if line.len_bytes() == 0 {
            continue;
        }
        match line.byte(0) {
            b' ' => return Indent::Spaces(tab_size),
            b'\t' => return Indent::Tab,
            _ => {}
        }
    }
    Indent::Tab
}

/// ファイル名（またはパス）から行コメントの記号を返す。拡張子は大文字小文字を区別しない。
pub fn comment_token(path_or_name: &str) -> Option<&'static str> {
    let name = path_or_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path_or_name)
        .to_ascii_lowercase();
    if name == "dockerfile" {
        return Some("#");
    }
    let ext = name.rsplit_once('.')?.1;
    Some(match ext {
        "rs" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "java" | "js" | "mjs" | "ts" | "tsx"
        | "jsx" | "go" | "swift" | "kt" | "kts" | "scala" | "dart" | "zig" | "jsonc" => "//",
        "toml" | "py" | "sh" | "bash" | "ps1" | "psm1" | "yaml" | "yml" | "rb" | "pl" | "r"
        | "cmake" | "gitignore" | "dockerfile" => "#",
        "sql" | "lua" | "hs" => "--",
        "ini" | "asm" => ";",
        "bat" | "cmd" => "REM",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Eol;

    fn buf(s: &str) -> Buffer {
        Buffer::from_text(s, Eol::Lf)
    }

    fn sel(a: usize, h: usize) -> Selection {
        Selection { anchor: a, head: h }
    }

    #[test]
    fn span_caret_and_range() {
        let b = buf("ab\ncd\nef");
        assert_eq!(line_span(&b, sel(1, 1)), (0, 0));
        assert_eq!(line_span(&b, sel(1, 4)), (0, 1));
        assert_eq!(line_span(&b, sel(4, 1)), (0, 1));
        assert_eq!(line_span(&b, sel(8, 8)), (2, 2));
    }

    #[test]
    fn span_excludes_line_when_selection_ends_at_column_zero() {
        let b = buf("ab\ncd\nef");
        assert_eq!(line_span(&b, sel(0, 3)), (0, 0));
        assert_eq!(line_span(&b, sel(0, 6)), (0, 1));
        // 逆向き
        assert_eq!(line_span(&b, sel(6, 0)), (0, 1));
        // 空の選択は行頭でも数える
        assert_eq!(line_span(&b, sel(3, 3)), (1, 1));
        // 同じ行の中（first == last）は引かない
        assert_eq!(line_span(&b, sel(3, 5)), (1, 1));
    }

    #[test]
    fn unit_detection() {
        assert_eq!(indent_unit(&buf("a\n  b\n\tc"), 4), Indent::Spaces(4));
        assert_eq!(indent_unit(&buf("a\n\tb\n  c"), 4), Indent::Tab);
        assert_eq!(indent_unit(&buf("a\nb"), 2), Indent::Tab);
        assert_eq!(indent_unit(&buf(""), 2), Indent::Tab);
        assert_eq!(indent_unit(&buf("a\n b"), 2), Indent::Spaces(2));
    }

    #[test]
    fn unit_scan_is_limited_to_1000_lines() {
        let mut s = "x\n".repeat(1000);
        s.push_str("  y");
        assert_eq!(indent_unit(&buf(&s), 4), Indent::Tab);
        let mut s = "x\n".repeat(999);
        s.push_str("  y");
        assert_eq!(indent_unit(&buf(&s), 4), Indent::Spaces(4));
    }

    #[test]
    fn indent_text() {
        assert_eq!(Indent::Tab.as_text(), "\t");
        assert_eq!(Indent::Spaces(3).as_text(), "   ");
    }

    #[test]
    fn tokens() {
        assert_eq!(comment_token("main.rs"), Some("//"));
        assert_eq!(comment_token("C:\\a\\B.TSX"), Some("//"));
        assert_eq!(comment_token("/x/y/Cargo.toml"), Some("#"));
        assert_eq!(comment_token("run.sh"), Some("#"));
        assert_eq!(comment_token(".gitignore"), Some("#"));
        assert_eq!(comment_token("Dockerfile"), Some("#"));
        assert_eq!(comment_token("/p/dockerfile"), Some("#"));
        assert_eq!(comment_token("a.dockerfile"), Some("#"));
        assert_eq!(comment_token("q.SQL"), Some("--"));
        assert_eq!(comment_token("a.ini"), Some(";"));
        assert_eq!(comment_token("a.bat"), Some("REM"));
        assert_eq!(comment_token("a.CMD"), Some("REM"));
        assert_eq!(comment_token("README.md"), None);
        assert_eq!(comment_token("Makefile"), None);
        assert_eq!(comment_token(""), None);
    }
}
