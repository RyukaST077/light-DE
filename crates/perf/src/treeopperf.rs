//! `ulide-perf treeopperf [--exe <path>]`（specs/009-tree-file-ops/contracts/perf-cli.md §3：SC-008〜SC-013、R-14）。
//!
//! 時間は「`SendInput` の直前の QPC」から、probe の `marks.tree`（読み込み直しの反映後の描画）または入力ログ
//! （`ULIDE_PERF_INPUT_LOG`：キーの受信 → そのキーの後の描画の転送完了。単位 #2 の `latency` と同じ）まで。QPC は同じ PC の
//! 全プロセスで共通。応答なしは `SendMessageTimeout(WM_NULL, 100 ms)` を 50 ms ごとに送って数える。
//!
//! - TO1 名前入力の表示：`ops` の `a.rs`（ルート＝読み込み済みのフォルダ）で F2 → Esc、Ctrl+Alt+N → Esc を各 20 回。
//!   キーの直前の QPC から、`tree.op == "editing"` を見るまでに受信したキーの描画の転送完了の最も遅いものまで（入力ログ）。
//! - TO2 名前入力への入力：`a.rs` を F2 → `n`／BackSpace を交互に 100 回（200 ms ＋ 0〜16 ms）→ Esc。区間は ASM-082（入力ログ）。
//! - TO3 小さなフォルダ：`many`（30 項目）で新しいフォルダの作成 → その名前の変更を 20 回（毎回名前を変える）。Enter → `marks.tree`。
//! - TO4 大きなフォルダ：`ops_big\big20k`（20,000 件）で作成を 5 回（毎回開き直す）。Enter の後 F6 でエディタへ移り、完了まで
//!   20 ms ごとに文字、50 ms ごとに `WM_NULL`。
//! - TO5 ごみ箱（1 ファイル）：`ops\rec\` の新しい 1 KB のファイルを 11 回削除（1 回目は別に記録）。Alt+D → `marks.tree`。
//! - TO6 `del10k` のごみ箱への移動（入力と `WM_NULL` は TO4 と同じ）。
//! - TO7 `norecycle`（`subst`）の `del1k` の完全削除。C-008 が出ない環境（`subst` が使えない・ごみ箱が使えてしまう）は記録なし（null）。
//! - TO8 メモリ：S2 の初回削除、追加 20 回・40 回・60 回・80 回、作成・名前変更 100 回の PWS。
//! - TO9 後始末：作成・名前変更・ごみ箱・完全削除の完了の 1 秒後の IDE ワーカー数（操作前との差）と、
//!   続く 5 秒間のプロセス全体の CPU 時間。最も悪い値で判定し、シェルを含むスレッド総数も記録する。
//!
//! 作成はすべて新しいフォルダ（Ctrl+Alt+Shift+N）で行う（ファイルの作成はタブを開いてフォーカスをエディタへ移すので、繰り返しの
//! 測定の条件がそろわず、TO8 ではタブのメモリが混ざる。作成と読み込み直しの経路は同じ）。ごみ箱に入れた試験用の項目は
//! `RecycleGuard` が完全に消す。パス・名前・文字は出力しない（原則 V）。測定中はマウス・キーボードに触らないこと。

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::e2e_ctx::Ed;
use crate::e2e_find::Polls;
use crate::e2e_ops::{
    CTRL_ALT, CTRL_ALT_SHIFT, OP_MS, OPEN_MS, ThreadCounts, approve_delete, cleanup_verdict,
    launch_ws, select_root, select_row, thread_counts, wait_done, wait_op,
};
use crate::findperf::plan_inputs;
use crate::fixtures::{self, NoRecycle, OpsWs};
use crate::input;
use crate::latency::{BUDGET_MS, DURING_BUDGET_MS, parse_input_log, select_samples};
use crate::paintprof::{Warm, Warmer};
use crate::probe::Full;
use crate::proc;
use crate::recyclebin::{self, RecycleGuard};
use crate::report::{json_bool, json_num, median, percentile};
use crate::treeperf::query_gap;

/// TO1・TO2：名前入力の表示・入力の p95 の上限（ms）
pub const NAME_EDIT_P95_MS: f64 = BUDGET_MS;
/// TO3：小さなフォルダの作成・名前変更の中央値・p95 の上限（ms）
pub const OP_SMALL_P50_MS: f64 = 100.0;
pub const OP_SMALL_P95_MS: f64 = 200.0;
/// TO4：大きなフォルダの作成の中央値の上限（ms）
pub const OP_BIG_MS: f64 = 500.0;
/// TO4・TO6：操作の間の入力の遅延の p95 の上限（ms）
pub const INPUT_P95_MS: f64 = DURING_BUDGET_MS;
/// TO5：2 回目以降のごみ箱への移動の中央値の上限（ms）
pub const RECYCLE_P50_MS: f64 = 1000.0;
/// TO8 の PWS 上限（MiB）。
pub const TO8_FIRST_MB: f64 = 3.0;
pub const TO8_20_MB: f64 = 2.0;
pub const TO8_80_MB: f64 = 3.0;
pub const TO8_LATE_MB: f64 = 0.75;
pub const TO8_100_MB: f64 = 0.5;
pub const TO8_LAST_MB: f64 = 30.0;
/// TO9：完了の後 5 秒の CPU 時間の増加の上限（ms）
pub const IDLE_CPU_MAX_MS: f64 = 5.0;
/// 回数
const TO1_EACH: usize = 20;
const TO2_SAMPLES: usize = 100;
const TO3_EACH: usize = 20;
const TO4_RUNS: usize = 5;
const TO5_RUNS: usize = 11;
const TO8_DELETES: usize = 20;
const TO8_OPS: usize = 100;
/// 待ちの上限（大きなフォルダ）
const BIG_MS: u64 = 60_000;
const DEL10K_MS: u64 = 180_000;
/// TO5・TO8 の削除するファイルの大きさ
const ONE_KB: usize = 1024;
/// TO8：開いた後・初めての削除の後の待ち、各段の後の待ち
const SETTLE_LONG: Duration = Duration::from_secs(10);
const SETTLE_STEP: Duration = Duration::from_secs(3);
/// TO9：完了からスレッドを数えるまで、CPU 時間を測る長さ
const SETTLE_THREADS: Duration = Duration::from_secs(1);
const SETTLE_CPU: Duration = Duration::from_secs(5);
const MB: f64 = 1024.0 * 1024.0;

// ---------------------------------------------------------------------------------------------
// 結果と判定（純粋関数）

/// `treeopperf` の結果。測れなかった・失敗した値は NaN（JSON では null）
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub name_edit_show_p95_ms: f64,
    pub name_edit_input_p95_ms: f64,
    pub op_small_p50_ms: f64,
    pub op_small_p95_ms: f64,
    pub op_big_create_ms: f64,
    pub op_big_input_p95_ms: f64,
    pub recycle_first_ms: f64,
    pub recycle_p50_ms: f64,
    pub recycle_10k_ms: f64,
    pub recycle_10k_input_p95_ms: f64,
    /// TO7（`subst` で C-008 が出る環境だけ。None は記録なし、NaN は失敗）
    pub permanent_1k_ms: Option<f64>,
    pub ops_base_mb: f64,
    pub recycle_first_delta_mb: f64,
    pub recycle_20_delta_mb: f64,
    pub recycle_80_delta_mb: f64,
    pub recycle_late_growth_mb: f64,
    pub ops_100_delta_mb: f64,
    pub threads_after_delta: i64,
    pub idle_cpu_ms: f64,
    pub hangs: usize,
}

