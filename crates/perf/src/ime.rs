//! `ulide-perf ime [--cycles 30] [--shots <dir>] [--exe <path>]`（単位 #5、contracts/perf-cli.md §4。phase0 の `src/bin/ime.rs` の移植）と、
//! `e2e --only ime`（e2e_ime.rs）が使う IME の試験用の道具。
//!
//! 測定：`ULIDE_PERF_READY`・`ULIDE_PERF_INPUT_LOG` 付きで起動 → PWS（`m0`）→ IME オン（`WM_APP + 0x52`）→ 各回
//! n i h o n g o → Space → Space → 画面取り込み（候補の判定）→ 1 → Enter → probe（「日本語」が 1 回だけ）→ BackSpace ×3 →
//! probe（元に戻る）→ 全回の後 3 秒で PWS（`m1`）→ 10 秒のアイドル CPU → IME を戻して終了 → 入力ログの `ime_samples`
//! （`kind = 1`：`WM_IME_COMPOSITION` の受信 → 描画完了）。変換中の文字列・確定した文字列は表示しない（原則 V：長さ・ハッシュのみ）。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::capture::{self, Shot};
use crate::dialog;
use crate::input;
use crate::latency;
use crate::probe::{Full, ProbeWindow, fnv1a};
use crate::proc;
use crate::report::{self, json_bool, json_num};

/// perf 専用の「IME をオン／元に戻す」メッセージ（`WM_APP + 0x52`。`+ 0x51` は DPI の模擬が使用済み：A-019）
pub const WM_IME_OPEN: u32 = WM_APP + 0x52;
/// SC-003：IME の通知の受信 → 描画完了の p95 の上限（ms）
pub const IME_BUDGET_MS: f64 = 16.7;
/// SC-005：IME を使った後の PWS の増加の上限（MB）
pub const PWS_DELTA_MAX_MB: f64 = 1.0;
/// SC-005：アイドル CPU の上限（%）
pub const IDLE_CPU_MAX_PCT: f64 = 0.1;
/// 候補の一覧を探す範囲：キャレットの行の下端から下へ（px）
pub const CAND_DEPTH_PX: i32 = 64;
const MB: f64 = 1024.0 * 1024.0;
const IDLE_SECS: u64 = 10;

// ---------------------------------------------------------------------------------------------
// 日本語 IME の有無・オン／オフ・ローマ字入力

/// キーボード配列（HKL）の下位 16 ビット（言語 ID）が日本語（0x0411）か
pub fn is_japanese_langid(hkl: usize) -> bool {
    hkl & 0xFFFF == 0x0411
}

/// インストールされているキーボード配列に日本語（0x0411）があるか
pub fn has_japanese_ime() -> bool {
    let n = unsafe { GetKeyboardLayoutList(None) };
    if n <= 0 {
        return false;
    }
    let mut v = vec![HKL::default(); n as usize];
    let got = unsafe { GetKeyboardLayoutList(Some(&mut v)) };
    v.iter()
        .take(got.max(0) as usize)
        .any(|h| is_japanese_langid(h.0 as usize))
}

/// IDE に IME のオン（`on`＝true：元の状態を保存してひらがな・ローマ字）／元に戻す（false）を頼む。成功（応答 1）なら true。
/// `ULIDE_PERF_READY` 付きで起動した IDE だけが受ける
pub fn ime_open(hwnd: HWND, on: bool) -> bool {
    let mut res = 0usize;
    let r = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_IME_OPEN,
            WPARAM(usize::from(on)),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut res),
        )
    };
    r.0 != 0 && res == 1
}

/// `Drop` で IME を元に戻す（失敗・早期 return の経路でも）。IDE が既に無ければ何もしない
pub struct ImeGuard {
    hwnd: HWND,
    pub on: bool,
}

impl ImeGuard {
    pub fn new(hwnd: HWND) -> ImeGuard {
        ImeGuard { hwnd, on: false }
    }

    /// IME をオンにする（オンにできなければ false）
    pub fn turn_on(&mut self) -> bool {
        let ok = ime_open(self.hwnd, true);
        self.on |= ok;
        ok
    }

