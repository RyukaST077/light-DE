//! `ulide-perf recoveryperf`（RP1〜RP9）と `ulide-perf recoverykill`（AC-096・A-012）。
//! specs/011-recovery-errlog/contracts/perf-cli.md §3・§4。
//!
//! - RP1 起動（跡なし）：`startup` と同じ手順で `proc::launch_opts`（毎回新しいデータ領域）を `STARTUP_RUNS` 回。
//!   `ULIDE_PERF_RAMMAP`（RAMMap64.exe のパス）があれば各回の前に `-Et` でスタンバイリストを空にする（コールド。管理者権限が必要）。
//!   単位 #10 の記録は `target\ulide-perf\baseline\startup.json`（`startup` の出力。`median_ms`）。無ければ差は記録しない（null）。
//!   別に 1 回、新しいデータ領域で 10 秒置いて、データ領域のファイル数とワーカーのスレッド数（`ulide-` のスレッド − 2）を数える。
//! - RP2 起動（跡あり）：`crashed(3, 1 MB)` を毎回作り直して `STARTUP_RUNS` 回。READY → probe `dialog="C-003"` かつ
//!   TaskDialog のウィンドウが見える（`EnumThreadWindows`）まで。Esc で閉じて終了する。
//! - RP3 アイドル：`rc\a.rs` を開いて入力 → 退避の完了 → 10 秒後から 60 秒（単位 #1 の `idle` と同じ計算）。
//! - RP4 入力の遅延：`big10.txt`。10 回、1 文字 → 退避が始まる（`recovery.in_flight`）のを待ち、20 ms ごとに 10 文字。
//!   `ULIDE_PERF_INPUT_LOG` の（受信 → 転送完了）を標本にする。
//! - RP5 退避の費用：10 MB・1 MB・100 KB のタブで各 10 回、入力 → 退避の完了。`worker_ms_last`・`key_to_done_ms_last`。
//! - RP6 メモリ：`big10.txt`。退避の 1 秒前〜完了の 2 秒後を 10 ms ごとの PWS、完了の 10 秒後のアイドルの PWS。
//! - RP7 復元：`crashed(1, 1 MB)`・`crashed(1, 10 MB)` で各 10 回、Alt+R の送信 → 復元したタブが現れる（probe）まで。
//! - RP8 ログの費用：別々のパスの保存の失敗（`nowrite`）を 50 回。probe の `errlog`。
//! - RP9 大きさ：`ulide.exe` の大きさを単位 #10 の記録と比べる。
//! - `real_area_untouched`：利用者の本物の `%LOCALAPPDATA%\UltraLightIDE` の一覧と更新日時（読むだけ）が、測定の前後で同じか。
//!
//! `recoverykill`：試行ごとに新しいデータ領域。決まった乱数の種から「連続入力 → 間」の計画を作り、道具が送った文字と時刻を記録して、
//! 「強制終了の 5 秒以上前に送り、その後 5 秒以上の間があった文字」の列が復元した内容に接頭辞として含まれるかを判定する。
//! PO 判断 A-001（2026-11-30、最大待ち 5 秒）：連続入力の途中の強制終了も合否に含める。強制終了の `GUARANTEE_MARGIN_MS`（6 秒）以上前に
//! 送った文字はすべて復元に含まれること（5 秒にタイマーと書き込みの余裕 1 秒を足した値）。`continuous_lost_s` は記録としても出す。
//!
//! パス・内容は出力しない（原則 V）。測定中はマウス・キーボードに触らないこと。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetWindowThreadProcessId, IsWindowVisible,
};
use windows_core::BOOL;

use crate::capture;
use crate::dialog::{self, Answer};
use crate::e2e_ctx::Ed;
use crate::e2e_ops::{focus_editor, thread_counts};
use crate::fixtures::{self, DataArea, Fixtures, RcDir};
use crate::input::{self, Mods};
use crate::latency::{parse_input_log, select_samples};
use crate::layout::Panels;
use crate::open::OPEN_ENV;
use crate::probe::{ErrlogProbe, Full, ProbeWindow, RecoveryProbe, fnv1a};
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_num, json_str, median, percentile};
use crate::watchperf::cpu_pct;

/// 暫定の結果：`main.rs` が `json`・`summary`・`pass` を読む
pub struct Report {
    pub json: String,
    pub summary: String,
    pub pass: bool,
}

// ---------------------------------------------------------------------------------------------
// 基準・回数

/// RP1：起動の上限（ms）と、単位 #10 の中央値からの増加の上限（ms）
pub const STARTUP_MAX_MS: f64 = 100.0;
pub const CLEAN_DELTA_MAX_MS: f64 = 1.0;
/// RP2：READY の中央値の RP1 からの増加の上限と、READY → 確認の表示の中央値の上限（ms）
pub const CRASH_DELTA_MAX_MS: f64 = 2.0;
pub const DIALOG_AFTER_READY_MAX_MS: f64 = 300.0;
/// RP3：アイドルの CPU（%）の上限
pub const IDLE_CPU_MAX_PCT: f64 = 0.1;
/// RP4：入力の遅延の p95（ms）、発火 1 回の UI 側の処理（µs）の上限、必要な標本数（100 のうち）
pub const INPUT_P95_MAX_MS: f64 = 16.7;
pub const UI_US_MAX: u64 = 1000;
pub const INPUT_MIN_SAMPLES: usize = 90;
/// RP5：ワーカーの中央値（10 MB・1 MB・100 KB、ms）と 10 MB の入力から完了までの最大（ms）
pub const WORKER_10M_MAX_MS: f64 = 300.0;
pub const WORKER_1M_MAX_MS: f64 = 40.0;
pub const WORKER_100K_MAX_MS: f64 = 15.0;
pub const KEY_TO_DONE_10M_MAX_MS: f64 = 6000.0;
/// RP6：一時的な増加の最大・完了の 2 秒後の差・アイドルの PWS の上限（MiB）
pub const PEAK_DELTA_MAX_MB: f64 = 2.0;
pub const AFTER_DELTA_MAX_MB: f64 = 0.2;
pub const IDLE_PWS_MAX_MB: f64 = 30.0;
/// RP7：復元の中央値の上限（ms）。1 MB・10 MB
pub const RESTORE_1M_MAX_MS: f64 = 200.0;
pub const RESTORE_10M_MAX_MS: f64 = 500.0;
/// RP8：記録の依頼の p95 の上限（µs、SC-014。最大は記録だけ）と、書き込みの中央値の上限（ms）
pub const LOG_RECORD_US_P95_MAX: u64 = 50;
pub const LOG_WRITE_P50_MAX_MS: f64 = 5.0;
/// RP9：exe の増加の上限（KiB。PO 判断 2026-12-03 で 80 から改訂）と大きさの上限（MiB）
pub const EXE_DELTA_MAX_KB: f64 = 250.0;
pub const EXE_MAX_MB: f64 = 10.0;
/// 単位 #10 の最終の exe の大きさ（`specs/010-external-change/e2e-report.md`：1,816,064 B）。`baseline\startup.json` に
/// `exe_bytes` が無いときの基準
pub const UNIT10_EXE_BYTES: u64 = 1_816_064;

/// RP1・RP2 の起動の回数
const STARTUP_RUNS: usize = 20;
/// RP4・RP5・RP7 の回数
const ROUNDS: usize = 10;
/// RP4 の 1 回あたりの文字数と間隔
const BURST_CHARS: usize = 10;
const BURST_EVERY: Duration = Duration::from_millis(20);
/// RP8 の失敗の数
const LOG_FAILS: usize = 50;
/// 退避の待ち（最後の編集の 5 秒後 → 書き込み）の上限
const SNAP_WAIT_MS: u64 = 15_000;
const MB: f64 = 1024.0 * 1024.0;
const APP_DIR: &str = "UltraLightIDE";
const RAMMAP_ENV: &str = "ULIDE_PERF_RAMMAP";

// ---------------------------------------------------------------------------------------------
// 結果と判定（純粋関数）

/// `recoveryperf` の測定値。測れなかった値は NaN／None（JSON では null。判定は不合格）
#[derive(Debug, Clone, PartialEq)]
pub struct Perf {
    pub startup_clean_p50_ms: f64,
    /// 単位 #10 の記録が無ければ NaN（記録だけ：判定しない）
    pub startup_clean_delta_ms: f64,
    pub area_files_10s: Option<u64>,
    pub worker_threads_10s: Option<u64>,
    pub startup_crash_p50_ms: f64,
    pub startup_crash_delta_ms: f64,
    pub dialog_after_ready_p50_ms: f64,
    pub idle_dirty_cpu_pct: f64,
    pub idle_timer_fires: Option<u64>,
    pub idle_writes: Option<u64>,
    /// アイドルの間に変わった `.bin`・目録などのファイルの数
    pub idle_files_changed: Option<u64>,
    pub snap_input_p95_ms: f64,
    pub snap_input_samples: u64,
    pub snap_ui_us_max: Option<u64>,
    pub snap10m_worker_p50_ms: f64,
    pub snap10m_key_to_done_max_ms: f64,
    pub snap1m_worker_p50_ms: f64,
    pub snap100k_worker_p50_ms: f64,
    pub snap_peak_delta_mb: f64,
    pub snap_after_delta_mb: f64,
    pub idle_pws_mb: f64,
    pub restore1m_p50_ms: f64,
    pub restore10m_p50_ms: f64,
    pub log_record_us_max: Option<u64>,
    pub log_record_us_p95: Option<u64>,
    pub log_write_p50_ms: f64,
    pub log_thread_before: Option<bool>,
    pub exe_delta_kb: f64,
    pub exe_mb: f64,
    pub real_area_untouched: bool,
    /// 測れなかった項目の理由（空でなければ不合格）
    pub errors: Vec<String>,
}

impl Default for Perf {
    fn default() -> Self {
        let n = f64::NAN;
        Perf {
            startup_clean_p50_ms: n,
            startup_clean_delta_ms: n,
            area_files_10s: None,
            worker_threads_10s: None,
            startup_crash_p50_ms: n,
            startup_crash_delta_ms: n,
            dialog_after_ready_p50_ms: n,
            idle_dirty_cpu_pct: n,
            idle_timer_fires: None,
            idle_writes: None,
            idle_files_changed: None,
            snap_input_p95_ms: n,
            snap_input_samples: 0,
            snap_ui_us_max: None,
            snap10m_worker_p50_ms: n,
            snap10m_key_to_done_max_ms: n,
            snap1m_worker_p50_ms: n,
            snap100k_worker_p50_ms: n,
            snap_peak_delta_mb: n,
            snap_after_delta_mb: n,
            idle_pws_mb: n,
            restore1m_p50_ms: n,
            restore10m_p50_ms: n,
            log_record_us_max: None,
            log_record_us_p95: None,
            log_write_p50_ms: n,
            log_thread_before: None,
            exe_delta_kb: n,
            exe_mb: n,
            real_area_untouched: false,
            errors: Vec::new(),
        }
    }
}

