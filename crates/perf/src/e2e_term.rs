//! `ulide-perf e2e --only terminal`：E243〜E264（specs/013-integrated-terminal/contracts/perf-cli.md §2）。
//!
//! 判定は probe の `terminal`（行のハッシュ・状態・カーソル・本体の矩形・セルの大きさ）、画面の取り込み（色・位置）、
//! プロセスの一覧（IDE の子孫）。ターミナルの入出力の文字列は detail に書かない（SC-015：ハッシュと長さだけ）。
//!
//! 実行の単位：A＝E243〜E263（同じ IDE、ワークスペースなし）、B＝E246（ワークスペースあり）、C＝E264（IDE の終了）。
//! 試験用の子（`termchild`）は、この道具の実行ファイルを一時フォルダへ写して呼ぶ（パスに空白・非 ASCII を含めない）。
//! シェルのプロンプトは `PROMPT=$P$G`（環境変数で IDE に渡し、シェルが継ぐ）にそろえる。
//!
//! 019（複数ターミナルのタブ）：メニューは［新しいターミナル(N)］（Alt+T → N。常に 1 つ足す）。終了済みからの開き直しは無く、
//! 終了済みのタブは残る。各手順は前の手順のターミナルを引きずらないよう、必要なときに `close_all` で並びを空にする。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowTextW, PostMessageW, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos, WM_APP,
};

use crate::capture::{self, LIGHT, Shot};
use crate::clip::{self, ClipRestore};
use crate::dialog::Answer;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_ops::thread_counts;
use crate::ime::{ImeGuard, has_japanese_ime, type_romaji};
use crate::input::{self, Button, Mods};
use crate::probe::{Full, TermInfo};
use crate::proc;
use crate::termchild::{self, Span};

/// この単位のステップ（22 個）
pub const STEP_IDS: [&str; 22] = [
    "E243", "E244", "E245", "E246", "E247", "E248", "E249", "E250", "E251", "E252", "E253", "E254",
    "E255", "E256", "E257", "E258", "E259", "E260", "E261", "E262", "E263", "E264",
];

pub(crate) const THEME_ENV: &str = "ULIDE_PERF_THEME";
const WORKSPACE_ENV: &str = "ULIDE_PERF_WORKSPACE";
/// perf からのターミナルの測定の入口（`WM_APP + 0x55`。wParam 1＝次の起動を失敗させる）
pub(crate) const WM_PERF_TERM: u32 = WM_APP + 0x55;
/// スクロールバックの行数（FR-024）
const SCROLLBACK: u64 = 10_000;
/// スクロールバーの幅（DIP：`ulide_ui::editor_view::BAR_W`）
const BAR_W: f64 = 10.0;
/// 見出しの高さの半分（DIP：本体の上に見出しがある）
const HEADER_HALF: f64 = 11.0;
/// 文字のにじみを含む色の比較の許容
const INK_TOL: u32 = 40;
/// 塗りの色の比較の許容
const FILL_TOL: u32 = 6;
/// 「子が残らない」の判定までの時間（SC-011）
const ORPHAN_MS: u64 = 4_000;

/// ライトの 16 色（`crates/ui/src/theme.rs` の `LIGHT.term_ansi` と同じ値）
const ANSI_LIGHT: [u32; 16] = [
    0x383A42, 0xE45649, 0x50A14F, 0xC18301, 0x0184BC, 0xA626A4, 0x0997B3, 0xFAFAFA, 0x4F525D,
    0xDF6C75, 0x98C379, 0xE4C07A, 0x61AFEF, 0xC577DD, 0x56B5C1, 0xFFFFFF,
];

// ---------------------------------------------------------------------------------------------
// 純粋な判定（単体テストの対象）

/// xterm の 256 色の表（16〜231 は 6×6×6 の立方体、232〜255 は灰色の階調。0〜15 は呼び出し側がテーマの色にする）
pub fn xterm256(n: u8) -> u32 {
    match n {
        16..=231 => {
            let i = u32::from(n - 16);
            let lv = |v: u32| if v == 0 { 0 } else { 55 + v * 40 };
            (lv(i / 36) << 16) | (lv((i / 6) % 6) << 8) | lv(i % 6)
        }
        232..=255 => {
            let g = 8 + 10 * u32::from(n - 232);
            (g << 16) | (g << 8) | g
        }
        _ => ANSI_LIGHT[usize::from(n)],
    }
}

/// 見本の区間の期待：（前景の見本か、期待の色）。太字・下線・反転は None（別に調べる）
pub fn swatch_color(sgr: &str) -> Option<(bool, u32)> {
    let p: Vec<u32> = sgr
        .split(';')
        .map(|s| s.parse().ok())
        .collect::<Option<_>>()?;
    match p[..] {
        [n @ 30..=37] => Some((true, ANSI_LIGHT[(n - 30) as usize])),
        [n @ 90..=97] => Some((true, ANSI_LIGHT[(n - 90 + 8) as usize])),
        [n @ 40..=47] => Some((false, ANSI_LIGHT[(n - 40) as usize])),
        [n @ 100..=107] => Some((false, ANSI_LIGHT[(n - 100 + 8) as usize])),
        [38, 5, n] => Some((true, xterm256(n as u8))),
        [48, 5, n] => Some((false, xterm256(n as u8))),
        [38, 2, r, g, b] => Some((true, (r << 16) | (g << 8) | b)),
        [48, 2, r, g, b] => Some((false, (r << 16) | (g << 8) | b)),
        _ => None,
    }
}

/// `mode con` の「桁数」の行の候補（日本語・英語の表示、ラベルと数の間の空白の数を変える）
pub fn mode_con_rows(cols: u64) -> Vec<u64> {
    let mut v = Vec::new();
    for label in ["Columns:", "桁数:"] {
        for gap in 1..=24 {
            v.push(h(&format!("    {label}{}{cols}", " ".repeat(gap))));
        }
    }
    v
}

/// 本体の幅（DIP）とセル幅から期待の桁数（スクロールバーの幅を除く）
pub fn expected_cols(body_w: f64, cell_w: f64) -> u64 {
    if cell_w <= 0.0 {
        return 0;
    }
    ((body_w - BAR_W) / cell_w + 1e-4).floor() as u64
}

// ---------------------------------------------------------------------------------------------
// プロセス

/// `root` の子孫（PID・実行ファイル名）
pub(crate) fn descendants(root: u32) -> Vec<(u32, String)> {
    let all = proc::list_processes();
    let mut out = Vec::new();
    let mut frontier = vec![root];
    let mut seen = BTreeSet::from([root]);
    while let Some(p) = frontier.pop() {
        for (pid, ppid, name) in &all {
            if *ppid == p && seen.insert(*pid) {
                out.push((*pid, name.clone()));
                frontier.push(*pid);
            }
        }
    }
    out
}

/// 記録した子孫のうち、まだ同じ名前で動いているもの
pub(crate) fn still_alive(rec: &[(u32, String)]) -> Vec<String> {
    let all = proc::list_processes();
    rec.iter()
        .filter(|(pid, name)| all.iter().any(|(p, _, n)| p == pid && n == name))
        .map(|(_, n)| n.clone())
        .collect()
}

pub(crate) fn count_named(list: &[(u32, String)], name: &str) -> usize {
    list.iter()
        .filter(|(_, n)| n.eq_ignore_ascii_case(name))
        .count()
}

pub(crate) fn kill_pid(pid: u32) -> Result<(), String> {
    // SAFETY: 自分が起動した IDE の子孫のシェル。ハンドルは閉じる
    unsafe {
        let hp =
            OpenProcess(PROCESS_TERMINATE, false, pid).map_err(|e| format!("OpenProcess: {e}"))?;
        let r = TerminateProcess(hp, 1);
        let _ = CloseHandle(hp);
        r.map_err(|e| format!("TerminateProcess: {e}"))
    }
}

