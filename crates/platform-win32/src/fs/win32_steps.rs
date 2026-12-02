//! `AtomicSteps` の Win32 実装（M-028 §4.3）。保存の手順の論理は `atomic.rs`、ここは OS 呼び出しだけ。
//!
//! `unsafe` は Win32 呼び出しに限る。パスは長いパスでも通る UTF-16（NUL 終端）にして渡す。

use std::ffi::c_void;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use ulide_platform::fs::FileStat;
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{CloseHandle, FILETIME, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Security::{
    ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorControl,
    INHERITED_ACE, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_PROTECTED,
    UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, DeleteFileW, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAGS_AND_ATTRIBUTES, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE,
    FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FlushFileBuffers,
    GetFileAttributesExW, GetFileExInfoStandard, GetFinalPathNameByHandleW,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, OPEN_EXISTING,
    SetFileAttributesW, SetFileTime, WIN32_FILE_ATTRIBUTE_DATA, WriteFile,
};
use windows_core::PCWSTR;

use super::atomic::AtomicSteps;
use crate::error::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, from_windows_error, map_error, win32_code,
};

/// 他のプロセスの読み書き・削除を妨げない共有モード（読み取り側の `CreateFileW` 用）。
pub(super) const SHARE_ALL: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);

/// `MAX_PATH`：これ以上のパスには `\\?\` を付けて渡す（I-05）。
const LONG_PATH_LEN: usize = 260;

fn starts_with(w: &[u16], prefix: &str) -> bool {
    let mut it = w.iter();
    prefix
        .encode_utf16()
        .all(|c| it.next().is_some_and(|&x| x == c))
}

/// Win32 に渡す NUL 終端の UTF-16。絶対パス（`C:\…`・`\\server\…`）が 260 文字以上で
/// `\\?\` が無ければ付ける。`Paths::normalize` 済みのパスはそのまま通る。
pub(super) fn wide(p: &Path) -> Vec<u16> {
    let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
    if w.len() >= LONG_PATH_LEN && !starts_with(&w, r"\\?\") && !starts_with(&w, r"\\.\") {
        if starts_with(&w, r"\\") {
            let mut o: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
            o.extend_from_slice(&w[2..]);
            w = o;
        } else if w.len() > 2 && w[1] == u16::from(b':') {
            let mut o: Vec<u16> = r"\\?\".encode_utf16().collect();
            o.extend_from_slice(&w);
            w = o;
        }
    }
    w.push(0);
    w
}

pub(super) fn filetime_u64(ft: windows::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// `GetFinalPathNameByHandleW(FILE_NAME_NORMALIZED)`。短い（260 文字未満の）パスは `\\?\` を外す。
/// 取れなければ `None`（呼び出し側が元のパスで続ける）。
pub(super) fn final_path_of(h: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; LONG_PATH_LEN];
    let n = loop {
        // SAFETY: `buf` は書き込み可能なスライス。ハンドルは呼び出し側が開いている。
        let n = unsafe { GetFinalPathNameByHandleW(h, &mut buf, FILE_NAME_NORMALIZED) } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            break n;
        }
        buf.resize(n + 1, 0);
    };
    let full = &buf[..n];
    let out: Vec<u16> = if starts_with(full, r"\\?\UNC\") && n - 6 < LONG_PATH_LEN {
        let mut o: Vec<u16> = r"\\".encode_utf16().collect();
        o.extend_from_slice(&full[8..]);
        o
    } else if starts_with(full, r"\\?\")
        && n >= 6
        && full[5] == u16::from(b':')
        && n - 4 < LONG_PATH_LEN
    {
        full[4..].to_vec()
    } else {
        full.to_vec()
    };
    Some(PathBuf::from(std::ffi::OsString::from_wide(&out)))
}

/// `GetFileAttributesExW`。無い（ファイルまたはフォルダが無い）なら `exists=false`（M-028 §4.9）。
pub(super) fn stat_path(p: &Path) -> Result<FileStat, PlatformError> {
    let w = wide(p);
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: `w` は NUL 終端、`data` は `GetFileExInfoStandard` が書く構造体。
    let r = unsafe {
        GetFileAttributesExW(
            PCWSTR(w.as_ptr()),
            GetFileExInfoStandard,
            std::ptr::from_mut(&mut data).cast::<c_void>(),
        )
    };
    match r {
        Ok(()) => Ok(FileStat {
            exists: true,
            is_dir: data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
            readonly_attr: data.dwFileAttributes & FILE_ATTRIBUTE_READONLY.0 != 0,
            mtime: filetime_u64(data.ftLastWriteTime),
            size: (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
        }),
        Err(e) => {
            let code = win32_code(e.code().0 as u32);
            if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
                Ok(FileStat::default())
            } else {
                Err(map_error(code, Some(p)))
            }
        }
    }
}

