//! `ulide-perf termperf [--warm none|other] [--only tm1,tm2,...]`：ターミナルの測定 TM1〜TM8・TM10
//! （specs/013-integrated-terminal/contracts/perf-cli.md §3）。TM9 は既存の `startup`・`idle` を
//! 単位 #16 のビルド（`target/unit12-baseline`）と交互に実行して記録する（この命令には含めない）。
//!
//! - TM1 エコー：`termchild echo-ready` の後に 1 文字ずつ 100 回（間隔 150 ms）。A＝送信 → エコーを描いた画面（probe の
//!   `last_paint_qpc ≥ last_output_qpc` かつカーソルが進んだ）を道具の時計で、B＝出力の受信 → 描画を IDE の時計で。
//!   A は SendInput と probe の往復を含む上限の値。
//! - TM2 H2：ターミナルで `for /L` の 100,000 行の間にエディタへ 100 文字（30 ms 間隔）。入力ログの p95 と「応答なし」。
//! - TM3 大量：`termchild flood 10000000`・10 MB の `type`・10,000 項目の `dir /s`。「応答なし」と描き直しの回数。
//! - TM4・TM5：起動 → 10 秒 → 60 秒の PWS の最大、ターミナルを開いて同じ。続く 60 秒のアイドル（CPU・描き直し・タイマー）。
//! - TM6：色付きの 10,000 行（1 行ごと・1 文字ごと）の後の PWS の増加、閉じた 10 秒後の PWS。
//! - TM7：開く → プロンプト → `TerminateProcess` → exited → エディタに 1 文字、を 100 回（対照：エディタに 1 文字だけを 100 回）。
//! - TM8：閉じる（`ping` 中）・IDE の終了（`ignore-close` 中）・IDE の強制終了（`ping` 中）の 4 秒後の子孫。
//! - TM10：文字入力の遅延 p95 を「ターミナルなし」「プロンプトで待機中」と前のビルドで交互に 2 回ずつ（`--warm` なしの A/B）。
//!
//! ターミナルの入出力の文字列は出さない（SC-015）。測定中はマウス・キーボードに触らないこと。

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    IsHungAppWindow, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL,
};

use crate::capture::LIGHT;
use crate::e2e_ctx::{Ed, WAIT_MS, h};
use crate::e2e_term::{self, THEME_ENV, Term, count_named, kill_pid, wait_gone};
use crate::input::{self, Button, Mods};
use crate::latency::parse_input_log;
use crate::paintprof::{Warm, Warmer};
use crate::probe::TermInfo;
use crate::proc;
use crate::report::{json_bool, json_num, median, percentile};
use crate::termchild;
use crate::watchperf::cpu_pct;

#[derive(Debug, PartialEq)]
pub struct Args {
    pub warm: Warm,
    /// 実行する項目（空ならすべて）
    pub only: Vec<String>,
    /// `--exe`（単位 #15 で追加。省略すると既定の IDE）
    pub exe: Option<std::path::PathBuf>,
}

pub fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut a = Args {
        warm: Warm::Other,
        only: Vec::new(),
        exe: None,
    };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--warm" => a.warm = Warm::parse(it.next().ok_or("--warm needs a value")?)?,
            "--only" => {
                a.only = it
                    .next()
                    .ok_or("--only needs a value")?
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect();
            }
            "--exe" => a.exe = Some(it.next().ok_or("--exe needs a value")?.into()),
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown argument for 'termperf': {other}")),
        }
    }
    Ok(Some(a))
}

// ---------------------------------------------------------------------------------------------
// 道具

const MB: f64 = 1024.0 * 1024.0;

pub(crate) fn pid_pws(pid: u32) -> Option<u64> {
    // SAFETY: 問い合わせだけのハンドル。閉じる
    unsafe {
        let hp = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut c = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
            ..Default::default()
        };
        let r = GetProcessMemoryInfo(
            hp,
            &mut c as *mut PROCESS_MEMORY_COUNTERS_EX2 as *mut PROCESS_MEMORY_COUNTERS,
            c.cb,
        );
        let _ = CloseHandle(hp);
        r.ok()?;
        Some(c.PrivateWorkingSetSize as u64)
    }
}

/// `root` の子孫すべての PWS（プライベート）の合計（バイト）。`run` の total_mem_mb 用
pub(crate) fn descendants_pws(root: u32) -> u64 {
    e2e_term::descendants(root)
        .iter()
        .filter_map(|(pid, _)| pid_pws(*pid))
        .sum()
}

fn pws_mb(tm: &Term) -> f64 {
    tm.ed.ide.memory().map_or(f64::NAN, |m| m.0 as f64 / MB)
}

