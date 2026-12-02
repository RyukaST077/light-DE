//! Win32 のファイルシステム変更通知（IF-002、M-027）。

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ulide_platform::fs::{Paths, is_atomic_temp_name};
use ulide_platform::watch::{
    Change, ChangeKind, FsWatch, WatchEvent, WatchFilter, WatchId, WatchSink,
};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_NOTIFY_CLEANUP, ERROR_NOTIFY_ENUM_DIR, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{
    CancelIoEx, CreateIoCompletionPort, GetOverlappedResult, GetQueuedCompletionStatus, OVERLAPPED,
    PostQueuedCompletionStatus,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE};
use windows_core::PCWSTR;

use crate::error::{from_windows_error, map_error, win32_code};
use crate::paths::Win32Paths;

const BATCH_WINDOW: Duration = Duration::from_millis(150);
/// 完了から次の `ReadDirectoryChangesW` までの間隔。その間の変更は OS がハンドルのバッファにため、次の発行でまとめて返す
/// （あふれれば転送 0 で overflow）。連続する変更の間も監視のスレッドが起きるのは 50 ms に 1 回まで（除外対象への
/// 書き込みの CPU：SC-007、A-026）。最初の変更は待ち受け中なので遅れない
const REARM_DELAY: Duration = Duration::from_millis(50);
const STOP_TIMEOUT: Duration = Duration::from_secs(1);
const BATCH_CAP: usize = 4096;
const ROOT_BUFFER: usize = 64 * 1024;
const FOLDER_BUFFER: usize = 4 * 1024;
const WATCH_STACK: usize = 64 * 1024;
const CONTROL: usize = 0;

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

fn internal_error() -> PlatformError {
    PlatformError::new(ErrorKind::Internal, 0, None)
}

fn open_dir(dir: &Path) -> Result<OwnedHandle, PlatformError> {
    let mut wide: Vec<_> = dir.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return Err(PlatformError::new(
            ErrorKind::InvalidName,
            123,
            Some(dir.to_path_buf()),
        ));
    }
    wide.push(0);
    // SAFETY: the path is a NUL-terminated buffer and no pointer is retained.
    let raw = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .map_err(|error| from_windows_error(&error, Some(dir)))?;
    // SAFETY: creation returned a unique handle, now owned by the result.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw.0) })
}

/// 返事のチャネル。型を一つにして `mpsc` の実体を増やさない（exe の大きさ）
type Reply = Sender<Result<(), PlatformError>>;

enum Control {
    Add {
        id: WatchId,
        path: PathBuf,
        dir: OwnedHandle,
        recursive: bool,
        reply: Reply,
    },
    Remove(WatchId, Reply),
    Stop,
}

struct Worker {
    port: Arc<OwnedHandle>,
    send: Sender<Control>,
    join: JoinHandle<()>,
    ended: Receiver<Result<(), PlatformError>>,
}

impl Worker {
    fn start(sink: WatchSink, filter: Arc<RwLock<WatchFilter>>) -> Result<Self, PlatformError> {
        // SAFETY: INVALID_HANDLE_VALUE creates an unassociated completion port.
        let raw = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, None, 0, 1) }
            .map_err(|error| from_windows_error(&error, None))?;
        // SAFETY: the new completion port is uniquely owned here.
        let port = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw.0) });
        let worker_port = Arc::clone(&port);
        let (send, receive) = mpsc::channel();
        let (done, ended) = mpsc::channel();
        let join = thread::Builder::new()
            .name("ulide-fswatch".into())
            .stack_size(WATCH_STACK)
            .spawn(move || {
                let mut state = Port::new(handle(&worker_port), sink, filter);
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| state.run(&receive)))
                    .is_err()
                {
                    state.fail_all(internal_error());
                }
                drop(state);
                let _ = done.send(Ok(()));
            })
            .map_err(|_| internal_error())?;
        Ok(Self {
            port,
            send,
            join,
            ended,
        })
    }

    fn post(&self, control: Control) -> Result<(), PlatformError> {
        self.send.send(control).map_err(|_| internal_error())?;
        // SAFETY: both ends retain the port until their operations complete.
        unsafe { PostQueuedCompletionStatus(handle(&self.port), 0, CONTROL, None) }
            .map_err(|error| from_windows_error(&error, None))
    }

    fn stop(self) {
        let _ = self.post(Control::Stop);
        if self.ended.recv_timeout(STOP_TIMEOUT).is_ok() || self.join.is_finished() {
            let _ = self.join.join();
        }
    }
}

