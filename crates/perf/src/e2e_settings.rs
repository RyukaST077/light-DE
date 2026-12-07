//! `ulide-perf e2e --only settings`：E265〜E284（specs/014-settings-theme-font/contracts/perf-cli.md §2）。
//!
//! 判定は probe の `settings`、画面の取り込み（メニューバー・ツリー・エディタ・ステータスバーの背景色）、設定ファイルの
//! 内容とハッシュ、プロセスの一覧、エラーログ。値の文字列（フォント名・シェル・除外対象）は detail に書かない（SC-010）。
//!
//! すべての起動は使い捨てのデータ領域（`LOCALAPPDATA` を渡す）の中の `UltraLightIDE\settings.toml` を使うので、
//! 利用者の本物の設定ファイルには触れない（`settings_guard::SettingsGuard` が main で更に退避する）。
//! テーマは OS のモード（`capture::detect_theme`）が「Windows の設定に従う」の期待。`ULIDE_PERF_THEME` は使わない
//! （設定を上書きしてしまうため）。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmGetWindowAttribute};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetDlgItem, GetGUIThreadInfo, GetWindowThreadProcessId,
};

use crate::capture::{self, DARK, LIGHT, TOL, Theme, near};
use crate::dialog::{self, Answer};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_term::{
    Term, at_prompt, count_named, expected_cols, kill_pid, mode_con_rows, prepare_tc,
};
use crate::fixtures::DataArea;
use crate::input::{self, Button, Mods};
use crate::layout;
use crate::probe::{Full, SettingsProbe};
use crate::settings_guard::{APP_DIR, SettingsFile};
use windows_core::BOOL;

/// この単位のステップ（20 個）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 20] = [
    "E265", "E266", "E267", "E268", "E269", "E270", "E271", "E272", "E273", "E274", "E275", "E276",
    "E277", "E278", "E279", "E280", "E281", "E282", "E283", "E284",
];

/// 設定画面が出るまでの上限（SC-007）
const OPEN_BUDGET_MS: f64 = 300.0;
/// 警告の文字（ステータスバーの通知）の色：`crates/ui/src/theme.rs` の `warning`
const WARN_LIGHT: u32 = 0x9D5D00;
const WARN_DARK: u32 = 0xFCE100;
/// 文字のにじみを含む色の比較の許容
const INK_TOL: u32 = 48;
/// 設定のテーマの欄の文字（SCR-004）
const THEME_OS: &str = "Windows の設定に従う";
const THEME_LIGHT: &str = "ライト";
const THEME_DARK: &str = "ダーク";
/// ログに出てはいけない値（SC-010）：試験用の目印とフォント・シェル
const SECRET_NEEDLES: [&str; 4] = [
    "UlidePerfNoSuchFont",
    "ulideperfexcl",
    "Consolas",
    "powershell.exe",
];
/// 既定のフォント（TBL-001：既定が無ければ Consolas）
const DEFAULT_FONT: &str = "Cascadia Mono";

/// TBL-001 §2.1 のファイル例（シェルは cmd.exe に替える）
pub(crate) const SAMPLE_TOML: &str = "# Ultra Lightweight IDE settings (UTF-8)\nschema_version = 1\n\n[appearance]\ntheme = \"dark\"\n\n[editor]\nfont_family = \"Cascadia Mono\"\nfont_size = 12\nnew_file_eol = \"lf\"\n\n[terminal]\nfont_family = \"Cascadia Mono\"\nfont_size = 11\nshell = \"cmd.exe\"\n\n[workspace]\nexclude = [\"target\", \"node_modules\", \"*.log\", \"docs/generated\"]\n";

// ---------------------------------------------------------------------------------------------
// 純粋な判定（単体テストの対象）

/// 線形（2 点 `(x0,y0)`・`(x1,y1)` を通る直線）での `x` の値
pub fn lerp(x0: f64, y0: f64, x1: f64, y1: f64, x: f64) -> f64 {
    if (x1 - x0).abs() < f64::EPSILON {
        return y0;
    }
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

/// 縦に並ぶ画素列（上から下）で、`pred` を満たす連続の最長区間（開始位置, 長さ）
pub fn longest_run(col: &[bool]) -> (usize, usize) {
    let (mut best, mut cur_start, mut cur) = ((0, 0), 0, 0);
    for (i, &b) in col.iter().enumerate() {
        if b {
            if cur == 0 {
                cur_start = i;
            }
            cur += 1;
            if cur > best.1 {
                best = (cur_start, cur);
            }
        } else {
            cur = 0;
        }
    }
    best
}

fn theme_of(dark: bool) -> &'static Theme {
    if dark { &DARK } else { &LIGHT }
}

fn os_dark() -> bool {
    capture::detect_theme() == &DARK
}

fn mk(id: &'static str, r: R) -> Step {
    Step {
        id,
        pass: r.is_ok(),
        detail: match r {
            Ok(d) | Err(d) => d,
        },
    }
}

/// `cond` が偽なら `Err(msg)`、真なら `Ok(())`
fn ensure(cond: bool, msg: impl FnOnce() -> String) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg()) }
}

fn sp(f: &Full) -> Result<&SettingsProbe, String> {
    f.settings
        .as_ref()
        .ok_or_else(|| "the probe's settings is null".to_string())
}

/// DWM のタイトルバーのダーク（`DWMWA_USE_IMMERSIVE_DARK_MODE`）
fn title_bar_dark(hwnd: HWND) -> Option<bool> {
    let mut v = BOOL(0);
    // SAFETY: 自分の BOOL へ 4 バイトを書かせる
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&mut v as *mut BOOL).cast(),
            size_of::<BOOL>() as u32,
        )
    }
    .ok()?;
    Some(v.as_bool())
}

/// 設定画面でフォーカスのあるコントロールが `id` か（別プロセスのスレッドの `GetGUIThreadInfo`）
fn focus_is(dlg: HWND, id: i32) -> bool {
    let Ok(want) = (unsafe { GetDlgItem(Some(dlg), id) }) else {
        return false;
    };
    let tid = unsafe { GetWindowThreadProcessId(dlg, None) };
    let mut gi = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(tid, &mut gi) }.is_ok() && gi.hwndFocus == want
}

// ---------------------------------------------------------------------------------------------
// 実行コンテキスト

struct G<'a> {
    exe: &'a Path,
    shots: Option<&'a Path>,
    area: DataArea,
    file: SettingsFile,
    ed: Option<Ed<'a>>,
    /// `termchild` を呼ぶ実行ファイル（E278 の `seq`）
    tc: PathBuf,
    home: String,
    /// E265 で読んだ既定値
    def: Option<SettingsProbe>,
    /// 一時のファイル・フォルダ（最後に消す）
    temp: PathBuf,
}

