//! M-028 §4.4：フォルダの直下の列挙（単位 #8 の R-02、contracts/platform-fs-listdir.md §1）。
//!
//! `FindFirstFileExW`（名前だけ・大きな取得）→ `FindNextFileW` → `FindClose`（`Drop` で必ず閉じる）。
//! 1 階層だけ。順序は OS のまま。`LIST_CHUNK` 件たまるごとに `chunk` を呼ぶ（空では呼ばない）。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;

use ulide_platform::fs::{DirEntry, LIST_CHUNK};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FIND_FIRST_EX_LARGE_FETCH, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
};
use windows_core::PCWSTR;

use super::win32_steps::wide;
use crate::error::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, win32_code};

/// 列挙の終わり。
const ERROR_NO_MORE_FILES: u32 = 18;
/// 「ディレクトリ名が無効」：フォルダの代わりにファイルを渡したとき。
const ERROR_DIRECTORY: u32 = 267;

/// `FindClose` を `Drop` で保証するハンドルの持ち主。
struct FindHandle(HANDLE);

impl Drop for FindHandle {
    fn drop(&mut self) {
        // SAFETY: `FindFirstFileExW` が返した有効なハンドルを 1 回だけ閉じる。
        let _ = unsafe { FindClose(self.0) };
    }
}

fn list_error(code: u32, p: &Path) -> PlatformError {
    let kind = match code {
        ERROR_ACCESS_DENIED => ErrorKind::PermissionDenied,
        ERROR_PATH_NOT_FOUND | ERROR_DIRECTORY | ERROR_FILE_NOT_FOUND => ErrorKind::NotFound,
        _ => ErrorKind::Io,
    };
    PlatformError::new(kind, code, Some(p.to_path_buf()))
}

/// `.`・`..` 以外を `DirEntry` にする。
fn entry_of(d: &WIN32_FIND_DATAW) -> Option<DirEntry> {
    let n = d
        .cFileName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(d.cFileName.len());
    let name = &d.cFileName[..n];
    const DOT: u16 = b'.' as u16;
    if name == [DOT] || name == [DOT, DOT] {
        return None;
    }
    Some(DirEntry {
        name: OsString::from_wide(name),
        is_dir: d.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
        is_reparse: d.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0,
    })
}

