//! `ulide-perf savekill [--runs 20] [--exe <path>]`（contracts/perf-cli.md §3.2、AC-044、SC-004）。
//!
//! 各回：`one_mb.txt` を作り直し（保存前のハッシュ H0）、`ULIDE_PERF_OPEN` で開いて `.opened` を待つ → Ctrl+End →「k」→
//! 保存後の期待ハッシュ H1 → Ctrl+S（Ctrl を押したまま S を押して離す）→ 0〜20 ms の乱数待ち → `TerminateProcess`。
//! ファイルのハッシュが H0 か H1 であることを確かめ、`*.tmp-*`・`*.bak-*` の残りは数えて消す（失敗ではない：IF-009 §5）。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_END, VK_S};

use crate::fixtures;
use crate::input;
use crate::open::OPEN_ENV;
use crate::probe::{ProbeWindow, fnv1a};
use crate::proc;
use crate::report::json_bool;

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub runs: usize,
    pub before: usize,
    pub after: usize,
    pub corrupt: usize,
    /// 準備（開く・入力）に失敗して判定できなかった回
    pub errors: usize,
    pub leftover_tmp: usize,
}

impl Report {
    /// 契約の判定は `corrupt == 0`。判定できなかった回があれば不合格にする
    pub fn pass(&self) -> bool {
        self.corrupt == 0 && self.errors == 0
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"kind\":\"savekill\",\"runs\":{},\"before\":{},\"after\":{},\"corrupt\":{},\"errors\":{},\"leftover_tmp\":{},\"pass\":{}}}",
            self.runs,
            self.before,
            self.after,
            self.corrupt,
            self.errors,
            self.leftover_tmp,
            json_bool(self.pass())
        )
    }
}

/// 結果の分類
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    Before,
    After,
    Corrupt,
}

pub fn classify(disk: Option<&[u8]>, h0: u64, h1: u64) -> Outcome {
    match disk.map(fnv1a) {
        Some(h) if h == h0 => Outcome::Before,
        Some(h) if h == h1 => Outcome::After,
        _ => Outcome::Corrupt,
    }
}

/// xorshift64（QPC を種にする）。0〜`max` の値
pub fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn one(exe: &Path, rng: &mut u64) -> Result<Outcome, String> {
    let (path, content) = fixtures::rebuild_one_mb()?;
    let dir = path.parent().ok_or("no parent folder")?.to_path_buf();
    for l in fixtures::leftovers(&dir) {
        let _ = std::fs::remove_file(l);
    }
    let h0 = fnv1a(&content);
    let mut after = content.clone();
    after.push(b'k'); // one_mb.txt は LF で終わる。Ctrl+End は最後の空行へ行く
    let h1 = fnv1a(&after);

    let path_s = path.to_string_lossy().into_owned();
    let mut ide = proc::launch_opts(exe, &[(OPEN_ENV, &path_s)], false)?;
    ide.wait_opened(10_000)
        .ok_or("the file was not opened within 10 s")?;
    if !ide.find_window(Duration::from_secs(3), Duration::from_millis(20)) {
        return Err("main window not found".into());
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE window to the foreground".into());
    }
    input::key(VK_END, true, false);
    input::type_text("k");
    let (landed, last) =
        crate::dialog::wait_probe(&win, &ide, 3000, |p| p.p.hash == h1 && p.dirty());
    if !landed {
        return Err(format!(
            "'k' did not reach the editor ({})",
            last.map_or("probe did not answer".into(), |p| p.brief())
        ));
    }
    // Ctrl+S：Ctrl を押したまま S を押して離し、すぐ乱数待ち → 強制終了（chord の後ろの待ちを挟まない）
    input::key_down(VK_CONTROL);
    sleep(Duration::from_millis(30));
    input::key_down(VK_S);
    input::key_up(VK_S);
    sleep(Duration::from_millis(next_rand(rng) % 21));
    ide.terminate();
    input::key_up(VK_CONTROL);
    drop(ide);
    let disk = std::fs::read(&path).ok();
    let o = classify(disk.as_deref(), h0, h1);
    if o == Outcome::Corrupt {
        // 原因の切り分け用（内容は出さない：原則 V）：保存先の大きさと、残った一時・バックアップの判定
        let state = disk
            .as_ref()
            .map_or("missing".to_string(), |d| format!("{} bytes", d.len()));
        let left: Vec<String> = fixtures::leftovers(&dir)
            .iter()
            .map(|l| {
                let h = std::fs::read(l).map(|b| fnv1a(&b)).ok();
                let tag = match h {
                    Some(h) if h == h0 => "=before",
                    Some(h) if h == h1 => "=after",
                    Some(_) => "=other",
                    None => "=unreadable",
                };
                format!(
                    "{}{tag}",
                    l.file_name()
                        .map_or(String::new(), |n| n.to_string_lossy().into_owned())
                )
            })
            .collect();
        eprintln!("savekill: corrupt detail: target {state}; leftovers {left:?}");
    }
    Ok(o)
}

pub fn run(exe: &Path, runs: usize) -> Result<Report, String> {
    let mut rng = (proc::qpc() as u64) | 1;
    let mut rep = Report {
        runs,
        ..Default::default()
    };
    let dir = fixtures::data_dir();
    for i in 0..runs {
        match one(exe, &mut rng) {
            Ok(o) => {
                eprintln!("savekill run {:>2}/{runs}: {o:?}", i + 1);
                match o {
                    Outcome::Before => rep.before += 1,
                    Outcome::After => rep.after += 1,
                    Outcome::Corrupt => rep.corrupt += 1,
                }
            }
            Err(e) => {
                eprintln!("savekill run {:>2}/{runs}: {e}", i + 1);
                rep.errors += 1;
            }
        }
        let left = fixtures::leftovers(&dir);
        rep.leftover_tmp += left.len();
        for l in left {
            let _ = std::fs::remove_file(l);
        }
        sleep(Duration::from_millis(300));
    }
    if rep.errors == runs {
        return Err("every run failed before the save (see the messages above)".into());
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_by_hash() {
        let (a, b) = (b"before".to_vec(), b"after".to_vec());
        let (h0, h1) = (fnv1a(&a), fnv1a(&b));
        assert_eq!(classify(Some(&a), h0, h1), Outcome::Before);
        assert_eq!(classify(Some(&b), h0, h1), Outcome::After);
        assert_eq!(classify(Some(b"half"), h0, h1), Outcome::Corrupt);
        assert_eq!(classify(None, h0, h1), Outcome::Corrupt);
        assert_eq!(classify(Some(b""), h0, h1), Outcome::Corrupt);
    }

    #[test]
    fn rand_is_in_range_and_varies() {
        let mut s = 0x1234_5678_9abc_def1u64;
        let v: Vec<u64> = (0..200).map(|_| next_rand(&mut s) % 21).collect();
        assert!(v.iter().all(|&x| x <= 20));
        assert!(v.iter().any(|&x| x != v[0]));
    }

    #[test]
    fn json_shape_and_pass() {
        let mut r = Report {
            runs: 20,
            before: 7,
            after: 13,
            corrupt: 0,
            errors: 0,
            leftover_tmp: 2,
        };
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"savekill\",\"runs\":20,\"before\":7,\"after\":13,\"corrupt\":0,\"errors\":0,\"leftover_tmp\":2,\"pass\":true}"
        );
        r.corrupt = 1;
        assert!(!r.pass());
        r.corrupt = 0;
        r.errors = 1;
        assert!(!r.pass());
    }
}
