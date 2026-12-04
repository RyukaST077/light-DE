//! `ulide-perf latency [--samples 100] [--lines 1000] [--exe <path>]`（contracts/perf-cli.md §2、M-037 の M-05）。
//! `prototype/phase0/src/bin/latency.rs` の移植：Desktop Duplication でキャレット行の領域を監視し、
//! 'a' と BackSpace を交互に送って、変化した最初のフレームの `LastPresentTime`（t1）を得る。IDE の入力ログ
//! （`ULIDE_PERF_INPUT_LOG`）の受信・描画の転送完了の時刻と順番で対応付けて内訳を出す。
//!
//! 測定中はマウス・キーボードに触らないこと（入力は最前面のウィンドウに送られる）。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows_core::{Interface, Result as WinResult};

use crate::e2e_edit::EGeo;
use crate::input;
use crate::layout::Panels;
use crate::paintprof::{Warm, Warmer};
use crate::probe::ProbeWindow;
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_num, percentile};

/// 合否の基準（ASM-082、ASM-067）：入力の受信 → 転送完了の p95（ms）
pub const BUDGET_MS: f64 = 16.7;
/// タブの切り替え（Ctrl+Tab）の p95 の上限（ms）：60 Hz の 2 フレーム。単位 #4 の SC-002 の代替の基準
/// （PO 判断 2026-11-30：同じ条件の PageDown の p95 以下が 3 回とも未達のときの基準）
pub const TAB_SWITCH_BUDGET_MS: f64 = 33.3;
/// 標本 1 回の待ち時間の上限（これを超えると失敗 1 回）
const SAMPLE_TIMEOUT: Duration = Duration::from_millis(1000);

// ---------------------------------------------------------------------------------------------
// Desktop Duplication（phase0 `latency.rs` の `Dup` の移植）

struct Dup {
    ctx: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    /// 出力（モニター）内の監視領域
    region: D3D11_BOX,
}

impl Dup {
    fn new(screen: RECT) -> WinResult<Dup> {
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
            let device: ID3D11Device = device.ok_or_else(windows_core::Error::empty)?;
            let ctx = ctx.ok_or_else(windows_core::Error::empty)?;
            let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
            // 監視領域の左上を含む出力を探す
            let mut i = 0;
            let (output, desc) = loop {
                let o = adapter.EnumOutputs(i)?;
                let d = o.GetDesc()?;
                let r = d.DesktopCoordinates;
                if screen.left >= r.left
                    && screen.left < r.right
                    && screen.top >= r.top
                    && screen.top < r.bottom
                {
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
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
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
                staging: staging.ok_or_else(windows_core::Error::empty)?,
                region,
            })
        }
    }

    /// 次のフレームを待つ。画像が更新されたフレームなら (LastPresentTime, 監視領域の画素) を返す。
    /// タイムアウトは Ok(None)、画像の更新が無い（マウスだけ等）フレームは Ok(Some((0, 空)))
    fn next(&self, timeout_ms: u32) -> WinResult<Option<(i64, Vec<u8>)>> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match self.dup.AcquireNextFrame(timeout_ms, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) => return Err(e),
            }
            let out = if info.LastPresentTime != 0 {
                let tex: ID3D11Texture2D = res.ok_or_else(windows_core::Error::empty)?.cast()?;
                self.ctx.CopySubresourceRegion(
                    &self.staging,
                    0,
                    0,
                    0,
                    0,
                    &tex,
                    0,
                    Some(&self.region),
                );
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx
                    .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                let w = (self.region.right - self.region.left) as usize * 4;
                let h = (self.region.bottom - self.region.top) as usize;
                let mut px = Vec::with_capacity(w * h);
                for y in 0..h {
                    let row = std::slice::from_raw_parts(
                        (m.pData as *const u8).add(y * m.RowPitch as usize),
                        w,
                    );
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

    /// 溜まっているフレームを捨て、最新の画素を `prev` に入れる
    fn drain(&self, prev: &mut Vec<u8>) -> WinResult<()> {
        while let Some((lp, px)) = self.next(0)? {
            if lp != 0 {
                *prev = px;
            }
        }
        Ok(())
    }

    /// 次のフレームを待ち、画像の更新の矩形（dirty rect）が監視領域の内側にあったか。タイムアウトは Ok(None)
    fn next_dirty(&self, timeout_ms: u32) -> WinResult<Option<bool>> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match self.dup.AcquireNextFrame(timeout_ms, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) => return Err(e),
            }
            let mut hit = false;
            if info.LastPresentTime != 0 && info.TotalMetadataBufferSize > 0 {
                let unit = size_of::<RECT>();
                let mut buf =
                    vec![RECT::default(); info.TotalMetadataBufferSize as usize / unit + 1];
                let mut need = 0u32;
                if self
                    .dup
                    .GetFrameDirtyRects((buf.len() * unit) as u32, buf.as_mut_ptr(), &mut need)
                    .is_ok()
                {
                    let n = (need as usize / unit).min(buf.len());
                    let r = &self.region;
                    // 監視領域の内側に収まる更新だけを数える（外にはみ出す矩形は、IDE の上に重なった別のウィンドウの
                    // 更新：IDE のクライアント領域の再描画は必ず領域の内側に収まる）
                    hit = buf[..n].iter().any(|d| {
                        d.left >= r.left as i32 - 1
                            && d.right <= r.right as i32 + 1
                            && d.top >= r.top as i32 - 1
                            && d.bottom <= r.bottom as i32 + 1
                    });
                }
            }
            self.dup.ReleaseFrame()?;
            Ok(Some(hit))
        }
    }
}

/// `dur` の間、画面の矩形 `screen`（画面座標）の内側に収まる画像の更新（Desktop Duplication の dirty rect を持つフレーム）の数。
/// 何も描かないアイドルの IDE では 0（`WM_PAINT` の回数の代わり：E79。ウィンドウの外の更新は数えない）
pub fn count_updates(screen: RECT, dur: Duration) -> std::result::Result<usize, String> {
    let err = |e: windows_core::Error| format!("Desktop Duplication: {e}");
    let dup = Dup::new(screen).map_err(err)?;
    // 作った直後に届く最初のフレームなど、溜まっているものを捨てる
    let settle = Instant::now() + Duration::from_millis(500);
    while Instant::now() < settle {
        if dup.next_dirty(100).map_err(err)?.is_none() {
            break;
        }
    }
    let end = Instant::now() + dur;
    let mut n = 0;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let wait = left.as_millis().clamp(1, 500) as u32;
        if dup.next_dirty(wait).map_err(err)? == Some(true) {
            n += 1;
        }
    }
    Ok(n)
}

/// 最初の標本の直前に呼ぶ処理（`paintprof --warm`）
pub type BeforeSamples<'a> = Box<dyn FnMut(&Ide) + 'a>;

