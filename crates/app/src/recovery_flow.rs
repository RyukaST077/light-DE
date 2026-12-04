//! 退避・復元の流れ（M-014、data-model §3.1）。
//!
//! 決める側は core の `Schedule`（`Instant` を引数で受ける純粋な状態機械：R-01）。ここはそれを
//! controller の事象（編集・`WM_TIMER`・ワーカーの結果）につなぐ薄い層で、タイマーの設定・解除
//! （`TIMER_SNAPSHOT`）と、書くタブの `SnapItem` の組み立て、ワーカーへ出す `Job` の用意だけをする。
//!
//! 軽さの約束（原則 III）：
//! - 起動時は何もしない。`Store`（とそのフォルダ）は最初の退避の発火まで作らない。
//! - 編集のたびに行うのは `Schedule::on_edit`（`HashMap` の更新）だけで、`Arm::Set` のときしか
//!   タイマーを設定しない（A-001：連続入力で張り直さない）。
//! - 発火時は `BufferSnapshot`（rope の O(1) の複製）を渡すだけ。内容の複製・ディスクの I/O は
//!   `Lane::Io` のワーカーが行う。

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use ulide_core::Eol;
use ulide_core::buffer::Buffer;
use ulide_core::errlog::{Detail, Level, Record};
use ulide_core::recovery::schedule::{Arm, Schedule, TabView};
use ulide_core::recovery::store::{
    BatchResult, Candidate, EntryMeta, RestoreError, Restored, ScanResult, SnapItem, SnapOutcome,
    Store,
};
use ulide_core::tabs::{Tab, TabId, Tabs};
use ulide_platform::PlatformError;
use ulide_platform::clock::Clock;
use ulide_platform::fs::{Baseline, FsOps, Paths};
use ulide_platform::ui::{DialogResult, RecoveryProbe, TaskSpec, TimerId, Window};
use ulide_ui::Notice;
use ulide_ui::messages::{self, BTN_DISCARD_RESTORE, BTN_RESTORE};

use crate::workers::{Job, RecoveryJob, RecoveryNote};

/// 退避のタイマー（ui の衝突のテストにも同じ値 4 を書いてある）。
pub const TIMER_SNAPSHOT: TimerId = 4;

/// 復元確認（C-003）のダイアログの tag（既存は 1〜14）。
pub const RECOVERY_TAG: u32 = 15;

/// 退避の跡のフォルダ（`<data>\recovery`）。
const RECOVERY_DIR: &str = "recovery";

/// 復元の流れが controller に頼む作業（タブ・ダイアログ・通知・ログは controller の持ち物）。
#[derive(Debug)]
pub(crate) enum Out {
    /// `Lane::Io` へ出す
    Job(Job),
    /// C-003（tag `RECOVERY_TAG`）を要求する
    Dialog(TaskSpec),
    /// 状態バーの通知（W-103・W-104）
    Notice(Notice),
    /// エラーログ（`recovery invalid_entry`・`restore_failed`）
    Log(Record),
    /// 復元のタブを足した（アクティブになっている）：表示・監視を合わせる
    TabAdded,
    /// 最後に復元したタブをアクティブにする
    Activate(TabId),
    /// 起動時の未編集の「無題-1」を閉じる
    CloseTab(TabId),
    /// 自分が出した W-10x を、まだ表示中なら消す（他の通知に置き換わっていれば何もしない：R-12）
    ClearNotice(&'static str),
}

/// 復元確認の進み具合（data-model §5）。`Found` で作り、`Release` を出して役目を終える。
#[derive(Default)]
struct Restore {
    cands: Vec<Candidate>,
    /// 次に確認する候補
    next: usize,
    /// C-003 を表示中の候補
    asking: Option<usize>,
    /// 自分側への退避の結果を待っているタブの数（`Discard` の前提）
    awaiting: usize,
    /// これ以上確認しない（全件を確認した・取り消した）
    closing: bool,
    /// 画面側の後始末（アクティブ化・「無題-1」を閉じる）まで済んだ
    ui_done: bool,
    /// `Release` を出した
    released: bool,
    last_tab: Option<TabId>,
}

/// 退避の流れの状態。起動時は何も確保しない（`Store` は最初の発火で作る）。
pub struct RecoveryFlow {
    fs: Arc<dyn FsOps>,
    paths: Arc<dyn Paths>,
    /// 最初の退避の発火で作る（ワーカーと共有。作るだけでファイルシステムには触れない）。
    store: Option<Arc<Mutex<Store>>>,
    pub(crate) schedule: Schedule,
    /// `TIMER_SNAPSHOT` を設定中か（`Schedule` の `armed_until` と同じ意味。余計な `kill_timer` を避ける）。
    armed: bool,
    /// 最後の編集を受けた時刻（`key_to_done_ms_last`：A-017）。
    last_edit_at: Option<Instant>,
    /// 出した `SnapshotBatch` ごとのタブ数と、復元のタブなら元の候補の番号（FIFO）。結果で `in_flight` を戻す。
    batches: VecDeque<(usize, Option<usize>)>,
    /// 出した `Remove` ごとのタブ数（FIFO）。結果で `entries` を戻す。
    removals: VecDeque<usize>,
    probe: RecoveryProbe,
    /// 起動時の確認（R-04）を済ませたか（最初の描画は何度も来る）。
    probed: bool,
    /// 復元確認の状態。
    rs: Restore,
    /// 自分が出した W-10x（R-12）。他の通知に置き換えられたかは controller が表示中の ID で確かめる。
    notice: Option<&'static str>,
    /// 退避に失敗している（再試行を待つ）タブ。空になれば W-104 を消してよい。
    failing: HashSet<u32>,
    /// 終了の後始末（`before_close`）を出した（2 度目以降は出さない）。
    closing: bool,
    /// テスト用の仮想時計（`now()` に足す）。
    #[cfg(test)]
    pub(crate) skew: std::time::Duration,
    /// テスト用：`on_edited` の呼び出し回数。
    #[cfg(test)]
    pub(crate) edit_calls: u32,
}

/// controller が `Tab` から作る、発火時点のタブの見え方。
fn views(tabs: &Tabs) -> Vec<TabView> {
    tabs.iter()
        .map(|t| TabView {
            id: t.id.0,
            dirty: t.is_dirty(),
            revision: t.editor.buffer.revision(),
        })
        .collect()
}

/// 退避するタブ 1 つ（O(1) の `BufferSnapshot` と、目録に書く属性：data-model §3.4）。
fn snap_item(tab: &Tab) -> SnapItem {
    let snapshot = tab.editor.buffer.snapshot();
    let eol = snapshot.eol_summary();
    let meta = EntryMeta {
        original_path: tab
            .path
            .as_deref()
            .and_then(|p| p.to_str())
            .map(str::to_owned),
        display_name: tab.display().name,
        lf_count: eol.lf as u64,
        crlf_count: eol.crlf as u64,
        new_eol: snapshot.new_eol(),
        new_file: tab.path.is_none(),
        read_only: tab.editor.read_only,
        baseline: tab.baseline,
    };
    SnapItem {
        tab_id: tab.id.0,
        rev: snapshot.revision(),
        snapshot,
        meta,
    }
}

impl RecoveryFlow {
    pub fn new(fs: Arc<dyn FsOps>, paths: Arc<dyn Paths>) -> Self {
        Self {
            fs,
            paths,
            store: None,
            schedule: Schedule::new(),
            armed: false,
            last_edit_at: None,
            batches: VecDeque::new(),
            removals: VecDeque::new(),
            probe: RecoveryProbe {
                enabled: true,
                ..RecoveryProbe::default()
            },
            probed: false,
            rs: Restore::default(),
            notice: None,
            failing: HashSet::new(),
            closing: false,
            #[cfg(test)]
            skew: std::time::Duration::ZERO,
            #[cfg(test)]
            edit_calls: 0,
        }
    }

    /// 今の時刻（テストでは `skew` だけ進めた仮想の時刻）。
    pub(crate) fn now(&self) -> Instant {
        #[cfg(test)]
        {
            Instant::now() + self.skew
        }
        #[cfg(not(test))]
        {
            Instant::now()
        }
    }

    /// 測定用の要約（パス・内容は含めない：FR-035）。`pending` は変わっていて未保存のタブの数。
    pub(crate) fn probe(&self, tabs: &Tabs) -> RecoveryProbe {
        RecoveryProbe {
            armed: self.armed,
            pending: self.schedule.pending_now(&views(tabs)).len() as u32,
            ..self.probe
        }
    }

    /// `Schedule` の指示をタイマーに反映する。`Set` 以外ではタイマーを触らない。
    fn apply(&mut self, arm: Arm, win: &dyn Window) {
        match arm {
            Arm::Set(ms) => {
                win.set_timer(TIMER_SNAPSHOT, ms);
                self.armed = true;
            }
            Arm::Kill if self.armed => {
                win.kill_timer(TIMER_SNAPSHOT);
                self.armed = false;
            }
            Arm::Kill | Arm::Keep => {}
        }
    }

    /// ワーカーと共有する `Store`（最初の呼び出しで作る。ファイルシステムは呼ばない）。
    fn store(&mut self) -> Arc<Mutex<Store>> {
        let (fs, paths) = (&self.fs, &self.paths);
        self.store
            .get_or_insert_with(|| {
                Arc::new(Mutex::new(Store::new(
                    fs.clone(),
                    paths.data_dir(),
                    env!("CARGO_PKG_VERSION"),
                )))
            })
            .clone()
    }

    fn job(&mut self, job: RecoveryJob) -> Job {
        Job::Recovery {
            store: self.store(),
            job,
        }
    }

    /// 内容が変わる編集の後（IME の変換中の更新・読み取り専用の拒否では呼ばれない：A-013）。
    /// 時刻を記録するだけで、タイマーは `Arm::Set` のときだけ設定する。
    pub(crate) fn on_edited(&mut self, tab: TabId, now: Instant, win: &dyn Window) {
        #[cfg(test)]
        {
            self.edit_calls += 1;
        }
        self.last_edit_at = Some(now);
        let arm = self.schedule.on_edit(tab.0, now);
        self.apply(arm, win);
    }

    /// `TIMER_SNAPSHOT` の発火。先に `kill_timer` し、期限を過ぎたタブの `SnapshotBatch`（1 つ）と
    /// 消すエントリの `Remove` を返す（呼び出し側が `Lane::Io` へ出す）。残りがあれば張り直す。
    pub(crate) fn on_timer(
        &mut self,
        win: &dyn Window,
        tabs: &Tabs,
        now: Instant,
        now_ms: u64,
    ) -> Vec<Out> {
        let started = Instant::now();
        win.kill_timer(TIMER_SNAPSHOT);
        self.armed = false;
        self.probe.timer_fires += 1;
        let due = self.schedule.on_timer(now, &views(tabs));
        let mut jobs = Vec::new();
        let items: Vec<SnapItem> = due
            .write
            .iter()
            .filter_map(|&id| tabs.get(TabId(id)).map(snap_item))
            .collect();
        if !items.is_empty() {
            self.batches.push_back((items.len(), None));
            self.probe.in_flight += items.len() as u32;
            jobs.push(Out::Job(
                self.job(RecoveryJob::SnapshotBatch { items, now_ms }),
            ));
        }
        if !due.remove.is_empty() {
            self.removals.push_back(due.remove.len());
            jobs.push(Out::Job(self.job(RecoveryJob::Remove { tabs: due.remove })));
        }
        // 件数の上限で退避できないタブがある（W-102：書かずに知らせる）
        if self.schedule.any_over_limit() {
            self.show(messages::NOTICE_W102, messages::w102(), &mut jobs);
        }
        self.apply(due.arm, win);
        self.probe.ui_us_last = started.elapsed().as_micros().min(u32::MAX as u128) as u32;
        jobs
    }

