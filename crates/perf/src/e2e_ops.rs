//! `ulide-perf e2e --only ops`：E159〜E183（specs/009-tree-file-ops/contracts/perf-cli.md §2）。
//!
//! 準備は `fixtures`：`OpsWs::create`（実行ごとの `ops-<乱数>`。`ro\r.txt` 読み取り専用・`nowrite\` の `DenyGuard(W)`・
//! `locked.txt` の `LockGuard` を保持）、`ensure_ops_big`（`big20k`・`del10k`・`del1k`）、`NoRecycle::prepare`（`subst`）。
//! ごみ箱は `recyclebin::RecycleGuard`（元の場所が試験用のフォルダの項目だけを確かめ・「元に戻す」・`Drop` で完全に消す）。
//! ワークスペースは `ULIDE_PERF_WORKSPACE`（単位 #8 の M-54）で開く。判定は probe（`tree.op`・`editing`・`rows[].state`・
//! `tabs`（`Full::tab_missing`・`tab_ops`）・`dialog`・`dialog_reason`・`dialog_kind`・`dialog_folder`・`dialog_unsaved`・`popup`・
//! `clipboard_len`・`hash`・`marks`）、ディスクの状態、画素。パス・名前入力の文字列・ファイルの内容は出力しない（原則 V）。
//!
//! 各ステップ（E159〜E183：T051〜T058）は 4 回の起動に分ける（下の「実行の単位」）。ここには `treeopperf` と共有する道具
//! （起動・フォーカス・行の選択・操作の完了の待ち・スレッドの数）も置く。

use std::fs;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, HLOCAL, LocalFree};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::capture::{LIGHT, Shot, TOL};
use crate::clip::{self, ClipRestore};
use crate::dialog::{self, Answer};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS};
use crate::e2e_find::{Polls, l1};
use crate::e2e_tree::{ROW_H, THEME_ENV, WORKSPACE_ENV, idle_cpu_verdict, name_left, natural_cmp};
use crate::fixtures::{self, NoRecycle, OpsWs};
use crate::input::{self, Button, Mods};
use crate::probe::{Full, TreeInfo, fnv1a};
use crate::proc;
use crate::recyclebin::{self, RecycleGuard};

/// この単位のステップ（25 個）
pub const STEP_IDS: [&str; 25] = [
    "E159", "E160", "E161", "E162", "E163", "E164", "E165", "E166", "E167", "E168", "E169", "E170",
    "E171", "E172", "E173", "E174", "E175", "E176", "E177", "E178", "E179", "E180", "E181", "E182",
    "E183",
];

/// 新しいファイル（Ctrl+Alt+N）・新しいフォルダ（Ctrl+Alt+Shift+N）の修飾キー
pub const CTRL_ALT: Mods = Mods {
    ctrl: true,
    shift: false,
    alt: true,
};
pub const CTRL_ALT_SHIFT: Mods = Mods {
    ctrl: true,
    shift: true,
    alt: true,
};

/// ワークスペースを開く・フォルダを列挙する待ちの上限
pub const OPEN_MS: u64 = 10_000;
/// 小さな操作（作成・名前変更・1 項目の削除）の完了を待つ上限
pub const OP_MS: u64 = 10_000;
/// `WM_NULL` を送る間隔
pub const NULL_EVERY: Duration = Duration::from_millis(50);
/// 操作の間にエディタへ文字を送る間隔
pub const TYPE_GAP: Duration = Duration::from_millis(20);
/// 行の選択で 1 行ずつ探すときの上限
const MAX_SCAN: usize = 400;

// ---------------------------------------------------------------------------------------------
// 共有の道具（`treeopperf` も使う）

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ThreadCounts {
    pub total: u32,
    pub app: u32,
    io: u32,
    scan: u32,
    /// 単位 #10 の監視のスレッド（`ulide-fswatch`。ワークスペースか外のタブがあるときだけ 1 つ）
    pub watch: u32,
    /// 単位 #21 の Git ワーカーのスレッド（`ulide-worker-git`。遅延起動で最大 1 つ）
    pub git: u32,
    /// 単位 #12 のターミナルのスレッド（`ulide-pty-`。ターミナルが動いている間だけ 2 つ）
    pub pty: u32,
}

impl ThreadCounts {
    /// アプリのスレッドは io・scan の 1 つずつと、あれば監視・Git の各 1 つまで
    pub fn stable_workers(self) -> bool {
        self.io == 1
            && self.scan == 1
            && self.watch <= 1
            && self.git <= 1
            && self.app == 2 + self.watch + self.git
    }
}

/// プロセスのスレッド総数と、アプリが起動した `ulide-` スレッドの数（E181・TO9）。
pub fn thread_counts(pid: u32) -> Option<ThreadCounts> {
    // SAFETY: THREADENTRY32 のサイズを初期化し、開いたハンドルは OwnedHandle が閉じる。
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).ok()?;
        let _snapshot = OwnedHandle::from_raw_handle(snap.0);
        let mut e = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut counts = ThreadCounts::default();
        match Thread32First(snap, &mut e) {
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => return Some(counts),
            Err(_) => return None,
            Ok(()) => {}
        }
        loop {
            if e.th32OwnerProcessID == pid {
                let tid = e.th32ThreadID;
                match OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid) {
                    Ok(thread) => {
                        let _thread = OwnedHandle::from_raw_handle(thread.0);
                        let description = GetThreadDescription(thread).ok()?;
                        let prefix = b"ulide-".map(u16::from);
                        if !description.is_null() {
                            let name = description.as_wide();
                            counts.app += u32::from(name.starts_with(&prefix));
                            counts.io += u32::from(name == b"ulide-worker-io".map(u16::from));
                            counts.scan += u32::from(name == b"ulide-worker-scan".map(u16::from));
                            counts.watch += u32::from(name == b"ulide-fswatch".map(u16::from));
                            counts.git += u32::from(name == b"ulide-worker-git".map(u16::from));
                            counts.pty +=
                                u32::from(name.starts_with(&b"ulide-pty-".map(u16::from)));
                            let _ = LocalFree(Some(HLOCAL(description.0.cast())));
                        }
                        counts.total += 1;
                    }
                    // スナップショット取得後に終了したスレッドは、現在の数に含めない。
                    Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => {}
                    Err(_) => return None,
                }
            }
            match Thread32Next(snap, &mut e) {
                Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
                Err(_) => return None,
                Ok(()) => {}
            }
        }
        Some(counts)
    }
}

/// ワークスペース `ws`（絶対パス）を `ULIDE_PERF_WORKSPACE` で開いて IDE（ライト）を起動し、ルートの一覧が出るまで待って
/// ツリーにフォーカスを置く。`log` があれば入力ログ（`ULIDE_PERF_INPUT_LOG`）を書かせる（IDE の終了時に書かれる）
pub fn launch_ws<'a>(
    exe: &Path,
    shots: Option<&'a Path>,
    ws: &Path,
    log: Option<&Path>,
) -> Result<Ed<'a>, String> {
    launch_ws_env(exe, shots, ws, log, &[])
}

/// `launch_ws` に環境変数を足す（単位 #10：E178 は監視を作らない `ULIDE_PERF_WATCH_OFF=1` で行う）
pub fn launch_ws_env<'a>(
    exe: &Path,
    shots: Option<&'a Path>,
    ws: &Path,
    log: Option<&Path>,
    extra: &[(&str, &str)],
) -> Result<Ed<'a>, String> {
    let ws_s = ws.to_string_lossy().into_owned();
    let log_s = log.map(|l| l.to_string_lossy().into_owned());
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "light"), (WORKSPACE_ENV, &ws_s)];
    if let Some(l) = &log_s {
        env.push((proc::INPUT_LOG_ENV, l));
    }
    env.extend_from_slice(extra);
    let mut ed = Ed::launch_bare(exe, shots, &env)?;
    ed.theme = &LIGHT;
    ed.wait("the workspace root is listed", OPEN_MS, |f| {
        f.tree
            .as_ref()
            .is_some_and(|t| t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded"))
    })?;
    ed.dock()?;
    focus_tree(&ed)?;
    Ok(ed)
}

/// ツリーにフォーカスを置く（F6 で巡回。最大 4 回）
pub fn focus_tree(ed: &Ed) -> Result<(), String> {
    for _ in 0..4 {
        if ed.full()?.tree.as_ref().is_some_and(|t| t.focus) {
            return Ok(());
        }
        ed.fg()?;
        input::tap(VK_F6);
        sleep(Duration::from_millis(250));
    }
    Err("F6 did not move the focus to the tree".into())
}

pub(crate) fn tree_of(f: &Full) -> Result<&TreeInfo, String> {
    f.tree
        .as_ref()
        .ok_or_else(|| format!("the probe's tree is null: {}", f.brief()))
}

/// 名前 `name` の行（表示中の行の最初のもの）を ↑↓ で選ぶ。表示域の外なら Home から 1 行ずつ下へ探す。選んだ後の probe
pub fn select_row(ed: &Ed, name: &str) -> Result<Full, String> {
    for _ in 0..3 {
        let f = ed.full()?;
        let t = tree_of(&f)?;
        if t.selected_name() == Some(name) {
            return Ok(f);
        }
        ed.fg()?;
        match (t.row(name).map(|r| t.visible_index(r)), t.selected) {
            (Some(want), Some(cur)) => {
                if want > cur {
                    input::repeat(VK_DOWN, (want - cur) as usize);
                } else {
                    input::repeat(VK_UP, (cur - want) as usize);
                }
                let _ = ed.wait("the selection moves", 3000, |g| {
                    g.tree.as_ref().is_some_and(|t| t.selected == Some(want))
                });
            }
            (Some(_), None) => {
                input::tap(VK_HOME);
                sleep(Duration::from_millis(100));
            }
            (None, _) => {
                // 表示域の外：先頭から下へ
                input::tap(VK_HOME);
                let _ = ed.wait("Home selects the root", 3000, |g| {
                    g.tree.as_ref().is_some_and(|t| t.selected == Some(0))
                });
                for _ in 0..MAX_SCAN {
                    let g = ed.full()?;
                    let t = tree_of(&g)?;
                    if t.selected_name() == Some(name) {
                        return Ok(g);
                    }
                    if t.row(name).is_some() {
                        break;
                    }
                    input::tap(VK_DOWN);
                }
            }
        }
    }
    let f = ed.full()?;
    if tree_of(&f)?.selected_name() == Some(name) {
        return Ok(f);
    }
    Err(format!(
        "could not select the row {name:?} (selected {:?})",
        tree_of(&f)?.selected_name()
    ))
}

/// ルート（全表示行の先頭）を選ぶ
pub fn select_root(ed: &Ed) -> Result<Full, String> {
    ed.fg()?;
    input::tap(VK_HOME);
    ed.wait("Home selects the root", 3000, |f| {
        f.tree.as_ref().is_some_and(|t| t.selected == Some(0))
    })
}

/// `tree.op` が `op` になるまで待つ
pub fn wait_op(ed: &Ed, op: &str, ms: u64) -> Result<Full, String> {
    ed.wait(&format!("tree.op = {op}"), ms, |f| f.tree_op() == op)
}

/// 操作（キーを `t0` の直前の QPC で送った後）の完了を待つ：`tree.op == "none"`・`pred`・`marks.tree > t0` がそろうまで。
/// 待つ間 50 ms ごとに `WM_NULL`（100 ms）を送って応答なしを数え、`typing` なら 20 ms ごとにエディタへ `a` を送る
/// （送った時刻の範囲を `window` に広げる）。`allow` 以外のダイアログが出たら Err（`E-203` など。種類だけを書く）。
/// 完了したら少し待って最後の `marks.tree` を読み直す（読み込み直しの反映後の描画の印）。（最後の probe、印）
#[allow(clippy::too_many_arguments)]
pub fn wait_done(
    ed: &Ed,
    polls: &mut Polls,
    t0: i64,
    ms: u64,
    what: &str,
    allow: &[&str],
    typing: Option<&mut Option<(i64, i64)>>,
    pred: impl Fn(&Full) -> bool,
) -> Result<(Full, i64), String> {
    let started = Instant::now();
    let hwnd = ed.ide.hwnd;
    let (mut last_null, mut last_type) = (Instant::now() - NULL_EVERY, Instant::now() - TYPE_GAP);
    let mut window = typing;
    let mut last: Option<Full> = None;
    loop {
        if started.elapsed() > Duration::from_millis(ms) {
            return Err(format!(
                "{what}: not completed within {ms} ms ({})",
                last.map_or("probe did not answer".into(), |f| f.ops_brief())
            ));
        }
        if last_null.elapsed() >= NULL_EVERY {
            polls.poll(hwnd);
            last_null = Instant::now();
        }
        if let Some(w) = window.as_deref_mut()
            && last_type.elapsed() >= TYPE_GAP
        {
            let t = proc::qpc();
            input::type_text("a");
            last_type = Instant::now();
            *w = Some(w.map_or((t, proc::qpc()), |(a, _)| (a, proc::qpc())));
        }
        match ed.full() {
            Ok(f) => {
                if let Some(d) = f.dialog.as_deref()
                    && !allow.contains(&d)
                {
                    return Err(format!(
                        "{what}: dialog {d} (kind {:?}, reason {:?})",
                        f.dialog_kind, f.dialog_reason
                    ));
                }
                if f.tree_op() == "none" && pred(&f) && f.mark_tree() > t0 {
                    sleep(Duration::from_millis(50));
                    let g = ed.full().unwrap_or(f);
                    let mark = g.mark_tree();
                    return Ok((g, mark));
                }
                last = Some(f);
            }
            Err(_) => polls.misses += 1,
        }
        sleep(Duration::from_millis(5));
    }
}

