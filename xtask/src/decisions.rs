//! `decisions`：判定記録の保護と必須項目の検査（TBL-006、M-039 §4.6）。
//!
//! 基準（merge-base）からの差分のうち `docs/decisions/DEC-*.md` について、
//! 既存ファイルの変更・削除・改名を失敗にし、追加されたファイルのメタ情報を検査する。

use std::collections::BTreeMap;
use std::path::Path;

use crate::{Outcome, util};

const DIR: &str = "docs/decisions/";

/// 差分 1 件
#[derive(Debug, PartialEq, Eq)]
enum Change {
    Added(String),
    /// 既存の判定記録の変更・削除・改名（パス, 状態）
    Touched(String, String),
}

/// `DEC-*.md`（直下）か
fn is_dec(path: &str) -> bool {
    path.strip_prefix(DIR)
        .is_some_and(|f| !f.contains('/') && f.starts_with("DEC-") && f.ends_with(".md"))
}

/// `git diff --name-status -M` の出力を分類する。DEC 以外（テンプレート・BP 文書）は無視する。
fn classify(name_status: &str) -> Vec<Change> {
    let mut out = Vec::new();
    for line in name_status.lines() {
        let mut f = line.split('\t');
        let (Some(st), Some(a)) = (f.next(), f.next()) else {
            continue;
        };
        let b = f.next();
        match st.chars().next() {
            Some('A') if is_dec(a) => out.push(Change::Added(a.to_string())),
            Some('M' | 'D' | 'T') if is_dec(a) => {
                out.push(Change::Touched(a.to_string(), st.to_string()));
            }
            Some('R') => {
                if is_dec(a) {
                    out.push(Change::Touched(a.to_string(), st.to_string()));
                } else if let Some(b) = b.filter(|b| is_dec(b)) {
                    out.push(Change::Added(b.to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// メタ情報の最上位のキー 1 件
#[derive(Debug, PartialEq, Eq)]
struct Key {
    name: String,
    value: String,
    /// 次の行以降にインデントされた子（サブキー・`- ` の要素）があるか
    children: bool,
}

/// 先頭の `---` で囲まれたメタ情報の最上位のキー。囲みが無ければ `None`
fn front_matter(src: &str) -> Option<Vec<Key>> {
    let mut lines = src.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut keys: Vec<Key> = Vec::new();
    for l in lines {
        if l.trim_end() == "---" {
            return Some(keys);
        }
        if l.starts_with([' ', '\t']) || l.starts_with('-') {
            if let Some(k) = keys.last_mut() {
                k.children = true;
            }
        } else if let Some((k, v)) = l.split_once(':')
            && !k.starts_with('#')
        {
            keys.push(Key {
                name: k.trim().to_string(),
                value: v.trim().to_string(),
                children: false,
            });
        }
    }
    None // 閉じの `---` が無い
}

fn unquote(s: &str) -> &str {
    s.trim().trim_matches(['"', '\''])
}

const COMMON: &[&str] = &[
    "id",
    "type",
    "date",
    "decided_by",
    "target",
    "result",
    "rationale",
    "measurement_ids",
    "refs",
];

/// type ごとの追加の必須キーと、result の列挙
fn type_spec(ty: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    Some(match ty {
        "feature_adoption" => (
            &["value", "impact"],
            &["adopt", "optional", "redesign", "postpone", "reject"],
        ),
        "release" => (
            &[
                "app_version",
                "open_critical_high",
                "ac_result",
                "formal_measurement_id",
                "exceptions",
                "deps_audit",
                "signing",
            ],
            &["release", "hold", "reject"],
        ),
        "exception" => (
            &[
                "metric",
                "measured",
                "budget",
                "baseline",
                "cause",
                "approval_reason",
                "resolve_by",
                "valid_until_release",
            ],
            &["approved", "denied"],
        ),
        "revocation" => (&[], &[]),
        _ => return None,
    })
}

/// `DEC-NNNN_slug.md` の `DEC-NNNN`
fn id_of_name(file: &str) -> Option<&str> {
    let id = file.get(..8)?;
    let digits = id.strip_prefix("DEC-")?;
    (digits.len() == 4
        && digits.bytes().all(|b| b.is_ascii_digit())
        && file[8..].starts_with('_')
        && file.ends_with(".md"))
    .then_some(id)
}

/// 追加された 1 ファイルの検査。問題の説明の一覧を返す（空なら合格）
fn validate(file: &str, src: &str) -> Vec<String> {
    let mut p = Vec::new();
    let name_id = id_of_name(file);
    if name_id.is_none() {
        p.push(format!(
            "file name must be DEC-<4 digits>_<slug>.md: {file}"
        ));
    }
    let Some(keys) = front_matter(src) else {
        p.push("front matter (--- ... ---) not found".to_string());
        return p;
    };
    let get = |n: &str| keys.iter().find(|k| k.name == n);
    for k in COMMON {
        if get(k).is_none() {
            p.push(format!("missing key: {k}"));
        }
    }
    if let (Some(id), Some(k)) = (name_id, get("id"))
        && unquote(&k.value) != id
    {
        p.push(format!("id {} does not match file name {id}", k.value));
    }
    let Some(ty) = get("type").map(|k| unquote(&k.value)) else {
        return p;
    };
    let Some((required, results)) = type_spec(ty) else {
        p.push(format!("unknown type: {ty}"));
        return p;
    };
    for k in required {
        if get(k).is_none() {
            p.push(format!("missing key for type {ty}: {k}"));
        }
    }
    if let Some(r) = get("result").map(|k| unquote(&k.value))
        && !results.is_empty()
        && !results.contains(&r)
    {
        p.push(format!("result '{r}' is not valid for type {ty}"));
    }
    if ty == "revocation" {
        let empty = get("refs").is_none_or(|k| {
            let v = k.value.trim().trim_start_matches('[').trim_end_matches(']');
            v.trim().is_empty() && !k.children
        });
        if empty {
            p.push("revocation requires non-empty refs".to_string());
        }
    }
    p
}

/// ファイル名の一覧から、同じ番号を持つものを `(番号, ファイル名の一覧)` で返す
fn duplicates(files: &[String]) -> Vec<(String, Vec<String>)> {
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in files {
        if let Some(id) = id_of_name(f) {
            by.entry(id.to_string()).or_default().push(f.clone());
        }
    }
    by.into_iter().filter(|(_, v)| v.len() > 1).collect()
}

/// 基準のコミットを決める：`--base` → `GITHUB_BASE_REF`（`origin/<値>`）→ `origin/main` → `main`
fn resolve_base(root: &Path, base: Option<&str>) -> Result<String, String> {
    let mut cands: Vec<String> = Vec::new();
    if let Some(b) = base {
        cands.push(b.to_string());
    } else {
        if let Ok(r) = std::env::var("GITHUB_BASE_REF")
            && !r.is_empty()
        {
            cands.push(format!("origin/{r}"));
        }
        cands.push("origin/main".to_string());
        cands.push("main".to_string());
    }
    let mut last = String::from("no candidate");
    for c in &cands {
        match util::capture(root, "git", &["rev-parse", "--verify", "--quiet", c]) {
            Ok(o) if o.ok() => {
                let mb = util::capture(root, "git", &["merge-base", c, "HEAD"])?;
                if mb.ok() {
                    return Ok(mb.stdout.trim().to_string());
                }
                last = format!("git merge-base {c} HEAD failed: {}", mb.stderr.trim());
            }
            Ok(_) => last = format!("base ref not found: {c}"),
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

pub fn run(root: &Path, base: Option<&str>) -> Outcome {
    let mb = match resolve_base(root, base) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("decisions: cannot resolve base: {e} (use --base <ref>)");
            return Outcome::Error;
        }
    };
    let diff = util::capture(
        root,
        "git",
        &[
            "-c",
            "core.quotepath=off",
            "diff",
            "--name-status",
            "-M",
            &mb,
            "--",
            DIR,
        ],
    );
    let untracked = util::capture(
        root,
        "git",
        &[
            "-c",
            "core.quotepath=off",
            "ls-files",
            "--others",
            "--exclude-standard",
            DIR,
        ],
    );
    let (diff, untracked) = match (diff, untracked) {
        (Ok(a), Ok(b)) if a.ok() && b.ok() => (a.stdout, b.stdout),
        (Ok(a), Ok(b)) => {
            eprintln!(
                "decisions: git failed: {} {}",
                a.stderr.trim(),
                b.stderr.trim()
            );
            return Outcome::Error;
        }
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("decisions: {e}");
            return Outcome::Error;
        }
    };
    let mut text = diff;
    for u in untracked.lines() {
        text.push_str(&format!("A\t{u}\n"));
    }
    let mut changes = classify(&text);
    changes.dedup();

    let mut fails: Vec<(String, String)> = Vec::new();
    let mut checked = 0;
    let mut added: Vec<String> = Vec::new();
    for c in &changes {
        match c {
            Change::Touched(p, st) => {
                fails.push((
                    p.clone(),
                    format!("existing decision record changed ({st})"),
                ));
            }
            Change::Added(p) => {
                if added.contains(p) {
                    continue;
                }
                added.push(p.clone());
                checked += 1;
                match std::fs::read_to_string(root.join(p)) {
                    Ok(s) => {
                        let f = p.strip_prefix(DIR).unwrap_or(p);
                        fails.extend(validate(f, &s).into_iter().map(|d| (p.clone(), d)));
                    }
                    Err(e) => fails.push((p.clone(), format!("cannot read: {e}"))),
                }
            }
        }
    }
    if checked > 0 {
        let on_disk: Vec<String> = std::fs::read_dir(root.join(DIR))
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.starts_with("DEC-") && n.ends_with(".md"))
                    .collect()
            })
            .unwrap_or_default();
        for (id, files) in duplicates(&on_disk) {
            for f in files {
                let p = format!("{DIR}{f}");
                if added.contains(&p) {
                    fails.push((p, format!("duplicate decision number {id}")));
                }
            }
        }
    }
    for (p, d) in &fails {
        eprintln!("{p}:1: decisions {d}");
    }
    if fails.is_empty() {
        println!("decisions: {checked} records to check, 0 violations");
        Outcome::Ok
    } else {
        println!("decisions: {} violation(s)", fails.len());
        Outcome::Fail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXC: &str = "---\nid: DEC-0003\ntype: exception\ndate: 2026-12-10T21:00:00+09:00\ndecided_by: PO\ntarget: x\nresult: approved\nrationale: r\nmeasurement_ids: [MR-1]\nrefs: []\nmetric: m\nmeasured: 31.8\nbudget: 30\nbaseline: 29.6\ncause: c\napproval_reason: a\nresolve_by: 0.3.0\nvalid_until_release: 0.3.0\n---\n\n## 詳細\n";

    #[test]
    fn c01_parse_front_matter() {
        let k = front_matter(
            "---\nid: DEC-0001\nimpact:\n  startup_ms: 1\nrefs: [a, b]\n---\nbody: x\n",
        )
        .unwrap();
        let names: Vec<&str> = k.iter().map(|k| k.name.as_str()).collect();
        assert_eq!(names, ["id", "impact", "refs"]);
        assert!(k[1].children && !k[0].children);
        assert_eq!(k[2].value, "[a, b]");
        assert!(front_matter("no front matter").is_none());
        assert!(front_matter("---\nid: x\n").is_none());
        assert!(validate("DEC-0003_x.md", EXC).is_empty());
    }

    #[test]
    fn c02_missing_common_key() {
        let s = EXC.replace("rationale: r\n", "");
        assert_eq!(validate("DEC-0003_x.md", &s), ["missing key: rationale"]);
    }

    #[test]
    fn c03_missing_type_key() {
        let s = EXC.replace("approval_reason: a\n", "");
        assert_eq!(
            validate("DEC-0003_x.md", &s),
            ["missing key for type exception: approval_reason"]
        );
        let s = EXC.replace("result: approved", "result: adopt");
        assert_eq!(validate("DEC-0003_x.md", &s).len(), 1);
    }

    #[test]
    fn c04_id_filename_mismatch() {
        assert_eq!(validate("DEC-0004_x.md", EXC).len(), 1);
        assert_eq!(validate("DEC-3_x.md", EXC).len(), 1);
        assert_eq!(validate("DEC-0003.md", EXC).len(), 1);
    }

    #[test]
    fn c05_duplicate_number() {
        let f = ["DEC-0001_a.md", "DEC-0001_b.md", "DEC-0002_c.md", "x.md"].map(String::from);
        let d = duplicates(&f);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, "DEC-0001");
    }

    #[test]
    fn c06_template_change_allowed() {
        let ns = "M\tdocs/decisions/_template_release.md\nA\tdocs/decisions/_template_exception.md\nM\tdocs/decisions/BP-102_x.md\n";
        assert!(classify(ns).is_empty());
    }

    #[test]
    fn c07_modify_delete_rename_detected() {
        let ns = "M\tdocs/decisions/DEC-0001_a.md\nD\tdocs/decisions/DEC-0002_b.md\nR100\tdocs/decisions/DEC-0003_c.md\tdocs/decisions/DEC-0009_c.md\nA\tdocs/decisions/DEC-0010_n.md\nR90\tdocs/decisions/_template_x.md\tdocs/decisions/DEC-0011_y.md\n";
        let c = classify(ns);
        assert_eq!(c.len(), 5);
        assert!(matches!(&c[0], Change::Touched(_, s) if s == "M"));
        assert!(matches!(&c[1], Change::Touched(_, s) if s == "D"));
        assert!(matches!(&c[2], Change::Touched(p, _) if p.ends_with("DEC-0003_c.md")));
        assert_eq!(c[3], Change::Added("docs/decisions/DEC-0010_n.md".into()));
        assert_eq!(c[4], Change::Added("docs/decisions/DEC-0011_y.md".into()));
    }

    #[test]
    fn c08_revocation_without_refs() {
        let rev = "---\nid: DEC-0005\ntype: revocation\ndate: d\ndecided_by: PO\ntarget: t\nresult: revoked\nrationale: r\nmeasurement_ids: []\nrefs: []\n---\n";
        assert_eq!(
            validate("DEC-0005_x.md", rev),
            ["revocation requires non-empty refs"]
        );
        let ok = rev.replace("refs: []", "refs: [DEC-0003]");
        assert!(validate("DEC-0005_x.md", &ok).is_empty());
        let ok2 = rev.replace("refs: []", "refs:\n  - DEC-0003");
        assert!(validate("DEC-0005_x.md", &ok2).is_empty());
    }
}
