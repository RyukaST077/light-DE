//! `ulide-perf exitperf [--exe <path>] [--baseline <path>] [--only ex1,ex2]`：EX1〜EX2
//! （specs/015-exit-multi-instance/contracts/perf-cli.md §2）。
//!
//! すべての起動は使い捨てのデータ領域（`LOCALAPPDATA`）を使う。前のビルドは `baseline/unit14/release/ulide.exe`
//! （`--baseline` で替えられる）。
//!
//! - EX1：保存済みのタブ 1 つ（ワークスペースなし）で起動し、編集できる状態から Alt+F4 を送り、送った時刻から
//!   「ウィンドウが見えなくなる」までと「プロセスが終わる」までを 20 回測る。中央値：見えなくなる ≤ 100 ms、終了 ≤ 1,000 ms。
//! - EX2：EX1 の測定を前のビルドと交互に 20 回ずつ行い、中央値の差（現在 − 前）を記録する（合否は付けない）。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

use crate::dialog;
use crate::fixtures::{DataArea, RcDir};
use crate::input::{self, Mods};
use crate::probe::ProbeWindow;
use crate::proc;
use crate::report::{json_bool, json_num, json_str, median};

const RUNS: usize = 20;
/// 見えなくなるまでの上限（中央値）
const INVISIBLE_LIMIT_MS: f64 = 100.0;
/// プロセスが終わるまでの上限（中央値）
const EXIT_LIMIT_MS: f64 = 1000.0;
/// 既定の前のビルド
const BASELINE: &str = "baseline/unit14/release/ulide.exe";

#[derive(Debug, PartialEq, Default)]
pub struct Args {
    pub exe: Option<PathBuf>,
    pub baseline: Option<PathBuf>,
    /// 実行する項目（空ならすべて）
    pub only: Vec<String>,
}

pub fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut a = Args::default();
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--exe" => a.exe = Some(PathBuf::from(it.next().ok_or("--exe needs a value")?)),
            "--baseline" => {
                a.baseline = Some(PathBuf::from(it.next().ok_or("--baseline needs a value")?))
            }
            "--only" => {
                a.only = it
                    .next()
                    .ok_or("--only needs a value")?
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect();
                if let Some(bad) = a
                    .only
                    .iter()
                    .find(|s| !["ex1", "ex2"].contains(&s.as_str()))
                {
                    return Err(format!("--only: ex1 or ex2 expected: {bad}"));
                }
            }
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown argument for 'exitperf': {other}")),
        }
    }
    Ok(Some(a))
}

// ---------------------------------------------------------------------------------------------
// 純粋な判定

/// EX1 の合否：中央値が 2 つとも上限以内（NaN は不合格）
pub fn ex1_pass(median_invisible: f64, median_exit: f64) -> bool {
    median_invisible.is_finite()
        && median_exit.is_finite()
        && median_invisible <= INVISIBLE_LIMIT_MS
        && median_exit <= EXIT_LIMIT_MS
}

/// 差（`a - b`）。どちらかが無ければ NaN
pub fn diff(a: Option<f64>, b: Option<f64>) -> f64 {
    match (a, b) {
        (Some(a), Some(b)) => a - b,
        _ => f64::NAN,
    }
}

/// 交互の順番（現在, 前, 現在, 前, ...）。`n` 回ずつ。`true` が現在
pub fn alternate(n: usize) -> Vec<bool> {
    (0..n * 2).map(|i| i % 2 == 0).collect()
}

// ---------------------------------------------------------------------------------------------
// 測定

/// 1 回の測定（ms）：Alt+F4 を送ってから、ウィンドウが見えなくなるまで・プロセスが終わるまで
#[derive(Debug, Clone, Copy)]
struct Sample {
    invisible: f64,
    exit: f64,
}

