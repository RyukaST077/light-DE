//! `ulide-perf e2e --only recovery`：E209〜E232（specs/011-recovery-errlog/contracts/perf-cli.md §2）。
//! 退避・復元・エラーログを実アプリで検証する。測定（recoveryperf・recoverykill）は `recoveryperf.rs`。
//!
//! 判定は probe（`recovery`・`errlog`・`tabs`・`dialog`・`notice`・`hash`）、データ領域のファイル（一覧・内容のハッシュ・更新日時・
//! `error*.log` の内容）、プロセスの状態（スレッドの数・終了コード）。「N 秒以内」は probe を 20 ms ごとに読んで判定する。
//! 強制終了は `TerminateProcess`。すべての起動は `DataArea`（`LOCALAPPDATA` を渡す）を使い、利用者の本物のデータ領域には触れない。
//! ACL の変更（`DenyGuard`）は変数の `Drop` で必ず戻す（宣言の順＝`area` より後に宣言して先に落とす）。
//!
//! 実行の単位（IDE の起動の組）：B＝E210〜E212、C＝E213・E214、H＝E219・E220、J＝E222〜E224 は同じプロセスで続ける。
//! それ以外のステップは独立に新しいデータ領域で行う。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::capture;
use crate::dialog::{self, Answer};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS};
use crate::e2e_ops::{focus_editor, thread_counts};
use crate::fixtures::{self, DataArea, Fixtures, RC_SECRET_PREFIX, RcDir};
use crate::input::{self, Mods};
use crate::layout::Panels;
use crate::probe::{ErrlogProbe, Full, ProbeWindow, RecoveryProbe};
use crate::proc::{self, Ide};
use ulide_core::buffer::fnv1a;
use ulide_core::recovery::manifest::{Manifest, parse_manifest};

/// この単位のステップ（24 個）
pub const STEP_IDS: [&str; 24] = [
    "E209", "E210", "E211", "E212", "E213", "E214", "E215", "E216", "E217", "E218", "E219", "E220",
    "E221", "E222", "E223", "E224", "E225", "E226", "E227", "E228", "E229", "E230", "E231", "E232",
];

/// probe を読む間隔
const POLL_MS: u64 = 20;
/// 「入力をやめて 6 秒」（退避は最後の編集の 5 秒後）
const SNAP_MS: u64 = 6000;
/// 退避・削除・走査を待つ上限
pub(crate) const LONG_MS: u64 = 10_000;
/// ローテーションの 1 世代の大きさ（`ulide_core::errlog::GEN_LIMIT`）
const GEN_LIMIT: usize = 500_000;
/// `UltraLightIDE\` の下のフォルダ名
const APP_DIR: &str = "UltraLightIDE";
/// `ULIDE_PERF_WATCH_OFF`（E209 の基準：単位 #10 の起動直後と同じ構成）
const WATCH_OFF_ENV: &str = "ULIDE_PERF_WATCH_OFF";

// ---------------------------------------------------------------------------------------------
// 純粋な判定・内容（単体テストの対象）

/// E212：最後の入力から 5.0〜6.0 秒
pub fn in_snapshot_window(ms: f64) -> bool {
    (5000.0..=6000.0).contains(&ms)
}

/// E231：`total` バイト（100 の倍数）の既存の行。1 行は 100 バイト（LF 込み）で `<tag>-<5 桁> xxx…` の形
pub fn fill_log(tag: &str, total: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(total);
    for i in 1..=total / 100 {
        let mut line = format!("{tag}-{i:05} ");
        while line.len() < 99 {
            line.push('x');
        }
        line.push('\n');
        out.extend_from_slice(line.as_bytes());
    }
    out
}

/// ログの `[module] <event>` の行（フレーム行は先頭が空白なので数えない）の数
pub fn count_events(log: &str, event: &str) -> usize {
    let key = format!("] {event}");
    log.lines()
        .filter(|l| !l.starts_with(' ') && l.contains(&key))
        .count()
}

/// `event` の行の直後に、フレーム行（`  #<n> …`）が 1 行以上続くか
pub fn event_has_frames(log: &str, event: &str) -> bool {
    let key = format!("] {event}");
    let mut it = log.lines().peekable();
    while let Some(l) = it.next() {
        if !l.starts_with(' ') && l.contains(&key) {
            return it.peek().is_some_and(|n| n.starts_with("  #"));
        }
    }
    false
}

/// `needle` を含むか（バイト列）
pub fn contains_bytes(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// 「無題-n」か
pub fn is_untitled(name: &str) -> bool {
    name.strip_prefix("無題-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

// ---------------------------------------------------------------------------------------------
// ステップの組み立て

fn mk(id: &'static str, r: R) -> Step {
    Step {
        id,
        pass: r.is_ok(),
        detail: match r {
            Ok(d) | Err(d) => d,
        },
    }
}

/// 起動の単位を実行する。単位の準備で失敗したら、まだ結果の無いステップを失敗にする
fn run_group(
    all: &mut Vec<Step>,
    ids: &[&'static str],
    f: impl FnOnce(&mut Vec<Step>) -> Result<(), String>,
) {
    let mut local = Vec::new();
    if let Err(e) = f(&mut local) {
        for id in ids {
            if !local.iter().any(|s| s.id == *id) {
                local.push(Step {
                    id,
                    pass: false,
                    detail: format!("not run: {e}"),
                });
            }
        }
    }
    all.extend(local);
}

/// 前のステップの失敗で残ったダイアログを片付けてから実行する
fn rstep(ed: &Ed, id: &'static str, f: impl FnOnce() -> R) -> Step {
    ed.recover();
    mk(id, f())
}

// ---------------------------------------------------------------------------------------------
// データ領域・ファイル

fn app_dir(area: &DataArea) -> PathBuf {
    area.path().join(APP_DIR)
}

pub(crate) fn rec_root(area: &DataArea) -> PathBuf {
    app_dir(area).join("recovery")
}

fn logs_dir(area: &DataArea) -> PathBuf {
    app_dir(area).join("logs")
}

/// `recovery\` の下のインスタンスのフォルダ（名前順）
pub(crate) fn instances(area: &DataArea) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(rec_root(area)) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

/// インスタンスのフォルダがちょうど 1 つあること
pub(crate) fn only_instance(area: &DataArea) -> Result<PathBuf, String> {
    let v = instances(area);
    match v.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(format!(
            "expected exactly 1 instance folder under recovery\\, found {}",
            v.len()
        )),
    }
}

/// フォルダの直下のファイルの（大きさ、更新日時、内容のハッシュ）。`lock` のように読めないものはハッシュ None
pub(crate) type Snap = BTreeMap<String, (u64, Option<SystemTime>, Option<u64>)>;

pub(crate) fn dir_snap(dir: &Path) -> Snap {
    let mut m = Snap::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return m;
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let meta = fs::metadata(&p).ok();
        let hash = fs::read(&p).ok().map(|b| fnv1a(&b));
        m.insert(
            e.file_name().to_string_lossy().into_owned(),
            (
                meta.as_ref().map_or(0, |x| x.len()),
                meta.and_then(|x| x.modified().ok()),
                hash,
            ),
        );
    }
    m
}

/// 更新日時を除いた比べ方（名前・大きさ・ハッシュ）
pub(crate) fn snap_content(s: &Snap) -> BTreeMap<String, (u64, Option<u64>)> {
    // `lock` は持ち主が生きている間は読めない（ハッシュ None）ので比べない
    s.iter()
        .filter(|(k, _)| *k != "lock")
        .map(|(k, v)| (k.clone(), (v.0, v.2)))
        .collect()
}

/// `tab-<n>.bin`（名前順）
fn bins(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("tab-") && n.ends_with(".bin"))
        })
        .collect();
    v.sort();
    v
}

fn manifest_of(dir: &Path) -> Result<Manifest, String> {
    let id = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = fs::read(dir.join("manifest.toml")).map_err(|e| format!("manifest.toml: {e}"))?;
    parse_manifest(&bytes, &id)
        .map(|r| r.0)
        .map_err(|e| format!("manifest.toml: {e:?}"))
}

fn file_hash(p: &Path) -> Result<u64, String> {
    fs::read(p).map(|b| fnv1a(&b)).map_err(|e| {
        format!(
            "reading {}: {e}",
            p.file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned())
        )
    })
}

/// フォルダの中のファイル・フォルダの総数（再帰）
fn count_all(dir: &Path) -> usize {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| {
            let p = e.path();
            1 + if p.is_dir() { count_all(&p) } else { 0 }
        })
        .sum()
}

