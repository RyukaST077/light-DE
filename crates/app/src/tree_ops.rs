//! ツリーのファイル操作（作成・名前変更・削除）の流れ（単位 #9：data-model §4、research R-03・R-04・R-07〜R-09・
//! R-11・R-13、contracts/ui-app-fileops.md §4）。
//!
//! - 同時に 1 つ（`AppState.tree_op`。`Some` の間は作成・名前変更・削除を無効：R-11、A-001）。
//! - ディスクの操作は `Lane::Io`（読み込み・保存と同じ FIFO：R-03）。結果の後は親を単位 #8 の読み込み直しで
//!   表示し直し、完了で対象を選ぶ（成功・失敗とも同じ経路：R-04、A-024）。
//! - 項目はパスで持つ（読み込み直しの作り直しで `NodeId` が付け替わるため）。
//! - 名前・パスはログ・probe に出さない（原則 V）。

use std::path::{Path, PathBuf};

use ulide_core::CoreError;
use ulide_core::syntax::Highlighter;
use ulide_core::tabs::TabId;
use ulide_core::workspace::delete::{self, DeletePlan};
use ulide_core::workspace::name::{self, NameReason};
use ulide_core::workspace::{DirState, IndexState, NodeId, NodeKind, ROOT, escape_display};
use ulide_platform::ErrorKind;
use ulide_platform::fs::RecycleOutcome;
use ulide_platform::ui::{DialogRequest, DialogResult, PerfMark, Window};
use ulide_ui::{Area, Command, EditTarget, messages};

use crate::controller::{AppHandler, TreeDialogDetails};
use crate::file_flow::{AfterSave, FlowIn, OpenFrom};
use crate::workers::{EntryKind, Job};
use crate::workspace_flow;

/// E-202 の tag（R-13、A-028。単位 #8 の 9・10 の次）。
pub const NAME_ERROR_TAG: u32 = 11;
/// ごみ箱へ移動する前の確認（C-007、SCR-012）。
pub const DELETE_CONFIRM_TAG: u32 = 12;
/// ごみ箱に移動できなかった後の再確認（C-008、SCR-013）。
pub const PERMANENT_CONFIRM_TAG: u32 = 13;
/// OS のエラー（E-203／E-901、FR-019）。
pub const OP_ERROR_TAG: u32 = 14;
/// ツリーの操作の依頼番号の始まり（`FileFlow` の 1〜・ワークスペースの `1 << 61`・検索の `1 << 62` と重ならない）。
const OP_REQ_BASE: u64 = 1 << 60;

/// 実行中の操作の種類。
#[derive(Debug)]
enum RunKind {
    Create(EntryKind),
    Rename { is_dir: bool },
    Recycle(DeletePlan),
    Permanent { is_dir: bool },
}

/// 削除の確認から読み込み直しまで使う対象（BRL-010）。
#[derive(Debug)]
struct DeleteTarget {
    node: PathBuf,
    parent: PathBuf,
    select_after: Option<PathBuf>,
    plan: DeletePlan,
}

/// `TreeOpState` の段階（data-model §4.2）。
#[derive(Debug)]
enum Phase {
    /// 作成先の読み込みの完了を待っている（A-008）。完了で名前入力を出す。
    Loading {
        parent: PathBuf,
        kind: EntryKind,
    },
    /// 名前入力中（E-202 の表示中を含む）。
    Editing {
        target: EditTarget,
    },
    ConfirmDelete(DeleteTarget),
    ConfirmPermanent(DeleteTarget),
    /// ディスクの操作の結果を待っている。`node` は対象（作成は新しいパス、名前変更は元のパス）、`parent` は
    /// 読み込み直すフォルダ、`select_after` は完了後に選ぶ項目。
    Running {
        req: u64,
        kind: RunKind,
        node: PathBuf,
        parent: PathBuf,
        select_after: Option<PathBuf>,
    },
}

/// E-202 の OK の後に戻す名前入力（対象の項目はパスで持ち、戻すときに引き直す）。
#[derive(Debug)]
struct PendingEdit {
    target: EditTarget,
    path: PathBuf,
    text: String,
}

/// 実パスの追加確認が終わったときに反映する削除の結果（A-011・A-020）。
#[derive(Debug)]
struct PendingRemoval {
    result: Result<(), CoreError>,
    affected: Vec<(PathBuf, bool)>,
}

/// ツリーの操作 1 つ分の状態（data-model §4.2）。
#[derive(Debug)]
pub struct TreeOpState {
    /// 開始時のワークスペースの版（置き換えられたらツリーへの反映を捨てる）
    rev: u64,
    phase: Phase,
    /// 実行中に指示された対象（配下）のタブの保存（A-006）。結果の反映の後に順に保存する
    deferred_saves: Vec<(TabId, AfterSave)>,
    /// E-202 の OK の後に戻す入力
    pending_edit_error: Option<PendingEdit>,
    pending_removal: Option<PendingRemoval>,
}

impl TreeOpState {
    fn new(rev: u64, phase: Phase) -> Self {
        Self {
            rev,
            phase,
            deferred_saves: Vec::new(),
            pending_edit_error: None,
            pending_removal: None,
        }
    }
}

/// 操作の後の選択（親の読み込み直しの完了を待つ：R-04）。`target` が無い・表示されない（除外：A-009）なら親。
#[derive(Debug)]
struct PendingSelect {
    rev: u64,
    parent: PathBuf,
    target: Option<PathBuf>,
    open: Option<PathBuf>,
    reload_after_current: bool,
}

/// 操作をまたいで持つ小さな状態（依頼番号・操作の後の選択）。起動時はゼロ（原則 III）。
#[derive(Debug, Default)]
pub struct TreeOpsAux {
    seq: u64,
    select: Option<PendingSelect>,
}

fn invalidate_tree(h: &AppHandler, win: &dyn Window) {
    if let Some(r) = h.state.shell.tree_rect() {
        win.invalidate(Some(r));
    }
}

