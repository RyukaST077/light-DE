//! `ulide-perf e2e --only exit`：E285〜E299（specs/015-exit-multi-instance/contracts/perf-cli.md §1）。
//!
//! 終了の確認（C-001・C-002）と保存の流れ（C-006・E-104・保存先の選択）、終了の速さ、複数のウィンドウの退避を実アプリで検証する。
//! 判定は probe の `dialog`・`exiting`・`tabs`（未保存・内容のハッシュ・conflict）、TaskDialog の有無と所有者、
//! プロセスの状態（IDE・シェル・子の生死）、データ領域の `recovery\` のファイル、保存したファイルの内容。
//! TaskDialog の文言は DirectUI で外から読めないので、ID と所有者で判定する（単位 #13 と同じ制約）。
//!
//! すべての起動は使い捨てのデータ領域（`LOCALAPPDATA` を渡す）で行い、利用者の本物のデータ領域には触れない。
//! 失敗しても IDE（`Ide::drop`）と、記録した子プロセス（`Sweep`）を片付ける。
//! 各ステップは独立（新しいデータ領域・新しい IDE）。

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowTextW, IsWindow, IsWindowVisible, PostMessageW, WM_CLOSE,
};

use crate::dialog::{self, Answer};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_recovery::{
    contains_bytes, edit_and_snapshot, edit_tab, expect_no_dialog, instances, kill, launch,
    open_file, pause, press_restore, quiet_menu, rcv, tdirty, thash, typ, wait_c003, wait_f,
    wait_restored, wait_written,
};
use crate::e2e_term::{Term, count_named, kill_pid, prepare_tc, wait_gone};
use crate::fixtures::{self, DataArea, RcDir};
use crate::input::{self, Mods};
use crate::probe::{Full, fnv1a};
use crate::proc;

/// この単位のステップ（15 個）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 15] = [
    "E285", "E286", "E287", "E288", "E289", "E290", "E291", "E292", "E293", "E294", "E295", "E296",
    "E297", "E298", "E299",
];

/// 終了を待つ上限（通常の終了：SC のうち 2 秒の E285 は別に判定）
const EXIT_MS: u64 = 5000;
/// 確定した終了で、ウィンドウが消えるまでの上限（E295）
const GONE_MS: u64 = 300;
/// 試験用の子（`termchild ignore-close`）が準備できたときに出す行
const TC_READY_ROW: &str = "READY";
/// 保存する文字列（内容の判定の目印。ASCII）
const MARK: &str = "EXITMARK";
/// 外部が書く内容（E294）
const EXTERNAL: &[u8] = b"external change for E294\n";

// ---------------------------------------------------------------------------------------------
// 純粋な判定（単体テストの対象）

/// 保存先の選択の題名が「「<名前>」を保存」か
pub fn save_as_title_ok(title: &str, name: &str) -> bool {
    title.contains(&format!("「{name}」")) && title.contains("保存")
}

/// 2 つのファイル一覧（名前・内容のハッシュ）が「変わっていない」か。
/// IDE 自身が退避を書き直した（`rewritten`）なら、内容は変わりうるので名前の集合だけを比べる
pub fn files_unchanged(a: &[(String, u64)], b: &[(String, u64)], rewritten: bool) -> bool {
    if rewritten {
        let names = |v: &[(String, u64)]| v.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
        names(a) == names(b)
    } else {
        a == b
    }
}

/// 経過 `ms` が上限以内か（NaN は不合格）
pub fn within_ms(ms: f64, limit: u64) -> bool {
    ms.is_finite() && ms <= limit as f64
}

/// 新しく増えたフォルダ（`before` に無く `after` にある）
pub fn new_dirs(before: &[PathBuf], after: &[PathBuf]) -> Vec<PathBuf> {
    after
        .iter()
        .filter(|p| !before.contains(p))
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------------------------
// 道具

fn mk(id: &'static str, r: R) -> Step {
    Step {
        id,
        pass: r.is_ok(),
        detail: match r {
            Ok(d) | Err(d) => d,
        },
    }
}

fn ensure(cond: bool, msg: impl FnOnce() -> String) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg()) }
}

/// 試験が起動した子（記録した PID と名前）を、失敗しても残さない
#[derive(Default)]
pub(crate) struct Sweep(pub(crate) Vec<(u32, String)>);

