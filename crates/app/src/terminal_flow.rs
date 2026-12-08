//! ターミナルの配線（単位 #12：M-019 の `Session` を controller・`Shell`・`TerminalView` につなぐ薄い層）。
//!
//! 判断と処理はここに置き、controller は呼ぶだけ（`recovery_flow` と同じ作法）。関数は `&mut AppState` と
//! `&dyn Window` を受ける（`AppHandler` のメソッドは使わない）。
//!
//! 軽さの約束（原則 III、SC-009）：
//! - 最初に開くまで `AppState.terminal` は `None`（`Session`・`TerminalView`・スレッドは作らない）。
//! - 出力の解釈は読み取りスレッドが行う。UI は知らせ（`Session::take_signal`）を受けて変化のあった行を
//!   無効化するだけ（TF31）。前回のターミナルの描き直しから 16 ms 未満なら 1 回限りのタイマー（ID 6）で
//!   間隔を保つ（R-03、TF16）。何も出力が無いときは `set_timer`・`invalidate`・`wake` のどれも呼ばない（TF19）。
//! - 描画は `Mutex<Model>` を表示行の写しを作る間だけロックする（TV20）。
//!
//! 複数のターミナル（019）：
//! - 並び（`TermList`）の前面だけが入力・描画・選択・スクロールを受ける。後ろは `Session::hold()` で静かにする
//!   （出力で UI を起こさない：FR-006）。見出し・ドラッグ・変換中の文字列・タイマーは 1 つを共有する（R-05）。
//! - 閉じたものは並びからすぐ外して `closing` に移し、`Closed` を受けたら捨てる（R-07）。
//! - セッションのイベントは、必ずそのセッションの ID に対して処理する（前面と取り違えない）。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ulide_core::close_flow::{TermCloseState, TermCloseStep, terminal_close};
use ulide_core::errlog::Level;
use ulide_platform::PlatformError;
use ulide_platform::ui::{
    Composition, DialogRequest, DialogResult, ImeEvent, KeyEvent, MouseButton, MouseEvent,
    MouseKind, PointDip, RectDip, Renderer, TermTabProbe, TerminalProbe, TimerId, Window,
    layout_owner,
};
use ulide_term::grid::{GridPos, Selection};
use ulide_term::list::{TermId, TermList};
use ulide_term::session::{MAX_CHILDREN, OpenRequest, Session, SessionOut, State};
use ulide_term::{keys, paste};
use ulide_ui::keymap::{self, KeyAction, KeyChord};
use ulide_ui::shell::TermTabItem;
use ulide_ui::{Area, Command, MenuBarState, TERMINAL_FRAME_TIMER, TerminalView, messages};

use crate::controller::AppState;

/// ターミナルの描き直しの最小の間隔（マイクロ秒：03 §6.2、R-03）。
pub(crate) const FRAME_MIN_US: u64 = 16_000;

/// 時刻の関数（単調なマイクロ秒。`Session` の `now` とターミナルの描き直しの間隔に使う）。
pub(crate) type NowFn = Arc<dyn Fn() -> u64 + Send + Sync>;

/// 製品の時刻の関数：作ったときからの経過（`Instant`＝QPC）。
pub(crate) fn default_now() -> NowFn {
    let t0 = Instant::now();
    Arc::new(move || u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX))
}

/// 専用ウィンドウの状態（020 data-model §5）。IDE では `NotStarted` のまま変わらない。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WindowLife {
    /// 最初の `resized` を待っている。
    #[default]
    NotStarted,
    /// 最初のターミナルを起動した。並びが空になったら閉じる。
    Open,
    /// 閉じる依頼を済ませた（2 回目を呼ばない）。
    Closing,
}

/// ターミナルの状態（最初に開くときに作る。data-model §2）。
pub(crate) struct Terminals {
    /// 開いた順の並びと前面。
    list: TermList<TermTab>,
    /// 並びから外し、終了を待っているもの（`Closed` で捨てる）。
    closing: Vec<Session>,
    /// 前面の表示（共有：R-05）。
    pub(crate) view: TerminalView,
    /// 前回ターミナルを描いた時刻（`NowFn` のマイクロ秒）。
    last_paint_us: Option<u64>,
    /// `TERMINAL_FRAME_TIMER` を張っている。
    timer_armed: bool,
    /// マウスのドラッグ（選択・スクロールバーのつまみ）。
    drag: Option<Drag>,
    /// IME の変換中の文字列（カーソルの位置に描く：FR-036、TV13）。
    ime: Option<Composition>,
    /// 変換を始めたターミナル。確定（`Commit`）は切り替えの後に届くので、ここへ送る（R-10）。
    ime_owner: Option<TermId>,
    /// 閉じる確認（C-009）の対象。答えが来たときにまだあるときだけ閉じる（R-11）。
    close_target: Option<TermId>,
    /// 測定用（probe）：知らせの回数・フレームのタイマーの発火の回数。
    notifies: u32,
    frame_timer_fires: u32,
}

/// 並びの 1 件。ターミナルごとに持つのはセッションと、伝えてある桁数・行数だけ（R-05）。
struct TermTab {
    session: Session,
    /// `Session` のグリッドに伝えてある桁数・行数（`view.size()` と違えば前面にするとき `resize` を送る）。
    grid: (u16, u16),
    /// 開いたときのシェルのファイル名（設定を後で変えても見出しは変わらない）。
    shell: String,
}

impl Terminals {
    fn new(win: &dyn Window) -> Self {
        let mut view = TerminalView::new();
        view.set_dpi(win.dpi());
        view.ensure_metrics(win.shaper());
        Self {
            list: TermList::new(),
            closing: Vec::new(),
            view,
            last_paint_us: None,
            timer_armed: false,
            drag: None,
            ime: None,
            ime_owner: None,
            close_target: None,
            notifies: 0,
            frame_timer_fires: 0,
        }
    }

    fn front(&self) -> Option<&TermTab> {
        self.list.active().map(|e| &e.value)
    }

    /// 並びと終了待ちの全セッション。
    fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.list
            .iter()
            .map(|e| &e.value.session)
            .chain(self.closing.iter())
    }
}

/// ターミナルの上のドラッグ（TV16・TV14）。
#[derive(Clone, Copy, Debug)]
enum Drag {
    /// 選択の起点（行の番号と桁：R-11。スクロールしても内容と一緒に動く）。
    Select(GridPos),
    /// つまみ：押した y と、そのときの表示位置。
    Thumb { grab_y: f32, offset: usize },
}

/// `CommandContext` に入れる（`terminal_running`：前面が Running または Exited、`terminal_exited`：前面が
/// Exited、ターミナルの数）。
pub(crate) fn ctx_flags(st: &AppState) -> (bool, bool, usize) {
    let Some(t) = st.terminal.as_ref() else {
        return (false, false, 0);
    };
    let n = t.list.len();
    match t.front().map(|f| f.session.state()) {
        Some(State::Running) => (true, false, n),
        Some(State::Exited(_)) => (true, true, n),
        _ => (false, false, n),
    }
}

