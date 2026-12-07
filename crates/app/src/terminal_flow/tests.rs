//! ターミナルの配線（contracts/ui-app-terminal.md §3 の TF）。`FakePty`・`FakeWindow` で確かめる。

use super::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ulide_platform::fake::{FakeFs, FakePaths, FakePty, FakePtyHandle, FakeRecycle, FakeWindow};
use ulide_platform::pty::EndReason;
use ulide_platform::ui::{KeyEvent, SizeDip, WindowHandler};
use ulide_term::session::Signal;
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
        self.h
            .state
            .terminal
            .as_ref()
            .and_then(Terminals::front)
            .map(|f| f.session.state())
    }

    fn terms(&self) -> &Terminals {
        self.h.state.terminal.as_ref().expect("terminals")
    }

    /// 並びの ID（開いた順）。
    fn ids(&self) -> Vec<u32> {
        self.terms().list.iter().map(|e| e.id.0).collect()
    }

    fn front_id(&self) -> Option<u32> {
        self.terms().list.active_id().map(|i| i.0)
    }

    fn state_of(&self, id: u32) -> Option<State> {
        self.terms()
            .list
            .get(TermId(id))
            .map(|e| e.value.session.state())
    }

    fn signal_of(&self, id: u32) -> ulide_term::session::Signal {
        self.terms()
            .list
            .get(TermId(id))
            .expect("tab")
            .value
            .session
            .signal()
    }

    fn dispatch(&mut self, cmd: Command) {
        self.h.dispatch(cmd, &self.w);
    }

    /// `TerminalNew` で加え、起動に成功させる（Running）。新しい ID を返す。
    /// ID k は、起動に成功した順の k − 1 番目の `pty.session(k - 1)` に当たる（失敗が無いとき）。
    fn add_running(&mut self) -> u32 {
        let n = self.pty.spawned();
        self.dispatch(Command::TerminalNew);
        self.pty.session(n).spawn_ok(100 + n as u32, "cmd.exe");
        self.h.notified(&self.w);
        let id = self.front_id().expect("front");
        assert_eq!(self.state_of(id), Some(State::Running));
        id
    }

    /// 起動に成功した `n` 番目のセッションを、実行中のコマンドが無い状態にする（確認なしで閉じられる）。
    fn idle(&self, n: usize) {
        self.pty.session(n).set_process_count(Some(1));
    }

    fn answer_close(&mut self, button: u32) {
        self.h.dialog_done(
            &self.w,
            messages::TERM_CLOSE_TAG,
            DialogResult::Button(button),
        );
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
fn tf06_new_terminal_after_exit_adds_a_tab_and_keeps_the_exited_one() {
    // 019（R-07）：開き直しは無くなった。終了済みのタブはそのまま、新しいタブが 1 つ加わる
    let mut app = App::new();
    app.open_running();
    app.pty.end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    app.dispatch(Command::TerminalNew);
    assert_eq!(app.pty.starts(), 2);
    assert_eq!(app.ids(), vec![1, 2]);
    assert_eq!(app.state_of(1), Some(State::Exited(0)));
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
    let shared = app
        .h
        .state
        .terminal
        .as_ref()
        .unwrap()
        .front()
        .unwrap()
        .session
        .shared();
    // 描く前に次の出力が来た（知らせは Held なので起こさない）
    let before = app.w.waker.wake_count();
    app.pty.output(b"b");
    assert_eq!(app.w.waker.wake_count(), before);
    app.paint();
    // `paint` が写しを作った後の出力は残らないが、写しの後に来た分を模して dirty を立てる
    shared.dirty.store(true, Ordering::SeqCst);
    let f = app.h.state.terminal.as_ref().unwrap().front().unwrap();
    assert!(f.session.paint_done(), "leftover output is posted again");
    app.paint();
    assert_eq!(
        t_signal(&app),
        ulide_term::session::Signal::Idle,
        "idle after the last paint"
    );
}

fn t_signal(app: &App) -> ulide_term::session::Signal {
    app.h
        .state
        .terminal
        .as_ref()
        .unwrap()
        .front()
        .unwrap()
        .session
        .signal()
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
    let f = app.h.state.terminal.as_ref().unwrap().front().unwrap();
    let rows = f.session.shared().lock().grid().visible_rows(0);
    assert!(
        rows.iter().any(|r| r.text == messages::i301(0)),
        "I-301 on the last line"
    );
}

#[test]
fn tf31_notified_does_not_parse_output() {
    let mut app = App::new();
    app.open_running();
    let shared = app
        .h
        .state
        .terminal
        .as_ref()
        .unwrap()
        .front()
        .unwrap()
        .session
        .shared();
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
    let shared = app
        .h
        .state
        .terminal
        .as_ref()
        .unwrap()
        .front()
        .unwrap()
        .session
        .shared();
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
fn tf25_closing_leaves_the_list_at_once_and_closed_drops_the_session() {
    let mut app = App::new();
    app.open_running();
    app.pty.set_process_count(Some(1));
    app.dispatch(Command::TerminalClose);
    // 並びからはすぐ外れ、終了待ちに移る（開き直しは無い：R-07）
    assert!(app.terms().list.is_empty());
    assert_eq!(app.terms().closing.len(), 1);
    assert_eq!(app.terms().closing[0].state(), State::Closing);
    assert_eq!(app.pty.starts(), 1);
    app.pty.end(EndReason::Closed, None);
    app.h.notified(&app.w);
    assert_eq!(app.pty.joins(), 1);
    assert!(app.terms().closing.is_empty());
    assert_eq!(app.pty.starts(), 1, "no reopen");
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
    // 新しいターミナルは新しい値。既存のタブのシェル名（見出し）は変わらない
    app.pty.end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    app.dispatch(Command::TerminalNew);
    assert_eq!(app.pty.starts(), 2);
    assert_eq!(
        app.pty.last_spec().unwrap().shell,
        r"C:\Windows\System32\powershell.exe"
    );
    app.pty.session(1).spawn_ok(43, "powershell.exe");
    app.h.notified(&app.w);
    assert_eq!(app.state(), Some(State::Running));
    let name = |id: u32| tab_name(&app.terms().list.get(TermId(id)).unwrap().value).to_owned();
    assert_eq!(
        (name(1).as_str(), name(2).as_str()),
        ("cmd.exe", "powershell.exe")
    );
}

// ---------------------------------------------------------------------------
// 019：複数のターミナル（contracts/ui-app.md §3 の MT）

#[test]
fn mt01_startup_creates_no_terminal_and_starts_nothing() {
    let mut app = App::new();
    app.h.notified(&app.w);
    app.paint();
    assert!(app.h.state.terminal.is_none());
    assert_eq!(app.pty.starts(), 0);
    assert_eq!(app.h.ctx().terminal_count, 0);
}

#[test]
fn mt02_new_terminal_while_running_adds_one_in_front_and_holds_the_first() {
    let mut app = App::new();
    app.open_running();
    app.h.state.shell.set_focus(Area::Editor);
    app.dispatch(Command::TerminalNew);
    assert_eq!(app.pty.starts(), 2);
    assert_eq!(app.ids(), vec![1, 2]);
    assert_eq!(app.front_id(), Some(2));
    assert_eq!(app.signal_of(1), Signal::Held);
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    assert_eq!(app.h.ctx().terminal_count, 2);
}

#[test]
fn mt03_new_terminal_with_the_panel_hidden_shows_it_and_adds_exactly_one() {
    // 開いたことが無い：1 つだけ
    let mut app = App::new();
    app.dispatch(Command::TerminalNew);
    assert!(app.h.state.shell.panels().term_visible);
    assert_eq!(app.pty.starts(), 1);
    assert_eq!(app.ids(), vec![1]);
    // 既にある：隠してから。増えるのは 1 つだけ
    let mut app = App::new();
    app.open_running();
    app.toggle();
    assert!(!app.h.state.shell.panels().term_visible);
    app.dispatch(Command::TerminalNew);
    assert!(app.h.state.shell.panels().term_visible);
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    assert_eq!(app.pty.starts(), 2);
    assert_eq!(app.ids(), vec![1, 2]);
}

#[test]
fn mt04_toggle_starts_one_only_when_the_list_is_empty() {
    // 空：1 つ起動
    let mut app = App::new();
    app.toggle();
    assert_eq!(app.pty.starts(), 1);
    // ある：開閉しても起動しない
    app.pty.spawn_ok(42, "cmd.exe");
    app.h.notified(&app.w);
    app.toggle();
    app.toggle();
    assert_eq!(app.pty.starts(), 1);
    assert_eq!(app.ids(), vec![1]);
    // 全部終了済み：起動しない
    app.pty.end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    app.toggle();
    app.toggle();
    assert_eq!(app.pty.starts(), 1);
    assert_eq!(app.state(), Some(State::Exited(0)));
    // 最後の 1 つを閉じて空になった後の開閉は 1 つ起動
    app.dispatch(Command::TerminalClose);
    assert!(app.terms().list.is_empty());
    app.toggle();
    assert_eq!(app.pty.starts(), 2);
    // ID は使い回さず、表示の番号は 1 に戻る
    assert_eq!(app.ids(), vec![2]);
    assert_eq!(app.terms().list.active().unwrap().number, 1);
}

#[test]
fn mt05_input_paste_and_chars_go_to_the_front_only() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    assert_eq!(app.front_id(), Some(2));
    app.h.key_down(&app.w, key(VK_UP, false));
    app.h.char_input(&app.w, "a");
    *app.w.clipboard.text.borrow_mut() = Some("dir".into());
    app.h.key_down(&app.w, ctrl_shift(b'V'));
    assert!(app.pty.session(0).writes().is_empty());
    assert_eq!(
        app.pty.session(1).writes(),
        vec![
            b"\x1b[A".to_vec(),
            b"a".to_vec(),
            paste::prepare("dir", false)
        ]
    );
}

#[test]
fn mt06_output_in_a_back_terminal_wakes_nothing() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.paint();
    app.advance_ms(100);
    app.clear_log();
    let wakes = app.w.waker.wake_count();
    // 1 は後ろ
    app.pty.session(0).output(b"back output");
    app.h.notified(&app.w);
    assert_eq!(app.w.waker.wake_count(), wakes);
    assert!(app.invalidations().is_empty(), "{:?}", app.invalidations());
    assert!(app.timer_sets().is_empty());
    // 前面の出力は今までどおり 1 回だけ無効化する
    app.pty.session(1).output(b"front output");
    app.h.notified(&app.w);
    assert_eq!(app.invalidations().len(), 1);
}

