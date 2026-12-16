//! `ulide-perf e2e --only watch`：E184〜E208（specs/010-external-change/contracts/perf-cli.md §2）。
//! ファイルシステムの外部変更を実アプリで検証する。
//!
//! 準備は `fixtures::WatchFixture`（実行ごとの `xw-<乱数>` と、ワークスペースの外の `outside\o1..o10`）。外部の変更は道具が
//! `std::fs` で行う（書き込み → 閉じる。メモ帳の保存と同じ操作）。その直後の QPC を起点にして、probe を 20 ms ごとに読み、
//! 条件が最初に成り立った時刻で「2 秒以内」を判定する（A-017）。判定は probe（`tabs`・`conflict_bar`・`watch`・`tree`・
//! `quick_open`・`dialog`・`notice`・`hash`・`cursor`）、ディスクのハッシュ、画素。パス・名前・内容は出力しない（原則 V）。
//!
//! 実行の単位（IDE の起動）：
//!   A：起動直後（E184）　B：ツリーと名前一覧（E185〜E189）　C：タブ・競合・削除・除外・echo・2 つ目のウィンドウ・overflow
//!   （E190〜E207）　D：`ULIDE_PERF_WATCH_FAIL=1`（E208）。B・C・D は新しい `xw` を作り直す。

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::capture::{LIGHT, Shot, TOL};
use crate::dialog::{self, Answer};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS};
use crate::e2e_ops::{
    close_qo, collapse_row, create_item, disk_kids, expand_row, focus_editor, focus_tree,
    kid_names, open_qo, recycle_item, rename_item, select_row, shoot, tab_px, thread_counts,
    tree_order, wait_idle,
};
use crate::e2e_ops::{diff_px, ink_px};
use crate::e2e_tree::{THEME_ENV, WORKSPACE_ENV};
use crate::fixtures::WatchFixture;
use crate::input::{self, Button, Mods};
use crate::probe::{ConflictBarInfo, Full, ProbeWindow, QuickOpenInfo, WatchInfo, fnv1a};
use crate::proc::{self, Ide};
use crate::recyclebin::{self, RecycleGuard};

/// この単位のステップ（25 個）
pub const STEP_IDS: [&str; 25] = [
    "E184", "E185", "E186", "E187", "E188", "E189", "E190", "E191", "E192", "E193", "E194", "E195",
    "E196", "E197", "E198", "E199", "E200", "E201", "E202", "E203", "E204", "E205", "E206", "E207",
    "E208",
];

/// A：起動直後
pub const GROUP_A: [&str; 1] = ["E184"];
/// B：ツリーと名前一覧
pub const GROUP_B: [&str; 5] = ["E185", "E186", "E187", "E188", "E189"];
/// C：タブ・競合・削除・除外・echo・2 つ目のウィンドウ・overflow
pub const GROUP_C: [&str; 18] = [
    "E190", "E191", "E192", "E193", "E194", "E195", "E196", "E197", "E198", "E199", "E200", "E201",
    "E202", "E203", "E204", "E205", "E206", "E207",
];
/// D：`ULIDE_PERF_WATCH_FAIL=1`
pub const GROUP_D: [&str; 1] = ["E208"];

/// 「2 秒以内」
const LIMIT_MS: u64 = 2000;
/// overflow の後の「5 秒以内」
const OVERFLOW_MS: u64 = 5000;
/// probe を読む間隔
const POLL_MS: u64 = 20;
/// `WM_APP + 0x53`（wParam 1＝次のまとまりを overflow にする。crates/platform-win32/src/perf.rs の `WM_FORCE_WATCH_OVERFLOW`）
const WM_FORCE_WATCH_OVERFLOW: u32 = 0x8000 + 0x53;
/// 監視を常に失敗させる環境変数（M-54、R-16）
const WATCH_FAIL_ENV: &str = "ULIDE_PERF_WATCH_FAIL";
/// 監視・一覧から除く名前（`;` 区切り。M-54）。E204 の `target` を除外対象にする
const EXCLUDES_ENV: &str = "ULIDE_PERF_EXCLUDES";
/// 監視を作らない環境変数（M-54、R-16）
const WATCH_OFF_ENV: &str = "ULIDE_PERF_WATCH_OFF";
/// ライトテーマの `conflict_bar_bg`・`warning`（crates/ui/src/theme.rs と同じ値）
const BAR_BG_LIGHT: u32 = 0xFFF4CE;
const WARNING_LIGHT: u32 = 0x9D5D00;
/// タブの `[ディスク上に無し]` の画素の下限（E170 と同じ判定）
const MISSING_INK_MIN: usize = 40;
const MISSING_DIFF_MIN: usize = 30;
/// 2 MB 級の読み込みを待つ上限
const BIG_MS: u64 = 15_000;

// ---------------------------------------------------------------------------------------------
// 純粋な判定・内容（単体テストの対象）

/// `n` 行の内容（各行は 5 文字以上）。`tag` で内容を変える。`trailing` が false なら最後の改行を付けない
pub fn numbered_lines(tag: &str, n: usize, trailing: bool) -> String {
    let mut s = (1..=n)
        .map(|i| format!("{tag} line {i:03} outside edit"))
        .collect::<Vec<_>>()
        .join("\n");
    if trailing {
        s.push('\n');
    }
    s
}

/// UTF-8 でない内容（E-101：不正な並び）
pub fn invalid_utf8() -> Vec<u8> {
    let mut v = b"bad ".to_vec();
    v.extend_from_slice(&[0xC3, 0x28, 0xFF, 0xFE, 0xA0, 0xA1]);
    v
}

/// W-201 が「出た」回数（出ていない状態から出た状態へ変わった回数）
#[derive(Debug, Default)]
struct Edge {
    prev: bool,
    n: usize,
}

impl Edge {
    fn feed(&mut self, on: bool) {
        if on && !self.prev {
            self.n += 1;
        }
        self.prev = on;
    }
}

/// E205：probe を 20 ms ごとに読んで、起きてはいけないことを数える
#[derive(Debug, Default, PartialEq, Eq)]
struct Mon {
    probes: usize,
    /// `.tmp-` を含む行
    temp_rows: usize,
    /// 競合のタブ
    conflicts: usize,
    /// I-001 の通知
    i001: usize,
    /// （名前、深さ）が同じ行
    dup_rows: usize,
}

impl Mon {
    fn see(&mut self, f: &Full) {
        self.probes += 1;
        if let Some(t) = &f.tree {
            for (i, r) in t.rows.iter().enumerate() {
                self.temp_rows += usize::from(r.name.contains(".tmp-"));
                self.dup_rows += usize::from(
                    t.rows[..i]
                        .iter()
                        .any(|o| o.name == r.name && o.depth == r.depth),
                );
            }
        }
        self.conflicts += f.tab_ops.iter().filter(|t| t.conflict).count();
        self.i001 += usize::from(f.notice.as_deref() == Some("I-001"));
    }

    fn clean(&self) -> bool {
        self.temp_rows == 0 && self.conflicts == 0 && self.i001 == 0 && self.dup_rows == 0
    }

    fn brief(&self) -> String {
        format!(
            "{} probes: {} .tmp- rows, {} conflict tabs, {} I-001, {} duplicate rows",
            self.probes, self.temp_rows, self.conflicts, self.i001, self.dup_rows
        )
    }
}

/// 競合のバーの画素（SCR-010）：2 つのボタンの間が `conflict_bar_bg`、左端に `warning` の縦の帯（幅 3 DIP）
fn bar_pixels(shot: &Shot, bar: &ConflictBarInfo, sc: f64) -> Result<String, String> {
    if !bar.visible {
        return Err("the probe says the bar is not visible".into());
    }
    let (kx, ky, kw, kh) = bar.keep;
    let rx = bar.reload.0;
    let (x0, x1) = (kx + kw + 1, rx - 1);
    if x1 <= x0 || kh <= 0 {
        return Err(format!("the bar buttons overlap or are empty: {bar:?}"));
    }
    let area = ((x1 - x0) * kh) as usize;
    let bg = shot.count_near(x0, ky, x1, ky + kh, BAR_BG_LIGHT, TOL);
    let run = (2.0 * sc).round().max(2.0) as i32;
    let edge = shot.scan_run(ky + kh / 2, 0, WARNING_LIGHT, TOL, run);
    match edge {
        Some(x) if x < kx && bg * 2 >= area => Ok(format!(
            "bar pixels: conflict_bar_bg {bg}/{area} px between the buttons, warning edge at x={x}"
        )),
        _ => Err(format!(
            "bar pixels: conflict_bar_bg {bg}/{area} px between the buttons (need half), warning edge {edge:?} (left of x={kx})"
        )),
    }
}

// ---------------------------------------------------------------------------------------------
// 外部の変更・ディスク

/// 道具の外部の変更：書き込み → 閉じる。その直後の QPC（A-017）
fn tool_write(path: &Path, text: &str) -> Result<i64, String> {
    tool_write_bytes(path, text.as_bytes())
}

fn tool_write_bytes(path: &Path, bytes: &[u8]) -> Result<i64, String> {
    fs::write(path, bytes).map_err(|e| format!("tool write: {e}"))?;
    Ok(proc::qpc())
}

fn disk_hash(path: &Path) -> Result<u64, String> {
    fs::read(path)
        .map(|b| fnv1a(&b))
        .map_err(|e| format!("reading the disk: {e}"))
}

fn text_hash(s: &str) -> u64 {
    fnv1a(s.as_bytes())
}

// ---------------------------------------------------------------------------------------------
// probe の読み取り・待ち

