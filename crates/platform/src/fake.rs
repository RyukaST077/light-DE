//! テスト用の偽実装（feature "fake"）。

use crate::fs::{
    Baseline, DirEntry, FileRead, FileStat, FsOps, LIST_CHUNK, LockClaim, LockHandle, Paths,
    Recycle, RecycleOutcome, SaveOutcome,
};
use crate::git::{GitError, GitOp, GitOutput, GitRunner};
use crate::pty::{EndReason, Pty, PtyControl, PtyEnd, PtySink, PtySpec, SpawnInfo};
use crate::ui::{
    Clipboard, Color, ColorRun, CursorShape, DialogRequest, Display, FontConfig, FontFamily,
    FontMetrics, FontRole, ImeControl, LayoutHandle, LayoutKey, MenuStyle, PerfMark, PointDip,
    PopupMenu, RectDip, Renderer, ShapedLine, SizeDip, TextShaper, TimerId, UiWaker, Window,
};
use crate::watch::{FsWatch, WatchEvent, WatchFilter, WatchId, WatchSink};
use crate::{ErrorKind, PlatformError};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Default)]
struct FakeWatchState {
    next: u32,
    active: Vec<(WatchId, PathBuf, bool)>,
    calls: Vec<(String, bool)>,
    removed: Vec<WatchId>,
    failure: Option<ErrorKind>,
    filter: Option<WatchFilter>,
}

/// 外部変更を手動で配信する監視の偽実装（M-020 §4）。
#[derive(Clone)]
pub struct FakeWatch {
    state: Arc<Mutex<FakeWatchState>>,
    sink: WatchSink,
}

impl FakeWatch {
    pub fn new(sink: WatchSink) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeWatchState::default())),
            sink,
        }
    }

    pub fn active(&self) -> Vec<(WatchId, PathBuf, bool)> {
        self.state.lock().unwrap().active.clone()
    }

    pub fn calls(&self) -> Vec<(String, bool)> {
        self.state.lock().unwrap().calls.clone()
    }

    pub fn removed(&self) -> Vec<WatchId> {
        self.state.lock().unwrap().removed.clone()
    }

    pub fn fail_next(&self, kind: ErrorKind) {
        self.state.lock().unwrap().failure = Some(kind);
    }

    pub fn emit(&self, event: WatchEvent) {
        (self.sink)(event);
    }

    pub fn accepts(&self, id: WatchId, relative: &Path) -> bool {
        let filter = self.state.lock().unwrap().filter.clone();
        filter.is_none_or(|filter| filter(id, relative))
    }
}

impl FsWatch for FakeWatch {
    fn watch(&mut self, dir: &Path, recursive: bool) -> Result<WatchId, PlatformError> {
        let mut state = self.state.lock().unwrap();
        state
            .calls
            .push((dir.to_string_lossy().into_owned(), recursive));
        if let Some(kind) = state.failure.take() {
            return Err(PlatformError::new(kind, 0, Some(dir.to_path_buf())));
        }
        state.next += 1;
        let id = WatchId(state.next);
        state.active.push((id, dir.to_path_buf(), recursive));
        Ok(id)
    }

    fn unwatch(&mut self, id: WatchId) {
        let mut state = self.state.lock().unwrap();
        state.removed.push(id);
        state.active.retain(|(active, _, _)| *active != id);
    }

    fn set_filter(&mut self, filter: WatchFilter) {
        self.state.lock().unwrap().filter = Some(filter);
    }

    fn shutdown(&mut self) {
        self.state.lock().unwrap().active.clear();
    }

    fn thread_running(&self) -> bool {
        !self.state.lock().unwrap().active.is_empty()
    }
}

/// `UiWaker` の偽実装：`wake` の回数を数える（contracts/platform-fs-dialogs.md §2）。
#[derive(Debug, Default)]
pub struct FakeWaker {
    count: AtomicUsize,
}

impl FakeWaker {
    /// `wake` が呼ばれた回数。
    pub fn wake_count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }
}

impl UiWaker for FakeWaker {
    fn wake(&self) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }
}

/// 呼び出しを記録するだけの `Window`。
pub struct FakeWindow {
    pub invalidations: RefCell<Vec<Option<RectDip>>>,
    pub client_size: Cell<SizeDip>,
    pub dpi: Cell<u32>,
    pub title: RefCell<Option<String>>,
    pub cursor: Cell<Option<CursorShape>>,
    pub captured: Cell<bool>,
    pub dark_titlebar: Cell<Option<bool>>,
    /// 後回しのポップアップ要求。
    pub popup_requests: RefCell<Vec<(PopupMenu, MenuStyle)>>,
    /// 後回しの close 要求の回数。
    pub close_requests: Cell<u32>,
    /// 動いているタイマー（id, ms）。`set_timer` で追加（同じ id は置き換え）、`kill_timer` で削除。
    pub timers: RefCell<Vec<(TimerId, u32)>>,
    /// `set_timer`／`kill_timer` の呼び出しの記録（true＝set）。
    pub timer_log: RefCell<Vec<(TimerId, bool)>>,
    /// `track_mouse` の呼び出しの記録（引数 `hover`。単位 #4）。
    pub track_mouse_log: RefCell<Vec<bool>>,
    pub shaper: FakeShaper,
    /// `wheel_scroll_lines` の値（既定 3）。
    pub wheel_lines: Cell<u32>,
    /// `request_dialog` の呼び出しの記録（単位 #3）。
    pub dialogs: RefCell<Vec<DialogRequest>>,
    /// `waker()` が返す偽の `UiWaker`（`wake_count()` で回数を読む）。
    pub waker: Arc<FakeWaker>,
    /// `signal_opened` の呼び出し回数。
    pub signal_opened_count: Cell<u32>,
    /// `mark_load_done` の呼び出し回数。
    pub mark_load_done_count: Cell<u32>,
    /// `clipboard()` が返す偽のクリップボード（単位 #5）。
    pub clipboard: FakeClipboard,
    /// `ime()` が返す偽の IME 制御（単位 #5）。
    pub ime: FakeIme,
    /// `input_pending()` の値（単位 #6：V18）。
    pub input_pending: Cell<bool>,
    /// `mark_perf` の呼び出しの記録（単位 #8）。
    pub marks: RefCell<Vec<PerfMark>>,
    /// `set_fonts` の呼び出しの記録（feature 014）。
    pub fonts_set: RefCell<Vec<FontConfig>>,
}

impl FakeWindow {
    /// `track_mouse` の呼び出しの記録のコピー（引数 `hover`）。
    pub fn track_mouse_calls(&self) -> Vec<bool> {
        self.track_mouse_log.borrow().clone()
    }

    pub fn new(client_size: SizeDip, dpi: u32) -> Self {
        Self {
            invalidations: RefCell::new(Vec::new()),
            client_size: Cell::new(client_size),
            dpi: Cell::new(dpi),
            title: RefCell::new(None),
            cursor: Cell::new(None),
            captured: Cell::new(false),
            dark_titlebar: Cell::new(None),
            popup_requests: RefCell::new(Vec::new()),
            close_requests: Cell::new(0),
            timers: RefCell::new(Vec::new()),
            timer_log: RefCell::new(Vec::new()),
            track_mouse_log: RefCell::new(Vec::new()),
            shaper: FakeShaper,
            wheel_lines: Cell::new(3),
            dialogs: RefCell::new(Vec::new()),
            waker: Arc::new(FakeWaker::default()),
            signal_opened_count: Cell::new(0),
            mark_load_done_count: Cell::new(0),
            clipboard: FakeClipboard::default(),
            ime: FakeIme::default(),
            input_pending: Cell::new(false),
            marks: RefCell::new(Vec::new()),
            fonts_set: RefCell::new(Vec::new()),
        }
    }
}

impl Default for FakeWindow {
    fn default() -> Self {
        Self::new(SizeDip { w: 800.0, h: 600.0 }, 96)
    }
}

impl Window for FakeWindow {
    fn set_fonts(&self, f: &FontConfig) {
        self.fonts_set.borrow_mut().push(f.clone());
        FONT_CONFIG.with(|c| *c.borrow_mut() = f.clone());
    }
    fn invalidate(&self, rect: Option<RectDip>) {
        self.invalidations.borrow_mut().push(rect);
    }
    fn client_size(&self) -> SizeDip {
        self.client_size.get()
    }
    fn dpi(&self) -> u32 {
        self.dpi.get()
    }
    fn set_title(&self, s: &str) {
        *self.title.borrow_mut() = Some(s.to_owned());
    }
    fn set_cursor(&self, c: CursorShape) {
        self.cursor.set(Some(c));
    }
    fn capture(&self, on: bool) {
        self.captured.set(on);
    }
    fn set_dark_titlebar(&self, dark: bool) {
        self.dark_titlebar.set(Some(dark));
    }
    fn popup_menu(&self, m: PopupMenu, style: MenuStyle) {
        self.popup_requests.borrow_mut().push((m, style));
    }
    fn close(&self) {
        self.close_requests.set(self.close_requests.get() + 1);
    }
    fn shaper(&self) -> &dyn TextShaper {
        &self.shaper
    }
    fn set_timer(&self, id: TimerId, ms: u32) {
        let mut t = self.timers.borrow_mut();
        t.retain(|(i, _)| *i != id);
        t.push((id, ms));
        self.timer_log.borrow_mut().push((id, true));
    }
    fn kill_timer(&self, id: TimerId) {
        self.timers.borrow_mut().retain(|(i, _)| *i != id);
        self.timer_log.borrow_mut().push((id, false));
    }
    fn track_mouse(&self, hover: bool) {
        self.track_mouse_log.borrow_mut().push(hover);
    }
    fn double_click_ms(&self) -> u32 {
        500
    }
    fn double_click_size(&self) -> SizeDip {
        SizeDip { w: 4.0, h: 4.0 }
    }
    fn wheel_scroll_lines(&self) -> u32 {
        self.wheel_lines.get()
    }
    fn request_dialog(&self, req: DialogRequest) {
        self.dialogs.borrow_mut().push(req);
    }
    fn waker(&self) -> Arc<dyn UiWaker> {
        self.waker.clone()
    }
    fn signal_opened(&self) {
        self.signal_opened_count
            .set(self.signal_opened_count.get() + 1);
    }
    fn mark_load_done(&self) {
        self.mark_load_done_count
            .set(self.mark_load_done_count.get() + 1);
    }
    fn clipboard(&self) -> &dyn Clipboard {
        &self.clipboard
    }
    fn ime(&self) -> &dyn ImeControl {
        &self.ime
    }
    fn input_pending(&self) -> bool {
        self.input_pending.get()
    }
    fn mark_perf(&self, m: PerfMark) {
        self.marks.borrow_mut().push(m);
    }
}

/// クリップボードの偽実装（単位 #5：contracts/platform-ime-clipboard.md §5）。`set_text` は M-44 の
/// 改行の変換を **しない**（受け取った文字列をそのまま保持・記録する）。
#[derive(Debug, Default)]
pub struct FakeClipboard {
    pub text: RefCell<Option<String>>,
    /// `get_text` を指定の種類で失敗させる。
    pub get_err: Cell<Option<ErrorKind>>,
    /// `set_text` を指定の種類で失敗させる（呼び出しは `set_calls` に残る）。
    pub set_err: Cell<Option<ErrorKind>>,
    /// `set_text` に渡された文字列（古い順、失敗した呼び出しを含む）。
    pub set_calls: RefCell<Vec<String>>,
}

impl Clipboard for FakeClipboard {
    fn get_text(&self) -> Result<Option<String>, PlatformError> {
        match self.get_err.get() {
            Some(k) => Err(PlatformError::new(k, code_of(k), None)),
            None => Ok(self.text.borrow().clone()),
        }
    }
    fn set_text(&self, s: &str) -> Result<(), PlatformError> {
        self.set_calls.borrow_mut().push(s.to_owned());
        if let Some(k) = self.set_err.get() {
            return Err(PlatformError::new(k, code_of(k), None));
        }
        *self.text.borrow_mut() = Some(s.to_owned());
        Ok(())
    }
}

/// IME 制御の偽実装：呼び出しを記録するだけ。
#[derive(Debug, Default)]
pub struct FakeIme {
    pub set_caret_calls: RefCell<Vec<(RectDip, RectDip)>>,
    pub complete_calls: Cell<usize>,
    pub enable_calls: RefCell<Vec<bool>>,
}

impl ImeControl for FakeIme {
    fn set_caret(&self, caret: RectDip, line: RectDip) {
        self.set_caret_calls.borrow_mut().push((caret, line));
    }
    fn complete(&self) {
        self.complete_calls.set(self.complete_calls.get() + 1);
    }
    fn enable(&self, on: bool) {
        self.enable_calls.borrow_mut().push(on);
    }
}

/// `read_file` が `progress` を呼ぶ間隔（バイト）と、呼び始める大きさ（IF-009 §3.2、I-002）。
const PROGRESS_STEP: u64 = 1_048_576;
const PROGRESS_MIN_TOTAL: u64 = 1_000_000;

/// `FakeFs` の 1 ファイル（またはフォルダ）。
#[derive(Clone, Debug, Default)]
pub struct FakeFile {
    pub bytes: Vec<u8>,
    pub readonly_attr: bool,
    /// 読み取りを拒否する（`PermissionDenied`）。
    pub deny_read: bool,
    /// 書き込みで開けない（ACL）。読み込みは `read_only=true` になり、`write_atomic` は拒否する。
    pub deny_write: bool,
    /// 共有違反（`Locked`）。
    pub locked: bool,
    pub is_dir: bool,
    pub mtime: u64,
    /// `FileRead::final_path`（None なら要求したパス）。
    pub final_path: Option<PathBuf>,
}

/// `write_atomic` で保存された 1 回の記録。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeWrite {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub expected: Option<Baseline>,
}

#[derive(Default)]
struct FsState {
    files: HashMap<PathBuf, FakeFile>,
    read_err: HashMap<PathBuf, ErrorKind>,
    stat_err: HashMap<PathBuf, ErrorKind>,
    stat_threads: Vec<std::thread::ThreadId>,
    write_err: HashMap<PathBuf, ErrorKind>,
    writes: Vec<FakeWrite>,
    clock: u64,
    /// 列挙で `PermissionDenied` を返すフォルダ（単位 #8：`deny_dir`）
    deny_dirs: HashMap<PathBuf, ()>,
    /// 再解析ポイントのフォルダ → 列挙する中身のフォルダ（`put_link_dir`）
    link_dirs: HashMap<PathBuf, PathBuf>,
    /// 列挙を指定の種類で失敗させるフォルダ（`fail_dir`）
    fail_dirs: HashMap<PathBuf, ErrorKind>,
    /// `list_dir` の呼び出し回数
    list_calls: usize,
    /// 単位 #9：`fail_op` で失敗させる（パス、操作）→ 種類
    fail_ops: HashMap<(PathBuf, FakeOp), ErrorKind>,
    /// 単位 #9：作成・名前変更・完全削除の呼び出しの記録（古い順）
    op_calls: Vec<FakeOpCall>,
    /// 単位 #11：書き込みを拒否するフォルダ（配下すべて：`deny_write`）
    deny_write_dirs: HashSet<PathBuf>,
    /// 単位 #11：次の 1 回だけ失敗させる台本（`fail_next`、古い順に 1 件ずつ消費）
    next_fail: Vec<(FailOp, ErrorKind)>,
    /// 単位 #11：`append_locked` が追記した行（成功したものだけ、古い順）
    appended: Vec<Vec<u8>>,
    /// 単位 #11：成功した `write_atomic_parts` の（パス, 部分の数）
    part_counts: Vec<(PathBuf, usize)>,
}

impl FsState {
    fn tick(&mut self) -> u64 {
        self.clock += 10;
        self.clock
    }

    /// 置いたファイル・フォルダ・リンク・拒否・失敗のフォルダのキーすべて。
    fn keys(&self) -> impl Iterator<Item = &PathBuf> {
        self.files
            .keys()
            .chain(self.link_dirs.keys())
            .chain(self.deny_dirs.keys())
            .chain(self.fail_dirs.keys())
    }

    /// `p` そのもの、または配下のキーがある（親は暗黙に存在する：`list_dir` と同じ）。
    fn exists(&self, p: &Path) -> bool {
        self.keys().any(|k| k.starts_with(p))
    }

    /// 大小文字を区別せずに `p` が存在するか。`except`（名前変更の元）の配下のキーは数えない。
    fn exists_ci(&self, p: &Path, except: Option<&Path>) -> bool {
        self.keys()
            .any(|k| starts_with_ci(k, p) && !except.is_some_and(|e| k.starts_with(e)))
    }

    /// フォルダとして存在するか（フォルダの項目・リンク・拒否・失敗のフォルダ、または配下のキーがある）。
    fn is_dir(&self, p: &Path) -> bool {
        self.files.get(p).is_some_and(|f| f.is_dir)
            || self.link_dirs.contains_key(p)
            || self.deny_dirs.contains_key(p)
            || self.fail_dirs.contains_key(p)
            || self.keys().any(|k| k != p && k.starts_with(p))
    }

    /// 作成・名前変更の先の親フォルダが無ければ `NotFound`（ERROR_PATH_NOT_FOUND）。
    fn check_parent(&self, p: &Path) -> Result<(), PlatformError> {
        match p.parent() {
            Some(parent) if !parent.as_os_str().is_empty() && !self.is_dir(parent) => Err(
                PlatformError::new(ErrorKind::NotFound, 3, Some(p.to_path_buf())),
            ),
            _ => Ok(()),
        }
    }

    /// `fail_next` の台本を 1 件消費する（`op` の最初の 1 件）。
    fn take_next_fail(&mut self, op: FailOp, p: &Path) -> Result<(), PlatformError> {
        match self.next_fail.iter().position(|&(o, _)| o == op) {
            Some(i) => Err(err(self.next_fail.remove(i).1, p)),
            None => Ok(()),
        }
    }

    /// `deny_write` のフォルダの配下なら `PermissionDenied`。
    fn check_write_denied(&self, p: &Path) -> Result<(), PlatformError> {
        if self.deny_write_dirs.iter().any(|d| p.starts_with(d)) {
            return Err(err(ErrorKind::PermissionDenied, p));
        }
        Ok(())
    }

    /// `fail_op` の台本。
    fn scripted(&self, p: &Path, op: FakeOp) -> Result<(), PlatformError> {
        match self.fail_ops.get(&(p.to_path_buf(), op)) {
            Some(&k) => Err(err(k, p)),
            None => Ok(()),
        }
    }

    /// `p` の直下の名前（バイト順）→ (フォルダか, 再解析ポイントか)。
    fn children(&self, p: &Path) -> BTreeMap<std::ffi::OsString, (bool, bool)> {
        let mut kids: BTreeMap<std::ffi::OsString, (bool, bool)> = BTreeMap::new();
        for k in self.keys() {
            let Ok(rest) = k.strip_prefix(p) else {
                continue;
            };
            let mut comps = rest.components();
            let Some(first) = comps.next() else {
                continue;
            };
            let name = first.as_os_str().to_os_string();
            let child = p.join(&name);
            let reparse = self.link_dirs.contains_key(&child);
            let dir = comps.next().is_some() || self.is_dir(&child);
            let e = kids.entry(name).or_insert((false, false));
            e.0 |= dir || reparse;
            e.1 |= reparse;
        }
        kids
    }

    /// 1 項目（ファイル・リンク・空になったフォルダ）を消す。読み取り専用は `PermissionDenied`、
    /// 共有違反は `Locked`（属性は外さない）。
    fn delete_one(&mut self, p: &Path) -> Result<(), PlatformError> {
        self.scripted(p, FakeOp::DeletePermanent)?;
        if let Some(f) = self.files.get(p) {
            if f.locked {
                return Err(err(ErrorKind::Locked, p));
            }
            if f.readonly_attr {
                return Err(err(ErrorKind::PermissionDenied, p));
            }
        }
        self.files.remove(p);
        self.link_dirs.remove(p);
        self.deny_dirs.remove(p);
        self.fail_dirs.remove(p);
        Ok(())
    }

