//! M-028 §4.5：作成・名前変更・完全削除（単位 #9、IF-009 §3.5、I-13、contracts/platform-fileops-recycle.md §1）。
//!
//! パスは呼び出し側が `Paths::normalize` 済み（260 文字超は `\\?\`）。ワーカーから呼ぶ。エラーは `map_error`。

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use ulide_platform::PlatformError;
use ulide_platform::fs::DirEntry;
use windows::Win32::Foundation::{ERROR_REPARSE_ATTRIBUTE_CONFLICT, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW, DeleteFileW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_MODE, FILE_SHARE_READ, GetFileAttributesW,
    GetFileInformationByHandle, MOVE_FILE_FLAGS, MoveFileExW, OPEN_EXISTING, RemoveDirectoryW,
};
use windows_core::PCWSTR;

use super::list;
use super::win32_steps::wide;
use crate::error::{from_windows_error, last_error, map_error};

/// 空のファイルを新しく作る（`CREATE_NEW`：既存なら `ERROR_FILE_EXISTS` → `AlreadyExists`）。
pub(super) fn create_file(p: &Path) -> Result<(), PlatformError> {
    let w = wide(p);
    // SAFETY: `w` は NUL 終端。成功したハンドルはすぐ閉じる。
    let h = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            None,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|e| from_windows_error(&e, Some(p)))?;
    // SAFETY: 直前に開いた有効なハンドルの所有権を取り、Drop で 1 回だけ閉じる。
    drop(unsafe { OwnedHandle::from_raw_handle(h.0) });
    Ok(())
}

/// フォルダを作る（既存なら `ERROR_ALREADY_EXISTS` → `AlreadyExists`）。
pub(super) fn create_dir(p: &Path) -> Result<(), PlatformError> {
    let w = wide(p);
    // SAFETY: `w` は NUL 終端。セキュリティ属性は既定（親から継承）。
    unsafe { CreateDirectoryW(PCWSTR(w.as_ptr()), None) }
        .map_err(|e| from_windows_error(&e, Some(p)))
}

/// 名前を変える。フラグ 0（置き換えない・別のボリュームへ移さない）。大小文字だけの変更も通る。
pub(super) fn rename(from: &Path, to: &Path) -> Result<(), PlatformError> {
    let (wf, wt) = (wide(from), wide(to));
    // SAFETY: どちらも NUL 終端。
    unsafe { MoveFileExW(PCWSTR(wf.as_ptr()), PCWSTR(wt.as_ptr()), MOVE_FILE_FLAGS(0)) }
        .map_err(|e| from_windows_error(&e, Some(from)))
}

pub(super) fn delete_file(p: &Path) -> Result<(), PlatformError> {
    let w = wide(p);
    // SAFETY: `w` は NUL 終端。読み取り専用の属性は外さない（`ERROR_ACCESS_DENIED` のまま返す）。
    unsafe { DeleteFileW(PCWSTR(w.as_ptr())) }.map_err(|e| from_windows_error(&e, Some(p)))
}

pub(super) fn remove_dir(p: &Path) -> Result<(), PlatformError> {
    let w = wide(p);
    // SAFETY: `w` は NUL 終端。再解析ポイントはリンク自体だけを消す（リンク先は触らない）。
    unsafe { RemoveDirectoryW(PCWSTR(w.as_ptr())) }.map_err(|e| from_windows_error(&e, Some(p)))
}

/// `list_dir` と同じ列挙で直下を全部集める。
fn entries_of(p: &Path) -> Result<std::vec::IntoIter<DirEntry>, PlatformError> {
    let mut all = Vec::new();
    list::list_dir(p, &mut |c| all.extend(c))?;
    Ok(all.into_iter())
}

/// 深さ優先の 1 段（明示的なスタックの要素）。
struct Frame {
    dir: PathBuf,
    rest: std::vec::IntoIter<DirEntry>,
    guard: OwnedHandle,
}

