//! ワークスペース内のファイル操作（contracts/ui-app-fileops.md §4）。

use super::*;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ulide_core::workspace::{ExcludeRules, NameIndex, Workspace};
use ulide_platform::fake::{FakeFs, FakeOp, FakePaths, FakeRecycle, FakeWindow};
use ulide_platform::ui::{
    KeyEvent, MenuOutcome, MouseButton, MouseEvent, MouseKind, PointDip, SizeDip, WindowHandler,
};
use ulide_ui::LIGHT;

use crate::workers::Lane;

const WS: &str = r"C:\ws";
const SRC: &str = r"C:\ws\src";
const MAIN: &str = r"C:\ws\src\main.rs";
const LIB: &str = r"C:\ws\src\lib.rs";
const B: &str = r"C:\ws\b.txt";

struct App {
    handler: AppHandler,
    win: FakeWindow,
    fs: Arc<FakeFs>,
    recycle: Arc<FakeRecycle>,
}

impl App {
    fn new() -> Self {
        let fs = Arc::new(FakeFs::new());
        fs.put(MAIN, "fn main() {}\n");
        fs.put(LIB, "fn lib() {}\n");
        fs.put(B, "b\n");
        let recycle = Arc::new(FakeRecycle::new(fs.clone()));
        let mut handler = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::new()),
            recycle.clone(),
        );
        let win = FakeWindow::default();
        handler.resized(&win, SizeDip { w: 800.0, h: 600.0 });
        workspace_flow::on_picked(&mut handler, &win, PathBuf::from(WS));
        let mut app = Self {
            handler,
            win,
            fs,
            recycle,
        };
        app.wait(|h| {
            h.state
                .ws
                .workspace
                .as_ref()
                .is_some_and(|w| w.pending.is_empty())
        });
        app
    }

    fn wait(&mut self, mut condition: impl FnMut(&AppHandler) -> bool) {
        let start = Instant::now();
        while !condition(&self.handler) {
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "timed out: tree={:?}, doc={:?}",
                self.handler.probe_tree(),
                self.handler.probe_doc()
            );
            self.handler.notified(&self.win);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn idle(&mut self) {
        self.wait(|h| {
            h.state.tree_op.is_none()
                && h.state.tree_aux.select.is_none()
                && h.state
                    .ws
                    .workspace
                    .as_ref()
                    .is_some_and(|w| w.pending.is_empty())
                && !h.state.flow.is_loading()
                && !h.state.flow.is_saving()
        });
    }

    fn ws(&self) -> &Workspace {
        self.handler.state.ws.workspace.as_ref().unwrap()
    }

    fn id(&self, p: &str) -> NodeId {
        self.ws().tree.node_by_path(Path::new(p)).unwrap()
    }

    fn select(&mut self, p: &str) {
        let node = self.id(p);
        let st = &mut self.handler.state;
        st.tree_view
            .select(node, &st.ws.workspace.as_ref().unwrap().tree);
    }

    fn selected(&self) -> PathBuf {
        selected_path(&self.handler).expect("selected tree row")
    }

    fn expand_src(&mut self) {
        let id = self.id(SRC);
        workspace_flow::expand(&mut self.handler, &self.win, id);
        self.idle();
    }

    fn key(&mut self, vk: u16, ctrl: bool, shift: bool, alt: bool) -> bool {
        self.handler.key_down(
            &self.win,
            KeyEvent {
                vk,
                ctrl,
                shift,
                alt,
                repeat: false,
                composing: false,
            },
        )
    }

    fn dispatch(&mut self, cmd: Command) {
        self.handler.dispatch(cmd, &self.win);
    }

    fn enter_name(&mut self, name: &str) {
        self.key(b'A' as u16, true, false, false);
        self.handler.char_input(&self.win, name);
        assert!(self.key(0x0D, false, false, false));
    }

    fn editing(&mut self) {
        self.wait(|h| h.state.tree_view.is_editing());
    }

    fn open(&mut self, path: &str) {
        self.handler.flow_in(
            FlowIn::CmdOpenPath(PathBuf::from(path), OpenFrom::Tree),
            &self.win,
        );
    }

    fn tab(&self, path: &str) -> TabId {
        let st = &self.handler.state;
        st.tabs
            .find_by_path(Path::new(path), &*st.paths)
            .expect("open tab")
    }

    fn dialog(&self) -> Option<&'static str> {
        self.handler.probe_doc().and_then(|p| p.dialog)
    }

    fn wait_dialog(&mut self, id: &str) {
        self.wait(|h| h.probe_doc().is_some_and(|p| p.dialog == Some(id)));
    }

    fn answer(&mut self, tag: u32, result: DialogResult) {
        self.handler.dialog_done(&self.win, tag, result);
    }

    fn click(&mut self, pos: PointDip, button: MouseButton) {
        self.handler.mouse(
            &self.win,
            MouseEvent {
                kind: MouseKind::Down,
                button,
                pos,
                ctrl: false,
                shift: false,
                time_ms: 1_000,
            },
        );
    }
}

