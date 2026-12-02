//! `ulide-perf dpi --simulate <dpi>`：Windows の表示設定を変えずに、IDE の `WM_DPICHANGED` の処理全体を確かめる。
//!
//! `WM_DPICHANGED` はポインターを運ぶため別プロセスから送れない（OS が拒否する）。そこで測定時だけ IDE が受ける
//! `WM_APP + 0x51`（推奨矩形を lParam に詰める）を送り、IDE の中で同じ処理を呼ばせる（A-032）。IDE は DPI を
//! `WM_DPICHANGED` から自分で持つので、`GetDpiForWindow` は実際のモニターの値のままでも、probe の `dpi` が変わる。
//! 手順：96 で状態を記録 → 指定 DPI へ → 確認 → 96 へ戻す（元の矩形） → 確認。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::capture::{self, Shot, Theme};
use crate::dpi::{ink_rows, pitch_px, run_spans};
use crate::e2e::client_info;
use crate::e2e_edit::EGeo;
use crate::input;
use crate::layout::Panels;
use crate::probe::{Probe, ProbeWindow};
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_str};

/// 矩形（left, top, right, bottom）
pub type R = (i32, i32, i32, i32);

/// 推奨矩形：現在のウィンドウの矩形を左上を固定して `dpi / 96` 倍し、作業領域に収める
/// （はみ出すなら先に左・上へずらし、それでも大きければ作業領域の大きさに縮める）
pub fn scale_rect(r: R, dpi: u32, work: R) -> R {
    let k = f64::from(dpi) / 96.0;
    let (w, h) = (r.2 - r.0, r.3 - r.1);
    let nw = ((f64::from(w) * k).round() as i32).min(work.2 - work.0);
    let nh = ((f64::from(h) * k).round() as i32).min(work.3 - work.1);
    let l = r.0.clamp(work.0, (work.2 - nw).max(work.0));
    let t = r.1.clamp(work.1, (work.3 - nh).max(work.1));
    (l, t, l + nw, t + nh)
}

/// 2 つの矩形の各辺の差が `tol` 画素以内か
pub fn rect_close(a: R, b: R, tol: i32) -> bool {
    (a.0 - b.0).abs() <= tol
        && (a.1 - b.1).abs() <= tol
        && (a.2 - b.2).abs() <= tol
        && (a.3 - b.3).abs() <= tol
}

/// `line_h`（DIP）が新しい DPI の物理ピクセルの格子に乗っているか（`line_h × dpi / 96` が整数 ±0.01）
pub fn on_pixel_grid(line_h: f64, dpi: u32) -> bool {
    let px = line_h * f64::from(dpi) / 96.0;
    (px - px.round()).abs() <= 0.01
}

/// 状態（内容・カーソル・選択・先頭行）が同じか
pub fn same_state(a: &Probe, b: &Probe) -> bool {
    (a.hash, a.line, a.col, a.sel, a.top) == (b.hash, b.line, b.col, b.sel, b.top)
}

fn state_text(p: &Probe) -> String {
    format!(
        "hash {:016x} cursor ({},{}) sel [{},{}] top {}",
        p.hash, p.line, p.col, p.sel.0, p.sel.1, p.top
    )
}

fn median(v: &mut [usize]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2] as f64
    } else {
        (v[n / 2 - 1] + v[n / 2]) as f64 / 2.0
    })
}

pub struct Sim {
    pub dpi: u32,
    pub checks: Vec<(&'static str, bool, String)>,
    pub notes: Vec<String>,
}

impl Sim {
    pub fn pass(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|c| c.1)
    }

    pub fn to_json(&self) -> String {
        let checks: Vec<String> = self
            .checks
            .iter()
            .map(|(n, ok, _)| format!("{}:{}", json_str(n), json_bool(*ok)))
            .collect();
        let mut notes: Vec<String> = self
            .checks
            .iter()
            .map(|(n, _, d)| json_str(&format!("{n}: {d}")))
            .collect();
        notes.extend(self.notes.iter().map(|n| json_str(n)));
        format!(
            "{{\"kind\":\"dpi_sim\",\"dpi\":{},\"pass\":{},\"checks\":{{{}}},\"notes\":[{}]}}",
            self.dpi,
            json_bool(self.pass()),
            checks.join(","),
            notes.join(",")
        )
    }
}

// ---------------------------------------------------------------------------------------------
// WM_DPICHANGED の送信

pub(crate) fn window_rect(hwnd: HWND) -> Option<R> {
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc).ok()? };
    Some((rc.left, rc.top, rc.right, rc.bottom))
}

pub(crate) fn work_area(hwnd: HWND) -> Option<R> {
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return None;
        }
    }
    let w = mi.rcWork;
    Some((w.left, w.top, w.right, w.bottom))
}

