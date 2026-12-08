//! 疑似コンソール（ConPTY）の Win32 実装（単位 #12：M-026、IF-001、contracts/platform-pty.md §2、research R-01・R-04・R-06）。
//!
//! スレッドは 2 本だけ、ターミナルが開いている間だけ作る。
//! - 制御スレッド（`ulide-pty-ctl`）：シェルの起動、入力の書き込み、大きさの変更のまとめ、終了の検知、閉じる手順。
//! - 読み取りスレッド（`ulide-pty-read`）：出力パイプを同期の `ReadFile` で読んで `PtySink::output` へ渡す。
//!
//! どちらも何もしていない間は OS の待ちで止まる（ポーリング・タイマーなし：P12）。
//! シェルの入出力・パスはログ・デバッグ出力に出さない（FR-040）。

use std::collections::VecDeque;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ulide_platform::pty::{EndReason, Pty, PtyControl, PtyEnd, PtySink, PtySpec, SpawnInfo};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
    SetConsoleCtrlHandler,
};
use windows::Win32::System::IO::CancelSynchronousIo;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateEventW, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, SetEvent, TerminateProcess, UpdateProcThreadAttribute,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows_core::{PCWSTR, PWSTR};

use crate::error::win32_code;
use crate::job::Job;

const THREAD_STACK: usize = 64 * 1024;
const READ_CHUNK: usize = 64 * 1024;
const WRITE_CHUNK: usize = 4 * 1024;
/// 大きさの変更を OS へ渡すまでの落ち着き時間（R-06、P5）。
const RESIZE_QUIET: Duration = Duration::from_millis(50);
/// 閉じる要求からシェルの終了を待つ最大（BRL-015 2）。
const CLOSE_WAIT_MS: u32 = 3_000;
/// 読み取りスレッドの終了を待つ最大（ClosePseudoConsole の後はパイプが閉じるので通常は即）。
const READER_WAIT_MS: u32 = 2_000;
const MIN_COLS: u16 = 20;
const MIN_ROWS: u16 = 2;

const READER_RUNNING: u8 = 0;
/// EOF（`ERROR_BROKEN_PIPE`・0 バイト）。
const READER_EOF: u8 = 1;
const READER_ERROR: u8 = 2;
const READER_PANIC: u8 = 3;

type SharedSink = Arc<Mutex<Box<dyn PtySink>>>;

fn internal(code: u32) -> PlatformError {
    PlatformError::new(ErrorKind::Internal, code, None)
}

fn spawn_failure(code: u32) -> PlatformError {
    PlatformError::new(ErrorKind::Spawn, code, None)
}

fn handle_of(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}

fn owned(h: HANDLE) -> OwnedHandle {
    // SAFETY: 呼び出し側は、いま作られた一意のハンドルだけを渡す。
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // sink のパニックで毒になっても、片付けと ended のために取り直す（P11）。
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn new_event(manual_reset: bool) -> Result<OwnedHandle, PlatformError> {
    // SAFETY: 名前なし・既定のセキュリティのイベントを作るだけ。
    unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) }
        .map(owned)
        .map_err(|e| internal(e.code().0 as u32))
}

fn set_event(h: &OwnedHandle) {
    // SAFETY: 有効なイベントのハンドル。
    let _ = unsafe { SetEvent(handle_of(h)) };
}

fn wait_signaled(h: &OwnedHandle, ms: u32) -> bool {
    // SAFETY: 有効なハンドル。
    unsafe { WaitForSingleObject(handle_of(h), ms) == WAIT_OBJECT_0 }
}

fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (
        cols.clamp(MIN_COLS, i16::MAX as u16),
        rows.clamp(MIN_ROWS, i16::MAX as u16),
    )
}

// ---------------------------------------------------------------------------
// シェルのパスの解決（IF-001 §3.1、M-026 §4.1）

fn system_dir() -> Option<PathBuf> {
    let mut buf = [0u16; 260];
    // SAFETY: バッファは呼び出しの間生きている。
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .or_else(system_dir)
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

fn not_found() -> PlatformError {
    spawn_failure(ERROR_FILE_NOT_FOUND.0)
}

/// 本体。`sys_dir`・`path_var`・`exists` を差し替えて試験できる。
fn resolve_in(
    shell: &str,
    sys_dir: Option<PathBuf>,
    path_var: Option<std::ffi::OsString>,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, PlatformError> {
    let given = Path::new(shell);
    // 拡張子が無ければ .exe を補う。
    let file_name = if given.extension().is_none() {
        format!("{shell}.exe")
    } else {
        shell.to_string()
    };
    if given.is_absolute() {
        if exists(given) {
            return Ok(given.to_path_buf());
        }
        let with_ext = PathBuf::from(&file_name);
        return if exists(&with_ext) {
            Ok(with_ext)
        } else {
            Err(not_found())
        };
    }
    if shell.is_empty() {
        return Err(not_found());
    }
    // システムのフォルダ → PATH の絶対パスの要素。カレント・作業フォルダからは探さない。
    let mut dirs: Vec<PathBuf> = sys_dir.into_iter().collect();
    if let Some(p) = path_var {
        dirs.extend(
            std::env::split_paths(&p).filter(|d| !d.as_os_str().is_empty() && d.is_absolute()),
        );
    }
    dirs.iter()
        .map(|d| d.join(&file_name))
        .find(|c| exists(c))
        .ok_or_else(not_found)
}

pub(crate) fn resolve_shell(shell: &str) -> Result<PathBuf, PlatformError> {
    resolve_in(
        shell,
        system_dir(),
        std::env::var_os("PATH"),
        &|p: &Path| p.is_file(),
    )
}

// ---------------------------------------------------------------------------
// 起動

/// 疑似コンソールのハンドル。落とすと `ClosePseudoConsole`（シェルへ `CTRL_CLOSE_EVENT`）。
struct Hpc(HPCON);

impl Drop for Hpc {
    fn drop(&mut self) {
        // SAFETY: `CreatePseudoConsole` が返したハンドルを 1 回だけ閉じる。
        unsafe { ClosePseudoConsole(self.0) };
    }
}

struct Launched {
    hpc: Hpc,
    process: OwnedHandle,
    pid: u32,
    in_w: OwnedHandle,
    out_r: OwnedHandle,
}

fn create_pipe() -> Result<(OwnedHandle, OwnedHandle), PlatformError> {
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    // SAFETY: 出力先は有効なローカル変数。セキュリティ属性なし＝継承しない。
    unsafe { CreatePipe(&mut r, &mut w, None, 0) }.map_err(|e| internal(e.code().0 as u32))?;
    Ok((owned(r), owned(w)))
}

/// パイプ・疑似コンソール・プロセスを作り、ジョブ（外側 → 内側の順：R-01）に入れてから動かす（IF-001 §3.1 の手順 1〜5）。
/// 失敗したときは作ったものをすべて閉じる（途中のものは RAII で落ちる）。
fn launch(
    path: &Path,
    cwd: &Path,
    cols: u16,
    rows: u16,
    outer: &Job,
    inner: &Job,
) -> Result<Launched, PlatformError> {
    let (in_r, in_w) = create_pipe()?;
    let (out_r, out_w) = create_pipe()?;
    let size = COORD {
        X: cols as i16,
        Y: rows as i16,
    };
    // SAFETY: パイプのハンドルは有効。疑似コンソールが内部で複製する。
    let hpc = unsafe { CreatePseudoConsole(size, handle_of(&in_r), handle_of(&out_w), 0) }
        .map(Hpc)
        .map_err(|e| internal(e.code().0 as u32))?;

    let app: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut cmdline: Vec<u16> = std::iter::once(b'"' as u16)
        .chain(path.as_os_str().encode_wide())
        .chain([b'"' as u16, 0])
        .collect();
    let dir: Vec<u16> = cwd.as_os_str().encode_wide().chain([0]).collect();

    // SAFETY: 属性リストのバッファ・各ワイド文字列・`si` は CreateProcessW の呼び出しの間生きている。
    let pi = unsafe {
        let mut bytes = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut bytes);
        // ポインタ幅に揃えたバッファ。
        let mut attr_buf = vec![0usize; bytes.div_ceil(size_of::<usize>()).max(1)];
        let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut c_void);
        let created = (|| -> windows_core::Result<PROCESS_INFORMATION> {
            InitializeProcThreadAttributeList(Some(attrs), 1, None, &mut bytes)?;
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(hpc.0.0 as *const c_void),
                size_of::<HPCON>(),
                None,
                None,
            )?;
            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // 標準ハンドルを空で明示する（R-02）。指定しないと IDE 自身の標準ハンドルがシェルに引き継がれ、
            // 出力が疑似コンソールではなくそちらへ出る（Phase 0 第 5 回で確認、FR-006）。
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.lpAttributeList = attrs;
            let mut pi = PROCESS_INFORMATION::default();
            // 「Ctrl+C を無視する」の印は子へ引き継がれる。IDE が印つきで起動された（ランチャー・
            // CREATE_NEW_PROCESS_GROUP）ときもシェルで Ctrl+C が効くように、作る前に外す（US4-9、E263）。
            let _ = SetConsoleCtrlHandler(None, false);
            CreateProcessW(
                PCWSTR(app.as_ptr()),
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                None,
                PCWSTR(dir.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )?;
            Ok(pi)
        })();
        DeleteProcThreadAttributeList(attrs);
        created.map_err(|e| spawn_failure(win32_code(e.code().0 as u32)))?
    };
    let process = owned(pi.hProcess);
    let thread = owned(pi.hThread);

    // シェルが子プロセスを作る前にジョブへ入れてから動かす（ADR-008）。入れ子：外側 → 内側（R-01）。
    let started = outer
        .assign(handle_of(&process))
        .and_then(|()| inner.assign(handle_of(&process)))
        .and_then(|()| {
            // SAFETY: 作ったばかりの停止中のスレッド。
            if unsafe { ResumeThread(handle_of(&thread)) } == u32::MAX {
                Err(internal(0))
            } else {
                Ok(())
            }
        });
    if let Err(e) = started {
        // どの段で失敗しても、停止中のシェルを残さない（動かす前なので子孫はいない）。
        // SAFETY: 有効なプロセスのハンドル。
        let _ = unsafe { TerminateProcess(handle_of(&process), 1) };
        return Err(e);
    }
    drop(thread);
    // 疑似コンソール側に渡した端は IDE 側で閉じる（conhost が持つ）。
    drop(in_r);
    drop(out_w);
    Ok(Launched {
        hpc,
        process,
        pid: pi.dwProcessId,
        in_w,
        out_r,
    })
}