impl Report {
    /// 最後の PWS（TO8）
    pub fn ops_last_mb(&self) -> f64 {
        self.ops_base_mb
            + self.recycle_first_delta_mb
            + self.recycle_80_delta_mb
            + self.ops_100_delta_mb
    }

    /// TO1〜TO9 の合否（NaN は不合格）
    pub fn checks(&self) -> [(&'static str, bool); 9] {
        let no_hang = self.hangs == 0;
        [
            ("TO1", self.name_edit_show_p95_ms <= NAME_EDIT_P95_MS),
            ("TO2", self.name_edit_input_p95_ms <= NAME_EDIT_P95_MS),
            (
                "TO3",
                self.op_small_p50_ms <= OP_SMALL_P50_MS && self.op_small_p95_ms <= OP_SMALL_P95_MS,
            ),
            (
                "TO4",
                self.op_big_create_ms <= OP_BIG_MS
                    && self.op_big_input_p95_ms <= INPUT_P95_MS
                    && no_hang,
            ),
            ("TO5", self.recycle_p50_ms <= RECYCLE_P50_MS),
            (
                "TO6",
                self.recycle_10k_ms.is_finite()
                    && self.recycle_10k_input_p95_ms <= INPUT_P95_MS
                    && no_hang,
            ),
            (
                "TO7",
                self.permanent_1k_ms.is_none_or(|v| v.is_finite()) && no_hang,
            ),
            (
                "TO8",
                self.recycle_first_delta_mb <= TO8_FIRST_MB
                    && self.recycle_20_delta_mb <= TO8_20_MB
                    && self.recycle_80_delta_mb <= TO8_80_MB
                    && self.recycle_late_growth_mb <= TO8_LATE_MB
                    && self.ops_100_delta_mb <= TO8_100_MB
                    && self.ops_last_mb() <= TO8_LAST_MB,
            ),
            (
                "TO9",
                self.threads_after_delta == 0 && self.idle_cpu_ms <= IDLE_CPU_MAX_MS,
            ),
        ]
    }

    pub fn pass(&self) -> bool {
        self.checks().iter().all(|c| c.1)
    }

    /// 1 行の JSON（契約 §3 の出力のキーの順。§3 の表の記録名 `ops_base_mb` を TO8 の増加の前に足す）
    pub fn json(&self) -> String {
        let perm = self.permanent_1k_ms.map_or("null".to_string(), json_num);
        format!(
            "{{\"kind\":\"treeopperf\",\"name_edit_show_p95_ms\":{},\"name_edit_input_p95_ms\":{},\"op_small_p50_ms\":{},\"op_small_p95_ms\":{},\"op_big_create_ms\":{},\"op_big_input_p95_ms\":{},\"recycle_first_ms\":{},\"recycle_p50_ms\":{},\"recycle_10k_ms\":{},\"recycle_10k_input_p95_ms\":{},\"permanent_1k_ms\":{perm},\"ops_base_mb\":{},\"recycle_first_delta_mb\":{},\"recycle_20_delta_mb\":{},\"recycle_80_delta_mb\":{},\"recycle_late_growth_mb\":{},\"ops_100_delta_mb\":{},\"threads_after_delta\":{},\"idle_cpu_ms\":{},\"hangs\":{},\"pass\":{}}}",
            json_num(self.name_edit_show_p95_ms),
            json_num(self.name_edit_input_p95_ms),
            json_num(self.op_small_p50_ms),
            json_num(self.op_small_p95_ms),
            json_num(self.op_big_create_ms),
            json_num(self.op_big_input_p95_ms),
            json_num(self.recycle_first_ms),
            json_num(self.recycle_p50_ms),
            json_num(self.recycle_10k_ms),
            json_num(self.recycle_10k_input_p95_ms),
            json_num(self.ops_base_mb),
            json_num(self.recycle_first_delta_mb),
            json_num(self.recycle_20_delta_mb),
            json_num(self.recycle_80_delta_mb),
            json_num(self.recycle_late_growth_mb),
            json_num(self.ops_100_delta_mb),
            self.threads_after_delta,
            json_num(self.idle_cpu_ms),
            self.hangs,
            json_bool(self.pass()),
        )
    }

    /// 人が読む要約（標準エラー）
    pub fn summary(&self) -> String {
        let v = |ok: bool| if ok { "PASS" } else { "FAIL" };
        let c = self.checks();
        format!(
            "treeopperf: TO1 name input show p95 {:.2} ms (<= {NAME_EDIT_P95_MS}) {}; TO2 typing p95 {:.2} ms (<= {NAME_EDIT_P95_MS}) {}; TO3 small op p50 {:.1} / p95 {:.1} ms (<= {OP_SMALL_P50_MS} / {OP_SMALL_P95_MS}) {}; TO4 big create {:.1} ms (<= {OP_BIG_MS}), input p95 {:.2} ms (<= {INPUT_P95_MS}) {}; TO5 recycle first {:.1} ms, p50 {:.1} ms (<= {RECYCLE_P50_MS}) {}; TO6 del10k {:.0} ms, input p95 {:.2} ms (<= {INPUT_P95_MS}) {}; TO7 permanent 1k {} {}; TO8 base {:.1} MiB, first {:+.2} (<= {TO8_FIRST_MB}), x20 {:+.2} (<= {TO8_20_MB}), x80 {:+.2} (<= {TO8_80_MB}), x40 to x60/x80 peak {:+.2} (<= {TO8_LATE_MB}), x100 {:+.2} (<= {TO8_100_MB}), last {:.1} MiB (<= {TO8_LAST_MB}) {}; TO9 threads delta {} (= 0), idle CPU {:.2} ms (<= {IDLE_CPU_MAX_MS}) {}; hangs {} -> {}",
            self.name_edit_show_p95_ms,
            v(c[0].1),
            self.name_edit_input_p95_ms,
            v(c[1].1),
            self.op_small_p50_ms,
            self.op_small_p95_ms,
            v(c[2].1),
            self.op_big_create_ms,
            self.op_big_input_p95_ms,
            v(c[3].1),
            self.recycle_first_ms,
            self.recycle_p50_ms,
            v(c[4].1),
            self.recycle_10k_ms,
            self.recycle_10k_input_p95_ms,
            v(c[5].1),
            self.permanent_1k_ms.map_or(
                "not recorded (no subst / recycle bin usable)".to_string(),
                |x| { format!("{x:.0} ms") }
            ),
            v(c[6].1),
            self.ops_base_mb,
            self.recycle_first_delta_mb,
            self.recycle_20_delta_mb,
            self.recycle_80_delta_mb,
            self.recycle_late_growth_mb,
            self.ops_100_delta_mb,
            self.ops_last_mb(),
            v(c[7].1),
            self.threads_after_delta,
            self.idle_cpu_ms,
            v(c[8].1),
            self.hangs,
            v(self.pass()),
        )
    }
}

fn med(v: &[f64]) -> f64 {
    median(v).unwrap_or(f64::NAN)
}

fn p(v: &[f64], n: usize) -> f64 {
    percentile(v, n).unwrap_or(f64::NAN)
}

/// TO1：キーを送る直前の QPC `t0` から、`t0..=t1`（`t1`＝名前入力を probe で見た時刻）に受信したキーの描画の転送完了の
/// 最も遅いものまでの ms（入力ログの (受信, 転送完了)。Ctrl・Alt の押下も同じ描画と組になる）。該当なしは None
pub fn show_latency_ms(freq: i64, log: &[(i64, i64)], t0: i64, t1: i64) -> Option<f64> {
    log.iter()
        .filter(|&&(recv, _)| recv >= t0 && recv <= t1)
        .map(|&(_, done)| done)
        .max()
        .map(|done| (done - t0) as f64 * 1000.0 / freq.max(1) as f64)
}

/// TO9：（スレッドの差、CPU ms）の組から、差の絶対値が最大のものと CPU ms の最大
pub fn worst_settle(v: &[(i64, f64)]) -> Option<(i64, f64)> {
    let d = v.iter().map(|s| s.0).max_by_key(|d| d.abs())?;
    let c = v.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
    Some((d, c))
}

/// 窓の変数：最初と最後の時刻（QPC）
fn widen(win: &mut Option<(i64, i64)>, t: i64) {
    *win = Some(win.map_or((t, t), |(a, _)| (a, t)));
}

/// 入力ログの `from..=to`（QPC）の標本の遅延（ms）
fn window_samples(log: &(i64, Vec<(i64, i64)>), window: Option<(i64, i64)>) -> Vec<f64> {
    window.map_or_else(Vec::new, |(a, b)| select_samples(log.0, &log.1, a, b))
}

/// TO5・TO8 の削除するファイルの名前
fn del_name(k: usize) -> String {
    format!("del{k:02}.txt")
}

// ---------------------------------------------------------------------------------------------
// 実行の道具

fn log_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ulide-treeopperf-{}-{tag}.json",
        std::process::id()
    ))
}

