//! 統計と 1 行 JSON の手書き出力。

/// 最近傍順位法の順位（1 始まり）：順位 = ceil(p/100 × n)（M-58）。浮動小数点の丸めを避けて整数で計算する
pub fn nearest_rank(n: usize, p_percent: usize) -> usize {
    ((p_percent * n).div_ceil(100)).clamp(1, n.max(1))
}

/// 最近傍順位法のパーセンタイル。空なら None
pub fn percentile(xs: &[f64], p_percent: usize) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    Some(s[nearest_rank(s.len(), p_percent) - 1])
}

/// 中央値（偶数個なら中央 2 つの平均）
pub fn median(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    Some(if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    })
}

/// JSON の文字列リテラル（引用符込み）
pub fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// JSON の数値（小数 2 桁。非有限は null）
pub fn json_num(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.2}")
    } else {
        "null".to_string()
    }
}

pub fn json_bool(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_is_ceil() {
        assert_eq!(nearest_rank(20, 95), 19);
        assert_eq!(nearest_rank(21, 95), 20);
        assert_eq!(nearest_rank(1, 95), 1);
        assert_eq!(nearest_rank(100, 95), 95);
        assert_eq!(nearest_rank(10, 100), 10);
        assert_eq!(nearest_rank(3, 50), 2);
    }

    #[test]
    fn p95_nearest_rank() {
        let xs: Vec<f64> = (1..=20).rev().map(f64::from).collect();
        assert_eq!(percentile(&xs, 95), Some(19.0));
        assert_eq!(percentile(&xs, 100), Some(20.0));
        assert_eq!(percentile(&[7.0], 95), Some(7.0));
        assert_eq!(percentile(&[], 95), None);
    }

    #[test]
    fn median_of_even_and_odd() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), Some(2.5));
        assert_eq!(median(&[]), None);
    }

    #[test]
    fn json_escape() {
        assert_eq!(json_str("a\"b\\c\nd\u{1}"), "\"a\\\"b\\\\c\\nd\\u0001\"");
        assert_eq!(json_str("日本"), "\"日本\"");
    }

    #[test]
    fn json_numbers() {
        assert_eq!(json_num(12.345), "12.35");
        assert_eq!(json_num(f64::NAN), "null");
        assert_eq!(json_bool(true), "true");
    }
}
