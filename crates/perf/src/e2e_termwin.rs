//! `ulide-perf e2e --only termwin`：E341〜E358（specs/020-terminal-window/contracts/perf-cli.md §1）。
//!
//! 専用ウィンドウは「IDE の子プロセスで、クラス `ULIDE.Main` を持つ新しい PID」として見つけて `Ide::attach` で記録し、
//! 既存の `Term`（probe・キー・メニュー・プロセスの一覧）をそのまま使う。終わらせるのは記録した PID（`Dw` の `Drop`）と、
//! 記録した専用ウィンドウのシェルとその子（`Sweep`）だけで、名前では終わらせない。途中で失敗・パニックしても残さない。
//! 判定は probe の `terminal`（タブ・矩形・状態・行のハッシュ）、プロセスの一覧、ウィンドウの題名・位置、画面の色。
//! ターミナルの入出力の文字列・フォルダのパスは detail に書かない（SC-015：番号・状態・真偽・件数だけ）。
//!
//! 実行の単位：IDE の起動ごとに使い捨てのデータ領域（`LOCALAPPDATA`）を渡し、利用者の本物の設定・退避には触れない。
//! 各手順は専用ウィンドウを自分で開き、終わりに閉じる。待ちは条件（probe・プロセス）の成立を上限つきで見る。
//! 基準機（101 配列＋日本語入力）は `VK_OEM_3` を送れない（DEC-0003）ので、E355 は JIS 配列なら物理キー、
//! そうでなければメニューの経路で確かめ、detail に経路を書く。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetMenuItemCount, GetMenuState, GetWindowRect, GetWindowTextW, HMENU,
    MF_BYPOSITION, MF_SEPARATOR, MN_GETHMENU, SMTO_ABORTIFHUNG, SWP_NOMOVE, SWP_NOZORDER,
    SendMessageTimeoutW, SetWindowPos,
};

use crate::capture::{self, LIGHT};
use crate::dialog::Answer;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS};
use crate::e2e_exit::Sweep;
use crate::e2e_recovery;
use crate::e2e_term::{
    THEME_ENV, Term, count_named, descendants, expected_cols, mode_con_rows, prepare_tc,
    still_alive, tabs_brief, wait_gone,
};
use crate::e2e_termtabs::{
    activate, add_terminal, alt_f4, click_add, ensure, lines_of, numbers, pid_of, remember_all,
    ring_next, run_in_each, tree_of, wait_added, wait_tree_has,
};
use crate::fixtures::{DataArea, Fixtures, RcDir};
use crate::input::{self, Mods};
use crate::layout::Panels;
use crate::probe::{Full, ProbeWindow, TermInfo};
use crate::proc::{self, Ide};

/// この群のステップ（18 個）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 18] = [
    "E341", "E342", "E343", "E344", "E345", "E346", "E347", "E348", "E349", "E350", "E351", "E352",
    "E353", "E354", "E355", "E356", "E357", "E358",
];

const WORKSPACE_ENV: &str = "ULIDE_PERF_WORKSPACE";
/// 製品名（タイトルの末尾：`ulide_ui::messages::PRODUCT_NAME`）
const PRODUCT: &str = "Ultra Lightweight IDE";
/// 「子が残らない」の判定までの時間（SC-006）
const ORPHAN_MS: u64 = 4_000;
/// 起きないことを見張る時間（確認が 2 回目に出ない、など）
const QUIET_MS: u64 = 1_000;
/// 開く操作の後に新しいウィンドウが現れるまでの上限
const OPEN_MS: u64 = 10_000;
/// 色の比較の許容（文字のにじみ）
const INK_TOL: u32 = 40;
/// 見出し（タブ）の高さ（DIP：本体の上）
const HEADER_H: f64 = 22.0;
/// メニュー［ターミナル(T)］の項目数（新規・新規ウィンドウ・閉じる・ウィンドウを閉じる・コピー・貼り付け）
const TERM_MENU_ITEMS: usize = 6;

// ---------------------------------------------------------------------------------------------
// 純粋な判定（単体テストの対象）

/// TW13：「{番号}: {シェル} — {フォルダ名} — ターミナル — 製品名」。シェル名は空でないこと
pub fn title_ok(title: &str, number: u64, folder: &str) -> bool {
    let head = format!("{number}: ");
    let tail = format!(" — {folder} — ターミナル — {PRODUCT}");
    title.starts_with(&head) && title.ends_with(&tail) && title.len() > head.len() + tail.len()
}

/// フォルダの表示名：最後の 1 要素。ドライブの直下などは、パスそのまま
pub fn folder_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

/// 本体の矩形（DIP：x, y, w, h）が、クライアント（`cw`×`ch` DIP）の左・右・下いっぱいまで広がり、上に見出し（22）と
/// メニューバーの分の余白があること（`tol` は枠の分）。満たさなければ理由
pub fn body_fills(body: [f64; 4], cw: f64, ch: f64, tol: f64) -> Result<(), String> {
    let [x, y, w, hh] = body;
    if w <= 0.0 || hh <= 0.0 {
        return Err(format!("the body is empty ({w:.0}x{hh:.0})"));
    }
    if x > tol || x + w < cw - tol || y + hh < ch - tol {
        return Err(format!(
            "the body {x:.0},{y:.0} {w:.0}x{hh:.0} does not reach the client edges ({cw:.0}x{ch:.0})"
        ));
    }
    if y - HEADER_H <= 0.0 {
        return Err("no menu bar above the tab header".into());
    }
    Ok(())
}

/// 位置（左上）が同じでない
pub fn positions_differ(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    (a.0, a.1) != (b.0, b.1)
}

/// 画面（カーソル・行・履歴）が変わった＝キーがシェルへ届いた
pub fn screen_changed(a: &TermInfo, b: &TermInfo) -> bool {
    a.cursor != b.cursor || a.row_hash != b.row_hash || a.scrollback != b.scrollback
}

/// IDE の形（エディタのタブ・文書・ターミナルのタブ・パネル）の要約：「変わらない」の比較用
pub fn shape(f: &Full) -> String {
    let term = f.terminal.as_ref().map_or("none".to_string(), |t| {
        format!("{} {}", t.panel_visible, tabs_brief(t))
    });
    format!(
        "tabs {:?} active {:?} hash {:016x} len {} terminal {term} dialog {:?}",
        f.tab_names(),
        f.active,
        f.p.hash,
        f.p.len,
        f.dialog
    )
}

/// キーがシェルへ届いた証拠の扱い（E357）
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ev {
    /// 画面が変わらなければ失敗
    Required,
    /// 変わったかを記録だけする
    Recorded,
    /// 見える変化はない
    No,
}

/// 専用ウィンドウのレイアウトの要約（本体・追加ボタン・パネル・番号・エディタの有無）：「レイアウトは不変」の比較用
fn layout_of(f: &Full) -> String {
    f.terminal.as_ref().map_or("none".to_string(), |t| {
        format!(
            "{:?} {:?} {} {:?} editor tabs {} tree {}",
            t.body,
            t.add_rect,
            t.panel_visible,
            numbers(t),
            f.tabs.len(),
            f.tree.is_some()
        )
    })
}

// ---------------------------------------------------------------------------------------------
// ウィンドウの道具

fn win_rect(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    let mut rc = RECT::default();
    // SAFETY: 自分が見つけたウィンドウと、書き込み先のローカル変数
    unsafe { GetWindowRect(hwnd, &mut rc).ok()? };
    Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
}

fn title_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: 同上
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// `hwnd` が前面になるまで最大 `ms`
fn foreground_within(hwnd: HWND, ms: u64) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        // SAFETY: 引数なし
        if unsafe { GetForegroundWindow() } == hwnd {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        sleep(Duration::from_millis(30));
    }
}

