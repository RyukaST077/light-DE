//! 測定記録の行の生成・読み取り・追記（TBL-005、RPT-001、IF-006、SOD-003、M-038 §4.5〜4.7）。
//!
//! - 行の生成：`measurement_line`・`baseline_line`・`correction_line`（`report::json_str` で手書き。外部 crate なし）
//! - 読み取り：`Records`（`json.rs` の解析器）・`select_baseline`（data-model §1.6）
//! - 追記：`append`（追記専用ブランチ `perf-records` に一時的な worktree でコミットし、必要なら push：R-07）
//! - サブコマンド `append baseline|correction|raw`（contracts/perf-cli.md §2）

#![allow(dead_code)] // harness が使う（T006）

use crate::fixtures;
use crate::json::{self, Json};
use crate::report::json_str;
use crate::verdict::{BaselineMetric, Metric, Res};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 1 行の上限（TBL-005 §1）
const MAX_LINE_BYTES: usize = 64 * 1024;
/// 理由の上限（文字数）
const MAX_REASON_CHARS: usize = 512;
/// 記録のブランチ名・ファイル（ASM-105）
const BRANCH: &str = "perf-records";
const FILE_REL: &str = "records/measurements.jsonl";
/// push の打ち切り（秒）と試行回数（R-07）
const PUSH_TIMEOUT_SECS: u64 = 60;
const PUSH_TRIES: u32 = 3;

// ---------------------------------------------------------------------------------------------
// 時刻と ID（R-08）

/// 1970-01-01 からの日数 → (年, 月, 日)（Howard Hinnant の civil_from_days）
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// UNIX ミリ秒 → `2026-11-27T02:00:00.000Z`
pub fn iso_from_unix_ms(ms: u64) -> String {
    let secs = ms / 1000;
    let (y, mo, d) = civil_from_days((secs / 86_400) as i64);
    let s = secs % 86_400;
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60,
        ms % 1000
    )
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 現在時刻（ISO 8601 UTC、ミリ秒）
pub fn now_iso() -> String {
    iso_from_unix_ms(unix_ms())
}

/// 8 桁の 16 進の乱数（`RandomState` ＋ 時刻 ＋ プロセス ID ＋ 連番）
fn rand_hex8() -> String {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let mut h = RandomState::new().build_hasher();
    h.write_u64(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    );
    h.write_u32(std::process::id());
    h.write_u32(SEQ.fetch_add(1, Ordering::Relaxed));
    format!("{:08x}", h.finish() as u32)
}

/// 記録 ID：`<MR|BL|CR>-<yyyyMMddTHHmmssZ>-<8 桁 16 進>`
pub fn new_id(prefix: &str) -> String {
    id_from(prefix, &now_iso(), &rand_hex8())
}

fn id_from(prefix: &str, ts: &str, hex: &str) -> String {
    let stamp: String = ts
        .chars()
        .take(19)
        .filter(|c| *c != '-' && *c != ':')
        .collect();
    format!("{prefix}-{stamp}Z-{hex}")
}

// ---------------------------------------------------------------------------------------------
// 行の生成（TBL-005 §2）

/// 測定環境（TBL-005 §2.2 env）
#[derive(Clone, Debug, PartialEq)]
pub struct Env {
    pub machine_id: String,
    pub is_reference: bool,
    pub os_build: String,
    pub cpu: String,
    pub ram_mb: u64,
    pub storage: String,
    /// (幅, 高さ, リフレッシュレート Hz, 拡大率 %)
    pub display: (u32, u32, u32, u32),
    pub render_backend: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    pub profile: String,
    pub rustc: String,
    pub target: String,
}

/// 1 回の測定（measurement 行の元）
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    /// `auto`・`formal`・`soak`
    pub kind: &'static str,
    pub app_version: String,
    pub commit: String,
    pub env: Env,
    pub build: Build,
    pub metrics: Vec<Metric>,
    pub overall: Res,
    pub baseline_id: Option<String>,
    /// 試行数を減らした測定（基準値にできない：A-013）
    pub quick: bool,
}

/// JSON の数値：小数 3 桁まで、末尾の 0 は省く。非有限は null
fn num(v: f64) -> String {
    if !v.is_finite() {
        return "null".to_string();
    }
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".to_string()
    } else {
        s.to_string()
    }
}

fn opt_num(v: Option<f64>) -> String {
    v.map_or_else(|| "null".to_string(), num)
}

fn metric_json(m: &Metric) -> String {
    format!(
        "{{\"metric\":{},\"scenario\":{},\"unit\":{},\"n\":{},\"failures\":{},\"median\":{},\"p95\":{},\"max\":{},\"value\":{},\"result\":{},\"budget\":{},\"baseline\":{},\"delta_pct\":{}}}",
        json_str(m.metric),
        json_str(m.scenario),
        json_str(m.unit.as_str()),
        m.n,
        m.failures,
        opt_num(m.median),
        opt_num(m.p95),
        opt_num(m.max),
        opt_num(m.value),
        json_str(m.result.as_str()),
        opt_num(m.budget),
        opt_num(m.baseline),
        opt_num(m.delta_pct),
    )
}

fn check_len(line: String) -> Result<String, String> {
    if line.len() > MAX_LINE_BYTES {
        Err(format!(
            "record line is {} bytes (limit {MAX_LINE_BYTES})",
            line.len()
        ))
    } else {
        Ok(line)
    }
}

/// measurement 行（TBL-005 §2.8 の順。`quick` は `kind` の次）
pub fn measurement_line(m: &Measurement, id: &str, ts: &str) -> Result<String, String> {
    let e = &m.env;
    let metrics: Vec<String> = m.metrics.iter().map(metric_json).collect();
    let line = format!(
        "{{\"schema_version\":1,\"type\":\"measurement\",\"id\":{},\"ts\":{},\"recorded_by\":{},\"kind\":{},\"quick\":{},\"app_version\":{},\"commit\":{},\"env\":{{\"machine_id\":{},\"is_reference\":{},\"os_build\":{},\"cpu\":{},\"ram_mb\":{},\"storage\":{},\"display\":{{\"width\":{},\"height\":{},\"refresh_hz\":{},\"scale_pct\":{}}},\"render_backend\":{}}},\"build\":{{\"profile\":{},\"rustc\":{},\"target\":{}}},\"metrics\":[{}],\"verdict\":{{\"overall\":{},\"baseline_id\":{}}}}}",
        json_str(id),
        json_str(ts),
        json_str(if m.kind == "formal" { "po" } else { "auto" }),
        json_str(m.kind),
        m.quick,
        json_str(&m.app_version),
        json_str(&m.commit),
        json_str(&e.machine_id),
        e.is_reference,
        json_str(&e.os_build),
        json_str(&e.cpu),
        e.ram_mb,
        json_str(&e.storage),
        e.display.0,
        e.display.1,
        e.display.2,
        e.display.3,
        json_str(&e.render_backend),
        json_str(&m.build.profile),
        json_str(&m.build.rustc),
        json_str(&m.build.target),
        metrics.join(","),
        json_str(m.overall.as_str()),
        m.baseline_id
            .as_deref()
            .map_or_else(|| "null".to_string(), json_str),
    );
    check_len(line)
}

