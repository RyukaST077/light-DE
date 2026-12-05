//! ワークスペースの流れのテスト（contracts/ui-tree-quickopen.md §5 の AW01〜AW22、tasks T019・T026・T032・
//! T038・T041・T044〜T046・T049）。`FakeFs` と本物のワーカー（`Lane::Scan`）で確かめる。

use std::time::{Duration, Instant};

use super::*;
use ulide_platform::ErrorKind;
use ulide_platform::fake::{FakeFs, FakePaths, FakeRecycle, FakeWindow, RecordingRenderer};
use ulide_platform::ui::{SizeDip, WindowHandler};
use ulide_ui::LIGHT;
use ulide_ui::MenuBarState;

use crate::workers::Notify;

const VK_ENTER: u16 = 0x0D;
const VK_ESC: u16 = 0x1B;
const VK_ALT: u16 = 0x12;
const VK_DOWN: u16 = 0x28;
const VK_F4: u16 = 0x73;
const VK_F6: u16 = 0x75;

fn key(vk: u16, ctrl: bool, shift: bool, alt: bool) -> KeyEvent {
    KeyEvent {
        vk,
        ctrl,
        shift,
        alt,
        repeat: false,
        composing: false,
    }
}

/// `C:\w` に `src`（main.rs・lib.rs）・`docs`（domain.rs）・`README.md`・`.git` を置く。
fn setup() -> (AppHandler, FakeWindow, Arc<FakeFs>) {
    let fs = Arc::new(FakeFs::new());
    fs.put(r"C:\w\src\main.rs", "fn main() {}\n");
    fs.put(r"C:\w\src\lib.rs", "");
    fs.put(r"C:\w\docs\domain.rs", "");
    fs.put(r"C:\w\README.md", "");
    fs.put(r"C:\w\.git\HEAD", "");
    fs.put(r"C:\b\other.txt", "");
    let mut h = AppHandler::new(
        &LIGHT,
        fs.clone(),
        Arc::new(FakePaths::new()),
        Arc::new(FakeRecycle::new(fs.clone())),
    );
    let w = FakeWindow::default();
    h.resized(&w, SizeDip { w: 800.0, h: 600.0 });
    (h, w, fs)
}

