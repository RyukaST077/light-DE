//! `ulide-perf e2e --only syntax`：E100〜E114（specs/006-syntax-highlight/contracts/perf-cli.md §2）。
//!
//! 準備ファイルは `fixtures::ensure_syntax_files`（`ac035.rs`・`edit_base.rs`・`s3_10mb.rs` …）。画素の判定は、トークンの
//! 文字の位置（probe の `text_left`・`text_top`・`line_h` と、桁 × 文字の幅 [`CHAR_W`]）から求めた矩形の中の「背景でない
//! 画素」のうち、背景から最も遠い画素（芯）の平均色が、候補の色（`fg` と 5 種のトークンの色）のどれに最も近いかで決める
//! （ClearType の色にじみは芯だけを見て避ける）。プレーンの判定は、芯が `fg` に最も近いこと。
//! 開き直した画面との比較（E107・E109）は、行ごとの「どの色が出ているか」の集合（[`row_mask`]）で行う。
//!
//! 内容・トークンの文字列は出力しない（原則 V）。detail には行・列・種類・個数だけを書く。
//! 実行の順序：ダーク（E103）→ ライト（E100〜E102、E104〜E114）。結果は ID 順に並べて返す。

use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL};

use crate::capture::{DARK, LIGHT, Shot, Theme, near};
use crate::dialog;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_edit::{DIGIT_W_100, EGeo};
use crate::fixtures;
use crate::input::{self, Mods};
use crate::probe::Full;

type Rect = (i32, i32, i32, i32);

/// 起動時のテーマの上書き（`ULIDE_PERF_READY` があるときだけ IDE が読む：A-014）
const THEME_ENV: &str = "ULIDE_PERF_THEME";
/// 本文の 1 桁の幅（DIP。等幅）。矩形の見当に使う
const CHAR_W: f64 = DIGIT_W_100;
/// トークンの矩形を桁の両端から内側へ縮める量（桁）。隣のトークンの文字のにじみを避ける
const MARGIN: f64 = 0.2;
/// 背景（`bg`・現在行・選択）から各成分の差の合計がこれ以上離れた画素を「文字の画素」とみなす
const MIN_INK: i32 = 96;
/// 文字の画素のうち、背景からの距離が最大値のこの割合（千分率）以上のものを「芯」とする
const CORE_PERMILLE: i32 = 850;
/// 行の「色の集合」で、候補の色に近い（各成分の差がこれ以下）画素がこの数以上あれば、その色が出ているとする
const NEAR_TOL: u32 = 24;
const MIN_PRESENT: usize = 3;
/// 画面の取り直し（再描画・非同期の色付けの遅れ対策）：最初の待ちと、取り直しの間隔・回数
const FIRST_WAIT: Duration = Duration::from_millis(250);
const RETRY_GAP: Duration = Duration::from_millis(150);
const ATTEMPTS: usize = 14;
/// E113：色付けの上限（入力から）
const TAIL_LIMIT: Duration = Duration::from_millis(1000);
/// E114：アイドルの測定時間と CPU 時間の増加の上限（ms）
const IDLE_SECS: u64 = 5;
const IDLE_CPU_MAX_MS: f64 = 5.0;

/// 実行するステップの ID（contracts/perf-cli.md §2）
#[cfg(test)]
const IDS: [&str; 15] = [
    "E100", "E101", "E102", "E103", "E104", "E105", "E106", "E107", "E108", "E109", "E110", "E111",
    "E112", "E113", "E114",
];

// ---------------------------------------------------------------------------------------------
// トークンの種類・色

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Keyword,
    Str,
    Char,
    Comment,
    Number,
}

impl Kind {
    /// 候補の色の並び（[`Palette::cands`]）と同じ順
    const ALL: [Kind; 6] = [
        Kind::Plain,
        Kind::Keyword,
        Kind::Str,
        Kind::Char,
        Kind::Comment,
        Kind::Number,
    ];

    fn name(self) -> &'static str {
        match self {
            Kind::Plain => "plain",
            Kind::Keyword => "keyword",
            Kind::Str => "string",
            Kind::Char => "char",
            Kind::Comment => "comment",
            Kind::Number => "number",
        }
    }
}

/// トークンの色（00_Screen_Common §3.10。ui の配色表と同じ値を独自に持つ）
struct SynColors {
    keyword: u32,
    string: u32,
    char: u32,
    comment: u32,
    number: u32,
}

static LIGHT_SYN: SynColors = SynColors {
    keyword: 0x0000FF,
    string: 0xA31515,
    char: 0x811F3F,
    comment: 0x008000,
    number: 0x098658,
};

static DARK_SYN: SynColors = SynColors {
    keyword: 0x569CD6,
    string: 0xCE9178,
    char: 0xD7BA7D,
    comment: 0x6A9955,
    number: 0xB5CEA8,
};

/// 画素の判定に使う色の一式
pub struct Palette {
    /// 背景として扱う色（`bg`・現在行・選択）
    bgs: Vec<u32>,
    /// 文字の画素として数えない色（キャレット。ちょうど同じ色だけ）
    ignore: Vec<u32>,
    /// 候補の色（[`Kind::ALL`] の順：`fg`・keyword・string・char・comment・number）
    cands: [u32; 6],
}

fn palette(theme: &Theme) -> Palette {
    let s = if theme == &DARK {
        &DARK_SYN
    } else {
        &LIGHT_SYN
    };
    Palette {
        bgs: vec![theme.bg, theme.current_line, theme.selection],
        ignore: vec![theme.caret],
        cands: [theme.fg, s.keyword, s.string, s.char, s.comment, s.number],
    }
}

// ---------------------------------------------------------------------------------------------
// 画素の判定（純粋関数）

