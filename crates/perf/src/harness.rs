//! `run`：自動測定の一括実行（FNC-037、M-037 §4.2〜4.6、contracts/perf-cli.md §1、R-01・R-02・R-09）。
//!
//! 自分自身（`current_exe`）を既存のサブコマンドの引数で子プロセスとして順に起動し、標準出力の最後の行の JSON から値を取り出して
//! `RawMetric` にする。子の終了コード 2・JSON の欠け・異常終了はその子の指標の失敗（判定不能）。終了コード 1（子の中の予算超過）は
//! 値が有効なのでそのまま使う。判定（`verdict`）→ 記録の行（`record`）→ 追記 → RPT-001 の順。
//!
//! INC-20261203-001：子を起動するときは継承したプロセスの状態を明示する。標準入力は NUL にし、Ctrl+C の扱いは
//! 既定のまま変えない（無視にしない）。

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::{
    GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::GetPropW;
use windows::core::{PCWSTR, w};

use crate::json::{self, Json};
use crate::record::{self, AppendOpts, Build, Env, Measurement, Records};
use crate::verdict::{self, BaselineMetric, Metric, RawMetric, Res};
use crate::{fixtures, proc};

/// MiB → TBL-005 の MB（10^6 バイト）
pub const MIB_TO_MB: f64 = 1.048_576;

// ---------------------------------------------------------------------------------------------
// 引数

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Auto,
    Formal,
    Soak,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Auto => "auto",
            Kind::Formal => "formal",
            Kind::Soak => "soak",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Args {
    pub kind: Kind,
    pub exe: Option<PathBuf>,
    pub package: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub records: String,
    /// `--push`／`--no-push`（なければ CI のときだけ送信）
    pub push: Option<bool>,
    pub quick: bool,
    pub minutes: u64,
    pub baseline_file: Option<PathBuf>,
    pub out: Option<PathBuf>,
}

pub fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut a = Args {
        kind: Kind::Auto,
        exe: None,
        package: None,
        config: None,
        records: "origin".into(),
        push: None,
        quick: false,
        minutes: 480,
        baseline_file: None,
        out: None,
    };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match x.as_str() {
            "--kind" => {
                a.kind = match value("--kind")?.as_str() {
                    "auto" => Kind::Auto,
                    "formal" => Kind::Formal,
                    "soak" => Kind::Soak,
                    other => return Err(format!("--kind: auto, formal or soak expected: {other}")),
                }
            }
            "--exe" => a.exe = Some(value("--exe")?.into()),
            "--package" => a.package = Some(value("--package")?.into()),
            "--config" => a.config = Some(value("--config")?.into()),
            "--records" => a.records = value("--records")?,
            "--no-push" | "--push" => {
                let want = x == "--push";
                if a.push.is_some_and(|p| p != want) {
                    return Err("--push and --no-push cannot be combined".into());
                }
                a.push = Some(want);
            }
            "--quick" => a.quick = true,
            "--minutes" => {
                let v = value("--minutes")?;
                a.minutes = v
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("--minutes: positive integer expected: {v}"))?;
            }
            "--baseline-file" => a.baseline_file = Some(value("--baseline-file")?.into()),
            "--out" => a.out = Some(value("--out")?.into()),
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown argument for 'run': {other}")),
        }
    }
    Ok(Some(a))
}

// ---------------------------------------------------------------------------------------------
// 試行数と子のコマンド（R-02 の表）

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub startup: u32,
    pub latency: u32,
    pub open: u32,
    pub h1: u32,
}

/// `--quick`：起動 5 回・入力 30 標本・開く 5 回・H1 30 標本（A-013）
pub fn plan(quick: bool) -> Plan {
    if quick {
        Plan {
            startup: 5,
            latency: 30,
            open: 5,
            h1: 30,
        }
    } else {
        Plan {
            startup: 20,
            latency: 100,
            open: 20,
            h1: 100,
        }
    }
}

/// アイドルの標本数（60 秒、1 秒ごと）
const IDLE_N: u32 = 60;
/// termperf TM2 の標本数（3 回 × 100 文字）
const H2_N: u32 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    StartupCold,
    StartupWarm,
    IdleS1,
    IdleS2,
    LatencyS2,
    IdleS2d,
    Open,
    Term4,
    H1,
    Term2,
}

/// 実行の順（S1 → S2 → S2D → S3 → S4 → H1 → H2）
const ORDER: [Step; 10] = [
    Step::StartupCold,
    Step::StartupWarm,
    Step::IdleS1,
    Step::IdleS2,
    Step::LatencyS2,
    Step::IdleS2d,
    Step::Open,
    Step::Term4,
    Step::H1,
    Step::Term2,
];

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_string()).collect()
}

/// 子のサブコマンドの引数
fn step_args(step: Step, p: &Plan, exe: &str, h1_file: &str) -> Vec<String> {
    let mut v = match step {
        Step::StartupCold => s(&["startup", "--cold", "--runs", &p.startup.to_string()]),
        Step::StartupWarm => s(&["startup", "--runs", &p.startup.to_string()]),
        Step::IdleS1 => s(&["idle"]),
        Step::IdleS2 => s(&["idle", "--s2"]),
        Step::LatencyS2 => s(&["latency", "--s2", "--samples", &p.latency.to_string()]),
        Step::IdleS2d => s(&["idle", "--s2d"]),
        Step::Open => s(&["open", "--runs", &p.open.to_string()]),
        Step::Term4 => s(&["termperf", "--only", "tm4"]),
        Step::H1 => s(&[
            "latency",
            "--during-open",
            h1_file,
            "--samples",
            &p.h1.to_string(),
        ]),
        Step::Term2 => s(&["termperf", "--only", "tm2"]),
    };
    v.extend(s(&["--exe", exe]));
    v
}

fn step_name(step: Step) -> &'static str {
    match step {
        Step::StartupCold => "S1 startup --cold",
        Step::StartupWarm => "S1 startup",
        Step::IdleS1 => "S1 idle",
        Step::IdleS2 => "S2 idle",
        Step::LatencyS2 => "S2 latency",
        Step::IdleS2d => "S2D idle",
        Step::Open => "S3 open",
        Step::Term4 => "S4 termperf tm4",
        Step::H1 => "H1 latency --during-open",
        Step::Term2 => "H2 termperf tm2",
    }
}

