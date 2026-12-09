//! settings・settings::toml のテスト（contracts/core-settings.md の TR01〜TR30、ST01〜ST30、SV01〜SV16、
//! contracts/git-core.md の SG01〜SG05）。

use super::toml::{self, SyntaxError, Value};
use super::*;
use std::cell::Cell;

// ---- ヘルパー ----

fn p(src: &str) -> Vec<(String, Value)> {
    toml::parse(src).unwrap_or_else(|e| panic!("parse failed (line {}): {src:?}", e.line))
}

fn perr(src: &str) -> SyntaxError {
    match toml::parse(src) {
        Ok(v) => panic!("expected error: {src:?} -> {v:?}"),
        Err(e) => e,
    }
}

fn s(x: &str) -> Value {
    Value::Str(x.to_string())
}

fn one(src: &str) -> Value {
    let v = p(src);
    assert_eq!(v.len(), 1, "{src:?}");
    v.into_iter().next().unwrap().1
}

fn ld(src: &str) -> LoadResult {
    load(ReadOutcome::Bytes(src.as_bytes().to_vec()), &|_| true)
}

fn w002(keys: &[&str]) -> Notice {
    Notice::W002(keys.iter().map(|k| (*k).to_string()).collect())
}

const EXAMPLE: &str = "# Ultra Lightweight IDE settings (UTF-8)
schema_version = 1

[appearance]
theme = \"dark\"

[editor]
font_family = \"Cascadia Mono\"
font_size = 12
new_file_eol = \"lf\"

[terminal]
font_family = \"Cascadia Mono\"
font_size = 11
shell = \"C:\\\\Windows\\\\System32\\\\WindowsPowerShell\\\\v1.0\\\\powershell.exe\"