// ---------------------------------------------------------------------------------------------
// 実行の単位（4 回の起動）
//
// ステップは状態を持ち越す（E159 で足した `new.rs`、E164 の `Main.rs`、E167 の `source` など）。`src` は E167 で名前を変えて
// E170 で消すので、`src` を使う E179・E182 は作り直した `ops` の新しい起動（B）で行う。
//   A：`ops`（E159〜E171）  N：`norecycle`（E172〜E174）  B：新しい `ops`（E175〜E180・E182・E183）  C：`ops_big`（E181）

/// A の起動のステップ
pub const GROUP_A: [&str; 13] = [
    "E159", "E160", "E161", "E162", "E163", "E164", "E165", "E166", "E167", "E168", "E169", "E170",
    "E171",
];
/// N の起動のステップ
pub const GROUP_N: [&str; 3] = ["E172", "E173", "E174"];
/// B の起動のステップ
pub const GROUP_B: [&str; 8] = [
    "E175", "E176", "E177", "E178", "E179", "E180", "E182", "E183",
];
/// C の起動のステップ
pub const GROUP_C: [&str; 1] = ["E181"];

/// 5 秒放置の長さ
const IDLE_SECS: u64 = 5;
/// `del10k` の削除を待つ上限
const DEL10K_MS: u64 = 180_000;
/// 一覧の作成・展開を待つ上限
const BIG_MS: u64 = 60_000;
/// 画面の取り込み：最初の待ち・やり直しの間隔・回数
const FIRST_WAIT: Duration = Duration::from_millis(250);
const RETRY_GAP: Duration = Duration::from_millis(150);
const ATTEMPTS: usize = 12;
/// 文字の画素の判定（背景から離れた画素）
const INK_MIN: i32 = 96;
/// 名前入力の枠（`focus_border` の水平の線）の最小の長さ（DIP）
const FRAME_RUN_DIP: f64 = 30.0;
/// E165：名前の長さの上限（FR-008）
const NAME_MAX: usize = 255;
/// E163：（入力、`dialog_reason`）。空は全選択して消す
pub const E163_CASES: [(&str, &str); 6] = [
    ("a:b", "InvalidChar"),
    ("CON", "Reserved"),
    ("con.txt", "Reserved"),
    ("abc.", "Trailing"),
    ("", "Empty"),
    ("Main.rs", "Duplicate"),
];
/// ポップアップの項目の ID（research R-10：開く・新しいファイル・新しいフォルダ・名前の変更・削除・パスのコピー）
pub const MENU_IDS: [u64; 6] = [1, 2, 3, 4, 5, 6];

/// Shift 単独
const SHIFT: Mods = Mods {
    ctrl: false,
    shift: true,
    alt: false,
};

/// ステップに渡す文脈（開いているワークスペースのルートと、ごみ箱の確認）
struct Cx<'a> {
    /// 開いているワークスペースのルート（絶対パス）
    root: PathBuf,
    bin: &'a RecycleGuard,
    /// `locked.txt` を保持しているか（B の起動の間は true）
    locked: bool,
    polls: Polls,
}

impl Cx<'_> {
    /// `/` 区切りの相対パス → ルートの下の絶対パス
    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel.replace('/', "\\"))
    }
}

// ---------------------------------------------------------------------------------------------
// 純粋な判定（単体テストの対象）

/// ポップアップの対象
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    File,
    Folder,
    Root,
}

/// CM06・CM07：項目の（ID、有効）。ファイルはすべて有効、フォルダは「開く」だけ無効、ルートは「開く」「名前の変更」「削除」が無効
pub fn expected_menu(t: Target) -> Vec<(u64, bool)> {
    MENU_IDS
        .iter()
        .map(|&id| {
            let enabled = match id {
                1 => t == Target::File,
                4 | 5 => t != Target::Root,
                _ => true,
            };
            (id, enabled)
        })
        .collect()
}

/// ツリーの並び（フォルダが先、同じ種類は自然順）。（名前、フォルダか）→ 名前
pub fn tree_order(mut v: Vec<(String, bool)>) -> Vec<String> {
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| natural_cmp(&a.0, &b.0)));
    v.into_iter().map(|(n, _)| n).collect()
}

/// 削除の後の選択：次の兄弟、無ければ前の兄弟、無ければ親（BRL-010 C2）。`rows` は（名前、深さ）の表示順
pub fn select_after_delete(rows: &[(String, u64)], name: &str) -> Option<String> {
    let i = rows.iter().position(|(n, _)| n == name)?;
    let d = rows[i].1;
    // 部分木を飛ばした次の行が同じ深さなら次の兄弟
    let after = rows[i + 1..]
        .iter()
        .find(|(_, depth)| *depth <= d)
        .filter(|(_, depth)| *depth == d);
    if let Some((n, _)) = after {
        return Some(n.clone());
    }
    // 前の兄弟（親より深い行は飛ばす）、無ければ親
    rows[..i]
        .iter()
        .rev()
        .find(|(_, depth)| *depth <= d)
        .map(|(n, _)| n.clone())
}

/// `c` を `n` 個並べた名前
pub fn long_name(c: char, n: usize) -> String {
    std::iter::repeat_n(c, n).collect()
}

/// E181：アプリが起動したスレッドの数は操作の前後で同じ。プロセス総数も記録する。
fn threads_verdict(before: ThreadCounts, after: ThreadCounts) -> Result<String, String> {
    let counts = format!(
        "app threads {} -> {}; process threads {} -> {}",
        before.app, after.app, before.total, after.total
    );
    if before.stable_workers() && after.stable_workers() {
        Ok(counts)
    } else {
        Err(format!(
            "app thread count changed after the operation: {counts}"
        ))
    }
}

/// 後始末の記録（§4）：試験用のごみ箱の項目・ドライブ・ACL を変更したフォルダが残っていないか。
pub fn cleanup_verdict(
    recycle_left: usize,
    subst_left: usize,
    workspaces_left: usize,
) -> (bool, String) {
    (
        recycle_left == 0 && subst_left == 0 && workspaces_left == 0,
        format!(
            "cleanup: {recycle_left} test item(s) left in the recycle bin, {subst_left} test subst drive(s) left, {workspaces_left} test workspace(s) left after ACL cleanup"
        ),
    )
}

/// クリップボードの文字列がパス `want` か（大文字小文字・区切り・`\\?\` の違いは許す）
pub fn same_path(got: &str, want: &str) -> bool {
    recyclebin::norm(got) == recyclebin::norm(want)
}

/// 同じ描画の行の中に、`color` に近い水平の線（`run` 画素以上）がいくつあるか（名前入力の枠の上辺・下辺）
pub fn frame_runs(shot: &Shot, r: (i32, i32, i32, i32), color: u32, tol: u32, run: i32) -> usize {
    (r.1.max(0)..r.3.min(shot.h))
        .map(|y| shot.count_runs(r.0, r.2, y, color, tol, run))
        .sum()
}

fn clip_rect(shot: &Shot, r: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (r.0.max(0), r.1.max(0), r.2.min(shot.w), r.3.min(shot.h))
}

/// 矩形の中で最も多い色（背景とみなす）
fn mode_color(shot: &Shot, r: (i32, i32, i32, i32)) -> Option<u32> {
    let r = clip_rect(shot, r);
    let mut count = std::collections::HashMap::<u32, u32>::new();
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            *count.entry(shot.pixel(x, y)).or_insert(0) += 1;
        }
    }
    count
        .into_iter()
        .max_by_key(|&(c, n)| (n, c))
        .map(|(c, _)| c)
}

/// 矩形の中の文字の画素の数（背景から [`INK_MIN`] 以上離れた画素）
pub fn ink_px(shot: &Shot, r: (i32, i32, i32, i32)) -> usize {
    let Some(bg) = mode_color(shot, r) else {
        return 0;
    };
    let r = clip_rect(shot, r);
    let mut n = 0;
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            if l1(shot.pixel(x, y), bg) >= INK_MIN {
                n += 1;
            }
        }
    }
    n
}

/// 2 つの取り込みの同じ矩形で、色が大きく違う画素の数
pub fn diff_px(a: &Shot, b: &Shot, r: (i32, i32, i32, i32)) -> usize {
    let r = clip_rect(a, clip_rect(b, r));
    let mut n = 0;
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            if l1(a.pixel(x, y), b.pixel(x, y)) >= 48 {
                n += 1;
            }
        }
    }
    n
}

/// タブの矩形（クライアントの物理画素 `(x, y, w, h)`）→ `(x0, y0, x1, y1)`
pub fn tab_px(rect: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (rect.0, rect.1, rect.0 + rect.2, rect.1 + rect.3)
}

/// フォルダ `dir` の中身（相対パス、サブフォルダの中も。並びは整列）。ディスクの状態の比べ用
pub fn snapshot(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            let rel = p
                .strip_prefix(base)
                .map_or(String::new(), |r| r.to_string_lossy().into_owned());
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            out.push(if is_dir { format!("{rel}\\") } else { rel });
            if is_dir {
                walk(base, &p, out);
            }
        }
    }
    let mut v = Vec::new();
    walk(dir, dir, &mut v);
    v.sort();
    v
}

/// フォルダ直下の（名前、フォルダか）
pub fn disk_kids(dir: &Path) -> Vec<(String, bool)> {
    fs::read_dir(dir).map_or(Vec::new(), |rd| {
        rd.filter_map(Result::ok)
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    e.file_type().is_ok_and(|t| t.is_dir()),
                )
            })
            .collect()
    })
}

/// フォルダ直下の名前（整列）
pub fn disk_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = disk_kids(dir).into_iter().map(|(n, _)| n).collect();
    v.sort();
    v
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// 表示中の行の（名前、深さ）
fn rows_vec(t: &TreeInfo) -> Vec<(String, u64)> {
    t.rows.iter().map(|r| (r.name.clone(), r.depth)).collect()
}

/// `parent` の行の直下の子（表示中の行から。名前、フォルダか）
pub fn kids(t: &TreeInfo, parent: &str) -> Vec<(String, bool)> {
    let Some(i) = t.rows.iter().position(|r| r.name == parent) else {
        return Vec::new();
    };
    let d = t.rows[i].depth;
    t.rows[i + 1..]
        .iter()
        .take_while(|r| r.depth > d)
        .filter(|r| r.depth == d + 1 && r.kind != "loading")
        .map(|r| (r.name.clone(), r.kind == "dir"))
        .collect()
}

pub(crate) fn kid_names(t: &TreeInfo, parent: &str) -> Vec<String> {
    kids(t, parent).into_iter().map(|(n, _)| n).collect()
}

// ---------------------------------------------------------------------------------------------
// 実行の道具

fn has_row(f: &Full, name: &str) -> bool {
    f.tree.as_ref().is_some_and(|t| t.row(name).is_some())
}

/// ツリーの要約（失敗の detail 用。名前と状態だけ。パス・内容は含まない）
pub(crate) fn tb(f: &Full) -> String {
    match &f.tree {
        None => format!("tree null; {}", f.ops_brief()),
        Some(t) => {
            let names = t.names();
            let shown: Vec<&str> = names.iter().copied().take(24).collect();
            format!(
                "tree focus {} selected {:?} rows {} {:?}{}; {}",
                t.focus,
                t.selected,
                names.len(),
                shown,
                if names.len() > shown.len() {
                    " ..."
                } else {
                    ""
                },
                f.ops_brief()
            )
        }
    }
}