fn next_req(h: &mut AppHandler) -> u64 {
    h.state.tree_aux.seq += 1;
    OP_REQ_BASE + h.state.tree_aux.seq
}

/// 表示用のパスの UTF-16 の長さ（`\\?\` を除く：`name::validate` の `parent_path_utf16`）。
fn display_len(p: &Path) -> usize {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).encode_utf16().count()
}

fn normalized(h: &AppHandler, p: PathBuf) -> PathBuf {
    h.state.paths.normalize(&p).unwrap_or(p)
}

/// パスのコピーで使うパス（FR-022）。UNC パスは通常の `\\server\share` の形に戻す。
pub(crate) fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    }
}

/// ツリーで選択中の項目のパス（［開く］FR-021 の対象。ワークスペースが無い・未選択なら None）。
pub(crate) fn selected_path(h: &AppHandler) -> Option<PathBuf> {
    let st = &h.state;
    Some(
        st.ws
            .workspace
            .as_ref()?
            .tree
            .path_of(st.tree_view.selected()?),
    )
}

/// メニューからの操作と確認・エラー後のフォーカス（FR-020、A-019）。
pub(crate) fn focus_tree(h: &mut AppHandler, win: &dyn Window) {
    let shell = &mut h.state.shell;
    let shown = !shell.panels().tree_visible;
    if shown {
        shell.apply(&Command::ViewToggleTree);
    }
    if shell.focus() != Area::Tree || shown {
        shell.set_focus(Area::Tree);
        h.sync_view_rect();
        crate::find_flow::after_focus_change(h, win);
        win.invalidate(None);
    }
}

fn node_kind(k: EntryKind) -> NodeKind {
    match k {
        EntryKind::File => NodeKind::File,
        EntryKind::Dir => NodeKind::Dir,
    }
}

/// 操作と、直後の一覧反映が終わるまで次の変更を受け付けない（FR-024、R-04）。
pub(crate) fn busy(h: &AppHandler) -> bool {
    h.state.tree_op.is_some() || h.state.tree_aux.select.is_some()
}

// ---- 開始（作成・名前変更） --------------------------------------------------------------------

/// Ctrl+Alt+N／Ctrl+Alt+Shift+N（`dispatch(TreeNewFile／TreeNewFolder)`）：選択中のフォルダ（ファイルなら親、
/// ルートならルート）を展開し、読み込み済みなら名前入力を出す。未読み込みなら読み込みの完了を待つ（A-008、
/// WF01）。読み取り不可なら展開せずにその直下に出す（A-008）。
pub(crate) fn begin_create(h: &mut AppHandler, win: &dyn Window, kind: EntryKind) {
    if h.state.tree_op.is_some() {
        return;
    }
    let (rev, parent, path, unreadable) = {
        let st = &h.state;
        let Some(w) = st.ws.workspace.as_ref() else {
            return;
        };
        let sel = st.tree_view.selected().unwrap_or(ROOT);
        let parent = if w.tree.kind(sel) == NodeKind::File {
            w.tree.parent(sel).unwrap_or(ROOT)
        } else {
            sel
        };
        let unreadable = w.tree.state(parent) == DirState::Unreadable;
        (w.rev, parent, w.tree.path_of(parent), unreadable)
    };
    if !unreadable {
        workspace_flow::expand(h, win, parent);
    }
    h.state.tree_op = Some(TreeOpState::new(rev, Phase::Loading { parent: path, kind }));
    let loading = h
        .state
        .ws
        .workspace
        .as_ref()
        .is_some_and(|w| w.tree.state(parent) == DirState::Loading);
    if !loading {
        show_input(h, win, parent, kind);
    } else {
        h.state.tree_view.set_op("running");
    }
}

/// 名前入力を出す（`Loading` → `Editing`）。出せなければ操作を終える。
fn show_input(h: &mut AppHandler, win: &dyn Window, parent: NodeId, kind: EntryKind) {
    let st = &mut h.state;
    let target = match st.ws.workspace.as_ref() {
        Some(w) if st.tree_view.begin_new(parent, node_kind(kind), &w.tree) => {
            st.tree_view.editing_target()
        }
        _ => None,
    };
    match (target, st.tree_op.as_mut()) {
        (Some(target), Some(op)) => {
            op.phase = Phase::Editing { target };
            st.tree_view.set_op("editing");
        }
        _ => {
            st.tree_op = None;
            st.tree_view.set_op("none");
        }
    }
    invalidate_tree(h, win);
}

/// F2（`dispatch(TreeRename)`）：選択中の項目の名前入力（ルートは何もしない：E168）。
pub(crate) fn begin_rename(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    if st.tree_op.is_some() {
        return;
    }
    let Some(w) = st.ws.workspace.as_ref() else {
        return;
    };
    let Some(node) = st.tree_view.selected().filter(|&n| n != ROOT) else {
        return;
    };
    if st.tree_view.begin_rename(node, &w.tree) {
        let target = EditTarget::Rename { node };
        st.tree_op = Some(TreeOpState::new(w.rev, Phase::Editing { target }));
        st.tree_view.set_op("editing");
        invalidate_tree(h, win);
    }
}

// ---- 名前入力の結果 ----------------------------------------------------------------------------

/// Esc・空のままフォーカス喪失（`TreeAction::CancelName`：入力は `TreeView` が外し済み）。
pub(crate) fn cancel_name(h: &mut AppHandler, win: &dyn Window) {
    if matches!(
        h.state.tree_op.as_ref().map(|o| &o.phase),
        Some(Phase::Editing { .. })
    ) {
        h.state.tree_op = None;
        h.state.tree_view.set_op("none");
    }
    invalidate_tree(h, win);
}

/// 確定の入力（検証の材料）。
struct Commit {
    rev: u64,
    parent: PathBuf,
    /// 名前変更の元のパス（新規は None）
    from: Option<(PathBuf, bool)>,
    /// E-202 の後に戻す項目のパス（新規は作成先、名前変更は対象）
    edit_path: PathBuf,
    result: Result<(), NameReason>,
    unchanged: bool,
}