/// 監視対象がある間だけ、一つの完了ポートとスレッドを使う（M-027）。
pub struct Win32FsWatch {
    sink: WatchSink,
    filter: Arc<RwLock<WatchFilter>>,
    worker: Option<Worker>,
    active: Vec<WatchId>,
    next: u32,
}

impl Win32FsWatch {
    /// 監視の口を作る。スレッドは作らない（最初の `watch` で作る：M-027 §4、R-15）
    pub fn new(sink: WatchSink, filter: WatchFilter) -> Self {
        Self {
            sink,
            filter: Arc::new(RwLock::new(filter)),
            worker: None,
            active: Vec::new(),
            next: 0,
        }
    }
}

impl FsWatch for Win32FsWatch {
    fn watch(&mut self, path: &Path, recursive: bool) -> Result<WatchId, PlatformError> {
        let dir = open_dir(path)?;
        if !self.thread_running() {
            self.shutdown();
            self.worker = Some(Worker::start(
                Arc::clone(&self.sink),
                Arc::clone(&self.filter),
            )?);
        }
        self.next = self.next.checked_add(1).ok_or_else(internal_error)?;
        let id = WatchId(self.next);
        let (reply, receive) = mpsc::channel();
        let result = self
            .worker
            .as_ref()
            .ok_or_else(internal_error)?
            .post(Control::Add {
                id,
                path: path.to_path_buf(),
                dir,
                recursive,
                reply,
            })
            .and_then(|()| receive.recv().map_err(|_| internal_error())?);
        match result {
            Ok(()) => {
                self.active.push(id);
                Ok(id)
            }
            Err(error) => {
                if self.active.is_empty() {
                    self.shutdown();
                }
                Err(error)
            }
        }
    }

    fn unwatch(&mut self, id: WatchId) {
        let Some(index) = self.active.iter().position(|active| *active == id) else {
            return;
        };
        self.active.swap_remove(index);
        if self.active.is_empty() {
            self.shutdown();
        } else if let Some(worker) = &self.worker {
            let (reply, receive) = mpsc::channel();
            if worker.post(Control::Remove(id, reply)).is_ok() {
                let _ = receive.recv_timeout(STOP_TIMEOUT);
            }
        }
    }

    fn set_filter(&mut self, filter: WatchFilter) {
        *self.filter.write().unwrap_or_else(|e| e.into_inner()) = filter;
    }

    fn shutdown(&mut self) {
        self.active.clear();
        if let Some(worker) = self.worker.take() {
            worker.stop();
        }
    }

    fn thread_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.join.is_finished())
    }
}

impl Drop for Win32FsWatch {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Subscription {
    dir: OwnedHandle,
    event: OwnedHandle,
    buffer: Vec<u32>,
    overlapped: Box<OVERLAPPED>,
    recursive: bool,
    parent: bool,
    pending: bool,
    /// 次の発行の予定（完了から `REARM_DELAY` 後）。発行中・予定なしは None
    rearm_at: Option<Instant>,
    target: WatchId,
}

impl Subscription {
    fn new(
        port: HANDLE,
        key: usize,
        dir: OwnedHandle,
        target: WatchId,
        recursive: bool,
        parent: bool,
    ) -> windows_core::Result<Self> {
        // SAFETY: creation takes no name or borrowed security attributes.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null())? };
        // SAFETY: successful CreateEventW transfers ownership of a new handle.
        let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
        // SAFETY: both handles are live and the completion key is unique on the port.
        unsafe { CreateIoCompletionPort(handle(&dir), Some(port), key, 1)? };
        let bytes = if recursive {
            ROOT_BUFFER
        } else {
            FOLDER_BUFFER
        };
        let mut item = Self {
            dir,
            event,
            buffer: vec![0; bytes / size_of::<u32>()],
            overlapped: Box::default(),
            recursive,
            parent,
            pending: false,
            rearm_at: None,
            target,
        };
        item.arm()?;
        Ok(item)
    }

