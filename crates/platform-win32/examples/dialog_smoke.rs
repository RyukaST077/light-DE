//! ダイアログ・待ち行列・`UiWaker` の自動確認（M-025、IF-007、contracts/platform-fs-dialogs.md §2）。
//! 実行：`cargo run -p ulide-platform-win32 --example dialog_smoke`
//!
//! TaskDialog → 開く → 保存 → TaskDialog の順に要求し、補助スレッドが表示中の `#32770` を操作する：
//! 入力欄（`Edit`）があれば（ファイル選択）パスを入れて OK、無ければ（TaskDialog）`WM_CLOSE`（＝取り消し）。結果は標準出力へ。ダイアログの表示中も `notified`（`waker().wake()`）が届くことを数える。

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ulide_platform::ui::*;
use ulide_platform_win32::{Win32Window, init_process};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, EnumChildWindows, EnumWindows, GetClassNameW, GetDlgCtrlID, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, SendMessageW, WM_CLOSE, WM_SETTEXT,
};
use windows_core::BOOL;

static NOTIFIED: AtomicU32 = AtomicU32::new(0);

struct H {
    started: bool,
    done: u32,
}

fn task(tag: u32) -> DialogRequest {
    DialogRequest::Task {
        tag,
        spec: TaskSpec {
            icon: TaskIcon::Warning,
            title: "ULIDE".into(),
            main: "上書きしますか".into(),
            content: "同名のファイルがあります。".into(),
            expanded: Some("詳細の領域".into()),
            buttons: vec![(101, "上書きする(&O)".into()), (102, "キャンセル".into())],
            default: 102,
            on_cancel: Some(102),
        },
    }
}

fn pick(tag: u32, kind: PickKind) -> DialogRequest {
    DialogRequest::Pick {
        tag,
        spec: PickSpec {
            kind,
            title: "ファイルを開く".into(),
            initial_folder: Some(r"\\?\C:\Windows".into()),
            file_name: Some("a.txt".into()),
            types: vec![
                ("テキスト (*.txt)".into(), "*.txt;*.md".into()),
                ("すべて (*.*)".into(), "*.*".into()),
            ],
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
        let waker: Arc<dyn UiWaker> = win.waker();
        std::thread::spawn(move || {
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                waker.wake();
                let mut closed = 0u32;
                unsafe {
                    let _ =
                        EnumWindows(Some(close_dialog), LPARAM(&mut closed as *mut u32 as isize));
                }
                if closed > 0 {
                    println!("closed {closed} dialog window(s)");
                }
            }
        });
        win.request_dialog(task(1));
        win.request_dialog(pick(2, PickKind::OpenFile));
        win.request_dialog(pick(3, PickKind::SaveFile));
        win.request_dialog(task(4));
    }

    fn dialog_done(&mut self, win: &dyn Window, tag: u32, r: DialogResult) {
        println!("dialog_done tag={tag} result={r:?}");
        self.done += 1;
        if self.done == 4 {
            println!(
                "notified during dialogs: {}",
                NOTIFIED.load(Ordering::Relaxed)
            );
            win.close();
        }
    }

    fn notified(&mut self, _win: &dyn Window) {
        NOTIFIED.fetch_add(1, Ordering::Relaxed);
    }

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

/// ファイル選択のファイル名欄（最初の `Edit`）と OK ボタン（`Button`、ID 1）を探す。`lp` は `[isize; 2]`。
unsafe extern "system" fn find_controls(hwnd: HWND, lp: LPARAM) -> BOOL {
    let out = lp.0 as *mut isize;
    let mut buf = [0u16; 16];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    unsafe {
        if class == "Edit" && *out == 0 {
            *out = hwnd.0 as isize;
        }
        if class == "Button" && GetDlgCtrlID(hwnd) == 1 {
            *out.add(1) = hwnd.0 as isize;
        }
    }
    BOOL(1)
}

unsafe extern "system" fn close_dialog(hwnd: HWND, lp: LPARAM) -> BOOL {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == GetCurrentProcessId() && IsWindowVisible(hwnd).as_bool() {
            let mut buf = [0u16; 16];
            let n = GetClassNameW(hwnd, &mut buf) as usize;
            if String::from_utf16_lossy(&buf[..n]) == "#32770" {
                let mut found = [0isize; 2];
                let _ = EnumChildWindows(
                    Some(hwnd),
                    Some(find_controls),
                    LPARAM(found.as_mut_ptr() as isize),
                );
                if found[0] != 0 && found[1] != 0 {
                    // ファイル選択：日本語を含むパスを入れて OK ボタンを押す
                    let path = std::env::temp_dir().join("ulide_日本語.txt");
                    let w: Vec<u16> = path
                        .to_string_lossy()
                        .encode_utf16()
                        .chain(Some(0))
                        .collect();
                    SendMessageW(
                        HWND(found[0] as *mut _),
                        WM_SETTEXT,
                        Some(WPARAM(0)),
                        Some(LPARAM(w.as_ptr() as isize)),
                    );
                    SendMessageW(HWND(found[1] as *mut _), BM_CLICK, None, None);
                } else if found[0] == 0 {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                *(lp.0 as *mut u32) += 1;
            }
        }
    }
    BOOL(1)
}

fn main() {
    init_process();
    // 開くダイアログ（FOS_FILEMUSTEXIST）が受け付けるよう、先にファイルを作っておく
    let _ = std::fs::write(std::env::temp_dir().join("ulide_日本語.txt"), b"x");
    let mut win = Win32Window::create(
        Box::new(H {
            started: false,
            done: 0,
        }),
        true,
        &ulide_platform::ui::FontConfig::default(),
    )
    .expect("window");
    win.show_and_first_paint();
    std::process::exit(win.run_message_loop());
}
