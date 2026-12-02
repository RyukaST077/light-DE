//! `ulide-perf watchperf [--exe <path>]`（specs/010-external-change/contracts/perf-cli.md §3：SC-001・SC-002・SC-005〜SC-009）。
//!
//! 時間は「道具の外部操作の完了（`std::fs` で書いて閉じた直後）の QPC」から、probe の `marks.fsapply`（反映後の最初の描画）まで。
//! QPC は同じ PC の全プロセスで共通。入力の遅延は `ULIDE_PERF_INPUT_LOG`（単位 #2 の `latency` と同じ）、応答なしは
//! `SendMessageTimeout(WM_NULL, 100 ms)` を 100 ms ごとに送って数える。
//!
//! - WP1 ツリーへの反映：`xw` の `src` を展開し、作成・名前変更・削除を各 20 回（毎回 300 ms 空ける。最初に 1 周を捨てる）。
//! - WP2 タブの再読み込み：ワークスペース内（`src\a.rs`）・外（`o1\x.txt`）の保存済みのタブへの書き込み各 20 回。2 つ目のウィンドウ
//!   からの保存 10 回は、保存の内容がディスクに現れた時刻（道具が読んで確かめる）から 1 つ目のウィンドウの反映まで。
//! - WP3 大量の変更：`burst` を展開し、道具の別スレッドが 10,000 ファイルを全速で作って全部消す間、20 ms ごとにエディタへ文字、
//!   100 ms ごとに `WM_NULL`。最後の削除から `burst` の子（表示中の行）が 0 になるまでを測る。
//! - WP4 echo：監視中の保存 20 回（`a.rs` 15 回、2 MB の `big.txt` 5 回）の `watch.reloads` の増加と `.tmp-` の行。
//! - WP5・WP6 アイドル：S2 を開き外のファイルを 3 つ開いて 10 秒後から、5 秒の CPU 時間と `watch.batches`、続けて 60 秒の CPU 率
//!   （単位 #1 の `idle` と同じ計算：全論理 CPU に対する平均）。
//! - WP7 メモリ：`ULIDE_PERF_WATCH_OFF=1`（基準）と監視ありで S2＋外の 10 フォルダのファイルを開いた 10 秒後の PWS、続けて
//!   S2 の下の試験用フォルダに 1,000 ファイルの作成と削除を 100 回した 10 秒後の PWS。
//! - WP8 スレッド：`ulide-fswatch` スレッドの数（`GetThreadDescription`）。ワークスペースを閉じる操作が UI に無いので、
//!   「ワークスペースなしの起動で外のタブを閉じた後」を 4 つ目の状態にする（契約からの差：下の `wp8`）。
//! - WP9 除外の静けさ：`.git\index` を 1,000 回書き換える間の `watch.batches` の増加と IDE の CPU 時間。
//!
//! パス・名前・内容は出力しない（原則 V）。測定中はマウス・キーボードに触らないこと。

use std::fs;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, HLOCAL, LocalFree};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::dialog;
use crate::e2e_ctx::Ed;
use crate::e2e_find::Polls;
use crate::e2e_ops::{OPEN_MS, focus_tree, select_row};
use crate::e2e_tree::{THEME_ENV, WORKSPACE_ENV};
use crate::fixtures::{self, WatchFixture};
use crate::input::{self, Mods};
use crate::latency::{DURING_BUDGET_MS, parse_input_log, select_samples};
use crate::open::OPEN_ENV;
use crate::probe::{Full, TreeInfo, WatchInfo, fnv1a};
use crate::proc;
use crate::report::{json_bool, json_num, median, percentile};
use crate::treeperf::s2_env;

/// 監視を作らない試験用の入口（`ULIDE_PERF_READY` があるときだけ IDE が読む：M-54）
pub const WATCH_OFF_ENV: &str = "ULIDE_PERF_WATCH_OFF";
/// 監視のスレッドの名前（`crates/platform-win32/src/fswatch.rs`）
const WATCH_THREAD: &str = "ulide-fswatch";

/// WP1・WP2：中央値・最大の上限（ms）
pub const APPLY_P50_MS: f64 = 500.0;
pub const APPLY_MAX_MS: f64 = 2000.0;
/// WP3：入力の遅延の p95・最後の変更から一致までの上限（ms）
pub const BURST_INPUT_P95_MS: f64 = DURING_BUDGET_MS;
pub const BURST_SETTLE_MS: f64 = 5000.0;
/// WP5：5 秒の CPU 時間の増加の上限（ms）
pub const IDLE_CPU_MAX_MS: f64 = 5.0;
/// WP6：アイドルの CPU 率の上限（%）。単位 #1 の `idle` と同じ
pub const IDLE_CPU_MAX_PCT: f64 = 0.1;
/// WP7：監視ありの増加・100 回の後の追加の増加の上限と、PWS の上限（MiB）
pub const WATCH_ON_MAX_MB: f64 = 0.5;
pub const BURST100_MAX_MB: f64 = 0.5;
pub const PWS_MAX_MB: f64 = 30.0;
/// WP8：期待するスレッドの数（起動直後／外のタブ 1 つ／外のタブ 10 フォルダ＋ワークスペース／全部閉じた後）
pub const EXPECTED_THREADS: [u32; 4] = [0, 1, 1, 0];
/// WP9：除外対象の書き換えの間の CPU 時間の上限（ms）
pub const EXCLUDED_CPU_MAX_MS: f64 = 20.0;

/// 回数
const WP1_EACH: usize = 20;
const WP2_EACH: usize = 20;
const WP2_WIN2: usize = 10;
const WP3_FILES: usize = 10_000;
const WP4_SMALL_SAVES: usize = 15;
const WP4_BIG_SAVES: usize = 5;
const WP7_ROUNDS: usize = 100;
const WP7_FILES: usize = 1000;
const WP9_WRITES: usize = 1000;
/// 外部操作の間・反映の待ちの上限
const GAP: Duration = Duration::from_millis(300);
const APPLY_WAIT_MS: u64 = 10_000;
/// 反映を見てから `marks.fsapply` を読み直すまでの待ち（`wait_done` と同じ。後続の描画を取りこぼさない）
const MARK_REREAD: Duration = Duration::from_millis(50);
/// WP3：文字・`WM_NULL` を送る間隔
const TYPE_EVERY: Duration = Duration::from_millis(20);
const NULL_EVERY: Duration = Duration::from_millis(100);
/// WP3：一致を待つ上限と、一致を見てから確かめ直すまでの待ち
const SETTLE_WAIT: Duration = Duration::from_secs(30);
const SETTLE_RECHECK: Duration = Duration::from_millis(300);
/// WP4：保存の完了を待つ上限（ms）と、完了後に echo を見張る長さ
const SAVE_WAIT_MS: u64 = 15_000;
const ECHO_WATCH: Duration = Duration::from_millis(800);
/// WP5・WP6：開いてから測り始めるまで、WP5・WP6 の長さ
const IDLE_SETTLE: Duration = Duration::from_secs(10);
const IDLE_SHORT: Duration = Duration::from_secs(5);
const IDLE_LONG: Duration = Duration::from_secs(60);
/// WP7：各段の後の待ちと試験用フォルダの名前
const MEM_SETTLE: Duration = Duration::from_secs(10);
const WP7_DIR: &str = "wp7-burst";
/// WP7 の監視なし・ありの起動の組の数（中央値で比べる）
const WP7_PAIRS: usize = 3;
/// WP8：スレッドの数を数える待ちの上限
const THREAD_WAIT: Duration = Duration::from_secs(2);
const THREAD_CLOSE_WAIT: Duration = Duration::from_secs(1);
const MB: f64 = 1024.0 * 1024.0;