fn window_title(ed: &Ed) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: IDE のウィンドウと自分の配列
    let n = unsafe { GetWindowTextW(ed.ide.hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

// ---------------------------------------------------------------------------------------------
// ターミナルの操作

pub(crate) struct Term<'a> {
    pub(crate) ed: Ed<'a>,
    /// `termchild` を呼ぶ実行ファイル（一時フォルダの写し）
    pub(crate) tc: PathBuf,
    /// ホームフォルダ（`cd` の出力・プロンプト）
    pub(crate) home: String,
}

/// メニュー［ターミナル］の `key` の項目を実行する（Alt+T → キー）
pub(crate) fn menu_item(ed: &Ed, key: VIRTUAL_KEY) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::ALT, VK_T);
    if !ed.wait_popup(true, 2000) {
        return Err("the Terminal menu did not open".into());
    }
    input::tap(key);
    Ok(())
}

/// 並びの要約（番号:状態。内容は出さない）
pub(crate) fn tabs_brief(t: &TermInfo) -> String {
    let v: Vec<String> = t
        .tabs
        .iter()
        .map(|x| format!("{}:{}", x.number, x.state))
        .collect();
    format!("[{}] front {}", v.join(","), t.active_number)
}

/// すべてのターミナルを閉じる。実行中の確認（C-009）には［閉じる］（Alt+C）。閉じた数を返す
pub(crate) fn close_all_terminals(ed: &Ed) -> Result<usize, String> {
    let mut closed = 0;
    for _ in 0..80 {
        let f = ed.full()?;
        if f.dialog_is("C-009") {
            sleep(Duration::from_millis(150));
            Answer::Alt(VK_C).send(&ed.ide);
            ed.wait("C-009 closed", WAIT_MS, |f| f.dialog.is_none())?;
            closed += 1;
            continue;
        }
        let n = match &f.terminal {
            Some(t) if !t.tabs.is_empty() => t.tabs.len(),
            _ => return Ok(closed),
        };
        menu_item(ed, VK_C)?;
        let f = ed.wait("a terminal closes or C-009 asks", WAIT_MS, |f| {
            f.dialog_is("C-009") || f.terminal.as_ref().is_none_or(|t| t.tabs.len() < n)
        })?;
        if !f.dialog_is("C-009") {
            closed += 1;
        }
    }
    Err("could not close all terminals".into())
}

pub(crate) fn term(f: &Full) -> Result<&TermInfo, String> {
    f.terminal
        .as_ref()
        .ok_or_else(|| "the probe's terminal is null".to_string())
}

pub(crate) fn prompt(dir: &str) -> String {
    format!("{dir}>")
}

/// カーソルの行がプロンプト（`dir>`）で、カーソルがその後ろにある
pub(crate) fn at_prompt(t: &TermInfo, dir: &str) -> bool {
    let p = prompt(dir);
    let (row, col) = t.cursor;
    t.state == "running"
        && t.row_hash.get(row as usize) == Some(&h(&p))
        && col as usize == prompt_cells(&p)
}

/// プロンプトの桁数（日本語などの全角は 2 桁：020 E344）
fn prompt_cells(p: &str) -> usize {
    p.chars()
        .map(|c| usize::from(ulide_term::width::cells(c)))
        .sum()
}

pub(crate) fn row_of_last(t: &TermInfo, text: &str) -> Option<usize> {
    let want = h(text.trim_end());
    t.row_hash.iter().rposition(|&x| x == want)
}

pub(crate) fn row_of(t: &TermInfo, text: &str) -> Option<usize> {
    let want = h(text.trim_end());
    t.row_hash.iter().position(|&x| x == want)
}

impl<'a> Term<'a> {
    pub(crate) fn ed(&self) -> &Ed<'a> {
        &self.ed
    }

    pub(crate) fn t(&self) -> Result<TermInfo, String> {
        term(&self.ed.full()?).cloned()
    }

    /// ターミナルの probe が `f` を満たすまで待つ
    pub(crate) fn wait_t(
        &self,
        what: &str,
        ms: u64,
        f: impl Fn(&TermInfo) -> bool,
    ) -> Result<TermInfo, String> {
        let p = self
            .ed
            .wait(what, ms, |p| p.terminal.as_ref().is_some_and(&f))
            .map_err(|e| {
                let t = self.t().map(|t| t.brief()).unwrap_or_default();
                format!("{e}; terminal {t}")
            })?;
        term(&p).cloned()
    }

    pub(crate) fn wait_prompt(&self, dir: &str, ms: u64) -> Result<TermInfo, String> {
        let d = dir.to_owned();
        self.wait_t("the prompt", ms, move |t| at_prompt(t, &d))
    }

    /// 文字を打って Enter（`KEYEVENTF_UNICODE` → `WM_CHAR`、Enter は仮想キー）
    pub(crate) fn run(&self, cmd: &str) -> Result<(), String> {
        self.ed.fg()?;
        input::type_text(cmd);
        sleep(Duration::from_millis(50));
        input::tap(VK_RETURN);
        Ok(())
    }

    /// コマンドを実行して、`text` の行と次のプロンプトを待つ
    pub(crate) fn run_expect(&self, cmd: &str, text: &str, ms: u64) -> Result<TermInfo, String> {
        self.run(cmd)?;
        let (want, home) = (h(text.trim_end()), self.home.clone());
        self.wait_t(
            &format!("output row h={want:016x} and the prompt"),
            ms,
            move |t| t.row_hash.contains(&want) && at_prompt(t, &home),
        )
    }

    /// 画面を空けてから（前の出力と混ざらないように）`termchild <mode>` を実行し、`text` の行とプロンプトを待つ
    pub(crate) fn run_clean(&self, mode: &str, text: &str) -> Result<TermInfo, String> {
        self.run("cls")?;
        self.wait_prompt(&self.home, WAIT_MS)?;
        self.run_expect(&self.tc_cmd(mode), text, WAIT_MS)
    }

    pub(crate) fn tc_cmd(&self, mode: &str) -> String {
        format!("{} termchild {mode}", self.tc.display())
    }

    /// メニュー［表示］→［ターミナル(M)］（表示の切り替え。未起動なら開く）
    pub(crate) fn toggle(&self) -> Result<(), String> {
        self.ed.fg()?;
        input::toggle_terminal();
        Ok(())
    }

    /// メニュー［ターミナル］の `key` の項目（［新しいターミナル(N)］は `VK_N`、［ターミナルを閉じる(C)］は `VK_C`）
    pub(crate) fn menu(&self, key: VIRTUAL_KEY) -> Result<(), String> {
        menu_item(&self.ed, key)
    }

    /// パネルを表示して前面のシェルのプロンプトを待つ（すでに Running で表示中なら何もしない）。
    /// 019：終了済みからの開き直しは無い。前面が終了済み（または並びが空）のときは新しいターミナルを 1 つ足す
    pub(crate) fn ensure_open(&self) -> Result<TermInfo, String> {
        let t = self.ed.full()?.terminal;
        match t {
            Some(t) if t.state == "running" && t.panel_visible => {
                if !t.focused {
                    self.click_body(0, 0)?;
                }
                Ok(t)
            }
            // 起動の途中：足さずに待つ
            Some(t) if t.panel_visible && t.state == "starting" => {
                self.wait_prompt(&self.home, WAIT_MS)
            }
            Some(t) if t.panel_visible => {
                self.menu(VK_N)?;
                self.wait_prompt(&self.home, WAIT_MS)
            }
            // 非表示または未起動：パネルの開閉（並びが空なら 1 つ起動し、あれば表示するだけ：MT04）
            _ => {
                self.toggle()?;
                let t = self.wait_t("the panel is shown", WAIT_MS, |t| t.panel_visible)?;
                if t.state != "running" && t.state != "starting" {
                    self.menu(VK_N)?;
                }
                self.wait_prompt(&self.home, WAIT_MS)
            }
        }
    }

    /// すべてのターミナルを閉じる（［ターミナルを閉じる(C)］を前面に繰り返す。実行中の確認 C-009 には［閉じる］で答える）。
    /// 閉じた数を返す。並びが空ならパネルは非表示になっている（前のステップの状態に頼らないための片付け）
    pub(crate) fn close_all(&self) -> Result<usize, String> {
        close_all_terminals(&self.ed)
    }

    /// 本体のセル（行・桁）の中央の画面座標
    pub(crate) fn cell_screen(
        &self,
        t: &TermInfo,
        row: usize,
        col: usize,
    ) -> Result<(i32, i32), String> {
        let (ox, oy, _, _, sc) = self.ed.info()?;
        let x = t.body[0] + (col as f64 + 0.5) * t.cell.0;
        let y = t.body[1] + (row as f64 + 0.5) * t.cell.1;
        Ok(input::dip_to_screen((ox, oy), sc, x, y))
    }

    pub(crate) fn click_body(&self, row: usize, col: usize) -> Result<(), String> {
        let t = self.t()?;
        let (x, y) = self.cell_screen(&t, row, col)?;
        self.ed.fg()?;
        input::click(x, y, Button::Left);
        sleep(Duration::from_millis(100));
        Ok(())
    }

    pub(crate) fn snap(&self, name: &str) -> Result<(Shot, f64), String> {
        let (s, sc) = self.ed.capture()?;
        self.ed.save_shot(name, &s);
        Ok((s, f64::from(sc)))
    }

    /// エディタの本文をクリックして 1 文字打ち、文書の長さが増えるのを待つ（F6 はツリーへ移ることがある）
    pub(crate) fn editor_types(&self) -> Result<String, String> {
        self.ed.click_text(0, 4.0, Button::Left)?;
        sleep(Duration::from_millis(150));
        input::chord(Mods::CTRL, VK_END);
        let before = self.ed.full()?.p.len;
        input::type_text("x");
        let f = self
            .ed
            .wait("the editor takes the typed text", WAIT_MS, |f| {
                f.p.len > before
            })?;
        Ok(format!("editor len {before}->{}", f.p.len))
    }

    pub(crate) fn descendants(&self) -> Vec<(u32, String)> {
        descendants(self.ed.ide.pid)
    }
}