/// ワーカーの結果が届くまで `notified` を呼び続ける（5 秒で失敗）。
fn wait(h: &mut AppHandler, w: &FakeWindow, mut cond: impl FnMut(&AppHandler) -> bool) {
    let t = Instant::now();
    while !cond(h) {
        assert!(t.elapsed() < Duration::from_secs(5), "timeout");
        h.notified(w);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn ws(h: &AppHandler) -> &Workspace {
    h.state.ws.workspace.as_ref().expect("workspace")
}

fn idle(h: &AppHandler) -> bool {
    h.state
        .ws
        .workspace
        .as_ref()
        .is_some_and(|w| w.pending.is_empty() && w.tree.state(ROOT) == DirState::Loaded)
        && h.state.ws.opening.is_none()
}

fn last_tag(w: &FakeWindow) -> u32 {
    w.dialogs.borrow().last().expect("dialog").tag()
}

/// フォルダを開くの 2 打鍵（Ctrl+K → Ctrl+O）を送る。2 打鍵目の処理結果を返す。
fn open_folder_chord(h: &mut AppHandler, w: &FakeWindow) -> bool {
    h.key_down(w, key(0x4B, true, false, false));
    h.key_down(w, key(0x4F, true, false, false))
}

/// Ctrl+K Ctrl+O → 選択 → ルートの列挙の完了まで。
fn open_ws(h: &mut AppHandler, w: &FakeWindow, root: &str) {
    assert!(open_folder_chord(h, w));
    assert_eq!(last_tag(w), WS_PICK_TAG);
    h.dialog_done(w, WS_PICK_TAG, DialogResult::Picked(PathBuf::from(root)));
    wait(h, w, |h| {
        idle(h) && h.state.ws.workspace.as_ref().unwrap().tree.root_path() == Path::new(root)
    });
}

fn names(h: &AppHandler) -> Vec<String> {
    probe_tree(h)
        .unwrap()
        .rows
        .into_iter()
        .map(|r| r.name)
        .collect()
}

fn node(h: &AppHandler, p: &str) -> NodeId {
    ws(h).tree.node_by_path(Path::new(p)).expect("node")
}

fn expand_wait(h: &mut AppHandler, w: &FakeWindow, p: &str) {
    let n = node(h, p);
    expand(h, w, n);
    wait(h, w, |h| ws(h).pending.is_empty());
}

fn index_state(h: &AppHandler) -> Option<IndexState> {
    ws(h).index.as_ref().map(NameIndex::state)
}

fn ctrl_p(h: &mut AppHandler, w: &FakeWindow) {
    assert!(h.key_down(w, key(0x50, true, false, false)));
}

fn qo_items(h: &AppHandler) -> Vec<String> {
    h.state.quick_open.as_ref().unwrap().probe().items
}

fn active_path(h: &AppHandler) -> Option<PathBuf> {
    h.state.tabs.active().and_then(|t| t.path.clone())
}

fn paint_full(h: &mut AppHandler, w: &FakeWindow) {
    let mut r = RecordingRenderer::new();
    let dirty = RectDip {
        x: 0.0,
        y: 0.0,
        w: 800.0,
        h: 600.0,
    };
    h.paint(w, &mut r, dirty);
}

// ---- US1：開く（AW01〜AW03・AW08・AW18・AW22） -------------------------------------------------

#[test]
fn aw01_ctrl_shift_o_asks_for_a_folder_once() {
    let (mut h, w, _fs) = setup();
    assert!(open_folder_chord(&mut h, &w));
    match w.dialogs.borrow().last() {
        Some(DialogRequest::Pick { spec, tag }) => {
            assert_eq!(*tag, WS_PICK_TAG);
            assert_eq!(spec.kind, PickKind::OpenFolder);
            assert_eq!(spec.title, "フォルダを開く");
            assert_eq!(spec.initial_folder, None);
        }
        other => panic!("unexpected {other:?}"),
    }
    // 表示中にもう一度押しても 2 つ目は出さない
    open_folder_chord(&mut h, &w);
    assert_eq!(w.dialogs.borrow().len(), 1);
}

#[test]
fn aw02_picked_folder_lists_the_root_then_replaces_the_workspace() {
    let (mut h, w, _fs) = setup();
    assert!(open_folder_chord(&mut h, &w));
    h.dialog_done(
        &w,
        WS_PICK_TAG,
        DialogResult::Picked(PathBuf::from(r"C:\w")),
    );
    // 列挙を出しただけ：まだ置き換えない（R-12 手順 2）
    assert!(h.state.ws.workspace.is_none());
    let wk = h.state.workers.as_ref().unwrap();
    assert!(wk.is_started(Lane::Scan) && !wk.is_started(Lane::Io));
    wait(&mut h, &w, idle);
    assert_eq!(names(&h), ["w", "docs", "src", "README.md"], ".git は除外");
    assert_eq!(h.state.shell.focus(), Area::Tree);
    assert_eq!(
        probe_tree(&h).unwrap().selected,
        Some(0),
        "ルートを選択（A-011）"
    );
    assert_eq!(probe_tree(&h).unwrap().index, "none");
    // 2 回目の Ctrl+K Ctrl+O はルートの親を初期フォルダにする
    open_folder_chord(&mut h, &w);
    match w.dialogs.borrow().last() {
        Some(DialogRequest::Pick { spec, .. }) => {
            assert_eq!(spec.initial_folder.as_deref(), Some(Path::new(r"C:\")));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn aw03_hidden_tree_is_shown_when_a_folder_opens() {
    let (mut h, w, _fs) = setup();
    h.dispatch(Command::ViewToggleTree, &w);
    assert!(!h.state.shell.panels().tree_visible);
    open_ws(&mut h, &w, r"C:\w");
    assert!(h.state.shell.panels().tree_visible);
}

#[test]
fn aw08_cancel_changes_nothing() {
    let (mut h, w, _fs) = setup();
    open_folder_chord(&mut h, &w);
    h.dialog_done(&w, WS_PICK_TAG, DialogResult::Cancelled);
    assert!(h.state.ws.workspace.is_none());
    assert!(h.state.workers.is_none(), "列挙を出さない");
    assert!(probe_tree(&h).is_none());
}

#[test]
fn aw18_startup_has_no_workspace_no_scan_thread_and_no_quick_open() {
    let (h, _w, _fs) = setup();
    assert!(h.state.ws.workspace.is_none());
    assert!(
        h.state
            .workers
            .as_ref()
            .is_none_or(|wk| !wk.is_started(Lane::Scan))
    );
    assert!(h.state.quick_open.is_none());
    let c = h.ctx();
    assert!(!c.workspace_open);
    assert_eq!(c.tree_selection, TreeSel::None);
}

#[test]
fn aw22_perf_workspace_opens_after_the_first_paint_then_the_perf_file() {
    let fs = Arc::new(FakeFs::new());
    fs.put(r"C:\w\src\main.rs", "x");
    let mut h = AppHandler::new(
        &LIGHT,
        fs.clone(),
        Arc::new(FakePaths::new()),
        Arc::new(FakeRecycle::new(fs.clone())),
    )
    .with_perf_open(Some(PathBuf::from(r"C:\w\src\main.rs")))
    .with_perf_workspace(Some(PathBuf::from(r"C:\w")));
    let w = FakeWindow::default();
    h.resized(&w, SizeDip { w: 800.0, h: 600.0 });
    assert!(h.state.ws.workspace.is_none(), "描画の前は何もしない");
    paint_full(&mut h, &w);
    assert!(h.state.ws.opening.is_some());
    assert!(h.has_perf_open(), "ファイルはルートの列挙の後");
    wait(&mut h, &w, |h| {
        active_path(h).as_deref() == Some(Path::new(r"C:\w\src\main.rs"))
    });
    assert!(h.state.ws.workspace.is_some());
}

#[test]
fn aw22_perf_workspace_without_a_file_signals_opened_after_the_root() {
    let fs = Arc::new(FakeFs::new());
    fs.put(r"C:\w\a.txt", "x");
    let mut h = AppHandler::new(
        &LIGHT,
        fs.clone(),
        Arc::new(FakePaths::new()),
        Arc::new(FakeRecycle::new(fs.clone())),
    )
    .with_perf_workspace(Some(PathBuf::from(r"C:\w")));
    let w = FakeWindow::default();
    h.resized(&w, SizeDip { w: 800.0, h: 600.0 });
    paint_full(&mut h, &w);
    assert_eq!(w.signal_opened_count.get(), 0);
    wait(&mut h, &w, |_| w.signal_opened_count.get() == 1);
    assert!(idle(&h));
    paint_full(&mut h, &w);
    assert_eq!(w.signal_opened_count.get(), 1, "1 回だけ");
}

// ---- US2：ツリーから開く（AW14・AW15・AW21） ---------------------------------------------------

#[test]
fn aw14_enter_on_a_file_opens_it_and_reuses_the_tab() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    expand_wait(&mut h, &w, r"C:\w\src");
    let main = node(&h, r"C:\w\src\main.rs");
    let tree = &h.state.ws.workspace.as_ref().unwrap().tree;
    assert!(h.state.tree_view.select(main, tree));
    assert!(h.key_down(&w, key(VK_ENTER, false, false, false)));
    wait(&mut h, &w, |h| {
        active_path(h).as_deref() == Some(Path::new(r"C:\w\src\main.rs"))
    });
    assert_eq!(h.state.shell.focus(), Area::Editor, "A-004");
    let tabs = h.state.tabs.len();
    // ツリーへ戻ってもう一度：既存のタブ
    h.state.shell.set_focus(Area::Tree);
    assert!(h.key_down(&w, key(VK_ENTER, false, false, false)));
    wait(&mut h, &w, |h| h.state.shell.focus() == Area::Editor);
    assert_eq!(h.state.tabs.len(), tabs);
}

#[test]
fn aw15_unopenable_file_shows_an_error_and_keeps_the_tree_focused() {
    let (mut h, w, fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    expand_wait(&mut h, &w, r"C:\w\src");
    fs.inject_read_error(r"C:\w\src\main.rs", Some(ErrorKind::TooLarge));
    let main = node(&h, r"C:\w\src\main.rs");
    let tree = &h.state.ws.workspace.as_ref().unwrap().tree;
    h.state.tree_view.select(main, tree);
    let tabs = h.state.tabs.len();
    let dialogs = w.dialogs.borrow().len();
    h.key_down(&w, key(VK_ENTER, false, false, false));
    wait(&mut h, &w, |_| w.dialogs.borrow().len() > dialogs);
    assert_eq!(h.state.tabs.len(), tabs);
    assert_eq!(h.state.shell.focus(), Area::Tree);
}

#[test]
fn aw21_tree_selection_reaches_the_command_context() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    assert_eq!(h.ctx().tree_selection, TreeSel::Root);
    assert!(h.key_down(&w, key(VK_DOWN, false, false, false)));
    let c = h.ctx();
    assert!(c.workspace_open);
    assert_eq!(c.tree_selection, TreeSel::Item);
}

#[test]
fn tree_keys_expand_and_collapse_through_the_controller() {
    let (mut h, w, fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    let calls = fs.list_calls();
    // ↓ で docs、→ で展開（直下だけ列挙）
    h.key_down(&w, key(VK_DOWN, false, false, false));
    h.key_down(&w, key(0x27, false, false, false));
    wait(&mut h, &w, |h| ws(h).pending.is_empty());
    assert_eq!(fs.list_calls(), calls + 1);
    assert!(names(&h).contains(&"domain.rs".to_string()));
    // ← で折りたたみ、→ でもう一度：列挙しない（FR-009）
    h.key_down(&w, key(0x25, false, false, false));
    assert!(!names(&h).contains(&"domain.rs".to_string()));
    h.key_down(&w, key(0x27, false, false, false));
    assert!(names(&h).contains(&"domain.rs".to_string()));
    assert_eq!(fs.list_calls(), calls + 1);
    // 頭文字ジャンプ
    h.char_input(&w, "R");
    assert_eq!(
        h.state.tree_view.selected(),
        Some(node(&h, r"C:\w\README.md"))
    );
}

// ---- US3：ファイル名検索（AW09〜AW11・AW13・AW19、Alt+文字） ---------------------------------

#[test]
fn aw09_ctrl_p_without_a_workspace_shows_i007() {
    let (mut h, w, _fs) = setup();
    ctrl_p(&mut h, &w);
    assert!(h.state.quick_open.is_none());
    assert_eq!(h.probe_doc().unwrap().notice, Some(NOTICE_I007));
}

#[test]
fn aw10_first_ctrl_p_builds_the_index_slice_by_slice() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w);
    assert!(h.state.quick_open.is_some());
    let req1 = h.state.ws.index_req.expect("最初のスライス");
    let rev = ws(&h).rev;
    // UI がスライスの結果を受けて続きがあれば次のスライスを出す
    on_index_chunk(
        &mut h,
        &w,
        (req1, rev),
        Default::default(),
        Some(IndexCursor::new(PathBuf::from(r"C:\w"))),
        false,
    );
    let req2 = h.state.ws.index_req.expect("次のスライス");
    assert_ne!(req1, req2);
    assert_eq!(index_state(&h), Some(IndexState::Building));
    // 最初の依頼の本物の結果は捨て、2 つ目で完了する
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    assert_eq!(ws(&h).index.as_ref().unwrap().len(), 4);
    assert!(h.state.ws.index_req.is_none(), "完了したら次を出さない");
    assert!(w.marks.borrow().contains(&PerfMark::IndexDone));
    // 2 回目の Ctrl+P は作り直さない
    ctrl_p(&mut h, &w);
    assert!(h.state.quick_open.is_none());
    ctrl_p(&mut h, &w);
    assert!(h.state.ws.index_req.is_none());
    assert_eq!(h.state.quick_open.as_ref().unwrap().probe().status, "empty");
    h.char_input(&w, "rs");
    assert_eq!(qo_items(&h).len(), 3, "main.rs・lib.rs・domain.rs");
}

#[test]
fn aw11_closing_while_building_keeps_building() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w);
    h.key_down(&w, key(VK_ESC, false, false, false));
    assert!(h.state.quick_open.is_none());
    assert_eq!(h.state.shell.focus(), Area::Tree, "開いたときの領域へ戻す");
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
}

#[test]
fn aw13_enter_on_a_candidate_opens_it_in_the_editor() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    h.char_input(&w, "main");
    // 「main」は main.rs と domain.rs（部分一致）に当たる。先頭一致が上
    assert_eq!(qo_items(&h), ["main.rs", "domain.rs"]);
    assert!(h.key_down(&w, key(VK_ENTER, false, false, false)));
    assert!(h.state.quick_open.is_none());
    wait(&mut h, &w, |h| {
        active_path(h).as_deref() == Some(Path::new(r"C:\w\src\main.rs"))
    });
    assert_eq!(h.state.shell.focus(), Area::Editor, "A-004");
}

#[test]
fn aw19_quick_open_takes_keys_but_lets_alt_f4_and_f6_through() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    // Ctrl+S は捨てる（保存ダイアログを出さない）
    let dialogs = w.dialogs.borrow().len();
    assert!(h.key_down(&w, key(0x53, true, false, false)));
    assert_eq!(w.dialogs.borrow().len(), dialogs);
    assert!(h.state.quick_open.is_some());
    // 文字・↓ は画面へ
    h.char_input(&w, "rs");
    assert_eq!(h.state.quick_open.as_ref().unwrap().query(), "rs");
    assert!(h.key_down(&w, key(VK_DOWN, false, false, false)));
    assert_eq!(h.state.quick_open.as_ref().unwrap().probe().selected, 1);
    // Alt+F4 は従来どおり
    h.key_down(&w, key(VK_F4, false, false, true));
    assert_eq!(w.close_requests.get(), 1);
    // F6 は従来どおり（領域の巡回）
    let before = h.state.shell.focus();
    h.key_down(&w, key(VK_F6, false, false, false));
    assert_ne!(h.state.shell.focus(), before);
}

#[test]
fn alt_letter_in_quick_open_does_not_enter_the_menu_bar() {
    // 実機の順：Alt の押下 → 文字（Alt 付き）→ 文字の離し → Alt の離し。画面がキーを取ったら `key_taken`
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w);
    for vk in [0x46, 0x45] {
        assert!(h.key_down(&w, key(VK_ALT, false, false, true)));
        assert!(h.key_down(&w, key(vk, false, false, true)));
        h.key_up(&w, key(vk, false, false, true));
        h.key_up(&w, key(VK_ALT, false, false, false));
        assert_eq!(h.state.shell.menu_bar_state(), MenuBarState::Inactive);
        assert!(h.state.quick_open.is_some(), "画面は開いたまま");
    }
    // 閉じた後の Alt 単独は従来どおりメニューバーへ
    h.key_down(&w, key(VK_ESC, false, false, false));
    h.key_down(&w, key(VK_ALT, false, false, true));
    h.key_up(&w, key(VK_ALT, false, false, false));
    assert_ne!(h.state.shell.menu_bar_state(), MenuBarState::Inactive);
}