/// IDE を閉じて入力ログを読む（ログは終了時に書かれる）
fn finish_and_read_log(ed: Ed, log: &Path) -> Result<(i64, Vec<(i64, i64)>), String> {
    ed.finish();
    let text = fs::read_to_string(log).map_err(|e| format!("input log not written: {e}"))?;
    let _ = fs::remove_file(log);
    parse_input_log(&text).ok_or_else(|| "input log could not be parsed".to_string())
}

fn pws_mb(ed: &Ed) -> Result<f64, String> {
    memory_mb(ed).map(|(pws, _)| pws)
}

fn memory_mb(ed: &Ed) -> Result<(f64, f64), String> {
    ed.ide
        .memory()
        .map(|(pws, commit)| (pws as f64 / MB, commit as f64 / MB))
        .ok_or_else(|| "cannot read the IDE memory".to_string())
}

fn threads(ed: &Ed) -> Result<ThreadCounts, String> {
    let counts = thread_counts(ed.ide.pid).ok_or("cannot count the IDE threads")?;
    if counts.app == 0 {
        return Err("no named IDE workers were found".into());
    }
    Ok(counts)
}

/// TO9：完了の 1 秒後のスレッドの数と `before` の差、その後 5 秒の CPU 時間（ms）。内訳を 1 行出す（`what` は操作の種類だけ。名前は出さない）
fn settle(ed: &Ed, before: ThreadCounts, what: &str) -> Result<(i64, f64), String> {
    sleep(SETTLE_THREADS);
    let n = threads(ed)?;
    let c0 = ed.ide.cpu_100ns().ok_or("the IDE exited")?;
    sleep(SETTLE_CPU);
    let c1 = ed.ide.cpu_100ns().ok_or("the IDE exited")?;
    let delta = i64::from(n.app) - i64::from(before.app);
    let cpu = c1.saturating_sub(c0) as f64 / 10_000.0;
    eprintln!(
        "treeopperf: TO9 after {what}: app threads {} -> {} (delta {delta}), process threads {} -> {}, idle CPU {cpu:.2} ms",
        before.app, n.app, before.total, n.total
    );
    if !before.stable_workers() || (delta == 0 && !n.stable_workers()) {
        return Err(format!(
            "TO9 after {what}: expected one Io worker and one Scan worker at baseline and no other app workers"
        ));
    }
    Ok((delta, cpu))
}

fn has_row(f: &Full, name: &str) -> bool {
    f.tree.as_ref().is_some_and(|t| t.row(name).is_some())
}

/// 名前入力が `kind` で、文字数が `chars` になるまで待つ
fn wait_editing(ed: &Ed, kind: &str, chars: Option<usize>, ms: u64) -> Result<Full, String> {
    ed.wait(&format!("the {kind} name input"), ms, |f| {
        f.editing()
            .is_some_and(|e| e.kind == kind && chars.is_none_or(|n| e.chars == n as u64))
    })
}

/// 親（`parent` の行。None はルート）を選び、新しいフォルダ `name` を作る。Enter → `marks.tree` の ms。`settles` があれば TO9 も測る
fn create_folder(
    ed: &Ed,
    polls: &mut Polls,
    parent: Option<&str>,
    name: &str,
    settles: Option<&mut Vec<(i64, f64)>>,
) -> Result<f64, String> {
    match parent {
        Some(p) => select_row(ed, p)?,
        None => select_root(ed)?,
    };
    ed.fg()?;
    input::chord(CTRL_ALT_SHIFT, VK_N);
    wait_editing(ed, "new_folder", None, OPEN_MS)?;
    input::type_text(name);
    wait_editing(ed, "new_folder", Some(name.chars().count()), 3000)?;
    commit(ed, polls, settles, "create", |f| has_row(f, name))
}

/// 行 `old` を F2 で `new` に名前変更する（拡張子の無い名前は全体が選ばれている：A-002）。Enter → `marks.tree` の ms
fn rename(
    ed: &Ed,
    polls: &mut Polls,
    old: &str,
    new: &str,
    settles: Option<&mut Vec<(i64, f64)>>,
) -> Result<f64, String> {
    select_row(ed, old)?;
    ed.fg()?;
    input::tap(VK_F2);
    wait_editing(ed, "rename", None, 3000)?;
    input::type_text(new);
    wait_editing(ed, "rename", Some(new.chars().count()), 3000)?;
    commit(ed, polls, settles, "rename", |f| {
        has_row(f, new) && !has_row(f, old)
    })
}

/// 名前入力を Enter で確定し、完了（`marks.tree`）までの ms
fn commit(
    ed: &Ed,
    polls: &mut Polls,
    settles: Option<&mut Vec<(i64, f64)>>,
    what: &str,
    pred: impl Fn(&Full) -> bool,
) -> Result<f64, String> {
    let before = threads(ed)?;
    ed.fg()?;
    let t0 = proc::qpc();
    input::tap_now(VK_RETURN);
    let (_, mark) = wait_done(ed, polls, t0, OP_MS, what, &[], None, pred)?;
    if let Some(s) = settles {
        s.push(settle(ed, before, what)?);
    }
    Ok(proc::qpc_ms(t0, mark))
}