#[test]
fn mt07_going_back_repaints_header_and_body_with_the_output_from_while_in_the_back() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.pty.session(0).output(b"written while behind");
    app.h.notified(&app.w);
    app.paint();
    app.clear_log();
    app.dispatch(Command::TerminalActivate(1));
    assert_eq!(app.front_id(), Some(1));
    let l = *app.h.state.shell.current_layout();
    let inv = app.invalidations();
    assert!(inv.contains(&l.term_header), "header: {inv:?}");
    assert!(inv.contains(&l.terminal), "body: {inv:?}");
    assert_eq!(app.signal_of(1), Signal::Idle);
    assert_eq!(app.signal_of(2), Signal::Held);
    let rows = app
        .terms()
        .front()
        .unwrap()
        .session
        .shared()
        .lock()
        .grid()
        .visible_rows(0);
    assert!(rows[0].text.starts_with("written while behind"));
    // 同じ前面を選んでも何も起きない
    app.clear_log();
    app.dispatch(Command::TerminalActivate(1));
    assert!(app.invalidations().is_empty());
}

#[test]
fn mt08_scroll_position_and_selection_stay_with_each_terminal() {
    let mut app = App::new();
    app.open_running();
    let mut out = Vec::new();
    for i in 0..200 {
        out.extend_from_slice(format!("line{i}\r\n").as_bytes());
    }
    app.pty.output(&out);
    {
        let shared = app.terms().front().unwrap().session.shared();
        let mut m = shared.lock();
        m.grid_mut().set_view_offset(7);
        let rows = m.grid().visible_rows(7);
        let (anchor, head) = (
            GridPos {
                line_id: rows[0].id,
                col: 0,
            },
            GridPos {
                line_id: rows[0].id,
                col: 3,
            },
        );
        m.grid_mut().set_selection(Selection { anchor, head });
    }
    app.add_running();
    {
        let shared = app.terms().front().unwrap().session.shared();
        let m = shared.lock();
        assert_eq!(m.grid().view_offset(), 0);
        assert!(m.grid().selection().is_none());
    }
    app.dispatch(Command::TerminalActivate(1));
    let shared = app.terms().front().unwrap().session.shared();
    let m = shared.lock();
    assert_eq!(m.grid().view_offset(), 7);
    assert!(m.grid().selection().is_some());
}