impl Frame {
    /// 列挙時の属性は古くなり得るので、開いたフォルダ自体の属性を確認する。
    /// 書き込み・削除共有を許可せず、子を処理する間は名前の変更や置換を止める。
    fn open(dir: &Path) -> Result<Option<Self>, PlatformError> {
        let w = wide(dir);
        // SAFETY: w は NUL 終端。フォルダを開き、最後のパス要素の再解析ポイントはたどらない。
        let handle = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                FILE_LIST_DIRECTORY.0 | FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        }
        .map_err(|e| from_windows_error(&e, Some(dir)))?;
        // SAFETY: 直前に開いたハンドルを引き取り、すべての終了経路で一度だけ閉じる。
        let guard = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        if !ordinary_directory(&guard, dir)? {
            return Ok(None);
        }
        let rest = entries_of(dir)?;
        if !ordinary_directory(&guard, dir)? {
            return Err(map_error(ERROR_REPARSE_ATTRIBUTE_CONFLICT.0, Some(dir)));
        }
        Ok(Some(Self {
            dir: dir.to_path_buf(),
            rest,
            guard,
        }))
    }

    fn finish(self) -> Result<(), PlatformError> {
        drop(self.guard);
        remove_dir(&self.dir)
    }
}

fn ordinary_directory(guard: &OwnedHandle, dir: &Path) -> Result<bool, PlatformError> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: guard を借りている間はハンドルが有効で、info は API が書き込める。
    unsafe { GetFileInformationByHandle(HANDLE(guard.as_raw_handle()), &mut info) }
        .map_err(|e| from_windows_error(&e, Some(dir)))?;
    Ok(
        info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0)
            == FILE_ATTRIBUTE_DIRECTORY.0,
    )
}