/// 前面のターミナルがあるか。
pub(crate) fn has_front(st: &AppState) -> bool {
    st.terminal.as_ref().is_some_and(|t| t.front().is_some())
}

fn panel_visible(st: &AppState) -> bool {
    st.shell.panels().term_visible
}

/// ターミナルにキー・文字を送る状態か（フォーカスがターミナルで、メニューバーを操作中でない）。
fn terminal_focused(st: &AppState) -> bool {
    st.shell.focus() == Area::Terminal && st.shell.menu_bar_state() == MenuBarState::Inactive
}

/// 作業フォルダ：専用ウィンドウならその作業フォルダ（空ならホーム）、IDE ならワークスペースのルート、
/// 無ければホーム（BRL-013 2、A-014）。存在の確認はしない（ディスク I/O は制御スレッドが行い、無ければ
/// ホームへ：IF-001 §3.1）。どれも無ければ空（制御スレッドがホームにする）。
fn working_dir(st: &AppState) -> PathBuf {
    if let Some(cwd) = st.term_cwd.as_ref().filter(|c| !c.as_os_str().is_empty()) {
        return cwd.clone();
    }
    st.ws
        .workspace
        .as_ref()
        .map(|w| w.tree.root_path().to_path_buf())
        .or_else(|| st.paths.home_dir())
        .unwrap_or_default()
}

/// 見出しのシェル名（`Started` の前は開いたときの名前）。
fn tab_name(tab: &TermTab) -> &str {
    Some(tab.session.shell_name())
        .filter(|n| !n.is_empty())
        .unwrap_or(&tab.shell)
}

/// 見出しのタブを並びに合わせる。見た目が変わったら見出しの矩形を無効化する。
fn sync_header(st: &mut AppState, win: &dyn Window) {
    let (items, active) = match st.terminal.as_ref() {
        Some(t) => (
            t.list
                .iter()
                .map(|e| TermTabItem {
                    id: e.id.0,
                    label: format!("{}: {}", e.number, tab_name(&e.value)),
                    exited: matches!(e.value.session.state(), State::Exited(_)),
                })
                .collect(),
            t.list.active_id().map(|i| i.0),
        ),
        None => (Vec::new(), None),
    };
    if let Some(r) = st.shell.set_terminal_tabs(win.shaper(), items, active) {
        win.invalidate(Some(r));
    }
    sync_title(st, win);
}

/// 専用ウィンドウのタイトルを前面のターミナルに合わせる（TW13）。同じ題名なら `set_title` を呼ばない。
/// IDE（`term_cwd` が無い）では何もしない（タイトルは `sync_doc` が決める）。
pub(crate) fn sync_title(st: &mut AppState, win: &dyn Window) {
    if st.term_cwd.is_none() {
        return;
    }
    let front = st
        .terminal
        .as_ref()
        .and_then(|t| t.list.active())
        .map(|e| (e.number, tab_name(&e.value)));
    let dir = working_dir(st);
    let folder = dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy();
    let title = messages::term_window_title(front, &folder);
    if title != st.title {
        win.set_title(&title);
        st.title = title;
    }
}

/// 見出しの矩形・本体の矩形を無効化する。
fn invalidate_panel(st: &AppState, win: &dyn Window, header: bool, body: bool) {
    let l = st.shell.current_layout();
    if header && let Some(r) = l.term_header {
        win.invalidate(Some(r));
    }
    if body && let Some(r) = l.terminal {
        win.invalidate(Some(r));
    }
}

// ---------------------------------------------------------------------------
// 開く

/// `ViewToggleTerminal` を `Shell` が適用した後に呼ぶ（レイアウトは更新済み）。呼び出し側が全体を無効化する。
/// 隠したら前面は止めず知らせだけ止める（S-22、TF04・TF18）。表示したら前面の知らせを戻し、並びが空なら
/// 1 つ開く（TF02）。全部終了済みでも開かない（A-005、MT04）。
pub(crate) fn on_toggled(st: &mut AppState, win: &dyn Window) {
    if !panel_visible(st) {
        if let Some(t) = st.terminal.as_mut() {
            if let Some(f) = t.front() {
                f.session.hold();
            }
            disarm_timer(t, win);
        }
        return;
    }
    if let Some(f) = st.terminal.as_ref().and_then(Terminals::front) {
        f.session.show();
    }
    if st.terminal.as_ref().is_none_or(|t| t.list.is_empty()) {
        add_terminal(st, win);
    }
}

/// `Command::TerminalNew`（［新しいターミナル］・＋）。パネルが非表示なら表示し、フォーカスをターミナルへ。
/// 常に 1 つだけ加えて前面にする（MT02・MT03）。何かを変えたら true（呼び出し側がレイアウトを合わせて全体を
/// 無効化する）。`pty` が無ければ何もしない。
pub(crate) fn on_open_command(st: &mut AppState, win: &dyn Window) -> bool {
    if st.pty.is_none() {
        return false;
    }
    complete_ime(st, win);
    // エディタで変換中なら、フォーカスを移す前に確定を依頼する（確定文字列は持ち主のタブへ届く）
    if st.view.is_composing() {
        win.ime().complete();
    }
    if !panel_visible(st) {
        st.shell.apply(&Command::ViewToggleTerminal); // 表示し、フォーカスをターミナルへ（A-011）
    } else if st.shell.focus() != Area::Terminal {
        st.shell.set_focus(Area::Terminal);
    }
    add_terminal(st, win);
    true
}

/// 専用ウィンドウの最初の `resized`：ターミナルを 1 つ起動する（R-06。2 回目以降は何もしない）。
/// 呼び出し側（controller）が先にレイアウトを合わせてあること。IDE では何もしない。
pub(crate) fn start_window(st: &mut AppState, win: &dyn Window) {
    if st.term_cwd.is_none() || st.term_life != WindowLife::NotStarted {
        return;
    }
    st.term_life = WindowLife::Open;
    add_terminal(st, win);
}

/// 専用ウィンドウで、並びが空になって閉じるときか（R-07）。ダイアログ・終了の確認が無く、最初の起動が
/// 済んでいて、ターミナルが 1 つも無いとき。controller がコマンドとダイアログの処理の後に 1 か所で呼ぶ。
pub(crate) fn window_should_close(st: &AppState) -> bool {
    st.term_cwd.is_some()
        && st.term_life == WindowLife::Open
        && !st.has_any_dialog()
        && st.exit_flow.is_none()
        && st.terminal.as_ref().is_some_and(|t| t.list.is_empty())
}

