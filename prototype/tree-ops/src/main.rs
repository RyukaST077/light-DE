//! 単位 #9 T002 の試作（製品コードではない・配布物に含めない）。
//!
//! 親プロセスが一時フォルダ・subst・ごみ箱の後始末を持ち、測定は子プロセスで行う
//! （スタックあふれで子が落ちても、親の後始末は必ず走る）。
//! 画面・フォーカス・入力は一切使わない（FOF_SILENT | FOF_NOERRORUI | FOF_NOCONFIRMATION | FOFX_EARLYFAILURE）。

use std::cell::Cell;
use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{GetLogicalDrives, MOVE_FILE_FLAGS, MoveFileExW};
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows_core::{ComObject, HRESULT, Interface, PCWSTR, PWSTR, Ref, Result, implement};

const STACK_OVERFLOW: i32 = 0xC00000FDu32 as i32;
const N_BIG: usize = 10_000;
const N_SMALL: usize = 21; // 子 1 つにつき、最初の 1 回 ＋ 20 回

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

fn pwstr_take(p: PWSTR) -> String {
    let s = unsafe { p.to_string().unwrap_or_default() };
    unsafe { CoTaskMemFree(Some(p.0 as *const c_void)) };
    s
}

// ---------------------------------------------------------------- 測定の補助

fn thread_count() -> u32 {
    unsafe {
        let pid = GetCurrentProcessId();
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return 0;
        };
        let mut te = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut n = 0;
        if Thread32First(snap, &mut te).is_ok() {
            loop {
                if te.th32OwnerProcessID == pid {
                    n += 1;
                }
                if Thread32Next(snap, &mut te).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        n
    }
}

/// （PrivateWorkingSetSize, PrivateUsage）KiB
fn memory_kib() -> (u64, u64) {
    let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    unsafe {
        let _ = GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c as *mut PROCESS_MEMORY_COUNTERS_EX2 as *mut PROCESS_MEMORY_COUNTERS,
            c.cb,
        );
    }
    (c.PrivateWorkingSetSize as u64 / 1024, c.PrivateUsage as u64 / 1024)
}

fn snap(label: &str) {
    let (pws, pu) = memory_kib();
    println!("snap {label}: threads={} pws_kib={pws} private_usage_kib={pu}", thread_count());
}

/// 今のスレッドのスタックで確保（commit）された大きさ＝最も深く使った深さの目安。
/// スタックの最下部から「予約だけ」の領域の大きさを引く（その上はガードページと確保済みのページ）。
fn stack_committed() -> usize {
    unsafe {
        let mut lo = 0usize;
        let mut hi = 0usize;
        GetCurrentThreadStackLimits(&mut lo, &mut hi);
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        VirtualQuery(Some(lo as *const c_void), &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>());
        hi - (lo + mbi.RegionSize)
    }
}

// ---------------------------------------------------------------- 進捗の受け取り