#[test]
fn mt09_a_back_terminal_is_resized_only_when_it_comes_to_the_front() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    let (b0, b1) = (
        app.pty.session(0).resizes().len(),
        app.pty.session(1).resizes().len(),
    );
    app.h.resized(&app.w, SizeDip { w: 900.0, h: 700.0 });
    assert_eq!(app.pty.session(0).resizes().len(), b0, "back: 0 times");
    assert_eq!(app.pty.session(1).resizes().len(), b1 + 1);
    app.dispatch(Command::TerminalActivate(1));
    let r0 = app.pty.session(0).resizes();
    assert_eq!(r0.len(), b0 + 1, "front: once");
    assert_eq!(*r0.last().unwrap(), app.terms().view.size());
    // 大きさが同じなら、戻っても送らない
    app.dispatch(Command::TerminalActivate(2));
    assert_eq!(app.pty.session(1).resizes().len(), b1 + 1);
}

#[test]
fn mt17_a_back_shell_ending_changes_only_the_tab_not_the_body() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.paint();
    app.advance_ms(100);
    app.clear_log();
    app.pty.session(0).end(EndReason::Exited, Some(3));
    app.h.notified(&app.w);
    assert_eq!(app.state_of(1), Some(State::Exited(3)));
    assert_eq!(app.state_of(2), Some(State::Running));
    assert_eq!(app.front_id(), Some(2));
    let body = app.body();
    let inv = app.invalidations();
    assert!(!inv.is_empty(), "the header is redrawn");
    assert!(
        inv.iter().all(|r| r.is_some_and(|r| !r.intersects(&body))),
        "the body is not: {inv:?}"
    );
    assert!(app.timer_sets().is_empty());
    // 前面が終わったときは本文も描き直す（I-301 を追記した）
    app.clear_log();
    app.pty.session(1).end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    assert!(
        app.invalidations()
            .iter()
            .any(|r| r.is_some_and(|r| r.intersects(&body)))
    );
}