fn watch_of(f: &Full) -> Result<WatchInfo, String> {
    f.watch
        .ok_or_else(|| "the probe has no `watch`".to_string())
}

fn thash(f: &Full, name: &str) -> Option<u64> {
    f.tab_ops(name).and_then(|t| t.hash)
}

fn tconflict(f: &Full, name: &str) -> bool {
    f.tab_ops(name).is_some_and(|t| t.conflict)
}

fn tconfirm(f: &Full, name: &str) -> bool {
    f.tab_ops(name).is_some_and(|t| t.confirm_next)
}

fn tmissing(f: &Full, name: &str) -> bool {
    f.tab_missing(name) == Some(true)
}

fn tdirty(f: &Full, name: &str) -> bool {
    f.tab(name).is_some_and(|t| t.dirty)
}

fn bar_visible(f: &Full) -> bool {
    f.conflict_bar.is_some_and(|b| b.visible)
}

fn bar_busy(f: &Full) -> bool {
    f.conflict_bar.is_some_and(|b| b.busy)
}

fn notice_is(f: &Full, id: &str) -> bool {
    f.notice.as_deref() == Some(id)
}

/// 失敗の detail 用の要約（数と真偽だけ。パス・名前・内容は含めない）
fn wb(f: &Full) -> String {
    format!(
        "{} tab(s) [dirty {}, conflict {}, missing {}], doc hash {:016x} line {} col {}, bar {:?}, watch {:?}, dialog {:?}, notice {:?}",
        f.tabs.len(),
        f.tabs.iter().filter(|t| t.dirty).count(),
        f.tab_ops.iter().filter(|t| t.conflict).count(),
        f.tab_ops.iter().filter(|t| t.missing).count(),
        f.p.hash,
        f.p.line,
        f.p.col,
        f.conflict_bar,
        f.watch,
        f.dialog,
        f.notice
    )
}

/// `t0`（外部の変更の直後の QPC）から `limit_ms` 以内に `pred` が最初に成り立つまで、`gap_ms` ごとに `probe` を読む。
/// （成り立った時の probe、`t0` からの ms）
fn settle_with(
    probe: &dyn Fn() -> Result<Full, String>,
    t0: i64,
    limit_ms: u64,
    gap_ms: u64,
    what: &str,
    mut pred: impl FnMut(&Full) -> bool,
) -> Result<(Full, f64), String> {
    let mut last: Option<Full> = None;
    let mut misses = 0;
    loop {
        match probe() {
            Ok(f) => {
                let ms = proc::qpc_ms(t0, proc::qpc());
                if pred(&f) {
                    return Ok((f, ms));
                }
                last = Some(f);
            }
            Err(_) => misses += 1,
        }
        if proc::qpc_ms(t0, proc::qpc()) > limit_ms as f64 {
            return Err(format!(
                "{what}: not reached within {limit_ms} ms ({misses} probe misses; {})",
                last.map_or("probe did not answer".into(), |f| wb(&f))
            ));
        }
        sleep(Duration::from_millis(gap_ms));
    }
}

fn settle(
    ed: &Ed,
    t0: i64,
    limit_ms: u64,
    what: &str,
    pred: impl FnMut(&Full) -> bool,
) -> Result<(Full, f64), String> {
    settle_with(&|| ed.full(), t0, limit_ms, POLL_MS, what, pred)
}

/// 今から `ms` 以内に `pred` が成り立つまで待つ
fn wait_f(ed: &Ed, ms: u64, what: &str, pred: impl FnMut(&Full) -> bool) -> Result<Full, String> {
    settle(ed, proc::qpc(), ms, what, pred).map(|r| r.0)
}

/// `ms` の間、`pred` が一度も成り立たないこと（成り立ったら Err）。20 ms ごとに読み、`see` に全部の probe を渡す
fn hold(
    ed: &Ed,
    ms: u64,
    what: &str,
    mut see: impl FnMut(&Full),
    bad: impl Fn(&Full) -> bool,
) -> Result<Full, String> {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut last = None;
    loop {
        if let Ok(f) = ed.full() {
            see(&f);
            if bad(&f) {
                return Err(format!("{what}: it happened ({})", wb(&f)));
            }
            last = Some(f);
        }
        if Instant::now() >= end {
            return last.ok_or_else(|| "probe did not answer".to_string());
        }
        sleep(Duration::from_millis(POLL_MS));
    }
}

/// `watch.batches` が 300 ms 動かなくなるまで待つ（前の操作の通知が落ち着いた状態の値）
fn quiet(ed: &Ed) -> Result<WatchInfo, String> {
    let mut prev = watch_of(&ed.full()?)?;
    for _ in 0..40 {
        sleep(Duration::from_millis(300));
        let now = watch_of(&ed.full()?)?;
        if now.batches == prev.batches && now.dir_reloads == prev.dir_reloads {
            return Ok(now);
        }
        prev = now;
    }
    Err("the watcher did not become quiet".into())
}

// ---------------------------------------------------------------------------------------------
// 操作

/// ファイルを Ctrl+O で開き、そのタブがアクティブで読み込みが済むまで待つ
fn open_file(ed: &Ed, path: &Path, name: &str) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&ed.ide, path)?;
    wait_f(ed, WAIT_MS * 2, "the file opens", |f| {
        f.is_active(name) && !f.busy() && f.dialog.is_none()
    })
}

/// タブ `name` をアクティブにする
fn activate(ed: &Ed, name: &str) -> Result<Full, String> {
    let f = ed.full()?;
    if f.is_active(name) && !f.busy() {
        return Ok(f);
    }
    ed.fg()?;
    ed.click_tab_named(name, Button::Left)?;
    wait_f(ed, WAIT_MS, "the tab is activated", |f| {
        f.is_active(name) && !f.busy()
    })
}

/// タブ `name` をアクティブにして、エディタに `text` を入力する（内容が変わるまで待つ）
fn edit(ed: &Ed, name: &str, text: &str) -> Result<Full, String> {
    let before = activate(ed, name)?.p.hash;
    ed.fg()?;
    focus_editor(ed)?;
    input::type_text(text);
    wait_f(ed, WAIT_MS, "typing changes the document", |f| {
        f.is_active(name) && f.p.hash != before && tdirty(f, name)
    })
}

/// Ctrl+S → 保存が終わる（未保存でなく、読み書き中でなく、ダイアログなし）まで待つ。`mon` に全部の probe を渡す
fn save_wait(ed: &Ed, name: &str, mon: &mut Mon) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    wait_f(ed, WAIT_MS * 3, "the save finishes", |f| {
        mon.see(f);
        !tdirty(f, name) && !f.busy() && f.dialog.is_none()
    })
}

/// エディタにフォーカスを置いてキーを送る。Alt のキーの前に Esc を送る：TaskDialog への Alt+O の後は Alt の離しがメインの
/// ウィンドウに届いてメニューバーが選択状態になり、その間は Alt+K／Alt+R が効かない（Esc で解ける。エディタでは無害）
fn chord_ed(ed: &Ed, mods: Mods, vk: VIRTUAL_KEY) -> Result<(), String> {
    ed.fg()?;
    focus_editor(ed)?;
    if mods.alt {
        input::tap(VK_ESCAPE);
        pause(100);
    }
    input::chord(mods, vk);
    Ok(())
}

/// Alt+R を他のアプリがグローバルホットキーとして登録していないか（登録済みだと OS がキーを横取りして IDE に届かない。
/// 例：NVIDIA オーバーレイ）。登録を試みて、すぐ解除する
fn alt_r_is_free() -> bool {
    // SAFETY: ウィンドウなし（None）のホットキーを 1 つ登録して直ちに解除するだけ
    unsafe {
        let ok = RegisterHotKey(None, 0x2E2E, MOD_ALT | MOD_NOREPEAT, u32::from(VK_R.0)).is_ok();
        if ok {
            let _ = UnregisterHotKey(None, 0x2E2E);
        }
        ok
    }
}

/// 競合のバーの［ディスクから再読み込み］を選ぶ：Alt+R。他のアプリが Alt+R を横取りしている環境では、同じコマンドを
/// バーのボタンのクリックで出す（コマンドは同じ。キー割り当ては単体テスト K68〜K71 が確かめる）。選び方の説明
fn trigger_reload(ed: &Ed) -> Result<&'static str, String> {
    if alt_r_is_free() {
        chord_ed(ed, Mods::ALT, VK_R)?;
        return Ok("Alt+R");
    }
    let bar = ed.full()?.conflict_bar.ok_or("no conflict_bar")?;
    let (sx, sy) = ed.scr(
        bar.reload.0 + bar.reload.2 / 2,
        bar.reload.1 + bar.reload.3 / 2,
    )?;
    ed.fg()?;
    input::click(sx, sy, Button::Left);
    let _ = ed.dock();
    Ok(
        "the bar's reload button (Alt+R is held by another application's global hotkey on this machine)",
    )
}

/// 画面を取り込み直すために少し待つ（描画が落ち着くまで）
fn pause(ms: u64) {
    sleep(Duration::from_millis(ms));
}

/// 次のステップの前：名前検索・ダイアログ・ツリーの操作が残っていないようにして、マウスを避ける
fn reset(ed: &Ed) -> Result<(), String> {
    let f = ed.full()?;
    if f.quick_open.as_ref().is_some_and(|q| q.open) {
        input::tap(VK_ESCAPE);
        pause(250);
    }
    wait_idle(ed, "no tree operation in progress", 10_000)?;
    ed.dock()
}

