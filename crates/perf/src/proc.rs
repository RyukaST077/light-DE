//! IDE プロセスの起動・計測・終了（perf-cli.md の startup / idle / e2e 共通部）。
//!
//! 名前付きイベント → `ULIDE_PERF_READY` → `CreateProcessW` → READY 待ち → ウィンドウ探索。

use std::ffi::{OsStr, OsString, c_void};
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::fixtures::AppDataDir;
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, PCWSTR};

/// IDE 側の環境変数名（platform-ui.md §7）
pub const READY_ENV: &str = "ULIDE_PERF_READY";
/// 入力ログの出力先（`READY_ENV` と両方あるときだけ IDE が書く：単位 #2）
pub const INPUT_LOG_ENV: &str = "ULIDE_PERF_INPUT_LOG";
/// 描き直しの記録（`PaintRecord`）の出力先（`READY_ENV` と両方あるときだけ IDE が書く：単位 #16）
pub const PAINT_LOG_ENV: &str = "ULIDE_PERF_PAINT_LOG";
/// IDE のメインウィンドウのクラス名
pub const MAIN_CLASS: &str = "ULIDE.Main";
/// READY を待つ上限
pub const READY_TIMEOUT_MS: u32 = 10_000;
/// 終了を待つ上限
pub const EXIT_TIMEOUT_MS: u32 = 5_000;

pub fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

pub fn qpc_freq() -> i64 {
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    f.max(1)
}

/// QPC の差（カウント）をミリ秒へ
pub fn qpc_ms(from: i64, to: i64) -> f64 {
    (to - from) as f64 * 1000.0 / qpc_freq() as f64
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(once(0)).collect()
}

/// 継承した環境に `name=value` を足した環境ブロック（UTF-16、各項目 NUL 終端、全体を NUL で終える。同名の既存の変数は置き換える）
pub fn env_block_multi(
    vars: impl Iterator<Item = (OsString, OsString)>,
    extras: &[(&str, &str)],
) -> Vec<u16> {
    let mut v: Vec<(OsString, OsString)> = vars
        .filter(|(k, _)| !extras.iter().any(|e| k.eq_ignore_ascii_case(e.0)))
        .collect();
    for e in extras {
        v.push((OsString::from(e.0), OsString::from(e.1)));
    }
    v.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut out = Vec::new();
    for (k, val) in v {
        out.extend(k.encode_wide());
        out.push(b'=' as u16);
        out.extend(val.encode_wide());
        out.push(0);
    }
    out.push(0);
    out
}

pub struct Ide {
    process: HANDLE,
    event: HANDLE,
    /// `<READY>.opened`（単位 #3：`ULIDE_PERF_OPEN` の文書が置き換わって描画されたとき IDE が立てる。常に作る）
    opened: HANDLE,
    pub pid: u32,
    /// メインウィンドウ（見つからなければ NULL）
    pub hwnd: HWND,
    /// t1 − t0（ms）
    pub ready_ms: f64,
    /// READY を受け取った時刻（QPC）
    pub ready_qpc: i64,
    /// この IDE 専用の `LOCALAPPDATA`（呼び出し側が渡さなかったとき）。最後のフィールドなので `Ide::drop`（終了・ハンドル閉じ）の後に消える
    _appdata: Option<AppDataDir>,
}

/// 子プロセスに渡す、利用者の AppData の代わりの環境変数名
pub const LOCALAPPDATA_ENV: &str = "LOCALAPPDATA";

/// 呼び出し側が `LOCALAPPDATA` を渡しているか（名前は大文字小文字を区別しない）
fn has_localappdata(extra_env: &[(&str, &str)]) -> bool {
    extra_env
        .iter()
        .any(|e| e.0.eq_ignore_ascii_case(LOCALAPPDATA_ENV))
}

