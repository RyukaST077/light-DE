//! `e2e_clip`（E80〜E90）・`e2e_ime`（E91〜E99）が共有する実行コンテキスト（e2e_tab.rs の `Te` から必要な部分だけを持つ）。
//!
//! 準備ファイルと IDE の起動、probe の待ち、タブ・エディタのクリック位置、ダイアログ・メニューの後始末を行う。
//! クリップボードの内容・変換中の文字列は絶対に表示しない（原則 V）。長さとハッシュだけを detail に書く。

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::capture::{self, Shot, Theme};
use crate::dialog::{self, Answer};
use crate::e2e::{Step, client_info};
use crate::e2e_edit::EGeo;
use crate::fixtures::Fixtures;
use crate::input::{self, Button, Mods};
use crate::layout::Panels;
use crate::probe::{Full, ProbeWindow, TabInfo, fnv1a};
use crate::proc::{self, Ide};

pub type R = Result<String, String>;

/// 通常の状態遷移を待つ上限
pub const WAIT_MS: u64 = 5000;

/// FNV-1a（文字列）
pub fn h(s: &str) -> u64 {
    fnv1a(s.as_bytes())
}

pub struct Ed<'a> {
    pub ide: Ide,
    pub win: ProbeWindow,
    pub fx: Fixtures,
    pub theme: &'static Theme,
    pub panels: Panels,
    pub shots: Option<&'a Path>,
}

impl<'a> Ed<'a> {
    /// 準備ファイルを作って IDE を起動し、エディタに入力が届く状態にする。起動できない・最前面にできないなら Err（終了コード 2）
    pub fn launch(exe: &Path, shots: Option<&'a Path>) -> Result<Ed<'a>, String> {
        Self::launch_env(exe, shots, &[])
    }

    /// `launch` に環境変数を足す（`ULIDE_PERF_THEME` など。単位 #6）
    pub fn launch_env(
        exe: &Path,
        shots: Option<&'a Path>,
        env: &[(&str, &str)],
    ) -> Result<Ed<'a>, String> {
        Self::launch_inner(exe, shots, env, false)
    }