pub(crate) fn tap(ed: &Ed, vk: VIRTUAL_KEY) -> Result<(), String> {
    ed.fg()?;
    input::tap(vk);
    Ok(())
}

pub(crate) fn chord(ed: &Ed, mods: Mods, vk: VIRTUAL_KEY) -> Result<(), String> {
    ed.fg()?;
    input::chord(mods, vk);
    Ok(())
}

/// probe の `tree` が条件を満たすまで待つ。失敗の detail にはツリーの要約を付ける
pub(crate) fn wait_tree(
    ed: &Ed,
    what: &str,
    ms: u64,
    pred: impl Fn(&TreeInfo, &Full) -> bool,
) -> Result<Full, String> {
    ed.wait(what, ms, |f| f.tree.as_ref().is_some_and(|t| pred(t, f)))
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| tb(&f))))
}

/// 操作が終わる（`tree.op = none`・ダイアログなし）まで待つ
pub(crate) fn wait_idle(ed: &Ed, what: &str, ms: u64) -> Result<Full, String> {
    wait_tree(ed, what, ms, |t, f| t.op == "none" && f.dialog.is_none())
}

/// 名前入力が `kind` で（`chars` があれば文字数が `chars`）になるまで待つ
fn wait_editing(ed: &Ed, kind: &str, chars: Option<usize>, ms: u64) -> Result<Full, String> {
    wait_tree(ed, &format!("the {kind} name input"), ms, |t, _| {
        t.editing
            .as_ref()
            .is_some_and(|e| e.kind == kind && chars.is_none_or(|n| e.chars == n as u64))
    })
}

fn wait_dialog(ed: &Ed, id: &str, ms: u64) -> Result<Full, String> {
    ed.wait(&format!("dialog {id}"), ms, |f| f.dialog_is(id))
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| tb(&f))))
}

/// 削除の確認ダイアログ自体に Alt+D を送り、送信直前の QPC を返す（T054〜T056・TO5〜TO7）。
pub fn approve_delete(ed: &Ed, id: &str) -> Result<i64, String> {
    wait_dialog(ed, id, WAIT_MS)?;
    let end = Instant::now() + Duration::from_millis(WAIT_MS);
    loop {
        if let Some(hwnd) = dialog::task_dialog(&ed.ide)
            && input::ensure_foreground(hwnd)
        {
            let sent = proc::qpc();
            input::chord_now(Mods::ALT, VK_D);
            return Ok(sent);
        }
        if Instant::now() >= end {
            return Err(format!("{id}: could not focus the task dialog"));
        }
        sleep(Duration::from_millis(25));
    }
}

/// E-203 が出るまで待ち、種類が `kind` であることを確かめて Enter で閉じる。閉じる前の probe を返す
fn expect_e203(ed: &Ed, kind: &str) -> Result<Full, String> {
    let f = wait_dialog(ed, "E-203", WAIT_MS)?;
    if f.dialog_kind.as_deref() != Some(kind) {
        return Err(format!("E-203 kind is {:?}, want {kind}", f.dialog_kind));
    }
    dialog::answer(&ed.win, &ed.ide, "E-203", Answer::Enter)?;
    Ok(f)
}

/// 前のステップの失敗で残ったダイアログ・名前入力・名前検索を閉じ、ツリーにフォーカスを置く
fn prep(ed: &Ed) -> Result<(), String> {
    for _ in 0..3 {
        let f = ed.full()?;
        if let Some(id) = f.dialog.as_deref() {
            dialog::answer(&ed.win, &ed.ide, id, Answer::Esc)?;
            continue;
        }
        let qo_open = f.quick_open.as_ref().is_some_and(|q| q.open);
        if f.tree_op() == "editing" || qo_open {
            tap(ed, VK_ESCAPE)?;
            sleep(Duration::from_millis(250));
        } else {
            break;
        }
    }
    wait_idle(ed, "no tree operation in progress", OP_MS)?;
    ed.dock()?;
    focus_tree(ed)
}

/// エディタにフォーカスがあるようにする（ツリーにフォーカスが無く名前検索が閉じている。F6 で巡回。最大 4 回）
pub(crate) fn focus_editor(ed: &Ed) -> Result<(), String> {
    for _ in 0..4 {
        let f = ed.full()?;
        let qo_open = f.quick_open.as_ref().is_some_and(|q| q.open);
        if f.tree.as_ref().is_none_or(|t| !t.focus) && !qo_open {
            return Ok(());
        }
        tap(ed, VK_F6)?;
        sleep(Duration::from_millis(250));
    }
    Err("F6 did not move the focus to the editor".into())
}

/// 行 `name` を選び、展開して読み込みが済むまで待つ（展開済みなら何もしない）
pub(crate) fn expand_row(ed: &Ed, name: &str) -> Result<Full, String> {
    let f = select_row(ed, name)?;
    if tree_of(&f)?
        .row(name)
        .is_some_and(|r| r.expanded && r.state == "loaded")
    {
        return Ok(f);
    }
    tap(ed, VK_RIGHT)?;
    wait_tree(
        ed,
        &format!("{name} expanded and loaded"),
        OPEN_MS,
        |t, _| {
            t.row(name)
                .is_some_and(|r| r.expanded && r.state == "loaded")
        },
    )
}

/// 行 `name` を選び、展開していれば折りたたむ
pub(crate) fn collapse_row(ed: &Ed, name: &str) -> Result<Full, String> {
    let f = select_row(ed, name)?;
    if !tree_of(&f)?.row(name).is_some_and(|r| r.expanded) {
        return Ok(f);
    }
    tap(ed, VK_LEFT)?;
    wait_tree(ed, &format!("{name} collapsed"), OP_MS, |t, _| {
        t.row(name).is_some_and(|r| !r.expanded)
    })
}

/// 名前入力の内容を `text` にする（全選択して置き換える。空なら消す）。文字数が合うまで待つ
fn set_input(ed: &Ed, kind: &str, text: &str) -> Result<Full, String> {
    chord(ed, Mods::CTRL, VK_A)?;
    if text.is_empty() {
        input::tap(VK_BACK);
    } else {
        input::type_text(text);
    }
    wait_editing(ed, kind, Some(text.chars().count()), 3000)
}

/// 親（`parent` の行。None はルート）に名前 `name` のファイル／フォルダを作る。Enter の後、行が出て操作が終わるまで待つ
pub(crate) fn create_item(
    ed: &Ed,
    parent: Option<&str>,
    folder: bool,
    name: &str,
) -> Result<Full, String> {
    focus_tree(ed)?;
    match parent {
        Some(p) => select_row(ed, p)?,
        None => select_root(ed)?,
    };
    let kind = if folder { "new_folder" } else { "new_file" };
    chord(ed, if folder { CTRL_ALT_SHIFT } else { CTRL_ALT }, VK_N)?;
    wait_editing(ed, kind, None, OPEN_MS)?;
    input::type_text(name);
    wait_editing(ed, kind, Some(name.chars().count()), 3000)?;
    tap(ed, VK_RETURN)?;
    wait_tree(ed, &format!("{kind} created"), OP_MS, |t, f| {
        t.op == "none" && f.dialog.is_none() && t.row(name).is_some()
    })
}

/// 行 `old` を F2 で `new` に変える。Enter の後、新しい行が出て古い行が消え、操作が終わるまで待つ
pub(crate) fn rename_item(ed: &Ed, old: &str, new: &str) -> Result<Full, String> {
    select_row(ed, old)?;
    tap(ed, VK_F2)?;
    wait_editing(ed, "rename", None, 3000)?;
    set_input(ed, "rename", new)?;
    tap(ed, VK_RETURN)?;
    wait_tree(ed, "renamed", OP_MS, |t, f| {
        t.op == "none" && f.dialog.is_none() && t.row(new).is_some() && t.row(old).is_none()
    })
}

/// 行 `name` を Delete → C-007 → Alt+D（ごみ箱へ）。行が消えて操作が終わるまで待つ
pub(crate) fn recycle_item(ed: &Ed, name: &str) -> Result<Full, String> {
    select_row(ed, name)?;
    tap(ed, VK_DELETE)?;
    approve_delete(ed, "C-007")?;
    wait_tree(ed, &format!("{name} recycled"), DEL10K_MS, |t, f| {
        t.op == "none" && f.dialog.is_none() && t.row(name).is_none()
    })
}

/// Ctrl+P で名前検索を開く
pub(crate) fn open_qo(ed: &Ed) -> Result<Full, String> {
    chord(ed, Mods::CTRL, VK_P)?;
    ed.wait("Ctrl+P opens the quick-open", WAIT_MS, |f| {
        f.quick_open.as_ref().is_some_and(|q| q.open)
    })
}

pub(crate) fn close_qo(ed: &Ed) -> Result<Full, String> {
    tap(ed, VK_ESCAPE)?;
    ed.wait("the quick-open closes", WAIT_MS, |f| {
        f.quick_open.as_ref().is_none_or(|q| !q.open)
    })
}

/// 名前検索に `text` を入れて、候補が `want`（この順・件数も同じ）になるまで待ち、閉じる
fn query_candidates(ed: &Ed, text: &str, want: &[&str]) -> Result<Full, String> {
    open_qo(ed)?;
    ed.fg()?;
    input::type_text(text);
    let n = text.chars().count() as u64;
    let r = ed.wait(
        &format!("candidates {want:?} for a {n}-char query"),
        WAIT_MS,
        |f| {
            f.quick_open.as_ref().is_some_and(|q| {
                q.open
                    && q.query_chars == n
                    && q.items.iter().map(String::as_str).eq(want.iter().copied())
                    && q.total == want.len() as u64
            })
        },
    );
    let r = r.map_err(|e| {
        let q = ed
            .full()
            .ok()
            .and_then(|f| f.quick_open)
            .map_or("quick_open null".to_string(), |q| {
                format!("items {:?} total {} status {}", q.items, q.total, q.status)
            });
        format!("{e}; {q}")
    });
    close_qo(ed)?;
    r
}

/// 画面を取り込んで判定する：待ち → 取り込み → 判定。失敗なら間隔を置いて取り直す。最後の画像は `--shots` に保存する
pub(crate) fn shoot(ed: &Ed, id: &str, mut f: impl FnMut(&Shot, &Full, f64) -> R) -> R {
    sleep(FIRST_WAIT);
    let mut last = String::from("no capture");
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            sleep(RETRY_GAP);
        }
        let (Ok((shot, sc)), Ok(full)) = (ed.capture(), ed.full()) else {
            last = "screen capture or probe failed".into();
            continue;
        };
        let r = f(&shot, &full, f64::from(sc));
        if r.is_ok() || attempt == ATTEMPTS - 1 {
            ed.save_shot(id, &shot);
        }
        match r {
            Ok(d) => return Ok(d),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// クライアントの DIP の点を `b` でクリックする
fn click_dip(ed: &Ed, x: f64, y: f64, b: Button) -> Result<(), String> {
    let (ox, oy, _, _, sc) = ed.info()?;
    let (sx, sy) = input::dip_to_screen((ox, oy), sc, x, y);
    ed.fg()?;
    input::click(sx, sy, b);
    Ok(())
}

/// 行 `name`（表示中）を右クリックする（名前の少し右）
fn right_click_row(ed: &Ed, name: &str) -> Result<(), String> {
    let f = ed.full()?;
    let t = tree_of(&f)?;
    let r = t
        .row(name)
        .ok_or_else(|| format!("row {name} is not on screen: {}", tb(&f)))?;
    click_dip(
        ed,
        name_left(t.rect, r.depth) + 12.0,
        r.y + ROW_H / 2.0,
        Button::Right,
    )
}

/// ツリーのポップアップが出て、probe の `popup` が読めるまで待つ。項目（ID、有効）を返す
fn popup_items(ed: &Ed) -> Result<Vec<(u64, bool)>, String> {
    if !ed.wait_popup(true, 3000) {
        return Err("the tree context menu did not appear".into());
    }
    let f = ed.wait("probe popup is tree", 3000, |f| {
        f.popup.as_ref().is_some_and(|p| p.owner == "tree")
    })?;
    Ok(f.popup.map_or(Vec::new(), |p| {
        p.items.iter().map(|i| (i.id, i.enabled)).collect()
    }))
}

/// ポップアップを Esc で閉じ、probe の `popup` も消えるまで待つ
fn close_popup(ed: &Ed) -> Result<(), String> {
    input::tap(VK_ESCAPE);
    if !ed.wait_popup(false, 2000) {
        return Err("the menu did not close on Esc".into());
    }
    ed.wait("probe popup is null", 2000, |f| f.popup.is_none())?;
    Ok(())
}

/// ポップアップを開いて項目を `target` の期待と比べ、閉じる。（開いた後の probe）
fn check_menu(ed: &Ed, what: &str, target: Target) -> Result<Full, String> {
    let got = popup_items(ed)?;
    let f = ed.full()?;
    let want = expected_menu(target);
    if got != want {
        let _ = close_popup(ed);
        return Err(format!("{what}: menu items {got:?}, want {want:?}"));
    }
    close_popup(ed)?;
    Ok(f)
}

/// クリップボードの文字列が `want`（パスの比べ方）になるまで最大 `ms` 待つ。得た文字列
fn wait_clip_path(want: &Path, ms: u64) -> Result<String, String> {
    let w = want.to_string_lossy().into_owned();
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if let Some(t) = clip::clip_get_text()
            && same_path(&t, &w)
        {
            return Ok(t);
        }
        if Instant::now() >= end {
            return Err(format!(
                "the clipboard does not hold the full path ({} chars expected)",
                w.chars().count()
            ));
        }
        sleep(Duration::from_millis(40));
    }
}

