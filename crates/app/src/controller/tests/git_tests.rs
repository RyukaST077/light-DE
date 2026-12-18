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
            _ => Ok(GitOutput::ok(Vec::new())),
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

// ---- 単位 #22（差分ビュー・コンフリクト補助・変更破棄：T011 / T014 / T015 / T017） ----

const UNIFIED_TWO_HUNKS: &str = concat!(
    "diff --git a/a.rs b/a.rs\n",
    "index 1111111..2222222 100644\n",
    "--- a/a.rs\n",
    "+++ b/a.rs\n",
    "@@ -1,3 +1,3 @@\n",
    " l0\n",
    "-old1\n",
    "+new1\n",
    " l2\n",
    "@@ -8,2 +8,3 @@\n",
    " l8\n",
    "+added9\n",
    " l9\n",
);

const UNIFIED_UPDATED: &str = concat!(
    "diff --git a/a.rs b/a.rs\n",
    "--- a/a.rs\n",
    "+++ b/a.rs\n",
    "@@ -1,2 +1,2 @@\n",
    "-old1\n",
    "+updated1\n",
);

const CONFLICT_TWO_BLOCKS: &str = concat!(
    "top\n",
    "<<<<<<< HEAD\n",
    "ours1\n",
    "=======\n",
    "theirs1\n",
    ">>>>>>> feat\n",
    "mid\n",
    "<<<<<<< HEAD\n",
    "ours2\n",
    "||||||| base\n",
    "base2\n",
    "=======\n",
    "theirs2\n",
    ">>>>>>> feat\n",
    "bot\n",
);

fn active_text(h: &AppHandler) -> String {
    let buf = &h.state.tabs.active().unwrap().editor.buffer;
    buf.text_range(0..buf.len())
}

fn active_line(h: &AppHandler) -> usize {
    let t = h.state.tabs.active().unwrap();
    t.editor.buffer.line_of(t.editor.sel.head)
}

fn goto_line(h: &mut AppHandler, w: &FakeWindow, line: usize) {
    h.state.shell.set_focus(Area::Editor);
    h.edit(EditCmd::GotoLine { line, col: Some(0) }, w);
}

fn fill_colors(rend: &RecordingRenderer) -> Vec<ulide_platform::ui::Color> {
    rend.ops
        .iter()
        .filter_map(|op| match op {
            ulide_platform::fake::DrawOp::FillRect { c, .. } => Some(*c),
            _ => None,
        })
        .collect()
}

// ---- US1：仮想差分タブ ----

#[test]
fn gx21_show_diff_opens_virtual_tab_paints_overlay_and_reports_probe() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let src_id = h.state.tabs.active_id().unwrap();

    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });

    let diff_tab = h.state.tabs.active().unwrap();
    assert_ne!(diff_tab.id, src_id);
    assert!(diff_tab.is_diff_view());
    assert!(diff_tab.editor.read_only);
    assert!(!diff_tab.is_dirty());
    assert_eq!(diff_tab.display().name, "a.rs（差分）");
    assert_eq!(h.state.shell.focus(), Area::Editor);
    assert!(h.state.shell.notice_id().is_none());

    let p = h.probe_git().unwrap();
    assert!(p.active_is_diff);
    assert_eq!(p.diff_hunk_count, 2);
    assert!(!p.diff_truncated);

    let rend = paint_full(&mut h, &w);
    let colors = fill_colors(&rend);
    assert!(colors.contains(&LIGHT.git_diff_add_bg));
    assert!(colors.contains(&LIGHT.git_diff_del_bg));
    assert!(colors.contains(&LIGHT.git_diff_hunk_bg));
}

#[test]
fn gx22_show_diff_reuses_and_updates_existing_diff_tab() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let src_id = h.state.tabs.active_id().unwrap();

    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    let diff_id = h.state.tabs.active_id().unwrap();
    let count_before = h.state.tabs.len();

    // 元タブに戻ってから再実行 → 同一差分タブを更新して再利用する
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_UPDATED)));
    h.dispatch(Command::TabActivate(src_id.0), &w);
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active_id() == Some(diff_id) && active_text(h).contains("+updated1")
    });
    assert_eq!(h.state.tabs.len(), count_before);
    assert_eq!(h.probe_git().unwrap().diff_hunk_count, 1);

    // 差分タブ上で再実行しても同じ差分タブを再取得・更新する
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| h.probe_git().unwrap().diff_hunk_count == 2);
    assert_eq!(h.state.tabs.active_id(), Some(diff_id));
    assert_eq!(h.state.tabs.len(), count_before);
}

#[test]
fn gx23_next_prev_change_on_diff_tab_jumps_between_hunks_and_wraps() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    // UNIFIED_TWO_HUNKS の @@ 行は 0 始まりで 4 行目と 9 行目
    assert_eq!(active_line(&h), 0);
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(active_line(&h), 4);
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(active_line(&h), 9);
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(active_line(&h), 4, "末尾から先頭へ循環");
    h.dispatch(Command::GitPrevChange, &w);
    assert_eq!(active_line(&h), 9, "先頭から末尾へ循環");
    h.dispatch(Command::GitPrevChange, &w);
    assert_eq!(active_line(&h), 4);

    // ハンクが 0 件の差分タブでは I-402
    r.set_unified_diff(
        "a.rs",
        Ok(GitOutput::ok(
            "diff --git a/a.rs b/a.rs\nold mode 100644\nnew mode 100755\n",
        )),
    );
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| h.probe_git().unwrap().diff_hunk_count == 0);
    h.dispatch(Command::GitNextChange, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I402));
}

#[test]
fn gx24_diff_tab_blocks_save_save_as_and_editing_and_closes_without_confirm() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    let diff_id = h.state.tabs.active_id().unwrap();

    let ctx = h.ctx();
    assert!(ctx.active_is_diff);
    assert!(!Command::FileSave.is_enabled(&ctx));
    assert!(!Command::FileSaveAs.is_enabled(&ctx));

    w.dialogs.borrow_mut().clear();
    h.dispatch(Command::FileSave, &w);
    h.dispatch(Command::FileSaveAs, &w);
    h.dispatch(Command::TabSaveId(diff_id.0), &w);
    h.dispatch(Command::TabSaveAsId(diff_id.0), &w);
    assert!(w.dialogs.borrow().is_empty());
    assert!(fs.writes().is_empty());

    // 仮想差分タブへの文字入力は I-006 で拒否される
    h.char_input(&w, "x");
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I006));

    // 未保存確認なしで即座に閉じられる
    h.dispatch(Command::TabClose, &w);
    assert!(h.state.tabs.get(diff_id).is_none());
    assert!(w.dialogs.borrow().is_empty());
}

#[test]
fn gx25_show_diff_on_dirty_source_opens_diff_and_shows_i406() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    h.state.shell.set_focus(Area::Editor);
    h.char_input(&w, "Z");
    assert!(h.state.tabs.active().unwrap().is_dirty());

    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I406));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I406_TEXT));
}

#[test]
fn gx26_show_diff_notices_for_clean_binary_untracked_non_repo_and_disabled() {
    // 変更なし・未追跡・バイナリ・タイムアウト
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/u.rs", "u\n");
    fs.put("C:/ws/clean.rs", "c\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // クリーン → I-405
    open_file(&mut h, &w, "C:/ws/clean.rs");
    h.dispatch(Command::GitShowDiff, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I405));

    // 未追跡 → I-413
    open_file(&mut h, &w, "C:/ws/u.rs");
    h.dispatch(Command::GitShowDiff, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I413));

    // バイナリ → I-407
    open_file(&mut h, &w, "C:/ws/a.rs");
    r.set_unified_diff(
        "a.rs",
        Ok(GitOutput::ok("Binary files a/a.rs and b/a.rs differ\n")),
    );
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.shell.notice_id() == Some(messages::NOTICE_I407)
    });
    assert!(!h.state.tabs.active().unwrap().is_diff_view());

    // タイムアウト → I-412
    r.set_unified_diff("a.rs", Err(GitError::TimedOut));
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.shell.notice_id() == Some(messages::NOTICE_I412)
    });

    // 非 Git → I-404
    let r2 = FakeGitRunner::new();
    let (mut h2, w2, fs2) = handler_with(&r2);
    fs2.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h2, &w2, WS);
    wait(&mut h2, &w2, |_| r2.call_count() >= 1);
    for _ in 0..10 {
        h2.notified(&w2);
        std::thread::sleep(Duration::from_millis(1));
    }
    open_file(&mut h2, &w2, "C:/ws/a.rs");
    h2.dispatch(Command::GitShowDiff, &w2);
    assert_eq!(h2.state.shell.notice_id(), Some(messages::NOTICE_I404));

    // git.status = false → I-403（呼び出し 0）
    let r3 = FakeGitRunner::new();
    repo_ok(&r3);
    let (mut h3, w3, fs3) = handler_with(&r3);
    h3.state.settings.git_status = false;
    fs3.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h3, &w3, WS);
    open_file(&mut h3, &w3, "C:/ws/a.rs");
    h3.dispatch(Command::GitShowDiff, &w3);
    assert_eq!(h3.state.shell.notice_id(), Some(messages::NOTICE_I403));
    assert_eq!(r3.call_count(), 0);
}

#[test]
fn gx27_workspace_switch_closes_all_diff_tabs() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws2/b.rs", "b\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    assert!(h.state.tabs.iter().any(Tab::is_diff_view));

    open_test_workspace(&mut h, &w, WS2);
    assert!(
        h.state.tabs.iter().all(|t| !t.is_diff_view()),
        "前ワークスペースの差分タブはすべて自動クローズされる"
    );
    assert!(!h.probe_git().unwrap().active_is_diff);
}

// ---- US2：コンフリクト強調と移動 ----

#[test]
fn gx28_conflict_highlighting_and_navigation_2way_and_diff3() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/c.rs", CONFLICT_TWO_BLOCKS);
    fs.put("C:/ws/clean.rs", "ok\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    open_file(&mut h, &w, "C:/ws/c.rs");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 2);

    // 描画に 4 種（マーカー／現在／ベース／取り込み）のコンフリクト背景が含まれる
    let rend = paint_full(&mut h, &w);
    let colors = fill_colors(&rend);
    assert!(colors.contains(&LIGHT.git_conflict_marker_bg));
    assert!(colors.contains(&LIGHT.git_conflict_current_bg));
    assert!(colors.contains(&LIGHT.git_conflict_base_bg));
    assert!(colors.contains(&LIGHT.git_conflict_incoming_bg));

    // Alt+F7 / Shift+Alt+F7 で 1 行目・7 行目を循環移動
    assert_eq!(active_line(&h), 0);
    h.dispatch(Command::GitNextConflict, &w);
    assert_eq!(active_line(&h), 1);
    h.dispatch(Command::GitNextConflict, &w);
    assert_eq!(active_line(&h), 7);
    h.dispatch(Command::GitNextConflict, &w);
    assert_eq!(active_line(&h), 1, "循環して先頭へ");
    h.dispatch(Command::GitPrevConflict, &w);
    assert_eq!(active_line(&h), 7, "循環して末尾へ");

    // コンフリクト 0 件ファイル → I-408
    open_file(&mut h, &w, "C:/ws/clean.rs");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 0);
    h.dispatch(Command::GitNextConflict, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I408));

    // git.status = false → I-403
    h.state.settings.git_status = false;
    h.on_workspace_changed(&w);
    h.dispatch(Command::GitNextConflict, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I403));
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 0);
}