#[test]
fn wf01_wf02_create_in_an_unloaded_parent_and_open_new_file() {
    let mut a = App::new();
    a.select(SRC);
    assert_eq!(a.ws().tree.state(a.id(SRC)), DirState::NotLoaded);
    assert!(a.key(b'N' as u16, true, false, true));
    assert!(matches!(
        a.handler.state.tree_op.as_ref().unwrap().phase,
        Phase::Loading { .. }
    ));
    a.editing();
    assert_eq!(a.ws().tree.state(a.id(SRC)), DirState::Loaded);
    a.enter_name("new.rs");
    a.idle();
    let p = Path::new(r"C:\ws\src\new.rs");
    assert_eq!(a.fs.get(p), Some(Vec::new()));
    assert_eq!(a.fs.op_count(FakeOp::CreateFile), 1);
    assert_eq!(a.selected(), p);
    assert_eq!(
        a.handler.state.tabs.active().unwrap().path.as_deref(),
        Some(p)
    );
    assert_eq!(a.handler.state.shell.focus(), Area::Editor);

    a.select(SRC);
    a.dispatch(Command::TreeNewFile);
    assert!(
        a.handler.state.tree_view.is_editing(),
        "loaded parent starts immediately"
    );
    a.key(0x1B, false, false, false);
    assert!(a.handler.state.tree_op.is_none());
}

#[test]
fn wf03_wf26_create_folder_select_it_and_return_to_idle() {
    let mut a = App::new();
    assert!(a.key(b'N' as u16, true, true, true));
    a.enter_name("newdir");
    a.idle();
    let p = Path::new(r"C:\ws\newdir");
    assert!(a.fs.file(p).unwrap().is_dir);
    assert_eq!(a.selected(), p);
    assert_eq!(a.handler.state.shell.focus(), Area::Tree);
    assert_eq!(a.handler.probe_tree().unwrap().op, "none");
    let workers = a.handler.state.workers.as_ref().unwrap();
    assert!(workers.is_started(Lane::Io) && workers.is_started(Lane::Scan));
    a.win.invalidations.borrow_mut().clear();
    a.win.timer_log.borrow_mut().clear();
    let list_count = a.fs.list_calls();
    for _ in 0..3 {
        a.handler.notified(&a.win);
    }
    assert!(a.win.invalidations.borrow().is_empty());
    assert!(a.win.timer_log.borrow().is_empty());
    assert_eq!(a.fs.list_calls(), list_count);
}