/// 5 秒放置した間の CPU 時間の増加（100 ns 単位）を返し、測定後に IDE の応答を確認する。
fn idle_cpu(ed: &Ed, polls: &mut Polls) -> Result<u64, String> {
    sleep(Duration::from_millis(500));
    let c0 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    sleep(Duration::from_secs(IDLE_SECS));
    let c1 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    polls.poll(ed.ide.hwnd);
    Ok(c1.saturating_sub(c0))
}

// ---------------------------------------------------------------------------------------------
// E159〜E162（T051）：作成

fn e159(ed: &Ed, cx: &mut Cx) -> R {
    select_row(ed, "src")?;
    chord(ed, CTRL_ALT, VK_N)?;
    let f = wait_tree(ed, "the new-file name input under src", OPEN_MS, |t, _| {
        t.editing.as_ref().is_some_and(|e| e.kind == "new_file")
            && t.row("src")
                .is_some_and(|r| r.expanded && r.state == "loaded")
    })?;
    let t = tree_of(&f)?;
    let (e, src) = (
        t.editing.as_ref().ok_or("no editing")?,
        t.row("src").ok_or("no src row")?,
    );
    if f.tree_op() != "editing" || (e.y - (src.y + ROW_H)).abs() > 2.0 {
        return Err(format!(
            "the input is not right after the src row (editing.y {} vs src.y {} + {ROW_H}): {}",
            e.y,
            src.y,
            tb(&f)
        ));
    }
    let (ey, rect) = (e.y, t.rect);
    // 入力の位置に focus_border の枠（水平の線）
    let frame = shoot(ed, "E159-input", |shot, _, sc| {
        let r = (
            ((rect[0] + 2.0) * sc).round() as i32,
            ((ey - 1.0) * sc).round() as i32,
            ((rect[0] + rect[2] - 12.0) * sc).round() as i32,
            ((ey + ROW_H + 1.0) * sc).round() as i32,
        );
        let n = frame_runs(
            shot,
            r,
            LIGHT.focus_border,
            TOL,
            (FRAME_RUN_DIP * sc).round() as i32,
        );
        if n == 0 {
            Err("no focus_border frame at the name input".into())
        } else {
            Ok(format!("frame lines {n}"))
        }
    })?;
    input::type_text("new.rs");
    wait_editing(ed, "new_file", Some(6), 3000)?;
    tap(ed, VK_RETURN)?;
    let f = ed
        .wait("new.rs created and opened", OP_MS, |f| {
            f.tree_op() == "none"
                && f.dialog.is_none()
                && has_row(f, "new.rs")
                && f.is_active("new.rs")
                && !f.busy()
        })
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| tb(&f))))?;
    let p = cx.path("src\\new.rs");
    let len = fs::metadata(&p)
        .map(|m| m.len())
        .map_err(|e| format!("src\\new.rs: {e}"))?;
    if len != 0 {
        return Err(format!("src\\new.rs has {len} bytes (want 0)"));
    }
    let t = tree_of(&f)?;
    let want = tree_order(disk_kids(&cx.path("src")));
    let got = kid_names(t, "src");
    if got != want {
        return Err(format!(
            "src children {got:?}, want (natural order) {want:?}"
        ));
    }
    if t.selected_name() != Some("new.rs") {
        return Err(format!("new.rs is not selected: {}", tb(&f)));
    }
    if t.focus {
        return Err("the focus stayed in the tree (want the editor)".into());
    }
    Ok(format!(
        "src expanded, the name input is right after src with a focus_border frame ({frame}); new.rs created (0 bytes), listed in natural order, selected, active tab, focus in the editor"
    ))
}

fn e160(ed: &Ed, cx: &mut Cx) -> R {
    let f = create_item(ed, None, true, "newdir")?;
    let p = cx.path("newdir");
    if !p.is_dir() {
        return Err("newdir is not a folder on disk".into());
    }
    let t = tree_of(&f)?;
    let r = t.row("newdir").ok_or("no newdir row")?;
    if r.depth != 1 || r.kind != "dir" {
        return Err(format!(
            "newdir row depth {} kind {} (want 1, dir)",
            r.depth, r.kind
        ));
    }
    if t.selected_name() != Some("newdir") || !t.focus {
        return Err(format!(
            "newdir not selected or focus not in the tree: {}",
            tb(&f)
        ));
    }
    Ok("newdir created as a folder directly under the root, selected, focus in the tree".into())
}

fn e161(ed: &Ed, cx: &mut Cx) -> R {
    expand_row(ed, "src")?;
    select_row(ed, "main.rs")?;
    let before_disk = disk_names(&cx.path("src"));
    let before = {
        let f = ed.full()?;
        kid_names(tree_of(&f)?, "src")
    };
    chord(ed, CTRL_ALT, VK_N)?;
    let f = wait_editing(ed, "new_file", None, OPEN_MS)?;
    let t = tree_of(&f)?;
    let (e, src) = (
        t.editing.as_ref().ok_or("no editing")?,
        t.row("src").ok_or("no src row")?,
    );
    if (e.y - (src.y + ROW_H)).abs() > 2.0 {
        return Err(format!(
            "the input is not at the top of src's children (editing.y {} vs src.y {})",
            e.y, src.y
        ));
    }
    tap(ed, VK_ESCAPE)?;
    let f = wait_tree(ed, "Esc cancels the input", OP_MS, |t, _| {
        t.op == "none" && t.editing.is_none()
    })?;
    let after = kid_names(tree_of(&f)?, "src");
    if after != before || disk_names(&cx.path("src")) != before_disk {
        return Err(format!(
            "src changed after Esc: rows {before:?} -> {after:?}; disk {before_disk:?} -> {:?}",
            disk_names(&cx.path("src"))
        ));
    }
    Ok("the input appears at the top of src's children; Esc: op none, no new item on screen or on disk".into())
}

fn e162(ed: &Ed, cx: &mut Cx) -> R {
    collapse_row(ed, "many")?;
    let before = disk_names(&cx.path("many"));
    chord(ed, CTRL_ALT, VK_N)?;
    // 名前入力が出た最初の probe で、many は展開済みで読み込み済みでなければならない（A-008）
    let started = Instant::now();
    let f = loop {
        let f = ed.full()?;
        if let Some(t) = f.tree.as_ref()
            && t.editing.is_some()
        {
            let r = t.row("many").ok_or("no many row")?;
            if !(r.expanded && r.state == "loaded") {
                return Err(format!(
                    "the name input appeared while many is expanded {} state {}",
                    r.expanded, r.state
                ));
            }
            break f;
        }
        if started.elapsed() > Duration::from_millis(OPEN_MS) {
            return Err(format!("no name input within {OPEN_MS} ms: {}", tb(&f)));
        }
        sleep(Duration::from_millis(5));
    };
    let e = f.editing().ok_or("no editing")?;
    if e.kind != "new_file" {
        return Err(format!("editing.kind is {}", e.kind));
    }
    tap(ed, VK_ESCAPE)?;
    wait_tree(ed, "Esc cancels the input", OP_MS, |t, _| {
        t.op == "none" && t.editing.is_none()
    })?;
    let _ = collapse_row(ed, "many");
    if disk_names(&cx.path("many")) != before {
        return Err("many changed on disk".into());
    }
    Ok("many was collapsed; Ctrl+Alt+N expanded it, the input appeared only after state=loaded (expanded); Esc left it unchanged".into())
}

// ---------------------------------------------------------------------------------------------
// E163〜E165（T052）：名前の検査

fn e163(ed: &Ed, cx: &mut Cx) -> R {
    select_row(ed, "src")?;
    let before = disk_names(&cx.path("src"));
    chord(ed, CTRL_ALT, VK_N)?;
    wait_editing(ed, "new_file", None, OPEN_MS)?;
    let mut seen = Vec::new();
    for (input_text, reason) in E163_CASES {
        let n = input_text.chars().count();
        set_input(ed, "new_file", input_text)?;
        tap(ed, VK_RETURN)?;
        let f = wait_dialog(ed, "E-202", 3000)?;
        if f.dialog_reason.as_deref() != Some(reason) {
            return Err(format!(
                "E-202 reason {:?} for a {n}-char input, want {reason}",
                f.dialog_reason
            ));
        }
        dialog::answer(&ed.win, &ed.ide, "E-202", Answer::Enter)?;
        let g = wait_editing(ed, "new_file", Some(n), 3000)?;
        if g.tree_op() != "editing" {
            return Err(format!("op is {} after closing E-202", g.tree_op()));
        }
        if disk_names(&cx.path("src")) != before {
            return Err(format!("src changed on disk after the {reason} case"));
        }
        seen.push(reason);
    }
    tap(ed, VK_ESCAPE)?;
    wait_tree(ed, "Esc cancels the input", OP_MS, |t, _| {
        t.op == "none" && t.editing.is_none()
    })?;
    Ok(format!(
        "6 inputs rejected with E-202 {seen:?}; each time the input kept its characters; nothing added on disk"
    ))
}

fn e164(ed: &Ed, cx: &mut Cx) -> R {
    expand_row(ed, "src")?;
    let f = rename_item(ed, "main.rs", "Main.rs")?;
    let names = disk_names(&cx.path("src"));
    if !names.iter().any(|n| n == "Main.rs") || names.iter().any(|n| n == "main.rs") {
        return Err(format!("on disk: {names:?} (want Main.rs and no main.rs)"));
    }
    let _ = f;
    Ok("F2 on main.rs, Main.rs, Enter: the name on disk and the row are Main.rs (case-only rename)".into())
}

fn e165(ed: &Ed, cx: &mut Cx) -> R {
    let _restore = ClipRestore::save();
    let name_a = long_name('a', NAME_MAX);
    select_row(ed, "many")?;
    chord(ed, CTRL_ALT, VK_N)?;
    wait_editing(ed, "new_file", None, OPEN_MS)?;
    // 256 文字を貼り付ける → 255 文字で止まる → 1 文字足しても 255
    if !clip::clip_set_text(&long_name('a', NAME_MAX + 1)) {
        return Err("could not set the clipboard".into());
    }
    chord(ed, Mods::CTRL, VK_V)?;
    wait_editing(ed, "new_file", Some(NAME_MAX), 3000)
        .map_err(|e| format!("pasting 256 chars did not stop at 255: {e}"))?;
    input::type_text("a");
    sleep(Duration::from_millis(300));
    let f = ed.full()?;
    let chars = f.editing().map(|e| e.chars);
    if chars != Some(NAME_MAX as u64) {
        return Err(format!(
            "after one more char the input has {chars:?} chars (want 255)"
        ));
    }
    tap(ed, VK_RETURN)?;
    wait_tree(
        ed,
        "the 255-char file is created and opened",
        OP_MS,
        |t, f| {
            t.op == "none"
                && f.dialog.is_none()
                && t.row(&name_a).is_some()
                && f.is_active(&name_a)
                && !f.busy()
        },
    )?;
    if !exists(&cx.path("many").join(&name_a)) {
        return Err("the 255-char file is not on disk".into());
    }
    // 続けて 255 文字の別の名前を入力して作る
    let name_b = long_name('b', NAME_MAX);
    create_item(ed, Some("many"), false, &name_b)?;
    if !exists(&cx.path("many").join(&name_b)) {
        return Err("the second 255-char file is not on disk".into());
    }
    Ok("pasting 256 chars stopped at 255 (+1 char stayed 255); Enter created it without E-202; a typed 255-char name was created too (TooLong is covered by NV19-NV22)".into())
}

