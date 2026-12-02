//! OS のエラーコード → `PlatformError`（M-028 §4.10、research R-11、08 共通 §2.3）。
//!
//! Win32 のエラーを `ErrorKind` に変える唯一の場所。ファイルの内容は一切含めない（原則 V）。

use std::path::Path;

use ulide_platform::{ErrorKind, PlatformError};

pub(crate) const ERROR_FILE_NOT_FOUND: u32 = 2;
pub(crate) const ERROR_PATH_NOT_FOUND: u32 = 3;
pub(crate) const ERROR_ACCESS_DENIED: u32 = 5;
pub(crate) const ERROR_HANDLE_DISK_FULL: u32 = 39;
pub(crate) const ERROR_SHARING_VIOLATION: u32 = 32;
pub(crate) const ERROR_LOCK_VIOLATION: u32 = 33;
pub(crate) const ERROR_BAD_PATHNAME: u32 = 161;
pub(crate) const ERROR_FILE_EXISTS: u32 = 80;
pub(crate) const ERROR_DISK_FULL: u32 = 112;
pub(crate) const ERROR_INVALID_NAME: u32 = 123;
pub(crate) const ERROR_ALREADY_EXISTS: u32 = 183;
/// `IFileOperation` のエラー（sherrors.h、IF-004 §4：単位 #9 のごみ箱への移動）。
pub(crate) const COPYENGINE_E_REQUIRES_ELEVATION: u32 = 0x8027_0002;
pub(crate) const COPYENGINE_E_ACCESS_DENIED_SRC: u32 = 0x8027_0021;
pub(crate) const COPYENGINE_E_SHARING_VIOLATION_SRC: u32 = 0x8027_0027;

/// HRESULT が `FACILITY_WIN32`（`0x8007xxxx`）なら下位 16 ビットの Win32 コード、それ以外はそのまま。
pub(crate) fn win32_code(code: u32) -> u32 {
    if code & 0xFFFF_0000 == 0x8007_0000 {
        code & 0xFFFF
    } else {
        code
    }
}

/// Win32 のコード（または `FACILITY_WIN32` の HRESULT）を `ErrorKind` に分類する。
/// `COPYENGINE_E_*`（`IFileOperation`）は IF-004 §4 の対応（`E_ACCESSDENIED` は `FACILITY_WIN32` の 5）。
pub(crate) fn kind_of(code: u32) -> ErrorKind {
    match win32_code(code) {
        COPYENGINE_E_SHARING_VIOLATION_SRC => ErrorKind::Locked,
        COPYENGINE_E_ACCESS_DENIED_SRC | COPYENGINE_E_REQUIRES_ELEVATION => {
            ErrorKind::PermissionDenied
        }
        ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION => ErrorKind::Locked,
        ERROR_ACCESS_DENIED => ErrorKind::PermissionDenied,
        ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => ErrorKind::DiskFull,
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => ErrorKind::NotFound,
        ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS => ErrorKind::AlreadyExists,
        ERROR_INVALID_NAME | ERROR_BAD_PATHNAME => ErrorKind::InvalidName,
        _ => ErrorKind::Io,
    }
}

/// OS のエラーコードを `PlatformError` にする。`code` は元の値のまま持つ（HRESULT も 32 ビットのまま）。
pub(crate) fn map_error(code: u32, path: Option<&Path>) -> PlatformError {
    PlatformError::new(kind_of(code), code, path.map(Path::to_path_buf))
}

/// `windows` crate の `Error`（HRESULT）から。`FACILITY_WIN32` は Win32 コードにしてから変換する。
#[cfg(windows)]
pub(crate) fn from_windows_error(e: &windows::core::Error, path: Option<&Path>) -> PlatformError {
    map_error(win32_code(e.code().0 as u32), path)
}