/// 属性のうち一時ファイルへ写すもの。`READONLY` は含めない（元が読み取り専用ならリネームが
/// アクセス拒否で失敗するので写しても無意味で、一時ファイルの削除も妨げる）。
const COPIED_ATTRS: u32 = FILE_ATTRIBUTE_HIDDEN.0
    | FILE_ATTRIBUTE_SYSTEM.0
    | FILE_ATTRIBUTE_ARCHIVE.0
    | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED.0
    | FILE_ATTRIBUTE_OFFLINE.0;

/// `GetNamedSecurityInfoW` が返す記述子（`LocalFree` で解放する）。
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: `GetNamedSecurityInfoW` が `LocalAlloc` した記述子を 1 回だけ解放する。
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// 元のファイルの作成日時・属性・明示的な ACL を一時ファイルへ写す（IF-009 §3.3。ベストエフォート）。
/// 失敗した項目は無視する。所有者・SACL・代替データストリームは写さない。
fn copy_metadata(target: &Path, temp: &Path) {
    let t = wide(target);
    let r = wide(temp);
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: `t` は NUL 終端、`data` は `GetFileExInfoStandard` が書く構造体。
    let got = unsafe {
        GetFileAttributesExW(
            PCWSTR(t.as_ptr()),
            GetFileExInfoStandard,
            std::ptr::from_mut(&mut data).cast::<c_void>(),
        )
    };
    if got.is_err() {
        return;
    }
    set_creation_time(&r, &data.ftCreationTime);
    copy_dacl(&t, &r);
    // 属性は最後（READONLY を写さないので ACL の変更を妨げないが、順序は固定しておく）
    let masked = data.dwFileAttributes & COPIED_ATTRS;
    let attrs = if masked == 0 {
        FILE_ATTRIBUTE_NORMAL
    } else {
        FILE_FLAGS_AND_ATTRIBUTES(masked)
    };
    // SAFETY: `r` は NUL 終端。
    let _ = unsafe { SetFileAttributesW(PCWSTR(r.as_ptr()), attrs) };
}

fn set_creation_time(temp: &[u16], created: &FILETIME) {
    // SAFETY: `temp` は NUL 終端。属性の書き換えだけの権利で、共有はすべて許す。
    let opened = unsafe {
        CreateFileW(
            PCWSTR(temp.as_ptr()),
            FILE_WRITE_ATTRIBUTES.0,
            SHARE_ALL,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    };
    if let Ok(h) = opened {
        // SAFETY: 直前に開いた有効なハンドルの所有権を取る（Drop で閉じる）。
        let h = unsafe { OwnedHandle::from_raw_handle(h.0) };
        // SAFETY: 開いているハンドルと有効な `FILETIME`。
        let _ = unsafe { SetFileTime(HANDLE(h.as_raw_handle()), Some(created), None, None) };
    }
}

/// 元の DACL が「保護されている」か「明示的な（継承でない）ACE を持つ」ときだけ一時ファイルへ写す。
/// 継承された ACE だけなら、同じフォルダの一時ファイルも同じ ACL を継承するので何もしない。
fn copy_dacl(target: &[u16], temp: &[u16]) {
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `target` は NUL 終端。返る DACL は `sd` の中を指し、`sd` の解放まで有効。
    let rc = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(target.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        )
    };
    if rc.0 != 0 {
        return;
    }
    let sd = SecurityDescriptor(sd);

    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: 有効な記述子と書き込み先。
    if unsafe { GetSecurityDescriptorControl(sd.0, &mut control, &mut revision) }.is_err() {
        return;
    }
    let protected = control & SE_DACL_PROTECTED.0 != 0;
    if !protected && !has_explicit_ace(dacl) {
        return;
    }
    let flag = if protected {
        PROTECTED_DACL_SECURITY_INFORMATION
    } else {
        UNPROTECTED_DACL_SECURITY_INFORMATION
    };
    // SAFETY: `temp` は NUL 終端、`dacl` は `sd` が生きている間は有効（NULL DACL も可）。
    let _ = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR(temp.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | flag,
            None,
            None,
            Some(dacl.cast_const()),
            None,
        )
    };
}

/// DACL が NULL（全員に全権）または継承でない ACE を 1 つでも持つか。
fn has_explicit_ace(dacl: *mut ACL) -> bool {
    if dacl.is_null() {
        return true;
    }
    // SAFETY: `dacl` は有効な ACL。`AceCount` 個の ACE を `GetAce` で順に引く。
    let count = unsafe { (*dacl).AceCount };
    (0..u32::from(count)).any(|i| {
        let mut ace: *mut c_void = std::ptr::null_mut();
        // SAFETY: `i < AceCount`。返るポインタは ACL の中を指す。
        unsafe { GetAce(dacl, i, &mut ace) }.is_ok()
            && !ace.is_null()
            // SAFETY: すべての ACE は `ACE_HEADER` から始まる。
            && u32::from(unsafe { (*ace.cast::<ACE_HEADER>()).AceFlags }) & INHERITED_ACE.0 == 0
    })
}

