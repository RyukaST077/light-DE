//! 単位 #21（Git 状態表示）のコントローラ統合テスト（T013 / T015 / T018 / T020）。
//! `FakeGitRunner` を `AppHandler` へ注入し、状態機械・ワーカー・ウィンドウ・ステータスバーの結線を確かめる。

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use ulide_platform::fake::FakeGitRunner;
use ulide_platform::git::{GitError, GitOp, GitOutput};

const WS: &str = "C:/ws";
const WS2: &str = "C:/ws2";
const REPO_REV_PARSE: &[u8] = b"C:/ws\n.git\n\n";
/// `a.rs` だけが変更済み、`u.rs` は未追跡。
const STATUS_A_MODIFIED: &str = concat!(
    "# branch.oid 0123456789abcdef\0",
    "# branch.head main\0",
    "1 .M N... 100644 100644 100644 1111111 2222222 a.rs\0",
    "? u.rs\0",
);
/// 先頭付近に 2 つの追加ハンク（0 始まりの開始行は 2 と 9）。
const DIFF_TWO_HUNKS: &str = "@@ -2,0 +3,1 @@\n@@ -9,0 +10,1 @@\n";
const A_TEXT: &str = "l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\n";

fn tree_inv(h: &AppHandler, w: &FakeWindow) -> usize {
    let r = h.state.shell.tree_rect();
    w.invalidations.borrow().iter().filter(|i| **i == r).count()
}

fn git_timers(w: &FakeWindow) -> Vec<u32> {
    w.timers
        .borrow()
        .iter()
        .filter(|(id, _)| *id == TIMER_GIT_REFRESH)
        .map(|(_, ms)| *ms)
        .collect()
}

fn diff_calls(r: &FakeGitRunner) -> usize {
    r.calls()
        .iter()
        .filter(|(_, op)| matches!(op, GitOp::DiffHead { .. }))
        .count()
}

fn status_calls(r: &FakeGitRunner) -> usize {
    r.calls()
        .iter()
        .filter(|(_, op)| matches!(op, GitOp::Status))
        .count()
}

/// `C:/ws` を Git リポジトリ（`a.rs` が変更済み）にする。
fn repo_ok(r: &FakeGitRunner) {
    r.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r.set_status(Ok(GitOutput::ok(STATUS_A_MODIFIED)));
    r.set_diff("a.rs", Ok(GitOutput::ok(DIFF_TWO_HUNKS)));
}

fn handler_with(r: &FakeGitRunner) -> (AppHandler, FakeWindow, Arc<FakeFs>) {
    let fs = Arc::new(FakeFs::new());
    let mut h = AppHandler::new(
        &LIGHT,
        fs.clone(),
        Arc::new(FakePaths::new()),
        Arc::new(FakeRecycle::new(fs.clone())),
    )
    .with_git_runner(Arc::new(r.clone()));
    let w = FakeWindow::default();
    h.resized(&w, size());
    (h, w, fs)
}

/// フォルダ選択以外のダイアログが出ていない。
fn only_pick_dialog(w: &FakeWindow) -> bool {
    w.dialogs
        .borrow()
        .iter()
        .all(|d| d.tag() == workspace_flow::WS_PICK_TAG)
}

fn git_text(h: &AppHandler) -> String {
    h.state.shell.status_git().text.clone()
}

fn wait_git_idle(h: &mut AppHandler, w: &FakeWindow) {
    wait(h, w, |h| h.state.git.status().is_some());
}

