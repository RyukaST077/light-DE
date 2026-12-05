//! 性能の統計と判定（M-038 §4.1〜4.4、BRL-018、TBL-005 §2.5・§2.6）。純粋関数だけ（OS・git に触れない）。
//!
//! harness が `RawMetric` を作り、`judge_metric` で `Metric` にし、`overall` で全体の判定を出す。

#![allow(dead_code)] // harness が使う（T006）

use crate::report::{median, percentile};

/// 回帰とみなす悪化の割合（BRL-018：+10% 超）。浮動小数点の誤差で「ちょうど +10%」が超過にならないよう余裕を持たせる
const REGRESSION_RATIO: f64 = 0.10;
const EPS: f64 = 1e-9;
/// 時間系で p95 も回帰に使う最小の標本数（ASM-051 の補足：2026-12-05 PO 判断）。20 回の p95 は最近傍順位で
/// 「2 番目に遅い値」になり、外れ値 1 つで +20% 動く。起動・開く（20 回）は中央値だけで見る
const P95_REGRESSION_MIN_N: u32 = 100;

/// 小数 3 桁へ丸める
pub fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// 標本の統計（小数 3 桁）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub median: f64,
    pub p95: f64,
    pub max: f64,
    pub mean: f64,
}

/// 標本の統計。空なら None。p95 は最近傍順位（M-58）
pub fn stats(samples: &[f64]) -> Option<Stats> {
    let med = median(samples)?;
    let p95 = percentile(samples, 95)?;
    let max = samples.iter().copied().fold(f64::MIN, f64::max);
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;
    Some(Stats {
        median: round3(med),
        p95: round3(p95),
        max: round3(max),
        mean: round3(mean),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Ms,
    Mb,
    Pct,
    Bytes,
    Ratio,
    Count,
}

impl Unit {
    pub fn as_str(self) -> &'static str {
        match self {
            Unit::Ms => "ms",
            Unit::Mb => "mb",
            Unit::Pct => "pct",
            Unit::Bytes => "bytes",
            Unit::Ratio => "ratio",
            Unit::Count => "count",
        }
    }
}

/// 判定に使う値
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueOf {
    Median,
    P95,
    Max,
    Value,
}

impl ValueOf {
    pub fn as_str(self) -> &'static str {
        match self {
            ValueOf::Median => "median",
            ValueOf::P95 => "p95",
            ValueOf::Max => "max",
            ValueOf::Value => "value",
        }
    }
}

/// 指標の定義（TBL-005 §2.6）
#[derive(Clone, Copy, Debug)]
pub struct MetricDef {
    pub metric: &'static str,
    pub unit: Unit,
    pub value_of: ValueOf,
    pub budget: Option<f64>,
    /// 時間系：median・p95 が必須、p95 > median×2 は判定不能、回帰は median と p95（標本 100 以上のとき）で見る
    pub time_based: bool,
}

const fn d(
    metric: &'static str,
    unit: Unit,
    value_of: ValueOf,
    budget: Option<f64>,
    time_based: bool,
) -> MetricDef {
    MetricDef {
        metric,
        unit,
        value_of,
        budget,
        time_based,
    }
}