/// perf 専用の `WM_APP + 0x51`（IDE は `ULIDE_PERF_READY` のときだけ受ける）で DPI の変更を模擬する。
/// wParam＝DPI、lParam＝推奨矩形の left・top・right・bottom（下位から i16 × 4）。IDE は自分のプロセスの中で
/// `WM_DPICHANGED` と同じ処理を呼ぶ（`WM_DPICHANGED` はポインターを運ぶため別プロセスからは送れない：A-032）
pub(crate) fn send_dpi_changed(hwnd: HWND, _pid: u32, dpi: u32, rect: R) -> Result<(), String> {
    let pack = |v: i32| u64::from(v as i16 as u16);
    let lp = (pack(rect.0) | pack(rect.1) << 16 | pack(rect.2) << 32 | pack(rect.3) << 48) as isize;
    let mut res = 0usize;
    let r = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_APP + 0x51,
            WPARAM(dpi as usize),
            LPARAM(lp),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut res),
        )
    };
    if r.0 == 0 {
        Err("WM_APP+0x51 timed out".to_string())
    } else if res != 1 {
        Err("the IDE ignored WM_APP+0x51 (not started with ULIDE_PERF_READY?)".to_string())
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// 画面からの測定

struct Seen {
    probe: Probe,
    /// 行番号の数字の上端の間隔（画素）
    pitch: Option<f64>,
    /// 数字の高さの中央値（画素）
    glyph_h: Option<f64>,
    win: Option<R>,
}

/// 行番号の欄の「文字のある行」（`dpi::measure_screen` と同じ範囲）
fn gutter_rows(shot: &Shot, g: &EGeo, p: &Probe, t: &Theme) -> (Vec<bool>, usize) {
    let (x0, x1) = (g.px(g.l + 4.0), g.px(p.text_left - 5.0));
    let (y0, y1) = (g.px(p.text_top).max(0), g.px(g.b - 10.0).min(shot.h));
    let rows = ink_rows(shot, x0, x1, y0, y1, &[t.bg, t.current_line], 48);
    (rows, g.px(5.0).max(3) as usize)
}

/// probe と画面を取り込んで行の間隔・数字の高さを測る。測れなければ 300 ms おいて最大 4 回
fn observe(hwnd: HWND, win: &ProbeWindow) -> Result<Seen, String> {
    let theme = capture::detect_theme();
    let mut seen = None;
    for attempt in 0..4 {
        if attempt > 0 {
            sleep(Duration::from_millis(300));
        }
        if !input::ensure_foreground(hwnd) {
            continue;
        }
        let Some(p) = win.probe(hwnd, 0) else {
            continue;
        };
        let Some(mut info) = client_info(hwnd) else {
            continue;
        };
        // GetDpiForWindow はモニターの値のまま。IDE の DPI（probe）で倍率を決める
        info.4 = p.dpi.max(96) as f32 / 96.0;
        let Some(shot) = capture::capture(info.0, info.1, info.2, info.3) else {
            continue;
        };
        let g = EGeo::new(info, &p, &Panels::default());
        let (rows, min_len) = gutter_rows(&shot, &g, &p, theme);
        let spans = run_spans(&rows, min_len);
        let tops: Vec<usize> = spans.iter().map(|s| s.0).collect();
        let mut lens: Vec<usize> = spans.iter().map(|s| s.1).collect();
        let s = Seen {
            probe: p,
            pitch: pitch_px(&tops),
            glyph_h: median(&mut lens),
            win: window_rect(hwnd),
        };
        let done = s.pitch.is_some();
        seen = Some(s);
        if done {
            break;
        }
    }
    seen.ok_or_else(|| "could not probe/capture the IDE window".to_string())
}

fn pitch_check(pitch: Option<f64>, line_h: f64, dpi: u32) -> (bool, String) {
    let expect = (line_h * f64::from(dpi) / 96.0).round();
    match pitch {
        Some(p) => (
            (p - expect).abs() <= 1.0,
            format!(
                "gutter digit pitch {p} px, expected round({line_h} x {dpi}/96) = {expect} +-1"
            ),
        ),
        None => (
            false,
            format!("gutter digit pitch not measurable (expected {expect})"),
        ),
    }
}

pub fn run(dpi: u32, exe: &Path) -> Result<Sim, String> {
    let mut ide = proc::launch(exe)?;
    let r = simulate(&ide, dpi);
    ide.close();
    r
}

fn simulate(ide: &Ide, dpi: u32) -> Result<Sim, String> {
    let hwnd = ide.hwnd;
    if hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !ProbeWindow::available(hwnd) {
        return Err("the IDE window has no ULIDE.EditorProbe property".into());
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(hwnd) {
        sleep(Duration::from_secs(1));
        if !input::ensure_foreground(hwnd) {
            return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
        }
    }
    if !win.ensure_editor_focus(hwnd) {
        return Err("typed characters did not reach the editor".into());
    }
    let text: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
    input::type_text(&text.join("\n"));
    sleep(Duration::from_millis(500));

    // 1. 96 での状態
    let s0 = observe(hwnd, &win)?;
    let p0 = s0.probe;
    let orig = s0.win.ok_or("window rect unavailable")?;
    let work = work_area(hwnd).ok_or("monitor work area unavailable")?;
    let mut sim = Sim {
        dpi,
        checks: Vec::new(),
        notes: Vec::new(),
    };
    sim.notes.push(format!(
        "before: dpi {}, line_h {}, text_left {}, {}, window {:?}, pitch {:?} px, digit height {:?} px",
        p0.dpi,
        p0.line_h,
        p0.text_left,
        state_text(&p0),
        orig,
        s0.pitch,
        s0.glyph_h
    ));
    if p0.dpi != 96 {
        sim.notes.push(format!(
            "the IDE started at {} dpi (not 96): the monitor is scaled, so 'back' returns to 96 anyway",
            p0.dpi
        ));
    }

    // 2. 指定 DPI へ
    let want = scale_rect(orig, dpi, work);
    if want.2 - want.0 < (orig.2 - orig.0) * dpi as i32 / 96 - 2 {
        sim.notes.push(format!(
            "suggested rect was clamped to the work area {work:?} (window {orig:?} x {dpi}/96 does not fit); the client size in DIP differs from before"
        ));
    }
    send_dpi_changed(hwnd, ide.pid, dpi, want).map_err(|e| {
        format!(
            "{e}; IDE process exited: {}; probe still answers: {}",
            ide.wait_exit(0),
            win.probe(hwnd, 0).is_some()
        )
    })?;
    sleep(Duration::from_millis(500));
    let s1 = observe(hwnd, &win)?;
    let p1 = s1.probe;
    sim.notes.push(format!(
        "after {dpi}: probe dpi {}, line_h {}, text_left {}, {}, window {:?} (suggested {want:?}), pitch {:?} px, digit height {:?} px",
        p1.dpi, p1.line_h, p1.text_left, state_text(&p1), s1.win, s1.pitch, s1.glyph_h
    ));
    sim.checks.push((
        "dpi",
        p1.dpi == dpi,
        format!("probe dpi {} (want {dpi})", p1.dpi),
    ));
    sim.checks.push((
        "line_h_grid",
        on_pixel_grid(p1.line_h, dpi),
        format!(
            "line_h {} DIP x {dpi}/96 = {:.3} px (want an integer +-0.01)",
            p1.line_h,
            p1.line_h * f64::from(dpi) / 96.0
        ),
    ));
    let tol = 96.0 / f64::from(dpi);
    sim.checks.push((
        "line_h_dip",
        (p1.line_h - p0.line_h).abs() <= tol,
        format!(
            "line_h {} DIP vs {} DIP before (tolerance {tol:.3})",
            p1.line_h, p0.line_h
        ),
    ));
    sim.checks.push((
        "state",
        same_state(&p0, &p1),
        format!("before: {}; after: {}", state_text(&p0), state_text(&p1)),
    ));
    sim.checks.push((
        "window_rect",
        s1.win.is_some_and(|w| rect_close(w, want, 2)),
        format!("window {:?} vs suggested {want:?} (+-2 px)", s1.win),
    ));
    let (ok, d) = pitch_check(s1.pitch, p1.line_h, dpi);
    sim.checks.push(("pitch", ok, d));
    if let (Some(h0), Some(h1)) = (s0.glyph_h, s1.glyph_h) {
        sim.notes.push(format!(
            "digit height {h0} -> {h1} px (ratio {:.2}, expected about {:.2}); reported only",
            h1 / h0,
            f64::from(dpi) / 96.0
        ));
    }

    // 3. 96 へ戻す（元の矩形）
    send_dpi_changed(hwnd, ide.pid, 96, orig).map_err(|e| {
        format!(
            "(going back to 96) {e}; IDE process exited: {}",
            ide.wait_exit(0)
        )
    })?;
    sleep(Duration::from_millis(500));
    let s2 = observe(hwnd, &win)?;
    let p2 = s2.probe;
    sim.notes.push(format!(
        "back to 96: probe dpi {}, line_h {}, text_left {}, {}, window {:?}, pitch {:?} px",
        p2.dpi,
        p2.line_h,
        p2.text_left,
        state_text(&p2),
        s2.win,
        s2.pitch
    ));
    sim.checks.push((
        "back_dpi",
        p2.dpi == 96,
        format!("probe dpi {} (want 96)", p2.dpi),
    ));
    sim.checks.push((
        "back_line_h",
        (p2.line_h - p0.line_h).abs() <= 0.01,
        format!("line_h {} vs {} before", p2.line_h, p0.line_h),
    ));
    sim.checks.push((
        "back_state",
        same_state(&p0, &p2),
        format!("before: {}; after: {}", state_text(&p0), state_text(&p2)),
    ));
    sim.checks.push((
        "back_window_rect",
        s2.win.is_some_and(|w| rect_close(w, orig, 2)),
        format!("window {:?} vs original {orig:?} (+-2 px)", s2.win),
    ));
    let (ok, d) = pitch_check(s2.pitch, p0.line_h, 96);
    sim.checks.push(("back_pitch", ok, d));
    Ok(sim)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: R = (0, 0, 1920, 1040);

    #[test]
    fn scales_around_top_left() {
        // 800 x 600 を 150%：左上は固定、1200 x 900
        assert_eq!(
            scale_rect((100, 100, 900, 700), 144, WORK),
            (100, 100, 1300, 1000)
        );
        assert_eq!(
            scale_rect((100, 100, 900, 700), 96, WORK),
            (100, 100, 900, 700)
        );
        // 端数は四捨五入（801 x 601 を 150% → 1202 x 902）
        assert_eq!(scale_rect((0, 0, 801, 601), 144, WORK), (0, 0, 1202, 902));
    }

    #[test]
    fn clamps_to_work_area() {
        // 下へはみ出す分は上へずらし、それでも大きければ縮める
        assert_eq!(
            scale_rect((100, 300, 900, 900), 144, WORK),
            (100, 140, 1300, 1040)
        );
        // 200%：1600 x 1200 → 高さを作業領域（1040）に縮め、上端を 0 へ
        assert_eq!(
            scale_rect((100, 100, 900, 700), 192, WORK),
            (100, 0, 1700, 1040)
        );
        // 右へはみ出す分は左へずらす
        assert_eq!(
            scale_rect((1000, 0, 1800, 600), 144, WORK),
            (720, 0, 1920, 900)
        );
        // 作業領域の原点が負でも収まる
        let r = scale_rect((-1900, 10, -1100, 610), 192, (-1920, 0, 0, 1040));
        assert!(r.0 >= -1920 && r.2 <= 0 && r.1 >= 0 && r.3 <= 1040);
    }

    #[test]
    fn rect_and_grid_helpers() {
        assert!(rect_close((0, 0, 10, 10), (2, -2, 8, 12), 2));
        assert!(!rect_close((0, 0, 10, 10), (3, 0, 10, 10), 2));
        assert!(on_pixel_grid(17.0, 96));
        assert!(!on_pixel_grid(17.0, 144)); // 25.5 px
        assert!(on_pixel_grid(17.333_333, 144)); // 26 px
        assert!(on_pixel_grid(16.0, 192)); // 32 px
        assert!(!on_pixel_grid(17.0, 120)); // 21.25 px
    }

    #[test]
    fn state_comparison() {
        let a = Probe {
            hash: 1,
            line: 30,
            col: 8,
            sel: (5, 5),
            top: 1,
            ..Probe::default()
        };
        let mut b = a;
        b.line_h = 99.0; // 状態ではない
        assert!(same_state(&a, &b));
        b.top = 2;
        assert!(!same_state(&a, &b));
    }

    #[test]
    fn pitch_expectation() {
        assert!(pitch_check(Some(26.0), 17.333, 144).0);
        assert!(pitch_check(Some(27.0), 17.333, 144).0);
        assert!(!pitch_check(Some(29.0), 17.333, 144).0);
        assert!(!pitch_check(None, 17.0, 96).0);
    }

    #[test]
    fn json_shape_and_pass() {
        let sim = Sim {
            dpi: 144,
            checks: vec![
                ("dpi", true, "ok".into()),
                ("pitch", false, "26 vs 17".into()),
            ],
            notes: vec!["n".into()],
        };
        assert!(!sim.pass());
        assert_eq!(
            sim.to_json(),
            "{\"kind\":\"dpi_sim\",\"dpi\":144,\"pass\":false,\"checks\":{\"dpi\":true,\"pitch\":false},\"notes\":[\"dpi: ok\",\"pitch: 26 vs 17\",\"n\"]}"
        );
        let ok = Sim {
            dpi: 144,
            checks: vec![("dpi", true, String::new())],
            notes: vec![],
        };
        assert!(ok.pass());
        assert!(
            !Sim {
                dpi: 1,
                checks: vec![],
                notes: vec![]
            }
            .pass()
        );
    }

    #[test]
    fn median_works() {
        assert_eq!(median(&mut [3, 1, 2]), Some(2.0));
        assert_eq!(median(&mut [4, 1]), Some(2.5));
        assert_eq!(median(&mut []), None);
    }
}