// ---------------------------------------------------------------------------
// 共有の状態

struct PendingResize {
    cols: u16,
    rows: u16,
    at: Instant,
}

/// UI 側の取っ手・制御スレッド・読み取りスレッドで共有する状態。
struct Shared {
    queue: Mutex<VecDeque<Vec<u8>>>,
    /// 自動リセット：入力・大きさの変更の合図。
    ev_input: OwnedHandle,
    /// 手動リセット：閉じる合図。
    ev_close: OwnedHandle,
    /// 手動リセット：読み取りスレッドが終わった合図。
    ev_reader: OwnedHandle,
    /// 手動リセット：`ended`（または起動の失敗）の後に立つ。
    done: OwnedHandle,
    resize: Mutex<Option<PendingResize>>,
    /// 外側（ウィンドウ）のジョブ。全セッションで共有（`KILL_ON_JOB_CLOSE`）。
    window_job: Arc<OnceLock<Job>>,
    /// 内側（セッション）のジョブ。制限なし。数える・名前を取る・強制終了するのはこちらだけ（R-01）。
    job: OnceLock<Job>,
    shell_pid: AtomicU32,
    /// `ended` の前に立つ。以後の `write` は捨てる（P4）。
    finished: AtomicBool,
    /// 制御スレッドが `WriteFile` の中にいる間（`close` が `CancelSynchronousIo` で起こす）。
    writing: AtomicBool,
    close_wait_ms: AtomicU32,
    reader_state: AtomicU8,
    /// `ResizePseudoConsole` を呼んだ回数（PW09）。
    resize_calls: AtomicU32,
    /// 最後に OS へ渡した大きさ（cols << 16 | rows）。
    last_resize: AtomicU32,
    #[cfg(test)]
    test: TestProbe,
}

#[cfg(test)]
#[derive(Default)]
struct TestProbe {
    /// `ClosePseudoConsole` にかかった時間（µs）。0 = まだ。
    close_pc_micros: std::sync::atomic::AtomicU64,
    reader_thread: std::sync::atomic::AtomicIsize,
}

impl Shared {
    fn new(window_job: Arc<OnceLock<Job>>) -> Result<Self, PlatformError> {
        Ok(Self {
            queue: Mutex::new(VecDeque::new()),
            ev_input: new_event(false)?,
            ev_close: new_event(true)?,
            ev_reader: new_event(true)?,
            done: new_event(true)?,
            resize: Mutex::new(None),
            window_job,
            job: OnceLock::new(),
            shell_pid: AtomicU32::new(0),
            finished: AtomicBool::new(false),
            writing: AtomicBool::new(false),
            close_wait_ms: AtomicU32::new(CLOSE_WAIT_MS),
            reader_state: AtomicU8::new(READER_RUNNING),
            resize_calls: AtomicU32::new(0),
            last_resize: AtomicU32::new(0),
            #[cfg(test)]
            test: TestProbe::default(),
        })
    }

    fn push(&self, bytes: Vec<u8>) {
        if bytes.is_empty() || self.finished.load(Ordering::Acquire) {
            return;
        }
        lock(&self.queue).push_back(bytes);
        set_event(&self.ev_input);
    }
}

// ---------------------------------------------------------------------------
// 読み取りスレッド

fn read_loop(out_r: &OwnedHandle, shared: &Shared, sink: &SharedSink) -> u8 {
    let h = handle_of(out_r);
    let mut buf = vec![0u8; READ_CHUNK];
    let mut reply = Vec::new();
    loop {
        let mut n = 0u32;
        // SAFETY: バッファ・`n` は呼び出しの間生きている。同期 I/O。
        let r = unsafe { ReadFile(h, Some(&mut buf), Some(&mut n), None) };
        match r {
            Ok(()) if n > 0 => {}
            Ok(()) => return READER_EOF,
            Err(e) if win32_code(e.code().0 as u32) == ERROR_BROKEN_PIPE.0 => return READER_EOF,
            Err(_) => return READER_ERROR,
        }
        reply.clear();
        lock(sink).output(&buf[..n as usize], &mut reply);
        if !reply.is_empty() {
            shared.push(std::mem::take(&mut reply));
        }
    }
}

fn reader_main(out_r: OwnedHandle, shared: Arc<Shared>, sink: SharedSink) {
    let state = catch_unwind(AssertUnwindSafe(|| read_loop(&out_r, &shared, &sink)))
        .unwrap_or(READER_PANIC);
    drop(out_r);
    shared.reader_state.store(state, Ordering::Release);
    set_event(&shared.ev_reader);
}

// ---------------------------------------------------------------------------
// 制御スレッド

/// 制御スレッドが持つ資源。パニックのときも外側から片付けられるよう、`catch_unwind` の外に置く。
#[derive(Default)]
struct Live {
    hpc: Option<Hpc>,
    process: Option<OwnedHandle>,
    in_w: Option<OwnedHandle>,
    reader: Option<JoinHandle<()>>,
    /// `spawned` を呼んだか（P2：必ず 1 回）。
    reported: bool,
}

struct Ctx {
    shared: Arc<Shared>,
    sink: SharedSink,
    spec: PtySpec,
    fail: bool,
}

