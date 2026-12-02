//! 目録 manifest.toml の読み書き（R-08、TBL-002）。
//!
//! TOML の部分集合だけを扱う自前の書き出し・読み込み（A-020：`toml` crate は入れない）。
//! 値は文字列（`\\`・`\"`・`\uXXXX`、読み込みは加えて `\n`・`\t`・`\r`）・整数・真偽だけ。
//! 時刻は ISO 8601 UTC。`disk_mtime` は FILETIME（100 ns）を落とさないよう 7 桁の小数で書く。

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::buffer::Eol;

/// 目録の大きさの上限（バイト）。超えたら読まない（TBL-002 §4）。
pub const MANIFEST_LIMIT: usize = 1 << 20;
/// 目録のエントリの上限。これを超えるエントリは読み込みで無効にする（TBL-002 §2.2）。
pub const MAX_ENTRIES: usize = 1000;

/// 目録の全体。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// インスタンス ID（フォルダ名と一致すること）
    pub instance_id: String,
    /// 書いた IDE の版
    pub app_version: String,
    /// 目録の更新日時（UNIX エポックからのミリ秒）
    pub written_at_ms: u64,
    /// 退避エントリ
    pub entries: Vec<SnapshotEntry>,
}

/// 退避エントリ（`[[snapshot]]` 1 件）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotEntry {
    /// タブ ID（1〜2^32−1）
    pub tab_id: u32,
    /// 退避内容のバイト長（BOM を除く）
    pub byte_len: u64,
    /// 退避内容の FNV-1a 64 ビット
    pub fnv1a64: u64,
    /// 元のファイルのパス（新規・パス不明は `None`）
    pub original_path: Option<String>,
    /// 表示名
    pub display_name: String,
    /// BOM の有無
    pub bom: bool,
    /// LF（CR を伴わない）の数（退避時点の内容の集計：A-019）
    pub lf_count: u64,
    /// CRLF の数
    pub crlf_count: u64,
    /// 新しい改行（追加のキー `new_eol`：A-019。古い形式では `None`）
    pub new_eol: Option<Eol>,
    /// 新規作成のタブか
    pub new_file: bool,
    /// 読み取り専用か
    pub read_only: bool,
    /// ディスク上の更新日時（FILETIME の 100 ns。`Baseline.mtime` と同じ単位で、往復しても欠けない）
    pub disk_mtime: Option<u64>,
    /// ディスク上のサイズ
    pub disk_size: Option<u64>,
    /// 退避した日時（UNIX エポックからのミリ秒）
    pub saved_at_ms: u64,
}

/// 目録全体が読めない理由。エントリ単位の不備はエラーにせず無効の件数に数える。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// 大きさが `MANIFEST_LIMIT` を超える
    TooLarge,
    /// 構文が壊れている（1 始まりの行番号）
    Syntax {
        /// 行番号
        line: u32,
    },
    /// ルートの必須のキーが無い
    MissingRoot(&'static str),
    /// `instance_id` がフォルダ名と違う
    IdMismatch,
}

// ---------------------------------------------------------------- 書き出し

/// 目録を TBL-002 §2.4 の形（＋ `new_eol`）に書く。
pub fn write_manifest(m: &Manifest) -> String {
    let mut o = String::with_capacity(160 + m.entries.len() * 380);
    o.push_str("schema_version = 1\ninstance_id = ");
    push_str_lit(&mut o, &m.instance_id);
    o.push_str("\napp_version = ");
    push_str_lit(&mut o, &m.app_version);
    let _ = writeln!(o, "\nwritten_at = \"{}\"", fmt_ms(m.written_at_ms));
    for e in &m.entries {
        let _ = write!(
            o,
            "\n[[snapshot]]\ntab_id = {}\nfile = \"tab-{}.bin\"\nbyte_len = {}\nfnv1a64 = \"{:016x}\"\n",
            e.tab_id, e.tab_id, e.byte_len, e.fnv1a64
        );
        if let Some(p) = &e.original_path {
            o.push_str("original_path = ");
            push_str_lit(&mut o, p);
            o.push('\n');
        }
        o.push_str("display_name = ");
        push_str_lit(&mut o, &e.display_name);
        let _ = write!(
            o,
            "\nbom = {}\nlf_count = {}\ncrlf_count = {}\n",
            e.bom, e.lf_count, e.crlf_count
        );
        if let Some(eol) = e.new_eol {
            let v = if eol == Eol::CrLf { "crlf" } else { "lf" };
            let _ = writeln!(o, "new_eol = \"{v}\"");
        }
        let _ = writeln!(o, "new_file = {}\nread_only = {}", e.new_file, e.read_only);
        if let Some(t) = e.disk_mtime {
            let _ = writeln!(o, "disk_mtime = \"{}\"", fmt_filetime(t, 7));
        }
        if let Some(s) = e.disk_size {
            let _ = writeln!(o, "disk_size = {s}");
        }
        let _ = writeln!(o, "saved_at = \"{}\"", fmt_ms(e.saved_at_ms));
    }
    o
}