[workspace]
exclude = [\"target\", \"node_modules\", \"*.log\", \"docs/generated\"]
";

fn example_settings() -> Settings {
    Settings {
        theme: ThemeChoice::Dark,
        editor_font: FontChoice {
            family: "Cascadia Mono".into(),
            size_pt: 12,
        },
        new_file_eol: Eol::Lf,
        terminal_font: FontChoice {
            family: "Cascadia Mono".into(),
            size_pt: 11,
        },
        shell: "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe".into(),
        exclude: ["target", "node_modules", "*.log", "docs/generated"]
            .map(String::from)
            .to_vec(),
        git_status: true,
    }
}

// ---- TR ----

#[test]
fn tr01_empty_and_comments() {
    for src in ["", "# only comment", "\n\n  \n\t\n", "# a\n\n# b\n"] {
        assert_eq!(p(src), vec![], "{src:?}");
    }
}

#[test]
fn tr02_key_forms() {
    assert_eq!(p("a = \"x\""), [("a".into(), s("x"))]);
    assert_eq!(p("a = 'x'"), [("a".into(), s("x"))]);
    assert_eq!(p("\"a b\" = 1"), [("a b".into(), Value::Int(1))]);
    assert_eq!(p("'k' = 1"), [("k".into(), Value::Int(1))]);
    assert_eq!(p("a-b_1 = 1 # c"), [("a-b_1".into(), Value::Int(1))]);
}

#[test]
fn tr03_table_header() {
    assert_eq!(
        p("[editor]\nfont_size = 12"),
        [("editor.font_size".into(), Value::Int(12))]
    );
}

#[test]
fn tr04_dotted() {
    assert_eq!(
        p("editor.font_size = 12"),
        [("editor.font_size".into(), Value::Int(12))]
    );
    assert_eq!(p("[a.b]\nc = 1"), [("a.b.c".into(), Value::Int(1))]);
    assert_eq!(
        p("[ a . b ]\nc . d = 1"),
        [("a.b.c.d".into(), Value::Int(1))]
    );
}

#[test]
fn tr05_basic_escapes() {
    assert_eq!(
        one(r#"a = "\t\n\"\\\u00e9\U0001F600\b\f\r""#),
        s("\t\n\"\\\u{e9}\u{1F600}\u{8}\u{c}\r")
    );
    assert_eq!(one("a = \"日本語\""), s("日本語"));
}

#[test]
fn tr06_bad_escapes() {
    for src in [
        r#"a = "\q""#,
        r#"a = "\uD800""#,
        r#"a = "\u12""#,
        r#"a = "\U00110000""#,
        r#"a = "\"#,
    ] {
        perr(src);
    }
}

#[test]
fn tr07_multiline_strings() {
    assert_eq!(one("a = \"\"\"\nline1\nline2\"\"\""), s("line1\nline2"));
    assert_eq!(one("a = \"\"\"x \\\n   y\"\"\""), s("x y"));
    assert_eq!(one("a = \"\"\"\r\nr\r\n\"\"\""), s("r\n"));
    assert_eq!(one("a = '''\n\\n raw'''"), s("\\n raw"));
    assert_eq!(one("a = \"\"\"q\"\"\"\"\""), s("q\"\""));
    assert_eq!(one("a = '''x'''"), s("x"));
}

#[test]
fn tr08_unterminated_strings() {
    for src in [
        "a = \"abc",
        "a = \"ab\ncd\"",
        "a = 'abc",
        "a = 'ab\ncd'",
        "a = \"\"\"abc",
        "a = '''abc",
        "a = \"a\u{1}b\"",
    ] {
        perr(src);
    }
}

#[test]
fn tr09_integers() {
    for (src, n) in [
        ("+1", 1),
        ("-0", 0),
        ("1_000", 1000),
        ("0xFF", 255),
        ("0o17", 15),
        ("0b101", 5),
        ("0", 0),
        ("-9223372036854775808", i64::MIN),
        ("9223372036854775807", i64::MAX),
    ] {
        assert_eq!(one(&format!("a = {src}")), Value::Int(n), "{src}");
    }
}

#[test]
fn tr10_bad_integers() {
    for src in [
        "01",
        "1__0",
        "_1",
        "1_",
        "0x",
        "9223372036854775808",
        "0xG",
        "+0x1",
        "1-2",
    ] {
        perr(&format!("a = {src}"));
    }
}

#[test]
fn tr11_floats() {
    for src in [
        "1.0",
        "-3e2",
        "inf",
        "nan",
        "+inf",
        "-nan",
        "1e+2",
        "6.02_2E23",
        "0.5",
    ] {
        assert_eq!(one(&format!("a = {src}")), Value::Other("float"), "{src}");
    }
}

#[test]
fn tr12_bad_floats() {
    for src in ["1.", ".5", "1e", "1.e2", "1.5e+", "1._5"] {
        perr(&format!("a = {src}"));
    }
}

#[test]
fn tr13_booleans() {
    assert_eq!(one("a = true"), Value::Bool(true));
    assert_eq!(one("a = false"), Value::Bool(false));
    perr("a = True");
}

#[test]
fn tr14_datetimes() {
    for src in [
        "1979-05-27T07:32:00Z",
        "1979-05-27",
        "07:32:00",
        "1979-05-27 07:32:00",
        "1979-05-27T00:32:00.999999-07:00",
        "07:32:00.5",
    ] {
        assert_eq!(
            one(&format!("a = {src}")),
            Value::Other("datetime"),
            "{src}"
        );
    }
    perr("a = 1979-13-27");
    perr("a = 25:00:00");
}

#[test]
fn tr15_arrays() {
    assert_eq!(
        one("a = [\"a\", \"b\",]"),
        Value::Array(vec![s("a"), s("b")])
    );
    assert_eq!(
        one("a = [\n  1, # one\n  2,\n  # c\n]"),
        Value::Array(vec![Value::Int(1), Value::Int(2)])
    );
    assert_eq!(
        one("a = [[1],[2]]"),
        Value::Array(vec![
            Value::Array(vec![Value::Int(1)]),
            Value::Array(vec![Value::Int(2)])
        ])
    );
    assert_eq!(one("a = []"), Value::Array(vec![]));
    assert_eq!(
        one("a = [1, \"x\", 2.5]"),
        Value::Array(vec![Value::Int(1), s("x"), Value::Other("float")])
    );
}

#[test]
fn tr16_bad_arrays() {
    for src in [
        "a = [1, 2",
        "a = [,]",
        "a = [\"a\" \"b\"]",
        "a = [1,,2]",
        "a = [",
    ] {
        perr(src);
    }
    // 深すぎる入れ子はスタックを使い切らずに誤りにする
    perr(&format!("a = {}", "[".repeat(10_000)));
}

#[test]
fn tr17_inline_table() {
    assert_eq!(one("x = { a = 1, b = \"c\" }"), Value::Other("table"));
    assert_eq!(one("x = {}"), Value::Other("table"));
    perr("x = { a = 1, }");
    perr("x = { a = 1");
    perr("x = { a = 1, a = 2 }");
}

#[test]
fn tr18_array_of_tables() {
    assert_eq!(
        p("[[t]]\na = 1\n[[t]]\na = 2"),
        [("t".into(), Value::Other("array-table"))]
    );
    assert_eq!(
        p("[[t]]\na = 1\n[t.sub]\nb = 2\n[x]\ny = 1"),
        [
            ("t".into(), Value::Other("array-table")),
            ("x.y".into(), Value::Int(1))
        ]
    );
}

#[test]
fn tr19_duplicates() {
    for src in [
        "a = 1\na = 2",
        "[a]\n[a]",
        "a = 1\n[a]",
        "a.b = 1\na.b = 2",
        "editor.font_size = 1\n[editor]\nfont_size = 2",
        "a = 1\n[a.b]",
        "a.b = 1\na = 2",
        "[[t]]\n[t]",
        "[t]\n[[t]]",
    ] {
        perr(src);
    }
    // 入れ子の表は順序によらず可
    p("[a.b]\nx = 1\n[a]\ny = 2");
}

#[test]
fn tr20_malformed_lines() {
    for src in [
        "= 1",
        "a =",
        "a = 1 b = 2",
        "a",
        "[a",
        "[a]]",
        "[[a]",
        "a = 1 2",
        "[]",
    ] {
        perr(src);
    }
}

#[test]
fn tr21_line_number() {
    assert_eq!(perr("a = 1\nb = 2\nc = ?\nd = 4").line, 3);
    assert_eq!(perr("a = 1\n\n\n[x]\n[x]").line, 5);
    assert_eq!(perr("a = ?").line, 1);
}

#[test]
fn tr22_crlf() {
    let lf = "[a]\nb = 1\n# c\nd = \"x\"\ne = [1,\n2]\n";
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(p(lf), p(&crlf));
    assert_eq!(perr("a = 1\r\nb = ?").line, 2);
    perr("a = 1\rb = 2");
}

#[test]
fn tr23_control_in_comment() {
    perr("# a\u{1}b");
    perr("a = 1 # x\u{7f}");
    perr("# a\rb");
    p("# tab\there");
}

#[test]
fn tr24_large_array_speed() {
    let mut src = String::from("a = [");
    while src.len() < 64 * 1024 - 8 {
        src.push_str("1,");
    }
    src.push_str("]\n");
    let n = 10_000.min(src.len() / 2);
    assert!(n >= 10_000 - 1000);
    let t = std::time::Instant::now();
    let v = p(&src);
    let el = t.elapsed();
    assert!(matches!(&v[0].1, Value::Array(a) if a.len() > 10_000));
    if !cfg!(debug_assertions) {
        assert!(el < std::time::Duration::from_millis(5), "{el:?}");
    }
}

#[test]
fn tr25_write_str_roundtrip() {
    for t in [
        "",
        "plain",
        "q\"uote",
        "back\\slash",
        "日本語 ＡＢＣ 😀",
        "\u{0}\u{1}\u{1f}\u{7f}",
        "tab\tnl\ncr\r",
        "C:\\Windows\\System32\\cmd.exe",
        "\"\\\"\\\\",
    ] {
        let mut o = String::from("k = ");
        toml::write_str(&mut o, t);
        assert_eq!(one(&o), s(t), "{t:?} -> {o}");
    }
}

/// 固定の種の簡易乱数（xorshift64）
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn fuzz(seed: u64, alphabet: Option<&[u8]>, with_load: bool) {
    let mut r = Rng(seed);
    for _ in 0..2000 {
        let len = r.below(160);
        let bytes: Vec<u8> = (0..len)
            .map(|_| match alphabet {
                Some(a) => a[r.below(a.len())],
                None => (r.next() & 0xFF) as u8,
            })
            .collect();
        let text = String::from_utf8_lossy(&bytes);
        let _ = toml::parse(&text);
        if with_load {
            let _ = load(ReadOutcome::Bytes(bytes), &|_| false);
        }
    }
}

const TOKENS: &[u8] = b"\"'[]{}=#\n\r\\ .,0123456789abcxyz_-+:TZe\t\"\"\"'''uU";

#[test]
fn tr26_fuzz_random_bytes() {
    fuzz(0x1234_5678_9abc_def1, None, false);
}
#[test]
fn tr27_fuzz_toml_alphabet() {
    fuzz(0x0bad_cafe_f00d_0001, Some(TOKENS), false);
}
#[test]
fn tr28_fuzz_toml_alphabet_2() {
    fuzz(0x2545_f491_4f6c_dd1d, Some(TOKENS), false);
}
#[test]
fn tr29_fuzz_structured() {
    fuzz(0x9e37_79b9_7f4a_7c15, Some(b"[]=\"\n.a1 {},#'"), false);
}
#[test]
fn tr30_fuzz_load() {
    fuzz(0xdead_beef_1357_9bdf, Some(TOKENS), true);
    fuzz(0x7777_1111_2222_3333, None, true);
}

// ---- ST ----

#[test]
fn st01_not_found() {
    let r = load(ReadOutcome::NotFound, &|_| false);
    assert_eq!(r.settings, Settings::default());
    assert_eq!(r.notice, Notice::None);
}

#[test]
fn st02_st03_failed_too_large() {
    let r = load(ReadOutcome::Failed, &|_| true);
    assert_eq!(r.notice, Notice::W001(BrokenKind::Read));
    assert_eq!(r.settings, Settings::default());
    let r = load(ReadOutcome::TooLarge, &|_| true);
    assert_eq!(r.notice, Notice::W001(BrokenKind::TooLarge));
    let big = vec![b'#'; MAX_FILE as usize + 1];
    assert_eq!(
        load(ReadOutcome::Bytes(big), &|_| true).notice,
        Notice::W001(BrokenKind::TooLarge)
    );
}

#[test]
fn st04_not_utf8() {
    let r = load(ReadOutcome::Bytes(vec![b'a', 0xFF, 0xFE]), &|_| true);
    assert_eq!(r.notice, Notice::W001(BrokenKind::NotUtf8));
    assert_eq!(r.settings, Settings::default());
}

#[test]
fn st05_bom() {
    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice(EXAMPLE.as_bytes());
    let r = load(ReadOutcome::Bytes(b), &|_| true);
    assert_eq!(r.settings, example_settings());
    assert_eq!(r.notice, Notice::None);
}

#[test]
fn st06_syntax_error() {
    let r = ld("schema_version = 1\n\n[editor\nfont_size = 1");
    assert_eq!(r.notice, Notice::W001(BrokenKind::Syntax { line: 3 }));
    assert_eq!(r.settings, Settings::default());
}

#[test]
fn st07_version() {
    for src in [
        "schema_version = 2",
        "schema_version = \"1\"",
        "schema_version = 1.0",
        "schema_version = 0",
    ] {
        let r = ld(&format!("{src}\n[editor]\nfont_size = 20\n"));
        assert_eq!(r.notice, Notice::W001(BrokenKind::Version), "{src}");
        assert_eq!(r.settings, Settings::default());
    }
}

#[test]
fn st08_no_version_all_items() {
    let src = "[appearance]\ntheme = \"light\"\n[editor]\nfont_family = \"Consolas\"\nfont_size = 14\nnew_file_eol = \"crlf\"\n[terminal]\nfont_family = \"Consolas\"\nfont_size = 9\nshell = \"pwsh.exe\"\n[workspace]\nexclude = [\"a\"]\n";
    let r = ld(src);
    assert_eq!(r.notice, Notice::None);
    let f = |n| FontChoice {
        family: "Consolas".into(),
        size_pt: n,
    };
    assert_eq!(
        r.settings,
        Settings {
            theme: ThemeChoice::Light,
            editor_font: f(14),
            new_file_eol: Eol::CrLf,
            terminal_font: f(9),
            shell: "pwsh.exe".into(),
            exclude: vec!["a".into()],
            git_status: true,
        }
    );
}

#[test]
fn st09_example() {
    let r = ld(EXAMPLE);
    assert_eq!(r.settings, example_settings());
    assert_eq!(r.notice, Notice::None);
}

#[test]
fn st10_out_of_range_size() {
    let r = ld("[appearance]\ntheme = \"dark\"\n[editor]\nfont_size = 999\n");
    assert_eq!(r.settings.editor_font.size_pt, 11);
    assert_eq!(r.settings.theme, ThemeChoice::Dark);
    assert_eq!(r.notice, w002(&["editor.font_size"]));
}

#[test]
fn st11_size_bounds() {
    for (n, ok) in [(5, false), (6, true), (72, true), (73, false)] {
        for sect in ["editor", "terminal"] {
            let r = ld(&format!("[{sect}]\nfont_size = {n}\n"));
            let got = if sect == "editor" {
                r.settings.editor_font.size_pt
            } else {
                r.settings.terminal_font.size_pt
            };
            if ok {
                assert_eq!((got, r.notice), (n, Notice::None), "{sect} {n}");
            } else {
                assert_eq!(got, 11, "{sect} {n}");
                assert_eq!(r.notice, w002(&[&format!("{sect}.font_size")]));
            }
        }
    }
}

#[test]
fn st12_size_type() {
    for v in ["11.5", "\"11\"", "true", "[11]"] {
        let r = ld(&format!("[editor]\nfont_size = {v}\n"));
        assert_eq!(r.settings.editor_font.size_pt, 11, "{v}");
        assert_eq!(r.notice, w002(&["editor.font_size"]), "{v}");
    }
}

#[test]
fn st13_theme() {
    for v in ["\"blue\"", "1", "\"Dark\""] {
        let r = ld(&format!("[appearance]\ntheme = {v}\n"));
        assert_eq!(r.settings.theme, ThemeChoice::System, "{v}");
        assert_eq!(r.notice, w002(&["appearance.theme"]));
    }
}

#[test]
fn st14_eol() {
    for (v, want) in [
        ("lf", Some(Eol::Lf)),
        ("crlf", Some(Eol::CrLf)),
        ("CRLF", None),
        ("cr", None),
    ] {
        let r = ld(&format!("[editor]\nnew_file_eol = \"{v}\"\n"));
        match want {
            Some(e) => assert_eq!((r.settings.new_file_eol, r.notice), (e, Notice::None)),
            None => {
                assert_eq!(r.settings.new_file_eol, Eol::Lf);
                assert_eq!(r.notice, w002(&["editor.new_file_eol"]));
            }
        }
    }
}

#[test]
fn st15_shell() {
    let long = "a".repeat(261);
    for v in [
        "\"\"",
        &format!("\"{long}\""),
        "\"a\\\"b\"",
        "\"a\\u0001b\"",
        "\"   \"",
    ] {
        let r = ld(&format!("[terminal]\nshell = {v}\n"));
        assert_eq!(r.settings.shell, "cmd.exe", "{v}");
        assert_eq!(r.notice, w002(&["terminal.shell"]), "{v}");
    }
    let r = ld("[terminal]\nshell = \"  pwsh.exe  \"\n");
    assert_eq!(
        (r.settings.shell.as_str(), r.notice),
        ("pwsh.exe", Notice::None)
    );
    let r = ld("[terminal]\nshell = 1\n");
    assert_eq!(r.notice, w002(&["terminal.shell"]));
}

#[test]
fn st16_font_family() {
    let long = "f".repeat(65);
    for v in [
        "\"\"".to_string(),
        format!("\"{long}\""),
        "\"Missing\"".to_string(),
    ] {
        let r = load(
            ReadOutcome::Bytes(format!("[editor]\nfont_family = {v}\n").into_bytes()),
            &|n| n != "Missing",
        );
        assert_eq!(r.settings.editor_font.family, DEFAULT_FONT, "{v}");
        assert_eq!(r.notice, w002(&["editor.font_family"]), "{v}");
    }
    let r = load(
        ReadOutcome::Bytes(b"[terminal]\nfont_family = \"Nope\"\n".to_vec()),
        &|_| false,
    );
    assert_eq!(r.notice, w002(&["terminal.font_family"]));
    let r = ld("[terminal]\nfont_family = \"Consolas\"\n");
    assert_eq!(r.settings.terminal_font.family, "Consolas");
}

#[test]
fn st17_default_font_skips_probe() {
    let calls = Cell::new(0);
    let probe = |_: &str| {
        calls.set(calls.get() + 1);
        false
    };
    let src =
        "[editor]\nfont_family = \"Cascadia Mono\"\n[terminal]\nfont_family = \"Cascadia Mono\"\n";
    let r = load(ReadOutcome::Bytes(src.as_bytes().to_vec()), &probe);
    assert_eq!(r.notice, Notice::None);
    assert_eq!(calls.get(), 0);
    let _ = load(
        ReadOutcome::Bytes(b"[editor]\nfont_family = \"Other\"\n".to_vec()),
        &probe,
    );
    assert_eq!(calls.get(), 1);
}

#[test]
fn st18_exclude_bad_items() {
    let r = ld(
        "[workspace]\nexclude = [\"target\", \"/x\", \"a/../b\", \"\", \"c\\\\d\", \"ok/*.log\"]\n",
    );
    assert_eq!(r.settings.exclude, ["target", "ok/*.log"]);
    assert_eq!(r.notice, w002(&["workspace.exclude"]));
}

#[test]
fn st19_exclude_101() {
    let items: Vec<String> = (0..101).map(|i| format!("\"x{i}\"")).collect();
    let r = ld(&format!("[workspace]\nexclude = [{}]\n", items.join(", ")));
    assert_eq!(r.settings.exclude.len(), 100);
    assert_eq!(r.settings.exclude[99], "x99");
    assert_eq!(r.notice, w002(&["workspace.exclude"]));
    let items: Vec<String> = (0..100).map(|i| format!("\"x{i}\"")).collect();
    let r = ld(&format!("[workspace]\nexclude = [{}]\n", items.join(", ")));
    assert_eq!((r.settings.exclude.len(), r.notice), (100, Notice::None));
}

#[test]
fn st20_exclude_types() {
    let r = ld("[workspace]\nexclude = \"target\"\n");
    assert!(r.settings.exclude.is_empty());
    assert_eq!(r.notice, w002(&["workspace.exclude"]));
    let r = ld("[workspace]\nexclude = [\"a\", 1, \"b\"]\n");
    assert_eq!(r.settings.exclude, ["a", "b"]);
    assert_eq!(r.notice, w002(&["workspace.exclude"]));
    let r = ld("[workspace]\nexclude = [\"a\", \"a\"]\n");
    assert_eq!(
        (r.settings.exclude, r.notice),
        (vec!["a".to_string()], Notice::None)
    );
}

#[test]
fn st21_unknown_keys() {
    let r = ld("x = 1\n[editor]\nfont_size = 20\ntab_size = 4\n[foo]\nx = 1\n");
    assert_eq!(r.settings.editor_font.size_pt, 20);
    assert_eq!(r.notice, w002(&["x", "editor.tab_size", "foo.x"]));
}

#[test]
fn st22_empty_table() {
    let r = ld("[foo]\n[editor]\n");
    assert_eq!(r.notice, Notice::None);
    assert_eq!(r.settings, Settings::default());
}

#[test]
fn st23_seven_bad() {
    let src = "[appearance]\ntheme = 1\n[editor]\nfont_family = 1\nfont_size = 1\nnew_file_eol = 1\n[terminal]\nfont_family = 1\nfont_size = 1\nshell = 1\n[workspace]\nexclude = 1\nzzz = 1\n";
    let r = ld(src);
    let Notice::W002(keys) = r.notice else {
        panic!("expected W002")
    };
    assert_eq!(keys.len(), 9);
    assert_eq!(r.settings, Settings::default());
    let r = ld(
        "[appearance]\ntheme = 1\n[editor]\nfont_family = 1\nfont_size = 1\nnew_file_eol = 1\n[terminal]\nfont_size = 1\nshell = 1\n[a]\nb = 1\n",
    );
    let Notice::W002(keys) = r.notice else {
        panic!("expected W002")
    };
    assert_eq!(keys.len(), 7);
}

#[test]
fn st24_duplicate_dotted_and_table() {
    let r = ld("editor.font_size = 12\n[editor]\nfont_size = 13\n");
    assert_eq!(r.notice, Notice::W001(BrokenKind::Syntax { line: 2 }));
    assert_eq!(r.settings, Settings::default());
}

#[test]
fn st25_inline_table() {
    let r = ld("editor = { font_size = 12 }\n");
    assert_eq!(r.settings, Settings::default());
    assert_eq!(r.notice, w002(&["editor"]));
    let r = ld("[editor]\nfont_size = { a = 1 }\n");
    assert_eq!(r.notice, w002(&["editor.font_size"]));
    let r = ld("[[a]]\nx = 1\n");
    assert_eq!(r.notice, w002(&["a"]));
}

#[test]
fn st26_exactly_64k() {
    let head = "schema_version = 1\n[editor]\nfont_size = 15\n";
    let mut src = String::from(head);
    let fill = MAX_FILE as usize - src.len();
    src.push('#');
    src.push_str(&"x".repeat(fill - 2));
    src.push('\n');
    assert_eq!(src.len() as u64, MAX_FILE);
    let r = ld(&src);
    assert_eq!(r.notice, Notice::None);
    assert_eq!(r.settings.editor_font.size_pt, 15);
    src.push('#');
    assert_eq!(ld(&src).notice, Notice::W001(BrokenKind::TooLarge));
}

#[test]
fn st27_roundtrip() {
    let mut crlf = example_settings();
    crlf.new_file_eol = Eol::CrLf;
    crlf.theme = ThemeChoice::Light;
    crlf.shell = "C:\\a b\\sh.exe".into();
    for st in [
        Settings::default(),
        example_settings(),
        crlf,
        Settings {
            theme: ThemeChoice::System,
            exclude: vec!["日本語".into(), "a/b".into()],
            ..example_settings()
        },
    ] {
        let text = serialize(&st);
        let r = ld(&text);
        assert_eq!(r.settings, st, "{text}");
        assert_eq!(r.notice, Notice::None);
    }
}

#[test]
fn st28_serialize_shape() {
    let t = serialize(&Settings::default());
    assert!(!t.contains("[appearance]"));
    assert!(!t.contains('\r'));
    assert!(!t.starts_with('\u{feff}'));
    assert_eq!(
        t.lines().next(),
        Some("# Ultra Lightweight IDE settings (UTF-8)")
    );
    assert!(t.ends_with("exclude = []\n"));
    let light = serialize(&Settings {
        theme: ThemeChoice::Light,
        ..Settings::default()
    });
    assert!(light.contains("[appearance]\ntheme = \"light\"\n\n[editor]"));
}

#[test]
fn st29_serialize_matches_example() {
    assert_eq!(serialize(&example_settings()), EXAMPLE);
}

#[test]
fn st30_load_speed() {
    let mut src = EXAMPLE.to_string();
    while src.len() < MAX_FILE as usize - 100 {
        src.push_str("# padding padding padding padding padding padding padding\n");
    }
    assert!(src.len() as u64 <= MAX_FILE);
    let bytes = src.into_bytes();
    let t = std::time::Instant::now();
    for _ in 0..1000 {
        let r = load(ReadOutcome::Bytes(bytes.clone()), &|_| true);
        assert_eq!(r.notice, Notice::None);
    }
    let avg = t.elapsed() / 1000;
    if !cfg!(debug_assertions) {
        assert!(avg < std::time::Duration::from_millis(1), "{avg:?}");
    }
}

// ---- SV ----

fn form() -> Form {
    to_form(&Settings::default())
}

#[test]
fn sv01_default_roundtrip() {
    assert_eq!(validate(&form()), Ok(Settings::default()));
}

#[test]
fn sv02_editor_size() {
    for (v, want) in [
        ("5", None),
        ("73", None),
        ("", None),
        ("abc", None),
        ("6", Some(6)),
        ("72", Some(72)),
        (" 12 ", Some(12)),
        ("012", None),
        ("-1", None),
        ("１２", None),
    ] {
        let f = Form {
            editor_size: v.into(),
            ..form()
        };
        match want {
            Some(n) => assert_eq!(validate(&f).unwrap().editor_font.size_pt, n, "{v:?}"),
            None => assert_eq!(validate(&f), Err(Field::EditorSize), "{v:?}"),
        }
    }
}

#[test]
fn sv03_terminal_size() {
    for (v, want) in [
        ("5", None),
        ("73", None),
        ("", None),
        ("abc", None),
        ("6", Some(6)),
        ("72", Some(72)),
        (" 12 ", Some(12)),
    ] {
        let f = Form {
            terminal_size: v.into(),
            ..form()
        };
        match want {
            Some(n) => assert_eq!(validate(&f).unwrap().terminal_font.size_pt, n, "{v:?}"),
            None => assert_eq!(validate(&f), Err(Field::TerminalSize), "{v:?}"),
        }
    }
}

#[test]
fn sv04_shell() {
    for v in ["", "   ", &"a".repeat(261), "a\"b", "a\tb"] {
        let f = Form {
            shell: v.into(),
            ..form()
        };
        assert_eq!(validate(&f), Err(Field::Shell), "{v:?}");
    }
    let f = Form {
        shell: " pwsh.exe ".into(),
        ..form()
    };
    assert_eq!(validate(&f).unwrap().shell, "pwsh.exe");
    let f = Form {
        shell: "a".repeat(260),
        ..form()
    };
    assert!(validate(&f).is_ok());
}

#[test]
fn sv05_exclude_empty() {
    assert_eq!(validate(&form()).unwrap().exclude, Vec::<String>::new());
    let f = Form {
        exclude: "\r\n  \r\n".into(),
        ..form()
    };
    assert_eq!(validate(&f).unwrap().exclude, Vec::<String>::new());
}

#[test]
fn sv06_exclude_normalize() {
    let f = Form {
        exclude: "target\r\n\r\n  *.log  \r\ntarget".into(),
        ..form()
    };
    assert_eq!(validate(&f).unwrap().exclude, ["target", "*.log"]);
    let f = Form {
        exclude: "a\nb".into(),
        ..form()
    };
    assert_eq!(validate(&f).unwrap().exclude, ["a", "b"]);
}

#[test]
fn sv07_exclude_count() {
    let many = |n: usize| {
        (0..n)
            .map(|i| format!("x{i}"))
            .collect::<Vec<_>>()
            .join("\r\n\r\n")
    };
    let f = Form {
        exclude: many(101),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::ExcludeCount));
    let f = Form {
        exclude: many(100),
        ..form()
    };
    assert_eq!(validate(&f).unwrap().exclude.len(), 100);
}

#[test]
fn sv08_exclude_line_number() {
    let f = Form {
        exclude: "a\r\n\r\n../x\r\nb".into(),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::ExcludeLine(3)));
    let f = Form {
        exclude: "a\n/b".into(),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::ExcludeLine(2)));
}

