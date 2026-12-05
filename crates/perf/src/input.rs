//! `SendInput` によるキー・マウス入力（phase0 `ime.rs` の `key`／`ensure_foreground`、`latency.rs` の `key_inputs` の移植と拡張）。
//! 開発用なので各段の間に短い sleep を入れる。

use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// 入力の段と段の間隔
const GAP: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
    };
    pub const ALT: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: true,
    };
    pub const SHIFT: Mods = Mods {
        ctrl: false,
        shift: true,
        alt: false,
    };
    pub const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        shift: true,
        alt: false,
    };

    /// 押す順（Ctrl → Shift → Alt）。離すときはこの逆
    pub fn keys(self) -> Vec<VIRTUAL_KEY> {
        let mut v = Vec::new();
        if self.ctrl {
            v.push(VK_CONTROL);
        }
        if self.shift {
            v.push(VK_SHIFT);
        }
        if self.alt {
            v.push(VK_MENU);
        }
        v
    }
}

/// 拡張キー（テンキー以外のカーソル移動キーなど）か。`KEYEVENTF_EXTENDEDKEY` を付けるかどうかの判定
pub fn is_extended(vk: VIRTUAL_KEY) -> bool {
    matches!(
        vk,
        VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_INSERT
            | VK_DELETE
    )
}

fn kbd(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if is_extended(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs, size_of::<INPUT>() as i32);
    }
}

pub fn key_down(vk: VIRTUAL_KEY) {
    send(&[kbd(vk, false)]);
}

pub fn key_up(vk: VIRTUAL_KEY) {
    send(&[kbd(vk, true)]);
}

/// 押して離す（phase0 の `key` と同じ）
pub fn tap(vk: VIRTUAL_KEY) {
    key_down(vk);
    sleep(GAP);
    key_up(vk);
    sleep(GAP);
}

/// 押して離すを 1 回の `SendInput` で送る（待ちなし。入力の遅延の測定用：押下の時刻を遅らせない）
pub fn tap_now(vk: VIRTUAL_KEY) {
    send(&[kbd(vk, false), kbd(vk, true)]);
}

/// 修飾キー付きの 1 回を、1 回の `SendInput` で送る（待ちなし。時刻を測る入力用：単位 #8 の Ctrl+P など）
pub fn chord_now(mods: Mods, vk: VIRTUAL_KEY) {
    let m = mods.keys();
    let mut inputs: Vec<INPUT> = m.iter().map(|&k| kbd(k, false)).collect();
    inputs.push(kbd(vk, false));
    inputs.push(kbd(vk, true));
    inputs.extend(m.iter().rev().map(|&k| kbd(k, true)));
    send(&inputs);
}

/// 修飾キーを押す → キーを押して離す → 修飾キーを逆順に離す
pub fn chord(mods: Mods, vk: VIRTUAL_KEY) {
    let m = mods.keys();
    for &k in &m {
        key_down(k);
        sleep(GAP);
    }
    key_down(vk);
    sleep(GAP);
    key_up(vk);
    sleep(GAP);
    for &k in m.iter().rev() {
        key_up(k);
        sleep(GAP);
    }
}

/// 仮想画面（x, y, w, h）
pub fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    }
}

/// 画面座標（物理ピクセル）→ `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` の 0..65535
pub fn to_abs(x: i32, y: i32, vs: (i32, i32, i32, i32)) -> (i32, i32) {
    let (vx, vy, vw, vh) = vs;
    let f = |p: i32, o: i32, len: i32| {
        let d = i64::from(len - 1).max(1);
        (i64::from(p - o) * 65535 / d).clamp(0, 65535) as i32
    };
    (f(x, vx, vw), f(y, vy, vh))
}

fn mouse(x: i32, y: i32, extra: MOUSE_EVENT_FLAGS) -> INPUT {
    let (dx, dy) = to_abs(x, y, virtual_screen());
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_MOVE | extra,
                ..Default::default()
            },
        },
    }
}

pub fn mouse_move(x: i32, y: i32) {
    send(&[mouse(x, y, MOUSE_EVENT_FLAGS(0))]);
    sleep(GAP);
}

