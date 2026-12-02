//! 第 5 回：ターミナル（NFR-008。ADR-008、M-026 win32_pty / M-017 vt / M-018 grid の最小限の試作）
//!
//! ConPTY でシェルを起動して Job Object に入れ、出力を専用スレッドで読んで vte で解釈し、
//! 表示中の画面（セル配列）とスクロールバックを更新する。製品の M-018 の圧縮表現・属性・選択・
//! リサイズは作らない（IDE 側のメモリの目安を取るのが目的）。

use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::*;
use windows_core::{PCWSTR, PWSTR};

/// スクロールバックの上限（BRL-008）
const SCROLLBACK_MAX: usize = 10_000;

// ---------------------------------------------------------------------------
// 画面（M-018 の最小版）

/// 全角文字の右半分のセル
const WIDE_TAIL: char = '\0';

pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<char>,
    cx: usize,
    cy: usize,
    /// 押し出された行（製品はテキスト＋属性のランレングスの圧縮表現。ここではテキストだけ）
    scrollback: VecDeque<Box<str>>,
}

fn is_wide(c: char) -> bool {
    let u = c as u32;
    matches!(u,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD)
}

impl Grid {
    pub fn new(cols: usize, rows: usize) -> Grid {
        let (cols, rows) = (cols.max(20), rows.max(2));
        Grid {
            cols,
            rows,
            cells: vec![' '; cols * rows],
            cx: 0,
            cy: 0,
            scrollback: VecDeque::new(),
        }
    }

    pub fn row_text(&self, r: usize) -> String {
        let row = &self.cells[r * self.cols..(r + 1) * self.cols];
        let s: String = row.iter().filter(|&&c| c != WIDE_TAIL).collect();
        s.trim_end().to_string()
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    fn scroll_up(&mut self) {
        let top = self.row_text(0).into_boxed_str();
        if self.scrollback.len() >= SCROLLBACK_MAX {
            self.scrollback.pop_front();
        }
        self.scrollback.push_back(top);
        self.cells.copy_within(self.cols.., 0);
        let n = self.cells.len();
        self.cells[n - self.cols..].fill(' ');
    }

    fn newline(&mut self) {
        if self.cy + 1 >= self.rows {
            self.scroll_up();
        } else {
            self.cy += 1;
        }
    }

    fn put(&mut self, c: char) {
        let w = if is_wide(c) { 2 } else { 1 };
        if self.cx + w > self.cols {
            self.cx = 0;
            self.newline();
        }
        let i = self.cy * self.cols + self.cx;
        self.cells[i] = c;
        if w == 2 {
            self.cells[i + 1] = WIDE_TAIL;
        }
        self.cx += w;
    }

    fn clear(&mut self, from: usize, to: usize) {
        let to = to.min(self.cells.len());
        if from < to {
            self.cells[from..to].fill(' ');
        }
    }
}

struct Performer<'a>(&'a mut Grid);

/// CSI の n 番目の引数（省略・0 のときは既定値）
fn arg(params: &vte::Params, n: usize, default: usize) -> usize {
    params
        .iter()
        .nth(n)
        .and_then(|p| p.first().copied())
        .filter(|&v| v != 0)
        .map_or(default, usize::from)
}

impl vte::Perform for Performer<'_> {
    fn print(&mut self, c: char) {
        self.0.put(c);
    }

    fn execute(&mut self, byte: u8) {
        let g = &mut *self.0;
        match byte {
            b'\n' | 0x0B | 0x0C => g.newline(),
            b'\r' => g.cx = 0,
            0x08 => g.cx = g.cx.saturating_sub(1),
            b'\t' => g.cx = ((g.cx / 8 + 1) * 8).min(g.cols - 1),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, intermediates: &[u8], _ignore: bool, action: char) {
        if !intermediates.is_empty() {
            return; // ?25l（カーソルの表示切り替え）など。表示に影響しないものは無視する（BRL-014）
        }
        let g = &mut *self.0;
        let (cols, rows) = (g.cols, g.rows);
        match action {
            'H' | 'f' => {
                g.cy = (arg(params, 0, 1) - 1).min(rows - 1);
                g.cx = (arg(params, 1, 1) - 1).min(cols - 1);
            }
            'A' => g.cy = g.cy.saturating_sub(arg(params, 0, 1)),
            'B' => g.cy = (g.cy + arg(params, 0, 1)).min(rows - 1),
            'C' => g.cx = (g.cx + arg(params, 0, 1)).min(cols - 1),
            'D' => g.cx = g.cx.saturating_sub(arg(params, 0, 1)),
            'G' => g.cx = (arg(params, 0, 1) - 1).min(cols - 1),
            'd' => g.cy = (arg(params, 0, 1) - 1).min(rows - 1),
            'K' => {
                let row = g.cy * cols;
                match arg(params, 0, 0) {
                    0 => g.clear(row + g.cx, row + cols),
                    1 => g.clear(row, row + g.cx + 1),
                    _ => g.clear(row, row + cols),
                }
            }
            'J' => {
                let at = g.cy * cols + g.cx;
                match arg(params, 0, 0) {
                    0 => g.clear(at, rows * cols),
                    1 => g.clear(0, at + 1),
                    _ => g.clear(0, rows * cols),
                }
            }
            'X' => {
                let at = g.cy * cols + g.cx;
                let n = arg(params, 0, 1).min(cols - g.cx);
                g.clear(at, at + n);
            }
            _ => {} // SGR（色）などは描画に使わない
        }
    }
}

// ---------------------------------------------------------------------------
// ConPTY（M-026 の spawn の最小版）

