//! `ulide-perf paintprof --scenario find|page|tab|type [--samples 100] [--gap <ms>] [--warm none|pin|sibling|other]
//! [--no-dup] [--exe <path>]`（specs/012-fast-full-repaint/contracts/perf-cli.md §2）。
//!
//! IDE を `ULIDE_PERF_INPUT_LOG` と `ULIDE_PERF_PAINT_LOG` 付きで起動し、`findperf` の sync・`latency --page`・
//! `latency --tab-switch` と同じ準備・入力を送って、WM_PAINT ごとの段階別の記録を入力ログと突き合わせて集計する。
//! 合否は判定しない（`pass` は常に null）。`--warm` の空回しは測定ツールの中だけで、IDE は回さない（R-04）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, RelationProcessorCore,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GetCurrentThread, GetGuiResources, GetProcessAffinityMask,
    SetProcessAffinityMask, SetThreadAffinityMask,
};

use crate::findperf;
use crate::latency::{self, SampleOpts};
use crate::proc::{self, Ide};
use crate::report::{json_num, json_str, median, percentile};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scenario {
    Find,
    Page,
    Tab,
    /// 文字入力（`latency` の既定と同じ準備・標本。単位 #14：画面の取り込みが使えないときの代わりの測り方）
    Type,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::Find => "find",
            Scenario::Page => "page",
            Scenario::Tab => "tab",
            Scenario::Type => "type",
        }
    }
    /// 既定の入力の間隔（ms）。page・tab はこれに 0〜16 ms の揺らぎが付く
    fn default_gap(self) -> u64 {
        match self {
            Scenario::Find => findperf::SYNC_GAP_MS,
            _ => 200,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Warm {
    None,
    Pin,
    Sibling,
    Other,
}

impl Warm {
    /// `--warm` の値（paintprof・findperf・latency で共通）
    pub fn parse(s: &str) -> Result<Warm, String> {
        match s {
            "none" => Ok(Warm::None),
            "pin" => Ok(Warm::Pin),
            "sibling" => Ok(Warm::Sibling),
            "other" => Ok(Warm::Other),
            o => Err(format!("--warm: none, pin, sibling or other expected: {o}")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Warm::None => "none",
            Warm::Pin => "pin",
            Warm::Sibling => "sibling",
            Warm::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub scenario: Scenario,
    pub samples: usize,
    pub gap: Option<u64>,
    pub warm: Warm,
    pub no_dup: bool,
    pub exe: Option<PathBuf>,
}

/// `paintprof` の引数（サブコマンド名の後）。`--help` は Ok(None)
pub fn parse_args(a: &[String]) -> Result<Option<Args>, String> {
    let (mut scenario, mut samples, mut gap) = (None, 100usize, None);
    let (mut warm, mut no_dup, mut exe) = (Warm::None, false, None);
    let mut it = a.iter();
    while let Some(k) = it.next() {
        let mut value = |n: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{n} needs a value"))
        };
        match k.as_str() {
            "--scenario" => {
                scenario = Some(match value("--scenario")?.as_str() {
                    "find" => Scenario::Find,
                    "page" => Scenario::Page,
                    "tab" => Scenario::Tab,
                    "type" => Scenario::Type,
                    o => return Err(format!("--scenario: find, page, tab or type expected: {o}")),
                })
            }
            "--samples" => {
                let v = value("--samples")?;
                samples = v
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("--samples: positive integer expected: {v}"))?;
            }
            "--gap" => {
                let v = value("--gap")?;
                gap = Some(
                    v.parse::<u64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| format!("--gap: positive integer (ms) expected: {v}"))?,
                );
            }
            "--warm" => warm = Warm::parse(&value("--warm")?)?,
            "--no-dup" => no_dup = true,
            "--exe" => exe = Some(PathBuf::from(value("--exe")?)),
            "--help" | "-h" => return Ok(None),
            o => return Err(format!("unknown argument for 'paintprof': {o}")),
        }
    }
    let scenario = scenario.ok_or("paintprof needs --scenario find|page|tab|type")?;
    Ok(Some(Args {
        scenario,
        samples,
        gap,
        warm,
        no_dup,
        exe,
    }))
}

// ---------------------------------------------------------------------------------------------
// 記録の読み取り（IDE の `PaintRecord` の JSON Lines）

/// 1 回の WM_PAINT の記録（集計に使う項目だけ）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rec {
    pub t0: i64,
    pub t1: i64,
    pub bands: f64,
    pub shaped: f64,
    pub fill: f64,
    pub layout: f64,
    pub layout_n: f64,
    pub effects: f64,
    pub effects_set: f64,
    pub draw: f64,
    pub xlate: f64,
    pub glyph: f64,
    pub glyph_n: f64,
    pub blit: f64,
    pub flush: f64,
    pub prep: f64,
    pub calib: f64,
    pub cyc: f64,
}

/// `"key":` の直後の数値の文字列
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\":");
    let i = line.find(&pat)? + pat.len();
    let rest = &line[i..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// 記録の JSON Lines → (記録, dropped)。読めない行は捨てる
pub fn parse_paint_log(text: &str) -> (Vec<Rec>, u64) {
    let mut recs = Vec::new();
    let mut dropped = 0;
    for line in text.lines() {
        if let Some(d) = field(line, "dropped") {
            dropped = d.parse().unwrap_or(0);
            continue;
        }
        let i = |k: &str| field(line, k).and_then(|v| v.parse::<i64>().ok());
        let f = |k: &str| {
            field(line, k)
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        let (Some(t0), Some(t1)) = (i("t0"), i("t1")) else {
            continue;
        };
        recs.push(Rec {
            t0,
            t1,
            bands: f("bands"),
            shaped: f("shaped"),
            fill: f("fill_us"),
            layout: f("layout_us"),
            layout_n: f("layout_n"),
            effects: f("effects_us"),
            effects_set: f("effects_set"),
            draw: f("draw_us"),
            xlate: f("xlate_us"),
            glyph: f("glyph_us"),
            glyph_n: f("glyph_n"),
            blit: f("blit_us"),
            flush: f("flush_us"),
            prep: f("prep_us"),
            calib: f("calib_us"),
            cyc: f("cyc"),
        });
    }
    (recs, dropped)
}

// ---------------------------------------------------------------------------------------------
// 集計（contracts/perf-cli.md §2 の規則 1〜6）

/// 規則 1：入力 `(recv, done)` ごとに `t1 == done` の記録の番号
pub fn pair(inputs: &[(i64, i64)], recs: &[Rec]) -> Vec<Option<usize>> {
    inputs
        .iter()
        .map(|&(_, done)| recs.iter().position(|r| r.t1 == done))
        .collect()
}

/// 規則 2：前の描き直しの途中に届いた、または次の描き直しの前に別の入力が続いた入力
pub fn queued(inputs: &[(i64, i64)], recs: &[Rec]) -> Vec<bool> {
    inputs
        .iter()
        .map(|&(recv, _)| {
            let prev = recs.iter().filter(|r| r.t0 <= recv).max_by_key(|r| r.t0);
            if prev.is_some_and(|p| recv <= p.t1) {
                return true;
            }
            let next_t0 = recs
                .iter()
                .filter(|r| r.t0 > recv)
                .map(|r| r.t0)
                .min()
                .unwrap_or(i64::MAX);
            inputs.iter().any(|&(r2, _)| r2 > recv && r2 < next_t0)
        })
        .collect()
}

/// 規則 3：中央値の 2 倍を超える描き直しの時間
pub fn is_slow(dur: f64, median_dur: f64) -> bool {
    dur > 2.0 * median_dur
}

/// 規則 4：CPU で動いていた割合（`f` は記録の cyc ÷ 時間の最大）
pub fn run_frac(cyc: f64, dur: f64, f: f64) -> f64 {
    if dur <= 0.0 || f <= 0.0 {
        f64::NAN
    } else {
        cyc / (dur * f)
    }
}

/// 同順位は平均の順位（1 始まり）
fn ranks(v: &[f64]) -> Vec<f64> {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    idx.sort_by(|&a, &b| v[a].total_cmp(&v[b]));
    let mut r = vec![0.0; v.len()];
    let mut i = 0;
    while i < idx.len() {
        let mut j = i;
        while j + 1 < idx.len() && v[idx[j + 1]] == v[idx[i]] {
            j += 1;
        }
        let avg = (i + j) as f64 / 2.0 + 1.0;
        for k in i..=j {
            r[idx[k]] = avg;
        }
        i = j + 1;
    }
    r
}

/// 規則 5：スピアマンの順位相関（2 件未満・分散 0 は NaN）
pub fn spearman(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len().min(b.len());
    if n < 2 {
        return f64::NAN;
    }
    let (ra, rb) = (ranks(&a[..n]), ranks(&b[..n]));
    let mean = (n as f64 + 1.0) / 2.0;
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (x, y) = (ra[i] - mean, rb[i] - mean);
        sab += x * y;
        saa += x * x;
        sbb += y * y;
    }
    if saa == 0.0 || sbb == 0.0 {
        f64::NAN
    } else {
        sab / (saa * sbb).sqrt()
    }
}

/// 段階の中央値（`fast`・`slow` の 1 つ分）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stages {
    pub total: f64,
    pub ui: f64,
    pub fill: f64,
    pub layout: f64,
    pub effects: f64,
    pub draw: f64,
    pub xlate: f64,
    pub glyph: f64,
    pub blit: f64,
    pub flush: f64,
    pub prep: f64,
    pub calib: f64,
    pub run: f64,
    pub bands: f64,
    pub shaped: f64,
    pub glyph_n: f64,
    pub effects_set: f64,
    pub layout_n: f64,
}