fn composition(text: &str) -> ImeEvent {
    ImeEvent::Composition(Composition {
        text: text.into(),
        ..Default::default()
    })
}

#[test]
fn mt18_a_commit_after_switching_goes_to_the_terminal_where_the_composition_started() {
    let mut app = App::new();
    app.open_running();
    app.h.ime(&app.w, composition("あ"));
    assert!(app.terms().ime.is_some());
    app.dispatch(Command::TerminalNew); // 切り替えの前に確定させる
    assert_eq!(app.w.ime.complete_calls.get(), 1);
    assert!(app.terms().ime.is_none(), "not drawn on the new terminal");
    app.pty.session(1).spawn_ok(43, "cmd.exe");
    app.h.notified(&app.w);
    app.h.ime(&app.w, ImeEvent::Commit("あ".into()));
    app.h.ime(&app.w, ImeEvent::End);
    assert_eq!(app.pty.session(0).writes(), vec!["あ".as_bytes().to_vec()]);
    assert!(app.pty.session(1).writes().is_empty());
    // 次の（変換なしの）確定は前面へ
    app.h.ime(&app.w, ImeEvent::Commit("い".into()));
    assert_eq!(app.pty.session(1).writes(), vec!["い".as_bytes().to_vec()]);
}

#[test]
fn mt18_a_commit_for_a_terminal_that_was_closed_is_dropped() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.idle(1);
    app.h.ime(&app.w, composition("い"));
    app.dispatch(Command::TerminalCloseId(2));
    assert_eq!(app.w.ime.complete_calls.get(), 1);
    assert_eq!(app.ids(), vec![1]);
    app.h.ime(&app.w, ImeEvent::Commit("い".into()));
    assert!(app.pty.session(0).writes().is_empty());
    assert!(app.pty.session(1).writes().is_empty());
    // 切り替えでも確定させる
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.h.ime(&app.w, composition("う"));
    app.dispatch(Command::TerminalActivate(1));
    assert_eq!(app.w.ime.complete_calls.get(), 1);
}

#[test]
fn mt19_a_font_change_resizes_the_front_now_and_a_back_terminal_when_it_comes_forward() {
    use ulide_platform::ui::SettingsForm;
    let mut app = App::new();
    app.open_running();
    app.add_running();
    let (b0, b1) = (
        app.pty.session(0).resizes().len(),
        app.pty.session(1).resizes().len(),
    );
    let mut f: SettingsForm = crate::settings_flow::current_form(&app.h);
    f.terminal_size = "22".to_string();
    app.h.settings_apply(&app.w, f);
    assert_eq!(app.pty.session(1).resizes().len(), b1 + 1, "front: now");
    assert_eq!(app.pty.session(0).resizes().len(), b0, "back: not yet");
    app.dispatch(Command::TerminalActivate(1));
    let r0 = app.pty.session(0).resizes();
    assert_eq!(r0.len(), b0 + 1);
    assert_eq!(*r0.last().unwrap(), app.terms().view.size());
}

#[test]
fn mt23_switching_during_a_drag_ends_the_drag_and_releases_the_capture() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    let p = app.cell(0, 0);
    app.h
        .mouse(&app.w, mouse(MouseKind::Down, MouseButton::Left, p));
    assert!(app.w.captured.get());
    assert!(is_dragging(&app.h.state));
    app.dispatch(Command::TerminalActivate(1));
    assert!(!app.w.captured.get());
    assert!(!is_dragging(&app.h.state));
    assert_eq!(app.front_id(), Some(1));
}

#[test]
fn mt10_closing_an_idle_terminal_asks_nothing_and_moves_the_front_by_the_list_rules() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.add_running();
    for n in 0..3 {
        app.idle(n);
    }
    // 後ろ（1）を閉じる：前面もフォーカスも変わらない
    app.dispatch(Command::TerminalCloseId(1));
    assert!(app.dialog_tags().is_empty());
    assert_eq!(app.pty.session(0).closes(), 1);
    assert_eq!(app.ids(), vec![2, 3]);
    assert_eq!(app.front_id(), Some(3));
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    assert!(app.h.state.shell.panels().term_visible);
    // 前面（末尾）を閉じる：左隣
    app.dispatch(Command::TerminalClose);
    assert_eq!(app.pty.session(2).closes(), 1);
    assert_eq!(app.ids(), vec![2]);
    assert_eq!(app.front_id(), Some(2));
    assert_eq!(app.signal_of(2), Signal::Idle);
    // 中間の前面を閉じる：右隣
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.add_running();
    for n in 0..3 {
        app.idle(n);
    }
    app.dispatch(Command::TerminalActivate(2));
    app.dispatch(Command::TerminalCloseId(2));
    assert_eq!(app.ids(), vec![1, 3]);
    assert_eq!(app.front_id(), Some(3));
}

