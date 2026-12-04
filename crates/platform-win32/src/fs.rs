//! M-028 の部分集合：`Win32Fs`（`FsOps` の Win32 実装。単位 #3、IF-009 §3.2・§3.3、BRL-001・BRL-003）。
//!
//! 保存の手順の論理は `atomic.rs`（OS 非依存）、OS 呼び出しは `win32_steps.rs`。
//! ここは読み込み（`read_file`）と状態の取得（`stat`）、2 つをつなぐ `FsOps` の実装。

mod atomic;
mod list;
mod lock;
mod ops;
mod win32_steps;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use ulide_platform::fs::{Baseline, FileRead, FileStat, FsOps, LockClaim, LockHandle, SaveOutcome};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY,
    FILE_BEGIN, FILE_FLAG_SEQUENTIAL_SCAN, FILE_TYPE_DISK, FILE_WRITE_DATA, GetFileAttributesW,
    GetFileInformationByHandle, GetFileSizeEx, GetFileType, OPEN_EXISTING, ReadFile,
    SetFilePointerEx,
};
use windows_core::PCWSTR;

use crate::error::{ERROR_ACCESS_DENIED, ERROR_INVALID_NAME, from_windows_error, win32_code};
use win32_steps::{SHARE_ALL, Win32Steps, filetime_u64, final_path_of, stat_path, wide};

/// 1 回の `ReadFile` の大きさ。進捗の通知間隔でもある（I-002）。
const CHUNK: usize = 1 << 20;
/// これを超えるファイルだけ進捗を通知する（1 MB：10 進）。
const PROGRESS_MIN: u64 = 1_000_000;
/// 読み込み中にサイズが変わったときのやり直しの回数（IF-009 §3.2 の 3）。
const READ_ATTEMPTS: usize = 3;

/// `FsOps` の Win32 実装（M-028 §4.2・§4.3・§4.9）。状態を持たない（`Send + Sync`）。
///
/// - `read_file`：BRL-001 の C1・C2・C4 の OS 側（権限・ロック・サイズ・読み取り専用の判定）
/// - `write_atomic`：BRL-003（一時ファイル → 単一のリネーム（`MoveFileExW`）、失敗しても保存前の内容を保つ）
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32Fs;

impl FsOps for Win32Fs {
    fn read_file(
        &self,
        p: &Path,
        limit: u64,
        progress: &dyn Fn(u64, u64),
    ) -> Result<FileRead, PlatformError> {
        read_file(p, limit, progress)
    }

    fn stat(&self, p: &Path) -> Result<FileStat, PlatformError> {
        stat_path(p)
    }

    fn write_atomic(
        &self,
        p: &Path,
        bytes: &[u8],
        expected: Option<Baseline>,
    ) -> Result<SaveOutcome, PlatformError> {
        atomic::atomic_save(&mut Win32Steps::new(), p, bytes, expected)
    }
    fn list_dir(
        &self,
        p: &Path,
        chunk: &mut dyn FnMut(Vec<ulide_platform::fs::DirEntry>),
    ) -> Result<(), PlatformError> {
        list::list_dir(p, chunk)
    }

