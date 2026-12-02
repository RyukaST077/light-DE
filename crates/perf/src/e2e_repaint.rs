//! `ulide-perf e2e --only repaint`：E233〜E242（specs/012-fast-full-repaint/contracts/perf-cli.md §4）。
//!
//! 各ステップは、操作の直後の画面（クライアント領域）と、測定ツールが `RedrawWindow(RDW_INVALIDATE | RDW_UPDATENOW)`
//! で全体を描き直させた後の画面が、画素単位で同じであることを確かめる（A-008）。取り込みは画面が 200 ms 変わらなく
//! なってから行う。描き直しの経路（帯の分け方・準備の使い回し）に依らず、取り残し・継ぎ目・古い強調を見つける。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_B, VK_BACK, VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_T, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
};

use crate::capture::Shot;
use crate::dialog;
use crate::dpi_sim;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, WAIT_MS};
use crate::e2e_find::{open_bar, open_data, set_query};
use crate::fixtures;
use crate::input::{self, Mods};
use crate::proc;

/// 大きなファイルの読み込みの待ち（ms）
const OPEN_BIG_MS: u64 = 30_000;
/// 画面が変わらないとみなす間隔
const STILL: Duration = Duration::from_millis(200);
/// 画面が落ち着くまでの上限
const SETTLE_MAX: Duration = Duration::from_secs(4);
/// E240 の放置の時間
const IDLE_SECS: u64 = 5;
/// ライトの構文の色（keyword）：e2e_syntax の配色表と同じ値
const KEYWORD_LIGHT: u32 = 0x0000FF;

type R = Result<String, String>;

// ---------------------------------------------------------------------------------------------
// 判定（純粋関数）

/// 2 枚の画素の違い：(違う画素の数, 外接矩形 [x0, y0, x1, y1))。同じなら None（大きさが違えば全体）
pub fn diff_bbox(a: &Shot, b: &Shot) -> Option<(usize, (i32, i32, i32, i32))> {
    if a.w != b.w || a.h != b.h {
        return Some((
            (a.w * a.h).max(b.w * b.h) as usize,
            (0, 0, a.w.max(b.w), a.h.max(b.h)),
        ));
    }
    let (mut n, mut bb) = (0usize, (i32::MAX, i32::MAX, i32::MIN, i32::MIN));
    for y in 0..a.h {
        for x in 0..a.w {
            if a.pixel(x, y) != b.pixel(x, y) {
                n += 1;
                bb = (bb.0.min(x), bb.1.min(y), bb.2.max(x + 1), bb.3.max(y + 1));
            }
        }
    }
    (n > 0).then_some((n, bb))
}

/// 描き直しの記録（JSON Lines）の中身の確認（E241）：記録の件数を返す
pub fn check_paint_log(text: &str, forbidden: &[&str]) -> Result<usize, String> {
    let lines: Vec<&str> = text.lines().collect();
    let Some((last, recs)) = lines.split_last() else {
        return Err("the paint log is empty".into());
    };
    if *last != "{\"dropped\":0}" {
        return Err(format!(
            "the last line is not {{\"dropped\":0}} ({} bytes)",
            last.len()
        ));
    }
    if recs.is_empty() || recs.len() > 10_000 {
        return Err(format!("{} records (want 1..=10000)", recs.len()));
    }
    for (i, l) in recs.iter().enumerate() {
        let body = l
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .ok_or_else(|| format!("line {} is not a JSON object", i + 1))?;
        for kv in body.split(',') {
            let (k, v) = kv
                .split_once(':')
                .ok_or_else(|| format!("line {}: not key:value", i + 1))?;
            let key_ok = k.len() > 2
                && k.starts_with('"')
                && k.ends_with('"')
                && k[1..k.len() - 1]
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
            if !key_ok || v.parse::<f64>().is_err() {
                return Err(format!(
                    "line {}: a key or value is not a plain number field",
                    i + 1
                ));
            }
        }
    }
    for f in forbidden {
        if text.contains(f) {
            return Err(format!(
                "the paint log contains a forbidden string ({} bytes)",
                f.len()
            ));
        }
    }
    Ok(recs.len())
}

/// 黄色の画素（カラー絵文字の顔の色：R・G が高く B が低い）の数
fn count_yellow(s: &Shot, x0: i32, y0: i32, x1: i32, y1: i32) -> usize {
    let mut n = 0;
    for y in y0.max(0)..y1.min(s.h) {
        for x in x0.max(0)..x1.min(s.w) {
            let p = s.pixel(x, y);
            let (r, g, b) = ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF);
            if r > 200 && g > 140 && b < 110 {
                n += 1;
            }
        }
    }
    n
}

