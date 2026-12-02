//! エラーログ（M-015、BRL-008、TBL-004、R-14）。
//!
//! - `Detail` は `&'static str` と数値だけ。任意の文字列（ファイルの内容・パニックの文言）を入れられない型。
//! - `ErrLog::new` は待ち行列を作るだけ。スレッド `ulide-errlog`（64 KiB）は最初の `record` で作る。
//!   待ち行列は `Mutex<VecDeque>` と `park`／`unpark`（`mpsc` のチャネルの型ごとの展開を exe に足さない：SC-015）。
//! - 書けないときは何もしない（`dropped` に数えるだけ。ログの失敗をさらにログ・通知しない）。

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ulide_platform::ErrorKind;
use ulide_platform::clock::iso8601_utc;
use ulide_platform::fs::FsOps;
use ulide_platform::ui::ErrlogProbe;

/// 1 世代の上限（バイト）。`size + len > GEN_LIMIT` でローテーション。
pub const GEN_LIMIT: u64 = 500_000;
/// 1 記録（フレームを含む）の上限（バイト）。
pub const RECORD_LIMIT: usize = 2_048;
/// `path` の上限（バイト、末尾の `…` を含む）。
pub const PATH_LIMIT: usize = 1_024;
/// `detail` の上限（バイト）。
const DETAIL_LIMIT: usize = 256;
/// フレームの上限（個）。
const FRAME_LIMIT: usize = 64;
/// 同じ記録を抑止する時間。
pub const DEDUP_WINDOW: Duration = Duration::from_secs(60);
/// 抑止の表の大きさ（古い順に忘れる）。
pub const DEDUP_CAP: usize = 256;
/// 複数プロセスで書くための名前付きミューテックス。
pub const MUTEX_NAME: &str = "Local\\UltraLightIDE.ErrorLog";
/// ミューテックスを待つ時間（ms）。
const WAIT_MS: u32 = 200;
/// ログ専用スレッドのスタック。
const STACK_BYTES: usize = 64 * 1024;
const TRUNCATED: &str = " truncated=1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
}

/// 補足。固定文言か数値だけ（利用者の入力・ファイルの内容を入れられない）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detail {
    Text(&'static str),
    Kv(&'static str, u64),
    /// `keys=a,b`（設定のキー名など、固定の名前だけ）
    Keys(Vec<&'static str>),
}

/// バックトレースの 1 フレーム。`module` は OS が返すファイル名だけ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub module: String,
    pub offset: u64,
}

/// 1 件の記録。内容（ファイル・編集・検索語）を持てない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub level: Level,
    pub module: &'static str,
    pub event: &'static str,
    pub kind: Option<ErrorKind>,
    pub code: Option<u32>,
    pub path: Option<PathBuf>,
    pub detail: Option<Detail>,
    pub frames: Vec<Frame>,
    /// 発生時刻（unix ms）
    pub at_ms: u64,
}

impl Record {
    pub fn new(level: Level, module: &'static str, event: &'static str, at_ms: u64) -> Record {
        Record {
            level,
            module,
            event,
            kind: None,
            code: None,
            path: None,
            detail: None,
            frames: Vec::new(),
            at_ms,
        }
    }
}

/// `"`・LF・CR をエスケープして `out` へ。`budget` バイトを超える文字は入れず、入れられなかったら false。
fn push_escaped(out: &mut String, s: &str, budget: usize) -> bool {
    let start = out.len();
    for c in s.chars() {
        let add = match c {
            '"' | '\n' | '\r' => 2,
            _ => c.len_utf8(),
        };
        if out.len() - start + add > budget {
            return false;
        }
        match c {
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    true
}

fn push_path(out: &mut String, p: &Path) {
    let s = p.to_string_lossy();
    out.push_str(" path=\"");
    let mark = out.len();
    if !push_escaped(out, &s, PATH_LIMIT) {
        out.truncate(mark);
        // 末尾の `…`（3 バイト）の分を空けて切る
        push_escaped(out, &s, PATH_LIMIT - '…'.len_utf8());
        out.push('…');
    }
    out.push('"');
}

fn push_detail(out: &mut String, d: &Detail) {
    let mut text = String::new();
    match d {
        Detail::Text(s) => text.push_str(s),
        Detail::Kv(k, v) => {
            text.push_str(k);
            text.push('=');
            text.push_str(&v.to_string());
        }
        Detail::Keys(keys) => {
            text.push_str("keys=");
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    text.push(',');
                }
                text.push_str(k);
            }
        }
    }
    out.push_str(" detail=\"");
    push_escaped(out, &text, DETAIL_LIMIT);
    out.push('"');
}