// ---------------------------------------------------------------------------------------------
// JSON からの値の取り出し（純粋関数）

fn num(j: Option<&Json>, path: &str) -> Option<f64> {
    j?.path(path)?.as_f64().filter(|v| v.is_finite())
}

/// 子の `failures`（0..=n）。無ければ 0
fn failures_of(j: Option<&Json>, n: u32) -> u32 {
    num(j, "failures").map_or(0, |f| (f.max(0.0) as u32).min(n))
}

/// 時間系：median・p95（必須）・max（任意）。値が欠けていれば失敗
#[allow(clippy::too_many_arguments)]
fn time_stat(
    metric: &'static str,
    scn: &'static str,
    j: Option<&Json>,
    n: u32,
    median: &str,
    p95: &str,
    max: Option<&str>,
    failures: u32,
) -> RawMetric {
    match (num(j, median), num(j, p95)) {
        (Some(m), Some(p)) => RawMetric::stat(
            metric,
            scn,
            Some(m),
            Some(p),
            max.and_then(|k| num(j, k)),
            n,
            failures,
        ),
        _ => RawMetric::failed(metric, scn, n),
    }
}

fn max_metric(
    metric: &'static str,
    scn: &'static str,
    v: Option<f64>,
    n: u32,
    failures: u32,
) -> RawMetric {
    match v {
        Some(x) => RawMetric::stat(metric, scn, None, None, Some(x), n, failures),
        None => RawMetric::failed(metric, scn, n),
    }
}

fn value_metric(
    metric: &'static str,
    scn: &'static str,
    v: Option<f64>,
    n: u32,
    failures: u32,
) -> RawMetric {
    match v {
        Some(x) => RawMetric::value(metric, scn, x, n, failures),
        None => RawMetric::failed(metric, scn, n),
    }
}

/// `startup`：median・p95・max（`failures` は試行の失敗）
pub fn startup_metric(metric: &'static str, j: Option<&Json>, n: u32) -> RawMetric {
    time_stat(
        metric,
        "S1",
        j,
        n,
        "median_ms",
        "p95_ms",
        Some("max_ms"),
        failures_of(j, n),
    )
}

/// `idle`：メモリは最大（MiB → MB）、CPU は平均。`cpu_only`（S2D）は CPU だけ
pub fn idle_metrics(scn: &'static str, j: Option<&Json>, cpu_only: bool) -> Vec<RawMetric> {
    let mb = |p: &str| num(j, p).map(|v| v * MIB_TO_MB);
    let mut v = Vec::new();
    if !cpu_only {
        v.push(max_metric(
            "idle_private_ws_mb",
            scn,
            mb("pws_max_mb"),
            IDLE_N,
            0,
        ));
        v.push(max_metric(
            "idle_commit_mb",
            scn,
            mb("commit_max_mb"),
            IDLE_N,
            0,
        ));
        // GPU は専用＋共有。読めなければ（null）値なしで記録する（判定しない指標）
        let gpu = if j.is_none() {
            RawMetric::failed("gpu_mem_mb", scn, IDLE_N)
        } else {
            let sum = match (mb("gpu_dedicated_mb"), mb("gpu_shared_mb")) {
                (Some(d), Some(s)) => Some(d + s),
                _ => None,
            };
            RawMetric::stat("gpu_mem_mb", scn, None, None, sum, IDLE_N, 0)
        };
        v.push(gpu);
    }
    v.push(value_metric(
        "idle_cpu_pct",
        scn,
        num(j, "cpu_avg_pct"),
        IDLE_N,
        0,
    ));
    if !cpu_only {
        v.push(max_metric(
            "total_mem_mb",
            scn,
            mb("total_ws_mb"),
            IDLE_N,
            0,
        ));
    }
    v
}

/// `latency --s2`：入力の遅延（p50・p95・max）と e2e（p50・p95）
pub fn latency_s2_metrics(j: Option<&Json>, n: u32) -> Vec<RawMetric> {
    let f = failures_of(j, n);
    vec![
        time_stat(
            "input_latency_ms",
            "S2",
            j,
            n,
            "input_latency_ms.p50",
            "input_latency_ms.p95",
            Some("input_latency_ms.max"),
            f,
        ),
        time_stat(
            "input_latency_e2e_ms",
            "S2",
            j,
            n,
            "input_latency_e2e_ms.p50",
            "input_latency_e2e_ms.p95",
            None,
            f,
        ),
    ]
}

/// `open`：S3
pub fn open_metrics(j: Option<&Json>, n: u32) -> Vec<RawMetric> {
    vec![time_stat(
        "open_10mb_ms",
        "S3",
        j,
        n,
        "open_ms.p50",
        "open_ms.p95",
        Some("open_ms.max"),
        failures_of(j, n),
    )]
}

/// `termperf --only tm4`：S4（MiB → MB）
pub fn term4_metrics(j: Option<&Json>) -> Vec<RawMetric> {
    let mb = |p: &str| num(j, p).map(|v| v * MIB_TO_MB);
    vec![
        value_metric("terminal_mem_delta_mb", "S4", mb("s4_delta_mb"), 1, 0),
        value_metric("shell_mem_mb", "S4", mb("shell_mem_mb"), 1, 0),
        max_metric("total_mem_mb", "S4", mb("s4_total_mb"), 1, 0),
    ]
}

/// `latency --during-open`：H1
pub fn h1_metrics(j: Option<&Json>, n: u32) -> Vec<RawMetric> {
    let hung = j
        .and_then(|j| j.get("hung"))
        .and_then(Json::as_bool)
        .map(|b| if b { 1.0 } else { 0.0 });
    vec![
        time_stat(
            "heavy_input_latency_ms",
            "H1",
            j,
            n,
            "input_latency_ms.p50",
            "input_latency_ms.p95",
            Some("input_latency_ms.max"),
            0,
        ),
        value_metric("not_responding_count", "H1", hung, 1, 0),
    ]
}

