//! 退避のタイミングの状態機械（R-01、data-model §2.1）。
//!
//! 純粋な状態機械：`Instant` は引数で受け取り、時計・OS・スレッドに触れない（原則 IV）。
//! 編集のたびに行うのはタブの表（`TabMap`）の更新と `Instant` の複製だけで、タイマーは張り直さない
//! （動いていなければ `SNAPSHOT_DELAY` で 1 回だけ設定する）。発火したら期限を過ぎたタブを
//! 退避し、残りがあれば最も早い期限までの残り時間で設定し直す。対象が無ければ `Arm::Kill`。

use std::time::{Duration, Instant};

pub use super::manifest::MAX_ENTRIES;

/// 最後の編集からの待ち時間（BRL-007 1）。
pub const SNAPSHOT_DELAY: Duration = Duration::from_secs(5);
/// 連続入力の最大待ち時間（A-001：PO 判断 2026-11-30）。入力が途切れなくても、最初の未退避の
/// 編集から 5 秒で退避する（失う編集を常に直前 5 秒以内にする：NFR-011・AC-096）。
pub const SNAPSHOT_MAX_WAIT: Option<Duration> = Some(Duration::from_secs(5));
/// `WM_TIMER` の分解能。期限まで 16 ms 以内なら期限を過ぎたものとして扱う。
pub const TIMER_SLACK: Duration = Duration::from_millis(16);
/// 失敗後の再試行の間隔（秒、A-006）。
pub const RETRY_STEPS: [u64; 5] = [5, 10, 20, 40, 60];

/// タブごとの退避の状態。
#[derive(Clone, Debug)]
pub struct TabSnap {
    last_edit: Instant,
    /// `SNAPSHOT_MAX_WAIT` 用。前回の退避の開始以降の最初の編集（`None` の間は使わない）。
    first_unsaved_edit: Option<Instant>,
    /// 前回の退避以降に変わったか（dirty_since_snapshot）。
    changed: bool,
    /// 書き込み中の revision。
    in_flight: Option<u64>,
    /// 目録にエントリがある（書き込み中の初回を含む）。
    has_entry: bool,
    /// 連続の失敗回数（0＝成功中）。
    fail: u8,
    retry_at: Option<Instant>,
    /// 件数の上限で退避しない（W-102）。次の編集まで判定から外す。
    over_limit: bool,
}

/// 退避先フォルダの状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirState {
    NotYet,
    Ready,
    Failed { fail: u8, retry_at: Instant },
}

/// タイマーへの指示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    /// 今のタイマーのまま。
    Keep,
    /// 今から `ms` 後に 1 回だけ発火するよう設定する（設定済みなら置き換え）。
    Set(u32),
    /// タイマーを止める（対象なし）。
    Kill,
}

/// controller が `Tab` から作る、発火時点のタブの見え方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabView {
    pub id: u32,
    pub dirty: bool,
    pub revision: u64,
}

/// 発火の結果。`write`・`remove` はタブ ID の昇順。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    pub write: Vec<u32>,
    pub remove: Vec<u32>,
    pub arm: Arm,
}

/// タブ ID → 状態。タブは数個〜数十なので線形探索の `Vec`
/// （`HashMap` の型ごとの展開を exe に足さない：SC-015）。
#[derive(Clone, Debug, Default)]
struct TabMap(Vec<(u32, TabSnap)>);

impl TabMap {
    fn get(&self, id: &u32) -> Option<&TabSnap> {
        self.0.iter().find(|e| e.0 == *id).map(|e| &e.1)
    }
    fn get_mut(&mut self, id: &u32) -> Option<&mut TabSnap> {
        self.0.iter_mut().find(|e| e.0 == *id).map(|e| &mut e.1)
    }
    fn remove(&mut self, id: &u32) -> Option<TabSnap> {
        let i = self.0.iter().position(|e| e.0 == *id)?;
        Some(self.0.swap_remove(i).1)
    }
    /// 無ければ `v` を入れて、その状態を返す。
    fn get_or_insert(&mut self, id: u32, v: TabSnap) -> &mut TabSnap {
        let i = match self.0.iter().position(|e| e.0 == id) {
            Some(i) => i,
            None => {
                self.0.push((id, v));
                self.0.len() - 1
            }
        };
        &mut self.0[i].1
    }
    fn keys(&self) -> impl Iterator<Item = &u32> {
        self.0.iter().map(|e| &e.0)
    }
    fn values(&self) -> impl Iterator<Item = &TabSnap> {
        self.0.iter().map(|e| &e.1)
    }
    fn values_mut(&mut self) -> impl Iterator<Item = &mut TabSnap> {
        self.0.iter_mut().map(|e| &mut e.1)
    }
}

