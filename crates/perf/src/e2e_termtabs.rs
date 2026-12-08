//! `ulide-perf e2e --only termtabs`：E323〜E340（specs/019-terminal-tabs/contracts/perf-cli.md §1）。
//!
//! 複数のターミナルのタブを、実際の操作（SendInput のクリック・キー・メニュー）で確かめる。判定は probe の `terminal`
//! （`tabs`・`active_number`・矩形・状態・シェルの PID・行のハッシュ）、プロセスの一覧（シェルとその子の生死）、画面の色
//! （前面のタブの背景・追加ボタンの記号）。probe だけで済む操作の模擬はしない。ターミナルの入出力の文字列は detail に書かない
//! （SC-015：ハッシュと長さ・番号・状態だけ）。
//!
//! 実行の単位：IDE の起動ごとに使い捨てのデータ領域（`LOCALAPPDATA`）を渡し、利用者の本物のデータには触れない。
//! 各手順は前の手順のターミナルに頼らず、`open_terminals` で必要な数にそろえてから始める（E323→E324 だけは ping を続ける
//! ために状態を引き継ぐ）。失敗しても、IDE（`Ide::drop`）と、自分が記録した PID（`Sweep`。名前の一括終了はしない）を残さない。
//! 待ちは条件の成立を probe・プロセスの一覧で見る。上限（`WAIT_MS` など）を付け、固定の sleep に頼らない
//! （「離れていた時間」と、表示の落ち着きを待つ入力の間だけが、時間そのものを使う手順）。
//!
//! 基準機（101 配列＋日本語入力）は `VK_OEM_3` を送れない（DEC-0003）ので、Ctrl+Shift+@ は JIS 配列なら物理キー、
//! そうでなければメニューの経路で確かめ、detail に経路を書く（E333）。Ctrl+J は実際のキーで確かめる（E334）。

use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::capture::{self, LIGHT};
use crate::clip::{self, ClipRestore};
use crate::dialog::{self, Answer};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_exit::Sweep;
use crate::e2e_recovery;
use crate::e2e_term::{
    THEME_ENV, Term, WM_PERF_TERM, at_prompt, count_named, descendants, expected_cols,
    mode_con_rows, prepare_tc, prompt, still_alive, tabs_brief, wait_gone,
};
use crate::fixtures::DataArea;
use crate::input::{self, Button, Mods};
use crate::probe::{Full, TermInfo};
use crate::proc;

/// この群のステップ（18 個）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 18] = [
    "E323", "E324", "E325", "E326", "E327", "E328", "E329", "E330", "E331", "E332", "E333", "E334",
    "E335", "E336", "E337", "E338", "E339", "E340",
];

/// 「子が残らない」の判定までの時間（SC-007）
const ORPHAN_MS: u64 = 4_000;
/// 起きないことを見張る時間（確認が 2 回目に出ない、など）
const QUIET_MS: u64 = 1_000;
/// 離れていた間の ping の行を数えるために、後ろに置く最短の時間（ping は 1 秒に 1 行）
const AWAY_MS: u64 = 4_000;
/// タブのあふれを探すときの上限（これだけ足しても溢れなければ失敗）
const OVERFLOW_CAP: usize = 40;
/// タブの矢印の幅（DIP：`ui::shell::tabbar::ARROW_W`）
const ARROW_W: f64 = 20.0;
/// 色の比較の許容（塗り・文字のにじみ）
const FILL_TOL: u32 = capture::TOL;
const INK_TOL: u32 = 40;

// ---------------------------------------------------------------------------------------------
// 純粋な判定・座標（単体テストの対象）

/// 画面の全行数の目安：履歴の行数 ＋ カーソルの行（出力が 1 行増えるごとに 1 増える）
pub fn total_lines(scrollback: u64, cursor_row: u64) -> u64 {
    scrollback + cursor_row
}

/// 前／次のターミナルの番号（端では反対の端へ回る）。1 つだけなら動かない
pub fn ring_next(nums: &[u64], front: u64, forward: bool) -> Option<u64> {
    let i = nums.iter().position(|&n| n == front)?;
    let n = nums.len();
    let j = if forward {
        (i + 1) % n
    } else {
        (i + n - 1) % n
    };
    Some(nums[j])
}

/// 前面を閉じたあとの前面：右隣、無ければ左隣。1 つも残らなければ None
pub fn after_close(nums: &[u64], closed: u64) -> Option<u64> {
    let i = nums.iter().position(|&n| n == closed)?;
    nums.get(i + 1)
        .or_else(|| i.checked_sub(1).and_then(|j| nums.get(j)))
        .copied()
}

/// タブのクリックの部位
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// 本体（名前のあたり。前面にする）
    Body,
    /// 閉じるボタン（×）
    Close,
}

/// タブの矩形（DIP：x, y, w, h）の中のクリックする位置。本体は名前の左のあたり、× は右端から 16 DIP
pub fn click_point(rect: [f64; 4], part: Part) -> (f64, f64) {
    let [x, y, w, h] = rect;
    let cy = y + h / 2.0;
    match part {
        Part::Body => (x + 20.0_f64.min((w - 24.0).max(0.0) / 2.0), cy),
        Part::Close => (x + w - 16.0, cy),
    }
}

/// 表示の並びに、タブが入りきらない（合計の幅が見出しのタブ領域 `[left, add_x]` を超える、または横に送られている）か
pub fn overflowing(rects: &[[f64; 4]], left: f64, add_x: f64) -> bool {
    let (Some(first), Some(last)) = (rects.first(), rects.last()) else {
        return false;
    };
    last[0] + last[2] > add_x + 0.5 || first[0] < left - 0.5
}

/// 前面のタブが全部見えているか。あふれているとき（矢印あり）は、両端の矢印（20 DIP）の内側
pub fn front_visible(rect: [f64; 4], left: f64, add_x: f64, arrows: bool) -> bool {
    let a = if arrows { ARROW_W } else { 0.0 };
    rect[0] >= left + a - 0.5 && rect[0] + rect[2] <= add_x - a + 0.5
}

/// `hash` が `1..=max` のどの数の文字列のハッシュか
pub fn number_of_row(hash: u64, max: u32) -> Option<u32> {
    (1..=max).find(|n| h(&n.to_string()) == hash)
}

// ---------------------------------------------------------------------------------------------
// 道具

pub(crate) fn ensure(cond: bool, msg: impl FnOnce() -> String) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg()) }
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

pub(crate) fn numbers(t: &TermInfo) -> Vec<u64> {
    t.tabs.iter().map(|x| x.number).collect()
}

pub(crate) fn lines_of(t: &TermInfo) -> u64 {
    total_lines(t.scrollback, t.cursor.0)
}

pub(crate) fn pid_of(t: &TermInfo, number: u64) -> Result<u32, String> {
    t.tabs
        .iter()
        .find(|x| x.number == number)
        .map(|x| x.shell_pid)
        .filter(|&p| p != 0)
        .ok_or_else(|| format!("tab {number} has no shell ({})", tabs_brief(t)))
}

/// シェルとその子孫（PID・名前）。シェルが無ければ空
pub(crate) fn tree_of(pid: u32) -> Vec<(u32, String)> {
    let all = proc::list_processes();
    let mut v: Vec<(u32, String)> = all
        .iter()
        .filter(|(p, _, _)| *p == pid)
        .map(|(p, _, n)| (*p, n.clone()))
        .collect();
    v.extend(descendants(pid));
    v
}

/// `pid` の木に `name` が現れるまで最大 `ms`。木を返す
pub(crate) fn wait_tree_has(pid: u32, name: &str, ms: u64) -> Result<Vec<(u32, String)>, String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let t = tree_of(pid);
        if count_named(&t, name) >= 1 {
            return Ok(t);
        }
        if Instant::now() >= end {
            return Err(format!(
                "{name} did not appear under shell {pid} within {ms} ms ({} processes)",
                t.len()
            ));
        }
        sleep(Duration::from_millis(50));
    }
}