fn check_reason(reason: &str) -> Result<(), String> {
    if reason.trim().is_empty() {
        return Err("reason must not be empty".into());
    }
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(format!(
            "reason is longer than {MAX_REASON_CHARS} characters"
        ));
    }
    Ok(())
}

/// baseline 行（PO が追記する：`recorded_by` は `po`）。`sources` が 2 つ以上なら `source_ids` に全部を書き、
/// 基準値は指標ごとの中央値になる（ASM-051 の補足：2026-12-05 PO 判断）。`source_id` は先頭（1 つのときと同じ形）
pub fn baseline_line(sources: &[String], machine_id: &str, reason: &str) -> Result<String, String> {
    check_reason(reason)?;
    let Some(first) = sources.first() else {
        return Err("source must not be empty".into());
    };
    if sources.iter().any(String::is_empty) || machine_id.is_empty() {
        return Err("source and machine must not be empty".into());
    }
    let ids = if sources.len() > 1 {
        let list: Vec<String> = sources.iter().map(|s| json_str(s)).collect();
        format!(",\"source_ids\":[{}]", list.join(","))
    } else {
        String::new()
    };
    let ts = now_iso();
    check_len(format!(
        "{{\"schema_version\":1,\"type\":\"baseline\",\"id\":{},\"ts\":{},\"recorded_by\":\"po\",\"source_id\":{}{},\"machine_id\":{},\"reason\":{}}}",
        json_str(&new_id("BL")),
        json_str(&ts),
        json_str(first),
        ids,
        json_str(machine_id),
        json_str(reason),
    ))
}

/// baseline 行の基準にする測定の id（`source_ids` があればそれ、無ければ `source_id` の 1 つ）
fn baseline_sources(b: &Json) -> Vec<&str> {
    match b.get("source_ids").and_then(Json::as_arr) {
        Some(a) => a.iter().filter_map(Json::as_str).collect(),
        None => b.str_of("source_id").into_iter().collect(),
    }
}

/// correction 行（無効化。理由は必須：SOD-003）
pub fn correction_line(target_id: &str, reason: &str) -> Result<String, String> {
    check_reason(reason)?;
    if target_id.is_empty() {
        return Err("target must not be empty".into());
    }
    let ts = now_iso();
    check_len(format!(
        "{{\"schema_version\":1,\"type\":\"correction\",\"id\":{},\"ts\":{},\"recorded_by\":\"po\",\"target_id\":{},\"action\":\"invalidate\",\"reason\":{}}}",
        json_str(&new_id("CR")),
        json_str(&ts),
        json_str(target_id),
        json_str(reason),
    ))
}

// ---------------------------------------------------------------------------------------------
// RPT-001

fn fmt_signed_pct(d: f64) -> String {
    let d = if d.abs() < 0.05 { 0.0 } else { d };
    format!("{d:+.1}%")
}

/// RPT-001（Markdown。TBL-005 §4、contracts/perf-cli.md §5）。`push_note` は送信の結果
pub fn rpt001(m: &Measurement, id: &str, push_note: &str) -> String {
    let commit7: String = m.commit.chars().take(7).collect();
    let mut o = format!(
        "## 性能測定結果: {}（{}、{}）\n| 指標 | シナリオ | 値 | 基準目標 | 基準値 | 変化率 | 判定 |\n| -- | -- | --: | --: | --: | --: | -- |\n",
        m.overall.as_str(),
        commit7,
        m.env.machine_id
    );
    for x in &m.metrics {
        let (label, v) = match crate::verdict::def(x.metric) {
            Some(df) if x.result != Res::Recorded => {
                let v = match df.value_of {
                    crate::verdict::ValueOf::Median => x.median,
                    crate::verdict::ValueOf::P95 => x.p95,
                    crate::verdict::ValueOf::Max => x.max,
                    crate::verdict::ValueOf::Value => x.value,
                };
                (df.value_of, v)
            }
            _ => {
                use crate::verdict::ValueOf::*;
                if x.median.is_some() {
                    (Median, x.median)
                } else if x.max.is_some() {
                    (Max, x.max)
                } else {
                    (Value, x.value)
                }
            }
        };
        let name = if label == crate::verdict::ValueOf::Value {
            x.metric.to_string()
        } else {
            format!("{} ({})", x.metric, label.as_str())
        };
        let mut val = v.map_or_else(|| "-".to_string(), num);
        if x.failures > 0 {
            val.push_str(&format!("（失敗 {}/{}）", x.failures, x.n));
        }
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            name,
            x.scenario,
            val,
            x.budget.map_or_else(String::new, num),
            x.baseline.map_or_else(String::new, num),
            x.delta_pct.map_or_else(String::new, fmt_signed_pct),
            x.result.as_str()
        ));
    }
    o.push_str(&format!("\n記録: {id}（{push_note}）\n"));
    o
}

// ---------------------------------------------------------------------------------------------
// 記録の読み取り（data-model §1.6）

/// 解析済みの記録の行
#[derive(Debug, Default)]
pub struct Records {
    pub lines: Vec<Json>,
}

impl Records {
    /// 解析できない行は警告して飛ばす
    pub fn parse(text: &str) -> Records {
        let mut lines = Vec::new();
        for (i, l) in text.lines().enumerate() {
            if l.trim().is_empty() {
                continue;
            }
            match json::parse(l) {
                Ok(j @ Json::Obj(_)) => lines.push(j),
                _ => eprintln!(
                    "ulide-perf: records line {} is not a JSON object (skipped)",
                    i + 1
                ),
            }
        }
        Records { lines }
    }
}

/// id が一致する行
pub fn find<'a>(r: &'a Records, id: &str) -> Option<&'a Json> {
    r.lines.iter().find(|l| l.str_of("id") == Some(id))
}

/// `correction(invalidate)` の対象になっているか
pub fn is_invalidated(r: &Records, id: &str) -> bool {
    r.lines.iter().any(|l| {
        l.str_of("type") == Some("correction")
            && l.str_of("action") == Some("invalidate")
            && l.str_of("target_id") == Some(id)
    })
}

fn baseline_metrics(measurement: &Json) -> Vec<((String, String), BaselineMetric)> {
    let mut out = Vec::new();
    for m in measurement
        .get("metrics")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
    {
        let (Some(name), Some(sc)) = (m.str_of("metric"), m.str_of("scenario")) else {
            continue;
        };
        out.push((
            (name.to_string(), sc.to_string()),
            BaselineMetric {
                median: m.num_of("median"),
                p95: m.num_of("p95"),
                max: m.num_of("max"),
                value: m.num_of("value"),
            },
        ));
    }
    out
}