impl Drop for Sweep {
    fn drop(&mut self) {
        let all = proc::list_processes();
        for (pid, name) in &self.0 {
            if all.iter().any(|(p, _, n)| p == pid && n == name) {
                let _ = kill_pid(*pid);
            }
        }
    }
}

struct Cx<'a> {
    exe: &'a Path,
    shots: Option<&'a Path>,
    /// `termchild` を呼ぶ実行ファイル
    tc: &'a Path,
    home: &'a str,
}

/// 使い捨てのデータ領域で IDE を起動する（シェルのプロンプトは `$P$G`）
fn start<'a>(cx: &Cx<'a>, area: &DataArea) -> Result<Ed<'a>, String> {
    launch(cx.exe, cx.shots, area, &[("PROMPT", "$P$G")])
}

fn term<'a>(cx: &Cx<'_>, ed: Ed<'a>) -> Term<'a> {
    Term {
        ed,
        tc: cx.tc.to_path_buf(),
        home: cx.home.to_owned(),
    }
}

fn alive(ed: &Ed) -> bool {
    !ed.ide.wait_exit(0)
}

fn alt_f4(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::ALT, VK_F4);
    Ok(())
}

/// probe の `dialog` が `id`（`exiting` が指定されていればそれ）で、メインのウィンドウが所有する TaskDialog が出ている
fn expect_dialog(ed: &Ed, id: &str, exiting: Option<u8>) -> Result<String, String> {
    let f = wait_f(ed, WAIT_MS, &format!("{id} shown"), |f| {
        f.dialog_is(id) && exiting.is_none_or(|e| f.exiting == e)
    })?;
    let td = dialog::wait_task_dialog_of(&ed.ide, ed.ide.hwnd, Duration::from_secs(3))
        .ok_or_else(|| format!("{id}: no TaskDialog owned by the main window"))?;
    Ok(format!(
        "{id} (exiting {}) with a TaskDialog owned by the main window (hwnd {:#x})",
        f.exiting, td.0 as usize
    ))
}

/// 表示と Alt キーの有効化が落ち着くのを待ってから答える
fn press(ed: &Ed, how: Answer) {
    pause(150);
    how.send(&ed.ide);
}

/// ダイアログが消え、終了の流れが止まった（`exiting` 0）。IDE が生きている
fn settled_alive(ed: &Ed, what: &str) -> Result<Full, String> {
    let f = wait_f(ed, WAIT_MS, what, |f| f.dialog.is_none() && f.exiting == 0)?;
    ensure(alive(ed), || format!("{what}: the IDE exited"))?;
    Ok(f)
}

/// 終了を見張った結果
struct Watch {
    exited: bool,
    ms: f64,
    /// 一度でも見えたダイアログの ID（TaskDialog のウィンドウだけが見えたなら `<TaskDialog>`）
    dialogs: Vec<String>,
    max_exiting: u8,
}

impl Watch {
    fn quiet(&self) -> bool {
        self.dialogs.is_empty() && self.max_exiting == 0
    }
    fn brief(&self) -> String {
        format!(
            "exited {} after {:.0} ms, dialogs seen {:?}, max exiting {}",
            self.exited, self.ms, self.dialogs, self.max_exiting
        )
    }
}

/// `limit_ms` まで、IDE が終わるのを 20 ms ごとに見張る（probe の `dialog`・`exiting` と TaskDialog の有無を記録）
fn watch_exit(ed: &Ed, limit_ms: u64) -> Watch {
    let t0 = Instant::now();
    let mut w = Watch {
        exited: false,
        ms: 0.0,
        dialogs: Vec::new(),
        max_exiting: 0,
    };
    loop {
        if ed.ide.wait_exit(0) {
            w.exited = true;
            break;
        }
        if let Some(f) = ed.win.probe_full(ed.ide.hwnd, 0) {
            if let Some(d) = f.dialog
                && !w.dialogs.contains(&d)
            {
                w.dialogs.push(d);
            }
            w.max_exiting = w.max_exiting.max(f.exiting);
        }
        if dialog::task_dialog(&ed.ide).is_some() && !w.dialogs.iter().any(|d| d == "<TaskDialog>")
        {
            w.dialogs.push("<TaskDialog>".to_string());
        }
        if t0.elapsed() >= Duration::from_millis(limit_ms) {
            break;
        }
        sleep(Duration::from_millis(20));
    }
    w.ms = t0.elapsed().as_secs_f64() * 1000.0;
    w
}