/// Status だけを `gate` が開くまで止めるランナー。`C:/ws` は main、`C:/ws2` は dev ブランチ。
fn gated_runner(gate: Arc<AtomicBool>) -> FakeGitRunner {
    FakeGitRunner::with_handler(move |cwd, op, _t, cancel| {
        let c = cwd.to_string_lossy().replace('\\', "/");
        let (top, branch) = if c == WS2 {
            (b"C:/ws2\n.git\n\n".to_vec(), "dev")
        } else {
            (REPO_REV_PARSE.to_vec(), "main")
        };
        match op {
            GitOp::RevParse => Ok(GitOutput::ok(top)),
            GitOp::Status => {
                while !gate.load(Ordering::Relaxed) {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(GitError::Cancelled);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(GitOutput::ok(format!(
                    "# branch.oid 0123456789abcdef\0# branch.head {branch}\0\
                     1 .M N... 100644 100644 100644 1111111 2222222 a.rs\0"
                )))
            }
            GitOp::DiffHead { .. } => Ok(GitOutput::ok(DIFF_TWO_HUNKS)),
        }
    })
}

// ---- T013（US1：ステータスバー） ----

#[test]
fn gx01_startup_makes_no_git_call() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, _fs) = handler_with(&r);
    let _ = paint_full(&mut h, &w);
    h.notified(&w);
    assert_eq!(r.call_count(), 0);
    assert!(git_text(&h).is_empty());
    assert!(!h.probe_git().unwrap().active);
}

#[test]
fn gx02_opening_a_repo_runs_only_the_status_job_and_shows_the_branch() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    let kinds: Vec<_> = r.calls().into_iter().map(|(_, op)| op).collect();
    assert_eq!(kinds, vec![GitOp::RevParse, GitOp::Status]);
    assert!(git_text(&h).starts_with("main"), "{}", git_text(&h));
    assert!(h.state.shell.notice_id().is_none());
    assert_eq!(h.state.git.ws_root(), Some(Path::new(WS)));
    assert!(h.state.git.status_rev() >= 1);
    let p = h.probe_git().unwrap();
    assert!(p.enabled && p.active);
    assert_eq!(p.branch, "main");
    assert_eq!(p.dirty_count, 2, "変更 1 + 未追跡 1");
    assert_eq!(p.status_text, git_text(&h));
}

#[test]
fn gx03_non_repo_folder_shows_nothing_and_no_notice() {
    let r = FakeGitRunner::new(); // rev-parse は既定で終了コード 128
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait(&mut h, &w, |_| r.call_count() >= 1);
    for _ in 0..20 {
        h.notified(&w);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(git_text(&h).is_empty());
    assert!(h.state.git.status().is_none());
    assert!(h.state.shell.notice_id().is_none());
    assert!(only_pick_dialog(&w));
}

#[test]
fn gx04_not_installed_on_auto_fetch_is_silent() {
    let r = FakeGitRunner::new();
    r.set_not_installed();
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait(&mut h, &w, |_| r.call_count() >= 1);
    for _ in 0..20 {
        h.notified(&w);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(h.state.shell.notice_id().is_none());
    assert!(only_pick_dialog(&w));
    assert!(git_text(&h).is_empty());
}

#[test]
fn gx05_git_status_false_makes_no_call_and_no_text() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    h.state.settings.git_status = false;
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    for _ in 0..10 {
        h.notified(&w);
    }
    assert_eq!(r.call_count(), 0);
    assert!(git_text(&h).is_empty());
    assert!(!h.probe_git().unwrap().enabled);
}

#[test]
fn gx06_switching_workspace_clears_then_requests_for_the_new_root() {
    let gate = Arc::new(AtomicBool::new(true));
    let r = gated_runner(gate.clone());
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws2/b.rs", "b\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    assert!(git_text(&h).starts_with("main"));
    // 新しいルートの取得は止めておき、切替直後の状態を見る。
    gate.store(false, Ordering::Relaxed);
    w.invalidations.borrow_mut().clear();
    open_test_workspace(&mut h, &w, WS2);
    assert!(git_text(&h).is_empty(), "古い表示を残さない");
    assert!(h.state.git.status().is_none());
    assert!(tree_inv(&h, &w) >= 1, "ツリーを再描画する（T015）");
    gate.store(true, Ordering::Relaxed);
    wait(&mut h, &w, |h| git_text(h).starts_with("dev"));
    assert!(
        r.calls()
            .iter()
            .any(|(cwd, op)| *op == GitOp::RevParse && cwd.to_string_lossy().contains("ws2"))
    );
}

// ---- T015（US2：ツリー） ----

#[test]
fn gx07_status_update_invalidates_the_tree_and_paints_a_badge() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/u.rs", "u\n");
    open_test_workspace(&mut h, &w, WS);
    w.invalidations.borrow_mut().clear();
    wait_git_idle(&mut h, &w);
    assert!(tree_inv(&h, &w) >= 1);
    let p = h.probe_git().unwrap();
    assert_eq!(p.tree_marked, 2);
    let rend = paint_full(&mut h, &w);
    let badges: Vec<_> = rend
        .ops
        .iter()
        .filter_map(|op| match op {
            ulide_platform::fake::DrawOp::DrawText { s, .. } if s == "M" || s == "U" => {
                Some(s.clone())
            }
            _ => None,
        })
        .collect();
    assert!(badges.contains(&"M".to_owned()), "{badges:?}");
    assert!(badges.contains(&"U".to_owned()), "{badges:?}");
}

