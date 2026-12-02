//! GDI による画面の取り込み（phase0 `ime.rs` の `capture`／`screenshot` の移植。Desktop Duplication は使わない）と、
//! 画素の比較・テーマ色。

use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::*;
use windows_core::w;

/// 画面の一部（左上が (0,0)、上から下）。`pixel` は 0xRRGGBB
pub struct Shot {
    /// 取り込んだ矩形の左上の画面座標
    pub origin: (i32, i32),
    pub w: i32,
    pub h: i32,
    px: Vec<u32>,
}

impl Shot {
    pub fn from_pixels(origin: (i32, i32), w: i32, h: i32, px: Vec<u32>) -> Shot {
        assert_eq!(px.len(), (w.max(0) * h.max(0)) as usize);
        Shot { origin, w, h, px }
    }

    /// (x, y) の画素 0xRRGGBB。範囲外は 0（呼び出し側が範囲に収める）
    pub fn pixel(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return 0;
        }
        self.px[(y * self.w + x) as usize] & 0x00FF_FFFF
    }

    /// 矩形 [x0,x1) × [y0,y1) 内で `color` に近い画素の数
    pub fn count_near(&self, x0: i32, y0: i32, x1: i32, y1: i32, color: u32, tol: u32) -> usize {
        let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(self.w), y1.min(self.h));
        let mut n = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                if near(self.pixel(x, y), color, tol) {
                    n += 1;
                }
            }
        }
        n
    }

    /// 行 y の [x0,x1) で、`color` に近い画素が `run` 個以上連続する区間の数（下線の検出用）
    pub fn count_runs(&self, x0: i32, x1: i32, y: i32, color: u32, tol: u32, run: i32) -> usize {
        let (mut n, mut len) = (0, 0);
        for x in x0.max(0)..x1.min(self.w) {
            if near(self.pixel(x, y), color, tol) {
                len += 1;
                if len == run {
                    n += 1;
                }
            } else {
                len = 0;
            }
        }
        n
    }

    /// 行 y を x = start から右へたどり、`color` に近い画素が `run` 個続く最初の位置
    pub fn scan_run(&self, y: i32, start: i32, color: u32, tol: u32, run: i32) -> Option<i32> {
        let mut len = 0;
        for x in start.max(0)..self.w {
            if near(self.pixel(x, y), color, tol) {
                len += 1;
                if len == run {
                    return Some(x - run + 1);
                }
            } else {
                len = 0;
            }
        }
        None
    }

    /// 同じ大きさの 2 枚で、画素の違う個数（大きさが違えば全画素）
    pub fn diff_count(&self, other: &Shot) -> usize {
        if self.w != other.w || self.h != other.h {
            return self.px.len().max(other.px.len());
        }
        self.px
            .iter()
            .zip(&other.px)
            .filter(|(a, b)| (**a & 0x00FF_FFFF) != (**b & 0x00FF_FFFF))
            .count()
    }

    pub fn save_bmp(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, encode_bmp(self.w, self.h, &self.px))
    }
}

/// 各色成分の差が `tol` 以下（既定 TOL は 3：GDI の塗りは正確な色。ダークの bg と chrome_bg の差は 7〜8 しかない。文字のにじみは呼び出し側で大きめの値を使う）
pub fn near(a: u32, b: u32, tol: u32) -> bool {
    let ch = |v: u32, s: u32| ((v >> s) & 0xFF) as i32;
    [16, 8, 0]
        .iter()
        .all(|&s| (ch(a, s) - ch(b, s)).unsigned_abs() <= tol)
}

pub const TOL: u32 = 3;

/// 画面の矩形（画面座標）を GDI で取り込む
pub fn capture(left: i32, top: i32, w: i32, h: i32) -> Option<Shot> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let mut px = vec![0u32; (w * h) as usize];
    let ok;
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let blt = BitBlt(
            mem,
            0,
            0,
            w,
            h,
            Some(screen),
            left,
            top,
            SRCCOPY | CAPTUREBLT,
        );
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
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(px.as_mut_ptr() as *mut c_void),
            &mut bi,
            DIB_RGB_COLORS,
        );
        ok = blt.is_ok() && lines != 0;
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
    ok.then(|| Shot::from_pixels((left, top), w, h, px))
}

