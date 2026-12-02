//! 単位 #11 の PW01〜PW18（specs/011-recovery-errlog/contracts/platform-recovery.md §1.2）。
//!
//! 子プロセスは、このテストの exe を `--ignored --exact pw_tests::child_main` で再起動し、環境変数
//! `ULIDE_PW_MODE` などで動作を伝える（`child_main` は環境変数が無ければ何もしない）。
//! 一時フォルダは `std::env::temp_dir()` の下で、テストの終わりに消す。ACL は Drop で必ず戻す。

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ulide_platform::clock::{Clock, filetime_to_unix_ms, unix_ms_to_filetime, utc_parts};
use ulide_platform::fs::{FsOps, LockClaim, Paths};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, ReleaseMutex, WaitForSingleObject,
};
use windows_core::{PCWSTR, w};

use crate::{Win32Clock, Win32Fs, Win32Paths, capture_frames};

static SEQ: AtomicU32 = AtomicU32::new(0);

/// 一時フォルダ（Drop で消す）。
struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("ulide-pw-test-{}-{n}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        Self(d)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `icacls /deny` を掛け、Drop で必ず外す。
struct DenyGuard {
    path: PathBuf,
    user: String,
}

impl DenyGuard {
    /// 成功しなければ `None`（この環境では ACL を変えられない）。
    fn new(path: &Path, rights: &str) -> Option<Self> {
        let user = std::env::var("USERNAME").ok()?;
        let ok = Command::new("icacls")
            .arg(path)
            .arg("/deny")
            .arg(format!("{user}:{rights}"))
            .output()
            .ok()?
            .status
            .success();
        ok.then(|| Self {
            path: path.to_path_buf(),
            user,
        })
    }
}

impl Drop for DenyGuard {
    fn drop(&mut self) {
        let _ = Command::new("icacls")
            .arg(&self.path)
            .arg("/remove:d")
            .arg(&self.user)
            .output();
    }
}

/// 子プロセス（Drop で止めて回収する）。
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn unique_mutex() -> String {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("Local\\UltraLightIDE.Test.{}.{n}", std::process::id())
}

/// このテストの exe を `child_main` だけ走らせる形で起動する。
fn spawn_child(mode: &str, envs: &[(&str, &OsString)]) -> ChildGuard {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args([
        "--ignored",
        "--exact",
        "pw_tests::child_main",
        "--nocapture",
    ])
    .env("ULIDE_PW_MODE", mode)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    for (k, v) in envs {
        c.env(k, v);
    }
    ChildGuard(c.spawn().expect("spawn child"))
}

/// 子の標準出力を `READY` の行まで読む（それまでに出た `KEY=value` の行を返す）。
fn wait_ready(child: &mut ChildGuard) -> Vec<String> {
    let out = child.0.stdout.take().expect("piped");
    let mut lines = Vec::new();
    for l in BufReader::new(out).lines() {
        let l = l.expect("read child stdout");
        if l.trim() == "READY" {
            return lines;
        }
        lines.push(l);
    }
    panic!("child exited before READY: {lines:?}");
}

fn wait_ok(mut child: ChildGuard) {
    let st = child.0.wait().unwrap();
    assert!(st.success(), "child failed: {st}");
}

/// 子プロセスの本体（`--ignored --exact pw_tests::child_main` で起動される。環境変数が無ければ何もしない）。
#[test]
#[ignore = "helper entry for child processes (PW02/PW10/PW14)"]
fn child_main() {
    let Ok(mode) = std::env::var("ULIDE_PW_MODE") else {
        return;
    };
    let env = |k: &str| std::env::var(k).unwrap();
    match mode.as_str() {
        "hold_lock" => {
            let _h = Win32Fs
                .create_lock(Path::new(&env("ULIDE_PW_PATH")), b"pid=child\n")
                .unwrap();
            println!("READY");
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        "append" => {
            let rotated = PathBuf::from(env("ULIDE_PW_ROT"));
            let n: u32 = env("ULIDE_PW_N").parse().unwrap();
            append_many(
                Path::new(&env("ULIDE_PW_PATH")),
                &rotated,
                &env("ULIDE_PW_MUTEX"),
                &env("ULIDE_PW_TAG"),
                n,
            );
        }
        "datadir" => {
            let before = shell32_loaded();
            let dir = Win32Paths.data_dir();
            let after = shell32_loaded();
            println!("BEFORE={before}");
            println!("AFTER={after}");
            println!(
                "DIR={}",
                dir.map(|p| p.display().to_string()).unwrap_or_default()
            );
            println!("READY");
        }
        other => panic!("unknown mode {other}"),
    }
}

fn shell32_loaded() -> bool {
    // SAFETY: 定数の NUL 終端文字列。読み込み済みのときだけハンドルを返す（読み込まない）。
    unsafe { GetModuleHandleW(w!("shell32.dll")) }.is_ok()
}

// ---- 行の形（200 バイト：199 文字 + 改行） --------------------------------------------

const LINE_LEN: usize = 200;

fn make_line(tag: &str, seq: u32) -> Vec<u8> {
    let mut s = format!("{tag}-{seq:05} ");
    while s.len() < LINE_LEN - 1 {
        s.push('x');
    }
    s.push('\n');
    assert_eq!(s.len(), LINE_LEN);
    s.into_bytes()
}

fn append_many(p: &Path, rotated: &Path, mutex: &str, tag: &str, n: u32) {
    for i in 0..n {
        let line = make_line(tag, i);
        Win32Fs
            .append_locked(
                p,
                &|size| size + LINE_LEN as u64 > 500_000,
                rotated,
                &line,
                mutex,
                10_000,
            )
            .unwrap_or_else(|e| panic!("append {tag}-{i}: {e}"));
    }
}

/// `error.log`・`error.1.log` を読み、各 ≤ 500,000、全行が完全で、`expected` 個の行がすべて 1 回ずつあること。
fn assert_log_intact(dir: &Path, expected: &[&str], per: u32) {
    let mut seen = HashSet::new();
    for name in ["error.1.log", "error.log"] {
        let p = dir.join(name);
        let bytes = fs::read(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(bytes.len() <= 500_000, "{name} is {} bytes", bytes.len());
        assert_eq!(bytes.len() % LINE_LEN, 0, "{name}: partial line");
        for l in bytes.chunks(LINE_LEN) {
            let t = std::str::from_utf8(l).unwrap();
            assert!(
                t.ends_with('\n') && t[..LINE_LEN - 1].ends_with("xxxx"),
                "mixed: {t}"
            );
            let key = t.split(' ').next().unwrap().to_owned();
            assert!(seen.insert(key.clone()), "duplicate {key}");
        }
    }
    for tag in expected {
        for i in 0..per {
            assert!(seen.contains(&format!("{tag}-{i:05}")), "missing {tag}-{i}");
        }
    }
    assert_eq!(seen.len(), expected.len() * per as usize);
}

fn poll_claim(p: &Path) -> LockClaim {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let c = Win32Fs.try_claim_lock(p).unwrap();
        if !matches!(c, LockClaim::InUse) || Instant::now() > end {
            return c;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---- PW01〜PW05：ロック ---------------------------------------------------------------

#[test]
fn pw01_held_lock_is_in_use_in_same_process() {
    let d = TestDir::new();
    let p = d.join("lock");
    let h = Win32Fs.create_lock(&p, b"pid=1\n").unwrap();
    assert!(matches!(
        Win32Fs.try_claim_lock(&p).unwrap(),
        LockClaim::InUse
    ));
    // 2 回目の create_lock は AlreadyExists（PF01 と同じ）
    let e = Win32Fs.create_lock(&p, b"x").unwrap_err();
    assert_eq!(e.kind, ErrorKind::AlreadyExists, "{e}");
    drop(h);
    assert!(matches!(
        Win32Fs.try_claim_lock(&p).unwrap(),
        LockClaim::Claimed(_)
    ));
}

#[test]
fn pw02_child_held_lock_is_in_use_until_killed() {
    let d = TestDir::new();
    let p = d.join("lock");
    let mut child = spawn_child(
        "hold_lock",
        &[("ULIDE_PW_PATH", &p.clone().into_os_string())],
    );
    wait_wrapped(&mut child);
    assert!(matches!(
        Win32Fs.try_claim_lock(&p).unwrap(),
        LockClaim::InUse
    ));
    child.0.kill().unwrap(); // TerminateProcess：OS がハンドルを閉じる（ADR-011）
    child.0.wait().unwrap();
    assert!(matches!(poll_claim(&p), LockClaim::Claimed(_)));
}

/// `wait_ready` は stdout を取り上げる。2 回目以降の読み取りは不要なので捨てる。
fn wait_wrapped(child: &mut ChildGuard) {
    let _ = wait_ready(child);
}

#[test]
fn pw03_claimed_lock_is_not_claimed_twice() {
    let d = TestDir::new();
    let p = d.join("lock");
    fs::write(&p, b"pid=1\n").unwrap();
    let first = Win32Fs.try_claim_lock(&p).unwrap();
    assert!(matches!(first, LockClaim::Claimed(_)));
    assert!(matches!(
        Win32Fs.try_claim_lock(&p).unwrap(),
        LockClaim::InUse
    ));
    drop(first);
    assert!(matches!(
        Win32Fs.try_claim_lock(&p).unwrap(),
        LockClaim::Claimed(_)
    ));
}

#[test]
fn pw04_missing_lock_is_missing_and_not_created() {
    let d = TestDir::new();
    let p = d.join("lock");
    assert!(matches!(
        Win32Fs.try_claim_lock(&p).unwrap(),
        LockClaim::Missing
    ));
    assert!(!p.exists(), "must not create");
    // 親フォルダが無いときも Missing
    let q = d.join("nodir").join("lock");
    assert!(matches!(
        Win32Fs.try_claim_lock(&q).unwrap(),
        LockClaim::Missing
    ));
}

#[test]
fn pw05_create_lock_content() {
    let d = TestDir::new();
    let p = d.join("lock");
    let content = format!(
        "pid={} started=2026-12-02T00:00:00.000Z\n",
        std::process::id()
    );
    let h = Win32Fs.create_lock(&p, content.as_bytes()).unwrap();
    drop(h); // 共有なしで開いているので、読むのは解除の後
    let got = fs::read_to_string(&p).unwrap();
    assert!(got.starts_with("pid="), "{got:?}");
    assert_eq!(got.lines().count(), 1);
    assert_eq!(got, content);
}

// ---- PW06・PW07：部分の列の原子的書き込み ---------------------------------------------

#[test]
fn pw06_write_atomic_parts_10mb_in_1000_parts() {
    let d = TestDir::new();
    let p = d.join("big.txt");
    let parts: Vec<Vec<u8>> = (0..1000u32)
        .map(|i| vec![(i % 251) as u8; 10_000])
        .collect();
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    let expect: Vec<u8> = parts.concat();
    Win32Fs.write_atomic_parts(&p, &refs).unwrap();
    assert_eq!(fs::read(&p).unwrap(), expect);
    // 上書き（既存）も同じ
    let small: [&[u8]; 3] = [b"a", b"", b"bc"];
    Win32Fs.write_atomic_parts(&p, &small).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"abc");
    let left: Vec<_> = fs::read_dir(&d.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(left.is_empty(), "temp files left: {left:?}");
}

#[test]
fn pw07_write_atomic_parts_in_denied_folder() {
    let d = TestDir::new();
    let existing = d.join("keep.txt");
    fs::write(&existing, b"orig").unwrap();
    let fresh = d.join("new.txt");
    {
        let Some(_g) = DenyGuard::new(&d.0, "(WD,AD)") else {
            eprintln!("icacls unavailable: skipped");
            return;
        };
        let parts: [&[u8]; 2] = [b"new ", b"content"];
        for p in [&existing, &fresh] {
            let e = Win32Fs.write_atomic_parts(p, &parts).unwrap_err();
            assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
        }
    } // ACL を戻す
    assert_eq!(fs::read(&existing).unwrap(), b"orig");
    assert!(!fresh.exists());
    let names: Vec<_> = fs::read_dir(&d.0)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

// ---- PW08〜PW12：append_locked --------------------------------------------------------

fn line_of(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

#[test]
fn pw08_append_creates_missing_logs_folder() {
    let d = TestDir::new();
    let p = d.join("logs").join("error.log");
    let rot = d.join("logs").join("error.1.log");
    let line = line_of("hello\n");
    Win32Fs
        .append_locked(&p, &|_| false, &rot, &line, &unique_mutex(), 1000)
        .unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"hello\n");
    Win32Fs
        .append_locked(&p, &|_| false, &rot, b"two\n", &unique_mutex(), 1000)
        .unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"hello\ntwo\n");
    assert!(!rot.exists());
}

/// 退避がまだ無くデータ領域の `UltraLightIDE\` も無いとき（E230）：2 段を作って書ける。
#[test]
fn pw08c_append_creates_data_area_and_logs_folders() {
    let d = TestDir::new();
    let p = d.join("UltraLightIDE").join("logs").join("error.log");
    let rot = d.join("UltraLightIDE").join("logs").join("error.1.log");
    Win32Fs
        .append_locked(&p, &|_| false, &rot, b"first\n", &unique_mutex(), 1000)
        .unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"first\n");
}

#[test]
fn pw08b_rotate_moves_current_to_rotated_and_starts_fresh() {
    let d = TestDir::new();
    let p = d.join("error.log");
    let rot = d.join("error.1.log");
    fs::write(&rot, b"old rotated\n").unwrap();
    fs::write(&p, b"current\n").unwrap();
    let m = unique_mutex();
    Win32Fs
        .append_locked(&p, &|size| size == 8, &rot, b"new\n", &m, 1000)
        .unwrap();
    assert_eq!(fs::read(&rot).unwrap(), b"current\n");
    assert_eq!(fs::read(&p).unwrap(), b"new\n");
}

#[test]
fn pw09_two_threads_append_2000_lines_each() {
    let d = TestDir::new();
    let p = d.join("logs").join("error.log");
    let rot = d.join("logs").join("error.1.log");
    let m = unique_mutex();
    std::thread::scope(|s| {
        for tag in ["A", "B"] {
            let (p, rot, m) = (&p, &rot, &m);
            s.spawn(move || append_many(p, rot, m, tag, 2000));
        }
    });
    assert_log_intact(&d.join("logs"), &["A", "B"], 2000);
}

#[test]
fn pw10_two_processes_append_2000_lines_each() {
    let d = TestDir::new();
    let p = d.join("logs").join("error.log");
    let rot = d.join("logs").join("error.1.log");
    let m = unique_mutex();
    let n = OsString::from("2000");
    let mk = |tag: &str| {
        spawn_child(
            "append",
            &[
                ("ULIDE_PW_PATH", &p.clone().into_os_string()),
                ("ULIDE_PW_ROT", &rot.clone().into_os_string()),
                ("ULIDE_PW_MUTEX", &OsString::from(&m)),
                ("ULIDE_PW_TAG", &OsString::from(tag)),
                ("ULIDE_PW_N", &n),
            ],
        )
    };
    let (a, b) = (mk("A"), mk("B"));
    wait_ok(a);
    wait_ok(b);
    assert_log_intact(&d.join("logs"), &["A", "B"], 2000);
}

/// 別のスレッドがミューテックスを取る。`release` を送ると解放して閉じる。`abandon` なら解放せずに終わる。
fn hold_mutex_in_thread(
    name: String,
    abandon: bool,
) -> (std::thread::JoinHandle<()>, std::sync::mpsc::Sender<()>) {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let (rel_tx, rel_rx) = std::sync::mpsc::channel::<()>();
    let th = std::thread::spawn(move || {
        let n: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: NUL 終端の名前。取得したハンドルはこのスレッドだけで使う。
        let h: HANDLE = unsafe { CreateMutexW(None, false, PCWSTR(n.as_ptr())) }.unwrap();
        assert_eq!(unsafe { WaitForSingleObject(h, INFINITE) }.0, 0);
        ready_tx.send(()).unwrap();
        if abandon {
            return; // 解放せずにスレッドが終わる（ハンドルも閉じない：放棄されたミューテックス）
        }
        let _ = rel_rx.recv();
        // SAFETY: 取得したスレッドから解放して閉じる。
        unsafe {
            let _ = ReleaseMutex(h);
            let _ = CloseHandle(h);
        }
    });
    ready_rx.recv().unwrap();
    (th, rel_tx)
}

#[test]
fn pw11_held_mutex_times_out_with_locked() {
    let d = TestDir::new();
    let p = d.join("logs").join("error.log");
    let rot = d.join("logs").join("error.1.log");
    let m = unique_mutex();
    let (th, release) = hold_mutex_in_thread(m.clone(), false);
    let t0 = Instant::now();
    let e = Win32Fs
        .append_locked(&p, &|_| false, &rot, b"x\n", &m, 200)
        .unwrap_err();
    let el = t0.elapsed();
    assert_eq!(e.kind, ErrorKind::Locked, "{e}");
    assert!(
        el >= Duration::from_millis(150) && el < Duration::from_millis(1500),
        "{el:?}"
    );
    assert!(!p.exists(), "nothing written");
    release.send(()).unwrap();
    th.join().unwrap();
    Win32Fs
        .append_locked(&p, &|_| false, &rot, b"x\n", &m, 200)
        .unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"x\n");
}

#[test]
fn pw12_abandoned_mutex_is_acquired() {
    let d = TestDir::new();
    let p = d.join("logs").join("error.log");
    let rot = d.join("logs").join("error.1.log");
    let m = unique_mutex();
    let (th, _release) = hold_mutex_in_thread(m.clone(), true);
    th.join().unwrap(); // 持ち主が解放せずに終了した
    Win32Fs
        .append_locked(&p, &|_| false, &rot, b"after abandon\n", &m, 200)
        .unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"after abandon\n");
}

// ---- PW13：delete_file・remove_dir -----------------------------------------------------

#[test]
fn pw13_delete_file_and_remove_dir() {
    let d = TestDir::new();
    let f = d.join("f.txt");
    fs::write(&f, b"x").unwrap();
    Win32Fs.delete_file(&f).unwrap();
    assert!(!f.exists());
    assert_eq!(
        Win32Fs.delete_file(&f).unwrap_err().kind,
        ErrorKind::NotFound
    );

    let empty = d.join("empty");
    fs::create_dir(&empty).unwrap();
    Win32Fs.remove_dir(&empty).unwrap();
    assert!(!empty.exists());

    let full = d.join("full");
    fs::create_dir(&full).unwrap();
    fs::write(full.join("a"), b"x").unwrap();
    let e: PlatformError = Win32Fs.remove_dir(&full).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Io, "{e}");
    assert_eq!(e.code, 145, "ERROR_DIR_NOT_EMPTY");
    assert!(full.join("a").exists());
}

// ---- PW14・PW15：データ領域 -----------------------------------------------------------

#[test]
fn pw14_data_dir_from_env_does_not_load_shell32() {
    let local = OsString::from(r"C:\x\y");
    let mut child = spawn_child("datadir", &[("LOCALAPPDATA", &local)]);
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.0.stdout.take().unwrap(), &mut out).unwrap();
    wait_ok(child);
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    let get = |k: &str| {
        lines
            .iter()
            .find_map(|l| l.strip_prefix(format!("{k}=").as_str()))
            .unwrap_or_else(|| panic!("{k} missing in {lines:?}"))
            .to_owned()
    };
    assert_eq!(get("DIR"), r"C:\x\y\UltraLightIDE");
    // 呼ぶ前に読み込まれていない（この exe が shell32 を静的に取り込んでいない）ことと、呼んだ後も同じこと
    assert_eq!(get("BEFORE"), "false", "test exe already imports shell32");
    assert_eq!(get("AFTER"), "false", "data_dir loaded shell32");
    assert!(
        !Path::new(r"C:\x\y\UltraLightIDE").exists(),
        "must not create"
    );
}