// ---------------------------------------------------------------------------------------------
// 画面の取り込みと比較

/// 画面が `STILL` の間変わらなくなってからの取り込み
fn still(ed: &Ed) -> Result<Shot, String> {
    let end = Instant::now() + SETTLE_MAX;
    let mut prev = ed.capture()?.0;
    loop {
        sleep(STILL);
        let cur = ed.capture()?.0;
        if diff_bbox(&prev, &cur).is_none() {
            return Ok(cur);
        }
        if Instant::now() >= end {
            return Err("the screen did not settle within 4 s".into());
        }
        prev = cur;
    }
}

/// 操作の直後の画面と、全体を描き直させた後の画面が同じこと。直後の画面を返す
fn same_after_redraw(ed: &Ed, id: &str) -> Result<(Shot, String), String> {
    ed.dock()?;
    let a = still(ed)?;
    unsafe {
        let _ = RedrawWindow(
            Some(ed.ide.hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW,
        );
    }
    let b = still(ed)?;
    match diff_bbox(&a, &b) {
        None => {
            let d = format!("{}x{} px identical after a full redraw", a.w, a.h);
            Ok((a, d))
        }
        Some((n, bb)) => {
            ed.save_shot(&format!("{id}_after_op"), &a);
            ed.save_shot(&format!("{id}_after_redraw"), &b);
            Err(format!(
                "{n} px differ after a full redraw, bbox x {}..{} y {}..{}",
                bb.0, bb.2, bb.1, bb.3
            ))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 準備・操作

fn launch<'a>(
    exe: &Path,
    shots: Option<&'a Path>,
    extra: &[(&str, &str)],
) -> Result<Ed<'a>, String> {
    let mut env = vec![("ULIDE_PERF_THEME", "light")];
    env.extend_from_slice(extra);
    Ed::launch_env(exe, shots, &env)
}

fn open_path(ed: &Ed, path: &Path) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    ed.fg()?;
    input::chord(
        Mods::CTRL,
        windows::Win32::UI::Input::KeyboardAndMouse::VK_O,
    );
    dialog::pick(&ed.ide, path)?;
    ed.wait(&format!("{name} opened"), OPEN_BIG_MS, |f| {
        f.is_active(&name) && !f.busy() && f.dialog.is_none()
    })?;
    Ok(())
}

/// 行 `line`（1 始まり）の行頭へ
fn go_line(ed: &Ed, line: u64) -> Result<(), String> {
    ed.fg()?;
    input::key(VK_HOME, true, false);
    sleep(Duration::from_millis(100));
    input::repeat(VK_DOWN, (line - 1) as usize);
    ed.wait(&format!("caret on line {line}"), 10_000, |f| {
        f.p.line == line
    })?;
    Ok(())
}

fn keys(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY, n: usize, shift: bool) {
    for _ in 0..n {
        input::key(vk, false, shift);
        sleep(Duration::from_millis(60));
    }
}

/// 検索語の欄で検索が済むまで待つ（`qc` 文字）
fn wait_query(ed: &Ed, qc: u64) -> Result<(), String> {
    ed.wait(&format!("search settled ({qc} chars)"), OPEN_BIG_MS, |f| {
        f.find
            .as_ref()
            .is_some_and(|x| x.open && !x.pending && x.query_chars == qc)
    })?;
    Ok(())
}

/// E233 の操作：find_1mb.txt → 検索バー → `n` → BackSpace → `n`
fn find_n_back_n(ed: &Ed) -> Result<(), String> {
    fixtures::ensure_find_files()?;
    open_data(ed, "find_1mb.txt", OPEN_BIG_MS)?;
    open_bar(ed, false)?;
    set_query(ed, "")?;
    wait_query(ed, 0)?;
    input::type_text("n");
    wait_query(ed, 1)?;
    input::tap(VK_BACK);
    wait_query(ed, 0)?;
    input::type_text("n");
    wait_query(ed, 1)
}

fn tab_dir() -> Result<PathBuf, String> {
    fixtures::ensure_tab_files()
}

/// lines1000_a.rs と lines1000_b.rs を開き、両方 500 行目に置く（アクティブは b）
fn open_two(ed: &Ed) -> Result<(), String> {
    let dir = tab_dir()?;
    for n in ["lines1000_a.rs", "lines1000_b.rs"] {
        open_path(ed, &dir.join(n))?;
        go_line(ed, 500)?;
    }
    Ok(())
}

fn ctrl_tabs(ed: &Ed, n: usize) -> Result<(), String> {
    ed.fg()?;
    for _ in 0..n {
        input::chord(Mods::CTRL, VK_TAB);
        sleep(Duration::from_millis(150));
    }
    Ok(())
}

fn write_work(ed: &Ed, name: &str, text: &str) -> Result<PathBuf, String> {
    let p = ed.fx.work(name);
    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(p)
}

// ---------------------------------------------------------------------------------------------
// ステップ

fn e233(ed: &mut Ed) -> R {
    find_n_back_n(ed)?;
    let (shot, d) = same_after_redraw(ed, "E233")?;
    let f = ed.full()?;
    let g = ed.geo(&f)?;
    // IDE はライトで起動している（システムのテーマに依らない）
    let t = &crate::capture::LIGHT;
    let bg = t.find_match_bg(t.bg);
    let bg_cur = t.find_match_bg(t.current_line);
    let rows = g.visible_rows();
    let with = (0..rows)
        .filter(|&i| {
            let (x0, y0, x1, y1) = g.text_rect(i, 0.0, g.text_right() - g.p.text_left);
            shot.count_near(x0, y0, x1, y1, bg, 2) + shot.count_near(x0, y0, x1, y1, bg_cur, 2) > 0
        })
        .count() as u64;
    // 溝の目印（focus_border）：本文の右端からエディタの右端まで
    let (gx0, gy0, gx1, gy1) = (g.px(g.text_right()), g.px(g.t), g.px(g.r), g.px(g.b));
    let marks = shot.count_near(gx0, gy0, gx1, gy1, t.focus_border, 3);
    if with * 10 < rows * 8 || marks == 0 {
        return Err(format!(
            "{d}; rows with the match background {with}/{rows}, scrollbar marker px {marks}"
        ));
    }
    Ok(format!(
        "{d}; rows with the match background {with}/{rows}, marker px {marks}"
    ))
}

fn e234(ed: &mut Ed) -> R {
    open_path(ed, &tab_dir()?.join("lines1000_a.rs"))?;
    go_line(ed, 500)?;
    keys(VK_NEXT, 3, false);
    keys(VK_PRIOR, 1, false);
    let (shot, d) = same_after_redraw(ed, "E234")?;
    let kw = shot.count_near(0, 0, shot.w, shot.h, KEYWORD_LIGHT, 40);
    if kw == 0 {
        return Err(format!("{d}; no keyword-colored pixels"));
    }
    Ok(format!("{d}; keyword px {kw}"))
}

fn e235(ed: &mut Ed) -> R {
    open_path(ed, &tab_dir()?.join("lines1000_b.rs"))?;
    go_line(ed, 500)?;
    ctrl_tabs(ed, 3)?;
    let f = ed.wait("two tabs", WAIT_MS, |f| f.tabs.len() >= 2)?;
    let (_, d) = same_after_redraw(ed, "E235")?;
    Ok(format!("{d}; tabs {}", f.tabs_brief()))
}

fn e236(ed: &mut Ed) -> R {
    let long: String = (1..=400)
        .map(|i| {
            format!(
                "let v{i:04} = \"{}\"; // {}\n",
                "abcdefghij".repeat(12),
                i % 7
            )
        })
        .collect();
    let p = write_work(ed, "rp_long.rs", &long)?;
    open_path(ed, &p)?;
    go_line(ed, 120)?;
    // 横スクロール（行末へ）→ 複数行の選択（Shift+↓ × 9：帯の境目をまたぐ）
    input::key(VK_END, false, false);
    sleep(Duration::from_millis(100));
    keys(VK_DOWN, 9, true);
    // 選択を保ったまま 1 画面送って戻す
    keys(VK_NEXT, 1, true);
    keys(VK_PRIOR, 1, true);
    let f = ed.full()?;
    if f.p.sel.0 == f.p.sel.1 {
        return Err("the selection is empty".into());
    }
    let (_, d) = same_after_redraw(ed, "E236")?;
    Ok(format!("{d}; caret line {}, top {}", f.p.line, f.p.top))
}

fn e237(ed: &mut Ed) -> R {
    let text: String = (1..=300)
        .map(|i| format!("日本語の行 {i} \u{1F600} 制御\u{1}\u{7}文字\tabc\n"))
        .collect();
    let p = write_work(ed, "rp_text.txt", &text)?;
    open_path(ed, &p)?;
    go_line(ed, 100)?;
    keys(VK_NEXT, 1, false);
    keys(VK_PRIOR, 1, false);
    let (shot, d) = same_after_redraw(ed, "E237")?;
    let f = ed.full()?;
    let g = ed.geo(&f)?;
    let (x0, y0, x1, y1) = (
        g.px(g.p.text_left),
        g.px(g.t),
        g.px(g.text_right()),
        g.px(g.b),
    );
    let yellow = count_yellow(&shot, x0, y0, x1, y1);
    if yellow < 30 {
        return Err(format!(
            "{d}; color emoji px {yellow} (< 30: color layers missing?)"
        ));
    }
    Ok(format!("{d}; color emoji px {yellow}"))
}

fn e238(ed: &mut Ed) -> R {
    open_path(ed, &tab_dir()?.join("lines1000_a.rs"))?;
    go_line(ed, 500)?;
    let hwnd = ed.ide.hwnd;
    let orig = dpi_sim::window_rect(hwnd).ok_or("window rect unavailable")?;
    let work = dpi_sim::work_area(hwnd).ok_or("work area unavailable")?;
    dpi_sim::send_dpi_changed(hwnd, ed.ide.pid, 144, dpi_sim::scale_rect(orig, 144, work))?;
    ed.wait("probe dpi 144", WAIT_MS, |f| f.p.dpi == 144)?;
    sleep(Duration::from_millis(300));
    ed.fg()?;
    keys(VK_NEXT, 1, false);
    open_bar(ed, false)?;
    set_query(ed, "fn")?;
    wait_query(ed, 2)?;
    let r = same_after_redraw(ed, "E238");
    // 96 に戻す（次のステップは IDE を起動し直すが、念のため）
    let _ = dpi_sim::send_dpi_changed(hwnd, ed.ide.pid, 96, orig);
    let (_, d) = r?;
    Ok(format!("{d} at 144 dpi"))
}

fn e239(ed: &mut Ed) -> R {
    open_two(ed)?;
    let hwnd = ed.ide.hwnd;
    let (l, t, r, b) = dpi_sim::window_rect(hwnd).ok_or("window rect unavailable")?;
    let (w, h) = (r - l, b - t);
    for ww in [w - 200, w] {
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                ww,
                h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .map_err(|e| format!("SetWindowPos: {e}"))?;
        }
        sleep(Duration::from_millis(400));
    }
    ed.fg()?;
    keys(VK_NEXT, 1, false);
    ctrl_tabs(ed, 1)?;
    let (_, d) = same_after_redraw(ed, "E239")?;
    Ok(format!("{d} after resizing {w} -> {} -> {w} px", w - 200))
}

