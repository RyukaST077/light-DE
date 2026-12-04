//! ターミナルの配線（contracts/ui-app-terminal.md §3 の TF）。`FakePty`・`FakeWindow` で確かめる。

use super::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ulide_platform::fake::{FakeFs, FakePaths, FakePty, FakePtyHandle, FakeRecycle, FakeWindow};
use ulide_platform::pty::EndReason;
use ulide_platform::ui::{KeyEvent, SizeDip, WindowHandler};
use ulide_ui::LIGHT;

use crate::controller::AppHandler;
use crate::workspace_flow;

const HOME: &str = r"C:\Users\me";
const WS: &str = r"C:\ws";
const VK_UP: u16 = 0x26;

struct App {
    h: AppHandler,
    w: FakeWindow,
    pty: FakePtyHandle,
    clock: Arc<AtomicU64>,
}

impl App {
    fn new() -> Self {
        Self::with(false)
    }

    /// `workspace`：ワークスペース `C:\ws` を開いた状態にする。
    fn with(workspace: bool) -> Self {
        let fs = Arc::new(FakeFs::new());
        fs.put(r"C:\ws\a.txt", "a\n");
        let (pty, handle) = FakePty::new();
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let c = clock.clone();
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::with_home_dir(HOME)),
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_pty(Arc::new(pty))
        .with_term_clock(Arc::new(move || c.load(Ordering::SeqCst)));
        let w = FakeWindow::default();
        let size = SizeDip {
            w: 1200.0,
            h: 800.0,
        };
        // 窓の大きさと配置の大きさを揃える（`paint` が窓全体を描くように）
        w.client_size.set(size);
        h.resized(&w, size);
        let mut app = Self {
            h,
            w,
            pty: handle,
            clock,
        };
        if workspace {
            workspace_flow::on_picked(&mut app.h, &app.w, PathBuf::from(WS));
            app.wait(|h| {
                h.state
                    .ws
                    .workspace
                    .as_ref()
                    .is_some_and(|w| w.pending.is_empty())
            });
        }
        app
    }

    fn wait(&mut self, mut cond: impl FnMut(&AppHandler) -> bool) {
        let start = Instant::now();
        while !cond(&self.h) {
            assert!(start.elapsed() < Duration::from_secs(4), "timed out");
            self.h.notified(&self.w);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn advance_ms(&self, ms: u64) {
        self.clock.fetch_add(ms * 1000, Ordering::SeqCst);
    }

    fn toggle(&mut self) {
        self.h.dispatch(Command::ViewToggleTerminal, &self.w);
    }

    /// 開いてシェルの起動まで済ませる（Running）。
    fn open_running(&mut self) {
        self.toggle();
        self.pty.spawn_ok(42, "cmd.exe");
        self.h.notified(&self.w);
        assert_eq!(self.state(), Some(State::Running));
    }

    fn state(&self) -> Option<State> {
        self.h.state.terminal.as_ref().map(|t| t.session.state())
    }

    fn paint(&mut self) {
        let mut r = ulide_platform::fake::RecordingRenderer::default();
        let size = self.w.client_size.get();
        self.h.paint(
            &self.w,
            &mut r,
            RectDip {
                x: 0.0,
                y: 0.0,
                w: size.w,
                h: size.h,
            },
        );
    }

    fn clear_log(&self) {
        self.w.invalidations.borrow_mut().clear();
        self.w.timer_log.borrow_mut().clear();
    }

    fn invalidations(&self) -> Vec<Option<RectDip>> {
        self.w.invalidations.borrow().clone()
    }

    fn timer_sets(&self) -> Vec<TimerId> {
        self.w
            .timer_log
            .borrow()
            .iter()
            .filter(|(_, set)| *set)
            .map(|(id, _)| *id)
            .collect()
    }

    fn body(&self) -> RectDip {
        self.h
            .state
            .shell
            .current_layout()
            .terminal
            .expect("panel visible")
    }
}

fn key(vk: u16, ctrl: bool) -> KeyEvent {
    KeyEvent {
        vk,
        ctrl,
        shift: false,
        alt: false,
        repeat: false,
        composing: false,
    }
}

#[test]
fn tf01_startup_creates_nothing() {
    let mut app = App::new();
    app.h.notified(&app.w);
    app.paint();
    assert!(app.h.state.terminal.is_none());
    assert_eq!(app.pty.starts(), 0);
    assert!(!app.timer_sets().contains(&TERMINAL_FRAME_TIMER));
}

#[test]
fn tf02_toggle_opens_in_the_workspace_with_the_grid_size() {
    let mut app = App::with(true);
    app.toggle();
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    assert_eq!(app.pty.starts(), 1);
    let spec = app.pty.last_spec().unwrap();
    assert_eq!(spec.shell, "cmd.exe");
    assert_eq!(spec.cwd, PathBuf::from(WS));
    let t = app.h.state.terminal.as_ref().unwrap();
    assert_eq!((spec.cols, spec.rows), t.view.grid_size(app.body()));
    assert_eq!(app.state(), Some(State::Starting));
}

#[test]
fn tf03_without_a_workspace_the_home_folder_is_used() {
    let mut app = App::new();
    app.toggle();
    assert_eq!(app.pty.last_spec().unwrap().cwd, PathBuf::from(HOME));
}

#[test]
fn tf04_hiding_a_running_terminal_keeps_the_shell() {
    let mut app = App::new();
    app.open_running();
    app.toggle(); // 隠す
    assert!(!app.h.state.shell.panels().term_visible);
    assert_eq!(app.pty.closes(), 0);
    assert_eq!(app.state(), Some(State::Running));
    app.toggle(); // 表示
    assert!(app.h.state.shell.panels().term_visible);
    assert_eq!(app.pty.starts(), 1);
}

#[test]
fn tf05_exited_toggle_only_switches_the_panel() {
    let mut app = App::new();
    app.open_running();
    app.pty.end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    assert_eq!(app.state(), Some(State::Exited(0)));
    app.toggle();
    app.toggle();
    assert_eq!(app.pty.starts(), 1);
    assert_eq!(app.state(), Some(State::Exited(0)));
}

#[test]
fn tf06_open_command_restarts_an_exited_shell() {
    let mut app = App::new();
    app.open_running();
    app.pty.end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    app.h.dispatch(Command::TerminalOpen, &app.w);
    assert_eq!(app.pty.starts(), 2);
    assert_eq!(app.state(), Some(State::Starting));
}

#[test]
fn tf07_pass_to_shell_keys_are_encoded() {
    let mut app = App::new();
    app.open_running();
    assert!(app.h.key_down(&app.w, key(VK_UP, false)));
    assert!(app.h.key_down(&app.w, key(u16::from(b'C'), true)));
    assert_eq!(app.pty.writes(), vec![b"\x1b[A".to_vec(), vec![0x03]]);
}

#[test]
fn tf08_char_input_sends_text_but_not_control_chars() {
    let mut app = App::new();
    app.open_running();
    app.h.char_input(&app.w, "a");
    app.h.char_input(&app.w, "\r");
    app.h.char_input(&app.w, "\x03");
    assert_eq!(app.pty.writes(), vec![b"a".to_vec()]);
}

#[test]
fn tf12_ctrl_n_goes_to_the_shell_not_the_editor() {
    let mut app = App::new();
    app.open_running();
    let tabs = app.h.state.tabs.len();
    app.h.key_down(&app.w, key(u16::from(b'N'), true));
    assert_eq!(app.pty.writes(), vec![vec![0x0E]]);
    assert_eq!(app.h.state.tabs.len(), tabs);
}

#[test]
fn tf15_output_invalidates_only_the_changed_rows() {
    let mut app = App::new();
    app.open_running();
    app.paint(); // 最初の描き直し（全体）
    app.advance_ms(100);
    app.clear_log();
    app.pty.output(b"hello");
    assert!(app.w.waker.wake_count() > 0);
    app.h.notified(&app.w);
    let inv = app.invalidations();
    assert_eq!(inv.len(), 1, "{inv:?}");
    let r = inv[0].expect("a rect, not the whole window");
    let t = app.h.state.terminal.as_ref().unwrap();
    assert_eq!(r.y, t.view.row_rect(0).y);
    assert!(r.h <= t.view.cell_size().1 + 0.01, "only row 0: {r:?}");
}

#[test]
fn tf15b_rows_left_out_of_a_partial_paint_wait_for_the_frame_timer() {
    // 一部の矩形だけの描画で残った変化行は、すぐ無効化せず 16 ms のまとめに回す（TM3）
    let mut app = App::new();
    app.open_running();
    app.paint();
    app.advance_ms(100);
    // 出力の後、知らせを処理する前に 0 行目だけの矩形で描かれた（窓の一部の露出など）
    app.pty.output(b"a\r\nb\r\nc");
    app.clear_log();
    let row0 = app.h.state.terminal.as_ref().unwrap().view.row_rect(0);
    let mut r = ulide_platform::fake::RecordingRenderer::default();
    app.h.paint(&app.w, &mut r, row0);
    assert!(app.invalidations().is_empty());
    app.h.notified(&app.w);
    assert!(app.invalidations().is_empty());
    assert_eq!(app.timer_sets(), vec![TERMINAL_FRAME_TIMER]);
    app.advance_ms(16);
    app.h.timer(&app.w, TERMINAL_FRAME_TIMER);
    let inv = app.invalidations();
    assert_eq!(inv.len(), 1, "{inv:?}");
    let r = inv[0].expect("a rect");
    let t = app.h.state.terminal.as_ref().unwrap();
    assert_eq!(r.y, t.view.row_rect(1).y, "{r:?}");
    assert!(
        (r.h - 2.0 * t.view.cell_size().1).abs() < 0.01,
        "rows 1..3: {r:?}"
    );
}

#[test]
fn tf16_output_soon_after_a_paint_waits_with_the_frame_timer() {
    let mut app = App::new();
    app.open_running();
    app.paint();
    app.advance_ms(5);
    app.clear_log();
    app.pty.output(b"x");
    app.h.notified(&app.w);
    assert!(app.invalidations().is_empty());
    assert_eq!(app.timer_sets(), vec![TERMINAL_FRAME_TIMER]);
    let ms = app
        .w
        .timers
        .borrow()
        .iter()
        .find(|(id, _)| *id == TERMINAL_FRAME_TIMER)
        .map(|(_, ms)| *ms)
        .unwrap();
    assert_eq!(ms, 11);
    app.advance_ms(11);
    app.h.timer(&app.w, TERMINAL_FRAME_TIMER);
    assert!(
        app.w
            .timer_log
            .borrow()
            .contains(&(TERMINAL_FRAME_TIMER, false)),
        "kill_timer"
    );
    assert_eq!(app.invalidations().len(), 1);
}

#[test]
fn tf17_paint_returns_to_idle_and_wakes_for_leftover_output() {
    let mut app = App::new();
    app.open_running();
    app.advance_ms(100);
    app.pty.output(b"a");
    app.h.notified(&app.w);
    let shared = app.h.state.terminal.as_ref().unwrap().session.shared();
    // 描く前に次の出力が来た（知らせは Held なので起こさない）
    let before = app.w.waker.wake_count();
    app.pty.output(b"b");
    assert_eq!(app.w.waker.wake_count(), before);
    app.paint();
    // `paint` が写しを作った後の出力は残らないが、写しの後に来た分を模して dirty を立てる
    shared.dirty.store(true, Ordering::SeqCst);
    let t = app.h.state.terminal.as_ref().unwrap();
    assert!(t.session.paint_done(), "leftover output is posted again");
    app.paint();
    assert_eq!(
        t_signal(&app),
        ulide_term::session::Signal::Idle,
        "idle after the last paint"
    );
}

fn t_signal(app: &App) -> ulide_term::session::Signal {
    app.h.state.terminal.as_ref().unwrap().session.signal()
}

#[test]
fn tf18_hidden_panel_holds_the_signal_and_show_repaints_everything() {
    let mut app = App::new();
    app.open_running();
    app.toggle(); // 隠す
    app.clear_log();
    app.pty.output(b"hidden");
    app.h.notified(&app.w);
    assert!(app.timer_sets().is_empty());
    assert!(app.invalidations().is_empty(), "{:?}", app.invalidations());
    assert_eq!(t_signal(&app), ulide_term::session::Signal::Held);
    let wakes = app.w.waker.wake_count();
    app.pty.output(b"more");
    assert_eq!(app.w.waker.wake_count(), wakes, "no wake while held");
    app.toggle(); // 表示
    assert!(app.invalidations().contains(&None), "whole window");
    assert_eq!(t_signal(&app), ulide_term::session::Signal::Idle);
}

#[test]
fn tf19_an_idle_prompt_does_nothing() {
    let mut app = App::new();
    app.open_running();
    app.paint();
    app.clear_log();
    let wakes = app.w.waker.wake_count();
    for _ in 0..60 {
        app.advance_ms(1000);
        app.h.notified(&app.w);
    }
    assert!(app.invalidations().is_empty());
    assert!(app.timer_sets().is_empty());
    assert_eq!(app.w.waker.wake_count(), wakes);
}

#[test]
fn tf21_exit_marks_the_header_and_keeps_the_focus() {
    let mut app = App::new();
    app.open_running();
    app.pty.end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    assert_eq!(app.state(), Some(State::Exited(0)));
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    let joins = app.pty.joins();
    assert_eq!(joins, 1);
    app.h.char_input(&app.w, "a");
    app.h.key_down(&app.w, key(VK_UP, false));
    assert!(app.pty.writes().is_empty(), "keys are dropped after exit");
    let t = app.h.state.terminal.as_ref().unwrap();
    let text = t.session.shared().lock().grid().selection_text();
    let _ = text; // I-301 は Session が追記する（SN09）
    let rows = t.session.shared().lock().grid().visible_rows(0);
    assert!(
        rows.iter().any(|r| r.text == messages::i301(0)),
        "I-301 on the last line"
    );
}

#[test]
fn tf31_notified_does_not_parse_output() {
    let mut app = App::new();
    app.open_running();
    let shared = app.h.state.terminal.as_ref().unwrap().session.shared();
    let feeds = shared.feeds.load(Ordering::SeqCst);
    app.pty.output(&vec![b'x'; 40_000]);
    let after_output = shared.feeds.load(Ordering::SeqCst);
    assert!(after_output > feeds, "the reader thread parses");
    app.advance_ms(100);
    app.h.notified(&app.w);
    assert_eq!(
        shared.feeds.load(Ordering::SeqCst),
        after_output,
        "UI only invalidates"
    );
}

const VK_F6: u16 = 0x75;

fn ctrl_shift(vk: u8) -> KeyEvent {
    KeyEvent {
        shift: true,
        ..key(u16::from(vk), true)
    }
}

fn mouse(kind: MouseKind, button: MouseButton, pos: PointDip) -> MouseEvent {
    MouseEvent {
        kind,
        button,
        pos,
        ctrl: false,
        shift: false,
        time_ms: 0,
    }
}

impl App {
    /// 本体の行 `row`・桁 `col` のセルの中央。
    fn cell(&self, row: u16, col: u16) -> PointDip {
        let t = self.h.state.terminal.as_ref().unwrap();
        let (cw, ch) = t.view.cell_size();
        let b = t.view.body();
        PointDip {
            x: b.x + (f32::from(col) + 0.5) * cw,
            y: b.y + (f32::from(row) + 0.5) * ch,
        }
    }

    fn dialog_tags(&self) -> Vec<u32> {
        self.w.dialogs.borrow().iter().map(|d| d.tag()).collect()
    }
}

#[test]
fn tf09_ime_commit_is_sent_as_utf8() {
    let mut app = App::new();
    app.open_running();
    app.h.ime(
        &app.w,
        ImeEvent::Composition(Composition {
            text: "あ".into(),
            ..Default::default()
        }),
    );
    let composing = KeyEvent {
        composing: true,
        ..key(VK_UP, false)
    };
    assert!(!app.h.key_down(&app.w, composing));
    assert!(
        app.pty.writes().is_empty(),
        "keys while composing go to the IME"
    );
    app.h.ime(&app.w, ImeEvent::Commit("あ".into()));
    assert_eq!(app.pty.writes(), vec!["あ".as_bytes().to_vec()]);
}

#[test]
fn tf10_focus_enables_the_ime_at_the_cursor_cell_once() {
    let mut app = App::new();
    app.open_running();
    // ほかの領域（タブなし）へ移ると無効、戻ると有効
    app.h.key_down(&app.w, key(VK_F6, false));
    assert_eq!(app.w.ime.enable_calls.borrow().last(), Some(&false));
    for _ in 0..4 {
        if app.h.state.shell.focus() == Area::Terminal {
            break;
        }
        app.h.key_down(&app.w, key(VK_F6, false));
    }
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    assert_eq!(app.w.ime.enable_calls.borrow().last(), Some(&true));
    let calls = app.w.ime.set_caret_calls.borrow().len();
    assert!(calls >= 1);
    let (caret, _) = *app.w.ime.set_caret_calls.borrow().last().unwrap();
    let t = app.h.state.terminal.as_ref().unwrap();
    assert_eq!(caret.y, t.view.row_rect(0).y);
    // 値が変わらなければ呼ばない
    app.h.notified(&app.w);
    app.h.key_down(&app.w, key(VK_UP, false));
    assert_eq!(app.w.ime.set_caret_calls.borrow().len(), calls);
}

#[test]
fn tf11_f6_moves_the_focus_without_writing() {
    let mut app = App::new();
    app.open_running();
    app.h.key_down(&app.w, key(VK_F6, false));
    assert_ne!(app.h.state.shell.focus(), Area::Terminal);
    assert!(app.pty.writes().is_empty());
}

#[test]
fn tf13_copy_needs_a_selection() {
    let mut app = App::new();
    app.open_running();
    app.pty.output(b"hello world");
    app.h.key_down(&app.w, ctrl_shift(b'C'));
    assert!(
        app.w.clipboard.set_calls.borrow().is_empty(),
        "no selection"
    );
    // ダブルクリックで単語を選ぶ
    let p = app.cell(0, 1);
    app.h
        .mouse(&app.w, mouse(MouseKind::DoubleClick, MouseButton::Left, p));
    app.h.key_down(&app.w, ctrl_shift(b'C'));
    assert_eq!(
        *app.w.clipboard.set_calls.borrow(),
        vec!["hello".to_owned()]
    );
    assert!(app.pty.writes().is_empty(), "Ctrl+Shift+C is not sent");
}

#[test]
fn tf14_paste_sends_the_prepared_text() {
    let mut app = App::new();
    app.open_running();
    *app.w.clipboard.text.borrow_mut() = Some("dir\r\nver".into());
    app.h.key_down(&app.w, ctrl_shift(b'V'));
    assert_eq!(app.pty.writes(), vec![paste::prepare("dir\r\nver", false)]);
}

#[test]
fn tv15_drag_selects_and_wheel_scrolls() {
    let mut app = App::new();
    app.open_running();
    let mut out = Vec::new();
    for i in 0..200 {
        out.extend_from_slice(format!("line{i}\r\n").as_bytes());
    }
    app.pty.output(&out);
    let (a, b) = (app.cell(0, 0), app.cell(0, 3));
    app.h
        .mouse(&app.w, mouse(MouseKind::Down, MouseButton::Left, a));
    assert!(app.w.captured.get());
    app.h
        .mouse(&app.w, mouse(MouseKind::Move, MouseButton::Left, b));
    app.h
        .mouse(&app.w, mouse(MouseKind::Up, MouseButton::Left, b));
    assert!(!app.w.captured.get());
    let shared = app.h.state.terminal.as_ref().unwrap().session.shared();
    assert!(shared.lock().grid().selection().is_some());
    let wheel = mouse(
        MouseKind::Wheel {
            delta: 120,
            horizontal: false,
        },
        MouseButton::Left,
        a,
    );
    app.h.mouse(&app.w, wheel);
    assert!(shared.lock().grid().view_offset() > 0);
}

#[test]
fn tv17_right_click_shows_copy_and_paste() {
    let mut app = App::new();
    app.open_running();
    let p = app.cell(0, 0);
    app.h
        .mouse(&app.w, mouse(MouseKind::Down, MouseButton::Right, p));
    let menus = app.w.popup_requests.borrow();
    assert_eq!(menus.len(), 1);
    assert_eq!(menus[0].0.items.len(), 2);
}

#[test]
fn tf20_spawn_failure_shows_e301_and_hides_the_panel() {
    let mut app = App::new();
    app.toggle();
    let records = app.h.state.errlog.stats().records;
    app.pty.spawn_err(PlatformError::new(
        ulide_platform::ErrorKind::NotFound,
        2,
        None,
    ));
    app.h.notified(&app.w);
    assert_eq!(app.dialog_tags(), vec![messages::TERM_ERROR_TAG]);
    assert!(!app.h.state.shell.panels().term_visible);
    assert_eq!(app.h.state.shell.focus(), Area::Editor);
    assert_eq!(app.h.state.errlog.stats().records, records + 1);
    app.h
        .dialog_done(&app.w, messages::TERM_ERROR_TAG, DialogResult::Button(1));
    // start 自体の失敗も同じ
    let mut app = App::new();
    app.pty.fail_start(Some(PlatformError::new(
        ulide_platform::ErrorKind::PermissionDenied,
        5,
        None,
    )));
    app.toggle();
    assert_eq!(app.dialog_tags(), vec![messages::TERM_ERROR_TAG]);
    assert!(!app.h.state.shell.panels().term_visible);
}

#[test]
fn tf22_closing_an_idle_shell_needs_no_confirmation() {
    let mut app = App::new();
    app.open_running();
    app.pty.set_process_count(Some(1));
    app.h.dispatch(Command::TerminalClose, &app.w);
    assert!(app.dialog_tags().is_empty());
    assert_eq!(app.pty.closes(), 1);
    assert!(!app.h.state.shell.panels().term_visible);
    assert_eq!(app.h.state.shell.focus(), Area::Editor);
}

#[test]
fn tf23_tf24_closing_a_busy_shell_asks_first() {
    let mut app = App::new();
    app.open_running();
    app.pty.set_process_count(Some(3));
    app.pty.set_children(vec!["PING.EXE".into()]);
    app.h.dispatch(Command::TerminalClose, &app.w);
    assert_eq!(app.dialog_tags(), vec![messages::TERM_CLOSE_TAG]);
    match &app.w.dialogs.borrow()[0] {
        DialogRequest::Task { spec, .. } => assert!(spec.content.contains("PING.EXE")),
        d => panic!("{d:?}"),
    }
    assert_eq!(app.pty.closes(), 0);
    // ［キャンセル］は何もしない
    app.h.dialog_done(
        &app.w,
        messages::TERM_CLOSE_TAG,
        DialogResult::Button(messages::BTN_CANCEL),
    );
    assert_eq!(app.pty.closes(), 0);
    assert!(app.h.state.shell.panels().term_visible);
    // ［閉じる(C)］
    app.h.dispatch(Command::TerminalClose, &app.w);
    app.h.dialog_done(
        &app.w,
        messages::TERM_CLOSE_TAG,
        DialogResult::Button(messages::BTN_TERM_CLOSE),
    );
    assert_eq!(app.pty.closes(), 1);
    assert!(!app.h.state.shell.panels().term_visible);
}

#[test]
fn tf25_tf26_reopen_while_closing_starts_after_the_end() {
    let mut app = App::new();
    app.open_running();
    app.pty.set_process_count(Some(1));
    app.h.dispatch(Command::TerminalClose, &app.w);
    assert!(matches!(app.state(), Some(State::Closing { .. })));
    app.h.dispatch(Command::TerminalOpen, &app.w);
    assert_eq!(app.pty.starts(), 1, "waits for the end");
    app.pty.end(EndReason::Closed, None);
    app.h.notified(&app.w);
    assert_eq!(app.pty.joins(), 1);
    assert_eq!(app.pty.starts(), 2);
    assert_eq!(app.state(), Some(State::Starting));
}

#[test]
fn tf26_closed_drops_the_session() {
    let mut app = App::new();
    app.open_running();
    app.pty.set_process_count(Some(1));
    app.h.dispatch(Command::TerminalClose, &app.w);
    app.pty.end(EndReason::Closed, None);
    app.h.notified(&app.w);
    assert_eq!(app.pty.joins(), 1);
    assert_eq!(app.state(), Some(State::NotStarted));
}

#[test]
fn tf27_force_kill_logs_a_warning() {
    let mut app = App::new();
    app.open_running();
    app.pty.set_process_count(Some(1));
    app.h.dispatch(Command::TerminalClose, &app.w);
    let records = app.h.state.errlog.stats().records;
    app.pty.end(EndReason::ForceKilled, None);
    app.h.notified(&app.w);
    assert_eq!(app.h.state.errlog.stats().records, records + 1);
}

#[test]
fn tf28_closing_the_window_closes_the_shell() {
    let mut app = App::new();
    app.open_running();
    app.pty.set_process_count(Some(1)); // 実行中のコマンドが無ければ確認なしで閉じる
    app.h.close_requested(&app.w);
    assert_eq!(app.pty.closes(), 1);
}

#[test]
fn tf30_a_new_grid_size_resizes_once() {
    let mut app = App::new();
    app.open_running();
    let before = app.pty.resizes().len();
    app.h.resized(&app.w, SizeDip { w: 900.0, h: 700.0 });
    let after = app.pty.resizes();
    assert_eq!(after.len(), before + 1);
    let t = app.h.state.terminal.as_ref().unwrap();
    assert_eq!(*after.last().unwrap(), t.view.size());
    // 同じ大きさなら呼ばない
    app.h.resized(&app.w, SizeDip { w: 900.0, h: 700.0 });
    assert_eq!(app.pty.resizes().len(), before + 1);
}

#[test]
fn tf32_probe_has_hashes_but_no_text() {
    let mut app = App::new();
    app.open_running();
    app.pty.output(b"secret-text");
    let p = app.h.probe_terminal().expect("probe");
    assert_eq!(p.state, "running");
    assert_eq!(p.shell_pid, 42);
    assert_ne!(p.row_hash[0], fnv1a(""));
    assert!(!format!("{p:?}").contains("secret"));
}

#[test]
fn tv19_dpi_change_remeasures_and_resizes_only_on_a_new_grid() {
    let mut app = App::new();
    app.open_running();
    let before = app.pty.resizes().len();
    // セルの大きさが同じ（FakeShaper）なら resize しない
    app.w.dpi.set(144);
    app.h.dpi_changed(&app.w, 144);
    assert_eq!(app.pty.resizes().len(), before);
    // 測り直しの後に本体が変われば 1 回
    app.h.resized(&app.w, SizeDip { w: 700.0, h: 600.0 });
    assert_eq!(app.pty.resizes().len(), before + 1);
}

#[test]
fn sf09_terminal_font_change_resizes_the_pty_only_while_the_panel_is_shown() {
    use ulide_platform::ui::SettingsForm;
    let form = |h: &AppHandler, size: &str| {
        let mut f: SettingsForm = crate::settings_flow::current_form(h);
        f.terminal_size = size.to_string();
        f
    };
    let mut app = App::new();
    app.open_running();
    let before = app.pty.resizes().len();
    let f = form(&app.h, "22");
    app.h.settings_apply(&app.w, f);
    let after = app.pty.resizes();
    assert_eq!(
        after.len(),
        before + 1,
        "shown: resize once with the new grid"
    );
    let t = app.h.state.terminal.as_ref().unwrap();
    assert_eq!(*after.last().unwrap(), t.view.size());
    // 隠している間は resize しない。表示したとき合わせる（A-012）
    app.toggle();
    let hidden_before = app.pty.resizes().len();
    let f = form(&app.h, "8");
    app.h.settings_apply(&app.w, f);
    assert_eq!(app.pty.resizes().len(), hidden_before, "hidden: no resize");
    app.toggle();
    assert_eq!(
        app.pty.resizes().len(),
        hidden_before + 1,
        "shown again: resize"
    );
    let t = app.h.state.terminal.as_ref().unwrap();
    assert_eq!(*app.pty.resizes().last().unwrap(), t.view.size());
}

#[test]
fn sf14_shell_setting_applies_to_the_next_open_only() {
    let mut app = App::new();
    app.open_running();
    let old = app.h.state.settings.clone();
    let mut new = old.clone();
    new.shell = r"C:\Windows\System32\powershell.exe".to_owned();
    crate::settings_flow::apply_changes(&mut app.h, &app.w, &old, new);
    // 実行中のシェルは変わらない
    assert_eq!(app.pty.starts(), 1);
    assert_eq!(app.pty.last_spec().unwrap().shell, "cmd.exe");
    assert_eq!(app.state(), Some(State::Running));
    // 終了後に開き直すと新しい値
    app.pty.end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    app.h.dispatch(Command::TerminalOpen, &app.w);
    assert_eq!(app.pty.starts(), 2);
    assert_eq!(
        app.pty.last_spec().unwrap().shell,
        r"C:\Windows\System32\powershell.exe"
    );
    app.pty.spawn_ok(43, "powershell.exe");
    app.h.notified(&app.w);
    assert_eq!(app.state(), Some(State::Running));
}