impl<'a> G<'a> {
    fn ed(&self) -> Result<&Ed<'a>, String> {
        self.ed
            .as_ref()
            .ok_or_else(|| "the IDE is not running".to_string())
    }

    fn start(&mut self) -> Result<(), String> {
        if self.ed.is_some() {
            return Ok(());
        }
        // 前の起動の退避（`ensure_editor_focus` の打鍵など）が残ると C-003 が出てフォーカスを取るので、起動のたびに消す
        // （この群は復元を試験しない。`recovery\` は同じデータ領域の中だけ）
        let _ = std::fs::remove_dir_all(self.area.path().join(APP_DIR).join("recovery"));
        let env = [self.area.env(), ("PROMPT", "$P$G")];
        self.ed = Some(Ed::launch_env(self.exe, self.shots, &env)?);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(ed) = self.ed.take() {
            dialog::close_settings(&ed.ide);
            ed.recover();
            ed.finish();
        }
    }

    fn restart(&mut self) -> Result<(), String> {
        self.stop();
        self.start()
    }

    fn probe(&self) -> Result<SettingsProbe, String> {
        sp(&self.ed()?.full()?).cloned()
    }

    fn wait_sp(
        &self,
        what: &str,
        ms: u64,
        f: impl Fn(&SettingsProbe) -> bool,
    ) -> Result<SettingsProbe, String> {
        let full = self
            .ed()?
            .wait(what, ms, |p| p.settings.as_ref().is_some_and(&f))?;
        sp(&full).cloned()
    }

    fn file_text(&self) -> Option<String> {
        let b = self.file.read()?;
        let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&b);
        Some(String::from_utf8_lossy(b).into_owned())
    }

    fn logs_dir(&self) -> PathBuf {
        self.area.path().join(APP_DIR).join("logs")
    }

    /// `logs\` のすべてのファイルを繋げたもの（無ければ空）
    fn read_logs(&self) -> String {
        let Ok(rd) = std::fs::read_dir(self.logs_dir()) else {
            return String::new();
        };
        let mut out = String::new();
        for e in rd.flatten() {
            if let Ok(b) = std::fs::read(e.path()) {
                out.push_str(&String::from_utf8_lossy(&b));
                out.push('\n');
            }
        }
        out
    }

    fn wait_log(&self, needle: &str, ms: u64) -> bool {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            if self.read_logs().contains(needle) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            sleep(Duration::from_millis(100));
        }
    }

    /// ログに値の文字列（SC-010）が無いこと
    fn logs_clean(&self) -> Result<(), String> {
        let log = self.read_logs();
        for n in SECRET_NEEDLES {
            ensure(!log.contains(n), || {
                "the error log contains a settings value (SC-010)".to_string()
            })?;
        }
        Ok(())
    }

    /// 設定画面を開く（出ていればそれを返す）。（画面, T を送ってから見えるまでの ms。出ていたなら 0）
    fn open_dialog(&self) -> Result<(HWND, f64), String> {
        let ed = self.ed()?;
        if let Some(d) = dialog::settings_dialog(&ed.ide) {
            return Ok((d, 0.0));
        }
        ed.fg()?;
        input::chord(Mods::ALT, VK_F);
        if !ed.wait_popup(true, 2000) {
            return Err("the File menu did not open (Alt, F)".into());
        }
        let t0 = Instant::now();
        input::tap_now(VK_T);
        let dlg = dialog::wait_settings_dialog(&ed.ide, Duration::from_millis(3000))
            .ok_or("the settings dialog did not appear within 3 s of Alt, F, T")?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.wait_sp("probe dialog_open", 3000, |s| s.dialog_open)?;
        Ok((dlg, ms))
    }

    /// 設定画面の［OK］／［キャンセル］を押して閉じるのを待つ
    fn close_with(&self, dlg: HWND, id: i32) -> Result<(), String> {
        ensure(dialog::click(dlg, id), || {
            format!("button {id} could not be clicked (missing or disabled)")
        })?;
        ensure(
            dialog::wait_dialog_gone(dlg, Duration::from_secs(5)),
            || format!("the settings dialog did not close after button {id}"),
        )?;
        self.wait_sp("probe dialog_open false", 3000, |s| !s.dialog_open)?;
        Ok(())
    }

    /// 4 領域（メニューバー・ツリー・エディタ・ステータスバー）の背景が `dark` の配色か（描き直しの間を置いて取り直す）
    fn paint_check(&self, id: &str, dark: bool) -> R {
        let ed = self.ed()?;
        let th = theme_of(dark);
        let mut last = String::new();
        for i in 0..8 {
            if i > 0 {
                sleep(Duration::from_millis(200));
            }
            let (shot, sc) = ed.capture()?;
            let sc = f64::from(sc);
            let lay = layout::layout(
                (f64::from(shot.w) / sc) as f32,
                (f64::from(shot.h) / sc) as f32,
                &ed.panels,
            );
            let at = |x: f32, y: f32| {
                shot.pixel(
                    (f64::from(x) * sc).round() as i32,
                    (f64::from(y) * sc).round() as i32,
                )
            };
            let menu = at(lay.menu.w - 60.0, lay.menu.cy());
            let tree = lay.tree.map(|t| at(t.cx(), t.bottom() - 20.0));
            let edit = at(lay.editor.x + lay.editor.w - 40.0, lay.editor.y + 8.0);
            let stat = at(lay.status.cx(), lay.status.cy());
            let ok = near(menu, th.chrome_bg, TOL)
                && tree.is_none_or(|t| near(t, th.chrome_bg, TOL))
                && (near(edit, th.bg, TOL) || near(edit, th.current_line, TOL))
                && near(stat, th.chrome_bg, TOL);
            last = format!(
                "menu #{menu:06X} tree {} editor #{edit:06X} status #{stat:06X} (want chrome #{:06X}, bg #{:06X})",
                tree.map_or("-".into(), |t| format!("#{t:06X}")),
                th.chrome_bg,
                th.bg
            );
            if ok || i == 7 {
                ed.save_shot(id, &shot);
            }
            if ok {
                return Ok(format!(
                    "{} paint ok ({last})",
                    if dark { "dark" } else { "light" }
                ));
            }
        }
        Err(format!(
            "pixels are not the {} theme: {last}",
            if dark { "dark" } else { "light" }
        ))
    }

    /// 起動直後のステータスバー左端に警告色の画素があるか
    fn warning_pixels(&self, id: &str, dark: bool) -> R {
        let ed = self.ed()?;
        let col = if dark { WARN_DARK } else { WARN_LIGHT };
        let mut n = 0;
        for i in 0..8 {
            if i > 0 {
                sleep(Duration::from_millis(200));
            }
            let (shot, sc) = ed.capture()?;
            let sc = f64::from(sc);
            let lay = layout::layout(
                (f64::from(shot.w) / sc) as f32,
                (f64::from(shot.h) / sc) as f32,
                &ed.panels,
            );
            let (x0, x1) = (0, (400.0 * sc) as i32);
            let (y0, y1) = ((f64::from(lay.status.y) * sc) as i32, shot.h);
            n = shot.count_near(x0, y0, x1, y1, col, INK_TOL);
            if n >= 3 {
                ed.save_shot(id, &shot);
                return Ok(format!(
                    "{n} warning-colored pixels at the status bar's left"
                ));
            }
        }
        Err(format!(
            "only {n} warning-colored (#{col:06X}) pixels at the status bar's left"
        ))
    }

    /// 設定画面の TaskDialog（E-401・E-402）を待ち、文字を読み（読めれば検証）、Enter で閉じる。文字の要約を返す
    fn answer_task(&self, dlg: HWND, must_have: &[&str]) -> R {
        let ed = self.ed()?;
        let td = dialog::wait_task_dialog_of(&ed.ide, dlg, Duration::from_secs(3))
            .ok_or("no TaskDialog owned by the settings dialog appeared")?;
        sleep(Duration::from_millis(200));
        let txt = dialog::task_dialog_text(td);
        // DirectUI の中身が文字として読めたときだけ文言を検証する（読めないなら存在・所有だけ）
        let readable = txt.contains("正しくありません") || txt.contains("保存できません");
        if readable && let Some(m) = must_have.iter().find(|m| !txt.contains(**m)) {
            return Err(format!("the TaskDialog text lacks {m:?}: {txt}"));
        }
        Answer::Enter.send(&ed.ide);
        ensure(dialog::wait_dialog_gone(td, Duration::from_secs(3)), || {
            "the TaskDialog did not close on Enter".to_string()
        })?;
        Ok(if readable {
            "text verified".to_string()
        } else {
            "text unreadable (owner/presence only)".to_string()
        })
    }

    /// 端末を借りて `f` を実行し、IDE を戻す
    fn with_term<T>(&mut self, f: impl FnOnce(&Term) -> Result<T, String>) -> Result<T, String> {
        let ed = self.ed.take().ok_or("the IDE is not running")?;
        let tm = Term {
            ed,
            tc: self.tc.clone(),
            home: self.home.clone(),
        };
        let r = f(&tm);
        self.ed = Some(tm.ed);
        r
    }
}