/// `Command::TerminalNewWindow`：自分を専用ウィンドウとして起動する依頼を 1 回出す（待たない）。
/// フォルダは IDE ならワークスペース（無ければホーム）、専用ウィンドウならその作業フォルダ。失敗は別のスレッド
/// から `launch_errors` に積み、UI スレッドを起こして `notified` が E-302 にする。`launcher` が無ければ何もしない。
pub(crate) fn new_window(st: &mut AppState, win: &dyn Window) {
    let Some(launcher) = st.launcher.clone() else {
        return;
    };
    let errors = st.launch_errors.clone();
    let waker = win.waker();
    launcher.open_terminal_window(
        working_dir(st),
        Box::new(move |r| {
            if let Err(e) = r {
                errors
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(e);
                waker.wake();
            }
        }),
    );
}

/// `notified` から：積まれた起動の失敗を E-302（tag 21）にする。ログは種類・コードだけ（フォルダは書かない）。
pub(crate) fn on_launch_errors(st: &mut AppState, win: &dyn Window) {
    let errors = std::mem::take(
        &mut *st
            .launch_errors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    for e in errors {
        st.log(
            Level::Error,
            "terminal",
            "window_launch_failed",
            Some(e.kind),
            Some(e.code),
            None,
        );
        st.push_dialog(
            win,
            DialogRequest::Task {
                spec: messages::e302_task(e.kind, e.code),
                tag: messages::LAUNCH_ERROR_TAG,
            },
            Some("E-302"),
            Some(e.kind.name()),
        );
    }
}

/// タイマーを張っていれば止める。
fn disarm_timer(t: &mut Terminals, win: &dyn Window) {
    if std::mem::take(&mut t.timer_armed) {
        win.kill_timer(TERMINAL_FRAME_TIMER);
    }
}

/// ドラッグの途中ならやめて、マウスの捕捉を放す（MT23）。
fn cancel_drag(t: &mut Terminals, win: &dyn Window) {
    if t.drag.take().is_some() {
        win.capture(false);
    }
}

/// 新しいセッションを並びに加えて前面にし、シェルを起動する（TF02・TF03）。パネルが表示中（本体の矩形がある）で、
/// `pty` があるときだけ。それまでの前面は `hold()`（R-06）。
fn add_terminal(st: &mut AppState, win: &dyn Window) {
    let Some(pty) = st.pty.clone() else { return };
    let Some(body) = st.shell.current_layout().terminal else {
        return;
    };
    let req_shell = st.settings.shell.clone();
    let cwd = working_dir(st);
    let t = st.terminal.get_or_insert_with(|| Terminals::new(win));
    if let Some(f) = t.front() {
        f.session.hold();
    }
    cancel_drag(t, win);
    disarm_timer(t, win);
    t.ime = None;
    let grid = t.view.set_body(body);
    let mut session = Session::new(pty, win.waker(), st.term_now.clone(), grid.0, grid.1);
    session.set_exit_notice(messages::i301); // I-301 は Session が最終行に追記する
    let id = t.list.push(TermTab {
        session,
        grid,
        shell: file_part(&req_shell),
    });
    let outs = t.list.get_mut(id).map_or_else(Vec::new, |e| {
        e.value.session.open(OpenRequest {
            shell: req_shell,
            cwd,
            cols: grid.0,
            rows: grid.1,
        })
    });
    st.shell.set_terminal_attached(true);
    sync_header(st, win);
    invalidate_panel(st, win, true, true);
    apply_out(st, win, Some(id), outs);
}

/// 前面が変わった後の合わせ：ドラッグ・変換中の文字列・タイマーをやめ、新しい前面を `show()`、大きさが違えば
/// `resize`、見出しと本文を無効化する（R-06、MT07・MT09・MT23）。並びが空なら何もしない。
fn front_changed(st: &mut AppState, win: &dyn Window) {
    let visible = st.shell.current_layout().terminal.is_some();
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    cancel_drag(t, win);
    disarm_timer(t, win);
    t.ime = None;
    let size = t.view.size();
    let Some(e) = t.list.active_mut() else {
        return;
    };
    // パネルを隠している間は `Held` のまま・大きさも変えない（表示したとき `sync_body` が合わせる）
    if visible {
        e.value.session.show();
        if e.value.grid != size {
            e.value.grid = size;
            e.value.session.resize(size.0, size.1);
        }
    }
    st.shell.set_terminal_attached(true);
    sync_header(st, win);
    invalidate_panel(st, win, true, true);
}

/// 前面を替える（`change` が並びを動かし、変わったら true）。前を `hold()`、次を `show()`。変わったら true。
fn switch(
    st: &mut AppState,
    win: &dyn Window,
    change: impl FnOnce(&mut TermList<TermTab>) -> bool,
) -> bool {
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    let prev = t.list.active_id();
    if !change(&mut t.list) {
        return false;
    }
    if let Some(e) = prev.and_then(|p| t.list.get(p)) {
        e.value.session.hold();
    }
    complete_ime(st, win);
    front_changed(st, win);
    true
}

/// `Command::TerminalActivate(id)`（見出しのタブのクリック）。前面が変わったら true。
pub(crate) fn on_activate(st: &mut AppState, win: &dyn Window, id: u32) -> bool {
    switch(st, win, |l| l.activate(TermId(id)))
}

/// `Command::TerminalNext`（Ctrl+PageDown）。右端では左端へ。前面が変わったら true。
pub(crate) fn on_next(st: &mut AppState, win: &dyn Window) -> bool {
    switch(st, win, TermList::activate_next)
}

/// `Command::TerminalPrev`（Ctrl+PageUp）。左端では右端へ。前面が変わったら true。
pub(crate) fn on_prev(st: &mut AppState, win: &dyn Window) -> bool {
    switch(st, win, TermList::activate_prev)
}

/// 起動の失敗（`Pty::start` が `Err`、または `Spawned(Err)`）：E-301（tag 17）、ログ ERROR（種類・コード・
/// シェルのファイル名だけ：A-018）（TF20、FR-004）。失敗したものを並びから除き、ほかにターミナルがあれば
/// 元の前面を戻してパネルは表示のまま、無ければパネルを閉じてフォーカスをエディタへ（MT15・MT16）。
fn on_spawn_failed(st: &mut AppState, win: &dyn Window, id: TermId, e: PlatformError) {
    let mut name = file_part(&st.settings.shell);
    complete_ime(st, win);
    orphan_ime(st, id);
    if let Some(t) = st.terminal.as_mut() {
        let was_front = t.list.active_id() == Some(id);
        if let Some(tab) = t.list.remove_failed(id) {
            name = tab.shell;
        }
        if t.close_target == Some(id) {
            t.close_target = None;
        }
        if t.list.is_empty() {
            st.shell.set_terminal_attached(false);
            sync_header(st, win);
            hide_panel(st, win);
            win.shaper().forget_owner(layout_owner::terminal_owner(0));
        } else if was_front {
            front_changed(st, win);
        } else {
            sync_header(st, win);
        }
    }
    st.log(
        Level::Error,
        "terminal",
        "spawn_failed",
        Some(e.kind),
        Some(e.code),
        Some(PathBuf::from(&name)),
    );
    st.push_dialog(
        win,
        DialogRequest::Task {
            spec: messages::e301_task(&name, e.kind, e.code),
            tag: messages::TERM_ERROR_TAG,
        },
        Some("E-301"),
        Some(e.kind.name()),
    );
}

/// パネルを隠してフォーカスをエディタへ（A-016）。表示中のときだけ。
fn hide_panel(st: &mut AppState, win: &dyn Window) {
    // 専用ウィンドウは並びが空でもパネルを隠さない（閉じるのは controller：020 R-07）
    if !st.shell.term_only() {
        if panel_visible(st) {
            st.shell.apply(&Command::ViewToggleTerminal);
        }
        if st.shell.focus() == Area::Terminal {
            st.shell.set_focus(Area::Editor);
        }
    }
    if let Some(t) = st.terminal.as_mut() {
        if let Some(f) = t.front() {
            f.session.hold();
        }
        cancel_drag(t, win);
        t.ime = None;
        disarm_timer(t, win);
    }
    win.invalidate(None);
}

// ---------------------------------------------------------------------------
// 閉じる（FR-031〜FR-033・FR-035、SCR-014、TF22〜TF28、R-07・R-11）

fn close_state(s: State) -> TermCloseState {
    match s {
        State::NotStarted => TermCloseState::NotStarted,
        State::Starting => TermCloseState::Starting,
        State::Running => TermCloseState::Running,
        State::Exited(_) => TermCloseState::Exited,
        State::Closing => TermCloseState::Closing,
    }
}

/// 実行中のコマンドがあるか（終了の確認 C-002 の要否：BRL-006）。Running のときだけ子プロセスを数え、
/// 取れなければ「実行中」とみなす（BRL-015）。並びと終了待ちの全セッションを見る。無い・起動前・終了後は false。
pub(crate) fn running_now(st: &AppState) -> bool {
    st.terminal.as_ref().is_some_and(|t| {
        t.sessions()
            .any(|s| s.state() == State::Running && s.is_running().unwrap_or(true))
    })
}

/// 実行中の子プロセスの名前（C-002 に出す。最大 3：S-40）。並びの順。
pub(crate) fn running_names(st: &AppState) -> Vec<String> {
    st.terminal
        .as_ref()
        .map(|t| {
            t.sessions()
                .flat_map(Session::running_children)
                .take(MAX_CHILDREN)
                .collect()
        })
        .unwrap_or_default()
}

/// 実行中の子プロセスの総数（C-002 の「ほか n 件」：各セッションの `running_count` の合計）。数が取れない
/// セッションは 0 と数える（名前も取れないので、名前が無ければ行ごと省かれる）。
pub(crate) fn running_total(st: &AppState) -> usize {
    st.terminal.as_ref().map_or(0, |t| {
        t.sessions().map(|s| s.running_count().unwrap_or(0)).sum()
    })
}

/// ［ターミナルを閉じる］：前面を閉じる（確認は `request_close`）。レイアウトを変えたら true
/// （呼び出し側がレイアウトを合わせる）。
pub(crate) fn on_close_command(st: &mut AppState, win: &dyn Window) -> bool {
    let Some(id) = st.terminal.as_ref().and_then(|t| t.list.active_id()) else {
        return false;
    };
    request_close(st, win, id)
}

/// `Command::TerminalCloseId(id)`（タブの × ・中クリック）。レイアウトを変えたら true。
pub(crate) fn on_close_id(st: &mut AppState, win: &dyn Window, id: u32) -> bool {
    request_close(st, win, TermId(id))
}

/// 対象を閉じる：実行中なら C-009（tag 16）、そうでなければ確認なしで閉じる（BRL-006、BRL-015 1）。
fn request_close(st: &mut AppState, win: &dyn Window, id: TermId) -> bool {
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    let Some(e) = t.list.get(id) else {
        return false;
    };
    let s = &e.value.session;
    let state = s.state();
    let running = if state == State::Running {
        s.is_running()
    } else {
        Some(false)
    };
    match terminal_close(close_state(state), running) {
        TermCloseStep::Nothing => false,
        TermCloseStep::Ask => {
            let names = s.running_children();
            let total = s.running_count().unwrap_or(0);
            t.close_target = Some(id);
            st.push_dialog(
                win,
                DialogRequest::Task {
                    spec: messages::c009_task(&names, total),
                    tag: messages::TERM_CLOSE_TAG,
                },
                Some("C-009"),
                None,
            );
            false
        }
        TermCloseStep::CloseNow => {
            close_now(st, win, id);
            true
        }
    }
}

/// 閉じる：並びからすぐ外して `closing` へ移し、終了を頼む（待たない：FR-032）。前面なら次の前面を
/// 合わせ、後ろならフォーカスも前面も変えない。最後の 1 つならパネルを隠してフォーカスをエディタへ、
/// 文字のレイアウトを解放する（FR-033、A-016、MT13）。
fn close_now(st: &mut AppState, win: &dyn Window, id: TermId) {
    complete_ime(st, win);
    orphan_ime(st, id);
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let was_front = t.list.active_id() == Some(id);
    let Some(tab) = t.list.remove(id) else {
        return;
    };
    if t.close_target == Some(id) {
        t.close_target = None;
    }
    let mut session = tab.session;
    session.hold();
    let outs = session.close();
    if session.state() != State::NotStarted {
        t.closing.push(session);
    }
    let empty = t.list.is_empty();
    if empty {
        cancel_drag(t, win);
        st.shell.set_terminal_attached(false);
        sync_header(st, win);
        hide_panel(st, win);
        win.shaper().forget_owner(layout_owner::terminal_owner(0));
    } else if was_front {
        front_changed(st, win);
    } else {
        sync_header(st, win);
    }
    apply_out(st, win, None, outs);
}

/// ダイアログの結果（tag 16：C-009、tag 17：E-301）。処理したら true（レイアウトを変えたかは問わない）。
pub(crate) fn on_dialog_done(
    st: &mut AppState,
    win: &dyn Window,
    tag: u32,
    r: &DialogResult,
) -> bool {
    if tag == messages::TERM_ERROR_TAG || tag == messages::LAUNCH_ERROR_TAG {
        return true; // OK だけ
    }
    if tag != messages::TERM_CLOSE_TAG {
        return false;
    }
    // 答えが来たとき、対象がまだあるときだけ閉じる（R-11）。［閉じる(C)］は、その時点で終了済みでも閉じる
    // （TC08：判定し直さない）。対象が無くなっていれば何もしない（MT12）
    let target = st.terminal.as_mut().and_then(|t| t.close_target.take());
    if *r == DialogResult::Button(messages::BTN_TERM_CLOSE)
        && let Some(id) = target
        && st
            .terminal
            .as_ref()
            .is_some_and(|t| t.list.get(id).is_some())
    {
        close_now(st, win, id);
    }
    true
}

/// ウィンドウを閉じるとき（確認は `exit_flow`）：並びの全セッションへ終了を頼む（終了待ちのものは頼み済み）。
/// 待つのは `main` のループの後（`Win32Pty::wait_all`）。
pub(crate) fn shutdown(st: &mut AppState) {
    if let Some(t) = st.terminal.as_mut() {
        for e in t.list.iter_mut() {
            if matches!(
                e.value.session.state(),
                State::Running | State::Starting | State::Exited(_)
            ) {
                let _ = e.value.session.close();
            }
        }
    }
}

/// 測定用（`WM_APP + 0x55`、`ULIDE_PERF_READY` のときだけ win32 が呼ぶ）：1＝次の起動を失敗させる（A-008）。
pub(crate) fn perf_term(st: &mut AppState, code: u32) {
    if code == 1
        && let Some(p) = st.pty.as_ref()
    {
        p.perf_fail_next();
    }
}

// ---------------------------------------------------------------------------
// IME（FR-036、TF09・TF10、TV13）

/// ターミナルにフォーカスがあるときの IME の位置（前面のカーソルのセルと、その行）。無ければ `None`。
pub(crate) fn ime_rects(st: &AppState) -> Option<(RectDip, RectDip)> {
    if st.shell.focus() != Area::Terminal || st.shell.current_layout().terminal.is_none() {
        return None;
    }
    let t = st.terminal.as_ref()?;
    let f = t.front()?;
    let (cw, ch) = t.view.cell_size();
    let c = f.session.shared().lock().grid().cursor();
    let row = t.view.row_rect(c.row);
    let cell = RectDip {
        x: row.x + f32::from(c.col) * cw,
        y: row.y,
        w: cw,
        h: ch,
    };
    Some((cell, row))
}

/// 変換中なら確定させ、変換中の文字列を捨てる（切り替え・追加・閉じるの前：R-10）。`complete()` は後回しの
/// 処理で、`Commit` は切り替えの後に届くので、`ime_owner` が持ち主へ送る。
fn complete_ime(st: &mut AppState, win: &dyn Window) {
    if let Some(t) = st.terminal.as_mut()
        && t.ime.take().is_some()
    {
        win.ime().complete();
    }
}

/// 変換の持ち主 `id` が並びから外れる：後から届く `Commit` を捨てる。最後の 1 つならフォーカスがエディタへ
/// 移るので、`on_ime` より手前で捨てないとファイルに入ってしまう。
fn orphan_ime(st: &mut AppState, id: TermId) {
    if let Some(t) = st.terminal.as_mut()
        && t.ime_owner == Some(id)
    {
        t.ime_owner = None;
        st.ime_orphan = true;
    }
}

/// IME の通知（ターミナルにフォーカスがあるとき）。処理したら true。変換中はシェルへ送らず、確定を UTF-8 で
/// 変換を始めたターミナルへ送る（閉じていたら捨てる：MT18）。
pub(crate) fn on_ime(st: &mut AppState, win: &dyn Window, ev: &ImeEvent) -> bool {
    if st.shell.focus() != Area::Terminal {
        return false;
    }
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    let front = t.list.active_id();
    match ev {
        ImeEvent::Composition(c) if c.text.is_empty() => {
            t.ime = None;
            t.ime_owner = None;
        }
        ImeEvent::Composition(c) => {
            t.ime = Some(c.clone());
            t.ime_owner = front;
        }
        ImeEvent::Commit(text) => {
            t.ime = None;
            let owner = t.ime_owner.take().or(front);
            if !text.is_empty()
                && let Some(e) = owner.and_then(|id| t.list.get_mut(id))
            {
                e.value.session.input(text.as_bytes().to_vec());
            }
        }
        // `Commit` は必ず `End` より先に届く
        ImeEvent::End => {
            t.ime = None;
            t.ime_owner = None;
        }
    }
    invalidate_panel(st, win, false, true);
    true
}

// ---------------------------------------------------------------------------
// 測定用の要約（FR-040：内容は出さず、行のハッシュだけ：TF32）

/// FNV-1a 64（行のテキストの比較用）。
pub(crate) fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// `State` の測定用の名前。
fn state_name(s: State) -> &'static str {
    match s {
        State::NotStarted => "none",
        State::Starting => "starting",
        State::Running => "running",
        State::Exited(_) => "exited",
        State::Closing => "closing",
    }
}

