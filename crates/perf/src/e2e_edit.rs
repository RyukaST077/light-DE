//! `ulide-perf e2e --only edit`：E20〜E34（specs/002-text-editing-basics/contracts/perf-cli.md §1）。
//!
//! 内容は `KEYEVENTF_UNICODE` の入力で作り、各操作の 200 ms 後に `EditorProbe`（probe.rs）で状態の要約（内容のハッシュ・
//! カーソル・選択・先頭行・本文の位置）を得て、必要なものは画面の取り込みの画素でも判定する。
//! 判定は単位 #1 の E2E と同じく、複数点の多数決と最大約 1 秒の取り直しで頑健にする。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::capture::{self, Shot, TOL, Theme};
use crate::e2e::{Step, client_info, vote, vote_ok};
use crate::input;
use crate::layout::{self, Panels};
use crate::probe::{Probe, ProbeWindow, fnv1a};
use crate::proc::{self, Ide};

/// 100% のときの桁の幅（DIP。Cascadia Mono 11pt）。クリック位置の見当にだけ使う
pub const DIGIT_W_100: f64 = 8.59;
/// 縦・横のスクロールバーの太さ（DIP）
const SCROLLBAR: f64 = 10.0;
/// 操作の後に待つ時間
const AFTER_ACTION: Duration = Duration::from_millis(200);
/// 取り直しの間隔と回数
const RETRY_GAP: Duration = Duration::from_millis(150);
const ATTEMPTS: usize = 6;

// ---------------------------------------------------------------------------------------------
// 幾何（クライアント内の DIP とプローブの値から）

/// エディタの見え方。`l,t,r,b` は編集ビュー（エディタの矩形を 1 DIP 内側へ縮めたもの）の DIP
#[derive(Debug, Clone, Copy)]
pub struct EGeo {
    pub ox: i32,
    pub oy: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f64,
    pub p: Probe,
    pub l: f64,
    pub t: f64,
    pub r: f64,
    pub b: f64,
}

impl EGeo {
    /// `info` は `e2e::client_info` の（クライアント左上の画面 x, y、幅、高さ、DPI 倍率）
    pub fn new(info: (i32, i32, i32, i32, f32), p: &Probe, panels: &Panels) -> EGeo {
        let (ox, oy, w, h, scale) = info;
        let sc = f64::from(scale);
        let lay = layout::layout(
            (f64::from(w) / sc) as f32,
            (f64::from(h) / sc) as f32,
            panels,
        );
        let e = lay.editor;
        EGeo {
            ox,
            oy,
            w,
            h,
            scale: sc,
            p: *p,
            l: f64::from(e.x) + 1.0,
            t: f64::from(e.y) + 1.0,
            r: f64::from(e.x + e.w) - 1.0,
            b: f64::from(e.y + e.h) - 1.0,
        }
    }

    /// DIP → クライアント内の画素
    pub fn px(&self, dip: f64) -> i32 {
        (dip * self.scale).round() as i32
    }

    /// 本文の右端（縦スクロールバーの左）
    pub fn text_right(&self) -> f64 {
        self.r - SCROLLBAR
    }

    /// 見えている行数（本文の高さ＝ビューの高さ − 横スクロールバー）
    pub fn visible_rows(&self) -> u64 {
        ((self.b - SCROLLBAR - self.t) / self.p.line_h)
            .floor()
            .max(0.0) as u64
    }

    /// PageDown／PageUp の移動行数
    pub fn page(&self) -> u64 {
        page_rows(self.b - self.t, self.p.line_h)
    }

    /// 表示の i 行目（0 始まり）の上端（クライアントの DIP）
    pub fn row_top(&self, i: u64) -> f64 {
        self.p.text_top + i as f64 * self.p.line_h
    }

    /// 表示の i 行目の縦の中央（DIP）
    pub fn row_mid(&self, i: u64) -> f64 {
        self.row_top(i) + self.p.line_h / 2.0
    }

    /// 行の上端の 1 画素内側と下端の 2 画素内側（文字の上下の余白＝背景だけの画素の行）
    pub fn row_edge_ys(&self, i: u64) -> [i32; 2] {
        let (a, b) = (
            self.px(self.row_top(i)) + 1,
            self.px(self.row_top(i + 1)) - 2,
        );
        [a.clamp(0, self.h - 1), b.clamp(0, self.h - 1)]
    }

    fn clamp_pt(&self, x: i32, y: i32) -> (i32, i32) {
        (x.clamp(0, self.w - 1), y.clamp(0, self.h - 1))
    }

    /// 行 i の上下の余白の画素のうち、本文の左端から `offsets`（DIP）の x にある点
    pub fn text_pts(&self, i: u64, offsets: &[f64]) -> Vec<(i32, i32)> {
        let ys = self.row_edge_ys(i);
        ys.iter()
            .flat_map(|&y| {
                offsets
                    .iter()
                    .map(move |&o| (self.px(self.p.text_left + o), y))
            })
            .map(|(x, y)| self.clamp_pt(x, y))
            .collect()
    }

    /// 行 i の文字が届かない右側（本文の右端の手前）の点。行全体の背景（現在行）の判定に使う
    pub fn right_pts(&self, i: u64) -> Vec<(i32, i32)> {
        let offs: Vec<f64> = (0..5)
            .map(|k| self.text_right() - 30.0 - f64::from(k) * 12.0 - self.p.text_left)
            .collect();
        self.text_pts(i, &offs)
    }

    /// 行 i のガター（行番号の欄）の画素の矩形 [x0,x1) × [y0,y1)
    pub fn gutter_rect(&self, i: u64) -> (i32, i32, i32, i32) {
        (
            self.px(self.l),
            self.px(self.row_top(i)),
            self.px(self.p.text_left),
            self.px(self.row_top(i + 1)),
        )
    }