#[cfg(test)]
impl TabMap {
    fn contains_key(&self, id: &u32) -> bool {
        self.get(id).is_some()
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
impl std::ops::Index<&u32> for TabMap {
    type Output = TabSnap;
    fn index(&self, id: &u32) -> &TabSnap {
        self.get(id).expect("tab")
    }
}

/// 退避の状態機械。
#[derive(Clone, Debug)]
pub struct Schedule {
    tabs: TabMap,
    armed_until: Option<Instant>,
    entries: usize,
    dir_state: DirState,
    max_wait: Option<Duration>,
}

impl Default for Schedule {
    fn default() -> Self {
        Self::new()
    }
}

/// `from` から `to` までの残り（ms、切り上げ）。過ぎていれば 0。
fn ms_until(from: Instant, to: Instant) -> u32 {
    let nanos = to.saturating_duration_since(from).as_nanos();
    nanos.div_ceil(1_000_000).min(u32::MAX as u128) as u32
}

/// 失敗の `fail` 回目（1 始まり）の再試行の間隔。
fn retry_step(fail: u8) -> Duration {
    let i = (fail.max(1) as usize - 1).min(RETRY_STEPS.len() - 1);
    Duration::from_secs(RETRY_STEPS[i])
}

/// タブの期限：`max(retry_at, last_edit + DELAY)`（再試行の間）、通常は `last_edit + DELAY`、
/// 最大待ち時間があれば `min(期限, first_unsaved_edit + w)`。フォルダの再作成待ちより前にはしない。
fn deadline_of(t: &TabSnap, max_wait: Option<Duration>, floor: Option<Instant>) -> Instant {
    let normal = t.last_edit + SNAPSHOT_DELAY;
    let mut d = match t.retry_at {
        Some(r) => r.max(normal),
        None => match (max_wait, t.first_unsaved_edit) {
            (Some(w), Some(f)) => normal.min(f + w),
            _ => normal,
        },
    };
    if let Some(f) = floor {
        d = d.max(f);
    }
    d
}

impl Schedule {
    pub fn new() -> Schedule {
        Schedule::with_max_wait(SNAPSHOT_MAX_WAIT)
    }

    /// 最大待ち時間を指定して作る（A-001 の切り替えの検証用）。
    pub fn with_max_wait(max_wait: Option<Duration>) -> Schedule {
        Schedule {
            tabs: TabMap::default(),
            armed_until: None,
            entries: 0,
            dir_state: DirState::NotYet,
            max_wait,
        }
    }

    fn floor(&self) -> Option<Instant> {
        match self.dir_state {
            DirState::Failed { retry_at, .. } => Some(retry_at),
            _ => None,
        }
    }

    /// 判定の対象（変わった・書き込み中でない・上限でない）の最も早い期限で設定し直す。
    fn next_arm(&mut self, now: Instant) -> Arm {
        let floor = self.floor();
        let mw = self.max_wait;
        let next = self
            .tabs
            .values()
            .filter(|t| t.changed && t.in_flight.is_none() && !t.over_limit)
            .map(|t| deadline_of(t, mw, floor))
            .min();
        match next {
            Some(d) => {
                let ms = ms_until(now, d);
                self.armed_until = Some(now + Duration::from_millis(ms as u64));
                Arm::Set(ms)
            }
            None => {
                self.armed_until = None;
                Arm::Kill
            }
        }
    }

    /// 編集。時刻を記録するだけで、タイマーが動いていなければ期限（通常 5 秒後）で設定する。
    pub fn on_edit(&mut self, tab: u32, now: Instant) -> Arm {
        // 失敗の間の編集は、フォルダ・タブとも通常の期限に戻す。
        if matches!(self.dir_state, DirState::Failed { .. }) {
            self.dir_state = DirState::NotYet;
        }
        let (mw, floor) = (self.max_wait, self.floor());
        let t = self.tabs.get_or_insert(
            tab,
            TabSnap {
                last_edit: now,
                first_unsaved_edit: None,
                changed: false,
                in_flight: None,
                has_entry: false,
                fail: 0,
                retry_at: None,
                over_limit: false,
            },
        );
        t.last_edit = now;
        t.changed = true;
        t.retry_at = None;
        t.over_limit = false;
        if t.first_unsaved_edit.is_none() {
            t.first_unsaved_edit = Some(now);
        }
        let d = deadline_of(t, mw, floor);
        match self.armed_until {
            Some(a) if a <= d => Arm::Keep,
            _ => {
                let ms = ms_until(now, d);
                self.armed_until = Some(now + Duration::from_millis(ms as u64));
                Arm::Set(ms)
            }
        }
    }

    /// タイマーの発火（呼び出し側は先に `kill_timer` する）。
    pub fn on_timer(&mut self, now: Instant, tabs: &[TabView]) -> Due {
        self.armed_until = None;
        let floor = self.floor();
        let mw = self.max_wait;
        let due_at = now + TIMER_SLACK;
        let mut write = Vec::new();
        let mut remove = Vec::new();
        let mut new_entries = 0usize;

        let mut ids: Vec<u32> = self.tabs.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(v) = tabs.iter().find(|v| v.id == id) else {
                // 閉じたタブ：forget と同じ扱い。
                if self.tabs.remove(&id).is_some_and(|t| t.has_entry) {
                    remove.push(id);
                }
                continue;
            };
            let Some(t) = self.tabs.get_mut(&id) else {
                continue;
            };
            if !t.changed || t.in_flight.is_some() || t.over_limit {
                continue;
            }
            if deadline_of(t, mw, floor) > due_at {
                continue;
            }
            if !v.dirty {
                // 保存済みの状態に戻った：書かずにエントリを消す（A-004）。
                t.changed = false;
                t.first_unsaved_edit = None;
                t.retry_at = None;
                if t.has_entry {
                    t.has_entry = false;
                    remove.push(id);
                }
                continue;
            }
            if !t.has_entry {
                if self.entries + new_entries >= MAX_ENTRIES {
                    t.over_limit = true; // W-102
                    continue;
                }
                new_entries += 1;
            }
            t.in_flight = Some(v.revision);
            t.has_entry = true;
            t.first_unsaved_edit = None;
            t.retry_at = None;
            write.push(id);
        }
        let arm = self.next_arm(now);
        Due { write, remove, arm }
    }

    /// 復元したタブの退避を、タイマーを介さず直ちに出した（単位 #11 の R-11）：そのタブを「書き込み中・
    /// エントリあり」として記録する（結果は `on_written`／`on_failed`、閉じる・保存は `forget`）。
    pub fn on_submitted(&mut self, tab: u32, rev: u64, now: Instant) {
        let t = self.tabs.get_or_insert(
            tab,
            TabSnap {
                last_edit: now,
                first_unsaved_edit: None,
                changed: true,
                in_flight: None,
                has_entry: false,
                fail: 0,
                retry_at: None,
                over_limit: false,
            },
        );
        t.last_edit = now;
        t.changed = true;
        t.in_flight = Some(rev);
        t.has_entry = true;
        t.retry_at = None;
        t.over_limit = false;
    }

    /// 書き込みの成功。`cur_rev` はそのタブの今の revision（閉じていれば `None`）。
    pub fn on_written(&mut self, tab: u32, rev: u64, cur_rev: Option<u64>, now: Instant) -> Arm {
        self.dir_state = DirState::Ready;
        if let Some(t) = self.tabs.get_mut(&tab).filter(|t| t.in_flight == Some(rev)) {
            t.in_flight = None;
            t.fail = 0;
            t.retry_at = None;
            if cur_rev == Some(rev) {
                t.changed = false;
                t.first_unsaved_edit = None;
            }
        }
        self.next_arm(now)
    }

    /// 書き込みの失敗。`RETRY_STEPS` の間隔で再試行する。
    pub fn on_failed(&mut self, tab: u32, now: Instant) -> Arm {
        if let Some(t) = self.tabs.get_mut(&tab) {
            t.in_flight = None;
            t.fail = t.fail.saturating_add(1);
            t.retry_at = Some(now + retry_step(t.fail));
        }
        self.next_arm(now)
    }

    /// 退避先のフォルダの作成の失敗。書き込み中だったタブを戻し、同じ間隔で作り直しを試みる。
    pub fn on_dir_failed(&mut self, now: Instant) -> Arm {
        let fail = match self.dir_state {
            DirState::Failed { fail, .. } => fail.saturating_add(1),
            _ => 1,
        };
        self.dir_state = DirState::Failed {
            fail,
            retry_at: now + retry_step(fail),
        };
        for t in self.tabs.values_mut() {
            t.in_flight = None;
        }
        self.next_arm(now)
    }

    /// タブを閉じた。戻り値：エントリの削除が要るか（書き込み中の初回を含む）。
    pub fn forget(&mut self, tab: u32) -> bool {
        self.tabs.remove(&tab).is_some_and(|t| t.has_entry)
    }

    /// 終了・シャットダウン用：変わっていて未保存のタブ（タブの並びの順）。
    pub fn pending_now(&self, tabs: &[TabView]) -> Vec<u32> {
        tabs.iter()
            .filter(|v| v.dirty && self.tabs.get(&v.id).is_some_and(|t| t.changed))
            .map(|v| v.id)
            .collect()
    }

    /// 目録のエントリ数（`Store` の結果）。
    pub fn set_entries(&mut self, n: usize) {
        self.entries = n;
    }

    /// 件数の上限で退避していないタブがあるか（W-102）。
    pub fn any_over_limit(&self) -> bool {
        self.tabs.values().any(|t| t.over_limit)
    }

    pub fn dir_state(&self) -> DirState {
        self.dir_state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 基準 `t0` からの差（ms）で時刻を書く。
    struct Clock(Instant);
    impl Clock {
        fn new() -> Clock {
            Clock(Instant::now())
        }
        fn at(&self, ms: u64) -> Instant {
            self.0 + Duration::from_millis(ms)
        }
    }

    fn tv(id: u32, dirty: bool, revision: u64) -> TabView {
        TabView {
            id,
            dirty,
            revision,
        }
    }

    fn set_up() -> (Clock, Schedule) {
        (Clock::new(), Schedule::new())
    }

    /// SC03 までの状態：tab1 を 0・300・900 で編集。
    /// SC02〜SC04 は「最後の編集から 5 秒」（BRL-007 1）の規則だけを見るので、最大待ちを外した設定で行う。
    /// 既定（最大待ち 5 秒：A-001）での同じ編集は `sc03b`。
    fn sc02() -> (Clock, Schedule) {
        let (c, _) = set_up();
        let mut s = Schedule::with_max_wait(None);
        assert_eq!(s.on_edit(1, c.at(0)), Arm::Set(5000));
        assert_eq!(s.on_edit(1, c.at(300)), Arm::Keep);
        assert_eq!(s.on_edit(1, c.at(900)), Arm::Keep);
        (c, s)
    }

    #[test]
    fn sc01_first_edit_sets_timer() {
        let (c, mut s) = set_up();
        assert_eq!(s.on_edit(1, c.at(0)), Arm::Set(5000));
    }

    /// 復元したタブ：タイマーを使わず「書き込み中・エントリあり」。成功で変更なし、閉じれば `Remove`。
    #[test]
    fn restored_tab_is_in_flight_with_an_entry() {
        let (c, mut s) = set_up();
        s.on_submitted(7, 0, c.at(0));
        assert_eq!(
            s.on_timer(c.at(10_000), &[tv(7, true, 0)]).write,
            Vec::<u32>::new()
        );
        assert_eq!(s.pending_now(&[tv(7, true, 0)]), vec![7]);
        s.on_written(7, 0, Some(0), c.at(100));
        assert!(s.pending_now(&[tv(7, true, 0)]).is_empty());
        assert!(s.forget(7), "エントリがあるので Remove が要る");
    }

    #[test]
    fn sc02_edits_do_not_rearm() {
        let _ = sc02();
    }

    #[test]
    fn sc03_early_fire_rearms_with_remaining() {
        let (c, mut s) = sc02();
        let d = s.on_timer(c.at(5000), &[tv(1, true, 3)]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![],
                arm: Arm::Set(900)
            }
        );
    }

    /// 既定（最大待ち 5 秒：A-001）では、最初の未退避の編集（0）から 5 秒の発火で書く。
    #[test]
    fn sc03b_default_writes_at_max_wait_from_first_edit() {
        let (c, mut s) = set_up();
        assert_eq!(s.on_edit(1, c.at(0)), Arm::Set(5000));
        assert_eq!(s.on_edit(1, c.at(300)), Arm::Keep);
        assert_eq!(s.on_edit(1, c.at(900)), Arm::Keep);
        let d = s.on_timer(c.at(5000), &[tv(1, true, 3)]);
        assert_eq!(d.write, vec![1]);
    }

    #[test]
    fn sc04_deadline_writes_and_kills() {
        let (c, mut s) = sc02();
        s.on_timer(c.at(5000), &[tv(1, true, 3)]);
        let d = s.on_timer(c.at(5900), &[tv(1, true, 3)]);
        assert_eq!(
            d,
            Due {
                write: vec![1],
                remove: vec![],
                arm: Arm::Kill
            }
        );
        assert_eq!(s.tabs[&1].in_flight, Some(3));
        assert!(s.tabs[&1].has_entry);
    }

    fn sc04() -> (Clock, Schedule) {
        let (c, mut s) = sc02();
        s.on_timer(c.at(5000), &[tv(1, true, 3)]);
        s.on_timer(c.at(5900), &[tv(1, true, 3)]);
        (c, s)
    }

    #[test]
    fn sc05_written_clears_changed() {
        let (c, mut s) = sc04();
        assert_eq!(s.on_written(1, 3, Some(3), c.at(6000)), Arm::Kill);
        assert!(!s.tabs[&1].changed);
        assert_eq!(s.tabs[&1].in_flight, None);
        assert!(s.pending_now(&[tv(1, true, 3)]).is_empty());
    }

    #[test]
    fn sc06_edit_during_flight_keeps_changed() {
        let (c, mut s) = sc04();
        assert_eq!(s.on_edit(1, c.at(5950)), Arm::Set(5000));
        assert_eq!(s.on_written(1, 3, Some(4), c.at(6000)), Arm::Set(4950));
        assert!(s.tabs[&1].changed);
        assert_eq!(s.tabs[&1].in_flight, None);
    }

    #[test]
    fn sc07_slack_counts_as_due() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        let d = s.on_timer(c.at(4990), &[tv(1, true, 1)]);
        assert_eq!(d.write, vec![1]);
    }

