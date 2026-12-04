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
//! 後の単位（タスク）のための拡張点：
//! - 起動の失敗（E-301・パネルを閉じる・ログ）：[`on_spawn_failed`]
//! - 閉じる・貼り付け・コピー・選択・ホイール・IME・probe：`Command::TerminalClose` などの `dispatch` の腕と、
//!   [`on_key`]・[`on_char`] の隣に足す。`Session` の操作（`close`・`resize`・`input`）は `TerminalState.session`。
//! - IDE の終了（`close` の呼び出し）：`AppHandler::close` から [`TerminalState::session`] を使う。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ulide_core::close_flow::{TermCloseState, TermCloseStep, terminal_close};
use ulide_core::errlog::Level;
use ulide_platform::PlatformError;
use ulide_platform::ui::{
    Composition, DialogRequest, DialogResult, ImeEvent, KeyEvent, MouseButton, MouseEvent,
    MouseKind, PointDip, RectDip, Renderer, TerminalProbe, TimerId, Window, layout_owner,
};
use ulide_term::grid::{GridPos, Selection};
use ulide_term::session::{OpenRequest, Session, SessionOut, State};
use ulide_term::{keys, paste};
use ulide_ui::keymap::{self, KeyAction, KeyChord};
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

/// ターミナルの状態（最初に開くときに作る）。
pub(crate) struct TerminalState {
    pub(crate) session: Session,
    pub(crate) view: TerminalView,
    /// `Session` のグリッドに伝えてある桁数・行数（`view.size()` と違えば `resize` を送る）。
    grid: (u16, u16),
    /// 前回ターミナルを描いた時刻（`NowFn` のマイクロ秒）。
    last_paint_us: Option<u64>,
    /// `TERMINAL_FRAME_TIMER` を張っている。
    timer_armed: bool,
    /// マウスのドラッグ（選択・スクロールバーのつまみ）。
    drag: Option<Drag>,
    /// IME の変換中の文字列（カーソルの位置に描く：FR-036、TV13）。
    ime: Option<Composition>,
    /// 測定用（probe）：知らせの回数・フレームのタイマーの発火の回数。
    notifies: u32,
    frame_timer_fires: u32,
}

/// ターミナルの上のドラッグ（TV16・TV14）。
#[derive(Clone, Copy, Debug)]
enum Drag {
    /// 選択の起点（行の番号と桁：R-11。スクロールしても内容と一緒に動く）。
    Select(GridPos),
    /// つまみ：押した y と、そのときの表示位置。
    Thumb { grab_y: f32, offset: usize },
}

/// `CommandContext` に入れる（`terminal_running`：Running または Exited、`terminal_exited`：Exited）。
pub(crate) fn ctx_flags(st: &AppState) -> (bool, bool) {
    match st.terminal.as_ref().map(|t| t.session.state()) {
        Some(State::Running) => (true, false),
        Some(State::Exited(_)) => (true, true),
        _ => (false, false),
    }
}

fn panel_visible(st: &AppState) -> bool {
    st.shell.panels().term_visible
}

/// ターミナルにキー・文字を送る状態か（フォーカスがターミナルで、メニューバーを操作中でない）。
fn terminal_focused(st: &AppState) -> bool {
    st.shell.focus() == Area::Terminal && st.shell.menu_bar_state() == MenuBarState::Inactive
}

