//! `ulide-perf e2e --only find`：E115〜E133（specs/007-find-replace/contracts/perf-cli.md §2）。
//!
//! 準備ファイルは `fixtures::ensure_find_files`（`ac036.txt`・`ac037.txt`・`ro_find.txt`・`find_ja.txt`・`find_1mb.txt`・
//! `find_10mb.txt`・`find_lines.txt`・`find_tab2.txt`）。判定は probe の `find`（と `hash`・`sel`・`doc`・`notice`）と画素。
//! 画素は、一致の背景（`Theme::find_match_bg`：`selection` と行の背景の平均。現在行の上だけ別の色になるので両方を許す）・
//! 現在の一致の枠（`focus_border`）・バーの背景（`chrome_bg`）・スクロールバーの目印（`focus_border`）・一致 0 件の `error`
//! を、矩形の中の画素の割合・個数で調べる（矩形は probe の `text_left`・`text_top`・`line_h` と、桁 × [`CHAR_W`]、`find` の
//! `bar`・`items`（クライアントの DIP）から求める）。
//!
//! 検索語・置換語・本文の文字列は出力しない（原則 V）。detail には件数・個数・割合・ハッシュだけを書く。
//! 各ステップは単独で成り立つ（前のステップの状態に頼らず、ファイルを開き直して前提を作る。E122・E123 は前のステップの操作を
//! 含めて行う）。IME（E131）は `WM_APP + 0x52`（`ime::ImeGuard`。0x51 は DPI の試験用メッセージ：契約の ASSUMPTION A-027）。
//! 日本語 IME が無ければ Err（終了コード 2、`"error":"no Japanese IME"`：単位 #5 と同じ扱い）。

use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL};

use crate::capture::{LIGHT, Shot, TOL, Theme, near};
use crate::clip::{self, ClipRestore};
use crate::dialog;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_edit::{DIGIT_W_100, EGeo};
use crate::fixtures::{self, ReadOnlyGuard};
use crate::ime::{self, ImeGuard};
use crate::input::{self, Button, Mods};
use crate::probe::{FindInfo, Full, find_item};

pub(crate) type Rect = (i32, i32, i32, i32);

/// 起動時のテーマの上書き（`ULIDE_PERF_READY` があるときだけ IDE が読む：単位 #6 の A-014）
const THEME_ENV: &str = "ULIDE_PERF_THEME";
/// 本文の 1 桁の幅（DIP。等幅）
const CHAR_W: f64 = DIGIT_W_100;
/// 検索の結果を待つ上限（同期の検索・小さい文書）
const SEARCH_MS: u64 = 3000;
/// 10 MB の文書を開く上限
const OPEN_BIG_MS: u64 = 30_000;
/// E125：最後の入力から `pending=false` までの上限（SC-006）
const SETTLE_LIMIT_MS: u64 = 1000;
/// E126：1 文字の検索語（`e`）の結果を待つ上限（打ち切りまで数える）
const TRUNC_WAIT_MS: u64 = 5000;
/// E125：検索語の 1 文字ごとの間隔
const TYPE_GAP: Duration = Duration::from_millis(50);
/// 打ち切りの件数（`find.total` の上限。FR-024）
const FIND_LIMIT: u64 = 100_000;
/// E133：放置の秒数と CPU 時間の増加の上限（ms）
const IDLE_SECS: u64 = 5;
const IDLE_CPU_MAX_MS: f64 = 5.0;
/// 画面の取り直し（再描画の遅れ対策）：最初の待ちと、取り直しの間隔・回数
const FIRST_WAIT: Duration = Duration::from_millis(250);
const RETRY_GAP: Duration = Duration::from_millis(150);
const ATTEMPTS: usize = 12;
/// 一致の背景が「ある」とみなす矩形内の割合の下限（千分率。文字の画素が 2〜3 割を占めても残る）
const PRESENT_PERMILLE: i64 = 300;
/// 「無い」とみなす割合の上限（千分率）
const ABSENT_PERMILLE: i64 = 30;
/// 現在の一致の枠を探す範囲（矩形の外側へ広げる画素数）。他の一致の枠が無いことの確認にも同じ範囲を使う
const FRAME_REACH: i32 = 2;
/// 文字（ClearType のにじみ）を含む矩形の判定の許容
const TEXT_TOL: u32 = 16;
/// 文字の画素（背景から各成分の差の合計がこれ以上離れたもの）
const MIN_INK: i32 = 96;
/// 文字の画素のうち、背景からの距離が最大値のこの割合（千分率）以上のものを「芯」とする
const CORE_PERMILLE: i32 = 850;
/// 目印（スクロールバーの溝の左端）：幅・帯の高さ（DIP。ui の `find_markers` と同じ）
const MARK_W: f64 = 2.0;
const MARK_BAND: f64 = 2.0;
/// 縦スクロールバーの幅（DIP。`e2e_edit` の `SCROLLBAR` と同じ）
const VBAR_W: f64 = 10.0;

/// 実行するステップの ID（contracts/perf-cli.md §2）
#[cfg(test)]
const IDS: [&str; 19] = [
    "E115", "E116", "E117", "E118", "E119", "E120", "E121", "E122", "E123", "E124", "E125", "E126",
    "E127", "E128", "E129", "E130", "E131", "E132", "E133",
];

/// E132：Tab を押すたびの `focus`（開始は `query`）。Tab × 8 の後に Shift+Tab × 1
const TAB_FOCUS: [&str; 8] = [
    "case",
    "prev",
    "next",
    "close",
    "replace",
    "replace_one",
    "replace_all",
    "query",
];
const BACK_FOCUS: &str = "replace_all";
/// 1 段目（検索モード）の部品と 2 段目（置換モード）の部品（`find_item` の添字）
const FIND_ROW: [usize; 5] = [
    find_item::QUERY,
    find_item::CASE,
    find_item::PREV,
    find_item::NEXT,
    find_item::CLOSE,
];
const REPLACE_ROW: [usize; 3] = [
    find_item::REPLACE,
    find_item::REPLACE_ONE,
    find_item::REPLACE_ALL,
];

// ---------------------------------------------------------------------------------------------
// 期待値（純粋関数）

/// `foo` を 1 件だけ `bar` にした `ac037.txt`（E121）
pub fn after_replace_one() -> String {
    fixtures::AC037.replacen("foo", "bar", 1)
}

/// `foo` をすべて `bar` にした `ac037.txt`（E122）
pub fn after_replace_all() -> String {
    fixtures::AC037.replace("foo", "bar")
}

/// 1 行の中の `needle` の一致（桁、桁数。文字単位）。`ci` なら ASCII の大文字小文字を区別しない。重ならない一致を左から
pub fn find_cols(line: &str, needle: &str, ci: bool) -> Vec<(usize, usize)> {
    let fold = |c: char| if ci { c.to_ascii_lowercase() } else { c };
    let hay: Vec<char> = line.chars().map(fold).collect();
    let pat: Vec<char> = needle.chars().map(fold).collect();
    let mut out = Vec::new();
    if pat.is_empty() {
        return out;
    }
    let mut i = 0;
    while i + pat.len() <= hay.len() {
        if hay[i..i + pat.len()] == pat[..] {
            out.push((i, pat.len()));
            i += pat.len();
        } else {
            i += 1;
        }
    }
    out
}

/// バイト列の中の `needle` の件数（重ならない、ASCII の大文字小文字を区別しない）。E125 の期待の件数（`needle` は 0 件）
pub fn count_ci(bytes: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || bytes.len() < needle.len() {
        return 0;
    }
    let (mut i, mut n) = (0, 0);
    while i + needle.len() <= bytes.len() {
        if bytes[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            n += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    n
}

/// `n_lines` 行の文書で、行 `line0`（0 始まり）を含む目印の帯の番号。帯は溝の高さ ÷ 2 DIP 個（`bands`）で、
/// 帯 k は行 `k * n_lines / bands .. (k + 1) * n_lines / bands`（ui の `find_markers` と同じ割り当て）
pub fn marker_band(line0: usize, n_lines: usize, bands: usize) -> Option<usize> {
    if bands == 0 || line0 >= n_lines {
        return None;
    }
    (0..bands).find(|&k| line0 < (k + 1) * n_lines / bands && line0 >= k * n_lines / bands)
}

/// 溝の高さ（DIP）→ 帯の数
pub fn marker_bands(groove_h: f64) -> usize {
    (groove_h / MARK_BAND).ceil().max(0.0) as usize
}

/// 一致の背景に使う色（行の背景は `bg` と現在行の 2 通り）
fn match_colors(t: &Theme) -> [u32; 2] {
    [t.find_match_bg(t.bg), t.find_match_bg(t.current_line)]
}

/// E133 の判定：CPU 時間の増加（100 ns 単位）が上限以下で、探索の予約が無い
fn idle_verdict(cpu_delta_100ns: u64, pending: Option<bool>) -> Result<f64, String> {
    let ms = cpu_delta_100ns as f64 / 10_000.0;
    match pending {
        None => Err("the probe has no `find` (the bar closed?)".into()),
        Some(true) => Err(format!(
            "find.pending is still true after {IDLE_SECS} s (CPU +{ms:.2} ms)"
        )),
        Some(false) if ms > IDLE_CPU_MAX_MS => Err(format!(
            "CPU time grew by {ms:.2} ms in {IDLE_SECS} s (limit {IDLE_CPU_MAX_MS} ms)"
        )),
        Some(false) => Ok(ms),
    }
}

// ---------------------------------------------------------------------------------------------
// 画素の判定（純粋関数）

fn area(r: Rect) -> i64 {
    i64::from((r.2 - r.0).max(0)) * i64::from((r.3 - r.1).max(0))
}

fn expand(r: Rect, d: i32) -> Rect {
    (r.0 - d, r.1 - d, r.2 + d, r.3 + d)
}

/// 矩形の中で `colors` のどれかに近い画素の数
pub(crate) fn count_any(shot: &Shot, r: Rect, colors: &[u32], tol: u32) -> usize {
    let (x0, y0, x1, y1) = (r.0.max(0), r.1.max(0), r.2.min(shot.w), r.3.min(shot.h));
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = shot.pixel(x, y);
            if colors.iter().any(|&c| near(p, c, tol)) {
                n += 1;
            }
        }
    }
    n
}

