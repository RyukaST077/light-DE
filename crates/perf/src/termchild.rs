//! `ulide-perf termchild <mode>`：ターミナルの中で実行される試験用の子プログラム（単位 #12：contracts/perf-cli.md §1）。
//!
//! 標準出力に VT のバイト列を書く。外部のツール（cargo・git）に依存しない（A-012）。
//! 改行は常に `\r\n`（ConPTY でも端末でも同じ表示になる）。
//!
//! ```text
//! ulide-perf termchild colors | progress | unsupported | wide | ignore-close | echo-ready
//! ulide-perf termchild seq <n>
//! ulide-perf termchild flood <bytes> [--per-char]
//! ```

use std::io::{self, BufRead, BufWriter, Write};
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::System::Console::{SetConsoleCtrlHandler, SetConsoleOutputCP};
use windows::core::BOOL;

pub const USAGE: &str = "usage: ulide-perf termchild colors|progress|unsupported|wide|ignore-close|echo-ready | seq <n> | flood <bytes> [--per-char]";

// ---------------------------------------------------------------------------------------------
// colors
// ---------------------------------------------------------------------------------------------

/// `colors` の見本の 1 区間：行の中の表示桁 `col`（0 始まり。すべて半角なので文字数＝桁数）から `len` 桁に SGR `sgr` を当てる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub col: usize,
    pub len: usize,
    /// SGR のパラメーター（`m` の前。例 `31`・`38;5;196`・`48;2;255;128;0`・`1`・`4`・`7`）
    pub sgr: String,
}

/// `colors` の 1 行：表示されるテキスト `text`（SGR を除く）と、その上の見本の区間
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorLine {
    pub text: String,
    pub spans: Vec<Span>,
}

impl ColorLine {
    /// SGR つきの出力（行末の改行を含まない）。区間の外は SGR なし。区間の直後で `ESC[0m` に戻す
    pub fn render(&self) -> String {
        let chars: Vec<char> = self.text.chars().collect();
        let mut out = String::new();
        let mut pos = 0;
        for s in &self.spans {
            out.extend(&chars[pos..s.col]);
            out.push_str(&format!("\x1b[{}m", s.sgr));
            out.extend(&chars[s.col..s.col + s.len]);
            out.push_str("\x1b[0m");
            pos = s.col + s.len;
        }
        out.extend(&chars[pos..]);
        out
    }
}

/// 1 つの見本の桁数（同じ色の文字を 4 個以上続ける）
pub const SWATCH_LEN: usize = 4;
/// 見本の文字（前景色の見本）。背景色の見本は空白
pub const SWATCH_CHAR: char = 'X';
/// 最後の行
pub const DONE_TEXT: &str = "DONE";

/// 行の先頭に付ける見出し（桁をそろえる）。E2E は見出しの後の桁から見本を数える
const LABEL_W: usize = 10;

/// 「見出し ＋ 見本（`SWATCH_LEN` 桁）を半角の空白 1 つで区切って並べた行」を作る
fn swatch_line(label: &str, sgrs: &[String], ch: char) -> ColorLine {
    let mut text = format!("{label:<LABEL_W$}");
    let mut spans = Vec::new();
    for (i, sgr) in sgrs.iter().enumerate() {
        if i > 0 {
            text.push(' ');
        }
        spans.push(Span {
            col: text.chars().count(),
            len: SWATCH_LEN,
            sgr: sgr.clone(),
        });
        text.extend(std::iter::repeat_n(ch, SWATCH_LEN));
    }
    ColorLine { text, spans }
}

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// 256 色の見本の番号（立方体の原色・灰色の階調・基本色の範囲外の代表）
pub const PALETTE_SAMPLES: [u8; 6] = [196, 46, 21, 226, 201, 244];
/// RGB の見本
pub const RGB_SAMPLES: [(u8, u8, u8); 4] =
    [(255, 128, 0), (0, 200, 100), (100, 50, 250), (250, 250, 10)];

