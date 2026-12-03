//! `ulide-perf e2e`：E01〜E13（perf-cli.md）。SendInput → 300 ms 待つ → 画面を取り込み → 画素で判定。
//! 座標は layout.rs（data-model §2）とウィンドウの DPI から求める。判定は複数点の多数決＋最大約 1 秒の再取り込みで頑健にする。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::capture::{self, Shot, TOL, Theme};
use crate::input::{self, Mods};
use crate::layout::{self, Layout, Panels, px};
use crate::proc::{self, Ide};

pub struct Step {
    pub id: &'static str,
    pub pass: bool,
    pub detail: String,
}

/// 文字（ClearType）を含みうる領域の判定に使う緩めの許容
const TEXT_TOL: u32 = 16;

// ---------------------------------------------------------------------------------------------
// 幾何・画素のヘルパー

#[derive(Clone, Copy)]
struct Geo {
    scale: f32,
    w: i32,
    h: i32,
    l: Layout,
}

impl Geo {
    fn new(shot: &Shot, panels: &Panels, scale: f32) -> Geo {
        let l = layout::layout(shot.w as f32 / scale, shot.h as f32 / scale, panels);
        Geo {
            scale,
            w: shot.w,
            h: shot.h,
            l,
        }
    }
    fn px(&self, dip: f32) -> i32 {
        px(dip, self.scale)
    }
    /// DIP → クライアント内の画素（範囲に収める）
    fn pt(&self, x: f32, y: f32) -> (i32, i32) {
        (
            self.px(x).clamp(0, self.w - 1),
            self.px(y).clamp(0, self.h - 1),
        )
    }
    /// 枠（1 DIP）の画素幅
    fn border_px(&self) -> i32 {
        self.px(1.0).max(1)
    }
    fn body_ys(&self) -> Vec<f32> {
        [0.3, 0.4, 0.5, 0.6, 0.7]
            .iter()
            .map(|f| layout::MENU_H + self.l.body_h * f)
            .collect()
    }
    fn row(&self, y: f32, xs: &[f32]) -> Vec<(i32, i32)> {
        xs.iter().map(|&x| self.pt(x, y)).collect()
    }
    fn col(&self, x: f32, ys: &[f32]) -> Vec<(i32, i32)> {
        ys.iter().map(|&y| self.pt(x, y)).collect()
    }
}

pub(crate) type Vote = (usize, usize);

pub(crate) fn vote(s: &Shot, pts: &[(i32, i32)], color: u32, tol: u32) -> Vote {
    (
        pts.iter()
            .filter(|&&(x, y)| capture::near(s.pixel(x, y), color, tol))
            .count(),
        pts.len(),
    )
}

fn vote_any(s: &Shot, pts: &[(i32, i32)], colors: &[u32], tol: u32) -> Vote {
    (
        pts.iter()
            .filter(|&&(x, y)| colors.iter().any(|&c| capture::near(s.pixel(x, y), c, tol)))
            .count(),
        pts.len(),
    )
}

/// 6 割以上の点が一致（文字が 1〜2 点にかかっても落とさない）
pub(crate) fn vote_ok((h, t): Vote) -> bool {
    t > 0 && h * 5 >= t * 3
}

fn join_parts(parts: &[(&str, Vote)]) -> (bool, String) {
    let ok = parts.iter().all(|(_, v)| vote_ok(*v));
    let d = parts
        .iter()
        .map(|(n, (h, t))| format!("{n} {h}/{t}"))
        .collect::<Vec<_>>()
        .join(", ");
    (ok, d)
}

/// エディタの左端（画素）：本体の数行で、背景色が 8 画素以上続く最初の x の中央値。ツリーの枠線より右から探す
fn editor_left(s: &Shot, g: &Geo, bg: u32) -> Option<i32> {
    let start = g.border_px() + 2;
    let mut v: Vec<i32> = [0.5, 0.6, 0.7]
        .iter()
        .filter_map(|f| {
            let y = g.px(layout::MENU_H + g.l.body_h * f).clamp(0, g.h - 1);
            s.scan_run(y, start, bg, TOL, 8)
        })
        .collect();
    v.sort_unstable();
    v.get(v.len() / 2).copied().filter(|_| !v.is_empty())
}

