//! ワークスペース・ファイルツリー・ファイル名検索の流れ（M-002 の部分集合：単位 #8 の research R-01、R-07、
//! R-09〜R-13、contracts/ui-tree-quickopen.md §5）。
//!
//! - フォルダは利用者が開くまで何もしない（起動時は `WorkspaceState::default()` のゼロだけ：CON-005）。
//! - 列挙・名前一覧の作成・10 万件超の検索は既存のワーカーの `Lane::Scan`（スレッドを足さない）。並べ替えは
//!   ワーカー、UI スレッドはマージだけ（R-04）。
//! - 名前一覧は初回の Ctrl+P で 100 ms ずつの区切り（`IndexSlice`）で作り、UI が結果を受けてから次を出す
//!   （一覧の作成中の展開を待たせない：R-01、FR-032）。完了したら何もしない（A-009）。
//! - 結果は版（`rev`）と依頼番号（`req`）が今のものと合うときだけ反映する（FR-005）。
//! - パス・検索語・内容はログ・probe・ディスクに出さない（原則 V）。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ulide_core::workspace::fs_apply::{plan_index, plan_tree};
use ulide_core::workspace::index::{CANDIDATE_LIMIT, INDEX_CAP, SYNC_QUERY_MAX};
use ulide_core::workspace::{
    Candidate, DirState, ExcludeRules, IndexCursor, IndexState, NameIndex, NodeId, NodeKind,
    QueryResult, ROOT, Workspace, escape_display,
};
use ulide_platform::PlatformError;
use ulide_platform::fs::DirEntry;
use ulide_platform::ui::{
    DialogRequest, DialogResult, ImeEvent, KeyEvent, MouseEvent, PerfMark, PickKind, PickSpec,
    RectDip, TreeProbe, Window,
};
use ulide_platform::watch::Change;
use ulide_ui::messages::{self, NOTICE_I007};
use ulide_ui::{
    Area, Command, NOTICE_MS, Notice, QoRefresh, QuickOpen, QuickOpenAction, TreeAction, TreeSel,
};

use crate::controller::AppHandler;
use crate::file_flow::{FlowIn, OpenFrom};
use crate::find_flow;
use crate::tree_ops;
use crate::workers::{Job, Lane, Workers};

/// フォルダ選択ダイアログの tag（既存の 1〜8 と重ならない：R-12、A-018）。
pub const WS_PICK_TAG: u32 = 9;
/// E-201 の tag。
pub const WS_ERROR_TAG: u32 = 10;
/// ワークスペースの依頼番号の始まり（`FileFlow` の 1〜、検索の `1 << 62` と重ならない）。
const WS_REQ_BASE: u64 = 1 << 61;

/// ワークスペースまわりの状態（data-model §4.2）。起動時はすべて空（原則 III）。
#[derive(Default)]
pub struct WorkspaceState {
    /// 開いているワークスペース（FR-001）
    pub workspace: Option<Workspace>,
    /// 次に開くワークスペースの版（置き換えのたびに増える：FR-005）
    next_rev: u64,
    /// 依頼番号の通し番号
    seq: u64,
    /// 開く途中のルート（列挙の依頼番号・版・パス）。最初の `Ok` の塊で置き換える（R-12）
    opening: Option<(u64, u64, PathBuf)>,
    /// 実行中の名前一覧の区切り（依頼番号）
    index_req: Option<u64>,
    watch_classify_req: Option<u64>,
    watch_index_req: Option<u64>,
    watch_index_dirs: VecDeque<String>,
    /// 最新の `QueryIndex` の依頼番号と、その結果の扱い
    query_req: Option<(u64, QoRefresh)>,
    /// このワークスペースで出した列挙の回数（probe の `listings`）
    pub listings: u64,
    /// 測定用：最初の描画の後に開くフォルダ（`ULIDE_PERF_WORKSPACE`：M-54）
    pub(crate) perf_workspace: Option<PathBuf>,
    pub(crate) perf_excludes: Vec<String>,
    /// 測定用のワークスペースのルートの列挙を待っているか（`ULIDE_PERF_OPEN` を後に回す：AW22）
    pub(crate) perf_waiting_root: bool,
}

impl WorkspaceState {
    fn next_req(&mut self) -> u64 {
        self.seq += 1;
        WS_REQ_BASE + self.seq
    }

    /// 開く途中か（測定用の `ULIDE_PERF_OPEN` を待たせる）。
    pub(crate) fn is_opening(&self) -> bool {
        self.opening.is_some() || self.perf_workspace.is_some() || self.perf_waiting_root
    }
}

fn submit_scan(h: &mut AppHandler, win: &dyn Window, job: Job) {
    let st = &mut h.state;
    st.workers
        .get_or_insert_with(|| Workers::new(st.fs.clone(), st.recycle.clone(), win.waker()))
        .submit(Lane::Scan, job);
}

fn cancel(h: &mut AppHandler, req: u64) {
    if let Some(w) = h.state.workers.as_mut() {
        w.cancel(req);
    }
}

/// 表示用のパス（`\\?\` を外し、S-13 の置き換えをする）。
fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    escape_display(s).into_owned()
}