/// `(sx, sy)` の周りの画素の矩形（画素）
fn cell_box(t: &TermInfo, sc: f64, row: usize, col: usize, len: usize) -> (i32, i32, i32, i32) {
    let x0 = ((t.body[0] + col as f64 * t.cell.0) * sc).round() as i32;
    let x1 = ((t.body[0] + (col + len) as f64 * t.cell.0) * sc).round() as i32;
    let y0 = ((t.body[1] + row as f64 * t.cell.1) * sc).round() as i32;
    let y1 = ((t.body[1] + (row + 1) as f64 * t.cell.1) * sc).round() as i32;
    (x0, y0, x1, y1)
}

/// 区間の色の判定：背景の見本は中央の 6 割の画素の 9 割、前景の見本は 3 画素以上
fn span_ok(
    s: &Shot,
    t: &TermInfo,
    sc: f64,
    row: usize,
    sp: &Span,
    fg: bool,
    color: u32,
) -> (bool, usize, usize) {
    let (x0, y0, x1, y1) = cell_box(t, sc, row, sp.col, sp.len);
    if fg {
        let n = s.count_near(x0, y0, x1, y1, color, INK_TOL);
        (n >= 3, n, ((x1 - x0) * (y1 - y0)) as usize)
    } else {
        let (dx, dy) = ((x1 - x0) / 5, (y1 - y0) / 5);
        let (a, b, c, d) = (x0 + dx, y0 + dy, x1 - dx, y1 - dy);
        let total = ((c - a) * (d - b)).max(1) as usize;
        let n = s.count_near(a, b, c, d, color, FILL_TOL);
        (n * 10 >= total * 9, n, total)
    }
}

// ---------------------------------------------------------------------------------------------
// ステップ（A：同じ IDE）

