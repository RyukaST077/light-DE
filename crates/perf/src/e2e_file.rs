//! `ulide-perf e2e --only file`：E40〜E59（specs/003-file-open-save/contracts/perf-cli.md §2）。
//!
//! 「開く(p)」＝ Ctrl+O → `#32770` を待つ → ファイル名欄へフルパス → Enter（dialog.rs）。保存先の指定も同じ。各操作の後は
//! probe（`doc`・`dialog`・`notice`）が期待の状態になるまで最大 5 秒待つ。確認・エラーの TaskDialog は probe の `dialog`
//! で判定し、Alt+アクセスキー・Enter・Esc で答える。判定はファイルのバイト列（ハッシュ）・probe・タイトル・画素で行う。
//!
//! 単位 #4（タブ）の後も `doc` はアクティブなタブを指すので、E40〜E56・E58・E59 の判定はそのまま読める。E57 だけは
//! 「別のファイルを開くと新しいタブが開き、C-004 は出ない」に読み替えた（ASSUMPTION A-016）。

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;

use crate::capture::{self, Theme};
use crate::dialog::{self, Answer};
use crate::e2e::{Step, client_info};
use crate::e2e_edit::{EGeo, ink_count};
use crate::fixtures::{self, Fixtures};
use crate::input::{self, Mods};
use crate::layout::Panels;
use crate::probe::{Full, ProbeWindow, fnv1a};
use crate::proc::{self, Ide};

type R = Result<String, String>;

/// 通常の状態遷移を待つ上限
const WAIT_MS: u64 = 5000;
/// 50 MB の読み込みを待つ上限
const WAIT_BIG_MS: u64 = 30_000;
const MIXED_LF: &str = "混在 (LF)";

/// E43 の後の `utf8_ja.txt`（「x」を 1 行目の末尾に足したもの）
fn ja_x() -> String {
    "日本語のテキストx\nSecond line\n".to_string()
}
/// E44 の `copy.txt`（さらに「y」）
fn ja_xy() -> String {
    "日本語のテキストxy\nSecond line\n".to_string()
}

/// `bytes` の `at` バイト目の前に `ins` を入れたもの
fn insert_at(bytes: &[u8], at: usize, ins: &[u8]) -> Vec<u8> {
    let mut v = bytes.to_vec();
    v.splice(at..at, ins.iter().copied());
    v
}

/// E51 の期待：1 行目（`alpha`）の末尾に「!」。BOM があればその分ずらす。1 行目以外・改行・BOM はそのまま
fn expect_first_line_bang(orig: &[u8]) -> Vec<u8> {
    let bom = if orig.starts_with(&fixtures::BOM) {
        3
    } else {
        0
    };
    insert_at(orig, bom + fixtures::LINES3[0].len(), b"!")
}

/// E52・E53 の期待：末尾の後ろに LF と「e」
fn expect_append_lf_e(orig: &[u8]) -> Vec<u8> {
    let mut v = orig.to_vec();
    v.extend_from_slice(b"\ne");
    v
}

fn bytes_match(label: &str, got: &[u8], want: &[u8]) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!(
            "{label}: bytes differ (got {} bytes {:016x}, want {} bytes {:016x}); got head {:02x?}",
            got.len(),
            fnv1a(got),
            want.len(),
            fnv1a(want),
            &got[..got.len().min(24)]
        ))
    }
}

struct Fe<'a> {
    ide: Ide,
    win: ProbeWindow,
    fx: Fixtures,
    theme: &'static Theme,
    panels: Panels,
    shots: Option<&'a Path>,
    /// E43 の後の `utf8_ja.txt` のハッシュ
    h_e43: u64,
    /// E57 の開始時点の cmd.exe の PID（E58 で新しいものを調べる）
    cmd_baseline: Vec<u32>,
}

