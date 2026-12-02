//! 表示環境（T015）：アプリのテーマ設定の読み取りとタイトルバーのダーク化。

use std::ffi::c_void;

use ulide_platform::ui::Display;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_core::{BOOL, w};

/// `Display` の実装。ウィンドウ作成前に呼べる。
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32Display;

impl Display for Win32Display {
    /// `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme` の
    /// 読み取りのみ（I-02）。失敗は None。
    fn apps_use_light_theme(&self) -> Option<bool> {
        let mut data: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut data as *mut u32 as *mut c_void),
                Some(&mut size),
            )
        };
        r.is_ok().then_some(data != 0)
    }
}

/// タイトルバーのダーク／ライト（`DWMWA_USE_IMMERSIVE_DARK_MODE`）。失敗は無視。
pub(crate) fn set_dark_titlebar(hwnd: HWND, dark: bool) {
    let v = BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &v as *const BOOL as *const c_void,
            size_of::<BOOL>() as u32,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_theme_does_not_panic() {
        // 値はマシン依存。読めても読めなくてもよい（読み取りのみ）
        let _ = Win32Display.apps_use_light_theme();
    }
}
