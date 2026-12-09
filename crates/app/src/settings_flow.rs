//! 設定（settings.toml）の読み込み・設定画面からの適用・保存・既定に戻す・probe（単位 #14）。
//! 起動時は読むだけで、書き込み・フォルダ作成はしない（ファイルが無ければ既定値で起動：原則 III）。
//! 書くのは設定画面で値が変わったときだけ（A-015：制御スレッドで同期的に）。

use std::time::Instant;

use ulide_core::Eol;
use ulide_core::errlog::{Detail, Level, Record};
use ulide_core::settings::{
    self, BrokenKind, Changes, Field, Form, LoadResult, Notice, ReadOutcome, Settings, ThemeChoice,
};
use ulide_platform::fs::{FsOps, Paths};
use ulide_platform::ui::{
    DialogRequest, Display, FontConfig, FontSpec, SettingsControl, SettingsForm, SettingsProbe,
    SettingsReply, Window,
};
use ulide_platform::{ErrorKind, PlatformError};
use ulide_ui::shell::Notice as ShellNotice;
use ulide_ui::{ThemeSetting, messages, resolve_theme};

use crate::controller::AppHandler;
use crate::terminal_flow;
use crate::workspace_flow;

/// 起動時に設定を読む。戻り値の 2 つ目は読み込みに掛かった µs（probe の `load_us`）。
pub(crate) fn load_startup(
    fs: &dyn FsOps,
    paths: &dyn Paths,
    display: &dyn Display,
) -> (LoadResult, u32) {
    let t = Instant::now();
    let read = match paths.data_dir() {
        None => ReadOutcome::NotFound,
        Some(dir) => {
            let p = dir.join(settings::FILE_NAME);
            match fs.read_file(&p, settings::MAX_FILE, &|_, _| {}) {
                Ok(r) => ReadOutcome::Bytes(r.bytes),
                Err(e) => match e.kind {
                    ErrorKind::NotFound => ReadOutcome::NotFound,
                    ErrorKind::TooLarge => ReadOutcome::TooLarge,
                    _ => ReadOutcome::Failed,
                },
            }
        }
    };
    let loaded = settings::load(read, &|n| display.font_exists(n));
    let us = u32::try_from(t.elapsed().as_micros()).unwrap_or(u32::MAX);
    (loaded, us)
}

/// 設定のフォントを platform の `FontConfig` にする。
pub(crate) fn font_config(s: &Settings) -> FontConfig {
    let spec = |f: &settings::FontChoice| FontSpec {
        family: f.family.clone(),
        size_pt: f.size_pt,
    };
    FontConfig {
        editor: spec(&s.editor_font),
        terminal: spec(&s.terminal_font),
    }
}

/// 設定のテーマ選択を ui の `ThemeSetting` にする。
pub(crate) fn theme_setting(c: ThemeChoice) -> ThemeSetting {
    match c {
        ThemeChoice::Light => ThemeSetting::Light,
        ThemeChoice::Dark => ThemeSetting::Dark,
        ThemeChoice::System => ThemeSetting::System,
    }
}

// ---------------------------------------------------------------------------
// 画面の値 ⇄ 設定

fn to_platform(f: &Form) -> SettingsForm {
    SettingsForm {
        theme: match f.theme {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        },
        editor_font: f.editor_font.clone(),
        editor_size: f.editor_size.clone(),
        eol: u8::from(f.new_file_eol == Eol::CrLf),
        terminal_font: f.terminal_font.clone(),
        terminal_size: f.terminal_size.clone(),
        shell: f.shell.clone(),
        exclude: f.exclude.clone(),
    }
}

fn from_platform(f: SettingsForm) -> Form {
    Form {
        theme: match f.theme {
            1 => ThemeChoice::Light,
            2 => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        },
        editor_font: f.editor_font,
        editor_size: f.editor_size,
        new_file_eol: if f.eol == 1 { Eol::CrLf } else { Eol::Lf },
        terminal_font: f.terminal_font,
        terminal_size: f.terminal_size,
        shell: f.shell,
        exclude: f.exclude,
    }
}

fn invalid(f: Field) -> SettingsReply {
    let (control, line) = match f {
        Field::EditorFont => (SettingsControl::EditorFont, None),
        Field::EditorSize => (SettingsControl::EditorSize, None),
        Field::TerminalFont => (SettingsControl::TerminalFont, None),
        Field::TerminalSize => (SettingsControl::TerminalSize, None),
        Field::Shell => (SettingsControl::Shell, None),
        Field::ExcludeCount => (SettingsControl::Exclude, None),
        Field::ExcludeLine(n) => (SettingsControl::Exclude, Some(n)),
    };
    SettingsReply::Invalid {
        control,
        line,
        msg: messages::e401_task(f),
    }
}