fn prepare_commit(h: &AppHandler, target: EditTarget, name: &str) -> Option<Commit> {
    let st = &h.state;
    let w = st.ws.workspace.as_ref()?;
    let t = &w.tree;
    let (parent, old) = match target {
        EditTarget::NewFile { parent } | EditTarget::NewFolder { parent } => (parent, None),
        EditTarget::Rename { node } => (t.parent(node)?, Some(node)),
    };
    let old_name = old.map(|n| t.name(n));
    let parent_path = t.path_of(parent);
    let parent_norm = normalized(h, parent_path.clone());
    let result = name::validate(
        &mut t.children(parent).iter().map(|&c| t.name(c)),
        name,
        old_name,
        display_len(&parent_norm),
    );
    Some(Commit {
        rev: w.rev,
        parent: parent_path.clone(),
        from: old.map(|n| (t.path_of(n), t.kind(n) != NodeKind::File)),
        edit_path: old.map_or(parent_path, |n| t.path_of(n)),
        result,
        unchanged: old_name == Some(name),
    })
}

/// Enter・フォーカス喪失の確定（`TreeAction::CommitName`）：名前変更で完全に同じ名前なら何もせず閉じる（A-002）。
/// 兄弟の名前で検証し（名前変更は `renaming_from` 付き）、失敗は E-202（Job は出さない：WF04・WF05）、成功は
/// `CreateEntry`／`RenameEntry` を Io レーンへ出して `Running`（WF02・WF06）。
pub(crate) fn commit_name(h: &mut AppHandler, win: &dyn Window, target: EditTarget, name: &str) {
    let editing = h.state.tree_op.as_ref().is_some_and(|o| {
        o.pending_edit_error.is_none()
            && matches!(&o.phase, Phase::Editing { target: expected } if *expected == target)
    });
    let c = if editing {
        prepare_commit(h, target, name)
    } else {
        None
    };
    let Some(c) = c.filter(|c| !c.unchanged) else {
        // 未変更・対象が無くなった・操作中でない：何もせず閉じる
        h.state.tree_view.end_edit();
        if editing {
            h.state.tree_op = None;
            h.state.tree_view.set_op("none");
        }
        invalidate_tree(h, win);
        return;
    };
    if let Err(reason) = c.result {
        show_e202(h, win, target, c.edit_path, name, reason);
        return;
    }
    let req = next_req(h);
    let to = normalized(h, c.parent.join(name));
    let (job, kind, node) = match (target, c.from) {
        (EditTarget::Rename { .. }, Some((from, is_dir))) => {
            let from = normalized(h, from);
            let check = existing_tabs_under(h, &from);
            let job = Job::RenameEntry {
                req,
                from: from.clone(),
                to: to.clone(),
                check,
            };
            (job, RunKind::Rename { is_dir }, from)
        }
        _ => {
            let ek = if matches!(target, EditTarget::NewFolder { .. }) {
                EntryKind::Dir
            } else {
                EntryKind::File
            };
            let job = Job::CreateEntry {
                req,
                path: to.clone(),
                kind: ek,
            };
            (job, RunKind::Create(ek), to.clone())
        }
    };
    let st = &mut h.state;
    st.tree_view.end_edit();
    st.tree_view.set_op("running");
    let mut op = TreeOpState::new(
        c.rev,
        Phase::Running {
            req,
            kind,
            node,
            parent: c.parent,
            select_after: Some(to),
        },
    );
    if let Some(old) = st.tree_op.take() {
        op.deferred_saves = old.deferred_saves;
    }
    st.tree_op = Some(op);
    h.submit(win, job);
    invalidate_tree(h, win);
}

/// E-202（tag 11、probe の `dialog="E-202"`・`dialog_reason`）。入力は閉じ、OK の後に同じ文字列で戻す（T027）。
fn show_e202(
    h: &mut AppHandler,
    win: &dyn Window,
    target: EditTarget,
    path: PathBuf,
    name: &str,
    reason: NameReason,
) {
    h.state.tree_view.end_edit();
    if let Some(op) = h.state.tree_op.as_mut() {
        op.pending_edit_error = Some(PendingEdit {
            target,
            path,
            text: name.to_string(),
        });
    }
    let spec = messages::e202_task(&escape_display(name), reason);
    let req = DialogRequest::Task {
        spec,
        tag: NAME_ERROR_TAG,
    };
    h.request_tree_dialog(
        win,
        req,
        "E-202",
        None,
        TreeDialogDetails {
            reason: Some(reason.as_str()),
            ..TreeDialogDetails::default()
        },
    );
    invalidate_tree(h, win);
}

/// E-202 を閉じた（tag 11 なら処理して true）：同じ文字列で名前入力を戻し、フォーカスを入力へ（WF04、WF27）。
/// 対象が無くなっていれば操作を終える。
pub(crate) fn dialog_done(
    h: &mut AppHandler,
    win: &dyn Window,
    tag: u32,
    result: &DialogResult,
) -> bool {
    match tag {
        NAME_ERROR_TAG => restore_name(h, win),
        DELETE_CONFIRM_TAG | PERMANENT_CONFIRM_TAG => finish_confirmation(h, win, tag, result),
        OP_ERROR_TAG => focus_tree(h, win),
        _ => return false,
    }
    true
}

fn restore_name(h: &mut AppHandler, win: &dyn Window) {
    let pending = h
        .state
        .tree_op
        .as_mut()
        .and_then(|o| o.pending_edit_error.take());
    let Some(p) = pending else {
        return;
    };
    let st = &mut h.state;
    let restored = st.ws.workspace.as_ref().and_then(|w| {
        let n = w.tree.node_by_path(&p.path)?;
        let target = match p.target {
            EditTarget::NewFile { .. } => EditTarget::NewFile { parent: n },
            EditTarget::NewFolder { .. } => EditTarget::NewFolder { parent: n },
            EditTarget::Rename { .. } => EditTarget::Rename { node: n },
        };
        st.tree_view
            .restore_edit(target, &p.text, &w.tree)
            .then_some(target)
    });
    match restored {
        Some(target) => {
            if let Some(op) = st.tree_op.as_mut() {
                op.phase = Phase::Editing { target };
            }
            focus_tree(h, win);
            invalidate_tree(h, win);
        }
        None => {
            st.tree_op = None;
            st.tree_view.set_op("none");
            invalidate_tree(h, win);
        }
    }
}