#[test]
fn mt11_closing_a_busy_back_terminal_asks_and_closes_only_that_one() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.pty.session(0).set_process_count(Some(3));
    app.pty.session(0).set_children(vec!["PING.EXE".into()]);
    app.idle(1);
    app.dispatch(Command::TerminalCloseId(1));
    assert_eq!(app.dialog_tags(), vec![messages::TERM_CLOSE_TAG]);
    match &app.w.dialogs.borrow()[0] {
        DialogRequest::Task { spec, .. } => assert!(spec.content.contains("PING.EXE")),
        d => panic!("{d:?}"),
    }
    assert_eq!(app.pty.session(0).closes(), 0);
    // キャンセル：何も変わらない
    app.answer_close(messages::BTN_CANCEL);
    assert_eq!(app.ids(), vec![1, 2]);
    assert_eq!(app.pty.session(0).closes(), 0);
    assert_eq!(app.terms().close_target, None);
    // 閉じる：対象だけ
    app.dispatch(Command::TerminalCloseId(1));
    app.answer_close(messages::BTN_TERM_CLOSE);
    assert_eq!(app.pty.session(0).closes(), 1);
    assert_eq!(app.pty.session(1).closes(), 0);
    assert_eq!(app.ids(), vec![2]);
    assert_eq!(app.front_id(), Some(2));
}

#[test]
fn mt12_the_answer_closes_the_target_even_if_its_shell_ended_meanwhile() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.pty.session(0).set_process_count(Some(3));
    app.idle(1);
    app.dispatch(Command::TerminalCloseId(1));
    assert_eq!(app.dialog_tags(), vec![messages::TERM_CLOSE_TAG]);
    // 確認の間に終わった
    app.pty.session(0).end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    assert_eq!(app.state_of(1), Some(State::Exited(0)));
    app.answer_close(messages::BTN_TERM_CLOSE);
    assert_eq!(app.ids(), vec![2]);
    assert_eq!(
        app.pty.session(1).closes(),
        0,
        "the other one is not closed"
    );
}

#[test]
fn mt12_the_answer_does_nothing_when_the_target_is_gone() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.pty.session(0).set_process_count(Some(3));
    app.idle(1);
    app.dispatch(Command::TerminalCloseId(1));
    // 確認の間に終わり、別の経路で閉じられた（終了済みは確認なしで閉じる）
    app.pty.session(0).end(EndReason::Exited, Some(0));
    app.h.notified(&app.w);
    app.dispatch(Command::TerminalCloseId(1));
    assert_eq!(app.ids(), vec![2]);
    app.answer_close(messages::BTN_TERM_CLOSE);
    assert_eq!(app.ids(), vec![2], "2 is not closed instead");
    assert_eq!(app.pty.session(1).closes(), 0);
    assert_eq!(app.front_id(), Some(2));
}

#[test]
fn mt13_closing_the_last_terminal_hides_the_panel_and_releases_the_layouts() {
    let mut app = App::new();
    app.open_running();
    app.idle(0);
    assert!(
        !ulide_platform::fake::FakeShaper::forgotten_owners()
            .contains(&layout_owner::terminal_owner(0))
    );
    app.dispatch(Command::TerminalCloseId(1));
    assert!(!app.h.state.shell.panels().term_visible);
    assert_eq!(app.h.state.shell.focus(), Area::Editor);
    assert!(app.terms().list.is_empty());
    assert_eq!(app.h.ctx().terminal_count, 0);
    assert!(
        ulide_platform::fake::FakeShaper::forgotten_owners()
            .contains(&layout_owner::terminal_owner(0))
    );
    assert_eq!(app.terms().closing.len(), 1);
    app.pty.end(EndReason::Closed, None);
    app.h.notified(&app.w);
    assert!(app.terms().closing.is_empty());
}

#[test]
fn mt14_a_new_terminal_does_not_wait_for_one_that_is_closing() {
    let mut app = App::new();
    app.open_running();
    app.idle(0);
    app.dispatch(Command::TerminalClose);
    assert_eq!(app.terms().closing.len(), 1);
    app.dispatch(Command::TerminalNew);
    assert_eq!(app.pty.starts(), 2, "started at once");
    assert_eq!(app.ids(), vec![2]);
    assert_eq!(app.terms().closing.len(), 1);
    app.pty.session(1).spawn_ok(43, "cmd.exe");
    app.h.notified(&app.w);
    // 終了待ちは `Closed` で消える。新しいものは動き続ける
    app.pty.session(0).end(EndReason::Closed, None);
    app.h.notified(&app.w);
    assert!(app.terms().closing.is_empty());
    assert_eq!(app.pty.session(0).joins(), 1);
    assert_eq!(app.state(), Some(State::Running));
    assert!(app.h.state.shell.panels().term_visible);
}

