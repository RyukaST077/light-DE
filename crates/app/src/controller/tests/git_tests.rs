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
            GitOp::DiffUnifiedHead { .. } | GitOp::DiscardFile { .. } => {
                Ok(GitOutput::ok(Vec::new()))
            }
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