fn invalidate_tree(h: &AppHandler, win: &dyn Window) {
    if let Some(r) = h.state.shell.tree_rect() {
        win.invalidate(Some(r));
    }
}

// ---- 開く（R-12、FR-001〜005） ---------------------------------------------------------------

/// Ctrl+K Ctrl+O・メニュー・案内文のクリック：フォルダ選択ダイアログ（tag 9）。表示中・要求中なら何もしない。
pub(crate) fn open_folder(h: &mut AppHandler, win: &dyn Window) {
    if h.has_dialog(WS_PICK_TAG) {
        return;
    }
    let initial_folder = h
        .state
        .ws
        .workspace
        .as_ref()
        .and_then(|w| w.tree.root_path().parent().map(Path::to_path_buf));
    let spec = PickSpec {
        kind: PickKind::OpenFolder,
        title: messages::OPEN_FOLDER_TITLE.to_string(),
        initial_folder,
        file_name: None,
        types: Vec::new(),
    };
    h.request_dialog(
        win,
        DialogRequest::Pick {
            spec,
            tag: WS_PICK_TAG,
        },
        None,
        None,
        "",
    );
}

/// フォルダ選択・E-201 の結果。tag 9・10 なら処理して true。
pub(crate) fn dialog_done(
    h: &mut AppHandler,
    win: &dyn Window,
    tag: u32,
    result: &DialogResult,
) -> bool {
    match tag {
        WS_PICK_TAG => {
            if let DialogResult::Picked(p) = result {
                match h.state.paths.normalize(p) {
                    Ok(n) => on_picked(h, win, n),
                    Err(e) => show_e201(h, win, p, &e),
                }
            }
            true
        }
        WS_ERROR_TAG => true,
        _ => false,
    }
}

/// 選ばれたフォルダ（正規化済み）：ルートの列挙を出す。ワークスペースはまだ変えない（R-12 手順 2）。
pub(crate) fn on_picked(h: &mut AppHandler, win: &dyn Window, path: PathBuf) {
    if let Some((req, _, _)) = h.state.ws.opening.take() {
        cancel(h, req); // 開く途中の前の列挙は捨てる
    }
    let ws = &mut h.state.ws;
    ws.next_rev += 1;
    let rev = ws.next_rev;
    let req = ws.next_req();
    ws.opening = Some((req, rev, path.clone()));
    let job = Job::ListDir {
        req,
        rev,
        node: ROOT,
        path,
        rel_dir: String::new(),
        rules: Arc::new(build_rules(&h.state)),
    };
    submit_scan(h, win, job);
}

fn show_e201(h: &mut AppHandler, win: &dyn Window, path: &Path, e: &PlatformError) {
    let shown = display_path(path);
    let spec = messages::e201_task(&shown, e.kind, e.code);
    h.request_dialog(
        win,
        DialogRequest::Task {
            spec,
            tag: WS_ERROR_TAG,
        },
        Some("E-201"),
        Some(e.kind.name()),
        &shown,
    );
}

/// 前のワークスペースの列挙・一覧の作成・検索を取り消す（FR-005）。
fn cancel_all(h: &mut AppHandler) {
    let mut reqs: Vec<u64> = h
        .state
        .ws
        .workspace
        .as_ref()
        .map(|w| w.pending.keys().copied().collect())
        .unwrap_or_default();
    reqs.extend(h.state.ws.index_req.take());
    reqs.extend(h.state.ws.watch_index_req.take());
    h.state.ws.watch_classify_req = None;
    h.state.ws.watch_index_dirs.clear();
    h.state.ws.query_req = None;
    for r in reqs {
        cancel(h, r);
    }
}

/// 設定の除外対象と測定用の除外から規則を作る（`.git` は常に除外）。
fn build_rules(st: &crate::controller::AppState) -> ExcludeRules {
    let mut items = st.settings.exclude.clone();
    items.extend(st.ws.perf_excludes.iter().cloned());
    ExcludeRules::from_list(&items)
}

/// 設定の除外対象が変わった：開いているワークスペースの規則を置き換え、名前一覧を捨て、読み込み済みの
/// フォルダを親から順に読み込み直す（FR-014、SF15）。ワークスペースが無ければ何もしない。
pub(crate) fn set_excludes(h: &mut AppHandler, win: &dyn Window) {
    if h.state.ws.workspace.is_none() {
        return;
    }
    let rules = Arc::new(build_rules(&h.state));
    if let Some(w) = h.state.ws.workspace.as_mut() {
        w.rules = rules;
    }
    discard_index(h, win);
    let Some(w) = h.state.ws.workspace.as_ref() else {
        return;
    };
    // 幅優先（親が先）。読み込み済みで展開されているものだけ辿る
    let mut order = vec![ROOT];
    let mut i = 0;
    while i < order.len() {
        let n = order[i];
        i += 1;
        order.extend(
            w.tree.children(n).iter().copied().filter(|&c| {
                w.tree.kind(c) == NodeKind::Dir && w.tree.state(c) == DirState::Loaded
            }),
        );
    }
    for n in order {
        reload_dir(h, win, n);
    }
}