#[test]
fn mt15_a_failed_second_start_removes_the_tab_and_brings_the_first_back() {
    // start 自体の失敗
    let mut app = App::new();
    app.open_running();
    app.pty.fail_start(Some(PlatformError::new(
        ulide_platform::ErrorKind::PermissionDenied,
        5,
        None,
    )));
    app.dispatch(Command::TerminalNew);
    app.pty.fail_start(None);
    assert_eq!(app.dialog_tags(), vec![messages::TERM_ERROR_TAG]);
    assert_eq!(app.ids(), vec![1]);
    assert_eq!(app.front_id(), Some(1));
    assert_eq!(app.signal_of(1), Signal::Idle);
    assert!(app.h.state.shell.panels().term_visible);
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    // 起動後の失敗（Spawned(Err)）。番号は 2 を使い回す
    let mut app = App::new();
    app.open_running();
    app.dispatch(Command::TerminalNew);
    assert_eq!(app.ids(), vec![1, 2]);
    app.pty.session(1).spawn_err(PlatformError::new(
        ulide_platform::ErrorKind::NotFound,
        2,
        None,
    ));
    app.h.notified(&app.w);
    assert_eq!(app.dialog_tags(), vec![messages::TERM_ERROR_TAG]);
    assert_eq!(app.ids(), vec![1]);
    assert_eq!(app.front_id(), Some(1));
    assert!(app.h.state.shell.panels().term_visible);
    assert!(app.terms().closing.is_empty());
    assert_eq!(app.h.state.errlog.stats().records, 1);
    // 失敗したタブがもう前面でなければ、前面は変わらない
    let mut app = App::new();
    app.open_running();
    app.dispatch(Command::TerminalNew);
    app.dispatch(Command::TerminalActivate(1));
    app.pty.session(1).spawn_err(PlatformError::new(
        ulide_platform::ErrorKind::NotFound,
        2,
        None,
    ));
    app.h.notified(&app.w);
    assert_eq!(app.ids(), vec![1]);
    assert_eq!(app.front_id(), Some(1));
}

#[test]
fn mt16_a_failed_first_start_closes_the_panel_as_before() {
    let mut app = App::new();
    app.toggle();
    app.pty.session(0).spawn_err(PlatformError::new(
        ulide_platform::ErrorKind::NotFound,
        2,
        None,
    ));
    app.h.notified(&app.w);
    assert_eq!(app.dialog_tags(), vec![messages::TERM_ERROR_TAG]);
    assert!(app.terms().list.is_empty());
    assert!(!app.h.state.shell.panels().term_visible);
    assert_eq!(app.h.state.shell.focus(), Area::Editor);
    assert_eq!(app.h.ctx().terminal_count, 0);
}

#[test]
fn closing_a_starting_terminal_leaves_nothing_behind_whether_it_later_starts_or_fails() {
    // 起動中に閉じて、後から成功
    let mut app = App::new();
    app.open_running();
    app.dispatch(Command::TerminalNew);
    app.dispatch(Command::TerminalCloseId(2));
    assert_eq!(app.ids(), vec![1]);
    assert_eq!(app.terms().closing.len(), 1);
    app.pty.session(1).spawn_ok(43, "cmd.exe");
    app.h.notified(&app.w);
    app.pty.session(1).end(EndReason::Closed, None);
    app.h.notified(&app.w);
    assert_eq!(app.ids(), vec![1]);
    assert!(app.terms().closing.is_empty());
    assert!(app.dialog_tags().is_empty());
    assert_eq!(app.front_id(), Some(1));
    // 起動中に閉じて、後から失敗：E-301 も出さず、並びにも残らない
    let mut app = App::new();
    app.open_running();
    app.dispatch(Command::TerminalNew);
    app.dispatch(Command::TerminalCloseId(2));
    app.pty.session(1).spawn_err(PlatformError::new(
        ulide_platform::ErrorKind::NotFound,
        2,
        None,
    ));
    app.h.notified(&app.w);
    assert_eq!(app.ids(), vec![1]);
    assert!(app.terms().closing.is_empty());
    assert!(app.dialog_tags().is_empty());
}

/// 編集中のタブの内容の長さ（バイト）。
fn editor_len(app: &App) -> usize {
    let t = app.h.state.tabs.active().expect("an editor tab");
    t.editor.buffer.len()
}

#[test]
fn mt18_a_commit_after_closing_the_last_terminal_never_reaches_the_editor() {
    let mut app = App::new();
    app.open_running();
    app.idle(0);
    let before = editor_len(&app);
    app.h.ime(&app.w, composition("あ"));
    app.dispatch(Command::TerminalClose);
    assert_eq!(app.h.state.shell.focus(), Area::Editor);
    app.h.ime(&app.w, ImeEvent::Commit("あ".into()));
    app.h.ime(&app.w, ImeEvent::End);
    assert_eq!(editor_len(&app), before, "dropped, not typed into the file");
    // 次の変換はエディタに入る
    app.h.ime(&app.w, composition("い"));
    app.h.ime(&app.w, ImeEvent::Commit("い".into()));
    app.h.ime(&app.w, ImeEvent::End);
    assert_eq!(editor_len(&app), before + "い".len());
}