/// 1 記録を行（と後続のフレーム行）にする。LF、2,048 バイト以内（超えたら ` truncated=1`）。
pub fn format_record(r: &Record) -> Vec<u8> {
    let mut main = String::with_capacity(160);
    main.push_str(&iso8601_utc(r.at_ms));
    main.push(' ');
    main.push_str(match r.level {
        Level::Error => "ERROR",
        Level::Warn => "WARN",
    });
    main.push_str(" [");
    main.push_str(r.module);
    main.push_str("] ");
    main.push_str(r.event);
    if let Some(k) = r.kind {
        main.push_str(" kind=");
        main.push_str(k.name());
    }
    if let Some(c) = r.code {
        main.push_str(&format!(" code=0x{c:08X}"));
    }
    if let Some(p) = &r.path {
        push_path(&mut main, p);
    }
    if let Some(d) = &r.detail {
        push_detail(&mut main, d);
    }
    let mut body = main;
    let mut line_starts = vec![0usize];
    for (i, f) in r.frames.iter().take(FRAME_LIMIT).enumerate() {
        body.push('\n');
        line_starts.push(body.len());
        body.push_str(&format!("  #{i} "));
        // 行を増やせないように制御文字は `?` にする
        body.extend(
            f.module
                .chars()
                .map(|c| if c.is_control() { '?' } else { c }),
        );
        body.push_str(&format!("+0x{:x}", f.offset));
    }
    if body.len() + 1 > RECORD_LIMIT {
        // 後ろのフレーム行から落とし、` truncated=1` を付けても収まるまで
        let room = RECORD_LIMIT - TRUNCATED.len() - 1;
        let mut cut = *line_starts.last().unwrap_or(&0);
        while body.len() > room && line_starts.len() > 1 {
            body.truncate(cut.saturating_sub(1));
            line_starts.pop();
            cut = *line_starts.last().unwrap_or(&0);
        }
        while body.len() > room {
            body.pop();
        }
        body.push_str(TRUNCATED);
    }
    body.push('\n');
    body.into_bytes()
}

type DedupKey = (
    &'static str,
    &'static str,
    Option<ErrorKind>,
    Option<PathBuf>,
);

/// 重複の抑止（`module`・`event`・`kind`・`path` が 1 分以内に同じなら捨てる）。表は 256 件、古い順に忘れる。
#[derive(Default)]
pub struct Dedup {
    ring: VecDeque<(DedupKey, Instant)>,
}

impl Dedup {
    pub fn new() -> Dedup {
        Dedup::default()
    }

    pub fn len(&self) -> usize {
        self.ring.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    /// 書いてよければ true（記録した時刻を覚える）。抑止した記録は時刻を更新しない。
    pub fn admit(&mut self, r: &Record, now: Instant) -> bool {
        let key: DedupKey = (r.module, r.event, r.kind, r.path.clone());
        if let Some(i) = self.ring.iter().position(|(k, _)| *k == key) {
            if now.saturating_duration_since(self.ring[i].1) < DEDUP_WINDOW {
                return false;
            }
            self.ring.remove(i);
        }
        self.ring.push_back((key, now));
        if self.ring.len() > DEDUP_CAP {
            self.ring.pop_front();
        }
        true
    }
}

/// p95 を出すために残す直近の回数。
const RECENT: usize = 64;

struct Recent([AtomicU32; RECENT]);

impl Default for Recent {
    fn default() -> Self {
        Recent(std::array::from_fn(|_| AtomicU32::new(0)))
    }
}

/// 値の p95（最も近い順位）。空なら 0。
fn p95(mut v: Vec<u32>) -> u32 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    let rank = (v.len() * 95).div_ceil(100).max(1);
    v[rank - 1]
}

