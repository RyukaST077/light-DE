//! `ulide-perf dpi [--attach] [--exe <path>]`（contracts/perf-cli.md §4）。
//!
//! 1. ウィンドウの DPI・DPI 認識（PMv2）・モニターの実効 DPI の一致を調べる。
//! 2. 行番号の欄の数字の上端の間隔（物理ピクセル）を画面の取り込みから求め、`round(line_h_100 × dpi / 96)` ±1 と比べる。
//!    `line_h_100` は 100% で初めて測ったときの行の高さ（`target/ulide-perf/dpi-baseline.json`）。
//! 3. 行番号の「1」の輪郭のコントラスト（背景との輝度差の最大）が 100% のときの 80% 以上か（ぼやけの判定）。
//!
//! 表示スケールの切り替えは人が行う（A-006、A-018）。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
use windows_core::w;

use crate::capture::{self, Shot, Theme};
use crate::e2e::client_info;
use crate::e2e_edit::{DIGIT_W_100, EGeo};
use crate::input;
use crate::layout::Panels;
use crate::probe::{Probe, ProbeWindow};
use crate::proc;
use crate::report::{json_bool, json_num, json_str};

/// 輪郭のコントラストの合格線（100% のときに対する比）
pub const EDGE_MIN_RATIO: f64 = 0.8;
/// 行の間隔の許容（物理ピクセル）
pub const PITCH_TOL_PX: i32 = 1;

// ---------------------------------------------------------------------------------------------
// 基準値（100% のときの測定値）

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Baseline {
    pub line_h_100: f64,
    pub edge_100: Option<f64>,
}

impl Baseline {
    pub fn to_json(self) -> String {
        match self.edge_100 {
            Some(e) => format!(
                "{{\"line_h_100\":{:.4},\"edge_100\":{e:.4}}}\n",
                self.line_h_100
            ),
            None => format!("{{\"line_h_100\":{:.4}}}\n", self.line_h_100),
        }
    }

    pub fn parse(s: &str) -> Option<Baseline> {
        let num = |key: &str| -> Option<f64> {
            let pat = format!("\"{key}\":");
            let rest = s[s.find(&pat)? + pat.len()..].trim_start();
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
                .unwrap_or(rest.len());
            rest[..end].parse().ok()
        };
        Some(Baseline {
            line_h_100: num("line_h_100").filter(|v| *v > 0.0)?,
            edge_100: num("edge_100").filter(|v| *v > 0.0),
        })
    }
}

/// `target/ulide-perf/dpi-baseline.json`（実行ファイルの祖先の `target` を探す。無ければカレントの `target`）
pub fn baseline_path() -> PathBuf {
    let from_exe = std::env::current_exe().ok().and_then(|p| {
        p.ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "target"))
            .map(Path::to_path_buf)
    });
    from_exe
        .unwrap_or_else(|| PathBuf::from("target"))
        .join("ulide-perf")
        .join("dpi-baseline.json")
}

// ---------------------------------------------------------------------------------------------
// 画素からの測定（純粋関数）

fn lum(c: u32) -> f64 {
    0.299 * f64::from((c >> 16) & 0xFF)
        + 0.587 * f64::from((c >> 8) & 0xFF)
        + 0.114 * f64::from(c & 0xFF)
}

/// 矩形 [x0,x1) の各行 y について、どの背景色（`bgs`）からも各成分の差が `thr` を超える画素があるか
pub fn ink_rows(s: &Shot, x0: i32, x1: i32, y0: i32, y1: i32, bgs: &[u32], thr: u32) -> Vec<bool> {
    let diff = |a: u32, b: u32| -> u32 {
        [16, 8, 0]
            .iter()
            .map(|&sh| (((a >> sh) & 0xFF) as i32 - ((b >> sh) & 0xFF) as i32).unsigned_abs())
            .max()
            .unwrap_or(0)
    };
    (y0..y1)
        .map(|y| {
            (x0.max(0)..x1.min(s.w)).any(|x| {
                let p = s.pixel(x, y);
                bgs.iter().all(|&b| diff(p, b) > thr)
            })
        })
        .collect()
}

/// 「文字のある行」の連続（`min_len` 行以上）の（先頭の添字、長さ）
pub fn run_spans(rows: &[bool], min_len: usize) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if rows[i] {
            let start = i;
            while i < rows.len() && rows[i] {
                i += 1;
            }
            if i - start >= min_len {
                spans.push((start, i - start));
            }
        } else {
            i += 1;
        }
    }
    spans
}