pub(crate) fn child_pids(parent: u32) -> Vec<u32> {
    proc::child_main_windows(parent)
        .iter()
        .map(|w| w.0)
        .collect()
}

/// `parent` の子で、`known` に無い表示中の `ULIDE.Main` が現れるまで最大 `ms`
pub(crate) fn wait_new_window(parent: u32, known: &[u32], ms: u64) -> Result<(u32, HWND), String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if let Some(w) = proc::pick_new(known, &proc::child_main_windows(parent)) {
            return Ok(w);
        }
        if Instant::now() >= end {
            return Err(format!(
                "no new terminal window (class {}, a visible child of pid {parent}) within {ms} ms ({} known)",
                proc::MAIN_CLASS,
                known.len()
            ));
        }
        sleep(Duration::from_millis(30));
    }
}

/// ここから新しい子が増えないこと（`known` 以外が 2 つ以上現れない）を `ms` 見張る。現れた数を返す
fn new_windows_within(parent: u32, known: &[u32], ms: u64) -> usize {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut max = 0;
    while Instant::now() < end {
        let n = proc::child_main_windows(parent)
            .iter()
            .filter(|w| !known.contains(&w.0))
            .count();
        max = max.max(n);
        sleep(Duration::from_millis(30));
    }
    max
}

/// 専用ウィンドウ 1 つ。`Drop` は、記録した PID（`Ide::attach` のハンドル）と、記録したシェルとその子（`Sweep`）だけを終わらせる
pub(crate) struct Dw<'a> {
    // 宣言の順に落とす：ウィンドウ → 記録したシェル
    pub(crate) tm: Term<'a>,
    pub(crate) sweep: Sweep,
}

impl Dw<'_> {
    pub(crate) fn pid(&self) -> u32 {
        self.tm.ed.ide.pid
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.tm.ed.ide.hwnd
    }

    pub(crate) fn t(&self) -> Result<TermInfo, String> {
        self.tm.t()
    }

    /// 並びのシェルとその子を、失敗しても残さない対象として記録する
    pub(crate) fn record(&mut self) {
        if let Ok(t) = self.t() {
            for x in t.tabs.iter().filter(|x| x.shell_pid != 0) {
                remember_all(&mut self.sweep, &tree_of(x.shell_pid));
            }
        }
    }

    /// 動いているか
    pub(crate) fn alive(&self) -> bool {
        !self.tm.ed.ide.wait_exit(0)
    }

    /// 閉じる（確認には答える）。プロセスが自分で終わり、記録した子が 4 秒以内に無くなれば true
    pub(crate) fn finish(mut self) -> bool {
        self.record();
        let rec = self.sweep.0.clone();
        let exited = self.tm.ed.ide.close();
        exited && wait_gone(&rec, Instant::now()).is_empty()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Cx<'a> {
    pub(crate) exe: &'a Path,
    pub(crate) shots: Option<&'a Path>,
    /// `termchild` を呼ぶ実行ファイル
    pub(crate) tc: &'a Path,
    pub(crate) home: &'a str,
}

fn make_ed<'a>(ide: Ide, shots: Option<&'a Path>) -> Result<Ed<'a>, String> {
    if !ProbeWindow::available(ide.hwnd) {
        return Err("the terminal window has no ULIDE.EditorProbe property".into());
    }
    let fx = Fixtures::bare(&format!("{}-{}", std::process::id(), proc::qpc()))?;
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    Ok(Ed {
        ide,
        win,
        fx,
        theme: &LIGHT,
        panels: Panels::default(),
        shots,
    })
}

/// 専用ウィンドウを対象にする（シェルの起動と記録だけ。プロンプトは待たない）
pub(crate) fn attach<'a>(cx: &Cx<'a>, ide: Ide, cwd: &str) -> Result<Dw<'a>, String> {
    let ed = make_ed(ide, cx.shots)?;
    let tm = Term {
        ed,
        tc: cx.tc.to_path_buf(),
        home: cwd.to_owned(),
    };
    let mut dw = Dw {
        tm,
        sweep: Sweep::default(),
    };
    dw.tm
        .wait_t("the first shell", 10_000, |t| t.shell_pid != 0)?;
    dw.record();
    Ok(dw)
}

/// 専用ウィンドウを対象にして、最初のプロンプト（`cwd>`）まで待つ
pub(crate) fn adopt_ide<'a>(cx: &Cx<'a>, ide: Ide, cwd: &str) -> Result<Dw<'a>, String> {
    let mut dw = attach(cx, ide, cwd)?;
    dw.tm.wait_prompt(cwd, 10_000)?;
    dw.record();
    Ok(dw)
}

fn adopt<'a>(cx: &Cx<'a>, pid: u32, hwnd: HWND, cwd: &str) -> Result<Dw<'a>, String> {
    adopt_ide(cx, Ide::attach(pid, hwnd)?, cwd)
}

/// 開く方法
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    /// Alt+T → W
    Menu,
    /// Ctrl+Alt+Shift+`VK_OEM_3`
    Key,
}

const CTRL_ALT_SHIFT: Mods = Mods {
    ctrl: true,
    shift: true,
    alt: true,
};

/// `host`（IDE または専用ウィンドウ）から専用ウィンドウを開く操作だけを行う
fn trigger(host: &Term, how: Open) -> Result<(), String> {
    match how {
        Open::Menu => host.menu(VK_W),
        Open::Key => {
            host.ed.fg()?;
            input::chord(CTRL_ALT_SHIFT, VK_OEM_3);
            Ok(())
        }
    }
}

/// `host` から開く → 新しい子のウィンドウを見つけて記録する → プロンプトまで待つ
fn spawn_by<'a>(cx: &Cx<'a>, host: &Term, cwd: &str, how: Open) -> Result<Dw<'a>, String> {
    let known = child_pids(host.ed.ide.pid);
    trigger(host, how)?;
    let (pid, hwnd) = wait_new_window(host.ed.ide.pid, &known, OPEN_MS)?;
    adopt(cx, pid, hwnd, cwd)
}

fn spawn_window<'a>(cx: &Cx<'a>, host: &Term, cwd: &str) -> Result<Dw<'a>, String> {
    spawn_by(cx, host, cwd, Open::Menu)
}

/// 前面を `ms` 以内に閉じる：途中で確認（ダイアログ）が出たら失敗
fn closes_unasked(dw: &Dw, ms: u64) -> Result<(), String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if dw.tm.ed.ide.wait_exit(100) {
            return Ok(());
        }
        if let Ok(f) = dw.tm.ed.full()
            && let Some(d) = f.dialog
        {
            return Err(format!("a dialog {d} was shown before the window closed"));
        }
        if Instant::now() >= end {
            return Err(format!("the window did not close within {ms} ms"));
        }
    }
}

/// `ping` を実行して、そのシェルの木に `PING.EXE` が現れるまで待ち、記録する
fn start_ping(dw: &mut Dw) -> Result<Vec<(u32, String)>, String> {
    let pid = dw.t()?.shell_pid;
    dw.tm.run("ping -n 60 127.0.0.1")?;
    let tree = wait_tree_has(pid, "PING.EXE", WAIT_MS)?;
    remember_all(&mut dw.sweep, &tree);
    Ok(tree)
}

/// 前面のターミナルへ、シェルのプロンプトから `echo` を打って、出力の行とプロンプトを確かめる
fn echo_ok(dw: &Dw, word: &str) -> Result<(), String> {
    dw.tm
        .run_expect(&format!("echo {word}"), word, WAIT_MS)
        .map(|_| ())
}

// ---------------------------------------------------------------------------------------------
// 実行の入れ物

/// 1 つの IDE（使い捨てのデータ領域）。専用ウィンドウは各手順が開いて閉じる
struct G<'a> {
    // 宣言の順に落とす：IDE → 記録した子 → データ領域
    tm: Term<'a>,
    sweep: Sweep,
    area: DataArea,
    cx: Cx<'a>,
    /// 専用ウィンドウの作業フォルダ（ワークスペースがあればそのルート、なければホーム）
    cwd: String,
}