/// 一時ファイルのハンドルを持つ `AtomicSteps`。
pub(super) struct Win32Steps {
    file: Option<OwnedHandle>,
}

impl Win32Steps {
    pub(super) fn new() -> Self {
        Self { file: None }
    }

    fn handle(&self) -> Result<HANDLE, PlatformError> {
        self.file
            .as_ref()
            .map(|f| HANDLE(f.as_raw_handle()))
            .ok_or_else(|| PlatformError::new(ErrorKind::Internal, 0, None))
    }
}

impl AtomicSteps for Win32Steps {
    fn resolve_final(&mut self, p: &Path) -> Result<Option<PathBuf>, PlatformError> {
        let w = wide(p);
        // SAFETY: `w` は NUL 終端。アクセス権 0・共有すべてで開くだけ（読み書きしない）。
        let opened = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                0,
                SHARE_ALL,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        };
        match opened {
            // SAFETY: 直前に開いた有効なハンドルの所有権を取る（Drop で閉じる）。
            Ok(h) => {
                let h = unsafe { OwnedHandle::from_raw_handle(h.0) };
                Ok(Some(
                    final_path_of(HANDLE(h.as_raw_handle())).unwrap_or_else(|| p.to_path_buf()),
                ))
            }
            Err(e) => {
                let code = win32_code(e.code().0 as u32);
                if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
                    Ok(None)
                } else {
                    Err(map_error(code, Some(p)))
                }
            }
        }
    }

    fn stat(&mut self, p: &Path) -> Result<FileStat, PlatformError> {
        stat_path(p)
    }

    fn create_temp(&mut self, temp: &Path) -> Result<(), PlatformError> {
        let w = wide(temp);
        // SAFETY: `w` は NUL 終端。共有なし・CREATE_NEW で新しいファイルだけを作る。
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
        .map_err(|e| from_windows_error(&e, Some(temp)))?;
        // SAFETY: 直前に開いた有効なハンドルの所有権を取る。
        self.file = Some(unsafe { OwnedHandle::from_raw_handle(h.0) });
        Ok(())
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), PlatformError> {
        let h = self.handle()?;
        let mut rest = bytes;
        while !rest.is_empty() {
            let chunk = &rest[..rest.len().min(1 << 30)];
            let mut written = 0u32;
            // SAFETY: `chunk` は有効なスライス、`written` は書き込み先。
            unsafe { WriteFile(h, Some(chunk), Some(&mut written), None) }
                .map_err(|e| from_windows_error(&e, None))?;
            if written == 0 {
                return Err(PlatformError::new(ErrorKind::Io, 0, None));
            }
            rest = &rest[written as usize..];
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), PlatformError> {
        let h = self.handle()?;
        // SAFETY: 開いている一時ファイルのハンドル。
        unsafe { FlushFileBuffers(h) }.map_err(|e| from_windows_error(&e, None))
    }

    fn close(&mut self) -> Result<(), PlatformError> {
        match self.file.take() {
            None => Ok(()),
            // SAFETY: 所有権を `into_raw_handle` で外して 1 回だけ閉じる。
            Some(f) => unsafe { CloseHandle(HANDLE(f.into_raw_handle())) }
                .map_err(|e| from_windows_error(&e, None)),
        }
    }

    fn copy_metadata(&mut self, target: &Path, temp: &Path) {
        copy_metadata(target, temp);
    }

    fn replace(&mut self, target: &Path, temp: &Path) -> Result<(), PlatformError> {
        let (t, r) = (wide(target), wide(temp));
        // SAFETY: 2 つとも NUL 終端。単一のリネームで、元の名前は常に保存前か保存後のファイルを指す。
        unsafe {
            MoveFileExW(
                PCWSTR(r.as_ptr()),
                PCWSTR(t.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(|e| from_windows_error(&e, Some(target)))
    }

    fn move_new(&mut self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        let (f, t) = (wide(from), wide(to));
        // SAFETY: 2 つとも NUL 終端。`MOVEFILE_REPLACE_EXISTING` は付けない（置き換えない）。
        unsafe {
            MoveFileExW(
                PCWSTR(f.as_ptr()),
                PCWSTR(t.as_ptr()),
                MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(|e| from_windows_error(&e, Some(to)))
    }

    fn delete(&mut self, p: &Path) -> Result<(), PlatformError> {
        let w = wide(p);
        // SAFETY: `w` は NUL 終端。
        unsafe { DeleteFileW(PCWSTR(w.as_ptr())) }.map_err(|e| from_windows_error(&e, Some(p)))
    }

    fn random8(&mut self) -> Result<String, PlatformError> {
        let mut b = [0u8; 4];
        // SAFETY: `b` は書き込み可能な 4 バイト。アルゴリズムなし＋システム既定の乱数。
        let st = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if st.0 < 0 {
            return Err(map_error(st.0 as u32, None));
        }
        Ok(format!("{:08x}", u32::from_le_bytes(b)))
    }
}