// ---------------------------------------------------------------------------------------------
// E166〜E168（T053）：名前の変更

fn e166(ed: &Ed, cx: &mut Cx) -> R {
    select_row(ed, "a.rs")?;
    tap(ed, VK_RETURN)?;
    ed.wait("a.rs opened", OPEN_MS, |f| f.is_active("a.rs") && !f.busy())?;
    focus_editor(ed)?;
    let f = ed.type_in("x", |f| f.dirty())?;
    let edited = f.p.hash;
    focus_tree(ed)?;
    rename_item(ed, "a.rs", "b.rs")?;
    let f = ed.wait("the tab follows the rename", WAIT_MS, |f| {
        f.tab("b.rs").is_some_and(|t| t.dirty) && f.tab("a.rs").is_none()
    })?;
    if !cx.path("b.rs").is_file() || exists(&cx.path("a.rs")) {
        return Err("on disk: want b.rs and no a.rs".into());
    }
    if f.is_active("b.rs") && f.p.hash != edited {
        return Err("the edited content changed by the rename".into());
    }
    let disk = fs::read(cx.path("b.rs")).map_err(|e| format!("b.rs: {e}"))?;
    if fnv1a(&disk) != fnv1a(fixtures::OPS_A_RS.as_bytes()) {
        return Err("the rename itself changed the file's content on disk".into());
    }
    focus_editor(ed)?;
    chord(ed, Mods::CTRL, VK_S)?;
    ed.wait("Ctrl+S saves b.rs", OP_MS, |f| {
        f.tab("b.rs").is_some_and(|t| !t.dirty) && !f.busy()
    })?;
    let disk = fs::read(cx.path("b.rs")).map_err(|e| format!("b.rs: {e}"))?;
    if fnv1a(&disk) != edited {
        return Err("b.rs on disk is not the edited content after Ctrl+S".into());
    }
    if exists(&cx.path("a.rs")) {
        return Err("a.rs was created again by the save".into());
    }
    Ok("a.rs edited (unsaved) and renamed to b.rs: tab b.rs stayed dirty with the same hash, disk had the old content; Ctrl+S wrote the edit to b.rs, a.rs not recreated".into())
}

fn e167(ed: &Ed, cx: &mut Cx) -> R {
    expand_row(ed, "src")?;
    for name in ["Main.rs", "lib.rs"] {
        select_row(ed, name)?;
        tap(ed, VK_RETURN)?;
        ed.wait(&format!("{name} opened"), OPEN_MS, |f| {
            f.is_active(name) && !f.busy()
        })?;
        focus_tree(ed)?;
    }
    let f = ed.full()?;
    for name in ["Main.rs", "lib.rs"] {
        let dir = f.tab_ops(name).and_then(|t| t.tooltip_dir.clone());
        if dir.as_deref() != Some("src") {
            return Err(format!(
                "tab {name} tooltip_dir is {dir:?} before the rename (want src)"
            ));
        }
    }
    let before = kid_names(tree_of(&f)?, "src");
    rename_item(ed, "src", "source")?;
    let f = ed.wait("the tabs follow the rename", WAIT_MS, |f| {
        ["Main.rs", "lib.rs"].iter().all(|n| {
            f.tab_ops(n)
                .is_some_and(|t| t.tooltip_dir.as_deref() == Some("source"))
        })
    })?;
    let t = tree_of(&f)?;
    let r = t.row("source").ok_or("no source row")?;
    if !r.expanded {
        return Err("source is not expanded".into());
    }
    let after = kid_names(t, "source");
    if after != before {
        return Err(format!(
            "source children {after:?} differ from src's {before:?}"
        ));
    }
    if !cx.path("source").is_dir() || exists(&cx.path("src")) {
        return Err("on disk: want source and no src".into());
    }
    Ok("src renamed to source while expanded: both tabs' tooltip_dir src -> source, source stays expanded with the same children".into())
}

fn e168(ed: &Ed, cx: &mut Cx) -> R {
    let before_disk = snapshot(&cx.root);
    select_row(ed, "b.txt")?;
    tap(ed, VK_F2)?;
    let f = wait_editing(ed, "rename", None, 3000)?;
    let e = f.editing().ok_or("no editing")?;
    if e.sel != (0, 1) {
        return Err(format!(
            "the selection is {:?} (want (0, 1): the stem)",
            e.sel
        ));
    }
    tap(ed, VK_RETURN)?;
    let f = wait_idle(ed, "an unchanged name closes the input", OP_MS)?;
    if !has_row(&f, "b.txt") || snapshot(&cx.root) != before_disk {
        return Err("b.txt or the disk changed after an unchanged Enter".into());
    }
    ed.never("no dialog after an unchanged Enter", 400, |f| {
        f.dialog.is_some()
    })?;
    // ルートでは名前の変更を始めない
    select_root(ed)?;
    tap(ed, VK_F2)?;
    ed.never("F2 on the root starts an input", 500, |f| {
        f.tree_op() != "none"
    })?;
    Ok("F2 on b.txt selected (0, 1); an unchanged Enter changed nothing; F2 on the root kept op none".into())
}

// ---------------------------------------------------------------------------------------------
// E169〜E171（T054）：ごみ箱への削除

/// フォルダ `dir_row` を選んで Delete → C-007 を出し、その probe を返す
fn ask_delete(ed: &Ed, name: &str) -> Result<Full, String> {
    select_row(ed, name)?;
    tap(ed, VK_DELETE)?;
    wait_dialog(ed, "C-007", 3000)
}

fn e169(ed: &Ed, cx: &mut Cx) -> R {
    expand_row(ed, "source")?;
    select_row(ed, "lib.rs")?;
    tap(ed, VK_RETURN)?;
    ed.wait("lib.rs active", OPEN_MS, |f| {
        f.is_active("lib.rs") && !f.busy()
    })?;
    focus_editor(ed)?;
    let edited = ed.type_in("x", |f| f.dirty())?.p.hash;
    focus_tree(ed)?;
    let unchanged = |ed: &Ed, what: &str| -> Result<(), String> {
        let f = wait_idle(ed, what, OP_MS)?;
        let tab_ok = f
            .tab("lib.rs")
            .is_some_and(|t| t.dirty && f.tab_missing("lib.rs") == Some(false));
        if !(cx.path("source\\lib.rs").is_file() && has_row(&f, "source") && tab_ok) {
            return Err(format!("{what}: something changed: {}", tb(&f)));
        }
        if f.is_active("lib.rs") && f.p.hash != edited {
            return Err(format!("{what}: the edited content changed"));
        }
        Ok(())
    };
    // Delete → 内容（フォルダ・未保存 1 件）→ Enter（既定はキャンセル）
    let f = ask_delete(ed, "source")?;
    if f.dialog_folder != Some(true) || f.dialog_unsaved != Some(1) {
        return Err(format!(
            "C-007: folder {:?} unsaved {:?} (want true, 1)",
            f.dialog_folder, f.dialog_unsaved
        ));
    }
    dialog::answer(&ed.win, &ed.ide, "C-007", Answer::Enter)?;
    unchanged(ed, "Enter on C-007 (the default is cancel)")?;
    // もう一度 → Esc
    focus_tree(ed)?;
    ask_delete(ed, "source")?;
    dialog::answer(&ed.win, &ed.ide, "C-007", Answer::Esc)?;
    unchanged(ed, "Esc on C-007")?;
    Ok("Delete on source: C-007 with folder=true, unsaved=1; Enter (default cancel) and Esc both left the folder, rows, tab (dirty, not missing) and edit unchanged".into())
}

/// 行 `name` が消え、操作が終わるまで待つ。実行中（`op=running` か `state=deleting`）を見たか
fn wait_removed(ed: &Ed, name: &str, ms: u64) -> Result<(Full, bool), String> {
    let started = Instant::now();
    let mut saw = false;
    let mut last: Option<Full> = None;
    loop {
        if started.elapsed() > Duration::from_millis(ms) {
            return Err(format!(
                "{name} was not removed within {ms} ms ({})",
                last.map_or("probe did not answer".into(), |f| tb(&f))
            ));
        }
        if let Ok(f) = ed.full() {
            if f.tree_op() == "running"
                || f.tree
                    .as_ref()
                    .and_then(|t| t.row(name))
                    .is_some_and(|r| r.state == "deleting")
            {
                saw = true;
            }
            if f.tree_op() == "none" && f.dialog.is_none() && !has_row(&f, name) {
                return Ok((f, saw));
            }
            last = Some(f);
        }
        sleep(Duration::from_millis(10));
    }
}

fn e170(ed: &Ed, cx: &mut Cx) -> R {
    expand_row(ed, "source")?;
    // The probe only reports rows in the viewport; the next sibling can be below it.
    let rows: Vec<_> = tree_order(disk_kids(&cx.root))
        .into_iter()
        .map(|name| (name, 1))
        .collect();
    let next = select_after_delete(&rows, "source")
        .ok_or("cannot determine the next row (source is off screen?)")?;
    let tab = ed
        .wait("lib.rs tab", WAIT_MS, |f| f.tab("lib.rs").is_some())?
        .tab("lib.rs")
        .map(|t| t.rect)
        .ok_or("no lib.rs tab")?;
    sleep(FIRST_WAIT);
    let (before_shot, _) = ed.capture()?;
    ask_delete(ed, "source")?;
    approve_delete(ed, "C-007")?;
    let (f, saw) = wait_removed(ed, "source", DEL10K_MS)?;
    let t = tree_of(&f)?;
    if t.selected_name() != Some(next.as_str()) {
        return Err(format!(
            "the selection is {:?} (want the next row {next:?}): {}",
            t.selected_name(),
            tb(&f)
        ));
    }
    let f = ed.wait("the lib.rs tab is missing and dirty", WAIT_MS, |f| {
        f.tab_missing("lib.rs") == Some(true) && f.tab("lib.rs").is_some_and(|t| t.dirty)
    })?;
    // タブに [ディスク上に無し] の文字（取り消し線）：削除前との違いと文字の画素
    let rect = f.tab("lib.rs").map_or(tab, |t| t.rect);
    let px = shoot(ed, "E170-tab", |shot, _, _| {
        let r = tab_px(rect);
        let (ink, diff) = (ink_px(shot, r), diff_px(shot, &before_shot, r));
        if ink >= 40 && diff >= 30 {
            Ok(format!("tab ink {ink} px, {diff} px differ from before"))
        } else {
            Err(format!(
                "the tab shows no [missing] text: ink {ink} px (need >= 40), diff {diff} px (need >= 30)"
            ))
        }
    })?;
    // ごみ箱：元の場所 source の項目 → 「元に戻す」→ source\lib.rs がディスクに戻る
    let src = cx.path("source");
    let end = Instant::now() + Duration::from_millis(5000);
    while !cx.bin.contains(&src) {
        if Instant::now() >= end {
            return Err("no recycle bin item for source".into());
        }
        sleep(Duration::from_millis(100));
    }
    cx.bin.restore(&src)?;
    if !cx.path("source\\lib.rs").is_file() {
        return Err("source\\lib.rs is not back on disk after the restore".into());
    }
    Ok(format!(
        "source recycled ({}): selection moved to the next row, lib.rs tab missing+dirty ({px}); the recycle bin held source, restored it, lib.rs is back on disk",
        if saw {
            "deleting state seen"
        } else {
            "deleting state not caught"
        }
    ))
}