    /// 起動時の確認（R-04、A-003）：最初の描画の後に 1 回だけ、`data_dir()` の解決と `<data>\recovery` の
    /// `stat` を 1 回行う。あれば `Scan` を `Lane::Io` へ（ワーカーはこのとき初めて作られる）。無ければ
    /// 何も作らず確認を終える。
    pub(crate) fn after_first_paint(&mut self) -> Vec<Out> {
        if std::mem::replace(&mut self.probed, true) {
            return Vec::new();
        }
        let present = self.paths.data_dir().is_some_and(|d| {
            self.fs
                .stat(&d.join(RECOVERY_DIR))
                .is_ok_and(|s| s.exists && s.is_dir)
        });
        if present {
            vec![Out::Job(self.job(RecoveryJob::Scan))]
        } else {
            self.probe.scan_done = true;
            Vec::new()
        }
    }

    /// ワーカーの結果（`Notify::Recovery`）。復元の流れの結果は `Out` で返す。
    pub(crate) fn on_note(
        &mut self,
        note: RecoveryNote,
        now: Instant,
        tabs: &mut Tabs,
        win: &dyn Window,
        clock: &dyn Clock,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        match note {
            RecoveryNote::Batch { result, worker_ms } => {
                self.probe.worker_ms_last = worker_ms;
                self.on_batch(result, now, tabs, win, clock, &mut out);
            }
            RecoveryNote::Removed(failed) => {
                let n = self.removals.pop_front().unwrap_or(0);
                let ok = n.saturating_sub(failed);
                self.probe.removes += ok as u64;
                self.set_entries(self.probe.entries.saturating_sub(ok as u32));
            }
            RecoveryNote::Found(res) => self.on_found(res, clock, &mut out),
            RecoveryNote::EntryRead { idx, result } => {
                self.on_entry_read(idx, result, now, tabs, clock, &mut out);
            }
            RecoveryNote::Discarded { ok, .. } => {
                if !ok {
                    out.push(Out::Log(self.log(
                        Level::Error,
                        "restore_failed",
                        clock,
                        None,
                        Some(Detail::Text("discard")),
                    )));
                }
            }
            RecoveryNote::Released => self.probe.scan_done = true,
            // controller が E-901 を出す（ここには来ない）
            RecoveryNote::Panicked => {}
        }
        out
    }

    /// C-003 の答え（tag `RECOVERY_TAG`）。復元する → `ReadEntry`、破棄する → `Discard`、
    /// それ以外（Esc・×・表示の失敗）→ 残りを次の起動へ回して `Release`（S-43）。
    pub(crate) fn dialog_done(
        &mut self,
        result: &DialogResult,
        tabs: &Tabs,
        clock: &dyn Clock,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        let Some(idx) = self.rs.asking.take() else {
            return out;
        };
        let Some(cand) = self.rs.cands.get(idx).cloned() else {
            return out;
        };
        match result {
            DialogResult::Button(BTN_RESTORE) => {
                self.rs.next = idx + 1;
                out.push(Out::Job(self.job(RecoveryJob::ReadEntry { idx, cand })));
            }
            DialogResult::Button(BTN_DISCARD_RESTORE) => {
                self.rs.next = idx + 1;
                self.set_remaining();
                out.push(Out::Job(self.job(RecoveryJob::Discard { idx, cand })));
                self.ask_next(clock, &mut out);
                self.settle(tabs, &mut out);
            }
            _ => {
                self.rs.closing = true;
                self.settle(tabs, &mut out);
            }
        }
        out
    }

    /// 確認が済んでいない候補の数を probe へ。
    fn set_remaining(&mut self) {
        self.probe.candidates = self.rs.cands.len().saturating_sub(self.rs.next) as u32;
    }

    fn recovery_dir(&self) -> PathBuf {
        self.paths.data_dir().unwrap_or_default().join(RECOVERY_DIR)
    }

    fn log(
        &self,
        level: Level,
        event: &'static str,
        clock: &dyn Clock,
        path: Option<PathBuf>,
        detail: Option<Detail>,
    ) -> Record {
        let mut r = Record::new(level, "recovery", event, clock.now_unix_ms());
        r.path = path;
        r.detail = detail;
        r
    }

    /// W-103（復元できない退避内容）の通知とログ。内容・ファイル名は含めない（原則 V）。
    fn invalid(&self, n: u32, dir: PathBuf, clock: &dyn Clock, out: &mut Vec<Out>) {
        out.push(Out::Notice(Notice {
            warning: true,
            id: messages::NOTICE_W103,
            text: messages::w103(n as usize, &dir.to_string_lossy()),
        }));
        out.push(Out::Log(self.log(
            Level::Warn,
            "invalid_entry",
            clock,
            Some(dir),
            Some(Detail::Kv("count", n as u64)),
        )));
    }

    /// 走査の結果。無効があれば先に W-103、候補があれば 1 件目を確認する。
    fn on_found(&mut self, res: ScanResult, clock: &dyn Clock, out: &mut Vec<Out>) {
        if res.invalid > 0 {
            let dir = res
                .invalid_dir
                .clone()
                .unwrap_or_else(|| self.recovery_dir());
            self.invalid(res.invalid, dir, clock, out);
        }
        if res.candidates.is_empty() {
            self.probe.scan_done = true;
            return;
        }
        self.rs = Restore {
            cands: res.candidates,
            ..Restore::default()
        };
        self.set_remaining();
        self.ask_next(clock, out);
    }

