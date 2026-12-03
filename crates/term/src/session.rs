//! セッション：シェルの起動・入力・終了の状態機械と、出力の知らせのまとめ（単位 #12、M-019、research R-03・R-04）。
//!
//! スレッドは持たない。`PtySink` の実装（`TermSink`）が platform のスレッドから呼ばれ、モデルを更新して UI を起こす。
//! `Session` は UI スレッドだけが触る。OS・GUI に依存しない（原則 IV）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use ulide_platform::PlatformError;
use ulide_platform::pty::{EndReason, Pty, PtyControl, PtyEnd, PtySink, PtySpec, SpawnInfo};
use ulide_platform::ui::UiWaker;

use crate::model::Model;

/// 1 回のロックで解釈するバイト数（FR-022、SN20）。
pub const FEED_SLICE: usize = 16 * 1024;

/// 実行中の子プロセスの名前の最大数（S-40、SN16）。
pub const MAX_CHILDREN: usize = 3;

/// 出力の知らせの状態（R-03）。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// UI の待ち行列に知らせが無い。次の変化で起こす。
    Idle = 0,
    /// 起こした。UI がまだ受け取っていない（続けて起こさない）。
    Posted = 1,
    /// UI が受け取った、またはパネル非表示。描き終えるか表示するまで起こさない。
    Held = 2,
}

/// platform のスレッドから UI へのイベント（数は 1 セッションで数個）。
#[derive(Debug)]
pub enum TermEvent {
    Spawned(Result<SpawnInfo, PlatformError>),
    Ended(PtyEnd),
}

/// イベントの受け箱（起動ごとに作り直す。古い起動の `TermSink` が後から入れても新しい箱には届かない）。
/// 数個しか通らないので、`mpsc` ではなくロック付きの `Vec`（実行ファイルを小さく：SC-013）。
type Inbox = Arc<Mutex<Vec<TermEvent>>>;

fn inbox_push(inbox: &Inbox, ev: TermEvent) {
    inbox.lock().unwrap_or_else(|e| e.into_inner()).push(ev);
}

/// 読み取りスレッド（`TermSink`）と UI スレッドの共有部分。
pub struct Shared {
    pub model: Mutex<Model>,
    /// `Signal` の値（`AtomicU8`）。
    pub signal: AtomicU8,
    /// 解釈で変化があった。UI が描くときに `swap(false)` する。
    pub dirty: AtomicBool,
    /// 最後の出力の時刻（QPC。測定用：R-14）。
    pub last_output_qpc: AtomicU64,
    /// `Model::feed` の呼び出し数（試験・測定用）。
    pub feeds: AtomicU64,
}

impl Shared {
    pub fn new(cols: u16, rows: u16) -> Arc<Shared> {
        Arc::new(Shared {
            model: Mutex::new(Model::new(cols, rows)),
            signal: AtomicU8::new(Signal::Idle as u8),
            dirty: AtomicBool::new(false),
            last_output_qpc: AtomicU64::new(0),
            feeds: AtomicU64::new(0),
        })
    }