fn e242(ed: &mut Ed) -> R {
    open_two(ed)?;
    open_bar(ed, false)?;
    set_query(ed, "n")?;
    wait_query(ed, 1)?;
    // ツリー（Ctrl+B）とターミナル（Ctrl+Shift+T）の領域を出す
    ed.fg()?;
    input::chord(Mods::CTRL, VK_B);
    sleep(Duration::from_millis(300));
    input::chord(Mods::CTRL_SHIFT, VK_T);
    sleep(Duration::from_millis(300));
    ctrl_tabs(ed, 1)?;
    let f = ed.full()?;
    let (_, d) = same_after_redraw(ed, "E242")?;
    Ok(format!(
        "{d}; tree {} (Ctrl+B, Ctrl+Shift+T sent)",
        if f.tree.is_some() {
            "workspace"
        } else {
            "placeholder/none"
        }
    ))
}

/// E240：測定用の記録なしで E233〜E235 の操作 → 5 秒の放置で CPU +0・更新 0、記録のファイルが無い
fn e240(exe: &Path, shots: Option<&Path>) -> R {
    let started = std::time::SystemTime::now();
    let ed = launch(exe, shots, &[])?;
    let r = (|| -> R {
        find_n_back_n(&ed)?;
        input::tap(windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE);
        open_two(&ed)?;
        keys(VK_NEXT, 2, false);
        ctrl_tabs(&ed, 1)?;
        ed.dock()?;
        sleep(Duration::from_secs(2));
        let (ox, oy, w, h, _) = ed.info()?;
        let region = RECT {
            left: ox,
            top: oy,
            right: ox + w,
            bottom: oy + h,
        };
        let cpu0 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
        let updates = crate::latency::count_updates(region, Duration::from_secs(IDLE_SECS))?;
        let cpu1 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
        let delta = cpu1.saturating_sub(cpu0);
        let d = format!("idle {IDLE_SECS} s: CPU +{delta} x100ns, client updates {updates}");
        if delta == 0 && updates == 0 {
            Ok(d)
        } else {
            Err(d)
        }
    })();
    ed.finish();
    let d = r?;
    // 記録のファイル（`ulide-paint*`・`*paint*.jsonl`）が一時フォルダに新しく作られていない
    let tmp = std::env::temp_dir();
    let created: Vec<String> = std::fs::read_dir(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.contains("paint") && n.ends_with(".jsonl")
        })
        .filter(|e| {
            e.metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t >= started)
        })
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    if !created.is_empty() {
        return Err(format!(
            "{d}; paint log files were created: {}",
            created.len()
        ));
    }
    Ok(format!("{d}; no paint log file"))
}