/// 「文字のある行」の連続（`min_len` 行以上）の先頭の添字（数字の上端）
pub fn run_tops(rows: &[bool], min_len: usize) -> Vec<usize> {
    let mut tops = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if rows[i] {
            let start = i;
            while i < rows.len() && rows[i] {
                i += 1;
            }
            if i - start >= min_len {
                tops.push(start);
            }
        } else {
            i += 1;
        }
    }
    tops
}

/// 上端の間隔の中央値（画素）。上端が 3 つ未満なら None
pub fn pitch_px(tops: &[usize]) -> Option<f64> {
    if tops.len() < 3 {
        return None;
    }
    let mut d: Vec<f64> = tops.windows(2).map(|w| (w[1] - w[0]) as f64).collect();
    d.sort_by(|a, b| a.total_cmp(b));
    let n = d.len();
    Some(if n % 2 == 1 {
        d[n / 2]
    } else {
        (d[n / 2 - 1] + d[n / 2]) / 2.0
    })
}

/// 期待する行の間隔：`round(line_h_100 × dpi / 96)`
pub fn expected_pitch(line_h_100: f64, dpi: u32) -> i32 {
    (line_h_100 * f64::from(dpi) / 96.0).round() as i32
}

/// 矩形内の画素と背景の輝度差の最大を、文字色と背景の輝度差で割った値（1.0 なら文字色いっぱいの画素がある）
pub fn edge_strength(s: &Shot, r: (i32, i32, i32, i32), bg: u32, fg: u32) -> f64 {
    let (x0, y0, x1, y1) = r;
    let mut best = 0.0f64;
    for y in y0.max(0)..y1.min(s.h) {
        for x in x0.max(0)..x1.min(s.w) {
            best = best.max((lum(s.pixel(x, y)) - lum(bg)).abs());
        }
    }
    let full = (lum(fg) - lum(bg)).abs();
    if full > 0.0 { best / full } else { 0.0 }
}

// ---------------------------------------------------------------------------------------------
// 実行

#[derive(Debug, Default, Clone)]
pub struct Report {
    pub dpi: u32,
    pub scale_pct: u32,
    pub awareness_pmv2: bool,
    pub monitor_dpi: Option<u32>,
    pub line_pitch_px: Option<f64>,
    pub expected_px: Option<i32>,
    /// 100% のときの輪郭の強さに対する比（基準が無ければ None）
    pub edge_contrast: Option<f64>,
    /// 輪郭の強さそのもの（文字色いっぱい＝1.0）
    pub edge_strength: Option<f64>,
    pub notes: Vec<String>,
    pub pass: bool,
}

impl Report {
    pub fn to_json(&self) -> String {
        let opt = |v: Option<f64>| v.map_or("null".to_string(), json_num);
        let notes: Vec<String> = self.notes.iter().map(|n| json_str(n)).collect();
        format!(
            "{{\"kind\":\"dpi\",\"dpi\":{},\"scale_pct\":{},\"awareness_pmv2\":{},\"monitor_dpi\":{},\"line_pitch_px\":{},\"expected_px\":{},\"edge_contrast\":{},\"edge_strength\":{},\"notes\":[{}],\"pass\":{}}}",
            self.dpi,
            self.scale_pct,
            json_bool(self.awareness_pmv2),
            self.monitor_dpi
                .map_or("null".to_string(), |d| d.to_string()),
            opt(self.line_pitch_px),
            self.expected_px
                .map_or("null".to_string(), |e| e.to_string()),
            opt(self.edge_contrast),
            opt(self.edge_strength),
            notes.join(","),
            json_bool(self.pass),
        )
    }
}

/// 判定（純粋関数）。行の間隔は期待値があるときだけ、輪郭は基準があるときだけ判定する
pub fn judge(r: &Report) -> bool {
    let monitor_ok = r.monitor_dpi.is_none_or(|m| m == r.dpi);
    let pitch_ok = match (r.line_pitch_px, r.expected_px) {
        (Some(p), Some(e)) => (p - f64::from(e)).abs() <= f64::from(PITCH_TOL_PX),
        (None, Some(_)) => false, // 期待値があるのに測れなかった
        _ => true,
    };
    let edge_ok = r.edge_contrast.is_none_or(|c| c >= EDGE_MIN_RATIO);
    r.awareness_pmv2 && monitor_ok && pitch_ok && edge_ok
}