    /// フォルダ `p` を深さ優先で消す（子はバイト順。最初の失敗で止める）。
    fn delete_tree(&mut self, p: &Path) -> Result<(), PlatformError> {
        if let Some(&k) = self.fail_dirs.get(p) {
            return Err(err(k, p));
        }
        if self.deny_dirs.contains_key(p) {
            return Err(err(ErrorKind::PermissionDenied, p));
        }
        for (name, (is_dir, is_reparse)) in self.children(p) {
            let child = p.join(name);
            if is_dir && !is_reparse {
                self.delete_tree(&child)?;
            } else {
                self.delete_one(&child)?;
            }
        }
        self.delete_one(p)
    }

    /// `p` とその配下を（台本・属性に関係なく）取り除く。
    fn remove_tree(&mut self, p: &Path) {
        self.files.retain(|k, _| !k.starts_with(p));
        self.link_dirs.retain(|k, _| !k.starts_with(p));
        self.deny_dirs.retain(|k, _| !k.starts_with(p));
        self.fail_dirs.retain(|k, _| !k.starts_with(p));
    }
}

/// `k` が `p` そのもの、または配下か（各要素を ASCII の大小文字を無視して比べる：Windows の近似）。
fn starts_with_ci(k: &Path, p: &Path) -> bool {
    let mut kc = k.components();
    p.components().all(|c| {
        kc.next()
            .is_some_and(|x| x.as_os_str().eq_ignore_ascii_case(c.as_os_str()))
    })
}

/// `k`（`from` の配下）を `to` の配下へ付け替えたパス。
fn rebase(k: &Path, from: &Path, to: &Path) -> PathBuf {
    match k.strip_prefix(from) {
        Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
        _ => to.to_path_buf(),
    }
}

/// `FakeFs` の作成・名前変更・完全削除の種類（`fail_op`・`op_calls` 用：単位 #9）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FakeOp {
    CreateFile,
    CreateDir,
    Rename,
    DeletePermanent,
}

/// `FakeFs::fail_next` の対象（単位 #11）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FailOp {
    /// `append_locked`
    Append,
    /// `write_atomic_parts`
    WriteParts,
    /// `create_lock`
    CreateLock,
    /// `try_claim_lock`
    ClaimLock,
    /// `delete_file`
    DeleteFile,
    /// `remove_dir`
    RemoveDir,
}

/// `create_lock`・`try_claim_lock` が返す `LockHandle` の中身。drop で `locked` を戻す（ファイルは残る）。
struct FakeLockGuard {
    state: Arc<Mutex<FsState>>,
    path: PathBuf,
}

impl Drop for FakeLockGuard {
    fn drop(&mut self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = st.files.get_mut(&self.path) {
            f.locked = false;
        }
    }
}

/// `FakeFs` の作成・名前変更・完全削除の 1 回の呼び出し（失敗したものも含む）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeOpCall {
    pub op: FakeOp,
    /// 対象（`rename` は元）
    pub path: PathBuf,
    /// `rename` の先
    pub to: Option<PathBuf>,
}

/// 種類に対応する代表的な OS エラーコード（Win32）。
fn code_of(kind: ErrorKind) -> u32 {
    match kind {
        ErrorKind::NotFound => 2,
        ErrorKind::PermissionDenied => 5,
        ErrorKind::Locked => 32,
        ErrorKind::DiskFull => 112,
        ErrorKind::InvalidName => 123,
        ErrorKind::AlreadyExists => 183,
        _ => 0,
    }
}

fn err(kind: ErrorKind, p: &Path) -> PlatformError {
    PlatformError::new(kind, code_of(kind), Some(p.to_path_buf()))
}

fn set_err(m: &mut HashMap<PathBuf, ErrorKind>, p: PathBuf, kind: Option<ErrorKind>) {
    match kind {
        Some(k) => {
            m.insert(p, k);
        }
        None => {
            m.remove(&p);
        }
    }
}

/// メモリ上のファイルシステム（`FsOps` の偽実装：contracts/platform-fs-dialogs.md §1）。
/// ファイルはキーのパスの完全一致で引く（大小文字は区別する）。
#[derive(Default)]
pub struct FakeFs {
    state: Arc<Mutex<FsState>>,
}

impl FakeFs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stat_threads(&self) -> Vec<std::thread::ThreadId> {
        self.st().stat_threads.clone()
    }

    fn st(&self) -> MutexGuard<'_, FsState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 通常のファイルを置く（mtime は単調に増える）。
    pub fn put(&self, p: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        let mut st = self.st();
        let mtime = st.tick();
        st.files.insert(
            p.into(),
            FakeFile {
                bytes: bytes.into(),
                mtime,
                ..FakeFile::default()
            },
        );
    }

    /// 属性つきでファイルを置く（`mtime` が 0 なら自動で振る）。
    pub fn put_file(&self, p: impl Into<PathBuf>, mut f: FakeFile) {
        let mut st = self.st();
        if f.mtime == 0 {
            f.mtime = st.tick();
        }
        st.files.insert(p.into(), f);
    }

    /// フォルダを置く。
    pub fn put_dir(&self, p: impl Into<PathBuf>) {
        self.put_file(
            p,
            FakeFile {
                is_dir: true,
                ..FakeFile::default()
            },
        );
    }

    /// ファイルを消す。
    pub fn remove(&self, p: &Path) {
        self.st().files.remove(p);
    }

    /// ファイルの内容。
    pub fn get(&self, p: &Path) -> Option<Vec<u8>> {
        self.st().files.get(p).map(|f| f.bytes.clone())
    }

    /// ファイルの写し（属性を含む）。
    pub fn file(&self, p: &Path) -> Option<FakeFile> {
        self.st().files.get(p).cloned()
    }

    /// 存在するファイルの属性を書き換える（無ければ何もしない）。mtime は変えない。
    pub fn with_file(&self, p: &Path, f: impl FnOnce(&mut FakeFile)) {
        if let Some(file) = self.st().files.get_mut(p) {
            f(file);
        }
    }

    /// 外部で変更されたことにする（mtime を進める）。
    pub fn touch(&self, p: &Path) {
        let mut st = self.st();
        let t = st.tick();
        if let Some(f) = st.files.get_mut(p) {
            f.mtime = t;
        }
    }

    pub fn set_readonly(&self, p: &Path, on: bool) {
        self.with_file(p, |f| f.readonly_attr = on);
    }
    pub fn set_deny_read(&self, p: &Path, on: bool) {
        self.with_file(p, |f| f.deny_read = on);
    }
    pub fn set_deny_write(&self, p: &Path, on: bool) {
        self.with_file(p, |f| f.deny_write = on);
    }
    pub fn set_locked(&self, p: &Path, on: bool) {
        self.with_file(p, |f| f.locked = on);
    }

    /// `read_file` を指定の種類で失敗させる（None で解除）。
    pub fn inject_read_error(&self, p: impl Into<PathBuf>, kind: Option<ErrorKind>) {
        set_err(&mut self.st().read_err, p.into(), kind);
    }
    /// `stat` を指定の種類で失敗させる（None で解除）。
    pub fn inject_stat_error(&self, p: impl Into<PathBuf>, kind: Option<ErrorKind>) {
        set_err(&mut self.st().stat_err, p.into(), kind);
    }
    /// `write_atomic` を指定の種類で失敗させる（None で解除）。
    pub fn inject_write_error(&self, p: impl Into<PathBuf>, kind: Option<ErrorKind>) {
        set_err(&mut self.st().write_err, p.into(), kind);
    }

    /// 列挙で `PermissionDenied` を返すフォルダを置く（単位 #8、contracts/platform-fs-listdir.md §1）。
    /// 親フォルダの列挙にはフォルダとして現れる。
    pub fn deny_dir(&self, p: impl Into<PathBuf>) {
        self.st().deny_dirs.insert(p.into(), ());
    }

    /// 再解析ポイント（ジャンクション）のフォルダ `p` を置く。親の列挙では `is_dir`・`is_reparse` が真、
    /// `p` の列挙は `target` の中身を返す。
    pub fn put_link_dir(&self, p: impl Into<PathBuf>, target: impl Into<PathBuf>) {
        self.st().link_dirs.insert(p.into(), target.into());
    }

    /// フォルダ `p` の列挙を `kind` で失敗させる（None で解除）。親の列挙にはフォルダとして現れる。
    pub fn fail_dir(&self, p: impl Into<PathBuf>, kind: Option<ErrorKind>) {
        set_err(&mut self.st().fail_dirs, p.into(), kind);
    }

    /// `list_dir` の呼び出し回数。
    pub fn list_calls(&self) -> usize {
        self.st().list_calls
    }

    /// 成功した `write_atomic` の記録（古い順）。
    pub fn writes(&self) -> Vec<FakeWrite> {
        self.st().writes.clone()
    }

    // ---- 単位 #9 の追加（contracts/platform-fileops-recycle.md §1、data-model §1.3） ----

    /// 共有なしで開かれていることにする（`rename`・`delete_permanent` が `Locked`）。`set_locked(p, true)` と同じ。
    pub fn lock(&self, p: &Path) {
        self.set_locked(p, true);
    }

    /// `p` に対する `op` を `kind` で失敗させる（None で解除）。`rename` は元・先のどちらでも効く。
    /// `delete_permanent` はフォルダの配下の各項目でも効く（そこで止まる）。
    pub fn fail_op(&self, p: impl Into<PathBuf>, op: FakeOp, kind: Option<ErrorKind>) {
        let key = (p.into(), op);
        let mut st = self.st();
        match kind {
            Some(k) => {
                st.fail_ops.insert(key, k);
            }
            None => {
                st.fail_ops.remove(&key);
            }
        }
    }

    /// 作成・名前変更・完全削除の呼び出しの記録（古い順。失敗したものも含む）。
    pub fn op_calls(&self) -> Vec<FakeOpCall> {
        self.st().op_calls.clone()
    }

    /// `op` が呼ばれた回数。
    pub fn op_count(&self, op: FakeOp) -> usize {
        self.st().op_calls.iter().filter(|c| c.op == op).count()
    }

    /// `p` そのもの、または配下に何かがある（親は暗黙に存在する）。大小文字は区別する。
    pub fn exists(&self, p: &Path) -> bool {
        self.st().exists(p)
    }

    /// `p` とその配下を取り除く（外部での削除の模擬。台本・属性に関係なく消す）。
    pub fn remove_tree(&self, p: &Path) {
        self.st().remove_tree(p);
    }

    // ---- 単位 #11 の追加（specs/011-recovery-errlog/data-model.md §1.1、contracts/platform-recovery.md §1.1） ----

    /// `dir` の配下への書き込み（`write_atomic`・`write_atomic_parts`・`append_locked`・`create_lock`）を
    /// `PermissionDenied` にする（ACL の `deny (W)` の模擬）。
    pub fn deny_write(&self, dir: impl Into<PathBuf>) {
        self.st().deny_write_dirs.insert(dir.into());
    }

    /// `deny_write` を解く。
    pub fn allow_write(&self, dir: &Path) {
        self.st().deny_write_dirs.remove(dir);
    }

    /// 次の `op` を 1 回だけ `kind` で失敗させる（何も変えない）。複数回呼ぶと呼んだ順に 1 回ずつ消費する。
    pub fn fail_next(&self, op: FailOp, kind: ErrorKind) {
        self.st().next_fail.push((op, kind));
    }

    /// `append_locked` が追記した行（成功したものだけ、古い順。渡されたバイト列のまま UTF-8 として読む）。
    pub fn appended(&self) -> Vec<String> {
        self.st()
            .appended
            .iter()
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .collect()
    }

    /// 成功した `write_atomic_parts` の（パス, 部分の数）（古い順）。
    pub fn part_counts(&self) -> Vec<(PathBuf, usize)> {
        self.st().part_counts.clone()
    }

    /// `p` のロック（`create_lock`・`try_claim_lock`・`set_locked`）が開かれている。
    pub fn is_locked(&self, p: &Path) -> bool {
        self.st().files.get(p).is_some_and(|f| f.locked)
    }

    /// 共有なしでロックを確保する（`locked` を立て、drop で戻すガードを返す）。
    fn lock_guard(&self, st: &mut FsState, p: &Path) -> LockHandle {
        if let Some(f) = st.files.get_mut(p) {
            f.locked = true;
        }
        LockHandle::new(FakeLockGuard {
            state: Arc::clone(&self.state),
            path: p.to_path_buf(),
        })
    }

    fn record(st: &mut FsState, op: FakeOp, path: &Path, to: Option<&Path>) {
        st.op_calls.push(FakeOpCall {
            op,
            path: path.to_path_buf(),
            to: to.map(Path::to_path_buf),
        });
    }

    fn create(&self, p: &Path, op: FakeOp) -> Result<(), PlatformError> {
        let mut st = self.st();
        Self::record(&mut st, op, p, None);
        st.scripted(p, op)?;
        if st.exists_ci(p, None) {
            return Err(err(ErrorKind::AlreadyExists, p));
        }
        st.check_parent(p)?;
        let mtime = st.tick();
        st.files.insert(
            p.to_path_buf(),
            FakeFile {
                is_dir: op == FakeOp::CreateDir,
                mtime,
                ..FakeFile::default()
            },
        );
        Ok(())
    }

    fn stat_of(f: &FakeFile) -> FileStat {
        FileStat {
            exists: true,
            is_dir: f.is_dir,
            readonly_attr: f.readonly_attr,
            mtime: f.mtime,
            size: f.bytes.len() as u64,
        }
    }
}

impl FsOps for FakeFs {
    fn read_file(
        &self,
        p: &Path,
        limit: u64,
        progress: &dyn Fn(u64, u64),
    ) -> Result<FileRead, PlatformError> {
        let read = {
            let st = self.st();
            if let Some(&k) = st.read_err.get(p) {
                return Err(err(k, p));
            }
            let Some(f) = st.files.get(p) else {
                return Err(err(ErrorKind::NotFound, p));
            };
            if f.is_dir {
                return Err(err(ErrorKind::InvalidName, p));
            }
            if f.deny_read {
                return Err(err(ErrorKind::PermissionDenied, p));
            }
            if f.locked {
                return Err(err(ErrorKind::Locked, p));
            }
            let total = f.bytes.len() as u64;
            if total > limit {
                return Err(PlatformError::new(
                    ErrorKind::TooLarge,
                    0,
                    Some(p.to_path_buf()),
                ));
            }
            FileRead {
                bytes: f.bytes.clone(),
                read_only: f.readonly_attr || f.deny_write,
                baseline: Baseline {
                    mtime: f.mtime,
                    size: total,
                },
                final_path: f.final_path.clone().unwrap_or_else(|| p.to_path_buf()),
            }
        };
        let total = read.bytes.len() as u64;
        if total > PROGRESS_MIN_TOTAL {
            let mut done = PROGRESS_STEP;
            while done <= total {
                progress(done, total);
                done += PROGRESS_STEP;
            }
        }
        Ok(read)
    }

    fn stat(&self, p: &Path) -> Result<FileStat, PlatformError> {
        let mut st = self.st();
        st.stat_threads.push(std::thread::current().id());
        if let Some(&k) = st.stat_err.get(p) {
            return Err(err(k, p));
        }
        Ok(st.files.get(p).map(Self::stat_of).unwrap_or_default())
    }

    fn write_atomic(
        &self,
        p: &Path,
        bytes: &[u8],
        expected: Option<Baseline>,
    ) -> Result<SaveOutcome, PlatformError> {
        let mut st = self.st();
        if let Some(&k) = st.write_err.get(p) {
            return Err(err(k, p));
        }
        st.check_write_denied(p)?;
        if let Some(f) = st.files.get(p) {
            if f.is_dir {
                return Err(err(ErrorKind::InvalidName, p));
            }
            if f.deny_write || f.readonly_attr {
                return Err(err(ErrorKind::PermissionDenied, p));
            }
            if f.locked {
                return Err(err(ErrorKind::Locked, p));
            }
            if let Some(exp) = expected {
                let cur = Self::stat_of(f);
                if cur.baseline() != exp {
                    return Ok(SaveOutcome::ExternallyModified(cur));
                }
            }
        }
        let mtime = st.tick();
        let entry = st.files.entry(p.to_path_buf()).or_default();
        entry.bytes = bytes.to_vec();
        entry.mtime = mtime;
        st.writes.push(FakeWrite {
            path: p.to_path_buf(),
            bytes: bytes.to_vec(),
            expected,
        });
        Ok(SaveOutcome::Saved(Baseline {
            mtime,
            size: bytes.len() as u64,
        }))
    }

    /// 置いたファイル・フォルダ・リンク・拒否・失敗のフォルダのパスから直下を作る（親は暗黙に存在する）。
    /// 順序は名前のバイト順（自然順ではない：並べ替えは呼び出し側）。
    fn list_dir(
        &self,
        p: &Path,
        chunk: &mut dyn FnMut(Vec<DirEntry>),
    ) -> Result<(), PlatformError> {
        let entries = {
            let mut st = self.st();
            st.list_calls += 1;
            if let Some(&k) = st.fail_dirs.get(p) {
                return Err(err(k, p));
            }
            if st.deny_dirs.contains_key(p) {
                return Err(err(ErrorKind::PermissionDenied, p));
            }
            let dir = st
                .link_dirs
                .get(p)
                .cloned()
                .unwrap_or_else(|| p.to_path_buf());
            if st.files.get(&dir).is_some_and(|f| !f.is_dir) {
                // ERROR_DIRECTORY（267）：ファイルを渡した
                return Err(PlatformError::new(
                    ErrorKind::NotFound,
                    267,
                    Some(p.to_path_buf()),
                ));
            }
            let mut exists =
                st.files.get(&dir).is_some_and(|f| f.is_dir) || st.link_dirs.contains_key(&dir);
            // 名前 → (is_dir, is_reparse)
            let mut kids: BTreeMap<std::ffi::OsString, (bool, bool)> = BTreeMap::new();
            let keys = st
                .files
                .iter()
                .map(|(k, f)| (k, f.is_dir))
                .chain(st.link_dirs.keys().map(|k| (k, true)))
                .chain(st.deny_dirs.keys().map(|k| (k, true)))
                .chain(st.fail_dirs.keys().map(|k| (k, true)));
            for (k, is_dir) in keys {
                let Ok(rest) = k.strip_prefix(&dir) else {
                    continue;
                };
                let mut comps = rest.components();
                let Some(first) = comps.next() else {
                    continue; // `dir` そのもの
                };
                exists = true;
                let name = first.as_os_str().to_os_string();
                let deeper = comps.next().is_some();
                let reparse = st.link_dirs.contains_key(&dir.join(&name));
                let e = kids.entry(name).or_insert((false, false));
                e.0 |= deeper || is_dir || reparse;
                e.1 |= reparse;
            }
            if !exists {
                return Err(err(ErrorKind::NotFound, p));
            }
            kids.into_iter()
                .map(|(name, (is_dir, is_reparse))| DirEntry {
                    name,
                    is_dir,
                    is_reparse,
                })
                .collect::<Vec<_>>()
        };
        let mut it = entries.into_iter().peekable();
        while it.peek().is_some() {
            chunk(it.by_ref().take(LIST_CHUNK).collect());
        }
        Ok(())
    }

    /// 既存（大小文字を区別しない）なら `AlreadyExists`（中身は変えない）、親が無ければ `NotFound`。
    fn create_file(&self, p: &Path) -> Result<(), PlatformError> {
        self.create(p, FakeOp::CreateFile)
    }

    fn create_dir(&self, p: &Path) -> Result<(), PlatformError> {
        self.create(p, FakeOp::CreateDir)
    }