    fn arm(&mut self) -> windows_core::Result<()> {
        *self.overlapped = OVERLAPPED {
            hEvent: handle(&self.event),
            ..OVERLAPPED::default()
        };
        let mut mask = FILE_NOTIFY_CHANGE_DIR_NAME;
        if !self.parent {
            mask |= FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_SIZE
                | FILE_NOTIFY_CHANGE_LAST_WRITE;
        }
        // SAFETY: the buffer and OVERLAPPED are stable until completion or cancellation.
        unsafe {
            ReadDirectoryChangesW(
                handle(&self.dir),
                self.buffer.as_mut_ptr().cast(),
                (self.buffer.len() * size_of::<u32>()) as u32,
                self.recursive,
                mask,
                None,
                Some(&mut *self.overlapped),
                None,
            )?;
        }
        self.pending = true;
        self.rearm_at = None;
        Ok(())
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if self.pending {
            // SAFETY: both owned handles, the buffer, and OVERLAPPED remain alive while the
            // exact operation is cancelled and waited on. A queued completion may still contain
            // the address, so Port processes it by its unique key and never dereferences it.
            unsafe {
                let _ = CancelIoEx(handle(&self.dir), Some(&*self.overlapped));
                let _ = GetOverlappedResult(handle(&self.dir), &*self.overlapped, &mut 0, true);
            }
        }
    }
}

#[derive(Default)]
struct Batch {
    start: Option<Instant>,
    entries: HashMap<PathBuf, ChangeKind>,
    overflow: bool,
}

impl Batch {
    fn push(&mut self, rel: PathBuf, kind: ChangeKind) {
        if self.overflow {
            return;
        }
        self.start.get_or_insert_with(Instant::now);
        use ChangeKind::{Added, Modified, Removed, RenamedFrom, RenamedTo};
        use std::collections::hash_map::Entry;
        match self.entries.entry(rel) {
            Entry::Occupied(mut entry) => {
                let next = match (*entry.get(), kind) {
                    (Added, Removed) => {
                        entry.remove();
                        return;
                    }
                    (Removed, Added) => Modified,
                    (structural @ (Added | Removed | RenamedFrom | RenamedTo), Modified) => {
                        structural
                    }
                    (_, next) => next,
                };
                entry.insert(next);
            }
            Entry::Vacant(entry) => {
                entry.insert(kind);
            }
        }
        if self.entries.len() > BATCH_CAP {
            self.mark_overflow();
        }
    }

    fn mark_overflow(&mut self) {
        self.start.get_or_insert_with(Instant::now);
        self.overflow = true;
        self.entries.clear();
    }
}

struct Target {
    path: PathBuf,
    batch: Batch,
}

struct Port {
    port: HANDLE,
    sink: WatchSink,
    filter: Arc<RwLock<WatchFilter>>,
    targets: HashMap<WatchId, Target>,
    /// 完了キーと購読。数は監視対象の 2 倍以下なので線形の検索で足りる
    subscriptions: Vec<(usize, Subscription)>,
    next_key: usize,
    scratch: Vec<u32>,
}

impl Port {
    fn new(port: HANDLE, sink: WatchSink, filter: Arc<RwLock<WatchFilter>>) -> Self {
        Self {
            port,
            sink,
            filter,
            targets: HashMap::new(),
            subscriptions: Vec::new(),
            next_key: CONTROL,
            scratch: Vec::new(),
        }
    }

    fn add(
        &mut self,
        id: WatchId,
        path: PathBuf,
        dir: OwnedHandle,
        recursive: bool,
    ) -> Result<(), PlatformError> {
        self.next_key += 1;
        let subscription = Subscription::new(self.port, self.next_key, dir, id, recursive, false)
            .map_err(|error| from_windows_error(&error, Some(&path)))?;
        self.subscriptions.push((self.next_key, subscription));
        // The directory's own handle can continue reporting under its old name after a rename.
        // A nonrecursive parent subscription observes that old directory name being removed.
        if path.file_name().is_some()
            && let Some(parent) = path.parent()
            && let Ok(dir) = open_dir(parent)
        {
            self.next_key += 1;
            if let Ok(item) = Subscription::new(self.port, self.next_key, dir, id, false, true) {
                self.subscriptions.push((self.next_key, item));
            }
        }
        self.targets.insert(
            id,
            Target {
                path,
                batch: Batch::default(),
            },
        );
        Ok(())
    }