/// 標本を送る条件（`paintprof` から既定値以外で呼ぶ。既定値＝既存の `latency` と同じ動作）
pub struct SampleOpts<'a> {
    /// 入力の間隔の基準（ms）。None なら 200（0〜16 ms の揺らぎを足す）
    pub gap_ms: Option<u64>,
    /// false なら Desktop Duplication を作らず、入力ごとに 120 ms 待つ（`--no-dup`）
    pub dup: bool,
    /// 準備が済み、最初の標本を送る直前に 1 回呼ぶ
    pub before_samples: Option<BeforeSamples<'a>>,
    /// 内容とカーソルの準備の後・監視領域を決める前に 1 回呼ぶ（呼んだ後にカーソルの位置を取り直す）
    pub setup: Option<BeforeSamples<'a>>,
}

/// 既定の `SampleOpts` に `--warm` の準備（最初の標本の直前に CPU の固定・空回しを始める）を足す
fn warm_opts(warmer: &mut Warmer) -> SampleOpts<'_> {
    SampleOpts {
        before_samples: Some(Box::new(move |i: &Ide| warmer.before(i.process_handle()))),
        ..SampleOpts::default()
    }
}

impl Default for SampleOpts<'_> {
    fn default() -> Self {
        SampleOpts {
            gap_ms: None,
            dup: true,
            before_samples: None,
            setup: None,
        }
    }
}

impl SampleOpts<'_> {
    /// 入力の間隔：基準 ＋ 0〜16 ms の揺らぎ（フレームの位相と揃わないようにする）
    fn gap(&self, seed: &mut u32) -> Duration {
        Duration::from_millis(self.gap_ms.unwrap_or(200) + u64::from(next_rand(seed) % 17))
    }

    fn before(&mut self, ide: &Ide) {
        if let Some(f) = self.before_samples.as_mut() {
            f(ide);
        }
    }
}

/// 標本を送り終えた結果（IDE は開いたまま。入力ログは IDE の終了で書かれる）
pub struct Sampled {
    pub sent: Vec<Sent>,
    /// 標本を送った間の QPC（入力ログの `recv` がこの範囲に入る）
    pub from: i64,
    pub to: i64,
    lines: usize,
    dpi: u32,
    win: ProbeWindow,
}

/// 画面の監視（Desktop Duplication）。`dup` が None なら監視せず、入力ごとに固定の時間だけ待つ
struct Watch {
    dup: Option<Dup>,
    prev: Vec<u8>,
}

impl Watch {
    fn new(screen: RECT, use_dup: bool) -> std::result::Result<Watch, String> {
        if !use_dup {
            return Ok(Watch {
                dup: None,
                prev: Vec::new(),
            });
        }
        let dup = Dup::new(screen).map_err(|e| format!("Desktop Duplication: {e}"))?;
        let mut prev = Vec::new();
        // 最初のフレーム（全画面）で基準の画素を得る
        while prev.is_empty() {
            match dup
                .next(1000)
                .map_err(|e| format!("Desktop Duplication: {e}"))?
            {
                Some((lp, px)) if lp != 0 => prev = px,
                Some(_) => {}
                None => return Err("no Desktop Duplication frame arrived".into()),
            }
        }
        Ok(Watch {
            dup: Some(dup),
            prev,
        })
    }

    /// 溜まっているフレームを捨てる
    fn drain(&mut self) -> std::result::Result<(), String> {
        match &self.dup {
            Some(d) => d
                .drain(&mut self.prev)
                .map_err(|e| format!("Desktop Duplication: {e}")),
            None => Ok(()),
        }
    }

    /// `send` で入力を送り、画像が変わった最初のフレームの `LastPresentTime` を待つ（監視なしなら 120 ms 待つだけ）
    fn send(&mut self, send: impl FnOnce()) -> std::result::Result<Sent, String> {
        let t0 = proc::qpc();
        send();
        let Some(dup) = &self.dup else {
            sleep(NO_DUP_WAIT);
            return Ok(Sent { t0, t1: None });
        };
        let err = |e: windows_core::Error| format!("Desktop Duplication: {e}");
        let deadline = Instant::now() + SAMPLE_TIMEOUT;
        let mut t1 = None;
        while Instant::now() < deadline {
            match dup.next(100).map_err(err)? {
                Some((lp, px)) if lp != 0 && px != self.prev => {
                    self.prev = px;
                    t1 = Some(lp);
                    break;
                }
                Some((lp, px)) if lp != 0 => self.prev = px,
                _ => {}
            }
        }
        Ok(Sent { t0, t1 })
    }
}

/// `--no-dup`：入力のあとに待つ時間（描き直しが終わるまでの余裕）
const NO_DUP_WAIT: Duration = Duration::from_millis(120);

/// PageDown（偶数番目）と PageUp（奇数番目）の押下・離し（`--page`）
fn page_inputs(up: bool) -> [INPUT; 2] {
    let ki = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: if up { VK_PRIOR } else { VK_NEXT },
                dwFlags: flags | KEYEVENTF_EXTENDEDKEY,
                ..Default::default()
            },
        },
    };
    [ki(KEYBD_EVENT_FLAGS(0)), ki(KEYEVENTF_KEYUP)]
}

/// 'a'（偶数番目）と BackSpace（奇数番目）の押下・離し
fn sample_inputs(backspace: bool) -> [INPUT; 2] {
    let ki = |flags: KEYBD_EVENT_FLAGS| {
        let mut k = KEYBDINPUT {
            dwFlags: flags,
            ..Default::default()
        };
        if backspace {
            k.wVk = VK_BACK;
        } else {
            k.wScan = u16::from(b'a');
            k.dwFlags |= KEYEVENTF_UNICODE;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: k },
        }
    };
    [ki(KEYBD_EVENT_FLAGS(0)), ki(KEYEVENTF_KEYUP)]
}

// ---------------------------------------------------------------------------------------------
// 入力ログの読み取りと集計（純粋関数）

/// `{"qpc_freq":F,"samples":[[recv,done],...]}`
pub fn parse_input_log(log: &str) -> Option<(i64, Vec<(i64, i64)>)> {
    let f = log.find("\"qpc_freq\":")? + "\"qpc_freq\":".len();
    let rest = &log[f..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == ' '))?;
    let freq: i64 = rest[..end].trim().parse().ok()?;
    let i = log.find("\"samples\":[")? + "\"samples\":[".len();
    let body = &log[i..];
    let pairs = body
        .split('[')
        .filter_map(|p| {
            let p = p.split(']').next()?;
            let (a, b) = p.split_once(',')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        })
        .collect();
    Some((freq.max(1), pairs))
}

/// 送った 1 回分：送る直前の QPC と、変化した最初のフレームの `LastPresentTime`（失敗なら None）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sent {
    pub t0: i64,
    pub t1: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stats {
    pub input_p50: f64,
    pub input_p95: f64,
    pub input_max: f64,
    pub e2e_p50: f64,
    pub e2e_p95: f64,
    pub send_to_recv_p95: f64,
    pub done_to_present_p95: f64,
}