/// 測定用の要約。並びが空でも `Terminals` があれば返し、`state` は `none`（019 data-model §6）。
/// 前面が無いときの既存の項目は既定値のまま。画面の文字・フォルダ・コマンドは含めない。
pub(crate) fn probe(st: &AppState) -> Option<TerminalProbe> {
    let t = st.terminal.as_ref()?;
    let bar = st.shell.termbar_probe();
    let r = |r: RectDip| (r.x, r.y, r.w, r.h);
    let mut p = TerminalProbe {
        paints: t.view.paints,
        notifies: t.notifies,
        frame_timer_fires: t.frame_timer_fires,
        last_paint_qpc: t.last_paint_us.unwrap_or(0),
        panel_visible: st.shell.current_layout().terminal.is_some(),
        body: st
            .shell
            .current_layout()
            .terminal
            .map_or((0.0, 0.0, 0.0, 0.0), |b| (b.x, b.y, b.w, b.h)),
        cell: t.view.cell_size(),
        focused: st.shell.focus() == Area::Terminal,
        tabs: t
            .list
            .iter()
            .map(|e| TermTabProbe {
                number: e.number,
                state: state_name(e.value.session.state()),
                shell_pid: e.value.session.shell_pid().unwrap_or(0),
                rect: bar
                    .tabs
                    .iter()
                    .find(|(id, _)| *id == e.id.0)
                    .map_or((0.0, 0.0, 0.0, 0.0), |(_, rc)| r(*rc)),
            })
            .collect(),
        active_number: t.list.active().map_or(0, |e| e.number),
        closing: u32::try_from(t.closing.len()).unwrap_or(u32::MAX),
        add_rect: r(bar.add),
        ..TerminalProbe::default()
    };
    let Some(f) = t.front() else {
        return Some(p);
    };
    let shared = f.session.shared();
    let m = shared.lock();
    let g = m.grid();
    let rows = g.visible_rows(g.view_offset());
    let row_hash: Vec<u64> = rows.iter().map(|r| fnv1a(r.text.trim_end())).collect();
    let c = g.cursor();
    p.state = state_name(f.session.state());
    p.shell_pid = f.session.shell_pid().unwrap_or(0);
    p.cols = g.cols;
    p.rows = g.rows;
    p.cursor = (c.row, c.col);
    p.cursor_visible = c.visible;
    p.top_line_hash = row_hash.first().copied().unwrap_or(0);
    p.row_hash = row_hash;
    p.scrollback = g.scrollback_len();
    p.view_offset = g.view_offset();
    p.exit_code = f.session.exit_code();
    p.last_output_qpc = shared
        .last_output_qpc
        .load(std::sync::atomic::Ordering::Relaxed);
    p.header_exited = matches!(f.session.state(), State::Exited(_));
    Some(p)
}