/// フォーカスが `Tree` から離れた（エディタ・ターミナル、またはツリーが非表示）：名前入力を確定する（A-002、
/// WF20）。メニューバー・ウィンドウの非アクティブ化（`focus_changed(false)`）では何もしない。
pub(crate) fn check_blur(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    if !st.tree_view.is_editing() {
        return;
    }
    let left =
        matches!(st.shell.focus(), Area::Editor | Area::Terminal) || st.shell.tree_rect().is_none();
    if !left {
        return;
    }
    if let Some(a) = st.tree_view.commit_on_blur() {
        workspace_flow::on_tree_action(h, win, a);
    }
}

/// 名前入力中でフォーカスがツリーなら、キーを入力へ（Alt+F4・F6 は従来の経路：R-09）。処理したら true。
pub(crate) fn edit_key(
    h: &mut AppHandler,
    win: &dyn Window,
    e: &ulide_platform::ui::KeyEvent,
) -> bool {
    const F4: u16 = 0x73;
    const F6: u16 = 0x75;
    if !h.state.tree_view.is_editing()
        || h.state.shell.focus() != Area::Tree
        || (e.alt && e.vk == F4)
        || e.vk == F6
    {
        return false;
    }
    workspace_flow::tree_key(h, win, e)
}

/// 名前入力中でフォーカスがツリーなら、IME の通知を入力へ。処理したら true。
pub(crate) fn edit_ime(
    h: &mut AppHandler,
    win: &dyn Window,
    ev: &ulide_platform::ui::ImeEvent,
) -> bool {
    if !editing_focused(h) || !h.state.tree_view.on_ime(ev) {
        return false;
    }
    invalidate_tree(h, win);
    true
}

/// 名前入力中でフォーカスがツリーか（IME の位置合わせ・有効化）。
pub(crate) fn editing_focused(h: &AppHandler) -> bool {
    h.state.tree_view.is_editing() && h.state.shell.focus() == Area::Tree
}

// ---- 削除の確認（BRL-010、SCR-012・SCR-013） ----------------------------------------------------

/// 選択項目のごみ箱への移動を確認する（FR-012、WF09）。
pub(crate) fn begin_delete(h: &mut AppHandler, win: &dyn Window) {
    let st = &h.state;
    if st.tree_op.is_some() {
        return;
    }
    let Some(w) = st.ws.workspace.as_ref() else {
        return;
    };
    let Some(node) = st.tree_view.selected().filter(|&node| node != ROOT) else {
        return;
    };
    let Some(parent) = w.tree.parent(node) else {
        return;
    };
    let path = normalized(h, w.tree.path_of(node));
    let is_dir = w.tree.kind(node) != NodeKind::File;
    let target = DeleteTarget {
        plan: delete::plan(&path, is_dir, &st.tabs, &*st.paths),
        node: path,
        parent: w.tree.path_of(parent),
        select_after: w
            .tree
            .sibling_after_removal(node)
            .map(|id| w.tree.path_of(id)),
    };
    ask_delete(h, win, w.rev, target, false, Vec::new());
}

fn ask_delete(
    h: &mut AppHandler,
    win: &dyn Window,
    rev: u64,
    target: DeleteTarget,
    permanent: bool,
    deferred_saves: Vec<(TabId, AfterSave)>,
) {
    let details = TreeDialogDetails {
        folder: Some(target.plan.is_dir),
        unsaved: Some(target.plan.unsaved_tabs),
        ..TreeDialogDetails::default()
    };
    let (tag, id, spec, phase) = if permanent {
        (
            PERMANENT_CONFIRM_TAG,
            "C-008",
            messages::c008_task(&target.plan),
            Phase::ConfirmPermanent(target),
        )
    } else {
        (
            DELETE_CONFIRM_TAG,
            "C-007",
            messages::c007_task(&target.plan),
            Phase::ConfirmDelete(target),
        )
    };
    h.state.tree_view.set_op("confirm");
    let mut op = TreeOpState::new(rev, phase);
    op.deferred_saves = deferred_saves;
    h.state.tree_op = Some(op);
    h.request_tree_dialog(win, DialogRequest::Task { spec, tag }, id, None, details);
}

fn finish_confirmation(h: &mut AppHandler, win: &dyn Window, tag: u32, result: &DialogResult) {
    let Some(mut op) = h.state.tree_op.take() else {
        return;
    };
    let (target, permanent, accepted) = match op.phase {
        Phase::ConfirmDelete(t) if tag == DELETE_CONFIRM_TAG => (
            t,
            false,
            matches!(result, DialogResult::Button(messages::BTN_RECYCLE)),
        ),
        Phase::ConfirmPermanent(t) if tag == PERMANENT_CONFIRM_TAG => (
            t,
            true,
            matches!(result, DialogResult::Button(messages::BTN_DELETE_PERMANENT)),
        ),
        _ => {
            h.state.tree_op = Some(op);
            return;
        }
    };
    focus_tree(h, win);
    if !accepted || !same_workspace(h, op.rev) {
        h.state.tree_view.set_op("none");
        resume_saves(h, win, op.deferred_saves);
        return;
    }
    let req = next_req(h);
    let node = target.node;
    let check = existing_tabs_under(h, &node);
    let (kind, job) = if permanent {
        (
            RunKind::Permanent {
                is_dir: target.plan.is_dir,
            },
            Job::DeletePermanent {
                req,
                path: node.clone(),
                check,
            },
        )
    } else {
        (
            RunKind::Recycle(target.plan),
            Job::RecycleEntry {
                req,
                path: node.clone(),
                check,
            },
        )
    };
    set_deleting(h, win, &node, true);
    h.state.tree_view.set_op("running");
    op.phase = Phase::Running {
        req,
        kind,
        node,
        parent: target.parent,
        select_after: target.select_after,
    };
    h.state.tree_op = Some(op);
    h.submit(win, job);
}