/// `recovery\` の下のインスタンスのフォルダ（名前順）
fn rec_dirs(area: &DataArea) -> Vec<PathBuf> {
    instances(area)
}

/// フォルダの直下の（名前、内容のハッシュ）を名前順に。読めないもの（`lock`）は含めない
fn folder_files(dir: &Path) -> Vec<(String, u64)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<(String, u64)> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| {
            let b = fs::read(e.path()).ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), fnv1a(&b)))
        })
        .collect();
    v.sort();
    v
}

/// すべてのインスタンスのフォルダのどれかのファイルに `needle` が含まれるか
fn recovery_has(area: &DataArea, needle: &[u8]) -> bool {
    rec_dirs(area).iter().any(|d| {
        fs::read_dir(d).is_ok_and(|rd| {
            rd.flatten()
                .any(|e| fs::read(e.path()).is_ok_and(|b| contains_bytes(&b, needle)))
        })
    })
}

fn disk_has(p: &Path, needle: &str) -> bool {
    fs::read(p).is_ok_and(|b| contains_bytes(&b, needle.as_bytes()))
}

fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: 他のプロセスのウィンドウの題名を自分の配列へ
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// ウィンドウが見えなくなる（または無くなる）まで最大 `limit_ms`。かかった ms
fn wait_hidden(hwnd: HWND, t0: Instant, limit_ms: u64) -> Option<f64> {
    loop {
        // SAFETY: ウィンドウのハンドルの問い合わせだけ
        let gone = unsafe { !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() };
        if gone {
            return Some(t0.elapsed().as_secs_f64() * 1000.0);
        }
        if t0.elapsed() >= Duration::from_millis(limit_ms) {
            return None;
        }
        sleep(Duration::from_millis(2));
    }
}

/// 準備ファイル `a.rs` を開いて 1 つ目のタブにし、少し落ち着かせる
fn open_a(ed: &Ed, rc: &RcDir) -> Result<(), String> {
    open_file(ed, &rc.path("a.rs"), "a.rs")?;
    pause(300);
    Ok(())
}

/// タブ `name` に `text` を入力して未保存にし、退避が済むまで待つ。（入力の後の内容のハッシュ）
fn dirty_and_snap(ed: &Ed, name: &str, text: &str) -> Result<u64, String> {
    let f = edit_and_snapshot(ed, name, text)?;
    thash(&f, name).ok_or_else(|| format!("{name}: no tab hash"))
}

// ---------------------------------------------------------------------------------------------
// ステップ：確認と保存

fn e285(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    alt_f4(&ed)?;
    let w = watch_exit(&ed, 2000);
    let n = rec_dirs(&area).len();
    let d = format!("{} ; recovery folders {n}", w.brief());
    ensure(w.exited && w.quiet() && w.ms <= 2000.0 && n == 0, || {
        d.clone()
    })?;
    Ok(d)
}

fn e286(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    edit_tab(&ed, "a.rs", MARK)?;
    alt_f4(&ed)?;
    let d = expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Esc);
    settled_alive(&ed, "Esc on C-001")?;
    kill(ed);
    Ok(d)
}

fn e287(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    edit_tab(&ed, "a.rs", MARK)?;
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Alt(VK_S));
    let w = watch_exit(&ed, EXIT_MS);
    let saved = disk_has(&rc.path("a.rs"), MARK);
    let n = rec_dirs(&area).len();
    let d = format!(
        "{} ; file has the edit {saved} ; recovery folders {n}",
        w.brief()
    );
    ensure(w.exited && saved && n == 0, || d.clone())?;
    Ok(d)
}