// ---- T018（US3：ガター） ----

#[test]
fn gx08_modified_file_runs_one_diff_and_stores_hunks() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let id = h.state.tabs.active_id().unwrap();
    wait(&mut h, &w, |h| !h.state.git.hunks_for(id).is_empty());
    assert_eq!(diff_calls(&r), 1);
    let calls = r.calls();
    assert!(calls.iter().any(|(_, op)| *op
        == GitOp::DiffHead {
            repo_rel: "a.rs".to_owned()
        }));
    assert_eq!(h.state.git.hunks_for(id).len(), 2);
    assert_eq!(h.probe_git().unwrap().hunks, 2);
}

#[test]
fn gx09_untracked_and_clean_files_run_no_diff() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/u.rs", "u\n");
    fs.put("C:/ws/clean.rs", "c\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/u.rs");
    open_file(&mut h, &w, "C:/ws/clean.rs");
    for _ in 0..10 {
        h.notified(&w);
    }
    assert_eq!(diff_calls(&r), 0);
    assert!(h.probe_git().unwrap().hunks == 0);
}

#[test]
fn gx10_tab_switch_reuses_cached_hunks() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/clean.rs", "c\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let a = h.state.tabs.active_id().unwrap();
    wait(&mut h, &w, |h| !h.state.git.hunks_for(a).is_empty());
    open_file(&mut h, &w, "C:/ws/clean.rs");
    h.dispatch(Command::TabActivate(a.0), &w);
    for _ in 0..10 {
        h.notified(&w);
    }
    assert_eq!(h.state.tabs.active_id(), Some(a));
    assert_eq!(diff_calls(&r), 1, "世代が同じなら再実行しない");
    assert_eq!(h.state.git.hunks_for(a).len(), 2);
}

#[test]
fn gx11_unsaved_line_insert_shifts_hunks_without_running_git() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let a = h.state.tabs.active_id().unwrap();
    wait(&mut h, &w, |h| !h.state.git.hunks_for(a).is_empty());
    let before: Vec<usize> = h.state.git.hunks_for(a).iter().map(|x| x.start).collect();
    assert_eq!(before, vec![2, 9]);
    let calls = r.call_count();
    h.state.shell.set_focus(Area::Editor);
    assert!(h.key_down(&w, key(0x0D, false, false))); // 先頭へ 1 行挿入
    let after: Vec<usize> = h.state.git.hunks_for(a).iter().map(|x| x.start).collect();
    assert_eq!(after, vec![3, 10]);
    assert_eq!(r.call_count(), calls);
}