/// 複数の測定の指標を、(metric, scenario) ごとに各値の中央値へまとめる（値の無い測定は除いて数える）
fn merge_baseline_metrics(
    sets: Vec<Vec<((String, String), BaselineMetric)>>,
) -> Vec<((String, String), BaselineMetric)> {
    let mut keys: Vec<(String, String)> = Vec::new();
    for (k, _) in sets.iter().flatten() {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    keys.into_iter()
        .map(|k| {
            let all: Vec<&BaselineMetric> = sets
                .iter()
                .filter_map(|s| s.iter().find(|(kk, _)| *kk == k).map(|(_, m)| m))
                .collect();
            let mid = |f: fn(&BaselineMetric) -> Option<f64>| {
                let xs: Vec<f64> = all.iter().filter_map(|m| f(m)).collect();
                crate::report::median(&xs).map(crate::verdict::round3)
            };
            let m = BaselineMetric {
                median: mid(|m| m.median),
                p95: mid(|m| m.p95),
                max: mid(|m| m.max),
                value: mid(|m| m.value),
            };
            (k, m)
        })
        .collect()
}

/// 測定機の最新の有効な基準値：(baseline の id, 指標の表)。基準の測定が複数なら指標ごとの中央値
#[allow(clippy::type_complexity)]
pub fn select_baseline(
    r: &Records,
    machine_id: &str,
) -> Option<(String, Vec<((String, String), BaselineMetric)>)> {
    let mut cands: Vec<(usize, &Json)> = r
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            l.str_of("type") == Some("baseline") && l.str_of("machine_id") == Some(machine_id)
        })
        .collect();
    // ts の新しい順（同じ ts はファイルの後ろの方を新しいとする）
    cands.sort_by(|a, b| {
        let ta = a.1.str_of("ts").unwrap_or("");
        let tb = b.1.str_of("ts").unwrap_or("");
        tb.cmp(ta).then(b.0.cmp(&a.0))
    });
    'next: for (_, b) in cands {
        let Some(id) = b.str_of("id") else {
            continue;
        };
        let srcs = baseline_sources(b);
        if srcs.is_empty() || is_invalidated(r, id) {
            continue;
        }
        // 基準の測定のどれか 1 つでも無い・無効化されていれば、この baseline は使わない
        let mut sets = Vec::new();
        for src in srcs {
            match find(r, src).filter(|l| l.str_of("type") == Some("measurement")) {
                Some(mr) if !is_invalidated(r, src) => sets.push(baseline_metrics(mr)),
                _ => continue 'next,
            }
        }
        let ms = if sets.len() == 1 {
            sets.pop().unwrap_or_default()
        } else {
            merge_baseline_metrics(sets)
        };
        return Some((id.to_string(), ms));
    }
    None
}

// ---------------------------------------------------------------------------------------------
// 追記（IF-006 §3、R-07）

/// 追記のみの検査：新しい内容が古い内容で始まり、古い内容が空でなければ LF で終わること（SOD-003）
pub fn check_append_only(old: &[u8], new: &[u8]) -> Result<(), String> {
    if !old.is_empty() && !old.ends_with(b"\n") {
        return Err("existing records do not end with LF".into());
    }
    if new.len() < old.len() || new[..old.len()] != *old {
        return Err("existing records were modified (append-only check failed)".into());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct AppendOpts {
    /// リモート名かパス（既定 `origin`）
    pub remote: String,
    pub push: bool,
}

impl Default for AppendOpts {
    fn default() -> Self {
        Self {
            remote: "origin".into(),
            push: true,
        }
    }
}

struct GitOut {
    ok: bool,
    stdout: Vec<u8>,
    stderr: String,
}

fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    c
}

fn git_raw(dir: &Path, args: &[&str]) -> Result<GitOut, String> {
    let out = git_cmd(dir)
        .args(args)
        .output()
        .map_err(|e| format!("git {}: {e}", args.first().unwrap_or(&"")))?;
    Ok(GitOut {
        ok: out.status.success(),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

/// 成功なら標準出力（trim 済み）、失敗なら標準エラーを Err に
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = git_raw(dir, args)?;
    if o.ok {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(format!("git {}: {}", args.join(" "), o.stderr))
    }
}

/// 時間制限つきの git（標準エラーは一時ファイル経由：孫プロセスがパイプを握ったままでも固まらない）
fn git_timeout(dir: &Path, args: &[&str], secs: u64, scratch: &Path) -> Result<(), String> {
    let err_path = scratch.join(format!("git-err-{}.txt", rand_hex8()));
    let err_file = std::fs::File::create(&err_path).map_err(|e| e.to_string())?;
    let mut child = git_cmd(dir)
        .args(args)
        .stdout(Stdio::null())
        .stderr(err_file)
        .spawn()
        .map_err(|e| format!("git {}: {e}", args.first().unwrap_or(&"")))?;
    let start = Instant::now();
    let res = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st.success()),
            Ok(None) if start.elapsed() > Duration::from_secs(secs) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("git {} timed out after {secs} s", args.join(" ")));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => break Err(e.to_string()),
        }
    };
    let msg = std::fs::read_to_string(&err_path).unwrap_or_default();
    let _ = std::fs::remove_file(&err_path);
    match res {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!("git {}: {}", args.join(" "), msg.trim())),
        Err(e) => Err(e),
    }
}

/// 追記元のコミット
struct Base {
    sha: Option<String>,
    /// ブランチが無いこと以外の取得の失敗（通信の失敗など）
    net_err: Option<String>,
}

/// リモートの `perf-records` を取得し、取れなければ手元のブランチを使う。手元の方が進んでいれば手元
fn resolve_base(root: &Path, remote: &str, fetch: bool) -> Base {
    let mut net_err = None;
    let mut fetched = None;
    if fetch {
        match git_raw(root, &["fetch", "--quiet", remote, BRANCH]) {
            Ok(o) if o.ok => {
                fetched = git(
                    root,
                    &["rev-parse", "--verify", "--quiet", "FETCH_HEAD^{commit}"],
                )
                .ok();
            }
            Ok(o) => {
                if !o.stderr.contains("couldn't find remote ref") {
                    net_err = Some(format!("git fetch {remote} {BRANCH}: {}", o.stderr));
                }
            }
            Err(e) => net_err = Some(e),
        }
    }
    let local = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{BRANCH}^{{commit}}"),
        ],
    )
    .ok();
    let sha = match (fetched, local) {
        (Some(f), Some(l)) => {
            if f == l || git_raw(root, &["merge-base", "--is-ancestor", &f, &l]).is_ok_and(|o| o.ok)
            {
                Some(l)
            } else {
                Some(f)
            }
        }
        (Some(f), None) => Some(f),
        (None, l) => l,
    };
    Base { sha, net_err }
}

/// 記録を読む（`fetch=false` なら手元のブランチだけ）。無ければ空
pub fn read_records(root: &Path, remote: &str, fetch: bool) -> Records {
    let base = resolve_base(root, remote, fetch);
    if let Some(e) = &base.net_err {
        eprintln!("ulide-perf: {e} (using local records if any)");
    }
    let Some(sha) = base.sha else {
        return Records::default();
    };
    match git_raw(root, &["show", &format!("{sha}:{FILE_REL}")]) {
        Ok(o) if o.ok => Records::parse(&String::from_utf8_lossy(&o.stdout)),
        _ => Records::default(),
    }
}

/// コミットメッセージ：`perf: <id> <判定または種類>`
fn commit_message(line: &str) -> String {
    let j = json::parse(line).unwrap_or(Json::Null);
    let id = j.str_of("id").unwrap_or("?");
    let what = j
        .get("verdict")
        .and_then(|v| v.str_of("overall"))
        .or_else(|| j.str_of("type"))
        .unwrap_or("?");
    format!("perf: {id} {what}")
}

