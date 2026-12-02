//! 時刻の抽象（R-17、M-020 の `Clock`）。std のみ。
//!
//! 暦の計算（1970〜9999 年、UTC）は自前（`chrono` は使わない）。`Clock` は現在時刻と現地時刻の
//! 年月日時分秒だけを返す。`UtcClock` は現地時刻も UTC のまま（テスト用の既定）。
//! 目録の `disk_mtime` は FILETIME（100 ns）を落とさずに往復するため、7 桁の小数の ISO 8601 の
//! 変換（`iso8601_utc_100ns`・`parse_iso8601_utc_100ns`）を持つ。

use std::time::{SystemTime, UNIX_EPOCH};

/// 年月日時分秒（月・日は 1 始まり）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DateParts {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// 時刻の入口（M-020）。
pub trait Clock: Send + Sync {
    /// 現在の UTC（1970-01-01 からのミリ秒）。
    fn now_unix_ms(&self) -> u64;
    /// `unix_ms` の現地時刻（`UtcClock` は UTC のまま）。
    fn local_parts(&self, unix_ms: u64) -> DateParts;
}

/// `SystemTime` と自前の暦の計算だけの `Clock`。現地時刻は UTC。
#[derive(Clone, Copy, Debug, Default)]
pub struct UtcClock;

impl Clock for UtcClock {
    fn now_unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    fn local_parts(&self, unix_ms: u64) -> DateParts {
        utc_parts(unix_ms)
    }
}

const MS_PER_DAY: u64 = 86_400_000;
/// 9999-12-31T23:59:59.999Z（これを超える値は丸める）。
const MAX_UNIX_MS: u64 = 253_402_300_799_999;
/// 1601-01-01 から 1970-01-01 までの 100 ns の数（FILETIME と unix の差）。
const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;
const TICKS_PER_MS: u64 = 10_000;
const TICKS_PER_SEC: u64 = 10_000_000;
/// 1601-01-01 から 1970-01-01 までの秒。
const SECS_1601_TO_1970: i64 = 11_644_473_600;

/// 1970-01-01 からの日数 → (年, 月, 日)。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// (年, 月, 日) → 1970-01-01 からの日数。
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from(if m > 2 { m - 3 } else { m + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(y) => 29,
        _ => 28,
    }
}

/// UTC の年月日時分秒（1970〜9999 年。それより先は 9999-12-31T23:59:59 に丸める）。
pub fn utc_parts(unix_ms: u64) -> DateParts {
    let ms = unix_ms.min(MAX_UNIX_MS);
    let (y, m, d) = civil_from_days((ms / MS_PER_DAY) as i64);
    let sec = (ms % MS_PER_DAY) / 1_000;
    DateParts {
        year: y as u16,
        month: m as u8,
        day: d as u8,
        hour: (sec / 3_600) as u8,
        minute: (sec % 3_600 / 60) as u8,
        second: (sec % 60) as u8,
    }
}

/// FILETIME（100 ns、1601 年起点）→ unix ms。1970 年より前は 0（端数は切り捨て）。
pub fn filetime_to_unix_ms(ft: u64) -> u64 {
    ft.saturating_sub(FILETIME_UNIX_EPOCH) / TICKS_PER_MS
}

/// unix ms → FILETIME（100 ns）。溢れる値は `u64::MAX`。
pub fn unix_ms_to_filetime(unix_ms: u64) -> u64 {
    unix_ms
        .checked_mul(TICKS_PER_MS)
        .and_then(|t| t.checked_add(FILETIME_UNIX_EPOCH))
        .unwrap_or(u64::MAX)
}

/// `"2026-11-27T01:30:12.004Z"`（ミリ秒、UTC）。
pub fn iso8601_utc(unix_ms: u64) -> String {
    let ms = unix_ms.min(MAX_UNIX_MS);
    let p = utc_parts(ms);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        p.year,
        p.month,
        p.day,
        p.hour,
        p.minute,
        p.second,
        ms % 1_000
    )
}