    /// 置き換えない。大小文字だけの変更は成功。元・その配下が共有違反なら `Locked`（読み取り専用は名前変更を
    /// 妨げない）。フォルダは配下ごと付け替える（属性・内容はそのまま）。
    fn rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        fn move_keys<V>(m: &mut HashMap<PathBuf, V>, from: &Path, to: &Path) {
            let keys: Vec<PathBuf> = m.keys().filter(|k| k.starts_with(from)).cloned().collect();
            for k in keys {
                if let Some(v) = m.remove(&k) {
                    m.insert(rebase(&k, from, to), v);
                }
            }
        }
        let mut st = self.st();
        Self::record(&mut st, FakeOp::Rename, from, Some(to));
        st.scripted(from, FakeOp::Rename)?;
        st.scripted(to, FakeOp::Rename)?;
        if !st.exists(from) {
            return Err(err(ErrorKind::NotFound, from));
        }
        if st.exists_ci(to, Some(from)) {
            return Err(err(ErrorKind::AlreadyExists, to));
        }
        st.check_parent(to)?;
        if st
            .files
            .iter()
            .any(|(k, f)| f.locked && k.starts_with(from))
        {
            return Err(err(ErrorKind::Locked, from));
        }
        move_keys(&mut st.files, from, to);
        move_keys(&mut st.link_dirs, from, to);
        move_keys(&mut st.deny_dirs, from, to);
        move_keys(&mut st.fail_dirs, from, to);
        Ok(())
    }

    /// ファイル・リンクはそれだけ、フォルダは子をバイト順に深さ優先で消してから自身を消す。最初の失敗
    /// （読み取り専用 → `PermissionDenied`、共有違反 → `Locked`、`fail_op`、列挙の拒否・失敗）で止め、
    /// それまでに消した項目は消えたまま。
    fn delete_permanent(&self, p: &Path) -> Result<(), PlatformError> {
        let mut st = self.st();
        Self::record(&mut st, FakeOp::DeletePermanent, p, None);
        if !st.exists(p) {
            return Err(err(ErrorKind::NotFound, p));
        }
        if st.link_dirs.contains_key(p) || !st.is_dir(p) {
            st.delete_one(p)
        } else {
            st.delete_tree(p)
        }
    }

    /// ファイル 1 つ。無ければ `NotFound`、フォルダは `PermissionDenied`（`DeleteFileW`）、読み取り専用は
    /// `PermissionDenied`、共有違反（ロック）は `Locked`。
    fn delete_file(&self, p: &Path) -> Result<(), PlatformError> {
        let mut st = self.st();
        st.take_next_fail(FailOp::DeleteFile, p)?;
        if !st.exists(p) {
            return Err(err(ErrorKind::NotFound, p));
        }
        if st.is_dir(p) {
            return Err(err(ErrorKind::PermissionDenied, p));
        }
        let f = st.files.get(p).cloned().unwrap_or_default();
        if f.locked {
            return Err(err(ErrorKind::Locked, p));
        }
        if f.readonly_attr {
            return Err(err(ErrorKind::PermissionDenied, p));
        }
        st.files.remove(p);
        Ok(())
    }

    /// 空のフォルダだけ。無ければ `NotFound`、ファイルは `InvalidName`、中身があれば `Io`（コード 145、
    /// ERROR_DIR_NOT_EMPTY）で残す。
    fn remove_dir(&self, p: &Path) -> Result<(), PlatformError> {
        let mut st = self.st();
        st.take_next_fail(FailOp::RemoveDir, p)?;
        if !st.exists(p) {
            return Err(err(ErrorKind::NotFound, p));
        }
        if st.files.get(p).is_some_and(|f| !f.is_dir) {
            return Err(err(ErrorKind::InvalidName, p));
        }
        if st.keys().any(|k| k != p && k.starts_with(p)) {
            return Err(PlatformError::new(
                ErrorKind::Io,
                145,
                Some(p.to_path_buf()),
            ));
        }
        st.files.remove(p);
        st.link_dirs.remove(p);
        st.deny_dirs.remove(p);
        st.fail_dirs.remove(p);
        Ok(())
    }

    /// `write_atomic(p, 連結, None)` と同じ（`deny_write`・`fail_next(WriteParts)` を含む）。部分の数は
    /// `part_counts()` に残る。
    fn write_atomic_stream(
        &self,
        p: &Path,
        parts: &mut dyn Iterator<Item = &[u8]>,
    ) -> Result<(), PlatformError> {
        self.st().take_next_fail(FailOp::WriteParts, p)?;
        let mut all: Vec<u8> = Vec::new();
        let mut n = 0;
        for s in parts {
            all.extend_from_slice(s);
            n += 1;
        }
        self.write_atomic(p, &all, None)?;
        self.st().part_counts.push((p.to_path_buf(), n));
        Ok(())
    }

    /// 1 回の追記を不可分に扱う。`rotate(現在の大きさ)` が真で `p` があれば `rotated` へ置き換えて名前を
    /// 変え、親フォルダが無ければ作り、`line` を追記する。`mutex`・`wait_ms` は使わない
    /// （取れない状況は `fail_next(Append, Locked)` で作る）。
    fn append_locked(
        &self,
        p: &Path,
        rotate: &dyn Fn(u64) -> bool,
        rotated: &Path,
        line: &[u8],
        _mutex: &str,
        _wait_ms: u32,
    ) -> Result<(), PlatformError> {
        let mut st = self.st();
        st.take_next_fail(FailOp::Append, p)?;
        st.check_write_denied(p)?;
        if let Some(f) = st.files.get(p) {
            if f.is_dir {
                return Err(err(ErrorKind::InvalidName, p));
            }
            if f.deny_write || f.readonly_attr {
                return Err(err(ErrorKind::PermissionDenied, p));
            }
            if rotate(f.bytes.len() as u64) {
                st.check_write_denied(rotated)?;
                if let Some(f) = st.files.remove(p) {
                    st.files.insert(rotated.to_path_buf(), f);
                }
            }
        }
        let parent = p.parent().filter(|d| !d.as_os_str().is_empty());
        if let Some(parent) = parent
            && !st.is_dir(parent)
        {
            let mtime = st.tick();
            st.files.insert(
                parent.to_path_buf(),
                FakeFile {
                    is_dir: true,
                    mtime,
                    ..FakeFile::default()
                },
            );
        }
        let mtime = st.tick();
        let entry = st.files.entry(p.to_path_buf()).or_default();
        entry.bytes.extend_from_slice(line);
        entry.mtime = mtime;
        st.appended.push(line.to_vec());
        Ok(())
    }

    /// 共有なし：既にあれば（大小文字を区別しない）`AlreadyExists`。保持している間、他の読み書き・削除・
    /// 名前変更・`try_claim_lock` は共有違反（`Locked`／`InUse`）。drop で開放（ファイルは残る）。
    fn create_lock(&self, p: &Path, content: &[u8]) -> Result<LockHandle, PlatformError> {
        let mut st = self.st();
        st.take_next_fail(FailOp::CreateLock, p)?;
        st.check_write_denied(p)?;
        if st.exists_ci(p, None) {
            return Err(err(ErrorKind::AlreadyExists, p));
        }
        let mtime = st.tick();
        st.files.insert(
            p.to_path_buf(),
            FakeFile {
                bytes: content.to_vec(),
                mtime,
                ..FakeFile::default()
            },
        );
        Ok(self.lock_guard(&mut st, p))
    }

    /// 無ければ作らずに `Missing`、共有違反なら `InUse`、読めなければ `PermissionDenied`、
    /// それ以外は確保して `Claimed`（保持している間は他が `InUse`）。
    fn try_claim_lock(&self, p: &Path) -> Result<LockClaim, PlatformError> {
        let mut st = self.st();
        st.take_next_fail(FailOp::ClaimLock, p)?;
        let Some(f) = st.files.get(p) else {
            return Ok(LockClaim::Missing);
        };
        if f.is_dir {
            return Err(err(ErrorKind::InvalidName, p));
        }
        if f.locked {
            return Ok(LockClaim::InUse);
        }
        if f.deny_read {
            return Err(err(ErrorKind::PermissionDenied, p));
        }
        Ok(LockClaim::Claimed(self.lock_guard(&mut st, p)))
    }
}

/// `Recycle` の偽実装（contracts/platform-fileops-recycle.md §2 の RB01〜RB03、data-model §1.2）。
///
/// パスごとの台本（`script`）で結果を決める。台本の無いパスは `script_all` の値、それも無ければ
/// 実物に近い既定：無ければ `NotFound`、配下に共有違反があれば `Locked`、他は `Recycled`。
/// `Recycled` のときは共有の `FakeFs` から項目を配下ごと消し、`recycled()` に記録する。
pub struct FakeRecycle {
    fs: Arc<FakeFs>,
    state: Mutex<RecycleState>,
}

/// `FakeRecycle` の台本の 1 つ。
pub type RecycleScript = Result<RecycleOutcome, ErrorKind>;

#[derive(Default)]
struct RecycleState {
    script: HashMap<PathBuf, RecycleScript>,
    all: Option<RecycleScript>,
    calls: Vec<PathBuf>,
    recycled: Vec<PathBuf>,
}

impl FakeRecycle {
    pub fn new(fs: Arc<FakeFs>) -> Self {
        Self {
            fs,
            state: Mutex::new(RecycleState::default()),
        }
    }

    fn st(&self) -> MutexGuard<'_, RecycleState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `p` の結果を決める（`Ok(Recycled)`／`Ok(CannotRecycle)`／`Err(kind)`）。何度でも同じ結果を返す。
    pub fn script(&self, p: impl Into<PathBuf>, r: RecycleScript) {
        self.st().script.insert(p.into(), r);
    }

    /// 台本の無いすべてのパスの結果を決める（None で実物に近い既定へ戻す）。
    pub fn script_all(&self, r: Option<RecycleScript>) {
        self.st().all = r;
    }

    /// `move_to_recycle` に渡されたパス（古い順）。
    pub fn calls(&self) -> Vec<PathBuf> {
        self.st().calls.clone()
    }

    /// ごみ箱へ移したパス（古い順）。
    pub fn recycled(&self) -> Vec<PathBuf> {
        self.st().recycled.clone()
    }
}

impl Recycle for FakeRecycle {
    fn move_to_recycle(&self, p: &Path) -> Result<RecycleOutcome, PlatformError> {
        let mut st = self.st();
        st.calls.push(p.to_path_buf());
        let r = match st.script.get(p).copied().or(st.all) {
            Some(r) => r,
            None => {
                let fs = self.fs.st();
                if !fs.exists(p) {
                    Err(ErrorKind::NotFound)
                } else if fs.files.iter().any(|(k, f)| f.locked && k.starts_with(p)) {
                    Err(ErrorKind::Locked)
                } else {
                    Ok(RecycleOutcome::Recycled)
                }
            }
        };
        match r {
            Ok(RecycleOutcome::Recycled) => {
                self.fs.st().remove_tree(p);
                st.recycled.push(p.to_path_buf());
                Ok(RecycleOutcome::Recycled)
            }
            Ok(RecycleOutcome::CannotRecycle) => Ok(RecycleOutcome::CannotRecycle),
            Err(k) => Err(err(k, p)),
        }
    }
}

/// `Paths` の偽実装：`normalize` は恒等（注入したエラーを除く）、`same_path` は ASCII の大小文字を無視した比較。
#[derive(Default)]
pub struct FakePaths {
    fail: Mutex<HashMap<PathBuf, ErrorKind>>,
    /// `data_dir` の値（既定は `None`：単位 #11）
    data: Mutex<Option<PathBuf>>,
    /// `home_dir` の値（既定は `None`：単位 #12）
    home: Mutex<Option<PathBuf>>,
}

impl FakePaths {
    pub fn new() -> Self {
        Self::default()
    }

    /// `normalize` を指定の種類で失敗させる（None で解除）。
    pub fn inject_normalize_error(&self, p: impl Into<PathBuf>, kind: Option<ErrorKind>) {
        set_err(
            &mut self.fail.lock().unwrap_or_else(|e| e.into_inner()),
            p.into(),
            kind,
        );
    }
}

impl FakePaths {
    /// `data_dir()` の値を決める（None で解除）。
    pub fn set_data_dir(&self, dir: Option<PathBuf>) {
        *self.data.lock().unwrap_or_else(|e| e.into_inner()) = dir;
    }

    /// `data_dir()` が `dir` を返す `FakePaths`。
    pub fn with_data_dir(dir: impl Into<PathBuf>) -> Self {
        let p = Self::new();
        p.set_data_dir(Some(dir.into()));
        p
    }

    /// `home_dir()` の値を決める（None で解除。単位 #12）。
    pub fn set_home_dir(&self, dir: Option<PathBuf>) {
        *self.home.lock().unwrap_or_else(|e| e.into_inner()) = dir;
    }

    /// `home_dir()` が `dir` を返す `FakePaths`。
    pub fn with_home_dir(dir: impl Into<PathBuf>) -> Self {
        let p = Self::new();
        p.set_home_dir(Some(dir.into()));
        p
    }
}