/// ログの後ろから標本の数だけ取って順番に対応付けて集計する。ログが標本より少なければ None（数が合わない）
pub fn analyze(freq: i64, log: &[(i64, i64)], sent: &[Sent]) -> Option<Stats> {
    if sent.is_empty() || log.len() < sent.len() {
        return None;
    }
    let tail = &log[log.len() - sent.len()..];
    let ms = |a: i64, b: i64| (b - a) as f64 * 1000.0 / freq as f64;
    let input: Vec<f64> = tail.iter().map(|&(r, d)| ms(r, d)).collect();
    let (mut e2e, mut send, mut present) = (Vec::new(), Vec::new(), Vec::new());
    for (s, &(recv, done)) in sent.iter().zip(tail) {
        if let Some(t1) = s.t1 {
            e2e.push(ms(s.t0, t1));
            send.push(ms(s.t0, recv));
            present.push(ms(done, t1));
        }
    }
    let p = |v: &[f64], n| percentile(v, n).unwrap_or(f64::NAN);
    Some(Stats {
        input_p50: p(&input, 50),
        input_p95: p(&input, 95),
        input_max: p(&input, 100),
        e2e_p50: p(&e2e, 50),
        e2e_p95: p(&e2e, 95),
        send_to_recv_p95: p(&send, 95),
        done_to_present_p95: p(&present, 95),
    })
}

pub struct Report {
    /// `--page`：PageDown／PageUp の遅延（kind は `latency_page`）
    pub page: bool,
    /// `--file`：開いたファイルの名前（500 行目の行頭で `a` を打つ：単位 #6、contracts/perf-cli.md §3.1。出力の形が変わる）
    pub file: Option<String>,
    pub samples: usize,
    pub lines: usize,
    pub stats: Stats,
    pub failures: usize,
    pub refresh_hz: u32,
    pub dpi: u32,
}

impl Report {
    pub fn pass(&self) -> bool {
        self.stats.input_p95 <= BUDGET_MS
    }

    /// `latency --s2` の出力へ足す項目（単位 #15：`run` が時間系の指標を作る。既存の項目は変えない）
    pub fn s2_extra_json(&self) -> String {
        let s = &self.stats;
        format!(
            ",\"input_latency_ms\":{{\"p50\":{},\"p95\":{},\"max\":{}}},\"input_latency_e2e_ms\":{{\"p50\":{},\"p95\":{}}},\"failures\":{}",
            json_num(s.input_p50),
            json_num(s.input_p95),
            json_num(s.input_max),
            json_num(s.e2e_p50),
            json_num(s.e2e_p95),
            self.failures
        )
    }

    pub fn to_json(&self) -> String {
        let s = &self.stats;
        if let Some(file) = &self.file {
            return format!(
                "{{\"kind\":\"latency\",\"file\":{},\"samples\":{},\"p50_ms\":{},\"p95_ms\":{},\"budget_ms\":{},\"pass\":{}}}",
                crate::report::json_str(file),
                self.samples,
                json_num(s.input_p50),
                json_num(s.input_p95),
                BUDGET_MS,
                json_bool(self.pass()),
            );
        }
        format!(
            "{{\"kind\":\"{}\",\"samples\":{},\"lines\":{},\"input_latency_ms\":{{\"p50\":{},\"p95\":{},\"max\":{}}},\"input_latency_e2e_ms\":{{\"p50\":{},\"p95\":{}}},\"breakdown_ms\":{{\"send_to_recv_p95\":{},\"done_to_present_p95\":{}}},\"failures\":{},\"refresh_hz\":{},\"dpi\":{},\"budget_ms\":{},\"pass\":{}}}",
            if self.page { "latency_page" } else { "latency" },
            self.samples,
            self.lines,
            json_num(s.input_p50),
            json_num(s.input_p95),
            json_num(s.input_max),
            json_num(s.e2e_p50),
            json_num(s.e2e_p95),
            json_num(s.send_to_recv_p95),
            json_num(s.done_to_present_p95),
            self.failures,
            self.refresh_hz,
            self.dpi,
            BUDGET_MS,
            json_bool(self.pass()),
        )
    }
}

fn refresh_hz() -> u32 {
    let mut m = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    unsafe {
        let _ = EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut m);
    }
    m.dmDisplayFrequency
}

/// 内容の行（`fn f0001() { let x = 1; }` 形式。約 26 バイト）
pub fn content_line(i: usize) -> String {
    format!("fn f{i:04}() {{ let x = 1; }}")
}

/// 乱数（xorshift32）。間隔のジッターに使う
fn next_rand(seed: &mut u32) -> u32 {
    let mut x = *seed;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *seed = x;
    x
}

/// 内容を `lines` 行にして、入力の消化を待ちながら送る。1 回の送信は約 40 行ごとに IDE の `len` で消化を確かめる
/// （入力キューの上限 10,000 メッセージを越えて入力が落ちないように）
fn type_content(ide: &Ide, win: &ProbeWindow, lines: usize) -> std::result::Result<(), String> {
    const BLOCK_LINES: usize = 40;
    let mut typed_bytes = 0u64;
    let mut i = 1;
    while i <= lines {
        let end = (i + BLOCK_LINES - 1).min(lines);
        let mut block = String::new();
        for n in i..=end {
            block.push_str(&content_line(n));
            if n < lines {
                block.push('\n');
            }
        }
        typed_bytes += block.len() as u64;
        input::type_text(&block);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match win.probe(ide.hwnd, 0) {
                Some(p) if p.len == typed_bytes => break,
                Some(_) | None if Instant::now() < deadline => sleep(Duration::from_millis(20)),
                _ => {
                    return Err(format!(
                        "the IDE did not take the typed content (expected {typed_bytes} bytes)"
                    ));
                }
            }
        }
        i = end + 1;
    }
    Ok(())
}

/// `--file` の値を省略したときの準備ファイル（S2 相当の 1,000 行）
pub const DEFAULT_FILE: &str = "s2_1000.rs";

/// `--file <path>` の解決：準備ファイル（`s2_1000.rs` など）を作ったうえで、名前だけならデータフォルダのもの、
/// パスなら絶対パスにする。存在しなければ Err
pub fn resolve_file(f: &Path) -> std::result::Result<PathBuf, String> {
    let dir = crate::fixtures::ensure_syntax_files()?;
    let p = if f.components().count() == 1 && !f.exists() {
        dir.join(f)
    } else {
        std::path::absolute(f).unwrap_or_else(|_| f.to_path_buf())
    };
    if p.is_file() {
        Ok(p)
    } else {
        Err(format!("{}: no such file", p.display()))
    }
}

/// `--file` の 500 行目：行頭へ移動する（Ctrl+Home → ↓ × 499。`probe` の `line` で確かめる。キーが本文に届かなければ
/// F6 を 1 回押して打ち直す）
fn go_to_line_500(
    ide: &Ide,
    win: &ProbeWindow,
) -> std::result::Result<crate::probe::Probe, String> {
    use crate::dialog;
    for attempt in 0..2 {
        if attempt == 1 {
            input::tap(VK_F6);
        }
        input::key(VK_HOME, true, false);
        sleep(Duration::from_millis(100));
        input::repeat(VK_DOWN, 499);
        let (ok, last) = dialog::wait_probe(win, ide, 3000, |f| f.p.line == 500);
        if ok && let Some(f) = last {
            return Ok(f.p);
        }
    }
    Err("the caret did not reach line 500 (the file has fewer than 500 lines, or the keys did not reach the editor)".into())
}