fn e288(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let before = fs::read(rc.path("a.rs")).map_err(|e| format!("read a.rs: {e}"))?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    edit_and_snapshot(&ed, "a.rs", MARK)?;
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::ALT_N);
    let w = watch_exit(&ed, EXIT_MS);
    let after = fs::read(rc.path("a.rs")).map_err(|e| format!("read a.rs: {e}"))?;
    let n = rec_dirs(&area).len();
    let d1 = format!(
        "{} ; file hash unchanged {} ; recovery folders {n}",
        w.brief(),
        fnv1a(&before) == fnv1a(&after)
    );
    ensure(w.exited && before == after && n == 0, || d1.clone())?;
    // 同じデータ領域で起動し直す：C-003 が出ない
    let again = start(cx, &area)?;
    let r = expect_no_dialog(&again, 5000, "no C-003 after discard-and-exit");
    kill(again);
    r?;
    Ok(format!("{d1} ; relaunch: no C-003 in 5 s"))
}

fn e289(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    let f0 = edit_tab(&ed, "a.rs", MARK)?;
    let h0 = thash(&f0, "a.rs");
    // Esc
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Esc);
    settled_alive(&ed, "Esc on C-001")?;
    quiet_menu(&ed)?;
    // × 相当（WM_CLOSE）
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    let td = dialog::task_dialog(&ed.ide).ok_or("the TaskDialog disappeared")?;
    pause(150);
    // SAFETY: 表示中の TaskDialog のハンドルへ
    unsafe {
        let _ = PostMessageW(Some(td), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    let f = settled_alive(&ed, "WM_CLOSE on C-001")?;
    ensure(
        tdirty(&f, "a.rs") && thash(&f, "a.rs") == h0 && f.exiting == 0,
        || {
            format!(
                "tab dirty {} hash same {}",
                tdirty(&f, "a.rs"),
                thash(&f, "a.rs") == h0
            )
        },
    )?;
    kill(ed);
    Ok("Esc and WM_CLOSE both cancel: IDE alive, tab dirty, hash same, exiting 0".into())
}

fn e290(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    edit_tab(&ed, "a.rs", MARK)?;
    ed.new_tab()?;
    typ(&ed, "UNTITLED290")?;
    // 新規タブの番号は起動時の空タブの扱いで変わるので、名前は決め打ちしない
    let f = wait_f(&ed, WAIT_MS, "the new tab is dirty", |f| {
        dirty_untitled(f).len() == 1
    })?;
    let un = dirty_untitled(&f).remove(0);
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Alt(VK_S));
    let dlg = dialog::wait_file_dialog(&ed.ide, Duration::from_secs(8))
        .ok_or("no save-as picker for the new tab")?;
    let title = window_text(dlg);
    let title_ok = save_as_title_ok(&title, &un);
    ensure(dialog::cancel_file_dialog(&ed.ide), || {
        "the save-as picker did not close on cancel".to_string()
    })?;
    let f = settled_alive(&ed, "cancelling the picker aborts the exit")?;
    let saved = disk_has(&rc.path("a.rs"), MARK);
    let d = format!(
        "picker title ok {title_ok}, a.rs saved {saved} dirty {}, {un} dirty {}",
        tdirty(&f, "a.rs"),
        tdirty(&f, &un)
    );
    ensure(
        title_ok && saved && !tdirty(&f, "a.rs") && tdirty(&f, &un),
        || d.clone(),
    )?;
    kill(ed);
    Ok(d)
}

/// 未保存の新規タブ（「無題-n」）の名前を並び順に
fn dirty_untitled(f: &Full) -> Vec<String> {
    f.tabs
        .iter()
        .filter(|t| t.dirty && t.name.starts_with("無題-"))
        .map(|t| t.name.clone())
        .collect()
}

fn e291(cx: &Cx) -> R {
    let area = DataArea::new()?;
    let ed = start(cx, &area)?;
    for i in 1..=12 {
        ed.new_tab()?;
        typ(&ed, &format!("T291-{i}"))?;
        wait_f(&ed, WAIT_MS, "the new tab is dirty", |f| {
            dirty_untitled(f).len() == i
        })?;
    }
    alt_f4(&ed)?;
    let d = expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Esc);
    let f = settled_alive(&ed, "Esc on C-001")?;
    let n = dirty_untitled(&f).len();
    ensure(n == 12, || {
        format!("dirty new tabs {n} of {} (want 12)", f.tabs.len())
    })?;
    kill(ed);
    Ok(format!(
        "12 dirty new tabs: {d}; Esc cancels (list formatting is unit-tested)"
    ))
}