// ---------------------------------------------------------------------------------------------
// 結果と判定（純粋関数）

/// `watchperf` の結果。測れなかった・失敗した値は NaN（JSON では null）
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub tree_apply_p50_ms: f64,
    pub tree_apply_max_ms: f64,
    pub reload_in_p50_ms: f64,
    pub reload_out_p50_ms: f64,
    pub reload_win2_p50_ms: f64,
    pub reload_max_ms: f64,
    pub burst_input_p95_ms: f64,
    pub hangs: usize,
    pub burst_settle_ms: f64,
    pub overflows: u64,
    pub self_reloads: u64,
    pub temp_rows: usize,
    pub idle_cpu_ms: f64,
    pub idle_batches: u64,
    pub idle_cpu_pct: f64,
    pub watch_off_mb: f64,
    pub watch_on_delta_mb: f64,
    pub burst100_delta_mb: f64,
    pub watch_threads: [u32; 4],
    pub excluded_batches: u64,
    pub excluded_cpu_ms: f64,
}

impl Report {
    /// WP7 の最後の PWS（監視あり・100 回の後）
    pub fn last_mb(&self) -> f64 {
        self.watch_off_mb + self.watch_on_delta_mb + self.burst100_delta_mb
    }

    /// WP1〜WP9 の合否（NaN は不合格）
    pub fn checks(&self) -> [(&'static str, bool); 9] {
        [
            (
                "WP1",
                self.tree_apply_p50_ms <= APPLY_P50_MS && self.tree_apply_max_ms <= APPLY_MAX_MS,
            ),
            (
                "WP2",
                self.reload_in_p50_ms <= APPLY_P50_MS
                    && self.reload_out_p50_ms <= APPLY_P50_MS
                    && self.reload_win2_p50_ms <= APPLY_P50_MS
                    && self.reload_max_ms <= APPLY_MAX_MS,
            ),
            (
                "WP3",
                self.hangs == 0
                    && self.burst_input_p95_ms <= BURST_INPUT_P95_MS
                    && self.burst_settle_ms <= BURST_SETTLE_MS,
            ),
            ("WP4", self.self_reloads == 0 && self.temp_rows == 0),
            (
                "WP5",
                self.idle_cpu_ms <= IDLE_CPU_MAX_MS && self.idle_batches == 0,
            ),
            ("WP6", self.idle_cpu_pct <= IDLE_CPU_MAX_PCT),
            (
                "WP7",
                self.watch_on_delta_mb <= WATCH_ON_MAX_MB
                    && self.burst100_delta_mb <= BURST100_MAX_MB
                    && self.last_mb() <= PWS_MAX_MB,
            ),
            ("WP8", self.watch_threads == EXPECTED_THREADS),
            (
                "WP9",
                self.excluded_batches == 0 && self.excluded_cpu_ms <= EXCLUDED_CPU_MAX_MS,
            ),
        ]
    }

    pub fn pass(&self) -> bool {
        self.checks().iter().all(|c| c.1)
    }

    /// 1 行の JSON（契約 §3 の出力のキーの順）
    pub fn json(&self) -> String {
        let t = self.watch_threads;
        format!(
            "{{\"kind\":\"watchperf\",\"tree_apply_p50_ms\":{},\"tree_apply_max_ms\":{},\"reload_in_p50_ms\":{},\"reload_out_p50_ms\":{},\"reload_win2_p50_ms\":{},\"reload_max_ms\":{},\"burst_input_p95_ms\":{},\"hangs\":{},\"burst_settle_ms\":{},\"overflows\":{},\"self_reloads\":{},\"temp_rows\":{},\"idle_cpu_ms\":{},\"idle_batches\":{},\"idle_cpu_pct\":{},\"watch_off_mb\":{},\"watch_on_delta_mb\":{},\"burst100_delta_mb\":{},\"watch_threads\":[{},{},{},{}],\"excluded_batches\":{},\"excluded_cpu_ms\":{},\"pass\":{}}}",
            json_num(self.tree_apply_p50_ms),
            json_num(self.tree_apply_max_ms),
            json_num(self.reload_in_p50_ms),
            json_num(self.reload_out_p50_ms),
            json_num(self.reload_win2_p50_ms),
            json_num(self.reload_max_ms),
            json_num(self.burst_input_p95_ms),
            self.hangs,
            json_num(self.burst_settle_ms),
            self.overflows,
            self.self_reloads,
            self.temp_rows,
            json_num(self.idle_cpu_ms),
            self.idle_batches,
            json_num(self.idle_cpu_pct),
            json_num(self.watch_off_mb),
            json_num(self.watch_on_delta_mb),
            json_num(self.burst100_delta_mb),
            t[0],
            t[1],
            t[2],
            t[3],
            self.excluded_batches,
            json_num(self.excluded_cpu_ms),
            json_bool(self.pass()),
        )
    }

    /// 人が読む要約（標準エラー）
    pub fn summary(&self) -> String {
        let v = |ok: bool| if ok { "PASS" } else { "FAIL" };
        let c = self.checks();
        format!(
            "watchperf: WP1 tree apply p50 {:.1} / max {:.1} ms (<= {APPLY_P50_MS} / {APPLY_MAX_MS}) {}; WP2 reload in {:.1} / out {:.1} / win2 {:.1} ms (p50 <= {APPLY_P50_MS}), max {:.1} ms (<= {APPLY_MAX_MS}) {}; WP3 burst input p95 {:.2} ms (<= {BURST_INPUT_P95_MS}), hangs {} (= 0), settle {:.0} ms (<= {BURST_SETTLE_MS}), overflows {} (recorded) {}; WP4 self reloads {} (= 0), temp rows {} (= 0) {}; WP5 idle CPU {:.2} ms (<= {IDLE_CPU_MAX_MS}), batches {} (= 0) {}; WP6 idle CPU {:.4}% (<= {IDLE_CPU_MAX_PCT}) {}; WP7 off {:.1} MiB, on {:+.2} (<= {WATCH_ON_MAX_MB}), after 100 bursts {:+.2} (<= {BURST100_MAX_MB}), last {:.1} MiB (<= {PWS_MAX_MB}) {}; WP8 threads {:?} (= {:?}) {}; WP9 excluded batches {} (= 0), CPU {:.2} ms (<= {EXCLUDED_CPU_MAX_MS}) {} -> {}",
            self.tree_apply_p50_ms,
            self.tree_apply_max_ms,
            v(c[0].1),
            self.reload_in_p50_ms,
            self.reload_out_p50_ms,
            self.reload_win2_p50_ms,
            self.reload_max_ms,
            v(c[1].1),
            self.burst_input_p95_ms,
            self.hangs,
            self.burst_settle_ms,
            self.overflows,
            v(c[2].1),
            self.self_reloads,
            self.temp_rows,
            v(c[3].1),
            self.idle_cpu_ms,
            self.idle_batches,
            v(c[4].1),
            self.idle_cpu_pct,
            v(c[5].1),
            self.watch_off_mb,
            self.watch_on_delta_mb,
            self.burst100_delta_mb,
            self.last_mb(),
            v(c[6].1),
            self.watch_threads,
            EXPECTED_THREADS,
            v(c[7].1),
            self.excluded_batches,
            self.excluded_cpu_ms,
            v(c[8].1),
            v(self.pass()),
        )
    }
}

fn med(v: &[f64]) -> f64 {
    median(v).unwrap_or(f64::NAN)
}

fn pct(v: &[f64], n: usize) -> f64 {
    percentile(v, n).unwrap_or(f64::NAN)
}

/// CPU 時間の増加（100 ns 単位）を、`wall_ms` の間の全論理 CPU に対する平均（%）にする（単位 #1 の `idle` と同じ計算）
pub fn cpu_pct(delta_100ns: u64, wall_ms: f64, cpus: usize) -> f64 {
    if wall_ms <= 0.0 {
        return f64::NAN;
    }
    delta_100ns as f64 / 10_000.0 / wall_ms * 100.0 / cpus.max(1) as f64
}

/// CPU 時間の増加（100 ns 単位）→ ms
pub fn cpu_ms(delta_100ns: u64) -> f64 {
    delta_100ns as f64 / 10_000.0
}

/// IDE の一時ファイル（保存の途中のファイル）の行か
pub fn is_temp_row(name: &str) -> bool {
    name.starts_with(".tmp-")
}

/// 表示中の行のうち一時ファイルの行の数
pub fn temp_row_count(t: &TreeInfo) -> usize {
    t.rows.iter().filter(|r| is_temp_row(&r.name)).count()
}

/// `name` の行の直下以降（より深い行）の数。行が無ければ None
pub fn child_rows(t: &TreeInfo, name: &str) -> Option<usize> {
    let i = t.rows.iter().position(|r| r.name == name)?;
    let depth = t.rows[i].depth;
    Some(
        t.rows[i + 1..]
            .iter()
            .take_while(|r| r.depth > depth)
            .count(),
    )
}

/// WP3：`burst` が展開・読み込み済みで子の行が 0（ディスクは全部消した後）
pub fn burst_matches(f: &Full) -> bool {
    f.tree.as_ref().is_some_and(|t| {
        t.row("burst")
            .is_some_and(|r| r.expanded && r.state == "loaded")
            && child_rows(t, "burst") == Some(0)
    })
}

/// タブ `name` の内容のハッシュ（`tabs[].hash`。無ければアクティブなときの `hash`）
pub fn tab_hash(f: &Full, name: &str) -> Option<u64> {
    f.tab_ops(name)
        .and_then(|t| t.hash)
        .or_else(|| f.is_active(name).then_some(f.p.hash))
}

fn has_row(f: &Full, name: &str) -> bool {
    f.tree.as_ref().is_some_and(|t| t.row(name).is_some())
}

/// 読み込み直しの試験用の本文（20 行。`tag`・`k` ごとに内容が変わる）
fn body(tag: &str, k: usize) -> String {
    (1..=20)
        .map(|i| format!("let {tag}{k}_{i:02} = {i};\n"))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// 実行の道具

fn mark_fsapply(f: &Full) -> i64 {
    f.marks.map_or(0, |m| m.fsapply)
}

fn watch_of(ed: &Ed) -> Result<WatchInfo, String> {
    ed.full()?
        .watch
        .ok_or_else(|| "the probe has no `watch` (the IDE predates unit #10?)".to_string())
}

fn pws_mb(ed: &Ed) -> Result<f64, String> {
    ed.ide
        .memory()
        .map(|(pws, _)| pws as f64 / MB)
        .ok_or_else(|| "cannot read the IDE memory".to_string())
}

/// IDE の CPU 時間（100 ns 単位）。`GetProcessTimes` は 15.625 ms 刻みで WP5（≤ 5 ms）・WP9（≤ 20 ms）の判定に粗すぎるので、
/// サイクル時間（`QueryProcessCycleTime`）を TSC の周波数で時間に直す
fn cpu_now(ed: &Ed) -> Result<u64, String> {
    let cycles = ed
        .ide
        .cycles()
        .ok_or_else(|| "the IDE exited".to_string())?;
    Ok(cycles_to_100ns(cycles, tsc_hz()))
}

/// サイクル → 100 ns 単位
pub fn cycles_to_100ns(cycles: u64, hz: f64) -> u64 {
    (cycles as f64 / hz * 10_000_000.0) as u64
}

/// サイクル時間の周波数（不変 TSC）。自分のスレッドを 200 ms 回して QPC と比べる（1 回だけ）。
/// 途中で割り込まれるとサイクルが少なく数えられ、周波数は小さく・CPU 時間は大きく出る（判定には安全な側）
fn tsc_hz() -> f64 {
    static HZ: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *HZ.get_or_init(|| {
        use windows::Win32::System::Threading::GetCurrentThread;
        use windows::Win32::System::WindowsProgramming::QueryThreadCycleTime;
        let read = || {
            let mut c = 0u64;
            unsafe {
                let _ = QueryThreadCycleTime(GetCurrentThread(), &mut c);
            }
            c
        };
        let (q0, c0) = (proc::qpc(), read());
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(200) {
            std::hint::spin_loop();
        }
        let (q1, c1) = (proc::qpc(), read());
        let ms = proc::qpc_ms(q0, q1);
        (c1.saturating_sub(c0) as f64 / ms * 1000.0).max(1.0)
    })
}

fn log_path() -> PathBuf {
    std::env::temp_dir().join(format!("ulide-watchperf-{}.json", std::process::id()))
}

fn path_s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `ULIDE_PERF_*` を足して IDE を起動する。`OPEN_ENV` があれば `.opened` まで、`WORKSPACE_ENV` があればルートの一覧まで待ち、
/// ツリーにフォーカスを置く
fn launch(exe: &Path, extra: &[(&str, String)]) -> Result<Ed<'static>, String> {
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "light")];
    env.extend(extra.iter().map(|(k, v)| (*k, v.as_str())));
    let has = |key: &str| extra.iter().any(|(k, _)| *k == key);
    let ed = Ed::launch_bare(exe, None, &env)?;
    if has(OPEN_ENV) && ed.ide.wait_opened(30_000).is_none() {
        return Err(".opened did not arrive within 30 s (or the IDE exited)".into());
    }
    if has(WORKSPACE_ENV) {
        ed.wait("the workspace root is listed", OPEN_MS, |f| {
            f.tree
                .as_ref()
                .is_some_and(|t| t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded"))
        })?;
    }
    ed.dock()?;
    if has(WORKSPACE_ENV) {
        focus_tree(&ed)?;
    }
    Ok(ed)
}