fn opt_u64(v: Option<u64>) -> String {
    v.map_or("null".to_string(), |n| n.to_string())
}

impl Perf {
    /// RP1〜RP9 の合否（NaN・None は不合格。ただし単位 #10 の記録が無い `startup_clean_delta_ms` は記録だけ）
    pub fn checks(&self) -> [(&'static str, bool); 9] {
        let clean_delta_ok = self.startup_clean_delta_ms.is_nan()
            || self.startup_clean_delta_ms <= CLEAN_DELTA_MAX_MS;
        [
            (
                "RP1",
                self.startup_clean_p50_ms <= STARTUP_MAX_MS
                    && clean_delta_ok
                    && self.area_files_10s == Some(0)
                    && self.worker_threads_10s == Some(0),
            ),
            (
                "RP2",
                self.startup_crash_delta_ms <= CRASH_DELTA_MAX_MS
                    && self.dialog_after_ready_p50_ms <= DIALOG_AFTER_READY_MAX_MS,
            ),
            (
                "RP3",
                self.idle_dirty_cpu_pct <= IDLE_CPU_MAX_PCT
                    && self.idle_timer_fires == Some(0)
                    && self.idle_writes == Some(0)
                    && self.idle_files_changed == Some(0),
            ),
            (
                "RP4",
                self.snap_input_p95_ms <= INPUT_P95_MAX_MS
                    && self.snap_input_samples >= INPUT_MIN_SAMPLES as u64
                    && self.snap_ui_us_max.is_some_and(|u| u <= UI_US_MAX),
            ),
            (
                "RP5",
                self.snap10m_worker_p50_ms <= WORKER_10M_MAX_MS
                    && self.snap10m_key_to_done_max_ms <= KEY_TO_DONE_10M_MAX_MS
                    && self.snap1m_worker_p50_ms <= WORKER_1M_MAX_MS
                    && self.snap100k_worker_p50_ms <= WORKER_100K_MAX_MS,
            ),
            (
                "RP6",
                self.snap_peak_delta_mb <= PEAK_DELTA_MAX_MB
                    && self.snap_after_delta_mb <= AFTER_DELTA_MAX_MB
                    && self.idle_pws_mb <= IDLE_PWS_MAX_MB,
            ),
            (
                "RP7",
                self.restore1m_p50_ms <= RESTORE_1M_MAX_MS
                    && self.restore10m_p50_ms <= RESTORE_10M_MAX_MS,
            ),
            (
                "RP8",
                self.log_record_us_p95
                    .is_some_and(|u| u <= LOG_RECORD_US_P95_MAX)
                    && self.log_write_p50_ms <= LOG_WRITE_P50_MAX_MS
                    && self.log_thread_before == Some(false),
            ),
            (
                "RP9",
                self.exe_delta_kb <= EXE_DELTA_MAX_KB && self.exe_mb <= EXE_MAX_MB,
            ),
        ]
    }

    pub fn pass(&self) -> bool {
        self.real_area_untouched && self.errors.is_empty() && self.checks().iter().all(|c| c.1)
    }

    /// 1 行の JSON（契約 §3 の出力のキーの順。追加の `idle_files_changed`・`snap_input_samples` は `pass` の直前）
    pub fn json(&self) -> String {
        format!(
            "{{\"kind\":\"recoveryperf\",\"startup_clean_p50_ms\":{},\"startup_clean_delta_ms\":{},\"area_files_10s\":{},\"worker_threads_10s\":{},\"startup_crash_p50_ms\":{},\"startup_crash_delta_ms\":{},\"dialog_after_ready_p50_ms\":{},\"idle_dirty_cpu_pct\":{},\"idle_timer_fires\":{},\"idle_writes\":{},\"snap_input_p95_ms\":{},\"snap_ui_us_max\":{},\"snap10m_worker_p50_ms\":{},\"snap10m_key_to_done_max_ms\":{},\"snap1m_worker_p50_ms\":{},\"snap100k_worker_p50_ms\":{},\"snap_peak_delta_mb\":{},\"snap_after_delta_mb\":{},\"idle_pws_mb\":{},\"restore1m_p50_ms\":{},\"restore10m_p50_ms\":{},\"log_record_us_max\":{},\"log_record_us_p95\":{},\"log_write_p50_ms\":{},\"log_thread_before\":{},\"exe_delta_kb\":{},\"exe_mb\":{},\"real_area_untouched\":{},\"idle_files_changed\":{},\"snap_input_samples\":{},\"pass\":{}}}",
            json_num(self.startup_clean_p50_ms),
            json_num(self.startup_clean_delta_ms),
            opt_u64(self.area_files_10s),
            opt_u64(self.worker_threads_10s),
            json_num(self.startup_crash_p50_ms),
            json_num(self.startup_crash_delta_ms),
            json_num(self.dialog_after_ready_p50_ms),
            json_num(self.idle_dirty_cpu_pct),
            opt_u64(self.idle_timer_fires),
            opt_u64(self.idle_writes),
            json_num(self.snap_input_p95_ms),
            opt_u64(self.snap_ui_us_max),
            json_num(self.snap10m_worker_p50_ms),
            json_num(self.snap10m_key_to_done_max_ms),
            json_num(self.snap1m_worker_p50_ms),
            json_num(self.snap100k_worker_p50_ms),
            json_num(self.snap_peak_delta_mb),
            json_num(self.snap_after_delta_mb),
            json_num(self.idle_pws_mb),
            json_num(self.restore1m_p50_ms),
            json_num(self.restore10m_p50_ms),
            opt_u64(self.log_record_us_max),
            opt_u64(self.log_record_us_p95),
            json_num(self.log_write_p50_ms),
            self.log_thread_before.map_or("null", json_bool),
            json_num(self.exe_delta_kb),
            json_num(self.exe_mb),
            json_bool(self.real_area_untouched),
            opt_u64(self.idle_files_changed),
            self.snap_input_samples,
            json_bool(self.pass()),
        )
    }

    /// 人が読む要約（標準エラー）
    pub fn summary(&self) -> String {
        let v = |ok: bool| if ok { "PASS" } else { "FAIL" };
        let c = self.checks();
        let delta = if self.startup_clean_delta_ms.is_nan() {
            "no unit #10 record (not judged)".to_string()
        } else {
            format!(
                "{:+.1} ms (<= {CLEAN_DELTA_MAX_MS})",
                self.startup_clean_delta_ms
            )
        };
        let mut s = format!(
            "recoveryperf: RP1 clean startup p50 {:.1} ms (<= {STARTUP_MAX_MS}), vs unit #10 {delta}, area files {} (= 0), worker threads {} (= 0) {}; RP2 crash startup p50 {:.1} ms ({:+.1} vs RP1, <= {CRASH_DELTA_MAX_MS}), READY -> C-003 visible p50 {:.1} ms (<= {DIALOG_AFTER_READY_MAX_MS}) {}; RP3 idle CPU {:.4}% (<= {IDLE_CPU_MAX_PCT}), timer fires {} (= 0), writes {} (= 0), files changed {} (= 0) {}; RP4 input p95 {:.2} ms (<= {INPUT_P95_MAX_MS}) over {} samples (>= {INPUT_MIN_SAMPLES}), ui_us max {} (<= {UI_US_MAX}) {}; RP5 worker p50 10 MB {:.1} (<= {WORKER_10M_MAX_MS}) / 1 MB {:.1} (<= {WORKER_1M_MAX_MS}) / 100 KB {:.1} ms (<= {WORKER_100K_MAX_MS}), 10 MB key->done max {:.0} ms (<= {KEY_TO_DONE_10M_MAX_MS}) {}; RP6 peak {:+.2} MiB (<= {PEAK_DELTA_MAX_MB}), after {:+.2} MiB (<= {AFTER_DELTA_MAX_MB}), idle PWS {:.1} MiB (<= {IDLE_PWS_MAX_MB}) {}; RP7 restore p50 1 MB {:.1} ms (<= {RESTORE_1M_MAX_MS}) / 10 MB {:.1} ms (<= {RESTORE_10M_MAX_MS}) {}; RP8 record_us p95 {} (<= {LOG_RECORD_US_P95_MAX}) max {}, write p50 {:.2} ms (<= {LOG_WRITE_P50_MAX_MS}), thread before {:?} (= false) {}; RP9 exe {:+.1} KiB (<= {EXE_DELTA_MAX_KB}), {:.2} MiB (<= {EXE_MAX_MB}) {}; real data area untouched: {}",
            self.startup_clean_p50_ms,
            opt_u64(self.area_files_10s),
            opt_u64(self.worker_threads_10s),
            v(c[0].1),
            self.startup_crash_p50_ms,
            self.startup_crash_delta_ms,
            self.dialog_after_ready_p50_ms,
            v(c[1].1),
            self.idle_dirty_cpu_pct,
            opt_u64(self.idle_timer_fires),
            opt_u64(self.idle_writes),
            opt_u64(self.idle_files_changed),
            v(c[2].1),
            self.snap_input_p95_ms,
            self.snap_input_samples,
            opt_u64(self.snap_ui_us_max),
            v(c[3].1),
            self.snap10m_worker_p50_ms,
            self.snap1m_worker_p50_ms,
            self.snap100k_worker_p50_ms,
            self.snap10m_key_to_done_max_ms,
            v(c[4].1),
            self.snap_peak_delta_mb,
            self.snap_after_delta_mb,
            self.idle_pws_mb,
            v(c[5].1),
            self.restore1m_p50_ms,
            self.restore10m_p50_ms,
            v(c[6].1),
            opt_u64(self.log_record_us_p95),
            opt_u64(self.log_record_us_max),
            self.log_write_p50_ms,
            self.log_thread_before,
            v(c[7].1),
            self.exe_delta_kb,
            self.exe_mb,
            v(c[8].1),
            self.real_area_untouched,
        );
        for e in &self.errors {
            s.push_str(&format!("\nrecoveryperf: could not measure: {e}"));
        }
        s.push_str(&format!("\nrecoveryperf: -> {}", v(self.pass())));
        s
    }
}

fn med(v: &[f64]) -> f64 {
    median(v).unwrap_or(f64::NAN)
}

fn pct(v: &[f64], n: usize) -> f64 {
    percentile(v, n).unwrap_or(f64::NAN)
}

/// `"key":<数値>` の数値（`startup` の出力などの 1 行の JSON から）
pub fn num_after(json: &str, key: &str) -> Option<f64> {
    let pat = format!("\"{key}\":");
    let rest = &json[json.find(&pat)? + pat.len()..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// RP9：（増加の KiB、MiB）
pub fn exe_numbers(bytes: u64, baseline_bytes: u64) -> (f64, f64) {
    (
        (bytes as f64 - baseline_bytes as f64) / 1024.0,
        bytes as f64 / MB,
    )
}

/// RP6：（一時的な増加の最大、完了の 2 秒後の差）MiB。`samples` は（編集からの ms、PWS の MiB）。
/// 基準は退避の開始（`start_ms`）の前の標本の中央値。`done_ms` は完了を見た時刻で、「2 秒後の差」は最後の標本から取る
pub fn mem_deltas(samples: &[(f64, f64)], start_ms: f64) -> Option<(f64, f64)> {
    let before: Vec<f64> = samples
        .iter()
        .filter(|s| s.0 < start_ms)
        .map(|s| s.1)
        .collect();
    let base = median(&before)?;
    let peak = samples.iter().map(|s| s.1).fold(f64::MIN, f64::max);
    let last = samples.last()?.1;
    Some((peak - base, last - base))
}

/// 1 つのフォルダの直下のファイルの（大きさ、更新日時）。`recovery\<id>\` の中の変化を見る
type Stamp = BTreeMap<String, (u64, Option<SystemTime>)>;

fn stamp_dir(dir: &Path) -> Stamp {
    let mut m = Stamp::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            if let Ok(meta) = e.metadata()
                && meta.is_file()
            {
                m.insert(
                    e.file_name().to_string_lossy().into_owned(),
                    (meta.len(), meta.modified().ok()),
                );
            }
        }
    }
    m
}

/// 2 つの状態で違うファイルの数（増えた・消えた・大きさや更新日時が変わった）
pub fn changed_files(a: &Stamp, b: &Stamp) -> u64 {
    let mut n = 0;
    for (k, v) in a {
        if b.get(k) != Some(v) {
            n += 1;
        }
    }
    for k in b.keys() {
        if !a.contains_key(k) {
            n += 1;
        }
    }
    n
}

/// フォルダの下のファイル・フォルダの数（再帰。フォルダ自身は数えない）
fn count_all(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| {
            1 + if e.path().is_dir() {
                count_all(&e.path())
            } else {
                0
            }
        })
        .sum()
}