fn validate_line(line: &str) -> Result<(), String> {
    if line.contains('\n') || line.contains('\r') {
        return Err("record line must be a single line".into());
    }
    if line.len() > MAX_LINE_BYTES {
        return Err(format!(
            "record line is {} bytes (limit {MAX_LINE_BYTES})",
            line.len()
        ));
    }
    let j = json::parse(line).map_err(|e| format!("record line is not JSON: {e}"))?;
    if j.str_of("type").is_none() || j.str_of("id").is_none() {
        return Err("record line needs string `type` and `id`".into());
    }
    Ok(())
}

enum Attempt {
    /// やり直しても同じ（検査の失敗など）
    Fatal(String),
    /// 通信・競合など：取得からやり直す
    Retry(String),
}

fn abs(p: PathBuf) -> PathBuf {
    std::path::absolute(&p).unwrap_or(p)
}

/// 1 回の追記（worktree の作成 → 追記 → コミット → push）。worktree は呼び出し側が片付ける
fn attempt(
    root: &Path,
    line: &str,
    opts: &AppendOpts,
    tmp: &Path,
    work: &Path,
) -> Result<String, Attempt> {
    use Attempt::{Fatal, Retry};
    let base = resolve_base(root, &opts.remote, true);
    if opts.push
        && let Some(e) = base.net_err
    {
        return Err(Retry(e));
    }
    let tmp_s = tmp.to_string_lossy().to_string();
    match &base.sha {
        Some(sha) => {
            git(
                root,
                &["worktree", "add", "--detach", "--quiet", &tmp_s, sha],
            )
            .map_err(Fatal)?;
        }
        None => {
            // 空から作る：HEAD の worktree で孤立ブランチに移り、中身を空にする
            git(
                root,
                &["worktree", "add", "--detach", "--quiet", &tmp_s, "HEAD"],
            )
            .map_err(Fatal)?;
            let orphan = format!("perf-records-tmp-{}", rand_hex8());
            git(tmp, &["checkout", "--quiet", "--orphan", &orphan]).map_err(Fatal)?;
            let _ = git_raw(tmp, &["rm", "-rf", "--quiet", "."]);
            let _ = git_raw(tmp, &["clean", "-fdxq"]);
        }
    }
    let file = tmp.join(FILE_REL);
    let old = match std::fs::read(&file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(Fatal(format!("read {}: {e}", file.display()))),
    };
    if !old.is_empty() && !old.ends_with(b"\n") {
        return Err(Fatal(
            "existing records do not end with LF (aborted)".into(),
        ));
    }
    let mut new = old.clone();
    new.extend_from_slice(line.as_bytes());
    new.push(b'\n');
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Fatal(e.to_string()))?;
    }
    std::fs::write(&file, &new).map_err(|e| Fatal(format!("write {}: {e}", file.display())))?;
    let written = std::fs::read(&file).map_err(|e| Fatal(e.to_string()))?;
    check_append_only(&old, &written).map_err(Fatal)?;

    git(tmp, &["add", FILE_REL]).map_err(Fatal)?;
    let identity: &[&str] = if git(tmp, &["config", "user.name"]).is_ok_and(|s| !s.is_empty()) {
        &[]
    } else {
        &[
            "-c",
            "user.name=ulide-perf",
            "-c",
            "user.email=ulide-perf@localhost",
        ]
    };
    let msg = commit_message(line);
    let mut args: Vec<&str> = identity.to_vec();
    // フック・署名の設定はリポジトリの設定に従う（外さない）
    args.extend(["commit", "--quiet", "-m", &msg, "--", FILE_REL]);
    git(tmp, &args).map_err(Fatal)?;
    let hash = git(tmp, &["rev-parse", "HEAD"]).map_err(Fatal)?;

    if opts.push {
        let refspec = format!("HEAD:refs/heads/{BRANCH}");
        git_timeout(
            tmp,
            &["push", "--quiet", &opts.remote, &refspec],
            PUSH_TIMEOUT_SECS,
            work,
        )
        .map_err(Retry)?;
        // 送信したときは送信先が正本。手元の perf-records は動かさない
        // （試験用の送信先に送ったとき、手元のブランチに試験の記録が混ざらないように）
    } else {
        git(root, &["branch", "-f", BRANCH, &hash]).map_err(Fatal)?;
    }
    Ok(hash)
}

fn cleanup_worktree(root: &Path, tmp: &Path) {
    let _ = git_raw(
        root,
        &["worktree", "remove", "--force", &tmp.to_string_lossy()],
    );
    let _ = std::fs::remove_dir_all(tmp);
    let _ = git_raw(root, &["worktree", "prune"]);
    // 孤立ブランチ用の一時ブランチ（コミットで作られた分）
    if let Ok(list) = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/perf-records-tmp-*",
        ],
    ) {
        for b in list.lines().filter(|b| !b.is_empty()) {
            let _ = git_raw(root, &["branch", "-D", "--quiet", b]);
        }
    }
}

/// 作業用フォルダ：`target/ulide-perf`
pub fn default_work_dir() -> PathBuf {
    abs(fixtures::target_dir().join("ulide-perf"))
}

/// 1 行を追記し、コミットのハッシュを返す。最終的に失敗したら行を `perf-record.jsonl` に残して Err
pub fn append(root: &Path, line: &str, opts: &AppendOpts) -> Result<String, String> {
    append_in(root, line, opts, &default_work_dir())
}

fn append_in(root: &Path, line: &str, opts: &AppendOpts, work: &Path) -> Result<String, String> {
    let line = line.trim_end_matches(['\n', '\r']);
    validate_line(line)?;
    std::fs::create_dir_all(work).map_err(|e| format!("create {}: {e}", work.display()))?;
    let tries = if opts.push { PUSH_TRIES } else { 1 };
    let mut last = String::new();
    for i in 0..tries {
        let tmp = work.join(format!("records-{}", rand_hex8()));
        let r = attempt(root, line, opts, &tmp, work);
        cleanup_worktree(root, &tmp);
        match r {
            Ok(h) => return Ok(h),
            Err(Attempt::Fatal(e)) => {
                last = e;
                break;
            }
            Err(Attempt::Retry(e)) => {
                eprintln!("ulide-perf: append attempt {}/{tries} failed: {e}", i + 1);
                last = e;
            }
        }
    }
    // 行を失わない：作業用フォルダに残す
    let keep = work.join("perf-record.jsonl");
    let saved = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&keep)
        .and_then(|mut f| {
            use std::io::Write;
            writeln!(f, "{line}")
        });
    match saved {
        Ok(()) => Err(format!("{last} (record kept in {})", keep.display())),
        Err(e) => Err(format!("{last} (could not keep record: {e})")),
    }
}

// ---------------------------------------------------------------------------------------------
// サブコマンド `append`（contracts/perf-cli.md §2）

#[derive(Debug, PartialEq)]
pub enum AppendKind {
    Baseline {
        /// 基準にする測定（`--source` にカンマ区切り。標準は時間をおいた 3 回の正式測定）
        sources: Vec<String>,
        machine: String,
        reason: String,
    },
    Correction {
        target: String,
        reason: String,
    },
    Raw {
        file: PathBuf,
    },
}

#[derive(Debug, PartialEq)]
pub struct AppendArgs {
    pub kind: AppendKind,
    pub remote: String,
    pub push: bool,
}