/// 直前の失敗の `GetLastError()` を変換する。
#[cfg(windows)]
pub(crate) fn last_error(path: Option<&Path>) -> PlatformError {
    // SAFETY: 引数なしでスレッドのエラー値を読むだけ。
    let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
    map_error(code, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn table_win32_codes() {
        let cases: &[(u32, ErrorKind)] = &[
            (32, ErrorKind::Locked),
            (33, ErrorKind::Locked),
            (5, ErrorKind::PermissionDenied),
            (112, ErrorKind::DiskFull),
            (39, ErrorKind::DiskFull),
            (2, ErrorKind::NotFound),
            (3, ErrorKind::NotFound),
            (80, ErrorKind::AlreadyExists),
            (183, ErrorKind::AlreadyExists),
            (123, ErrorKind::InvalidName),
            (161, ErrorKind::InvalidName),
            (1175, ErrorKind::Io),
            (1, ErrorKind::Io),
            (0, ErrorKind::Io),
            (0xDEAD, ErrorKind::Io),
        ];
        for &(code, kind) in cases {
            let e = map_error(code, None);
            assert_eq!(e.kind, kind, "code {code}");
            assert_eq!(e.code, code, "code is kept");
            assert!(e.path.is_none() && e.backup.is_none());
        }
    }

    #[test]
    fn table_hresult_facility_win32() {
        let cases: &[(u32, ErrorKind)] = &[
            (0x8007_0020, ErrorKind::Locked),
            (0x8007_0005, ErrorKind::PermissionDenied),
            (0x8007_0070, ErrorKind::DiskFull),
            (0x8007_0002, ErrorKind::NotFound),
            (0x8007_0003, ErrorKind::NotFound),
            (0x8007_0050, ErrorKind::AlreadyExists),
            (0x8007_007B, ErrorKind::InvalidName),
            (0x8007_0497, ErrorKind::Io),
            // FACILITY_WIN32 以外は下位ビットが同じでも Io
            (0x8000_4005, ErrorKind::Io),
            (0x8001_0005, ErrorKind::Io),
        ];
        for &(code, kind) in cases {
            let e = map_error(code, None);
            assert_eq!(e.kind, kind, "hresult {code:#x}");
            assert_eq!(e.code, code, "hresult is kept as is");
        }
        assert_eq!(win32_code(0x8007_0005), 5);
        assert_eq!(win32_code(5), 5);
        assert_eq!(win32_code(0x8000_4005), 0x8000_4005);
    }

    /// 単位 #9：`IFileOperation` の HRESULT（IF-004 §4、contracts/platform-fileops-recycle.md §2）。
    #[test]
    fn table_copyengine_hresults() {
        let cases: &[(u32, ErrorKind)] = &[
            (COPYENGINE_E_SHARING_VIOLATION_SRC, ErrorKind::Locked),
            (COPYENGINE_E_ACCESS_DENIED_SRC, ErrorKind::PermissionDenied),
            (COPYENGINE_E_REQUIRES_ELEVATION, ErrorKind::PermissionDenied),
            (0x8007_0005, ErrorKind::PermissionDenied), // E_ACCESSDENIED
            (0x8007_0002, ErrorKind::NotFound),
            (0x8027_0001, ErrorKind::Io), // COPYENGINE_E_CANCELLED など他の値
        ];
        for &(code, kind) in cases {
            let e = map_error(code, None);
            assert_eq!(e.kind, kind, "hresult {code:#x}");
            assert_eq!(e.code, code);
        }
        // windows crate の定義と同じ値
        use windows::Win32::UI::Shell as sh;
        assert_eq!(
            sh::COPYENGINE_E_SHARING_VIOLATION_SRC.0 as u32,
            COPYENGINE_E_SHARING_VIOLATION_SRC
        );
        assert_eq!(
            sh::COPYENGINE_E_ACCESS_DENIED_SRC.0 as u32,
            COPYENGINE_E_ACCESS_DENIED_SRC
        );
        assert_eq!(
            sh::COPYENGINE_E_REQUIRES_ELEVATION.0 as u32,
            COPYENGINE_E_REQUIRES_ELEVATION
        );
    }

    #[test]
    fn keeps_path() {
        let p = PathBuf::from(r"C:\a\b.txt");
        let e = map_error(2, Some(&p));
        assert_eq!(e.path.as_deref(), Some(p.as_path()));
    }

    #[test]
    fn last_error_reads_thread_value() {
        use windows::Win32::Foundation::SetLastError;
        use windows::Win32::Foundation::WIN32_ERROR;
        // SAFETY: スレッド固有のエラー値を設定するだけ。
        unsafe { SetLastError(WIN32_ERROR(ERROR_DISK_FULL)) };
        let e = last_error(None);
        assert_eq!(e.kind, ErrorKind::DiskFull);
        assert_eq!(e.code, ERROR_DISK_FULL);
    }
}