// ---------------------------------------------------------------------------
// 起動時の通知

/// 最初の `resized` の後に 1 回：起動時の読み込みの通知を出す。C2・C3 はエラーログへ WARN
/// （項目名は既知のものだけ、値は出さない：原則 V）。
pub(crate) fn show_startup_notice(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    let n = std::mem::replace(&mut st.settings_notice, Notice::None);
    let (id, text, detail) = match n {
        Notice::None => return,
        Notice::W001(k) => (
            messages::NOTICE_W001,
            messages::W001_TEXT.to_string(),
            match k {
                BrokenKind::Read => Detail::Text("kind=read"),
                BrokenKind::TooLarge => Detail::Text("kind=too_large"),
                BrokenKind::NotUtf8 => Detail::Text("kind=not_utf8"),
                BrokenKind::Syntax { .. } => Detail::Text("kind=syntax"),
                BrokenKind::Version => Detail::Text("kind=version"),
            },
        ),
        Notice::W002(keys) => {
            let text = messages::w002(&keys);
            let mut names: Vec<&'static str> = Vec::new();
            for k in &keys {
                let n = KNOWN_KEYS
                    .iter()
                    .find(|x| **x == k.as_str())
                    .copied()
                    .unwrap_or("unknown");
                if !names.contains(&n) {
                    names.push(n);
                }
            }
            (messages::NOTICE_W002, text, Detail::Keys(names))
        }
    };
    let mut r = Record::new(Level::Warn, "settings", "settings_invalid", st.now_ms());
    r.detail = Some(detail);
    st.errlog.record(r);
    st.shell.show_warning(
        win,
        ShellNotice {
            id,
            text,
            warning: true,
        },
    );
}

/// ログに出してよいキー名（利用者が書いた未知のキー名は `unknown` にまとめる）。
const KNOWN_KEYS: [&str; 9] = [
    "appearance.theme",
    "editor.font_family",
    "editor.font_size",
    "editor.new_file_eol",
    "terminal.font_family",
    "terminal.font_size",
    "terminal.shell",
    "workspace.exclude",
    "git.status",
];

// ---------------------------------------------------------------------------
// 設定画面

/// ［設定(T)…］：現在の値で画面を開く（A-010：起動時に既定値へ置き換えた後の値）。
pub(crate) fn open_dialog(h: &mut AppHandler, win: &dyn Window) {
    if h.state.settings_stats.dialog_open {
        return;
    }
    h.state.settings_stats.dialog_open = true;
    let req = DialogRequest::Settings {
        form: to_platform(&settings::to_form(&h.state.settings)),
        texts: messages::settings_texts(),
        tag: messages::SETTINGS_TAG,
    };
    h.request_dialog(win, req, None, None, "");
}

/// 現在の設定の画面用の値（テスト用）。
#[cfg(test)]
pub(crate) fn current_form(h: &AppHandler) -> SettingsForm {
    to_platform(&settings::to_form(&h.state.settings))
}

/// 画面が閉じた。フォーカス・IME の復帰は呼び出し側（`sync_ime`）。
pub(crate) fn dialog_done(h: &mut AppHandler) {
    h.state.settings_stats.dialog_open = false;
}

/// ［適用］［OK］。検証 → 変わっていれば反映して保存。
pub(crate) fn apply(h: &mut AppHandler, win: &dyn Window, form: SettingsForm) -> SettingsReply {
    let mut new = match settings::validate(&from_platform(form)) {
        Ok(s) => s,
        Err(f) => return invalid(f),
    };
    // 設定画面に Git 欄は無いため、既存の `git.status` を引き継ぐ（FR-005a）
    new.git_status = h.state.settings.git_status;
    if new == h.state.settings {
        return SettingsReply::Applied; // A-003：何もしない
    }
    let old = h.state.settings.clone();
    apply_changes(h, win, &old, new);
    h.state.settings_stats.applies += 1;
    match save(h, win) {
        Ok(()) => SettingsReply::Applied,
        Err(e) => SettingsReply::SaveFailed {
            msg: messages::e402_task(e.kind, e.code),
        },
    }
}