/// 最初の `Ok` の塊：ワークスペースを置き換える（ツリーを作り直し、名前一覧を捨てる：FR-002・FR-004）。
/// ツリーを表示してフォーカスを移し、ルートを選択する（A-011）。タブは触らない（FR-002）。
fn replace_workspace(h: &mut AppHandler, win: &dyn Window, req: u64, rev: u64, path: PathBuf) {
    cancel_all(h);
    close_quick_open(h, win, false);
    let rules = Arc::new(build_rules(&h.state));
    let mut w = Workspace::new(path, rules, rev);
    w.pending.insert(req, ROOT);
    let st = &mut h.state;
    st.ws.workspace = Some(w);
    st.ws.listings = 1;
    st.tree_view.clear();
    st.shell.set_tree_hint(false);
    if !st.shell.panels().tree_visible {
        st.shell.apply(&Command::ViewToggleTree);
    }
    st.shell.set_focus(Area::Tree);
    h.sync_view_rect();
    let st = &mut h.state;
    if let Some(w) = st.ws.workspace.as_ref() {
        st.tree_view.rebuild_rows(&w.tree);
        st.tree_view.select(ROOT, &w.tree);
    }
    tree_ops::on_workspace_replaced(h, win);
    h.sync_watches(win);
    find_flow::after_focus_change(h, win);
    win.invalidate(None);
}

/// 列挙の塊・完了（R-01、R-12）。
pub(crate) fn on_dir_listed(
    h: &mut AppHandler,
    win: &dyn Window,
    (req, rev, _node): (u64, u64, NodeId),
    chunk: Vec<(DirEntry, String)>,
    last: bool,
    result: Result<(), PlatformError>,
) {
    // 開く途中のルート：最初の `Ok` で置き換える。失敗なら E-201 で、今のワークスペースのまま（FR-003）
    if let Some((oreq, orev, path)) = h.state.ws.opening.clone()
        && oreq == req
    {
        h.state.ws.opening = None;
        if let Err(e) = &result
            && chunk.is_empty()
        {
            let e = e.clone();
            show_e201(h, win, &path, &e);
            perf_root_done(h, win);
            return;
        }
        replace_workspace(h, win, req, orev, path);
    }
    let st = &mut h.state;
    let Some(w) = st.ws.workspace.as_mut() else {
        return;
    };
    if !w.accept(rev) {
        return; // 前のワークスペース・取り消した依頼の結果（FR-005）
    }
    let Some(&node) = w.pending.get(&req) else {
        return;
    };
    if !chunk.is_empty() {
        w.tree.append_sorted(node, chunk);
    }
    let mut remapped = None;
    let mut again = false;
    let mut watched_reload = false;
    let mut selection = None;
    if last {
        let selected = st.tree_view.selected();
        selection = selected.map(|id| (id, w.tree.sibling_after_removal(id).unwrap_or(node)));
        w.pending.remove(&req);
        watched_reload = w.dir_reload.is_running(node);
        again = w.dir_reload.finish(node);
        remapped = w.tree.finish_load(node, result.map_err(|e| e.kind));
    }
    let mut again_node = again.then_some(node);
    match remapped {
        Some(map) => {
            w.pending.retain(|_, id| {
                let Some(&mapped) = map.get(*id as usize).filter(|&&id| id != u32::MAX) else {
                    return false;
                };
                *id = mapped;
                true
            });
            w.dir_reload.remap(&map);
            let mapped = |id: NodeId| map.get(id as usize).copied().filter(|&id| id != u32::MAX);
            again_node = again_node.and_then(mapped);
            st.tree_view.remap(&map, &w.tree);
            if let Some((old, next)) = selection
                && mapped(old).is_none()
                && let Some(new) = mapped(next).or_else(|| mapped(node))
            {
                st.tree_view.select(new, &w.tree);
            }
        }
        None => st.tree_view.rebuild_range(&w.tree, node),
    }
    win.mark_perf(PerfMark::TreeListed);
    if watched_reload {
        win.mark_perf(PerfMark::FsApply);
    }
    invalidate_tree(h, win); // 無効化はツリー領域だけ（R-04）
    if last {
        tree_ops::on_listed(h, win); // 作成先の読み込み待ち・操作の後の選択（単位 #9：A-008、R-04）
    }
    if let Some(node) = again_node {
        request_watch_reload(h, win, node);
    }
    if last && node == ROOT {
        perf_root_done(h, win);
    }
}

/// 測定用：ルートの列挙が終わった（または失敗した）。`ULIDE_PERF_OPEN` を開く、無ければ次の描画の後に
/// `<READY>.opened`（M-54、AW22）。
fn perf_root_done(h: &mut AppHandler, win: &dyn Window) {
    if !std::mem::take(&mut h.state.ws.perf_waiting_root) {
        return;
    }
    if h.has_perf_open() {
        h.fire_perf_open(win);
    } else {
        win.signal_opened();
        win.invalidate(None);
    }
}

/// 測定用：最初の描画の後に `ULIDE_PERF_WORKSPACE` を開く（M-54）。
pub(crate) fn fire_perf_workspace(h: &mut AppHandler, win: &dyn Window) {
    let Some(p) = h.state.ws.perf_workspace.take() else {
        return;
    };
    h.state.ws.perf_waiting_root = true;
    match h.state.paths.normalize(&p) {
        Ok(n) => on_picked(h, win, n),
        Err(e) => {
            show_e201(h, win, &p, &e);
            perf_root_done(h, win);
        }
    }
}