/// 前面のターミナルに、新しいターミナルを［新しいターミナル(N)］で 1 つ足して、プロンプトまで待つ
pub(crate) fn add_terminal(tm: &Term) -> Result<TermInfo, String> {
    let before = numbers(&tm.t().unwrap_or_default());
    tm.menu(VK_N)?;
    wait_added(tm, &before)
}

/// `before`（足す前の番号）から 1 つ増え、新しいものが前面で動き出し、パネルが見えるまで待つ
pub(crate) fn wait_added(tm: &Term, before: &[u64]) -> Result<TermInfo, String> {
    let n = before.len();
    let b = before.to_vec();
    tm.wait_t("a new terminal is the front tab", WAIT_MS, move |t| {
        t.panel_visible
            && t.tabs.len() == n + 1
            && !b.contains(&t.active_number)
            && t.state == "running"
    })?;
    tm.wait_prompt(&tm.home, WAIT_MS)
}

/// ターミナルをちょうど `n` 個にする（いったん全部閉じて、パネルを開き、メニューで足す）。前面は最後に足したもの
pub(crate) fn open_terminals(tm: &Term, n: usize) -> Result<TermInfo, String> {
    tm.close_all()?;
    let mut t = tm.ensure_open()?;
    while t.tabs.len() < n {
        t = add_terminal(tm)?;
    }
    ensure(t.tabs.len() == n, || {
        format!("expected {n} terminals: {}", tabs_brief(&t))
    })?;
    Ok(t)
}

/// 番号のタブを `button` でクリックする（`t` は直前の probe）。見出しのタブ領域に見えている位置だけを押す
pub(crate) fn click_tab(
    tm: &Term,
    t: &TermInfo,
    number: u64,
    part: Part,
    button: Button,
) -> Result<(), String> {
    let tab = t
        .tabs
        .iter()
        .find(|x| x.number == number)
        .ok_or_else(|| format!("tab {number} not found ({})", tabs_brief(t)))?;
    let (x, y) = click_point(tab.rect, part);
    ensure(x >= t.body[0] && x < t.add_rect[0], || {
        format!(
            "tab {number} is not visible in the header (x {x:.1}, tab area {:.1}..{:.1})",
            t.body[0], t.add_rect[0]
        )
    })?;
    let (ox, oy, _, _, sc) = tm.ed.info()?;
    let (sx, sy) = input::dip_to_screen((ox, oy), sc, x, y);
    tm.ed.fg()?;
    input::click(sx, sy, button);
    Ok(())
}

/// 追加ボタン（＋）を実際にクリックする
pub(crate) fn click_add(tm: &Term, t: &TermInfo) -> Result<(), String> {
    let [x, y, w, hh] = t.add_rect;
    ensure(w > 0.0 && hh > 0.0, || {
        "the add button has no rectangle".into()
    })?;
    let (ox, oy, _, _, sc) = tm.ed.info()?;
    let (sx, sy) = input::dip_to_screen((ox, oy), sc, x + w / 2.0, y + hh / 2.0);
    tm.ed.fg()?;
    input::click(sx, sy, Button::Left);
    Ok(())
}

/// タブを前面にする（クリック）。`number` が前面になるまで待つ
pub(crate) fn activate(tm: &Term, number: u64) -> Result<TermInfo, String> {
    let t = tm.t()?;
    if t.active_number != number {
        click_tab(tm, &t, number, Part::Body, Button::Left)?;
    }
    tm.wait_t(&format!("tab {number} is in front"), WAIT_MS, move |t| {
        t.active_number == number
    })
}

/// エディタにフォーカスを移す（本文の 1 行目をクリック）
fn focus_editor(tm: &Term) -> Result<(), String> {
    tm.ed.click_text(0, 4.0, Button::Left)?;
    tm.ed
        .wait("the editor has the focus", WAIT_MS, |f| {
            f.terminal.as_ref().is_none_or(|t| !t.focused)
        })
        .map(|_| ())
}

/// ターミナルにフォーカスを移す（本体をクリック）
fn focus_terminal(tm: &Term) -> Result<TermInfo, String> {
    tm.click_body(0, 0)?;
    tm.wait_t("the terminal has the focus", WAIT_MS, |t| t.focused)
}

fn dialog_seen(f: &Full) -> bool {
    f.dialog.is_some()
}

/// 選択をコピーして、クリップボードの文字列を返す（`-` のままなら選択が無かった）
fn copy_selection() -> Option<String> {
    clip::clip_set_text("-");
    input::chord(Mods::CTRL_SHIFT, VK_C);
    let end = Instant::now() + Duration::from_millis(1500);
    loop {
        let s = clip::clip_get_text();
        if s.as_deref() != Some("-") || Instant::now() >= end {
            return s;
        }
        sleep(Duration::from_millis(50));
    }
}

pub(crate) fn alt_f4(tm: &Term) -> Result<(), String> {
    tm.ed.fg()?;
    input::chord(Mods::ALT, VK_F4);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// 実行の入れ物

#[derive(Default)]
struct Carry {
    /// E323 が残す：1 を離れた時刻・そのときの行数・1 のシェルの PID
    leave: Option<(Instant, u64, u32)>,
}

/// 1 つの IDE（使い捨てのデータ領域）と、その中で起動した子の記録
struct G<'a> {
    // 宣言の順に落とす：IDE → 記録した子 → データ領域
    tm: Term<'a>,
    sweep: Sweep,
    _area: DataArea,
    carry: Carry,
}

struct Cx<'a> {
    exe: &'a Path,
    shots: Option<&'a Path>,
    /// `termchild` を呼ぶ実行ファイル
    tc: &'a Path,
    home: &'a str,
}

type StepFn = for<'x, 'y> fn(&'x mut G<'y>) -> R;