#[test]
fn gx29_conflict_cache_fast_skips_normal_typing_and_syncs_on_save_and_undo() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/plain.rs", "hello\nworld\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    open_file(&mut h, &w, "C:/ws/plain.rs");
    let scans_after_open = h.state.git.conflict_scans();
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 0);

    // 通常文字の連続入力は O(1) 早期スキップで全走査しない
    h.state.shell.set_focus(Area::Editor);
    h.char_input(&w, "a");
    h.char_input(&w, "b");
    h.char_input(&w, "c");
    assert_eq!(
        h.state.git.conflict_scans(),
        scans_after_open,
        "コンフリクトなしファイルへの通常入力は全走査をスキップする"
    );

    // コンフリクト付きファイルを保存してもコンフリクトキャッシュが維持される
    fs.put("C:/ws/c.rs", CONFLICT_TWO_BLOCKS);
    open_file(&mut h, &w, "C:/ws/c.rs");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 2);
    h.dispatch(Command::FileSave, &w);
    wait(&mut h, &w, |h| !h.state.flow.is_saving());
    assert_eq!(
        h.probe_git().unwrap().active_conflict_count,
        2,
        "保存後もコンフリクト強調が消えない"
    );
}

// ---- US3：コンフリクト簡易解決 ----

#[test]
fn gx30_accept_current_incoming_both_and_undo_redo_restore_highlight() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/c.rs", CONFLICT_TWO_BLOCKS);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/c.rs");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 2);

    // 1 つ目（2-way）で「現在を採用」
    goto_line(&mut h, &w, 2);
    h.dispatch(Command::GitAcceptCurrent, &w);
    assert!(active_text(&h).starts_with("top\nours1\nmid\n"));
    assert!(h.state.tabs.active().unwrap().is_dirty());
    assert!(fs.writes().is_empty(), "自動保存はしない");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 1);

    // Ctrl+Z 1 回でコンフリクトマーカーと強調が即座に復活
    h.dispatch(Command::EditUndo, &w);
    assert_eq!(active_text(&h), CONFLICT_TWO_BLOCKS);
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 2);
    assert!(!h.state.tabs.active().unwrap().is_dirty());

    // Ctrl+Y（Redo）で再び解決・強調消滅
    h.dispatch(Command::EditRedo, &w);
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 1);
    assert!(h.state.tabs.active().unwrap().is_dirty());

    // 2 つ目（diff3）で「両方採用」（ベース行は除外される）
    h.dispatch(Command::GitNextConflict, &w);
    h.dispatch(Command::GitAcceptBoth, &w);
    let resolved = active_text(&h);
    assert_eq!(resolved, "top\nours1\nmid\nours2\ntheirs2\nbot\n");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 0);
    assert!(fs.writes().is_empty(), "自動保存はしない");

    // 取り込む変更を採用
    h.dispatch(Command::EditUndo, &w);
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 1);
    h.dispatch(Command::GitNextConflict, &w);
    h.dispatch(Command::GitAcceptIncoming, &w);
    assert_eq!(active_text(&h), "top\nours1\nmid\ntheirs2\nbot\n");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 0);
}

#[test]
fn gx31_conflict_resolution_preserves_crlf() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    let crlf = "top\r\n<<<<<<< HEAD\r\nours\r\n=======\r\ntheirs\r\n>>>>>>> feat\r\nbot\r\n";
    fs.put("C:/ws/crlf.rs", crlf);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/crlf.rs");

    goto_line(&mut h, &w, 2);
    h.dispatch(Command::GitAcceptBoth, &w);
    assert_eq!(active_text(&h), "top\r\nours\r\ntheirs\r\nbot\r\n");
    assert_eq!(h.probe_git().unwrap().active_conflict_count, 0);
}

#[test]
fn gx32_conflict_resolution_guards_outside_readonly_diff_and_disabled() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/c.rs", CONFLICT_TWO_BLOCKS);
    fs.put("C:/ws/ro.rs", CONFLICT_TWO_BLOCKS);
    fs.set_readonly(Path::new("C:/ws/ro.rs"), true);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // 範囲外 → I-409
    open_file(&mut h, &w, "C:/ws/c.rs");
    goto_line(&mut h, &w, 0);
    h.dispatch(Command::GitAcceptCurrent, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I409));
    assert_eq!(active_text(&h), CONFLICT_TWO_BLOCKS);

    // 読み取り専用ファイル → I-006
    open_file(&mut h, &w, "C:/ws/ro.rs");
    goto_line(&mut h, &w, 2);
    h.dispatch(Command::GitAcceptIncoming, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I006));
    assert_eq!(active_text(&h), CONFLICT_TWO_BLOCKS);

    // 仮想差分タブ → I-006
    open_file(&mut h, &w, "C:/ws/a.rs");
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    h.dispatch(Command::GitAcceptBoth, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I006));

    // git.status = false → I-403
    h.state.settings.git_status = false;
    h.on_workspace_changed(&w);
    h.dispatch(Command::GitAcceptCurrent, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I403));
}

// ---- US4：確認付き変更破棄 ----

#[test]
fn gx33_discard_shows_c011_and_cancel_leaves_file_untouched() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", "modified\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    h.state.shell.set_focus(Area::Editor);
    h.char_input(&w, "!");
    assert!(h.state.tabs.active().unwrap().is_dirty());
    w.dialogs.borrow_mut().clear();

    h.dispatch(Command::GitDiscardFile, &w);
    assert_eq!(h.probe_doc().unwrap().dialog, Some("C-011"));
    let req = w.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_DISCARD_CONFIRM_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert_eq!(spec.default, messages::BTN_CANCEL);
        assert!(spec.content.contains(messages::C011_SUB_DIRTY));
    } else {
        panic!("expected Task dialog");
    }

    // キャンセル → Git 破棄は呼ばれない
    h.dialog_done(
        &w,
        messages::GIT_DISCARD_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_CANCEL),
    );
    assert!(h.probe_doc().unwrap().dialog.is_none());
    assert!(
        r.calls()
            .iter()
            .all(|(_, op)| !matches!(op, GitOp::DiscardFile { .. }))
    );
    assert!(h.state.tabs.active().unwrap().is_dirty());
    assert_eq!(active_text(&h), "!modified\n");
}

#[test]
fn gx34_discard_confirm_reloads_suppresses_watch_conflict_closes_diff_and_refreshes() {
    let gate = Arc::new(AtomicBool::new(false));
    let gate_w = Arc::clone(&gate);
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));

    let (h, w, fs) = handler_with(&r);
    let (mut h, slot) = with_test_watcher(h);
    let fs_hook = Arc::clone(&fs);
    let r_hook = r.clone();
    r.set_discard_hook(move |_cwd, repo_rel| {
        assert_eq!(repo_rel, "a.rs");
        fs_hook.put("C:/ws/a.rs", "head_content\n");
        // HEAD に戻ったので a.rs はクリーンになる
        r_hook.set_status(Ok(GitOutput::ok(
            "# branch.oid 0123456789abcdef\0# branch.head main\0? u.rs\0",
        )));
        while !gate_w.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    fs.put("C:/ws/a.rs", "modified_on_disk\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let a_id = h.state.tabs.active_id().unwrap();

    // 差分タブを開いておく（破棄完了時に自動クローズされることを検証）
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    let diff_id = h.state.tabs.active_id().unwrap();

    // 元タブに戻して未保存編集を行う
    h.dispatch(Command::TabActivate(a_id.0), &w);
    h.state.shell.set_focus(Area::Editor);
    h.char_input(&w, "X");
    assert!(h.state.tabs.get(a_id).unwrap().is_dirty());

    h.dispatch(Command::GitDiscardFile, &w);
    assert_eq!(h.probe_doc().unwrap().dialog, Some("C-011"));

    // 破棄を承認 → 実行中（is_discarding == true）に監視イベントが来ても競合バーを出さない
    h.dialog_done(
        &w,
        messages::GIT_DISCARD_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_GIT_DISCARD),
    );
    assert!(h.state.git.is_discarding(a_id));
    watcher_event(&mut h, &w, &slot, &["a.rs"], false);
    assert!(!h.state.tabs.get(a_id).unwrap().conflict);
    assert!(!h.probe_conflict_bar().unwrap().visible);

    // 破棄ワーカーを完了させる
    gate.store(true, Ordering::Relaxed);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().discard_completed_count == 1
    });

    // HEAD の内容が再読込され、未保存フラグ解除・競合バーなし・差分タブ自動クローズ・I-411
    let tab = h.state.tabs.get(a_id).unwrap();
    assert!(!tab.is_dirty());
    assert!(!tab.conflict);
    assert_eq!(
        tab.editor.buffer.text_range(0..tab.editor.buffer.len()),
        "head_content\n"
    );
    assert!(
        h.state.tabs.get(diff_id).is_none(),
        "破棄完了時に対応する差分タブが自動クローズされる"
    );
    assert!(!h.probe_conflict_bar().unwrap().visible);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I411));
    assert_eq!(
        h.state.shell.notice_text(),
        Some(messages::i411("a.rs").as_str())
    );

    // Git 状態が即時再取得されて dirty_count が 2 → 1 に更新される
    wait(&mut h, &w, |h| h.probe_git().unwrap().dirty_count == 1);
    assert!(h.state.git.hunks_for(a_id).is_empty());
}

#[test]
fn gx35_discard_failure_shows_e403_and_preserves_tab() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_discard_result("a.rs", Err(GitError::Failed(1)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", "modified\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    h.state.shell.set_focus(Area::Editor);
    h.char_input(&w, "X");
    h.dispatch(Command::GitDiscardFile, &w);
    h.dialog_done(
        &w,
        messages::GIT_DISCARD_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_GIT_DISCARD),
    );
    wait(&mut h, &w, |h| {
        h.probe_doc().unwrap().dialog == Some("E-403")
    });
    let req = w.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_DISCARD_ERROR_TAG);
    assert!(h.state.tabs.active().unwrap().is_dirty());
    assert_eq!(active_text(&h), "Xmodified\n");
    assert_eq!(h.probe_git().unwrap().discard_completed_count, 0);

    h.dialog_done(
        &w,
        messages::GIT_DISCARD_ERROR_TAG,
        DialogResult::Button(messages::BTN_OK),
    );
    assert!(h.probe_doc().unwrap().dialog.is_none());
}

#[test]
fn gx36_discard_non_eligible_targets_show_i410_i404_i403() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/u.rs", "u\n");
    fs.put("C:/ws/clean.rs", "c\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // 無題タブ → I-410
    h.dispatch(Command::FileNew, &w);
    h.dispatch(Command::GitDiscardFile, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I410));

    // 未追跡 → I-410
    open_file(&mut h, &w, "C:/ws/u.rs");
    h.dispatch(Command::GitDiscardFile, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I410));

    // クリーン → I-410
    open_file(&mut h, &w, "C:/ws/clean.rs");
    h.dispatch(Command::GitDiscardFile, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I410));

    // 仮想差分タブ → I-410
    open_file(&mut h, &w, "C:/ws/a.rs");
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    h.dispatch(Command::GitDiscardFile, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I410));

    // 非 Git → I-404
    let r2 = FakeGitRunner::new();
    let (mut h2, w2, fs2) = handler_with(&r2);
    fs2.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h2, &w2, WS);
    wait(&mut h2, &w2, |_| r2.call_count() >= 1);
    for _ in 0..10 {
        h2.notified(&w2);
        std::thread::sleep(Duration::from_millis(1));
    }
    open_file(&mut h2, &w2, "C:/ws/a.rs");
    h2.dispatch(Command::GitDiscardFile, &w2);
    assert_eq!(h2.state.shell.notice_id(), Some(messages::NOTICE_I404));

    // git.status = false → I-403
    h.state.settings.git_status = false;
    h.on_workspace_changed(&w);
    h.dispatch(Command::GitDiscardFile, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I403));
}