// ---- ツリーの操作（R-08、FR-006〜019） --------------------------------------------------------

/// フォルダを展開する（未読み込みなら直下だけ列挙する：FR-007）。読み取り不可は展開しない（FR-012）。
pub(crate) fn expand(h: &mut AppHandler, win: &dyn Window, node: NodeId) {
    let st = &mut h.state;
    let Some(w) = st.ws.workspace.as_mut() else {
        return;
    };
    if w.tree.state(node) == DirState::Unreadable || w.tree.kind(node) == NodeKind::File {
        return;
    }
    let job = if w.tree.begin_load(node) {
        let req = st.ws.seq + 1;
        st.ws.seq = req;
        let req = WS_REQ_BASE + req;
        w.pending.insert(req, node);
        st.ws.listings += 1;
        Some(Job::ListDir {
            req,
            rev: w.rev,
            node,
            path: w.tree.path_of(node),
            rel_dir: w.tree.rel_dir_of(node),
            rules: w.rules.clone(),
        })
    } else {
        None
    };
    w.tree.set_expanded(node, true);
    st.tree_view.rebuild_range(&w.tree, node);
    invalidate_tree(h, win);
    if let Some(j) = job {
        submit_scan(h, win, j);
    }
}

/// フォルダを折りたたむ（子は保持する：FR-009）。
pub(crate) fn collapse(h: &mut AppHandler, win: &dyn Window, node: NodeId) {
    let st = &mut h.state;
    if let Some(w) = st.ws.workspace.as_mut() {
        w.tree.set_expanded(node, false);
        st.tree_view.rebuild_range(&w.tree, node);
        invalidate_tree(h, win);
    }
}

/// ツリーの入力の結果を実行する（A-016）。
pub(crate) fn on_tree_action(h: &mut AppHandler, win: &dyn Window, a: TreeAction) {
    match a {
        TreeAction::Expand(n) => expand(h, win, n),
        TreeAction::Collapse(n) => collapse(h, win, n),
        TreeAction::Open(n) => {
            let Some(p) = h
                .state
                .ws
                .workspace
                .as_ref()
                .filter(|w| w.tree.kind(n) == NodeKind::File)
                .map(|w| w.tree.path_of(n))
            else {
                return;
            };
            open_path(h, win, p, OpenFrom::Tree);
        }
        TreeAction::OpenFolderDialog => open_folder(h, win),
        // 名前入力の確定・取り消し（単位 #9、R-09）
        TreeAction::CommitName { target, name } => tree_ops::commit_name(h, win, target, &name),
        TreeAction::CancelName => tree_ops::cancel_name(h, win),
        TreeAction::ContextMenu(anchor) => h.open_tree_menu(win, anchor),
    }
}

/// ツリー・候補のファイルを開く（R-11）。正規化して既存の開く流れへ。
fn open_path(h: &mut AppHandler, win: &dyn Window, p: PathBuf, from: OpenFrom) {
    match h.state.paths.normalize(&p) {
        Ok(n) => h.flow_in(FlowIn::CmdOpenPath(n, from), win),
        Err(_) => h.flow_in(FlowIn::CmdOpenPath(p, from), win),
    }
}

/// キー（フォーカスがツリーで、`Shell` が処理しなかったとき）。処理したら true。
pub(crate) fn tree_key(h: &mut AppHandler, win: &dyn Window, e: &KeyEvent) -> bool {
    let st = &mut h.state;
    let Some(w) = st.ws.workspace.as_ref() else {
        return false;
    };
    let r = st.tree_view.on_key(e, &w.tree, win);
    if let Some(a) = r.action {
        on_tree_action(h, win, a);
    }
    r.handled
}

/// 文字（頭文字ジャンプ：M-51）。フォーカスがツリーのとき。
pub(crate) fn tree_char(h: &mut AppHandler, win: &dyn Window, text: &str) -> bool {
    let st = &mut h.state;
    match st.ws.workspace.as_ref() {
        Some(w) => st.tree_view.on_char(text, &w.tree, win),
        None => false,
    }
}

/// マウス（ツリー領域の上、またはつまみのドラッグ中）。処理したら true。
pub(crate) fn tree_mouse(h: &mut AppHandler, win: &dyn Window, e: &MouseEvent) -> bool {
    let st = &mut h.state;
    let tree = st.ws.workspace.as_ref().map(|w| &w.tree);
    let r = st.tree_view.on_mouse(e, tree, win);
    if let Some(a) = r.action {
        on_tree_action(h, win, a);
    }
    r.handled
}

/// `CommandContext.tree_selection`（FR-020）。
pub(crate) fn tree_selection(h: &AppHandler) -> TreeSel {
    if h.state.ws.workspace.is_some() {
        h.state.tree_view.selection_kind()
    } else {
        TreeSel::None
    }
}

/// 名前一覧の状態（probe の `index`）。
fn index_label(w: &Workspace) -> (&'static str, usize) {
    match w.index.as_ref() {
        None => ("none", 0),
        Some(i) => (
            match i.state() {
                IndexState::Building => "building",
                IndexState::Complete => "complete",
                IndexState::Truncated => "truncated",
            },
            i.len(),
        ),
    }
}