#[derive(Debug, Clone)]
pub struct TopWindow {
    pub hwnd: HWND,
    pub class: String,
    pub visible: bool,
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// 起動して READY を待ち、ウィンドウを探す。READY が来なければ Err（プロセスは終了させる）
pub fn launch(exe: &Path) -> Result<Ide, String> {
    launch_with_env(exe, &[])
}

/// `launch` に環境変数を足す（`ULIDE_PERF_INPUT_LOG` など）
pub fn launch_with_env(exe: &Path, extra_env: &[(&str, &str)]) -> Result<Ide, String> {
    launch_opts(exe, extra_env, true)
}

/// `launch_with_env`。`find_window` が false なら READY の直後に返す（ウィンドウ探索の待ちを挟まない：READY → `.opened` の
/// 測定用。後で `Ide::find_window` を呼ぶ）
pub fn launch_opts(
    exe: &Path,
    extra_env: &[(&str, &str)],
    find_window: bool,
) -> Result<Ide, String> {
    if !exe.exists() {
        return Err(format!("exe not found: {}", exe.display()));
    }
    launch_cmdline_opts(&format!("\"{}\"", exe.display()), extra_env, find_window)
}

#[cfg(test)]
fn launch_cmdline(cmdline: &str, extra_env: &[(&str, &str)]) -> Result<Ide, String> {
    launch_cmdline_opts(cmdline, extra_env, true)
}

fn launch_cmdline_opts(
    cmdline: &str,
    extra_env: &[(&str, &str)],
    find_window: bool,
) -> Result<Ide, String> {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("ulide-perf-{}-{}", std::process::id(), n);
    let name_w = wide(OsStr::new(&name));
    let event = unsafe { CreateEventW(None, true, false, PCWSTR(name_w.as_ptr())) }
        .map_err(|e| format!("CreateEventW: {e}"))?;
    let opened_w = wide(OsStr::new(&opened_event_name(&name)));
    let opened = match unsafe { CreateEventW(None, true, false, PCWSTR(opened_w.as_ptr())) } {
        Ok(h) => h,
        Err(e) => {
            unsafe {
                let _ = CloseHandle(event);
            }
            return Err(format!("CreateEventW(opened): {e}"));
        }
    };

    // 呼び出し側が `LOCALAPPDATA` を渡さなければ、この IDE 専用の使い捨てフォルダを子プロセスにだけ渡す
    // （利用者の本物の `%LOCALAPPDATA%\UltraLightIDE` に触れない。`Ide` の Drop の後に消える）
    let appdata = if has_localappdata(extra_env) {
        None
    } else {
        match AppDataDir::create() {
            Ok(d) => Some(d),
            Err(e) => {
                unsafe {
                    let _ = CloseHandle(event);
                    let _ = CloseHandle(opened);
                }
                return Err(e);
            }
        }
    };
    let mut extras: Vec<(&str, &str)> = vec![(READY_ENV, &name)];
    if let Some(d) = &appdata {
        extras.push((LOCALAPPDATA_ENV, d.path_str()));
    }
    extras.extend_from_slice(extra_env);
    let env = env_block_multi(std::env::vars_os(), &extras);
    let mut cmdline = wide(OsStr::new(cmdline));
    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();

    let t0 = qpc();
    let created = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(windows_core::PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT,
            Some(env.as_ptr() as *const c_void),
            PCWSTR::null(),
            &si,
            &mut pi,
        )
    };
    if let Err(e) = created {
        unsafe {
            let _ = CloseHandle(event);
            let _ = CloseHandle(opened);
        }
        return Err(format!("CreateProcessW: {e}"));
    }
    unsafe {
        let _ = CloseHandle(pi.hThread);
    }
    let mut ide = Ide {
        process: pi.hProcess,
        event,
        opened,
        pid: pi.dwProcessId,
        hwnd: HWND::default(),
        ready_ms: 0.0,
        ready_qpc: 0,
        _appdata: appdata,
    };

    // イベントとプロセスの終了のどちらか早い方（クラッシュなら即座に失敗にする）
    let r = unsafe { WaitForMultipleObjects(&[ide.event, ide.process], false, READY_TIMEOUT_MS) };
    let t1 = qpc();
    if r != WAIT_OBJECT_0 {
        let why = if r == WAIT_TIMEOUT {
            "READY timeout"
        } else {
            "process exited before READY"
        };
        return Err(why.to_string()); // Drop が後始末
    }
    ide.ready_ms = qpc_ms(t0, t1);
    ide.ready_qpc = t1;
    if find_window {
        ide.find_window(Duration::from_secs(3), Duration::from_millis(50));
    }
    Ok(ide)
}