/// `colors` の各行（`DONE` を含まない）。E2E は各 `Span` の桁の画素を `sgr` から計算した期待の色と比べる
pub fn colors_lines() -> Vec<ColorLine> {
    let fg_16 = |range: std::ops::RangeInclusive<u8>| -> Vec<String> {
        range.map(|n| n.to_string()).collect()
    };
    let pal = |base: &str| -> Vec<String> {
        PALETTE_SAMPLES
            .iter()
            .map(|n| format!("{base};5;{n}"))
            .collect()
    };
    let rgb = |base: &str| -> Vec<String> {
        RGB_SAMPLES
            .iter()
            .map(|(r, g, b)| format!("{base};2;{r};{g};{b}"))
            .collect()
    };
    vec![
        swatch_line("fg30-37", &fg_16(30..=37), SWATCH_CHAR),
        swatch_line("fg90-97", &fg_16(90..=97), SWATCH_CHAR),
        swatch_line("bg40-47", &fg_16(40..=47), ' '),
        swatch_line("bg100-107", &fg_16(100..=107), ' '),
        swatch_line("fg256", &pal("38"), SWATCH_CHAR),
        swatch_line("bg256", &pal("48"), ' '),
        swatch_line("fgrgb", &rgb("38"), SWATCH_CHAR),
        swatch_line("bgrgb", &rgb("48"), ' '),
        swatch_line("bold", &list(&["1"]), SWATCH_CHAR),
        swatch_line("underline", &list(&["4"]), SWATCH_CHAR),
        swatch_line("reverse", &list(&["7"]), SWATCH_CHAR),
    ]
}

/// `colors` の出力全体（各行 ＋ `DONE`）
pub fn colors_bytes() -> Vec<u8> {
    let mut s = String::new();
    for l in colors_lines() {
        s.push_str(&l.render());
        s.push_str("\r\n");
    }
    s.push_str(DONE_TEXT);
    s.push_str("\r\n");
    s.into_bytes()
}

// ---------------------------------------------------------------------------------------------
// 各モードの出力
// ---------------------------------------------------------------------------------------------

/// `progress`：`  0%`〜`100%`（10 回）を `\r\x1b[K` で書き換え、最後に改行と `DONE`。各回の間は 30 ms
fn progress(out: &mut impl Write) -> io::Result<()> {
    for i in 0..=10u32 {
        write!(out, "\r\x1b[K{:>3}%", i * 10)?;
        out.flush()?;
        if i < 10 {
            sleep(Duration::from_millis(30));
        }
    }
    write!(out, "\r\n{DONE_TEXT}\r\n")
}

/// `unsupported`：対応しない制御を出して `OK`（最後に元に戻す）
pub fn unsupported_bytes() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(b"\x1b[?1049h");
    v.extend_from_slice(b"\x1b[?1000h");
    v.extend_from_slice(b"\x1b]0;T\x07");
    v.extend_from_slice(b"\x1b]52;c;dGVzdA==\x07");
    v.extend_from_slice(b"\x1bPq#0\x1b\\");
    // 代替画面（?1049）は ConPTY 自身が扱い、戻すと元の画面を描き直す。OK は戻した後に出す
    v.extend_from_slice(b"\x1b[?1049l\x1b[?1000l");
    v.extend_from_slice(b"OK\r\n");
    v
}

/// `wide` の各行（表示されるテキスト）
pub const WIDE_LINES: [&str; 3] = [
    "aあb漢c",
    "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれ",
    "a😀b",
];

fn wide(out: &mut impl Write) -> io::Result<()> {
    for l in WIDE_LINES {
        write!(out, "{l}\r\n")?;
    }
    Ok(())
}

/// `seq <n>`：`1`〜`n` を 1 行ずつ
fn seq(out: &mut impl Write, n: u64) -> io::Result<()> {
    for i in 1..=n {
        write!(out, "{i}\r\n")?;
    }
    Ok(())
}

/// `flood` の 1 行の桁数
pub const FLOOD_COLS: usize = 120;
/// 1 行の中の色の切り替えの数（6 色）と 1 区間の桁数
const FLOOD_SEGS: usize = 6;
const FLOOD_SEG_LEN: usize = FLOOD_COLS / FLOOD_SEGS;

/// `flood` の 1 行（`FLOOD_COLS` 桁 ＋ `\r\n`）を `out` に足す。`idx` は 0 始まりの行番号。
/// 既定は 6 色の切り替え（`ESC[3Xm` ×6）、`per_char` は 1 文字ごとに 24 ビット色（TM6 の最悪の場合）
pub fn flood_line(idx: usize, per_char: bool, out: &mut Vec<u8>) {
    for col in 0..FLOOD_COLS {
        let ch = b'a' + ((idx + col) % 26) as u8;
        if per_char {
            let r = (col * 7 + idx * 13) % 256;
            let g = (col * 3 + idx * 5 + 85) % 256;
            let b = (col * 11 + idx * 3 + 170) % 256;
            out.extend_from_slice(format!("\x1b[38;2;{r};{g};{b}m").as_bytes());
        } else if col % FLOOD_SEG_LEN == 0 {
            let seg = col / FLOOD_SEG_LEN;
            out.extend_from_slice(format!("\x1b[{}m", 31 + (seg + idx) % 6).as_bytes());
        }
        out.push(ch);
    }
    out.extend_from_slice(b"\x1b[0m\r\n");
}

