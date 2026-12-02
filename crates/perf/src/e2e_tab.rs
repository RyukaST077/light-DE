//! `ulide-perf e2e --only tab`：E60〜E79（specs/004-tab-management/contracts/perf-cli.md §2）。
//!
//! 「開く(p)」は単位 #3 と同じ（Ctrl+O → `#32770` → フルパス → IDOK）。タブの位置は probe の `tabs[i].rect`（物理ピクセル、
//! クライアント座標）から `ClientToScreen` で画面座標に直し、`SendInput` で左・中・右クリックとホバーを送る。各操作の後は
//! probe（`tabs`・`active`・`dialog`・`dialog_target`・`hover`・`tooltip`・`tabbar`）が期待の状態になるまで最大 5 秒待つ。
//! ダイアログ（C-004）は probe の `dialog` で判定し、Alt+N・Enter・Esc で答える。「ダイアログが出ない」は 1 秒待って
//! `dialog` が null。画素は GDI の取り込み（capture.rs）で判定する。

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::capture::{self, Shot, TOL, Theme};
use crate::dialog::{self, Answer};
use crate::e2e::{Step, client_info};
use crate::e2e_file::title_of;
use crate::fixtures::{self, Fixtures};
use crate::input::{self, Button, Mods};
use crate::layout::{self, Panels};
use crate::probe::{Full, ProbeWindow, Rect4, TabBar, TabInfo, fnv1a};
use crate::proc::{self, Ide};

type R = Result<String, String>;

/// 通常の状態遷移を待つ上限
const WAIT_MS: u64 = 5000;
/// 50 MB の読み込みを待つ上限
const WAIT_BIG_MS: u64 = 30_000;
/// アイドルを測る時間（E79）
const IDLE_SECS: u64 = 10;
const UNTITLED_TITLE: &str = "Ultra Lightweight IDE";

// ---------------------------------------------------------------------------------------------
// 純粋関数（座標・期待値）

/// DIP → 物理ピクセル
fn dip(v: f64, scale: f32) -> i32 {
    (v * f64::from(scale)).round() as i32
}

/// クリックする点（クライアント座標）：タブの閉じるボタンより左の部分の中央
fn click_pt(r: Rect4, scale: f32) -> (i32, i32) {
    let close_left = r.0 + r.2 - dip(24.0, scale);
    ((r.0 + close_left) / 2, r.1 + r.3 / 2)
}

/// 閉じるボタンの中央（タブの右端から 16 DIP、縦中央）
fn close_pt(r: Rect4, scale: f32) -> (i32, i32) {
    (r.0 + r.2 - dip(16.0, scale), r.1 + r.3 / 2)
}

/// 閉じるボタン（16 DIP 四方、右端から 8 DIP 内側）の矩形 [x0, y0, x1, y1)
fn close_box(r: Rect4, scale: f32) -> (i32, i32, i32, i32) {
    let (cx, cy) = close_pt(r, scale);
    let h = dip(8.0, scale);
    (cx - h, cy - h, cx + h, cy + h)
}

/// 矩形 `r` が表示域 `view` に（1 画素の丸めを許して）全部入るか
fn inside_view(r: Rect4, view: Rect4) -> bool {
    r.0 >= view.0 - 1 && r.0 + r.2 <= view.0 + view.2 + 1
}

/// `insert_at(bytes, at, ins)`：`at` バイト目の前に `ins` を入れたもの
fn insert_at(bytes: &[u8], at: usize, ins: &[u8]) -> Vec<u8> {
    let mut v = bytes.to_vec();
    v.splice(at..at, ins.iter().copied());
    v
}

/// A-011 の「›」1 回のスクロール後の `scroll`（DIP）：右に一部でも隠れている最初のタブが全部見える位置
/// （表示域より広いタブは左端を合わせる）。進む先が無ければ None。`scale` は DPI / 96
fn expected_step_right(tabs: &[TabInfo], bar: &TabBar, scale: f64) -> Option<f64> {
    const EPS: f64 = 0.01;
    let s = bar.scroll;
    let (vx, vw) = (f64::from(bar.view.0) / scale, f64::from(bar.view.2) / scale);
    tabs.iter()
        .map(|t| {
            let l = f64::from(t.rect.0) / scale - vx + s;
            (l, l + f64::from(t.rect.2) / scale)
        })
        .filter(|&(_, r)| r > s + vw + EPS)
        .map(|(l, r)| (r - vw).min(l))
        .find(|&to| to > s + EPS)
        .map(|to| to.clamp(0.0, bar.max_scroll))
}

// ---------------------------------------------------------------------------------------------
// 共通の操作（アイドル測定・E79 からも使う）