    /// モデルのロック（毒になっていても取り直す）。
    pub fn lock(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// `PtySink` の実装：platform のスレッドから呼ばれる。
pub struct TermSink {
    shared: Arc<Shared>,
    events: Inbox,
    waker: Arc<dyn UiWaker>,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl PtySink for TermSink {
    fn spawned(&mut self, r: Result<SpawnInfo, PlatformError>) {
        inbox_push(&self.events, TermEvent::Spawned(r));
        self.waker.wake();
    }

    fn output(&mut self, bytes: &[u8], reply: &mut Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        for chunk in bytes.chunks(FEED_SLICE) {
            let mut m = self.shared.lock();
            m.feed(chunk, reply);
            drop(m);
            self.shared.feeds.fetch_add(1, Ordering::Relaxed);
        }
        self.shared
            .last_output_qpc
            .store((self.now)(), Ordering::Relaxed);
        // 出力があれば変化とみなす（変化の無い出力は稀。描き直しは 16 ms にまとまる）。
        self.shared.dirty.store(true, Ordering::Release);
        if self
            .shared
            .signal
            .compare_exchange(
                Signal::Idle as u8,
                Signal::Posted as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            self.waker.wake();
        }
    }

    fn ended(&mut self, e: PtyEnd) {
        inbox_push(&self.events, TermEvent::Ended(e));
        self.waker.wake();
    }
}

/// セッションの状態（data-model §2.6）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    NotStarted,
    Starting,
    Running,
    Exited(i64),
    Closing { reopen: bool },
}

/// `open` の指定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub shell: String,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

/// UI スレッドが処理する結果（Session は文言・ログ・レイアウトを持たない）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOut {
    /// シェルが起動した（見出しを「ターミナル — {名前}」にする）。
    Started,
    /// 起動の失敗（E-301・パネルを閉じる・ログ ERROR）。状態は NotStarted。
    SpawnFailed(PlatformError),
    /// シェルが終了した（見出しに「[終了済み]」）。I-301 は `set_exit_notice` の関数で最終行に追記済み。
    Exited(i64),
    /// 閉じ終えた（Closing → NotStarted）。
    Closed,
    /// `forget_owner(TERMINAL)` の要求（FR-032）。`Closed` と一緒に出る。
    ForgetLayouts,
    /// 強制終了した（WARN `terminal.force_kill`：A-018）。
    LogForceKill,
    /// ワーカーの異常（ERROR `worker_panic`）。`Panic` か `ReadError`。
    LogWorkerError(EndReason),
}

/// 終了の知らせ（I-301）の文言を作る関数。
pub type ExitNotice = fn(i64) -> String;

/// UI スレッドが持つセッション。
pub struct Session {
    state: State,
    shared: Arc<Shared>,
    pty: Arc<dyn Pty>,
    waker: Arc<dyn UiWaker>,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    ctl: Option<Box<dyn PtyControl>>,
    events: Option<Inbox>,
    shell_name: String,
    shell_pid: Option<u32>,
    pending: Option<OpenRequest>,
    exit_notice: Option<ExitNotice>,
}

impl Session {
    /// 何もしない（`Pty::start` は `open` まで呼ばない：SN01）。
    pub fn new(
        pty: Arc<dyn Pty>,
        waker: Arc<dyn UiWaker>,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
        cols: u16,
        rows: u16,
    ) -> Session {
        Session {
            state: State::NotStarted,
            shared: Shared::new(cols, rows),
            pty,
            waker,
            now,
            ctl: None,
            events: None,
            shell_name: String::new(),
            shell_pid: None,
            pending: None,
            exit_notice: None,
        }
    }

    /// I-301「[プロセスは終了しました（終了コード {code}）]」を作る関数。未設定なら追記しない。
    pub fn set_exit_notice(&mut self, f: ExitNotice) {
        self.exit_notice = Some(f);
    }

    pub fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// 見出し用：シェルのファイル名（起動前は空）。
    pub fn shell_name(&self) -> &str {
        &self.shell_name
    }

    pub fn shell_pid(&self) -> Option<u32> {
        self.shell_pid
    }

    pub fn exit_code(&self) -> Option<i64> {
        match self.state {
            State::Exited(c) => Some(c),
            _ => None,
        }
    }

    // ------------------------------------------------------------------
    // 操作

    /// ターミナルを開く（［ターミナルを開く］・Ctrl+@）。
    pub fn open(&mut self, req: OpenRequest) -> Vec<SessionOut> {
        let mut out = Vec::new();
        match self.state {
            State::NotStarted => self.start(req, &mut out),
            State::Exited(_) => {
                // 終了済みからの開き直し：前の実行の行のレイアウトをキャッシュに残さない（TM7）
                out.push(SessionOut::ForgetLayouts);
                self.start(req, &mut out);
            }
            State::Closing { .. } => {
                self.pending = Some(req);
                self.state = State::Closing { reopen: true };
            }
            State::Starting | State::Running => {}
        }
        out
    }

    /// 入力をシェルへ送る（Running のときだけ。他は捨てる：SN05）。
    pub fn input(&mut self, bytes: Vec<u8>) {
        if self.state != State::Running || bytes.is_empty() {
            return;
        }
        if let Some(c) = &self.ctl {
            c.write(bytes);
        }
        self.shared.lock().grid_mut().set_view_offset(0);
    }

    /// 桁数・行数の変更：グリッドを直ちに合わせ、pty へ渡す（SN19）。
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.shared.lock().grid_mut().resize(cols, rows);
        self.shared.dirty.store(true, Ordering::Release);
        if let Some(c) = &self.ctl {
            c.resize(cols, rows);
        }
    }