/// 外部の変更（`after`＝`t0` より後）の反映を待つ：`pred` が成り立ち `marks.fsapply > after` になったら、少し待って
/// `marks.fsapply` を読み直す（反映後の最初の描画の印）。印（QPC）を返す
fn wait_apply(
    ed: &Ed,
    what: &str,
    after: i64,
    pred: impl Fn(&Full) -> bool,
) -> Result<i64, String> {
    let started = Instant::now();
    let mut last: Option<Full> = None;
    loop {
        if started.elapsed() > Duration::from_millis(APPLY_WAIT_MS) {
            return Err(format!(
                "{what}: not applied within {APPLY_WAIT_MS} ms ({})",
                last.map_or("probe did not answer".into(), |f| format!(
                    "{}; watch {:?}",
                    f.brief(),
                    f.watch
                ))
            ));
        }
        if let Ok(f) = ed.full() {
            if pred(&f) && mark_fsapply(&f) > after {
                sleep(MARK_REREAD);
                let again = ed.full().map_or(0, |g| mark_fsapply(&g));
                return Ok(again.max(mark_fsapply(&f)));
            }
            last = Some(f);
        }
        sleep(Duration::from_millis(3));
    }
}

/// 道具の操作 `op`（書いて閉じる）を行い、その直後の QPC から `pred` を満たす反映の描画までの ms
fn apply_ms(
    ed: &Ed,
    what: &str,
    op: impl FnOnce() -> Result<(), String>,
    pred: impl Fn(&Full) -> bool,
) -> Result<f64, String> {
    op()?;
    let t0 = proc::qpc();
    let mark = wait_apply(ed, what, t0, pred)?;
    Ok(proc::qpc_ms(t0, mark).max(0.0))
}

