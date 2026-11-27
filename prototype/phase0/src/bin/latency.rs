//! 入力遅延の測定（NFR-005、TBD-002。詳細設計 M-037 の仮置き M-05 の方法）。製品コードではない。
//!
//! 1. phase0-probe を dwrite-gdi・キー入力ありで起動し、最前面になったことを確かめる
//! 2. Desktop Duplication でキャレット行の領域を監視する
//! 3. QPC の時刻 t0 → SendInput（'a' と Backspace を交互）→ 監視領域の画素が変わった最初のフレームの
//!    LastPresentTime を t1 とし、t1 − t0 を 1 標本とする
//! 4. プローブが記録した「WM_CHAR の受信」「転送の完了」の時刻で内訳を出す
//!
//! 引数: latency.exe [--samples N] [--out <path>] [--probe-args "<追加の引数>"]
//! 測定中はマウス・キーボードに触らないこと（入力は最前面のウィンドウに送られる）。

use std::ffi::c_void;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{Interface, Result};

fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

fn qpc_freq() -> i64 {
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    f
}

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

struct Dup {
    ctx: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    /// 出力（モニター）内の監視領域
    region: D3D11_BOX,
}

impl Dup {
    fn new(screen: RECT) -> Result<Dup> {
        unsafe {
            let mut device = None;
            let mut ctx = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )?;
            let device: ID3D11Device = device.unwrap();
            let ctx = ctx.unwrap();
            let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
            // 監視領域の左上を含む出力を探す
            let mut i = 0;
            let (output, desc) = loop {
                let o = adapter.EnumOutputs(i)?;
                let d = o.GetDesc()?;
                let r = d.DesktopCoordinates;
                if screen.left >= r.left && screen.left < r.right && screen.top >= r.top && screen.top < r.bottom {
                    break (o, d);
                }
                i += 1;
            };
            let dup = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
            let o = desc.DesktopCoordinates;
            let region = D3D11_BOX {
                left: (screen.left - o.left) as u32,
                top: (screen.top - o.top) as u32,
                front: 0,
                right: (screen.right.min(o.right) - o.left) as u32,
                bottom: (screen.bottom.min(o.bottom) - o.top) as u32,
                back: 1,
            };
            let tdesc = D3D11_TEXTURE2D_DESC {
                Width: region.right - region.left,
                Height: region.bottom - region.top,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging = None;
            device.CreateTexture2D(&tdesc, None, Some(&mut staging))?;
            Ok(Dup {
                ctx,
                dup,
                staging: staging.unwrap(),
                region,
            })
        }
    }

    /// 次のフレームを待つ。画像が更新されたフレームなら (LastPresentTime, 監視領域の画素) を返す。
    /// タイムアウトは Ok(None)、画像の更新が無い（マウスだけ等）フレームは Ok(Some((0, 空)))
    fn next(&self, timeout_ms: u32) -> Result<Option<(i64, Vec<u8>)>> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match self.dup.AcquireNextFrame(timeout_ms, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) => return Err(e),
            }
            let out = if info.LastPresentTime != 0 {
                let tex: ID3D11Texture2D = res.unwrap().cast()?;
                self.ctx
                    .CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &tex, 0, Some(&self.region));
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                let w = (self.region.right - self.region.left) as usize * 4;
                let h = (self.region.bottom - self.region.top) as usize;
                let mut px = Vec::with_capacity(w * h);
                for y in 0..h {
                    let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w);
                    px.extend_from_slice(row);
                }
                self.ctx.Unmap(&self.staging, 0);
                (info.LastPresentTime, px)
            } else {
                (0, Vec::new())
            };
            self.dup.ReleaseFrame()?;
            Ok(Some(out))
        }
    }

    /// 溜まっているフレームを捨て、最新の画素を返す
    fn drain(&self, prev: &mut Vec<u8>) -> Result<()> {
        while let Some((lp, px)) = self.next(0)? {
            if lp != 0 {
                *prev = px;
            }
        }
        Ok(())
    }
}