/// probe の `tree`（ワークスペースが無ければ None）。名前は表示用の文字列だけ（原則 V）。
pub(crate) fn probe_tree(h: &AppHandler) -> Option<TreeProbe> {
    let st = &h.state;
    let w = st.ws.workspace.as_ref()?;
    let (index, index_len) = index_label(w);
    Some(st.tree_view.probe(
        &w.tree,
        st.shell.focus() == Area::Tree,
        st.ws.listings,
        index,
        index_len,
    ))
}

// ---- ファイル名検索（R-07、R-10、FR-021〜029a） ----------------------------------------------

/// Ctrl+P：表示中なら閉じる。ワークスペースが無ければ I-007（FR-022）。初回は名前一覧を作り始める。
pub(crate) fn toggle_quick_open(h: &mut AppHandler, win: &dyn Window) {
    if h.state.quick_open.is_some() {
        close_quick_open(h, win, true);
        return;
    }
    if h.state.ws.workspace.is_none() {
        let n = Notice {
            warning: false,
            id: NOTICE_I007,
            text: messages::I007_NO_WORKSPACE.to_string(),
        };
        h.state.shell.show_notice_timed(win, n, NOTICE_MS);
        win.invalidate(None);
        return;
    }
    if h.state.view.is_composing() {
        win.ime().complete();
    }
    let mut qo = QuickOpen::open(h.state.shell.focus());
    layout_quick_open(h, &mut qo, win);
    h.state.quick_open = Some(qo);
    let start = {
        let w = h.state.ws.workspace.as_mut().expect("checked");
        if w.index.is_none() {
            w.index = Some(NameIndex::new());
            Some((w.rev, w.rules.clone(), w.tree.root_path().to_path_buf()))
        } else {
            None
        }
    };
    if let Some((rev, rules, root)) = start {
        submit_slice(h, win, rev, rules, IndexCursor::new(root), INDEX_CAP);
    }
    if let (Some(qo), Some(idx)) = (
        h.state.quick_open.as_mut(),
        h.state.ws.workspace.as_ref().and_then(|w| w.index.as_ref()),
    ) {
        qo.set_index_status(idx);
    }
    win.invalidate(None);
}

fn layout_quick_open(h: &AppHandler, qo: &mut QuickOpen, win: &dyn Window) {
    let top = h.state.shell.current_layout().editor.y;
    qo.layout(win.client_size(), top);
}

/// ファイル名検索を閉じる。`restore` なら開いたときの領域へフォーカスを戻す（R-09）。
pub(crate) fn close_quick_open(h: &mut AppHandler, win: &dyn Window, restore: bool) {
    let Some(qo) = h.state.quick_open.take() else {
        return;
    };
    h.state.ws.query_req = None;
    if restore {
        h.state.shell.set_focus(qo.prev_area());
    }
    win.invalidate(None);
}

fn submit_slice(
    h: &mut AppHandler,
    win: &dyn Window,
    rev: u64,
    rules: Arc<ExcludeRules>,
    cursor: IndexCursor,
    cap: usize,
) {
    let req = h.state.ws.next_req();
    h.state.ws.index_req = Some(req);
    submit_scan(
        h,
        win,
        Job::IndexSlice {
            req,
            rev,
            rules,
            cursor,
            cap,
        },
    );
}

/// 名前一覧の 1 区切りの結果（R-01）。版が合えば足し、続きがあれば次の区切りを出す（画面を閉じていても続ける：
/// A-009）。完了したら何もしない。
pub(crate) fn on_index_chunk(
    h: &mut AppHandler,
    win: &dyn Window,
    (req, rev): (u64, u64),
    chunk: ulide_core::workspace::IndexChunk,
    cursor: Option<IndexCursor>,
    truncated: bool,
) {
    if h.state.ws.watch_index_req == Some(req) {
        h.state.ws.watch_index_req = None;
        let continuation =
            if let Some(ws) = h.state.ws.workspace.as_mut().filter(|ws| ws.accept(rev)) {
                if let Some(index) = ws.index.as_mut() {
                    index.merge_missing(chunk);
                    if truncated {
                        index.finish(true);
                    }
                    cursor
                } else {
                    None
                }
            } else {
                None
            };
        submit_watched_subtree(h, win, continuation);
        if h.state.quick_open.is_some() {
            run_query(h, win, QoRefresh::IndexGrew);
        }
        return;
    }
    if h.state.ws.index_req != Some(req) {
        return;
    }
    h.state.ws.index_req = None;
    let next = {
        let Some(w) = h.state.ws.workspace.as_mut().filter(|w| w.accept(rev)) else {
            return;
        };
        let Some(idx) = w.index.as_mut() else {
            return;
        };
        idx.push(chunk);
        match cursor {
            Some(c) if idx.state() == IndexState::Building => Some((
                w.rev,
                w.rules.clone(),
                c,
                INDEX_CAP.saturating_sub(idx.len()),
            )),
            _ => {
                idx.finish(truncated);
                None
            }
        }
    };
    match next {
        Some((rev, rules, c, cap)) => submit_slice(h, win, rev, rules, c, cap),
        None => {
            if h.state
                .ws
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.index_stale_after_build)
            {
                invalidate_watched_index(h, win);
            } else {
                win.mark_perf(PerfMark::IndexDone);
            }
        }
    }
    if h.state.quick_open.is_some() {
        run_query(h, win, QoRefresh::IndexGrew);
    }
}