fn paths_under<'a>(
    h: &'a AppHandler,
    node: &Path,
    candidates: impl Iterator<Item = &'a Path>,
) -> Vec<PathBuf> {
    let st = &h.state;
    let mut paths: Vec<PathBuf> = Vec::new();
    for path in candidates.filter(|path| {
        path.ancestors()
            .any(|ancestor| st.paths.same_path(ancestor, node))
    }) {
        if !paths.iter().any(|p| st.paths.same_path(p, path)) {
            paths.push(path.to_owned());
        }
    }
    paths
}

fn opened_paths(h: &AppHandler) -> impl Iterator<Item = &Path> {
    h.state
        .tabs
        .iter()
        .flat_map(|tab| [tab.path.as_deref(), tab.final_path.as_deref()])
        .flatten()
}

fn existing_tabs_under(h: &AppHandler, node: &Path) -> Vec<PathBuf> {
    // 先に Io レーンに入った読み込みは操作の結果が届く前にタブになる（A-020）。
    paths_under(h, node, opened_paths(h).chain(h.state.flow.loading_paths()))
}

fn same_workspace(h: &AppHandler, rev: u64) -> bool {
    h.state.ws.workspace.as_ref().is_some_and(|w| w.rev == rev)
}

fn set_deleting(h: &mut AppHandler, win: &dyn Window, path: &Path, on: bool) {
    if let Some(w) = h.state.ws.workspace.as_mut()
        && let Some(node) = w.tree.node_by_path(path)
    {
        w.tree.set_deleting(node, on);
        invalidate_tree(h, win);
    }
}

// ---- 読み込みの完了・結果の反映 ----------------------------------------------------------------

/// 列挙の完了（単位 #8 の `on_dir_listed` の後）：作成先の読み込み待ちなら名前入力を出し（A-008）、操作の後の
/// 選択を待っていれば対象を選んで見える位置へ（R-04）。
pub(crate) fn on_listed(h: &mut AppHandler, win: &dyn Window) {
    // 一覧の更新で名前入力の行が無くなった（外部の削除・名前変更：単位 #10）：入力はビューが外し済みなので、操作も終える
    // （終えないと `Editing` のまま残り、以降の作成・名前変更・削除が始められない）。E-202 の表示中は入力が無くて当然
    if h.state
        .tree_op
        .as_ref()
        .is_some_and(|o| matches!(o.phase, Phase::Editing { .. }) && o.pending_edit_error.is_none())
        && h.state.tree_view.editing_target().is_none()
    {
        h.state.tree_op = None;
        h.state.tree_view.set_op("none");
    }
    let waiting = match h.state.tree_op.as_ref().map(|o| &o.phase) {
        Some(Phase::Loading { parent, kind }) => Some((parent.clone(), *kind)),
        _ => None,
    };
    if let Some((parent, kind)) = waiting {
        let node = h
            .state
            .ws
            .workspace
            .as_ref()
            .map(|w| w.tree.node_by_path(&parent).map(|n| (n, w.tree.state(n))));
        match node {
            Some(Some((_, DirState::Loading))) => {}
            Some(Some((n, _))) => show_input(h, win, n, kind),
            _ => {
                h.state.tree_op = None;
                h.state.tree_view.set_op("none");
            }
        }
    }
    apply_select(h, win);
}

/// 操作の後の選択：親の読み込み直しが終わっていれば、対象（無ければ親）を選ぶ。
fn apply_select(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    let Some(ps) = st.tree_aux.select.as_ref() else {
        return;
    };
    let Some(w) = st.ws.workspace.as_ref().filter(|w| w.rev == ps.rev) else {
        st.tree_aux.select = None;
        return;
    };
    let parent = w.tree.node_by_path(&ps.parent);
    if parent.is_some_and(|p| w.tree.state(p) == DirState::Loading) {
        return; // 読み込み直しの完了を待つ
    }
    if ps.reload_after_current
        && let Some(parent) = parent
    {
        // 操作前に始まった列挙の結果は古い場合がある。操作後のディスク状態を読み直す。
        if let Some(ps) = st.tree_aux.select.as_mut() {
            ps.reload_after_current = false;
        }
        if workspace_flow::reload_dir(h, win, parent) {
            return;
        }
    }
    apply_selection(h, win, parent);
}

fn apply_selection(h: &mut AppHandler, win: &dyn Window, parent: Option<NodeId>) {
    let st = &mut h.state;
    let Some(ps) = st.tree_aux.select.take() else {
        return;
    };
    let Some(w) = st.ws.workspace.as_ref() else {
        return;
    };
    let node = ps
        .target
        .as_deref()
        .and_then(|t| w.tree.node_by_path(t))
        .or(parent);
    if let Some(n) = node {
        st.tree_view.select(n, &w.tree);
    }
    invalidate_tree(h, win);
    if let Some(path) = ps.open {
        open_created(h, win, path);
    }
}

/// ワークスペースを置き換えた：名前入力・読み込み待ち・選択待ちを捨てる（実行中の結果のタブへの反映は残す：WF25）。
pub(crate) fn on_workspace_replaced(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    st.tree_aux.select = None;
    if matches!(
        st.tree_op.as_ref().map(|o| &o.phase),
        Some(Phase::Running { .. })
    ) {
        st.tree_view.set_op("running");
    } else if let Some(op) = st.tree_op.take() {
        st.tree_view.set_op("none");
        resume_saves(h, win, op.deferred_saves);
    }
}