/// 矩形の中で `colors` に近い画素の割合（千分率）
pub(crate) fn share(shot: &Shot, r: Rect, colors: &[u32], tol: u32) -> i64 {
    let a = area(r);
    if a == 0 {
        return 0;
    }
    count_any(shot, r, colors, tol) as i64 * 1000 / a
}

/// クライアントの DIP の矩形 `[x, y, w, h]` → 画素の矩形
fn rect_px(g: &EGeo, r: [f64; 4]) -> Rect {
    (g.px(r[0]), g.px(r[1]), g.px(r[0] + r[2]), g.px(r[1] + r[3]))
}

/// 本文の行（表示の `row`）の `col`・`len`（文字）の矩形
fn match_rect(g: &EGeo, row: u64, col: usize, len: usize) -> Rect {
    g.text_rect(row, col as f64 * CHAR_W, (col + len) as f64 * CHAR_W)
}

/// 矩形の中の「文字の画素」（`bgs` のどれからも [`MIN_INK`] 以上離れた画素）のうち、最も離れた画素の上位の平均色（芯）
pub(crate) fn core_mean(shot: &Shot, r: Rect, bgs: &[u32]) -> Option<u32> {
    let dist = |p: u32| {
        bgs.iter()
            .map(|&b| {
                [16, 8, 0]
                    .iter()
                    .map(|&s| (((p >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).abs())
                    .sum::<i32>()
            })
            .min()
            .unwrap_or(0)
    };
    let mut ink: Vec<(u32, i32)> = Vec::new();
    for y in r.1.max(0)..r.3.min(shot.h) {
        for x in r.0.max(0)..r.2.min(shot.w) {
            let p = shot.pixel(x, y);
            let d = dist(p);
            if d >= MIN_INK {
                ink.push((p, d));
            }
        }
    }
    let max = ink.iter().map(|&(_, d)| d).max()?;
    let thr = max * CORE_PERMILLE / 1000;
    let core: Vec<u32> = ink
        .iter()
        .filter(|&&(_, d)| d >= thr)
        .map(|&(p, _)| p)
        .collect();
    let n = core.len() as u32;
    Some(
        [16u32, 8, 0]
            .iter()
            .map(|&s| (core.iter().map(|&p| (p >> s) & 0xFF).sum::<u32>() / n) << s)
            .sum::<u32>(),
    )
}

/// 各成分の差の合計
pub(crate) fn l1(a: u32, b: u32) -> i32 {
    [16, 8, 0]
        .iter()
        .map(|&s| (((a >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).abs())
        .sum()
}

/// 一致の強調の判定の結果の 1 行（detail 用）
pub(crate) fn pct(permille: i64) -> String {
    format!("{}.{}%", permille / 10, permille % 10)
}

/// 一致の列（`present`）に一致の背景があり、`absent` の列には無いこと。`current` は現在の一致（枠 `focus_border`、背景は
/// 選択色でもよい）で `present` の添字。他の一致には枠が無いこと
fn check_matches(
    shot: &Shot,
    g: &EGeo,
    t: &Theme,
    row: u64,
    present: &[(usize, usize)],
    current: Option<usize>,
    absent: &[(usize, usize)],
) -> Result<String, String> {
    let mut bg = match_colors(t).to_vec();
    let mut notes = Vec::new();
    for (i, &(col, len)) in present.iter().enumerate() {
        let r = match_rect(g, row, col, len);
        if current == Some(i) {
            bg.push(t.selection);
            let s = share(shot, r, &bg, TOL);
            bg.pop();
            if s < PRESENT_PERMILLE {
                return Err(format!(
                    "the current match (cols {col}..{}) has no match/selection background ({} of the rect)",
                    col + len,
                    pct(s)
                ));
            }
            let frame = shot.count_near(
                r.0 - FRAME_REACH,
                r.1 - FRAME_REACH,
                r.2 + FRAME_REACH,
                r.3 + FRAME_REACH,
                t.focus_border,
                TOL,
            );
            let wpx = (r.2 - r.0).max(1) as usize;
            if frame < wpx {
                return Err(format!(
                    "the current match (cols {col}..{}) has no focus_border frame ({frame} px, need >= {wpx})",
                    col + len
                ));
            }
            notes.push(format!("current {col}..{} frame {frame} px", col + len));
        } else {
            let s = share(shot, r, &bg, TOL);
            if s < PRESENT_PERMILLE {
                return Err(format!(
                    "match cols {col}..{} has no match background ({} of the rect, need >= {})",
                    col + len,
                    pct(s),
                    pct(PRESENT_PERMILLE)
                ));
            }
            let frame = side_frame_px(shot, r, t.focus_border);
            if frame > 2 {
                return Err(format!(
                    "match cols {col}..{} has a frame but is not the current match ({frame} px)",
                    col + len
                ));
            }
            notes.push(format!("{col}..{} bg {}", col + len, pct(s)));
        }
    }
    for &(col, len) in absent {
        let r = match_rect(g, row, col, len);
        let s = share(shot, r, &bg, TOL);
        if s > ABSENT_PERMILLE {
            return Err(format!(
                "cols {col}..{} must not be highlighted but have {} match background",
                col + len,
                pct(s)
            ));
        }
    }
    Ok(notes.join(", "))
}

/// 一致の矩形 `r` の左右の縦辺（±[`FRAME_REACH`]、上下は辺から内側へ [`FRAME_REACH`]）にある `color` の画素数。
/// 現在の一致の枠なら両辺で行の高さほどになる。1 行目の上辺に重なるペインのフォーカス枠（横線）は数えない
fn side_frame_px(shot: &Shot, r: Rect, color: u32) -> usize {
    let (y0, y1) = (r.1 + FRAME_REACH, r.3 - FRAME_REACH);
    if y1 <= y0 {
        return 0;
    }
    [r.0, r.2]
        .iter()
        .map(|&x| shot.count_near(x - FRAME_REACH, y0, x + FRAME_REACH, y1, color, TOL))
        .sum()
}

/// バーの矩形がテーマの `colors` の画素で `min_permille` 以上占められているか
fn bar_share(
    shot: &Shot,
    g: &EGeo,
    fi: &FindInfo,
    colors: &[u32],
    min_permille: i64,
) -> Result<i64, String> {
    let s = share(shot, rect_px(g, fi.bar), colors, TOL);
    if s < min_permille {
        Err(format!(
            "the bar rect has {} of the expected colour (need >= {})",
            pct(s),
            pct(min_permille)
        ))
    } else {
        Ok(s)
    }
}

/// 件数欄の矩形：`Aa` の右端から `↑` の左端まで、`Aa` と同じ高さ（SCR-003 §1：検索語・`Aa`・件数・`↑`・`↓`・`×`）
fn count_rect(g: &EGeo, fi: &FindInfo) -> Rect {
    let (c, p) = (fi.items[find_item::CASE], fi.items[find_item::PREV]);
    rect_px(g, [c[0] + c[2], c[1], (p[0] - c[0] - c[2]).max(0.0), c[3]])
}

/// 2 つの矩形の関係：`inner` が `outer`（1 DIP の余裕）の中にあり、大きさを持つか
fn inside(outer: [f64; 4], inner: [f64; 4]) -> bool {
    inner[2] > 0.0
        && inner[3] > 0.0
        && inner[0] >= outer[0] - 1.0
        && inner[1] >= outer[1] - 1.0
        && inner[0] + inner[2] <= outer[0] + outer[2] + 1.0
        && inner[1] + inner[3] <= outer[1] + outer[3] + 1.0
}

/// 部品（`find_item` の添字）の矩形がすべてバーの中にあること
fn items_inside(fi: &FindInfo, which: &[usize]) -> Result<(), String> {
    for &i in which {
        if !inside(fi.bar, fi.items[i]) {
            return Err(format!(
                "item {i} {:?} is not inside the bar {:?}",
                fi.items[i], fi.bar
            ));
        }
    }
    Ok(())
}

/// 目印の矩形（画素）：帯 `k` の溝の左端 `MARK_W` × `MARK_BAND` DIP
fn marker_rect(g: &EGeo, k: usize) -> Rect {
    let x = g.text_right();
    let y = g.t + k as f64 * MARK_BAND;
    (
        g.px(x),
        g.px(y),
        g.px(x + MARK_W),
        g.px(y + MARK_BAND).max(g.px(y) + 1),
    )
}

// ---------------------------------------------------------------------------------------------
// 実行コンテキストの道具

/// `WM_NULL` を 100 ms の期限で送り、答えが返れば true（返らなければ「応答なし」）
pub(crate) fn responsive(hwnd: HWND, ms: u32) -> bool {
    let mut res = 0usize;
    // SAFETY: 引数は値だけ。`res` は呼び出しの間だけ生きている
    let r = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            ms,
            Some(&mut res),
        )
    };
    r.0 != 0
}

/// `WM_NULL` の応答の数え（応答なし＝100 ms で返らない）
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Polls {
    pub polls: usize,
    pub hangs: usize,
    /// probe が答えなかった回数
    pub misses: usize,
}

impl Polls {
    pub fn poll(&mut self, hwnd: HWND) {
        self.polls += 1;
        if !responsive(hwnd, 100) {
            self.hangs += 1;
        }
    }

    pub fn brief(&self) -> String {
        format!(
            "{} WM_NULL polls ({} unanswered within 100 ms), {} probe misses",
            self.polls, self.hangs, self.misses
        )
    }
}

/// `find` の要約（失敗の detail 用。検索語・本文は含まない）
fn fb(f: &Full) -> String {
    match &f.find {
        None => format!("find null; {}", f.brief()),
        Some(x) => format!(
            "find open {} mode {} focus {} total {} current {} trunc {} pending {} no_match {} case {} repl_ok {} q {} r {}; hash {:016x} sel {:?} notice {:?} dirty {}",
            x.open,
            if x.replace_mode { "replace" } else { "find" },
            x.focus,
            x.total,
            x.current,
            x.truncated,
            x.pending,
            x.no_match,
            x.case_sensitive,
            x.replace_enabled,
            x.query_chars,
            x.replace_chars,
            f.p.hash,
            f.p.sel,
            f.notice,
            f.dirty()
        ),
    }
}

/// probe が `f` を満たすまで（10 ms 間隔）、毎回 `WM_NULL` を送って応答を数えながら待つ。経過 ms も返す
pub(crate) fn wait_polled(
    ed: &Ed,
    p: &mut Polls,
    what: &str,
    ms: u64,
    f: impl Fn(&Full) -> bool,
) -> Result<(Full, u128), String> {
    let t = Instant::now();
    let mut last: Option<Full> = None;
    loop {
        p.poll(ed.ide.hwnd);
        match ed.full() {
            Ok(full) => {
                if f(&full) {
                    return Ok((full, t.elapsed().as_millis()));
                }
                last = Some(full);
            }
            Err(_) => p.misses += 1,
        }
        if t.elapsed() > Duration::from_millis(ms) {
            return Err(format!(
                "{what}: not reached within {ms} ms ({}; {})",
                last.as_ref().map_or("probe did not answer".into(), fb),
                p.brief()
            ));
        }
        sleep(Duration::from_millis(10));
    }
}

/// 画面の取り込みで判定する：待ち → 取り込み → 判定。失敗なら間隔を置いて取り直す。最後の画像は `--shots` に保存する
fn settle(ed: &Ed, id: &str, mut f: impl FnMut(&Shot, &Full, &EGeo) -> R) -> R {
    sleep(FIRST_WAIT);
    let mut last = String::from("no capture");
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            sleep(RETRY_GAP);
        }
        let (Ok((shot, _)), Ok(full)) = (ed.capture(), ed.full()) else {
            last = "screen capture or probe failed".into();
            continue;
        };
        let Ok(g) = ed.geo(&full) else {
            last = "geometry unavailable".into();
            continue;
        };
        let r = f(&shot, &full, &g);
        if r.is_ok() || attempt == ATTEMPTS - 1 {
            ed.save_shot(id, &shot);
        }
        match r {
            Ok(d) => return Ok(d),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn fresh(ed: &Ed) -> Result<(), String> {
    ed.close_all().map(|_| ())
}

/// データフォルダのファイルを Ctrl+O で開き、タブがアクティブで読み込み・保存が済むまで待つ
pub(crate) fn open_data(ed: &Ed, name: &str, ms: u64) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&ed.ide, &ed.fx.data(name))?;
    ed.wait(&format!("{name} opened"), ms, |f| {
        f.is_active(name) && !f.busy() && f.dialog.is_none()
    })
}

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

fn ctrl_alt() -> Mods {
    Mods {
        ctrl: true,
        alt: true,
        ..Mods::default()
    }
}

/// Ctrl+F／Ctrl+H → バーが開き（モードが合い）検索語にフォーカスがあるまで待つ
pub(crate) fn open_bar(ed: &Ed, replace: bool) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, if replace { VK_H } else { VK_F });
    ed.wait("the find bar opens", WAIT_MS, |f| {
        f.find
            .as_ref()
            .is_some_and(|x| x.open && x.replace_mode == replace && x.focus == "query")
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))
}