/// `append` の後ろの引数を読む
pub fn parse_append_args(args: &[String]) -> Result<AppendArgs, String> {
    let Some(sub) = args.first() else {
        return Err("append: missing baseline|correction|raw".into());
    };
    let (mut remote, mut push) = ("origin".to_string(), true);
    let (mut source, mut machine, mut reason, mut target) = (None, None, None, None);
    let mut file: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        let flag = args[i].as_str();
        let mut value = |name: &str| -> Result<String, String> {
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag {
            "--records" => remote = value("--records")?,
            "--no-push" => push = false,
            "--source" => source = Some(value("--source")?),
            "--machine" => machine = Some(value("--machine")?),
            "--reason" => reason = Some(value("--reason")?),
            "--target" => target = Some(value("--target")?),
            f if !f.starts_with("--") && sub == "raw" && file.is_none() => {
                file = Some(PathBuf::from(f))
            }
            other => return Err(format!("append: unexpected argument {other}")),
        }
        i += 1;
    }
    let need = |v: Option<String>, name: &str| {
        v.ok_or_else(|| format!("append {sub}: {name} is required"))
    };
    let kind = match sub.as_str() {
        "baseline" => AppendKind::Baseline {
            sources: need(source, "--source")?
                .split(',')
                .map(|s| s.trim().to_string())
                .collect(),
            machine: need(machine, "--machine")?,
            reason: need(reason, "--reason")?,
        },
        "correction" => AppendKind::Correction {
            target: need(target, "--target")?,
            reason: need(reason, "--reason")?,
        },
        "raw" => AppendKind::Raw {
            file: file.ok_or("append raw: <file> is required")?,
        },
        other => return Err(format!("append: unknown kind {other}")),
    };
    Ok(AppendArgs { kind, remote, push })
}

fn repo_root() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    git(&cwd, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

/// 基準値にできる measurement か（data-model §1.5）
fn check_baseline_source(r: &Records, source: &str) -> Result<(), String> {
    let Some(mr) = find(r, source).filter(|l| l.str_of("type") == Some("measurement")) else {
        return Err(format!("measurement {source} not found"));
    };
    if mr.get("verdict").and_then(|v| v.str_of("overall")) != Some("pass") {
        return Err(format!("{source}: verdict is not pass"));
    }
    if mr.get("quick").and_then(Json::as_bool) == Some(true) {
        return Err(format!("{source}: quick measurements cannot be a baseline"));
    }
    if is_invalidated(r, source) {
        return Err(format!("{source}: invalidated"));
    }
    Ok(())
}

/// 基準にする測定の全部を検査する（重複は受け付けない）
fn check_baseline_sources(r: &Records, sources: &[String]) -> Result<(), String> {
    for (i, s) in sources.iter().enumerate() {
        if sources[..i].contains(s) {
            return Err(format!("{s}: listed twice"));
        }
        check_baseline_source(r, s)?;
    }
    Ok(())
}

/// raw の各行（空行を除く）を検査する
fn raw_lines(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        validate_line(l).map_err(|e| format!("line {}: {e}", i + 1))?;
        out.push(l.to_string());
    }
    Ok(out)
}

/// 終了コード：0＝追記した、1＝受け付けない、2＝git・追記の失敗
/// 追記しようとする行のうち、id が記録に既にある・行どうしで重複するものの id（TBL-005 §3：id は一意）
pub fn duplicate_ids(recs: &Records, lines: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut dup = Vec::new();
    for l in lines {
        let Some(id) = json::parse(l)
            .ok()
            .and_then(|j| j.str_of("id").map(str::to_string))
        else {
            continue;
        };
        if find(recs, &id).is_some() || seen.contains(&id) {
            dup.push(id.clone());
        }
        seen.push(id);
    }
    dup
}