fn find_ide_window() -> Option<HWND> {
    let h = unsafe { FindWindowW(w!("ULIDE.Main"), None) }.ok()?;
    (!h.0.is_null()).then_some(h)
}

/// 行番号の欄から測る：（行の間隔、「1」の輪郭の強さ）
pub(crate) fn measure_screen(
    shot: &Shot,
    g: &EGeo,
    p: &Probe,
    t: &Theme,
) -> (Option<f64>, Option<f64>, Vec<String>) {
    let mut notes = Vec::new();
    // 数字は右寄せで右端から 8 DIP 空く。左端 4 DIP と右端 5 DIP は避ける（区切り線などの影響）
    let (x0, x1) = (g.px(g.l + 4.0), g.px(p.text_left - 5.0));
    let (y0, y1) = (g.px(p.text_top).max(0), g.px(g.b - 10.0).min(shot.h));
    let bgs = [t.bg, t.current_line];
    let rows = ink_rows(shot, x0, x1, y0, y1, &bgs, 48);
    let tops = run_tops(&rows, g.px(5.0).max(3) as usize);
    let pitch = pitch_px(&tops);
    if pitch.is_none() {
        notes.push(format!(
            "found {} digit rows in the gutter (need >=3)",
            tops.len()
        ));
    }
    // 「1」で終わる行番号（現在行は文字色が違うので除く）の最後の桁を調べる
    let vis = g.visible_rows();
    let row = (0..vis).find(|&i| (p.top + i) % 10 == 1 && p.top + i != p.line);
    let edge = row.and_then(|i| {
        let r = (
            g.px(p.text_left - 8.0 - DIGIT_W_100 - 1.0),
            g.px(g.row_top(i)),
            g.px(p.text_left - 8.0 + 1.0),
            g.px(g.row_top(i + 1)),
        );
        Some(edge_strength(shot, r, t.bg, t.line_number)).filter(|v| *v > 0.0)
    });
    if edge.is_none() {
        notes.push("no visible line number ending in 1 (edge contrast not measured)".into());
    }
    (pitch, edge, notes)
}

pub fn run(attach: bool, exe: &Path) -> Result<Report, String> {
    let mut ide = None;
    let hwnd = if attach {
        find_ide_window().ok_or("no running IDE window (class ULIDE.Main)")?
    } else {
        let i = proc::launch(exe)?;
        if i.hwnd.0.is_null() {
            return Err(format!(
                "main window (class {}) not found",
                proc::MAIN_CLASS
            ));
        }
        let h = i.hwnd;
        ide = Some(i);
        h
    };
    let result = measure(hwnd, attach);
    if let Some(mut i) = ide {
        i.close();
    }
    result
}