    /// 単位 #8：準備ファイルを作らず、エディタへの入力の確認（`ensure_editor_focus`）もしないで起動する
    /// （`ULIDE_PERF_WORKSPACE` で開くとフォーカスはツリーにあるので、文字を打たない）。フォーカスの調整は呼び出し側が行う
    pub fn launch_bare(
        exe: &Path,
        shots: Option<&'a Path>,
        env: &[(&str, &str)],
    ) -> Result<Ed<'a>, String> {
        Self::launch_inner(exe, shots, env, true)
    }

    fn launch_inner(
        exe: &Path,
        shots: Option<&'a Path>,
        env: &[(&str, &str)],
        bare: bool,
    ) -> Result<Ed<'a>, String> {
        if let Some(d) = shots {
            fs::create_dir_all(d).map_err(|e| format!("--shots: {e}"))?;
        }
        let run_id = format!("{}-{}", std::process::id(), proc::qpc());
        let me: PathBuf = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let fx = if bare {
            Fixtures::bare(&run_id)?
        } else {
            Fixtures::prepare(&run_id, &me)?
        };
        let ide = proc::launch_with_env(exe, env)?;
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
        let ed = Ed {
            ide,
            win,
            fx,
            theme: capture::detect_theme(),
            panels: Panels::default(),
            shots,
        };
        if !input::ensure_foreground(ed.ide.hwnd) {
            return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
        }
        let (_, first) = dialog::wait_probe(&ed.win, &ed.ide, 5000, |_| true);
        let first = first.ok_or("EditorProbe did not answer (WM_APP+0x50)")?;
        if first.tabs.is_empty() {
            return Err("the probe has no `tabs` (the IDE predates unit #4?)".into());
        }
        if bare {
            return Ok(ed);
        }
        if !ed.win.ensure_editor_focus(ed.ide.hwnd) {
            return Err("typed text did not reach the editor (focus)".into());
        }
        ed.dock()?;
        Ok(ed)
    }

    /// IDE を閉じる（C-004 が出たら Alt+N）
    pub fn finish(mut self) {
        dialog::close_ide(&mut self.ide, &self.win);
    }

    // ------------------------------------------------------------ 共通の道具

    pub fn fg(&self) -> Result<(), String> {
        if input::ensure_foreground(self.ide.hwnd) {
            Ok(())
        } else {
            Err("could not bring the window to the foreground".into())
        }
    }

    pub fn full(&self) -> Result<Full, String> {
        self.full_line(0)
    }

    /// `line`（1 始まり）の `line_len`・`line_hash` つきの probe
    pub fn full_line(&self, line: usize) -> Result<Full, String> {
        self.win.probe_full_diag(self.ide.hwnd, line).map_err(|e| {
            if self.ide.wait_exit(0) {
                format!("{e}; the IDE has exited")
            } else {
                e
            }
        })
    }

    /// probe が `f` を満たすまで最大 `ms` 待つ。満たさなければ Err（`what` と最後の状態）
    pub fn wait(&self, what: &str, ms: u64, f: impl Fn(&Full) -> bool) -> Result<Full, String> {
        let (ok, last) = dialog::wait_probe(&self.win, &self.ide, ms, f);
        match (ok, last) {
            (true, Some(p)) => Ok(p),
            (_, last) => Err(format!(
                "{what}: not reached within {ms} ms ({})",
                last.map_or("probe did not answer".into(), |p| p.brief())
            )),
        }
    }

    /// `ms` の間 `f` が一度も成り立たないこと（「変わらない」など）。最後の状態を返す
    pub fn never(&self, what: &str, ms: u64, f: impl Fn(&Full) -> bool) -> Result<Full, String> {
        let (hit, last) = dialog::wait_probe(&self.win, &self.ide, ms, &f);
        match (hit, last) {
            (true, Some(p)) => Err(format!("{what}: it happened ({})", p.brief())),
            (_, Some(p)) => Ok(p),
            _ => Err("probe did not answer".into()),
        }
    }

    pub fn info(&self) -> Result<(i32, i32, i32, i32, f32), String> {
        client_info(self.ide.hwnd).ok_or_else(|| "client area unavailable".to_string())
    }

    /// クライアント座標（物理ピクセル）→ 画面座標
    pub fn scr(&self, x: i32, y: i32) -> Result<(i32, i32), String> {
        let (ox, oy, ..) = self.info()?;
        Ok((ox + x, oy + y))
    }

    /// エディタの幾何（probe の `text_left`・`text_top`・`line_h` から）
    pub fn geo(&self, f: &Full) -> Result<EGeo, String> {
        Ok(EGeo::new(self.info()?, &f.p, &self.panels))
    }

    /// マウスをエディタ領域の中央へ（ホバー表示を避ける）
    pub fn dock(&self) -> Result<(), String> {
        let f = self.full()?;
        let g = self.geo(&f)?;
        let (x, y) = g.screen((g.l + g.r) / 2.0, (g.t + g.b) / 2.0);
        input::mouse_move(x, y);
        Ok(())
    }

    /// 本文の表示の `row` 行目（0 始まり）の、本文の左端から `x_dip` の位置を `button` でクリックする
    pub fn click_text(&self, row: u64, x_dip: f64, button: Button) -> Result<(), String> {
        let f = self.full()?;
        let g = self.geo(&f)?;
        let (sx, sy) = g.screen(g.p.text_left + x_dip, g.row_mid(row));
        input::click(sx, sy, button);
        Ok(())
    }

    /// タブ `t` を `button` でクリック（閉じるボタンより左の中央）
    pub fn click_tab(&self, t: &TabInfo, button: Button) -> Result<(), String> {
        let sc = f64::from(self.info()?.4);
        let close_left = t.rect.0 + t.rect.2 - (24.0 * sc).round() as i32;
        let (sx, sy) = self.scr((t.rect.0 + close_left) / 2, t.rect.1 + t.rect.3 / 2)?;
        input::click(sx, sy, button);
        Ok(())
    }

    /// 名前のタブを `button` でクリック
    pub fn click_tab_named(&self, name: &str, button: Button) -> Result<(), String> {
        let f = self.full()?;
        let t = f
            .tab(name)
            .cloned()
            .ok_or_else(|| format!("tab {name} not found ({})", f.tabs_brief()))?;
        self.click_tab(&t, button)
    }

    fn ctrl_o_pick(&self, path: &Path) -> Result<(), String> {
        self.fg()?;
        input::chord(Mods::CTRL, VK_O);
        dialog::pick(&self.ide, path)
    }

    /// 開く(data の `name`) → そのタブがアクティブになるまで待つ
    pub fn open(&self, name: &str) -> Result<Full, String> {
        self.ctrl_o_pick(&self.fx.data(name))?;
        self.wait(&format!("{name} opened"), WAIT_MS, |f| {
            f.is_active(name) && !f.busy() && f.dialog.is_none()
        })
    }

    /// Ctrl+N → タブが 1 つ増えて、それがアクティブになるまで待つ
    pub fn new_tab(&self) -> Result<Full, String> {
        self.fg()?;
        let n = self.full()?.tabs.len();
        input::chord(Mods::CTRL, VK_N);
        self.wait("Ctrl+N adds a tab", WAIT_MS, |f| {
            f.tabs.len() == n + 1 && f.active.is_some()
        })
    }

    /// 文字（`KEYEVENTF_UNICODE`）を入力して `pred` を待つ
    pub fn type_in(&self, text: &str, pred: impl Fn(&Full) -> bool) -> Result<Full, String> {
        self.fg()?;
        input::type_text(text);
        self.wait(
            &format!("typed text ({} chars)", text.chars().count()),
            WAIT_MS,
            pred,
        )
    }

    pub fn popup_open(&self) -> bool {
        self.ide
            .windows()
            .iter()
            .any(|w| w.class == "#32768" && w.visible)
    }

    /// メニューのポップアップが出る（`open`＝true）／消えるまで最大 `ms` 待つ
    pub fn wait_popup(&self, open: bool, ms: u64) -> bool {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        loop {
            if self.popup_open() == open {
                return true;
            }
            if std::time::Instant::now() >= end {
                return false;
            }
            sleep(Duration::from_millis(30));
        }
    }

    /// クライアント全体の画面の取り込み（と DPI 倍率）
    pub fn capture(&self) -> Result<(Shot, f32), String> {
        let (ox, oy, w, h, sc) = self.info()?;
        let shot = capture::capture(ox, oy, w, h).ok_or("screen capture failed")?;
        Ok((shot, sc))
    }

    /// `--shots` が指定されていれば取り込みを保存する
    pub fn save_shot(&self, name: &str, shot: &Shot) {
        if let Some(dir) = self.shots {
            let _ = shot.save_bmp(&dir.join(format!("{name}.bmp")));
        }
    }

    /// 開いているタブをすべて閉じる（確認には Alt+N）
    pub fn close_all(&self) -> Result<usize, String> {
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

    /// 前のステップの失敗で残ったダイアログ・メニュー・変換中の状態を片付ける
    pub fn recover(&self) {
        for _ in 0..4 {
            if dialog::file_dialog(&self.ide).is_some() {
                dialog::cancel_file_dialog(&self.ide);
                continue;
            }
            if self.popup_open() {
                input::tap(VK_ESCAPE);
                sleep(Duration::from_millis(200));
                continue;
            }
            let p = self.full().ok();
            if p.as_ref().is_some_and(|p| p.ime.composing) {
                input::tap(VK_ESCAPE);
                sleep(Duration::from_millis(200));
                continue;
            }
            match p.and_then(|p| p.dialog) {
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

    /// 前の失敗の後始末 → ステップを実行 → 結果を `Step` にする
    pub fn step(&mut self, id: &'static str, f: impl FnOnce(&mut Self) -> R) -> Step {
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
}

/// 文字列 `s` の長さ（バイト）とハッシュを detail 用に（内容は出さない）
pub fn brief(s: &str) -> String {
    format!("{} bytes, h={:016x}", s.len(), h(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_helpers() {
        assert_eq!(h(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(h("a"), 0xaf63_dc4c_8601_ec8c);
        assert!(brief("abc").starts_with("3 bytes, h="));
    }
}
