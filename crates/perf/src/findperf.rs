//! `ulide-perf findperf [--exe <path>] [--samples 100]`（specs/007-find-replace/contracts/perf-cli.md §3：SC-005〜SC-007）。
//!
//! 1. 同期の入力：`find_1mb.txt` → Ctrl+F → 検索語の欄で `n`／BackSpace を交互に送り、IDE の入力ログ
//!    （`ULIDE_PERF_INPUT_LOG`：単位 #2 の `latency` と同じ「受信 → 転送完了」の区間、ASM-082）から p50・p95 を取る。
//! 2. ワーカーの入力：`find_10mb.txt` で同じ操作を 20 ms 間隔で送り、p95 と `WM_NULL`（100 ms）の応答なしを数え、
//!    最後の入力から `pending=false` までの時間（`settle_ms`）を測る。
//! 3. すべて置換：同じタブで Ctrl+H → 検索語 `e`（区別あり：ASSUMPTION A-029）・置換語 `E` → Ctrl+Alt+Enter から
//!    I-008 までの時間（`replace_all_ms`）、置換後の `find.total=0`・`hash` の変化、Ctrl+Z × 1 で元の `hash` に戻ること。
//!
//! 入力ログは IDE の終了時に書かれるので、測定の最後に IDE を閉じてから読む。検索語・置換語・本文は出力しない（原則 V）。
//! 測定中はマウス・キーボードに触らないこと（入力は最前面のウィンドウに送られる）。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_C, VK_RETURN, VK_TAB};

use crate::e2e_ctx::{Ed, WAIT_MS};
use crate::e2e_find::{Polls, open_bar, open_data, set_query, wait_polled};
use crate::fixtures;
use crate::input::{self, Mods};
use crate::latency::{BUDGET_MS, DURING_BUDGET_MS, parse_input_log, select_samples};
use crate::paintprof::{Warm, Warmer};
use crate::proc;
use crate::report::{json_bool, json_num, percentile};

/// ワーカーの経路の入力から結果までの上限（ms：NFR-009、SC-006）。
pub const SETTLE_BUDGET_MS: f64 = 1000.0;
/// 同期の経路の入力の間隔（描画が追いつく間を空ける）。
const SYNC_GAP: Duration = Duration::from_millis(30);
/// ワーカーの経路の入力の間隔（契約 §3 の 2）。
const ASYNC_GAP: Duration = Duration::from_millis(20);
/// 大きなファイルの読み込みの待ち（ms）。
const OPEN_BIG_MS: u64 = 30_000;
/// すべて置換・Undo の待ち（ms）。
const REPLACE_WAIT_MS: u64 = 60_000;
/// 起動時のテーマ（e2e_find と同じ）。
const THEME_ENV: &str = "ULIDE_PERF_THEME";

/// `findperf` の結果。
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub sync_p50_ms: f64,
    pub sync_p95_ms: f64,
    pub async_p95_ms: f64,
    pub hangs: usize,
    pub settle_ms: f64,
    pub replace_all_ms: f64,
    /// 置換した件数（I-008 の n は probe から読めないので、perf 側で数えた値。置換後の `total=0` と `hash` で確かめる）
    pub replaced: usize,
    /// 置換後に一致が 0 件・内容が変わったこと
    pub replaced_ok: bool,
    pub undo_ok: bool,
}

impl Report {
    /// SC-005（sync p95 ≤ 16.7 ms）・SC-006（async p95 ≤ 100 ms、応答なし 0、settle ≤ 1,000 ms）・SC-007（置換・Undo）
    pub fn pass(&self) -> bool {
        self.sync_p95_ms <= BUDGET_MS
            && self.async_p95_ms <= DURING_BUDGET_MS
            && self.hangs == 0
            && self.settle_ms <= SETTLE_BUDGET_MS
            && self.replaced_ok
            && self.undo_ok
    }