/// 再帰の一覧（相対パス → （大きさ、更新日時））。メタデータだけを読む（内容は読まない）
fn walk_stamp(root: &Path, dir: &Path, out: &mut Stamp) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if let Ok(meta) = e.metadata() {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned();
            out.insert(rel, (meta.len(), meta.modified().ok()));
            if meta.is_dir() {
                walk_stamp(root, &p, out);
            }
        }
    }
}

/// 本物の `%LOCALAPPDATA%\UltraLightIDE` の一覧と更新日時（読むだけ。無ければ空）
fn real_area_stamp() -> Stamp {
    let mut out = Stamp::new();
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let root = PathBuf::from(base).join(APP_DIR);
        walk_stamp(&root, &root, &mut out);
    }
    out
}

fn path_s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn pause(ms: u64) {
    sleep(Duration::from_millis(ms));
}

fn sleep_until(t: Instant) {
    let now = Instant::now();
    if t > now {
        sleep(t - now);
    }
}

fn qms(t0: i64) -> f64 {
    proc::qpc_ms(t0, proc::qpc())
}

// ---------------------------------------------------------------------------------------------
// 実行の道具

/// データ領域を渡して IDE を起動する（`LOCALAPPDATA` は `env` の中）。確認のダイアログが出ていてもよい（最前面にできなくても続ける）
fn launch_ed(exe: &Path, env: &[(&str, &str)]) -> Result<Ed<'static>, String> {
    let run_id = format!("{}-{}", std::process::id(), proc::qpc());
    let fx = Fixtures::bare(&run_id)?;
    let ide = proc::launch_with_env(exe, env)?;
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !ProbeWindow::available(ide.hwnd) {
        return Err("the IDE window has no probe".into());
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    let ed = Ed {
        ide,
        win,
        fx,
        theme: capture::detect_theme(),
        panels: Panels::default(),
        shots: None,
    };
    let _ = input::ensure_foreground(ed.ide.hwnd);
    let (_, first) = dialog::wait_probe(&ed.win, &ed.ide, 5000, |_| true);
    first.ok_or("the probe did not answer after launch")?;
    Ok(ed)
}

/// `ULIDE_PERF_OPEN` で開く IDE：`.opened` を待ち、前面にして、エディタにフォーカスを置く
fn launch_open(exe: &Path, file: &Path, extra: &[(&str, &str)]) -> Result<Ed<'static>, String> {
    let file_s = path_s(file);
    let mut env: Vec<(&str, &str)> = vec![(OPEN_ENV, &file_s)];
    env.extend_from_slice(extra);
    let ed = launch_ed(exe, &env)?;
    ed.ide
        .wait_opened(30_000)
        .ok_or(".opened did not arrive within 30 s (or the IDE exited)")?;
    ed.fg()?;
    focus_editor(&ed)?;
    Ok(ed)
}

fn rcv(f: &Full) -> Result<RecoveryProbe, String> {
    f.recovery
        .ok_or_else(|| "the probe has no `recovery`".to_string())
}

fn errl(f: &Full) -> Result<ErrlogProbe, String> {
    f.errlog
        .ok_or_else(|| "the probe has no `errlog`".to_string())
}

/// 状態の要約（数・真偽・ID だけ。内容は含めない）
fn wb(f: &Full) -> String {
    format!(
        "{}; recovery {:?}; errlog {:?}; dialog {:?}; notice {:?}",
        f.tabs_brief(),
        f.recovery,
        f.errlog,
        f.dialog,
        f.notice
    )
}

/// 今から `ms` 以内に `pred` が成り立つまで `every_ms` ごとに probe を読む
fn until(
    ed: &Ed,
    ms: u64,
    every_ms: u64,
    what: &str,
    mut pred: impl FnMut(&Full) -> bool,
) -> Result<Full, String> {
    let t0 = proc::qpc();
    let mut last: Option<Full> = None;
    loop {
        if let Ok(f) = ed.full() {
            if pred(&f) {
                return Ok(f);
            }
            last = Some(f);
        }
        if qms(t0) > ms as f64 {
            return Err(format!(
                "{what}: not reached within {ms} ms ({})",
                last.map_or("probe did not answer".into(), |f| wb(&f))
            ));
        }
        pause(every_ms);
    }
}

fn kill(ed: Ed) {
    ed.ide.terminate();
    drop(ed);
}

fn type_chars(ed: &Ed, text: &str) -> Result<(), String> {
    ed.fg()?;
    input::type_text(text);
    Ok(())
}

/// 1 文字入力して、退避が済む（`writes` が `w0` より増え、書き込み中・待ちが無い）まで待つ。（退避の後の probe）
fn edit_and_wait_snapshot(ed: &Ed, text: &str) -> Result<Full, String> {
    let w0 = rcv(&ed.full()?)?.writes;
    type_chars(ed, text)?;
    until(ed, SNAP_WAIT_MS, 50, "the snapshot is written", |f| {
        f.recovery
            .is_some_and(|r| r.writes > w0 && r.pending == 0 && r.in_flight == 0)
    })
}

/// `recovery\<id>\`（このデータ領域の唯一のインスタンス）
fn only_instance(area: &DataArea) -> Result<PathBuf, String> {
    let root = area.path().join(APP_DIR).join("recovery");
    let dirs: Vec<PathBuf> = fs::read_dir(&root)
        .map_err(|e| format!("read recovery folder: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    match dirs.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(format!(
            "expected exactly 1 instance folder under recovery\\, found {}",
            dirs.len()
        )),
    }
}

/// Alt+`vk` を OS のグローバルホットキーとして他のアプリが登録していないか（登録済みだと IDE に届かない）
fn alt_is_free(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: ウィンドウなし（None）のホットキーを 1 つ登録して直ちに解除するだけ
    unsafe {
        let ok = RegisterHotKey(None, 0x2E3F, MOD_ALT | MOD_NOREPEAT, u32::from(vk.0)).is_ok();
        if ok {
            let _ = UnregisterHotKey(None, 0x2E3F);
        }
        ok
    }
}

/// C-003 の［復元する］：Alt+R（他のアプリが横取りしているなら既定のボタンの Enter）
fn press_restore(ide: &Ide) {
    pause(150);
    if alt_is_free(VK_R) {
        Answer::Alt(VK_R).send(ide);
    } else {
        Answer::Enter.send(ide);
    }
}

// ---------------------------------------------------------------------------------------------
// TaskDialog の表示（EnumThreadWindows）

unsafe extern "system" fn dialog_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: `lp` は `thread_has_dialog` が渡す `bool` へのポインター
    let found = unsafe { &mut *(lp.0 as *mut bool) };
    // SAFETY: 列挙で渡されたウィンドウのハンドル
    if unsafe { IsWindowVisible(hwnd) }.as_bool() && dialog::class_of(hwnd) == "#32770" {
        *found = true;
        return BOOL(0);
    }
    BOOL(1)
}

/// スレッド `tid` が持つトップレベルのウィンドウに、表示中の `#32770`（TaskDialog）があるか
fn thread_has_dialog(tid: u32) -> bool {
    let mut found = false;
    // SAFETY: コールバックは呼び出しの間だけ生きる `found` に書く
    unsafe {
        let _ = EnumThreadWindows(
            tid,
            Some(dialog_cb),
            LPARAM(&mut found as *mut bool as isize),
        );
    }
    found
}

fn thread_of(hwnd: HWND) -> u32 {
    // SAFETY: ウィンドウのハンドルだけを渡す
    unsafe { GetWindowThreadProcessId(hwnd, None) }
}

// ---------------------------------------------------------------------------------------------
// RP1・RP2：起動

/// コールドにする（`ULIDE_PERF_RAMMAP` があるときだけ。`startup --rammap` と同じ）
fn flush_standby() -> Result<(), String> {
    let Some(r) = std::env::var_os(RAMMAP_ENV) else {
        return Ok(());
    };
    match Command::new(&r).arg("-Et").status() {
        Ok(s) if s.success() => {
            pause(500);
            Ok(())
        }
        Ok(s) => Err(format!("rammap exited with {s}")),
        Err(e) => Err(format!("cannot run rammap: {e}")),
    }
}

