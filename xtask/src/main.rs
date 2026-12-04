//! `cargo xtask <サブコマンド>`：開発用のタスクランナー（M-039、specs/016-perf-ci-package/contracts/xtask-cli.md）。
//!
//! ```text
//! cargo xtask ci | scan | deps-direction | decisions [--base <ref>] | audit | licenses
//! cargo xtask package [--check] [--version <v>]
//! cargo xtask perf <ulide-perf の引数…>
//! ```
//!
//! 終了コード：0＝合格、1＝検査の失敗、2＝実行できなかった（外部ツールが無い等）。

#![forbid(unsafe_code)]

mod audit;
mod ci;
mod cvss;
mod decisions;
mod deps;
// perf と同じ JSON の読み取りを共有する（R-06）
#[path = "../../crates/perf/src/json.rs"]
mod json;
mod licenses;
mod package;
mod scan;
mod sha256;
mod util;

use std::process::ExitCode;

const USAGE: &str = "usage:
  cargo xtask ci
  cargo xtask scan
  cargo xtask deps-direction
  cargo xtask decisions [--base <ref>]
  cargo xtask audit
  cargo xtask licenses
  cargo xtask package [--check] [--version <v>]
  cargo xtask perf <ulide-perf args...>
exit: 0 = pass, 1 = failure, 2 = could not run";

/// 検査の結果（終了コードに対応）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 0
    Ok,
    /// 1：検査の失敗
    Fail,
    /// 2：実行できなかった
    Error,
}

impl Outcome {
    pub fn code(self) -> u8 {
        match self {
            Outcome::Ok => 0,
            Outcome::Fail => 1,
            Outcome::Error => 2,
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = util::repo_root();
    let out = match args.first().map(String::as_str) {
        Some("ci") if args.len() == 1 => ci::run(&root),
        Some("scan") if args.len() == 1 => scan::run(&root),
        Some("deps-direction") if args.len() == 1 => deps::run(&root),
        Some("decisions") => match args[1..] {
            [] => decisions::run(&root, None),
            [ref f, ref b] if f == "--base" => decisions::run(&root, Some(b)),
            _ => usage(),
        },
        Some("audit") if args.len() == 1 => audit::run(&root),
        Some("licenses") if args.len() == 1 => licenses::run(&root),
        Some("package") => {
            let (mut check, mut version, mut i) = (false, None, 1);
            let mut bad = false;
            while i < args.len() {
                match args[i].as_str() {
                    "--check" => check = true,
                    "--version" if i + 1 < args.len() => {
                        version = Some(args[i + 1].clone());
                        i += 1;
                    }
                    _ => bad = true,
                }
                i += 1;
            }
            if bad {
                usage()
            } else {
                package::run(&root, check, version.as_deref())
            }
        }
        Some("perf") => util::perf(&root, &args[1..]),
        _ => usage(),
    };
    ExitCode::from(out.code())
}

fn usage() -> Outcome {
    eprintln!("{USAGE}");
    Outcome::Error
}