    // 単位 #9（M-028 §4.5、contracts/platform-fileops-recycle.md §1）：`ops.rs`
    fn create_file(&self, p: &Path) -> Result<(), PlatformError> {
        ops::create_file(p)
    }
    fn create_dir(&self, p: &Path) -> Result<(), PlatformError> {
        ops::create_dir(p)
    }
    fn rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        ops::rename(from, to)
    }
    fn delete_permanent(&self, p: &Path) -> Result<(), PlatformError> {
        ops::delete_permanent(p)
    }

    // 単位 #11（M-028 §4.5〜4.7、contracts/platform-recovery.md §1）
    fn delete_file(&self, p: &Path) -> Result<(), PlatformError> {
        ops::delete_file(p)
    }
    fn remove_dir(&self, p: &Path) -> Result<(), PlatformError> {
        ops::remove_dir(p)
    }
    fn write_atomic_stream(
        &self,
        p: &Path,
        parts: &mut dyn Iterator<Item = &[u8]>,
    ) -> Result<(), PlatformError> {
        atomic::atomic_replace_parts(&mut Win32Steps::new(), p, parts)
    }
    fn append_locked(
        &self,
        p: &Path,
        rotate: &dyn Fn(u64) -> bool,
        rotated: &Path,
        line: &[u8],
        mutex: &str,
        wait_ms: u32,
    ) -> Result<(), PlatformError> {
        lock::append_locked(p, rotate, rotated, line, mutex, wait_ms)
    }
    fn create_lock(&self, p: &Path, content: &[u8]) -> Result<LockHandle, PlatformError> {
        lock::create_lock(p, content)
    }
    fn try_claim_lock(&self, p: &Path) -> Result<LockClaim, PlatformError> {
        lock::try_claim_lock(p)
    }
}

fn invalid_name(code: u32, p: &Path) -> PlatformError {
    PlatformError::new(ErrorKind::InvalidName, code, Some(p.to_path_buf()))
}

fn is_directory(w: &[u16]) -> bool {
    // SAFETY: `w` は NUL 終端。
    let a = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
    a != u32::MAX && a & FILE_ATTRIBUTE_DIRECTORY.0 != 0
}

fn file_size(h: HANDLE, p: &Path) -> Result<u64, PlatformError> {
    let mut size = 0i64;
    // SAFETY: 開いているハンドルと書き込み先。
    unsafe { GetFileSizeEx(h, &mut size) }.map_err(|e| from_windows_error(&e, Some(p)))?;
    Ok(size.max(0) as u64)
}

/// 書き込みで開けないか（I-19）。共有違反などは読み取り専用に数えない。
fn cannot_open_for_write(w: &[u16]) -> bool {
    // SAFETY: `w` は NUL 終端。開けたらすぐ閉じる（書かない）。
    let r = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            FILE_WRITE_DATA.0,
            SHARE_ALL,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    };
    match r {
        // SAFETY: 直前に開いた有効なハンドル。Drop で閉じる。
        Ok(h) => {
            drop(unsafe { OwnedHandle::from_raw_handle(h.0) });
            false
        }
        Err(e) => win32_code(e.code().0 as u32) == ERROR_ACCESS_DENIED,
    }
}

/// 全体を読む。`size` バイトを 1 MiB ずつ読み、読み終えた後にサイズが変わっていれば
/// `None`（呼び出し側がやり直す）。
fn read_all(
    h: HANDLE,
    p: &Path,
    size: u64,
    progress: &dyn Fn(u64, u64),
) -> Result<Option<Vec<u8>>, PlatformError> {
    let total = size as usize;
    let mut buf = vec![0u8; total];
    let mut done = 0usize;
    while done < total {
        let end = total.min(done + CHUNK);
        let mut n = 0u32;
        // SAFETY: `buf[done..end]` は初期化済みの書き込み可能なスライス。
        unsafe { ReadFile(h, Some(&mut buf[done..end]), Some(&mut n), None) }
            .map_err(|e| from_windows_error(&e, Some(p)))?;
        if n == 0 {
            return Ok(None); // 予想より短い（読み込み中に縮んだ）
        }
        done += n as usize;
        if size > PROGRESS_MIN {
            progress(done as u64, size);
        }
    }
    // 読み終えた後にもサイズが同じか（読んでいる間に伸びた場合の検出）
    Ok((file_size(h, p)? == size).then_some(buf))
}