    fn remove(&mut self, id: WatchId) {
        self.subscriptions.retain(|(_, sub)| sub.target != id);
        self.targets.remove(&id);
    }

    fn fail_all(&mut self, error: PlatformError) {
        for (id, _) in self.targets.drain() {
            (self.sink)(WatchEvent::Failed(id, error.clone()));
        }
    }

    fn run(&mut self, control: &Receiver<Control>) {
        loop {
            let timeout = self.flush_and_next_timeout();
            let (mut bytes, mut key, mut overlapped) = (0, 0, null_mut());
            // SAFETY: the port and all mutable output pointers live for this call.
            let status = unsafe {
                GetQueuedCompletionStatus(self.port, &mut bytes, &mut key, &mut overlapped, timeout)
            };
            if overlapped.is_null() {
                match status {
                    Err(error) if win32_code(error.code().0 as u32) == WAIT_TIMEOUT.0 => continue,
                    Err(error) => {
                        self.fail_all(from_windows_error(&error, None));
                        return;
                    }
                    Ok(()) if key == CONTROL => match control.recv() {
                        Ok(Control::Add {
                            id,
                            path,
                            dir,
                            recursive,
                            reply,
                        }) => {
                            let _ = reply.send(self.add(id, path, dir, recursive));
                        }
                        Ok(Control::Remove(id, reply)) => {
                            self.remove(id);
                            let _ = reply.send(Ok(()));
                        }
                        Ok(Control::Stop) | Err(_) => return,
                    },
                    Ok(()) => {}
                }
            } else {
                self.completed(key, bytes as usize, status);
            }
        }
    }

    fn flush_and_next_timeout(&mut self) -> u32 {
        let now = Instant::now();
        let mut timeout = INFINITE;
        let mut failed = Vec::new();
        for (key, sub) in &mut self.subscriptions {
            let Some(at) = sub.rearm_at else {
                continue;
            };
            let left = at.saturating_duration_since(now);
            if !left.is_zero() {
                timeout = timeout.min(left.as_micros().div_ceil(1000).max(1) as u32);
            } else if let Err(error) = sub.arm() {
                failed.push((*key, sub.target, sub.parent, error));
            }
        }
        for (key, id, parent, error) in failed {
            // 予定の間にフォルダが消された・名前が変わった：発行が拒否される（完了の側の判定と同じ）
            let code = win32_code(error.code().0 as u32);
            let gone = !parent && (code == ERROR_ACCESS_DENIED.0 || code == ERROR_NOTIFY_CLEANUP.0);
            self.subscription_failed(id, key, parent, gone, from_windows_error(&error, None));
        }
        for (id, target) in &mut self.targets {
            let Some(start) = target.batch.start else {
                continue;
            };
            let left = BATCH_WINDOW.saturating_sub(now.duration_since(start));
            if !left.is_zero() {
                timeout = timeout.min(left.as_micros().div_ceil(1000).max(1) as u32);
                continue;
            }
            let batch = std::mem::take(&mut target.batch);
            if !batch.entries.is_empty() || batch.overflow {
                let changes = batch
                    .entries
                    .into_iter()
                    .map(|(rel, kind)| Change { rel, kind })
                    .collect();
                (self.sink)(WatchEvent::Changed {
                    id: *id,
                    changes,
                    overflow: batch.overflow,
                });
            }
        }
        timeout
    }

