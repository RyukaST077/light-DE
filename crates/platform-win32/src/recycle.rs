//! M-028 §4.8 の部分集合：`Win32Recycle`（ごみ箱への移動。単位 #9、IF-004、I-12、R-01・R-02）。
//!
//! 呼ばれるたびに STA のスレッドを 1 本作り、`IFileOperation` で移動して `join` する（常駐しない）。
//! ごみ箱に入らないことは `SHQueryRecycleBinW` の失敗と `ProgressSink::PreDeleteItem` の
//! `TSF_DELETE_RECYCLE_IF_POSSIBLE` の欠落で検出し、何も消さずに `CannotRecycle` を返す（A-021・A-022）。
//! 試作 T002：`subst` のドライブでは両方で検出できる。`GetAnyOperationsAborted` は中止を返しても false の
//! ことがあるため、判定は sink の `cannot` で行う。

use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};

use ulide_platform::fs::{Recycle, RecycleOutcome};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SHQUERYRBINFO, SHQueryRecycleBinW, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows_core::{ComObject, HRESULT, PCWSTR, Ref, Result, implement};

use crate::error::{from_windows_error, map_error, win32_code};

/// ごみ箱への移動の STA スレッドのスタック（予約）。T002：10,000 ファイルのフォルダで最大 64 KiB の使用（R-02）。
pub(crate) const RECYCLE_STACK: usize = 256 * 1024;

/// IF-004 §3 のフラグ（画面・確認・エラーの表示なし。最初の失敗で止める）。
const OP_FLAGS: FILEOPERATION_FLAGS = FILEOPERATION_FLAGS(
    FOFX_RECYCLEONDELETE.0
        | FOF_ALLOWUNDO.0
        | FOF_NOCONFIRMATION.0
        | FOF_NOERRORUI.0
        | FOF_SILENT.0
        | FOFX_EARLYFAILURE.0,
);

/// `Recycle` の Win32 実装（M-028 §4.8）。状態を持たない（`Send + Sync`）。
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32Recycle;

impl Win32Recycle {
    /// M-028 §4.8 のごみ箱操作を行うアダプターを作る。初期化時に OS リソースは確保しない。
    pub const fn new() -> Self {
        Self
    }
}

impl Recycle for Win32Recycle {
    fn move_to_recycle(&self, p: &Path) -> std::result::Result<RecycleOutcome, PlatformError> {
        move_to_recycle(p).0
    }
}

/// 本体。2 つ目の値は STA のスレッドの OS のスレッド ID（RB08 の確認用。スレッドを作らなかったら 0）。
fn move_to_recycle(p: &Path) -> (std::result::Result<RecycleOutcome, PlatformError>, u32) {
    let shell = shell_path(p);
    // 1 段目：ドライブ（共有）にごみ箱が無い → 試さない（R-01）
    if let Some(root) = recycle_root(&shell)
        && !query_recycle_bin(&root)
    {
        if let Err(error) = std::fs::symlink_metadata(p) {
            let error = match error.raw_os_error() {
                Some(code) => map_error(code as u32, Some(p)),
                None => PlatformError::new(ErrorKind::Io, 0, Some(p.to_path_buf())),
            };
            return (Err(error), 0);
        }
        return (Ok(RecycleOutcome::CannotRecycle), 0);
    }
    let w = wide_z(&shell);
    let owned = p.to_path_buf();
    let spawned = std::thread::Builder::new()
        .name(String::from("ulide-recycle-sta"))
        .stack_size(RECYCLE_STACK)
        .spawn(move || run_sta(&w, &owned));
    match spawned {
        Err(_) => (Err(internal(0, p)), 0),
        // スレッドのパニックは Internal（R-02）
        Ok(h) => h.join().unwrap_or_else(|_| (Err(internal(0, p)), 0)),
    }
}

fn internal(code: u32, p: &Path) -> PlatformError {
    PlatformError::new(ErrorKind::Internal, code, Some(p.to_path_buf()))
}