/// 行 `name` を Delete → C-007 → Alt+D（ごみ箱へ）。Alt+D → `marks.tree` の ms
fn recycle(
    ed: &Ed,
    polls: &mut Polls,
    name: &str,
    settles: Option<&mut Vec<(i64, f64)>>,
) -> Result<f64, String> {
    select_row(ed, name)?;
    ed.fg()?;
    input::tap(VK_DELETE);
    ed.wait("C-007 appears", 3000, |f| f.dialog_is("C-007"))?;
    let before = threads(ed)?;
    let t0 = approve_delete(ed, "C-007")?;
    let (_, mark) = wait_done(ed, polls, t0, OP_MS, "recycle", &["C-007"], None, |f| {
        !has_row(f, name)
    })?;
    if let Some(s) = settles {
        s.push(settle(ed, before, "recycle")?);
    }
    Ok(proc::qpc_ms(t0, mark))
}

// ---------------------------------------------------------------------------------------------
// TO1・TO2・TO3・TO5（`ops` の 1 回の起動）

struct OpsRun {
    show: Vec<f64>,
    input: Vec<f64>,
    small: Vec<f64>,
    recycle_first: f64,
    recycle_rest: Vec<f64>,
    hangs: usize,
}

/// TO1：各回の（キーの直前の QPC、名前入力を見た QPC）
fn to1(ed: &Ed) -> Result<Vec<(i64, i64)>, String> {
    let mut wins = Vec::new();
    for _ in 0..TO1_EACH {
        for new_file in [false, true] {
            select_row(ed, "a.rs")?;
            ed.fg()?;
            let t0 = proc::qpc();
            if new_file {
                input::chord_now(CTRL_ALT, VK_N);
            } else {
                input::tap_now(VK_F2);
            }
            ed.wait("the name input appears", 3000, |f| {
                f.tree_op() == "editing" && f.editing().is_some()
            })?;
            wins.push((t0, proc::qpc()));
            input::tap(VK_ESCAPE);
            wait_op(ed, "none", 3000)?;
            sleep(Duration::from_millis(100));
        }
    }
    Ok(wins)
}

/// TO2：入力の窓（QPC）
fn to2(ed: &Ed) -> Result<Option<(i64, i64)>, String> {
    select_row(ed, "a.rs")?;
    ed.fg()?;
    input::tap(VK_F2);
    wait_editing(ed, "rename", None, 3000)?;
    sleep(Duration::from_millis(300));
    let mut seed = 0x5EED_0009u32;
    let mut win = None;
    for send_n in plan_inputs(TO2_SAMPLES) {
        sleep(query_gap(&mut seed));
        ed.fg()?;
        let t = proc::qpc();
        if send_n {
            input::type_text("n");
        } else {
            input::tap_now(VK_BACK);
        }
        widen(&mut win, t);
        if let Some(w) = win.as_mut() {
            w.1 = proc::qpc();
        }
    }
    sleep(Duration::from_millis(300));
    if let Some((_, end)) = win.as_mut() {
        *end = proc::qpc();
    }
    input::tap(VK_ESCAPE);
    wait_op(ed, "none", 3000)?;
    Ok(win)
}

/// TO3：`many` で作成・名前変更を測る。初回の作成で既存の Io レーンが起動する。
fn to3(ed: &Ed, polls: &mut Polls, settles: &mut Vec<(i64, f64)>) -> Result<Vec<f64>, String> {
    let mut v = Vec::new();
    for k in 0..TO3_EACH {
        let (c, r) = (format!("c{k:02}"), format!("r{k:02}"));
        let ready = (k == 1).then_some(&mut *settles);
        v.push(create_folder(ed, polls, Some("many"), &c, ready)?);
        let first = (k == 0).then_some(&mut *settles);
        v.push(rename(ed, polls, &c, &r, first)?);
    }
    Ok(v)
}

/// TO5：`rec` を展開し、`del00.txt`〜 を 11 回ごみ箱へ（最初の 2 回は TO9 も）。
fn to5(ed: &Ed, polls: &mut Polls, settles: &mut Vec<(i64, f64)>) -> Result<Vec<f64>, String> {
    select_row(ed, "rec")?;
    ed.fg()?;
    input::tap(VK_RIGHT);
    ed.wait("rec expands", OPEN_MS, |f| {
        f.tree
            .as_ref()
            .and_then(|t| t.row("rec"))
            .is_some_and(|r| r.expanded && r.state == "loaded")
    })?;
    let mut v = Vec::new();
    for k in 0..TO5_RUNS {
        let first = (k <= 1).then_some(&mut *settles);
        v.push(recycle(ed, polls, &del_name(k), first)?);
    }
    Ok(v)
}

///
/// `--warm`（PO 判断 2026-12-01）は、TO1・TO2（名前入力の表示・入力）の区間だけ CPU の固定・空回しをする（TO3 以降は今までどおり）
fn ops_run(exe: &Path, settles: &mut Vec<(i64, f64)>, warm: Warm) -> Result<OpsRun, String> {
    let mut warmer = Warmer::new(warm)?;
    let ws = OpsWs::create()?;
    let rec = ws.path("rec");
    fs::create_dir_all(&rec).map_err(|e| format!("rec: {e}"))?;
    for k in 0..TO5_RUNS {
        fs::write(rec.join(del_name(k)), vec![b'x'; ONE_KB]).map_err(|e| format!("rec: {e}"))?;
    }
    // `ws` より後に宣言する（先に落ちてごみ箱を空にする）
    let bin = RecycleGuard::new(&ws.root)?;
    let log = log_path("ops");
    let _ = fs::remove_file(&log);
    let ed = launch_ws(exe, None, &ws.root, Some(&log))?;
    let mut polls = Polls::default();
    let r = (|| -> Result<_, String> {
        let h = ed.ide.process_handle();
        warmer.before(h);
        let warmed = (|| -> Result<_, String> {
            eprintln!("treeopperf: TO1 (name input show) x{} ...", 2 * TO1_EACH);
            let show = to1(&ed)?;
            eprintln!("treeopperf: TO2 (typing in the name input) x{TO2_SAMPLES} ...");
            let input = to2(&ed)?;
            Ok((show, input))
        })();
        warmer.after(h);
        if let Some(e) = warmer.error.take() {
            return Err(e);
        }
        let (show, input) = warmed?;
        eprintln!(
            "treeopperf: TO3 (create/rename in a 30-item folder) x{} ...",
            2 * TO3_EACH
        );
        let small = to3(&ed, &mut polls, settles)?;
        eprintln!("treeopperf: TO5 (recycle one 1 KB file) x{TO5_RUNS} ...");
        let rec = to5(&ed, &mut polls, settles)?;
        Ok((show, input, small, rec))
    })();
    let log_data = finish_and_read_log(ed, &log);
    let (show_w, input_w, small, rec) = r?;
    let log_data = log_data?;
    let show: Vec<f64> = show_w
        .iter()
        .filter_map(|&(a, b)| show_latency_ms(log_data.0, &log_data.1, a, b))
        .collect();
    let input = window_samples(&log_data, input_w);
    drop(bin);
    drop(ws);
    if show.len() != 2 * TO1_EACH || input.len() < TO2_SAMPLES {
        return Err(format!(
            "the input log has incomplete samples (TO1 {} of {}, TO2 {} of at least {TO2_SAMPLES})",
            show.len(),
            2 * TO1_EACH,
            input.len()
        ));
    }
    Ok(OpsRun {
        show,
        input,
        small,
        recycle_first: rec[0],
        recycle_rest: rec[1..].to_vec(),
        hangs: polls.hangs,
    })
}