fn io_err<T>(what: &str, r: std::io::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

/// フォルダ `name` を → で展開して読み込みを待つ（展開済みなら何もしない）
fn expand_dir(ed: &Ed, name: &str) -> Result<(), String> {
    let loaded = |f: &Full| {
        f.tree
            .as_ref()
            .and_then(|t| t.row(name))
            .is_some_and(|r| r.expanded && r.state == "loaded")
    };
    select_row(ed, name)?;
    if loaded(&ed.full()?) {
        return Ok(());
    }
    ed.fg()?;
    input::tap(VK_RIGHT);
    ed.wait(&format!("{name} expands"), OPEN_MS, loaded)?;
    Ok(())
}

/// ツリーの行 `name` を Enter で開き、そのタブがアクティブになるまで待つ
fn open_tree_file(ed: &Ed, name: &str) -> Result<Full, String> {
    select_row(ed, name)?;
    ed.fg()?;
    input::tap(VK_RETURN);
    ed.wait(&format!("{name} opens"), OPEN_MS, |f| {
        f.is_active(name) && !f.busy() && f.dialog.is_none()
    })
}

/// ワークスペース外のファイルを Ctrl+O で開く（内容のハッシュで開けたことを確かめる）
fn open_outside(ed: &Ed, path: &Path) -> Result<Full, String> {
    let want = fnv1a(&io_err("outside file", fs::read(path))?);
    ed.fg()?;
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&ed.ide, path)?;
    ed.wait("the outside file opens", OPEN_MS, |f| {
        f.p.hash == want && !f.busy() && f.dialog.is_none()
    })
}

/// フォーカスをエディタへ移す（ツリーにあれば F6、最大 4 回）
fn to_editor(ed: &Ed) -> Result<(), String> {
    for _ in 0..4 {
        if ed.full()?.tree.as_ref().is_none_or(|t| !t.focus) {
            return Ok(());
        }
        ed.fg()?;
        input::tap(VK_F6);
        sleep(Duration::from_millis(250));
    }
    Err("F6 did not move the focus to the editor".into())
}

fn outside_file(fx: &WatchFixture, n: usize) -> PathBuf {
    fx.outside.join(format!("o{n}")).join("x.txt")
}

/// IDE を閉じて入力ログを読む（ログは終了時に書かれる）
fn finish_and_read_log(ed: Ed, log: &Path) -> Result<(i64, Vec<(i64, i64)>), String> {
    ed.finish();
    let text = fs::read_to_string(log).map_err(|e| format!("input log not written: {e}"))?;
    let _ = fs::remove_file(log);
    parse_input_log(&text).ok_or_else(|| "input log could not be parsed".to_string())
}

/// プロセス `pid` の `ulide-fswatch` スレッドの数（`GetThreadDescription`）。数えられなければ None
pub fn fswatch_threads(pid: u32) -> Option<u32> {
    // SAFETY: THREADENTRY32 のサイズを初期化し、開いたハンドルは OwnedHandle が閉じる。
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).ok()?;
        let _snapshot = OwnedHandle::from_raw_handle(snap.0);
        let mut e = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        match Thread32First(snap, &mut e) {
            Err(err) if err.code() == ERROR_NO_MORE_FILES.to_hresult() => return Some(0),
            Err(_) => return None,
            Ok(()) => {}
        }
        let want: Vec<u16> = WATCH_THREAD.encode_utf16().collect();
        let mut n = 0;
        loop {
            if e.th32OwnerProcessID == pid
                && let Ok(thread) =
                    OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, e.th32ThreadID)
            {
                let _thread = OwnedHandle::from_raw_handle(thread.0);
                if let Ok(description) = GetThreadDescription(thread)
                    && !description.is_null()
                {
                    n += u32::from(description.as_wide() == want.as_slice());
                    let _ = LocalFree(Some(HLOCAL(description.0.cast())));
                }
            }
            match Thread32Next(snap, &mut e) {
                Err(err) if err.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
                Err(_) => return None,
                Ok(()) => {}
            }
        }
        Some(n)
    }
}

/// スレッドの数が `want` になるまで最大 `within` 待ち、最後に数えた値を返す
fn wait_threads(pid: u32, want: u32, within: Duration) -> Result<u32, String> {
    let end = Instant::now() + within;
    loop {
        let n = fswatch_threads(pid).ok_or("cannot count the IDE threads")?;
        if n == want || Instant::now() >= end {
            return Ok(n);
        }
        sleep(Duration::from_millis(20));
    }
}

// ---------------------------------------------------------------------------------------------
// WP1・WP9：`xw` を開いた 1 回の起動

struct TreeRun {
    apply: Vec<f64>,
    excluded_batches: u64,
    excluded_cpu_ms: f64,
}

/// WP1 の 1 周（作成 → 名前変更 → 削除）。各操作の ms を `out` に足す
fn tree_cycle(ed: &Ed, src: &Path, k: usize, out: &mut Vec<f64>) -> Result<(), String> {
    let (a, b) = (format!("n{k:02}.rs"), format!("m{k:02}.rs"));
    let (pa, pb) = (src.join(&a), src.join(&b));
    out.push(apply_ms(
        ed,
        "create",
        || io_err("create", fs::write(&pa, "fn created() {}\n")),
        |f| has_row(f, &a),
    )?);
    sleep(GAP);
    out.push(apply_ms(
        ed,
        "rename",
        || io_err("rename", fs::rename(&pa, &pb)),
        |f| has_row(f, &b) && !has_row(f, &a),
    )?);
    sleep(GAP);
    out.push(apply_ms(
        ed,
        "delete",
        || io_err("delete", fs::remove_file(&pb)),
        |f| !has_row(f, &b),
    )?);
    sleep(GAP);
    Ok(())
}

fn wp1_wp9(exe: &Path, fx: &WatchFixture) -> Result<TreeRun, String> {
    let ed = launch(exe, &[(WORKSPACE_ENV, path_s(&fx.workspace))])?;
    let r = (|| -> Result<TreeRun, String> {
        let src = fx.workspace.join("src");
        expand_dir(&ed, "src")?;
        eprintln!("watchperf: WP1 (tree apply) 1 warm-up + {WP1_EACH} x create/rename/delete ...");
        tree_cycle(&ed, &src, 99, &mut Vec::new())?;
        let mut apply = Vec::new();
        for k in 0..WP1_EACH {
            tree_cycle(&ed, &src, k, &mut apply)?;
        }

        eprintln!("watchperf: WP9 (excluded folder) {WP9_WRITES} writes to .git\\index ...");
        sleep(Duration::from_secs(1));
        let index = fx.workspace.join(".git").join("index");
        let b0 = watch_of(&ed)?.batches;
        let c0 = cpu_now(&ed)?;
        for k in 0..WP9_WRITES {
            io_err(
                "write .git/index",
                fs::write(&index, format!("fake index {k}\n")),
            )?;
        }
        sleep(Duration::from_secs(1));
        let c1 = cpu_now(&ed)?;
        let b1 = watch_of(&ed)?.batches;
        Ok(TreeRun {
            apply,
            excluded_batches: b1.saturating_sub(b0),
            excluded_cpu_ms: cpu_ms(c1.saturating_sub(c0)),
        })
    })();
    ed.finish();
    r
}