/// 左ボタンで (x0,y0) → (x1,y1) へドラッグ（移動 → 押下 → `steps` 回に分けて移動 → 離す）
pub fn drag(x0: i32, y0: i32, x1: i32, y1: i32, steps: i32) {
    mouse_move(x0, y0);
    send(&[mouse(x0, y0, MOUSEEVENTF_LEFTDOWN)]);
    sleep(GAP * 3);
    let steps = steps.max(1);
    for i in 1..=steps {
        let (x, y) = (x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps);
        send(&[mouse(x, y, MOUSE_EVENT_FLAGS(0))]);
        sleep(GAP / 2);
    }
    sleep(GAP * 3);
    send(&[mouse(x1, y1, MOUSEEVENTF_LEFTUP)]);
    sleep(GAP * 3);
}

// ---------------------------------------------------------------------------------------------
// 単位 #2：文字列の入力（KEYEVENTF_UNICODE）・キー・マウス・ホイール

/// 1 回の `SendInput` に入れる Unicode の単位（UTF-16 の 1 単位）の上限（A-001）
pub const MAX_UNITS: usize = 64;
/// 文字列入力の呼び出しの間隔（IDE がキューを消化する時間）
const CHUNK_GAP: Duration = Duration::from_millis(8);

/// 文字列入力の 1 要素
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// UTF-16 の 1 単位（`KEYEVENTF_UNICODE`。サロゲートペアは 2 要素）
    Char(u16),
    /// `'\n'` → `VK_RETURN`
    Enter,
    /// `'\t'` → `VK_TAB`
    Tab,
}

/// 文字列 → 入力要素。`'\r'` は捨てる（`"\r\n"` は Enter 1 回）
pub fn text_units(s: &str) -> Vec<Unit> {
    let mut out = Vec::with_capacity(s.len());
    let mut buf = [0u16; 2];
    for c in s.chars() {
        match c {
            '\r' => {}
            '\n' => out.push(Unit::Enter),
            '\t' => out.push(Unit::Tab),
            c => out.extend(c.encode_utf16(&mut buf).iter().map(|&u| Unit::Char(u))),
        }
    }
    out
}

/// 1 回の呼び出しに入れる単位の塊（最大 `max`）。サロゲートペアは分けない
pub fn chunk_units(units: &[Unit], max: usize) -> Vec<&[Unit]> {
    let max = max.max(2);
    let mut out = Vec::new();
    let mut i = 0;
    while i < units.len() {
        let mut end = (i + max).min(units.len());
        if end < units.len()
            && matches!(units[end - 1], Unit::Char(u) if (0xD800..0xDC00).contains(&u))
        {
            end -= 1;
        }
        out.push(&units[i..end]);
        i = end;
    }
    out
}

fn unicode_kbd(unit: u16, up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn unit_inputs(u: Unit, out: &mut Vec<INPUT>) {
    match u {
        Unit::Char(c) => out.extend([unicode_kbd(c, false), unicode_kbd(c, true)]),
        Unit::Enter => out.extend([kbd(VK_RETURN, false), kbd(VK_RETURN, true)]),
        Unit::Tab => out.extend([kbd(VK_TAB, false), kbd(VK_TAB, true)]),
    }
}

/// 文字列をキー入力として送る（1 回の `SendInput` に最大 [`MAX_UNITS`] 単位）
pub fn type_text(s: &str) {
    let units = text_units(s);
    let mut inputs = Vec::with_capacity(MAX_UNITS * 2);
    for chunk in chunk_units(&units, MAX_UNITS) {
        inputs.clear();
        for &u in chunk {
            unit_inputs(u, &mut inputs);
        }
        send(&inputs);
        sleep(CHUNK_GAP);
    }
}

/// 修飾キー付きで 1 回押す（`ctrl`・`shift` の組み合わせ）
pub fn key(vk: VIRTUAL_KEY, ctrl: bool, shift: bool) {
    chord(
        Mods {
            ctrl,
            shift,
            alt: false,
        },
        vk,
    );
}

/// 同じキーを `n` 回、間を詰めて押す（↓ ×499 など。1 回の呼び出しに 32 回分）
pub fn repeat(vk: VIRTUAL_KEY, n: usize) {
    let mut left = n;
    while left > 0 {
        let k = left.min(32);
        let mut inputs = Vec::with_capacity(k * 2);
        for _ in 0..k {
            inputs.extend([kbd(vk, false), kbd(vk, true)]);
        }
        send(&inputs);
        sleep(CHUNK_GAP);
        left -= k;
    }
}

/// クライアント内の DIP 座標 → 画面の物理ピクセル（`origin` はクライアント左上の画面座標、`scale` は DPI / 96）
pub fn dip_to_screen(origin: (i32, i32), scale: f32, x: f64, y: f64) -> (i32, i32) {
    (
        origin.0 + (x * f64::from(scale)).round() as i32,
        origin.1 + (y * f64::from(scale)).round() as i32,
    )
}

/// 左ボタンを押す（先に (x, y) へ移動する）
pub fn mouse_down(x: i32, y: i32) {
    mouse_move(x, y);
    send(&[mouse(x, y, MOUSEEVENTF_LEFTDOWN)]);
    sleep(GAP);
}

/// 左ボタンを離す（(x, y) で）
pub fn mouse_up(x: i32, y: i32) {
    send(&[mouse(x, y, MOUSEEVENTF_LEFTUP)]);
    sleep(GAP);
}

/// クリックするボタン
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

impl Button {
    /// (押す, 離す) のフラグ
    pub fn flags(self) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) {
        match self {
            Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        }
    }
}

