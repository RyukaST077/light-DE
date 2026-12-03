//! width：文字の幅（セル数）。R-08：`unicode-width` ＋ conhost に合わせた小さな上書きの表。
//!
//! ConPTY（conhost）は自分の幅の表でカーソルを動かすので、IDE の格子が食い違うと表示が崩れる。
//! 曖昧幅は 1（狭い）。

use unicode_width::UnicodeWidthChar;

/// 文字のセル数：0（結合・制御）、1、2（全角）。
pub fn cells(c: char) -> u8 {
    // ASCII の印字可能文字（ほとんどすべて）は表を引かない
    if (' '..='~').contains(&c) {
        return 1;
    }
    match c as u32 {
        // 罫線・ブロック（U+2500〜259F）：conhost は 1
        0x2500..=0x259F => 1,
        // 易の卦（U+4DC0〜4DFF）：conhost は 1
        0x4DC0..=0x4DFF => 1,
        // 結合用の半記号（U+FE20〜FE2F）：0
        0xFE20..=0xFE2F => 0,
        _ => c.width().unwrap_or(0).min(2) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GR22：`cells()`。
    #[test]
    fn gr22_cells_table() {
        let table: &[(char, u8, &str)] = &[
            ('a', 1, "ASCII"),
            (' ', 1, "空白"),
            ('~', 1, "ASCII の端"),
            ('あ', 2, "ひらがな"),
            ('漢', 2, "漢字"),
            ('Ａ', 2, "全角英数"),
            ('ｱ', 1, "半角カナ"),
            ('\u{0301}', 0, "結合アクセント"),
            ('\u{200D}', 0, "ZWJ"),
            ('\u{2500}', 1, "罫線 U+2500"),
            ('\u{2502}', 1, "罫線 U+2502"),
            ('\u{259F}', 1, "ブロックの端 U+259F"),
            ('\u{4DC0}', 1, "易の卦 U+4DC0"),
            ('\u{4DFF}', 1, "易の卦の端 U+4DFF"),
            ('\u{FE20}', 0, "結合半記号 U+FE20"),
            ('\u{FE2F}', 0, "結合半記号の端 U+FE2F"),
            ('\u{1F600}', 2, "絵文字"),
            ('\u{00B1}', 1, "曖昧幅 ±"),
            ('\u{00A1}', 1, "曖昧幅 ¡"),
            ('\u{2460}', 1, "曖昧幅 ①"),
            ('\0', 0, "NUL"),
            ('\u{7}', 0, "BEL"),
            ('\n', 0, "LF"),
            ('\u{7f}', 0, "DEL"),
            ('\u{85}', 0, "C1 制御"),
        ];
        for &(c, want, why) in table {
            assert_eq!(cells(c), want, "U+{:04X} {why}", c as u32);
        }
    }
}