/// `logs\error.log` の中身（無ければ空）
fn read_log(area: &DataArea, name: &str) -> String {
    fs::read(logs_dir(area).join(name))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// `logs\` のすべてのファイルに `needle` が無いこと。（調べたファイルの数）
fn logs_free_of(area: &DataArea, needle: &str) -> Result<usize, String> {
    let Ok(rd) = fs::read_dir(logs_dir(area)) else {
        return Ok(0);
    };
    let mut n = 0;
    for e in rd.flatten() {
        if let Ok(b) = fs::read(e.path()) {
            n += 1;
            if contains_bytes(&b, needle.as_bytes()) {
                return Err(format!(
                    "{} contains the secret marker",
                    e.file_name().to_string_lossy()
                ));
            }
        }
    }
    Ok(n)
}

// ---------------------------------------------------------------------------------------------
// probe の読み取り・待ち

pub(crate) fn rcv(f: &Full) -> Result<RecoveryProbe, String> {
    f.recovery
        .ok_or_else(|| "the probe has no `recovery`".to_string())
}

fn errl(f: &Full) -> Result<ErrlogProbe, String> {
    f.errlog
        .ok_or_else(|| "the probe has no `errlog`".to_string())
}

pub(crate) fn thash(f: &Full, name: &str) -> Option<u64> {
    f.tab_ops(name).and_then(|t| t.hash)
}

pub(crate) fn tdirty(f: &Full, name: &str) -> bool {
    f.tab(name).is_some_and(|t| t.dirty)
}

fn notice_is(f: &Full, id: &str) -> bool {
    f.notice.as_deref() == Some(id)
}

/// （名前、`hash`）をタブの並びで
fn tab_hashes(f: &Full) -> Vec<(String, u64)> {
    f.tabs
        .iter()
        .filter_map(|t| thash(f, &t.name).map(|h| (t.name.clone(), h)))
        .collect()
}

/// 失敗の detail 用の要約（数・真偽・ID だけ。内容は含めない）
pub(crate) fn wb(f: &Full) -> String {
    let r = f.recovery.map_or("none".to_string(), |r| {
        format!(
            "enabled={} dir={} entries={} armed={} fires={} writes={} removes={} failures={} pending={} in_flight={} candidates={} scan_done={}",
            r.enabled, r.dir, r.entries, r.armed, r.timer_fires, r.writes, r.removes, r.failures, r.pending, r.in_flight, r.candidates, r.scan_done
        )
    });
    format!(
        "{}; recovery [{r}]; errlog {:?}; dialog {:?}; notice {:?}",
        f.tabs_brief(),
        f.errlog,
        f.dialog,
        f.notice
    )
}

fn qms(t0: i64) -> f64 {
    proc::qpc_ms(t0, proc::qpc())
}

pub(crate) fn pause(ms: u64) {
    sleep(Duration::from_millis(ms));
}

/// `t0`（QPC）から `limit_ms` 以内に `pred` が最初に成り立つまで 20 ms ごとに probe を読む。（成り立った時の probe、`t0` からの ms）
fn settle(
    ed: &Ed,
    t0: i64,
    limit_ms: u64,
    what: &str,
    mut pred: impl FnMut(&Full) -> bool,
) -> Result<(Full, f64), String> {
    let mut last: Option<Full> = None;
    let mut misses = 0;
    loop {
        match ed.full() {
            Ok(f) => {
                let ms = qms(t0);
                if pred(&f) {
                    return Ok((f, ms));
                }
                last = Some(f);
            }
            Err(_) => misses += 1,
        }
        if qms(t0) > limit_ms as f64 {
            return Err(format!(
                "{what}: not reached within {limit_ms} ms ({misses} probe misses; {})",
                last.map_or("probe did not answer".into(), |f| wb(&f))
            ));
        }
        pause(POLL_MS);
    }
}

/// 今から `ms` 以内に `pred` が成り立つまで待つ
pub(crate) fn wait_f(
    ed: &Ed,
    ms: u64,
    what: &str,
    pred: impl FnMut(&Full) -> bool,
) -> Result<Full, String> {
    settle(ed, proc::qpc(), ms, what, pred).map(|r| r.0)
}

/// `ms` の間 `bad` が一度も成り立たないこと（成り立ったら Err）。`see` に全部の probe を渡す。最後の probe を返す
fn hold(
    ed: &Ed,
    ms: u64,
    every_ms: u64,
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
        pause(every_ms);
    }
}

/// 退避が済むまで（`writes` が `from` より増え、書く物が残っていない）
pub(crate) fn wait_written(ed: &Ed, from: u64, ms: u64) -> Result<Full, String> {
    wait_f(ed, ms, "the snapshot is written", |f| {
        f.recovery
            .is_some_and(|r| r.writes > from && r.pending == 0 && r.in_flight == 0)
    })
}

// ---------------------------------------------------------------------------------------------
// 起動・終了・操作

/// 同じデータ領域でもう 1 つ IDE を起動する（`LOCALAPPDATA` を渡す）。最前面にできなくても続ける
/// （復元の確認が出ているときは、メインのウィンドウは前面に来られない）
pub(crate) fn launch<'a>(
    exe: &Path,
    shots: Option<&'a Path>,
    area: &DataArea,
    extra: &[(&str, &str)],
) -> Result<Ed<'a>, String> {
    if let Some(d) = shots {
        fs::create_dir_all(d).map_err(|e| format!("--shots: {e}"))?;
    }
    let run_id = format!("{}-{}", std::process::id(), proc::qpc());
    let fx = Fixtures::bare(&run_id)?;
    let mut env: Vec<(&str, &str)> = vec![area.env()];
    env.extend_from_slice(extra);
    let ide = proc::launch_with_env(exe, &env)?;
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !ProbeWindow::available(ide.hwnd) {
        return Err("the IDE window has no probe".into());
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    let ed = Ed {
        ide,
        win,
        fx,
        theme: capture::detect_theme(),
        panels: Panels::default(),
        shots,
    };
    let _ = input::ensure_foreground(ed.ide.hwnd);
    let (_, first) = dialog::wait_probe(&ed.win, &ed.ide, 5000, |_| true);
    first.ok_or("the probe did not answer after launch")?;
    Ok(ed)
}

/// 強制終了（`TerminateProcess`）して片付ける
pub(crate) fn kill(ed: Ed) {
    ed.ide.terminate();
    drop(ed);
}

pub(crate) fn quiet_menu(ed: &Ed) -> Result<(), String> {
    // TaskDialog への Alt+キーの後の Alt の離しで、メインのウィンドウのメニューバーが選択状態になりうる（Esc で解ける）
    ed.fg()?;
    input::tap(VK_ESCAPE);
    pause(120);
    Ok(())
}

pub(crate) fn typ(ed: &Ed, text: &str) -> Result<(), String> {
    ed.fg()?;
    focus_editor(ed)?;
    input::type_text(text);
    Ok(())
}

pub(crate) fn activate(ed: &Ed, name: &str) -> Result<Full, String> {
    let f = ed.full()?;
    if f.is_active(name) && !f.busy() {
        return Ok(f);
    }
    ed.fg()?;
    ed.click_tab_named(name, input::Button::Left)?;
    wait_f(ed, WAIT_MS, "the tab is activated", |f| {
        f.is_active(name) && !f.busy()
    })
}

/// タブ `name` をアクティブにして `text` を入力し、内容が変わって未保存になるまで待つ（その時の probe）
pub(crate) fn edit_tab(ed: &Ed, name: &str, text: &str) -> Result<Full, String> {
    let before = activate(ed, name)?.p.hash;
    typ(ed, text)?;
    wait_f(ed, WAIT_MS, "typing changes the document", |f| {
        f.is_active(name) && f.p.hash != before && tdirty(f, name)
    })
}

/// Ctrl+O でファイルを開き、そのタブがアクティブで読み込みが済むまで待つ
pub(crate) fn open_file(ed: &Ed, path: &Path, name: &str) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&ed.ide, path)?;
    wait_f(ed, WAIT_MS * 2, "the file opens", |f| {
        f.is_active(name) && !f.busy() && f.dialog.is_none()
    })
}

/// Alt+`vk` を OS のグローバルホットキーとして他のアプリが登録していないか（登録済みだと IDE に届かない）
fn alt_is_free(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: ウィンドウなし（None）のホットキーを 1 つ登録して直ちに解除するだけ
    unsafe {
        let ok = RegisterHotKey(None, 0x2E3E, MOD_ALT | MOD_NOREPEAT, u32::from(vk.0)).is_ok();
        if ok {
            let _ = UnregisterHotKey(None, 0x2E3E);
        }
        ok
    }
}

/// C-003 の［復元する］：Alt+R（他のアプリが Alt+R を横取りしているなら、既定のボタンの Enter）
pub(crate) fn press_restore(ed: &Ed) {
    pause(150); // 表示とアクセラレーターの有効化が落ち着くのを待つ
    if alt_is_free(VK_R) {
        Answer::Alt(VK_R).send(&ed.ide);
    } else {
        Answer::Enter.send(&ed.ide);
    }
}

/// C-003 の［破棄する］：Alt+D（横取りされているなら Tab → Enter）
fn press_discard(ed: &Ed) {
    pause(150);
    if alt_is_free(VK_D) {
        Answer::Alt(VK_D).send(&ed.ide);
    } else {
        input::tap(VK_TAB);
        pause(100);
        Answer::Enter.send(&ed.ide);
    }
}

pub(crate) fn press_later(ed: &Ed) {
    pause(150);
    Answer::Esc.send(&ed.ide);
}

/// 起動して、C-003 が（残り `n` 件で）出るまで
pub(crate) fn wait_c003(ed: &Ed, n: u64, ms: u64) -> Result<Full, String> {
    wait_f(ed, ms, &format!("C-003 with {n} candidate(s) left"), |f| {
        f.dialog_is("C-003") && f.recovery.is_some_and(|r| r.candidates == n)
    })
}

/// 確認が終わり（ダイアログなし・走査の完了）、タブが `tabs` 個になるまで
pub(crate) fn wait_restored(ed: &Ed, tabs: usize) -> Result<Full, String> {
    wait_f(ed, LONG_MS, "the restore finishes", |f| {
        f.dialog.is_none() && f.tabs.len() == tabs && f.recovery.is_some_and(|r| r.scan_done)
    })
}

/// 確認が終わるまで（タブの数は問わない）
pub(crate) fn wait_scan_done(ed: &Ed) -> Result<Full, String> {
    wait_f(ed, LONG_MS, "the startup check finishes", |f| {
        f.dialog.is_none() && f.recovery.is_some_and(|r| r.scan_done)
    })
}

/// 「`ms` の間 C-003 が出ない」ことを確かめ、最後の probe を返す。走査が終わっていること
pub(crate) fn expect_no_dialog(ed: &Ed, ms: u64, what: &str) -> Result<Full, String> {
    let f = wait_f(ed, LONG_MS, what, |f| {
        f.recovery.is_some_and(|r| r.scan_done)
    })?;
    if f.dialog.is_some() {
        return Err(format!("{what}: a dialog is shown ({})", wb(&f)));
    }
    hold(ed, ms, POLL_MS, what, |_| {}, |f| f.dialog.is_some())
}

/// 編集して退避が済むまで待つ（`name` のタブに `text` を入力）。（退避の後の probe）
pub(crate) fn edit_and_snapshot(ed: &Ed, name: &str, text: &str) -> Result<Full, String> {
    let w0 = rcv(&ed.full()?)?.writes;
    edit_tab(ed, name, text)?;
    wait_written(ed, w0, SNAP_MS + 2000)
}