/// 保存先に書けない（フォルダへの書き込みを拒否する）ファイルを `dir` に作る
fn denied_dir(rc: &RcDir, name: &str) -> Result<PathBuf, String> {
    let dir = rc.path(name);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    fs::write(dir.join("b.txt"), "b\n").map_err(|e| format!("b.txt: {e}"))?;
    Ok(dir)
}

fn e292(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let dir = denied_dir(&rc, "deny292")?;
    let ed = start(cx, &area)?;
    open_file(&ed, &dir.join("b.txt"), "b.txt")?;
    pause(300);
    edit_and_snapshot(&ed, "b.txt", MARK)?;
    // 保存先に書けなくする（`rc` より後に宣言して先に落とす）
    let _deny = fixtures::nowrite(&dir)?;
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Alt(VK_S));
    let e = expect_dialog(&ed, "E-104", None)?;
    press(&ed, Answer::Enter);
    let f = settled_alive(&ed, "E-104 closes and the exit is aborted")?;
    let kept = recovery_has(&area, MARK.as_bytes());
    ensure(tdirty(&f, "b.txt") && kept, || {
        format!(
            "tab dirty {} recovery has the content {kept}",
            tdirty(&f, "b.txt")
        )
    })?;
    kill(ed);
    Ok(format!(
        "{e}; IDE alive, tab dirty, recovery folder holds the content"
    ))
}

fn e293(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let dir = denied_dir(&rc, "deny293")?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    edit_tab(&ed, "a.rs", MARK)?;
    open_file(&ed, &dir.join("b.txt"), "b.txt")?;
    pause(300);
    edit_and_snapshot(&ed, "b.txt", MARK)?;
    let b_id = ed.full()?.tab("b.txt").map(|t| t.id);
    let _deny = fixtures::nowrite(&dir)?;
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Alt(VK_S));
    let f = wait_f(&ed, 8000, "E-104 for b.txt", |f| f.dialog_is("E-104"))?;
    // 対象のタブが分かるなら b.txt（分からなければ判定しない）
    let target_ok = f.dialog_target.is_none_or(|t| Some(t) == b_id);
    press(&ed, Answer::Enter);
    let f = settled_alive(&ed, "E-104 closes and the exit is aborted")?;
    let a_saved = disk_has(&rc.path("a.rs"), MARK);
    let d = format!(
        "a.rs saved {a_saved} dirty {}, b.txt dirty {}, E-104 target ok {target_ok}",
        tdirty(&f, "a.rs"),
        tdirty(&f, "b.txt")
    );
    ensure(
        a_saved && !tdirty(&f, "a.rs") && tdirty(&f, "b.txt") && target_ok,
        || d.clone(),
    )?;
    kill(ed);
    Ok(d)
}

fn e294(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = start(cx, &area)?;
    open_a(&ed, &rc)?;
    edit_tab(&ed, "a.rs", MARK)?;
    fs::write(rc.path("a.rs"), EXTERNAL).map_err(|e| format!("external write: {e}"))?;
    wait_f(&ed, 8000, "the conflict is detected", |f| {
        f.tab_ops("a.rs").is_some_and(|t| t.conflict)
    })?;
    alt_f4(&ed)?;
    expect_dialog(&ed, "C-001", Some(1))?;
    press(&ed, Answer::Alt(VK_S));
    let c = expect_dialog(&ed, "C-006", None)?;
    press(&ed, Answer::Esc);
    let f = settled_alive(&ed, "Esc on C-006 aborts the exit")?;
    let disk = fs::read(rc.path("a.rs")).map_err(|e| format!("read a.rs: {e}"))?;
    ensure(disk == EXTERNAL && tdirty(&f, "a.rs"), || {
        format!(
            "disk is the external content {} tab dirty {}",
            disk == EXTERNAL,
            tdirty(&f, "a.rs")
        )
    })?;
    kill(ed);
    Ok(format!(
        "{c}; Esc keeps the external content on disk, tab dirty, IDE alive"
    ))
}

// ---------------------------------------------------------------------------------------------
// ステップ：ターミナル