#[implement(IFileOperationProgressSink)]
#[derive(Default)]
struct Sink {
    pre_calls: Cell<u32>,
    first_flags: Cell<Option<u32>>,
    cannot: Cell<bool>,
    post_hr: Cell<Option<i32>>,
}

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> Result<()> { Ok(()) }
    fn FinishOperations(&self, _h: HRESULT) -> Result<()> { Ok(()) }
    fn PreRenameItem(&self, _f: u32, _i: Ref<IShellItem>, _n: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostRenameItem(&self, _f: u32, _i: Ref<IShellItem>, _n: &PCWSTR, _h: HRESULT, _c: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreMoveItem(&self, _f: u32, _i: Ref<IShellItem>, _d: Ref<IShellItem>, _n: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostMoveItem(&self, _f: u32, _i: Ref<IShellItem>, _d: Ref<IShellItem>, _n: &PCWSTR, _h: HRESULT, _c: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreCopyItem(&self, _f: u32, _i: Ref<IShellItem>, _d: Ref<IShellItem>, _n: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostCopyItem(&self, _f: u32, _i: Ref<IShellItem>, _d: Ref<IShellItem>, _n: &PCWSTR, _h: HRESULT, _c: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreDeleteItem(&self, f: u32, _i: Ref<IShellItem>) -> Result<()> {
        self.pre_calls.set(self.pre_calls.get() + 1);
        if self.first_flags.get().is_none() {
            self.first_flags.set(Some(f));
        }
        if f & (TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32) == 0 {
            // ごみ箱に入らない＝完全削除になる → 何も消さずに中止する
            self.cannot.set(true);
            return Err(HRESULT::from_win32(ERROR_CANCELLED.0).into());
        }
        Ok(())
    }
    fn PostDeleteItem(&self, _f: u32, _i: Ref<IShellItem>, h: HRESULT, _c: Ref<IShellItem>) -> Result<()> {
        if self.post_hr.get().is_none() {
            self.post_hr.set(Some(h.0));
        }
        Ok(())
    }
    fn PreNewItem(&self, _f: u32, _d: Ref<IShellItem>, _n: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostNewItem(&self, _f: u32, _d: Ref<IShellItem>, _n: &PCWSTR, _t: &PCWSTR, _a: u32, _h: HRESULT, _c: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn UpdateProgress(&self, _t: u32, _s: u32) -> Result<()> { Ok(()) }
    fn ResetTimer(&self) -> Result<()> { Ok(()) }
    fn PauseTimer(&self) -> Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> Result<()> { Ok(()) }
}

const OP_FLAGS: FILEOPERATION_FLAGS = FILEOPERATION_FLAGS(
    FOFX_RECYCLEONDELETE.0 | FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0 | FOFX_EARLYFAILURE.0,
);
const QUIET_FLAGS: FILEOPERATION_FLAGS =
    FILEOPERATION_FLAGS(FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0 | FOFX_EARLYFAILURE.0);

#[derive(Debug, Default)]
struct RecycleReport {
    coinit: i32,
    step_err: Option<String>,
    perform: Option<i32>,
    aborted: Option<bool>,
    pre_calls: u32,
    first_flags: Option<u32>,
    cannot: bool,
    post_hr: Option<i32>,
    stack_committed: usize,
    ms: u128,
}

unsafe fn recycle_inner(w: &[u16]) -> RecycleReport {
    let mut r = RecycleReport::default();
    let t = Instant::now();
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    r.coinit = hr.0;
    let res = (|| -> Result<()> {
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            op.SetOperationFlags(OP_FLAGS)?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None)?;
            let sink = ComObject::new(Sink::default());
            let si: IFileOperationProgressSink = sink.to_interface();
            op.DeleteItem(&item, &si)?;
            r.perform = Some(match op.PerformOperations() {
                Ok(()) => 0,
                Err(e) => e.code().0,
            });
            r.aborted = op.GetAnyOperationsAborted().ok().map(|b| b.as_bool());
            r.pre_calls = sink.pre_calls.get();
            r.first_flags = sink.first_flags.get();
            r.cannot = sink.cannot.get();
            r.post_hr = sink.post_hr.get();
        }
        Ok(())
    })();
    if let Err(e) = res {
        r.step_err = Some(format!("{:#010x}", e.code().0));
    }
    r.stack_committed = stack_committed();
    if hr.is_ok() {
        unsafe { CoUninitialize() };
    }
    r.ms = t.elapsed().as_millis();
    r
}

/// 製品の形：呼ぶたびに STA のスレッドを作り、join して返す
fn recycle_on_sta(p: &Path, stack: usize) -> RecycleReport {
    let w = wide(p.as_os_str());
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || unsafe { recycle_inner(&w) })
        .expect("spawn")
        .join()
        .expect("join")
}

fn print_report(label: &str, r: &RecycleReport) {
    println!(
        "recycle {label}: ms={} coinit={:#x} err={:?} perform={:?} aborted={:?} pre_calls={} first_flags={:?} cannot={} post_hr={:?} stack_committed_kib={}",
        r.ms,
        r.coinit,
        r.step_err,
        r.perform.map(|h| format!("{h:#010x}")),
        r.aborted,
        r.pre_calls,
        r.first_flags.map(|f| format!("{f:#x}")),
        r.cannot,
        r.post_hr.map(|h| format!("{h:#010x}")),
        r.stack_committed / 1024
    );
}

// ---------------------------------------------------------------- 子プロセス

fn child_small(dir: &Path, stack: usize) {
    snap("baseline");
    let r = recycle_on_sta(&dir.join("s00.txt"), stack);
    print_report("first(s00)", &r);
    snap("after_first+0s");
    std::thread::sleep(Duration::from_secs(1));
    snap("after_first+1s");
    let t = Instant::now();
    for i in 1..N_SMALL {
        let r = recycle_on_sta(&dir.join(format!("s{i:02}.txt")), stack);
        if r.perform != Some(0) || r.aborted != Some(false) {
            print_report(&format!("s{i:02}"), &r);
        }
    }
    println!("20 more: total_ms={}", t.elapsed().as_millis());
    snap("after_21+0s");
    for s in [5u64, 15, 35, 65] {
        let done = t.elapsed().as_secs();
        if s > done {
            std::thread::sleep(Duration::from_secs(s - done));
        }
        snap(&format!("after_21+{s}s"));
    }
}

fn child_big(base: &Path, stack: usize) {
    println!("main thread stack_committed_kib={} (reference)", stack_committed() / 1024);
    snap("baseline");
    let r = recycle_on_sta(&base.join("big"), stack);
    print_report("big10k", &r);
    snap("after_big+0s");
    for i in 0..20 {
        let r = recycle_on_sta(&base.join("s2").join(format!("t{i:02}.txt")), stack);
        if r.perform != Some(0) || r.aborted != Some(false) {
            print_report(&format!("t{i:02}"), &r);
        }
    }
    snap("after_20more+0s");
    let t = Instant::now();
    for sec in [5u64, 35, 65] {
        let done = t.elapsed().as_secs();
        if sec > done {
            std::thread::sleep(Duration::from_secs(sec - done));
        }
        snap(&format!("after_20more+{sec}s"));
    }
}

fn child_subst(drive_root: &str, file: &Path, folder: &Path) {
    let w = wide(OsStr::new(drive_root));
    let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    let q = unsafe { SHQueryRecycleBinW(PCWSTR(w.as_ptr()), &mut info) };
    println!("SHQueryRecycleBinW({drive_root}) = {:?}", q.map_err(|e| format!("{:#010x}", e.code().0)));
    let mut info2 = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    let q2 = unsafe { SHQueryRecycleBinW(windows_core::w!("C:\\"), &mut info2) };
    println!("SHQueryRecycleBinW(C:\\) = {:?}", q2.map_err(|e| format!("{:#010x}", e.code().0)));
    let r = recycle_on_sta(file, 256 * 1024);
    print_report("subst-file", &r);
    println!("subst-file exists after: {}", file.exists());
    let r = recycle_on_sta(folder, 256 * 1024);
    print_report("subst-folder", &r);
    println!("subst-folder exists after: {} (child exists: {})", folder.exists(), folder.join("a.txt").exists());
}

// ---------------------------------------------------------------- ごみ箱の列挙・復元・完全削除

#[derive(Debug, Clone)]
struct BinItem {
    original: String, // 元の場所（$I の完全なパス）
    i_path: PathBuf,
    r_path: PathBuf,
}

fn current_user_sid() -> String {
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).expect("OpenProcessToken");
        let mut len = 0u32;
        let _ = GetTokenInformation(tok, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), len, &mut len)
            .expect("GetTokenInformation");
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(tu.User.Sid, &mut s).expect("ConvertSidToStringSidW");
        let out = s.to_string().unwrap_or_default();
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut c_void)));
        let _ = CloseHandle(tok);
        out
    }
}

