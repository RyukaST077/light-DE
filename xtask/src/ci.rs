//! `ci`：品質ゲートの全段（BAT-003・BAT-004、M-039 §4.1、contracts/xtask-cli.md §1）。
//!
//! 段は順に全部実行し（途中で失敗しても残りを続けて全部の結果を出す）、1 段 1 行で結果を出す。
//! 失敗が 1 つでもあれば 1、それ以外で実行できなかった段があれば 2、全部合格なら 0。

use std::path::Path;
use std::time::Instant;

use crate::Outcome;
use crate::util;

/// 段の名前と実行
struct Step {
    name: &'static str,
    run: fn(&Path) -> Outcome,
}

fn cargo(root: &Path, args: &[&str]) -> Outcome {
    match util::status(root, "cargo", args) {
        Ok(0) => Outcome::Ok,
        Ok(_) => Outcome::Fail,
        Err(e) => {
            eprintln!("{e}");
            Outcome::Error
        }
    }
}

const STEPS: [Step; 9] = [
    Step {
        name: "fmt",
        run: |r| cargo(r, &["fmt", "--all", "--", "--check"]),
    },
    Step {
        name: "clippy",
        run: |r| {
            cargo(
                r,
                &[
                    "clippy",
                    "--workspace",
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ],
            )
        },
    },
    Step {
        name: "test",
        run: |r| cargo(r, &["test", "--workspace", "--no-fail-fast"]),
    },
    Step {
        name: "scan",
        run: crate::scan::run,
    },
    Step {
        name: "deps-direction",
        run: crate::deps::run,
    },
    Step {
        name: "decisions",
        run: |r| crate::decisions::run(r, None),
    },
    Step {
        name: "audit",
        run: crate::audit::run,
    },
    Step {
        name: "build",
        run: |r| cargo(r, &["build", "--release", "-p", "ulide-app"]),
    },
    Step {
        name: "package-check",
        run: |r| crate::package::run(r, true, None),
    },
];

/// 段の結果の表示名
fn label(o: Outcome) -> &'static str {
    match o {
        Outcome::Ok => "ok",
        Outcome::Fail => "fail",
        Outcome::Error => "error",
    }
}

/// 全体の結果：fail が 1 つでもあれば Fail、次に error があれば Error、それ以外 Ok
pub fn combine(results: &[Outcome]) -> Outcome {
    if results.contains(&Outcome::Fail) {
        Outcome::Fail
    } else if results.contains(&Outcome::Error) {
        Outcome::Error
    } else {
        Outcome::Ok
    }
}

/// ジョブサマリーの表（RPT 相当。GitHub Actions のときだけ書く）
pub fn summary_table(rows: &[(&str, Outcome, f64)], all: Outcome) -> String {
    let mut s = format!(
        "## 品質ゲート: {}\n| 段 | 結果 | 時間 |\n| -- | -- | --: |\n",
        label(all)
    );
    for (name, o, secs) in rows {
        s.push_str(&format!("| {name} | {} | {secs:.1} s |\n", label(*o)));
    }
    s
}

pub fn run(root: &Path) -> Outcome {
    let t_all = Instant::now();
    let mut rows: Vec<(&str, Outcome, f64)> = Vec::new();
    for step in &STEPS {
        eprintln!("==> {}", step.name);
        let t = Instant::now();
        let o = (step.run)(root);
        let secs = t.elapsed().as_secs_f64();
        eprintln!("[{}] {} ({secs:.1} s)", label(o), step.name);
        rows.push((step.name, o, secs));
    }
    let all = combine(&rows.iter().map(|r| r.1).collect::<Vec<_>>());
    eprintln!();
    for (name, o, secs) in &rows {
        eprintln!("[{}] {name} ({secs:.1} s)", label(*o));
    }
    eprintln!(
        "ci: {} ({:.1} s)",
        label(all),
        t_all.elapsed().as_secs_f64()
    );
    util::step_summary(&summary_table(&rows, all));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_prefers_fail_then_error() {
        use Outcome::*;
        assert_eq!(combine(&[Ok, Ok]), Ok);
        assert_eq!(combine(&[Ok, Error]), Error);
        assert_eq!(combine(&[Error, Fail, Ok]), Fail);
        assert_eq!(combine(&[]), Ok);
    }

    #[test]
    fn steps_are_in_contract_order() {
        let names: Vec<&str> = STEPS.iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            [
                "fmt",
                "clippy",
                "test",
                "scan",
                "deps-direction",
                "decisions",
                "audit",
                "build",
                "package-check"
            ]
        );
    }

    #[test]
    fn summary_has_one_row_per_step() {
        let t = summary_table(
            &[("fmt", Outcome::Ok, 1.0), ("scan", Outcome::Fail, 0.2)],
            Outcome::Fail,
        );
        assert!(t.starts_with("## 品質ゲート: fail\n"));
        assert!(t.contains("| fmt | ok | 1.0 s |"));
        assert!(t.contains("| scan | fail | 0.2 s |"));
    }

    /// ワークフローの定義に必須のキーがある（contracts/ci-workflows.md。GitHub 上での実行は A-002）
    #[test]
    fn workflows_have_required_keys() {
        let root = util::repo_root();
        let ci = std::fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
        for k in [
            "pull_request:",
            "runs-on: windows-latest",
            "fetch-depth: 0",
            "cargo xtask ci",
            "cargo-deny",
            "cargo-about",
            "contents: read",
        ] {
            assert!(ci.contains(k), "ci.yml: {k}");
        }
        let perf = std::fs::read_to_string(root.join(".github/workflows/perf.yml")).unwrap();
        for k in [
            "[self-hosted, windows, perf]",
            "contents: write",
            "schedule:",
            "workflow_dispatch:",
            "run --kind",
            "--push",
            "PERF_RUNNER_CONFIG",
            "upload-artifact",
            "concurrency:",
        ] {
            assert!(perf.contains(k), "perf.yml: {k}");
        }
        // 配布：タグで品質ゲート → zip → 下書きのリリース（公開は PO：DEP-005）
        let rel = std::fs::read_to_string(root.join(".github/workflows/release.yml")).unwrap();
        for k in [
            "tags: [\"v*\"]",
            "runs-on: windows-latest",
            "contents: write",
            "cargo xtask ci",
            "cargo xtask package --version",
            "--draft",
            "SHA256",
        ] {
            assert!(rel.contains(k), "release.yml: {k}");
        }
        // タブは YAML で使えない
        assert!(!ci.contains('\t') && !perf.contains('\t') && !rel.contains('\t'));
    }
}