#[test]
fn wf04_wf05_rejected_names_do_not_start_an_io_job_and_restore_input() {
    let mut a = App::new();
    a.expand_src();
    a.select(SRC);
    a.dispatch(Command::TreeNewFile);
    for (input, reason) in [("CON", "Reserved"), ("Main.rs", "Duplicate")] {
        a.enter_name(input);
        let p = a.handler.probe_doc().unwrap();
        assert_eq!(p.dialog, Some("E-202"));
        assert_eq!(p.dialog_reason, Some(reason));
        assert!(
            !a.handler
                .state
                .workers
                .as_ref()
                .unwrap()
                .is_started(Lane::Io)
        );
        assert!(a.fs.op_calls().is_empty());
        a.answer(NAME_ERROR_TAG, DialogResult::Button(messages::BTN_OK));
        let editing = a.handler.probe_tree().unwrap().editing.unwrap();
        assert_eq!(editing.chars, input.len());
        assert_eq!(a.handler.state.shell.focus(), Area::Tree);
    }
}

#[test]
fn wf06_wf07_rename_changes_case_and_preserves_dirty_tab_and_syntax() {
    let mut a = App::new();
    a.expand_src();
    a.open(MAIN);
    a.idle();
    let id = a.tab(MAIN);
    a.handler.char_input(&a.win, "changed");
    assert!(a.handler.state.tabs.get(id).unwrap().is_dirty());
    for (from, name, expected_rust) in [
        (MAIN, "Main.rs", true),
        (r"C:\ws\src\Main.rs", "next.txt", false),
    ] {
        let to = Path::new(SRC).join(name);
        a.select(from);
        a.dispatch(Command::TreeRename);
        a.enter_name(name);
        a.idle();
        let t = a.handler.state.tabs.get(id).unwrap();
        assert_eq!(t.path.as_deref(), Some(to.as_path()));
        assert!(t.is_dirty());
        assert_eq!(t.highlighter.is_rust(), expected_rust);
        assert!(!a.fs.exists(Path::new(from)));
        assert_eq!(a.selected(), to);
    }
}

#[test]
fn wf08_rename_directory_updates_tabs_and_completed_index_or_discards_building_index() {
    for building in [false, true] {
        let mut a = App::new();
        a.expand_src();
        a.open(MAIN);
        a.idle();
        let id = a.tab(MAIN);
        let mut index = NameIndex::new();
        index.insert("src", "main.rs");
        if !building {
            index.finish(false);
        }
        a.handler.state.ws.workspace.as_mut().unwrap().index = Some(index);
        a.select(SRC);
        a.dispatch(Command::TreeRename);
        a.enter_name("source");
        a.idle();
        let moved = Path::new(r"C:\ws\source\main.rs");
        assert_eq!(
            a.handler.state.tabs.get(id).unwrap().path.as_deref(),
            Some(moved)
        );
        assert!(
            a.ws().tree.node_by_path(moved).is_some(),
            "expanded subtree stays"
        );
        if building {
            assert!(a.ws().index.is_none());
        } else {
            let index = a.ws().index.as_ref().unwrap();
            let result = index.query("main.rs", 10);
            assert_eq!(result.cands.len(), 1);
            assert_eq!(index.rel_dir(&result.cands[0]), "source");
        }
    }
}

#[test]
fn wf09_wf10_wf11_recycle_confirms_dirty_children_and_moves_selection() {
    let mut a = App::new();
    a.expand_src();
    a.open(MAIN);
    a.idle();
    let id = a.tab(MAIN);
    a.handler.char_input(&a.win, "dirty");
    a.select(SRC);
    a.dispatch(Command::TreeDelete);
    let p = a.handler.probe_doc().unwrap();
    assert_eq!(p.dialog, Some("C-007"));
    assert_eq!(p.dialog_folder, Some(true));
    assert_eq!(p.dialog_unsaved, Some(1));
    assert!(a.handler.ctx().tree_busy);
    a.answer(DELETE_CONFIRM_TAG, DialogResult::Cancelled);
    assert!(!a.handler.ctx().tree_busy);
    assert!(a.recycle.calls().is_empty());
    assert_eq!(a.selected(), Path::new(SRC));

    a.dispatch(Command::TreeDelete);
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_RECYCLE),
    );
    assert!(a.ws().tree.is_deleting(a.id(SRC)));
    a.idle();
    assert_eq!(a.recycle.recycled(), [PathBuf::from(SRC)]);
    let tab = a.handler.state.tabs.get(id).unwrap();
    assert!(tab.missing && tab.is_dirty());
    assert!(a.ws().tree.node_by_path(Path::new(SRC)).is_none());
    assert_eq!(a.selected(), Path::new(B));
    assert_eq!(a.handler.state.shell.focus(), Area::Tree);
}