/// (x, y) へ移動して `button` を押して離す（単位 #4：タブのクリック・中クリック・右クリック）
pub fn click(x: i32, y: i32, button: Button) {
    mouse_move(x, y);
    let (down, up) = button.flags();
    send(&[mouse(x, y, down)]);
    sleep(GAP);
    send(&[mouse(x, y, up)]);
    sleep(GAP);
}

/// `steps` 回に分けて (x0,y0) → (x1,y1) へボタンを押したまま動かす
pub fn mouse_glide(x0: i32, y0: i32, x1: i32, y1: i32, steps: i32) {
    let steps = steps.max(1);
    for i in 1..=steps {
        let (x, y) = (x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps);
        send(&[mouse(x, y, MOUSE_EVENT_FLAGS(0))]);
        sleep(GAP / 2);
    }
}

/// ホイール：(x, y) へ移動してから `notches` ノッチ（正＝上へ、負＝下へ。1 ノッチ ±120）
pub fn wheel(x: i32, y: i32, notches: i32) {
    mouse_move(x, y);
    let mut input = mouse(x, y, MOUSEEVENTF_WHEEL);
    // mouseData は u32 だが符号付きの値（WHEEL_DELTA × ノッチ数）を持つ
    input.Anonymous.mi.mouseData = (notches * 120) as u32;
    input.Anonymous.mi.dwFlags = MOUSEEVENTF_WHEEL | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    send(&[input]);
    sleep(GAP);
}