/// RP1：（READY の中央値 ms、起動から 10 秒の（データ領域の数、ワーカーのスレッド））
fn rp1(exe: &Path) -> Result<(f64, u64, u64), String> {
    let mut vals = Vec::new();
    for i in 0..STARTUP_RUNS {
        flush_standby()?;
        let mut ide =
            proc::launch_opts(exe, &[], false).map_err(|e| format!("run {}: {e}", i + 1))?;
        vals.push(ide.ready_ms);
        eprintln!(
            "recoveryperf: RP1 run {:>2}/{STARTUP_RUNS}: {:.1} ms",
            i + 1,
            ide.ready_ms
        );
        ide.find_window(Duration::from_secs(3), Duration::from_millis(50));
        pause(300);
        ide.close();
        pause(500);
    }
    // 10 秒置いたときのデータ領域とスレッド
    let area = DataArea::new()?;
    let ed = launch_ed(exe, &[area.env()])?;
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if ed.ide.wait_exit(0) {
            return Err("the IDE exited during the 10 s wait".into());
        }
        pause(250);
    }
    let files = count_all(area.path());
    let t = thread_counts(ed.ide.pid).ok_or("cannot count the IDE threads")?;
    let workers = u64::from(t.app.saturating_sub(2 + t.watch));
    kill(ed);
    Ok((med(&vals), files, workers))
}

/// RP2 の 1 回：（READY の ms、READY → 確認の表示（C-003 かつ TaskDialog が見える）の ms）
fn rp2_run(exe: &Path) -> Result<(f64, f64), String> {
    let area = DataArea::new()?;
    fixtures::crashed(area.path(), 3, 1_048_576)?;
    flush_standby()?;
    let mut ide = proc::launch_opts(exe, &[area.env()], false)?;
    let (ready_ms, ready_q) = (ide.ready_ms, ide.ready_qpc);
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    let limit = Instant::now() + Duration::from_secs(5);
    let shown_q = loop {
        if ide.hwnd.0.is_null() {
            ide.find_window(Duration::ZERO, Duration::ZERO);
        } else {
            let seen = thread_has_dialog(thread_of(ide.hwnd));
            if seen
                && win
                    .probe_full(ide.hwnd, 0)
                    .is_some_and(|f| f.dialog_is("C-003"))
            {
                break proc::qpc();
            }
        }
        if Instant::now() > limit {
            return Err("C-003 and its TaskDialog did not appear within 5 s of READY".into());
        }
        pause(1);
    };
    let dialog_ms = proc::qpc_ms(ready_q, shown_q);
    pause(150);
    Answer::Esc.send(&ide);
    pause(200);
    ide.close();
    Ok((ready_ms, dialog_ms))
}

/// RP2：（READY の中央値、確認までの中央値）
fn rp2(exe: &Path) -> Result<(f64, f64), String> {
    let (mut ready, mut dlg) = (Vec::new(), Vec::new());
    for i in 0..STARTUP_RUNS {
        let (r, d) = rp2_run(exe).map_err(|e| format!("run {}: {e}", i + 1))?;
        eprintln!(
            "recoveryperf: RP2 run {:>2}/{STARTUP_RUNS}: READY {r:.1} ms, C-003 {d:.1} ms after READY",
            i + 1
        );
        ready.push(r);
        dlg.push(d);
        pause(500);
    }
    Ok((med(&ready), med(&dlg)))
}

// ---------------------------------------------------------------------------------------------
// RP3：アイドル

struct IdleRun {
    cpu_pct: f64,
    fires: u64,
    writes: u64,
    files_changed: u64,
}

fn rp3(exe: &Path) -> Result<IdleRun, String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch_open(exe, &rc.path("a.rs"), &[area.env()])?;
    ed.fg()?;
    input::key(VK_END, true, false);
    edit_and_wait_snapshot(&ed, "abcde")?;
    let inst = only_instance(&area)?;
    eprintln!("recoveryperf: RP3 snapshot written; waiting 10 s, then sampling for 60 s");
    pause(10_000);
    let s0 = stamp_dir(&inst);
    let r0 = rcv(&ed.full()?)?;
    let c0 = ed.ide.cpu_100ns().ok_or("the IDE exited")?;
    let q0 = proc::qpc();
    pause(60_000);
    let c1 = ed.ide.cpu_100ns().ok_or("the IDE exited")?;
    let q1 = proc::qpc();
    let r1 = rcv(&ed.full()?)?;
    let s1 = stamp_dir(&inst);
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    kill(ed);
    Ok(IdleRun {
        cpu_pct: cpu_pct(c1.saturating_sub(c0), proc::qpc_ms(q0, q1), cpus),
        fires: r1.timer_fires.saturating_sub(r0.timer_fires),
        writes: r1.writes.saturating_sub(r0.writes),
        files_changed: changed_files(&s0, &s1),
    })
}

// ---------------------------------------------------------------------------------------------
// RP4：退避の最中の入力の遅延

struct InputRun {
    p95_ms: f64,
    samples: usize,
    ui_us_max: u64,
}

fn rp4(exe: &Path) -> Result<InputRun, String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let log = std::env::temp_dir().join(format!("ulide-recoveryperf-{}.json", std::process::id()));
    let _ = fs::remove_file(&log);
    let log_s = path_s(&log);
    let ed = launch_open(
        exe,
        &rc.path("big10.txt"),
        &[area.env(), (proc::INPUT_LOG_ENV, &log_s)],
    )?;
    ed.fg()?;
    input::key(VK_END, true, false);
    let mut windows: Vec<(i64, i64)> = Vec::new();
    let mut ui_us_max = 0u64;
    let mut hits = 0usize;
    let run = (|| -> Result<(), String> {
        for round in 0..ROUNDS {
            let w0 = rcv(&ed.full()?)?.writes;
            let t_edit = proc::qpc();
            type_chars(&ed, "a")?;
            // 最後の編集の 5 秒後に退避が始まる：4.8 秒から in_flight を 10 ms ごとに見て、始まったらすぐ 10 文字
            sleep_until(
                Instant::now() + Duration::from_millis(4800u64.saturating_sub(qms(t_edit) as u64)),
            );
            let mut inflight = false;
            while qms(t_edit) < 6500.0 {
                let r = rcv(&ed.full()?)?;
                if r.in_flight >= 1 {
                    inflight = true;
                    break;
                }
                if r.writes > w0 {
                    break; // 見逃した（始まって終わっていた）
                }
                pause(10);
            }
            if !inflight {
                eprintln!(
                    "recoveryperf: RP4 round {}: the snapshot was already over (missed)",
                    round + 1
                );
            } else {
                hits += 1;
                ed.fg()?;
                let a = proc::qpc();
                let mut next = Instant::now();
                for _ in 0..BURST_CHARS {
                    input::type_text("a");
                    next += BURST_EVERY;
                    sleep_until(next);
                }
                windows.push((a, proc::qpc()));
            }
            let f = until(&ed, SNAP_WAIT_MS, 50, "the snapshot completes", |f| {
                f.recovery
                    .is_some_and(|r| r.writes > w0 && r.in_flight == 0)
            })?;
            ui_us_max = ui_us_max.max(rcv(&f)?.ui_us_last);
        }
        Ok(())
    })();
    ed.finish();
    let text = fs::read_to_string(&log).map_err(|e| format!("input log not written: {e}"));
    let _ = fs::remove_file(&log);
    run?;
    if hits == 0 {
        return Err(
            "the snapshot was never in flight when checked (10 MB should take > 10 ms)".into(),
        );
    }
    let (freq, samples) = parse_input_log(&text?).ok_or("input log could not be parsed")?;
    let mut lat: Vec<f64> = Vec::new();
    for (a, b) in windows {
        lat.extend(select_samples(freq, &samples, a, b));
    }
    if lat.is_empty() {
        return Err("the input log has no samples in the bursts".into());
    }
    Ok(InputRun {
        p95_ms: pct(&lat, 95),
        samples: lat.len(),
        ui_us_max,
    })
}

// ---------------------------------------------------------------------------------------------
// RP5：退避の費用

/// （ワーカーの中央値 ms、入力から完了までの最大 ms）
fn rp5_size(exe: &Path, file: &Path, what: &str) -> Result<(f64, f64), String> {
    let area = DataArea::new()?;
    let ed = launch_open(exe, file, &[area.env()])?;
    ed.fg()?;
    input::key(VK_END, true, false);
    let (mut worker, mut key_done) = (Vec::new(), Vec::new());
    for i in 0..ROUNDS {
        let w0 = rcv(&ed.full()?)?.writes;
        type_chars(&ed, "a")?;
        pause(4000);
        let f = until(&ed, SNAP_WAIT_MS, 50, "the snapshot is written", |f| {
            f.recovery
                .is_some_and(|r| r.writes > w0 && r.pending == 0 && r.in_flight == 0)
        })?;
        let r = rcv(&f)?;
        eprintln!(
            "recoveryperf: RP5 {what} round {:>2}/{ROUNDS}: worker {:.1} ms, key->done {:.0} ms",
            i + 1,
            r.worker_ms_last,
            r.key_to_done_ms_last
        );
        worker.push(r.worker_ms_last);
        key_done.push(r.key_to_done_ms_last);
    }
    kill(ed);
    Ok((med(&worker), pct(&key_done, 100)))
}

struct CostRun {
    w10m: f64,
    done10m_max: f64,
    w1m: f64,
    w100k: f64,
}

fn rp5(exe: &Path) -> Result<CostRun, String> {
    let rc = RcDir::create()?;
    let k100 = rc.path("k100.txt");
    fs::write(&k100, fixtures::ascii_lines(100 * 1024))
        .map_err(|e| format!("write k100.txt: {e}"))?;
    let (w10m, done10m_max) = rp5_size(exe, &rc.path("big10.txt"), "10 MB")?;
    let (w1m, _) = rp5_size(exe, &rc.path("one.txt"), "1 MB")?;
    let (w100k, _) = rp5_size(exe, &k100, "100 KB")?;
    Ok(CostRun {
        w10m,
        done10m_max,
        w1m,
        w100k,
    })
}

// ---------------------------------------------------------------------------------------------
// RP6：メモリ

fn pws_mb(ed: &Ed) -> Result<f64, String> {
    ed.ide
        .memory()
        .map(|(pws, _)| pws as f64 / MB)
        .ok_or_else(|| "cannot read the IDE memory".to_string())
}