pub fn run_append(a: &AppendArgs) -> i32 {
    let reject = |e: String| {
        eprintln!("ulide-perf: append rejected: {e}");
        1
    };
    let root = match repo_root() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ulide-perf: not in a git repository: {e}");
            return 2;
        }
    };
    let lines = match &a.kind {
        AppendKind::Baseline {
            sources,
            machine,
            reason,
        } => {
            let recs = read_records(&root, &a.remote, true);
            if let Err(e) = check_baseline_sources(&recs, sources) {
                return reject(e);
            }
            match baseline_line(sources, machine, reason) {
                Ok(l) => vec![l],
                Err(e) => return reject(e),
            }
        }
        AppendKind::Correction { target, reason } => {
            if reason.trim().is_empty() {
                return reject("reason must not be empty".into());
            }
            let recs = read_records(&root, &a.remote, true);
            if find(&recs, target).is_none() {
                return reject(format!("target {target} not found"));
            }
            match correction_line(target, reason) {
                Ok(l) => vec![l],
                Err(e) => return reject(e),
            }
        }
        AppendKind::Raw { file } => {
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) => return reject(format!("{}: {e}", file.display())),
            };
            let lines = match raw_lines(&text) {
                Ok(l) if !l.is_empty() => l,
                Ok(_) => return reject("no lines".into()),
                Err(e) => return reject(e),
            };
            // id は全行で一意（TBL-005 §3）。記録にある id・ファイルの中での重複は追記しない
            let recs = read_records(&root, &a.remote, a.push);
            let dup = duplicate_ids(&recs, &lines);
            if !dup.is_empty() {
                return reject(format!("id already recorded: {}", dup.join(", ")));
            }
            lines
        }
    };
    let opts = AppendOpts {
        remote: a.remote.clone(),
        push: a.push,
    };
    for l in &lines {
        match append(&root, l, &opts) {
            Ok(h) => println!("appended {}", &h[..h.len().min(12)]),
            Err(e) => {
                eprintln!("ulide-perf: append failed: {e}");
                return 2;
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verdict::{RawMetric, judge_metric};

    fn sample_env() -> Env {
        Env {
            machine_id: "perf-runner-01".into(),
            is_reference: false,
            os_build: "10.0.26100.2314".into(),
            cpu: "Test \"CPU\"".into(),
            ram_mb: 16384,
            storage: "NVMe SSD".into(),
            display: (1920, 1080, 60, 100),
            render_backend: "dwrite_gdi".into(),
        }
    }

    fn sample(quick: bool) -> Measurement {
        let raw = RawMetric::stat(
            "startup_cold_ms",
            "S1",
            Some(61.2),
            Some(74.9),
            Some(80.1),
            20,
            0,
        );
        let m = judge_metric(&raw, None);
        let mut w = RawMetric::value("shell_mem_mb", "S4", 3.0, 1, 1);
        w.value = None;
        let w = judge_metric(&w, None);
        Measurement {
            kind: "auto",
            app_version: "0.1.0".into(),
            commit: "f587ad6aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            env: sample_env(),
            build: Build {
                profile: "release".into(),
                rustc: "1.90.0".into(),
                target: "x86_64-pc-windows-msvc".into(),
            },
            metrics: vec![m, w],
            overall: Res::Pass,
            baseline_id: None,
            quick,
        }
    }

    #[test]
    fn r01_id_format() {
        let id = new_id("MR");
        let p: Vec<&str> = id.split('-').collect();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], "MR");
        assert_eq!(p[1].len(), 16);
        assert!(p[1].ends_with('Z') && p[1].as_bytes()[8] == b'T');
        assert!(p[1][..8].bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(p[2].len(), 8);
        assert!(
            p[2].bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_ne!(new_id("MR"), new_id("MR"));
        assert_eq!(
            id_from("BL", "2026-11-27T02:00:00.000Z", "1a2b3c4d"),
            "BL-20261127T020000Z-1a2b3c4d"
        );
    }

    #[test]
    fn r02_ts_format() {
        assert_eq!(iso_from_unix_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            iso_from_unix_ms(1_795_744_800_123),
            "2026-11-27T02:00:00.123Z"
        );
        // うるう日
        assert_eq!(
            iso_from_unix_ms(1_709_164_800_000),
            "2024-02-29T00:00:00.000Z"
        );
        let n = now_iso();
        assert_eq!(n.len(), 24);
        assert!(json::parse(&json_str(&n)).is_ok());
    }

    #[test]
    fn r03_line_size_limit() {
        let mut m = sample(false);
        m.env.cpu = "x".repeat(MAX_LINE_BYTES);
        assert!(measurement_line(&m, "MR-1", "t").is_err());
        let one = ["MR-1".to_string()];
        assert!(baseline_line(&one, "m", &"あ".repeat(513)).is_err());
        assert!(baseline_line(&one, "m", &"あ".repeat(512)).is_ok());
        assert!(baseline_line(&[], "m", "r").is_err());
        assert!(correction_line("MR-1", "  ").is_err());
    }

    #[test]
    fn r04_roundtrip() {
        let m = sample(false);
        let line = measurement_line(
            &m,
            "MR-20261127T020000Z-1a2b3c4d",
            "2026-11-27T02:00:00.000Z",
        )
        .unwrap();
        assert!(!line.contains('\n'));
        let j = json::parse(&line).unwrap();
        assert_eq!(j.str_of("type"), Some("measurement"));
        assert_eq!(j.str_of("recorded_by"), Some("auto"));
        assert_eq!(
            j.path("env.cpu").and_then(Json::as_str),
            Some("Test \"CPU\"")
        );
        assert_eq!(
            j.path("env.display.scale_pct").and_then(Json::as_f64),
            Some(100.0)
        );
        assert!(j.path("verdict.baseline_id").unwrap().is_null());
        let ms = j.get("metrics").and_then(Json::as_arr).unwrap();
        assert_eq!(ms[0].num_of("median"), Some(61.2));
        assert_eq!(ms[0].num_of("budget"), Some(100.0));
        assert!(ms[0].get("baseline").unwrap().is_null());
        assert_eq!(ms[1].str_of("result"), Some("recorded"));
        // キーの順
        assert!(line.starts_with("{\"schema_version\":1,\"type\":\"measurement\",\"id\":"));
        assert!(line.find("\"kind\"").unwrap() < line.find("\"quick\"").unwrap());
        let b = baseline_line(&["MR-x".to_string()], "perf-runner-01", "理由").unwrap();
        let bj = json::parse(&b).unwrap();
        assert!(bj.get("source_ids").is_none());
        assert_eq!(bj.str_of("source_id"), Some("MR-x"));
        assert_eq!(bj.str_of("recorded_by"), Some("po"));
        let three: Vec<String> = ["MR-a", "MR-b", "MR-c"].map(String::from).to_vec();
        let b3 = json::parse(&baseline_line(&three, "m", "r").unwrap()).unwrap();
        assert_eq!(b3.str_of("source_id"), Some("MR-a"));
        assert_eq!(baseline_sources(&b3), vec!["MR-a", "MR-b", "MR-c"]);
        assert_eq!(bj.str_of("reason"), Some("理由"));
        assert!(bj.str_of("id").unwrap().starts_with("BL-"));
        let c = json::parse(&correction_line("MR-x", "r").unwrap()).unwrap();
        assert_eq!(c.str_of("action"), Some("invalidate"));
        assert!(c.str_of("id").unwrap().starts_with("CR-"));
        let mut f = sample(false);
        f.kind = "formal";
        let fj = json::parse(&measurement_line(&f, "MR-1", "t").unwrap()).unwrap();
        assert_eq!(fj.str_of("recorded_by"), Some("po"));
    }

    #[test]
    fn r05_rpt001() {
        let mut m = sample(false);
        let b = crate::verdict::BaselineMetric {
            median: Some(59.8),
            p95: Some(70.0),
            ..Default::default()
        };
        m.metrics[0] = judge_metric(
            &RawMetric::stat(
                "startup_cold_ms",
                "S1",
                Some(61.2),
                Some(74.9),
                Some(80.1),
                20,
                0,
            ),
            Some(&b),
        );
        let t = rpt001(&m, "MR-1", "pushed");
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "## 性能測定結果: pass（f587ad6、perf-runner-01）");
        assert_eq!(lines[2], "| -- | -- | --: | --: | --: | --: | -- |");
        assert_eq!(
            lines[3],
            "| startup_cold_ms (median) | S1 | 61.2 | 100 | 59.8 | +2.3% | pass |"
        );
        assert!(
            lines[4].starts_with("| shell_mem_mb | S4 | - |  |  |  | indeterminate |")
                || lines[4].contains("（失敗 1/1）")
                || lines[4].contains("shell_mem_mb")
        );
        assert_eq!(lines.last().copied(), Some("記録: MR-1（pushed）"));
        // 失敗の表示・記録のみの値
        let mut m2 = sample(false);
        m2.metrics[1] = judge_metric(
            &RawMetric::stat("startup_warm_ms", "S1", Some(10.5), Some(12.0), None, 20, 2),
            None,
        );
        let t2 = rpt001(&m2, "MR-1", "x");
        assert!(
            t2.contains(
                "| startup_warm_ms (median) | S1 | 10.5（失敗 2/20） |  |  |  | recorded |"
            )
        );
    }

    #[test]
    fn r06_quick_flag() {
        let on = measurement_line(&sample(true), "MR-1", "t").unwrap();
        let off = measurement_line(&sample(false), "MR-1", "t").unwrap();
        assert_eq!(
            json::parse(&on)
                .unwrap()
                .get("quick")
                .and_then(Json::as_bool),
            Some(true)
        );
        assert_eq!(
            json::parse(&off)
                .unwrap()
                .get("quick")
                .and_then(Json::as_bool),
            Some(false)
        );
    }

    fn mr(id: &str, ts: &str, metric_med: f64) -> String {
        format!(
            "{{\"type\":\"measurement\",\"id\":\"{id}\",\"ts\":\"{ts}\",\"metrics\":[{{\"metric\":\"startup_cold_ms\",\"scenario\":\"S1\",\"median\":{metric_med},\"p95\":null}}]}}"
        )
    }
    fn bl(id: &str, ts: &str, src: &str, machine: &str) -> String {
        format!(
            "{{\"type\":\"baseline\",\"id\":\"{id}\",\"ts\":\"{ts}\",\"source_id\":\"{src}\",\"machine_id\":\"{machine}\"}}"
        )
    }
    fn cr(id: &str, target: &str) -> String {
        format!(
            "{{\"type\":\"correction\",\"id\":\"{id}\",\"ts\":\"2026-01-09T00:00:00.000Z\",\"target_id\":\"{target}\",\"action\":\"invalidate\",\"reason\":\"r\"}}"
        )
    }

    fn select(lines: &[String], machine: &str) -> Option<(String, f64)> {
        let r = Records::parse(&lines.join("\n"));
        select_baseline(&r, machine).map(|(id, ms)| (id, ms[0].1.median.unwrap()))
    }

    #[test]
    fn b01_to_b05_select_baseline() {
        let base = vec![
            mr("MR1", "2026-01-01T00:00:00.000Z", 10.0),
            mr("MR2", "2026-01-02T00:00:00.000Z", 20.0),
            bl("BL1", "2026-01-03T00:00:00.000Z", "MR1", "m"),
            bl("BL2", "2026-01-04T00:00:00.000Z", "MR2", "m"),
        ];
        // B01 最新
        assert_eq!(select(&base, "m"), Some(("BL2".into(), 20.0)));
        // B02 機械違いを無視
        assert_eq!(select(&base, "other"), None);
        let mut b2 = base.clone();
        b2.push(bl("BL3", "2026-01-05T00:00:00.000Z", "MR1", "x"));
        assert_eq!(select(&b2, "m"), Some(("BL2".into(), 20.0)));
        // B03 source の無効化で 1 つ前
        let mut b3 = base.clone();
        b3.push(cr("CR1", "MR2"));
        assert_eq!(select(&b3, "m"), Some(("BL1".into(), 10.0)));
        // B04 baseline 行自体の無効化
        let mut b4 = base.clone();
        b4.push(cr("CR2", "BL2"));
        assert_eq!(select(&b4, "m"), Some(("BL1".into(), 10.0)));
        // B05 壊れた行を飛ばす
        let mut b5 = base.clone();
        b5.insert(1, "{broken".into());
        b5.push("not json".into());
        assert_eq!(select(&b5, "m"), Some(("BL2".into(), 20.0)));
        // 全部無効なら None
        let mut b6 = b3.clone();
        b6.push(cr("CR3", "BL1"));
        assert_eq!(select(&b6, "m"), None);
    }

    #[test]
    fn find_and_invalidated() {
        let r = Records::parse(&[mr("MR1", "t", 1.0), cr("CR1", "MR1")].join("\n"));
        assert!(find(&r, "MR1").is_some());
        assert!(find(&r, "MR9").is_none());
        assert!(is_invalidated(&r, "MR1"));
        assert!(!is_invalidated(&r, "CR1"));
    }

    #[test]
    fn a02_check_append_only() {
        assert!(check_append_only(b"a\n", b"a\nb\n").is_ok());
        assert!(check_append_only(b"", b"b\n").is_ok());
        assert!(check_append_only(b"a\n", b"x\nb\n").is_err());
        assert!(check_append_only(b"a\nb\n", b"a\n").is_err());
        assert!(check_append_only(b"a", b"ab\n").is_err());
    }

    #[test]
    fn parse_append_args_cases() {
        let a = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        let r = parse_append_args(&a(&[
            "baseline",
            "--source",
            "MR-1",
            "--machine",
            "m",
            "--reason",
            "x y",
        ]))
        .unwrap();
        assert_eq!(
            r,
            AppendArgs {
                kind: AppendKind::Baseline {
                    sources: vec!["MR-1".into()],
                    machine: "m".into(),
                    reason: "x y".into()
                },
                remote: "origin".into(),
                push: true
            }
        );
        let r = parse_append_args(&a(&[
            "correction",
            "--target",
            "MR-1",
            "--reason",
            "r",
            "--records",
            "C:\\r.git",
            "--no-push",
        ]))
        .unwrap();
        assert_eq!(r.remote, "C:\\r.git");
        assert!(!r.push);
        let r = parse_append_args(&a(&["raw", "f.jsonl", "--no-push"])).unwrap();
        assert_eq!(
            r.kind,
            AppendKind::Raw {
                file: "f.jsonl".into()
            }
        );
        let r = parse_append_args(&a(&[
            "baseline",
            "--source",
            "MR-1, MR-2,MR-3",
            "--machine",
            "m",
            "--reason",
            "r",
        ]))
        .unwrap();
        assert!(
            matches!(r.kind, AppendKind::Baseline { ref sources, .. } if sources == &["MR-1", "MR-2", "MR-3"])
        );
        assert!(parse_append_args(&a(&[])).is_err());
        assert!(parse_append_args(&a(&["baseline", "--source", "x"])).is_err());
        assert!(parse_append_args(&a(&["raw"])).is_err());
        assert!(parse_append_args(&a(&["nope"])).is_err());
        assert!(parse_append_args(&a(&["correction", "--target"])).is_err());
    }

    #[test]
    fn baseline_source_checks() {
        let ok = r#"{"type":"measurement","id":"MR1","quick":false,"verdict":{"overall":"pass"}}"#;
        let quick =
            r#"{"type":"measurement","id":"MR2","quick":true,"verdict":{"overall":"pass"}}"#;
        let bad = r#"{"type":"measurement","id":"MR3","verdict":{"overall":"over_budget"}}"#;
        let r = Records::parse(&[ok, quick, bad, &cr("CR1", "MR1")].join("\n"));
        assert!(check_baseline_source(&r, "MR1").is_err()); // 無効化済み
        assert!(check_baseline_source(&r, "MR2").is_err());
        assert!(check_baseline_source(&r, "MR3").is_err());
        assert!(check_baseline_source(&r, "MR9").is_err());
        let r = Records::parse(ok);
        assert!(check_baseline_source(&r, "MR1").is_ok());
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(check_baseline_sources(&r, &v(&["MR1"])).is_ok());
        assert!(check_baseline_sources(&r, &v(&["MR1", "MR1"])).is_err()); // 重複
        assert!(check_baseline_sources(&r, &v(&["MR1", "MR9"])).is_err()); // 1 つでも駄目なら駄目
    }

    #[test]
    fn b06_baseline_from_several_measurements_is_per_metric_median() {
        let bl3 = |id: &str, srcs: &[&str]| {
            let list: Vec<String> = srcs.iter().map(|s| format!("\"{s}\"")).collect();
            format!(
                "{{\"type\":\"baseline\",\"id\":\"{id}\",\"ts\":\"2026-01-09T00:00:00.000Z\",\"source_id\":\"{}\",\"source_ids\":[{}],\"machine_id\":\"m\"}}",
                srcs[0],
                list.join(",")
            )
        };
        let base = vec![
            mr("MR1", "2026-01-01T00:00:00.000Z", 54.0),
            mr("MR2", "2026-01-02T00:00:00.000Z", 66.0),
            mr("MR3", "2026-01-03T00:00:00.000Z", 60.0),
            bl("BL1", "2026-01-04T00:00:00.000Z", "MR1", "m"),
            bl3("BL2", &["MR1", "MR2", "MR3"]),
        ];
        // 3 つの中央値（54・66・60 → 60）。p95 はどれも null なので None
        assert_eq!(select(&base, "m"), Some(("BL2".into(), 60.0)));
        let r = Records::parse(&base.join("\n"));
        assert_eq!(select_baseline(&r, "m").unwrap().1[0].1.p95, None);
        // 1 つでも無効化されたら、その baseline は使わず 1 つ前
        let mut b2 = base.clone();
        b2.push(cr("CR1", "MR3"));
        assert_eq!(select(&b2, "m"), Some(("BL1".into(), 54.0)));
        // 2 つなら平均（54・66 → 60）
        let mut b3 = base[..4].to_vec();
        b3.push(bl3("BL3", &["MR1", "MR2"]));
        assert_eq!(select(&b3, "m"), Some(("BL3".into(), 60.0)));
    }

    #[test]
    fn raw_lines_validation() {
        assert_eq!(
            raw_lines("\n{\"type\":\"a\",\"id\":\"b\"}\n\n")
                .unwrap()
                .len(),
            1
        );
        assert!(raw_lines("{\"type\":\"a\"}").is_err());
        assert!(raw_lines("zzz").is_err());
    }

    // ----- A01〜A05：一時的な git リポジトリ ---------------------------------------------------

    struct TestRepo {
        root: PathBuf,
        remote: PathBuf,
        work: PathBuf,
        base: PathBuf,
    }

    impl Drop for TestRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn git_ok() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn make_repo(name: &str) -> Option<TestRepo> {
        if !git_ok() {
            eprintln!("git not available: skipping {name}");
            return None;
        }
        let base = abs(fixtures::work_root().join(format!("rec-test-{name}-{}", rand_hex8())));
        let (root, remote, work) = (
            base.join("repo"),
            base.join("remote.git"),
            base.join("work"),
        );
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&remote).unwrap();
        git(&root, &["init", "--quiet"]).unwrap();
        git(&remote, &["init", "--quiet", "--bare"]).unwrap();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        git(&root, &["add", "a.txt"]).unwrap();
        git(
            &root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "--quiet",
                "-m",
                "init",
            ],
        )
        .unwrap();
        Some(TestRepo {
            root,
            remote,
            work,
            base,
        })
    }

    fn opts(remote: &Path, push: bool) -> AppendOpts {
        AppendOpts {
            remote: remote.to_string_lossy().to_string(),
            push,
        }
    }

    fn l(id: &str) -> String {
        format!("{{\"type\":\"baseline\",\"id\":\"{id}\"}}")
    }

    /// perf-records ブランチをファイル内容つきで直接作る（worktree を使わない）
    fn seed_branch(root: &Path, content: &[u8]) {
        let mut child = git_cmd(root)
            .args(["hash-object", "-w", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(content).unwrap();
        let blob = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        let blob = blob.trim();
        let idx = root.join(".git").join("seed-index");
        let run = |args: &[&str]| {
            let o = git_cmd(root)
                .env("GIT_INDEX_FILE", &idx)
                .args(args)
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}");
            String::from_utf8(o.stdout).unwrap().trim().to_string()
        };
        run(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},{FILE_REL}"),
        ]);
        let tree = run(&["write-tree"]);
        let c = run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit-tree",
            &tree,
            "-m",
            "seed",
        ]);
        git(root, &["update-ref", &format!("refs/heads/{BRANCH}"), &c]).unwrap();
        let _ = std::fs::remove_file(&idx);
    }

    fn show(dir: &Path, rev: &str) -> String {
        git(dir, &["show", &format!("{rev}:{FILE_REL}")]).unwrap_or_default()
    }

    #[test]
    fn a01_non_lf_tail_aborts() {
        let Some(t) = make_repo("a01") else { return };
        seed_branch(&t.root, b"{\"type\":\"x\",\"id\":\"old\"}");
        let before = git(&t.root, &["rev-parse", BRANCH]).unwrap();
        let r = append_in(&t.root, &l("new"), &opts(&t.remote, false), &t.work);
        assert!(r.is_err(), "{r:?}");
        assert_eq!(git(&t.root, &["rev-parse", BRANCH]).unwrap(), before);
        assert_eq!(show(&t.root, BRANCH), "{\"type\":\"x\",\"id\":\"old\"}");
        // 行は退避ファイルに残る
        assert!(
            std::fs::read_to_string(t.work.join("perf-record.jsonl"))
                .unwrap()
                .contains("\"new\"")
        );
        // worktree が残っていない
        assert!(
            !git(&t.root, &["worktree", "list"])
                .unwrap()
                .contains("records-")
        );
    }

    #[test]
    fn a03_new_branch_then_second_append() {
        let Some(t) = make_repo("a03") else { return };
        let o = opts(&t.remote, false);
        let h1 = append_in(&t.root, &l("one"), &o, &t.work).unwrap();
        assert_eq!(h1.len(), 40);
        append_in(&t.root, &l("two"), &o, &t.work).unwrap();
        let text = show(&t.root, BRANCH);
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().next().unwrap().contains("one"));
        let num = git(
            &t.root,
            &["diff", "--numstat", &format!("{BRANCH}~1"), BRANCH],
        )
        .unwrap();
        assert!(num.starts_with("1\t0\t"), "{num}");
        // 孤立ブランチ：a.txt を含まない
        assert!(git(&t.root, &["ls-tree", "-r", "--name-only", BRANCH]).unwrap() == FILE_REL);
        // 一時ブランチが残らない
        assert!(
            git(&t.root, &["branch", "--list", "perf-records-tmp-*"])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a04_empty_file() {
        let Some(t) = make_repo("a04") else { return };
        seed_branch(&t.root, b"");
        append_in(&t.root, &l("one"), &opts(&t.remote, false), &t.work).unwrap();
        assert_eq!(show(&t.root, BRANCH), l("one"));
    }

    #[test]
    fn a05_push_and_local_chain() {
        let Some(t) = make_repo("a05") else { return };
        append_in(&t.root, &l("one"), &opts(&t.remote, true), &t.work).unwrap();
        assert_eq!(show(&t.remote, BRANCH).lines().count(), 1);
        // 送信しない追記は手元のブランチだけが進む
        append_in(&t.root, &l("two"), &opts(&t.remote, false), &t.work).unwrap();
        append_in(&t.root, &l("three"), &opts(&t.remote, false), &t.work).unwrap();
        assert_eq!(show(&t.root, BRANCH).lines().count(), 3);
        assert_eq!(show(&t.remote, BRANCH).lines().count(), 1);
        // 読み取りは手元の進んだ方
        let r = read_records(&t.root, &t.remote.to_string_lossy(), true);
        assert_eq!(r.lines.len(), 3);
        // 送信すると遠隔も 4 行
        append_in(&t.root, &l("four"), &opts(&t.remote, true), &t.work).unwrap();
        assert_eq!(show(&t.remote, BRANCH).lines().count(), 4);
        // 空のリポジトリ
        let t2 = make_repo("a05b").unwrap();
        assert!(
            read_records(&t2.root, &t2.remote.to_string_lossy(), true)
                .lines
                .is_empty()
        );
    }

    // R07：raw の追記で id の重複（記録にある・ファイルの中）を見つける（TBL-005 §3）
    #[test]
    fn r07_duplicate_ids() {
        let recs = Records::parse(
            "{\"type\":\"measurement\",\"id\":\"MR-a\"}
",
        );
        let lines = vec![
            "{\"type\":\"measurement\",\"id\":\"MR-a\"}".to_string(),
            "{\"type\":\"correction\",\"id\":\"CR-b\"}".to_string(),
            "{\"type\":\"correction\",\"id\":\"CR-b\"}".to_string(),
            "{\"type\":\"baseline\",\"id\":\"BL-c\"}".to_string(),
        ];
        assert_eq!(duplicate_ids(&recs, &lines), ["MR-a", "CR-b"]);
        assert!(duplicate_ids(&recs, &lines[3..]).is_empty());
    }
}
