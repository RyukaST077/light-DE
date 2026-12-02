//! 並び順（自然順、S-15、R-04）。
//!
//! 左から比べ、ASCII 数字の並び同士は「先頭の 0 を除いた桁数 → 数字列 → 先頭の 0 の数」、それ以外の文字は
//! `search::fold` 後の文字コードで比べる。全部同じなら元の文字列の順（O02：違う文字列は Equal にならない）。

use std::cmp::Ordering;

use ulide_platform::fs::DirEntry;

use crate::search::fold;

/// 先頭から続く ASCII 数字の並びの長さ（バイト）。
fn digit_run(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

/// 数字の並び同士の比較（桁あふれしない）。
fn cmp_runs(a: &str, b: &str) -> Ordering {
    let ta = a.trim_start_matches('0');
    let tb = b.trim_start_matches('0');
    ta.len()
        .cmp(&tb.len())
        .then_with(|| ta.cmp(tb))
        .then_with(|| (a.len() - ta.len()).cmp(&(b.len() - tb.len())))
}

/// 自然順の比較（S-15）。
pub fn cmp(a: &str, b: &str) -> Ordering {
    let (mut ra, mut rb) = (a, b);
    loop {
        let (Some(x), Some(y)) = (ra.chars().next(), rb.chars().next()) else {
            // どちらかが尽きた：短いほうが先。両方尽きたら元の文字列の順
            return match (ra.is_empty(), rb.is_empty()) {
                (true, true) => a.cmp(b),
                (true, false) => Ordering::Less,
                _ => Ordering::Greater,
            };
        };
        let (xd, yd) = (x.is_ascii_digit(), y.is_ascii_digit());
        if xd && yd {
            let (la, lb) = (digit_run(ra), digit_run(rb));
            let o = cmp_runs(&ra[..la], &rb[..lb]);
            if o != Ordering::Equal {
                return o;
            }
            ra = &ra[la..];
            rb = &rb[lb..];
        } else {
            let o = fold(x).cmp(&fold(y));
            if o != Ordering::Equal {
                return o;
            }
            ra = &ra[x.len_utf8()..];
            rb = &rb[y.len_utf8()..];
        }
    }
}

/// 列挙の塊を「フォルダ（リンクのフォルダを含む）が先 → 自然順」に並べる（R-04）。
/// `String` は `name.to_string_lossy()`。キーが全順序なので不安定ソート（追加の確保なし）でよい。
pub fn sort_entries(v: &mut [(DirEntry, String)]) {
    v.sort_unstable_by(|a, b| {
        (!a.0.is_dir)
            .cmp(&!b.0.is_dir)
            .then_with(|| cmp(&a.1, &b.1))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn o01_numbers() {
        assert_eq!(cmp("b2.txt", "b10.txt"), Ordering::Less);
    }
    #[test]
    fn o02_case_only_stable() {
        assert_eq!(cmp("B2", "b2"), Ordering::Less);
        assert_eq!(cmp("b2", "B2"), Ordering::Greater);
        assert_eq!(cmp("b2", "b2"), Ordering::Equal);
    }
    #[test]
    fn o03_case_insensitive() {
        assert_eq!(cmp("a", "B"), Ordering::Less);
    }
    #[test]
    fn o04_more_zeros_later() {
        assert_eq!(cmp("x01", "x1"), Ordering::Greater);
    }
    #[test]
    fn o05_fewer_zeros_first() {
        assert_eq!(cmp("x9", "x009"), Ordering::Less);
    }
    #[test]
    fn o06_prefix_first() {
        assert_eq!(cmp("file", "file1"), Ordering::Less);
    }
    #[test]
    fn o07_length_of_number() {
        assert_eq!(cmp("1000", "999"), Ordering::Greater);
    }
    #[test]
    fn o08_multiple_runs() {
        assert_eq!(cmp("a10b2", "a10b10"), Ordering::Less);
    }
    #[test]
    fn o09_symbol_by_code() {
        assert_eq!(cmp("_a", "a"), Ordering::Less);
    }
    #[test]
    fn o10_non_ascii_then_digits() {
        assert_eq!(cmp("日本2", "日本10"), Ordering::Less);
    }
    #[test]
    fn o11_no_overflow() {
        let a = "9".repeat(99);
        let b = format!("1{}", "0".repeat(99));
        assert_eq!(cmp(&a, &b), Ordering::Less);
        assert_eq!(cmp(&b, &a), Ordering::Greater);
    }
    #[test]
    fn o12_folders_first() {
        let e = |n: &str, d: bool| {
            (
                DirEntry {
                    name: OsString::from(n),
                    is_dir: d,
                    is_reparse: false,
                },
                n.to_string(),
            )
        };
        let mut v = vec![
            e("Zeta", true),
            e("src", true),
            e("b10.txt", false),
            e("a.txt", false),
            e("B2.txt", false),
            e("docs", true),
        ];
        sort_entries(&mut v);
        let names: Vec<&str> = v.iter().map(|x| x.1.as_str()).collect();
        assert_eq!(names, ["docs", "src", "Zeta", "a.txt", "B2.txt", "b10.txt"]);
        // リンクのフォルダもフォルダとして先
        let mut v = vec![e("a.txt", false), {
            let mut l = e("z", true);
            l.0.is_reparse = true;
            l
        }];
        sort_entries(&mut v);
        assert_eq!(v[0].1, "z");
    }

    #[test]
    fn total_order_on_small_random_set() {
        // xorshift で短い文字列を作り、反対称性・推移性・「違う文字列は Equal でない」を確かめる
        let mut s: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let alpha: Vec<char> = "aAbB01_9日 ".chars().collect();
        let mut v: Vec<String> = (0..60)
            .map(|_| {
                let n = (next() % 5) as usize;
                (0..n)
                    .map(|_| alpha[(next() % alpha.len() as u64) as usize])
                    .collect()
            })
            .collect();
        v.sort();
        v.dedup();
        for a in &v {
            for b in &v {
                let ab = cmp(a, b);
                assert_eq!(ab, cmp(b, a).reverse(), "{a:?} {b:?}");
                assert_eq!(ab == Ordering::Equal, a == b, "{a:?} {b:?}");
                for c in &v {
                    if ab == Ordering::Less && cmp(b, c) == Ordering::Less {
                        assert_eq!(cmp(a, c), Ordering::Less, "{a:?} {b:?} {c:?}");
                    }
                }
            }
        }
    }
}