/// `ms` の間 100 ms ごとに PWS を測り、最大（MB）
fn pws_max(tm: &Term, ms: u64) -> f64 {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut max: f64 = 0.0;
    while Instant::now() < end {
        max = max.max(pws_mb(tm));
        sleep(Duration::from_millis(100));
    }
    max
}

/// 「応答なし」の見張り：100 ms ごとに `IsHungAppWindow` と `SendMessageTimeout(WM_NULL, 1 秒)`
struct HangWatch {
    stop: Arc<AtomicBool>,
    hangs: Arc<AtomicU32>,
    th: Option<thread::JoinHandle<()>>,
}

impl HangWatch {
    fn start(hwnd: HWND) -> HangWatch {
        let stop = Arc::new(AtomicBool::new(false));
        let hangs = Arc::new(AtomicU32::new(0));
        let raw = hwnd.0 as isize;
        let (s, hg) = (stop.clone(), hangs.clone());
        let th = thread::spawn(move || {
            let hwnd = HWND(raw as *mut _);
            while !s.load(Ordering::Relaxed) {
                let mut res = 0usize;
                // SAFETY: IDE のウィンドウへ値だけのメッセージ
                let ok = unsafe {
                    SendMessageTimeoutW(
                        hwnd,
                        WM_NULL,
                        WPARAM(0),
                        LPARAM(0),
                        SMTO_ABORTIFHUNG,
                        1000,
                        Some(&mut res),
                    )
                };
                // SAFETY: 同上
                let hung = unsafe { IsHungAppWindow(hwnd) }.as_bool();
                if ok.0 == 0 || hung {
                    hg.fetch_add(1, Ordering::Relaxed);
                }
                sleep(Duration::from_millis(100));
            }
        });
        HangWatch {
            stop,
            hangs,
            th: Some(th),
        }
    }

    fn finish(mut self) -> u32 {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.th.take() {
            let _ = t.join();
        }
        self.hangs.load(Ordering::Relaxed)
    }
}

/// 測定用の IDE（ライト、`PROMPT=$P$G`、エディタに入力が届く状態）。`log` があれば入力ログを書かせる
fn launch<'a>(exe: &Path, tc: &Path, home: &str, log: Option<&str>) -> Result<Term<'a>, String> {
    let mut env = vec![(THEME_ENV, "light"), ("PROMPT", "$P$G")];
    if let Some(l) = log {
        env.push((proc::INPUT_LOG_ENV, l));
    }
    let mut ed = Ed::launch_env(exe, None, &env)?;
    ed.theme = &LIGHT;
    Ok(Term {
        ed,
        tc: tc.to_path_buf(),
        home: home.to_owned(),
    })
}

fn close(tm: Term) {
    tm.ed.finish();
}

fn open_term(tm: &Term) -> Result<TermInfo, String> {
    tm.toggle()?;
    tm.wait_prompt(&tm.home, 10_000)
}

fn ms(v: Option<f64>) -> String {
    v.map_or("null".into(), json_num)
}

// ---------------------------------------------------------------------------------------------
// TM1

struct Echo {
    ide_side: Vec<f64>,
    tool_side: Vec<f64>,
}

fn tm1(exe: &Path, tc: &Path, home: &str, warm: Warm) -> Result<Echo, String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        open_term(&tm)?;
        tm.run(&tm.tc_cmd("echo-ready"))?;
        tm.wait_t("READY", WAIT_MS, |t| t.row_hash.contains(&h("READY")))?;
        let mut warmer = Warmer::new(warm)?;
        warmer.before(tm.ed.ide.process_handle());
        let mut e = Echo {
            ide_side: Vec::new(),
            tool_side: Vec::new(),
        };
        for i in 0..100 {
            let pre = tm.t()?;
            tm.ed.fg()?;
            let t0 = Instant::now();
            input::type_text(if i % 2 == 0 { "a" } else { "b" });
            let end = t0 + Duration::from_secs(2);
            loop {
                let t = tm.t()?;
                if t.cursor.1 > pre.cursor.1
                    && t.last_output_qpc > pre.last_output_qpc
                    && t.last_paint_qpc >= t.last_output_qpc
                {
                    e.tool_side.push(t0.elapsed().as_secs_f64() * 1000.0);
                    e.ide_side
                        .push((t.last_paint_qpc - t.last_output_qpc) as f64 / 1000.0);
                    break;
                }
                if Instant::now() >= end {
                    break;
                }
                sleep(Duration::from_millis(1));
            }
            sleep(Duration::from_millis(150));
        }
        warmer.after(tm.ed.ide.process_handle());
        input::tap(VK_RETURN);
        Ok(e)
    })();
    close(tm);
    r
}