fn base_launch(g: &mut G, bytes: Option<&[u8]>) -> Result<(), String> {
    g.stop();
    match bytes {
        Some(b) => g.file.write(b)?,
        None => g.file.remove()?,
    }
    g.start()
}

// ---------------------------------------------------------------------------------------------
// ステップ

fn e265(g: &mut G) -> R {
    base_launch(g, None)?;
    sleep(Duration::from_millis(2000));
    let s = g.probe()?;
    let exists = g.file.exists();
    let d = format!("{} ; file exists {exists}", s.brief());
    ensure(
        s.theme == 0
            && s.dark == os_dark()
            && s.editor_size == 11
            && s.terminal_size == 11
            && s.eol == 0
            && s.notice.is_empty()
            && !s.dialog_open
            && !exists,
        || d.clone(),
    )?;
    let fonts_ok = s.editor_font_hash == h(DEFAULT_FONT) || s.editor_font_hash == h("Consolas");
    g.def = Some(s);
    ensure(fonts_ok, || {
        format!("default font hash is neither Cascadia Mono nor Consolas ; {d}")
    })?;
    Ok(d)
}

fn e266(g: &mut G) -> R {
    base_launch(g, Some(b"[editor\n"))?;
    let h0 = g.file.hash();
    let s = g.probe()?;
    ensure(s.notice == "W-001", || {
        format!("notice {:?} ; {}", s.notice, s.brief())
    })?;
    let px = g.warning_pixels("E266", s.dark)?;
    ensure(g.wait_log("settings_invalid", 3000), || {
        "error.log has no settings_invalid line".to_string()
    })?;
    g.stop();
    let h1 = g.file.hash();
    ensure(h0.is_some() && h0 == h1, || {
        format!("file hash changed {h0:?} -> {h1:?}")
    })?;
    Ok(format!(
        "W-001, {px}, file hash unchanged, error.log has settings_invalid"
    ))
}

fn e267(g: &mut G) -> R {
    base_launch(
        g,
        Some(b"[editor]\nfont_size = 999\n[appearance]\ntheme = \"dark\"\n"),
    )?;
    let h0 = g.file.hash();
    let s = g.probe()?;
    let h1 = g.file.hash();
    let d = s.brief();
    ensure(
        s.theme == 2 && s.dark && s.editor_size == 11 && s.notice == "W-002" && h0 == h1,
        || format!("{d} ; hash {h0:?} -> {h1:?}"),
    )?;
    Ok(format!("dark, editor 11, W-002, hash unchanged ; {d}"))
}

fn e268(g: &mut G) -> R {
    // 不正 7 つ：未知のキー 2・型違い 2・存在しないフォント・不正な除外・範囲外
    let toml = "[appearance]\ntheme = \"light\"\n\n[editor]\nbogus = 1\nfont_size = 5\nnew_file_eol = \"crlf\"\n\n[nosuch]\nx = 1\n\n[terminal]\nfont_family = \"UlidePerfNoSuchFont\"\nfont_size = \"big\"\nshell = 5\n\n[workspace]\nexclude = [\"../ulideperfexcl\", \"build\"]\n";
    base_launch(g, Some(toml.as_bytes()))?;
    let h0 = g.file.hash();
    let s = g.probe()?;
    let h1 = g.file.hash();
    let def = g
        .def
        .clone()
        .ok_or("E265 did not run (no default values)")?;
    let d = s.brief();
    ensure(
        s.notice == "W-002"
            && s.theme == 1
            && !s.dark
            && s.eol == 1
            && s.editor_size == 11
            && s.terminal_size == 11
            && s.terminal_font_hash == def.terminal_font_hash
            && s.editor_font_hash == def.editor_font_hash
            && s.shell_hash == def.shell_hash
            && s.exclude_len == 1
            && h0 == h1,
        || format!("{d} ; hash {h0:?} -> {h1:?}"),
    )?;
    Ok(format!(
        "W-002, valid items kept (theme light, eol CRLF, exclude 1), invalid ones defaulted, hash unchanged ; {d}"
    ))
}