/// E241：記録ありで E233 の操作 → 記録の中身
fn e241(exe: &Path, shots: Option<&Path>) -> R {
    let path = std::env::temp_dir().join(format!("ulide-e241-{}.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let ps = path.to_string_lossy().into_owned();
    let ed = launch(exe, shots, &[(proc::PAINT_LOG_ENV, &ps)])?;
    let r = find_n_back_n(&ed);
    ed.finish();
    r?;
    let text = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);
    let text = text.map_err(|e| format!("paint log not written: {e}"))?;
    let sample = String::from_utf8_lossy(&fixtures::s3_bytes(2000)).into_owned();
    let first_line = sample.lines().next().unwrap_or("").to_string();
    let n = check_paint_log(&text, &["find_1mb", "line_", "日本語", &first_line])?;
    Ok(format!(
        "{n} records, all numeric, last line {{\"dropped\":0}}, no file name or text"
    ))
}

/// IDE を起動して E233〜E242 を実行する
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    {
        let mut ed = launch(exe, shots, &[])?;
        steps.push(ed.step("E233", e233));
        ed.finish();
    }
    {
        let mut ed = launch(exe, shots, &[])?;
        steps.push(ed.step("E234", e234));
        steps.push(ed.step("E235", e235));
        ed.finish();
    }
    for (id, f) in [
        ("E236", e236 as fn(&mut Ed) -> R),
        ("E237", e237),
        ("E238", e238),
        ("E239", e239),
    ] {
        let mut ed = launch(exe, shots, &[])?;
        steps.push(ed.step(id, f));
        ed.finish();
    }
    steps.push(step("E240", e240(exe, shots)));
    steps.push(step("E241", e241(exe, shots)));
    {
        let mut ed = launch(exe, shots, &[])?;
        steps.push(ed.step("E242", e242));
        ed.finish();
    }
    Ok(steps)
}