    /// 本文の行 i の画素の矩形のうち、`x0..x1`（本文の左端からの DIP）の範囲
    pub fn text_rect(&self, i: u64, x0: f64, x1: f64) -> (i32, i32, i32, i32) {
        (
            self.px(self.p.text_left + x0),
            self.px(self.row_top(i)),
            self.px(self.p.text_left + x1),
            self.px(self.row_top(i + 1)),
        )
    }

    /// DIP → 画面の物理ピクセル
    pub fn screen(&self, x: f64, y: f64) -> (i32, i32) {
        input::dip_to_screen((self.ox, self.oy), self.scale as f32, x, y)
    }
}

/// PageDown／PageUp の行数：`max(1, floor(本文の高さ / 行の高さ) − 1)`。`view_h` は横スクロールバーを含むビューの高さ（DIP）
pub fn page_rows(view_h: f64, line_h: f64) -> u64 {
    let text_h = view_h - SCROLLBAR;
    ((text_h / line_h).floor() as i64 - 1).max(1) as u64
}

// ---------------------------------------------------------------------------------------------
// 画素の判定

fn dist(a: u32, b: u32) -> i32 {
    [16, 8, 0]
        .iter()
        .map(|&s| (((a >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).abs())
        .sum()
}

fn max_diff(a: u32, b: u32) -> u32 {
    [16, 8, 0]
        .iter()
        .map(|&s| (((a >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).unsigned_abs())
        .max()
        .unwrap_or(0)
}

/// 矩形内で、どの背景色（`bgs`）からも各成分の差が `thr` を超える画素（文字の画素）の数
pub fn ink_count(s: &Shot, r: (i32, i32, i32, i32), bgs: &[u32], thr: u32) -> usize {
    let (x0, y0, x1, y1) = r;
    let mut n = 0;
    for y in y0.max(0)..y1.min(s.h) {
        for x in x0.max(0)..x1.min(s.w) {
            let p = s.pixel(x, y);
            if bgs.iter().all(|&b| max_diff(p, b) > thr) {
                n += 1;
            }
        }
    }
    n
}

/// 矩形内で、背景色（`bgs`）から最も遠い画素の色。`min_dist`（成分差の合計）に届かなければ None（文字が無い）
pub fn extreme_ink(s: &Shot, r: (i32, i32, i32, i32), bgs: &[u32], min_dist: i32) -> Option<u32> {
    let (x0, y0, x1, y1) = r;
    let mut best: Option<(i32, u32)> = None;
    for y in y0.max(0)..y1.min(s.h) {
        for x in x0.max(0)..x1.min(s.w) {
            let p = s.pixel(x, y);
            let d = bgs.iter().map(|&b| dist(p, b)).min().unwrap_or(0);
            if d >= min_dist && best.is_none_or(|(bd, _)| d > bd) {
                best = Some((d, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// `p` に最も近い候補の添字
pub fn nearest(p: u32, cands: &[u32]) -> usize {
    cands
        .iter()
        .enumerate()
        .min_by_key(|&(_, &c)| dist(p, c))
        .map_or(0, |(i, _)| i)
}

/// 矩形内で彩度（最大成分 − 最小成分）が `min_chroma` 以上の画素の数（カラー絵文字の検出。文字色・背景色は無彩色）
pub fn chroma_count(s: &Shot, r: (i32, i32, i32, i32), min_chroma: u32) -> usize {
    let (x0, y0, x1, y1) = r;
    let mut n = 0;
    for y in y0.max(0)..y1.min(s.h) {
        for x in x0.max(0)..x1.min(s.w) {
            let p = s.pixel(x, y);
            let ch = [(p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF];
            let (mx, mn) = (
                *ch.iter().max().unwrap_or(&0),
                *ch.iter().min().unwrap_or(&0),
            );
            if mx - mn >= min_chroma {
                n += 1;
            }
        }
    }
    n
}

// ---------------------------------------------------------------------------------------------
// 期待値（純粋関数）

/// E22 のキーと期待するカーソル（行, 列）。列が None のものは行だけ見る（PageDown／PageUp は列の維持が実装の判断）
pub fn e22_expect(
    start_line: u64,
    page: u64,
    last_line: u64,
) -> Vec<(&'static str, u64, Option<u64>)> {
    let after_down = start_line + 1;
    let pd = (after_down + page).min(last_line);
    vec![
        ("Down", after_down, Some(1)),
        ("Right", after_down, Some(2)),
        ("End", after_down, Some(9)),
        ("Home", after_down, Some(1)),
        ("PageDown", pd, None),
        ("PageUp", pd.saturating_sub(page).max(1), None),
        ("Ctrl+End", last_line, Some(9)),
        ("Ctrl+Home", 1, Some(1)),
        ("Up", 1, Some(1)),
    ]
}

/// E29 で入力する本文：が（か＋U+3099）・👍🏽・👨‍👩‍👧・漢・字 の 5 書記素（UTF-8 で 38 バイト）
pub const E29_TEXT: &str =
    "\u{304B}\u{3099}\u{1F44D}\u{1F3FD}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{6F22}\u{5B57}";
/// E30：BackSpace を 1 回押すごとに減るバイト数（字・漢・👨‍👩‍👧・👍🏽・が）
pub const E30_DELTAS: [u64; 5] = [3, 3, 18, 8, 6];

/// E27 で「新しい行の先頭がタブ 1 つ」として受け入れる行の内容（自動インデントで空白が先にある場合を含む）
pub const E27_VARIANTS: [&str; 3] = ["\tbar", "    \tbar", "        \tbar"];

/// E31：ガターの幅の変化。`small` は 99→100 行、`big` は 999→1000 行の本文の左端の移動量（DIP）。
/// 1,000 行へ増える境目で 1 桁分（5〜13 DIP）右へ移り、99→100 行では移らない（最小 3 桁：data-model §6.2）か、
/// 1 桁分移る（最小 2 桁の解釈）ことを合格とする。
pub fn gutter_shift_ok(small: f64, big: f64) -> bool {
    let digit = |v: f64| (5.0..=13.0).contains(&v);
    digit(big) && (small.abs() < 0.5 || digit(small))
}

// ---------------------------------------------------------------------------------------------
// 実行コンテキスト

struct Settled {
    ok: bool,
    detail: String,
    probe: Option<Probe>,
    shot: Option<Shot>,
}

struct Ed<'a> {
    ide: Ide,
    win: ProbeWindow,
    theme: &'static Theme,
    panels: Panels,
    shots: Option<&'a Path>,
    /// E26 の直前の内容のハッシュ（E28 の Undo の目標）
    h_before_e26: Option<u64>,
    /// E27 の直後の内容のハッシュ（E28 の Redo の目標）
    h_after_e27: Option<u64>,
}

impl Ed<'_> {
    fn hwnd(&self) -> HWND {
        self.ide.hwnd
    }

    fn prep(&self) -> bool {
        input::ensure_foreground(self.hwnd())
    }

    fn probe(&self, line: usize) -> Option<Probe> {
        self.win.probe(self.hwnd(), line)
    }

    fn snap(&self) -> Option<Shot> {
        let (ox, oy, w, h, _) = client_info(self.hwnd())?;
        capture::capture(ox, oy, w, h)
    }

    fn geo(&self, p: &Probe) -> Option<EGeo> {
        Some(EGeo::new(client_info(self.hwnd())?, p, &self.panels))
    }

    fn fail(&self, id: &'static str, why: &str) -> Step {
        Step {
            id,
            pass: false,
            detail: why.to_string(),
        }
    }

    /// 200 ms 待ち → probe（行 `line`）→ 判定。不合格なら 150 ms 間隔で最大 5 回取り直す（再描画・入力の消化の遅れ対策）
    fn settle(
        &self,
        line: usize,
        want_shot: bool,
        mut f: impl FnMut(&Probe, &EGeo, Option<&Shot>) -> (bool, String),
    ) -> Settled {
        sleep(AFTER_ACTION);
        let mut out = Settled {
            ok: false,
            detail: "probe did not answer".into(),
            probe: None,
            shot: None,
        };
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                sleep(RETRY_GAP);
            }
            let Some(p) = self.probe(line) else {
                continue;
            };
            let Some(g) = self.geo(&p) else {
                out.detail = "client area unavailable".into();
                continue;
            };
            let shot = if want_shot { self.snap() } else { None };
            if want_shot && shot.is_none() {
                out.detail = "screen capture failed".into();
                continue;
            }
            let (ok, detail) = f(&p, &g, shot.as_ref());
            out = Settled {
                ok,
                detail,
                probe: Some(p),
                shot,
            };
            if ok {
                break;
            }
        }
        out
    }

    fn finish(&self, id: &'static str, s: Settled) -> Step {
        if let (Some(dir), Some(shot)) = (self.shots, &s.shot) {
            let _ = shot.save_bmp(&dir.join(format!("{id}.bmp")));
        }
        Step {
            id,
            pass: s.ok,
            detail: s.detail,
        }
    }

    /// 内容を空にする（Ctrl+A → Delete）
    fn clear(&self) -> bool {
        input::key(VK_A, true, false);
        input::key(VK_DELETE, false, false);
        self.settle(0, false, |p, _, _| {
            (
                p.len == 0 && p.lines == 1,
                format!("len {}, lines {}", p.len, p.lines),
            )
        })
        .ok
    }

    /// エディタに入力が届く状態にする：'x' を打って届かなければ F6（フォーカスの移動）を 1 回押す。内容は空に戻す
    fn focus_editor(&self) -> bool {
        input::type_text("x");
        let landed = |s: &Settled| s.probe.is_some_and(|p| p.len == 1);
        let mut s = self.settle(0, false, |p, _, _| (p.len == 1, String::new()));
        if !landed(&s) {
            input::tap(VK_F6);
            input::type_text("x");
            s = self.settle(0, false, |p, _, _| (p.len == 1, String::new()));
        }
        landed(&s) && self.clear()
    }

    fn hash_detail(p: &Probe) -> String {
        format!(
            "hash {:016x}, cursor ({},{}), lines {}",
            p.hash, p.line, p.col, p.lines
        )
    }

    // ---------------------------------------------------------------- E20

    fn e20(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E20", "could not bring the window to the foreground");
        }
        if !self.focus_editor() {
            return self.fail(
                "E20",
                "typed characters did not reach the editor (also tried F6 once)",
            );
        }
        input::type_text("abc");
        input::key(VK_BACK, false, false);
        input::key(VK_HOME, false, false);
        input::key(VK_DELETE, false, false);
        let want = fnv1a(b"b");
        let bgs = [self.theme.current_line, self.theme.bg];
        let s = self.settle(0, true, |p, g, shot| {
            let ink = shot.map_or(0, |s| {
                // キャレット（左端 ≈ 3 DIP）を避けて 'b' の丸みの部分を見る
                ink_count(s, g.text_rect(0, 3.0, 9.0), &bgs, 60)
            });
            (
                p.hash == want && (p.line, p.col) == (1, 1) && ink >= 2,
                format!(
                    "{} (want {:016x}, cursor (1,1)), glyph pixels near text left {ink} (need >=2)",
                    Self::hash_detail(p),
                    want
                ),
            )
        });
        self.finish("E20", s)
    }

    // ---------------------------------------------------------------- E21

    fn e21(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E21", "could not bring the window to the foreground");
        }
        input::key(VK_A, true, false);
        input::key(VK_DELETE, false, false);
        let text: Vec<String> = (1..=100).map(|i| format!("line {i:03}")).collect();
        input::type_text(&text.join("\n"));
        sleep(Duration::from_millis(300));
        input::key(VK_HOME, true, false);
        let t = self.theme;
        let bgs = [t.current_line, t.bg];
        let s = self.settle(0, true, |p, g, shot| {
            let mut d = format!(
                "lines {} (want 100), cursor ({},{}) (want (1,1)), top {}",
                p.lines, p.line, p.col, p.top
            );
            let mut ok = p.lines == 100 && (p.line, p.col) == (1, 1);
            if let Some(s) = shot {
                let ink = ink_count(s, g.gutter_rect(0), &bgs, 60);
                let v = vote(s, &g.right_pts(0), t.current_line, TOL);
                d.push_str(&format!(
                    ", gutter glyph pixels {ink} (need >=2), row 1 background=current_line {}/{}",
                    v.0, v.1
                ));
                ok &= ink >= 2 && vote_ok(v);
            }
            (ok, d)
        });
        self.finish("E21", s)
    }

    // ---------------------------------------------------------------- E22

    fn press(name: &str) {
        match name {
            "Down" => input::key(VK_DOWN, false, false),
            "Up" => input::key(VK_UP, false, false),
            "Right" => input::key(VK_RIGHT, false, false),
            "End" => input::key(VK_END, false, false),
            "Home" => input::key(VK_HOME, false, false),
            "PageDown" => input::key(VK_NEXT, false, false),
            "PageUp" => input::key(VK_PRIOR, false, false),
            "Ctrl+End" => input::key(VK_END, true, false),
            "Ctrl+Home" => input::key(VK_HOME, true, false),
            other => unreachable!("unknown key {other}"),
        }
    }

    fn e22(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E22", "could not bring the window to the foreground");
        }
        let Some(p0) = self.probe(0) else {
            return self.fail("E22", "probe did not answer");
        };
        let Some(g0) = self.geo(&p0) else {
            return self.fail("E22", "client area unavailable");
        };
        let (page, last) = (g0.page(), p0.lines);
        let mut parts = Vec::new();
        let mut all = true;
        for (key, line, col) in e22_expect(p0.line, page, last) {
            Self::press(key);
            // PageDown／PageUp は表示行数の見積り（1 DIP の差など）に 1 行の余裕を持たせる
            let tol = u64::from(matches!(key, "PageDown" | "PageUp"));
            let s = self.settle(0, false, |p, _, _| {
                let ok = p.line.abs_diff(line) <= tol && col.is_none_or(|c| p.col == c);
                (ok, format!("({},{})", p.line, p.col))
            });
            all &= s.ok;
            let want = col.map_or(format!("{line},*"), |c| format!("{line},{c}"));
            parts.push(format!(
                "{key}->{} (want {want}){}",
                s.detail,
                if s.ok { "" } else { " NG" }
            ));
        }
        Step {
            id: "E22",
            pass: all,
            detail: format!(
                "page={page} rows (view {} rows); {}",
                g0.visible_rows(),
                parts.join(", ")
            ),
        }
    }

    // ---------------------------------------------------------------- E23

    fn e23(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E23", "could not bring the window to the foreground");
        }
        input::key(VK_HOME, true, false);
        for _ in 0..3 {
            input::key(VK_DOWN, false, true);
        }
        let t = self.theme;
        let offs = [4.0, 12.0, 20.0, 28.0, 36.0, 44.0, 52.0, 60.0];
        let s = self.settle(0, true, |p, g, shot| {
            let mut d = format!("sel [{},{}] (want [0,27])", p.sel.0, p.sel.1);
            let mut ok = p.sel == (0, 27);
            if let Some(s) = shot {
                for row in 0..3u64 {
                    let v = vote(s, &g.text_pts(row, &offs), t.selection, TOL);
                    d.push_str(&format!(", row {} selection {}/{}", row + 1, v.0, v.1));
                    ok &= vote_ok(v);
                }
            }
            (ok, d)
        });
        self.finish("E23", s)
    }

    // ---------------------------------------------------------------- E24

    fn e24(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E24", "could not bring the window to the foreground");
        }
        let Some(p0) = self.probe(0) else {
            return self.fail("E24", "probe did not answer");
        };
        let Some(g) = self.geo(&p0) else {
            return self.fail("E24", "client area unavailable");
        };
        if g.visible_rows() < 8 || p0.top != 1 {
            return self.fail(
                "E24",
                &format!(
                    "rows 5-8 are not all visible (rows {}, top {})",
                    g.visible_rows(),
                    p0.top
                ),
            );
        }
        // 3.25 桁目（最寄りの桁の境目は 3 桁目）を押し、同じ x で 3 行下まで引く
        let x = p0.text_left + 3.25 * DIGIT_W_100;
        let (x0, y0) = g.screen(x, g.row_mid(4));
        let (x1, y1) = g.screen(x, g.row_mid(7));
        input::mouse_down(x0, y0);
        input::mouse_glide(x0, y0, x1, y1, 8);
        input::mouse_up(x1, y1);
        let t = self.theme;
        let offs = [40.0, 46.0, 52.0, 58.0, 64.0];
        let s = self.settle(0, true, |p, g, shot| {
            let (a, b) = p.sel;
            // 5 行目の先頭は 36 バイト目（"line 001\n" が 9 バイト）。同じ列で 3 行下＝ちょうど 27 バイト後
            let mut ok = b.checked_sub(a) == Some(27) && (36..=44).contains(&a);
            let mut d = format!("sel [{a},{b}] (want [36+c, 63+c], c = column)");
            if let Some(s) = shot {
                for row in 4..7u64 {
                    let v = vote(s, &g.text_pts(row, &offs), t.selection, TOL);
                    d.push_str(&format!(", row {} selection {}/{}", row + 1, v.0, v.1));
                    ok &= vote_ok(v);
                }
            }
            (ok, d)
        });
        self.finish("E24", s)
    }

    // ---------------------------------------------------------------- E25

    fn e25(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E25", "could not bring the window to the foreground");
        }
        input::key(VK_HOME, true, false);
        sleep(Duration::from_millis(100));
        input::repeat(VK_DOWN, 49);
        sleep(Duration::from_millis(300));
        let t = self.theme;
        let s = self.settle(0, true, |p, g, shot| {
            let rows = g.visible_rows();
            let mut ok = (p.line, p.col) == (50, 1) && p.top <= 50 && 50 < p.top + rows.max(1);
            let mut d = format!(
                "cursor ({},{}) (want (50,1)), top {} (50 must be visible: {} rows)",
                p.line, p.col, p.top, rows
            );
            let Some(s) = shot else {
                return (ok, d);
            };
            if p.top > 50 || p.top == 0 {
                return (false, d);
            }
            let i = 50 - p.top;
            let v = vote(s, &g.right_pts(i), t.current_line, TOL);
            d.push_str(&format!(", row 50 background=current_line {}/{}", v.0, v.1));
            ok &= vote_ok(v);
            // 他の行は bg（上下の隣）
            for (name, j) in [("49", i.checked_sub(1)), ("51", Some(i + 1))] {
                if let Some(j) = j.filter(|&j| j < rows) {
                    let v = vote(s, &g.right_pts(j), t.bg, TOL);
                    d.push_str(&format!(", row {name} background=bg {}/{}", v.0, v.1));
                    ok &= vote_ok(v);
                }
            }
            // 行番号の色：背景から最も離れた画素が、現在行は line_number_current に、他の行は line_number に近い
            let bgs = [t.current_line, t.bg];
            let cands = [t.line_number_current, t.line_number];
            let cur = extreme_ink(s, g.gutter_rect(i), &bgs, 60).map(|c| nearest(c, &cands));
            d.push_str(&format!(", row 50 number color {}", number_kind(cur, 0)));
            ok &= cur == Some(0);
            if let Some(j) = i.checked_sub(1) {
                let other = extreme_ink(s, g.gutter_rect(j), &bgs, 60).map(|c| nearest(c, &cands));
                d.push_str(&format!(", row 49 number color {}", number_kind(other, 1)));
                ok &= other == Some(1);
            }
            (ok, d)
        });
        self.finish("E25", s)
    }

    // ---------------------------------------------------------------- E26 / E27

    fn e26(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E26", "could not bring the window to the foreground");
        }
        let Some(before) = self.probe(0) else {
            return self.fail("E26", "probe did not answer");
        };
        self.h_before_e26 = Some(before.hash);
        input::key(VK_END, true, false);
        input::type_text("\n    foo\n");
        let want_lines = before.lines + 2;
        let (indented, blank) = (fnv1a(b"    foo"), fnv1a(b"    "));
        let s = self.settle(want_lines as usize - 1, false, |p, _, _| {
            let last = self.probe(want_lines as usize);
            let mut d = format!(
                "lines {} (want {want_lines}), line {} is \"    foo\": {} (len {})",
                p.lines,
                want_lines - 1,
                p.line_hash == indented,
                p.line_len
            );
            let last_ok = last.is_some_and(|l| l.line_len == 4 && l.line_hash == blank);
            d.push_str(&format!(
                "; last line is 4 blanks (auto-indent): {} (len {:?})",
                last_ok,
                last.map(|l| l.line_len)
            ));
            (
                p.lines == want_lines && p.line_hash == indented && last_ok,
                d,
            )
        });
        self.finish("E26", s)
    }

    fn e27(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E27", "could not bring the window to the foreground");
        }
        let Some(before) = self.probe(0) else {
            return self.fail("E27", "probe did not answer");
        };
        input::type_text("\n\tbar\n");
        let want_lines = before.lines + 2;
        let s = self.settle(want_lines as usize - 1, false, |p, _, _| {
            // 「bar」の行は最後から 2 行目
            let hit = E27_VARIANTS
                .iter()
                .position(|v| fnv1a(v.as_bytes()) == p.line_hash);
            let ok = p.lines == want_lines && hit.is_some();
            let how = match hit {
                Some(0) => "tab only".to_string(),
                Some(i) => format!("{} leading spaces then tab (auto-indent kept)", i * 4),
                None => format!("no match (len {})", p.line_len),
            };
            (
                ok,
                format!("lines {} (want {want_lines}), bar line: {how}", p.lines),
            )
        });
        if s.ok || s.probe.is_some() {
            self.h_after_e27 = s.probe.map(|p| p.hash);
        }
        // 内容全体のハッシュは line 引数に依らない
        self.finish("E27", s)
    }

    // ---------------------------------------------------------------- E28

    fn e28(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E28", "could not bring the window to the foreground");
        }
        let (Some(h0), Some(h2)) = (self.h_before_e26, self.h_after_e27) else {
            return self.fail("E28", "E26/E27 did not record the content hashes");
        };
        // Ctrl+Z を 1.2 秒おきに（連続入力のまとめ：M-07 の 1 秒を越える）。目標のハッシュに戻るまで最大 8 回
        let mut seq = Vec::new();
        let mut undo_n = None;
        for n in 1..=8 {
            input::key(VK_Z, true, false);
            sleep(Duration::from_millis(1200));
            let Some(p) = self.probe(0) else {
                return self.fail("E28", "probe did not answer");
            };
            seq.push(p.hash);
            if p.hash == h0 {
                undo_n = Some(n);
                break;
            }
        }
        let Some(n) = undo_n else {
            return self.fail(
                "E28",
                &format!(
                    "8 Undo did not return to the content before E26 ({h0:016x}); hashes {}",
                    hex_list(&seq)
                ),
            );
        };
        let mut redo_hashes = Vec::new();
        for _ in 0..n {
            input::key(VK_Y, true, false);
            sleep(Duration::from_millis(1200));
            let Some(p) = self.probe(0) else {
                return self.fail("E28", "probe did not answer");
            };
            redo_hashes.push(p.hash);
        }
        let back = redo_hashes.last().copied();
        let distinct = seq.windows(2).all(|w| w[0] != w[1]);
        let ok = back == Some(h2) && distinct;
        Step {
            id: "E28",
            pass: ok,
            detail: format!(
                "Undo reached the content before E26 after {n} presses (contract says 3; M-07 starts a new Undo op at every Enter, so >3 is expected with 4 Enters), Redo x{n} -> after-E27 content: {}; undo hashes {}, redo hashes {}",
                back == Some(h2),
                hex_list(&seq),
                hex_list(&redo_hashes)
            ),
        }
    }

    // ---------------------------------------------------------------- E29 / E30

    fn e29(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E29", "could not bring the window to the foreground");
        }
        // 新しい（空の）内容の 1 行目に入力する（自動インデントや前の行の影響を避ける）
        if !self.clear() {
            return self.fail("E29", "could not clear the content");
        }
        input::type_text(E29_TEXT);
        let len = E29_TEXT.len() as u64;
        let typed = self.settle(1, false, |p, _, _| {
            (
                p.line_len == len,
                format!("line_len {} (want {len})", p.line_len),
            )
        });
        if !typed.ok {
            return self.fail("E29", &format!("typed text: {}", typed.detail));
        }
        input::key(VK_HOME, false, false);
        let home = self.settle(1, false, |p, _, _| (p.col == 1, format!("col {}", p.col)));
        let mut parts = vec![format!("after Home {}", home.detail)];
        let mut ok = home.ok;
        let mut last = Settled {
            ok: true,
            detail: String::new(),
            probe: None,
            shot: None,
        };
        for want in 2..=6u64 {
            input::key(VK_RIGHT, false, false);
            let is_last = want == 6;
            last = self.settle(1, is_last, |p, g, shot| {
                let mut ok = p.col == want;
                let mut d = format!("col {} (want {want})", p.col);
                if let Some(s) = shot {
                    let n = chroma_count(s, g.text_rect(0, 0.0, 120.0), 80);
                    d.push_str(&format!(
                        ", saturated pixels in the text row (color emoji) {n} (need >=30)"
                    ));
                    ok &= n >= 30;
                }
                (ok, d)
            });
            ok &= last.ok;
            parts.push(last.detail.clone());
        }
        let step = Step {
            id: "E29",
            pass: ok,
            detail: format!("line_len {len}; {}", parts.join("; ")),
        };
        if let (Some(dir), Some(shot)) = (self.shots, &last.shot) {
            let _ = shot.save_bmp(&dir.join("E29.bmp"));
        }
        step
    }

    fn e30(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E30", "could not bring the window to the foreground");
        }
        input::key(VK_END, false, false);
        let Some(mut len) = self
            .settle(1, false, |p, _, _| {
                (p.line_len == E29_TEXT.len() as u64, String::new())
            })
            .probe
            .map(|p| p.line_len)
        else {
            return self.fail("E30", "probe did not answer");
        };
        let mut parts = Vec::new();
        let mut ok = true;
        for d in E30_DELTAS {
            input::key(VK_BACK, false, false);
            let want = len.saturating_sub(d);
            let s = self.settle(1, false, |p, _, _| {
                (p.line_len == want, format!("{} (want {want})", p.line_len))
            });
            ok &= s.ok;
            parts.push(s.detail);
            len = s.probe.map_or(len, |p| p.line_len);
        }
        Step {
            id: "E30",
            pass: ok,
            detail: format!("line_len after each BackSpace: {}", parts.join(", ")),
        }
    }

    // ---------------------------------------------------------------- E31

    /// 改行だけの行を `lines` 行にして、本文の左端（DIP）を返す。
    /// 数百個の Enter はキュー（OS の入力キュー）に溜まって順に処理されるため、行数が揃うまで最大 30 秒待つ。
    fn text_left_at(&self, lines: u64) -> Result<f64, String> {
        let start = std::time::Instant::now();
        let mut last = None;
        while start.elapsed() < Duration::from_secs(30) {
            if let Some(p) = self.probe(0) {
                if p.lines == lines {
                    sleep(Duration::from_millis(200));
                    return self
                        .probe(0)
                        .map(|p| p.text_left)
                        .ok_or_else(|| "probe did not answer".into());
                }
                last = Some(p.lines);
            }
            sleep(Duration::from_millis(100));
        }
        Err(format!("lines {last:?} after 30 s (want {lines})"))
    }

    fn e31(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E31", "could not bring the window to the foreground");
        }
        if !self.clear() {
            return self.fail("E31", "could not clear the content");
        }
        let run = |ed: &Ed, add: usize, lines: u64| -> Result<f64, String> {
            input::type_text(&"\n".repeat(add));
            sleep(Duration::from_millis(200));
            ed.text_left_at(lines)
        };
        let result = (|| {
            let l99 = run(self, 98, 99)?;
            let l100 = run(self, 1, 100)?;
            let l999 = run(self, 899, 999)?;
            let l1000 = run(self, 1, 1000)?;
            Ok::<_, String>((l99, l100, l999, l1000))
        })();
        match result {
            Ok((l99, l100, l999, l1000)) => {
                let (small, big) = (l100 - l99, l1000 - l999);
                Step {
                    id: "E31",
                    pass: gutter_shift_ok(small, big),
                    detail: format!(
                        "text_left 99 lines {l99:.2}, 100 lines {l100:.2} (shift {small:.2} DIP), 999 lines {l999:.2}, 1000 lines {l1000:.2} (shift {big:.2} DIP; one digit ~ {DIGIT_W_100} DIP, need 5..13). data-model: gutter = max(3, digits) digits wide, so 99->100 does not move; 999->1000 does"
                    ),
                }
            }
            Err(e) => self.fail("E31", &e),
        }
    }

    // ---------------------------------------------------------------- E32

    fn e32(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E32", "could not bring the window to the foreground");
        }
        input::key(VK_HOME, true, false);
        sleep(Duration::from_millis(300));
        // 先行の入力が残っていれば処理されるまで待つ（先頭行が 1 になるまで最大 10 秒）
        let mut p0 = None;
        for _ in 0..100 {
            p0 = self.probe(0);
            if p0.as_ref().is_some_and(|p| p.top == 1) {
                break;
            }
            sleep(Duration::from_millis(100));
        }
        let Some(p0) = p0 else {
            return self.fail("E32", "probe did not answer");
        };
        let Some(g) = self.geo(&p0) else {
            return self.fail("E32", "client area unavailable");
        };
        if p0.lines <= g.visible_rows() {
            return self.fail(
                "E32",
                &format!(
                    "content ({} lines) fits in the view ({} rows)",
                    p0.lines,
                    g.visible_rows()
                ),
            );
        }
        let (vx, vy, vw, vh) = input::virtual_screen();
        let _ = (vx, vw);
        let x = p0.text_left + 20.0;
        let (sx, sy) = g.screen(x, g.row_mid(1));
        // エディタの下端より 40 DIP 外（画面の下端を越えるときは画面の最下行）
        let (_, ty) = g.screen(x, g.b + 40.0);
        let ty = ty.min(vy + vh - 1);
        let edge_y = g.screen(x, g.b).1;
        if ty <= edge_y {
            return self.fail("E32", "no screen room below the editor to drag to");
        }
        input::mouse_down(sx, sy);
        input::mouse_glide(sx, sy, sx, ty, 10);
        sleep(Duration::from_millis(1000));
        let held = self.probe(0);
        input::mouse_up(sx, ty);
        sleep(Duration::from_millis(300));
        let after_release = self.probe(0);
        sleep(Duration::from_millis(1000));
        let later = self.probe(0);
        // マウスをエディタ中央へ戻す（次の E33 のため）
        let (cx, cy) = g.screen((g.l + g.r) / 2.0, (g.t + g.b) / 2.0);
        input::mouse_move(cx, cy);
        let (Some(h), Some(a), Some(b)) = (held, after_release, later) else {
            return self.fail("E32", "probe did not answer");
        };
        let scrolled = h.top > p0.top;
        let stopped = b.top == a.top;
        Step {
            id: "E32",
            pass: scrolled && stopped,
            detail: format!(
                "top {} -> {} after holding 1 s {}px below the editor (want increase: {scrolled}); after release {} then 1 s later {} (want unchanged: {stopped})",
                p0.top,
                h.top,
                ty - edge_y,
                a.top,
                b.top
            ),
        }
    }

    // ---------------------------------------------------------------- E33

    fn e33(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E33", "could not bring the window to the foreground");
        }
        let Some(before) = self.probe(0) else {
            return self.fail("E33", "probe did not answer");
        };
        let Some(g) = self.geo(&before) else {
            return self.fail("E33", "client area unavailable");
        };
        let lines = input::wheel_scroll_lines();
        // WHEEL_PAGESCROLL（u32::MAX）なら 1 ページ
        let want = match lines {
            u32::MAX => g.page(),
            n => u64::from(n),
        };
        let (cx, cy) = g.screen((g.l + g.r) / 2.0, (g.t + g.b) / 2.0);
        input::wheel(cx, cy, -1);
        let s = self.settle(0, false, |p, _, _| {
            let ok = p.top == before.top + want && (p.line, p.col) == (before.line, before.col);
            (
                ok,
                format!(
                    "top {} -> {} (want +{want} = SPI_GETWHEELSCROLLLINES {}), cursor ({},{}) -> ({},{}) (want unchanged)",
                    before.top,
                    p.top,
                    if lines == u32::MAX { "page".to_string() } else { lines.to_string() },
                    before.line,
                    before.col,
                    p.line,
                    p.col
                ),
            )
        });
        self.finish("E33", s)
    }

    // ---------------------------------------------------------------- E34

    fn e34(&mut self) -> Step {
        sleep(Duration::from_millis(1000));
        let Some(c0) = self.ide.cpu_100ns() else {
            return self.fail("E34", "cannot read the IDE's CPU time");
        };
        sleep(Duration::from_secs(10));
        let Some(c1) = self.ide.cpu_100ns() else {
            return self.fail("E34", "the IDE exited during the idle period");
        };
        let delta = c1.saturating_sub(c0);
        Step {
            id: "E34",
            pass: delta == 0,
            detail: format!(
                "IDE CPU time over 10 s without input: {} us (want 0)",
                delta / 10
            ),
        }
    }
}