pub struct Stats {
    /// 最初の出力を読んだ QPC（0 = まだ）
    pub first_output: AtomicI64,
    pub bytes: AtomicU64,
    /// UI へ通知済みで、まだ UI が取り込んでいない（通知を重ねない）
    pub pending: AtomicBool,
}

pub struct Terminal {
    hpc: HPCON,
    job: OwnedHandle,
    _process: OwnedHandle,
    /// 入力側。閉じるとシェルが終わるので持ち続ける
    _input: OwnedHandle,
    pub shell_pid: u32,
    pub grid: Arc<Mutex<Grid>>,
    pub stats: Arc<Stats>,
}

fn owned(h: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}

fn resolve_shell(shell: &str) -> String {
    if shell.contains('\\') {
        return shell.to_string();
    }
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    format!("{}\\{shell}", String::from_utf16_lossy(&buf[..n]))
}

/// シェルを起動する。出力のたびに（UI が取り込むまでは 1 回だけ）`notify` を呼ぶ
pub fn spawn(shell: &str, cols: usize, rows: usize, notify: impl Fn() + Send + 'static) -> windows_core::Result<Terminal> {
    let grid = Arc::new(Mutex::new(Grid::new(cols, rows)));
    let (cols, rows) = {
        let g = grid.lock().unwrap();
        (g.cols, g.rows)
    };
    let path = resolve_shell(shell);
    unsafe {
        let (mut in_r, mut in_w, mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
        CreatePipe(&mut in_r, &mut in_w, None, 0)?;
        let (in_r, in_w) = (owned(in_r), owned(in_w));
        CreatePipe(&mut out_r, &mut out_w, None, 0)?;
        let (out_r, out_w) = (owned(out_r), owned(out_w));
        let size = COORD {
            X: cols as i16,
            Y: rows as i16,
        };
        let hpc = CreatePseudoConsole(size, HANDLE(in_r.as_raw_handle()), HANDLE(out_w.as_raw_handle()), 0)?;

        // 疑似コンソールを子プロセスに渡す属性リスト
        let mut bytes = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut bytes);
        let mut attr_buf = vec![0u8; bytes];
        let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut c_void);
        let spawned = (|| -> windows_core::Result<(PROCESS_INFORMATION, HANDLE)> {
            InitializeProcThreadAttributeList(Some(attrs), 1, None, &mut bytes)?;
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(hpc.0 as *const c_void),
                size_of::<HPCON>(),
                None,
                None,
            )?;
            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // 標準ハンドルを空で明示する。指定しないと、IDE 自身の標準ハンドル（コンソールやパイプから
            // 起動された場合）がシェルに引き継がれ、出力が疑似コンソールではなくそちらへ出る（第 5 回で確認）
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.lpAttributeList = attrs;
            let app: Vec<u16> = path.encode_utf16().chain([0]).collect();
            let mut cmdline: Vec<u16> = format!("\"{path}\"").encode_utf16().chain([0]).collect();
            let mut pi = PROCESS_INFORMATION::default();
            CreateProcessW(
                PCWSTR(app.as_ptr()),
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                None,
                PCWSTR::null(),
                &si.StartupInfo,
                &mut pi,
            )?;
            // IDE が異常終了しても子孫ごと終わるよう Job Object に入れてから動かす（ADR-008）
            let job = CreateJobObjectW(None, PCWSTR::null())?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )?;
            AssignProcessToJobObject(job, pi.hProcess)?;
            ResumeThread(pi.hThread);
            let _ = CloseHandle(pi.hThread);
            Ok((pi, job))
        })();
        DeleteProcThreadAttributeList(attrs);
        let (pi, job) = match spawned {
            Ok(v) => v,
            Err(e) => {
                ClosePseudoConsole(hpc);
                return Err(e);
            }
        };
        // 疑似コンソール側の端は閉じる（conhost が持つ）
        drop(in_r);
        drop(out_w);

        let stats = Arc::new(Stats {
            first_output: AtomicI64::new(0),
            bytes: AtomicU64::new(0),
            pending: AtomicBool::new(false),
        });
        let (g2, s2) = (grid.clone(), stats.clone());
        let mut reader = File::from(out_r);
        // 読み取りスレッド（M-019）。スタックは小さく指定する（03 §6.2）
        std::thread::Builder::new()
            .name("pty-reader".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut parser = vte::Parser::new();
                let mut buf = vec![0u8; 4096];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break, // EOF（ERROR_BROKEN_PIPE）＝終了済み
                        Ok(n) => n,
                    };
                    if s2.first_output.load(Ordering::Relaxed) == 0 {
                        s2.first_output.store(crate::qpc(), Ordering::Relaxed);
                    }
                    s2.bytes.fetch_add(n as u64, Ordering::Relaxed);
                    if let Ok(mut g) = g2.lock() {
                        parser.advance(&mut Performer(&mut g), &buf[..n]);
                    }
                    if !s2.pending.swap(true, Ordering::AcqRel) {
                        notify();
                    }
                }
            })
            .map_err(|_| windows_core::Error::from(windows::Win32::Foundation::E_FAIL))?;

        Ok(Terminal {
            hpc,
            job: owned(job),
            _process: owned(pi.hProcess),
            _input: in_w,
            shell_pid: pi.dwProcessId,
            grid,
            stats,
        })
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        unsafe {
            // 製品は「終了要求 → 3 秒待つ → TerminateJobObject」（ASM-050）。試作はすぐ終わらせる
            let _ = TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1);
            ClosePseudoConsole(self.hpc);
        }
    }
}
