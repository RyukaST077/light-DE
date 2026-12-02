use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOTIFY_ENUM_DIR, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, OPEN_EXISTING,
    ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{
    CancelIoEx, CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
    PostQueuedCompletionStatus,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::Threading::{GetCurrentProcess, GetThreadTimes, INFINITE};
use windows::core::PCWSTR;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const STOP: usize = 0;
const DIRECTORY: usize = 1;
const BATCH: Duration = Duration::from_millis(150);
const WAIT_TIMEOUT: i32 = 258;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Fixture(PathBuf);

impl Fixture {
    fn create() -> Result<Self> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path =
            std::env::temp_dir().join(format!("ulide-fswatch-{}-{nonce}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn dir(&self, name: &str) -> Result<PathBuf> {
        let dir = self.0.join(name);
        fs::create_dir(&dir)?;
        Ok(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("fixture cleanup failed: {e}");
        }
    }
}

#[derive(Default)]
struct Summary {
    packets: usize,
    zero_packets: usize,
    enum_dir_packets: usize,
    records: usize,
    added: usize,
    errors: Vec<i32>,
    // Only the small, human-readable cases retain individual notifications.
    order: Vec<(u32, String)>,
}

impl Summary {
    fn add(&mut self, packet: &[u8], keep_names: bool) {
        self.packets += 1;
        if packet.is_empty() {
            self.zero_packets += 1;
        }
        let mut remaining = packet;
        while let Some(header) = remaining.get(..12) {
            let next = word(&header[..4]) as usize;
            let action = word(&header[4..8]);
            let name_bytes = word(&header[8..]) as usize;
            let Some(name) = remaining.get(12..).and_then(|r| r.get(..name_bytes)) else {
                break;
            };
            self.records += 1;
            self.added += usize::from(action == 1);
            if keep_names {
                let units: Vec<_> = name
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect();
                self.order.push((action, String::from_utf16_lossy(&units)));
            }
            if next < 12 || next >= remaining.len() {
                break;
            }
            remaining = &remaining[next..];
        }
    }
}

struct Batch {
    delay: Duration,
    summary: Summary,
}

struct Worker {
    port: Handle,
    thread: Option<JoinHandle<()>>,
    unpause: Option<Sender<()>>,
    batches: mpsc::Receiver<Batch>,
}

impl Worker {
    fn start(
        path: PathBuf,
        buffer_size: usize,
        recursive: bool,
        keep_names: bool,
        pause: bool,
    ) -> Result<Self> {
        let port = Handle(unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, None, 0, 1)? });
        let raw_port = port.0.0 as usize;
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let (batch_tx, batches) = mpsc::channel();
        let running = thread::Builder::new()
            .name("prototype-fswatch".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                // Worker keeps the port until the join and publishes readiness after issuing IO.
                let port = HANDLE(raw_port as *mut _);
                let mut watch = match Watch::start(port, &path, buffer_size, recursive) {
                    Ok(watch) => watch,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err.to_string()));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                if pause {
                    let _ = go_rx.recv();
                }
                watch.run(&batch_tx, keep_names);
            })?;
        let worker = Self {
            port,
            thread: Some(running),
            unpause: pause.then_some(go_tx),
            batches,
        };
        let ready = ready_rx.recv_timeout(Duration::from_secs(3))?;
        if let Err(e) = ready {
            return Err(io::Error::other(e).into());
        }
        Ok(worker)
    }

    fn resume(&mut self) {
        if let Some(sender) = self.unpause.take() {
            let _ = sender.send(());
        }
    }

    fn cpu_ms(&self) -> Result<f64> {
        let handle = self.thread.as_ref().expect("worker active").as_raw_handle();
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe {
            GetThreadTimes(
                HANDLE(handle),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )?;
        }
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Ok((ticks(kernel) + ticks(user)) as f64 / 10_000.0)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.resume();
        let _ = unsafe { PostQueuedCompletionStatus(self.port.0, 0, STOP, None) };
        if let Some(running) = self.thread.take() {
            let _ = running.join();
        }
    }
}