/// $I の形式（版 2：Windows 10 以降）：0 版(i64) 8 大きさ(i64) 16 削除時刻(FILETIME) 24 文字数(u32) 28 UTF-16 のパス。
/// 版 1：24 から 260 文字の固定長。
fn parse_i(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 28 {
        return None;
    }
    let ver = i64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let (start, chars) = match ver {
        2 => (28usize, u32::from_le_bytes(bytes[24..28].try_into().ok()?) as usize),
        1 => (24usize, 260usize),
        _ => return None,
    };
    let end = (start + chars * 2).min(bytes.len());
    let u: Vec<u16> = bytes[start..end].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let n = u.iter().position(|&c| c == 0).unwrap_or(u.len());
    Some(OsString::from_wide(&u[..n]).to_string_lossy().into_owned())
}

fn under(path: &str, base: &str) -> bool {
    let p = path.to_lowercase();
    let b = base.trim_end_matches('\\').to_lowercase();
    p == b || p.starts_with(&format!("{b}\\"))
}

/// 方式 A：`<ドライブ>:\$Recycle.Bin\<SID>\$I*` を読む（COM 不要）
fn enum_by_i_files(base: &Path, sid: &str) -> Vec<BinItem> {
    let base_s = base.to_string_lossy().to_string();
    let drive = &base_s[..2];
    let dir = PathBuf::from(format!("{drive}\\$Recycle.Bin\\{sid}"));
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        println!("enum_by_i_files: cannot read {}", dir.display());
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("$I") {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        let Some(orig) = parse_i(&bytes) else { continue };
        if under(&orig, &base_s) {
            out.push(BinItem { original: orig, i_path: e.path(), r_path: dir.join(name.replacen("$I", "$R", 1)) });
        }
    }
    out
}