    /// 1 行の JSON（契約 §3 の 4 のキーの順）。
    pub fn json(&self) -> String {
        format!(
            "{{\"kind\":\"findperf\",\"sync_p50_ms\":{},\"sync_p95_ms\":{},\"async_p95_ms\":{},\"hangs\":{},\"settle_ms\":{},\"replace_all_ms\":{},\"replaced\":{},\"undo_ok\":{},\"pass\":{}}}",
            json_num(self.sync_p50_ms),
            json_num(self.sync_p95_ms),
            json_num(self.async_p95_ms),
            self.hangs,
            json_num(self.settle_ms),
            json_num(self.replace_all_ms),
            self.replaced,
            json_bool(self.undo_ok),
            json_bool(self.pass() && self.replaced_ok)
        )
    }
}

/// 送る入力の列：偶数番目が `n`、奇数番目が BackSpace。最後は必ず `n`（検索語が 1 文字で終わる）。
pub fn plan_inputs(samples: usize) -> Vec<bool> {
    let mut v: Vec<bool> = (0..samples).map(|i| i % 2 == 0).collect();
    if v.last() != Some(&true) {
        v.push(true);
    }
    v
}

/// `e` を区別ありで数える（置換の件数の期待値）。
pub fn count_e(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| b == b'e').count()
}

/// 検索語の欄へ `n`／BackSpace を送る。`polls` があれば毎回 `WM_NULL` の応答を数える。最後の入力の時刻を返す
fn type_samples(ed: &Ed, plan: &[bool], gap: Duration, mut polls: Option<&mut Polls>) -> Instant {
    let mut last = Instant::now();
    for &n in plan {
        if n {
            input::type_text("n");
        } else {
            input::tap(VK_BACK);
        }
        last = Instant::now();
        if let Some(p) = polls.as_deref_mut() {
            p.poll(ed.ide.hwnd);
        }
        sleep(gap);
    }
    last
}

/// 1. 同期の入力（`find_1mb.txt`）。入力ログの区間 `(from, to)`（QPC）を返す
///
/// `--warm`（PO 判断 2026-12-01）は、この同期の入力の区間だけ CPU の固定・空回しをする（2・3 は今までどおり）
fn measure_sync(ed: &Ed, plan: &[bool], warmer: &mut Warmer) -> Result<(i64, i64), String> {
    let h = ed.ide.process_handle();
    let r = sync_scenario(ed, plan, SYNC_GAP, &mut || warmer.before(h));
    warmer.after(h);
    if let Some(e) = warmer.error.take() {
        return Err(e);
    }
    r
}

/// 同期の入力の準備と送信（`paintprof --scenario find` と共有）。`before` は準備が済み、最初の入力の直前に 1 回呼ぶ。
/// 入力ログの区間 `(from, to)`（QPC）を返す
pub fn sync_scenario(
    ed: &Ed,
    plan: &[bool],
    gap: Duration,
    before: &mut dyn FnMut(),
) -> Result<(i64, i64), String> {
    open_data(ed, "find_1mb.txt", OPEN_BIG_MS)?;
    open_bar(ed, false)?;
    set_query(ed, "")?;
    sleep(Duration::from_millis(100));
    before();
    let from = proc::qpc();
    type_samples(ed, plan, gap, None);
    sleep(Duration::from_millis(100));
    Ok((from, proc::qpc()))
}

/// `paintprof --scenario find` の既定の間隔（ms）
pub const SYNC_GAP_MS: u64 = 30;

/// `run` と同じ起動（テーマ固定 ＋ 入力ログ。`extra_env` を足す）
pub fn launch_sync<'a>(exe: &Path, extra_env: &[(&str, &str)]) -> Result<Ed<'a>, String> {
    fixtures::ensure_find_files()?;
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "light")];
    env.extend_from_slice(extra_env);
    Ed::launch_env(exe, None, &env)
}