#[test]
fn sv09_exclude_long_line() {
    let f = Form {
        exclude: format!("a\n{}", "x".repeat(261)),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::ExcludeLine(2)));
    let f = Form {
        exclude: "x".repeat(260),
        ..form()
    };
    assert!(validate(&f).is_ok());
}

#[test]
fn sv10_first_error_wins() {
    let f = Form {
        editor_size: "1".into(),
        shell: "".into(),
        exclude: "/x".into(),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::EditorSize));
    let f = Form {
        terminal_size: "1".into(),
        shell: "".into(),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::TerminalSize));
    let f = Form {
        shell: "".into(),
        exclude: "/x".into(),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::Shell));
    let f = Form {
        editor_size: "1".into(),
        editor_font: "".into(),
        ..form()
    };
    assert_eq!(validate(&f), Err(Field::EditorFont));
}

#[test]
fn sv11_font() {
    for (f, want) in [
        (
            Form {
                editor_font: "".into(),
                ..form()
            },
            Field::EditorFont,
        ),
        (
            Form {
                editor_font: "f".repeat(65),
                ..form()
            },
            Field::EditorFont,
        ),
        (
            Form {
                terminal_font: "".into(),
                ..form()
            },
            Field::TerminalFont,
        ),
    ] {
        assert_eq!(validate(&f), Err(want));
    }
    let f = Form {
        editor_font: "f".repeat(64),
        ..form()
    };
    assert!(validate(&f).is_ok());
}

