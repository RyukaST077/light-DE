//! 目視確認用の最小ハンドラー：枠・文字・線を描く。Esc／×で閉じる。F1 で（仮の）ポップアップ。
//! 実行：`cargo run -p ulide-platform-win32 --example smoke`（`ULIDE_SMOKE_DARK=1` でダーク）

use ulide_platform::ui::*;
use ulide_platform_win32::{Win32Display, Win32Window, init_process};

fn item(id: u32, label: &str, access: char, shortcut: Option<&str>, enabled: bool) -> PopupEntry {
    PopupEntry::Item {
        id,
        label: label.into(),
        access: Some(access),
        shortcut: shortcut.map(Into::into),
        enabled,
    }
}

struct Smoke {
    size: SizeDip,
    log: Vec<String>,
    /// char_input で受けた文字（単位 #2 の確認用）
    typed: String,
    /// ホイールの縦の移動量（DIP）
    scroll: f32,
}

impl WindowHandler for Smoke {
    fn paint(&mut self, win: &dyn Window, r: &mut dyn Renderer, dirty: RectDip) {
        let rect = |x, y, w, h| RectDip { x, y, w, h };
        r.fill_rect(rect(0.0, 0.0, self.size.w, self.size.h), Color(0x252526));
        r.fill_rect(rect(0.0, 0.0, self.size.w, 28.0), Color(0x333333));
        r.fill_rect(rect(0.0, 28.0, 200.0, self.size.h - 28.0), Color(0x1E1E1E));
        r.fill_rect(rect(200.0, 28.0, 1.0, self.size.h - 28.0), Color(0x007ACC));
        r.draw_text(
            "ファイル(F)  編集(E)  表示(V)",
            FontRole::Ui,
            PointDip { x: 8.0, y: 6.0 },
            Color(0xCCCCCC),
        );
        let t = format!(
            "light-DE smoke  {}x{} dirty y={:.0} h={:.0}",
            self.size.w, self.size.h, dirty.y, dirty.h
        );
        let m = r.measure_text(&t, FontRole::Ui);
        r.draw_text(
            &t,
            FontRole::Ui,
            PointDip { x: 220.0, y: 40.0 },
            Color(0xFFFFFF),
        );
        r.stroke_rect(
            rect(218.0, 38.0, m.w + 4.0, m.h + 4.0),
            Color(0x007ACC),
            1.0,
        );
        r.draw_line(
            PointDip {
                x: 220.0,
                y: 40.0 + m.h + 8.0,
            },
            PointDip {
                x: 220.0 + m.w,
                y: 40.0 + m.h + 8.0,
            },
            Color(0xFF8800),
            2.0,
        );
        // 帯をまたぐ位置（128 px の境界）に文字を置く
        for i in 0..12 {
            let y = 100.0 + i as f32 * 40.0;
            r.draw_text(
                &format!("band row {i} 絵文字😀"),
                FontRole::Ui,
                PointDip { x: 220.0, y },
                Color(0x9CDCFE),
            );
        }
        // 単位 #2：エディタのフォントで整形（draw_shaped）。タブ・全角・絵文字・入力した文字
        let sh = win.shaper();
        let fm = sh.font_metrics(FontRole::Editor);
        let samples = [
            "fn main() {",
            "	let x = 1;	// tab",
            "全角あいう😀 emoji",
            &self.typed,
        ];
        for (i, t) in samples.iter().enumerate() {
            let line = sh.shape_line(
                LayoutKey {
                    owner: 1,
                    line: i as u64,
                    revision: 1,
                },
                t,
                FontRole::Editor,
            );
            let origin = PointDip {
                x: 560.0,
                y: 100.0 + self.scroll + i as f32 * fm.line_h,
            };
            r.fill_rect(
                RectDip {
                    x: origin.x,
                    y: origin.y,
                    w: line.width.max(1.0),
                    h: fm.line_h,
                },
                Color(0x264F78),
            );
            r.draw_shaped(&line, origin, Color(0xD4D4D4), &[]);
        }
        for l in self.log.iter().rev().take(6).enumerate() {
            r.draw_text(
                l.1,
                FontRole::Ui,
                PointDip {
                    x: 8.0,
                    y: 40.0 + l.0 as f32 * 18.0,
                },
                Color(0xAAAAAA),
            );
        }
    }
    fn resized(&mut self, win: &dyn Window, size: SizeDip) {
        self.size = size;
        eprintln!("resized {size:?} dpi {}", win.dpi());
        if self.log.is_empty() && std::env::var_os("ULIDE_SMOKE_AUTO").is_some() {
            win.set_timer(7, 700); // 自動確認：0.7 秒後に値を表示して閉じる
        }
        win.invalidate(None);
    }
    fn char_input(&mut self, win: &dyn Window, text: &str) {
        eprintln!("char_input {text:?}");
        self.typed.push_str(text);
        win.invalidate(None);
    }
    fn dpi_changed(&mut self, win: &dyn Window, dpi: u32) {
        eprintln!(
            "dpi_changed {dpi} metrics {:?}",
            win.shaper().font_metrics(FontRole::Editor)
        );
    }
    fn timer(&mut self, win: &dyn Window, id: TimerId) {
        eprintln!("timer {id}");
        if id == 7 {
            win.kill_timer(7);
            let fm = win.shaper().font_metrics(FontRole::Editor);
            eprintln!(
                "metrics {fm:?} dblclick {}ms {:?} wheel_lines {} dpi {}",
                win.double_click_ms(),
                win.double_click_size(),
                win.wheel_scroll_lines(),
                win.dpi()
            );
            win.close();
        }
    }
    fn probe(&self, line: usize) -> Option<EditorProbe> {
        Some(EditorProbe {
            hash: 0x1234,
            len: self.typed.len(),
            lines: 1,
            line,
            col: 1,
            sel: (0, 0),
            top: 1,
            dpi: 0,
            line_len: 0,
            line_hash: 0,
            text_left: 560.0,
            text_top: 100.0,
            line_h: 17.0,
            ime: Default::default(),
            syntax: Default::default(),
        })
    }
    fn capture_lost(&mut self, _win: &dyn Window) {
        eprintln!("capture_lost");
    }
    fn key_down(&mut self, win: &dyn Window, e: KeyEvent) -> bool {
        eprintln!("key_down {e:?}");
        self.log
            .push(format!("key {:#x} ctrl={} alt={}", e.vk, e.ctrl, e.alt));
        win.invalidate(None);
        match e.vk {
            0x1B => win.close(),
            0x70 => win.popup_menu(
                PopupMenu {
                    items: vec![
                        item(0, "新規作成(N)", 'N', Some("Ctrl+N"), true),
                        item(1, "ファイルを開く(O)…", 'O', Some("Ctrl+O"), true),
                        PopupEntry::Separator,
                        item(2, "保存(S)", 'S', Some("Ctrl+S"), false),
                        item(3, "名前を付けて保存(A)…", 'A', Some("Ctrl+Shift+S"), true),
                        PopupEntry::Separator,
                        item(4, "終了(X)", 'X', Some("Alt+F4"), true),
                    ],
                    anchor: PointDip { x: 8.0, y: 28.0 },
                },
                if std::env::var_os("ULIDE_SMOKE_LIGHT").is_some() {
                    MenuStyle {
                        bg: Color(0xF3F3F3),
                        fg: Color(0x1F1F1F),
                        hover: Color(0xE5E5E5),
                        disabled: Color(0x8A8A8A),
                    }
                } else {
                    MenuStyle {
                        bg: Color(0x252526),
                        fg: Color(0xCCCCCC),
                        hover: Color(0x2A2D2E),
                        disabled: Color(0x858585),
                    }
                },
            ),
            0x73 if e.alt => return false, // Alt+F4 は既定の処理へ
            _ => {}
        }
        true
    }
    fn key_up(&mut self, _win: &dyn Window, _e: KeyEvent) -> bool {
        false
    }
    fn mouse(&mut self, win: &dyn Window, e: MouseEvent) {
        if let MouseKind::Wheel { delta, horizontal } = e.kind {
            eprintln!("wheel {delta} horizontal={horizontal} at {:?}", e.pos);
            if !horizontal {
                self.scroll += delta as f32 / 120.0 * 20.0;
                win.invalidate(None);
            }
            return;
        }
        if e.kind != MouseKind::Move {
            eprintln!("mouse {e:?}");
            win.set_title(&format!("smoke {:?} {:?}", e.kind, e.pos));
        }
    }
    fn cursor_at(&self, p: PointDip) -> CursorShape {
        if p.x >= 560.0 && p.y >= 100.0 && p.y < 200.0 {
            CursorShape::IBeam
        } else if (p.x - 200.0).abs() < 3.0 {
            CursorShape::SizeWE
        } else {
            CursorShape::Arrow
        }
    }
    fn menu_result(&mut self, _win: &dyn Window, r: MenuOutcome) {
        eprintln!("menu_result {r:?}");
    }
    fn close_requested(&mut self, win: &dyn Window) {
        eprintln!("close_requested");
        win.close();
    }
}

