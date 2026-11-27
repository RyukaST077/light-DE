//! 日本語 IME（IMM32）の確認（FR-039、AC-050、RSK-001。詳細設計 M-023 / IF-005 の試作）。製品コードではない。
//!
//! 1. phase0-probe を dwrite-gdi・--ime で起動し、最前面になったことを確かめる
//! 2. プローブに IME をオン（ひらがな）にさせ、SendInput で「nihongo」→ Space → Space（候補一覧）→ 1 → Enter を送り、
//!    確定した 3 文字を Backspace 3 回で消す（キャレットがウィンドウの外へ出ないように）
//! 3. 次を調べる
//!    - 確定した文字列が「日本語」で、WM_CHAR で重ねて届いていない（二重入力がない）。
//!      Backspace 3 回の後にキャレット行へ「日本語」が残っていない（重ねて挿入されていない）
//!    - 候補一覧がキャレットの行の直下に出る。Windows 11 の日本語 IME の候補一覧は EnumWindows で
//!      見えない（システムの層に描かれる）ため、Space 2 回目の後にキャレット行の下の画素を取り込み、
//!      暗いエディタの背景の上に明るい候補一覧の枠があるかで調べる
//!    - IME の通知（WM_IME_COMPOSITION）の受信から画面への転送完了までの時間
//!    - プライベートワーキングセット（IME を使う前・後）と、IME で読み込まれた DLL
//! 4. --shots <dir> を付けると、1 回目の各段階の画面をそのフォルダに BMP で保存する
//!
//! 引数: ime.exe [--cycles N] [--out <path>] [--shots <dir>] [--probe-args "<追加の引数>"]
//! 測定中はマウス・キーボードに触らないこと（入力は最前面のウィンドウに送られる）。
//! Windows 標準の日本語 IME が既定の入力方式になっていること。

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Performance::QueryPerformanceCounter;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_APP_IME_OPEN: u32 = WM_APP + 1;

/// 最小限の JSON 読み取り（"key":<数値> と "key":[a,b]）
fn json_num(s: &str, key: &str) -> Option<i64> {
    let i = s.find(&format!("\"{key}\":"))? + key.len() + 3;
    let rest = &s[i..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '-' || c == '.')).unwrap_or(rest.len());
    rest[..end].parse::<f64>().ok().map(|v| v as i64)
}

fn json_pair(s: &str, key: &str) -> Option<(i64, i64)> {
    let i = s.find(&format!("\"{key}\":["))? + key.len() + 4;
    let rest = &s[i..];
    let end = rest.find(']')?;
    let (a, b) = rest[..end].split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// "key":"..." の文字列（エスケープは \" と \\ だけ戻す）
fn json_string(s: &str, key: &str) -> Option<String> {
    let i = s.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let mut out = String::new();
    let mut chars = s[i..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
    None
}

/// "key":[{...},{...}] の各オブジェクト（入れ子なし）
fn json_objects<'a>(s: &'a str, key: &str) -> Vec<&'a str> {
    let Some(i) = s.find(&format!("\"{key}\":[")) else { return Vec::new() };
    let rest = &s[i + key.len() + 4..];
    let mut v = Vec::new();
    let mut start = None;
    let mut in_str = false;
    let mut esc = false;
    for (k, c) in rest.char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => start = Some(k),
            '}' => {
                if let Some(a) = start.take() {
                    v.push(&rest[a..=k]);
                }
            }
            ']' if start.is_none() => break,
            _ => {}
        }
    }
    v
}

/// "key":[[a,b],[a,b],...]
fn json_pairs(s: &str, key: &str) -> Vec<(i64, i64)> {
    let Some(i) = s.find(&format!("\"{key}\":[")) else { return Vec::new() };
    let rest = &s[i + key.len() + 4..];
    let end = rest.find("]]").map_or(0, |e| e + 1);
    rest[..end]
        .split(']')
        .filter_map(|p| {
            let p = p.trim_start_matches([',', '[']);
            let (a, b) = p.split_once(',')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        })
        .collect()
}

fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

fn percentile(xs: &[f64], p: f64) -> f64 {
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if s.is_empty() {
        return f64::NAN;
    }
    let k = ((p / 100.0 * s.len() as f64).ceil() as usize).clamp(1, s.len()) - 1;
    s[k]
}

fn key(vk: VIRTUAL_KEY) {
    unsafe {
        let scan = MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16;
        let ki = |flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        SendInput(&[ki(KEYBD_EVENT_FLAGS(0)), ki(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
    }
}

/// プライベートワーキングセット（共有されていないページの数 × 4 KB）。タスクマネージャーの「メモリ」と同じ考え方
fn private_ws(h: HANDLE) -> u64 {
    let mut buf: Vec<usize> = vec![0; 4096];
    unsafe {
        loop {
            let bytes = (buf.len() * size_of::<usize>()) as u32;
            if QueryWorkingSet(h, buf.as_mut_ptr() as *mut c_void, bytes).is_ok() {
                break;
            }
            let need = buf[0] + 1024;
            if need < buf.len() {
                return 0;
            }
            buf = vec![0; need + 1];
        }
        let n = buf[0];
        // Flags: bit 8 = Shared
        let private = buf[1..=n].iter().filter(|b| *b & (1 << 8) == 0).count() as u64;
        private * 4096
    }
}

fn modules(h: HANDLE) -> Vec<String> {
    let mut mods = vec![HMODULE::default(); 1024];
    let mut need = 0u32;
    unsafe {
        if EnumProcessModules(h, mods.as_mut_ptr(), (mods.len() * size_of::<HMODULE>()) as u32, &mut need).is_err() {
            return Vec::new();
        }
        let n = (need as usize / size_of::<HMODULE>()).min(mods.len());
        let mut v: Vec<String> = mods[..n]
            .iter()
            .map(|m| {
                let mut name = [0u16; 260];
                let k = GetModuleBaseNameW(h, Some(*m), &mut name) as usize;
                String::from_utf16_lossy(&name[..k]).to_lowercase()
            })
            .collect();
        v.sort();
        v
    }
}

/// 画面の rect の範囲の画素（BGRA、上から下）
fn capture(rect: RECT) -> Vec<u32> {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    let mut px = vec![0u32; (w * h) as usize];
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let _ = BitBlt(mem, 0, 0, w, h, Some(screen), rect.left, rect.top, SRCCOPY | CAPTUREBLT);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // 上から下
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
    px
}

fn light(p: u32) -> bool {
    let (b, g, r) = (p & 0xFF, (p >> 8) & 0xFF, (p >> 16) & 0xFF);
    (r * 3 + g * 6 + b) / 10 > 170
}

/// 候補一覧の枠：キャレットの x の左右 20 px の列で、明るい画素が 9 割を超える最初の行（スクリーン座標の上端）と、
/// その 8 px 下の行で明るい画素が続く左右の端
fn find_box(strip: &RECT, px: &[u32], caret_x: i32) -> Option<(i32, i32, i32)> {
    let w = strip.right - strip.left;
    let h = strip.bottom - strip.top;
    let (c0, c1) = ((caret_x - 20 - strip.left).max(0), (caret_x + 20 - strip.left).min(w));
    if c1 <= c0 {
        return None;
    }
    let at = |x: i32, y: i32| px[(y * w + x) as usize];
    let row = (0..h).find(|&y| (c0..c1).filter(|&x| light(at(x, y))).count() * 10 >= (c1 - c0) as usize * 9)?;
    let y = (row + 8).min(h - 1);
    let mid = (c0 + c1) / 2;
    let mut l = mid;
    while l > 0 && light(at(l - 1, y)) {
        l -= 1;
    }
    let mut r = mid;
    while r + 1 < w && light(at(r + 1, y)) {
        r += 1;
    }
    Some((strip.top + row, strip.left + l, strip.left + r + 1))
}

/// 画面の rect の範囲を 24 bit BMP で保存する
fn screenshot(rect: RECT, path: &Path) {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let _ = BitBlt(mem, 0, 0, w, h, Some(screen), rect.left, rect.top, SRCCOPY | CAPTUREBLT);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: h, // 下から上（BMP の既定）
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let stride = ((w * 3 + 3) & !3) as usize;
        let mut px = vec![0u8; stride * h as usize];
        GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        let mut f = Vec::with_capacity(54 + px.len());
        f.extend_from_slice(b"BM");
        f.extend_from_slice(&((54 + px.len()) as u32).to_le_bytes());
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&54u32.to_le_bytes());
        f.extend_from_slice(&40u32.to_le_bytes());
        f.extend_from_slice(&w.to_le_bytes());
        f.extend_from_slice(&h.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&24u16.to_le_bytes());
        f.extend_from_slice(&[0; 24]);
        f.extend_from_slice(&px);
        let _ = std::fs::write(path, f);
    }
}

struct Probe(Child);
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn ensure_foreground(hwnd: HWND) {
    unsafe {
        if GetForegroundWindow() != hwnd {
            let _ = SetForegroundWindow(hwnd);
            sleep(Duration::from_millis(200));
        }
        if GetForegroundWindow() != hwnd {
            panic!("probe のウィンドウが最前面ではない（測定中は他のウィンドウを操作しないこと）");
        }
    }
}

fn mb(b: u64) -> f64 {
    b as f64 / 1024.0 / 1024.0
}

fn main() {
    let mut cycles = 10usize;
    let mut out: Option<String> = None;
    let mut shots: Option<PathBuf> = None;
    let mut extra = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--cycles" => cycles = args.next().and_then(|v| v.parse().ok()).unwrap_or(cycles),
            "--out" => out = args.next(),
            "--shots" => shots = args.next().map(PathBuf::from),
            "--probe-args" => extra = args.next().unwrap_or_default(),
            _ => {
                eprintln!("usage: ime [--cycles N] [--out path] [--shots dir] [--probe-args \"...\"]");
                std::process::exit(2);
            }
        }
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if let Some(d) = &shots {
        std::fs::create_dir_all(d).unwrap();
    }
    let exe_dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let tmp: PathBuf = std::env::temp_dir().join(format!("phase0-ime-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let report = tmp.join("report.json");
    let input_log = tmp.join("input.json");

    let mut cmd = Command::new(exe_dir.join("phase0-probe.exe"));
    cmd.args(["--render", "dwrite-gdi", "--content", "code", "--show", "prerender+notransition", "--ime", "--report"])
        .arg(&report)
        .arg("--input-log")
        .arg(&input_log);
    cmd.args(extra.split_whitespace());
    let mut probe = Probe(cmd.spawn().expect("probe を起動できない"));
    let pid = probe.0.id();

    let start = Instant::now();
    let rep = loop {
        if let Ok(s) = std::fs::read_to_string(&report) {
            break s;
        }
        if start.elapsed() > Duration::from_secs(10) {
            panic!("probe の report が書かれない");
        }
        sleep(Duration::from_millis(20));
    };
    let hwnd = HWND(json_num(&rep, "hwnd").expect("hwnd") as isize as *mut c_void);
    let (cw, ch) = json_pair(&rep, "client_px").expect("client_px");
    let (_, row1) = json_pair(&rep, "caret_row_px").expect("caret_row_px");

    unsafe {
        ensure_foreground(hwnd);
        let mut corner = POINT { x: cw as i32 - 4, y: ch as i32 - 4 };
        let _ = ClientToScreen(hwnd, &mut corner);
        let _ = SetCursorPos(corner.x, corner.y);
    }
    let hproc = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) }.expect("OpenProcess");
    sleep(Duration::from_millis(1000));
    let mem_before = private_ws(hproc);
    let mods_before = modules(hproc);

    let opened = unsafe { SendMessageW(hwnd, WM_APP_IME_OPEN, None, None) }.0 != 0;
    sleep(Duration::from_millis(500));
    let mem_opened = private_ws(hproc);

    let mut win_rect = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut win_rect);
    }
    let shot = |c: usize, name: &str| {
        if let (0, Some(d)) = (c, &shots) {
            screenshot(win_rect, &d.join(format!("{name}.bmp")));
        }
    };
    // 候補一覧を調べる帯：キャレット行の下端の 4 px 上から 60 px 下まで、クライアントの幅（スクリーン座標）
    let strip = unsafe {
        let mut a = POINT { x: 0, y: row1 as i32 - 4 };
        let mut b = POINT { x: cw as i32, y: row1 as i32 + 60 };
        let _ = ClientToScreen(hwnd, &mut a);
        let _ = ClientToScreen(hwnd, &mut b);
        RECT {
            left: a.x,
            top: a.y,
            right: b.x,
            bottom: b.y,
        }
    };
    // 各サイクルの、候補一覧を調べた時刻と、帯の画素
    let mut candidates: Vec<(i64, Vec<u32>)> = Vec::new();
    let mut seed: u32 = 12345;
    let mut jitter = || {
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        Duration::from_millis(35 + (seed >> 16) as u64 % 21)
    };
    for c in 0..cycles {
        ensure_foreground(hwnd);
        for ch in "NIHONGO".chars() {
            key(VIRTUAL_KEY(ch as u16));
            sleep(jitter());
        }
        sleep(Duration::from_millis(300));
        shot(c, "1-composing");
        key(VK_SPACE);
        sleep(Duration::from_millis(400));
        shot(c, "2-converted");
        key(VK_SPACE);
        sleep(Duration::from_millis(600));
        shot(c, "3-candidates");
        let t = qpc();
        candidates.push((t, capture(strip)));
        key(VK_1);
        sleep(Duration::from_millis(300));
        key(VK_RETURN);
        sleep(Duration::from_millis(400));
        shot(c, "4-committed");
        for _ in 0..3 {
            key(VK_BACK);
            sleep(Duration::from_millis(40));
        }
        sleep(Duration::from_millis(200));
    }
    let mem_after = private_ws(hproc);
    let mods_after = modules(hproc);
    sleep(Duration::from_millis(3000));
    let mem_idle = private_ws(hproc);

    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    let start = Instant::now();
    while probe.0.try_wait().ok().flatten().is_none() && start.elapsed() < Duration::from_secs(5) {
        sleep(Duration::from_millis(50));
    }
    let log = std::fs::read_to_string(&input_log).expect("probe の input log が無い");

    // ---- 判定 ----
    let freq = json_num(&log, "qpc_freq").unwrap_or(1) as f64;
    let events = json_objects(&log, "ime_events");
    let kind = |e: &str| json_string(e, "k").unwrap_or_default();
    let commits: Vec<String> = events.iter().filter(|e| kind(e) == "commit").filter_map(|e| json_string(e, "s")).collect();
    let printable_chars = events
        .iter()
        .filter(|e| kind(e) == "char")
        .filter(|e| json_num(e, "c").is_some_and(|c| c >= 0x20))
        .count();
    let comps = events.iter().filter(|e| kind(e) == "comp").count();
    let queries = events.iter().filter(|e| kind(e) == "query").count();
    let caret_line = json_string(&log, "caret_line").unwrap_or_default();
    let commit_ok = commits.len() == cycles && commits.iter().all(|s| s == "日本語");
    let line_ok = !caret_line.contains(['日', '本', '語']);

    // 候補一覧の位置：調べた時刻の直前の pos（キャレットの位置、スクリーン座標）と比べる
    let pos_at = |t: i64| {
        let e = events
            .iter()
            .rev()
            .find(|e| kind(e) == "pos" && json_num(e, "t").is_some_and(|et| et <= t))
            .copied()
            .unwrap_or("");
        (
            json_num(e, "x").unwrap_or(0) as i32,
            json_num(e, "top").unwrap_or(0) as i32,
            json_num(e, "bottom").unwrap_or(0) as i32,
        )
    };
    let (mut px, mut ptop, mut pbottom) = (0, 0, 0);
    let mut cand_lines = Vec::new();
    let mut cand_ok = 0;
    for (i, (t, pixels)) in candidates.iter().enumerate() {
        (px, ptop, pbottom) = pos_at(*t);
        match find_box(&strip, pixels, px) {
            Some((top, left, right)) => {
                let dy = top - pbottom;
                let below = (-4..=40).contains(&dy) && left <= px && right >= px;
                cand_ok += below as usize;
                cand_lines.push(format!(
                    "{{\"cycle\":{i},\"box\":[{left},{top},{right}],\"caret\":[{px},{ptop},{pbottom}],\"dy_from_row_bottom\":{dy},\"below_caret\":{below}}}"
                ));
            }
            None => cand_lines.push(format!("{{\"cycle\":{i},\"box\":null,\"caret\":[{px},{ptop},{pbottom}]}}")),
        }
    }

    let lat: Vec<f64> = json_pairs(&log, "ime_samples").iter().map(|(a, b)| (b - a) as f64 * 1000.0 / freq).collect();
    let new_mods: Vec<&String> = mods_after.iter().filter(|m| !mods_before.contains(m)).collect();

    println!("IME open (WM_APP_IME_OPEN)    : {opened}");
    println!("commits                       : {} / {cycles}  {:?}", commits.len(), commits.iter().take(3).collect::<Vec<_>>());
    println!("commit text = 日本語           : {commit_ok}");
    println!("double input (WM_CHAR >=0x20) : {printable_chars}");
    println!("no 日本語 left after BS x3    : {line_ok}");
    println!("composition updates           : {comps}  (IMR_QUERYCHARPOSITION: {queries})");
    println!("candidate window below caret  : {cand_ok} / {cycles}  (caret x={px}, row {ptop}..{pbottom})");
    for l in cand_lines.iter().take(3) {
        println!("  {l}");
    }
    println!(
        "WM_IME_COMPOSITION -> BitBlt  : p50 {:.2}  p95 {:.2}  max {:.2} ms  (n={})",
        percentile(&lat, 50.0),
        percentile(&lat, 95.0),
        percentile(&lat, 100.0),
        lat.len()
    );
    println!(
        "private WS (MB)               : before {:.2}  opened {:.2}  after {:.2}  idle+3s {:.2}",
        mb(mem_before),
        mb(mem_opened),
        mb(mem_after),
        mb(mem_idle)
    );
    println!("modules loaded by IME use     : {}", new_mods.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));

    if let Some(path) = out {
        let q = |v: &[&String]| v.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(",");
        let json = format!(
            concat!(
                "{{\"cycles\":{},\"ime_open\":{},\"commits\":{},\"commit_ok\":{},\"double_input_chars\":{},\"line_ok\":{},",
                "\"composition_updates\":{},\"char_position_queries\":{},\"candidate_below_caret\":{},",
                "\"caret\":{{\"x\":{},\"top\":{},\"bottom\":{}}},\"candidates\":[{}],",
                "\"latency_ms\":{{\"p50\":{:.3},\"p95\":{:.3},\"max\":{:.3},\"n\":{}}},",
                "\"pws_bytes\":{{\"before\":{},\"opened\":{},\"after\":{},\"idle\":{}}},",
                "\"modules_before\":{},\"new_modules\":[{}]}}\n"
            ),
            cycles,
            opened,
            commits.len(),
            commit_ok,
            printable_chars,
            line_ok,
            comps,
            queries,
            cand_ok,
            px,
            ptop,
            pbottom,
            cand_lines.join(","),
            percentile(&lat, 50.0),
            percentile(&lat, 95.0),
            percentile(&lat, 100.0),
            lat.len(),
            mem_before,
            mem_opened,
            mem_after,
            mem_idle,
            mods_before.len(),
            q(&new_mods),
        );
        std::fs::write(&path, json).unwrap();
        println!("out: {path}");
    }
    unsafe {
        let _ = CloseHandle(hproc);
    }
}