/// 指標の静的表（17 行。M-038 §5 の 16 行は `soak_mem_ratio` を含めない誤記：data-model §1.1）
pub static METRICS: [MetricDef; 17] = [
    d(
        "startup_cold_ms",
        Unit::Ms,
        ValueOf::Median,
        Some(100.0),
        true,
    ),
    d("startup_warm_ms", Unit::Ms, ValueOf::Median, None, true),
    d(
        "idle_private_ws_mb",
        Unit::Mb,
        ValueOf::Max,
        Some(30.0),
        false,
    ),
    d("idle_commit_mb", Unit::Mb, ValueOf::Max, None, false),
    d("gpu_mem_mb", Unit::Mb, ValueOf::Max, None, false),
    d(
        "exe_size_bytes",
        Unit::Bytes,
        ValueOf::Value,
        Some(10_000_000.0),
        false,
    ),
    d("idle_cpu_pct", Unit::Pct, ValueOf::Value, Some(0.1), false),
    d("input_latency_ms", Unit::Ms, ValueOf::P95, Some(16.7), true),
    d("input_latency_e2e_ms", Unit::Ms, ValueOf::P95, None, true),
    d(
        "install_size_bytes",
        Unit::Bytes,
        ValueOf::Value,
        Some(20_000_000.0),
        false,
    ),
    d("open_10mb_ms", Unit::Ms, ValueOf::Median, Some(500.0), true),
    d(
        "terminal_mem_delta_mb",
        Unit::Mb,
        ValueOf::Value,
        Some(10.0),
        false,
    ),
    d("shell_mem_mb", Unit::Mb, ValueOf::Value, None, false),
    d(
        "heavy_input_latency_ms",
        Unit::Ms,
        ValueOf::P95,
        Some(100.0),
        true,
    ),
    d(
        "not_responding_count",
        Unit::Count,
        ValueOf::Value,
        Some(0.0),
        false,
    ),
    d("total_mem_mb", Unit::Mb, ValueOf::Max, None, false),
    d(
        "soak_mem_ratio",
        Unit::Ratio,
        ValueOf::Value,
        Some(1.10),
        false,
    ),
];

/// 時間系でも「p95 > median×2 は判定不能」を適用しない（指標, シナリオ）の組（ASM-052 の例外：2026-12-04 PO 判断）。
/// H1 は 10 MB のファイルを読み込んでいる最中の入力なので、ばらつくのは測る対象そのものの性質による
/// （median 1.85・p95 8.09 ms、基準目標 100 ms）。failures ≥ 1、median・p95 の欠けは判定不能のまま。
/// 回帰も median だけで見る（同じ exe で p95 が 4.06 → 6.65 ms と動いた：2026-12-05 PO 判断）
const SPREAD_EXEMPT: [(&str, &str); 1] = [("heavy_input_latency_ms", "H1")];

/// 指標名から定義を引く
pub fn def(metric: &str) -> Option<&'static MetricDef> {
    METRICS.iter().find(|m| m.metric == metric)
}

/// harness が作る測定値（判定前：data-model §1.2）
#[derive(Clone, Debug, PartialEq)]
pub struct RawMetric {
    pub metric: &'static str,
    pub scenario: &'static str,
    pub n: u32,
    pub failures: u32,
    pub median: Option<f64>,
    pub p95: Option<f64>,
    pub max: Option<f64>,
    pub value: Option<f64>,
}

impl RawMetric {
    /// 標本から（median・p95・max を埋める）。標本が空なら値なし
    pub fn from_samples(
        metric: &'static str,
        scenario: &'static str,
        samples: &[f64],
        planned_n: u32,
        failures: u32,
    ) -> Self {
        let s = stats(samples);
        Self {
            metric,
            scenario,
            n: planned_n,
            failures,
            median: s.map(|s| s.median),
            p95: s.map(|s| s.p95),
            max: s.map(|s| s.max),
            value: None,
        }
    }

    /// 単一値（サイズ系・平均系）
    pub fn value(
        metric: &'static str,
        scenario: &'static str,
        v: f64,
        n: u32,
        failures: u32,
    ) -> Self {
        Self {
            metric,
            scenario,
            n,
            failures,
            median: None,
            p95: None,
            max: None,
            value: Some(round3(v)),
        }
    }

    /// 統計値をそのまま
    #[allow(clippy::too_many_arguments)]
    pub fn stat(
        metric: &'static str,
        scenario: &'static str,
        median: Option<f64>,
        p95: Option<f64>,
        max: Option<f64>,
        n: u32,
        failures: u32,
    ) -> Self {
        Self {
            metric,
            scenario,
            n,
            failures,
            median: median.map(round3),
            p95: p95.map(round3),
            max: max.map(round3),
            value: None,
        }
    }