// ---------------------------------------------------------------------------------------------
// TO4・TO6：大きなフォルダ（入力と WM_NULL を送りながら）

struct BigRun {
    ms: f64,
    input: Vec<f64>,
    hangs: usize,
}

/// 操作のキーを送った後：F6 でエディタへ移り、完了まで 20 ms ごとに文字・50 ms ごとに `WM_NULL`。（印、窓）
fn busy_wait(
    ed: &Ed,
    polls: &mut Polls,
    t0: i64,
    ms: u64,
    what: &str,
    allow: &[&str],
    pred: impl Fn(&Full) -> bool,
) -> Result<(i64, Option<(i64, i64)>), String> {
    sleep(Duration::from_millis(5));
    input::tap_now(VK_F6);
    let mut win: Option<(i64, i64)> = None;
    let (_, mark) = wait_done(ed, polls, t0, ms, what, allow, Some(&mut win), pred)?;
    Ok((mark, win))
}

/// TO4 の 1 回：開き直して `big20k` に新しいフォルダを作る
fn to4_run(exe: &Path, root: &Path, k: usize) -> Result<BigRun, String> {
    let log = log_path(&format!("to4-{k}"));
    let _ = fs::remove_file(&log);
    let name = format!("n{k:02}");
    let ed = launch_ws(exe, None, root, Some(&log))?;
    let mut polls = Polls::default();
    let r = (|| -> Result<_, String> {
        select_row(&ed, "big20k")?;
        ed.fg()?;
        input::chord(CTRL_ALT_SHIFT, VK_N);
        // 未展開なら展開（20,000 件）してから名前入力が出る
        wait_editing(&ed, "new_folder", None, BIG_MS)?;
        input::type_text(&name);
        wait_editing(&ed, "new_folder", Some(name.len()), 3000)?;
        sleep(Duration::from_millis(300));
        ed.fg()?;
        let t0 = proc::qpc();
        input::tap_now(VK_RETURN);
        let (mark, win) = busy_wait(&ed, &mut polls, t0, BIG_MS, "create in big20k", &[], |f| {
            has_row(f, &name)
        })?;
        Ok((proc::qpc_ms(t0, mark), win))
    })();
    let log_data = finish_and_read_log(ed, &log);
    let _ = fs::remove_dir(root.join("big20k").join(&name));
    let (ms, win) = r?;
    let log_data = log_data?;
    Ok(BigRun {
        ms,
        input: window_samples(&log_data, win),
        hangs: polls.hangs,
    })
}

/// TO6：`del10k` をごみ箱へ移し、完了後に TO9 も測る。
fn to6(exe: &Path, root: &Path, settles: &mut Vec<(i64, f64)>) -> Result<BigRun, String> {
    let bin = RecycleGuard::new(root)?;
    let log = log_path("to6");
    let _ = fs::remove_file(&log);
    let ed = launch_ws(exe, None, root, Some(&log))?;
    let mut polls = Polls::default();
    let warm_dir = "to9-warm";
    let r = (|| -> Result<_, String> {
        // 起動時の列挙は Scan レーンだけを起動する。既存の Io レーンも測定前に起動する。
        create_folder(&ed, &mut polls, None, warm_dir, None)?;
        select_row(&ed, "del10k")?;
        ed.fg()?;
        input::tap(VK_DELETE);
        ed.wait("C-007 appears", 3000, |f| f.dialog_is("C-007"))?;
        let before = threads(&ed)?;
        let t0 = approve_delete(&ed, "C-007")?;
        let (mark, win) = busy_wait(
            &ed,
            &mut polls,
            t0,
            DEL10K_MS,
            "recycle del10k",
            &["C-007"],
            |f| !has_row(f, "del10k"),
        )?;
        let s = settle(&ed, before, "recycle 10k")?;
        Ok((proc::qpc_ms(t0, mark), win, s))
    })();
    let log_data = finish_and_read_log(ed, &log);
    if root.join(warm_dir).exists() {
        fs::remove_dir(root.join(warm_dir)).map_err(|e| format!("TO6 warm-up cleanup: {e}"))?;
    }
    eprintln!("treeopperf: TO6: emptying the test items from the recycle bin ...");
    drop(bin);
    let (ms, win, s) = r?;
    settles.push(s);
    let log_data = log_data?;
    Ok(BigRun {
        ms,
        input: window_samples(&log_data, win),
        hangs: polls.hangs,
    })
}

// ---------------------------------------------------------------------------------------------
// TO7：完全削除（subst）

/// （ms：None は記録なし、NaN は失敗、hangs）
fn to7(exe: &Path, settles: &mut Vec<(i64, f64)>) -> Result<(Option<f64>, usize), String> {
    let nr = match NoRecycle::prepare() {
        Ok(n) => n,
        Err(e) => {
            eprintln!("treeopperf: TO7 not recorded: {e}");
            return Ok((None, 0));
        }
    };
    // `nr` より後に宣言する（ドライブを外す前にごみ箱を空にする）
    let bin = RecycleGuard::for_subst(nr.subst());
    let ed = launch_ws(exe, None, &nr.root(), None)?;
    let mut polls = Polls::default();
    let r = (|| -> Result<Option<f64>, String> {
        select_row(&ed, "del1k")?;
        ed.fg()?;
        input::tap(VK_DELETE);
        approve_delete(&ed, "C-007")?;
        let f = ed.wait("C-008 appears (or the recycle completes)", BIG_MS, |f| {
            f.dialog_is("C-008") || (f.tree_op() == "none" && !has_row(f, "del1k"))
        })?;
        if !f.dialog_is("C-008") {
            eprintln!("treeopperf: TO7 not recorded: the subst drive accepted the recycle bin");
            return Ok(None);
        }
        let before = threads(&ed)?;
        let t0 = approve_delete(&ed, "C-008")?;
        match wait_done(
            &ed,
            &mut polls,
            t0,
            BIG_MS,
            "permanent delete",
            &["C-007", "C-008"],
            None,
            |f| !has_row(f, "del1k"),
        ) {
            Ok((_, mark)) => {
                settles.push(settle(&ed, before, "permanent delete")?);
                Ok(Some(proc::qpc_ms(t0, mark)))
            }
            Err(e) => {
                eprintln!("treeopperf: TO7 failed: {e}");
                Ok(Some(f64::NAN))
            }
        }
    })();
    ed.finish();
    drop(bin);
    drop(nr);
    Ok((r?, polls.hangs))
}

// ---------------------------------------------------------------------------------------------
// TO8：メモリ（S2）