/// PKEY_Recycle_DeletedFrom（"元の場所"の列）＝ {9B174B33-40FF-11D2-A27E-00C04FC30871}, 2
const PKEY_DELETED_FROM: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows_core::GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 2,
};

/// 方式 B：シェルのごみ箱フォルダ（FOLDERID_RecycleBinFolder）を列挙し、元の場所の列で絞る。
/// 戻り値：（元のフォルダ, 表示名, ファイルシステム上のパス（$R））
fn enum_by_shell(base: &Path) -> Vec<(String, String, String)> {
    let base_s = base.to_string_lossy().to_string();
    std::thread::spawn(move || unsafe {
        let mut out = Vec::new();
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Result<()> {
            let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
            let en: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
            let mut total = 0;
            loop {
                let mut arr = [None];
                let mut n = 0u32;
                en.Next(&mut arr, Some(&mut n))?;
                if n == 0 {
                    break;
                }
                total += 1;
                let it = arr[0].take().unwrap();
                let it2: IShellItem2 = it.cast()?;
                let Ok(from) = it2.GetString(&PKEY_DELETED_FROM) else { continue };
                let from = pwstr_take(from);
                if under(&from, &base_s) {
                    let disp = it.GetDisplayName(SIGDN_NORMALDISPLAY).map(pwstr_take).unwrap_or_default();
                    let fs = it.GetDisplayName(SIGDN_FILESYSPATH).map(pwstr_take).unwrap_or_default();
                    out.push((from, disp, fs));
                }
            }
            println!("enum_by_shell: total items in bin={total} (only counted, others untouched)");
            Ok(())
        })();
        if let Err(e) = res {
            println!("enum_by_shell error {:#010x}", e.code().0);
        }
        if hr.is_ok() {
            CoUninitialize();
        }
        out
    })
    .join()
    .unwrap()
}

/// 復元 B：シェルの IFileOperation::MoveItem で、ごみ箱の項目を元のフォルダへ移す（画面なしのフラグ）
fn restore_by_shell(r_path: &str, dest_dir: &Path, name: &str) -> String {
    let rw = wide(OsStr::new(r_path));
    let dw = wide(dest_dir.as_os_str());
    let nw = wide(OsStr::new(name));
    std::thread::spawn(move || unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Result<String> {
            // ごみ箱フォルダの中の項目として取る（$R のファイルシステムのパスでなく）
            let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
            let en: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
            let target = OsString::from_wide(&rw[..rw.len() - 1]).to_string_lossy().to_lowercase();
            let mut found: Option<IShellItem> = None;
            loop {
                let mut arr = [None];
                let mut n = 0u32;
                en.Next(&mut arr, Some(&mut n))?;
                if n == 0 {
                    break;
                }
                let it = arr[0].take().unwrap();
                let fs = it.GetDisplayName(SIGDN_FILESYSPATH).map(pwstr_take).unwrap_or_default();
                if fs.to_lowercase() == target {
                    found = Some(it);
                    break;
                }
            }
            let Some(item) = found else { return Ok("not found".into()) };
            let dest: IShellItem = SHCreateItemFromParsingName(PCWSTR(dw.as_ptr()), None)?;
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            op.SetOperationFlags(QUIET_FLAGS)?;
            op.MoveItem(&item, &dest, PCWSTR(nw.as_ptr()), None)?;
            let p = op.PerformOperations();
            let a = op.GetAnyOperationsAborted().map(|b| b.as_bool());
            Ok(format!("perform={:?} aborted={a:?}", p.map_err(|e| format!("{:#010x}", e.code().0))))
        })();
        if hr.is_ok() {
            CoUninitialize();
        }
        res.unwrap_or_else(|e| format!("error {:#010x}", e.code().0))
    })
    .join()
    .unwrap()
}