impl Stages {
    /// `ratio` の対象（total〜calib）
    fn timed(&self) -> [f64; 12] {
        [
            self.total,
            self.ui,
            self.fill,
            self.layout,
            self.effects,
            self.draw,
            self.xlate,
            self.glyph,
            self.blit,
            self.flush,
            self.prep,
            self.calib,
        ]
    }

    fn json(&self) -> String {
        let t = self.timed();
        let names = [
            "total", "ui", "fill", "layout", "effects", "draw", "xlate", "glyph", "blit", "flush",
            "prep", "calib",
        ];
        let mut parts: Vec<String> = names
            .iter()
            .zip(t)
            .map(|(k, v)| format!("\"{k}\":{}", json_num(v)))
            .collect();
        for (k, v) in [
            ("run", self.run),
            ("bands", self.bands),
            ("shaped", self.shaped),
            ("glyph_n", self.glyph_n),
            ("effects_set", self.effects_set),
            ("layout_n", self.layout_n),
        ] {
            parts.push(format!("\"{k}\":{}", json_num(v)));
        }
        format!("{{{}}}", parts.join(","))
    }
}

/// 記録 1 件の時間（µs）
fn dur_us(r: &Rec, freq: i64) -> f64 {
    (r.t1 - r.t0) as f64 * 1e6 / freq.max(1) as f64
}