#[test]
fn gx37_terminal_only_window_ignores_all_unit22_commands() {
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
    for cmd in [
        Command::GitShowDiff,
        Command::GitNextConflict,
        Command::GitPrevConflict,
        Command::GitAcceptCurrent,
        Command::GitAcceptIncoming,
        Command::GitAcceptBoth,
        Command::GitDiscardFile,
    ] {
        h.dispatch(cmd, &w);
    }
    h.notified(&w);
    assert_eq!(r.call_count(), 0);
    assert!(w.dialogs.borrow().is_empty());
    assert!(h.state.shell.notice_id().is_none());
    let p = h.probe_git().unwrap();
    assert!(!p.enabled && !p.active_is_diff && p.active_conflict_count == 0);
}

// ---- 単位 #23（ソース管理パネル・ステージング・コミット・ブランチ切替：T014 / T017 / T020 / T024） ----

const STATUS_MM_AND_UNTRACKED: &str = concat!(
    "# branch.oid 0123456789abcdef\0",
    "# branch.head main\0",
    "1 MM N... 100644 100644 100644 1111111 2222222 a.rs\0",
    "? u.rs\0",
);

const STATUS_STAGED_ONLY: &str = concat!(
    "# branch.oid 0123456789abcdef\0",
    "# branch.head main\0",
    "1 M. N... 100644 100644 100644 1111111 2222222 a.rs\0",
);

const STATUS_INITIAL_STAGED: &str = concat!(
    "# branch.oid (initial)\0",
    "# branch.head main\0",
    "1 A. N... 000000 100644 100644 0000000 2222222 a.rs\0",
);

const STATUS_WITH_CONFLICT: &str = concat!(
    "# branch.oid 0123456789abcdef\0",
    "# branch.head main\0",
    "u UU N... 100644 100644 100644 100644 1111111 2222222 3333333 c.rs\0",
    "1 MM N... 100644 100644 100644 1111111 2222222 a.rs\0",
    "? u.rs\0",
);

const UNIFIED_STAGED: &str = concat!(
    "diff --git a/a.rs b/a.rs\n",
    "--- a/a.rs\n",
    "+++ b/a.rs\n",
    "@@ -1,2 +1,2 @@\n",
    "-head_line\n",
    "+staged_line\n",
);

const UNIFIED_UNSTAGED: &str = concat!(
    "diff --git a/a.rs b/a.rs\n",
    "--- a/a.rs\n",
    "+++ b/a.rs\n",
    "@@ -1,2 +1,2 @@\n",
    "-staged_line\n",
    "+unstaged_line\n",
);

const BRANCHES_DEFAULT: &[u8] = b"*\tmain\n \tdev\n \tfeat/x\n";

fn git_err_output(exit_code: u32, msg: &str) -> Result<GitOutput, GitError> {
    Ok(GitOutput {
        exit_code,
        stdout: msg.as_bytes().to_vec(),
        truncated: false,
    })
}

/// ソース管理パネルの List フォーカス上で指定 `(section, ws_rel)` のエントリをキーボード移動で選択する。
fn sc_select_entry(h: &mut AppHandler, w: &FakeWindow, section: ChangeSection, ws_rel: &str) {
    // まず先頭へ移動（Home = 0x24）し、一致するまで Down（0x28）で送る。
    assert!(h.key_down(w, key(0x24, false, false)));
    for _ in 0..32 {
        let matched = h
            .state
            .source_control
            .as_ref()
            .and_then(|sc| sc.selected_entry())
            .is_some_and(|(_, e)| e.section == section && e.ws_rel == ws_rel);
        if matched {
            return;
        }
        assert!(h.key_down(w, key(0x28, false, false)));
    }
    panic!("entry ({section:?}, {ws_rel}) not found in SourceControlView");
}

fn drawn_texts(rend: &RecordingRenderer) -> Vec<String> {
    rend.ops
        .iter()
        .filter_map(|op| match op {
            ulide_platform::fake::DrawOp::DrawText { s, .. } => Some(s.clone()),
            _ => None,
        })
        .collect()
}

// ---- T014（US1：ソース管理パネル・差分表示・ワークスペース切替・専用ウィンドウ） ----

#[test]
fn gx38_unit23_startup_lazy_state_and_panel_toggle() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    let _ = paint_full(&mut h, &w);
    h.notified(&w);

    // 起動時は遅延未生成・外部実行 0
    assert!(h.state.source_control.is_none());
    assert!(h.state.branch_picker.is_none());
    let p0 = h.probe_git().unwrap();
    assert!(!p0.sidebar_sc);
    assert!(!p0.sc_focused);
    assert!(!p0.sc_input_focused);
    assert!(!p0.branch_picker_open);
    assert_eq!(p0.runner_calls, 0);
    assert_eq!(r.call_count(), 0);

    // リポジトリを開いてもパネルを開くまでは遅延未生成のまま
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    assert!(h.state.source_control.is_none());
    assert!(h.state.branch_picker.is_none());
    assert!(!h.probe_git().unwrap().sidebar_sc);

    // ViewSourceControl で遅延生成してフォーカス
    h.dispatch(Command::ViewSourceControl, &w);
    assert!(h.state.source_control.is_some());
    assert_eq!(h.state.shell.focus(), Area::Tree);
    let p1 = h.probe_git().unwrap();
    assert!(p1.sidebar_sc);
    assert!(p1.sc_focused);
    assert!(!p1.sc_input_focused);
    let _ = paint_full(&mut h, &w);

    // ViewExplorer でファイルツリーへ戻す
    h.dispatch(Command::ViewExplorer, &w);
    assert_eq!(h.state.shell.focus(), Area::Tree);
    let p2 = h.probe_git().unwrap();
    assert!(!p2.sidebar_sc);
    assert!(!p2.sc_focused);

    // ターミナル専用ウィンドウでは ViewSourceControl / GitSwitchBranch ほか単位 #23 コマンドをすべて無視
    let r_term = FakeGitRunner::new();
    repo_ok(&r_term);
    let fs_term = Arc::new(FakeFs::new());
    let mut ht = AppHandler::new(
        &LIGHT,
        fs_term.clone(),
        Arc::new(FakePaths::new()),
        Arc::new(FakeRecycle::new(fs_term)),
    )
    .with_git_runner(Arc::new(r_term.clone()))
    .with_terminal_window(PathBuf::from(WS));
    let wt = FakeWindow::default();
    for cmd in [
        Command::ViewSourceControl,
        Command::ViewExplorer,
        Command::GitCommit,
        Command::GitStageFile,
        Command::GitUnstageFile,
        Command::GitStageAll,
        Command::GitUnstageAll,
        Command::GitSwitchBranch,
    ] {
        ht.dispatch(cmd, &wt);
    }
    ht.notified(&wt);
    assert_eq!(r_term.call_count(), 0);
    assert!(ht.state.source_control.is_none());
    assert!(ht.state.branch_picker.is_none());
    assert!(wt.dialogs.borrow().is_empty());
    assert!(ht.state.shell.notice_id().is_none());
    let pt = ht.probe_git().unwrap();
    assert!(!pt.enabled && !pt.sidebar_sc && !pt.branch_picker_open);
}

#[test]
fn gx39_sc_panel_non_repo_and_disabled_show_guidance_without_dialog() {
    // 非 Git ワークスペース → 案内表示（エラーダイアログなし）
    let r = FakeGitRunner::new(); // rev-parse は既定で終了コード 128
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait(&mut h, &w, |_| r.call_count() >= 1);
    for _ in 0..20 {
        h.notified(&w);
        std::thread::sleep(Duration::from_millis(2));
    }
    h.dispatch(Command::ViewSourceControl, &w);
    assert_eq!(
        h.state.source_control.as_ref().unwrap().empty_state(),
        ScEmptyState::NotARepo
    );
    assert!(only_pick_dialog(&w));
    assert!(h.state.shell.notice_id().is_none());
    let rend = paint_full(&mut h, &w);
    assert!(
        drawn_texts(&rend)
            .iter()
            .any(|s| s.contains(messages::SC_EMPTY_NOT_REPO))
    );

    // git.status = false → 案内表示（Git 実行 0・エラーダイアログなし）
    let r2 = FakeGitRunner::new();
    repo_ok(&r2);
    let (mut h2, w2, fs2) = handler_with(&r2);
    h2.state.settings.git_status = false;
    fs2.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h2, &w2, WS);
    h2.dispatch(Command::ViewSourceControl, &w2);
    assert_eq!(r2.call_count(), 0);
    assert_eq!(
        h2.state.source_control.as_ref().unwrap().empty_state(),
        ScEmptyState::Disabled
    );
    assert!(only_pick_dialog(&w2));
    assert!(h2.state.shell.notice_id().is_none());
    let rend2 = paint_full(&mut h2, &w2);
    assert!(
        drawn_texts(&rend2)
            .iter()
            .any(|s| s.contains(messages::SC_EMPTY_DISABLED))
    );
}

#[test]
fn gx40_sc_mm_file_opens_coexisting_staged_and_unstaged_diffs_and_o_opens_real_file() {
    let r = FakeGitRunner::new();
    r.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r.set_status(Ok(GitOutput::ok(STATUS_MM_AND_UNTRACKED)));
    r.set_unified_staged_diff("a.rs", Ok(GitOutput::ok(UNIFIED_STAGED)));
    r.set_unified_unstaged_diff("a.rs", Ok(GitOutput::ok(UNIFIED_UNSTAGED)));

    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/u.rs", "untracked\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    let p = h.probe_git().unwrap();
    assert_eq!(p.staged_count, 1);
    assert_eq!(p.unstaged_count, 2);

    // 1. Staged セクションの a.rs を Enter → DiffScope::Staged 差分タブ
    h.dispatch(Command::ViewSourceControl, &w);
    sc_select_entry(&mut h, &w, ChangeSection::Staged, "a.rs");
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(|t| {
            t.diff_view
                .as_ref()
                .is_some_and(|d| d.scope == DiffScope::Staged)
        })
    });
    let staged_id = h.state.tabs.active_id().unwrap();
    assert_eq!(
        h.state.tabs.get(staged_id).unwrap().display().name,
        "a.rs（ステージ差分）"
    );
    assert!(active_text(&h).contains("+staged_line"));
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::DiffUnifiedStaged {
            repo_rel: "a.rs".to_owned()
        }));

    // 2. Unstaged セクションの a.rs を Enter → DiffScope::Unstaged 差分タブ（Staged と共存）
    h.dispatch(Command::ViewSourceControl, &w);
    sc_select_entry(&mut h, &w, ChangeSection::Unstaged, "a.rs");
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(|t| {
            t.diff_view
                .as_ref()
                .is_some_and(|d| d.scope == DiffScope::Unstaged)
        })
    });
    let unstaged_id = h.state.tabs.active_id().unwrap();
    assert_ne!(staged_id, unstaged_id);
    assert_eq!(
        h.state.tabs.get(unstaged_id).unwrap().display().name,
        "a.rs（作業差分）"
    );
    assert!(active_text(&h).contains("+unstaged_line"));
    assert!(
        h.state.tabs.get(staged_id).is_some(),
        "両方の差分タブが共存"
    );
    assert!(h.state.tabs.get(unstaged_id).is_some());
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::DiffUnifiedUnstaged {
            repo_rel: "a.rs".to_owned()
        }));

    // 3. パネルで `O` キー → 元ファイル a.rs を通常タブで開く
    h.dispatch(Command::ViewSourceControl, &w);
    sc_select_entry(&mut h, &w, ChangeSection::Unstaged, "a.rs");
    assert!(h.key_down(&w, key(0x4F, false, false)));
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(|t| {
            !t.is_diff_view() && t.path.as_deref() == Some(Path::new("C:/ws/a.rs"))
        })
    });
    assert_eq!(active_text(&h), A_TEXT);
}

