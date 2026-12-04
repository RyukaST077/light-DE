//! `ulide-perf settingsperf [--exe <path>] [--baseline <path>] [--only sp1,sp2,...]`：SP1〜SP6
//! （specs/014-settings-theme-font/contracts/perf-cli.md §3）。
//!
//! すべての起動は使い捨てのデータ領域（`LOCALAPPDATA`）を使い、起動の前に `recovery\` を消す。
//! 設定の値の文字列は出さない（SC-010）。前のビルドは `baseline/unit13/release/ulide.exe`（`--baseline` で替えられる）。
//!
//! - SP1：全項目のファイルで 20 回起動し、probe の `settings.load_us` の中央値（≤ 3 ms）。
//! - SP2：起動（`proc::launch` の READY）を「現在・ファイルなし」「現在・全項目」「前のビルド」で順番を回して 20 回ずつ。
//!   中央値の差（現在 − 前）≤ +3 ms、各中央値 ≤ 100 ms。
//! - SP3：10 秒待ってから 60 秒のアイドル（PWS の最大・CPU）を現在と前のビルドで交互に 2 回ずつ。PWS の差 ≤ +0.2 MB、CPU ≤ 0.1%。
//!   タイマーの発火数は idle の測定項目に無いので出さない（アイドルの CPU・PWS で代える）。
//! - SP4：設定画面を 1 回開閉（OS のコントロールの初期化。記録だけ）→ さらに 20 回 → 10 秒待つ。1 回目の後からの PWS の差 ≤ 0.5 MB、
//!   スレッド数が開く前と同じ。
//! - SP5：［OK］の `BM_CLICK` を投げた時刻 → エディタの左上の領域の画素が変わった（新しい配色・文字サイズが画面に出た）最初の取り込み。
//!   probe には描き終わりの印（QPC）が無いので、画面の取り込み（GDI）を連続で行う。取り込み 1 回分（数 ms）の上乗せを含む。
//!   設定画面は取り込む領域から外れるよう右下へ動かす。p95 ≤ 100 ms、`full_invalidations` が 1 回ごとに +1。
//! - SP6：メニューの T を送った時刻 → 設定画面のウィンドウが見える、を 10 回。中央値 ≤ 300 ms。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

use crate::capture;
use crate::dialog;
use crate::e2e_ops::thread_counts;
use crate::e2e_settings::SAMPLE_TOML;
use crate::fixtures::DataArea;
use crate::input::{self, Mods};
use crate::layout;
use crate::probe::{Full, ProbeWindow};
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_num, json_str, median, percentile};
use crate::settings_guard::{APP_DIR, SettingsFile};

const MB: f64 = 1024.0 * 1024.0;
const RUNS: usize = 20;
/// 既定の前のビルド
const BASELINE: &str = "baseline/unit13/release/ulide.exe";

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
                    .find(|s| !["sp1", "sp2", "sp3", "sp4", "sp5", "sp6"].contains(&s.as_str()))
                {
                    return Err(format!("--only: sp1..sp6 expected: {bad}"));
                }
            }
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown argument for 'settingsperf': {other}")),
        }
    }
    Ok(Some(a))
}

// ---------------------------------------------------------------------------------------------
// 純粋な判定

/// 差（`a - b`）。どちらかが無ければ NaN
pub fn diff(a: Option<f64>, b: Option<f64>) -> f64 {
    match (a, b) {
        (Some(a), Some(b)) => a - b,
        _ => f64::NAN,
    }
}

/// 値が `limit` 以下か（NaN は不合格）
pub fn within(v: f64, limit: f64) -> bool {
    v.is_finite() && v <= limit
}

/// 領域内の画素が変わったとみなす個数（キャレットの点滅は数十画素）
pub const CHANGED_PIXELS: usize = 300;

// ---------------------------------------------------------------------------------------------
// 道具

/// 結果の 1 項目
struct Sp {
    id: &'static str,
    pass: bool,
    json: String,
    text: String,
}

type Res = Result<Sp, String>;

fn num_list(v: &[f64]) -> String {
    format!(
        "[{}]",
        v.iter().map(|x| json_num(*x)).collect::<Vec<_>>().join(",")
    )
}

fn med(v: &[f64]) -> Option<f64> {
    median(v)
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / MB
}