/// 2. ワーカーの入力（`find_10mb.txt`）。入力ログの区間と settle（ms）を返す
fn measure_async(ed: &Ed, plan: &[bool], polls: &mut Polls) -> Result<((i64, i64), f64), String> {
    open_data(ed, "find_10mb.txt", OPEN_BIG_MS)?;
    open_bar(ed, false)?;
    set_query(ed, "")?;
    sleep(Duration::from_millis(100));
    let from = proc::qpc();
    let last = type_samples(ed, plan, ASYNC_GAP, Some(polls));
    let to = proc::qpc();
    wait_polled(ed, polls, "worker search settled", REPLACE_WAIT_MS, |f| {
        f.find
            .as_ref()
            .is_some_and(|x| x.open && !x.pending && x.query_chars == 1)
    })?;
    let settle = last.elapsed().as_secs_f64() * 1000.0;
    Ok(((from, to), settle))
}

/// 3. すべて置換と Undo（`find_10mb.txt` のタブのまま）。`(replace_all_ms, replaced_ok, undo_ok)`
fn measure_replace_all(ed: &Ed, polls: &mut Polls) -> Result<(f64, bool, bool), String> {
    ed.fg()?;
    input::chord(
        Mods::CTRL,
        windows::Win32::UI::Input::KeyboardAndMouse::VK_H,
    );
    ed.wait("replace mode", WAIT_MS, |f| {
        f.find
            .as_ref()
            .is_some_and(|x| x.replace_mode && x.focus == "query")
    })?;
    set_query(ed, "e")?;
    let f = ed.full()?;
    if !f.find.as_ref().is_some_and(|x| x.case_sensitive) {
        input::chord(Mods::ALT, VK_C); // 区別ありへ（置換後に一致が 0 件になる条件：A-029）
    }
    let (f, _) = wait_polled(ed, polls, "search for e settled", REPLACE_WAIT_MS, |f| {
        f.find
            .as_ref()
            .is_some_and(|x| x.case_sensitive && !x.pending && x.query_chars == 1 && x.total > 0)
    })?;
    let before = f.p.hash;
    for _ in 0..5 {
        input::tap(VK_TAB);
    }
    ed.wait("focus reaches the replace field", WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|x| x.focus == "replace")
    })?;
    input::chord(
        Mods::CTRL,
        windows::Win32::UI::Input::KeyboardAndMouse::VK_A,
    );
    input::type_text("E");
    ed.wait("replace text typed", WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|x| x.replace_chars == 1)
    })?;
    let t0 = Instant::now();
    input::chord(
        Mods {
            ctrl: true,
            alt: true,
            ..Mods::default()
        },
        VK_RETURN,
    );
    wait_polled(ed, polls, "I-008 after replace all", REPLACE_WAIT_MS, |f| {
        f.notice.as_deref() == Some("I-008")
    })?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let replaced_ok = wait_polled(
        ed,
        polls,
        "no match after replace all",
        REPLACE_WAIT_MS,
        |f| f.p.hash != before && f.find.as_ref().is_some_and(|x| !x.pending && x.total == 0),
    )
    .is_ok();
    input::chord(
        Mods::CTRL,
        windows::Win32::UI::Input::KeyboardAndMouse::VK_Z,
    );
    let undo_ok = wait_polled(
        ed,
        polls,
        "Ctrl+Z restores the content",
        REPLACE_WAIT_MS,
        |f| f.p.hash == before,
    )
    .is_ok();
    Ok((ms, replaced_ok, undo_ok))
}

fn log_path() -> PathBuf {
    std::env::temp_dir().join(format!("ulide-findperf-{}.json", std::process::id()))
}