#[test]
fn wf12_wf13_permanent_delete_needs_the_distinct_second_confirmation() {
    let mut a = App::new();
    a.select(B);
    a.recycle.script(B, Ok(RecycleOutcome::CannotRecycle));

    a.dispatch(Command::TreeDelete);
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_RECYCLE),
    );
    a.wait_dialog("C-008");
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_DELETE_PERMANENT),
    );
    assert_eq!(a.dialog(), Some("C-008"));
    assert!(a.fs.exists(Path::new(B)));
    assert_eq!(a.fs.op_count(FakeOp::DeletePermanent), 0);
    a.answer(PERMANENT_CONFIRM_TAG, DialogResult::Cancelled);
    assert!(a.fs.exists(Path::new(B)));
    assert_eq!(a.fs.op_count(FakeOp::DeletePermanent), 0);

    a.dispatch(Command::TreeDelete);
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_RECYCLE),
    );
    a.wait_dialog("C-008");
    assert_eq!(a.fs.op_count(FakeOp::DeletePermanent), 0);
    a.answer(
        PERMANENT_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_DELETE_PERMANENT),
    );
    a.idle();
    assert!(!a.fs.exists(Path::new(B)));
    assert_eq!(a.fs.op_count(FakeOp::DeletePermanent), 1);
}

#[test]
fn wf14_partial_permanent_delete_marks_only_files_actually_removed() {
    let mut a = App::new();
    a.expand_src();
    a.open(LIB);
    a.open(MAIN);
    a.idle();
    a.fs.set_readonly(Path::new(MAIN), true);
    a.recycle.script(SRC, Ok(RecycleOutcome::CannotRecycle));
    a.select(SRC);
    a.dispatch(Command::TreeDelete);
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_RECYCLE),
    );
    a.wait_dialog("C-008");
    a.answer(
        PERMANENT_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_DELETE_PERMANENT),
    );
    a.wait_dialog("E-203");
    a.idle();
    assert!(!a.fs.exists(Path::new(LIB)));
    assert!(a.fs.exists(Path::new(MAIN)));
    assert!(a.ws().tree.node_by_path(Path::new(LIB)).is_none());
    assert!(a.ws().tree.node_by_path(Path::new(MAIN)).is_some());
    assert!(a.handler.state.tabs.get(a.tab(LIB)).unwrap().missing);
    assert!(!a.handler.state.tabs.get(a.tab(MAIN)).unwrap().missing);
    assert_eq!(
        a.handler.probe_doc().unwrap().dialog_kind,
        Some("PermissionDenied")
    );
    a.answer(OP_ERROR_TAG, DialogResult::Button(messages::BTN_OK));
    assert_eq!(a.handler.state.shell.focus(), Area::Tree);
}

#[test]
fn wf15_wf16_rename_failures_preserve_tabs_and_reload_the_parent() {
    for (kind, remove) in [("Locked", false), ("NotFound", true)] {
        let mut a = App::new();
        a.expand_src();
        a.open(MAIN);
        a.idle();
        let id = a.tab(MAIN);
        if remove {
            a.fs.remove(Path::new(MAIN));
        } else {
            a.fs.lock(Path::new(MAIN));
        }
        a.select(MAIN);
        a.dispatch(Command::TreeRename);
        a.enter_name("moved.rs");
        a.wait_dialog("E-203");
        a.idle();
        assert_eq!(a.handler.probe_doc().unwrap().dialog_kind, Some(kind));
        let tab = a.handler.state.tabs.get(id).unwrap();
        assert_eq!(tab.path.as_deref(), Some(Path::new(MAIN)));
        assert!(!tab.missing);
        assert_eq!(a.selected(), Path::new(if remove { SRC } else { MAIN }));
    }
}