/// `termperf --only tm2`：H2
pub fn h2_metrics(j: Option<&Json>) -> Vec<RawMetric> {
    vec![
        time_stat(
            "heavy_input_latency_ms",
            "H2",
            j,
            H2_N,
            "h2_input_p50_ms",
            "h2_input_p95_ms",
            Some("h2_input_max_ms"),
            0,
        ),
        value_metric("not_responding_count", "H2", num(j, "h2_hangs"), 1, 0),
    ]
}

/// `soak`：L1
pub fn soak_metrics(j: Option<&Json>) -> Vec<RawMetric> {
    let f = failures_of(j, 1);
    vec![value_metric("soak_mem_ratio", "L1", num(j, "ratio"), 1, f)]
}

fn extract(step: Step, j: Option<&Json>, p: &Plan) -> Vec<RawMetric> {
    match step {
        Step::StartupCold => vec![startup_metric("startup_cold_ms", j, p.startup)],
        Step::StartupWarm => vec![startup_metric("startup_warm_ms", j, p.startup)],
        Step::IdleS1 => idle_metrics("S1", j, false),
        Step::IdleS2 => idle_metrics("S2", j, false),
        Step::LatencyS2 => latency_s2_metrics(j, p.latency),
        Step::IdleS2d => idle_metrics("S2D", j, true),
        Step::Open => open_metrics(j, p.open),
        Step::Term4 => term4_metrics(j),
        Step::H1 => h1_metrics(j, p.h1),
        Step::Term2 => h2_metrics(j),
    }
}

/// 標準出力の最後の空でない行を JSON として読む
pub fn last_json_line(stdout: &str) -> Option<Json> {
    let line = stdout.lines().rev().find(|l| !l.trim().is_empty())?;
    json::parse(line.trim()).ok()
}

/// サイズ（子なし）：`--exe` のバイト数
pub fn exe_size_metric(exe: &Path) -> RawMetric {
    match std::fs::metadata(exe) {
        Ok(m) => RawMetric::value("exe_size_bytes", "-", m.len() as f64, 1, 0),
        Err(_) => RawMetric::failed("exe_size_bytes", "-", 1),
    }
}

fn dir_size(dir: &Path) -> Option<u64> {
    let mut total = 0u64;
    for e in std::fs::read_dir(dir).ok()? {
        let e = e.ok()?;
        let t = e.file_type().ok()?;
        total += if t.is_dir() {
            dir_size(&e.path())?
        } else {
            e.metadata().ok()?.len()
        };
    }
    Some(total)
}

/// サイズ（子なし）：展開済みの配布物のフォルダの合計。無ければ失敗
pub fn install_size_metric(dir: &Path) -> RawMetric {
    match dir_size(dir) {
        Some(b) => RawMetric::value("install_size_bytes", "-", b as f64, 1, 0),
        None => RawMetric::failed("install_size_bytes", "-", 1),
    }
}

// ---------------------------------------------------------------------------------------------
// 測定機の設定・ビルド情報（純粋関数）

#[derive(Debug, PartialEq)]
pub struct RunnerConfig {
    pub machine_id: String,
    pub is_reference: bool,
    pub storage: String,
}

/// `#` 以降（引用符の外）を取り除く
fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in line.char_indices() {
        match c {
            _ if esc => esc = false,
            '\\' if in_str => esc = true,
            '"' => in_str = !in_str,
            '#' if !in_str => return &line[..i],
            _ => {}
        }
    }
    line
}

fn unquote(v: &str) -> Option<String> {
    let inner = v.strip_prefix('"')?.strip_suffix('"')?;
    let mut o = String::new();
    let mut it = inner.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            o.push(match it.next()? {
                'n' => '\n',
                't' => '\t',
                c @ ('\\' | '"') => c,
                _ => return None,
            });
        } else {
            o.push(c);
        }
    }
    Some(o)
}

/// `perf-runner.toml`（data-model §1.7）。無い項目は既定：`machine_id` ＝ `computer`、基準機でない、`storage` ＝ `unknown`
pub fn parse_runner_config(text: &str, computer: &str) -> Result<RunnerConfig, String> {
    let mut c = RunnerConfig {
        machine_id: computer.to_string(),
        is_reference: false,
        storage: "unknown".into(),
    };
    for (i, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("perf-runner.toml line {}: {what}", i + 1);
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| bad("key = value expected"))?;
        let (k, v) = (k.trim(), v.trim());
        match k {
            "machine_id" => c.machine_id = unquote(v).ok_or_else(|| bad("string expected"))?,
            "storage" => c.storage = unquote(v).ok_or_else(|| bad("string expected"))?,
            "is_reference" => {
                c.is_reference = match v {
                    "true" => true,
                    "false" => false,
                    _ => return Err(bad("true or false expected")),
                }
            }
            _ => {}
        }
    }
    if c.machine_id.is_empty() || c.machine_id.chars().count() > 64 {
        return Err("machine_id must be 1..=64 characters".into());
    }
    Ok(c)
}

/// 40 桁の 16 進ならそれ（小文字）
pub fn norm_commit(s: &str) -> Option<String> {
    let t = s.trim();
    (t.len() == 40 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| t.to_ascii_lowercase())
}

/// ワークスペースの版（`Cargo.toml` の `[workspace.package] version`）
pub fn workspace_version(toml_text: &str) -> Option<String> {
    let kv = ulide_core::settings::toml::parse(toml_text).ok()?;
    kv.into_iter().find_map(|(k, v)| match v {
        ulide_core::settings::toml::Value::Str(s) if k == "workspace.package.version" => Some(s),
        _ => None,
    })
}

// ---------------------------------------------------------------------------------------------
// 環境の収集（R-09）。OS に触れる部分

#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
}

fn os_build() -> Result<String, String> {
    let mut vi = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: サイズを設定した構造体を渡す
    if unsafe { RtlGetVersion(&mut vi) } < 0 {
        return Err("RtlGetVersion failed".into());
    }
    let mut ubr: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: 読み取りだけ。書き込み先はローカル変数
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("UBR"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut ubr as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    let ubr = if r.is_ok() { ubr } else { 0 };
    Ok(format!(
        "{}.{}.{}.{ubr}",
        vi.dwMajorVersion, vi.dwMinorVersion, vi.dwBuildNumber
    ))
}

fn cpu_brand() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let mut bytes = Vec::with_capacity(48);
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            let r = __cpuid(leaf);
            for reg in [r.eax, r.ebx, r.ecx, r.edx] {
                bytes.extend_from_slice(&reg.to_le_bytes());
            }
        }
        let s: String = String::from_utf8_lossy(&bytes)
            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
            .to_string();
        if s.is_empty() { "unknown".into() } else { s }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        "unknown".into()
    }
}

