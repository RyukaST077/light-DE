//! 新しいターミナルウィンドウの起動（単位 #20、research R-02・R-03、contracts/launch.md §2）。
//!
//! 自分自身の実行ファイル（`GetModuleFileNameW` の絶対パス）だけを `lpApplicationName` に渡し、
//! `--terminal-window "<フォルダ>"` で起動する。呼び出しごとに短命のスレッドを 1 つ作り、
//! `CreateProcessW` の後に `done` を 1 回呼んで終わる（UI スレッドでは待たない）。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use ulide_platform::launch::{TERMINAL_WINDOW_ARG, WindowLauncher};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows_core::{PCWSTR, PWSTR};

use crate::error::win32_code;

const LAUNCH_STACK: usize = 64 * 1024;
/// 自分のパスを読むバッファの最初の大きさ（足りなければ倍にする）。
const PATH_BUF_INIT: usize = 512;
/// これを超えたら諦める（Windows のパスの上限は 32767 文字）。
const PATH_BUF_MAX: usize = 65_536;

type Done = Box<dyn FnOnce(Result<(), PlatformError>) + Send>;

fn spawn_failure(code: u32) -> PlatformError {
    PlatformError::new(ErrorKind::Spawn, code, None)
}

/// 新しいターミナルウィンドウを開く Win32 実装。
pub struct Win32Launcher;

impl WindowLauncher for Win32Launcher {
    fn open_terminal_window(&self, cwd: PathBuf, done: Done) {
        match self_exe() {
            Ok(exe) => launch_on_thread(exe, cwd, done),
            Err(e) => done(Err(e)),
        }
    }
}

/// 自分の実行ファイルの絶対パス（NUL なし）。
fn self_exe() -> Result<Vec<u16>, PlatformError> {
    let mut len = PATH_BUF_INIT;
    while len <= PATH_BUF_MAX {
        let mut buf = vec![0u16; len];
        // SAFETY: `buf` は呼び出しの間生きている書き込み用のバッファ。
        let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
        if n == 0 {
            return Err(spawn_failure(last_code()));
        }
        if n < len {
            buf.truncate(n);
            return Ok(buf);
        }
        len *= 2; // 切り詰められた：広げて取り直す
    }
    Err(spawn_failure(122)) // ERROR_INSUFFICIENT_BUFFER
}

fn last_code() -> u32 {
    // SAFETY: 引数なしでスレッドのエラー値を読むだけ。
    win32_code(unsafe { windows::Win32::Foundation::GetLastError().0 })
}

/// `"<exe>" --terminal-window "<dir>"`（UTF-16 のまま）。末尾の連続する `\` は閉じの `"` を
/// 打ち消すので 2 倍にする。`dir` が空なら引数ごと省く。NUL で終わる。
fn command_line(exe: &[u16], dir: &OsStr) -> Vec<u16> {
    let q = b'"' as u16;
    let bs = b'\\' as u16;
    let mut v = Vec::with_capacity(exe.len() + dir.len() + 32);
    v.push(q);
    v.extend_from_slice(exe);
    v.push(q);
    v.push(b' ' as u16);
    v.extend(TERMINAL_WINDOW_ARG.encode_utf16());
    if !dir.is_empty() {
        v.extend([b' ' as u16, q]);
        v.extend(dir.encode_wide());
        let trailing = v.iter().rev().take_while(|&&c| c == bs).count();
        v.extend(std::iter::repeat_n(bs, trailing));
        v.push(q);
    }
    v.push(0);
    v
}

/// スレッドを 1 つ作って起動する。作れなかったときも `done(Err)` を必ず 1 回呼ぶ。
fn launch_on_thread(exe: Vec<u16>, cwd: PathBuf, done: Done) {
    // `done` はスレッドの作成に失敗するとクロージャごと失われるので、取り出せる所に置く。
    let slot = Arc::new(Mutex::new(Some(done)));
    let in_thread = slot.clone();
    let spawned = thread::Builder::new()
        .name("ulide-launch".into())
        .stack_size(LAUNCH_STACK)
        .spawn(move || {
            let result = create(&exe, cwd.as_os_str());
            let done = in_thread.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(done) = done {
                done(result);
            }
        });
    if spawned.is_err() {
        let done = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(done) = done {
            done(Err(spawn_failure(0)));
        }
    }
}