/// 保存の入口：実行中の操作の対象（配下）のタブなら、結果の反映の後まで待たせる（A-006、R-03、WF18）。
/// 積んだら true。
pub(crate) fn defer_save(h: &mut AppHandler, tab: TabId, then: AfterSave) -> bool {
    let st = &mut h.state;
    let Some(op) = st.tree_op.as_mut() else {
        return false;
    };
    let Phase::Running { kind, node, .. } = &op.phase else {
        return false;
    };
    if matches!(kind, RunKind::Create(_)) || !st.tabs.tabs_under(node, &*st.paths).contains(&tab) {
        return false;
    }
    if let Some((_, existing)) = op.deferred_saves.iter_mut().find(|(t, _)| *t == tab) {
        if then == AfterSave::CloseFlow {
            *existing = then;
        }
    } else {
        op.deferred_saves.push((tab, then));
    }
    true
}

/// ワーカーで実行した作成・名前変更・完全削除の結果。
pub(crate) fn on_op_done(
    h: &mut AppHandler,
    win: &dyn Window,
    req: u64,
    result: Result<(), CoreError>,
    affected: Vec<(PathBuf, bool)>,
) {
    if !running(h, req, false) {
        return;
    }
    if matches!(
        h.state.tree_op.as_ref().map(|op| &op.phase),
        Some(Phase::Running {
            kind: RunKind::Permanent { .. },
            ..
        })
    ) {
        on_removal_done(h, win, req, result, affected);
        return;
    }
    let Some(op) = h.state.tree_op.take() else {
        return;
    };
    let Phase::Running {
        kind,
        node,
        parent,
        select_after,
        ..
    } = op.phase
    else {
        return;
    };
    h.state.tree_view.set_op("none");
    let live = same_workspace(h, op.rev);
    match (result, kind) {
        (Ok(()), RunKind::Create(ek)) if live => {
            h.state
                .watch
                .record(&node, ulide_core::external_change::SelfKind::Created);
            let select = if index_created(h, &parent, &node, ek) {
                select_after
            } else {
                None
            };
            let open = (ek == EntryKind::File).then_some(node);
            reload_and_select(h, win, op.rev, &parent, select, open);
            h.arm_git_debounce(win, false);
        }
        (Ok(()), RunKind::Create(EntryKind::File)) => open_created(h, win, node),
        (Ok(()), RunKind::Rename { is_dir }) => {
            let to = select_after.unwrap_or_else(|| node.clone());
            h.state.watch.record(
                &node,
                ulide_core::external_change::SelfKind::Renamed { to: to.clone() },
            );
            if live {
                rename_in_tree(h, win, &node, &to, is_dir);
            }
            rename_tabs(h, win, &node, &to);
            if live {
                reload_and_select(h, win, op.rev, &parent, Some(to), None);
                h.arm_git_debounce(win, false);
            }
        }
        (Err(error), RunKind::Create(_)) if live => {
            show_op_error(h, win, &node, messages::TreeOpKind::Create, &error);
            reload_and_select(h, win, op.rev, &parent, None, None);
        }
        (Err(error), RunKind::Rename { .. }) if live => {
            show_op_error(h, win, &node, messages::TreeOpKind::Rename, &error);
            let keep = (error.kind() != ErrorKind::NotFound).then_some(node);
            reload_and_select(h, win, op.rev, &parent, keep, None);
        }
        _ => {}
    }
    finish_operation(h, win, op.deferred_saves);
}

/// ごみ箱への移動の結果。完全削除は再確認に進んでからでなければ依頼しない（BRL-010 C3）。
pub(crate) fn on_recycle_done(
    h: &mut AppHandler,
    win: &dyn Window,
    req: u64,
    result: Result<RecycleOutcome, CoreError>,
    affected: Vec<(PathBuf, bool)>,
) {
    if !running(h, req, true) {
        return;
    }
    if result == Ok(RecycleOutcome::Recycled) {
        on_removal_done(h, win, req, Ok(()), affected);
        return;
    }
    let Some(op) = h.state.tree_op.take() else {
        return;
    };
    let Phase::Running {
        kind: RunKind::Recycle(plan),
        node,
        parent,
        select_after,
        ..
    } = op.phase
    else {
        return;
    };
    match result {
        Ok(RecycleOutcome::CannotRecycle) if same_workspace(h, op.rev) => {
            set_deleting(h, win, &node, false);
            let target = DeleteTarget {
                node,
                parent,
                select_after,
                plan,
            };
            ask_delete(h, win, op.rev, target, true, op.deferred_saves);
            return;
        }
        Ok(RecycleOutcome::CannotRecycle) => {}
        Ok(RecycleOutcome::Recycled) => {}
        Err(error) if same_workspace(h, op.rev) => {
            set_deleting(h, win, &node, false);
            show_op_error(h, win, &node, messages::TreeOpKind::Delete, &error);
            let keep = (error.kind() != ErrorKind::NotFound).then_some(node);
            reload_and_select(h, win, op.rev, &parent, keep, None);
        }
        Err(_) => {}
    }
    h.state.tree_view.set_op("none");
    finish_operation(h, win, op.deferred_saves);
}

fn on_removal_done(
    h: &mut AppHandler,
    win: &dyn Window,
    req: u64,
    result: Result<(), CoreError>,
    affected: Vec<(PathBuf, bool)>,
) {
    let Some(op) = &h.state.tree_op else {
        return;
    };
    let Phase::Running { node, .. } = &op.phase else {
        return;
    };
    if op.pending_removal.is_some() {
        return;
    }
    if result.is_ok() {
        let path = node.clone();
        h.state
            .watch
            .record(&path, ulide_core::external_change::SelfKind::Removed);
    }
    // 読み込みがシンボリックリンクを解決した結果や、別名保存で変わったパスを追加で確認する。
    let mut check = paths_under(h, node, opened_paths(h));
    check.retain(|p| {
        !affected
            .iter()
            .any(|(known, _)| h.state.paths.same_path(p, known))
    });
    let removal = PendingRemoval { result, affected };
    if check.is_empty() {
        apply_removal(h, win, removal);
    } else if let Some(op) = h.state.tree_op.as_mut() {
        op.pending_removal = Some(removal);
        h.submit(win, Job::VerifyRemoved { req, check });
    }
}