/// 使い捨てのデータ領域と、その中の設定ファイル
struct Area {
    area: DataArea,
    file: SettingsFile,
}

impl Area {
    fn new() -> Result<Area, String> {
        let area = DataArea::new()?;
        let file = SettingsFile::in_dir(&area.path().join(APP_DIR));
        Ok(Area { area, file })
    }

    /// 起動の前の用意：`recovery\` を消し、設定ファイルを `toml`（None＝なし）にする
    fn prepare(&self, toml: Option<&str>) -> Result<(), String> {
        let _ = std::fs::remove_dir_all(self.area.path().join(APP_DIR).join("recovery"));
        match toml {
            Some(t) => self.file.write(t.as_bytes()),
            None => self.file.remove(),
        }
    }

    fn launch(&self, exe: &Path) -> Result<Ide, String> {
        proc::launch_with_env(exe, &[self.area.env()])
    }
}

fn full(win: &ProbeWindow, ide: &Ide) -> Result<Full, String> {
    win.probe_full_diag(ide.hwnd, 0)
}

/// 起動して、probe が答えるのを確かめる
fn launch_probe(a: &Area, exe: &Path) -> Result<(Ide, ProbeWindow), String> {
    let ide = a.launch(exe)?;
    if ide.hwnd.0.is_null() {
        return Err("main window not found".into());
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    let _ = input::ensure_foreground(ide.hwnd);
    Ok((ide, win))
}

// ---------------------------------------------------------------------------------------------
// SP1〜SP6

fn sp1(a: &Area, exe: &Path) -> Res {
    let mut v = Vec::new();
    for i in 0..RUNS {
        a.prepare(Some(SAMPLE_TOML))?;
        let (mut ide, win) = launch_probe(a, exe)?;
        let f = full(&win, &ide)?;
        let s = f.settings.ok_or("the probe has no settings")?;
        eprintln!(
            "sp1 {:>2}/{RUNS}: load {} us, notice {:?}",
            i + 1,
            s.load_us,
            s.notice
        );
        if !s.notice.is_empty() {
            return Err(format!(
                "the full file raised notice {:?} (not a clean load)",
                s.notice
            ));
        }
        v.push(s.load_us as f64);
        ide.close();
        sleep(Duration::from_millis(300));
    }
    let m = med(&v).ok_or("no samples")?;
    let max = percentile(&v, 100).unwrap_or(f64::NAN);
    let pass = m > 0.0 && m <= 3000.0;
    Ok(Sp {
        id: "SP1",
        pass,
        json: format!(
            "\"median_us\":{},\"max_us\":{},\"limit_us\":3000,\"runs\":{RUNS}",
            json_num(m),
            json_num(max)
        ),
        text: format!("settings::load median {m:.0} us, max {max:.0} us (<= 3000)"),
    })
}

fn sp2(a: &Area, exe: &Path, base: &Path) -> Res {
    // 0＝現在・ファイルなし、1＝現在・全項目、2＝前のビルド（順番を回す）
    let (mut none, mut fullv, mut prev) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..RUNS {
        for k in 0..3 {
            let arm = (i + k) % 3;
            let (path, toml) = match arm {
                0 => (exe, None),
                1 => (exe, Some(SAMPLE_TOML)),
                _ => (base, None),
            };
            a.prepare(toml)?;
            let mut ide = a.launch(path)?;
            let ms = ide.ready_ms;
            sleep(Duration::from_millis(300));
            ide.close();
            match arm {
                0 => none.push(ms),
                1 => fullv.push(ms),
                _ => prev.push(ms),
            }
            sleep(Duration::from_millis(500));
        }
        eprintln!(
            "sp2 {:>2}/{RUNS}: none {:.1}, full {:.1}, baseline {:.1} ms",
            i + 1,
            none[none.len() - 1],
            fullv[fullv.len() - 1],
            prev[prev.len() - 1]
        );
    }
    let (mn, mf, mp) = (med(&none), med(&fullv), med(&prev));
    let (dn, df) = (diff(mn, mp), diff(mf, mp));
    let pass = within(dn, 3.0)
        && within(df, 3.0)
        && mn.is_some_and(|x| x <= 100.0)
        && mf.is_some_and(|x| x <= 100.0);
    let f = |x: Option<f64>| x.map_or("null".to_string(), json_num);
    Ok(Sp {
        id: "SP2",
        pass,
        json: format!(
            "\"median_ms_no_file\":{},\"median_ms_full\":{},\"median_ms_baseline\":{},\"diff_no_file_ms\":{},\"diff_full_ms\":{},\"runs\":{RUNS}",
            f(mn),
            f(mf),
            f(mp),
            json_num(dn),
            json_num(df)
        ),
        text: format!(
            "startup median: no file {:.1}, full {:.1}, baseline {:.1} ms; diff {dn:+.1} / {df:+.1} ms (<= +3, <= 100)",
            mn.unwrap_or(f64::NAN),
            mf.unwrap_or(f64::NAN),
            mp.unwrap_or(f64::NAN)
        ),
    })
}

/// 10 秒待ち → 60 秒のアイドル。（PWS の最大 MB, CPU の全論理 CPU 比 %）
fn idle_once(a: &Area, exe: &Path) -> Result<(f64, f64), String> {
    a.prepare(None)?;
    let mut ide = a.launch(exe)?;
    sleep(Duration::from_secs(10));
    let (mut pws_max, mut first, mut last) = (0u64, None, None);
    for i in 0..60 {
        if i > 0 {
            sleep(Duration::from_secs(1));
        }
        let (Some((pws, _)), Some(cpu)) = (ide.memory(), ide.cpu_100ns()) else {
            return Err("the IDE exited during sampling".into());
        };
        pws_max = pws_max.max(pws);
        let p = (cpu, proc::qpc());
        first.get_or_insert(p);
        last = Some(p);
    }
    ide.close();
    let ((c0, q0), (c1, q1)) = (first.ok_or("no sample")?, last.ok_or("no sample")?);
    let wall = proc::qpc_ms(q0, q1);
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    Ok((
        mb(pws_max),
        (c1 - c0) as f64 / 10_000.0 / wall * 100.0 / cpus,
    ))
}

fn sp3(a: &Area, exe: &Path, base: &Path) -> Res {
    let (mut cur, mut prev) = (Vec::new(), Vec::new());
    for i in 0..2 {
        // 順番を入れ替えて交互に
        let order = if i == 0 { [true, false] } else { [false, true] };
        for is_cur in order {
            let r = idle_once(a, if is_cur { exe } else { base })?;
            eprintln!(
                "sp3 {}: PWS max {:.2} MB, CPU {:.4}%",
                if is_cur { "current" } else { "baseline" },
                r.0,
                r.1
            );
            if is_cur { &mut cur } else { &mut prev }.push(r);
        }
    }
    let avg = |v: &[(f64, f64)], f: fn(&(f64, f64)) -> f64| {
        v.iter().map(f).sum::<f64>() / v.len().max(1) as f64
    };
    let (pc, pp) = (avg(&cur, |x| x.0), avg(&prev, |x| x.0));
    let (cc, cp) = (avg(&cur, |x| x.1), avg(&prev, |x| x.1));
    let dp = pc - pp;
    let pass = within(dp, 0.2) && within(cc, 0.1);
    Ok(Sp {
        id: "SP3",
        pass,
        json: format!(
            "\"pws_max_mb\":{},\"pws_max_mb_baseline\":{},\"pws_diff_mb\":{},\"cpu_pct\":{},\"cpu_pct_baseline\":{},\"timer_fires\":null",
            json_num(pc),
            json_num(pp),
            json_num(dp),
            json_num(cc),
            json_num(cp)
        ),
        text: format!(
            "idle 60 s (mean of 2): PWS max {pc:.2} vs {pp:.2} MB (diff {dp:+.2}, <= +0.2), CPU {cc:.4}% vs {cp:.4}% (<= 0.1); timer fires not reported by idle"
        ),
    })
}

/// 設定画面を Alt, F, T で開く。（画面, T を送ってから見えるまでの ms）
fn open_settings(ide: &Ide, win: &ProbeWindow) -> Result<(HWND, f64), String> {
    let _ = win;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE to the foreground".into());
    }
    input::chord(Mods::ALT, VK_F);
    let end = Instant::now() + Duration::from_secs(2);
    while !ide
        .windows()
        .iter()
        .any(|w| w.class == "#32768" && w.visible)
    {
        if Instant::now() >= end {
            return Err("the File menu did not open".into());
        }
        sleep(Duration::from_millis(10));
    }
    let t0 = Instant::now();
    input::tap_now(VK_T);
    let dlg = dialog::wait_settings_dialog(ide, Duration::from_secs(3))
        .ok_or("the settings dialog did not appear within 3 s")?;
    Ok((dlg, t0.elapsed().as_secs_f64() * 1000.0))
}