/// （一時的な増加の最大、完了の 2 秒後の差、完了の 10 秒後のアイドルの PWS）
fn rp6(exe: &Path) -> Result<(f64, f64, f64), String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let ed = launch_open(exe, &rc.path("big10.txt"), &[area.env()])?;
    ed.fg()?;
    input::key(VK_END, true, false);
    pause(3000);
    let w0 = rcv(&ed.full()?)?.writes;
    let t_edit = proc::qpc();
    type_chars(&ed, "a")?;
    let mut samples: Vec<(f64, f64)> = Vec::new();
    let mut done_ms: Option<f64> = None;
    let mut next = Instant::now();
    let mut last_probe = Instant::now();
    loop {
        let now_ms = qms(t_edit);
        if now_ms >= 4000.0 {
            samples.push((now_ms, pws_mb(&ed)?));
        }
        if done_ms.is_none()
            && now_ms >= 5100.0
            && last_probe.elapsed() >= Duration::from_millis(100)
        {
            last_probe = Instant::now();
            if let Ok(f) = ed.full()
                && f.recovery
                    .is_some_and(|r| r.writes > w0 && r.in_flight == 0 && r.pending == 0)
            {
                done_ms = Some(now_ms);
            }
        }
        if let Some(d) = done_ms
            && now_ms >= d + 2000.0
        {
            break;
        }
        if now_ms > 20_000.0 {
            return Err("the snapshot did not complete within 20 s".into());
        }
        next += Duration::from_millis(10);
        sleep_until(next);
    }
    let (peak, after) =
        mem_deltas(&samples, 5000.0).ok_or("no memory samples before the snapshot")?;
    // 完了の 10 秒後（完了の 2 秒後まで測ったので、あと 8 秒）
    pause(8000);
    let idle = pws_mb(&ed)?;
    kill(ed);
    Ok((peak, after, idle))
}

// ---------------------------------------------------------------------------------------------
// RP7：復元

/// 1 回：Alt+R の送信 → 復元したタブが現れる（ダイアログなし・全文の長さ・未保存）まで（ms）
fn rp7_run(exe: &Path, size: usize) -> Result<f64, String> {
    let area = DataArea::new()?;
    let c = fixtures::crashed(area.path(), 1, size)?;
    let want = fnv1a(&c.tabs[0]);
    let ed = launch_ed(exe, &[area.env()])?;
    until(&ed, 10_000, 20, "C-003", |f| f.dialog_is("C-003"))?;
    if let Some(td) = dialog::task_dialog(&ed.ide) {
        input::ensure_foreground(td);
    }
    pause(300);
    let t0 = proc::qpc();
    if alt_is_free(VK_R) {
        input::chord_now(Mods::ALT, VK_R);
    } else {
        input::tap_now(VK_RETURN);
    }
    let limit = Instant::now() + Duration::from_secs(10);
    let t1 = loop {
        if let Ok(f) = ed.full()
            && f.dialog.is_none()
            && f.p.len == size as u64
            && f.tabs.iter().any(|t| t.dirty)
        {
            break proc::qpc();
        }
        if Instant::now() > limit {
            return Err("the restored tab did not appear within 10 s".into());
        }
        pause(2);
    };
    let ms = proc::qpc_ms(t0, t1);
    let f = ed.full()?;
    if f.p.hash != want {
        return Err("the restored content does not match the snapshot".into());
    }
    kill(ed);
    Ok(ms)
}

fn rp7_size(exe: &Path, size: usize, what: &str) -> Result<f64, String> {
    let mut v = Vec::new();
    for i in 0..ROUNDS {
        let ms = rp7_run(exe, size).map_err(|e| format!("{what} run {}: {e}", i + 1))?;
        eprintln!(
            "recoveryperf: RP7 {what} run {:>2}/{ROUNDS}: {ms:.1} ms",
            i + 1
        );
        v.push(ms);
        pause(300);
    }
    Ok(med(&v))
}

// ---------------------------------------------------------------------------------------------
// RP8：ログの費用

struct LogRun {
    thread_before: bool,
    record_us_max: u64,
    record_us_p95: u64,
    write_p50_ms: f64,
}

/// Ctrl+S → E-1xx が出る → Enter で閉じる
fn save_fails(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    until(ed, 5000, 20, "an error dialog after Ctrl+S", |f| {
        f.dialog.as_deref().is_some_and(|d| d.starts_with("E-"))
    })?;
    pause(150);
    Answer::Enter.send(&ed.ide);
    until(ed, 5000, 20, "the error dialog closes", |f| {
        f.dialog.is_none()
    })?;
    Ok(())
}

fn rp8(exe: &Path) -> Result<LogRun, String> {
    let rc = RcDir::create()?;
    let area = DataArea::new()?;
    let sub = rc.path("rp8");
    fs::create_dir_all(&sub).map_err(|e| format!("create rp8: {e}"))?;
    for i in 1..=LOG_FAILS {
        fs::write(sub.join(format!("f{i}.txt")), format!("file {i}\n"))
            .map_err(|e| format!("write f{i}.txt: {e}"))?;
    }
    let ed = launch_ed(exe, &[area.env()])?;
    let before = errl(&ed.full()?)?;
    let mut write_ms: Vec<f64> = Vec::new();
    for i in 1..=LOG_FAILS {
        let name = format!("f{i}.txt");
        // 開く・1 文字入力（書ける間に）→ 書けなくして Ctrl+S（E-104）→ 戻す
        ed.fg()?;
        input::chord(Mods::CTRL, VK_O);
        dialog::pick(&ed.ide, &sub.join(&name))?;
        until(&ed, 10_000, 20, "the file opens", |f| {
            f.is_active(&name) && !f.busy() && f.dialog.is_none()
        })?;
        focus_editor(&ed)?;
        type_chars(&ed, "x")?;
        until(&ed, 5000, 20, "typing marks the tab unsaved", |f| f.dirty())?;
        let guard = fixtures::nowrite(&sub)?;
        let r = save_fails(&ed);
        let f = r.and_then(|()| {
            until(&ed, 5000, 20, "the failure is logged", |f| {
                f.errlog.is_some_and(|e| e.written >= i as u64)
            })
        });
        drop(guard);
        let f = f?;
        // 1 件ずつの時間（失敗 1 回につき書き込み 1 件。`write_ms_max` の累積の最大ではない）
        write_ms.push(errl(&f)?.write_ms_last);
        if i % 10 == 0 {
            eprintln!("recoveryperf: RP8 {i}/{LOG_FAILS} failures logged");
        }
    }
    let last = errl(&ed.full()?)?;
    kill(ed);
    if last.records < LOG_FAILS as u64 {
        return Err(format!(
            "errlog.records is {} after {LOG_FAILS} failures",
            last.records
        ));
    }
    Ok(LogRun {
        thread_before: before.thread,
        record_us_max: last.record_us_max,
        record_us_p95: last.record_us_p95,
        write_p50_ms: med(&write_ms),
    })
}

// ---------------------------------------------------------------------------------------------
// 実行

/// 項目を 1 つ実行する。失敗（測れなかった）は理由を記録して None
fn stage<T>(
    name: &str,
    errors: &mut Vec<String>,
    f: impl FnOnce() -> Result<T, String>,
) -> Option<T> {
    // 調べるとき用：`ULIDE_PERF_ONLY=RP6,RP8` で指定の項目だけ（他は「測っていない」になり合否は出ない）
    if let Ok(only) = std::env::var("ULIDE_PERF_ONLY")
        && !only
            .split(',')
            .any(|k| !k.trim().is_empty() && name.starts_with(k.trim()))
    {
        errors.push(format!("{name}: skipped (ULIDE_PERF_ONLY)"));
        return None;
    }
    eprintln!("recoveryperf: {name} ...");
    match f() {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("recoveryperf: {name}: could not measure: {e}");
            errors.push(format!("{name}: {e}"));
            None
        }
    }
}

/// 単位 #10 の記録（`target\ulide-perf\baseline\startup.json`）の（起動の中央値 ms、exe の大きさ B）
fn read_baseline() -> (Option<f64>, Option<u64>) {
    let p = fixtures::target_dir()
        .join("ulide-perf")
        .join("baseline")
        .join("startup.json");
    let Ok(text) = fs::read_to_string(p) else {
        return (None, None);
    };
    (
        num_after(&text, "median_ms"),
        num_after(&text, "exe_bytes").map(|b| b as u64),
    )
}

/// `recoveryperf`（RP1〜RP9）
pub fn run(exe: &Path) -> Result<Report, String> {
    if !exe.exists() {
        return Err(format!("exe not found: {}", exe.display()));
    }
    let real_before = real_area_stamp();
    let (base_startup, base_exe) = read_baseline();
    let mut p = Perf::default();
    let mut errors: Vec<String> = Vec::new();

    if let Some((p50, files, workers)) = stage("RP1 startup (clean)", &mut errors, || rp1(exe)) {
        p.startup_clean_p50_ms = p50;
        p.startup_clean_delta_ms = base_startup.map_or(f64::NAN, |b| p50 - b);
        p.area_files_10s = Some(files);
        p.worker_threads_10s = Some(workers);
    }
    if let Some((ready, dlg)) = stage("RP2 startup (with a crashed window)", &mut errors, || {
        rp2(exe)
    }) {
        p.startup_crash_p50_ms = ready;
        p.startup_crash_delta_ms = ready - p.startup_clean_p50_ms;
        p.dialog_after_ready_p50_ms = dlg;
    }
    if let Some(r) = stage("RP3 idle with a dirty tab", &mut errors, || rp3(exe)) {
        p.idle_dirty_cpu_pct = r.cpu_pct;
        p.idle_timer_fires = Some(r.fires);
        p.idle_writes = Some(r.writes);
        p.idle_files_changed = Some(r.files_changed);
    }
    if let Some(r) = stage("RP4 input latency during a snapshot", &mut errors, || {
        rp4(exe)
    }) {
        p.snap_input_p95_ms = r.p95_ms;
        p.snap_input_samples = r.samples as u64;
        p.snap_ui_us_max = Some(r.ui_us_max);
    }
    if let Some(r) = stage("RP5 snapshot cost", &mut errors, || rp5(exe)) {
        p.snap10m_worker_p50_ms = r.w10m;
        p.snap10m_key_to_done_max_ms = r.done10m_max;
        p.snap1m_worker_p50_ms = r.w1m;
        p.snap100k_worker_p50_ms = r.w100k;
    }
    if let Some((peak, after, idle)) = stage("RP6 memory", &mut errors, || rp6(exe)) {
        p.snap_peak_delta_mb = peak;
        p.snap_after_delta_mb = after;
        p.idle_pws_mb = idle;
    }
    if let Some((a, b)) = stage("RP7 restore", &mut errors, || {
        Ok((
            rp7_size(exe, 1_048_576, "1 MB")?,
            rp7_size(exe, 10 * 1_048_576, "10 MB")?,
        ))
    }) {
        p.restore1m_p50_ms = a;
        p.restore10m_p50_ms = b;
    }
    if let Some(r) = stage("RP8 error-log cost", &mut errors, || rp8(exe)) {
        p.log_thread_before = Some(r.thread_before);
        p.log_record_us_max = Some(r.record_us_max);
        p.log_record_us_p95 = Some(r.record_us_p95);
        p.log_write_p50_ms = r.write_p50_ms;
    }
    if let Some(bytes) = stage("RP9 exe size", &mut errors, || {
        fs::metadata(exe)
            .map(|m| m.len())
            .map_err(|e| format!("cannot stat the exe: {e}"))
    }) {
        let (d, mb) = exe_numbers(bytes, base_exe.unwrap_or(UNIT10_EXE_BYTES));
        p.exe_delta_kb = d;
        p.exe_mb = mb;
    }
    p.real_area_untouched = real_area_stamp() == real_before;
    p.errors = errors;
    Ok(Report {
        json: p.json(),
        summary: p.summary(),
        pass: p.pass(),
    })
}