// ---------------------------------------------------------------------------------------------
// A：E209

/// E209：新しいデータ領域で起動して 10 秒。ファイル・フォルダ 0、退避のフォルダなし・走査済み・ワーカーなし・ログのスレッドなし
fn e209(exe: &Path, shots: Option<&Path>) -> R {
    let area = DataArea::new()?;
    let ed = launch(exe, shots, &area, &[])?;
    // 10 秒待つ（IDE が生きていることを 250 ms ごとに確かめる）
    let f = hold(&ed, 10_000, 250, "idle after startup", |_| {}, |_| false)?;
    // 見つかった違反をすべて集めて最後にまとめて返す
    let mut bad: Vec<String> = Vec::new();
    let r = rcv(&f)?;
    let files = count_all(area.path());
    if files != 0 {
        bad.push(format!(
            "the data area has {files} file(s)/folder(s) after 10 s (want 0)"
        ));
    }
    if r.dir || r.armed || !r.scan_done {
        bad.push(format!(
            "recovery after 10 s: dir={} armed={} scan_done={} (want false, false, true)",
            r.dir, r.armed, r.scan_done
        ));
    }
    match errl(&f) {
        Ok(e) if e.thread => bad.push("the error-log thread is running without any error".into()),
        Ok(_) => {}
        Err(e) => bad.push(e),
    }
    // スレッドの数：単位 #10 の起動直後（監視を作らない起動）と同じ
    let mine = thread_counts(ed.ide.pid).ok_or("cannot count the IDE threads")?;
    let off = proc::launch_with_env(exe, &[(WATCH_OFF_ENV, "1")])?;
    pause(1500);
    let base = thread_counts(off.pid).ok_or("cannot count the baseline threads")?;
    drop(off);
    if (mine.app, mine.total) != (base.app, base.total) {
        bad.push(format!(
            "thread counts differ from the unit #10 startup: app threads {} vs {}, process threads {} vs {}",
            mine.app, base.app, mine.total, base.total
        ));
    }
    if !bad.is_empty() {
        return Err(bad.join("; "));
    }
    Ok(format!(
        "after 10 s: area has 0 files, recovery.dir=false armed=false scan_done=true, errlog.thread=false; app threads {} and process threads {} equal the unit #10 startup",
        mine.app, mine.total
    ))
}

// ---------------------------------------------------------------------------------------------
// B：E210〜E212

struct Cb {
    /// 退避の後の `tab-*.bin`・`manifest.toml` の状態（E211 の比較の基準）
    snap: Snap,
    /// E210 の最初の退避の後の `writes`・`timer_fires`
    writes: u64,
    fires: u64,
    /// `rc\a.rs` のディスクのハッシュ
    disk: u64,
}

fn e210(ed: &Ed, area: &DataArea, rc: &RcDir, cx: &mut Cb) -> R {
    let a = rc.path("a.rs");
    cx.disk = file_hash(&a)?;
    open_file(ed, &a, "a.rs")?;
    let w0 = rcv(&ed.full()?)?.writes;
    edit_tab(ed, "a.rs", "hello")?;
    // 入力をやめて 6 秒
    let f = hold(ed, SNAP_MS, POLL_MS, "waiting 6 s", |_| {}, |_| false)?;
    let r = rcv(&f)?;
    if r.writes != w0 + 1 {
        return Err(format!("recovery.writes is {} (want {})", r.writes, w0 + 1));
    }
    let dir = only_instance(area)?;
    let b = bins(&dir);
    let [bin] = b.as_slice() else {
        return Err(format!("{} tab-*.bin file(s) (want 1)", b.len()));
    };
    let tab = thash(&f, "a.rs").ok_or("no tab hash")?;
    let bh = file_hash(bin)?;
    if bh != tab {
        return Err(format!(
            "the .bin hash {bh:016x} differs from the tab hash {tab:016x}"
        ));
    }
    let m = manifest_of(&dir)?;
    if m.entries.len() != 1
        || !m.entries[0]
            .original_path
            .as_deref()
            .is_some_and(|p| p.ends_with("a.rs"))
    {
        return Err(format!(
            "manifest has {} entr(ies), original_path ends with a.rs: {}",
            m.entries.len(),
            m.entries
                .first()
                .and_then(|e| e.original_path.as_deref())
                .is_some_and(|p| p.ends_with("a.rs"))
        ));
    }
    if m.entries[0].fnv1a64 != tab {
        return Err("the manifest hash differs from the tab hash".into());
    }
    if fs::File::open(dir.join("lock")).is_ok() {
        return Err("the lock file can be opened (it should be held exclusively)".into());
    }
    if file_hash(&a)? != cx.disk {
        return Err("a.rs on disk changed".into());
    }
    cx.snap = dir_snap(&dir);
    cx.writes = r.writes;
    cx.fires = r.timer_fires;
    Ok(format!(
        "after 5 chars and 6 s: writes={} (1 more), 1 tab-*.bin whose hash equals the tab, manifest has 1 entry for a.rs, lock is held, a.rs on disk unchanged",
        r.writes
    ))
}

fn e211(ed: &Ed, area: &DataArea, cx: &mut Cb) -> R {
    let dir = only_instance(area)?;
    let mut max_fires = cx.fires;
    let f = hold(
        ed,
        60_000,
        250,
        "60 s without operation",
        |f| {
            if let Some(r) = f.recovery {
                max_fires = max_fires.max(r.timer_fires);
            }
        },
        |f| f.recovery.is_some_and(|r| r.armed || r.writes != cx.writes),
    )?;
    let r = rcv(&f)?;
    if max_fires != cx.fires {
        return Err(format!(
            "timer_fires grew {} -> {max_fires} while idle",
            cx.fires
        ));
    }
    let now = dir_snap(&dir);
    for name in now
        .keys()
        .filter(|n| n.starts_with("tab-") || *n == "manifest.toml")
    {
        if now.get(name).map(|v| (v.0, v.1)) != cx.snap.get(name).map(|v| (v.0, v.1)) {
            return Err(format!("{name} changed during the idle minute"));
        }
    }
    Ok(format!(
        "60 s idle: timer_fires {} (+0), writes {} (+0), armed=false; tab-*.bin and manifest.toml keep their size and modification time",
        r.timer_fires, r.writes
    ))
}

/// E212（A-001：PO 判断 2026-11-30 の最大待ち 5 秒）：300 ms ごとに 1 文字を 8 秒入力すると、入力の途中でも
/// 最初の入力から 5.0〜6.0 秒で 1 回書く。入力をやめると、最後の入力から 6 秒以内にもう 1 回書き、その内容は
/// 最後の入力まで含む（失う編集は常に直前 5 秒以内：NFR-011）。
fn e212(ed: &Ed, area: &DataArea) -> R {
    let f0 = activate(ed, "a.rs")?;
    let w0 = rcv(&f0)?.writes;
    ed.fg()?;
    focus_editor(ed)?;
    let start = Instant::now();
    let t_first = proc::qpc();
    let mut next = start;
    let mut sent = 0u32;
    let mut t_last = t_first;
    let mut first_write_ms: Option<f64> = None;
    while start.elapsed() < Duration::from_secs(8) {
        if Instant::now() >= next {
            t_last = proc::qpc();
            input::type_text(&((b'a' + (sent % 26) as u8) as char).to_string());
            sent += 1;
            next += Duration::from_millis(300);
        }
        if let Ok(f) = ed.full() {
            let w = rcv(&f)?.writes;
            if first_write_ms.is_none() && w > w0 {
                first_write_ms = Some(proc::qpc_ms(t_first, proc::qpc()));
            }
            if w > w0 + 1 {
                return Err(format!(
                    "{} snapshots during 8 s of continuous typing (want 1): {}",
                    w - w0,
                    wb(&f)
                ));
            }
        }
        pause(POLL_MS);
    }
    let Some(first_ms) = first_write_ms else {
        return Err(format!(
            "no snapshot during 8 s of continuous typing ({sent} chars; want one 5000..6000 ms after the first input)"
        ));
    };
    if !in_snapshot_window(first_ms) {
        return Err(format!(
            "the snapshot during typing came {first_ms:.0} ms after the first input (want 5000..6000)"
        ));
    }
    pause(150);
    let last = ed.full()?;
    let last_hash = thash(&last, "a.rs").ok_or("no tab hash")?;
    let (f, ms) = settle(ed, t_last, 9000, "the snapshot after typing stops", |f| {
        f.recovery.is_some_and(|r| r.writes > w0 + 1)
    })?;
    if ms > 6000.0 {
        return Err(format!(
            "the snapshot after typing came {ms:.0} ms after the last input (want <= 6000)"
        ));
    }
    let r = rcv(&f)?;
    if r.writes != w0 + 2 {
        return Err(format!("writes grew {w0} -> {} (want +2)", r.writes));
    }
    pause(200);
    let dir = only_instance(area)?;
    let b = bins(&dir);
    let [bin] = b.as_slice() else {
        return Err(format!("{} tab-*.bin file(s) (want 1)", b.len()));
    };
    if file_hash(bin)? != last_hash {
        return Err("the snapshot does not include the last typed character".into());
    }
    Ok(format!(
        "{sent} chars at 300 ms intervals: +1 at {first_ms:.0} ms after the first input while typing (5000..6000, max wait 5 s); +1 at {ms:.0} ms after the last input (<= 6000); the .bin equals the content after the last input"
    ))
}

fn group_b(exe: &Path, shots: Option<&Path>, out: &mut Vec<Step>) -> Result<(), String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch(exe, shots, &area, &[])?;
    let mut cx = Cb {
        snap: Snap::new(),
        writes: 0,
        fires: 0,
        disk: 0,
    };
    out.push(rstep(&ed, "E210", || e210(&ed, &area, &rc, &mut cx)));
    out.push(rstep(&ed, "E211", || e211(&ed, &area, &mut cx)));
    out.push(rstep(&ed, "E212", || e212(&ed, &area)));
    kill(ed);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// C：E213・E214