#[test]
fn mt18_a_composition_started_in_the_editor_is_not_sent_to_a_new_terminal() {
    let mut app = App::new();
    app.open_running();
    app.h.state.shell.set_focus(Area::Editor);
    let before = editor_len(&app);
    app.h.ime(&app.w, composition("う"));
    app.dispatch(Command::TerminalNew);
    app.pty.session(1).spawn_ok(43, "cmd.exe");
    app.h.notified(&app.w);
    app.h.ime(&app.w, ImeEvent::Commit("う".into()));
    app.h.ime(&app.w, ImeEvent::End);
    assert!(app.pty.session(0).writes().is_empty());
    assert!(app.pty.session(1).writes().is_empty());
    assert_eq!(editor_len(&app), before + "う".len());
}

/// 確認の内容（C-002 の本文）。
fn dialog_content(app: &App) -> String {
    match &app.w.dialogs.borrow()[0] {
        DialogRequest::Task { spec, .. } => spec.content.clone(),
        d => panic!("{d:?}"),
    }
}

#[test]
fn mt20_only_a_busy_back_terminal_among_three_asks_c002_once() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.add_running();
    // 1・3 は待機、後ろの 2 だけ実行中
    app.idle(0);
    app.idle(2);
    app.pty.session(1).set_process_count(Some(2));
    app.pty.session(1).set_children(vec!["PING.EXE".into()]);
    app.h.close_requested(&app.w);
    assert_eq!(app.dialog_tags(), vec![messages::EXIT_RUNNING_TAG]);
    assert!(dialog_content(&app).contains("PING.EXE"));
    assert!(!dialog_content(&app).contains("ほか"));
    // 確認の間に重ねて要求しても、確認は 1 回のまま
    app.h.close_requested(&app.w);
    assert_eq!(app.dialog_tags(), vec![messages::EXIT_RUNNING_TAG]);
    // 全部待機なら確認なしで閉じる
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.idle(0);
    app.idle(1);
    app.h.close_requested(&app.w);
    assert!(app.dialog_tags().is_empty());
    assert_eq!(app.w.close_requests.get(), 1);
}

#[test]
fn mt21_c002_lists_three_names_in_list_order_and_the_rest_as_a_count() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    // 1：子 2 つ（プロセス数 3）、2：子 3 つ（プロセス数 4）→ 合計 5
    app.pty.session(0).set_process_count(Some(3));
    app.pty
        .session(0)
        .set_children(vec!["a.exe".into(), "b.exe".into()]);
    app.pty.session(1).set_process_count(Some(4));
    app.pty
        .session(1)
        .set_children(vec!["c.exe".into(), "d.exe".into(), "e.exe".into()]);
    app.h.close_requested(&app.w);
    assert_eq!(app.dialog_tags(), vec![messages::EXIT_RUNNING_TAG]);
    let c = dialog_content(&app);
    assert!(c.contains("実行中：a.exe、b.exe、c.exe、ほか 2 件"), "{c}");
    assert_eq!(running_total(&app.h.state), 5);
}

#[test]
fn mt22_confirming_the_exit_closes_every_session_exactly_once() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    let third = app.add_running();
    // 3 つ目は閉じている最中（終了待ち）にしておく：2 回目の close を送らない
    app.pty.session(2).set_process_count(Some(1));
    app.dispatch(Command::TerminalCloseId(third));
    assert_eq!(app.pty.session(2).closes(), 1);
    app.pty.session(0).set_process_count(Some(2));
    app.pty.session(0).set_children(vec!["x.exe".into()]);
    app.h.close_requested(&app.w);
    app.w.dialogs.borrow_mut().clear();
    app.h.dialog_done(
        &app.w,
        messages::EXIT_RUNNING_TAG,
        DialogResult::Button(messages::BTN_EXIT),
    );
    assert_eq!(app.w.close_requests.get(), 1);
    assert_eq!(app.pty.session(0).closes(), 1);
    assert_eq!(app.pty.session(1).closes(), 1);
    assert_eq!(app.pty.session(2).closes(), 1);
}

const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;

#[test]
fn mt25_ctrl_page_down_and_up_cycle_the_front_and_wrap_at_the_ends() {
    let mut app = App::new();
    app.open_running();
    app.add_running();
    app.add_running();
    assert_eq!(app.front_id(), Some(3));
    // 右端から次へ → 左端
    app.h.key_down(&app.w, key(VK_NEXT, true));
    assert_eq!(app.front_id(), Some(1));
    assert_eq!(app.signal_of(1), Signal::Idle);
    assert_eq!(app.signal_of(3), Signal::Held);
    app.h.key_down(&app.w, key(VK_NEXT, true));
    assert_eq!(app.front_id(), Some(2));
    // 左端から前へ → 右端
    app.h.key_down(&app.w, key(VK_PRIOR, true));
    app.h.key_down(&app.w, key(VK_PRIOR, true));
    assert_eq!(app.front_id(), Some(3));
    // 切り替えの後処理は TerminalActivate と同じ（見出しと本文を無効化する）
    app.clear_log();
    app.h.key_down(&app.w, key(VK_NEXT, true));
    let l = *app.h.state.shell.current_layout();
    let inv = app.invalidations();
    assert!(
        inv.contains(&l.term_header) && inv.contains(&l.terminal),
        "{inv:?}"
    );
    // シェルには何も送らない
    assert!(app.pty.session(0).writes().is_empty());
    assert!(app.pty.session(1).writes().is_empty());
    assert!(app.pty.session(2).writes().is_empty());
}