impl<'a> G<'a> {
    /// `fixtures`：準備ファイル（tab_a.txt など）が要る手順は、ふつうの起動（`Ed::launch_env`）にする
    fn start(cx: &Cx<'a>, fixtures: bool) -> Result<G<'a>, String> {
        let area = DataArea::new()?;
        let extra = [(THEME_ENV, "light"), ("PROMPT", "$P$G")];
        let mut ed = if fixtures {
            let env = [area.env(), extra[0], extra[1]];
            Ed::launch_env(cx.exe, cx.shots, &env)?
        } else {
            e2e_recovery::launch(cx.exe, cx.shots, &area, &extra)?
        };
        ed.theme = &LIGHT;
        Ok(G {
            tm: Term {
                ed,
                tc: cx.tc.to_path_buf(),
                home: cx.home.to_owned(),
            },
            sweep: Sweep::default(),
            _area: area,
            carry: Carry::default(),
        })
    }

    /// 正常に終える（確認には答える）。ここへ来ない場合は `Drop` が IDE を終わらせ、`Sweep` が記録した子を片付ける
    fn end(self) {
        let G { tm, sweep, .. } = self;
        tm.ed.finish();
        drop(sweep);
    }
}

/// 並びのシェルとその子を、失敗しても残さない対象として記録する
pub(crate) fn remember(sweep: &mut Sweep, t: &TermInfo) {
    for x in &t.tabs {
        if x.shell_pid != 0 {
            remember_all(sweep, &tree_of(x.shell_pid));
        }
    }
}

pub(crate) fn remember_all(sweep: &mut Sweep, tree: &[(u32, String)]) {
    for p in tree {
        if !sweep.0.contains(p) {
            sweep.0.push(p.clone());
        }
    }
}

fn group<'a>(cx: &Cx<'a>, fixtures: bool, steps: &[(&'static str, StepFn)], out: &mut Vec<Step>) {
    match G::start(cx, fixtures) {
        Ok(mut g) => {
            for &(id, f) in steps {
                g.tm.ed.recover();
                let st = mk(id, f(&mut g));
                eprintln!(
                    "[termtabs] {} {} {}",
                    st.id,
                    if st.pass { "PASS" } else { "FAIL" },
                    st.detail
                );
                out.push(st);
            }
            g.end();
        }
        Err(e) => {
            for &(id, _) in steps {
                let st = mk(id, Err(format!("not run: {e}")));
                eprintln!("[termtabs] {} FAIL {}", st.id, st.detail);
                out.push(st);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// US1：追加と切り替え

/// E323：1 で ping、メニューで新しいターミナル、`echo second` → シェル 2 つ、前面 2 に `second`、ping は継続
fn e323(g: &mut G) -> R {
    let tm = &g.tm;
    tm.close_all()?;
    let t1 = tm.ensure_open()?;
    let pid1 = t1.shell_pid;
    let base = lines_of(&t1);
    tm.run("ping -n 60 127.0.0.1")?;
    let tree1 = wait_tree_has(pid1, "PING.EXE", WAIT_MS)?;
    // ヘッダと最初の応答が出てから離れる（出力が流れている状態で別のタブへ移る）
    let pre = tm.wait_t("the first ping replies", WAIT_MS, move |t| {
        lines_of(t) >= base + 2
    })?;
    let lines0 = lines_of(&pre);
    remember_all(&mut g.sweep, &tree1);
    let leave = Instant::now();
    let t2 = add_terminal(tm)?;
    let t = tm.run_expect("echo second", "second", WAIT_MS)?;
    remember(&mut g.sweep, &t);
    g.carry.leave = Some((leave, lines0, pid1));
    let pings = count_named(&tree_of(pid1), "PING.EXE");
    let cmds = count_named(&tm.descendants(), "cmd.exe");
    let pid2 = t.shell_pid;
    let d = format!(
        "{}, shells {cmds} (pids {pid1}, {pid2}), front tab {} has `second`, ping under shell 1: {pings}, ping lines before leaving {lines0}",
        tabs_brief(&t),
        t2.active_number
    );
    ensure(
        t.tabs.len() == 2
            && t.active_number == 2
            && t.tabs.iter().all(|x| x.state == "running")
            && pid1 != 0
            && pid2 != 0
            && pid1 != pid2
            && cmds == 2
            && pings == 1,
        || d.clone(),
    )?;
    Ok(d)
}

/// E324：タブ 1 をクリック → 前面 1、離れていた間の ping の行がある
fn e324(g: &mut G) -> R {
    let tm = &g.tm;
    let (leave, lines0, pid1) = g
        .carry
        .leave
        .ok_or("E323 did not leave the state (precondition)")?;
    // 後ろに置く時間（ping は 1 秒に 1 行なので、4 秒あれば 3 行以上増える）
    while leave.elapsed() < Duration::from_millis(AWAY_MS) {
        sleep(Duration::from_millis(100));
    }
    let t = tm.t()?;
    click_tab(tm, &t, 1, Part::Body, Button::Left)?;
    let away = leave.elapsed().as_millis();
    let t1 = tm.wait_t(
        "tab 1 is in front with the lines printed while it was behind",
        WAIT_MS,
        move |t| t.active_number == 1 && lines_of(t) >= lines0 + 2,
    )?;
    let pings = count_named(&tree_of(pid1), "PING.EXE");
    let d = format!(
        "away {away} ms, front {}, lines {lines0} -> {} (+{}), same shell {}, focused {}, ping still running {pings}",
        t1.active_number,
        lines_of(&t1),
        lines_of(&t1) - lines0,
        t1.shell_pid == pid1,
        t1.focused
    );
    ensure(
        t1.active_number == 1
            && t1.shell_pid == pid1
            && t1.state == "running"
            && t1.focused
            && pings == 1,
        || d.clone(),
    )?;
    Ok(d)
}

/// E325：1 をさかのぼって選択 → 2 → 1 → 表示位置と選択が同じ
fn e325(g: &mut G) -> R {
    let tm = &g.tm;
    let _restore = ClipRestore::save();
    tm.close_all()?;
    tm.ensure_open()?;
    let t = tm.run_expect(&tm.tc_cmd("seq 300"), "300", 20_000)?;
    // ホイールで少し上へ（1 ノッチ＝数行）
    let (x, y) = tm.cell_screen(&t, 2, 10)?;
    tm.ed.fg()?;
    input::wheel(x, y, 5);
    let t = tm.wait_t("scrolled back", WAIT_MS, |t| t.view_offset >= 3)?;
    // 見えている行のうち、数字だけの行（3 桁）を選ぶ
    let (row, n) = (3..t.row_hash.len())
        .find_map(|r| {
            number_of_row(t.row_hash[r], 300)
                .filter(|n| *n >= 100)
                .map(|n| (r, n))
        })
        .ok_or("no numbered row is visible after scrolling back")?;
    let digits = n.to_string().len();
    let (x0, y0) = tm.cell_screen(&t, row, 0)?;
    let (x1, y1) = tm.cell_screen(&t, row, digits - 1)?;
    tm.ed.fg()?;
    input::drag(x0, y0, x1, y1, 8);
    let first = copy_selection();
    ensure(first.as_deref() == Some(n.to_string().as_str()), || {
        format!(
            "the selection could not be copied before switching (copied {} chars)",
            first.as_deref().map_or(0, |s| s.chars().count())
        )
    })?;
    let (off0, top0) = (t.view_offset, t.top_line_hash);
    // 2 へ移り、1 に戻る
    let t2 = add_terminal(tm)?;
    let t1 = {
        let cur = tm.t()?;
        click_tab(tm, &cur, 1, Part::Body, Button::Left)?;
        tm.wait_t("tab 1 is back in front", WAIT_MS, |t| t.active_number == 1)?
    };
    let second = copy_selection();
    let d = format!(
        "view offset {off0} -> {}, top row hash same {}, selection ({digits} chars) copied again same {}, via tab {} -> 1",
        t1.view_offset,
        t1.top_line_hash == top0,
        second == first,
        t2.active_number
    );
    ensure(
        t1.view_offset == off0 && t1.top_line_hash == top0 && second == first,
        || d.clone(),
    )?;
    Ok(d)
}

/// E326：パネルを隠して新しいターミナル → 表示され、数が 1 増える
fn e326(g: &mut G) -> R {
    let tm = &g.tm;
    let t0 = tm.t()?;
    let n0 = t0.tabs.len();
    ensure(n0 >= 1, || {
        "no terminal to start from (precondition)".into()
    })?;
    tm.toggle()?;
    let hid = tm.wait_t("the panel is hidden", WAIT_MS, |t| !t.panel_visible)?;
    let t = add_terminal(tm)?;
    let d = format!(
        "hidden with {} tabs, then shown with {} tabs (front {}), focused {}, body {:.0}x{:.0} dip",
        hid.tabs.len(),
        t.tabs.len(),
        t.active_number,
        t.focused,
        t.body[2],
        t.body[3]
    );
    ensure(
        hid.tabs.len() == n0
            && hid.tabs.iter().all(|x| x.state == "running")
            && t.panel_visible
            && t.tabs.len() == n0 + 1
            && t.focused
            && t.body[2] > 0.0
            && t.body[3] > 0.0,
        || d.clone(),
    )?;
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// US2：閉じる

/// E327：3 つで真ん中を閉じる（メニュー）→ そのシェルだけ終わり、3 が前面、残りに入力できる
fn e327(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 3)?;
    remember(&mut g.sweep, &t);
    let nums = numbers(&t);
    let (n1, n2, n3) = (nums[0], nums[1], nums[2]);
    // 前面（真ん中）を閉じたあとの前面は右隣
    let want = after_close(&nums, n2).ok_or("no neighbour")?;
    let (p1, p2, p3) = (pid_of(&t, n1)?, pid_of(&t, n2)?, pid_of(&t, n3)?);
    let (tree1, tree2, tree3) = (tree_of(p1), tree_of(p2), tree_of(p3));
    activate(tm, n2)?;
    let t0 = Instant::now();
    tm.menu(VK_C)?;
    let t = tm.wait_t("tab 2 is gone and tab 3 is in front", WAIT_MS, move |t| {
        numbers(t) == [n1, n3] && t.active_number == want
    })?;
    let asked = tm.ed.full()?.dialog;
    let left = wait_gone(&tree2, t0);
    let alive1 = still_alive(&tree1).len() == tree1.len();
    let alive3 = still_alive(&tree3).len() == tree3.len();
    // 残りに入力できる（前面の 3、1 に戻って 1）
    tm.run_expect("echo three", "three", WAIT_MS)?;
    activate(tm, n1)?;
    tm.run_expect("echo one", "one", WAIT_MS)?;
    let d = format!(
        "{} after closing the middle, dialog {asked:?}, closed shell tree left after 4 s {left:?}, others alive {alive1}/{alive3}, input reached 3 and 1",
        tabs_brief(&t)
    );
    ensure(
        asked.is_none() && left.is_empty() && alive1 && alive3,
        || d.clone(),
    )?;
    Ok(d)
}

/// E328：後ろの × 、別のタブを中クリック → 対象だけ終わり、前面とフォーカスは不変
fn e328(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 4)?;
    remember(&mut g.sweep, &t);
    let nums = numbers(&t);
    let (na, nb) = (nums[0], nums[1]);
    let front = t.active_number;
    let trees: Vec<_> = nums
        .iter()
        .map(|&n| pid_of(&t, n).map(tree_of))
        .collect::<Result<_, _>>()?;
    ensure(t.focused, || "a new terminal should hold the focus".into())?;
    // 後ろ（先頭）の × ：ターミナルにフォーカスがある状態で押して、変わらない
    let t0 = Instant::now();
    click_tab(tm, &t, na, Part::Close, Button::Left)?;
    let a = tm.wait_t("the first tab is gone", WAIT_MS, move |t| {
        t.tabs.len() == 3 && !numbers(t).contains(&na)
    })?;
    let left_a = wait_gone(&trees[0], t0);
    // 別の後ろのタブを中クリック：エディタにフォーカスを移してから押して、フォーカスも変わらない
    focus_editor(tm)?;
    let t = tm.t()?;
    let t1 = Instant::now();
    click_tab(tm, &t, nb, Part::Body, Button::Middle)?;
    let b = tm.wait_t("the second tab is gone", WAIT_MS, move |t| {
        t.tabs.len() == 2 && !numbers(t).contains(&nb)
    })?;
    let left_b = wait_gone(&trees[1], t1);
    let others = still_alive(&trees[2]).len() == trees[2].len()
        && still_alive(&trees[3]).len() == trees[3].len();
    let d = format!(
        "x on tab {}: {} (front {} -> {}, focused {}, left {left_a:?}); middle click on tab {}: {} (front {}, focused {}, left {left_b:?}); others alive {others}",
        na,
        tabs_brief(&a),
        front,
        a.active_number,
        a.focused,
        nb,
        tabs_brief(&b),
        b.active_number,
        b.focused
    );
    ensure(
        a.active_number == front
            && a.focused
            && left_a.is_empty()
            && b.active_number == front
            && !b.focused
            && left_b.is_empty()
            && others,
        || d.clone(),
    )?;
    Ok(d)
}

/// E329：実行中を閉じる：キャンセル → 不変、閉じる → 4 秒以内に対象のシェルと子が 0、ほかは残る
fn e329(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 3)?;
    remember(&mut g.sweep, &t);
    let nums = numbers(&t);
    let (n1, n2, n3) = (nums[0], nums[1], nums[2]);
    // 前面（真ん中）を閉じたあとの前面は右隣
    let want = after_close(&nums, n2).ok_or("no neighbour")?;
    let (p1, p2, p3) = (pid_of(&t, n1)?, pid_of(&t, n2)?, pid_of(&t, n3)?);
    // 閉じる前の木を控える（閉じたあとの生死は、この控えと照らして見る）
    let (tree1, tree3) = (tree_of(p1), tree_of(p3));
    activate(tm, n2)?;
    tm.run("ping -n 60 127.0.0.1")?;
    let tree2 = wait_tree_has(p2, "PING.EXE", WAIT_MS)?;
    remember_all(&mut g.sweep, &tree2);
    // キャンセル：何も変わらない
    tm.menu(VK_C)?;
    tm.ed.wait("C-009", WAIT_MS, |f| f.dialog_is("C-009"))?;
    sleep(Duration::from_millis(150));
    Answer::Esc.send(&tm.ed.ide);
    tm.ed
        .wait("C-009 closed by Esc", WAIT_MS, |f| f.dialog.is_none())?;
    let kept = tm.t()?;
    let ping_kept = count_named(&tree_of(p2), "PING.EXE") == 1;
    // 閉じる
    tm.menu(VK_C)?;
    tm.ed
        .wait("C-009 again", WAIT_MS, |f| f.dialog_is("C-009"))?;
    sleep(Duration::from_millis(150));
    Answer::Alt(VK_C).send(&tm.ed.ide);
    let t0 = Instant::now();
    tm.ed
        .wait("C-009 closed after Close", WAIT_MS, |f| f.dialog.is_none())?;
    let after = tm.wait_t("tab 2 is gone", WAIT_MS, move |t| {
        numbers(t) == [n1, n3] && t.active_number == want
    })?;
    let p0 = Instant::now();
    let _ = tm.ed.full()?;
    let probe_ms = p0.elapsed().as_secs_f64() * 1000.0;
    let left = wait_gone(&tree2, t0);
    let others = still_alive(&tree1).len() == tree1.len()
        && still_alive(&tree3).len() == tree3.len()
        && count_named(&tree1, "cmd.exe") == 1
        && count_named(&tree3, "cmd.exe") == 1;
    let d = format!(
        "cancel: {} (ping kept {ping_kept}); close: {}, tree left after 4 s {left:?} ({:.0} ms), others alive {others}, probe right after {probe_ms:.1} ms",
        tabs_brief(&kept),
        tabs_brief(&after),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    ensure(
        numbers(&kept) == [n1, n2, n3]
            && kept.active_number == n2
            && ping_kept
            && left.is_empty()
            && others,
        || d.clone(),
    )?;
    Ok(d)
}

/// E330：`exit` → 「終了済み」、出力が残る、ほかに影響なし
fn e330(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 2)?;
    remember(&mut g.sweep, &t);
    let nums = numbers(&t);
    let (n1, n2) = (nums[0], nums[1]);
    let (p1, p2) = (pid_of(&t, n1)?, pid_of(&t, n2)?);
    let tree2 = tree_of(p2);
    tm.run("exit")?;
    let x = tm.wait_t("the front tab is exited", WAIT_MS, move |t| {
        t.state == "exited" && t.tabs.iter().any(|x| x.number == n2 && x.state == "exited")
    })?;
    let notice = h(&format!(
        "[プロセスは終了しました（終了コード {}）]",
        x.exit_code.unwrap_or(0)
    ));
    let kept = x
        .row_hash
        .contains(&h(&format!("{}exit", prompt(&tm.home))));
    let notice_ok = x.row_hash.contains(&notice);
    let other = x
        .tabs
        .iter()
        .any(|t| t.number == n1 && t.state == "running" && t.shell_pid == p1);
    let left = wait_gone(&tree2, Instant::now());
    // 1 に移って普通に使える。2 に戻ると、出力は残っていて終了済みのまま
    activate(tm, n1)?;
    tm.wait_prompt(&tm.home, WAIT_MS)?;
    tm.run_expect("echo unaffected", "unaffected", WAIT_MS)?;
    let back = activate(tm, n2)?;
    let kept_back = back
        .row_hash
        .contains(&h(&format!("{}exit", prompt(&tm.home))))
        && back.state == "exited";
    let d = format!(
        "{}, header exited {}, typed `exit` row kept {kept}, I-301 row {notice_ok}, other tab running {other}, exited shell gone {}, tab 1 still usable, after returning to 2: output kept and exited {kept_back}",
        tabs_brief(&x),
        x.header_exited,
        left.is_empty()
    );
    ensure(
        x.header_exited
            && x.tabs.len() == 2
            && kept
            && notice_ok
            && other
            && left.is_empty()
            && kept_back,
        || d.clone(),
    )?;
    Ok(d)
}

/// E331：最後の 1 つを閉じる → パネル非表示、フォーカスはエディタ
fn e331(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 1)?;
    remember(&mut g.sweep, &t);
    let tree = tree_of(pid_of(&t, t.active_number)?);
    let before = tm.ed.full()?.p.len;
    let t0 = Instant::now();
    tm.menu(VK_C)?;
    let f = tm
        .ed
        .wait("the panel is hidden and the list is empty", WAIT_MS, |f| {
            f.terminal
                .as_ref()
                .is_none_or(|t| !t.panel_visible && t.tabs.is_empty())
        })?;
    let left = wait_gone(&tree, t0);
    let state = f.terminal.as_ref().map_or("null", |t| t.state.as_str());
    // フォーカスはエディタ：クリックせずに打った文字が、エディタの本文に入る
    tm.ed.fg()?;
    input::type_text("x");
    let typed = tm
        .ed
        .wait("the typed character reaches the editor", WAIT_MS, |f| {
            f.p.len == before + 1
        });
    input::tap(VK_BACK);
    let restored = tm.ed.wait("the typed character is removed", WAIT_MS, |f| {
        f.p.len == before
    });
    let d = format!(
        "panel hidden, probe state {state}, shell left after 4 s {left:?}, editor len {before} -> {} -> {}",
        typed.as_ref().map_or(before, |f| f.p.len),
        restored.as_ref().map_or(0, |f| f.p.len)
    );
    ensure(
        state != "running" && left.is_empty() && typed.is_ok() && restored.is_ok(),
        || d.clone(),
    )?;
    Ok(d)
}

/// E338：2 つ目の起動を失敗させる → E-301、元のものが前面で入力できる
fn e338(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 1)?;
    remember(&mut g.sweep, &t);
    let (n1, p1) = (t.active_number, t.shell_pid);
    // 次の起動を失敗させる（既存の測定用の入口。E262 と同じ）
    // SAFETY: 値だけのメッセージ
    unsafe { PostMessageW(Some(tm.ed.ide.hwnd), WM_PERF_TERM, WPARAM(1), LPARAM(0)) }
        .map_err(|e| format!("PostMessage(WM_APP+0x55): {e}"))?;
    tm.menu(VK_N)?;
    tm.ed.wait("E-301", WAIT_MS, |f| f.dialog_is("E-301"))?;
    // 加えたタブは除かれ、元のものが前面のまま、パネルは見えている
    tm.wait_t("the failed tab is removed", WAIT_MS, move |t| {
        t.tabs.len() == 1 && t.active_number == n1
    })?;
    sleep(Duration::from_millis(150));
    Answer::Enter.send(&tm.ed.ide);
    tm.ed
        .wait("E-301 closed", WAIT_MS, |f| f.dialog.is_none())?;
    let t = tm.wait_t("the first terminal is still running", WAIT_MS, move |t| {
        t.state == "running" && t.shell_pid == p1
    })?;
    tm.wait_prompt(&tm.home, WAIT_MS)?;
    tm.run_expect("echo still here", "still here", WAIT_MS)?;
    let cmds = count_named(&tm.descendants(), "cmd.exe");
    let d = format!(
        "E-301 shown, {} (panel visible {}), first shell {p1} still running and takes input, cmd.exe {cmds}",
        tabs_brief(&t),
        t.panel_visible
    );
    ensure(t.panel_visible && t.shell_pid == p1 && cmds == 1, || {
        d.clone()
    })?;
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// US3：キー

fn editor_name(f: &Full) -> String {
    f.active_tab()
        .map_or_else(|| "(none)".to_string(), |t| t.name.clone())
}

/// E332：Ctrl+PageDown・PageUp（ターミナル／エディタ）、Ctrl+Tab（ターミナル）→ ターミナル／エディタのタブだけが動く
fn e332(g: &mut G) -> R {
    let tm = &g.tm;
    tm.close_all()?;
    // 起動時の無題のタブを閉じて、エディタのタブを 3 つだけにする（Ctrl+Tab の行き先を決まった順にする）
    tm.ed.close_all()?;
    for n in ["tab_a.txt", "tab_b.txt", "tab_c.txt"] {
        tm.ed.open(n)?;
    }
    let t = open_terminals(tm, 3)?;
    remember(&mut g.sweep, &t);
    let nums = numbers(&t);
    let key = |tm: &Term, vk: VIRTUAL_KEY| -> Result<(), String> {
        tm.ed.fg()?;
        input::chord(Mods::CTRL, vk);
        Ok(())
    };
    let mut log = Vec::new();
    // ターミナルにフォーカス：Ctrl+PageDown／PageUp は前後のターミナル（端で回る）。エディタのタブは変わらない
    let mut front = t.active_number;
    for (vk, fwd, what) in [
        (VK_NEXT, true, "Ctrl+PageDown"),
        (VK_PRIOR, false, "Ctrl+PageUp"),
        (VK_PRIOR, false, "Ctrl+PageUp"),
    ] {
        let want = ring_next(&nums, front, fwd).ok_or("no ring")?;
        key(tm, vk)?;
        let f = tm
            .ed
            .wait(&format!("{what} moves the terminal"), WAIT_MS, |f| {
                f.terminal.as_ref().is_some_and(|t| t.active_number == want)
            })?;
        ensure(f.is_active("tab_c.txt"), || {
            format!(
                "{what} in the terminal moved the editor tab to {}",
                editor_name(&f)
            )
        })?;
        log.push(format!("{what}: terminal {front} -> {want}"));
        front = want;
    }
    // Ctrl+Tab（ターミナル）：エディタのタブだけが動く
    key(tm, VK_TAB)?;
    let f = tm.ed.wait("Ctrl+Tab moves the editor tab", WAIT_MS, |f| {
        f.is_active("tab_a.txt")
    })?;
    ensure(
        f.terminal
            .as_ref()
            .is_some_and(|t| t.active_number == front),
        || "Ctrl+Tab in the terminal changed the front terminal".into(),
    )?;
    log.push(format!(
        "Ctrl+Tab (terminal focus): editor tab_c -> tab_a, terminal stays {front}"
    ));
    // エディタにフォーカス：Ctrl+PageDown／PageUp はエディタのタブ。ターミナルは動かない
    focus_editor(tm)?;
    key(tm, VK_NEXT)?;
    let f = tm
        .ed
        .wait("Ctrl+PageDown moves the editor tab", WAIT_MS, |f| {
            f.is_active("tab_b.txt")
        })?;
    ensure(
        f.terminal
            .as_ref()
            .is_some_and(|t| t.active_number == front),
        || "Ctrl+PageDown in the editor changed the front terminal".into(),
    )?;
    key(tm, VK_PRIOR)?;
    let f = tm
        .ed
        .wait("Ctrl+PageUp moves the editor tab", WAIT_MS, |f| {
            f.is_active("tab_a.txt")
        })?;
    ensure(
        f.terminal
            .as_ref()
            .is_some_and(|t| t.active_number == front),
        || "Ctrl+PageUp in the editor changed the front terminal".into(),
    )?;
    log.push(format!(
        "editor focus: Ctrl+PageDown tab_a -> tab_b, Ctrl+PageUp tab_b -> tab_a, terminal stays {front}"
    ));
    Ok(log.join("; "))
}

/// 新しいターミナルのキーを送る。JIS 配列は物理キー、それ以外はメニュー。使った経路の説明を返す
fn new_terminal_key(tm: &Term) -> Result<&'static str, String> {
    tm.ed.fg()?;
    if input::oem3_is_jis_at() {
        input::chord(Mods::CTRL_SHIFT, VK_OEM_3);
        Ok("Ctrl+Shift+@ (JIS layout, physical key)")
    } else {
        tm.menu(VK_N)?;
        Ok(
            "menu Terminal>New terminal (N) (101 layout: VK_OEM_3 is the IME toggle and cannot be sent; Ctrl+Shift+@ itself: table test + JIS acceptance)",
        )
    }
}

/// E333：新しいターミナルのキー。JIS 配列は実際のキー、101 配列はメニュー → 1 つ加わる。結果に経路を書く
fn e333(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 1)?;
    remember(&mut g.sweep, &t);
    let mut parts = Vec::new();
    let mut route = "";
    // エディタにフォーカスがあるとき・ターミナルにフォーカスがあるとき
    for from_editor in [true, false] {
        if from_editor {
            focus_editor(tm)?;
        } else {
            focus_terminal(tm)?;
        }
        let before = numbers(&tm.t()?);
        route = new_terminal_key(tm)?;
        let t = wait_added(tm, &before)?;
        ensure(
            t.panel_visible && t.focused && t.tabs.len() == before.len() + 1,
            || {
                format!(
                    "after the new-terminal key from the {}: {}, panel {}, focused {}",
                    if from_editor { "editor" } else { "terminal" },
                    tabs_brief(&t),
                    t.panel_visible,
                    t.focused
                )
            },
        )?;
        parts.push(format!(
            "from the {}: {} -> {} tabs (front {})",
            if from_editor { "editor" } else { "terminal" },
            before.len(),
            t.tabs.len(),
            t.active_number
        ));
    }
    let t = tm.t()?;
    remember(&mut g.sweep, &t);
    Ok(format!("via {route}; {}", parts.join("; ")))
}

/// E334：Ctrl+J（エディタ・ターミナル）→ 開閉し、シェルの行は不変
fn e334(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 2)?;
    remember(&mut g.sweep, &t);
    tm.wait_prompt(&tm.home, WAIT_MS)?;
    let mut parts = Vec::new();
    for from_editor in [true, false] {
        if from_editor {
            focus_editor(tm)?;
        } else {
            focus_terminal(tm)?;
        }
        let before = tm.t()?;
        tm.ed.fg()?;
        input::chord(Mods::CTRL, VK_J);
        let hid = tm.wait_t("Ctrl+J hides the panel", WAIT_MS, |t| !t.panel_visible)?;
        tm.ed.fg()?;
        input::chord(Mods::CTRL, VK_J);
        let shown = tm.wait_t("Ctrl+J shows the panel", WAIT_MS, |t| t.panel_visible)?;
        let same = shown.row_hash == before.row_hash
            && shown.cursor == before.cursor
            && shown.tabs.len() == before.tabs.len()
            && shown.shell_pid == before.shell_pid
            && shown.state == "running";
        let who = if from_editor { "editor" } else { "terminal" };
        ensure(hid.tabs.len() == before.tabs.len() && same, || {
            format!(
                "Ctrl+J from the {who}: shell line changed or tabs differ (rows same {}, cursor {:?} -> {:?}, {})",
                shown.row_hash == before.row_hash,
                before.cursor,
                shown.cursor,
                tabs_brief(&shown)
            )
        })?;
        parts.push(format!(
            "from the {who}: hid then showed, rows and cursor unchanged, {}",
            tabs_brief(&shown)
        ));
    }
    Ok(parts.join("; "))
}

