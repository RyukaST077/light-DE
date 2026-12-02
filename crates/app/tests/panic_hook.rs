//! LG06：ワーカーのパニックがエラーログに「スレッド名とフレーム」だけで残ること（R-15、A-009・A-026）。
//!
//! `ulide` はバイナリのクレートなので、フックの本体（`src/diag.rs`）をこのファイルへ取り込んで使う。
//! フックは process 全体の設定なので、このファイルには試験を 1 つだけ置く（1 テスト 1 プロセス）。
//! 一時フォルダーの `Win32Fs` と `ErrLog` を使い、実際の `%LOCALAPPDATA%` には触れない。

#[allow(dead_code)]
#[path = "../src/diag.rs"]
mod diag;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ulide_core::errlog::ErrLog;
use ulide_platform::fs::FsOps;
use ulide_platform_win32::Win32Fs;

const MARKER: &str = "SECRET-MARKER-7f3a9c-do-not-log";

#[test]
fn lg06_worker_panic_is_logged_without_message_or_location() {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("ulide-panic-hook-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let fs: Arc<dyn FsOps> = Arc::new(Win32Fs);
    let d = dir.clone();
    let log = Arc::new(ErrLog::new(fs, move || Some(d.clone())));
    diag::install_panic_hook_with(Arc::clone(&log));

    let h = std::thread::Builder::new()
        .name("ulide-worker-io".into())
        .spawn(|| {
            let secret = String::from(MARKER);
            panic!("boom {secret}");
        })
        .expect("spawn");
    assert!(h.join().is_err(), "ワーカーはパニックで終わる");
    log.flush(Duration::from_secs(5));

    let text = std::fs::read_to_string(dir.join("error.log")).expect("error.log");
    let _ = std::fs::remove_dir_all(&dir);

    let head: Vec<&str> = text
        .lines()
        .filter(|l| !l.starts_with(' ') && !l.is_empty())
        .collect();
    assert_eq!(head.len(), 1, "記録は 1 行だけ: {text}");
    assert!(
        head[0]
            .contains("ERROR [panic] worker_panic kind=Internal detail=\"thread=ulide-worker-io\""),
        "{}",
        head[0]
    );
    assert!(
        text.lines()
            .any(|l| l.starts_with("  #0 ") && l.contains("+0x")),
        "フレームの行がある: {text}"
    );
    assert!(!text.contains(MARKER), "パニックの文言が無い: {text}");
    assert!(!text.contains("boom"), "{text}");
    assert!(!text.contains("panic_hook.rs"), "場所が無い: {text}");
}