#[test]
fn mt25_with_a_single_terminal_ctrl_page_keys_do_nothing_at_all() {
    let mut app = App::new();
    app.dispatch(Command::FileNew);
    app.dispatch(Command::FileNew);
    let tab = app.h.state.tabs.active().map(|t| t.id);
    app.open_running();
    assert_eq!(app.h.state.shell.focus(), Area::Terminal);
    app.clear_log();
    for vk in [VK_NEXT, VK_PRIOR] {
        // IDE が受けた扱い（OS・シェルへ渡さない）
        assert!(app.h.key_down(&app.w, key(vk, true)));
    }
    assert_eq!(app.front_id(), Some(1));
    assert!(app.pty.writes().is_empty(), "シェルへ渡さない");
    assert_eq!(
        app.h.state.tabs.active().map(|t| t.id),
        tab,
        "エディタのタブも動かさない"
    );
    assert!(app.invalidations().is_empty());
}

#[test]
fn mt25_outside_the_terminal_ctrl_page_keys_still_move_the_editor_tabs() {
    let mut app = App::new();
    app.dispatch(Command::FileNew);
    app.dispatch(Command::FileNew);
    app.open_running();
    app.add_running();
    app.h.state.shell.set_focus(Area::Editor);
    let before = app.h.state.tabs.active().map(|t| t.id);
    app.h.key_down(&app.w, key(VK_PRIOR, true));
    assert_ne!(app.h.state.tabs.active().map(|t| t.id), before);
    assert_eq!(app.front_id(), Some(2), "ターミナルは動かさない");
}

#[test]
fn mt26_ctrl_shift_at_adds_a_terminal_and_ctrl_j_toggles_the_panel_even_in_the_terminal() {
    let mut app = App::new();
    app.open_running();
    let mut e = key(0xC0, true);
    e.shift = true;
    assert!(app.h.key_down(&app.w, e));
    app.pty.session(1).spawn_ok(101, "cmd.exe");
    app.h.notified(&app.w);
    assert_eq!(app.ids(), vec![1, 2]);
    assert!(app.pty.writes().is_empty(), "シェルへ渡さない");
    // Ctrl+J：隠す → 表示（既にあるので起動しない）
    assert!(app.h.key_down(&app.w, key(0x4A, true)));
    assert!(!panel_visible(&app.h.state));
    assert!(app.h.key_down(&app.w, key(0x4A, true)));
    assert!(panel_visible(&app.h.state));
    assert_eq!(app.ids(), vec![1, 2]);
    assert!(app.pty.writes().is_empty());
}

#[test]
fn mt24_probe_has_the_tabs_the_front_number_and_the_add_rect_but_no_text() {
    let mut app = App::new();
    // 開く前は None（今のまま）
    assert!(app.h.probe_terminal().is_none());
    app.open_running();
    app.add_running();
    app.add_running();
    app.idle(1);
    app.dispatch(Command::TerminalCloseId(2));
    app.pty.session(0).output(b"secret-text");
    app.dispatch(Command::TerminalActivate(1));
    let p = app.h.probe_terminal().expect("probe");
    assert_eq!(p.tabs.len(), 2);
    assert_eq!(
        p.tabs.iter().map(|t| t.number).collect::<Vec<_>>(),
        vec![1, 3]
    );
    assert!(
        p.tabs
            .iter()
            .all(|t| t.state == "running" && t.shell_pid != 0)
    );
    assert!(p.tabs.iter().all(|t| t.rect.2 > 0.0 && t.rect.3 > 0.0));
    assert_eq!(p.active_number, 1);
    assert_eq!(p.closing, 1);
    assert!(p.add_rect.2 > 0.0 && p.add_rect.3 > 0.0);
    // 既存の項目は前面のもの
    assert_eq!((p.state, p.shell_pid), ("running", 42));
    assert!(!format!("{p:?}").contains("secret"));
}

#[test]
fn mt24_probe_with_an_empty_list_is_state_none_not_missing() {
    let mut app = App::new();
    app.open_running();
    app.idle(0);
    app.dispatch(Command::TerminalCloseId(1));
    let p = app.h.probe_terminal().expect("probe");
    assert_eq!(p.state, "none");
    assert!(p.tabs.is_empty());
    assert_eq!((p.active_number, p.shell_pid, p.cols), (0, 0, 0));
    assert!(!p.panel_visible && !p.focused);
    assert_eq!(p.closing, 1, "終了待ちは数える");
}