impl Paths for FakePaths {
    fn data_dir(&self) -> Option<PathBuf> {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.home.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn normalize(&self, p: &Path) -> Result<PathBuf, PlatformError> {
        let m = self.fail.lock().unwrap_or_else(|e| e.into_inner());
        match m.get(p) {
            Some(&k) => Err(err(k, p)),
            None => Ok(p.to_path_buf()),
        }
    }

    fn same_path(&self, a: &Path, b: &Path) -> bool {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    }
}

/// テスト用の整形器（platform-ui-ext.md §7）：半角 8 DIP、全角（U+1100 以上）と絵文字の書記素 16 DIP、
/// `line_h` 20、`ascent` 15、`digit_w`／`space_w` 8、タブは次の 32 DIP の倍数。`stops` は書記素境界ごと。
/// 書記素の判定は簡易表（結合文字・濁点・異体字セレクター・肌の色・ZWJ とその次の文字を前に付ける）。
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeShaper;

/// `FakeShaper::shape_grid_line` の呼び出しの記録 1 件（単位 #12）。
#[derive(Clone, Debug, PartialEq)]
pub struct GridCall {
    pub key: LayoutKey,
    pub text: String,
    pub cell_w: f32,
    pub cells: Vec<u8>,
    pub bold: Vec<(u32, u32)>,
}

thread_local! {
    /// `FakeShaper` の現在のフォント設定（`FakeWindow::set_fonts` が更新。既定は 11 pt）。
    static FONT_CONFIG: RefCell<FontConfig> = RefCell::new(FontConfig::default());
    /// `FakeShaper` は値のない型（`Copy`）なので、記録はスレッドごとに持つ（試験は 1 スレッドで動く）。
    static GRID_CALLS: RefCell<Vec<GridCall>> = const { RefCell::new(Vec::new()) };
    /// `forget_owner` に渡された持ち主（古い順）。
    static FORGOTTEN: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// テスト用の偽の `Display`（ライト設定とフォント一覧）。
#[derive(Clone, Debug)]
pub struct FakeDisplay {
    pub light: Option<bool>,
    pub fonts: Vec<FontFamily>,
}

impl Default for FakeDisplay {
    fn default() -> Self {
        let f = |name: &str, mono: bool| FontFamily {
            name: name.to_owned(),
            mono,
        };
        Self {
            light: Some(true),
            fonts: vec![
                f("Cascadia Mono", true),
                f("Consolas", true),
                f("Segoe UI", false),
            ],
        }
    }
}

impl Display for FakeDisplay {
    fn apps_use_light_theme(&self) -> Option<bool> {
        self.light
    }
    fn font_exists(&self, name: &str) -> bool {
        self.fonts.iter().any(|f| f.name == name)
    }
    fn font_families(&self) -> Vec<FontFamily> {
        self.fonts.clone()
    }
}

/// 寸法の基準の文字サイズ（pt）。この大きさで line_h 20・digit_w 8。
const BASE_PT: f32 = 11.0;

impl FakeShaper {
    /// 役割ごとの寸法の倍率（Ui は 1。Editor・Terminal は size_pt / 11）。
    fn scale(font: FontRole) -> f32 {
        FONT_CONFIG.with(|c| {
            let c = c.borrow();
            match font {
                FontRole::Ui => 1.0,
                FontRole::Editor => f32::from(c.editor.size_pt) / BASE_PT,
                FontRole::Terminal => f32::from(c.terminal.size_pt) / BASE_PT,
            }
        })
    }
    /// このスレッドで記録された `shape_grid_line` の呼び出し（古い順）。
    pub fn grid_calls() -> Vec<GridCall> {
        GRID_CALLS.with(|c| c.borrow().clone())
    }
    /// `grid_calls` の記録を空にする。
    pub fn clear_grid_calls() {
        GRID_CALLS.with(|c| c.borrow_mut().clear());
    }
    /// このスレッドで `forget_owner` に渡された持ち主（古い順）。
    pub fn forgotten_owners() -> Vec<u32> {
        FORGOTTEN.with(|c| c.borrow().clone())
    }

    /// 前の文字に付く（書記素を切らない）文字か。
    fn extends(c: char) -> bool {
        matches!(c as u32,
            0x0300..=0x036F | 0x3099..=0x309A | 0x200D | 0xFE00..=0xFE0F | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F)
    }

    /// 書記素の先頭の文字の幅。
    fn width(c: char) -> f32 {
        if (c as u32) >= 0x1100 { 16.0 } else { 8.0 }
    }

    /// 書記素の先頭（バイト位置と文字）。最後に `(text.len(), None)` を付ける。
    pub fn graphemes(text: &str) -> Vec<(usize, Option<char>)> {
        let mut out = Vec::new();
        let mut prev_zwj = false;
        for (i, c) in text.char_indices() {
            if i == 0 || !(Self::extends(c) || prev_zwj) {
                out.push((i, Some(c)));
            }
            prev_zwj = c == '\u{200D}';
        }
        out.push((text.len(), None));
        out
    }
}

impl TextShaper for FakeShaper {
    fn font_metrics(&self, font: FontRole) -> FontMetrics {
        let k = Self::scale(font);
        FontMetrics {
            line_h: 20.0 * k,
            ascent: 15.0 * k,
            digit_w: 8.0 * k,
            space_w: 8.0 * k,
        }
    }
    fn shape_line(&self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine {
        let k = Self::scale(font);
        let g = Self::graphemes(text);
        let mut stops = Vec::with_capacity(g.len());
        let mut x = 0.0f32;
        for (pos, first) in g {
            stops.push((pos as u32, x));
            match first {
                Some('\t') => x = ((x / (32.0 * k)).floor() + 1.0) * 32.0 * k,
                Some(c) => x += Self::width(c) * k,
                None => {}
            }
        }
        ShapedLine {
            handle: LayoutHandle {
                key,
                font,
                text: text.to_owned(),
            },
            width: x,
            stops,
        }
    }
    fn shape_grid_line(
        &self,
        key: LayoutKey,
        text: &str,
        font: FontRole,
        cell_w: f32,
        cells: &[u8],
        bold: &[(u32, u32)],
    ) -> ShapedLine {
        GRID_CALLS.with(|c| {
            c.borrow_mut().push(GridCall {
                key,
                text: text.to_owned(),
                cell_w,
                cells: cells.to_vec(),
                bold: bold.to_vec(),
            })
        });
        self.shape_line(key, text, font)
    }
    fn measure(&self, text: &str, font: FontRole) -> SizeDip {
        let key = LayoutKey {
            owner: 0,
            line: 0,
            revision: 0,
        };
        SizeDip {
            w: self.shape_line(key, text, font).width,
            h: 20.0 * Self::scale(font),
        }
    }
    fn forget_owner(&self, owner: u32) {
        FORGOTTEN.with(|c| c.borrow_mut().push(owner));
    }
}

// ---- 単位 #12：疑似コンソールの偽実装（contracts/platform-pty.md §1.1） ----

#[derive(Default)]
struct PtyState {
    sink: Option<Box<dyn PtySink>>,
    /// `spawn_err` を流した（以後 end・output を捨てる：P2）。
    spawn_failed: bool,
    /// `end` を流した（以後 output・write を捨てる：P3・P4）。
    ended: bool,
    writes: Vec<Vec<u8>>,
    resizes: Vec<(u16, u16)>,
    closes: usize,
    joins: usize,
    waits: Vec<u32>,
    process_count: Option<usize>,
    children: Vec<String>,
}

type PtyShared = Arc<Mutex<PtyState>>;

/// `start` の全体の記録と、起動に成功した順のセッションごとの状態（019：複数のセッション）。
#[derive(Default)]
struct PtyRoot {
    sessions: Vec<PtyShared>,
    /// 起動に成功した数（次の `sessions` の添字）。
    spawned: usize,
    starts: usize,
    last_spec: Option<PtySpec>,
    fail_start: Option<PlatformError>,
}

type PtyRootShared = Arc<Mutex<PtyRoot>>;

fn root_lock(r: &PtyRootShared) -> MutexGuard<'_, PtyRoot> {
    r.lock().unwrap_or_else(|e| e.into_inner())
}

/// `i` 番目のセッションの状態（まだ起動していなくても先に作る）。
fn session_at(root: &PtyRootShared, i: usize) -> PtyShared {
    let mut r = root_lock(root);
    while r.sessions.len() <= i {
        r.sessions.push(PtyShared::default());
    }
    r.sessions[i].clone()
}

fn pty_lock(s: &PtyShared) -> MutexGuard<'_, PtyState> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// `sink` を一時的に取り出して `f` を呼ぶ（呼び出し中は Mutex を持たないので、sink の中から handle を触れる）。
fn with_sink<R>(s: &PtyShared, f: impl FnOnce(&mut dyn PtySink) -> R) -> Option<R> {
    let mut sink = pty_lock(s).sink.take()?;
    let r = f(sink.as_mut());
    let mut st = pty_lock(s);
    if st.sink.is_none() {
        st.sink = Some(sink);
    }
    Some(r)
}

/// `Pty` の偽実装。`start` は記録するだけで、通知は `FakePtyHandle` から同じスレッドで流す。
#[derive(Clone)]
pub struct FakePty {
    root: PtyRootShared,
}

/// `FakePty` の試験側の操作・記録の取り出し。`FakePty::new` の返す値は 1 つ目に起動したセッション
/// （添字 0）を操作する。複数あるときは [`FakePtyHandle::session`] で n 番目を取る。
#[derive(Clone)]
pub struct FakePtyHandle {
    root: PtyRootShared,
    state: PtyShared,
}

impl FakePty {
    pub fn new() -> (FakePty, FakePtyHandle) {
        let root: PtyRootShared = Arc::default();
        let state = session_at(&root, 0);
        (
            FakePty { root: root.clone() },
            FakePtyHandle { root, state },
        )
    }
}

impl Pty for FakePty {
    fn start(
        &self,
        spec: PtySpec,
        sink: Box<dyn PtySink>,
    ) -> Result<Box<dyn PtyControl>, PlatformError> {
        let index = {
            let mut r = root_lock(&self.root);
            r.starts += 1;
            r.last_spec = Some(spec);
            if let Some(e) = r.fail_start.clone() {
                return Err(e);
            }
            r.spawned += 1;
            r.spawned - 1
        };
        let state = session_at(&self.root, index);
        let mut st = pty_lock(&state);
        st.sink = Some(sink);
        st.spawn_failed = false;
        st.ended = false;
        drop(st);
        Ok(Box::new(FakePtyControl { state }))
    }
}

impl FakePtyHandle {
    /// 起動に成功した順で `i` 番目のセッションを操作する handle（起動の前でも取れる）。
    pub fn session(&self, i: usize) -> FakePtyHandle {
        FakePtyHandle {
            root: self.root.clone(),
            state: session_at(&self.root, i),
        }
    }
    /// 起動に成功したセッションの数。
    pub fn spawned(&self) -> usize {
        root_lock(&self.root).spawned
    }
    /// `start` の呼び出し回数（失敗させたものも数える。全セッションの合計）。
    pub fn starts(&self) -> usize {
        root_lock(&self.root).starts
    }
    /// 最後の `start` に渡された `PtySpec`。
    pub fn last_spec(&self) -> Option<PtySpec> {
        root_lock(&self.root).last_spec.clone()
    }
    /// `Some` なら `start` 自体が `Err` を返す。`None` で戻す。
    pub fn fail_start(&self, e: Option<PlatformError>) {
        root_lock(&self.root).fail_start = e;
    }
    /// `sink.spawned(Ok(..))` を呼ぶ。
    pub fn spawn_ok(&self, pid: u32, name: &str) {
        let info = SpawnInfo {
            shell_pid: pid,
            shell_name: name.to_owned(),
        };
        with_sink(&self.state, |s| s.spawned(Ok(info)));
    }
    /// `sink.spawned(Err(e))` を呼ぶ。以後 end・output は捨てる（P2）。
    pub fn spawn_err(&self, e: PlatformError) {
        pty_lock(&self.state).spawn_failed = true;
        with_sink(&self.state, |s| s.spawned(Err(e)));
    }
    /// `sink.output` を呼び、`reply`（入力の待ち行列へ積む分）を返す。end・spawn_err の後は捨てて空。
    pub fn output(&self, bytes: &[u8]) -> Vec<u8> {
        {
            let st = pty_lock(&self.state);
            if st.ended || st.spawn_failed {
                return Vec::new();
            }
        }
        let mut reply = Vec::new();
        with_sink(&self.state, |s| s.output(bytes, &mut reply));
        reply
    }
    /// `sink.ended` を呼ぶ（1 回だけ。spawn_err の後・2 回目以降は捨てる）。
    pub fn end(&self, reason: EndReason, code: Option<u32>) {
        {
            let mut st = pty_lock(&self.state);
            if st.ended || st.spawn_failed {
                return;
            }
            st.ended = true;
        }
        with_sink(&self.state, |s| s.ended(PtyEnd { reason, code }));
    }
    /// `PtyControl::write` の記録（end の後は含まない）。
    pub fn writes(&self) -> Vec<Vec<u8>> {
        pty_lock(&self.state).writes.clone()
    }
    pub fn resizes(&self) -> Vec<(u16, u16)> {
        pty_lock(&self.state).resizes.clone()
    }
    pub fn closes(&self) -> usize {
        pty_lock(&self.state).closes
    }
    pub fn joins(&self) -> usize {
        pty_lock(&self.state).joins
    }
    /// `wait(timeout_ms)` の引数の記録。
    pub fn waits(&self) -> Vec<u32> {
        pty_lock(&self.state).waits.clone()
    }
    /// `PtyControl::process_count` が返す値。
    pub fn set_process_count(&self, n: Option<usize>) {
        pty_lock(&self.state).process_count = n;
    }
    /// `PtyControl::child_names` が返す名前（`max` 個までに切る）。
    pub fn set_children(&self, names: Vec<String>) {
        pty_lock(&self.state).children = names;
    }
}

struct FakePtyControl {
    state: PtyShared,
}

impl PtyControl for FakePtyControl {
    fn write(&self, bytes: Vec<u8>) {
        let mut st = pty_lock(&self.state);
        if !st.ended {
            st.writes.push(bytes);
        }
    }
    fn resize(&self, cols: u16, rows: u16) {
        pty_lock(&self.state).resizes.push((cols, rows));
    }
    fn process_count(&self) -> Option<usize> {
        pty_lock(&self.state).process_count
    }
    fn child_names(&self, max: usize) -> Vec<String> {
        pty_lock(&self.state)
            .children
            .iter()
            .take(max)
            .cloned()
            .collect()
    }
    fn close(&self) {
        pty_lock(&self.state).closes += 1;
    }
    fn wait(&self, timeout_ms: u32) -> bool {
        pty_lock(&self.state).waits.push(timeout_ms);
        true
    }
    fn join(self: Box<Self>) {
        pty_lock(&self.state).joins += 1;
    }
}

/// `RecordingRenderer` が記録する描画命令。
#[derive(Clone, Debug, PartialEq)]
pub enum DrawOp {
    FillRect {
        r: RectDip,
        c: Color,
    },
    DrawText {
        s: String,
        font: FontRole,
        origin: PointDip,
        c: Color,
    },
    DrawLine {
        a: PointDip,
        b: PointDip,
        c: Color,
        width: f32,
    },
    StrokeRect {
        r: RectDip,
        c: Color,
        width: f32,
    },
    /// `draw_shaped`（テキスト、そのバイト数、左上、既定の色、色の範囲：単位 #6）。
    DrawShaped {
        text: String,
        len: usize,
        origin: PointDip,
        c: Color,
        runs: Vec<ColorRun>,
    },
}

/// 描画命令を `ops` に記録する `Renderer`。
#[derive(Default)]
pub struct RecordingRenderer {
    pub ops: Vec<DrawOp>,
    /// `draw_transient_text` で描いた文字列（キャッシュに入れない描画。`ops` にも `DrawText` として入る）
    pub transient: Vec<String>,
}

impl RecordingRenderer {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Renderer for RecordingRenderer {
    fn fill_rect(&mut self, r: RectDip, c: Color) {
        self.ops.push(DrawOp::FillRect { r, c });
    }
    fn draw_transient_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color) {
        self.transient.push(s.to_owned());
        self.draw_text(s, font, origin, c);
    }
    fn draw_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color) {
        self.ops.push(DrawOp::DrawText {
            s: s.to_owned(),
            font,
            origin,
            c,
        });
    }
    /// 文字数 × 7 DIP、高さ 16 DIP。
    fn measure_text(&mut self, s: &str, _font: FontRole) -> SizeDip {
        SizeDip {
            w: s.chars().count() as f32 * 7.0,
            h: 16.0,
        }
    }
    fn draw_line(&mut self, a: PointDip, b: PointDip, c: Color, width: f32) {
        self.ops.push(DrawOp::DrawLine { a, b, c, width });
    }
    fn stroke_rect(&mut self, r: RectDip, c: Color, width: f32) {
        self.ops.push(DrawOp::StrokeRect { r, c, width });
    }
    fn draw_shaped(
        &mut self,
        line: &ShapedLine,
        origin: PointDip,
        default: Color,
        runs: &[ColorRun],
    ) {
        self.ops.push(DrawOp::DrawShaped {
            text: line.handle.text.clone(),
            len: line.handle.text.len(),
            origin,
            c: default,
            runs: runs.to_vec(),
        });
    }
}

#[cfg(test)]
mod tests {
    // PF01: FakeDisplay の font_exists・font_families
    #[test]
    fn pf01_fake_display_fonts() {
        let d = FakeDisplay::default();
        assert!(d.font_exists("Consolas"));
        assert!(!d.font_exists("NoSuchFont"));
        let fams = d.font_families();
        assert_eq!(fams.len(), 3);
        assert!(fams.iter().any(|f| f.name == "Consolas" && f.mono));
        assert!(fams.iter().any(|f| f.name == "Segoe UI" && !f.mono));
        assert_eq!(d.apps_use_light_theme(), Some(true));
    }

    // PF02: set_fonts の記録と Terminal の寸法が size_pt に比例
    #[test]
    fn pf02_set_fonts_recorded_and_scaled() {
        use crate::ui::FontSpec;
        let win = FakeWindow::default();
        let base = win.shaper().font_metrics(FontRole::Terminal);
        assert_eq!(base.digit_w, 8.0);
        assert_eq!(base.line_h, 20.0);
        let cfg = FontConfig {
            terminal: FontSpec {
                family: "Consolas".to_owned(),
                size_pt: 22,
            },
            ..FontConfig::default()
        };
        win.set_fonts(&cfg);
        assert_eq!(
            win.fonts_set.borrow().as_slice(),
            std::slice::from_ref(&cfg)
        );
        let t = win.shaper().font_metrics(FontRole::Terminal);
        assert_eq!(t.digit_w, 16.0);
        assert_eq!(t.line_h, 40.0);
        // Editor（11 pt のまま）と Ui は変わらない
        assert_eq!(win.shaper().font_metrics(FontRole::Editor).digit_w, 8.0);
        assert_eq!(win.shaper().font_metrics(FontRole::Ui).digit_w, 8.0);
        assert_eq!(win.shaper().measure("ab", FontRole::Terminal).w, 32.0);
    }

    // PF03: DialogRequest::Settings の tag()
    #[test]
    fn pf03_settings_dialog_tag() {
        use crate::ui::{SettingsForm, SettingsTexts};
        let req = DialogRequest::Settings {
            form: SettingsForm::default(),
            texts: SettingsTexts::default(),
            tag: 77,
        };
        assert_eq!(req.tag(), 77);
        let win = FakeWindow::default();
        win.request_dialog(req.clone());
        assert_eq!(win.dialogs.borrow().as_slice(), &[req]);
    }

    #[test]
    fn fw01_fake_watch_tracks_calls_and_live_ids() {
        let mut watch = super::FakeWatch::new(std::sync::Arc::new(|_| {}));
        use crate::watch::FsWatch;
        use std::path::{Path, PathBuf};
        let root = watch.watch(Path::new("C:/ws"), true).unwrap();
        let folder = watch.watch(Path::new("C:/a"), false).unwrap();
        assert_ne!(root, folder);
        assert_eq!(
            watch.calls(),
            [("C:/ws".into(), true), ("C:/a".into(), false)]
        );
        assert_eq!(
            watch.active(),
            [
                (root, PathBuf::from("C:/ws"), true),
                (folder, PathBuf::from("C:/a"), false)
            ]
        );
        watch.unwatch(root);
        assert_eq!(watch.removed(), [root]);
        assert!(watch.thread_running());
        watch.shutdown();
        assert!(!watch.thread_running());
    }

    #[test]
    fn fw02_fake_watch_failure_does_not_register_a_target() {
        use crate::{ErrorKind, watch::FsWatch};
        let mut watch = super::FakeWatch::new(std::sync::Arc::new(|_| {}));
        watch.fail_next(ErrorKind::PermissionDenied);
        let dir = std::path::Path::new("C:/ws");
        assert_eq!(
            watch.watch(dir, true).unwrap_err().kind,
            ErrorKind::PermissionDenied
        );
        assert!(watch.active().is_empty());
        assert!(watch.watch(dir, true).is_ok());
    }

    #[test]
    fn fw03_fake_watch_emits_one_event() {
        use crate::watch::{WatchEvent, WatchId};
        let (send, receive) = std::sync::mpsc::channel();
        let watch =
            super::FakeWatch::new(std::sync::Arc::new(move |event| send.send(event).unwrap()));
        let event = WatchEvent::Changed {
            id: WatchId(1),
            changes: Vec::new(),
            overflow: true,
        };
        watch.emit(event.clone());
        assert_eq!(receive.try_recv(), Ok(event));
        assert!(receive.try_recv().is_err());
    }

    #[test]
    fn fw04_atomic_temp_names_use_the_save_suffix() {
        use crate::fs::is_atomic_temp_name;
        use std::ffi::OsStr;
        for (name, expected) in [
            ("a.rs.tmp-12345678", true),
            ("a.rs.tmp-1234567", false),
            ("a.tmp-1234567x", false),
            ("x.tmp-00000000", true),
            ("x.tmp-0123abcd", true),
            ("a.tmp-12345678.rs", false),
        ] {
            assert_eq!(is_atomic_temp_name(OsStr::new(name)), expected, "{name}");
        }
    }

    use super::*;
    use crate::ui::{PopupEntry, layout_owner};

    #[test]
    fn fake_window_records() {
        let w = FakeWindow::default();
        let win: &dyn Window = &w;
        let r = RectDip {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        };
        win.invalidate(None);
        win.invalidate(Some(r));
        assert_eq!(*w.invalidations.borrow(), vec![None, Some(r)]);

        w.client_size.set(SizeDip { w: 1.0, h: 2.0 });
        w.dpi.set(144);
        assert_eq!(win.client_size(), SizeDip { w: 1.0, h: 2.0 });
        assert_eq!(win.dpi(), 144);

        win.set_title("a");
        win.set_title("b");
        assert_eq!(w.title.borrow().as_deref(), Some("b"));
        win.set_cursor(CursorShape::SizeWE);
        assert_eq!(w.cursor.get(), Some(CursorShape::SizeWE));
        win.capture(true);
        assert!(w.captured.get());

        let style = MenuStyle {
            bg: Color(1),
            fg: Color(2),
            hover: Color(3),
            disabled: Color(4),
        };
        let menu = PopupMenu {
            items: vec![PopupEntry::Separator],
            anchor: PointDip { x: 0.0, y: 0.0 },
        };
        win.popup_menu(menu.clone(), style);
        win.close();
        assert_eq!(*w.popup_requests.borrow(), vec![(menu, style)]);
        assert_eq!(w.close_requests.get(), 1);
    }

    #[test]
    fn fake_window_timers_and_settings() {
        let w = FakeWindow::default();
        let win: &dyn Window = &w;
        win.set_timer(1, 50);
        win.set_timer(1, 50);
        assert_eq!(*w.timers.borrow(), vec![(1, 50)]);
        win.kill_timer(1);
        assert!(w.timers.borrow().is_empty());
        assert_eq!(
            *w.timer_log.borrow(),
            vec![(1, true), (1, true), (1, false)]
        );
        assert_eq!(win.wheel_scroll_lines(), 3);
        assert_eq!(win.double_click_ms(), 500);
        assert_eq!(win.shaper().font_metrics(FontRole::Editor).line_h, 20.0);
    }

    #[test]
    fn fake_shaper_stops_follow_graphemes() {
        let sh = FakeShaper;
        let k = LayoutKey {
            owner: 1,
            line: 0,
            revision: 0,
        };
        let l = sh.shape_line(k, "a漢\t", FontRole::Editor);
        assert_eq!(l.stops, vec![(0, 0.0), (1, 8.0), (4, 24.0), (5, 32.0)]);
        assert_eq!(l.width, 32.0);
        // か＋濁点（6 バイト）、肌の色付きの絵文字（8）、ZWJ の家族（18）はそれぞれ 1 書記素
        let s = "\u{304B}\u{3099}\u{1F44D}\u{1F3FD}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let l = sh.shape_line(k, s, FontRole::Editor);
        assert_eq!(l.stops, vec![(0, 0.0), (6, 16.0), (14, 32.0), (32, 48.0)]);
        assert_eq!(sh.shape_line(k, "", FontRole::Editor).stops, vec![(0, 0.0)]);
        assert_eq!(sh.measure("ab", FontRole::Editor).w, 16.0);
    }

    #[test]
    fn fake_shaper_records_grid_calls() {
        FakeShaper::clear_grid_calls();
        let k = LayoutKey {
            owner: layout_owner::terminal_owner(0),
            line: 3,
            revision: 0,
        };
        let l = FakeShaper.shape_grid_line(k, "a漢", FontRole::Editor, 9.5, &[1, 2], &[(0, 1)]);
        assert_eq!(l, FakeShaper.shape_line(k, "a漢", FontRole::Editor));
        assert_eq!(
            FakeShaper::grid_calls(),
            vec![GridCall {
                key: k,
                text: "a漢".into(),
                cell_w: 9.5,
                cells: vec![1, 2],
                bold: vec![(0, 1)],
            }]
        );
        FakeShaper::clear_grid_calls();
        assert!(FakeShaper::grid_calls().is_empty());
    }

    #[test]
    fn recording_renderer_records_and_measures() {
        let mut rr = RecordingRenderer::new();
        let r: &mut dyn Renderer = &mut rr;
        let rect = RectDip {
            x: 0.0,
            y: 0.0,
            w: 5.0,
            h: 5.0,
        };
        let o = PointDip { x: 1.0, y: 2.0 };
        r.fill_rect(rect, Color(0xff0000));
        r.draw_text("ab", FontRole::Ui, o, Color(0));
        r.draw_line(o, o, Color(1), 1.0);
        r.stroke_rect(rect, Color(2), 1.0);
        let line = FakeShaper.shape_line(
            LayoutKey {
                owner: 1,
                line: 0,
                revision: 0,
            },
            "xyz",
            FontRole::Editor,
        );
        r.draw_shaped(&line, o, Color(3), &[]);
        assert_eq!(
            r.measure_text("日本a", FontRole::Ui),
            SizeDip { w: 21.0, h: 16.0 }
        );
        assert_eq!(rr.ops.len(), 5);
        assert_eq!(
            rr.ops[0],
            DrawOp::FillRect {
                r: rect,
                c: Color(0xff0000)
            }
        );
        assert_eq!(
            rr.ops[1],
            DrawOp::DrawText {
                s: "ab".into(),
                font: FontRole::Ui,
                origin: o,
                c: Color(0)
            }
        );
        assert_eq!(
            rr.ops[4],
            DrawOp::DrawShaped {
                text: "xyz".into(),
                len: 3,
                origin: o,
                c: Color(3),
                runs: vec![],
            }
        );
    }
}

#[cfg(test)]
mod fs_tests {
    use super::*;
    use crate::ui::{PickKind, PickSpec};
    use std::cell::RefCell;

