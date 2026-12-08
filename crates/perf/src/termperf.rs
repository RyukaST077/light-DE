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
//! - TM8：3 つのターミナルで、閉じる（`ping` 中）・IDE の終了（`ignore-close` 中）・IDE の強制終了（`ping` 中）の 4 秒後の子孫
//!   （019：閉じるときは対象の木だけが消え、ほかは残ること）。
//! - TM10：文字入力の遅延 p95 を「ターミナルなし」「プロンプトで待機中」と前のビルドで交互に 2 回ずつ（`--warm` なしの A/B）。
//! - TM11〜TM15（019 複数ターミナルのタブ：specs/019-terminal-tabs/contracts/perf-cli.md §2）：
//!   TM11 ＝ 1 つ目を基準に 2・3・5・10 個の待機中の IDE の PWS（1 つあたり ≤ 1 MB、10 個で合計 ≤ 10 MB）。
//!   TM12 ＝ 2 つの間を Ctrl+PageDown で 100 回切り替えた入力から表示まで（p95 ≤ 16.7 ms。`--warm` で CPU を温める）。
//!   TM13 ＝ 後ろで大量出力している間の、エディタと前面のターミナルの入力（p95 ≤ 100 ms・応答なし 0。届かなかった標本があれば無効）。
//!   TM14 ＝ 10 個で 60 秒待機（CPU ≤ 0.1%、描き直し・タイマーの発火 0）。
//!   TM15 ＝ 2 つ目に色付き 1 万行 → 閉じる（増加 ≤ 3 MB、閉じた後に残る分 ≤ 0.5 MB）。
//!   どれも、標本が実際に届いたこと（個数・内容・出力が流れていること）を確かめ、足りなければ「無効」として失敗にする。
//! - TM16〜TM19（020 ターミナル専用のウィンドウ：specs/020-terminal-window/contracts/perf-cli.md §2）：
//!   TM16 ＝ IDE のメニュー［新しいターミナルウィンドウ］の実行から専用ウィンドウの READY まで 20 回（中央値 ≤ 100 ms。R-10：
//!   READY のイベントをリセットして測る。タイムアウトの回は値に数えない＝標本が 20 そろわなければ失敗。プロンプトまでは記録のみ）。
//!   TM17 ＝ 専用ウィンドウ 1 つの 60 秒待機（PWS ≤ 5 MB、CPU ≤ 0.1%、描き直し・タイマー 0）。
//!   TM18 ＝ 専用ウィンドウの入力の遅延（TM1 と同じ区間、p95 ≤ 16.7 ms、標本 95 個以上）。
//!   TM19 ＝ IDE で専用ウィンドウを 10 回開いて閉じた後の、IDE の PWS の増加（≤ 0.5 MB）とスレッド数（元の数）。ハンドル数は記録のみ。
//!   TM17・TM18 は専用ウィンドウを引数つきで直接起動する（R-10：IDE と同じログファイルを壊し合わない）。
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
use crate::e2e_term::{
    self, THEME_ENV, Term, count_named, kill_pid, prompt, still_alive, wait_gone,
};
use crate::e2e_termtabs::{
    activate, add_terminal, open_terminals, run_in_each, tree_of, wait_tree_has,
};
use crate::e2e_termwin::{Cx, adopt_ide, attach, child_pids, wait_new_window};
use crate::input::{self, Button, Mods};
use crate::latency::{parse_input_log, select_samples};
use crate::paintprof::{Warm, Warmer};
use crate::probe::TermInfo;
use crate::proc::{self, Ide};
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

impl Drop for HangWatch {
    /// 途中で失敗して `finish` に来なかったときも、見張りのスレッドを止める
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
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
        echo_samples(&tm, warm)
    })();
    close(tm);
    r
}