/// 自動確認（`ULIDE_SMOKE_AUTO` と `ULIDE_PERF_READY` の両方）：別スレッドから EditorProbe を要求し、
/// `WM_COPYDATA` で返る JSON を表示する。
fn probe_client() {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows_core::w;

    unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_COPYDATA {
            let c = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            let b = unsafe { std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize) };
            eprintln!(
                "probe reply from {:#x} id {:#x}: {}",
                wp.0,
                c.dwData,
                String::from_utf8_lossy(b)
            );
            return LRESULT(1);
        }
        unsafe { DefWindowProcW(h, m, wp, lp) }
    }
    std::thread::spawn(|| unsafe {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let Ok(main) = FindWindowW(w!("ULIDE.Main"), None) else {
            eprintln!("probe client: no ULIDE.Main window");
            return;
        };
        eprintln!(
            "RenderBackend prop = {:?}",
            GetPropW(main, w!("ULIDE.RenderBackend"))
        );
        eprintln!(
            "EditorProbe prop = {:?}",
            GetPropW(main, w!("ULIDE.EditorProbe"))
        );
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            lpszClassName: w!("ULIDE.SmokeProbe"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let rx = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("ULIDE.SmokeProbe"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .expect("rx");
        let mut res = 0usize;
        let r = SendMessageTimeoutW(
            main,
            WM_APP + 0x50,
            WPARAM(rx.0 as usize),
            LPARAM(5),
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut res),
        );
        eprintln!("probe request -> {} result {res}", r.0);
    });
}

fn main() {
    init_process();
    if std::env::var_os("ULIDE_SMOKE_AUTO").is_some()
        && std::env::var_os("ULIDE_PERF_READY").is_some()
    {
        probe_client();
    }
    let dark = std::env::var_os("ULIDE_SMOKE_DARK").is_some()
        || Win32Display.apps_use_light_theme() == Some(false);
    let mut w = Win32Window::create(
        Box::new(Smoke {
            size: SizeDip { w: 0.0, h: 0.0 },
            log: vec![],
            typed: String::new(),
            scroll: 0.0,
        }),
        dark,
        &ulide_platform::ui::FontConfig::default(),
    )
    .expect("create");
    w.show_and_first_paint();
    let code = w.run_message_loop();
    eprintln!("exit {code}");
    std::process::exit(code);
}