/// DPI の変更（TV19）：セルの大きさを測り直し、桁数・行数が変わればシェルへ。
pub(crate) fn dpi_changed(st: &mut AppState, win: &dyn Window) {
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    t.view.refresh_metrics(win.shaper(), win.dpi());
    // パネルを隠している間は resize しない（表示したとき `sync_body` が合わせる：設定 A-012）。
    // 後ろのターミナルは前面にしたときに合わせる（MT19）
    if st.shell.current_layout().terminal.is_none() {
        return;
    }
    let grid = t.view.set_body(t.view.body());
    if let Some(e) = t.list.active_mut()
        && grid != e.value.grid
    {
        e.value.grid = grid;
        e.value.session.resize(grid.0, grid.1);
    }
}

// ---------------------------------------------------------------------------
// セッションからの結果

/// `Session` が返した結果を実行する（見出し・ログ）。`target` はそのセッションの ID（終了待ちなら `None`）。
/// 前面と取り違えない（MT17）。
fn apply_out(st: &mut AppState, win: &dyn Window, target: Option<TermId>, outs: Vec<SessionOut>) {
    for out in outs {
        match out {
            SessionOut::Started => sync_header(st, win),
            // フォーカスは動かさない（A-016）。I-301 は追記済みなので、前面なら本体も描き直す（TF21）。
            // 後ろなら見出しだけ（本文は見えていない：MT17）
            SessionOut::Exited(_) => {
                sync_header(st, win);
                let front = st.terminal.as_ref().and_then(|t| t.list.active_id());
                if target.is_some() && target == front {
                    invalidate_panel(st, win, false, true);
                }
            }
            SessionOut::SpawnFailed(e) => {
                if let Some(id) = target {
                    on_spawn_failed(st, win, id, e);
                }
            }
            // 閉じ終えた：終了待ちは `on_notified` が捨てる（R-07）
            SessionOut::Closed => {}
            // 内容・文言は記録しない（原則 V）
            SessionOut::LogForceKill => {
                st.log(Level::Warn, "terminal", "force_kill", None, None, None)
            }
            SessionOut::LogWorkerError(_) => {
                st.log(Level::Error, "terminal", "worker_panic", None, None, None)
            }
        }
    }
}