fn e171(ed: &Ed, cx: &mut Cx) -> R {
    select_row(ed, "b.txt")?;
    tap(ed, VK_RETURN)?;
    ed.wait("b.txt opened", OPEN_MS, |f| {
        f.is_active("b.txt") && !f.busy()
    })?;
    focus_tree(ed)?;
    recycle_item(ed, "b.txt")?;
    ed.wait("the b.txt tab is missing", WAIT_MS, |f| {
        f.tab_missing("b.txt") == Some(true)
    })?;
    // タブで Ctrl+S → 作り直され missing=false
    ed.click_tab_named("b.txt", Button::Left)?;
    ed.wait("b.txt tab active", WAIT_MS, |f| f.is_active("b.txt"))?;
    chord(ed, Mods::CTRL, VK_S)?;
    ed.wait("Ctrl+S recreates b.txt", OP_MS, |f| {
        f.tab_missing("b.txt") == Some(false) && !f.busy()
    })?;
    if !cx.path("b.txt").is_file() {
        return Err("b.txt was not recreated on disk".into());
    }
    // 再び削除（ツリーに行が戻っているはず）
    focus_tree(ed)?;
    wait_tree(ed, "the tree shows the recreated b.txt", 3000, |t, _| {
        t.row("b.txt").is_some()
    })?;
    recycle_item(ed, "b.txt")?;
    ed.wait("the b.txt tab is missing again", WAIT_MS, |f| {
        f.tab_missing("b.txt") == Some(true)
    })?;
    // Ctrl+W → 閉じる前の確認（C-004）→ キャンセル
    ed.click_tab_named("b.txt", Button::Left)?;
    ed.wait("b.txt tab active", WAIT_MS, |f| f.is_active("b.txt"))?;
    chord(ed, Mods::CTRL, VK_W)?;
    dialog::answer(&ed.win, &ed.ide, "C-004", Answer::Esc)?;
    let f = ed.wait("the close confirmation is cancelled", WAIT_MS, |f| {
        f.dialog.is_none()
    })?;
    if f.tab("b.txt").is_none() {
        return Err("the b.txt tab was closed by Cancel".into());
    }
    Ok("b.txt recycled: tab missing; Ctrl+S recreated it (missing=false); recycled again; Ctrl+W asked C-004, Cancel kept the tab".into())
}

// ---------------------------------------------------------------------------------------------
// E172〜E174（T055）：ごみ箱を使えないドライブ

/// Delete → C-007 → Alt+D → C-008（完全に削除する）が出るまで
fn ask_permanent(ed: &Ed, name: &str) -> Result<Full, String> {
    ask_delete(ed, name)?;
    approve_delete(ed, "C-007")?;
    wait_dialog(ed, "C-008", 5000)
}

fn e172(ed: &Ed, cx: &mut Cx) -> R {
    if !cx.path("build.log").is_file() {
        return Err("build.log is not on disk before the step".into());
    }
    ask_permanent(ed, "build.log")?;
    if !cx.path("build.log").is_file() {
        return Err(
            "build.log was removed before the permanent-delete confirmation was answered".into(),
        );
    }
    dialog::answer(&ed.win, &ed.ide, "C-008", Answer::Esc)?;
    let f = wait_idle(ed, "Esc cancels the permanent delete", OP_MS)?;
    if !cx.path("build.log").is_file() || !has_row(&f, "build.log") {
        return Err(format!("build.log is gone after Esc: {}", tb(&f)));
    }
    Ok("Delete + Alt+D on a drive without a recycle bin: C-008 appeared with build.log still on disk; Esc left it".into())
}

fn e173(ed: &Ed, cx: &mut Cx) -> R {
    if !cx.path("build.log").is_file() {
        return Err("build.log is not on disk (E172 removed it?)".into());
    }
    ask_permanent(ed, "build.log")?;
    approve_delete(ed, "C-008")?;
    wait_tree(ed, "build.log deleted", OP_MS, |t, f| {
        t.op == "none" && f.dialog.is_none() && t.row("build.log").is_none()
    })?;
    if exists(&cx.path("build.log")) {
        return Err("build.log is still on disk".into());
    }
    Ok("Delete, Alt+D (C-008), Alt+D: build.log removed from disk and from the tree".into())
}

fn e174(ed: &Ed, cx: &mut Cx) -> R {
    ask_permanent(ed, "ro")?;
    approve_delete(ed, "C-008")?;
    expect_e203(ed, "PermissionDenied")?;
    wait_idle(ed, "the error is closed", OP_MS)?;
    if !cx.path("ro\\r.txt").is_file() {
        return Err("ro\\r.txt is not on disk after the failed delete".into());
    }
    let f = expand_row(ed, "ro")?;
    let rows = kid_names(tree_of(&f)?, "ro");
    let mut disk = disk_names(&cx.path("ro"));
    disk.sort_by(|a, b| natural_cmp(a, b));
    if rows != disk {
        return Err(format!(
            "the tree shows {rows:?} under ro, disk has {disk:?}"
        ));
    }
    Ok("a read-only file blocked the permanent delete: E-203 PermissionDenied, ro\\r.txt remains, the tree under ro matches the disk".into())
}

// ---------------------------------------------------------------------------------------------
// E175〜E178（T056）：失敗

fn e175(ed: &Ed, cx: &mut Cx) -> R {
    if !cx.locked {
        return Err("locked.txt is not held by the tool".into());
    }
    select_row(ed, "locked.txt")?;
    tap(ed, VK_F2)?;
    wait_editing(ed, "rename", None, 3000)?;
    set_input(ed, "rename", "l2.txt")?;
    tap(ed, VK_RETURN)?;
    expect_e203(ed, "Locked")?;
    let f = wait_idle(ed, "the error is closed", OP_MS)?;
    if !cx.path("locked.txt").is_file() || exists(&cx.path("l2.txt")) {
        return Err("on disk: want locked.txt and no l2.txt".into());
    }
    let t = tree_of(&f)?;
    if t.row("locked.txt").is_none() || t.row("l2.txt").is_some() {
        return Err(format!("the tree changed: {}", tb(&f)));
    }
    Ok("renaming the locked file: E-203 Locked; locked.txt stays on disk and in the tree, no l2.txt".into())
}

fn e176(ed: &Ed, cx: &mut Cx) -> R {
    if !cx.locked {
        return Err("locked.txt is not held by the tool".into());
    }
    ask_delete(ed, "locked.txt")?;
    approve_delete(ed, "C-007")?;
    expect_e203(ed, "Locked")?;
    let f = wait_idle(ed, "the error is closed", OP_MS)?;
    if !cx.path("locked.txt").is_file() || !has_row(&f, "locked.txt") {
        return Err("locked.txt is gone".into());
    }
    Ok("deleting the locked file: E-203 Locked; locked.txt remains".into())
}

fn e177(ed: &Ed, cx: &mut Cx) -> R {
    let before = disk_names(&cx.path("nowrite"));
    select_row(ed, "nowrite")?;
    chord(ed, CTRL_ALT, VK_N)?;
    wait_editing(ed, "new_file", None, OPEN_MS)?;
    input::type_text("x.txt");
    wait_editing(ed, "new_file", Some(5), 3000)?;
    tap(ed, VK_RETURN)?;
    expect_e203(ed, "PermissionDenied")?;
    let f = wait_idle(ed, "the error is closed", OP_MS)?;
    if disk_names(&cx.path("nowrite")) != before {
        return Err("nowrite changed on disk".into());
    }
    let t = tree_of(&f)?;
    if t.row("x.txt").is_some() || !kid_names(t, "nowrite").is_empty() {
        return Err(format!("the tree shows children under nowrite: {}", tb(&f)));
    }
    Ok(
        "creating in the write-denied folder: E-203 PermissionDenied; nowrite gained no children"
            .into(),
    )
}

fn e178(ed: &Ed, cx: &mut Cx) -> R {
    expand_row(ed, "many")?;
    select_row(ed, "f000.txt")?;
    fs::remove_file(cx.path("many\\f000.txt")).map_err(|e| format!("external delete: {e}"))?;
    tap(ed, VK_F2)?;
    wait_editing(ed, "rename", None, 3000)?;
    set_input(ed, "rename", "y")?;
    tap(ed, VK_RETURN)?;
    expect_e203(ed, "NotFound")?;
    let f = wait_tree(
        ed,
        "the row disappears and many is selected",
        OP_MS,
        |t, f| {
            t.op == "none"
                && f.dialog.is_none()
                && t.row("f000.txt").is_none()
                && t.selected_name() == Some("many")
                && t.focus
        },
    )?;
    let _ = f;
    Ok("f000.txt was deleted outside, then renamed in the tree: E-203 NotFound; OK removed the row, selected many, focus in the tree".into())
}

// ---------------------------------------------------------------------------------------------
// E179・E180（T057）：メニュー

fn e179(ed: &Ed, cx: &mut Cx) -> R {
    let _restore = ClipRestore::save();
    collapse_row(ed, "many")?;
    // src の行を右クリック → フォルダの項目 → Esc
    select_row(ed, "a.rs")?;
    right_click_row(ed, "src")?;
    check_menu(ed, "folder", Target::Folder)?;
    let f = ed.full()?;
    if tree_of(&f)?.selected_name() != Some("src") {
        return Err(format!("right-click did not select src: {}", tb(&f)));
    }
    // a.rs で Shift+F10 → ファイルの項目 → パスのコピー
    select_row(ed, "a.rs")?;
    clip::clip_set_text("sentinel-e179");
    input::chord(SHIFT, VK_F10);
    let got = popup_items(ed)?;
    if got != expected_menu(Target::File) {
        let _ = close_popup(ed);
        return Err(format!("file: menu items {got:?}"));
    }
    input::tap(VK_P);
    let text = match wait_clip_path(&cx.path("a.rs"), WAIT_MS) {
        Ok(t) => t,
        Err(e) => {
            let _ = close_popup(ed);
            return Err(format!(
                "{e} (P is the assumed access key of the copy-path item)"
            ));
        }
    };
    ed.wait_popup(false, 2000);
    let f = ed.full()?;
    if f.clipboard_len != Some(text.chars().count() as u64) {
        return Err(format!(
            "probe clipboard_len {:?} vs {} chars on the clipboard",
            f.clipboard_len,
            text.chars().count()
        ));
    }
    // ルートを右クリック → ルートの項目
    select_row(ed, "a.rs")?;
    let f = ed.full()?;
    let t = tree_of(&f)?;
    let root_name = t
        .rows
        .iter()
        .find(|r| r.depth == 0)
        .map(|r| r.name.clone())
        .ok_or("no root row")?;
    right_click_row(ed, &root_name)?;
    check_menu(ed, "root", Target::Root)?;
    let f = ed.full()?;
    if tree_of(&f)?.selected != Some(0) {
        return Err(format!("right-click did not select the root: {}", tb(&f)));
    }
    // 行の無い位置を右クリック → ルートが選択される
    select_row(ed, "a.rs")?;
    let f = ed.full()?;
    let t = tree_of(&f)?;
    let last_bottom = t.rows.iter().map(|r| r.y + ROW_H).fold(0.0, f64::max);
    let (x, y) = (t.rect[0] + t.rect[2] / 2.0, t.rect[1] + t.rect[3] - 8.0);
    if y <= last_bottom {
        return Err("the tree has no blank area below the rows".into());
    }
    click_dip(ed, x, y, Button::Right)?;
    check_menu(ed, "blank area", Target::Root)?;
    let f = ed.full()?;
    if tree_of(&f)?.selected != Some(0) {
        return Err(format!(
            "right-click on a blank area did not select the root: {}",
            tb(&f)
        ));
    }
    Ok(format!(
        "menus: folder (open disabled), file (all enabled), root x2 (open/rename/delete disabled); right-click selected the row/root; Shift+F10 + P put the full path on the clipboard ({} chars, probe agrees)",
        text.chars().count()
    ))
}

fn e180(ed: &Ed, _cx: &mut Cx) -> R {
    let shown_left = select_row(ed, "a.rs")?.p.text_left;
    chord(ed, Mods::CTRL, VK_B)?;
    let hidden = ed.wait("Ctrl+B hides the tree", WAIT_MS, |f| {
        f.tree.as_ref().is_none_or(|t| !t.focus) && f.p.text_left < shown_left
    })?;
    sleep(Duration::from_millis(300));
    // エディタにフォーカス（ツリーが隠れているので F6 の巡回先はエディタ）
    focus_editor(ed)?;
    // メニュー［ワークスペース］（Alt+W）→［名前の変更］（R）
    chord(ed, Mods::ALT, VK_W)?;
    if !ed.wait_popup(true, 3000) {
        return Err("Alt+W did not open the Workspace menu".into());
    }
    input::tap(VK_R);
    let f = wait_tree(
        ed,
        "the tree is shown with a rename input",
        OPEN_MS,
        |t, f| {
            t.focus
                && t.editing.as_ref().is_some_and(|e| e.kind == "rename")
                && f.p.text_left > hidden.p.text_left
        },
    )?;
    let w = tree_of(&f)?.rect[2];
    if w < 20.0 {
        return Err(format!("the tree is not shown (width {w})"));
    }
    tap(ed, VK_ESCAPE)?;
    wait_tree(ed, "Esc cancels the input", OP_MS, |t, _| {
        t.op == "none" && t.editing.is_none()
    })?;
    Ok("Ctrl+B hid the tree and the focus moved to the editor; Workspace > Rename showed the tree, focused it and opened the rename input; Esc closed it".into())
}