#[test]
fn gx41_workspace_switch_clears_commit_input_closes_branch_picker_and_resets_sc() {
    let gate = Arc::new(AtomicBool::new(true));
    let r = gated_runner(gate.clone());
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws2/b.rs", "b\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // コミット入力欄へ文字を入力し、ブランチ切替オーバーレイも開いておく
    h.dispatch(Command::GitCommit, &w);
    h.char_input(&w, "wip message");
    assert_eq!(h.probe_git().unwrap().commit_chars, 11);

    h.dispatch(Command::GitSwitchBranch, &w);
    assert!(h.state.branch_picker.is_some());
    assert!(h.probe_git().unwrap().branch_picker_open);

    // 新しいワークスペースへ切り替え（取得完了前はゲートで止めて直後状態を検証）
    gate.store(false, Ordering::Relaxed);
    open_test_workspace(&mut h, &w, WS2);

    assert!(h.state.branch_picker.is_none());
    let p_mid = h.probe_git().unwrap();
    assert!(!p_mid.branch_picker_open);
    assert_eq!(p_mid.commit_chars, 0);
    assert_eq!(h.state.source_control.as_ref().unwrap().commit_text(), "");
    assert_eq!(p_mid.staged_count, 0);
    assert_eq!(p_mid.unstaged_count, 0);

    // 新ワークスペースの取得完了後は dev ブランチを反映
    gate.store(true, Ordering::Relaxed);
    wait(&mut h, &w, |h| h.probe_git().unwrap().branch == "dev");
    assert_eq!(h.probe_git().unwrap().commit_chars, 0);
}

// ---- T017（US2：ステージング・アンステージ・一括操作・排他・エラー・パネル変更破棄） ----

#[test]
fn gx42_stage_and_unstage_single_file_via_panel_and_menu_including_initial_commit() {
    // 1. 通常リポジトリ：パネル Space キーと [Git] メニューのステージ／アンステージ
    let r = FakeGitRunner::new();
    repo_ok(&r);
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/u.rs", "u\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // パネル Space で未ステージ a.rs をステージ
    h.dispatch(Command::ViewSourceControl, &w);
    sc_select_entry(&mut h, &w, ChangeSection::Unstaged, "a.rs");
    r.set_status(Ok(GitOutput::ok(STATUS_STAGED_ONLY)));
    assert!(h.key_down(&w, key(0x20, false, false)));
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stage_ops_completed == 1 && h.probe_git().unwrap().staged_count == 1
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::StageFile {
            repo_rel: "a.rs".to_owned()
        }));

    // パネル Space でステージ済み a.rs をアンステージ（initial = false）
    sc_select_entry(&mut h, &w, ChangeSection::Staged, "a.rs");
    r.set_status(Ok(GitOutput::ok(STATUS_A_MODIFIED)));
    assert!(h.key_down(&w, key(0x20, false, false)));
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stage_ops_completed == 2 && h.probe_git().unwrap().staged_count == 0
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::UnstageFile {
            repo_rel: "a.rs".to_owned(),
            initial: false,
        }));

    // [Git] メニュー（GitStageFile / GitUnstageFile）でアクティブタブを操作
    open_file(&mut h, &w, "C:/ws/a.rs");
    r.clear_calls();
    r.set_status(Ok(GitOutput::ok(STATUS_STAGED_ONLY)));
    h.dispatch(Command::GitStageFile, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stage_ops_completed == 3 && h.probe_git().unwrap().staged_count == 1
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::StageFile {
            repo_rel: "a.rs".to_owned()
        }));

    r.clear_calls();
    r.set_status(Ok(GitOutput::ok(STATUS_A_MODIFIED)));
    h.dispatch(Command::GitUnstageFile, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stage_ops_completed == 4 && h.probe_git().unwrap().staged_count == 0
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::UnstageFile {
            repo_rel: "a.rs".to_owned(),
            initial: false,
        }));

    // 2. 初期コミット前リポジトリ（initial: true）のアンステージ（パネル・メニュー双方）
    let r2 = FakeGitRunner::new();
    r2.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r2.set_status(Ok(GitOutput::ok(STATUS_INITIAL_STAGED)));
    let (mut h2, w2, fs2) = handler_with(&r2);
    fs2.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h2, &w2, WS);
    wait_git_idle(&mut h2, &w2);
    assert!(h2.probe_git().unwrap().initial);
    assert_eq!(h2.probe_git().unwrap().staged_count, 1);

    h2.dispatch(Command::ViewSourceControl, &w2);
    sc_select_entry(&mut h2, &w2, ChangeSection::Staged, "a.rs");
    assert!(h2.key_down(&w2, key(0x20, false, false)));
    wait(&mut h2, &w2, |h| {
        h.probe_git().unwrap().stage_ops_completed == 1
    });
    assert!(r2.calls().iter().any(|(_, op)| *op
        == GitOp::UnstageFile {
            repo_rel: "a.rs".to_owned(),
            initial: true,
        }));

    // メニューからも initial: true で呼ばれる
    open_file(&mut h2, &w2, "C:/ws/a.rs");
    r2.clear_calls();
    h2.dispatch(Command::GitUnstageFile, &w2);
    wait(&mut h2, &w2, |h| {
        h.probe_git().unwrap().stage_ops_completed == 2
    });
    assert!(r2.calls().iter().any(|(_, op)| *op
        == GitOp::UnstageFile {
            repo_rel: "a.rs".to_owned(),
            initial: true,
        }));
}

#[test]
fn gx43_stage_all_and_unstage_all_respect_subfolder_prefix_and_empty_i422() {
    let r = FakeGitRunner::new();
    r.set_rev_parse(Ok(GitOutput::ok(b"C:/repo\n.git\nsub/\n")));
    r.set_status(Ok(GitOutput::ok(concat!(
        "# branch.oid 0123456789abcdef\0",
        "# branch.head main\0",
        "1 .M N... 100644 100644 100644 1111111 2222222 sub/a.rs\0",
    ))));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/repo/sub/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, "C:/repo/sub");
    wait_git_idle(&mut h, &w);
    assert_eq!(h.probe_git().unwrap().staged_count, 0);
    assert_eq!(h.probe_git().unwrap().unstaged_count, 1);

    // ステージ対象なし → UnstageAll は I-422（外部実行なし）
    r.clear_calls();
    h.dispatch(Command::GitUnstageAll, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I422));
    assert_eq!(r.call_count(), 0);

    // StageAll は ws_prefix ("sub") スコープで発行される
    r.set_status(Ok(GitOutput::ok(concat!(
        "# branch.oid 0123456789abcdef\0",
        "# branch.head main\0",
        "1 M. N... 100644 100644 100644 1111111 2222222 sub/a.rs\0",
    ))));
    h.dispatch(Command::GitStageAll, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stage_ops_completed == 1
            && h.probe_git().unwrap().staged_count == 1
            && h.probe_git().unwrap().unstaged_count == 0
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::StageAll {
            scope_rel: Some("sub".to_owned())
        }));

    // 未ステージ・競合 0 件 → StageAll は I-422
    r.clear_calls();
    h.dispatch(Command::GitStageAll, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I422));
    assert_eq!(r.call_count(), 0);

    // UnstageAll は ws_prefix ("sub") スコープで発行される
    h.dispatch(Command::GitUnstageAll, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stage_ops_completed == 2
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::UnstageAll {
            scope_rel: Some("sub".to_owned()),
            initial: false,
        }));
}

#[test]
fn gx44_write_mutual_exclusion_i421_and_stage_error_e406() {
    let gate = Arc::new(AtomicBool::new(false));
    let gate_w = Arc::clone(&gate);
    let r = FakeGitRunner::with_handler(move |_cwd, op, _t, cancel| match op {
        GitOp::RevParse => Ok(GitOutput::ok(REPO_REV_PARSE)),
        GitOp::Status => Ok(GitOutput::ok(STATUS_MM_AND_UNTRACKED)),
        GitOp::StageAll { .. } => {
            while !gate_w.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    return Err(GitError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(GitOutput::ok(Vec::new()))
        }
        GitOp::UnstageAll { .. } => git_err_output(
            128,
            "fatal: Unable to create 'C:/ws/.git/index.lock': File exists.\n",
        ),
        _ => Ok(GitOutput::ok(Vec::new())),
    });

    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/u.rs", "u\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // 1. 書き込み実行中に別の書き込み操作を要求 → I-421 で排他され二重実行されない
    r.clear_calls();
    h.dispatch(Command::GitStageAll, &w);
    assert!(h.state.git.is_write_busy());
    h.dispatch(Command::GitUnstageAll, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I421));
    assert!(
        r.calls()
            .iter()
            .all(|(_, op)| !matches!(op, GitOp::UnstageAll { .. }))
    );

    // ゲート解放で最初の操作を完了
    gate.store(true, Ordering::Relaxed);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stage_ops_completed == 1 && !h.state.git.is_write_busy()
    });

    // 2. 書き込み失敗（index.lock）→ E-406 ダイアログ（GIT_STAGE_ERROR_TAG）
    h.dispatch(Command::GitUnstageAll, &w);
    wait(&mut h, &w, |h| {
        h.probe_doc().unwrap().dialog == Some("E-406")
    });
    let req = w.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_STAGE_ERROR_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert!(spec.content.contains(messages::GIT_ERR_INDEX_LOCKED));
    } else {
        panic!("expected Task dialog");
    }
    h.dialog_done(
        &w,
        messages::GIT_STAGE_ERROR_TAG,
        DialogResult::Button(messages::BTN_OK),
    );
    assert!(h.probe_doc().unwrap().dialog.is_none());
}

