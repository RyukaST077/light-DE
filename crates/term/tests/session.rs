//! セッションの試験（contracts/term-core.md §5：SN01〜SN22、`FakePty`）。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use ulide_platform::fake::{FakePty, FakePtyHandle};
use ulide_platform::pty::EndReason;
use ulide_platform::ui::UiWaker;
use ulide_platform::{ErrorKind, PlatformError};
use ulide_term::session::{
    FEED_SLICE, MAX_CHILDREN, OpenRequest, Session, SessionOut, Signal, State,
};

#[derive(Default)]
struct CountWaker(AtomicUsize);

impl UiWaker for CountWaker {
    fn wake(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl CountWaker {
    fn n(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

fn notice(code: i64) -> String {
    format!("[exit {code}]")
}

fn req() -> OpenRequest {
    OpenRequest {
        shell: "cmd.exe".into(),
        cwd: PathBuf::from("C:/w"),
        cols: 80,
        rows: 24,
    }
}

fn setup() -> (Session, FakePtyHandle, Arc<CountWaker>) {
    let (pty, h) = FakePty::new();
    let w = Arc::new(CountWaker::default());
    let mut s = Session::new(Arc::new(pty), w.clone(), Arc::new(|| 0), 80, 24);
    s.set_exit_notice(notice);
    (s, h, w)
}

fn running() -> (Session, FakePtyHandle, Arc<CountWaker>) {
    let (mut s, h, w) = setup();
    assert!(s.open(req()).is_empty());
    h.spawn_ok(42, "cmd.exe");
    assert_eq!(s.poll_events(), vec![SessionOut::Started]);
    (s, h, w)
}

fn text(s: &Session) -> Vec<String> {
    s.shared()
        .lock()
        .grid()
        .visible_rows(0)
        .into_iter()
        .map(|r| r.text)
        .collect()
}

fn spawn_error() -> PlatformError {
    PlatformError::new(ErrorKind::Spawn, 2, None)
}

#[test]
fn sn01_new_does_nothing() {
    let (s, h, w) = setup();
    assert_eq!(h.starts(), 0);
    assert_eq!(s.state(), State::NotStarted);
    assert_eq!(w.n(), 0);
    assert_eq!(s.shell_name(), "");
}

#[test]
fn sn02_open_then_spawned() {
    let (mut s, h, _w) = setup();
    assert!(s.open(req()).is_empty());
    assert_eq!(s.state(), State::Starting);
    assert_eq!(h.starts(), 1);
    assert_eq!(h.last_spec().unwrap().shell, "cmd.exe");
    // Starting の open は何もしない
    assert!(s.open(req()).is_empty());
    assert_eq!(h.starts(), 1);
    h.spawn_ok(42, "cmd.exe");
    assert_eq!(s.poll_events(), vec![SessionOut::Started]);
    assert_eq!(s.state(), State::Running);
    assert_eq!(s.shell_name(), "cmd.exe");
    assert_eq!(s.shell_pid(), Some(42));
    // Running の open も何もしない
    assert!(s.open(req()).is_empty());
    assert_eq!(h.starts(), 1);
}

#[test]
fn sn03_spawn_error() {
    let (mut s, h, _w) = setup();
    s.open(req());
    h.spawn_err(spawn_error());
    let out = s.poll_events();
    assert_eq!(out, vec![SessionOut::SpawnFailed(spawn_error())]);
    assert_eq!(s.state(), State::NotStarted);
    assert_eq!(h.joins(), 1);
    // 失敗した start 自体（スレッドを作れない）
    h.fail_start(Some(PlatformError::new(ErrorKind::Internal, 0, None)));
    let out = s.open(req());
    assert!(
        matches!(out.as_slice(), [SessionOut::SpawnFailed(e)] if e.kind == ErrorKind::Internal)
    );
    assert_eq!(s.state(), State::NotStarted);
    // その後は再び開ける
    h.fail_start(None);
    assert!(s.open(req()).is_empty());
    assert_eq!(s.state(), State::Starting);
}

#[test]
fn sn04_input_writes_and_resets_view() {
    let (mut s, h, _w) = running();
    let mut lines = Vec::new();
    for i in 0..100 {
        lines.extend_from_slice(format!("line {i}\r\n").as_bytes());
    }
    h.output(&lines);
    {
        let sh = s.shared();
        let mut m = sh.lock();
        assert_eq!(m.grid_mut().set_view_offset(5), 5);
    }
    s.input(b"ls\r".to_vec());
    s.input(Vec::new()); // 空は送らない
    assert_eq!(h.writes(), vec![b"ls\r".to_vec()]);
    assert_eq!(s.shared().lock().grid().view_offset(), 0);
}

#[test]
fn sn05_input_dropped_when_not_running() {
    // NotStarted
    let (mut s, h, _w) = setup();
    s.input(b"x".to_vec());
    // Starting
    s.open(req());
    s.input(b"x".to_vec());
    h.spawn_ok(1, "cmd.exe");
    s.poll_events();
    // Closing
    s.close();
    s.input(b"x".to_vec());
    assert!(h.writes().is_empty());
    // Exited
    let (mut s, h, _w) = running();
    h.end(EndReason::Exited, Some(0));
    s.poll_events();
    s.input(b"x".to_vec());
    assert!(h.writes().is_empty());
}

#[test]
fn sn06_one_wake_for_many_outputs() {
    let (s, h, w) = running();
    let base = w.n();
    h.output(b"a");
    assert_eq!(w.n(), base + 1);
    assert_eq!(s.signal(), Signal::Posted);
    for _ in 0..100 {
        h.output(b"b");
    }
    assert_eq!(w.n(), base + 1);
    // UI が受け取っても（Held）起こさない
    assert!(s.take_signal());
    assert_eq!(s.signal(), Signal::Held);
    h.output(b"c");
    assert_eq!(w.n(), base + 1);
    assert!(!s.take_signal());
}

#[test]
fn sn07_wake_again_after_idle() {
    let (s, h, w) = running();
    h.output(b"a");
    assert!(s.take_signal());
    assert!(s.take_dirty());
    assert!(!s.paint_done()); // dirty は残っていない
    assert_eq!(s.signal(), Signal::Idle);
    let base = w.n();
    h.output(b"b");
    assert_eq!(w.n(), base + 1);
    assert_eq!(s.signal(), Signal::Posted);
}

#[test]
fn sn07b_paint_done_reposts_when_dirty_remains() {
    let (s, h, w) = running();
    h.output(b"a");
    assert!(s.take_signal());
    let base = w.n();
    h.output(b"b"); // Held の間：起こさない、dirty は立つ
    assert_eq!(w.n(), base);
    // 描画側が dirty を下ろさないまま描き終えた：自分で続きを起こす
    assert!(s.paint_done());
    assert_eq!(s.signal(), Signal::Posted);
    assert!(s.take_signal());
    assert!(s.take_dirty());
    assert!(!s.take_dirty());
    assert!(!s.paint_done());
}

#[test]
fn sn08_held_never_wakes() {
    let (s, h, w) = running();
    s.hold();
    let base = w.n();
    for _ in 0..50 {
        h.output(b"x");
    }
    assert_eq!(w.n(), base);
    assert_eq!(s.signal(), Signal::Held);
    assert!(!s.take_signal());
    // 表示したら Idle に戻り、次の出力で起こす
    s.show();
    assert_eq!(s.signal(), Signal::Idle);
    h.output(b"y");
    assert_eq!(w.n(), base + 1);
}

#[test]
fn sn09_exited_with_notice() {
    let (mut s, h, w) = running();
    h.output(b"hello");
    let base = w.n();
    h.end(EndReason::Exited, Some(0));
    assert_eq!(w.n(), base + 1);
    assert_eq!(s.poll_events(), vec![SessionOut::Exited(0)]);
    assert_eq!(s.state(), State::Exited(0));
    assert_eq!(s.exit_code(), Some(0));
    assert_eq!(h.joins(), 1);
    let rows = text(&s);
    assert_eq!(rows[0], "hello");
    assert_eq!(rows[1], "[exit 0]");
    // 非ゼロの終了コード
    let (mut s, h, _w) = running();
    h.end(EndReason::Exited, Some(3));
    assert_eq!(s.poll_events(), vec![SessionOut::Exited(3)]);
    assert_eq!(text(&s)[0], "[exit 3]");
}

#[test]
fn sn10_abnormal_end_is_minus_one() {
    for reason in [EndReason::Panic, EndReason::ReadError] {
        let (mut s, h, _w) = running();
        h.end(reason, None);
        assert_eq!(
            s.poll_events(),
            vec![SessionOut::LogWorkerError(reason), SessionOut::Exited(-1)],
            "{reason:?}"
        );
        assert_eq!(s.state(), State::Exited(-1));
        assert_eq!(text(&s)[0], "[exit -1]");
        assert_eq!(h.joins(), 1);
    }
    // コード無しの Exited も -1
    let (mut s, h, _w) = running();
    h.end(EndReason::Exited, None);
    assert_eq!(s.poll_events(), vec![SessionOut::Exited(-1)]);
}

#[test]
fn sn11_close_running() {
    let (mut s, h, _w) = running();
    assert!(s.close().is_empty());
    assert_eq!(s.state(), State::Closing { reopen: false });
    assert_eq!(h.closes(), 1);
    // Closing の close は何もしない
    assert!(s.close().is_empty());
    assert_eq!(h.closes(), 1);
}

#[test]
fn sn12_closing_ended() {
    let (mut s, h, _w) = running();
    h.output(b"hello");
    s.close();
    h.end(EndReason::Closed, None);
    let out = s.poll_events();
    assert_eq!(out, vec![SessionOut::Closed, SessionOut::ForgetLayouts]);
    assert_eq!(s.state(), State::NotStarted);
    assert_eq!(h.joins(), 1);
    assert!(text(&s).iter().all(|r| r.is_empty()));
    assert_eq!(s.shell_name(), "");
    assert_eq!(h.starts(), 1);
}

#[test]
fn sn13_open_while_closing_reopens() {
    let (mut s, h, _w) = running();
    s.close();
    assert!(s.open(req()).is_empty());
    assert_eq!(s.state(), State::Closing { reopen: true });
    assert_eq!(h.starts(), 1);
    h.end(EndReason::Closed, None);
    let out = s.poll_events();
    assert_eq!(out, vec![SessionOut::Closed, SessionOut::ForgetLayouts]);
    assert_eq!(h.starts(), 2);
    assert_eq!(s.state(), State::Starting);
    assert_eq!(h.joins(), 1);
    // 新しいセッションは普通に Running になる
    h.spawn_ok(7, "pwsh.exe");
    assert_eq!(s.poll_events(), vec![SessionOut::Started]);
    assert_eq!(s.shell_name(), "pwsh.exe");
}

#[test]
fn sn13b_reopen_start_failure() {
    let (mut s, h, _w) = running();
    s.close();
    s.open(req());
    h.fail_start(Some(spawn_error()));
    h.end(EndReason::Closed, None);
    let out = s.poll_events();
    assert_eq!(out.len(), 3);
    assert!(matches!(out[2], SessionOut::SpawnFailed(_)));
    assert_eq!(s.state(), State::NotStarted);
}

#[test]
fn sn14_open_from_exited_discards_old_output() {
    let (mut s, h, _w) = running();
    let mut lines = Vec::new();
    for i in 0..100 {
        lines.extend_from_slice(format!("old {i}\r\n").as_bytes());
    }
    h.output(&lines);
    h.output(b"\x1b[?2004h\x1b[?1h"); // モードも引き継がない
    h.end(EndReason::Exited, Some(1));
    s.poll_events();
    assert!(s.shared().lock().grid().scrollback_len() > 0);
    let mut r = req();
    r.cols = 100;
    r.rows = 30;
    // 前の実行の行のレイアウトも捨てさせる（TM7）
    assert_eq!(s.open(r), vec![SessionOut::ForgetLayouts]);
    assert_eq!(s.state(), State::Starting);
    assert_eq!(h.starts(), 2);
    assert_eq!(h.last_spec().unwrap().cols, 100);
    let sh = s.shared();
    let m = sh.lock();
    assert_eq!(m.grid().scrollback_len(), 0);
    assert!(!m.modes().bracketed_paste && !m.modes().app_cursor);
    drop(m);
    assert!(text(&s).iter().all(|r| r.is_empty()));
    assert_eq!(text(&s).len(), 30);
}

#[test]
fn sn15_is_running() {
    let (s, h, _w) = running();
    for (n, want) in [(Some(2), Some(true)), (Some(1), Some(false)), (None, None)] {
        h.set_process_count(n);
        assert_eq!(s.is_running(), want, "{n:?}");
    }
    // Running 以外は Some(false)
    let (s, h, _w) = setup();
    h.set_process_count(Some(5));
    assert_eq!(s.is_running(), Some(false));
    let (mut s, h, _w) = running();
    h.set_process_count(Some(5));
    h.end(EndReason::Exited, Some(0));
    s.poll_events();
    assert_eq!(s.is_running(), Some(false));
}

#[test]
fn sn16_running_children_max_3() {
    let (s, h, _w) = running();
    h.set_children((0..6).map(|i| format!("c{i}")).collect());
    assert_eq!(s.running_children().len(), MAX_CHILDREN);
    assert_eq!(s.running_children(), vec!["c0", "c1", "c2"]);
    let (s, _h, _w) = setup();
    assert!(s.running_children().is_empty());
}

#[test]
fn sn17_force_kill_logged_once() {
    let (mut s, h, _w) = running();
    s.close();
    h.end(EndReason::ForceKilled, None);
    let out = s.poll_events();
    assert_eq!(
        out,
        vec![
            SessionOut::LogForceKill,
            SessionOut::Closed,
            SessionOut::ForgetLayouts
        ]
    );
    assert!(s.poll_events().is_empty());
    // 通常の Closed では出ない
    let (mut s, h, _w) = running();
    s.close();
    h.end(EndReason::Closed, None);
    assert!(!s.poll_events().contains(&SessionOut::LogForceKill));
}

#[test]
fn sn18_query_reply_is_returned() {
    let (_s, h, _w) = running();
    let reply = h.output(b"abc\x1b[6n");
    assert_eq!(reply, b"\x1b[1;4R".to_vec());
}

#[test]
fn sn19_resize() {
    let (mut s, h, _w) = running();
    s.resize(100, 30);
    assert_eq!(text(&s).len(), 30);
    assert_eq!(h.resizes(), vec![(100, 30)]);
    // 起動前：グリッドだけ
    let (mut s, h, _w) = setup();
    s.resize(60, 10);
    assert_eq!(text(&s).len(), 10);
    assert!(h.resizes().is_empty());
}

#[test]
fn sn20_big_output_is_sliced() {
    let (s, h, _w) = running();
    let data = vec![b'a'; FEED_SLICE * 2 + 100];
    h.output(&data);
    assert_eq!(s.shared().feeds.load(Ordering::SeqCst), 3);
    h.output(b"x");
    assert_eq!(s.shared().feeds.load(Ordering::SeqCst), 4);
    // 境界で分かれた UTF-8 も続きから解釈する
    let (s, h, _w) = running();
    let mut v = vec![b'a'; FEED_SLICE - 1];
    v.extend_from_slice("あ".as_bytes());
    h.output(&v);
    assert_eq!(s.shared().feeds.load(Ordering::SeqCst), 2);
    assert!(!text(&s).iter().any(|r| r.contains('\u{fffd}')));
}

#[test]
fn sn20b_last_output_qpc_is_recorded() {
    let (pty, h) = FakePty::new();
    let mut s = Session::new(
        Arc::new(pty),
        Arc::new(CountWaker::default()),
        Arc::new(|| 12345),
        80,
        24,
    );
    s.open(req());
    h.spawn_ok(1, "cmd.exe");
    s.poll_events();
    assert_eq!(s.shared().last_output_qpc.load(Ordering::SeqCst), 0);
    h.output(b"x");
    assert_eq!(s.shared().last_output_qpc.load(Ordering::SeqCst), 12345);
}

/// SN21：状態の表（data-model §2.6）の全遷移。
#[test]
fn sn21_state_table() {
    type Case = (
        &'static str,
        fn() -> (Session, FakePtyHandle),
        fn(&mut Session, &FakePtyHandle),
        State,
    );
    fn at_not_started() -> (Session, FakePtyHandle) {
        let (s, h, _) = setup();
        (s, h)
    }
    fn at_starting() -> (Session, FakePtyHandle) {
        let (mut s, h, _) = setup();
        s.open(req());
        (s, h)
    }
    fn at_running() -> (Session, FakePtyHandle) {
        let (s, h, _) = running();
        (s, h)
    }
    fn at_exited() -> (Session, FakePtyHandle) {
        let (mut s, h, _) = running();
        h.end(EndReason::Exited, Some(5));
        s.poll_events();
        (s, h)
    }
    fn at_closing() -> (Session, FakePtyHandle) {
        let (mut s, h, _) = running();
        s.close();
        (s, h)
    }
    let cases: Vec<Case> = vec![
        (
            "NotStarted --open--> Starting",
            at_not_started,
            |s, _| {
                s.open(req());
            },
            State::Starting,
        ),
        (
            "NotStarted --close--> NotStarted",
            at_not_started,
            |s, _| {
                s.close();
            },
            State::NotStarted,
        ),
        (
            "Starting --Spawned(Ok)--> Running",
            at_starting,
            |s, h| {
                h.spawn_ok(1, "a");
                s.poll_events();
            },
            State::Running,
        ),
        (
            "Starting --Spawned(Err)--> NotStarted",
            at_starting,
            |s, h| {
                h.spawn_err(spawn_error());
                s.poll_events();
            },
            State::NotStarted,
        ),
        (
            "Starting --close--> Closing",
            at_starting,
            |s, _| {
                s.close();
            },
            State::Closing { reopen: false },
        ),
        (
            "Starting --open--> Starting",
            at_starting,
            |s, _| {
                s.open(req());
            },
            State::Starting,
        ),
        (
            "Running --Ended(Exited)--> Exited",
            at_running,
            |s, h| {
                h.end(EndReason::Exited, Some(2));
                s.poll_events();
            },
            State::Exited(2),
        ),
        (
            "Running --Ended(ReadError)--> Exited",
            at_running,
            |s, h| {
                h.end(EndReason::ReadError, None);
                s.poll_events();
            },
            State::Exited(-1),
        ),
        (
            "Running --Ended(Panic)--> Exited",
            at_running,
            |s, h| {
                h.end(EndReason::Panic, None);
                s.poll_events();
            },
            State::Exited(-1),
        ),
        (
            "Running --close--> Closing",
            at_running,
            |s, _| {
                s.close();
            },
            State::Closing { reopen: false },
        ),
        (
            "Running --open--> Running",
            at_running,
            |s, _| {
                s.open(req());
            },
            State::Running,
        ),
        (
            "Exited --open--> Starting",
            at_exited,
            |s, _| {
                s.open(req());
            },
            State::Starting,
        ),
        (
            "Exited --close--> NotStarted",
            at_exited,
            |s, _| {
                s.close();
            },
            State::NotStarted,
        ),
        (
            "Closing --Ended--> NotStarted",
            at_closing,
            |s, h| {
                h.end(EndReason::Closed, None);
                s.poll_events();
            },
            State::NotStarted,
        ),
        (
            "Closing --open--> Closing(reopen)",
            at_closing,
            |s, _| {
                s.open(req());
            },
            State::Closing { reopen: true },
        ),
        (
            "Closing(reopen) --Ended--> Starting",
            at_closing,
            |s, h| {
                s.open(req());
                h.end(EndReason::Closed, None);
                s.poll_events();
            },
            State::Starting,
        ),
        (
            "Closing --close--> Closing",
            at_closing,
            |s, _| {
                s.close();
            },
            State::Closing { reopen: false },
        ),
    ];
    for (name, init, act, want) in cases {
        let (mut s, h) = init();
        act(&mut s, &h);
        assert_eq!(s.state(), want, "{name}");
    }
}

#[test]
fn sn22_join_once() {
    let (mut s, h, _w) = running();
    h.end(EndReason::Exited, Some(0));
    s.poll_events();
    s.poll_events();
    s.close(); // Exited からの close：既に join 済み
    s.poll_events();
    assert_eq!(h.joins(), 1);
    // Closing 経由
    let (mut s, h, _w) = running();
    s.close();
    h.end(EndReason::Closed, None);
    s.poll_events();
    s.poll_events();
    assert_eq!(h.joins(), 1);
}

#[test]
fn close_from_exited_forgets_layouts_immediately() {
    let (mut s, h, _w) = running();
    h.output(b"abc");
    h.end(EndReason::Exited, Some(0));
    s.poll_events();
    let out = s.close();
    assert_eq!(out, vec![SessionOut::Closed, SessionOut::ForgetLayouts]);
    assert_eq!(s.state(), State::NotStarted);
    assert_eq!(h.closes(), 0);
    assert!(text(&s).iter().all(|r| r.is_empty()));
}

#[test]
fn close_while_starting_then_spawn_error_finishes() {
    let (mut s, h, _w) = setup();
    s.open(req());
    s.close();
    h.spawn_err(spawn_error());
    let out = s.poll_events();
    assert_eq!(out, vec![SessionOut::Closed, SessionOut::ForgetLayouts]);
    assert_eq!(s.state(), State::NotStarted);
    assert_eq!(h.joins(), 1);
}

#[test]
fn ide_exit_wait() {
    let (mut s, h, _w) = running();
    s.close();
    assert!(s.wait(3_500));
    assert_eq!(h.waits(), vec![3_500]);
    let (s, h, _w) = setup();
    assert!(s.wait(10));
    assert!(h.waits().is_empty());
}