/// 強制終了の直前の（タブの名前とハッシュ、crlf.txt の符号化の表示、改行の表示）
type PreKill = (Vec<(String, u64)>, String, String);

fn group_c(exe: &Path, shots: Option<&Path>, out: &mut Vec<Step>) -> Result<(), String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let crlf = rc.path("crlf.txt");
    let disk0 = file_hash(&crlf)?;
    let ed1 = launch(exe, shots, &area, &[])?;
    // 準備：crlf.txt と新規タブに入力 → 6 秒
    let prep = (|| -> Result<PreKill, String> {
        open_file(&ed1, &crlf, "crlf.txt")?;
        let w0 = rcv(&ed1.full()?)?.writes;
        edit_tab(&ed1, "crlf.txt", "abc")?;
        ed1.new_tab()?;
        typ(&ed1, "xyz")?;
        wait_f(&ed1, WAIT_MS, "typing in the new tab", |f| {
            f.tabs.len() == 2 && f.doc.as_ref().is_some_and(|d| d.dirty)
        })?;
        let f = wait_f(&ed1, SNAP_MS + 4000, "both tabs are snapshotted", |f| {
            f.recovery
                .is_some_and(|r| r.writes >= w0 + 2 && r.pending == 0 && r.in_flight == 0)
        })?;
        let pre = tab_hashes(&f);
        let g = activate(&ed1, "crlf.txt")?;
        Ok((pre, g.enc().to_string(), g.eol().to_string()))
    })();
    let (pre, enc0, eol0) = match prep {
        Ok(p) => p,
        Err(e) => {
            out.push(mk("E213", Err(format!("preparation: {e}"))));
            out.push(mk("E214", Err("not run: E213 preparation failed".into())));
            kill(ed1);
            return Ok(());
        }
    };
    kill(ed1);
    // 同じデータ領域で再起動
    let ed = launch(exe, shots, &area, &[])?;
    // 起動の直後に C-003 が出ているので、`recover`（Esc＝後で確認する）は呼ばない
    out.push(mk("E213", e213(&ed, &crlf, disk0, &pre, &enc0, &eol0)));
    out.push(rstep(&ed, "E214", e214_with(&ed, &pre)));
    kill(ed);
    Ok(())
}

fn e213(ed: &Ed, crlf: &Path, disk0: u64, pre: &[(String, u64)], enc0: &str, eol0: &str) -> R {
    // 編集可能状態の後に C-003（1/2 件目：残り 2）
    let f = wait_c003(ed, 2, LONG_MS)?;
    if f.tabs.is_empty() {
        return Err("C-003 appeared before the editor had any tab".into());
    }
    press_restore(ed);
    // 2 件目（残り 1）
    wait_c003(ed, 1, LONG_MS)?;
    press_restore(ed);
    let f = wait_restored(ed, 2)?;
    quiet_menu(ed)?;
    let post = tab_hashes(&f);
    if post != pre {
        return Err(format!(
            "restored tabs differ from the state at the kill: before {:?}, after {:?}",
            pre.iter()
                .map(|p| (&p.0, format!("{:016x}", p.1)))
                .collect::<Vec<_>>(),
            post.iter()
                .map(|p| (&p.0, format!("{:016x}", p.1)))
                .collect::<Vec<_>>()
        ));
    }
    if !f.tabs.iter().all(|t| t.dirty) {
        return Err("a restored tab is not dirty".into());
    }
    if f.tabs.iter().filter(|t| is_untitled(&t.name)).count() != 1 {
        return Err(format!(
            "expected exactly one untitled tab ({})",
            f.tabs_brief()
        ));
    }
    let g = activate(ed, "crlf.txt")?;
    if !g.enc().contains("BOM") || !g.eol().contains("CRLF") || g.enc() != enc0 || g.eol() != eol0 {
        return Err(format!(
            "crlf.txt shows enc {:?} eol {:?} (before the kill: {enc0:?} {eol0:?}; want BOM and CRLF)",
            g.enc(),
            g.eol()
        ));
    }
    if file_hash(crlf)? != disk0 {
        return Err("crlf.txt on disk changed".into());
    }
    let r = rcv(&g)?;
    Ok(format!(
        "C-003 (2 left) -> Alt+R -> C-003 (1 left) -> Alt+R -> 2 dirty tabs in the original order whose hashes equal the state at the kill; crlf.txt shows {:?} / {:?}; crlf.txt on disk unchanged; no leftover startup untitled tab; scan_done={}",
        g.enc(),
        g.eol(),
        r.scan_done
    ))
}

fn e214_with<'a>(ed: &'a Ed, pre: &'a [(String, u64)]) -> impl FnOnce() -> R + 'a {
    move || {
        let mut n = 0;
        for (name, h) in pre {
            activate(ed, name)?;
            ed.fg()?;
            input::chord(Mods::CTRL, VK_Z);
            pause(400);
            let f = ed.full()?;
            if thash(&f, name) != Some(*h) || !tdirty(&f, name) {
                return Err(format!(
                    "Ctrl+Z changed the restored tab (hash {:?} -> {:?}, dirty {})",
                    Some(*h).map(|h| format!("{h:016x}")),
                    thash(&f, name).map(|h| format!("{h:016x}")),
                    tdirty(&f, name)
                ));
            }
            n += 1;
        }
        Ok(format!(
            "Ctrl+Z in each of the {n} restored tabs changed nothing (hash same, still dirty): the undo history is empty"
        ))
    }
}

// ---------------------------------------------------------------------------------------------
// D：E215、E：E216

/// 異常終了の跡を作る：`a.rs` を開いて編集して 6 秒 → 強制終了。（跡のフォルダ、跡のフォルダの状態）
pub(crate) fn crash_with_edit(
    exe: &Path,
    shots: Option<&Path>,
    area: &DataArea,
    rc: &RcDir,
) -> Result<(PathBuf, Snap), String> {
    let ed = launch(exe, shots, area, &[])?;
    open_file(&ed, &rc.path("a.rs"), "a.rs")?;
    edit_and_snapshot(&ed, "a.rs", "crash")?;
    let dir = only_instance(area)?;
    let snap = dir_snap(&dir);
    kill(ed);
    Ok((dir, snap))
}

fn e215(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let (orig, _) = crash_with_edit(exe, shots, &area, &rc)?;
    let ed = launch(exe, shots, &area, &[])?;
    wait_c003(&ed, 1, LONG_MS)?;
    press_discard(&ed);
    wait_scan_done(&ed)?;
    quiet_menu(&ed)?;
    // 未保存なしで終了
    let mut ed = ed;
    if !ed.ide.close() {
        return Err("the IDE did not exit by itself (no unsaved tab)".into());
    }
    drop(ed);
    let ed2 = launch(exe, shots, &area, &[])?;
    let f = expect_no_dialog(&ed2, 1000, "second start after Alt+D")?;
    let r = rcv(&f)?;
    if orig.exists() {
        return Err("the original instance folder still exists after Alt+D".into());
    }
    kill(ed2);
    Ok(format!(
        "restart -> C-003 -> Alt+D -> exit (no unsaved tab) -> restart: no dialog (scan_done={}, candidates={}), the original folder is gone",
        r.scan_done, r.candidates
    ))
}

fn e216(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let (orig, snap0) = crash_with_edit(exe, shots, &area, &rc)?;
    let mut ed = launch(exe, shots, &area, &[])?;
    let f = wait_c003(&ed, 1, LONG_MS)?;
    let n1 = rcv(&f)?.candidates;
    press_later(&ed);
    wait_scan_done(&ed)?;
    let snap1 = dir_snap(&orig);
    if snap_content(&snap1) != snap_content(&snap0) {
        return Err("the files in the crashed folder changed after Esc".into());
    }
    if !ed.ide.close() {
        return Err("the IDE did not exit by itself after Esc".into());
    }
    drop(ed);
    let ed2 = launch(exe, shots, &area, &[])?;
    let f2 = wait_c003(&ed2, n1, LONG_MS)?;
    let n2 = rcv(&f2)?.candidates;
    press_later(&ed2);
    wait_scan_done(&ed2)?;
    if snap_content(&dir_snap(&orig)) != snap_content(&snap0) {
        return Err("the files in the crashed folder changed after the second Esc".into());
    }
    kill(ed2);
    Ok(format!(
        "C-003 ({n1} left) -> Esc -> restart: C-003 again ({n2} left) -> Esc; the crashed folder's files are unchanged (size and hash)"
    ))
}

// ---------------------------------------------------------------------------------------------
// F：E217

fn e217(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let a = launch(exe, shots, &area, &[])?;
    open_file(&a, &rc.path("a.rs"), "a.rs")?;
    edit_and_snapshot(&a, "a.rs", "winA")?;
    let dir_a = only_instance(&area)?;
    let snap_a = dir_snap(&dir_a);
    // ウィンドウ B を起動して 5 秒
    let b = launch(exe, shots, &area, &[])?;
    let fb = hold(
        &b,
        5000,
        POLL_MS,
        "window B stays without a dialog",
        |_| {},
        |f| f.dialog.is_some(),
    )?;
    if !rcv(&fb)?.scan_done {
        return Err(format!(
            "window B did not finish its startup check ({})",
            wb(&fb)
        ));
    }
    if dir_snap(&dir_a) != snap_a {
        return Err("window A's folder changed while window B started".into());
    }
    a.ide.terminate();
    drop(a);
    // ウィンドウ C
    let c = launch(exe, shots, &area, &[])?;
    let fc = wait_c003(&c, 1, LONG_MS)?;
    let fb2 = b.full()?;
    if fb2.dialog.is_some() {
        return Err("window B got a dialog after A was killed".into());
    }
    press_later(&c);
    wait_scan_done(&c)?;
    kill(c);
    kill(b);
    Ok(format!(
        "B started beside A: no dialog in 5 s (scan_done), A's folder unchanged; after A was killed, C shows C-003 ({} left); B still has no dialog",
        rcv(&fc)?.candidates
    ))
}

// ---------------------------------------------------------------------------------------------
// G：E218

