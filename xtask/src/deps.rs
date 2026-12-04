//! `deps-direction`：crate 間の依存の向きの検査（M-039 §4.3）。
//!
//! `cargo metadata --no-deps` の結果から、禁止された依存の辺を探す。dev-dependencies は対象外。

use std::path::Path;

use crate::{Outcome, json, util};

/// 依存してはいけない相手の一覧（`from` の名前 → 禁止先。末尾 `*` は前方一致）
const FORBIDDEN: &[(&str, &[&str])] = &[
    (
        "ulide-core",
        &[
            "ulide-ui",
            "ulide-platform-win32",
            "ulide-app",
            "windows",
            "windows-core",
        ],
    ),
    (
        "ulide-term",
        &[
            "ulide-ui",
            "ulide-platform-win32",
            "ulide-app",
            "windows",
            "windows-core",
        ],
    ),
    ("ulide-ui", &["ulide-platform-win32", "ulide-app"]),
];

/// 禁止の辺 `(from, to)` を返す。入力は `(パッケージ名, 依存名の一覧)`
fn check(pkgs: &[(String, Vec<String>)]) -> Vec<(String, String)> {
    let mut v = Vec::new();
    for (pkg, deps) in pkgs {
        for d in deps {
            let bad = if pkg == "ulide-platform" {
                // 抽象の層は他の ulide-* に依存しない
                d.starts_with("ulide-")
            } else {
                FORBIDDEN
                    .iter()
                    .any(|(from, tos)| from == pkg && tos.contains(&d.as_str()))
            };
            if bad {
                v.push((pkg.clone(), d.clone()));
            }
        }
    }
    v
}

/// `cargo metadata` の JSON から `(パッケージ名, マニフェストのパス, 依存名)` を取る（dev は除く）
fn parse_metadata(src: &str) -> Result<Vec<(String, String, Vec<String>)>, String> {
    let j = json::parse(src)?;
    let pkgs = j
        .get("packages")
        .and_then(|p| p.as_arr())
        .ok_or("metadata: no packages")?;
    let mut out = Vec::new();
    for p in pkgs {
        let Some(name) = p.str_of("name") else {
            continue;
        };
        if !name.starts_with("ulide-") {
            continue;
        }
        let manifest = p.str_of("manifest_path").unwrap_or("").to_string();
        let deps = p
            .get("dependencies")
            .and_then(|d| d.as_arr())
            .unwrap_or(&[])
            .iter()
            .filter(|d| d.str_of("kind") != Some("dev"))
            .filter_map(|d| d.str_of("name").map(str::to_string))
            .collect();
        out.push((name.to_string(), manifest, deps));
    }
    Ok(out)
}

/// 絶対パスのマニフェストをルートからの相対（`/` 区切り）にする
fn rel_manifest(root: &Path, manifest: &str) -> String {
    let m = manifest.replace('\\', "/");
    let r = root.to_string_lossy().replace('\\', "/");
    m.strip_prefix(&format!("{}/", r.trim_end_matches('/')))
        .unwrap_or(&m)
        .to_string()
}

pub fn run(root: &Path) -> Outcome {
    let out = match util::capture(
        root,
        "cargo",
        &["metadata", "--format-version", "1", "--no-deps"],
    ) {
        Ok(o) if o.ok() => o,
        Ok(o) => {
            eprintln!("deps-direction: cargo metadata failed: {}", o.stderr.trim());
            return Outcome::Error;
        }
        Err(e) => {
            eprintln!("deps-direction: {e}");
            return Outcome::Error;
        }
    };
    let parsed = match parse_metadata(&out.stdout) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("deps-direction: {e}");
            return Outcome::Error;
        }
    };
    let pkgs: Vec<(String, Vec<String>)> = parsed
        .iter()
        .map(|(n, _, d)| (n.clone(), d.clone()))
        .collect();
    let bad = check(&pkgs);
    for (from, to) in &bad {
        let path = parsed
            .iter()
            .find(|(n, _, _)| n == from)
            .map(|(_, m, _)| rel_manifest(root, m))
            .unwrap_or_default();
        eprintln!("{path}:1: deps-direction {from} -> {to}");
    }
    if bad.is_empty() {
        println!(
            "deps-direction: {} crates checked, 0 violations",
            pkgs.len()
        );
        Outcome::Ok
    } else {
        println!("deps-direction: {} violation(s)", bad.len());
        Outcome::Fail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, deps: &[&str]) -> (String, Vec<String>) {
        (
            name.to_string(),
            deps.iter().map(|s| s.to_string()).collect(),
        )
    }

    #[test]
    fn d01_forbidden_edge_detected() {
        let v = check(&[
            p("ulide-core", &["ulide-ui"]),
            p("ulide-term", &["ulide-platform-win32", "ulide-app"]),
            p("ulide-ui", &["ulide-app"]),
            p("ulide-platform", &["ulide-core"]),
        ]);
        assert_eq!(v.len(), 5);
        assert_eq!(v[0], ("ulide-core".to_string(), "ulide-ui".to_string()));
    }

    #[test]
    fn d02_allowed_edges_pass() {
        let v = check(&[
            p(
                "ulide-app",
                &["ulide-ui", "ulide-core", "ulide-platform-win32", "windows"],
            ),
            p("ulide-ui", &["ulide-core", "ulide-platform", "ulide-term"]),
            p(
                "ulide-platform-win32",
                &["ulide-platform", "windows", "windows-core"],
            ),
            p(
                "ulide-perf",
                &["ulide-core", "ulide-ui", "ulide-app", "windows"],
            ),
            p("ulide-platform", &["serde"]),
            p("ulide-core", &["ropey"]),
        ]);
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn d03_windows_dep_in_core_detected() {
        let v = check(&[
            p("ulide-core", &["windows"]),
            p("ulide-term", &["windows-core"]),
        ]);
        assert_eq!(v.len(), 2);
    }

    #[test]
    fn d04_dev_deps_ignored() {
        let src = r#"{"packages":[
          {"name":"ulide-core","manifest_path":"C:/r/crates/core/Cargo.toml","dependencies":[
            {"name":"ulide-ui","kind":"dev"},{"name":"ropey","kind":null},{"name":"cc","kind":"build"}]},
          {"name":"serde","dependencies":[]}]}"#;
        let r = parse_metadata(src).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].2, vec!["ropey".to_string(), "cc".to_string()]);
        assert_eq!(
            rel_manifest(Path::new("C:/r"), &r[0].1),
            "crates/core/Cargo.toml"
        );
    }
}