/// ワークスペース内の外部変更をツリーと名前一覧に反映する（M-011 §4.8）。
pub(crate) fn apply_watch_changes(
    h: &mut AppHandler,
    win: &dyn Window,
    changes: &[Change],
    overflow: bool,
) {
    let Some(ws) = h.state.ws.workspace.as_ref().filter(|ws| !ws.root_missing) else {
        return;
    };
    let tree = plan_tree(&ws.tree, changes, overflow);
    let mut index = plan_index(ws.index.as_ref().map(NameIndex::state), changes, overflow);
    if h.state.ws.watch_classify_req.is_some() || h.state.ws.watch_index_req.is_some() {
        index.rebuild |= !index.remove.is_empty() || !index.classify.is_empty();
    }
    for dir in tree.reload {
        request_watch_reload(h, win, dir);
    }
    if index.rebuild {
        invalidate_watched_index(h, win);
        return;
    }
    if let Some(ws) = h.state.ws.workspace.as_mut() {
        ws.index_stale_after_build |= index.stale_after_build;
        let mut changed = false;
        if let Some(names) = ws.index.as_mut() {
            for (dir, name) in index.remove {
                changed |= names.remove(&dir, &name);
            }
            for dir in index.remove_dirs {
                changed |= names.remove_dir(&dir) != 0;
            }
        }
        if !index.classify.is_empty() {
            let rev = ws.rev;
            let root = ws.tree.root_path().to_path_buf();
            let req = h.state.ws.next_req();
            h.state.ws.watch_classify_req = Some(req);
            submit_scan(
                h,
                win,
                Job::ClassifyPaths {
                    req,
                    rev,
                    root,
                    rels: index.classify,
                },
            );
        }
        if changed && h.state.quick_open.is_some() {
            run_query(h, win, QoRefresh::IndexGrew);
        }
    }
}

fn request_watch_reload(h: &mut AppHandler, win: &dyn Window, node: NodeId) {
    let Some(ws) = h.state.ws.workspace.as_mut() else {
        return;
    };
    let loading = ws.tree.state(node) == DirState::Loading;
    if ws.dir_reload.request(node, loading) {
        if reload_dir(h, win, node) {
            h.state.watch.dir_reloads += 1;
        } else if let Some(ws) = h.state.ws.workspace.as_mut() {
            ws.dir_reload.finish(node);
        }
    }
}

fn invalidate_watched_index(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    let pending = [
        st.ws.index_req.take(),
        st.ws.watch_index_req.take(),
        st.ws.query_req.take().map(|pair| pair.0),
    ];
    st.ws.watch_classify_req = None;
    st.ws.watch_index_dirs.clear();
    let Some(ws) = st.ws.workspace.as_mut() else {
        return;
    };
    ws.index_stale_after_build = false;
    let start = (st.quick_open.is_some() && !ws.root_missing).then(|| {
        (
            ws.rev,
            ws.rules.clone(),
            IndexCursor::new(ws.tree.root_path().to_path_buf()),
        )
    });
    ws.index = start.as_ref().map(|_| NameIndex::new());
    for req in pending.into_iter().flatten() {
        cancel(h, req);
    }
    if let Some((rev, rules, cursor)) = start {
        submit_slice(h, win, rev, rules, cursor, INDEX_CAP);
        run_query(h, win, QoRefresh::IndexGrew);
    }
}

/// 監視中のワークスペースを開いたまま、ルートの消失を示す（R-14）。
pub(crate) fn watched_root_gone(h: &mut AppHandler, win: &dyn Window) {
    if let Some(ws) = h.state.ws.workspace.as_mut() {
        ws.root_missing = true;
    }
    h.state.tree_view.set_root_missing();
    close_quick_open(h, win, true);
    invalidate_watched_index(h, win);
    h.watch_warning(win, true);
    invalidate_tree(h, win);
}

pub(crate) fn on_classified(
    h: &mut AppHandler,
    win: &dyn Window,
    req: u64,
    rev: u64,
    files: Vec<(String, String)>,
    dirs: Vec<String>,
) {
    let st = &mut h.state;
    if st.ws.watch_classify_req != Some(req) {
        return;
    }
    st.ws.watch_classify_req = None;
    let Some(ws) = st.ws.workspace.as_mut().filter(|ws| ws.accept(rev)) else {
        return;
    };
    let Some(index) = ws.index.as_mut() else {
        return;
    };
    for (dir, name) in files {
        index.insert_if_absent(&dir, &name);
    }
    st.ws.watch_index_dirs.extend(dirs);
    submit_watched_subtree(h, win, None);
    if h.state.quick_open.is_some() {
        run_query(h, win, QoRefresh::IndexGrew);
    }
}