fn e295(cx: &Cx) -> R {
    let area = DataArea::new()?;
    let mut sweep = Sweep::default();
    let tm = term(cx, start(cx, &area)?);
    tm.ensure_open()?;
    tm.run("ping -n 60 127.0.0.1")?;
    sleep(Duration::from_millis(1500));
    let rec = tm.descendants();
    sweep.0 = rec.clone();
    ensure(count_named(&rec, "PING.EXE") == 1, || {
        "ping is not running in the terminal".to_string()
    })?;
    // キャンセル
    alt_f4(&tm.ed)?;
    let d1 = expect_dialog(&tm.ed, "C-002", Some(3))?;
    press(&tm.ed, Answer::Esc);
    settled_alive(&tm.ed, "Esc on C-002")?;
    ensure(count_named(&tm.descendants(), "PING.EXE") == 1, || {
        "ping ended after cancelling".to_string()
    })?;
    quiet_menu(&tm.ed)?;
    // 終了する
    alt_f4(&tm.ed)?;
    expect_dialog(&tm.ed, "C-002", Some(3))?;
    pause(150);
    if let Some(td) = dialog::task_dialog(&tm.ed.ide) {
        input::ensure_foreground(td);
    }
    let hwnd = tm.ed.ide.hwnd;
    let t0 = Instant::now();
    input::chord_now(Mods::ALT, VK_E);
    let gone = wait_hidden(hwnd, t0, 2000);
    let left = wait_gone(&rec, t0);
    let exited = tm.ed.ide.wait_exit(500);
    let d = format!(
        "{d1}; Esc kept IDE and ping; Alt+E: window gone after {gone:?} ms (limit {GONE_MS}), IDE exited {exited}, left after 4 s {left:?}"
    );
    ensure(
        gone.is_some_and(|ms| within_ms(ms, GONE_MS)) && exited && left.is_empty(),
        || d.clone(),
    )?;
    Ok(d)
}

fn e296(cx: &Cx) -> R {
    let area = DataArea::new()?;
    let mut sweep = Sweep::default();
    let tm = term(cx, start(cx, &area)?);
    tm.ensure_open()?;
    tm.run(&tm.tc_cmd("ignore-close"))?;
    tm.wait_t("READY", WAIT_MS, |t| t.row_hash.contains(&h(TC_READY_ROW)))?;
    let rec = tm.descendants();
    sweep.0 = rec.clone();
    ensure(rec.len() >= 2, || {
        format!(
            "expected the shell and the test program, found {}",
            rec.len()
        )
    })?;
    alt_f4(&tm.ed)?;
    expect_dialog(&tm.ed, "C-002", Some(3))?;
    pause(150);
    if let Some(td) = dialog::task_dialog(&tm.ed.ide) {
        input::ensure_foreground(td);
    }
    let t0 = Instant::now();
    input::chord_now(Mods::ALT, VK_E);
    let exited = tm.ed.ide.wait_exit(4000);
    let left = wait_gone(&rec, t0);
    let d = format!(
        "unresponsive child: IDE exited {exited} ({:.0} ms), still alive after 4 s {left:?} (of {} recorded)",
        t0.elapsed().as_secs_f64() * 1000.0,
        rec.len()
    );
    ensure(exited && left.is_empty(), || d.clone())?;
    Ok(d)
}

fn e297(cx: &Cx) -> R {
    let area = DataArea::new()?;
    let mut sweep = Sweep::default();
    let tm = term(cx, start(cx, &area)?);
    tm.ensure_open()?;
    let rec = tm.descendants();
    sweep.0 = rec.clone();
    ensure(!rec.is_empty(), || "no shell process".to_string())?;
    alt_f4(&tm.ed)?;
    let t0 = Instant::now();
    let w = watch_exit(&tm.ed, 4000);
    let left = wait_gone(&rec, t0);
    let d = format!("{} ; shell left after 4 s {left:?}", w.brief());
    ensure(w.exited && w.quiet() && left.is_empty(), || d.clone())?;
    Ok(d)
}