enum Outcome {
    /// 起動の失敗（`spawned(Err)` は届け済み。`ended` は出さない：P2）。
    SpawnFailed,
    Ended(PtyEnd),
}

fn report_spawned(ctx: &Ctx, live: &mut Live, r: Result<SpawnInfo, PlatformError>) {
    live.reported = true;
    lock(&ctx.sink).spawned(r);
}

/// 疑似コンソールを閉じ、シェルを `wait_ms` まで待ち、時間切れならそのセッションのジョブごと終了させる（R-04）。
/// `drain`（利用者が閉じたときだけ：R-02）なら、同じ期限の中で内側のジョブが空になるのも待ち、
/// 残れば終了させる。数えられないときは、期限まで空でないものとして扱う。
/// 読み取りスレッドの終了を待ってからハンドルを閉じる。強制終了したら `true`。
fn teardown(ctx: &Ctx, live: &mut Live, wait_ms: u32, drain: bool) -> bool {
    #[cfg(test)]
    let t0 = Instant::now();
    drop(live.hpc.take()); // ClosePseudoConsole
    #[cfg(test)]
    ctx.shared
        .test
        .close_pc_micros
        .store((t0.elapsed().as_micros() as u64).max(1), Ordering::Release);
    drop(live.in_w.take());

    let deadline = Instant::now() + Duration::from_millis(wait_ms as u64);
    let mut forced = false;
    if let Some(p) = &live.process {
        let left = |d: Instant| d.saturating_duration_since(Instant::now()).as_millis() as u32;
        // 0 を渡されたら待たずに強制終了（PW07：強制終了の経路の確認用）。
        if wait_ms == 0 || !wait_signaled(p, left(deadline)) {
            if let Some(job) = ctx.shared.job.get() {
                job.terminate(1);
            }
            forced = true;
            wait_signaled(p, 1_000);
        } else if drain && let Some(job) = ctx.shared.job.get() {
            // 残った子が自分で終わるのを、同じ期限まで 50 ms ごとに数えて待つ（閉じている間だけ）。
            while job.process_count() != Some(0) {
                let rest = deadline.saturating_duration_since(Instant::now());
                if rest.is_zero() {
                    job.terminate(1);
                    forced = true;
                    break;
                }
                thread::sleep(rest.min(Duration::from_millis(50)));
            }
        }
    }
    // 戻らなければ切り離す（読み取りスレッドが自分のハンドルを閉じる）。
    if let Some(reader) = live.reader.take()
        && wait_signaled(&ctx.shared.ev_reader, READER_WAIT_MS)
    {
        let _ = reader.join();
    }
    live.process = None;
    forced
}

fn exit_code(process: &OwnedHandle) -> u32 {
    let mut code = 0u32;
    // SAFETY: 有効なプロセスのハンドル。
    let _ = unsafe { GetExitCodeProcess(handle_of(process), &mut code) };
    code
}

fn shell_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 起動して読み取りスレッドを作る。失敗は `Err`（`live` に残った資源は呼び出し側が片付ける）。
fn start_shell(ctx: &Ctx, live: &mut Live) -> Result<(), PlatformError> {
    if ctx.fail {
        // 測定用（A-008）：起動の手順の最初で失敗させる。
        return Err(not_found());
    }
    let path = resolve_shell(&ctx.spec.shell)?;
    let cwd = if ctx.spec.cwd.is_dir() {
        ctx.spec.cwd.clone()
    } else {
        home_dir()
    };
    if ctx.shared.window_job.get().is_none() {
        let _ = ctx.shared.window_job.set(Job::kill_on_close()?);
    }
    let outer = ctx.shared.window_job.get().ok_or_else(|| internal(0))?;
    if ctx.shared.job.get().is_none() {
        let _ = ctx.shared.job.set(Job::plain()?);
    }
    let inner = ctx.shared.job.get().ok_or_else(|| internal(0))?;
    // 起動前に来た大きさの変更は起動に使う。
    let (cols, rows) = match lock(&ctx.shared.resize).take() {
        Some(p) => clamp_size(p.cols, p.rows),
        None => clamp_size(ctx.spec.cols, ctx.spec.rows),
    };
    ctx.shared
        .last_resize
        .store((cols as u32) << 16 | rows as u32, Ordering::Relaxed);

    let launched = launch(&path, &cwd, cols, rows, outer, inner)?;
    ctx.shared.shell_pid.store(launched.pid, Ordering::Release);
    live.hpc = Some(launched.hpc);
    live.process = Some(launched.process);
    live.in_w = Some(launched.in_w);

    // 読み取りスレッドの出力が `spawned` より先に届かないよう、sink を握ったまま作る（P3）。
    let mut sink = lock(&ctx.sink);
    let (shared, sink_arc) = (ctx.shared.clone(), ctx.sink.clone());
    let out_r = launched.out_r;
    match thread::Builder::new()
        .name("ulide-pty-read".into())
        .stack_size(THREAD_STACK)
        .spawn(move || reader_main(out_r, shared, sink_arc))
    {
        Ok(h) => {
            #[cfg(test)]
            ctx.shared
                .test
                .reader_thread
                .store(h.as_raw_handle() as isize, Ordering::Release);
            live.reader = Some(h);
        }
        Err(_) => return Err(internal(0)),
    }
    live.reported = true;
    sink.spawned(Ok(SpawnInfo {
        shell_pid: launched.pid,
        shell_name: shell_name(&path),
    }));
    Ok(())
}

fn flush_input(ctx: &Ctx, live: &Live) {
    let pending = std::mem::take(&mut *lock(&ctx.shared.queue));
    let Some(in_w) = live.in_w.as_ref() else {
        return;
    };
    let h = handle_of(in_w);
    'all: for bytes in pending {
        for chunk in bytes.chunks(WRITE_CHUNK) {
            // 閉じる合図が来ていたら残りは捨てる（シェルが入力を読まないと WriteFile が戻らない）。
            if wait_signaled(&ctx.shared.ev_close, 0) {
                break 'all;
            }
            let mut written = 0u32;
            ctx.shared.writing.store(true, Ordering::Release);
            // SAFETY: `chunk`・`written` は呼び出しの間生きている。同期 I/O。
            let r = unsafe { WriteFile(h, Some(chunk), Some(&mut written), None) };
            ctx.shared.writing.store(false, Ordering::Release);
            if r.is_err() {
                // ERROR_BROKEN_PIPE・ERROR_NO_DATA（シェルが終わった）などは捨てる（IF-001 §4）。
                break 'all;
            }
        }
    }
}

/// 保留中の大きさの変更までの待ち時間（無ければ INFINITE）。
fn resize_timeout(shared: &Shared) -> u32 {
    match &*lock(&shared.resize) {
        None => INFINITE,
        Some(p) => {
            let left = RESIZE_QUIET.saturating_sub(p.at.elapsed());
            (left.as_micros() as u32).div_ceil(1000)
        }
    }
}

/// 50 ms 落ち着いていれば最後の値で 1 回だけ `ResizePseudoConsole`。
fn apply_resize(shared: &Shared, live: &Live) {
    let due = {
        let mut g = lock(&shared.resize);
        match g.as_ref() {
            Some(p) if p.at.elapsed() >= RESIZE_QUIET => g.take(),
            _ => None,
        }
    };
    let (Some(p), Some(hpc)) = (due, live.hpc.as_ref()) else {
        return;
    };
    let (cols, rows) = clamp_size(p.cols, p.rows);
    let packed = (cols as u32) << 16 | rows as u32;
    if shared.last_resize.load(Ordering::Relaxed) == packed {
        return;
    }
    let size = COORD {
        X: cols as i16,
        Y: rows as i16,
    };
    // SAFETY: 有効な疑似コンソール。
    let _ = unsafe { ResizePseudoConsole(hpc.0, size) };
    shared.resize_calls.fetch_add(1, Ordering::Relaxed);
    shared.last_resize.store(packed, Ordering::Relaxed);
}

