//! エラーログの実ファイル試験（AC-014、BRL-008、FR-026・028）。
//!
//! 一時フォルダの `Win32Fs`（名前付きミューテックス・ローテーション込み）と `ErrLog` を使い、
//! (1) 2 世代が上限に収まり最後の記録が `error.log` の最後の行になる、
//! (2) 2,048 バイトを超える記録は切り詰めて ` truncated=1` が付く、
//! (3) 2 つの `ErrLog`（2 つのウィンドウの模擬）が別スレッドで書いても行が混ざらない、を確かめる。
//! 実際の `%LOCALAPPDATA%` には触れない。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use ulide_core::errlog::{ErrLog, Frame, GEN_LIMIT, Level, RECORD_LIMIT, Record, format_record};
use ulide_platform::ErrorKind;
use ulide_platform::fs::FsOps;
use ulide_platform_win32::Win32Fs;

const T0: u64 = 1_795_742_625_678; // 2026-11-27T01:23:45.678Z
const FLUSH: Duration = Duration::from_secs(60);

/// 一時フォルダ（Drop で消す）。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "ulide-errlog-test-{}-{tag}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("create temp dir");
        TempDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn new_log(dir: &Path) -> ErrLog {
    let fs: Arc<dyn FsOps> = Arc::new(Win32Fs);
    let d = dir.to_path_buf();
    ErrLog::new(fs, move || Some(d.clone()))
}

fn rec(path: String) -> Record {
    let mut r = Record::new(Level::Error, "fileio", "save_failed", T0);
    r.kind = Some(ErrorKind::PermissionDenied);
    r.code = Some(0x8007_0005);
    r.path = Some(PathBuf::from(path));
    r
}

/// 整形後がちょうど 200 バイトの記録（`i` ごとに `path` が違うので重複抑止されない）。
fn padded(i: usize) -> Record {
    let mut r = rec(format!(r"C:\w\{i:05}-"));
    let base = format_record(&r).len();
    r.path = Some(PathBuf::from(format!(
        r"C:\w\{i:05}-{}",
        "x".repeat(200 - base)
    )));
    r
}

#[test]
fn rotation_keeps_two_generations_within_limits_and_last_record_is_last_line() {
    let dir = TempDir::new("rot");
    let log = new_log(dir.path());
    assert_eq!(format_record(&padded(0)).len(), 200);
    for i in 0..6_000 {
        log.record(padded(i));
    }
    log.flush(FLUSH);
    let s = log.stats();
    assert_eq!(
        (s.records, s.written, s.dropped, s.suppressed),
        (6_000, 6_000, 0, 0)
    );

    let a = std::fs::read(dir.path().join("error.log")).expect("error.log");
    let b = std::fs::read(dir.path().join("error.1.log")).expect("error.1.log");
    assert!(a.len() as u64 <= GEN_LIMIT, "error.log = {}", a.len());
    assert!(b.len() as u64 <= GEN_LIMIT, "error.1.log = {}", b.len());
    assert!(
        a.len() + b.len() <= 1_000_000,
        "total = {}",
        a.len() + b.len()
    );
    // 古い世代が捨てられている（6,000 × 200 = 1,200,000 バイト書いたので全部は残らない）
    assert!(a.len() + b.len() < 1_200_000);

    // 最後の記録は error.log の最後の行
    let last = format_record(&padded(5_999));
    assert!(
        a.ends_with(&last),
        "last record is not the last line of error.log"
    );
    // 行は壊れていない（どの行も 200 バイト、LF 終わり）
    for chunk in [&a, &b] {
        assert_eq!(chunk.len() % 200, 0);
        assert!(
            chunk
                .chunks(200)
                .all(|l| l.ends_with(b"\n") && l.starts_with(b"2026-"))
        );
    }
}

#[test]
fn oversized_record_is_truncated_with_marker() {
    let dir = TempDir::new("trunc");
    let log = new_log(dir.path());
    let mut r = rec("p".repeat(1_500));
    r.frames = (0..64)
        .map(|i| Frame {
            module: "ulide.exe".into(),
            offset: 0x1a2b3c + i,
        })
        .collect();
    log.record(r.clone());
    log.flush(FLUSH);
    assert_eq!(log.stats().written, 1);

    let bytes = std::fs::read(dir.path().join("error.log")).expect("error.log");
    assert!(bytes.len() <= RECORD_LIMIT, "{} bytes", bytes.len());
    assert_eq!(bytes, format_record(&r));
    let text = String::from_utf8(bytes).expect("utf8");
    assert!(text.ends_with(" truncated=1\n"), "{text:?}");
    assert_eq!(text.matches('\n').count(), text.lines().count());
    assert!(text.starts_with("2026-11-27T01:23:45.678Z ERROR [fileio] save_failed"));
}

#[test]
fn two_loggers_on_two_threads_do_not_interleave_lines() {
    let dir = TempDir::new("two");
    let a = Arc::new(new_log(dir.path()));
    let b = Arc::new(new_log(dir.path()));
    let mut hs = Vec::new();
    for (tag, log) in [("a", a.clone()), ("b", b.clone())] {
        hs.push(std::thread::spawn(move || {
            for i in 0..1_000 {
                log.record(rec(format!(r"C:\{tag}\{i:04}.rs")));
            }
            log.flush(FLUSH);
        }));
    }
    for h in hs {
        h.join().expect("writer thread");
    }
    for log in [&a, &b] {
        let s = log.stats();
        assert_eq!((s.records, s.written, s.dropped), (1_000, 1_000, 0));
    }

    let file = std::fs::read(dir.path().join("error.log")).expect("error.log");
    assert!(file.len() as u64 <= GEN_LIMIT, "no rotation expected");
    assert!(!dir.path().join("error.1.log").exists());
    let text = String::from_utf8(file).expect("utf8");
    assert!(text.ends_with('\n'));
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2_000);
    // どの行も、記録した 2,000 件のどれかと完全に一致する（途中で切れたり混ざったりしていない）
    let expected: HashSet<String> = ["a", "b"]
        .iter()
        .flat_map(|tag| {
            (0..1_000).map(move |i| {
                let r = rec(format!(r"C:\{tag}\{i:04}.rs"));
                String::from_utf8(format_record(&r))
                    .expect("utf8")
                    .trim_end_matches('\n')
                    .to_string()
            })
        })
        .collect();
    assert_eq!(expected.len(), 2_000);
    let got: HashSet<&str> = lines.iter().copied().collect();
    assert_eq!(got.len(), 2_000, "duplicate or lost lines");
    for l in &lines {
        assert!(expected.contains(*l), "corrupt line: {l:?}");
    }
}