fn close_dialog(dlg: HWND) -> Result<(), String> {
    if !dialog::click(dlg, dialog::ID_CANCEL) {
        return Err("Cancel could not be clicked".into());
    }
    if dialog::wait_dialog_gone(dlg, Duration::from_secs(5)) {
        Ok(())
    } else {
        Err("the settings dialog did not close".into())
    }
}

fn sp4(a: &Area, exe: &Path) -> Res {
    a.prepare(None)?;
    let (mut ide, win) = launch_probe(a, exe)?;
    sleep(Duration::from_secs(3));
    let (pws0, th0) = (
        ide.memory().map_or(0, |m| m.0),
        thread_counts(ide.pid).map_or(0, |t| t.total),
    );
    // 1 回目：OS のコントロール（comctl32 v6）・テーマの初期化はプロセスに残る一度きりの費用なので、
    // 判定の起点はこの後（SC-005 の判定方法：利用者の判断 2026-12-03。単位 #8 TP5 と同じ扱い）
    let (dlg, _) = open_settings(&ide, &win)?;
    sleep(Duration::from_millis(100));
    close_dialog(dlg)?;
    sleep(Duration::from_secs(3));
    let pws_first = ide.memory().map_or(0, |m| m.0);
    for _ in 0..20 {
        let (dlg, _) = open_settings(&ide, &win)?;
        sleep(Duration::from_millis(100));
        close_dialog(dlg)?;
        sleep(Duration::from_millis(100));
    }
    sleep(Duration::from_secs(10));
    let (pws1, th1) = (
        ide.memory().map_or(0, |m| m.0),
        thread_counts(ide.pid).map_or(0, |t| t.total),
    );
    ide.close();
    let first = mb(pws_first) - mb(pws0);
    let d = mb(pws1) - mb(pws_first);
    let pass = within(d, 0.5) && th0 == th1 && th0 > 0;
    Ok(Sp {
        id: "SP4",
        pass,
        json: format!(
            "\"pws_before_mb\":{},\"pws_after_first_cycle_mb\":{},\"first_open_mb\":{},\"pws_after_mb\":{},\"pws_diff_mb\":{},\"threads_before\":{th0},\"threads_after\":{th1},\"cycles\":20",
            json_num(mb(pws0)),
            json_num(mb(pws_first)),
            json_num(first),
            json_num(mb(pws1)),
            json_num(d)
        ),
        text: format!(
            "first open/cancel: PWS {:.2} -> {:.2} MB ({first:+.2}, one-time, recorded only); next 20 open/cancel: -> {:.2} MB (diff {d:+.2}, <= +0.5), threads {th0} -> {th1}",
            mb(pws0),
            mb(pws_first),
            mb(pws1)
        ),
    })
}