fn control_run(ctx: &Ctx, live: &mut Live) -> Outcome {
    if let Err(e) = start_shell(ctx, live) {
        // 作った資源はすべて片付けてから結果を 1 回だけ届ける（P2）。
        teardown(ctx, live, 0, false);
        report_spawned(ctx, live, Err(e));
        return Outcome::SpawnFailed;
    }
    let shared = &ctx.shared;
    let process = live.process.as_ref().map(handle_of).unwrap_or_default();
    let handles = [
        handle_of(&shared.ev_input),
        handle_of(&shared.ev_close),
        process,
        handle_of(&shared.ev_reader),
    ];
    loop {
        // SAFETY: 4 つとも、この関数の間 `shared`・`live` が生かしているハンドル。
        let w = unsafe { WaitForMultipleObjects(&handles, false, resize_timeout(shared)) };
        let idx = w.0.wrapping_sub(WAIT_OBJECT_0.0);
        match idx {
            1 => {
                // 閉じる（R-04）
                let wait = shared.close_wait_ms.load(Ordering::Acquire);
                let forced = teardown(ctx, live, wait, true);
                let reason = if forced {
                    EndReason::ForceKilled
                } else {
                    EndReason::Closed
                };
                return Outcome::Ended(PtyEnd { reason, code: None });
            }
            2 => {
                // シェルが自ら終わった（P10）
                let code = live.process.as_ref().map_or(0, exit_code);
                teardown(ctx, live, CLOSE_WAIT_MS, false);
                return Outcome::Ended(PtyEnd {
                    reason: EndReason::Exited,
                    code: Some(code),
                });
            }
            3 => {
                // 読み取りスレッドが先に終わった
                if shared.reader_state.load(Ordering::Acquire) == READER_PANIC {
                    teardown(ctx, live, 500, false);
                    return Outcome::Ended(PtyEnd {
                        reason: EndReason::Panic,
                        code: None,
                    });
                }
                let exited = live
                    .process
                    .as_ref()
                    .is_some_and(|p| wait_signaled(p, 1_000));
                let end = if exited {
                    let code = live.process.as_ref().map_or(0, exit_code);
                    PtyEnd {
                        reason: EndReason::Exited,
                        code: Some(code),
                    }
                } else {
                    PtyEnd {
                        reason: EndReason::ReadError,
                        code: None,
                    }
                };
                teardown(ctx, live, CLOSE_WAIT_MS, false);
                return Outcome::Ended(end);
            }
            0 => {
                flush_input(ctx, live);
                apply_resize(shared, live);
            }
            _ if w == WAIT_TIMEOUT => apply_resize(shared, live),
            _ => {
                // WAIT_FAILED：続けられない
                teardown(ctx, live, 500, false);
                return Outcome::Ended(PtyEnd {
                    reason: EndReason::ReadError,
                    code: None,
                });
            }
        }
    }
}

fn control_main(ctx: Ctx) {
    let mut live = Live::default();
    let result = catch_unwind(AssertUnwindSafe(|| control_run(&ctx, &mut live)));
    let end = match result {
        Ok(Outcome::SpawnFailed) => None,
        Ok(Outcome::Ended(e)) => Some(e),
        Err(_) => {
            // P11：資源を片付けて ended(Panic)。起動の結果をまだ届けていなければ Err を 1 回だけ届ける。
            let _ = catch_unwind(AssertUnwindSafe(|| teardown(&ctx, &mut live, 500, false)));
            if live.reported {
                Some(PtyEnd {
                    reason: EndReason::Panic,
                    code: None,
                })
            } else {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    report_spawned(&ctx, &mut live, Err(internal(0)))
                }));
                None
            }
        }
    };
    ctx.shared.finished.store(true, Ordering::Release);
    if let Some(e) = end {
        let _ = catch_unwind(AssertUnwindSafe(|| lock(&ctx.sink).ended(e)));
    }
    set_event(&ctx.shared.done);
}

// ---------------------------------------------------------------------------
// 公開の型

/// Win32 の `Pty`（M-026）。外側のジョブは 1 ウィンドウに 1 つで、最初の起動で制御スレッドが作る。
/// 内側のジョブはセッションごと（`Shared::job`：R-01）。
pub struct Win32Pty {
    job: Arc<OnceLock<Job>>,
    /// 測定用（A-008）：次の起動を `Spawn`（`ERROR_FILE_NOT_FOUND`）で失敗させる。
    fail_next: AtomicBool,
    /// 生きているセッション。IDE の終了で待つため（`wait_all`：R-03）。`Weak` なので終わったものは持ち続けない。
    sessions: Mutex<Vec<Weak<Shared>>>,
}

impl Default for Win32Pty {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32Pty {
    pub fn new() -> Self {
        Self {
            job: Arc::new(OnceLock::new()),
            fail_next: AtomicBool::new(false),
            sessions: Mutex::new(Vec::new()),
        }
    }

    /// 次の `start` を `Spawn` で失敗させる（測定用 A-008。1 回だけ効く）。
    pub fn fail_next_spawn(&self) {
        self.fail_next.store(true, Ordering::Release);
    }

    /// 生きている全セッションが終わる（`ended` まで済む）まで、合計で最大 `ms` 待つ。無ければすぐ `true`（P14）。
    /// IDE の終了のとき、全部に `close` を出した後で呼ぶ。片付けは各制御スレッドで並行して進むので、
    /// 1 つの期限で順に待てば、全体の時間は最も遅い 1 つ分になる（R-03）。
    pub fn wait_all(&self, ms: u32) -> bool {
        let live: Vec<Arc<Shared>> = lock(&self.sessions)
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        let deadline = Instant::now() + Duration::from_millis(ms as u64);
        live.iter().all(|s| {
            let left = deadline.saturating_duration_since(Instant::now());
            wait_signaled(&s.done, (left.as_micros() as u64).div_ceil(1000) as u32)
        })
    }

    fn start_inner(&self, spec: PtySpec, sink: Box<dyn PtySink>) -> Result<Ctl, PlatformError> {
        let shared = Arc::new(Shared::new(self.job.clone())?);
        let ctx = Ctx {
            shared: shared.clone(),
            sink: Arc::new(Mutex::new(sink)),
            spec,
            fail: self.fail_next.swap(false, Ordering::AcqRel),
        };
        let thread = thread::Builder::new()
            .name("ulide-pty-ctl".into())
            .stack_size(THREAD_STACK)
            .spawn(move || control_main(ctx))
            .map_err(|_| internal(0))?;
        {
            // 消えたセッションの `Weak` を、起動のたびに除く（R-03）。
            let mut sessions = lock(&self.sessions);
            sessions.retain(|w| w.strong_count() > 0);
            sessions.push(Arc::downgrade(&shared));
        }
        Ok(Ctl {
            shared,
            thread: Some(thread),
        })
    }
}

impl Pty for Win32Pty {
    fn perf_fail_next(&self) {
        self.fail_next_spawn();
    }

    fn start(
        &self,
        spec: PtySpec,
        sink: Box<dyn PtySink>,
    ) -> Result<Box<dyn PtyControl>, PlatformError> {
        self.start_inner(spec, sink)
            .map(|c| Box::new(c) as Box<dyn PtyControl>)
    }
}

/// `PtyControl` の実装（UI 側の取っ手）。
struct Ctl {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Ctl {
    /// 試験用：閉じるときのシェルの終了待ちを変えて閉じる（0 で強制終了の経路）。
    #[cfg(test)]
    fn close_with_wait(&self, ms: u32) {
        self.shared.close_wait_ms.store(ms, Ordering::Release);
        self.close();
    }
}

impl PtyControl for Ctl {
    fn write(&self, bytes: Vec<u8>) {
        self.shared.push(bytes);
    }

