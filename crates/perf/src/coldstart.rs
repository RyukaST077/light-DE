//! `startup --cold`：スタンバイリストの破棄（M-037 §4.3、R-03）。
//!
//! `SeProfileSingleProcessPrivilege` を有効にして `NtSetSystemInformation(SystemMemoryListInformation, MemoryPurgeStandbyList)`
//! を呼ぶ。外部の実行ファイル（RAMMap）に頼らない。管理者権限が無ければ権限が付かず Err（`startup` は終了コード 2）。

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::w;

/// `SystemMemoryListInformation`
const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
/// `MemoryPurgeStandbyList`
const MEMORY_PURGE_STANDBY_LIST: i32 = 4;

// `windows` の Wdk 機能の束縛を避け、ntdll の関数を直接宣言する（perf は配布物外）
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSetSystemInformation(class: i32, info: *mut c_void, len: u32) -> i32;
}

/// `SeProfileSingleProcessPrivilege` を有効にする。付与されなければ（管理者でない）Err
pub fn enable_privilege() -> Result<(), String> {
    // SAFETY: 自プロセスのトークンのハンドルを開いて閉じる。構造体は呼び出しの間だけ有効なローカル変数
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .map_err(|e| format!("OpenProcessToken: {e}"))?;
        let mut tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: Default::default(),
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let r = LookupPrivilegeValueW(
            None,
            w!("SeProfileSingleProcessPrivilege"),
            &mut tp.Privileges[0].Luid,
        )
        .map_err(|e| format!("LookupPrivilegeValueW: {e}"))
        .and_then(|()| {
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None)
                .map_err(|e| format!("AdjustTokenPrivileges: {e}"))
        })
        .and_then(|()| {
            if GetLastError() == ERROR_NOT_ALL_ASSIGNED {
                Err("SeProfileSingleProcessPrivilege is not held (run as administrator)".into())
            } else {
                Ok(())
            }
        });
        let _ = CloseHandle(token);
        r
    }
}

/// スタンバイリストを破棄する（`enable_privilege` の後）
pub fn purge_standby() -> Result<(), String> {
    let mut cmd: i32 = MEMORY_PURGE_STANDBY_LIST;
    // SAFETY: 4 バイトの入力をローカル変数から渡す
    let status = unsafe {
        NtSetSystemInformation(
            SYSTEM_MEMORY_LIST_INFORMATION,
            &mut cmd as *mut i32 as *mut c_void,
            size_of::<i32>() as u32,
        )
    };
    if status >= 0 {
        Ok(())
    } else {
        Err(format!(
            "NtSetSystemInformation(MemoryPurgeStandbyList) failed: NTSTATUS {status:#010x}"
        ))
    }
}