fn submit_watched_subtree(h: &mut AppHandler, win: &dyn Window, continuation: Option<IndexCursor>) {
    let st = &mut h.state;
    let Some(ws) = st.ws.workspace.as_ref() else {
        return;
    };
    let Some(index) = ws.index.as_ref() else {
        return;
    };
    let cap = INDEX_CAP.saturating_sub(index.len());
    if cap == 0 {
        st.ws.watch_index_dirs.clear();
        return;
    }
    let Some(cursor) = continuation.or_else(|| {
        st.ws
            .watch_index_dirs
            .pop_front()
            .map(|relative| IndexCursor::for_subtree(ws.tree.root_path(), relative))
    }) else {
        return;
    };
    let (rev, rules) = (ws.rev, ws.rules.clone());
    let req = st.ws.next_req();
    st.ws.watch_index_req = Some(req);
    submit_scan(
        h,
        win,
        Job::IndexSlice {
            req,
            rev,
            rules,
            cursor,
            cap,
        },
    );
}

/// 候補を求め直す。10 万件以下は同期、超えたらワーカー（S-32、FR-029a：前の候補を表示したまま）。
pub(crate) fn run_query(h: &mut AppHandler, win: &dyn Window, reason: QoRefresh) {
    let st = &mut h.state;
    let (Some(qo), Some(idx)) = (
        st.quick_open.as_mut(),
        st.ws.workspace.as_ref().and_then(|w| w.index.as_ref()),
    ) else {
        return;
    };
    if idx.len() <= SYNC_QUERY_MAX || qo.query().is_empty() {
        let res = idx.query(qo.query(), CANDIDATE_LIMIT);
        qo.set_results(&res, idx, reason);
        st.ws.query_req = None;
        win.mark_perf(PerfMark::Candidates);
        let r = qo.rect();
        layout_and_invalidate(h, win, r);
        return;
    }
    qo.set_index_status(idx);
    let chunks = idx.chunks().to_vec();
    let term = qo.query().to_string();
    let req = st.ws.next_req();
    st.ws.query_req = Some((req, reason));
    submit_scan(h, win, Job::QueryIndex { req, chunks, term });
}

fn layout_and_invalidate(h: &mut AppHandler, win: &dyn Window, before: RectDip) {
    if let Some(mut qo) = h.state.quick_open.take() {
        layout_quick_open(h, &mut qo, win);
        h.state.quick_open = Some(qo);
    }
    // 高さが変われば下の領域も描き直す（重なっていた部分）
    win.invalidate(Some(before));
    if let Some(qo) = h.state.quick_open.as_ref() {
        win.invalidate(Some(qo.rect()));
    }
}

/// `QueryIndex` の結果（最新の依頼だけ反映：FR-029a）。
pub(crate) fn on_query_done(h: &mut AppHandler, win: &dyn Window, req: u64, result: QueryResult) {
    let Some((latest, reason)) = h.state.ws.query_req else {
        return;
    };
    if latest != req {
        return;
    }
    h.state.ws.query_req = None;
    let st = &mut h.state;
    let (Some(qo), Some(idx)) = (
        st.quick_open.as_mut(),
        st.ws.workspace.as_ref().and_then(|w| w.index.as_ref()),
    ) else {
        return;
    };
    qo.set_results(&result, idx, reason);
    win.mark_perf(PerfMark::Candidates);
    let r = qo.rect();
    layout_and_invalidate(h, win, r);
}

/// 候補を開く：閉じて、ルート＋相対フォルダ＋名前を開く（A-004：開いたらエディタへ）。
fn open_candidate(h: &mut AppHandler, win: &dyn Window, c: Candidate) {
    let p = h
        .state
        .ws
        .workspace
        .as_ref()
        .and_then(|w| w.index.as_ref().map(|i| i.path_of(w.tree.root_path(), &c)));
    close_quick_open(h, win, true);
    if let Some(p) = p {
        open_path(h, win, p, OpenFrom::QuickOpen);
    }
}

/// ファイル名検索の結果を実行する。`CloseAndPass` なら true（同じイベントを従来の経路へ：A-010）。
fn run_qo_action(h: &mut AppHandler, win: &dyn Window, a: QuickOpenAction) -> bool {
    match a {
        QuickOpenAction::Open(c) => open_candidate(h, win, c),
        QuickOpenAction::Close => close_quick_open(h, win, true),
        QuickOpenAction::CloseAndPass => {
            close_quick_open(h, win, true);
            return true;
        }
        QuickOpenAction::QueryChanged => run_query(h, win, QoRefresh::QueryChanged),
    }
    false
}

fn invalidate_qo(h: &AppHandler, win: &dyn Window) {
    if let Some(qo) = h.state.quick_open.as_ref() {
        win.invalidate(Some(qo.rect()));
    }
}

/// キー：表示中はこの画面が受ける（Alt+F4・F6 だけ従来へ：R-09）。処理したら true。
pub(crate) fn qo_key(h: &mut AppHandler, win: &dyn Window, e: &KeyEvent) -> bool {
    if h.state.quick_open.is_none() {
        return false;
    }
    const F4: u16 = 0x73;
    const F6: u16 = 0x75;
    if (e.alt && e.vk == F4) || e.vk == F6 {
        return false;
    }
    let Some(qo) = h.state.quick_open.as_mut() else {
        return false;
    };
    let a = qo.on_key(e, win.clipboard());
    invalidate_qo(h, win);
    if let Some(a) = a {
        run_qo_action(h, win, a);
    }
    true
}