impl Fe<'_> {
    // ------------------------------------------------------------ 共通の道具

    fn fg(&self) -> Result<(), String> {
        if input::ensure_foreground(self.ide.hwnd) {
            Ok(())
        } else {
            Err("could not bring the window to the foreground".into())
        }
    }

    fn full(&self) -> Option<Full> {
        self.win.probe_full(self.ide.hwnd, 0)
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

    fn title(&self) -> String {
        title_of(self.ide.hwnd)
    }

    fn read(path: &Path) -> Result<Vec<u8>, String> {
        fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn ctrl_o_pick(&self, path: &Path) -> Result<(), String> {
        self.fg()?;
        input::chord(Mods::CTRL, VK_O);
        dialog::pick(&self.ide, path)
    }

    fn save_key(&self) -> Result<(), String> {
        self.fg()?;
        input::chord(Mods::CTRL, VK_S);
        Ok(())
    }

    /// Ctrl+Shift+S → 保存ダイアログへ `path`
    fn save_as_pick(&self, path: &Path) -> Result<(), String> {
        self.fg()?;
        input::chord(Mods::CTRL_SHIFT, VK_S);
        dialog::pick(&self.ide, path)
    }

    /// 開く(path) → `doc.name == name`・読み込み完了まで待つ。C-004（未保存の文書）が出たら Alt+N（保存せずに閉じる）で答える
    fn open_loaded(&self, path: &Path, name: &str, ms: u64) -> Result<Full, String> {
        self.ctrl_o_pick(path)?;
        let end = Instant::now() + Duration::from_millis(ms);
        let ready = |p: &Full| p.doc_name() == name && !p.busy() && p.dialog.is_none();
        let mut answered = false;
        loop {
            let (_, last) = dialog::wait_probe(&self.win, &self.ide, 300, |p| {
                ready(p) || p.dialog_is("C-004")
            });
            match last {
                Some(p) if ready(&p) => return Ok(p),
                Some(p) if p.dialog_is("C-004") && !answered => {
                    dialog::answer(&self.win, &self.ide, "C-004", Answer::ALT_N)?;
                    answered = true;
                }
                other => {
                    if Instant::now() >= end {
                        return Err(format!(
                            "open {name}: not loaded within {ms} ms ({})",
                            other.map_or("probe did not answer".into(), |p| p.brief())
                        ));
                    }
                }
            }
        }
    }

    /// 保存の完了（`doc.name == name`、未保存でなく、保存中でなく、ダイアログなし）
    fn wait_saved(&self, name: &str) -> Result<Full, String> {
        self.wait(&format!("saved as {name}"), WAIT_MS, |p| {
            p.doc_name() == name && !p.dirty() && !p.busy() && p.dialog.is_none()
        })
    }

    /// エラー・確認の TaskDialog（`id`、`kind` があれば `dialog_kind` も）を待ち、`how` で答える
    fn expect_dialog(&self, id: &str, kind: Option<&str>, how: Answer) -> Result<String, String> {
        let p = self.wait(&format!("dialog {id}"), WAIT_MS, |p| {
            p.dialog_is(id) && kind.is_none_or(|k| p.dialog_kind.as_deref() == Some(k))
        })?;
        let seen = format!("{id}/{}", p.dialog_kind.as_deref().unwrap_or("-"));
        dialog::answer(&self.win, &self.ide, id, how)?;
        Ok(seen)
    }

    /// 開く(path) → エラーダイアログを待って Enter
    fn open_error(&self, path: &Path, id: &str, kind: Option<&str>) -> Result<String, String> {
        self.ctrl_o_pick(path)?;
        self.expect_dialog(id, kind, Answer::Enter)
    }

    /// 1 文字以上をエディタへ入力し、`pred` が満たされるまで待つ。届かなければ F6（フォーカスの移動）を 1 回押して打ち直す。
    /// 打ち直しても二重にならないのは、`text` を打つ前の状態が `pred` を満たさない（＝まだ何も届いていない）ときだけ
    fn type_checked(&self, text: &str, pred: impl Fn(&Full) -> bool) -> Result<Full, String> {
        self.fg()?;
        input::type_text(text);
        if let (true, Some(p)) = dialog::wait_probe(&self.win, &self.ide, 1500, &pred) {
            return Ok(p);
        }
        input::tap(VK_F6);
        input::type_text(text);
        self.wait(&format!("typed {text:?}"), WAIT_MS, pred)
    }

    fn children(&self) -> u32 {
        self.ide.children()
    }

    fn cmd_pids() -> Vec<u32> {
        proc::list_processes()
            .into_iter()
            .filter(|(_, _, n)| n.eq_ignore_ascii_case("cmd.exe"))
            .map(|(pid, _, _)| pid)
            .collect()
    }

    /// 前のステップの失敗で残ったダイアログを片付ける（Esc／Enter）
    fn recover(&self) {
        for _ in 0..3 {
            if dialog::file_dialog(&self.ide).is_some() {
                dialog::cancel_file_dialog(&self.ide);
                continue;
            }
            match self.full().and_then(|p| p.dialog) {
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

    fn step(&mut self, id: &'static str, f: fn(&mut Self) -> R) -> Step {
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

    // ------------------------------------------------------------ E40〜E49

    fn e40(&mut self) -> R {
        self.fg()?;
        input::chord(Mods::CTRL, VK_N);
        let p = self.wait("new document 無題-2 (not dirty, empty)", WAIT_MS, |p| {
            p.doc_name() == "無題-2" && !p.dirty() && p.p.len == 0
        })?;
        Ok(p.brief())
    }

    fn e41(&mut self) -> R {
        self.type_checked("a", |p| p.p.len == 1)?;
        self.type_checked_more("\nb", |p| p.p.len == 3)?;
        self.save_key()?;
        let dst = self.fx.work("new1.txt");
        dialog::pick(&self.ide, &dst)?;
        let p = self.wait_saved("new1.txt")?;
        bytes_match("new1.txt", &Self::read(&dst)?, b"a\nb")?;
        let title = self.title();
        if title.contains('●') {
            return Err(format!("title still has the dirty mark: {title:?}"));
        }
        Ok(format!("new1.txt = a\\nb; title {title:?}; {}", p.brief()))
    }

    /// 既に届いている状態に続けて入力する（F6 の打ち直しはしない）
    fn type_checked_more(&self, text: &str, pred: impl Fn(&Full) -> bool) -> Result<Full, String> {
        self.fg()?;
        input::type_text(text);
        self.wait(&format!("typed {text:?}"), WAIT_MS, pred)
    }

    fn e42(&mut self) -> R {
        let path = self.fx.data("utf8_ja.txt");
        let want = fnv1a(fixtures::UTF8_JA.as_bytes());
        let p = self.open_loaded(&path, "utf8_ja.txt", WAIT_MS)?;
        if p.p.hash != want {
            return Err(format!(
                "hash {:016x}, want {want:016x} ({})",
                p.p.hash,
                p.brief()
            ));
        }
        // 画面：本文 1 行目に文字（fg）の画素
        let (mut ink, mut fgn) = (0, 0);
        for attempt in 0..6 {
            if attempt > 0 {
                sleep(Duration::from_millis(150));
            }
            let (Some(info), Some(cur)) = (client_info(self.ide.hwnd), self.full()) else {
                continue;
            };
            let Some(shot) = capture::capture(info.0, info.1, info.2, info.3) else {
                continue;
            };
            let g = EGeo::new(info, &cur.p, &self.panels);
            let (x0, y0, x1, y1) = g.text_rect(0, 0.0, 160.0);
            ink = ink_count(
                &shot,
                (x0, y0, x1, y1),
                &[self.theme.current_line, self.theme.bg],
                60,
            );
            fgn = shot.count_near(x0, y0, x1, y1, self.theme.fg, 48);
            if let Some(dir) = self.shots {
                let _ = shot.save_bmp(&dir.join("E42.bmp"));
            }
            if ink >= 10 && fgn >= 1 {
                break;
            }
        }
        if ink < 10 || fgn < 1 {
            return Err(format!(
                "line 1 shows too few glyph pixels: ink {ink} (need >=10), fg-colored {fgn} (need >=1)"
            ));
        }
        Ok(format!(
            "hash {want:016x}; line 1 glyph pixels {ink}, fg-colored {fgn}"
        ))
    }

    fn e43(&mut self) -> R {
        let path = self.fx.data("utf8_ja.txt");
        self.fg()?;
        input::tap(VK_END);
        let typed = self.type_checked_more("x", |p| p.dirty() && p.p.len > 0)?;
        let title = self.title();
        if !title.starts_with("utf8_ja.txt●") {
            return Err(format!(
                "title before saving: {title:?} (want utf8_ja.txt●…)"
            ));
        }
        if typed.p.hash != fnv1a(ja_x().as_bytes()) {
            return Err(format!(
                "buffer after typing is not the expected text ({})",
                typed.brief()
            ));
        }
        self.save_key()?;
        self.wait_saved("utf8_ja.txt")?;
        let bytes = Self::read(&path)?;
        bytes_match("utf8_ja.txt", &bytes, ja_x().as_bytes())?;
        self.h_e43 = fnv1a(&bytes);
        let after = self.title();
        if after.contains('●') {
            return Err(format!("title after saving still has the mark: {after:?}"));
        }
        Ok(format!(
            "title before {title:?}; saved bytes ok (hash {:016x})",
            self.h_e43
        ))
    }

    fn e44(&mut self) -> R {
        self.type_checked_more("y", |p| p.dirty())?;
        let dst = self.fx.work("copy.txt");
        self.save_as_pick(&dst)?;
        self.wait_saved("copy.txt")?;
        bytes_match("copy.txt", &Self::read(&dst)?, ja_xy().as_bytes())?;
        let orig = fnv1a(&Self::read(&self.fx.data("utf8_ja.txt"))?);
        if orig != self.h_e43 {
            return Err(format!(
                "utf8_ja.txt changed by Save As: {orig:016x} (was {:016x})",
                self.h_e43
            ));
        }
        Ok("copy.txt = content; utf8_ja.txt unchanged; doc is copy.txt".into())
    }

    fn e45(&mut self) -> R {
        let dst = self.fx.work("new1.txt");
        let before = Self::read(&dst)?;
        // Esc：上書きしない
        self.save_as_pick(&dst)?;
        self.expect_dialog("C-005", None, Answer::Esc)?;
        sleep(Duration::from_millis(300));
        dialog::cancel_file_dialog(&self.ide); // 保存ダイアログが戻っていたら閉じる
        bytes_match("new1.txt after Esc", &Self::read(&dst)?, &before)?;
        let p = self.wait("doc still copy.txt after Esc", WAIT_MS, |p| {
            p.doc_name() == "copy.txt" && p.dialog.is_none()
        })?;
        // Alt+O：上書きする
        self.save_as_pick(&dst)?;
        self.expect_dialog("C-005", None, Answer::ALT_O)?;
        self.wait_saved("new1.txt")?;
        bytes_match(
            "new1.txt after Alt+O",
            &Self::read(&dst)?,
            ja_xy().as_bytes(),
        )?;
        Ok(format!(
            "Esc kept new1.txt; Alt+O overwrote it ({})",
            p.doc_name()
        ))
    }

    fn e46(&mut self) -> R {
        let sjis = self.fx.data("sjis.txt");
        let bin = self.fx.data("binary.exe");
        let (h_sjis, h_bin) = (fnv1a(&Self::read(&sjis)?), fnv1a(&Self::read(&bin)?));
        let a = self.open_error(&sjis, "E-101", None)?;
        let b = self.open_error(&bin, "E-101", None)?;
        let now = (fnv1a(&Self::read(&sjis)?), fnv1a(&Self::read(&bin)?));
        if now != (h_sjis, h_bin) {
            return Err("sjis.txt or binary.exe changed".into());
        }
        let children = self.children();
        let p = self.wait("document unchanged (new1.txt)", WAIT_MS, |p| {
            p.doc_name() == "new1.txt" && p.dialog.is_none()
        })?;
        if children != 0 {
            return Err(format!("{children} child process(es) of the IDE (want 0)"));
        }
        Ok(format!(
            "{a}, {b}; hashes unchanged; children 0; doc {}",
            p.doc_name()
        ))
    }

    fn e47(&mut self) -> R {
        let p = self.open_loaded(&self.fx.data("empty.txt"), "empty.txt", WAIT_MS)?;
        if p.p.len != 0 || p.enc() != "UTF-8" {
            return Err(format!("len {} enc {:?} (want 0, UTF-8)", p.p.len, p.enc()));
        }
        Ok(p.brief())
    }

    fn e48(&mut self) -> R {
        let p = self.open_loaded(&self.fx.data("max.txt"), "max.txt", WAIT_BIG_MS)?;
        let seen = self.open_error(&self.fx.data("over.txt"), "E-102", None)?;
        Ok(format!(
            "max.txt opened (len {}); over.txt -> {seen}",
            p.p.len
        ))
    }

    fn e49(&mut self) -> R {
        let a = self.open_error(
            &self.fx.data("noread.txt"),
            "E-103",
            Some("PermissionDenied"),
        )?;
        self.fx.lock("locked.txt")?;
        let locked = self.fx.work("locked.txt");
        let b = self.open_error(&locked, "E-103", Some("Locked"));
        self.fx.unlock();
        Ok(format!("noread.txt -> {a}; locked.txt -> {}", b?))
    }

    // ------------------------------------------------------------ E50〜E59

    fn e50(&mut self) -> R {
        let ro = self.fx.data("ro.txt");
        let p = self.open_loaded(&ro, "ro.txt", WAIT_MS)?;
        if !p.ro() {
            return Err(format!("doc.ro is false ({})", p.brief()));
        }
        let h = fnv1a(fixtures::RO_TXT.as_bytes());
        self.fg()?;
        input::type_text("z");
        let mut n = self.wait("notice I-006 after typing", 2000, |p| {
            p.notice.as_deref() == Some("I-006")
        });
        if n.is_err() {
            input::tap(VK_F6); // 入力が届いていないかもしれない
            input::type_text("z");
            n = self.wait("notice I-006 after typing", 3000, |p| {
                p.notice.as_deref() == Some("I-006")
            });
        }
        n?;
        input::tap(VK_BACK);
        sleep(Duration::from_millis(200));
        let q = self.full().ok_or("probe did not answer")?;
        if q.p.hash != h || !q.ro() {
            return Err(format!(
                "read-only document changed or lost ro ({})",
                q.brief()
            ));
        }
        // 保存 → 保存ダイアログ（M-21）→ ro_copy.txt
        self.save_key()?;
        let dst = self.fx.work("ro_copy.txt");
        dialog::pick(&self.ide, &dst)?;
        let s = self.wait_saved("ro_copy.txt")?;
        if s.ro() {
            return Err(format!("doc.ro still true after Save As ({})", s.brief()));
        }
        bytes_match(
            "ro_copy.txt",
            &Self::read(&dst)?,
            fixtures::RO_TXT.as_bytes(),
        )?;
        bytes_match("ro.txt", &Self::read(&ro)?, fixtures::RO_TXT.as_bytes())?;
        Ok("ro opened read-only, edits ignored with I-006, Ctrl+S offered Save As, ro.txt unchanged".into())
    }

    /// bom・nobom・crlf：開く → Ctrl+Home → End →「!」→ Ctrl+S → バイト列
    fn e51(&mut self) -> R {
        let mut parts = Vec::new();
        for name in ["bom.txt", "nobom.txt", "crlf.txt"] {
            let path = self.fx.data(name);
            let orig = Self::read(&path)?;
            self.open_loaded(&path, name, WAIT_MS)?;
            input::key(VK_HOME, true, false);
            input::tap(VK_END);
            self.type_checked_more("!", |p| p.dirty())?;
            self.save_key()?;
            self.wait_saved(name)?;
            bytes_match(name, &Self::read(&path)?, &expect_first_line_bang(&orig))?;
            parts.push(name);
        }
        Ok(format!(
            "{}: BOM and EOLs preserved, only line 1 changed",
            parts.join(", ")
        ))
    }

    fn append_case(&mut self, name: &str, require_mixed_lf: bool) -> R {
        let path = self.fx.data(name);
        let orig = Self::read(&path)?;
        self.open_loaded(&path, name, WAIT_MS)?;
        input::key(VK_END, true, false);
        input::tap(VK_RETURN);
        let want_len = orig.len() as u64 + 2;
        self.type_checked_more("e", |p| p.dirty() && p.p.len == want_len)?;
        self.save_key()?;
        let p = self.wait_saved(name)?;
        bytes_match(name, &Self::read(&path)?, &expect_append_lf_e(&orig))?;
        if require_mixed_lf && p.eol() != MIXED_LF {
            return Err(format!("doc.eol {:?} (want {MIXED_LF:?})", p.eol()));
        }
        Ok(format!(
            "new line is LF, old lines kept; doc.eol {:?}",
            p.eol()
        ))
    }

    fn e52(&mut self) -> R {
        self.append_case("mixed31.txt", true)
    }

    fn e53(&mut self) -> R {
        self.append_case("mixed11.txt", false)
    }

    fn e54(&mut self) -> R {
        for name in [
            "bom.txt",
            "nobom.txt",
            "crlf.txt",
            "mixed31.txt",
            "utf8_ja.txt",
        ] {
            let path = self.fx.data(name);
            let before = Self::read(&path)?;
            self.open_loaded(&path, name, WAIT_MS)?;
            self.save_key()?;
            sleep(Duration::from_millis(400));
            self.wait(&format!("{name}: not busy"), WAIT_MS, |p| {
                !p.busy() && p.dialog.is_none()
            })?;
            bytes_match(name, &Self::read(&path)?, &before)?;
        }
        Ok("bom, nobom, crlf, mixed31, utf8_ja: saved without edits, bytes identical".into())
    }

    fn e55(&mut self) -> R {
        let path = self.fx.data("nocreate").join("target.txt");
        let before = Self::read(&path)?;
        self.open_loaded(&path, "target.txt", WAIT_MS)?;
        self.type_checked_more("q", |p| p.dirty())?;
        self.save_key()?;
        let seen = self.expect_dialog("E-104", Some("PermissionDenied"), Answer::Enter)?;
        let p = self.full().ok_or("probe did not answer")?;
        if !p.dirty() {
            return Err(format!(
                "document is not dirty after the failed save ({})",
                p.brief()
            ));
        }
        bytes_match("target.txt", &Self::read(&path)?, &before)?;
        Ok(format!("{seen}; still dirty; file unchanged"))
    }

    fn e56(&mut self) -> R {
        let path = self.fx.data("utf8_ja.txt");
        // E55 の未保存の文書は C-004 の「保存せずに閉じる」で捨てる（open_loaded が答える）
        self.open_loaded(&path, "utf8_ja.txt", WAIT_MS)?;
        {
            use std::io::Write;
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .map_err(|e| format!("append: {e}"))?;
            f.write_all(b"appended\n")
                .map_err(|e| format!("append: {e}"))?;
        }
        let on_disk = Self::read(&path)?;
        let typed = self.type_checked_more("w", |p| p.dirty())?;
        // Esc：ディスクは追記後のまま
        self.save_key()?;
        self.expect_dialog("C-006", None, Answer::Esc)?;
        bytes_match("after Esc", &Self::read(&path)?, &on_disk)?;
        // Alt+O：ディスク＝IDE の内容
        self.save_key()?;
        self.expect_dialog("C-006", None, Answer::ALT_O)?;
        self.wait_saved("utf8_ja.txt")?;
        let disk = Self::read(&path)?;
        if fnv1a(&disk) != typed.p.hash {
            return Err(format!(
                "disk {:016x} != IDE content {:016x}",
                fnv1a(&disk),
                typed.p.hash
            ));
        }
        Ok("Esc kept the external change; Alt+O wrote the IDE content".into())
    }

    /// 単位 #4（ASSUMPTION A-016）：タブがあるので、未保存の文書があっても別のファイルを開くと新しいタブが開き、
    /// C-004 は出ない（単位 #3 では C-004 の Esc／Alt+N を確かめていた）。未保存のタブは残る
    fn e57(&mut self) -> R {
        let run = self.fx.data("run.bat");
        self.cmd_baseline = Self::cmd_pids();
        let typed = self.type_checked_more("v", |p| p.dirty())?;
        let name = typed.doc_name().to_string();
        let tabs_before = typed.tabs.len();
        self.ctrl_o_pick(&run)?;
        let q = self.wait("run.bat opened in a new tab", WAIT_MS, |p| {
            p.doc_name() == "run.bat" && !p.busy() && p.dialog.is_none()
        })?;
        // C-004 が出ないこと（1 秒見る）
        let (shown, _) = dialog::wait_probe(&self.win, &self.ide, 1000, |p| p.dialog.is_some());
        if shown {
            return Err(format!(
                "a dialog appeared opening a file while dirty ({})",
                q.brief()
            ));
        }
        let want = fnv1a(fixtures::RUN_BAT.as_bytes());
        if q.p.hash != want {
            return Err(format!(
                "run.bat content {:016x}, want {want:016x}",
                q.p.hash
            ));
        }
        // 未保存のタブが残り、タブが 1 つ増えた
        let kept = q.tab(&name).is_some_and(|t| t.dirty);
        if !kept || q.tabs.len() != tabs_before + 1 {
            return Err(format!(
                "dirty tab {name} not kept or tab count {} -> {} ({})",
                tabs_before,
                q.tabs.len(),
                q.tabs_brief()
            ));
        }
        Ok(format!(
            "no C-004; run.bat opened in a new tab with the file's content; {name} kept dirty ({} -> {} tabs)",
            tabs_before,
            q.tabs.len()
        ))
    }

    fn e58(&mut self) -> R {
        let p = self.open_loaded(&self.fx.data("build.rs"), "build.rs", WAIT_MS)?;
        let want = fnv1a(fixtures::BUILD_RS.as_bytes());
        if p.p.hash != want {
            return Err(format!(
                "build.rs content {:016x}, want {want:016x}",
                p.p.hash
            ));
        }
        let children = self.children();
        if children != 0 {
            return Err(format!("{children} child process(es) of the IDE (want 0)"));
        }
        // E57 以降に新しく起動した cmd.exe（run.bat の実行の痕跡）。親が IDE のものは不合格、他の親のものは参考
        let fresh: Vec<(u32, u32)> = proc::list_processes()
            .into_iter()
            .filter(|(pid, _, n)| {
                n.eq_ignore_ascii_case("cmd.exe") && !self.cmd_baseline.contains(pid)
            })
            .map(|(pid, ppid, _)| (pid, ppid))
            .collect();
        if let Some((pid, _)) = fresh.iter().find(|(_, ppid)| *ppid == self.ide.pid) {
            return Err(format!("the IDE started cmd.exe (pid {pid}) after E57"));
        }
        Ok(format!(
            "build.rs displayed; no child process of the IDE; new cmd.exe not started by the IDE: {}",
            fresh.len()
        ))
    }

    fn e59(&mut self) -> R {
        let before = self.full().ok_or("probe did not answer")?;
        self.fg()?;
        input::chord(Mods::CTRL, VK_O);
        dialog::wait_file_dialog(&self.ide, dialog::DIALOG_WAIT)
            .ok_or("file dialog did not appear")?;
        sleep(Duration::from_millis(300));
        if !dialog::cancel_file_dialog(&self.ide) {
            return Err("file dialog did not close on Esc".into());
        }
        let p = self.wait("no change after Esc", WAIT_MS, |p| {
            p.dialog.is_none()
                && p.doc_name() == before.doc_name()
                && p.p.hash == before.p.hash
                && !p.busy()
        })?;
        Ok(format!("dialog closed; {}", p.brief()))
    }
}

pub(crate) fn title_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// IDE を起動して E40〜E59 を順に実行する。起動できない・最前面にできない場合は Err（終了コード 2）
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    if let Some(d) = shots {
        fs::create_dir_all(d).map_err(|e| format!("--shots: {e}"))?;
    }
    let run_id = format!("{}-{}", std::process::id(), proc::qpc());
    let me: PathBuf = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let fx = Fixtures::prepare(&run_id, &me)?;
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
    let mut fe = Fe {
        ide,
        win,
        fx,
        theme: capture::detect_theme(),
        panels: Panels::default(),
        shots,
        h_e43: 0,
        cmd_baseline: Vec::new(),
    };
    if !input::ensure_foreground(fe.ide.hwnd) {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    // 直前に別の IDE を終了した直後（e2e の全体実行）は最初の応答が遅れることがあるため最大 5 秒待つ
    let (_, first) = dialog::wait_probe(&fe.win, &fe.ide, 5000, |_| true);
    let first = first.ok_or("EditorProbe did not answer (WM_APP+0x50)")?;
    if first.doc.is_none() {
        return Err("the probe has no `doc` field (the IDE predates unit #3?)".into());
    }
    // ホバー表示を避けるため、マウスをクライアントの中央へ退避
    if let Some((ox, oy, w, h, _)) = client_info(fe.ide.hwnd) {
        input::mouse_move(ox + w / 2, oy + h / 2);
    }
    let mut steps = vec![fe.step("E40", Fe::e40)];
    steps.push(fe.step("E41", Fe::e41));
    steps.push(fe.step("E42", Fe::e42));
    steps.push(fe.step("E43", Fe::e43));
    steps.push(fe.step("E44", Fe::e44));
    steps.push(fe.step("E45", Fe::e45));
    steps.push(fe.step("E46", Fe::e46));
    steps.push(fe.step("E47", Fe::e47));
    steps.push(fe.step("E48", Fe::e48));
    steps.push(fe.step("E49", Fe::e49));
    steps.push(fe.step("E50", Fe::e50));
    steps.push(fe.step("E51", Fe::e51));
    steps.push(fe.step("E52", Fe::e52));
    steps.push(fe.step("E53", Fe::e53));
    steps.push(fe.step("E54", Fe::e54));
    steps.push(fe.step("E55", Fe::e55));
    steps.push(fe.step("E56", Fe::e56));
    steps.push(fe.step("E57", Fe::e57));
    steps.push(fe.step("E58", Fe::e58));
    steps.push(fe.step("E59", Fe::e59));
    dialog::close_ide(&mut fe.ide, &fe.win);
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_line_bang_keeps_bom_and_eol() {
        let bom = fixtures::lines3(true, "\n");
        let w = expect_first_line_bang(&bom);
        assert_eq!(&w[..3], &fixtures::BOM);
        assert_eq!(&w[3..9], b"alpha!");
        assert_eq!(w.len(), bom.len() + 1);
        let crlf = fixtures::lines3(false, "\r\n");
        let w = expect_first_line_bang(&crlf);
        assert_eq!(&w[..8], b"alpha!\r\n");
        assert_eq!(&w[8..], &crlf[7..]);
        let nobom = fixtures::lines3(false, "\n");
        assert_eq!(&expect_first_line_bang(&nobom)[..7], b"alpha!\n");
    }

    #[test]
    fn append_lf_e() {
        let m = fixtures::mixed31();
        let w = expect_append_lf_e(&m);
        assert_eq!(&w[..m.len()], &m[..]);
        assert_eq!(&w[m.len()..], b"\ne");
    }

    #[test]
    fn e43_e44_contents() {
        assert_eq!(ja_x(), "日本語のテキストx\nSecond line\n");
        assert_eq!(ja_xy().len(), ja_x().len() + 1);
        assert_eq!(insert_at(b"abc", 1, b"X"), b"aXbc");
        assert_eq!(insert_at(b"", 0, b"X"), b"X");
    }

    #[test]
    fn byte_comparison_messages() {
        assert!(bytes_match("f", b"ab", b"ab").is_ok());
        let e = bytes_match("f", b"ab", b"abc").unwrap_err();
        assert!(e.contains("got 2 bytes") && e.contains("want 3 bytes"));
    }
}