struct SendIde(Result<Ide, String>);
// SAFETY: `Ide` はプロセスのハンドルとウィンドウのハンドルだけを持つ（スレッドをまたいで渡して使うだけ）
unsafe impl Send for SendIde {}

/// 2 つの IDE をほぼ同時に起動する（別々のスレッドで `CreateProcess`）
fn launch_two(exe: &Path, area: &DataArea) -> (Result<Ide, String>, Result<Ide, String>) {
    let env = area.env();
    std::thread::scope(|s| {
        let h1 = s.spawn(|| SendIde(proc::launch_with_env(exe, &[env])));
        let h2 = s.spawn(|| SendIde(proc::launch_with_env(exe, &[env])));
        let r1 = h1
            .join()
            .map_or_else(|_| Err("launch panicked".into()), |x| x.0);
        let r2 = h2
            .join()
            .map_or_else(|_| Err("launch panicked".into()), |x| x.0);
        (r1, r2)
    })
}

fn e218(exe: &Path) -> R {
    let mut times = Vec::new();
    for i in 1..=10 {
        let area = DataArea::new()?;
        fixtures::crashed(area.path(), 1, 1024)?;
        let (a, b) = launch_two(exe, &area);
        let (a, b) = (a?, b?);
        let wins = [ProbeWindow::new(), ProbeWindow::new()];
        let (Some(wa), Some(wb_)) = (wins[0].as_ref(), wins[1].as_ref()) else {
            return Err("cannot create the probe windows".into());
        };
        let t0 = proc::qpc();
        let mut ok_at = None;
        let mut last = (None, None);
        loop {
            let fa = wa.probe_full(a.hwnd, 0);
            let fb = wb_.probe_full(b.hwnd, 0);
            let da = fa.as_ref().is_some_and(|f| f.dialog_is("C-003"));
            let db = fb.as_ref().is_some_and(|f| f.dialog_is("C-003"));
            if da && db {
                return Err(format!("run {i}: both windows show C-003"));
            }
            let done = |f: &Option<Full>| {
                f.as_ref()
                    .is_some_and(|f| f.recovery.is_some_and(|r| r.scan_done))
            };
            if (da && done(&fb)) || (db && done(&fa)) {
                ok_at = Some(qms(t0));
                break;
            }
            last = (fa, fb);
            if qms(t0) > 8000.0 {
                break;
            }
            pause(POLL_MS);
        }
        let Some(ms) = ok_at else {
            return Err(format!(
                "run {i}: no window shows C-003 with the other done within 8 s (A: {:?}, B: {:?})",
                last.0.map(|f| (f.dialog, f.recovery.map(|r| r.scan_done))),
                last.1.map(|f| (f.dialog, f.recovery.map(|r| r.scan_done)))
            ));
        };
        // 少し置いても一方だけ
        pause(500);
        let da = wa
            .probe_full(a.hwnd, 0)
            .is_some_and(|f| f.dialog_is("C-003"));
        let db = wb_
            .probe_full(b.hwnd, 0)
            .is_some_and(|f| f.dialog_is("C-003"));
        if da == db {
            return Err(format!(
                "run {i}: after 500 ms C-003 is shown by A={da} B={db}"
            ));
        }
        times.push(ms);
        drop(a);
        drop(b);
    }
    let max = times.iter().copied().fold(0.0, f64::max);
    Ok(format!(
        "10 runs of two near-simultaneous windows on one crashed folder: exactly one C-003 each time (the other window finished its check without a dialog); slowest decision {max:.0} ms"
    ))
}

// ---------------------------------------------------------------------------------------------
// H：E219・E220

struct Ch {
    hash_a: u64,
    hash_b: u64,
    disk: u64,
}

fn group_h(exe: &Path, shots: Option<&Path>, out: &mut Vec<Step>) -> Result<(), String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let a_rs = rc.path("a.rs");
    let disk = file_hash(&a_rs)?;
    // ウィンドウ A・B が同じ a.rs を別々に編集して退避
    let prep = (|| -> Result<(u64, u64), String> {
        let a = launch(exe, shots, &area, &[])?;
        open_file(&a, &a_rs, "a.rs")?;
        let fa = edit_and_snapshot(&a, "a.rs", "AAA")?;
        let ha = thash(&fa, "a.rs").ok_or("no hash in A")?;
        let b = launch(exe, shots, &area, &[])?;
        open_file(&b, &a_rs, "a.rs")?;
        let fb = edit_and_snapshot(&b, "a.rs", "BBB")?;
        let hb = thash(&fb, "a.rs").ok_or("no hash in B")?;
        a.ide.terminate();
        b.ide.terminate();
        drop(a);
        drop(b);
        Ok((ha, hb))
    })();
    let (hash_a, hash_b) = match prep {
        Ok(p) => p,
        Err(e) => {
            out.push(mk("E219", Err(format!("preparation: {e}"))));
            out.push(mk("E220", Err("not run: E219 preparation failed".into())));
            return Ok(());
        }
    };
    let ed = launch(exe, shots, &area, &[])?;
    let cx = Ch {
        hash_a,
        hash_b,
        disk,
    };
    out.push(mk("E219", e219(&ed, &a_rs, &cx)));
    out.push(rstep(&ed, "E220", || e220(&ed, &area, &a_rs, &cx)));
    kill(ed);
    Ok(())
}

fn e219(ed: &Ed, a_rs: &Path, cx: &Ch) -> R {
    wait_c003(ed, 2, LONG_MS)?;
    press_restore(ed);
    wait_c003(ed, 1, LONG_MS)?;
    press_restore(ed);
    let f = wait_restored(ed, 2)?;
    quiet_menu(ed)?;
    let names = f.tab_names();
    if names != ["a.rs", "a.rs（復元）"] {
        return Err(format!("tab names are {names:?} (want a.rs, a.rs（復元）)"));
    }
    if thash(&f, "a.rs") != Some(cx.hash_a) {
        return Err("the first tab (a.rs) does not hold window A's content".into());
    }
    if thash(&f, "a.rs（復元）") != Some(cx.hash_b) {
        return Err("the second tab does not hold window B's content".into());
    }
    let second = f
        .tab_ops("a.rs（復元）")
        .ok_or("no tab_ops for the second tab")?;
    // 無題・パスなしのタブの `tooltip_dir` は空文字（IDE の probe の形）
    if second.tooltip_dir.as_deref().is_some_and(|d| !d.is_empty()) {
        return Err("the second tab has a path (it should be a new tab without a path)".into());
    }
    if f.tab_ops("a.rs")
        .is_none_or(|t| t.tooltip_dir.as_deref().is_none_or(str::is_empty))
    {
        return Err("the first tab has no path".into());
    }
    if file_hash(a_rs)? != cx.disk {
        return Err("a.rs on disk changed".into());
    }
    Ok("two windows edited the same a.rs: restore shows a.rs (path kept) and \"a.rs（復元）\" (no path); both contents equal the state at the kill; a.rs on disk unchanged".into())
}

fn e220(ed: &Ed, area: &DataArea, a_rs: &Path, cx: &Ch) -> R {
    let f = wait_f(ed, 5000, "both restored tabs are backed up", |f| {
        f.recovery
            .is_some_and(|r| r.entries == 2 && r.in_flight == 0)
    })?;
    let before = rcv(&f)?;
    let dir = only_instance(area)?;
    let n0 = bins(&dir).len();
    activate(ed, "a.rs")?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    let t0 = proc::qpc();
    let f = wait_f(ed, WAIT_MS * 3, "the save finishes", |f| {
        !tdirty(f, "a.rs") && !f.busy() && f.dialog.is_none()
    })?;
    if file_hash(a_rs)? != cx.hash_a || thash(&f, "a.rs") != Some(cx.hash_a) {
        return Err("the disk a.rs does not equal the tab content".into());
    }
    let (f, ms) = settle(ed, t0, LONG_MS + 2000, "the entry is removed", |f| {
        f.recovery.is_some_and(|r| r.entries < before.entries)
    })?;
    pause(300);
    let n1 = bins(&dir).len();
    if n1 + 1 != n0 {
        return Err(format!("tab-*.bin files: {n0} -> {n1} (want one fewer)"));
    }
    let m = manifest_of(&dir)?;
    Ok(format!(
        "Ctrl+S on the restored a.rs: disk equals the tab; entries {} -> {} ({ms:.0} ms after saving), .bin files {n0} -> {n1}, manifest has {} entr(ies); the other tab keeps its entry",
        before.entries,
        rcv(&f)?.entries,
        m.entries.len()
    ))
}

// ---------------------------------------------------------------------------------------------
// I：E221

fn e221(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let a_rs = rc.path("a.rs");
    let ed = launch(exe, shots, &area, &[])?;
    open_file(&ed, &a_rs, "a.rs")?;
    edit_and_snapshot(&ed, "a.rs", "before")?;
    // 道具が元の a.rs を書き換える
    let tool = b"fn tool_wrote_this() {}\n";
    fs::write(&a_rs, tool).map_err(|e| format!("tool write: {e}"))?;
    pause(800);
    kill(ed);
    let ed = launch(exe, shots, &area, &[])?;
    wait_c003(&ed, 1, LONG_MS)?;
    press_restore(&ed);
    wait_restored(&ed, 1)?;
    quiet_menu(&ed)?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    let f = wait_f(&ed, WAIT_MS, "C-006 after Ctrl+S", |f| f.dialog_is("C-006"))?;
    pause(150);
    Answer::Esc.send(&ed.ide);
    wait_f(&ed, WAIT_MS, "C-006 closes", |f| f.dialog.is_none())?;
    let f2 = ed.full()?;
    if file_hash(&a_rs)? != fnv1a(tool) {
        return Err("the disk a.rs is no longer the tool's content".into());
    }
    if !f2.tabs.iter().any(|t| t.dirty) {
        return Err("the restored tab is no longer dirty after cancelling".into());
    }
    kill(ed);
    Ok(format!(
        "a.rs rewritten by the tool after the snapshot -> kill -> restore -> Ctrl+S shows {:?} -> Esc: the disk keeps the tool's content, the tab stays dirty",
        f.dialog.as_deref().unwrap_or("")
    ))
}