/// `<READY>.opened` のイベント名（IDE が `OpenEventW` で開いて立てる：platform-win32 の perf.rs と同じ規則）
pub fn opened_event_name(ready: &str) -> String {
    format!("{ready}.opened")
}

struct EnumCtx {
    pid: u32,
    out: Vec<TopWindow>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lp.0 as *mut EnumCtx) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == ctx.pid {
        let mut buf = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
        ctx.out.push(TopWindow {
            hwnd,
            class: String::from_utf16_lossy(&buf[..n]),
            visible: unsafe { IsWindowVisible(hwnd) }.as_bool(),
        });
    }
    TRUE
}

impl Ide {
    /// メインウィンドウを探す（`poll` 間隔で最大 `within`）。見つかれば `hwnd` に入れて true
    pub fn find_window(&mut self, within: Duration, poll: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            if let Some(w) = self
                .windows()
                .into_iter()
                .find(|w| w.class == MAIN_CLASS && w.visible)
            {
                self.hwnd = w.hwnd;
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(poll);
        }
    }

    /// IDE のプロセスのハンドル（affinity・GDI オブジェクト数の取得用。閉じない）
    pub fn process_handle(&self) -> HANDLE {
        self.process
    }

    /// READY のイベントを未発信に戻す（020：専用ウィンドウが立てる READY を測るため。IDE が起動時に立てたものを消す）
    pub fn reset_ready(&self) {
        unsafe {
            let _ = ResetEvent(self.event);
        }
    }

    /// READY が立つのを待つ（プロセスが先に終了したら諦める）。立った時刻（QPC）、タイムアウト・終了なら None
    pub fn wait_ready(&self, ms: u32) -> Option<i64> {
        let r = unsafe { WaitForMultipleObjects(&[self.event, self.process], false, ms) };
        let t = qpc();
        (r == WAIT_OBJECT_0).then_some(t)
    }

    /// プロセスのハンドル数（TM19 の記録用）
    pub fn handle_count(&self) -> Option<u32> {
        let mut n = 0u32;
        // SAFETY: 自分が持つプロセスのハンドルと、書き込み先のローカル変数
        unsafe { GetProcessHandleCount(self.process, &mut n) }.ok()?;
        Some(n)
    }

    /// 他のプロセスが起動した `pid` を、この道具の対象にする（020：IDE が開いた専用ウィンドウ）。ハンドルを持つので、
    /// `Drop` が終わらせるのは記録した PID だけ（名前では終わらせない。PID の使い回しも起きない）。READY は持たない
    pub fn attach(pid: u32, hwnd: HWND) -> Result<Ide, String> {
        let access = PROCESS_SYNCHRONIZE
            | PROCESS_TERMINATE
            | PROCESS_QUERY_INFORMATION
            | PROCESS_SET_INFORMATION;
        // SAFETY: 値だけの引数。得たハンドルは `Ide` が閉じる
        let process = unsafe { OpenProcess(access, false, pid) }
            .map_err(|e| format!("OpenProcess({pid}): {e}"))?;
        Ok(Ide {
            process,
            event: HANDLE::default(),
            opened: HANDLE::default(),
            pid,
            hwnd,
            ready_ms: 0.0,
            ready_qpc: 0,
            _appdata: None,
        })
    }

    /// `.opened` が立っているか
    pub fn opened_signaled(&self) -> bool {
        unsafe { WaitForSingleObject(self.opened, 0) == WAIT_OBJECT_0 }
    }

    /// `.opened` を待つ（プロセスが先に終了したら諦める）。立った時刻（QPC）、タイムアウト・終了なら None
    pub fn wait_opened(&self, ms: u32) -> Option<i64> {
        let r = unsafe { WaitForMultipleObjects(&[self.opened, self.process], false, ms) };
        let t = qpc();
        (r == WAIT_OBJECT_0).then_some(t)
    }