fn permanently_delete(items: &[BinItem]) -> usize {
    let mut n = 0;
    for it in items {
        let ok_r = if it.r_path.is_dir() {
            std::fs::remove_dir_all(&it.r_path).is_ok()
        } else if it.r_path.exists() {
            std::fs::remove_file(&it.r_path).is_ok()
        } else {
            true
        };
        let ok_i = std::fs::remove_file(&it.i_path).is_ok();
        if ok_r && ok_i {
            n += 1;
        } else {
            println!("permanent delete failed: r={ok_r} i={ok_i} ({})", it.original);
        }
    }
    n
}

// ---------------------------------------------------------------- 親プロセス

struct Cleanup {
    base: PathBuf,
    sid: String,
    subst: Option<char>,
    done: bool,
}

impl Cleanup {
    fn unsubst(&mut self) {
        if let Some(d) = self.subst.take() {
            let st = Command::new("subst").arg(format!("{d}:")).arg("/d").status();
            println!("subst {d}: /d -> {st:?}");
        }
    }
    fn run(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        self.unsubst();
        let items = enum_by_i_files(&self.base, &self.sid);
        let n = permanently_delete(&items);
        println!("cleanup: permanently deleted {n}/{} test items from the bin", items.len());
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.run();
    }
}

fn run_child(args: &[&OsStr]) -> Option<i32> {
    let out = Command::new(std::env::current_exe().unwrap()).args(args).output().expect("spawn child");
    print!("{}", String::from_utf8_lossy(&out.stdout));
    eprint!("{}", String::from_utf8_lossy(&out.stderr));
    println!("  -> child exit {:?}", out.status.code().map(|c| format!("{c:#x}")));
    out.status.code()
}

fn make_files(dir: &Path, prefix: &str, n: usize) {
    std::fs::create_dir_all(dir).unwrap();
    for i in 0..n {
        let p = dir.join(format!("{prefix}{i:0w$}.txt", w = if n > 100 { 5 } else { 2 }));
        if !p.exists() {
            std::fs::write(&p, b"fn a() {}\n").unwrap();
        }
    }
}

fn free_drive_letter() -> Option<char> {
    let mask = unsafe { GetLogicalDrives() };
    ('M'..='Z').rev().find(|c| mask & (1 << (*c as u32 - 'A' as u32)) == 0)
}

