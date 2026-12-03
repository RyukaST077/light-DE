//! VT23：終端の無い OSC（`ESC ] 52;` ＋ 1 MiB の `A`）でメモリが増えない（R-07：vte の no_std は OSC を 1 KiB で切り詰める）。
//! 確保を数えるため、このファイルは 1 つのテストだけにする（他のテストの確保が混ざらない）。
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let now = LIVE.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            if new >= l.size() {
                let now = LIVE.fetch_add(new - l.size(), Ordering::Relaxed) + (new - l.size());
                PEAK.fetch_max(now, Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(l.size() - new, Ordering::Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn vt23_unterminated_osc_memory_growth_is_small() {
    let mut m = common::model(40, 5);
    let mut reply = Vec::with_capacity(64);
    let mut input = b"\x1b]52;".to_vec();
    input.extend(std::iter::repeat_n(b'A', 1 << 20));
    input.extend_from_slice(b"\x07OK");
    // 準備（確保）を済ませてから測る
    m.feed(b"warm", &mut reply);
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    for c in input.chunks(16 * 1024) {
        m.feed(c, &mut reply);
    }
    let live = LIVE.load(Ordering::Relaxed).saturating_sub(base);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    eprintln!("VT23 live +{live} B, peak +{peak} B");
    assert!(live <= 4096, "{live}");
    assert!(peak <= 4096, "{peak}");
    assert_eq!(common::row(&m, 0).trim_start_matches("warm"), "OK");
}