    fn completed(&mut self, key: usize, bytes: usize, status: windows_core::Result<()>) {
        let Some((_, sub)) = self.subscriptions.iter_mut().find(|(k, _)| *k == key) else {
            return;
        };
        sub.pending = false;
        let (id, parent) = (sub.target, sub.parent);
        let code = status.err().map_or(0, |e| win32_code(e.code().0 as u32));
        if code != 0 && code != ERROR_NOTIFY_ENUM_DIR.0 {
            let gone = !parent && (code == ERROR_ACCESS_DENIED.0 || code == ERROR_NOTIFY_CLEANUP.0);
            self.subscription_failed(id, key, parent, gone, map_error(code, None));
            return;
        }
        let bytes = bytes.min(sub.buffer.len() * size_of::<u32>());
        let overflow = bytes == 0 || code == ERROR_NOTIFY_ENUM_DIR.0;
        if !overflow {
            self.scratch.clear();
            self.scratch
                .extend_from_slice(&sub.buffer[..bytes.div_ceil(size_of::<u32>())]);
        }
        // 次の発行は `REARM_DELAY` 後（`flush_and_next_timeout`）。その間の変更は OS のバッファにたまる
        sub.rearm_at = Some(Instant::now() + REARM_DELAY);
        let Some(target) = self.targets.get_mut(&id) else {
            return;
        };
        if overflow {
            if parent && !target.path.is_dir() {
                self.remove(id);
                (self.sink)(WatchEvent::Gone(id));
            } else {
                target.batch.mark_overflow();
            }
            return;
        }
        // SAFETY: scratch is initialized and independent of the buffer just rearmed for I/O.
        let packet =
            unsafe { std::slice::from_raw_parts(self.scratch.as_ptr().cast::<u8>(), bytes) };
        if parent {
            let old_name = target.path.file_name();
            let disappeared = records(packet).any(|change| {
                matches!(change.kind, ChangeKind::Removed | ChangeKind::RenamedFrom)
                    && old_name
                        .is_some_and(|name| Win32Paths.same_path(Path::new(name), &change.rel))
            }) && !target.path.is_dir();
            if disappeared {
                self.remove(id);
                (self.sink)(WatchEvent::Gone(id));
            }
        } else {
            let filter = Arc::clone(&self.filter.read().unwrap_or_else(|e| e.into_inner()));
            for change in records(packet) {
                if !change.rel.file_name().is_some_and(is_atomic_temp_name)
                    && filter(id, &change.rel)
                {
                    target.batch.push(change.rel, change.kind);
                }
            }
        }
    }

    fn subscription_failed(
        &mut self,
        id: WatchId,
        key: usize,
        parent: bool,
        gone: bool,
        error: PlatformError,
    ) {
        if parent {
            self.subscriptions.retain(|(k, _)| *k != key);
            if self
                .targets
                .get(&id)
                .is_some_and(|target| !target.path.is_dir())
            {
                self.remove(id);
                (self.sink)(WatchEvent::Gone(id));
            }
        } else {
            self.remove(id);
            (self.sink)(if gone {
                WatchEvent::Gone(id)
            } else {
                WatchEvent::Failed(id, error)
            });
        }
    }
}

fn records(mut packet: &[u8]) -> impl Iterator<Item = Change> + '_ {
    std::iter::from_fn(move || {
        while packet.len() >= 12 {
            let word = |at| u32::from_le_bytes(packet[at..at + 4].try_into().unwrap());
            let (next, action, name_len) = (word(0) as usize, word(4), word(8) as usize);
            let name = packet.get(12..12 + name_len)?;
            packet = if next >= 12 + name_len {
                packet.get(next..).unwrap_or_default()
            } else {
                &[]
            };
            let kind = match action {
                1 => ChangeKind::Added,
                2 => ChangeKind::Removed,
                3 => ChangeKind::Modified,
                4 => ChangeKind::RenamedFrom,
                5 => ChangeKind::RenamedTo,
                _ => continue,
            };
            if name_len == 0 || name_len % 2 != 0 {
                continue;
            }
            let wide: Vec<_> = name
                .as_chunks::<2>()
                .0
                .iter()
                .map(|w| u16::from_le_bytes(*w))
                .collect();
            return Some(Change {
                rel: PathBuf::from(OsString::from_wide(&wide)),
                kind,
            });
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("ulide-fw-{}-{ticket}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn setup() -> (Win32FsWatch, Receiver<WatchEvent>) {
        let (tx, rx) = mpsc::channel();
        (
            Win32FsWatch::new(
                Arc::new(move |event| {
                    let _ = tx.send(event);
                }),
                Arc::new(|_, _| true),
            ),
            rx,
        )
    }

    fn expect_batch(rx: &Receiver<WatchEvent>, watched: WatchId) -> (Vec<Change>, bool) {
        match rx.recv_timeout(Duration::from_secs(1)).unwrap() {
            WatchEvent::Changed {
                id,
                changes,
                overflow,
            } => {
                assert_eq!(id, watched);
                (changes, overflow)
            }
            event => panic!("expected changed event, got {event:?}"),
        }
    }

    fn assert_change(rx: &Receiver<WatchEvent>, id: WatchId, expected: &[(&str, ChangeKind)]) {
        let (changes, overflow) = expect_batch(rx, id);
        assert!(!overflow);
        assert_eq!(changes.len(), expected.len(), "{changes:?}");
        for (path, kind) in expected {
            assert!(
                changes.contains(&Change {
                    rel: PathBuf::from(path),
                    kind: *kind
                }),
                "{changes:?}"
            );
        }
    }

    #[test]
    fn fw10_new_watcher_has_no_worker() {
        let (watch, _) = setup();
        assert!(!watch.thread_running());
    }

    #[test]
    fn fw11_recursive_watch_notifies_file_creation() {
        let f = Fixture::new();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, true).unwrap();
        fs::write(f.0.join("f"), "contents").unwrap();
        assert_change(&rx, id, &[("f", ChangeKind::Added)]);
        assert!(watch.thread_running());
    }

    #[test]
    fn fw12_burst_is_grouped_into_one_notification() {
        let f = Fixture::new();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, true).unwrap();
        let start = Instant::now();
        for n in 0..50 {
            fs::File::create(f.0.join(format!("{n}.txt"))).unwrap();
        }
        let (changes, overflow) = expect_batch(&rx, id);
        assert_eq!(changes.len(), 50);
        assert!(!overflow);
        assert!(start.elapsed() >= BATCH_WINDOW);
        assert!(start.elapsed() <= Duration::from_millis(400));
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn fw13_repeated_writes_coalesce_into_modified() {
        let f = Fixture::new();
        let file = f.0.join("a");
        fs::write(&file, "0").unwrap();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, false).unwrap();
        fs::write(&file, "12").unwrap();
        fs::write(&file, "123").unwrap();
        assert_change(&rx, id, &[("a", ChangeKind::Modified)]);
    }

    #[test]
    fn fw14_rename_delivers_both_names() {
        let f = Fixture::new();
        fs::write(f.0.join("a"), "").unwrap();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, false).unwrap();
        fs::rename(f.0.join("a"), f.0.join("b")).unwrap();
        assert_change(
            &rx,
            id,
            &[("a", ChangeKind::RenamedFrom), ("b", ChangeKind::RenamedTo)],
        );
    }