/// ツリーの色が終わる x（分割線が別の色なら分割線の左端）。参考値
fn tree_end(s: &Shot, g: &Geo, chrome_bg: u32) -> Option<i32> {
    let y = g.px(layout::MENU_H + g.l.body_h * 0.6).clamp(0, g.h - 1);
    let start = g.border_px() + 2;
    let mut x = start;
    if !capture::near(s.pixel(x, y), chrome_bg, TOL) {
        return None;
    }
    while x < s.w && capture::near(s.pixel(x, y), chrome_bg, TOL) {
        x += 1;
    }
    Some(x)
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Focus {
    Tree,
    Editor,
}

/// フォーカス枠の位置からツリー／エディタを判定（ツリー：左端の列、エディタ：右端の列）。両方または無しは None
fn focus_of(s: &Shot, g: &Geo, color: u32) -> Option<Focus> {
    let bw = g.border_px();
    let ys: Vec<i32> = (0..10)
        .map(|i| {
            g.px(layout::MENU_H + g.l.body_h * (0.2 + 0.06 * i as f32))
                .clamp(0, g.h - 1)
        })
        .collect();
    let ratio = |x0: i32| {
        let mut hit = 0;
        for &y in &ys {
            for x in x0..x0 + bw {
                if capture::near(s.pixel(x, y), color, TOL) {
                    hit += 1;
                }
            }
        }
        hit * 5 >= ys.len() * bw as usize * 3
    };
    match (ratio(0), ratio(g.w - bw)) {
        (true, false) => Some(Focus::Tree),
        (false, true) => Some(Focus::Editor),
        _ => None,
    }
}

/// メニューバー左側の「文字色の水平線（4 画素以上）」の数（アクセスキーの下線の検出用。前後の差で見る）
fn underline_runs(s: &Shot, g: &Geo, fg: u32) -> usize {
    let (x1, run) = (g.px(500.0), g.px(4.0).max(3));
    (1..g.px(layout::MENU_H) - 1)
        .map(|y| s.count_runs(0, x1, y, fg, TOL, run))
        .sum()
}

// ---------------------------------------------------------------------------------------------
// ウィンドウ情報

/// （クライアント左上の画面 x, y、幅、高さ、DPI 倍率）
pub(crate) fn client_info(hwnd: HWND) -> Option<(i32, i32, i32, i32, f32)> {
    let mut rc = RECT::default();
    let mut origin = POINT::default();
    unsafe {
        GetClientRect(hwnd, &mut rc).ok()?;
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        let dpi = GetDpiForWindow(hwnd).max(96);
        Some((
            origin.x,
            origin.y,
            rc.right - rc.left,
            rc.bottom - rc.top,
            dpi as f32 / 96.0,
        ))
    }
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc).ok()? };
    Some(rc)
}

// ---------------------------------------------------------------------------------------------
// 実行コンテキスト

struct Ctx<'a> {
    ide: Ide,
    theme: &'static Theme,
    panels: Panels,
    shots: Option<&'a Path>,
    /// 直前に測ったエディタ左端（画素）
    last_left: Option<i32>,
}