    /// この IDE のトップレベルウィンドウ（メニューのポップアップ `#32768` を含む）
    pub fn windows(&self) -> Vec<TopWindow> {
        let mut ctx = EnumCtx {
            pid: self.pid,
            out: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut EnumCtx as isize));
        }
        ctx.out
    }

    /// 表示中のトップレベルウィンドウの数
    pub fn visible_window_count(&self) -> usize {
        self.windows().iter().filter(|w| w.visible).count()
    }

    /// （PrivateWorkingSetSize, PrivateUsage）バイト
    pub fn memory(&self) -> Option<(u64, u64)> {
        let mut c = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
            ..Default::default()
        };
        unsafe {
            GetProcessMemoryInfo(
                self.process,
                &mut c as *mut PROCESS_MEMORY_COUNTERS_EX2 as *mut PROCESS_MEMORY_COUNTERS,
                c.cb,
            )
            .ok()?;
        }
        Some((c.PrivateWorkingSetSize as u64, c.PrivateUsage as u64))
    }

    /// カーネル＋ユーザー CPU 時間（100 ns 単位）
    pub fn cpu_100ns(&self) -> Option<u64> {
        let (mut c, mut e, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe {
            GetProcessTimes(self.process, &mut c, &mut e, &mut k, &mut u).ok()?;
        }
        let f = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Some(f(k) + f(u))
    }

    /// IDE のプロセスの CPU サイクル（`QueryProcessCycleTime`。GetProcessTimes の 15.6 ms の刻みが無い）
    pub fn cycles(&self) -> Option<u64> {
        let mut c = 0u64;
        unsafe {
            windows::Win32::System::WindowsProgramming::QueryProcessCycleTime(self.process, &mut c)
                .ok()?;
        }
        Some(c)
    }

    /// 子プロセス（親 PID が IDE）の数
    pub fn children(&self) -> u32 {
        count_children(self.pid)
    }

    /// プロセスが終了するのを待つ。終了していれば true
    pub fn wait_exit(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.process, ms) == WAIT_OBJECT_0 }
    }

    /// 終了コード（まだ動いていれば None。単位 #11 の E232：UI スレッドのパニックでプロセスが 0 以外で終わる確認）
    pub fn exit_code(&self) -> Option<u32> {
        const STILL_ACTIVE: u32 = 259;
        let mut code = 0u32;
        // SAFETY: 自分が持つプロセスのハンドルと、書き込み先のローカル変数
        unsafe { GetExitCodeProcess(self.process, &mut code) }.ok()?;
        (code != STILL_ACTIVE).then_some(code)
    }

    /// `WM_CLOSE` を送り、最大 5 秒待ち、終了しなければ `TerminateProcess`。自力で終了したら true。
    /// 単位 #14 から、未保存のタブ・実行中のコマンドがあると終了の確認（C-001・C-002 の TaskDialog）が出るので、
    /// IDE の TaskDialog があれば「保存せずに終了(N)」→「終了する(E)」の順に答える（測定の後始末なので内容は残さない）。
    pub fn close(&mut self) -> bool {
        if self.hwnd.0.is_null() {
            self.terminate();
            return false;
        }
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let end = Instant::now() + Duration::from_millis(u64::from(EXIT_TIMEOUT_MS));
        let answers = [
            crate::dialog::Answer::Alt(windows::Win32::UI::Input::KeyboardAndMouse::VK_N),
            crate::dialog::Answer::Alt(windows::Win32::UI::Input::KeyboardAndMouse::VK_E),
        ];
        let mut next = 0usize;
        while Instant::now() < end {
            if self.wait_exit(300) {
                return true;
            }
            if crate::dialog::task_dialog(self).is_some() {
                answers[next % answers.len()].send(self);
                next += 1;
            }
        }
        self.terminate();
        false
    }

    pub fn terminate(&self) {
        unsafe {
            if WaitForSingleObject(self.process, 0) != WAIT_OBJECT_0 {
                let _ = TerminateProcess(self.process, 1);
                let _ = WaitForSingleObject(self.process, 2000);
            }
        }
    }
}

impl Drop for Ide {
    fn drop(&mut self) {
        self.terminate();
        unsafe {
            let _ = CloseHandle(self.process);
            let _ = CloseHandle(self.event);
            let _ = CloseHandle(self.opened);
        }
    }
}

struct MainCtx {
    out: Vec<(u32, HWND, bool)>,
}