/// 24 bit BMP（下から上）。`px` は上から下の 0x00RRGGBB
pub fn encode_bmp(w: i32, h: i32, px: &[u32]) -> Vec<u8> {
    let stride = ((w * 3 + 3) & !3) as usize;
    let mut body = vec![0u8; stride * h.max(0) as usize];
    for y in 0..h {
        let dst = (h - 1 - y) as usize * stride;
        for x in 0..w {
            let p = px[(y * w + x) as usize];
            let o = dst + x as usize * 3;
            body[o] = (p & 0xFF) as u8;
            body[o + 1] = ((p >> 8) & 0xFF) as u8;
            body[o + 2] = ((p >> 16) & 0xFF) as u8;
        }
    }
    let mut f = Vec::with_capacity(54 + body.len());
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&((54 + body.len()) as u32).to_le_bytes());
    f.extend_from_slice(&[0; 4]);
    f.extend_from_slice(&54u32.to_le_bytes());
    f.extend_from_slice(&40u32.to_le_bytes());
    f.extend_from_slice(&w.to_le_bytes());
    f.extend_from_slice(&h.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&24u16.to_le_bytes());
    f.extend_from_slice(&[0; 24]);
    f.extend_from_slice(&body);
    f
}

/// 00_Screen_Common §3.10 のうち perf が使うトークン（ui の配色表と同じ値を独自に持つ）
#[derive(Debug, PartialEq, Eq)]
pub struct Theme {
    pub bg: u32,
    /// 本文の文字色（単位 #2）
    pub fg: u32,
    pub chrome_bg: u32,
    pub chrome_fg: u32,
    pub chrome_hover: u32,
    pub tab_active_bg: u32,
    pub focus_border: u32,
    pub line_number: u32,
    /// 単位 #2 のエディタのトークン（ui の配色表と同じ値）
    pub selection: u32,
    pub current_line: u32,
    pub line_number_current: u32,
    pub caret: u32,
    /// 単位 #7：一致 0 件の検索語の枠・件数欄の文字（`crates/ui/src/theme.rs` の `error` と同じ値）
    pub error: u32,
}

impl Theme {
    /// 検索の一致の背景：`selection` と行の背景の各チャネルの平均（半分は切り上げ。`crates/ui/src/theme.rs` の
    /// `Theme::find_match_bg` と同じ。ライト：`bg` の上は `#D6EBFF`、`current_line` の上は `#D1E7FD`）
    pub fn find_match_bg(&self, row_bg: u32) -> u32 {
        let ch = |sh: u32| {
            ((((self.selection >> sh) & 0xFF) + ((row_bg >> sh) & 0xFF)).div_ceil(2)) << sh
        };
        ch(16) | ch(8) | ch(0)
    }
}

pub static LIGHT: Theme = Theme {
    bg: 0xFFFFFF,
    fg: 0x1F1F1F,
    chrome_bg: 0xF3F3F3,
    chrome_fg: 0x1F1F1F,
    chrome_hover: 0xE5E5E5,
    tab_active_bg: 0xFFFFFF,
    focus_border: 0x0067C0,
    line_number: 0x8A8A8A,
    selection: 0xADD6FF,
    current_line: 0xF5F7FA,
    line_number_current: 0x1F1F1F,
    caret: 0x000000,
    error: 0xC42B1C,
};

pub static DARK: Theme = Theme {
    bg: 0x1E1E1E,
    fg: 0xD4D4D4,
    chrome_bg: 0x252526,
    chrome_fg: 0xCCCCCC,
    chrome_hover: 0x2A2D2E,
    tab_active_bg: 0x1E1E1E,
    focus_border: 0x4CC2FF,
    line_number: 0x858585,
    selection: 0x264F78,
    current_line: 0x2A2A2A,
    line_number_current: 0xC6C6C6,
    caret: 0xAEAFAD,
    error: 0xFF99A4,
};

