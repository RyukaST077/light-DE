//! エラーログとパニックフック（M-015、data-model §3.3）。

use std::sync::{Arc, OnceLock};

use ulide_core::errlog::{Detail, ErrLog, Frame, Level, Record};
use ulide_platform::ErrorKind;
use ulide_platform::clock::{Clock, UtcClock};
use ulide_platform::fs::Paths;
use ulide_platform_win32::{Win32Fs, Win32Paths, capture_frames};

static ERRLOG: OnceLock<Arc<ErrLog>> = OnceLock::new();

/// プロセスで 1 つのエラーログ（`<data_dir>\logs\error.log`）。
/// 作るのは最初の利用時。ここではファイルもスレッドも作らず、`data_dir` も引かない
/// （フォルダーの解決は最初の記録のとき `ErrLog` が行う：A-002・A-003）。
#[allow(dead_code)] // 呼び出し元は後続のタスク（panic フック等）
pub fn errlog() -> &'static ErrLog {
    shared()
}

/// `errlog()` の共有の持ち手（`AppHandler` が持つ）。
#[cfg_attr(test, allow(dead_code))]
pub fn errlog_arc() -> Arc<ErrLog> {
    shared().clone()
}

fn shared() -> &'static Arc<ErrLog> {
    ERRLOG.get_or_init(|| {
        Arc::new(ErrLog::new(Arc::new(Win32Fs), || {
            Win32Paths.data_dir().map(|d| d.join("logs"))
        }))
    })
}

/// パニックフックを入れる（R-15、A-009・A-026）。`init_process()` の直後に 1 回。
/// 入れるだけで、スレッドもファイルも作らない（ログのスレッドは最初の記録で起動する）。
#[cfg_attr(test, allow(dead_code))]
pub fn install_panic_hook() {
    install_panic_hook_with(shared().clone());
}

/// `install_panic_hook` の本体（試験が一時フォルダーの `ErrLog` を渡せるように分けてある）。
/// パニックの文言・場所は読まない。記録するのは固定のスレッド名とフレーム（モジュール名＋オフセット）だけ。
/// 元のフック（標準エラーへの表示）はそのまま呼ぶ。
pub fn install_panic_hook_with(log: Arc<ErrLog>) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        on_panic(&log);
        prev(info);
    }));
}

fn on_panic(log: &ErrLog) {
    let (name, ui) = {
        let t = std::thread::current();
        match t.name() {
            // ログ自身のパニックでは記録しない（再帰を避ける）。
            Some("ulide-errlog") => return,
            Some("main") => ("thread=main", true),
            Some("ulide-worker-io") => ("thread=ulide-worker-io", false),
            Some("ulide-worker-scan") => ("thread=ulide-worker-scan", false),
            _ => ("thread=other", false),
        }
    };
    let event = if ui { "ui_panic" } else { "worker_panic" };
    let mut r = Record::new(Level::Error, "panic", event, UtcClock.now_unix_ms());
    r.kind = Some(ErrorKind::Internal);
    r.detail = Some(Detail::Text(name));
    r.frames = capture_frames(2, 64)
        .into_iter()
        .map(|f| Frame {
            module: f.module,
            offset: f.offset,
        })
        .collect();
    if ui {
        // UI のパニックはこの後プロセスを終える（abort）ので、その場で書く。
        log.write_sync(r);
    } else {
        log.record(r);
    }
}