    /// 元に戻す
    pub fn restore(&mut self) -> bool {
        if !self.on {
            return true;
        }
        self.on = false;
        ime_open(self.hwnd, false)
    }
}

impl Drop for ImeGuard {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// ローマ字を実際の仮想キーで入力する（`KEYEVENTF_UNICODE` では IME に届かない）。文字は英字のみ
pub fn type_romaji(s: &str) {
    for (i, c) in s.chars().enumerate() {
        input::tap(VIRTUAL_KEY(c.to_ascii_uppercase() as u16));
        sleep(Duration::from_millis(15 + (i as u64 * 7) % 20));
    }
}

/// 「にほんご」（n i h o n g o）の確定前の読み
pub const NIHONGO_YOMI: &str = "にほんご";
/// 変換候補の 1 番（Space を 2 回 → 1）で確定する文字列
pub const NIHONGO_KANJI: &str = "日本語";

// ---------------------------------------------------------------------------------------------
// 入力ログ（`ime_samples`）

/// `"ime_samples":[[recv,done],...]` の組。無ければ空。`"samples"` の手前までを読む（`"samples":[` が続くため）
pub fn parse_ime_samples(log: &str) -> Vec<(i64, i64)> {
    const KEY: &str = "\"ime_samples\":[";
    let Some(i) = log.find(KEY) else {
        return Vec::new();
    };
    let body = &log[i + KEY.len()..];
    let body = body.find("\"samples\"").map_or(body, |e| &body[..e]);
    body.split('[')
        .filter_map(|p| {
            let p = p.split(']').next()?;
            let (a, b) = p.split_once(',')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        })
        .collect()
}

/// 組（QPC のカウント）→ 受信から描画完了までの ms
pub fn samples_ms(freq: i64, pairs: &[(i64, i64)]) -> Vec<f64> {
    pairs
        .iter()
        .map(|&(a, b)| (b - a) as f64 * 1000.0 / freq.max(1) as f64)
        .collect()
}

// ---------------------------------------------------------------------------------------------
// 画素の判定（候補の一覧・下線）

fn is_ide_color(p: u32, ide: &[u32]) -> bool {
    ide.iter().any(|&c| capture::near(p, c, 6))
}

/// 候補の一覧の枠：上端の行と、その 8 px 下の行で IDE の色でない画素が続く左右の端 `[left, right)`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band {
    pub top: i32,
    pub left: i32,
    pub right: i32,
}

/// 行 `y0` から `depth` 行の範囲で、列 `cx - 20 .. cx + 20` の画素の 9 割以上が IDE の色（`ide`）でない最初の行を探す
/// （phase0 の `find_box` の「明るい」の代わりに「IDE の色でない」：ライトテーマの背景も明るいため）
pub fn find_band(s: &Shot, cx: i32, y0: i32, depth: i32, ide: &[u32]) -> Option<Band> {
    let (c0, c1) = ((cx - 20).max(0), (cx + 20).min(s.w));
    if c1 <= c0 {
        return None;
    }
    let width = (c1 - c0) as usize;
    for y in y0.max(0)..(y0 + depth).min(s.h) {
        let foreign = (c0..c1)
            .filter(|&x| !is_ide_color(s.pixel(x, y), ide))
            .count();
        if foreign * 10 >= width * 9 {
            let ye = (y + 8).min(s.h - 1);
            let mid = (c0 + c1) / 2;
            let mut l = mid;
            while l > 0 && !is_ide_color(s.pixel(l - 1, ye), ide) {
                l -= 1;
            }
            let mut r = mid;
            while r + 1 < s.w && !is_ide_color(s.pixel(r + 1, ye), ide) {
                r += 1;
            }
            return Some(Band {
                top: y,
                left: l,
                right: r + 1,
            });
        }
    }
    None
}