fn read_file(p: &Path, limit: u64, progress: &dyn Fn(u64, u64)) -> Result<FileRead, PlatformError> {
    let w = wide(p);
    // 1. 共有すべて・順次読み。フォルダは `ERROR_ACCESS_DENIED` になるので属性で見分ける。
    // SAFETY: `w` は NUL 終端。
    let opened = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            GENERIC_READ.0,
            SHARE_ALL,
            None,
            OPEN_EXISTING,
            FILE_FLAG_SEQUENTIAL_SCAN,
            None,
        )
    };
    let h = match opened {
        // SAFETY: 直前に開いた有効なハンドルの所有権を取る（Drop で閉じる）。
        Ok(h) => unsafe { OwnedHandle::from_raw_handle(h.0) },
        Err(e) => {
            let err = from_windows_error(&e, Some(p));
            return Err(if err.code == ERROR_ACCESS_DENIED && is_directory(&w) {
                invalid_name(ERROR_ACCESS_DENIED, p)
            } else {
                err
            });
        }
    };
    let h = HANDLE(h.as_raw_handle());
    // デバイス（コンソール・パイプなど）は読まない。
    // SAFETY: 開いているハンドル。
    if unsafe { GetFileType(h) } != FILE_TYPE_DISK {
        return Err(invalid_name(ERROR_INVALID_NAME, p));
    }

    // 2・3. サイズを読む前に判定し、全体を読む（変化があれば最大 3 回やり直す）
    let mut bytes = None;
    for attempt in 0..READ_ATTEMPTS {
        let size = file_size(h, p)?;
        if size > limit {
            return Err(PlatformError::new(
                ErrorKind::TooLarge,
                0,
                Some(p.to_path_buf()),
            ));
        }
        if attempt > 0 {
            // SAFETY: 開いているハンドル。先頭へ戻す。
            unsafe { SetFilePointerEx(h, 0, None, FILE_BEGIN) }
                .map_err(|e| from_windows_error(&e, Some(p)))?;
        }
        if let Some(b) = read_all(h, p, size, progress)? {
            bytes = Some(b);
            break;
        }
    }
    let Some(bytes) = bytes else {
        return Err(PlatformError::new(ErrorKind::Io, 0, Some(p.to_path_buf())));
    };

    // 5. 基準値と最終的なパス
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 開いているハンドルと書き込み先。
    unsafe { GetFileInformationByHandle(h, &mut info) }
        .map_err(|e| from_windows_error(&e, Some(p)))?;
    let baseline = Baseline {
        mtime: filetime_u64(info.ftLastWriteTime),
        size: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
    };
    let final_path = final_path_of(h).unwrap_or_else(|| p.to_path_buf());

    // 4. 読み取り専用（I-19）：属性、または書き込みで開けない（共有違反は含めない）
    let read_only =
        info.dwFileAttributes & FILE_ATTRIBUTE_READONLY.0 != 0 || cannot_open_for_write(&w);

    Ok(FileRead {
        bytes,
        read_only,
        baseline,
        final_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN, GetFileAttributesW as GetAttr,
        SetFileAttributesW,
    };

    static SEQ: AtomicU32 = AtomicU32::new(0);

    /// 一時フォルダ（Drop で消す）。
    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let d = std::env::temp_dir().join(format!("ulide-fs-test-{}-{n}", std::process::id()));
            fs::create_dir_all(&d).unwrap();
            Self(d)
        }

        fn file(&self, name: &str, content: &[u8]) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, content).unwrap();
            p
        }

        fn leftovers(&self) -> Vec<String> {
            fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.contains(".tmp-") || n.contains(".bak-"))
                .collect()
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

    /// `icacls /grant` を掛け、Drop で必ず外す。
    struct GrantGuard {
        path: PathBuf,
        user: String,
    }

    /// 明示の ACE を足す相手：BUILTIN の Users グループ（既知の SID で指定。表示名は言語で変わる）。
    /// 実行ユーザーにすると、そのユーザーの明示の ACE（GitHub の Windows ランナーの一時フォルダ下では
    /// `runneradmin:(F)`）に権限がまとめられて、新しい ACE が現れない
    const GRANT_TO: &str = "*S-1-5-32-545";

    impl GrantGuard {
        /// 成功しなければ `None`（この環境では ACL を変えられない）。
        fn new(path: &Path, rights: &str) -> Option<Self> {
            let user = GRANT_TO.to_owned();
            let ok = Command::new("icacls")
                .arg(path)
                .arg("/grant")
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

    impl Drop for GrantGuard {
        fn drop(&mut self) {
            let _ = Command::new("icacls")
                .arg(&self.path)
                .arg("/remove:g")
                .arg(&self.user)
                .output();
        }
    }

    /// `icacls <path>` の出力のうち、継承でない（`(I)` を含まない）ACE の行。
    fn explicit_aces(p: &Path) -> Vec<String> {
        let out = Command::new("icacls").arg(p).output().unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains(":(") && !l.contains("(I)"))
            .map(|l| l.trim().to_owned())
            .collect()
    }

    fn no_progress() -> impl Fn(u64, u64) {
        |_, _| {}
    }

    fn read(p: &Path) -> Result<FileRead, PlatformError> {
        Win32Fs.read_file(p, 50_000_000, &no_progress())
    }

    const JA: &str = "日本語のテキスト\r\n二行目 ✓\n";

    #[test]
    fn read_then_write_atomic_roundtrip_keeps_attributes() {
        let d = TestDir::new();
        let p = d.file("ja.txt", JA.as_bytes());
        let wp = wide(&p);
        // SAFETY: テスト用ファイルの属性を変える。
        unsafe {
            SetFileAttributesW(
                PCWSTR(wp.as_ptr()),
                FILE_ATTRIBUTE_ARCHIVE | FILE_ATTRIBUTE_HIDDEN,
            )
        }
        .unwrap();
        let created = fs::metadata(&p).unwrap().created().unwrap();

        let r = read(&p).unwrap();
        assert_eq!(r.bytes, JA.as_bytes());
        assert!(!r.read_only);
        assert_eq!(r.baseline.size, JA.len() as u64);
        assert_eq!(
            r.final_path.to_string_lossy().to_lowercase(),
            fs::canonicalize(&p)
                .unwrap()
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_lowercase()
        );

        // 1 バイトだけ変える（最後の改行 → 空白）
        let mut changed = r.bytes.clone();
        *changed.last_mut().unwrap() = b' ';
        std::thread::sleep(std::time::Duration::from_millis(40));
        let out = Win32Fs
            .write_atomic(&p, &changed, Some(r.baseline))
            .unwrap();
        let SaveOutcome::Saved(b) = out else {
            panic!("{out:?}")
        };

        assert_eq!(fs::read(&p).unwrap(), changed);
        assert_eq!(b, read(&p).unwrap().baseline);
        assert_ne!(b.mtime, r.baseline.mtime);
        assert_eq!(fs::metadata(&p).unwrap().created().unwrap(), created);
        // SAFETY: `wp` は NUL 終端。
        let attrs = unsafe { GetAttr(PCWSTR(wp.as_ptr())) };
        assert_ne!(attrs & FILE_ATTRIBUTE_ARCHIVE.0, 0, "archive kept");
        assert_ne!(attrs & FILE_ATTRIBUTE_HIDDEN.0, 0, "hidden kept");
        assert!(d.leftovers().is_empty(), "{:?}", d.leftovers());
        // 後始末（隠しファイルは remove_dir_all で消える）
    }

    #[test]
    fn write_atomic_keeps_explicit_ace() {
        let d = TestDir::new();
        let p = d.file("acl.txt", b"v1");
        let before = explicit_aces(&p);
        let Some(_g) = GrantGuard::new(&p, "(R)") else {
            eprintln!("icacls unavailable: skipped");
            return;
        };
        // 表示名で探さず（言語・環境で変わる）、付けた前後の明示の ACE の一覧で判定する
        let granted = explicit_aces(&p);
        assert_ne!(granted, before, "precondition: an explicit ACE was added");
        let has = |p: &Path| explicit_aces(p) == granted;

        let base = read(&p).unwrap().baseline;
        Win32Fs.write_atomic(&p, b"version 2", Some(base)).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"version 2");
        assert!(has(&p), "explicit ACE kept: {:?}", explicit_aces(&p));
        assert!(d.leftovers().is_empty(), "{:?}", d.leftovers());
    }

    #[test]
    fn write_to_readonly_target_is_permission_denied_and_unchanged() {
        let d = TestDir::new();
        let p = d.file("ro.txt", b"orig");
        let mut perm = fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&p, perm).unwrap();
        let r = read(&p).unwrap();
        assert!(r.read_only);

        let e = Win32Fs
            .write_atomic(&p, b"new content", Some(r.baseline))
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
        assert_eq!(fs::read(&p).unwrap(), b"orig");
        assert!(d.leftovers().is_empty(), "{:?}", d.leftovers());

        let mut perm = fs::metadata(&p).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(&p, perm).unwrap();
    }

    #[test]
    fn write_atomic_creates_new_file_and_does_not_create_folders() {
        let d = TestDir::new();
        let p = d.0.join("new.txt");
        let out = Win32Fs.write_atomic(&p, b"x", None).unwrap();
        assert!(matches!(out, SaveOutcome::Saved(b) if b.size == 1));
        assert_eq!(fs::read(&p).unwrap(), b"x");
        // 開いた後に消えたファイル：expected があっても新規として作る
        fs::remove_file(&p).unwrap();
        let out = Win32Fs
            .write_atomic(&p, b"yy", Some(Baseline { mtime: 1, size: 1 }))
            .unwrap();
        assert!(matches!(out, SaveOutcome::Saved(b) if b.size == 2));
        assert!(d.leftovers().is_empty());

        // フォルダが無い：NotFound、作らない
        let missing = d.0.join("no-such-dir").join("f.txt");
        let e = Win32Fs.write_atomic(&missing, b"x", None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert!(!d.0.join("no-such-dir").exists());
    }

    #[test]
    fn stale_expected_is_externally_modified_and_writes_nothing() {
        let d = TestDir::new();
        let p = d.file("a.txt", b"v1");
        let base = read(&p).unwrap().baseline;
        fs::write(&p, b"changed by someone else").unwrap();
        let out = Win32Fs.write_atomic(&p, b"mine", Some(base)).unwrap();
        let SaveOutcome::ExternallyModified(st) = out else {
            panic!("{out:?}")
        };
        assert!(st.exists && !st.is_dir);
        assert_eq!(st.size, "changed by someone else".len() as u64);
        assert_eq!(fs::read(&p).unwrap(), b"changed by someone else");
        assert!(d.leftovers().is_empty());
    }

    #[test]
    fn read_not_found_and_directory() {
        let d = TestDir::new();
        let e = read(&d.0.join("nope.txt")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(e.path.as_deref(), Some(d.0.join("nope.txt").as_path()));
        let e = read(&d.0.join("nope").join("x.txt")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);

        let e = read(&d.0).unwrap_err();
        assert_eq!(e.kind, ErrorKind::InvalidName, "folder is InvalidName");
    }

    #[test]
    fn read_too_large_before_reading() {
        let d = TestDir::new();
        let p = d.file("big.txt", &vec![b'a'; 1000]);
        let calls = RefCell::new(0);
        let e = Win32Fs
            .read_file(&p, 999, &|_, _| *calls.borrow_mut() += 1)
            .unwrap_err();
        assert_eq!((e.kind, e.code), (ErrorKind::TooLarge, 0));
        assert_eq!(*calls.borrow(), 0);
        // 境界：ちょうど limit は読める
        assert_eq!(
            Win32Fs
                .read_file(&p, 1000, &no_progress())
                .unwrap()
                .bytes
                .len(),
            1000
        );
    }

    #[test]
    fn read_progress_every_mib_only_above_one_megabyte() {
        let d = TestDir::new();
        let calls = RefCell::new(Vec::new());
        let small = d.file("s.bin", &vec![1u8; 1_000_000]);
        let r = Win32Fs
            .read_file(&small, u64::MAX, &|a, b| calls.borrow_mut().push((a, b)))
            .unwrap();
        assert_eq!(r.bytes.len(), 1_000_000);
        assert!(calls.borrow().is_empty(), "1,000,000 bytes: no progress");

        let big = d.file("b.bin", &vec![2u8; 2_500_000]);
        let r = Win32Fs
            .read_file(&big, u64::MAX, &|a, b| calls.borrow_mut().push((a, b)))
            .unwrap();
        assert_eq!(r.bytes.len(), 2_500_000);
        assert!(r.bytes.iter().all(|&b| b == 2));
        assert_eq!(
            *calls.borrow(),
            vec![
                (1_048_576, 2_500_000),
                (2_097_152, 2_500_000),
                (2_500_000, 2_500_000)
            ]
        );
    }

    #[test]
    fn read_empty_file() {
        let d = TestDir::new();
        let p = d.file("e.txt", b"");
        let r = read(&p).unwrap();
        assert!(r.bytes.is_empty());
        assert_eq!(r.baseline.size, 0);
    }

    #[test]
    fn read_locked_is_locked() {
        let d = TestDir::new();
        let p = d.file("l.txt", b"locked");
        let _held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        let e = read(&p).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked, "{e}");
    }

    #[test]
    fn write_to_locked_file_is_locked_or_denied_and_unchanged() {
        let d = TestDir::new();
        let p = d.file("l.txt", b"orig");
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        let e = Win32Fs.write_atomic(&p, b"new", None);
        drop(held);
        // 共有なしで開かれた元のファイルは置換できない（共有違反 → Locked など）
        let e = e.unwrap_err();
        assert!(
            matches!(e.kind, ErrorKind::Locked | ErrorKind::PermissionDenied),
            "{e}"
        );
        assert_eq!(fs::read(&p).unwrap(), b"orig");
        assert!(d.leftovers().is_empty(), "{:?}", d.leftovers());
    }

    #[test]
    fn read_permission_denied() {
        let d = TestDir::new();
        let p = d.file("secret.txt", b"x");
        let Some(_g) = DenyGuard::new(&p, "(R)") else {
            eprintln!("icacls unavailable: skipped");
            return;
        };
        let e = read(&p).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
    }

    #[test]
    fn readonly_attribute_and_write_deny_are_read_only() {
        let d = TestDir::new();
        let p = d.file("ro.txt", b"x");
        assert!(!read(&p).unwrap().read_only);
        let mut perm = fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&p, perm).unwrap();
        assert!(read(&p).unwrap().read_only, "READONLY attribute");
        let mut perm = fs::metadata(&p).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(&p, perm).unwrap();
        assert!(!read(&p).unwrap().read_only);

        let q = d.file("acl.txt", b"x");
        // `(W)` は READ_CONTROL・SYNCHRONIZE も拒否して読めなくなるので、書き込みの権利だけを拒否する
        let Some(_g) = DenyGuard::new(&q, "(WD,AD)") else {
            eprintln!("icacls unavailable: skipped");
            return;
        };
        let r = read(&q).unwrap();
        assert!(r.read_only, "write denied by ACL");
        assert_eq!(r.bytes, b"x");
    }

    #[test]
    fn sharing_violation_for_write_probe_is_not_read_only() {
        let d = TestDir::new();
        let p = d.file("shared.txt", b"x");
        // 他のプロセスが「読みだけ共有」で開いている：書き込みの確認は共有違反になるが、
        // 読み取り専用には数えない（I-19）。
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ
            .open(&p)
            .unwrap();
        let r = read(&p).unwrap();
        assert!(!r.read_only);
        assert_eq!(r.bytes, b"x");
    }

    #[test]
    fn write_in_denied_folder_is_permission_denied_and_unchanged() {
        let d = TestDir::new();
        let p = d.file("f.txt", b"orig");
        let Some(_g) = DenyGuard::new(&d.0, "(WD,AD)") else {
            eprintln!("icacls unavailable: skipped");
            return;
        };
        let e = Win32Fs.write_atomic(&p, b"new content", None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
        assert_eq!(fs::read(&p).unwrap(), b"orig", "never overwritten directly");
        assert!(d.leftovers().is_empty());
    }

    #[test]
    fn stat_reports_existence_and_attributes() {
        let d = TestDir::new();
        let p = d.file("s.txt", b"abc");
        let st = Win32Fs.stat(&p).unwrap();
        assert!(st.exists && !st.is_dir && !st.readonly_attr);
        assert_eq!(st.size, 3);
        assert_eq!(st.baseline(), read(&p).unwrap().baseline);
        assert!(Win32Fs.stat(&d.0).unwrap().is_dir);
        assert!(!Win32Fs.stat(&d.0.join("none")).unwrap().exists);
        assert!(
            !Win32Fs
                .stat(&d.0.join("none").join("deeper"))
                .unwrap()
                .exists
        );
    }

    #[test]
    fn write_atomic_to_directory_is_rejected() {
        let d = TestDir::new();
        let sub = d.0.join("sub");
        fs::create_dir(&sub).unwrap();
        let e = Win32Fs.write_atomic(&sub, b"x", None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        assert!(d.leftovers().is_empty());
    }

    #[test]
    #[ignore = "シンボリックリンクの作成に開発者モードか管理者権限が要る（I-17）"]
    fn write_atomic_through_symlink_replaces_target_and_keeps_link() {
        let d = TestDir::new();
        let sub = d.0.join("real");
        fs::create_dir(&sub).unwrap();
        let real = sub.join("t.txt");
        fs::write(&real, b"orig").unwrap();
        let link = d.0.join("link.txt");
        std::os::windows::fs::symlink_file(&real, &link).unwrap();

        let r = read(&link).unwrap();
        assert_eq!(
            r.final_path.to_string_lossy().to_lowercase(),
            fs::canonicalize(&real)
                .unwrap()
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_lowercase()
        );
        Win32Fs
            .write_atomic(&link, b"updated", Some(r.baseline))
            .unwrap();
        assert_eq!(fs::read(&real).unwrap(), b"updated");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(d.leftovers().is_empty());
        assert!(
            fs::read_dir(&d.0).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp-"))
        );
    }

    #[test]
    fn long_path_roundtrip() {
        let d = TestDir::new();
        let mut dir = d.0.clone();
        while dir.as_os_str().len() < 280 {
            dir.push("d".repeat(40));
        }
        let long_dir = PathBuf::from(format!(r"\\?\{}", dir.display()));
        fs::create_dir_all(&long_dir).unwrap();
        let p = dir.join("long.txt"); // 接頭辞なしで渡しても通る
        assert!(p.as_os_str().len() >= 260);
        Win32Fs.write_atomic(&p, b"long", None).unwrap();
        let r = read(&p).unwrap();
        assert_eq!(r.bytes, b"long");
        assert!(
            r.final_path.to_string_lossy().starts_with(r"\\?\"),
            "{:?}",
            r.final_path
        );
        Win32Fs
            .write_atomic(&p, b"longer", Some(r.baseline))
            .unwrap();
        assert_eq!(read(&p).unwrap().bytes, b"longer");
        let _ = fs::remove_dir_all(&long_dir);
    }

    #[test]
    fn fs_ops_is_send_sync() {
        fn assert_ss<T: Send + Sync>() {}
        assert_ss::<Win32Fs>();
        assert_ss::<crate::Win32Paths>();
        let _: &dyn FsOps = &Win32Fs;
    }
}