#[test]
fn gx45_panel_discard_tracked_cancel_and_approve_and_ineligible_i410() {
    let r = FakeGitRunner::new();
    r.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r.set_status(Ok(GitOutput::ok(STATUS_WITH_CONFLICT)));
    r.set_unified_staged_diff("a.rs", Ok(GitOutput::ok(UNIFIED_STAGED)));
    r.set_unified_unstaged_diff("a.rs", Ok(GitOutput::ok(UNIFIED_UNSTAGED)));

    let a_path = Path::new(WS).join("a.rs");
    let a_path_str = a_path.to_string_lossy().into_owned();
    let (mut h, w, fs) = handler_with(&r);
    let fs_hook = Arc::clone(&fs);
    let a_path_hook = a_path.clone();
    let r_hook = r.clone();
    r.set_discard_hook(move |_cwd, repo_rel| {
        assert_eq!(repo_rel, "a.rs");
        fs_hook.put(a_path_hook.clone(), "restored_from_index\n");
        r_hook.set_status(Ok(GitOutput::ok(concat!(
            "# branch.oid 0123456789abcdef\0",
            "# branch.head main\0",
            "1 M. N... 100644 100644 100644 1111111 2222222 a.rs\0",
            "u UU N... 100644 100644 100644 100644 1111111 2222222 3333333 c.rs\0",
            "? u.rs\0",
        ))));
    });

    fs.put(a_path.clone(), "modified_worktree\n");
    fs.put("C:/ws/c.rs", CONFLICT_TWO_BLOCKS);
    fs.put("C:/ws/u.rs", "untracked\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, &a_path_str);
    let a_id = h.state.tabs.active_id().unwrap();

    // a.rs のステージ差分・作業差分タブを両方開いておく（破棄完了時に両方閉じられる）
    h.dispatch(Command::ViewSourceControl, &w);
    sc_select_entry(&mut h, &w, ChangeSection::Staged, "a.rs");
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    let staged_diff_id = h.state.tabs.active_id().unwrap();

    h.dispatch(Command::ViewSourceControl, &w);
    sc_select_entry(&mut h, &w, ChangeSection::Unstaged, "a.rs");
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |h| {
        h.state
            .tabs
            .active()
            .is_some_and(|t| t.id != staged_diff_id && t.is_diff_view())
    });
    let unstaged_diff_id = h.state.tabs.active_id().unwrap();

    // 1. 競合・ステージ済み・未追跡の破棄 → ダイアログなしで I-410
    h.dispatch(Command::ViewSourceControl, &w);
    w.dialogs.borrow_mut().clear();
    for (sec, rel) in [
        (ChangeSection::Conflict, "c.rs"),
        (ChangeSection::Staged, "a.rs"),
        (ChangeSection::Unstaged, "u.rs"),
    ] {
        sc_select_entry(&mut h, &w, sec, rel);
        assert!(h.key_down(&w, key(0x2E, false, false)));
        assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I410));
        assert!(w.dialogs.borrow().is_empty());
    }

    // 2. 未ステージの追跡ファイル a.rs を Delete → C-011（既定キャンセル）→ キャンセルで無変更
    sc_select_entry(&mut h, &w, ChangeSection::Unstaged, "a.rs");
    assert!(h.key_down(&w, key(0x2E, false, false)));
    assert_eq!(h.probe_doc().unwrap().dialog, Some("C-011"));
    let req = w.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_DISCARD_CONFIRM_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert_eq!(spec.default, messages::BTN_CANCEL);
        assert!(spec.content.contains(messages::C011_SUB_WORKTREE));
    } else {
        panic!("expected Task dialog");
    }
    h.dialog_done(
        &w,
        messages::GIT_DISCARD_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_CANCEL),
    );
    assert!(r.calls().iter().all(|(_, op)| !matches!(
        op,
        GitOp::DiscardFile { .. } | GitOp::DiscardWorktree { .. }
    )));
    assert!(h.state.tabs.get(staged_diff_id).is_some());
    assert!(h.state.tabs.get(unstaged_diff_id).is_some());

    // 3. 再度 Delete → 承認で DiscardWorktree（checkout --）実行・インデックス復元・ステージ済み保持・両差分タブ自動クローズ・I-411
    sc_select_entry(&mut h, &w, ChangeSection::Unstaged, "a.rs");
    assert!(h.key_down(&w, key(0x2E, false, false)));
    h.dialog_done(
        &w,
        messages::GIT_DISCARD_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_GIT_DISCARD),
    );
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().discard_completed_count == 1
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::DiscardWorktree {
            repo_rel: "a.rs".to_owned()
        }));
    assert!(
        r.calls()
            .iter()
            .all(|(_, op)| !matches!(op, GitOp::DiscardFile { .. }))
    );
    let a_tab = h.state.tabs.get(a_id).unwrap();
    assert_eq!(
        a_tab.editor.buffer.text_range(0..a_tab.editor.buffer.len()),
        "restored_from_index\n"
    );
    assert!(h.state.tabs.get(staged_diff_id).is_none());
    assert!(h.state.tabs.get(unstaged_diff_id).is_none());
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I411));
    wait(&mut h, &w, |h| {
        let p = h.probe_git().unwrap();
        p.staged_count == 1 && p.unstaged_count == 1
    });
}

// ---- T020（US3：コミット入力・事前検証・成功・失敗保持） ----

#[test]
fn gx46_commit_command_focuses_input_and_ctrl_enter_commits_and_clears() {
    let r = FakeGitRunner::new();
    r.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r.set_status(Ok(GitOutput::ok(STATUS_STAGED_ONLY)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    assert_eq!(h.probe_git().unwrap().staged_count, 1);

    // GitCommit でパネルを開きコミット入力欄へフォーカス
    h.dispatch(Command::GitCommit, &w);
    let p_open = h.probe_git().unwrap();
    assert!(p_open.sidebar_sc);
    assert!(p_open.sc_focused);
    assert!(p_open.sc_input_focused);

    // メッセージ入力 → Ctrl+Enter でコミット発行
    h.char_input(&w, "feat: add panel");
    assert_eq!(h.probe_git().unwrap().commit_chars, 15);
    let refreshes_before = h.probe_git().unwrap().refreshes;
    r.set_status(Ok(GitOutput::ok(
        "# branch.oid fedcba9876543210\0# branch.head main\0",
    )));
    assert!(h.key_down(&w, key(0x0D, true, false)));

    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().commits_completed == 1
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::Commit {
            message: "feat: add panel".to_owned()
        }));
    assert_eq!(h.probe_git().unwrap().commit_chars, 0);
    assert_eq!(h.state.source_control.as_ref().unwrap().commit_text(), "");
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I417));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I417_TEXT));

    // コミット成功後に状態が自動再取得される
    wait(&mut h, &w, |h| {
        let p = h.probe_git().unwrap();
        p.refreshes > refreshes_before && p.staged_count == 0 && p.dirty_count == 0
    });
}

#[test]
fn gx47_commit_prevalidation_i414_i415_i416() {
    // 1. ステージ済みあり + 空／空白メッセージ → I-414
    let r1 = FakeGitRunner::new();
    r1.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r1.set_status(Ok(GitOutput::ok(STATUS_STAGED_ONLY)));
    let (mut h1, w1, fs1) = handler_with(&r1);
    fs1.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h1, &w1, WS);
    wait_git_idle(&mut h1, &w1);
    h1.dispatch(Command::GitCommit, &w1);
    r1.clear_calls();
    assert!(h1.key_down(&w1, key(0x0D, true, false)));
    assert_eq!(h1.state.shell.notice_id(), Some(messages::NOTICE_I414));
    assert_eq!(r1.call_count(), 0);

    // 2. ステージ 0 件 → I-415（入力メッセージは消さない）
    let r2 = FakeGitRunner::new();
    repo_ok(&r2);
    let (mut h2, w2, fs2) = handler_with(&r2);
    fs2.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h2, &w2, WS);
    wait_git_idle(&mut h2, &w2);
    h2.dispatch(Command::GitCommit, &w2);
    h2.char_input(&w2, "keep my message");
    r2.clear_calls();
    assert!(h2.key_down(&w2, key(0x0D, true, false)));
    assert_eq!(h2.state.shell.notice_id(), Some(messages::NOTICE_I415));
    assert_eq!(r2.call_count(), 0);
    assert_eq!(h2.probe_git().unwrap().commit_chars, 15);
    assert_eq!(
        h2.state.source_control.as_ref().unwrap().commit_text(),
        "keep my message"
    );

    // 3. 未解決コンフリクトあり → I-416（入力メッセージは消さない）
    let r3 = FakeGitRunner::new();
    r3.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r3.set_status(Ok(GitOutput::ok(STATUS_WITH_CONFLICT)));
    let (mut h3, w3, fs3) = handler_with(&r3);
    fs3.put("C:/ws/a.rs", A_TEXT);
    fs3.put("C:/ws/c.rs", CONFLICT_TWO_BLOCKS);
    open_test_workspace(&mut h3, &w3, WS);
    wait_git_idle(&mut h3, &w3);
    assert_eq!(h3.probe_git().unwrap().conflict_count, 1);
    h3.dispatch(Command::GitCommit, &w3);
    h3.char_input(&w3, "conflict msg");
    r3.clear_calls();
    assert!(h3.key_down(&w3, key(0x0D, true, false)));
    assert_eq!(h3.state.shell.notice_id(), Some(messages::NOTICE_I416));
    assert_eq!(r3.call_count(), 0);
    assert_eq!(
        h3.state.source_control.as_ref().unwrap().commit_text(),
        "conflict msg"
    );
}

#[test]
fn gx48_commit_identity_missing_shows_e404_and_preserves_message() {
    let r = FakeGitRunner::new();
    r.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r.set_status(Ok(GitOutput::ok(STATUS_STAGED_ONLY)));
    r.set_commit_result(git_err_output(
        128,
        "Author identity unknown\n*** Please tell me who you are.\n",
    ));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    h.dispatch(Command::GitCommit, &w);
    h.char_input(&w, "important commit msg");
    assert!(h.key_down(&w, key(0x0D, true, false)));

    wait(&mut h, &w, |h| {
        h.probe_doc().unwrap().dialog == Some("E-404")
    });
    let req = w.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_COMMIT_ERROR_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert!(spec.content.contains(messages::GIT_ERR_IDENTITY));
    } else {
        panic!("expected Task dialog");
    }
    assert_eq!(h.probe_git().unwrap().commits_completed, 0);
    assert_eq!(h.probe_git().unwrap().commit_chars, 20);
    assert_eq!(
        h.state.source_control.as_ref().unwrap().commit_text(),
        "important commit msg"
    );

    h.dialog_done(
        &w,
        messages::GIT_COMMIT_ERROR_TAG,
        DialogResult::Button(messages::BTN_OK),
    );
    assert!(h.probe_doc().unwrap().dialog.is_none());
    assert_eq!(
        h.state.source_control.as_ref().unwrap().commit_text(),
        "important commit msg"
    );
}

// ---- T024（US4：ブランチ切替・作成オーバーレイ・ステータスバークリック・エラー） ----

#[test]
fn gx49_branch_picker_opens_via_command_and_status_bar_click_and_current_branch_closes_silently() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_list_branches(Ok(GitOutput::ok(BRANCHES_DEFAULT)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // 1. Command::GitSwitchBranch で開き ListBranches で一覧反映
    h.dispatch(Command::GitSwitchBranch, &w);
    assert!(h.state.branch_picker.is_some());
    assert!(h.probe_git().unwrap().branch_picker_open);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_picker_count == 3
    });
    assert!(r.calls().iter().any(|(_, op)| *op == GitOp::ListBranches));

    // 2. 先頭の現在ブランチ（main）を確定 → SwitchBranch を発行せず静かに閉じる
    r.clear_calls();
    assert!(h.key_down(&w, key(0x0D, false, false)));
    assert!(h.state.branch_picker.is_none());
    assert!(!h.probe_git().unwrap().branch_picker_open);
    assert_eq!(r.call_count(), 0);
    assert!(h.state.shell.notice_id().is_none());

    // 3. ステータスバーの status_git_rect をクリックしても BranchPicker が開く
    let _ = paint_full(&mut h, &w);
    let (gx, gy, gw, gh) = h.probe_git().unwrap().status_git_rect;
    assert!(gw > 0.0 && gh > 0.0, "status_git_rect should be populated");
    h.mouse(
        &w,
        mouse_at(MouseKind::Down, gx + gw / 2.0, gy + gh / 2.0, 100),
    );
    assert!(h.state.branch_picker.is_some());
    assert!(h.probe_git().unwrap().branch_picker_open);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_picker_count == 3
    });
    assert!(h.key_down(&w, key(0x1B, false, false)));
    assert!(h.state.branch_picker.is_none());
}