/// 記録の集合の段階別の中央値
fn stages(rs: &[&Rec], freq: i64, f: f64) -> Option<Stages> {
    if rs.is_empty() {
        return None;
    }
    let m = |g: &dyn Fn(&Rec) -> f64| median(&rs.iter().map(|r| g(r)).collect::<Vec<_>>()).unwrap();
    let ui = |r: &Rec| {
        (dur_us(r, freq)
            - r.fill
            - r.layout
            - r.effects
            - r.draw
            - r.blit
            - r.flush
            - r.prep
            - r.calib)
            .max(0.0)
    };
    Some(Stages {
        total: m(&|r| dur_us(r, freq)),
        ui: m(&ui),
        fill: m(&|r| r.fill),
        layout: m(&|r| r.layout),
        effects: m(&|r| r.effects),
        draw: m(&|r| r.draw),
        xlate: m(&|r| r.xlate),
        glyph: m(&|r| r.glyph),
        blit: m(&|r| r.blit),
        flush: m(&|r| r.flush),
        prep: m(&|r| r.prep),
        calib: m(&|r| r.calib),
        run: m(&|r| run_frac(r.cyc, (r.t1 - r.t0) as f64, f)),
        bands: m(&|r| r.bands),
        shaped: m(&|r| r.shaped),
        glyph_n: m(&|r| r.glyph_n),
        effects_set: m(&|r| r.effects_set),
        layout_n: m(&|r| r.layout_n),
    })
}

/// `paintprof` の出力
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub scenario: Scenario,
    pub warm: Warm,
    pub gap_ms: u64,
    pub dup: bool,
    pub samples: usize,
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
    pub queued: usize,
    pub p95_unqueued: f64,
    pub slow_frac: f64,
    pub fast: Option<Stages>,
    pub slow: Option<Stages>,
    pub calib_corr: f64,
    pub gdi: (u32, u32),
}