/// 名前検索（Ctrl+P）を開いて `text` を入力し、結果が `pred` を満たすまで `ms` 待って閉じる。（満たした時の `quick_open`）
fn qo_query(
    ed: &Ed,
    text: &str,
    ms: u64,
    mut pred: impl FnMut(&QuickOpenInfo) -> bool,
) -> Result<QuickOpenInfo, String> {
    open_qo(ed)?;
    ed.fg()?;
    input::type_text(text);
    let n = text.chars().count() as u64;
    let r = wait_f(ed, ms, "the candidates", |f| {
        f.quick_open
            .as_ref()
            .is_some_and(|q| q.open && q.query_chars == n && q.status != "building" && pred(q))
    });
    let r = r.map(|f| f.quick_open.unwrap_or_default());
    close_qo(ed)?;
    r
}

// ---------------------------------------------------------------------------------------------
// 2 つ目のウィンドウ（T047）

/// 同じ exe を別の `ULIDE_PERF_READY` で起動する（2 つ目のウィンドウ）。`Ide` は `Drop` で必ず終了する。
/// probe は 1 つ目の `ProbeWindow`（メッセージ専用ウィンドウ）に `hwnd` を渡して読む
pub fn launch_second(exe: &Path) -> Result<Ide, String> {
    let ide = proc::launch_with_env(exe, &[(THEME_ENV, "light")])?;
    if ide.hwnd.0.is_null() {
        return Err("the second window was not found".into());
    }
    if !ProbeWindow::available(ide.hwnd) {
        return Err("the second window has no probe".into());
    }
    Ok(ide)
}

// ---------------------------------------------------------------------------------------------
// ステップの文脈

struct Cx {
    ws: PathBuf,
    outside: PathBuf,
    exe: PathBuf,
}

impl Cx {
    fn src(&self, name: &str) -> PathBuf {
        self.ws.join("src").join(name)
    }
}

macro_rules! run_steps {
    ($ed:ident, $cx:ident, $out:ident; $($id:literal => $f:ident),+ $(,)?) => {
        $( $out.push($ed.step($id, |ed| { reset(ed)?; $f(ed, &mut $cx) })); )+
    };
}

fn check_group(out: &[Step], ids: &[&str]) -> Result<(), String> {
    let got: Vec<&str> = out.iter().map(|s| s.id).collect();
    if got == ids {
        Ok(())
    } else {
        Err(format!("internal: ran {got:?}, expected {ids:?}"))
    }
}

// ---------------------------------------------------------------------------------------------
// A：起動直後（E184）

/// E184：ワークスペースなし・無題のタブだけ。監視のスレッドも対象も無く、スレッドの数は監視を作らない起動
/// （`ULIDE_PERF_WATCH_OFF=1`＝単位 #9 の起動直後と同じ構成）と同じ
fn e184(ed: &Ed, cx: &mut Cx) -> R {
    pause(800);
    let f = ed.full()?;
    let w = watch_of(&f)?;
    if w.thread || w.targets != 0 {
        return Err(format!(
            "after startup: thread {}, targets {} (want false, 0)",
            w.thread, w.targets
        ));
    }
    // 基準：監視を作らない起動のスレッドの数（一時的な違いを避けて 3 回まで比べる）
    let (mut mine, mut base) = (None, None);
    for _ in 0..3 {
        let off = proc::launch_with_env(&cx.exe, &[(WATCH_OFF_ENV, "1")])?;
        pause(800);
        base = thread_counts(off.pid);
        drop(off);
        mine = thread_counts(ed.ide.pid);
        if mine.is_some_and(|m| base.is_some_and(|b| (m.app, m.total) == (b.app, b.total))) {
            break;
        }
    }
    let (m, b) = mine.zip(base).ok_or("cannot count the IDE threads")?;
    if (m.app, m.total) != (b.app, b.total) {
        return Err(format!(
            "thread counts differ from the no-watch startup: app threads {} vs {}, process threads {} vs {}",
            m.app, b.app, m.total, b.total
        ));
    }
    let w2 = watch_of(&ed.full()?)?;
    if w2.thread {
        return Err("the watch thread appeared while idle".into());
    }
    Ok(format!(
        "no workspace, {} tab(s): watch.thread=false, targets=0; app threads {} and process threads {} equal the no-watch startup (unit #9)",
        f.tabs.len(),
        m.app,
        m.total
    ))
}