#[test]
fn gx50_switch_branch_closes_all_diff_tabs_shows_i418_and_refreshes_status() {
    let r = FakeGitRunner::new();
    r.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r.set_status(Ok(GitOutput::ok(STATUS_MM_AND_UNTRACKED)));
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    r.set_unified_staged_diff("a.rs", Ok(GitOutput::ok(UNIFIED_STAGED)));
    r.set_list_branches(Ok(GitOutput::ok(BRANCHES_DEFAULT)));

    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let real_id = h.state.tabs.active_id().unwrap();

    // HEAD 差分と Staged 差分の 2 つの仮想差分タブを開いておく
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    h.dispatch(Command::ViewSourceControl, &w);
    sc_select_entry(&mut h, &w, ChangeSection::Staged, "a.rs");
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |h| {
        h.state.tabs.iter().filter(|t| t.is_diff_view()).count() == 2
    });

    // ブランチ切替オーバーレイを開いて dev（2 行目）へ切り替え
    h.dispatch(Command::GitSwitchBranch, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_picker_count == 3
    });
    let refreshes_before = h.probe_git().unwrap().refreshes;
    r.set_status(Ok(GitOutput::ok(
        "# branch.oid fedcba9876543210\0# branch.head dev\0",
    )));
    assert!(h.key_down(&w, key(0x28, false, false))); // Down -> dev
    assert!(h.key_down(&w, key(0x0D, false, false))); // Enter -> SwitchBranch("dev")

    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_switches_completed == 1
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::SwitchBranch {
            name: "dev".to_owned()
        }));
    assert!(
        h.state.tabs.iter().all(|t| !t.is_diff_view()),
        "ブランチ切替成功時に全仮想差分タブを自動クローズ"
    );
    assert!(h.state.tabs.get(real_id).is_some());
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I418));
    assert_eq!(
        h.state.shell.notice_text(),
        Some(messages::i418("dev").as_str())
    );
    wait(&mut h, &w, |h| {
        let p = h.probe_git().unwrap();
        p.refreshes > refreshes_before && p.branch == "dev"
    });
}

#[test]
fn gx51_create_branch_and_invalid_branch_name_validation() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_list_branches(Ok(GitOutput::ok(BRANCHES_DEFAULT)));
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // 1. 無効なブランチ名 → branch_picker_invalid == true・作成不可・Enter で発行されない
    h.dispatch(Command::GitSwitchBranch, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_picker_count == 3
    });
    r.clear_calls();
    h.char_input(&w, "bad..name");
    let p_inv = h.probe_git().unwrap();
    assert!(p_inv.branch_picker_invalid);
    assert!(!p_inv.branch_picker_can_create);
    assert!(h.key_down(&w, key(0x0D, false, false)));
    assert!(h.state.branch_picker.is_some());
    assert_eq!(r.call_count(), 0);
    assert!(h.key_down(&w, key(0x1B, false, false)));
    assert!(h.state.branch_picker.is_none());

    // 2. 有効な新規ブランチ名 → branch_picker_can_create == true・確定で CreateBranch と I-419
    h.dispatch(Command::GitSwitchBranch, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_picker_count == 3
    });
    h.char_input(&w, "feat/new-ui");
    let p_ok = h.probe_git().unwrap();
    assert!(!p_ok.branch_picker_invalid);
    assert!(p_ok.branch_picker_can_create);
    r.set_status(Ok(GitOutput::ok(
        "# branch.oid 0123456789abcdef\0# branch.head feat/new-ui\0",
    )));
    assert!(h.key_down(&w, key(0x0D, false, false)));

    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_switches_completed == 1
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::CreateBranch {
            name: "feat/new-ui".to_owned()
        }));
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I419));
    assert_eq!(
        h.state.shell.notice_text(),
        Some(messages::i419("feat/new-ui").as_str())
    );
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch == "feat/new-ui"
    });
}

#[test]
fn gx52_switch_branch_checkout_conflict_shows_e405_and_preserves_tabs() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    r.set_list_branches(Ok(GitOutput::ok(BRANCHES_DEFAULT)));
    r.set_switch_branch_result(
        "dev",
        git_err_output(
            1,
            "error: Your local changes to the following files would be overwritten by checkout:\n\ta.rs\n",
        ),
    );
    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    let a_id = h.state.tabs.active_id().unwrap();

    // 未保存編集と仮想差分タブを両方持った状態でブランチ切替に失敗させる
    h.state.shell.set_focus(Area::Editor);
    h.char_input(&w, "Z");
    assert!(h.state.tabs.get(a_id).unwrap().is_dirty());
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    let diff_id = h.state.tabs.active_id().unwrap();

    h.dispatch(Command::GitSwitchBranch, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().branch_picker_count == 3
    });
    assert!(h.key_down(&w, key(0x28, false, false))); // Down -> dev
    assert!(h.key_down(&w, key(0x0D, false, false))); // Enter

    wait(&mut h, &w, |h| {
        h.probe_doc().unwrap().dialog == Some("E-405")
    });
    let req = w.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_BRANCH_ERROR_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert!(spec.content.contains(messages::GIT_ERR_CHECKOUT_CONFLICT));
    } else {
        panic!("expected Task dialog");
    }

    // 失敗時は仮想差分タブも未保存編集も一切失われない
    assert_eq!(h.probe_git().unwrap().branch_switches_completed, 0);
    assert!(h.state.tabs.get(diff_id).is_some());
    let a_tab = h.state.tabs.get(a_id).unwrap();
    assert!(a_tab.is_dirty());
    assert!(
        a_tab
            .editor
            .buffer
            .text_range(0..a_tab.editor.buffer.len())
            .starts_with("Zl0\n")
    );

    h.dialog_done(
        &w,
        messages::GIT_BRANCH_ERROR_TAG,
        DialogResult::Button(messages::BTN_OK),
    );
    assert!(h.probe_doc().unwrap().dialog.is_none());
}

// ---- 単位 #24（リモート同期・Stash・ファイル履歴・Blame：T012 / T015 / T017 / T019） ----

const STATUS_DETACHED: &str = concat!(
    "# branch.oid 0123456789abcdef\0",
    "# branch.head (detached)\0",
    "1 .M N... 100644 100644 100644 1111111 2222222 a.rs\0",
);

const STATUS_INITIAL: &str = concat!(
    "# branch.oid (initial)\0",
    "# branch.head main\0",
    "? u.rs\0",
);

const STATUS_UNTRACKED_ONLY: &str = concat!(
    "# branch.oid 0123456789abcdef\0",
    "# branch.head main\0",
    "? u.rs\0",
);

const STASHES_TWO: &str = concat!(
    "stash@{0}\t2026-12-18 10:00:00 +0900\tWIP on main: first stash\n",
    "stash@{1}\t2026-12-17 09:30:00 +0900\tOn dev: second stash\n",
);

const OID_1: &str = "1111111111111111111111111111111111111111";
const OID_2: &str = "2222222222222222222222222222222222222222";
const OID_ZERO: &str = "0000000000000000000000000000000000000000";

const FILE_LOG_TWO: &str = concat!(
    "1111111111111111111111111111111111111111\t1111111\t2026-12-18\tAlice\tfeat: first commit\n",
    "2222222222222222222222222222222222222222\t2222222\t2026-12-17\tBob\tfix: older change\n",
);

const COMMIT_DIFF_SAMPLE: &str = concat!(
    "commit 1111111111111111111111111111111111111111\n",
    "--- a/a.rs\n",
    "+++ b/a.rs\n",
    "@@ -1,2 +1,3 @@\n",
    " l0\n",
    "+added_in_commit\n",
    " l1\n",
);

const BLAME_THREE_LINES: &str = concat!(
    "1111111111111111111111111111111111111111 1 1 1\n",
    "author Alice\n",
    "author-time 1766016000\n",
    "author-tz +0000\n",
    "filename a.rs\n",
    "\tl0\n",
    "0000000000000000000000000000000000000000 2 2 1\n",
    "author Not Committed Yet\n",
    "author-time 1766016000\n",
    "author-tz +0000\n",
    "filename a.rs\n",
    "\tl1 uncommitted\n",
    "2222222222222222222222222222222222222222 3 3 1\n",
    "author Bob\n",
    "author-time 1765929600\n",
    "author-tz +0000\n",
    "filename a.rs\n",
    "\tl2 committed\n",
);

fn is_remote_op(op: &GitOp) -> bool {
    matches!(op, GitOp::Fetch | GitOp::Pull | GitOp::Push)
}

#[test]
fn gx53_remote_sync_zero_unsolicited_calls_and_explicit_fetch_pull_push() {
    let fetch_gate = Arc::new(AtomicBool::new(false));
    let gate_clone = Arc::clone(&fetch_gate);
    let r = FakeGitRunner::with_handler(move |_cwd, op, _t, cancel| match op {
        GitOp::RevParse => Ok(GitOutput::ok(REPO_REV_PARSE)),
        GitOp::Status => Ok(GitOutput::ok(STATUS_A_MODIFIED)),
        GitOp::DiffHead { .. } => Ok(GitOutput::ok(DIFF_TWO_HUNKS)),
        GitOp::DiffUnifiedHead { .. } => Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)),
        GitOp::Fetch => {
            while !gate_clone.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    return Err(GitError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(GitOutput::ok(Vec::new()))
        }
        GitOp::Pull | GitOp::Push => Ok(GitOutput::ok(Vec::new())),
        _ => Ok(GitOutput::ok(Vec::new())),
    });

    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");
    for _ in 0..10 {
        h.notified(&w);
    }

    // 1. 起動・ワークスペース開・アイドル中にリモート操作は 0 回
    assert!(
        r.calls().iter().all(|(_, op)| !is_remote_op(op)),
        "unsolicited remote call detected: {:?}",
        r.calls()
    );
    assert_eq!(h.probe_git().unwrap().remote_ops_completed, 0);
    assert!(!h.probe_git().unwrap().remote_busy);

    // 仮想差分タブを開いておく（Fetch では閉じず、Pull では閉じる）
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    let diff_id = h.state.tabs.active_id().unwrap();

    // 2. Fetch 実行中: I-423 + remote_busy == true、同時 Push は I-421 で抑止
    let refreshes_before_fetch = h.probe_git().unwrap().refreshes;
    h.dispatch(Command::GitFetch, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I423));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I423_FETCHING));
    assert!(h.probe_git().unwrap().remote_busy);

    h.dispatch(Command::GitPush, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I421));
    assert!(r.calls().iter().all(|(_, op)| *op != GitOp::Push));

    fetch_gate.store(true, Ordering::Relaxed);
    wait(&mut h, &w, |h| {
        let p = h.probe_git().unwrap();
        p.remote_ops_completed == 1 && !p.remote_busy && p.refreshes > refreshes_before_fetch
    });
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I424));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I424_TEXT));
    assert!(
        h.state.tabs.get(diff_id).is_some(),
        "Fetch では差分タブを閉じない"
    );

    // 3. Pull 実行: I-423 → 完了で I-425、全仮想差分タブ自動クローズ、状態再取得
    let refreshes_before_pull = h.probe_git().unwrap().refreshes;
    h.dispatch(Command::GitPull, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I423));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I423_PULLING));
    wait(&mut h, &w, |h| {
        let p = h.probe_git().unwrap();
        p.remote_ops_completed == 2 && !p.remote_busy && p.refreshes > refreshes_before_pull
    });
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I425));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I425_TEXT));
    assert!(
        h.state.tabs.iter().all(|t| !t.is_diff_view()),
        "Pull 完了で全仮想差分タブを閉じる"
    );

    // 4. Push 実行: I-423 → 完了で I-426、状態再取得
    let refreshes_before_push = h.probe_git().unwrap().refreshes;
    h.dispatch(Command::GitPush, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I423));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I423_PUSHING));
    wait(&mut h, &w, |h| {
        let p = h.probe_git().unwrap();
        p.remote_ops_completed == 3 && !p.remote_busy && p.refreshes > refreshes_before_push
    });
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I426));
    assert_eq!(h.state.shell.notice_text(), Some(messages::I426_TEXT));
}