fn measure(hwnd: HWND, attach: bool) -> Result<Report, String> {
    let mut rep = Report::default();
    if !input::ensure_foreground(hwnd) {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    let has_probe = ProbeWindow::available(hwnd);
    let win = has_probe.then(ProbeWindow::new).flatten();
    if !attach {
        let win = win.as_ref().ok_or(
            "the IDE window has no ULIDE.EditorProbe property (EditorProbe not implemented?)",
        )?;
        if !win.ensure_editor_focus(hwnd) {
            return Err("typed characters did not reach the editor".into());
        }
        let text: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
        input::type_text(&text.join("\n"));
        sleep(Duration::from_millis(500));
    }

    // 1. DPI・認識・モニター
    unsafe {
        rep.dpi = GetDpiForWindow(hwnd);
        rep.awareness_pmv2 = AreDpiAwarenessContextsEqual(
            GetWindowDpiAwarenessContext(hwnd),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
        .as_bool();
        let (mut dx, mut dy) = (0u32, 0u32);
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() {
            rep.monitor_dpi = Some(dx);
        }
    }
    rep.scale_pct = (f64::from(rep.dpi) * 100.0 / 96.0).round() as u32;
    if !rep.awareness_pmv2 {
        rep.notes
            .push("window DPI awareness is not PerMonitorV2".into());
    }
    if rep.monitor_dpi.is_some_and(|m| m != rep.dpi) {
        rep.notes.push(format!(
            "window DPI {} differs from the monitor's effective DPI {:?}",
            rep.dpi, rep.monitor_dpi
        ));
    }

    // 2・3. 行の間隔と輪郭（EditorProbe で本文の位置を得られるときだけ）
    let probe = win.as_ref().and_then(|w| w.probe(hwnd, 0));
    let baseline_file = baseline_path();
    let baseline = std::fs::read_to_string(&baseline_file)
        .ok()
        .and_then(|s| Baseline::parse(&s));
    let Some(p) = probe else {
        rep.notes.push(
            "EditorProbe unavailable (the IDE was not started with ULIDE_PERF_READY): line pitch and edge contrast not measured".into(),
        );
        rep.pass = judge(&rep);
        return Ok(rep);
    };
    let info = client_info(hwnd).ok_or("client area unavailable")?;
    let g = EGeo::new(info, &p, &Panels::default());
    let theme = capture::detect_theme();
    sleep(Duration::from_millis(200));
    let shot = capture::capture(info.0, info.1, info.2, info.3).ok_or("screen capture failed")?;
    let (pitch, edge, notes) = measure_screen(&shot, &g, &p, theme);
    rep.notes.extend(notes);
    rep.line_pitch_px = pitch;
    rep.edge_strength = edge;

    match baseline {
        Some(b) => {
            rep.expected_px = Some(expected_pitch(b.line_h_100, rep.dpi));
            match (edge, b.edge_100) {
                (Some(e), Some(e100)) => rep.edge_contrast = Some(e / e100),
                (None, Some(_)) => rep.notes.push("edge contrast not measured".into()),
                (_, None) => rep
                    .notes
                    .push("baseline has no edge contrast; skipped".into()),
            }
        }
        None => {
            // 基準が無い：100% なら今回の値を基準として保存し、そうでなければ probe の行の高さから期待値を出す
            rep.expected_px = Some((p.line_h * f64::from(rep.dpi) / 96.0).round() as i32);
            if rep.scale_pct == 100 {
                let line_h_100 = p.line_h;
                let b = Baseline {
                    line_h_100,
                    edge_100: edge,
                };
                if let Some(dir) = baseline_file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                match std::fs::write(&baseline_file, b.to_json()) {
                    Ok(()) => rep.notes.push(format!(
                        "saved the 100% baseline to {}",
                        baseline_file.display()
                    )),
                    Err(e) => rep.notes.push(format!("could not save the baseline: {e}")),
                }
                rep.edge_contrast = edge.map(|_| 1.0);
            } else {
                rep.notes.push(format!(
                    "no 100% baseline ({}); expected pitch uses the probe's line_h x dpi/96; edge contrast skipped",
                    baseline_file.display()
                ));
            }
        }
    }
    rep.pass = judge(&rep);
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(w: i32, h: i32, f: impl Fn(i32, i32) -> u32) -> Shot {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        Shot::from_pixels((0, 0), w, h, px)
    }

    #[test]
    fn baseline_round_trip() {
        let b = Baseline {
            line_h_100: 17.0,
            edge_100: Some(0.9123),
        };
        assert_eq!(
            Baseline::parse(&b.to_json()),
            Some(Baseline {
                line_h_100: 17.0,
                edge_100: Some(0.9123)
            })
        );
        let n = Baseline {
            line_h_100: 17.5,
            edge_100: None,
        };
        assert_eq!(Baseline::parse(&n.to_json()), Some(n));
        assert!(Baseline::parse("{}").is_none());
        assert!(Baseline::parse("{\"line_h_100\":0}").is_none());
    }

    #[test]
    fn digit_runs_and_pitch() {
        // 17 画素ごとに高さ 11 の文字の行
        let rows: Vec<bool> = (0..100).map(|y| y >= 3 && (y - 3) % 17 < 11).collect();
        let tops = run_tops(&rows, 5);
        assert_eq!(tops, vec![3, 20, 37, 54, 71, 88]);
        assert_eq!(pitch_px(&tops), Some(17.0));
        // 短い汚れ（2 行）は無視する
        let mut noisy = rows.clone();
        noisy[14] = true;
        noisy[15] = true;
        assert_eq!(run_tops(&noisy, 5), tops);
        assert_eq!(pitch_px(&[1, 2]), None);
        // 中央値は 1 つの外れ値に引きずられない
        assert_eq!(pitch_px(&[0, 17, 34, 60, 77]), Some(17.0));
    }

    #[test]
    fn expected_pitch_scales_and_rounds() {
        assert_eq!(expected_pitch(17.0, 96), 17);
        assert_eq!(expected_pitch(17.0, 120), 21); // 21.25
        assert_eq!(expected_pitch(17.0, 144), 26); // 25.5 → 26
        assert_eq!(expected_pitch(17.0, 192), 34);
    }

    #[test]
    fn ink_rows_find_glyph_rows_on_both_backgrounds() {
        let (bg, cur) = (0xFFFFFF, 0xF5F7FA);
        // 行 2〜5 に文字（暗い画素）、行 4 は現在行の背景
        let s = shot(20, 10, |x, y| {
            if (2..6).contains(&y) && x == 10 {
                0x202020
            } else if y == 4 {
                cur
            } else {
                bg
            }
        });
        let rows = ink_rows(&s, 0, 20, 0, 10, &[bg, cur], 48);
        assert_eq!(rows.iter().filter(|&&b| b).count(), 4);
        assert!(rows[2] && rows[5] && !rows[6]);
    }

    #[test]
    fn edge_strength_drops_when_blurred() {
        let (bg, fg) = (0xFFFFFF, 0x8A8A8A);
        let crisp = shot(6, 6, |x, _| if x == 3 { fg } else { bg });
        // ビットマップ拡大で 2 画素に広がり、輪郭がなめらかになった想定（最大の差が小さい）
        let blurred = shot(6, 6, |x, _| if x == 3 || x == 4 { 0xC4C4C4 } else { bg });
        let a = edge_strength(&crisp, (0, 0, 6, 6), bg, fg);
        let b = edge_strength(&blurred, (0, 0, 6, 6), bg, fg);
        assert!((a - 1.0).abs() < 1e-9);
        assert!(b < 0.8 * a);
        assert_eq!(edge_strength(&crisp, (0, 0, 6, 6), bg, bg), 0.0);
    }

    #[test]
    fn judging() {
        let ok = Report {
            dpi: 144,
            awareness_pmv2: true,
            monitor_dpi: Some(144),
            line_pitch_px: Some(26.0),
            expected_px: Some(26),
            edge_contrast: Some(0.95),
            ..Report::default()
        };
        assert!(judge(&ok));
        assert!(judge(&Report {
            line_pitch_px: Some(27.0),
            ..ok.clone()
        })); // ±1
        assert!(!judge(&Report {
            line_pitch_px: Some(28.0),
            ..ok.clone()
        }));
        assert!(!judge(&Report {
            line_pitch_px: None,
            ..ok.clone()
        }));
        assert!(!judge(&Report {
            edge_contrast: Some(0.79),
            ..ok.clone()
        }));
        assert!(judge(&Report {
            edge_contrast: None,
            ..ok.clone()
        })); // 基準なしは見送り
        assert!(!judge(&Report {
            awareness_pmv2: false,
            ..ok.clone()
        }));
        assert!(!judge(&Report {
            monitor_dpi: Some(96),
            ..ok.clone()
        }));
        // 期待値が無ければ間隔は見ない
        assert!(judge(&Report {
            expected_px: None,
            line_pitch_px: None,
            ..ok.clone()
        }));
    }

    #[test]
    fn json_shape() {
        let r = Report {
            dpi: 120,
            scale_pct: 125,
            awareness_pmv2: true,
            monitor_dpi: Some(120),
            line_pitch_px: Some(21.0),
            expected_px: Some(21),
            edge_contrast: Some(0.9),
            edge_strength: None,
            notes: vec!["a\"b".into()],
            pass: true,
        };
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"dpi\",\"dpi\":120,\"scale_pct\":125,\"awareness_pmv2\":true,\"monitor_dpi\":120,\"line_pitch_px\":21.00,\"expected_px\":21,\"edge_contrast\":0.90,\"edge_strength\":null,\"notes\":[\"a\\\"b\"],\"pass\":true}"
        );
    }

    #[test]
    fn baseline_path_ends_with_expected_name() {
        let p = baseline_path();
        assert!(p.ends_with(Path::new("ulide-perf").join("dpi-baseline.json")));
    }
}