// ---------------------------------------------------------------------------------------------
// J：E222〜E224

fn e222(ed: &Ed, area: &DataArea, rc: &RcDir) -> R {
    open_file(ed, &rc.path("a.rs"), "a.rs")?;
    edit_and_snapshot(ed, "a.rs", "close me")?;
    let dir = only_instance(area)?;
    if bins(&dir).len() != 1 {
        return Err("the tab was not backed up".into());
    }
    ed.fg()?;
    input::chord(Mods::CTRL, VK_W);
    wait_f(ed, WAIT_MS, "C-004 after Ctrl+W", |f| f.dialog_is("C-004"))?;
    pause(150);
    Answer::ALT_N.send(&ed.ide);
    let t0 = proc::qpc();
    wait_f(ed, WAIT_MS, "C-004 closes", |f| f.dialog.is_none())?;
    let (f, ms) = settle(ed, t0, LONG_MS, "the entry is removed", |f| {
        f.recovery.is_some_and(|r| r.entries == 0)
    })?;
    pause(300);
    if !bins(&dir).is_empty() {
        return Err("the .bin is still there after the tab was closed without saving".into());
    }
    let m = manifest_of(&dir)?;
    if !m.entries.is_empty() {
        return Err("the manifest still lists the closed tab".into());
    }
    quiet_menu(ed)?;
    Ok(format!(
        "Ctrl+W -> C-004 -> discard: entries 0 and no .bin after {ms:.0} ms (removes={})",
        rcv(&f)?.removes
    ))
}

fn e223(ed: &Ed, area: &DataArea, rc: &RcDir) -> R {
    open_file(ed, &rc.path("a.rs"), "a.rs")?;
    edit_and_snapshot(ed, "a.rs", "undo")?;
    let dir = only_instance(area)?;
    if bins(&dir).len() != 1 {
        return Err("the tab was not backed up".into());
    }
    // 保存済みの状態まで Undo
    let mut presses = 0;
    loop {
        if !tdirty(&ed.full()?, "a.rs") {
            break;
        }
        if presses >= 20 {
            return Err("Ctrl+Z did not return the tab to the saved state in 20 presses".into());
        }
        ed.fg()?;
        input::chord(Mods::CTRL, VK_Z);
        presses += 1;
        pause(200);
    }
    let t0 = proc::qpc();
    let (f, ms) = settle(ed, t0, SNAP_MS + 2000, "the entry is removed", |f| {
        f.recovery.is_some_and(|r| r.entries == 0)
    })?;
    pause(300);
    if !bins(&dir).is_empty() {
        return Err("the .bin is still there after undoing to the saved state".into());
    }
    if tdirty(&f, "a.rs") {
        return Err("the tab is dirty".into());
    }
    Ok(format!(
        "{presses} Ctrl+Z back to the saved state: entries 0 and no .bin {ms:.0} ms after the last undo, dirty=false"
    ))
}

fn e224(ed: &mut Ed, area: &DataArea, exe: &Path, shots: Option<&Path>) -> R {
    let dir = only_instance(area)?;
    let f = ed.full()?;
    if f.tabs.iter().any(|t| t.dirty) {
        return Err("a tab is dirty before closing".into());
    }
    if !ed.ide.close() {
        return Err("the IDE did not exit by itself".into());
    }
    pause(200);
    if dir.exists() {
        return Err("the window's own recovery folder still exists after a normal exit".into());
    }
    if instances(area).is_empty() && rec_root(area).exists() {
        return Err("recovery\\ is empty but still exists".into());
    }
    let ed2 = launch(exe, shots, area, &[])?;
    let f = expect_no_dialog(&ed2, 1000, "next start")?;
    kill(ed2);
    Ok(format!(
        "close (x) with no unsaved tab: own folder removed, recovery\\ {}; next start: no dialog (candidates={})",
        if rec_root(area).exists() {
            "still has other folders"
        } else {
            "removed (empty)"
        },
        rcv(&f)?.candidates
    ))
}

fn group_j(exe: &Path, shots: Option<&Path>, out: &mut Vec<Step>) -> Result<(), String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let mut ed = launch(exe, shots, &area, &[])?;
    out.push(rstep(&ed, "E222", || e222(&ed, &area, &rc)));
    out.push(rstep(&ed, "E223", || e223(&ed, &area, &rc)));
    ed.recover();
    out.push(mk("E224", e224(&mut ed, &area, exe, shots)));
    kill(ed);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// K：E225

fn e225(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch(exe, shots, &area, &[])?;
    open_file(&ed, &rc.path("a.rs"), "a.rs")?;
    // 退避済みのタブ（さらに入力して、退避は古い状態）＋入力の直後の新規タブ
    edit_and_snapshot(&ed, "a.rs", "first")?;
    typ(&ed, "second")?;
    ed.new_tab()?;
    typ(&ed, "third")?;
    let f = wait_f(&ed, WAIT_MS, "typing in the new tab", |f| {
        f.tabs.len() == 2 && f.doc.as_ref().is_some_and(|d| d.dirty)
    })?;
    pause(150);
    let f = ed.full().unwrap_or(f);
    let mut pre = tab_hashes(&f);
    pre.sort();
    if f.recovery.is_some_and(|r| r.pending == 0) {
        return Err("the test needs unsaved changes that are not backed up yet (pending=0): typing was too slow".into());
    }
    // 未保存のまま閉じても内容を残すのは OS のセッションの終了だけ（単位 #14 から × は C-001 を出す）。
    // ログオフを再現する：WM_QUERYENDSESSION（未退避のタブを書く）→ プロセスの終了
    if !input::send_query_end_session(ed.ide.hwnd)? {
        return Err("WM_QUERYENDSESSION returned FALSE".into());
    }
    kill(ed);
    let ed = launch(exe, shots, &area, &[])?;
    wait_c003(&ed, 2, LONG_MS)?;
    press_restore(&ed);
    wait_c003(&ed, 1, LONG_MS)?;
    press_restore(&ed);
    let f = wait_restored(&ed, 2)?;
    let mut post = tab_hashes(&f);
    post.sort();
    if post != pre {
        return Err(format!(
            "the restored contents differ from the state at the close (names before {:?}, after {:?})",
            pre.iter().map(|p| &p.0).collect::<Vec<_>>(),
            post.iter().map(|p| &p.0).collect::<Vec<_>>()
        ));
    }
    kill(ed);
    Ok("a backed-up tab (edited again afterwards) and a never-backed-up new tab, then session end (QUERYENDSESSION + kill): restart shows C-003 (2); after two Alt+R both tabs equal the state just before the close".into())
}

// ---------------------------------------------------------------------------------------------
// L：E226、M：E227

fn e226(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch(exe, shots, &area, &[])?;
    open_file(&ed, &rc.path("a.rs"), "a.rs")?;
    edit_and_snapshot(&ed, "a.rs", "ok")?;
    let dir = only_instance(&area)?;
    let w_ok = rcv(&ed.full()?)?.writes;
    // `<id>` に書けなくして編集 → 6 秒
    let guard = fixtures::nowrite(&dir)?;
    edit_tab(&ed, "a.rs", "denied")?;
    let (f, ms) = settle(&ed, proc::qpc(), SNAP_MS + 3000, "W-104", |f| {
        notice_is(f, "W-104")
    })?;
    let r = rcv(&f)?;
    if r.failures == 0 {
        return Err("W-104 is shown but recovery.failures is 0".into());
    }
    // 入力は続けられる
    let h0 = ed.full()?.p.hash;
    typ(&ed, "12345")?;
    wait_f(&ed, WAIT_MS, "typing still works", |f| f.p.hash != h0)?;
    // ガードを外して編集 → 6 秒以内に W-104 が消えて退避が成功
    drop(guard);
    let w1 = rcv(&ed.full()?)?.writes;
    edit_tab(&ed, "a.rs", "z")?;
    let (f, ms2) = settle(
        &ed,
        proc::qpc(),
        SNAP_MS + 4000,
        "the retried snapshot",
        |f| {
            !notice_is(f, "W-104")
                && f.recovery
                    .is_some_and(|r| r.writes > w1 && r.pending == 0 && r.in_flight == 0)
        },
    )?;
    let b = bins(&dir);
    let [bin] = b.as_slice() else {
        return Err(format!("{} tab-*.bin file(s) (want 1)", b.len()));
    };
    if file_hash(bin)? != thash(&f, "a.rs").ok_or("no tab hash")? {
        return Err("the .bin does not equal the tab after the retry".into());
    }
    let _ = w_ok;
    kill(ed);
    Ok(format!(
        "write-protected folder: W-104 {ms:.0} ms after the edit (failures={}), typing continued; after restoring access the next edit was backed up {ms2:.0} ms later, W-104 is gone and the .bin equals the tab",
        r.failures
    ))
}

fn e227(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let guard = fixtures::nowrite(area.path())?;
    let ed = launch(exe, shots, &area, &[])?;
    open_file(&ed, &rc.path("a.rs"), "a.rs")?;
    edit_tab(&ed, "a.rs", "nodata")?;
    let (f, ms) = settle(&ed, proc::qpc(), SNAP_MS + 3000, "W-101", |f| {
        notice_is(f, "W-101")
    })?;
    let r = rcv(&f)?;
    if r.enabled {
        return Err("W-101 is shown but recovery.enabled is still true".into());
    }
    let h0 = ed.full()?.p.hash;
    typ(&ed, "12345")?;
    wait_f(&ed, WAIT_MS, "typing still works", |f| f.p.hash != h0)?;
    drop(guard);
    let w0 = rcv(&ed.full()?)?.writes;
    edit_tab(&ed, "a.rs", "z")?;
    let (f, ms2) = settle(
        &ed,
        proc::qpc(),
        SNAP_MS + 4000,
        "the retried snapshot",
        |f| !notice_is(f, "W-101") && f.recovery.is_some_and(|r| r.writes > w0 && r.enabled),
    )?;
    let dir = only_instance(&area)?;
    let b = bins(&dir);
    let [bin] = b.as_slice() else {
        return Err(format!("{} tab-*.bin file(s) (want 1)", b.len()));
    };
    if file_hash(bin)? != thash(&f, "a.rs").ok_or("no tab hash")? {
        return Err("the .bin does not equal the tab after the retry".into());
    }
    kill(ed);
    Ok(format!(
        "data area write-protected: W-101 {ms:.0} ms after the edit with recovery.enabled=false, typing continued; after restoring access the next edit was backed up {ms2:.0} ms later, W-101 is gone"
    ))
}