/// 設定画面を IDE のクライアントの右下へ動かす（編集領域の左上を覆わないように）
fn move_dialog_away(dlg: HWND, ide: HWND) {
    let (mut d, mut m) = (RECT::default(), RECT::default());
    // SAFETY: 他のプロセスのウィンドウの位置を読むだけ
    unsafe {
        if GetWindowRect(dlg, &mut d).is_err() || GetWindowRect(ide, &mut m).is_err() {
            return;
        }
        let (w, h) = (d.right - d.left, d.bottom - d.top);
        let _ = SetWindowPos(
            dlg,
            None,
            (m.right - w).max(m.left),
            (m.bottom - h).max(m.top),
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER,
        );
    }
}

/// エディタの左上の領域（文字・行番号が出る）の取り込み
fn region(ide: &Ide) -> Result<capture::Shot, String> {
    let (ox, oy, w, h, sc) = crate::e2e::client_info(ide.hwnd).ok_or("client area")?;
    let sc = f64::from(sc);
    let lay = layout::layout(
        (f64::from(w) / sc) as f32,
        (f64::from(h) / sc) as f32,
        &layout::Panels::default(),
    );
    let (x, y) = (
        ox + (f64::from(lay.editor.x + 4.0) * sc) as i32,
        oy + (f64::from(lay.editor.y + 4.0) * sc) as i32,
    );
    capture::capture(x, y, (260.0 * sc) as i32, (160.0 * sc) as i32).ok_or("capture failed".into())
}