impl Ctx<'_> {
    fn snap(&self) -> Option<(Shot, Geo)> {
        let (ox, oy, w, h, scale) = client_info(self.ide.hwnd)?;
        let shot = capture::capture(ox, oy, w, h)?;
        let g = Geo::new(&shot, &self.panels, scale);
        Some((shot, g))
    }

    fn prep(&self) -> bool {
        input::ensure_foreground(self.ide.hwnd)
    }

    fn fail(&self, id: &'static str, why: &str) -> Step {
        Step {
            id,
            pass: false,
            detail: why.to_string(),
        }
    }

    /// 300 ms 待ち → 取り込み → 判定。失敗なら 150 ms 間隔で最大 5 回取り直す（再描画の遅れ対策）。最後の画像を保存する
    fn settle(
        &self,
        id: &'static str,
        mut f: impl FnMut(&Shot, &Geo) -> (bool, String),
    ) -> (Step, Option<(Shot, Geo)>) {
        sleep(Duration::from_millis(300));
        let mut last: Option<(bool, String, Shot, Geo)> = None;
        for attempt in 0..6 {
            if attempt > 0 {
                sleep(Duration::from_millis(150));
            }
            let Some((shot, g)) = self.snap() else {
                return (self.fail(id, "screen capture failed"), None);
            };
            let (ok, detail) = f(&shot, &g);
            last = Some((ok, detail, shot, g));
            if ok {
                break;
            }
        }
        let (pass, detail, shot, g) = last.expect("at least one attempt");
        if let Some(dir) = self.shots {
            let _ = shot.save_bmp(&dir.join(format!("{id}.bmp")));
        }
        (Step { id, pass, detail }, Some((shot, g)))
    }

    /// IDE のメインウィンドウ以外の表示中トップレベルウィンドウ（メニューのポップアップ）の矩形（クライアント画素）
    fn popup_rect(&self, s: &Shot) -> Option<(i32, i32, i32, i32)> {
        self.ide
            .windows()
            .into_iter()
            .filter(|w| w.visible && w.hwnd != self.ide.hwnd)
            .filter_map(|w| window_rect(w.hwnd))
            .map(|r| {
                (
                    r.left - s.origin.0,
                    r.top - s.origin.1,
                    r.right - s.origin.0,
                    r.bottom - s.origin.1,
                )
            })
            .find(|&(l, t, r, b)| r - l > 20 && b - t > 20)
    }

    // ---------------------------------------------------------------- E01

    fn e01(&mut self) -> Step {
        let t = self.theme;
        let (mut step, shot) = self.settle("E01", |s, g| {
            let l = &g.l;
            let spread: Vec<f32> = [0.4, 0.5, 0.6, 0.7, 0.8, 0.9]
                .iter()
                .map(|f| l.client_w * f)
                .collect();
            let ed = &l.editor;
            let ed_pts: Vec<(i32, i32)> = [0.4, 0.5, 0.6]
                .iter()
                .flat_map(|fx| [0.4, 0.5, 0.6].map(|fy| g.pt(ed.x + ed.w * fx, ed.y + ed.h * fy)))
                .collect();
            let term_y = layout::MENU_H + l.body_h * 0.85;
            let term_xs: Vec<f32> = [0.3, 0.5, 0.7].iter().map(|f| ed.x + ed.w * f).collect();
            join_parts(&[
                (
                    "menu(y=13)=chrome_bg",
                    vote(s, &g.row(13.0, &spread), t.chrome_bg, TOL),
                ),
                (
                    "tree(x=120)=chrome_bg",
                    vote(s, &g.col(120.0, &g.body_ys()), t.chrome_bg, TOL),
                ),
                (
                    "status(y=h-12)=chrome_bg",
                    vote(s, &g.row(l.client_h - 12.0, &spread), t.chrome_bg, TOL),
                ),
                ("editor-center=bg", vote(s, &ed_pts, t.bg, TOL)),
                (
                    "terminal-area(85%)=bg",
                    vote(s, &g.row(term_y, &term_xs), t.bg, TOL),
                ),
            ])
        });
        let kids = self.ide.children();
        step.detail.push_str(&format!(", children {kids}"));
        step.pass &= kids == 0;
        if let Some((s, g)) = shot {
            self.last_left = editor_left(&s, &g, t.bg);
            step.detail.push_str(&format!(
                ", editor_left {:?}px (expected {}px)",
                self.last_left,
                g.px(g.l.editor.x)
            ));
        }
        step
    }

    // ---------------------------------------------------------------- E02 / E03

    fn toggle_tree(&mut self, id: &'static str, visible: bool) -> Step {
        if !self.prep() {
            return self.fail(id, "could not bring the window to the foreground");
        }
        input::chord(Mods::CTRL, VK_B);
        self.panels.tree_visible = visible;
        let t = self.theme;
        let want = if visible { t.chrome_bg } else { t.bg };
        let base = self.last_left;
        let mut measured = None;
        let (mut step, _) = self.settle(id, |s, g| {
            let v = vote(s, &g.col(120.0, &g.body_ys()), want, TOL);
            let name = if visible {
                "tree(x=120)=chrome_bg"
            } else {
                "x=120=bg (tree gone)"
            };
            let (mut ok, mut d) = join_parts(&[(name, v)]);
            if visible {
                measured = editor_left(s, g, t.bg);
                let want_px = base.unwrap_or_else(|| g.px(g.l.editor.x));
                let same = measured.is_some_and(|m| (m - want_px).abs() <= 3);
                ok &= same;
                d.push_str(&format!(
                    ", splitter/editor_left {measured:?}px (original {want_px}px)"
                ));
            }
            (ok, d)
        });
        if visible && measured.is_some() {
            self.last_left = measured;
        }
        step.detail.push_str(&format!(" [tree_visible={visible}]"));
        step
    }

    // ---------------------------------------------------------------- E04 / E05

    fn toggle_terminal(&mut self, id: &'static str, visible: bool) -> Step {
        if !self.prep() {
            return self.fail(id, "could not bring the window to the foreground");
        }
        // 表示時のレイアウト（E05 でも見出しの位置を調べる）
        let shown = Panels {
            term_visible: true,
            ..self.panels
        };
        // Ctrl+@ は JIS 配列（VK_OEM_3 が '@' キー＝走査コード 0x1A）を前提にしている（M-034 §4.2）。
        // 101 配列＋日本語 IME では VK_OEM_3 が「半角/全角」（0xF3/0xF4）に変換されて IDE に届かず、
        // 送ると利用者の IME 状態まで切り替えてしまうため、その場合は同じコマンドを
        // メニュー［表示］→［ターミナル(M)］から実行する（Ctrl+@ の経路は表駆動テスト K19 で確認）。
        let via = if input::oem3_is_jis_at() {
            input::chord(Mods::CTRL, VK_OEM_3);
            "Ctrl+@"
        } else {
            input::chord(Mods::ALT, VK_V);
            sleep(Duration::from_millis(300));
            input::tap(VK_M);
            "menu View>Terminal(M) (101 layout: VK_OEM_3 is IME toggle)"
        };
        self.panels.term_visible = visible;
        let t = self.theme;
        let (mut step, _) = self.settle(id, |s, g| {
            let lay = layout::layout(g.l.client_w, g.l.client_h, &shown);
            let (Some(hd), Some(_)) = (lay.term_header, lay.terminal) else {
                return (false, "no terminal layout".into());
            };
            let xs: Vec<f32> = [0.5, 0.6, 0.7, 0.8].iter().map(|f| hd.x + hd.w * f).collect();
            let pts = g.row(hd.cy(), &xs);
            if visible {
                let head = vote(s, &pts, t.chrome_bg, TOL);
                // フォーカス枠：ターミナル領域（見出しの上端〜ステータスバーの上）に focus_border の画素がある
                let n = s.count_near(g.px(hd.x), g.px(hd.y), g.w, g.px(lay.status.y), t.focus_border, TOL);
                let (ok, d) = join_parts(&[("terminal header=chrome_bg", head)]);
                (ok && n >= 20, format!("{d}, focus_border pixels in terminal area {n} (need >=20), header y={:.0}dip", hd.cy()))
            } else {
                join_parts(&[("header position=bg (terminal gone)", vote(s, &pts, t.bg, TOL))])
            }
        });
        step.detail = format!("{} [via {via}]", step.detail);
        step
    }

    // ---------------------------------------------------------------- E06 / E07

    /// 分割線の移動：エディタ左端が `delta_dip` 動いたか（直前の測定値との差。無ければ絶対位置）
    fn check_move(&mut self, id: &'static str, new_width: f32, old_width: f32) -> Step {
        let t = self.theme;
        let before = self.last_left;
        self.panels.tree_width = new_width;
        let mut measured = None;
        let (mut step, _) = self.settle(id, |s, g| {
            let w1 = layout::tree_w(g.l.client_w, new_width);
            let w0 = layout::tree_w(g.l.client_w, old_width);
            let want = before.map_or_else(|| g.px(w1 + layout::SPLITTER), |b| b + g.px(w1 - w0));
            measured = editor_left(s, g, t.bg);
            let end = tree_end(s, g, t.chrome_bg);
            let ok = measured.is_some_and(|m| (m - want).abs() <= 3);
            (
                ok,
                format!(
                    "editor_left {measured:?}px, expected {want}px (tree {w0:.0}->{w1:.0} dip, +{:.0} dip), tree color ends at {end:?}px",
                    w1 - w0
                ),
            )
        });
        if measured.is_some() {
            self.last_left = measured;
        }
        step.detail.push_str(&format!(" [tree_width={new_width}]"));
        step
    }

    fn e06(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E06", "could not bring the window to the foreground");
        }
        input::tap(VK_F6);
        let w0 = self.panels.tree_width;
        input::chord(Mods::CTRL_SHIFT, VK_RIGHT);
        input::chord(Mods::CTRL_SHIFT, VK_RIGHT);
        self.check_move("E06", w0 + 32.0, w0)
    }

    fn e07(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E07", "could not bring the window to the foreground");
        }
        let Some((s, g)) = self.snap() else {
            return self.fail("E07", "screen capture failed");
        };
        let w0 = self.panels.tree_width;
        let tw = layout::tree_w(g.l.client_w, w0);
        // 分割線の中央（tw + 2 DIP）、本体の中央の高さ
        let (px0, py0) = g.pt(
            tw + layout::SPLITTER / 2.0,
            layout::MENU_H + g.l.body_h * 0.5,
        );
        let dx = g.px(80.0);
        input::drag(
            s.origin.0 + px0,
            s.origin.1 + py0,
            s.origin.0 + px0 + dx,
            s.origin.1 + py0,
            12,
        );
        // 新しい位置のレイアウトで、エディタの中央にマウスを退避（ホバー表示を避ける）
        let after = Panels {
            tree_width: w0 + 80.0,
            ..self.panels
        };
        let l2 = layout::layout(g.l.client_w, g.l.client_h, &after);
        let (mx, my) = g.pt(l2.editor.cx(), l2.editor.cy());
        input::mouse_move(s.origin.0 + mx, s.origin.1 + my);
        self.check_move("E07", w0 + 80.0, w0)
    }

    // ---------------------------------------------------------------- E08

    fn e08(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E08", "could not bring the window to the foreground");
        }
        let fb = self.theme.focus_border;
        let mut states: Vec<Option<Focus>> = Vec::new();
        for (i, id) in ["E08a", "E08b", "E08c"].into_iter().enumerate() {
            if i > 0 {
                input::tap(VK_F6);
            }
            let mut st = None;
            let _ = self.settle(id, |s, g| {
                st = focus_of(s, g, fb);
                (st.is_some(), format!("{st:?}"))
            });
            states.push(st);
        }
        let ok =
            states.iter().all(Option::is_some) && states[0] != states[1] && states[2] == states[0];
        Step {
            id: "E08",
            pass: ok,
            detail: format!(
                "focus border cycle (initial, F6, F6): {states:?} (expected tree -> editor -> tree; any strict alternation passes)"
            ),
        }
    }

    // ---------------------------------------------------------------- E09

    fn e09(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E09", "could not bring the window to the foreground");
        }
        let fg = self.theme.chrome_fg;
        let Some((before_shot, g0)) = self.snap() else {
            return self.fail("E09", "screen capture failed");
        };
        let before = underline_runs(&before_shot, &g0, fg);
        input::tap(VK_MENU);
        let (step, _) = self.settle("E09", |s, g| {
            let after = underline_runs(s, g, fg);
            let diff = s.diff_count(&before_shot);
            (after > before, format!("chrome_fg horizontal runs in menu bar before {before}, after {after}; changed pixels {diff}"))
        });
        step
    }

    // ---------------------------------------------------------------- E10

    fn e10(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E10", "could not bring the window to the foreground");
        }
        input::tap(VK_ESCAPE);
        sleep(Duration::from_millis(300));
        let t = self.theme;
        let Some((before, _)) = self.snap() else {
            return self.fail("E10", "screen capture failed");
        };
        input::chord(Mods::ALT, VK_V);
        let (a, _) = self.settle("E10a", |s, g| {
            if let Some((l, tp, r, b)) = self.popup_rect(s) {
                let pts: Vec<(i32, i32)> = [0.25, 0.5, 0.75]
                    .iter()
                    .flat_map(|f| {
                        let y = tp + ((b - tp) as f32 * f) as i32;
                        [(l + 6, y), (r - 7, y)]
                    })
                    .collect();
                let v = vote_any(s, &pts, &[t.chrome_bg, t.chrome_hover], TOL);
                (
                    vote_ok(v),
                    format!(
                        "popup window {}x{} at ({l},{tp}): chrome_bg-ish samples {}/{}",
                        r - l,
                        b - tp,
                        v.0,
                        v.1
                    ),
                )
            } else {
                // ポップアップがトップレベルウィンドウとして見えない場合：見出しの下の領域の変化で判定
                let diff =
                    s.diff_count_in(&before, 0, g.px(layout::MENU_H), g.px(400.0), g.px(400.0));
                (
                    diff > 200,
                    format!(
                        "no popup window found; pixels changed below menu bar {diff} (need >200)"
                    ),
                )
            }
        });
        input::tap(VK_DOWN);
        input::tap(VK_RETURN);
        self.panels.tree_visible = false;
        let (b, _) = self.settle("E10b", |s, g| {
            let v = vote(s, &g.col(120.0, &g.body_ys()), t.bg, TOL);
            (
                vote_ok(v),
                format!(
                    "x=120=bg after selecting the first item of the View menu (tree gone) {}/{}",
                    v.0, v.1
                ),
            )
        });
        Step {
            id: "E10",
            pass: a.pass && b.pass,
            detail: format!("popup: {} | selection: {}", a.detail, b.detail),
        }
    }

    // ---------------------------------------------------------------- E11

    fn e11(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E11", "could not bring the window to the foreground");
        }
        let t = self.theme;
        input::chord(Mods::ALT, VK_F);
        let (step, _) = self.settle("E11", |s, g| {
            let (l, tp, r, b) = self.popup_rect(s).unwrap_or((0, g.px(layout::MENU_H), g.px(400.0), g.px(420.0)));
            let gray = s.count_near(l, tp, r, b, t.line_number, TEXT_TOL);
            let fg = s.count_near(l, tp, r, b, t.chrome_fg, TEXT_TOL);
            (gray >= 3, format!("line_number-colored (disabled item text) pixels in File menu rect ({l},{tp})-({r},{b}): {gray} (need >=3); chrome_fg pixels (enabled items) {fg}"))
        });
        // メニューを閉じる（Esc でポップアップ → 見出し、もう一度で解除）
        input::tap(VK_ESCAPE);
        sleep(Duration::from_millis(150));
        input::tap(VK_ESCAPE);
        step
    }

    // ---------------------------------------------------------------- E12

    fn e12(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E12", "could not bring the window to the foreground");
        }
        sleep(Duration::from_millis(300));
        let Some((before, _)) = self.snap() else {
            return self.fail("E12", "screen capture failed");
        };
        // 単位 #3 で Ctrl+N／Ctrl+S／Ctrl+O は、単位 #4 で Ctrl+W（タブを閉じる：空状態になる）は、単位 #8 で
        // Ctrl+P（I-007）・Ctrl+Shift+O（フォルダ選択ダイアログ）は実装済み。ワークスペースが無い状態で、まだ中身の無い
        // コマンド（Ctrl+Alt+N＝新しいファイル、Ctrl+Alt+Shift+N＝新しいフォルダ：単位 #9）で「何も起きない」ことを確かめる
        let ctrl_alt = Mods {
            ctrl: true,
            shift: false,
            alt: true,
        };
        input::chord(ctrl_alt, VK_N);
        input::chord(
            Mods {
                shift: true,
                ..ctrl_alt
            },
            VK_N,
        );
        let (step, _) = self.settle("E12", |s, _| {
            let diff = s.diff_count(&before);
            let wins = self.ide.visible_window_count();
            (
                diff == 0 && wins == 1,
                format!(
                    "changed pixels {diff} (need 0), visible top-level windows {wins} (need 1)"
                ),
            )
        });
        step
    }

    // ---------------------------------------------------------------- E13

    fn e13(&mut self) -> Step {
        if !self.prep() {
            return self.fail("E13", "could not bring the window to the foreground");
        }
        // 単位 #12：E04 で開いたシェル（E05 で隠しただけ）は動いたまま。IDE の終了でシェル・conhost も終わる
        let pids: Vec<(u32, String)> = proc::list_processes()
            .into_iter()
            .filter(|(_, ppid, _)| *ppid == self.ide.pid)
            .map(|(pid, _, name)| (pid, name))
            .collect();
        input::chord(Mods::ALT, VK_F4);
        let exited = self.ide.wait_exit(proc::EXIT_TIMEOUT_MS);
        sleep(Duration::from_millis(500));
        let all = proc::list_processes();
        let left: Vec<&str> = pids
            .iter()
            .filter(|(pid, name)| all.iter().any(|(p, _, n)| p == pid && n == name))
            .map(|(_, n)| n.as_str())
            .collect();
        Step {
            id: "E13",
            pass: exited && left.is_empty(),
            detail: format!(
                "exited within {} ms: {exited}; children before {} (the shell of E04 stays hidden), left after exit {left:?}",
                proc::EXIT_TIMEOUT_MS,
                pids.len()
            ),
        }
    }
}