/// システムの 1 ノッチあたりのスクロール行数（`SPI_GETWHEELSCROLLLINES`。取得できなければ 3）
pub fn wheel_scroll_lines() -> u32 {
    let mut lines = 3u32;
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some(&mut lines as *mut u32 as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    lines
}

/// ウィンドウを最前面にする。取れなければ Alt の空押し（入力を受けたプロセスとして扱わせる）を挟んで再試行する
pub fn ensure_foreground(hwnd: HWND) -> bool {
    unsafe {
        for attempt in 0..4 {
            if GetForegroundWindow() == hwnd {
                return true;
            }
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            if attempt >= 1 {
                // Alt の押下→離しの間に他のキーが無いのでメニューは動かない（他アプリ宛てなら無害）
                key_down(VK_MENU);
                key_up(VK_MENU);
            }
            let _ = SetForegroundWindow(hwnd);
            sleep(Duration::from_millis(200));
        }
        GetForegroundWindow() == hwnd
    }
}

/// 「フォルダを開く」のキー：Ctrl+K に続けて Ctrl+O（0.2.0：2 段階のキー。旧 Ctrl+Shift+O は外れた）。
/// ターミナルにフォーカスがあると Ctrl+K はシェルへ行くので、呼ぶ前にフォーカスをエディタかツリーへ移しておくこと
pub fn open_folder_keys() {
    chord(Mods::CTRL, VK_K);
    // 1 つ目のキーの処理（待ちの状態の設定）を待ってから 2 つ目を送る
    sleep(Duration::from_millis(150));
    chord(Mods::CTRL, VK_O);
}

/// ターミナルの表示の切り替えをメニュー［表示］→［ターミナル(M)］で行う。
/// Ctrl+@／Ctrl+Shift+@（VK_OEM_3）は 101 配列＋日本語 IME では IME の切り替えに変わって IDE に届かず、
/// 送ると利用者の IME の状態まで変えてしまうので、どの配列でも使えるこの経路を共通にする
pub fn toggle_terminal() {
    chord(Mods::ALT, VK_V);
    sleep(Duration::from_millis(300));
    tap(VK_M);
}

/// VK_OEM_3 が JIS 配列の '@' キー（走査コード 0x1A）に割り当てられているか。
/// 101 配列（走査コード 0x29＝「`」）では日本語 IME が「半角/全角」に変換するため false。
pub fn oem3_is_jis_at() -> bool {
    unsafe { MapVirtualKeyW(u32::from(VK_OEM_3.0), MAPVK_VK_TO_VSC) == 0x1A }
}

// ---------------------------------------------------------------------------------------------
// 単位 #11：退避・エラーログの試験用のメッセージ（specs/011-recovery-errlog/contracts/platform-recovery.md §3）

/// `WM_APP + 0x54`：試験用の故障（`ULIDE_PERF_READY` のときだけ IDE が受ける）。wParam 1＝UI のハンドラーの中でパニック、
/// 2＝Io のワーカーでパニックするジョブ
pub const WM_PERF_FAULT: u32 = WM_APP + 0x54;
/// `WM_APP + 0x54` の wParam：UI スレッドのパニック
#[allow(dead_code)] // E2E（011 の後続タスク）が使う
pub const FAULT_UI_PANIC: usize = 1;
/// `WM_APP + 0x54` の wParam：Io のワーカーのパニック
#[allow(dead_code)] // 同上
pub const FAULT_WORKER_PANIC: usize = 2;

/// `WM_APP + 0x54`（wParam＝`kind`）を投げる。UI のパニックはプロセスを終わらせるので、答えを待たない `PostMessage`
#[allow(dead_code)] // E2E（011 の後続タスク：E229・E232）が使う
pub fn post_perf_fault(hwnd: HWND, kind: usize) -> Result<(), String> {
    // SAFETY: 値だけのメッセージ。ウィンドウは IDE のもの
    unsafe { PostMessageW(Some(hwnd), WM_PERF_FAULT, WPARAM(kind), LPARAM(0)) }
        .map_err(|e| format!("PostMessage(WM_APP+0x54): {e}"))
}

/// `WM_QUERYENDSESSION`（wParam 0・lParam 0）を `SendMessageTimeout`（`SMTO_ABORTIFHUNG`、5 秒）で送り、
/// ウィンドウプロシージャの戻り値が TRUE（0 でない）かを返す。IDE は退避を確かめてから TRUE を返す（FR-022）。
/// 届かなかった（タイムアウト・ウィンドウなし）ときは `Err`
#[allow(dead_code)] // E2E（011 の後続タスク：E232）が使う
pub fn send_query_end_session(hwnd: HWND) -> Result<bool, String> {
    let mut res = 0usize;
    // SAFETY: 値だけのメッセージ。`res` は呼び出しの間だけ生きる
    let r = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_QUERYENDSESSION,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut res),
        )
    };
    if r.0 == 0 {
        Err("WM_QUERYENDSESSION timed out or the window is gone".into())
    } else {
        Ok(res != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_order() {
        let m = Mods {
            ctrl: true,
            shift: true,
            alt: true,
        };
        assert_eq!(m.keys(), vec![VK_CONTROL, VK_SHIFT, VK_MENU]);
        assert!(Mods::default().keys().is_empty());
        assert_eq!(Mods::CTRL_SHIFT.keys(), vec![VK_CONTROL, VK_SHIFT]);
    }

    #[test]
    fn button_flags() {
        assert_eq!(
            Button::Middle.flags(),
            (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP)
        );
        assert_eq!(Button::Right.flags().0, MOUSEEVENTF_RIGHTDOWN);
        assert_eq!(Button::Left.flags().1, MOUSEEVENTF_LEFTUP);
    }

    #[test]
    fn extended_keys() {
        assert!(is_extended(VK_RIGHT));
        assert!(is_extended(VK_DOWN));
        assert!(!is_extended(VK_RETURN));
        assert!(!is_extended(VK_F6));
    }

    #[test]
    fn abs_mapping() {
        let vs = (0, 0, 1920, 1080);
        assert_eq!(to_abs(0, 0, vs), (0, 0));
        assert_eq!(to_abs(1919, 1079, vs), (65535, 65535));
        let (x, _) = to_abs(960, 0, vs);
        assert!((32_000..33_500).contains(&x));
        // 副モニターが左にある場合（原点が負）
        assert_eq!(to_abs(-1920, 0, (-1920, 0, 3840, 1080)), (0, 0));
        // 範囲外は丸める
        assert_eq!(to_abs(5000, -5, vs), (65535, 0));
    }

    #[test]
    fn units_for_text() {
        let u = text_units("a\r\nb\t😀");
        assert_eq!(
            u,
            vec![
                Unit::Char('a' as u16),
                Unit::Enter,
                Unit::Char('b' as u16),
                Unit::Tab,
                Unit::Char(0xD83D),
                Unit::Char(0xDE00),
            ]
        );
        // か + U+3099 + 👍🏽（2 コードポイント＝4 単位）
        assert_eq!(text_units("か\u{3099}👍🏽").len(), 2 + 4);
    }

    #[test]
    fn chunks_never_split_surrogates_and_respect_max() {
        let text: String = "あ😀".repeat(100);
        let units = text_units(&text);
        let chunks = chunk_units(&units, MAX_UNITS);
        assert!(chunks.iter().all(|c| c.len() <= MAX_UNITS && !c.is_empty()));
        assert_eq!(chunks.iter().map(|c| c.len()).sum::<usize>(), units.len());
        for c in &chunks {
            // 先頭が低サロゲートで始まらず、末尾が高サロゲートで終わらない
            assert!(!matches!(c[0], Unit::Char(u) if (0xDC00..0xE000).contains(&u)));
            assert!(!matches!(c[c.len() - 1], Unit::Char(u) if (0xD800..0xDC00).contains(&u)));
        }
        // 64 単位ちょうどの文字列は 1 回
        let exact = vec![Unit::Char(0x61); 64];
        assert_eq!(chunk_units(&exact, MAX_UNITS).len(), 1);
        assert_eq!(chunk_units(&vec![Unit::Enter; 65], MAX_UNITS).len(), 2);
        assert!(chunk_units(&[], MAX_UNITS).is_empty());
    }

    #[test]
    fn unit_inputs_pairs() {
        let mut v = Vec::new();
        unit_inputs(Unit::Char(0x3042), &mut v);
        unit_inputs(Unit::Enter, &mut v);
        assert_eq!(v.len(), 4);
        unsafe {
            assert_eq!(v[0].Anonymous.ki.wScan, 0x3042);
            assert!(v[0].Anonymous.ki.dwFlags.contains(KEYEVENTF_UNICODE));
            assert!(v[1].Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP));
            assert_eq!(v[2].Anonymous.ki.wVk, VK_RETURN);
        }
    }

    #[test]
    fn dip_conversion_uses_scale() {
        assert_eq!(dip_to_screen((100, 50), 1.0, 10.0, 20.0), (110, 70));
        assert_eq!(dip_to_screen((100, 50), 1.5, 10.0, 21.0), (115, 82)); // 31.5 → 82
        assert_eq!(dip_to_screen((0, 0), 2.0, 0.25, 0.25), (1, 1)); // 0.5 → 1
    }

    #[test]
    fn perf_fault_message_is_wm_app_0x54() {
        assert_eq!(WM_PERF_FAULT, 0x8054);
        assert_eq!((FAULT_UI_PANIC, FAULT_WORKER_PANIC), (1, 2));
    }

    #[test]
    fn helpers_report_errors_for_a_missing_window() {
        // 無いウィンドウ（ハンドル 0 は「全ウィンドウ」の意味になるので使わない）
        let gone = HWND(0x7FFF_FFF0usize as *mut _);
        assert!(post_perf_fault(gone, FAULT_WORKER_PANIC).is_err());
        assert!(send_query_end_session(gone).is_err());
    }
}