fn known_local_app_data_direct() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: 既知のフォルダ ID。返る文字列は 1 回だけ `CoTaskMemFree` する。
    unsafe {
        let s = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).unwrap();
        let p = PathBuf::from(OsString::from_wide(s.as_wide()));
        CoTaskMemFree(Some(s.0.cast_const().cast()));
        p
    }
}

#[test]
fn pw15_data_dir_falls_back_to_known_folder() {
    let expect = known_local_app_data_direct().join("UltraLightIDE");
    assert!(expect.is_absolute());
    assert_eq!(crate::paths::data_dir_from(None), Some(expect.clone()));
    assert_eq!(
        crate::paths::data_dir_from(Some(OsString::from(r"relative\dir"))),
        Some(expect.clone())
    );
    assert_eq!(
        crate::paths::data_dir_from(Some(OsString::new())),
        Some(expect)
    );
    // 絶対パスならそのまま使う
    assert_eq!(
        crate::paths::data_dir_from(Some(OsString::from(r"D:\data"))),
        Some(PathBuf::from(r"D:\data\UltraLightIDE"))
    );
    // `Paths::data_dir` は同じ値を何度でも返す（OnceLock）
    assert_eq!(Win32Paths.data_dir(), Win32Paths.data_dir());
    assert!(Win32Paths.data_dir().is_some());
}