struct Watch {
    dir: Handle,
    port: HANDLE,
    // Vec<u32> is DWORD-aligned as required by ReadDirectoryChangesW.
    buffer: Vec<u32>,
    copy: Vec<u32>,
    overlapped: Box<OVERLAPPED>,
    recursive: bool,
    pending: bool,
}

impl Watch {
    fn start(port: HANDLE, path: &Path, size: usize, recursive: bool) -> Result<Self> {
        let path = wide(path);
        let dir = Handle(unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )?
        });
        unsafe { CreateIoCompletionPort(dir.0, Some(port), DIRECTORY, 1)? };
        let mut this = Self {
            dir,
            port,
            buffer: vec![0; size / size_of::<u32>()],
            copy: vec![0; size / size_of::<u32>()],
            overlapped: Box::default(),
            recursive,
            pending: false,
        };
        this.arm()?;
        Ok(this)
    }

    fn arm(&mut self) -> windows::core::Result<()> {
        *self.overlapped = OVERLAPPED::default();
        unsafe {
            ReadDirectoryChangesW(
                self.dir.0,
                self.buffer.as_mut_ptr().cast(),
                (self.buffer.len() * size_of::<u32>()) as u32,
                self.recursive,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
                None,
                Some(&mut *self.overlapped),
                None,
            )?;
        }
        self.pending = true;
        Ok(())
    }

    fn run(&mut self, batches: &Sender<Batch>, keep_names: bool) {
        let mut started: Option<Instant> = None;
        let mut summary = Summary::default();
        loop {
            let timeout = match started {
                Some(first) if first.elapsed() >= BATCH => {
                    let _ = batches.send(Batch {
                        delay: first.elapsed(),
                        summary: std::mem::take(&mut summary),
                    });
                    started = None;
                    continue;
                }
                Some(first) => (BATCH
                    .saturating_sub(first.elapsed())
                    .as_micros()
                    .div_ceil(1000) as u32)
                    .max(1),
                None => INFINITE,
            };
            let mut bytes = 0;
            let mut key = 0;
            let mut ov = null_mut();
            let status = unsafe {
                GetQueuedCompletionStatus(self.port, &mut bytes, &mut key, &mut ov, timeout)
            };
            if ov.is_null() {
                match status {
                    Ok(()) if key == STOP => break,
                    Err(e) if code(&e) == WAIT_TIMEOUT => continue,
                    Err(e) => {
                        summary.errors.push(code(&e));
                        let _ = batches.send(Batch {
                            delay: Duration::ZERO,
                            summary,
                        });
                        break;
                    }
                    Ok(()) => continue,
                }
            }

            self.pending = false;
            started.get_or_insert_with(Instant::now);
            match status {
                Ok(()) => {
                    let bytes = (bytes as usize).min(self.buffer.len() * size_of::<u32>());
                    let words = bytes.div_ceil(size_of::<u32>());
                    self.copy[..words].copy_from_slice(&self.buffer[..words]);
                    if let Err(e) = self.arm() {
                        summary.errors.push(code(&e));
                    }
                    // Copy remains untouched by the next outstanding IO on buffer.
                    let packet =
                        unsafe { std::slice::from_raw_parts(self.copy.as_ptr().cast(), bytes) };
                    summary.add(packet, keep_names);
                }
                Err(e) if code(&e) == ERROR_NOTIFY_ENUM_DIR.0 as i32 => {
                    summary.packets += 1;
                    summary.enum_dir_packets += 1;
                    if let Err(e) = self.arm() {
                        summary.errors.push(code(&e));
                    }
                }
                Err(e) => summary.errors.push(code(&e)),
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if self.pending {
            let _ = unsafe { CancelIoEx(self.dir.0, Some(&*self.overlapped)) };
            let mut bytes = 0;
            let mut key = 0;
            let mut ov = null_mut();
            // Pending IO may still access the buffer and OVERLAPPED until dequeued.
            let _ = unsafe {
                GetQueuedCompletionStatus(self.port, &mut bytes, &mut key, &mut ov, INFINITE)
            };
            debug_assert!(!ov.is_null() && key == DIRECTORY);
        }
    }
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("FILE_NOTIFY_INFORMATION word"))
}

