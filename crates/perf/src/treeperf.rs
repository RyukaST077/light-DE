//! `ulide-perf treeperf [--rammap <path>] [--exe <path>]`（specs/008-workspace-file-tree/contracts/perf-cli.md §3：SC-008〜SC-012）。
//!
//! 時間は「`SendInput` の直前の QPC」から probe の `marks` の QPC（そのキーの結果を描いた画面の転送の直後）まで。QPC は
//! 同じ PC の全プロセスで共通。入力の遅延は IDE の入力ログ（`ULIDE_PERF_INPUT_LOG`：単位 #2 の `latency` と同じ「受信 → 転送完了」、
//! ASM-082）から取り、IDE の終了時に読む。`SendMessageTimeout(WM_NULL, 100 ms)` を 50 ms ごとに送って応答なしを数える。
//!
//! - TP1 小さなフォルダの展開：`s2` を開き、未展開のフォルダを順に選んで → を押す（20 標本。足りなければ開き直す）。
//! - TP2 大きなフォルダの展開：`ws_100k` の `flat`（20,000 件）を → で展開（5 回。毎回開き直す）。最初の `marks.tree` と全件の
//!   `marks.tree`。その間 20 ms ごとにエディタへ文字を送る（展開のあとに F6 でフォーカスをエディタへ移す）。
//! - TP3 名前一覧の作成：`ws_100k` で Ctrl+P → `marks.index`（5 回。毎回開き直す）。作成中に検索語へ `n`／BackSpace を 20 ms ごとに送る。
//!   `--rammap` があれば 1 回目の前にスタンバイリストを空にして冷えた値も記録する（`startup --rammap` と同じ。権限が無ければ記録なし）。
//! - TP4 検索語の入力：TP3 の最後の回の完了後、`n`／BackSpace を交互に 100 回（200 ms ＋ 0〜16 ms）。
//! - TP5 メモリ：`ws_100k` を開き、フォルダ選択ダイアログを一度開いて取り消して 10 秒後（OS のダイアログが残す PWS を
//!   基準に含める）→ `flat` 展開後 → 一覧の完了後 → `ws_b` へ置き換えて 10 秒後の PWS。
//!
//! 検索語・文字・ファイルの内容は出力しない（原則 V）。測定中はマウス・キーボードに触らないこと。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::dialog;
use crate::e2e_ctx::Ed;
use crate::e2e_find::Polls;
use crate::e2e_tree::WORKSPACE_ENV;
use crate::findperf::plan_inputs;
use crate::fixtures;
use crate::input::{self, Mods};
use crate::latency::{BUDGET_MS, DURING_BUDGET_MS, parse_input_log, select_samples};
use crate::open::OPEN_ENV;
use crate::probe::{Full, TreeInfo};
use crate::proc;
use crate::report::{json_bool, json_num, median, percentile};

/// TP1：標本の数
pub const TP1_SAMPLES: usize = 20;
/// TP1：小さなフォルダの展開の p95（ms）
pub const TP1_P95_MS: f64 = 16.7;
/// TP2：最初の表示（5,000 件）・全件（20,000 件）の中央値の上限（ms）
pub const TP2_FIRST_MS: f64 = 100.0;
pub const TP2_FULL_MS: f64 = 500.0;
/// TP3：一覧の作成の中央値（温）の上限（ms）
pub const TP3_BUILD_MS: f64 = 2000.0;
/// TP2・TP3：作成・展開の間の入力の遅延の p95 の上限（ms）。TP4 の検索語の入力は `BUDGET_MS`（16.7）
pub const INPUT_P95_MS: f64 = DURING_BUDGET_MS;
/// TP5：展開の増加・一覧の増加・置き換え後の増加の上限（MB）
pub const TP5_TREE_MB: f64 = 2.0;
pub const TP5_INDEX_MB: f64 = 8.0;
pub const TP5_REPLACE_MB: f64 = 2.0;
/// 回数
const TP2_RUNS: usize = 5;
const TP3_RUNS: usize = 5;
/// TP4：検索語の入力の回数
const TP4_SAMPLES: usize = 100;
/// 展開・作成の間に文字を送る間隔
const TYPE_GAP: Duration = Duration::from_millis(20);
/// `WM_NULL` を送る間隔
const NULL_EVERY: Duration = Duration::from_millis(50);
/// 待ちの上限
const OPEN_MS: u64 = 10_000;
const BIG: Duration = Duration::from_secs(60);
/// TP5：各段の後の待ち
const SETTLE_OPEN: Duration = Duration::from_secs(10);
const SETTLE_STEP: Duration = Duration::from_secs(3);
const MB: f64 = 1024.0 * 1024.0;
/// `flat` の行の添字：ルート、`d00`〜`d79`、`flat`
const FLAT_INDEX: u64 = 1 + fixtures::WS_100K_DIRS as u64;

// ---------------------------------------------------------------------------------------------
// 結果と判定（純粋関数）