/// プロンプトで待っているターミナルに、1 文字ずつ 100 回（間隔 150 ms）。TM1・TM18 が使う（同じ区間）。
/// 届かなかった標本は数えない（返る個数で呼び出し側が確かめる）
fn echo_samples(tm: &Term, warm: Warm) -> Result<Echo, String> {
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

/// 閉じる・足すのに使う［ターミナル］メニューを先に 1 回開いて閉じておく：メニューの初回の表示は
/// ターミナルと関係なく約 0.3 MB を残す（開く前の値に含めて、ターミナルの分だけを比べる。e2e-report §4）
fn prime_terminal_menu(tm: &Term) -> Result<(), String> {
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
    Ok(())
}

/// （色付き 1 行ごとの増加、閉じた後の差）MB。`per_char` なら 1 文字ごとの色
fn tm6(exe: &Path, tc: &Path, home: &str, per_char: bool) -> Result<(f64, f64), String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        // 閉じるのに使う［ターミナル］メニューを先に 1 回開いて閉じておく（理由は `prime_terminal_menu`）
        prime_terminal_menu(&tm)?;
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

/// 開く → プロンプト → `TerminateProcess` → exited → エディタに 1 文字 → 閉じる、を 100 回。
/// 019：終了済みからの開き直しは無いので、1 周ごとに終了済みのタブを閉じて並びを空に戻す（タブがたまって PWS が増えないように）。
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
            // 並びが空なので、パネルの開閉（メニュー経由）で 1 つ起動する
            tm.toggle()?;
            let t = tm.wait_prompt(&tm.home, 10_000)?;
            kill_pid(t.shell_pid)?;
            tm.wait_t("exited", 5_000, |t| t.state == "exited")?;
            if tm.editor_types().is_err() {
                missed += 1;
            }
            // 終了済みのタブを閉じる（確認なし。最後の 1 つなのでパネルも隠れる）
            tm.menu(VK_C)?;
            tm.ed.wait("the exited tab is closed", 5_000, |f| {
                f.terminal
                    .as_ref()
                    .is_none_or(|t| t.tabs.is_empty() && !t.panel_visible)
            })?;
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

/// 3 つのターミナルを開き、それぞれで `cmd` を実行する（`ready` は各タブで実行の後に待つ条件）。最後の probe を返す
fn three_with(
    tm: &Term,
    cmd: &str,
    ready: impl Fn(&Term, &TermInfo) -> Result<(), String>,
) -> Result<TermInfo, String> {
    let t = open_terminals(tm, 3)?;
    run_in_each(tm, &t, cmd, ready)?;
    tm.t()
}

fn ping_started(_: &Term, cur: &TermInfo) -> Result<(), String> {
    wait_tree_has(cur.shell_pid, "PING.EXE", WAIT_MS).map(|_| ())
}

fn tab_pid(t: &TermInfo, number: u64) -> Result<u32, String> {
    t.tabs
        .iter()
        .find(|x| x.number == number)
        .map(|x| x.shell_pid)
        .filter(|&p| p != 0)
        .ok_or_else(|| format!("tab {number} has no shell ({})", e2e_term::tabs_brief(t)))
}

/// TM8（019 の拡張）：3 つのターミナルで、(a) 真ん中を個別に閉じる、(b) IDE を終了する、(c) IDE を強制終了する。
/// それぞれの 4 秒後に残るべきでないプロセスの数（SC-007）。(a) は対象の木だけが消え、ほかは残ることも確かめる
fn tm8(exe: &Path, tc: &Path, home: &str) -> Result<(usize, String), String> {
    let mut orphans = 0;
    let mut d = String::new();
    // (a) 3 つで ping 中、真ん中を閉じる → C-009 → 閉じる(C)。そのあと IDE を閉じて、残りも 4 秒後に 0
    {
        let tm = launch(exe, tc, home, None)?;
        let r = (|| {
            let t = three_with(&tm, "ping -n 60 127.0.0.1", ping_started)?;
            let nums: Vec<u64> = t.tabs.iter().map(|x| x.number).collect();
            let trees: Vec<_> = nums
                .iter()
                .map(|&n| tab_pid(&t, n).map(tree_of))
                .collect::<Result<_, _>>()?;
            if trees.iter().any(|x| count_named(x, "PING.EXE") != 1) {
                return Err("each shell should run one ping".to_string());
            }
            activate(&tm, nums[1])?;
            tm.menu(VK_C)?;
            tm.ed.wait("C-009", WAIT_MS, |f| f.dialog_is("C-009"))?;
            sleep(Duration::from_millis(150));
            crate::dialog::Answer::Alt(VK_C).send(&tm.ed.ide);
            let t0 = Instant::now();
            let left = wait_gone(&trees[1], t0);
            let others = still_alive(&trees[0]).len() == trees[0].len()
                && still_alive(&trees[2]).len() == trees[2].len();
            Ok((
                left.len(),
                trees[1].len(),
                others,
                [trees[0].clone(), trees[2].clone()].concat(),
            ))
        })();
        close(tm);
        let (left, total, others, rest) = r?;
        if !others {
            return Err("closing the middle terminal also ended the other terminals".into());
        }
        // IDE を閉じたあと、残りの 2 つの木も 4 秒後には 0
        let left_rest = wait_gone(&rest, Instant::now());
        d.push_str(&format!(
            "close one of 3: {left} of {total} left, others stayed; then IDE closed: {} of {} left; ",
            left_rest.len(),
            rest.len()
        ));
        orphans += left + left_rest.len();
    }
    // (b) 3 つで ignore-close 中に IDE を閉じる
    {
        let tm = launch(exe, tc, home, None)?;
        let cmd = tm.tc_cmd("ignore-close");
        three_with(&tm, &cmd, |tm, _| {
            tm.wait_t("READY", WAIT_MS, |t| t.row_hash.contains(&h("READY")))
                .map(|_| ())
        })?;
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
        d.push_str(&format!(
            "ide exit with 3 terminals: {} of {} left; ",
            left.len(),
            rec.len()
        ));
        orphans += left.len();
        drop(tm);
    }
    // (c) 3 つで ping 中に IDE を強制終了（ジョブの KILL_ON_JOB_CLOSE）
    {
        let tm = launch(exe, tc, home, None)?;
        three_with(&tm, "ping -n 60 127.0.0.1", ping_started)?;
        let rec = tm.descendants();
        let pinging = count_named(&rec, "PING.EXE");
        let t0 = Instant::now();
        tm.ed.ide.terminate();
        let left = wait_gone(&rec, t0);
        d.push_str(&format!(
            "ide kill with 3 terminals: {} of {} left (ping {pinging})",
            left.len(),
            rec.len()
        ));
        orphans += left.len();
        if pinging != 3 {
            return Err(format!("expected 3 pings before the kill, found {pinging}"));
        }
        drop(tm);
    }
    Ok((orphans, d))
}

// ---------------------------------------------------------------------------------------------
// TM11（019）

/// 個数ごとの PWS（MB）の列 `pts`（先頭が基準の 1 つ）から、1 つ加えたあたりの増加の最大（基準との差 ÷ 加えた数）
pub(crate) fn per_added_max(pts: &[(usize, f64)]) -> f64 {
    let Some(&(k0, base)) = pts.first() else {
        return f64::NAN;
    };
    pts.iter()
        .skip(1)
        .map(|&(k, mb)| (mb - base) / (k - k0) as f64)
        .fold(f64::NEG_INFINITY, f64::max)
}

/// TM11 の合否（SC-002）：1 つあたり ≤ 1 MB、最後（10 個）の合計 ≤ 10 MB。NaN は不合格
pub(crate) fn tm11_ok(per_max: f64, total: f64) -> bool {
    per_max <= 1.0 && total <= 10.0
}

/// 1 つ目を基準に、2・3・5・10 個にしたときの IDE の PWS（MB）。（個数, PWS）の列
fn tm11(exe: &Path, tc: &Path, home: &str) -> Result<Vec<(usize, f64)>, String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        prime_terminal_menu(&tm)?;
        sleep(Duration::from_secs(5));
        open_term(&tm)?;
        let mut pts = Vec::new();
        for k in [1usize, 2, 3, 5, 10] {
            loop {
                let t = tm.t()?;
                if t.tabs.len() >= k {
                    if t.tabs.len() != k || t.tabs.iter().any(|x| x.state != "running") {
                        return Err(format!(
                            "expected {k} running terminals: {}",
                            e2e_term::tabs_brief(&t)
                        ));
                    }
                    break;
                }
                add_terminal(&tm)?;
            }
            // フォーカスをエディタへ（カーソルの点滅などの影響を同じにする）
            tm.ed.click_text(0, 4.0, Button::Left)?;
            sleep(Duration::from_secs(5));
            let mb = pws_max(&tm, 5_000);
            if !mb.is_finite() || mb <= 0.0 {
                return Err("the IDE's PWS could not be read".into());
            }
            eprintln!("TM11 {k} terminals: PWS max {mb:.2} MB");
            pts.push((k, mb));
        }
        Ok(pts)
    })();
    close(tm);
    r
}