/// `END <bytes>` の最後の行
pub fn flood_end_line(total: usize) -> String {
    format!("END {total}\r\n")
}

/// `flood` の出力全体を `w` へ書く：色付きの行を、最後の `END <total>` の行を含めて `total` バイトを超えない範囲で
/// できるだけ詰める（`total` が最初の 1 行と END に足りなければ END の行だけ）。書いたバイト数を返す
pub fn flood_write(w: &mut impl Write, total: usize, per_char: bool) -> io::Result<usize> {
    let end = flood_end_line(total);
    let mut written = 0usize;
    let mut line = Vec::with_capacity(4096);
    let mut idx = 0usize;
    loop {
        line.clear();
        flood_line(idx, per_char, &mut line);
        if written + line.len() + end.len() > total {
            break;
        }
        w.write_all(&line)?;
        written += line.len();
        idx += 1;
    }
    w.write_all(end.as_bytes())?;
    Ok(written + end.len())
}

/// `flood <total>` の出力全体（`termbench` も同じ生成器を使う）
pub fn flood_bytes(total: usize) -> Vec<u8> {
    flood_bytes_with(total, false)
}

/// `flood <total> [--per-char]` の出力全体
pub fn flood_bytes_with(total: usize, per_char: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(total);
    flood_write(&mut v, total, per_char).expect("Vec への書き込みは失敗しない");
    v
}

// ---------------------------------------------------------------------------------------------
// Windows のコンソール
// ---------------------------------------------------------------------------------------------

/// 閉じる合図（CTRL_C・CTRL_BREAK・CTRL_CLOSE・LOGOFF・SHUTDOWN）をすべて「処理した」として無視する
unsafe extern "system" fn ignore_ctrl(_ctrl_type: u32) -> BOOL {
    BOOL(1)
}

fn ignore_close() -> io::Result<()> {
    unsafe {
        SetConsoleCtrlHandler(Some(ignore_ctrl), true)
            .map_err(|e| io::Error::other(e.to_string()))?;
    }
    let mut out = io::stdout().lock();
    write!(out, "READY\r\n")?;
    out.flush()?;
    drop(out);
    sleep(Duration::from_secs(120));
    Ok(())
}

fn echo_ready() -> io::Result<()> {
    {
        let mut out = io::stdout().lock();
        write!(out, "READY\r\n")?;
        out.flush()?;
    }
    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        line.clear();
        if stdin.lock().read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut out = io::stdout().lock();
        write!(out, "{}\r\n", line.trim_end_matches(['\r', '\n']))?;
        out.flush()?;
    }
}

/// `termchild <mode> ...` の実行。終了コードを返す（0＝成功、2＝引数の誤り）
pub fn run(args: &[String]) -> i32 {
    let Some(mode) = args.first() else {
        eprintln!("ulide-perf termchild: missing mode\n{USAGE}");
        return 2;
    };
    let rest = &args[1..];
    // 出力は UTF-8（ConPTY の中では既定でそのまま通る。念のためコードページを揃える）
    unsafe {
        let _ = SetConsoleOutputCP(65001);
    }
    let r = match (mode.as_str(), rest) {
        ("colors", []) => emit(|o| o.write_all(&colors_bytes())),
        ("progress", []) => emit(progress),
        ("unsupported", []) => emit(|o| o.write_all(&unsupported_bytes())),
        ("wide", []) => emit(wide),
        ("seq", [n]) => match n.parse::<u64>() {
            Ok(n) => emit(|o| seq(o, n)),
            Err(_) => return bad(&format!("seq: non-negative integer expected: {n}")),
        },
        ("flood", [n]) | ("flood", [n, _]) => {
            let per_char = match rest.get(1).map(String::as_str) {
                None => false,
                Some("--per-char") => true,
                Some(o) => return bad(&format!("flood: unknown option: {o}")),
            };
            match n.parse::<usize>() {
                Ok(n) => emit(|o| flood_write(o, n, per_char).map(|_| ())),
                Err(_) => return bad(&format!("flood: non-negative integer expected: {n}")),
            }
        }
        ("ignore-close", []) => ignore_close(),
        ("echo-ready", []) => echo_ready(),
        _ => return bad(&format!("unknown mode or arguments: {}", args.join(" "))),
    };
    match r {
        Ok(()) => 0,
        // パイプが閉じられた（ターミナルが閉じた）場合などは静かに終わる
        Err(_) => 1,
    }
}