/// 大文字小文字の区別はセッション中保持される（spec の Query）ので、前のステップ（E116 など）で入ったままなら
/// Alt+C で切る。バーが開いていて検索語にフォーカスがあること
pub(crate) fn case_off(ed: &Ed) -> Result<(), String> {
    if !ed.full()?.find.as_ref().is_some_and(|x| x.case_sensitive) {
        return Ok(());
    }
    ed.fg()?;
    input::chord(Mods::ALT, VK_C);
    ed.wait("Alt+C turns case sensitivity off", WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|x| !x.case_sensitive)
    })
    .map(|_| ())
}

/// 検索語の欄を全選択して `text` に置き換える（空なら消す）。バーにフォーカスがあること
pub(crate) fn set_query(ed: &Ed, text: &str) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_A);
    if text.is_empty() {
        input::tap(VK_BACK);
    } else {
        input::type_text(text);
    }
    Ok(())
}

/// 検索が済む（`pending=false`）まで待つ。`qc` は検索語の文字数、`total` は期待の件数（None なら見ない）
fn wait_found(ed: &Ed, qc: u64, total: Option<u64>) -> Result<Full, String> {
    ed.wait(
        &format!("search settled (query {qc} chars)"),
        SEARCH_MS,
        |f| {
            f.find.as_ref().is_some_and(|x| {
                x.open && !x.pending && x.query_chars == qc && total.is_none_or(|t| x.total == t)
            })
        },
    )
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))
}

/// ファイルを開く → Ctrl+F → `query` を入力 → `total` 件で止まる
fn open_search(
    ed: &Ed,
    name: &str,
    replace: bool,
    query: &str,
    total: u64,
) -> Result<Full, String> {
    fresh(ed)?;
    open_data(ed, name, WAIT_MS)?;
    open_bar(ed, replace)?;
    case_off(ed)?;
    set_query(ed, query)?;
    wait_found(ed, query.chars().count() as u64, Some(total))
}

fn find_of(f: &Full) -> Result<&FindInfo, String> {
    f.find
        .as_ref()
        .ok_or_else(|| format!("the probe's find is null (no bar): {}", f.brief()))
}

// ---------------------------------------------------------------------------------------------
// E115〜E118：検索と強調

fn ac036_setup(ed: &Ed) -> Result<Full, String> {
    open_search(ed, "ac036.txt", false, "foo", 3)
}

fn e115(ed: &mut Ed) -> R {
    let f = ac036_setup(ed)?;
    let x = find_of(&f)?;
    if x.current != 1 || f.p.sel != (0, 3) {
        return Err(format!("want current 1 and sel (0,3): {}", fb(&f)));
    }
    items_inside(x, &FIND_ROW)?;
    let t = ed.theme;
    let cols = find_cols(fixtures::AC036.trim_end(), "foo", true);
    settle(ed, "E115", |shot, f, g| {
        let x = find_of(f)?;
        let d = check_matches(shot, g, t, 0, &cols, Some(0), &[])?;
        let s = bar_share(shot, g, x, &[t.chrome_bg], 250)?;
        Ok(format!(
            "total 3, current 1, sel (0,3); {d}; bar chrome_bg {}",
            pct(s)
        ))
    })
}

