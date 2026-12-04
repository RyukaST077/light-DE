//! `scan`：ソース検査（M-039 §4.2）。規則は `xtask/scan-rules.toml`。
//!
//! Rust のソースをトークンに分け、コメント・文字列・文字リテラルの中は見ずに識別子を検査する。
//! 失敗は `<path>:<line>: <rule-id> <detail>` で標準エラーへ出す。

use std::fs;
use std::path::Path;

use ulide_core::settings::toml::{self, Value};

use crate::Outcome;

/// 検査の規則 1 件
#[derive(Debug, Default, Clone)]
struct Rule {
    id: String,
    kind: String,
    ident: Vec<String>,
    prefix: Vec<String>,
    path: Vec<String>,
    allow: Vec<String>,
    skip: Vec<String>,
    extra: Vec<String>,
}

/// 違反 1 件
#[derive(Debug, PartialEq, Eq)]
struct Violation {
    path: String,
    line: u32,
    rule: String,
    detail: String,
}

/// `rules.<id>.<key>` の一覧から規則を作る
fn load_rules(src: &str) -> Result<Vec<Rule>, String> {
    let kv = toml::parse(src).map_err(|e| format!("scan-rules.toml:{}: syntax error", e.line))?;
    let mut rules: Vec<Rule> = Vec::new();
    for (key, val) in kv {
        let Some(rest) = key.strip_prefix("rules.") else {
            continue;
        };
        let Some((id, field)) = rest.rsplit_once('.') else {
            continue;
        };
        if rules.last().is_none_or(|r| r.id != id) {
            rules.push(Rule {
                id: id.to_string(),
                kind: "source".to_string(),
                ..Rule::default()
            });
        }
        let r = rules.last_mut().expect("just pushed");
        let strs = |v: &Value| -> Vec<String> {
            match v {
                Value::Array(a) => a
                    .iter()
                    .filter_map(|x| match x {
                        Value::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            }
        };
        match field {
            "kind" => {
                if let Value::Str(s) = &val {
                    r.kind = s.clone();
                }
            }
            "ident" => r.ident = strs(&val),
            "prefix" => r.prefix = strs(&val),
            "path" => r.path = strs(&val),
            "allow" => r.allow = strs(&val),
            "skip" => r.skip = strs(&val),
            "extra" => r.extra = strs(&val),
            _ => {}
        }
    }
    Ok(rules)
}

/// `dir/**`（配下すべて）か完全一致
fn glob_match(pat: &str, path: &str) -> bool {
    match pat.strip_suffix("/**") {
        Some(dir) => path.strip_prefix(dir).is_some_and(|r| r.starts_with('/')),
        None => pat == path,
    }
}

fn allowed(rule: &Rule, path: &str) -> bool {
    rule.allow.iter().any(|g| glob_match(g, path))
}

/// トークン（識別子か `::`）と行番号
struct Tok {
    line: u32,
    text: String,
}

/// Rust のソースを識別子と `::` に分ける。コメント・文字列・文字リテラルは読み飛ばす。
fn tokenize(src: &str) -> Vec<Tok> {
    let c: Vec<char> = src.chars().collect();
    let n = c.len();
    let mut out = Vec::new();
    let (mut i, mut line) = (0usize, 1u32);
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    while i < n {
        let ch = c[i];
        if ch == '\n' {
            line += 1;
            i += 1;
        } else if ch == '/' && at(i + 1) == '/' {
            while i < n && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && at(i + 1) == '*' {
            let mut depth = 1;
            i += 2;
            while i < n && depth > 0 {
                if c[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                } else {
                    if c[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if ch == '"' {
            i = skip_string(&c, i + 1, &mut line);
        } else if ch == '\'' {
            // 文字リテラルか、ライフタイム／ラベルか
            if at(i + 1) == '\\' {
                i = skip_char(&c, i + 1);
            } else if at(i + 2) == '\'' && at(i + 1) != '\'' {
                i += 3;
            } else {
                i += 1; // ライフタイム：続く識別子は通常どおり読む
            }
        } else if ch.is_alphabetic() || ch == '_' {
            let s = i;
            while i < n && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            let word: String = c[s..i].iter().collect();
            match (word.as_str(), at(i)) {
                ("b" | "c", '"') => i = skip_string(&c, i + 1, &mut line),
                ("b", '\'') => i = skip_char(&c, i + 1),
                ("r" | "br" | "cr", '"' | '#') => {
                    let mut j = i;
                    while at(j) == '#' {
                        j += 1;
                    }
                    if at(j) == '"' {
                        i = skip_raw(&c, j + 1, j - i, &mut line);
                    } else {
                        out.push(Tok { line, text: word });
                    }
                }
                _ => out.push(Tok { line, text: word }),
            }
        } else if ch == ':' && at(i + 1) == ':' {
            out.push(Tok {
                line,
                text: "::".to_string(),
            });
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

/// `"` の次から、閉じの `"` の次まで（`\` のエスケープあり）
fn skip_string(c: &[char], mut i: usize, line: &mut u32) -> usize {
    while i < c.len() {
        match c[i] {
            '\\' => {
                if c.get(i + 1) == Some(&'\n') {
                    *line += 1;
                }
                i += 2;
            }
            '"' => return i + 1,
            ch => {
                if ch == '\n' {
                    *line += 1;
                }
                i += 1;
            }
        }
    }
    i
}

/// 文字リテラルの `\` の位置から、閉じの `'` の次まで
fn skip_char(c: &[char], mut i: usize) -> usize {
    i += 2; // `\` と次の 1 文字
    while i < c.len() && c[i] != '\'' && c[i] != '\n' {
        i += 1;
    }
    (i + 1).min(c.len())
}

/// 生文字列の本文（`"` の次）から、`"` + `#`×hashes の次まで
fn skip_raw(c: &[char], mut i: usize, hashes: usize, line: &mut u32) -> usize {
    while i < c.len() {
        if c[i] == '\n' {
            *line += 1;
        }
        if c[i] == '"' && (1..=hashes).all(|k| c.get(i + k) == Some(&'#')) {
            return i + 1 + hashes;
        }
        i += 1;
    }
    i
}

/// 1 つの `.rs` ファイルを source 規則で検査する
fn scan_source(rel: &str, src: &str, rules: &[Rule]) -> Vec<Violation> {
    let active: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.kind == "source" && !allowed(r, rel))
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let toks = tokenize(src);
    let mut v = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        if t.text == "::" {
            continue;
        }
        for r in &active {
            let hit = r.ident.contains(&t.text) || r.prefix.iter().any(|p| t.text.starts_with(p));
            if hit {
                v.push(Violation {
                    path: rel.to_string(),
                    line: t.line,
                    rule: r.id.clone(),
                    detail: t.text.clone(),
                });
            }
            for p in &r.path {
                let parts: Vec<&str> = p.split("::").collect();
                let matches = parts.iter().enumerate().all(|(j, part)| {
                    toks.get(k + 2 * j).is_some_and(|x| x.text == *part)
                        && (j == 0 || toks[k + 2 * j - 1].text == "::")
                });
                if matches {
                    v.push(Violation {
                        path: rel.to_string(),
                        line: t.line,
                        rule: r.id.clone(),
                        detail: p.clone(),
                    });
                }
            }
        }
    }
    v
}

/// crate の入口に `#![forbid(unsafe_code)]` があるか
fn check_forbid(rel: &str, src: &str, rule: &Rule) -> Option<Violation> {
    let flat: String = src.chars().filter(|c| !c.is_whitespace()).collect();
    if flat.contains("#![forbid(unsafe_code)]") {
        None
    } else {
        Some(Violation {
            path: rel.to_string(),
            line: 1,
            rule: rule.id.clone(),
            detail: "missing #![forbid(unsafe_code)]".to_string(),
        })
    }
}

/// `Cargo.toml` の文字列リテラルを cargo-feature 規則で検査する
fn scan_cargo(rel: &str, src: &str, rules: &[Rule]) -> Vec<Violation> {
    let mut v = Vec::new();
    for (n, text) in src.lines().enumerate() {
        let mut rest = text;
        // `#` のコメントは引用符の外のものだけ落とす
        while let Some(a) = rest.find(['"', '#']) {
            if rest.as_bytes()[a] == b'#' {
                break;
            }
            let after = &rest[a + 1..];
            let Some(b) = after.find('"') else { break };
            let lit = &after[..b];
            for r in rules.iter().filter(|r| r.kind == "cargo-feature") {
                if r.ident.iter().any(|x| x == lit) || r.prefix.iter().any(|p| lit.starts_with(p)) {
                    v.push(Violation {
                        path: rel.to_string(),
                        line: n as u32 + 1,
                        rule: r.id.clone(),
                        detail: lit.to_string(),
                    });
                }
            }
            rest = &after[b + 1..];
        }
    }
    v
}

/// ディレクトリを辿って `.rs` を集める（`target`・`prototype`・隠しは除く）
fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, std::path::PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "target" || name == "prototype" || name.starts_with('.') {
            continue;
        }
        let r = format!("{rel}/{name}");
        let p = e.path();
        if p.is_dir() {
            collect(&p, &r, out);
        } else if name.ends_with(".rs") {
            out.push((r, p));
        }
    }
}

pub fn run(root: &Path) -> Outcome {
    let rules_path = root.join("xtask/scan-rules.toml");
    let rules = match fs::read_to_string(&rules_path)
        .map_err(|e| format!("cannot read xtask/scan-rules.toml: {e}"))
        .and_then(|s| load_rules(&s))
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("scan: {e}");
            return Outcome::Error;
        }
    };
    let mut viol = Vec::new();
    let mut files = Vec::new();
    collect(&root.join("crates"), "crates", &mut files);
    for (rel, p) in &files {
        match fs::read_to_string(p) {
            Ok(s) => viol.extend(scan_source(rel, &s, &rules)),
            Err(e) => {
                eprintln!("scan: cannot read {rel}: {e}");
                return Outcome::Error;
            }
        }
    }
    // crate の入口と Cargo.toml
    let mut cargo = vec!["Cargo.toml".to_string()];
    let mut entries: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir(root.join("crates")) {
        let mut names: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            cargo.push(format!("crates/{name}/Cargo.toml"));
            for rule in rules.iter().filter(|r| r.kind == "forbid-attr") {
                if rule.skip.contains(&name) {
                    continue;
                }
                for f in ["lib.rs", "main.rs"] {
                    let rel = format!("crates/{name}/src/{f}");
                    if root.join(&rel).is_file() {
                        entries.push(rel);
                    }
                }
            }
        }
    }
    for rule in rules.iter().filter(|r| r.kind == "forbid-attr") {
        let mut targets = entries.clone();
        targets.extend(rule.extra.iter().cloned());
        for rel in targets {
            match fs::read_to_string(root.join(&rel)) {
                Ok(s) => viol.extend(check_forbid(&rel, &s, rule)),
                Err(e) => {
                    eprintln!("scan: cannot read {rel}: {e}");
                    return Outcome::Error;
                }
            }
        }
    }
    for rel in cargo {
        if let Ok(s) = fs::read_to_string(root.join(&rel)) {
            viol.extend(scan_cargo(&rel, &s, &rules));
        }
    }
    for v in &viol {
        eprintln!("{}:{}: {} {}", v.path, v.line, v.rule, v.detail);
    }
    if viol.is_empty() {
        println!("scan: {} files checked, 0 violations", files.len());
        Outcome::Ok
    } else {
        println!("scan: {} violation(s)", viol.len());
        Outcome::Fail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Vec<Rule> {
        load_rules(include_str!("../scan-rules.toml")).expect("rules")
    }

    fn ids(rel: &str, src: &str) -> Vec<(String, u32)> {
        scan_source(rel, src, &rules())
            .into_iter()
            .map(|v| (v.rule, v.line))
            .collect()
    }

    #[test]
    fn s01_unsafe_detected_with_line() {
        let r = ids("crates/core/src/a.rs", "fn f() {\n    unsafe { g() }\n}");
        assert_eq!(r, vec![("unsafe-code".to_string(), 2)]);
    }

    #[test]
    fn s02_comments_ignored() {
        let src = "// unsafe\n/// unsafe doc\n/* unsafe /* nested unsafe */ unsafe */\nfn f() {}";
        assert!(ids("crates/core/src/a.rs", src).is_empty());
    }

    #[test]
    fn s03_strings_ignored() {
        let src = r####"
let a = "unsafe ShellExecute";
let b = "esc \" unsafe";
let c = r"unsafe";
let d = r#"say "unsafe" here"#;
let e = br##"unsafe "# still"##;
let f = b"unsafe";
"####;
        assert!(ids("crates/core/src/a.rs", src).is_empty());
    }

    #[test]
    fn s04_prefix_match() {
        let r = ids(
            "crates/core/src/a.rs",
            "RegSetValueExW(); RegCreateKeyExW(); RegGetValueW();",
        );
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|(id, _)| id == "registry-write"));
    }

    #[test]
    fn s05_std_net_path() {
        assert_eq!(
            ids("crates/core/src/a.rs", "use std::net::TcpStream;").len(),
            1
        );
        assert_eq!(ids("crates/core/src/a.rs", "use std :: net;").len(), 1);
        assert!(ids("crates/core/src/a.rs", "use std::io; let net = 1;").is_empty());
    }

    #[test]
    fn s06_allow_exceptions() {
        assert!(ids("crates/platform-win32/src/x.rs", "unsafe { }").is_empty());
        assert!(ids("crates/term/tests/vt23_memory.rs", "unsafe impl X {}").is_empty());
        assert_eq!(
            ids("crates/platform-win32/src/theme.rs", "WinExec();").len(),
            1
        );
        assert!(ids("crates/platform-win32/src/pty.rs", "CreateProcessW();").is_empty());
        assert!(ids("crates/perf/src/main.rs", "WSAStartup(); unsafe {}").is_empty());
        assert_eq!(ids("crates/ui/src/a.rs", "CreateProcessW();").len(), 1);
    }

    #[test]
    fn s07_missing_forbid() {
        let rule = rules()
            .into_iter()
            .find(|r| r.id == "forbid-unsafe")
            .unwrap();
        assert!(check_forbid("a/lib.rs", "//! x\n#![forbid(unsafe_code)]\n", &rule).is_none());
        assert!(check_forbid("a/lib.rs", "#![ forbid( unsafe_code ) ]", &rule).is_none());
        let v = check_forbid("a/lib.rs", "//! x\n", &rule).unwrap();
        assert_eq!((v.line, v.rule.as_str()), (1, "forbid-unsafe"));
    }

    #[test]
    fn s08_cargo_features() {
        let src = "[dependencies.windows]\nfeatures = [\"Win32_Foundation\", \"Win32_Networking_WinSock\"]\n# \"Win32_Networking_X\"\nx = [\"Win32_System_Com_Urlmon\"]\n";
        let v = scan_cargo("Cargo.toml", src, &rules());
        let lines: Vec<u32> = v.iter().map(|v| v.line).collect();
        assert_eq!(lines, vec![2, 4]);
    }

    #[test]
    fn s09_lifetimes_and_chars() {
        let src = "fn f<'a>(x: &'a str) -> &'a str { let c = '\"'; let d = '\\n'; let e = '\\u{1F600}'; let q = '\\''; x }\nunsafe {}";
        let r = ids("crates/core/src/a.rs", src);
        assert_eq!(r, vec![("unsafe-code".to_string(), 2)]);
        // 文字リテラルの `"` が文字列の開始と誤認されない
        assert_eq!(
            ids("crates/core/src/a.rs", "let c = '\"'; unsafe {}").len(),
            1
        );
    }

    #[test]
    fn s10_rules_load() {
        let r = rules();
        assert_eq!(r.len(), 6);
        assert_eq!(r[0].id, "unsafe-code");
        assert!(glob_match("crates/perf/**", "crates/perf/src/a.rs"));
        assert!(!glob_match("crates/perf/**", "crates/perfx/a.rs"));
    }
}