// ---------------------------------------------------------------------------------------------
// WP2：タブの再読み込み

struct ReloadRun {
    inside: Vec<f64>,
    outside: Vec<f64>,
    win2: Vec<f64>,
}

/// タブ `name`（アクティブ）のファイル `path` を `text` に書き換え、タブの内容が一致する反映までの ms
fn reload_once(ed: &Ed, name: &str, path: &Path, text: &str) -> Result<f64, String> {
    let want = fnv1a(text.as_bytes());
    apply_ms(
        ed,
        "reload",
        || io_err("write", fs::write(path, text)),
        |f| tab_hash(f, name) == Some(want) && f.dialog.is_none(),
    )
}

/// ディスクの `path` の内容のハッシュが `want` になるのを待ち、そのときの QPC を返す（全速で読む）
fn wait_disk(path: &Path, want: u64) -> Result<i64, String> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        if fs::read(path).is_ok_and(|b| fnv1a(&b) == want) {
            return Ok(proc::qpc());
        }
        std::thread::yield_now();
    }
    Err("window 2's save did not reach the disk within 10 s".into())
}

/// 2 つ目のウィンドウ（同じ exe）で `path` を開き、1 文字足して Ctrl+S を `WP2_WIN2 + 1` 回（最初の 1 回は捨てる）。
/// 1 つ目のウィンドウ `ed1` の反映までの ms
fn win2_saves(exe: &Path, ed1: &Ed, name: &str, path: &Path) -> Result<Vec<f64>, String> {
    let ed2 = launch(exe, &[(OPEN_ENV, path_s(path))])?;
    let r = (|| -> Result<Vec<f64>, String> {
        let mut out = Vec::new();
        for k in 0..=WP2_WIN2 {
            ed2.fg()?;
            let before = ed2.full()?.p.hash;
            input::type_text("x");
            let typed = ed2.wait("window 2 edit", 5000, |f| f.dirty() && f.p.hash != before)?;
            let want = typed.p.hash;
            let t_send = proc::qpc();
            input::chord(Mods::CTRL, VK_S);
            // 保存の内容がディスクに現れた時刻を起点にする（書く側は IDE の 2 つ目のウィンドウ）。反映の印は送る前より後なら有効
            let t0 = wait_disk(path, want)?;
            let mark = wait_apply(ed1, "window 2 save", t_send, |f| {
                tab_hash(f, name) == Some(want)
            })?;
            ed2.wait("window 2 save completes", 10_000, |f| {
                !f.dirty() && !f.busy() && f.dialog.is_none()
            })?;
            if k > 0 {
                out.push(proc::qpc_ms(t0, mark).max(0.0));
            }
            sleep(GAP);
        }
        Ok(out)
    })();
    ed2.finish();
    r
}

fn wp2(exe: &Path, fx: &WatchFixture) -> Result<ReloadRun, String> {
    let a = fx.workspace.join("src").join("a.rs");
    let x = outside_file(fx, 1);
    let ed = launch(exe, &[(WORKSPACE_ENV, path_s(&fx.workspace))])?;
    let r = (|| -> Result<ReloadRun, String> {
        expand_dir(&ed, "src")?;
        open_tree_file(&ed, "a.rs")?;
        eprintln!("watchperf: WP2 (reload) in the workspace x{WP2_EACH} ...");
        reload_once(&ed, "a.rs", &a, &body("w", 0))?;
        let mut inside = Vec::new();
        for k in 1..=WP2_EACH {
            inside.push(reload_once(&ed, "a.rs", &a, &body("i", k))?);
            sleep(GAP);
        }
        eprintln!("watchperf: WP2 (reload) saved from a second window x{WP2_WIN2} ...");
        let win2 = win2_saves(exe, &ed, "a.rs", &a)?;
        eprintln!("watchperf: WP2 (reload) outside the workspace x{WP2_EACH} ...");
        open_outside(&ed, &x)?;
        reload_once(&ed, "x.txt", &x, &body("w", 0))?;
        let mut outside = Vec::new();
        for k in 1..=WP2_EACH {
            outside.push(reload_once(&ed, "x.txt", &x, &body("o", k))?);
            sleep(GAP);
        }
        Ok(ReloadRun {
            inside,
            outside,
            win2,
        })
    })();
    ed.finish();
    r
}

// ---------------------------------------------------------------------------------------------
// WP3：大量の変更

/// 入力の窓（QPC）・最後の変更から一致までの ms・`watch.overflows` の増加
type BurstDone = (Option<(i64, i64)>, f64, u64);

struct BurstRun {
    input_p95_ms: f64,
    hangs: usize,
    settle_ms: f64,
    overflows: u64,
}

/// `dir` に `n` 個の空ファイルを全速で作って全部消す（別スレッド）。最後の削除の直後の QPC
fn burst_files(dir: &Path, n: usize) -> Result<i64, String> {
    let name = |i: usize| dir.join(format!("b{i:05}.txt"));
    for i in 0..n {
        io_err("burst create", fs::File::create(name(i)))?;
    }
    for i in 0..n {
        io_err("burst delete", fs::remove_file(name(i)))?;
    }
    Ok(proc::qpc())
}

/// 最後の変更（`t_last`）から `burst` の子の一致までの ms。一致を見てから少し待って、もう一度確かめる
fn wait_burst_match(ed: &Ed, t_last: i64) -> Result<f64, String> {
    let started = Instant::now();
    loop {
        if ed.full().is_ok_and(|f| burst_matches(&f)) {
            let t = proc::qpc();
            sleep(SETTLE_RECHECK);
            if ed.full().is_ok_and(|f| burst_matches(&f)) {
                return Ok(proc::qpc_ms(t_last, t).max(0.0));
            }
        }
        if started.elapsed() > SETTLE_WAIT {
            return Err("the children of burst did not match the disk within 30 s".into());
        }
        sleep(Duration::from_millis(5));
    }
}

fn wp3(exe: &Path, fx: &WatchFixture) -> Result<BurstRun, String> {
    let log = log_path();
    let _ = fs::remove_file(&log);
    let ed = launch(
        exe,
        &[
            (WORKSPACE_ENV, path_s(&fx.workspace)),
            (proc::INPUT_LOG_ENV, path_s(&log)),
        ],
    )?;
    let mut polls = Polls::default();
    let r = (|| -> Result<BurstDone, String> {
        expand_dir(&ed, "burst")?;
        to_editor(&ed)?;
        let ov0 = watch_of(&ed)?.overflows;
        eprintln!("watchperf: WP3 (burst) {WP3_FILES} files created and deleted ...");
        let dir = fx.workspace.join("burst");
        let writer = std::thread::spawn(move || burst_files(&dir, WP3_FILES));
        ed.fg()?;
        let hwnd = ed.ide.hwnd;
        let mut win: Option<(i64, i64)> = None;
        let (mut last_null, mut last_type) =
            (Instant::now() - NULL_EVERY, Instant::now() - TYPE_EVERY);
        while !writer.is_finished() {
            if last_null.elapsed() >= NULL_EVERY {
                polls.poll(hwnd);
                last_null = Instant::now();
            }
            if last_type.elapsed() >= TYPE_EVERY {
                let t = proc::qpc();
                input::type_text("a");
                last_type = Instant::now();
                win = Some(win.map_or((t, proc::qpc()), |(a, _)| (a, proc::qpc())));
            }
            sleep(Duration::from_millis(2));
        }
        let t_last = writer
            .join()
            .map_err(|_| "the burst writer thread panicked".to_string())??;
        let settle = wait_burst_match(&ed, t_last)?;
        let ov1 = watch_of(&ed)?.overflows;
        Ok((win, settle, ov1.saturating_sub(ov0)))
    })();
    let log_data = finish_and_read_log(ed, &log);
    let (win, settle_ms, overflows) = r?;
    let (freq, samples) = log_data?;
    let input = win.map_or_else(Vec::new, |(a, b)| select_samples(freq, &samples, a, b));
    if input.is_empty() {
        return Err(
            "the input log has no samples in the burst: the typed characters did not reach the app"
                .into(),
        );
    }
    Ok(BurstRun {
        input_p95_ms: pct(&input, 95),
        hangs: polls.hangs,
        settle_ms,
        overflows,
    })
}