/// 設定を `edit`（設定画面を操作する）で変えて［OK］を投げ、領域が変わるまでの ms と `full_invalidations` の増分
fn apply_timed(
    ide: &Ide,
    win: &ProbeWindow,
    edit: impl Fn(HWND) -> Result<(), String>,
) -> Result<(f64, u64), String> {
    let (dlg, _) = open_settings(ide, win)?;
    move_dialog_away(dlg, ide.hwnd);
    edit(dlg)?;
    sleep(Duration::from_millis(500));
    let before = region(ide)?;
    let inv0 = full(win, ide)?
        .settings
        .ok_or("no settings")?
        .full_invalidations;
    let t0 = Instant::now();
    if !dialog::click(dlg, dialog::ID_OK) {
        return Err("OK could not be clicked".into());
    }
    let ms = loop {
        let now = region(ide)?;
        if now.diff_count(&before) >= CHANGED_PIXELS {
            break t0.elapsed().as_secs_f64() * 1000.0;
        }
        if t0.elapsed() > Duration::from_secs(5) {
            return Err("the editor region did not change within 5 s".into());
        }
    };
    ensure_closed(dlg)?;
    sleep(Duration::from_millis(300));
    let inv1 = full(win, ide)?
        .settings
        .ok_or("no settings")?
        .full_invalidations;
    Ok((ms, inv1.saturating_sub(inv0)))
}

fn ensure_closed(dlg: HWND) -> Result<(), String> {
    if dialog::wait_dialog_gone(dlg, Duration::from_secs(5)) {
        Ok(())
    } else {
        Err("the settings dialog stayed open after OK".into())
    }
}

fn sp5(a: &Area, exe: &Path) -> Res {
    a.prepare(None)?;
    let (mut ide, win) = launch_probe(a, exe)?;
    sleep(Duration::from_secs(1));
    let (mut theme, mut size) = (Vec::new(), Vec::new());
    let (mut inv_ok, mut n) = (true, 0);
    // OS がダークだと「ダーク」が変化にならないので、先に明示的にライトにしてから交互に切り替える（測らない）
    let _ = apply_timed(&ide, &win, |dlg| {
        if dialog::set_combo(dlg, dialog::ID_THEME, "ライト") {
            Ok(())
        } else {
            Err("theme item missing".into())
        }
    });
    let names = ["ダーク", "ライト"];
    for i in 0..10 {
        let name = names[i % 2];
        let (ms, inv) = apply_timed(&ide, &win, |dlg| {
            if dialog::set_combo(dlg, dialog::ID_THEME, name) {
                Ok(())
            } else {
                Err("theme item missing".into())
            }
        })?;
        eprintln!("sp5 theme {name}: {ms:.1} ms, full_invalidations +{inv}");
        theme.push(ms);
        inv_ok &= inv == 1;
        n += 1;
    }
    for i in 0..10 {
        let pt = if i % 2 == 0 { "14" } else { "11" };
        let (ms, inv) = apply_timed(&ide, &win, |dlg| {
            if dialog::set_edit(dlg, dialog::ID_EDITOR_SIZE, pt) {
                Ok(())
            } else {
                Err("size field missing".into())
            }
        })?;
        eprintln!("sp5 size {pt}: {ms:.1} ms, full_invalidations +{inv}");
        size.push(ms);
        inv_ok &= inv == 1;
        n += 1;
    }
    ide.close();
    let all: Vec<f64> = theme.iter().chain(&size).copied().collect();
    let p95 = percentile(&all, 95).unwrap_or(f64::NAN);
    let pass = within(p95, 100.0) && inv_ok && n == 20;
    Ok(Sp {
        id: "SP5",
        pass,
        json: format!(
            "\"theme_ms\":{},\"size_ms\":{},\"p95_ms\":{},\"limit_ms\":100,\"invalidations_one_each\":{},\"signal\":\"first screen capture whose editor-top-left region changed\"",
            num_list(&theme),
            num_list(&size),
            json_num(p95),
            json_bool(inv_ok)
        ),
        text: format!(
            "OK -> region changed: p95 {p95:.1} ms (<= 100) over 20 applies (theme median {:.1}, size median {:.1}), full_invalidations +1 each: {inv_ok}",
            med(&theme).unwrap_or(f64::NAN),
            med(&size).unwrap_or(f64::NAN)
        ),
    })
}

