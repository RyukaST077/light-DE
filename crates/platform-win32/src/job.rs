//! ジョブオブジェクト（M-026 §4.6、IF-001 §3.1 の手順 4、ADR-008、019 の R-01）。
//!
//! 2 段で使う。外側（`Job::kill_on_close`）は 1 ウィンドウに 1 つで、全セッションのシェルと子孫を入れる。
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` なので、IDE が異常終了してもハンドルが閉じられた時点で
//! OS が残りを終了させる。内側（`Job::plain`）はセッションごとに 1 つで制限はなく、数える・名前を取る・
//! 強制終了するのはこちらだけ（入れ子のジョブ：Windows 8 以降）。

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_core::PCWSTR;

/// 最初に確保するプロセス ID の数（R-05：足りなければ 1 回だけ広げる）。
const INITIAL_IDS: usize = 64;

fn internal(code: u32) -> PlatformError {
    PlatformError::new(ErrorKind::Internal, code, None)
}

/// ジョブ。`OwnedHandle` は `Send + Sync` なのでそのまま共有できる。
pub(crate) struct Job {
    handle: OwnedHandle,
}

impl Job {
    /// 外側（ウィンドウ）のジョブ：作って `KILL_ON_JOB_CLOSE` を設定する。
    pub(crate) fn kill_on_close() -> Result<Self, PlatformError> {
        let job = Self::plain()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` は呼び出しの間生きていて、サイズも一致する。
        unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .map_err(|e| internal(e.code().0 as u32))?;
        Ok(job)
    }

    /// 内側（セッション）のジョブ：制限なし。ハンドルを閉じても中のプロセスは終わらない。
    pub(crate) fn plain() -> Result<Self, PlatformError> {
        // SAFETY: 引数はすべて有効か null。返ったハンドルはここで一意に所有する。
        let raw = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .map_err(|e| internal(e.code().0 as u32))?;
        // SAFETY: 作ったばかりの一意のハンドル。
        let handle = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        Ok(Self { handle })
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }

    /// プロセスをジョブへ入れる（`CREATE_SUSPENDED` で作った直後に呼ぶ）。
    pub(crate) fn assign(&self, process: HANDLE) -> Result<(), PlatformError> {
        // SAFETY: 両方とも呼び出し側が生かしている有効なハンドル。
        unsafe { AssignProcessToJobObject(self.raw(), process) }
            .map_err(|e| internal(e.code().0 as u32))
    }

    /// ジョブ内のすべてのプロセスを終了させる。失敗は `false`（IDE の終了時のジョブのハンドルの解放に任せる）。
    pub(crate) fn terminate(&self, code: u32) -> bool {
        // SAFETY: 有効なジョブのハンドル。
        unsafe { TerminateJobObject(self.raw(), code) }.is_ok()
    }

    /// `(割り当て済みの数, 取得できた ID)`。取れなければ `None`。
    fn query(&self) -> Option<(usize, Vec<u32>)> {
        let mut capacity = INITIAL_IDS;
        for _ in 0..2 {
            // 先頭は NumberOfAssignedProcesses・NumberOfProcessIdsInList（各 u32）、続いて ULONG_PTR の配列。
            let mut buf = vec![0u64; 1 + capacity];
            // SAFETY: `buf` は呼び出しの間生きていて、渡すバイト数は確保した大きさ。
            let r = unsafe {
                QueryInformationJobObject(
                    Some(self.raw()),
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr() as *mut c_void,
                    (buf.len() * size_of::<u64>()) as u32,
                    None,
                )
            };
            let header = buf[0];
            let assigned = (header & 0xFFFF_FFFF) as usize;
            let listed = (header >> 32) as usize;
            if r.is_ok() {
                let ids = buf[1..1 + listed.min(capacity)]
                    .iter()
                    .map(|&id| id as u32)
                    .collect();
                return Some((assigned, ids));
            }
            // ERROR_MORE_DATA：件数だけは入っている。広げて 1 回だけやり直す。
            if assigned <= capacity {
                return None;
            }
            capacity = assigned + 8;
        }
        None
    }

    /// ジョブ内のプロセス ID。取れなければ `None`。
    pub(crate) fn process_ids(&self) -> Option<Vec<u32>> {
        self.query().map(|(_, ids)| ids)
    }

    /// ジョブ内のプロセス数。取れなければ `None`。
    pub(crate) fn process_count(&self) -> Option<usize> {
        self.query().map(|(n, _)| n)
    }
}