// ---------------------------------------------------------------------------------------------
// TM12（019）

/// 押している間 Ctrl を保つ（`Drop` で必ず離す）。Ctrl+PageDown の PageDown だけが入力ログの標本になるようにする
struct CtrlHeld;

impl CtrlHeld {
    fn new() -> CtrlHeld {
        input::key_down(VK_CONTROL);
        CtrlHeld
    }
}

impl Drop for CtrlHeld {
    fn drop(&mut self) {
        input::key_up(VK_CONTROL);
    }
}

/// 入力ログの標本が送った数の 95% 以上か（`latency` の判定と同じ割合）
pub(crate) fn logged_enough(logged: usize, sent: usize) -> bool {
    sent > 0 && logged * 100 >= sent * 95
}

struct Switch {
    sent: usize,
    /// 切り替わらなかった（前面の番号が変わらなかった）回数
    failed: usize,
    samples: Vec<f64>,
}

/// 2 つのターミナルの間を Ctrl+PageDown で 100 回切り替え、入力ログの「受信から表示の転送完了まで」を取る
fn tm12(exe: &Path, tc: &Path, home: &str, warm: Warm) -> Result<Switch, String> {
    let log = std::env::temp_dir().join(format!("ulide-termperf-sw-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let log_s = log.to_string_lossy().into_owned();
    let tm = launch(exe, tc, home, Some(&log_s))?;
    let r = (|| -> Result<(i64, i64, usize), String> {
        open_term(&tm)?;
        add_terminal(&tm)?;
        // フォーカスは前面のターミナルにある（足したときに移る）。ターミナルの Ctrl+PageDown は 2 つの間を行き来する
        let mut front = tm.t()?.active_number;
        let mut warmer = Warmer::new(warm)?;
        warmer.before(tm.ed.ide.process_handle());
        let mut failed = 0;
        let (from, to);
        {
            let _ctrl = CtrlHeld::new();
            sleep(Duration::from_millis(100));
            from = proc::qpc();
            for _ in 0..100 {
                sleep(Duration::from_millis(120));
                input::tap_now(VK_NEXT);
                // 切り替わったことを確かめる（切り替わらなかった標本は無効）
                match tm.wait_t("the front terminal changes", 1_000, move |t| {
                    t.active_number != front
                }) {
                    Ok(t) => front = t.active_number,
                    Err(_) => failed += 1,
                }
            }
            to = proc::qpc();
        }
        warmer.after(tm.ed.ide.process_handle());
        Ok((from, to, failed))
    })();
    // 入力ログは終了時に書かれる
    tm.ed.finish();
    let (from, to, failed) = r?;
    let text = std::fs::read_to_string(&log).map_err(|e| format!("input log: {e}"))?;
    let _ = std::fs::remove_file(&log);
    let (freq, samples) = parse_input_log(&text).ok_or("input log: parse failed")?;
    Ok(Switch {
        sent: 100,
        failed,
        samples: select_samples(freq, &samples, from, to),
    })
}

// ---------------------------------------------------------------------------------------------
// TM13（019）

/// 後ろで流す量（バイト）：10 万行を十分に超え、測定の間は終わらない量。測定のあとに止める
const BG_FLOOD_BYTES: u64 = 4_000_000_000;
/// エディタに打つ文字数・前面のターミナルに打つ文字数（30 ms 間隔）
const BG_EDITOR_CHARS: usize = 100;
const BG_TERM_CHARS: usize = 60;

struct BgFlood {
    editor: Vec<f64>,
    term: Vec<f64>,
    hangs: u32,
    /// 打った文字がすべて届いた（エディタの長さ・ターミナルのプロンプトの行）
    delivered: bool,
    /// 後ろの出力が測定の間じゅう流れていた
    flowing: bool,
    detail: String,
}

/// 入力ログ（標本）の数が、打った数の 95% 以上か。届かなかった標本があれば無効
pub(crate) fn bg_valid(
    delivered: bool,
    flowing: bool,
    logged: [usize; 2],
    sent: [usize; 2],
) -> bool {
    delivered && flowing && logged_enough(logged[0], sent[0]) && logged_enough(logged[1], sent[1])
}

/// 後ろのターミナルが大量に出力している間の、エディタと前面のターミナルの入力の遅延（SC-005）
fn tm13(exe: &Path, tc: &Path, home: &str) -> Result<BgFlood, String> {
    let log = std::env::temp_dir().join(format!("ulide-termperf-bg-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let log_s = log.to_string_lossy().into_owned();
    let tm = launch(exe, tc, home, Some(&log_s))?;
    let r = (|| -> Result<(BgFlood, [(i64, i64); 2]), String> {
        let t1 = open_term(&tm)?;
        let pid1 = t1.shell_pid;
        // 1 つ目で大量に出力させ、2 つ目を足して前面にする（1 つ目は後ろで出力を続ける）
        tm.run(&tm.tc_cmd(&format!("flood {BG_FLOOD_BYTES}")))?;
        wait_tree_has(pid1, "tc.exe", WAIT_MS)?;
        add_terminal(&tm)?;
        let back_alive = |what: &str| -> Result<(), String> {
            if count_named(&tree_of(pid1), "tc.exe") == 1 {
                Ok(())
            } else {
                Err(format!("the background flood ended {what}"))
            }
        };
        let watch = HangWatch::start(tm.ed.ide.hwnd);
        // (a) エディタ：クリックして 100 文字
        tm.ed.click_text(0, 4.0, Button::Left)?;
        let len0 = tm.ed.full()?.p.len;
        let from_a = proc::qpc();
        for _ in 0..BG_EDITOR_CHARS {
            input::type_text("x");
            sleep(Duration::from_millis(30));
        }
        let to_a = proc::qpc();
        let editor_ok = tm
            .ed
            .wait("the typed characters reach the editor", WAIT_MS, |f| {
                f.p.len == len0 + BG_EDITOR_CHARS as u64
            })
            .is_ok();
        back_alive("during the editor typing")?;
        // (b) 前面のターミナル：クリックして 60 文字（プロンプトの行に並ぶ）
        tm.click_body(0, 0)?;
        let want = h(&format!(
            "{}{}",
            prompt(&tm.home),
            "a".repeat(BG_TERM_CHARS)
        ));
        let from_b = proc::qpc();
        for _ in 0..BG_TERM_CHARS {
            input::type_text("a");
            sleep(Duration::from_millis(30));
        }
        let to_b = proc::qpc();
        let term_ok = tm
            .wait_t("the typed characters reach the prompt", WAIT_MS, move |t| {
                t.row_hash.contains(&want)
            })
            .is_ok();
        back_alive("during the terminal typing")?;
        let hangs = watch.finish();
        // 後ろの出力が最後まで流れていた：1 に戻して、出力の時刻が進み続けていることを見る
        let t1a = activate(&tm, t1.active_number)?;
        sleep(Duration::from_millis(300));
        let t1b = tm.t()?;
        let flowing = t1b.last_output_qpc > t1a.last_output_qpc;
        // 流しているものを止める（自分が起動した木だけ）
        for (pid, name) in tree_of(pid1) {
            if name.eq_ignore_ascii_case("tc.exe") {
                let _ = kill_pid(pid);
            }
        }
        let detail = format!(
            "editor typed {editor_ok}, terminal typed {term_ok}, background flood alive at both ends, output times advance {flowing}"
        );
        Ok((
            BgFlood {
                editor: Vec::new(),
                term: Vec::new(),
                hangs,
                delivered: editor_ok && term_ok,
                flowing,
                detail,
            },
            [(from_a, to_a), (from_b, to_b)],
        ))
    })();
    // 入力ログは終了時に書かれる
    tm.ed.finish();
    let (mut b, wins) = r?;
    let text = std::fs::read_to_string(&log).map_err(|e| format!("input log: {e}"))?;
    let _ = std::fs::remove_file(&log);
    let (freq, samples) = parse_input_log(&text).ok_or("input log: parse failed")?;
    b.editor = select_samples(freq, &samples, wins[0].0, wins[0].1);
    b.term = select_samples(freq, &samples, wins[1].0, wins[1].1);
    if !bg_valid(
        b.delivered,
        b.flowing,
        [b.editor.len(), b.term.len()],
        [BG_EDITOR_CHARS, BG_TERM_CHARS],
    ) {
        return Err(format!(
            "TM13 is invalid (samples missing or the flood was not flowing): {}; log samples editor {}/{BG_EDITOR_CHARS}, terminal {}/{BG_TERM_CHARS}",
            b.detail,
            b.editor.len(),
            b.term.len()
        ));
    }
    Ok(b)
}

// ---------------------------------------------------------------------------------------------
// TM14（019）

struct Idle10 {
    cpu: f64,
    paints: u64,
    timer_fires: u64,
    wall_s: f64,
}

/// TM14 の合否（SC-006）：CPU ≤ 0.1%、描き直し（paints + notifies）・タイマーの発火 0。NaN は不合格
pub(crate) fn tm14_ok(cpu: f64, paints: u64, fires: u64) -> bool {
    cpu <= 0.1 && paints == 0 && fires == 0
}

/// 10 個のターミナルが待機している間の 60 秒（エディタにフォーカス）
fn tm14(exe: &Path, tc: &Path, home: &str) -> Result<Idle10, String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        prime_terminal_menu(&tm)?;
        let t = open_terminals(&tm, 10)?;
        if t.tabs.iter().any(|x| x.state != "running") {
            return Err(format!(
                "expected 10 running terminals: {}",
                e2e_term::tabs_brief(&t)
            ));
        }
        tm.ed.click_text(0, 4.0, Button::Left)?;
        sleep(Duration::from_secs(10));
        let t0 = tm.t()?;
        let cpu0 = tm.ed.ide.cpu_100ns().ok_or("cpu")?;
        let w0 = Instant::now();
        sleep(Duration::from_secs(60));
        let cpu1 = tm.ed.ide.cpu_100ns().ok_or("cpu")?;
        let wall = w0.elapsed().as_secs_f64() * 1000.0;
        let t1 = tm.t()?;
        if t1.tabs.len() != 10 || t1.tabs.iter().any(|x| x.state != "running") {
            return Err(format!(
                "the terminals changed during the wait: {}",
                e2e_term::tabs_brief(&t1)
            ));
        }
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Ok(Idle10 {
            cpu: cpu_pct(cpu1 - cpu0, wall, cpus),
            paints: (t1.paints - t0.paints) + (t1.notifies - t0.notifies),
            timer_fires: t1.frame_timer_fires - t0.frame_timer_fires,
            wall_s: wall / 1000.0,
        })
    })();
    close(tm);
    let v = r?;
    if v.wall_s < 59.0 {
        return Err(format!("the window was only {:.1} s", v.wall_s));
    }
    Ok(v)
}

// ---------------------------------------------------------------------------------------------
// TM15（019）

/// TM15 の合否（SC-003）：1 つあたり ≤ 3 MB、閉じた後に残る分 ≤ 0.5 MB。NaN は不合格
pub(crate) fn tm15_ok(grow: f64, remain: f64) -> bool {
    grow <= 3.0 && remain <= 0.5
}

/// 2 つ目に色付き 1 万行 → 閉じる。（増加, 閉じた後に残る分）MB。基準は 1 つ目だけが待機している状態
fn tm15(exe: &Path, tc: &Path, home: &str) -> Result<(f64, f64), String> {
    let tm = launch(exe, tc, home, None)?;
    let r = (|| {
        prime_terminal_menu(&tm)?;
        open_term(&tm)?;
        tm.ed.click_text(0, 4.0, Button::Left)?;
        sleep(Duration::from_secs(10));
        let one = pws_mb(&tm);
        // 2 つ目を足して待機 → 色付きの 1 万行
        add_terminal(&tm)?;
        sleep(Duration::from_secs(10));
        let prompt_only = pws_mb(&tm);
        let mut line = Vec::new();
        termchild::flood_line(0, false, &mut line);
        let bytes = line.len() * 10_100;
        tm.run(&tm.tc_cmd(&format!("flood {bytes}")))?;
        let end = h(termchild::flood_end_line(bytes).trim_end());
        let home = tm.home.clone();
        let t = tm.wait_t("flood ends", 60_000, move |t| {
            t.row_hash.contains(&end) && e2e_term::at_prompt(t, &home)
        })?;
        if t.scrollback < 10_000 || t.tabs.len() != 2 {
            return Err(format!(
                "scrollback {} < 10000 or tabs {}",
                t.scrollback,
                t.tabs.len()
            ));
        }
        sleep(Duration::from_secs(10));
        let full = pws_mb(&tm);
        // 2 つ目を閉じる（確認なし：何も実行していない）
        tm.menu(VK_C)?;
        tm.wait_t("the second terminal is closed", WAIT_MS, |t| {
            t.tabs.len() == 1
        })?;
        sleep(Duration::from_secs(10));
        let after = pws_mb(&tm);
        eprintln!(
            "TM15: one {one:.2} MB, second at prompt {prompt_only:.2} MB, with 10,000 lines {full:.2} MB, after closing {after:.2} MB"
        );
        Ok((full - prompt_only, after - one))
    })();
    close(tm);
    r
}

// ---------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------
// TM16〜TM19（020）

/// TM16 の回数（SC-002）
const TM16_RUNS: usize = 20;
/// 専用ウィンドウが READY を立てるまでの上限（これを超えた回は値に数えない）
const TM16_READY_MS: u32 = 10_000;
/// TM19 で開いて閉じる回数
const TM19_CYCLES: usize = 10;

/// 専用ウィンドウの測定の入れ物（`--exe`・作業フォルダはホーム）
fn win_cx<'a>(exe: &'a Path, tc: &'a Path, home: &'a str) -> Cx<'a> {
    Cx {
        exe,
        shots: None,
        tc,
        home,
    }
}