/// 先行の読み込みで判明した実パスの存在確認の結果（A-011・A-020）。
pub(crate) fn on_removed_verified(
    h: &mut AppHandler,
    win: &dyn Window,
    req: u64,
    result: Result<Vec<(PathBuf, bool)>, CoreError>,
) {
    if !running(h, req, true) && !running(h, req, false) {
        return;
    }
    let Some(mut removal) = h
        .state
        .tree_op
        .as_mut()
        .and_then(|op| op.pending_removal.take())
    else {
        return;
    };
    match result {
        Ok(paths) => removal.affected.extend(paths),
        Err(error) if removal.result.is_ok() => removal.result = Err(error),
        Err(_) => {}
    }
    apply_removal(h, win, removal);
}

fn apply_removal(h: &mut AppHandler, win: &dyn Window, removal: PendingRemoval) {
    let Some(op) = h.state.tree_op.take() else {
        return;
    };
    let Phase::Running {
        kind,
        node,
        parent,
        select_after,
        ..
    } = op.phase
    else {
        return;
    };
    let is_dir = match kind {
        RunKind::Recycle(plan) => plan.is_dir,
        RunKind::Permanent { is_dir } => is_dir,
        _ => return,
    };
    h.state.tree_view.set_op("none");
    finish_removal(
        h,
        win,
        op.rev,
        &node,
        &parent,
        select_after,
        is_dir,
        removal.result,
        removal.affected,
    );
    finish_operation(h, win, op.deferred_saves);
}

fn running(h: &AppHandler, req: u64, recycling: bool) -> bool {
    matches!(
        h.state.tree_op.as_ref().map(|op| &op.phase),
        Some(Phase::Running {req: current, kind, ..})
            if *current == req && matches!(kind, RunKind::Recycle(_)) == recycling
    )
}

fn finish_operation(h: &mut AppHandler, win: &dyn Window, deferred_saves: Vec<(TabId, AfterSave)>) {
    win.mark_perf(PerfMark::TreeOp);
    resume_saves(h, win, deferred_saves);
}