/// 作業フォルダ：ワークスペースのルート、無ければホーム（BRL-013 2、A-014）。存在の確認はしない
/// （ディスク I/O は制御スレッドが行い、無ければホームへ：IF-001 §3.1）。どちらも無ければ空
/// （制御スレッドがホームにする）。
fn working_dir(st: &AppState) -> PathBuf {
    st.ws
        .workspace
        .as_ref()
        .map(|w| w.tree.root_path().to_path_buf())
        .or_else(|| st.paths.home_dir())
        .unwrap_or_default()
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
/// 隠したらセッションは止めず知らせだけ止める（S-22、TF04・TF18）。表示したら知らせを戻し、
/// 未起動なら開く（TF02。Exited は表示だけ：TF05・A-005）。
pub(crate) fn on_toggled(st: &mut AppState, win: &dyn Window) {
    if !panel_visible(st) {
        if let Some(t) = st.terminal.as_mut() {
            t.session.hold();
            if std::mem::take(&mut t.timer_armed) {
                win.kill_timer(TERMINAL_FRAME_TIMER);
            }
        }
        return;
    }
    if let Some(t) = st.terminal.as_ref() {
        t.session.show();
    }
    open_if(st, win, |s| s == State::NotStarted);
}

/// `Command::TerminalOpen`（［ターミナルを開く］）。パネルが非表示なら表示してフォーカスをターミナルへ、
/// NotStarted・Exited・Closing（後で `reopen`）なら開く（TF06・TF25）。何かを変えたら true
/// （呼び出し側がレイアウトを合わせて全体を無効化する）。`pty` が無ければ何もしない。
pub(crate) fn on_open_command(st: &mut AppState, win: &dyn Window) -> bool {
    if st.pty.is_none() {
        return false;
    }
    let mut changed = false;
    if !panel_visible(st) {
        changed |= st.shell.apply(&Command::ViewToggleTerminal); // 表示し、フォーカスをターミナルへ（A-011）
        if let Some(t) = st.terminal.as_ref() {
            t.session.show();
        }
    } else if st.shell.focus() != Area::Terminal {
        st.shell.set_focus(Area::Terminal);
        changed = true;
    }
    changed |= open_if(st, win, |s| {
        matches!(
            s,
            State::NotStarted | State::Exited(_) | State::Closing { .. }
        )
    });
    changed
}

/// セッションが無いか、状態が `want` なら開く。開いたら true。
fn open_if(st: &mut AppState, win: &dyn Window, want: impl Fn(State) -> bool) -> bool {
    let needs = st.terminal.as_ref().is_none_or(|t| want(t.session.state()));
    if needs {
        open_session(st, win);
    }
    needs && st.terminal.is_some()
}

/// セッションを開く（TF02・TF03）。パネルが表示中（本体の矩形がある）で、`pty` があるときだけ。
fn open_session(st: &mut AppState, win: &dyn Window) {
    let Some(pty) = st.pty.clone() else { return };
    let Some(body) = st.shell.current_layout().terminal else {
        return;
    };
    let cwd = working_dir(st);
    if st.terminal.is_none() {
        let mut view = TerminalView::new();
        view.set_dpi(win.dpi());
        view.ensure_metrics(win.shaper());
        let grid = view.set_body(body);
        let mut session = Session::new(pty, win.waker(), st.term_now.clone(), grid.0, grid.1);
        session.set_exit_notice(messages::i301); // I-301 は Session が最終行に追記する
        st.terminal = Some(TerminalState {
            session,
            view,
            grid,
            last_paint_us: None,
            timer_armed: false,
            drag: None,
            ime: None,
            notifies: 0,
            frame_timer_fires: 0,
        });
    }
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let grid = t.view.set_body(body);
    t.grid = grid;
    let outs = t.session.open(OpenRequest {
        shell: st.settings.shell.clone(),
        cwd,
        cols: grid.0,
        rows: grid.1,
    });
    st.shell.set_terminal_attached(true);
    let name = file_part(&st.settings.shell);
    st.shell.set_terminal_header(Some(name), false);
    apply_out(st, win, outs);
}

/// 起動の失敗（`Pty::start` が `Err`、または `Spawned(Err)`）：E-301（tag 17）、パネルを閉じてフォーカスを
/// エディタへ、ログ ERROR（種類・コード・シェルのファイル名だけ：A-018）（TF20、FR-004）。
fn on_spawn_failed(st: &mut AppState, win: &dyn Window, e: PlatformError) {
    let name = file_part(&st.settings.shell);
    st.shell.set_terminal_attached(false);
    st.shell.set_terminal_header(None, false);
    hide_panel(st, win);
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
    if panel_visible(st) {
        st.shell.apply(&Command::ViewToggleTerminal);
    }
    if st.shell.focus() == Area::Terminal {
        st.shell.set_focus(Area::Editor);
    }
    if let Some(t) = st.terminal.as_mut() {
        t.session.hold();
        t.drag = None;
        t.ime = None;
        if std::mem::take(&mut t.timer_armed) {
            win.kill_timer(TERMINAL_FRAME_TIMER);
        }
    }
    win.invalidate(None);
}

// ---------------------------------------------------------------------------
// 閉じる（FR-031〜FR-033・FR-035、SCR-014、TF22〜TF28）

fn close_state(s: State) -> TermCloseState {
    match s {
        State::NotStarted => TermCloseState::NotStarted,
        State::Starting => TermCloseState::Starting,
        State::Running => TermCloseState::Running,
        State::Exited(_) => TermCloseState::Exited,
        State::Closing { .. } => TermCloseState::Closing,
    }
}

/// 実行中のコマンドがあるか（終了の確認 C-002 の要否：BRL-006）。Running のときだけ子プロセスを数え、
/// 取れなければ「実行中」とみなす（BRL-015）。無い・起動前・終了後は false。
pub(crate) fn running_now(st: &AppState) -> bool {
    st.terminal.as_ref().is_some_and(|t| {
        t.session.state() == State::Running && t.session.is_running().unwrap_or(true)
    })
}

/// 実行中の子プロセスの名前（C-002 に出す。最大 3：S-40）。
pub(crate) fn running_names(st: &AppState) -> Vec<String> {
    st.terminal
        .as_ref()
        .map(|t| t.session.running_children())
        .unwrap_or_default()
}

/// ［ターミナルを閉じる］：実行中なら C-009（tag 16）、そうでなければ確認なしで閉じる（BRL-006、BRL-015 1）。
/// レイアウトを変えたら true（呼び出し側がレイアウトを合わせる）。
pub(crate) fn on_close_command(st: &mut AppState, win: &dyn Window) -> bool {
    let Some(t) = st.terminal.as_ref() else {
        return false;
    };
    let state = t.session.state();
    let running = if state == State::Running {
        t.session.is_running()
    } else {
        Some(false)
    };
    match terminal_close(close_state(state), running) {
        TermCloseStep::Nothing => false,
        TermCloseStep::Ask => {
            let names = t.session.running_children();
            st.push_dialog(
                win,
                DialogRequest::Task {
                    spec: messages::c009_task(&names),
                    tag: messages::TERM_CLOSE_TAG,
                },
                Some("C-009"),
                None,
            );
            false
        }
        TermCloseStep::CloseNow => {
            close_now(st, win);
            true
        }
    }
}

/// 閉じる：セッションへ終了を頼み（待たない：FR-032）、パネルを隠してフォーカスをエディタへ（FR-033、A-016）。
fn close_now(st: &mut AppState, win: &dyn Window) {
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let outs = t.session.close();
    hide_panel(st, win);
    apply_out(st, win, outs);
}

/// ダイアログの結果（tag 16：C-009、tag 17：E-301）。処理したら true（レイアウトを変えたかは問わない）。
pub(crate) fn on_dialog_done(
    st: &mut AppState,
    win: &dyn Window,
    tag: u32,
    r: &DialogResult,
) -> bool {
    if tag == messages::TERM_ERROR_TAG {
        return true; // OK だけ
    }
    if tag != messages::TERM_CLOSE_TAG {
        return false;
    }
    // ［閉じる(C)］：その時点で終了済みでも閉じる（TC08：判定し直さない）
    if *r == DialogResult::Button(messages::BTN_TERM_CLOSE)
        && st.terminal.as_ref().is_some_and(|t| {
            matches!(
                t.session.state(),
                State::Running | State::Exited(_) | State::Starting
            )
        })
    {
        close_now(st, win);
    }
    true
}

/// ウィンドウを閉じるとき（単位 #14 が確認を足すまで確認なし：A-006）：実行中なら終了を頼む。待つのは
/// `main` のループの後（`Win32Pty::wait_active`）。
pub(crate) fn shutdown(st: &mut AppState) {
    if let Some(t) = st.terminal.as_mut()
        && matches!(
            t.session.state(),
            State::Running | State::Starting | State::Exited(_)
        )
    {
        let _ = t.session.close();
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

/// ターミナルにフォーカスがあるときの IME の位置（カーソルのセルと、その行）。無ければ `None`。
pub(crate) fn ime_rects(st: &AppState) -> Option<(RectDip, RectDip)> {
    if st.shell.focus() != Area::Terminal || st.shell.current_layout().terminal.is_none() {
        return None;
    }
    let t = st.terminal.as_ref()?;
    let (cw, ch) = t.view.cell_size();
    let c = t.session.shared().lock().grid().cursor();
    let row = t.view.row_rect(c.row);
    let cell = RectDip {
        x: row.x + f32::from(c.col) * cw,
        y: row.y,
        w: cw,
        h: ch,
    };
    Some((cell, row))
}

/// IME の通知（ターミナルにフォーカスがあるとき）。処理したら true。変換中はシェルへ送らず、確定を UTF-8 で送る。
pub(crate) fn on_ime(st: &mut AppState, win: &dyn Window, ev: &ImeEvent) -> bool {
    if st.shell.focus() != Area::Terminal {
        return false;
    }
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    match ev {
        ImeEvent::Composition(c) => t.ime = (!c.text.is_empty()).then(|| c.clone()),
        ImeEvent::Commit(text) => {
            t.ime = None;
            if !text.is_empty() {
                t.session.input(text.as_bytes().to_vec());
            }
        }
        ImeEvent::End => t.ime = None,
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

pub(crate) fn probe(st: &AppState) -> Option<TerminalProbe> {
    let t = st.terminal.as_ref()?;
    let state = match t.session.state() {
        State::NotStarted => "none",
        State::Starting => "starting",
        State::Running => "running",
        State::Exited(_) => "exited",
        State::Closing { .. } => "closing",
    };
    let shared = t.session.shared();
    let m = shared.lock();
    let g = m.grid();
    let rows = g.visible_rows(g.view_offset());
    let row_hash: Vec<u64> = rows.iter().map(|r| fnv1a(r.text.trim_end())).collect();
    let c = g.cursor();
    Some(TerminalProbe {
        state,
        shell_pid: t.session.shell_pid().unwrap_or(0),
        cols: g.cols,
        rows: g.rows,
        cursor: (c.row, c.col),
        cursor_visible: c.visible,
        top_line_hash: row_hash.first().copied().unwrap_or(0),
        row_hash,
        scrollback: g.scrollback_len(),
        view_offset: g.view_offset(),
        exit_code: t.session.exit_code(),
        paints: t.view.paints,
        notifies: t.notifies,
        frame_timer_fires: t.frame_timer_fires,
        last_output_qpc: shared
            .last_output_qpc
            .load(std::sync::atomic::Ordering::Relaxed),
        last_paint_qpc: t.last_paint_us.unwrap_or(0),
        header_exited: matches!(t.session.state(), State::Exited(_)),
        panel_visible: st.shell.current_layout().terminal.is_some(),
        body: st
            .shell
            .current_layout()
            .terminal
            .map_or((0.0, 0.0, 0.0, 0.0), |b| (b.x, b.y, b.w, b.h)),
        cell: t.view.cell_size(),
        focused: st.shell.focus() == Area::Terminal,
    })
}

/// DPI の変更（TV19）：セルの大きさを測り直し、桁数・行数が変わればシェルへ。
pub(crate) fn dpi_changed(st: &mut AppState, win: &dyn Window) {
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    t.view.refresh_metrics(win.shaper(), win.dpi());
    // パネルを隠している間は resize しない（表示したとき `sync_body` が合わせる：設定 A-012）
    if st.shell.current_layout().terminal.is_none() {
        return;
    }
    let grid = t.view.set_body(t.view.body());
    if grid != t.grid {
        t.grid = grid;
        t.session.resize(grid.0, grid.1);
    }
}

// ---------------------------------------------------------------------------
// セッションからの結果

/// `Session` が返した結果を実行する（見出し・ログ・文字の配置のキャッシュ）。
fn apply_out(st: &mut AppState, win: &dyn Window, outs: Vec<SessionOut>) {
    for out in outs {
        match out {
            SessionOut::Started => {
                let name = shell_name(st);
                st.shell.set_terminal_header(Some(name), false);
                invalidate_panel(st, win, true, false);
            }
            // フォーカスは動かさない（A-016）。I-301 は追記済みなので本体も描き直す（TF21）
            SessionOut::Exited(_) => {
                let name = shell_name(st);
                st.shell.set_terminal_header(Some(name), true);
                invalidate_panel(st, win, true, true);
            }
            SessionOut::SpawnFailed(e) => on_spawn_failed(st, win, e),
            SessionOut::Closed => {
                // 続けて開き直す（reopen）ならそのまま。未起動なら本体は `Shell` が描く
                let live = st
                    .terminal
                    .as_ref()
                    .is_some_and(|t| t.session.state() != State::NotStarted);
                st.shell.set_terminal_attached(live);
                let name = live.then(|| shell_name(st));
                st.shell.set_terminal_header(name, false);
                invalidate_panel(st, win, true, true);
            }
            SessionOut::ForgetLayouts => win.shaper().forget_owner(layout_owner::terminal_owner(0)),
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

/// 見出しのシェル名（`Started` の前に呼ばれたら要求したシェル名）。
fn shell_name(st: &AppState) -> String {
    st.terminal
        .as_ref()
        .map(|t| t.session.shell_name())
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| file_part(&st.settings.shell))
}

/// シェル設定のファイル名の部分だけ（ディレクトリは見出し・ログに出さない）。
fn file_part(shell: &str) -> String {
    shell.rsplit(['\\', '/']).next().unwrap_or(shell).to_owned()
}

// ---------------------------------------------------------------------------
// 知らせ・描画（R-03）

/// `notified` から：セッションのイベントを処理し、出力の知らせがあれば描き直しを頼む。
/// ターミナルが無ければ何もしない（TF01）。解釈は読み取りスレッドで終わっているので、ここは無効化だけ（TF31）。
/// 何かを処理したら true（呼び出し側が IME の位置を合わせる：カーソルが動いたかもしれない）。
pub(crate) fn on_notified(st: &mut AppState, win: &dyn Window) -> bool {
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    let outs = t.session.poll_events();
    let any = !outs.is_empty();
    if any {
        apply_out(st, win, outs);
    }
    let Some(t) = st.terminal.as_mut() else {
        return any;
    };
    if t.session.take_signal() {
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
        if let Some(t) = st.terminal.as_ref() {
            t.session.hold();
        }
        return;
    };
    let Some(t) = st.terminal.as_mut() else {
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
    let dirty = t.session.shared().lock().grid_mut().take_dirty();
    let rows = dirty.range(t.view.size().1);
    if rows.is_empty() {
        // 見える変化が無かった：描かないので、ここで `Idle` に戻す（戻さないと次の知らせが来ない）。
        t.session.take_dirty();
        if t.session.paint_done() {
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
    if st.shell.current_layout().terminal.is_none() || !t.view.body().intersects(&dirty) {
        return;
    }
    let focused = st.shell.focus() == Area::Terminal;
    let need = t.view.rows_for_dirty(dirty);
    // 変化の印を下ろしてから写しを作る：この後の出力は `paint_done` が見つける
    t.session.take_dirty();
    let snap = {
        let shared = t.session.shared();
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
    if t.session.paint_done() {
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
    if t.view.body() == body && t.view.grid_size(body) == t.grid {
        return;
    }
    let grid = t.view.set_body(body);
    if grid != t.grid {
        t.grid = grid;
        t.session.resize(grid.0, grid.1);
    }
}

// ---------------------------------------------------------------------------
// スクロールバック・選択・コピー・貼り付け（FR-024〜FR-028、TV14〜TV17、TF13・TF14）

/// 表示位置を `delta` 行動かす（正＝さかのぼる）。変わったら本体を描き直す。
fn scroll_by(st: &mut AppState, win: &dyn Window, delta: i64) {
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let changed = {
        let shared = t.session.shared();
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
fn grid_pos_at(t: &TerminalState, p: PointDip) -> Option<GridPos> {
    let (cw, ch) = t.view.cell_size();
    let body = t.view.body();
    let (cols, rows) = t.view.size();
    if cw <= 0.0 || ch <= 0.0 || rows == 0 {
        return None;
    }
    let row = (((p.y - body.y) / ch).floor().max(0.0) as u16).min(rows - 1);
    let col = (((p.x - body.x) / cw).floor().max(0.0) as u16).min(cols.saturating_sub(1));
    let shared = t.session.shared();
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
    // ドラッグの続き
    if let Some(drag) = t.drag {
        match e.kind {
            MouseKind::Move => {
                match drag {
                    Drag::Select(anchor) => {
                        if let Some(head) = grid_pos_at(t, e.pos) {
                            t.session
                                .shared()
                                .lock()
                                .grid_mut()
                                .set_selection(Selection { anchor, head });
                        }
                    }
                    Drag::Thumb { grab_y, offset } => {
                        let sb = t.session.shared().lock().grid().scrollback_len();
                        let track = t.view.scrollbar_track();
                        let thumb = t.view.scrollbar_thumb(sb, offset);
                        let room = (track.h - thumb.h).max(1.0);
                        let lines = ((grab_y - e.pos.y) / room * sb as f32).round() as i64;
                        let want = (offset as i64 + lines).clamp(0, sb as i64) as usize;
                        t.session.shared().lock().grid_mut().set_view_offset(want);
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
            let sb = t.session.shared().lock().grid().scrollback_len();
            if sb > 0 && track.contains(e.pos) {
                let offset = t.session.shared().lock().grid().view_offset();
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
            if let Some(p) = grid_pos_at(t, e.pos) {
                t.session.shared().lock().grid_mut().clear_selection();
                t.drag = Some(Drag::Select(p));
                win.capture(true);
                invalidate_panel(st, win, false, true);
            }
            true
        }
        MouseKind::DoubleClick if e.button == MouseButton::Left => {
            if let Some(p) = grid_pos_at(t, e.pos) {
                let shared = t.session.shared();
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
    let t = st.terminal.as_ref()?;
    if !body.contains(e.pos) {
        return None;
    }
    let has_sel = t.session.shared().lock().grid().selection().is_some();
    Some(st.shell.terminal_menu(e.pos, ctx, has_sel))
}

/// ［コピー］（Ctrl+Shift+C）：選択の文字列をクリップボードへ。選択が無ければ何もしない（TF13、FR-026）。
pub(crate) fn copy(st: &mut AppState, win: &dyn Window) {
    let Some(t) = st.terminal.as_ref() else {
        return;
    };
    let text = {
        let shared = t.session.shared();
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
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    if t.session.state() != State::Running {
        return;
    }
    let Ok(Some(text)) = win.clipboard().get_text() else {
        return;
    };
    let bracketed = t.session.shared().lock().modes().bracketed_paste;
    let bytes = paste::prepare(&text, bracketed);
    if bytes.is_empty() {
        return;
    }
    let offset = t.session.shared().lock().grid().view_offset();
    t.session.input(bytes);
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
    if keymap::lookup(Area::Terminal, KeyChord::from_event(e), false) != KeyAction::PassToShell {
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
    let Some(t) = st.terminal.as_mut() else {
        return false;
    };
    let (offset, app_cursor) = {
        let shared = t.session.shared();
        let m = shared.lock();
        (m.grid().view_offset(), m.modes().app_cursor)
    };
    let Some(bytes) = keys::encode(e.vk, e.ctrl, e.shift, e.alt, app_cursor) else {
        return false;
    };
    let running = t.session.state() == State::Running;
    // Running 以外は Session が捨てる（FR-029）。送ったら表示を最新に戻す（Session が `view_offset = 0`）
    t.session.input(bytes);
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
    let Some(t) = st.terminal.as_mut() else {
        return;
    };
    let s: String = text
        .chars()
        .filter(|&c| c >= ' ' && c != '\u{7f}')
        .collect();
    if s.is_empty() {
        return;
    }
    let offset = t.session.shared().lock().grid().view_offset();
    let running = t.session.state() == State::Running;
    t.session.input(s.into_bytes());
    if running && offset > 0 {
        invalidate_panel(st, win, false, true);
    }
}

#[cfg(test)]
mod tests;