    #[test]
    fn sc08_beyond_slack_is_not_due() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        let d = s.on_timer(c.at(4980), &[tv(1, true, 1)]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![],
                arm: Arm::Set(20)
            }
        );
    }

    fn sc09() -> (Clock, Schedule, Due) {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_edit(2, c.at(2000));
        let tabs = [tv(1, true, 1), tv(2, true, 1)];
        let d = s.on_timer(c.at(5000), &tabs);
        (c, s, d)
    }

    #[test]
    fn sc09_earliest_tab_only() {
        let (_c, _s, d) = sc09();
        assert_eq!(
            d,
            Due {
                write: vec![1],
                remove: vec![],
                arm: Arm::Set(2000)
            }
        );
    }

    #[test]
    fn sc10_second_tab_follows() {
        let (c, mut s, _) = sc09();
        let d = s.on_timer(c.at(7000), &[tv(1, true, 1), tv(2, true, 1)]);
        assert_eq!(
            d,
            Due {
                write: vec![2],
                remove: vec![],
                arm: Arm::Kill
            }
        );
    }

    #[test]
    fn sc11_clean_without_entry_writes_nothing() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        let d = s.on_timer(c.at(5000), &[tv(1, false, 1)]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![],
                arm: Arm::Kill
            }
        );
        assert!(!s.tabs[&1].changed);
    }

    #[test]
    fn sc12_clean_with_entry_removes_it() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        assert_eq!(s.on_timer(c.at(5000), &[tv(1, true, 1)]).write, vec![1]);
        s.on_written(1, 1, Some(1), c.at(5100));
        assert!(s.tabs[&1].has_entry);
        s.on_edit(1, c.at(6000));
        let d = s.on_timer(c.at(11000), &[tv(1, false, 2)]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![1],
                arm: Arm::Kill
            }
        );
        assert!(!s.tabs[&1].has_entry);
        assert!(!s.tabs[&1].changed);
    }

    #[test]
    fn sc13_due_during_flight_waits_for_completion() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        assert_eq!(s.on_timer(c.at(5000), &[tv(1, true, 1)]).write, vec![1]);
        assert_eq!(s.on_edit(1, c.at(5500)), Arm::Set(5000));
        let d = s.on_timer(c.at(10500), &[tv(1, true, 2)]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![],
                arm: Arm::Kill
            }
        );
        // 完了の後に判定する：期限は過ぎているので直ちに。
        assert_eq!(s.on_written(1, 1, Some(2), c.at(11000)), Arm::Set(0));
        let d = s.on_timer(c.at(11000), &[tv(1, true, 2)]);
        assert_eq!(d.write, vec![1]);
    }

    #[test]
    fn sc13_due_during_flight_without_new_edit_kills() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        assert_eq!(s.on_written(1, 1, Some(1), c.at(12000)), Arm::Kill);
    }

    #[test]
    fn sc14_failure_sets_first_retry() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        assert_eq!(s.on_failed(1, c.at(6000)), Arm::Set(5000));
        assert_eq!(s.tabs[&1].fail, 1);
        assert_eq!(s.tabs[&1].retry_at, Some(c.at(11000)));
        assert_eq!(s.tabs[&1].in_flight, None);
    }

    /// 失敗を続ける。各回の再試行の間隔（ms）を返す。
    fn fail_n(c: &Clock, s: &mut Schedule, n: usize) -> (Vec<u32>, u64) {
        let mut now = 5000u64;
        s.on_edit(1, c.at(0));
        let mut gaps = Vec::new();
        for _ in 0..n {
            let d = s.on_timer(c.at(now), &[tv(1, true, 1)]);
            assert_eq!(d.write, vec![1]);
            let Arm::Set(ms) = s.on_failed(1, c.at(now)) else {
                panic!("no retry")
            };
            gaps.push(ms);
            now += ms as u64;
        }
        (gaps, now)
    }

    #[test]
    fn sc15_backoff_steps() {
        let (c, mut s) = set_up();
        let (gaps, _) = fail_n(&c, &mut s, 6);
        assert_eq!(gaps, vec![5000, 10000, 20000, 40000, 60000, 60000]);
    }

    #[test]
    fn sc16_edit_resets_to_normal_delay() {
        let (c, mut s) = set_up();
        let (_, now) = fail_n(&c, &mut s, 3);
        assert_eq!(s.tabs[&1].fail, 3);
        let t = now - 20000 + 1000; // 3 回目の失敗の 1 秒後
        assert_eq!(s.on_edit(1, c.at(t)), Arm::Set(5000));
        assert_eq!(s.tabs[&1].retry_at, None);
        let d = s.on_timer(c.at(t + 5000), &[tv(1, true, 2)]);
        assert_eq!(d.write, vec![1]);
    }

    #[test]
    fn sc17_success_resets_fail() {
        let (c, mut s) = set_up();
        let (_, now) = fail_n(&c, &mut s, 2);
        let d = s.on_timer(c.at(now), &[tv(1, true, 1)]);
        assert_eq!(d.write, vec![1]);
        s.on_written(1, 1, Some(1), c.at(now + 10));
        assert_eq!(s.tabs[&1].fail, 0);
        assert_eq!(s.tabs[&1].retry_at, None);
    }

    #[test]
    fn sc18_idle_has_no_timer_and_no_writes() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        assert_eq!(s.on_written(1, 1, Some(1), c.at(5100)), Arm::Kill);
        assert_eq!(s.armed_until, None);
        // 60 秒後に誰かが発火しても何も書かない。
        let d = s.on_timer(c.at(65_100), &[tv(1, true, 1)]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![],
                arm: Arm::Kill
            }
        );
    }

    #[test]
    fn sc19_forget_written_tab_needs_removal() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        s.on_written(1, 1, Some(1), c.at(5100));
        assert!(s.forget(1));
        assert!(!s.tabs.contains_key(&1));
    }

    #[test]
    fn sc20_forget_unwritten_tab() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        assert!(!s.forget(1));
        assert!(!s.forget(99));
    }

    #[test]
    fn sc21_forget_in_flight_first_write() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        assert!(s.forget(1));
    }

    #[test]
    fn sc22_closed_tab_is_forgotten_on_fire() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        s.on_written(1, 1, Some(1), c.at(5100));
        s.on_edit(1, c.at(6000));
        s.on_edit(2, c.at(6000));
        // どちらも TabView に無い：書かない。エントリのあったものだけ削除。
        let d = s.on_timer(c.at(11000), &[]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![1],
                arm: Arm::Kill
            }
        );
        assert!(s.tabs.is_empty());
        assert!(!s.forget(1));
    }

    #[test]
    fn sc23_new_tabs_over_limit_are_not_written() {
        let (c, mut s) = set_up();
        s.set_entries(1000);
        let mut views = Vec::new();
        for id in 100..109 {
            s.on_edit(id, c.at(0));
            views.push(tv(id, true, 1));
        }
        let d = s.on_timer(c.at(5000), &views);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![],
                arm: Arm::Kill
            }
        );
        assert!(
            s.tabs
                .values()
                .all(|t| t.over_limit && t.in_flight.is_none())
        );
        assert!(s.any_over_limit());
    }

    #[test]
    fn sc24_existing_entry_updates_ignore_limit() {
        let (c, mut s) = set_up();
        s.on_edit(3, c.at(0));
        assert_eq!(s.on_timer(c.at(5000), &[tv(3, true, 1)]).write, vec![3]);
        s.on_written(3, 1, Some(1), c.at(5100));
        s.set_entries(1000);
        let mut views = vec![tv(3, true, 2)];
        s.on_edit(3, c.at(6000));
        for id in 100..109 {
            s.on_edit(id, c.at(6000));
            views.push(tv(id, true, 1));
        }
        let d = s.on_timer(c.at(11000), &views);
        assert_eq!(d.write, vec![3]);
        assert!(!s.tabs[&3].over_limit);
        assert!(s.tabs[&100].over_limit);
    }

    #[test]
    fn sc23_limit_counts_new_entries_within_one_fire() {
        let (c, mut s) = set_up();
        s.set_entries(MAX_ENTRIES - 2);
        let mut views = Vec::new();
        for id in 1..=4 {
            s.on_edit(id, c.at(0));
            views.push(tv(id, true, 1));
        }
        let d = s.on_timer(c.at(5000), &views);
        assert_eq!(d.write, vec![1, 2]);
        assert!(s.tabs[&3].over_limit && s.tabs[&4].over_limit);
    }

    #[test]
    fn sc25_dir_failure_retries_write() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        assert_eq!(s.on_timer(c.at(5000), &[tv(1, true, 1)]).write, vec![1]);
        assert_eq!(s.on_dir_failed(c.at(6000)), Arm::Set(5000));
        assert!(matches!(s.dir_state(), DirState::Failed { fail: 1, .. }));
        assert_eq!(s.tabs[&1].in_flight, None);
        assert!(s.tabs[&1].changed);
        let d = s.on_timer(c.at(11000), &[tv(1, true, 1)]);
        assert_eq!(d.write, vec![1]);
        // 成功すればフォルダは使える。
        s.on_written(1, 1, Some(1), c.at(11100));
        assert_eq!(s.dir_state(), DirState::Ready);
    }

    #[test]
    fn sc26_edit_during_dir_failure_returns_to_normal_delay() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        assert_eq!(s.on_dir_failed(c.at(6000)), Arm::Set(5000));
        s.on_timer(c.at(11000), &[tv(1, true, 1)]);
        // 2 回目：間隔は 10 秒（21 秒後）。編集があれば通常の 5 秒。
        assert_eq!(s.on_dir_failed(c.at(11000)), Arm::Set(10000));
        assert_eq!(s.on_edit(1, c.at(12000)), Arm::Set(5000));
        assert_eq!(s.dir_state(), DirState::NotYet);
        let d = s.on_timer(c.at(17000), &[tv(1, true, 2)]);
        assert_eq!(d.write, vec![1]);
    }

    #[test]
    fn sc26_edit_during_dir_failure_with_near_timer_keeps_it() {
        let (c, mut s) = set_up();
        s.on_edit(1, c.at(0));
        s.on_timer(c.at(5000), &[tv(1, true, 1)]);
        assert_eq!(s.on_dir_failed(c.at(6000)), Arm::Set(5000));
        assert_eq!(s.on_edit(1, c.at(7000)), Arm::Keep);
        // 11000 に発火しても期限は 12000。
        let d = s.on_timer(c.at(11000), &[tv(1, true, 2)]);
        assert_eq!(
            d,
            Due {
                write: vec![],
                remove: vec![],
                arm: Arm::Set(1000)
            }
        );
        assert_eq!(s.on_timer(c.at(12000), &[tv(1, true, 2)]).write, vec![1]);
    }

    #[test]
    fn sc27_pending_now() {
        let (c, mut s) = set_up();
        // tab3 は書き込み済みで変わっていない。
        s.on_edit(3, c.at(0));
        s.on_timer(c.at(5000), &[tv(3, true, 1)]);
        s.on_written(3, 1, Some(1), c.at(5100));
        s.on_edit(1, c.at(6000));
        s.on_edit(2, c.at(6000));
        let views = [
            tv(1, true, 1),
            tv(2, false, 1),
            tv(3, true, 1),
            tv(4, true, 1),
        ];
        assert_eq!(s.pending_now(&views), vec![1]);
    }

    /// 1 ms 刻みで時間を進める。編集は `edit_every` ms ごとに `edit_until` まで。
    /// 発火のたびに書き込みの成功を直ちに返す。書いた時刻（ms）を返す。
    fn simulate(s: &mut Schedule, c: &Clock, edit_until: u64, end: u64) -> Vec<u64> {
        let mut rev = 0u64;
        let mut writes = Vec::new();
        for t in 0..=end {
            if s.armed_until.is_some_and(|a| a <= c.at(t)) {
                let d = s.on_timer(c.at(t), &[tv(1, true, rev)]);
                if d.write.contains(&1) {
                    writes.push(t);
                    s.on_written(1, rev, Some(rev), c.at(t));
                }
            }
            if t % 300 == 0 && t <= edit_until {
                rev += 1;
                s.on_edit(1, c.at(t));
            }
        }
        writes
    }

    #[test]
    fn sc28_max_wait_forces_periodic_writes() {
        let c = Clock::new();
        let mut s = Schedule::with_max_wait(Some(Duration::from_secs(5)));
        let writes = simulate(&mut s, &c, 20_000, 30_000);
        assert!(writes.len() >= 3, "{writes:?}");
        assert_eq!(writes[0], 5000);
        for w in writes.windows(2) {
            let gap = w[1] - w[0];
            assert!((5000..=5300).contains(&gap), "{writes:?}");
        }
        // 編集の間は 5 秒ごと（最後の編集 19800 の 5 秒後を待たない）。
        assert!(
            writes.iter().any(|&w| w < 19_800 + 5000 && w > 15_000),
            "{writes:?}"
        );
    }

    #[test]
    fn sc28_default_is_the_po_max_wait_of_5_seconds() {
        // 既定（`Schedule::new`）は PO 判断の最大待ち 5 秒（A-001）：連続入力の間も 5 秒ごとに書く。
        assert_eq!(SNAPSHOT_MAX_WAIT, Some(Duration::from_secs(5)));
        let c = Clock::new();
        let mut s = Schedule::new();
        let writes = simulate(&mut s, &c, 20_000, 30_000);
        assert_eq!(writes[0], 5000, "{writes:?}");
        for w in writes.windows(2) {
            assert!((5000..=5300).contains(&(w[1] - w[0])), "{writes:?}");
        }
    }

    #[test]
    fn sc29_without_max_wait_waits_for_idle() {
        // 最大待ちを外した設定（切り替えが効くこと）：最後の編集の 5 秒後に 1 回だけ（BRL-007 1）。
        let c = Clock::new();
        let mut s = Schedule::with_max_wait(None);
        let writes = simulate(&mut s, &c, 20_000, 40_000);
        // 最後の編集（19800）の 5 秒後に 1 回だけ。
        assert_eq!(writes, vec![24_800]);
        assert_eq!(s.armed_until, None);
    }

    #[test]
    fn retry_ignores_max_wait() {
        let c = Clock::new();
        let mut s = Schedule::with_max_wait(Some(Duration::from_secs(2)));
        s.on_edit(1, c.at(0));
        assert_eq!(s.on_timer(c.at(2000), &[tv(1, true, 1)]).write, vec![1]);
        assert_eq!(s.on_failed(1, c.at(2000)), Arm::Set(5000));
    }

    /// 1,000 タブの編集 1 回あたり ≤ 1 µs（Release で `cargo test --release -- --ignored`）。
    #[test]
    #[ignore = "計測：Release のみ"]
    fn sc30_on_edit_cost() {
        let c = Clock::new();
        let mut s = Schedule::new();
        let t0 = Instant::now();
        for id in 0..1000u32 {
            s.on_edit(id, c.at(0));
        }
        let per = t0.elapsed().as_nanos() / 1000;
        eprintln!("on_edit: {per} ns");
        assert!(per <= 1000, "{per} ns");
    }
}