    /// 測れなかった（全試行が失敗）
    pub fn failed(metric: &'static str, scenario: &'static str, n: u32) -> Self {
        Self {
            metric,
            scenario,
            n,
            failures: n,
            median: None,
            p95: None,
            max: None,
            value: None,
        }
    }
}

/// 指標の判定結果。順序は悪さ（`Recorded` は全体の判定に影響しない）
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Res {
    Recorded,
    Pass,
    Regression,
    OverBudget,
    Indeterminate,
}

impl Res {
    pub fn as_str(self) -> &'static str {
        match self {
            Res::Pass => "pass",
            Res::OverBudget => "over_budget",
            Res::Regression => "regression",
            Res::Indeterminate => "indeterminate",
            Res::Recorded => "recorded",
        }
    }

    /// 悪さの順位（大きいほど悪い）
    pub fn severity(self) -> u8 {
        self as u8
    }
}

/// 判定後の指標（TBL-005 §2.5）
#[derive(Clone, Debug, PartialEq)]
pub struct Metric {
    pub metric: &'static str,
    pub scenario: &'static str,
    pub n: u32,
    pub failures: u32,
    pub median: Option<f64>,
    pub p95: Option<f64>,
    pub max: Option<f64>,
    pub value: Option<f64>,
    pub unit: Unit,
    pub result: Res,
    pub budget: Option<f64>,
    pub baseline: Option<f64>,
    pub delta_pct: Option<f64>,
}

/// 基準値の測定行から読んだ、同じ metric・scenario の値
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BaselineMetric {
    pub median: Option<f64>,
    pub p95: Option<f64>,
    pub max: Option<f64>,
    pub value: Option<f64>,
}

fn pick(
    v: ValueOf,
    median: Option<f64>,
    p95: Option<f64>,
    max: Option<f64>,
    value: Option<f64>,
) -> Option<f64> {
    match v {
        ValueOf::Median => median,
        ValueOf::P95 => p95,
        ValueOf::Max => max,
        ValueOf::Value => value,
    }
}

/// 悪化の割合が +10% を超えるか（b ≠ 0 のとき）
fn exceeds(v: f64, b: f64) -> bool {
    (v - b) / b > REGRESSION_RATIO + EPS
}

/// 1 指標の判定（BRL-018：data-model §1.4）
pub fn judge_metric(raw: &RawMetric, base: Option<&BaselineMetric>) -> Metric {
    let mut m = Metric {
        metric: raw.metric,
        scenario: raw.scenario,
        n: raw.n,
        failures: raw.failures,
        median: raw.median,
        p95: raw.p95,
        max: raw.max,
        value: raw.value,
        unit: Unit::Count,
        result: Res::Indeterminate,
        budget: None,
        baseline: None,
        delta_pct: None,
    };
    // 未知の指標は判定できない
    let Some(df) = def(raw.metric) else {
        return m;
    };
    m.unit = df.unit;
    m.budget = df.budget;

    // 基準値との比較に使う値（時間系は median）
    let cmp_of = |median, p95, max, value| {
        if df.time_based {
            median
        } else {
            pick(df.value_of, median, p95, max, value)
        }
    };
    let v_cmp = cmp_of(raw.median, raw.p95, raw.max, raw.value);
    let b_cmp = base.and_then(|b| cmp_of(b.median, b.p95, b.max, b.value));
    m.baseline = b_cmp.map(round3);
    if let (Some(v), Some(b)) = (v_cmp, b_cmp)
        && b != 0.0
    {
        m.delta_pct = Some(round1((v - b) / b * 100.0));
    }

    // 1. 基準目標なし：記録のみ
    let Some(budget) = df.budget else {
        m.result = Res::Recorded;
        return m;
    };
    // 2. 判定不能
    let judged = pick(df.value_of, raw.median, raw.p95, raw.max, raw.value);
    let spread_exempt = SPREAD_EXEMPT.contains(&(raw.metric, raw.scenario));
    let unstable = df.time_based
        && match (raw.median, raw.p95) {
            (Some(med), Some(p95)) => !spread_exempt && p95 > med * 2.0,
            _ => true,
        };
    let Some(v) = judged else {
        return m;
    };
    if raw.failures >= 1 || unstable {
        return m;
    }
    // 3. 基準目標を超えた
    if v > budget {
        m.result = Res::OverBudget;
        return m;
    }
    // 4. 回帰
    if let Some(b) = base {
        let regress = |cur: Option<f64>, old: Option<f64>| match (cur, old) {
            (Some(c), Some(o)) if o != 0.0 => exceeds(c, o),
            _ => false,
        };
        let r = if df.time_based {
            regress(raw.median, b.median)
                || (raw.n >= P95_REGRESSION_MIN_N && !spread_exempt && regress(raw.p95, b.p95))
        } else {
            regress(judged, pick(df.value_of, b.median, b.p95, b.max, b.value))
        };
        if r {
            m.result = Res::Regression;
            return m;
        }
    }
    m.result = Res::Pass;
    m
}