// ---------------------------------------------------------------------------------------------
// WP4：echo

struct EchoRun {
    self_reloads: u64,
    temp_rows: usize,
}

/// アクティブなタブに 1 文字足して Ctrl+S し、保存の完了と、その後の echo の見張りの間に見えた `.tmp-` の行の最大数
fn save_once(ed: &Ed) -> Result<usize, String> {
    ed.fg()?;
    input::type_text("x");
    ed.wait("the edit marks the tab unsaved", 5000, |f| f.dirty())?;
    input::chord(Mods::CTRL, VK_S);
    let mut temp = 0;
    let started = Instant::now();
    loop {
        let f = ed.full()?;
        temp = temp.max(f.tree.as_ref().map_or(0, temp_row_count));
        if !f.dirty() && !f.busy() && f.dialog.is_none() {
            break;
        }
        if started.elapsed() > Duration::from_millis(SAVE_WAIT_MS) {
            return Err(format!(
                "the save did not complete within {SAVE_WAIT_MS} ms ({})",
                f.brief()
            ));
        }
        sleep(Duration::from_millis(5));
    }
    let end = Instant::now() + ECHO_WATCH;
    while Instant::now() < end {
        let f = ed.full()?;
        temp = temp.max(f.tree.as_ref().map_or(0, temp_row_count));
        sleep(TYPE_EVERY);
    }
    Ok(temp)
}

/// `n` 回保存する。（`watch.reloads` の増加、`.tmp-` の行の最大数）
fn save_series(ed: &Ed, n: usize) -> Result<(u64, usize), String> {
    let r0 = watch_of(ed)?.reloads;
    let mut temp = 0;
    for _ in 0..n {
        temp = temp.max(save_once(ed)?);
    }
    Ok((watch_of(ed)?.reloads.saturating_sub(r0), temp))
}

fn wp4(exe: &Path, fx: &WatchFixture) -> Result<EchoRun, String> {
    let ed = launch(exe, &[(WORKSPACE_ENV, path_s(&fx.workspace))])?;
    let r = (|| -> Result<EchoRun, String> {
        expand_dir(&ed, "src")?;
        open_tree_file(&ed, "a.rs")?;
        to_editor(&ed)?;
        eprintln!("watchperf: WP4 (echo) {WP4_SMALL_SAVES} saves of a.rs ...");
        let (r1, t1) = save_series(&ed, WP4_SMALL_SAVES)?;
        focus_tree(&ed)?;
        open_tree_file(&ed, "big.txt")?;
        to_editor(&ed)?;
        eprintln!("watchperf: WP4 (echo) {WP4_BIG_SAVES} saves of the 2 MB file ...");
        let (r2, t2) = save_series(&ed, WP4_BIG_SAVES)?;
        Ok(EchoRun {
            self_reloads: r1 + r2,
            temp_rows: t1.max(t2),
        })
    })();
    ed.finish();
    r
}

// ---------------------------------------------------------------------------------------------
// WP5・WP6：アイドル

struct IdleRun {
    cpu_ms: f64,
    batches: u64,
    cpu_pct: f64,
}

fn wp5_wp6(exe: &Path, fx: &WatchFixture) -> Result<IdleRun, String> {
    let ed = launch(exe, &s2_env()?)?;
    let r = (|| -> Result<IdleRun, String> {
        for n in 1..=3 {
            open_outside(&ed, &outside_file(fx, n))?;
        }
        eprintln!("watchperf: WP5 (idle) waiting 10 s, then 5 s ...");
        sleep(IDLE_SETTLE);
        let b0 = watch_of(&ed)?.batches;
        let c0 = cpu_now(&ed)?;
        sleep(IDLE_SHORT);
        let c1 = cpu_now(&ed)?;
        let w1 = watch_of(&ed)?;
        eprintln!(
            "watchperf: WP5 watch after: thread {}, targets {}, batches {}",
            w1.thread, w1.targets, w1.batches
        );
        eprintln!("watchperf: WP6 (idle CPU rate) 60 s ...");
        let (ca, qa) = (cpu_now(&ed)?, proc::qpc());
        sleep(IDLE_LONG);
        let (cb, qb) = (cpu_now(&ed)?, proc::qpc());
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Ok(IdleRun {
            cpu_ms: cpu_ms(c1.saturating_sub(c0)),
            batches: w1.batches.saturating_sub(b0),
            cpu_pct: cpu_pct(cb.saturating_sub(ca), proc::qpc_ms(qa, qb), cpus),
        })
    })();
    ed.finish();
    r
}

// ---------------------------------------------------------------------------------------------
// WP7：メモリ

struct MemRun {
    off_mb: f64,
    on_delta_mb: f64,
    burst100_delta_mb: f64,
}

/// S2 の下の試験用フォルダ（`Drop` で消す）
struct DirGuard(PathBuf);

impl Drop for DirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// S2＋外の 10 フォルダのファイルを開いて 10 秒後の PWS。`rounds` があれば `dir` に 1,000 ファイルの作成と削除をその回数行い、
/// 10 秒後の PWS も返す
fn wp7_launch(
    exe: &Path,
    fx: &WatchFixture,
    off: bool,
    dir: &Path,
    rounds: usize,
) -> Result<(f64, Option<f64>), String> {
    // `s2_env` は S2 を作り直す（`ensure_s2`）ので、作業用のフォルダはその後に作る
    let mut env = s2_env()?;
    io_err("wp7 folder", fs::create_dir_all(dir))?;
    if off {
        env.push((WATCH_OFF_ENV, "1".into()));
    }
    let ed = launch(exe, &env)?;
    let r = (|| -> Result<(f64, Option<f64>), String> {
        for n in 1..=10 {
            open_outside(&ed, &outside_file(fx, n))?;
        }
        sleep(MEM_SETTLE);
        let first = pws_mb(&ed)?;
        if rounds == 0 {
            return Ok((first, None));
        }
        for round in 0..rounds {
            if round % 20 == 0 {
                eprintln!("watchperf: WP7 burst round {round}/{rounds} ...");
            }
            burst_files(dir, WP7_FILES)?;
        }
        sleep(MEM_SETTLE);
        Ok((first, Some(pws_mb(&ed)?)))
    })();
    ed.finish();
    r
}