#[test]
fn create_races_and_internal_failures_use_their_own_dialog_ids() {
    for (kind, dialog) in [
        (ErrorKind::AlreadyExists, "E-203"),
        (ErrorKind::Internal, "E-901"),
    ] {
        let mut a = App::new();
        a.dispatch(Command::TreeNewFile);
        let p = Path::new(r"C:\ws\new.rs");
        a.fs.fail_op(p, FakeOp::CreateFile, Some(kind));
        a.enter_name("new.rs");
        a.wait_dialog(dialog);
        a.idle();
        assert_eq!(
            a.handler.probe_doc().unwrap().dialog_kind,
            Some(kind.name())
        );
        assert_eq!(a.selected(), Path::new(WS));
        // 操作の失敗は種類とコードだけ記録する（`Internal` はパニックフックの担当）
        let want = u64::from(kind != ErrorKind::Internal);
        assert_eq!(a.handler.state.errlog.stats().records, want, "{kind:?}");
    }
}

#[test]
fn wf17_busy_disables_mutations_without_blocking_navigation_or_open() {
    let mut a = App::new();
    a.select(SRC);
    a.dispatch(Command::TreeRename);
    assert!(a.handler.ctx().tree_busy);
    assert!(!Command::TreeNewFolder.is_enabled(&a.handler.ctx()));
    assert!(!Command::TreeDelete.is_enabled(&a.handler.ctx()));
    a.enter_name("source");
    assert!(a.handler.ctx().tree_busy);
    a.key(0x71, false, false, false); // F2
    a.key(0x2E, false, false, false); // Delete
    a.key(b'N' as u16, true, false, true);
    assert_eq!(a.dialog(), None);
    assert!(a.key(0x28, false, false, false)); // Down to b.txt
    assert_eq!(a.selected(), Path::new(B));
    assert!(a.key(0x0D, false, false, false));
    assert!(a.handler.state.flow.is_loading());
    a.idle();
    assert_eq!(a.fs.op_calls().len(), 1);
    assert_eq!(a.handler.state.tabs.active_id(), Some(a.tab(B)));
}

#[test]
fn wf18_deferred_saves_restart_at_new_path_and_keep_the_close_continuation() {
    let mut a = App::new();
    a.expand_src();
    a.open(MAIN);
    a.idle();
    let id = a.tab(MAIN);
    a.handler.char_input(&a.win, "dirty");
    a.select(MAIN);
    a.dispatch(Command::TreeRename);
    a.enter_name("moved.rs");
    a.dispatch(Command::FileSave);
    assert!(a.fs.writes().is_empty());
    a.dispatch(Command::TabCloseId(id.0));
    assert_eq!(a.dialog(), Some("C-004"));
    a.answer(
        crate::file_flow::CLOSE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_SAVE_CLOSE),
    );
    let pending = &a.handler.state.tree_op.as_ref().unwrap().deferred_saves;
    assert_eq!(pending, &[(id, AfterSave::CloseFlow)]);
    a.idle();
    assert!(!a.fs.exists(Path::new(MAIN)));
    assert_eq!(a.fs.writes()[0].path, Path::new(r"C:\ws\src\moved.rs"));
    assert!(a.handler.state.tabs.get(id).is_none());
}

