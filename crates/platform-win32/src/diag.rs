//! 診断の補助（R-15・R-17）：スタックの位置の取得と現地時刻。
//!
//! `capture_frames` はパニックフックの中で呼ぶので、確保は結果の `Vec` と名前の `String` だけ
//! （アドレスの配列・名前の一時バッファはスタック）。

use std::ffi::c_void;
use std::time::{SystemTime, UNIX_EPOCH};

use ulide_platform::clock::{
    Clock, DateParts, filetime_to_unix_ms, unix_ms_to_filetime, utc_parts,
};
use windows::Win32::Foundation::{FILETIME, HMODULE};
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows_core::PCWSTR;

/// スタックの 1 フレーム（TBL-004 の `<モジュール名>+0x<オフセット>`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFrame {
    /// モジュールのファイル名だけ（フォルダを含まない）。分からないアドレスは `"?"`
    pub module: String,
    /// モジュールの先頭からのオフセット。モジュールが分からなければアドレスそのもの
    pub offset: u64,
}

/// 取り出すフレーム数の上限（スタック上の配列の大きさ）。
const MAX_FRAMES: usize = 128;
/// モジュールのパスを受ける大きさ（UTF-16 の単位数。超えたら切り詰められた末尾を使う）。
const NAME_BUF: usize = 512;

/// 呼び出し元から `skip` 個を飛ばして最大 `max` 個のフレームを返す（R-15）。この関数自身は数えない。
#[inline(never)]
pub fn capture_frames(skip: u32, max: u32) -> Vec<RawFrame> {
    let want = (max as usize).min(MAX_FRAMES);
    if want == 0 {
        return Vec::new();
    }
    let mut addrs = [std::ptr::null_mut::<c_void>(); MAX_FRAMES];
    // SAFETY: `addrs` は `MAX_FRAMES` 個の書き込み可能な配列で、`want` はその以下。
    let n = unsafe { RtlCaptureStackBackTrace(skip.saturating_add(1), &mut addrs[..want], None) }
        as usize;
    let mut out = Vec::with_capacity(n);
    for &a in &addrs[..n] {
        out.push(frame_of(a as usize));
    }
    out
}

fn frame_of(addr: usize) -> RawFrame {
    let unknown = RawFrame {
        module: "?".to_owned(),
        offset: addr as u64,
    };
    let mut module = HMODULE::default();
    // SAFETY: `FROM_ADDRESS` ではアドレスを名前の引数に渡す。参照カウントは増やさない。
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(addr as *const u16),
            &mut module,
        )
    };
    if found.is_err() || module.0.is_null() {
        return unknown;
    }
    let mut buf = [0u16; NAME_BUF];
    // SAFETY: `buf` は書き込み可能なスライス。
    let len = unsafe { GetModuleFileNameW(Some(module), &mut buf) } as usize;
    let path = &buf[..len.min(NAME_BUF)];
    let name = match path.iter().rposition(|&c| c == u16::from(b'\\')) {
        Some(i) => &path[i + 1..],
        None => path,
    };
    if name.is_empty() {
        return unknown;
    }
    RawFrame {
        module: String::from_utf16_lossy(name),
        offset: (addr as u64).wrapping_sub(module.0 as usize as u64),
    }
}

/// 現在時刻と現地時刻（R-17、A-029）。現地時刻は `FileTimeToLocalFileTime`（現在のバイアス）に
/// 自前の暦の計算（`utc_parts`）を組み合わせる。
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32Clock;

impl Clock for Win32Clock {
    fn now_unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }

    fn local_parts(&self, unix_ms: u64) -> DateParts {
        let ft = unix_ms_to_filetime(unix_ms);
        if ft == u64::MAX {
            return utc_parts(unix_ms);
        }
        let src = FILETIME {
            dwLowDateTime: ft as u32,
            dwHighDateTime: (ft >> 32) as u32,
        };
        let mut local = FILETIME::default();
        // SAFETY: 有効な `FILETIME` への参照と書き込み先。
        if unsafe { FileTimeToLocalFileTime(&src, &mut local) }.is_err() {
            return utc_parts(unix_ms);
        }
        let l = (u64::from(local.dwHighDateTime) << 32) | u64::from(local.dwLowDateTime);
        utc_parts(filetime_to_unix_ms(l))
    }
}