/// 各成分の差の合計
fn l1(a: u32, b: u32) -> i32 {
    [16, 8, 0]
        .iter()
        .map(|&s| (((a >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).abs())
        .sum()
}

fn dist_bg(p: u32, bgs: &[u32]) -> i32 {
    bgs.iter().map(|&b| l1(p, b)).min().unwrap_or(0)
}

/// 矩形の判定結果
#[derive(Debug, PartialEq, Eq)]
pub struct Judged {
    pub kind: Kind,
    /// 芯の画素の数
    pub core: usize,
    /// 文字の画素の数
    pub ink: usize,
    /// 芯の平均色
    pub mean: u32,
}

/// 矩形の中の文字の画素（背景から [`MIN_INK`] 以上離れ、キャレットの色でないもの）のうち、背景からの距離が最大値の
/// [`CORE_PERMILLE`]‰ 以上の画素（芯）の平均色に最も近い候補を返す。文字の画素が無ければ None
pub fn classify(shot: &Shot, r: Rect, pal: &Palette) -> Option<Judged> {
    let (x0, y0, x1, y1) = r;
    let mut ink: Vec<(u32, i32)> = Vec::new();
    for y in y0.max(0)..y1.min(shot.h) {
        for x in x0.max(0)..x1.min(shot.w) {
            let p = shot.pixel(x, y);
            if pal.ignore.contains(&p) {
                continue;
            }
            let d = dist_bg(p, &pal.bgs);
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
    let mean = [16u32, 8, 0]
        .iter()
        .map(|&s| (core.iter().map(|&p| (p >> s) & 0xFF).sum::<u32>() / n) << s)
        .sum::<u32>();
    let best = pal
        .cands
        .iter()
        .enumerate()
        .min_by_key(|&(_, &c)| l1(mean, c))
        .map_or(0, |(i, _)| i);
    Some(Judged {
        kind: Kind::ALL[best],
        core: core.len(),
        ink: ink.len(),
        mean,
    })
}

/// 矩形の中に出ている候補の色の集合（ビット i が `Kind::ALL[i]`）。同じ内容・同じ色付けなら画素まで同じなので、
/// 開き直した画面との比較（E107・E109）に使う
pub fn row_mask(shot: &Shot, r: Rect, pal: &Palette) -> u8 {
    let mut m = 0u8;
    for (i, &c) in pal.cands.iter().enumerate() {
        if shot.count_near(r.0, r.1, r.2, r.3, c, NEAR_TOL) >= MIN_PRESENT {
            m |= 1 << i;
        }
    }
    m
}

/// 矩形の中で 2 枚の画素が違う個数（大きさが違えば全画素）
fn rect_diff(a: &Shot, b: &Shot, r: Rect) -> usize {
    if a.w != b.w || a.h != b.h {
        return usize::MAX;
    }
    let mut n = 0;
    for y in r.1.max(0)..r.3.min(a.h) {
        for x in r.0.max(0)..r.2.min(a.w) {
            if a.pixel(x, y) != b.pixel(x, y) {
                n += 1;
            }
        }
    }
    n
}

/// 2 つの行ごとの集合の最初の違い（行、a、b）。長さが違えば短い方の長さの位置
fn first_mask_diff(a: &[u8], b: &[u8]) -> Option<(usize, u8, u8)> {
    if let Some(i) = a.iter().zip(b).position(|(x, y)| x != y) {
        return Some((i, a[i], b[i]));
    }
    (a.len() != b.len()).then(|| {
        let i = a.len().min(b.len());
        (
            i,
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        )
    })
}

/// E114 の判定：CPU 時間の増加（100 ns 単位）が上限以下で、続きの解析の予約が無い
fn idle_verdict(cpu_delta_100ns: u64, pending: Option<bool>) -> Result<f64, String> {
    let ms = cpu_delta_100ns as f64 / 10_000.0;
    match pending {
        None => Err("the probe has no `syntax` field".into()),
        Some(true) => Err(format!(
            "syntax.pending is still true after {IDLE_SECS} s (CPU +{ms:.2} ms)"
        )),
        Some(false) if ms > IDLE_CPU_MAX_MS => Err(format!(
            "CPU time grew by {ms:.2} ms in {IDLE_SECS} s (limit {IDLE_CPU_MAX_MS} ms)"
        )),
        Some(false) => Ok(ms),
    }
}

// ---------------------------------------------------------------------------------------------
// トークンの位置

/// 行（文書の 0 始まり）・桁（文字）・桁数・期待する種類
#[derive(Debug, Clone, Copy)]
pub struct Tok {
    pub row: usize,
    pub col: usize,
    pub len: usize,
    pub kind: Kind,
}

type TokRow = (usize, usize, &'static str, Kind);

/// `ac035.rs` のトークン（contracts/perf-cli.md E100）：行・桁・文字列・期待
const AC035_TOKS: &[TokRow] = &[
    (0, 0, "fn", Kind::Keyword),
    (0, 3, "main", Kind::Plain),
    (1, 4, "let", Kind::Keyword),
    (1, 8, "s", Kind::Plain),
    (1, 12, "\"abc\"", Kind::Str),
    (2, 12, "'x'", Kind::Char),
    (3, 4, "// comment", Kind::Comment),
    (4, 12, "12345", Kind::Number),
    (7, 0, "/* a", Kind::Comment),
    (8, 0, "b */", Kind::Comment),
];

/// `long_line.rs`：1 行目の画面内の文字は文字列。1 行目は 10,000 バイト目で文字列の途中なので、FR-013
/// （行の終わりの状態＝10,000 バイト目の状態）により 2 行目の `fn` も文字列の色になる（A-015）
const LONG_TOKS: &[TokRow] = &[
    (0, 10, "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", Kind::Str),
    (1, 0, "fn", Kind::Str),
];

/// E104：新規タブの `fn main() { let x = 1; }`（すべてプレーン）
const TYPED_LINE: &str = "fn main() { let x = 1; }";
const TYPED_TOKS: &[TokRow] = &[
    (0, 0, "fn", Kind::Plain),
    (0, 3, "main", Kind::Plain),
    (0, 12, "let", Kind::Plain),
    (0, 20, "1", Kind::Plain),
];

fn toks(table: &[TokRow], plain: bool) -> Vec<Tok> {
    table
        .iter()
        .map(|&(row, col, text, kind)| Tok {
            row,
            col,
            len: text.chars().count(),
            kind: if plain { Kind::Plain } else { kind },
        })
        .collect()
}

/// `edit_base.rs` の 1 行（`let vNN = NN; // cNN`）の `let`（0 桁、3 桁）と数値（10 桁、2 桁）。`shift` は行頭に足した桁数
fn edit_row_toks(row: usize, shift: usize, let_kind: Kind, num_kind: Kind) -> [Tok; 2] {
    [
        Tok {
            row,
            col: shift,
            len: 3,
            kind: let_kind,
        },
        Tok {
            row,
            col: shift + 10,
            len: 2,
            kind: num_kind,
        },
    ]
}

/// `edit_base.rs` の全行の期待。`kind_of(行)` が `let` と数値の期待、`shift_of(行)` が行頭に足した桁数
fn edit_toks(
    kind_of: impl Fn(usize) -> (Kind, Kind),
    shift_of: impl Fn(usize) -> usize,
) -> Vec<Tok> {
    (0..fixtures::EDIT_BASE_LINES)
        .flat_map(|r| {
            let (l, n) = kind_of(r);
            edit_row_toks(r, shift_of(r), l, n)
        })
        .collect()
}

/// 保存前（開いたとき）の `edit_base.rs`：`let` はキーワード、数値は数値
fn base_kinds(_: usize) -> (Kind, Kind) {
    (Kind::Keyword, Kind::Number)
}

fn no_shift(_: usize) -> usize {
    0
}

/// トークンの矩形（クライアントの画素）。`view_row` は表示の行（0 始まり）
fn token_rect(g: &EGeo, view_row: u64, col: usize, len: usize) -> Rect {
    g.text_rect(
        view_row,
        (col as f64 + MARGIN) * CHAR_W,
        ((col + len) as f64 - MARGIN) * CHAR_W,
    )
}

/// 行の本文全体の矩形
fn row_rect(g: &EGeo, view_row: u64) -> Rect {
    g.text_rect(view_row, 0.0, g.text_right() - g.p.text_left)
}

/// 表示中の行の `kind` を確かめる。Ok は（合致した数、表示外で飛ばした数）。`top` は表示の先頭行（1 始まり）
fn judge(
    shot: &Shot,
    g: &EGeo,
    top: u64,
    toks: &[Tok],
    pal: &Palette,
) -> Result<(usize, usize), String> {
    let vis = g.visible_rows();
    let (mut ok, mut skipped) = (0usize, 0usize);
    let mut bad: Vec<String> = Vec::new();
    for t in toks {
        let Some(vr) = (t.row as u64).checked_sub(top.saturating_sub(1)) else {
            skipped += 1;
            continue;
        };
        if vr >= vis {
            skipped += 1;
            continue;
        }
        match classify(shot, token_rect(g, vr, t.col, t.len), pal) {
            Some(j) if j.kind == t.kind => ok += 1,
            Some(j) => bad.push(format!(
                "L{}:{} want {} got {} (core {}/{} px, mean #{:06X})",
                t.row + 1,
                t.col,
                t.kind.name(),
                j.kind.name(),
                j.core,
                j.ink,
                j.mean
            )),
            None => bad.push(format!(
                "L{}:{} want {} but no text pixels",
                t.row + 1,
                t.col,
                t.kind.name()
            )),
        }
    }
    if !bad.is_empty() {
        let more = bad.len().saturating_sub(5);
        bad.truncate(5);
        return Err(format!(
            "{} of {} tokens wrong: {}{}",
            bad.len() + more,
            toks.len() - skipped,
            bad.join("; "),
            if more > 0 {
                format!("; (+{more} more)")
            } else {
                String::new()
            }
        ));
    }
    if ok == 0 {
        return Err("no token row was visible".into());
    }
    Ok((ok, skipped))
}

/// 表示の先頭から `n` 行の、行ごとの色の集合
fn row_masks(shot: &Shot, g: &EGeo, n: u64, pal: &Palette) -> Vec<u8> {
    (0..n)
        .map(|i| row_mask(shot, row_rect(g, i), pal))
        .collect()
}

/// 本文の右端に近い空白（行の文字が届かない所）の画素が `bg` か（テーマが反映されているかの確認）
fn check_bg(shot: &Shot, g: &EGeo, theme: &Theme) -> Result<(), String> {
    let x = g.px(g.text_right() - 40.0);
    let y = g.px(g.row_mid(5));
    let p = shot.pixel(x, y);
    if near(p, theme.bg, 3) || near(p, theme.current_line, 3) {
        Ok(())
    } else {
        Err(format!(
            "the editor background is #{p:06X}, not the {} theme's #{:06X} (is {THEME_ENV} applied?)",
            if theme == &DARK { "dark" } else { "light" },
            theme.bg
        ))
    }
}

// ---------------------------------------------------------------------------------------------
// 実行コンテキストの道具

/// ステップをまたぐ状態
#[derive(Default)]
struct St {
    /// E105 の前の `edit_base.rs` の内容
    base: String,
    /// その行ごとの色の集合
    base_masks: Vec<u8>,
    /// 編集中のタブの今の内容（E105〜E108。ハッシュの確認と E109 の復元に使う）
    doc: String,
    /// E109 で開き直して比べる状態
    states: Vec<Recorded>,
    /// E111 から E112 へ：保存したタブの内容
    saved: String,
}

struct Recorded {
    label: &'static str,
    content: String,
    masks: Vec<u8>,
}

fn need_syntax(ed: &Ed) -> Result<(), String> {
    if ed.full()?.syntax.is_none() {
        return Err("the probe has no `syntax` field (the IDE predates unit #6?)".into());
    }
    Ok(())
}

/// 開く（ダイアログに `path`）→ `name` のタブがアクティブで読み込み・保存が済むまで待つ
fn open_path(ed: &Ed, path: &Path, name: &str, ms: u64) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&ed.ide, path)?;
    ed.wait(&format!("{name} opened"), ms, |f| {
        f.is_active(name) && !f.busy() && f.dialog.is_none()
    })
}

fn open_data(ed: &Ed, name: &str) -> Result<Full, String> {
    open_path(ed, &ed.fx.data(name), name, 15_000)
}

/// 続きの解析の予約が無くなるまで待つ（`syntax` が無い応答は Err）
fn syn_idle(ed: &Ed, ms: u64) -> Result<Full, String> {
    let f = ed.wait("syntax.pending == false", ms, |f| {
        f.syntax_pending() == Some(false)
    })?;
    Ok(f)
}

/// 待ち → 取り込み → 判定。失敗なら間隔を置いて取り直す。最後の画像は `--shots` に保存する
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

/// 「トークンの判定」の取り直しの本体：テーマの背景の確認 → `judge`
fn judge_now(
    ed: &Ed,
    shot: &Shot,
    f: &Full,
    g: &EGeo,
    t: &[Tok],
    pal: &Palette,
) -> Result<(usize, usize), String> {
    check_bg(shot, g, ed.theme)?;
    judge(shot, g, f.p.top, t, pal)
}

/// 開いているタブをすべて閉じる
fn fresh(ed: &Ed) -> Result<(), String> {
    ed.close_all().map(|_| ())
}

/// Ctrl+Z を、内容が `want_hash` に戻るまで（最大 `max` 回）押す。押した回数
fn undo_until(ed: &Ed, want_hash: u64, max: usize) -> Result<usize, String> {
    for n in 1..=max {
        ed.fg()?;
        input::key(VK_Z, true, false);
        let (ok, _) = dialog::wait_probe(&ed.win, &ed.ide, 800, |f| f.p.hash == want_hash);
        if ok {
            return Ok(n);
        }
    }
    Err(format!(
        "the content did not return to the original after {max} Ctrl+Z"
    ))
}

/// Ctrl+Shift+S → ダイアログへ `path` → `name` で保存が終わるまで待つ
fn save_as(ed: &Ed, path: &Path, name: &str) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_S);
    dialog::pick(&ed.ide, path)?;
    wait_saved(ed, name)
}

fn wait_saved(ed: &Ed, name: &str) -> Result<Full, String> {
    ed.wait(&format!("saved as {name}"), WAIT_MS, |f| {
        f.doc_name() == name && !f.dirty() && !f.busy() && f.dialog.is_none()
    })
}

/// `WM_NULL` を 100 ms の期限で送り、答えが返れば true（返らなければ「応答なし」）
fn responsive(hwnd: HWND, ms: u32) -> bool {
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

// ---------------------------------------------------------------------------------------------
// E100〜E103：開いたときの色

/// `path` を開き、`ac035` のトークンを判定する（`rust` なら色付け、でなければすべてプレーン）。`with_long` なら
/// `long_line.rs` も開いて確かめる（FR-013）
fn check_ac035(ed: &Ed, id: &str, path: &Path, name: &str, rust: bool, with_long: bool) -> R {
    let pal = palette(ed.theme);
    let f = open_path(ed, path, name, WAIT_MS)?;
    if f.p.hash != h(fixtures::AC035) {
        return Err(format!(
            "{name}: the content is not the fixture's ({})",
            f.brief()
        ));
    }
    let f = syn_idle(ed, 5000)?;
    if f.syntax_rust() != rust {
        return Err(format!(
            "{name}: syntax.lang is {} (want {})",
            if f.syntax_rust() { "rust" } else { "plain" },
            if rust { "rust" } else { "plain" }
        ));
    }
    let t = toks(AC035_TOKS, !rust);
    let mut ok = 0;
    settle(ed, id, |shot, f, g| {
        ok = judge_now(ed, shot, f, g, &t, &pal)?.0;
        Ok(String::new())
    })?;
    let mut detail = format!(
        "{name}: lang {}, {ok} token positions {}",
        if rust { "rust" } else { "plain" },
        if rust {
            "coloured as expected"
        } else {
            "plain (fg)"
        }
    );
    if with_long {
        let lf = open_data(ed, "long_line.rs")?;
        if lf.p.len != 20_001 + 1 + 9 + 1 {
            return Err(format!("long_line.rs: unexpected length {}", lf.p.len));
        }
        syn_idle(ed, 5000)?;
        let t = toks(LONG_TOKS, false);
        let r = settle(ed, id, |shot, f, g| {
            judge_now(ed, shot, f, g, &t, &pal).map(|(ok, _)| format!("{ok}"))
        })?;
        detail.push_str(&format!(
            "; long_line.rs: {r} positions (string on lines 1 and 2: FR-013)"
        ));
    }
    Ok(detail)
}

fn e100(ed: &mut Ed, _st: &mut St) -> R {
    fresh(ed)?;
    let p = ed.fx.data("ac035.rs");
    check_ac035(ed, "E100", &p, "ac035.rs", true, true)
}

fn e101(ed: &mut Ed, _st: &mut St) -> R {
    fresh(ed)?;
    let p = ed.fx.data("ac035.txt");
    check_ac035(ed, "E101", &p, "ac035.txt", false, false)
}

fn e102(ed: &mut Ed, _st: &mut St) -> R {
    fresh(ed)?;
    let p = ed.fx.data("caps").join("AC035.RS");
    check_ac035(ed, "E102", &p, "AC035.RS", true, false)
}

/// E103（ダーク）：E100 と同じ判定をダークの値で
fn e103(ed: &mut Ed, _st: &mut St) -> R {
    fresh(ed)?;
    let p = ed.fx.data("ac035.rs");
    let d = check_ac035(ed, "E103", &p, "ac035.rs", true, true)?;
    Ok(format!("dark theme: {d}"))
}

// ---------------------------------------------------------------------------------------------
// E104・E110〜E112：新規タブ・選択・保存

fn e104(ed: &mut Ed, _st: &mut St) -> R {
    fresh(ed)?;
    ed.new_tab()?;
    ed.type_in(TYPED_LINE, |f| f.p.hash == h(TYPED_LINE))?;
    let f = syn_idle(ed, 3000)?;
    if f.syntax_rust() {
        return Err("a new (untitled) tab has syntax.lang == rust".into());
    }
    let pal = palette(ed.theme);
    let t = toks(TYPED_TOKS, false);
    let n = settle(ed, "E104", |shot, f, g| {
        judge_now(ed, shot, f, g, &t, &pal).map(|(ok, _)| ok.to_string())
    })?;
    Ok(format!(
        "untitled tab: lang plain, {n} token positions all fg"
    ))
}

fn e110(ed: &mut Ed, _st: &mut St) -> R {
    fresh(ed)?;
    open_data(ed, "ac035.rs")?;
    syn_idle(ed, 5000)?;
    ed.fg()?;
    for _ in 0..3 {
        input::key(VK_DOWN, false, true);
    }
    ed.wait("Shift+Down x3 selects", 3000, |f| {
        f.p.line == 4 && f.p.sel.0 != f.p.sel.1
    })?;
    let pal = palette(ed.theme);
    let sel = ed.theme.selection;
    let t = [
        Tok {
            row: 0,
            col: 0,
            len: 2,
            kind: Kind::Keyword,
        },
        Tok {
            row: 1,
            col: 12,
            len: 5,
            kind: Kind::Str,
        },
        Tok {
            row: 2,
            col: 12,
            len: 3,
            kind: Kind::Char,
        },
    ];
    settle(ed, "E110", |shot, f, g| {
        let r = row_rect(g, 0);
        let selected = shot.count_near(r.0, r.1, r.2, r.3, sel, 3);
        if selected < 50 {
            return Err(format!(
                "the selection background is not visible on line 1 ({selected} px)"
            ));
        }
        let (ok, _) = judge_now(ed, shot, f, g, &t, &pal)?;
        Ok(format!(
            "selected lines 1-3 ({selected} selection px on line 1): {ok} token positions keep their colours"
        ))
    })
}

fn e111(ed: &mut Ed, st: &mut St) -> R {
    fresh(ed)?;
    ed.new_tab()?;
    let text = "fn main() {}";
    ed.type_in(text, |f| f.p.hash == h(text))?;
    let path = ed.fx.work("x.rs");
    save_as(ed, &path, "x.rs")?;
    st.saved = text.to_string();
    let f = syn_idle(ed, 3000)?;
    if !f.syntax_rust() {
        return Err("after saving as x.rs the tab's syntax.lang is not rust".into());
    }
    let pal = palette(ed.theme);
    let t = [
        Tok {
            row: 0,
            col: 0,
            len: 2,
            kind: Kind::Keyword,
        },
        Tok {
            row: 0,
            col: 3,
            len: 4,
            kind: Kind::Plain,
        },
    ];
    settle(ed, "E111", |shot, f, g| {
        judge_now(ed, shot, f, g, &t, &pal)?;
        Ok("saved as x.rs: lang rust, fn is keyword, main is fg".to_string())
    })
}

fn e112(ed: &mut Ed, st: &mut St) -> R {
    if !ed.full()?.is_active("x.rs") || st.saved.is_empty() {
        return Err("the x.rs tab of E111 is not active".into());
    }
    let path = ed.fx.work("x.txt");
    save_as(ed, &path, "x.txt")?;
    let f = syn_idle(ed, 3000)?;
    if f.syntax_rust() {
        return Err("after saving as x.txt the tab's syntax.lang is still rust".into());
    }
    let pal = palette(ed.theme);
    let t = [
        Tok {
            row: 0,
            col: 0,
            len: 2,
            kind: Kind::Plain,
        },
        Tok {
            row: 0,
            col: 3,
            len: 4,
            kind: Kind::Plain,
        },
    ];
    settle(ed, "E112", |shot, f, g| {
        judge_now(ed, shot, f, g, &t, &pal).map(|_| String::new())
    })?;
    // 上書き保存の前後で 1 行目の画素が同じ（2 行目に打って未保存にしてから Ctrl+S）
    let two = format!("{}\na", st.saved);
    ed.type_in("\na", |f| f.p.hash == h(&two) && f.dirty())?;
    sleep(Duration::from_millis(400));
    let (before, _) = ed.capture()?;
    let g = ed.geo(&ed.full()?)?;
    let r = row_rect(&g, 0);
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    wait_saved(ed, "x.txt")?;
    sleep(Duration::from_millis(400));
    let (after, _) = ed.capture()?;
    ed.save_shot("E112", &after);
    let d = rect_diff(&before, &after, r);
    if d != 0 {
        return Err(format!(
            "line 1 changed by Ctrl+S: {d} pixels differ (before vs after)"
        ));
    }
    Ok("saved as x.txt: lang plain, fn is fg; Ctrl+S leaves the line-1 pixels unchanged".into())
}

// ---------------------------------------------------------------------------------------------
// E105〜E109：編集の追従

/// 表示中の `edit_base.rs` を撮って、トークンを判定し、行ごとの色の集合を返す
fn snapshot(ed: &Ed, id: &str, t: &[Tok], pal: &Palette) -> Result<(String, Vec<u8>), String> {
    let mut masks = Vec::new();
    let detail = settle(ed, id, |shot, f, g| {
        let (ok, skipped) = judge_now(ed, shot, f, g, t, pal)?;
        let n = f.p.lines.min(g.visible_rows());
        masks = row_masks(shot, g, n, pal);
        Ok(format!("{ok} positions ok, {skipped} off-screen, {n} rows"))
    })?;
    Ok((detail, masks))
}

fn need_doc(ed: &Ed, st: &St, what: &str) -> Result<(), String> {
    let f = ed.full()?;
    if st.doc.is_empty() || f.p.hash != h(&st.doc) {
        return Err(format!(
            "{what}: the edited tab is not in the expected state ({})",
            f.brief()
        ));
    }
    Ok(())
}

/// `doc` の `line`（0 始まり）の `col`（文字）に `s` を入れる
fn insert_at(doc: &str, line: usize, col: usize, s: &str) -> String {
    let mut out = String::with_capacity(doc.len() + s.len());
    for (i, l) in doc.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if i == line {
            let at = l.char_indices().nth(col).map_or(l.len(), |(b, _)| b);
            out.push_str(&l[..at]);
            out.push_str(s);
            out.push_str(&l[at..]);
        } else {
            out.push_str(l);
        }
    }
    out
}

fn e105(ed: &mut Ed, st: &mut St) -> R {
    fresh(ed)?;
    *st = St::default();
    let f = open_data(ed, "edit_base.rs")?;
    let base = fixtures::edit_base();
    if f.p.hash != h(&base) {
        return Err(format!(
            "edit_base.rs: the content is not the fixture's ({})",
            f.brief()
        ));
    }
    syn_idle(ed, 5000)?;
    let pal = palette(ed.theme);
    // 前の撮影（開いたとき）：let はキーワード、数値は数値
    let (d0, base_masks) = snapshot(ed, "E105-base", &edit_toks(base_kinds, no_shift), &pal)
        .map_err(|e| format!("before the edit: {e}"))?;
    st.base = base.clone();
    st.base_masks = base_masks;
    // 1 行目の行頭に `/*`
    ed.fg()?;
    input::key(VK_HOME, true, false);
    let doc = insert_at(&base, 0, 0, "/*");
    ed.type_in("/*", |f| f.p.hash == h(&doc))?;
    st.doc = doc;
    syn_idle(ed, 5000)?;
    let all_comment = |_: usize| (Kind::Comment, Kind::Comment);
    let t = edit_toks(all_comment, |r| if r == 0 { 2 } else { 0 });
    let (d1, masks) = snapshot(ed, "E105", &t, &pal)?;
    st.states.push(Recorded {
        label: "E105",
        content: st.doc.clone(),
        masks,
    });
    Ok(format!(
        "before: {d0}; after typing `/*` at line 1: every let and number is comment ({d1})"
    ))
}

fn e106(ed: &mut Ed, st: &mut St) -> R {
    need_doc(ed, st, "E106")?;
    ed.fg()?;
    input::key(VK_HOME, true, false);
    input::repeat(VK_DOWN, 9);
    input::tap(VK_END);
    ed.wait("caret at the end of line 10", 3000, |f| {
        f.p.line == 10 && f.p.col == 21
    })?;
    let doc = insert_at(&st.doc, 9, 20, "*/");
    ed.type_in("*/", |f| f.p.hash == h(&doc))?;
    st.doc = doc;
    syn_idle(ed, 5000)?;
    let pal = palette(ed.theme);
    // 1〜10 行目は comment、11 行目以降は E105 の前と同じ
    let kinds = |r: usize| {
        if r < 10 {
            (Kind::Comment, Kind::Comment)
        } else {
            (Kind::Keyword, Kind::Number)
        }
    };
    let t = edit_toks(kinds, |r| if r == 0 { 2 } else { 0 });
    let (d, masks) = snapshot(ed, "E106", &t, &pal)?;
    // 11 行目以降の色の集合が E105 の前と同じ
    let n = masks.len();
    if n > 10 {
        let a = &masks[10..];
        let b = &st.base_masks[10..n.min(st.base_masks.len())];
        if let Some((i, x, y)) = first_mask_diff(a, b) {
            return Err(format!(
                "line {} colour set {x:#08b} differs from before the edit {y:#08b}",
                11 + i
            ));
        }
    }
    st.states.push(Recorded {
        label: "E106",
        content: st.doc.clone(),
        masks,
    });
    Ok(format!(
        "after `*/` at the end of line 10: lines 1-10 comment, line 11+ as before ({d})"
    ))
}

fn e107(ed: &mut Ed, st: &mut St) -> R {
    need_doc(ed, st, "E107")?;
    let n = undo_until(ed, h(&st.base), 6)?;
    st.doc = st.base.clone();
    syn_idle(ed, 5000)?;
    let pal = palette(ed.theme);
    let (d, masks) = snapshot(ed, "E107", &edit_toks(base_kinds, no_shift), &pal)?;
    if let Some((i, a, b)) = first_mask_diff(&masks, &st.base_masks) {
        return Err(format!(
            "after undo, line {} colour set {a:#08b} differs from the freshly opened {b:#08b}",
            i + 1
        ));
    }
    st.states.push(Recorded {
        label: "E107",
        content: st.doc.clone(),
        masks,
    });
    Ok(format!(
        "Ctrl+Z x{n} restored the content; every row's colour set equals the freshly opened one ({d})"
    ))
}

fn e108(ed: &mut Ed, st: &mut St) -> R {
    need_doc(ed, st, "E108")?;
    ed.fg()?;
    input::key(VK_HOME, true, false);
    input::repeat(VK_DOWN, 4);
    input::tap(VK_HOME);
    ed.wait("caret at the start of line 5", 3000, |f| {
        f.p.line == 5 && f.p.col == 1
    })?;
    // 行頭に `"` → Enter → `abc`（行末では `//` のコメントの中なので文字列にならない。契約の「行末」を行頭と読んだ）
    let doc = insert_at(&st.doc, 4, 0, "\"\nabc");
    ed.type_in("\"\nabc", |f| f.p.hash == h(&doc))?;
    st.doc = doc;
    syn_idle(ed, 5000)?;
    let pal = palette(ed.theme);
    // 1〜4 行目は元のまま、6 行目（`abc` が前に付く）以降は閉じていない文字列
    let kinds = |r: usize| {
        if r < 4 {
            (Kind::Keyword, Kind::Number)
        } else {
            (Kind::Str, Kind::Str)
        }
    };
    let shift = |r: usize| if r == 4 { 3 } else { 0 };
    let t: Vec<Tok> = edit_toks(kinds, shift)
        .into_iter()
        // 5 行目は `"` だけ（let も数値も無い）。行番号は挿入後の文書の行（6 行目 = 元の 5 行目）
        .filter(|t| t.row != 4)
        .map(|mut t| {
            // 元の 5 行目は挿入後の 6 行目へ移り、以降も 1 行ずつ後ろへ（最後の行は表示外になりうる）
            if t.row >= 4 {
                t.row += 1;
            }
            t
        })
        .collect();
    let (d1, masks) = snapshot(ed, "E108", &t, &pal)?;
    st.states.push(Recorded {
        label: "E108",
        content: st.doc.clone(),
        masks,
    });
    // 元に戻す
    let n = undo_until(ed, h(&st.base), 8)?;
    st.doc = st.base.clone();
    syn_idle(ed, 5000)?;
    let (d2, masks) = snapshot(ed, "E108-undo", &edit_toks(base_kinds, no_shift), &pal)?;
    if let Some((i, a, b)) = first_mask_diff(&masks, &st.base_masks) {
        return Err(format!(
            "after undo, line {} colour set {a:#08b} differs from the freshly opened {b:#08b}",
            i + 1
        ));
    }
    st.states.push(Recorded {
        label: "E108-undo",
        content: st.doc.clone(),
        masks,
    });
    Ok(format!(
        "after `\"` Enter `abc`: line 6+ is string ({d1}); Ctrl+Z x{n} restored the original colours ({d2})"
    ))
}

/// E105〜E108 の各状態を、同じ内容のファイルとして新しく開いた画面と比べる
fn e109(ed: &mut Ed, st: &mut St) -> R {
    if st.states.is_empty() {
        return Err("no recorded states (E105-E108 did not run)".into());
    }
    let pal = palette(ed.theme);
    let mut done = Vec::new();
    for (i, s) in st.states.iter().enumerate() {
        let name = format!("cmp{i}.rs");
        let path = ed.fx.work(&name);
        std::fs::write(&path, s.content.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let f = open_path(ed, &path, &name, WAIT_MS)?;
        if f.p.hash != h(&s.content) {
            return Err(format!("{}: the reopened content differs (hash)", s.label));
        }
        syn_idle(ed, 5000)?;
        let want = s.masks.clone();
        settle(ed, &format!("E109-{}", s.label), |shot, _, g| {
            let masks = row_masks(shot, g, want.len() as u64, &pal);
            match first_mask_diff(&masks, &want) {
                None => Ok(String::new()),
                Some((i, a, b)) => Err(format!(
                    "{}: line {} colour set {a:#08b} (reopened) != {b:#08b} (edited tab)",
                    s.label,
                    i + 1
                )),
            }
        })?;
        done.push(format!("{} ({} rows)", s.label, s.masks.len()));
        ed.fg()?;
        input::chord(Mods::CTRL, VK_W);
        ed.wait(&format!("{name} closed"), WAIT_MS, |f| {
            f.tab(&name).is_none()
        })?;
    }
    Ok(format!(
        "per-row colour sets equal between the edited tab and a freshly opened copy: {}",
        done.join(", ")
    ))
}

// ---------------------------------------------------------------------------------------------
// E113・E114：10 MB

/// `WM_NULL` を 1 回送って数える（`polls` に 1 足し、答えが無ければ `hangs` にも 1 足す）
fn poll_once(hwnd: HWND, polls: &mut usize, hangs: &mut usize) {
    *polls += 1;
    if !responsive(hwnd, 100) {
        *hangs += 1;
    }
}

fn e113(ed: &mut Ed, st: &mut St) -> R {
    fresh(ed)?;
    *st = St::default();
    let f0 = open_path(ed, &ed.fx.data("s3_10mb.rs"), "s3_10mb.rs", 30_000)?;
    let (len0, lines0) = (f0.p.len, f0.p.lines);
    let pal = palette(ed.theme);
    ed.fg()?;
    let hwnd = ed.ide.hwnd;
    let (mut polls, mut hangs, mut misses) = (0usize, 0usize, 0usize);
    let poll = |polls: &mut usize, hangs: &mut usize| poll_once(hwnd, polls, hangs);
    poll(&mut polls, &mut hangs);
    // Ctrl+End → すぐ `a`
    input::key(VK_END, true, false);
    poll(&mut polls, &mut hangs);
    input::type_text("a");
    let t0 = Instant::now();
    let (mut typed_ms, mut coloured_ms) = (None::<u128>, None::<u128>);
    let mut last = String::from("not tried");
    while t0.elapsed() < TAIL_LIMIT && coloured_ms.is_none() {
        poll(&mut polls, &mut hangs);
        let Ok(f) = ed.full() else {
            misses += 1;
            continue;
        };
        if f.p.len != len0 + 1 {
            continue;
        }
        typed_ms.get_or_insert(t0.elapsed().as_millis());
        // 末尾の表示行（キャレットの 1 行上、`//` のコメント）の色
        let (Some(vr), Ok((shot, _)), Ok(g)) = (
            f.p.line
                .checked_sub(f.p.top)
                .and_then(|r| r.checked_sub(1))
                .filter(|_| f.p.line == f.p.lines),
            ed.capture(),
            ed.geo(&f),
        ) else {
            last = format!("caret line {} of {} (top {})", f.p.line, f.p.lines, f.p.top);
            continue;
        };
        // 行全体（`// x…`）を見る：`//` の 2 桁だけでは斜めの細い線の芯が少なく、ClearType のにじみで
        // comment（0x008000）と number（0x098658）を取り違える（2026-11-30 の実行：芯 18 px で number）
        match classify(&shot, row_rect(&g, vr), &pal) {
            Some(j) if j.kind == Kind::Comment => {
                coloured_ms = Some(t0.elapsed().as_millis());
                ed.save_shot("E113", &shot);
            }
            Some(j) => {
                ed.save_shot("E113-last", &shot);
                last = format!(
                    "tail comment line is {} (core {} px, mean {:06X})",
                    j.kind.name(),
                    j.core,
                    j.mean
                )
            }
            None => last = "tail comment line has no text pixels".into(),
        }
    }
    let base = format!(
        "{} lines, {polls} WM_NULL polls ({hangs} unanswered within 100 ms), {misses} probe misses",
        lines0
    );
    if hangs > 0 {
        return Err(format!("the IDE did not respond: {base}"));
    }
    let Some(typed) = typed_ms else {
        return Err(format!("`a` did not arrive (len stayed {len0}): {base}"));
    };
    let Some(col) = coloured_ms else {
        return Err(format!(
            "the tail line was not coloured within {} ms of typing (`a` arrived after {typed} ms): {last}; {base}",
            TAIL_LIMIT.as_millis()
        ));
    };
    st.doc = "s3".into();
    Ok(format!(
        "Ctrl+End then `a`: no unanswered WM_NULL; `a` arrived after {typed} ms; the last visible comment line was coloured after {col} ms (<= {} ms); {base}",
        TAIL_LIMIT.as_millis()
    ))
}

/// probe を最大 5 秒まで取り直す（失敗の detail に回数と IDE が終了したかを足す）。
/// E114 はこのスレッドで 5 秒眠る（メッセージを取らない）ので、OS はこのスレッドの probe の窓を「応答なし」とみなし、
/// IDE の返信（`WM_COPYDATA`、`SMTO_ABORTIFHUNG`）がすぐ打ち切られて 1 回目の probe が失敗する（2026-11-30 の実行）。
/// 1 回目の `SendMessageTimeoutW` の間にメッセージを取るので、取り直しで答えが届く
fn full_retry(ed: &Ed, what: &str) -> Result<Full, String> {
    let t = Instant::now();
    let mut tries = 0;
    loop {
        tries += 1;
        match ed.full() {
            Ok(f) => return Ok(f),
            Err(e) if t.elapsed() > Duration::from_secs(5) => {
                return Err(format!(
                    "{what}: {e} ({tries} tries in {} ms; IDE exited: {})",
                    t.elapsed().as_millis(),
                    ed.ide.wait_exit(0)
                ));
            }
            Err(_) => sleep(Duration::from_millis(100)),
        }
    }
}

fn e114(ed: &mut Ed, st: &mut St) -> R {
    let f0 = full_retry(ed, "E114 start")?;
    if st.doc != "s3" || !f0.is_active("s3_10mb.rs") {
        return Err("the s3_10mb.rs tab of E113 is not active".into());
    }
    // 単位 #11：E113 の編集の 5 秒後に 1 回だけ退避される（ADR-011）。それが終わってから測る
    let t = Instant::now();
    while !full_retry(ed, "E114 recovery")?.recovery_settled() {
        if t.elapsed() > Duration::from_secs(15) {
            return Err("the unsaved 10 MB tab was not backed up within 15 s".into());
        }
        sleep(Duration::from_millis(100));
    }
    sleep(Duration::from_millis(500));
    let cpu0 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    sleep(Duration::from_secs(IDLE_SECS));
    let cpu1 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    let f1 = full_retry(ed, "E114 end")?;
    let ms = idle_verdict(cpu1.saturating_sub(cpu0), f1.syntax_pending())?;
    Ok(format!(
        "idle {IDLE_SECS} s after E113: syntax.pending false (was {:?} at the start), CPU +{ms:.2} ms (<= {IDLE_CPU_MAX_MS} ms)",
        f0.syntax_pending()
    ))
}

// ---------------------------------------------------------------------------------------------
// 実行

type StepFn = fn(&mut Ed, &mut St) -> R;

/// ライトで実行するステップ（E103 以外）
fn light_table() -> [(&'static str, StepFn); 14] {
    [
        ("E100", e100),
        ("E101", e101),
        ("E102", e102),
        ("E104", e104),
        ("E105", e105),
        ("E106", e106),
        ("E107", e107),
        ("E108", e108),
        ("E109", e109),
        ("E110", e110),
        ("E111", e111),
        ("E112", e112),
        ("E113", e113),
        ("E114", e114),
    ]
}

/// 開発用：`ULIDE_PERF_SYNTAX_STEPS=E100,E105` で一部のステップだけ実行する（前のステップに依存するものは先に含めること）
fn wanted(only: &Option<String>, id: &str) -> bool {
    only.as_deref()
        .is_none_or(|o| o.split(',').any(|x| x.trim() == id))
}

/// IDE を（ダーク → ライトの順に）起動し直して E100〜E114 を実行する。起動・probe ができない場合は Err（終了コード 2）
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    fixtures::ensure_syntax_files()?;
    let only = std::env::var("ULIDE_PERF_SYNTAX_STEPS").ok();
    let mut steps = Vec::new();
    if wanted(&only, "E103") {
        let mut ed = Ed::launch_env(exe, shots, &[(THEME_ENV, "dark")])?;
        ed.theme = &DARK;
        need_syntax(&ed)?;
        let mut st = St::default();
        steps.push(ed.step("E103", |ed| e103(ed, &mut st)));
        ed.finish();
    }
    let mut ed = Ed::launch_env(exe, shots, &[(THEME_ENV, "light")])?;
    ed.theme = &LIGHT;
    need_syntax(&ed)?;
    let mut st = St::default();
    for (id, f) in light_table() {
        if wanted(&only, id) {
            steps.push(ed.step(id, |ed| f(ed, &mut st)));
        }
    }
    ed.finish();
    steps.sort_by_key(|s| s.id);
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Panels;
    use crate::probe::Probe;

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

    /// 矩形に `bg` を敷き、中に芯の色の太い縦線と、背景との混ざりのにじみを描く
    fn glyph_shot(bg: u32, ink: u32, r: Rect) -> Shot {
        let mix = |a: u32, b: u32| {
            [16, 8, 0]
                .iter()
                .map(|&s| ((((a >> s) & 0xFF) + ((b >> s) & 0xFF)) / 2) << s)
                .sum::<u32>()
        };
        shot(r.2 + 20, r.3 + 20, |x, y| {
            let inside = x >= r.0 && x < r.2 && y >= r.1 && y < r.3;
            match (inside, x - r.0) {
                (true, dx) if dx % 4 == 1 || dx % 4 == 2 => ink,
                (true, dx) if dx % 4 == 0 || dx % 4 == 3 => mix(ink, bg),
                _ => bg,
            }
        })
    }

    #[test]
    fn syntax_colours_match_the_screen_spec() {
        let (l, d) = (palette(&LIGHT), palette(&DARK));
        assert_eq!(
            l.cands,
            [0x1F1F1F, 0x0000FF, 0xA31515, 0x811F3F, 0x008000, 0x098658]
        );
        assert_eq!(
            d.cands,
            [0xD4D4D4, 0x569CD6, 0xCE9178, 0xD7BA7D, 0x6A9955, 0xB5CEA8]
        );
        assert_eq!(l.bgs, vec![0xFFFFFF, 0xF5F7FA, 0xADD6FF]);
        assert_eq!(d.bgs, vec![0x1E1E1E, 0x2A2A2A, 0x264F78]);
        assert_eq!(l.ignore, vec![0x000000]);
    }

    #[test]
    fn classify_returns_each_candidate_in_both_themes() {
        for theme in [&LIGHT, &DARK] {
            let pal = palette(theme);
            for (i, &c) in pal.cands.iter().enumerate() {
                let r = (30, 10, 70, 27);
                let s = glyph_shot(theme.bg, c, r);
                let j = classify(&s, r, &pal).expect("ink");
                assert_eq!(j.kind, Kind::ALL[i], "theme bg {:06X} cand {i}", theme.bg);
                assert_eq!(j.mean, c);
                assert!(j.core > 0 && j.ink >= j.core);
            }
        }
    }

    #[test]
    fn classify_ignores_background_variants_and_the_caret() {
        let pal = palette(&LIGHT);
        let r = (0, 0, 40, 17);
        // 現在行の背景・選択の背景・ちょうどキャレットの色だけ：文字の画素なし
        for c in [0xFFFFFF, 0xF5F7FA, 0xADD6FF, 0x000000] {
            assert_eq!(classify(&shot(50, 20, |_, _| c), r, &pal), None, "{c:06X}");
        }
        // キャレット（黒）の細い線が keyword の文字の隣にあっても、keyword になる
        let s = shot(50, 20, |x, y| {
            if x == 5 {
                0x000000
            } else if (10..30).contains(&x) && y < 17 {
                0x0000FF
            } else {
                0xFFFFFF
            }
        });
        assert_eq!(classify(&s, r, &pal).map(|j| j.kind), Some(Kind::Keyword));
        // 選択の背景の上の文字
        let s = shot(50, 20, |x, _| {
            if (10..30).contains(&x) {
                0xA31515
            } else {
                0xADD6FF
            }
        });
        assert_eq!(classify(&s, r, &pal).map(|j| j.kind), Some(Kind::Str));
    }

    #[test]
    fn classify_uses_the_core_not_the_fringe() {
        // 芯は comment の緑、にじみ（背景との中間）は number の緑に近い色でも、芯で決まる
        let pal = palette(&LIGHT);
        let s = shot(60, 20, |x, _| match x {
            10..=12 => 0x008000,
            13 | 9 => 0x80C080, // 薄いにじみ（number の 098658 に近づく側）
            _ => 0xFFFFFF,
        });
        let j = classify(&s, (0, 0, 60, 20), &pal).expect("ink");
        assert_eq!(j.kind, Kind::Comment);
        assert_eq!(j.mean, 0x008000);
    }

    #[test]
    fn row_mask_marks_the_colours_present() {
        let pal = palette(&LIGHT);
        let s = shot(100, 20, |x, _| match x {
            0..=9 => 0x0000FF,
            10..=19 => 0x008000,
            20..=22 => 0x098658, // 3 画素幅 × 20 行（足りる）
            _ => 0xFFFFFF,
        });
        let m = row_mask(&s, (0, 0, 100, 20), &pal);
        assert_eq!(m, 0b10_0010 | 0b01_0000, "keyword + comment + number bits");
        // 1〜2 画素しか無い色は出ていないことにする
        let s2 = shot(
            100,
            20,
            |x, y| if x == 3 && y < 2 { 0xA31515 } else { 0xFFFFFF },
        );
        assert_eq!(row_mask(&s2, (0, 0, 100, 20), &pal), 0);
        assert_eq!(first_mask_diff(&[1, 2, 3], &[1, 2, 3]), None);
        assert_eq!(first_mask_diff(&[1, 2, 3], &[1, 9, 3]), Some((1, 2, 9)));
        assert_eq!(first_mask_diff(&[1, 2], &[1, 2, 7]), Some((2, 0, 7)));
    }

    #[test]
    fn rect_diff_counts_differing_pixels() {
        let a = shot(20, 10, |_, _| 0xFFFFFF);
        let b = shot(20, 10, |x, y| if x == 3 && y < 4 { 0 } else { 0xFFFFFF });
        assert_eq!(rect_diff(&a, &b, (0, 0, 20, 10)), 4);
        assert_eq!(rect_diff(&a, &b, (5, 0, 20, 10)), 0);
        let c = shot(21, 10, |_, _| 0xFFFFFF);
        assert_eq!(rect_diff(&a, &c, (0, 0, 20, 10)), usize::MAX);
    }

    #[test]
    fn token_rect_is_inside_the_token_columns() {
        let g = geo(); // 125%
        let (x0, y0, x1, y1) = token_rect(&g, 2, 12, 5);
        let left = g.px(g.p.text_left + 12.0 * CHAR_W);
        let right = g.px(g.p.text_left + 17.0 * CHAR_W);
        assert!(
            x0 > left && x1 < right && x0 < x1,
            "{x0} {x1} {left} {right}"
        );
        // 縦は行全体
        assert_eq!(y0, g.px(g.row_top(2)));
        assert_eq!(y1, g.px(g.row_top(3)));
        // 1 桁のトークンにも幅がある
        let (a, _, b, _) = token_rect(&g, 0, 8, 1);
        assert!(b - a >= 5, "{a} {b}");
        // 行全体
        let (a, _, b, _) = row_rect(&g, 0);
        assert_eq!(a, g.px(g.p.text_left));
        assert_eq!(b, g.px(g.text_right()));
    }

    #[test]
    fn judge_checks_expected_colours_per_token() {
        let g = geo();
        let pal = palette(&LIGHT);
        let t = [
            Tok {
                row: 0,
                col: 0,
                len: 2,
                kind: Kind::Keyword,
            },
            Tok {
                row: 1,
                col: 12,
                len: 5,
                kind: Kind::Str,
            },
            Tok {
                row: 2,
                col: 3,
                len: 4,
                kind: Kind::Plain,
            },
        ];
        let paint = |wrong: bool| {
            let rects: Vec<(Rect, u32)> = vec![
                (token_rect(&g, 0, 0, 2), 0x0000FF),
                (
                    token_rect(&g, 1, 12, 5),
                    if wrong { 0x008000 } else { 0xA31515 },
                ),
                (token_rect(&g, 2, 3, 4), 0x1F1F1F),
            ];
            shot(g.w, g.h, |x, y| {
                rects
                    .iter()
                    .find(|(r, _)| x >= r.0 && x < r.2 && y >= r.1 && y < r.3 && (x + y) % 2 == 0)
                    .map_or(0xFFFFFF, |&(_, c)| c)
            })
        };
        assert_eq!(judge(&paint(false), &g, 1, &t, &pal), Ok((3, 0)));
        let e = judge(&paint(true), &g, 1, &t, &pal).unwrap_err();
        assert!(
            e.contains("1 of 3") && e.contains("L2:12 want string got comment"),
            "{e}"
        );
        // 表示外の行は飛ばして数える。全部が表示外なら失敗
        let mut far = t.to_vec();
        far.push(Tok {
            row: 100_000,
            col: 0,
            len: 2,
            kind: Kind::Keyword,
        });
        assert_eq!(judge(&paint(false), &g, 1, &far, &pal), Ok((3, 1)));
        assert_eq!(
            judge(&paint(false), &g, 1, &far[3..], &pal),
            Err("no token row was visible".to_string())
        );
        // 何も描かれていなければ「文字の画素なし」
        let blank = shot(g.w, g.h, |_, _| 0xFFFFFF);
        assert!(
            judge(&blank, &g, 1, &t, &pal)
                .unwrap_err()
                .contains("no text pixels")
        );
    }

    #[test]
    fn background_check_names_the_theme() {
        let g = geo();
        let (x, y) = (g.px(g.text_right() - 40.0), g.px(g.row_mid(5)));
        let ok = shot(g.w, g.h, |_, _| 0x1E1E1E);
        assert!(check_bg(&ok, &g, &DARK).is_ok());
        let e = check_bg(&ok, &g, &LIGHT).unwrap_err();
        assert!(
            e.contains("light") && e.contains("1E1E1E") && e.contains(THEME_ENV),
            "{e}"
        );
        let cur = shot(g.w, g.h, |a, b| if (a, b) == (x, y) { 0xF5F7FA } else { 0 });
        assert!(check_bg(&cur, &g, &LIGHT).is_ok());
    }

    /// 文書の `row` 行目の `col`・文字数が、準備ファイルの本文の指定の文字列と一致する
    fn text_at(doc: &str, row: usize, col: usize, len: usize) -> String {
        doc.split('\n')
            .nth(row)
            .map(|l| l.chars().skip(col).take(len).collect())
            .unwrap_or_default()
    }

    #[test]
    fn token_tables_point_at_the_fixture_text() {
        for &(row, col, text, _) in AC035_TOKS {
            assert_eq!(text_at(fixtures::AC035, row, col, text.len()), text);
        }
        let long = fixtures::long_line();
        for &(row, col, text, _) in LONG_TOKS {
            assert_eq!(text_at(&long, row, col, text.len()), text);
        }
        for &(row, col, text, _) in TYPED_TOKS {
            assert_eq!(text_at(TYPED_LINE, row, col, text.len()), text);
        }
        // 契約の E100 の期待：fn=keyword・"abc"=string・'x'=char・// comment=comment・12345=number・8・9 行目=comment・main・s=fg
        let kind_of = |text: &str| AC035_TOKS.iter().find(|t| t.2 == text).map(|t| t.3);
        assert_eq!(kind_of("fn"), Some(Kind::Keyword));
        assert_eq!(kind_of("\"abc\""), Some(Kind::Str));
        assert_eq!(kind_of("'x'"), Some(Kind::Char));
        assert_eq!(kind_of("// comment"), Some(Kind::Comment));
        assert_eq!(kind_of("12345"), Some(Kind::Number));
        assert_eq!(kind_of("/* a"), Some(Kind::Comment));
        assert_eq!(kind_of("b */"), Some(Kind::Comment));
        assert_eq!(kind_of("main"), Some(Kind::Plain));
        assert_eq!(kind_of("s"), Some(Kind::Plain));
        // E101 はすべてプレーン
        assert!(toks(AC035_TOKS, true).iter().all(|t| t.kind == Kind::Plain));
    }

    #[test]
    fn edit_tokens_point_at_let_and_numbers() {
        let base = fixtures::edit_base();
        let all = edit_toks(base_kinds, no_shift);
        assert_eq!(all.len(), 2 * fixtures::EDIT_BASE_LINES);
        for t in &all {
            let s = text_at(&base, t.row, t.col, t.len);
            match t.kind {
                Kind::Keyword => assert_eq!(s, "let"),
                Kind::Number => {
                    assert!(s.len() == 2 && s.chars().all(|c| c.is_ascii_digit()), "{s}")
                }
                k => panic!("unexpected {k:?}"),
            }
        }
        // E105：1 行目に `/*` を足すと 1 行目だけ 2 桁ずれる
        let doc = insert_at(&base, 0, 0, "/*");
        let shifted = edit_toks(
            |_| (Kind::Comment, Kind::Comment),
            |r| if r == 0 { 2 } else { 0 },
        );
        assert_eq!(text_at(&doc, 0, shifted[0].col, 3), "let");
        assert_eq!(text_at(&doc, 0, shifted[1].col, 2), "01");
        assert_eq!(text_at(&doc, 7, shifted[15].col, 2), "08");
    }

    #[test]
    fn insert_at_edits_one_line() {
        assert_eq!(insert_at("ab\ncd\nef", 1, 1, "XY"), "ab\ncXYd\nef");
        assert_eq!(insert_at("ab\ncd", 1, 2, "!"), "ab\ncd!");
        assert_eq!(insert_at("ab\ncd", 0, 0, "\"\nabc"), "\"\nabcab\ncd");
        let base = fixtures::edit_base();
        // E106：10 行目の行末（20 桁目）
        let e = insert_at(&insert_at(&base, 0, 0, "/*"), 9, 20, "*/");
        assert_eq!(e.split('\n').nth(9), Some("let v10 = 10; // c10*/"));
    }

    #[test]
    fn e108_expectations_follow_the_inserted_lines() {
        let base = fixtures::edit_base();
        let doc = insert_at(&base, 4, 0, "\"\nabc");
        let lines: Vec<&str> = doc.split('\n').collect();
        assert_eq!(lines.len(), fixtures::EDIT_BASE_LINES + 1);
        assert_eq!(lines[4], "\"");
        assert_eq!(lines[5], "abclet v05 = 05; // c05");
        assert_eq!(lines[6], "let v06 = 06; // c06");
        // e108 が作る期待と同じ変換（5 行目を外し、4 以上の行を 1 つ後ろへ。元の 5 行目だけ 3 桁ずれる）
        let kinds = |r: usize| {
            if r < 4 {
                (Kind::Keyword, Kind::Number)
            } else {
                (Kind::Str, Kind::Str)
            }
        };
        let shift = |r: usize| if r == 4 { 3 } else { 0 };
        let t: Vec<Tok> = edit_toks(kinds, shift)
            .into_iter()
            .filter(|t| t.row != 4)
            .map(|mut t| {
                if t.row >= 4 {
                    t.row += 1;
                }
                t
            })
            .collect();
        for t in &t {
            let s = text_at(&doc, t.row, t.col, t.len);
            if t.kind == Kind::Number || t.kind == Kind::Str && t.len == 2 {
                assert!(
                    s.chars().all(|c| c.is_ascii_digit()),
                    "row {} col {}: {s}",
                    t.row,
                    t.col
                );
            } else {
                assert_eq!(s, "let", "row {} col {}", t.row, t.col);
            }
        }
        assert!(
            t.iter()
                .filter(|t| t.row == 5)
                .all(|t| t.col == 3 || t.col == 13)
        );
    }

    #[test]
    fn idle_verdict_boundaries() {
        assert_eq!(idle_verdict(0, Some(false)), Ok(0.0));
        assert_eq!(idle_verdict(50_000, Some(false)), Ok(5.0)); // 5 ms ちょうどは合格
        assert!(
            idle_verdict(50_001, Some(false))
                .unwrap_err()
                .contains("CPU time")
        );
        assert!(idle_verdict(0, Some(true)).unwrap_err().contains("pending"));
        assert!(idle_verdict(0, None).unwrap_err().contains("no `syntax`"));
    }

    #[test]
    fn step_table_covers_e100_to_e114() {
        let mut ids: Vec<&str> = light_table().iter().map(|t| t.0).collect();
        ids.push("E103");
        ids.sort_unstable();
        assert_eq!(ids, IDS.to_vec());
        assert!(wanted(&None, "E100"));
        let only = Some("E105, E106".to_string());
        assert!(wanted(&only, "E106") && !wanted(&only, "E107"));
    }
}