// ---------------------------------------------------------------------------------------------
// TM2

fn tm2(exe: &Path, tc: &Path, home: &str) -> Result<(Vec<f64>, u32), String> {
    let log = std::env::temp_dir().join(format!("ulide-termperf-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let log_s = log.to_string_lossy().into_owned();
    let tm = launch(exe, tc, home, Some(&log_s))?;
    let r = (|| -> Result<(Vec<(i64, i64)>, u32), String> {
        open_term(&tm)?;
        let mut hangs = 0;
        let mut windows = Vec::new();
        for _ in 0..3 {
            tm.click_body(0, 0)?;
            tm.run("for /L %i in (1,1,100000) do @echo %i")?;
            sleep(Duration::from_millis(300));
            let watch = HangWatch::start(tm.ed.ide.hwnd);
            tm.ed.click_text(0, 4.0, Button::Left)?;
            let from = proc::qpc();
            for _ in 0..100 {
                input::type_text("x");
                sleep(Duration::from_millis(30));
            }
            let to = proc::qpc();
            windows.push((from, to));
            // 出力の終わり（プロンプト）を待つ
            let home = tm.home.clone();
            let _ = tm.wait_t("for /L ends", 120_000, move |t| {
                t.row_hash.contains(&h("100000")) && e2e_term::at_prompt(t, &home)
            });
            hangs += watch.finish();
        }
        Ok((windows, hangs))
    })();
    // 入力ログは終了時に書かれる
    tm.ed.finish();
    let (windows, hangs) = r?;
    let text = std::fs::read_to_string(&log).map_err(|e| format!("input log: {e}"))?;
    let _ = std::fs::remove_file(&log);
    let (freq, samples) = parse_input_log(&text).ok_or("input log: parse failed")?;
    let mut v = Vec::new();
    for (from, to) in windows {
        v.extend(crate::latency::select_samples(freq, &samples, from, to));
    }
    Ok((v, hangs))
}

// ---------------------------------------------------------------------------------------------
// TM3

struct Flood {
    hangs: u32,
    paints: u64,
    cap: u64,
    final_ok: bool,
    detail: String,
}

fn tm3(exe: &Path, tc: &Path, home: &str) -> Result<Flood, String> {
    // 準備：10 MB のテキストと 10,000 項目のフォルダ
    let dir = tc.parent().ok_or("no temp dir")?.to_path_buf();
    let big = dir.join("big10.txt");
    let mut text = String::with_capacity(10_000_000);
    let mut i = 0u64;
    while text.len() < 10_000_000 {
        text.push_str(&format!(
            "line {i:08} abcdefghijklmnopqrstuvwxyz0123456789\r\n"
        ));
        i += 1;
    }
    let last_line = format!("line {:08} abcdefghijklmnopqrstuvwxyz0123456789", i - 1);
    std::fs::write(&big, &text).map_err(|e| format!("big10.txt: {e}"))?;
    let tree = dir.join("tree");
    for d in 0..100 {
        let sub = tree.join(format!("d{d:03}"));
        std::fs::create_dir_all(&sub).map_err(|e| format!("tree: {e}"))?;
        for f in 0..99 {
            let p = sub.join(format!("f{f:03}.txt"));
            if !p.exists() {
                std::fs::write(&p, b"x").map_err(|e| format!("tree: {e}"))?;
            }
        }
    }
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        open_term(&tm)?;
        let mut out = Flood {
            hangs: 0,
            paints: 0,
            cap: 0,
            final_ok: true,
            detail: String::new(),
        };
        let cases: [(&str, String, String); 3] = [
            (
                "flood",
                tm.tc_cmd("flood 10000000"),
                termchild::flood_end_line(10_000_000).trim_end().to_string(),
            ),
            ("type", format!("type {}", big.display()), last_line.clone()),
            ("dir", format!("dir /s {}", tree.display()), String::new()),
        ];
        for (name, cmd, last) in cases {
            tm.run("cls")?;
            tm.wait_prompt(&tm.home, WAIT_MS)?;
            let before = tm.t()?;
            let watch = HangWatch::start(tm.ed.ide.hwnd);
            let t0 = Instant::now();
            tm.run(&cmd)?;
            let home = tm.home.clone();
            let last_h = h(&last);
            let done = tm.wait_t(&format!("{name} ends"), 180_000, move |t| {
                e2e_term::at_prompt(t, &home)
                    && t.last_output_qpc > before.last_output_qpc
                    && (last.is_empty() || t.row_hash.contains(&last_h))
            });
            let secs = t0.elapsed().as_secs_f64();
            out.hangs += watch.finish();
            let ok = done.is_ok();
            out.final_ok &= ok;
            if let Ok(t) = &done
                && name == "flood"
            {
                out.paints = t.paints.saturating_sub(before.paints);
                out.cap = (secs * 1000.0 / 16.0) as u64 + 2;
            }
            out.detail
                .push_str(&format!("{name} {secs:.1} s ok {ok}; "));
        }
        Ok(out)
    })();
    close(tm);
    let _ = std::fs::remove_file(&big);
    r
}