/// シェル設定のファイル名の部分だけ（ディレクトリは見出し・ログに出さない）。
fn file_part(shell: &str) -> String {
    shell.rsplit(['\\', '/']).next().unwrap_or(shell).to_owned()
}

// ---------------------------------------------------------------------------
// 知らせ・描画（R-03）

/// `notified` から：並びと終了待ちの全セッションのイベントを、それぞれのセッションの ID に対して処理し、
/// 前面の出力の知らせがあれば描き直しを頼む。後ろの出力は `Held` なので何も起こさない（MT06）。
/// ターミナルが無ければ何もしない（TF01）。解釈は読み取りスレッドで終わっているので、ここは無効化だけ（TF31）。
/// 何かを処理したら true（呼び出し側が IME の位置を合わせる：カーソルが動いたかもしれない）。
pub(crate) fn on_notified(st: &mut AppState, win: &dyn Window) -> bool {
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    // イベントが無ければ空の `Vec`（確保しない）。1 つあたりロック 1 回で、入力の経路ではない
    let mut batches: Vec<(Option<TermId>, Vec<SessionOut>)> = Vec::new();
    for e in t.list.iter_mut() {
        let outs = e.value.session.poll_events();
        if !outs.is_empty() {
            batches.push((Some(e.id), outs));
        }
    }
    for s in &mut t.closing {
        let outs = s.poll_events();
        if !outs.is_empty() {
            batches.push((None, outs));
        }
    }
    t.closing.retain(|s| s.state() != State::NotStarted); // `Closed` を受けたものを捨てる
    let any = !batches.is_empty();
    for (target, outs) in batches {
        apply_out(st, win, target, outs);
    }
    let Some(t) = st.terminal.as_mut() else {
        return any;
    };
    if t.front().is_some_and(|f| f.session.take_signal()) {
        t.notifies = t.notifies.wrapping_add(1);
        request_frame(st, win, false);
        return true;
    }
    any
}

/// `timer` から：`TERMINAL_FRAME_TIMER` なら一回限りのタイマーを止めて描き直す。処理したら true。
pub(crate) fn on_timer(st: &mut AppState, win: &dyn Window, id: TimerId) -> bool {
    if id != TERMINAL_FRAME_TIMER {
        return false;
    }
    win.kill_timer(id);
    if let Some(t) = st.terminal.as_mut() {
        t.timer_armed = false;
        t.frame_timer_fires = t.frame_timer_fires.wrapping_add(1);
        request_frame(st, win, true);
    }
    true
}

/// 出力の知らせ（`Held` になっている）を受けた。パネルが非表示なら `Held` のまま（TF18）。
/// 前回の描き直しから 16 ms 未満なら残りの時間のタイマー（TF16。`from_timer` ならもう待たない）、
/// そうでなければ変化のあった行の矩形だけ無効化する（TF15）。
fn request_frame(st: &mut AppState, win: &dyn Window, from_timer: bool) {
    let Some(body) = st.shell.current_layout().terminal else {
        if let Some(f) = st.terminal.as_ref().and_then(Terminals::front) {
            f.session.hold();
        }
        return;
    };
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let Some(f) = t.list.active().map(|e| &e.value) else {
        return;
    };
    if !from_timer && let Some(last) = t.last_paint_us {
        let since = (st.term_now)().saturating_sub(last);
        if since < FRAME_MIN_US {
            let ms = (FRAME_MIN_US - since).div_ceil(1000).max(1);
            win.set_timer(TERMINAL_FRAME_TIMER, u32::try_from(ms).unwrap_or(16));
            t.timer_armed = true;
            return;
        }
    }
    let dirty = f.session.shared().lock().grid_mut().take_dirty();
    let rows = dirty.range(t.view.size().1);
    if rows.is_empty() {
        // 見える変化が無かった：描かないので、ここで `Idle` に戻す（戻さないと次の知らせが来ない）。
        f.session.take_dirty();
        if f.session.paint_done() {
            win.waker().wake();
        }
        return;
    }
    let (top, bottom) = (t.view.row_rect(rows.start), t.view.row_rect(rows.end - 1));
    win.invalidate(Some(RectDip {
        x: body.x,
        y: top.y,
        w: body.w,
        h: bottom.bottom() - top.y,
    }));
}

