//! 新しいターミナルウィンドウの起動（単位 #20、data-model §2）。std のみ。

use std::path::PathBuf;

use crate::PlatformError;

/// 専用ウィンドウとして起動するときの引数名（起動する側と受け取る側で共有する）。
pub const TERMINAL_WINDOW_ARG: &str = "--terminal-window";

/// 自分自身をターミナル専用のウィンドウとして起動する。
pub trait WindowLauncher: Send + Sync {
    /// 待たずに戻る。結果は別のスレッドから 1 回だけ `done` へ。
    fn open_terminal_window(
        &self,
        cwd: PathBuf,
        done: Box<dyn FnOnce(Result<(), PlatformError>) + Send>,
    );
}