#[test]
fn gx12_next_prev_change_jump_and_wrap() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let a = h.state.tabs.active_id().unwrap();
    wait(&mut h, &w, |h| !h.state.git.hunks_for(a).is_empty());
    let line = |h: &AppHandler| {
        let t = h.state.tabs.get(a).unwrap();
        t.editor.buffer.line_of(t.editor.sel.head)
    };
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(line(&h), 2);
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(line(&h), 9);
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(line(&h), 2, "末尾の次は先頭へ戻る");
    h.dispatch(Command::GitPrevChange, &w);
    assert_eq!(line(&h), 9, "先頭の前は末尾へ戻る");
    h.dispatch(Command::GitPrevChange, &w);
    assert_eq!(line(&h), 2);
}

#[test]
fn gx13_jump_without_hunks_shows_i402() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/clean.rs", "c\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/clean.rs");
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I402));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I402_TEXT));
    h.dispatch(Command::GitPrevChange, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I402));
}

// ---- T020（US4：更新） ----

/// 保存して、保存完了まで待つ。
fn edit_and_save(h: &mut AppHandler, w: &FakeWindow) {
    h.state.shell.set_focus(Area::Editor);
    h.char_input(w, "x");
    h.dispatch(Command::FileSave, w);
    wait(h, w, |h| !h.state.tabs.active().unwrap().is_dirty());
}

#[test]
fn gx14_save_arms_one_200ms_timer_and_firing_dispatches_one_status_job() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    r.clear_calls();
    edit_and_save(&mut h, &w);
    assert_eq!(git_timers(&w), vec![GIT_DEBOUNCE_MS]);
    assert_eq!(GIT_DEBOUNCE_MS, 200);
    // 連続トリガは積み増さず、同じタイマーを置き換える。
    h.arm_git_debounce(&w, false);
    h.arm_git_debounce(&w, false);
    assert_eq!(git_timers(&w).len(), 1);
    assert_eq!(status_calls(&r), 0, "発火前は実行しない");
    let before = h.probe_git().unwrap().refreshes;
    h.timer(&w, TIMER_GIT_REFRESH);
    assert!(git_timers(&w).is_empty(), "ワンショット");
    wait(&mut h, &w, |h| h.probe_git().unwrap().refreshes > before);
    assert_eq!(status_calls(&r), 1);
}

#[test]
fn gx15_triggers_during_a_job_coalesce_into_one_follow_up() {
    let gate = Arc::new(AtomicBool::new(true));
    let r = gated_runner(gate.clone());
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    r.clear_calls();
    let base = h.probe_git().unwrap().refreshes;
    gate.store(false, Ordering::Relaxed);
    h.arm_git_debounce(&w, false);
    h.timer(&w, TIMER_GIT_REFRESH);
    wait(&mut h, &w, |_| status_calls(&r) == 1);
    for _ in 0..3 {
        h.arm_git_debounce(&w, false);
        h.timer(&w, TIMER_GIT_REFRESH);
    }
    assert_eq!(status_calls(&r), 1, "実行中は追加で走らせない");
    gate.store(true, Ordering::Relaxed);
    wait(&mut h, &w, |h| h.probe_git().unwrap().refreshes >= base + 2);
    for _ in 0..20 {
        h.notified(&w);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(status_calls(&r), 2, "後続は 1 回だけ");
}

#[test]
fn gx16_tree_operation_arms_the_timer() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    assert!(git_timers(&w).is_empty());
    h.dispatch(Command::TreeNewFile, &w);
    wait(&mut h, &w, |h| h.state.tree_view.is_editing());
    h.char_input(&w, "new.rs");
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |_| !git_timers(&w).is_empty());
    assert_eq!(git_timers(&w), vec![GIT_DEBOUNCE_MS]);
}

