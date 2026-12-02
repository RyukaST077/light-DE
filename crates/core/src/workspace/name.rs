//! 新しい名前の検証（BRL-009、M-011 §4.4、M-24、R-05、A-016）。
//!
//! OS に任せると「重複」「末尾のピリオド」が成功・別の意味になる（`abc.` は `abc` として作られる）ので、
//! 作成・名前変更の前にここで判定する。前後の空白は取り除かない（A-016）。

use crate::search::fold;

/// 名前を受け付けない理由（BRL-009 の判定の順）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameReason {
    /// 空
    Empty,
    /// `\ / : * ? " < > |` または制御文字（U+0000〜001F・U+007F）を含む
    InvalidChar,
    /// 予約名（`CON` `PRN` `AUX` `NUL` `COM1`〜`9` `LPT1`〜`9`。拡張子付きも）
    Reserved,
    /// 末尾がスペースまたはピリオド
    Trailing,
    /// 兄弟と重複（大文字小文字を区別しない）
    Duplicate,
    /// 名前が UTF-16 で 255 を超える、またはフルパスが 32,767 を超える
    TooLong,
}

impl NameReason {
    /// probe・ログ用の名前（名前そのものは含めない：原則 V）。
    pub fn as_str(self) -> &'static str {
        match self {
            NameReason::Empty => "Empty",
            NameReason::InvalidChar => "InvalidChar",
            NameReason::Reserved => "Reserved",
            NameReason::Trailing => "Trailing",
            NameReason::Duplicate => "Duplicate",
            NameReason::TooLong => "TooLong",
        }
    }
}

/// 名前 1 つの UTF-16 の長さの上限。
const NAME_MAX_UTF16: usize = 255;
/// フルパスの UTF-16 の長さの上限。
const PATH_MAX_UTF16: usize = 32_767;

/// 予約名（最初の `.` より前の部分、前後のスペースを除き、大文字小文字を区別しない）。
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_invalid_char(c: char) -> bool {
    matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c < ' ' || c == '\u{7F}'
}