fn code(error: &windows::core::Error) -> i32 {
    error.code().0 & 0xffff
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn private_working_set() -> Result<usize> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    counters.cb = size;
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(),
            size,
        )
    };
    if !ok.as_bool() {
        return Err(io::Error::last_os_error().into());
    };
    Ok(counters.PrivateWorkingSetSize)
}

fn batching(fixture: &Fixture) -> Result<()> {
    let dir = fixture.dir("batch")?;
    let memory_before = private_working_set()?;
    let worker = Worker::start(dir.clone(), 64 * 1024, true, false, false)?;
    let memory_armed = private_working_set()?;
    let cpu_before = worker.cpu_ms()?;
    assert!(matches!(
        worker.batches.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let cpu_after = worker.cpu_ms()?;
    let first_write = Instant::now();
    for index in 0..50 {
        fs::write(dir.join(format!("test-{index:04}.txt")), [])?;
    }
    let write_ms = first_write.elapsed().as_secs_f64() * 1000.0;
    let batch = worker.batches.recv_timeout(Duration::from_secs(2))?;
    let total_ms = first_write.elapsed().as_secs_f64() * 1000.0;
    let mut batches = 1;
    let mut added = batch.summary.added;
    let mut records = batch.summary.records;
    while let Ok(next) = worker.batches.recv_timeout(Duration::from_millis(300)) {
        batches += 1;
        added += next.summary.added;
        records += next.summary.records;
    }
    assert_eq!(added, 50);
    let memory_active = private_working_set()?;
    println!(
        "batch: file creation {:.2} ms, first packet to report {:.2} ms, first write to report {:.2} ms, batches {batches}, records {records}, idle 5s CPU {:.2} ms, PWS bytes baseline/armed/active {memory_before}/{memory_armed}/{memory_active}",
        write_ms,
        batch.delay.as_secs_f64() * 1000.0,
        total_ms,
        cpu_after - cpu_before,
    );
    Ok(())
}

fn load(
    fixture: &Fixture,
    name: &str,
    count: usize,
    size: usize,
    recursive: bool,
    remove: bool,
    pause: bool,
) -> Result<()> {
    let dir = fixture.dir(name)?;
    let memory_before = private_working_set()?;
    // Delay only draining packets to deterministically stress the fixed-size kernel buffer.
    let mut worker = Worker::start(dir.clone(), size, recursive, false, pause)?;
    let memory_armed = private_working_set()?;
    let cpu_before = worker.cpu_ms()?;
    let start = Instant::now();
    for index in 0..count {
        fs::write(dir.join(format!("test-{index:05}.txt")), [])?;
    }
    if remove {
        for index in 0..count {
            fs::remove_file(dir.join(format!("test-{index:05}.txt")))?;
        }
    }
    let mutation_ms = start.elapsed().as_secs_f64() * 1000.0;
    worker.resume();
    let mut totals = Summary::default();
    while let Ok(batch) = worker.batches.recv_timeout(Duration::from_millis(350)) {
        let s = batch.summary;
        totals.packets += s.packets;
        totals.records += s.records;
        totals.zero_packets += s.zero_packets;
        totals.enum_dir_packets += s.enum_dir_packets;
        totals.errors.extend(s.errors);
    }
    let memory_after = private_working_set()?;
    let cpu_after = worker.cpu_ms()?;
    println!(
        "{name}: files {count}, mutations {:.2} ms, records {}, packets {}, zero {}, ENUM_DIR {}, errors {:?}, watcher CPU {:.2} ms, PWS bytes baseline/armed/active {memory_before}/{memory_armed}/{memory_after}",
        mutation_ms,
        totals.records,
        totals.packets,
        totals.zero_packets,
        totals.enum_dir_packets,
        totals.errors,
        cpu_after - cpu_before,
    );
    Ok(())
}

fn atomic_save(fixture: &Fixture, split: bool) -> Result<()> {
    let dir = fixture.dir(if split { "save-split" } else { "save-batch" })?;
    let target = dir.join("test.rs");
    fs::write(&target, "original")?;
    let worker = Worker::start(dir.clone(), 64 * 1024, true, true, false)?;
    let temp = dir.join("test.rs.tmp-12345678");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    file.write_all(b"replacement")?;
    file.sync_all()?;
    drop(file);
    let mut order = Vec::new();
    if split {
        order.push(
            worker
                .batches
                .recv_timeout(Duration::from_secs(2))?
                .summary
                .order,
        );
    }
    let temp = wide(&temp);
    let target = wide(&target);
    unsafe {
        MoveFileExW(
            PCWSTR(temp.as_ptr()),
            PCWSTR(target.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )?
    };
    while let Ok(batch) = worker.batches.recv_timeout(Duration::from_millis(400)) {
        order.push(batch.summary.order);
    }
    println!("atomic save split={split}: batches {order:?}");
    Ok(())
}

fn watched_directory_removal(fixture: &Fixture, rename: bool) -> Result<()> {
    let dir = fixture.dir(if rename { "rename" } else { "delete" })?;
    let worker = Worker::start(dir.clone(), 4 * 1024, false, true, false)?;
    if rename {
        fs::rename(&dir, dir.with_extension("moved"))?;
    } else {
        fs::remove_dir(&dir)?;
    }
    match worker.batches.recv_timeout(Duration::from_millis(500)) {
        Ok(batch) => println!(
            "watch directory rename={rename}: completion errors {:?}, successful empty packets {}, records {:?}",
            batch.summary.errors, batch.summary.zero_packets, batch.summary.order,
        ),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            println!("watch directory rename={rename}: no completion within 500 ms")
        }
        Err(e) => return Err(e.into()),
    }
    if rename {
        fs::write(dir.with_extension("moved").join("after-rename.txt"), [])?;
        if let Ok(batch) = worker.batches.recv_timeout(Duration::from_millis(500)) {
            println!(
                "mutation in renamed directory: errors {:?}, records {:?}",
                batch.summary.errors, batch.summary.order
            );
        }
    }
    Ok(())
}

fn parent_rename(fixture: &Fixture) -> Result<()> {
    let parent = fixture.dir("parent")?;
    let dir = parent.join("watch");
    fs::create_dir(&dir)?;
    let worker = Worker::start(parent, 4 * 1024, false, true, false)?;
    fs::rename(&dir, dir.with_extension("moved"))?;
    let batch = worker.batches.recv_timeout(Duration::from_secs(2))?;
    println!(
        "parent watch: direct child rename records {:?}",
        batch.summary.order
    );
    Ok(())
}

fn main() -> Result<()> {
    let fixture = Fixture::create()?;
    batching(&fixture)?;
    load(&fixture, "live-64k", 10_000, 64 * 1024, true, true, false)?;
    load(
        &fixture,
        "overflow-64k",
        10_000,
        64 * 1024,
        true,
        true,
        true,
    )?;
    load(&fixture, "live-4k", 1_000, 4 * 1024, false, false, false)?;
    load(&fixture, "overflow-4k", 1_000, 4 * 1024, false, false, true)?;
    atomic_save(&fixture, false)?;
    atomic_save(&fixture, true)?;
    watched_directory_removal(&fixture, false)?;
    watched_directory_removal(&fixture, true)?;
    parent_rename(&fixture)?;
    Ok(())
}