// タブのパスや「無し」を反映した後に今の状態から保存を計画する（A-006）。
fn resume_saves(h: &mut AppHandler, win: &dyn Window, deferred_saves: Vec<(TabId, AfterSave)>) {
    for (tab, then) in deferred_saves {
        h.flow_in(FlowIn::CmdSave(tab, then), win);
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_removal(
    h: &mut AppHandler,
    win: &dyn Window,
    rev: u64,
    node: &Path,
    parent: &Path,
    select_after: Option<PathBuf>,
    is_dir: bool,
    result: Result<(), CoreError>,
    affected: Vec<(PathBuf, bool)>,
) {
    let st = &mut h.state;
    let missing: Vec<_> = affected
        .into_iter()
        .filter(|(_, exists)| !exists)
        .filter_map(|(path, _)| st.tabs.find_by_path(&path, &*st.paths))
        .collect();
    if !missing.is_empty() {
        h.state.tabs.mark_missing(&missing);
        h.tabs_changed(win);
    }
    if !same_workspace(h, rev) {
        return;
    }
    set_deleting(h, win, node, false);
    let select = match result {
        Ok(()) => {
            remove_from_index(h, win, node, is_dir);
            h.arm_git_debounce(win, false);
            select_after
        }
        Err(error) => {
            // 一部だけ削除された場合は、古い一覧を再利用しない（FR-019、A-011）。
            workspace_flow::discard_index(h, win);
            if is_dir && error.kind() != ErrorKind::NotFound {
                refresh_loaded_subtree(h, win, node);
            }
            show_op_error(h, win, node, messages::TreeOpKind::Delete, &error);
            (error.kind() != ErrorKind::NotFound).then(|| node.to_owned())
        }
    };
    reload_and_select(h, win, rev, parent, select, None);
}

fn refresh_loaded_subtree(h: &mut AppHandler, win: &dyn Window, path: &Path) {
    let Some(w) = h.state.ws.workspace.as_ref() else {
        return;
    };
    let Some(root) = w.tree.node_by_path(path) else {
        return;
    };
    let mut folders = vec![root];
    let mut i = 0;
    while let Some(&folder) = folders.get(i) {
        i += 1;
        folders.extend(w.tree.children(folder).iter().copied().filter(|&child| {
            w.tree.kind(child) == NodeKind::Dir && w.tree.state(child) == DirState::Loaded
        }));
    }
    for folder in folders.into_iter().rev() {
        workspace_flow::reload_dir(h, win, folder);
    }
}

fn remove_from_index(h: &mut AppHandler, win: &dyn Window, node: &Path, is_dir: bool) {
    let Some(w) = h.state.ws.workspace.as_mut() else {
        return;
    };
    let Some(id) = w.tree.node_by_path(node) else {
        return;
    };
    let Some(idx) = w.index.as_mut() else {
        return;
    };
    if is_dir {
        if idx.state() == IndexState::Building {
            workspace_flow::discard_index(h, win);
            return;
        }
        idx.remove_dir(&w.tree.rel_dir_of(id));
    } else if let Some(parent) = w.tree.parent(id) {
        idx.remove(&w.tree.rel_dir_of(parent), w.tree.name(id));
    }
    if h.state.quick_open.is_some() {
        workspace_flow::run_query(h, win, ulide_ui::QoRefresh::IndexGrew);
    }
}

fn show_op_error(
    h: &mut AppHandler,
    win: &dyn Window,
    path: &Path,
    op: messages::TreeOpKind,
    error: &CoreError,
) {
    // ファイル操作の拒否・失敗（EX-023）：種類とコードだけ記録する（パス・名前は載せない）。
    // `Internal`（ワーカーのパニック）はパニックフックが記録する。
    if error.kind() != ErrorKind::Internal {
        h.state.log(
            ulide_core::errlog::Level::Error,
            "treeops",
            "op_failed",
            Some(error.kind()),
            Some(error.code()),
            None,
        );
    }
    let raw = path.file_name().unwrap_or_default().to_string_lossy();
    let name = escape_display(&raw);
    let (id, spec) = if error.kind() == ErrorKind::Internal {
        (
            "E-901",
            messages::error_task(messages::FileOp::Save, error, &name),
        )
    } else {
        (
            "E-203",
            messages::e203_task(&name, op, error.kind(), error.code()),
        )
    };
    h.request_tree_dialog(
        win,
        DialogRequest::Task {
            spec,
            tag: OP_ERROR_TAG,
        },
        id,
        Some(error.kind().name()),
        TreeDialogDetails::default(),
    );
}

/// 作成したファイルを名前一覧へ足す（作成済みの一覧だけ：R-07）。表示される（除外でない）なら true。
fn index_created(h: &mut AppHandler, parent: &Path, node: &Path, ek: EntryKind) -> bool {
    let Some(w) = h.state.ws.workspace.as_mut() else {
        return false;
    };
    let Some(p) = w.tree.node_by_path(parent) else {
        return false;
    };
    let rel = w.tree.rel_dir_of(p);
    let name = node
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if w.rules.is_excluded(&rel, &name) {
        return false;
    }
    if ek == EntryKind::File
        && let Some(idx) = w
            .index
            .as_mut()
            .filter(|i| i.state() != IndexState::Building)
    {
        idx.remove(&rel, &name);
        idx.insert(&rel, &name);
    }
    true
}

/// 親を読み込み直し、完了で `select`（無ければ親）を選ぶ。読み込み直せなければすぐに選ぶ。
fn reload_and_select(
    h: &mut AppHandler,
    win: &dyn Window,
    rev: u64,
    parent: &Path,
    select: Option<PathBuf>,
    open: Option<PathBuf>,
) {
    let parent_in_tree = h.state.ws.workspace.as_ref().and_then(|w| {
        let node = w.tree.node_by_path(parent)?;
        Some((node, w.tree.state(node)))
    });
    h.state.tree_aux.select = Some(PendingSelect {
        rev,
        parent: parent.to_path_buf(),
        target: select,
        open,
        reload_after_current: parent_in_tree.is_some_and(|(_, state)| state == DirState::Loading),
    });
    if let Some((n, DirState::Loaded)) = parent_in_tree {
        workspace_flow::reload_dir(h, win, n);
    }
    apply_select(h, win);
}

/// 作成したファイルをタブで開いてエディタへ（A-004、S-30）。同じパスの「無し」のタブがあれば、そのタブを表示して
/// 印を外す（A-013、WF24）。
fn open_created(h: &mut AppHandler, win: &dyn Window, path: PathBuf) {
    let st = &mut h.state;
    if let Some(id) = st.tabs.find_by_path(&path, &*st.paths)
        && st.tabs.get(id).is_some_and(|t| t.missing)
    {
        st.tabs.clear_missing(id);
        h.tabs_changed(win);
    }
    h.flow_in(FlowIn::CmdOpenPath(path, OpenFrom::Tree), win);
}

/// 名前変更の成功をツリーと名前一覧へ（R-04・R-07）：項目の名前を付け替え、ファイルは `remove`＋`insert`、
/// フォルダは作成済みの一覧なら `rename_dir`、作成中なら一覧を捨てる（A-010）。
fn rename_in_tree(h: &mut AppHandler, win: &dyn Window, from: &Path, to: &Path, is_dir: bool) {
    let st = &mut h.state;
    let Some(w) = st.ws.workspace.as_mut() else {
        return;
    };
    let Some(n) = w.tree.node_by_path(from) else {
        return;
    };
    let Some(p) = w.tree.parent(n) else {
        return;
    };
    let new_name = to
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rel = w.tree.rel_dir_of(p);
    let old_name = w.tree.name(n).to_string();
    let old_rel = w.tree.rel_dir_of(n);
    w.tree.rename_node(n, &new_name);
    let new_rel = w.tree.rel_dir_of(n);
    st.tree_view.rebuild_range(&w.tree, p);
    let excluded = w.rules.is_excluded(&rel, &new_name);
    if let Some(i) = w.index.as_mut() {
        if is_dir {
            if i.state() == IndexState::Building {
                workspace_flow::discard_index(h, win);
                return;
            }
            if excluded {
                i.remove_dir(&old_rel);
            } else {
                i.rename_dir(&old_rel, &new_rel);
            }
        } else {
            i.remove(&rel, &old_name);
            if !excluded {
                i.insert(&rel, &new_name);
            }
        }
    }
    if h.state.quick_open.is_some() {
        workspace_flow::run_query(h, win, ulide_ui::QoRefresh::IndexGrew);
    }
}

/// 名前変更の成功をタブへ（R-08、AC-054）：パスを付け替え、拡張子で表示の言語が変わったら判定し直す（A-012）。
/// タブバー・タイトルを更新する。
fn rename_tabs(h: &mut AppHandler, win: &dyn Window, from: &Path, to: &Path) {
    let st = &mut h.state;
    let changed = st.tabs.on_path_renamed(from, to, &*st.paths);
    if changed.is_empty() {
        return;
    }
    let active = st.tabs.active_id();
    let mut repaint = false;
    let mut repaint_editor = false;
    for id in changed {
        if !st.git.hunks_for(id).is_empty() && active == Some(id) {
            repaint_editor = true;
        }
        st.git.invalidate_tab(id);
        if let Some(t) = st.tabs.get_mut(id) {
            let hl = Highlighter::for_path(t.path.as_deref(), t.editor.buffer.revision());
            if hl.is_rust() != t.highlighter.is_rust() {
                t.highlighter = hl;
                repaint |= active == Some(id);
            }
        }
    }
    if repaint {
        st.view.set_highlighter_changed(win);
    }
    if repaint_editor {
        win.invalidate(Some(st.shell.current_layout().editor));
    }
    h.sync_watches(win);
    h.tabs_changed(win);
}

#[cfg(test)]
mod tests;