fn subst_list() -> String {
    Command::new("subst").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn parent() {
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
        ^ (std::process::id() as u64) << 20;
    let base = std::env::temp_dir().join(format!("ulide-treeops-{:08x}", seed & 0xffff_ffff));
    std::fs::create_dir_all(&base).unwrap();
    // 長いパス名（8.3）を正規化しておく（元の場所の比較のため）
    let base = std::fs::canonicalize(&base).unwrap();
    let base = PathBuf::from(base.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    println!("base={}", base.display());
    let sid = current_user_sid();
    let mut guard = Cleanup { base: base.clone(), sid: sid.clone(), subst: None, done: false };

    // (3) 最初の 1 回の前後と 20 回の後（小さなファイル）
    make_files(&base.join("s"), "s", N_SMALL);
    let s_dir = base.join("s");
    println!("== child-small (stack 256 KiB)");
    run_child(&[OsStr::new("child-small"), s_dir.as_os_str(), OsStr::new("262144")]);

    // (2) 10,000 ファイルのフォルダ
    for stack in [256 * 1024usize, 1024 * 1024] {
        make_files(&base.join("big"), "f", N_BIG);
        make_files(&base.join("s2"), "t", 20);
        println!("== child-big (stack {} KiB)", stack / 1024);
        let st = stack.to_string();
        let code = run_child(&[OsStr::new("child-big"), base.as_os_str(), OsStr::new(&st)]);
        if code != Some(STACK_OVERFLOW) {
            break;
        }
        println!("stack overflow with {} KiB -> retry", stack / 1024);
    }

    // (1) subst のドライブ
    let nr = base.join("norecycle");
    std::fs::create_dir_all(nr.join("vdir")).unwrap();
    std::fs::write(nr.join("victim.txt"), b"x").unwrap();
    std::fs::write(nr.join("vdir").join("a.txt"), b"x").unwrap();
    if let Some(d) = free_drive_letter() {
        let st = Command::new("subst").arg(format!("{d}:")).arg(&nr).status();
        println!("subst {d}: {} -> {st:?}", nr.display());
        guard.subst = Some(d);
        let root = format!("{d}:\\");
        let f = format!("{d}:\\victim.txt");
        let g = format!("{d}:\\vdir");
        println!("== child-subst");
        run_child(&[OsStr::new("child-subst"), OsStr::new(&root), OsStr::new(&f), OsStr::new(&g)]);
        guard.unsubst();
        println!("subst list after /d: {:?}", subst_list().trim());
        println!(
            "norecycle files still exist: victim={} vdir/a={}",
            nr.join("victim.txt").exists(),
            nr.join("vdir").join("a.txt").exists()
        );
    } else {
        println!("no free drive letter");
    }

    // (4) ごみ箱の列挙・元の場所・復元・完全削除
    println!("== recycle bin");
    let t = Instant::now();
    let by_i = enum_by_i_files(&base, &sid);
    println!("enum_by_i_files: {} test items ({} ms)", by_i.len(), t.elapsed().as_millis());
    let t = Instant::now();
    let by_shell = enum_by_shell(&base);
    println!("enum_by_shell: {} test items ({} ms)", by_shell.len(), t.elapsed().as_millis());
    for (from, disp, fs) in by_shell.iter().take(3) {
        println!("  shell sample: from={from} name={disp} fs={fs}");
    }
    for it in by_i.iter().take(3) {
        println!("  $I sample: orig={} r={}", it.original, it.r_path.display());
    }
    let shell_fs: std::collections::HashSet<String> = by_shell.iter().map(|x| x.2.to_lowercase()).collect();
    let matched = by_i.iter().filter(|i| shell_fs.contains(&i.r_path.to_string_lossy().to_lowercase())).count();
    println!("cross-check: $R paths matched in shell listing = {matched}/{}", by_i.len());

    // 復元 A：$R を元の場所へ MoveFileEx、$I を消す
    let s00 = s_dir.join("s00.txt").to_string_lossy().to_string();
    if let Some(it) = by_i.iter().find(|i| i.original.eq_ignore_ascii_case(&s00)) {
        let rw = wide(it.r_path.as_os_str());
        let ow = wide(OsStr::new(&it.original));
        let mv = unsafe { MoveFileExW(PCWSTR(rw.as_ptr()), PCWSTR(ow.as_ptr()), MOVE_FILE_FLAGS(0)) };
        let del_i = std::fs::remove_file(&it.i_path);
        println!("restore A (MoveFileEx $R + delete $I): move={mv:?} del_i={del_i:?} exists={}", Path::new(&s00).exists());
    }
    // 復元 B：シェルの MoveItem
    let s01 = s_dir.join("s01.txt");
    if let Some(it) = by_i.iter().find(|i| i.original.eq_ignore_ascii_case(&s01.to_string_lossy())) {
        let res = restore_by_shell(&it.r_path.to_string_lossy(), &s_dir, "s01.txt");
        println!(
            "restore B (IFileOperation::MoveItem out of the bin): {res} exists={} $I_left={} $R_left={}",
            s01.exists(),
            it.i_path.exists(),
            it.r_path.exists()
        );
    }
    let left = enum_by_i_files(&base, &sid);
    let left_shell = enum_by_shell(&base);
    println!("after restores: $I items={} shell items={}", left.len(), left_shell.len());

    // 完全削除（$R ＋ $I を消す）
    let t = Instant::now();
    let n = permanently_delete(&left);
    println!("permanent delete: {n}/{} ({} ms)", left.len(), t.elapsed().as_millis());

    guard.run();
    // 検証
    let after_i = enum_by_i_files(&base, &sid).len();
    let after_shell = enum_by_shell(&base).len();
    println!("VERIFY bin test items: $I={after_i} shell={after_shell}");
    println!("VERIFY subst list: {:?}", subst_list().trim());
    println!("VERIFY base exists: {}", base.exists());
}

fn main() {
    let a: Vec<OsString> = std::env::args_os().collect();
    match a.get(1).and_then(|s| s.to_str()) {
        Some("child-small") => child_small(Path::new(&a[2]), a[3].to_str().unwrap().parse().unwrap()),
        Some("child-big") => child_big(Path::new(&a[2]), a[3].to_str().unwrap().parse().unwrap()),
        Some("child-subst") => child_subst(a[2].to_str().unwrap(), Path::new(&a[3]), Path::new(&a[4])),
        _ => parent(),
    }
}