// ---------------------------------------------------------------------------------------------
// TM4・TM5

struct Mem {
    before_mb: f64,
    after_mb: f64,
    shell_mb: f64,
    idle_cpu: f64,
    idle_paints: u64,
    idle_timer_fires: u64,
}

fn tm45(exe: &Path, tc: &Path, home: &str) -> Result<Mem, String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        // ターミナルはメニュー［表示］から開く（input::toggle_terminal）。メニューを初めて出すときの
        // メモリ（ポップアップのウィンドウなど）がターミナルの増分に入らないよう、先に 1 回開いて閉じておく
        input::chord(Mods::ALT, windows::Win32::UI::Input::KeyboardAndMouse::VK_V);
        sleep(Duration::from_millis(300));
        input::tap(windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE);
        input::tap(windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE);
        sleep(Duration::from_secs(10));
        let before_mb = pws_max(&tm, 60_000);
        open_term(&tm)?;
        // フォーカスをエディタへ（カーソルの点滅などの影響を同じにする）
        tm.ed.click_text(0, 4.0, Button::Left)?;
        sleep(Duration::from_secs(10));
        let after_mb = pws_max(&tm, 60_000);
        let shell_mb = tm
            .descendants()
            .iter()
            .filter_map(|(pid, _)| pid_pws(*pid))
            .sum::<u64>() as f64
            / MB;
        // TM5：続く 60 秒
        let t0 = tm.t()?;
        let cpu0 = tm.ed.ide.cpu_100ns().ok_or("cpu")?;
        let w0 = Instant::now();
        sleep(Duration::from_secs(60));
        let cpu1 = tm.ed.ide.cpu_100ns().ok_or("cpu")?;
        let wall = w0.elapsed().as_secs_f64() * 1000.0;
        let t1 = tm.t()?;
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Ok(Mem {
            before_mb,
            after_mb,
            shell_mb,
            idle_cpu: cpu_pct(cpu1 - cpu0, wall, cpus),
            idle_paints: (t1.paints - t0.paints) + (t1.notifies - t0.notifies),
            idle_timer_fires: t1.frame_timer_fires - t0.frame_timer_fires,
        })
    })();
    close(tm);
    r
}

// ---------------------------------------------------------------------------------------------
// TM6

/// （色付き 1 行ごとの増加、閉じた後の差）MB。`per_char` なら 1 文字ごとの色
fn tm6(exe: &Path, tc: &Path, home: &str, per_char: bool) -> Result<(f64, f64), String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        // 閉じるのに使う［ターミナル］メニューを先に 1 回開いて閉じておく：メニューの初回の表示は
        // ターミナルと関係なく約 0.3 MB を残す（開く前の値に含めて、ターミナルの分だけを比べる。e2e-report §4）
        tm.ed.fg()?;
        input::chord(Mods::ALT, VK_T);
        if !tm.ed.wait_popup(true, 2000) {
            return Err("the Terminal menu did not open".into());
        }
        input::tap(VK_ESCAPE);
        input::tap(VK_ESCAPE);
        if !tm.ed.wait_popup(false, 2000) {
            return Err("the Terminal menu did not close".into());
        }
        sleep(Duration::from_secs(5));
        let closed0 = pws_mb(&tm);
        open_term(&tm)?;
        sleep(Duration::from_secs(10));
        let prompt_only = pws_mb(&tm);
        let mut line = Vec::new();
        termchild::flood_line(0, per_char, &mut line);
        let bytes = line.len() * 10_100;
        let flag = if per_char { " --per-char" } else { "" };
        tm.run(&tm.tc_cmd(&format!("flood {bytes}{flag}")))?;
        let end = h(termchild::flood_end_line(bytes).trim_end());
        let home = tm.home.clone();
        tm.wait_t("flood ends", 60_000, move |t| {
            t.row_hash.contains(&end) && e2e_term::at_prompt(t, &home)
        })?;
        let t = tm.t()?;
        if t.scrollback < 10_000 {
            return Err(format!("scrollback {} < 10000", t.scrollback));
        }
        sleep(Duration::from_secs(10));
        let full = pws_mb(&tm);
        // 閉じる（確認なし：シェルは何も実行していない）
        tm.menu(VK_C)?;
        tm.wait_t("closed", WAIT_MS, |t| !t.panel_visible)?;
        sleep(Duration::from_secs(10));
        let after_close = pws_mb(&tm);
        Ok((full - prompt_only, after_close - closed0))
    })();
    close(tm);
    r
}