fn e116(ed: &mut Ed) -> R {
    ac036_setup(ed)?;
    let t = ed.theme;
    // トグルの前：`Aa` はオフ（chrome_hover の背景が無い）
    let off = settle(ed, "E116-off", |shot, f, g| {
        let r = rect_px(g, find_of(f)?.items[find_item::CASE]);
        let s = share(shot, r, &[t.chrome_hover], TOL);
        if s > 50 {
            return Err(format!("Aa already has chrome_hover ({})", pct(s)));
        }
        Ok(pct(s))
    })?;
    ed.fg()?;
    input::chord(Mods::ALT, VK_C);
    let f = wait_found(ed, 3, Some(1))?;
    let x = find_of(&f)?;
    if !x.case_sensitive {
        return Err(format!("Alt+C did not set find.case: {}", fb(&f)));
    }
    let all = find_cols(fixtures::AC036.trim_end(), "foo", true);
    let only = find_cols(fixtures::AC036.trim_end(), "foo", false);
    let absent: Vec<_> = all.iter().filter(|m| !only.contains(m)).copied().collect();
    settle(ed, "E116", |shot, f, g| {
        let x = find_of(f)?;
        let r = rect_px(g, x.items[find_item::CASE]);
        let s = share(shot, r, &[t.chrome_hover], TOL);
        if s < 350 {
            return Err(format!("Aa has no chrome_hover background ({})", pct(s)));
        }
        let d = check_matches(shot, g, t, 0, &only, Some(0), &absent)?;
        Ok(format!(
            "total 1 (case sensitive), Aa chrome_hover {} (off: {off}); {d}; Foo/FOO not highlighted",
            pct(s)
        ))
    })
}

fn e117(ed: &mut Ed) -> R {
    ac036_setup(ed)?;
    let t = ed.theme;
    ed.fg()?;
    input::chord(Mods::ALT, VK_C);
    wait_found(ed, 3, Some(1))?;
    input::chord(Mods::ALT, VK_C);
    wait_found(ed, 3, Some(3))?;
    set_query(ed, "bar")?;
    let f = wait_found(ed, 3, Some(0))?;
    if !find_of(&f)?.no_match {
        return Err(format!(
            "no_match is false for a query with no match: {}",
            fb(&f)
        ));
    }
    let present = find_cols(fixtures::AC036.trim_end(), "foo", true);
    settle(ed, "E117", |shot, f, g| {
        let x = find_of(f)?;
        let cr = count_rect(g, x);
        let ink = count_any(shot, cr, &[t.error], TEXT_TOL);
        if ink < 6 {
            return Err(format!(
                "the count field has only {ink} error-colour pixels"
            ));
        }
        let q = rect_px(g, x.items[find_item::QUERY]);
        let e = expand(q, FRAME_REACH);
        let frame = shot.count_near(e.0, e.1, e.2, e.3, t.error, TOL);
        let wpx = (q.2 - q.0).max(1) as usize;
        if frame < wpx {
            return Err(format!(
                "the query frame has {frame} error-colour pixels (need >= {wpx})"
            ));
        }
        // 一致の背景が無い（以前の 3 か所）
        check_matches(shot, g, t, 0, &[], None, &present)?;
        Ok(format!(
            "no_match; count field {ink} error px, query frame {frame} error px, no match background"
        ))
    })
}

fn e118(ed: &mut Ed) -> R {
    ac036_setup(ed)?;
    let spans = [(0u64, 3u64), (4, 7), (8, 11)];
    // 開始は current 1。キーと期待の current（1 始まり）
    let steps: [(&str, Mods, VIRTUAL_KEY, u64); 6] = [
        ("Enter", Mods::default(), VK_RETURN, 2),
        ("Enter", Mods::default(), VK_RETURN, 3),
        ("Enter", Mods::default(), VK_RETURN, 1),
        ("Shift+Enter", shift(), VK_RETURN, 3),
        ("F3", Mods::default(), VK_F3, 1),
        ("Shift+F3", shift(), VK_F3, 3),
    ];
    let mut seq = vec![1u64];
    for (name, m, vk, want) in steps {
        ed.fg()?;
        if m == Mods::default() {
            input::tap(vk);
        } else {
            input::chord(m, vk);
        }
        let want_sel = spans[(want - 1) as usize];
        ed.wait(&format!("{name} -> current {want}"), WAIT_MS, |f| {
            f.find
                .as_ref()
                .is_some_and(|x| x.current == want && x.total == 3)
                && f.p.sel == want_sel
        })
        .map_err(|e| format!("{e}; after {seq:?}"))?;
        seq.push(want);
    }
    Ok(format!(
        "current sequence {seq:?}, sel followed each match (Enter x3, Shift+Enter, F3, Shift+F3)"
    ))
}

// ---------------------------------------------------------------------------------------------
// E119・E120：選択からの初期値・Esc

/// `ac036.txt` の 1 行目の 4..7（`foo`）を Shift+→ で選び、Ctrl+F を押す
fn select_then_find(ed: &Ed) -> Result<Full, String> {
    fresh(ed)?;
    open_data(ed, "ac036.txt", WAIT_MS)?;
    ed.fg()?;
    input::key(VK_HOME, true, false);
    input::repeat(VK_RIGHT, 4);
    ed.wait("caret at column 4", WAIT_MS, |f| f.p.sel == (4, 4))?;
    for _ in 0..3 {
        input::key(VK_RIGHT, false, true);
    }
    ed.wait("foo selected (4,7)", WAIT_MS, |f| f.p.sel == (4, 7))?;
    input::chord(Mods::CTRL, VK_F);
    ed.wait("Ctrl+F with a selection opens the bar", WAIT_MS, |f| {
        f.find
            .as_ref()
            .is_some_and(|x| x.open && x.focus == "query" && x.query_chars == 3)
    })?;
    case_off(ed)?;
    ed.wait("Ctrl+F with a selection", SEARCH_MS, |f| {
        f.find.as_ref().is_some_and(|x| {
            x.open && x.focus == "query" && x.query_chars == 3 && !x.pending && x.total == 3
        })
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))
}

fn e119(ed: &mut Ed) -> R {
    let f = select_then_find(ed)?;
    let x = find_of(&f)?;
    if x.current != 2 {
        return Err(format!("want current 2: {}", fb(&f)));
    }
    Ok(format!(
        "selection (4,7) became the query: query_chars {}, focus query, total {}, current {}",
        x.query_chars, x.total, x.current
    ))
}

fn e120(ed: &mut Ed) -> R {
    select_then_find(ed)?;
    ed.fg()?;
    input::tap(VK_ESCAPE);
    let f = ed.wait("Esc closes the bar", WAIT_MS, |f| !f.find_open())?;
    if f.p.sel != (4, 7) {
        return Err(format!("sel changed after Esc: {}", fb(&f)));
    }
    let t = ed.theme;
    let bg = [t.bg, t.current_line];
    let bar = {
        // バーの矩形は閉じた後の probe に無いので、開いていたときの値を使う
        let before = select_then_find(ed)?;
        find_of(&before)?.bar
    };
    ed.fg()?;
    input::tap(VK_ESCAPE);
    ed.wait("Esc closes the bar (again)", WAIT_MS, |f| !f.find_open())?;
    let s = settle(ed, "E120", |shot, _f, g| {
        let s = share(shot, rect_px(g, bar), &bg, TOL);
        if s < 900 {
            return Err(format!(
                "the closed bar's rect is not the editor background ({} bg)",
                pct(s)
            ));
        }
        Ok(pct(s))
    })?;
    // フォーカスはエディタ：End で 1 行目の末尾（11 文字 → 桁 12）へ動く。`sel` の確認の後で行う
    input::tap(VK_END);
    ed.wait("End moves the editor caret", WAIT_MS, |f| f.p.col == 12)?;
    Ok(format!(
        "Esc closed the bar, sel stayed (4,7), the bar rect is editor background ({s}), the editor has focus (End moved the caret)"
    ))
}

// ---------------------------------------------------------------------------------------------
// E121〜E123：置換

/// E121：`ac037.txt` → Ctrl+H → `foo` → Tab × 5 → `bar` → Enter。返す Full は 1 件置換の後
fn stage_e121(ed: &Ed) -> Result<Full, String> {
    open_search(ed, "ac037.txt", true, "foo", 3)?;
    let f = ed.full()?;
    items_inside(find_of(&f)?, &FIND_ROW)?;
    items_inside(find_of(&f)?, &REPLACE_ROW)?;
    for _ in 0..5 {
        input::tap(VK_TAB);
    }
    ed.wait("focus reaches the replace field", WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|x| x.focus == "replace")
    })?;
    input::type_text("bar");
    ed.wait("replace text typed", WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|x| x.replace_chars == 3)
    })?;
    let want = h(&after_replace_one());
    input::tap(VK_RETURN);
    ed.wait("Enter replaced one match", WAIT_MS, |f| {
        f.p.hash == want && f.dirty() && f.find.as_ref().is_some_and(|x| x.total == 2)
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))
}

fn e121(ed: &mut Ed) -> R {
    let f = stage_e121(ed)?;
    Ok(format!(
        "Enter in the replace field replaced one match: hash matches the expected content, dirty, total {} ({})",
        find_of(&f)?.total,
        crate::e2e_ctx::brief(&after_replace_one())
    ))
}