/// 監視なし・ありを交互に `WP7_PAIRS` 回ずつ起動し、10 秒後の PWS の中央値どうしを比べる（起動ごとのばらつきが ±0.5 MB
/// あり、1 回ずつの比較では判定が揺れる）。100 回の作成・削除は最後の監視ありの起動で行い、同じ起動の最初の値と比べる
fn wp7(exe: &Path, fx: &WatchFixture) -> Result<MemRun, String> {
    let s2 = fixtures::ensure_s2()?;
    let dir = s2.join(WP7_DIR);
    let _guard = DirGuard(dir.clone());
    let (mut offs, mut ons) = (Vec::new(), Vec::new());
    let mut burst100_delta_mb = 0.0;
    for pair in 0..WP7_PAIRS {
        eprintln!(
            "watchperf: WP7 (memory) {}/{WP7_PAIRS} baseline with {WATCH_OFF_ENV}=1 ...",
            pair + 1
        );
        offs.push(wp7_launch(exe, fx, true, &dir, 0)?.0);
        let last = pair + 1 == WP7_PAIRS;
        let rounds = if last { WP7_ROUNDS } else { 0 };
        eprintln!(
            "watchperf: WP7 (memory) {}/{WP7_PAIRS} with the watcher{} ...",
            pair + 1,
            if last { ", then the bursts" } else { "" }
        );
        let (on, after) = wp7_launch(exe, fx, false, &dir, rounds)?;
        ons.push(on);
        if last {
            burst100_delta_mb = after.ok_or("WP7: no PWS after the bursts")? - on;
        }
    }
    eprintln!("watchperf: WP7 PWS off {offs:.2?} / on {ons:.2?} MiB");
    let (off, on) = (median_of(&offs), median_of(&ons));
    Ok(MemRun {
        off_mb: off,
        on_delta_mb: on - off,
        burst100_delta_mb,
    })
}

/// 中央値（空なら 0）
pub fn median_of(values: &[f64]) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    match v.len() {
        0 => 0.0,
        n if n % 2 == 1 => v[n / 2],
        n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
    }
}

// ---------------------------------------------------------------------------------------------
// WP8：スレッド

/// 契約の 4 つの状態のうち、ワークスペースを閉じる操作が UI に無いので、4 つ目（全部閉じた後）は「ワークスペースなしの起動で
/// 外のタブを閉じた後」（US8-3）で測り、3 つ目（外のタブ 10 フォルダ＋ワークスペース）は別の起動で測る。
fn wp8(exe: &Path, fx: &WatchFixture) -> Result<[u32; 4], String> {
    eprintln!("watchperf: WP8 (threads) ...");
    let ed = launch(exe, &[])?;
    let pid = ed.ide.pid;
    let a = (|| -> Result<[u32; 3], String> {
        let s1 = fswatch_threads(pid).ok_or("cannot count the IDE threads")?;
        open_outside(&ed, &outside_file(fx, 1))?;
        let s2 = wait_threads(pid, 1, THREAD_WAIT)?;
        if let Err(e) = ed.close_all() {
            eprintln!("watchperf: WP8: {e}");
        }
        let s4 = wait_threads(pid, 0, THREAD_CLOSE_WAIT)?;
        Ok([s1, s2, s4])
    })();
    ed.finish();
    let [s1, s2, s4] = a?;

    let ed = launch(exe, &[(WORKSPACE_ENV, path_s(&fx.workspace))])?;
    let pid = ed.ide.pid;
    let b = (|| -> Result<u32, String> {
        for n in 1..=10 {
            open_outside(&ed, &outside_file(fx, n))?;
        }
        wait_threads(pid, 1, THREAD_WAIT)
    })();
    ed.finish();
    Ok([s1, s2, b?, s4])
}

// ---------------------------------------------------------------------------------------------
// 全体