fn eq_fold(a: &str, b: &str) -> bool {
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// 新しい名前を検証する（BRL-009：空 → 使えない文字 → 予約名 → 末尾 → 重複 → 長さ の順で最初の理由）。
///
/// - `siblings`：作成先（名前変更なら親）の読み込み済みの子の名前。
/// - `renaming_from`：名前変更の元の名前。これと `fold` が同じ兄弟は重複に数えない（大文字小文字だけの変更）。
///   完全に同じ名前なら呼び出し側が検証の前に「変更なし」で閉じる（A-002）。
/// - `parent_path_utf16`：親フォルダの表示用のパスの UTF-16 の長さ（`\\?\` を除く）。
pub fn validate(
    siblings: &mut dyn Iterator<Item = &str>,
    name: &str,
    renaming_from: Option<&str>,
    parent_path_utf16: usize,
) -> Result<(), NameReason> {
    if name.is_empty() {
        return Err(NameReason::Empty);
    }
    if name.chars().any(is_invalid_char) {
        return Err(NameReason::InvalidChar);
    }
    let base = name.split('.').next().unwrap_or("").trim_matches(' ');
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(base)) {
        return Err(NameReason::Reserved);
    }
    if name.ends_with([' ', '.']) {
        return Err(NameReason::Trailing);
    }
    for s in siblings {
        if eq_fold(s, name) && !renaming_from.is_some_and(|r| eq_fold(s, r)) {
            return Err(NameReason::Duplicate);
        }
    }
    let len = name.encode_utf16().count();
    if len > NAME_MAX_UTF16 || parent_path_utf16 + 1 + len > PATH_MAX_UTF16 {
        return Err(NameReason::TooLong);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use NameReason::*;

    const SIBLINGS: [&str; 3] = ["main.rs", "src", "Ｒｅａｄｍｅ.md"];

    fn check(name: &str, from: Option<&str>, parent: usize) -> Result<(), NameReason> {
        validate(&mut SIBLINGS.iter().copied(), name, from, parent)
    }

    /// (ID, 名前, renaming_from, parent_path_utf16, 期待)
    type Case = (
        &'static str,
        String,
        Option<&'static str>,
        usize,
        Result<(), NameReason>,
    );

    fn cases() -> Vec<Case> {
        let s = |x: &str| x.to_string();
        let mut v: Vec<Case> = vec![
            ("NV01", s(""), None, 10, Err(Empty)),
            ("NV02", s("a:b"), None, 10, Err(InvalidChar)),
        ];
        for n in [r"a\b", "a/b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b"] {
            v.push(("NV03", s(n), None, 10, Err(InvalidChar)));
        }
        for n in ["a\u{1}b", "a\u{1F}", "a\u{7F}", "\u{0}"] {
            v.push(("NV04", s(n), None, 10, Err(InvalidChar)));
        }
        v.push(("NV05", s("CON"), None, 10, Err(Reserved)));
        v.push(("NV06", s("con.txt"), None, 10, Err(Reserved)));
        for n in ["Lpt9.tar.gz", "com1", "AUX", "nul", "PRN"] {
            v.push(("NV07", s(n), None, 10, Err(Reserved)));
        }
        v.push(("NV08", s(" CON .txt"), None, 10, Err(Reserved)));
        for n in ["COM0", "LPT10", "CONSOLE", "ACON"] {
            v.push(("NV09", s(n), None, 10, Ok(())));
        }
        v.extend([
            ("NV10", s("abc."), None, 10, Err(Trailing)),
            ("NV11", s("abc "), None, 10, Err(Trailing)),
            ("NV12", s(" abc"), None, 10, Ok(())),
            ("NV13", s("Main.rs"), None, 10, Err(Duplicate)),
            ("NV14", s("Main.rs"), Some("main.rs"), 10, Ok(())),
            ("NV15", s("SRC"), None, 10, Err(Duplicate)),
            ("NV16", s("ｒｅａｄｍｅ.md"), None, 10, Err(Duplicate)),
            ("NV16", s("ＲＥＡＤＭＥ.MD"), None, 10, Err(Duplicate)),
            ("NV17", s("src"), Some("main.rs"), 10, Err(Duplicate)),
            ("NV18", "a".repeat(255), None, 10, Ok(())),
            ("NV19", "a".repeat(256), None, 10, Err(TooLong)),
            ("NV20", "𠮷".repeat(128), None, 10, Err(TooLong)),
            ("NV20", "𠮷".repeat(127), None, 10, Ok(())),
            ("NV21", "a".repeat(10), None, 32_757, Err(TooLong)),
            ("NV22", "a".repeat(10), None, 32_756, Ok(())),
            ("NV23", s("a:b."), None, 10, Err(InvalidChar)),
            ("NV24", s("CON."), None, 10, Err(Reserved)),
            ("NV25", s("main.rs."), None, 10, Err(Trailing)),
        ]);
        for n in ["日本語.txt", ".gitignore", "a b.rs"] {
            v.push(("NV26", s(n), None, 10, Ok(())));
        }
        v
    }

    #[test]
    fn nv01_to_nv26_table() {
        for (id, name, from, parent, want) in cases() {
            assert_eq!(check(&name, from, parent), want, "{id}: {name:?}");
        }
    }

    #[test]
    fn nv16_halfwidth_is_not_a_duplicate_of_fullwidth() {
        // 契約の NV16 は `readme.md`（半角）を Duplicate とするが、`search::fold` は全角と半角を同一視しない
        // （単純な大文字小文字の変換だけ。NTFS でも別の名前）。全角の大文字小文字の違いだけが重複になる。
        assert_eq!(check("readme.md", None, 10), Ok(()));
        assert_eq!(check("ｒｅａｄｍｅ.md", None, 10), Err(Duplicate));
    }

    #[test]
    fn reason_names_for_probe() {
        let all = [Empty, InvalidChar, Reserved, Trailing, Duplicate, TooLong];
        let names: Vec<&str> = all.iter().map(|r| r.as_str()).collect();
        assert_eq!(
            names,
            [
                "Empty",
                "InvalidChar",
                "Reserved",
                "Trailing",
                "Duplicate",
                "TooLong"
            ]
        );
    }

    #[test]
    fn empty_siblings_and_rename_to_other_case_of_self() {
        assert_eq!(validate(&mut std::iter::empty(), "x", None, 0), Ok(()));
        // 自分自身の大文字小文字違い（`SRC` → `Src`）は重複にしない
        assert_eq!(check("Src", Some("src"), 10), Ok(()));
    }
}