/// E122：E121 → Ctrl+Alt+Enter → すべて置換 → Ctrl+Z × 1 で E121 の後に戻る。返す Full は戻った後
fn stage_e122(ed: &Ed) -> Result<(Full, String), String> {
    stage_e121(ed)?;
    ed.fg()?;
    input::chord(ctrl_alt(), VK_RETURN);
    let all = h(&after_replace_all());
    let f = ed
        .wait("Ctrl+Alt+Enter replaced all", WAIT_MS, |f| {
            f.p.hash == all && f.notice.as_deref() == Some("I-008")
        })
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    let x = find_of(&f)?;
    if !x.no_match || x.total != 0 {
        return Err(format!(
            "after replace-all want no_match and total 0: {}",
            fb(&f)
        ));
    }
    input::key(VK_Z, true, false);
    let one = h(&after_replace_one());
    let f = ed
        .wait("one Ctrl+Z restores the content after E121", WAIT_MS, |f| {
            f.p.hash == one && f.find.as_ref().is_some_and(|x| x.focus == "replace")
        })
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    Ok((
        f,
        "all replaced (hash ok, notice I-008, no_match), one Ctrl+Z (focus stayed in the replace field) restored the state after E121".into(),
    ))
}

fn e122(ed: &mut Ed) -> R {
    stage_e122(ed).map(|(_, d)| d)
}

