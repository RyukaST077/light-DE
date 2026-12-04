//! DIAG（一時）：TaskDialog（C-007 と同じ形）を 1 回 → 20 回ずつ 3 組出し、各組の 3 秒後の PWS を出す。
//! 実行：`cargo run -p ulide-platform-win32 --release --example dialog_mem`
//! 補助スレッドが表示中の `#32770` に `WM_CLOSE` を送って閉じる（＝取り消し）。

use std::sync::Arc;

use ulide_platform::ui::*;
use ulide_platform_win32::{Win32Window, init_process};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows_core::BOOL;

#[repr(C)]
#[derive(Default)]
struct Counters {
    cb: u32,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    qpp_peak: usize,
    qpp: usize,
    qnp_peak: usize,
    qnp: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private: usize,
    private_ws: usize,
    shared_commit: u64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32GetProcessMemoryInfo(h: isize, c: *mut Counters, cb: u32) -> i32;
}

fn pws() -> f64 {
    let mut c = Counters {
        cb: size_of::<Counters>() as u32,
        ..Default::default()
    };
    unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) };
    c.private_ws as f64 / 1_000_000.0
}

const TOTAL: u32 = 61;

struct H {
    started: bool,
    done: u32,
    base: f64,
}

fn task() -> DialogRequest {
    DialogRequest::Task {
        tag: 12,
        spec: TaskSpec {
            icon: TaskIcon::Warning,
            title: "ULIDE".into(),
            main: "「del00.txt」をごみ箱へ移動しますか？".into(),
            content: "場所：C:\\x\\y".into(),
            expanded: None,
            buttons: vec![(1, "ごみ箱へ移動(&D)".into()), (2, "キャンセル".into())],
            default: 2,
            on_cancel: Some(2),
        },
    }
}

impl WindowHandler for H {
    fn paint(&mut self, _win: &dyn Window, r: &mut dyn Renderer, _dirty: RectDip) {
        r.fill_rect(
            RectDip {
                x: 0.0,
                y: 0.0,
                w: 4000.0,
                h: 4000.0,
            },
            Color(0x252526),
        );
    }

    fn resized(&mut self, win: &dyn Window, _size: SizeDip) {
        if self.started {
            return;
        }
        self.started = true;
        let _waker: Arc<dyn UiWaker> = win.waker();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(60));
                unsafe {
                    let _ = EnumWindows(Some(close_dialog), LPARAM(0));
                }
            }
        });
        win.request_dialog(task());
    }

    fn dialog_done(&mut self, win: &dyn Window, _tag: u32, _r: DialogResult) {
        self.done += 1;
        if self.done == 1 {
            std::thread::sleep(std::time::Duration::from_secs(5));
            self.base = pws();
            println!("DIAG after the first dialog: PWS {:.2} MB", self.base);
        } else if (self.done - 1).is_multiple_of(20) {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let m = pws();
            println!(
                "DIAG after {} more dialogs: PWS {m:.2} MB (delta {:+.2})",
                self.done - 1,
                m - self.base
            );
        }
        if self.done == TOTAL {
            win.close();
        } else {
            win.request_dialog(task());
        }
    }

    fn notified(&mut self, _win: &dyn Window) {}

    fn key_down(&mut self, _win: &dyn Window, _e: KeyEvent) -> bool {
        false
    }

    fn key_up(&mut self, _win: &dyn Window, _e: KeyEvent) -> bool {
        false
    }

    fn mouse(&mut self, _win: &dyn Window, _e: MouseEvent) {}

    fn cursor_at(&self, _p: PointDip) -> CursorShape {
        CursorShape::Arrow
    }

    fn menu_result(&mut self, _win: &dyn Window, _r: MenuOutcome) {}

    fn close_requested(&mut self, win: &dyn Window) {
        win.close();
    }
}

unsafe extern "system" fn close_dialog(hwnd: HWND, _lp: LPARAM) -> BOOL {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == GetCurrentProcessId() && IsWindowVisible(hwnd).as_bool() {
            let mut buf = [0u16; 16];
            let n = GetClassNameW(hwnd, &mut buf) as usize;
            if String::from_utf16_lossy(&buf[..n]) == "#32770" {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
    BOOL(1)
}

fn main() {
    init_process();
    let mut win = Win32Window::create(
        Box::new(H {
            started: false,
            done: 0,
            base: 0.0,
        }),
        true,
        &ulide_platform::ui::FontConfig::default(),
    )
    .expect("window");
    win.show_and_first_paint();
    std::process::exit(win.run_message_loop());
}