/// 測定を実行する。測定できなければ Err（終了コード 2）。`file` があれば `ULIDE_PERF_OPEN` で開いた
/// 500 行目で測る（`lines` は使わない）
pub fn run(
    exe: &Path,
    samples: usize,
    lines: usize,
    page: bool,
    file: Option<&Path>,
    warm: Warm,
) -> std::result::Result<Report, String> {
    run_env(exe, samples, lines, page, file, &[], warm)
}

/// `run` に環境変数を足す（単位 #8 の `latency --s2`：`ULIDE_PERF_WORKSPACE`）
pub fn run_env(
    exe: &Path,
    samples: usize,
    lines: usize,
    page: bool,
    file: Option<&Path>,
    extra_env: &[(&str, &str)],
    warm: Warm,
) -> std::result::Result<Report, String> {
    let mut warmer = Warmer::new(warm)?;
    let log_path: PathBuf =
        std::env::temp_dir().join(format!("ulide-latency-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&log_path);
    let log_str = log_path.to_string_lossy().into_owned();
    let open_str = file.map(|f| f.to_string_lossy().into_owned());
    let mut env: Vec<(&str, &str)> = vec![(proc::INPUT_LOG_ENV, &log_str)];
    if let Some(o) = &open_str {
        env.push((crate::open::OPEN_ENV, o));
    }
    env.extend_from_slice(extra_env);
    let mut ide = proc::launch_with_env(exe, &env)?;
    let name = file.and_then(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()));
    let result = measure(
        &mut ide,
        samples,
        lines,
        page,
        name,
        &log_path,
        &mut warmer,
        None,
    );
    ide.close();
    let _ = std::fs::remove_file(&log_path);
    result
}

/// 文字入力の遅延（`run` と同じ）。`setup` は内容とカーソルの準備の後・監視領域を決める前に 1 回呼ぶ
/// （単位 #12 の TM10：ターミナルを開いてプロンプトで待たせ、フォーカスをエディタへ戻す）
pub fn run_before(
    exe: &Path,
    samples: usize,
    warm: Warm,
    extra_env: &[(&str, &str)],
    setup: BeforeSamples<'_>,
) -> std::result::Result<Report, String> {
    let mut warmer = Warmer::new(warm)?;
    let log_path: PathBuf =
        std::env::temp_dir().join(format!("ulide-latency-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&log_path);
    let log_str = log_path.to_string_lossy().into_owned();
    let mut env: Vec<(&str, &str)> = vec![(proc::INPUT_LOG_ENV, &log_str)];
    env.extend_from_slice(extra_env);
    let mut ide = proc::launch_with_env(exe, &env)?;
    let result = measure(
        &mut ide,
        samples,
        1000,
        false,
        None,
        &log_path,
        &mut warmer,
        Some(setup),
    );
    ide.close();
    let _ = std::fs::remove_file(&log_path);
    result
}

#[allow(clippy::too_many_arguments)]
fn measure(
    ide: &mut Ide,
    samples: usize,
    lines: usize,
    page: bool,
    file: Option<String>,
    log_path: &Path,
    warmer: &mut Warmer,
    setup: Option<BeforeSamples<'_>>,
) -> std::result::Result<Report, String> {
    let h = ide.process_handle();
    let r = {
        let mut opts = SampleOpts {
            setup,
            ..warm_opts(warmer)
        };
        sample_edit(ide, samples, lines, page, file.as_deref(), &mut opts)
    };
    warmer.after(h);
    let Sampled {
        sent,
        lines,
        dpi,
        win,
        ..
    } = r?;
    if let Some(e) = warmer.error.take() {
        return Err(e);
    }
    // 終了 → 入力ログ（WM_DESTROY で書かれる）。`--file` は開いた文書が未保存になっているので C-004 に Alt+N で答える
    let exited = if file.is_some() {
        crate::dialog::close_ide(ide, &win)
    } else {
        ide.close()
    };
    if !exited {
        eprintln!(
            "latency: the IDE did not exit within {} ms (terminated); the input log may be missing",
            proc::EXIT_TIMEOUT_MS
        );
    }
    let text = std::fs::read_to_string(log_path)
        .map_err(|e| format!("input log not written ({}): {e}", log_path.display()))?;
    let (freq, log) = parse_input_log(&text).ok_or("input log could not be parsed")?;
    let stats = analyze(freq, &log, &sent).ok_or_else(|| {
        format!(
            "input log has {} entries, fewer than the {} samples sent",
            log.len(),
            sent.len()
        )
    })?;
    Ok(Report {
        page,
        file,
        samples,
        lines,
        stats,
        failures: sent.iter().filter(|s| s.t1.is_none()).count(),
        refresh_hz: refresh_hz(),
        dpi,
    })
}

/// `latency --page`（`page` が false なら通常の文字入力）の準備と標本の送信。IDE は閉じない（`paintprof` の page）。
/// `file` があれば `ULIDE_PERF_OPEN` で開いた 500 行目で測る
pub fn sample_edit(
    ide: &mut Ide,
    samples: usize,
    lines: usize,
    page: bool,
    file: Option<&str>,
    opts: &mut SampleOpts,
) -> std::result::Result<Sampled, String> {
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !ProbeWindow::available(ide.hwnd) {
        return Err(
            "the IDE window has no ULIDE.EditorProbe property (EditorProbe not implemented?)"
                .into(),
        );
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    let (lines, p) = if let Some(name) = file {
        // `--file`：読み込みと最初の描画が終わるのを待ち、500 行目の行頭へ（Ctrl+Home → ↓ × 499）
        eprintln!("latency --file {name}: waiting for the file to open ...");
        ide.wait_opened(30_000)
            .ok_or(".opened did not arrive within 30 s (or the IDE exited)")?;
        let at = go_to_line_500(ide, &win)?;
        sleep(Duration::from_secs(2));
        let p = win.probe(ide.hwnd, 0).ok_or("EditorProbe did not answer")?;
        if p.line != 500 || p.col != 1 {
            return Err(format!(
                "the caret is at line {} col {} (want line 500 col 1; at {} before the wait)",
                p.line, p.col, at.line
            ));
        }
        (p.lines as usize, p)
    } else {
        eprintln!("latency: typing {lines} lines ...");
        if !win.ensure_editor_focus(ide.hwnd) {
            return Err("typed characters did not reach the editor".into());
        }
        type_content(ide, &win, lines)?;
        // 先頭へ → 500 行目の行末へ（↓ × 499 → End。PageDown は使わない）
        let target = lines.min(500);
        input::key(VK_HOME, true, false);
        sleep(Duration::from_millis(100));
        input::repeat(VK_DOWN, target - 1);
        input::key(VK_END, false, false);
        sleep(Duration::from_secs(2));
        let p = win.probe(ide.hwnd, 0).ok_or("EditorProbe did not answer")?;
        if p.lines != lines as u64 || p.line != target as u64 {
            return Err(format!(
                "content/cursor not as built: lines {} (want {lines}), cursor line {} (want {target})",
                p.lines, p.line
            ));
        }
        (lines, p)
    };
    let p = match opts.setup.as_mut() {
        Some(f) => {
            f(ide);
            win.probe(ide.hwnd, 0).ok_or("EditorProbe did not answer")?
        }
        None => p,
    };
    let info = crate::e2e::client_info(ide.hwnd).ok_or("client area unavailable")?;
    let g = EGeo::new(info, &p, &Panels::default());
    let row = p
        .line
        .checked_sub(p.top)
        .ok_or("the caret row is above the view")?;
    if row >= g.visible_rows() {
        return Err("the caret row is not visible".into());
    }
    // `--page`：画面全体が描き変わるので、上から 10 行分を監視する（`--tab-switch` と同じ領域）
    let (r0, r1) = if page {
        (0, g.visible_rows().min(10))
    } else {
        (row, row + 1)
    };
    let (x0, y0) = g.screen(p.text_left, g.row_top(r0));
    let (x1, y1) = g.screen(g.text_right(), g.row_top(r1));
    let screen = RECT {
        left: x0,
        top: y0,
        right: x1,
        bottom: y1,
    };
    // マウスカーソルを監視領域の外（クライアントの右下）へ
    let (mx, my) = g.screen(
        f64::from(g.w) / g.scale - 4.0,
        f64::from(g.h) / g.scale - 4.0,
    );
    input::mouse_move(mx, my);

    let mut watch = Watch::new(screen, opts.dup)?;
    opts.before(ide);
    eprintln!("latency: measuring {samples} samples (do not touch the keyboard or mouse) ...");
    let mut sent = Vec::with_capacity(samples);
    let mut seed = 0x9E37_79B9u32;
    let from = proc::qpc();
    for k in 0..samples {
        watch.drain()?;
        // 間隔：200 ms ＋ 0〜16 ms（フレームの位相と揃わないようにする）
        sleep(opts.gap(&mut seed));
        watch.drain()?;
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } != ide.hwnd {
            return Err("the foreground window changed during the measurement".into());
        }
        let inputs = if page {
            page_inputs(k % 2 == 1)
        } else {
            sample_inputs(k % 2 == 1)
        };
        sent.push(watch.send(|| unsafe {
            SendInput(&inputs, size_of::<INPUT>() as i32);
        })?);
    }
    Ok(Sampled {
        sent,
        from,
        to: proc::qpc(),
        lines,
        dpi: p.dpi,
        win,
    })
}

// ---------------------------------------------------------------------------------------------
// `--tab-switch`（contracts/perf-cli.md §3.1、SC-002、ASSUMPTION A-007）

pub struct TabSwitchReport {
    /// `--page --two-tabs`：同じ 2 つのタブで Ctrl+Tab の代わりに PageDown／PageUp を測った（kind は `latency_page_two_tabs`）
    pub page: bool,
    pub samples: usize,
    pub stats: Stats,
    pub failures: usize,
}

impl TabSwitchReport {
    pub fn pass(&self) -> bool {
        self.stats.input_p95 <= self.budget_ms() && self.failures == 0
    }

    /// Ctrl+Tab は [`TAB_SWITCH_BUDGET_MS`]、`--page --two-tabs` は [`BUDGET_MS`]（参考の値。比較用の測定）
    pub fn budget_ms(&self) -> f64 {
        if self.page {
            BUDGET_MS
        } else {
            TAB_SWITCH_BUDGET_MS
        }
    }

    pub fn to_json(&self) -> String {
        let s = &self.stats;
        format!(
            "{{\"kind\":\"{}\",\"samples\":{},\"input_latency_ms\":{{\"p50\":{},\"p95\":{},\"max\":{}}},\"input_latency_e2e_ms\":{{\"p50\":{},\"p95\":{}}},\"failures\":{},\"budget_ms\":{},\"pass\":{}}}",
            if self.page {
                "latency_page_two_tabs"
            } else {
                "latency_tab_switch"
            },
            self.samples,
            json_num(s.input_p50),
            json_num(s.input_p95),
            json_num(s.input_max),
            json_num(s.e2e_p50),
            json_num(s.e2e_p95),
            self.failures,
            self.budget_ms(),
            json_bool(self.pass()),
        )
    }
}

/// 押している間 Ctrl を保つ（`Drop` で必ず離す）。Tab の押下だけが入力ログの標本になるようにする
struct CtrlHeld;

impl CtrlHeld {
    fn new() -> CtrlHeld {
        input::key_down(VK_CONTROL);
        CtrlHeld
    }
}

impl Drop for CtrlHeld {
    fn drop(&mut self) {
        input::key_up(VK_CONTROL);
    }
}

/// `latency --tab-switch`：2 つの 1,000 行のファイルを開いて同じ行へ置き、Ctrl+Tab の切り替えを測る。
/// `page`（`--page --two-tabs`）なら同じ準備・同じ監視領域で、Ctrl+Tab の代わりに PageDown／PageUp を交互に送る
pub fn run_tab_switch(
    exe: &Path,
    samples: usize,
    page: bool,
    warm: Warm,
) -> std::result::Result<TabSwitchReport, String> {
    let mut warmer = Warmer::new(warm)?;
    let dir = crate::fixtures::ensure_tab_files()?;
    let log_path: PathBuf =
        std::env::temp_dir().join(format!("ulide-latency-tab-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&log_path);
    let log_str = log_path.to_string_lossy().into_owned();
    let mut ide = proc::launch_with_env(exe, &[(proc::INPUT_LOG_ENV, &log_str)])?;
    let result = measure_tab_switch(&mut ide, samples, page, &dir, &log_path, &mut warmer);
    ide.close();
    let _ = std::fs::remove_file(&log_path);
    result
}

fn measure_tab_switch(
    ide: &mut Ide,
    samples: usize,
    page: bool,
    dir: &Path,
    log_path: &Path,
    warmer: &mut Warmer,
) -> std::result::Result<TabSwitchReport, String> {
    let h = ide.process_handle();
    let r = sample_tab(ide, samples, page, dir, &mut warm_opts(warmer));
    warmer.after(h);
    let sent = r?.sent;
    if let Some(e) = warmer.error.take() {
        return Err(e);
    }
    if !ide.close() {
        eprintln!(
            "latency --tab-switch: the IDE did not exit within {} ms (terminated); the input log may be missing",
            proc::EXIT_TIMEOUT_MS
        );
    }
    let text = std::fs::read_to_string(log_path)
        .map_err(|e| format!("input log not written ({}): {e}", log_path.display()))?;
    let (freq, log) = parse_input_log(&text).ok_or("input log could not be parsed")?;
    let stats = analyze(freq, &log, &sent).ok_or_else(|| {
        format!(
            "input log has {} entries, fewer than the {} samples sent",
            log.len(),
            sent.len()
        )
    })?;
    Ok(TabSwitchReport {
        page,
        samples,
        stats,
        failures: sent.iter().filter(|s| s.t1.is_none()).count(),
    })
}

/// `latency --tab-switch`（`page` なら `--page --two-tabs`）の準備と標本の送信。IDE は閉じない（`paintprof` の tab）
pub fn sample_tab(
    ide: &mut Ide,
    samples: usize,
    page: bool,
    dir: &Path,
    opts: &mut SampleOpts,
) -> std::result::Result<Sampled, String> {
    use crate::dialog;
    use crate::probe::Full;
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !ProbeWindow::available(ide.hwnd) {
        return Err(
            "the IDE window has no ULIDE.EditorProbe property (EditorProbe not implemented?)"
                .into(),
        );
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE window to the foreground (do not touch other windows while measuring)".into());
    }
    let hwnd_ide: &Ide = ide;
    let wait = |what: &str, ms: u64, f: &dyn Fn(&Full) -> bool| {
        let (ok, last) = dialog::wait_probe(&win, hwnd_ide, ms, f);
        match (ok, last) {
            (true, Some(p)) => Ok(p),
            (_, last) => Err(format!(
                "{what}: not reached within {ms} ms ({})",
                last.map_or("probe did not answer".into(), |p| p.brief())
            )),
        }
    };
    eprintln!("latency --tab-switch: opening lines1000_a.rs and lines1000_b.rs ...");
    let go_to_line = |name: &str| -> std::result::Result<(), String> {
        input::key(VK_HOME, true, false);
        sleep(Duration::from_millis(100));
        input::repeat(VK_DOWN, 499);
        wait(&format!("{name}: caret on line 500"), 10_000, &|f| {
            f.is_active(name) && f.p.line == 500
        })?;
        Ok(())
    };
    for name in ["lines1000_a.rs", "lines1000_b.rs"] {
        input::chord(input::Mods::CTRL, VK_O);
        dialog::pick(hwnd_ide, &dir.join(name))?;
        wait(&format!("{name} opened"), 10_000, &|f| {
            f.is_active(name) && !f.busy() && f.dialog.is_none()
        })?;
        go_to_line(name)?;
    }
    // b → Ctrl+Tab → a（折り返し）：a も同じ行へ
    input::chord(input::Mods::CTRL, VK_TAB);
    wait("back to lines1000_a.rs", 5000, &|f| {
        f.is_active("lines1000_a.rs")
    })?;
    go_to_line("lines1000_a.rs")?;
    let first = wait("exactly two tabs", 5000, &|f| f.tabs.len() == 2)?;
    sleep(Duration::from_secs(2));
    let p = win.probe(ide.hwnd, 0).ok_or("EditorProbe did not answer")?;
    let info = crate::e2e::client_info(ide.hwnd).ok_or("client area unavailable")?;
    let g = EGeo::new(info, &p, &Panels::default());
    if g.visible_rows() < 10 {
        return Err("fewer than 10 visible rows in the editor".into());
    }
    // 監視領域：ガターの右端からエディタの右端、上から 10 行分
    let (x0, y0) = g.screen(p.text_left, g.row_top(0));
    let (x1, y1) = g.screen(g.text_right(), g.row_top(10));
    let screen = RECT {
        left: x0,
        top: y0,
        right: x1,
        bottom: y1,
    };
    let (mx, my) = g.screen(
        f64::from(g.w) / g.scale - 4.0,
        f64::from(g.h) / g.scale - 4.0,
    );
    input::mouse_move(mx, my);

    let mut watch = Watch::new(screen, opts.dup)?;
    opts.before(ide);
    eprintln!(
        "latency {}: measuring {samples} samples on {} (do not touch the keyboard or mouse) ...",
        if page {
            "--page --two-tabs"
        } else {
            "--tab-switch"
        },
        first.tabs_brief()
    );
    let mut sent = Vec::with_capacity(samples);
    let mut seed = 0x9E37_79B9u32;
    let from;
    {
        // Ctrl+Tab：Tab の押下だけが標本になるよう Ctrl を押したままにする。PageDown／PageUp は修飾なし
        let _ctrl = (!page).then(CtrlHeld::new);
        sleep(Duration::from_millis(100));
        // Ctrl の押下は標本の窓に入れない（paintprof）
        from = proc::qpc();
        for k in 0..samples {
            watch.drain()?;
            sleep(opts.gap(&mut seed));
            watch.drain()?;
            if unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } != ide.hwnd
            {
                return Err("the foreground window changed during the measurement".into());
            }
            sent.push(watch.send(|| {
                if page {
                    let inputs = page_inputs(k % 2 == 1);
                    unsafe {
                        SendInput(&inputs, size_of::<INPUT>() as i32);
                    }
                } else {
                    input::tap_now(VK_TAB);
                }
            })?);
        }
    }
    Ok(Sampled {
        sent,
        from,
        to: proc::qpc(),
        lines: 0,
        dpi: p.dpi,
        win,
    })
}

/// `latency --page` と同じ準備・標本（`paintprof --scenario page`）。1,000 行を打ち、500 行目の行末へ置く
pub fn page_scenario(
    ide: &mut Ide,
    samples: usize,
    opts: &mut SampleOpts,
) -> std::result::Result<Sampled, String> {
    sample_edit(ide, samples, 1000, true, None, opts)
}

/// `latency`（文字入力）と同じ準備・標本（`paintprof --scenario type`）。1,000 行を打ち、500 行目の行末へ置く
pub fn type_scenario(
    ide: &mut Ide,
    samples: usize,
    opts: &mut SampleOpts,
) -> std::result::Result<Sampled, String> {
    sample_edit(ide, samples, 1000, false, None, opts)
}

/// `latency --tab-switch` と同じ準備・標本（`paintprof --scenario tab`）
pub fn tab_scenario(
    ide: &mut Ide,
    samples: usize,
    opts: &mut SampleOpts,
) -> std::result::Result<Sampled, String> {
    let dir = crate::fixtures::ensure_tab_files()?;
    sample_tab(ide, samples, false, &dir, opts)
}

// ---------------------------------------------------------------------------------------------
// `--during-open <path>`（contracts/perf-cli.md §3.3、NFR-009、AC-094 のファイル部分）

/// 読み込み中の入力遅延の p95 の上限（ms）
pub const DURING_BUDGET_MS: f64 = 100.0;
/// 起動を繰り返す回数の上限
pub const MAX_LAUNCHES: usize = 200;
/// 読み込み中に文字を送る間隔
const TYPE_GAP: Duration = Duration::from_millis(10);
/// `.opened` を待つ上限
const OPENED_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq)]
pub struct DuringReport {
    pub file_bytes: u64,
    /// 要求した標本数
    pub samples: usize,
    /// 得られた標本数
    pub got: usize,
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
    pub hung: bool,
    pub launches: usize,
}

impl DuringReport {
    pub fn pass(&self) -> bool {
        self.p95 <= DURING_BUDGET_MS && !self.hung && self.got >= self.samples
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"kind\":\"latency_during_open\",\"file_bytes\":{},\"samples\":{},\"input_latency_ms\":{{\"p50\":{},\"p95\":{},\"max\":{}}},\"hung\":{},\"launches\":{},\"budget_ms\":{},\"pass\":{}}}",
            self.file_bytes,
            self.got,
            json_num(self.p50),
            json_num(self.p95),
            json_num(self.max),
            json_bool(self.hung),
            self.launches,
            DURING_BUDGET_MS as u32,
            json_bool(self.pass()),
        )
    }
}

/// 入力ログから、受信時刻が `from..=to`（QPC）の標本の遅延（ms：転送完了 − 受信）を取る
pub fn select_samples(freq: i64, log: &[(i64, i64)], from: i64, to: i64) -> Vec<f64> {
    log.iter()
        .filter(|&&(recv, _)| recv >= from && recv <= to)
        .map(|&(recv, done)| (done - recv) as f64 * 1000.0 / freq as f64)
        .collect()
}

fn is_hung(hwnd: HWND) -> bool {
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow(hwnd) }.as_bool()
}