/// 回帰の再測定（ASM-051 の補足：2026-12-04 PO 判断）。回帰になった指標のシナリオを 1 回測り直した結果 `second` と、
/// 1 回目の判定 `first` から、記録する判定を選ぶ。回帰は 2 回続けて基準値を超えたときだけ。
/// - 1 回目が回帰でなく、2 回目だけ回帰 → 1 回目（1 回しか超えていない）
/// - それ以外 → 2 回目（2 回とも回帰なら回帰。2 回目が合格・超過・判定不能ならその結果）
pub fn confirm_regression(first: &Metric, second: Metric) -> Metric {
    if second.result == Res::Regression && first.result != Res::Regression {
        first.clone()
    } else {
        second
    }
}

/// 全体の判定：`Recorded` を除いた最悪。判定対象が 1 つも無ければ `Indeterminate`
pub fn overall(metrics: &[Metric]) -> Res {
    metrics
        .iter()
        .map(|m| m.result)
        .filter(|r| *r != Res::Recorded)
        .max()
        .unwrap_or(Res::Indeterminate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(metric: &'static str, med: f64, p95: f64) -> RawMetric {
        RawMetric::stat(metric, "S1", Some(med), Some(p95), Some(p95), 20, 0)
    }

    fn val(metric: &'static str, v: f64) -> RawMetric {
        RawMetric::value(metric, "S1", v, 1, 0)
    }

    fn bm(median: Option<f64>, p95: Option<f64>, value: Option<f64>) -> BaselineMetric {
        BaselineMetric {
            median,
            p95,
            max: value,
            value,
        }
    }

    #[test]
    fn metrics_table_is_consistent() {
        assert_eq!(METRICS.len(), 17);
        assert!(def("startup_cold_ms").unwrap().time_based);
        assert_eq!(def("soak_mem_ratio").unwrap().budget, Some(1.10));
        assert!(def("nope").is_none());
        for (i, a) in METRICS.iter().enumerate() {
            assert!(METRICS[i + 1..].iter().all(|b| b.metric != a.metric));
        }
    }

    #[test]
    fn v01_no_budget_is_recorded_with_delta() {
        let b = bm(Some(50.0), Some(60.0), None);
        let m = judge_metric(&time("startup_warm_ms", 55.0, 60.0), Some(&b));
        assert_eq!(m.result, Res::Recorded);
        assert_eq!(m.baseline, Some(50.0));
        assert_eq!(m.delta_pct, Some(10.0));
        assert_eq!(m.budget, None);
    }

    #[test]
    fn v02_failures_indeterminate() {
        let mut r = time("startup_cold_ms", 50.0, 60.0);
        r.failures = 1;
        assert_eq!(judge_metric(&r, None).result, Res::Indeterminate);
        let f = RawMetric::failed("exe_size_bytes", "-", 1);
        assert_eq!(judge_metric(&f, None).result, Res::Indeterminate);
    }

    #[test]
    fn v03_p95_over_twice_median() {
        assert_eq!(
            judge_metric(&time("startup_cold_ms", 40.0, 80.1), None).result,
            Res::Indeterminate
        );
        assert_eq!(
            judge_metric(&time("startup_cold_ms", 40.0, 80.0), None).result,
            Res::Pass
        );
    }

    #[test]
    fn v15_regression_needs_two_consecutive_exceedances() {
        let b = bm(Some(50.0), Some(60.0), None);
        let j = |med: f64| judge_metric(&time("startup_cold_ms", med, med), Some(&b));
        let (pass, reg) = (j(52.0), j(60.0));
        assert_eq!((pass.result, reg.result), (Res::Pass, Res::Regression));
        // 1 回目 回帰 → 2 回目 回帰：回帰（2 回目の値）
        let m = confirm_regression(&reg, j(61.0));
        assert_eq!((m.result, m.median), (Res::Regression, Some(61.0)));
        // 1 回目 回帰 → 2 回目 合格：合格（2 回目の値）
        let m = confirm_regression(&reg, pass.clone());
        assert_eq!((m.result, m.median), (Res::Pass, Some(52.0)));
        // 1 回目 合格（同じシナリオの別の指標）→ 2 回目だけ回帰：1 回目のまま
        let m = confirm_regression(&pass, reg.clone());
        assert_eq!((m.result, m.median), (Res::Pass, Some(52.0)));
        // 2 回目が判定不能・超過ならその結果
        let mut bad = time("startup_cold_ms", 52.0, 52.0);
        bad.failures = 1;
        let ind = judge_metric(&bad, Some(&b));
        assert_eq!(confirm_regression(&reg, ind).result, Res::Indeterminate);
        assert_eq!(confirm_regression(&reg, j(120.0)).result, Res::OverBudget);
    }

    #[test]
    fn v03_h1_heavy_input_is_exempt_from_spread_rule() {
        let h = |sc, med, p95, failures| {
            RawMetric::stat(
                "heavy_input_latency_ms",
                sc,
                Some(med),
                Some(p95),
                Some(p95),
                100,
                failures,
            )
        };
        // H1：p95 が median の 2 倍を超えても予算内なら合格、予算超えは超過
        assert_eq!(
            judge_metric(&h("H1", 1.85, 8.09, 0), None).result,
            Res::Pass
        );
        assert_eq!(
            judge_metric(&h("H1", 1.85, 100.1, 0), None).result,
            Res::OverBudget
        );
        // H1 でも失敗があれば判定不能のまま
        assert_eq!(
            judge_metric(&h("H1", 1.85, 8.09, 1), None).result,
            Res::Indeterminate
        );
        // H1 でも median・p95 が欠ければ判定不能のまま
        let mut miss = h("H1", 1.85, 8.09, 0);
        miss.median = None;
        assert_eq!(judge_metric(&miss, None).result, Res::Indeterminate);
        // H2 は従来どおり
        assert_eq!(
            judge_metric(&h("H2", 0.77, 1.55, 0), None).result,
            Res::Indeterminate
        );
        // H1 の回帰は median だけ：p95 だけの悪化は合格、median の悪化は回帰（2026-12-05 PO 判断）
        let b = bm(Some(1.14), Some(4.06), None);
        assert_eq!(
            judge_metric(&h("H1", 1.06, 6.65, 0), Some(&b)).result,
            Res::Pass
        );
        assert_eq!(
            judge_metric(&h("H1", 1.3, 4.0, 0), Some(&b)).result,
            Res::Regression
        );
        // H2 は p95 も回帰に使う
        let b2 = bm(Some(0.65), Some(1.0), None);
        assert_eq!(
            judge_metric(&h("H2", 0.65, 1.2, 0), Some(&b2)).result,
            Res::Regression
        );
    }

    #[test]
    fn v04_budget_boundary() {
        let cases = [
            ("startup_cold_ms", 100.0, Res::Pass),
            ("startup_cold_ms", 100.001, Res::OverBudget),
            ("idle_private_ws_mb", 30.0, Res::Pass),
            ("exe_size_bytes", 10_000_001.0, Res::OverBudget),
            ("soak_mem_ratio", 1.10, Res::Pass),
            ("soak_mem_ratio", 1.11, Res::OverBudget),
        ];
        for (name, v, want) in cases {
            let raw = if def(name).unwrap().time_based {
                time(name, v, v)
            } else if def(name).unwrap().value_of == ValueOf::Max {
                RawMetric::stat(name, "S1", None, None, Some(v), 1, 0)
            } else {
                val(name, v)
            };
            assert_eq!(judge_metric(&raw, None).result, want, "{name} {v}");
        }
    }

    #[test]
    fn v04_p95_is_judged_for_input_latency() {
        let r = time("input_latency_ms", 10.0, 16.8);
        assert_eq!(judge_metric(&r, None).result, Res::OverBudget);
        let r = time("input_latency_ms", 10.0, 16.7);
        assert_eq!(judge_metric(&r, None).result, Res::Pass);
    }

    #[test]
    fn v05_not_responding() {
        assert_eq!(
            judge_metric(&val("not_responding_count", 1.0), None).result,
            Res::OverBudget
        );
        assert_eq!(
            judge_metric(&val("not_responding_count", 0.0), None).result,
            Res::Pass
        );
    }

    #[test]
    fn v06_median_regression_boundary() {
        let b = bm(Some(50.0), Some(60.0), None);
        // +10% ちょうどは pass
        let m = judge_metric(&time("startup_cold_ms", 55.0, 60.0), Some(&b));
        assert_eq!(m.result, Res::Pass);
        let m = judge_metric(&time("startup_cold_ms", 55.1, 60.0), Some(&b));
        assert_eq!(m.result, Res::Regression);
    }

    #[test]
    fn v07_p95_only_regression() {
        // 標本 100 以上：p95 だけの悪化でも回帰
        let b = bm(Some(5.0), Some(6.0), None);
        let raw = |n| RawMetric::stat("input_latency_ms", "S2", Some(5.0), Some(6.61), None, n, 0);
        let m = judge_metric(&raw(100), Some(&b));
        assert_eq!(m.result, Res::Regression);
        assert_eq!(m.delta_pct, Some(0.0));
        // 標本 100 未満（起動・開くの 20 回）：p95 は回帰に使わない
        assert_eq!(judge_metric(&raw(99), Some(&b)).result, Res::Pass);
        let b = bm(Some(50.0), Some(60.0), None);
        let m = judge_metric(&time("startup_cold_ms", 50.0, 66.1), Some(&b));
        assert_eq!(m.result, Res::Pass);
        // 中央値の回帰は標本数によらない
        let m = judge_metric(&time("startup_cold_ms", 55.1, 60.0), Some(&b));
        assert_eq!(m.result, Res::Regression);
    }

    #[test]
    fn v08_value_regression() {
        let b = bm(None, None, Some(20.0));
        let m = judge_metric(
            &val("terminal_mem_delta_mb", 8.0),
            Some(&bm(None, None, Some(7.0))),
        );
        assert_eq!(m.result, Res::Regression);
        let m = judge_metric(&val("idle_cpu_pct", 0.05), Some(&b));
        assert_eq!(m.result, Res::Pass);
        let max = RawMetric::stat("idle_private_ws_mb", "S1", None, None, Some(28.0), 1, 0);
        let m = judge_metric(&max, Some(&bm(None, None, Some(25.0))));
        assert_eq!(m.result, Res::Regression);
        assert_eq!(m.baseline, Some(25.0));
        assert_eq!(m.delta_pct, Some(12.0));
    }

    #[test]
    fn v09_no_baseline() {
        let m = judge_metric(&time("startup_cold_ms", 50.0, 60.0), None);
        assert_eq!(m.result, Res::Pass);
        assert_eq!(m.baseline, None);
        assert_eq!(m.delta_pct, None);
    }

    #[test]
    fn v10_zero_baseline() {
        let m = judge_metric(
            &val("terminal_mem_delta_mb", 5.0),
            Some(&bm(None, None, Some(0.0))),
        );
        assert_eq!(m.result, Res::Pass);
        assert_eq!(m.baseline, Some(0.0));
        assert_eq!(m.delta_pct, None);
    }

    #[test]
    fn v11_missing_value() {
        let r = RawMetric::stat("startup_cold_ms", "S1", None, Some(60.0), None, 20, 0);
        assert_eq!(judge_metric(&r, None).result, Res::Indeterminate);
        let r = RawMetric::stat("startup_cold_ms", "S1", Some(60.0), None, None, 20, 0);
        assert_eq!(judge_metric(&r, None).result, Res::Indeterminate);
        let r = RawMetric::stat("idle_private_ws_mb", "S1", Some(1.0), None, None, 1, 0);
        assert_eq!(judge_metric(&r, None).result, Res::Indeterminate);
    }

    #[test]
    fn v12_overall() {
        let mk = |r| {
            let mut m = judge_metric(&val("shell_mem_mb", 1.0), None);
            m.result = r;
            m
        };
        assert_eq!(overall(&[]), Res::Indeterminate);
        assert_eq!(overall(&[mk(Res::Recorded)]), Res::Indeterminate);
        assert_eq!(overall(&[mk(Res::Recorded), mk(Res::Pass)]), Res::Pass);
        assert_eq!(
            overall(&[mk(Res::Pass), mk(Res::Regression), mk(Res::OverBudget)]),
            Res::OverBudget
        );
        assert_eq!(
            overall(&[mk(Res::OverBudget), mk(Res::Indeterminate), mk(Res::Pass)]),
            Res::Indeterminate
        );
        assert_eq!(Res::Regression.as_str(), "regression");
        assert!(Res::Indeterminate.severity() > Res::OverBudget.severity());
    }

    #[test]
    fn v13_stats() {
        assert_eq!(stats(&[]), None);
        let s = stats(&[3.0, 1.0, 2.0]).unwrap();
        assert_eq!((s.median, s.max, s.mean), (2.0, 3.0, 2.0));
        let s = stats(&[4.0, 1.0, 3.0, 2.0]).unwrap();
        assert_eq!(s.median, 2.5);
        // p95：n=20 → 順位 19、n=100 → 95
        let xs: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(stats(&xs).unwrap().p95, 19.0);
        let xs: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(stats(&xs).unwrap().p95, 95.0);
        // 小数 3 桁
        let s = stats(&[1.0, 1.0, 1.0004]).unwrap();
        assert_eq!(s.mean, 1.0);
        assert_eq!(stats(&[1.23456]).unwrap().median, 1.235);
    }

    #[test]
    fn v14_delta_uses_median_one_decimal() {
        let b = bm(Some(59.8), Some(100.0), None);
        let m = judge_metric(&time("startup_cold_ms", 61.2, 70.0), Some(&b));
        assert_eq!(m.baseline, Some(59.8));
        assert_eq!(m.delta_pct, Some(2.3));
        assert_eq!(m.result, Res::Pass);
    }

    #[test]
    fn from_samples_fills_stats() {
        let r = RawMetric::from_samples("startup_cold_ms", "S1", &[10.0, 20.0, 30.0], 3, 0);
        assert_eq!((r.median, r.max), (Some(20.0), Some(30.0)));
        let r = RawMetric::from_samples("startup_cold_ms", "S1", &[], 3, 3);
        assert_eq!(r.median, None);
    }
}