fn bad(msg: &str) -> i32 {
    eprintln!("ulide-perf termchild: {msg}\n{USAGE}");
    2
}

/// 標準出力のロックに書き、最後に flush する
fn emit(
    f: impl FnOnce(&mut BufWriter<io::StdoutLock<'static>>) -> io::Result<()>,
) -> io::Result<()> {
    let mut out = BufWriter::with_capacity(64 * 1024, io::stdout().lock());
    f(&mut out)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_has_expected_lines() {
        let lines = colors_lines();
        assert_eq!(lines.len(), 11);
        for l in &lines {
            assert!(l.text.chars().count() < 80, "{}", l.text);
            assert!(l.text.is_ascii());
            for s in &l.spans {
                assert!(s.len >= 4);
                assert!(s.col + s.len <= l.text.chars().count());
            }
        }
        assert_eq!(lines[0].spans.len(), 8);
        assert_eq!(lines[0].spans[0].sgr, "30");
        assert_eq!(lines[3].spans[7].sgr, "107");
        assert_eq!(lines[4].spans[0].sgr, "38;5;196");
        assert_eq!(lines[7].spans[0].sgr, "48;2;255;128;0");
        // 背景の見本は空白、前景の見本は X
        let s = &lines[2].spans[0];
        assert_eq!(&lines[2].text[s.col..s.col + s.len], "    ");
        let s = &lines[0].spans[1];
        assert_eq!(&lines[0].text[s.col..s.col + s.len], "XXXX");
    }

    #[test]
    fn colors_render_roundtrip() {
        let l = &colors_lines()[0];
        let r = l.render();
        assert!(r.contains("\x1b[31mXXXX\x1b[0m"));
        // SGR を除くと text に戻る
        let mut plain = String::new();
        let mut it = r.chars();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                for d in it.by_ref() {
                    if d == 'm' {
                        break;
                    }
                }
            } else {
                plain.push(c);
            }
        }
        assert_eq!(plain, l.text);
        let b = String::from_utf8(colors_bytes()).unwrap();
        assert!(b.ends_with("DONE\r\n"));
        assert_eq!(b.matches("\r\n").count(), 12);
    }

    #[test]
    fn flood_length_and_end_line() {
        for per_char in [false, true] {
            for total in [0usize, 10, 1000, 100_000] {
                let v = flood_bytes_with(total, per_char);
                let end = flood_end_line(total);
                assert!(v.ends_with(end.as_bytes()));
                if total >= end.len() {
                    assert!(v.len() <= total, "{} > {total}", v.len());
                }
                if total >= 100_000 {
                    // 最後の 1 行ぶん（per_char は 3 KB 弱）より多くは余らない
                    assert!(total - v.len() < 4096, "{}", total - v.len());
                }
            }
        }
        // 既定の行は 120 桁・6 色・156 バイト前後
        let mut line = Vec::new();
        flood_line(0, false, &mut line);
        let s = String::from_utf8(line).unwrap();
        assert_eq!(s.matches("\x1b[3").count(), 6);
        assert!(s.ends_with("\x1b[0m\r\n"));
        let visible: usize = s
            .split("\x1b[")
            .skip(1)
            .map(|p| p.split_once('m').unwrap().1.trim_end_matches("\r\n").len())
            .sum();
        assert_eq!(visible, FLOOD_COLS);
    }

    #[test]
    fn flood_per_char_changes_color_every_char() {
        let mut line = Vec::new();
        flood_line(3, true, &mut line);
        let s = String::from_utf8(line).unwrap();
        assert_eq!(s.matches("\x1b[38;2;").count(), FLOOD_COLS);
    }

    #[test]
    fn seq_writes_n_lines() {
        let mut v = Vec::new();
        seq(&mut v, 15).unwrap();
        let s = String::from_utf8(v).unwrap();
        assert_eq!(s.lines().count(), 15);
        assert!(s.starts_with("1\r\n2\r\n"));
        assert!(s.ends_with("14\r\n15\r\n"));
    }

    #[test]
    fn unsupported_ends_with_ok() {
        let s = String::from_utf8(unsupported_bytes()).unwrap();
        assert!(s.contains("\x1b]52;c;dGVzdA==\x07"));
        assert!(s.ends_with("\x1b[?1000lOK\r\n"));
    }

    #[test]
    fn bad_args_are_rejected() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(run(&a(&[])), 2);
        assert_eq!(run(&a(&["nope"])), 2);
        assert_eq!(run(&a(&["seq"])), 2);
        assert_eq!(run(&a(&["seq", "x"])), 2);
        assert_eq!(run(&a(&["flood", "10", "--bogus"])), 2);
    }
}