// ---------------------------------------------------------------------------------------------
// E181（T058）：大きなフォルダの削除の間

fn e181(ed: &Ed, cx: &mut Cx) -> R {
    // A-034: warm the shell with an equally sized move before comparing thread counts.
    recycle_item(ed, "del10k_warm")?;
    sleep(Duration::from_secs(1));
    ask_delete(ed, "del10k")?;
    let len0 = ed.full()?.p.len;
    let pid = ed.ide.pid;
    let before = thread_counts(pid).ok_or("cannot count the IDE threads")?;
    let t0 = approve_delete(ed, "C-007")?;
    // 実行中：F2・Delete は無視される（A-001・A-018）
    let started = Instant::now();
    let mut ignored = false;
    loop {
        let f = ed.full()?;
        if f.tree_op() == "running" {
            cx.polls.poll(ed.ide.hwnd);
            input::tap_now(VK_F2);
            input::tap_now(VK_DELETE);
            sleep(Duration::from_millis(10));
            let g = ed.full()?;
            match g.tree_op() {
                "running" => {
                    if g.editing().is_some() || g.dialog.is_some() {
                        return Err(format!(
                            "F2/Delete were not ignored while running: {}",
                            g.ops_brief()
                        ));
                    }
                    ignored = true;
                }
                "none" => {} // キーの間に終わった
                other => {
                    return Err(format!(
                        "op became {other} after F2/Delete while running: {}",
                        g.ops_brief()
                    ));
                }
            }
            break;
        }
        if f.tree_op() == "none" && f.dialog.is_none() && !has_row(&f, "del10k") {
            break; // 実行中を見る前に終わった
        }
        if started.elapsed() > Duration::from_secs(10) {
            return Err(format!("the delete did not start: {}", f.ops_brief()));
        }
        sleep(Duration::from_millis(5));
    }
    // エディタへ移り、完了まで 20 ms ごとに文字・50 ms ごとに WM_NULL
    input::tap_now(VK_F6);
    let mut win: Option<(i64, i64)> = None;
    let (f, _) = wait_done(
        ed,
        &mut cx.polls,
        t0,
        DEL10K_MS,
        "recycle del10k",
        &["C-007"],
        Some(&mut win),
        |f| !has_row(f, "del10k"),
    )?;
    if cx.polls.hangs != 0 {
        return Err(format!("the IDE did not respond: {}", cx.polls.brief()));
    }
    if !ignored {
        return Err(
            "the delete finished before the F2/Delete check could run (op=running not seen)".into(),
        );
    }
    if win.is_none() || f.p.len <= len0 {
        return Err(format!(
            "typing during the delete was not applied (len {len0} -> {})",
            f.p.len
        ));
    }
    sleep(Duration::from_secs(1));
    let after = thread_counts(pid).ok_or("cannot count the IDE threads")?;
    let th = threads_verdict(before, after)?;
    Ok(format!(
        "del10k recycled (after a second 10,000-file folder warmed the shell): F2/Delete ignored while running, typing reached the editor (len {len0} -> {}), {}; {th}",
        f.p.len,
        cx.polls.brief()
    ))
}

// ---------------------------------------------------------------------------------------------
// E182・E183（T058）：名前検索の反映・放置

fn e182(ed: &Ed, _cx: &mut Cx) -> R {
    // 一覧を作成（完了まで）
    open_qo(ed)?;
    wait_tree(ed, "the index completes", BIG_MS, |t, _| {
        t.index == "complete"
    })?;
    close_qo(ed)?;
    focus_tree(ed)?;
    // 作成 → 追加
    create_item(ed, Some("src"), false, "zz_new.rs")?;
    query_candidates(ed, "zz_new", &["zz_new.rs"])?;
    // 名前変更 → 付け替え
    focus_tree(ed)?;
    rename_item(ed, "zz_new.rs", "zz_ren.rs")?;
    query_candidates(ed, "zz_", &["zz_ren.rs"])?;
    // フォルダの削除 → 配下が候補から消える
    focus_tree(ed)?;
    recycle_item(ed, "src")?;
    query_candidates(ed, "main", &[])?;
    Ok("the index reflected a created file (zz_new.rs), the rename (only zz_ren.rs), and deleting src (no main candidate)".into())
}

fn e183(ed: &Ed, cx: &mut Cx) -> R {
    focus_tree(ed)?;
    let d1 = idle_cpu(ed, &mut cx.polls)?;
    let ms1 = idle_cpu_verdict(d1, "idle after E182")?;
    let f0 = ed.full()?;
    let (rows0, sel0) = (rows_vec(tree_of(&f0)?), tree_of(&f0)?.selected);
    let disk0 = snapshot(&cx.root);
    chord(ed, Mods::CTRL, VK_Z)?;
    sleep(Duration::from_millis(300));
    let d2 = idle_cpu(ed, &mut cx.polls)?;
    let ms2 = idle_cpu_verdict(d2, "idle after Ctrl+Z in the tree")?;
    let f1 = ed.full()?;
    let t = tree_of(&f1)?;
    if rows_vec(t) != rows0 || t.selected != sel0 || f1.tree_op() != "none" || f1.dialog.is_some() {
        return Err(format!("Ctrl+Z changed the tree: {}", tb(&f1)));
    }
    if snapshot(&cx.root) != disk0 {
        return Err("Ctrl+Z changed the disk".into());
    }
    if cx.polls.hangs > 0 {
        return Err(format!("the IDE did not respond: {}", cx.polls.brief()));
    }
    Ok(format!(
        "idle {IDLE_SECS} s: CPU +{ms1:.2} ms; Ctrl+Z in the tree changed nothing (tree, disk); idle {IDLE_SECS} s: CPU +{ms2:.2} ms (<= 5 ms each); {}",
        cx.polls.brief()
    ))
}

// ---------------------------------------------------------------------------------------------
// 起動の単位

/// 起動の単位が期待のステップをこの順に返したか
fn check_group(out: &[Step], ids: &[&str]) -> Result<(), String> {
    let got: Vec<&str> = out.iter().map(|s| s.id).collect();
    if got == ids {
        Ok(())
    } else {
        Err(format!("internal: ran {got:?}, expected {ids:?}"))
    }
}

macro_rules! run_steps {
    ($ed:ident, $cx:ident, $out:ident; $($id:literal => $f:ident),+ $(,)?) => {
        $( $out.push($ed.step($id, |ed| { prep(ed)?; $f(ed, &mut $cx) })); )+
    };
}

/// A：`ops`（E159〜E171）
fn group_a(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let ws = OpsWs::create()?;
    // `ws` より後に宣言する（先に落ちてごみ箱の試験用の項目を消す）
    let bin = RecycleGuard::new(&ws.root)?;
    let ed = launch_ws(exe, shots, &ws.root, None)?;
    run_group_a(ed, &ws, &bin)
}

fn run_group_a(mut ed: Ed, ws: &OpsWs, bin: &RecycleGuard) -> Result<Vec<Step>, String> {
    let mut cx = Cx {
        root: ws.root.clone(),
        bin,
        locked: ws.is_locked(),
        polls: Polls::default(),
    };
    let mut out = Vec::new();
    run_steps!(ed, cx, out;
        "E159" => e159, "E160" => e160, "E161" => e161, "E162" => e162, "E163" => e163,
        "E164" => e164, "E165" => e165, "E166" => e166, "E167" => e167, "E168" => e168,
        "E169" => e169, "E170" => e170, "E171" => e171,
    );
    ed.finish();
    check_group(&out, &GROUP_A)?;
    Ok(out)
}

/// N：`norecycle`（E172〜E174）。`subst` を用意できなければ SKIP（理由つきで合格）
fn group_n(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let nr = match NoRecycle::prepare() {
        Ok(n) => n,
        Err(e) => {
            return Ok(GROUP_N
                .iter()
                .map(|&id| Step {
                    id,
                    pass: true,
                    detail: format!("SKIP: no drive without a recycle bin could be prepared ({e})"),
                })
                .collect());
        }
    };
    // `nr` より後に宣言する（ドライブを外す前にごみ箱の項目を消す）
    let bin = RecycleGuard::for_subst(nr.subst());
    let ed = launch_ws(exe, shots, &nr.root(), None)?;
    run_group_n(ed, &nr, &bin)
}

fn run_group_n(mut ed: Ed, nr: &NoRecycle, bin: &RecycleGuard) -> Result<Vec<Step>, String> {
    let mut cx = Cx {
        root: nr.root(),
        bin,
        locked: false,
        polls: Polls::default(),
    };
    let mut out = Vec::new();
    run_steps!(ed, cx, out; "E172" => e172, "E173" => e173, "E174" => e174);
    ed.finish();
    check_group(&out, &GROUP_N)?;
    Ok(out)
}

/// B：新しい `ops`（E175〜E180・E182・E183）
fn group_b(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let ws = OpsWs::create()?;
    let bin = RecycleGuard::new(&ws.root)?;
    // E178 は「外で消えたのにツリーに残っている行」を前提にする。単位 #10 の監視があると行は 1 秒足らずで消えるので、
    // この起動は監視を作らない（`ULIDE_PERF_WATCH_OFF=1`）。監視との組み合わせは `e2e --only watch` の E205 が見る
    let ed = launch_ws_env(exe, shots, &ws.root, None, &[("ULIDE_PERF_WATCH_OFF", "1")])?;
    run_group_b(ed, &ws, &bin)
}

fn run_group_b(mut ed: Ed, ws: &OpsWs, bin: &RecycleGuard) -> Result<Vec<Step>, String> {
    let mut cx = Cx {
        root: ws.root.clone(),
        bin,
        locked: ws.is_locked(),
        polls: Polls::default(),
    };
    let mut out = Vec::new();
    run_steps!(ed, cx, out;
        "E175" => e175, "E176" => e176, "E177" => e177, "E178" => e178, "E179" => e179,
        "E180" => e180, "E182" => e182, "E183" => e183,
    );
    ed.finish();
    check_group(&out, &GROUP_B)?;
    Ok(out)
}