fn sp6(a: &Area, exe: &Path) -> Res {
    a.prepare(None)?;
    let (mut ide, win) = launch_probe(a, exe)?;
    sleep(Duration::from_secs(1));
    let mut v = Vec::new();
    for i in 0..10 {
        let (dlg, ms) = open_settings(&ide, &win)?;
        eprintln!("sp6 {:>2}/10: {ms:.1} ms", i + 1);
        v.push(ms);
        close_dialog(dlg)?;
        sleep(Duration::from_millis(300));
    }
    ide.close();
    let m = med(&v).ok_or("no samples")?;
    Ok(Sp {
        id: "SP6",
        pass: m <= 300.0,
        json: format!(
            "\"median_ms\":{},\"samples_ms\":{},\"limit_ms\":300",
            json_num(m),
            num_list(&v)
        ),
        text: format!("menu T -> dialog visible: median {m:.1} ms (<= 300)"),
    })
}

// ---------------------------------------------------------------------------------------------

/// 前のビルドの場所：指定、無ければ作業フォルダ、`exe` の祖先（`target\release\ulide.exe` ならワークスペースの根）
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
    let area = match Area::new() {
        Ok(x) => x,
        Err(e) => return cannot(&e),
    };
    let need_base = |id: &str| -> Result<&Path, String> {
        base.as_deref()
            .ok_or_else(|| format!("{id} needs the previous build ({BASELINE}); use --baseline"))
    };
    let mut out: Vec<Sp> = Vec::new();
    let steps: [(&str, &str); 6] = [
        ("sp1", "SP1"),
        ("sp2", "SP2"),
        ("sp3", "SP3"),
        ("sp4", "SP4"),
        ("sp5", "SP5"),
        ("sp6", "SP6"),
    ];
    for (key, id) in steps {
        if !want(key) {
            continue;
        }
        eprintln!("settingsperf: {id} ...");
        let r = match key {
            "sp1" => sp1(&area, exe),
            "sp2" => need_base(id).and_then(|b| sp2(&area, exe, b)),
            "sp3" => need_base(id).and_then(|b| sp3(&area, exe, b)),
            "sp4" => sp4(&area, exe),
            "sp5" => sp5(&area, exe),
            _ => sp6(&area, exe),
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
                out.push(Sp {
                    id: steps.iter().find(|s| s.0 == key).map_or("SP?", |s| s.1),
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
        "{{\"kind\":\"settingsperf\",\"results\":[{}],\"pass\":{}}}",
        items.join(","),
        json_bool(all)
    );
    if all { 0 } else { 1 }
}

fn cannot(why: &str) -> i32 {
    println!("{{\"kind\":\"settingsperf\",\"error\":{}}}", json_str(why));
    eprintln!("settingsperf: could not measure: {why}");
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
        let x = parse_args(&a(&["--exe", "u.exe", "--only", "SP1,sp6"]))
            .unwrap()
            .unwrap();
        assert_eq!(x.exe, Some("u.exe".into()));
        assert_eq!(x.only, vec!["sp1", "sp6"]);
        assert!(parse_args(&a(&["--only", "sp9"])).is_err());
        assert!(parse_args(&a(&["--x"])).is_err());
        assert_eq!(parse_args(&a(&["-h"])).unwrap(), None);
    }

    #[test]
    fn judgments() {
        assert_eq!(diff(Some(5.0), Some(3.0)), 2.0);
        assert!(diff(None, Some(1.0)).is_nan());
        assert!(within(3.0, 3.0));
        assert!(!within(f64::NAN, 3.0));
        assert!(!within(3.1, 3.0));
    }
}