// ---- US4：開き直す・失敗（AW04〜AW07） -----------------------------------------------------------

#[test]
fn aw04_unreadable_folder_shows_e201_and_keeps_the_workspace() {
    let (mut h, w, fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    fs.put_dir(r"C:\deny");
    fs.deny_dir(r"C:\deny");
    open_folder_chord(&mut h, &w);
    h.dialog_done(
        &w,
        WS_PICK_TAG,
        DialogResult::Picked(PathBuf::from(r"C:\deny")),
    );
    wait(&mut h, &w, |_| last_tag(&w) == WS_ERROR_TAG);
    match w.dialogs.borrow().last() {
        Some(DialogRequest::Task { spec, .. }) => {
            assert!(spec.main.contains(r"C:\deny"), "{}", spec.main);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(h.probe_doc().unwrap().dialog, Some("E-201"));
    assert_eq!(ws(&h).tree.root_path(), Path::new(r"C:\w"), "FR-003");
    h.dialog_done(&w, WS_ERROR_TAG, DialogResult::Button(1));
    assert!(h.probe_doc().unwrap().dialog.is_none());
}

#[test]
fn aw05_replacing_the_workspace_keeps_the_tabs() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    h.state.shell.set_focus(Area::Editor);
    h.char_input(&w, "edit");
    let before: Vec<_> = h.state.tabs.iter().map(|t| t.display()).collect();
    open_ws(&mut h, &w, r"C:\b");
    let after: Vec<_> = h.state.tabs.iter().map(|t| t.display()).collect();
    assert_eq!(before, after);
    assert_eq!(names(&h), ["b", "other.txt"]);
}

#[test]
fn aw06_results_of_the_previous_open_are_dropped() {
    let (mut h, w, _fs) = setup();
    open_folder_chord(&mut h, &w);
    h.dialog_done(
        &w,
        WS_PICK_TAG,
        DialogResult::Picked(PathBuf::from(r"C:\w")),
    );
    // A の列挙の結果を受ける前に B を選ぶ
    on_picked(&mut h, &w, PathBuf::from(r"C:\b"));
    wait(&mut h, &w, idle);
    // 遅れて来たかもしれない A の結果を流し切る
    for _ in 0..20 {
        h.notified(&w);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(ws(&h).tree.root_path(), Path::new(r"C:\b"));
    assert_eq!(names(&h), ["b", "other.txt"]);
}

#[test]
fn aw07_reopening_the_same_folder_rebuilds_the_tree_and_drops_the_index() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    expand_wait(&mut h, &w, r"C:\w\src");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    let rev = ws(&h).rev;
    open_ws(&mut h, &w, r"C:\w");
    assert!(ws(&h).rev > rev);
    assert!(ws(&h).index.is_none(), "FR-004");
    assert!(h.state.quick_open.is_none(), "置き換えで閉じる");
    assert_eq!(
        names(&h),
        ["w", "docs", "src", "README.md"],
        "ルート直下だけ"
    );
}

// ---- US5：読めないフォルダ（T041） ---------------------------------------------------------------

#[test]
fn unreadable_subfolder_is_marked_and_not_listed_again() {
    let (mut h, w, fs) = setup();
    fs.put(r"C:\w\locked\secret.txt", "");
    fs.deny_dir(r"C:\w\locked");
    open_ws(&mut h, &w, r"C:\w");
    let dialogs = w.dialogs.borrow().len();
    expand_wait(&mut h, &w, r"C:\w\locked");
    let n = node(&h, r"C:\w\locked");
    assert_eq!(ws(&h).tree.state(n), DirState::Unreadable);
    let p = probe_tree(&h).unwrap();
    let row = p.rows.iter().find(|r| r.name == "locked").unwrap();
    assert_eq!(row.state, "unreadable");
    assert_eq!(
        w.dialogs.borrow().len(),
        dialogs,
        "ダイアログを出さない（A-005）"
    );
    let calls = fs.list_calls();
    expand(&mut h, &w, n);
    assert_eq!(fs.list_calls(), calls, "2 回目は列挙しない");
    // 名前一覧は完了まで進み、読めないフォルダの中は候補にならない
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    h.char_input(&w, "secret");
    assert!(qo_items(&h).is_empty());
    assert_eq!(
        h.state.quick_open.as_ref().unwrap().probe().status,
        "no_match"
    );
}

// ---- US6：大きなフォルダ（AW12・AW20、T045・T046） -----------------------------------------------

#[test]
fn aw12_expanding_while_building_is_listed_before_the_next_slice() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w); // スライス 1
    let req1 = h.state.ws.index_req.unwrap();
    let src = node(&h, r"C:\w\src");
    expand(&mut h, &w, src); // ListDir
    let rev = ws(&h).rev;
    // UI がスライス 1 の結果を受けてから次を出す（ListDir の後ろに並ぶ）
    on_index_chunk(
        &mut h,
        &w,
        (req1, rev),
        Default::default(),
        Some(IndexCursor::new(PathBuf::from(r"C:\w"))),
        false,
    );
    let req2 = h.state.ws.index_req.unwrap();
    let mut order = Vec::new();
    let t = Instant::now();
    while order.len() < 3 {
        assert!(t.elapsed() < Duration::from_secs(5), "timeout");
        match h.state.workers.as_mut().unwrap().try_recv() {
            Some(Notify::IndexChunk { req, .. }) => order.push(("slice", req)),
            Some(Notify::DirListed {
                req, last: true, ..
            }) => order.push(("list", req)),
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    assert_eq!(order[0], ("slice", req1));
    assert_eq!(order[1].0, "list");
    assert_eq!(order[2], ("slice", req2));
}

#[test]
fn aw20_large_index_queries_on_the_worker_and_drops_old_results() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    let mut idx = NameIndex::new();
    for i in 0..(SYNC_QUERY_MAX + 1) {
        idx.insert(&format!("d{}", i % 10), &format!("file{i}.txt"));
    }
    idx.finish(false);
    h.state.ws.workspace.as_mut().unwrap().index = Some(idx);
    ctrl_p(&mut h, &w);
    assert!(h.state.ws.index_req.is_none(), "完成した一覧は作り直さない");
    h.char_input(&w, "file1");
    let (old, _) = h.state.ws.query_req.expect("QueryIndex");
    h.char_input(&w, "2");
    let (new, _) = h.state.ws.query_req.expect("QueryIndex");
    assert_ne!(old, new);
    // 古い依頼の結果は捨てる
    on_query_done(&mut h, &w, old, QueryResult::default());
    assert_eq!(h.state.ws.query_req.map(|q| q.0), Some(new));
    wait(&mut h, &w, |h| h.state.ws.query_req.is_none());
    let p = h.state.quick_open.as_ref().unwrap().probe();
    assert_eq!(p.items.first().map(String::as_str), Some("file12.txt"));
    assert!(p.total > 0);
}

#[test]
fn listing_20000_items_stays_within_the_notify_budget_and_invalidates_only_the_tree() {
    let (mut h, w, fs) = setup();
    for i in 0..20_000 {
        fs.put(format!(r"C:\w\big\f{i}.txt"), "");
    }
    open_ws(&mut h, &w, r"C:\w");
    let tree_rect = h.state.shell.tree_rect().unwrap();
    w.invalidations.borrow_mut().clear();
    let big = node(&h, r"C:\w\big");
    expand(&mut h, &w, big);
    w.invalidations.borrow_mut().clear();
    let mut worst = Duration::ZERO;
    let t = Instant::now();
    while !ws(&h).pending.is_empty() {
        assert!(t.elapsed() < Duration::from_secs(10), "timeout");
        let s = Instant::now();
        h.notified(&w);
        worst = worst.max(s.elapsed());
        std::thread::sleep(Duration::from_millis(1));
    }
    eprintln!("notified worst with 20,000 items: {worst:?}");
    // 1 回の処理は 8 ms で切り上げる（塊 1 つ分を超えない。デバッグビルドの余裕を見て 100 ms）
    assert!(worst < Duration::from_millis(100), "{worst:?}");
    assert!(
        w.invalidations
            .borrow()
            .iter()
            .all(|r| *r == Some(tree_rect)),
        "無効化はツリー領域だけ"
    );
    assert_eq!(names(&h).len(), probe_tree(&h).unwrap().rows.len());
    assert_eq!(ws(&h).tree.state(node(&h, r"C:\w\big")), DirState::Loaded);
}

#[test]
fn opening_a_workspace_builds_no_index_and_nothing_runs_after_completion() {
    let (mut h, w, fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    assert!(ws(&h).index.is_none(), "FR-033");
    assert!(h.state.ws.index_req.is_none());
    assert_eq!(fs.list_calls(), 1, "ルートの列挙だけ");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    h.key_down(&w, key(VK_ESC, false, false, false));
    let calls = fs.list_calls();
    w.invalidations.borrow_mut().clear();
    for _ in 0..10 {
        h.notified(&w);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(h.state.ws.index_req.is_none());
    assert_eq!(fs.list_calls(), calls, "完了後は何もしない（A-009）");
    assert!(w.invalidations.borrow().is_empty());
    assert!(w.timers.borrow().is_empty(), "周期タイマーなし");
}

// ---- US7：IDE 内の保存（AW16・AW17） -------------------------------------------------------------

fn save_as(h: &mut AppHandler, w: &FakeWindow, path: &str) {
    h.state.shell.set_focus(Area::Editor);
    h.char_input(w, "x");
    w.dialogs.borrow_mut().clear();
    assert!(h.key_down(w, key(0x53, true, true, false)));
    let tag = last_tag(w);
    h.dialog_done(w, tag, DialogResult::Picked(PathBuf::from(path)));
    wait(h, w, |h| active_path(h).as_deref() == Some(Path::new(path)));
}

#[test]
fn aw16_save_as_into_an_expanded_folder_reloads_it_and_updates_the_index() {
    let (mut h, w, fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    expand_wait(&mut h, &w, r"C:\w\src");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    h.key_down(&w, key(VK_ESC, false, false, false));
    let calls = fs.list_calls();
    save_as(&mut h, &w, r"C:\w\src\new_file.rs");
    wait(&mut h, &w, |h| ws(h).pending.is_empty());
    assert_eq!(fs.list_calls(), calls + 1, "src を読み込み直す");
    let n = names(&h);
    let i = n.iter().position(|s| s == "src").unwrap();
    assert_eq!(&n[i + 1..i + 4], ["lib.rs", "main.rs", "new_file.rs"]);
    let r = ws(&h)
        .index
        .as_ref()
        .unwrap()
        .query("new_file", CANDIDATE_LIMIT);
    assert_eq!(r.total, 1);
    // 同じ名前でもう一度：一覧に重複させない
    save_as(&mut h, &w, r"C:\w\src\new_file.rs");
    let r = ws(&h)
        .index
        .as_ref()
        .unwrap()
        .query("new_file", CANDIDATE_LIMIT);
    assert_eq!(r.total, 1);
}

#[test]
fn aw17_save_as_outside_the_workspace_changes_nothing() {
    let (mut h, w, fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    h.key_down(&w, key(VK_ESC, false, false, false));
    let (calls, len, listings) = (
        fs.list_calls(),
        ws(&h).index.as_ref().unwrap().len(),
        h.state.ws.listings,
    );
    save_as(&mut h, &w, r"C:\b\out.rs");
    save_as(&mut h, &w, r"C:\w\.git\x.rs"); // 除外の中
    assert_eq!(fs.list_calls(), calls);
    assert_eq!(ws(&h).index.as_ref().unwrap().len(), len);
    assert_eq!(h.state.ws.listings, listings);
}

#[test]
fn rel_dir_in_ignores_case_and_rejects_outside_paths() {
    let root = Path::new(r"C:\W");
    assert_eq!(rel_dir_in(root, Path::new(r"c:\w")), Some(String::new()));
    assert_eq!(
        rel_dir_in(root, Path::new(r"C:\w\Src\a")),
        Some("Src/a".to_string())
    );
    assert_eq!(rel_dir_in(root, Path::new(r"C:\x")), None);
    assert_eq!(rel_dir_in(root, Path::new(r"C:\")), None);
}

// ---- 描画（R-09） -------------------------------------------------------------------------------

#[test]
fn paint_with_a_workspace_and_quick_open_does_not_panic_and_probes() {
    let (mut h, w, _fs) = setup();
    open_ws(&mut h, &w, r"C:\w");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    h.char_input(&w, "rs");
    paint_full(&mut h, &w);
    let p = h.probe_quick_open().unwrap();
    assert!(p.open);
    assert_eq!((p.items.len(), p.item_rects.len()), (3, 3));
    let t = h.probe_tree().unwrap();
    assert_eq!(t.root.as_deref(), Some("w"));
    assert_eq!(t.index, "complete");
    assert_eq!(
        w.ime.enable_calls.borrow().last(),
        Some(&true),
        "入力欄で IME を使う"
    );
}

// ---- 設定：除外対象の変更（SF15、T020） ---------------------------------------------------------

#[test]
fn sf15_changing_exclude_replaces_rules_discards_index_and_reloads_loaded_folders() {
    let (mut h, w, fs) = setup();
    fs.put(r"C:\w\target\out.bin", "");
    open_ws(&mut h, &w, r"C:\w");
    expand_wait(&mut h, &w, r"C:\w\src");
    ctrl_p(&mut h, &w);
    wait(&mut h, &w, |h| index_state(h) == Some(IndexState::Complete));
    assert!(names(&h).iter().any(|n| n == "target"));
    let before = h.state.ws.listings;
    let old = h.state.settings.clone();
    let mut new = old.clone();
    new.exclude = vec!["target".to_owned()];
    crate::settings_flow::apply_changes(&mut h, &w, &old, new);
    assert!(ws(&h).rules.is_excluded("", "target"));
    assert!(ws(&h).rules.is_excluded("", ".git"));
    assert!(ws(&h).index.is_none(), "名前一覧は捨てる");
    assert_eq!(h.state.ws.listings, before + 2, "ルートと src を読み直す");
    wait(&mut h, &w, |h| ws(h).pending.is_empty());
    assert!(!names(&h).iter().any(|n| n == "target"));
    assert!(names(&h).iter().any(|n| n == "main.rs"), "src は開いたまま");
}