#[test]
fn gx54_remote_sync_preconditions_errors_and_sc_header_clicks() {
    // 1. Detached HEAD: Pull/Push → I-427（外部呼び出し 0）、Fetch は実行可能
    let r1 = FakeGitRunner::new();
    r1.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r1.set_status(Ok(GitOutput::ok(STATUS_DETACHED)));
    let (mut h1, w1, fs1) = handler_with(&r1);
    fs1.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h1, &w1, WS);
    wait_git_idle(&mut h1, &w1);
    r1.clear_calls();

    h1.dispatch(Command::GitPull, &w1);
    assert_eq!(h1.state.shell.notice_id(), Some(messages::NOTICE_I427));
    h1.dispatch(Command::GitPush, &w1);
    assert_eq!(h1.state.shell.notice_id(), Some(messages::NOTICE_I427));
    assert_eq!(r1.call_count(), 0);

    h1.dispatch(Command::GitFetch, &w1);
    wait(&mut h1, &w1, |h| {
        h.probe_git().unwrap().remote_ops_completed == 1
    });
    assert_eq!(h1.state.shell.notice_id(), Some(messages::NOTICE_I424));

    // 2. 初期コミット前（initial）: Push → I-428（外部呼び出し 0）
    let r2 = FakeGitRunner::new();
    r2.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r2.set_status(Ok(GitOutput::ok(STATUS_INITIAL)));
    let (mut h2, w2, fs2) = handler_with(&r2);
    fs2.put("C:/ws/u.rs", "u\n");
    open_test_workspace(&mut h2, &w2, WS);
    wait_git_idle(&mut h2, &w2);
    r2.clear_calls();

    h2.dispatch(Command::GitPush, &w2);
    assert_eq!(h2.state.shell.notice_id(), Some(messages::NOTICE_I428));
    assert_eq!(r2.call_count(), 0);

    // 3. Diverged Pull / Auth failed Push → E-407（GIT_REMOTE_ERROR_TAG）
    let r3 = FakeGitRunner::new();
    repo_ok(&r3);
    r3.set_pull_result(git_err_output(
        128,
        "fatal: Not possible to fast-forward, aborting.\n",
    ));
    r3.set_push_result(git_err_output(
        128,
        "fatal: Authentication failed for 'https://example.invalid/repo.git'\n",
    ));
    let (mut h3, w3, fs3) = handler_with(&r3);
    fs3.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h3, &w3, WS);
    wait_git_idle(&mut h3, &w3);

    h3.dispatch(Command::GitPull, &w3);
    wait(&mut h3, &w3, |h| {
        h.probe_doc().unwrap().dialog == Some("E-407")
    });
    let req = w3.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_REMOTE_ERROR_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert!(spec.main.contains("プル"), "{}", spec.main);
        assert!(spec.content.contains(messages::GIT_ERR_DIVERGED));
    } else {
        panic!("expected Task dialog");
    }
    h3.dialog_done(
        &w3,
        messages::GIT_REMOTE_ERROR_TAG,
        DialogResult::Button(messages::BTN_OK),
    );
    assert!(h3.probe_doc().unwrap().dialog.is_none());

    h3.dispatch(Command::GitPush, &w3);
    wait(&mut h3, &w3, |h| {
        h.probe_doc().unwrap().dialog == Some("E-407")
    });
    let req = w3.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_REMOTE_ERROR_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert!(spec.main.contains("プッシュ"), "{}", spec.main);
        assert!(spec.content.contains(messages::GIT_ERR_AUTH_FAILED));
    } else {
        panic!("expected Task dialog");
    }
    h3.dialog_done(
        &w3,
        messages::GIT_REMOTE_ERROR_TAG,
        DialogResult::Button(messages::BTN_OK),
    );
    assert!(h3.probe_doc().unwrap().dialog.is_none());

    // 4. ソース管理パネル見出しの Pull / Push ボタンクリック
    r3.set_pull_result(Ok(GitOutput::ok(Vec::new())));
    r3.set_push_result(Ok(GitOutput::ok(Vec::new())));
    h3.dispatch(Command::ViewSourceControl, &w3);
    let _ = paint_full(&mut h3, &w3);
    let sc_rect = h3.state.source_control.as_ref().unwrap().rect();
    let header_y = sc_rect.y + 12.0;
    let push_x = sc_rect.right() - 65.0;
    let pull_x = sc_rect.right() - 89.0;

    h3.mouse(&w3, mouse_at(MouseKind::Down, pull_x, header_y, 100));
    h3.mouse(&w3, mouse_at(MouseKind::Up, pull_x, header_y, 110));
    wait(&mut h3, &w3, |h| {
        h.probe_git().unwrap().remote_ops_completed == 1
    });
    assert_eq!(h3.state.shell.notice_id(), Some(messages::NOTICE_I425));

    h3.mouse(&w3, mouse_at(MouseKind::Down, push_x, header_y, 200));
    h3.mouse(&w3, mouse_at(MouseKind::Up, push_x, header_y, 210));
    wait(&mut h3, &w3, |h| {
        h.probe_git().unwrap().remote_ops_completed == 2
    });
    assert_eq!(h3.state.shell.notice_id(), Some(messages::NOTICE_I426));
}

#[test]
fn gx55_stash_picker_mutual_exclusion_save_apply_pop_and_drop_confirm() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_unified_diff("a.rs", Ok(GitOutput::ok(UNIFIED_TWO_HUNKS)));
    r.set_list_branches(Ok(GitOutput::ok(BRANCHES_DEFAULT)));
    r.set_list_stashes(Ok(GitOutput::ok(STASHES_TWO)));

    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    // 1. BranchPicker と StashPicker の排他開閉
    h.dispatch(Command::GitSwitchBranch, &w);
    assert!(h.state.branch_picker.is_some());
    h.dispatch(Command::GitStash, &w);
    assert!(h.state.branch_picker.is_none());
    assert!(h.state.stash_picker.is_some());
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    let p = h.probe_git().unwrap();
    assert!(p.stash_picker_open);
    assert!(p.stash_picker_can_save);
    let _ = paint_full(&mut h, &w);

    // BranchPicker を開くと StashPicker が閉じる
    h.dispatch(Command::GitSwitchBranch, &w);
    assert!(h.state.stash_picker.is_none());
    assert!(h.state.branch_picker.is_some());
    assert!(h.key_down(&w, key(0x1B, false, false)));
    assert!(h.state.branch_picker.is_none());

    // 2. 仮想差分タブを開いた状態でメッセージ付き Stash 保存 → I-429・差分タブ自動クローズ
    h.dispatch(Command::GitShowDiff, &w);
    wait(&mut h, &w, |h| {
        h.state.tabs.active().is_some_and(Tab::is_diff_view)
    });
    h.dispatch(Command::GitStash, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    h.char_input(&w, "wip: test");
    assert!(h.key_down(&w, key(0x0D, false, false))); // Enter on save row
    assert!(h.state.stash_picker.is_none());
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_ops_completed == 1
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::StashPush {
            message: Some("wip: test".to_owned())
        }));
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I429));
    assert!(h.state.tabs.iter().all(|t| !t.is_diff_view()));

    // 3. Stash Apply（Down で stash@{0} を選択して Enter）→ I-430
    h.dispatch(Command::GitStash, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    assert!(h.key_down(&w, key(0x28, false, false))); // Down -> stash@{0}
    assert!(h.key_down(&w, key(0x0D, false, false))); // Enter -> Apply
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_ops_completed == 2
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::StashApply {
            stash_ref: "stash@{0}".to_owned()
        }));
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I430));

    // 4. Stash Pop（Down で stash@{0} を選択して Shift+Enter）→ I-431
    h.dispatch(Command::GitStash, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    assert!(h.key_down(&w, key(0x28, false, false))); // Down -> stash@{0}
    let mut shift_enter = key(0x0D, false, false);
    shift_enter.shift = true;
    assert!(h.key_down(&w, shift_enter)); // Shift+Enter -> Pop
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_ops_completed == 3
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::StashPop {
            stash_ref: "stash@{0}".to_owned()
        }));
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I431));

    // 5. Stash Drop（stash@{1} で Delete）→ C-012 キャンセルで無削除、承認で StashDrop + I-432
    h.dispatch(Command::GitStash, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    assert!(h.key_down(&w, key(0x28, false, false))); // stash@{0}
    assert!(h.key_down(&w, key(0x28, false, false))); // stash@{1}
    assert!(h.key_down(&w, key(0x2E, false, false))); // Delete -> C-012
    assert_eq!(h.probe_doc().unwrap().dialog, Some("C-012"));
    let req = w.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_STASH_CONFIRM_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert_eq!(spec.default, messages::BTN_CANCEL);
        assert!(spec.main.contains("stash@{1}"));
    } else {
        panic!("expected Task dialog");
    }
    h.dialog_done(
        &w,
        messages::GIT_STASH_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_CANCEL),
    );
    assert!(
        r.calls()
            .iter()
            .all(|(_, op)| !matches!(op, GitOp::StashDrop { .. }))
    );

    h.dispatch(Command::GitStash, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    assert!(h.key_down(&w, key(0x28, false, false)));
    assert!(h.key_down(&w, key(0x28, false, false)));
    assert!(h.key_down(&w, key(0x2E, false, false)));
    h.dialog_done(
        &w,
        messages::GIT_STASH_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_GIT_STASH_DROP),
    );
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().stash_ops_completed == 4
    });
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::StashDrop {
            stash_ref: "stash@{1}".to_owned()
        }));
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I432));
}