/// ごみ箱を通さずに消す（I-13）。ファイルは `DeleteFileW`。フォルダは明示的なスタックで深さ優先に、
/// ファイル（ファイルへのリンクを含む）は `DeleteFileW`、空になったフォルダとフォルダのリンク・ジャンクションは
/// `RemoveDirectoryW`（再解析ポイントの中へは進まない）。最初の失敗で止め、そのエラーを返す。
pub(super) fn delete_permanent(p: &Path) -> Result<(), PlatformError> {
    let w = wide(p);
    // SAFETY: `w` は NUL 終端。
    let attrs = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
    if attrs == u32::MAX {
        return Err(last_error(Some(p)));
    }
    if attrs & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
        return delete_file(p);
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return remove_dir(p);
    }
    let Some(root) = Frame::open(p)? else {
        return remove_dir(p);
    };
    let mut stack = vec![root];
    while let Some(top) = stack.last_mut() {
        let Some(e) = top.rest.next() else {
            if let Some(done) = stack.pop() {
                done.finish()?;
            }
            continue;
        };
        let child = top.dir.join(&e.name);
        if e.is_dir && !e.is_reparse {
            if let Some(frame) = Frame::open(&child)? {
                stack.push(frame);
            } else {
                remove_dir(&child)?;
            }
        } else if e.is_dir {
            remove_dir(&child)?;
        } else {
            delete_file(&child)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use ulide_platform::ErrorKind;
    use ulide_platform::fs::FsOps;

    use crate::fs::Win32Fs;

    static SEQ: AtomicU32 = AtomicU32::new(0);

    /// 一意な一時フォルダ（`Drop` で読み取り専用を外してから消す）。
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir().join(format!(
                "ulide_ops_{tag}_{}_{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            // 試験で付けた読み取り専用の属性を外す（後始末だけ。実装は外さない）
            let _ = Command::new("attrib")
                .arg("-R")
                .arg(self.0.join("*"))
                .args(["/S", "/D"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// `icacls /deny` を掛け、`Drop` で（パニックでも）必ず外す。
    struct DenyGuard {
        path: PathBuf,
        user: String,
    }

    impl DenyGuard {
        fn new(path: &Path, rights: &str) -> Option<Self> {
            let user = std::env::var("USERNAME").ok().filter(|u| !u.is_empty())?;
            // 先にガードを作る：コマンドが途中まで効いた場合も外す
            let g = Self {
                path: path.to_path_buf(),
                user,
            };
            let ok = Command::new("icacls")
                .arg(path)
                .arg("/deny")
                .arg(format!("{}:{rights}", g.user))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            ok.then_some(g)
        }
    }

    impl Drop for DenyGuard {
        fn drop(&mut self) {
            let _ = Command::new("icacls")
                .arg(&self.path)
                .args(["/remove:d", &self.user])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn set_readonly(p: &Path, on: bool) {
        let mut perm = fs::metadata(p).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(on);
        fs::set_permissions(p, perm).unwrap();
    }

    #[test]
    fn fx07_create_file_twice_is_already_exists() {
        let t = Tmp::new("fx07");
        let p = t.0.join("new.rs");
        Win32Fs.create_file(&p).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().len(), 0);
        fs::write(&p, b"keep").unwrap();
        let e = Win32Fs.create_file(&p).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists, "{e}");
        assert_eq!(fs::read(&p).unwrap(), b"keep", "content unchanged");
        // 大小文字だけ違う名前も既存
        let e = Win32Fs.create_file(&t.0.join("NEW.rs")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists, "{e}");
        // フォルダ
        let d = t.0.join("d");
        Win32Fs.create_dir(&d).unwrap();
        assert!(d.is_dir());
        let e = Win32Fs.create_dir(&d).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists, "{e}");
        let e = Win32Fs.create_dir(&p).unwrap_err();
        assert_eq!(
            e.kind,
            ErrorKind::AlreadyExists,
            "file of the same name: {e}"
        );
        let e = Win32Fs.create_file(&d).unwrap_err();
        eprintln!("FX07: create_file on a folder: {:?} ({})", e.kind, e.code);
        assert!(
            matches!(
                e.kind,
                ErrorKind::AlreadyExists | ErrorKind::PermissionDenied
            ),
            "{e}"
        );
        assert_eq!(names(&t.0), ["d", "new.rs"]);
    }

    #[test]
    fn fx08_case_only_rename_shows_new_case_in_listing() {
        let t = Tmp::new("fx08");
        let from = t.0.join("main.rs");
        fs::write(&from, b"fn main() {}").unwrap();
        Win32Fs.rename(&from, &t.0.join("Main.rs")).unwrap();
        assert_eq!(names(&t.0), ["Main.rs"]);
        assert_eq!(fs::read(t.0.join("Main.rs")).unwrap(), b"fn main() {}");
        // 置き換えない：既存の名前へは AlreadyExists、どちらも残る
        fs::write(t.0.join("b.rs"), b"b").unwrap();
        let e = Win32Fs
            .rename(&t.0.join("Main.rs"), &t.0.join("b.rs"))
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists, "{e}");
        assert_eq!(fs::read(t.0.join("b.rs")).unwrap(), b"b");
        assert_eq!(names(&t.0), ["Main.rs", "b.rs"]);
        // フォルダの名前変更（中身ごと）
        fs::create_dir(t.0.join("src")).unwrap();
        fs::write(t.0.join("src").join("lib.rs"), b"").unwrap();
        Win32Fs
            .rename(&t.0.join("src"), &t.0.join("source"))
            .unwrap();
        assert!(t.0.join("source").join("lib.rs").is_file());
    }

    #[test]
    fn fx09_rename_of_file_held_without_sharing_is_locked() {
        let t = Tmp::new("fx09");
        let x = t.0.join("x.txt");
        fs::write(&x, b"x").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&x)
            .unwrap();
        let e = Win32Fs.rename(&x, &t.0.join("y.txt")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked, "{e}");
        let e = Win32Fs.delete_permanent(&x).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked, "{e}");
        drop(held);
        assert_eq!(names(&t.0), ["x.txt"]);
    }

    #[test]
    fn fx10_delete_permanent_does_not_follow_junctions() {
        let t = Tmp::new("fx10");
        let keep = t.0.join("keep");
        fs::create_dir(&keep).unwrap();
        fs::write(keep.join("k.txt"), b"k").unwrap();
        let del = t.0.join("del");
        let deep = del.join("a").join("b").join("c");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("f.txt"), b"f").unwrap();
        fs::write(del.join("a").join("x.txt"), b"x").unwrap();
        fs::write(del.join("top.txt"), b"t").unwrap();
        let junction = del.join("a").join("b").join("j");
        let made = Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(&junction)
            .arg(&keep)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            eprintln!("FX10: mklink /J failed; junction part skipped");
        }
        Win32Fs.delete_permanent(&del).unwrap();
        assert!(!del.exists(), "folder removed");
        assert_eq!(fs::read(keep.join("k.txt")).unwrap(), b"k", "I-13");
        assert_eq!(names(&t.0), ["keep"]);
        // ジャンクションそのものを渡したときもリンクだけを消す
        if made {
            let j2 = t.0.join("j2");
            Command::new("cmd")
                .arg("/c")
                .arg("mklink")
                .arg("/J")
                .arg(&j2)
                .arg(&keep)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(
                Frame::open(&j2).unwrap().is_none(),
                "fresh handle rejects a junction"
            );
            Win32Fs.delete_permanent(&j2).unwrap();
            assert!(!j2.exists());
            assert!(keep.join("k.txt").is_file());
        }
    }

    #[test]
    fn active_delete_frame_blocks_directory_replacement() {
        let t = Tmp::new("delete-frame");
        let dir = t.0.join("dir");
        let renamed = t.0.join("renamed");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("item.txt"), b"data").unwrap();
        let frame = Frame::open(&dir).unwrap().unwrap();
        assert!(Win32Fs.rename(&dir, &renamed).is_err());
        assert!(dir.join("item.txt").is_file() && !renamed.exists());
        drop(frame);
        Win32Fs.rename(&dir, &renamed).unwrap();
        assert!(renamed.join("item.txt").is_file());
    }

    #[test]
    fn fx11_readonly_file_stops_delete_and_keeps_attribute() {
        let t = Tmp::new("fx11");
        let d = t.0.join("ro");
        fs::create_dir(&d).unwrap();
        for n in ["a.txt", "r.txt", "z.txt"] {
            fs::write(d.join(n), n.as_bytes()).unwrap();
        }
        let r = d.join("r.txt");
        set_readonly(&r, true);
        let e = Win32Fs.delete_permanent(&d).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
        assert_eq!(e.path.as_deref(), Some(r.as_path()));
        assert!(d.is_dir(), "parent kept");
        assert!(r.is_file(), "read-only file kept");
        assert!(
            fs::metadata(&r).unwrap().permissions().readonly(),
            "attribute kept"
        );
        // 列挙の順（NTFS は名前順）で先の a.txt は消え、後の z.txt は手を付けない
        assert!(!d.join("a.txt").exists());
        assert!(d.join("z.txt").exists());
        // 読み取り専用のファイルそのもの
        let e = Win32Fs.delete_permanent(&r).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
        set_readonly(&r, false);
    }

    #[test]
    fn fx12_long_paths_with_prefix() {
        let t = Tmp::new("fx12");
        let mut long = PathBuf::from(format!(r"\\?\{}", t.0.display()));
        while long.as_os_str().len() < 300 {
            long.push("d".repeat(40));
        }
        let parent = long.parent().unwrap().to_path_buf();
        fs::create_dir_all(&parent).unwrap();
        Win32Fs.create_dir(&long).unwrap();
        let f = long.join("f.txt");
        assert!(f.as_os_str().len() >= 300);
        Win32Fs.create_file(&f).unwrap();
        let g = long.join("g.txt");
        Win32Fs.rename(&f, &g).unwrap();
        assert!(g.is_file() && !f.exists());
        Win32Fs.create_dir(&long.join("sub")).unwrap();
        Win32Fs
            .create_file(&long.join("sub").join("s.txt"))
            .unwrap();
        Win32Fs.delete_permanent(&long).unwrap();
        assert!(!long.exists());
        assert!(parent.is_dir());
    }

    #[test]
    fn fx13_missing_paths_are_not_found() {
        let t = Tmp::new("fx13");
        let none = t.0.join("none.txt");
        let e = Win32Fs.rename(&none, &t.0.join("y.txt")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e}");
        let e = Win32Fs.delete_permanent(&none).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e}");
        let e = Win32Fs
            .delete_permanent(&t.0.join("no").join("deeper"))
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e}");
        let e = Win32Fs
            .create_file(&t.0.join("no").join("x.rs"))
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e}");
        let e = Win32Fs.create_dir(&t.0.join("no").join("d")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e}");
        assert!(names(&t.0).is_empty());
    }

    #[test]
    fn fx14_create_in_write_denied_folder_is_permission_denied() {
        let t = Tmp::new("fx14");
        let d = t.0.join("nowrite");
        fs::create_dir(&d).unwrap();
        // `t` より後に作るので、パニックでも先に Drop で ACL が戻ってから `t` が消える
        let Some(g) = DenyGuard::new(&d, "(W)") else {
            eprintln!("FX14: icacls /deny failed; skipped");
            return;
        };
        let e = Win32Fs.create_file(&d.join("x.txt")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
        let e = Win32Fs.create_dir(&d.join("sub")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied, "{e}");
        // `(W)` は SYNCHRONIZE も拒否して列挙できないので、ACL を戻してから確かめる
        drop(g);
        assert!(names(&d).is_empty());
        Win32Fs.create_file(&d.join("x.txt")).unwrap();
        assert_eq!(names(&d), ["x.txt"], "ACL restored");
    }
}