    /// 次の候補の C-003 を要求する。無ければ確認を終える（`settle` が続きをする）。
    fn ask_next(&mut self, clock: &dyn Clock, out: &mut Vec<Out>) {
        if self.rs.closing {
            return;
        }
        let idx = self.rs.next;
        let Some(c) = self.rs.cands.get(idx) else {
            self.rs.closing = true;
            return;
        };
        let e = &c.entry;
        let name = e.original_path.as_deref().unwrap_or(&e.display_name);
        let t = clock.local_parts(e.saved_at_ms);
        let time = format!(
            "{:04}/{:02}/{:02} {:02}:{:02}:{:02}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        let spec = messages::c003_task(name, &time, idx + 1, self.rs.cands.len());
        self.rs.asking = Some(idx);
        out.push(Out::Dialog(spec));
    }

    /// 確認を終えたとき：画面側の後始末を 1 回行い、自分側への退避の結果を待つものが無くなったら
    /// `Release`（`Discard` は結果の後に出すので、その後ろに並ぶ）。
    fn settle(&mut self, tabs: &Tabs, out: &mut Vec<Out>) {
        if !self.rs.closing {
            return;
        }
        if !self.rs.ui_done {
            self.rs.ui_done = true;
            // 最後に復元したタブをアクティブにし、起動時の未編集の「無題-1」を閉じる（R-11）
            if let Some(last) = self.rs.last_tab.filter(|&id| tabs.get(id).is_some()) {
                out.push(Out::Activate(last));
                if let Some(t) = tabs.iter().find(|t| t.is_replaceable_startup()) {
                    out.push(Out::CloseTab(t.id));
                }
            }
        }
        if self.rs.awaiting == 0 && !self.rs.released {
            self.rs.released = true;
            self.probe.scan_done = true;
            out.push(Out::Job(self.job(RecoveryJob::Release)));
        }
    }

    /// 読み込みの結果：成功ならタブを作って直ちに自分側へ退避し、続けて次の C-003。
    fn on_entry_read(
        &mut self,
        idx: usize,
        result: Result<Restored, RestoreError>,
        now: Instant,
        tabs: &mut Tabs,
        clock: &dyn Clock,
        out: &mut Vec<Out>,
    ) {
        match result {
            Ok(r) => {
                let id = self.add_tab(r, tabs);
                // 直ちにそのタブだけを自分のフォルダへ退避する（結果で元を破棄する：SCR-007 §5）
                if let Some(tab) = tabs.get(id) {
                    let item = snap_item(tab);
                    self.schedule.on_submitted(id.0, item.rev, now);
                    self.batches.push_back((1, Some(idx)));
                    self.probe.in_flight += 1;
                    self.rs.awaiting += 1;
                    out.push(Out::Job(self.job(RecoveryJob::SnapshotBatch {
                        items: vec![item],
                        now_ms: clock.now_unix_ms(),
                    })));
                }
                self.rs.last_tab = Some(id);
                out.push(Out::TabAdded);
            }
            Err(RestoreError::Invalid) => self.invalid(1, self.recovery_dir(), clock, out),
            Err(RestoreError::Io(e)) => {
                out.push(Out::Log(self.log(
                    Level::Error,
                    "restore_failed",
                    clock,
                    None,
                    Some(Detail::Kv("code", e.code as u64)),
                )));
                self.invalid(1, self.recovery_dir(), clock, out);
            }
        }
        self.set_remaining();
        self.ask_next(clock, out);
        self.settle(tabs, out);
    }

    /// 目録の属性から未保存のタブを作る（Undo は空：A-014、改行・BOM・読み取り専用・基準値を引き継ぐ）。
    /// 元のパスの有無（`missing`）は調べない：ディスクを読み比べない（A-015）。外部の変更・削除は
    /// 保存の前の確認（C-006）と、ウィンドウを前面にしたときの確認に任せる。
    fn add_tab(&self, r: Restored, tabs: &mut Tabs) -> TabId {
        let e = r.entry;
        let new_eol = e.new_eol.unwrap_or(if e.crlf_count > e.lf_count {
            Eol::CrLf
        } else {
            Eol::Lf
        });
        let buffer = Buffer::from_restored(r.text, e.bom, new_eol);
        let baseline = match (e.disk_mtime, e.disk_size) {
            (Some(mtime), Some(size)) => Some(Baseline { mtime, size }),
            _ => None,
        };
        tabs.open_restored(
            e.original_path.map(PathBuf::from),
            buffer,
            e.read_only,
            baseline,
            false,
            &*self.paths,
        )
    }

    fn set_entries(&mut self, n: u32) {
        self.probe.entries = n;
        self.schedule.set_entries(n as usize);
    }

    fn on_batch(
        &mut self,
        result: BatchResult,
        now: Instant,
        tabs: &Tabs,
        win: &dyn Window,
        clock: &dyn Clock,
        out: &mut Vec<Out>,
    ) {
        let (n, restore_idx) = self.batches.pop_front().unwrap_or((0, None));
        self.probe.in_flight = self.probe.in_flight.saturating_sub(n as u32);
        if let Some(t) = self.last_edit_at {
            self.probe.key_to_done_ms_last =
                now.saturating_duration_since(t).as_secs_f32() * 1000.0;
        }
        let failure = self.apply_result(result, now, tabs, win, clock, out);
        if let Some(idx) = restore_idx {
            self.restore_batch_done(idx, failure, tabs, out);
        }
    }

    /// 書き込みの結果を `Schedule`・probe・状態バー・ログへ反映する（ワーカーの結果も、`session_ending` の
    /// 同期の結果も同じ）。戻りは最後の失敗（復元のタブの `Discard` の可否に使う）。
    fn apply_result(
        &mut self,
        result: BatchResult,
        now: Instant,
        tabs: &Tabs,
        win: &dyn Window,
        clock: &dyn Clock,
        out: &mut Vec<Out>,
    ) -> Option<PlatformError> {
        let mut arm = Arm::Keep;
        let mut failure: Option<PlatformError> = None;
        match result {
            BatchResult::Done(outcomes, entries) => {
                self.probe.dir = true;
                self.probe.enabled = true;
                self.set_entries(entries as u32);
                let mut wrote = false;
                for o in outcomes {
                    match o {
                        SnapOutcome::Written { tab_id, rev } => {
                            let cur = tabs.get(TabId(tab_id)).map(|t| t.editor.buffer.revision());
                            arm = self.schedule.on_written(tab_id, rev, cur, now);
                            self.probe.writes += 1;
                            self.failing.remove(&tab_id);
                            wrote = true;
                        }
                        SnapOutcome::Failed { tab_id, err } => {
                            arm = self.schedule.on_failed(tab_id, now);
                            self.probe.failures += 1;
                            self.failing.insert(tab_id);
                            // パスは退避のファイルではなくタブのパス（無題なら無し）。内容は載せない
                            let path = tabs.get(TabId(tab_id)).and_then(|t| t.path.clone());
                            out.push(Out::Log(Self::failure_log(
                                "snapshot_failed",
                                &err,
                                path,
                                clock,
                            )));
                            failure = Some(err);
                        }
                    }
                }
                match &failure {
                    Some(err) => self.show(
                        messages::NOTICE_W104,
                        messages::w104(&messages::cause_text(err.kind, err.code)),
                        out,
                    ),
                    None if wrote => self.clear_own(out),
                    None => {}
                }
            }
            BatchResult::DirFailed(err) => {
                arm = self.schedule.on_dir_failed(now);
                self.probe.failures += 1;
                self.probe.enabled = false;
                let path = Some(self.recovery_dir());
                out.push(Out::Log(Self::failure_log("dir_failed", &err, path, clock)));
                self.show(messages::NOTICE_W101, messages::w101(), out);
                failure = Some(err);
            }
        }
        self.apply(arm, win);
        failure
    }

    /// 失敗のログ（種類とコードだけ。`Detail` は付けない：原則 V）。
    fn failure_log(
        event: &'static str,
        err: &PlatformError,
        path: Option<PathBuf>,
        clock: &dyn Clock,
    ) -> Record {
        let mut r = Record::new(Level::Error, "recovery", event, clock.now_unix_ms());
        r.kind = Some(err.kind);
        r.code = Some(err.code);
        r.path = path;
        r
    }

    /// 状態バーの W-10x を出し、自分の持ち物として覚える。
    fn show(&mut self, id: &'static str, text: String, out: &mut Vec<Out>) {
        self.notice = Some(id);
        out.push(Out::Notice(Notice {
            warning: true,
            id,
            text,
        }));
    }

    /// 自分が出した W-10x を消すよう頼む（表示中でなければ controller は何もしない）。失敗中のタブが
    /// 残っている間と、上限で退避できないタブが残る間の W-102 は消さない。
    fn clear_own(&mut self, out: &mut Vec<Out>) {
        if !self.failing.is_empty() {
            return;
        }
        if self.notice == Some(messages::NOTICE_W102) && self.schedule.any_over_limit() {
            return;
        }
        if let Some(id) = self.notice.take() {
            out.push(Out::ClearNotice(id));
        }
    }

    /// 復元のタブの退避の結果：成功なら元の候補を破棄し、失敗なら元を残す（W-104 は `apply_result` が出す。
    /// SCR-007 §5）。
    fn restore_batch_done(
        &mut self,
        idx: usize,
        failure: Option<PlatformError>,
        tabs: &Tabs,
        out: &mut Vec<Out>,
    ) {
        self.rs.awaiting = self.rs.awaiting.saturating_sub(1);
        if failure.is_none()
            && let Some(cand) = self.rs.cands.get(idx).cloned()
        {
            out.push(Out::Job(self.job(RecoveryJob::Discard { idx, cand })));
        }
        self.settle(tabs, out);
    }

    /// 退避内容の削除（エントリがあれば `Remove`：書き込み中のジョブの後に並ぶので順序は FIFO で守られる）。
    fn forget(&mut self, tab: TabId, out: &mut Vec<Out>) {
        if self.failing.remove(&tab.0) {
            self.clear_own(out);
        }
        if self.schedule.forget(tab.0) {
            self.removals.push_back(1);
            out.push(Out::Job(
                self.job(RecoveryJob::Remove { tabs: vec![tab.0] }),
            ));
        }
    }

    /// 保存の成功（`ApplySaved`）と、競合の再読み込み（単位 #10：M-014 §4.5）。ディスクと同じになった
    /// ので退避内容を消す（R-10）。保存の間に編集が入って未保存のままなら、退避は続ける。
    pub(crate) fn on_saved(&mut self, tab: TabId, tabs: &Tabs) -> Vec<Out> {
        let mut out = Vec::new();
        if tabs.get(tab).is_some_and(Tab::is_dirty) {
            return out;
        }
        self.forget(tab, &mut out);
        out
    }

    /// タブを閉じた（C-004 の「保存せずに閉じる」もここ）：退避内容を消す（R-10）。
    pub(crate) fn on_tab_closed(&mut self, tab: TabId) -> Vec<Out> {
        let mut out = Vec::new();
        self.forget(tab, &mut out);
        out
    }

    /// 終了の前（`workers.shutdown()` の前に出す：R-10、A-005）。未保存が無ければ `Finish{keep:false}`
    /// （フォルダを消す）。あれば、まだ退避していないタブの `SnapshotBatch` → `Finish{keep:true}`（次の起動で
    /// 復元する）。ワーカーが無く未保存も無ければ何も作らない。
    pub(crate) fn before_close(
        &mut self,
        tabs: &Tabs,
        workers: bool,
        now_ms: u64,
        discard: bool,
    ) -> Vec<Job> {
        if std::mem::replace(&mut self.closing, true) {
            return Vec::new();
        }
        let dirty = tabs.iter().any(Tab::is_dirty);
        if !dirty && !workers {
            return Vec::new();
        }
        // 「保存せずに終了」：退避は残さず自分のフォルダを消す（BRL-006）
        if discard {
            return vec![self.job(RecoveryJob::Finish { keep: false })];
        }
        let mut jobs = Vec::new();
        if dirty {
            let items = self.pending_items(tabs);
            if !items.is_empty() {
                self.batches.push_back((items.len(), None));
                self.probe.in_flight += items.len() as u32;
                jobs.push(self.job(RecoveryJob::SnapshotBatch { items, now_ms }));
            }
        }
        jobs.push(self.job(RecoveryJob::Finish { keep: dirty }));
        jobs
    }

    /// 変わっていて未保存のタブの退避の項目（タブの並びの順）。
    fn pending_items(&self, tabs: &Tabs) -> Vec<SnapItem> {
        self.schedule
            .pending_now(&views(tabs))
            .into_iter()
            .filter_map(|id| tabs.get(TabId(id)).map(snap_item))
            .collect()
    }

    /// OS のシャットダウン（`WM_QUERYENDSESSION`：S-29、M-021）。ダイアログは出さず、まだ退避していない
    /// 未保存のタブを **UI スレッドで同期に** 書く（ドキュメント済みの例外）。`Store` のロックはワーカーが
    /// 書き込み中なら終わるまで待つ。結果は通常と同じに反映する。
    pub(crate) fn session_ending(
        &mut self,
        tabs: &Tabs,
        now: Instant,
        win: &dyn Window,
        clock: &dyn Clock,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        let items = self.pending_items(tabs);
        if items.is_empty() {
            return out;
        }
        for it in &items {
            self.schedule.on_submitted(it.tab_id, it.rev, now);
        }
        let store = self.store();
        let result = store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot_batch(items, clock.now_unix_ms());
        self.apply_result(result, now, tabs, win, clock, &mut out);
        out
    }

    /// 測定用：ワーカーでパニックさせるジョブ（`perf_fault` の 2）。
    pub(crate) fn perf_panic_job(&mut self) -> Job {
        self.job(RecoveryJob::PerfPanic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use std::path::Path;

    use crate::controller::AppHandler;
    use crate::workers::{Lane, Notify};
    use ulide_core::errlog::ErrLog;
    use ulide_core::{BufferSnapshot, EditCmd, Eol};
    use ulide_platform::ErrorKind;
    use ulide_platform::clock::UtcClock;
    use ulide_platform::fake::{
        FailOp, FakeFs, FakePaths, FakeRecycle, FakeWindow, RecordingRenderer,
    };
    use ulide_platform::ui::{
        Clause, Composition, DialogRequest, ImeEvent, RectDip, SizeDip, WindowHandler,
    };
    use ulide_ui::{Command, LIGHT};

    const DATA: &str = "C:/d/UltraLightIDE";

    fn setup() -> (AppHandler, FakeWindow, Arc<FakeFs>) {
        let fs = Arc::new(FakeFs::new());
        fs.put_dir("C:/d"); // データ領域の親（`UltraLightIDE` は退避が作る）
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::with_data_dir(DATA)),
            Arc::new(FakeRecycle::new(fs.clone())),
        );
        let w = FakeWindow::default();
        h.resized(&w, SizeDip { w: 800.0, h: 600.0 });
        (h, w, fs)
    }

    /// `set_timer(4, _)` の呼び出し回数。
    fn sets(w: &FakeWindow) -> usize {
        w.timer_log
            .borrow()
            .iter()
            .filter(|t| t.0 == TIMER_SNAPSHOT && t.1)
            .count()
    }

    fn kills(w: &FakeWindow) -> usize {
        w.timer_log
            .borrow()
            .iter()
            .filter(|t| t.0 == TIMER_SNAPSHOT && !t.1)
            .count()
    }

    fn timer4(w: &FakeWindow) -> Option<u32> {
        w.timers
            .borrow()
            .iter()
            .find(|t| t.0 == TIMER_SNAPSHOT)
            .map(|t| t.1)
    }

    fn advance(h: &mut AppHandler, d: Duration) {
        h.state.recovery.skew += d;
    }

    fn probe(h: &AppHandler) -> RecoveryProbe {
        h.state.recovery.probe(&h.state.tabs)
    }

    /// ワーカーの結果が届くまで `notified` を呼ぶ（5 秒で失敗）。
    fn wait(h: &mut AppHandler, w: &FakeWindow, mut cond: impl FnMut(&AppHandler) -> bool) {
        let t = Instant::now();
        while !cond(h) {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "timeout: {:?}",
                h.state.recovery.probe(&h.state.tabs)
            );
            h.notified(w);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn comp(s: &str) -> Composition {
        Composition {
            text: s.to_string(),
            clauses: vec![Clause {
                range: 0..s.len(),
                target: true,
            }],
            cursor: s.len(),
        }
    }

    /// 起動しただけでは何も作らない（RF01 のうち app の範囲）。
    #[test]
    fn startup_creates_no_store_worker_or_timer() {
        let (h, w, fs) = setup();
        assert!(h.state.workers.is_none());
        assert!(h.state.recovery.store.is_none());
        assert_eq!(sets(&w) + kills(&w), 0);
        assert!(fs.writes().is_empty());
        assert!(!probe(&h).armed);
    }

    #[test]
    fn rf02_first_edit_sets_the_timer_once_and_writes_nothing() {
        let (mut h, w, fs) = setup();
        h.char_input(&w, "a");
        assert_eq!(sets(&w), 1);
        assert_eq!(timer4(&w), Some(5000));
        assert!(fs.writes().is_empty());
        assert!(h.state.workers.is_none());
        assert!(probe(&h).armed);
        assert_eq!(probe(&h).pending, 1);
    }

    #[test]
    fn rf03_continued_typing_does_not_rearm() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "a");
        for _ in 0..10 {
            advance(&mut h, Duration::from_millis(300));
            h.char_input(&w, "b");
        }
        assert_eq!(sets(&w), 1, "A-001：張り直さない");
        assert_eq!(h.state.recovery.edit_calls, 11);
    }