// ---------------------------------------------------------------------------------------------
// recoverykill

/// 決まった乱数の種（試行 `i` は `KILL_SEED` と `i` から作る：同じ道具なら毎回同じ計画）
pub const KILL_SEED: u64 = 0x011A_0012_5EED_0001;
/// 参考の連続入力の回数と長さ
const CONTINUOUS_RUNS: usize = 5;
/// 「その後 5 秒以上の間があった」の 5 秒
const QUIET_MS: u64 = 5000;
/// A-001：最大待ち 5 秒＋タイマー（`TIMER_SLACK` 16 ms）と書き込みの余裕。強制終了のこれ以上前に送った文字は必ず復元に含まれる
pub const GUARANTEE_MARGIN_MS: u64 = 6000;

/// SplitMix64（決まった種から決まった列）
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `lo..=hi`
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next_u64() % (hi - lo + 1)
    }

    /// `a`〜`z`
    pub fn letter(&mut self) -> char {
        (b'a' + self.range(0, 25) as u8) as char
    }
}

/// 試行の種
pub fn trial_seed(i: usize) -> u64 {
    KILL_SEED ^ (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// 1 回の入力の計画：（開始からの ms、文字）と強制終了の時刻（ms）
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub events: Vec<(u64, char)>,
    pub kill_ms: u64,
    pub bursts: usize,
}

/// 連続入力（`typing_ms`）：50〜150 ms ごとに 1 文字。`start` から。次の開始を返す
fn type_burst(rng: &mut Rng, start: u64, typing_ms: u64, events: &mut Vec<(u64, char)>) {
    let mut t = start;
    while t < start + typing_ms {
        events.push((t, rng.letter()));
        t += rng.range(50, 150);
    }
}

/// A-012：「1〜3 秒の連続入力 → 5.5〜8 秒の間」を 2〜4 回 → 最後の間の後 0〜4.5 秒（この間も入力を続ける）で強制終了
pub fn plan_trial(seed: u64) -> Plan {
    let mut rng = Rng::new(seed);
    let bursts = rng.range(2, 4) as usize;
    let mut events = Vec::new();
    let mut t = 0;
    for _ in 0..bursts {
        let typing = rng.range(1000, 3000);
        type_burst(&mut rng, t, typing, &mut events);
        t += typing + rng.range(5500, 8000);
    }
    let last = rng.range(0, 4500);
    type_burst(&mut rng, t, last, &mut events);
    Plan {
        events,
        kill_ms: t + last,
        bursts,
    }
}

/// 参考：20 秒の連続入力（100 ms ごと）の途中（8〜18 秒）で強制終了
pub fn plan_continuous(seed: u64) -> Plan {
    let mut rng = Rng::new(seed);
    let kill_ms = rng.range(8000, 18_000);
    let events = (0..)
        .map(|i| i * 100)
        .take_while(|&t| t < kill_ms)
        .map(|t| (t, rng.letter()))
        .collect();
    Plan {
        events,
        kill_ms,
        bursts: 1,
    }
}

/// 「強制終了の 5 秒以上前に送り、その後 5 秒以上の間があった」文字の数。`sent` は送った（ms、文字）、`kill_ms` は強制終了の時刻。
/// 文字 `i` の後の間 ＝ 次の文字（無ければ強制終了）までの時間。5 秒以上の間のうち最後のものの手前までが対象（接頭辞）
pub fn committed_len(sent: &[(u64, char)], kill_ms: u64) -> usize {
    let mut m = 0;
    for (i, &(t, _)) in sent.iter().enumerate() {
        let next = sent.get(i + 1).map_or(kill_ms, |s| s.0);
        if next.saturating_sub(t) >= QUIET_MS {
            m = i + 1;
        }
    }
    m
}

/// A-001（最大待ち 5 秒）：強制終了の `GUARANTEE_MARGIN_MS` 以上前に送った文字の数（`sent` は時刻の昇順）
pub fn guaranteed_len(sent: &[(u64, char)], kill_ms: u64) -> usize {
    sent.iter()
        .take_while(|s| s.0 + GUARANTEE_MARGIN_MS <= kill_ms)
        .count()
}

/// 復元に含まれていなければならない文字の数：5 秒の間があった文字（A-012）と、6 秒以上前の文字（A-001）の多い方
pub fn required_len(sent: &[(u64, char)], kill_ms: u64) -> usize {
    committed_len(sent, kill_ms).max(guaranteed_len(sent, kill_ms))
}

/// 復元した内容（ハッシュ・長さ）が `orig` ＋ `typed` の先頭 k 文字（k ≥ `min_k`）に一致するときの最小の k
pub fn matching_prefix(
    orig: &[u8],
    typed: &str,
    min_k: usize,
    hash: u64,
    len: u64,
) -> Option<usize> {
    let mut buf = orig.to_vec();
    let bytes = typed.as_bytes();
    buf.extend_from_slice(&bytes[..min_k.min(bytes.len())]);
    for k in min_k..=bytes.len() {
        if k > min_k {
            buf.push(bytes[k - 1]);
        }
        if buf.len() as u64 == len && fnv1a(&buf) == hash {
            return Some(k);
        }
    }
    None
}

/// 参考：失われた入力の秒数 ＝ 強制終了の時刻 − 復元に含まれた最後の文字の時刻（何も復元されなければ最初の文字の時刻）
pub fn lost_seconds(sent: &[(u64, char)], restored: usize, kill_ms: u64) -> f64 {
    let from = match restored {
        0 => sent.first().map_or(kill_ms, |s| s.0),
        k => sent[k.min(sent.len()) - 1].0,
    };
    kill_ms.saturating_sub(from) as f64 / 1000.0
}

/// 計画どおりに入力して強制終了する。（送った（ms、文字）、強制終了の ms）
fn drive(ed: &Ed, plan: &Plan) -> Result<(Vec<(u64, char)>, u64), String> {
    let start = Instant::now();
    let mut sent = Vec::with_capacity(plan.events.len());
    let mut prev = 0u64;
    for &(off, ch) in &plan.events {
        sleep_until(start + Duration::from_millis(off));
        if off.saturating_sub(prev) > 1000 && !input::ensure_foreground(ed.ide.hwnd) {
            return Err("lost the foreground between the bursts".into());
        }
        prev = off;
        let t = start.elapsed().as_millis() as u64;
        input::type_text(&ch.to_string());
        sent.push((t, ch));
    }
    sleep_until(start + Duration::from_millis(plan.kill_ms));
    let kill_ms = start.elapsed().as_millis() as u64;
    ed.ide.terminate();
    Ok((sent, kill_ms))
}

/// 同じデータ領域で再起動して、あれば［復元する］。復元したタブの（ハッシュ、長さ）。確認が出なければ None
fn restart_and_restore(exe: &Path, area: &DataArea) -> Result<Option<(u64, u64)>, String> {
    let ed = launch_ed(exe, &[area.env()])?;
    let t0 = proc::qpc();
    let mut quiet_since: Option<Instant> = None;
    let shown = loop {
        if let Ok(f) = ed.full() {
            if f.dialog_is("C-003") {
                break true;
            }
            if f.dialog.is_none() && f.recovery.is_some_and(|r| r.scan_done && r.candidates == 0) {
                if quiet_since.get_or_insert(Instant::now()).elapsed() >= Duration::from_secs(2) {
                    break false;
                }
            } else {
                quiet_since = None;
            }
        }
        if qms(t0) > 12_000.0 {
            return Err("neither C-003 nor a finished startup check within 12 s".into());
        }
        pause(20);
    };
    if !shown {
        kill(ed);
        return Ok(None);
    }
    if let Some(td) = dialog::task_dialog(&ed.ide) {
        input::ensure_foreground(td);
    }
    press_restore(&ed.ide);
    let f = until(&ed, 10_000, 20, "the restore finishes", |f| {
        f.dialog.is_none()
            && f.recovery.is_some_and(|r| r.scan_done)
            && f.tabs.iter().any(|t| t.dirty)
    })?;
    let out = (f.p.hash, f.p.len);
    kill(ed);
    Ok(Some(out))
}

/// 1 回：起動 → 計画どおりの入力 → 強制終了 → 再起動 → 復元。（送った文字、強制終了の ms、復元した内容、元の内容）
type Session = (Vec<(u64, char)>, u64, Option<(u64, u64)>, Vec<u8>);

fn session(exe: &Path, rc: &RcDir, tag: &str, plan: &Plan) -> Result<Session, String> {
    let area = DataArea::new()?;
    // `a.rs` の写しを開く（元の `a.rs` は他の試行と共有しない）
    let dir = rc.path(tag);
    fs::create_dir_all(&dir).map_err(|e| format!("create {tag}: {e}"))?;
    let file = dir.join("a.rs");
    fs::copy(rc.path("a.rs"), &file).map_err(|e| format!("copy a.rs: {e}"))?;
    let orig = fs::read(&file).map_err(|e| format!("read a.rs: {e}"))?;
    let ed = launch_open(exe, &file, &[area.env()])?;
    ed.fg()?;
    input::key(VK_END, true, false);
    let h0 = ed.full()?.p.hash;
    if h0 != fnv1a(&orig) {
        return Err("the opened document differs from the file".into());
    }
    let (sent, kill_ms) = drive(&ed, plan)?;
    drop(ed);
    let restored = restart_and_restore(exe, &area)?;
    Ok((sent, kill_ms, restored, orig))
}

/// `recoverykill [--runs N]`（AC-096・A-012）
pub fn run_kill(exe: &Path, runs: usize) -> Result<Report, String> {
    if !exe.exists() {
        return Err(format!("exe not found: {}", exe.display()));
    }
    let rc = RcDir::create()?;
    let (mut passed, mut errors) = (0usize, 0usize);
    let mut failures: Vec<usize> = Vec::new();
    for i in 0..runs {
        let plan = plan_trial(trial_seed(i));
        let outcome = session(exe, &rc, &format!("k{i}"), &plan).and_then(
            |(sent, kill_ms, restored, orig)| {
                let m = required_len(&sent, kill_ms);
                let typed: String = sent.iter().map(|s| s.1).collect();
                let (hash, len) =
                    restored.ok_or_else(|| "nothing was offered for restore".to_string())?;
                matching_prefix(&orig, &typed, m, hash, len)
                    .map(|k| (m, k, sent.len()))
                    .ok_or_else(|| {
                        format!("the restored content lacks the {m} committed character(s)")
                    })
            },
        );
        match outcome {
            Ok((m, k, n)) => {
                passed += 1;
                eprintln!(
                    "recoverykill run {:>2}/{runs}: ok ({} bursts; {m} committed, {k} restored of {n} sent)",
                    i + 1,
                    plan.bursts
                );
            }
            Err(e) => {
                failures.push(i + 1);
                if e.starts_with("the restored") || e.starts_with("nothing was offered") {
                    // 製品の失敗（判定できた）
                } else {
                    errors += 1;
                }
                eprintln!("recoverykill run {:>2}/{runs}: FAIL: {e}", i + 1);
            }
        }
        pause(300);
    }
    if errors == runs && runs > 0 {
        return Err("every run failed before it could be judged (see the messages above)".into());
    }
    // 20 秒の連続入力の途中で強制終了（A-001：6 秒以上前の文字は合否に含める。失われた秒数も記録する）
    let mut lost: Vec<f64> = Vec::new();
    let mut cont_failures: Vec<usize> = Vec::new();
    for i in 0..CONTINUOUS_RUNS {
        let plan = plan_continuous(trial_seed(1000 + i));
        match session(exe, &rc, &format!("c{i}"), &plan) {
            Ok((sent, kill_ms, restored, orig)) => {
                let typed: String = sent.iter().map(|s| s.1).collect();
                let need = required_len(&sent, kill_ms);
                let k = match restored {
                    None => None,
                    Some((hash, len)) => matching_prefix(&orig, &typed, 0, hash, len),
                };
                let ok = k.is_some_and(|k| k >= need);
                if !ok {
                    cont_failures.push(i + 1);
                }
                let v = lost_seconds(&sent, k.unwrap_or(0), kill_ms);
                eprintln!(
                    "recoverykill continuous {}/{CONTINUOUS_RUNS}: killed at {:.1} s, {need} required, restored {}, lost {} s -> {}",
                    i + 1,
                    kill_ms as f64 / 1000.0,
                    k.map_or("none/unmatched".to_string(), |k| k.to_string()),
                    json_num(v),
                    if ok { "ok" } else { "FAIL" }
                );
                lost.push(v);
            }
            Err(e) => {
                cont_failures.push(i + 1);
                eprintln!(
                    "recoverykill continuous {}/{CONTINUOUS_RUNS}: FAIL: {e}",
                    i + 1
                );
                lost.push(f64::NAN);
            }
        }
        pause(300);
    }
    let pass = passed == runs && failures.is_empty() && cont_failures.is_empty();
    let cont = KillCont {
        runs: CONTINUOUS_RUNS,
        failures: &cont_failures,
    };
    Ok(Report {
        json: kill_json(runs, passed, &failures, &lost, &cont, pass),
        summary: format!(
            "recoverykill: {passed}/{runs} passed, failures {failures:?}; continuous typing (A-001, chars >= {} s before the kill must be restored) failures {cont_failures:?} of {CONTINUOUS_RUNS}, lost seconds {} -> {}",
            GUARANTEE_MARGIN_MS / 1000,
            lost.iter()
                .map(|v| json_num(*v))
                .collect::<Vec<_>>()
                .join(", "),
            if pass { "PASS" } else { "FAIL" }
        ),
        pass,
    })
}

/// 連続入力の強制終了の結果（A-001：合否に含める）
pub struct KillCont<'a> {
    pub runs: usize,
    pub failures: &'a [usize],
}