/// TM16 の合否（SC-002）：標本が `runs` 個そろい（タイムアウトの回を値に数えない）、すべて有限で、中央値 ≤ 100 ms
pub(crate) fn tm16_ok(samples: &[f64], runs: usize) -> bool {
    runs > 0
        && samples.len() == runs
        && samples.iter().all(|v| v.is_finite() && *v >= 0.0)
        && median(samples).is_some_and(|m| m <= 100.0)
}

struct OpenTimes {
    /// 実行から READY まで（ms）。タイムアウトの回を含まない
    ready: Vec<f64>,
    /// 実行から最初のプロンプトまで（ms。記録のみ。道具側の接続の時間を含む上限の値）
    prompt: Vec<f64>,
    timeouts: usize,
}

/// IDE のメニューから専用ウィンドウを開く操作を 20 回。毎回、開いた専用ウィンドウを閉じて消えたのを待つ
fn tm16(exe: &Path, tc: &Path, home: &str) -> Result<OpenTimes, String> {
    let tm = launch(exe, tc, home, None)?;
    let cx = win_cx(exe, tc, home);
    let r = (|| {
        prime_terminal_menu(&tm)?;
        tm.ed.click_text(0, 4.0, Button::Left)?;
        let mut o = OpenTimes {
            ready: Vec::new(),
            prompt: Vec::new(),
            timeouts: 0,
        };
        for i in 0..TM16_RUNS {
            let known = child_pids(tm.ed.ide.pid);
            tm.ed.fg()?;
            input::chord(Mods::ALT, VK_T);
            if !tm.ed.wait_popup(true, 2_000) {
                return Err(format!("run {i}: the Terminal menu did not open"));
            }
            // 実行の直前に READY をリセットし、項目のキーを待ちなしで送る（IDE が起動時に立てた READY を数えない）
            tm.ed.ide.reset_ready();
            let t0 = proc::qpc();
            input::tap_now(VK_W);
            let ready = tm
                .ed
                .ide
                .wait_ready(TM16_READY_MS)
                .map(|t1| proc::qpc_ms(t0, t1));
            let (pid, hwnd) = wait_new_window(tm.ed.ide.pid, &known, 10_000)
                .map_err(|e| format!("run {i}: {e}"))?;
            let dw = attach(&cx, Ide::attach(pid, hwnd)?, home)?;
            match ready {
                Some(ms) => o.ready.push(ms),
                None => o.timeouts += 1,
            }
            if dw.tm.wait_prompt(home, 10_000).is_ok() {
                o.prompt.push(proc::qpc_ms(t0, proc::qpc()));
            }
            // 閉じて消えたのを待つ（次の回の READY・ウィンドウの探索に混ざらないように）
            if !dw.finish() {
                return Err(format!(
                    "run {i}: the terminal window did not close cleanly"
                ));
            }
        }
        Ok(o)
    })();
    close(tm);
    r
}