#[derive(Default)]
struct Stats {
    records: AtomicU64,
    written: AtomicU64,
    dropped: AtomicU64,
    suppressed: AtomicU64,
    record_us_max: AtomicU32,
    /// 直近 `RECENT` 回の `record` の時間（µs）。p95 用（SC-014）
    record_us_recent: Recent,
    /// `record` の回数（`record_us_recent` の次の位置）
    record_n: AtomicU64,
    write_us_max: AtomicU64,
    /// 最後の書き込みの時間（µs。SC-014 の中央値を 1 件ずつ測る）
    write_us_last: AtomicU64,
    /// 待ち行列へ入れた数／スレッドが処理し終えた数（`flush` 用）
    sent: AtomicU64,
    done: AtomicU64,
    /// スレッドが動いている
    alive: std::sync::atomic::AtomicBool,
}

struct Inner {
    fs: Arc<dyn FsOps>,
    dir: Box<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    stats: Stats,
    queue: Mutex<Queue>,
}

/// 書き込み待ちの記録。`closed` でスレッドが終わる（`ErrLog` の `Drop`）。
#[derive(Default)]
struct Queue {
    items: VecDeque<Record>,
    closed: bool,
}

/// スレッドの状態（`record` の側だけが触る）。
enum Chan {
    /// まだ作っていない
    NotStarted,
    /// 動いている（起こす相手）
    Running(std::thread::Thread),
    /// 作れなかった
    Failed,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct ErrLog {
    inner: Arc<Inner>,
    chan: Mutex<Chan>,
    dedup: Mutex<Dedup>,
}

impl Inner {
    /// 1 記録を書く。すべての失敗を捨てる（数えるだけ）。
    fn write_one(&self, r: &Record) {
        let Some(dir) = (self.dir)() else {
            self.stats.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let line = format_record(r);
        let len = line.len() as u64;
        let log = dir.join("error.log");
        let rotated = dir.join("error.1.log");
        let t = Instant::now();
        let res = self.fs.append_locked(
            &log,
            &|size| size.saturating_add(len) > GEN_LIMIT,
            &rotated,
            &line,
            MUTEX_NAME,
            WAIT_MS,
        );
        let us = t.elapsed().as_micros().min(u64::MAX as u128) as u64;
        self.stats.write_us_max.fetch_max(us, Ordering::Relaxed);
        self.stats.write_us_last.store(us, Ordering::Relaxed);
        match res {
            Ok(()) => self.stats.written.fetch_add(1, Ordering::Relaxed),
            Err(_) => self.stats.dropped.fetch_add(1, Ordering::Relaxed),
        };
    }

    fn run(&self) {
        loop {
            let next = {
                let mut q = lock(&self.queue);
                match q.items.pop_front() {
                    Some(r) => Some(r),
                    None if q.closed => return,
                    None => None,
                }
            };
            match next {
                Some(rec) => {
                    self.write_one(&rec);
                    self.stats.done.fetch_add(1, Ordering::Relaxed);
                }
                // `unpark` が先に来ていればすぐ戻る（取りこぼさない）
                None => std::thread::park(),
            }
        }
    }
}

impl Drop for ErrLog {
    /// スレッドを終わらせる（残りを書いてから。待たない）。
    fn drop(&mut self) {
        lock(&self.inner.queue).closed = true;
        if let Chan::Running(t) = &*lock(&self.chan) {
            t.unpark();
        }
    }
}

impl ErrLog {
    /// スレッドも `dir` の呼び出しも無い（待ち行列を作るだけ）。`dir` は `error.log` を置くフォルダ。
    pub fn new(
        fs: Arc<dyn FsOps>,
        dir: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
    ) -> ErrLog {
        ErrLog {
            inner: Arc::new(Inner {
                fs,
                dir: Box::new(dir),
                stats: Stats::default(),
                queue: Mutex::new(Queue::default()),
            }),
            chan: Mutex::new(Chan::NotStarted),
            dedup: Mutex::new(Dedup::new()),
        }
    }

    /// 重複を抑止して送る（ブロックしない）。最初の 1 件でスレッドを作る。
    pub fn record(&self, r: Record) {
        let t = Instant::now();
        let s = &self.inner.stats;
        s.records.fetch_add(1, Ordering::Relaxed);
        if lock(&self.dedup).admit(&r, t) {
            self.send(r);
        } else {
            s.suppressed.fetch_add(1, Ordering::Relaxed);
        }
        let us = t.elapsed().as_micros().min(u32::MAX as u128) as u32;
        s.record_us_max.fetch_max(us, Ordering::Relaxed);
        let i = s.record_n.fetch_add(1, Ordering::Relaxed) as usize % RECENT;
        s.record_us_recent.0[i].store(us, Ordering::Relaxed);
    }