#[test]
fn sv12_theme_eol_passthrough() {
    for t in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
        for e in [Eol::Lf, Eol::CrLf] {
            let r = validate(&Form {
                theme: t,
                new_file_eol: e,
                ..form()
            })
            .unwrap();
            assert_eq!((r.theme, r.new_file_eol), (t, e));
        }
    }
}

#[test]
fn sv13_diff_single_changes() {
    let base = example_settings();
    let cases: [(Settings, Changes); 7] = [
        (
            Settings {
                theme: ThemeChoice::Light,
                ..base.clone()
            },
            Changes::THEME,
        ),
        (
            Settings {
                editor_font: FontChoice {
                    family: "X".into(),
                    size_pt: 20,
                },
                ..base.clone()
            },
            Changes::EDITOR_FONT,
        ),
        (
            Settings {
                terminal_font: FontChoice {
                    family: "X".into(),
                    size_pt: 20,
                },
                ..base.clone()
            },
            Changes::TERMINAL_FONT,
        ),
        (
            Settings {
                exclude: vec![],
                ..base.clone()
            },
            Changes::EXCLUDE,
        ),
        (
            Settings {
                shell: "x".into(),
                ..base.clone()
            },
            Changes::SHELL,
        ),
        (
            Settings {
                new_file_eol: Eol::CrLf,
                ..base.clone()
            },
            Changes::EOL,
        ),
        (
            Settings {
                git_status: false,
                ..base.clone()
            },
            Changes::GIT_STATUS,
        ),
    ];
    let all = [
        Changes::THEME,
        Changes::EDITOR_FONT,
        Changes::TERMINAL_FONT,
        Changes::EXCLUDE,
        Changes::SHELL,
        Changes::EOL,
        Changes::GIT_STATUS,
    ];
    for (new, want) in cases {
        let d = diff(&base, &new);
        for c in all {
            assert_eq!(d.contains(c), c == want);
        }
        assert!(!d.is_empty());
    }
}