// ---------------------------------------------------------------------------------------------
// TM7

/// TM7 の結果：異常終了・反映されなかった入力・PWS の増加（MB）・対照の増加（MB）
struct Kill100 {
    crashes: u32,
    missed: u32,
    growth: f64,
    control: f64,
}

/// `cycle` を 100 回（1 回目の後と 100 回目の後の PWS の差）。10 回ごとに PWS を出す
fn pws_growth_over_100(
    tm: &Term,
    what: &str,
    mut cycle: impl FnMut(&Term) -> Result<(), String>,
) -> Result<(f64, u32), String> {
    let mut first = None;
    let mut last = 0.0;
    let mut crashes = 0;
    for i in 0..100 {
        if tm.ed.ide.wait_exit(0) {
            crashes += 1;
            break;
        }
        cycle(tm)?;
        last = pws_mb(tm);
        if i == 0 {
            first = Some(last);
        }
        if i % 10 == 9 {
            eprintln!("TM7 {what} {}: PWS {last:.2} MB", i + 1);
        }
    }
    Ok((last - first.unwrap_or(last), crashes))
}

/// 開く（終了済みなら開き直す）→ プロンプト → `TerminateProcess` → exited → エディタに 1 文字、を 100 回。
/// 対照として、同じ IDE の起動で「エディタに 1 文字」だけを先に 100 回測る（行末に 1 文字ずつ足す入力は、
/// ターミナルと関係なくエディタの側で PWS が増える：単位 #12 より前のビルドでも同じ。e2e-report §4）。
/// 判定はターミナルの分（全体 − 対照）≤ 1 MB（SC-010）。
fn tm7(exe: &Path, tc: &Path, home: &str) -> Result<Kill100, String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        let (control, _) =
            pws_growth_over_100(&tm, "editor only", |tm| tm.editor_types().map(|_| ()))?;
        let mut missed = 0u32;
        let (growth, crashes) = pws_growth_over_100(&tm, "kill", |tm| {
            let f = tm.ed.full()?;
            let visible = f.terminal.as_ref().is_some_and(|t| t.panel_visible);
            if visible {
                tm.menu(VK_O)?;
            } else {
                tm.toggle()?;
            }
            let t = tm.wait_prompt(&tm.home, 10_000)?;
            kill_pid(t.shell_pid)?;
            tm.wait_t("exited", 5_000, |t| t.state == "exited")?;
            if tm.editor_types().is_err() {
                missed += 1;
            }
            Ok(())
        })?;
        Ok(Kill100 {
            crashes,
            missed,
            growth,
            control,
        })
    })();
    close(tm);
    r
}

// ---------------------------------------------------------------------------------------------
// TM8