fn step(id: &'static str, r: R) -> Step {
    Step {
        id,
        pass: r.is_ok(),
        detail: match r {
            Ok(d) | Err(d) => d,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(px: Vec<u32>) -> Shot {
        Shot::from_pixels((0, 0), 3, 2, px)
    }

    #[test]
    fn same_image_matches_and_one_pixel_differs() {
        let a = shot(vec![1, 2, 3, 4, 5, 6]);
        let b = shot(vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(diff_bbox(&a, &b), None);
        let c = shot(vec![1, 2, 3, 4, 9, 6]);
        assert_eq!(diff_bbox(&a, &c), Some((1, (1, 1, 2, 2))));
        // 上位 8 bit（未使用）だけの違いは同じ
        let d = shot(vec![1 | 0xFF00_0000, 2, 3, 4, 5, 6]);
        assert_eq!(diff_bbox(&a, &d), None);
        let e = Shot::from_pixels((0, 0), 2, 3, vec![0; 6]);
        assert!(diff_bbox(&a, &e).is_some());
    }

    #[test]
    fn paint_log_checker() {
        let ok = "{\"t0\":1,\"t1\":2,\"calib_us\":21.40}\n{\"t0\":3,\"t1\":4,\"calib_us\":1.00}\n{\"dropped\":0}\n";
        assert_eq!(check_paint_log(ok, &["find_1mb"]), Ok(2));
        assert!(check_paint_log("", &[]).is_err());
        assert!(check_paint_log("{\"dropped\":0}\n", &[]).is_err());
        assert!(check_paint_log("{\"t0\":1}\n{\"dropped\":2}\n", &[]).is_err());
        assert!(check_paint_log("{\"t0\":\"x\"}\n{\"dropped\":0}\n", &[]).is_err());
        assert!(check_paint_log("{\"t0\":1}\n{\"dropped\":0}\n", &["\"t0\""]).is_err());
        assert!(check_paint_log("not json\n{\"dropped\":0}\n", &[]).is_err());
    }

    #[test]
    fn yellow_counter() {
        let s = Shot::from_pixels((0, 0), 2, 1, vec![0xFFCC33, 0x1F1F1F]);
        assert_eq!(count_yellow(&s, 0, 0, 2, 1), 1);
    }
}