// ---------------------------------------------------------------------------------------------
// US4：終了

/// すべてのタブで `cmd` を実行する（前面の最後のタブから順に）。実行の後に `after` を待つ
pub(crate) fn run_in_each(
    tm: &Term,
    t: &TermInfo,
    cmd: &str,
    after: impl Fn(&Term, &TermInfo) -> Result<(), String>,
) -> Result<(), String> {
    for number in numbers(t).into_iter().rev() {
        let cur = activate(tm, number)?;
        tm.wait_prompt(&tm.home, WAIT_MS)?;
        tm.run(cmd)?;
        after(tm, &cur)?;
    }
    Ok(())
}

/// E335：2 つで実行中に終了 → キャンセル → 確認 1 回、全部残る
fn e335(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 2)?;
    run_in_each(tm, &t, "ping -n 60 127.0.0.1", |_, cur| {
        wait_tree_has(cur.shell_pid, "PING.EXE", WAIT_MS).map(|_| ())
    })?;
    let t = tm.t()?;
    remember(&mut g.sweep, &t);
    let trees: Vec<_> = t.tabs.iter().map(|x| tree_of(x.shell_pid)).collect();
    ensure(
        trees.iter().all(|x| count_named(x, "PING.EXE") == 1),
        || "each shell should run its own ping".into(),
    )?;
    alt_f4(tm)?;
    let f = tm
        .ed
        .wait("C-002 on exit (running commands)", WAIT_MS, |f| {
            f.dialog_is("C-002") && f.exiting == 3
        })?;
    let owned =
        dialog::wait_task_dialog_of(&tm.ed.ide, tm.ed.ide.hwnd, Duration::from_secs(3)).is_some();
    sleep(Duration::from_millis(150));
    Answer::Esc.send(&tm.ed.ide);
    tm.ed.wait("the exit flow stopped", WAIT_MS, |f| {
        f.dialog.is_none() && f.exiting == 0
    })?;
    // 確認は 1 回だけ：続けて別の確認（C-009 を含む）が出ない
    let quiet = tm
        .ed
        .never("a second dialog", QUIET_MS, dialog_seen)
        .is_ok();
    let alive = !tm.ed.ide.wait_exit(0);
    let after = tm.t()?;
    let pings_kept = trees.iter().all(|x| still_alive(x).len() == x.len());
    let d = format!(
        "C-002 (exiting {}) once with a TaskDialog owned by the main window {owned}, Esc: IDE alive {alive}, no second dialog {quiet}, {}, shells and pings alive {pings_kept}",
        f.exiting,
        tabs_brief(&after)
    );
    ensure(
        owned
            && quiet
            && alive
            && pings_kept
            && after.tabs.len() == 2
            && after.tabs.iter().all(|x| x.state == "running"),
        || d.clone(),
    )?;
    Ok(d)
}