/// WP1〜WP9 を測る。測れなければ Err（終了コード 2）
pub fn run(exe: &Path) -> Result<Report, String> {
    // `fx` は最後に落とす（IDE を全部閉じてから消す）
    let fx = WatchFixture::create()?;

    let tree = wp1_wp9(exe, &fx)?;
    let reload = wp2(exe, &fx)?;
    let burst = wp3(exe, &fx)?;
    let echo = wp4(exe, &fx)?;
    let idle = wp5_wp6(exe, &fx)?;
    let mem = wp7(exe, &fx)?;
    let threads = wp8(exe, &fx)?;

    let all_reloads: Vec<f64> = [&reload.inside, &reload.outside, &reload.win2]
        .iter()
        .flat_map(|v| v.iter().copied())
        .collect();
    Ok(Report {
        tree_apply_p50_ms: med(&tree.apply),
        tree_apply_max_ms: pct(&tree.apply, 100),
        reload_in_p50_ms: med(&reload.inside),
        reload_out_p50_ms: med(&reload.outside),
        reload_win2_p50_ms: med(&reload.win2),
        reload_max_ms: pct(&all_reloads, 100),
        burst_input_p95_ms: burst.input_p95_ms,
        hangs: burst.hangs,
        burst_settle_ms: burst.settle_ms,
        overflows: burst.overflows,
        self_reloads: echo.self_reloads,
        temp_rows: echo.temp_rows,
        idle_cpu_ms: idle.cpu_ms,
        idle_batches: idle.batches,
        idle_cpu_pct: idle.cpu_pct,
        watch_off_mb: mem.off_mb,
        watch_on_delta_mb: mem.on_delta_mb,
        burst100_delta_mb: mem.burst100_delta_mb,
        watch_threads: threads,
        excluded_batches: tree.excluded_batches,
        excluded_cpu_ms: tree.excluded_cpu_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::TreeRow;

    fn good() -> Report {
        Report {
            tree_apply_p50_ms: 160.0,
            tree_apply_max_ms: 400.0,
            reload_in_p50_ms: 170.0,
            reload_out_p50_ms: 175.0,
            reload_win2_p50_ms: 180.0,
            reload_max_ms: 450.0,
            burst_input_p95_ms: 20.0,
            hangs: 0,
            burst_settle_ms: 900.0,
            overflows: 1,
            self_reloads: 0,
            temp_rows: 0,
            idle_cpu_ms: 0.0,
            idle_batches: 0,
            idle_cpu_pct: 0.01,
            watch_off_mb: 18.0,
            watch_on_delta_mb: 0.2,
            burst100_delta_mb: 0.1,
            watch_threads: [0, 1, 1, 0],
            excluded_batches: 0,
            excluded_cpu_ms: 3.0,
        }
    }

    fn rows(v: &[(&str, u64)]) -> TreeInfo {
        TreeInfo {
            rows: v
                .iter()
                .map(|(n, d)| TreeRow {
                    name: (*n).into(),
                    depth: *d,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn good_report_passes_every_item() {
        let r = good();
        assert!(r.checks().iter().all(|c| c.1), "{:?}", r.checks());
        assert!(r.pass());
        assert_eq!(r.checks().map(|c| c.0)[0], "WP1");
        assert_eq!(r.checks().map(|c| c.0)[8], "WP9");
    }

    #[test]
    fn boundaries_are_inclusive() {
        let mut r = good();
        r.tree_apply_p50_ms = 500.0;
        r.tree_apply_max_ms = 2000.0;
        r.reload_max_ms = 2000.0;
        r.burst_input_p95_ms = 100.0;
        r.burst_settle_ms = 5000.0;
        r.idle_cpu_ms = 5.0;
        r.idle_cpu_pct = 0.1;
        r.watch_on_delta_mb = 0.5;
        r.burst100_delta_mb = 0.5;
        r.watch_off_mb = 29.0;
        r.excluded_cpu_ms = 20.0;
        assert!(r.pass(), "{:?}", r.checks());
        r.tree_apply_p50_ms = 500.1;
        assert!(!r.checks()[0].1);
        r.tree_apply_p50_ms = 500.0;
        r.reload_win2_p50_ms = 500.5;
        assert!(!r.checks()[1].1);
        r.reload_win2_p50_ms = 500.0;
        r.excluded_cpu_ms = 20.1;
        assert!(!r.checks()[8].1);
    }

    #[test]
    fn each_failure_trips_its_own_item() {
        type Case = (&'static str, fn(&mut Report));
        let cases: [Case; 9] = [
            ("WP1", |r| r.tree_apply_max_ms = 2001.0),
            ("WP2", |r| r.reload_max_ms = 2001.0),
            ("WP3", |r| r.hangs = 1),
            ("WP4", |r| r.temp_rows = 1),
            ("WP5", |r| r.idle_batches = 1),
            ("WP6", |r| r.idle_cpu_pct = 0.11),
            ("WP7", |r| r.burst100_delta_mb = 0.51),
            ("WP8", |r| r.watch_threads = [0, 1, 1, 1]),
            ("WP9", |r| r.excluded_batches = 1),
        ];
        for (i, (id, f)) in cases.into_iter().enumerate() {
            let mut r = good();
            f(&mut r);
            let c = r.checks();
            assert_eq!(c[i].0, id);
            assert!(!r.pass(), "{id}");
            for (j, item) in c.iter().enumerate() {
                assert_eq!(item.1, j != i, "{id}: item {}", item.0);
            }
        }
    }

    #[test]
    fn nan_and_pws_limit_fail() {
        let mut r = good();
        r.reload_win2_p50_ms = f64::NAN;
        assert!(!r.checks()[1].1);
        let mut r = good();
        r.burst_settle_ms = f64::NAN;
        assert!(!r.checks()[2].1);
        let mut r = good();
        r.watch_off_mb = 29.8; // 29.8 + 0.2 + 0.1 > 30
        assert!(!r.checks()[6].1);
        assert!((r.last_mb() - 30.1).abs() < 1e-9);
    }

    #[test]
    fn json_has_the_contract_keys_in_order() {
        let j = good().json();
        let keys = [
            "kind",
            "tree_apply_p50_ms",
            "tree_apply_max_ms",
            "reload_in_p50_ms",
            "reload_out_p50_ms",
            "reload_win2_p50_ms",
            "reload_max_ms",
            "burst_input_p95_ms",
            "hangs",
            "burst_settle_ms",
            "overflows",
            "self_reloads",
            "temp_rows",
            "idle_cpu_ms",
            "idle_batches",
            "idle_cpu_pct",
            "watch_off_mb",
            "watch_on_delta_mb",
            "burst100_delta_mb",
            "watch_threads",
            "excluded_batches",
            "excluded_cpu_ms",
            "pass",
        ];
        let mut at = 0;
        for k in keys {
            let pos = j[at..]
                .find(&format!("\"{k}\":"))
                .unwrap_or_else(|| panic!("{k} missing or out of order in {j}"));
            at += pos + k.len();
        }
        assert!(j.starts_with("{\"kind\":\"watchperf\",\"tree_apply_p50_ms\":160.00,"));
        assert!(j.contains("\"watch_threads\":[0,1,1,0],"));
        assert!(j.contains("\"hangs\":0,"));
        assert!(j.ends_with("\"pass\":true}"));
        assert!(!j.contains('\n'));
    }

    #[test]
    fn json_writes_null_for_unmeasured_and_false_for_failure() {
        let mut r = good();
        r.burst_settle_ms = f64::NAN;
        let j = r.json();
        assert!(j.contains("\"burst_settle_ms\":null,"));
        assert!(j.ends_with("\"pass\":false}"));
    }

    #[test]
    fn summary_names_every_item() {
        let s = good().summary();
        for id in [
            "WP1", "WP2", "WP3", "WP4", "WP5", "WP6", "WP7", "WP8", "WP9",
        ] {
            assert!(s.contains(id), "{id}");
        }
        assert!(s.ends_with("-> PASS"));
        let mut r = good();
        r.hangs = 2;
        assert!(r.summary().ends_with("-> FAIL"));
    }

    #[test]
    fn cpu_percentage_matches_the_idle_command() {
        // 60 秒で 6 ms（60,000 × 100 ns）＝ 1 コアの 0.01%、8 論理 CPU なら 0.00125%
        let p = cpu_pct(60_000, 60_000.0, 8);
        assert!((p - 0.00125).abs() < 1e-9, "{p}");
        // 1 論理 CPU なら 1 コア基準と同じ
        assert!((cpu_pct(60_000, 60_000.0, 1) - 0.01).abs() < 1e-9);
        assert!(cpu_pct(1, 0.0, 4).is_nan());
        assert_eq!(cpu_ms(50_000), 5.0);
        // 2.5 GHz で 50,000,000 サイクル＝20 ms＝200,000（100 ns 単位）
        assert_eq!(cycles_to_100ns(50_000_000, 2.5e9), 200_000);
        assert_eq!(cpu_ms(cycles_to_100ns(12_500_000, 2.5e9)), 5.0);
    }

    #[test]
    fn temp_rows_are_ide_temp_files_only() {
        assert!(is_temp_row(".tmp-1a2b"));
        assert!(!is_temp_row("a.rs"));
        assert!(!is_temp_row("x.tmp-"));
        let t = rows(&[("src", 1), ("a.rs", 2), (".tmp-9", 2), (".tmp-8", 1)]);
        assert_eq!(temp_row_count(&t), 2);
    }

    #[test]
    fn child_rows_counts_the_deeper_rows_that_follow() {
        let t = rows(&[
            ("root", 0),
            ("burst", 1),
            ("b1", 2),
            ("b2", 2),
            ("docs", 1),
            ("d1", 2),
        ]);
        assert_eq!(child_rows(&t, "burst"), Some(2));
        assert_eq!(child_rows(&t, "docs"), Some(1));
        assert_eq!(child_rows(&t, "root"), Some(5));
        assert_eq!(child_rows(&t, "nope"), None);
        let empty = rows(&[("root", 0), ("burst", 1), ("docs", 1)]);
        assert_eq!(child_rows(&empty, "burst"), Some(0));
        assert_eq!(child_rows(&empty, "docs"), Some(0));
    }

    #[test]
    fn burst_match_needs_a_loaded_expanded_empty_folder() {
        let mk = |expanded: bool, state: &str, kids: usize| {
            let mut t = rows(&[("root", 0), ("burst", 1)]);
            t.rows[1].expanded = expanded;
            t.rows[1].state = state.into();
            for i in 0..kids {
                t.rows.push(TreeRow {
                    name: format!("b{i}"),
                    depth: 2,
                    ..Default::default()
                });
            }
            Full {
                tree: Some(t),
                ..Default::default()
            }
        };
        assert!(burst_matches(&mk(true, "loaded", 0)));
        assert!(!burst_matches(&mk(true, "loaded", 3)));
        assert!(!burst_matches(&mk(true, "loading", 0)));
        assert!(!burst_matches(&mk(false, "loaded", 0)));
        assert!(!burst_matches(&Full::default()));
    }

    #[test]
    fn bodies_differ_by_tag_and_index() {
        assert_eq!(body("i", 1).lines().count(), 20);
        assert_ne!(body("i", 1), body("i", 2));
        assert_ne!(body("i", 1), body("o", 1));
        assert!(body("w", 0).ends_with('\n'));
    }

    #[test]
    fn this_process_has_no_watcher_thread() {
        assert_eq!(fswatch_threads(std::process::id()), Some(0));
    }

    #[test]
    fn median_of_odd_even_and_empty() {
        assert_eq!(median_of(&[14.2, 13.9, 15.0]), 14.2);
        assert_eq!(median_of(&[1.0, 3.0]), 2.0);
        assert_eq!(median_of(&[]), 0.0);
    }

    #[test]
    fn percentile_helpers_handle_empty_input() {
        assert!(med(&[]).is_nan());
        assert!(pct(&[], 95).is_nan());
        assert_eq!(med(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(pct(&[1.0, 5.0, 3.0], 100), 5.0);
    }
}