impl Report {
    pub fn json(&self) -> String {
        let st = |s: &Option<Stages>| s.as_ref().map_or("null".to_string(), Stages::json);
        let ratio = match (&self.fast, &self.slow) {
            (Some(f), Some(s)) => {
                let names = [
                    "total", "ui", "fill", "layout", "effects", "draw", "xlate", "glyph", "blit",
                    "flush", "prep", "calib",
                ];
                let parts: Vec<String> = names
                    .iter()
                    .zip(f.timed().iter().zip(s.timed()))
                    .map(|(k, (a, b))| {
                        let v = if *a > 0.0 { b / a } else { f64::NAN };
                        format!("\"{k}\":{}", json_num(v))
                    })
                    .collect();
                format!("{{{}}}", parts.join(","))
            }
            _ => "null".to_string(),
        };
        format!(
            "{{\"kind\":\"paintprof\",\"scenario\":{},\"warm\":{},\"gap_ms\":{},\"dup\":{},\"samples\":{},\"latency\":{{\"p50\":{},\"p95\":{},\"max\":{}}},\"queued\":{},\"p95_unqueued\":{},\"slow_frac\":{},\"fast\":{},\"slow\":{},\"ratio\":{},\"calib_corr\":{},\"gdi_objects\":[{},{}],\"pass\":null}}",
            json_str(self.scenario.name()),
            json_str(self.warm.name()),
            self.gap_ms,
            self.dup,
            self.samples,
            json_num(self.p50),
            json_num(self.p95),
            json_num(self.max),
            self.queued,
            json_num(self.p95_unqueued),
            json_num(self.slow_frac),
            st(&self.fast),
            st(&self.slow),
            ratio,
            json_num(self.calib_corr),
            self.gdi.0,
            self.gdi.1,
        )
    }
}

/// 入力ログ（窓の中の分）と記録から集計する
#[allow(clippy::too_many_arguments)]
pub fn aggregate(
    args: &Args,
    gap_ms: u64,
    dup: bool,
    freq: i64,
    inputs: &[(i64, i64)],
    recs: &[Rec],
    gdi: (u32, u32),
) -> Result<Report, String> {
    if inputs.is_empty() {
        return Err("the input log has no samples in the measurement window".into());
    }
    let ms = |&(r, d): &(i64, i64)| (d - r) as f64 * 1000.0 / freq.max(1) as f64;
    let lat: Vec<f64> = inputs.iter().map(ms).collect();
    let q = queued(inputs, recs);
    let unq: Vec<f64> = inputs
        .iter()
        .zip(&q)
        .filter(|(_, q)| !**q)
        .map(|(i, _)| ms(i))
        .collect();
    let mut idx: Vec<usize> = pair(inputs, recs).into_iter().flatten().collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.is_empty() {
        return Err("no input could be paired with a paint record (empty paint log?)".into());
    }
    let paired: Vec<&Rec> = idx.iter().map(|&i| &recs[i]).collect();
    let durs: Vec<f64> = paired.iter().map(|r| dur_us(r, freq)).collect();
    let med = median(&durs).unwrap_or(0.0);
    let f = paired
        .iter()
        .filter(|r| r.t1 > r.t0)
        .map(|r| r.cyc / (r.t1 - r.t0) as f64)
        .fold(0.0, f64::max);
    let (slow, fast): (Vec<&Rec>, Vec<&Rec>) =
        paired.iter().partition(|r| is_slow(dur_us(r, freq), med));
    let calib: Vec<f64> = paired.iter().map(|r| r.calib).collect();
    let p = |v: &[f64], n| percentile(v, n).unwrap_or(f64::NAN);
    Ok(Report {
        scenario: args.scenario,
        warm: args.warm,
        gap_ms,
        dup,
        samples: args.samples,
        p50: p(&lat, 50),
        p95: p(&lat, 95),
        max: p(&lat, 100),
        queued: q.iter().filter(|q| **q).count(),
        p95_unqueued: p(&unq, 95),
        slow_frac: slow.len() as f64 / paired.len() as f64,
        fast: stages(&fast, freq, f),
        slow: stages(&slow, freq, f),
        calib_corr: spearman(&calib, &durs),
        gdi,
    })
}

// ---------------------------------------------------------------------------------------------
// --warm：CPU の固定と空回し（測定ツールの中だけ）

/// コアごとの論理 CPU のマスク（グループ 0）→ (IDE, 同じコアのもう 1 つ, 別のコア)。
/// 2 論理 CPU のコアが無ければ sibling は None
pub fn pick_cpus(cores: &[u64]) -> Option<(u32, Option<u32>, u32)> {
    let smt: Vec<usize> = (0..cores.len())
        .filter(|&i| cores[i].count_ones() == 2)
        .collect();
    let low = |m: u64| m.trailing_zeros();
    if !smt.is_empty() {
        let c = if smt.len() >= 2 { smt[1] } else { smt[0] };
        let ide = low(cores[c]);
        let sib = low(cores[c] & !(1u64 << ide));
        // 別のコア：2 つ以上離れた SMT のコア（無ければ別の任意のコア）
        let other = smt
            .iter()
            .copied()
            .find(|&i| i >= c + 2)
            .or_else(|| smt.iter().copied().find(|&i| i != c))
            .or_else(|| (0..cores.len()).find(|&i| i != c && cores[i] != 0))
            .map(|i| low(cores[i]))?;
        return Some((ide, Some(sib), other));
    }
    let nz: Vec<usize> = (0..cores.len()).filter(|&i| cores[i] != 0).collect();
    if nz.len() < 2 {
        return None;
    }
    Some((low(cores[nz[1]]), None, low(cores[nz[nz.len() - 1]])))
}