    fn resize(&self, cols: u16, rows: u16) {
        if self.shared.finished.load(Ordering::Acquire) {
            return;
        }
        *lock(&self.shared.resize) = Some(PendingResize {
            cols,
            rows,
            at: Instant::now(),
        });
        // 制御スレッドを起こして待ち時間を計り直させる。
        set_event(&self.shared.ev_input);
    }

    fn process_count(&self) -> Option<usize> {
        self.shared.job.get()?.process_count()
    }

    fn child_names(&self, max: usize) -> Vec<String> {
        let Some(ids) = self.shared.job.get().and_then(Job::process_ids) else {
            return Vec::new();
        };
        let shell = self.shared.shell_pid.load(Ordering::Acquire);
        let mut names = Vec::new();
        for pid in ids.into_iter().filter(|&p| p != shell) {
            if names.len() >= max {
                break;
            }
            if let Some(n) = image_file_name(pid) {
                names.push(n);
            }
        }
        names
    }

    fn close(&self) {
        set_event(&self.shared.ev_close);
        // 制御スレッドが（シェルが読まない）入力の書き込みで止まっていたら起こす。
        if self.shared.writing.load(Ordering::Acquire)
            && let Some(t) = &self.thread
        {
            // SAFETY: JoinHandle が生きている間、スレッドのハンドルは有効。
            let _ = unsafe { CancelSynchronousIo(HANDLE(t.as_raw_handle())) };
        }
    }

    fn wait(&self, timeout_ms: u32) -> bool {
        wait_signaled(&self.shared.done, timeout_ms)
    }