fn create(exe: &[u16], dir: &OsStr) -> Result<(), PlatformError> {
    let mut app = exe.to_vec();
    app.push(0);
    let mut cmdline = command_line(exe, dir);
    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: `app`・`cmdline`（書き込み可）・`si`・`pi` は呼び出しの間生きている。ハンドルは継承せず、
    // 環境・現在のフォルダは引き継ぐ（None）。
    let created = unsafe {
        CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT,
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        )
    };
    created.map_err(|e| spawn_failure(win32_code(e.code().0 as u32)))?;
    // SAFETY: いま作られた一意のハンドル。持ち続けないので、すぐ閉じる。
    unsafe {
        drop(OwnedHandle::from_raw_handle(pi.hProcess.0));
        drop(OwnedHandle::from_raw_handle(pi.hThread.0));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::UI::Shell::CommandLineToArgvW;

    /// OS の規則（Rust の `args_os` と同じ）で分解する。
    fn split(cmd: &[u16]) -> Vec<Vec<u16>> {
        let mut argc = 0;
        // SAFETY: `cmd` は NUL 終端。戻りは argc 個の NUL 終端文字列の配列で、読んだ後に LocalFree する。
        unsafe {
            let argv = CommandLineToArgvW(PCWSTR(cmd.as_ptr()), &mut argc);
            assert!(!argv.is_null());
            let out = (0..argc as usize)
                .map(|i| {
                    let p = (*argv.add(i)).0;
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    std::slice::from_raw_parts(p, n).to_vec()
                })
                .collect();
            LocalFree(Some(HLOCAL(argv as *mut _)));
            out
        }
    }

    fn exe16() -> Vec<u16> {
        "C:\\Program Files\\ulide\\ulide.exe"
            .encode_utf16()
            .collect()
    }

    /// ST02：組み立て → OS の分解で元のフォルダに戻る。
    #[test]
    fn st02_round_trip() {
        let lone = OsString::from_wide(&[b'a' as u16, 0xD800, b'b' as u16]);
        let dirs: Vec<OsString> = vec![
            "C:\\work dir\\sub".into(),
            "C:\\作業 フォルダ\\日本語".into(),
            "C:\\a&b\\%PATH%\\^x".into(),
            "C:\\trailing\\".into(),
            "C:\\trailing\\\\".into(),
            "C:\\".into(),
            "\\\\server\\share".into(),
            "\\\\server\\share\\".into(),
            "C:\\--terminal-window".into(),
            "C:\\/c".into(),
            lone,
        ];
        for d in dirs {
            let args = split(&command_line(&exe16(), &d));
            assert_eq!(args.len(), 3, "{d:?}");
            assert_eq!(args[0], exe16());
            assert_eq!(
                args[1],
                TERMINAL_WINDOW_ARG.encode_utf16().collect::<Vec<_>>()
            );
            assert_eq!(args[2], d.encode_wide().collect::<Vec<_>>(), "{d:?}");
        }
    }

    #[test]
    fn empty_dir_omits_the_argument() {
        let args = split(&command_line(&exe16(), OsStr::new("")));
        assert_eq!(args.len(), 2);
    }

    /// LA01：自分の実行ファイルの絶対パス。
    #[test]
    fn la01_self_exe_is_absolute() {
        let exe = OsString::from_wide(&self_exe().unwrap());
        assert!(std::path::Path::new(&exe).is_absolute());
        assert_eq!(
            std::path::Path::new(&exe),
            std::env::current_exe().unwrap().as_path()
        );
    }

    fn run(exe: Vec<u16>, dir: &str) -> (Result<(), PlatformError>, thread::ThreadId) {
        let (tx, rx) = mpsc::channel();
        launch_on_thread(
            exe,
            PathBuf::from(dir),
            Box::new(move |r| tx.send((r, thread::current().id())).unwrap()),
        );
        let got = rx.recv_timeout(Duration::from_secs(10)).expect("done");
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "done は 1 回"
        );
        got
    }

    /// LA02・LA04：起動できる（試験バイナリ自身に未知の引数を渡す。ライブラリが引数エラーで終わるだけ）。
    /// done は呼び出しとは別のスレッドで 1 回。
    #[test]
    fn la02_la04_success_on_another_thread() {
        let exe = self_exe().unwrap();
        let (r, tid) = run(exe, "C:\\");
        assert_eq!(r, Ok(()));
        assert_ne!(tid, thread::current().id());
    }

    /// LA03：起動できない。種類と OS のコードが入り、フォルダは入らない。
    #[test]
    fn la03_missing_exe_reports_once() {
        let exe: Vec<u16> = "C:\\no-such-dir-ulide\\x.exe".encode_utf16().collect();
        let (r, _) = run(exe, "C:\\secret folder");
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Spawn);
        assert_eq!(e.code, 3);
        assert_eq!(e.path, None);
    }
}