/// TM17 の合否（SC-003・SC-004）：PWS ≤ 5 MB（読めていること）、CPU ≤ 0.1%、描き直し（paints + notifies）・タイマーの発火 0。NaN は不合格
pub(crate) fn tm17_ok(pws_mb: f64, cpu: f64, paints: u64, fires: u64) -> bool {
    pws_mb.is_finite() && pws_mb > 0.0 && pws_mb <= 5.0 && cpu <= 0.1 && paints == 0 && fires == 0
}

struct WinIdle {
    pws_mb: f64,
    cpu: f64,
    paints: u64,
    timer_fires: u64,
    wall_s: f64,
}

/// 専用ウィンドウ（引数つきの直接起動）1 つが待機している 60 秒
fn tm17(exe: &Path, tc: &Path, home: &str) -> Result<WinIdle, String> {
    let cx = win_cx(exe, tc, home);
    let ide = proc::launch_term_window(exe, home, &[(THEME_ENV, "light"), ("PROMPT", "$P$G")])?;
    let dw = adopt_ide(&cx, ide, home)?;
    let r = (|| {
        sleep(Duration::from_secs(10));
        let pws = pws_max(&dw.tm, 5_000);
        if !pws.is_finite() || pws <= 0.0 {
            return Err("the terminal window's PWS could not be read".to_string());
        }
        let t0 = dw.t()?;
        let cpu0 = dw.tm.ed.ide.cpu_100ns().ok_or("cpu")?;
        let w0 = Instant::now();
        sleep(Duration::from_secs(60));
        let cpu1 = dw.tm.ed.ide.cpu_100ns().ok_or("cpu")?;
        let wall = w0.elapsed().as_secs_f64() * 1000.0;
        let t1 = dw.t()?;
        if t1.tabs.len() != 1 || t1.state != "running" {
            return Err(format!(
                "the terminal changed during the wait: {}",
                e2e_term::tabs_brief(&t1)
            ));
        }
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Ok(WinIdle {
            pws_mb: pws,
            cpu: cpu_pct(cpu1 - cpu0, wall, cpus),
            paints: (t1.paints - t0.paints) + (t1.notifies - t0.notifies),
            timer_fires: t1.frame_timer_fires - t0.frame_timer_fires,
            wall_s: wall / 1000.0,
        })
    })();
    dw.finish();
    let v = r?;
    if v.wall_s < 59.0 {
        return Err(format!("the window was only {:.1} s", v.wall_s));
    }
    Ok(v)
}