fn group_a(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let mut ed = Ed::launch_bare(exe, shots, &[(THEME_ENV, "light")])?;
    ed.theme = &LIGHT;
    let mut cx = Cx {
        ws: PathBuf::new(),
        outside: PathBuf::new(),
        exe: exe.to_path_buf(),
    };
    let out = vec![ed.step("E184", |ed| e184(ed, &mut cx))];
    ed.finish();
    check_group(&out, &GROUP_A)?;
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// B：ツリーと名前一覧（E185〜E189）

/// `parent` の子（表示中の行）がディスクの `dir` の中身と同じ並びになるまで待つ。（成り立った時の probe、ms）
fn wait_kids(
    ed: &Ed,
    t0: i64,
    dir: &Path,
    parent: &str,
    what: &str,
    mut extra: impl FnMut(&Full) -> bool,
) -> Result<(Full, f64), String> {
    let want = tree_order(disk_kids(dir));
    settle(ed, t0, LIMIT_MS, what, |f| {
        f.tree
            .as_ref()
            .is_some_and(|t| kid_names(t, parent) == want)
            && extra(f)
    })
    .map_err(|e| {
        let got = ed
            .full()
            .ok()
            .and_then(|f| f.tree.as_ref().map(|t| kid_names(t, parent).len()));
        format!(
            "{e}; the tree shows {got:?} children, the disk has {}",
            want.len()
        )
    })
}

fn e185(ed: &Ed, cx: &mut Cx) -> R {
    let f = expand_row(ed, "src")?;
    let w = watch_of(&f)?;
    if !w.thread || w.targets != 1 || !w.root_ok {
        return Err(format!(
            "after opening the workspace: watch {w:?} (want thread, targets=1, root_ok)"
        ));
    }
    let src = cx.ws.join("src");
    let new = src.join("new.rs");
    let new2 = src.join("new2.rs");
    let t0 = tool_write(&new, "fn created() {}\n")?;
    let (_, ms_create) = wait_kids(ed, t0, &src, "src", "create", |_| true)?;
    fs::rename(&new, &new2).map_err(|e| format!("tool rename: {e}"))?;
    let t0 = proc::qpc();
    let (_, ms_rename) = wait_kids(ed, t0, &src, "src", "rename", |_| true)?;
    fs::remove_file(&new2).map_err(|e| format!("tool delete: {e}"))?;
    let t0 = proc::qpc();
    let (f, ms_delete) = wait_kids(ed, t0, &src, "src", "delete", |_| true)?;
    let w = watch_of(&f)?;
    Ok(format!(
        "src children match the disk after create {ms_create:.0} ms, rename {ms_rename:.0} ms, delete {ms_delete:.0} ms (limit {LIMIT_MS}); watch thread={}, targets={}",
        w.thread, w.targets
    ))
}

fn e186(ed: &Ed, cx: &mut Cx) -> R {
    let src = cx.ws.join("src");
    select_row(ed, "lib.rs")?;
    let t0 = tool_write(&src.join("zz.rs"), "fn zz() {}\n")?;
    let (f, ms) = wait_kids(ed, t0, &src, "src", "the new row", |f| {
        f.tree.as_ref().is_some_and(|t| {
            t.selected_name() == Some("lib.rs")
                && t.row("zz.rs").is_some()
                && t.row("src").is_some_and(|r| r.expanded)
        })
    })?;
    let want = tree_order(disk_kids(&src));
    let t = f.tree.as_ref().ok_or("no tree")?;
    let at = want.iter().position(|n| n == "zz.rs");
    Ok(format!(
        "zz.rs appeared at its sorted position ({at:?} of {}) in {ms:.0} ms; the selection stayed on lib.rs, src still expanded ({} rows)",
        want.len(),
        t.rows.len()
    ))
}

fn e187(ed: &Ed, cx: &mut Cx) -> R {
    let docs = cx.ws.join("docs");
    expand_row(ed, "docs")?;
    collapse_row(ed, "docs")?;
    let w0 = quiet(ed)?;
    let t0 = tool_write(&docs.join("x.md"), "# created outside\n")?;
    settle(ed, t0, LIMIT_MS, "the watcher delivers the change", |f| {
        f.watch.is_some_and(|w| w.batches > w0.batches)
    })?;
    pause(150);
    expand_row(ed, "docs")?;
    let want = tree_order(disk_kids(&docs));
    let t1 = proc::qpc();
    let (f, ms) = settle(ed, t1, 1000, "x.md after expanding", |f| {
        f.tree
            .as_ref()
            .is_some_and(|t| kid_names(t, "docs") == want)
    })?;
    let w1 = watch_of(&f)?;
    if w1.dir_reloads <= w0.dir_reloads {
        return Err(format!(
            "watch.dir_reloads did not increase ({} -> {})",
            w0.dir_reloads, w1.dir_reloads
        ));
    }
    Ok(format!(
        "x.md is listed {ms:.0} ms after expanding the collapsed folder; watch.dir_reloads {} -> {}",
        w0.dir_reloads, w1.dir_reloads
    ))
}

fn e188(ed: &Ed, cx: &mut Cx) -> R {
    let burst = cx.ws.join("burst");
    let f = ed.full()?;
    let t = f.tree.as_ref().ok_or("no tree")?;
    if t.row("burst").is_some_and(|r| r.expanded) {
        return Err("burst is expanded before the step".into());
    }
    let w0 = quiet(ed)?;
    let l0 = t.listings;
    let t0 = proc::qpc();
    for i in 0..10 {
        fs::write(burst.join(format!("n{i:02}.txt")), b"x").map_err(|e| format!("tool: {e}"))?;
    }
    let f = hold(
        ed,
        900,
        "the unexpanded folder is listed",
        |_| {},
        |f| f.tree.as_ref().is_some_and(|t| t.listings != l0),
    )?;
    let w1 = watch_of(&f)?;
    Ok(format!(
        "10 files created in the unexpanded folder: tree.listings stayed {l0} for {:.0} ms (watch.batches {} -> {}, dir_reloads {} -> {})",
        proc::qpc_ms(t0, proc::qpc()),
        w0.batches,
        w1.batches,
        w0.dir_reloads,
        w1.dir_reloads
    ))
}

fn e189(ed: &Ed, cx: &mut Cx) -> R {
    // 一覧を作る（完了まで）
    open_qo(ed)?;
    wait_f(ed, 15_000, "the name index completes", |f| {
        f.tree.as_ref().is_some_and(|t| t.index == "complete")
    })?;
    close_qo(ed)?;
    let src = cx.ws.join("src");
    let _ = tool_write(&src.join("found.rs"), "fn found() {}\n")?;
    fs::rename(src.join("b.rs"), src.join("renamed.rs"))
        .map_err(|e| format!("tool rename: {e}"))?;
    let t0 = proc::qpc();
    let first = qo_query(ed, "found", LIMIT_MS, |q| {
        q.total == 1 && q.items == ["found.rs"]
    })?;
    let ms_found = proc::qpc_ms(t0, proc::qpc());
    let second = qo_query(ed, "renamed", LIMIT_MS, |q| {
        q.total == 1 && q.items == ["renamed.rs"]
    })?;
    let ms_renamed = proc::qpc_ms(t0, proc::qpc());
    let third = qo_query(ed, "b.rs", LIMIT_MS, |q| {
        !q.items.iter().any(|n| n == "b.rs")
    })?;
    Ok(format!(
        "candidates: found={} (by {ms_found:.0} ms), renamed={} (by {ms_renamed:.0} ms), b.rs listed={} (total {})",
        first.items.len(),
        second.items.len(),
        third.items.iter().any(|n| n == "b.rs"),
        third.total
    ))
}

fn group_b(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let fx = WatchFixture::create()?;
    let mut ed = launch_ws_with(exe, shots, &fx.workspace, &[])?;
    let mut cx = Cx {
        ws: fx.workspace.clone(),
        outside: fx.outside.clone(),
        exe: exe.to_path_buf(),
    };
    let mut out = Vec::new();
    run_steps!(ed, cx, out;
        "E185" => e185, "E186" => e186, "E187" => e187, "E188" => e188, "E189" => e189,
    );
    ed.finish();
    check_group(&out, &GROUP_B)?;
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// C：タブ（E190〜E207）

/// 前のステップの I-001（5 秒で消える）が残っていないこと。I-001 を判定するステップの最初に呼ぶ
fn calm(ed: &Ed) -> Result<(), String> {
    wait_f(ed, 7000, "the previous notice expires", |f| {
        !notice_is(f, "I-001")
    })
    .map(|_| ())
}

/// 通知 I-001 を、`t0` の後から（今の probe まで）見たか。見ていなければ `ms` まで待つ
fn want_i001(ed: &Ed, seen: &Cell<bool>, ms: u64) -> Result<(), String> {
    if seen.get() {
        return Ok(());
    }
    wait_f(ed, ms, "notice I-001", |f| {
        if notice_is(f, "I-001") {
            seen.set(true);
        }
        seen.get()
    })
    .map(|_| ())
}

fn e190(ed: &Ed, cx: &mut Cx) -> R {
    calm(ed)?;
    ed.close_all()?;
    let a = cx.src("a.rs");
    open_file(ed, &a, "a.rs")?;
    ed.fg()?;
    focus_editor(ed)?;
    input::chord(Mods::CTRL, VK_HOME);
    input::repeat(VK_DOWN, 9);
    input::repeat(VK_RIGHT, 4);
    let f = wait_f(ed, WAIT_MS, "the cursor is at line 10, column 5", |f| {
        f.p.line == 10 && f.p.col == 5
    })?;
    if tdirty(&f, "a.rs") {
        return Err("a.rs is dirty before the external change".into());
    }
    let body = numbered_lines("a190", 30, true);
    let seen = Cell::new(false);
    let t0 = tool_write(&a, &body)?;
    let dh = disk_hash(&a)?;
    let (f, ms) = settle(ed, t0, LIMIT_MS, "the tab follows the disk", |f| {
        if notice_is(f, "I-001") {
            seen.set(true);
        }
        f.p.hash == dh && thash(f, "a.rs") == Some(dh)
    })?;
    want_i001(ed, &seen, 600)?;
    let f2 = ed.full()?;
    if (f2.p.line, f2.p.col) != (10, 5) || tdirty(&f2, "a.rs") || tconflict(&f2, "a.rs") {
        return Err(format!(
            "after the reload: cursor ({}, {}) want (10, 5), dirty {}, conflict {}",
            f2.p.line,
            f2.p.col,
            tdirty(&f2, "a.rs"),
            tconflict(&f2, "a.rs")
        ));
    }
    let _ = f;
    Ok(format!(
        "reloaded in {ms:.0} ms (limit {LIMIT_MS}): hash equals the disk, notice I-001, cursor stays (10, 5), dirty=false; the document has {} lines",
        f2.p.lines
    ))
}

fn e191(ed: &Ed, cx: &mut Cx) -> R {
    calm(ed)?;
    let x = cx.outside.join("o1").join("x.txt");
    let w0 = watch_of(&ed.full()?)?;
    open_file(ed, &x, "x.txt")?;
    let (f, _) = settle(
        ed,
        proc::qpc(),
        LIMIT_MS,
        "the outside folder is watched",
        |f| f.watch.is_some_and(|w| w.targets == 2),
    )?;
    let w = watch_of(&f)?;
    let seen = Cell::new(false);
    let t0 = tool_write(&x, "Outside 1 was changed by another process\n")?;
    let dh = disk_hash(&x)?;
    let (_, ms) = settle(ed, t0, LIMIT_MS, "the outside tab follows the disk", |f| {
        if notice_is(f, "I-001") {
            seen.set(true);
        }
        f.p.hash == dh && thash(f, "x.txt") == Some(dh)
    })?;
    want_i001(ed, &seen, 600)?;
    let f = ed.full()?;
    if watch_of(&f)?.targets != 2 {
        return Err(format!(
            "watch.targets is {} (want 2)",
            watch_of(&f)?.targets
        ));
    }
    // 後始末：外のタブを閉じる（対象が 1 に戻る）
    ed.fg()?;
    input::chord(Mods::CTRL, VK_W);
    wait_f(ed, WAIT_MS, "the outside tab closes", |f| {
        f.tab("x.txt").is_none()
    })?;
    Ok(format!(
        "outside file reloaded in {ms:.0} ms (limit {LIMIT_MS}), notice I-001; watch.targets {} -> {}",
        w0.targets, w.targets
    ))
}

fn e192(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    activate(ed, "a.rs")?;
    let body = "first line\nsecond line\nab";
    let t0 = tool_write(&a, body)?;
    let dh = disk_hash(&a)?;
    let (_, ms) = settle(ed, t0, LIMIT_MS, "a.rs follows the 3-line content", |f| {
        f.p.hash == dh && thash(f, "a.rs") == Some(dh)
    })?;
    // 3 行目の長さ（改行を除く）以下
    let g = ed.full_line(3)?;
    if g.p.lines != 3 || g.p.line != 3 || g.p.col > g.p.line_len + 1 {
        return Err(format!(
            "cursor ({}, {}) in a {}-line document whose line 3 has {} chars (want line 3, column <= {})",
            g.p.line,
            g.p.col,
            g.p.lines,
            g.p.line_len,
            g.p.line_len + 1
        ));
    }
    Ok(format!(
        "reloaded in {ms:.0} ms: cursor clamped to the last line ({}, {}) of {} lines; line 3 has {} chars",
        g.p.line, g.p.col, g.p.lines, g.p.line_len
    ))
}

fn e193(ed: &Ed, cx: &mut Cx) -> R {
    calm(ed)?;
    let b = cx.src("b.rs");
    open_file(ed, &b, "b.rs")?;
    activate(ed, "a.rs")?;
    let seen = Cell::new(false);
    let body = numbered_lines("b193", 8, true);
    let t0 = tool_write(&b, &body)?;
    let dh = disk_hash(&b)?;
    let (f, ms) = settle(ed, t0, LIMIT_MS, "the inactive tab follows the disk", |f| {
        if notice_is(f, "I-001") {
            seen.set(true);
        }
        thash(f, "b.rs") == Some(dh)
    })?;
    if !f.is_active("a.rs") {
        return Err("a.rs is not the active tab before switching".into());
    }
    activate(ed, "b.rs")?;
    want_i001(ed, &seen, 600)?;
    let f = ed.full()?;
    if f.p.hash != dh {
        return Err("after switching, the shown content is not the disk's".into());
    }
    Ok(format!(
        "the inactive tab's hash equals the disk after {ms:.0} ms (before switching), notice I-001; the switched tab shows the disk content"
    ))
}

/// E194 の準備：a.rs を編集（未保存）→ 道具が書き換え → 競合。（競合のバーが出た時の probe、ms、IDE のタブの hash、ディスクの hash）
fn make_conflict(ed: &Ed, cx: &Cx, tag: &str) -> Result<(Full, f64, u64, u64), String> {
    let a = cx.src("a.rs");
    edit(ed, "a.rs", "E")?;
    let mine = thash(&ed.full()?, "a.rs").ok_or("no tab hash")?;
    let body = numbered_lines(tag, 6, true);
    let t0 = tool_write(&a, &body)?;
    let dh = disk_hash(&a)?;
    let (f, ms) = settle(ed, t0, LIMIT_MS, "the conflict appears", |f| {
        tconflict(f, "a.rs") && bar_visible(f)
    })?;
    Ok((f, ms, mine, dh))
}

fn e194(ed: &Ed, cx: &mut Cx) -> R {
    let (f, ms, mine, dh) = make_conflict(ed, cx, "c194")?;
    pause(300);
    let f2 = ed.full()?;
    if thash(&f2, "a.rs") != Some(mine) || !tdirty(&f2, "a.rs") {
        return Err("the tab content changed on a conflict".into());
    }
    if disk_hash(&cx.src("a.rs"))? != dh {
        return Err("the disk content changed".into());
    }
    let bar = f.conflict_bar.ok_or("no conflict_bar")?;
    // タブのツールチップ（パス）がバーを隠さないように、マウスを避けて描画が落ち着くのを待つ
    ed.dock()?;
    pause(400);
    let px = shoot(ed, "E194-bar", |shot, f, sc| {
        let bar = f.conflict_bar.ok_or("no conflict_bar")?;
        bar_pixels(shot, &bar, sc)
    })?;
    Ok(format!(
        "conflict (tab flag + bar) in {ms:.0} ms (limit {LIMIT_MS}); tab hash and disk hash unchanged, tab still dirty; {px}; bar buttons keep={:?} reload={:?}",
        bar.keep, bar.reload
    ))
}

fn e195(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    let before = ed.full()?;
    if !tconflict(&before, "a.rs") {
        return Err("a.rs is not in conflict before the step".into());
    }
    let mine = thash(&before, "a.rs");
    let mut last = 0;
    for i in 0..2 {
        let body = numbered_lines(&format!("c195-{i}"), 4 + i, true);
        tool_write(&a, &body)?;
        last = text_hash(&body);
        pause(400);
    }
    let f = hold(
        ed,
        500,
        "the conflict changed",
        |_| {},
        |f| !bar_visible(f) || !tconflict(f, "a.rs") || thash(f, "a.rs") != mine,
    )?;
    if disk_hash(&a)? != last {
        return Err("the disk does not hold the last external content".into());
    }
    Ok(format!(
        "after 2 more external writes: bar still visible (one bar), conflict=true, tab hash unchanged; {}",
        wb(&f)
    ))
}

fn e196(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    let before = ed.full()?;
    if !tconflict(&before, "a.rs") {
        return Err("a.rs is not in conflict before the step".into());
    }
    let disk_before = disk_hash(&a)?;
    chord_ed(ed, Mods::ALT, VK_K)?;
    wait_f(
        ed,
        WAIT_MS,
        "Alt+K clears the bar and sets confirm_next",
        |f| !bar_visible(f) && !tconflict(f, "a.rs") && tconfirm(f, "a.rs"),
    )?;
    input::chord(Mods::CTRL, VK_S);
    dialog::answer(&ed.win, &ed.ide, "C-006", Answer::Esc)?;
    pause(300);
    let f = ed.full()?;
    if disk_hash(&a)? != disk_before || !tdirty(&f, "a.rs") {
        return Err("Cancel on C-006 saved the file or cleared the dirty mark".into());
    }
    input::chord(Mods::CTRL, VK_S);
    dialog::answer(&ed.win, &ed.ide, "C-006", Answer::ALT_O)?;
    let f = wait_f(ed, WAIT_MS * 2, "the overwrite finishes", |f| {
        !tdirty(f, "a.rs") && !f.busy()
    })?;
    let mine = thash(&f, "a.rs").ok_or("no tab hash")?;
    if disk_hash(&a)? != mine || mine == disk_before {
        return Err("the disk does not hold the tab content after Overwrite".into());
    }
    Ok("Alt+K cleared the bar (conflict=false, confirm_next=true); Ctrl+S asked C-006; Cancel left the disk unchanged; Ctrl+S + Alt+O wrote the tab content (disk hash equals the tab's)".into())
}

fn e197(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    let (_, ms, _, dh) = make_conflict(ed, cx, "c197")?;
    let how = trigger_reload(ed)?;
    wait_f(ed, WAIT_MS * 2, "the disk content is reloaded", |f| {
        thash(f, "a.rs") == Some(dh)
            && !tdirty(f, "a.rs")
            && !tconflict(f, "a.rs")
            && !bar_visible(f)
    })?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_Z);
    pause(500);
    let g = ed.full()?;
    if g.p.hash != dh || thash(&g, "a.rs") != Some(dh) || tdirty(&g, "a.rs") {
        return Err("Ctrl+Z changed the reloaded content".into());
    }
    if disk_hash(&a)? != dh {
        return Err("the disk changed".into());
    }
    Ok(format!(
        "conflict ({ms:.0} ms), then {how}: hash equals the disk, dirty=false, conflict=false; Ctrl+Z left the content unchanged"
    ))
}

fn e198(ed: &Ed, cx: &mut Cx) -> R {
    make_conflict(ed, cx, "c198")?;
    ed.fg()?;
    focus_editor(ed)?;
    input::chord(Mods::CTRL, VK_S);
    dialog::answer(&ed.win, &ed.ide, "C-006", Answer::Esc)?;
    let f = ed.full()?;
    if !tconflict(&f, "a.rs") || !tdirty(&f, "a.rs") {
        return Err("the conflict or the dirty mark was lost by Cancel".into());
    }
    // 後始末（期待には含めない）：ディスクから再読み込みして競合を解く
    let dh = disk_hash(&cx.src("a.rs"))?;
    trigger_reload(ed)?;
    wait_f(ed, WAIT_MS * 2, "cleanup reload", |f| {
        thash(f, "a.rs") == Some(dh) && !tconflict(f, "a.rs")
    })?;
    Ok("Ctrl+S on a conflicted tab (no bar choice) asked C-006; Cancel kept the conflict and the dirty mark".into())
}

fn e199(ed: &Ed, cx: &mut Cx) -> R {
    let big = cx.ws.join("big.txt");
    open_file(ed, &big, "big.txt")?;
    edit(ed, "big.txt", "E")?;
    let body = "changed long line changed long line\n".repeat(54_100);
    let t0 = tool_write(&big, &body)?;
    let dh = disk_hash(&big)?;
    settle(ed, t0, LIMIT_MS, "the big file conflicts", |f| {
        tconflict(f, "big.txt") && bar_visible(f)
    })?;
    let f = ed.full()?;
    let bar = f.conflict_bar.ok_or("no conflict_bar")?;
    let (sx, sy) = ed.scr(
        bar.reload.0 + bar.reload.2 / 2,
        bar.reload.1 + bar.reload.3 / 2,
    )?;
    ed.fg()?;
    let (mut busy_seen, mut i002_seen) = (false, false);
    // クリックは別のスレッドで送り（押す・離すの待ちの間も）、読み込みの間の `busy` を取りこぼさないよう 3 ms ごとに読む
    let (_, ms) = std::thread::scope(|scope| {
        let t_click = proc::qpc();
        scope.spawn(move || input::click(sx, sy, Button::Left));
        settle_with(
            &|| ed.full(),
            t_click,
            BIG_MS,
            3,
            "the reload completes",
            |f| {
                busy_seen |= bar_busy(f);
                i002_seen |= notice_is(f, "I-002");
                !tconflict(f, "big.txt") && !bar_visible(f) && thash(f, "big.txt") == Some(dh)
            },
        )
    })?;
    if !busy_seen {
        return Err(format!(
            "conflict_bar.busy was never true while loading (reload took {ms:.0} ms)"
        ));
    }
    let _ = ed.dock();
    Ok(format!(
        "clicked the reload button on a 2 MB conflict: conflict_bar.busy=true seen, notice I-002 {}, finished in {ms:.0} ms with hash = disk, conflict=false",
        if i002_seen {
            "seen"
        } else {
            "not caught (optional)"
        }
    ))
}

fn e200(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    ed.fg()?;
    input::chord(Mods::CTRL, VK_W); // big.txt（保存済み）を閉じる
    wait_f(ed, WAIT_MS, "big.txt closes", |f| {
        f.tab("big.txt").is_none()
    })?;
    make_conflict(ed, cx, "c200")?;
    tool_write_bytes(&a, &invalid_utf8())?;
    pause(400);
    let how = trigger_reload(ed)?;
    let f = wait_f(
        ed,
        WAIT_MS * 2,
        "an error dialog for the invalid content",
        |f| f.dialog.as_deref().is_some_and(|d| d.starts_with("E-10")),
    )?;
    let id = f.dialog.clone().unwrap_or_default();
    let kind = f.dialog_kind.clone().unwrap_or_default();
    dialog::answer(&ed.win, &ed.ide, &id, Answer::Enter)?;
    let f = wait_f(ed, WAIT_MS, "the bar is usable again", |f| !bar_busy(f))?;
    if !tconflict(&f, "a.rs") || !bar_visible(&f) {
        return Err(format!(
            "after the error the tab is not in conflict (conflict {}, bar {})",
            tconflict(&f, "a.rs"),
            bar_visible(&f)
        ));
    }
    // 後始末：正しい内容に戻して再読み込み
    let body = numbered_lines("c200ok", 5, true);
    tool_write(&a, &body)?;
    let dh = disk_hash(&a)?;
    pause(400);
    trigger_reload(ed)?;
    wait_f(ed, WAIT_MS * 2, "cleanup reload", |f| {
        thash(f, "a.rs") == Some(dh) && !tconflict(f, "a.rs")
    })?;
    Ok(format!(
        "{how} on non-UTF-8 content: dialog {id} (kind {kind}); OK closed it; conflict=true, bar visible, busy=false"
    ))
}

fn e201(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    edit(ed, "a.rs", "M")?;
    pause(300);
    let (before, _) = ed.capture()?;
    let mine = thash(&ed.full()?, "a.rs").ok_or("no tab hash")?;
    fs::remove_file(&a).map_err(|e| format!("tool delete: {e}"))?;
    let t0 = proc::qpc();
    let (f, ms) = settle(ed, t0, LIMIT_MS, "the tab becomes missing", |f| {
        tmissing(f, "a.rs") && tdirty(f, "a.rs")
    })?;
    let rect = f.tab("a.rs").map(|t| t.rect).ok_or("no tab")?;
    let px = shoot(ed, "E201-tab", |shot, _, _| {
        let r = tab_px(rect);
        let (ink, diff) = (ink_px(shot, r), diff_px(shot, &before, r));
        if ink >= MISSING_INK_MIN && diff >= MISSING_DIFF_MIN {
            Ok(format!("tab ink {ink} px, {diff} px differ from before"))
        } else {
            Err(format!(
                "the tab shows no [missing] text: ink {ink} px (need >= {MISSING_INK_MIN}), diff {diff} px (need >= {MISSING_DIFF_MIN})"
            ))
        }
    })?;
    // Ctrl+S：元のパスにタブの内容で作られ、確認は出ない
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    let mut asked = false;
    let f = wait_f(ed, WAIT_MS * 2, "Ctrl+S recreates the file", |f| {
        asked |= f.dialog.is_some();
        !tmissing(f, "a.rs") && !tdirty(f, "a.rs") && !f.busy()
    })?;
    if asked {
        return Err("a dialog was shown by the save".into());
    }
    let on_disk = disk_hash(&a)?;
    if on_disk != mine || thash(&f, "a.rs") != Some(mine) {
        return Err("the recreated file does not hold the tab content".into());
    }
    Ok(format!(
        "deleted: missing=true and dirty=true in {ms:.0} ms (limit {LIMIT_MS}), {px}; Ctrl+S recreated the file with the tab content (hash equal), missing=false, no dialog"
    ))
}

fn e202(ed: &Ed, cx: &mut Cx) -> R {
    calm(ed)?;
    ed.close_all()?;
    let (lib, b) = (cx.src("lib.rs"), cx.src("b.rs"));
    open_file(ed, &lib, "lib.rs")?;
    open_file(ed, &b, "b.rs")?;
    let f = ed.full()?;
    let (h_lib, h_b) = (
        thash(&f, "lib.rs").ok_or("no hash")?,
        thash(&f, "b.rs").ok_or("no hash")?,
    );
    let src = cx.ws.join("src");
    let old = cx.ws.join("src_old");
    let mut i001 = false;
    fs::rename(&src, &old).map_err(|e| format!("tool rename: {e}"))?;
    let t0 = proc::qpc();
    let (_, ms_gone) = settle(ed, t0, LIMIT_MS, "both tabs become missing", |f| {
        i001 |= notice_is(f, "I-001");
        tmissing(f, "lib.rs") && tmissing(f, "b.rs")
    })?;
    fs::rename(&old, &src).map_err(|e| format!("tool rename back: {e}"))?;
    let t1 = proc::qpc();
    let (_, ms_back) = settle(ed, t1, LIMIT_MS, "both tabs are back", |f| {
        i001 |= notice_is(f, "I-001");
        !tmissing(f, "lib.rs") && !tmissing(f, "b.rs")
    })?;
    hold(
        ed,
        500,
        "a reload after the rename back",
        |f| i001 |= notice_is(f, "I-001"),
        |_| false,
    )?;
    let f = ed.full()?;
    if thash(&f, "lib.rs") != Some(h_lib) || thash(&f, "b.rs") != Some(h_b) {
        return Err("a tab's content changed".into());
    }
    if i001 {
        return Err("notice I-001 was shown after the folder came back".into());
    }
    Ok(format!(
        "src renamed away: both tabs missing in {ms_gone:.0} ms; renamed back: both missing=false in {ms_back:.0} ms, content unchanged, no I-001"
    ))
}

fn e203(ed: &Ed, cx: &mut Cx) -> R {
    calm(ed)?;
    let b = cx.src("b.rs");
    activate(ed, "b.rs")?;
    fs::remove_file(&b).map_err(|e| format!("tool delete: {e}"))?;
    let t0 = proc::qpc();
    settle(ed, t0, LIMIT_MS, "the tab becomes missing", |f| {
        tmissing(f, "b.rs") && !tdirty(f, "b.rs")
    })?;
    let seen = Cell::new(false);
    let body = numbered_lines("b203", 7, true);
    let t0 = tool_write(&b, &body)?;
    let dh = disk_hash(&b)?;
    let (_, ms) = settle(ed, t0, LIMIT_MS, "the missing tab is reloaded", |f| {
        if notice_is(f, "I-001") {
            seen.set(true);
        }
        !tmissing(f, "b.rs") && thash(f, "b.rs") == Some(dh) && f.p.hash == dh
    })?;
    want_i001(ed, &seen, 600)?;
    Ok(format!(
        "a clean missing tab: the file was recreated with other content and the tab reloaded in {ms:.0} ms (limit {LIMIT_MS}), missing=false, notice I-001"
    ))
}

fn e204(ed: &Ed, cx: &mut Cx) -> R {
    let index = cx.ws.join(".git").join("index");
    let xo = cx.ws.join("target").join("x.o");
    let w0 = quiet(ed)?;
    let started = Instant::now();
    for i in 0..1000 {
        fs::write(&index, format!("excluded index write {i}\n"))
            .map_err(|e| format!("tool: {e}"))?;
        fs::write(&xo, format!("excluded object write {i}\n")).map_err(|e| format!("tool: {e}"))?;
    }
    let wrote = started.elapsed();
    pause(500);
    let w1 = watch_of(&ed.full()?)?;
    if w1.batches != w0.batches {
        return Err(format!(
            "watch.batches grew by {} during 1,000 writes to excluded folders",
            w1.batches - w0.batches
        ));
    }
    // 除外の中のファイルを開く：そのフォルダが対象に加わる
    let gen_rs = cx.ws.join("target").join("gen.rs");
    open_file(ed, &gen_rs, "gen.rs")?;
    let (f, _) = settle(
        ed,
        proc::qpc(),
        LIMIT_MS,
        "the target folder is watched",
        |f| f.watch.is_some_and(|w| w.targets == w1.targets + 1),
    )?;
    let w2 = watch_of(&f)?;
    let t0 = tool_write(&gen_rs, "fn generated_again() {}\n")?;
    let dh = disk_hash(&gen_rs)?;
    let (_, ms) = settle(ed, t0, LIMIT_MS, "gen.rs follows the disk", |f| {
        f.p.hash == dh && thash(f, "gen.rs") == Some(dh)
    })?;
    Ok(format!(
        "1,000 writes x2 in excluded folders ({:.0} ms): watch.batches unchanged ({}); the opened excluded file is watched (targets {} -> {}) and reloaded in {ms:.0} ms (limit {LIMIT_MS})",
        wrote.as_secs_f64() * 1000.0,
        w1.batches,
        w1.targets,
        w2.targets
    ))
}

/// 1 つの操作の後、`dir_reloads` の増加が `max` 以下か。（増加）
fn op_dir_reloads(ed: &Ed, mon: &mut Mon, before: u64, what: &str) -> Result<u64, String> {
    hold(ed, 1100, what, |f| mon.see(f), |_| false)?;
    let now = watch_of(&ed.full()?)?.dir_reloads;
    let d = now.saturating_sub(before);
    if d > 1 {
        return Err(format!("{what}: watch.dir_reloads grew by {d} (want <= 1)"));
    }
    Ok(d)
}

fn e205(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    let rows_ok = |ed: &Ed, name: &str| -> Result<usize, String> {
        let f = ed.full()?;
        Ok(f.tree
            .as_ref()
            .map_or(0, |t| t.rows.iter().filter(|r| r.name == name).count()))
    };
    open_file(ed, &a, "a.rs")?;
    focus_tree(ed)?;
    expand_row(ed, "src")?;
    calm(ed)?;
    let w0 = quiet(ed)?;
    let mut mon = Mon::default();
    // 20 回の保存：a.rs 17 回・big.txt 3 回
    for _ in 0..17 {
        edit(ed, "a.rs", "k")?;
        save_wait(ed, "a.rs", &mut mon)?;
    }
    open_file(ed, &cx.ws.join("big.txt"), "big.txt")?;
    for _ in 0..3 {
        edit(ed, "big.txt", "k")?;
        save_wait(ed, "big.txt", &mut mon)?;
    }
    // ツリーの作成・名前変更・削除 各 2 回
    let mut max_dir = 0;
    let (mut cand_dup, mut row_dup) = (0, 0);
    for (n, (first, second)) in [("e205a.rs", "e205b.rs"), ("e205c.rs", "e205d.rs")]
        .into_iter()
        .enumerate()
    {
        focus_tree(ed)?;
        let d0 = watch_of(&ed.full()?)?.dir_reloads;
        create_item(ed, Some("src"), false, first)?;
        max_dir = max_dir.max(op_dir_reloads(ed, &mut mon, d0, "create")?);
        row_dup += rows_ok(ed, first)?.saturating_sub(1);
        if n == 0 {
            let q = qo_query(ed, "e205a", LIMIT_MS, |q| !q.items.is_empty())?;
            cand_dup += q
                .items
                .iter()
                .filter(|i| i.as_str() == first)
                .count()
                .saturating_sub(1);
        }
        focus_tree(ed)?;
        let d0 = watch_of(&ed.full()?)?.dir_reloads;
        rename_item(ed, first, second)?;
        max_dir = max_dir.max(op_dir_reloads(ed, &mut mon, d0, "rename")?);
        row_dup += rows_ok(ed, second)?.saturating_sub(1);
        focus_tree(ed)?;
        let d0 = watch_of(&ed.full()?)?.dir_reloads;
        recycle_item(ed, second)?;
        max_dir = max_dir.max(op_dir_reloads(ed, &mut mon, d0, "delete")?);
    }
    // 2 秒待つ
    hold(ed, 2000, "waiting", |f| mon.see(f), |_| false)?;
    let w1 = watch_of(&ed.full()?)?;
    if w1.reloads != w0.reloads {
        return Err(format!(
            "watch.reloads grew by {} while the IDE saved and edited the tree",
            w1.reloads.saturating_sub(w0.reloads)
        ));
    }
    if !mon.clean() || cand_dup != 0 || row_dup != 0 {
        return Err(format!(
            "{}; duplicate candidates {cand_dup}, duplicate created rows {row_dup}",
            mon.brief()
        ));
    }
    // 保存の直後に道具が書き換える：5 回とも再読み込み
    activate(ed, "a.rs")?;
    let mut worst = 0.0f64;
    for i in 0..5 {
        edit(ed, "a.rs", "z")?;
        let mut idle = Mon::default();
        save_wait(ed, "a.rs", &mut idle)?;
        let body = numbered_lines(&format!("e205-{i}"), 3 + i, true);
        let t0 = tool_write(&a, &body)?;
        let dh = disk_hash(&a)?;
        let (_, ms) = settle(
            ed,
            t0,
            LIMIT_MS,
            "the write after a save is reloaded",
            |f| f.p.hash == dh && thash(f, "a.rs") == Some(dh) && !tdirty(f, "a.rs"),
        )?;
        worst = worst.max(ms);
    }
    Ok(format!(
        "20 saves (3 of the 2 MB file): watch.reloads +0, {}; tree ops (2 create, 2 rename, 2 delete): max dir_reloads per op {max_dir}; 5 of 5 external writes right after a save were reloaded (worst {worst:.0} ms, limit {LIMIT_MS})",
        mon.brief()
    ))
}

fn e206(ed: &Ed, cx: &mut Cx) -> R {
    let a = cx.src("a.rs");
    ed.close_all()?;
    open_file(ed, &a, "a.rs")?;
    let second = launch_second(&cx.exe)?;
    let probe2 = || ed.win.probe_full_diag(second.hwnd, 0);
    if !input::ensure_foreground(second.hwnd) {
        return Err("could not bring the second window to the foreground".into());
    }
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&second, &a)?;
    settle_with(
        &probe2,
        proc::qpc(),
        WAIT_MS * 2,
        POLL_MS,
        "the second window opens it",
        |f| f.is_active("a.rs") && !f.busy() && f.dialog.is_none(),
    )?;
    let old = thash(&probe2()?, "a.rs").ok_or("no hash in the second window")?;
    // 1 つ目で編集・保存
    edit(ed, "a.rs", "w")?;
    let mine = thash(&ed.full()?, "a.rs").ok_or("no hash")?;
    if mine == old {
        return Err("the first window's content did not change".into());
    }
    let t0 = proc::qpc();
    input::chord_now(Mods::CTRL, VK_S);
    let (_, ms) = settle_with(
        &probe2,
        t0,
        LIMIT_MS,
        POLL_MS,
        "the second window reloads",
        |f| thash(f, "a.rs") == Some(mine),
    )?;
    if disk_hash(&a)? != mine {
        return Err("the disk does not hold the saved content".into());
    }
    drop(second);
    ed.fg()?;
    Ok(format!(
        "a second window followed the save made in the first within {ms:.0} ms (limit {LIMIT_MS}; counted from just before Ctrl+S): hash equals the disk"
    ))
}