fn to8_fixture() -> Result<PathBuf, String> {
    let s2 = fixtures::ensure_s2()?;
    for k in 0..=4 * TO8_DELETES {
        fs::write(s2.join(del_name(k)), vec![b'x'; ONE_KB]).map_err(|e| format!("s2: {e}"))?;
    }
    Ok(s2)
}

fn sample_recycle_memory(ed: &Ed, polls: &mut Polls) -> Result<[(f64, f64); 3], String> {
    sleep(SETTLE_LONG);
    let base = memory_mb(ed)?;
    recycle(ed, polls, &del_name(0), None)?;
    sleep(SETTLE_LONG);
    let first = memory_mb(ed)?;
    Ok([base, first, sample_recycle_batch(ed, polls, 1)?])
}

fn sample_recycle_batch(ed: &Ed, polls: &mut Polls, batch: usize) -> Result<(f64, f64), String> {
    for k in (batch - 1) * TO8_DELETES + 1..=batch * TO8_DELETES {
        recycle(ed, polls, &del_name(k), None)?;
    }
    sleep(SETTLE_STEP);
    memory_mb(ed)
}

struct To8Memory {
    base: f64,
    first: f64,
    after_20: f64,
    after_40: f64,
    after_60: f64,
    after_80: f64,
    last: f64,
}

impl To8Memory {
    fn late_growth(&self) -> f64 {
        (self.after_60.max(self.after_80) - self.after_40).max(0.0)
    }
}

fn to8(exe: &Path) -> Result<(To8Memory, usize), String> {
    let s2 = to8_fixture()?;
    let bin = RecycleGuard::new(&s2)?;
    let ed = launch_ws(exe, None, &s2, None)?;
    let mut polls = Polls::default();
    let r = (|| -> Result<_, String> {
        let [base, first, after_20] = sample_recycle_memory(&ed, &mut polls)?.map(|(pws, _)| pws);
        let (after_40, _) = sample_recycle_batch(&ed, &mut polls, 2)?;
        let (after_60, _) = sample_recycle_batch(&ed, &mut polls, 3)?;
        let (after_80, _) = sample_recycle_batch(&ed, &mut polls, 4)?;
        eprintln!(
            "treeopperf: TO8 PWS MiB after 20/40/60/80 recycles: {after_20:.3}/{after_40:.3}/{after_60:.3}/{after_80:.3}"
        );
        for k in 0..TO8_OPS / 2 {
            let (a, b) = (format!("zf{k:02}"), format!("zg{k:02}"));
            create_folder(&ed, &mut polls, None, &a, None)?;
            rename(&ed, &mut polls, &a, &b, None)?;
        }
        sleep(SETTLE_STEP);
        Ok(To8Memory {
            base,
            first,
            after_20,
            after_40,
            after_60,
            after_80,
            last: pws_mb(&ed)?,
        })
    })();
    ed.finish();
    drop(bin);
    Ok((r?, polls.hangs))
}

// ---------------------------------------------------------------------------------------------
// 全体