fn ram_mb() -> Result<u64, String> {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: dwLength を設定した構造体を渡す
    unsafe { GlobalMemoryStatusEx(&mut m) }.map_err(|e| format!("GlobalMemoryStatusEx: {e}"))?;
    Ok(m.ullTotalPhys / (1024 * 1024))
}

/// (幅, 高さ, リフレッシュレート Hz, 拡大率 %)
fn display() -> Result<(u32, u32, u32, u32), String> {
    let mut dm = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: dmSize を設定した構造体を渡す
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut dm) };
    if !ok.as_bool() {
        return Err("EnumDisplaySettingsW failed".into());
    }
    // SAFETY: 引数なしの問い合わせ
    let dpi = unsafe { GetDpiForSystem() };
    Ok((
        dm.dmPelsWidth,
        dm.dmPelsHeight,
        dm.dmDisplayFrequency,
        dpi * 100 / 96,
    ))
}

/// IDE を 1 回起動して `ULIDE.RenderBackend` の値を読む（1 ＝ `dwrite_gdi`）。使い捨ての LOCALAPPDATA で起動される
fn render_backend(exe: &Path) -> Result<String, String> {
    let mut ide = proc::launch(exe)?;
    let prop = if ide.hwnd.0.is_null() {
        None
    } else {
        // SAFETY: 読み取りだけ
        Some(unsafe { GetPropW(ide.hwnd, w!("ULIDE.RenderBackend")) }.0 as usize)
    };
    ide.close();
    Ok(match prop {
        Some(1) => "dwrite_gdi".into(),
        _ => "unknown".into(),
    })
}

fn collect_env(exe: &Path, cfg: RunnerConfig) -> Result<Env, String> {
    Ok(Env {
        machine_id: cfg.machine_id,
        is_reference: cfg.is_reference,
        os_build: os_build()?,
        cpu: cpu_brand(),
        ram_mb: ram_mb()?,
        storage: cfg.storage,
        display: display()?,
        // IDE が起動しないのは試行の失敗で、測定は止めない（FR-004）。描画方式は分からないとして続ける
        render_backend: render_backend(exe).unwrap_or_else(|e| {
            eprintln!("run: render backend unknown ({e})");
            "unknown".into()
        }),
    })
}