fn e123(ed: &mut Ed) -> R {
    stage_e122(ed)?;
    // Ctrl+Y → すべて置換の後、Ctrl+Z → E121 の後
    ed.fg()?;
    input::key(VK_Y, true, false);
    let all = h(&after_replace_all());
    ed.wait("Ctrl+Y redoes the replace-all", WAIT_MS, |f| {
        f.p.hash == all
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    input::key(VK_Z, true, false);
    let one = h(&after_replace_one());
    ed.wait("Ctrl+Z undoes the redo", WAIT_MS, |f| f.p.hash == one)?;
    // Esc → エディタで Ctrl+Z × 1 → 元の内容
    input::tap(VK_ESCAPE);
    ed.wait("Esc closes the bar", WAIT_MS, |f| !f.find_open())?;
    input::key(VK_Z, true, false);
    let orig = h(fixtures::AC037);
    ed.wait("editor Ctrl+Z restores the original", WAIT_MS, |f| {
        f.p.hash == orig
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    Ok("Ctrl+Y redid the replace-all, Ctrl+Z undid it, Esc, then the editor's Ctrl+Z undid the single replace: original hash".into())
}

// ---------------------------------------------------------------------------------------------
// E124：読み取り専用

fn e124(ed: &mut Ed) -> R {
    fresh(ed)?;
    // 読み取り専用属性（終了時・失敗時も `Drop` で外す）
    let ro_path = ed.fx.data("ro_find.txt");
    let _guard = ReadOnlyGuard::new(&ro_path)?;
    let f = open_data(ed, "ro_find.txt", WAIT_MS)?;
    if !f.ro() {
        return Err(format!(
            "ro_find.txt was not opened read-only ({})",
            f.brief()
        ));
    }
    open_bar(ed, true)?;
    set_query(ed, "foo")?;
    let f = wait_found(ed, 3, Some(3))?;
    let x = find_of(&f)?;
    if x.replace_enabled {
        return Err(format!(
            "replace_enabled is true for a read-only tab: {}",
            fb(&f)
        ));
    }
    let before = f.p.hash;
    if before != h(fixtures::AC037) {
        return Err("the read-only content is not the fixture's".into());
    }
    // 置換語・［置換］・［すべて置換］をクリック
    let g = ed.geo(&f)?;
    for i in [
        find_item::REPLACE,
        find_item::REPLACE_ONE,
        find_item::REPLACE_ALL,
    ] {
        let r = x.items[i];
        let (sx, sy) = g.screen(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        ed.fg()?;
        input::click(sx, sy, Button::Left);
        sleep(Duration::from_millis(100));
    }
    ed.fg()?;
    input::chord(ctrl_alt(), VK_RETURN);
    sleep(Duration::from_millis(300));
    let f = ed.full()?;
    let x = find_of(&f)?;
    if f.p.hash != before || f.dirty() || x.replace_enabled || x.total != 3 {
        return Err(format!(
            "the read-only content or the bar changed: {}",
            fb(&f)
        ));
    }
    // 検索語の欄をクリックして Enter：current が進む
    let (cur0, g) = (x.current, ed.geo(&f)?);
    let q = x.items[find_item::QUERY];
    let (sx, sy) = g.screen(q[0] + q[2] / 2.0, q[1] + q[3] / 2.0);
    ed.fg()?;
    input::click(sx, sy, Button::Left);
    input::tap(VK_RETURN);
    ed.wait("Enter in the query field advances current", WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|x| x.current != cur0)
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    ed.dock()?;
    let t = ed.theme;
    settle(ed, "E124", |shot, f, g| {
        let x = find_of(f)?;
        let mut notes = Vec::new();
        for (i, name) in [
            (find_item::REPLACE_ONE, "replace"),
            (find_item::REPLACE_ALL, "replace-all"),
        ] {
            let r = rect_px(g, x.items[i]);
            let Some(mean) = core_mean(shot, r, &[t.chrome_bg, t.bg]) else {
                return Err(format!("the {name} button has no text pixels"));
            };
            let (dl, dc) = (l1(mean, t.line_number), l1(mean, t.chrome_fg));
            if dl >= dc {
                return Err(format!(
                    "the {name} button text #{mean:06X} is closer to chrome_fg than to line_number"
                ));
            }
            notes.push(format!("{name} text #{mean:06X}"));
        }
        Ok(format!(
            "read-only: replace_enabled false, hash unchanged, not dirty, total 3, Enter advanced current; disabled text near line_number ({})",
            notes.join(", ")
        ))
    })
}

// ---------------------------------------------------------------------------------------------
// E125・E126：10 MB

const NEEDLE: &str = "needle";

/// 10 MB の文書を開いてバーを開く（既に開いていればそのまま）
fn ensure_10mb_bar(ed: &Ed) -> Result<Full, String> {
    let f = ed.full()?;
    if f.is_active("find_10mb.txt") && f.find_open() {
        return Ok(f);
    }
    fresh(ed)?;
    open_data(ed, "find_10mb.txt", OPEN_BIG_MS)?;
    open_bar(ed, false)
}

fn e125(ed: &mut Ed) -> R {
    fresh(ed)?;
    let f0 = open_data(ed, "find_10mb.txt", OPEN_BIG_MS)?;
    if f0.p.len != fixtures::FIND_10MB_BYTES {
        return Err(format!("find_10mb.txt has {} bytes", f0.p.len));
    }
    open_bar(ed, false)?;
    let expect = count_ci(
        &fixtures::s3_bytes(fixtures::FIND_10MB_BYTES),
        NEEDLE.as_bytes(),
    ) as u64;
    let mut p = Polls::default();
    let hwnd = ed.ide.hwnd;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_A);
    p.poll(hwnd);
    let mut seen_pending = false;
    for c in NEEDLE.chars() {
        input::type_text(&c.to_string());
        sleep(TYPE_GAP);
        p.poll(hwnd);
        match ed.full() {
            Ok(f) => seen_pending |= f.find.as_ref().is_some_and(|x| x.pending),
            Err(_) => p.misses += 1,
        }
    }
    let qc = NEEDLE.chars().count() as u64;
    let (f, ms) = wait_polled(
        ed,
        &mut p,
        "search settled after the last char",
        SETTLE_LIMIT_MS,
        |f| {
            f.find
                .as_ref()
                .is_some_and(|x| x.open && !x.pending && x.query_chars == qc)
        },
    )?;
    let x = find_of(&f)?;
    if !seen_pending {
        return Err(format!(
            "pending was never true while typing ({}); {}",
            fb(&f),
            p.brief()
        ));
    }
    if x.total != expect || x.truncated {
        return Err(format!("want total {expect}: {}; {}", fb(&f), p.brief()));
    }
    if p.hangs > 0 {
        return Err(format!("the IDE did not respond: {}", p.brief()));
    }
    Ok(format!(
        "typed a {qc}-char query at 50 ms intervals: pending seen while typing, settled {ms} ms after the last char (<= {SETTLE_LIMIT_MS}), total {} (expected {expect}); {}",
        x.total,
        p.brief()
    ))
}

fn e126(ed: &mut Ed) -> R {
    ensure_10mb_bar(ed)?;
    let mut p = Polls::default();
    ed.fg()?;
    input::chord(Mods::CTRL, VK_A);
    input::type_text("e");
    let (f, ms) = wait_polled(
        ed,
        &mut p,
        "the 1-char search settled",
        TRUNC_WAIT_MS,
        |f| {
            f.find
                .as_ref()
                .is_some_and(|x| x.open && !x.pending && x.query_chars == 1)
        },
    )?;
    let x = find_of(&f)?;
    if !x.truncated || x.total != FIND_LIMIT {
        return Err(format!(
            "want truncated and total {FIND_LIMIT}: {}; {}",
            fb(&f),
            p.brief()
        ));
    }
    if p.hangs > 0 {
        return Err(format!("the IDE did not respond: {}", p.brief()));
    }
    let t = ed.theme;
    let ink = settle(ed, "E126", |shot, f, g| {
        let x = find_of(f)?;
        let r = count_rect(g, x);
        let n = (r.0.max(0)..r.2.min(shot.w))
            .flat_map(|px| (r.1.max(0)..r.3.min(shot.h)).map(move |py| (px, py)))
            .filter(|&(px, py)| !near(shot.pixel(px, py), t.chrome_bg, TEXT_TOL))
            .count();
        if n < 8 {
            return Err(format!("the count field shows only {n} text pixels"));
        }
        Ok(n.to_string())
    })?;
    Ok(format!(
        "query `e`: truncated, total {} after {ms} ms, count field shows {ink} text pixels; {}",
        x.total,
        p.brief()
    ))
}

// ---------------------------------------------------------------------------------------------
// E127〜E129：編集・タブ・目印

fn e127(ed: &mut Ed) -> R {
    open_search(ed, "ac037.txt", false, "foo", 3)?;
    // エディタの 3 行目の行末をクリック → `foo` を入力
    ed.click_text(2, 150.0, Button::Left)?;
    ed.wait("the editor takes the focus", WAIT_MS, |f| {
        f.find
            .as_ref()
            .is_some_and(|x| x.open && x.focus == "editor")
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    let typed = format!("{}foo", &fixtures::AC037[..fixtures::AC037.len() - 1]);
    let typed = format!("{typed}\n");
    let caret = (typed.len() - 1) as u64;
    let f = ed
        .type_in("foo", |f| f.p.hash == h(&typed))
        .and_then(|_| {
            ed.wait("4 matches after the edit", SEARCH_MS, |f| {
                f.find
                    .as_ref()
                    .is_some_and(|x| x.total == 4 && !x.pending && x.focus == "editor")
            })
        })
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    if f.p.sel != (caret, caret) {
        return Err(format!(
            "the selection moved to a match after typing (want caret {caret}): {}",
            fb(&f)
        ));
    }
    input::key(VK_Z, true, false);
    let orig = h(fixtures::AC037);
    ed.wait("Ctrl+Z gives 3 matches again", SEARCH_MS, |f| {
        f.p.hash == orig
            && f.find
                .as_ref()
                .is_some_and(|x| x.total == 3 && !x.pending && x.focus == "editor")
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))))?;
    Ok("typing `foo` in the editor: total 3 -> 4 with the selection staying at the caret and the editor focused; Ctrl+Z: total 3".into())
}

fn e128(ed: &mut Ed) -> R {
    fresh(ed)?;
    open_data(ed, "ac037.txt", WAIT_MS)?;
    open_data(ed, "find_tab2.txt", WAIT_MS)?;
    open_bar(ed, false)?;
    set_query(ed, "foo")?;
    wait_found(ed, 3, Some(5))?;
    let mut seq = vec![5u64];
    for (name, want) in [("ac037.txt", 3u64), ("find_tab2.txt", 5)] {
        ed.fg()?;
        input::chord(Mods::CTRL, VK_TAB);
        ed.wait(
            &format!("Ctrl+Tab -> {name} with total {want}"),
            SEARCH_MS,
            |f| {
                f.is_active(name)
                    && f.find
                        .as_ref()
                        .is_some_and(|x| x.open && !x.pending && x.total == want)
            },
        )
        .map_err(|e| {
            format!(
                "{e}; after {seq:?}; {}",
                ed.full().map_or(String::new(), |f| fb(&f))
            )
        })?;
        seq.push(want);
    }
    Ok(format!("total across Ctrl+Tab: {seq:?}"))
}

fn e129(ed: &mut Ed) -> R {
    let marks = fixtures::FIND_LINES_MARKS.len() as u64;
    let f = open_search(ed, "find_lines.txt", false, "mark", marks)?;
    let n_lines = f.p.lines as usize;
    let t = ed.theme;
    settle(ed, "E129", |shot, f, g| {
        let bands = marker_bands(g.b - g.t - VBAR_W);
        let mut expect: Vec<Rect> = Vec::new();
        let mut notes = Vec::new();
        for &line in &fixtures::FIND_LINES_MARKS {
            let k = marker_band(line - 1, n_lines, bands)
                .ok_or_else(|| format!("line {line} has no marker band ({n_lines} lines)"))?;
            let r = marker_rect(g, k);
            let n = shot.count_near(r.0, r.1 - 1, r.2, r.3 + 1, t.focus_border, TOL);
            if n < 3 {
                return Err(format!(
                    "line {line}: only {n} focus_border pixels at the marker (band {k}/{bands}, y {}..{})",
                    r.1, r.3
                ));
            }
            notes.push(format!("line {line} band {k} ({n} px)"));
            expect.push(r);
        }
        // 目印の列の、期待の帯（前後 1 帯）以外に focus_border が無い
        let band_px = g.px(MARK_BAND).max(1);
        let (x0, x1) = (g.px(g.text_right()), g.px(g.text_right() + MARK_W));
        let (y0, y1) = (g.px(g.t), g.px(g.b - VBAR_W));
        let stray = (y0..y1)
            .filter(|y| {
                !expect
                    .iter()
                    .any(|r| *y >= r.1 - band_px && *y < r.3 + band_px)
            })
            .map(|y| shot.count_near(x0, y, x1, y + 1, t.focus_border, TOL))
            .sum::<usize>();
        if stray > 0 {
            return Err(format!(
                "{stray} focus_border pixels in the marker column outside the 3 bands"
            ));
        }
        let _ = f;
        Ok(format!(
            "markers at proportional positions: {} ({bands} bands, {n_lines} lines)",
            notes.join(", ")
        ))
    })
}

// ---------------------------------------------------------------------------------------------
// E130〜E132：貼り付け・IME・Tab

fn e130(ed: &mut Ed) -> R {
    fresh(ed)?;
    open_data(ed, "ac037.txt", WAIT_MS)?;
    open_bar(ed, false)?;
    let _restore = ClipRestore::save();
    if !clip::clip_set_text("abc\r\ndef") {
        return Err("could not set the clipboard".into());
    }
    let before = ed.full()?.p.hash;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_A);
    input::chord(Mods::CTRL, VK_V);
    let f = wait_found(ed, 3, None)?;
    if f.p.hash != before || f.dirty() {
        return Err(format!(
            "the editor content changed by Ctrl+V in the query: {}",
            fb(&f)
        ));
    }
    Ok("Ctrl+V of a 2-line clipboard in the query field: query_chars 3 (first line only), the editor content unchanged".into())
}

fn e131(ed: &mut Ed) -> R {
    fresh(ed)?;
    open_data(ed, "find_ja.txt", WAIT_MS)?;
    open_bar(ed, false)?;
    set_query(ed, "")?;
    wait_found(ed, 0, None)?;
    let mut guard = ImeGuard::new(ed.ide.hwnd);
    ed.fg()?;
    if !guard.turn_on() {
        return Err("the IDE refused WM_APP+0x52 (not started with ULIDE_PERF_READY?)".into());
    }
    ime::type_romaji("nihon");
    sleep(Duration::from_millis(400));
    input::tap(VK_SPACE);
    sleep(Duration::from_millis(300));
    input::tap(VK_RETURN);
    let r = ed
        .wait("the IME commit reached the query", WAIT_MS, |f| {
            !f.ime.composing && f.find.as_ref().is_some_and(|x| x.query_chars == 2)
        })
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| fb(&f))));
    // 元に戻す（失敗の経路でも `guard` の `Drop` が戻す）
    if !guard.restore() {
        return Err("the IDE could not restore the IME state (WM_APP+0x52 with wParam 0)".into());
    }
    r?;
    let f = wait_found(ed, 2, Some(2))?;
    Ok(format!(
        "IME `nihon` + Space + Enter: query_chars 2, total {}",
        find_of(&f)?.total
    ))
}

fn e132(ed: &mut Ed) -> R {
    fresh(ed)?;
    open_data(ed, "ac037.txt", WAIT_MS)?;
    open_bar(ed, true)?;
    let mut seq = vec!["query"];
    for want in TAB_FOCUS {
        ed.fg()?;
        input::tap(VK_TAB);
        ed.wait(&format!("Tab -> focus {want}"), WAIT_MS, |f| {
            f.find.as_ref().is_some_and(|x| x.focus == want)
        })
        .map_err(|e| format!("{e}; after {seq:?}"))?;
        seq.push(want);
    }
    ed.fg()?;
    input::chord(shift(), VK_TAB);
    ed.wait(&format!("Shift+Tab -> focus {BACK_FOCUS}"), WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|x| x.focus == BACK_FOCUS)
    })
    .map_err(|e| format!("{e}; after {seq:?}"))?;
    seq.push(BACK_FOCUS);
    Ok(format!("focus: {}", seq.join(" > ")))
}

// ---------------------------------------------------------------------------------------------
// E133：アイドル