/// `GetLogicalProcessorInformationEx(RelationProcessorCore)` のグループ 0 のマスク
fn core_masks() -> Vec<u64> {
    let mut len = 0u32;
    unsafe {
        let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len);
    }
    if len == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u8; len as usize];
    let ok = unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(buf.as_mut_ptr() as *mut SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX),
            &mut len,
        )
    };
    if ok.is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() <= len as usize {
        // SAFETY: 範囲内のバッファを API の構造体として読む（`Size` で次へ進む）
        let e = unsafe {
            std::ptr::read_unaligned(
                buf.as_ptr().add(off) as *const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX
            )
        };
        if e.Size == 0 {
            break;
        }
        if e.Relationship == RelationProcessorCore {
            let p = unsafe { e.Anonymous.Processor };
            if p.GroupMask[0].Group == 0 {
                out.push(p.GroupMask[0].Mask as u64);
            }
        }
        off += e.Size as usize;
    }
    out
}

/// 空回しのスレッド（`Drop` で必ず止める）
struct Spinner {
    stop: Arc<AtomicBool>,
    th: Option<JoinHandle<()>>,
}

impl Spinner {
    fn start(cpu: u32) -> Spinner {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let th = std::thread::spawn(move || {
            unsafe {
                SetThreadAffinityMask(GetCurrentThread(), 1usize << cpu);
            }
            let mut x = 1u64;
            while !s.load(Ordering::Relaxed) {
                for _ in 0..1000 {
                    x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
                    std::hint::spin_loop();
                }
            }
            std::hint::black_box(x);
        });
        Spinner { stop, th: Some(th) }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.th.take() {
            let _ = t.join();
        }
    }
}

/// 測定の直前の処理：GDI オブジェクトの数を読み、`--warm` の固定・空回しを始める。
/// `findperf`・`latency --page`・`--tab-switch` の `--warm` も使う（PO 判断 2026-12-01：描画の速さの予算は
/// CPU を温めた条件で判定する）。空回しは測定ツールの中だけで、`Drop` で止まる
pub(crate) struct Warmer {
    warm: Warm,
    cpus: Option<(u32, Option<u32>, u32)>,
    gdi_before: u32,
    spinner: Option<Spinner>,
    pub(crate) error: Option<String>,
    /// `before` の前の IDE の CPU のマスク（`after` で戻す）
    saved_mask: Option<usize>,
}

impl Warmer {
    pub(crate) fn new(warm: Warm) -> Result<Warmer, String> {
        let cpus = if warm == Warm::None {
            None
        } else {
            let c = pick_cpus(&core_masks()).ok_or("could not choose logical CPUs for --warm")?;
            if warm == Warm::Sibling && c.1.is_none() {
                return Err("--warm sibling needs a core with two logical CPUs".into());
            }
            Some(c)
        };
        Ok(Warmer {
            warm,
            cpus,
            gdi_before: 0,
            spinner: None,
            error: None,
            saved_mask: None,
        })
    }

    pub(crate) fn before(&mut self, process: HANDLE) {
        self.gdi_before = unsafe { GetGuiResources(process, GR_GDIOBJECTS) };
        let Some((ide, sib, other)) = self.cpus else {
            return;
        };
        let (mut pm, mut sm) = (0usize, 0usize);
        if unsafe { GetProcessAffinityMask(process, &mut pm, &mut sm) }.is_ok() && pm != 0 {
            self.saved_mask = Some(pm);
        }
        if let Err(e) = unsafe { SetProcessAffinityMask(process, 1usize << ide) } {
            self.error = Some(format!("SetProcessAffinityMask: {e}"));
            return;
        }
        let spin = match self.warm {
            Warm::Sibling => sib,
            Warm::Other => Some(other),
            _ => None,
        };
        self.spinner = spin.map(Spinner::start);
    }

    /// 空回しを止め、IDE の CPU のマスクを `before` の前に戻す（findperf：sync の区間の後）
    pub(crate) fn after(&mut self, process: HANDLE) {
        self.spinner = None;
        if let Some(m) = self.saved_mask.take()
            && let Err(e) = unsafe { SetProcessAffinityMask(process, m) }
        {
            self.error
                .get_or_insert(format!("SetProcessAffinityMask (restore): {e}"));
        }
    }
}