/// キャレットの行の矩形 `[x, y, w, h]` の最上行・最下行の `cx ± 20` が、IDE の色（背景・現在行・選択）か本文の文字色
/// （`ink`：キャレット・変換中の下線・文字。A-010 で同じ色）だけか（候補の一覧が行に重なっていない）。
/// 文字の縁のアンチエイリアス分として、1 行あたり 4 画素までの他の色は許す
pub fn line_edges_clean(s: &Shot, line: [i32; 4], cx: i32, ide: &[u32], ink: u32) -> bool {
    let (c0, c1) = ((cx - 20).max(0), (cx + 20).min(s.w));
    [line[1], line[1] + line[3] - 1].iter().all(|&y| {
        (c0..c1)
            .filter(|&x| {
                let p = s.pixel(x, y);
                !is_ide_color(p, ide) && !capture::near(p, ink, 64)
            })
            .count()
            <= 4
    })
}

/// 行 `y` の `[x0, x1)` で、`color` に近い画素が `x_from` 付近（±3 px）から連続する長さ
pub fn run_from(s: &Shot, y: i32, x_from: i32, x1: i32, color: u32, tol: u32) -> i32 {
    let Some(start) = (x_from - 3..=x_from + 3).find(|&x| capture::near(s.pixel(x, y), color, tol))
    else {
        return 0;
    };
    let mut x = start;
    while x < x1 && capture::near(s.pixel(x, y), color, tol) {
        x += 1;
    }
    x - start
}

/// 行 `y` の `[x0, x1)` で `color` に近い画素が連続する最長の長さ
pub fn longest_run(s: &Shot, y: i32, x0: i32, x1: i32, color: u32, tol: u32) -> i32 {
    let (mut best, mut cur) = (0, 0);
    for x in x0.max(0)..x1.min(s.w) {
        if capture::near(s.pixel(x, y), color, tol) {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

// ---------------------------------------------------------------------------------------------
// `ulide-perf ime`

pub struct Report {
    pub cycles: usize,
    pub commit_ok: usize,
    pub double_insert: usize,
    pub candidate_below_line: usize,
    /// ime_samples の p50・p95・max（ms）
    pub lat: (f64, f64, f64),
    /// ime_samples の数
    pub lat_n: usize,
    /// PWS（MB）：IME 前・後
    pub pws: (f64, f64),
    pub idle_cpu_pct: f64,
    pub dpi: u32,
}

impl Report {
    pub fn pws_delta(&self) -> f64 {
        self.pws.1 - self.pws.0
    }

    pub fn pass(&self) -> bool {
        self.commit_ok == self.cycles
            && self.double_insert == 0
            && self.candidate_below_line == self.cycles
            && self.lat.1 <= IME_BUDGET_MS
            && self.pws_delta() <= PWS_DELTA_MAX_MB
            && self.idle_cpu_pct <= IDLE_CPU_MAX_PCT
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"kind\":\"ime\",\"cycles\":{},\"commit_ok\":{},\"double_insert\":{},\"candidate_below_line\":{},\"ime_latency_ms\":{{\"p50\":{},\"p95\":{},\"max\":{}}},\"pws_mb\":{{\"before\":{},\"after\":{},\"delta\":{}}},\"idle_cpu_pct\":{},\"dpi\":{},\"pass\":{}}}",
            self.cycles,
            self.commit_ok,
            self.double_insert,
            self.candidate_below_line,
            json_num(self.lat.0),
            json_num(self.lat.1),
            json_num(self.lat.2),
            json_num(self.pws.0),
            json_num(self.pws.1),
            json_num(self.pws_delta()),
            json_num3(self.idle_cpu_pct),
            self.dpi,
            json_bool(self.pass()),
        )
    }
}

/// 小数 4 桁（アイドル CPU は 0.1 % 前後を見分けるため）
fn json_num3(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.4}")
    } else {
        "null".to_string()
    }
}

/// 1 回の候補の判定の結果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateCheck {
    pub below: bool,
    pub band: Option<Band>,
    pub line_clean: bool,
}