    /// 閉じる（確認は呼び出し側：`close_flow::terminal_close`）。
    pub fn close(&mut self) -> Vec<SessionOut> {
        let mut out = Vec::new();
        match self.state {
            State::Starting | State::Running => {
                self.state = State::Closing { reopen: false };
                if let Some(c) = &self.ctl {
                    c.close();
                }
            }
            State::Exited(_) => {
                // 終了済み：ctl は join 済み。待つものが無いので直ちに閉じる。
                self.finish_closing(&mut out);
            }
            State::NotStarted | State::Closing { .. } => {}
        }
        out
    }

    /// UI スレッドで `TermEvent` を全部取り出して状態を進める。
    pub fn poll_events(&mut self) -> Vec<SessionOut> {
        let mut out = Vec::new();
        while let Some(inbox) = self.events.clone() {
            let batch = std::mem::take(&mut *inbox.lock().unwrap_or_else(|e| e.into_inner()));
            if batch.is_empty() {
                break;
            }
            for ev in batch {
                // 途中で箱を捨てた・作り直した（終了・開き直し）なら、残りは古い起動のもの
                if !self.events.as_ref().is_some_and(|e| Arc::ptr_eq(e, &inbox)) {
                    break;
                }
                match ev {
                    TermEvent::Spawned(r) => self.on_spawned(r, &mut out),
                    TermEvent::Ended(e) => self.on_ended(e, &mut out),
                }
            }
        }
        out
    }

    /// Running のときだけ `process_count >= 2`（BRL-015 1）。取れなければ `None`（呼び出し側は「実行中」とみなす）。他の状態は `Some(false)`。
    pub fn is_running(&self) -> Option<bool> {
        if self.state != State::Running {
            return Some(false);
        }
        match &self.ctl {
            Some(c) => c.process_count().map(|n| n >= 2),
            None => Some(false),
        }
    }

    /// 実行中の子プロセスの名前（最大 3：S-40）。
    pub fn running_children(&self) -> Vec<String> {
        if self.state != State::Running {
            return Vec::new();
        }
        match &self.ctl {
            Some(c) => c.child_names(MAX_CHILDREN),
            None => Vec::new(),
        }
    }

    /// IDE の終了：`close()` の後、ループを抜けてから呼ぶ（A-006）。起動していなければ `true`。
    pub fn wait(&self, ms: u32) -> bool {
        match &self.ctl {
            Some(c) => c.wait(ms),
            None => true,
        }
    }

    // ------------------------------------------------------------------
    // 知らせ（R-03）