pub(super) fn list_dir(
    p: &Path,
    chunk: &mut dyn FnMut(Vec<DirEntry>),
) -> Result<(), PlatformError> {
    let mut pattern = p.as_os_str().to_os_string();
    if !p.as_os_str().to_string_lossy().ends_with(['\\', '/']) {
        pattern.push("\\");
    }
    pattern.push("*");
    let w = wide(Path::new(&pattern));

    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: `w` は NUL 終端。`data` は有効な `WIN32_FIND_DATAW`（`FindExInfoBasic` の出力先）。
    let found = unsafe {
        FindFirstFileExW(
            PCWSTR(w.as_ptr()),
            FindExInfoBasic,
            std::ptr::from_mut(&mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    let h = match found {
        Ok(h) => FindHandle(h),
        Err(e) => {
            let code = win32_code(e.code().0 as u32);
            // 空のドライブのルート等：項目 0
            return if code == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(list_error(code, p))
            };
        }
    };

    let mut buf: Vec<DirEntry> = Vec::new();
    loop {
        if let Some(e) = entry_of(&data) {
            buf.push(e);
            if buf.len() >= LIST_CHUNK {
                chunk(std::mem::take(&mut buf));
            }
        }
        // SAFETY: `h` は有効な検索ハンドル、`data` は有効な出力先。
        if let Err(e) = unsafe { FindNextFileW(h.0, &mut data) } {
            let code = win32_code(e.code().0 as u32);
            if code == ERROR_NO_MORE_FILES {
                break;
            }
            return Err(list_error(code, p));
        }
    }
    if !buf.is_empty() {
        chunk(buf);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    /// 一意な一時フォルダ。`Drop` で（拒否 ACL を外してから）必ず消す。
    struct Tmp {
        root: PathBuf,
        denied: Option<String>,
    }

    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let root = std::env::temp_dir().join(format!(
                "ulide_list_{tag}_{}_{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&root).unwrap();
            Tmp { root, denied: None }
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            if let Some(user) = &self.denied {
                let _ = Command::new("icacls")
                    .arg(&self.root)
                    .args(["/remove:d", user])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    type Chunks = Vec<Vec<DirEntry>>;

    fn collect(p: &Path) -> (Result<(), PlatformError>, Chunks) {
        let mut chunks = Vec::new();
        let r = list_dir(p, &mut |c| chunks.push(c));
        (r, chunks)
    }

    fn find<'a>(v: &'a [DirEntry], name: &str) -> &'a DirEntry {
        v.iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("{name} not listed"))
    }

    #[test]
    fn d07_kinds_and_no_dots() {
        let t = Tmp::new("d07");
        for f in ["a.txt", "b.rs", "c"] {
            std::fs::write(t.root.join(f), b"x").unwrap();
        }
        std::fs::create_dir(t.root.join("sub")).unwrap();
        let made = Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(t.root.join("junc"))
            .arg(t.root.join("sub"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let (r, chunks) = collect(&t.root);
        r.unwrap();
        assert_eq!(chunks.len(), 1);
        let v: Vec<DirEntry> = chunks.into_iter().flatten().collect();
        assert_eq!(v.len(), if made { 5 } else { 4 });
        assert!(v.iter().all(|e| e.name != "." && e.name != ".."));
        for f in ["a.txt", "b.rs", "c"] {
            let e = find(&v, f);
            assert!(!e.is_dir && !e.is_reparse, "{f}");
        }
        let s = find(&v, "sub");
        assert!(s.is_dir && !s.is_reparse);
        if made {
            let j = find(&v, "junc");
            assert!(j.is_dir && j.is_reparse);
        } else {
            eprintln!("D07: mklink /J failed; junction assertion skipped");
        }
    }

    #[test]
    fn d08_access_denied() {
        let mut t = Tmp::new("d08");
        let user = std::env::var("USERNAME").unwrap_or_default();
        std::fs::write(t.root.join("x.txt"), b"x").unwrap();
        let ok = !user.is_empty()
            && Command::new("icacls")
                .arg(&t.root)
                .args(["/deny", &format!("{user}:(RD)")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        if !ok {
            eprintln!("D08: icacls /deny failed; skipped");
            return;
        }
        t.denied = Some(user);
        let (r, chunks) = collect(&t.root);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(e.code, 5);
        assert_eq!(e.path.as_deref(), Some(t.root.as_path()));
        assert!(chunks.is_empty());
        eprintln!("D08: icacls deny ran");
    }

    #[test]
    fn d09_missing_is_not_found() {
        let t = Tmp::new("d09");
        let p = t.root.join("nope");
        let (r, chunks) = collect(&p);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(e.code, ERROR_PATH_NOT_FOUND);
        assert_eq!(e.path.as_deref(), Some(p.as_path()));
        assert!(chunks.is_empty());
    }

    #[test]
    fn d10_long_path_with_prefix() {
        let t = Tmp::new("d10");
        let mut deep = PathBuf::from(format!(r"\\?\{}", t.root.display()));
        while deep.as_os_str().len() < 300 {
            deep.push("d".repeat(40));
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("f.txt"), b"x").unwrap();
        let (r, chunks) = collect(&deep);
        r.unwrap();
        let v: Vec<DirEntry> = chunks.into_iter().flatten().collect();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "f.txt");
    }

    #[test]
    fn d11_file_as_dir_is_not_found() {
        let t = Tmp::new("d11");
        let f = t.root.join("file.txt");
        std::fs::write(&f, b"x").unwrap();
        let (r, chunks) = collect(&f);
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        // OS によって ERROR_DIRECTORY（267）か ERROR_PATH_NOT_FOUND（3）
        assert!(
            e.code == ERROR_DIRECTORY || e.code == ERROR_PATH_NOT_FOUND,
            "{}",
            e.code
        );
        assert!(chunks.is_empty());
        eprintln!("D11: code {}", e.code);
    }

    #[test]
    fn d12_unicode_names_round_trip() {
        let t = Tmp::new("d12");
        let names = ["日本語のファイル.txt", "a\u{202E}txt.exe", "😀 絵文字.md"];
        for n in names {
            std::fs::write(t.root.join(n), b"x").unwrap();
        }
        let (r, chunks) = collect(&t.root);
        r.unwrap();
        let v: Vec<DirEntry> = chunks.into_iter().flatten().collect();
        assert_eq!(v.len(), names.len());
        for n in names {
            find(&v, n);
        }
    }

    #[test]
    fn empty_folder_calls_no_chunk() {
        let t = Tmp::new("empty");
        let (r, chunks) = collect(&t.root);
        r.unwrap();
        assert!(chunks.is_empty());
    }

    #[test]
    fn chunks_every_list_chunk() {
        let t = Tmp::new("chunk");
        for i in 0..=LIST_CHUNK {
            std::fs::File::create(t.root.join(format!("f{i}"))).unwrap();
        }
        let (r, chunks) = collect(&t.root);
        r.unwrap();
        let sizes: Vec<usize> = chunks.iter().map(Vec::len).collect();
        assert_eq!(sizes, [LIST_CHUNK, 1]);
    }
}