/// `SHQueryRecycleBinW` が成功する（＝そのドライブにごみ箱がある）か。
fn query_recycle_bin(root: &Path) -> bool {
    let w = wide_z(root);
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `w` は NUL 終端の文字列、`info` は cbSize を設定した書き込み可能な構造体。
    unsafe { SHQueryRecycleBinW(PCWSTR(w.as_ptr()), &mut info) }.is_ok()
}

/// STA のスレッドの中身：初期化 → 操作 → `CoUninitialize`（COM のオブジェクトは先に解放する）。
fn run_sta(w: &[u16], p: &Path) -> (std::result::Result<RecycleOutcome, PlatformError>, u32) {
    // SAFETY: 引数なしでこのスレッドの ID を読むだけ。
    let tid = unsafe { GetCurrentThreadId() };
    // SAFETY: このスレッドで 1 回だけ初期化し、成功したときだけ下で `CoUninitialize` する。
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if hr.is_err() {
        return (Err(internal(hr.0 as u32, p)), tid);
    }
    let r = perform(w, p);
    // SAFETY: 上の `CoInitializeEx` の成功に対応する。`perform` の COM のオブジェクトは解放済み。
    unsafe { CoUninitialize() };
    (r, tid)
}

fn perform(w: &[u16], p: &Path) -> std::result::Result<RecycleOutcome, PlatformError> {
    // SAFETY: COM は呼び出し元のスレッドで STA として初期化済み。`w` は NUL 終端。
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| internal(e.code().0 as u32, p))?;
        op.SetOperationFlags(OP_FLAGS)
            .map_err(|e| internal(e.code().0 as u32, p))?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None)
            .map_err(|e| from_windows_error(&e, Some(p)))?;
        let sink = ComObject::new(ProgressSink::default());
        let si: IFileOperationProgressSink = sink.to_interface();
        op.DeleteItem(&item, &si)
            .map_err(|e| from_windows_error(&e, Some(p)))?;
        let performed = op.PerformOperations();
        let aborted = op.GetAnyOperationsAborted().map(|b| b.as_bool());
        // 2 段目：完全削除になるところを中止した（何も消していない）
        if sink.cannot.get() {
            return Ok(RecycleOutcome::CannotRecycle);
        }
        let failed = sink.failed.get();
        if let Some(code) = failed {
            return Err(map_error(win32_code(code as u32), Some(p)));
        }
        performed.map_err(|e| from_windows_error(&e, Some(p)))?;
        match aborted {
            Ok(true) => Err(map_error(ERROR_CANCELLED.0, Some(p))),
            Ok(false) => Ok(RecycleOutcome::Recycled),
            Err(e) => Err(from_windows_error(&e, Some(p))),
        }
    }
}

/// シェルに渡すパス：`\\?\C:\…` → `C:\…`、`\\?\UNC\srv\share\…` → `\\srv\share\…`
/// （`SHCreateItemFromParsingName` は `\\?\` を受け付けないことがある）。
fn shell_path(p: &Path) -> PathBuf {
    let w: Vec<u16> = p.as_os_str().encode_wide().collect();
    let pre = |s: &str| {
        let s: Vec<u16> = s.encode_utf16().collect();
        w.len() >= s.len()
            && w[..s.len()].iter().zip(&s).all(|(a, b)| {
                char::from_u32(u32::from(*a)).map(|c| c.to_ascii_lowercase())
                    == char::from_u32(u32::from(*b)).map(|c| c.to_ascii_lowercase())
            })
    };
    let out = if pre(r"\\?\UNC\") {
        let mut o: Vec<u16> = r"\\".encode_utf16().collect();
        o.extend_from_slice(&w[8..]);
        o
    } else if pre(r"\\?\") {
        w[4..].to_vec()
    } else {
        return p.to_path_buf();
    };
    PathBuf::from(OsString::from_wide(&out))
}