fn command_line(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn repo_root() -> Option<PathBuf> {
    command_line("git", &["rev-parse", "--show-toplevel"])
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn commit() -> String {
    std::env::var("GITHUB_SHA")
        .ok()
        .and_then(|s| norm_commit(&s))
        .or_else(|| command_line("git", &["rev-parse", "HEAD"]).and_then(|s| norm_commit(&s)))
        .unwrap_or_else(|| "0".repeat(40))
}

fn build_info() -> Build {
    Build {
        profile: "release".into(),
        rustc: command_line("rustc", &["-V"]).unwrap_or_else(|| "unknown".into()),
        target: "x86_64-pc-windows-msvc".into(),
    }
}

fn app_version(root: Option<&Path>) -> String {
    root.and_then(|r| std::fs::read_to_string(r.join("Cargo.toml")).ok())
        .and_then(|t| workspace_version(&t))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

// ---------------------------------------------------------------------------------------------
// 子の実行

/// 自分自身を子として起動し、標準出力の最後の JSON を返す。終了コードが 0・1 以外（2＝測定できなかった・異常終了）、
/// または JSON が読めなければ None（その子の指標は失敗）。標準エラーはそのまま流す。
/// INC-20261203-001：標準入力は NUL、Ctrl+C は既定のまま（無視にしない）。
fn run_child(args: &[String]) -> Option<Json> {
    let me = std::env::current_exe().ok()?;
    eprintln!("run: ulide-perf {}", args.join(" "));
    let out = Command::new(me)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| eprintln!("run: cannot start the child: {e}"))
        .ok()?;
    match out.status.code() {
        Some(0 | 1) => {}
        other => {
            eprintln!("run: the child could not measure (exit {other:?})");
            return None;
        }
    }
    let j = last_json_line(&String::from_utf8_lossy(&out.stdout));
    if j.is_none() {
        eprintln!("run: the child's last stdout line is not JSON");
    }
    j
}

// ---------------------------------------------------------------------------------------------
// 判定

/// 基準値の表から (metric, scenario) で引いて各指標を判定する
pub fn judge_all(
    raws: &[RawMetric],
    base: Option<&[((String, String), BaselineMetric)]>,
) -> Vec<Metric> {
    raws.iter()
        .map(|r| {
            let b = base.and_then(|t| {
                t.iter()
                    .find(|((m, s), _)| m == r.metric && s == r.scenario)
                    .map(|(_, b)| b)
            });
            verdict::judge_metric(r, b)
        })
        .collect()
}

fn resolve_push(flag: Option<bool>, github_actions: Option<&str>) -> bool {
    flag.unwrap_or(github_actions == Some("true"))
}

/// 1 つのシナリオを子として測り、`RawMetric` にする（H1 のファイルを用意できなければ H1 は失敗）
fn measure_step(step: Step, p: &Plan, exe: &str, h1: &Result<String, String>) -> Vec<RawMetric> {
    eprintln!("run: --- {} ---", step_name(step));
    let j = match (h1, step) {
        (Err(e), Step::H1) => {
            eprintln!("run: the 50 MB file could not be prepared: {e}");
            None
        }
        _ => run_child(&step_args(step, p, exe, h1.as_deref().unwrap_or(""))),
    };
    extract(step, j.as_ref(), p)
}

/// 回帰になった指標を含むシナリオ（測り直す対象：ASM-051 の補足）。`spans` はシナリオごとの `metrics` の範囲
fn regressed_steps(spans: &[(Step, std::ops::Range<usize>)], metrics: &[Metric]) -> Vec<Step> {
    spans
        .iter()
        .filter(|(_, r)| {
            metrics
                .get(r.clone())
                .is_some_and(|ms| ms.iter().any(|m| m.result == Res::Regression))
        })
        .map(|(s, _)| *s)
        .collect()
}

/// 測り直した結果で `metrics` の該当範囲を置き換える（metric・scenario で突き合わせ、`confirm_regression` で選ぶ）
fn apply_retry(metrics: &mut [Metric], range: std::ops::Range<usize>, second: Vec<Metric>) {
    for s in second {
        if let Some(f) = metrics[range.clone()]
            .iter_mut()
            .find(|f| f.metric == s.metric && f.scenario == s.scenario)
        {
            *f = verdict::confirm_regression(f, s);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// run

pub fn run(a: &Args) -> i32 {
    match run_inner(a) {
        Ok(code) => code,
        Err(e) => crate::cannot_measure("run", &e),
    }
}

fn run_inner(a: &Args) -> Result<i32, String> {
    let exe = a
        .exe
        .clone()
        .unwrap_or_else(|| PathBuf::from(r"target\release\ulide.exe"));
    if !exe.exists() {
        return Err(format!("--exe: {} does not exist", exe.display()));
    }
    let root = repo_root();
    if a.baseline_file.is_none() && root.is_none() {
        return Err("not inside a git repository (cannot read or append the records)".into());
    }
    let push = resolve_push(a.push, std::env::var("GITHUB_ACTIONS").ok().as_deref());
    let computer: String = std::env::var("COMPUTERNAME")
        .unwrap_or_else(|_| "unknown".into())
        .chars()
        .take(64)
        .collect();
    let cfg = match &a.config {
        Some(p) => {
            let t =
                std::fs::read_to_string(p).map_err(|e| format!("--config {}: {e}", p.display()))?;
            parse_runner_config(&t, &computer)?
        }
        None => parse_runner_config("", &computer)?,
    };
    let env = collect_env(&exe, cfg)?;
    eprintln!(
        "run: {} / {} / {} MB RAM / {}x{}@{} Hz {}% / {}",
        env.machine_id,
        env.os_build,
        env.ram_mb,
        env.display.0,
        env.display.1,
        env.display.2,
        env.display.3,
        env.render_backend
    );

    let p = plan(a.quick);
    let exe_s = exe.to_string_lossy().into_owned();
    let mut raws: Vec<RawMetric> = Vec::new();
    // シナリオごとの raws（＝ metrics）の範囲。回帰の再測定に使う
    let mut spans: Vec<(Step, std::ops::Range<usize>)> = Vec::new();
    let mut h1: Result<String, String> = Err("not prepared".into());
    if a.kind == Kind::Soak {
        let j = run_child(&s(&[
            "soak",
            "--minutes",
            &a.minutes.to_string(),
            "--exe",
            &exe_s,
        ]));
        raws.extend(soak_metrics(j.as_ref()));
    } else {
        h1 = fixtures::ensure_h1().map(|f| f.to_string_lossy().into_owned());
        for step in ORDER {
            let start = raws.len();
            raws.extend(measure_step(step, &p, &exe_s, &h1));
            spans.push((step, start..raws.len()));
        }
        raws.push(exe_size_metric(&exe));
        raws.push(install_size_metric(
            &a.package
                .clone()
                .unwrap_or_else(|| PathBuf::from(r"target\package")),
        ));
    }

    // 基準値：試験用のファイルか、記録のブランチ（送信するときは fetch する）
    let records = match (&a.baseline_file, &root) {
        (Some(f), _) => {
            let t = std::fs::read_to_string(f)
                .map_err(|e| format!("--baseline-file {}: {e}", f.display()))?;
            Records::parse(&t)
        }
        (None, Some(r)) => record::read_records(r, &a.records, push),
        (None, None) => Records::default(),
    };
    let sel = record::select_baseline(&records, &env.machine_id);
    let base = sel.as_ref().map(|(_, t)| t.as_slice());
    let mut metrics = judge_all(&raws, base);
    // 回帰の再測定（ASM-051 の補足：2026-12-04 PO 判断）。回帰になった指標のシナリオだけを 1 回測り直し、
    // 2 回続けて基準値を超えたときだけ回帰にする。soak・サイズは測り直さない（spans に無い）
    let retried = regressed_steps(&spans, &metrics);
    for step in &retried {
        let Some((_, r)) = spans.iter().find(|(s, _)| s == step).cloned() else {
            continue;
        };
        eprintln!(
            "run: regression in {}, measuring once more",
            step_name(*step)
        );
        let second = judge_all(&measure_step(*step, &p, &exe_s, &h1), base);
        apply_retry(&mut metrics, r, second);
    }
    let m = Measurement {
        kind: a.kind.as_str(),
        app_version: app_version(root.as_deref()),
        commit: commit(),
        env,
        build: build_info(),
        overall: verdict::overall(&metrics),
        metrics,
        baseline_id: sel.map(|(id, _)| id),
        quick: a.quick,
    };
    let id = record::new_id("MR");
    let ts = record::now_iso();
    let line = record::measurement_line(&m, &id, &ts)?;
    if let Some(out) = &a.out {
        if let Some(d) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d).map_err(|e| format!("--out {}: {e}", out.display()))?;
        }
        std::fs::write(out, format!("{line}\n"))
            .map_err(|e| format!("--out {}: {e}", out.display()))?;
    }

    // 追記（`--baseline-file` のときはしない）
    let mut append_failed = false;
    let note = if a.baseline_file.is_some() {
        "追記しない（--baseline-file）".to_string()
    } else {
        let opts = AppendOpts {
            remote: a.records.clone(),
            push,
        };
        match record::append(root.as_deref().unwrap_or(Path::new(".")), &line, &opts) {
            Ok(h) => {
                let h7: String = h.chars().take(7).collect();
                if push {
                    format!("送信済み {h7}")
                } else {
                    format!("手元のコミット {h7}、送信しない")
                }
            }
            Err(e) => {
                append_failed = true;
                format!("追記に失敗: {e}")
            }
        }
    };
    let note = if retried.is_empty() {
        note
    } else {
        let names: Vec<&str> = retried.iter().map(|s| step_name(*s)).collect();
        format!("{note}。回帰のため測り直した: {}", names.join("、"))
    };
    let rpt = record::rpt001(&m, &id, &note);
    match std::env::var("GITHUB_STEP_SUMMARY") {
        Ok(f) if !f.is_empty() => {
            use std::io::Write;
            let r = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&f)
                .and_then(|mut h| writeln!(h, "{rpt}"));
            if let Err(e) = r {
                eprintln!("run: GITHUB_STEP_SUMMARY: {e}");
                eprintln!("{rpt}");
            }
        }
        _ => eprintln!("{rpt}"),
    }
    println!("{line}");
    Ok(if append_failed {
        2
    } else if m.overall == Res::Pass {
        0
    } else {
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn j(s: &str) -> Json {
        json::parse(s).expect("sample json")
    }

    const STARTUP: &str = "{\"kind\":\"startup\",\"mode\":\"cold\",\"runs\":20,\"median_ms\":61.20,\"p95_ms\":70.00,\"max_ms\":80.00,\"failures\":1,\"budget_ms\":100,\"pass\":false}";
    const IDLE_S2: &str = "{\"kind\":\"idle\",\"workspace\":\"s2\",\"gpu_dedicated_mb\":10.00,\"gpu_shared_mb\":5.00,\"pws_max_mb\":20.00,\"commit_max_mb\":30.00,\"cpu_avg_pct\":0.05,\"cpu_core_pct\":0.80,\"logical_cpus\":16,\"children\":0,\"exe_bytes\":5000000,\"total_ws_mb\":22.00,\"pass\":{\"pws\":true,\"cpu\":true,\"children\":true}}";
    const IDLE_NOGPU: &str = "{\"kind\":\"idle\",\"gpu_dedicated_mb\":null,\"gpu_shared_mb\":null,\"pws_max_mb\":20.00,\"commit_max_mb\":30.00,\"cpu_avg_pct\":0.05,\"cpu_core_pct\":0.80,\"logical_cpus\":16,\"children\":0,\"exe_bytes\":5000000,\"total_ws_mb\":22.00,\"pass\":{\"pws\":true,\"cpu\":true,\"children\":true}}";
    const LAT_S2: &str = "{\"kind\":\"latency_s2\",\"file\":\"big.rs\",\"samples\":100,\"p50_ms\":1.20,\"p95_ms\":16.70,\"budget_ms\":16.7,\"pass\":true,\"input_latency_ms\":{\"p50\":1.20,\"p95\":16.70,\"max\":20.00},\"input_latency_e2e_ms\":{\"p50\":12.00,\"p95\":25.50},\"failures\":2}";
    const OPEN: &str = "{\"kind\":\"open\",\"file_bytes\":10000000,\"runs\":20,\"open_ms\":{\"p50\":123.46,\"p95\":150.00,\"max\":200.00},\"failures\":0,\"budget_ms\":500,\"pass\":true}";
    const DURING: &str = "{\"kind\":\"latency_during_open\",\"file_bytes\":50000000,\"samples\":100,\"input_latency_ms\":{\"p50\":8.00,\"p95\":100.00,\"max\":120.50},\"hung\":true,\"launches\":3,\"budget_ms\":100,\"pass\":false}";
    const TERM4: &str = "{\"kind\":\"termperf\",\"warm\":\"other\",\"s4_delta_mb\":2.00,\"shell_mem_mb\":4.00,\"s4_total_mb\":30.00,\"idle_cpu_pct\":0.01,\"idle_paints\":0,\"idle_timer_fires\":0,\"errors\":0,\"pass\":true}";
    const TERM2: &str = "{\"kind\":\"termperf\",\"warm\":\"other\",\"h2_input_p95_ms\":20.00,\"h2_input_p50_ms\":5.50,\"h2_input_max_ms\":30.00,\"h2_samples\":300,\"h2_hangs\":0,\"errors\":0,\"pass\":true}";
    const SOAK: &str = "{\"kind\":\"soak\",\"minutes\":480,\"cycles\":100,\"start_pws_mb\":20.00,\"end_pws_mb\":21.00,\"ratio\":1.05,\"failures\":0,\"pass\":true}";

    fn find<'a>(v: &'a [RawMetric], m: &str) -> &'a RawMetric {
        v.iter().find(|r| r.metric == m).expect(m)
    }

    #[test]
    fn parses_run_args() {
        let p = parse_args(&a(&[])).unwrap().unwrap();
        assert_eq!(p.kind, Kind::Auto);
        assert_eq!((p.push, p.quick, p.minutes), (None, false, 480));
        assert_eq!(p.records, "origin");
        let p = parse_args(&a(&[
            "--kind",
            "soak",
            "--exe",
            "u.exe",
            "--package",
            "pkg",
            "--config",
            "c.toml",
            "--records",
            "C:\\r.git",
            "--push",
            "--quick",
            "--minutes",
            "3",
            "--baseline-file",
            "b.jsonl",
            "--out",
            "o.jsonl",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(p.kind, Kind::Soak);
        assert_eq!(p.push, Some(true));
        assert!(p.quick);
        assert_eq!(p.minutes, 3);
        assert_eq!(p.exe, Some("u.exe".into()));
        assert_eq!(p.baseline_file, Some("b.jsonl".into()));
        assert_eq!(p.out, Some("o.jsonl".into()));
        assert_eq!(
            parse_args(&a(&["--no-push"])).unwrap().unwrap().push,
            Some(false)
        );
        assert!(parse_args(&a(&["--push", "--no-push"])).is_err());
        assert!(parse_args(&a(&["--kind", "x"])).is_err());
        assert!(parse_args(&a(&["--minutes", "0"])).is_err());
        assert!(parse_args(&a(&["--exe"])).is_err());
        assert!(parse_args(&a(&["--bogus"])).is_err());
        assert!(parse_args(&a(&["--help"])).unwrap().is_none());
    }

    #[test]
    fn push_default_follows_ci() {
        assert!(resolve_push(None, Some("true")));
        assert!(!resolve_push(None, Some("false")));
        assert!(!resolve_push(None, None));
        assert!(!resolve_push(Some(false), Some("true")));
        assert!(resolve_push(Some(true), None));
    }

    #[test]
    fn plan_quick() {
        assert_eq!(plan(true).startup, 5);
        assert_eq!(plan(true).latency, 30);
        assert_eq!(plan(true).open, 5);
        assert_eq!(plan(true).h1, 30);
        assert_eq!(plan(false).startup, 20);
        assert_eq!(plan(false).latency, 100);
    }

    #[test]
    fn child_args() {
        let p = plan(true);
        assert_eq!(
            step_args(Step::StartupCold, &p, "X", "F"),
            a(&["startup", "--cold", "--runs", "5", "--exe", "X"])
        );
        assert_eq!(
            step_args(Step::H1, &p, "X", "F"),
            a(&[
                "latency",
                "--during-open",
                "F",
                "--samples",
                "30",
                "--exe",
                "X"
            ])
        );
        assert_eq!(
            step_args(Step::Term2, &p, "X", "F"),
            a(&["termperf", "--only", "tm2", "--exe", "X"])
        );
        // 子の引数は main の解析器で通る
        for step in ORDER {
            let args = step_args(step, &p, "X", "F");
            assert!(crate::parse_args(&args).is_ok(), "{step:?}: {args:?}");
        }
    }

    #[test]
    fn startup_extraction() {
        let m = startup_metric("startup_cold_ms", Some(&j(STARTUP)), 20);
        assert_eq!(
            (m.median, m.p95, m.max, m.failures, m.n),
            (Some(61.2), Some(70.0), Some(80.0), 1, 20)
        );
        let f = startup_metric("startup_cold_ms", None, 20);
        assert_eq!((f.failures, f.n, f.median), (20, 20, None));
        // exit 2 の JSON（error のみ）も失敗
        let e = j("{\"kind\":\"startup\",\"error\":\"x\"}");
        assert_eq!(startup_metric("startup_warm_ms", Some(&e), 5).failures, 5);
    }

    #[test]
    fn idle_extraction_converts_mib_to_mb() {
        let v = idle_metrics("S2", Some(&j(IDLE_S2)), false);
        assert_eq!(v.len(), 5);
        assert_eq!(find(&v, "idle_private_ws_mb").max, Some(20.972));
        assert_eq!(find(&v, "idle_commit_mb").max, Some(31.457));
        assert_eq!(find(&v, "gpu_mem_mb").max, Some(15.729));
        assert_eq!(find(&v, "idle_cpu_pct").value, Some(0.05));
        assert_eq!(find(&v, "total_mem_mb").max, Some(23.069));
        assert!(v.iter().all(|r| r.scenario == "S2" && r.n == 60));
        let cpu = idle_metrics("S2D", Some(&j(IDLE_S2)), true);
        assert_eq!(cpu.len(), 1);
        assert_eq!(cpu[0].scenario, "S2D");
        // GPU が読めない（null）：値なしで記録（失敗ではない）
        let v = idle_metrics("S1", Some(&j(IDLE_NOGPU)), false);
        let g = find(&v, "gpu_mem_mb");
        assert_eq!((g.max, g.failures), (None, 0));
        // 子が失敗：すべて失敗
        let v = idle_metrics("S1", None, false);
        assert!(v.iter().all(|r| r.failures == 60 && r.max.is_none()));
    }

    #[test]
    fn latency_extraction_keeps_failures() {
        let v = latency_s2_metrics(Some(&j(LAT_S2)), 100);
        let a = find(&v, "input_latency_ms");
        assert_eq!(
            (a.median, a.p95, a.max, a.failures),
            (Some(1.2), Some(16.7), Some(20.0), 2)
        );
        let e = find(&v, "input_latency_e2e_ms");
        assert_eq!(
            (e.median, e.p95, e.max, e.failures),
            (Some(12.0), Some(25.5), None, 2)
        );
        // 失敗が 1 つでもあれば判定不能（INC-20261203-005）
        let m = verdict::judge_metric(a, None);
        assert_eq!(m.result, Res::Indeterminate);
    }

    #[test]
    fn open_term_h1_h2_soak_extraction() {
        let o = open_metrics(Some(&j(OPEN)), 20);
        assert_eq!(
            (o[0].median, o[0].p95, o[0].max, o[0].scenario),
            (Some(123.46), Some(150.0), Some(200.0), "S3")
        );
        let t = term4_metrics(Some(&j(TERM4)));
        assert_eq!(find(&t, "terminal_mem_delta_mb").value, Some(2.097));
        assert_eq!(find(&t, "shell_mem_mb").value, Some(4.194));
        assert_eq!(find(&t, "total_mem_mb").max, Some(31.457));
        let h = h1_metrics(Some(&j(DURING)), 100);
        assert_eq!(h[0].p95, Some(100.0));
        assert_eq!(h[0].scenario, "H1");
        assert_eq!(find(&h, "not_responding_count").value, Some(1.0));
        let h = h2_metrics(Some(&j(TERM2)));
        assert_eq!(
            (h[0].median, h[0].p95, h[0].max, h[0].scenario),
            (Some(5.5), Some(20.0), Some(30.0), "H2")
        );
        assert_eq!(find(&h, "not_responding_count").value, Some(0.0));
        // h2 が測れなかった（フィールドなし）
        let none = j("{\"kind\":\"termperf\",\"errors\":1,\"pass\":false}");
        let h = h2_metrics(Some(&none));
        assert!(h.iter().all(|r| r.failures == r.n));
        let s = soak_metrics(Some(&j(SOAK)));
        assert_eq!(
            (s[0].value, s[0].failures, s[0].scenario),
            (Some(1.05), 0, "L1")
        );
        assert_eq!(soak_metrics(None)[0].failures, 1);
    }

    #[test]
    fn every_metric_is_defined() {
        let p = plan(false);
        let mut all = Vec::new();
        for step in ORDER {
            all.extend(extract(step, None, &p));
        }
        all.extend(soak_metrics(None));
        all.push(exe_size_metric(Path::new("no-such-file")));
        all.push(install_size_metric(Path::new("no-such-dir")));
        for r in &all {
            assert!(verdict::def(r.metric).is_some(), "{}", r.metric);
        }
        // 17 の指標がすべて現れる
        for d in verdict::METRICS.iter() {
            assert!(all.iter().any(|r| r.metric == d.metric), "{}", d.metric);
        }
    }

    #[test]
    fn last_line_is_used() {
        let out = "noise\n{\"kind\":\"a\"}\n{\"kind\":\"b\",\"x\":1}\n\n";
        assert_eq!(last_json_line(out).unwrap().str_of("kind"), Some("b"));
        assert!(last_json_line("").is_none());
        assert!(last_json_line("not json\n").is_none());
    }

    #[test]
    fn sizes() {
        let d = std::env::temp_dir().join(format!("ulide-harness-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a"), [0u8; 10]).unwrap();
        std::fs::write(d.join("sub").join("b"), [0u8; 5]).unwrap();
        assert_eq!(install_size_metric(&d).value, Some(15.0));
        assert_eq!(exe_size_metric(&d.join("a")).value, Some(10.0));
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(install_size_metric(&d).failures, 1);
    }

    #[test]
    fn runner_config() {
        let c = parse_runner_config(
            "# 測定機\nmachine_id = \"perf-runner-01\" # id\nis_reference = true\nstorage = \"NVMe SSD\"\n",
            "PC",
        )
        .unwrap();
        assert_eq!(
            c,
            RunnerConfig {
                machine_id: "perf-runner-01".into(),
                is_reference: true,
                storage: "NVMe SSD".into()
            }
        );
        let d = parse_runner_config("", "PC").unwrap();
        assert_eq!(
            d,
            RunnerConfig {
                machine_id: "PC".into(),
                is_reference: false,
                storage: "unknown".into()
            }
        );
        let h = parse_runner_config("storage = \"a#b\"\n", "PC").unwrap();
        assert_eq!(h.storage, "a#b");
        assert!(
            parse_runner_config(&format!("machine_id = \"{}\"", "x".repeat(65)), "PC").is_err()
        );
        assert!(parse_runner_config("machine_id = \"\"", "PC").is_err());
        assert!(parse_runner_config("is_reference = yes", "PC").is_err());
        assert!(parse_runner_config("machine_id = abc", "PC").is_err());
        assert!(parse_runner_config("garbage", "PC").is_err());
    }

    #[test]
    fn commit_and_version() {
        let h = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(norm_commit(&format!("{h}\n")).as_deref(), Some(h));
        assert_eq!(norm_commit(&h.to_uppercase()).as_deref(), Some(h));
        assert!(norm_commit("abc").is_none());
        assert!(norm_commit(&"g".repeat(40)).is_none());
        let t = "[workspace]\nmembers = [\"a\"]\n\n[workspace.package]\nedition = \"2024\"\nversion = \"0.3.1\"\n";
        assert_eq!(workspace_version(t).as_deref(), Some("0.3.1"));
        assert_eq!(workspace_version("[package]\nversion = \"1\"\n"), None);
    }

    #[test]
    fn judging_uses_metric_and_scenario() {
        let raws = vec![RawMetric::stat(
            "startup_cold_ms",
            "S1",
            Some(10.0),
            Some(12.0),
            None,
            20,
            0,
        )];
        let base = vec![
            (
                ("startup_cold_ms".to_string(), "S2".to_string()),
                BaselineMetric {
                    median: Some(1.0),
                    p95: Some(1.0),
                    ..Default::default()
                },
            ),
            (
                ("startup_cold_ms".to_string(), "S1".to_string()),
                BaselineMetric {
                    median: Some(10.0),
                    p95: Some(12.0),
                    ..Default::default()
                },
            ),
        ];
        let m = judge_all(&raws, Some(&base));
        assert_eq!(m[0].result, Res::Pass);
        assert_eq!(m[0].baseline, Some(10.0));
        let m = judge_all(&raws, None);
        assert_eq!(m[0].baseline, None);
    }

    #[test]
    fn regression_retry_selects_steps_and_needs_two_exceedances() {
        let base = vec![
            (
                ("startup_cold_ms".to_string(), "S1".to_string()),
                BaselineMetric {
                    median: Some(50.0),
                    p95: Some(60.0),
                    ..Default::default()
                },
            ),
            (
                ("open_10mb_ms".to_string(), "S3".to_string()),
                BaselineMetric {
                    median: Some(15.0),
                    p95: Some(20.0),
                    ..Default::default()
                },
            ),
        ];
        let cold = |med: f64| {
            RawMetric::stat(
                "startup_cold_ms",
                "S1",
                Some(med),
                Some(med),
                Some(med),
                20,
                0,
            )
        };
        let open = |med: f64| {
            RawMetric::stat("open_10mb_ms", "S3", Some(med), Some(med), Some(med), 20, 0)
        };
        // 1 回目：起動は回帰（+20%）、開くは合格
        let raws = vec![cold(60.0), open(15.5)];
        let spans = vec![(Step::StartupCold, 0..1), (Step::Open, 1..2)];
        let mut m = judge_all(&raws, Some(&base));
        assert_eq!((m[0].result, m[1].result), (Res::Regression, Res::Pass));
        // 測り直すのは回帰の出たシナリオだけ
        assert_eq!(regressed_steps(&spans, &m), vec![Step::StartupCold]);
        // 2 回目は +4% → 合格の値を記録する
        let second = judge_all(&[cold(52.0)], Some(&base));
        apply_retry(&mut m, 0..1, second);
        assert_eq!((m[0].result, m[0].median), (Res::Pass, Some(52.0)));
        assert_eq!(verdict::overall(&m), Res::Pass);
        // 2 回とも回帰なら回帰のまま
        let mut m = judge_all(&raws, Some(&base));
        apply_retry(&mut m, 0..1, judge_all(&[cold(58.0)], Some(&base)));
        assert_eq!((m[0].result, m[0].median), (Res::Regression, Some(58.0)));
        // 回帰が無ければ測り直さない
        let ok = judge_all(&[cold(51.0), open(15.0)], Some(&base));
        assert!(regressed_steps(&spans, &ok).is_empty());
    }
}