    /// UI が `notified` で呼ぶ。`Posted` なら `Held` にして `true`（パネル表示中なら無効化する）。
    pub fn take_signal(&self) -> bool {
        self.shared
            .signal
            .compare_exchange(
                Signal::Posted as u8,
                Signal::Held as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// 描き終えた：`Idle` に戻す。その間に新しい変化（`dirty`）が残っていれば `Posted` にして `true`
    /// （呼び出し側が自分で起こす／無効化する：SN07）。パネルが非表示のときは呼ばない（`hold` のまま）。
    pub fn paint_done(&self) -> bool {
        self.shared
            .signal
            .store(Signal::Idle as u8, Ordering::Release);
        if self.shared.dirty.load(Ordering::Acquire) {
            return self
                .shared
                .signal
                .compare_exchange(
                    Signal::Idle as u8,
                    Signal::Posted as u8,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok();
        }
        false
    }

    /// パネル非表示：`Held` のまま、読み取り側は起こさない（SN08）。
    pub fn hold(&self) {
        self.shared
            .signal
            .store(Signal::Held as u8, Ordering::Release);
    }

    /// パネルを表示した：`Idle` に戻す。呼び出し側はターミナル全体を無効化する。
    pub fn show(&self) {
        self.shared
            .signal
            .store(Signal::Idle as u8, Ordering::Release);
    }

    /// 現在の知らせの状態。
    pub fn signal(&self) -> Signal {
        match self.shared.signal.load(Ordering::Acquire) {
            1 => Signal::Posted,
            2 => Signal::Held,
            _ => Signal::Idle,
        }
    }

    /// 描くとき：変化があったか（`dirty` を下ろす）。
    pub fn take_dirty(&self) -> bool {
        self.shared.dirty.swap(false, Ordering::AcqRel)
    }

    // ------------------------------------------------------------------
    // 内部

    fn start(&mut self, req: OpenRequest, out: &mut Vec<SessionOut>) {
        // 古い内容・パーサ・モードを捨てる（行番号は続きから：GR19）。
        {
            let mut m = self.shared.lock();
            let mut fresh = Model::new(req.cols, req.rows);
            std::mem::swap(fresh.grid_mut(), m.grid_mut());
            *m = fresh;
            m.grid_mut().clear();
            m.grid_mut().resize(req.cols, req.rows);
        }
        self.shared.dirty.store(true, Ordering::Release);
        self.shell_name.clear();
        self.shell_pid = None;
        let inbox: Inbox = Arc::new(Mutex::new(Vec::new()));
        let sink = TermSink {
            shared: self.shared.clone(),
            events: inbox.clone(),
            waker: self.waker.clone(),
            now: self.now.clone(),
        };
        let spec = PtySpec {
            shell: req.shell,
            cwd: req.cwd,
            cols: req.cols,
            rows: req.rows,
        };
        match self.pty.start(spec, Box::new(sink)) {
            Ok(ctl) => {
                self.ctl = Some(ctl);
                self.events = Some(inbox);
                self.state = State::Starting;
            }
            Err(e) => {
                self.ctl = None;
                self.events = None;
                self.state = State::NotStarted;
                out.push(SessionOut::SpawnFailed(e));
            }
        }
    }

    fn join(&mut self) {
        if let Some(c) = self.ctl.take() {
            c.join();
        }
    }

    fn on_spawned(&mut self, r: Result<SpawnInfo, PlatformError>, out: &mut Vec<SessionOut>) {
        match (self.state, r) {
            (State::Starting, Ok(info)) => {
                self.shell_name = info.shell_name;
                self.shell_pid = Some(info.shell_pid);
                self.state = State::Running;
                out.push(SessionOut::Started);
            }
            (State::Starting, Err(e)) => {
                // 起動に失敗した後は `ended` が来ない（P2）。
                self.join();
                self.events = None;
                self.state = State::NotStarted;
                out.push(SessionOut::SpawnFailed(e));
            }
            (State::Closing { .. }, Err(_)) => {
                // 閉じている最中の失敗：`ended` は来ないので、ここで閉じ終える。
                self.join();
                self.finish_closing(out);
            }
            // Closing で成功：`ended` を待つ。それ以外は無視。
            _ => {}
        }
    }

    fn on_ended(&mut self, e: PtyEnd, out: &mut Vec<SessionOut>) {
        match self.state {
            State::Starting | State::Running => {
                let code = e.code.map_or(-1, i64::from);
                self.join();
                self.events = None;
                self.state = State::Exited(code);
                if matches!(e.reason, EndReason::Panic | EndReason::ReadError) {
                    out.push(SessionOut::LogWorkerError(e.reason));
                }
                if let Some(f) = self.exit_notice {
                    let text = f(code);
                    self.shared.lock().append_notice(&text);
                }
                self.shared.dirty.store(true, Ordering::Release);
                out.push(SessionOut::Exited(code));
            }
            State::Closing { .. } => {
                self.join();
                if e.reason == EndReason::ForceKilled {
                    out.push(SessionOut::LogForceKill);
                }
                if matches!(e.reason, EndReason::Panic | EndReason::ReadError) {
                    out.push(SessionOut::LogWorkerError(e.reason));
                }
                self.finish_closing(out);
            }
            State::NotStarted | State::Exited(_) => {}
        }
    }

    /// Closing（または Exited からの閉じる）の完了：モデルを空にして NotStarted、`reopen` なら続けて起動。
    fn finish_closing(&mut self, out: &mut Vec<SessionOut>) {
        let reopen = matches!(self.state, State::Closing { reopen: true });
        self.ctl = None;
        self.events = None;
        {
            let mut m = self.shared.lock();
            m.grid_mut().clear();
        }
        self.shared.dirty.store(true, Ordering::Release);
        self.shell_name.clear();
        self.shell_pid = None;
        self.state = State::NotStarted;
        out.push(SessionOut::Closed);
        out.push(SessionOut::ForgetLayouts);
        if reopen {
            if let Some(req) = self.pending.take() {
                self.start(req, out);
            }
        } else {
            self.pending = None;
        }
    }
}
