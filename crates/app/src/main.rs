#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

mod controller;
mod diag;
mod exit_flow;
mod external_flow;
#[allow(dead_code)]
mod file_flow;
#[allow(dead_code)]
mod find_flow;
mod goto_flow;
mod recovery_flow;
mod settings_flow;
mod terminal_flow;
mod tree_ops;
mod watch_flow;
#[allow(dead_code)]
mod workers;
mod workspace_flow;

use std::path::PathBuf;
use std::sync::Arc;

use controller::AppHandler;
use ulide_platform::ui::Display;
use ulide_platform_win32::{
    Win32Clock, Win32Display, Win32Fs, Win32FsWatch, Win32Paths, Win32Pty, Win32Recycle,
    Win32Window, fatal_message_box, init_process, perf_theme_override,
};
use ulide_ui::{ThemeSetting, messages, resolve_theme};

fn main() {
    init_process();
    diag::install_panic_hook();
    // 設定（settings.toml）を読む。無ければ既定値（書き込みはしない）
    let (loaded, load_us) = settings_flow::load_startup(&Win32Fs, &Win32Paths, &Win32Display);
    // 測定用：`ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_THEME=light|dark` で起動時のテーマを決める（A-014）。
    // 無ければ設定のテーマ（既定は System＝OS に従う）。
    let setting = perf_theme_override()
        .map(|dark| {
            if dark {
                ThemeSetting::Dark
            } else {
                ThemeSetting::Light
            }
        })
        .or_else(|| Some(settings_flow::theme_setting(loaded.settings.theme)));
    let theme = resolve_theme(setting, || Win32Display.apps_use_light_theme());
    let fonts = settings_flow::font_config(&loaded.settings);
    // 測定用：`ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_OPEN` を読む（M-54）。開くのは最初の描画の後で、
    // controller が行う。通常の起動では環境変数を 1 つ引くだけ（新しい処理を足さない）。
    let perf_open = std::env::var_os("ULIDE_PERF_READY")
        .and_then(|_| std::env::var_os("ULIDE_PERF_OPEN"))
        .map(PathBuf::from);
    // 単位 #8：同じく `ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_WORKSPACE` を読む（M-54）。
    let perf_workspace = std::env::var_os("ULIDE_PERF_READY")
        .and_then(|_| std::env::var_os("ULIDE_PERF_WORKSPACE"))
        .map(PathBuf::from);
    let perf = std::env::var_os("ULIDE_PERF_READY").is_some();
    let excludes = if perf {
        std::env::var("ULIDE_PERF_EXCLUDES")
            .unwrap_or_default()
            .split(';')
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    // ターミナルの疑似コンソール（単位 #12）。作るだけでスレッドは開くまで作らない
    let pty = Arc::new(Win32Pty::new());
    let handler = AppHandler::new(
        theme,
        Arc::new(Win32Fs),
        Arc::new(Win32Paths),
        Arc::new(Win32Recycle::new()),
    )
    .with_settings(loaded, load_us)
    .with_display(Arc::new(Win32Display))
    .with_clock(Arc::new(Win32Clock))
    .with_pty(pty.clone())
    .with_perf_open(perf_open)
    .with_perf_workspace(perf_workspace)
    .with_perf_excludes(excludes);
    let watch_off = perf && std::env::var_os("ULIDE_PERF_WATCH_OFF").is_some_and(|v| v == "1");
    let watch_fail = perf && std::env::var_os("ULIDE_PERF_WATCH_FAIL").is_some_and(|v| v == "1");
    let handler = if watch_off {
        handler
    } else if watch_fail {
        handler.with_watch_factory(Box::new(|_, _| Box::new(watch_flow::UnavailableWatch)))
    } else {
        handler.with_watch_factory(Box::new(|sink, filter| {
            Box::new(Win32FsWatch::new(sink, filter))
        }))
    };
    let mut win = match Win32Window::create(Box::new(handler), theme.is_dark, &fonts) {
        Ok(w) => w,
        Err(e) => {
            fatal_message_box(&messages::e901(&e.to_string()));
            std::process::exit(1);
        }
    };
    // タイトルは最初の `resized`（show_and_first_paint が描画前に呼ぶ）で AppHandler が設定する。
    win.show_and_first_paint();
    let code = win.run_message_loop();
    // 実行中のターミナルがあれば終わるのを待つ（`close` は後のタスク。最大 3.5 秒：A-006）
    pty.wait_active(3_500);
    std::process::exit(code);
}