/// IDE（ライト）を起動して 1〜3 を測り、閉じて入力ログを集計する。測れなければ Err（終了コード 2）
pub fn run(exe: &Path, samples: usize, warm: Warm) -> Result<Report, String> {
    let mut warmer = Warmer::new(warm)?;
    fixtures::ensure_find_files()?;
    let replaced = count_e(&fixtures::s3_bytes(fixtures::FIND_10MB_BYTES));
    let log = log_path();
    let _ = std::fs::remove_file(&log);
    let log_s = log.to_string_lossy().into_owned();
    let plan = plan_inputs(samples);
    let ed = Ed::launch_env(
        exe,
        None,
        &[(THEME_ENV, "light"), (proc::INPUT_LOG_ENV, &log_s)],
    )?;
    let mut polls = Polls::default();
    let measured = (|| {
        let sync = measure_sync(&ed, &plan, &mut warmer)?;
        let (async_w, settle) = measure_async(&ed, &plan, &mut polls)?;
        let rep = measure_replace_all(&ed, &mut polls)?;
        Ok::<_, String>((sync, async_w, settle, rep))
    })();
    ed.finish();
    let (sync, async_w, settle_ms, (replace_all_ms, replaced_ok, undo_ok)) = measured?;
    let text = std::fs::read_to_string(&log)
        .map_err(|e| format!("input log not written ({}): {e}", log.display()))?;
    let _ = std::fs::remove_file(&log);
    let (freq, entries) = parse_input_log(&text).ok_or("input log could not be parsed")?;
    let s = select_samples(freq, &entries, sync.0, sync.1);
    let a = select_samples(freq, &entries, async_w.0, async_w.1);
    if s.is_empty() || a.is_empty() {
        return Err(format!(
            "the input log has no samples in the windows (sync {}, async {})",
            s.len(),
            a.len()
        ));
    }
    let p = |v: &[f64], n| percentile(v, n).unwrap_or(f64::NAN);
    Ok(Report {
        sync_p50_ms: p(&s, 50),
        sync_p95_ms: p(&s, 95),
        async_p95_ms: p(&a, 95),
        hangs: polls.hangs,
        settle_ms,
        replace_all_ms,
        replaced,
        replaced_ok,
        undo_ok,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            sync_p50_ms: 2.0,
            sync_p95_ms: 5.5,
            async_p95_ms: 8.0,
            hangs: 0,
            settle_ms: 400.0,
            replace_all_ms: 900.0,
            replaced: 123_456,
            replaced_ok: true,
            undo_ok: true,
        }
    }

    #[test]
    fn plan_alternates_and_ends_with_n() {
        assert_eq!(plan_inputs(4), vec![true, false, true, false, true]);
        assert_eq!(plan_inputs(3), vec![true, false, true]);
        assert_eq!(plan_inputs(0), vec![true]);
    }

    #[test]
    fn count_e_is_case_sensitive() {
        assert_eq!(count_e(b"eEe xE"), 2);
    }

    #[test]
    fn json_keys_follow_the_contract_and_pass_reflects_the_budgets() {
        let r = report();
        let j = r.json();
        let keys = [
            "kind",
            "sync_p50_ms",
            "sync_p95_ms",
            "async_p95_ms",
            "hangs",
            "settle_ms",
            "replace_all_ms",
            "replaced",
            "undo_ok",
            "pass",
        ];
        let mut at = 0;
        for k in keys {
            let i = j[at..].find(&format!("\"{k}\":")).expect(k) + at;
            at = i;
        }
        assert!(j.starts_with("{\"kind\":\"findperf\""));
        assert!(j.ends_with("\"pass\":true}"));
        assert!(r.pass());
        for bad in [
            Report {
                sync_p95_ms: 16.8,
                ..report()
            },
            Report {
                async_p95_ms: 100.1,
                ..report()
            },
            Report {
                hangs: 1,
                ..report()
            },
            Report {
                settle_ms: 1000.5,
                ..report()
            },
            Report {
                undo_ok: false,
                ..report()
            },
            Report {
                replaced_ok: false,
                ..report()
            },
        ] {
            assert!(!bad.pass(), "{bad:?}");
            assert!(bad.json().ends_with("\"pass\":false}"));
        }
    }
}