/// probe を最大 5 秒まで取り直す（E133 はこのスレッドで待つので、1 回目の probe が失敗することがある）
fn full_retry(ed: &Ed, what: &str) -> Result<Full, String> {
    let t = Instant::now();
    loop {
        match ed.full() {
            Ok(f) => return Ok(f),
            Err(e) if t.elapsed() > Duration::from_secs(5) => {
                return Err(format!("{what}: {e} (IDE exited: {})", ed.ide.wait_exit(0)));
            }
            Err(_) => sleep(Duration::from_millis(100)),
        }
    }
}

fn e133(ed: &mut Ed) -> R {
    open_search(ed, "ac037.txt", false, "foo", 3)?;
    sleep(Duration::from_millis(500));
    let mut p = Polls::default();
    let cpu0 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    // アイドル中は IDE にメッセージを送らず、CPU 時間を取り終えてから応答を確かめる。
    sleep(Duration::from_secs(IDLE_SECS));
    let cpu1 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    p.poll(ed.ide.hwnd);
    let f = full_retry(ed, "E133 end")?;
    let ms = idle_verdict(
        cpu1.saturating_sub(cpu0),
        f.find.as_ref().map(|x| x.pending),
    )?;
    if p.hangs > 0 {
        return Err(format!("the IDE did not respond: {}", p.brief()));
    }
    Ok(format!(
        "bar open with a search, idle {IDLE_SECS} s: find.pending false, CPU +{ms:.2} ms (<= {IDLE_CPU_MAX_MS} ms); {}",
        p.brief()
    ))
}

// ---------------------------------------------------------------------------------------------
// 実行

type StepFn = fn(&mut Ed) -> R;

