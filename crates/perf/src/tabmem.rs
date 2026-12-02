//! `ulide-perf tabmem [--exe <path>]`（contracts/perf-cli.md §3.2、SC-006）：タブを作る・閉じるときの
//! `PrivateWorkingSetSize` の増え方を測る。
//!
//! 1. READY → 5 秒待って `m0`。Ctrl+N ×100（50 ms 間隔）→ 5 秒待って `m1`。Ctrl+W ×100（保存済みなので確認なし）。
//! 2. 開く(`s3_10mb.txt`) → 開いたことを probe で確かめる → Ctrl+W、を 10 回。1 回目の後と 10 回目の後に 5 秒待って
//!    `m2`・`m3`。
//! 3. `new100_mb = m1 − m0`（≤ 2）、`reopen_growth_mb = m3 − m2`（< 5）。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::dialog;
use crate::fixtures;
use crate::input;
use crate::probe::{Full, ProbeWindow};
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_num};

const MB: f64 = 1024.0 * 1024.0;
/// Ctrl+N ×100 の増加の上限（MB）
pub const NEW100_MAX_MB: f64 = 2.0;
/// 10 MB の開閉 10 回の増加の上限（MB、未満）
pub const REOPEN_MAX_MB: f64 = 5.0;
const SETTLE: Duration = Duration::from_secs(5);
const KEY_GAP: Duration = Duration::from_millis(50);

pub struct Report {
    /// m0〜m3（MB）
    pub m: [f64; 4],
}

impl Report {
    pub fn new100_mb(&self) -> f64 {
        self.m[1] - self.m[0]
    }

    pub fn reopen_growth_mb(&self) -> f64 {
        self.m[3] - self.m[2]
    }

    pub fn pass(&self) -> bool {
        self.new100_mb() <= NEW100_MAX_MB && self.reopen_growth_mb() < REOPEN_MAX_MB
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"kind\":\"tabmem\",\"new100_mb\":{},\"reopen_growth_mb\":{},\"m0_mb\":{},\"m1_mb\":{},\"m2_mb\":{},\"m3_mb\":{},\"pass\":{}}}",
            json_num(self.new100_mb()),
            json_num(self.reopen_growth_mb()),
            json_num(self.m[0]),
            json_num(self.m[1]),
            json_num(self.m[2]),
            json_num(self.m[3]),
            json_bool(self.pass()),
        )
    }
}

fn pws_mb(ide: &Ide) -> Result<f64, String> {
    ide.memory()
        .map(|(pws, _)| pws as f64 / MB)
        .ok_or_else(|| "cannot read the IDE memory counters".to_string())
}

/// Ctrl を押したまま `vk` を `n` 回（50 ms 間隔）
fn ctrl_repeat(vk: VIRTUAL_KEY, n: usize) {
    input::key_down(VK_CONTROL);
    sleep(KEY_GAP);
    for _ in 0..n {
        input::tap_now(vk);
        sleep(KEY_GAP);
    }
    input::key_up(VK_CONTROL);
    sleep(KEY_GAP);
}

fn wait(
    win: &ProbeWindow,
    ide: &Ide,
    what: &str,
    ms: u64,
    f: impl Fn(&Full) -> bool,
) -> Result<Full, String> {
    let (ok, last) = dialog::wait_probe(win, ide, ms, f);
    match (ok, last) {
        (true, Some(p)) => Ok(p),
        (_, last) => Err(format!(
            "{what}: not reached within {ms} ms ({})",
            last.map_or("probe did not answer".into(), |p| p.brief())
        )),
    }
}

pub fn run(exe: &Path) -> Result<Report, String> {
    let s3 = fixtures::ensure_s3()?;
    let mut ide = proc::launch(exe)?;
    let r = measure(&ide, &s3);
    ide.close();
    r
}

fn measure(ide: &Ide, s3: &Path) -> Result<Report, String> {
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
    let first = wait(&win, ide, "first probe answer", 5000, |f| {
        !f.tabs.is_empty()
    })?;
    eprintln!("tabmem: waiting 5 s for m0 ({})", first.tabs_brief());
    sleep(SETTLE);
    let m0 = pws_mb(ide)?;

    eprintln!("tabmem: Ctrl+N x100 ...");
    ctrl_repeat(VK_N, 100);
    wait(&win, ide, "101 tabs", 10_000, |f| f.tabs.len() == 101)?;
    sleep(SETTLE);
    let m1 = pws_mb(ide)?;
    eprintln!("tabmem: Ctrl+W x100 ...");
    ctrl_repeat(VK_W, 100);
    wait(&win, ide, "1 tab left", 10_000, |f| f.tabs.len() == 1)?;

    let mut m2 = 0.0;
    for i in 1..=10 {
        input::chord(input::Mods::CTRL, VK_O);
        dialog::pick(ide, s3)?;
        wait(
            &win,
            ide,
            &format!("s3_10mb.txt opened ({i})"),
            15_000,
            |f| f.is_active("s3_10mb.txt") && !f.busy() && f.dialog.is_none(),
        )?;
        input::chord(input::Mods::CTRL, VK_W);
        wait(
            &win,
            ide,
            &format!("s3_10mb.txt closed ({i})"),
            10_000,
            |f| f.tab("s3_10mb.txt").is_none() && f.dialog.is_none(),
        )?;
        if i == 1 {
            sleep(SETTLE);
            m2 = pws_mb(ide)?;
        }
    }
    sleep(SETTLE);
    let m3 = pws_mb(ide)?;
    Ok(Report {
        m: [m0, m1, m2, m3],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape_and_pass_boundaries() {
        let mut r = Report {
            m: [20.0, 22.0, 30.0, 34.99],
        };
        assert!(r.pass()); // 増加 2.00 は合格（以下）、4.99 は合格（未満）
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"tabmem\",\"new100_mb\":2.00,\"reopen_growth_mb\":4.99,\"m0_mb\":20.00,\"m1_mb\":22.00,\"m2_mb\":30.00,\"m3_mb\":34.99,\"pass\":true}"
        );
        r.m[3] = 35.0; // 5.00 は不合格（未満が条件）
        assert!(!r.pass());
        r.m = [20.0, 22.01, 30.0, 31.0];
        assert!(!r.pass());
    }
}