fn e207(ed: &Ed, cx: &mut Cx) -> R {
    let burst = cx.ws.join("burst");
    let a = cx.src("a.rs");
    ed.close_all()?;
    open_file(ed, &a, "a.rs")?;
    focus_tree(ed)?;
    expand_row(ed, "burst")?;
    let w0 = quiet(ed)?;
    // 次のまとまりを overflow にする
    // SAFETY: 値だけのメッセージ。ウィンドウは IDE のもの
    unsafe {
        PostMessageW(
            Some(ed.ide.hwnd),
            WM_FORCE_WATCH_OVERFLOW,
            WPARAM(1),
            LPARAM(0),
        )
        .map_err(|e| format!("PostMessage: {e}"))?;
    }
    pause(100);
    for i in 0..200 {
        fs::write(burst.join(format!("f{i:03}.txt")), b"x").map_err(|e| format!("tool: {e}"))?;
    }
    let body = numbered_lines("e207", 9, true);
    let t0 = tool_write(&a, &body)?;
    let dh = disk_hash(&a)?;
    let want = tree_order(disk_kids(&burst));
    // 先頭：表示中の子がディスクの先頭と同じ
    let (_, ms_head) = settle(ed, t0, OVERFLOW_MS, "the burst children appear", |f| {
        f.tree.as_ref().is_some_and(|t| {
            let got = kid_names(t, "burst");
            !got.is_empty() && got.len() <= want.len() && got[..] == want[..got.len()]
        })
    })?;
    // 末尾：burst を選んで最後の子まで下へ。次の行はもう burst の子ではない。読み直しの途中（200 個の作成の途中の一覧）なら
    // 最後まで届かないので、5 秒の間やり直す
    let last = want.last().cloned().unwrap_or_default();
    let on_last = |f: &Full| {
        f.tree
            .as_ref()
            .and_then(|t| t.selected_row().filter(|r| r.name == last).map(|r| r.depth))
    };
    let mut tail = false;
    while proc::qpc_ms(t0, proc::qpc()) < OVERFLOW_MS as f64 {
        select_row(ed, "burst")?;
        input::repeat(VK_DOWN, want.len());
        pause(200);
        let Some(depth_last) = on_last(&ed.full()?) else {
            pause(200);
            continue;
        };
        input::tap(VK_DOWN);
        pause(150);
        let depth_next = ed
            .full()?
            .tree
            .as_ref()
            .and_then(|t| t.selected_row().map(|r| r.depth))
            .ok_or("no selected row")?;
        if depth_next >= depth_last {
            return Err(format!(
                "burst has more than {} children (the row after the last child is still a child)",
                want.len()
            ));
        }
        tail = true;
        break;
    }
    if !tail {
        return Err(format!(
            "the last of {} burst children was not reached within {OVERFLOW_MS} ms",
            want.len()
        ));
    }
    let ms_list = proc::qpc_ms(t0, proc::qpc());
    let (f, ms_tab) = settle(ed, t0, OVERFLOW_MS, "a.rs is reloaded", |f| {
        f.p.hash == dh && thash(f, "a.rs") == Some(dh)
    })?;
    let w1 = watch_of(&f)?;
    if w1.overflows != w0.overflows + 1 {
        return Err(format!(
            "watch.overflows {} -> {} (want +1)",
            w0.overflows, w1.overflows
        ));
    }
    Ok(format!(
        "forced overflow: watch.overflows {} -> {}; the {} burst children match the disk (first rows after {ms_head:.0} ms, complete list verified at {ms_list:.0} ms: last child and the row after it); a.rs reloaded after {ms_tab:.0} ms (limit {OVERFLOW_MS})",
        w0.overflows,
        w1.overflows,
        want.len()
    ))
}