/// 起動 → 保存済みのファイルを開く → 編集できる状態 → Alt+F4 を送って測る
fn measure(exe: &Path, file: &Path, name: &str) -> Result<Sample, String> {
    let area = DataArea::new()?;
    let ide = proc::launch_with_env(exe, &[area.env()])?;
    if ide.hwnd.0.is_null() {
        return Err("main window not found".into());
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the window to the foreground".into());
    }
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&ide, file)?;
    let (ok, last) = dialog::wait_probe(&win, &ide, 8000, |f| {
        f.is_active(name) && !f.busy() && f.dialog.is_none()
    });
    if !ok {
        return Err(format!(
            "the file did not open ({})",
            last.map_or("probe did not answer".into(), |f| f.brief())
        ));
    }
    sleep(Duration::from_millis(500));
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the window to the foreground".into());
    }
    let hwnd = ide.hwnd;
    let t0 = proc::qpc();
    input::chord_now(Mods::ALT, VK_F4);
    // SAFETY: ウィンドウのハンドルの問い合わせだけ（破棄後は false）
    while unsafe { IsWindowVisible(hwnd) }.as_bool() {
        if proc::qpc_ms(t0, proc::qpc()) > 5000.0 {
            return Err("the window stayed visible for 5 s after Alt+F4".into());
        }
        sleep(Duration::from_millis(1));
    }
    let invisible = proc::qpc_ms(t0, proc::qpc());
    if !ide.wait_exit(5000) {
        return Err("the process did not exit within 5 s of Alt+F4".into());
    }
    let exit = proc::qpc_ms(t0, proc::qpc());
    Ok(Sample { invisible, exit })
}

struct Ex {
    id: &'static str,
    pass: bool,
    json: String,
    text: String,
}

type Res = Result<Ex, String>;

fn num_list(v: &[f64]) -> String {
    format!(
        "[{}]",
        v.iter().map(|x| json_num(*x)).collect::<Vec<_>>().join(",")
    )
}

fn split(v: &[Sample]) -> (Vec<f64>, Vec<f64>) {
    (
        v.iter().map(|s| s.invisible).collect(),
        v.iter().map(|s| s.exit).collect(),
    )
}

fn ex1(exe: &Path, file: &Path, name: &str) -> Res {
    let mut v = Vec::new();
    for i in 0..RUNS {
        v.push(measure(exe, file, name).map_err(|e| format!("run {}: {e}", i + 1))?);
    }
    let (inv, ex) = split(&v);
    let (mi, me) = (
        median(&inv).unwrap_or(f64::NAN),
        median(&ex).unwrap_or(f64::NAN),
    );
    let pass = ex1_pass(mi, me);
    Ok(Ex {
        id: "EX1",
        pass,
        json: format!(
            "\"median_invisible_ms\":{},\"limit_invisible_ms\":{},\"median_exit_ms\":{},\"limit_exit_ms\":{},\"invisible_ms\":{},\"exit_ms\":{}",
            json_num(mi),
            json_num(INVISIBLE_LIMIT_MS),
            json_num(me),
            json_num(EXIT_LIMIT_MS),
            num_list(&inv),
            num_list(&ex)
        ),
        text: format!(
            "median invisible {mi:.1} ms (limit {INVISIBLE_LIMIT_MS:.0}), median exit {me:.1} ms (limit {EXIT_LIMIT_MS:.0}) over {RUNS} runs"
        ),
    })
}

fn ex2(exe: &Path, base: &Path, file: &Path, name: &str) -> Res {
    let (mut cur, mut old) = (Vec::new(), Vec::new());
    for (i, is_cur) in alternate(RUNS).into_iter().enumerate() {
        let (path, dst) = if is_cur {
            (exe, &mut cur)
        } else {
            (base, &mut old)
        };
        dst.push(measure(path, file, name).map_err(|e| {
            format!(
                "run {} ({}): {e}",
                i + 1,
                if is_cur { "current" } else { "baseline" }
            )
        })?);
    }
    let (ci, ce) = split(&cur);
    let (bi, be) = split(&old);
    let (mci, mce) = (median(&ci), median(&ce));
    let (mbi, mbe) = (median(&bi), median(&be));
    let (di, de) = (diff(mci, mbi), diff(mce, mbe));
    Ok(Ex {
        id: "EX2",
        // 記録だけ（合否なし）：測れたことが合格
        pass: di.is_finite() && de.is_finite(),
        json: format!(
            "\"current_median_invisible_ms\":{},\"baseline_median_invisible_ms\":{},\"diff_invisible_ms\":{},\"current_median_exit_ms\":{},\"baseline_median_exit_ms\":{},\"diff_exit_ms\":{}",
            json_num(mci.unwrap_or(f64::NAN)),
            json_num(mbi.unwrap_or(f64::NAN)),
            json_num(di),
            json_num(mce.unwrap_or(f64::NAN)),
            json_num(mbe.unwrap_or(f64::NAN)),
            json_num(de)
        ),
        text: format!(
            "invisible: current {:.1} ms, baseline {:.1} ms, diff {di:+.1} ms; exit: current {:.1} ms, baseline {:.1} ms, diff {de:+.1} ms (record only)",
            mci.unwrap_or(f64::NAN),
            mbi.unwrap_or(f64::NAN),
            mce.unwrap_or(f64::NAN),
            mbe.unwrap_or(f64::NAN)
        ),
    })
}