/// `"2026-11-27T01:30:12.0040000Z"`（FILETIME の 100 ns を落とさない 7 桁、UTC）。
/// 1970 年より前の FILETIME は 1970-01-01 に丸める。
pub fn iso8601_utc_100ns(filetime: u64) -> String {
    let unix_ms = filetime_to_unix_ms(filetime);
    let frac = filetime.saturating_sub(FILETIME_UNIX_EPOCH) % TICKS_PER_SEC;
    let p = utc_parts(unix_ms);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}Z",
        p.year, p.month, p.day, p.hour, p.minute, p.second, frac
    )
}

/// ISO 8601 UTC（`YYYY-MM-DDThh:mm:ss.fffZ` または 7 桁の小数）→ (1970 年からの秒, 100 ns の端数)。
/// 暦として正しくなければ `None`。
fn parse_parts(s: &str) -> Option<(i64, u32)> {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| -> Option<u32> {
        let sl = b.get(r)?;
        sl.iter()
            .all(u8::is_ascii_digit)
            .then(|| sl.iter().fold(0u32, |a, &c| a * 10 + u32::from(c - b'0')))
    };
    let frac_len = match b.len() {
        24 => 3,
        28 => 7,
        _ => return None,
    };
    if b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'.'
        || b[b.len() - 1] != b'Z'
    {
        return None;
    }
    let year = i64::from(digits(0..4)?);
    let (mo, d) = (digits(5..7)?, digits(8..10)?);
    let (h, mi, sec) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    let frac = digits(20..20 + frac_len)?;
    if !(1..=12).contains(&mo)
        || d < 1
        || d > days_in_month(year, mo)
        || h > 23
        || mi > 59
        || sec > 59
    {
        return None;
    }
    let ticks = if frac_len == 3 { frac * 10_000 } else { frac };
    let days = days_from_civil(year, mo, d);
    Some((days * 86_400 + i64::from(h * 3_600 + mi * 60 + sec), ticks))
}

/// `iso8601_utc` の逆（小数は 3 桁・7 桁の両方を受け付ける。7 桁はミリ秒に切り捨て）。1970 年より前・
/// 暦として不正な値は `None`。
pub fn parse_iso8601_utc(s: &str) -> Option<u64> {
    let (secs, ticks) = parse_parts(s)?;
    let secs = u64::try_from(secs).ok()?;
    Some(secs * 1_000 + u64::from(ticks) / TICKS_PER_MS)
}