/// C：`ops_big`（E181）
fn group_c(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    eprintln!("e2e ops: preparing ops_big (including the 10,000-file warm-up folder) ...");
    let big = fixtures::ensure_ops_big(true)?;
    let bin = RecycleGuard::new(&big)?;
    let mut ed = launch_ws(exe, shots, &big, None)?;
    let mut cx = Cx {
        root: big.clone(),
        bin: &bin,
        locked: false,
        polls: Polls::default(),
    };
    let mut out = Vec::new();
    run_steps!(ed, cx, out; "E181" => e181);
    ed.finish();
    check_group(&out, &GROUP_C)?;
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// 入口

/// E159〜E183 を実行する（`ops`・`norecycle`・新しい `ops`・`ops_big` の 4 回の起動）。起動できない・準備できない場合は
/// Err（終了コード 2）。結果は ID 順。最後に、ごみ箱・`subst` の後始末を確かめて E183 の detail に記録する（§4）
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    // 前回の異常終了の残り（試験用のデータフォルダ由来のごみ箱の項目）を先に消す
    if let Ok(g) = recyclebin::data_guard() {
        let _ = g.purge();
    }
    let mut steps = Vec::new();
    steps.extend(group_a(exe, shots)?);
    steps.extend(group_n(exe, shots)?);
    steps.extend(group_b(exe, shots)?);
    steps.extend(group_c(exe, shots)?);
    let (ok, note) = cleanup_verdict(
        recyclebin::leftovers(),
        fixtures::test_subst_drives().len(),
        fixtures::leftover_ops_workspaces()?,
    );
    if !ok && let Ok(g) = recyclebin::data_guard() {
        let _ = g.purge();
    }
    if let Some(s) = steps.iter_mut().find(|s| s.id == "E183") {
        s.pass &= ok;
        s.detail = format!("{}; {note}", s.detail);
    }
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

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn steps_are_e159_to_e183_in_order() {
        assert_eq!(STEP_IDS.len(), 25);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 159 + i));
        }
    }

    #[test]
    fn launch_groups_partition_the_steps() {
        let mut all: Vec<&str> = GROUP_A
            .iter()
            .chain(&GROUP_N)
            .chain(&GROUP_B)
            .chain(&GROUP_C)
            .copied()
            .collect();
        all.sort_unstable();
        assert_eq!(all, STEP_IDS);
        assert_eq!(GROUP_A.first(), Some(&"E159"));
        assert_eq!(GROUP_A.last(), Some(&"E171"));
        assert_eq!(GROUP_N, ["E172", "E173", "E174"]);
        assert_eq!(GROUP_C, ["E181"]);
        // src を消す E170 は B（src を使う E179・E182）と別の起動
        assert!(GROUP_B.contains(&"E179") && GROUP_B.contains(&"E182"));
        assert!(GROUP_B.contains(&"E183"));
    }

    #[test]
    fn modifiers_for_new_file_and_folder() {
        assert_eq!(CTRL_ALT.keys(), [VK_CONTROL, VK_MENU]);
        assert_eq!(CTRL_ALT_SHIFT.keys(), [VK_CONTROL, VK_SHIFT, VK_MENU]);
        assert_eq!(SHIFT.keys(), [VK_SHIFT]);
    }

    #[test]
    fn this_process_has_threads() {
        let pid = std::process::id();
        let before = thread_counts(pid).expect("snapshot");
        assert!(before.total >= 1);
        let (stop, wait) = std::sync::mpsc::channel();
        let (started, ready) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("ulide-recycle-sta-test".into())
            .spawn(move || {
                started.send(()).unwrap();
                wait.recv()
            })
            .unwrap();
        ready.recv().unwrap();
        let during = thread_counts(pid);
        stop.send(()).unwrap();
        thread.join().unwrap().unwrap();
        assert_eq!(during.unwrap().app, before.app + 1);
        assert_eq!(thread_counts(pid).unwrap().app, before.app);
        // 無いプロセスは 0
        assert_eq!(thread_counts(0xFFFF_FFF0), Some(ThreadCounts::default()));
    }

    #[test]
    fn e163_table_matches_the_contract() {
        let reasons: Vec<&str> = E163_CASES.iter().map(|c| c.1).collect();
        assert_eq!(
            reasons,
            [
                "InvalidChar",
                "Reserved",
                "Reserved",
                "Trailing",
                "Empty",
                "Duplicate"
            ]
        );
        let inputs: Vec<&str> = E163_CASES.iter().map(|c| c.0).collect();
        assert_eq!(inputs, ["a:b", "CON", "con.txt", "abc.", "", "Main.rs"]);
    }

    #[test]
    fn popup_expectations_follow_cm06_and_cm07() {
        let on = |v: &[(u64, bool)]| v.iter().filter(|x| x.1).map(|x| x.0).collect::<Vec<_>>();
        let file = expected_menu(Target::File);
        assert_eq!(file.len(), 6);
        assert_eq!(on(&file), [1, 2, 3, 4, 5, 6]);
        // フォルダは「開く」だけ無効
        assert_eq!(on(&expected_menu(Target::Folder)), [2, 3, 4, 5, 6]);
        // ルートは「開く」「名前の変更」「削除」が無効
        assert_eq!(on(&expected_menu(Target::Root)), [2, 3, 6]);
        assert_eq!(
            expected_menu(Target::Root)
                .iter()
                .map(|x| x.0)
                .collect::<Vec<_>>(),
            MENU_IDS
        );
    }

    #[test]
    fn tree_order_is_folders_first_then_natural() {
        let v = vec![
            ("main.rs".to_string(), false),
            ("model".to_string(), true),
            ("lib.rs".to_string(), false),
            ("new.rs".to_string(), false),
            ("b10.rs".to_string(), false),
            ("b2.rs".to_string(), false),
        ];
        assert_eq!(
            tree_order(v),
            s(&["model", "b2.rs", "b10.rs", "lib.rs", "main.rs", "new.rs"])
        );
        // E159：new.rs は main.rs の後ろ（契約の「lib.rs・main.rs の間」は自然順と合わない：N は M の後）
        let src = vec![
            ("lib.rs".to_string(), false),
            ("main.rs".to_string(), false),
            ("new.rs".to_string(), false),
        ];
        assert_eq!(tree_order(src), s(&["lib.rs", "main.rs", "new.rs"]));
    }

    #[test]
    fn selection_after_delete_prefers_next_then_previous_then_parent() {
        let rows: Vec<(String, u64)> = [
            ("root", 0),
            ("many", 1),
            ("source", 1),
            ("lib.rs", 2),
            ("Main.rs", 2),
            ("b.rs", 1),
        ]
        .iter()
        .map(|&(n, d)| (n.to_string(), d))
        .collect();
        // 部分木を飛ばした次の兄弟
        assert_eq!(
            select_after_delete(&rows, "source").as_deref(),
            Some("b.rs")
        );
        assert_eq!(
            select_after_delete(&rows, "many").as_deref(),
            Some("source")
        );
        // 最後の兄弟なら前の兄弟
        assert_eq!(
            select_after_delete(&rows, "b.rs").as_deref(),
            Some("source")
        );
        // 兄弟がいなければ親
        let only: Vec<(String, u64)> = [("root", 0), ("d", 1), ("x", 2)]
            .iter()
            .map(|&(n, d)| (n.to_string(), d))
            .collect();
        assert_eq!(select_after_delete(&only, "x").as_deref(), Some("d"));
        assert_eq!(select_after_delete(&only, "d").as_deref(), Some("root"));
        assert_eq!(select_after_delete(&only, "none"), None);
        // 次の行が浅い（親の兄弟）なら次の兄弟ではない
        let deep: Vec<(String, u64)> = [("root", 0), ("a", 1), ("a1", 2), ("a2", 2), ("b", 1)]
            .iter()
            .map(|&(n, d)| (n.to_string(), d))
            .collect();
        assert_eq!(select_after_delete(&deep, "a2").as_deref(), Some("a1"));
        assert_eq!(select_after_delete(&deep, "a1").as_deref(), Some("a2"));
    }

    #[test]
    fn long_names_have_the_requested_length() {
        assert_eq!(long_name('a', 255).chars().count(), 255);
        assert_eq!(long_name('b', 0), "");
        assert_eq!(long_name('a', 3), "aaa");
        assert_eq!(NAME_MAX + 1, 256);
    }

    #[test]
    fn app_thread_counts_must_stay_equal() {
        let before = ThreadCounts {
            total: 10,
            app: 2,
            io: 1,
            scan: 1,
            watch: 0,
            git: 0,
            pty: 0,
        };
        assert!(
            threads_verdict(
                before,
                ThreadCounts {
                    total: 12,
                    ..before
                }
            )
            .is_ok()
        );
        let leaked = ThreadCounts {
            total: 9,
            app: 3,
            ..before
        };
        assert!(threads_verdict(before, leaked).is_err());
        assert!(threads_verdict(leaked, leaked).is_err());
        assert!(threads_verdict(before, ThreadCounts { scan: 0, ..before }).is_err());
        // 単位 #10：監視のスレッドが 1 つあるのは安定（io・scan に加えて 3）。2 つは漏れ
        let watched = ThreadCounts {
            app: 3,
            watch: 1,
            ..before
        };
        assert!(watched.stable_workers());
        assert!(threads_verdict(watched, watched).is_ok());
        assert!(
            !ThreadCounts {
                app: 4,
                watch: 2,
                ..before
            }
            .stable_workers()
        );
        // 単位 #21：Git レーン（ulide-worker-git）1 つは安定（io・scan・watch・git で 4）。2 つは漏れ
        let with_git = ThreadCounts {
            app: 4,
            watch: 1,
            git: 1,
            ..before
        };
        assert!(with_git.stable_workers());
        assert!(threads_verdict(with_git, with_git).is_ok());
        assert!(
            !ThreadCounts {
                app: 5,
                watch: 1,
                git: 2,
                ..before
            }
            .stable_workers()
        );
    }

    #[test]
    fn cleanup_must_leave_nothing() {
        let (ok, note) = cleanup_verdict(0, 0, 0);
        assert!(ok && note.contains("0 test item(s)") && note.contains("0 test subst"));
        assert!(!cleanup_verdict(1, 0, 0).0);
        assert!(!cleanup_verdict(0, 2, 0).0);
        assert!(!cleanup_verdict(0, 0, 1).0);
        assert!(cleanup_verdict(3, 0, 0).1.contains("3 test item(s)"));
    }

    #[test]
    fn clipboard_paths_compare_loosely() {
        assert!(same_path("C:\\W\\ops-1\\a.rs", "c:/w/ops-1/a.rs"));
        assert!(same_path("\\\\?\\C:\\w\\a.rs", "C:\\w\\a.rs"));
        assert!(!same_path("C:\\w\\a.rs", "C:\\w\\b.rs"));
        assert!(!same_path("", "C:\\w\\a.rs"));
    }

    #[test]
    fn frame_lines_are_found_only_when_long_enough() {
        let c = LIGHT.focus_border;
        // 幅 60 の枠（上辺 y=5・下辺 y=26）と、縦の線（ペインの枠）
        let draw = |x: i32, y: i32| {
            if ((5..65).contains(&x) && (y == 5 || y == 26)) || x == 2 {
                c
            } else {
                0xFFFFFF
            }
        };
        let s = shot(80, 40, draw);
        assert_eq!(frame_runs(&s, (0, 0, 80, 40), c, TOL, 30), 2);
        // 縦の線だけの範囲では 0
        assert_eq!(frame_runs(&s, (0, 0, 4, 40), c, TOL, 30), 0);
        // 短い線は数えない
        assert_eq!(frame_runs(&s, (0, 0, 80, 40), c, TOL, 61), 0);
        // 範囲外は切り詰める
        assert_eq!(frame_runs(&s, (-10, -10, 200, 200), c, TOL, 30), 2);
    }

    #[test]
    fn ink_and_diff_pixels() {
        let a = shot(60, 30, |x, y| {
            if (10..14).contains(&x) && (10..14).contains(&y) {
                0x1F1F1F
            } else {
                0xF3F3F3
            }
        });
        let b = shot(60, 30, |_, _| 0xF3F3F3);
        assert_eq!(ink_px(&a, (0, 0, 60, 30)), 16);
        assert_eq!(ink_px(&b, (0, 0, 60, 30)), 0);
        assert_eq!(diff_px(&a, &b, (0, 0, 60, 30)), 16);
        assert_eq!(diff_px(&a, &a, (0, 0, 60, 30)), 0);
        assert_eq!(tab_px((10, 5, 120, 28)), (10, 5, 130, 33));
    }

    #[test]
    fn kids_are_the_direct_children_only() {
        let mk = |n: &str, d: u64, k: &str| crate::probe::TreeRow {
            name: n.to_string(),
            depth: d,
            kind: k.to_string(),
            ..Default::default()
        };
        let t = TreeInfo {
            rows: vec![
                mk("root", 0, "dir"),
                mk("src", 1, "dir"),
                mk("model", 2, "dir"),
                mk("domain.rs", 3, "file"),
                mk("lib.rs", 2, "file"),
                mk("…", 2, "loading"),
                mk("a.rs", 1, "file"),
            ],
            ..Default::default()
        };
        assert_eq!(
            kids(&t, "src"),
            vec![("model".to_string(), true), ("lib.rs".to_string(), false)]
        );
        assert_eq!(kid_names(&t, "model"), s(&["domain.rs"]));
        assert_eq!(kid_names(&t, "a.rs"), Vec::<String>::new());
        assert_eq!(kid_names(&t, "none"), Vec::<String>::new());
        assert_eq!(kid_names(&t, "root"), s(&["src", "a.rs"]));
    }

    #[test]
    fn disk_snapshot_lists_nested_entries() {
        let dir = std::env::temp_dir().join(format!("ulide-e2e-ops-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("d")).unwrap();
        fs::write(dir.join("a.txt"), b"x").unwrap();
        fs::write(dir.join("d").join("b.txt"), b"y").unwrap();
        assert_eq!(snapshot(&dir), s(&["a.txt", "d\\", "d\\b.txt"]));
        assert_eq!(disk_names(&dir), s(&["a.txt", "d"]));
        let k = disk_kids(&dir);
        assert!(k.contains(&("d".to_string(), true)) && k.contains(&("a.txt".to_string(), false)));
        assert!(exists(&dir.join("a.txt")) && !exists(&dir.join("zz")));
        let _ = fs::remove_dir_all(&dir);
        assert!(snapshot(&dir).is_empty());
    }
}