fn table() -> [(&'static str, StepFn); 19] {
    [
        ("E115", e115),
        ("E116", e116),
        ("E117", e117),
        ("E118", e118),
        ("E119", e119),
        ("E120", e120),
        ("E121", e121),
        ("E122", e122),
        ("E123", e123),
        ("E124", e124),
        ("E125", e125),
        ("E126", e126),
        ("E127", e127),
        ("E128", e128),
        ("E129", e129),
        ("E130", e130),
        ("E131", e131),
        ("E132", e132),
        ("E133", e133),
    ]
}

/// 開発用：`ULIDE_PERF_FIND_STEPS=E115,E116` で一部のステップだけ実行する
fn wanted(only: &Option<String>, id: &str) -> bool {
    only.as_deref()
        .is_none_or(|o| o.split(',').any(|x| x.trim() == id))
}

/// IDE（ライト）を起動して E115〜E133 を順に実行する。日本語 IME が無い・起動できない・最前面にできない場合は Err
/// （終了コード 2）。結果は ID 順
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    if !ime::has_japanese_ime() {
        return Err("no Japanese IME".into());
    }
    fixtures::ensure_find_files()?;
    let only = std::env::var("ULIDE_PERF_FIND_STEPS").ok();
    let mut ed = Ed::launch_env(exe, shots, &[(THEME_ENV, "light")])?;
    ed.theme = &LIGHT;
    let mut steps = Vec::new();
    for (id, f) in table() {
        if wanted(&only, id) {
            steps.push(ed.step(id, f));
        }
    }
    ed.finish();
    steps.sort_by_key(|s| s.id);
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::DARK;
    use crate::layout::Panels;
    use crate::probe::{Probe, fnv1a};

    fn shot(w: i32, h: i32, f: impl Fn(i32, i32) -> u32) -> Shot {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        Shot::from_pixels((0, 0), w, h, px)
    }

    fn geo() -> EGeo {
        let p = Probe {
            text_left: 48.0,
            text_top: 57.0,
            line_h: 17.0,
            ..Probe::default()
        };
        EGeo::new((10, 20, 2000, 1250, 1.25), &p, &Panels::default())
    }

    fn info() -> FindInfo {
        FindInfo {
            open: true,
            replace_mode: true,
            focus: "query".into(),
            total: 3,
            current: 1,
            truncated: false,
            pending: false,
            no_match: false,
            case_sensitive: false,
            replace_enabled: true,
            query_chars: 3,
            replace_chars: 0,
            bar: [520.0, 56.0, 420.0, 60.0],
            items: [
                [528.0, 62.0, 180.0, 22.0],
                [712.0, 62.0, 24.0, 22.0],
                [780.0, 62.0, 22.0, 22.0],
                [804.0, 62.0, 22.0, 22.0],
                [828.0, 62.0, 22.0, 22.0],
                [528.0, 90.0, 180.0, 22.0],
                [712.0, 90.0, 60.0, 22.0],
                [776.0, 90.0, 90.0, 22.0],
            ],
        }
    }

    #[test]
    fn steps_are_e115_to_e133_in_order() {
        let ids: Vec<&str> = table().iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, IDS);
        for (i, id) in IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 115 + i));
        }
        assert!(wanted(&None, "E120"));
        assert!(wanted(&Some("E115, E120".into()), "E120"));
        assert!(!wanted(&Some("E115".into()), "E120"));
    }

    #[test]
    fn expected_contents_are_fnv1a_of_the_replaced_text() {
        assert_eq!(after_replace_one(), "bar\nfoo\nfoo\n");
        assert_eq!(after_replace_all(), "bar\nbar\nbar\n");
        assert_eq!(h(&after_replace_one()), fnv1a(b"bar\nfoo\nfoo\n"));
        assert_eq!(h(&after_replace_all()), fnv1a(b"bar\nbar\nbar\n"));
        assert_ne!(h(&after_replace_one()), h(fixtures::AC037));
    }

    #[test]
    fn find_cols_of_the_ac036_line() {
        let line = fixtures::AC036.trim_end();
        assert_eq!(find_cols(line, "foo", true), [(0, 3), (4, 3), (8, 3)]);
        assert_eq!(find_cols(line, "foo", false), [(4, 3)]);
        assert!(find_cols(line, "bar", true).is_empty());
        assert!(find_cols(line, "", true).is_empty());
        // 重ならない一致を左から
        assert_eq!(find_cols("aaaa", "aa", true), [(0, 2), (2, 2)]);
        // 文字単位の桁（日本語）
        assert_eq!(find_cols("日本の日本", "日本", false), [(0, 2), (3, 2)]);
    }

    #[test]
    fn needle_count_in_the_10mb_fixture_is_zero() {
        assert_eq!(count_ci(b"Needle needle NEEDLE", b"needle"), 3);
        assert_eq!(count_ci(b"nee", b"needle"), 0);
        assert_eq!(count_ci(b"", b"needle"), 0);
        assert_eq!(count_ci(b"abc", b""), 0);
        let s3 = fixtures::s3_bytes(fixtures::FIND_10MB_BYTES);
        assert_eq!(count_ci(&s3, NEEDLE.as_bytes()), 0);
        // `e` は打ち切りを確かめられるだけある
        assert!(s3.iter().filter(|&&b| b == b'e').count() as u64 >= FIND_LIMIT);
    }

    #[test]
    fn marker_bands_are_proportional() {
        // 1,001 行（`find_lines.txt` は 1,000 行 + 末尾の空行）、溝の高さ 600 DIP → 300 帯
        let bands = marker_bands(600.0);
        assert_eq!(bands, 300);
        let n = fixtures::FIND_LINES_COUNT + 1;
        let ks: Vec<usize> = fixtures::FIND_LINES_MARKS
            .iter()
            .map(|&l| marker_band(l - 1, n, bands).unwrap())
            .collect();
        assert_eq!(ks, [2, 149, 296]);
        for w in ks.windows(2) {
            assert!(w[0] < w[1]);
        }
        // すべての行がちょうど 1 つの帯に入る
        let mut seen = vec![0usize; bands];
        for l in 0..n {
            seen[marker_band(l, n, bands).unwrap()] += 1;
        }
        assert_eq!(seen.iter().sum::<usize>(), n);
        assert_eq!(marker_band(n, n, bands), None);
        assert_eq!(marker_band(0, n, 0), None);
        assert_eq!(marker_bands(5.0), 3);
        assert_eq!(marker_bands(-1.0), 0);
        // 帯より行が少ない文書：行の帯だけに割り当てられる
        // 空の帯（行の範囲が空）は飛ばすので、行 0 は行の範囲が 0..1 になる最初の帯 99（ui の find_markers と同じ）
        assert_eq!(marker_band(0, 3, 300), Some(99));
    }

    #[test]
    fn marker_rect_is_at_the_groove_left_edge() {
        let g = geo();
        let r = marker_rect(&g, 3);
        assert_eq!(r.0, g.px(g.text_right()));
        assert!(r.2 - r.0 >= 2 && r.3 - r.1 >= 2, "{r:?}");
        assert_eq!(r.1, g.px(g.t + 6.0));
        assert!(marker_rect(&g, 4).1 >= r.3 - 1);
    }

    #[test]
    fn match_colours_follow_the_theme() {
        assert_eq!(match_colors(&LIGHT), [0xD6EBFF, 0xD1E7FD]);
        assert_eq!(match_colors(&DARK), [0x22374B, 0x283D51]);
    }

    #[test]
    fn idle_verdict_cases() {
        assert_eq!(idle_verdict(30_000, Some(false)), Ok(3.0));
        assert!(
            idle_verdict(60_000, Some(false))
                .unwrap_err()
                .contains("6.00")
        );
        assert!(idle_verdict(0, Some(true)).unwrap_err().contains("pending"));
        assert!(idle_verdict(0, None).is_err());
        assert_eq!(idle_verdict(50_000, Some(false)), Ok(5.0));
    }

    #[test]
    fn tab_order_matches_the_contract() {
        assert_eq!(TAB_FOCUS.len(), 8);
        assert_eq!(TAB_FOCUS[7], "query");
        assert_eq!(TAB_FOCUS[..4], ["case", "prev", "next", "close"]);
        assert_eq!(BACK_FOCUS, "replace_all");
        // 部品の添字は probe の `items` の順
        assert_eq!(FIND_ROW, [0, 1, 2, 3, 4]);
        assert_eq!(REPLACE_ROW, [5, 6, 7]);
    }

    #[test]
    fn geometry_helpers() {
        let x = info();
        assert!(items_inside(&x, &FIND_ROW).is_ok());
        assert!(items_inside(&x, &REPLACE_ROW).is_ok());
        let mut bad = info();
        bad.items[find_item::CLOSE] = [950.0, 62.0, 22.0, 22.0]; // バー（520..940）の外
        assert!(
            items_inside(&bad, &FIND_ROW)
                .unwrap_err()
                .contains("item 4")
        );
        let mut empty = info();
        empty.items[find_item::REPLACE_ONE] = [0.0; 4];
        assert!(items_inside(&empty, &REPLACE_ROW).is_err());
        let g = geo();
        // 件数欄は `Aa` の右端から `↑` の左端まで
        let c = count_rect(&g, &x);
        assert_eq!(c.0, g.px(712.0 + 24.0));
        assert_eq!(c.2, g.px(780.0));
        assert_eq!((c.1, c.3), (g.px(62.0), g.px(84.0)));
        assert_eq!(
            rect_px(&g, [10.0, 20.0, 8.0, 4.0]),
            (g.px(10.0), g.px(20.0), g.px(18.0), g.px(24.0))
        );
        // 本文の列の矩形
        let m = match_rect(&g, 0, 4, 3);
        assert_eq!(m.0, g.px(g.p.text_left + 4.0 * CHAR_W));
        assert_eq!(m.2, g.px(g.p.text_left + 7.0 * CHAR_W));
        assert_eq!(m.1, g.px(g.row_top(0)));
    }

    /// 現在の一致の枠・他の一致の背景・ハイライトの無い列を画素で確かめる
    #[test]
    fn check_matches_on_a_synthetic_screen() {
        let g = geo();
        let t = &LIGHT;
        let cols = find_cols(fixtures::AC036.trim_end(), "foo", true);
        let paint = |frame: bool, third: bool| {
            let cur = match_rect(&g, 0, cols[0].0, cols[0].1);
            let two = match_rect(&g, 0, cols[1].0, cols[1].1);
            let three = match_rect(&g, 0, cols[2].0, cols[2].1);
            shot(g.w, g.h, |x, y| {
                let in_r = |r: Rect| x >= r.0 && x < r.2 && y >= r.1 && y < r.3;
                let on_frame =
                    |r: Rect| in_r(expand(r, 1)) && !in_r((r.0 + 1, r.1 + 1, r.2 - 1, r.3 - 1));
                if frame && on_frame(cur) {
                    t.focus_border
                } else if in_r(cur) {
                    t.selection
                } else if in_r(two) || (third && in_r(three)) {
                    0xD6EBFF
                } else {
                    0xFFFFFF
                }
            })
        };
        let ok = check_matches(&paint(true, true), &g, t, 0, &cols, Some(0), &[]);
        assert!(ok.is_ok(), "{ok:?}");
        // 枠が無い
        let e = check_matches(&paint(false, true), &g, t, 0, &cols, Some(0), &[]).unwrap_err();
        assert!(e.contains("no focus_border frame"), "{e}");
        // 3 件目の背景が無い
        let e = check_matches(&paint(true, false), &g, t, 0, &cols, Some(0), &[]).unwrap_err();
        assert!(e.contains("8..11"), "{e}");
        // 3 件目は強調されていないはずの列（区別ありの検索）
        let only = find_cols(fixtures::AC036.trim_end(), "foo", false);
        let absent = [cols[2]];
        let e = check_matches(&paint(true, true), &g, t, 0, &only, None, &absent).unwrap_err();
        assert!(e.contains("must not be highlighted"), "{e}");
        assert!(check_matches(&paint(true, false), &g, t, 0, &[], None, &absent).is_ok());
        // ペインのフォーカス枠（1 行目の上辺に重なる横線）は一致の枠と見なさない。2 件目に枠があれば失敗
        let two = match_rect(&g, 0, cols[1].0, cols[1].1);
        let base = paint(true, true);
        let pane = shot(g.w, g.h, |x, y| {
            if y == two.1 || y == two.1 - 1 {
                t.focus_border
            } else {
                base.pixel(x, y)
            }
        });
        let ok = check_matches(&pane, &g, t, 0, &cols, Some(0), &[]);
        assert!(ok.is_ok(), "{ok:?}");
        let framed = shot(g.w, g.h, |x, y| {
            let on_side = (x == two.0 || x == two.2 - 1) && y >= two.1 && y < two.3;
            if on_side {
                t.focus_border
            } else {
                base.pixel(x, y)
            }
        });
        let e = check_matches(&framed, &g, t, 0, &cols, Some(0), &[]).unwrap_err();
        assert!(e.contains("4..7 has a frame"), "{e}");
    }

    #[test]
    fn share_and_core_mean() {
        let s = shot(20, 10, |x, _| if x < 5 { 0xD6EBFF } else { 0xFFFFFF });
        assert_eq!(share(&s, (0, 0, 20, 10), &[0xD6EBFF], TOL), 250);
        assert_eq!(share(&s, (0, 0, 0, 0), &[0xD6EBFF], TOL), 0);
        assert_eq!(pct(250), "25.0%");
        assert_eq!(
            count_any(&s, (0, 0, 20, 10), &[0xD6EBFF, 0xFFFFFF], TOL),
            200
        );
        // 無効のボタンの文字：芯は line_number の色、にじみは背景寄り
        let b = shot(40, 20, |x, _| match x {
            10..=13 => 0x8A8A8A,
            9 | 14 => 0xC0C0C0,
            _ => 0xF3F3F3,
        });
        let mean = core_mean(&b, (0, 0, 40, 20), &[0xF3F3F3, 0xFFFFFF]).unwrap();
        assert_eq!(mean, 0x8A8A8A);
        assert!(l1(mean, LIGHT.line_number) < l1(mean, LIGHT.chrome_fg));
        assert_eq!(
            core_mean(&shot(8, 8, |_, _| 0xF3F3F3), (0, 0, 8, 8), &[0xF3F3F3]),
            None
        );
        // 文字の色が chrome_fg のとき
        let on = shot(40, 20, |x, _| {
            if (10..14).contains(&x) {
                0x1F1F1F
            } else {
                0xF3F3F3
            }
        });
        let mean = core_mean(&on, (0, 0, 40, 20), &[0xF3F3F3]).unwrap();
        assert!(l1(mean, LIGHT.chrome_fg) < l1(mean, LIGHT.line_number));
    }

    #[test]
    fn bar_share_checks_the_colour_of_the_bar_rect() {
        let g = geo();
        let x = info();
        let r = rect_px(&g, x.bar);
        let s = shot(g.w, g.h, |px, py| {
            if px >= r.0 && px < r.2 && py >= r.1 && py < r.3 {
                LIGHT.chrome_bg
            } else {
                0xFFFFFF
            }
        });
        assert_eq!(bar_share(&s, &g, &x, &[LIGHT.chrome_bg], 900), Ok(1000));
        assert!(bar_share(&s, &g, &x, &[LIGHT.bg, LIGHT.current_line], 900).is_err());
    }

    #[test]
    fn polls_summary_and_find_brief_have_no_text() {
        let p = Polls {
            polls: 12,
            hangs: 1,
            misses: 2,
        };
        assert_eq!(
            p.brief(),
            "12 WM_NULL polls (1 unanswered within 100 ms), 2 probe misses"
        );
        let f = Full {
            find: Some(info()),
            ..Full::default()
        };
        let s = fb(&f);
        assert!(s.contains("total 3") && s.contains("focus query") && s.contains("q 3 r 0"));
        assert!(fb(&Full::default()).contains("find null"));
        assert!(find_of(&Full::default()).is_err());
        assert!(find_of(&f).is_ok());
    }

    #[test]
    fn modifier_helpers() {
        assert!(shift().shift && !shift().ctrl && !shift().alt);
        let m = ctrl_alt();
        assert!(m.ctrl && m.alt && !m.shift);
        assert_eq!(THEME_ENV, "ULIDE_PERF_THEME");
    }
}