/// `{"kind":"recoverykill","runs":20,"passed":20,"failures":[..],"continuous_lost_s":[..],"continuous_runs":5,"continuous_failures":[..],"guarantee_margin_s":6,"pass":true}`
pub fn kill_json(
    runs: usize,
    passed: usize,
    failures: &[usize],
    lost: &[f64],
    cont: &KillCont,
    pass: bool,
) -> String {
    let list = |v: &[usize]| v.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
    format!(
        "{{\"kind\":{},\"runs\":{runs},\"passed\":{passed},\"failures\":[{}],\"continuous_lost_s\":[{}],\"continuous_runs\":{},\"continuous_failures\":[{}],\"guarantee_margin_s\":{},\"pass\":{}}}",
        json_str("recoverykill"),
        list(failures),
        lost.iter()
            .map(|v| json_num(*v))
            .collect::<Vec<_>>()
            .join(","),
        cont.runs,
        list(cont.failures),
        GUARANTEE_MARGIN_MS / 1000,
        json_bool(pass)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> Perf {
        Perf {
            startup_clean_p50_ms: 60.0,
            startup_clean_delta_ms: 0.5,
            area_files_10s: Some(0),
            worker_threads_10s: Some(0),
            startup_crash_p50_ms: 61.0,
            startup_crash_delta_ms: 1.0,
            dialog_after_ready_p50_ms: 120.0,
            idle_dirty_cpu_pct: 0.0,
            idle_timer_fires: Some(0),
            idle_writes: Some(0),
            idle_files_changed: Some(0),
            snap_input_p95_ms: 5.0,
            snap_input_samples: 100,
            snap_ui_us_max: Some(300),
            snap10m_worker_p50_ms: 120.0,
            snap10m_key_to_done_max_ms: 5300.0,
            snap1m_worker_p50_ms: 12.0,
            snap100k_worker_p50_ms: 3.0,
            snap_peak_delta_mb: 1.0,
            snap_after_delta_mb: 0.0,
            idle_pws_mb: 25.0,
            restore1m_p50_ms: 80.0,
            restore10m_p50_ms: 300.0,
            log_record_us_max: Some(90),
            log_record_us_p95: Some(20),
            log_write_p50_ms: 1.0,
            log_thread_before: Some(false),
            exe_delta_kb: 40.0,
            exe_mb: 2.0,
            real_area_untouched: true,
            errors: Vec::new(),
        }
    }

    #[test]
    fn good_report_passes_every_item() {
        let p = good();
        assert!(p.checks().iter().all(|c| c.1), "{:?}", p.checks());
        assert!(p.pass());
        let ids: Vec<&str> = p.checks().iter().map(|c| c.0).collect();
        assert_eq!(
            ids,
            [
                "RP1", "RP2", "RP3", "RP4", "RP5", "RP6", "RP7", "RP8", "RP9"
            ]
        );
    }

    #[test]
    fn boundaries_are_inclusive_and_over_fails() {
        let mut p = good();
        p.startup_clean_p50_ms = 100.0;
        p.startup_clean_delta_ms = 1.0;
        p.startup_crash_delta_ms = 2.0;
        p.dialog_after_ready_p50_ms = 300.0;
        p.idle_dirty_cpu_pct = 0.1;
        p.snap_input_p95_ms = 16.7;
        p.snap_ui_us_max = Some(1000);
        p.snap10m_worker_p50_ms = 300.0;
        p.snap10m_key_to_done_max_ms = 6000.0;
        p.snap1m_worker_p50_ms = 40.0;
        p.snap100k_worker_p50_ms = 15.0;
        p.snap_peak_delta_mb = 2.0;
        p.snap_after_delta_mb = 0.2;
        p.idle_pws_mb = 30.0;
        p.restore1m_p50_ms = 200.0;
        p.restore10m_p50_ms = 500.0;
        p.log_record_us_p95 = Some(50);
        p.log_write_p50_ms = 5.0;
        p.exe_delta_kb = 250.0;
        p.exe_mb = 10.0;
        assert!(p.pass(), "{:?}", p.checks());
        // 1 つ超えると、その項目だけ不合格
        type Mutate = fn(&mut Perf);
        let cases: [(usize, Mutate); 9] = [
            (0, |p| p.startup_clean_p50_ms = 100.1),
            (1, |p| p.startup_crash_delta_ms = 2.1),
            (2, |p| p.idle_writes = Some(1)),
            (3, |p| p.snap_ui_us_max = Some(1001)),
            (4, |p| p.snap1m_worker_p50_ms = 40.1),
            (5, |p| p.snap_after_delta_mb = 0.21),
            (6, |p| p.restore10m_p50_ms = 500.1),
            (7, |p| p.log_record_us_p95 = Some(51)),
            (8, |p| p.exe_delta_kb = 250.1),
        ];
        for (i, f) in cases {
            let mut q = good();
            f(&mut q);
            let c = q.checks();
            assert!(!c[i].1, "RP{} should fail", i + 1);
            assert_eq!(c.iter().filter(|x| !x.1).count(), 1, "{c:?}");
            assert!(!q.pass());
        }
    }

    #[test]
    fn unmeasured_values_fail_but_missing_unit10_record_does_not() {
        let mut p = good();
        p.startup_clean_delta_ms = f64::NAN; // 単位 #10 の記録が無い：記録だけ
        assert!(p.pass());
        assert!(p.summary().contains("not judged"));
        let mut q = good();
        q.restore1m_p50_ms = f64::NAN;
        assert!(!q.pass());
        let mut r = good();
        r.area_files_10s = None;
        assert!(!r.pass());
        let mut s = good();
        s.errors.push("RP8: x".into());
        assert!(!s.pass());
        let mut t = good();
        t.real_area_untouched = false;
        assert!(!t.pass());
        let mut u = good();
        u.snap_input_samples = 89;
        assert!(!u.pass());
        let mut v = good();
        v.log_thread_before = Some(true);
        assert!(!v.pass());
    }

    #[test]
    fn json_has_the_contract_keys_in_order() {
        let j = good().json();
        let keys = [
            "kind",
            "startup_clean_p50_ms",
            "startup_clean_delta_ms",
            "area_files_10s",
            "worker_threads_10s",
            "startup_crash_p50_ms",
            "startup_crash_delta_ms",
            "dialog_after_ready_p50_ms",
            "idle_dirty_cpu_pct",
            "idle_timer_fires",
            "idle_writes",
            "snap_input_p95_ms",
            "snap_ui_us_max",
            "snap10m_worker_p50_ms",
            "snap10m_key_to_done_max_ms",
            "snap1m_worker_p50_ms",
            "snap100k_worker_p50_ms",
            "snap_peak_delta_mb",
            "snap_after_delta_mb",
            "idle_pws_mb",
            "restore1m_p50_ms",
            "restore10m_p50_ms",
            "log_record_us_max",
            "log_record_us_p95",
            "log_write_p50_ms",
            "log_thread_before",
            "exe_delta_kb",
            "exe_mb",
            "real_area_untouched",
            "pass",
        ];
        let mut at = 0;
        for k in keys {
            let pos = j[at..]
                .find(&format!("\"{k}\":"))
                .unwrap_or_else(|| panic!("key {k} missing or out of order in {j}"));
            at += pos + k.len();
        }
        assert!(j.starts_with("{\"kind\":\"recoveryperf\","));
        assert!(j.ends_with("\"pass\":true}"));
        assert!(j.contains("\"log_thread_before\":false"));
        assert!(j.contains("\"real_area_untouched\":true"));
        assert_eq!(j.matches('{').count(), 1);
    }

    #[test]
    fn json_nulls_for_unmeasured() {
        let j = Perf::default().json();
        assert!(j.contains("\"startup_clean_p50_ms\":null"));
        assert!(j.contains("\"area_files_10s\":null"));
        assert!(j.contains("\"log_thread_before\":null"));
        assert!(j.ends_with("\"pass\":false}"));
    }

    #[test]
    fn num_after_reads_startup_json() {
        let s = "{\"kind\":\"startup\",\"mode\":\"cold\",\"runs\":20,\"median_ms\":64.70,\"p95_ms\":74.30,\"pass\":true}";
        assert_eq!(num_after(s, "median_ms"), Some(64.7));
        assert_eq!(num_after(s, "runs"), Some(20.0));
        assert_eq!(num_after(s, "exe_bytes"), None);
        assert_eq!(
            num_after("{\"exe_bytes\":1816064}", "exe_bytes"),
            Some(1_816_064.0)
        );
    }

    #[test]
    fn exe_numbers_are_kib_delta_and_mib() {
        let (d, mb) = exe_numbers(UNIT10_EXE_BYTES + 81_920, UNIT10_EXE_BYTES);
        assert_eq!(d, 80.0);
        assert!((mb - 1.8).abs() < 0.05);
        assert!(exe_numbers(1000, 2048).0 < 0.0);
    }

    #[test]
    fn mem_deltas_use_the_median_before_the_start() {
        let mut s: Vec<(f64, f64)> = (0..100)
            .map(|i| (4000.0 + f64::from(i) * 10.0, 20.0))
            .collect();
        // 開始（5000 ms）の後に +1.5 MiB の山、最後は +0.1
        s.push((5200.0, 21.5));
        s.push((7200.0, 20.1));
        let (peak, after) = mem_deltas(&s, 5000.0).unwrap();
        assert!((peak - 1.5).abs() < 1e-9);
        assert!((after - 0.1).abs() < 1e-9);
        assert_eq!(mem_deltas(&[], 5000.0), None);
        assert_eq!(mem_deltas(&[(5100.0, 1.0)], 5000.0), None);
    }

    #[test]
    fn changed_files_counts_added_removed_and_modified() {
        let t = SystemTime::UNIX_EPOCH;
        let t2 = t + Duration::from_secs(1);
        let a: Stamp = [("a".into(), (1, Some(t))), ("b".into(), (2, Some(t)))].into();
        assert_eq!(changed_files(&a, &a.clone()), 0);
        let mut b = a.clone();
        b.insert("b".into(), (2, Some(t2)));
        assert_eq!(changed_files(&a, &b), 1);
        b.remove("a");
        b.insert("c".into(), (0, None));
        assert_eq!(changed_files(&a, &b), 3);
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut a = Rng::new(KILL_SEED);
        let mut b = Rng::new(KILL_SEED);
        let va: Vec<u64> = (0..50).map(|_| a.next_u64()).collect();
        let vb: Vec<u64> = (0..50).map(|_| b.next_u64()).collect();
        assert_eq!(va, vb);
        assert_ne!(va[0], va[1]);
        assert_ne!(Rng::new(1).next_u64(), Rng::new(2).next_u64());
        let mut r = Rng::new(7);
        for _ in 0..1000 {
            let v = r.range(50, 150);
            assert!((50..=150).contains(&v));
            assert!(r.letter().is_ascii_lowercase());
        }
        assert_eq!(Rng::new(3).range(5, 5), 5);
    }

    #[test]
    fn plans_are_reproducible_and_follow_a012() {
        assert_eq!(plan_trial(trial_seed(3)), plan_trial(trial_seed(3)));
        assert_ne!(plan_trial(trial_seed(3)), plan_trial(trial_seed(4)));
        for i in 0..20 {
            let p = plan_trial(trial_seed(i));
            assert!((2..=4).contains(&p.bursts));
            assert!(!p.events.is_empty());
            assert!(p.events.windows(2).all(|w| w[0].0 < w[1].0));
            // 連続入力の中は 50〜150 ms、間は 5.5 秒以上
            let sent: Vec<(u64, char)> = p.events.clone();
            let gaps: Vec<u64> = sent.windows(2).map(|w| w[1].0 - w[0].0).collect();
            assert!(
                gaps.iter()
                    .all(|&g| (50..=150).contains(&g) || g >= 5500 - 150)
            );
            let big = gaps.iter().filter(|&&g| g >= 5000).count();
            assert!(
                big == p.bursts - 1 || big == p.bursts,
                "bursts {} gaps {big}",
                p.bursts
            );
            // 強制終了は最後の文字より後、最後の間の後 0〜4.5 秒
            assert!(p.kill_ms >= p.events.last().unwrap().0);
            // 最初の連続入力の分は必ず「5 秒以上の間が後に続く」：committed が 1 以上
            assert!(committed_len(&p.events, p.kill_ms) >= 1);
        }
        let c = plan_continuous(trial_seed(1000));
        assert!((8000..=18_000).contains(&c.kill_ms));
        assert!(
            c.events
                .iter()
                .enumerate()
                .all(|(i, e)| e.0 == i as u64 * 100)
        );
        assert_eq!(committed_len(&c.events, c.kill_ms), 0);
    }

    #[test]
    fn committed_len_counts_chars_followed_by_a_5s_quiet() {
        let s = [
            (0, 'a'),
            (100, 'b'),
            (5200, 'c'),
            (5300, 'd'),
            (11_000, 'e'),
        ];
        // b の後に 5.1 秒、d の後に 5.7 秒（e が次）
        assert_eq!(committed_len(&s, 11_100), 4);
        // e の後に強制終了まで 5 秒ちょうど
        assert_eq!(committed_len(&s, 16_000), 5);
        // 4.9 秒
        assert_eq!(committed_len(&s, 15_900), 4);
        assert_eq!(committed_len(&[], 9000), 0);
        assert_eq!(committed_len(&[(0, 'a'), (50, 'b')], 4000), 0);
    }

    #[test]
    fn matching_prefix_finds_the_restored_length() {
        let orig = b"line\n";
        let typed = "abcdef";
        let h = |k: usize| {
            let mut v = orig.to_vec();
            v.extend_from_slice(&typed.as_bytes()[..k]);
            (fnv1a(&v), v.len() as u64)
        };
        let (hash, len) = h(4);
        assert_eq!(matching_prefix(orig, typed, 3, hash, len), Some(4));
        assert_eq!(matching_prefix(orig, typed, 4, hash, len), Some(4));
        // 必要な 5 文字より短い復元は不合格
        assert_eq!(matching_prefix(orig, typed, 5, hash, len), None);
        let (hash6, len6) = h(6);
        assert_eq!(matching_prefix(orig, typed, 2, hash6, len6), Some(6));
        assert_eq!(matching_prefix(orig, typed, 0, h(0).0, h(0).1), Some(0));
        // 内容が違えば None（長さが同じでも）
        assert_eq!(matching_prefix(orig, "abXdef", 3, hash, len), None);
    }

    #[test]
    fn lost_seconds_is_kill_minus_last_restored_char() {
        let s = [(0, 'a'), (1000, 'b'), (2000, 'c')];
        assert_eq!(lost_seconds(&s, 0, 3000), 3.0);
        assert_eq!(lost_seconds(&s, 2, 3000), 2.0);
        assert_eq!(lost_seconds(&s, 3, 3000), 1.0);
        assert_eq!(lost_seconds(&[], 0, 500), 0.0);
    }

    #[test]
    fn kill_json_shape() {
        let c = KillCont {
            runs: 5,
            failures: &[],
        };
        let j = kill_json(20, 20, &[], &[1.5, 12.25, f64::NAN], &c, true);
        assert_eq!(
            j,
            "{\"kind\":\"recoverykill\",\"runs\":20,\"passed\":20,\"failures\":[],\"continuous_lost_s\":[1.50,12.25,null],\"continuous_runs\":5,\"continuous_failures\":[],\"guarantee_margin_s\":6,\"pass\":true}"
        );
        let c = KillCont {
            runs: 5,
            failures: &[2],
        };
        let j = kill_json(20, 18, &[3, 7], &[], &c, false);
        assert!(j.contains("\"failures\":[3,7]"));
        assert!(j.contains("\"continuous_lost_s\":[]"));
        assert!(j.contains("\"continuous_failures\":[2]"));
        assert!(j.ends_with("\"pass\":false}"));
    }

    #[test]
    fn a001_guarantee_covers_chars_six_seconds_before_the_kill() {
        // 連続入力（100 ms ごと）：6 秒以上前の文字がすべて必須（5.9 秒前は必須でない）
        let s: Vec<(u64, char)> = (0..100).map(|i| (i * 100, 'a')).collect();
        // 強制終了 10,000 ms：t ≤ 4,000 の 41 文字
        assert_eq!(guaranteed_len(&s, 10_000), 41);
        assert_eq!(guaranteed_len(&s, 5_999), 0);
        assert_eq!(guaranteed_len(&s, 6_000), 1);
        assert_eq!(committed_len(&s, 10_000), 0);
        assert_eq!(required_len(&s, 10_000), 41);
        // 間があるときは A-012 の規則の方が多い
        let g = [(0, 'a'), (100, 'b'), (5300, 'c')];
        assert_eq!(guaranteed_len(&g, 5400), 0);
        assert_eq!(committed_len(&g, 5400), 2);
        assert_eq!(required_len(&g, 5400), 2);
        assert_eq!(GUARANTEE_MARGIN_MS, 6000);
        // 連続入力の計画：どの種でも必須の文字が 20 個以上ある
        for i in 0..5 {
            let p = plan_continuous(trial_seed(1000 + i));
            assert!(required_len(&p.events, p.kill_ms) >= 20, "{p:?}");
        }
    }

    #[test]
    fn stats_use_the_shared_report_helpers() {
        assert_eq!(med(&[3.0, 1.0, 2.0]), 2.0);
        assert!(med(&[]).is_nan());
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(pct(&v, 95), 95.0);
        assert_eq!(pct(&v, 100), 100.0);
    }

    #[test]
    fn count_all_counts_files_and_folders() {
        let d = std::env::temp_dir().join(format!("ulide-rp-count-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a").join("b")).unwrap();
        fs::write(d.join("a").join("f.txt"), b"x").unwrap();
        fs::write(d.join("g.txt"), b"y").unwrap();
        assert_eq!(count_all(&d), 4); // a, a\b, a\f.txt, g.txt
        let _ = fs::remove_dir_all(&d);
        assert_eq!(count_all(&d), 0);
    }
}