fn number_kind(c: Option<usize>, want: usize) -> String {
    match c {
        None => "no glyph pixels found (NG)".into(),
        Some(i) => {
            let name = if i == 0 {
                "line_number_current"
            } else {
                "line_number"
            };
            format!("nearest {name}{}", if i == want { "" } else { " (NG)" })
        }
    }
}

fn hex_list(v: &[u64]) -> String {
    v.iter()
        .map(|h| format!("{h:016x}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// IDE を起動し直して E20〜E34 を順に実行する。起動・プローブができない場合は Err（終了コード 2）
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    if let Some(d) = shots {
        std::fs::create_dir_all(d).map_err(|e| format!("--shots: {e}"))?;
    }
    let ide = proc::launch(exe)?;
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
    let mut ed = Ed {
        ide,
        win,
        theme: capture::detect_theme(),
        panels: Panels::default(),
        shots,
        h_before_e26: None,
        h_after_e27: None,
    };
    if !ed.prep() {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    let p = ed
        .probe(0)
        .ok_or("EditorProbe did not answer (WM_APP+0x50)")?;
    // ホバー表示を避けるため、マウスをエディタ中央へ退避
    if let Some(g) = ed.geo(&p) {
        let (x, y) = g.screen((g.l + g.r) / 2.0, (g.t + g.b) / 2.0);
        input::mouse_move(x, y);
    }
    let mut steps = vec![ed.e20()];
    if !steps[0].pass
        && steps[0]
            .detail
            .starts_with("typed characters did not reach")
    {
        // 入力が届かないなら以降は意味が無い
        return Err(steps.remove(0).detail);
    }
    steps.push(ed.e21());
    steps.push(ed.e22());
    steps.push(ed.e23());
    steps.push(ed.e24());
    steps.push(ed.e25());
    steps.push(ed.e26());
    steps.push(ed.e27());
    steps.push(ed.e28());
    steps.push(ed.e29());
    steps.push(ed.e30());
    steps.push(ed.e31());
    steps.push(ed.e32());
    steps.push(ed.e33());
    steps.push(ed.e34());
    ed.ide.close();
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(w: i32, h: i32, f: impl Fn(i32, i32) -> u32) -> Shot {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        Shot::from_pixels((0, 0), w, h, px)
    }

    fn probe() -> Probe {
        Probe {
            text_left: 48.0,
            text_top: 57.0,
            line_h: 17.0,
            ..Probe::default()
        }
    }

    #[test]
    fn page_rows_follow_viewport() {
        // ビューの高さ 919 → 本文 909 → 53 行 → ページ 52
        assert_eq!(page_rows(919.0, 17.0), 52);
        assert_eq!(page_rows(40.0, 17.0), 1); // 1 行しか見えなくても 1 以上
        assert_eq!(page_rows(0.0, 17.0), 1);
    }

    #[test]
    fn geometry_at_125_percent() {
        // 2000 × 1250 画素 = 1600 × 1000 DIP。エディタは (244,56) 1356 × 920 → ビューは 1 DIP 内側
        let g = EGeo::new((10, 20, 2000, 1250, 1.25), &probe(), &Panels::default());
        assert_eq!((g.l, g.t, g.r, g.b), (245.0, 57.0, 1599.0, 975.0));
        assert_eq!(g.visible_rows(), ((975.0f64 - 10.0 - 57.0) / 17.0) as u64);
        assert_eq!(g.px(48.0), 60);
        assert_eq!(g.row_top(2), 57.0 + 34.0);
        assert_eq!(g.screen(48.0, 57.0), (10 + 60, 20 + 71));
        // 行の上下の余白の画素
        let ys = g.row_edge_ys(0);
        assert_eq!(ys, [g.px(57.0) + 1, g.px(74.0) - 2]);
        assert_eq!(g.text_pts(0, &[4.0, 8.0]).len(), 4);
        assert_eq!(g.right_pts(3).len(), 10);
        assert!(
            g.right_pts(3)
                .iter()
                .all(|&(x, _)| x < g.px(g.text_right()))
        );
    }

    #[test]
    fn e22_expectations() {
        let e = e22_expect(1, 52, 100);
        assert_eq!(e.len(), 9);
        assert_eq!(e[0], ("Down", 2, Some(1)));
        assert_eq!(e[4], ("PageDown", 54, None));
        assert_eq!(e[5], ("PageUp", 2, None));
        assert_eq!(e[6], ("Ctrl+End", 100, Some(9)));
        assert_eq!(e[8], ("Up", 1, Some(1)));
        // 画面が大きくて 1 ページが残りより長いときは最終行
        assert_eq!(e22_expect(1, 500, 100)[4].1, 100);
    }

    #[test]
    fn e29_e30_byte_counts() {
        assert_eq!(E29_TEXT.len(), 38);
        assert_eq!(E30_DELTAS.iter().sum::<u64>(), 38);
        // 末尾から 字・漢・👨‍👩‍👧・👍🏽・が の順に取り除く
        let mut s = E29_TEXT;
        for (d, last) in E30_DELTAS.iter().zip([
            "\u{5B57}",
            "\u{6F22}",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{1F44D}\u{1F3FD}",
            "\u{304B}\u{3099}",
        ]) {
            assert_eq!(last.len() as u64, *d);
            s = s.strip_suffix(last).expect("suffix");
        }
        assert!(s.is_empty());
    }

    #[test]
    fn e27_variants_hash() {
        assert_ne!(
            fnv1a(E27_VARIANTS[0].as_bytes()),
            fnv1a(E27_VARIANTS[1].as_bytes())
        );
        assert!(E27_VARIANTS.iter().all(|v| v.ends_with("\tbar")));
    }

    #[test]
    fn gutter_shift_rules() {
        assert!(gutter_shift_ok(0.0, 8.59));
        assert!(gutter_shift_ok(8.6, 8.6));
        assert!(!gutter_shift_ok(0.0, 0.0));
        assert!(!gutter_shift_ok(0.0, 25.0));
        assert!(!gutter_shift_ok(3.0, 8.6)); // 中途半端な移動
    }

    #[test]
    fn ink_and_extreme_pixels() {
        let (bg, cur) = (0xFFFFFF, 0xF5F7FA);
        // 5 × 5 の背景に 1 画素だけ暗い画素
        let s = shot(5, 5, |x, y| if (x, y) == (2, 3) { 0x202020 } else { bg });
        assert_eq!(ink_count(&s, (0, 0, 5, 5), &[bg, cur], 60), 1);
        assert_eq!(ink_count(&s, (0, 0, 5, 3), &[bg, cur], 60), 0);
        assert_eq!(
            extreme_ink(&s, (0, 0, 5, 5), &[bg, cur], 60),
            Some(0x202020)
        );
        assert_eq!(extreme_ink(&s, (0, 0, 5, 3), &[bg, cur], 60), None);
        // ライトの現在行：暗い画素は line_number_current(0x1F1F1F)、淡い画素は line_number(0x8A8A8A) に近い
        let cands = [0x1F1F1F, 0x8A8A8A];
        assert_eq!(nearest(0x2A2A2A, &cands), 0);
        assert_eq!(nearest(0x909090, &cands), 1);
        // ダーク：line_number_current 0xC6C6C6 と line_number 0x858585
        let cands = [0xC6C6C6, 0x858585];
        assert_eq!(nearest(0xB8B8B8, &cands), 0);
        assert_eq!(nearest(0x7A7A7A, &cands), 1);
    }

    #[test]
    fn chroma_detects_color_pixels() {
        let s = shot(10, 2, |x, _| if x < 3 { 0xE8A03C } else { 0x808080 });
        assert_eq!(chroma_count(&s, (0, 0, 10, 2), 80), 6);
        assert_eq!(chroma_count(&s, (0, 0, 10, 2), 250), 0);
        // 無彩色（文字色・背景色）は数えない
        let g = shot(4, 4, |_, _| 0x1E1E1E);
        assert_eq!(chroma_count(&g, (0, 0, 4, 4), 1), 0);
    }

    #[test]
    fn number_kind_text() {
        assert!(number_kind(Some(0), 0).contains("line_number_current"));
        assert!(number_kind(Some(1), 0).contains("NG"));
        assert!(number_kind(None, 0).contains("NG"));
    }
}