#[test]
fn gx56_stash_errors_and_preconditions() {
    // 1. 非 Git フォルダ → I-404、オーバーレイは開かない
    let r1 = FakeGitRunner::new();
    let (mut h1, w1, fs1) = handler_with(&r1);
    fs1.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h1, &w1, WS);
    wait(&mut h1, &w1, |_| r1.call_count() >= 1);
    for _ in 0..10 {
        h1.notified(&w1);
    }
    h1.dispatch(Command::GitStash, &w1);
    assert_eq!(h1.state.shell.notice_id(), Some(messages::NOTICE_I404));
    assert!(h1.state.stash_picker.is_none());

    // 2. 未追跡ファイルのみ（追跡済み変更 0 件）→ stash_picker_can_save == false、保存要求は I-422
    let r2 = FakeGitRunner::new();
    r2.set_rev_parse(Ok(GitOutput::ok(REPO_REV_PARSE)));
    r2.set_status(Ok(GitOutput::ok(STATUS_UNTRACKED_ONLY)));
    r2.set_list_stashes(Ok(GitOutput::ok(STASHES_TWO)));
    let (mut h2, w2, fs2) = handler_with(&r2);
    fs2.put("C:/ws/u.rs", "u\n");
    open_test_workspace(&mut h2, &w2, WS);
    wait_git_idle(&mut h2, &w2);

    h2.dispatch(Command::GitStash, &w2);
    wait(&mut h2, &w2, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    assert!(!h2.probe_git().unwrap().stash_picker_can_save);
    assert!(h2.key_down(&w2, key(0x1B, false, false)));
    assert!(matches!(
        h2.state.git.plan_stash_push(None, true),
        crate::git_flow::WritePlan::Notice(messages::NOTICE_I422, _)
    ));

    // 3. Stash Apply 競合失敗 → E-408（GIT_STASH_ERROR_TAG）+ 即時状態再取得
    r2.set_stash_apply_result(
        "stash@{0}",
        git_err_output(1, "CONFLICT (content): Merge conflict in a.rs\n"),
    );
    let refreshes_before = h2.probe_git().unwrap().refreshes;
    h2.dispatch(Command::GitStash, &w2);
    wait(&mut h2, &w2, |h| {
        h.probe_git().unwrap().stash_picker_count == 2
    });
    assert!(h2.key_down(&w2, key(0x0D, false, false))); // can_save == false なので先頭が stash@{0}
    wait(&mut h2, &w2, |h| {
        h.probe_doc().unwrap().dialog == Some("E-408")
            && h.probe_git().unwrap().refreshes > refreshes_before
    });
    let req = w2.dialogs.borrow().last().cloned().unwrap();
    assert_eq!(req.tag(), messages::GIT_STASH_ERROR_TAG);
    if let DialogRequest::Task { spec, .. } = req {
        assert!(spec.content.contains(messages::GIT_ERR_STASH_CONFLICT));
    } else {
        panic!("expected Task dialog");
    }
    h2.dialog_done(
        &w2,
        messages::GIT_STASH_ERROR_TAG,
        DialogResult::Button(messages::BTN_OK),
    );
    assert!(h2.probe_doc().unwrap().dialog.is_none());
}

#[test]
fn gx57_file_history_dedup_commit_drilldown_and_ineligible() {
    // 1. 非 Git フォルダ → I-404
    let r_ng = FakeGitRunner::new();
    let (mut h_ng, w_ng, fs_ng) = handler_with(&r_ng);
    fs_ng.put("C:/ws/a.rs", A_TEXT);
    open_test_workspace(&mut h_ng, &w_ng, WS);
    wait(&mut h_ng, &w_ng, |_| r_ng.call_count() >= 1);
    for _ in 0..10 {
        h_ng.notified(&w_ng);
    }
    h_ng.dispatch(Command::GitFileHistory, &w_ng);
    assert_eq!(h_ng.state.shell.notice_id(), Some(messages::NOTICE_I404));

    // 2. Git リポジトリ: 無題・未追跡 → I-433、追跡済み a.rs → 履歴タブ開・重複排除・コミット差分遷移
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_file_log("a.rs", Ok(GitOutput::ok(FILE_LOG_TWO)));
    r.set_commit_diff(OID_1, "a.rs", Ok(GitOutput::ok(COMMIT_DIFF_SAMPLE)));
    r.set_commit_diff(OID_2, "a.rs", Ok(GitOutput::ok(COMMIT_DIFF_SAMPLE)));

    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws/u.rs", "u\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);

    // 無題タブ → I-433
    h.dispatch(Command::GitFileHistory, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I433));

    // 未追跡ファイル u.rs → I-433
    open_file(&mut h, &w, "C:/ws/u.rs");
    h.dispatch(Command::GitFileHistory, &w);
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I433));

    // 追跡済みファイル a.rs で Ctrl+Alt+H → 「a.rs（履歴）」タブを開く
    open_file(&mut h, &w, "C:/ws/a.rs");
    h.state.shell.set_focus(Area::Editor);
    let mut ctrl_alt_h = key(ulide_ui::keymap::vk::H, true, false);
    ctrl_alt_h.alt = true;
    assert!(h.key_down(&w, ctrl_alt_h));
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().active_git_view == "history"
    });
    let hist_id = h.state.tabs.active_id().unwrap();
    assert_eq!(h.probe_doc().unwrap().name, "a.rs（履歴）");
    assert_eq!(h.probe_git().unwrap().history_opens_completed, 1);
    let tab_count_after_first = h.state.tabs.len();

    // 再実行しても既存履歴タブを上書き再利用（重複生成しない）
    h.dispatch(Command::GitFileHistory, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().history_opens_completed == 2
    });
    assert_eq!(h.state.tabs.active_id(), Some(hist_id));
    assert_eq!(h.state.tabs.len(), tab_count_after_first);

    // 先頭ヘッダ行（OID 空）で Enter → I-435（ShowCommitDiff 発行なし）
    assert!(h.key_down(&w, key(0x0D, false, false)));
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I435));
    assert!(
        r.calls()
            .iter()
            .all(|(_, op)| !matches!(op, GitOp::ShowCommitDiff { .. }))
    );

    // 1 件目のコミット行（3 行目）へ移動して Enter → コミット差分タブ「a.rs（11111111）」を開く
    h.edit(
        EditCmd::GotoLine {
            line: 3,
            col: Some(0),
        },
        &w,
    );
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().active_git_view == "commit_diff"
    });
    assert_eq!(h.probe_doc().unwrap().name, "a.rs（11111111）");
    assert!(r.calls().iter().any(|(_, op)| *op
        == GitOp::ShowCommitDiff {
            oid: OID_1.to_owned(),
            repo_rel: "a.rs".to_owned(),
        }));

    // 履歴タブへ戻り、2 件目のコミット行（4 行目）を左ダブルクリックしてもコミット差分が開く
    h.dispatch(Command::TabActivate(hist_id.0), &w);
    let _ = paint_full(&mut h, &w);
    let ep = h.probe(1).unwrap();
    let click_x = ep.text_left + 16.0;
    let click_y = ep.text_top + 4.0 * ep.line_h + ep.line_h * 0.5;
    h.mouse(&w, mouse_at(MouseKind::DoubleClick, click_x, click_y, 300));
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().active_git_view == "commit_diff"
    });
    assert_eq!(h.probe_doc().unwrap().name, "a.rs（22222222）");
}

#[test]
fn gx58_blame_preserves_cursor_line_drilldown_workspace_switch_and_term_only() {
    let r = FakeGitRunner::new();
    repo_ok(&r);
    r.set_file_log("a.rs", Ok(GitOutput::ok(FILE_LOG_TWO)));
    r.set_blame("a.rs", Ok(GitOutput::ok(BLAME_THREE_LINES)));
    r.set_commit_diff(OID_2, "a.rs", Ok(GitOutput::ok(COMMIT_DIFF_SAMPLE)));
    r.set_list_stashes(Ok(GitOutput::ok(STASHES_TWO)));

    let (mut h, w, fs) = handler_with(&r);
    fs.put("C:/ws/a.rs", A_TEXT);
    fs.put("C:/ws2/b.rs", "b\n");
    open_test_workspace(&mut h, &w, WS);
    wait_git_idle(&mut h, &w);
    open_file(&mut h, &w, "C:/ws/a.rs");

    // 1. 履歴タブも 1 つ開いておく（ワークスペース切替で全仮想タブが閉じる検証用）
    h.dispatch(Command::GitFileHistory, &w);
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().active_git_view == "history"
    });

    // 元ファイル a.rs の 2 行目（0 始まり）にカーソルを置いて Ctrl+Alt+B → Blame タブが開き 2 行目に位置づく
    let a_id = h.state.tabs.iter().find(|t| t.path.is_some()).unwrap().id;
    h.dispatch(Command::TabActivate(a_id.0), &w);
    h.state.shell.set_focus(Area::Editor);
    h.edit(
        EditCmd::GotoLine {
            line: 2,
            col: Some(0),
        },
        &w,
    );
    let mut ctrl_alt_b = key(ulide_ui::keymap::vk::B, true, false);
    ctrl_alt_b.alt = true;
    assert!(h.key_down(&w, ctrl_alt_b));
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().active_git_view == "blame"
    });
    let blame_id = h.state.tabs.active_id().unwrap();
    assert_eq!(h.probe_doc().unwrap().name, "a.rs（Blame）");
    assert_eq!(
        h.state.tabs.active().unwrap().editor.cursor_line_col().0,
        2,
        "元ファイルのカーソル行を維持する"
    );

    // 2. コミット済み行（2 行目: OID_2）で Enter → コミット差分タブを開く
    assert!(h.key_down(&w, key(0x0D, false, false)));
    wait(&mut h, &w, |h| {
        h.probe_git().unwrap().active_git_view == "commit_diff"
    });
    assert_eq!(h.probe_doc().unwrap().name, "a.rs（22222222）");

    // 3. Blame タブの未コミット行（1 行目: OID_ZERO）で Enter → I-435
    h.dispatch(Command::TabActivate(blame_id.0), &w);
    h.edit(
        EditCmd::GotoLine {
            line: 1,
            col: Some(0),
        },
        &w,
    );
    assert!(h.key_down(&w, key(0x0D, false, false)));
    assert_eq!(h.state.shell.notice_id(), Some(messages::NOTICE_I435));
    assert!(r.calls().iter().all(|(_, op)| *op
        != GitOp::ShowCommitDiff {
            oid: OID_ZERO.to_owned(),
            repo_rel: "a.rs".to_owned(),
        }));

    // 4. StashPicker と履歴・Blame・コミット差分タブが開いた状態でワークスペース切替 → すべて閉じる
    h.dispatch(Command::GitStash, &w);
    assert!(h.state.stash_picker.is_some());
    assert_eq!(h.state.tabs.iter().filter(|t| t.is_diff_view()).count(), 3);
    open_test_workspace(&mut h, &w, WS2);
    assert!(h.state.stash_picker.is_none());
    assert!(
        h.state.tabs.iter().all(|t| !t.is_diff_view()),
        "ワークスペース切替で履歴・Blame・コミット差分タブをすべて閉じる"
    );

    // 5. ターミナル専用ウィンドウ（SCR-019）は単位 #24 の全コマンド・ショートカットを無視する
    let r_term = FakeGitRunner::new();
    repo_ok(&r_term);
    let fs_term = Arc::new(FakeFs::new());
    let mut h_term = AppHandler::new(
        &LIGHT,
        fs_term.clone(),
        Arc::new(FakePaths::new()),
        Arc::new(FakeRecycle::new(fs_term)),
    )
    .with_git_runner(Arc::new(r_term.clone()))
    .with_terminal_window(PathBuf::from(WS));
    let w_term = FakeWindow::default();
    for cmd in [
        Command::GitFetch,
        Command::GitPull,
        Command::GitPush,
        Command::GitStash,
        Command::GitFileHistory,
        Command::GitBlame,
    ] {
        h_term.dispatch(cmd, &w_term);
    }
    let mut k_h = key(ulide_ui::keymap::vk::H, true, false);
    k_h.alt = true;
    let _ = h_term.key_down(&w_term, k_h);
    let mut k_b = key(ulide_ui::keymap::vk::B, true, false);
    k_b.alt = true;
    let _ = h_term.key_down(&w_term, k_b);
    h_term.notified(&w_term);
    assert_eq!(r_term.call_count(), 0);
    assert!(h_term.state.stash_picker.is_none());
    assert!(w_term.dialogs.borrow().is_empty());
    assert!(h_term.state.shell.notice_id().is_none());
    let p_term = h_term.probe_git().unwrap();
    assert!(!p_term.enabled && !p_term.stash_picker_open && p_term.active_git_view == "none");
}