type StepFn = for<'x, 'y> fn(&'x mut G<'y>) -> R;

impl<'a> G<'a> {
    fn start(cx: &Cx<'a>, ws: Option<&Path>) -> Result<G<'a>, String> {
        let area = DataArea::new()?;
        let ws_s = ws.map(|w| w.to_string_lossy().into_owned());
        let mut env = vec![(THEME_ENV, "light"), ("PROMPT", "$P$G")];
        if let Some(w) = &ws_s {
            env.push((WORKSPACE_ENV, w.as_str()));
        }
        let mut ed = e2e_recovery::launch(cx.exe, cx.shots, &area, &env)?;
        ed.theme = &LIGHT;
        if ws_s.is_some() {
            ed.wait("the workspace is open", 10_000, |f| f.tree.is_some())?;
        }
        let cwd = ws_s.unwrap_or_else(|| cx.home.to_owned());
        Ok(G {
            tm: Term {
                ed,
                tc: cx.tc.to_path_buf(),
                home: cwd.clone(),
            },
            sweep: Sweep::default(),
            area,
            cx: *cx,
            cwd,
        })
    }
}

fn mk(id: &'static str, r: R) -> Step {
    Step {
        id,
        pass: r.is_ok(),
        detail: match r {
            Ok(d) | Err(d) => d,
        },
    }
}

fn group(cx: &Cx, ws: Option<&Path>, steps: &[(&'static str, StepFn)], out: &mut Vec<Step>) {
    match G::start(cx, ws) {
        Ok(mut g) => {
            for &(id, f) in steps {
                g.tm.ed.recover();
                let st = mk(id, f(&mut g));
                eprintln!(
                    "[termwin] {} {} {}",
                    st.id,
                    if st.pass { "PASS" } else { "FAIL" },
                    st.detail
                );
                out.push(st);
            }
            let G { tm, sweep, .. } = g;
            tm.ed.finish();
            drop(sweep);
        }
        Err(e) => {
            for &(id, _) in steps {
                let st = mk(id, Err(format!("not run: {e}")));
                eprintln!("[termwin] {} FAIL {}", st.id, st.detail);
                out.push(st);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// US1：開く

/// E341：ワークスペースありでメニューから開く → 前面に開き、`cd` でルート。IDE のパネル・タブは不変
fn e341(g: &mut G) -> R {
    let cx = g.cx;
    // IDE のターミナルを開いておく（パネルが「不変」の対象になる）
    let it = g.tm.ensure_open()?;
    remember_all(&mut g.sweep, &tree_of(it.shell_pid));
    let before = shape(&g.tm.ed.full()?);
    let known = child_pids(g.tm.ed.ide.pid);
    g.tm.menu(VK_W)?;
    let (pid, hwnd) = wait_new_window(g.tm.ed.ide.pid, &known, OPEN_MS)?;
    // 前面かどうかは、道具が前面にする操作（`fg`）を行う前に見る
    let front = foreground_within(hwnd, 3_000);
    let dw = adopt(&cx, pid, hwnd, &g.cwd)?;
    let t = dw.tm.run_expect("cd", &g.cwd, WAIT_MS)?;
    let (shot, _) = dw.tm.snap("E341")?;
    let after = shape(&g.tm.ed.full()?);
    let d = format!(
        "new pid (child of the IDE) opened in front {front}, {}, `cd` printed the workspace root, shell pid {}, IDE unchanged {} (shot {}x{})",
        tabs_brief(&t),
        t.shell_pid,
        before == after,
        shot.w,
        shot.h
    );
    ensure(
        front && pid != g.tm.ed.ide.pid && before == after && t.tabs.len() == 1,
        || d.clone(),
    )?;
    dw.finish();
    Ok(d)
}

/// E342：ワークスペースなしで開く → `cd` でホーム
fn e342(g: &mut G) -> R {
    let cx = g.cx;
    let dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let t = dw.tm.run_expect("cd", &g.cwd, WAIT_MS)?;
    let d = format!(
        "no workspace: `cd` printed the home folder, {}, shell pid {}",
        tabs_brief(&t),
        t.shell_pid
    );
    ensure(t.tabs.len() == 1 && t.shell_pid != 0, || d.clone())?;
    dw.finish();
    Ok(d)
}

/// E343：続けて 2 回開く → 専用ウィンドウ 2 つ。位置が同じでない
fn e343(g: &mut G) -> R {
    let cx = g.cx;
    let a = spawn_window(&cx, &g.tm, &g.cwd)?;
    let b = spawn_window(&cx, &g.tm, &g.cwd)?;
    let (ra, rb) = (
        win_rect(a.hwnd()).ok_or("window A has no rectangle")?,
        win_rect(b.hwnd()).ok_or("window B has no rectangle")?,
    );
    let (ta, tb) = (a.t()?, b.t()?);
    let count = child_pids(g.tm.ed.ide.pid).len();
    let d = format!(
        "{count} windows (pids differ {}), position A {},{} B {},{} (differ {}), size {}x{} and {}x{}, shells differ {}",
        a.pid() != b.pid(),
        ra.0,
        ra.1,
        rb.0,
        rb.1,
        positions_differ(ra, rb),
        ra.2,
        ra.3,
        rb.2,
        rb.3,
        ta.shell_pid != tb.shell_pid
    );
    ensure(
        count == 2
            && a.pid() != b.pid()
            && a.hwnd() != b.hwnd()
            && positions_differ(ra, rb)
            && ta.shell_pid != 0
            && tb.shell_pid != 0
            && ta.shell_pid != tb.shell_pid,
        || d.clone(),
    )?;
    a.finish();
    b.finish();
    Ok(d)
}

/// E344：空白・日本語・`&`・`%` を含むフォルダで開く → そのフォルダ。専用ウィンドウから開いても同じ
fn e344(g: &mut G) -> R {
    let cx = g.cx;
    let w1 = spawn_window(&cx, &g.tm, &g.cwd)?;
    let t1 = w1.tm.run_expect("cd", &g.cwd, WAIT_MS)?;
    // 専用ウィンドウから開く：その作業フォルダ
    let w2 = spawn_window(&cx, &w1.tm, &g.cwd)?;
    let t2 = w2.tm.run_expect("cd", &g.cwd, WAIT_MS)?;
    let d = format!(
        "the folder with a space, Japanese, `&` and `%` printed by `cd` in the window opened from the IDE ({}) and in the one opened from that window ({})",
        tabs_brief(&t1),
        tabs_brief(&t2)
    );
    ensure(w1.pid() != w2.pid() && t1.shell_pid != t2.shell_pid, || {
        d.clone()
    })?;
    w2.finish();
    w1.finish();
    Ok(d)
}

/// 開いているメニュー（`#32768`）の項目数（区切り線を除く）。probe の `popup` はツリーのメニューだけなので OS に聞く
fn menu_items(ed: &Ed) -> usize {
    let Some(w) = ed
        .ide
        .windows()
        .into_iter()
        .find(|w| w.class == "#32768" && w.visible)
    else {
        return 0;
    };
    let mut hm = 0usize;
    // SAFETY: 見つけたメニューのウィンドウに、持っているメニューを聞くだけ（上限 1 秒）。消えていれば 0 のまま
    unsafe {
        SendMessageTimeoutW(
            w.hwnd,
            MN_GETHMENU,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            1_000,
            Some(&mut hm),
        );
        let hm = HMENU(hm as *mut _);
        (0..GetMenuItemCount(Some(hm)).max(0))
            .filter(|&i| GetMenuState(hm, i as u32, MF_BYPOSITION) & MF_SEPARATOR.0 == 0)
            .count()
    }
}

/// E345：画面の取り込み：メニューは［ターミナル］だけ、見出し・本体が全体を占める、タイトルは TW13
fn e345(g: &mut G) -> R {
    let cx = g.cx;
    let dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let tm = &dw.tm;
    let t = dw.t()?;
    let (_, _, cw, ch, sc) = tm.ed.info()?;
    let (cwd_dip, ch_dip) = (f64::from(cw) / f64::from(sc), f64::from(ch) / f64::from(sc));
    body_fills(t.body, cwd_dip, ch_dip, 4.0)?;
    // タイトル（TW13）
    let title = title_of(dw.hwnd());
    let title_good = title_ok(&title, t.active_number, &folder_name(&g.cwd));
    // メニュー：Alt+T は 6 項目、Alt+F・E・W・V は開かない
    tm.ed.fg()?;
    input::chord(Mods::ALT, VK_T);
    ensure(tm.ed.wait_popup(true, 2_000), || {
        "Alt+T did not open the Terminal menu".to_string()
    })?;
    let items = menu_items(&tm.ed);
    input::tap(VK_ESCAPE);
    input::tap(VK_ESCAPE);
    ensure(tm.ed.wait_popup(false, 2_000), || {
        "the Terminal menu did not close".to_string()
    })?;
    let mut opened = Vec::new();
    for (vk, name) in [(VK_F, "F"), (VK_E, "E"), (VK_W, "W"), (VK_V, "V")] {
        tm.ed.fg()?;
        input::chord(Mods::ALT, vk);
        if tm.ed.wait_popup(true, 600) {
            opened.push(name);
            input::tap(VK_ESCAPE);
            input::tap(VK_ESCAPE);
            tm.ed.wait_popup(false, 2_000);
        }
    }
    // Alt 単独の後の後始末：メニューバーの選択状態を解く
    input::tap(VK_ESCAPE);
    tm.ed.dock()?;
    let t = tm.wait_t("the terminal has the focus", WAIT_MS, |t| t.focused)?;
    // 画面：見出しは chrome_bg、本体の縁にフォーカス枠、メニューバーの右側（［ターミナル］の右）には文字がない
    let (shot, scale) = tm.snap("E345")?;
    let px = |v: f64| (v * scale).round() as i32;
    let hy = px(t.body[1] - HEADER_H / 2.0);
    let head = [0.5, 0.6, 0.7, 0.8]
        .iter()
        .filter(|fx| {
            capture::near(
                shot.pixel(px(t.body[0] + t.body[2] * **fx), hy),
                LIGHT.chrome_bg,
                capture::TOL,
            )
        })
        .count();
    let focus = shot.count_near(
        px(t.body[0] - 2.0),
        px(t.body[1] - HEADER_H),
        px(t.body[0] + t.body[2] + 2.0),
        px(t.body[1] + t.body[3] + 2.0),
        LIGHT.focus_border,
        capture::TOL,
    );
    let bar_bottom = px(t.body[1] - HEADER_H);
    let bar_left = shot.count_near(0, 0, px(120.0), bar_bottom, LIGHT.chrome_fg, INK_TOL);
    let bar_right = shot.count_near(px(160.0), 0, cw, bar_bottom, LIGHT.chrome_fg, INK_TOL);
    // 塗り残し：本体の下端・右端の内側（枠の 3 DIP 内）が、背景かフォーカス枠の色
    let ok_px = |x: f64, y: f64| {
        let c = shot.pixel(px(x), px(y));
        capture::near(c, LIGHT.bg, capture::TOL)
            || capture::near(c, LIGHT.focus_border, capture::TOL)
    };
    let (bx1, by1) = (t.body[0] + t.body[2], t.body[1] + t.body[3]);
    let edge = [
        ok_px(t.body[0] + t.body[2] * 0.5, by1 - 3.0),
        ok_px(t.body[0] + 20.0, by1 - 3.0),
        ok_px(bx1 - 20.0, by1 - 3.0),
        ok_px(bx1 - 15.0, t.body[1] + t.body[3] * 0.5),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    let d = format!(
        "title ok {title_good}, Alt+T menu items {items}, Alt+F/E/W/V opened {opened:?}, body {:.0},{:.0} {:.0}x{:.0} in client {cwd_dip:.0}x{ch_dip:.0} dip, header chrome_bg {head}/4, focus_border px {focus}, menu bar ink left {bar_left} right {bar_right}, unpainted-edge probes ok {edge}/4",
        t.body[0], t.body[1], t.body[2], t.body[3]
    );
    ensure(
        title_good
            && items == TERM_MENU_ITEMS
            && opened.is_empty()
            && head >= 3
            && focus >= 20
            && bar_left >= 5
            && bar_right == 0
            && edge >= 3,
        || d.clone(),
    )?;
    dw.finish();
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// US2：専用ウィンドウの中のタブ

/// ターミナルをちょうど `n` 個にする（メニューで足す。前面は最後に足したもの）
fn with_terminals(dw: &mut Dw, n: usize) -> Result<TermInfo, String> {
    let mut t = dw.t()?;
    while t.tabs.len() < n {
        t = add_terminal(&dw.tm)?;
    }
    dw.record();
    ensure(t.tabs.len() == n, || {
        format!("expected {n} terminals: {}", tabs_brief(&t))
    })?;
    Ok(t)
}

fn send(dw: &Dw, mods: Mods, vk: VIRTUAL_KEY) -> Result<(), String> {
    dw.tm.ed.fg()?;
    input::chord(mods, vk);
    Ok(())
}

/// E346：＋・メニューで 3 つ、Ctrl+PageUp／PageDown、Ctrl+Tab／Ctrl+Shift+Tab、クリックで切り替え（端で回る）
fn e346(g: &mut G) -> R {
    let cx = g.cx;
    let mut dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let t0 = dw.t()?;
    // ＋（追加ボタンの実際のクリック）で 2 つ目、メニューで 3 つ目
    let before = numbers(&t0);
    click_add(&dw.tm, &t0)?;
    let t1 = wait_added(&dw.tm, &before)?;
    let t = add_terminal(&dw.tm)?;
    dw.record();
    ensure(t.tabs.len() == 3 && t1.tabs.len() == 2, || {
        format!("expected 2 then 3 terminals: {}", tabs_brief(&t))
    })?;
    let nums = numbers(&t);
    let mut front = t.active_number;
    let mut wraps = 0;
    let mut log = Vec::new();
    let keys: [(Mods, VIRTUAL_KEY, bool, &str); 8] = [
        (Mods::CTRL, VK_NEXT, true, "Ctrl+PageDown"),
        (Mods::CTRL, VK_PRIOR, false, "Ctrl+PageUp"),
        (Mods::CTRL, VK_PRIOR, false, "Ctrl+PageUp"),
        (Mods::CTRL, VK_NEXT, true, "Ctrl+PageDown"),
        (Mods::CTRL, VK_TAB, true, "Ctrl+Tab"),
        (Mods::CTRL, VK_TAB, true, "Ctrl+Tab"),
        (Mods::CTRL_SHIFT, VK_TAB, false, "Ctrl+Shift+Tab"),
        (Mods::CTRL_SHIFT, VK_TAB, false, "Ctrl+Shift+Tab"),
    ];
    for (mods, vk, fwd, what) in keys {
        let want = ring_next(&nums, front, fwd).ok_or("no ring")?;
        if (fwd && want < front) || (!fwd && want > front) {
            wraps += 1;
        }
        send(&dw, mods, vk)?;
        let t = dw
            .tm
            .wait_t(&format!("{what} moves the front"), WAIT_MS, move |t| {
                t.active_number == want
            })?;
        ensure(t.tabs.len() == 3, || {
            format!("{what} changed the number of terminals: {}", tabs_brief(&t))
        })?;
        log.push(format!("{what}: {front}->{want}"));
        front = want;
    }
    // クリック：前面でないタブ
    let other = nums
        .iter()
        .copied()
        .find(|&n| n != front)
        .ok_or("no other tab")?;
    let cur = activate(&dw.tm, other)?;
    let one_window = child_pids(g.tm.ed.ide.pid).len() == 1;
    let d = format!(
        "{} tabs (add button, then menu), keys {}; wrapped {wraps} times; click on {other}: front {}, one window {one_window}",
        cur.tabs.len(),
        log.join(" "),
        cur.active_number
    );
    ensure(
        wraps >= 2 && cur.active_number == other && one_window,
        || d.clone(),
    )?;
    dw.finish();
    Ok(d)
}

/// E347：3 つで真ん中を閉じる（実行中なら C-009）、残りに入力できる
fn e347(g: &mut G) -> R {
    let cx = g.cx;
    let mut dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let t = with_terminals(&mut dw, 3)?;
    let nums = numbers(&t);
    let (n1, n2, n3) = (nums[0], nums[1], nums[2]);
    let (p1, p3) = (pid_of(&t, n1)?, pid_of(&t, n3)?);
    let (tree1, tree3) = (tree_of(p1), tree_of(p3));
    // 真ん中で ping → 閉じる → C-009（閉じる）
    activate(&dw.tm, n2)?;
    dw.tm.wait_prompt(&g.cwd, WAIT_MS)?;
    let tree2 = start_ping(&mut dw)?;
    dw.tm.menu(VK_C)?;
    dw.tm.ed.wait("C-009", WAIT_MS, |f| f.dialog_is("C-009"))?;
    sleep(Duration::from_millis(150));
    let t0 = Instant::now();
    Answer::Alt(VK_C).send(&dw.tm.ed.ide);
    let after = dw
        .tm
        .wait_t("the middle terminal is gone", WAIT_MS, move |t| {
            numbers(t) == [n1, n3]
        })?;
    let left = wait_gone(&tree2, t0);
    let others =
        still_alive(&tree1).len() == tree1.len() && still_alive(&tree3).len() == tree3.len();
    // 残りに入力できる（前面の 3）
    dw.tm.wait_prompt(&g.cwd, WAIT_MS)?;
    echo_ok(&dw, "three")?;
    // 何もしていない 1 を閉じる：確認なし
    activate(&dw.tm, n1)?;
    dw.tm.wait_prompt(&g.cwd, WAIT_MS)?;
    dw.tm.menu(VK_C)?;
    let last = dw
        .tm
        .wait_t("tab 1 is gone", WAIT_MS, move |t| numbers(t) == [n3])?;
    let asked = dw.tm.ed.full()?.dialog;
    dw.tm.wait_prompt(&g.cwd, WAIT_MS)?;
    echo_ok(&dw, "alone")?;
    let d = format!(
        "{} after closing the running middle (C-009), left after 4 s {left:?}, others alive {others}, input reached 3; idle 1 closed without a dialog {:?}: {}, input reached 3",
        tabs_brief(&after),
        asked,
        tabs_brief(&last)
    );
    ensure(
        left.is_empty() && others && asked.is_none() && after.active_number == n3 && dw.alive(),
        || d.clone(),
    )?;
    dw.finish();
    Ok(d)
}

/// E348：最後の 1 つを閉じる → ウィンドウとプロセスが無くなる。`exit` では残る
fn e348(g: &mut G) -> R {
    let cx = g.cx;
    // (a) `exit`：終了済みで残る → 閉じるとウィンドウも閉じる
    let dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let tree = tree_of(dw.t()?.shell_pid);
    dw.tm.run("exit")?;
    let x = dw
        .tm
        .wait_t("the terminal is exited", WAIT_MS, |t| t.state == "exited")?;
    let stays = !dw.tm.ed.ide.wait_exit(QUIET_MS as u32);
    let t0 = Instant::now();
    dw.tm.menu(VK_C)?;
    let closed_a = dw.tm.ed.ide.wait_exit(ORPHAN_MS as u32);
    let left_a = wait_gone(&tree, t0);
    // (b) 何もしていない最後の 1 つを閉じる
    let dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let tree = tree_of(dw.t()?.shell_pid);
    let t1 = Instant::now();
    dw.tm.menu(VK_C)?;
    let closed_b = closes_unasked(&dw, ORPHAN_MS);
    let left_b = wait_gone(&tree, t1);
    let d = format!(
        "(a) exit: {} (window stayed {stays}), then closing it: window gone {closed_a}, shell left {left_a:?}; (b) closing the last idle terminal: {closed_b:?}, shell left {left_b:?}",
        tabs_brief(&x)
    );
    ensure(
        stays
            && x.tabs.len() == 1
            && closed_a
            && left_a.is_empty()
            && closed_b.is_ok()
            && left_b.is_empty(),
        || d.clone(),
    )?;
    Ok(d)
}

/// E349：大きさを変える → シェルの桁数が本体の幅に合う
fn e349(g: &mut G) -> R {
    let cx = g.cx;
    let dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let t0 = dw.t()?;
    let (l, t, w, hh) = win_rect(dw.hwnd()).ok_or("no window rectangle")?;
    let mut log = Vec::new();
    let mut prev = t0;
    for (nw, nh) in [
        ((w - 300).max(560), (hh - 120).max(360)),
        (w + 240, hh + 80),
    ] {
        let want = (prev.cols, prev.rows);
        // SAFETY: 自分が見つけたウィンドウ。位置は変えない
        unsafe {
            SetWindowPos(dw.hwnd(), None, l, t, nw, nh, SWP_NOMOVE | SWP_NOZORDER)
                .map_err(|e| format!("SetWindowPos: {e}"))?;
        }
        let cur = dw
            .tm
            .wait_t("the columns or rows change", WAIT_MS, move |t| {
                (t.cols, t.rows) != want
            })?;
        let expect = expected_cols(cur.body[2], cur.cell.0);
        // シェルが実際にその桁数を知っている（`mode con`）
        dw.tm.wait_prompt(&g.cwd, WAIT_MS)?;
        dw.tm.run("mode con")?;
        let cands = mode_con_rows(cur.cols);
        let home = g.cwd.clone();
        let shell_cols = dw
            .tm
            .wait_t(
                "mode con shows the columns of the probe",
                WAIT_MS,
                move |t| {
                    t.row_hash.iter().any(|x| cands.contains(x))
                        && crate::e2e_term::at_prompt(t, &home)
                },
            )
            .is_ok();
        log.push(format!(
            "{}x{} -> {}x{} (from the body width {expect}, shell reports it {shell_cols})",
            want.0, want.1, cur.cols, cur.rows
        ));
        ensure(cur.cols == expect && shell_cols, || log.join("; "))?;
        prev = cur;
    }
    dw.finish();
    Ok(format!("window resized twice: {}", log.join("; ")))
}

// ---------------------------------------------------------------------------------------------
// US3：独立

/// E350・E351 の共通：専用ウィンドウで ping → IDE を終了／強制終了 → IDE の確認なし、ping と専用ウィンドウは継続して入力できる
fn ide_ends_window_lives(g: &mut G, kill: bool) -> R {
    let cx = g.cx;
    let mut dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let base = lines_of(&dw.t()?);
    let tree = start_ping(&mut dw)?;
    let pre = dw.tm.wait_t("the first ping replies", WAIT_MS, move |t| {
        lines_of(t) >= base + 2
    })?;
    let lines0 = lines_of(&pre);
    let mut asked = None;
    if kill {
        g.tm.ed.ide.terminate();
    } else {
        alt_f4(&g.tm)?;
        let end = Instant::now() + Duration::from_millis(5_000);
        while Instant::now() < end && !g.tm.ed.ide.wait_exit(100) {
            if let Ok(f) = g.tm.ed.full()
                && f.dialog.is_some()
            {
                asked = f.dialog;
                break;
            }
        }
    }
    let ide_gone = g.tm.ed.ide.wait_exit(if kill { 2_000 } else { 0 });
    // IDE が終わった後も、ping の出力が増え続ける（実行が続き、専用ウィンドウが描いている）
    let grown = dw.tm.wait_t("the ping keeps printing", 8_000, move |t| {
        lines_of(t) >= lines0 + 2
    })?;
    let ping_alive = still_alive(&tree).len() == tree.len();
    // 入力できる：Ctrl+C で止めて、次のコマンドが実行される
    send(&dw, Mods::CTRL, VK_C)?;
    dw.tm.wait_prompt(&g.cwd, WAIT_MS)?;
    echo_ok(&dw, "afterwards")?;
    let alive = dw.alive();
    let d = format!(
        "IDE {} (gone {ide_gone}, dialog {asked:?}); ping lines {lines0} -> {} (+{}), ping alive {ping_alive}, window alive {alive}, Ctrl+C then input reached the shell",
        if kill { "killed" } else { "closed by Alt+F4" },
        lines_of(&grown),
        lines_of(&grown) - lines0
    );
    ensure(
        ide_gone && asked.is_none() && ping_alive && alive && lines_of(&grown) >= lines0 + 2,
        || d.clone(),
    )?;
    dw.finish();
    Ok(d)
}

/// E350：IDE を終了 → IDE の確認なし
fn e350(g: &mut G) -> R {
    ide_ends_window_lives(g, false)
}

/// E351：IDE を強制終了
fn e351(g: &mut G) -> R {
    ide_ends_window_lives(g, true)
}

/// E352：2 つで実行中に閉じる → C-002 が 1 回、キャンセルで不変、終了するで 4 秒後に 0。待機中なら確認なし
fn e352(g: &mut G) -> R {
    let cx = g.cx;
    let mut dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let t = with_terminals(&mut dw, 2)?;
    run_in_each(&dw.tm, &t, "ping -n 60 127.0.0.1", |_, cur| {
        wait_tree_has(cur.shell_pid, "PING.EXE", WAIT_MS).map(|_| ())
    })?;
    dw.record();
    let t = dw.t()?;
    let trees: Vec<_> = t.tabs.iter().map(|x| tree_of(x.shell_pid)).collect();
    ensure(
        trees.iter().all(|x| count_named(x, "PING.EXE") == 1),
        || "each shell should run its own ping".into(),
    )?;
    let rec: Vec<(u32, String)> = trees.concat();
    // 閉じる → C-002 → キャンセル：不変、確認は 1 回だけ
    alt_f4(&dw.tm)?;
    dw.tm
        .ed
        .wait("C-002 on closing", WAIT_MS, |f| f.dialog_is("C-002"))?;
    sleep(Duration::from_millis(150));
    Answer::Esc.send(&dw.tm.ed.ide);
    dw.tm
        .ed
        .wait("the dialog closed", WAIT_MS, |f| f.dialog.is_none())?;
    let quiet = dw
        .tm
        .ed
        .never("a second dialog", QUIET_MS, |f| f.dialog.is_some())
        .is_ok();
    let kept = dw.t()?;
    let unchanged = dw.alive()
        && kept.tabs.len() == 2
        && kept.tabs.iter().all(|x| x.state == "running")
        && still_alive(&rec).len() == rec.len();
    // もう一度 → 終了する(E)：4 秒後に 0
    alt_f4(&dw.tm)?;
    dw.tm
        .ed
        .wait("C-002 again", WAIT_MS, |f| f.dialog_is("C-002"))?;
    sleep(Duration::from_millis(150));
    let t0 = Instant::now();
    Answer::Alt(VK_E).send(&dw.tm.ed.ide);
    let exited = dw.tm.ed.ide.wait_exit(ORPHAN_MS as u32);
    let left = wait_gone(&rec, t0);
    // 待機中：確認なしで閉じる（2 つ）
    let mut idle = spawn_window(&cx, &g.tm, &g.cwd)?;
    with_terminals(&mut idle, 2)?;
    let rec2 = idle.sweep.0.clone();
    alt_f4(&idle.tm)?;
    let idle_closed = closes_unasked(&idle, ORPHAN_MS);
    let left2 = wait_gone(&rec2, Instant::now());
    let d = format!(
        "2 running: C-002 once, Esc kept everything {unchanged} (no second dialog {quiet}); again, Exit: window gone {exited}, processes left after 4 s {left:?}; 2 idle: closed without a dialog {idle_closed:?}, shells left {left2:?}"
    );
    ensure(
        quiet && unchanged && exited && left.is_empty() && idle_closed.is_ok() && left2.is_empty(),
        || d.clone(),
    )?;
    Ok(d)
}

/// E353：専用ウィンドウを強制終了 → そのシェルと子が 4 秒後に 0。IDE のターミナルは継続
fn e353(g: &mut G) -> R {
    let cx = g.cx;
    // IDE のターミナルで ping
    let it = g.tm.ensure_open()?;
    let ide_pid = it.shell_pid;
    g.tm.run("ping -n 60 127.0.0.1")?;
    let ide_tree = wait_tree_has(ide_pid, "PING.EXE", WAIT_MS)?;
    remember_all(&mut g.sweep, &ide_tree);
    let mut dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let tree = start_ping(&mut dw)?;
    ensure(
        count_named(&tree, "PING.EXE") == 1 && count_named(&tree, "cmd.exe") == 1,
        || "the window should have one shell with one ping".to_string(),
    )?;
    let t0 = Instant::now();
    dw.tm.ed.ide.terminate();
    let gone = dw.tm.ed.ide.wait_exit(0);
    let left = wait_gone(&tree, t0);
    let ide_alive = !g.tm.ed.ide.wait_exit(0);
    let ide_term = g.tm.t()?;
    let ide_ping = still_alive(&ide_tree).len() == ide_tree.len();
    let d = format!(
        "window killed (gone {gone}), its shell and ping left after 4 s {left:?}; IDE alive {ide_alive}, IDE terminal {} ping alive {ide_ping}",
        ide_term.state
    );
    ensure(
        gone && left.is_empty() && ide_alive && ide_term.state == "running" && ide_ping,
        || d.clone(),
    )?;
    Ok(d)
}

/// E354：IDE を異常終了させて退避を残す → 専用ウィンドウを直接起動して閉じる → 専用ウィンドウで C-003 なし・退避は同じ。IDE で C-003
fn e354(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let (orig, snap0) = e2e_recovery::crash_with_edit(cx.exe, cx.shots, &area, &rc)?;
    // 専用ウィンドウを直接起動する（IDE と同じデータ領域）。IDE の退避の跡は、このウィンドウには見えない
    let env = [area.env(), (THEME_ENV, "light"), ("PROMPT", "$P$G")];
    let ide = proc::launch_term_window(cx.exe, cx.home, &env)?;
    let dw = adopt_ide(cx, ide, cx.home)?;
    let quiet = dw.tm.ed.never("C-003 in the terminal window", 3_000, |f| {
        f.dialog.is_some()
    });
    let closed = dw.finish();
    let same = e2e_recovery::snap_content(&e2e_recovery::dir_snap(&orig))
        == e2e_recovery::snap_content(&snap0);
    let folders = e2e_recovery::instances(&area);
    let only_orig = folders == vec![orig.clone()];
    // 次の IDE の起動で、今までどおり復元の確認が出る
    let ed = e2e_recovery::launch(cx.exe, cx.shots, &area, &[])?;
    let c003 = e2e_recovery::wait_c003(&ed, 1, e2e_recovery::LONG_MS);
    e2e_recovery::press_later(&ed);
    let _ = e2e_recovery::wait_scan_done(&ed);
    e2e_recovery::kill(ed);
    let d = format!(
        "terminal window opened directly and closed (closed {closed}): no dialog in 3 s {}, the crashed folder's files same (size and hash) {same}, only that folder under recovery\\ {only_orig}; next IDE start shows C-003 {}",
        quiet.is_ok(),
        c003.is_ok()
    );
    ensure(
        quiet.is_ok() && closed && same && only_orig && c003.is_ok(),
        || d.clone(),
    )?;
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// US4：キー

/// E355：開くキー（JIS 配列は実際のキー、101 配列はメニュー）→ 1 つ開く。専用ウィンドウからも開く。結果に経路を書く
fn e355(g: &mut G) -> R {
    let cx = g.cx;
    let jis = input::oem3_is_jis_at();
    let (how, route) = if jis {
        (Open::Key, "Ctrl+Alt+Shift+@ (JIS layout, physical key)")
    } else {
        (
            Open::Menu,
            "menu Terminal>New terminal window (W) (101 layout: VK_OEM_3 is the IME toggle and cannot be sent; Ctrl+Alt+Shift+@ itself: table test + JIS acceptance)",
        )
    };
    let known = child_pids(g.tm.ed.ide.pid);
    let a = spawn_by(&cx, &g.tm, &g.cwd, how)?;
    // 1 回の操作で開くのは 1 つだけ
    let extra = new_windows_within(g.tm.ed.ide.pid, &known, QUIET_MS).saturating_sub(1);
    let before = a.t()?;
    // 専用ウィンドウから：同じ作業フォルダで別のウィンドウ
    let b = spawn_by(&cx, &a.tm, &g.cwd, how)?;
    let after = a.t()?;
    // キーは専用ウィンドウのシェルへ渡らない（画面が変わらない）
    let passed = jis && screen_changed(&before, &after);
    let tb = b.tm.run_expect("cd", &g.cwd, WAIT_MS)?;
    let d = format!(
        "via {route}; from the IDE: 1 window (extra windows {extra}); from the window: another window (pids differ {}, shell {}), key reached the first shell {passed}",
        a.pid() != b.pid(),
        tb.shell_pid != 0
    );
    ensure(extra == 0 && a.pid() != b.pid() && !passed, || d.clone())?;
    b.finish();
    a.finish();
    Ok(d)
}

/// E356：キーボードだけで、開く・加える・切り替える・閉じる
fn e356(g: &mut G) -> R {
    let cx = g.cx;
    let mut dw = spawn_window(&cx, &g.tm, &g.cwd)?; // Alt+T → W
    let before = dw.t()?;
    // 加える：Alt+T → N
    let t = add_terminal(&dw.tm)?;
    dw.record();
    let nums = numbers(&t);
    let front = t.active_number;
    // 切り替える：Ctrl+PageUp
    let want = ring_next(&nums, front, false).ok_or("no ring")?;
    send(&dw, Mods::CTRL, VK_PRIOR)?;
    let sw = dw.tm.wait_t("Ctrl+PageUp switches", WAIT_MS, move |t| {
        t.active_number == want
    })?;
    // 閉じる：Alt+T → C（前面を閉じる）
    dw.tm.menu(VK_C)?;
    let one = dw
        .tm
        .wait_t("one terminal is left", WAIT_MS, |t| t.tabs.len() == 1)?;
    // ウィンドウを閉じる：Alt+T → X
    let tree = tree_of(one.shell_pid);
    let t0 = Instant::now();
    dw.tm.menu(VK_X)?;
    let closed = closes_unasked(&dw, ORPHAN_MS);
    let left = wait_gone(&tree, t0);
    let d = format!(
        "keys only: open (Alt+T W) {} -> add (Alt+T N) {} -> Ctrl+PageUp front {front}->{} -> close (Alt+T C) {} -> close the window (Alt+T X): {closed:?}, shell left {left:?}",
        tabs_brief(&before),
        tabs_brief(&t),
        sw.active_number,
        tabs_brief(&one)
    );
    ensure(
        before.tabs.len() == 1
            && t.tabs.len() == 2
            && sw.active_number == want
            && one.tabs.len() == 1
            && closed.is_ok()
            && left.is_empty(),
        || d.clone(),
    )?;
    Ok(d)
}

/// E357：専用ウィンドウで Ctrl+J・Ctrl+W・Ctrl+B・F6 → パネル・タブの操作が起きず、レイアウトは不変、キーはシェルへ届く
fn e357(g: &mut G) -> R {
    let cx = g.cx;
    let dw = spawn_window(&cx, &g.tm, &g.cwd)?;
    let tm = &dw.tm;
    let title0 = title_of(dw.hwnd());
    let mut log = Vec::new();
    // （名前、修飾、キー、シェルへ届いた証拠）。F6 は cmd が `^Z` を表示するので画面の変化を必須にする。Ctrl+J は
    // 画面が変わるか記録する（cmd が LF を無視しても失敗にしない）。Ctrl+W・Ctrl+B は見える変化がない
    let keys: [(&str, Mods, VIRTUAL_KEY, Ev); 4] = [
        ("Ctrl+J", Mods::CTRL, VK_J, Ev::Recorded),
        ("Ctrl+W", Mods::CTRL, VK_W, Ev::No),
        ("Ctrl+B", Mods::CTRL, VK_B, Ev::No),
        ("F6", Mods::default(), VK_F6, Ev::Required),
    ];
    for (name, mods, vk, evidence) in keys {
        tm.wait_prompt(&g.cwd, WAIT_MS)?;
        let f0 = tm.ed.full()?;
        let layout = layout_of(&f0);
        let t0 = f0.terminal.clone().ok_or("no terminal in the probe")?;
        tm.ed.fg()?;
        if mods == Mods::default() {
            input::tap(vk);
        } else {
            input::chord(mods, vk);
        }
        let delivered = match evidence {
            Ev::No => "no visible effect expected",
            _ => {
                let r = tm.wait_t(&format!("{name} reaches the shell"), 2_000, |t| {
                    screen_changed(&t0, t)
                });
                match (r.is_ok(), evidence) {
                    (true, _) => "delivered (the shell's screen changed)",
                    (false, Ev::Recorded) => "screen unchanged (recorded only)",
                    (false, _) => {
                        return Err(format!(
                            "{name} did not change the shell's screen (not delivered?)"
                        ));
                    }
                }
            }
        };
        // レイアウト（本体・追加ボタン・パネル・番号・エディタのタブとツリー）が変わらない
        tm.ed
            .never(&format!("{name} changes the layout"), 400, |f| {
                layout_of(f) != layout
            })?;
        let f1 = tm.ed.full()?;
        let focused = f1.terminal.as_ref().is_some_and(|t| t.focused);
        ensure(focused && f1.dialog.is_none(), || {
            format!("after {name}: focused {focused}, dialog {:?}", f1.dialog)
        })?;
        log.push(format!("{name}: {delivered}, layout same, focus kept"));
        // シェルを待機に戻す（F6 の ^Z・Ctrl+J の行を片付ける）
        input::tap(VK_ESCAPE);
    }
    let title1 = title_of(dw.hwnd());
    let d = format!("{}; title unchanged {}", log.join("; "), title0 == title1);
    ensure(title0 == title1, || d.clone())?;
    dw.finish();
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// 失敗

/// E358：最初のシェルの起動を失敗させる（存在しないシェルの設定）→ E-301 → OK でウィンドウとプロセスが無くなる。IDE は不変
fn e358(g: &mut G) -> R {
    let cx = g.cx;
    let it = g.tm.ensure_open()?;
    remember_all(&mut g.sweep, &tree_of(it.shell_pid));
    let before = shape(&g.tm.ed.full()?);
    // IDE は起動時に設定を読み終えている。次に開く専用ウィンドウだけが、この設定を使う
    let dir = g.area.path().join("UltraLightIDE");
    std::fs::create_dir_all(&dir).map_err(|e| format!("settings dir: {e}"))?;
    let file = dir.join("settings.toml");
    std::fs::write(&file, "[terminal]\nshell = \"ulide-no-such-shell.exe\"\n")
        .map_err(|e| format!("settings.toml: {e}"))?;
    let r = (|| {
        let known = child_pids(g.tm.ed.ide.pid);
        g.tm.menu(VK_W)?;
        let (pid, hwnd) = wait_new_window(g.tm.ed.ide.pid, &known, OPEN_MS)?;
        let dw = attach_failed(&cx, pid, hwnd, &g.cwd)?;
        dw.tm.ed.wait("E-301", WAIT_MS, |f| f.dialog_is("E-301"))?;
        // OK の前は閉じない
        let open_before_ok = dw.alive();
        sleep(Duration::from_millis(150));
        Answer::Enter.send(&dw.tm.ed.ide);
        let gone = dw.tm.ed.ide.wait_exit(ORPHAN_MS as u32);
        let kids = descendants(pid);
        Ok::<_, String>((open_before_ok, gone, kids.len()))
    })();
    let _ = std::fs::remove_file(&file);
    let (open_before_ok, gone, kids) = r?;
    let after = shape(&g.tm.ed.full()?);
    let d = format!(
        "E-301 shown, window open before OK {open_before_ok}, gone after OK {gone}, processes left under it {kids}; IDE unchanged {}",
        before == after
    );
    ensure(
        open_before_ok && gone && kids == 0 && before == after,
        || d.clone(),
    )?;
    Ok(d)
}

/// シェルが起動しない専用ウィンドウを対象にする（シェルの PID は無い）
fn attach_failed<'a>(cx: &Cx<'a>, pid: u32, hwnd: HWND, cwd: &str) -> Result<Dw<'a>, String> {
    let ed = make_ed(Ide::attach(pid, hwnd)?, cx.shots)?;
    Ok(Dw {
        tm: Term {
            ed,
            tc: cx.tc.to_path_buf(),
            home: cwd.to_owned(),
        },
        sweep: Sweep::default(),
    })
}

// ---------------------------------------------------------------------------------------------
// 実行

pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "USERPROFILE is not set".to_string())?;
    let (tc, ws) = prepare_tc()?;
    // 空白・日本語・`&`・`%` を含むフォルダ（E344）
    let base = tc.parent().ok_or("no temp folder")?.to_path_buf();
    let special: PathBuf = base.join("work dir 日本語 & 100%");
    std::fs::create_dir_all(&special).map_err(|e| format!("special folder: {e}"))?;
    std::fs::write(special.join("a.txt"), "a\n").map_err(|e| format!("special folder: {e}"))?;
    let cx = Cx {
        exe,
        shots,
        tc: &tc,
        home: &home,
    };
    let mut out = Vec::new();
    // ワークスペースあり（E341）
    group(&cx, Some(&ws), &[("E341", e341)], &mut out);
    // 特殊な名前のワークスペース（E344）
    group(&cx, Some(&special), &[("E344", e344)], &mut out);
    // ワークスペースなし：開く・表示・タブ・大きさ・キー・失敗（IDE に影響する E350・E351・E353 は別の IDE）
    group(
        &cx,
        None,
        &[
            ("E342", e342),
            ("E343", e343),
            ("E345", e345),
            ("E346", e346),
            ("E347", e347),
            ("E348", e348),
            ("E349", e349),
            ("E352", e352),
            ("E355", e355),
            ("E356", e356),
            ("E357", e357),
            ("E358", e358),
        ],
        &mut out,
    );
    group(&cx, None, &[("E350", e350)], &mut out);
    group(&cx, None, &[("E351", e351)], &mut out);
    group(&cx, None, &[("E353", e353)], &mut out);
    // E354 は自分で IDE を起動する（異常終了させて、同じデータ領域で起動し直す）
    let st = mk("E354", e354(&cx));
    eprintln!(
        "[termwin] {} {} {}",
        st.id,
        if st.pass { "PASS" } else { "FAIL" },
        st.detail
    );
    out.push(st);
    out.sort_by_key(|s| s.id);
    let _ = std::fs::remove_dir_all(&base);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_ids_are_e341_to_e358() {
        assert_eq!(STEP_IDS.len(), 18);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 341 + i));
        }
    }

    #[test]
    fn title_follows_tw13() {
        assert!(title_ok(
            "1: cmd.exe — work — ターミナル — Ultra Lightweight IDE",
            1,
            "work"
        ));
        assert!(!title_ok(
            "2: cmd.exe — work — ターミナル — Ultra Lightweight IDE",
            1,
            "work"
        ));
        assert!(!title_ok(
            "1: cmd.exe — other — ターミナル — Ultra Lightweight IDE",
            1,
            "work"
        ));
        // シェル名が空の題名・IDE の題名は不可
        assert!(!title_ok(
            "1:  — work — ターミナル — Ultra Lightweight IDE",
            1,
            "work"
        ));
        assert!(!title_ok("無題-1 — Ultra Lightweight IDE", 1, "work"));
    }

    #[test]
    fn folder_name_is_the_last_component_or_the_drive_root() {
        assert_eq!(folder_name(r"C:\Users\x"), "x");
        assert_eq!(folder_name(r"C:\"), r"C:\");
        assert_eq!(
            folder_name(r"C:\work dir 日本語 & 100%"),
            "work dir 日本語 & 100%"
        );
    }

    #[test]
    fn body_must_fill_the_client_below_a_menu_bar_and_header() {
        // メニューバー（22）＋見出し（22）の下から下端まで
        assert!(body_fills([0.0, 44.0, 960.0, 556.0], 960.0, 600.0, 4.0).is_ok());
        assert!(body_fills([2.0, 46.0, 955.0, 552.0], 960.0, 600.0, 4.0).is_ok());
        // 右が足りない・下が足りない・空
        assert!(body_fills([0.0, 44.0, 900.0, 556.0], 960.0, 600.0, 4.0).is_err());
        assert!(body_fills([0.0, 44.0, 960.0, 500.0], 960.0, 600.0, 4.0).is_err());
        assert!(body_fills([0.0, 44.0, 0.0, 0.0], 960.0, 600.0, 4.0).is_err());
        // メニューバーが無い（見出しが最上段）
        assert!(body_fills([0.0, 22.0, 960.0, 578.0], 960.0, 600.0, 4.0).is_err());
    }

    #[test]
    fn positions_and_screens() {
        assert!(positions_differ((10, 10, 960, 600), (40, 40, 960, 600)));
        assert!(!positions_differ((10, 10, 960, 600), (10, 10, 800, 500)));
        let a = TermInfo {
            cursor: (1, 2),
            row_hash: vec![1, 2],
            scrollback: 0,
            ..TermInfo::default()
        };
        let mut b = a.clone();
        assert!(!screen_changed(&a, &b));
        b.cursor = (1, 4);
        assert!(screen_changed(&a, &b));
        let mut c = a.clone();
        c.row_hash = vec![1, 3];
        assert!(screen_changed(&a, &c));
    }

    #[test]
    fn shape_changes_with_the_ide_state() {
        let mut f = Full::default();
        let s0 = shape(&f);
        assert_eq!(s0, shape(&f.clone()));
        f.p.len = 3;
        assert_ne!(s0, shape(&f));
        let g = Full {
            terminal: Some(TermInfo {
                panel_visible: true,
                ..TermInfo::default()
            }),
            ..Full::default()
        };
        assert_ne!(s0, shape(&g));
        assert!(layout_of(&g).contains("true"));
        assert_eq!(layout_of(&Full::default()), "none");
    }
}
