//! 終了の確認の配線（EF01〜EF13）。`FakeWindow`・`FakeFs`・`FakePty` で確かめる。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ulide_core::tabs::TabId;
use ulide_platform::ErrorKind;
use ulide_platform::fake::{FakeFs, FakePaths, FakePty, FakePtyHandle, FakeRecycle, FakeWindow};
use ulide_platform::ui::{
    DialogRequest, DialogResult, KeyEvent, SizeDip, TabsProbe, WindowHandler,
};
use ulide_ui::messages::{
    self, BTN_CANCEL, BTN_DISCARD_EXIT, BTN_EXIT, BTN_SAVE_EXIT, EXIT_RUNNING_TAG, EXIT_UNSAVED_TAG,
};
use ulide_ui::{Command, LIGHT};

use crate::controller::AppHandler;
use crate::file_flow::DialogTag;
use crate::recovery_flow::TIMER_SNAPSHOT;

const DATA: &str = "C:/d/UltraLightIDE";

struct App {
    h: AppHandler,
    w: FakeWindow,
    fs: Arc<FakeFs>,
    pty: FakePtyHandle,
}

fn app() -> App {
    let fs = Arc::new(FakeFs::new());
    fs.put_dir("C:/d");
    let (pty, handle) = FakePty::new();
    let mut h = AppHandler::new(
        &LIGHT,
        fs.clone(),
        Arc::new(FakePaths::with_data_dir(DATA)),
        Arc::new(FakeRecycle::new(fs.clone())),
    )
    .with_pty(Arc::new(pty));
    let w = FakeWindow::default();
    h.resized(
        &w,
        SizeDip {
            w: 1200.0,
            h: 800.0,
        },
    );
    App {
        h,
        w,
        fs,
        pty: handle,
    }
}