fn e269(g: &mut G) -> R {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(SAMPLE_TOML.as_bytes());
    base_launch(g, Some(&bytes))?;
    let s = g.probe()?;
    let d = s.brief();
    ensure(
        s.theme == 2
            && s.dark
            && s.editor_size == 12
            && s.eol == 0
            && s.terminal_size == 11
            && s.editor_font_hash == h(DEFAULT_FONT)
            && s.terminal_font_hash == h(DEFAULT_FONT)
            && s.shell_hash == h("cmd.exe")
            && s.exclude_len == 4
            && s.notice.is_empty(),
        || d.clone(),
    )?;
    Ok(format!("BOM file read as written ; {d}"))
}

fn e270(g: &mut G) -> R {
    base_launch(g, None)?;
    let (dlg, ms) = g.open_dialog()?;
    let theme = dialog::get_control_text(dlg, dialog::ID_THEME).unwrap_or_default();
    let apply = dialog::control_enabled(dlg, dialog::ID_APPLY);
    let s = g.probe()?;
    let d = format!(
        "opened in {ms:.0} ms (<= {OPEN_BUDGET_MS}), theme field {theme:?}, Apply enabled {apply:?}, dialog_open {}",
        s.dialog_open
    );
    ensure(
        ms <= OPEN_BUDGET_MS && theme == THEME_OS && apply == Some(false) && s.dialog_open,
        || d.clone(),
    )?;
    Ok(d)
}