/// 本体を描く（`paint_chrome` の前：ツリーと同じ位置）。パネルが非表示・無効領域と交わらないなら何もしない。
/// 描き終えたら `Idle` に戻し、その間に変化が残っていれば自分を起こす（TF17）。
pub(crate) fn paint(st: &mut AppState, win: &dyn Window, r: &mut dyn Renderer, dirty: RectDip) {
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let Some(f) = t.list.active().map(|e| &e.value) else {
        return;
    };
    if st.shell.current_layout().terminal.is_none() || !t.view.body().intersects(&dirty) {
        return;
    }
    let focused = st.shell.focus() == Area::Terminal;
    let need = t.view.rows_for_dirty(dirty);
    // 変化の印を下ろしてから写しを作る：この後の出力は `paint_done` が見つける
    f.session.take_dirty();
    let snap = {
        let shared = f.session.shared();
        let mut model = shared.lock();
        // 変化のあった行の印もここで下ろす（描く行の分）。今回の描画に入らない行が残っていれば、印を戻して
        // 次の知らせ（`paint_done` → 16 ms のまとめ）に回す。ここで無効化すると、出力が続く間 16 ms を待たずに
        // 描き続けてしまう（TM3）
        let rows = t.view.size().1;
        let d = model.grid_mut().take_dirty().range(rows);
        let before = d.start..d.end.min(need.start);
        let after = d.start.max(need.end)..d.end;
        if !before.is_empty() || !after.is_empty() {
            model.grid_mut().mark_dirty_rows(before);
            model.grid_mut().mark_dirty_rows(after);
            shared
                .dirty
                .store(true, std::sync::atomic::Ordering::Release);
        }
        t.view.snapshot(&model, need.clone())
    }; // ロックはここで放す（TV20）
    t.view.paint(
        r,
        win.shaper(),
        &snap,
        st.shell.theme(),
        dirty,
        focused,
        t.ime.as_ref(),
    );
    t.last_paint_us = Some((st.term_now)());
    if f.session.paint_done() {
        win.waker().wake();
    }
}

/// 本体の矩形をレイアウトに合わせる（`sync_view_rect` から：リサイズ・パネルの開閉・分割線のドラッグの後）。
/// 桁数・行数が変わったら `Session::resize`（グリッドを直ちに合わせ、pty へ渡す：TF30）。
/// パネルが非表示（矩形が無い）なら何もしない。
pub(crate) fn sync_body(st: &mut AppState) {
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let Some(body) = st.shell.current_layout().terminal else {
        return;
    };
    // 後ろのターミナルは前面にしたときに合わせる（MT09）
    let Some(e) = t.list.active_mut() else {
        return;
    };
    if t.view.body() == body && t.view.grid_size(body) == e.value.grid {
        return;
    }
    let grid = t.view.set_body(body);
    if grid != e.value.grid {
        e.value.grid = grid;
        e.value.session.resize(grid.0, grid.1);
    }
}

// ---------------------------------------------------------------------------
// スクロールバック・選択・コピー・貼り付け（FR-024〜FR-028、TV14〜TV17、TF13・TF14）

/// 表示位置を `delta` 行動かす（正＝さかのぼる）。変わったら本体を描き直す。
fn scroll_by(st: &mut AppState, win: &dyn Window, delta: i64) {
    let Some(f) = st.terminal.as_ref().and_then(Terminals::front) else {
        return;
    };
    let changed = {
        let shared = f.session.shared();
        let mut m = shared.lock();
        let g = m.grid_mut();
        let cur = g.view_offset();
        let want = if delta >= 0 {
            cur.saturating_add(delta.unsigned_abs() as usize)
        } else {
            cur.saturating_sub(delta.unsigned_abs() as usize)
        };
        g.set_view_offset(want) != cur
    };
    if changed {
        invalidate_panel(st, win, false, true);
    }
}

/// 位置 `p`（本体の中）の行の番号と桁。本体の外は端に寄せる。
fn grid_pos_at(view: &TerminalView, session: &Session, p: PointDip) -> Option<GridPos> {
    let (cw, ch) = view.cell_size();
    let body = view.body();
    let (cols, rows) = view.size();
    if cw <= 0.0 || ch <= 0.0 || rows == 0 {
        return None;
    }
    let row = (((p.y - body.y) / ch).floor().max(0.0) as u16).min(rows - 1);
    let col = (((p.x - body.x) / cw).floor().max(0.0) as u16).min(cols.saturating_sub(1));
    let shared = session.shared();
    let m = shared.lock();
    let g = m.grid();
    let view = g.visible_rows(g.view_offset());
    view.get(usize::from(row))
        .map(|r| GridPos { line_id: r.id, col })
}

/// 選択・つまみのドラッグ中か。
pub(crate) fn is_dragging(st: &AppState) -> bool {
    st.terminal.as_ref().is_some_and(|t| t.drag.is_some())
}

/// マウス（TV14〜TV17）。ターミナルの上の操作・ドラッグの続きを処理したら true（呼び出し側は他へ渡さない）。
/// フォーカスの移動は `Shell` が行う（呼び出し側が先に `Shell::on_mouse` を呼ぶ）。
pub(crate) fn on_mouse(st: &mut AppState, win: &dyn Window, e: &MouseEvent) -> bool {
    let Some(body) = st.shell.current_layout().terminal else {
        return false;
    };
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    let Some(f) = t.list.active().map(|e| &e.value) else {
        return false;
    };
    // ドラッグの続き
    if let Some(drag) = t.drag {
        match e.kind {
            MouseKind::Move => {
                match drag {
                    Drag::Select(anchor) => {
                        if let Some(head) = grid_pos_at(&t.view, &f.session, e.pos) {
                            f.session
                                .shared()
                                .lock()
                                .grid_mut()
                                .set_selection(Selection { anchor, head });
                        }
                    }
                    Drag::Thumb { grab_y, offset } => {
                        let sb = f.session.shared().lock().grid().scrollback_len();
                        let track = t.view.scrollbar_track();
                        let thumb = t.view.scrollbar_thumb(sb, offset);
                        let room = (track.h - thumb.h).max(1.0);
                        let lines = ((grab_y - e.pos.y) / room * sb as f32).round() as i64;
                        let want = (offset as i64 + lines).clamp(0, sb as i64) as usize;
                        f.session.shared().lock().grid_mut().set_view_offset(want);
                    }
                }
                invalidate_panel(st, win, false, true);
                return true;
            }
            MouseKind::Up => {
                t.drag = None;
                win.capture(false);
                return true;
            }
            _ => {}
        }
    }
    if !body.contains(e.pos) {
        return false;
    }
    match e.kind {
        MouseKind::Wheel {
            delta,
            horizontal: false,
        } => {
            let lines = i64::from(win.wheel_scroll_lines().max(1)) * i64::from(delta) / 120;
            scroll_by(st, win, lines);
            true
        }
        MouseKind::Down if e.button == MouseButton::Left => {
            let track = t.view.scrollbar_track();
            let sb = f.session.shared().lock().grid().scrollback_len();
            if sb > 0 && track.contains(e.pos) {
                let offset = f.session.shared().lock().grid().view_offset();
                let thumb = t.view.scrollbar_thumb(sb, offset);
                if thumb.contains(e.pos) {
                    t.drag = Some(Drag::Thumb {
                        grab_y: e.pos.y,
                        offset,
                    });
                    win.capture(true);
                } else {
                    // 溝のクリック：1 画面分
                    let page = i64::from(t.view.size().1.saturating_sub(1).max(1));
                    scroll_by(st, win, if e.pos.y < thumb.y { page } else { -page });
                }
                return true;
            }
            if let Some(p) = grid_pos_at(&t.view, &f.session, e.pos) {
                f.session.shared().lock().grid_mut().clear_selection();
                t.drag = Some(Drag::Select(p));
                win.capture(true);
                invalidate_panel(st, win, false, true);
            }
            true
        }
        MouseKind::DoubleClick if e.button == MouseButton::Left => {
            if let Some(p) = grid_pos_at(&t.view, &f.session, e.pos) {
                let shared = f.session.shared();
                let mut m = shared.lock();
                let (anchor, head) = m.grid().word_at(p);
                m.grid_mut().set_selection(Selection { anchor, head });
                drop(m);
                invalidate_panel(st, win, false, true);
            }
            true
        }
        MouseKind::Down if e.button == MouseButton::Right => true, // メニューは呼び出し側（`context_menu`）
        _ => false,
    }
}