/// `AppsUseLightTheme`（HKCU、読み取りのみ）。0 ならダーク。取得できなければライト
pub fn detect_theme() -> &'static Theme {
    let mut data = 1u32;
    let mut size = size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    if r == ERROR_SUCCESS && data == 0 {
        &DARK
    } else {
        &LIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_per_channel() {
        assert!(near(0xF3F3F3, 0xF3F3F3, 8));
        assert!(near(0xF3F3F3, 0xFBEBF3, 8));
        assert!(!near(0xF3F3F3, 0xFCF3F3, 8)); // 9 差
        assert!(near(0x000000, 0x080808, 8));
        assert!(!near(0x1E1E1E, 0x252526, 4));
    }

    fn shot(w: i32, h: i32, f: impl Fn(i32, i32) -> u32) -> Shot {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        Shot::from_pixels((10, 20), w, h, px)
    }

    #[test]
    fn pixel_masks_alpha_and_clamps() {
        let s = shot(4, 2, |x, _| 0xFF00_0000 | (x as u32 * 0x10));
        assert_eq!(s.pixel(3, 1), 0x30);
        assert_eq!(s.pixel(-1, 0), 0);
        assert_eq!(s.pixel(4, 0), 0);
    }

    #[test]
    fn scan_and_runs() {
        // 0..9 は chrome、10 以降は白
        let s = shot(30, 3, |x, _| if x < 10 { 0xF3F3F3 } else { 0xFFFFFF });
        assert_eq!(s.scan_run(1, 3, 0xFFFFFF, TOL, 8), Some(10));
        assert_eq!(s.scan_run(1, 3, 0x123456, TOL, 8), None);
        assert_eq!(s.count_runs(0, 30, 0, 0xF3F3F3, TOL, 4), 1);
        assert_eq!(s.count_near(0, 0, 10, 3, 0xF3F3F3, TOL), 30);
        let t = shot(30, 3, |x, _| if x < 12 { 0xF3F3F3 } else { 0xFFFFFF });
        assert_eq!(s.diff_count(&t), 6);
    }

    #[test]
    fn bmp_layout() {
        // 2x2：上段 赤・緑、下段 青・白
        let b = encode_bmp(2, 2, &[0xFF0000, 0x00FF00, 0x0000FF, 0xFFFFFF]);
        assert_eq!(&b[..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize,
            b.len()
        );
        assert_eq!(b.len(), 54 + 8 * 2); // 1 行 6 byte → 8 byte
        // 下から上：最初の行は青・白（BGR）
        assert_eq!(&b[54..57], &[0xFF, 0x00, 0x00]);
        assert_eq!(&b[57..60], &[0xFF, 0xFF, 0xFF]);
        assert_eq!(&b[62..65], &[0x00, 0x00, 0xFF]);
    }

    /// 実画面の取り込みと BMP 保存（デスクトップが無い環境では取り込めないので何もしない）
    #[test]
    fn capture_screen_to_bmp() {
        let Some(s) = capture(0, 0, 64, 48) else {
            return;
        };
        assert_eq!((s.w, s.h), (64, 48));
        let path = std::env::temp_dir().join(format!("ulide-perf-test-{}.bmp", std::process::id()));
        s.save_bmp(&path).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        let _ = std::fs::remove_file(&path);
        assert_eq!(len, 54 + 64 * 3 * 48);
    }

    #[test]
    fn themes_differ() {
        assert_ne!(LIGHT, DARK);
        assert_eq!(LIGHT.focus_border, 0x0067C0);
        assert_eq!(DARK.chrome_bg, 0x252526);
    }

    /// 単位 #7：`crates/ui/src/theme.rs` のテスト（`find_match_bg_is_the_rounded_mix_of_selection_and_row`）と同じ値
    #[test]
    fn find_match_bg_is_the_rounded_mix() {
        assert_eq!(LIGHT.find_match_bg(LIGHT.bg), 0xD6EBFF);
        assert_eq!(LIGHT.find_match_bg(LIGHT.current_line), 0xD1E7FD);
        assert_eq!(DARK.find_match_bg(DARK.bg), 0x22374B);
        assert_eq!(DARK.find_match_bg(DARK.current_line), 0x283D51);
        assert_eq!((LIGHT.error, DARK.error), (0xC42B1C, 0xFF99A4));
    }
}