/// 1 回の起動：READY の直後から 10 ms 間隔で「a」を送り、`.opened` か C-004 で止める（C-004 には Alt+N）。
/// 読み込み完了までの標本の遅延（ms）と、固まったか
fn one_launch(
    exe: &Path,
    file: &Path,
    win: &ProbeWindow,
    log_path: &Path,
) -> std::result::Result<(Vec<f64>, bool), String> {
    use crate::dialog::{self, Answer};
    let _ = std::fs::remove_file(log_path);
    let file_s = file.to_string_lossy().into_owned();
    let log_s = log_path.to_string_lossy().into_owned();
    let mut ide = proc::launch_opts(
        exe,
        &[
            (crate::open::OPEN_ENV, &file_s),
            (proc::INPUT_LOG_ENV, &log_s),
        ],
        false,
    )?;
    let ready = ide.ready_qpc;
    if !ide.find_window(Duration::from_secs(3), Duration::from_millis(2)) {
        return Err("main window not found".into());
    }
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE window to the foreground".into());
    }
    let (mut hung, mut cutoff) = (false, None::<i64>);
    let started = Instant::now();
    let mut next = Instant::now();
    let mut tick = 0u32;
    while !ide.opened_signaled() {
        if started.elapsed() > OPENED_WAIT {
            return Err(".opened did not arrive".into());
        }
        let inputs = sample_inputs(false);
        unsafe {
            SendInput(&inputs, size_of::<INPUT>() as i32);
        }
        tick += 1;
        if tick.is_multiple_of(5) {
            hung |= is_hung(ide.hwnd);
            if win
                .probe_full(ide.hwnd, 0)
                .is_some_and(|p| p.dialog_is("C-004"))
            {
                cutoff = Some(proc::qpc());
                Answer::ALT_N.send(&ide);
                break;
            }
        }
        next += TYPE_GAP;
        if let Some(d) = next.checked_duration_since(Instant::now()) {
            sleep(d);
        }
    }
    // 入力を止めた後：`.opened` まで 50 ms ごとに固まりを見る
    while !ide.opened_signaled() {
        if started.elapsed() > OPENED_WAIT {
            return Err(".opened did not arrive after the C-004 answer".into());
        }
        hung |= is_hung(ide.hwnd);
        sleep(Duration::from_millis(50));
    }
    let (ok, last) = dialog::wait_probe(win, &ide, 3000, |p| p.load_done_qpc.is_some());
    let load_done = last
        .and_then(|p| p.load_done_qpc)
        .filter(|_| ok)
        .ok_or("the probe did not report load_done_qpc")?;
    let to = cutoff.map_or(load_done, |c| c.min(load_done));
    if !dialog::close_ide(&mut ide, win) {
        return Err("the IDE did not exit by itself (the input log may be missing)".into());
    }
    let text = std::fs::read_to_string(log_path)
        .map_err(|e| format!("input log not written ({}): {e}", log_path.display()))?;
    let (freq, log) = parse_input_log(&text).ok_or("input log could not be parsed")?;
    Ok((select_samples(freq, &log, ready, to), hung))
}