/// ごみ箱の問い合わせ先：ドライブのルート（`C:\`）か共有のルート（`\\srv\share\`）。分からなければ None。
fn recycle_root(p: &Path) -> Option<PathBuf> {
    match p.components().next()? {
        Component::Prefix(pc) => match pc.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                Some(PathBuf::from(format!("{}:\\", d as char)))
            }
            Prefix::UNC(srv, share) | Prefix::VerbatimUNC(srv, share) => {
                let mut s = OsString::from(r"\\");
                s.push(srv);
                s.push(r"\");
                s.push(share);
                s.push(r"\");
                Some(PathBuf::from(s))
            }
            _ => None,
        },
        _ => None,
    }
}

fn wide_z(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// `IFileOperation` の進捗の受け取り（R-01 の 2 段目の検出）。STA のスレッドの中だけで使う。
#[implement(IFileOperationProgressSink)]
#[derive(Default)]
struct ProgressSink {
    /// `PreDeleteItem` で `TSF_DELETE_RECYCLE_IF_POSSIBLE` が無かった（＝完全削除になる）ので中止した
    cannot: Cell<bool>,
    /// `PostDeleteItem` で最初に失敗した HRESULT（`PerformOperations` が成功を返しても項目が失敗することがある）
    failed: Cell<Option<i32>>,
}

impl IFileOperationProgressSink_Impl for ProgressSink_Impl {
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _hrresult: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _flags: u32, _item: Ref<IShellItem>, _new: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _new: &PCWSTR,
        _hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _new: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _new: &PCWSTR,
        _hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _new: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _new: &PCWSTR,
        _hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    /// ごみ箱に入らない（フラグが無い）なら `cannot` を立てて中止する（何も消さない。A-022）。
    fn PreDeleteItem(&self, flags: u32, _item: Ref<IShellItem>) -> Result<()> {
        if flags & (TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32) == 0 {
            self.cannot.set(true);
            return Err(HRESULT::from_win32(ERROR_CANCELLED.0).into());
        }
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> Result<()> {
        if hr.is_err() && self.failed.get().is_none() {
            self.failed.set(Some(hr.0));
        }
        Ok(())
    }
    fn PreNewItem(&self, _flags: u32, _dest: Ref<IShellItem>, _new: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _flags: u32,
        _dest: Ref<IShellItem>,
        _new: &PCWSTR,
        _template: &PCWSTR,
        _attrs: u32,
        _hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _total: u32, _sofar: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! RB04〜RB08（contracts/platform-fileops-recycle.md §2）。実際のごみ箱を使う。
    //! 後始末：試験用の一時フォルダ（`%TEMP%\ulide-rb-<乱数>`）の配下を元の場所とする項目だけを、
    //! `<ドライブ>:\$Recycle.Bin\<SID>\$I*` の元のパスで探して完全に消す（`TestDir` の `Drop`。パニックでも走る）。
    //! 利用者の他の項目には触れない。`subst` は `SubstGuard` の `Drop` で必ず外す。

    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows::Win32::Storage::FileSystem::GetLogicalDrives;

    /// 実際のごみ箱・subst・スレッドの数を使う試験どうしを直列にする。
    static SERIAL: Mutex<()> = Mutex::new(());

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
                ^ std::process::id().rotate_left(16)
                ^ N.fetch_add(1, Ordering::Relaxed).rotate_left(8);
            let d = std::env::temp_dir().join(format!("ulide-rb-{tag}-{seed:08x}"));
            std::fs::create_dir_all(&d).unwrap();
            // 8.3 の短い名前を長い名前に（ごみ箱の元の場所との比較のため）
            let d = shell_path(&std::fs::canonicalize(&d).unwrap());
            TestDir(d)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            for it in bin_items(&self.0) {
                if it.r.is_dir() {
                    let _ = std::fs::remove_dir_all(&it.r);
                } else {
                    let _ = std::fs::remove_file(&it.r);
                }
                let _ = std::fs::remove_file(&it.i);
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct BinItem {
        original: String,
        i: PathBuf,
        r: PathBuf,
    }

    /// `$I` の版 2：0 版(i64) 8 大きさ 16 削除時刻 24 文字数(u32) 28 UTF-16 の元のパス。版 1 は 24 から 260 文字。
    fn parse_i(b: &[u8]) -> Option<String> {
        let ver = i64::from_le_bytes(b.get(0..8)?.try_into().ok()?);
        let (start, chars) = match ver {
            2 => (
                28usize,
                u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize,
            ),
            1 => (24, 260),
            _ => return None,
        };
        let end = (start + chars * 2).min(b.len());
        let u: Vec<u16> = b
            .get(start..end)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let n = u.iter().position(|&c| c == 0).unwrap_or(u.len());
        Some(String::from_utf16_lossy(&u[..n]))
    }

    fn under(path: &str, base: &Path) -> bool {
        let p = path.to_lowercase();
        let b = base.to_string_lossy().trim_end_matches('\\').to_lowercase();
        p == b || p.starts_with(&format!("{b}\\"))
    }

    /// 元の場所が `base` の配下の、ごみ箱の項目（自分の SID のフォルダだけが読める。他は読めずに飛ばす）。
    fn bin_items(base: &Path) -> Vec<BinItem> {
        let s = base.to_string_lossy();
        let root = PathBuf::from(format!("{}\\$Recycle.Bin", &s[..2]));
        let mut out = Vec::new();
        let Ok(users) = std::fs::read_dir(&root) else {
            return out;
        };
        for u in users.flatten() {
            let Ok(rd) = std::fs::read_dir(u.path()) else {
                continue;
            };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.starts_with("$I") {
                    continue;
                }
                let Some(orig) = std::fs::read(e.path()).ok().and_then(|b| parse_i(&b)) else {
                    continue;
                };
                if under(&orig, base) {
                    out.push(BinItem {
                        original: orig,
                        i: e.path(),
                        r: u.path().join(name.replacen("$I", "$R", 1)),
                    });
                }
            }
        }
        out
    }

    fn in_bin(base: &Path, p: &Path) -> bool {
        bin_items(base)
            .iter()
            .any(|it| it.original.eq_ignore_ascii_case(&p.to_string_lossy()) && it.r.exists())
    }

    struct SubstGuard(char);

    impl SubstGuard {
        fn new(target: &Path) -> Option<Self> {
            // SAFETY: 引数なしで使用中のドライブのビットマスクを読むだけ。
            let mask = unsafe { GetLogicalDrives() };
            let d = ('M'..='Z')
                .rev()
                .find(|c| mask & (1 << (*c as u32 - 'A' as u32)) == 0)?;
            let ok = std::process::Command::new("subst")
                .arg(format!("{d}:"))
                .arg(target)
                .status()
                .is_ok_and(|s| s.success());
            ok.then_some(SubstGuard(d))
        }
    }

    impl Drop for SubstGuard {
        fn drop(&mut self) {
            let _ = std::process::Command::new("subst")
                .arg(format!("{}:", self.0))
                .arg("/d")
                .status();
        }
    }

    // ---- スレッドの数（Toolhelp32。feature を足さないよう宣言だけここに置く）
    #[repr(C)]
    struct ThreadEntry32 {
        size: u32,
        usage: u32,
        thread_id: u32,
        owner_pid: u32,
        base_pri: i32,
        delta_pri: i32,
        flags: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Thread32First(snap: isize, te: *mut ThreadEntry32) -> i32;
        fn Thread32Next(snap: isize, te: *mut ThreadEntry32) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }

    /// このプロセスのスレッドの ID の一覧
    fn threads() -> Vec<u32> {
        const TH32CS_SNAPTHREAD: u32 = 4;
        let pid = std::process::id();
        let mut out = Vec::new();
        // SAFETY: スナップショットを作って読み、閉じるだけ。`te` は size を設定した構造体。
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap == -1 {
                return out;
            }
            let mut te = ThreadEntry32 {
                size: size_of::<ThreadEntry32>() as u32,
                usage: 0,
                thread_id: 0,
                owner_pid: 0,
                base_pri: 0,
                delta_pri: 0,
                flags: 0,
            };
            if Thread32First(snap, &mut te) != 0 {
                loop {
                    if te.owner_pid == pid {
                        out.push(te.thread_id);
                    }
                    if Thread32Next(snap, &mut te) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        out
    }

    fn file(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, b"fn a() {}\n").unwrap();
        p
    }

    #[test]
    fn rb_paths_shell_path_and_root() {
        let cases: [(&str, &str, Option<&str>); 5] = [
            (r"C:\a\b.rs", r"C:\a\b.rs", Some(r"C:\")),
            (r"\\?\C:\a\b.rs", r"C:\a\b.rs", Some(r"C:\")),
            (r"\\?\UNC\srv\sh\a.rs", r"\\srv\sh\a.rs", Some(r"\\srv\sh\")),
            (r"\\srv\sh\d\a.rs", r"\\srv\sh\d\a.rs", Some(r"\\srv\sh\")),
            (r"rel\a.rs", r"rel\a.rs", None),
        ];
        for (input, shell, root) in cases {
            let s = shell_path(Path::new(input));
            assert_eq!(s, PathBuf::from(shell), "{input}");
            assert_eq!(recycle_root(&s), root.map(PathBuf::from), "{input}");
        }
    }

    #[test]
    fn rb04_file_is_recycled() {
        let _g = lock();
        let d = TestDir::new("rb04");
        let p = file(d.path(), "a.rs");
        let r = Win32Recycle::new().move_to_recycle(&p);
        assert_eq!(r, Ok(RecycleOutcome::Recycled));
        assert!(!p.exists());
        assert!(in_bin(d.path(), &p), "ごみ箱に元の場所の項目がある");
        drop(d);
    }

    #[test]
    fn rb04_verbatim_prefix_path_is_recycled() {
        let _g = lock();
        let d = TestDir::new("rb04v");
        let p = file(d.path(), "v.rs");
        let verbatim = PathBuf::from(format!(r"\\?\{}", p.display()));
        let r = Win32Recycle::new().move_to_recycle(&verbatim);
        assert_eq!(r, Ok(RecycleOutcome::Recycled));
        assert!(!p.exists());
        assert!(in_bin(d.path(), &p));
    }

    #[test]
    fn rb05_folder_with_10_files_is_recycled() {
        let _g = lock();
        let d = TestDir::new("rb05");
        let f = d.path().join("many");
        std::fs::create_dir(&f).unwrap();
        for i in 0..10 {
            file(&f, &format!("f{i}.txt"));
        }
        let r = Win32Recycle::new().move_to_recycle(&f);
        assert_eq!(r, Ok(RecycleOutcome::Recycled));
        assert!(!f.exists());
        assert!(in_bin(d.path(), &f));
    }

    #[test]
    fn rb05_missing_path_is_not_found() {
        let _g = lock();
        let d = TestDir::new("rb05m");
        let r = Win32Recycle::new().move_to_recycle(&d.path().join("none.rs"));
        assert_eq!(r.map_err(|e| e.kind), Err(ErrorKind::NotFound));
    }

    #[test]
    fn rb06_locked_file_is_locked_and_kept() {
        let _g = lock();
        let d = TestDir::new("rb06");
        let p = file(d.path(), "locked.txt");
        let h = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        let r = Win32Recycle::new().move_to_recycle(&p);
        drop(h);
        assert_eq!(r.map_err(|e| e.kind), Err(ErrorKind::Locked));
        assert!(p.exists(), "ファイルは残る");
        assert!(!in_bin(d.path(), &p));
    }

    #[test]
    fn rb07_subst_drive_cannot_recycle_and_keeps_files() {
        let _g = lock();
        let d = TestDir::new("rb07");
        let p = file(d.path(), "victim.txt");
        let sub = d.path().join("dir");
        std::fs::create_dir(&sub).unwrap();
        file(&sub, "a.txt");
        let Some(s) = SubstGuard::new(d.path()) else {
            panic!("subst のドライブを作れない（空きドライブ文字なし）");
        };
        let letter = s.0;
        let on_subst = |name: &str| PathBuf::from(format!("{letter}:\\{name}"));
        assert_eq!(
            Win32Recycle::new().move_to_recycle(&on_subst("victim.txt")),
            Ok(RecycleOutcome::CannotRecycle)
        );
        assert_eq!(
            Win32Recycle::new().move_to_recycle(&on_subst("dir")),
            Ok(RecycleOutcome::CannotRecycle)
        );
        drop(s);
        assert!(p.exists() && sub.join("a.txt").exists(), "何も消えない");
        // 2 段目（PreDeleteItem）だけでも止まることを直接確かめる（1 段目を通らない経路）
        let s = SubstGuard::new(d.path()).expect("subst");
        let w = wide_z(&on_subst("victim.txt"));
        let (r, _) = std::thread::Builder::new()
            .stack_size(RECYCLE_STACK)
            .spawn(move || run_sta(&w, Path::new("victim.txt")))
            .unwrap()
            .join()
            .unwrap();
        drop(s);
        assert_eq!(r, Ok(RecycleOutcome::CannotRecycle));
        assert!(p.exists());
        let out = std::process::Command::new("subst").output().unwrap();
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains(&d.path().to_string_lossy().to_string()),
            "subst を外した"
        );
    }

    /// アプリが起動した STA スレッド自体が、各操作の join 後に存在しないこと。
    #[test]
    fn rb08_no_thread_remains() {
        let _g = lock();
        let d = TestDir::new("rb08");
        for i in 0..3 {
            let p = file(d.path(), &format!("b{i}.txt"));
            let (r, tid) = move_to_recycle(&p);
            let after = threads();
            assert_eq!(r, Ok(RecycleOutcome::Recycled));
            assert_ne!(tid, 0);
            assert!(!after.contains(&tid), "STA のスレッドは join で消える");
        }
    }

    /// DIAG（一時）：`Win32Recycle` だけで 1 KB のファイルを 20 回ずつ 3 組ごみ箱へ移し、各組の 3 秒後の PWS を出す
    /// （treeopperf の TO8 の増加が IDE のデータか、ごみ箱への移動の部品・シェルかを分ける）
    #[test]
    #[ignore = "測定（一時）"]
    fn diag_recycle_memory() {
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_faults: u32,
            peak_ws: usize,
            ws: usize,
            qpp_peak: usize,
            qpp: usize,
            qnp_peak: usize,
            qnp: usize,
            pagefile: usize,
            peak_pagefile: usize,
            private: usize,
            private_ws: usize,
            shared_commit: u64,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(h: isize, c: *mut Counters, cb: u32) -> i32;
        }
        let pws = || {
            let mut c = Counters {
                cb: size_of::<Counters>() as u32,
                ..Default::default()
            };
            let ok = unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) };
            assert_ne!(ok, 0);
            c.private_ws as f64 / 1_000_000.0
        };
        let _g = lock();
        let d = TestDir::new("rbmem");
        let names: Vec<PathBuf> = (0..61)
            .map(|k| file(d.path(), &format!("m{k:02}.txt")))
            .collect();
        let r = Win32Recycle::new();
        assert_eq!(r.move_to_recycle(&names[0]), Ok(RecycleOutcome::Recycled));
        std::thread::sleep(std::time::Duration::from_secs(10));
        let base = pws();
        eprintln!("DIAG after the first: PWS {base:.2} MB");
        for batch in 0..3 {
            for p in &names[1 + 20 * batch..1 + 20 * (batch + 1)] {
                assert_eq!(r.move_to_recycle(p), Ok(RecycleOutcome::Recycled));
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
            let m = pws();
            eprintln!(
                "DIAG after {} more: PWS {m:.2} MB (delta {:+.2})",
                20 * (batch + 1),
                m - base
            );
        }
        drop(d);
    }
}
