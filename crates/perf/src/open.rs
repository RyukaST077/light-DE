//! `ulide-perf open [--runs 20] [--file <path>] [--exe <path>]`（contracts/perf-cli.md §3.1、NFR-007、AC-092）。
//!
//! 各回：`ULIDE_PERF_READY`・`ULIDE_PERF_OPEN=<file>` で IDE を起動 → READY の QPC を t0、`<READY>.opened` の QPC を t1 とする
//! （10 秒で来なければ失敗 1 回）→ `WM_CLOSE` →（5 秒で終わらなければ強制終了）。中央値で判定する（ASM-067）。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use crate::fixtures;
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_num, median, percentile};

pub const BUDGET_MS: f64 = 500.0;
const OPENED_TIMEOUT_MS: u32 = 10_000;
pub const OPEN_ENV: &str = "ULIDE_PERF_OPEN";

#[derive(Debug, PartialEq)]
pub struct Report {
    pub file_bytes: u64,
    pub runs: usize,
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
    pub failures: usize,
}

impl Report {
    pub fn pass(&self) -> bool {
        self.p50 <= BUDGET_MS && self.failures == 0
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"kind\":\"open\",\"file_bytes\":{},\"runs\":{},\"open_ms\":{{\"p50\":{},\"p95\":{},\"max\":{}}},\"failures\":{},\"budget_ms\":{},\"pass\":{}}}",
            self.file_bytes,
            self.runs,
            json_num(self.p50),
            json_num(self.p95),
            json_num(self.max),
            self.failures,
            BUDGET_MS as u32,
            json_bool(self.pass()),
        )
    }
}

/// 成功した回の時間（ms）から集計する。成功が 1 回も無ければ None
pub fn summarize(file_bytes: u64, runs: usize, times: &[f64], failures: usize) -> Option<Report> {
    Some(Report {
        file_bytes,
        runs,
        p50: median(times)?,
        p95: percentile(times, 95)?,
        max: percentile(times, 100)?,
        failures,
    })
}

/// 1 回：起動 → READY → `.opened`。時間（ms）か失敗の理由
fn one(exe: &Path, file: &Path) -> Result<f64, String> {
    let file_s = file.to_string_lossy().into_owned();
    let mut ide: Ide = proc::launch_opts(exe, &[(OPEN_ENV, &file_s)], false)?;
    let t0 = ide.ready_qpc;
    let r = ide.wait_opened(OPENED_TIMEOUT_MS);
    let out = match r {
        Some(t1) => Ok(proc::qpc_ms(t0, t1)),
        None => Err(format!(
            ".opened did not arrive within {} s (or the IDE exited)",
            OPENED_TIMEOUT_MS / 1000
        )),
    };
    // 終了：WM_CLOSE → 5 秒 → 強制終了
    ide.find_window(Duration::from_secs(1), Duration::from_millis(20));
    ide.close();
    out
}

pub fn run(exe: &Path, runs: usize, file: Option<PathBuf>) -> Result<Report, String> {
    let file = match file {
        Some(f) => f,
        None => fixtures::ensure_s3()?,
    };
    let file_bytes = std::fs::metadata(&file)
        .map_err(|e| format!("{}: {e}", file.display()))?
        .len();
    let (mut times, mut failures) = (Vec::new(), 0usize);
    let mut last_err = String::new();
    for i in 0..runs {
        match one(exe, &file) {
            Ok(ms) => {
                eprintln!("open run {:>2}/{runs}: {ms:.1} ms", i + 1);
                times.push(ms);
            }
            Err(e) => {
                eprintln!("open run {:>2}/{runs}: {e}", i + 1);
                last_err = e;
                failures += 1;
            }
        }
        sleep(Duration::from_millis(500));
    }
    summarize(file_bytes, runs, &times, failures)
        .ok_or_else(|| format!("no successful run ({last_err})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_and_judge() {
        let times: Vec<f64> = (1..=20).map(|i| f64::from(i) * 10.0).collect();
        let r = summarize(10_000_000, 20, &times, 0).expect("report");
        assert_eq!((r.p50, r.p95, r.max), (105.0, 190.0, 200.0));
        assert!(r.pass());
        let slow = summarize(1, 3, &[400.0, 600.0, 700.0], 0).unwrap();
        assert!(!slow.pass()); // 中央値 600 ms
        let edge = summarize(1, 3, &[500.0, 500.0, 900.0], 0).unwrap();
        assert!(edge.pass()); // 中央値 500 ms は合格（境界を含む）
        let failed = summarize(1, 3, &[100.0, 100.0], 1).unwrap();
        assert!(!failed.pass());
        assert!(summarize(1, 3, &[], 3).is_none());
    }

    #[test]
    fn json_shape() {
        let r = Report {
            file_bytes: 10_000_000,
            runs: 20,
            p50: 123.456,
            p95: 150.0,
            max: 200.0,
            failures: 0,
        };
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"open\",\"file_bytes\":10000000,\"runs\":20,\"open_ms\":{\"p50\":123.46,\"p95\":150.00,\"max\":200.00},\"failures\":0,\"budget_ms\":500,\"pass\":true}"
        );
    }
}