    fn nop(_: u64, _: u64) {}

    #[test]
    fn read_file_error_order_precedes_size_check() {
        let fs = FakeFs::new();
        let p = Path::new("a.txt");
        assert_eq!(
            fs.read_file(p, 10, &nop).unwrap_err().kind,
            ErrorKind::NotFound
        );
        fs.put(p, vec![b'x'; 20]);
        assert_eq!(
            fs.read_file(p, 10, &nop).unwrap_err().kind,
            ErrorKind::TooLarge
        );
        fs.set_deny_read(p, true);
        assert_eq!(
            fs.read_file(p, 10, &nop).unwrap_err().kind,
            ErrorKind::PermissionDenied
        );
        fs.set_deny_read(p, false);
        fs.set_locked(p, true);
        assert_eq!(
            fs.read_file(p, 10, &nop).unwrap_err().kind,
            ErrorKind::Locked
        );
        fs.put_dir("d");
        assert_eq!(
            fs.read_file(Path::new("d"), 10, &nop).unwrap_err().kind,
            ErrorKind::InvalidName
        );
        fs.inject_read_error(p, Some(ErrorKind::Io));
        assert_eq!(fs.read_file(p, 10, &nop).unwrap_err().kind, ErrorKind::Io);
        assert_eq!(
            fs.read_file(p, 10, &nop).unwrap_err().path.as_deref(),
            Some(p)
        );
    }

    #[test]
    fn read_only_flags_and_progress() {
        let fs = FakeFs::new();
        let p = Path::new("a.txt");
        fs.put(p, b"hi".to_vec());
        let r = fs.read_file(p, 100, &nop).unwrap();
        assert!(!r.read_only);
        assert_eq!(r.final_path, p);
        assert_eq!(r.baseline.size, 2);
        fs.set_deny_write(p, true);
        assert!(fs.read_file(p, 100, &nop).unwrap().read_only);
        fs.set_deny_write(p, false);
        fs.set_readonly(p, true);
        assert!(fs.read_file(p, 100, &nop).unwrap().read_only);

        let calls = RefCell::new(Vec::new());
        let rec = |d: u64, t: u64| calls.borrow_mut().push((d, t));
        fs.put("big", vec![b'a'; 1_500_000]);
        fs.read_file(Path::new("big"), u64::MAX, &rec).unwrap();
        assert_eq!(*calls.borrow(), vec![(1_048_576, 1_500_000)]);
        calls.borrow_mut().clear();
        fs.put("mid", vec![b'a'; 1_000_000]);
        fs.read_file(Path::new("mid"), u64::MAX, &rec).unwrap();
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn stat_reports_missing_without_error() {
        let fs = FakeFs::new();
        assert_eq!(fs.stat(Path::new("x")).unwrap(), FileStat::default());
        fs.put("x", b"abc".to_vec());
        let s = fs.stat(Path::new("x")).unwrap();
        assert!(s.exists && !s.is_dir && s.size == 3);
        fs.inject_stat_error("x", Some(ErrorKind::Io));
        assert!(fs.stat(Path::new("x")).is_err());
    }

    #[test]
    fn write_atomic_compares_baseline_and_logs() {
        let fs = FakeFs::new();
        let p = Path::new("a.txt");
        // 新規は expected があっても比べない
        let b0 = Baseline { mtime: 1, size: 1 };
        let SaveOutcome::Saved(b1) = fs.write_atomic(p, b"one", Some(b0)).unwrap() else {
            panic!("saved expected");
        };
        assert_eq!(fs.get(p).unwrap(), b"one");
        assert_eq!(b1.size, 3);
        // 一致
        let SaveOutcome::Saved(b2) = fs.write_atomic(p, b"two!", Some(b1)).unwrap() else {
            panic!("saved expected");
        };
        assert_ne!(b1.mtime, b2.mtime);
        // 不一致：何も書かない
        let out = fs.write_atomic(p, b"three", Some(b1)).unwrap();
        assert!(matches!(out, SaveOutcome::ExternallyModified(s) if s.baseline() == b2));
        assert_eq!(fs.get(p).unwrap(), b"two!");
        // expected なしは上書き
        fs.write_atomic(p, b"x", None).unwrap();
        assert_eq!(fs.writes().len(), 3);
        // 外部の touch で不一致になる
        let cur = fs.stat(p).unwrap().baseline();
        fs.touch(p);
        assert!(matches!(
            fs.write_atomic(p, b"y", Some(cur)).unwrap(),
            SaveOutcome::ExternallyModified(_)
        ));
        // 拒否・注入
        fs.set_deny_write(p, true);
        assert_eq!(
            fs.write_atomic(p, b"y", None).unwrap_err().kind,
            ErrorKind::PermissionDenied
        );
        fs.set_deny_write(p, false);
        fs.inject_write_error(p, Some(ErrorKind::DiskFull));
        assert_eq!(
            fs.write_atomic(p, b"y", None).unwrap_err().kind,
            ErrorKind::DiskFull
        );
        assert_eq!(fs.get(p).unwrap(), b"x");
    }

    #[test]
    fn fake_paths_same_path_ignores_ascii_case() {
        let ps = FakePaths::new();
        assert!(ps.same_path(Path::new("C:/A/b.TXT"), Path::new("c:/a/B.txt")));
        assert!(!ps.same_path(Path::new("a"), Path::new("b")));
        assert_eq!(ps.normalize(Path::new("a")).unwrap(), Path::new("a"));
        ps.inject_normalize_error("CON", Some(ErrorKind::InvalidName));
        assert_eq!(
            ps.normalize(Path::new("CON")).unwrap_err().kind,
            ErrorKind::InvalidName
        );
    }

    #[test]
    fn fake_window_dialog_waker_and_counters() {
        let w = FakeWindow::default();
        let win: &dyn Window = &w;
        let spec = PickSpec {
            kind: PickKind::OpenFile,
            title: String::new(),
            initial_folder: None,
            file_name: None,
            types: Vec::new(),
        };
        win.request_dialog(DialogRequest::Pick {
            spec: spec.clone(),
            tag: 7,
        });
        assert_eq!(w.dialogs.borrow().len(), 1);
        assert_eq!(w.dialogs.borrow()[0].tag(), 7);
        win.waker().wake();
        win.waker().wake();
        assert_eq!(w.waker.wake_count(), 2);
        win.signal_opened();
        win.mark_load_done();
        win.mark_load_done();
        assert_eq!(w.signal_opened_count.get(), 1);
        assert_eq!(w.mark_load_done_count.get(), 2);
    }

    #[test]
    fn fake_clipboard_injects_errors_and_keeps_text_as_is() {
        let w = FakeWindow::default();
        let cb = Window::clipboard(&w);
        assert_eq!(cb.get_text().unwrap(), None);
        cb.set_text(
            "a
b
c",
        )
        .unwrap();
        assert_eq!(
            cb.get_text().unwrap().as_deref(),
            Some(
                "a
b
c"
            )
        );
        w.clipboard.set_err.set(Some(ErrorKind::Locked));
        assert_eq!(cb.set_text("x").unwrap_err().kind, ErrorKind::Locked);
        assert_eq!(
            w.clipboard.text.borrow().as_deref(),
            Some(
                "a
b
c"
            )
        );
        assert_eq!(w.clipboard.set_calls.borrow().len(), 2);
        w.clipboard.get_err.set(Some(ErrorKind::Io));
        assert_eq!(cb.get_text().unwrap_err().kind, ErrorKind::Io);
    }

    #[test]
    fn fake_ime_records_calls() {
        let w = FakeWindow::default();
        let ime = Window::ime(&w);
        let r = RectDip {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        };
        ime.set_caret(r, r);
        ime.complete();
        ime.enable(true);
        ime.enable(false);
        assert_eq!(*w.ime.set_caret_calls.borrow(), vec![(r, r)]);
        assert_eq!(w.ime.complete_calls.get(), 1);
        assert_eq!(*w.ime.enable_calls.borrow(), vec![true, false]);
    }

    // ---- D01〜D06（単位 #8、contracts/platform-fs-listdir.md §1） ----

    fn list(fs: &FakeFs, p: &str) -> (Result<(), PlatformError>, Vec<Vec<DirEntry>>) {
        let mut chunks = Vec::new();
        let r = fs.list_dir(Path::new(p), &mut |c| chunks.push(c));
        (r, chunks)
    }

    fn entry(name: &str, is_dir: bool, is_reparse: bool) -> DirEntry {
        DirEntry {
            name: name.into(),
            is_dir,
            is_reparse,
        }
    }

    #[test]
    fn d01_lists_files_and_implicit_folders_in_one_chunk() {
        let fs = FakeFs::new();
        fs.put(r"C:\w\a\x.txt", "x");
        fs.put_dir(r"C:\w\a\b");
        fs.put(r"C:\w\a\c\deep\y.txt", "y");
        let (r, chunks) = list(&fs, r"C:\w\a");
        assert!(r.is_ok());
        assert_eq!(
            chunks,
            vec![vec![
                entry("b", true, false),
                entry("c", true, false),
                entry("x.txt", false, false)
            ]]
        );
        assert_eq!(fs.list_calls(), 1);
    }

    #[test]
    fn d02_chunks_of_five_thousand() {
        let fs = FakeFs::new();
        for i in 0..12_001 {
            fs.put(format!(r"C:\w\many\f{i:05}.txt"), "");
        }
        let (r, chunks) = list(&fs, r"C:\w\many");
        assert!(r.is_ok());
        let sizes: Vec<usize> = chunks.iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![5_000, 5_000, 2_001]);
    }

    #[test]
    fn d03_empty_folder_calls_no_chunk() {
        let fs = FakeFs::new();
        fs.put_dir(r"C:\w\empty");
        let (r, chunks) = list(&fs, r"C:\w\empty");
        assert!(r.is_ok());
        assert!(chunks.is_empty());
    }

    #[test]
    fn d04_denied_folder_is_permission_denied_and_listed_by_its_parent() {
        let fs = FakeFs::new();
        fs.put(r"C:\w\locked\secret.rs", "s");
        fs.deny_dir(r"C:\w\locked");
        let (r, chunks) = list(&fs, r"C:\w\locked");
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(e.code, 5);
        assert!(chunks.is_empty());
        let (_, parent) = list(&fs, r"C:\w");
        assert_eq!(parent, vec![vec![entry("locked", true, false)]]);
    }

    #[test]
    fn d05_missing_path_and_a_file_are_not_found_and_fail_dir_injects() {
        let fs = FakeFs::new();
        fs.put(r"C:\w\f.txt", "f");
        assert_eq!(
            list(&fs, r"C:\nowhere").0.unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            list(&fs, r"C:\w\f.txt").0.unwrap_err().kind,
            ErrorKind::NotFound
        );
        fs.put_dir(r"C:\w\io");
        fs.fail_dir(r"C:\w\io", Some(ErrorKind::Io));
        assert_eq!(list(&fs, r"C:\w\io").0.unwrap_err().kind, ErrorKind::Io);
        fs.fail_dir(r"C:\w\io", None);
        assert!(list(&fs, r"C:\w\io").0.is_ok());
    }

    #[test]
    fn d06_link_folder_is_a_reparse_directory_listing_its_target() {
        let fs = FakeFs::new();
        fs.put(r"C:\w\a.txt", "a");
        fs.put_link_dir(r"C:\w\loop", r"C:\w");
        let (_, root) = list(&fs, r"C:\w");
        assert_eq!(
            root,
            vec![vec![
                entry("a.txt", false, false),
                entry("loop", true, true)
            ]]
        );
        let (r, inner) = list(&fs, r"C:\w\loop");
        assert!(r.is_ok());
        assert_eq!(inner, root);
    }
}

/// 単位 #9：作成・名前変更・完全削除とごみ箱の偽実装（contracts/platform-fileops-recycle.md §1・§2）。
#[cfg(test)]
mod ops_tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn ws() -> FakeFs {
        let fs = FakeFs::new();
        fs.put_dir(r"C:\w\a");
        fs.put(r"C:\w\a\x", b"x".to_vec());
        fs
    }