/// `iso8601_utc_100ns` の逆（3 桁・7 桁の両方を受け付ける）→ FILETIME。1601 年より前は `None`。
pub fn parse_iso8601_utc_100ns(s: &str) -> Option<u64> {
    let (secs, ticks) = parse_parts(s)?;
    let secs = u64::try_from(secs + SECS_1601_TO_1970).ok()?;
    secs.checked_mul(TICKS_PER_SEC)?
        .checked_add(u64::from(ticks))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-27T01:30:12.004Z
    const T_2026: u64 = 1_795_743_012_004;

    #[test]
    fn ck01_epoch_is_1970() {
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(parse_iso8601_utc("1970-01-01T00:00:00.000Z"), Some(0));
    }

    #[test]
    fn ck02_roundtrip_2026() {
        let s = iso8601_utc(T_2026);
        assert_eq!(s, "2026-11-27T01:30:12.004Z");
        assert_eq!(parse_iso8601_utc(&s), Some(T_2026));
        for ms in [1, 999, 86_399_999, MAX_UNIX_MS] {
            assert_eq!(parse_iso8601_utc(&iso8601_utc(ms)), Some(ms));
        }
        assert_eq!(iso8601_utc(MAX_UNIX_MS), "9999-12-31T23:59:59.999Z");
        assert_eq!(iso8601_utc(u64::MAX), "9999-12-31T23:59:59.999Z");
    }

    #[test]
    fn ck03_leap_years() {
        assert_eq!(
            parse_iso8601_utc("2028-02-29T12:00:00.000Z"),
            Some(1_835_438_400_000)
        );
        assert_eq!(iso8601_utc(1_835_438_400_000), "2028-02-29T12:00:00.000Z");
        assert_eq!(
            parse_iso8601_utc("2100-03-01T00:00:00.000Z"),
            Some(4_107_542_400_000)
        );
        assert_eq!(iso8601_utc(4_107_542_400_000), "2100-03-01T00:00:00.000Z");
        assert_eq!(
            iso8601_utc(4_107_542_400_000 - 1),
            "2100-02-28T23:59:59.999Z"
        );
        // 2100 はうるう年でない、2000 はうるう年
        assert_eq!(parse_iso8601_utc("2100-02-29T00:00:00.000Z"), None);
        assert!(parse_iso8601_utc("2000-02-29T00:00:00.000Z").is_some());
    }

    #[test]
    fn ck04_invalid_dates_are_none() {
        for s in [
            "2026-13-01T00:00:00.000Z",
            "2026-00-01T00:00:00.000Z",
            "2026-11-31T00:00:00.000Z",
            "2026-11-27T24:00:00.000Z",
            "2026-11-27T00:60:00.000Z",
            "2026-11-27T00:00:60.000Z",
            "2026-11-27T00:00:00.000",
            "2026-11-27 00:00:00.000Z",
            "2026-11-27T00:00:00Z",
            "2026-11-27T00:00:00.00Z",
            "2026-11-27T00:00:00.00000000Z",
            "2026-11-27T00:00:00.00a0000Z",
            "1969-12-31T23:59:59.999Z",
            "",
        ] {
            assert_eq!(parse_iso8601_utc(s), None, "{s}");
        }
        assert_eq!(
            parse_iso8601_utc_100ns("2026-13-01T00:00:00.0000000Z"),
            None
        );
    }

    #[test]
    fn ck05_utc_parts() {
        assert_eq!(
            utc_parts(T_2026),
            DateParts {
                year: 2026,
                month: 11,
                day: 27,
                hour: 1,
                minute: 30,
                second: 12
            }
        );
        assert_eq!(
            utc_parts(0),
            DateParts {
                year: 1970,
                month: 1,
                day: 1,
                ..DateParts::default()
            }
        );
        assert_eq!(UtcClock.local_parts(T_2026), utc_parts(T_2026));
        assert!(UtcClock.now_unix_ms() > T_2026 - 400 * 86_400_000);
    }

    #[test]
    fn ck06_filetime_unix_ms_iso_roundtrip() {
        assert_eq!(filetime_to_unix_ms(FILETIME_UNIX_EPOCH), 0);
        assert_eq!(unix_ms_to_filetime(0), FILETIME_UNIX_EPOCH);
        assert_eq!(filetime_to_unix_ms(unix_ms_to_filetime(T_2026)), T_2026);
        assert_eq!(filetime_to_unix_ms(5), 0);
        // 100 ns の端数ありの FILETIME は 7 桁の ISO で往復する
        let ft = unix_ms_to_filetime(T_2026) + 1_234;
        let s = iso8601_utc_100ns(ft);
        assert_eq!(s, "2026-11-27T01:30:12.0041234Z");
        assert_eq!(parse_iso8601_utc_100ns(&s), Some(ft));
        // ミリ秒の値は 3 桁・7 桁のどちらでも同じ FILETIME
        let ms_ft = unix_ms_to_filetime(T_2026);
        assert_eq!(iso8601_utc_100ns(ms_ft), "2026-11-27T01:30:12.0040000Z");
        assert_eq!(
            parse_iso8601_utc_100ns("2026-11-27T01:30:12.004Z"),
            Some(ms_ft)
        );
        assert_eq!(
            parse_iso8601_utc_100ns("2026-11-27T01:30:12.0040000Z"),
            Some(ms_ft)
        );
        // 7 桁をミリ秒で読むと切り捨て
        assert_eq!(
            parse_iso8601_utc("2026-11-27T01:30:12.0049999Z"),
            Some(T_2026)
        );
    }
}