// ---- PW16〜PW18：診断 -----------------------------------------------------------------

#[test]
fn pw16_capture_frames_names_this_exe_without_folder() {
    let frames = capture_frames(0, 64);
    assert!(!frames.is_empty());
    let exe = std::env::current_exe().unwrap();
    let exe_name = exe.file_name().unwrap().to_string_lossy().into_owned();
    let first = &frames[0];
    assert!(
        first.module.eq_ignore_ascii_case(&exe_name),
        "{first:?} vs {exe_name}"
    );
    assert!(first.offset > 0);
    for f in &frames {
        assert!(
            !f.module.contains(['\\', '/', ':']),
            "folder part leaked: {f:?}"
        );
        assert!(!f.module.is_empty());
        if f.module != "?" {
            assert!(f.offset > 0);
        }
    }
}

#[test]
fn pw17_capture_frames_respects_max() {
    let f = capture_frames(0, 3);
    assert!(!f.is_empty() && f.len() <= 3, "{}", f.len());
    assert!(capture_frames(0, 0).is_empty());
    // skip は呼び出し側から数える
    let all = capture_frames(0, 64);
    let skipped = capture_frames(1, 64);
    assert!(skipped.len() < all.len() || all.len() == 64);
}

#[test]
fn pw18_local_parts_matches_file_time_to_local_file_time() {
    let c = Win32Clock;
    // 2026-01-15T03:04:05Z、2026-07-15T12:00:00Z、1970-01-02T00:00:00Z
    for ms in [1_768_446_245_000u64, 1_784_116_800_000, 86_400_000] {
        let ft = unix_ms_to_filetime(ms);
        let src = FILETIME {
            dwLowDateTime: ft as u32,
            dwHighDateTime: (ft >> 32) as u32,
        };
        let mut local = FILETIME::default();
        unsafe { FileTimeToLocalFileTime(&src, &mut local) }.unwrap();
        let l = (u64::from(local.dwHighDateTime) << 32) | u64::from(local.dwLowDateTime);
        let expected = utc_parts(filetime_to_unix_ms(l));
        assert_eq!(c.local_parts(ms), expected, "ms={ms}");
        // バイアスは 15 分の倍数で ±14 時間以内
        let off_s = (l as i64 - ft as i64) / 10_000_000;
        assert_eq!(off_s % 900, 0, "{off_s}");
        assert!(off_s.abs() <= 14 * 3600, "{off_s}");
    }
    let now = c.now_unix_ms();
    let sys = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(now.abs_diff(sys) < 5_000);
    // 範囲外でも落ちない
    let _ = c.local_parts(u64::MAX);
}