#[test]
fn sv14_diff_font_parts() {
    let a = Settings::default();
    let mut b = a.clone();
    b.editor_font.family = "Consolas".into();
    assert!(diff(&a, &b).contains(Changes::EDITOR_FONT));
    let mut c = a.clone();
    c.editor_font.size_pt = 12;
    let d = diff(&a, &c);
    assert!(d.contains(Changes::EDITOR_FONT) && !d.contains(Changes::TERMINAL_FONT));
}

#[test]
fn sv15_diff_same() {
    assert!(diff(&example_settings(), &example_settings()).is_empty());
}

#[test]
fn sv16_form_roundtrip() {
    let s = example_settings();
    assert_eq!(validate(&to_form(&s)), Ok(s));
    assert_eq!(
        to_form(&example_settings()).exclude,
        "target\r\nnode_modules\r\n*.log\r\ndocs/generated"
    );
}

#[test]
fn exclude_grammar_shared() {
    for (v, ok) in [
        ("target", true),
        ("a/b", true),
        ("*.log", true),
        ("", false),
        ("/a", false),
        ("a/", false),
        ("a//b", false),
        ("..", false),
        ("a/../b", false),
        ("a\\b", false),
        ("a\u{1}", false),
    ] {
        assert_eq!(valid_exclude_item(v), ok, "{v:?}");
    }
}