/// ［既定に戻す］：既定値を反映し、同じでも保存する（FR-021）。
pub(crate) fn reset(h: &mut AppHandler, win: &dyn Window) -> SettingsReply {
    let def = Settings::default();
    let old = h.state.settings.clone();
    apply_changes(h, win, &old, def.clone());
    h.state.settings_stats.applies += 1;
    let save_failed = save(h, win)
        .err()
        .map(|e| messages::e402_task(e.kind, e.code));
    SettingsReply::Reset {
        form: to_platform(&settings::to_form(&def)),
        save_failed,
    }
}

/// 変わった項目だけ実行中の状態へ配る。見た目が変わったときだけ全体の無効化を 1 回。
pub(crate) fn apply_changes(h: &mut AppHandler, win: &dyn Window, old: &Settings, new: Settings) {
    let ch = settings::diff(old, &new);
    let st = &mut h.state;
    let mut visual = false;
    if ch.contains(Changes::THEME) {
        let display = st.display.clone();
        let theme = resolve_theme(Some(theme_setting(new.theme)), || {
            display.apps_use_light_theme()
        });
        st.shell.set_theme(theme);
        win.set_dark_titlebar(theme.is_dark);
        visual = true;
    }
    let editor = ch.contains(Changes::EDITOR_FONT);
    let terminal = ch.contains(Changes::TERMINAL_FONT);
    if editor || terminal {
        // 2 つ同時でも 1 回（R-05）。測定値は取り直すだけで、先頭の表示行・カーソルは保つ（A-004）
        win.set_fonts(&font_config(&new));
        st.settings_stats.font_sets += 1;
        if editor {
            st.view.refresh_metrics(win.shaper());
        }
        if terminal {
            terminal_flow::dpi_changed(st, win); // セルを測り直し、桁数・行数が変われば resize（隠れていれば表示時：A-012）
        }
        visual = true;
    }
    // シェル・新規ファイルの改行は `st.settings` を次の使用時に読むだけ（実行中のシェル・既存タブは変えない）
    st.settings = new;
    if ch.contains(Changes::EXCLUDE) {
        workspace_flow::set_excludes(h, win);
    }
    if ch.contains(Changes::GIT_STATUS) {
        h.on_workspace_changed(win);
    }
    let st = &mut h.state;
    if visual {
        st.settings_stats.full_invalidations += 1;
        win.invalidate(None);
    }
}

/// `settings.toml` へ全項目を書く。失敗しても反映は済み（`unsaved` を立て、次の変更で全項目を書く）。
pub(crate) fn save(h: &mut AppHandler, win: &dyn Window) -> Result<(), PlatformError> {
    let st = &mut h.state;
    match write_file(st.fs.as_ref(), st.paths.as_ref(), &st.settings) {
        Ok(()) => {
            st.settings_unsaved = false;
            st.settings_stats.saves += 1;
            if matches!(
                st.shell.notice_id(),
                Some(messages::NOTICE_W001 | messages::NOTICE_W002)
            ) && let Some(r) = st.shell.set_notice(None)
            {
                win.invalidate(Some(r));
            }
            Ok(())
        }
        Err(e) => {
            st.settings_unsaved = true;
            st.settings_stats.save_failures += 1;
            st.log(
                Level::Error,
                "settings",
                "settings_save_failed",
                Some(e.kind),
                Some(e.code),
                None,
            );
            Err(e)
        }
    }
}

