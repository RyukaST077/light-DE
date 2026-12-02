#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

mod controller;
#[allow(dead_code)]
mod file_flow;
#[allow(dead_code)]
mod find_flow;
mod tree_ops;
#[allow(dead_code)]
mod workers;
mod workspace_flow;

use std::path::PathBuf;
use std::sync::Arc;

use controller::AppHandler;
use ulide_platform::ui::Display;
use ulide_platform_win32::{
    Win32Display, Win32Fs, Win32Paths, Win32Recycle, Win32Window, fatal_message_box, init_process,
    perf_theme_override,
};
use ulide_ui::{ThemeSetting, messages, resolve_theme};

fn main() {
    init_process();
    // 測定用：`ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_THEME=light|dark` で起動時のテーマを決める（A-014）。
    // 通常の起動では従来どおり OS の設定（System）に従う。
    let setting = perf_theme_override().map(|dark| {
        if dark {
            ThemeSetting::Dark
        } else {
            ThemeSetting::Light
        }
    });
    let theme = resolve_theme(setting, || Win32Display.apps_use_light_theme());
    // 測定用：`ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_OPEN` を読む（M-54）。開くのは最初の描画の後で、
    // controller が行う。通常の起動では環境変数を 1 つ引くだけ（新しい処理を足さない）。
    let perf_open = std::env::var_os("ULIDE_PERF_READY")
        .and_then(|_| std::env::var_os("ULIDE_PERF_OPEN"))
        .map(PathBuf::from);
    // 単位 #8：同じく `ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_WORKSPACE` を読む（M-54）。
    let perf_workspace = std::env::var_os("ULIDE_PERF_READY")
        .and_then(|_| std::env::var_os("ULIDE_PERF_WORKSPACE"))
        .map(PathBuf::from);
    let handler = AppHandler::new(
        theme,
        Arc::new(Win32Fs),
        Arc::new(Win32Paths),
        Arc::new(Win32Recycle::new()),
    )
    .with_perf_open(perf_open)
    .with_perf_workspace(perf_workspace);
    let mut win = match Win32Window::create(Box::new(handler), theme.is_dark) {
        Ok(w) => w,
        Err(e) => {
            fatal_message_box(&messages::e901(&e.to_string()));
            std::process::exit(1);
        }
    };
    // タイトルは最初の `resized`（show_and_first_paint が描画前に呼ぶ）で AppHandler が設定する。
    win.show_and_first_paint();
    let code = win.run_message_loop();
    std::process::exit(code);
}