/// 候補の一覧がキャレットの行の直下（下端から `CAND_DEPTH_PX` 以内）にあり、行に重なっていないか
pub fn check_candidate(s: &Shot, f: &Full, ide: &[u32], ink: u32) -> CandidateCheck {
    let line = f.ime.line;
    let cx = f.ime.caret[0];
    let bottom = line[1] + line[3];
    let band = find_band(s, cx, bottom, CAND_DEPTH_PX, ide);
    let line_clean = line_edges_clean(s, line, cx, ide, ink);
    let below =
        band.is_some_and(|b| b.top >= bottom && b.left <= cx && b.right >= cx) && line_clean;
    CandidateCheck {
        below,
        band,
        line_clean,
    }
}

/// IDE の色（本文の背景・現在行・選択）
pub fn ide_colors(t: &capture::Theme) -> [u32; 3] {
    [t.bg, t.current_line, t.selection]
}

fn mb_of(ide: &proc::Ide) -> Result<f64, String> {
    ide.memory()
        .map(|(pws, _)| pws as f64 / MB)
        .ok_or_else(|| "cannot read the IDE memory".to_string())
}

/// 測定を実行する。測定できなければ Err（終了コード 2：日本語 IME が無い・IDE が起動しない・最前面にできない…）
pub fn run(exe: &Path, cycles: usize, shots: Option<&Path>) -> Result<Report, String> {
    if !has_japanese_ime() {
        return Err("no Japanese IME".into());
    }
    if let Some(d) = shots {
        std::fs::create_dir_all(d).map_err(|e| format!("--shots: {e}"))?;
    }
    let log_path: PathBuf =
        std::env::temp_dir().join(format!("ulide-ime-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&log_path);
    let log_str = log_path.to_string_lossy().into_owned();
    let mut ide = proc::launch_with_env(exe, &[(proc::INPUT_LOG_ENV, &log_str)])?;
    let r = measure(&mut ide, cycles, shots, &log_path);
    ide.close();
    let _ = std::fs::remove_file(&log_path);
    r
}

fn measure(
    ide: &mut proc::Ide,
    cycles: usize,
    shots: Option<&Path>,
    log_path: &Path,
) -> Result<Report, String> {
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !ProbeWindow::available(ide.hwnd) {
        return Err(
            "the IDE window has no ULIDE.EditorProbe property (EditorProbe not implemented?)"
                .into(),
        );
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    if !win.ensure_editor_focus(ide.hwnd) {
        return Err("typed text did not reach the editor (focus)".into());
    }
    let theme = capture::detect_theme();
    let colors = ide_colors(theme);
    let mut guard = ImeGuard::new(ide.hwnd);
    // 準備のキー入力が落ち着いてから IME を使う前の PWS
    sleep(Duration::from_secs(1));
    let m0 = mb_of(ide)?;
    if !guard.turn_on() {
        return Err("the IDE refused WM_APP+0x52 (not started with ULIDE_PERF_READY?)".into());
    }
    sleep(Duration::from_millis(500));

    let want_kanji = fnv1a(NIHONGO_KANJI.as_bytes());
    let want_empty = fnv1a(b"");
    let (mut commit_ok, mut double_insert, mut cand_ok) = (0usize, 0usize, 0usize);
    let mut dpi = 0u32;
    let snap = |name: &str, c: usize| -> Option<(Shot, f32)> {
        let (ox, oy, w, h, sc) = crate::e2e::client_info(ide.hwnd)?;
        let s = capture::capture(ox, oy, w, h)?;
        if let (0, Some(d)) = (c, shots) {
            let _ = s.save_bmp(&d.join(format!("{name}.bmp")));
        }
        Some((s, sc))
    };
    for c in 0..cycles {
        if !input::ensure_foreground(ide.hwnd) {
            return Err("lost the foreground (do not touch other windows while measuring)".into());
        }
        type_romaji("nihongo");
        sleep(Duration::from_millis(300));
        let _ = snap("1-composing", c);
        input::tap(VK_SPACE);
        sleep(Duration::from_millis(400));
        let _ = snap("2-converted", c);
        input::tap(VK_SPACE);
        sleep(Duration::from_millis(600));
        let cand = match (snap("3-candidates", c), win.probe_full(ide.hwnd, 0)) {
            (Some((s, _)), Some(f)) => {
                dpi = f.p.dpi;
                let k = check_candidate(&s, &f, &colors, theme.fg);
                if c == 0 {
                    eprintln!(
                        "ime: cycle 1 candidate: band {:?}, line {:?}, caret {:?}, line edges clean {}",
                        k.band, f.ime.line, f.ime.caret, k.line_clean
                    );
                }
                k.below
            }
            _ => false,
        };
        cand_ok += usize::from(cand);
        input::tap(VK_1);
        sleep(Duration::from_millis(300));
        input::tap(VK_RETURN);
        sleep(Duration::from_millis(400));
        let _ = snap("4-committed", c);
        let (ok, last) = dialog::wait_probe(&win, ide, 1500, |f| f.p.hash == want_kanji);
        let committed = ok;
        let too_many = last
            .as_ref()
            .is_some_and(|f| f.p.len > NIHONGO_KANJI.len() as u64);
        commit_ok += usize::from(committed);
        for _ in 0..3 {
            input::tap(VK_BACK);
            sleep(Duration::from_millis(40));
        }
        sleep(Duration::from_millis(200));
        let (back, last2) = dialog::wait_probe(&win, ide, 1500, |f| f.p.hash == want_empty);
        let leftover = !back && last2.as_ref().is_some_and(|f| f.p.len > 0);
        double_insert += usize::from(too_many || leftover);
        if !back {
            // 次の回へ持ち越さない：全選択 → Delete
            input::key(VK_A, true, false);
            input::tap(VK_DELETE);
            sleep(Duration::from_millis(200));
        }
        eprintln!(
            "ime: cycle {}/{cycles}: candidate below line {cand}, committed {committed}, back to empty {back}",
            c + 1
        );
    }
    sleep(Duration::from_secs(3));
    let m1 = mb_of(ide)?;
    // アイドル CPU（単位 #1 の `idle` と同じ計算：全論理 CPU に対する平均）
    let cpu0 = ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    let q0 = proc::qpc();
    sleep(Duration::from_secs(IDLE_SECS));
    let cpu1 = ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    let q1 = proc::qpc();
    let wall_ms = proc::qpc_ms(q0, q1);
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let idle_cpu_pct = if wall_ms > 0.0 {
        cpu1.saturating_sub(cpu0) as f64 / 10_000.0 / wall_ms * 100.0 / cpus as f64
    } else {
        f64::NAN
    };
    guard.restore();
    // WM_CLOSE → 入力ログが書かれる
    dialog::close_ide(ide, &win);
    let log = std::fs::read_to_string(log_path)
        .map_err(|e| format!("the input log was not written ({e})"))?;
    let (freq, _) = latency::parse_input_log(&log).ok_or("the input log is malformed")?;
    let pairs = parse_ime_samples(&log);
    let ms = samples_ms(freq, &pairs);
    let (Some(p50), Some(p95), Some(max)) = (
        report::percentile(&ms, 50),
        report::percentile(&ms, 95),
        report::percentile(&ms, 100),
    ) else {
        return Err("the input log has no ime_samples (kind = 1)".into());
    };
    Ok(Report {
        cycles,
        commit_ok,
        double_insert,
        candidate_below_line: cand_ok,
        lat: (p50, p95, max),
        lat_n: ms.len(),
        pws: (m0, m1),
        idle_cpu_pct,
        dpi,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn japanese_langid_is_the_low_word() {
        assert!(is_japanese_langid(0x0411_0411));
        assert!(is_japanese_langid(0xE001_0411)); // IME のレイアウト（上位がデバイス ID）
        assert!(!is_japanese_langid(0x0409_0409));
        assert!(!is_japanese_langid(0x0411_0409));
    }

    #[test]
    fn ime_samples_are_read_before_samples() {
        let log = "{\"qpc_freq\":10000000,\"ime_samples\":[[100,200],[300,450]],\"samples\":[[1,2],[3,4],[5,6]]}\n";
        assert_eq!(parse_ime_samples(log), vec![(100, 200), (300, 450)]);
        // 単位 #2 の読み取りは `ime_samples` に惑わされない
        let (f, s) = latency::parse_input_log(log).expect("parse");
        assert_eq!(f, 10_000_000);
        assert_eq!(s, vec![(1, 2), (3, 4), (5, 6)]);
    }

    #[test]
    fn ime_samples_absent_or_empty() {
        let log = "{\"qpc_freq\":10000000,\"samples\":[[1,2]]}\n";
        assert!(parse_ime_samples(log).is_empty());
        let log = "{\"qpc_freq\":10000000,\"ime_samples\":[],\"samples\":[[1,2]]}\n";
        assert!(parse_ime_samples(log).is_empty());
        assert!(parse_ime_samples("").is_empty());
    }

    #[test]
    fn samples_convert_to_milliseconds() {
        // 10 MHz：10,000 カウント = 1 ms
        let v = samples_ms(10_000_000, &[(0, 10_000), (5, 5 + 167_000)]);
        assert!((v[0] - 1.0).abs() < 1e-9);
        assert!((v[1] - 16.7).abs() < 1e-9);
        assert_eq!(samples_ms(0, &[(0, 1)]).len(), 1); // 周波数 0 でも割らない
    }

    const BG: u32 = 0x1E1E1E;
    const CUR: u32 = 0x2A2A2A;
    const SEL: u32 = 0x264F78;
    /// 本文の文字色（テストでは候補の一覧の明るい色と区別できる色）
    const INK: u32 = 0x4080C0;

    /// 幅 200・高さ 100 の IDE の色の画像に、候補の一覧（明るい矩形）を置く
    fn shot_with_box(top: i32, left: i32, right: i32, bottom: i32) -> Shot {
        let (w, h) = (200, 100);
        let mut px = vec![BG; (w * h) as usize];
        for y in top..bottom {
            for x in left..right {
                px[(y * w + x) as usize] = 0xF0F0F0;
            }
        }
        Shot::from_pixels((0, 0), w, h, px)
    }

    #[test]
    fn candidate_band_is_found_below_the_line() {
        let ide = [BG, CUR, SEL];
        // 行は y 10..30。候補の一覧は y 34..80、x 40..160
        let s = shot_with_box(34, 40, 160, 80);
        let b = find_band(&s, 100, 30, CAND_DEPTH_PX, &ide).expect("band");
        assert_eq!(
            b,
            Band {
                top: 34,
                left: 40,
                right: 160
            }
        );
        assert!(line_edges_clean(&s, [0, 10, 200, 20], 100, &ide, INK));
    }

    #[test]
    fn caret_and_underline_in_the_text_color_keep_the_line_clean() {
        let ide = [BG, CUR, SEL];
        // キャレット（x 100..102、行の全高）と太い下線（y 28..30、x 85..115）を本文の文字色で描く
        let (w, h) = (200, 100);
        let mut px = vec![BG; (w * h) as usize];
        for y in 10..30 {
            for x in 100..102 {
                px[(y * w + x) as usize] = INK;
            }
        }
        for y in 28..30 {
            for x in 85..115 {
                px[(y * w + x) as usize] = INK;
            }
        }
        let s = Shot::from_pixels((0, 0), w, h, px);
        assert!(line_edges_clean(&s, [0, 10, 200, 20], 100, &ide, INK));
    }

    #[test]
    fn candidate_overlapping_the_line_is_not_clean() {
        let ide = [BG, CUR, SEL];
        let s = shot_with_box(25, 40, 160, 80);
        assert!(!line_edges_clean(&s, [0, 10, 200, 20], 100, &ide, INK));
    }

    #[test]
    fn no_band_when_the_area_is_empty_or_too_far() {
        let ide = [BG, CUR, SEL];
        let s = shot_with_box(0, 0, 0, 0);
        assert_eq!(find_band(&s, 100, 30, CAND_DEPTH_PX, &ide), None);
        // 下端から 64 px より先
        let far = shot_with_box(96, 40, 160, 100);
        assert_eq!(find_band(&far, 100, 30, CAND_DEPTH_PX, &ide), None);
        // 列が画像の外
        assert_eq!(find_band(&s, -100, 30, CAND_DEPTH_PX, &ide), None);
    }

    #[test]
    fn light_theme_candidate_is_found_too() {
        // ライトテーマ：背景は白（明るい）。候補の一覧は灰色寄り
        let ide = [0xFFFFFF, 0xF5F7FA, 0xADD6FF];
        let (w, h) = (200, 100);
        let mut px = vec![0xFFFFFFu32; (w * h) as usize];
        for y in 40..70 {
            for x in 50..150 {
                px[(y * w + x) as usize] = 0xE0E0E0;
            }
        }
        let s = Shot::from_pixels((0, 0), w, h, px);
        let b = find_band(&s, 100, 30, CAND_DEPTH_PX, &ide).expect("band");
        assert_eq!((b.top, b.left, b.right), (40, 50, 150));
    }

    #[test]
    fn underline_runs() {
        let (w, h) = (100, 10);
        let mut px = vec![0xFFFFFFu32; (w * h) as usize];
        for x in 20..70 {
            px[(7 * w + x) as usize] = 0x1F1F1F;
        }
        let s = Shot::from_pixels((0, 0), w, h, px);
        assert_eq!(run_from(&s, 7, 20, 100, 0x1F1F1F, 8), 50);
        assert_eq!(run_from(&s, 7, 22, 100, 0x1F1F1F, 8), 50); // ±3 の範囲で最初の一致から数える
        assert_eq!(run_from(&s, 7, 80, 100, 0x1F1F1F, 8), 0); // 77..=83 には無い
        assert_eq!(run_from(&s, 7, 5, 100, 0x1F1F1F, 8), 0);
        assert_eq!(longest_run(&s, 7, 0, 100, 0x1F1F1F, 8), 50);
        assert_eq!(longest_run(&s, 6, 0, 100, 0x1F1F1F, 8), 0);
    }

    fn report(p95: f64, delta: f64, idle: f64) -> Report {
        Report {
            cycles: 30,
            commit_ok: 30,
            double_insert: 0,
            candidate_below_line: 30,
            lat: (3.0, p95, 9.0),
            lat_n: 300,
            pws: (10.0, 10.0 + delta),
            idle_cpu_pct: idle,
            dpi: 96,
        }
    }

    #[test]
    fn pass_criteria() {
        assert!(report(16.7, 1.0, 0.1).pass());
        assert!(!report(16.8, 0.0, 0.0).pass());
        assert!(!report(1.0, 1.01, 0.0).pass());
        assert!(!report(1.0, 0.0, 0.11).pass());
        let mut r = report(1.0, 0.0, 0.0);
        r.commit_ok = 29;
        assert!(!r.pass());
        let mut r = report(1.0, 0.0, 0.0);
        r.double_insert = 1;
        assert!(!r.pass());
        let mut r = report(1.0, 0.0, 0.0);
        r.candidate_below_line = 29;
        assert!(!r.pass());
    }

    #[test]
    fn json_has_the_contract_shape() {
        let j = report(5.0, 0.5, 0.05).to_json();
        assert_eq!(
            j,
            "{\"kind\":\"ime\",\"cycles\":30,\"commit_ok\":30,\"double_insert\":0,\"candidate_below_line\":30,\"ime_latency_ms\":{\"p50\":3.00,\"p95\":5.00,\"max\":9.00},\"pws_mb\":{\"before\":10.00,\"after\":10.50,\"delta\":0.50},\"idle_cpu_pct\":0.0500,\"dpi\":96,\"pass\":true}"
        );
    }

    #[test]
    fn wm_ime_open_is_not_the_dpi_message() {
        assert_eq!(WM_IME_OPEN, WM_APP + 0x52);
        assert_ne!(WM_IME_OPEN, WM_APP + 0x51);
    }
}