/// 3 つのターミナルを用意し、それぞれで `cmd` を実行する（`ready` は実行後に前面で待つ条件）
fn three_running(
    g: &mut G,
    cmd: &str,
    ready: impl Fn(&Term, &TermInfo) -> Result<(), String>,
) -> Result<Vec<(u32, String)>, String> {
    let t = open_terminals(&g.tm, 3)?;
    run_in_each(&g.tm, &t, cmd, ready)?;
    let t = g.tm.t()?;
    remember(&mut g.sweep, &t);
    let rec = g.tm.descendants();
    remember_all(&mut g.sweep, &rec);
    Ok(rec)
}

/// E336：3 つで `termchild ignore-close` → 終了する → 4 秒後に IDE・シェル・子が 0
fn e336(g: &mut G) -> R {
    let cmd = g.tm.tc_cmd("ignore-close");
    let rec = three_running(g, &cmd, |tm, _| {
        tm.wait_t("READY", WAIT_MS, |t| t.row_hash.contains(&h("READY")))
            .map(|_| ())
    })?;
    let tm = &g.tm;
    let (shells, kids) = (count_named(&rec, "cmd.exe"), count_named(&rec, "tc.exe"));
    ensure(shells == 3 && kids == 3, || {
        format!(
            "expected 3 shells and 3 test programs, found {shells} and {kids} ({} processes)",
            rec.len()
        )
    })?;
    alt_f4(tm)?;
    tm.ed
        .wait("C-002 on exit", WAIT_MS, |f| f.dialog_is("C-002"))?;
    sleep(Duration::from_millis(150));
    // 確定した時点から数える
    let t0 = Instant::now();
    Answer::Alt(VK_E).send(&tm.ed.ide);
    let exited = tm.ed.ide.wait_exit(ORPHAN_MS as u32);
    let exit_ms = t0.elapsed().as_millis();
    let left = wait_gone(&rec, t0);
    let d = format!(
        "3 shells and 3 unresponsive children recorded ({} processes); IDE exited {exited} after {exit_ms} ms, left after 4 s {left:?}",
        rec.len()
    );
    ensure(exited && left.is_empty(), || d.clone())?;
    Ok(d)
}