/// 右クリックのメニュー（TV17）。ターミナルの本体の上なら作る。
pub(crate) fn context_menu(
    st: &mut AppState,
    e: &MouseEvent,
    ctx: &ulide_ui::CommandContext,
) -> Option<ulide_platform::ui::PopupMenu> {
    if e.kind != MouseKind::Down || e.button != MouseButton::Right {
        return None;
    }
    let body = st.shell.current_layout().terminal?;
    let f = st.terminal.as_ref()?.front()?;
    if !body.contains(e.pos) {
        return None;
    }
    let has_sel = f.session.shared().lock().grid().selection().is_some();
    Some(st.shell.terminal_menu(e.pos, ctx, has_sel))
}

/// ［コピー］（Ctrl+Shift+C）：選択の文字列をクリップボードへ。選択が無ければ何もしない（TF13、FR-026）。
pub(crate) fn copy(st: &mut AppState, win: &dyn Window) {
    let Some(f) = st.terminal.as_ref().and_then(Terminals::front) else {
        return;
    };
    let text = {
        let shared = f.session.shared();
        let m = shared.lock();
        if m.grid().selection().is_none() {
            return;
        }
        m.grid().selection_text()
    };
    if text.is_empty() {
        return;
    }
    let _ = win.clipboard().set_text(&text);
}

/// ［貼り付け］（Ctrl+Shift+V）：クリップボードの文字列をシェルへ（TF14、FR-027）。
pub(crate) fn paste_clipboard(st: &mut AppState, win: &dyn Window) {
    let Some(f) = st.terminal.as_mut().and_then(|t| t.list.active_mut()) else {
        return;
    };
    let f = &mut f.value;
    if f.session.state() != State::Running {
        return;
    }
    let Ok(Some(text)) = win.clipboard().get_text() else {
        return;
    };
    let bracketed = f.session.shared().lock().modes().bracketed_paste;
    let bytes = paste::prepare(&text, bracketed);
    if bytes.is_empty() {
        return;
    }
    let offset = f.session.shared().lock().grid().view_offset();
    f.session.input(bytes);
    if offset > 0 {
        invalidate_panel(st, win, false, true);
    }
}

// ---------------------------------------------------------------------------
// 入力

/// `PassToShell` のキーをシェルへ送る（TF07）。送ったら true（`WM_CHAR` を作らせない）。
/// IDE が処理するキー（`Run`）・エンコードしないキー（Alt 付き・文字キー）は false。
pub(crate) fn on_key(st: &mut AppState, win: &dyn Window, e: &KeyEvent) -> bool {
    if e.composing || !terminal_focused(st) {
        return false;
    }
    let chord = KeyChord::from_event(e);
    let action = if st.shell.term_only() {
        keymap::term_window_lookup(chord, false) // 専用ウィンドウは表に無いキーを全部シェルへ（FR-007）
    } else {
        keymap::lookup(Area::Terminal, chord, false)
    };
    if action != KeyAction::PassToShell {
        return false;
    }
    // Shift+PageUp／PageDown はスクロールバック（表示行数 − 1：FR-024、KC14・TV15）
    if e.shift && !e.ctrl && !e.alt && (e.vk == keys::VK_PRIOR || e.vk == keys::VK_NEXT) {
        let page = st
            .terminal
            .as_ref()
            .map_or(1, |t| i64::from(t.view.size().1.saturating_sub(1).max(1)));
        scroll_by(st, win, if e.vk == keys::VK_PRIOR { page } else { -page });
        return true;
    }
    let Some(f) = st.terminal.as_mut().and_then(|t| t.list.active_mut()) else {
        return false;
    };
    let f = &mut f.value;
    let (offset, app_cursor) = {
        let shared = f.session.shared();
        let m = shared.lock();
        (m.grid().view_offset(), m.modes().app_cursor)
    };
    let Some(bytes) = keys::encode(e.vk, e.ctrl, e.shift, e.alt, app_cursor) else {
        return false;
    };
    let running = f.session.state() == State::Running;
    // Running 以外は Session が捨てる（FR-029）。送ったら表示を最新に戻す（Session が `view_offset = 0`）
    f.session.input(bytes);
    if running && offset > 0 {
        invalidate_panel(st, win, false, true);
    }
    true
}

/// `WM_CHAR` の文字をシェルへ送る（TF08）。制御文字（U+0020 未満と U+007F）は捨てる（Enter・Ctrl+C などは
/// `on_key` が送る：R-12）。ターミナルにフォーカスが無ければ何もしない。
pub(crate) fn on_char(st: &mut AppState, win: &dyn Window, text: &str) {
    if !terminal_focused(st) {
        return;
    }
    let Some(f) = st.terminal.as_mut().and_then(|t| t.list.active_mut()) else {
        return;
    };
    let f = &mut f.value;
    let s: String = text
        .chars()
        .filter(|&c| c >= ' ' && c != '\u{7f}')
        .collect();
    if s.is_empty() {
        return;
    }
    let offset = f.session.shared().lock().grid().view_offset();
    let running = f.session.state() == State::Running;
    f.session.input(s.into_bytes());
    if running && offset > 0 {
        invalidate_panel(st, win, false, true);
    }
}

#[cfg(test)]
mod tests;
