//! 表示環境（T015）：アプリのテーマ設定の読み取りとタイトルバーのダーク化。

use std::ffi::c_void;

use ulide_platform::ui::{Display, FontFamily};
use windows::Win32::Foundation::HWND;
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWriteCreateFactory, IDWriteFactory, IDWriteFont1,
    IDWriteFontCollection, IDWriteFontFamily,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_core::{BOOL, Interface, PCWSTR, w};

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

    /// システムフォントコレクションに家族名があるか（PW04）。
    /// 確認できない場合は true（ユーザー設定を捨てない）。
    fn font_exists(&self, name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        let Some(coll) = system_collection() else {
            return true;
        };
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut index = 0u32;
        let mut exists = BOOL::default();
        // SAFETY: wide は NUL 終端で呼び出し中有効。出力先は有効なローカル変数。
        let r = unsafe { coll.FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists) };
        match r {
            Ok(()) => exists.as_bool(),
            Err(_) => true,
        }
    }

    /// システムの全フォント家族（PW05）。等幅を先頭、各グループは大文字小文字無視の名前順。
    fn font_families(&self) -> Vec<FontFamily> {
        let Some(coll) = system_collection() else {
            return Vec::new();
        };
        let locale = user_locale();
        let count = unsafe { coll.GetFontFamilyCount() };
        let mut out: Vec<FontFamily> = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(family) = (unsafe { coll.GetFontFamily(i) }) else {
                continue;
            };
            let Some(name) = family_name(&family, &locale) else {
                continue;
            };
            if name.is_empty() || name.starts_with('@') {
                continue;
            }
            out.push(FontFamily {
                name,
                mono: family_is_mono(&family),
            });
        }
        // 大文字小文字は ASCII だけ同一視する（フォント名はほぼ ASCII。名前ごとの小文字の文字列を作らない）
        out.sort_unstable_by(|a, b| {
            fn fold(s: &str) -> impl Iterator<Item = u8> + '_ {
                s.bytes().map(|c| c.to_ascii_lowercase())
            }
            b.mono
                .cmp(&a.mono)
                .then_with(|| fold(&a.name).cmp(fold(&b.name)))
                .then_with(|| a.name.cmp(&b.name))
        });
        out.dedup_by(|a, b| a.name == b.name);
        out
    }
}

/// システムフォントコレクション（ダウンロード可能フォントは確認しない: NFR-013）。
fn system_collection() -> Option<IDWriteFontCollection> {
    // SAFETY: 共有ファクトリの生成と取得のみ。失敗は None。
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let mut coll: Option<IDWriteFontCollection> = None;
        factory.GetSystemFontCollection(&mut coll, false).ok()?;
        coll
    }
}

/// ユーザーのロケール名（NUL なし UTF-16）。取得できなければ空。
fn user_locale() -> Vec<u16> {
    let mut buf = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
    // SAFETY: buf は有効な書き込み可能バッファ。
    let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if n > 1 {
        buf[..(n as usize - 1)].to_vec()
    } else {
        Vec::new()
    }
}

/// 家族名をユーザーロケール → en-us → 先頭の順で取得する。
fn family_name(family: &IDWriteFontFamily, locale: &[u16]) -> Option<String> {
    // SAFETY: COM 呼び出し。出力先は有効なローカル変数。
    unsafe {
        let names = family.GetFamilyNames().ok()?;
        let find = |loc: &[u16]| -> Option<u32> {
            let mut z: Vec<u16> = loc.to_vec();
            z.push(0);
            let mut idx = 0u32;
            let mut exists = BOOL::default();
            names
                .FindLocaleName(PCWSTR(z.as_ptr()), &mut idx, &mut exists)
                .ok()?;
            exists.as_bool().then_some(idx)
        };
        let en: Vec<u16> = "en-us".encode_utf16().collect();
        let idx = (!locale.is_empty())
            .then(|| find(locale))
            .flatten()
            .or_else(|| find(&en))
            .unwrap_or(0);
        let len = names.GetStringLength(idx).ok()? as usize;
        let mut buf = vec![0u16; len + 1];
        names.GetString(idx, &mut buf).ok()?;
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

/// 標準ウェイト/ストレッチ/スタイルのフォントが等幅か。失敗は false。
fn family_is_mono(family: &IDWriteFontFamily) -> bool {
    // SAFETY: COM 呼び出しのみ。
    unsafe {
        family
            .GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )
            .ok()
            .and_then(|f| f.cast::<IDWriteFont1>().ok())
            .is_some_and(|f| f.IsMonospacedFont().as_bool())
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

    #[test]
    fn pw04_font_exists() {
        assert!(Win32Display.font_exists("Segoe UI"));
        assert!(!Win32Display.font_exists("NoSuchFont_ulide"));
        assert!(!Win32Display.font_exists(""));
    }

    #[test]
    fn pw05_font_families() {
        let t = std::time::Instant::now();
        let fams = Win32Display.font_families();
        let ms = t.elapsed().as_millis();
        println!("font_families: {} 件, {ms} ms", fams.len());
        if !cfg!(debug_assertions) {
            assert!(ms <= 300, "列挙が遅い: {ms} ms");
        }
        let c = fams
            .iter()
            .find(|f| f.name == "Consolas")
            .expect("Consolas");
        assert!(c.mono);
        let first_non_mono = fams.iter().position(|f| !f.mono).unwrap_or(fams.len());
        assert!(fams[first_non_mono..].iter().all(|f| !f.mono));
        for group in [&fams[..first_non_mono], &fams[first_non_mono..]] {
            assert!(
                group
                    .windows(2)
                    .all(|w| w[0].name.to_lowercase() <= w[1].name.to_lowercase())
            );
        }
        let mut names: Vec<&str> = fams.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(n, names.len(), "重複あり");
        assert!(fams.iter().all(|f| !f.name.starts_with('@')));
    }
}
