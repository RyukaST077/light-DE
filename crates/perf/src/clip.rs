//! perf のクリップボード操作（単位 #5、contracts/perf-cli.md §1）。「他のアプリ」の役
//!
//! クリップボードの内容は絶対に表示・ログへ出さない（原則 V）。E2E の終了時は `ClipRestore` で元に戻す。

use std::ptr;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{PCWSTR, w};

const OPEN_RETRIES: u32 = 50;
const OPEN_RETRY_MS: u64 = 10;

/// 最初の NUL までの部分（`GlobalSize` ぶんの UTF-16 を渡す。NUL が無ければ全部）
fn trim_at_nul(units: &[u16]) -> &[u16] {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    &units[..end]
}

/// `OpenClipboard` を一時的な失敗に備えて最大 50 回（10 ms 間隔）試す
fn open_retry(owner: Option<HWND>) -> bool {
    for i in 0..OPEN_RETRIES {
        if unsafe { OpenClipboard(owner) }.is_ok() {
            return true;
        }
        if i + 1 < OPEN_RETRIES {
            thread::sleep(Duration::from_millis(OPEN_RETRY_MS));
        }
    }
    false
}

/// 所有者になるメッセージ専用ウィンドウ（`STATIC` クラス。呼び出しごとに作って壊す）
struct Owner(Option<HWND>);

impl Owner {
    fn new() -> Owner {
        unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null()).ok();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("ulide-perf clip"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                hinst.map(Into::into),
                None,
            )
            .ok();
            Owner(hwnd)
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(h) = self.0 {
            let _ = unsafe { DestroyWindow(h) };
        }
    }
}

/// UTF-16（末尾の 0 は呼び出し側で付ける）を `CF_UNICODETEXT` として置く
fn set_units_with_nul(units: &[u16]) -> bool {
    let owner = Owner::new();
    if !open_retry(owner.0) {
        return false;
    }
    let ok = unsafe { place(units) };
    let _ = unsafe { CloseClipboard() };
    ok
}

/// クリップボードを開いた状態で呼ぶ
unsafe fn place(units: &[u16]) -> bool {
    unsafe {
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) else {
            return false;
        };
        let p = GlobalLock(hmem) as *mut u16;
        if p.is_null() {
            let _ = GlobalFree(Some(hmem));
            return false;
        }
        ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
        let _ = GlobalUnlock(hmem);
        if EmptyClipboard().is_err() {
            let _ = GlobalFree(Some(hmem));
            return false;
        }
        if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0))).is_err() {
            // 失敗したときだけ所有権が戻らないので自分で解放する
            let _ = GlobalFree(Some(hmem));
            return false;
        }
        true
    }
}

/// `CF_UNICODETEXT` を置く（改行はそのまま）
pub fn clip_set_text(s: &str) -> bool {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    set_units_with_nul(&v)
}

/// UTF-16 の列をそのまま（末尾に 0 を 1 つ足して）置く。不正なサロゲート・途中の NUL の試験用
pub fn clip_set_raw(units: &[u16]) -> bool {
    let mut v = units.to_vec();
    v.push(0);
    set_units_with_nul(&v)
}

/// `CF_UNICODETEXT` を読む（最初の NUL まで。無ければ None）
pub fn clip_get_text() -> Option<String> {
    if !open_retry(None) {
        return None;
    }
    let out = unsafe {
        match GetClipboardData(CF_UNICODETEXT.0 as u32) {
            Ok(h) => {
                let hmem = HGLOBAL(h.0);
                let size = GlobalSize(hmem);
                let p = GlobalLock(hmem) as *const u16;
                let r = if p.is_null() {
                    None
                } else {
                    let units = std::slice::from_raw_parts(p, size / 2);
                    Some(String::from_utf16_lossy(trim_at_nul(units)))
                };
                let _ = GlobalUnlock(hmem);
                r
            }
            Err(_) => None,
        }
    };
    let _ = unsafe { CloseClipboard() };
    out
}

/// `EmptyClipboard`（テキストなしの状態）
pub fn clip_empty() -> bool {
    let owner = Owner::new();
    if !open_retry(owner.0) {
        return false;
    }
    let ok = unsafe { EmptyClipboard() }.is_ok();
    let _ = unsafe { CloseClipboard() };
    ok
}

/// `GetClipboardSequenceNumber`（「変わっていない」の判定）
pub fn clip_seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// `OpenClipboard` したまま `ms` 保持する別スレッド。開いた後に返る（開けなかったときも返る）
pub fn clip_hold(ms: u32) -> JoinHandle<()> {
    let (tx, rx) = mpsc::channel::<()>();
    let h = thread::spawn(move || {
        let opened = open_retry(None);
        let _ = tx.send(());
        if opened {
            thread::sleep(Duration::from_millis(ms as u64));
            let _ = unsafe { CloseClipboard() };
        }
    });
    let _ = rx.recv();
    h
}

/// 開始時のテキストを保存し、`Drop` で戻す（失敗時も）。テキストが無かったなら空にする
pub struct ClipRestore {
    saved: Option<String>,
}

impl ClipRestore {
    pub fn save() -> ClipRestore {
        ClipRestore {
            saved: clip_get_text(),
        }
    }
}

impl Drop for ClipRestore {
    fn drop(&mut self) {
        match &self.saved {
            Some(s) => {
                clip_set_text(s);
            }
            None => {
                clip_empty();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_at_nul_cases() {
        assert_eq!(trim_at_nul(&[]), &[] as &[u16]);
        assert_eq!(trim_at_nul(&[0x61, 0x62]), &[0x61, 0x62]);
        assert_eq!(trim_at_nul(&[0x61, 0, 0x62]), &[0x61]);
        assert_eq!(trim_at_nul(&[0, 0x61]), &[] as &[u16]);
        assert_eq!(
            trim_at_nul(&[0x61, 0xD800, 0x62, 0, 0x63]),
            &[0x61, 0xD800, 0x62]
        );
    }

    #[test]
    fn lossy_replaces_lone_surrogate() {
        let u = trim_at_nul(&[0x61, 0xD800, 0x62, 0, 0x63]);
        assert_eq!(String::from_utf16_lossy(u), "a\u{FFFD}b");
    }

    /// 実クリップボードに触る（ユーザの環境を変えるので通常は走らせない）
    #[test]
    #[ignore]
    fn roundtrip_real_clipboard() {
        let _g = ClipRestore::save();
        assert!(clip_set_text("日本語 abc 😀\r\nline2"));
        assert_eq!(clip_get_text().as_deref(), Some("日本語 abc 😀\r\nline2"));
        assert!(clip_set_raw(&[0x61, 0xD800, 0x62, 0, 0x63]));
        assert_eq!(clip_get_text().as_deref(), Some("a\u{FFFD}b"));
        let s = clip_seq();
        assert!(clip_empty());
        assert_ne!(s, clip_seq());
        assert_eq!(clip_get_text(), None);
    }
}
