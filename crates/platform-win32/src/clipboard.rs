//! クリップボード（M-024、research R-02、contracts/platform-ime-clipboard.md §1）。
//!
//! `CF_UNICODETEXT` の読み書きだけ。UI スレッドから同期で呼ぶ。内容は保持もログもしない（FR-026・原則 V）。

use std::ptr;

use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::Sleep;

use crate::error;

/// `OpenClipboard` を試す回数と、間の待ち（I-03：最悪 20 ms ＋呼び出し時間で 30 ms 以内）。
const OPEN_TRIES: u32 = 3;
const OPEN_WAIT_MS: u32 = 10;

/// 開いたクリップボード。`Drop` で必ず閉じる（パニックの巻き戻しでも）。
struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: このスレッドで `OpenClipboard` に成功した後にだけ作られる。
        let _ = unsafe { CloseClipboard() };
    }
}

fn internal(code: u32) -> PlatformError {
    PlatformError::new(ErrorKind::Internal, code, None)
}

/// 直前の失敗の `GetLastError()` を持つ `Internal`。
fn internal_last() -> PlatformError {
    // SAFETY: 引数なしでスレッドのエラー値を読むだけ。
    internal(unsafe { GetLastError().0 })
}

/// `OpenClipboard(owner)` を最大 3 回（間に 10 ms）。だめなら `Locked`。
fn open_with_retry(owner: HWND) -> Result<ClipboardGuard, PlatformError> {
    let mut code = 0;
    for i in 0..OPEN_TRIES {
        // SAFETY: `owner` は呼び出し元のウィンドウ（または NULL）。成功したら `ClipboardGuard` が閉じる。
        match unsafe { OpenClipboard(Some(owner)) } {
            Ok(()) => return Ok(ClipboardGuard),
            Err(e) => code = error::win32_code(e.code().0 as u32),
        }
        if i + 1 < OPEN_TRIES {
            // SAFETY: 待つだけ。
            unsafe { Sleep(OPEN_WAIT_MS) };
        }
    }
    Err(PlatformError::new(ErrorKind::Locked, code, None))
}

/// LF → CRLF（CRLF はそのまま、単独の CR もそのまま）の UTF-16。末尾に 0（M-44、data-model §1.1）。
pub(crate) fn to_crlf_utf16(s: &str) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(s.len() + 1);
    let mut prev_cr = false;
    let mut buf = [0u16; 2];
    for c in s.chars() {
        if c == '\n' && !prev_cr {
            out.push(0x0D);
        }
        prev_cr = c == '\r';
        out.extend_from_slice(c.encode_utf16(&mut buf));
    }
    out.push(0);
    out
}

/// 最初の 0 の手前まで（0 が無ければ全体）。
pub(crate) fn utf16_until_nul(v: &[u16]) -> &[u16] {
    match v.iter().position(|&u| u == 0) {
        Some(n) => &v[..n],
        None => v,
    }
}

/// `s` をクリップボードへ（`CF_UNICODETEXT`、改行は CRLF）。
pub(crate) fn set_text(owner: HWND, s: &str) -> Result<(), PlatformError> {
    // クリップボードを開く時間を短くするため、確保とコピーは開く前に済ませる。
    let wide = to_crlf_utf16(s);
    let bytes = wide.len() * 2;
    // SAFETY: 確保 → ロック → `bytes` バイトのコピー → アンロック。ロックの結果が NULL なら解放して戻る。
    let hglobal: HGLOBAL = unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|_| internal_last())?;
        let p = GlobalLock(h);
        if p.is_null() {
            let err = internal_last();
            let _ = GlobalFree(Some(h));
            return Err(err);
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), p.cast::<u16>(), wide.len());
        let _ = GlobalUnlock(h);
        h
    };

    let guard = match open_with_retry(owner) {
        Ok(g) => g,
        Err(e) => {
            // SAFETY: まだ OS に渡していない確保済みのメモリ。
            let _ = unsafe { GlobalFree(Some(hglobal)) };
            return Err(e);
        }
    };
    // SAFETY: クリップボードを開いている間だけ呼ぶ。成功したメモリの所有権は OS へ移る。
    let result = unsafe {
        EmptyClipboard()
            .map_err(|_| internal_last())
            .and_then(|()| {
                SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(hglobal.0)))
                    .map(|_| ())
                    .map_err(|_| internal_last())
            })
    };
    if result.is_err() {
        // SAFETY: `SetClipboardData` が成功しなかったので、メモリはまだこちらの持ち物。
        let _ = unsafe { GlobalFree(Some(hglobal)) };
    }
    drop(guard);
    result
}

/// クリップボードの文字列（`CF_UNICODETEXT`）。無ければ `Ok(None)`。改行は変換しない。
pub(crate) fn get_text(owner: HWND) -> Result<Option<String>, PlatformError> {
    let _guard = open_with_retry(owner)?;
    let format = u32::from(CF_UNICODETEXT.0);
    // SAFETY: 形式の有無を問い合わせるだけ。
    if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
        return Ok(None);
    }
    // SAFETY: クリップボードを開いている間だけ読む。ハンドルの所有権は OS のまま（解放しない）。
    let handle = match unsafe { GetClipboardData(format) } {
        Ok(h) => h,
        Err(_) => return Ok(None),
    };
    let hglobal = HGLOBAL(handle.0);
    // SAFETY: ロックしている間、`GlobalSize` を超えて読まない。必ずアンロックする。
    let text = unsafe {
        let p = GlobalLock(hglobal);
        if p.is_null() {
            return Ok(None);
        }
        let units = GlobalSize(hglobal) / 2;
        let slice = std::slice::from_raw_parts(p.cast::<u16>(), units);
        let s = String::from_utf16_lossy(utf16_until_nul(slice));
        let _ = GlobalUnlock(hglobal);
        s
    };
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// W01：data-model §1.1 の 6 行。
    #[test]
    fn w01_to_crlf_utf16() {
        let cases: &[(&str, &str)] = &[
            ("a\nb", "a\r\nb"),
            ("a\r\nb", "a\r\nb"),
            ("a\rb", "a\rb"),
            ("a\n\r\nb\r", "a\r\n\r\nb\r"),
            ("", ""),
        ];
        for &(input, expected) in cases {
            let mut want = u16s(expected);
            want.push(0);
            assert_eq!(to_crlf_utf16(input), want, "input {input:?}");
        }
        assert_eq!(to_crlf_utf16("😀"), vec![0xD83D, 0xDE00, 0]);
    }

    /// W02：0 なし・途中の 0・先頭の 0・空。
    #[test]
    fn w02_utf16_until_nul() {
        assert_eq!(utf16_until_nul(&[1, 2, 3]), &[1, 2, 3]);
        assert_eq!(utf16_until_nul(&[1, 0, 3]), &[1]);
        assert_eq!(utf16_until_nul(&[0, 2, 3]), &[] as &[u16]);
        assert_eq!(utf16_until_nul(&[]), &[] as &[u16]);
    }

    /// W03：対になっていないサロゲートは U+FFFD。
    #[test]
    fn w03_from_utf16_lossy() {
        assert_eq!(
            String::from_utf16_lossy(&[0x61, 0xD800, 0x62]),
            "a\u{FFFD}b"
        );
        assert_eq!(String::from_utf16_lossy(&[0xDC00]), "\u{FFFD}");
    }
}