/// TO1〜TO9 を測る。測れなければ Err（終了コード 2）
pub fn run(exe: &Path, warm: Warm) -> Result<Report, String> {
    // 前回の異常終了でごみ箱に残った試験用の項目を消す
    drop(recyclebin::data_guard()?);
    let mut settles: Vec<(i64, f64)> = Vec::new();

    let ops = ops_run(exe, &mut settles, warm)?;

    eprintln!("treeopperf: preparing ops_big (20,000 + 10,000 + 1,000 files) ...");
    let big = fixtures::ensure_ops_big(false)?;
    eprintln!("treeopperf: TO4 (create in a 20,000-entry folder) x{TO4_RUNS} ...");
    let mut to4 = Vec::new();
    for k in 0..TO4_RUNS {
        let r = to4_run(exe, &big, k)?;
        eprintln!(
            "  run {}: {:.1} ms, {} input samples",
            k + 1,
            r.ms,
            r.input.len()
        );
        to4.push(r);
    }
    eprintln!("treeopperf: TO6 (recycle del10k) ...");
    let to6 = to6(exe, &big, &mut settles)?;
    eprintln!("treeopperf: TO7 (permanent delete of del1k on a subst drive) ...");
    let (perm, to7_hangs) = to7(exe, &mut settles)?;
    eprintln!("treeopperf: TO8 (memory, S2) ...");
    let (m, to8_hangs) = to8(exe)?;

    let (clean, cleanup) = cleanup_verdict(
        recyclebin::leftovers(),
        fixtures::test_subst_drives().len(),
        fixtures::leftover_ops_workspaces()?,
    );
    eprintln!("treeopperf: {cleanup}");
    if !clean {
        return Err(cleanup);
    }

    let big_input: Vec<f64> = to4.iter().flat_map(|r| r.input.iter().copied()).collect();
    if big_input.is_empty() || to6.input.is_empty() {
        return Err(format!(
            "the input log has no samples (TO4 {}, TO6 {}): the typed characters did not reach the app",
            big_input.len(),
            to6.input.len()
        ));
    }
    let (threads_after_delta, idle_cpu_ms) =
        worst_settle(&settles).ok_or("TO9: no operation was measured")?;
    Ok(Report {
        name_edit_show_p95_ms: p(&ops.show, 95),
        name_edit_input_p95_ms: p(&ops.input, 95),
        op_small_p50_ms: p(&ops.small, 50),
        op_small_p95_ms: p(&ops.small, 95),
        op_big_create_ms: med(&to4.iter().map(|r| r.ms).collect::<Vec<_>>()),
        op_big_input_p95_ms: p(&big_input, 95),
        recycle_first_ms: ops.recycle_first,
        recycle_p50_ms: p(&ops.recycle_rest, 50),
        recycle_10k_ms: to6.ms,
        recycle_10k_input_p95_ms: p(&to6.input, 95),
        permanent_1k_ms: perm,
        ops_base_mb: m.base,
        recycle_first_delta_mb: m.first - m.base,
        recycle_20_delta_mb: m.after_20 - m.first,
        recycle_80_delta_mb: m.after_80 - m.first,
        recycle_late_growth_mb: m.late_growth(),
        ops_100_delta_mb: m.last - m.after_80,
        threads_after_delta,
        idle_cpu_ms,
        hangs: ops.hangs
            + to4.iter().map(|r| r.hangs).sum::<usize>()
            + to6.hangs
            + to7_hangs
            + to8_hangs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::{self, Answer};

    #[test]
    fn late_recycle_growth_counts_a_rise_even_if_the_final_sample_drops() {
        let mut memory = To8Memory {
            base: 2.0,
            first: 4.0,
            after_20: 5.0,
            after_40: 5.0,
            after_60: 6.0,
            after_80: 5.25,
            last: 5.5,
        };
        assert_eq!(memory.late_growth(), 1.0);
        memory.after_60 = 4.75;
        assert_eq!(memory.late_growth(), 0.25);
        memory.after_80 = 4.5;
        assert_eq!(memory.late_growth(), 0.0);
    }

    #[test]
    #[ignore = "実アプリの前面操作による TO8 の対照測定"]
    fn to8_cancel_pws() {
        let s2 = to8_fixture().unwrap();
        let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/ulide.exe");
        let ed = launch_ws(&exe, None, &s2, None).unwrap();
        let cancel = |k| {
            select_row(&ed, &del_name(k)).unwrap();
            ed.fg().unwrap();
            input::tap(VK_DELETE);
            dialog::answer(&ed.win, &ed.ide, "C-007", Answer::Esc).unwrap();
            ed.wait("C-007 closed", 3000, |f| f.dialog.is_none())
                .unwrap();
        };
        sleep(SETTLE_LONG);
        let (base, base_commit) = memory_mb(&ed).unwrap();
        cancel(0);
        sleep(SETTLE_LONG);
        let (first, first_commit) = memory_mb(&ed).unwrap();
        for k in 1..=TO8_DELETES {
            cancel(k);
        }
        sleep(SETTLE_STEP);
        let (last, last_commit) = memory_mb(&ed).unwrap();
        ed.finish();
        assert!((0..=TO8_DELETES).all(|k| s2.join(del_name(k)).is_file()));
        eprintln!(
            "TO8 control MB: PWS {base:.3} -> {first:.3} -> {last:.3}; private commit {base_commit:.3} -> {first_commit:.3} -> {last_commit:.3}",
        );
    }

    #[test]
    #[ignore = "実アプリの前面操作による TO8 の連続測定"]
    fn to8_recycle_growth() {
        let s2 = to8_fixture().unwrap();
        let bin = RecycleGuard::new(&s2).unwrap();
        let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/ulide.exe");
        let ed = launch_ws(&exe, None, &s2, None).unwrap();
        let mut polls = Polls::default();
        let run = (|| -> Result<(), String> {
            let [base, first, twenty] = sample_recycle_memory(&ed, &mut polls)?;
            eprintln!("TO8 PWS / commit MB: base {base:?}, first {first:?}, 20 {twenty:?}");
            for batch in 2..=4 {
                let memory = sample_recycle_batch(&ed, &mut polls, batch)?;
                eprintln!("TO8 {}: {memory:?}", batch * TO8_DELETES);
            }
            sleep(Duration::from_secs(62));
            eprintln!("TO8 80 (65 s): {:?}", memory_mb(&ed)?);
            Ok(())
        })();
        ed.finish();
        drop(bin);
        run.unwrap();
        assert_eq!(polls.hangs, 0);
        assert_eq!(recyclebin::leftovers(), 0);
    }

    #[test]
    #[ignore = "実アプリの前面操作による TO8 の短時間測定"]
    fn to8_recycle_pws() {
        let s2 = to8_fixture().unwrap();
        let bin = RecycleGuard::new(&s2).unwrap();
        let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/ulide.exe");
        let ed = launch_ws(&exe, None, &s2, None).unwrap();
        let mut polls = Polls::default();
        let sample = sample_recycle_memory(&ed, &mut polls);
        let settled = sample.as_ref().ok().map(|_| {
            sleep(Duration::from_secs(62));
            memory_mb(&ed)
        });
        ed.finish();
        drop(bin);
        assert_eq!(recyclebin::leftovers(), 0);
        let [
            (base, base_commit),
            (first, first_commit),
            (last, last_commit),
        ] = sample.unwrap();
        let first_delta = first - base;
        let batch_delta = last - first;
        eprintln!(
            "TO8 PWS MB: base {base:.3}, first {first:.3} (+{first_delta:.3}), x20 {last:.3} (+{batch_delta:.3}), hangs {}",
            polls.hangs,
        );
        let (settled_pws, settled_commit) = settled.unwrap().unwrap();
        eprintln!(
            "TO8 PWS after 65 s {settled_pws:.3} MB; private commit MB: {base_commit:.3} -> {first_commit:.3} -> {last_commit:.3} -> {settled_commit:.3}",
        );
        assert!(first_delta <= TO8_FIRST_MB && batch_delta <= TO8_20_MB);
        assert_eq!(polls.hangs, 0);
    }
    fn good() -> Report {
        Report {
            name_edit_show_p95_ms: 9.0,
            name_edit_input_p95_ms: 8.0,
            op_small_p50_ms: 30.0,
            op_small_p95_ms: 80.0,
            op_big_create_ms: 300.0,
            op_big_input_p95_ms: 20.0,
            recycle_first_ms: 400.0,
            recycle_p50_ms: 150.0,
            recycle_10k_ms: 2500.0,
            recycle_10k_input_p95_ms: 25.0,
            permanent_1k_ms: Some(900.0),
            ops_base_mb: 20.0,
            recycle_first_delta_mb: 1.5,
            recycle_20_delta_mb: 0.2,
            recycle_80_delta_mb: 0.2,
            recycle_late_growth_mb: 0.1,
            ops_100_delta_mb: 0.3,
            threads_after_delta: 0,
            idle_cpu_ms: 1.0,
            hangs: 0,
        }
    }

    fn failed(r: &Report) -> Vec<&'static str> {
        r.checks().iter().filter(|c| !c.1).map(|c| c.0).collect()
    }

    #[test]
    fn to_passes_when_every_number_is_within_its_budget() {
        let r = good();
        assert!(r.pass(), "{:?}", r.checks());
        assert_eq!(
            r.checks().map(|c| c.0),
            [
                "TO1", "TO2", "TO3", "TO4", "TO5", "TO6", "TO7", "TO8", "TO9"
            ]
        );
        assert!((r.ops_last_mb() - 22.0).abs() < 1e-9);
    }

    #[test]
    fn to_budgets_are_inclusive_and_fail_just_above() {
        let edge = Report {
            name_edit_show_p95_ms: 16.7,
            name_edit_input_p95_ms: 16.7,
            op_small_p50_ms: 100.0,
            op_small_p95_ms: 200.0,
            op_big_create_ms: 500.0,
            op_big_input_p95_ms: 100.0,
            recycle_p50_ms: 1000.0,
            recycle_10k_input_p95_ms: 100.0,
            ops_base_mb: 23.5,
            recycle_first_delta_mb: 3.0,
            recycle_20_delta_mb: 2.0,
            recycle_80_delta_mb: 3.0,
            recycle_late_growth_mb: 0.75,
            ops_100_delta_mb: 0.5,
            idle_cpu_ms: 5.0,
            ..good()
        };
        assert!(edge.pass(), "{:?}", edge.checks());
        let cases: Vec<(&str, Report)> = vec![
            (
                "TO1",
                Report {
                    name_edit_show_p95_ms: 16.71,
                    ..good()
                },
            ),
            (
                "TO2",
                Report {
                    name_edit_input_p95_ms: 16.71,
                    ..good()
                },
            ),
            (
                "TO3",
                Report {
                    op_small_p50_ms: 100.1,
                    ..good()
                },
            ),
            (
                "TO3",
                Report {
                    op_small_p95_ms: 200.1,
                    ..good()
                },
            ),
            (
                "TO4",
                Report {
                    op_big_create_ms: 500.1,
                    ..good()
                },
            ),
            (
                "TO4",
                Report {
                    op_big_input_p95_ms: 100.1,
                    ..good()
                },
            ),
            (
                "TO5",
                Report {
                    recycle_p50_ms: 1000.1,
                    ..good()
                },
            ),
            (
                "TO6",
                Report {
                    recycle_10k_input_p95_ms: 100.1,
                    ..good()
                },
            ),
            (
                "TO6",
                Report {
                    recycle_10k_ms: f64::NAN,
                    ..good()
                },
            ),
            (
                "TO7",
                Report {
                    permanent_1k_ms: Some(f64::NAN),
                    ..good()
                },
            ),
            (
                "TO8",
                Report {
                    recycle_first_delta_mb: 3.01,
                    ..good()
                },
            ),
            (
                "TO8",
                Report {
                    recycle_20_delta_mb: 2.01,
                    ..good()
                },
            ),
            (
                "TO8",
                Report {
                    recycle_80_delta_mb: 3.01,
                    ..good()
                },
            ),
            (
                "TO8",
                Report {
                    recycle_late_growth_mb: 0.76,
                    ..good()
                },
            ),
            (
                "TO8",
                Report {
                    ops_100_delta_mb: 0.51,
                    ..good()
                },
            ),
            (
                "TO8",
                Report {
                    ops_base_mb: 28.1,
                    ..good()
                },
            ),
            (
                "TO9",
                Report {
                    threads_after_delta: 1,
                    ..good()
                },
            ),
            (
                "TO9",
                Report {
                    threads_after_delta: -1,
                    ..good()
                },
            ),
            (
                "TO9",
                Report {
                    idle_cpu_ms: 5.01,
                    ..good()
                },
            ),
        ];
        for (to, r) in cases {
            assert!(!r.pass(), "{to}: {r:?}");
            assert_eq!(failed(&r), [to], "{r:?}");
        }
        // 応答なしは TO4・TO6・TO7 を不合格にする
        assert_eq!(
            failed(&Report { hangs: 1, ..good() }),
            ["TO4", "TO6", "TO7"]
        );
        // TO7 の記録なし（subst が使えない）は合格のまま。時間そのものは判定しない
        assert!(
            Report {
                permanent_1k_ms: None,
                ..good()
            }
            .pass()
        );
        assert!(
            Report {
                permanent_1k_ms: Some(60_000.0),
                ..good()
            }
            .pass()
        );
        // TO6 の時間は記録だけ
        assert!(
            Report {
                recycle_10k_ms: 90_000.0,
                ..good()
            }
            .pass()
        );
        // 測れなかった値（NaN）は不合格
        assert_eq!(
            failed(&Report {
                op_small_p95_ms: f64::NAN,
                ..good()
            }),
            ["TO3"]
        );
    }

    #[test]
    fn to_json_has_exactly_the_contract_keys_in_order() {
        let j = good().json();
        let keys = [
            "kind",
            "name_edit_show_p95_ms",
            "name_edit_input_p95_ms",
            "op_small_p50_ms",
            "op_small_p95_ms",
            "op_big_create_ms",
            "op_big_input_p95_ms",
            "recycle_first_ms",
            "recycle_p50_ms",
            "recycle_10k_ms",
            "recycle_10k_input_p95_ms",
            "permanent_1k_ms",
            "ops_base_mb",
            "recycle_first_delta_mb",
            "recycle_20_delta_mb",
            "recycle_80_delta_mb",
            "recycle_late_growth_mb",
            "ops_100_delta_mb",
            "threads_after_delta",
            "idle_cpu_ms",
            "hangs",
            "pass",
        ];
        let mut at = 0;
        for k in keys {
            let i = j[at..].find(&format!("\"{k}\":")).expect(k) + at;
            at = i;
        }
        // キーはこれだけ（余分なキーなし）
        assert_eq!(j.matches("\":").count(), keys.len());
        assert!(j.starts_with("{\"kind\":\"treeopperf\""));
        assert!(j.ends_with("\"pass\":true}"));
        assert!(j.contains("\"threads_after_delta\":0,"));
        assert!(j.contains("\"hangs\":0,"));
        assert!(j.contains("\"permanent_1k_ms\":900.00"));
        let none = Report {
            permanent_1k_ms: None,
            ..good()
        }
        .json();
        assert!(none.contains("\"permanent_1k_ms\":null"));
        let nan = Report {
            recycle_10k_ms: f64::NAN,
            ..good()
        }
        .json();
        assert!(nan.contains("\"recycle_10k_ms\":null") && nan.ends_with("\"pass\":false}"));
        let neg = Report {
            threads_after_delta: -2,
            ..good()
        }
        .json();
        assert!(neg.contains("\"threads_after_delta\":-2,"));
        assert!(good().summary().ends_with("PASS"));
        assert!(
            Report {
                permanent_1k_ms: None,
                ..good()
            }
            .summary()
            .contains("not recorded")
        );
    }

    #[test]
    fn show_latency_uses_the_latest_paint_of_the_keys_in_the_window() {
        // freq 1000 → 1 tick = 1 ms
        let log = [(5, 8), (10, 14), (11, 14), (12, 20), (30, 31)];
        // Ctrl・Alt・N（10〜12）の最後の描画は 20 → 20 − 10 = 10 ms
        assert_eq!(show_latency_ms(1000, &log, 10, 25), Some(10.0));
        // 窓の外（5、30）は使わない
        assert_eq!(show_latency_ms(1000, &log, 10, 11), Some(4.0));
        assert_eq!(show_latency_ms(1000, &log, 13, 25), None);
        assert_eq!(show_latency_ms(1000, &[], 0, 100), None);
        // 周波数 0 でも割らない
        assert!(show_latency_ms(0, &log, 10, 25).is_some());
        // 10 MHz
        assert_eq!(
            show_latency_ms(10_000_000, &[(100, 100 + 50_000)], 100, 100),
            Some(5.0)
        );
    }

    #[test]
    fn worst_settle_keeps_the_largest_thread_change_and_cpu() {
        assert_eq!(worst_settle(&[]), None);
        assert_eq!(worst_settle(&[(0, 1.0)]), Some((0, 1.0)));
        assert_eq!(
            worst_settle(&[(0, 1.0), (-2, 0.5), (1, 3.0)]),
            Some((-2, 3.0))
        );
        assert_eq!(worst_settle(&[(0, 0.2), (0, 4.9)]), Some((0, 4.9)));
    }

    #[test]
    fn window_and_names() {
        let mut w = None;
        widen(&mut w, 10);
        widen(&mut w, 40);
        assert_eq!(w, Some((10, 40)));
        let log = (1_000, vec![(5, 6), (10, 12), (30, 31), (50, 60)]);
        assert_eq!(window_samples(&log, w), vec![2.0, 1.0]);
        assert!(window_samples(&log, None).is_empty());
        assert_eq!(del_name(0), "del00.txt");
        assert_eq!(del_name(20), "del20.txt");
        // TO2 の標本は 100 回（最後は `n`）
        let plan = plan_inputs(TO2_SAMPLES);
        assert_eq!(plan.len(), TO2_SAMPLES + 1);
        assert_eq!((TO1_EACH, TO3_EACH, TO4_RUNS, TO5_RUNS), (20, 20, 5, 11));
        assert_eq!((TO8_DELETES, TO8_OPS), (20, 100));
    }
}