/// TM18 の合否（SC-005）：標本が 95 個以上届き（TM1 と同じ）、描画側の p95 ≤ 16.7 ms。標本が無い・NaN は不合格
pub(crate) fn tm18_ok(samples: usize, p95_ide_ms: Option<f64>) -> bool {
    samples >= 95 && p95_ide_ms.is_some_and(|v| v <= 16.7)
}

/// 専用ウィンドウ（引数つきの直接起動）のターミナルの入力の遅延：TM1 と同じ区間
fn tm18(exe: &Path, tc: &Path, home: &str, warm: Warm) -> Result<Echo, String> {
    let cx = win_cx(exe, tc, home);
    let ide = proc::launch_term_window(exe, home, &[(THEME_ENV, "light"), ("PROMPT", "$P$G")])?;
    let dw = adopt_ide(&cx, ide, home)?;
    let r = echo_samples(&dw.tm, warm);
    dw.finish();
    r
}

/// TM19 の合否（SC-007）：IDE の PWS の増加 ≤ 0.5 MB、スレッド数が元と同じ。NaN は不合格
pub(crate) fn tm19_ok(grow_mb: f64, threads_before: u32, threads_after: u32) -> bool {
    grow_mb <= 0.5 && threads_before > 0 && threads_after == threads_before
}

struct Churn {
    grow_mb: f64,
    /// 1 回目を開いて閉じた後の増加（記録のみ）
    first_mb: f64,
    threads: (u32, u32),
    handles: (u32, u32),
}

/// IDE のスレッド総数が `want` に戻るまで最大 `ms`。最後に数えた値を返す（戻らなければ `want` と違う値）
fn wait_threads(pid: u32, want: u32, ms: u64) -> Result<u32, String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let n = crate::e2e_ops::thread_counts(pid)
            .ok_or("cannot count the IDE threads")?
            .total;
        if n == want || Instant::now() >= end {
            return Ok(n);
        }
        sleep(Duration::from_millis(100));
    }
}