#[test]
fn an_overwrite_retried_after_rename_does_not_recreate_the_old_path() {
    let mut a = App::new();
    a.expand_src();
    a.open(MAIN);
    a.idle();
    a.handler.char_input(&a.win, "dirty");
    a.dispatch(Command::FileSave);
    a.dispatch(Command::FileSave);
    assert!(a.handler.state.flow.is_saving());
    a.select(MAIN);
    a.dispatch(Command::TreeRename);
    a.enter_name("moved.rs");
    a.idle();
    let writes = a.fs.writes();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].path, Path::new(MAIN));
    assert_eq!(writes[1].path, Path::new(r"C:\ws\src\moved.rs"));
    assert!(!a.fs.exists(Path::new(MAIN)));
}

#[test]
fn wf19_earlier_fifo_load_is_renamed_when_its_tab_becomes_visible() {
    let mut a = App::new();
    a.expand_src();
    a.open(MAIN);
    assert!(a.handler.state.flow.is_loading());
    a.select(MAIN);
    a.dispatch(Command::TreeRename);
    a.enter_name("moved.rs");
    a.idle();
    assert_eq!(
        a.handler.state.tabs.active().unwrap().path.as_deref(),
        Some(Path::new(r"C:\ws\src\moved.rs"))
    );
}

#[test]
fn earlier_fifo_load_is_marked_missing_if_the_file_is_recycled_before_it_finishes() {
    let mut a = App::new();
    a.expand_src();
    a.open(MAIN);
    assert!(a.handler.state.flow.is_loading());
    a.select(MAIN);
    a.dispatch(Command::TreeDelete);
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_RECYCLE),
    );
    a.idle();
    assert!(a.handler.state.tabs.get(a.tab(MAIN)).unwrap().missing);
}

#[test]
fn wf20_clicking_editor_commits_name_but_deactivation_preserves_input() {
    let mut a = App::new();
    a.dispatch(Command::TreeNewFolder);
    a.handler.char_input(&a.win, "from-blur");
    a.handler.focus_changed(&a.win, false);
    assert!(a.handler.state.tree_view.is_editing());
    assert!(a.fs.op_calls().is_empty());
    a.click(PointDip { x: 500.0, y: 120.0 }, MouseButton::Left);
    a.idle();
    assert!(a.fs.file(Path::new(r"C:\ws\from-blur")).unwrap().is_dir);
    assert_eq!(a.handler.state.shell.focus(), Area::Editor);
}

#[test]
fn wf21_wf22_wf23_wf28_menu_operations_show_tree_copy_open_and_keep_undo_local() {
    let mut a = App::new();
    a.expand_src();
    a.select(MAIN);
    a.dispatch(Command::ViewToggleTree);
    assert!(!a.handler.state.shell.panels().tree_visible);
    a.dispatch(Command::TreeRename);
    assert!(a.handler.state.shell.panels().tree_visible);
    assert_eq!(a.handler.state.shell.focus(), Area::Tree);
    assert!(a.handler.state.tree_view.is_editing());
    a.key(0x1B, false, false, false);

    let row = a.handler.state.tree_view.row_rect(a.id(MAIN)).unwrap();
    a.click(
        PointDip {
            x: row.x + 20.0,
            y: row.y + 5.0,
        },
        MouseButton::Right,
    );
    let popup = a.handler.probe_popup().unwrap();
    assert_eq!(popup.owner, "tree");
    assert_eq!(popup.items.len(), 6);
    a.handler.menu_result(&a.win, MenuOutcome::Selected(6));
    assert_eq!(a.win.clipboard().get_text().unwrap().as_deref(), Some(MAIN));
    assert_eq!(
        a.handler.probe_doc().unwrap().clipboard_len,
        Some(MAIN.chars().count())
    );
    assert!(a.key(0x79, false, true, false)); // Shift+F10
    a.handler.menu_result(&a.win, MenuOutcome::Selected(1));
    a.idle();
    assert_eq!(a.handler.state.tabs.active_id(), Some(a.tab(MAIN)));

    a.handler.char_input(&a.win, "dirty");
    a.handler.state.shell.set_focus(Area::Tree);
    a.key(b'Z' as u16, true, false, false);
    assert!(a.handler.state.tabs.get(a.tab(MAIN)).unwrap().is_dirty());
}