unsafe extern "system" fn main_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lp.0 as *mut MainCtx) };
    let mut buf = [0u16; 32];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    if String::from_utf16_lossy(&buf[..n]) == MAIN_CLASS {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        ctx.out
            .push((pid, hwnd, unsafe { IsWindowVisible(hwnd) }.as_bool()));
    }
    TRUE
}

/// クラス `ULIDE.Main` を持つすべてのトップレベルウィンドウ：（PID、ウィンドウ、表示中か）
pub fn main_windows() -> Vec<(u32, HWND, bool)> {
    let mut ctx = MainCtx { out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(main_cb), LPARAM(&mut ctx as *mut MainCtx as isize));
    }
    ctx.out
}

/// 親プロセスが `parent` のプロセスが持つ `ULIDE.Main` のウィンドウ（020：IDE の子の専用ウィンドウ）
pub fn child_main_windows(parent: u32) -> Vec<(u32, HWND, bool)> {
    let procs = list_processes();
    main_windows()
        .into_iter()
        .filter(|(pid, _, _)| {
            procs
                .iter()
                .any(|(p, pp, _)| p == pid && *pp == parent && *p != parent)
        })
        .collect()
}

/// `known`（すでに見つけた PID）に無い、表示中のウィンドウ。無ければ None
pub fn pick_new(known: &[u32], wins: &[(u32, HWND, bool)]) -> Option<(u32, HWND)> {
    wins.iter()
        .find(|(pid, _, visible)| *visible && !known.contains(pid))
        .map(|(pid, hwnd, _)| (*pid, *hwnd))
}

/// 専用ウィンドウを直接起動するコマンドライン：`"<exe>" --terminal-window "<フォルダ>"`。
/// 末尾の `\` は閉じの `"` を打ち消すので 2 倍にする（platform-win32 の `launcher` と同じ規則）
pub fn term_window_cmdline(exe: &Path, dir: &str) -> String {
    let trailing = dir.chars().rev().take_while(|&c| c == '\\').count();
    format!(
        "\"{}\" --terminal-window \"{dir}{}\"",
        exe.display(),
        "\\".repeat(trailing)
    )
}

/// 専用ウィンドウを引数つきで直接起動し、READY を待つ（020 R-10：入力ログ・描画ログを使う測定は、IDE と
/// 専用ウィンドウが同じファイルを壊し合うので、こちらで起動する）。環境変数は `launch_with_env` と同じ規則
pub fn launch_term_window(
    exe: &Path,
    dir: &str,
    extra_env: &[(&str, &str)],
) -> Result<Ide, String> {
    if !exe.exists() {
        return Err(format!("exe not found: {}", exe.display()));
    }
    launch_cmdline_opts(&term_window_cmdline(exe, dir), extra_env, true)
}