/// `latency --during-open <path>`：標本が `samples` 個たまるまで（最大 [`MAX_LAUNCHES`] 回）起動を繰り返す
pub fn run_during_open(
    exe: &Path,
    file: &Path,
    samples: usize,
) -> std::result::Result<DuringReport, String> {
    let file_bytes = std::fs::metadata(file)
        .map_err(|e| format!("{}: {e}", file.display()))?
        .len();
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    let log_path: PathBuf =
        std::env::temp_dir().join(format!("ulide-latency-open-{}.json", std::process::id()));
    let (mut all, mut hung, mut launches) = (Vec::<f64>::new(), false, 0usize);
    let mut last_err = String::new();
    while all.len() < samples && launches < MAX_LAUNCHES {
        launches += 1;
        match one_launch(exe, file, &win, &log_path) {
            Ok((v, h)) => {
                eprintln!(
                    "latency --during-open launch {launches}: {} samples (total {}){}",
                    v.len(),
                    all.len() + v.len(),
                    if h { ", HUNG" } else { "" }
                );
                all.extend(v);
                hung |= h;
            }
            Err(e) => {
                eprintln!("latency --during-open launch {launches}: {e}");
                last_err = e;
            }
        }
        sleep(Duration::from_millis(300));
    }
    let _ = std::fs::remove_file(&log_path);
    all.truncate(samples);
    let p = |n| percentile(&all, n).ok_or_else(|| format!("no samples collected ({last_err})"));
    Ok(DuringReport {
        file_bytes,
        samples,
        got: all.len(),
        p50: p(50)?,
        p95: p(95)?,
        max: p(100)?,
        hung,
        launches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_samples_between_ready_and_load_done() {
        // 1 kHz：1 カウント＝1 ms
        let log = [(5, 9), (10, 14), (20, 30), (25, 27), (40, 41)];
        assert_eq!(select_samples(1000, &log, 10, 25), vec![4.0, 10.0, 2.0]);
        assert!(select_samples(1000, &log, 100, 200).is_empty());
    }

    #[test]
    fn during_open_json_and_pass() {
        let mut r = DuringReport {
            file_bytes: 50_000_000,
            samples: 100,
            got: 100,
            p50: 8.0,
            p95: 100.0,
            max: 120.5,
            hung: false,
            launches: 3,
        };
        assert!(r.pass()); // p95 = 100 は合格（境界を含む）
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"latency_during_open\",\"file_bytes\":50000000,\"samples\":100,\"input_latency_ms\":{\"p50\":8.00,\"p95\":100.00,\"max\":120.50},\"hung\":false,\"launches\":3,\"budget_ms\":100,\"pass\":true}"
        );
        r.hung = true;
        assert!(!r.pass());
        r.hung = false;
        r.got = 99;
        assert!(!r.pass());
        r.got = 100;
        r.p95 = 100.5;
        assert!(!r.pass());
    }

    #[test]
    fn parses_log() {
        let (f, v) = parse_input_log("{\"qpc_freq\":10000000,\"samples\":[[100,200],[300,450]]}\n")
            .expect("parse");
        assert_eq!(f, 10_000_000);
        assert_eq!(v, vec![(100, 200), (300, 450)]);
        let (_, v) = parse_input_log("{\"qpc_freq\":1,\"samples\":[]}").expect("parse");
        assert!(v.is_empty());
        assert!(parse_input_log("{}").is_none());
    }

    #[test]
    fn analyze_takes_tail_and_matches_in_order() {
        // 周波数 1 kHz：1 カウント＝1 ms。ログは前に 2 件の内容入力がある
        let log = [(0, 5), (10, 15), (1000, 1004), (2000, 2010)];
        let sent = [
            Sent {
                t0: 995,
                t1: Some(1010),
            },
            Sent {
                t0: 1995,
                t1: Some(2025),
            },
        ];
        let s = analyze(1000, &log, &sent).expect("stats");
        assert_eq!(s.input_max, 10.0); // done - recv の最大
        assert_eq!(s.input_p50, 4.0);
        assert_eq!(s.send_to_recv_p95, 5.0); // 1000-995, 2000-1995
        assert_eq!(s.done_to_present_p95, 15.0); // 1010-1004=6, 2025-2010=15
        assert_eq!(s.e2e_p95, 30.0);
    }

    #[test]
    fn analyze_skips_failed_samples_in_e2e_but_not_input() {
        let log = [(0, 8), (100, 104)];
        let sent = [
            Sent { t0: 0, t1: None },
            Sent {
                t0: 90,
                t1: Some(120),
            },
        ];
        let s = analyze(1000, &log, &sent).expect("stats");
        assert_eq!(s.input_max, 8.0);
        assert_eq!(s.e2e_p50, 30.0);
    }

    #[test]
    fn analyze_rejects_short_log() {
        assert!(analyze(1000, &[(0, 1)], &[Sent { t0: 0, t1: None }; 2]).is_none());
        assert!(analyze(1000, &[], &[]).is_none());
    }

    #[test]
    fn report_json_shape_and_pass() {
        let stats = Stats {
            input_p50: 1.2,
            input_p95: 16.7,
            input_max: 20.0,
            e2e_p50: 12.0,
            e2e_p95: 25.5,
            send_to_recv_p95: 0.4,
            done_to_present_p95: 9.0,
        };
        let mut r = Report {
            page: false,
            file: None,
            samples: 100,
            lines: 1000,
            stats,
            failures: 1,
            refresh_hz: 60,
            dpi: 96,
        };
        assert!(r.pass()); // p95 ≤ 16.7 は合格（境界を含む）
        let j = r.to_json();
        assert_eq!(
            j,
            "{\"kind\":\"latency\",\"samples\":100,\"lines\":1000,\"input_latency_ms\":{\"p50\":1.20,\"p95\":16.70,\"max\":20.00},\"input_latency_e2e_ms\":{\"p50\":12.00,\"p95\":25.50},\"breakdown_ms\":{\"send_to_recv_p95\":0.40,\"done_to_present_p95\":9.00},\"failures\":1,\"refresh_hz\":60,\"dpi\":96,\"budget_ms\":16.7,\"pass\":true}"
        );
        r.stats.input_p95 = 16.8;
        assert!(!r.pass());
        r.page = true;
        assert!(
            r.to_json()
                .starts_with("{\"kind\":\"latency_page\",\"samples\":100,")
        );
    }

    #[test]
    fn file_report_json_shape_and_pass() {
        let stats = Stats {
            input_p50: 1.5,
            input_p95: 16.7,
            input_max: 20.0,
            e2e_p50: 12.0,
            e2e_p95: 25.0,
            send_to_recv_p95: 0.4,
            done_to_present_p95: 9.0,
        };
        let mut r = Report {
            page: false,
            file: Some("s2_1000.rs".into()),
            samples: 100,
            lines: 1000,
            stats,
            failures: 0,
            refresh_hz: 60,
            dpi: 96,
        };
        assert!(r.pass()); // p95 = 16.7 は合格（境界を含む）
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"latency\",\"file\":\"s2_1000.rs\",\"samples\":100,\"p50_ms\":1.50,\"p95_ms\":16.70,\"budget_ms\":16.7,\"pass\":true}"
        );
        r.stats.input_p95 = 16.71;
        assert!(!r.pass());
        assert!(r.to_json().ends_with("\"pass\":false}"));
    }

    #[test]
    fn tab_switch_json_shape_and_pass() {
        let stats = Stats {
            input_p50: 2.0,
            input_p95: 16.7,
            input_max: 18.0,
            e2e_p50: 12.0,
            e2e_p95: 25.0,
            send_to_recv_p95: 0.4,
            done_to_present_p95: 9.0,
        };
        let mut r = TabSwitchReport {
            page: false,
            samples: 100,
            stats,
            failures: 0,
        };
        assert!(r.pass());
        assert_eq!(
            r.to_json(),
            "{\"kind\":\"latency_tab_switch\",\"samples\":100,\"input_latency_ms\":{\"p50\":2.00,\"p95\":16.70,\"max\":18.00},\"input_latency_e2e_ms\":{\"p50\":12.00,\"p95\":25.00},\"failures\":0,\"budget_ms\":33.3,\"pass\":true}"
        );
        r.page = true;
        assert!(
            r.to_json()
                .starts_with("{\"kind\":\"latency_page_two_tabs\",\"samples\":100,")
        );
        assert!(r.to_json().contains("\"budget_ms\":16.7,"));
        r.stats.input_p95 = 16.8;
        assert!(!r.pass()); // PageDown は 16.7 ms
        r.page = false;
        assert!(r.pass()); // Ctrl+Tab は 33.3 ms（PO 判断 2026-11-30）
        r.failures = 1;
        assert!(!r.pass());
        r.failures = 0;
        r.stats.input_p95 = 33.4;
        assert!(!r.pass());
    }

    #[test]
    fn content_lines_have_expected_shape() {
        assert_eq!(content_line(1), "fn f0001() { let x = 1; }");
        assert_eq!(content_line(1000).len(), 25);
        let mut s = 1u32;
        let a = next_rand(&mut s);
        assert_ne!(a, next_rand(&mut s));
    }

    #[test]
    fn sample_inputs_alternate() {
        let a = sample_inputs(false);
        let b = sample_inputs(true);
        unsafe {
            assert_eq!(a[0].Anonymous.ki.wScan, u16::from(b'a'));
            assert!(a[0].Anonymous.ki.dwFlags.contains(KEYEVENTF_UNICODE));
            assert_eq!(b[0].Anonymous.ki.wVk, VK_BACK);
            assert!(b[1].Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
        }
    }
}