/// IDE で専用ウィンドウを 10 回開いて閉じる。基準は 1 回も開く前
fn tm19(exe: &Path, tc: &Path, home: &str) -> Result<Churn, String> {
    let tm = launch(exe, tc, home, None)?;
    let cx = win_cx(exe, tc, home);
    let r = (|| {
        let pid = tm.ed.ide.pid;
        prime_terminal_menu(&tm)?;
        tm.ed.click_text(0, 4.0, Button::Left)?;
        sleep(Duration::from_secs(10));
        let mb0 = pws_max(&tm, 3_000);
        let th0 = crate::e2e_ops::thread_counts(pid)
            .ok_or("cannot count the IDE threads")?
            .total;
        let h0 = tm.ed.ide.handle_count().ok_or("handle count")?;
        let mut first = f64::NAN;
        for i in 0..TM19_CYCLES {
            let known = child_pids(pid);
            tm.menu(VK_W)?;
            let (wpid, hwnd) =
                wait_new_window(pid, &known, 10_000).map_err(|e| format!("cycle {i}: {e}"))?;
            let dw = adopt_ide(&cx, Ide::attach(wpid, hwnd)?, home)?;
            if !dw.finish() {
                return Err(format!(
                    "cycle {i}: the terminal window did not close cleanly"
                ));
            }
            if i == 0 {
                sleep(Duration::from_secs(5));
                first = pws_max(&tm, 2_000) - mb0;
            }
        }
        // スレッドが元の数に戻るのを待ってから測る
        let th1 = wait_threads(pid, th0, 5_000)?;
        sleep(Duration::from_secs(10));
        let mb1 = pws_max(&tm, 3_000);
        let h1 = tm.ed.ide.handle_count().ok_or("handle count")?;
        if !mb0.is_finite() || !mb1.is_finite() || mb0 <= 0.0 || mb1 <= 0.0 {
            return Err("the IDE's PWS could not be read".into());
        }
        Ok(Churn {
            grow_mb: mb1 - mb0,
            first_mb: first,
            threads: (th0, th1),
            handles: (h0, h1),
        })
    })();
    close(tm);
    r
}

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
    if want(a, "tm11") {
        match tm11(exe, &tc, &home) {
            Ok(pts) => {
                let per = per_added_max(&pts);
                let total = match (pts.first(), pts.last()) {
                    (Some(f), Some(l)) => l.1 - f.1,
                    _ => f64::NAN,
                };
                eprintln!(
                    "TM11 terminals: per added max {per:.2} MB, total for {} terminals {total:.2} MB",
                    pts.last().map_or(0, |p| p.0)
                );
                fields.push(format!("\"tm11_per_added_max_mb\":{}", json_num(per)));
                fields.push(format!("\"tm11_total_mb\":{}", json_num(total)));
                for (k, mb) in pts.iter().skip(1) {
                    fields.push(format!("\"tm11_d{k}_mb\":{}", json_num(mb - pts[0].1)));
                }
                pass &= pts.len() == 5 && tm11_ok(per, total);
            }
            Err(e) => fail("TM11", e, &mut pass),
        }
    }
    if want(a, "tm12") {
        match tm12(exe, &tc, &home, a.warm) {
            Ok(sw) => {
                let p = percentile(&sw.samples, 95);
                eprintln!(
                    "TM12 switch: samples {}/{} (failed {}), input p95 {p:?} ms",
                    sw.samples.len(),
                    sw.sent,
                    sw.failed
                );
                fields.push(format!("\"tab_switch_p95_ms\":{}", ms(p)));
                fields.push(format!("\"tab_switch_p50_ms\":{}", ms(median(&sw.samples))));
                fields.push(format!("\"tab_switch_samples\":{}", sw.samples.len()));
                fields.push(format!("\"tab_switch_failed\":{}", sw.failed));
                // 標本が届いていないものは、温めたかどうかに関わらず無効
                pass &= logged_enough(sw.samples.len(), sw.sent) && sw.failed == 0;
                if a.warm != Warm::None {
                    pass &= p.is_some_and(|v| v <= 16.7);
                }
            }
            Err(e) => fail("TM12", e, &mut pass),
        }
    }
    if want(a, "tm13") {
        match tm13(exe, &tc, &home) {
            Ok(b) => {
                let (pe, pt) = (percentile(&b.editor, 95), percentile(&b.term, 95));
                eprintln!(
                    "TM13 background flood: editor p95 {pe:?} ms ({} samples), terminal p95 {pt:?} ms ({} samples), hangs {} ({})",
                    b.editor.len(),
                    b.term.len(),
                    b.hangs,
                    b.detail
                );
                fields.push(format!("\"bg_editor_p95_ms\":{}", ms(pe)));
                fields.push(format!("\"bg_term_p95_ms\":{}", ms(pt)));
                fields.push(format!("\"bg_samples\":{}", b.editor.len() + b.term.len()));
                fields.push(format!("\"bg_hangs\":{}", b.hangs));
                pass &= b.hangs == 0
                    && pe.is_some_and(|v| v <= 100.0)
                    && pt.is_some_and(|v| v <= 100.0);
            }
            Err(e) => fail("TM13", e, &mut pass),
        }
    }
    if want(a, "tm14") {
        match tm14(exe, &tc, &home) {
            Ok(m) => {
                eprintln!(
                    "TM14 10 terminals idle {:.1} s: cpu {:.3}%, paints+notifies {}, timer fires {}",
                    m.wall_s, m.cpu, m.paints, m.timer_fires
                );
                fields.push(format!("\"idle10_cpu_pct\":{}", json_num(m.cpu)));
                fields.push(format!("\"idle10_paints\":{}", m.paints));
                fields.push(format!("\"idle10_timer_fires\":{}", m.timer_fires));
                pass &= tm14_ok(m.cpu, m.paints, m.timer_fires);
            }
            Err(e) => fail("TM14", e, &mut pass),
        }
    }
    if want(a, "tm15") {
        match tm15(exe, &tc, &home) {
            Ok((grow, remain)) => {
                eprintln!(
                    "TM15 second terminal: +{grow:.2} MB with 10,000 colored lines, {remain:+.2} MB left after closing"
                );
                fields.push(format!("\"second_term_mb\":{}", json_num(grow)));
                fields.push(format!("\"second_close_remain_mb\":{}", json_num(remain)));
                pass &= tm15_ok(grow, remain);
            }
            Err(e) => fail("TM15", e, &mut pass),
        }
    }
    if want(a, "tm16") {
        match tm16(exe, &tc, &home) {
            Ok(o) => {
                let (p, mx) = (median(&o.ready), percentile(&o.ready, 100));
                eprintln!(
                    "TM16 open: READY samples {}/{TM16_RUNS} (timeouts {}), median {p:?} ms, max {mx:?} ms; prompt (record only, upper bound) median {:?} ms over {}",
                    o.ready.len(),
                    o.timeouts,
                    median(&o.prompt),
                    o.prompt.len()
                );
                fields.push(format!("\"tm16_ready_p50_ms\":{}", ms(p)));
                fields.push(format!("\"tm16_ready_max_ms\":{}", ms(mx)));
                fields.push(format!("\"tm16_prompt_p50_ms\":{}", ms(median(&o.prompt))));
                fields.push(format!("\"tm16_samples\":{}", o.ready.len()));
                fields.push(format!("\"tm16_timeouts\":{}", o.timeouts));
                pass &= tm16_ok(&o.ready, TM16_RUNS);
            }
            Err(e) => fail("TM16", e, &mut pass),
        }
    }
    if want(a, "tm17") {
        match tm17(exe, &tc, &home) {
            Ok(m) => {
                eprintln!(
                    "TM17 terminal window idle {:.1} s: PWS {:.2} MB, cpu {:.3}%, paints+notifies {}, timer fires {}",
                    m.wall_s, m.pws_mb, m.cpu, m.paints, m.timer_fires
                );
                fields.push(format!("\"tm17_pws_mb\":{}", json_num(m.pws_mb)));
                fields.push(format!("\"tm17_cpu_pct\":{}", json_num(m.cpu)));
                fields.push(format!("\"tm17_paints\":{}", m.paints));
                fields.push(format!("\"tm17_timer_fires\":{}", m.timer_fires));
                pass &= tm17_ok(m.pws_mb, m.cpu, m.paints, m.timer_fires);
            }
            Err(e) => fail("TM17", e, &mut pass),
        }
    }
    if want(a, "tm18") {
        match tm18(exe, &tc, &home, a.warm) {
            Ok(e) => {
                let (pa, pb) = (percentile(&e.tool_side, 95), percentile(&e.ide_side, 95));
                eprintln!(
                    "TM18 terminal window echo: samples {}, A p95 {pa:?} ms (record only), B p95 {pb:?} ms",
                    e.tool_side.len()
                );
                fields.push(format!("\"tm18_echo_p95_ms\":{}", ms(pb)));
                fields.push(format!("\"tm18_echo_tool_p95_ms\":{}", ms(pa)));
                fields.push(format!("\"tm18_samples\":{}", e.tool_side.len()));
                pass &= tm18_ok(e.tool_side.len(), pb);
            }
            Err(e) => fail("TM18", e, &mut pass),
        }
    }
    if want(a, "tm19") {
        match tm19(exe, &tc, &home) {
            Ok(c) => {
                eprintln!(
                    "TM19 {TM19_CYCLES} windows opened and closed: IDE PWS {:+.2} MB (after the first {:+.2} MB), threads {} -> {}, handles {} -> {} (record only)",
                    c.grow_mb, c.first_mb, c.threads.0, c.threads.1, c.handles.0, c.handles.1
                );
                fields.push(format!("\"tm19_grow_mb\":{}", json_num(c.grow_mb)));
                fields.push(format!("\"tm19_first_mb\":{}", json_num(c.first_mb)));
                fields.push(format!("\"tm19_threads_before\":{}", c.threads.0));
                fields.push(format!("\"tm19_threads_after\":{}", c.threads.1));
                fields.push(format!("\"tm19_handles_before\":{}", c.handles.0));
                fields.push(format!("\"tm19_handles_after\":{}", c.handles.1));
                pass &= tm19_ok(c.grow_mb, c.threads.0, c.threads.1);
            }
            Err(e) => fail("TM19", e, &mut pass),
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
        let r = parse_args(&a(&["--only", "tm8,TM11,tm15"]))
            .unwrap()
            .unwrap();
        assert_eq!(r.only, vec!["tm8", "tm11", "tm15"]);
        assert!(want(&r, "tm11") && want(&r, "tm15") && !want(&r, "tm12"));
    }

    #[test]
    fn tm11_per_added_and_verdict() {
        // 1 つ目 20 MB。2 個で +0.4、3 個で +0.9、5 個で +2.0、10 個で +6.0
        let pts = [(1, 20.0), (2, 20.4), (3, 20.9), (5, 22.0), (10, 26.0)];
        let per = per_added_max(&pts);
        assert!((per - 0.6666).abs() < 0.01, "{per}");
        assert!(tm11_ok(per, 6.0));
        // 1 つあたりが 1 MB を超える
        assert!(!tm11_ok(per_added_max(&[(1, 20.0), (2, 21.2)]), 1.2));
        // 1 つあたりは小さくても、合計が 10 MB を超える
        assert!(!tm11_ok(0.9, 10.5));
        assert!(per_added_max(&[]).is_nan());
        assert!(!tm11_ok(f64::NAN, 1.0));
    }

    #[test]
    fn samples_must_arrive() {
        assert!(logged_enough(95, 100));
        assert!(!logged_enough(94, 100));
        assert!(!logged_enough(0, 0));
        // 内容が届き、後ろの出力が流れていて、標本が足りているときだけ有効
        assert!(bg_valid(true, true, [100, 60], [100, 60]));
        assert!(!bg_valid(false, true, [100, 60], [100, 60]));
        assert!(!bg_valid(true, false, [100, 60], [100, 60]));
        assert!(!bg_valid(true, true, [90, 60], [100, 60]));
        assert!(!bg_valid(true, true, [100, 0], [100, 60]));
    }

    #[test]
    fn idle_and_scrollback_verdicts() {
        assert!(tm14_ok(0.1, 0, 0));
        assert!(!tm14_ok(0.11, 0, 0));
        assert!(!tm14_ok(0.0, 1, 0));
        assert!(!tm14_ok(0.0, 0, 1));
        assert!(!tm14_ok(f64::NAN, 0, 0));
        assert!(tm15_ok(3.0, 0.5));
        assert!(!tm15_ok(3.01, 0.0));
        assert!(!tm15_ok(1.0, 0.51));
        assert!(!tm15_ok(f64::NAN, 0.0));
    }

    #[test]
    fn tm16_needs_all_samples_and_a_median_within_100_ms() {
        let ok = vec![60.0; 20];
        assert!(tm16_ok(&ok, 20));
        // タイムアウトの回を数えず 19 個しか無い → 不合格（値として数えない）
        assert!(!tm16_ok(&ok[..19], 20));
        assert!(!tm16_ok(&[], 20));
        assert!(!tm16_ok(&[], 0));
        // 中央値 100 ms は合格、超えれば不合格（平均ではなく中央値）
        let mut v = vec![100.0; 20];
        assert!(tm16_ok(&v, 20));
        for x in v.iter_mut().take(11) {
            *x = 100.5;
        }
        assert!(!tm16_ok(&v, 20));
        let mut w = vec![40.0; 20];
        w[0] = 900.0;
        assert!(tm16_ok(&w, 20));
        w[1] = f64::NAN;
        assert!(!tm16_ok(&w, 20));
    }

    #[test]
    fn tm17_thresholds_are_the_contract_values() {
        assert!(tm17_ok(5.0, 0.1, 0, 0));
        assert!(!tm17_ok(5.01, 0.0, 0, 0));
        assert!(!tm17_ok(2.0, 0.11, 0, 0));
        assert!(!tm17_ok(2.0, 0.0, 1, 0));
        assert!(!tm17_ok(2.0, 0.0, 0, 1));
        // PWS を読めなかった（0・NaN）は合格にならない
        assert!(!tm17_ok(0.0, 0.0, 0, 0));
        assert!(!tm17_ok(f64::NAN, 0.0, 0, 0));
        assert!(!tm17_ok(2.0, f64::NAN, 0, 0));
    }

    #[test]
    fn tm18_needs_samples_and_a_p95_within_16_7_ms() {
        assert!(tm18_ok(100, Some(16.7)));
        assert!(tm18_ok(95, Some(3.0)));
        assert!(!tm18_ok(94, Some(3.0)));
        assert!(!tm18_ok(0, None));
        assert!(!tm18_ok(100, None));
        assert!(!tm18_ok(100, Some(16.71)));
        assert!(!tm18_ok(100, Some(f64::NAN)));
    }

    #[test]
    fn tm19_needs_a_small_growth_and_the_same_thread_count() {
        assert!(tm19_ok(0.5, 7, 7));
        assert!(tm19_ok(-0.2, 7, 7));
        assert!(!tm19_ok(0.51, 7, 7));
        assert!(!tm19_ok(0.1, 7, 8));
        assert!(!tm19_ok(0.1, 8, 7));
        assert!(!tm19_ok(f64::NAN, 7, 7));
        // スレッドを数えられなかった（0）は合格にならない
        assert!(!tm19_ok(0.0, 0, 0));
    }
}