fn write_file(fs: &dyn FsOps, paths: &dyn Paths, s: &Settings) -> Result<(), PlatformError> {
    let dir = paths.data_dir().ok_or(PlatformError {
        kind: ErrorKind::NotFound,
        code: 0,
        path: None,
        backup: None,
    })?;
    match fs.create_dir(&dir) {
        Ok(()) => {}
        Err(e) if e.kind == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    fs.write_atomic(
        &dir.join(settings::FILE_NAME),
        settings::serialize(s).as_bytes(),
        None,
    )
    .map(|_| ())
}

// ---------------------------------------------------------------------------
// probe（測定モードだけ。値の文字列はハッシュにする：原則 V）

pub(crate) fn probe(h: &AppHandler) -> SettingsProbe {
    let st = &h.state;
    let s = &st.settings;
    let stats = &st.settings_stats;
    let m = st.view.metrics();
    let (cw, ch) = st
        .terminal
        .as_ref()
        .map_or((0.0, 0.0), |t| t.view.cell_size());
    let notice = st
        .shell
        .notice_id()
        .filter(|id| matches!(*id, messages::NOTICE_W001 | messages::NOTICE_W002))
        .unwrap_or_default();
    SettingsProbe {
        theme: to_platform(&settings::to_form(s)).theme,
        dark: st.shell.theme().is_dark,
        editor_font_hash: terminal_flow::fnv1a(&s.editor_font.family),
        editor_size: s.editor_font.size_pt,
        terminal_font_hash: terminal_flow::fnv1a(&s.terminal_font.family),
        terminal_size: s.terminal_font.size_pt,
        eol: u8::from(s.new_file_eol == Eol::CrLf),
        shell_hash: terminal_flow::fnv1a(&s.shell),
        exclude_len: u32::try_from(s.exclude.len()).unwrap_or(u32::MAX),
        unsaved: st.settings_unsaved,
        applies: stats.applies,
        saves: stats.saves,
        save_failures: stats.save_failures,
        dialog_open: stats.dialog_open,
        notice: notice.to_string(),
        editor_line_h: m.map_or(0.0, |m| m.line_h),
        editor_digit_w: m.map_or(0.0, |m| m.digit_w),
        terminal_cell_w: cw,
        terminal_cell_h: ch,
        font_sets: stats.font_sets,
        full_invalidations: stats.full_invalidations,
        load_us: stats.load_us,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::sync::Arc;
    use ulide_core::Eol;
    use ulide_platform::fake::{FakeDisplay, FakeFs, FakePaths, FakeRecycle};
    use ulide_platform::ui::FontFamily;

    use crate::controller::AppHandler;

    fn data_dir() -> PathBuf {
        PathBuf::from("/data")
    }

    fn paths() -> FakePaths {
        let p = FakePaths::new();
        p.set_data_dir(Some(data_dir()));
        p
    }

    /// `font_exists` の呼び出し回数を数える Display。
    struct CountingDisplay(Cell<u32>);
    impl Display for CountingDisplay {
        fn apps_use_light_theme(&self) -> Option<bool> {
            None
        }
        fn font_exists(&self, _: &str) -> bool {
            self.0.set(self.0.get() + 1);
            true
        }
        fn font_families(&self) -> Vec<FontFamily> {
            Vec::new()
        }
    }

    #[test]
    fn sf01_no_file_gives_defaults_and_no_writes() {
        let fs = FakeFs::new();
        let (r, _) = load_startup(&fs, &paths(), &FakeDisplay::default());
        assert_eq!(r.settings, Settings::default());
        assert_eq!(r.notice, settings::Notice::None);
        assert!(fs.writes().is_empty());
        assert_eq!(fs.op_count(ulide_platform::fake::FakeOp::CreateDir), 0);
    }

    #[test]
    fn no_data_dir_is_not_found() {
        let fs = FakeFs::new();
        let (r, _) = load_startup(&fs, &FakePaths::new(), &FakeDisplay::default());
        assert_eq!(r.settings, Settings::default());
        assert_eq!(r.notice, settings::Notice::None);
    }

    #[test]
    fn default_fonts_do_not_query_font_exists() {
        let fs = FakeFs::new();
        let d = CountingDisplay(Cell::new(0));
        let _ = load_startup(&fs, &paths(), &d);
        assert_eq!(d.0.get(), 0);
    }

    #[test]
    fn sf26_new_file_eol_applies_to_startup_tab() {
        let fs = Arc::new(FakeFs::new());
        fs.put(
            data_dir().join(settings::FILE_NAME),
            b"schema_version = 1\n[editor]\nnew_file_eol = \"crlf\"\n".to_vec(),
        );
        let p = Arc::new(paths());
        let (loaded, us) = load_startup(fs.as_ref(), p.as_ref(), &FakeDisplay::default());
        assert_eq!(loaded.settings.new_file_eol, Eol::CrLf);
        let h = AppHandler::new(
            &ulide_ui::LIGHT,
            fs.clone(),
            p,
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_settings(loaded, us);
        let t = h.state().tabs.active().unwrap();
        assert_eq!(t.editor.buffer.new_eol(), Eol::CrLf);
    }

    #[test]
    fn converts_font_and_theme() {
        let mut s = Settings::default();
        s.editor_font.size_pt = 14;
        let c = font_config(&s);
        assert_eq!(c.editor.size_pt, 14);
        assert_eq!(c.terminal, FontConfig::default().terminal);
        assert_eq!(theme_setting(ThemeChoice::System), ThemeSetting::System);
        assert_eq!(theme_setting(ThemeChoice::Dark), ThemeSetting::Dark);
    }

    // ---- 単位 #14：設定画面の適用・保存・既定に戻す・通知・probe ----

    use ulide_core::errlog::ErrLog;
    use ulide_platform::fake::FakeWindow;
    use ulide_platform::ui::{DialogResult, KeyEvent, SizeDip, WindowHandler};
    use ulide_ui::{Command, DARK, LIGHT};

    const LOG_DIR: &str = "/data/logs";

    struct T {
        h: AppHandler,
        w: FakeWindow,
        fs: Arc<FakeFs>,
        log: Arc<ErrLog>,
    }

    fn app_with(file: Option<&str>, data_dir: bool) -> T {
        let fs = Arc::new(FakeFs::new());
        fs.put_dir("/"); // データ領域の親（無ければ create_dir が NotFound になる FakeFs の仕様）
        if let Some(f) = file {
            fs.put(
                data_dir_path().join(settings::FILE_NAME),
                f.as_bytes().to_vec(),
            );
        }
        let p = Arc::new(if data_dir { paths() } else { FakePaths::new() });
        let display = FakeDisplay::default();
        let (loaded, us) = load_startup(fs.as_ref(), p.as_ref(), &display);
        let log = Arc::new(ErrLog::new(fs.clone(), || Some(PathBuf::from(LOG_DIR))));
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            p,
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_errlog(log.clone())
        .with_settings(loaded, us)
        .with_display(Arc::new(display));
        let w = FakeWindow::default();
        h.resized(
            &w,
            SizeDip {
                w: 1200.0,
                h: 800.0,
            },
        );
        w.invalidations.borrow_mut().clear();
        T { h, w, fs, log }
    }

    fn data_dir_path() -> PathBuf {
        data_dir()
    }

    fn app() -> T {
        app_with(None, true)
    }

    fn form(t: &T) -> SettingsForm {
        to_platform(&settings::to_form(&t.h.state.settings))
    }

    fn full_invalidations(t: &T) -> usize {
        t.w.invalidations
            .borrow()
            .iter()
            .filter(|r| r.is_none())
            .count()
    }

    fn written(t: &T) -> String {
        let w = t.fs.writes();
        String::from_utf8(w.last().expect("write").bytes.clone()).unwrap()
    }

    fn log_text(t: &T) -> String {
        t.log.flush(std::time::Duration::from_millis(500));
        t.fs.appended().join("")
    }

    #[test]
    fn sf04_app_settings_opens_the_dialog_with_current_values() {
        let mut t = app();
        t.h.dispatch(Command::AppSettings, &t.w);
        let f = form(&t);
        match t.w.dialogs.borrow().last() {
            Some(DialogRequest::Settings { form, tag, .. }) => {
                assert_eq!(*tag, 18);
                assert_eq!(*form, f);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(t.h.state.settings_stats.dialog_open);
    }

    #[test]
    fn sf23_dialog_done_clears_dialog_open() {
        let mut t = app();
        t.h.dispatch(Command::AppSettings, &t.w);
        t.h.dialog_done(&t.w, 18, DialogResult::Button(1));
        assert!(!t.h.state.settings_stats.dialog_open);
    }

    #[test]
    fn sf05_dark_theme_applies_invalidates_once_and_saves() {
        let mut t = app();
        let mut f = form(&t);
        f.theme = 2;
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
        assert!(t.h.state.shell.theme().is_dark);
        assert_eq!(t.w.dark_titlebar.get(), Some(true));
        assert_eq!(full_invalidations(&t), 1);
        assert_eq!(t.fs.writes().len(), 1);
        assert!(written(&t).contains("theme = \"dark\""));
        assert_eq!(t.h.state.settings_stats.applies, 1);
        assert!(!t.h.state.settings_unsaved);
    }

    #[test]
    fn sf06_system_theme_follows_the_os_and_is_not_written() {
        let mut t = app();
        let mut f = form(&t);
        f.theme = 2;
        t.h.settings_apply(&t.w, f.clone());
        f.theme = 0; // OS はライト
        t.h.settings_apply(&t.w, f);
        assert!(!t.h.state.shell.theme().is_dark);
        assert_eq!(t.w.dark_titlebar.get(), Some(false));
        assert!(!written(&t).contains("[appearance]"));
        assert!(std::ptr::eq(t.h.state.shell.theme(), &LIGHT));
        assert!(!std::ptr::eq(t.h.state.shell.theme(), &DARK));
    }

    #[test]
    fn sf07_editor_size_changes_metrics_and_keeps_the_top_line() {
        let mut t = app();
        for _ in 0..200 {
            t.h.char_input(&t.w, "x\n");
        }
        let ctrl_end = KeyEvent {
            vk: 0x23,
            ctrl: true,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        };
        t.h.key_down(&t.w, ctrl_end);
        let top = t.h.state.view.top_line();
        assert!(top > 0);
        let before = t.h.state.view.metrics().unwrap().line_h;
        t.w.invalidations.borrow_mut().clear();
        let mut f = form(&t);
        f.editor_size = "72".into();
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
        assert_eq!(t.w.fonts_set.borrow().len(), 1);
        assert!(t.h.state.view.metrics().unwrap().line_h > before);
        assert_eq!(t.h.state.view.top_line(), top);
    }

    #[test]
    fn sf08_both_fonts_at_once_set_fonts_and_invalidate_once() {
        let mut t = app();
        let mut f = form(&t);
        f.editor_size = "20".into();
        f.terminal_size = "14".into();
        t.h.settings_apply(&t.w, f);
        assert_eq!(t.w.fonts_set.borrow().len(), 1);
        let c = t.w.fonts_set.borrow()[0].clone();
        assert_eq!((c.editor.size_pt, c.terminal.size_pt), (20, 14));
        assert_eq!(full_invalidations(&t), 1);
        assert_eq!(t.h.state.settings_stats.font_sets, 1);
    }

    #[test]
    fn sf10_bad_size_is_invalid_and_changes_nothing() {
        let mut t = app();
        let mut f = form(&t);
        f.editor_size = "73".into();
        let SettingsReply::Invalid { control, line, msg } = t.h.settings_apply(&t.w, f) else {
            panic!("expected Invalid");
        };
        assert_eq!((control, line), (SettingsControl::EditorSize, None));
        assert_eq!(msg, messages::e401_task(Field::EditorSize));
        assert_eq!(t.h.state.settings, Settings::default());
        assert!(t.fs.writes().is_empty());
        assert!(t.w.fonts_set.borrow().is_empty());
    }

    #[test]
    fn sf11_bad_exclude_line_is_reported_with_its_line() {
        let mut t = app();
        let mut f = form(&t);
        f.exclude = "a\nb\n..".into();
        let SettingsReply::Invalid { control, line, .. } = t.h.settings_apply(&t.w, f) else {
            panic!("expected Invalid");
        };
        assert_eq!((control, line), (SettingsControl::Exclude, Some(3)));
    }

    #[test]
    fn sf12_no_change_has_no_side_effects() {
        let mut t = app();
        let f = form(&t);
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
        assert!(t.fs.writes().is_empty());
        assert_eq!(full_invalidations(&t), 0);
        assert_eq!(t.h.state.settings_stats.applies, 0);
    }

    #[test]
    fn sf16_failed_save_keeps_the_change_and_logs_an_error() {
        let mut t = app();
        t.fs.inject_write_error(
            data_dir().join(settings::FILE_NAME),
            Some(ErrorKind::PermissionDenied),
        );
        let mut f = form(&t);
        f.theme = 2;
        let r = t.h.settings_apply(&t.w, f);
        assert!(matches!(r, SettingsReply::SaveFailed { .. }));
        assert!(t.h.state.shell.theme().is_dark);
        assert!(t.h.state.settings_unsaved);
        assert_eq!(t.h.state.settings_stats.save_failures, 1);
        let log = log_text(&t);
        assert!(log.contains("settings_save_failed"), "{log}");
        assert_eq!(t.log.stats().records, 1);
    }

    #[test]
    fn sf17_next_change_saves_everything_again() {
        let mut t = app();
        let path = data_dir().join(settings::FILE_NAME);
        t.fs.inject_write_error(path.clone(), Some(ErrorKind::PermissionDenied));
        let mut f = form(&t);
        f.theme = 2;
        t.h.settings_apply(&t.w, f.clone());
        t.fs.inject_write_error(path, None);
        f.editor_size = "20".into();
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
        assert_eq!(t.fs.writes().len(), 1);
        let body = written(&t);
        assert!(body.contains("theme = \"dark\"") && body.contains("20"));
        assert!(!t.h.state.settings_unsaved);
    }

    #[test]
    fn sf18_reset_applies_defaults_and_always_saves() {
        let mut t = app();
        let mut f = form(&t);
        f.theme = 2;
        f.editor_size = "20".into();
        t.h.settings_apply(&t.w, f);
        let r = t.h.settings_reset(&t.w);
        assert_eq!(
            r,
            SettingsReply::Reset {
                form: to_platform(&settings::to_form(&Settings::default())),
                save_failed: None
            }
        );
        assert_eq!(t.h.state.settings, Settings::default());
        assert!(!t.h.state.shell.theme().is_dark);
        assert_eq!(t.fs.writes().len(), 2);
        assert!(!written(&t).contains("[appearance]"));
        // すでに既定でも保存する
        t.h.settings_reset(&t.w);
        assert_eq!(t.fs.writes().len(), 3);
    }

    #[test]
    fn sf19_save_clears_w002_but_not_other_notices() {
        let mut t = app_with(
            Some("schema_version = 1\n[editor]\nfont_size = 999\n"),
            true,
        );
        assert_eq!(t.h.state.shell.notice_id(), Some("W-002"));
        let mut f = form(&t);
        f.theme = 2;
        t.h.settings_apply(&t.w, f);
        assert_eq!(t.h.state.shell.notice_id(), None);
        // I-006 は消さない
        t.h.state.shell.show_warning(
            &t.w,
            ShellNotice {
                id: messages::NOTICE_I006,
                text: "x".into(),
                warning: true,
            },
        );
        let mut f = form(&t);
        f.theme = 1;
        t.h.settings_apply(&t.w, f);
        assert_eq!(t.h.state.shell.notice_id(), Some("I-006"));
    }

    #[test]
    fn sf02_broken_file_shows_w001_logs_once_and_does_not_write() {
        let t = app_with(Some("[[[ not toml"), true);
        assert_eq!(t.h.state.shell.notice_id(), Some("W-001"));
        assert_eq!(t.h.state.shell.notice_text(), Some(messages::W001_TEXT));
        assert_eq!(t.log.stats().records, 1);
        assert!(log_text(&t).contains("settings_invalid"));
        assert!(t.fs.writes().iter().all(|w| w.path.starts_with(LOG_DIR)));
        assert_eq!(t.h.state.settings, Settings::default());
    }

    #[test]
    fn sf03_invalid_value_shows_w002_with_the_key_and_does_not_write() {
        let t = app_with(Some("[editor]\nfont_size = 999\n"), true);
        assert_eq!(t.h.state.shell.notice_id(), Some("W-002"));
        assert!(
            t.h.state
                .shell
                .notice_text()
                .unwrap()
                .contains("editor.font_size")
        );
        let log = log_text(&t);
        assert!(log.contains("keys=editor.font_size"), "{log}");
        assert!(t.fs.writes().iter().all(|w| w.path.starts_with(LOG_DIR)));
    }

    #[test]
    fn sf24_dialog_after_a_broken_file_shows_the_defaults() {
        let mut t = app_with(
            Some("schema_version = 1\n[editor]\nfont_size = 999\nnew_file_eol = \"crlf\"\n"),
            true,
        );
        t.h.dispatch(Command::AppSettings, &t.w);
        let Some(DialogRequest::Settings { form, .. }) = t.w.dialogs.borrow().last().cloned()
        else {
            panic!("no dialog");
        };
        assert_eq!(form.editor_size, "11");
        assert_eq!(form.eol, 1);
    }

    #[test]
    fn sf20_missing_data_folder_is_created_before_writing() {
        let mut t = app();
        let mut f = form(&t);
        f.theme = 2;
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
        assert_eq!(t.fs.op_count(ulide_platform::fake::FakeOp::CreateDir), 1);
        assert!(t.fs.exists(&data_dir().join(settings::FILE_NAME)));
        // 2 回目は既にあるので作り直しても失敗にならない
        let mut f = form(&t);
        f.theme = 1;
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
    }

    #[test]
    fn sf21_no_data_dir_is_a_save_failure() {
        let mut t = app_with(None, false);
        let mut f = form(&t);
        f.theme = 2;
        let r = t.h.settings_apply(&t.w, f);
        assert!(matches!(r, SettingsReply::SaveFailed { .. }));
        assert!(t.h.state.shell.theme().is_dark);
        assert!(t.h.state.settings_unsaved);
    }

    #[test]
    fn sf22_probe_has_hashes_and_counts_but_no_strings() {
        let mut t = app();
        let mut f = form(&t);
        f.theme = 2;
        f.shell = "powershell.exe".into();
        f.exclude = "target\nnode_modules".into();
        t.h.settings_apply(&t.w, f);
        let p = t.h.probe_settings().unwrap();
        assert_eq!((p.theme, p.dark, p.applies, p.saves), (2, true, 1, 1));
        assert_eq!(p.exclude_len, 2);
        assert_eq!(p.shell_hash, terminal_flow::fnv1a("powershell.exe"));
        assert_eq!(p.editor_font_hash, terminal_flow::fnv1a("Cascadia Mono"));
        assert_eq!(p.full_invalidations, 1);
        assert!(p.editor_line_h > 0.0);
        assert_eq!(p.notice, "");
        let dump = format!("{p:?}");
        assert!(!dump.contains("powershell") && !dump.contains("node_modules"));
    }

    #[test]
    fn sf25_no_setting_values_in_the_error_log_or_probe() {
        let mut t = app();
        let path = data_dir().join(settings::FILE_NAME);
        t.fs.inject_write_error(path, Some(ErrorKind::PermissionDenied));
        let mut f = form(&t);
        f.shell = "secretsh.exe".into();
        f.exclude = "secretdir".into();
        f.editor_font = "SecretFont".into();
        t.h.settings_apply(&t.w, f);
        let log = log_text(&t);
        assert!(log.contains("settings_save_failed"));
        for needle in ["secretsh", "secretdir", "SecretFont"] {
            assert!(!log.contains(needle), "{needle} in log");
        }
        let dump = format!("{:?}", t.h.probe_settings().unwrap());
        for needle in ["secretsh", "secretdir", "SecretFont"] {
            assert!(!dump.contains(needle), "{needle} in probe");
        }
    }

    #[test]
    fn sf27_git_status_false_is_loaded_and_preserved_across_apply() {
        let mut t = app_with(Some("schema_version = 1\n[git]\nstatus = false\n"), true);
        assert!(!t.h.state.settings.git_status);
        assert_eq!(t.h.state.shell.notice_id(), None);
        assert!(t.fs.writes().is_empty());

        let mut f = form(&t);
        f.editor_size = "16".into();
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
        assert!(!t.h.state.settings.git_status);
        assert_eq!(t.h.state.settings.editor_font.size_pt, 16);
        assert_eq!(t.fs.writes().len(), 1);
        let body = written(&t);
        assert!(body.contains("font_size = 16"), "{body}");
        assert!(body.contains("[git]\nstatus = false\n"), "{body}");
    }

    #[test]
    fn sf28_git_status_false_unchanged_apply_is_noop() {
        let mut t = app_with(Some("schema_version = 1\n[git]\nstatus = false\n"), true);
        assert!(!t.h.state.settings.git_status);

        let f = form(&t);
        assert_eq!(t.h.settings_apply(&t.w, f), SettingsReply::Applied);
        assert!(!t.h.state.settings.git_status);
        assert!(t.fs.writes().is_empty());
        assert_eq!(full_invalidations(&t), 0);
        assert_eq!(t.h.state.settings_stats.applies, 0);
    }

    #[test]
    fn sf29_reset_restores_git_status_to_default_true() {
        let mut t = app_with(Some("schema_version = 1\n[git]\nstatus = false\n"), true);
        assert!(!t.h.state.settings.git_status);

        let r = t.h.settings_reset(&t.w);
        assert_eq!(
            r,
            SettingsReply::Reset {
                form: to_platform(&settings::to_form(&Settings::default())),
                save_failed: None,
            }
        );
        assert!(t.h.state.settings.git_status);
        assert_eq!(t.h.state.settings, Settings::default());
        assert_eq!(t.fs.writes().len(), 1);
        let body = written(&t);
        assert!(!body.contains("[git]"), "{body}");
        assert!(!body.contains("status = false"), "{body}");
    }

    #[test]
    fn sf30_invalid_git_status_shows_w002_and_logs_known_key() {
        let t = app_with(Some("schema_version = 1\n[git]\nstatus = \"no\"\n"), true);
        assert!(t.h.state.settings.git_status);
        assert_eq!(t.h.state.shell.notice_id(), Some("W-002"));
        assert!(
            t.h.state
                .shell
                .notice_text()
                .unwrap()
                .contains("git.status")
        );
        let log = log_text(&t);
        assert!(log.contains("keys=git.status"), "{log}");
        assert!(t.fs.writes().iter().all(|w| w.path.starts_with(LOG_DIR)));
    }
}