/// 起動直後（またはタブが 0 個）の IDE にタブを `n` 個作り、先頭から `k` 個に「a」を入力して未保存にする。
/// 操作はキーボードだけ（Ctrl+N・Ctrl+Tab・文字）
pub fn make_tabs(ide: &Ide, win: &ProbeWindow, n: usize, k: usize) -> Result<(), String> {
    let probe = |ms: u64, f: &dyn Fn(&Full) -> bool| dialog::wait_probe(win, ide, ms, f);
    let fg = || {
        input::ensure_foreground(ide.hwnd)
            .then_some(())
            .ok_or_else(|| "could not bring the window to the foreground".to_string())
    };
    fg()?;
    loop {
        let f = win.probe_full(ide.hwnd, 0).ok_or("probe did not answer")?;
        let cur = f.tabs.len();
        if cur >= n {
            break;
        }
        input::chord(Mods::CTRL, VK_N);
        let (ok, last) = probe(WAIT_MS, &|f: &Full| f.tabs.len() > cur);
        if !ok {
            return Err(format!(
                "Ctrl+N did not add a tab ({})",
                last.map_or("probe did not answer".into(), |f| f.tabs_brief())
            ));
        }
    }
    let f = win.probe_full(ide.hwnd, 0).ok_or("probe did not answer")?;
    let ids: Vec<u64> = f.tabs.iter().map(|t| t.id).collect();
    if ids.len() != n {
        return Err(format!("{} tabs, wanted {n}", ids.len()));
    }
    for (i, &id) in ids.iter().take(k).enumerate() {
        // Ctrl+Tab で i 番目のタブへ（末尾から始まるので 1 回目で先頭へ折り返す）
        for _ in 0..=n {
            let cur = win.probe_full(ide.hwnd, 0).ok_or("probe did not answer")?;
            if cur.active == Some(id) {
                break;
            }
            input::chord(Mods::CTRL, VK_TAB);
            probe(2000, &|f: &Full| f.active != cur.active);
        }
        let (ok, _) = probe(1000, &|f: &Full| f.active == Some(id));
        if !ok {
            return Err(format!("could not activate tab #{} with Ctrl+Tab", i + 1));
        }
        input::type_text("a");
        let dirty = |f: &Full| f.tab_by_id(id).is_some_and(|t| t.dirty);
        let (mut ok, _) = probe(1500, &dirty);
        if !ok {
            input::tap(VK_F6); // 入力が届いていないかもしれない
            input::type_text("a");
            ok = probe(WAIT_MS, &dirty).0;
        }
        if !ok {
            return Err(format!("typing did not dirty tab #{}", i + 1));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// 実行コンテキスト

struct Te<'a> {
    ide: Ide,
    win: ProbeWindow,
    fx: Fixtures,
    theme: &'static Theme,
    panels: Panels,
    shots: Option<&'a Path>,
    /// E65 の保存後の `tab_a.txt` の内容
    a_saved: Vec<u8>,
    /// E72 の「v」の後の `tab_b.txt` の内容（E73 の保存後に一致する）
    b_expect: Vec<u8>,
}

impl Te<'_> {
    // ------------------------------------------------------------ 共通の道具

    fn fg(&self) -> Result<(), String> {
        if input::ensure_foreground(self.ide.hwnd) {
            Ok(())
        } else {
            Err("could not bring the window to the foreground".into())
        }
    }

    fn full(&self) -> Result<Full, String> {
        self.win
            .probe_full(self.ide.hwnd, 0)
            .ok_or_else(|| "probe did not answer".to_string())
    }

    /// probe が `f` を満たすまで最大 `ms` 待つ。満たさなければ Err（`what` と最後の状態）
    fn wait(&self, what: &str, ms: u64, f: impl Fn(&Full) -> bool) -> Result<Full, String> {
        let (ok, last) = dialog::wait_probe(&self.win, &self.ide, ms, f);
        match (ok, last) {
            (true, Some(p)) => Ok(p),
            (_, last) => Err(format!(
                "{what}: not reached within {ms} ms ({})",
                last.map_or("probe did not answer".into(), |p| p.brief())
            )),
        }
    }

    /// `ms` の間 `f` が一度も成り立たないこと（「ダイアログが出ない」など）
    fn never(&self, what: &str, ms: u64, f: impl Fn(&Full) -> bool) -> Result<Full, String> {
        let (hit, last) = dialog::wait_probe(&self.win, &self.ide, ms, &f);
        match (hit, last) {
            (true, Some(p)) => Err(format!("{what}: it happened ({})", p.brief())),
            (_, Some(p)) => Ok(p),
            _ => Err("probe did not answer".into()),
        }
    }

    fn title(&self) -> String {
        title_of(self.ide.hwnd)
    }

    fn read(path: &Path) -> Result<Vec<u8>, String> {
        fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn info(&self) -> Result<(i32, i32, i32, i32, f32), String> {
        client_info(self.ide.hwnd).ok_or_else(|| "client area unavailable".to_string())
    }

    /// クライアント座標（物理ピクセル）→ 画面座標
    fn scr(&self, x: i32, y: i32) -> Result<(i32, i32), String> {
        let (ox, oy, ..) = self.info()?;
        Ok((ox + x, oy + y))
    }

    /// エディタ領域の中央（画面座標）
    fn editor_center(&self) -> Result<(i32, i32), String> {
        let (ox, oy, w, h, sc) = self.info()?;
        let l = layout::layout(w as f32 / sc, h as f32 / sc, &self.panels);
        Ok(input::dip_to_screen(
            (ox, oy),
            sc,
            f64::from(l.editor.cx()),
            f64::from(l.editor.cy()),
        ))
    }

    /// マウスをエディタ領域の中央へ（ホバー表示・ツールチップを避ける）
    fn dock(&self) -> Result<(), String> {
        let (x, y) = self.editor_center()?;
        input::mouse_move(x, y);
        Ok(())
    }

    fn tab_of(&self, name: &str) -> Result<(Full, TabInfo), String> {
        let f = self.full()?;
        let t = f
            .tab(name)
            .cloned()
            .ok_or_else(|| format!("tab {name} not found ({})", f.tabs_brief()))?;
        Ok((f, t))
    }

    /// タブ `name` を `button` でクリック（タブバーの表示域の中にあること）
    fn click_tab(&self, name: &str, button: Button) -> Result<(), String> {
        let (f, t) = self.tab_of(name)?;
        let sc = self.info()?.4;
        if !inside_view(t.rect, f.tabbar.view) {
            return Err(format!("tab {name} is outside the tab bar view"));
        }
        let (x, y) = click_pt(t.rect, sc);
        let (sx, sy) = self.scr(x, y)?;
        input::click(sx, sy, button);
        Ok(())
    }

    /// タブ `name` をクリックしてアクティブにする
    fn activate(&self, name: &str) -> Result<Full, String> {
        self.click_tab(name, Button::Left)?;
        self.wait(&format!("{name} active"), WAIT_MS, |f| {
            f.is_active(name) && !f.busy()
        })
    }

    fn ctrl_o_pick(&self, path: &Path) -> Result<(), String> {
        self.fg()?;
        input::chord(Mods::CTRL, VK_O);
        dialog::pick(&self.ide, path)
    }

    /// 開く(path) → `pred` が満たされるまで待つ
    fn open_wait(
        &self,
        path: &Path,
        what: &str,
        ms: u64,
        pred: impl Fn(&Full) -> bool,
    ) -> Result<Full, String> {
        self.ctrl_o_pick(path)?;
        self.wait(what, ms, |f| pred(f) && !f.busy() && f.dialog.is_none())
    }

    /// 開く(data の `name`) → そのタブがアクティブになるまで待つ
    fn open(&self, name: &str) -> Result<Full, String> {
        self.open_wait(
            &self.fx.data(name),
            &format!("{name} opened"),
            WAIT_MS,
            |f| f.is_active(name),
        )
    }

    /// エディタへ入力して `pred` を待つ。届かなければ F6（フォーカスの移動）を 1 回押して打ち直す
    fn type_in(&self, text: &str, pred: impl Fn(&Full) -> bool) -> Result<Full, String> {
        self.fg()?;
        input::type_text(text);
        if let (true, Some(p)) = dialog::wait_probe(&self.win, &self.ide, 1500, &pred) {
            return Ok(p);
        }
        input::tap(VK_F6);
        input::type_text(text);
        self.wait(&format!("typed {text:?}"), WAIT_MS, pred)
    }

    /// C-004 を待ち、確認の対象が `target` のタブであることを確かめる
    fn expect_c004(&self, target: &str) -> Result<Full, String> {
        let f = self.wait("dialog C-004", WAIT_MS, |f| f.dialog_is("C-004"))?;
        let id = f.tab(target).map(|t| t.id);
        if id.is_none() || f.dialog_target != id {
            return Err(format!(
                "C-004 target is {:?}, want {target} {:?} ({})",
                f.dialog_target,
                id,
                f.tabs_brief()
            ));
        }
        Ok(f)
    }

    /// 表示中の TaskDialog に `how` で答える（閉じるのは待たない：保存先ダイアログが続くことがある）
    fn answer(&self, how: Answer) {
        sleep(Duration::from_millis(150));
        how.send(&self.ide);
    }

    fn popup_open(&self) -> bool {
        self.ide
            .windows()
            .iter()
            .any(|w| w.class == "#32768" && w.visible)
    }

    /// 画面（クライアント全体）を取り込み、`f` で判定する。失敗なら 150 ms 間隔で最大 5 回取り直す。最後の画像を
    /// `--shots` に保存する。マウスはエディタの中央へ退避してから取る
    fn settle_px(
        &self,
        id: &str,
        mut f: impl FnMut(&Shot, &Full, f32) -> Result<String, String>,
    ) -> R {
        self.dock()?;
        sleep(Duration::from_millis(300));
        let mut last = String::from("no capture");
        for attempt in 0..6 {
            if attempt > 0 {
                sleep(Duration::from_millis(150));
            }
            let (ox, oy, w, h, sc) = self.info()?;
            let (Some(shot), Ok(full)) = (capture::capture(ox, oy, w, h), self.full()) else {
                last = "screen capture or probe failed".into();
                continue;
            };
            let r = f(&shot, &full, sc);
            if let Some(dir) = self.shots
                && (r.is_ok() || attempt == 5)
            {
                let _ = shot.save_bmp(&dir.join(format!("{id}.bmp")));
            }
            match r {
                Ok(d) => return Ok(d),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// タブ `name` の閉じるボタンの位置に `chrome_fg` の画素（●）がいくつあるか
    fn dot_pixels(&self, s: &Shot, f: &Full, sc: f32, name: &str) -> Result<usize, String> {
        let t = f.tab(name).ok_or_else(|| format!("tab {name} not found"))?;
        let (x0, y0, x1, y1) = close_box(t.rect, sc);
        Ok(s.count_near(x0, y0, x1, y1, self.theme.chrome_fg, 48))
    }

    /// 開いているタブをすべて閉じる（確認には Alt+N）。閉じたタブの数
    fn close_all(&self) -> Result<usize, String> {
        let mut closed = 0;
        for _ in 0..120 {
            let f = self.full()?;
            if f.tabs.is_empty() {
                return Ok(closed);
            }
            if f.dialog_is("C-004") {
                Answer::ALT_N.send(&self.ide);
                sleep(Duration::from_millis(300));
                closed += 1;
                continue;
            }
            let n = f.tabs.len();
            self.fg()?;
            input::chord(Mods::CTRL, VK_W);
            let (ok, last) = dialog::wait_probe(&self.win, &self.ide, 1500, |f| {
                f.tabs.len() < n || f.dialog_is("C-004")
            });
            if ok && last.is_some_and(|f| f.tabs.len() < n) {
                closed += 1;
            }
        }
        Err("could not close all tabs".into())
    }

    /// 前のステップの失敗で残ったダイアログ・メニューを片付ける
    fn recover(&self) {
        for _ in 0..3 {
            if dialog::file_dialog(&self.ide).is_some() {
                dialog::cancel_file_dialog(&self.ide);
                continue;
            }
            if self.popup_open() {
                input::tap(VK_ESCAPE);
                sleep(Duration::from_millis(200));
                continue;
            }
            match self.full().ok().and_then(|p| p.dialog) {
                Some(id) => {
                    let how = if id.starts_with("E-") {
                        Answer::Enter
                    } else {
                        Answer::Esc
                    };
                    how.send(&self.ide);
                    sleep(Duration::from_millis(300));
                }
                None => break,
            }
        }
    }

    fn step(&mut self, id: &'static str, f: impl FnOnce(&mut Self) -> R) -> Step {
        self.recover();
        let r = f(self);
        Step {
            id,
            pass: r.is_ok(),
            detail: match r {
                Ok(d) | Err(d) => d,
            },
        }
    }

    // ------------------------------------------------------------ E60〜E69

    fn e60(&mut self) -> R {
        for n in ["tab_a.txt", "tab_b.txt", "tab_c.txt"] {
            self.open(n)?;
        }
        let f = self.wait("tabs [tab_a, tab_b, tab_c], active tab_c", WAIT_MS, |f| {
            f.tab_names() == ["tab_a.txt", "tab_b.txt", "tab_c.txt"] && f.is_active("tab_c.txt")
        })?;
        let want = fnv1a(fixtures::tab_text('c').as_bytes());
        if f.p.hash != want {
            return Err(format!("hash {:016x}, want {want:016x}", f.p.hash));
        }
        let bg = self.theme.tab_active_bg;
        let px = self.settle_px("E60", |s, f, _| {
            let t = f.tab("tab_c.txt").ok_or("tab_c missing")?;
            let (x, y, w, h) = t.rect;
            let n = s.count_near(x, y, x + w, y + h, bg, TOL);
            let area = (w * h) as usize;
            if n * 10 >= area * 6 {
                Ok(format!("tab_c rect: {n}/{area} tab_active_bg pixels"))
            } else {
                Err(format!(
                    "tab_c rect has only {n}/{area} tab_active_bg pixels (need >= 60%)"
                ))
            }
        })?;
        Ok(format!(
            "tabs [tab_a, tab_b, tab_c], active tab_c, hash ok; {px}"
        ))
    }

    fn e61(&mut self) -> R {
        let mut parts = Vec::new();
        for (name, c) in [("tab_a.txt", 'a'), ("tab_b.txt", 'b')] {
            self.click_tab(name, Button::Left)?;
            let want = fnv1a(fixtures::tab_text(c).as_bytes());
            let f = self.wait(&format!("{name} active with its content"), WAIT_MS, |f| {
                f.is_active(name) && f.p.hash == want
            })?;
            parts.push(format!("{name} hash {:016x}", f.p.hash));
        }
        Ok(parts.join("; "))
    }

    fn e62(&mut self) -> R {
        let upper = self.fx.data("TAB_A.TXT");
        self.ctrl_o_pick(&upper)?;
        self.wait("tab_a active, 3 tabs", WAIT_MS, |f| {
            f.is_active("tab_a.txt") && f.tabs.len() == 3 && f.dialog.is_none()
        })?;
        sleep(Duration::from_millis(500));
        let f = self.full()?;
        if f.tabs.len() != 3 || !f.is_active("tab_a.txt") {
            return Err(format!("a tab was added or lost ({})", f.tabs_brief()));
        }
        Ok("TAB_A.TXT activated the existing tab_a; still 3 tabs".into())
    }

    fn e63(&mut self) -> R {
        self.click_tab("tab_c.txt", Button::Left)?;
        self.wait("tab_c active", WAIT_MS, |f| f.is_active("tab_c.txt"))?;
        self.fg()?;
        input::chord(Mods::CTRL, VK_TAB);
        self.wait("Ctrl+Tab wraps to tab_a", WAIT_MS, |f| {
            f.is_active("tab_a.txt")
        })?;
        input::chord(Mods::CTRL_SHIFT, VK_TAB);
        self.wait("Ctrl+Shift+Tab back to tab_c", WAIT_MS, |f| {
            f.is_active("tab_c.txt")
        })?;
        Ok("Ctrl+Tab: tab_c -> tab_a (wrap); Ctrl+Shift+Tab: tab_a -> tab_c".into())
    }

    fn e64(&mut self) -> R {
        let h_open = fnv1a(fixtures::lines100().as_bytes());
        let f = self.open("lines100.txt")?;
        if f.p.hash != h_open {
            return Err(format!(
                "lines100 hash {:016x}, want {h_open:016x}",
                f.p.hash
            ));
        }
        self.fg()?;
        input::key(VK_HOME, true, false);
        input::repeat(VK_DOWN, 49);
        self.wait("caret on line 50", WAIT_MS, |f| f.p.line == 50)?;
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        input::chord(shift, VK_DOWN);
        input::chord(shift, VK_DOWN);
        self.wait("selection down to line 52", WAIT_MS, |f| {
            f.p.line == 52 && f.p.sel.0 != f.p.sel.1
        })?;
        let top0 = self.full()?.p.top;
        let (ex, ey) = self.editor_center()?;
        input::wheel(ex, ey, -2);
        self.wait("wheel scrolled the view", WAIT_MS, |f| f.p.top > top0)?;
        let typed = self.type_in("x", |f| f.dirty() && f.p.hash != h_open)?;
        let before = (typed.p.line, typed.p.sel, typed.p.top);
        // 別のタブへ → 戻る
        let a = self.activate("tab_a.txt")?;
        let h_a = fnv1a(fixtures::tab_text('a').as_bytes());
        if a.p.hash != h_a || a.dirty() {
            return Err(format!(
                "tab_a changed by the edit in lines100 ({})",
                a.brief()
            ));
        }
        let back = self.activate("lines100.txt")?;
        let after = (back.p.line, back.p.sel, back.p.top);
        if back.p.hash != typed.p.hash || after != before {
            return Err(format!(
                "state differs after switching back: (line, sel, top) {after:?} vs {before:?}, hash {:016x} vs {:016x}",
                back.p.hash, typed.p.hash
            ));
        }
        // Ctrl+Z：lines100 の「x」だけが消える
        self.fg()?;
        input::key(VK_Z, true, false);
        let undone = self.wait("Ctrl+Z restores the opened content", WAIT_MS, |f| {
            f.is_active("lines100.txt") && f.p.hash == h_open
        })?;
        let a2 = self.activate("tab_a.txt")?;
        if a2.p.hash != h_a {
            return Err(format!(
                "tab_a hash changed to {:016x} (want {h_a:016x})",
                a2.p.hash
            ));
        }
        Ok(format!(
            "line/sel/top preserved {before:?}; Ctrl+Z hash {:016x} = opened; tab_a untouched",
            undone.p.hash
        ))
    }

    fn e65(&mut self) -> R {
        self.activate("tab_a.txt")?;
        let text = fixtures::tab_text('a');
        let first = text.lines().next().map_or(0, str::len);
        let want = insert_at(text.as_bytes(), first, b"y");
        self.fg()?;
        input::tap(VK_END);
        let want_h = fnv1a(&want);
        let typed = self.type_in("y", |f| f.dirty() && f.p.hash == want_h)?;
        let title = self.title();
        if !title.starts_with("tab_a.txt●") {
            return Err(format!("title after typing: {title:?} (want tab_a.txt●…)"));
        }
        let marked = typed.tab("tab_a.txt").is_some_and(|t| t.dirty);
        if !marked || typed.doc.as_ref().is_none_or(|d| !d.dirty) {
            return Err(format!("dirty flags not set ({})", typed.tabs_brief()));
        }
        let dot = self.settle_px("E65", |s, f, sc| {
            let n = self.dot_pixels(s, f, sc, "tab_a.txt")?;
            if n >= 8 {
                Ok(format!("{n} chrome_fg pixels in tab_a's close box"))
            } else {
                Err(format!(
                    "only {n} chrome_fg pixels in tab_a's close box (need >= 8)"
                ))
            }
        })?;
        // 保存
        self.fg()?;
        input::chord(Mods::CTRL, VK_S);
        let saved = self.wait("saved (not dirty)", WAIT_MS, |f| {
            f.is_active("tab_a.txt") && !f.dirty() && !f.busy() && f.dialog.is_none()
        })?;
        let disk = Self::read(&self.fx.data("tab_a.txt"))?;
        if disk != want {
            return Err(format!(
                "tab_a.txt on disk is {:016x} ({} bytes), want {:016x} ({} bytes)",
                fnv1a(&disk),
                disk.len(),
                want_h,
                want.len()
            ));
        }
        let after = self.title();
        if after.contains('●') {
            return Err(format!("title after saving still has the mark: {after:?}"));
        }
        self.a_saved = disk;
        Ok(format!(
            "title {title:?}; {dot}; saved, title {after:?}, {}",
            saved.tabs_brief()
        ))
    }

    fn e66(&mut self) -> R {
        self.type_in("z", |f| f.is_active("tab_a.txt") && f.dirty())?;
        let a_id = self.tab_of("tab_a.txt")?.1.id;
        self.click_tab("tab_b.txt", Button::Left)?;
        let f = self.wait("tab_b active", WAIT_MS, |f| f.is_active("tab_b.txt"))?;
        let title = self.title();
        if !title.starts_with("tab_b.txt") || title.contains('●') {
            return Err(format!("title with tab_b active: {title:?}"));
        }
        if f.dirty() || f.doc_name() != "tab_b.txt" {
            return Err(format!("status/doc is not tab_b, clean ({})", f.brief()));
        }
        let dot = self.settle_px("E66", |s, f, sc| {
            let t = f.tab("tab_a.txt").ok_or("tab_a missing")?;
            if !t.dirty {
                return Err("tab_a is not dirty any more".into());
            }
            let n = self.dot_pixels(s, f, sc, "tab_a.txt")?;
            if n >= 8 {
                Ok(format!("{n} chrome_fg pixels (●) remain in tab_a"))
            } else {
                Err(format!("only {n} chrome_fg pixels in tab_a's close box"))
            }
        })?;
        // マウスを tab_a の閉じるボタンの上へ → ホバーとツールチップ
        let (_, t) = self.tab_of("tab_a.txt")?;
        let sc = self.info()?.4;
        let (cx, cy) = close_pt(t.rect, sc);
        let (sx, sy) = self.scr(cx, cy)?;
        input::mouse_move(sx, sy);
        let t0 = Instant::now();
        let hov = self.wait("hover on tab_a's close box with tooltip", 2000, |f| {
            f.hover.is_some_and(|h| h.id == a_id && h.close) && f.tooltip == Some(a_id)
        })?;
        let tip_ms = t0.elapsed().as_millis();
        // マウスをエディタの中へ → ツールチップが消える
        self.dock()?;
        self.wait("tooltip gone after leaving the tab", 1000, |f| {
            f.tooltip.is_none() && f.hover.is_none()
        })?;
        Ok(format!(
            "{dot}; title {title:?}; hover {{tab_a, close}} and tooltip after ~{tip_ms} ms ({}); tooltip cleared on leave",
            hov.tabs_brief()
        ))
    }

    fn e67(&mut self) -> R {
        self.activate("tab_a.txt")?;
        let n = self.full()?.tabs.len();
        self.fg()?;
        input::chord(Mods::CTRL, VK_W);
        self.expect_c004("tab_a.txt")?;
        self.answer(Answer::Esc);
        let f = self.wait("dialog closed, tab_a kept dirty", WAIT_MS, |f| {
            f.dialog.is_none() && f.tab("tab_a.txt").is_some_and(|t| t.dirty)
        })?;
        if f.tabs.len() != n {
            return Err(format!("tab count changed {n} -> {}", f.tabs.len()));
        }
        let disk = Self::read(&self.fx.data("tab_a.txt"))?;
        if disk != self.a_saved {
            return Err("tab_a.txt on disk changed".into());
        }
        Ok(format!("Esc kept tab_a (dirty), {n} tabs, file unchanged"))
    }

    fn e68(&mut self) -> R {
        self.fg()?;
        input::chord(Mods::CTRL, VK_W);
        self.expect_c004("tab_a.txt")?;
        self.answer(Answer::ALT_N);
        let f = self.wait("tab_a closed, tab_b active", WAIT_MS, |f| {
            f.dialog.is_none() && f.tab("tab_a.txt").is_none() && f.is_active("tab_b.txt")
        })?;
        let disk = Self::read(&self.fx.data("tab_a.txt"))?;
        if disk != self.a_saved {
            return Err("tab_a.txt on disk differs from the E65 saved content".into());
        }
        Ok(format!(
            "Alt+N closed tab_a without saving; file = E65 content; active tab_b ({})",
            f.tabs_brief()
        ))
    }

    fn e69(&mut self) -> R {
        let path = self.fx.data("tab_b.txt");
        let orig = Self::read(&path)?;
        let want = insert_at(&orig, 0, b"w");
        let want_h = fnv1a(&want);
        self.type_in("w", |f| {
            f.is_active("tab_b.txt") && f.dirty() && f.p.hash == want_h
        })?;
        self.fg()?;
        input::chord(Mods::CTRL, VK_W);
        self.expect_c004("tab_b.txt")?;
        self.answer(Answer::Enter);
        self.wait("tab_b closed", WAIT_MS, |f| {
            f.dialog.is_none() && f.tab("tab_b.txt").is_none()
        })?;
        let disk = Self::read(&path)?;
        if disk != want {
            return Err(format!(
                "tab_b.txt on disk {:016x} ({} bytes), want {want_h:016x} ({} bytes)",
                fnv1a(&disk),
                disk.len(),
                want.len()
            ));
        }
        Ok("Enter (save and close) wrote tab_b.txt = IDE content and closed the tab".into())
    }

    // ------------------------------------------------------------ E70〜E79

    fn e70(&mut self) -> R {
        let f = self.full()?;
        if !f.is_active("tab_c.txt") {
            self.activate("tab_c.txt")?;
        }
        let n = self.full()?.tabs.len();
        self.fg()?;
        input::chord(Mods::CTRL, VK_W);
        let f = self.never("a dialog appeared closing a saved tab", 1000, |f| {
            f.dialog.is_some()
        })?;
        if f.tab("tab_c.txt").is_some() || f.tabs.len() != n - 1 {
            return Err(format!("tab_c did not close ({})", f.tabs_brief()));
        }
        if dialog::task_dialog(&self.ide).is_some() {
            return Err("a TaskDialog window is visible".into());
        }
        Ok("saved tab_c closed with no dialog".into())
    }

    fn e71(&mut self) -> R {
        let n0 = self.full()?.tabs.len();
        self.fg()?;
        input::chord(Mods::CTRL, VK_N);
        let f = self.wait("new untitled tab", WAIT_MS, |f| f.tabs.len() == n0 + 1)?;
        let id = f.active.ok_or("no active tab")?;
        let want_h = fnv1a(b"n");
        self.type_in("n", |f| {
            f.active == Some(id) && f.dirty() && f.p.hash == want_h
        })?;
        // Ctrl+W → C-004 → Enter（保存して閉じる）→ 保存ダイアログ → Esc
        input::chord(Mods::CTRL, VK_W);
        self.wait("dialog C-004", WAIT_MS, |f| f.dialog_is("C-004"))?;
        self.answer(Answer::Enter);
        dialog::wait_file_dialog(&self.ide, dialog::DIALOG_WAIT)
            .ok_or("save dialog did not appear after Enter")?;
        sleep(Duration::from_millis(300));
        if !dialog::cancel_file_dialog(&self.ide) {
            return Err("save dialog did not close on Esc".into());
        }
        self.wait(
            "tab kept dirty after cancelling the save dialog",
            WAIT_MS,
            |f| f.dialog.is_none() && f.tab_by_id(id).is_some_and(|t| t.dirty),
        )?;
        sleep(Duration::from_millis(500));
        let f = self.full()?;
        if f.dialog.is_some() || dialog::file_dialog(&self.ide).is_some() {
            return Err(format!("a dialog came back after Esc ({})", f.brief()));
        }
        // もう一度 → 保存先
        let dst = self.fx.work("n1.txt");
        input::chord(Mods::CTRL, VK_W);
        self.wait("dialog C-004 again", WAIT_MS, |f| f.dialog_is("C-004"))?;
        self.answer(Answer::Enter);
        dialog::pick(&self.ide, &dst)?;
        self.wait("tab closed after saving", WAIT_MS, |f| {
            f.dialog.is_none() && f.tab_by_id(id).is_none() && f.tabs.len() == n0
        })?;
        let disk = Self::read(&dst)?;
        if disk != b"n" {
            return Err(format!("n1.txt is {} bytes, want \"n\"", disk.len()));
        }
        Ok("Esc in the save dialog kept the dirty tab (S-21); second try wrote n1.txt = \"n\" and closed".into())
    }

    fn e72(&mut self) -> R {
        for n in ["tab_a.txt", "tab_b.txt", "tab_c.txt"] {
            self.open(n)?;
        }
        self.activate("tab_b.txt")?;
        let orig = Self::read(&self.fx.data("tab_b.txt"))?;
        self.b_expect = insert_at(&orig, 0, b"v");
        let want_h = fnv1a(&self.b_expect);
        self.type_in("v", |f| {
            f.is_active("tab_b.txt") && f.dirty() && f.p.hash == want_h
        })?;
        self.activate("tab_a.txt")?;
        // tab_b を中クリック → C-004、対象は tab_b、アクティブは tab_a のまま
        self.click_tab("tab_b.txt", Button::Middle)?;
        let f = self.expect_c004("tab_b.txt")?;
        if !f.is_active("tab_a.txt") {
            return Err(format!(
                "active tab changed by the middle click ({})",
                f.tabs_brief()
            ));
        }
        self.answer(Answer::Esc);
        self.wait("dialog closed, tab_b kept dirty", WAIT_MS, |f| {
            f.dialog.is_none()
                && f.is_active("tab_a.txt")
                && f.tab("tab_b.txt").is_some_and(|t| t.dirty)
        })?;
        // tab_c の × をホバーで出してからクリック
        let (_, t) = self.tab_of("tab_c.txt")?;
        let c_id = t.id;
        let sc = self.info()?.4;
        let (cx, cy) = close_pt(t.rect, sc);
        let (sx, sy) = self.scr(cx, cy)?;
        input::mouse_move(sx, sy);
        self.wait("hover on tab_c's close box", 2000, |f| {
            f.hover.is_some_and(|h| h.id == c_id && h.close)
        })?;
        input::click(sx, sy, Button::Left);
        self.wait("tab_c closed", WAIT_MS, |f| f.tab("tab_c.txt").is_none())?;
        let f = self.never("a dialog appeared closing a saved tab with ×", 1000, |f| {
            f.dialog.is_some()
        })?;
        if !f.is_active("tab_a.txt") {
            return Err(format!("active tab changed by ×: ({})", f.tabs_brief()));
        }
        Ok(
            "middle click asked about tab_b (active stayed tab_a); × closed tab_c without a dialog"
                .into(),
        )
    }

    fn e73(&mut self) -> R {
        self.click_tab("tab_b.txt", Button::Right)?;
        let end = Instant::now() + Duration::from_secs(3);
        while !self.popup_open() {
            if Instant::now() >= end {
                return Err("tab context menu (#32768) did not appear".into());
            }
            sleep(Duration::from_millis(50));
        }
        sleep(Duration::from_millis(200));
        input::tap(VK_S);
        let f = self.wait(
            "tab_b saved via the menu, tab_a still active",
            WAIT_MS,
            |f| {
                f.dialog.is_none()
                    && f.is_active("tab_a.txt")
                    && f.tab("tab_b.txt").is_some_and(|t| !t.dirty)
            },
        )?;
        let disk = Self::read(&self.fx.data("tab_b.txt"))?;
        if disk != self.b_expect {
            return Err(format!(
                "tab_b.txt on disk {:016x} ({} bytes), want {:016x} ({} bytes)",
                fnv1a(&disk),
                disk.len(),
                fnv1a(&self.b_expect),
                self.b_expect.len()
            ));
        }
        Ok(format!(
            "menu 保存(S) saved tab_b; file = content; active tab_a ({})",
            f.tabs_brief()
        ))
    }

    fn e74(&mut self) -> R {
        let closed = self.close_all()?;
        self.wait("no tabs", WAIT_MS, |f| f.tabs.is_empty() && f.doc.is_none())?;
        let title = self.title();
        if title != UNTITLED_TITLE {
            return Err(format!("title {title:?}, want {UNTITLED_TITLE:?}"));
        }
        let lnum = self.theme.line_number;
        let guide = self.settle_px("E74", |s, _, sc| {
            let (_, _, w, h, _) = self.info()?;
            let l = layout::layout(w as f32 / sc, h as f32 / sc, &self.panels);
            let (cx, cy) = (
                dip(f64::from(l.editor.cx()), sc),
                dip(f64::from(l.editor.cy()), sc),
            );
            let (rx, ry) = (dip(200.0, sc), dip(60.0, sc));
            let n = s.count_near(cx - rx, cy - ry, cx + rx, cy + ry, lnum, 48);
            if n >= 15 {
                Ok(format!(
                    "{n} line_number-colored pixels near the editor centre"
                ))
            } else {
                Err(format!(
                    "only {n} line_number-colored pixels near the editor centre (need >= 15)"
                ))
            }
        })?;
        // 何も起きない操作
        self.fg()?;
        input::chord(Mods::CTRL, VK_S);
        input::chord(Mods::CTRL, VK_W);
        input::chord(Mods::CTRL, VK_TAB);
        sleep(Duration::from_millis(600));
        let g = self.full()?;
        if g.dialog.is_some() || !g.tabs.is_empty() || dialog::file_dialog(&self.ide).is_some() {
            return Err(format!(
                "Ctrl+S/W/Tab changed something with no tabs ({})",
                g.brief()
            ));
        }
        // Ctrl+N で 1 つ
        input::chord(Mods::CTRL, VK_N);
        self.wait("Ctrl+N creates one tab", WAIT_MS, |f| f.tabs.len() == 1)?;
        Ok(format!(
            "closed {closed} tabs; title {title:?}; {guide}; Ctrl+S/W/Tab inert; Ctrl+N -> 1 tab"
        ))
    }

    fn e75(&mut self) -> R {
        self.fg()?;
        for _ in 0..30 {
            input::chord(Mods::CTRL, VK_N);
        }
        let f = self.wait("31 tabs with scroll arrows", WAIT_MS, |f| {
            f.tabs.len() == 31 && f.tabbar.arrows
        })?;
        let view = f.tabbar.view;
        // Ctrl+Tab ×30：アクティブなタブが毎回表示域の内側
        let mut prev = f.active;
        for i in 1..=30 {
            input::chord(Mods::CTRL, VK_TAB);
            let g = self.wait(
                &format!("Ctrl+Tab #{i}: active tab inside the view"),
                3000,
                |g| {
                    g.active != prev
                        && g.active_tab()
                            .is_some_and(|t| inside_view(t.rect, g.tabbar.view))
                },
            )?;
            prev = g.active;
        }
        // 先頭のタブへ（scroll 0）
        let mut f = self.full()?;
        for _ in 0..3 {
            if f.active == f.tabs.first().map(|t| t.id) {
                break;
            }
            input::chord(Mods::CTRL, VK_TAB);
            let before = f.active;
            f = self.wait("Ctrl+Tab to the first tab", 3000, |g| g.active != before)?;
        }
        let f = self.wait("first tab active at scroll 0", 3000, |g| {
            g.active == g.tabs.first().map(|t| t.id) && g.tabbar.scroll < 0.5
        })?;
        // › を 1 回クリック
        let sc = self.info()?.4;
        let right = f
            .tabbar
            .arrow_right
            .ok_or("no right arrow rect in the probe")?;
        let want = expected_step_right(&f.tabs, &f.tabbar, f64::from(f.p.dpi) / 96.0)
            .ok_or("nothing to scroll to on the right")?;
        let (sx, sy) = self.scr(right.0 + right.2 / 2, right.1 + right.3 / 2)?;
        let s0 = f.tabbar.scroll;
        input::click(sx, sy, Button::Left);
        let g = self.wait("scroll increased after clicking ›", 3000, |g| {
            g.tabbar.scroll > s0 + 0.5
        })?;
        let got = g.tabbar.scroll;
        let tol = 1.6_f64.max(2.0 / f64::from(sc));
        if (got - want).abs() > tol {
            return Err(format!(
                "scroll {got:.1} after ›, want {want:.1} (A-011/B07), view {view:?}"
            ));
        }
        Ok(format!(
            "31 tabs, arrows on; all 30 Ctrl+Tab kept the active tab inside the view; › scrolled {s0:.1} -> {got:.1} (B07 value {want:.1})"
        ))
    }

    fn e76(&mut self) -> R {
        self.close_all()?;
        self.wait("no tabs", WAIT_MS, |f| f.tabs.is_empty())?;
        let a = self.fx.data.join("dup").join("a").join("main.rs");
        let b = self.fx.data.join("dup").join("b").join("main.rs");
        self.open_wait(&a, "main.rs (a) opened", WAIT_MS, |f| {
            f.tab_names() == ["main.rs"]
        })?;
        let two = self.open_wait(&b, "two main.rs tabs with parent folders", WAIT_MS, |f| {
            f.tab_names() == ["main.rs — a", "main.rs — b"]
        })?;
        self.fg()?;
        input::chord(Mods::CTRL, VK_W);
        let one = self.wait("one tab, plain name", WAIT_MS, |f| {
            f.tab_names() == ["main.rs"] && f.dialog.is_none()
        })?;
        Ok(format!(
            "{:?} -> after Ctrl+W {:?}",
            two.tab_names(),
            one.tab_names()
        ))
    }

    fn e77(&mut self) -> R {
        self.open("tab_a.txt")?;
        let n = self.full()?.tabs.len();
        input::tap(VK_F6);
        sleep(Duration::from_millis(300));
        // フォーカスがエディタに無いこと：文字が文書に入らない
        input::type_text("q");
        sleep(Duration::from_millis(300));
        let f = self.full()?;
        if f.dirty() {
            return Err(
                "typing after F6 reached the editor (focus did not move to the tree)".into(),
            );
        }
        input::chord(Mods::CTRL, VK_W);
        let f = self.wait("active tab closed with the tree focused", WAIT_MS, |f| {
            f.tabs.len() == n - 1 && f.tab("tab_a.txt").is_none() && f.dialog.is_none()
        })?;
        Ok(format!(
            "Ctrl+W with tree focus closed the active tab ({})",
            f.tabs_brief()
        ))
    }

    fn e78(&mut self) -> R {
        let max = self.fx.data("max.txt");
        let tab_a = self.fx.data("tab_a.txt");
        self.fg()?;
        input::chord(Mods::CTRL, VK_O);
        dialog::pick(&self.ide, &max)?;
        // max.txt の読み込みが終わる前に tab_a を開く
        self.ctrl_o_pick(&tab_a)?;
        let f = self.wait("both max.txt and tab_a.txt as tabs", WAIT_BIG_MS, |f| {
            f.tab("max.txt").is_some() && f.tab("tab_a.txt").is_some()
        })?;
        self.wait("max.txt loaded", WAIT_BIG_MS, |f| {
            !f.busy() && f.dialog.is_none()
        })?;
        let g = self.activate("max.txt")?;
        let g = if g.p.len == fixtures::MAX_BYTES {
            g
        } else {
            self.wait("max.txt content in the buffer", WAIT_BIG_MS, |f| {
                f.is_active("max.txt") && f.p.len == fixtures::MAX_BYTES && !f.busy()
            })?
        };
        Ok(format!(
            "both tabs exist ({}); max.txt len {}",
            f.tabs_brief(),
            g.p.len
        ))
    }

    fn e79(&mut self, paint_log: &Path) -> R {
        self.close_all()?;
        make_tabs(&self.ide, &self.win, 10, 3)?;
        let f = self.wait("10 tabs, 3 dirty", WAIT_MS, |f| {
            f.tabs.len() == 10 && f.tabs.iter().filter(|t| t.dirty).count() == 3
        })?;
        self.dock()?;
        // 単位 #11：未保存のタブは最後の編集の 5 秒後に 1 回だけ退避される（ADR-011）。それが終わってから測る
        self.wait(
            "the unsaved tabs are backed up",
            15_000,
            Full::recovery_settled,
        )?;
        sleep(Duration::from_secs(3));
        let idle_start = proc::qpc();
        let cpu0 = self.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
        sleep(Duration::from_secs(IDLE_SECS));
        let cpu1 = self.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
        let idle_end = proc::qpc();
        let delta = cpu1.saturating_sub(cpu0);
        // 対照：実際に 1 文字入力し、同じ記録に WM_PAINT が現れることを確かめる。
        self.fg()?;
        let before = self.full()?.p.len;
        let control_start = proc::qpc();
        input::type_text("b");
        self.wait("repaint control inserted one character", WAIT_MS, |f| {
            f.p.len == before + 1
        })?;
        sleep(Duration::from_millis(300));
        let control_end = proc::qpc();
        if !dialog::close_ide(&mut self.ide, &self.win) {
            return Err("the IDE did not close and flush its paint log".into());
        }
        let log =
            fs::read_to_string(paint_log).map_err(|e| format!("cannot read paint log: {e}"))?;
        let (paints, dropped) = crate::paintprof::parse_paint_log(&log);
        if dropped != 0
            || !log
                .lines()
                .last()
                .is_some_and(|line| line == "{\"dropped\":0}")
        {
            return Err("the paint log is incomplete".into());
        }
        let updates = paints
            .iter()
            .filter(|p| p.t0 < idle_end && p.t1 >= idle_start)
            .count();
        let control = paints
            .iter()
            .filter(|p| p.t0 >= control_start && p.t1 <= control_end)
            .count();
        let detail = format!(
            "{} tabs, {} dirty; over {IDLE_SECS} s idle: CPU time +{delta} x100ns, WM_PAINT {updates} (control: typing one character -> {control} paint(s))",
            f.tabs.len(),
            f.tabs.iter().filter(|t| t.dirty).count()
        );
        if control == 0 {
            return Err(format!(
                "{detail}: the update counter did not see a known repaint"
            ));
        }
        if delta == 0 && updates == 0 {
            Ok(detail)
        } else {
            Err(detail)
        }
    }
}

/// IDE を起動して E60〜E79 を順に実行する。起動できない・最前面にできない場合は Err（終了コード 2）
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    if let Some(d) = shots {
        fs::create_dir_all(d).map_err(|e| format!("--shots: {e}"))?;
    }
    let run_id = format!("{}-{}", std::process::id(), proc::qpc());
    let me: PathBuf = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let fx = Fixtures::prepare(&run_id, &me)?;
    let paint_log = fx.work.join("e79-paint.jsonl");
    let ide = proc::launch_with_env(exe, &[(proc::PAINT_LOG_ENV, &paint_log.to_string_lossy())])?;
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
    let mut te = Te {
        ide,
        win,
        fx,
        theme: capture::detect_theme(),
        panels: Panels::default(),
        shots,
        a_saved: Vec::new(),
        b_expect: Vec::new(),
    };
    if !input::ensure_foreground(te.ide.hwnd) {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    let (_, first) = dialog::wait_probe(&te.win, &te.ide, 5000, |_| true);
    let first = first.ok_or("EditorProbe did not answer (WM_APP+0x50)")?;
    if first.tabs.is_empty() {
        return Err("the probe has no `tabs` (the IDE predates unit #4?)".into());
    }
    te.dock()?;
    let mut steps = vec![te.step("E60", Te::e60)];
    steps.push(te.step("E61", Te::e61));
    steps.push(te.step("E62", Te::e62));
    steps.push(te.step("E63", Te::e63));
    steps.push(te.step("E64", Te::e64));
    steps.push(te.step("E65", Te::e65));
    steps.push(te.step("E66", Te::e66));
    steps.push(te.step("E67", Te::e67));
    steps.push(te.step("E68", Te::e68));
    steps.push(te.step("E69", Te::e69));
    steps.push(te.step("E70", Te::e70));
    steps.push(te.step("E71", Te::e71));
    steps.push(te.step("E72", Te::e72));
    steps.push(te.step("E73", Te::e73));
    steps.push(te.step("E74", Te::e74));
    steps.push(te.step("E75", Te::e75));
    steps.push(te.step("E76", Te::e76));
    steps.push(te.step("E77", Te::e77));
    steps.push(te.step("E78", Te::e78));
    steps.push(te.step("E79", |te| te.e79(&paint_log)));
    if !te.ide.wait_exit(0) {
        dialog::close_ide(&mut te.ide, &te.win);
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u64, x: i32, w: i32) -> TabInfo {
        TabInfo {
            id,
            name: format!("t{id}"),
            dirty: false,
            ro: false,
            rect: (x, 26, w, 30),
        }
    }

    #[test]
    fn click_and_close_points_follow_scale() {
        let r = (240, 26, 120, 30);
        // 100%：閉じるボタンの中央は右端から 16、クリックは閉じるボタンの左の中央
        assert_eq!(close_pt(r, 1.0), (344, 41));
        assert_eq!(click_pt(r, 1.0), ((240 + 336) / 2, 41));
        assert_eq!(close_box(r, 1.0), (336, 33, 352, 49));
        // 150%
        assert_eq!(close_pt((360, 39, 180, 45), 1.5), (360 + 180 - 24, 39 + 22));
        // クリック点は閉じるボタンの外
        let (cx, _) = click_pt(r, 1.0);
        assert!(cx < close_box(r, 1.0).0);
    }

    #[test]
    fn view_containment_allows_one_pixel_rounding() {
        let view = (260, 26, 900, 30);
        assert!(inside_view((260, 26, 120, 30), view));
        assert!(inside_view((259, 26, 120, 30), view));
        assert!(!inside_view((258, 26, 120, 30), view));
        assert!(inside_view((1040, 26, 120, 30), view));
        assert!(inside_view((1041, 26, 120, 30), view));
        assert!(!inside_view((1042, 26, 120, 30), view));
    }

    #[test]
    fn insert_bytes() {
        assert_eq!(insert_at(b"abc", 3, b"y"), b"abcy");
        assert_eq!(insert_at(b"abc", 0, b"w"), b"wabc");
    }

    /// 100% の表示域 [260, 1160)（幅 900）に 120 DIP のタブを並べる。9 個目の右端 1080+260... を使った B07 の確認
    #[test]
    fn step_right_matches_b07() {
        let bar = TabBar {
            scroll: 0.0,
            max_scroll: 300.0,
            arrows: true,
            view: (260, 26, 900, 30),
            arrow_left: Some((240, 26, 20, 30)),
            arrow_right: Some((1160, 26, 20, 30)),
        };
        // 120 幅 × 10 個：表示域に 7.5 個。8 個目（x = 260 + 840）は半分隠れる → 右端 960 を表示域の右端（900）に
        let tabs: Vec<TabInfo> = (0..10)
            .map(|i| tab(i + 1, 260 + 120 * i as i32, 120))
            .collect();
        assert_eq!(expected_step_right(&tabs, &bar, 1.0), Some(60.0));
        // scroll 60 の状態（全タブが 60 左にずれる）→ 次は 9 個目が隠れている
        let bar2 = TabBar {
            scroll: 60.0,
            ..bar.clone()
        };
        let tabs2: Vec<TabInfo> = (0..10)
            .map(|i| tab(i + 1, 200 + 120 * i as i32, 120))
            .collect();
        assert_eq!(expected_step_right(&tabs2, &bar2, 1.0), Some(180.0));
        // 末端（max_scroll）では進めない
        let bar3 = TabBar {
            scroll: 300.0,
            ..bar
        };
        let tabs3: Vec<TabInfo> = (0..10)
            .map(|i| tab(i + 1, -40 + 120 * i as i32, 120))
            .collect();
        assert_eq!(expected_step_right(&tabs3, &bar3, 1.0), None);
    }

    #[test]
    fn step_right_scales_with_dpi() {
        let bar = TabBar {
            scroll: 0.0,
            max_scroll: 1000.0,
            arrows: true,
            view: (390, 39, 1350, 45), // 150%：表示域 900 DIP
            arrow_left: None,
            arrow_right: None,
        };
        let tabs: Vec<TabInfo> = (0..10)
            .map(|i| tab(i + 1, 390 + 180 * i as i32, 180))
            .collect();
        let s = expected_step_right(&tabs, &bar, 1.5).unwrap();
        assert!((s - 60.0).abs() < 1e-6, "{s}");
    }
}