// ---------------------------------------------------------------------------------------------
// N：E228

fn e228(exe: &Path, shots: Option<&Path>) -> R {
    let area = DataArea::new()?;
    let c = fixtures::crashed(area.path(), 3, 1024)?;
    // 2 件目の .bin を 1 バイト壊し（大きさは同じ）、3 件目の .bin を消す
    let b2 = c.bin(2);
    let mut bytes = fs::read(&b2).map_err(|e| format!("read: {e}"))?;
    bytes[0] ^= 0x01;
    fs::write(&b2, &bytes).map_err(|e| format!("write: {e}"))?;
    fs::remove_file(c.bin(3)).map_err(|e| format!("remove: {e}"))?;
    let ed = launch(exe, shots, &area, &[])?;
    // 確認は 2 件。確認の前に W-103（3 件目の 1 件）
    let f = wait_c003(&ed, 2, LONG_MS)?;
    if !notice_is(&f, "W-103") {
        return Err(format!(
            "W-103 is not shown when the first C-003 appears ({})",
            wb(&f)
        ));
    }
    // 確認の前の W-103 は 1 件（3 件目）。ログの `invalid_entry` で数える（通知は確認の間は消えないので ID だけでは見分けられない）
    let log = wait_log(&area, 3000, |l| count_events(l, "invalid_entry") >= 1);
    let n1 = count_events(&log, "invalid_entry");
    if n1 != 1 {
        return Err(format!(
            "error.log has {n1} invalid_entry line(s) before the first restore (want 1)"
        ));
    }
    press_restore(&ed);
    wait_c003(&ed, 1, LONG_MS)?;
    press_restore(&ed);
    // 2 件目の復元でハッシュの不一致 → もう 1 回 W-103
    let f = wait_restored(&ed, 1)?;
    let log = wait_log(&area, 3000, |l| count_events(l, "invalid_entry") >= 2);
    let n2 = count_events(&log, "invalid_entry");
    if n2 != 2 || !notice_is(&f, "W-103") {
        return Err(format!(
            "after the second restore: invalid_entry lines {n2} (want 2), notice {:?} (want W-103)",
            f.notice
        ));
    }
    quiet_menu(&ed)?;
    let t = f.tabs.first().ok_or("no tab")?;
    if !t.dirty || thash(&f, &t.name) != Some(fnv1a(&c.tabs[0])) {
        return Err("the single restored tab is not the first entry's content".into());
    }
    if !c.bin(2).exists() {
        return Err("the broken .bin was removed (it must stay)".into());
    }
    kill(ed);
    Ok("3 entries (2nd .bin altered by 1 byte, 3rd .bin deleted): W-103 (1 invalid entry logged) before the first C-003 (2 left); after two Alt+R, W-103 again for the hash mismatch (2 invalid_entry lines); only the first entry became a tab; the broken .bin stays".into())
}

// ---------------------------------------------------------------------------------------------
// O：E229、E230

/// ログの非同期の書き込みを待って `log` を読む。`pred` が成り立つまで最大 `ms`
fn wait_log(area: &DataArea, ms: u64, pred: impl Fn(&str) -> bool) -> String {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let log = read_log(area, "error.log");
        if pred(&log) || Instant::now() >= end {
            return log;
        }
        pause(100);
    }
}

/// Ctrl+S → E-1xx が出る → Enter で閉じる。（ダイアログの ID）
fn save_fails(ed: &Ed) -> Result<String, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    let f = wait_f(ed, WAIT_MS, "an error dialog after Ctrl+S", |f| {
        f.dialog.as_deref().is_some_and(|d| d.starts_with("E-"))
    })?;
    pause(150);
    Answer::Enter.send(&ed.ide);
    wait_f(ed, WAIT_MS, "the error dialog closes", |f| {
        f.dialog.is_none()
    })?;
    Ok(f.dialog.unwrap_or_default())
}

fn e229(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch(exe, shots, &area, &[])?;
    let secret = rc.path("secret.txt");
    open_file(&ed, &secret, "secret.txt")?;
    edit_and_snapshot(&ed, "secret.txt", "e1")?;
    let inst = only_instance(&area)?;
    // 保存先に書けなくして Ctrl+S（E-104）
    let g_dest = fixtures::nowrite(&rc.root)?;
    let dlg = save_fails(&ed)?;
    // 退避先も書けなくして 6 秒
    let g_snap = fixtures::nowrite(&inst)?;
    let f0 = ed.full()?;
    let fail0 = rcv(&f0)?.failures;
    edit_tab(&ed, "secret.txt", "e2")?;
    let f = wait_f(&ed, SNAP_MS + 3000, "the snapshot failure", |f| {
        f.recovery.is_some_and(|r| r.failures > fail0)
    })?;
    let _ = f;
    // Io のワーカーでパニック
    input::post_perf_fault(ed.ide.hwnd, input::FAULT_WORKER_PANIC)?;
    wait_f(&ed, WAIT_MS, "E-901 after the worker panic", |f| {
        f.dialog_is("E-901")
    })?;
    pause(150);
    Answer::Enter.send(&ed.ide);
    wait_f(&ed, WAIT_MS, "E-901 closes", |f| f.dialog.is_none())?;
    // IDE は続く
    let h0 = ed.full()?.p.hash;
    typ(&ed, "e3")?;
    wait_f(&ed, WAIT_MS, "typing after the panic", |f| f.p.hash != h0)?;
    drop(g_snap);
    drop(g_dest);
    let log = wait_log(&area, 5000, |l| {
        ["save_failed", "snapshot_failed", "worker_panic"]
            .iter()
            .all(|e| count_events(l, e) >= 1)
    });
    for ev in ["save_failed", "snapshot_failed", "worker_panic"] {
        let n = count_events(&log, ev);
        if n != 1 {
            return Err(format!(
                "error.log has {n} `{ev}` line(s) (want 1); errlog {:?}",
                ed.full().ok().and_then(|f| f.errlog)
            ));
        }
    }
    if !event_has_frames(&log, "worker_panic") {
        return Err("the worker_panic record has no frame lines".into());
    }
    let n_files = logs_free_of(&area, RC_SECRET_PREFIX)?;
    if n_files == 0 {
        return Err("logs\\ has no file".into());
    }
    kill(ed);
    Ok(format!(
        "{dlg} on the failed save, snapshot failure, worker panic -> E-901 and the IDE kept running; error.log has exactly 1 save_failed, 1 snapshot_failed, 1 worker_panic (with frames); {n_files} log file(s) contain no secret marker"
    ))
}

fn e230(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch(exe, shots, &area, &[])?;
    open_file(&ed, &rc.path("a.rs"), "a.rs")?;
    edit_tab(&ed, "a.rs", "fail")?;
    let guard = fixtures::nowrite(&rc.root)?;
    let t0 = Instant::now();
    for _ in 0..3 {
        save_fails(&ed)?;
    }
    let within = t0.elapsed();
    let log = wait_log(&area, 5000, |l| count_events(l, "save_failed") >= 1);
    pause(1000);
    let log2 = read_log(&area, "error.log");
    let n = count_events(&log2, "save_failed");
    let e = ed.full().ok().and_then(|f| f.errlog);
    drop(guard);
    if count_events(&log, "save_failed") > 1 || n != 1 {
        return Err(format!(
            "error.log has {n} save_failed line(s) after 3 identical failures (want 1); errlog {e:?}"
        ));
    }
    if within > Duration::from_secs(30) {
        return Err(format!("the three failures took {within:?} (over 30 s)"));
    }
    kill(ed);
    Ok(format!(
        "3 identical failed saves in {:.1} s: 1 save_failed line; errlog {:?}",
        within.as_secs_f64(),
        e.map(|e| (e.records, e.written, e.suppressed))
    ))
}

// ---------------------------------------------------------------------------------------------
// P：E231

fn e231(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    // 既存の行で `error.log`（499,900 バイト）と `error.1.log`（500,000 バイト）を埋める
    let logs = logs_dir(&area);
    fs::create_dir_all(&logs).map_err(|e| format!("create logs: {e}"))?;
    fs::write(logs.join("error.log"), fill_log("OLDA", GEN_LIMIT - 100))
        .map_err(|e| format!("write error.log: {e}"))?;
    fs::write(logs.join("error.1.log"), fill_log("OLDB", GEN_LIMIT))
        .map_err(|e| format!("write error.1.log: {e}"))?;
    let old_a_head = fs::read(logs.join("error.log")).map_err(|e| e.to_string())?[..100].to_vec();
    // 別々のパスの保存の失敗を 5 回
    let sub = rc.path("e231");
    fs::create_dir_all(&sub).map_err(|e| format!("create: {e}"))?;
    for i in 1..=5 {
        fs::write(sub.join(format!("f{i}.txt")), format!("file {i}\n"))
            .map_err(|e| format!("write: {e}"))?;
    }
    let ed = launch(exe, shots, &area, &[])?;
    // 先に 5 つとも開いておく（書けないフォルダのファイルダイアログを避ける）
    for i in 1..=5 {
        let name = format!("f{i}.txt");
        open_file(&ed, &sub.join(&name), &name)?;
    }
    let guard = fixtures::nowrite(&sub)?;
    for i in 1..=5 {
        let name = format!("f{i}.txt");
        edit_tab(&ed, &name, "x")?;
        save_fails(&ed)?;
    }
    let want = "f5.txt";
    let log = wait_log(&area, 6000, |l| {
        l.lines()
            .rev()
            .find(|x| !x.is_empty())
            .is_some_and(|x| x.contains(want))
    });
    let e = ed.full().ok().and_then(|f| f.errlog);
    drop(guard);
    let l0 = fs::metadata(logs.join("error.log"))
        .map_err(|e| e.to_string())?
        .len();
    let l1 = fs::metadata(logs.join("error.1.log"))
        .map_err(|e| e.to_string())?
        .len();
    if l0 + l1 > 1_000_000 {
        return Err(format!(
            "error.log {l0} + error.1.log {l1} bytes exceed 1,000,000"
        ));
    }
    let last = log.lines().rev().find(|x| !x.is_empty()).unwrap_or("");
    if !(last.contains("save_failed") && last.contains(want)) {
        return Err(format!(
            "the last line of error.log is not the last failure (errlog {e:?})"
        ));
    }
    let rotated = fs::read(logs.join("error.1.log")).map_err(|e| e.to_string())?;
    if rotated.len() < 100 || rotated[..100] != old_a_head[..] {
        return Err(
            "error.1.log does not start with the previous error.log (no rotation happened)".into(),
        );
    }
    kill(ed);
    Ok(format!(
        "error.log {l0} + error.1.log {l1} = {} bytes (<= 1,000,000); rotation happened (error.1.log starts with the old error.log); the last failure is the last line of error.log; errlog {:?}",
        l0 + l1,
        e.map(|e| (e.records, e.written, e.dropped))
    ))
}