    #[test]
    fn fx01_create_file_is_empty_and_existing_is_already_exists() {
        let fs = ws();
        fs.create_file(&p(r"C:\w\a\new.rs")).unwrap();
        let f = fs.file(&p(r"C:\w\a\new.rs")).unwrap();
        assert!(f.bytes.is_empty() && !f.is_dir);
        // 既存（大小文字の違いも同じ名前）：AlreadyExists、内容は変わらない
        for name in [r"C:\w\a\x", r"C:\w\a\X", r"C:\w\a\new.rs"] {
            let e = fs.create_file(&p(name)).unwrap_err();
            assert_eq!(e.kind, ErrorKind::AlreadyExists, "{name}");
        }
        assert_eq!(fs.get(&p(r"C:\w\a\x")).unwrap(), b"x");
        assert!(fs.file(&p(r"C:\w\a\X")).is_none());
        // 親が無い：NotFound
        let e = fs.create_file(&p(r"C:\w\none\n.rs")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(fs.op_count(FakeOp::CreateFile), 5);
    }

    #[test]
    fn fx02_create_dir_and_existing_is_already_exists() {
        let fs = ws();
        fs.create_dir(&p(r"C:\w\a\d")).unwrap();
        assert!(fs.file(&p(r"C:\w\a\d")).unwrap().is_dir);
        let mut names = Vec::new();
        fs.list_dir(&p(r"C:\w\a"), &mut |c| {
            names.extend(c.into_iter().map(|e| (e.name, e.is_dir)))
        })
        .unwrap();
        assert!(names.contains(&("d".into(), true)));
        let e = fs.create_dir(&p(r"C:\w\a\d")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        // 暗黙のフォルダ（配下だけがある）も既存
        fs.put(r"C:\w\b\c.txt", b"".to_vec());
        let e = fs.create_dir(&p(r"C:\w\b")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
    }

    #[test]
    fn fx03_rename_never_replaces() {
        let fs = ws();
        fs.put(r"C:\w\a\y", b"y".to_vec());
        let e = fs.rename(&p(r"C:\w\a\x"), &p(r"C:\w\a\y")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        assert_eq!(fs.get(&p(r"C:\w\a\x")).unwrap(), b"x");
        assert_eq!(fs.get(&p(r"C:\w\a\y")).unwrap(), b"y");
        // 大小文字だけ違う別の項目も既存
        let e = fs.rename(&p(r"C:\w\a\x"), &p(r"C:\w\a\Y")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        // 無い元：NotFound
        let e = fs.rename(&p(r"C:\w\a\nope"), &p(r"C:\w\a\z")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        let calls = fs.op_calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].to.as_deref(), Some(p(r"C:\w\a\y").as_path()));
    }

    #[test]
    fn fx04_case_only_rename_succeeds_and_folders_move_with_children() {
        let fs = ws();
        fs.rename(&p(r"C:\w\a\x"), &p(r"C:\w\a\X")).unwrap();
        assert!(fs.get(&p(r"C:\w\a\x")).is_none());
        assert_eq!(fs.get(&p(r"C:\w\a\X")).unwrap(), b"x");
        // フォルダは配下ごと（属性もそのまま）
        fs.set_readonly(&p(r"C:\w\a\X"), true);
        fs.rename(&p(r"C:\w\a"), &p(r"C:\w\src")).unwrap();
        assert!(!fs.exists(&p(r"C:\w\a")));
        assert!(fs.file(&p(r"C:\w\src")).unwrap().is_dir);
        assert!(fs.file(&p(r"C:\w\src\X")).unwrap().readonly_attr);
        // `src2` は `src` の配下ではない
        fs.put(r"C:\w\src2\k", b"k".to_vec());
        fs.rename(&p(r"C:\w\src"), &p(r"C:\w\s")).unwrap();
        assert_eq!(fs.get(&p(r"C:\w\src2\k")).unwrap(), b"k");
        assert!(fs.exists(&p(r"C:\w\s\X")));
    }

    #[test]
    fn fx05_delete_permanent_stops_at_readonly_and_keeps_earlier_deletions() {
        let fs = FakeFs::new();
        fs.put_dir(r"C:\w\a");
        fs.put(r"C:\w\a\b.txt", b"b".to_vec());
        fs.put(r"C:\w\a\m\deep.txt", b"d".to_vec());
        fs.put(r"C:\w\a\r.txt", b"r".to_vec());
        fs.put(r"C:\w\a\z.txt", b"z".to_vec());
        fs.set_readonly(&p(r"C:\w\a\r.txt"), true);
        let e = fs.delete_permanent(&p(r"C:\w\a")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(e.path.as_deref(), Some(p(r"C:\w\a\r.txt").as_path()));
        // 先に処理した項目（バイト順で r.txt より前）は消え、r.txt・a・後の項目は残る
        assert!(!fs.exists(&p(r"C:\w\a\b.txt")));
        assert!(!fs.exists(&p(r"C:\w\a\m")));
        let r = fs.file(&p(r"C:\w\a\r.txt")).unwrap();
        assert!(r.readonly_attr, "attribute is never cleared");
        assert!(fs.file(&p(r"C:\w\a")).unwrap().is_dir);
        assert!(fs.exists(&p(r"C:\w\a\z.txt")));
        // 解除すれば最後まで消える
        fs.set_readonly(&p(r"C:\w\a\r.txt"), false);
        fs.delete_permanent(&p(r"C:\w\a")).unwrap();
        assert!(!fs.exists(&p(r"C:\w\a")));
        // 無い：NotFound
        let e = fs.delete_permanent(&p(r"C:\w\a")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(fs.op_count(FakeOp::DeletePermanent), 3);
    }

    #[test]
    fn fx05b_links_are_not_descended_and_fail_op_stops() {
        let fs = FakeFs::new();
        fs.put(r"C:\keep\k.txt", b"k".to_vec());
        fs.put_dir(r"C:\w\d");
        fs.put_link_dir(r"C:\w\d\j", r"C:\keep");
        fs.put(r"C:\w\d\f.txt", b"f".to_vec());
        fs.delete_permanent(&p(r"C:\w\d")).unwrap();
        assert!(!fs.exists(&p(r"C:\w\d")));
        assert_eq!(fs.get(&p(r"C:\keep\k.txt")).unwrap(), b"k");

        fs.put(r"C:\w\e\1.txt", b"".to_vec());
        fs.put(r"C:\w\e\2.txt", b"".to_vec());
        fs.fail_op(
            r"C:\w\e\2.txt",
            FakeOp::DeletePermanent,
            Some(ErrorKind::Io),
        );
        let e = fs.delete_permanent(&p(r"C:\w\e")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io);
        assert!(!fs.exists(&p(r"C:\w\e\1.txt")));
        assert!(fs.exists(&p(r"C:\w\e\2.txt")));
        // 列挙の拒否も最初の失敗
        fs.deny_dir(r"C:\w\e\sub");
        fs.fail_op(r"C:\w\e\2.txt", FakeOp::DeletePermanent, None);
        let e = fs.delete_permanent(&p(r"C:\w\e")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        // 作成の台本
        fs.fail_op(r"C:\w\n.rs", FakeOp::CreateFile, Some(ErrorKind::DiskFull));
        let e = fs.create_file(&p(r"C:\w\n.rs")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::DiskFull);
        assert!(!fs.exists(&p(r"C:\w\n.rs")));
    }

    #[test]
    fn fx06_locked_rename_and_delete_are_locked() {
        let fs = ws();
        fs.lock(&p(r"C:\w\a\x"));
        let e = fs.rename(&p(r"C:\w\a\x"), &p(r"C:\w\a\y")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        let e = fs.delete_permanent(&p(r"C:\w\a\x")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        // 配下に共有違反があるフォルダも
        let e = fs.rename(&p(r"C:\w\a"), &p(r"C:\w\b")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        let e = fs.delete_permanent(&p(r"C:\w\a")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        assert_eq!(fs.get(&p(r"C:\w\a\x")).unwrap(), b"x");
    }

    fn recycle() -> (Arc<FakeFs>, FakeRecycle) {
        let fs = Arc::new(ws());
        fs.put(r"C:\w\a\sub\s.txt", b"s".to_vec());
        let r = FakeRecycle::new(Arc::clone(&fs));
        (fs, r)
    }

    #[test]
    fn rb01_recycled_removes_from_fake_fs_and_records() {
        let (fs, r) = recycle();
        assert_eq!(
            r.move_to_recycle(&p(r"C:\w\a\sub")).unwrap(),
            RecycleOutcome::Recycled
        );
        assert!(!fs.exists(&p(r"C:\w\a\sub")));
        assert!(fs.exists(&p(r"C:\w\a\x")));
        r.script(r"C:\w\a\x", Ok(RecycleOutcome::Recycled));
        r.move_to_recycle(&p(r"C:\w\a\x")).unwrap();
        assert_eq!(r.recycled(), vec![p(r"C:\w\a\sub"), p(r"C:\w\a\x")]);
        assert_eq!(r.calls(), r.recycled());
        // 既定：無ければ NotFound（記録は calls だけ）
        let e = r.move_to_recycle(&p(r"C:\w\a\nope")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(r.calls().len(), 3);
        assert_eq!(r.recycled().len(), 2);
        assert_eq!(fs.op_count(FakeOp::DeletePermanent), 0);
    }

    #[test]
    fn rb02_cannot_recycle_leaves_fake_fs_unchanged() {
        let (fs, r) = recycle();
        r.script_all(Some(Ok(RecycleOutcome::CannotRecycle)));
        assert_eq!(
            r.move_to_recycle(&p(r"C:\w\a")).unwrap(),
            RecycleOutcome::CannotRecycle
        );
        assert!(fs.exists(&p(r"C:\w\a\x")) && fs.exists(&p(r"C:\w\a\sub\s.txt")));
        assert!(r.recycled().is_empty());
        assert_eq!(r.calls(), vec![p(r"C:\w\a")]);
    }

    #[test]
    fn rb03_scripted_error_is_returned_as_is() {
        let (fs, r) = recycle();
        r.script(r"C:\w\a\x", Err(ErrorKind::Locked));
        let e = r.move_to_recycle(&p(r"C:\w\a\x")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        assert_eq!(e.path.as_deref(), Some(p(r"C:\w\a\x").as_path()));
        assert!(fs.exists(&p(r"C:\w\a\x")));
        assert!(r.recycled().is_empty());
        // 既定でも共有違反は Locked
        fs.lock(&p(r"C:\w\a\sub\s.txt"));
        let e = r.move_to_recycle(&p(r"C:\w\a\sub")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        assert!(fs.exists(&p(r"C:\w\a\sub\s.txt")));
    }

    #[test]
    fn default_trait_methods_are_unsupported() {
        struct Bare;
        impl FsOps for Bare {
            fn read_file(
                &self,
                p: &Path,
                _: u64,
                _: &dyn Fn(u64, u64),
            ) -> Result<FileRead, PlatformError> {
                Err(err(ErrorKind::NotFound, p))
            }
            fn stat(&self, _: &Path) -> Result<FileStat, PlatformError> {
                Ok(FileStat::default())
            }
            fn write_atomic(
                &self,
                p: &Path,
                _: &[u8],
                _: Option<Baseline>,
            ) -> Result<SaveOutcome, PlatformError> {
                Err(err(ErrorKind::Io, p))
            }
            fn list_dir(
                &self,
                _: &Path,
                _: &mut dyn FnMut(Vec<DirEntry>),
            ) -> Result<(), PlatformError> {
                Ok(())
            }
        }
        let x = p("x");
        for e in [
            Bare.create_file(&x),
            Bare.create_dir(&x),
            Bare.rename(&x, &x),
            Bare.delete_permanent(&x),
        ] {
            let e = e.unwrap_err();
            assert_eq!((e.kind, e.code), (ErrorKind::Io, 50));
        }
        fn assert_ss<T: Send + Sync>() {}
        assert_ss::<FakeRecycle>();
        let _: &dyn Recycle = &FakeRecycle::new(Arc::new(FakeFs::new()));
    }
}

/// 単位 #11（contracts/platform-recovery.md §1.1 の PF01〜PF10）。
#[cfg(test)]
mod recovery_tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn pf01_create_lock_twice_is_already_exists() {
        let fs = FakeFs::new();
        let x = p(r"C:\d\r\a\lock");
        let _h = fs.create_lock(&x, b"pid=1").unwrap();
        let e = fs.create_lock(&x, b"pid=2").unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        // 内容は 1 回目のまま
        assert_eq!(fs.get(&x).unwrap(), b"pid=1");
    }

    #[test]
    fn pf02_held_lock_is_in_use() {
        let fs = FakeFs::new();
        let x = p(r"C:\d\r\a\lock");
        let _h = fs.create_lock(&x, b"pid=1").unwrap();
        assert!(matches!(fs.try_claim_lock(&x), Ok(LockClaim::InUse)));
        // 共有なし：読み取り・削除も共有違反
        assert_eq!(
            fs.read_file(&x, 100, &|_, _| {}).unwrap_err().kind,
            ErrorKind::Locked
        );
        assert_eq!(fs.delete_file(&x).unwrap_err().kind, ErrorKind::Locked);
    }

    #[test]
    fn pf03_drop_releases_the_lock() {
        let fs = FakeFs::new();
        let x = p(r"C:\d\r\a\lock");
        let h = fs.create_lock(&x, b"pid=1").unwrap();
        drop(h);
        let Ok(LockClaim::Claimed(c)) = fs.try_claim_lock(&x) else {
            panic!("expected Claimed");
        };
        // 確保している間は他が InUse（二重の確保をしない）
        assert!(matches!(fs.try_claim_lock(&x), Ok(LockClaim::InUse)));
        drop(c);
        assert!(matches!(fs.try_claim_lock(&x), Ok(LockClaim::Claimed(_))));
        // ファイルは残る
        assert_eq!(fs.get(&x).unwrap(), b"pid=1");
    }

    #[test]
    fn pf04_missing_lock_is_not_created() {
        let fs = FakeFs::new();
        let x = p(r"C:\d\r\a\lock");
        assert!(matches!(fs.try_claim_lock(&x), Ok(LockClaim::Missing)));
        assert!(!fs.exists(&x));
    }

    #[test]
    fn pf05_append_rotates_when_asked() {
        let fs = FakeFs::new();
        let log = p(r"C:\d\logs\error.log");
        let old = p(r"C:\d\logs\error.1.log");
        fs.put(&log, b"old1\nold2\n".to_vec());
        fs.put(&old, b"older\n".to_vec());
        fs.append_locked(&log, &|size| size >= 5, &old, b"new\n", "m", 200)
            .unwrap();
        assert_eq!(fs.get(&old).unwrap(), b"old1\nold2\n");
        assert_eq!(fs.get(&log).unwrap(), b"new\n");
        // 回転しないときはそのまま追記
        fs.append_locked(&log, &|_| false, &old, b"more\n", "m", 200)
            .unwrap();
        assert_eq!(fs.get(&log).unwrap(), b"new\nmore\n");
        assert_eq!(fs.get(&old).unwrap(), b"old1\nold2\n");
        assert_eq!(fs.appended(), ["new\n", "more\n"]);
    }

    #[test]
    fn pf05b_append_creates_the_missing_parent_and_file() {
        let fs = FakeFs::new();
        let log = p(r"C:\d\UltraLightIDE\logs\error.log");
        let old = p(r"C:\d\UltraLightIDE\logs\error.1.log");
        fs.append_locked(&log, &|_| true, &old, b"a\n", "m", 1)
            .unwrap();
        assert_eq!(fs.get(&log).unwrap(), b"a\n");
        assert!(!fs.exists(&old));
        assert!(fs.stat(&p(r"C:\d\UltraLightIDE\logs")).unwrap().is_dir);
    }

    #[test]
    fn pf06_deny_write_blocks_parts_and_changes_nothing() {
        let fs = FakeFs::new();
        let f = p(r"C:\d\recovery\a\tab-1.bin");
        fs.put(&f, b"keep".to_vec());
        fs.deny_write(r"C:\d\recovery\a");
        let e = fs.write_atomic_parts(&f, &[b"x", b"y"]).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(fs.get(&f).unwrap(), b"keep");
        assert!(fs.writes().is_empty());
        let e = fs
            .append_locked(&p(r"C:\d\recovery\a\l"), &|_| false, &p("r"), b"l", "m", 1)
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(
            fs.create_lock(&p(r"C:\d\recovery\a\lock"), b"")
                .unwrap_err()
                .kind,
            ErrorKind::PermissionDenied
        );
        // 他のフォルダは書ける。解除で書ける
        fs.write_atomic_parts(&p(r"C:\d\recovery\b\m"), &[b"z"])
            .unwrap();
        fs.allow_write(Path::new(r"C:\d\recovery\a"));
        fs.write_atomic_parts(&f, &[b"x"]).unwrap();
        assert_eq!(fs.get(&f).unwrap(), b"x");
    }

    #[test]
    fn pf07_parts_are_concatenated() {
        let fs = FakeFs::new();
        let f = p(r"C:\d\m.toml");
        fs.write_atomic_parts(&f, &[b"ab", b"", b"cd", b"e"])
            .unwrap();
        assert_eq!(fs.get(&f).unwrap(), b"abcde");
        assert_eq!(fs.part_counts(), [(f.clone(), 4)]);
    }

    #[test]
    fn pf07b_default_methods_fall_back_or_report_unsupported() {
        struct Plain(FakeFs);
        impl FsOps for Plain {
            fn read_file(
                &self,
                p: &Path,
                l: u64,
                f: &dyn Fn(u64, u64),
            ) -> Result<FileRead, PlatformError> {
                self.0.read_file(p, l, f)
            }
            fn stat(&self, p: &Path) -> Result<FileStat, PlatformError> {
                self.0.stat(p)
            }
            fn write_atomic(
                &self,
                p: &Path,
                b: &[u8],
                e: Option<Baseline>,
            ) -> Result<SaveOutcome, PlatformError> {
                self.0.write_atomic(p, b, e)
            }
            fn list_dir(
                &self,
                p: &Path,
                c: &mut dyn FnMut(Vec<DirEntry>),
            ) -> Result<(), PlatformError> {
                self.0.list_dir(p, c)
            }
        }
        let f = p(r"C:\d\m.toml");
        let plain = Plain(FakeFs::new());
        plain.write_atomic_parts(&f, &[b"ab", b"cd"]).unwrap();
        assert_eq!(plain.0.get(&f).unwrap(), b"abcd");
        // 他の追加メソッドは既定で未対応（Io、50）
        let e = plain.try_claim_lock(&f).unwrap_err();
        assert_eq!((e.kind, e.code), (ErrorKind::Io, 50));
        assert_eq!(plain.create_lock(&f, b"").unwrap_err().kind, ErrorKind::Io);
        assert_eq!(plain.delete_file(&f).unwrap_err().kind, ErrorKind::Io);
        assert_eq!(plain.remove_dir(&f).unwrap_err().kind, ErrorKind::Io);
        let e = plain
            .append_locked(&f, &|_| false, &f, b"x", "m", 1)
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io);
        assert!(FakePaths::new().data_dir().is_none());
    }

    #[test]
    fn pf08_fail_next_fails_exactly_once() {
        let fs = FakeFs::new();
        let log = p(r"C:\d\logs\error.log");
        fs.fail_next(FailOp::Append, ErrorKind::Locked);
        let e = fs
            .append_locked(&log, &|_| false, &p("r"), b"a\n", "m", 200)
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        assert!(fs.appended().is_empty() && !fs.exists(&log));
        fs.append_locked(&log, &|_| false, &p("r"), b"b\n", "m", 200)
            .unwrap();
        assert_eq!(fs.appended(), ["b\n"]);
        // 他の操作は別の台本
        fs.fail_next(FailOp::WriteParts, ErrorKind::DiskFull);
        assert_eq!(
            fs.write_atomic_parts(&p(r"C:\d\x"), &[b"x"])
                .unwrap_err()
                .kind,
            ErrorKind::DiskFull
        );
        assert!(fs.write_atomic_parts(&p(r"C:\d\x"), &[b"x"]).is_ok());
    }

    #[test]
    fn pf09_delete_permanent_stops_at_an_open_lock() {
        let fs = FakeFs::new();
        let dir = p(r"C:\d\recovery\a");
        fs.put(dir.join("manifest.toml"), b"m".to_vec());
        let h = fs.create_lock(&dir.join("lock"), b"pid=1").unwrap();
        let e = fs.delete_permanent(&dir).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        assert!(fs.exists(&dir.join("lock")));
        // 開放後は消せる
        drop(h);
        fs.delete_permanent(&dir).unwrap();
        assert!(!fs.exists(&dir));
    }

    #[test]
    fn pf10_remove_dir_refuses_a_non_empty_folder() {
        let fs = FakeFs::new();
        let dir = p(r"C:\d\recovery\a");
        fs.put(dir.join("tab-1.bin"), b"x".to_vec());
        let e = fs.remove_dir(&dir).unwrap_err();
        assert_eq!((e.kind, e.code), (ErrorKind::Io, 145));
        assert!(fs.exists(&dir.join("tab-1.bin")));
        // ファイル 1 つの削除、空になれば消える
        fs.delete_file(&dir.join("tab-1.bin")).unwrap();
        assert_eq!(
            fs.delete_file(&dir.join("tab-1.bin")).unwrap_err().kind,
            ErrorKind::NotFound
        );
        fs.put_dir(&dir);
        fs.remove_dir(&dir).unwrap();
        assert!(!fs.exists(&dir));
        assert_eq!(fs.remove_dir(&dir).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn data_dir_is_configurable_and_fakes_are_send_sync() {
        let paths = FakePaths::with_data_dir(r"C:\d\UltraLightIDE");
        assert_eq!(paths.data_dir(), Some(p(r"C:\d\UltraLightIDE")));
        paths.set_data_dir(None);
        assert_eq!(paths.data_dir(), None);
        fn assert_ss<T: Send + Sync>() {}
        assert_ss::<FakeFs>();
        assert_ss::<LockHandle>();
    }
}

/// 新しいウィンドウの起動の偽実装。依頼されたフォルダを記録し、結果をその場で返す。
#[derive(Clone, Default)]
pub struct FakeLauncher {
    state: Arc<Mutex<FakeLauncherState>>,
}

#[derive(Default)]
struct FakeLauncherState {
    requests: Vec<PathBuf>,
    failure: Option<PlatformError>,
}

impl FakeLauncher {
    pub fn new() -> Self {
        Self::default()
    }

    /// 次からの依頼を、この失敗で終える（`None` で成功に戻す）。
    pub fn set_failure(&self, failure: Option<PlatformError>) {
        self.state.lock().unwrap().failure = failure;
    }

    /// 依頼されたフォルダ（古い順）。
    pub fn requests(&self) -> Vec<PathBuf> {
        self.state.lock().unwrap().requests.clone()
    }
}

impl crate::launch::WindowLauncher for FakeLauncher {
    fn open_terminal_window(
        &self,
        cwd: PathBuf,
        done: Box<dyn FnOnce(Result<(), PlatformError>) + Send>,
    ) {
        let result = {
            let mut st = self.state.lock().unwrap();
            st.requests.push(cwd);
            st.failure.clone().map_or(Ok(()), Err)
        };
        done(result);
    }
}

#[cfg(test)]
mod launcher_tests {
    use super::*;
    use crate::launch::WindowLauncher;

    #[test]
    fn fake_launcher_records_and_reports() {
        let l = FakeLauncher::new();
        let out = Arc::new(Mutex::new(Vec::new()));
        let o = out.clone();
        l.open_terminal_window(
            PathBuf::from(r"C:\a"),
            Box::new(move |r| o.lock().unwrap().push(r)),
        );
        let err = PlatformError::new(ErrorKind::Spawn, 5, None);
        l.set_failure(Some(err.clone()));
        let o = out.clone();
        l.open_terminal_window(
            PathBuf::from(r"C:\b"),
            Box::new(move |r| o.lock().unwrap().push(r)),
        );
        assert_eq!(
            l.requests(),
            [PathBuf::from(r"C:\a"), PathBuf::from(r"C:\b")]
        );
        assert_eq!(*out.lock().unwrap(), [Ok(()), Err(err)]);
    }
}

type FakeGitHandler =
    dyn Fn(&Path, &GitOp, Duration, &AtomicBool) -> Result<GitOutput, GitError> + Send + Sync;

type FakeDiscardHook = dyn Fn(&Path, &str) + Send + Sync;

struct FakeGitRunnerState {
    calls: Vec<(PathBuf, GitOp)>,
    queued: VecDeque<Result<GitOutput, GitError>>,
    rev_parse: Result<GitOutput, GitError>,
    rev_parse_by_cwd: HashMap<PathBuf, Result<GitOutput, GitError>>,
    status: Result<GitOutput, GitError>,
    status_by_cwd: HashMap<PathBuf, Result<GitOutput, GitError>>,
    diffs: HashMap<String, Result<GitOutput, GitError>>,
    default_diff: Result<GitOutput, GitError>,
    unified_diffs: HashMap<String, Result<GitOutput, GitError>>,
    default_unified_diff: Result<GitOutput, GitError>,
    discards: HashMap<String, Result<GitOutput, GitError>>,
    default_discard: Result<GitOutput, GitError>,
    discard_hook: Option<Arc<FakeDiscardHook>>,
    unified_staged_diffs: HashMap<String, Result<GitOutput, GitError>>,
    default_unified_staged_diff: Result<GitOutput, GitError>,
    unified_unstaged_diffs: HashMap<String, Result<GitOutput, GitError>>,
    default_unified_unstaged_diff: Result<GitOutput, GitError>,
    stage_results: HashMap<String, Result<GitOutput, GitError>>,
    default_stage: Result<GitOutput, GitError>,
    stage_all: Result<GitOutput, GitError>,
    unstage_results: HashMap<String, Result<GitOutput, GitError>>,
    default_unstage: Result<GitOutput, GitError>,
    unstage_all: Result<GitOutput, GitError>,
    commit_result: Result<GitOutput, GitError>,
    list_branches: Result<GitOutput, GitError>,
    switch_branches: HashMap<String, Result<GitOutput, GitError>>,
    default_switch_branch: Result<GitOutput, GitError>,
    create_branches: HashMap<String, Result<GitOutput, GitError>>,
    default_create_branch: Result<GitOutput, GitError>,
    fetch_result: Result<GitOutput, GitError>,
    pull_result: Result<GitOutput, GitError>,
    push_result: Result<GitOutput, GitError>,
    list_stashes: Result<GitOutput, GitError>,
    stash_push_result: Result<GitOutput, GitError>,
    stash_apply_results: HashMap<String, Result<GitOutput, GitError>>,
    default_stash_apply: Result<GitOutput, GitError>,
    stash_pop_results: HashMap<String, Result<GitOutput, GitError>>,
    default_stash_pop: Result<GitOutput, GitError>,
    stash_drop_results: HashMap<String, Result<GitOutput, GitError>>,
    default_stash_drop: Result<GitOutput, GitError>,
    file_logs: HashMap<String, Result<GitOutput, GitError>>,
    default_file_log: Result<GitOutput, GitError>,
    blames: HashMap<String, Result<GitOutput, GitError>>,
    default_blame: Result<GitOutput, GitError>,
    commit_diffs: HashMap<(String, String), Result<GitOutput, GitError>>,
    default_commit_diff: Result<GitOutput, GitError>,
    handler: Option<Arc<FakeGitHandler>>,
}

impl Default for FakeGitRunnerState {
    fn default() -> Self {
        let not_repo = Ok(GitOutput {
            exit_code: 128,
            stdout: Vec::new(),
            truncated: false,
        });
        Self {
            calls: Vec::new(),
            queued: VecDeque::new(),
            rev_parse: not_repo.clone(),
            rev_parse_by_cwd: HashMap::new(),
            status: not_repo,
            status_by_cwd: HashMap::new(),
            diffs: HashMap::new(),
            default_diff: Ok(GitOutput::ok(Vec::new())),
            unified_diffs: HashMap::new(),
            default_unified_diff: Ok(GitOutput::ok(Vec::new())),
            discards: HashMap::new(),
            default_discard: Ok(GitOutput::ok(Vec::new())),
            discard_hook: None,
            unified_staged_diffs: HashMap::new(),
            default_unified_staged_diff: Ok(GitOutput::ok(Vec::new())),
            unified_unstaged_diffs: HashMap::new(),
            default_unified_unstaged_diff: Ok(GitOutput::ok(Vec::new())),
            stage_results: HashMap::new(),
            default_stage: Ok(GitOutput::ok(Vec::new())),
            stage_all: Ok(GitOutput::ok(Vec::new())),
            unstage_results: HashMap::new(),
            default_unstage: Ok(GitOutput::ok(Vec::new())),
            unstage_all: Ok(GitOutput::ok(Vec::new())),
            commit_result: Ok(GitOutput::ok(Vec::new())),
            list_branches: Ok(GitOutput::ok(Vec::new())),
            switch_branches: HashMap::new(),
            default_switch_branch: Ok(GitOutput::ok(Vec::new())),
            create_branches: HashMap::new(),
            default_create_branch: Ok(GitOutput::ok(Vec::new())),
            fetch_result: Ok(GitOutput::ok(Vec::new())),
            pull_result: Ok(GitOutput::ok(Vec::new())),
            push_result: Ok(GitOutput::ok(Vec::new())),
            list_stashes: Ok(GitOutput::ok(Vec::new())),
            stash_push_result: Ok(GitOutput::ok(Vec::new())),
            stash_apply_results: HashMap::new(),
            default_stash_apply: Ok(GitOutput::ok(Vec::new())),
            stash_pop_results: HashMap::new(),
            default_stash_pop: Ok(GitOutput::ok(Vec::new())),
            stash_drop_results: HashMap::new(),
            default_stash_drop: Ok(GitOutput::ok(Vec::new())),
            file_logs: HashMap::new(),
            default_file_log: Ok(GitOutput::ok(Vec::new())),
            blames: HashMap::new(),
            default_blame: Ok(GitOutput::ok(Vec::new())),
            commit_diffs: HashMap::new(),
            default_commit_diff: Ok(GitOutput::ok(Vec::new())),
            handler: None,
        }
    }
}

/// `GitRunner` のテスト用偽実装（単位 #21、contracts/git-platform.md §3）。
///
/// 呼び出し履歴 `(cwd, op)` を記録し、登録済みの応答またはカスタムハンドラの結果を返す。
#[derive(Clone, Default)]
pub struct FakeGitRunner {
    state: Arc<Mutex<FakeGitRunnerState>>,
}

impl FakeGitRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// 遅延やキャンセルのシミュレーション用に、呼び出しごとに実行されるカスタムハンドラを設定して作る。
    /// ハンドラは内部ロックを外した状態で呼ばれるため、別スレッドから `calls()` / `call_count()` を安全に参照できる。
    pub fn with_handler<F>(f: F) -> Self
    where
        F: Fn(&Path, &GitOp, Duration, &AtomicBool) -> Result<GitOutput, GitError>
            + Send
            + Sync
            + 'static,
    {
        let state = FakeGitRunnerState {
            handler: Some(Arc::new(f)),
            ..FakeGitRunnerState::default()
        };
        Self {
            state: Arc::new(Mutex::new(state)),
        }
    }

    fn st(&self) -> MutexGuard<'_, FakeGitRunnerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `GitOp::RevParse` の既定応答を設定する。
    pub fn set_rev_parse(&self, res: Result<GitOutput, GitError>) {
        self.st().rev_parse = res;
    }

    /// 特定の `cwd` に対する `GitOp::RevParse` 応答を設定する（既定より優先）。
    pub fn set_rev_parse_for(&self, cwd: impl Into<PathBuf>, res: Result<GitOutput, GitError>) {
        self.st().rev_parse_by_cwd.insert(cwd.into(), res);
    }

    /// `GitOp::Status` の既定応答を設定する。
    pub fn set_status(&self, res: Result<GitOutput, GitError>) {
        self.st().status = res;
    }

    /// 特定の `cwd` に対する `GitOp::Status` 応答を設定する（既定より優先）。
    pub fn set_status_for(&self, cwd: impl Into<PathBuf>, res: Result<GitOutput, GitError>) {
        self.st().status_by_cwd.insert(cwd.into(), res);
    }

    /// 特定の `repo_rel` に対する `GitOp::DiffHead` 応答を設定する。
    pub fn set_diff(&self, repo_rel: impl Into<String>, res: Result<GitOutput, GitError>) {
        self.st().diffs.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::DiffHead` の既定応答を設定する。
    pub fn set_default_diff(&self, res: Result<GitOutput, GitError>) {
        self.st().default_diff = res;
    }

    /// 特定の `repo_rel` に対する `GitOp::DiffUnifiedHead` 応答を設定する（単位 #22）。
    pub fn set_unified_diff(&self, repo_rel: impl Into<String>, res: Result<GitOutput, GitError>) {
        self.st().unified_diffs.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::DiffUnifiedHead` の既定応答を設定する（単位 #22）。
    pub fn set_default_unified_diff(&self, res: Result<GitOutput, GitError>) {
        self.st().default_unified_diff = res;
    }

    /// 特定の `repo_rel` に対する `GitOp::DiscardFile` 応答を設定する（単位 #22）。
    pub fn set_discard_result(
        &self,
        repo_rel: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().discards.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::DiscardFile` の既定応答を設定する（単位 #22）。
    pub fn set_default_discard_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_discard = res;
    }

    /// `GitOp::DiscardFile` が成功（`exit_code == 0`）したときに呼ばれる副作用フックを設定する（単位 #22）。
    /// フックは内部ロックを外した状態で呼ばれるため、テスト内で `FakeFs` や `FakeGitRunner` を安全に更新できる。
    pub fn set_discard_hook<F>(&self, hook: F)
    where
        F: Fn(&Path, &str) + Send + Sync + 'static,
    {
        self.st().discard_hook = Some(Arc::new(hook));
    }

    /// `GitOp::DiscardFile` の副作用フックを解除する（単位 #22）。
    pub fn clear_discard_hook(&self) {
        self.st().discard_hook = None;
    }

    /// 次の呼び出しから順に消費される FIFO 応答を積む（単位 #23）。
    pub fn push_response(&self, res: Result<GitOutput, GitError>) {
        self.st().queued.push_back(res);
    }

    /// 特定の `repo_rel` に対する `GitOp::DiffUnifiedStaged` 応答を設定する（単位 #23）。
    pub fn set_unified_staged_diff(
        &self,
        repo_rel: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().unified_staged_diffs.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::DiffUnifiedStaged` の既定応答を設定する（単位 #23）。
    pub fn set_default_unified_staged_diff(&self, res: Result<GitOutput, GitError>) {
        self.st().default_unified_staged_diff = res;
    }

    /// 特定の `repo_rel` に対する `GitOp::DiffUnifiedUnstaged` 応答を設定する（単位 #23）。
    pub fn set_unified_unstaged_diff(
        &self,
        repo_rel: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st()
            .unified_unstaged_diffs
            .insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::DiffUnifiedUnstaged` の既定応答を設定する（単位 #23）。
    pub fn set_default_unified_unstaged_diff(&self, res: Result<GitOutput, GitError>) {
        self.st().default_unified_unstaged_diff = res;
    }

    /// 特定の `repo_rel` に対する `GitOp::StageFile` 応答を設定する（単位 #23）。
    pub fn set_stage_result(&self, repo_rel: impl Into<String>, res: Result<GitOutput, GitError>) {
        self.st().stage_results.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::StageFile` の既定応答を設定する（単位 #23）。
    pub fn set_default_stage_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_stage = res;
    }

    /// `GitOp::StageAll` の応答を設定する（単位 #23）。
    pub fn set_stage_all_result(&self, res: Result<GitOutput, GitError>) {
        self.st().stage_all = res;
    }

    /// 特定の `repo_rel` に対する `GitOp::UnstageFile` 応答を設定する（単位 #23）。
    pub fn set_unstage_result(
        &self,
        repo_rel: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().unstage_results.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::UnstageFile` の既定応答を設定する（単位 #23）。
    pub fn set_default_unstage_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_unstage = res;
    }

    /// `GitOp::UnstageAll` の応答を設定する（単位 #23）。
    pub fn set_unstage_all_result(&self, res: Result<GitOutput, GitError>) {
        self.st().unstage_all = res;
    }

    /// `GitOp::Commit` の応答を設定する（単位 #23）。
    pub fn set_commit_result(&self, res: Result<GitOutput, GitError>) {
        self.st().commit_result = res;
    }

    /// `GitOp::ListBranches` の応答を設定する（単位 #23）。
    pub fn set_list_branches(&self, res: Result<GitOutput, GitError>) {
        self.st().list_branches = res;
    }

    /// 特定のブランチ名に対する `GitOp::SwitchBranch` 応答を設定する（単位 #23）。
    pub fn set_switch_branch_result(
        &self,
        name: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().switch_branches.insert(name.into(), res);
    }

    /// 個別未登録のブランチ名に対する `GitOp::SwitchBranch` の既定応答を設定する（単位 #23）。
    pub fn set_default_switch_branch_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_switch_branch = res;
    }

    /// 特定のブランチ名に対する `GitOp::CreateBranch` 応答を設定する（単位 #23）。
    pub fn set_create_branch_result(
        &self,
        name: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().create_branches.insert(name.into(), res);
    }

    /// 個別未登録のブランチ名に対する `GitOp::CreateBranch` の既定応答を設定する（単位 #23）。
    pub fn set_default_create_branch_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_create_branch = res;
    }

    /// `GitOp::Fetch` の応答を設定する（単位 #24）。
    pub fn set_fetch_result(&self, res: Result<GitOutput, GitError>) {
        self.st().fetch_result = res;
    }

    /// `GitOp::Pull` の応答を設定する（単位 #24）。
    pub fn set_pull_result(&self, res: Result<GitOutput, GitError>) {
        self.st().pull_result = res;
    }

    /// `GitOp::Push` の応答を設定する（単位 #24）。
    pub fn set_push_result(&self, res: Result<GitOutput, GitError>) {
        self.st().push_result = res;
    }

    /// `GitOp::ListStashes` の応答を設定する（単位 #24）。
    pub fn set_list_stashes(&self, res: Result<GitOutput, GitError>) {
        self.st().list_stashes = res;
    }

    /// `GitOp::StashPush` の応答を設定する（単位 #24）。
    pub fn set_stash_push_result(&self, res: Result<GitOutput, GitError>) {
        self.st().stash_push_result = res;
    }

    /// 特定の `stash_ref` に対する `GitOp::StashApply` 応答を設定する（単位 #24）。
    pub fn set_stash_apply_result(
        &self,
        stash_ref: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().stash_apply_results.insert(stash_ref.into(), res);
    }

    /// 個別未登録の `stash_ref` に対する `GitOp::StashApply` の既定応答を設定する（単位 #24）。
    pub fn set_default_stash_apply_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_stash_apply = res;
    }

    /// 特定の `stash_ref` に対する `GitOp::StashPop` 応答を設定する（単位 #24）。
    pub fn set_stash_pop_result(
        &self,
        stash_ref: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().stash_pop_results.insert(stash_ref.into(), res);
    }

    /// 個別未登録の `stash_ref` に対する `GitOp::StashPop` の既定応答を設定する（単位 #24）。
    pub fn set_default_stash_pop_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_stash_pop = res;
    }

    /// 特定の `stash_ref` に対する `GitOp::StashDrop` 応答を設定する（単位 #24）。
    pub fn set_stash_drop_result(
        &self,
        stash_ref: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st().stash_drop_results.insert(stash_ref.into(), res);
    }

    /// 個別未登録の `stash_ref` に対する `GitOp::StashDrop` の既定応答を設定する（単位 #24）。
    pub fn set_default_stash_drop_result(&self, res: Result<GitOutput, GitError>) {
        self.st().default_stash_drop = res;
    }

    /// 特定の `repo_rel` に対する `GitOp::FileLog` 応答を設定する（単位 #24）。
    pub fn set_file_log(&self, repo_rel: impl Into<String>, res: Result<GitOutput, GitError>) {
        self.st().file_logs.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::FileLog` の既定応答を設定する（単位 #24）。
    pub fn set_default_file_log(&self, res: Result<GitOutput, GitError>) {
        self.st().default_file_log = res;
    }

    /// 特定の `repo_rel` に対する `GitOp::Blame` 応答を設定する（単位 #24）。
    pub fn set_blame(&self, repo_rel: impl Into<String>, res: Result<GitOutput, GitError>) {
        self.st().blames.insert(repo_rel.into(), res);
    }

    /// 個別未登録のパスに対する `GitOp::Blame` の既定応答を設定する（単位 #24）。
    pub fn set_default_blame(&self, res: Result<GitOutput, GitError>) {
        self.st().default_blame = res;
    }

    /// 特定の `(oid, repo_rel)` に対する `GitOp::ShowCommitDiff` 応答を設定する（単位 #24）。
    pub fn set_commit_diff(
        &self,
        oid: impl Into<String>,
        repo_rel: impl Into<String>,
        res: Result<GitOutput, GitError>,
    ) {
        self.st()
            .commit_diffs
            .insert((oid.into(), repo_rel.into()), res);
    }

    /// 個別未登録の `(oid, repo_rel)` に対する `GitOp::ShowCommitDiff` の既定応答を設定する（単位 #24）。
    pub fn set_default_commit_diff(&self, res: Result<GitOutput, GitError>) {
        self.st().default_commit_diff = res;
    }

    /// すべての操作を `Err(GitError::NotInstalled)` に設定する（個別登録・キュー・ハンドラも解除）。
    pub fn set_not_installed(&self) {
        let mut st = self.st();
        st.queued.clear();
        st.rev_parse = Err(GitError::NotInstalled);
        st.rev_parse_by_cwd.clear();
        st.status = Err(GitError::NotInstalled);
        st.status_by_cwd.clear();
        st.diffs.clear();
        st.default_diff = Err(GitError::NotInstalled);
        st.unified_diffs.clear();
        st.default_unified_diff = Err(GitError::NotInstalled);
        st.discards.clear();
        st.default_discard = Err(GitError::NotInstalled);
        st.discard_hook = None;
        st.unified_staged_diffs.clear();
        st.default_unified_staged_diff = Err(GitError::NotInstalled);
        st.unified_unstaged_diffs.clear();
        st.default_unified_unstaged_diff = Err(GitError::NotInstalled);
        st.stage_results.clear();
        st.default_stage = Err(GitError::NotInstalled);
        st.stage_all = Err(GitError::NotInstalled);
        st.unstage_results.clear();
        st.default_unstage = Err(GitError::NotInstalled);
        st.unstage_all = Err(GitError::NotInstalled);
        st.commit_result = Err(GitError::NotInstalled);
        st.list_branches = Err(GitError::NotInstalled);
        st.switch_branches.clear();
        st.default_switch_branch = Err(GitError::NotInstalled);
        st.create_branches.clear();
        st.default_create_branch = Err(GitError::NotInstalled);
        st.fetch_result = Err(GitError::NotInstalled);
        st.pull_result = Err(GitError::NotInstalled);
        st.push_result = Err(GitError::NotInstalled);
        st.list_stashes = Err(GitError::NotInstalled);
        st.stash_push_result = Err(GitError::NotInstalled);
        st.stash_apply_results.clear();
        st.default_stash_apply = Err(GitError::NotInstalled);
        st.stash_pop_results.clear();
        st.default_stash_pop = Err(GitError::NotInstalled);
        st.stash_drop_results.clear();
        st.default_stash_drop = Err(GitError::NotInstalled);
        st.file_logs.clear();
        st.default_file_log = Err(GitError::NotInstalled);
        st.blames.clear();
        st.default_blame = Err(GitError::NotInstalled);
        st.commit_diffs.clear();
        st.default_commit_diff = Err(GitError::NotInstalled);
        st.handler = None;
    }

    /// 呼び出し履歴の写し（古い順）。
    pub fn calls(&self) -> Vec<(PathBuf, GitOp)> {
        self.st().calls.clone()
    }

    /// 呼び出し回数。
    pub fn call_count(&self) -> usize {
        self.st().calls.len()
    }

    /// 呼び出し履歴を消去する。
    pub fn clear_calls(&self) {
        self.st().calls.clear();
    }
}

impl GitRunner for FakeGitRunner {
    fn run(
        &self,
        cwd: &Path,
        op: &GitOp,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<GitOutput, GitError> {
        let (handler, preset, discard_hook) = {
            let mut st = self.st();
            st.calls.push((cwd.to_path_buf(), op.clone()));
            if let Some(h) = st.handler.clone() {
                (Some(h), None, None)
            } else if cancel.load(Ordering::Relaxed) {
                (None, Some(Err(GitError::Cancelled)), None)
            } else if let Some(res) = st.queued.pop_front() {
                (None, Some(res), None)
            } else {
                let (res, hook) = match op {
                    GitOp::RevParse => (
                        st.rev_parse_by_cwd
                            .get(cwd)
                            .cloned()
                            .unwrap_or_else(|| st.rev_parse.clone()),
                        None,
                    ),
                    GitOp::Status => (
                        st.status_by_cwd
                            .get(cwd)
                            .cloned()
                            .unwrap_or_else(|| st.status.clone()),
                        None,
                    ),
                    GitOp::DiffHead { repo_rel } => (
                        st.diffs
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_diff.clone()),
                        None,
                    ),
                    GitOp::DiffUnifiedHead { repo_rel } => (
                        st.unified_diffs
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_unified_diff.clone()),
                        None,
                    ),
                    GitOp::DiscardFile { repo_rel } | GitOp::DiscardWorktree { repo_rel } => {
                        let res = st
                            .discards
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_discard.clone());
                        let hook = if res.as_ref().is_ok_and(|o| o.exit_code == 0) {
                            st.discard_hook.clone()
                        } else {
                            None
                        };
                        (res, hook)
                    }
                    GitOp::DiffUnifiedStaged { repo_rel } => (
                        st.unified_staged_diffs
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_unified_staged_diff.clone()),
                        None,
                    ),
                    GitOp::DiffUnifiedUnstaged { repo_rel } => (
                        st.unified_unstaged_diffs
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_unified_unstaged_diff.clone()),
                        None,
                    ),
                    GitOp::StageFile { repo_rel } => (
                        st.stage_results
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_stage.clone()),
                        None,
                    ),
                    GitOp::StageAll { .. } => (st.stage_all.clone(), None),
                    GitOp::UnstageFile { repo_rel, .. } => (
                        st.unstage_results
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_unstage.clone()),
                        None,
                    ),
                    GitOp::UnstageAll { .. } => (st.unstage_all.clone(), None),
                    GitOp::Commit { .. } => (st.commit_result.clone(), None),
                    GitOp::ListBranches => (st.list_branches.clone(), None),
                    GitOp::SwitchBranch { name } => (
                        st.switch_branches
                            .get(name)
                            .cloned()
                            .unwrap_or_else(|| st.default_switch_branch.clone()),
                        None,
                    ),
                    GitOp::CreateBranch { name } => (
                        st.create_branches
                            .get(name)
                            .cloned()
                            .unwrap_or_else(|| st.default_create_branch.clone()),
                        None,
                    ),
                    GitOp::Fetch => (st.fetch_result.clone(), None),
                    GitOp::Pull => (st.pull_result.clone(), None),
                    GitOp::Push => (st.push_result.clone(), None),
                    GitOp::ListStashes => (st.list_stashes.clone(), None),
                    GitOp::StashPush { .. } => (st.stash_push_result.clone(), None),
                    GitOp::StashApply { stash_ref } => (
                        st.stash_apply_results
                            .get(stash_ref)
                            .cloned()
                            .unwrap_or_else(|| st.default_stash_apply.clone()),
                        None,
                    ),
                    GitOp::StashPop { stash_ref } => (
                        st.stash_pop_results
                            .get(stash_ref)
                            .cloned()
                            .unwrap_or_else(|| st.default_stash_pop.clone()),
                        None,
                    ),
                    GitOp::StashDrop { stash_ref } => (
                        st.stash_drop_results
                            .get(stash_ref)
                            .cloned()
                            .unwrap_or_else(|| st.default_stash_drop.clone()),
                        None,
                    ),
                    GitOp::FileLog { repo_rel } => (
                        st.file_logs
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_file_log.clone()),
                        None,
                    ),
                    GitOp::Blame { repo_rel } => (
                        st.blames
                            .get(repo_rel)
                            .cloned()
                            .unwrap_or_else(|| st.default_blame.clone()),
                        None,
                    ),
                    GitOp::ShowCommitDiff { oid, repo_rel } => (
                        st.commit_diffs
                            .get(&(oid.clone(), repo_rel.clone()))
                            .cloned()
                            .unwrap_or_else(|| st.default_commit_diff.clone()),
                        None,
                    ),
                };
                (None, Some(res), hook)
            }
        };
        if let Some(h) = handler {
            h(cwd, op, timeout, cancel)
        } else {
            if let (
                Some(hook),
                GitOp::DiscardFile { repo_rel } | GitOp::DiscardWorktree { repo_rel },
            ) = (discard_hook, op)
            {
                hook(cwd, repo_rel);
            }
            preset.unwrap_or(Err(GitError::NotInstalled))
        }
    }
}

#[cfg(test)]
mod git_tests {
    use super::*;

    #[test]
    fn fake_git_runner_defaults_and_call_recording() {
        let runner = FakeGitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let dir = PathBuf::from(r"C:\ws");

        let rp = runner
            .run(&dir, &GitOp::RevParse, timeout, &cancel)
            .unwrap();
        assert_eq!(rp.exit_code, 128);
        let st = runner.run(&dir, &GitOp::Status, timeout, &cancel).unwrap();
        assert_eq!(st.exit_code, 128);
        let diff = runner
            .run(
                &dir,
                &GitOp::DiffHead {
                    repo_rel: "src/main.rs".to_owned(),
                },
                timeout,
                &cancel,
            )
            .unwrap();
        assert_eq!(diff, GitOutput::ok(Vec::new()));

        assert_eq!(runner.call_count(), 3);
        assert_eq!(
            runner.calls(),
            vec![
                (dir.clone(), GitOp::RevParse),
                (dir.clone(), GitOp::Status),
                (
                    dir,
                    GitOp::DiffHead {
                        repo_rel: "src/main.rs".to_owned(),
                    }
                ),
            ]
        );
        runner.clear_calls();
        assert_eq!(runner.call_count(), 0);
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn fake_git_runner_configured_responses_and_overrides() {
        let runner = FakeGitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let repo_a = PathBuf::from(r"C:\repo_a");
        let repo_b = PathBuf::from(r"C:\repo_b");

        runner.set_rev_parse(Ok(GitOutput::ok(b"C:/repo_a\n.git\n\n")));
        runner.set_rev_parse_for(
            &repo_b,
            Ok(GitOutput {
                exit_code: 128,
                stdout: Vec::new(),
                truncated: false,
            }),
        );
        runner.set_status(Ok(GitOutput::ok(b"# branch.head main\0")));
        runner.set_status_for(&repo_b, Err(GitError::TimedOut));
        runner.set_diff("a.rs", Ok(GitOutput::ok(b"@@ -1 +1 @@\n")));
        runner.set_default_diff(Ok(GitOutput::ok(b"default")));

        assert_eq!(
            runner
                .run(&repo_a, &GitOp::RevParse, timeout, &cancel)
                .unwrap()
                .stdout,
            b"C:/repo_a\n.git\n\n"
        );
        assert_eq!(
            runner
                .run(&repo_b, &GitOp::RevParse, timeout, &cancel)
                .unwrap()
                .exit_code,
            128
        );
        assert_eq!(
            runner
                .run(&repo_a, &GitOp::Status, timeout, &cancel)
                .unwrap()
                .stdout,
            b"# branch.head main\0"
        );
        assert_eq!(
            runner.run(&repo_b, &GitOp::Status, timeout, &cancel),
            Err(GitError::TimedOut)
        );
        assert_eq!(
            runner
                .run(
                    &repo_a,
                    &GitOp::DiffHead {
                        repo_rel: "a.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .stdout,
            b"@@ -1 +1 @@\n"
        );
        assert_eq!(
            runner
                .run(
                    &repo_a,
                    &GitOp::DiffHead {
                        repo_rel: "other.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .stdout,
            b"default"
        );

        runner.set_not_installed();
        assert_eq!(
            runner.run(&repo_a, &GitOp::RevParse, timeout, &cancel),
            Err(GitError::NotInstalled)
        );
        assert_eq!(
            runner.run(&repo_b, &GitOp::RevParse, timeout, &cancel),
            Err(GitError::NotInstalled)
        );
        assert_eq!(
            runner.run(&repo_a, &GitOp::Status, timeout, &cancel),
            Err(GitError::NotInstalled)
        );
        assert_eq!(
            runner.run(
                &repo_a,
                &GitOp::DiffHead {
                    repo_rel: "a.rs".to_owned(),
                },
                timeout,
                &cancel
            ),
            Err(GitError::NotInstalled)
        );
    }

    #[test]
    fn fake_git_runner_respects_pre_cancel_and_supports_custom_handler_without_deadlock() {
        let runner = FakeGitRunner::new();
        runner.set_status(Ok(GitOutput::ok(b"ok")));
        let pre_cancelled = AtomicBool::new(true);
        assert_eq!(
            runner.run(
                Path::new(r"C:\repo"),
                &GitOp::Status,
                Duration::from_secs(1),
                &pre_cancelled
            ),
            Err(GitError::Cancelled)
        );
        assert_eq!(runner.call_count(), 1);

        // カスタムハンドラがブロック中でも別スレッドから call_count() を読めてデッドロックしないこと
        let async_runner = FakeGitRunner::with_handler(|_cwd, _op, timeout, cancel| {
            let start = std::time::Instant::now();
            while !cancel.load(Ordering::Relaxed) {
                if start.elapsed() >= timeout {
                    return Err(GitError::TimedOut);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(GitError::Cancelled)
        });
        let worker_runner = async_runner.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let handle = std::thread::spawn(move || {
            worker_runner.run(
                Path::new(r"C:\repo"),
                &GitOp::Status,
                Duration::from_secs(2),
                &worker_cancel,
            )
        });

        let wait_start = std::time::Instant::now();
        while async_runner.call_count() == 0 {
            assert!(wait_start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(2));
        }
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(handle.join().unwrap(), Err(GitError::Cancelled));

        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<FakeGitRunner>();
        let _: &dyn GitRunner = &async_runner;
    }

    #[test]
    fn fake_git_runner_supports_unified_diff_and_discard_with_hook() {
        let runner = FakeGitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let repo = PathBuf::from(r"C:\repo");

        // 既定応答は空の正常終了
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::DiffUnifiedHead {
                        repo_rel: "src/lib.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap(),
            GitOutput::ok(Vec::new())
        );
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::DiscardFile {
                        repo_rel: "src/lib.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap(),
            GitOutput::ok(Vec::new())
        );

        // 個別・既定応答の設定
        runner.set_unified_diff("a.rs", Ok(GitOutput::ok(b"@@ -1,2 +1,2 @@\n-old\n+new\n")));
        runner.set_default_unified_diff(Ok(GitOutput::ok(b"default-unified")));
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::DiffUnifiedHead {
                        repo_rel: "a.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .stdout,
            b"@@ -1,2 +1,2 @@\n-old\n+new\n"
        );
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::DiffUnifiedHead {
                        repo_rel: "b.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .stdout,
            b"default-unified"
        );

        // 副作用フック：成功時のみロック外で発火し、フック内から runner の更新が可能（デッドロックしない）
        let restored = Arc::new(Mutex::new(Vec::<(PathBuf, String)>::new()));
        let restored_c = Arc::clone(&restored);
        let runner_in_hook = runner.clone();
        runner.set_discard_hook(move |cwd, repo_rel| {
            restored_c
                .lock()
                .unwrap()
                .push((cwd.to_path_buf(), repo_rel.to_owned()));
            runner_in_hook.set_status(Ok(GitOutput::ok(b"# branch.head main\0")));
        });
        runner.set_discard_result(
            "fail.rs",
            Ok(GitOutput {
                exit_code: 1,
                stdout: Vec::new(),
                truncated: false,
            }),
        );
        runner.set_discard_result("err.rs", Err(GitError::Failed(1)));

        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::DiscardFile {
                        repo_rel: "a.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .exit_code,
            0
        );
        assert_eq!(
            *restored.lock().unwrap(),
            vec![(repo.clone(), "a.rs".to_owned())]
        );
        assert_eq!(
            runner
                .run(&repo, &GitOp::Status, timeout, &cancel)
                .unwrap()
                .stdout,
            b"# branch.head main\0"
        );

        // 非 0 終了・エラー時はフックが発火しない
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::DiscardFile {
                        repo_rel: "fail.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .exit_code,
            1
        );
        assert_eq!(
            runner.run(
                &repo,
                &GitOp::DiscardFile {
                    repo_rel: "err.rs".to_owned(),
                },
                timeout,
                &cancel
            ),
            Err(GitError::Failed(1))
        );
        assert_eq!(restored.lock().unwrap().len(), 1);

        // フック解除後は発火しない
        runner.clear_discard_hook();
        runner.set_default_discard_result(Ok(GitOutput::ok(b"ok")));
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::DiscardFile {
                        repo_rel: "c.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .stdout,
            b"ok"
        );
        assert_eq!(restored.lock().unwrap().len(), 1);

        // set_not_installed は新規バリアントにも効く
        runner.set_not_installed();
        assert_eq!(
            runner.run(
                &repo,
                &GitOp::DiffUnifiedHead {
                    repo_rel: "a.rs".to_owned(),
                },
                timeout,
                &cancel
            ),
            Err(GitError::NotInstalled)
        );
        assert_eq!(
            runner.run(
                &repo,
                &GitOp::DiscardFile {
                    repo_rel: "a.rs".to_owned(),
                },
                timeout,
                &cancel
            ),
            Err(GitError::NotInstalled)
        );
    }

    #[test]
    fn fake_git_runner_supports_unit23_ops_and_queued_responses() {
        let runner = FakeGitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let repo = PathBuf::from(r"C:\repo");

        let all_ops = vec![
            GitOp::DiffUnifiedStaged {
                repo_rel: "src/a.rs".to_owned(),
            },
            GitOp::DiffUnifiedUnstaged {
                repo_rel: "src/a.rs".to_owned(),
            },
            GitOp::StageFile {
                repo_rel: "src/a.rs".to_owned(),
            },
            GitOp::StageAll {
                scope_rel: Some("sub".to_owned()),
            },
            GitOp::UnstageFile {
                repo_rel: "src/a.rs".to_owned(),
                initial: true,
            },
            GitOp::UnstageAll {
                scope_rel: None,
                initial: false,
            },
            GitOp::Commit {
                message: "feat: initial".to_owned(),
            },
            GitOp::ListBranches,
            GitOp::SwitchBranch {
                name: "dev".to_owned(),
            },
            GitOp::CreateBranch {
                name: "feat/new".to_owned(),
            },
        ];

        // 既定応答はすべて空の正常終了
        for op in &all_ops {
            assert_eq!(
                runner.run(&repo, op, timeout, &cancel).unwrap(),
                GitOutput::ok(Vec::new())
            );
        }
        assert_eq!(runner.call_count(), all_ops.len());
        assert_eq!(
            runner.calls(),
            all_ops
                .iter()
                .cloned()
                .map(|op| (repo.clone(), op))
                .collect::<Vec<_>>()
        );

        // 個別・既定応答と FIFO キューの設定
        runner.set_unified_staged_diff("src/a.rs", Ok(GitOutput::ok(b"staged-diff")));
        runner.set_unified_unstaged_diff("src/a.rs", Ok(GitOutput::ok(b"unstaged-diff")));
        runner.set_stage_result("src/a.rs", Ok(GitOutput::ok(b"staged")));
        runner.set_stage_all_result(Ok(GitOutput::ok(b"staged-all")));
        runner.set_unstage_result("src/a.rs", Ok(GitOutput::ok(b"unstaged")));
        runner.set_unstage_all_result(Ok(GitOutput::ok(b"unstaged-all")));
        runner.set_commit_result(Ok(GitOutput::ok(b"[main abc1234] feat: initial\n")));
        runner.set_list_branches(Ok(GitOutput::ok(b"*\tmain\n \tdev\n")));
        runner.set_switch_branch_result("dev", Ok(GitOutput::ok(b"switched")));
        runner.set_create_branch_result("feat/new", Ok(GitOutput::ok(b"created")));

        assert_eq!(
            runner
                .run(&repo, &all_ops[0], timeout, &cancel)
                .unwrap()
                .stdout,
            b"staged-diff"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[1], timeout, &cancel)
                .unwrap()
                .stdout,
            b"unstaged-diff"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[2], timeout, &cancel)
                .unwrap()
                .stdout,
            b"staged"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[3], timeout, &cancel)
                .unwrap()
                .stdout,
            b"staged-all"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[4], timeout, &cancel)
                .unwrap()
                .stdout,
            b"unstaged"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[5], timeout, &cancel)
                .unwrap()
                .stdout,
            b"unstaged-all"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[6], timeout, &cancel)
                .unwrap()
                .stdout,
            b"[main abc1234] feat: initial\n"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[7], timeout, &cancel)
                .unwrap()
                .stdout,
            b"*\tmain\n \tdev\n"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[8], timeout, &cancel)
                .unwrap()
                .stdout,
            b"switched"
        );
        assert_eq!(
            runner
                .run(&repo, &all_ops[9], timeout, &cancel)
                .unwrap()
                .stdout,
            b"created"
        );

        // FIFO キューは応答マップより優先して消費される
        runner.push_response(Ok(GitOutput::ok(b"queued-1")));
        runner.push_response(Err(GitError::TimedOut));
        assert_eq!(
            runner
                .run(&repo, &GitOp::ListBranches, timeout, &cancel)
                .unwrap()
                .stdout,
            b"queued-1"
        );
        assert_eq!(
            runner.run(&repo, &GitOp::ListBranches, timeout, &cancel),
            Err(GitError::TimedOut)
        );
        assert_eq!(
            runner
                .run(&repo, &GitOp::ListBranches, timeout, &cancel)
                .unwrap()
                .stdout,
            b"*\tmain\n \tdev\n"
        );

        // set_not_installed は全 10 バリアントとキューにも効く
        runner.push_response(Ok(GitOutput::ok(b"stale")));
        runner.set_not_installed();
        for op in &all_ops {
            assert_eq!(
                runner.run(&repo, op, timeout, &cancel),
                Err(GitError::NotInstalled)
            );
        }
    }

    #[test]
    fn fake_git_runner_supports_unit24_ops() {
        let runner = FakeGitRunner::new();
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let repo = PathBuf::from(r"C:\repo");

        let all_ops = vec![
            GitOp::Fetch,
            GitOp::Pull,
            GitOp::Push,
            GitOp::ListStashes,
            GitOp::StashPush {
                message: Some("wip".to_owned()),
            },
            GitOp::StashApply {
                stash_ref: "stash@{0}".to_owned(),
            },
            GitOp::StashPop {
                stash_ref: "stash@{0}".to_owned(),
            },
            GitOp::StashDrop {
                stash_ref: "stash@{0}".to_owned(),
            },
            GitOp::FileLog {
                repo_rel: "src/main.rs".to_owned(),
            },
            GitOp::Blame {
                repo_rel: "src/main.rs".to_owned(),
            },
            GitOp::ShowCommitDiff {
                oid: "1234567".to_owned(),
                repo_rel: "src/main.rs".to_owned(),
            },
        ];

        // 既定応答はすべて空の正常終了
        for op in &all_ops {
            assert_eq!(
                runner.run(&repo, op, timeout, &cancel).unwrap(),
                GitOutput::ok(Vec::new())
            );
        }
        assert_eq!(runner.call_count(), all_ops.len());

        // 個別・既定応答の設定
        runner.set_fetch_result(Ok(GitOutput::ok(b"fetched")));
        runner.set_pull_result(Ok(GitOutput::ok(b"pulled")));
        runner.set_push_result(Ok(GitOutput::ok(b"pushed")));
        runner.set_list_stashes(Ok(GitOutput::ok(
            b"stash@{0}\t2026-12-18 00:00:00 +0900\tOn main: wip\n",
        )));
        runner.set_stash_push_result(Ok(GitOutput::ok(b"saved")));
        runner.set_stash_apply_result("stash@{0}", Ok(GitOutput::ok(b"applied")));
        runner.set_default_stash_apply_result(Ok(GitOutput::ok(b"default-apply")));
        runner.set_stash_pop_result("stash@{0}", Ok(GitOutput::ok(b"popped")));
        runner.set_default_stash_pop_result(Ok(GitOutput::ok(b"default-pop")));
        runner.set_stash_drop_result("stash@{0}", Ok(GitOutput::ok(b"dropped")));
        runner.set_default_stash_drop_result(Ok(GitOutput::ok(b"default-drop")));
        runner.set_file_log("src/main.rs", Ok(GitOutput::ok(b"log-entry")));
        runner.set_default_file_log(Ok(GitOutput::ok(b"default-log")));
        runner.set_blame("src/main.rs", Ok(GitOutput::ok(b"blame-data")));
        runner.set_default_blame(Ok(GitOutput::ok(b"default-blame")));
        runner.set_commit_diff("1234567", "src/main.rs", Ok(GitOutput::ok(b"commit-diff")));
        runner.set_default_commit_diff(Ok(GitOutput::ok(b"default-commit-diff")));

        let expected: [&[u8]; 11] = [
            b"fetched",
            b"pulled",
            b"pushed",
            b"stash@{0}\t2026-12-18 00:00:00 +0900\tOn main: wip\n",
            b"saved",
            b"applied",
            b"popped",
            b"dropped",
            b"log-entry",
            b"blame-data",
            b"commit-diff",
        ];
        for (op, want) in all_ops.iter().zip(expected) {
            assert_eq!(
                runner.run(&repo, op, timeout, &cancel).unwrap().stdout,
                want
            );
        }

        // 未登録キーは既定応答へフォールバック
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::StashApply {
                        stash_ref: "stash@{1}".to_owned()
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .stdout,
            b"default-apply"
        );
        assert_eq!(
            runner
                .run(
                    &repo,
                    &GitOp::ShowCommitDiff {
                        oid: "abcdef1".to_owned(),
                        repo_rel: "other.rs".to_owned(),
                    },
                    timeout,
                    &cancel
                )
                .unwrap()
                .stdout,
            b"default-commit-diff"
        );

        // set_not_installed は新規 11 バリアントすべてに効く
        runner.set_not_installed();
        for op in &all_ops {
            assert_eq!(
                runner.run(&repo, op, timeout, &cancel),
                Err(GitError::NotInstalled)
            );
        }
    }
}