/// 文字：表示中は入力欄へ。
pub(crate) fn qo_char(h: &mut AppHandler, win: &dyn Window, text: &str) -> bool {
    let Some(qo) = h.state.quick_open.as_mut() else {
        return false;
    };
    let a = qo.on_char(text);
    invalidate_qo(h, win);
    if let Some(a) = a {
        run_qo_action(h, win, a);
    }
    true
}

/// IME：表示中は入力欄へ。
pub(crate) fn qo_ime(h: &mut AppHandler, win: &dyn Window, ev: &ImeEvent) -> bool {
    let Some(qo) = h.state.quick_open.as_mut() else {
        return false;
    };
    let a = qo.on_ime(ev);
    invalidate_qo(h, win);
    if let Some(a) = a {
        run_qo_action(h, win, a);
    }
    true
}

/// マウス：画面の上・入力欄のドラッグ中はこの画面。画面の外の左ボタンの押下は閉じてから従来の経路へ
/// （false を返す：A-010）。処理したら true。
pub(crate) fn qo_mouse(h: &mut AppHandler, win: &dyn Window, e: &MouseEvent) -> bool {
    let Some(qo) = h.state.quick_open.as_mut() else {
        return false;
    };
    let inside = qo.contains(e.pos) || qo.is_dragging();
    let a = qo.on_mouse(e, win.shaper());
    match a {
        Some(a) => {
            invalidate_qo(h, win);
            !run_qo_action(h, win, a)
        }
        None => {
            if inside {
                invalidate_qo(h, win);
            }
            inside
        }
    }
}

// ---- IDE 内の保存の反映（R-13、FR-031、A-002） ------------------------------------------------

/// ルートからの相対フォルダ（`/` 区切り）。ルートの外なら None。大文字小文字を区別しない。
fn rel_dir_in(root: &Path, dir: &Path) -> Option<String> {
    let low = |c: std::path::Component<'_>| c.as_os_str().to_string_lossy().to_lowercase();
    let mut d = dir.components();
    for rc in root.components() {
        if low(d.next()?) != low(rc) {
            return None;
        }
    }
    let parts: Vec<String> = d
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(parts.join("/"))
}

/// 名前一覧の元になるパスが変わったので現在の一覧とその依頼を捨てる（単位 #9、A-010）。
pub(crate) fn discard_index(h: &mut AppHandler, win: &dyn Window) {
    if let Some(w) = h.state.ws.workspace.as_mut() {
        w.index = None;
    }
    if let Some(req) = h.state.ws.index_req.take() {
        cancel(h, req);
    }
    if let Some((req, _)) = h.state.ws.query_req.take() {
        cancel(h, req);
    }
    close_quick_open(h, win, true);
}

/// 読み込み済みのフォルダを読み込み直す（単位 #8 の FR-031、単位 #9 の R-04）。列挙を出したら true
/// （`Loaded` 以外・読み込み直しの最中は何もせず false）。
pub(crate) fn reload_dir(h: &mut AppHandler, win: &dyn Window, node: NodeId) -> bool {
    let st = &mut h.state;
    let Some(w) = st.ws.workspace.as_mut() else {
        return false;
    };
    if w.tree.state(node) != DirState::Loaded || !w.tree.reload_begin(node) {
        return false;
    }
    st.ws.seq += 1;
    let req = WS_REQ_BASE + st.ws.seq;
    w.pending.insert(req, node);
    st.ws.listings += 1;
    let job = Job::ListDir {
        req,
        rev: w.rev,
        node,
        path: w.tree.path_of(node),
        rel_dir: w.tree.rel_dir_of(node),
        rules: w.rules.clone(),
    };
    submit_scan(h, win, job);
    true
}

/// 名前を付けて保存でファイルを作った：親が読み込み済みなら読み込み直し、名前一覧があれば追加する。
pub(crate) fn note_created(h: &mut AppHandler, win: &dyn Window, path: &Path) {
    h.state
        .watch
        .record(path, ulide_core::external_change::SelfKind::Created);
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let name = name.to_string_lossy().into_owned();
    let st = &mut h.state;
    let Some(w) = st.ws.workspace.as_mut() else {
        return;
    };
    let Some(rel) = rel_dir_in(w.tree.root_path(), parent) else {
        return; // ワークスペースの外（AW17）
    };
    // 除外の中なら何もしない（`.git` など：BRL-011）
    let mut excluded = false;
    let mut acc = String::new();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        excluded |= w.rules.is_excluded(&acc, part);
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(part);
    }
    if excluded || w.rules.is_excluded(&rel, &name) {
        return;
    }
    if let Some(idx) = w.index.as_mut() {
        idx.remove(&rel, &name); // 上書きの「名前を付けて保存」で重複させない
        idx.insert(&rel, &name);
    }
    if let Some(n) = w.tree.node_by_path(parent) {
        reload_dir(h, win, n);
    }
    if h.state.quick_open.is_some() {
        run_query(h, win, QoRefresh::IndexGrew);
    }
}

#[cfg(test)]
mod tests;