fn tm8(exe: &Path, tc: &Path, home: &str) -> Result<(usize, String), String> {
    let mut orphans = 0;
    let mut d = String::new();
    // (a) ping 中に閉じる → C-009 → 閉じる(C)
    {
        let tm = launch(exe, tc, home, None)?;
        open_term(&tm)?;
        tm.run("ping -n 60 127.0.0.1")?;
        sleep(Duration::from_millis(1500));
        let rec = tm.descendants();
        tm.menu(VK_C)?;
        tm.ed.wait("C-009", WAIT_MS, |f| f.dialog_is("C-009"))?;
        sleep(Duration::from_millis(150));
        crate::dialog::Answer::Alt(VK_C).send(&tm.ed.ide);
        let left = wait_gone(&rec, Instant::now());
        d.push_str(&format!("close: {} of {} left; ", left.len(), rec.len()));
        orphans += left.len();
        close(tm);
    }
    // (b) ignore-close 中に IDE を閉じる
    {
        let tm = launch(exe, tc, home, None)?;
        open_term(&tm)?;
        tm.run(&tm.tc_cmd("ignore-close"))?;
        tm.wait_t("READY", WAIT_MS, |t| t.row_hash.contains(&h("READY")))?;
        let rec = tm.descendants();
        tm.ed.fg()?;
        input::chord(Mods::ALT, VK_F4);
        // 単位 #14 から終了の確認が出る：未保存のタブがあれば C-001（保存せずに終了＝Alt+N）、実行中のコマンドが
        // あれば C-002（終了する＝Alt+E）。以前は Alt+N だけを送っていて C-002 に答えず、IDE が終わらないまま
        // 子が残ったように見えていた。C-002 に答えた時から 4 秒を数える
        let mut t0 = None;
        for _ in 0..2 {
            let f = tm.ed.wait("C-001 or C-002", WAIT_MS, |f| {
                f.dialog_is("C-001") || f.dialog_is("C-002")
            })?;
            sleep(Duration::from_millis(150));
            if f.dialog_is("C-002") {
                t0 = Some(Instant::now());
                crate::dialog::Answer::Alt(VK_E).send(&tm.ed.ide);
                break;
            }
            crate::dialog::Answer::ALT_N.send(&tm.ed.ide);
        }
        let t0 = t0.ok_or("C-002 did not appear after C-001")?;
        let left = wait_gone(&rec, t0);
        d.push_str(&format!("ide exit: {} of {} left; ", left.len(), rec.len()));
        orphans += left.len();
        drop(tm);
    }
    // (c) ping 中に IDE を強制終了（ジョブの KILL_ON_JOB_CLOSE）
    {
        let tm = launch(exe, tc, home, None)?;
        open_term(&tm)?;
        tm.run("ping -n 60 127.0.0.1")?;
        sleep(Duration::from_millis(1500));
        let rec = tm.descendants();
        let pinging = count_named(&rec, "PING.EXE");
        let t0 = Instant::now();
        tm.ed.ide.terminate();
        let left = wait_gone(&rec, t0);
        d.push_str(&format!(
            "ide kill: {} of {} left (ping {pinging})",
            left.len(),
            rec.len()
        ));
        orphans += left.len();
        drop(tm);
    }
    Ok((orphans, d))
}

// ---------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------
// TM10

/// TM10 の結果：文字入力の遅延 p95（ms）の各回の値
struct InputRegress {
    plain: Vec<f64>,
    term: Vec<f64>,
    base: Vec<f64>,
}

/// 比較用のビルド（`target/unit12-baseline/ulide.exe`：`exe` の 2 つ上のフォルダから）
fn baseline_exe(exe: &Path) -> Option<std::path::PathBuf> {
    let p = exe
        .parent()?
        .parent()?
        .join("unit12-baseline")
        .join("ulide.exe");
    p.exists().then_some(p)
}

/// `latency --samples 100`（文字入力）を「ターミナルを開かない」「開いてプロンプトで待たせる」と前のビルドで交互に 2 回ずつ。
/// 文字入力は `--warm` を付けず同じ時間帯の A/B で判定する（単位 #16 の判断。e2e-report §4）
fn tm10(exe: &Path) -> Result<InputRegress, String> {
    let base_exe = baseline_exe(exe).ok_or("target/unit12-baseline/ulide.exe not found")?;
    let mut r = InputRegress {
        plain: Vec::new(),
        term: Vec::new(),
        base: Vec::new(),
    };
    let none = || -> crate::latency::BeforeSamples<'static> { Box::new(|_: &crate::proc::Ide| {}) };
    for round in 0..2 {
        let p = crate::latency::run_before(exe, 100, Warm::None, &[], none())?;
        r.plain.push(p.stats.input_p95);
        // ターミナルを開いてシェルのプロンプトを待ち、Shift+F6 でエディタへ戻す（パネルは表示したまま）
        let open_term: crate::latency::BeforeSamples<'static> = Box::new(|_: &crate::proc::Ide| {
            input::toggle_terminal();
            sleep(Duration::from_millis(3000));
            // F6 はターミナルの次（ツリー）へ進むので、Shift+F6 でエディタへ戻す
            input::chord(Mods::SHIFT, VK_F6);
            sleep(Duration::from_millis(300));
            // パネルの下に隠れたカーソルを見える位置へ（← → End。内容は変えない）
            input::tap(VK_LEFT);
            input::tap(VK_END);
            sleep(Duration::from_millis(300));
        });
        let t = crate::latency::run_before(exe, 100, Warm::None, &[], open_term)?;
        r.term.push(t.stats.input_p95);
        let b = crate::latency::run_before(&base_exe, 100, Warm::None, &[], none())?;
        r.base.push(b.stats.input_p95);
        // 画面に出なかった標本があれば入力が別の場所へ行った（測定として無効）
        if p.failures + t.failures + b.failures > 0 {
            return Err(format!(
                "TM10 samples not shown: no terminal {}, terminal {}, baseline {}",
                p.failures, t.failures, b.failures
            ));
        }
        eprintln!(
            "TM10 round {}: input p95 no terminal {:.2} ms, terminal at prompt {:.2} ms, baseline {:.2} ms",
            round + 1,
            p.stats.input_p95,
            t.stats.input_p95,
            b.stats.input_p95
        );
    }
    Ok(r)
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn want(a: &Args, id: &str) -> bool {
    a.only.is_empty() || a.only.iter().any(|x| x == id)
}