fn e243(tm: &Term) -> R {
    sleep(Duration::from_millis(2000));
    let f = tm.ed().full()?;
    let hidden = f.terminal.as_ref().is_none_or(|t| !t.panel_visible);
    let kids = tm.descendants();
    let th = thread_counts(tm.ed().ide.pid).ok_or("thread snapshot failed")?;
    let d = format!(
        "panel hidden {hidden}, descendants {}, threads total {} app {} terminal {}",
        kids.len(),
        th.total,
        th.app,
        th.pty
    );
    if hidden && kids.is_empty() && th.pty == 0 {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e244(tm: &Term) -> R {
    let t0 = Instant::now();
    tm.toggle()?;
    tm.wait_t("running within 2 s", 2000, |t| t.state == "running")?;
    let ms = t0.elapsed().as_millis();
    let t = tm
        .wait_prompt(&tm.home, WAIT_MS)
        .map_err(|e| format!("{e} (running after {ms} ms)"))?;
    let kids = tm.descendants();
    let cmd = count_named(&kids, "cmd.exe");
    let (s, sc) = tm.snap("E244")?;
    // 見出し（本体の上）：chrome_bg、本体の中：フォーカス枠の色
    let hy = ((t.body[1] - HEADER_HALF) * sc).round() as i32;
    let head = [0.5, 0.6, 0.7, 0.8]
        .iter()
        .filter(|fx| {
            let x = ((t.body[0] + t.body[2] * **fx) * sc).round() as i32;
            capture::near(s.pixel(x, hy), LIGHT.chrome_bg, capture::TOL)
        })
        .count();
    let (bx0, by0) = (
        ((t.body[0] - 2.0) * sc) as i32,
        ((t.body[1] - 2.0 * HEADER_HALF) * sc) as i32,
    );
    let (bx1, by1) = (
        ((t.body[0] + t.body[2] + 2.0) * sc) as i32,
        ((t.body[1] + t.body[3] + 2.0) * sc) as i32,
    );
    let focus = s.count_near(bx0, by0, bx1, by1, LIGHT.focus_border, capture::TOL);
    let d = format!(
        "running after {ms} ms, prompt at {:?}, cmd.exe children {cmd}, header chrome_bg {head}/4, focus_border px {focus}, focused {}, {}x{}",
        t.cursor, t.focused, t.cols, t.rows
    );
    if ms <= 2000 && cmd == 1 && head >= 3 && focus >= 20 && t.focused && !t.header_exited {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e245(tm: &Term) -> R {
    let t = tm.run_expect("cd", &tm.home, WAIT_MS)?;
    Ok(format!(
        "cd printed the home folder (row {:?})",
        row_of(&t, &tm.home)
    ))
}

fn e247(tm: &Term) -> R {
    let t = tm.run_expect("echo hello", "hello", WAIT_MS)?;
    Ok(format!(
        "hello at row {:?}, prompt at {:?}",
        row_of(&t, "hello"),
        t.cursor
    ))
}

fn e248(tm: &Term) -> R {
    let lines = termchild::colors_lines();
    let mut t = tm.run_clean("colors", termchild::DONE_TEXT)?;
    let mut done = vec![false; lines.len()];
    let mut bad = Vec::new();
    let mut checked = 0;
    let mut skipped = 0;
    // 見本が画面に収まらなければ、1 画面ずつさかのぼって調べる
    for page in 0..4 {
        sleep(Duration::from_millis(300));
        let (s, sc) = tm.snap(&format!("E248_{page}"))?;
        for (li, line) in lines.iter().enumerate() {
            if done[li] {
                continue;
            }
            let Some(row) = row_of(&t, &line.text) else {
                continue;
            };
            done[li] = true;
            for sp in &line.spans {
                match check_span(&s, &t, sc, row, sp) {
                    Some(Ok(())) => checked += 1,
                    Some(Err(e)) => {
                        checked += 1;
                        bad.push(e);
                    }
                    None => skipped += 1,
                }
            }
        }
        if done.iter().all(|d| *d) {
            break;
        }
        let off = t.view_offset;
        tm.ed().fg()?;
        input::chord(
            Mods {
                ctrl: false,
                shift: true,
                alt: false,
            },
            VK_PRIOR,
        );
        t = tm.wait_t("one page back", WAIT_MS, move |x| x.view_offset > off)?;
    }
    let _ = scroll_to(tm, VK_NEXT, |t| t.view_offset == 0);
    let missing = done.iter().filter(|d| !**d).count();
    let d = format!(
        "swatches checked {checked}, skipped (too close to the background) {skipped}, rows missing {missing}, failures {}: {}",
        bad.len(),
        bad.join("; ")
    );
    if bad.is_empty() && missing == 0 && checked > 0 {
        Ok(d)
    } else {
        Err(d)
    }
}

/// 画素 `px` が、背景 `bg` と文字の色 `fg` の各成分ごとの混ぜ合わせで説明できる（ClearType は成分ごとに被覆が違う）
fn blend_ok(px: u32, bg: u32, fg: u32) -> bool {
    [16, 8, 0].iter().all(|&sh| {
        let (v, a, b) = ((px >> sh) & 0xFF, (bg >> sh) & 0xFF, (fg >> sh) & 0xFF);
        v + 8 >= a.min(b) && v <= a.max(b) + 8
    })
}

fn dist(a: u32, b: u32) -> u32 {
    [16, 8, 0]
        .iter()
        .map(|&sh| (((a >> sh) & 0xFF) as i32 - ((b >> sh) & 0xFF) as i32).unsigned_abs())
        .sum()
}

/// 前景の見本：背景からはっきり離れた画素（期待の色までの距離の 4 割以上）が 3 つ以上あり、その 8 割が
/// 「背景と期待の色の混ぜ合わせ」で説明できる。期待の色が背景に近すぎるなら None
fn fg_check(
    s: &Shot,
    b: (i32, i32, i32, i32),
    bg: u32,
    color: u32,
) -> Option<(bool, usize, usize)> {
    let full = dist(color, bg);
    if full < 60 {
        return None;
    }
    let (mut inked, mut good) = (0, 0);
    for y in b.1..b.3 {
        for x in b.0..b.2 {
            let px = s.pixel(x, y);
            if dist(px, bg) * 10 >= full * 4 {
                inked += 1;
                good += usize::from(blend_ok(px, bg, color));
            }
        }
    }
    Some((inked >= 3 && good * 10 >= inked * 8, good, inked))
}

/// 見本の区間 1 つの判定。None は判定できない（期待の色が背景と同じに見える）
fn check_span(
    s: &Shot,
    t: &TermInfo,
    sc: f64,
    row: usize,
    sp: &Span,
) -> Option<Result<(), String>> {
    let b = cell_box(t, sc, row, sp.col, sp.len);
    match sp.sgr.as_str() {
        // 太字：既定の前景色の文字
        "1" => fg_check(s, b, LIGHT.bg, LIGHT.fg).map(|(ok, g, n)| {
            if ok {
                Ok(())
            } else {
                Err(format!("bold {g}/{n}"))
            }
        }),
        // 下線：セルの下端の 3 行のどれかが前景色で 8 割以上続く
        "4" => {
            let (x0, _, x1, y1) = b;
            let run = (y1 - 3..y1)
                .map(|y| {
                    (x0..x1)
                        .filter(|&x| capture::near(s.pixel(x, y), LIGHT.fg, INK_TOL))
                        .count()
                })
                .max()
                .unwrap_or(0);
            Some(if (run as i32) * 10 >= (x1 - x0) * 8 {
                Ok(())
            } else {
                Err(format!("underline run {run}/{}", x1 - x0))
            })
        }
        // 反転：背景が既定の前景色（文字が重なるので中央の 3 割以上）
        "7" => {
            let sp_bg = Span {
                sgr: String::new(),
                ..sp.clone()
            };
            let (_, n, total) = span_ok(s, t, sc, row, &sp_bg, false, LIGHT.fg);
            Some(if n * 10 >= total * 3 {
                Ok(())
            } else {
                Err(format!("reverse bg {n}/{total}"))
            })
        }
        sgr => {
            let Some((fg, color)) = swatch_color(sgr) else {
                return Some(Err(format!("unknown sgr {sgr}")));
            };
            if fg {
                fg_check(s, b, LIGHT.bg, color).map(|(ok, g, n)| {
                    if ok {
                        Ok(())
                    } else {
                        Err(format!("{sgr}: {g}/{n} consistent with #{color:06X}"))
                    }
                })
            } else {
                let (ok, n, total) = span_ok(s, t, sc, row, sp, false, color);
                Some(if ok {
                    Ok(())
                } else {
                    Err(format!("{sgr}: {n}/{total} near #{color:06X}"))
                })
            }
        }
    }
}

fn e249(tm: &Term) -> R {
    let t = tm.run_clean("progress", termchild::DONE_TEXT)?;
    let done = row_of_last(&t, termchild::DONE_TEXT).unwrap_or(0);
    let last = done.checked_sub(1).and_then(|r| t.row_hash.get(r)).copied();
    let stale: Vec<u32> = (0..10)
        .filter(|i| row_of(&t, &format!("{:>3}%", i * 10)).is_some())
        .collect();
    let d = format!(
        "row above DONE is 100%: {}, stale progress rows {:?}",
        last == Some(h("100%")),
        stale
    );
    if last == Some(h("100%")) && stale.is_empty() {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e250(tm: &Term) -> R {
    let _restore = ClipRestore::save();
    if !clip::clip_set_text("keep") {
        return Err("could not set the clipboard".into());
    }
    let title = window_title(tm.ed());
    let cmd = tm.tc_cmd("unsupported");
    let t = tm.run_clean("unsupported", "OK")?;
    let cmd_row = row_of(&t, &format!("{}{cmd}", prompt(&tm.home)));
    let ok_row = row_of(&t, "OK");
    let clip_now = clip::clip_get_text();
    let title_now = window_title(tm.ed());
    let d = format!(
        "command row {cmd_row:?}, OK row {ok_row:?}, clipboard kept {}, title kept {}",
        clip_now.as_deref() == Some("keep"),
        title_now == title
    );
    let adjacent = cmd_row.zip(ok_row).is_some_and(|(c, o)| o == c + 1);
    if adjacent && clip_now.as_deref() == Some("keep") && title_now == title {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e251(tm: &Term) -> R {
    let t = tm.run_clean("wide", termchild::WIDE_LINES[0])?;
    let mut missing = Vec::new();
    for l in termchild::WIDE_LINES {
        if row_of(&t, l).is_none() {
            missing.push(l.chars().count());
        }
    }
    let row = row_of(&t, termchild::WIDE_LINES[0]).ok_or("aあb漢c row missing")?;
    let (s, sc) = tm.snap("E251")?;
    // "aあb漢c"：c は桁 6。桁 6 に文字の画素、桁 7・8 に無い（全角の後の位置がずれていない）
    let ink = |col: usize| {
        let (x0, y0, x1, y1) = cell_box(&t, sc, row, col, 1);
        s.count_near(x0, y0, x1, y1, LIGHT.fg, INK_TOL)
    };
    let (c6, c7, c8) = (ink(6), ink(7), ink(8));
    // 左端：桁 6 の範囲で最初に文字の画素がある x と、期待の x（col × cell_w）
    let (x0, y0, x1, y1) = cell_box(&t, sc, row, 6, 1);
    let left =
        (x0..x1).find(|&x| (y0..y1).any(|y| capture::near(s.pixel(x, y), LIGHT.fg, INK_TOL)));
    let d = format!(
        "missing rows (by width) {missing:?}, ink col6 {c6} col7 {c7} col8 {c8}, c starts at {left:?}px (cell x {x0}px, cell {:.2}x{:.2} dip)",
        t.cell.0, t.cell.1
    );
    // c の左端は期待の x から +1 px 以内（左は 漢 と接するので桁 6 の範囲の中で探す）。c の右のにじみは
    // 桁 7 にかかってよいが、桁 8 にはほぼ無い
    if missing.is_empty() && c6 >= 3 && c8 <= 2 && left.is_some_and(|l| l - x0 <= 1) {
        Ok(d)
    } else {
        Err(d)
    }
}

fn scroll_to(
    tm: &Term,
    vk: VIRTUAL_KEY,
    done: impl Fn(&TermInfo) -> bool,
) -> Result<(TermInfo, usize), String> {
    let shift = Mods {
        ctrl: false,
        shift: true,
        alt: false,
    };
    let end = Instant::now() + Duration::from_secs(60);
    let (mut presses, mut last, mut stalls) = (0, None, 0);
    loop {
        let t = tm.t()?;
        if done(&t) {
            return Ok((t, presses));
        }
        // 止まった（3 回続けて表示位置が変わらない）・時間切れなら失敗
        stalls = if last == Some(t.view_offset) {
            stalls + 1
        } else {
            0
        };
        if stalls >= 3 || Instant::now() >= end {
            return Err(format!(
                "scrolling stopped at view_offset {} of {} after {presses} presses",
                t.view_offset, t.scrollback
            ));
        }
        last = Some(t.view_offset);
        tm.ed().fg()?;
        for _ in 0..20 {
            input::chord_now(shift, vk);
        }
        presses += 20;
        sleep(Duration::from_millis(60));
    }
}

fn e252(tm: &Term) -> R {
    let t = tm.run_expect(&tm.tc_cmd("seq 15000"), "15000", 20_000)?;
    let i = row_of(&t, "15000").ok_or("15000 not visible")?;
    // 最も古い行の番号：15000 −（スクロールバックの行数 ＋ 表示の中の 15000 の行）
    let oldest = 15_000 - (t.scrollback + i as u64);
    let (top, presses) = scroll_to(tm, VK_PRIOR, |t| t.view_offset == t.scrollback)?;
    let key_ok = top.top_line_hash == h(&oldest.to_string());
    let (_, _) = scroll_to(tm, VK_NEXT, |t| t.view_offset == 0)?;
    // ホイール：本体の上で一度に最後まで
    let lines = u64::from(input::wheel_scroll_lines().max(1));
    let notches = (t.scrollback / lines + 2) as i32;
    let (x, y) = tm.cell_screen(&t, 2, 10)?;
    tm.ed().fg()?;
    wheel_many(x, y, notches);
    let top2 = tm.wait_t("the wheel reaches the top", WAIT_MS, |t| {
        t.view_offset == t.scrollback
    })?;
    let wheel_ok = top2.top_line_hash == top.top_line_hash;
    // 新しい出力の間も表示位置が内容と一緒に止まる：少し下へ戻してから ping の出力を待つ
    wheel_many(x, y, -notches);
    tm.wait_t("back to the bottom", WAIT_MS, |t| t.view_offset == 0)?;
    tm.run("ping -n 4 127.0.0.1")?;
    sleep(Duration::from_millis(300));
    input::wheel(x, y, 30);
    let held = tm.wait_t("scrolled back", WAIT_MS, |t| t.view_offset > 0)?;
    sleep(Duration::from_millis(2500));
    let after = tm.t()?;
    let stays = after.top_line_hash == held.top_line_hash && after.view_offset >= held.view_offset;
    input::wheel(x, y, -60);
    tm.wait_prompt(&tm.home, 10_000)?;
    let d = format!(
        "scrollback {} (want {SCROLLBACK}), oldest {oldest}, Shift+PageUp x{presses} top ok {key_ok}, wheel top ok {wheel_ok}, view stays on new output {stays} (offset {}->{})",
        t.scrollback, held.view_offset, after.view_offset
    );
    if t.scrollback == SCROLLBACK && key_ok && wheel_ok && stays {
        Ok(d)
    } else {
        Err(d)
    }
}

/// ホイールを `notches` ノッチ（1 回の入力は ±200 ノッチまで：`WM_MOUSEWHEEL` の量は 16 ビット）
fn wheel_many(x: i32, y: i32, notches: i32) {
    let mut left = notches;
    while left != 0 {
        let n = left.clamp(-200, 200);
        input::wheel(x, y, n);
        left -= n;
    }
}

fn double_click(x: i32, y: i32) {
    // SAFETY: 引数のない取得
    let wait = u64::from(unsafe { GetDoubleClickTime() });
    sleep(Duration::from_millis(wait + 100));
    input::mouse_move(x, y);
    input::click(x, y, Button::Left);
    sleep(Duration::from_millis(40));
    input::click(x, y, Button::Left);
}

fn e253(tm: &Term) -> R {
    let _restore = ClipRestore::save();
    tm.run("cls")?;
    tm.wait_prompt(&tm.home, WAIT_MS)?;
    let t = tm.run_expect("echo abc def", "abc def", WAIT_MS)?;
    let row = row_of(&t, "abc def").ok_or("abc def row missing")?;
    let (x0, y0) = tm.cell_screen(&t, row, 0)?;
    let (x1, y1) = tm.cell_screen(&t, row, 6)?;
    tm.ed().fg()?;
    input::drag(x0, y0, x1, y1, 8);
    sleep(Duration::from_millis(150));
    clip::clip_set_text("-");
    input::chord(Mods::CTRL_SHIFT, VK_C);
    sleep(Duration::from_millis(300));
    let drag = clip::clip_get_text();
    let (dx, dy) = tm.cell_screen(&t, row, 1)?;
    double_click(dx, dy);
    sleep(Duration::from_millis(150));
    input::chord(Mods::CTRL_SHIFT, VK_C);
    sleep(Duration::from_millis(300));
    let word = clip::clip_get_text();
    // 選択を外す（クリック）
    tm.click_body(t.cursor.0 as usize, t.cursor.1 as usize)?;
    let d = format!(
        "drag copy {}, double-click copy {}",
        drag.as_deref() == Some("abc def"),
        word.as_deref() == Some("abc")
    );
    if drag.as_deref() == Some("abc def") && word.as_deref() == Some("abc") {
        Ok(d)
    } else {
        Err(format!(
            "{d} (got {} / {})",
            drag.as_deref().map_or("none".into(), crate::e2e_ctx::brief),
            word.as_deref().map_or("none".into(), crate::e2e_ctx::brief)
        ))
    }
}

fn e254(tm: &Term) -> R {
    let _restore = ClipRestore::save();
    clip::clip_set_text("echo test");
    tm.ed().fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_V);
    sleep(Duration::from_millis(200));
    input::tap(VK_RETURN);
    let home = tm.home.clone();
    let t = tm.wait_t("test row and the prompt", WAIT_MS, move |t| {
        t.row_hash.contains(&h("test")) && at_prompt(t, &home)
    })?;
    Ok(format!("test at row {:?}", row_of(&t, "test")))
}

fn e255(tm: &Term) -> R {
    // ウィンドウの幅を 160 物理ピクセル狭める
    let rc = {
        let mut r = windows::Win32::Foundation::RECT::default();
        // SAFETY: IDE のウィンドウ
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(tm.ed().ide.hwnd, &mut r) }
            .map_err(|e| format!("GetWindowRect: {e}"))?;
        r
    };
    let before = tm.t()?;
    // SAFETY: IDE のウィンドウの大きさだけ変える
    unsafe {
        SetWindowPos(
            tm.ed().ide.hwnd,
            None,
            0,
            0,
            rc.right - rc.left - 160,
            rc.bottom - rc.top,
            SWP_NOMOVE | SWP_NOZORDER,
        )
    }
    .map_err(|e| format!("SetWindowPos: {e}"))?;
    let t = tm.wait_t("cols change", WAIT_MS, |t| t.cols != before.cols)?;
    let want = expected_cols(t.body[2], t.cell.0);
    tm.run("mode con")?;
    let cands = mode_con_rows(t.cols);
    let home = tm.home.clone();
    let r = tm.wait_t("mode con shows the columns", WAIT_MS, move |t| {
        t.row_hash.iter().any(|x| cands.contains(x)) && at_prompt(t, &home)
    });
    // 元の大きさに戻す
    // SAFETY: 同上
    let _ = unsafe {
        SetWindowPos(
            tm.ed().ide.hwnd,
            None,
            0,
            0,
            rc.right - rc.left,
            rc.bottom - rc.top,
            SWP_NOMOVE | SWP_NOZORDER,
        )
    };
    let shown = r.is_ok();
    let d = format!(
        "cols {}->{}, expected from body {:.1} dip / cell {:.3} = {want}, mode con shows probe cols {shown}",
        before.cols, t.cols, t.body[2], t.cell.0
    );
    if shown && t.cols == want {
        tm.wait_t("cols restored", WAIT_MS, |x| x.cols == before.cols)?;
        Ok(d)
    } else {
        Err(d)
    }
}

fn e256(tm: &Term) -> R {
    let pid = tm.t()?.shell_pid;
    tm.toggle()?;
    let hid = tm.wait_t("hidden", WAIT_MS, |t| !t.panel_visible)?;
    tm.toggle()?;
    let shown = tm.wait_t("shown", WAIT_MS, |t| t.panel_visible)?;
    let home = tm.home.clone();
    tm.run_expect("echo back", "back", WAIT_MS)?;
    let d = format!(
        "pid {pid} hidden {} shown {}, state {}, at prompt {}",
        hid.shell_pid,
        shown.shell_pid,
        shown.state,
        at_prompt(&tm.t()?, &home)
    );
    if hid.shell_pid == pid && shown.shell_pid == pid && hid.state == "running" {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e257(tm: &Term) -> R {
    if !has_japanese_ime() {
        return Err("no Japanese IME installed (E257 needs one)".into());
    }
    let mut g = ImeGuard::new(tm.ed().ide.hwnd);
    tm.ed().fg()?;
    input::type_text("echo ");
    sleep(Duration::from_millis(200));
    if !g.turn_on() {
        return Err("could not turn the IME on (WM_APP+0x52)".into());
    }
    sleep(Duration::from_millis(200));
    type_romaji("a");
    let composing = tm.ed().wait("composing", WAIT_MS, |f| f.ime.composing);
    let (s, sc) = tm.snap("E257a")?;
    let t = tm.t()?;
    // 変換中の文字はカーソルのセルの位置に描かれ、下線がある
    let (x0, y0, x1, y1) = cell_box(&t, sc, t.cursor.0 as usize, t.cursor.1 as usize, 2);
    let ink = s.count_near(x0, y0, x1, y1, LIGHT.fg, INK_TOL);
    input::tap(VK_RETURN); // 確定
    sleep(Duration::from_millis(200));
    g.restore();
    sleep(Duration::from_millis(100));
    input::tap(VK_RETURN); // 実行
    let home = tm.home.clone();
    let r = tm.wait_t("あ is echoed", WAIT_MS, move |t| {
        t.row_hash.contains(&h("あ")) && at_prompt(t, &home)
    });
    let d = format!(
        "composing {}, ink at the cursor cell {ink}, echoed {}",
        composing.is_ok(),
        r.is_ok()
    );
    if composing.is_ok() && ink >= 3 && r.is_ok() {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e263(tm: &Term) -> R {
    tm.run("ping -n 60 127.0.0.1")?;
    let t0 = Instant::now();
    let mut pinging = false;
    while t0.elapsed() < Duration::from_secs(5) {
        if count_named(&tm.descendants(), "PING.EXE") == 1 {
            pinging = true;
            break;
        }
        sleep(Duration::from_millis(50));
    }
    sleep(Duration::from_millis(1200));
    tm.ed().fg()?;
    input::chord(Mods::CTRL, VK_C);
    let back = tm.wait_prompt(&tm.home, WAIT_MS);
    let gone = count_named(&tm.descendants(), "PING.EXE") == 0;
    // 止まらなかったら後のステップのために ping を終わらせる
    for (pid, name) in tm.descendants() {
        if name.eq_ignore_ascii_case("PING.EXE") {
            let _ = kill_pid(pid);
        }
    }
    if back.is_err() {
        let _ = tm.wait_prompt(&tm.home, WAIT_MS);
    }
    let before = tm.t()?;
    tm.ed().fg()?;
    input::tap(VK_F6);
    sleep(Duration::from_millis(400));
    let after = tm.t()?;
    let unchanged = after.row_hash == before.row_hash && after.cursor == before.cursor;
    // フォーカスを戻す
    tm.click_body(0, 0)?;
    let d = format!(
        "ping started {pinging}, back at prompt {}, ping gone {gone}, F6 moved focus {}, terminal unchanged {unchanged}",
        back.is_ok(),
        !after.focused
    );
    if pinging && back.is_ok() && gone && !after.focused && unchanged {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e258(tm: &Term) -> R {
    // `exit` は直前の ERRORLEVEL で終わる（E263 の Ctrl+C の後は 0xC000013A）。0 にそろえてから
    tm.run("cmd /c exit 0")?;
    tm.wait_prompt(&tm.home, WAIT_MS)?;
    let t0 = Instant::now();
    tm.run("exit")?;
    let t = tm.wait_t("exited within 1 s", 1000, |t| t.state == "exited")?;
    let ms = t0.elapsed().as_millis();
    let notice = h("[プロセスは終了しました（終了コード 0）]");
    let last = t.row_hash.iter().rposition(|&x| x != h(""));
    let last_ok = last.is_some_and(|i| t.row_hash[i] == notice);
    let kept = t
        .row_hash
        .contains(&h(&format!("{}exit", prompt(&tm.home))));
    // 019：前面のタブが「終了済み」で、タブは残っている（自動では閉じない：A-003）
    let tab_exited = t
        .tabs
        .iter()
        .any(|x| x.number == t.active_number && x.state == "exited");
    let ed = tm.editor_types()?;
    // Ctrl+S（開いている準備ファイル）で保存できる
    input::chord(Mods::CTRL, VK_S);
    let saved = tm.ed().wait("saved", WAIT_MS, |f| {
        f.active_tab().is_some_and(|t| !t.dirty) && f.dialog.is_none()
    });
    let d = format!(
        "exited after {ms} ms (code {:?}), header [終了済み] {}, tab {} exited {tab_exited}, last row is I-301 {last_ok}, output kept {kept}, {ed}, Ctrl+S {}",
        t.exit_code,
        t.header_exited,
        tabs_brief(&t),
        saved.is_ok()
    );
    if t.exit_code == Some(0) && t.header_exited && tab_exited && last_ok && kept && saved.is_ok() {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e259(tm: &Term) -> R {
    // 019：終了済み（E258）からの開き直しは無い。［新しいターミナル(N)］で別のタブが 1 つ加わる
    let n0 = tm.t()?.tabs.len();
    tm.menu(VK_N)?;
    let t = tm.wait_prompt(&tm.home, WAIT_MS)?;
    let t0 = Instant::now();
    kill_pid(t.shell_pid)?;
    let x = tm.wait_t("exited within 1 s", 1000, |t| t.state == "exited")?;
    let ms = t0.elapsed().as_millis();
    let ed = tm.editor_types()?;
    let d = format!(
        "tabs {n0} -> {}, exited after {ms} ms, code {:?}, {ed}",
        x.tabs.len(),
        x.exit_code
    );
    if x.exit_code == Some(1) && x.tabs.len() == n0 + 1 {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e260(tm: &Term) -> R {
    // 019：終了済みのタブは残り、新しいタブが加わる（古い出力は新しいタブに無く、古いタブの状態は exited のまま）
    let old = tm.t()?;
    tm.menu(VK_N)?;
    let t = tm.wait_prompt(&tm.home, WAIT_MS)?;
    let stale = t
        .row_hash
        .iter()
        .any(|&x| x == h("[プロセスは終了しました（終了コード 1）]"));
    let kept = t
        .tabs
        .iter()
        .any(|x| x.shell_pid == old.shell_pid && x.state == "exited");
    let d = format!(
        "pid {} -> {}, tabs {} -> {}, old tab kept as exited {kept}, old output present in the new tab {stale}",
        old.shell_pid,
        t.shell_pid,
        old.tabs.len(),
        t.tabs.len()
    );
    if t.shell_pid != old.shell_pid
        && t.shell_pid != 0
        && !stale
        && kept
        && t.tabs.len() == old.tabs.len() + 1
    {
        Ok(d)
    } else {
        Err(d)
    }
}

pub(crate) fn wait_gone(rec: &[(u32, String)], from: Instant) -> Vec<String> {
    let end = from + Duration::from_millis(ORPHAN_MS);
    loop {
        let alive = still_alive(rec);
        if alive.is_empty() || Instant::now() >= end {
            return alive;
        }
        sleep(Duration::from_millis(100));
    }
}

fn e261(tm: &Term) -> R {
    // 019：E258〜E260 で終了済みのタブと新しいタブが残っている。閉じても最後の 1 つではパネルが隠れないので、
    // 先にすべて閉じて、並びが空の状態（パネル非表示）から始める（前のステップの状態に頼らない）
    tm.close_all()?;
    // (a) 何もしていないシェル：確認なし
    tm.ensure_open()?;
    let rec = tm.descendants();
    tm.menu(VK_C)?;
    let t0 = Instant::now();
    let hidden = tm.wait_t("closed without asking", WAIT_MS, |t| !t.panel_visible)?;
    let asked_a = tm.ed().full()?.dialog;
    let left_a = wait_gone(&rec, t0);
    // (b) ping の実行中：C-009 → キャンセル → もう一度 → 閉じる(C)
    tm.ensure_open()?;
    tm.run("ping -n 60 127.0.0.1")?;
    sleep(Duration::from_millis(1500));
    let rec = tm.descendants();
    let pinging = count_named(&rec, "PING.EXE") == 1;
    tm.menu(VK_C)?;
    tm.ed().wait("C-009", WAIT_MS, |f| f.dialog_is("C-009"))?;
    sleep(Duration::from_millis(150));
    Answer::Esc.send(&tm.ed().ide);
    tm.ed()
        .wait("C-009 closed", WAIT_MS, |f| f.dialog.is_none())?;
    let still = count_named(&tm.descendants(), "PING.EXE") == 1;
    tm.menu(VK_C)?;
    tm.ed()
        .wait("C-009 again", WAIT_MS, |f| f.dialog_is("C-009"))?;
    sleep(Duration::from_millis(150));
    Answer::Alt(VK_C).send(&tm.ed().ide);
    let t0 = Instant::now();
    tm.ed()
        .wait("C-009 closed after Close", WAIT_MS, |f| f.dialog.is_none())?;
    let p0 = Instant::now();
    let _ = tm.ed().full()?;
    let probe_ms = p0.elapsed().as_secs_f64() * 1000.0;
    let left_b = wait_gone(&rec, t0);
    let d = format!(
        "(a) hidden {} dialog {asked_a:?} left {left_a:?}; (b) ping {pinging}, after cancel still running {still}, left {left_b:?}, probe {probe_ms:.1} ms",
        !hidden.panel_visible
    );
    if asked_a.is_none()
        && left_a.is_empty()
        && pinging
        && still
        && left_b.is_empty()
        && probe_ms <= 50.0
    {
        Ok(d)
    } else {
        Err(d)
    }
}

fn e262(tm: &Term) -> R {
    // パネルは隠れていて、シェルは閉じた状態（E261 の後）
    // SAFETY: 値だけのメッセージ
    unsafe { PostMessageW(Some(tm.ed().ide.hwnd), WM_PERF_TERM, WPARAM(1), LPARAM(0)) }
        .map_err(|e| format!("PostMessage(WM_APP+0x55): {e}"))?;
    sleep(Duration::from_millis(100));
    tm.toggle()?;
    let f = tm.ed().wait("E-301", WAIT_MS, |f| f.dialog_is("E-301"))?;
    let hidden = f.terminal.as_ref().is_none_or(|t| !t.panel_visible);
    let kids = tm.descendants();
    let th = thread_counts(tm.ed().ide.pid).ok_or("thread snapshot failed")?;
    sleep(Duration::from_millis(150));
    Answer::Enter.send(&tm.ed().ide);
    tm.ed()
        .wait("E-301 closed", WAIT_MS, |f| f.dialog.is_none())?;
    let ed = tm.editor_types()?;
    // もう一度：正常に起動する
    tm.toggle()?;
    let ok = tm.wait_prompt(&tm.home, WAIT_MS);
    let d = format!(
        "panel hidden {hidden}, descendants {}, terminal threads {} (app {}), {ed}, restart ok {}",
        kids.len(),
        th.pty,
        th.app,
        ok.is_ok()
    );
    if hidden && kids.is_empty() && th.pty == 0 && ok.is_ok() {
        Ok(d)
    } else {
        Err(d)
    }
}

// ---------------------------------------------------------------------------------------------
// 単位 B・C（別の IDE）

fn e246(exe: &Path, shots: Option<&Path>, tc: &Path, ws: &Path) -> R {
    let ws_s = ws.to_string_lossy().into_owned();
    let env = [
        (THEME_ENV, "light"),
        (WORKSPACE_ENV, ws_s.as_str()),
        ("PROMPT", "$P$G"),
    ];
    let ed = Ed::launch_bare(exe, shots, &env)?;
    let tm = Term {
        ed,
        tc: tc.to_path_buf(),
        home: ws_s.clone(),
    };
    let r = (|| {
        tm.ed()
            .wait("the workspace is open", 10_000, |f| f.tree.is_some())?;
        tm.toggle()?;
        tm.wait_prompt(&ws_s, WAIT_MS)?;
        let t = tm.run_expect("cd", &ws_s, WAIT_MS)?;
        Ok(format!(
            "cd printed the workspace (row {:?})",
            row_of(&t, &ws_s)
        ))
    })();
    tm.ed.finish();
    r
}

fn e264(exe: &Path, shots: Option<&Path>, tc: &Path, home: &str) -> R {
    let env = [(THEME_ENV, "light"), ("PROMPT", "$P$G")];
    let ed = Ed::launch_bare(exe, shots, &env)?;
    let tm = Term {
        ed,
        tc: tc.to_path_buf(),
        home: home.to_owned(),
    };
    tm.toggle()?;
    tm.wait_prompt(home, WAIT_MS)?;
    tm.run(&tm.tc_cmd("ignore-close"))?;
    tm.wait_t("READY", WAIT_MS, |t| t.row_hash.contains(&h("READY")))?;
    let rec = tm.descendants();
    let names: Vec<&str> = rec.iter().map(|(_, n)| n.as_str()).collect();
    tm.ed().fg()?;
    input::chord(Mods::ALT, VK_F4);
    // 単位 #14：コマンドの実行中は C-002 が出る。［終了する(E)］で確定した時点から数える
    tm.ed().wait("C-002 on exit", WAIT_MS, |f| {
        f.dialog.as_deref() == Some("C-002")
    })?;
    let t0 = Instant::now();
    crate::dialog::Answer::Alt(VK_E).send(&tm.ed().ide);
    let exited = tm.ed().ide.wait_exit(ORPHAN_MS as u32);
    let exit_ms = t0.elapsed().as_millis();
    let left = wait_gone(&rec, t0);
    let d = format!(
        "descendants before {names:?}, IDE exited {exited} after {exit_ms} ms, left after 4 s {left:?}"
    );
    drop(tm);
    if exited && left.is_empty() && rec.len() >= 2 {
        Ok(d)
    } else {
        Err(d)
    }
}

// ---------------------------------------------------------------------------------------------
// 実行

fn mk(id: &'static str, r: R) -> Step {
    Step {
        id,
        pass: r.is_ok(),
        detail: match r {
            Ok(d) | Err(d) => d,
        },
    }
}

/// `termchild` を呼ぶ実行ファイルを一時フォルダへ写す
pub(crate) fn prepare_tc() -> Result<(PathBuf, PathBuf), String> {
    let dir = std::env::temp_dir().join(format!("ulide-term-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let me = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let tc = dir.join("tc.exe");
    std::fs::copy(&me, &tc).map_err(|e| format!("copy {}: {e}", tc.display()))?;
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).map_err(|e| format!("{}: {e}", ws.display()))?;
    std::fs::write(ws.join("a.txt"), "a\n").map_err(|e| format!("ws: {e}"))?;
    Ok((tc, ws))
}

pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "USERPROFILE is not set".to_string())?;
    let (tc, ws) = prepare_tc()?;
    let mut out = Vec::new();

    // A：同じ IDE で E243〜E263（E246・E264 は別の IDE）
    match Ed::launch_env(exe, shots, &[(THEME_ENV, "light"), ("PROMPT", "$P$G")]) {
        Ok(mut ed) => {
            ed.theme = &LIGHT;
            // E258 の Ctrl+S 用に準備ファイルを開く
            let opened = ed.open("empty.txt");
            let tm = Term {
                ed,
                tc: tc.clone(),
                home: home.clone(),
            };
            type F = fn(&Term) -> R;
            let steps: [(&'static str, F); 20] = [
                ("E243", e243),
                ("E244", e244),
                ("E245", e245),
                ("E247", e247),
                ("E248", e248),
                ("E249", e249),
                ("E250", e250),
                ("E251", e251),
                ("E252", e252),
                ("E253", e253),
                ("E254", e254),
                ("E255", e255),
                ("E256", e256),
                ("E257", e257),
                ("E263", e263),
                ("E258", e258),
                ("E259", e259),
                ("E260", e260),
                ("E261", e261),
                ("E262", e262),
            ];
            for (id, f) in steps {
                tm.ed.recover();
                // E243 と E258 以降は状態を引き継ぐ。それ以外は Running・表示・フォーカスを整える
                let prep = match id {
                    "E243" | "E244" | "E258" | "E259" | "E260" | "E261" | "E262" => Ok(()),
                    _ => tm.ensure_open().map(|_| ()),
                };
                let r = match (id, &opened) {
                    ("E258", Err(e)) => Err(format!("empty.txt was not opened: {e}")),
                    _ => prep.and_then(|()| f(&tm)),
                };
                let st = mk(id, r);
                eprintln!(
                    "[terminal] {} {} {}",
                    st.id,
                    if st.pass { "PASS" } else { "FAIL" },
                    st.detail
                );
                out.push(st);
            }
            tm.ed.finish();
        }
        Err(e) => {
            for id in STEP_IDS.iter().filter(|i| !matches!(**i, "E246" | "E264")) {
                out.push(mk(id, Err(format!("not run: {e}"))));
            }
        }
    }
    // B：ワークスペース
    out.push(mk("E246", e246(exe, shots, &tc, &ws)));
    // C：IDE の終了で子が残らない
    out.push(mk("E264", e264(exe, shots, &tc, &home)));
    for st in &out[out.len() - 2..] {
        eprintln!(
            "[terminal] {} {} {}",
            st.id,
            if st.pass { "PASS" } else { "FAIL" },
            st.detail
        );
    }
    out.sort_by_key(|s| s.id);
    let _ = std::fs::remove_dir_all(tc.parent().unwrap_or(Path::new(".")));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xterm_table() {
        assert_eq!(xterm256(196), 0xFF0000);
        assert_eq!(xterm256(46), 0x00FF00);
        assert_eq!(xterm256(21), 0x0000FF);
        assert_eq!(xterm256(226), 0xFFFF00);
        assert_eq!(xterm256(201), 0xFF00FF);
        assert_eq!(xterm256(244), 0x808080);
        assert_eq!(xterm256(16), 0x000000);
        assert_eq!(xterm256(17), 0x00005F);
        assert_eq!(xterm256(1), ANSI_LIGHT[1]);
    }

    #[test]
    fn swatch_colors() {
        assert_eq!(swatch_color("31"), Some((true, ANSI_LIGHT[1])));
        assert_eq!(swatch_color("97"), Some((true, ANSI_LIGHT[15])));
        assert_eq!(swatch_color("40"), Some((false, ANSI_LIGHT[0])));
        assert_eq!(swatch_color("107"), Some((false, ANSI_LIGHT[15])));
        assert_eq!(swatch_color("38;5;196"), Some((true, 0xFF0000)));
        assert_eq!(swatch_color("48;2;255;128;0"), Some((false, 0xFF8000)));
        assert_eq!(swatch_color("1"), None);
        assert_eq!(swatch_color("x"), None);
        // termchild の全見本が（太字・下線・反転を除いて）判定できる
        for l in termchild::colors_lines() {
            for s in l.spans {
                assert!(
                    swatch_color(&s.sgr).is_some() || ["1", "4", "7"].contains(&s.sgr.as_str()),
                    "{}",
                    s.sgr
                );
            }
        }
    }

    #[test]
    fn mode_con_and_cols() {
        assert!(mode_con_rows(117).contains(&h("    Columns:        117")));
        assert!(mode_con_rows(117).contains(&h("    桁数:           117")));
        assert_eq!(expected_cols(956.0, 8.0), 118);
        assert_eq!(expected_cols(170.0, 8.0), 20);
        assert_eq!(expected_cols(100.0, 0.0), 0);
    }

    #[test]
    fn prompt_detection() {
        let t = TermInfo {
            state: "running".into(),
            cursor: (2, 4),
            row_hash: vec![h("x"), h(""), h("C:\\>")],
            ..TermInfo::default()
        };
        assert!(at_prompt(&t, "C:\\"));
        assert!(!at_prompt(&t, "D:\\"));
        assert_eq!(row_of(&t, "x  "), Some(0));
        assert_eq!(STEP_IDS.len(), 22);
    }
}