impl Shot {
    /// 矩形 [x0,x1) × [y0,y1) 内で `other` と違う画素の数
    fn diff_count_in(&self, other: &Shot, x0: i32, y0: i32, x1: i32, y1: i32) -> usize {
        let mut n = 0;
        for y in y0.max(0)..y1.min(self.h) {
            for x in x0.max(0)..x1.min(self.w) {
                if self.pixel(x, y) != other.pixel(x, y) {
                    n += 1;
                }
            }
        }
        n
    }
}

/// IDE を起動して E01〜E13（シェル）を順に実行する。起動できない・最前面にできない場合は Err（終了コード 2）
pub fn run_shell(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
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
    let mut c = Ctx {
        ide,
        theme: capture::detect_theme(),
        panels: Panels::default(),
        shots,
        last_left: None,
    };
    if !c.prep() {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    // ホバー表示を避けるため、マウスをエディタ中央へ退避
    if let Some((s, g)) = c.snap() {
        let (mx, my) = g.pt(g.l.editor.cx(), g.l.editor.cy());
        input::mouse_move(s.origin.0 + mx, s.origin.1 + my);
    }
    let mut steps = vec![c.e01()];
    steps.push(c.toggle_tree("E02", false));
    steps.push(c.toggle_tree("E03", true));
    steps.push(c.toggle_terminal("E04", true));
    steps.push(c.toggle_terminal("E05", false));
    steps.push(c.e06());
    steps.push(c.e07());
    steps.push(c.e08());
    steps.push(c.e09());
    steps.push(c.e10());
    steps.push(c.e11());
    steps.push(c.e12());
    steps.push(c.e13());
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(w: i32, h: i32, scale: f32, panels: &Panels) -> Geo {
        let s = Shot::from_pixels((0, 0), w, h, vec![0; (w * h) as usize]);
        Geo::new(&s, panels, scale)
    }

    #[test]
    fn probe_coordinates_follow_dpi() {
        let g = geo(1600, 1000, 1.0, &Panels::default());
        assert_eq!(g.pt(120.0, 13.0), (120, 13));
        assert_eq!(g.l.status.y, 976.0);
        let g = geo(2000, 1250, 1.25, &Panels::default()); // 1600 × 1000 DIP
        assert_eq!(g.l.client_w, 1600.0);
        assert_eq!(g.pt(120.0, 13.0), (150, 16));
        assert_eq!(g.px(layout::MENU_H), 33);
        assert_eq!(g.border_px(), 1);
        // 範囲外は収める
        assert_eq!(g.pt(5000.0, 5000.0), (1999, 1249));
    }

    #[test]
    fn terminal_header_probe() {
        let shown = Panels {
            term_visible: true,
            ..Panels::default()
        };
        let l = layout::layout(1600.0, 1000.0, &shown);
        let hd = l.term_header.unwrap();
        assert_eq!(hd.cy(), 702.0); // 691 + 11
    }

    #[test]
    fn votes() {
        assert!(vote_ok((3, 5)));
        assert!(!vote_ok((2, 5)));
        assert!(vote_ok((4, 4)));
        assert!(!vote_ok((0, 0)));
        let (ok, d) = join_parts(&[("a", (5, 5)), ("b", (1, 5))]);
        assert!(!ok);
        assert_eq!(d, "a 5/5, b 1/5");
    }

    /// ツリー（chrome_bg）| 分割線 | エディタ（bg）の合成画像で左端と枠の判定を確かめる
    fn synthetic(tree_px: i32, focus_tree: bool) -> (Shot, Geo) {
        let (w, h) = (800, 500);
        let t = &capture::LIGHT;
        let mut px = vec![t.bg; (w * h) as usize];
        for y in 0..h {
            for x in 0..tree_px {
                px[(y * w + x) as usize] = t.chrome_bg;
            }
            if focus_tree {
                px[(y * w) as usize] = t.focus_border;
            } else {
                px[(y * w + w - 1) as usize] = t.focus_border;
            }
        }
        let s = Shot::from_pixels((0, 0), w, h, px);
        let g = Geo::new(&s, &Panels::default(), 1.0);
        (s, g)
    }

    #[test]
    fn editor_left_and_focus() {
        let (s, g) = synthetic(244, true);
        assert_eq!(editor_left(&s, &g, capture::LIGHT.bg), Some(244));
        assert_eq!(tree_end(&s, &g, capture::LIGHT.chrome_bg), Some(244));
        assert_eq!(
            focus_of(&s, &g, capture::LIGHT.focus_border),
            Some(Focus::Tree)
        );
        let (s, g) = synthetic(276, false);
        assert_eq!(editor_left(&s, &g, capture::LIGHT.bg), Some(276));
        assert_eq!(
            focus_of(&s, &g, capture::LIGHT.focus_border),
            Some(Focus::Editor)
        );
        let (s, g) = synthetic(244, false);
        assert_eq!(focus_of(&s, &g, capture::LIGHT.bg), None);
    }

    #[test]
    fn diff_in_region() {
        let a = Shot::from_pixels((0, 0), 4, 4, vec![0; 16]);
        let mut p = vec![0; 16];
        p[5] = 1;
        p[15] = 1;
        let b = Shot::from_pixels((0, 0), 4, 4, p);
        assert_eq!(a.diff_count_in(&b, 0, 0, 3, 3), 1);
        assert_eq!(a.diff_count_in(&b, 0, 0, 4, 4), 2);
    }
}