/// E337：3 つで実行中に IDE を強制終了 → 4 秒後に 0
fn e337(g: &mut G) -> R {
    let rec = three_running(g, "ping -n 60 127.0.0.1", |_, cur| {
        wait_tree_has(cur.shell_pid, "PING.EXE", WAIT_MS).map(|_| ())
    })?;
    let tm = &g.tm;
    let (shells, pings) = (count_named(&rec, "cmd.exe"), count_named(&rec, "PING.EXE"));
    ensure(shells == 3 && pings == 3, || {
        format!("expected 3 shells and 3 pings, found {shells} and {pings}")
    })?;
    let t0 = Instant::now();
    tm.ed.ide.terminate();
    let exited = tm.ed.ide.wait_exit(0);
    let left = wait_gone(&rec, t0);
    let d = format!(
        "3 shells and 3 pings recorded ({} processes); IDE killed (exited {exited}), left after 4 s {left:?}",
        rec.len()
    );
    ensure(exited && left.is_empty(), || d.clone())?;
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// 端

/// E339：タブがあふれるまで加える → 前面のタブと追加ボタンが見える
fn e339(g: &mut G) -> R {
    let tm = &g.tm;
    let mut t = open_terminals(tm, 1)?;
    let mut clicks = 0;
    while !overflowing_t(&t) {
        ensure(t.tabs.len() < OVERFLOW_CAP, || {
            format!("{} tabs did not overflow the header", t.tabs.len())
        })?;
        // 追加ボタンを実際にクリックして足す
        let before = numbers(&t);
        click_add(tm, &t)?;
        clicks += 1;
        t = wait_added_front(tm, &before)?;
    }
    remember(&mut g.sweep, &t);
    let n_over = t.tabs.len();
    let r1 = check_overflow(tm, &t)?;
    // あふれたあとでも追加ボタンで足せて、足したタブが前面で見える
    let before = numbers(&t);
    click_add(tm, &t)?;
    let t2 = wait_added_front(tm, &before)?;
    remember(&mut g.sweep, &t2);
    let r2 = check_overflow(tm, &t2)?;
    Ok(format!(
        "overflow after {n_over} tabs ({clicks} clicks on the add button): {r1}; one more by the add button ({} tabs): {r2}",
        t2.tabs.len()
    ))
}

fn overflowing_t(t: &TermInfo) -> bool {
    let rects: Vec<[f64; 4]> = t.tabs.iter().map(|x| x.rect).collect();
    overflowing(&rects, t.body[0], t.add_rect[0])
}

/// 1 つ増え、新しいものが前面で動いているところまで待つ（プロンプトは待たない：あふれたら本文は見えないことがある）
fn wait_added_front(tm: &Term, before: &[u64]) -> Result<TermInfo, String> {
    let n = before.len();
    let b = before.to_vec();
    tm.wait_t("a tab is added by the add button", WAIT_MS, move |t| {
        t.tabs.len() == n + 1 && !b.contains(&t.active_number) && t.state == "running"
    })
}

/// あふれている状態で、前面のタブと追加ボタンが見えていること（矩形と画面の色）
fn check_overflow(tm: &Term, t: &TermInfo) -> Result<String, String> {
    let front = t
        .tabs
        .iter()
        .find(|x| x.number == t.active_number)
        .ok_or("no front tab")?;
    let arrows = overflowing_t(t);
    let in_view = front_visible(front.rect, t.body[0], t.add_rect[0], arrows);
    let add_ok = t.add_rect[2] > 0.0
        && t.add_rect[0] >= t.body[0]
        && t.add_rect[0] + t.add_rect[2] <= t.body[0] + t.body[2] + 0.5;
    // 画面の色：前面のタブの左端の余白は背景色（tab_active_bg）、追加ボタンには記号の文字色が出る
    tm.ed.dock()?;
    let (s, sc) = tm.snap("E339")?;
    let px = |v: f64| (v * sc).round() as i32;
    let [fx, fy, _, fh] = front.rect;
    let pts = [
        (fx + 3.0, fy + 3.0),
        (fx + 3.0, fy + fh - 4.0),
        (fx + 6.0, fy + fh / 2.0),
    ];
    let votes = pts
        .iter()
        .filter(|(x, y)| capture::near(s.pixel(px(*x), px(*y)), LIGHT.tab_active_bg, FILL_TOL))
        .count();
    let [ax, ay, aw, ah] = t.add_rect;
    let ink = s.count_near(
        px(ax),
        px(ay),
        px(ax + aw),
        px(ay + ah),
        LIGHT.chrome_fg,
        INK_TOL,
    );
    let d = format!(
        "front tab {} at x {:.0}..{:.0} (tab area {:.0}..{:.0}, arrows {arrows}) fully visible {in_view}, add button {:.0}..{:.0} in the panel {add_ok}, front tab colour {votes}/3, add button ink pixels {ink}",
        front.number,
        front.rect[0],
        front.rect[0] + front.rect[2],
        t.body[0],
        t.add_rect[0],
        t.add_rect[0],
        t.add_rect[0] + t.add_rect[2]
    );
    ensure(in_view && add_ok && votes >= 2 && ink >= 3, || d.clone())?;
    Ok(d)
}

/// 設定画面でターミナルのフォントの大きさを変える（使い捨てのデータ領域の設定）
fn set_terminal_size(tm: &Term, size: &str) -> Result<(), String> {
    tm.ed.fg()?;
    input::chord(Mods::ALT, VK_F);
    if !tm.ed.wait_popup(true, 2000) {
        return Err("the File menu did not open (Alt, F)".into());
    }
    input::tap_now(VK_T);
    let dlg = dialog::wait_settings_dialog(&tm.ed.ide, Duration::from_millis(3000))
        .ok_or("the settings dialog did not appear within 3 s of Alt, F, T")?;
    ensure(dialog::set_edit(dlg, dialog::ID_TERM_SIZE, size), || {
        "the terminal size field is missing".to_string()
    })?;
    ensure(dialog::click(dlg, dialog::ID_OK), || {
        "the OK button could not be clicked".to_string()
    })?;
    ensure(
        dialog::wait_dialog_gone(dlg, Duration::from_secs(5)),
        || "the settings dialog did not close".to_string(),
    )?;
    tm.ed.wait("the settings dialog is closed", WAIT_MS, |f| {
        f.settings.as_ref().is_some_and(|s| !s.dialog_open)
    })?;
    Ok(())
}

/// E340：後ろがある状態でパネルの高さ・フォントを変えて切り替え → 桁数・行数が前面と同じ
fn e340(g: &mut G) -> R {
    let tm = &g.tm;
    let t = open_terminals(tm, 2)?;
    remember(&mut g.sweep, &t);
    let nums = numbers(&t);
    let (n1, n2) = (nums[0], nums[1]);
    let size0 = (t.cols, t.rows);
    // 高さ：見出しの上の分割線を上へドラッグして、パネルを高くする
    let (sx, sy) = {
        let (ox, oy, _, _, sc) = tm.ed.info()?;
        // 分割線は見出し（高さ 22）の上の 4 DIP
        input::dip_to_screen(
            (ox, oy),
            sc,
            t.body[0] + t.body[2] / 2.0,
            t.body[1] - 22.0 - 2.0,
        )
    };
    let (ex, ey) = {
        let (ox, oy, _, _, sc) = tm.ed.info()?;
        input::dip_to_screen(
            (ox, oy),
            sc,
            t.body[0] + t.body[2] / 2.0,
            t.body[1] - 22.0 - 2.0 - 120.0,
        )
    };
    tm.ed.fg()?;
    input::drag(sx, sy, ex, ey, 12);
    tm.ed.dock()?;
    let tall = tm.wait_t("the front terminal gets more rows", WAIT_MS, move |t| {
        t.active_number == n2 && t.rows > size0.1
    })?;
    // フォント：設定画面でターミナルの大きさを変える
    set_terminal_size(tm, "16")?;
    let cell0 = tall.cell.0;
    let big = tm.wait_t("the front cell grows", WAIT_MS, move |t| {
        t.cell.0 > cell0 + 0.5
    })?;
    let want = (big.cols, big.rows);
    // 後ろにあった 1 へ切り替える：桁数・行数が前面（変更後の 2）と同じ
    let cur = tm.t()?;
    click_tab(tm, &cur, n1, Part::Body, Button::Left)?;
    let one = tm.wait_t("tab 1 is in front with the new size", WAIT_MS, move |t| {
        t.active_number == n1 && (t.cols, t.rows) == want
    })?;
    // 落ち着いたあとも同じ（あとから変わらない）
    let settled = tm
        .ed
        .never("tab 1 changes its size again", 300, |f| {
            f.terminal
                .as_ref()
                .is_some_and(|t| t.active_number == n1 && (t.cols, t.rows) != want)
        })
        .is_ok();
    // シェルが実際にその桁数を知っている（`mode con`）
    let cols = one.cols;
    tm.wait_prompt(&tm.home, WAIT_MS)?;
    tm.run("mode con")?;
    let cands = mode_con_rows(cols);
    let home = tm.home.clone();
    let shell_cols = tm
        .wait_t(
            "mode con shows the columns of the probe",
            WAIT_MS,
            move |t| t.row_hash.iter().any(|x| cands.contains(x)) && at_prompt(t, &home),
        )
        .is_ok();
    let expect = expected_cols(one.body[2], one.cell.0);
    let d = format!(
        "tab 2 front: {}x{} -> {}x{} (taller panel) -> {}x{} (font 16); tab 1 after switching: {}x{} (same {}), stable {settled}, shell reports {cols} columns {shell_cols}, columns from the body width {expect}",
        size0.0,
        size0.1,
        tall.cols,
        tall.rows,
        big.cols,
        big.rows,
        one.cols,
        one.rows,
        (one.cols, one.rows) == want
    );
    ensure(
        tall.rows > size0.1
            && big.cell.0 > cell0
            && (one.cols, one.rows) == want
            && settled
            && shell_cols
            && one.cols == expect,
        || d.clone(),
    )?;
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// 実行

pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "USERPROFILE is not set".to_string())?;
    let (tc, _ws) = prepare_tc()?;
    let cx = Cx {
        exe,
        shots,
        tc: &tc,
        home: &home,
    };
    let mut out = Vec::new();
    // US1：ping を続けたまま 2 つ目を足し、戻り、隠して足す（E323 → E324 → E326）
    group(
        &cx,
        false,
        &[("E323", e323), ("E324", e324), ("E326", e326)],
        &mut out,
    );
    // US1：さかのぼった表示位置と選択（E325）
    group(&cx, false, &[("E325", e325)], &mut out);
    // US2：閉じる（最後の 1 つを閉じる E331 は最後）
    group(
        &cx,
        false,
        &[
            ("E327", e327),
            ("E328", e328),
            ("E329", e329),
            ("E330", e330),
            ("E338", e338),
            ("E331", e331),
        ],
        &mut out,
    );
    // US3：キー（エディタのタブが要る）
    group(
        &cx,
        true,
        &[("E332", e332), ("E333", e333), ("E334", e334)],
        &mut out,
    );
    // US4：終了（確認・終了・強制終了は IDE を終わらせるので、それぞれ別の IDE）
    group(&cx, false, &[("E335", e335)], &mut out);
    group(&cx, false, &[("E336", e336)], &mut out);
    group(&cx, false, &[("E337", e337)], &mut out);
    // 端：あふれ・大きさ
    group(&cx, false, &[("E339", e339)], &mut out);
    group(&cx, false, &[("E340", e340)], &mut out);
    out.sort_by_key(|s| s.id);
    let _ = std::fs::remove_dir_all(tc.parent().unwrap_or(Path::new(".")));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_ids_are_e323_to_e340() {
        assert_eq!(STEP_IDS.len(), 18);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 323 + i));
        }
    }

    #[test]
    fn lines_grow_with_output() {
        assert_eq!(total_lines(0, 5), 5);
        assert_eq!(total_lines(10, 14), 24);
        // 画面がいっぱいになってからは、履歴が増える
        assert!(total_lines(11, 14) > total_lines(10, 14));
    }

    #[test]
    fn ring_wraps_at_both_ends() {
        let n = [1, 3, 4];
        assert_eq!(ring_next(&n, 4, true), Some(1));
        assert_eq!(ring_next(&n, 1, false), Some(4));
        assert_eq!(ring_next(&n, 3, true), Some(4));
        assert_eq!(ring_next(&n, 3, false), Some(1));
        assert_eq!(ring_next(&[7], 7, true), Some(7));
        assert_eq!(ring_next(&n, 9, true), None);
    }

    #[test]
    fn front_moves_to_the_right_neighbour_then_the_left() {
        assert_eq!(after_close(&[1, 2, 3], 2), Some(3));
        assert_eq!(after_close(&[1, 2, 3], 3), Some(2));
        assert_eq!(after_close(&[1, 2, 3], 1), Some(2));
        assert_eq!(after_close(&[5], 5), None);
        assert_eq!(after_close(&[1, 2], 9), None);
    }

    #[test]
    fn click_points_stay_inside_the_tab() {
        let r = [100.0, 4.0, 90.0, 22.0];
        let (bx, by) = click_point(r, Part::Body);
        assert_eq!((bx, by), (120.0, 15.0));
        let (cx, cy) = click_point(r, Part::Close);
        // × の矩形は右端から 8〜24 DIP（中心は右端から 16）
        assert_eq!((cx, cy), (174.0, 15.0));
        assert!(bx < 100.0 + 90.0 - 24.0 && cx > 100.0 + 90.0 - 24.0);
        // 最小幅（80）でも本体は × の左
        let m = [0.0, 0.0, 80.0, 22.0];
        assert!(click_point(m, Part::Body).0 < 80.0 - 24.0);
        // 狭すぎても落ちない
        assert!(click_point([0.0, 0.0, 10.0, 22.0], Part::Body).0 >= 0.0);
    }

    #[test]
    fn overflow_and_visibility() {
        let fit = [[0.0, 0.0, 100.0, 22.0], [100.0, 0.0, 100.0, 22.0]];
        assert!(!overflowing(&fit, 0.0, 300.0));
        assert!(overflowing(&fit, 0.0, 150.0));
        // 横に送られている（先頭が左の外）
        let scrolled = [[-60.0, 0.0, 100.0, 22.0], [40.0, 0.0, 100.0, 22.0]];
        assert!(overflowing(&scrolled, 0.0, 300.0));
        assert!(!overflowing(&[], 0.0, 300.0));
        // 前面が全部見える：矢印があれば両端の 20 DIP の内側
        assert!(front_visible([20.0, 0.0, 100.0, 22.0], 0.0, 300.0, true));
        assert!(!front_visible([10.0, 0.0, 100.0, 22.0], 0.0, 300.0, true));
        assert!(front_visible([10.0, 0.0, 100.0, 22.0], 0.0, 300.0, false));
        assert!(!front_visible([200.0, 0.0, 100.0, 22.0], 0.0, 300.0, true));
        assert!(!front_visible([250.0, 0.0, 100.0, 22.0], 0.0, 300.0, false));
    }

    #[test]
    fn numbered_rows_are_found_by_hash() {
        assert_eq!(number_of_row(h("287"), 300), Some(287));
        assert_eq!(number_of_row(h("abc"), 300), None);
        assert_eq!(number_of_row(h("301"), 300), None);
    }
}