#[test]
fn wf24_recreation_reuses_missing_tab_and_an_unedited_missing_tab_requests_confirmation() {
    let mut a = App::new();
    a.open(B);
    a.idle();
    let id = a.tab(B);
    a.select(B);
    a.dispatch(Command::TreeDelete);
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_RECYCLE),
    );
    a.idle();
    assert!(a.handler.state.tabs.get(id).unwrap().missing);
    a.dispatch(Command::TabCloseId(id.0));
    assert_eq!(a.dialog(), Some("C-004"));
    a.answer(crate::file_flow::CLOSE_CONFIRM_TAG, DialogResult::Cancelled);

    a.select(WS);
    a.dispatch(Command::TreeNewFile);
    a.enter_name("b.txt");
    a.idle();
    assert_eq!(a.handler.state.tabs.active_id(), Some(id));
    assert_eq!(a.handler.state.tabs.len(), 1);
    assert!(!a.handler.state.tabs.get(id).unwrap().missing);
}

#[test]
fn saving_a_missing_file_clears_its_status_and_reloads_the_tree() {
    let mut a = App::new();
    a.open(B);
    a.idle();
    let id = a.tab(B);
    a.select(B);
    a.dispatch(Command::TreeDelete);
    a.answer(
        DELETE_CONFIRM_TAG,
        DialogResult::Button(messages::BTN_RECYCLE),
    );
    a.idle();
    a.dispatch(Command::FileSave);
    a.idle();
    assert!(a.fs.exists(Path::new(B)));
    assert!(a.ws().tree.node_by_path(Path::new(B)).is_some());
    assert!(!a.handler.state.tabs.get(id).unwrap().missing);
}

#[test]
fn wf25_workspace_replaced_during_rename_updates_only_tabs() {
    let mut a = App::new();
    a.expand_src();
    a.open(MAIN);
    a.idle();
    let id = a.tab(MAIN);
    a.select(MAIN);
    a.dispatch(Command::TreeRename);
    a.enter_name("moved.rs");
    let rev = a.ws().rev + 1;
    a.handler.state.ws.workspace = Some(Workspace::new(
        PathBuf::from(r"C:\other"),
        Arc::new(ExcludeRules::default()),
        rev,
    ));
    a.handler.state.tree_view.clear();
    on_workspace_replaced(&mut a.handler, &a.win);
    let listing_count = a.fs.list_calls();
    a.idle();
    assert_eq!(a.ws().tree.root_path(), Path::new(r"C:\other"));
    assert_eq!(a.fs.list_calls(), listing_count);
    assert_eq!(
        a.handler.state.tabs.get(id).unwrap().path.as_deref(),
        Some(Path::new(r"C:\ws\src\moved.rs"))
    );
}

#[test]
fn an_external_removal_of_the_renamed_row_ends_the_operation() {
    use ulide_platform::watch::{Change, ChangeKind};
    let mut a = App::new();
    a.expand_src();
    a.select(LIB);
    a.dispatch(Command::TreeRename);
    assert!(a.handler.state.tree_view.is_editing());
    // 名前入力の最中に、その項目が外で消えて一覧が更新される（単位 #10）
    a.fs.remove(Path::new(LIB));
    let change = Change {
        rel: PathBuf::from(r"src\lib.rs"),
        kind: ChangeKind::Removed,
    };
    workspace_flow::apply_watch_changes(&mut a.handler, &a.win, &[change], false);
    a.wait(|h| h.state.tree_op.is_none());
    assert!(!a.handler.state.tree_view.is_editing());
    // 次の名前変更を始められる
    a.select(MAIN);
    a.dispatch(Command::TreeRename);
    assert!(a.handler.state.tree_view.is_editing());
    assert!(a.handler.state.tree_op.is_some());
}