impl App {
    fn wait(&mut self, mut cond: impl FnMut(&AppHandler) -> bool) {
        let t = Instant::now();
        while !cond(&self.h) {
            assert!(t.elapsed() < Duration::from_secs(5), "timeout");
            self.h.notified(&self.w);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn tags(&self) -> Vec<u32> {
        self.w.dialogs.borrow().iter().map(|d| d.tag()).collect()
    }

    fn count(&self, tag: u32) -> usize {
        self.tags().iter().filter(|&&t| t == tag).count()
    }

    /// Ctrl+O → 選択 → 開き終わるまで。開いたタブがアクティブになる。
    fn open(&mut self, path: &str, text: &str) -> TabId {
        self.fs.put(path, text.as_bytes().to_vec());
        let k = KeyEvent {
            vk: 0x4F,
            ctrl: true,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        };
        assert!(self.h.key_down(&self.w, k));
        let tag = self.w.dialogs.borrow().last().expect("picker").tag();
        self.w.dialogs.borrow_mut().clear();
        self.h
            .dialog_done(&self.w, tag, DialogResult::Picked(PathBuf::from(path)));
        self.wait(|h| h.state.tabs.active().unwrap().path.as_deref() == Some(Path::new(path)));
        self.h.state.tabs.active_id().unwrap()
    }

    /// 開いたファイルのタブを編集して未保存にする。
    fn open_dirty(&mut self, path: &str) -> TabId {
        let id = self.open(path, "orig");
        self.h.char_input(&self.w, "X");
        assert!(self.h.state.tabs.get(id).unwrap().is_dirty());
        id
    }

    fn dirty(&self, id: TabId) -> bool {
        self.h.state.tabs.get(id).unwrap().is_dirty()
    }

    fn closed(&self) -> u32 {
        self.w.close_requests.get()
    }

    fn exiting(&self) -> u8 {
        let p: TabsProbe = self.h.probe_tabs().unwrap();
        p.exiting
    }

    fn answer(&mut self, tag: u32, r: DialogResult) {
        self.w.dialogs.borrow_mut().clear();
        self.h.dialog_done(&self.w, tag, r);
    }

    /// 退避を 1 回書かせる（自分のフォルダを作る）。
    fn snapshot(&mut self) {
        self.h.state.recovery.skew += Duration::from_secs(5);
        self.h.timer(&self.w, TIMER_SNAPSHOT);
        let before = 1;
        self.wait(|h| h.state.recovery.probe(&h.state.tabs).writes >= before);
    }

    fn recovery_root(&self) -> PathBuf {
        PathBuf::from(DATA).join("recovery")
    }

    /// シェルを起動して Running にする。`count` は子プロセスを含む数（2 以上で実行中）。
    fn run_shell(&mut self, count: usize) {
        self.h.dispatch(Command::ViewToggleTerminal, &self.w);
        self.pty.spawn_ok(42, "cmd.exe");
        self.h.notified(&self.w);
        self.pty.set_process_count(Some(count));
        self.pty.set_children(vec!["PING.EXE".into()]);
        self.w.dialogs.borrow_mut().clear();
    }

    fn c001_content(&self) -> String {
        match &self.w.dialogs.borrow()[0] {
            DialogRequest::Task { spec, .. } => spec.content.clone(),
            d => panic!("{d:?}"),
        }
    }
}

fn text_of(app: &App, id: TabId) -> String {
    let b = &app.h.state.tabs.get(id).unwrap().editor.buffer;
    b.text_range(0..b.len())
}

/// EF01：未保存も実行中も無ければ確認なしで閉じる。
#[test]
fn ef01_clean_exit_closes_immediately() {
    let mut a = app();
    a.h.close_requested(&a.w);
    assert_eq!(a.closed(), 1);
    assert!(a.tags().is_empty());
    let mut a = app();
    a.h.dispatch(Command::AppExit, &a.w);
    assert_eq!(a.closed(), 1);
}

/// EF02：未保存があれば C-001。閉じず、probe は 1、行は「名前 — 親フォルダ」。
#[test]
fn ef02_unsaved_tab_asks_c001() {
    let mut a = app();
    a.open_dirty("C:/w/a.txt");
    a.h.close_requested(&a.w);
    assert_eq!(a.tags(), vec![EXIT_UNSAVED_TAG]);
    assert_eq!(a.closed(), 0);
    assert_eq!(a.exiting(), 1);
    let c = a.c001_content();
    assert!(c.contains("a.txt") && c.contains("C:/w"), "{c}");
}

/// EF03：保存して終了（2 タブ）→ 順に保存して閉じ、退避は消える。
#[test]
fn ef03_save_and_exit_saves_in_order_then_closes() {
    let mut a = app();
    let t1 = a.open_dirty("C:/w/a.txt");
    let t2 = a.open_dirty("C:/w/b.txt");
    a.snapshot();
    assert!(a.fs.exists(&a.recovery_root()));
    a.h.close_requested(&a.w);
    a.answer(EXIT_UNSAVED_TAG, DialogResult::Button(BTN_SAVE_EXIT));
    a.wait(|h| {
        !h.state.tabs.get(t1).unwrap().is_dirty() && !h.state.tabs.get(t2).unwrap().is_dirty()
    });
    a.wait(|_| true);
    let w = a.fs.writes();
    let paths: Vec<_> = w
        .iter()
        .filter(|x| x.path.to_string_lossy().contains("/w/"))
        .map(|x| x.path.clone())
        .collect();
    assert_eq!(
        paths,
        [PathBuf::from("C:/w/a.txt"), PathBuf::from("C:/w/b.txt")]
    );
    assert_eq!(a.closed(), 1);
    assert!(!a.fs.exists(&a.recovery_root()), "退避は消える");
    assert_eq!(a.exiting(), 0);
}

/// EF04：保存せずに終了 → 閉じ、退避フォルダは消え、ファイルは変わらない。
#[test]
fn ef04_discard_exit_removes_recovery_and_keeps_file() {
    let mut a = app();
    a.open_dirty("C:/w/a.txt");
    a.snapshot();
    a.h.close_requested(&a.w);
    a.answer(EXIT_UNSAVED_TAG, DialogResult::Button(BTN_DISCARD_EXIT));
    assert_eq!(a.closed(), 1);
    assert!(!a.fs.exists(&a.recovery_root()));
    assert_eq!(
        a.fs.get(Path::new("C:/w/a.txt")).as_deref(),
        Some(&b"orig"[..])
    );
}

/// EF05：キャンセル・取り消し・失敗は何も変えない。
#[test]
fn ef05_cancel_changes_nothing() {
    for r in [
        DialogResult::Button(BTN_CANCEL),
        DialogResult::Cancelled,
        DialogResult::Failed(ulide_platform::PlatformError::new(
            ErrorKind::Internal,
            0,
            None,
        )),
    ] {
        let mut a = app();
        let id = a.open_dirty("C:/w/a.txt");
        a.h.close_requested(&a.w);
        a.answer(EXIT_UNSAVED_TAG, r);
        assert_eq!(a.closed(), 0);
        assert!(a.dirty(id));
        assert!(a.h.state.exit_flow.is_none());
        assert_eq!(a.exiting(), 0);
        // 続けて再び終了を要求できる
        a.h.close_requested(&a.w);
        assert_eq!(a.tags(), vec![EXIT_UNSAVED_TAG]);
    }
}

/// EF06：保存の失敗 → E-104、閉じない、タブは未保存、退避は残る。2 つ目の失敗でも 1 つ目は保存済み。
#[test]
fn ef06_save_failure_aborts_and_keeps_recovery() {
    let mut a = app();
    let t1 = a.open_dirty("C:/w/a.txt");
    let t2 = a.open_dirty("C:/w/b.txt");
    a.snapshot();
    a.fs.inject_write_error("C:/w/b.txt", Some(ErrorKind::PermissionDenied));
    a.h.close_requested(&a.w);
    a.answer(EXIT_UNSAVED_TAG, DialogResult::Button(BTN_SAVE_EXIT));
    a.wait(|h| h.state.exit_flow.is_none());
    assert_eq!(a.count(DialogTag::Error.to_u32()), 1);
    assert_eq!(a.closed(), 0);
    assert!(!a.dirty(t1), "1 つ目は保存済み");
    assert!(a.dirty(t2));
    assert!(a.fs.exists(&a.recovery_root()));
    assert_eq!(a.exiting(), 0);
}

/// EF07：C-001 の表示中の 2 回目の終了要求は無視する。
#[test]
fn ef07_second_request_is_ignored() {
    let mut a = app();
    a.open_dirty("C:/w/a.txt");
    a.h.close_requested(&a.w);
    a.h.close_requested(&a.w);
    a.h.dispatch(Command::AppExit, &a.w);
    assert_eq!(a.count(EXIT_UNSAVED_TAG), 1);
    assert_eq!(a.closed(), 0);
}

/// EF08：保存中のキー入力は捨てる。
#[test]
fn ef08_input_is_dropped_while_saving() {
    let mut a = app();
    let id = a.open_dirty("C:/w/a.txt");
    a.h.close_requested(&a.w);
    a.answer(EXIT_UNSAVED_TAG, DialogResult::Button(BTN_SAVE_EXIT));
    if a.h.state.exit_flow.is_some() {
        assert_eq!(a.exiting(), 2);
        let before = text_of(&a, id);
        a.h.char_input(&a.w, "Z");
        let k = KeyEvent {
            vk: 0x41,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        };
        assert!(a.h.key_down(&a.w, k));
        assert_eq!(text_of(&a, id), before);
    }
    a.wait(|h| h.state.exit_flow.is_none());
    assert_eq!(a.closed(), 1);
}

/// EF09：タブを閉じる流れ（C-004）の最中の終了要求は無視する。
#[test]
fn ef09_ignored_while_the_tab_close_flow_runs() {
    let mut a = app();
    a.open_dirty("C:/w/a.txt");
    a.h.dispatch(Command::TabClose, &a.w);
    assert_eq!(a.tags().len(), 1);
    a.h.close_requested(&a.w);
    assert_eq!(a.count(EXIT_UNSAVED_TAG), 0);
    assert_eq!(a.closed(), 0);
    assert!(a.h.state.exit_flow.is_none());
}

/// EF10：OS の終了（`session_ending`）はダイアログを出さない。
#[test]
fn ef10_session_ending_shows_no_dialog() {
    let mut a = app();
    a.open_dirty("C:/w/a.txt");
    a.h.session_ending(&a.w);
    assert!(a.tags().is_empty());
    assert!(a.h.state.exit_flow.is_none());
}

/// EF11：実行中のターミナル → C-002。キャンセルで閉じず、［終了する］で 1 回だけ閉じる。待機中は出さない。
#[test]
fn ef11_running_terminal_asks_c002() {
    let mut a = app();
    a.run_shell(3);
    a.h.close_requested(&a.w);
    assert_eq!(a.tags(), vec![EXIT_RUNNING_TAG]);
    assert_eq!(a.exiting(), 3);
    assert!(a.c001_content().contains("PING.EXE"));
    a.answer(EXIT_RUNNING_TAG, DialogResult::Button(BTN_CANCEL));
    assert_eq!(a.closed(), 0);
    assert_eq!(a.exiting(), 0);
    a.h.close_requested(&a.w);
    a.answer(EXIT_RUNNING_TAG, DialogResult::Button(BTN_EXIT));
    assert_eq!(a.closed(), 1);

    let mut a = app();
    a.run_shell(1);
    a.h.close_requested(&a.w);
    assert!(a.tags().is_empty());
    assert_eq!(a.closed(), 1);
}

/// EF12：未保存＋実行中 → C-001 → 「保存せずに終了」→ C-002 → キャンセルで何も変えない。
#[test]
fn ef12_unsaved_then_running_cancel_keeps_everything() {
    let mut a = app();
    let id = a.open_dirty("C:/w/a.txt");
    a.snapshot();
    a.run_shell(3);
    a.h.close_requested(&a.w);
    assert_eq!(a.tags(), vec![EXIT_UNSAVED_TAG]);
    a.answer(EXIT_UNSAVED_TAG, DialogResult::Button(BTN_DISCARD_EXIT));
    assert_eq!(a.tags(), vec![EXIT_RUNNING_TAG]);
    assert_eq!(a.closed(), 0);
    a.answer(EXIT_RUNNING_TAG, DialogResult::Button(BTN_CANCEL));
    assert_eq!(a.closed(), 0);
    assert!(a.dirty(id));
    assert!(a.fs.exists(&a.recovery_root()), "退避は残る");
}

/// EF13：C-001 の間に実行が終わったら、C-002 なしで閉じる。
#[test]
fn ef13_running_ended_meanwhile_closes_without_c002() {
    let mut a = app();
    a.open_dirty("C:/w/a.txt");
    a.run_shell(3);
    a.h.close_requested(&a.w);
    a.pty.set_process_count(Some(1));
    a.answer(EXIT_UNSAVED_TAG, DialogResult::Button(BTN_DISCARD_EXIT));
    assert_eq!(a.count(EXIT_RUNNING_TAG), 0);
    assert_eq!(a.closed(), 1);
    let _ = messages::BTN_CANCEL;
}