    fn send(&self, r: Record) {
        let s = &self.inner.stats;
        let mut ch = lock(&self.chan);
        if matches!(*ch, Chan::NotStarted) {
            let inner = Arc::clone(&self.inner);
            s.alive.store(true, Ordering::Release);
            let spawned = std::thread::Builder::new()
                .name("ulide-errlog".into())
                .stack_size(STACK_BYTES)
                .spawn(move || {
                    let res = catch_unwind(AssertUnwindSafe(|| inner.run()));
                    inner.stats.alive.store(false, Ordering::Release);
                    if res.is_err() {
                        // 処理中・待ちの記録は捨てる。以降の `record` も捨てる（IDE は続く）
                        let lost = inner
                            .stats
                            .sent
                            .load(Ordering::Relaxed)
                            .saturating_sub(inner.stats.done.load(Ordering::Relaxed));
                        inner.stats.dropped.fetch_add(lost, Ordering::Relaxed);
                    }
                });
            *ch = match spawned {
                Ok(h) => Chan::Running(h.thread().clone()),
                Err(_) => {
                    s.alive.store(false, Ordering::Release);
                    Chan::Failed
                }
            };
        }
        let sent = match &*ch {
            Chan::Running(t) if s.alive.load(Ordering::Acquire) => {
                // 数えてから入れる（スレッドが先に処理し終えても done が sent を超えない）
                s.sent.fetch_add(1, Ordering::Relaxed);
                lock(&self.inner.queue).items.push_back(r);
                t.unpark();
                true
            }
            _ => false,
        };
        if !sent {
            s.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 呼んだスレッドで書く（UI のパニックフック用。重複抑止も待ち行列も使わない）。
    pub fn write_sync(&self, r: Record) {
        self.inner.stats.records.fetch_add(1, Ordering::Relaxed);
        self.inner.write_one(&r);
    }

    /// 待ち行列に残った記録を `timeout` まで待って書き切る（スレッドが無い・死んでいれば直ちに戻る）。
    pub fn flush(&self, timeout: Duration) {
        let s = &self.inner.stats;
        let end = Instant::now() + timeout;
        while s.done.load(Ordering::Relaxed) < s.sent.load(Ordering::Relaxed)
            && s.alive.load(Ordering::Acquire)
            && Instant::now() < end
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn stats(&self) -> ErrlogProbe {
        let s = &self.inner.stats;
        ErrlogProbe {
            thread: s.alive.load(Ordering::Acquire),
            records: s.records.load(Ordering::Relaxed),
            written: s.written.load(Ordering::Relaxed),
            dropped: s.dropped.load(Ordering::Relaxed),
            suppressed: s.suppressed.load(Ordering::Relaxed),
            record_us_max: s.record_us_max.load(Ordering::Relaxed),
            record_us_p95: {
                let n = (s.record_n.load(Ordering::Relaxed) as usize).min(RECENT);
                p95(s.record_us_recent.0[..n]
                    .iter()
                    .map(|a| a.load(Ordering::Relaxed))
                    .collect())
            },
            write_ms_max: s.write_us_max.load(Ordering::Relaxed) as f32 / 1000.0,
            write_ms_last: s.write_us_last.load(Ordering::Relaxed) as f32 / 1000.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_platform::fake::{FailOp, FakeFs};

    const T0: u64 = 1_795_742_625_678; // 2026-11-27T01:23:45.678Z

    #[test]
    fn p95_is_the_nearest_rank_and_ignores_one_outlier_in_twenty() {
        assert_eq!(p95(Vec::new()), 0);
        assert_eq!(p95(vec![7]), 7);
        // 20 個：順位 19 → 最大の 1 個（スレッドを作った最初の依頼など）は入らない
        let mut v: Vec<u32> = (1..=19).collect();
        v.push(900);
        assert_eq!(p95(v), 19);
        // 100 個：順位 95
        assert_eq!(p95((1..=100).rev().collect()), 95);
    }

    fn logs() -> PathBuf {
        PathBuf::from(r"C:\d\UltraLightIDE\logs")
    }
    fn error_log() -> PathBuf {
        logs().join("error.log")
    }
    fn error_1_log() -> PathBuf {
        logs().join("error.1.log")
    }
    fn new_log(fs: &Arc<FakeFs>) -> ErrLog {
        ErrLog::new(fs.clone(), || Some(logs()))
    }
    fn rec(path: Option<&str>) -> Record {
        Record {
            level: Level::Error,
            module: "fileio",
            event: "save_failed",
            kind: Some(ErrorKind::PermissionDenied),
            code: Some(0x8007_0005),
            path: path.map(PathBuf::from),
            detail: None,
            frames: Vec::new(),
            at_ms: T0,
        }
    }
    fn text(r: &Record) -> String {
        String::from_utf8(format_record(r)).unwrap()
    }
    fn frames(n: usize) -> Vec<Frame> {
        (0..n)
            .map(|i| Frame {
                module: "ulide.exe".into(),
                offset: 0x1a2b3c + i as u64,
            })
            .collect()
    }
    fn flush(l: &ErrLog) {
        l.flush(Duration::from_secs(5));
    }

    #[test]
    fn el01_line_matches_tbl004_example() {
        let r = rec(Some(r"C:\work\a.rs"));
        assert_eq!(
            text(&r),
            "2026-11-27T01:23:45.678Z ERROR [fileio] save_failed kind=PermissionDenied code=0x80070005 path=\"C:\\work\\a.rs\"\n"
        );
        let mut w = Record::new(Level::Warn, "settings", "settings_invalid", T0);
        w.kind = Some(ErrorKind::Format);
        assert_eq!(
            text(&w),
            "2026-11-27T01:23:45.678Z WARN [settings] settings_invalid kind=Format\n"
        );
    }

    #[test]
    fn el02_kv_and_keys_detail() {
        let mut r = Record::new(Level::Warn, "settings", "settings_invalid", T0);
        r.kind = Some(ErrorKind::Format);
        r.detail = Some(Detail::Kv("keys", 3));
        assert!(text(&r).ends_with(" kind=Format detail=\"keys=3\"\n"));
        r.detail = Some(Detail::Keys(vec!["editor.font_size", "tab_width"]));
        assert!(text(&r).ends_with(" detail=\"keys=editor.font_size,tab_width\"\n"));
    }

    #[test]
    fn el03_text_detail_and_frames() {
        let mut r = Record::new(Level::Error, "panic", "worker_panic", T0);
        r.kind = Some(ErrorKind::Internal);
        r.detail = Some(Detail::Text("thread=ulide-worker-io"));
        r.frames = vec![
            Frame {
                module: "ulide.exe".into(),
                offset: 0x1a2b3c,
            },
            Frame {
                module: "ulide.exe".into(),
                offset: 0xf00aa,
            },
        ];
        assert_eq!(
            text(&r),
            "2026-11-27T01:23:45.678Z ERROR [panic] worker_panic kind=Internal detail=\"thread=ulide-worker-io\"\n  #0 ulide.exe+0x1a2b3c\n  #1 ulide.exe+0xf00aa\n"
        );
    }

    #[test]
    fn el04_path_is_escaped() {
        let r = rec(Some("C:\\a\"b\nc.rs"));
        let t = text(&r);
        assert!(t.contains(r#" path="C:\a\"b\nc.rs""#), "{t}");
        assert_eq!(t.matches('\n').count(), 1);
    }

    #[test]
    fn el05_long_path_is_cut_at_char_boundary() {
        let long = "あ".repeat(500); // 1,500 バイト
        let t = text(&rec(Some(&long)));
        let start = t.find(" path=\"").unwrap() + 7;
        let end = t.rfind('"').unwrap();
        let p = &t[start..end];
        assert!(p.len() <= PATH_LIMIT, "{}", p.len());
        assert!(p.ends_with('…'));
        assert!(p.starts_with('あ'));
        // ASCII でも同じ
        let t = text(&rec(Some(&"a".repeat(1_500))));
        let p = &t[t.find(" path=\"").unwrap() + 7..t.rfind('"').unwrap()];
        assert_eq!(p.len(), PATH_LIMIT);
        assert!(p.ends_with('…'));
        // ちょうど 1,024 バイトは切らない
        let t = text(&rec(Some(&"a".repeat(PATH_LIMIT))));
        assert!(!t.contains('…'));
    }

    #[test]
    fn el06_record_is_truncated_to_2048() {
        let mut r = rec(Some(&"p".repeat(1_500)));
        r.detail = Some(Detail::Text("thread=ulide-worker-io"));
        r.frames = frames(64);
        let b = format_record(&r);
        assert!(b.len() <= RECORD_LIMIT, "{}", b.len());
        let t = String::from_utf8(b).unwrap();
        assert!(t.ends_with(" truncated=1\n"));
        assert_eq!(t.matches('\n').count(), t.lines().count());
        // 切り詰めない記録に印は付かない
        assert!(!text(&rec(Some(r"C:\a.rs"))).contains("truncated"));
    }

    #[test]
    fn el07_frames_are_limited_to_64() {
        let mut r = Record::new(Level::Error, "panic", "ui_panic", T0);
        r.frames = vec![
            Frame {
                module: "m".into(),
                offset: 1
            };
            80
        ];
        let t = text(&r);
        assert_eq!(t.lines().count(), 1 + 64);
        assert!(t.contains("  #63 m+0x1\n"));
        assert!(!t.contains("  #64 "));
    }

    #[test]
    fn el08_detail_cannot_hold_a_string() {
        // 各バリアントが `&'static str`・数値・静的な名前の列だけを持つことを、型を束縛して確かめる。
        // `Detail` に `String` を持つバリアントを足すと、この match が型エラー（または網羅エラー）になる。
        fn only_static(d: Detail) -> usize {
            match d {
                Detail::Text(s) => {
                    let s: &'static str = s;
                    s.len()
                }
                Detail::Kv(k, v) => {
                    let k: &'static str = k;
                    let _v: u64 = v;
                    k.len()
                }
                Detail::Keys(keys) => {
                    let keys: Vec<&'static str> = keys;
                    keys.len()
                }
            }
        }
        assert_eq!(only_static(Detail::Text("abc")), 3);
        assert_eq!(only_static(Detail::Kv("k", 1)), 1);
        assert_eq!(only_static(Detail::Keys(vec!["a", "b"])), 2);
    }

    #[test]
    fn el09_same_record_within_window_is_suppressed() {
        let mut d = Dedup::new();
        let t0 = Instant::now();
        let r = rec(Some(r"C:\a.rs"));
        assert!(d.admit(&r, t0));
        assert!(!d.admit(&r, t0 + Duration::from_secs(30)));
    }

    #[test]
    fn el10_admitted_again_after_the_window() {
        let mut d = Dedup::new();
        let t0 = Instant::now();
        let r = rec(Some(r"C:\a.rs"));
        assert!(d.admit(&r, t0));
        assert!(!d.admit(&r, t0 + Duration::from_secs(30)));
        assert!(d.admit(&r, t0 + Duration::from_secs(61)));
        // 窓は 61 秒の記録から数え直す
        assert!(!d.admit(&r, t0 + Duration::from_secs(100)));
    }

    #[test]
    fn el11_different_path_kind_event_are_all_admitted() {
        let mut d = Dedup::new();
        let t0 = Instant::now();
        assert!(d.admit(&rec(Some(r"C:\a.rs")), t0));
        assert!(d.admit(&rec(Some(r"C:\b.rs")), t0));
        assert!(d.admit(&rec(None), t0));
        let mut k = rec(Some(r"C:\a.rs"));
        k.kind = Some(ErrorKind::DiskFull);
        assert!(d.admit(&k, t0));
        let mut e = rec(Some(r"C:\a.rs"));
        e.event = "snapshot_failed";
        assert!(d.admit(&e, t0));
        assert_eq!(d.len(), 5);
    }

    #[test]
    fn el12_table_holds_256_and_forgets_the_oldest() {
        let mut d = Dedup::new();
        let t0 = Instant::now();
        for i in 0..257 {
            assert!(d.admit(&rec(Some(&format!(r"C:\{i}.rs"))), t0));
        }
        assert_eq!(d.len(), DEDUP_CAP);
        // 最も古い（0）は忘れた、2 番目（1）は残っている
        assert!(d.admit(&rec(Some(r"C:\0.rs")), t0));
        assert!(!d.admit(&rec(Some(r"C:\2.rs")), t0));
        assert_eq!(d.len(), DEDUP_CAP);
    }

    #[test]
    fn el13_new_creates_no_thread_and_touches_nothing() {
        let fs = Arc::new(FakeFs::new());
        let l = new_log(&fs);
        let s = l.stats();
        assert!(!s.thread);
        assert_eq!(
            (s.records, s.written, s.dropped, s.suppressed),
            (0, 0, 0, 0)
        );
        assert!(fs.appended().is_empty());
        assert!(!fs.exists(&logs()));
        assert_eq!(fs.list_calls(), 0);
        // `dir` も呼ばない
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c = called.clone();
        let l = ErrLog::new(fs.clone(), move || {
            c.store(true, Ordering::SeqCst);
            Some(logs())
        });
        drop(l);
        assert!(!called.load(Ordering::SeqCst));
    }

    #[test]
    fn el14_first_record_starts_one_thread_and_appends_once() {
        let fs = Arc::new(FakeFs::new());
        let l = new_log(&fs);
        l.record(rec(Some(r"C:\a.rs")));
        assert!(l.stats().thread);
        flush(&l);
        assert_eq!(fs.appended().len(), 1);
        // 2 件目でスレッドは増えない
        l.record(rec(Some(r"C:\b.rs")));
        flush(&l);
        assert_eq!(fs.appended().len(), 2);
        let s = l.stats();
        assert!(s.thread);
        assert_eq!((s.records, s.written, s.dropped), (2, 2, 0));
        assert_eq!(fs.appended()[0], text(&rec(Some(r"C:\a.rs"))));
    }

    #[test]
    fn el15_flush_waits_for_queued_records() {
        let fs = Arc::new(FakeFs::new());
        let l = new_log(&fs);
        for i in 0..20 {
            l.record(rec(Some(&format!(r"C:\{i}.rs"))));
        }
        l.flush(Duration::from_millis(200));
        assert_eq!(fs.appended().len(), 20);
        assert_eq!(l.stats().written, 20);
        // 何も無ければ直ちに戻る
        let t = Instant::now();
        l.flush(Duration::from_secs(10));
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn el16_rotates_when_size_plus_len_exceeds_limit() {
        let fs = Arc::new(FakeFs::new());
        fs.put(error_log(), vec![b'a'; 499_990]);
        fs.put(error_1_log(), b"older".to_vec());
        let r = rec(Some(r"C:\a.rs"));
        let line = format_record(&r);
        let l = new_log(&fs);
        l.record(r);
        flush(&l);
        assert_eq!(fs.get(&error_1_log()).unwrap().len(), 499_990);
        assert_eq!(fs.get(&error_log()).unwrap(), line);
        assert_eq!(fs.appended().len(), 1);
    }

    #[test]
    fn el17_appends_when_it_still_fits() {
        let fs = Arc::new(FakeFs::new());
        let r = rec(Some(r"C:\a.rs"));
        let line = format_record(&r);
        // size + len == GEN_LIMIT ちょうどはローテーションしない
        let size = GEN_LIMIT as usize - line.len();
        fs.put(error_log(), vec![b'a'; size]);
        let l = new_log(&fs);
        l.record(r);
        flush(&l);
        assert!(!fs.exists(&error_1_log()));
        assert_eq!(fs.get(&error_log()).unwrap().len(), GEN_LIMIT as usize);
        // 499,800 バイト + 100 バイト級
        let fs = Arc::new(FakeFs::new());
        fs.put(error_log(), vec![b'a'; 499_800]);
        let l = new_log(&fs);
        l.record(rec(Some(r"C:\b.rs")));
        flush(&l);
        assert!(!fs.exists(&error_1_log()));
    }

    #[test]
    fn el18_two_generations_stay_within_limits() {
        let fs = Arc::new(FakeFs::new());
        let l = new_log(&fs);
        let pad = |i: usize| -> Record {
            let mut r = rec(Some(&format!(r"C:\w\{i:05}-")));
            let base = format_record(&r).len();
            r.path = Some(PathBuf::from(format!(
                r"C:\w\{i:05}-{}",
                "x".repeat(200 - base)
            )));
            r
        };
        assert_eq!(format_record(&pad(0)).len(), 200);
        for i in 0..6_000 {
            l.record(pad(i));
        }
        flush(&l);
        let a = fs.get(&error_log()).unwrap();
        let b = fs.get(&error_1_log()).unwrap();
        assert!(a.len() as u64 <= GEN_LIMIT && b.len() as u64 <= GEN_LIMIT);
        assert!(a.len() + b.len() <= 1_000_000);
        let last = format_record(&pad(5_999));
        assert!(a.ends_with(&last));
        assert_eq!(l.stats().written, 6_000);
        assert_eq!(l.stats().dropped, 0);
    }

    #[test]
    fn el19_locked_record_is_dropped_silently() {
        let fs = Arc::new(FakeFs::new());
        fs.fail_next(FailOp::Append, ErrorKind::Locked);
        let l = new_log(&fs);
        l.record(rec(Some(r"C:\a.rs")));
        flush(&l);
        assert!(fs.appended().is_empty());
        let s = l.stats();
        assert_eq!((s.dropped, s.written), (1, 0));
        // 次の記録は書ける
        l.record(rec(Some(r"C:\b.rs")));
        flush(&l);
        assert_eq!(fs.appended().len(), 1);
    }

    #[test]
    fn el20_no_data_dir_drops_the_record() {
        let fs = Arc::new(FakeFs::new());
        let l = ErrLog::new(fs.clone(), || None);
        l.record(rec(Some(r"C:\a.rs")));
        flush(&l);
        assert!(fs.appended().is_empty());
        assert_eq!(l.stats().dropped, 1);
        l.write_sync(rec(Some(r"C:\b.rs")));
        assert_eq!(l.stats().dropped, 2);
        // 書き込みが拒否されても同じ
        let fs = Arc::new(FakeFs::new());
        fs.deny_write(logs());
        let l = new_log(&fs);
        l.record(rec(None));
        flush(&l);
        assert_eq!(l.stats().dropped, 1);
    }

    #[test]
    fn el21_write_sync_writes_on_the_calling_thread() {
        let fs = Arc::new(FakeFs::new());
        let l = new_log(&fs);
        let r = rec(Some(r"C:\a.rs"));
        l.write_sync(r.clone());
        assert_eq!(fs.appended(), [text(&r)]);
        let s = l.stats();
        assert!(!s.thread, "write_sync はスレッドも待ち行列も使わない");
        assert_eq!((s.records, s.written), (1, 1));
        // 重複抑止の対象外（パニックは必ず書く）
        l.write_sync(r);
        assert_eq!(fs.appended().len(), 2);
    }

    #[test]
    fn el22_panicking_thread_ends_and_later_records_are_dropped() {
        let fs = Arc::new(FakeFs::new());
        let l = ErrLog::new(fs.clone(), || panic!("dir resolver exploded"));
        l.record(rec(Some(r"C:\a.rs")));
        let end = Instant::now() + Duration::from_secs(5);
        while l.stats().thread && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!l.stats().thread);
        assert_eq!(l.stats().dropped, 1);
        // 以降は捨てる（呼び出し側は何も起きない）
        l.record(rec(Some(r"C:\b.rs")));
        l.flush(Duration::from_millis(50));
        let s = l.stats();
        assert_eq!((s.dropped, s.written), (2, 0));
        assert!(!s.thread);
        assert!(fs.appended().is_empty());
    }

    #[test]
    fn el23_two_loggers_do_not_interleave_lines() {
        let fs = Arc::new(FakeFs::new());
        let a = new_log(&fs);
        let b = new_log(&fs);
        for i in 0..1_000 {
            a.record(rec(Some(&format!(r"C:\a\{i}.rs"))));
            b.record(rec(Some(&format!(r"C:\b\{i}.rs"))));
        }
        flush(&a);
        flush(&b);
        let lines = fs.appended();
        assert_eq!(lines.len(), 2_000);
        for l in &lines {
            assert!(l.starts_with("2026-11-27T01:23:45.678Z ERROR [fileio] save_failed"));
            assert!(l.ends_with("\"\n"));
            assert_eq!(l.matches('\n').count(), 1);
        }
        let file = String::from_utf8(fs.get(&error_log()).unwrap()).unwrap();
        assert_eq!(file.lines().count(), 2_000);
    }

    #[test]
    fn el24_secret_in_a_file_never_reaches_the_log() {
        let fs = Arc::new(FakeFs::new());
        let doc = PathBuf::from(r"C:\work\secret.rs");
        fs.put(&doc, b"let k = \"ZQX-SECRET-7781\";".to_vec());
        fs.deny_write(r"C:\work");
        let l = new_log(&fs);
        // 保存の失敗：記録は種別・コード・パスだけ（内容を載せる口が型に無い）
        let mut r = rec(Some(r"C:\work\secret.rs"));
        r.detail = Some(Detail::Kv("bytes", 25));
        l.record(r.clone());
        l.write_sync(r.clone());
        flush(&l);
        let all = fs.appended().concat();
        assert!(!all.is_empty());
        assert!(!all.contains("ZQX-SECRET-7781"));
        assert!(!format!("{r:?}").contains("ZQX-SECRET-7781"));
    }
}