// ---- SG (git.status) ----

#[test]
fn sg01_git_status_omitted_defaults_true() {
    for src in ["", EXAMPLE, "[git]\n"] {
        let r = ld(src);
        assert!(r.settings.git_status, "{src:?}");
        assert_eq!(r.notice, Notice::None, "{src:?}");
    }
    let r = load(ReadOutcome::NotFound, &|_| false);
    assert!(r.settings.git_status);
    assert_eq!(r.notice, Notice::None);
}

#[test]
fn sg02_git_status_false() {
    for src in ["[git]\nstatus = false\n", "git.status = false\n"] {
        let r = ld(src);
        assert!(!r.settings.git_status, "{src:?}");
        assert_eq!(r.notice, Notice::None, "{src:?}");
    }
}

#[test]
fn sg03_git_status_true() {
    for src in ["[git]\nstatus = true\n", "git.status = true\n"] {
        let r = ld(src);
        assert!(r.settings.git_status, "{src:?}");
        assert_eq!(r.notice, Notice::None, "{src:?}");
    }
}

#[test]
fn sg04_git_status_invalid_types() {
    for v in [
        "\"no\"",
        "\"false\"",
        "\"true\"",
        "1",
        "0",
        "1.0",
        "[false]",
    ] {
        let r = ld(&format!(
            "[appearance]\ntheme = \"dark\"\n[git]\nstatus = {v}\n"
        ));
        assert!(r.settings.git_status, "{v}");
        assert_eq!(r.settings.theme, ThemeChoice::Dark, "{v}");
        assert_eq!(r.notice, w002(&["git.status"]), "{v}");
    }
}

#[test]
fn sg05_git_status_serialize_and_roundtrip() {
    let def_text = serialize(&Settings::default());
    assert!(!def_text.contains("[git]"));
    assert_eq!(serialize(&example_settings()), EXAMPLE);

    let disabled = Settings {
        git_status: false,
        ..Settings::default()
    };
    let disabled_text = serialize(&disabled);
    assert_eq!(
        disabled_text,
        format!("{def_text}\n[git]\nstatus = false\n")
    );

    let ex_disabled = Settings {
        git_status: false,
        ..example_settings()
    };
    let ex_disabled_text = serialize(&ex_disabled);
    assert_eq!(
        ex_disabled_text,
        format!("{EXAMPLE}\n[git]\nstatus = false\n")
    );

    for st in [
        Settings::default(),
        example_settings(),
        disabled,
        ex_disabled,
    ] {
        let text = serialize(&st);
        let r = ld(&text);
        assert_eq!(r.settings, st, "{text}");
        assert_eq!(r.notice, Notice::None, "{text}");
    }
}