/// `launch_ws` に環境変数を足したもの（ルートの一覧が出るまで待ち、ツリーにフォーカスを置く）
fn launch_ws_with<'a>(
    exe: &Path,
    shots: Option<&'a Path>,
    ws: &Path,
    extra: &[(&str, &str)],
) -> Result<Ed<'a>, String> {
    let ws_s = ws.to_string_lossy().into_owned();
    // 試験用ワークスペース（target\ulide-perf\data\watch-*）は本リポジトリ配下にあるため、
    // 親リポジトリの .git を誤検出しないよう GIT_CEILING_DIRECTORIES で区切る（単位 #21 対応）
    let ceiling = ws
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut env: Vec<(&str, &str)> = vec![
        (THEME_ENV, "light"),
        (WORKSPACE_ENV, &ws_s),
        ("GIT_CEILING_DIRECTORIES", &ceiling),
    ];
    env.extend_from_slice(extra);
    let mut ed = Ed::launch_bare(exe, shots, &env)?;
    ed.theme = &LIGHT;
    ed.wait("the workspace root is listed", 10_000, |f| {
        f.tree
            .as_ref()
            .is_some_and(|t| t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded"))
    })?;
    ed.dock()?;
    focus_tree(&ed)?;
    Ok(ed)
}

fn group_c(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let fx = WatchFixture::create()?;
    // `fx` より後に宣言する（先に落ちてごみ箱の試験用の項目を消す）
    let bin = RecycleGuard::new(&fx.workspace)?;
    let mut ed = launch_ws_with(exe, shots, &fx.workspace, &[(EXCLUDES_ENV, "target")])?;
    let mut cx = Cx {
        ws: fx.workspace.clone(),
        outside: fx.outside.clone(),
        exe: exe.to_path_buf(),
    };
    let mut out = Vec::new();
    run_steps!(ed, cx, out;
        "E190" => e190, "E191" => e191, "E192" => e192, "E193" => e193, "E194" => e194,
        "E195" => e195, "E196" => e196, "E197" => e197, "E198" => e198, "E199" => e199,
        "E200" => e200, "E201" => e201, "E202" => e202, "E203" => e203, "E204" => e204,
        "E205" => e205, "E206" => e206, "E207" => e207,
    );
    ed.finish();
    drop(bin);
    check_group(&out, &GROUP_C)?;
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// D：監視を作れない（E208）

/// E208：`ULIDE_PERF_WATCH_FAIL=1` でワークスペースを開く。W-201 が 1 回、ツリー・編集は使え、外部で書き換えた後の保存で C-006
fn e208_body(ed: &Ed, cx: &Cx, w201: &mut Edge) -> R {
    let a = cx.src("a.rs");
    let mut feed = |f: &Full| w201.feed(notice_is(f, "W-201"));
    // 起動の直後に出た W-201 を捕まえる（ルートの一覧と同時）
    hold(ed, 800, "watching the notice", &mut feed, |_| false)?;
    let f = expand_row(ed, "src")?;
    feed(&f);
    let w = watch_of(&f)?;
    if w.thread || w.targets != 0 {
        return Err(format!("the failed watch is not idle: {w:?}"));
    }
    let kids_shown = f.tree.as_ref().map_or(0, |t| kid_names(t, "src").len());
    if kids_shown != tree_order(disk_kids(&cx.ws.join("src"))).len() {
        return Err("the tree does not list src".into());
    }
    open_file(ed, &a, "a.rs")?;
    let before = thash(&ed.full()?, "a.rs").ok_or("no hash")?;
    tool_write(&a, &numbered_lines("e208", 6, true))?;
    pause(600);
    edit(ed, "a.rs", "e")?;
    let typed = thash(&ed.full()?, "a.rs").ok_or("no hash")?;
    if typed == before {
        return Err("typing did not change the document".into());
    }
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    let f = wait_f(ed, WAIT_MS, "the overwrite confirmation", |f| {
        feed(f);
        f.dialog_is("C-006")
    })?;
    dialog::answer(&ed.win, &ed.ide, "C-006", Answer::Esc)?;
    if w201.n != 1 {
        return Err(format!("W-201 was shown {} time(s) (want 1)", w201.n));
    }
    Ok(format!(
        "watch failed: W-201 shown once; the tree listed src and an edit worked; Ctrl+S after an external write asked {:?} (Cancel); watch.thread=false, targets=0",
        f.dialog.as_deref().unwrap_or("")
    ))
}

fn group_d(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let fx = WatchFixture::create()?;
    let ws = fx.workspace.to_string_lossy().into_owned();
    let ceiling = fx
        .workspace
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let env = [
        (THEME_ENV, "light"),
        (WORKSPACE_ENV, ws.as_str()),
        ("GIT_CEILING_DIRECTORIES", ceiling.as_str()),
        (WATCH_FAIL_ENV, "1"),
    ];
    let mut ed = Ed::launch_bare(exe, shots, &env)?;
    ed.theme = &LIGHT;
    let mut w201 = Edge::default();
    // ルートの一覧が出るまで（その間の W-201 も数える）
    wait_f(&ed, 10_000, "the workspace root is listed", |f| {
        w201.feed(notice_is(f, "W-201"));
        f.tree
            .as_ref()
            .is_some_and(|t| t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded"))
    })?;
    ed.dock()?;
    focus_tree(&ed)?;
    let cx = Cx {
        ws: fx.workspace.clone(),
        outside: fx.outside.clone(),
        exe: exe.to_path_buf(),
    };
    let out = vec![ed.step("E208", |ed| e208_body(ed, &cx, &mut w201))];
    ed.finish();
    check_group(&out, &GROUP_D)?;
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// 入口

/// E184〜E208 を実行する（4 回の起動：起動直後・ツリー・タブ・監視の失敗）。起動できない・準備できない場合は Err（終了コード 2）。
/// 結果は ID 順
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    // 前回の異常終了の残り（試験用のデータフォルダ由来のごみ箱の項目）を先に消す
    if let Ok(g) = recyclebin::data_guard() {
        let _ = g.purge();
    }
    let mut steps = Vec::new();
    steps.extend(group_a(exe, shots)?);
    steps.extend(group_b(exe, shots)?);
    steps.extend(group_c(exe, shots)?);
    steps.extend(group_d(exe, shots)?);
    steps.sort_by_key(|s| s.id);
    let got: Vec<&str> = steps.iter().map(|s| s.id).collect();
    if got != STEP_IDS {
        return Err(format!("internal: ran {got:?}, expected {STEP_IDS:?}"));
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(w: i32, h: i32, f: impl Fn(i32, i32) -> u32) -> Shot {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        Shot::from_pixels((0, 0), w, h, px)
    }

    #[test]
    fn steps_are_e184_to_e208_in_order() {
        assert_eq!(STEP_IDS.len(), 25);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 184 + i));
        }
    }

    #[test]
    fn launch_groups_partition_the_steps() {
        let mut all: Vec<&str> = GROUP_A
            .iter()
            .chain(&GROUP_B)
            .chain(&GROUP_C)
            .chain(&GROUP_D)
            .copied()
            .collect();
        all.sort_unstable();
        assert_eq!(all, STEP_IDS);
        assert_eq!(GROUP_A, ["E184"]);
        assert_eq!(GROUP_D, ["E208"]);
    }

    #[test]
    fn numbered_lines_have_the_requested_shape() {
        let s = numbered_lines("t", 30, true);
        assert_eq!(s.lines().count(), 30);
        assert!(s.ends_with('\n'));
        assert!(s.lines().all(|l| l.chars().count() >= 5));
        let t = numbered_lines("t", 3, false);
        assert_eq!(t.lines().count(), 3);
        assert!(!t.ends_with('\n'));
        assert_ne!(numbered_lines("a", 3, true), numbered_lines("b", 3, true));
    }

    #[test]
    fn invalid_content_is_not_utf8() {
        assert!(String::from_utf8(invalid_utf8()).is_err());
    }

    #[test]
    fn w201_edges_count_appearances() {
        let mut e = Edge::default();
        for on in [false, true, true, false, false, true] {
            e.feed(on);
        }
        assert_eq!(e.n, 2);
    }

    #[test]
    fn monitor_counts_forbidden_things() {
        use crate::probe::{TabOps, TreeInfo, TreeRow};
        let row = |n: &str, d: u64| TreeRow {
            name: n.into(),
            depth: d,
            ..Default::default()
        };
        let mut f = Full {
            tree: Some(TreeInfo {
                rows: vec![row("src", 1), row("a.rs", 2), row("a.rs.tmp-0001", 2)],
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut m = Mon::default();
        m.see(&f);
        assert_eq!((m.probes, m.temp_rows, m.dup_rows), (1, 1, 0));
        f.tree.as_mut().unwrap().rows.push(row("a.rs", 2));
        f.tab_ops.push(TabOps {
            conflict: true,
            ..Default::default()
        });
        f.notice = Some("I-001".into());
        let mut m = Mon::default();
        m.see(&f);
        assert_eq!((m.dup_rows, m.conflicts, m.i001), (1, 1, 1));
        assert!(!m.clean());
        assert!(Mon::default().clean());
    }

    #[test]
    fn bar_pixels_need_the_background_and_the_warning_edge() {
        let bar = ConflictBarInfo {
            visible: true,
            busy: false,
            keep: (100, 10, 60, 20),
            reload: (170, 10, 60, 20),
        };
        // 背景で塗り、左端に warning の帯（幅 3）
        let ok = shot(300, 40, |x, y| {
            if (0..3).contains(&x) && (5..35).contains(&y) {
                WARNING_LIGHT
            } else {
                BAR_BG_LIGHT
            }
        });
        assert!(bar_pixels(&ok, &bar, 1.0).is_ok());
        // 背景が違う
        let plain = shot(300, 40, |_, _| 0xFFFFFF);
        assert!(bar_pixels(&plain, &bar, 1.0).is_err());
        // 帯が無い
        let no_edge = shot(300, 40, |_, _| BAR_BG_LIGHT);
        assert!(bar_pixels(&no_edge, &bar, 1.0).is_err());
        // バーが出ていない
        let hidden = ConflictBarInfo {
            visible: false,
            ..bar
        };
        assert!(bar_pixels(&ok, &hidden, 1.0).is_err());
    }

    #[test]
    fn force_overflow_message_is_wm_app_0x53() {
        assert_eq!(WM_FORCE_WATCH_OVERFLOW, 0x8053);
    }

    #[test]
    fn tool_writes_are_followed_by_a_qpc() {
        let dir = std::env::temp_dir().join(format!("ulide-e2e-watch-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.txt");
        let t0 = proc::qpc();
        let t1 = tool_write(&p, "abc\n").unwrap();
        assert!(t1 >= t0);
        assert_eq!(disk_hash(&p).unwrap(), text_hash("abc\n"));
        let _ = fs::remove_dir_all(&dir);
    }
}