#[test]
fn gx17_watch_notifications_arm_the_timer() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (h, w, fs) = handler_with(&r);
    let (mut h, slot) = with_test_watcher(h);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    assert!(git_timers(&w).is_empty());
    // `.git/HEAD`（ブランチ切替）
    watcher_event(&mut h, &w, &slot, &[".git/HEAD"], false);
    assert_eq!(git_timers(&w), vec![GIT_DEBOUNCE_MS]);
    h.timer(&w, TIMER_GIT_REFRESH);
    wait(&mut h, &w, |_| status_calls(&r) >= 2);
    for _ in 0..10 {
        h.notified(&w);
    }
    assert!(git_timers(&w).is_empty());
    // 関係のない `.git` 配下では予約しない。
    watcher_event(&mut h, &w, &slot, &[".git/objects/aa"], false);
    assert!(git_timers(&w).is_empty());
    // ワークスペースのファイル変更。
    fs.put("C:/ws/b.rs", "b\n");
    watcher_event(&mut h, &w, &slot, &["b.rs"], false);
    assert_eq!(git_timers(&w), vec![GIT_DEBOUNCE_MS]);
}

#[test]
fn gx18_manual_refresh_notices() {
    // Git 未導入 → I-401
    let r = FakeGitRunner::new();
    r.set_not_installed();
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait(&mut h, &w, |_| r.call_count() >= 1);
    h.dispatch(Command::GitRefresh, &w);
    wait(&mut h, &w, |h| {
        h.state.shell.notice_id() == Some(messages::NOTICE_I401)
    });
    assert_eq!(h.state.shell.notice_text(), Some(messages::I401_TEXT));

    // git.status 無効 → I-403（呼び出しなし）
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    h.state.settings.git_status = false;
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    h.dispatch(Command::GitRefresh, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I403));
    assert_eq!(r.call_count(), 0);

    // 非リポジトリ → I-404
    let r = FakeGitRunner::new();
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait(&mut h, &w, |_| r.call_count() >= 1);
    h.dispatch(Command::GitRefresh, &w);
    wait(&mut h, &w, |h| {
        h.state.shell.notice_id() == Some(messages::NOTICE_I404)
    });
    assert_eq!(h.state.shell.notice_text(), Some(messages::I404_TEXT));
}

#[test]
fn gx19_terminal_only_window_never_runs_git() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let fs = Arc::new(FakeFs::new());
    let mut h = AppHandler::new(
        &LIGHT,
        fs.clone(),
        Arc::new(FakePaths::new()),
        Arc::new(FakeRecycle::new(fs)),
    )
    .with_git_runner(Arc::new(r.clone()))
    .with_terminal_window(PathBuf::from(WS));
    let w = FakeWindow::default();
    h.dispatch(Command::GitRefresh, &w);
    h.dispatch(Command::GitNextChange, &w);
    h.arm_git_debounce(&w, true);
    h.on_workspace_changed(&w);
    h.timer(&w, TIMER_GIT_REFRESH);
    h.notified(&w);
    assert_eq!(r.call_count(), 0);
    assert!(git_timers(&w).is_empty());
    assert!(h.state.shell.notice_id().is_none());
    assert!(!h.probe_git().unwrap().enabled);
}

#[test]
fn gx20_close_cancels_git_kills_the_timer_and_joins_workers() {
    let gate = Arc::new(AtomicBool::new(true));
    let r = gated_runner(gate.clone());
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    // 実行中のジョブとデバウンス予約を残したまま閉じる。
    gate.store(false, Ordering::Relaxed);
    h.arm_git_debounce(&w, false);
    h.timer(&w, TIMER_GIT_REFRESH);
    wait(&mut h, &w, |_| status_calls(&r) >= 2);
    h.arm_git_debounce(&w, false);
    assert_eq!(git_timers(&w).len(), 1);
    r.clear_calls();
    h.close(&w, false); // キャンセルされないと join が戻らない
    assert!(git_timers(&w).is_empty());
    assert_eq!(w.close_requests.get(), 1);
    assert_eq!(r.call_count(), 0, "閉じた後に新しい呼び出しはない");
    h.timer(&w, TIMER_GIT_REFRESH);
    assert_eq!(r.call_count(), 0);
}