fn key_inputs(backspace: bool) -> [INPUT; 2] {
    let ki = |flags: KEYBD_EVENT_FLAGS| {
        let mut k = KEYBDINPUT {
            dwFlags: flags,
            ..Default::default()
        };
        if backspace {
            k.wVk = VK_BACK;
        } else {
            k.wScan = 'a' as u16;
            k.dwFlags |= KEYEVENTF_UNICODE;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: k },
        }
    };
    [ki(KEYBD_EVENT_FLAGS(0)), ki(KEYEVENTF_KEYUP)]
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

fn stats(name: &str, xs: &[f64]) -> String {
    format!(
        "{name:<22} p50 {:6.2}  p95 {:6.2}  max {:6.2}  (n={})",
        percentile(xs, 50.0),
        percentile(xs, 95.0),
        percentile(xs, 100.0),
        xs.len()
    )
}

struct Probe(Child);
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn main() -> Result<()> {
    let mut samples = 100usize;
    let mut out: Option<String> = None;
    let mut extra = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--samples" => samples = args.next().and_then(|v| v.parse().ok()).unwrap_or(samples),
            "--out" => out = args.next(),
            "--probe-args" => extra = args.next().unwrap_or_default(),
            _ => {
                eprintln!("usage: latency [--samples N] [--out path] [--probe-args \"...\"]");
                std::process::exit(2);
            }
        }
    }
    let exe_dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let probe_exe = exe_dir.join("phase0-probe.exe");
    let tmp: PathBuf = std::env::temp_dir().join(format!("phase0-latency-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let report = tmp.join("report.json");
    let input_log = tmp.join("input.json");

    let mut cmd = Command::new(&probe_exe);
    cmd.args(["--render", "dwrite-gdi", "--content", "code", "--show", "prerender+notransition", "--report"])
        .arg(&report)
        .arg("--input-log")
        .arg(&input_log);
    cmd.args(extra.split_whitespace());
    let mut probe = Probe(cmd.spawn().expect("probe を起動できない"));

    // 最初の表示を待つ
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
    let (row0, row1) = json_pair(&rep, "caret_row_px").expect("caret_row_px");
    let (cw, ch) = json_pair(&rep, "client_px").expect("client_px");
    sleep(Duration::from_millis(500));

    unsafe {
        if GetForegroundWindow() != hwnd {
            let _ = SetForegroundWindow(hwnd);
            sleep(Duration::from_millis(200));
        }
        if GetForegroundWindow() != hwnd {
            panic!("probe のウィンドウを最前面にできない（測定中は他のウィンドウを操作しないこと）");
        }
        // マウスカーソルを監視領域の外（クライアントの右下）へ
        let mut corner = POINT { x: cw as i32 - 4, y: ch as i32 - 4 };
        let _ = ClientToScreen(hwnd, &mut corner);
        let _ = SetCursorPos(corner.x, corner.y);
        let mut tl = POINT { x: 0, y: row0 as i32 };
        let _ = ClientToScreen(hwnd, &mut tl);
        let screen = RECT {
            left: tl.x,
            top: tl.y,
            right: tl.x + cw as i32,
            bottom: tl.y + (row1 - row0) as i32,
        };

        let dup = Dup::new(screen)?;
        let mut prev = Vec::new();
        // 最初のフレーム（全画面）で基準の画素を得る
        while prev.is_empty() {
            match dup.next(1000)? {
                Some((lp, px)) if lp != 0 => prev = px,
                Some(_) => {}
                None => panic!("Desktop Duplication のフレームが来ない"),
            }
        }
        let freq = qpc_freq() as f64;
        let mut totals = Vec::new();
        let mut t0s = Vec::new();
        let mut t1s = Vec::new();
        let mut misses = 0;
        let mut seed: u32 = 12345;
        for k in 0..samples {
            dup.drain(&mut prev)?;
            // フレームの位相と揃わないよう 20〜36 ms の間でずらす
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            sleep(Duration::from_millis(20 + (seed >> 16) as u64 % 17));
            dup.drain(&mut prev)?;
            if GetForegroundWindow() != hwnd {
                panic!("測定中に最前面のウィンドウが変わった");
            }
            let inputs = key_inputs(k % 2 == 1);
            let t0 = qpc();
            SendInput(&inputs, size_of::<INPUT>() as i32);
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut t1 = None;
            while Instant::now() < deadline {
                match dup.next(100)? {
                    Some((lp, px)) if lp != 0 && px != prev => {
                        prev = px;
                        t1 = Some(lp);
                        break;
                    }
                    Some((lp, px)) if lp != 0 => prev = px,
                    _ => {}
                }
            }
            match t1 {
                Some(t1) => {
                    totals.push((t1 - t0) as f64 * 1000.0 / freq);
                    t0s.push(t0);
                    t1s.push(t1);
                }
                None => {
                    misses += 1;
                    t0s.push(t0);
                    t1s.push(0);
                }
            }
        }
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        let _ = probe.0.wait();

        // 内訳（プローブ側の記録と順番で対応付ける）
        let log = std::fs::read_to_string(&input_log).unwrap_or_default();
        let mut app_in = Vec::new();
        let mut app_proc = Vec::new();
        let mut to_present = Vec::new();
        if let Some(i) = log.find("\"samples\":[") {
            let body = &log[i + 11..];
            let pairs: Vec<(i64, i64)> = body
                .split('[')
                .filter_map(|p| {
                    let p = p.split(']').next()?;
                    let (a, b) = p.split_once(',')?;
                    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
                })
                .collect();
            if pairs.len() == t0s.len() {
                for (k, (c, p)) in pairs.iter().enumerate() {
                    if t1s[k] == 0 {
                        continue;
                    }
                    app_in.push((c - t0s[k]) as f64 * 1000.0 / freq);
                    app_proc.push((p - c) as f64 * 1000.0 / freq);
                    to_present.push((t1s[k] - p) as f64 * 1000.0 / freq);
                }
            } else {
                eprintln!("warning: probe の記録数 {} と標本数 {} が合わない", pairs.len(), t0s.len());
            }
        }
        let mut hz = windows::Win32::Graphics::Gdi::DEVMODEW {
            dmSize: size_of::<windows::Win32::Graphics::Gdi::DEVMODEW>() as u16,
            ..Default::default()
        };
        let _ = windows::Win32::Graphics::Gdi::EnumDisplaySettingsW(
            None,
            windows::Win32::Graphics::Gdi::ENUM_CURRENT_SETTINGS,
            &mut hz,
        );
        let lines = [
            format!("input latency (SendInput -> LastPresentTime), refresh {} Hz, samples {}, missed {}", hz.dmDisplayFrequency, samples, misses),
            stats("total [ms]", &totals),
            stats("  SendInput->WM_CHAR", &app_in),
            stats("  WM_CHAR->BitBlt done", &app_proc),
            stats("  BitBlt->present", &to_present),
            format!("NFR-005 (p95 <= 16.7 ms): {}", if percentile(&totals, 95.0) <= 16.7 { "PASS" } else { "FAIL" }),
        ];
        for l in &lines {
            println!("{l}");
        }
        if let Some(path) = out {
            let j = format!(
                "{{\"kind\":\"latency\",\"refresh_hz\":{},\"samples\":{},\"missed\":{},\"probe_args\":\"{}\",\"total_ms\":{:?},\"input_ms\":{:?},\"app_ms\":{:?},\"present_ms\":{:?}}}\n",
                hz.dmDisplayFrequency, samples, misses, extra.replace('"', "'"), totals, app_in, app_proc, to_present
            );
            let _ = std::fs::write(&path, j);
            println!("records : {path}");
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}