pub fn run(exe: &Path, a: &Args) -> i32 {
    let Ok(home) = std::env::var("USERPROFILE") else {
        eprintln!("termperf: USERPROFILE is not set");
        return 2;
    };
    let (tc, _ws) = match e2e_term::prepare_tc() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("termperf: {e}");
            return 2;
        }
    };
    let mut fields: Vec<String> = vec![format!("\"warm\":\"{}\"", a.warm.name())];
    let mut pass = true;
    let mut errors = Vec::new();
    let mut fail = |what: &str, e: String, pass: &mut bool| {
        eprintln!("termperf {what}: {e}");
        errors.push(format!("{what}: {e}"));
        *pass = false;
    };

    if want(a, "tm1") {
        match tm1(exe, &tc, &home, a.warm) {
            Ok(e) => {
                let (pa, pb) = (percentile(&e.tool_side, 95), percentile(&e.ide_side, 95));
                eprintln!(
                    "TM1 echo: samples {}, A p95 {pa:?} ms, B p95 {pb:?} ms",
                    e.tool_side.len()
                );
                let key = if a.warm == Warm::None {
                    "echo_p95_cold_ms"
                } else {
                    "echo_p95_ms"
                };
                fields.push(format!("\"{key}\":{}", ms(pa)));
                fields.push(format!("\"echo_ide_p95_ms\":{}", ms(pb)));
                fields.push(format!("\"echo_samples\":{}", e.tool_side.len()));
                if a.warm != Warm::None {
                    pass &= e.tool_side.len() >= 95
                        && pa.is_some_and(|v| v <= 50.0)
                        && pb.is_some_and(|v| v <= 16.7);
                }
            }
            Err(e) => fail("TM1", e, &mut pass),
        }
    }
    if want(a, "tm2") {
        match tm2(exe, &tc, &home) {
            Ok((v, hangs)) => {
                let p = percentile(&v, 95);
                eprintln!(
                    "TM2 H2: samples {}, input p95 {p:?} ms, hangs {hangs}",
                    v.len()
                );
                fields.push(format!("\"h2_input_p95_ms\":{}", ms(p)));
                // 追加：`run` が時間系の指標（median・p95・max）を作る（単位 #15）
                fields.push(format!("\"h2_input_p50_ms\":{}", ms(median(&v))));
                fields.push(format!("\"h2_input_max_ms\":{}", ms(percentile(&v, 100))));
                fields.push(format!("\"h2_samples\":{}", v.len()));
                fields.push(format!("\"h2_hangs\":{hangs}"));
                pass &= hangs == 0 && p.is_some_and(|x| x <= 100.0);
            }
            Err(e) => fail("TM2", e, &mut pass),
        }
    }
    if want(a, "tm3") {
        match tm3(exe, &tc, &home) {
            Ok(f) => {
                eprintln!(
                    "TM3 flood: hangs {}, paints {} (cap {}), {}",
                    f.hangs, f.paints, f.cap, f.detail
                );
                fields.push(format!("\"flood_hangs\":{}", f.hangs));
                fields.push(format!("\"flood_paints\":{}", f.paints));
                fields.push(format!("\"flood_paint_cap\":{}", f.cap));
                pass &= f.hangs == 0 && f.final_ok && f.paints <= f.cap;
            }
            Err(e) => fail("TM3", e, &mut pass),
        }
    }
    if want(a, "tm4") || want(a, "tm5") {
        match tm45(exe, &tc, &home) {
            Ok(m) => {
                let delta = m.after_mb - m.before_mb;
                eprintln!(
                    "TM4 S4: {:.2} -> {:.2} MB (+{delta:.2}), shell+conhost {:.2} MB; TM5 idle cpu {:.3}%, paints+notifies {}, timer fires {}",
                    m.before_mb,
                    m.after_mb,
                    m.shell_mb,
                    m.idle_cpu,
                    m.idle_paints,
                    m.idle_timer_fires
                );
                fields.push(format!("\"s4_delta_mb\":{}", json_num(delta)));
                fields.push(format!("\"shell_mem_mb\":{}", json_num(m.shell_mb)));
                // 追加：IDE ＋ 子孫の PWS（MiB。単位 #15 の total_mem_mb）
                fields.push(format!(
                    "\"s4_total_mb\":{}",
                    json_num(m.after_mb + m.shell_mb)
                ));
                fields.push(format!("\"idle_cpu_pct\":{}", json_num(m.idle_cpu)));
                fields.push(format!("\"idle_paints\":{}", m.idle_paints));
                fields.push(format!("\"idle_timer_fires\":{}", m.idle_timer_fires));
                pass &= delta <= 10.0
                    && m.idle_cpu <= 0.1
                    && m.idle_paints == 0
                    && m.idle_timer_fires == 0;
            }
            Err(e) => fail("TM4", e, &mut pass),
        }
    }
    if want(a, "tm6") {
        match (tm6(exe, &tc, &home, false), tm6(exe, &tc, &home, true)) {
            (Ok((color, after)), Ok((worst, _))) => {
                eprintln!(
                    "TM6 scrollback: color {color:.2} MB, per-char {worst:.2} MB, after close {after:+.2} MB"
                );
                fields.push(format!("\"sb_color_mb\":{}", json_num(color)));
                fields.push(format!("\"sb_worst_mb\":{}", json_num(worst)));
                fields.push(format!("\"after_close_delta_mb\":{}", json_num(after)));
                pass &= color <= 3.0 && worst <= 12.0 && after <= 0.5;
            }
            (Err(e), _) | (_, Err(e)) => fail("TM6", e, &mut pass),
        }
    }
    if want(a, "tm7") {
        match tm7(exe, &tc, &home) {
            Ok(k) => {
                let term = k.growth - k.control;
                eprintln!(
                    "TM7 kill x100: crashes {}, missed editor input {}, PWS growth {:+.2} MB (editor-only control {:+.2} MB, terminal {term:+.2} MB)",
                    k.crashes, k.missed, k.growth, k.control
                );
                fields.push(format!("\"kill100_crashes\":{}", k.crashes));
                fields.push(format!("\"kill100_missed\":{}", k.missed));
                fields.push(format!("\"kill100_pws_growth_mb\":{}", json_num(k.growth)));
                fields.push(format!(
                    "\"kill100_editor_control_mb\":{}",
                    json_num(k.control)
                ));
                fields.push(format!("\"kill100_terminal_mb\":{}", json_num(term)));
                pass &= k.crashes == 0 && k.missed == 0 && term <= 1.0;
            }
            Err(e) => fail("TM7", e, &mut pass),
        }
    }
    if want(a, "tm8") {
        match tm8(exe, &tc, &home) {
            Ok((orphans, d)) => {
                eprintln!("TM8 orphans: {orphans} ({d})");
                fields.push(format!("\"orphans\":{orphans}"));
                pass &= orphans == 0;
            }
            Err(e) => fail("TM8", e, &mut pass),
        }
    }
    if want(a, "tm10") {
        match tm10(exe) {
            Ok(r) => {
                let (p, t, b) = (mean(&r.plain), mean(&r.term), mean(&r.base));
                eprintln!(
                    "TM10 input p95 (mean of 2): no terminal {p:.2} ms, terminal at prompt {t:.2} ms, baseline {b:.2} ms"
                );
                fields.push(format!("\"input_p95_ms\":{}", json_num(p)));
                fields.push(format!("\"input_p95_term_ms\":{}", json_num(t)));
                fields.push(format!("\"input_p95_base_ms\":{}", json_num(b)));
                pass &= p - b <= 1.0 && t - b <= 1.0 && p <= 16.7 && t <= 16.7;
            }
            Err(e) => fail("TM10", e, &mut pass),
        }
    }
    let _ = std::fs::remove_dir_all(tc.parent().unwrap_or(Path::new(".")));
    fields.push(format!("\"errors\":{}", errors.len()));
    fields.push(format!("\"pass\":{}", json_bool(pass)));
    println!("{{\"kind\":\"termperf\",{}}}", fields.join(","));
    if pass { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_args() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let p = parse_args(&a(&[])).unwrap().unwrap();
        assert_eq!(p.warm, Warm::Other);
        assert!(p.only.is_empty());
        let p = parse_args(&a(&["--warm", "none", "--only", "TM1,tm3"]))
            .unwrap()
            .unwrap();
        assert_eq!(p.warm, Warm::None);
        assert_eq!(p.only, vec!["tm1", "tm3"]);
        assert!(parse_args(&a(&["--bogus"])).is_err());
        assert_eq!(p.exe, None);
        assert!(parse_args(&a(&["--help"])).unwrap().is_none());
        assert!(want(&p, "tm1") && !want(&p, "tm2"));
        let q = parse_args(&a(&["--exe", "u.exe"])).unwrap().unwrap();
        assert_eq!(q.exe, Some("u.exe".into()));
    }
}