/// `"` で囲み、`\`・`"`・制御文字（U+0000〜U+001F、U+007F）をエスケープして足す。
fn push_str_lit(o: &mut String, s: &str) {
    o.push('"');
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(o, "\\u{:04X}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
}

// ---------------------------------------------------------------- 読み込み

/// 値（文字列・整数・真偽。これ以外は `Other`）。
enum Val {
    Str(String),
    Int(i128),
    Bool(bool),
    Other,
}

impl Val {
    fn string(self) -> Option<String> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
    fn uint(&self, max: u64) -> Option<u64> {
        match self {
            Val::Int(n) => u64::try_from(*n).ok().filter(|n| *n <= max),
            _ => None,
        }
    }
    fn boolean(&self) -> Option<bool> {
        match self {
            Val::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Draft {
    tab_id: Option<u32>,
    file: Option<String>,
    byte_len: Option<u64>,
    fnv1a64: Option<u64>,
    original_path: Option<String>,
    display_name: Option<String>,
    bom: Option<bool>,
    lf_count: Option<u64>,
    crlf_count: Option<u64>,
    new_eol: Option<Eol>,
    new_file: Option<bool>,
    read_only: Option<bool>,
    disk_mtime: Option<u64>,
    disk_size: Option<u64>,
    saved_at_ms: Option<u64>,
    /// 型が違う・範囲外の値があった
    bad: bool,
}

fn put<T>(slot: &mut Option<T>, bad: &mut bool, v: Option<T>) {
    match v {
        Some(x) => *slot = Some(x),
        None => *bad = true,
    }
}

impl Draft {
    fn set(&mut self, key: &str, v: Val) {
        let b = &mut self.bad;
        match key {
            "tab_id" => put(
                &mut self.tab_id,
                b,
                v.uint(u64::from(u32::MAX))
                    .filter(|n| *n >= 1)
                    .map(|n| n as u32),
            ),
            "file" => put(&mut self.file, b, v.string()),
            "byte_len" => put(&mut self.byte_len, b, v.uint(u64::MAX)),
            "fnv1a64" => put(
                &mut self.fnv1a64,
                b,
                v.string().and_then(|s| parse_hash(&s)),
            ),
            "original_path" => put(&mut self.original_path, b, v.string()),
            "display_name" => put(&mut self.display_name, b, v.string()),
            "bom" => put(&mut self.bom, b, v.boolean()),
            "lf_count" => put(&mut self.lf_count, b, v.uint(u64::MAX)),
            "crlf_count" => put(&mut self.crlf_count, b, v.uint(u64::MAX)),
            "new_eol" => put(
                &mut self.new_eol,
                b,
                v.string().and_then(|s| match s.as_str() {
                    "lf" => Some(Eol::Lf),
                    "crlf" => Some(Eol::CrLf),
                    _ => None,
                }),
            ),
            "new_file" => put(&mut self.new_file, b, v.boolean()),
            "read_only" => put(&mut self.read_only, b, v.boolean()),
            "disk_mtime" => put(
                &mut self.disk_mtime,
                b,
                v.string().and_then(|s| parse_filetime(&s)),
            ),
            "disk_size" => put(&mut self.disk_size, b, v.uint(u64::MAX)),
            "saved_at" => put(
                &mut self.saved_at_ms,
                b,
                v.string().and_then(|s| parse_ms(&s)),
            ),
            _ => {} // 知らないキーは無視（前方互換）
        }
    }

    /// 必須のキーが揃い、型と範囲が正しければエントリにする。
    fn finish(self) -> Option<SnapshotEntry> {
        if self.bad {
            return None;
        }
        let tab_id = self.tab_id?;
        // 退避内容のファイル名は `tab-<id>.bin` だけ（別のパスを指させない）
        if self.file.is_some_and(|f| f != format!("tab-{tab_id}.bin")) {
            return None;
        }
        Some(SnapshotEntry {
            tab_id,
            byte_len: self.byte_len?,
            fnv1a64: self.fnv1a64?,
            original_path: self.original_path,
            display_name: self.display_name?,
            bom: self.bom.unwrap_or(false),
            lf_count: self.lf_count.unwrap_or(0),
            crlf_count: self.crlf_count.unwrap_or(0),
            new_eol: self.new_eol,
            new_file: self.new_file.unwrap_or(false),
            read_only: self.read_only.unwrap_or(false),
            disk_mtime: self.disk_mtime,
            disk_size: self.disk_size,
            saved_at_ms: self.saved_at_ms?,
        })
    }
}

fn parse_hash(s: &str) -> Option<u64> {
    if s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        u64::from_str_radix(s, 16).ok()
    } else {
        None
    }
}

#[derive(Default)]
struct Acc {
    entries: Vec<SnapshotEntry>,
    invalid: u32,
    /// これまでに見た `[[snapshot]]` の数
    seen_tables: usize,
    ids: HashSet<u32>,
}

impl Acc {
    fn add(&mut self, d: Draft) {
        self.seen_tables += 1;
        let ok = if self.seen_tables > MAX_ENTRIES {
            None
        } else {
            d.finish().filter(|e| self.ids.insert(e.tab_id))
        };
        match ok {
            Some(e) => self.entries.push(e),
            None => self.invalid += 1,
        }
    }
}

enum Section {
    Root,
    Entry(Draft),
    Unknown,
}

/// 目録を読む。返す数は無効だったエントリの件数（W-103 の数に入る）。
pub fn parse_manifest(bytes: &[u8], folder_id: &str) -> Result<(Manifest, u32), ParseError> {
    if bytes.len() > MANIFEST_LIMIT {
        return Err(ParseError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|e| ParseError::Syntax {
        line: 1 + bytes[..e.valid_up_to()]
            .iter()
            .filter(|b| **b == b'\n')
            .count() as u32,
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    let (mut instance_id, mut app_version, mut written_at_ms) = (None, None, None);
    let mut acc = Acc::default();
    let mut section = Section::Root;

    for (i, raw) in text.split('\n').enumerate() {
        let syntax = || ParseError::Syntax { line: i as u32 + 1 };
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let head = line.split('#').next().unwrap_or("").trim_end();
            let next = if head == "[[snapshot]]" {
                Section::Entry(Draft::default())
            } else if head.len() > 2 && head.ends_with(']') {
                Section::Unknown
            } else {
                return Err(syntax());
            };
            if let Section::Entry(d) = std::mem::replace(&mut section, next) {
                acc.add(d);
            }
            continue;
        }
        let key_end = line
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(line.len());
        let (key, rest) = line.split_at(key_end);
        let value = rest.trim_start().strip_prefix('=').ok_or_else(syntax)?;
        if key.is_empty() {
            return Err(syntax());
        }
        let v = parse_value(value.trim_start()).ok_or_else(syntax)?;
        match &mut section {
            Section::Root => match key {
                "instance_id" => instance_id = v.string(),
                "app_version" => app_version = v.string(),
                "written_at" => written_at_ms = v.string().and_then(|s| parse_ms(&s)),
                _ => {}
            },
            Section::Entry(d) => d.set(key, v),
            Section::Unknown => {}
        }
    }
    if let Section::Entry(d) = section {
        acc.add(d);
    }

    let instance_id = instance_id.ok_or(ParseError::MissingRoot("instance_id"))?;
    if instance_id != folder_id {
        return Err(ParseError::IdMismatch);
    }
    let m = Manifest {
        instance_id,
        app_version: app_version.unwrap_or_default(),
        written_at_ms: written_at_ms.unwrap_or(0),
        entries: acc.entries,
    };
    Ok((m, acc.invalid))
}

fn is_int(t: &str) -> bool {
    let d = t.strip_prefix('-').unwrap_or(t);
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
}

/// 値 1 つ（行の `=` の後ろ）。後ろは空白か `#` のコメントだけ許す。構文の誤りは `None`。
fn parse_value(s: &str) -> Option<Val> {
    let rest;
    let val;
    if let Some(body) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut it = body.char_indices();
        let end = loop {
            match it.next()? {
                (i, '"') => break i + 1,
                (_, '\\') => out.push(match it.next()?.1 {
                    '\\' => '\\',
                    '"' => '"',
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'u' => {
                        let mut n = 0u32;
                        for _ in 0..4 {
                            n = n * 16 + it.next()?.1.to_digit(16)?;
                        }
                        char::from_u32(n)?
                    }
                    _ => return None,
                }),
                (_, c) => out.push(c),
            }
        };
        rest = &body[end..];
        val = Val::Str(out);
    } else {
        let end = s
            .find(|c: char| c.is_whitespace() || c == '#')
            .unwrap_or(s.len());
        let (tok, r) = s.split_at(end);
        rest = r;
        val = match tok {
            "" => return None,
            "true" => Val::Bool(true),
            "false" => Val::Bool(false),
            t if is_int(t) => t.parse::<i128>().map_or(Val::Other, Val::Int),
            _ => Val::Other,
        };
    }
    let rest = rest.trim_start();
    (rest.is_empty() || rest.starts_with('#')).then_some(val)
}

// ---------------------------------------------------------------- 時刻（暦の計算だけ）

/// 1601-01-01 → 1970-01-01 の 100 ns 数（FILETIME と UNIX 時刻の差）。
const UNIX_EPOCH_FILETIME: u64 = 116_444_736_000_000_000;
const TICKS_PER_MS: u64 = 10_000;
const TICKS_PER_SEC: u64 = 10_000_000;
const TICKS_PER_DAY: u64 = 864_000_000_000;
/// 1601-01-01 → 1970-01-01 の日数。
const DAYS_1601_TO_1970: i64 = 134_774;

/// 1970-01-01 からの日数 → (年, 月, 日)（Howard Hinnant の civil_from_days）。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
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

/// FILETIME → `YYYY-MM-DDThh:mm:ss.fffZ`（`frac_digits` は 3 か 7）。
fn fmt_filetime(t: u64, frac_digits: u32) -> String {
    let (y, mo, d) = civil_from_days((t / TICKS_PER_DAY) as i64 - DAYS_1601_TO_1970);
    let rem = t % TICKS_PER_DAY;
    let secs = rem / TICKS_PER_SEC;
    let frac = rem % TICKS_PER_SEC;
    let (h, mi, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if frac_digits == 7 {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{frac:07}Z")
    } else {
        format!(
            "{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{:03}Z",
            frac / TICKS_PER_MS
        )
    }
}

/// UNIX ミリ秒 → 3 桁の小数の ISO 8601。
fn fmt_ms(ms: u64) -> String {
    let t = ms
        .saturating_mul(TICKS_PER_MS)
        .saturating_add(UNIX_EPOCH_FILETIME);
    fmt_filetime(t, 3)
}

fn digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `YYYY-MM-DDThh:mm:ss[.f{1,9}]Z` → FILETIME。小数は無くてもよく、8 桁以上は 7 桁に切る。
fn parse_filetime(s: &str) -> Option<u64> {
    let (date, time) = s.strip_suffix('Z')?.split_once('T')?;
    let mut dp = date.split('-');
    let (y, mo, d) = (
        digits(dp.next()?)?,
        digits(dp.next()?)?,
        digits(dp.next()?)?,
    );
    let (hms, frac) = match time.split_once('.') {
        Some((a, f)) if (1..=9).contains(&f.len()) => {
            // 100 ns 単位へ（9 桁 = ns なので 100 で割る）
            (a, digits(f)? * 10u64.pow(9 - f.len() as u32) / 100)
        }
        Some(_) => return None,
        None => (time, 0),
    };
    let mut tp = hms.split(':');
    let (h, mi, sec) = (
        digits(tp.next()?)?,
        digits(tp.next()?)?,
        digits(tp.next()?)?,
    );
    if dp.next().is_some() || tp.next().is_some() || y > 100_000 || h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    let (y, mo, d) = (y as i64, u32::try_from(mo).ok()?, u32::try_from(d).ok()?);
    let days = days_from_civil(y, mo, d);
    if !(1..=12).contains(&mo) || civil_from_days(days) != (y, mo, d) {
        return None; // 存在しない日付
    }
    let days = u64::try_from(days + DAYS_1601_TO_1970).ok()?;
    days.checked_mul(TICKS_PER_DAY)?
        .checked_add((h * 3600 + mi * 60 + sec) * TICKS_PER_SEC + frac)
}

/// ISO 8601 → UNIX ミリ秒（1970 年より前は `None`）。
fn parse_ms(s: &str) -> Option<u64> {
    Some(parse_filetime(s)?.checked_sub(UNIX_EPOCH_FILETIME)? / TICKS_PER_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "20261127T012345Z-12345-9f3a01c2";

    fn ft(s: &str) -> u64 {
        parse_filetime(s).unwrap()
    }

    fn sample_entry() -> SnapshotEntry {
        SnapshotEntry {
            tab_id: 3,
            byte_len: 18234,
            fnv1a64: 0xa1b2_c3d4_e5f6_0718,
            original_path: Some(r"C:\work\proj\src\main.rs".to_owned()),
            display_name: "main.rs".to_owned(),
            bom: false,
            lf_count: 512,
            crlf_count: 0,
            new_eol: Some(Eol::Lf),
            new_file: false,
            read_only: false,
            disk_mtime: Some(ft("2026-11-27T01:20:00.000Z")),
            disk_size: Some(18001),
            saved_at_ms: parse_ms("2026-11-27T01:30:12.001Z").unwrap(),
        }
    }

    fn sample() -> Manifest {
        Manifest {
            instance_id: ID.to_owned(),
            app_version: "0.1.0".to_owned(),
            written_at_ms: parse_ms("2026-11-27T01:30:12.004Z").unwrap(),
            entries: vec![sample_entry()],
        }
    }

    const SAMPLE_TEXT: &str = r#"schema_version = 1
instance_id = "20261127T012345Z-12345-9f3a01c2"
app_version = "0.1.0"
written_at = "2026-11-27T01:30:12.004Z"

[[snapshot]]
tab_id = 3
file = "tab-3.bin"
byte_len = 18234
fnv1a64 = "a1b2c3d4e5f60718"
original_path = "C:\\work\\proj\\src\\main.rs"
display_name = "main.rs"
bom = false
lf_count = 512
crlf_count = 0
new_eol = "lf"
new_file = false
read_only = false
disk_mtime = "2026-11-27T01:20:00.0000000Z"
disk_size = 18001
saved_at = "2026-11-27T01:30:12.001Z"
"#;

    fn root() -> String {
        format!(
            "schema_version = 1\ninstance_id = \"{ID}\"\napp_version = \"0.1.0\"\nwritten_at = \"2026-11-27T01:30:12.004Z\"\n"
        )
    }

    /// 検証用の有効なエントリ 1 件分のテキスト
    fn ent(tab: u32) -> String {
        format!(
            "\n[[snapshot]]\ntab_id = {tab}\nfile = \"tab-{tab}.bin\"\nbyte_len = 10\nfnv1a64 = \"a1b2c3d4e5f60718\"\ndisplay_name = \"t{tab}\"\nbom = false\nlf_count = 1\ncrlf_count = 0\nnew_file = true\nread_only = false\nsaved_at = \"2026-11-27T01:30:12.001Z\"\n"
        )
    }

    fn parse(s: &str) -> Result<(Manifest, u32), ParseError> {
        parse_manifest(s.as_bytes(), ID)
    }

    /// MF01：TBL-002 §2.4 の例と同じ出力（`new_eol` の行が加わる）
    #[test]
    fn mf01_write_matches_example() {
        assert_eq!(write_manifest(&sample()), SAMPLE_TEXT);
    }

    /// MF02：往復
    #[test]
    fn mf02_roundtrip() {
        let (m, invalid) = parse(SAMPLE_TEXT).unwrap();
        assert_eq!(invalid, 0);
        assert_eq!(m, sample());
        assert_eq!(parse(&write_manifest(&m)).unwrap().0, m);
    }

    /// MF03：`"`・`\`・制御文字のエスケープと往復
    #[test]
    fn mf03_escapes() {
        let mut m = sample();
        m.entries[0].original_path = Some("C:\\a\"b\\c.rs".to_owned());
        m.entries[0].display_name = "x\u{7}y\u{7f}z\n".to_owned();
        let text = write_manifest(&m);
        assert!(
            text.contains(r#"original_path = "C:\\a\"b\\c.rs""#),
            "{text}"
        );
        assert!(
            text.contains(r#"display_name = "x\u0007y\u007Fz\u000A""#),
            "{text}"
        );
        assert_eq!(parse(&text).unwrap().0, m);
    }

    /// MF04：新規は `original_path` の行が無く `new_file = true`
    #[test]
    fn mf04_new_file_has_no_path() {
        let mut m = sample();
        m.entries[0].original_path = None;
        m.entries[0].new_file = true;
        m.entries[0].disk_mtime = None;
        m.entries[0].disk_size = None;
        let text = write_manifest(&m);
        assert!(!text.contains("original_path"));
        assert!(!text.contains("disk_mtime"));
        assert!(text.contains("new_file = true"));
        let (back, invalid) = parse(&text).unwrap();
        assert_eq!((back, invalid), (m, 0));
    }

    /// MF05：100 ns の端数を 7 桁で書き、往復で同じ FILETIME
    #[test]
    fn mf05_filetime_fraction_roundtrip() {
        let t = ft("2026-11-27T01:20:00.0000000Z") + 1_234_567;
        let mut m = sample();
        m.entries[0].disk_mtime = Some(t);
        let text = write_manifest(&m);
        assert!(
            text.contains("disk_mtime = \"2026-11-27T01:20:00.1234567Z\""),
            "{text}"
        );
        assert_eq!(parse(&text).unwrap().0.entries[0].disk_mtime, Some(t));
        // 暦の境界
        assert_eq!(fmt_filetime(0, 7), "1601-01-01T00:00:00.0000000Z");
        assert_eq!(
            fmt_filetime(UNIX_EPOCH_FILETIME + 1, 7),
            "1970-01-01T00:00:00.0000001Z"
        );
        assert_eq!(parse_ms("2000-02-29T23:59:59.999Z"), Some(951_868_799_999));
        for t in [
            0,
            1,
            UNIX_EPOCH_FILETIME - 1,
            133_000_000_000_000_001,
            u64::MAX,
        ] {
            assert_eq!(parse_filetime(&fmt_filetime(t, 7)), Some(t), "t={t}");
        }
        assert_eq!(parse_filetime("2026-02-29T00:00:00Z"), None);
        assert_eq!(parse_filetime("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_filetime("2026-11-27T24:00:00Z"), None);
        assert_eq!(parse_filetime("2026-11-27 01:00:00Z"), None);
    }

    /// MF06：3 桁の小数（TBL-002 の例）は 100 ns に直して読む
    #[test]
    fn mf06_three_digit_fraction() {
        let t = ft("2026-11-27T01:20:00.000Z");
        assert_eq!(ft("2026-11-27T01:20:00.004Z"), t + 40_000);
        let text = SAMPLE_TEXT.replace("01:20:00.0000000Z", "01:20:00.000Z");
        assert_eq!(parse(&text).unwrap().0.entries[0].disk_mtime, Some(t));
        assert_eq!(ft("2026-11-27T01:20:00Z"), t);
    }

    /// MF07：1 MiB + 1 バイトは読まない
    #[test]
    fn mf07_too_large() {
        let mut big = root().into_bytes();
        big.resize(MANIFEST_LIMIT + 1, b'#');
        assert_eq!(parse_manifest(&big, ID), Err(ParseError::TooLarge));
        big.truncate(MANIFEST_LIMIT);
        assert!(parse_manifest(&big, ID).is_ok());
    }

    /// MF08：フォルダ名と違う `instance_id`
    #[test]
    fn mf08_id_mismatch() {
        assert_eq!(
            parse_manifest(SAMPLE_TEXT.as_bytes(), "other"),
            Err(ParseError::IdMismatch)
        );
    }

    /// MF09：ルートの `instance_id` が無い
    #[test]
    fn mf09_missing_root() {
        let text = format!("schema_version = 1\napp_version = \"0.1.0\"\n{}", ent(1));
        assert_eq!(parse(&text), Err(ParseError::MissingRoot("instance_id")));
        assert_eq!(parse(""), Err(ParseError::MissingRoot("instance_id")));
    }

    /// MF10：15 桁のハッシュはそのエントリだけ無効
    #[test]
    fn mf10_short_hash() {
        let bad = ent(2).replace("a1b2c3d4e5f60718", "a1b2c3d4e5f6071");
        let (m, invalid) = parse(&(root() + &ent(1) + &bad + &ent(3))).unwrap();
        assert_eq!(invalid, 1);
        assert_eq!(
            m.entries.iter().map(|e| e.tab_id).collect::<Vec<_>>(),
            [1, 3]
        );
    }

    /// MF11：必須の `tab_id` が無い
    #[test]
    fn mf11_missing_required() {
        let bad = ent(2).replace("tab_id = 2\n", "");
        let (m, invalid) = parse(&(root() + &ent(1) + &bad)).unwrap();
        assert_eq!((m.entries.len(), invalid), (1, 1));
        let no_name = ent(2).replace("display_name = \"t2\"\n", "");
        assert_eq!(parse(&(root() + &no_name)).unwrap().1, 1);
    }

    /// MF12：知らないキー・表は無視
    #[test]
    fn mf12_unknown_keys() {
        let text = format!(
            "future = \"x\"\n{}{}",
            root(),
            ent(1).replace("bom = false\n", "bom = false\nextra = 5\nmore = \"s\"\n")
        );
        let (m, invalid) = parse(&text).unwrap();
        assert_eq!((m.entries.len(), invalid), (1, 0));
        let other = format!("{}[other]\nk = 1\n{}", root(), ent(2));
        assert_eq!(parse(&other).unwrap().0.entries.len(), 1);
    }

    /// MF13：コメント・空行・CRLF
    #[test]
    fn mf13_comments_blank_crlf() {
        let text = format!("# header\n\n{}# note\n   \n{}", root(), ent(1)).replace('\n', "\r\n");
        let (m, invalid) = parse(&text).unwrap();
        assert_eq!((m.entries.len(), invalid), (1, 0));
        assert_eq!(m.instance_id, ID);
        let trailing = ent(2).replace("bom = false", "bom = false # 末尾のコメント");
        assert_eq!(parse(&(root() + &trailing)).unwrap().1, 0);
    }

    /// MF14：閉じていない文字列は目録全体の構文エラー（行番号つき）
    #[test]
    fn mf14_unterminated_string() {
        let text = "schema_version = 1\ninstance_id = \"abc\nx = 1\n";
        assert_eq!(parse(text), Err(ParseError::Syntax { line: 2 }));
        assert_eq!(
            parse(&format!("{}[[snapshot\n", root())),
            Err(ParseError::Syntax { line: 5 })
        );
        assert_eq!(
            parse(&format!("{}novalue\n", root())),
            Err(ParseError::Syntax { line: 5 })
        );
        assert_eq!(
            parse_manifest(b"a = \"\xff\"\n", ID),
            Err(ParseError::Syntax { line: 1 })
        );
    }

    /// MF15：同じ `tab_id` の 2 つ目は無効
    #[test]
    fn mf15_duplicate_tab_id() {
        let (m, invalid) = parse(&(root() + &ent(1) + &ent(2) + &ent(1))).unwrap();
        assert_eq!(invalid, 1);
        assert_eq!(m.entries.len(), 2);
    }

    /// MF16：1,001 件目以降は無効
    #[test]
    fn mf16_entry_limit() {
        let mut text = root();
        for i in 1..=1001 {
            text += &ent(i);
        }
        let (m, invalid) = parse(&text).unwrap();
        assert_eq!((m.entries.len(), invalid), (1000, 1));
        assert_eq!(m.entries.last().map(|e| e.tab_id), Some(1000));
    }

    /// MF17：`new_eol` が無い古い形式
    #[test]
    fn mf17_no_new_eol() {
        let (m, invalid) = parse(&(root() + &ent(1))).unwrap();
        assert_eq!((m.entries[0].new_eol, invalid), (None, 0));
        let crlf = ent(2).replace("bom = false", "new_eol = \"crlf\"\nbom = false");
        assert_eq!(
            parse(&(root() + &crlf)).unwrap().0.entries[0].new_eol,
            Some(Eol::CrLf)
        );
    }

    /// MF18：`new_eol = "cr"` はそのエントリを無効
    #[test]
    fn mf18_bad_new_eol() {
        let bad = ent(1).replace("bom = false", "new_eol = \"cr\"\nbom = false");
        let (m, invalid) = parse(&(root() + &bad + &ent(2))).unwrap();
        assert_eq!((m.entries.len(), invalid), (1, 1));
    }

    /// MF19：整数の範囲外・型違い
    #[test]
    fn mf19_out_of_range() {
        let cases = [
            ent(1).replace("tab_id = 1", "tab_id = 0"),
            ent(1).replace("tab_id = 1", "tab_id = 4294967296"),
            ent(1).replace("byte_len = 10", "byte_len = -1"),
            ent(1).replace(
                "byte_len = 10",
                "byte_len = 99999999999999999999999999999999999999999",
            ),
            ent(1).replace("byte_len = 10", "byte_len = \"10\""),
            ent(1).replace("bom = false", "bom = 1"),
            ent(1).replace("file = \"tab-1.bin\"", "file = \"..\\\\x.bin\""),
            ent(1).replace(
                "saved_at = \"2026-11-27T01:30:12.001Z\"",
                "saved_at = \"yesterday\"",
            ),
        ];
        for (i, c) in cases.iter().enumerate() {
            let (m, invalid) = parse(&(root() + c)).unwrap();
            assert_eq!((m.entries.len(), invalid), (0, 1), "case {i}");
        }
        let ok = ent(1).replace(
            "tab_id = 1\nfile = \"tab-1.bin\"",
            "tab_id = 4294967295\nfile = \"tab-4294967295.bin\"",
        );
        assert_eq!(
            parse(&(root() + &ok)).unwrap().0.entries[0].tab_id,
            u32::MAX
        );
    }

    /// MF20：`\uXXXX`・`\n`・`\t` を読む
    #[test]
    fn mf20_escapes_read() {
        let named = ent(1).replace(
            "display_name = \"t1\"",
            r#"display_name = "\u0041\u3042\n\t\r\\\"""#,
        );
        let (m, invalid) = parse(&(root() + &named)).unwrap();
        assert_eq!(invalid, 0);
        assert_eq!(m.entries[0].display_name, "Aあ\n\t\r\\\"");
        // 不正なエスケープは構文エラー
        let bad = root() + &ent(1).replace("display_name = \"t1\"", r#"display_name = "\x""#);
        assert!(matches!(parse(&bad), Err(ParseError::Syntax { .. })));
    }
}