    #[test]
    fn fw15_immediate_removal_cancels_addition() {
        let f = Fixture::new();
        let (mut watch, rx) = setup();
        watch.watch(&f.0, false).unwrap();
        let file = f.0.join("transient");
        fs::write(&file, "contents").unwrap();
        fs::remove_file(file).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(350)).is_err());
    }

    #[test]
    fn fw16_removal_and_recreation_is_reported_as_modified() {
        let f = Fixture::new();
        let file = f.0.join("a");
        fs::write(&file, "").unwrap();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, false).unwrap();
        fs::remove_file(&file).unwrap();
        fs::write(file, "new").unwrap();
        assert_change(&rx, id, &[("a", ChangeKind::Modified)]);
    }

    #[test]
    fn fw17_recursive_watch_delivers_relative_descendant() {
        let f = Fixture::new();
        fs::create_dir(f.0.join("sub")).unwrap();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, true).unwrap();
        fs::write(f.0.join(r"sub\x.txt"), "").unwrap();
        assert_change(&rx, id, &[(r"sub\x.txt", ChangeKind::Added)]);
    }

    #[test]
    fn fw18_nonrecursive_watch_does_not_deliver_descendant() {
        let f = Fixture::new();
        fs::create_dir(f.0.join("sub")).unwrap();
        let (mut watch, rx) = setup();
        watch.watch(&f.0, false).unwrap();
        fs::write(f.0.join(r"sub\x.txt"), "").unwrap();
        if let Ok(WatchEvent::Changed {
            changes, overflow, ..
        }) = rx.recv_timeout(Duration::from_millis(350))
        {
            assert!(!overflow);
            assert!(changes.iter().all(|change| change.rel == Path::new("sub")));
        }
    }

    #[test]
    fn fw19_excluded_changes_do_not_wake_the_sink() {
        let f = Fixture::new();
        fs::create_dir(f.0.join(".git")).unwrap();
        let (mut watch, rx) = setup();
        watch.set_filter(Arc::new(|_, path| !path.starts_with(".git")));
        watch.watch(&f.0, true).unwrap();
        let file = f.0.join(r".git\index");
        for _ in 0..1_000 {
            fs::write(&file, "ignored").unwrap();
        }
        assert!(rx.recv_timeout(Duration::from_millis(350)).is_err());
    }

    #[test]
    fn fw20_atomic_temp_rename_delivers_only_the_destination() {
        let f = Fixture::new();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, false).unwrap();
        let temp = f.0.join("x.txt.tmp-1234abcd");
        fs::write(&temp, "contents").unwrap();
        fs::rename(temp, f.0.join("x.txt")).unwrap();
        assert_change(&rx, id, &[("x.txt", ChangeKind::RenamedTo)]);
    }

    #[test]
    fn fw21_removed_or_renamed_watch_directory_is_gone() {
        for rename in [false, true] {
            let f = Fixture::new();
            let dir = f.0.join("watched");
            fs::create_dir(&dir).unwrap();
            let (mut watch, rx) = setup();
            let id = watch.watch(&dir, true).unwrap();
            if rename {
                fs::rename(&dir, f.0.join("moved")).unwrap();
            } else {
                fs::remove_dir(&dir).unwrap();
            }
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(1)).unwrap(),
                WatchEvent::Gone(id)
            );
            assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        }
    }

    #[test]
    fn fw22_last_unwatch_releases_worker_and_directory() {
        let f = Fixture::new();
        let dir = f.0.join("watched");
        fs::create_dir(&dir).unwrap();
        let (mut watch, _) = setup();
        let id = watch.watch(&dir, false).unwrap();
        let start = Instant::now();
        watch.unwatch(id);
        assert!(!watch.thread_running());
        assert!(start.elapsed() <= STOP_TIMEOUT);
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn fw23_nonrecursive_burst_reports_overflow_or_all_changes() {
        let f = Fixture::new();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, false).unwrap();
        for n in 0..1_000 {
            fs::File::create(f.0.join(format!("long-filename-{n}-0123456789"))).unwrap();
        }
        let mut count = 0;
        let mut overflow = false;
        while count < 1_000 && !overflow {
            let (changes, full) = expect_batch(&rx, id);
            count += changes.len();
            overflow = full;
        }
        assert!(overflow || count == 1_000);
    }

    #[test]
    fn fw24_batch_limit_flags_a_full_rescan() {
        let mut batch = Batch::default();
        for n in 0..=BATCH_CAP {
            batch.push(PathBuf::from(format!("{n}.txt")), ChangeKind::Added);
        }
        assert!(batch.overflow);
        assert!(batch.entries.is_empty());
    }

    #[test]
    fn fw27_changes_during_the_rearm_delay_are_not_lost() {
        // 完了の後、次の発行までの 50 ms（REARM_DELAY）の間の変更も OS のバッファから届く
        let f = Fixture::new();
        let (mut watch, rx) = setup();
        let id = watch.watch(&f.0, true).unwrap();
        for n in 0..6 {
            fs::File::create(f.0.join(format!("spaced{n}.txt"))).unwrap();
            std::thread::sleep(Duration::from_millis(15));
        }
        let mut seen = std::collections::HashSet::new();
        while seen.len() < 6 {
            let (changes, overflow) = expect_batch(&rx, id);
            assert!(!overflow);
            seen.extend(changes.into_iter().map(|c| c.rel));
        }
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn fw25_nonexistent_path_never_starts_the_worker() {
        let f = Fixture::new();
        let (mut watch, _) = setup();
        assert_eq!(
            watch
                .watch(&f.0.join("nonexistent"), true)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert!(!watch.thread_running());
    }

    #[test]
    fn fw26_shutdown_releases_all_targets_and_can_restart() {
        let f = Fixture::new();
        let (mut watch, rx) = setup();
        let first = watch.watch(&f.0, false).unwrap();
        watch.watch(&f.0, true).unwrap();
        let start = Instant::now();
        watch.shutdown();
        assert!(!watch.thread_running());
        assert!(start.elapsed() <= STOP_TIMEOUT);
        let next = watch.watch(&f.0, false).unwrap();
        assert_ne!(first, next);
        fs::write(f.0.join("a"), "").unwrap();
        assert_change(&rx, next, &[("a", ChangeKind::Added)]);
    }
}