fn e271(g: &mut G) -> R {
    let (dlg, _) = g.open_dialog()?;
    let before = g.probe()?;
    ensure(dialog::set_combo(dlg, dialog::ID_THEME, THEME_DARK), || {
        "the theme combo has no dark item".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    let s = g.wait_sp("theme dark", 5000, |s| s.theme == 2 && s.dark)?;
    sleep(Duration::from_millis(300));
    let px = g.paint_check("E271", true)?;
    let title = title_bar_dark(g.ed()?.ide.hwnd);
    let file_ok = g
        .file_text()
        .is_some_and(|t| t.contains("theme = \"dark\""));
    let inval = s
        .full_invalidations
        .saturating_sub(before.full_invalidations);
    // OS がダークのとき、解決後の配色が変わらないので無効化の回数は問わない
    let inval_ok = if os_dark() { true } else { inval == 1 };
    let d = format!(
        "dialog closed, {px}, title bar dark {title:?}, file has theme = \"dark\" {file_ok}, full_invalidations +{inval}"
    );
    ensure(title == Some(true) && file_ok && inval_ok, || d.clone())?;
    Ok(d)
}

fn e272(g: &mut G) -> R {
    g.restart()?;
    let s = g.probe()?;
    ensure(s.theme == 2 && s.dark && s.notice.is_empty(), || s.brief())?;
    let px = g.paint_check("E272", true)?;
    Ok(format!("restarted dark ; {px}"))
}

fn e273(g: &mut G) -> R {
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_combo(dlg, dialog::ID_THEME, THEME_OS), || {
        "the theme combo has no OS item".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    let want = os_dark();
    let s = g.wait_sp("theme follows the OS", 5000, |s| {
        s.theme == 0 && s.dark == want
    })?;
    sleep(Duration::from_millis(300));
    let px = g.paint_check("E273", want)?;
    let txt = g.file_text().ok_or("settings.toml does not exist")?;
    ensure(!txt.contains("[appearance]"), || {
        "the file still has [appearance]".to_string()
    })?;
    Ok(format!(
        "theme 0, dark {} ; {px} ; file has no [appearance] ; {}",
        s.dark, s.applies
    ))
}

fn e274(g: &mut G) -> R {
    // 前者：ダークを［適用］→［キャンセル］
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_combo(dlg, dialog::ID_THEME, THEME_DARK), || {
        "no dark item".to_string()
    })?;
    ensure(
        dialog::control_enabled(dlg, dialog::ID_APPLY) == Some(true),
        || "Apply is not enabled after a change".to_string(),
    )?;
    ensure(dialog::click(dlg, dialog::ID_APPLY), || {
        "Apply click failed".to_string()
    })?;
    g.wait_sp("applied dark", 5000, |s| s.theme == 2 && s.dark)?;
    ensure(
        dialog::control_enabled(dlg, dialog::ID_APPLY) == Some(false),
        || "Apply stayed enabled after applying".to_string(),
    )?;
    g.close_with(dlg, dialog::ID_CANCEL)?;
    sleep(Duration::from_millis(300));
    let p1 = g.paint_check("E274a", true)?;
    let h1 = g.file.hash();
    ensure(g.probe()?.dark, || "not dark after Cancel".to_string())?;
    // 後者：ライトに変えて［キャンセル］
    let (dlg, _) = g.open_dialog()?;
    ensure(
        dialog::set_combo(dlg, dialog::ID_THEME, THEME_LIGHT),
        || "no light item".to_string(),
    )?;
    g.close_with(dlg, dialog::ID_CANCEL)?;
    sleep(Duration::from_millis(300));
    let s = g.probe()?;
    ensure(s.theme == 2 && s.dark, || {
        format!("theme changed by Cancel ; {}", s.brief())
    })?;
    let p2 = g.paint_check("E274b", true)?;
    let h2 = g.file.hash();
    ensure(h1.is_some() && h1 == h2, || {
        format!("file hash changed by Cancel {h1:?} -> {h2:?}")
    })?;
    Ok(format!(
        "Apply kept dark after Cancel ({p1}); Cancel discarded light, file hash unchanged ({p2})"
    ))
}

/// キャレット（縦の細い線）が、キャレットの行の中にあるか。見つからなければ None
fn caret_in_row(ed: &Ed, f: &Full, dark: bool) -> Result<Option<(bool, String)>, String> {
    let g = ed.geo(f)?;
    let (shot, _) = ed.capture()?;
    let caret = theme_of(dark).caret;
    let row = f.p.line.saturating_sub(f.p.top);
    let (rt, rb) = (g.px(g.row_top(row)), g.px(g.row_top(row + 1)));
    let (x0, x1) = (g.px(g.p.text_left).max(0), g.px(g.text_right()).min(shot.w));
    let (y0, y1) = (g.px(g.t).max(0), g.px(g.b).min(shot.h));
    let lh = (rb - rt).max(1);
    let mut best: Option<(i32, usize, usize)> = None;
    for x in x0..x1 {
        let col: Vec<bool> = (y0..y1)
            .map(|y| near(shot.pixel(x, y), caret, TOL))
            .collect();
        let (start, len) = longest_run(&col);
        if len as i32 * 10 >= lh * 6 && best.is_none_or(|b| len > b.2) {
            best = Some((x, start, len));
        }
    }
    Ok(best.map(|(x, start, len)| {
        let (top, bot) = (y0 + start as i32, y0 + (start + len) as i32);
        let inside = top >= rt - 1 && bot <= rb + 1;
        (
            inside,
            format!("caret x {x} y {top}..{bot} in row {rt}..{rb}"),
        )
    }))
}

fn e275(g: &mut G) -> R {
    let (dlg, _) = g.open_dialog()?;
    let ref11 = g.probe()?;
    let mut lh = Vec::new();
    let mut gut = Vec::new();
    let mut notes = Vec::new();
    for (pt, last) in [(6u64, false), (72, false), (11, true)] {
        ensure(
            dialog::set_edit(dlg, dialog::ID_EDITOR_SIZE, &pt.to_string()),
            || "the editor size field is missing".to_string(),
        )?;
        if last {
            g.close_with(dlg, dialog::ID_OK)?;
        } else {
            ensure(dialog::click(dlg, dialog::ID_APPLY), || {
                format!("Apply was not clickable at {pt} pt")
            })?;
        }
        let s = g.wait_sp(&format!("editor size {pt}"), 5000, |s| s.editor_size == pt)?;
        sleep(Duration::from_millis(300));
        let f = g.ed()?.full()?;
        lh.push(s.editor_line_h);
        gut.push(f.p.text_left);
        // キャレットが行の中（設定画面が覆っていれば見えない：72 のときは観測できたときだけ判定）
        let mut seen = None;
        for _ in 0..6 {
            if let Some(r) = caret_in_row(g.ed()?, &f, s.dark)? {
                seen = Some(r);
                break;
            }
            sleep(Duration::from_millis(150));
        }
        match seen {
            Some((true, d)) => notes.push(format!("{pt}pt {d}")),
            Some((false, d)) => return Err(format!("{pt} pt: the caret leaves its row ({d})")),
            None if last => return Err("the caret was not found at 11 pt".to_string()),
            None => notes.push(format!("{pt}pt caret not observed")),
        }
    }
    // 6 と 72 の 2 点の直線に 11 が乗る（±1.5 DIP）。逆順・一定でないこと
    let pred = lerp(6.0, lh[0], 72.0, lh[1], 11.0);
    let d = format!(
        "line_h 6pt {:.2} / 72pt {:.2} / 11pt {:.2} (initial {:.2}, linear prediction {pred:.2}); text_left {:.1} / {:.1} / {:.1}; {}",
        lh[0],
        lh[1],
        lh[2],
        ref11.editor_line_h,
        gut[0],
        gut[1],
        gut[2],
        notes.join("; ")
    );
    ensure(
        lh[1] > lh[0] * 6.0
            && (lh[2] - pred).abs() <= 1.5
            && (lh[2] - ref11.editor_line_h).abs() < 0.01
            && gut[1] > gut[0]
            && (gut[2] - gut[0]) > 0.0,
        || d.clone(),
    )?;
    Ok(d)
}

fn e276(g: &mut G) -> R {
    let (dlg, _) = g.open_dialog()?;
    let before = g.probe()?;
    let set = |id: i32, t: &str| -> Result<(), String> {
        ensure(dialog::set_edit(dlg, id, t), || {
            format!("control {id} is missing")
        })
    };
    let mut notes = Vec::new();
    // (1) 5 → [適用]
    set(dialog::ID_EDITOR_SIZE, "5")?;
    ensure(dialog::click(dlg, dialog::ID_APPLY), || {
        "Apply not clickable".to_string()
    })?;
    notes.push(g.answer_task(dlg, &["エディタの文字サイズ", "6〜72"])?);
    // (2) 73 → [OK]：閉じずに、その欄にフォーカス
    set(dialog::ID_EDITOR_SIZE, "73")?;
    ensure(dialog::click(dlg, dialog::ID_OK), || {
        "OK not clickable".to_string()
    })?;
    notes.push(g.answer_task(dlg, &["エディタの文字サイズ", "6〜72"])?);
    sleep(Duration::from_millis(300));
    ensure(focus_is(dlg, dialog::ID_EDITOR_SIZE), || {
        "the focus is not on the editor size field after E-401".to_string()
    })?;
    // (3) シェルを空 → [適用]
    set(dialog::ID_EDITOR_SIZE, "11")?;
    set(dialog::ID_SHELL, "")?;
    ensure(dialog::click(dlg, dialog::ID_APPLY), || {
        "Apply not clickable".to_string()
    })?;
    notes.push(g.answer_task(dlg, &["シェル", "1〜260"])?);
    sleep(Duration::from_millis(300));
    ensure(focus_is(dlg, dialog::ID_SHELL), || {
        "the focus is not on the shell field after E-401".to_string()
    })?;
    // (4) 除外に ../x → [適用]
    set(dialog::ID_SHELL, "cmd.exe")?;
    set(dialog::ID_EXCLUDE, "../ulideperfexcl")?;
    ensure(dialog::click(dlg, dialog::ID_APPLY), || {
        "Apply not clickable".to_string()
    })?;
    notes.push(g.answer_task(dlg, &["除外対象", "260"])?);
    sleep(Duration::from_millis(300));
    ensure(focus_is(dlg, dialog::ID_EXCLUDE), || {
        "the focus is not on the exclude field after E-401".to_string()
    })?;
    ensure(dialog::settings_dialog(&g.ed()?.ide) == Some(dlg), || {
        "the settings dialog closed".to_string()
    })?;
    let after = g.probe()?;
    let same = after.editor_size == before.editor_size
        && after.shell_hash == before.shell_hash
        && after.exclude_len == before.exclude_len
        && after.applies == before.applies
        && after.saves == before.saves;
    ensure(same, || {
        format!("a value changed ; {} -> {}", before.brief(), after.brief())
    })?;
    set(dialog::ID_EXCLUDE, "")?;
    g.close_with(dlg, dialog::ID_CANCEL)?;
    Ok(format!(
        "4 E-401 dialogs ({}), each kept the settings dialog open, focused the field, and left the probe values unchanged",
        notes.join(", ")
    ))
}

fn e277(g: &mut G) -> R {
    let (dlg, _) = g.open_dialog()?;
    let before = g.probe()?;
    ensure(
        dialog::set_combo(dlg, dialog::ID_EDITOR_FONT, "Consolas"),
        || "the editor font list has no Consolas".to_string(),
    )?;
    g.close_with(dlg, dialog::ID_OK)?;
    let s = g.wait_sp("editor font Consolas", 5000, |s| {
        s.editor_font_hash == h("Consolas")
    })?;
    let digit_changed = before.editor_font_hash == h("Consolas")
        || (s.editor_digit_w > 0.0 && (s.editor_digit_w - before.editor_digit_w).abs() > 0.001);
    let d = format!(
        "editor digit_w {:.3} -> {:.3}, terminal font hash unchanged {}",
        before.editor_digit_w,
        s.editor_digit_w,
        s.terminal_font_hash == before.terminal_font_hash
    );
    ensure(
        digit_changed && s.terminal_font_hash == before.terminal_font_hash,
        || d.clone(),
    )?;
    Ok(d)
}

fn e278(g: &mut G) -> R {
    let (hash50, cell0) = g.with_term(|tm| {
        tm.ensure_open()?;
        let t = tm.run_expect(&tm.tc_cmd("seq 50"), "50", 20_000)?;
        Ok((h("50"), t.cell.0))
    })?;
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_edit(dlg, dialog::ID_TERM_SIZE, "16"), || {
        "the terminal size field is missing".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    let s = g.wait_sp("terminal size 16", 5000, |s| s.terminal_size == 16)?;
    g.with_term(|tm| {
        let t = tm.wait_t("the cell width grows", WAIT_MS, |t| t.cell.0 > cell0 + 0.5)?;
        let kept = t.row_hash.contains(&hash50);
        let t = tm.wait_prompt(&tm.home, WAIT_MS)?;
        let want = expected_cols(t.body[2], t.cell.0);
        tm.run("mode con")?;
        let cands = mode_con_rows(want);
        let home = tm.home.clone();
        let r = tm.wait_t("mode con shows the columns", WAIT_MS, move |t| {
            t.row_hash.iter().any(|x| cands.contains(x)) && at_prompt(t, &home)
        });
        let d = format!(
            "terminal {}pt, cell_w {cell0:.2} -> {:.2}, previous output row kept {kept}, cols {} expected floor((body {:.1} - bar) / cell) = {want}, mode con matches {}",
            s.terminal_size,
            t.cell.0,
            t.cols,
            t.body[2],
            r.is_ok()
        );
        ensure(kept && t.cols == want && r.is_ok(), || d.clone())?;
        Ok(d)
    })
}

fn e279(g: &mut G) -> R {
    let path = g.temp.join("e279.txt");
    let _ = std::fs::remove_file(&path);
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_combo(dlg, dialog::ID_EOL, "CRLF"), || {
        "the EOL list has no CRLF".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    g.wait_sp("eol CRLF", 5000, |s| s.eol == 1)?;
    let ed = g.ed()?;
    // E278 でターミナルにフォーカスがあり、設定画面を閉じるとそこへ戻る（Ctrl+N はシェルへ行く）。先にエディタへ
    ed.click_text(0, 4.0, Button::Left)?;
    sleep(Duration::from_millis(150));
    ed.new_tab()?;
    ed.click_text(0, 4.0, Button::Left)?;
    sleep(Duration::from_millis(150));
    input::type_text("a");
    input::tap(VK_RETURN);
    input::type_text("b");
    sleep(Duration::from_millis(150));
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    dialog::pick(&ed.ide, &path)?;
    ed.wait("saved", WAIT_MS, |f| {
        f.doc.as_ref().is_some_and(|d| !d.dirty && !d.saving) && f.dialog.is_none()
    })?;
    let bytes = std::fs::read(&path).map_err(|e| format!("read saved file: {e}"))?;
    let d = format!("saved {} bytes {:02X?}", bytes.len(), bytes);
    ensure(bytes == b"a\r\nb", || d.clone())?;
    let _ = std::fs::remove_file(&path);
    Ok(format!("new file saved as a CRLF b, no BOM ; {d}"))
}

fn e280(g: &mut G) -> R {
    // シェルを止めて（閉じた状態）から、新しい設定で開く
    g.with_term(|tm| {
        let t = tm.ensure_open()?;
        kill_pid(t.shell_pid)?;
        tm.wait_t("the shell is gone", WAIT_MS, |t| t.state != "running")?;
        Ok(())
    })?;
    let (dlg, _) = g.open_dialog()?;
    ensure(
        dialog::set_edit(dlg, dialog::ID_SHELL, "powershell.exe"),
        || "the shell field is missing".to_string(),
    )?;
    g.close_with(dlg, dialog::ID_OK)?;
    g.wait_sp("shell powershell.exe", 5000, |s| {
        s.shell_hash == h("powershell.exe")
    })?;
    g.with_term(|tm| {
        // 019：終了済みからの開き直しは無い。［新しいターミナル(N)］で新しいタブ（新しい設定のシェル）が加わり、前面になる
        let n0 = tm.t()?.tabs.len();
        tm.menu(VK_N)?;
        let t = tm.wait_t("the new shell is running", 15_000, |t| {
            t.state == "running" && t.tabs.len() == n0 + 1
        })?;
        if !t.tabs.iter().any(|x| x.state == "exited") {
            return Err(format!(
                "the exited tab did not stay: {}",
                crate::e2e_term::tabs_brief(&t)
            ));
        }
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let kids = tm.descendants();
            let n = count_named(&kids, "powershell.exe");
            if n >= 1 {
                return Ok(format!(
                    "{n} powershell.exe in the IDE's descendants (header text is not readable; checked by process)"
                ));
            }
            if Instant::now() >= end {
                return Err(format!(
                    "no powershell.exe among the IDE's descendants: {:?}",
                    kids.iter().map(|k| k.1.as_str()).collect::<Vec<_>>()
                ));
            }
            sleep(Duration::from_millis(200));
        }
    })
}

/// ツリーの probe からルート直下の名前（depth 0 はワークスペースのルート自身）
fn tree_names(f: &Full) -> Vec<String> {
    f.tree
        .as_ref()
        .map(|t| {
            t.rows
                .iter()
                .filter(|r| r.depth == 1)
                .map(|r| r.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Ctrl+P → `query` → 候補（`building` が終わるまで待つ）→ Esc
fn quick_open_names(ed: &Ed, query: &str) -> Result<Vec<String>, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_P);
    ed.wait("quick-open opens", WAIT_MS, |p| {
        p.quick_open.as_ref().is_some_and(|q| q.open)
    })?;
    input::type_text(query);
    let n = query.chars().count() as u64;
    let f = ed.wait("quick-open candidates", 10_000, |p| {
        p.quick_open
            .as_ref()
            .is_some_and(|q| q.open && q.query_chars == n && q.status != "building")
    })?;
    let items = f.quick_open.map(|q| q.items).unwrap_or_default();
    input::tap(VK_ESCAPE);
    ed.wait("quick-open closes", WAIT_MS, |p| {
        p.quick_open.as_ref().is_none_or(|q| !q.open)
    })?;
    Ok(items)
}

fn e281(g: &mut G) -> R {
    let ws = g.temp.join("e281");
    let _ = std::fs::remove_dir_all(&ws);
    for (rel, body) in [
        ("target/ulide_e281_in_target.txt", "t\n"),
        (".git/config", "g\n"),
        ("src/ulide_e281_src.txt", "s\n"),
    ] {
        let p = ws.join(rel);
        std::fs::create_dir_all(p.parent().ok_or("path")?).map_err(|e| format!("mkdir: {e}"))?;
        std::fs::write(&p, body).map_err(|e| format!("write: {e}"))?;
    }
    let ed = g.ed()?;
    ed.fg()?;
    // ターミナルにフォーカスがあると Ctrl+K がシェルへ行く（フォルダを開く＝Ctrl+K Ctrl+O）ので、先にエディタへ
    ed.click_text(0, 4.0, Button::Left)?;
    sleep(Duration::from_millis(150));
    input::open_folder_keys();
    dialog::pick_folder(&ed.ide, &ws)?;
    let f = ed.wait("the workspace tree", WAIT_MS, |p| {
        p.tree
            .as_ref()
            .is_some_and(|t| t.rows.iter().any(|r| r.name == "src"))
    })?;
    let names0 = tree_names(&f);
    ensure(
        names0.iter().any(|n| n == "target") && !names0.iter().any(|n| n == ".git"),
        || format!("initial tree {names0:?}"),
    )?;
    // 除外に target
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_edit(dlg, dialog::ID_EXCLUDE, "target"), || {
        "the exclude field is missing".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    let ed = g.ed()?;
    let f = ed.wait("target disappears from the tree", WAIT_MS, |p| {
        let n = tree_names(p);
        n.iter().any(|x| x == "src") && !n.iter().any(|x| x == "target")
    })?;
    let hidden = tree_names(&f);
    ensure(!hidden.iter().any(|n| n == ".git"), || {
        ".git is visible".to_string()
    })?;
    let found_excl = quick_open_names(ed, "ulide_e281_in")?;
    // 除外を空
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_edit(dlg, dialog::ID_EXCLUDE, ""), || {
        "the exclude field is missing".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    let ed = g.ed()?;
    let f = ed.wait("target comes back", WAIT_MS, |p| {
        tree_names(p).iter().any(|x| x == "target")
    })?;
    let shown = tree_names(&f);
    let found_back = quick_open_names(ed, "ulide_e281_in")?;
    let d = format!(
        "tree with target {names0:?} -> excluded {hidden:?} -> restored {shown:?}; file-name search for a file under target: excluded {found_excl:?}, restored {found_back:?}"
    );
    ensure(
        !shown.iter().any(|n| n == ".git")
            && found_excl.is_empty()
            && found_back.iter().any(|n| n == "ulide_e281_in_target.txt"),
        || d.clone(),
    )?;
    Ok(d)
}

fn e282(g: &mut G) -> R {
    // E281 の最後で除外を空にしたので、状態を整える（ダーク・Consolas・CRLF・powershell・除外 target・ターミナル 16）
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_edit(dlg, dialog::ID_EXCLUDE, "target"), || {
        "the exclude field is missing".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    g.wait_sp("exclude set", 5000, |s| s.exclude_len == 1)?;
    g.restart()?;
    let s = g.probe()?;
    let d = s.brief();
    ensure(
        s.theme == 2
            && s.dark
            && s.editor_font_hash == h("Consolas")
            && s.editor_size == 11
            && s.eol == 1
            && s.shell_hash == h("powershell.exe")
            && s.terminal_size == 16
            && s.exclude_len == 1
            && s.notice.is_empty(),
        || d.clone(),
    )?;
    let px = g.paint_check("E282", true)?;
    let bytes = g.file.read().ok_or("settings.toml does not exist")?;
    let txt = String::from_utf8(bytes).map_err(|_| "settings.toml is not UTF-8".to_string())?;
    for want in [
        "theme = \"dark\"",
        "font_family = \"Consolas\"",
        "new_file_eol = \"crlf\"",
        "shell = \"powershell.exe\"",
        "font_size = 16",
        "\"target\"",
    ] {
        ensure(txt.contains(want), || format!("settings.toml lacks {want}"))?;
    }
    Ok(format!(
        "all values kept after restart ; {px} ; file has every value as UTF-8 text"
    ))
}

fn e283(g: &mut G) -> R {
    let def = g
        .def
        .clone()
        .ok_or("E265 did not run (no default values)")?;
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::click(dlg, dialog::ID_RESET), || {
        "Reset not clickable".to_string()
    })?;
    sleep(Duration::from_millis(600));
    let ed = g.ed()?;
    ensure(dialog::task_dialog_of(&ed.ide, dlg).is_none(), || {
        "a confirmation dialog appeared on Reset".to_string()
    })?;
    let is_default = |s: &SettingsProbe| {
        s.theme == 0
            && s.dark == os_dark()
            && s.editor_font_hash == def.editor_font_hash
            && s.editor_size == 11
            && s.terminal_font_hash == def.terminal_font_hash
            && s.terminal_size == 11
            && s.eol == 0
            && s.shell_hash == def.shell_hash
            && s.exclude_len == 0
    };
    let s = g.wait_sp("defaults after Reset", 5000, is_default)?;
    let theme_text = dialog::get_control_text(dlg, dialog::ID_THEME).unwrap_or_default();
    ensure(theme_text == THEME_OS, || {
        format!("theme field {theme_text:?}")
    })?;
    g.close_with(dlg, dialog::ID_CANCEL)?;
    sleep(Duration::from_millis(300));
    let px = g.paint_check("E283", os_dark())?;
    let txt = g
        .file_text()
        .ok_or("settings.toml does not exist after Reset")?;
    ensure(!txt.contains("[appearance]"), || {
        "the file still has [appearance]".to_string()
    })?;
    g.restart()?;
    let s2 = g.probe()?;
    ensure(is_default(&s2) && s2.notice.is_empty(), || {
        format!("after restart: {}", s2.brief())
    })?;
    Ok(format!(
        "no confirmation, defaults shown ({}), {px}, no [appearance] in the file, defaults after restart",
        s.theme
    ))
}

fn e284(g: &mut G) -> R {
    ensure(g.file.exists(), || {
        "settings.toml does not exist (E283 saved the defaults)".to_string()
    })?;
    g.file.set_readonly(true)?;
    let r = e284_inner(g);
    // 失敗しても読み取り専用を残さない
    let _ = g.file.set_readonly(false);
    r
}

fn e284_inner(g: &mut G) -> R {
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_combo(dlg, dialog::ID_THEME, THEME_DARK), || {
        "no dark item".to_string()
    })?;
    ensure(dialog::click(dlg, dialog::ID_OK), || {
        "OK not clickable".to_string()
    })?;
    let how = g.answer_task(dlg, &["設定を保存できませんでした"])?;
    ensure(
        dialog::wait_dialog_gone(dlg, Duration::from_secs(5)),
        || "the settings dialog did not close after E-402".to_string(),
    )?;
    let s = g.wait_sp("dark kept but unsaved", 5000, |s| {
        s.dark && s.theme == 2 && s.unsaved && s.save_failures >= 1 && !s.dialog_open
    })?;
    sleep(Duration::from_millis(300));
    let px = g.paint_check("E284", true)?;
    ensure(g.wait_log("settings_save_failed", 4000), || {
        "error.log has no settings_save_failed line".to_string()
    })?;
    let log = g.read_logs();
    ensure(
        log.lines()
            .any(|l| l.contains("settings_save_failed") && l.contains("ERROR")),
        || "settings_save_failed is not an ERROR line".to_string(),
    )?;
    // 読み取り専用を外して、もう一度
    g.file.set_readonly(false)?;
    let (dlg, _) = g.open_dialog()?;
    ensure(dialog::set_edit(dlg, dialog::ID_EDITOR_SIZE, "12"), || {
        "the editor size field is missing".to_string()
    })?;
    g.close_with(dlg, dialog::ID_OK)?;
    let s2 = g.wait_sp("saved", 5000, |s| s.editor_size == 12 && !s.unsaved)?;
    let txt = g.file_text().ok_or("settings.toml does not exist")?;
    ensure(
        txt.contains("theme = \"dark\"") && txt.contains("font_size = 12"),
        || "the file lacks dark and 12 after the retry".to_string(),
    )?;
    g.stop();
    g.logs_clean()?;
    Ok(format!(
        "1st: E-402 over the settings dialog ({how}), dialog closed, dark kept, unsaved, save_failures {}, {px}, error.log has an ERROR settings_save_failed; 2nd: file has dark and 12, unsaved {}; error.log has no setting values",
        s.save_failures, s2.unsaved
    ))
}

// ---------------------------------------------------------------------------------------------
// 実行

pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let home = std::env::var("USERPROFILE").map_err(|_| "USERPROFILE is not set".to_string())?;
    let (tc, _ws) = prepare_tc()?;
    let temp = tc.parent().ok_or("termchild folder")?.join("settings-e2e");
    std::fs::create_dir_all(&temp).map_err(|e| format!("{}: {e}", temp.display()))?;
    let area = DataArea::new()?;
    let file = SettingsFile::in_dir(&area.path().join(APP_DIR));
    let mut g = G {
        exe,
        shots,
        area,
        file,
        ed: None,
        tc: tc.clone(),
        home,
        def: None,
        temp,
    };
    type F = for<'x, 'y> fn(&'x mut G<'y>) -> R;
    let steps: [(&'static str, F); 20] = [
        ("E265", e265),
        ("E266", e266),
        ("E267", e267),
        ("E268", e268),
        ("E269", e269),
        ("E270", e270),
        ("E271", e271),
        ("E272", e272),
        ("E273", e273),
        ("E274", e274),
        ("E275", e275),
        ("E276", e276),
        ("E277", e277),
        ("E278", e278),
        ("E279", e279),
        ("E280", e280),
        ("E281", e281),
        ("E282", e282),
        ("E283", e283),
        ("E284", e284),
    ];
    let mut out = Vec::new();
    for (id, f) in steps {
        // 前のステップの失敗で残ったダイアログを片付ける（E271 は E270 が開いた設定画面を引き継げる）
        if let Some(ed) = g.ed.as_ref() {
            if id != "E271" {
                dialog::close_settings(&ed.ide);
            }
            ed.recover();
        }
        // 再起動しないステップでは、IDE が落ちていれば起動し直す
        let r = if matches!(id, "E265" | "E266" | "E267" | "E268" | "E269" | "E270") {
            f(&mut g)
        } else {
            g.start().and_then(|()| f(&mut g))
        };
        let st = mk(id, r);
        eprintln!(
            "[settings] {} {} {}",
            st.id,
            if st.pass { "PASS" } else { "FAIL" },
            st.detail
        );
        out.push(st);
    }
    g.stop();
    let _ = g.file.set_readonly(false);
    let _ = std::fs::remove_dir_all(tc.parent().unwrap_or(Path::new(".")));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_ids_are_e265_to_e284() {
        assert_eq!(STEP_IDS.len(), 20);
        assert_eq!(STEP_IDS[0], "E265");
        assert_eq!(STEP_IDS[19], "E284");
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 265 + i));
        }
    }

    #[test]
    fn linear_prediction() {
        assert_eq!(lerp(6.0, 10.0, 72.0, 142.0, 11.0), 20.0);
        assert_eq!(lerp(1.0, 5.0, 1.0, 9.0, 3.0), 5.0);
    }

    #[test]
    fn longest_vertical_run() {
        assert_eq!(longest_run(&[false, true, true, false, true]), (1, 2));
        assert_eq!(longest_run(&[true, true, true]), (0, 3));
        assert_eq!(longest_run(&[]), (0, 0));
    }

    #[test]
    fn sample_matches_tbl001() {
        assert!(SAMPLE_TOML.contains("shell = \"cmd.exe\""));
        assert!(SAMPLE_TOML.contains("font_size = 12"));
        assert_eq!(WARN_LIGHT, 0x9D5D00);
    }

    #[test]
    fn theme_pick() {
        assert_eq!(theme_of(true).bg, 0x1E1E1E);
        assert_eq!(theme_of(false).bg, 0xFFFFFF);
        assert!(ensure(true, || "x".into()).is_ok());
        assert!(ensure(false, || "x".into()).is_err());
    }
}
