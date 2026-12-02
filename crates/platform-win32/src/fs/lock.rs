//! M-028 §4.6・§4.7：エラーログの追記（`append_locked`）とロックファイル（`create_lock`・`try_claim_lock`）。
//! 単位 #11、contracts/platform-recovery.md §1。`unsafe` は Win32 呼び出しに限る。

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use ulide_platform::fs::{LockClaim, LockHandle};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, DeleteFileW, FILE_APPEND_DATA,
    FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    MOVEFILE_REPLACE_EXISTING, MoveFileExW, OPEN_ALWAYS, OPEN_EXISTING, WriteFile,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_core::PCWSTR;

use super::win32_steps::{stat_path, wide};
use crate::error::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, from_windows_error,
    last_error, win32_code,
};

/// 取得したミューテックス（drop で `ReleaseMutex` → `CloseHandle`。同じスレッドで drop する）。
struct MutexGuard(HANDLE);

impl Drop for MutexGuard {
    fn drop(&mut self) {
        // SAFETY: `acquire` が取得して所有しているハンドル。取得したスレッドから 1 回だけ解放して閉じる。
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// 名前付きミューテックスを `wait_ms` まで待って取る。`WAIT_ABANDONED`（持ち主が解放せずに終了）も
/// 取得扱い。時間切れは `Locked`。
fn acquire(name: &str, wait_ms: u32, p: &Path) -> Result<MutexGuard, PlatformError> {
    let n = crate::to_wide(name);
    // SAFETY: `n` は NUL 終端。セキュリティ属性は既定、最初は所有しない。
    let h = unsafe { CreateMutexW(None, false, PCWSTR(n.as_ptr())) }
        .map_err(|e| from_windows_error(&e, Some(p)))?;
    // SAFETY: 直前に作った（開いた）有効なハンドル。
    let r = unsafe { WaitForSingleObject(h, wait_ms) };
    if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
        return Ok(MutexGuard(h));
    }
    let err = if r == WAIT_TIMEOUT {
        PlatformError::new(ErrorKind::Locked, WAIT_TIMEOUT.0, Some(p.to_path_buf()))
    } else {
        debug_assert_eq!(r, WAIT_FAILED);
        last_error(Some(p))
    };
    // SAFETY: 取得できなかったハンドルを閉じる。
    unsafe {
        let _ = CloseHandle(h);
    }
    Err(err)
}

/// 追記で開く（無ければ作る。共有は読み・書き・削除を許す）。
fn open_append(w: &[u16]) -> windows::core::Result<OwnedHandle> {
    // SAFETY: `w` は NUL 終端。
    let h = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            FILE_APPEND_DATA.0,
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0),
            None,
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }?;
    // SAFETY: 直前に開いた有効なハンドルの所有権を取る（Drop で閉じる）。
    Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
}

/// 1 回の `WriteFile` で全量を書く（追記モードなので他のプロセスの行と混ざらない）。
fn write_once(h: &OwnedHandle, line: &[u8], p: &Path) -> Result<(), PlatformError> {
    let mut written = 0u32;
    // SAFETY: `line` は有効なスライス、`written` は書き込み先。ハンドルは開いている。
    unsafe {
        WriteFile(
            HANDLE(h.as_raw_handle()),
            Some(line),
            Some(&mut written),
            None,
        )
    }
    .map_err(|e| from_windows_error(&e, Some(p)))?;
    if written as usize != line.len() {
        return Err(PlatformError::new(ErrorKind::Io, 0, Some(p.to_path_buf())));
    }
    Ok(())
}

/// M-028 §4.6。
pub(super) fn append_locked(
    p: &Path,
    rotate: &dyn Fn(u64) -> bool,
    rotated: &Path,
    line: &[u8],
    mutex: &str,
    wait_ms: u32,
) -> Result<(), PlatformError> {
    let _guard = acquire(mutex, wait_ms, p)?;
    let st = stat_path(p)?;
    if st.exists && rotate(st.size) {
        let (a, b) = (wide(p), wide(rotated));
        // SAFETY: 2 つとも NUL 終端。`rotated` は置き換える。
        unsafe {
            MoveFileExW(
                PCWSTR(a.as_ptr()),
                PCWSTR(b.as_ptr()),
                MOVEFILE_REPLACE_EXISTING,
            )
        }
        .map_err(|e| from_windows_error(&e, Some(p)))?;
    }
    let w = wide(p);
    let h = match open_append(&w) {
        Ok(h) => h,
        Err(e) if win32_code(e.code().0 as u32) == ERROR_PATH_NOT_FOUND => {
            // 親フォルダが無い（`logs\` は必要になったときに作る）。退避がまだ無いとデータ領域の
            // `UltraLightIDE\` も無いので、その 1 つ上から順に 2 段まで作る（`LOCALAPPDATA` は作らない）。
            // 競合で既にあっても失敗は無視してやり直す
            if let Some(parent) = p.parent() {
                for dir in [parent.parent(), Some(parent)].into_iter().flatten() {
                    let pw = wide(dir);
                    // SAFETY: `pw` は NUL 終端。
                    let _ = unsafe { CreateDirectoryW(PCWSTR(pw.as_ptr()), None) };
                }
            }
            open_append(&w).map_err(|e| from_windows_error(&e, Some(p)))?
        }
        Err(e) => return Err(from_windows_error(&e, Some(p))),
    };
    if line.is_empty() {
        return Ok(());
    }
    write_once(&h, line, p)
}

/// M-028 §4.7。共有なしで新しく作り、内容を書いて開いたまま返す。
pub(super) fn create_lock(p: &Path, content: &[u8]) -> Result<LockHandle, PlatformError> {
    let w = wide(p);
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
    .map_err(|e| from_windows_error(&e, Some(p)))?;
    // SAFETY: 直前に開いた有効なハンドルの所有権を取る（Drop で閉じる）。
    let h = unsafe { OwnedHandle::from_raw_handle(h.0) };
    if !content.is_empty()
        && let Err(e) = write_once(&h, content, p)
    {
        // 空のロックを残さない（閉じてから消す。失敗は無視）
        drop(h);
        // SAFETY: `w` は NUL 終端。
        let _ = unsafe { DeleteFileW(PCWSTR(w.as_ptr())) };
        return Err(e);
    }
    Ok(LockHandle::new(h))
}

/// M-028 §4.7（A-027：無ければ作らずに `Missing`）。
pub(super) fn try_claim_lock(p: &Path) -> Result<LockClaim, PlatformError> {
    let w = wide(p);
    // SAFETY: `w` は NUL 終端。共有なしで既存のファイルだけを開く。
    let r = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    match r {
        // SAFETY: 直前に開いた有効なハンドルの所有権を取る（Drop で閉じる）。
        Ok(h) => Ok(LockClaim::Claimed(LockHandle::new(unsafe {
            OwnedHandle::from_raw_handle(h.0)
        }))),
        Err(e) => match win32_code(e.code().0 as u32) {
            ERROR_SHARING_VIOLATION => Ok(LockClaim::InUse),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(LockClaim::Missing),
            _ => Err(from_windows_error(&e, Some(p))),
        },
    }
}