fn find_baseline(given: Option<&PathBuf>, exe: &Path) -> Option<PathBuf> {
    let cands = given.cloned().into_iter().chain(
        std::iter::once(PathBuf::from(BASELINE))
            .chain(exe.ancestors().skip(1).take(4).map(|d| d.join(BASELINE))),
    );
    // CreateProcess は `/` 区切りの相対パスを開けないので、絶対パス（`\` 区切り）にする
    cands
        .into_iter()
        .find(|p| p.exists())
        .map(|p| std::path::absolute(&p).unwrap_or(p))
}

pub fn run(exe: &Path, a: &Args) -> i32 {
    let want = |id: &str| a.only.is_empty() || a.only.iter().any(|s| s == id);
    let base = find_baseline(a.baseline.as_ref(), exe);
    let rc = match RcDir::create() {
        Ok(x) => x,
        Err(e) => return cannot(&e),
    };
    let file = rc.path("a.rs");
    let mut out: Vec<Ex> = Vec::new();
    for (key, id) in [("ex1", "EX1"), ("ex2", "EX2")] {
        if !want(key) {
            continue;
        }
        eprintln!("exitperf: {id} ...");
        let r = if key == "ex1" {
            ex1(exe, &file, "a.rs")
        } else {
            base.as_deref()
                .ok_or_else(|| {
                    format!("{id} needs the previous build ({BASELINE}); use --baseline")
                })
                .and_then(|b| ex2(exe, b, &file, "a.rs"))
        };
        match r {
            Ok(s) => {
                eprintln!(
                    "{} {} {}",
                    s.id,
                    if s.pass { "PASS" } else { "FAIL" },
                    s.text
                );
                out.push(s);
            }
            Err(e) => {
                eprintln!("{id} could not be measured: {e}");
                out.push(Ex {
                    id,
                    pass: false,
                    json: format!("\"error\":{}", json_str(&e)),
                    text: e,
                });
            }
        }
    }
    let all = out.iter().all(|s| s.pass);
    let items: Vec<String> = out
        .iter()
        .map(|s| {
            format!(
                "{{\"id\":\"{}\",\"pass\":{},{}}}",
                s.id,
                json_bool(s.pass),
                s.json
            )
        })
        .collect();
    println!(
        "{{\"kind\":\"exitperf\",\"results\":[{}],\"pass\":{}}}",
        items.join(","),
        json_bool(all)
    );
    if all { 0 } else { 1 }
}

fn cannot(why: &str) -> i32 {
    println!("{{\"kind\":\"exitperf\",\"error\":{}}}", json_str(why));
    eprintln!("exitperf: could not measure: {why}");
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_args() {
        assert_eq!(parse_args(&a(&[])).unwrap(), Some(Args::default()));
        let x = parse_args(&a(&[
            "--exe",
            "u.exe",
            "--baseline",
            "b.exe",
            "--only",
            "EX1",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(x.exe, Some("u.exe".into()));
        assert_eq!(x.baseline, Some("b.exe".into()));
        assert_eq!(x.only, vec!["ex1"]);
        assert!(parse_args(&a(&["--only", "ex3"])).is_err());
        assert!(parse_args(&a(&["--x"])).is_err());
        assert_eq!(parse_args(&a(&["-h"])).unwrap(), None);
    }

    #[test]
    fn ex1_limits() {
        assert!(ex1_pass(100.0, 1000.0));
        assert!(!ex1_pass(100.1, 500.0));
        assert!(!ex1_pass(50.0, 1000.1));
        assert!(!ex1_pass(f64::NAN, 1.0));
    }

    #[test]
    fn alternation_and_diff() {
        let v = alternate(3);
        assert_eq!(v.len(), 6);
        assert_eq!(v.iter().filter(|x| **x).count(), 3);
        assert!(v[0] && !v[1] && v[2]);
        assert_eq!(diff(Some(5.0), Some(3.0)), 2.0);
        assert!(diff(None, Some(1.0)).is_nan());
        let m = median(&[3.0, 1.0, 2.0]);
        assert_eq!(m, Some(2.0));
    }
}