/// 実行中のプロセスの一覧：(PID, 親 PID, 実行ファイル名)
pub fn list_processes() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(e.szExeFile.len());
                out.push((
                    e.th32ProcessID,
                    e.th32ParentProcessID,
                    String::from_utf16_lossy(&e.szExeFile[..n]),
                ));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub fn count_children(parent: u32) -> u32 {
    let mut n = 0;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 0;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                if e.th32ParentProcessID == parent && e.th32ProcessID != parent {
                    n += 1;
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// GitHub Actions の低コア数ランナーで 3 本の `powershell.exe` コールド起動が同時競合して
    /// `READY_TIMEOUT_MS`（10 秒）を超えるのを防ぐテスト専用直列化ロック。
    static PS_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// IDE の代わりに PowerShell で READY・計測・終了の経路を通す（ウィンドウは無いので hwnd は NULL）
    #[test]
    fn launch_ready_measure_close() {
        let _guard = PS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cmd = "powershell -NoProfile -Command \"$e=[Threading.EventWaitHandle]::OpenExisting($env:ULIDE_PERF_READY); $e.Set(); Start-Sleep 20\"";
        let mut ide = launch_cmdline(cmd, &[]).expect("READY");
        assert!(ide.ready_ms > 0.0 && ide.ready_ms < f64::from(READY_TIMEOUT_MS));
        assert!(ide.hwnd.0.is_null());
        let (pws, commit) = ide.memory().expect("memory");
        assert!(pws > 0 && commit >= pws / 2);
        assert!(ide.cpu_100ns().is_some());
        assert_eq!(ide.children(), 0);
        assert!(!ide.close()); // ウィンドウが無いので強制終了になる
        assert!(ide.wait_exit(1000));
    }

    /// 子プロセスが見た `LOCALAPPDATA` を `out` へ書いて READY を立てる PowerShell
    fn dump_cmd(out: &Path) -> String {
        format!(
            "powershell -NoProfile -Command \"[IO.File]::WriteAllText('{}', $env:LOCALAPPDATA); $e=[Threading.EventWaitHandle]::OpenExisting($env:ULIDE_PERF_READY); $e.Set(); Start-Sleep 20\"",
            out.display()
        )
    }

    #[test]
    fn localappdata_injected_when_absent_and_removed_after_drop() {
        let _guard = PS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let out = std::env::temp_dir().join(format!("ulide-perf-la-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let real = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let ide = launch_cmdline(&dump_cmd(&out), &[]).expect("READY");
        let seen = std::fs::read_to_string(&out).unwrap();
        let dir = std::path::PathBuf::from(&seen);
        assert_ne!(seen, real);
        assert!(dir.is_dir());
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("appdata-")
        );
        drop(ide);
        assert!(!dir.exists());
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn localappdata_not_overridden_when_given() {
        let _guard = PS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let out = std::env::temp_dir().join(format!("ulide-perf-lb-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let area = crate::fixtures::DataArea::new().unwrap();
        let ide = launch_cmdline(&dump_cmd(&out), &[area.env()]).expect("READY");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), area.path_str());
        drop(ide);
        assert!(
            area.path().exists(),
            "caller-owned area must survive Ide drop"
        );
        assert!(has_localappdata(&[("localappdata", "x")]));
        assert!(!has_localappdata(&[("A", "x")]));
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn term_window_cmdline_quotes_and_doubles_trailing_backslashes() {
        let exe = Path::new(r"C:\a b\ulide.exe");
        assert_eq!(
            term_window_cmdline(exe, r"C:\work dir"),
            r#""C:\a b\ulide.exe" --terminal-window "C:\work dir""#
        );
        // 末尾の `\` は 2 倍にする（OS の分解で元に戻る）
        assert_eq!(
            term_window_cmdline(exe, r"C:\"),
            r#""C:\a b\ulide.exe" --terminal-window "C:\\""#
        );
    }

    #[test]
    fn pick_new_skips_known_and_hidden() {
        let h = HWND::default();
        let wins = [(10, h, true), (20, h, false), (30, h, true)];
        assert_eq!(pick_new(&[], &wins).map(|x| x.0), Some(10));
        assert_eq!(pick_new(&[10], &wins).map(|x| x.0), Some(30));
        assert_eq!(pick_new(&[10, 30], &wins), None);
        assert_eq!(pick_new(&[], &[]), None);
    }

    #[test]
    fn env_block_adds_and_terminates() {
        let vars = vec![
            (OsString::from("Path"), OsString::from("C:\\x")),
            (OsString::from("ulide_perf_ready"), OsString::from("stale")),
        ];
        let b = env_block_multi(vars.into_iter(), &[(READY_ENV, "evt-1")]);
        assert_eq!(&b[b.len() - 2..], &[0, 0]);
        let s = String::from_utf16(&b[..b.len() - 1]).unwrap();
        let items: Vec<&str> = s.split('\0').filter(|x| !x.is_empty()).collect();
        assert_eq!(items, vec!["Path=C:\\x", "ULIDE_PERF_READY=evt-1"]);
    }

    #[test]
    fn env_block_multi_adds_several() {
        let vars = vec![(OsString::from("A"), OsString::from("1"))];
        let log = (INPUT_LOG_ENV, r"C:\x\l.json");
        let b = env_block_multi(vars.into_iter(), &[log, (READY_ENV, "e")]);
        let s = String::from_utf16(&b[..b.len() - 1]).unwrap();
        let items: Vec<&str> = s.split('\0').filter(|x| !x.is_empty()).collect();
        assert_eq!(
            items,
            vec![
                "A=1",
                r"ULIDE_PERF_INPUT_LOG=C:\x\l.json",
                "ULIDE_PERF_READY=e"
            ]
        );
    }
}