fn e298(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let mut sweep = Sweep::default();
    let tm = term(cx, start(cx, &area)?);
    open_a(&tm.ed, &rc)?;
    edit_and_snapshot(&tm.ed, "a.rs", MARK)?;
    tm.ensure_open()?;
    tm.run("ping -n 60 127.0.0.1")?;
    sleep(Duration::from_millis(1500));
    let rec = tm.descendants();
    sweep.0 = rec.clone();
    ensure(count_named(&rec, "PING.EXE") == 1, || {
        "ping is not running in the terminal".to_string()
    })?;
    let dirs0 = rec_dirs(&area);
    ensure(dirs0.len() == 1, || {
        format!("expected 1 recovery folder, found {}", dirs0.len())
    })?;
    let w0 = rcv(&tm.ed.full()?)?.writes;
    let files0 = folder_files(&dirs0[0]);
    alt_f4(&tm.ed)?;
    let d1 = expect_dialog(&tm.ed, "C-001", Some(1))?;
    press(&tm.ed, Answer::ALT_N);
    let d2 = expect_dialog(&tm.ed, "C-002", Some(3))?;
    press(&tm.ed, Answer::Esc);
    let f = settled_alive(&tm.ed, "Esc on C-002")?;
    let files1 = folder_files(&dirs0[0]);
    let rewritten = rcv(&f)?.writes != w0;
    let same = files_unchanged(&files0, &files1, rewritten);
    let d = format!(
        "{d1}; Alt+N -> {d2}; Esc: tab dirty {}, ping alive {}, recovery files unchanged {same} ({} files)",
        tdirty(&f, "a.rs"),
        count_named(&tm.descendants(), "PING.EXE") == 1,
        files1.len()
    );
    ensure(
        tdirty(&f, "a.rs")
            && count_named(&tm.descendants(), "PING.EXE") == 1
            && same
            && rec_dirs(&area) == dirs0,
        || d.clone(),
    )?;
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// ステップ：複数のウィンドウ

fn e299(cx: &Cx) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    // A：無題のタブに書いて退避が済むまで
    let a = start(cx, &area)?;
    a.new_tab()?;
    let a_hash = dirty_and_snap(&a, "無題-1", "CONTENT-OF-A-299")?;
    let dirs_a = rec_dirs(&area);
    ensure(dirs_a.len() == 1, || {
        format!("A: expected 1 recovery folder, found {}", dirs_a.len())
    })?;
    let dir_a = dirs_a[0].clone();
    // B：別のファイルを編集して保存
    let b = start(cx, &area)?;
    open_file(&b, &rc.path("crlf.txt"), "crlf.txt")?;
    pause(300);
    edit_and_snapshot(&b, "crlf.txt", "B1-")?;
    input::chord(Mods::CTRL, VK_S);
    wait_f(&b, WAIT_MS, "B saves", |f| {
        !tdirty(f, "crlf.txt") && f.dialog.is_none()
    })?;
    let dir_b = new_dirs(std::slice::from_ref(&dir_a), &rec_dirs(&area))
        .into_iter()
        .next()
        .ok_or("B has no recovery folder of its own")?;
    let b_files0 = folder_files(&dir_b);
    let b_w0 = rcv(&b.full()?)?.writes;
    // A を強制終了
    kill(a);
    pause(500);
    ensure(dir_a.exists(), || {
        "A's folder disappeared after the kill".to_string()
    })?;
    let rewritten = rcv(&b.full()?)?.writes != b_w0;
    ensure(
        files_unchanged(&b_files0, &folder_files(&dir_b), rewritten),
        || "B's recovery folder changed when A was killed".to_string(),
    )?;
    // B は続けて使える
    let hb = b.full()?.p.hash;
    typ(&b, "B2-")?;
    wait_f(&b, WAIT_MS, "B types after A was killed", |f| {
        f.p.hash != hb
    })?;
    input::chord(Mods::CTRL, VK_S);
    wait_f(&b, WAIT_MS, "B saves after A was killed", |f| {
        !tdirty(f, "crlf.txt") && f.dialog.is_none()
    })?;
    let b_files1 = folder_files(&dir_b);
    // C：A の内容だけの C-003
    let b_base_w = rcv(&b.full()?)?.writes;
    let c = start(cx, &area)?;
    let fc = wait_c003(&c, 1, 10_000)?;
    press_restore(&c);
    let restored = wait_restored(&c, 1)?;
    let c_has_a = restored.tab_ops.iter().any(|t| t.hash == Some(a_hash));
    ensure(c_has_a, || {
        "C's restored tab does not have A's content".to_string()
    })?;
    wait_written(&c, rcv(&restored)?.writes, 8000).ok();
    let b_files2 = folder_files(&dir_b);
    let b_rewritten = rcv(&b.full()?)?.writes != b_base_w;
    ensure(
        files_unchanged(&b_files1, &b_files2, b_rewritten) && !b_files2.is_empty(),
        || "B's recovery folder changed by C's launch".to_string(),
    )?;
    // B の通常の終了（保存せずに終了）：C のフォルダは消えない
    let before = rec_dirs(&area);
    typ(&b, "B3-")?;
    wait_f(&b, WAIT_MS, "B is dirty again", |f| tdirty(f, "crlf.txt"))?;
    alt_f4(&b)?;
    expect_dialog(&b, "C-001", Some(1))?;
    press(&b, Answer::ALT_N);
    let w = watch_exit(&b, EXIT_MS);
    let after = rec_dirs(&area);
    let others: Vec<PathBuf> = before.iter().filter(|p| **p != dir_b).cloned().collect();
    let d = format!(
        "C-003 shown with {} candidate (A only), restored tab has A's content; B kept working after A was killed; B exit: {}; folders before {} after {} (B's own removed {})",
        rcv(&fc)?.candidates,
        w.brief(),
        before.len(),
        after.len(),
        !after.contains(&dir_b)
    );
    kill(c);
    ensure(
        w.exited && !after.contains(&dir_b) && after == others && !after.is_empty(),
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
    type F = for<'x, 'y> fn(&'x Cx<'y>) -> R;
    let steps: [(&'static str, F); 15] = [
        ("E285", e285),
        ("E286", e286),
        ("E287", e287),
        ("E288", e288),
        ("E289", e289),
        ("E290", e290),
        ("E291", e291),
        ("E292", e292),
        ("E293", e293),
        ("E294", e294),
        ("E295", e295),
        ("E296", e296),
        ("E297", e297),
        ("E298", e298),
        ("E299", e299),
    ];
    let mut out = Vec::new();
    for (id, f) in steps {
        let st = mk(id, f(&cx));
        eprintln!(
            "[exit] {} {} {}",
            st.id,
            if st.pass { "PASS" } else { "FAIL" },
            st.detail
        );
        out.push(st);
    }
    let _ = fs::remove_dir_all(tc.parent().unwrap_or(Path::new(".")));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_ids_are_e285_to_e299() {
        assert_eq!(STEP_IDS.len(), 15);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 285 + i));
        }
    }

    #[test]
    fn picker_title() {
        assert!(save_as_title_ok("「無題-1」を保存", "無題-1"));
        assert!(!save_as_title_ok("「無題-2」を保存", "無題-1"));
        assert!(!save_as_title_ok("開く", "無題-1"));
    }

    #[test]
    fn file_lists_compare() {
        let a = vec![("a".to_string(), 1u64), ("b".to_string(), 2)];
        let b = vec![("a".to_string(), 1u64), ("b".to_string(), 3)];
        assert!(files_unchanged(&a, &a, false));
        assert!(!files_unchanged(&a, &b, false));
        assert!(files_unchanged(&a, &b, true));
        assert!(!files_unchanged(&a, &a[..1], true));
    }

    #[test]
    fn time_limits() {
        assert!(within_ms(300.0, 300));
        assert!(!within_ms(300.1, 300));
        assert!(!within_ms(f64::NAN, 300));
    }

    #[test]
    fn new_folders() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(new_dirs(&[p("a")], &[p("a"), p("b")]), vec![p("b")]);
        assert!(new_dirs(&[p("a")], &[p("a")]).is_empty());
    }

    #[test]
    fn watch_is_quiet_only_without_dialogs() {
        let mut w = Watch {
            exited: true,
            ms: 10.0,
            dialogs: Vec::new(),
            max_exiting: 0,
        };
        assert!(w.quiet());
        w.max_exiting = 1;
        assert!(!w.quiet());
        w.max_exiting = 0;
        w.dialogs.push("C-001".into());
        assert!(!w.quiet());
    }

    #[test]
    fn sweep_ignores_unknown_processes() {
        // 存在しない PID・名前は何もしない
        drop(Sweep(vec![(u32::MAX - 1, "nosuch.exe".into())]));
    }
}
