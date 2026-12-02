//! `ulide-perf synmem [--exe <path>]`（specs/006-syntax-highlight/contracts/perf-cli.md §3.3、SC-007）：
//! 構文ハイライトの状態が使うメモリを、同じバイト列の `.rs` と `.txt` の差で測る。
//!
//! 各ファイルについて IDE を起動し直し（`ULIDE_PERF_OPEN`）、`<READY>.opened` を待って 2 秒後の `PrivateWorkingSetSize`
//! を `a`、Ctrl+End → `syntax.pending == false`（10 秒で失敗）→ 2 秒後を `b` とする。
//! `rs_delta = b − a`（`s3_10mb.rs`）、`txt_delta = b' − a'`（`s3_10mb_syn.txt`）、`syntax_mb = rs_delta − txt_delta`（≤ 1.0）。
//! `.txt` は単位 #3 の S3（`s3_10mb.txt`）とは別の、`.rs` と同じバイト列のファイル。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::dialog;
use crate::fixtures;
use crate::input;
use crate::probe::ProbeWindow;
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_num};

const MB: f64 = 1024.0 * 1024.0;
/// 構文ハイライトの状態の増分の上限（MB、以下）
pub const BUDGET_MB: f64 = 1.0;
/// 開いた後・末尾へ移った後に待つ時間
const SETTLE: Duration = Duration::from_secs(2);
/// `.opened` を待つ上限
const OPENED_WAIT_MS: u32 = 30_000;
/// Ctrl+End の後、続きの解析の予約が無くなるまでの上限
const PENDING_WAIT_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// `s3_10mb.rs`：末尾へ移る前後の増分（MB）
    pub rs_delta_mb: f64,
    /// `s3_10mb_syn.txt`：同じ
    pub txt_delta_mb: f64,
}

impl Report {
    pub fn syntax_mb(&self) -> f64 {
        self.rs_delta_mb - self.txt_delta_mb
    }

    pub fn pass(&self) -> bool {
        self.syntax_mb() <= BUDGET_MB
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"kind\":\"synmem\",\"rs_delta_mb\":{},\"txt_delta_mb\":{},\"syntax_mb\":{},\"budget_mb\":1.0,\"pass\":{}}}",
            json_num(self.rs_delta_mb),
            json_num(self.txt_delta_mb),
            json_num(self.syntax_mb()),
            json_bool(self.pass()),
        )
    }
}

fn pws_mb(ide: &Ide) -> Result<f64, String> {
    ide.memory()
        .map(|(pws, _)| pws as f64 / MB)
        .ok_or_else(|| "cannot read the IDE memory counters".to_string())
}

/// 1 ファイル：（`a`, `b`）の PWS（MB）
fn one(exe: &Path, file: &Path) -> Result<(f64, f64), String> {
    let file_s = file.to_string_lossy().into_owned();
    let mut ide = proc::launch_with_env(exe, &[(crate::open::OPEN_ENV, &file_s)])?;
    let r = measure(&ide, file);
    ide.close();
    r
}

fn measure(ide: &Ide, file: &Path) -> Result<(f64, f64), String> {
    let name = file
        .file_name()
        .map_or_else(|| "file".to_string(), |n| n.to_string_lossy().into_owned());
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !ProbeWindow::available(ide.hwnd) {
        return Err(
            "the IDE window has no ULIDE.EditorProbe property (EditorProbe not implemented?)"
                .into(),
        );
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    ide.wait_opened(OPENED_WAIT_MS)
        .ok_or_else(|| format!("{name}: .opened did not arrive within 30 s (or the IDE exited)"))?;
    sleep(SETTLE);
    let a = pws_mb(ide)?;
    // Ctrl+End → 末尾へ移り、続きの解析の予約が無くなるまで。キーが本文に届かなければ F6 を 1 回押して打ち直す
    let mut lines = 0u64;
    for attempt in 0..2 {
        if attempt == 1 {
            input::tap(VK_F6);
        }
        input::key(VK_END, true, false);
        let (ok, last) =
            dialog::wait_probe(&win, ide, 3000, |f| f.p.lines > 1 && f.p.line == f.p.lines);
        if ok {
            lines = last.map_or(0, |f| f.p.lines);
            break;
        }
    }
    if lines == 0 {
        return Err(format!(
            "{name}: the caret did not reach the last line after Ctrl+End"
        ));
    }
    let (ok, last) = dialog::wait_probe(&win, ide, PENDING_WAIT_MS, |f| {
        f.syntax_pending() == Some(false)
    });
    if !ok {
        return Err(format!(
            "{name}: syntax.pending did not become false within {} s ({})",
            PENDING_WAIT_MS / 1000,
            last.map_or("probe did not answer".into(), |f| f.brief())
        ));
    }
    sleep(SETTLE);
    let b = pws_mb(ide)?;
    Ok((a, b))
}

/// 測定を実行する（`.rs` → `.txt` の順）。測定できなければ Err（終了コード 2）
pub fn run(exe: &Path) -> Result<Report, String> {
    let dir = fixtures::ensure_syntax_files()?;
    let delta = |name: &str| -> Result<f64, String> {
        let (a, b) = one(exe, &dir.join(name))?;
        eprintln!(
            "synmem: {name}: a {a:.2} MB, b {b:.2} MB (delta {:.2} MB)",
            b - a
        );
        sleep(Duration::from_millis(500));
        Ok(b - a)
    };
    let rs_delta_mb = delta("s3_10mb.rs")?;
    let txt_delta_mb = delta("s3_10mb_syn.txt")?;
    Ok(Report {
        rs_delta_mb,
        txt_delta_mb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape_and_pass_boundaries() {
        let r = Report {
            rs_delta_mb: 5.5,
            txt_delta_mb: 4.5,
        };
        assert_eq!(r.syntax_mb(), 1.0);
        assert!(r.pass()); // ちょうど 1.0 は合格（以下）
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"synmem\",\"rs_delta_mb\":5.50,\"txt_delta_mb\":4.50,\"syntax_mb\":1.00,\"budget_mb\":1.0,\"pass\":true}"
        );
        let over = Report {
            rs_delta_mb: 5.51,
            txt_delta_mb: 4.5,
        };
        assert!(!over.pass());
        assert!(over.to_json().ends_with("\"pass\":false}"));
        // `.rs` の方が小さい（測定のゆらぎ）ときは負の値で合格
        let neg = Report {
            rs_delta_mb: 1.0,
            txt_delta_mb: 2.0,
        };
        assert!(neg.pass());
        assert!(neg.to_json().contains("\"syntax_mb\":-1.00"));
    }
}