    /// 発火：`kill_timer` の後に `SnapshotBatch` が 1 つだけ（1 件）。
    #[test]
    fn rf04_fire_kills_the_timer_and_submits_one_batch() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "a");
        advance(&mut h, Duration::from_secs(5));
        let (now, now_ms) = (h.state.recovery.now(), h.state.now_ms());
        let st = &mut h.state;
        let jobs = st.recovery.on_timer(&w, &st.tabs, now, now_ms);
        assert_eq!(kills(&w), 1);
        assert!(timer4(&w).is_none());
        assert_eq!(jobs.len(), 1);
        let Out::Job(Job::Recovery {
            job: RecoveryJob::SnapshotBatch { items, .. },
            ..
        }) = &jobs[0]
        else {
            panic!("SnapshotBatch expected: {:?}", jobs[0]);
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].snapshot.revision(), items[0].rev);
        assert_eq!(probe(&h).in_flight, 1);
        assert_eq!(probe(&h).timer_fires, 1);
    }

    /// RF06（補強）：`SnapItem` は内容の複製を持たない。`BufferSnapshot` が rope のノードを共有する
    /// （チャンクの先頭アドレスがバッファのスナップショットと一致する）。
    #[test]
    fn snap_item_shares_the_buffer_content_without_copying() {
        let (mut h, w, _fs) = setup();
        let text = "line あいうえお\n".repeat(2000);
        h.char_input(&w, &text);
        let tab = h.state.tabs.active().expect("tab");
        let item = snap_item(tab);
        let theirs = tab.editor.buffer.snapshot();
        let addrs =
            |s: &BufferSnapshot| s.chunks().map(|c| c.as_ptr() as usize).collect::<Vec<_>>();
        assert_eq!(item.snapshot.len(), text.len());
        assert!(!addrs(&item.snapshot).is_empty());
        assert_eq!(
            addrs(&item.snapshot),
            addrs(&theirs),
            "内容を複製していない"
        );
        // タブ → 発火のジョブの `SnapItem` も同じ（余計な複製を作らない）
        advance(&mut h, Duration::from_secs(5));
        let (now, now_ms) = (h.state.recovery.now(), h.state.now_ms());
        let st = &mut h.state;
        let jobs = st.recovery.on_timer(&w, &st.tabs, now, now_ms);
        let Out::Job(Job::Recovery {
            job: RecoveryJob::SnapshotBatch { items, .. },
            ..
        }) = &jobs[0]
        else {
            panic!("SnapshotBatch expected");
        };
        assert_eq!(addrs(&items[0].snapshot), addrs(&theirs));
    }

    /// 期限前の発火は書かずに残りで張り直す（ワーカーも作らない）。
    #[test]
    fn early_fire_rearms_without_submitting() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "a");
        advance(&mut h, Duration::from_secs(2));
        h.timer(&w, TIMER_SNAPSHOT);
        assert!(h.state.workers.is_none());
        let ms = timer4(&w).expect("rearmed");
        assert!((2900..=3000).contains(&ms), "{ms}");
    }

    /// 発火 → 書き込み → 結果（RF04 の通しと RF05）：`writes=1`・`pending=0`・タイマー無し。
    #[test]
    fn rf05_written_clears_pending_and_leaves_no_timer() {
        let (mut h, w, fs) = setup();
        h.char_input(&w, "hello");
        advance(&mut h, Duration::from_secs(5));
        h.timer(&w, TIMER_SNAPSHOT);
        assert!(h.state.workers.as_ref().unwrap().is_started(Lane::Io));
        wait(&mut h, &w, |h| probe(h).writes == 1);
        let p = probe(&h);
        assert_eq!((p.writes, p.pending, p.in_flight, p.failures), (1, 0, 0, 0));
        assert_eq!(p.entries, 1);
        assert!(p.dir && p.enabled && !p.armed);
        assert!(timer4(&w).is_none());
        // 退避のファイルはデータ領域の下にだけ作る
        let data = std::path::Path::new(DATA);
        assert!(!fs.writes().is_empty());
        assert!(fs.writes().iter().all(|f| f.path.starts_with(data)));
    }

    /// 退避の後に 60 秒：タイマーもジョブも無い（AC-009 の論理）。
    #[test]
    fn rf06_idle_after_a_snapshot_does_nothing() {
        let (mut h, w, fs) = setup();
        h.char_input(&w, "hello");
        advance(&mut h, Duration::from_secs(5));
        h.timer(&w, TIMER_SNAPSHOT);
        wait(&mut h, &w, |h| probe(h).writes == 1);
        let (writes, logs) = (fs.writes().len(), w.timer_log.borrow().len());
        advance(&mut h, Duration::from_secs(60));
        h.notified(&w);
        assert_eq!(fs.writes().len(), writes);
        assert_eq!(w.timer_log.borrow().len(), logs);
        assert!(timer4(&w).is_none());
        assert_eq!(probe(&h).writes, 1);
    }

    /// 書き込み中に入力 → 古い `rev` の結果：`pending=1` で ≈5 秒に張り直す。
    #[test]
    fn rf07_edit_during_write_keeps_pending_and_rearms() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "hello");
        advance(&mut h, Duration::from_secs(5));
        h.timer(&w, TIMER_SNAPSHOT);
        h.char_input(&w, "!"); // 結果を処理する前の編集
        wait(&mut h, &w, |h| probe(h).writes == 1);
        let p = probe(&h);
        assert_eq!((p.pending, p.in_flight), (1, 0));
        let ms = timer4(&w).expect("rearmed");
        assert!((4000..=5000).contains(&ms), "{ms}");
    }

    /// 新規の無題のタブ：`original_path=None`・`new_file=true`・表示名「無題-n」。
    #[test]
    fn rf16_untitled_tab_meta() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "x");
        let item = snap_item(h.state.tabs.active().unwrap());
        assert_eq!(item.meta.original_path, None);
        assert!(item.meta.new_file);
        assert_eq!(item.meta.display_name, "無題-1");
        assert!(!item.meta.read_only);
        assert_eq!(item.meta.new_eol, Eol::Lf);
        assert_eq!((item.meta.lf_count, item.meta.crlf_count), (0, 0));
        assert!(item.meta.baseline.is_none());
    }

    /// IME の変換中の文字の更新：タイマー・退避の状態は変わらない（A-013）。確定で初めて編集になる。
    #[test]
    fn rf20_ime_composition_is_not_an_edit() {
        let (mut h, w, _fs) = setup();
        h.ime(&w, ImeEvent::Composition(comp("に")));
        h.ime(&w, ImeEvent::Composition(comp("にほ")));
        assert_eq!(h.state.recovery.edit_calls, 0);
        assert_eq!(sets(&w), 0);
        assert_eq!(probe(&h).pending, 0);
        h.ime(&w, ImeEvent::Commit("日本".into()));
        h.ime(&w, ImeEvent::End);
        assert_eq!(h.state.recovery.edit_calls, 1);
        assert_eq!(sets(&w), 1);
    }

    /// 「すべて置換」は 1 回の編集（`on_edit` 1 回）。
    #[test]
    fn rf21_replace_all_is_one_edit() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "a a a");
        let before = h.state.recovery.edit_calls;
        h.edit(
            EditCmd::ReplaceRanges {
                ranges: vec![0..1, 2..3, 4..5],
                text: "bb".into(),
            },
            &w,
        );
        assert_eq!(h.state.recovery.edit_calls, before + 1);
        assert_eq!(sets(&w), 1);
    }

    /// 読み取り専用のタブへの入力（拒否される）：退避の状態は変わらない。
    #[test]
    fn rf22_rejected_read_only_edit_is_not_an_edit() {
        let (mut h, w, _fs) = setup();
        h.state.tabs.active_mut().unwrap().editor.read_only = true;
        h.char_input(&w, "a");
        assert_eq!(h.state.recovery.edit_calls, 0);
        assert_eq!(sets(&w), 0);
        assert_eq!(probe(&h).pending, 0);
    }

    /// 未保存でなくなったタブの発火は書かずにエントリを消す（`Remove`）。
    #[test]
    fn timer_for_a_clean_tab_with_an_entry_submits_remove() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "a");
        advance(&mut h, Duration::from_secs(5));
        h.timer(&w, TIMER_SNAPSHOT);
        wait(&mut h, &w, |h| probe(h).writes == 1);
        // 保存済みの状態に戻った（Undo など）ことにして、次の発火で `Remove`
        let id = h.state.tabs.active_id().unwrap();
        let now = h.state.recovery.now();
        h.state.recovery.on_edited(id, now, &w);
        let t = h.state.tabs.active_mut().unwrap();
        t.saved_state = t.editor.undo.state_id();
        advance(&mut h, Duration::from_secs(5));
        h.timer(&w, TIMER_SNAPSHOT);
        wait(&mut h, &w, |h| probe(h).removes == 1);
        assert_eq!(probe(&h).entries, 0);
    }

    // ---- 復元の流れ（US2：RF01・RF30〜RF46）------------------------------------------------------

    /// 2023/11/14 22:13:20 UTC（`UtcClock` の現地時刻は UTC）。
    const T0: u64 = 1_700_000_000_000;
    const T0_TEXT: &str = "2023/11/14 22:13:20";

    fn paint(h: &mut AppHandler, w: &FakeWindow) {
        let mut r = RecordingRenderer::new();
        let dirty = RectDip {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
        };
        h.paint(w, &mut r, dirty);
    }

    fn recovery_root() -> PathBuf {
        PathBuf::from(DATA).join("recovery")
    }

    /// 退避の跡の候補 1 件（`path` が `None` なら新規の無題）。
    fn cand(tab: u32, text: &str, path: Option<&str>) -> SnapItem {
        let name = path
            .and_then(|p| p.rsplit('/').next())
            .unwrap_or("無題-1")
            .to_owned();
        SnapItem {
            tab_id: tab,
            rev: u64::from(tab),
            snapshot: Buffer::from_restored(text.to_owned(), true, Eol::CrLf).snapshot(),
            meta: EntryMeta {
                original_path: path.map(str::to_owned),
                display_name: name,
                lf_count: 0,
                crlf_count: 0,
                new_eol: Eol::CrLf,
                new_file: path.is_none(),
                read_only: false,
                baseline: path.map(|_| Baseline { mtime: 5, size: 7 }),
            },
        }
    }

    /// 異常終了したウィンドウの跡（別の `Store` が書き、ロックを閉じて終わった状態）。フォルダを返す。
    fn crash(fs: &Arc<FakeFs>, at_ms: u64, items: Vec<SnapItem>) -> PathBuf {
        let mut st = Store::new(fs.clone(), Some(PathBuf::from(DATA)), "test");
        assert!(matches!(
            st.snapshot_batch(items, at_ms),
            BatchResult::Done(..)
        ));
        let dir = recovery_root().join(st.instance_id().unwrap());
        st.finish(true);
        dir
    }

    /// 候補の組を、古い順に並べて（作るのは逆順）退避の跡にする。戻りはフォルダ（古い順）。
    fn crash_all(fs: &Arc<FakeFs>, items: Vec<SnapItem>) -> Vec<PathBuf> {
        let n = items.len();
        let mut dirs: Vec<(usize, PathBuf)> = items
            .into_iter()
            .enumerate()
            .rev()
            .map(|(i, it)| (i, crash(fs, T0 + i as u64 * 1000, vec![it])))
            .collect();
        dirs.sort_by_key(|d| d.0);
        assert_eq!(dirs.len(), n);
        dirs.into_iter().map(|d| d.1).collect()
    }

    /// 要求された C-003（tag 15）。
    fn asks(w: &FakeWindow) -> Vec<TaskSpec> {
        w.dialogs
            .borrow()
            .iter()
            .filter_map(|d| match d {
                DialogRequest::Task { spec, tag } if *tag == RECOVERY_TAG => Some(spec.clone()),
                _ => None,
            })
            .collect()
    }

    fn answer(h: &mut AppHandler, w: &FakeWindow, r: DialogResult) {
        h.dialog_done(w, RECOVERY_TAG, r);
    }

    fn wait_for(h: &mut AppHandler, w: &FakeWindow, what: &str, mut cond: impl FnMut() -> bool) {
        let t = Instant::now();
        while !cond() {
            assert!(t.elapsed() < Duration::from_secs(5), "timeout: {what}");
            h.notified(w);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// 起動 → 最初の描画 → 1 件目の C-003 まで。
    fn start(items: Vec<SnapItem>) -> (AppHandler, FakeWindow, Arc<FakeFs>, Vec<PathBuf>) {
        let (mut h, w, fs) = setup();
        let dirs = crash_all(&fs, items);
        paint(&mut h, &w);
        wait_for(&mut h, &w, "C-003", || asks(&w).len() == 1);
        (h, w, fs, dirs)
    }

    fn tab_named<'a>(h: &'a AppHandler, name: &str) -> &'a Tab {
        h.state
            .tabs
            .iter()
            .find(|t| t.display().name == name)
            .unwrap_or_else(|| panic!("tab {name}"))
    }

    fn notice_id(h: &AppHandler) -> Option<&'static str> {
        h.state.shell.notice_id()
    }

    /// RF01：起動 → 最初の描画。`FakeFs` の呼び出しは `stat` の 1 回だけ。ワーカーもタイマーも無い。
    #[test]
    fn rf01_startup_stats_once_after_first_paint_and_nothing_else() {
        let (mut h, w, fs) = setup();
        assert!(fs.stat_threads().is_empty(), "描画の前は何も呼ばない");
        paint(&mut h, &w);
        paint(&mut h, &w); // 描画は何度来ても確認は 1 回
        assert_eq!(fs.stat_threads().len(), 1);
        assert_eq!(fs.list_calls(), 0);
        assert!(fs.writes().is_empty());
        assert!(fs.op_calls().is_empty());
        assert!(fs.appended().is_empty());
        assert!(h.state.workers.is_none());
        assert!(h.state.recovery.store.is_none());
        assert_eq!(sets(&w) + kills(&w), 0);
        assert!(probe(&h).scan_done, "跡が無ければ確認は終わり");
        assert!(w.dialogs.borrow().is_empty());
    }

    /// RF30：最初の描画で `recovery` があると `Scan` が `Lane::Io` へ（ワーカーはこのとき初めて作られる）。
    #[test]
    fn rf30_present_recovery_dir_submits_scan_on_io() {
        let (mut h, w, fs) = setup();
        fs.put_dir(recovery_root());
        assert!(h.state.workers.is_none());
        paint(&mut h, &w);
        assert!(h.state.workers.as_ref().unwrap().is_started(Lane::Io));
        assert!(!probe(&h).scan_done, "結果が来るまでは確認中");
        wait(&mut h, &w, |h| probe(h).scan_done);
        assert!(fs.list_calls() >= 1, "走査が recovery を列挙した");
        assert!(asks(&w).is_empty(), "候補が無ければ確認は出ない");
    }

    /// RF31：`Found`（候補 3、古い順）→ 1 件目の C-003 を 1 つ。`（1/3 件目）`・ローカル時刻の `yyyy/MM/dd HH:mm:ss`。
    #[test]
    fn rf31_found_asks_the_oldest_first_with_local_time() {
        let (h, w, _fs, _dirs) = start(vec![
            cand(1, "one", Some("C:/w/a.rs")),
            cand(1, "two", Some("C:/w/b.rs")),
            cand(1, "three", Some("C:/w/c.rs")),
        ]);
        let a = asks(&w);
        assert_eq!(a.len(), 1);
        assert!(a[0].content.contains("C:/w/a.rs"), "{}", a[0].content);
        assert!(
            a[0].content
                .contains(&format!("退避日時：{T0_TEXT}（1/3 件目）")),
            "{}",
            a[0].content
        );
        assert_eq!(probe(&h).candidates, 3);
        assert_eq!(w.dialogs.borrow().last().unwrap().tag(), RECOVERY_TAG);
        assert_eq!(h.probe_doc().unwrap().dialog, Some("C-003"));
    }

    /// RF32：復元する（121）→ `ReadEntry{0}`（古い順の 1 件目の内容でタブができる）。
    #[test]
    fn rf32_restore_reads_the_first_candidate() {
        let (mut h, w, _fs, _dirs) = start(vec![
            cand(1, "old\r\n", Some("C:/w/a.rs")),
            cand(1, "new\r\n", Some("C:/w/b.rs")),
        ]);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait(&mut h, &w, |h| h.state.tabs.len() == 2);
        assert!(
            h.state
                .tabs
                .iter()
                .any(|t| t.path.as_deref() == Some(Path::new("C:/w/a.rs")))
        );
        assert!(
            !h.state
                .tabs
                .iter()
                .any(|t| t.path.as_deref() == Some(Path::new("C:/w/b.rs")))
        );
    }

    /// RF33：`EntryRead(Ok)` → 内容・BOM・改行・基準値を引き継いだ未保存のタブ（Undo は空）。直ちに
    /// 自分側へ退避し、続けて 2 件目の C-003。
    #[test]
    fn rf33_entry_read_builds_a_dirty_tab_then_snapshots_and_asks_next() {
        let (mut h, w, _fs, _dirs) = start(vec![
            cand(1, "alpha\r\nbeta\r\n", Some("C:/w/a.rs")),
            cand(1, "second", Some("C:/w/b.rs")),
        ]);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait(&mut h, &w, |h| h.state.tabs.len() == 2);
        // 退避の依頼はタブを作った直後（結果が来ていれば writes、まだなら in_flight）
        let p = probe(&h);
        assert_eq!(p.in_flight + p.writes as u32, 1, "{p:?}");
        let t = tab_named(&h, "a.rs");
        assert_eq!(t.path.as_deref(), Some(Path::new("C:/w/a.rs")));
        assert_eq!(
            t.editor.buffer.snapshot().to_bytes(),
            b"\xEF\xBB\xBFalpha\r\nbeta\r\n"
        );
        assert!(t.editor.buffer.bom());
        assert_eq!(t.editor.buffer.new_eol(), Eol::CrLf);
        assert_eq!(t.baseline, Some(Baseline { mtime: 5, size: 7 }));
        assert!(t.is_dirty());
        assert_eq!(t.editor.undo.undo_len(), 0);
        assert!(!t.editor.read_only);
        assert_eq!(h.state.tabs.active_id(), Some(t.id));
        // 続けて 2 件目（自分側への退避の完了は待たない）
        wait_for(&mut h, &w, "C-003 2/2", || asks(&w).len() == 2);
        assert!(asks(&w)[1].content.contains("（2/2 件目）"));
        assert_eq!(probe(&h).candidates, 1);
    }

    /// RF34：自分側への退避が書けたら元の候補を破棄する（`Discard`）。
    #[test]
    fn rf34_written_discards_the_original() {
        let (mut h, w, fs, dirs) = start(vec![cand(1, "x", Some("C:/w/a.rs"))]);
        let original = dirs[0].join("tab-1.bin");
        assert!(fs.exists(&original));
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "discard", || !fs.exists(&original));
        assert_eq!(probe(&h).writes, 1);
        // 全件の後の Release で、空になったフォルダも消える
        wait_for(&mut h, &w, "release", || !fs.exists(&dirs[0]));
    }

    /// RF35：自分側への退避が失敗したら `Discard` を出さず（元を残す）、W-104。
    #[test]
    fn rf35_failed_snapshot_keeps_the_original_and_shows_w104() {
        let (mut h, w, fs, dirs) = start(vec![cand(1, "x", Some("C:/w/a.rs"))]);
        fs.fail_next(FailOp::WriteParts, ErrorKind::DiskFull);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait(&mut h, &w, |h| notice_id(h) == Some("W-104"));
        assert!(
            h.state
                .shell
                .notice_text()
                .unwrap()
                .contains("ディスクの空き容量が不足しています。")
        );
        assert_eq!(probe(&h).failures, 1);
        // 元は残る（目録のエントリも内容も）。Release は元のフォルダを消さない
        wait_for(&mut h, &w, "release", || {
            !fs.is_locked(&dirs[0].join("lock"))
        });
        assert!(fs.exists(&dirs[0].join("tab-1.bin")));
        assert!(fs.exists(&dirs[0].join("manifest.toml")));
    }

    /// RF36：`EntryRead(Err(Invalid))` → タブを作らず W-103（1 件・フォルダ）、ログ `recovery invalid_entry`、
    /// 次の C-003。
    #[test]
    fn rf36_invalid_entry_shows_w103_logs_and_asks_next() {
        let fs = Arc::new(FakeFs::new());
        fs.put_dir("C:/d");
        let log = Arc::new(ErrLog::new(fs.clone(), || {
            Some(PathBuf::from("C:/d/UltraLightIDE/logs"))
        }));
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            Arc::new(FakePaths::with_data_dir(DATA)),
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_errlog(log.clone())
        .with_clock(Arc::new(UtcClock));
        let w = FakeWindow::default();
        h.resized(&w, SizeDip { w: 800.0, h: 600.0 });
        let dirs = crash_all(
            &fs,
            vec![
                cand(1, "aaaa", Some("C:/w/a.rs")),
                cand(1, "bbbb", Some("C:/w/b.rs")),
            ],
        );
        // 内容を同じ大きさの別の内容にする（ハッシュが合わない）
        fs.put(dirs[0].join("tab-1.bin"), "xxxx");
        paint(&mut h, &w);
        wait_for(&mut h, &w, "C-003", || asks(&w).len() == 1);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "next", || asks(&w).len() == 2);
        assert_eq!(h.state.tabs.len(), 1, "タブを作らない");
        assert_eq!(notice_id(&h), Some("W-103"));
        let text = h.state.shell.notice_text().unwrap();
        assert!(
            text.contains("（1 件）") && text.contains("recovery"),
            "{text}"
        );
        assert!(asks(&w)[1].content.contains("（2/2 件目）"));
        assert!(fs.exists(&dirs[0].join("tab-1.bin")), "ファイルは残す");
        log.flush(Duration::from_millis(500));
        let lines = fs.appended().join("");
        assert!(
            lines.contains("WARN [recovery] invalid_entry"),
            "log: {lines}"
        );
        assert!(!lines.contains("xxxx"), "内容は書かない");
    }

    /// RF37：破棄する（122）→ `Discard{idx}`、次の C-003（タブは作らない）。
    #[test]
    fn rf37_discard_removes_the_candidate_and_asks_next() {
        let (mut h, w, fs, dirs) = start(vec![
            cand(1, "aaaa", Some("C:/w/a.rs")),
            cand(1, "bbbb", Some("C:/w/b.rs")),
        ]);
        answer(&mut h, &w, DialogResult::Button(BTN_DISCARD_RESTORE));
        assert_eq!(asks(&w).len(), 2, "次の確認は破棄の完了を待たず出る");
        assert!(asks(&w)[1].content.contains("（2/2 件目）"));
        wait_for(&mut h, &w, "discard", || {
            !fs.exists(&dirs[0].join("tab-1.bin"))
        });
        assert_eq!(h.state.tabs.len(), 1);
        assert!(fs.exists(&dirs[1].join("tab-1.bin")), "2 件目は残る");
        assert_eq!(probe(&h).candidates, 1);
    }

    /// RF38：Esc（取り消し）→ 残りを出さず `Release`。`Discard` は 0（次の起動へ残す：S-43）。
    #[test]
    fn rf38_cancel_releases_and_keeps_everything() {
        for result in [
            DialogResult::Cancelled,
            DialogResult::Button(messages::BTN_CANCEL),
        ] {
            let (mut h, w, fs, dirs) = start(vec![
                cand(1, "aaaa", Some("C:/w/a.rs")),
                cand(1, "bbbb", Some("C:/w/b.rs")),
            ]);
            assert!(fs.is_locked(&dirs[0].join("lock")), "走査で確保している");
            answer(&mut h, &w, result);
            wait_for(&mut h, &w, "release", || {
                dirs.iter().all(|d| !fs.is_locked(&d.join("lock")))
            });
            assert_eq!(asks(&w).len(), 1, "残りは出さない");
            assert_eq!(h.state.tabs.len(), 1);
            for d in &dirs {
                assert!(fs.exists(&d.join("tab-1.bin")), "Discard は 0");
                assert!(fs.exists(&d.join("manifest.toml")));
            }
            assert!(probe(&h).scan_done);
            assert_eq!(probe(&h).candidates, 2);
        }
    }

    /// RF39：全件を復元した後、`Release`・最後に復元したタブがアクティブ・未編集の「無題-1」が閉じる。
    #[test]
    fn rf39_after_the_last_entry_release_activate_last_and_close_startup() {
        let (mut h, w, fs, dirs) = start(vec![
            cand(1, "one", Some("C:/w/a.rs")),
            cand(1, "two", Some("C:/w/b.rs")),
            cand(1, "three", Some("C:/w/c.rs")),
        ]);
        let startup = h.state.tabs.active_id().unwrap();
        for i in 0..3 {
            wait_for(&mut h, &w, "C-003", || asks(&w).len() == i + 1);
            answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
            wait(&mut h, &w, |h| h.state.tabs.len() >= (2 + i).min(3));
        }
        wait(&mut h, &w, |h| h.state.tabs.get(startup).is_none());
        assert_eq!(h.state.tabs.len(), 3);
        assert_eq!(h.state.tabs.active().unwrap().display().name, "c.rs");
        assert_eq!(asks(&w).len(), 3);
        for d in &dirs {
            wait_for(&mut h, &w, "released", || !fs.exists(d));
        }
        assert!(probe(&h).scan_done);
        assert_eq!(probe(&h).candidates, 0);
        assert!(h.state.tabs.iter().all(|t| t.is_dirty()));
    }

    /// RF40：起動時の「無題-1」に入力済みなら閉じない。
    #[test]
    fn rf40_edited_startup_tab_is_kept() {
        let (mut h, w, fs) = setup();
        let dirs = crash_all(&fs, vec![cand(1, "one", Some("C:/w/a.rs"))]);
        h.char_input(&w, "x");
        paint(&mut h, &w);
        wait_for(&mut h, &w, "C-003", || asks(&w).len() == 1);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "released", || !fs.exists(&dirs[0]));
        assert_eq!(h.state.tabs.len(), 2);
        let startup = tab_named(&h, "無題-1");
        assert_eq!(startup.editor.buffer.snapshot().to_bytes(), b"x");
        assert_eq!(h.state.tabs.active().unwrap().display().name, "a.rs");
    }

    /// RF41：同じ元のパスの 2 件を両方復元 → 2 つ目は `path=None`、表示名「a.rs（復元）」（S-42）。
    #[test]
    fn rf41_same_original_path_restores_as_a_copy() {
        let (mut h, w, fs, dirs) = start(vec![
            cand(1, "first", Some("C:/w/a.rs")),
            cand(1, "second", Some("C:/w/a.rs")),
        ]);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "C-003 2/2", || asks(&w).len() == 2);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        for d in &dirs {
            wait_for(&mut h, &w, "released", || !fs.exists(d));
        }
        assert_eq!(h.state.tabs.len(), 2);
        let first = h
            .state
            .tabs
            .iter()
            .find(|t| t.path.is_some())
            .expect("path つき");
        assert_eq!(
            first.editor.buffer.snapshot().to_bytes(),
            b"\xEF\xBB\xBFfirst"
        );
        let copy = tab_named(&h, "a.rs（復元）");
        assert!(copy.path.is_none());
        assert_eq!(
            copy.editor.buffer.snapshot().to_bytes(),
            b"\xEF\xBB\xBFsecond"
        );
        assert!(copy.is_dirty());
    }

    /// RF42：新規の候補（`original_path` なし）→ 新しい無題の番号のタブ、未保存。
    #[test]
    fn rf42_new_file_candidate_gets_a_new_untitled_number() {
        let (mut h, w, fs, dirs) = start(vec![cand(1, "scratch", None)]);
        let c = &asks(&w)[0].content;
        assert!(c.contains("無題-1"), "{c}");
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "released", || !fs.exists(&dirs[0]));
        assert_eq!(h.state.tabs.len(), 1, "未編集の無題-1 は閉じる");
        let t = h.state.tabs.active().unwrap();
        assert_eq!(t.display().name, "無題-2");
        assert!(t.path.is_none() && t.is_dirty());
        assert_eq!(t.baseline, None);
    }

    /// RF43：`read_only=true` の候補 → 読み取り専用のタブ。
    #[test]
    fn rf43_read_only_candidate_is_read_only() {
        let mut it = cand(1, "ro", Some("C:/w/a.rs"));
        it.meta.read_only = true;
        let (mut h, w, fs, dirs) = start(vec![it]);
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "released", || !fs.exists(&dirs[0]));
        let t = tab_named(&h, "a.rs");
        assert!(t.editor.read_only);
        assert!(t.is_dirty());
    }

    /// RF44：復元したタブを保存する（ディスクの値が `disk_mtime` と違う）→ 既存の C-006（tag 6）が出る。
    #[test]
    fn rf44_saving_a_restored_tab_asks_c006_when_the_disk_changed() {
        let (mut h, w, fs, dirs) = start(vec![cand(1, "mine", Some("C:/w/a.rs"))]);
        fs.put("C:/w/a.rs", "someone else wrote a longer file");
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "released", || !fs.exists(&dirs[0]));
        w.dialogs.borrow_mut().clear();
        h.dispatch(Command::FileSave, &w);
        wait_for(&mut h, &w, "C-006", || {
            w.dialogs.borrow().iter().any(|d| d.tag() == 6)
        });
        assert_eq!(h.probe_doc().unwrap().dialog, Some("C-006"));
        assert_eq!(
            fs.get(Path::new("C:/w/a.rs")).unwrap(),
            b"someone else wrote a longer file",
            "確認の前は書かない"
        );
    }

    /// RF45：`Found` の `invalid=2`（候補 0）→ ダイアログなし、W-103（2 件）。
    #[test]
    fn rf45_invalid_only_shows_w103_without_dialog() {
        let (mut h, w, fs) = setup();
        h.on_notify(
            Notify::Recovery(RecoveryNote::Found(ScanResult {
                candidates: Vec::new(),
                invalid: 2,
                invalid_dir: Some(PathBuf::from(r"C:\d\UltraLightIDE\recovery\X")),
            })),
            &w,
        );
        assert!(w.dialogs.borrow().is_empty());
        assert_eq!(notice_id(&h), Some("W-103"));
        let text = h.state.shell.notice_text().unwrap();
        assert!(
            text.contains("（2 件）") && text.contains(r"recovery\X"),
            "{text}"
        );
        assert!(probe(&h).scan_done);
        assert!(fs.writes().is_empty());
    }

    /// 無効なフォルダと有効な候補があるとき、W-103 を先に出してから最初の C-003。
    #[test]
    fn invalid_folder_notice_comes_before_the_first_c003() {
        let (mut h, w, fs) = setup();
        let dirs = crash_all(
            &fs,
            vec![
                cand(1, "aaaa", Some("C:/w/a.rs")),
                cand(1, "bbbb", Some("C:/w/b.rs")),
            ],
        );
        fs.put(
            dirs[1].join("manifest.toml"),
            "this is not a manifest\n\u{0}",
        );
        paint(&mut h, &w);
        wait_for(&mut h, &w, "C-003", || asks(&w).len() == 1);
        assert_eq!(notice_id(&h), Some("W-103"));
        assert!(h.state.shell.notice_text().unwrap().contains("（1 件）"));
        assert!(asks(&w)[0].content.contains("（1/1 件目）"));
    }

    /// RF46：元のパスが無くても、`missing` は立てず通常のパスつきタブで開く（A-015：ディスクを読み比べない。
    /// 削除は前面に戻ったときの確認が拾う）。
    #[test]
    fn rf46_missing_original_opens_as_a_normal_path_tab() {
        let (mut h, w, fs, dirs) = start(vec![cand(1, "gone", Some("C:/w/gone.rs"))]);
        assert!(!fs.exists(Path::new("C:/w/gone.rs")));
        answer(&mut h, &w, DialogResult::Button(BTN_RESTORE));
        wait_for(&mut h, &w, "released", || !fs.exists(&dirs[0]));
        let t = tab_named(&h, "gone.rs");
        assert_eq!(t.path.as_deref(), Some(Path::new("C:/w/gone.rs")));
        assert!(!t.missing);
        assert!(t.is_dirty());
    }

    /// C-003 の表示中に別のダイアログが要求されても、要求の順（FIFO）は崩れない。
    #[test]
    fn c003_keeps_the_dialog_fifo_order() {
        let (mut h, w, _fs, _dirs) = start(vec![
            cand(1, "aaaa", Some("C:/w/a.rs")),
            cand(1, "bbbb", Some("C:/w/b.rs")),
        ]);
        h.dispatch(Command::FileOpen, &w);
        answer(&mut h, &w, DialogResult::Button(BTN_DISCARD_RESTORE));
        let tags: Vec<u32> = w.dialogs.borrow().iter().map(|d| d.tag()).collect();
        assert_eq!(tags, vec![RECOVERY_TAG, 1, RECOVERY_TAG]);
        assert!(h.has_dialog(1) && h.has_dialog(RECOVERY_TAG));
    }

    // ---- 削除・終了・失敗の扱い（US3・US4・US8：RF08〜RF19、LG04）---------------------------------

    use crate::file_flow::{CLOSE_CONFIRM_TAG, FlowIn, OpenFrom};

    /// 退避のログ付きのハンドラー（ログは `FakeFs` に追記する。本物の `%LOCALAPPDATA%` には触れない）。
    fn build(paths: Arc<FakePaths>) -> (AppHandler, FakeWindow, Arc<FakeFs>, Arc<ErrLog>) {
        let fs = Arc::new(FakeFs::new());
        fs.put_dir("C:/d");
        let log = Arc::new(ErrLog::new(fs.clone(), || {
            Some(PathBuf::from("C:/d/UltraLightIDE/logs"))
        }));
        let mut h = AppHandler::new(
            &LIGHT,
            fs.clone(),
            paths,
            Arc::new(FakeRecycle::new(fs.clone())),
        )
        .with_errlog(log.clone())
        .with_clock(Arc::new(UtcClock));
        let w = FakeWindow::default();
        h.resized(&w, SizeDip { w: 800.0, h: 600.0 });
        (h, w, fs, log)
    }

    fn setup_log() -> (AppHandler, FakeWindow, Arc<FakeFs>, Arc<ErrLog>) {
        build(Arc::new(FakePaths::with_data_dir(DATA)))
    }

    /// ログの全文（書き終えるまで待つ）。
    fn log_text(fs: &FakeFs, log: &ErrLog) -> String {
        log.flush(Duration::from_millis(500));
        fs.appended().join("")
    }

    /// `path` を開いてアクティブにする（読み込みの完了まで）。
    fn open_path(h: &mut AppHandler, w: &FakeWindow, path: &str) {
        h.flow_in(FlowIn::CmdOpenPath(PathBuf::from(path), OpenFrom::Perf), w);
        wait(h, w, |h| {
            h.state
                .tabs
                .active()
                .is_some_and(|t| t.path.as_deref() == Some(Path::new(path)))
        });
    }

    /// 最後の編集から 5 秒進めて発火させる。
    fn fire(h: &mut AppHandler, w: &FakeWindow) {
        advance(h, Duration::from_secs(5));
        h.timer(w, TIMER_SNAPSHOT);
    }

    /// 自分の退避のフォルダ（最初の書き込みの後）。
    fn own_dir(h: &AppHandler) -> PathBuf {
        let store = h.state.recovery.store.as_ref().expect("store");
        let id = store
            .lock()
            .unwrap()
            .instance_id()
            .expect("folder")
            .to_owned();
        recovery_root().join(id)
    }

    /// 終了の後に残っている退避のフォルダ（`recovery` の下の唯一のフォルダ）。
    fn kept_dir(fs: &FakeFs) -> PathBuf {
        let mut names = Vec::new();
        fs.list_dir(&recovery_root(), &mut |es| {
            names.extend(es.into_iter().map(|e| e.name));
        })
        .expect("recovery");
        assert_eq!(names.len(), 1, "{names:?}");
        recovery_root().join(&names[0])
    }

    fn bin(h: &AppHandler, tab: TabId) -> PathBuf {
        own_dir(h).join(format!("tab-{}.bin", tab.0))
    }

    fn rjobs(out: &[Out]) -> Vec<&RecoveryJob> {
        out.iter()
            .filter_map(|o| match o {
                Out::Job(Job::Recovery { job, .. }) => Some(job),
                _ => None,
            })
            .collect()
    }

    fn jobs_of(jobs: &[Job]) -> Vec<&RecoveryJob> {
        jobs.iter()
            .filter_map(|j| match j {
                Job::Recovery { job, .. } => Some(job),
                _ => None,
            })
            .collect()
    }

    /// 最初の入力 → 退避まで（`writes==1`）。アクティブなタブの ID を返す。
    fn snapshotted(h: &mut AppHandler, w: &FakeWindow, text: &str) -> TabId {
        h.char_input(w, text);
        let id = h.state.tabs.active_id().unwrap();
        let before = probe(h).writes;
        fire(h, w);
        wait(h, w, |h| probe(h).writes == before + 1);
        id
    }

    fn log_lines(text: &str, needle: &str) -> usize {
        text.lines().filter(|l| l.contains(needle)).count()
    }

    /// RF08：保存（`ApplySaved`）→ `Remove{[id]}`、`entries=0`、退避のファイルも消える。
    #[test]
    fn rf08_save_removes_the_entry() {
        let (mut h, w, fs) = setup();
        fs.put("C:/w/a.rs", "a");
        open_path(&mut h, &w, "C:/w/a.rs");
        let id = snapshotted(&mut h, &w, "x");
        assert_eq!(probe(&h).entries, 1);
        assert!(fs.exists(&bin(&h, id)));
        h.dispatch(Command::FileSave, &w);
        wait(&mut h, &w, |h| probe(h).removes == 1);
        assert_eq!(probe(&h).entries, 0);
        assert!(!fs.exists(&bin(&h, id)));
        assert!(!h.state.tabs.get(id).unwrap().is_dirty());
    }

    /// RF08（`on_saved` の戻り）：エントリがあれば `Remove{[id]}` を 1 つ。無ければ何も出さない。保存の間に編集が
    /// 入って未保存のままなら出さない（退避を続ける）。
    #[test]
    fn rf08_on_saved_returns_remove_only_for_a_clean_tab_with_an_entry() {
        let (mut h, w, _fs) = setup();
        let id = snapshotted(&mut h, &w, "x");
        let st = &mut h.state;
        // 保存の間の編集：まだ未保存 → 何もしない
        assert!(st.recovery.on_saved(id, &st.tabs).is_empty());
        let t = st.tabs.get_mut(id).unwrap();
        t.saved_state = t.editor.undo.state_id();
        let out = st.recovery.on_saved(id, &st.tabs);
        assert!(matches!(rjobs(&out)[..], [RecoveryJob::Remove { tabs }] if tabs == &[id.0]));
        // 2 回目はエントリが無い
        assert!(st.recovery.on_saved(id, &st.tabs).is_empty());
        // 一度も退避していないタブ
        assert!(st.recovery.on_tab_closed(TabId(99)).is_empty());
    }

    /// RF09：タブを閉じる（C-004 の「保存せずに閉じる」）→ `Remove{[id]}`。
    #[test]
    fn rf09_closing_without_saving_removes_the_entry() {
        let (mut h, w, fs) = setup();
        let id = snapshotted(&mut h, &w, "x");
        h.dispatch(Command::FileNew, &w); // 閉じても無題が増えない
        h.dispatch(Command::TabCloseId(id.0), &w);
        h.dialog_done(
            &w,
            CLOSE_CONFIRM_TAG,
            DialogResult::Button(messages::BTN_DISCARD_CLOSE),
        );
        assert!(h.state.tabs.get(id).is_none());
        wait(&mut h, &w, |h| probe(h).removes == 1);
        assert_eq!(probe(&h).entries, 0);
        assert!(!fs.exists(&own_dir(&h).join(format!("tab-{}.bin", id.0))));
    }

    /// RF09（`on_tab_closed` の戻り）：エントリがあれば `Remove`。
    #[test]
    fn rf09_on_tab_closed_returns_remove_for_the_closed_tab() {
        let (mut h, w, _fs) = setup();
        let id = snapshotted(&mut h, &w, "x");
        let out = h.state.recovery.on_tab_closed(id);
        assert!(matches!(rjobs(&out)[..], [RecoveryJob::Remove { tabs }] if tabs == &[id.0]));
        assert!(h.state.recovery.on_tab_closed(id).is_empty());
    }

    /// RF10：退避済み → Undo で保存済みへ → 5 秒 → `timer(4)` → `Remove{[id]}`（A-004）。
    #[test]
    fn rf10_undo_to_saved_state_removes_at_the_next_timer() {
        let (mut h, w, fs) = setup();
        let id = snapshotted(&mut h, &w, "x");
        h.dispatch(Command::EditUndo, &w);
        assert!(!h.state.tabs.get(id).unwrap().is_dirty());
        // すぐには消さない
        assert_eq!(probe(&h).removes, 0);
        assert!(fs.exists(&bin(&h, id)));
        advance(&mut h, Duration::from_secs(5));
        let (now, now_ms) = (h.state.recovery.now(), h.state.now_ms());
        let st = &mut h.state;
        let out = st.recovery.on_timer(&w, &st.tabs, now, now_ms);
        assert!(matches!(rjobs(&out)[..], [RecoveryJob::Remove { tabs }] if tabs == &[id.0]));
    }

    /// RF10（通し）：実際のタイマーで消える。
    #[test]
    fn rf10_undo_then_timer_deletes_the_file() {
        let (mut h, w, fs) = setup();
        let id = snapshotted(&mut h, &w, "x");
        h.dispatch(Command::EditUndo, &w);
        fire(&mut h, &w);
        wait(&mut h, &w, |h| probe(h).removes == 1);
        assert_eq!(probe(&h).entries, 0);
        assert!(!fs.exists(&bin(&h, id)));
    }

    /// 1 回失敗させる（`DiskFull`）：編集 → 発火 → 結果まで。
    fn fail_once(h: &mut AppHandler, w: &FakeWindow, fs: &FakeFs, failures: u64) {
        fs.fail_next(FailOp::WriteParts, ErrorKind::DiskFull);
        fire(h, w);
        wait(h, w, |h| probe(h).failures == failures);
    }

    /// RF11：`Failed{DiskFull}` → 状態バーに W-104（原因つき）、`set_timer(4, 5000)`、ログ `recovery snapshot_failed`
    /// が 1 件（LG04：パスは退避のファイルではなくタブのパス）。
    #[test]
    fn rf11_failed_snapshot_shows_w104_retries_and_logs_once() {
        let (mut h, w, fs, log) = setup_log();
        fs.put("C:/w/a.rs", "a");
        open_path(&mut h, &w, "C:/w/a.rs");
        h.char_input(&w, "SECRET-TEXT");
        fail_once(&mut h, &w, &fs, 1);
        assert_eq!(notice_id(&h), Some("W-104"));
        let text = h.state.shell.notice_text().unwrap();
        assert!(
            text.contains("ディスクの空き容量が不足しています。"),
            "{text}"
        );
        let ms = timer4(&w).expect("再試行");
        assert!((4900..=5000).contains(&ms), "{ms}");
        let p = probe(&h);
        assert_eq!((p.failures, p.in_flight, p.writes), (1, 0, 0));
        assert_eq!(p.pending, 1, "まだ退避できていない");
        let lines = log_text(&fs, &log);
        assert_eq!(
            log_lines(&lines, "ERROR [recovery] snapshot_failed"),
            1,
            "{lines}"
        );
        assert!(lines.contains("kind=DiskFull"), "{lines}");
        assert!(lines.contains(r#"path="C:/w/a.rs""#), "{lines}");
        assert!(!lines.contains(".bin"), "{lines}");
        assert!(!lines.contains("SECRET"), "内容は書かない: {lines}");
    }

    /// RF12：RF11 の後に 2 回失敗 → 再試行の間隔 10 s・20 s、ログは 1 件のまま（重複抑止）。
    #[test]
    fn rf12_retry_intervals_back_off_and_the_log_is_deduplicated() {
        let (mut h, w, fs, log) = setup_log();
        h.char_input(&w, "x");
        fail_once(&mut h, &w, &fs, 1);
        fail_once(&mut h, &w, &fs, 2);
        let ms = timer4(&w).expect("2 回目の後");
        assert!((9900..=10_000).contains(&ms), "{ms}");
        advance(&mut h, Duration::from_secs(5)); // 10 秒のうち 5 秒では足りない（早い発火は書かない）
        h.timer(&w, TIMER_SNAPSHOT);
        assert_eq!(probe(&h).in_flight, 0);
        advance(&mut h, Duration::from_secs(5));
        fs.fail_next(FailOp::WriteParts, ErrorKind::DiskFull);
        h.timer(&w, TIMER_SNAPSHOT);
        wait(&mut h, &w, |h| probe(h).failures == 3);
        let ms = timer4(&w).expect("3 回目の後");
        assert!((19_900..=20_000).contains(&ms), "{ms}");
        let lines = log_text(&fs, &log);
        assert_eq!(log_lines(&lines, "snapshot_failed"), 1, "{lines}");
        assert_eq!(notice_id(&h), Some("W-104"));
    }

    /// RF13：RF11 の後に成功 → W-104 が消える。他の通知に置き換わっていれば何もしない。
    #[test]
    fn rf13_success_clears_own_w104_but_not_a_replacement() {
        let (mut h, w, fs) = setup();
        h.char_input(&w, "x");
        fail_once(&mut h, &w, &fs, 1);
        assert_eq!(notice_id(&h), Some("W-104"));
        fire(&mut h, &w);
        wait(&mut h, &w, |h| probe(h).writes == 1);
        assert_eq!(notice_id(&h), None);
        assert!(timer4(&w).is_none());

        // 置き換え：W-104 の後に別の通知（W-103）が出ていれば消さない
        let (mut h, w, fs) = setup();
        h.char_input(&w, "x");
        fail_once(&mut h, &w, &fs, 1);
        let other = Notice {
            warning: true,
            id: messages::NOTICE_W103,
            text: messages::w103(1, "C:/x"),
        };
        h.state.shell.set_notice(Some(other));
        fire(&mut h, &w);
        wait(&mut h, &w, |h| probe(h).writes == 1);
        assert_eq!(notice_id(&h), Some("W-103"));
    }

    /// 別のタブがまだ失敗している間は W-104 を消さない。
    #[test]
    fn w104_stays_while_another_tab_is_still_failing() {
        let (mut h, w, fs) = setup();
        let a = h.state.tabs.active_id().unwrap();
        h.char_input(&w, "a");
        h.dispatch(Command::FileNew, &w);
        h.char_input(&w, "b");
        let b = h.state.tabs.active_id().unwrap();
        assert_ne!(a, b);
        // 1 回の書き込みで a だけ失敗させる（内容の書き込みの 1 回目が a）
        fs.fail_next(FailOp::WriteParts, ErrorKind::DiskFull);
        fire(&mut h, &w);
        wait(&mut h, &w, |h| {
            probe(h).failures == 1 && probe(h).writes == 1
        });
        assert_eq!(notice_id(&h), Some("W-104"), "b は成功しても a が失敗中");
        // a が保存済みになる（閉じる）と消える
        let out = h.state.recovery.on_tab_closed(a);
        assert!(out.iter().any(|o| matches!(o, Out::ClearNotice("W-104"))));
    }

    /// RF14：`Batch(DirFailed)` → W-101、再試行（5 秒）、ログ `recovery dir_failed`、probe の `enabled=false`。
    #[test]
    fn rf14_dir_failed_shows_w101_retries_and_logs() {
        let paths = Arc::new(FakePaths::with_data_dir(DATA));
        let (mut h, w, fs, log) = build(paths.clone());
        paths.set_data_dir(None); // `Store` は最初の発火で作る：フォルダを作れない
        h.char_input(&w, "x");
        fire(&mut h, &w);
        wait(&mut h, &w, |h| probe(h).failures == 1);
        assert_eq!(notice_id(&h), Some("W-101"));
        assert_eq!(h.state.shell.notice_text().unwrap(), messages::w101());
        assert!(!probe(&h).enabled);
        let ms = timer4(&w).expect("再試行");
        assert!((4900..=5000).contains(&ms), "{ms}");
        let lines = log_text(&fs, &log);
        assert_eq!(
            log_lines(&lines, "ERROR [recovery] dir_failed"),
            1,
            "{lines}"
        );
    }

    /// RF15：目録が 1,000 件の状態で新しいタブ → 書かず W-102。
    #[test]
    fn rf15_entry_limit_shows_w102_and_writes_nothing() {
        let (mut h, w, fs) = setup();
        h.state.recovery.set_entries(1000);
        h.char_input(&w, "x");
        fire(&mut h, &w);
        assert_eq!(notice_id(&h), Some("W-102"));
        assert_eq!(h.state.shell.notice_text().unwrap(), messages::w102());
        assert!(h.state.workers.is_none(), "書かない");
        assert!(fs.writes().is_empty());
        assert!(timer4(&w).is_none());
        assert_eq!(probe(&h).in_flight, 0);
    }

    /// RF17：未保存のタブが無い状態で `close_requested` → `Finish{keep:false}` が `shutdown` の前に Io へ
    /// （フォルダが消える）。
    #[test]
    fn rf17_close_without_unsaved_tabs_finishes_and_removes_the_folder() {
        let (mut h, w, fs) = setup();
        fs.put("C:/w/a.rs", "a");
        open_path(&mut h, &w, "C:/w/a.rs");
        let id = snapshotted(&mut h, &w, "x");
        let dir = own_dir(&h);
        h.dispatch(Command::FileSave, &w);
        wait(&mut h, &w, |h| probe(h).removes == 1);
        assert!(!h.state.tabs.get(id).unwrap().is_dirty());
        assert!(fs.exists(&dir));
        h.close_requested(&w);
        assert_eq!(w.close_requests.get(), 1);
        assert!(!fs.exists(&dir), "自分のフォルダを消す");
        assert!(!fs.exists(&recovery_root()), "空の recovery も消す");
    }

    /// RF20（`before_close`）：「保存せずに終了」は退避せず `Finish{keep:false}` だけ（BRL-006）。
    /// 2 回目は何も出さない。未保存もワーカーも無ければ discard でも何も作らない。
    #[test]
    fn rf20_before_close_discard_only_finishes_without_keeping() {
        let (mut h, w, _fs) = setup();
        h.char_input(&w, "unsaved");
        let st = &mut h.state;
        let jobs = st.recovery.before_close(&st.tabs, false, 1, true);
        assert!(matches!(
            jobs_of(&jobs)[..],
            [RecoveryJob::Finish { keep: false }]
        ));
        assert!(st.recovery.before_close(&st.tabs, true, 1, true).is_empty());
        let (mut h, _w, _fs) = setup();
        let st = &mut h.state;
        assert!(
            st.recovery
                .before_close(&st.tabs, false, 1, true)
                .is_empty()
        );
    }

    /// RF17（`before_close` の戻り）：ワーカーがあるときだけ `Finish{keep:false}`、無ければ何も作らない、
    /// 2 回目は出さない。
    #[test]
    fn rf17_before_close_decides_by_workers_and_dirty_tabs() {
        let (mut h, _w, _fs) = setup();
        let st = &mut h.state;
        // 未保存なし・ワーカーなし：何もしない（ストアも作らない）
        assert!(
            st.recovery
                .before_close(&st.tabs, false, 1, false)
                .is_empty()
        );
        assert!(st.recovery.store.is_none());
        // 2 回目は何も出さない
        assert!(
            st.recovery
                .before_close(&st.tabs, true, 1, false)
                .is_empty()
        );

        let (mut h, _w, _fs) = setup();
        let st = &mut h.state;
        let jobs = st.recovery.before_close(&st.tabs, true, 1, false);
        assert!(matches!(
            jobs_of(&jobs)[..],
            [RecoveryJob::Finish { keep: false }]
        ));
    }

    /// RF18：未保存のタブ（退避済み 1、未退避 1）で `close_requested` → 未退避のタブの `SnapshotBatch` →
    /// `Finish{keep:true}` の順（A-005）。フォルダは残り、ロックは閉じる。
    #[test]
    fn rf18_close_with_unsaved_tabs_snapshots_the_pending_one_and_keeps_the_folder() {
        let (mut h, w, fs) = setup();
        let a = snapshotted(&mut h, &w, "first");
        h.dispatch(Command::FileNew, &w);
        h.char_input(&w, "second");
        let b = h.state.tabs.active_id().unwrap();
        assert_eq!(probe(&h).pending, 1);
        let dir = own_dir(&h);
        // 確認（C-001）を経ずに閉じる経路（`close_requested` は確認を出す：単位 #14）
        h.close(&w, false);
        assert_eq!(w.close_requests.get(), 1);
        assert!(fs.exists(&dir.join(format!("tab-{}.bin", a.0))));
        assert_eq!(
            fs.get(&dir.join(format!("tab-{}.bin", b.0))).as_deref(),
            Some(&b"second"[..]),
            "未退避のタブを終了の前に退避する"
        );
        assert!(fs.exists(&dir.join("manifest.toml")));
        assert!(!fs.is_locked(&dir.join("lock")), "ロックは閉じる");
    }

    /// RF18（`before_close` の戻り）：未退避のタブだけの `SnapshotBatch` → `Finish{keep:true}` の順。
    #[test]
    fn rf18_before_close_orders_snapshot_then_finish_keep() {
        let (mut h, w, _fs) = setup();
        let a = snapshotted(&mut h, &w, "first");
        h.dispatch(Command::FileNew, &w);
        h.char_input(&w, "second");
        let b = h.state.tabs.active_id().unwrap();
        let st = &mut h.state;
        let jobs = st.recovery.before_close(&st.tabs, true, 7, false);
        let js = jobs_of(&jobs);
        assert_eq!(js.len(), 2);
        let RecoveryJob::SnapshotBatch { items, now_ms } = js[0] else {
            panic!("SnapshotBatch first: {:?}", js[0]);
        };
        assert_eq!(items.iter().map(|i| i.tab_id).collect::<Vec<_>>(), [b.0]);
        assert_ne!(items[0].tab_id, a.0);
        assert_eq!(*now_ms, 7);
        assert!(matches!(js[1], RecoveryJob::Finish { keep: true }));
    }

    /// RF18（ワーカーなし）：一度も退避していない未保存のタブだけでも、終了の前に退避して残す。
    #[test]
    fn rf18_close_without_workers_still_saves_the_unsaved_tab() {
        let (mut h, w, fs) = setup();
        h.char_input(&w, "only");
        assert!(h.state.workers.is_none());
        h.close(&w, false);
        let id = h.state.tabs.active_id().unwrap();
        let dir = kept_dir(&fs);
        assert_eq!(
            fs.get(&dir.join(format!("tab-{}.bin", id.0))).as_deref(),
            Some(&b"only"[..])
        );
        assert!(!fs.is_locked(&dir.join("lock")));
    }

    /// RF19：`session_ending` → 未退避の未保存のタブだけを UI スレッドで同期に `Store::snapshot_batch`。
    /// ダイアログは 0。ワーカーも作らない。
    #[test]
    fn rf19_session_ending_snapshots_pending_tabs_synchronously() {
        let (mut h, w, fs) = setup();
        let a = snapshotted(&mut h, &w, "first");
        h.dispatch(Command::FileNew, &w);
        h.char_input(&w, "second");
        let b = h.state.tabs.active_id().unwrap();
        let a_writes = |fs: &FakeFs| {
            fs.writes()
                .iter()
                .filter(|f| f.path.ends_with(format!("tab-{}.bin", a.0)))
                .count()
        };
        let before = a_writes(&fs);
        h.session_ending(&w); // `notified` は呼ばない：その場で書き終えている
        assert_eq!(
            fs.get(&own_dir(&h).join(format!("tab-{}.bin", b.0)))
                .as_deref(),
            Some(&b"second"[..])
        );
        assert_eq!(a_writes(&fs), before, "退避済みのタブは書かない");
        assert!(w.dialogs.borrow().is_empty(), "ダイアログ 0");
        assert_eq!(probe(&h).pending, 0);
        assert_eq!(probe(&h).writes, 2);
        // 2 回目は書くものが無い
        let n = fs.writes().len();
        h.session_ending(&w);
        assert_eq!(fs.writes().len(), n);
    }

    /// RF19（ワーカーなし）：一度も退避していなくても同期に書く。ワーカーは作らない。続く終了は
    /// `Finish{keep:true}` だけ（フォルダを残す）。
    #[test]
    fn rf19_session_ending_needs_no_workers() {
        let (mut h, w, fs) = setup();
        h.char_input(&w, "x");
        let id = h.state.tabs.active_id().unwrap();
        h.session_ending(&w);
        assert!(h.state.workers.is_none());
        assert!(fs.exists(&bin(&h, id)));
        assert_eq!(probe(&h).writes, 1);
        assert!(w.dialogs.borrow().is_empty());
        let st = &mut h.state;
        let jobs = st.recovery.before_close(&st.tabs, false, 1, false);
        assert!(matches!(
            jobs_of(&jobs)[..],
            [RecoveryJob::Finish { keep: true }]
        ));
    }

    /// RF19（失敗）：書けなければ `on_failed` に反映する（W-104・再試行）。
    #[test]
    fn rf19_session_ending_failure_is_reflected() {
        let (mut h, w, fs) = setup();
        h.char_input(&w, "x");
        fs.fail_next(FailOp::WriteParts, ErrorKind::DiskFull);
        h.session_ending(&w);
        assert_eq!(probe(&h).failures, 1);
        assert_eq!(notice_id(&h), Some("W-104"));
        assert_eq!(probe(&h).pending, 1);
    }

    /// LG04：退避の失敗のログは種類・コードとタブのパス（無題ならパスなし）だけ。
    #[test]
    fn lg04_untitled_snapshot_failure_has_no_path() {
        let (mut h, w, fs, log) = setup_log();
        h.char_input(&w, "SECRET-TEXT");
        fail_once(&mut h, &w, &fs, 1);
        let lines = log_text(&fs, &log);
        let line = lines
            .lines()
            .find(|l| l.contains("snapshot_failed"))
            .expect(&lines);
        assert!(
            line.contains("ERROR [recovery] snapshot_failed kind=DiskFull"),
            "{line}"
        );
        assert!(!line.contains("path="), "{line}");
        assert!(!lines.contains("SECRET"), "{lines}");
    }
}