/// `treeperf` の結果。測れなかった値は NaN（JSON では null）
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub tree_expand_small_p50_ms: f64,
    pub tree_expand_small_p95_ms: f64,
    pub tree_first_chunk_ms: f64,
    pub tree_full_ms: f64,
    pub tree_input_p95_ms: f64,
    pub index_build_ms: f64,
    /// 冷えた値（`--rammap` が使えたときだけ）
    pub index_build_cold_ms: Option<f64>,
    pub index_input_p95_ms: f64,
    pub query_p50_ms: f64,
    pub query_p95_ms: f64,
    pub ws_open_mb: f64,
    pub tree_20k_delta_mb: f64,
    pub index_100k_delta_mb: f64,
    pub after_replace_mb: f64,
    pub hangs: usize,
}

impl Report {
    /// TP1〜TP5 の合否（NaN は不合格）
    pub fn checks(&self) -> [(&'static str, bool); 5] {
        [
            ("TP1", self.tree_expand_small_p95_ms <= TP1_P95_MS),
            (
                "TP2",
                self.tree_first_chunk_ms <= TP2_FIRST_MS
                    && self.tree_full_ms <= TP2_FULL_MS
                    && self.tree_input_p95_ms <= INPUT_P95_MS
                    && self.hangs == 0,
            ),
            (
                "TP3",
                self.index_build_ms <= TP3_BUILD_MS
                    && self.index_input_p95_ms <= INPUT_P95_MS
                    && self.hangs == 0,
            ),
            ("TP4", self.query_p95_ms <= BUDGET_MS),
            (
                "TP5",
                self.tree_20k_delta_mb <= TP5_TREE_MB
                    && self.index_100k_delta_mb <= TP5_INDEX_MB
                    && self.after_replace_mb <= self.ws_open_mb + TP5_REPLACE_MB,
            ),
        ]
    }

    pub fn pass(&self) -> bool {
        self.checks().iter().all(|c| c.1)
    }

    /// 1 行の JSON（契約 §3 のキーの順。p50・開いた直後の PWS・TP ごとの合否を足す）
    pub fn json(&self) -> String {
        let cold = self
            .index_build_cold_ms
            .map_or("null".to_string(), json_num);
        let c = self.checks();
        format!(
            "{{\"kind\":\"treeperf\",\"tree_expand_small_p50_ms\":{},\"tree_expand_small_p95_ms\":{},\"tree_first_chunk_ms\":{},\"tree_full_ms\":{},\"tree_input_p95_ms\":{},\"index_build_ms\":{},\"index_build_cold_ms\":{cold},\"index_input_p95_ms\":{},\"query_p50_ms\":{},\"query_p95_ms\":{},\"ws_open_mb\":{},\"tree_20k_delta_mb\":{},\"index_100k_delta_mb\":{},\"after_replace_mb\":{},\"hangs\":{},\"checks\":{{\"tp1\":{},\"tp2\":{},\"tp3\":{},\"tp4\":{},\"tp5\":{}}},\"pass\":{}}}",
            json_num(self.tree_expand_small_p50_ms),
            json_num(self.tree_expand_small_p95_ms),
            json_num(self.tree_first_chunk_ms),
            json_num(self.tree_full_ms),
            json_num(self.tree_input_p95_ms),
            json_num(self.index_build_ms),
            json_num(self.index_input_p95_ms),
            json_num(self.query_p50_ms),
            json_num(self.query_p95_ms),
            json_num(self.ws_open_mb),
            json_num(self.tree_20k_delta_mb),
            json_num(self.index_100k_delta_mb),
            json_num(self.after_replace_mb),
            self.hangs,
            json_bool(c[0].1),
            json_bool(c[1].1),
            json_bool(c[2].1),
            json_bool(c[3].1),
            json_bool(c[4].1),
            json_bool(self.pass()),
        )
    }

    /// 人が読む要約（標準エラー）
    pub fn summary(&self) -> String {
        let v = |ok: bool| if ok { "PASS" } else { "FAIL" };
        let c = self.checks();
        format!(
            "treeperf: TP1 small expand p50 {:.2} / p95 {:.2} ms (<= {TP1_P95_MS}) {}; TP2 first chunk {:.1} ms (<= {TP2_FIRST_MS}), full {:.1} ms (<= {TP2_FULL_MS}), input p95 {:.2} ms (<= {INPUT_P95_MS}), hangs {} {}; TP3 index {:.0} ms (<= {TP3_BUILD_MS}; cold {:?}), input p95 {:.2} ms {}; TP4 query p50 {:.2} / p95 {:.2} ms (<= {BUDGET_MS}) {}; TP5 open {:.1} MB, +{:.2} MB tree (<= {TP5_TREE_MB}), +{:.2} MB index (<= {TP5_INDEX_MB}), after replace {:.1} MB (<= open + {TP5_REPLACE_MB}) {} -> {}",
            self.tree_expand_small_p50_ms,
            self.tree_expand_small_p95_ms,
            v(c[0].1),
            self.tree_first_chunk_ms,
            self.tree_full_ms,
            self.tree_input_p95_ms,
            self.hangs,
            v(c[1].1),
            self.index_build_ms,
            self.index_build_cold_ms,
            self.index_input_p95_ms,
            v(c[2].1),
            self.query_p50_ms,
            self.query_p95_ms,
            v(c[3].1),
            self.ws_open_mb,
            self.tree_20k_delta_mb,
            self.index_100k_delta_mb,
            self.after_replace_mb,
            v(c[4].1),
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

/// 検索語の入力の間隔：200 ms ＋ 0〜16 ms（フレームの位相と揃わないようにする。ASM-082）
pub fn query_gap(seed: &mut u32) -> Duration {
    let mut x = *seed;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *seed = x;
    Duration::from_millis(200 + u64::from(x % 17))
}

/// `typeperf` の CSV（ヘッダ行・データ行。`"(PDH-CSV 4.0)","\\host\GPU Process Memory(pid_1_…)\Dedicated Usage",…`）の
/// データ行の、時刻の列を除いた数値の合計
pub fn parse_typeperf_sum(csv: &str) -> Option<f64> {
    let rows: Vec<&str> = csv
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('"'))
        .collect();
    let data = rows.get(1)?;
    let vals: Vec<f64> = data
        .trim_matches('"')
        .split("\",\"")
        .skip(1)
        .filter_map(|c| c.trim().parse::<f64>().ok())
        .collect();
    (!vals.is_empty()).then(|| vals.iter().sum())
}

/// IDE プロセスの GPU メモリ（専用・共有、MB）。`typeperf` で `GPU Process Memory` を 1 回読む。読めなければ None
/// （`idle --s2` が内訳として記録する。判定には使わない）
pub fn gpu_memory_mb(pid: u32) -> Option<(f64, f64)> {
    let read = |counter: &str| -> Option<f64> {
        let path = format!("\\GPU Process Memory(pid_{pid}_*)\\{counter}");
        let out = Command::new("typeperf")
            .arg(path)
            .args(["-sc", "1"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        parse_typeperf_sum(&String::from_utf8_lossy(&out.stdout)).map(|b| b / MB)
    };
    Some((read("Dedicated Usage")?, read("Shared Usage")?))
}

/// `idle --s2`・`latency --s2` の環境変数：`ULIDE_PERF_WORKSPACE=<s2>`・`ULIDE_PERF_OPEN=<s2>\src\big.rs`（この順）。S2 を作り直す
pub fn s2_env() -> Result<Vec<(&'static str, String)>, String> {
    let dir = fixtures::ensure_s2()?;
    let big = dir.join("src").join("big.rs");
    Ok(vec![
        (WORKSPACE_ENV, dir.to_string_lossy().into_owned()),
        (OPEN_ENV, big.to_string_lossy().into_owned()),
    ])
}

// ---------------------------------------------------------------------------------------------
// 実行の道具

fn tree_of(f: &Full) -> Result<&TreeInfo, String> {
    f.tree
        .as_ref()
        .ok_or_else(|| format!("the probe's tree is null: {}", f.brief()))
}

fn log_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ulide-treeperf-{}-{tag}.json", std::process::id()))
}

/// ワークスペース `ws`（準備フォルダの名前）を `ULIDE_PERF_WORKSPACE` で開いて IDE を起動し、ルートの一覧が出るまで待つ。
/// `log` があれば入力ログを書かせる
fn launch_ws<'a>(exe: &Path, ws: &str, log: Option<&Path>) -> Result<Ed<'a>, String> {
    let dir = fixtures::tree_dir(ws).to_string_lossy().into_owned();
    let log_s = log.map(|l| l.to_string_lossy().into_owned());
    let mut env: Vec<(&str, &str)> = vec![(WORKSPACE_ENV, &dir)];
    if let Some(l) = &log_s {
        env.push((proc::INPUT_LOG_ENV, l));
    }
    let ed = Ed::launch_bare(exe, None, &env)?;
    ed.wait("the workspace root is listed", OPEN_MS, |f| {
        f.tree.as_ref().is_some_and(|t| {
            t.root.as_deref() == Some(ws)
                && t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded")
        })
    })?;
    ed.dock()?;
    Ok(ed)
}

/// IDE を閉じて入力ログを読む（ログは終了時に書かれる）
fn finish_and_read_log(ed: Ed, log: &Path) -> Result<(i64, Vec<(i64, i64)>), String> {
    ed.finish();
    let text = std::fs::read_to_string(log)
        .map_err(|e| format!("input log not written ({}): {e}", log.display()))?;
    let _ = std::fs::remove_file(log);
    parse_input_log(&text).ok_or_else(|| "input log could not be parsed".to_string())
}

/// 入力ログの `from..=to`（QPC）の標本の遅延（ms）
fn window_samples(log: &(i64, Vec<(i64, i64)>), window: Option<(i64, i64)>) -> Vec<f64> {
    window.map_or_else(Vec::new, |(a, b)| select_samples(log.0, &log.1, a, b))
}

fn pws_mb(ed: &Ed) -> Result<f64, String> {
    ed.ide
        .memory()
        .map(|m| m.0 as f64 / MB)
        .ok_or_else(|| "cannot read the IDE memory".to_string())
}

/// ルートの `flat` を選ぶ（End：ルートの直下はフォルダだけで、`flat` が最後）
fn select_flat(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::tap(VK_END);
    ed.wait("End selects flat", 5000, |f| {
        f.tree
            .as_ref()
            .is_some_and(|t| t.selected == Some(FLAT_INDEX))
    })?;
    Ok(())
}

/// 窓の変数：最初と最後の時刻（QPC）
fn widen(win: &mut Option<(i64, i64)>, t: i64) {
    *win = Some(win.map_or((t, t), |(a, _)| (a, t)));
}

// ---------------------------------------------------------------------------------------------
// TP1：小さなフォルダの展開

/// 開いた `s2` で、選択を ↓ で進めながら、未展開のフォルダに当たるたびに → を送って標本（ms）を足す
fn collect_small_expands(ed: &Ed, samples: &mut Vec<f64>, want: usize) -> Result<(), String> {
    let mut f = ed.full()?;
    for _ in 0..300 {
        if samples.len() >= want {
            return Ok(());
        }
        let t = tree_of(&f)?;
        let before = t.selected;
        if let Some(r) = t.selected_row()
            && r.kind == "dir"
            && r.state == "notloaded"
            && !r.expanded
        {
            ed.fg()?;
            let t0 = proc::qpc();
            input::tap_now(VK_RIGHT);
            let end = Instant::now() + Duration::from_secs(3);
            let mark = loop {
                if let Ok(g) = ed.full()
                    && let Some(m) = g.marks.filter(|m| m.tree > t0)
                {
                    break m.tree;
                }
                if Instant::now() > end {
                    return Err("marks.tree did not advance after expanding a folder".into());
                }
                sleep(Duration::from_millis(1));
            };
            samples.push(proc::qpc_ms(t0, mark));
            sleep(Duration::from_millis(150));
        }
        ed.fg()?;
        input::tap(VK_DOWN);
        match ed.wait("Down moves the selection", 1500, |g| {
            g.tree.as_ref().is_some_and(|t| t.selected != before)
        }) {
            Ok(g) => f = g,
            Err(_) => return Ok(()), // 最後の行
        }
    }
    Ok(())
}

fn tp1(exe: &Path) -> Result<Vec<f64>, String> {
    let mut samples = Vec::new();
    for launch in 0..6 {
        eprintln!(
            "treeperf TP1: launch {} ({} samples so far)",
            launch + 1,
            samples.len()
        );
        let ed = launch_ws(exe, "s2", None)?;
        let r = collect_small_expands(&ed, &mut samples, TP1_SAMPLES);
        ed.finish();
        r?;
        if samples.len() >= TP1_SAMPLES {
            return Ok(samples);
        }
    }
    Err(format!(
        "only {} small-folder expansions were measured (want {TP1_SAMPLES})",
        samples.len()
    ))
}

// ---------------------------------------------------------------------------------------------
// TP2：大きなフォルダの展開

struct Tp2Run {
    first_ms: f64,
    full_ms: f64,
    input: Vec<f64>,
    hangs: usize,
}

fn tp2_run(exe: &Path, k: usize) -> Result<Tp2Run, String> {
    let log = log_path(&format!("tp2-{k}"));
    let _ = std::fs::remove_file(&log);
    let ed = launch_ws(exe, "ws_100k", Some(&log))?;
    select_flat(&ed)?;
    let mut polls = Polls::default();
    let hwnd = ed.ide.hwnd;
    ed.fg()?;
    let t0 = proc::qpc();
    input::tap_now(VK_RIGHT);
    sleep(Duration::from_millis(5));
    // フォーカスをエディタへ（展開は続く）。以降 20 ms ごとに文字を送る
    input::tap_now(VK_F6);
    let started = Instant::now();
    let (mut first, mut full) = (None::<i64>, None::<i64>);
    let mut window: Option<(i64, i64)> = None;
    let (mut last_type, mut last_null) = (Instant::now() - TYPE_GAP, Instant::now());
    let mut loaded_at: Option<Instant> = None;
    let outcome = loop {
        if started.elapsed() > BIG {
            break Err("flat did not finish loading within 60 s".to_string());
        }
        if last_null.elapsed() >= NULL_EVERY {
            polls.poll(hwnd);
            last_null = Instant::now();
        }
        if loaded_at.is_none() && last_type.elapsed() >= TYPE_GAP {
            let t = proc::qpc();
            input::type_text("a");
            last_type = Instant::now();
            widen(&mut window, t);
            if let Some(w) = window.as_mut() {
                w.1 = proc::qpc();
            }
        }
        match ed.full() {
            Ok(f) => {
                let mark = f.marks.map_or(0, |m| m.tree);
                if first.is_none() && mark > t0 {
                    first = Some(mark);
                }
                if loaded_at.is_none()
                    && f.tree
                        .as_ref()
                        .and_then(|t| t.row("flat"))
                        .is_some_and(|r| r.state == "loaded")
                {
                    loaded_at = Some(Instant::now());
                }
                // 全件の印：loaded を見てから少し待って読む（最後の描画の後の印）
                if loaded_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(200)) {
                    full = Some(mark.max(first.unwrap_or(0)));
                    break Ok(());
                }
            }
            Err(_) => polls.misses += 1,
        }
        sleep(Duration::from_millis(5));
    };
    let log_data = finish_and_read_log(ed, &log);
    outcome?;
    let (Some(first), Some(full)) = (first, full) else {
        return Err("marks.tree never advanced after expanding flat".into());
    };
    let log_data = log_data?;
    Ok(Tp2Run {
        first_ms: proc::qpc_ms(t0, first),
        full_ms: proc::qpc_ms(t0, full),
        input: window_samples(&log_data, window),
        hangs: polls.hangs,
    })
}

// ---------------------------------------------------------------------------------------------
// TP3・TP4：名前一覧の作成・検索語の入力

struct Tp3Run {
    build_ms: f64,
    input: Vec<f64>,
    query: Vec<f64>,
    hangs: usize,
}

/// 1 回：開き直して Ctrl+P → `marks.index`。作成中に `n`／BackSpace を 20 ms ごとに送る。`queries` なら完了後に TP4 の 100 回
fn tp3_run(exe: &Path, k: usize, queries: bool) -> Result<Tp3Run, String> {
    let log = log_path(&format!("tp3-{k}"));
    let _ = std::fs::remove_file(&log);
    let ed = launch_ws(exe, "ws_100k", Some(&log))?;
    let mut polls = Polls::default();
    let hwnd = ed.ide.hwnd;
    ed.fg()?;
    let t0 = proc::qpc();
    input::chord_now(Mods::CTRL, VK_P);
    let started = Instant::now();
    let plan = plan_inputs(10_000);
    let (mut i, mut window): (usize, Option<(i64, i64)>) = (0, None);
    let (mut last_type, mut last_null) = (Instant::now() - TYPE_GAP, Instant::now());
    let mut done_mark: Option<i64> = None;
    let outcome = loop {
        if started.elapsed() > BIG {
            break Err("the index did not complete within 60 s".to_string());
        }
        if last_null.elapsed() >= NULL_EVERY {
            polls.poll(hwnd);
            last_null = Instant::now();
        }
        match ed.full() {
            Ok(f) => {
                let mark = f.marks.map_or(0, |m| m.index);
                if mark > t0 {
                    done_mark = Some(mark);
                    break Ok(());
                }
                // 検索の欄が開いてから文字を送る（開く前の文字はツリーに入る）
                if f.quick_open.as_ref().is_some_and(|q| q.open) && last_type.elapsed() >= TYPE_GAP
                {
                    let t = proc::qpc();
                    if plan[i % plan.len()] {
                        input::type_text("n");
                    } else {
                        input::tap_now(VK_BACK);
                    }
                    i += 1;
                    last_type = Instant::now();
                    widen(&mut window, t);
                    if let Some(w) = window.as_mut() {
                        w.1 = proc::qpc();
                    }
                }
            }
            Err(_) => polls.misses += 1,
        }
        sleep(Duration::from_millis(5));
    };
    let mut q_window: Option<(i64, i64)> = None;
    let outcome = outcome.and_then(|()| {
        if !queries {
            return Ok(());
        }
        // TP4：検索語を空にして、`n`／BackSpace を交互に 100 回
        sleep(Duration::from_millis(500));
        ed.fg()?;
        input::chord(Mods::CTRL, VK_A);
        input::tap(VK_BACK);
        sleep(Duration::from_millis(300));
        let mut seed = 0x9E37_79B9u32;
        for send_n in plan_inputs(TP4_SAMPLES) {
            sleep(query_gap(&mut seed));
            ed.fg()?;
            let t = proc::qpc();
            if send_n {
                input::type_text("n");
            } else {
                input::tap_now(VK_BACK);
            }
            widen(&mut q_window, t);
            if let Some(w) = q_window.as_mut() {
                w.1 = proc::qpc();
            }
        }
        sleep(Duration::from_millis(300));
        Ok(())
    });
    let log_data = finish_and_read_log(ed, &log);
    outcome?;
    let mark = done_mark.ok_or("marks.index never advanced")?;
    let log_data = log_data?;
    Ok(Tp3Run {
        build_ms: proc::qpc_ms(t0, mark),
        input: window_samples(&log_data, window),
        query: window_samples(&log_data, q_window),
        hangs: polls.hangs,
    })
}

/// スタンバイリストを空にする（`rammap -Et`。管理者権限が必要）。できたら true
fn empty_standby(rammap: &Path) -> bool {
    match Command::new(rammap).arg("-Et").status() {
        Ok(s) if s.success() => {
            sleep(Duration::from_millis(500));
            true
        }
        Ok(s) => {
            eprintln!("treeperf: rammap exited with {s}; the cold value is not recorded");
            false
        }
        Err(e) => {
            eprintln!("treeperf: cannot run rammap: {e}; the cold value is not recorded");
            false
        }
    }
}

// ---------------------------------------------------------------------------------------------
// TP5：メモリ

/// （開いた直後 10 秒後、`flat` 展開後、一覧の完了後、置き換え後 10 秒後）の PWS（MB）
fn tp5(exe: &Path) -> Result<[f64; 4], String> {
    let ed = launch_ws(exe, "ws_100k", None)?;
    let r = (|| {
        // 置き換えに使う OS のフォルダ選択ダイアログは、閉じた後もシェルの DLL・ヒープで PWS を約 8 MB 残す
        // （ワークスペースとは無関係。実測：開いた直後 2.4 MB → ダイアログを開いて取り消すと 10.5 MB）。
        // 置き換え後と同じ条件にするため、開いた直後の値はダイアログを一度開いて取り消してから測る
        ed.fg()?;
        input::chord(Mods::CTRL_SHIFT, VK_O);
        dialog::wait_file_dialog(&ed.ide, Duration::from_secs(5))
            .ok_or("TP5: the folder dialog did not appear")?;
        sleep(Duration::from_millis(500));
        if !dialog::cancel_file_dialog(&ed.ide) {
            return Err("TP5: the folder dialog did not close".into());
        }
        sleep(SETTLE_OPEN);
        let m0 = pws_mb(&ed)?;
        select_flat(&ed)?;
        ed.fg()?;
        input::tap(VK_RIGHT);
        ed.wait("flat loaded", 60_000, |f| {
            f.tree
                .as_ref()
                .and_then(|t| t.row("flat"))
                .is_some_and(|r| r.expanded && r.state == "loaded")
        })?;
        sleep(SETTLE_STEP);
        let m1 = pws_mb(&ed)?;
        ed.fg()?;
        input::chord(Mods::CTRL, VK_P);
        ed.wait("the index completes", 60_000, |f| {
            f.tree.as_ref().is_some_and(|t| t.index == "complete")
        })?;
        input::tap(VK_ESCAPE);
        sleep(SETTLE_STEP);
        let m2 = pws_mb(&ed)?;
        ed.fg()?;
        input::chord(Mods::CTRL_SHIFT, VK_O);
        dialog::pick_folder(&ed.ide, &fixtures::tree_dir("ws_b"))?;
        ed.wait("ws_b replaces ws_100k", OPEN_MS, |f| {
            f.tree
                .as_ref()
                .is_some_and(|t| t.root.as_deref() == Some("ws_b") && !t.rows.is_empty())
        })?;
        sleep(SETTLE_OPEN);
        let m3 = pws_mb(&ed)?;
        Ok([m0, m1, m2, m3])
    })();
    ed.finish();
    r
}

// ---------------------------------------------------------------------------------------------
// 全体

/// TP1〜TP5 を測る。測れなければ Err（終了コード 2）。`rammap` があれば TP3 の 1 回目の前に冷えた値も取る
pub fn run(exe: &Path, rammap: Option<&Path>) -> Result<Report, String> {
    fixtures::ensure_tree_files()?;
    eprintln!("treeperf: TP1 (small folder expansion) ...");
    let tp1 = tp1(exe)?;

    eprintln!("treeperf: TP2 (20,000-entry folder) x{TP2_RUNS} ...");
    let mut tp2 = Vec::new();
    for k in 0..TP2_RUNS {
        let r = tp2_run(exe, k)?;
        eprintln!(
            "  run {}: first {:.1} ms, full {:.1} ms, {} input samples",
            k + 1,
            r.first_ms,
            r.full_ms,
            r.input.len()
        );
        tp2.push(r);
    }

    // ファイルキャッシュを温める（`--rammap` があれば、その冷えた回が温めを兼ねる）
    eprintln!("treeperf: TP3 (100,000-file index) x{TP3_RUNS} ...");
    let mut cold = None;
    if let Some(r) = rammap {
        if empty_standby(r) {
            let run = tp3_run(exe, 0, false)?;
            eprintln!("  cold run: {:.0} ms", run.build_ms);
            cold = Some(run.build_ms);
        } else {
            tp3_run(exe, 0, false)?;
        }
    } else {
        tp3_run(exe, 0, false)?;
    }
    let mut tp3 = Vec::new();
    for k in 0..TP3_RUNS {
        let r = tp3_run(exe, k + 1, k + 1 == TP3_RUNS)?;
        eprintln!(
            "  run {}: index {:.0} ms, {} input samples{}",
            k + 1,
            r.build_ms,
            r.input.len(),
            if r.query.is_empty() {
                String::new()
            } else {
                format!(", {} query samples", r.query.len())
            }
        );
        tp3.push(r);
    }

    eprintln!("treeperf: TP5 (memory) ...");
    let m = tp5(exe)?;

    let tp2_input: Vec<f64> = tp2.iter().flat_map(|r| r.input.iter().copied()).collect();
    let tp3_input: Vec<f64> = tp3.iter().flat_map(|r| r.input.iter().copied()).collect();
    let query: Vec<f64> = tp3.iter().flat_map(|r| r.query.iter().copied()).collect();
    if tp2_input.is_empty() || tp3_input.is_empty() || query.is_empty() {
        return Err(format!(
            "the input log has no samples (TP2 {}, TP3 {}, TP4 {}): the typed characters did not reach the app",
            tp2_input.len(),
            tp3_input.len(),
            query.len()
        ));
    }
    Ok(Report {
        tree_expand_small_p50_ms: med(&tp1),
        tree_expand_small_p95_ms: p(&tp1, 95),
        tree_first_chunk_ms: med(&tp2.iter().map(|r| r.first_ms).collect::<Vec<_>>()),
        tree_full_ms: med(&tp2.iter().map(|r| r.full_ms).collect::<Vec<_>>()),
        tree_input_p95_ms: p(&tp2_input, 95),
        index_build_ms: med(&tp3.iter().map(|r| r.build_ms).collect::<Vec<_>>()),
        index_build_cold_ms: cold,
        index_input_p95_ms: p(&tp3_input, 95),
        query_p50_ms: p(&query, 50),
        query_p95_ms: p(&query, 95),
        ws_open_mb: m[0],
        tree_20k_delta_mb: m[1] - m[0],
        index_100k_delta_mb: m[2] - m[1],
        after_replace_mb: m[3],
        hangs: tp2.iter().map(|r| r.hangs).sum::<usize>()
            + tp3.iter().map(|r| r.hangs).sum::<usize>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> Report {
        Report {
            tree_expand_small_p50_ms: 3.0,
            tree_expand_small_p95_ms: 9.0,
            tree_first_chunk_ms: 60.0,
            tree_full_ms: 300.0,
            tree_input_p95_ms: 20.0,
            index_build_ms: 900.0,
            index_build_cold_ms: Some(1800.0),
            index_input_p95_ms: 25.0,
            query_p50_ms: 4.0,
            query_p95_ms: 9.5,
            ws_open_mb: 18.0,
            tree_20k_delta_mb: 0.8,
            index_100k_delta_mb: 4.2,
            after_replace_mb: 18.5,
            hangs: 0,
        }
    }

    #[test]
    fn passes_when_every_number_is_within_its_budget() {
        let r = good();
        assert!(r.pass());
        assert!(r.checks().iter().all(|c| c.1));
        assert_eq!(r.checks().map(|c| c.0), ["TP1", "TP2", "TP3", "TP4", "TP5"]);
    }

    #[test]
    fn each_budget_is_inclusive_and_fails_just_above() {
        let edge = Report {
            tree_expand_small_p95_ms: 16.7,
            tree_first_chunk_ms: 100.0,
            tree_full_ms: 500.0,
            tree_input_p95_ms: 100.0,
            index_build_ms: 2000.0,
            index_input_p95_ms: 100.0,
            query_p95_ms: 16.7,
            tree_20k_delta_mb: 2.0,
            index_100k_delta_mb: 8.0,
            ws_open_mb: 20.0,
            after_replace_mb: 22.0,
            ..good()
        };
        assert!(edge.pass(), "{:?}", edge.checks());
        let cases: [(&str, Report); 10] = [
            (
                "TP1",
                Report {
                    tree_expand_small_p95_ms: 16.71,
                    ..good()
                },
            ),
            (
                "TP2",
                Report {
                    tree_first_chunk_ms: 100.1,
                    ..good()
                },
            ),
            (
                "TP2",
                Report {
                    tree_full_ms: 500.1,
                    ..good()
                },
            ),
            (
                "TP2",
                Report {
                    tree_input_p95_ms: 100.1,
                    ..good()
                },
            ),
            (
                "TP3",
                Report {
                    index_build_ms: 2000.1,
                    ..good()
                },
            ),
            (
                "TP3",
                Report {
                    index_input_p95_ms: 100.1,
                    ..good()
                },
            ),
            (
                "TP4",
                Report {
                    query_p95_ms: 16.71,
                    ..good()
                },
            ),
            (
                "TP5",
                Report {
                    tree_20k_delta_mb: 2.01,
                    ..good()
                },
            ),
            (
                "TP5",
                Report {
                    index_100k_delta_mb: 8.01,
                    ..good()
                },
            ),
            (
                "TP5",
                Report {
                    after_replace_mb: 20.01,
                    ..good()
                },
            ),
        ];
        for (tp, r) in cases {
            assert!(!r.pass(), "{tp}: {r:?}");
            let failed: Vec<&str> = r.checks().iter().filter(|c| !c.1).map(|c| c.0).collect();
            assert_eq!(failed, [tp], "{r:?}");
        }
        // 応答なしは TP2・TP3 のどちらも不合格にする
        let hung = Report { hangs: 1, ..good() };
        let failed: Vec<&str> = hung.checks().iter().filter(|c| !c.1).map(|c| c.0).collect();
        assert_eq!(failed, ["TP2", "TP3"]);
        // 冷えた値は判定に使わない（記録だけ）
        assert!(
            Report {
                index_build_cold_ms: None,
                ..good()
            }
            .pass()
        );
        assert!(
            Report {
                index_build_cold_ms: Some(60_000.0),
                ..good()
            }
            .pass()
        );
        // 測れなかった値（NaN）は不合格
        assert!(
            !Report {
                query_p95_ms: f64::NAN,
                ..good()
            }
            .pass()
        );
    }

    #[test]
    fn json_follows_the_contract_keys() {
        let j = good().json();
        let keys = [
            "kind",
            "tree_expand_small_p95_ms",
            "tree_first_chunk_ms",
            "tree_full_ms",
            "tree_input_p95_ms",
            "index_build_ms",
            "index_build_cold_ms",
            "index_input_p95_ms",
            "query_p95_ms",
            "tree_20k_delta_mb",
            "index_100k_delta_mb",
            "after_replace_mb",
            "hangs",
            "pass",
        ];
        let mut at = 0;
        for k in keys {
            let i = j[at..].find(&format!("\"{k}\":")).expect(k) + at;
            at = i;
        }
        assert!(j.starts_with("{\"kind\":\"treeperf\""));
        assert!(j.ends_with("\"pass\":true}"));
        assert!(j.contains("\"index_build_cold_ms\":1800.00"));
        assert!(j.contains("\"hangs\":0"));
        let none = Report {
            index_build_cold_ms: None,
            ..good()
        }
        .json();
        assert!(none.contains("\"index_build_cold_ms\":null"));
        let bad = Report { hangs: 2, ..good() }.json();
        assert!(bad.ends_with("\"pass\":false}") && bad.contains("\"tp2\":false"));
        // NaN は null
        let nan = Report {
            query_p95_ms: f64::NAN,
            ..good()
        }
        .json();
        assert!(nan.contains("\"query_p95_ms\":null"));
        assert!(good().summary().ends_with("PASS"));
    }

    #[test]
    fn query_gap_is_200_to_216_ms_and_varies() {
        let mut seed = 0x9E37_79B9u32;
        let gaps: Vec<u64> = (0..200)
            .map(|_| query_gap(&mut seed).as_millis() as u64)
            .collect();
        assert!(gaps.iter().all(|g| (200..=216).contains(g)), "{gaps:?}");
        assert!(gaps.iter().collect::<std::collections::HashSet<_>>().len() > 5);
        let (mut a, mut b) = (7u32, 7u32);
        assert_eq!(query_gap(&mut a), query_gap(&mut b));
    }

    #[test]
    fn typeperf_csv_is_summed_without_the_timestamp() {
        let csv = "\r\n\"(PDH-CSV 4.0)\",\"\\\\PC\\GPU Process Memory(pid_12_luid_0x0_0x1_phys_0)\\Dedicated Usage\",\"\\\\PC\\GPU Process Memory(pid_12_luid_0x0_0x2_phys_0)\\Dedicated Usage\"\r\n\"11/30/2026 10:00:00.123\",\"12582912.000000\",\"1048576.000000\"\r\nThe command completed successfully.\r\n";
        assert_eq!(parse_typeperf_sum(csv), Some(13_631_488.0));
        // データ行が無い（カウンターが見つからない）
        assert_eq!(parse_typeperf_sum("\"(PDH-CSV 4.0)\",\"x\"\r\n"), None);
        assert_eq!(parse_typeperf_sum(""), None);
        // 数値でない列は読み飛ばす
        let csv = "\"(PDH-CSV 4.0)\",\"a\",\"b\"\n\"t\",\"abc\",\"2048\"\n";
        assert_eq!(parse_typeperf_sum(csv), Some(2048.0));
        assert_eq!(parse_typeperf_sum("\"h\",\"a\"\n\"t\",\"x\"\n"), None);
    }

    #[test]
    fn s2_environment_names_and_flat_position() {
        assert_eq!(WORKSPACE_ENV, "ULIDE_PERF_WORKSPACE");
        assert_eq!(OPEN_ENV, "ULIDE_PERF_OPEN");
        assert_eq!(FLAT_INDEX, 81);
        assert_eq!(TP1_SAMPLES, 20);
        assert_eq!(INPUT_P95_MS, 100.0);
        // TP4 の標本は 100 回（最後は `n`）
        let plan = plan_inputs(TP4_SAMPLES);
        assert_eq!(plan.len(), TP4_SAMPLES + 1);
        assert_eq!(plan.last(), Some(&true));
        assert!(plan[0] && !plan[1]);
    }

    #[test]
    fn widen_tracks_the_first_and_last_time() {
        let mut w = None;
        widen(&mut w, 10);
        assert_eq!(w, Some((10, 10)));
        widen(&mut w, 25);
        widen(&mut w, 40);
        assert_eq!(w, Some((10, 40)));
        let log = (1_000, vec![(5, 6), (10, 12), (30, 31), (50, 60)]);
        assert_eq!(window_samples(&log, w), vec![2.0, 1.0]);
        assert!(window_samples(&log, None).is_empty());
    }
}
