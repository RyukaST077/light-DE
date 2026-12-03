//! `Win32Paths`：パスの正規化と比較（M-028 §4.1、00_Interface_Common §2.4、research R-14）。

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ulide_platform::fs::Paths;
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Globalization::CompareStringOrdinal;
use windows::Win32::Storage::FileSystem::GetFullPathNameW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_core::PCWSTR;

use crate::error::{ERROR_BAD_PATHNAME, ERROR_INVALID_NAME, last_error};

/// この長さ（UTF-16 の単位数）以上のパスに `\\?\` を付ける（`MAX_PATH` = 260：I-05）。
const LONG_PATH_LEN: usize = 260;

/// `Paths` の Win32 実装（M-028 §4.1）。状態を持たない（`Send + Sync`）。
///
/// `normalize` は絶対パス化・デバイス名の拒否・長いパスへの `\\?\` 付与、
/// `same_path` は大文字小文字を区別しない比較（08 共通 §2.4）。
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32Paths;

impl Paths for Win32Paths {
    fn normalize(&self, p: &Path) -> Result<PathBuf, PlatformError> {
        normalize(p)
    }

    fn same_path(&self, a: &Path, b: &Path) -> bool {
        let a: Vec<u16> = strip_extended(a.as_os_str().encode_wide().collect());
        let b: Vec<u16> = strip_extended(b.as_os_str().encode_wide().collect());
        // SAFETY: 長さ付きのスライスを渡すだけ（NUL 終端は不要）。
        unsafe { CompareStringOrdinal(&a, &b, true) }.0 == 2 // CSTR_EQUAL
    }

    /// `%LOCALAPPDATA%\UltraLightIDE`（単位 #11：R-05、A-023）。作成はしない。プロセスで 1 回だけ求める。
    fn data_dir(&self) -> Option<PathBuf> {
        static DATA_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
        DATA_DIR
            .get_or_init(|| data_dir_from(std::env::var_os("LOCALAPPDATA")))
            .clone()
    }

    /// `%USERPROFILE%`（絶対パスのときだけ。単位 #12）。存在の確認はしない（ターミナルの制御スレッドが行う）。
    fn home_dir(&self) -> Option<PathBuf> {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }
}

/// データ領域のフォルダ名（ADR-013）。
const DATA_DIR_NAME: &str = "UltraLightIDE";

/// `local_app_data` が絶対パスならそれを、無い・相対なら既知のフォルダ（`SHGetKnownFolderPath`）を使う。
/// 環境変数がある通常の起動では shell32 を呼ばない（遅延ロードの DLL を読み込まない：R-05）。
pub(crate) fn data_dir_from(local_app_data: Option<OsString>) -> Option<PathBuf> {
    let base = match local_app_data.map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => known_local_app_data()?,
    };
    Some(base.join(DATA_DIR_NAME))
}

/// `SHGetKnownFolderPath(FOLDERID_LocalAppData)`（環境変数が使えないときだけ呼ぶ）。
fn known_local_app_data() -> Option<PathBuf> {
    // SAFETY: 既知のフォルダ ID と既定のフラグ。返る文字列は `CoTaskMemFree` で 1 回だけ解放する。
    unsafe {
        let s = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).ok()?;
        let path = OsString::from_wide(s.as_wide());
        CoTaskMemFree(Some(s.0.cast_const().cast()));
        Some(PathBuf::from(path))
    }
}

fn invalid(code: u32, p: &Path) -> PlatformError {
    PlatformError::new(ErrorKind::InvalidName, code, Some(p.to_path_buf()))
}

fn starts_with(w: &[u16], prefix: &str) -> bool {
    let mut it = w.iter();
    prefix
        .encode_utf16()
        .all(|c| it.next().is_some_and(|&x| x == c))
}

fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `\\?\C:\…` → `C:\…`、`\\?\UNC\s\x` → `\\s\x`。それ以外はそのまま。
fn strip_extended(w: Vec<u16>) -> Vec<u16> {
    if starts_with(&w, r"\\?\UNC\") {
        let mut out = wide_str(r"\\");
        out.extend_from_slice(&w[8..]);
        out
    } else if starts_with(&w, r"\\?\")
        && w.len() >= 6
        && w[5] == u16::from(b':')
        && w[4] < 128
        && (w[4] as u8).is_ascii_alphabetic()
    {
        w[4..].to_vec()
    } else {
        w
    }
}

/// 予約されたデバイス名か（`CON`、`nul.txt`、`COM1:` など。大文字小文字を区別しない）。
fn is_reserved_component(name: &str) -> bool {
    let stem = name
        .split(['.', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
    let up = stem.to_ascii_uppercase();
    match up.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => {
            let b = up.as_bytes();
            b.len() == 4
                && (up.starts_with("COM") || up.starts_with("LPT"))
                && (b'1'..=b'9').contains(&b[3])
        }
    }
}

/// 絶対パス化済みの文字列の「要素」のうち、予約名のものがあるか。
fn has_reserved_component(full: &[u16]) -> bool {
    let s = String::from_utf16_lossy(full);
    // ルート部分（`C:`、`\\server\share`）は調べない。
    let rest: &str = if let Some(unc) = s.strip_prefix(r"\\") {
        let mut it = unc.splitn(3, '\\');
        it.next();
        it.next();
        it.next().unwrap_or("")
    } else if s.len() >= 2 && s.as_bytes()[1] == b':' {
        &s[2..]
    } else {
        &s
    };
    rest.split('\\')
        .filter(|c| !c.is_empty())
        .any(is_reserved_component)
}

fn normalize(p: &Path) -> Result<PathBuf, PlatformError> {
    let mut input: Vec<u16> = p.as_os_str().encode_wide().collect();
    if input.is_empty() || input.contains(&0) {
        return Err(invalid(ERROR_INVALID_NAME, p));
    }
    // デバイスパス（`\\.\`）と、ドライブ・UNC 以外の `\\?\` は受け付けない。
    if starts_with(&input, r"\\.\") {
        return Err(invalid(ERROR_BAD_PATHNAME, p));
    }
    if starts_with(&input, r"\\?\") {
        let stripped = strip_extended(input.clone());
        if stripped.len() == input.len() {
            return Err(invalid(ERROR_BAD_PATHNAME, p));
        }
        input = stripped;
    }
    input.push(0);

    let mut buf = vec![0u16; LONG_PATH_LEN];
    let full: Vec<u16> = loop {
        // SAFETY: `input` は NUL 終端、`buf` は書き込み可能なスライス。
        let n = unsafe { GetFullPathNameW(PCWSTR(input.as_ptr()), Some(&mut buf), None) } as usize;
        if n == 0 {
            return Err(last_error(Some(p)));
        }
        if n < buf.len() {
            break buf[..n].to_vec();
        }
        buf.resize(n + 1, 0);
    };

    // `GetFullPathNameW` は `nul` を `\\.\nul` にするので、変換後にも検査する。
    if starts_with(&full, r"\\.\") || starts_with(&full, r"\\?\") || has_reserved_component(&full) {
        return Err(invalid(ERROR_BAD_PATHNAME, p));
    }

    let out = if full.len() >= LONG_PATH_LEN {
        if starts_with(&full, r"\\") {
            // `\\server\share\…` → `\\?\UNC\server\share\…`
            let mut o = wide_str(r"\\?\UNC\");
            o.extend_from_slice(&full[2..]);
            o
        } else {
            let mut o = wide_str(r"\\?\");
            o.extend_from_slice(&full);
            o
        }
    } else {
        full
    };
    Ok(PathBuf::from(OsString::from_wide(&out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(s: &str) -> Result<PathBuf, PlatformError> {
        Win32Paths.normalize(Path::new(s))
    }

    #[test]
    fn reserved_names_are_invalid() {
        for s in [
            r"C:\dir\CON",
            r"C:\dir\con",
            r"C:\dir\Prn",
            r"C:\dir\AUX",
            r"C:\dir\nul.txt",
            r"C:\dir\NUL.tar.gz",
            r"C:\dir\COM1",
            r"C:\dir\com9.log",
            r"C:\dir\LPT1",
            r"C:\dir\lpt9.x",
            r"C:\con\file.txt",
            r"C:\dir\nul ",
            r"C:\dir\COM1:stream",
            "nul",
            "COM3",
            r"\\.\COM1",
            r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device\x",
        ] {
            let e = norm(s).expect_err(s);
            assert_eq!(e.kind, ErrorKind::InvalidName, "{s}");
        }
        assert_eq!(norm("").unwrap_err().kind, ErrorKind::InvalidName);
    }

    #[test]
    fn similar_names_are_valid() {
        for s in [
            r"C:\dir\console.txt",
            r"C:\dir\conx",
            r"C:\dir\com0",
            r"C:\dir\com10",
            r"C:\dir\lpt",
            r"C:\dir\a.nul",
            r"C:\dir\nu",
        ] {
            let p = norm(s).unwrap_or_else(|e| panic!("{s}: {e}"));
            assert_eq!(p, PathBuf::from(s));
        }
    }

    #[test]
    fn relative_becomes_absolute() {
        let p = norm(r"sub\..\x.txt").unwrap();
        assert!(p.is_absolute(), "{p:?}");
        assert!(p.ends_with("x.txt"));
        assert!(!p.to_string_lossy().contains(".."));
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(p, cwd.join("x.txt"));
    }

    #[test]
    fn short_path_has_no_prefix() {
        let p = norm(r"C:\a\b\..\c.txt").unwrap();
        assert_eq!(p, PathBuf::from(r"C:\a\c.txt"));
    }

    #[test]
    fn long_path_gets_prefix() {
        let comp = "d".repeat(30);
        let mut s = String::from(r"C:");
        while s.len() < 300 {
            s.push('\\');
            s.push_str(&comp);
        }
        let p = norm(&s).unwrap();
        assert_eq!(p, PathBuf::from(format!(r"\\?\{s}")));
        // 259 文字までは付けない・260 文字からは付ける
        let mut t = String::from("C:\\");
        t.push_str(&"e".repeat(259 - 3));
        assert_eq!(t.len(), 259);
        assert_eq!(norm(&t).unwrap(), PathBuf::from(&t));
        t.push('e');
        assert_eq!(norm(&t).unwrap(), PathBuf::from(format!(r"\\?\{t}")));
        // 既に付いているパスも同じ結果（二重に付けない）
        assert_eq!(norm(&format!(r"\\?\{s}")).unwrap(), p);
    }

    #[test]
    fn unc_paths() {
        let p = norm(r"\\server\share\dir\f.txt").unwrap();
        assert_eq!(p, PathBuf::from(r"\\server\share\dir\f.txt"));
        let comp = "u".repeat(30);
        let mut s = String::from(r"\\server\share");
        while s.len() < 300 {
            s.push('\\');
            s.push_str(&comp);
        }
        let p = norm(&s).unwrap();
        assert_eq!(
            p,
            PathBuf::from(format!(r"\\?\UNC\{}", s.trim_start_matches('\\')))
        );
        assert_eq!(norm(&format!(r"\\?\UNC\{}", &s[2..])).unwrap(), p);
    }

    #[test]
    fn same_path_ignores_case() {
        let w = Win32Paths;
        assert!(w.same_path(Path::new(r"C:\Dir\File.TXT"), Path::new(r"c:\dir\file.txt")));
        assert!(w.same_path(
            Path::new(r"C:\日本語\あ.txt"),
            Path::new(r"c:\日本語\あ.TXT")
        ));
        assert!(!w.same_path(Path::new(r"C:\a.txt"), Path::new(r"C:\b.txt")));
        assert!(!w.same_path(Path::new(r"C:\a.txt"), Path::new(r"C:\a.txt2")));
        // 長いパスの接頭辞の有無は区別しない
        assert!(w.same_path(Path::new(r"\\?\C:\a\b.txt"), Path::new(r"c:\A\B.txt")));
        assert!(w.same_path(Path::new(r"\\?\UNC\s\x\f"), Path::new(r"\\S\X\F")));
    }
}