// ---------------------------------------------------------------------------------------------
// Q：E232（と UI スレッドのパニック）

fn e232(exe: &Path, shots: Option<&Path>) -> R {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch(exe, shots, &area, &[])?;
    open_file(&ed, &rc.path("a.rs"), "a.rs")?;
    edit_and_snapshot(&ed, "a.rs", "base")?;
    // さらに 3 文字 → 1 秒後に WM_QUERYENDSESSION
    typ(&ed, "xyz")?;
    pause(300);
    let f = ed.full()?;
    let want = thash(&f, "a.rs").ok_or("no tab hash")?;
    pause(700);
    let w_before = rcv(&ed.full()?)?.writes;
    let answered = input::send_query_end_session(ed.ide.hwnd)?;
    let f = ed.full();
    let (w_after, dialog_during) = f.as_ref().map_or((w_before, None), |f| {
        (f.recovery.map_or(w_before, |r| r.writes), f.dialog.clone())
    });
    kill(ed);
    if !answered {
        return Err("WM_QUERYENDSESSION returned FALSE".into());
    }
    if dialog_during.is_some() {
        return Err(format!(
            "a dialog was shown during the shutdown: {dialog_during:?}"
        ));
    }
    let ed = launch(exe, shots, &area, &[])?;
    wait_c003(&ed, 1, LONG_MS)?;
    press_restore(&ed);
    let f = wait_restored(&ed, 1)?;
    quiet_menu(&ed)?;
    if thash(&f, "a.rs") != Some(want) {
        return Err("the restored a.rs does not include the last 3 typed characters".into());
    }
    // 追加の確認：UI スレッドのパニック
    let w0 = rcv(&f)?.writes;
    edit_tab(&ed, "a.rs", "panic")?;
    wait_written(&ed, w0, SNAP_MS + 3000)?;
    input::post_perf_fault(ed.ide.hwnd, input::FAULT_UI_PANIC)?;
    if !ed.ide.wait_exit(10_000) {
        return Err("the IDE did not exit after the UI-thread panic".into());
    }
    let code = ed.ide.exit_code().ok_or("no exit code")?;
    if code == 0 {
        return Err("the exit code after the UI-thread panic is 0".into());
    }
    let log = wait_log(&area, 3000, |l| count_events(l, "ui_panic") >= 1);
    if count_events(&log, "ui_panic") != 1 || !event_has_frames(&log, "ui_panic") {
        return Err(format!(
            "error.log has {} ui_panic line(s), frames: {}",
            count_events(&log, "ui_panic"),
            event_has_frames(&log, "ui_panic")
        ));
    }
    drop(ed);
    let ed = launch(exe, shots, &area, &[])?;
    wait_c003(&ed, 1, LONG_MS)?;
    kill(ed);
    Ok(format!(
        "QUERYENDSESSION answered TRUE (writes {w_before} -> {w_after}), no dialog; kill -> restart -> Alt+R restored the content including the last 3 chars. UI panic: exit code 0x{code:08X}, error.log has ui_panic with frames, restart shows C-003"
    ))
}

// ---------------------------------------------------------------------------------------------
// 入口

/// E209〜E232 を実行する。結果は ID 順。起動できない・準備できないステップは失敗として記録する
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let mut out: Vec<Step> = Vec::new();
    run_group(&mut out, &["E209"], |o| {
        o.push(mk("E209", e209(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E210", "E211", "E212"], |o| {
        group_b(exe, shots, o)
    });
    run_group(&mut out, &["E213", "E214"], |o| group_c(exe, shots, o));
    run_group(&mut out, &["E215"], |o| {
        o.push(mk("E215", e215(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E216"], |o| {
        o.push(mk("E216", e216(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E217"], |o| {
        o.push(mk("E217", e217(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E218"], |o| {
        o.push(mk("E218", e218(exe)));
        Ok(())
    });
    run_group(&mut out, &["E219", "E220"], |o| group_h(exe, shots, o));
    run_group(&mut out, &["E221"], |o| {
        o.push(mk("E221", e221(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E222", "E223", "E224"], |o| {
        group_j(exe, shots, o)
    });
    run_group(&mut out, &["E225"], |o| {
        o.push(mk("E225", e225(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E226"], |o| {
        o.push(mk("E226", e226(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E227"], |o| {
        o.push(mk("E227", e227(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E228"], |o| {
        o.push(mk("E228", e228(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E229"], |o| {
        o.push(mk("E229", e229(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E230"], |o| {
        o.push(mk("E230", e230(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E231"], |o| {
        o.push(mk("E231", e231(exe, shots)));
        Ok(())
    });
    run_group(&mut out, &["E232"], |o| {
        o.push(mk("E232", e232(exe, shots)));
        Ok(())
    });
    out.sort_by_key(|s| s.id);
    let got: Vec<&str> = out.iter().map(|s| s.id).collect();
    if got != STEP_IDS {
        return Err(format!("internal: ran {got:?}, expected {STEP_IDS:?}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_e209_to_e232_in_order() {
        assert_eq!(STEP_IDS.len(), 24);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 209 + i));
        }
    }

    #[test]
    fn snapshot_window_is_5_to_6_seconds() {
        assert!(in_snapshot_window(5000.0));
        assert!(in_snapshot_window(5400.0));
        assert!(in_snapshot_window(6000.0));
        assert!(!in_snapshot_window(4999.0));
        assert!(!in_snapshot_window(6001.0));
    }

    #[test]
    fn fill_log_has_exact_size_and_distinct_heads() {
        let a = fill_log("OLDA", GEN_LIMIT - 100);
        let b = fill_log("OLDB", GEN_LIMIT);
        assert_eq!(a.len(), 499_900);
        assert_eq!(b.len(), 500_000);
        assert!(a.starts_with(b"OLDA-00001 x"));
        assert!(b.starts_with(b"OLDB-00001 x"));
        assert!(a.chunks(100).all(|l| l.ends_with(b"\n") && l.len() == 100));
        assert!(a.ends_with(b"\n"));
    }

    #[test]
    fn event_counting_ignores_frame_lines() {
        let log = "2026-01-01T00:00:00Z ERROR [panic] worker_panic kind=internal\n  #0 ulide.exe+0x10\n  #1 x+0x2\n2026-01-01T00:00:01Z ERROR [file] save_failed code=0x5\n2026-01-01T00:00:02Z ERROR [file] save_failed code=0x5\n";
        assert_eq!(count_events(log, "worker_panic"), 1);
        assert_eq!(count_events(log, "save_failed"), 2);
        assert_eq!(count_events(log, "snapshot_failed"), 0);
        assert!(event_has_frames(log, "worker_panic"));
        assert!(!event_has_frames(log, "save_failed"));
        assert!(!event_has_frames(log, "ui_panic"));
    }

    #[test]
    fn secret_marker_search() {
        assert!(contains_bytes(
            b"abc ZQX-SECRET-1234 def",
            RC_SECRET_PREFIX.as_bytes()
        ));
        assert!(!contains_bytes(b"abc def", RC_SECRET_PREFIX.as_bytes()));
        assert!(!contains_bytes(b"abc", b""));
    }

    #[test]
    fn untitled_names() {
        assert!(is_untitled("無題-1"));
        assert!(is_untitled("無題-12"));
        assert!(!is_untitled("無題-"));
        assert!(!is_untitled("a.rs"));
        assert!(!is_untitled("無題-1（復元）"));
    }

    #[test]
    fn run_group_fills_missing_steps_with_failures() {
        let mut all = Vec::new();
        run_group(&mut all, &["E1", "E2"], |o| {
            o.push(mk("E1", Ok("fine".into())));
            Err("boom".into())
        });
        assert_eq!(all.len(), 2);
        assert!(all[0].pass);
        assert!(!all[1].pass && all[1].detail.contains("boom"));
    }

    #[test]
    fn dir_snap_and_counts() {
        let dir = std::env::temp_dir().join(format!("ulide-e2e-rec-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("tab-1.bin"), b"abc").unwrap();
        fs::write(dir.join("manifest.toml"), b"x").unwrap();
        fs::write(dir.join("sub").join("y"), b"y").unwrap();
        assert_eq!(count_all(&dir), 4);
        assert_eq!(bins(&dir).len(), 1);
        let s = dir_snap(&dir);
        assert_eq!(s.len(), 2);
        assert_eq!(s["tab-1.bin"].2, Some(fnv1a(b"abc")));
        assert_eq!(snap_content(&s)["manifest.toml"], (1, Some(fnv1a(b"x"))));
        let _ = fs::remove_dir_all(&dir);
    }
}