    fn join(mut self: Box<Self>) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// プロセスの実行ファイル名（パスは持たない）。取れなければ `None`。
fn image_file_name(pid: u32) -> Option<String> {
    // SAFETY: 取得したハンドルはこの関数の中で `OwnedHandle` に入れて閉じる。
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map(owned)
        .ok()?;
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    // SAFETY: バッファ・長さは呼び出しの間生きている。
    unsafe {
        QueryFullProcessImageNameW(
            handle_of(&process),
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    full.rsplit(['\\', '/']).next().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{
        GetThreadTimes, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    /// ConPTY のテストは重いので 1 つずつ走らせる。
    static SERIAL: Mutex<()> = Mutex::new(());

    #[derive(Debug)]
    enum Ev {
        Spawned(Result<SpawnInfo, PlatformError>),
        Out(Vec<u8>),
        Ended(PtyEnd),
    }

    struct ChanSink {
        tx: Sender<Ev>,
        /// 最初の出力に 1 回だけ返す入力（P4 の reply の確認）
        reply_once: Option<Vec<u8>>,
        panic_on_output: bool,
    }

    impl PtySink for ChanSink {
        fn spawned(&mut self, r: Result<SpawnInfo, PlatformError>) {
            let _ = self.tx.send(Ev::Spawned(r));
        }
        fn output(&mut self, bytes: &[u8], reply: &mut Vec<u8>) {
            if self.panic_on_output {
                panic!("test panic in sink.output");
            }
            if let Some(r) = self.reply_once.take() {
                reply.extend_from_slice(&r);
            }
            let _ = self.tx.send(Ev::Out(bytes.to_vec()));
        }
        fn ended(&mut self, e: PtyEnd) {
            let _ = self.tx.send(Ev::Ended(e));
        }
    }

    struct Session {
        ctl: Ctl,
        rx: Receiver<Ev>,
        out: Vec<u8>,
        ended: Option<PtyEnd>,
        spawned: Option<Result<SpawnInfo, PlatformError>>,
        _guard: Option<MutexGuard<'static, ()>>,
    }

    fn spec() -> PtySpec {
        PtySpec {
            shell: "cmd.exe".into(),
            cwd: std::env::temp_dir(),
            cols: 80,
            rows: 24,
        }
    }

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start_with(
        pty: &Win32Pty,
        spec: PtySpec,
        reply_once: Option<&[u8]>,
        panic_on_output: bool,
    ) -> Session {
        let (tx, rx) = mpsc::channel();
        let ctl = pty
            .start_inner(
                spec,
                Box::new(ChanSink {
                    tx,
                    reply_once: reply_once.map(<[u8]>::to_vec),
                    panic_on_output,
                }),
            )
            .expect("start");
        Session {
            ctl,
            rx,
            out: Vec::new(),
            ended: None,
            spawned: None,
            _guard: None,
        }
    }

    fn start(pty: &Win32Pty) -> Session {
        let guard = serial();
        let mut s = start_with(pty, spec(), None, false);
        s._guard = Some(guard);
        s
    }

    impl Session {
        fn absorb(&mut self, ev: Ev) {
            match ev {
                Ev::Spawned(r) => {
                    assert!(self.spawned.is_none(), "spawned は 1 回だけ（P2）");
                    self.spawned = Some(r);
                }
                Ev::Out(b) => {
                    assert!(self.spawned.is_some(), "output は spawned の後（P3）");
                    assert!(self.ended.is_none(), "output は ended の前（P3）");
                    self.out.extend_from_slice(&b);
                }
                Ev::Ended(e) => {
                    assert!(self.ended.is_none(), "ended は 1 回だけ（P3）");
                    self.ended = Some(e);
                }
            }
        }

        /// イベントを `timeout` まで取り込み、`done` が真になったら `true`。
        fn pump_until(
            &mut self,
            timeout: Duration,
            mut done: impl FnMut(&Session) -> bool,
        ) -> bool {
            let end = Instant::now() + timeout;
            loop {
                if done(self) {
                    return true;
                }
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return false;
                }
                match self.rx.recv_timeout(left) {
                    Ok(ev) => self.absorb(ev),
                    Err(RecvTimeoutError::Timeout) => return done(self),
                    Err(RecvTimeoutError::Disconnected) => return done(self),
                }
            }
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.out).into_owned()
        }

        fn wait_text(&mut self, needle: &str, timeout: Duration) -> bool {
            self.pump_until(timeout, |s| s.text().contains(needle))
        }

        fn wait_spawned(&mut self) -> SpawnInfo {
            assert!(
                self.pump_until(Duration::from_secs(5), |s| s.spawned.is_some()),
                "spawned が来ない"
            );
            self.spawned.clone().unwrap().expect("spawn ok")
        }

        /// 最初のプロンプトまで待つ（cmd のバナーの後の `>`）。
        fn wait_ready(&mut self) -> SpawnInfo {
            let info = self.wait_spawned();
            assert!(
                self.wait_text(">", Duration::from_secs(10)),
                "プロンプトが来ない"
            );
            info
        }

        fn wait_ended(&mut self, timeout: Duration) -> Option<PtyEnd> {
            self.pump_until(timeout, |s| s.ended.is_some());
            self.ended
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            if self.ended.is_none() {
                self.ctl.close_with_wait(500);
                let _ = self.ctl.wait(8_000);
            }
            if let Some(t) = self.ctl.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn thread_cpu_100ns(h: HANDLE) -> u64 {
        let (mut c, mut e, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: スレッドのハンドルは呼び出し側が生かしている。
        unsafe { GetThreadTimes(h, &mut c, &mut e, &mut k, &mut u) }.expect("GetThreadTimes");
        let v = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        v(k) + v(u)
    }

    /// 後始末の確認：ジョブにプロセスが残らない（最大 3 秒待つ）。
    fn assert_job_empty(ctl: &Ctl) {
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let n = ctl.process_count();
            if n == Some(0) {
                return;
            }
            assert!(Instant::now() < end, "ジョブにプロセスが残っている: {n:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn sys_cmd() -> PathBuf {
        system_dir().unwrap().join("cmd.exe")
    }

    /// PW01：システムのフォルダの cmd.exe。`"cmd"` も同じ（`.exe` を補う）。
    #[test]
    fn pw01_resolve_cmd() {
        let want = sys_cmd().to_string_lossy().to_lowercase();
        for name in ["cmd.exe", "cmd", "CMD.EXE"] {
            let got = resolve_shell(name).unwrap();
            assert_eq!(got.to_string_lossy().to_lowercase(), want, "{name}");
        }
        // 絶対パスはそのまま
        let abs = resolve_shell(&sys_cmd().to_string_lossy()).unwrap();
        assert_eq!(abs, sys_cmd());
    }

    /// PW02：見つからなければ Spawn（ERROR_FILE_NOT_FOUND）。相対・空の PATH の要素は探さない。
    #[test]
    fn pw02_resolve_not_found_and_relative_path_skipped() {
        let e = resolve_shell("no_such_shell_xyz.exe").unwrap_err();
        assert_eq!((e.kind, e.code), (ErrorKind::Spawn, 2));
        assert!(e.path.is_none());
        assert_eq!(resolve_shell("").unwrap_err().kind, ErrorKind::Spawn);
        assert_eq!(
            resolve_shell("C:\\no_such_dir_xyz\\sh.exe")
                .unwrap_err()
                .code,
            2
        );

        let probed = Mutex::new(Vec::<PathBuf>::new());
        let path: OsString = ".;;rel\\dir;..\\up;C:\\only_abs;".into();
        let r = resolve_in("tool", Some("C:\\sys".into()), Some(path), &|p: &Path| {
            probed.lock().unwrap().push(p.to_path_buf());
            false
        });
        assert_eq!(r.unwrap_err().code, 2);
        let probed = probed.into_inner().unwrap();
        assert_eq!(
            probed,
            vec![
                PathBuf::from("C:\\sys\\tool.exe"),
                PathBuf::from("C:\\only_abs\\tool.exe")
            ],
            "システムのフォルダ → PATH の絶対パスの要素の順、相対・空は飛ばす"
        );
        // PATH の絶対パスの要素から見つかる。拡張子があれば補わない。
        let hit = resolve_in("tool.cmd", None, Some("rel;D:\\bin".into()), &|p: &Path| {
            p == Path::new("D:\\bin\\tool.cmd")
        });
        assert_eq!(hit.unwrap(), PathBuf::from("D:\\bin\\tool.cmd"));
    }

    /// PW03：`echo PW03` を書くと 5 秒以内に出力が来る（起動前に積んだ入力も届く：P4）。
    #[test]
    fn pw03_echo() {
        let pty = Win32Pty::new();
        let mut s = start(&pty);
        s.ctl.write(b"echo PW03\r\n".to_vec());
        let info = s.wait_spawned();
        assert_eq!(info.shell_name.to_lowercase(), "cmd.exe");
        assert!(info.shell_pid > 0);
        assert!(s.wait_text("PW03", Duration::from_secs(5)), "{}", s.text());
        s.ctl.write(b"exit\r\n".to_vec());
        assert!(s.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// PW04：`exit` で 1 秒以内に ended(Exited, Some(0))。スレッドは終わっている（P10）。
    /// R-18：ClosePseudoConsole の所要時間も測る。
    #[test]
    fn pw04_exit() {
        let pty = Win32Pty::new();
        let mut s = start(&pty);
        s.wait_ready();
        let t0 = Instant::now();
        s.ctl.write(b"exit\r\n".to_vec());
        let end = s.wait_ended(Duration::from_secs(5)).expect("ended");
        let took = t0.elapsed();
        assert_eq!(
            end,
            PtyEnd {
                reason: EndReason::Exited,
                code: Some(0)
            }
        );
        assert!(took < Duration::from_millis(1000), "exit → ended: {took:?}");
        assert!(s.ctl.wait(1_000), "done");
        let pc = s.ctl.shared.test.close_pc_micros.load(Ordering::Acquire);
        eprintln!("R-18 PW04: exit 入力 → ended = {took:?}、ClosePseudoConsole = {pc} µs");
        assert!(
            pc > 0 && pc < 1_000_000,
            "ClosePseudoConsole が長い: {pc} µs"
        );
        let t = s.ctl.thread.take().unwrap();
        let end = Instant::now() + Duration::from_secs(1);
        while !t.is_finished() {
            assert!(Instant::now() < end, "制御スレッドが残っている");
            std::thread::sleep(Duration::from_millis(5));
        }
        t.join().unwrap();
        // ended の後の write・resize は捨てられる（P4）
        s.ctl.write(b"late".to_vec());
        s.ctl.resize(100, 30);
        assert_job_empty(&s.ctl);
    }

    /// PW05：TerminateProcess でシェルを止めると ended(Exited, Some(1))。
    #[test]
    fn pw05_terminate_shell() {
        let pty = Win32Pty::new();
        let mut s = start(&pty);
        let pid = s.wait_ready().shell_pid;
        // SAFETY: シェルの PID を開いて終わらせるだけ。
        let h = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }
            .map(owned)
            .expect("OpenProcess");
        let t0 = Instant::now();
        unsafe { TerminateProcess(handle_of(&h), 1) }.expect("TerminateProcess");
        let end = s.wait_ended(Duration::from_secs(5)).expect("ended");
        let took = t0.elapsed();
        eprintln!("R-18 PW05: TerminateProcess → ended = {took:?}");
        assert_eq!(
            end,
            PtyEnd {
                reason: EndReason::Exited,
                code: Some(1)
            }
        );
        assert!(took < Duration::from_secs(1), "{took:?}");
    }

    /// PW06：ping の実行中、process_count >= 2・child_names に PING.EXE。
    #[test]
    fn pw06_process_count_and_names() {
        let pty = Win32Pty::new();
        let mut s = start(&pty);
        s.wait_ready();
        assert!(s.ctl.process_count() >= Some(1));
        s.ctl.write(b"ping -n 30 127.0.0.1\r\n".to_vec());
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            s.pump_until(Duration::from_millis(50), |_| false);
            if s.ctl.process_count() >= Some(2) {
                break;
            }
            assert!(Instant::now() < end, "プロセス数が 2 にならない");
        }
        let names = s.ctl.child_names(3);
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case("ping.exe")),
            "{names:?}"
        );
        assert!(names.len() <= 3);
        assert!(
            !names.iter().any(|n| n.eq_ignore_ascii_case("cmd.exe")),
            "シェルは含めない"
        );
        assert!(s.ctl.child_names(0).is_empty());
        s.ctl.close();
        assert!(s.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// PW07：ping の実行中に close → 4 秒以内に ended(Closed／ForceKilled)・ジョブのプロセス 0。
    /// close_with_wait(0) は ForceKilled。ジョブは次のセッションにも使い回せる。
    #[test]
    fn pw07_close_and_force_kill() {
        let pty = Win32Pty::new();
        let _g = serial();
        for (forced, label) in [(false, "close"), (true, "close_with_wait(0)")] {
            let mut s = start_with(&pty, spec(), None, false);
            s.wait_ready();
            s.ctl.write(b"ping -n 30 127.0.0.1\r\n".to_vec());
            let end = Instant::now() + Duration::from_secs(5);
            while s.ctl.process_count() < Some(2) {
                s.pump_until(Duration::from_millis(50), |_| false);
                assert!(Instant::now() < end, "ping が起動しない");
            }
            let t0 = Instant::now();
            if forced {
                s.ctl.close_with_wait(0);
            } else {
                s.ctl.close();
            }
            let e = s.wait_ended(Duration::from_secs(4)).expect("ended in 4s");
            let took = t0.elapsed();
            let pc = s.ctl.shared.test.close_pc_micros.load(Ordering::Acquire);
            eprintln!(
                "R-18 PW07 {label}: close → ended = {took:?} ({:?})、ClosePseudoConsole = {pc} µs",
                e.reason
            );
            if forced {
                assert_eq!(e.reason, EndReason::ForceKilled);
            } else {
                assert!(matches!(
                    e.reason,
                    EndReason::Closed | EndReason::ForceKilled
                ));
            }
            assert_eq!(e.code, None);
            assert!(s.ctl.wait(1_000));
            assert_job_empty(&s.ctl);
            // 2 回目の ended は来ない
            std::thread::sleep(Duration::from_millis(200));
            assert!(s.rx.try_recv().is_err());
        }
    }

    /// PW08：何もしていない状態で 2 秒間、2 本のスレッドの CPU 時間が増えない（P12）。
    #[test]
    fn pw08_idle_cpu() {
        let pty = Win32Pty::new();
        let mut s = start(&pty);
        s.wait_ready();
        // 出力が落ち着くまで待つ
        s.pump_until(Duration::from_millis(500), |_| false);
        let ctl_h = HANDLE(s.ctl.thread.as_ref().unwrap().as_raw_handle());
        let rd_h = HANDLE(s.ctl.shared.test.reader_thread.load(Ordering::Acquire) as *mut c_void);
        let before = (thread_cpu_100ns(ctl_h), thread_cpu_100ns(rd_h));
        std::thread::sleep(Duration::from_secs(2));
        let after = (thread_cpu_100ns(ctl_h), thread_cpu_100ns(rd_h));
        eprintln!(
            "PW08: 制御 {} → {}、読み取り {} → {} (100ns)",
            before.0, after.0, before.1, after.1
        );
        assert_eq!(before, after, "アイドル中に CPU 時間が増えた");
        // 2 秒の間に何も届いていない
        if let Ok(ev) = s.rx.try_recv() {
            panic!("アイドル中にイベントが来た: {ev:?}");
        }
        s.ctl.write(b"exit\r\n".to_vec());
        assert!(s.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// PW09：resize を 10 ms ごとに 20 回 → ResizePseudoConsole は 1 回で最後の値。
    #[test]
    fn pw09_resize_coalesced() {
        let pty = Win32Pty::new();
        let mut s = start(&pty);
        s.wait_ready();
        assert_eq!(s.ctl.shared.resize_calls.load(Ordering::Relaxed), 0);
        for i in 0..20u16 {
            s.ctl.resize(90 + i, 25 + i % 3);
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(s.ctl.shared.resize_calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            s.ctl.shared.last_resize.load(Ordering::Relaxed),
            (109u32 << 16) | (25 + 19 % 3)
        );
        // 20×2 に丸める（S-28）
        s.ctl.resize(3, 1);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(s.ctl.shared.resize_calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            s.ctl.shared.last_resize.load(Ordering::Relaxed),
            (20u32 << 16) | 2
        );
        // 同じ大きさは OS へ渡さない
        s.ctl.resize(3, 1);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(s.ctl.shared.resize_calls.load(Ordering::Relaxed), 2);
        s.ctl.write(b"exit\r\n".to_vec());
        assert!(s.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// PW10：fail_next → spawned(Err(Spawn))、ended は来ず、プロセス・スレッドが残らない。1 回だけ効く。
    #[test]
    fn pw10_fail_next() {
        let pty = Win32Pty::new();
        let g = serial();
        pty.fail_next_spawn();
        let mut s = start_with(&pty, spec(), None, false);
        s.pump_until(Duration::from_secs(5), |s| s.spawned.is_some());
        let e = s.spawned.clone().expect("spawned").unwrap_err();
        assert_eq!((e.kind, e.code), (ErrorKind::Spawn, 2));
        assert!(s.ctl.wait(2_000), "done");
        let t = s.ctl.thread.take().unwrap();
        t.join().unwrap();
        assert!(!s.pump_until(Duration::from_millis(300), |s| s.ended.is_some()));
        assert!(s.ctl.process_count().is_none_or(|n| n == 0));
        assert!(pty.wait_all(0));
        // 次の起動は成功する（1 回だけ効く）
        let mut s2 = start_with(&pty, spec(), None, false);
        s2.wait_ready();
        s2.ctl.write(b"exit\r\n".to_vec());
        assert!(s2.wait_ended(Duration::from_secs(5)).is_some());
        drop(g);
    }

    /// PW11：IDE（テストの実行）が標準ハンドルを持っていても、シェルの出力は疑似コンソール側に来る（FR-006）。
    #[test]
    fn pw11_output_through_pseudoconsole() {
        let pty = Win32Pty::new();
        let mut s = start(&pty);
        s.wait_ready();
        // 打った行のエコーには現れない文字列（変数の展開結果）で確かめる
        s.ctl.write(b"set P=PW1\r\necho %P%1_OK\r\n".to_vec());
        assert!(
            s.wait_text("PW11_OK", Duration::from_secs(5)),
            "{}",
            s.text()
        );
        s.ctl.write(b"exit\r\n".to_vec());
        assert!(s.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// PW12：存在しない cwd を渡すとホームフォルダで起動する。
    #[test]
    fn pw12_missing_cwd_uses_home() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut sp = spec();
        sp.cwd = "C:\\no_such_dir_pw12_xyz\\sub".into();
        let mut s = start_with(&pty, sp, None, false);
        s.wait_ready();
        s.ctl.write(b"set P=PW12\r\necho %P%_%CD%\r\n".to_vec());
        let home = home_dir().to_string_lossy().into_owned();
        let want = format!("PW12_{home}");
        assert!(
            s.pump_until(Duration::from_secs(5), |s| s
                .text()
                .to_lowercase()
                .contains(&want.to_lowercase())),
            "{}",
            s.text()
        );
        s.ctl.write(b"exit\r\n".to_vec());
        assert!(s.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// 追加：sink の reply が入力の待ち行列へ積まれてシェルに届く。
    #[test]
    fn reply_reaches_shell() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut s = start_with(&pty, spec(), Some(b"set P=RPLY\r\necho %P%_OK\r\n"), false);
        assert!(
            s.wait_text("RPLY_OK", Duration::from_secs(10)),
            "{}",
            s.text()
        );
        s.ctl.write(b"exit\r\n".to_vec());
        assert!(s.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// 追加（P11）：sink がパニックしても ended(Panic) が 1 回だけ届き、シェルは片付く。
    #[test]
    fn panic_in_sink_ends_with_panic() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut s = start_with(&pty, spec(), None, true);
        let e = s.wait_ended(Duration::from_secs(10)).expect("ended");
        assert_eq!(
            e,
            PtyEnd {
                reason: EndReason::Panic,
                code: None
            }
        );
        assert!(s.ctl.wait(2_000));
        std::thread::sleep(Duration::from_millis(300));
        assert!(s.rx.try_recv().is_err());
        assert_job_empty(&s.ctl);
    }

    // ---- 019-terminal-tabs（R-01・R-02・R-03）：セッションごとのジョブ ----

    /// コンソールから離れた子（GUI の wscript。疑似コンソールを閉じても残る）が眠るだけのスクリプト。
    fn detached_script() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("ulide_pw_{}_{n}.js", std::process::id()));
        std::fs::write(&p, "WScript.Sleep(120000);").expect("write script");
        p
    }

    /// `start` で離れた子を起動し、そのプロセス ID を返す（内側のジョブから、シェル以外を探す）。
    fn start_detached(s: &mut Session, script: &Path, shell: u32) -> u32 {
        s.ctl.write(
            format!("start \"\" wscript //nologo \"{}\"\r\n", script.display()).into_bytes(),
        );
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            s.pump_until(Duration::from_millis(50), |_| false);
            let ids = s.ctl.shared.job.get().and_then(Job::process_ids);
            if let Some(pid) = ids.and_then(|v| v.into_iter().find(|&p| p != shell)) {
                return pid;
            }
            assert!(Instant::now() < end, "離れた子が起動しない");
        }
    }

    fn wait_count(s: &mut Session, want: impl Fn(Option<usize>) -> bool, what: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while !want(s.ctl.process_count()) {
            s.pump_until(Duration::from_millis(50), |_| false);
            assert!(Instant::now() < end, "{what}: {:?}", s.ctl.process_count());
        }
    }

    fn start_ping(s: &mut Session) {
        s.ctl.write(b"ping -n 30 127.0.0.1\r\n".to_vec());
        wait_count(s, |n| n >= Some(2), "ping が起動しない");
    }

    fn has_name(names: &[String], want: &str) -> bool {
        names.iter().any(|n| n.eq_ignore_ascii_case(want))
    }

    /// PW20：2 つ起動、どちらも待機 → 両方の process_count が 1（R-01）。
    #[test]
    fn pw20_two_idle_sessions_count_one_each() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut a = start_with(&pty, spec(), None, false);
        let mut b = start_with(&pty, spec(), None, false);
        a.wait_ready();
        b.wait_ready();
        assert_eq!(a.ctl.process_count(), Some(1));
        assert_eq!(b.ctl.process_count(), Some(1));
        for s in [&mut a, &mut b] {
            s.ctl.write(b"exit\r\n".to_vec());
            assert!(s.wait_ended(Duration::from_secs(5)).is_some());
        }
    }

    /// PW21：A で ping、B は待機 → A は 2 以上で PING.EXE、B は 1 で名前なし。
    #[test]
    fn pw21_children_counted_per_session() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut a = start_with(&pty, spec(), None, false);
        let mut b = start_with(&pty, spec(), None, false);
        a.wait_ready();
        b.wait_ready();
        start_ping(&mut a);
        assert!(has_name(&a.ctl.child_names(3), "ping.exe"));
        assert_eq!(b.ctl.process_count(), Some(1));
        assert!(b.ctl.child_names(3).is_empty());
        for s in [&a, &b] {
            s.ctl.close();
        }
        for s in [&mut a, &mut b] {
            assert!(s.wait_ended(Duration::from_secs(5)).is_some());
        }
    }

    /// PW22：PW21 で A を強制終了の経路（待ち 0）で閉じる → A は 0、B は動き続けて echo に答える。
    #[test]
    fn pw22_force_kill_spares_other_session() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut a = start_with(&pty, spec(), None, false);
        let mut b = start_with(&pty, spec(), None, false);
        a.wait_ready();
        b.wait_ready();
        start_ping(&mut a);
        a.ctl.close_with_wait(0);
        let e = a.wait_ended(Duration::from_secs(4)).expect("ended in 4s");
        assert_eq!(e.reason, EndReason::ForceKilled);
        assert_job_empty(&a.ctl);
        assert_eq!(b.ctl.process_count(), Some(1), "B のシェルは生きている");
        b.ctl.write(b"set P=PW2\r\necho %P%2_OK\r\n".to_vec());
        assert!(
            b.wait_text("PW22_OK", Duration::from_secs(5)),
            "{}",
            b.text()
        );
        assert!(b.ended.is_none());
        b.ctl.write(b"exit\r\n".to_vec());
        assert!(b.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// PW23：A で離れた子を起動して閉じる → 4 秒以内に子も終わり、ForceKilled（R-02）。
    #[test]
    fn pw23_close_kills_detached_child() {
        let pty = Win32Pty::new();
        let _g = serial();
        let script = detached_script();
        let mut a = start_with(&pty, spec(), None, false);
        let shell = a.wait_ready().shell_pid;
        start_detached(&mut a, &script, shell);
        a.ctl.close();
        let e = a.wait_ended(Duration::from_secs(4));
        let empty = a.ctl.process_count();
        let _ = std::fs::remove_file(&script);
        let e = e.expect("ended in 4s");
        assert_eq!(e.reason, EndReason::ForceKilled);
        assert_eq!(empty, Some(0));
    }

    /// PW24：A で同じ子を起動して exit → 子は残り、Exited。外側のジョブを閉じると終わる（R-01・R-02）。
    #[test]
    fn pw24_exit_leaves_child_until_outer_job_closes() {
        let pty = Win32Pty::new();
        let _g = serial();
        let script = detached_script();
        let mut a = start_with(&pty, spec(), None, false);
        let shell = a.wait_ready().shell_pid;
        let child = start_detached(&mut a, &script, shell);
        // 終わるまで待つため、SYNCHRONIZE 付きで開いておく。
        // SAFETY: 自分の試験が起動した子の PID を開くだけ。
        let h = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, child) }
            .map(owned)
            .expect("OpenProcess");
        a.ctl.write(b"exit\r\n".to_vec());
        let e = a.wait_ended(Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(300));
        let alive = !wait_signaled(&h, 0);
        let count = a.ctl.process_count();
        drop(a); // 取っ手とスレッドを片付ける
        drop(pty); // 外側のジョブのハンドルが閉じる
        let gone = wait_signaled(&h, 3_000);
        if !gone {
            // SAFETY: 自分の試験が起動した子。
            let _ = unsafe { TerminateProcess(handle_of(&h), 1) };
        }
        let _ = std::fs::remove_file(&script);
        assert_eq!(
            e,
            Some(PtyEnd {
                reason: EndReason::Exited,
                code: Some(0)
            })
        );
        assert!(alive, "exit の後も子は残る（P13）");
        assert_eq!(count, Some(1));
        assert!(gone, "外側のジョブを閉じたら子が終わる（P15）");
    }

    /// PW25：3 つのうち最後の 1 つだけ終わっても false。残りにも close して wait_all → 1 つ分の時間で true（R-03）。
    #[test]
    fn pw25_wait_all_covers_all_sessions() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut v: Vec<Session> = (0..3)
            .map(|_| start_with(&pty, spec(), None, false))
            .collect();
        for s in &mut v {
            s.wait_ready();
        }
        for s in &mut v {
            start_ping(s);
        }
        // 最後に起動したものだけが終わっても、残りがある間は true にしない（直近の 1 つだけを待つ実装なら true になる）
        v[2].ctl.close();
        assert!(v[2].ctl.wait(4_000));
        assert!(!pty.wait_all(200), "残りの 2 つが動いている");
        let t0 = Instant::now();
        for s in &v[..2] {
            s.ctl.close();
        }
        assert!(pty.wait_all(4_000), "4 秒以内に全部終わる");
        let took = t0.elapsed();
        eprintln!("PW25: close ×2 → wait_all = {took:?}");
        assert!(took < Duration::from_secs(4));
        for s in &v {
            assert!(s.ctl.wait(0), "wait_all の後は全部の done が立っている");
        }
        for s in &mut v {
            assert!(s.wait_ended(Duration::from_secs(1)).is_some());
        }
    }

    /// PW26：終わったセッションの後に起動 → sessions に古い項目が残らない（R-03）。
    #[test]
    fn pw26_sessions_pruned_on_start() {
        let pty = Win32Pty::new();
        let _g = serial();
        let mut a = start_with(&pty, spec(), None, false);
        a.wait_ready();
        a.ctl.write(b"exit\r\n".to_vec());
        assert!(a.wait_ended(Duration::from_secs(5)).is_some());
        drop(a);
        assert_eq!(
            lock(&pty.sessions).len(),
            1,
            "終わっても次の起動までは残ってよい"
        );
        let mut b = start_with(&pty, spec(), None, false);
        assert_eq!(lock(&pty.sessions).len(), 1, "古い項目は除かれる");
        b.wait_ready();
        b.ctl.write(b"exit\r\n".to_vec());
        assert!(b.wait_ended(Duration::from_secs(5)).is_some());
    }

    /// 追加：`wait_all` は生きている全セッションの終了まで待つ。
    #[test]
    fn wait_all_follows_sessions() {
        let pty = Win32Pty::new();
        assert!(pty.wait_all(0), "セッションが無ければ即 true");
        let mut s = start(&pty);
        s.wait_ready();
        assert!(!pty.wait_all(0));
        s.ctl.close();
        assert!(pty.wait_all(5_000));
        assert!(s.ended.is_some() || s.wait_ended(Duration::from_secs(1)).is_some());
    }
}