/// 受入のコマンド（findperf・latency）の 1 行 JSON に `"warm"` を足す（`none` のときは出力を変えない）
pub fn with_warm(json: &str, warm: Warm) -> String {
    match (warm, json.strip_suffix('}')) {
        (Warm::None, _) | (_, None) => json.to_string(),
        (w, Some(head)) => format!("{head},\"warm\":{}}}", json_str(w.name())),
    }
}

// ---------------------------------------------------------------------------------------------
// 実行

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ulide-paintprof-{}-{name}", std::process::id()))
}

/// 測る。測れなければ Err（終了コード 2）
pub fn run(args: &Args, exe: &Path) -> Result<Report, String> {
    let in_log = temp("input.json");
    let paint_log = temp("paint.jsonl");
    let _ = std::fs::remove_file(&in_log);
    let _ = std::fs::remove_file(&paint_log);
    let r = run_inner(args, exe, &in_log, &paint_log);
    let _ = std::fs::remove_file(&in_log);
    let _ = std::fs::remove_file(&paint_log);
    r
}

fn run_inner(args: &Args, exe: &Path, in_log: &Path, paint_log: &Path) -> Result<Report, String> {
    let in_s = in_log.to_string_lossy().into_owned();
    let pl_s = paint_log.to_string_lossy().into_owned();
    let env = [
        (proc::INPUT_LOG_ENV, in_s.as_str()),
        (proc::PAINT_LOG_ENV, pl_s.as_str()),
    ];
    let mut warmer = Warmer::new(args.warm)?;
    let gap_ms = args.gap.unwrap_or(args.scenario.default_gap());
    let dup = args.scenario != Scenario::Find && !args.no_dup;
    let (from, to, gdi_after) = match args.scenario {
        Scenario::Find => {
            let ed = findperf::launch_sync(exe, &env)?;
            let plan = findperf::plan_inputs(args.samples);
            let h = ed.ide.process_handle();
            let r = findperf::sync_scenario(&ed, &plan, Duration::from_millis(gap_ms), &mut || {
                warmer.before(h)
            });
            let gdi = unsafe { GetGuiResources(h, GR_GDIOBJECTS) };
            warmer.spinner = None;
            ed.finish();
            let (from, to) = r?;
            (from, to, gdi)
        }
        Scenario::Page | Scenario::Tab | Scenario::Type => {
            let mut ide = proc::launch_with_env(exe, &env)?;
            let r = {
                let mut opts = SampleOpts {
                    gap_ms: args.gap,
                    dup,
                    before_samples: Some(Box::new(|i: &Ide| warmer.before(i.process_handle()))),
                    setup: None,
                };
                if args.scenario == Scenario::Page {
                    latency::page_scenario(&mut ide, args.samples, &mut opts)
                } else if args.scenario == Scenario::Type {
                    latency::type_scenario(&mut ide, args.samples, &mut opts)
                } else {
                    latency::tab_scenario(&mut ide, args.samples, &mut opts)
                }
            };
            let gdi = unsafe { GetGuiResources(ide.process_handle(), GR_GDIOBJECTS) };
            warmer.spinner = None;
            if !ide.close() {
                eprintln!(
                    "paintprof: the IDE did not exit in time (terminated); logs may be missing"
                );
            }
            let s = r?;
            (s.from, s.to, gdi)
        }
    };
    if let Some(e) = warmer.error.take() {
        return Err(e);
    }
    let text = std::fs::read_to_string(in_log)
        .map_err(|e| format!("input log not written ({}): {e}", in_log.display()))?;
    let (freq, entries) = latency::parse_input_log(&text).ok_or("input log could not be parsed")?;
    let inputs: Vec<(i64, i64)> = entries
        .into_iter()
        .filter(|&(r, _)| r >= from && r <= to)
        .collect();
    let ptext = std::fs::read_to_string(paint_log)
        .map_err(|e| format!("paint log not written ({}): {e}", paint_log.display()))?;
    let (recs, dropped) = parse_paint_log(&ptext);
    if recs.is_empty() {
        return Err("the paint log is empty".into());
    }
    if dropped > 0 {
        eprintln!("paintprof: {dropped} paint records were dropped (cap)");
    }
    let rep = aggregate(
        args,
        gap_ms,
        dup,
        freq,
        &inputs,
        &recs,
        (warmer.gdi_before, gdi_after),
    )?;
    let fs = |s: &Option<Stages>| s.as_ref().map_or(f64::NAN, |s| s.total / 1000.0);
    eprintln!(
        "paintprof {} warm {}: p50 {:.2} p95 {:.2} max {:.2} ms; fast total {:.2} ms, slow total {:.2} ms, slow_frac {:.2}, queued {}, calib_corr {:.2}",
        rep.scenario.name(),
        rep.warm.name(),
        rep.p50,
        rep.p95,
        rep.max,
        fs(&rep.fast),
        fs(&rep.slow),
        rep.slow_frac,
        rep.queued,
        rep.calib_corr
    );
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(t0: i64, t1: i64) -> Rec {
        Rec {
            t0,
            t1,
            ..Rec::default()
        }
    }

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // DP15：2 つの入力が同じ記録と組になる
    #[test]
    fn dp15_pairs_inputs_with_records() {
        let recs = [rec(10, 20), rec(30, 40)];
        let inputs = [(5, 20), (25, 40), (27, 40)];
        assert_eq!(pair(&inputs, &recs), vec![Some(0), Some(1), Some(1)]);
    }

    // DP16・DP17：待ち行列
    #[test]
    fn dp16_dp17_queued() {
        let recs = [rec(10, 20), rec(30, 40)];
        // DP16：前の記録の t0〜t1 の間
        assert_eq!(queued(&[(15, 40)], &recs), vec![true]);
        // DP17：描き直しの後、次の描き直しの前に 2 つ目の入力 → 1 つ目が queued
        assert_eq!(queued(&[(22, 40), (25, 40)], &recs), vec![true, false]);
        // 1 つだけなら待たない
        assert_eq!(queued(&[(22, 40)], &recs), vec![false]);
    }

    // DP18：中央値の 2 倍を超えたら遅い
    #[test]
    fn dp18_slow_threshold() {
        assert!(is_slow(10.1, 5.0));
        assert!(!is_slow(9.9, 5.0));
    }

    // DP19：CPU で動いていた割合
    #[test]
    fn dp19_run_fraction() {
        assert!((run_frac(1.25e3, 1.0, 2.5e3) - 0.5).abs() < 1e-12);
        assert!(run_frac(1.0, 0.0, 1.0).is_nan());
    }

    // DP20：順位相関
    #[test]
    fn dp20_spearman() {
        let x = [1.0, 2.0, 3.0, 4.0];
        assert!((spearman(&x, &[10.0, 20.0, 30.0, 40.0]) - 1.0).abs() < 1e-12);
        assert!((spearman(&x, &[4.0, 3.0, 2.0, 1.0]) + 1.0).abs() < 1e-12);
        assert!(spearman(&x, &[1.0, 1.0, 1.0, 1.0]).is_nan());
    }

    // DP21：引数
    #[test]
    fn dp21_args() {
        assert!(parse_args(&a(&[])).is_err());
        assert!(parse_args(&a(&["--scenario", "page", "--warm", "foo"])).is_err());
        assert!(parse_args(&a(&["--scenario", "page", "--gap", "0"])).is_err());
        let ok = parse_args(&a(&["--scenario", "find", "--no-dup"]))
            .unwrap()
            .unwrap();
        assert_eq!(ok.scenario, Scenario::Find);
        assert!(ok.no_dup);
        let ok = parse_args(&a(&[
            "--scenario",
            "tab",
            "--samples",
            "7",
            "--gap",
            "30",
            "--warm",
            "sibling",
            "--exe",
            "x.exe",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(
            ok,
            Args {
                scenario: Scenario::Tab,
                samples: 7,
                gap: Some(30),
                warm: Warm::Sibling,
                no_dup: false,
                exe: Some("x.exe".into()),
            }
        );
        assert!(parse_args(&a(&["--scenario", "x"])).is_err());
    }

    // DP22：JSON のキーの順
    #[test]
    fn dp22_report_json() {
        let s = Stages {
            total: 2.0,
            ..Stages::default()
        };
        let r = Report {
            scenario: Scenario::Find,
            warm: Warm::None,
            gap_ms: 30,
            dup: false,
            samples: 100,
            p50: 1.0,
            p95: 2.0,
            max: 3.0,
            queued: 4,
            p95_unqueued: 1.5,
            slow_frac: 0.25,
            fast: Some(s.clone()),
            slow: Some(Stages {
                total: 4.0,
                ..Stages::default()
            }),
            calib_corr: 0.5,
            gdi: (10, 11),
        };
        let j = r.json();
        let keys = [
            "kind",
            "scenario",
            "warm",
            "gap_ms",
            "dup",
            "samples",
            "latency",
            "queued",
            "p95_unqueued",
            "slow_frac",
            "fast",
            "slow",
            "ratio",
            "calib_corr",
            "gdi_objects",
            "pass",
        ];
        let mut at = 0;
        for k in keys {
            at += j[at..].find(&format!("\"{k}\":")).expect(k);
        }
        assert!(j.starts_with("{\"kind\":\"paintprof\",\"scenario\":\"find\""));
        assert!(j.ends_with("\"gdi_objects\":[10,11],\"pass\":null}"));
        assert!(j.contains("\"ratio\":{\"total\":2.00,"));
        let fj = s.json();
        let mut at = 0;
        for k in [
            "total",
            "ui",
            "fill",
            "layout",
            "effects",
            "draw",
            "xlate",
            "glyph",
            "blit",
            "flush",
            "prep",
            "calib",
            "run",
            "bands",
            "shaped",
            "glyph_n",
            "effects_set",
            "layout_n",
        ] {
            at += fj[at..].find(&format!("\"{k}\":")).expect(k);
        }
        let none = Report {
            slow: None,
            ..r.clone()
        };
        assert!(none.json().contains("\"slow\":null,\"ratio\":null"));
    }

    // DP23：論理 CPU の組
    #[test]
    fn dp23_pick_cpus() {
        let six: Vec<u64> = (0..6).map(|i| 0b11u64 << (2 * i)).collect();
        assert_eq!(pick_cpus(&six), Some((2, Some(3), 6)));
        // P コア 6×2 ＋ E コア 4×1（12〜15）
        let mut hy = six.clone();
        hy.extend((12..16).map(|i| 1u64 << i));
        assert_eq!(pick_cpus(&hy), Some((2, Some(3), 6)));
        // SMT なし
        let single: Vec<u64> = (0..4).map(|i| 1u64 << i).collect();
        let (ide, sib, other) = pick_cpus(&single).unwrap();
        assert_eq!((ide, sib), (1, None));
        assert_ne!(ide, other);
        assert_eq!(pick_cpus(&[1]), None);
    }

    #[test]
    fn parses_paint_log_lines_and_dropped() {
        let t = "{\"t0\":100,\"t1\":250,\"key\":90,\"key_us\":3,\"bands\":6,\"shaped\":88,\"fill_n\":1,\"fill_us\":41,\"layout_n\":2,\"layout_us\":7,\"effects_n\":0,\"effects_us\":0,\"effects_set\":0,\"draw_n\":88,\"draw_us\":2100,\"xlate_n\":88,\"xlate_us\":380,\"xlate_skip\":0,\"glyph_n\":88,\"glyph_us\":1500,\"blit_n\":6,\"blit_us\":350,\"flush_us\":40,\"prep_us\":0,\"brush_new\":0,\"pen_new\":0,\"calib_us\":21.40,\"cyc\":12345678}\nbad\n{\"dropped\":3}\n";
        let (r, d) = parse_paint_log(t);
        assert_eq!(d, 3);
        assert_eq!(r.len(), 1);
        let x = &r[0];
        assert_eq!((x.t0, x.t1), (100, 250));
        assert_eq!(
            (x.bands, x.layout_n, x.fill, x.draw),
            (6.0, 2.0, 41.0, 2100.0)
        );
        assert_eq!((x.calib, x.cyc), (21.4, 12345678.0));
    }

    #[test]
    fn aggregate_splits_fast_and_slow() {
        let args = parse_args(&a(&["--scenario", "page"])).unwrap().unwrap();
        // freq 1e6（1 tick = 1 µs）：4 つの 5 ms と 1 つの 20 ms
        let mut recs: Vec<Rec> = (0..5)
            .map(|i| Rec {
                cyc: 5000.0,
                ..rec(i * 100_000, i * 100_000 + 5000)
            })
            .collect();
        recs[4].t1 = recs[4].t0 + 20_000;
        recs[4].cyc = 10_000.0;
        let inputs: Vec<(i64, i64)> = recs.iter().map(|r| (r.t0 - 1000, r.t1)).collect();
        let rep = aggregate(&args, 200, true, 1_000_000, &inputs, &recs, (1, 1)).unwrap();
        assert_eq!(rep.slow_frac, 0.2);
        assert_eq!(rep.fast.as_ref().unwrap().total, 5000.0);
        assert_eq!(rep.slow.as_ref().unwrap().total, 20_000.0);
        assert!((rep.slow.as_ref().unwrap().run - 0.5).abs() < 1e-9);
        assert_eq!(rep.queued, 0);
        assert!((rep.p50 - 6.0).abs() < 1e-9);
    }
}
