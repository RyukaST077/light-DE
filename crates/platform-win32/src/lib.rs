//! ulide-platform-win32：Win32 実装（M-021・M-022）。unsafe はこの crate に閉じ込める。
//!
//! アイドル時にタイマー・スレッド・ポーリングを作らず、ファイル・レジストリに書き込まない。

mod clipboard;
mod diag;
mod dialogs;
mod error;
mod fs;
mod fswatch;
mod git;
mod ime;
mod input;
mod job;
mod launcher;
mod menu;
mod paths;
mod perf;
mod pty;
#[cfg(test)]
mod pw_tests;
mod recycle;
mod render;
mod settings_dialog;
mod text;
mod theme;
mod window;

pub use diag::{RawFrame, Win32Clock, capture_frames};
pub use fs::Win32Fs;
pub use fswatch::Win32FsWatch;
pub use git::Win32GitRunner;
pub use launcher::Win32Launcher;
pub use paths::Win32Paths;
pub use perf::perf_theme_override;
pub use pty::Win32Pty;
pub use recycle::Win32Recycle;
pub use theme::Win32Display;
pub use window::Win32Window;

use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows_core::{PCWSTR, w};

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// DLL の検索先を System32 だけにする（I-01）。main の最初に呼ぶ。
pub fn init_process() {
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
}

/// 初期化失敗時の E-901 表示（I-23）。文言は呼び出し側から受け取る。
pub fn fatal_message_box(text: &str) {
    let wide = to_wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wide.as_ptr()),
            w!("ULIDE"),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// デバッガー（DebugView 等）への記録。
pub(crate) fn debug_out(s: &str) {
    let wide = to_wide(s);
    unsafe { OutputDebugStringW(PCWSTR(wide.as_ptr())) };
}
