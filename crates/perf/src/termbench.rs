//! `ulide-perf termbench [--bytes 10000000] [--runs 20]`（単位 #12：contracts/perf-cli.md §4、SC-005）。
//!
//! `termchild flood` と同じ生成器のバイト列を `ulide_term::model::Model::feed` に 16 KiB ずつ流し込む時間（画面なし）を
//! `runs` 回測り、中央値・p95・最大を 1 行の JSON で出す。合格：中央値 ≤ 500 ms。

use std::time::Instant;

use ulide_term::model::Model;

use crate::report::{json_bool, json_num, median, percentile};
use crate::termchild::flood_bytes;

pub const DEFAULT_BYTES: usize = 10_000_000;
pub const DEFAULT_RUNS: usize = 20;
/// 合格の上限（SC-005：中央値、ms）
pub const BUDGET_MS: f64 = 500.0;
/// 1 回の `feed` に渡す大きさ
const CHUNK: usize = 16 * 1024;
const COLS: u16 = 120;
const ROWS: u16 = 40;

#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    pub bytes: usize,
    pub runs: usize,
}

pub fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let (mut bytes, mut runs) = (DEFAULT_BYTES, DEFAULT_RUNS);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            let v = it.next().ok_or_else(|| format!("{name} needs a value"))?;
            v.parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| format!("{name}: positive integer expected: {v}"))
        };
        match a.as_str() {
            "--bytes" => bytes = value("--bytes")?,
            "--runs" => runs = value("--runs")?,
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown argument for 'termbench': {other}")),
        }
    }
    Ok(Some(Args { bytes, runs }))
}

/// 1 回分：新しい `Model` に全バイトを流し込む時間（ms）
fn one_run(data: &[u8]) -> f64 {
    let mut model = Model::new(COLS, ROWS);
    let mut reply = Vec::new();
    let t = Instant::now();
    for chunk in data.chunks(CHUNK) {
        model.feed(chunk, &mut reply);
        reply.clear();
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    // 最適化で消されないように結果を使う
    std::hint::black_box(&model);
    ms
}

pub fn run(a: &Args) -> i32 {
    let data = flood_bytes(a.bytes);
    // 1 回目は温め（ページのコミット・キャッシュ）として測らない
    let _ = one_run(&data[..data.len().min(1 << 20)]);
    let mut vals = Vec::with_capacity(a.runs);
    for i in 0..a.runs {
        let ms = one_run(&data);
        eprintln!("run {:>2}/{}: {ms:.1} ms", i + 1, a.runs);
        vals.push(ms);
    }
    let (Some(med), Some(p95), Some(max)) =
        (median(&vals), percentile(&vals, 95), percentile(&vals, 100))
    else {
        println!("{{\"kind\":\"termbench\",\"error\":\"no runs\"}}");
        return 2;
    };
    let pass = med <= BUDGET_MS;
    println!(
        "{{\"kind\":\"termbench\",\"bytes\":{},\"runs\":{},\"median_ms\":{},\"p95_ms\":{},\"max_ms\":{},\"pass\":{}}}",
        data.len(),
        a.runs,
        json_num(med),
        json_num(p95),
        json_num(max),
        json_bool(pass)
    );
    eprintln!(
        "termbench: {} bytes x {} runs: median {med:.1} ms (<= {BUDGET_MS}), p95 {p95:.1} ms, max {max:.1} ms -> {}",
        data.len(),
        a.runs,
        if pass { "PASS" } else { "FAIL" }
    );
    if pass { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_args() {
        assert_eq!(
            parse_args(&a(&[])),
            Ok(Some(Args {
                bytes: DEFAULT_BYTES,
                runs: DEFAULT_RUNS
            }))
        );
        assert_eq!(
            parse_args(&a(&["--bytes", "1000", "--runs", "3"])),
            Ok(Some(Args {
                bytes: 1000,
                runs: 3
            }))
        );
        assert!(parse_args(&a(&["--runs", "0"])).is_err());
        assert!(parse_args(&a(&["--bytes"])).is_err());
        assert!(parse_args(&a(&["--x"])).is_err());
        assert_eq!(parse_args(&a(&["--help"])), Ok(None));
    }

    #[test]
    fn small_run_passes() {
        let a = Args {
            bytes: 200_000,
            runs: 2,
        };
        assert_eq!(run(&a), 0);
    }
}
