//! キー・マウスのメッセージ → `KeyEvent`／`MouseEvent`（T014）。

use ulide_platform::ui::{KeyEvent, MouseButton, MouseEvent, MouseKind, PointDip};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Controls::WM_MOUSEHOVER;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_F10, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

// WM_MOUSEMOVE 等の wParam のフラグ（MK_*。SystemServices の feature を増やさないよう直接書く）
const MK_LBUTTON: usize = 0x0001;
const MK_RBUTTON: usize = 0x0002;
const MK_SHIFT: usize = 0x0004;
const MK_CONTROL: usize = 0x0008;
const MK_MBUTTON: usize = 0x0010;

fn key_down_now(vk: u16) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

/// lParam bit 30 ＝ 直前もキーが押されていた（オートリピート）。
pub(crate) fn is_repeat(lp: isize) -> bool {
    (lp >> 30) & 1 != 0
}

/// 状態の取得を除いた組み立て（テスト用に分離）。
pub(crate) fn key_from_parts(wp: usize, lp: isize, ctrl: bool, shift: bool, alt: bool) -> KeyEvent {
    KeyEvent {
        vk: (wp & 0xFFFF) as u16,
        ctrl,
        shift,
        alt,
        repeat: is_repeat(lp),
        composing: false,
    }
}

/// `WM_KEYDOWN`／`WM_SYSKEYDOWN`／`WM_KEYUP`／`WM_SYSKEYUP` の wParam・lParam から。
pub(crate) fn key_event(wp: WPARAM, lp: LPARAM) -> KeyEvent {
    key_from_parts(
        wp.0,
        lp.0,
        key_down_now(VK_CONTROL.0),
        key_down_now(VK_SHIFT.0),
        key_down_now(VK_MENU.0),
    )
}

/// Alt・F10 は `key_down`／`key_up` の戻り値に関わらず処理済みにする
/// （`DefWindowProcW` に渡すとシステムメニューのモードに入るため）。
pub(crate) fn always_handled(vk: u16) -> bool {
    vk == VK_MENU.0 || vk == VK_F10.0
}

/// lParam の下位・上位 16 ビットを符号付きで取り出す（キャプチャ中は負の座標が来る）。
pub(crate) fn lparam_point(lp: isize) -> (i32, i32) {
    (
        (lp & 0xFFFF) as u16 as i16 as i32,
        ((lp >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

/// px → DIP。
pub(crate) fn point_dip(x: i32, y: i32, scale: f32) -> PointDip {
    PointDip {
        x: x as f32 / scale,
        y: y as f32 / scale,
    }
}

/// マウスのメッセージ → `MouseEvent`。対象外のメッセージは None。
/// `Move` の `button` は、押されているボタン（左→右→中の順）。無ければ Left。
pub(crate) fn mouse_event(msg: u32, wp: WPARAM, lp: LPARAM, scale: f32) -> Option<MouseEvent> {
    let (kind, button) = match msg {
        WM_LBUTTONDOWN => (MouseKind::Down, MouseButton::Left),
        WM_LBUTTONUP => (MouseKind::Up, MouseButton::Left),
        WM_LBUTTONDBLCLK => (MouseKind::DoubleClick, MouseButton::Left),
        WM_RBUTTONDOWN => (MouseKind::Down, MouseButton::Right),
        WM_RBUTTONUP => (MouseKind::Up, MouseButton::Right),
        WM_RBUTTONDBLCLK => (MouseKind::DoubleClick, MouseButton::Right),
        WM_MBUTTONDOWN => (MouseKind::Down, MouseButton::Middle),
        WM_MBUTTONUP => (MouseKind::Up, MouseButton::Middle),
        WM_MBUTTONDBLCLK => (MouseKind::DoubleClick, MouseButton::Middle),
        WM_MOUSEMOVE => (MouseKind::Move, move_button(wp.0)),
        // lParam はクライアント座標、wParam は MK_* のフラグ（WM_MOUSEMOVE と同じ形）
        WM_MOUSEHOVER => (MouseKind::Hover, MouseButton::Left),
        _ => return None,
    };
    let (x, y) = lparam_point(lp.0);
    Some(MouseEvent {
        kind,
        button,
        pos: point_dip(x, y, scale),
        ctrl: wp.0 & MK_CONTROL != 0,
        shift: wp.0 & MK_SHIFT != 0,
        time_ms: message_time(),
    })
}

/// `WM_MOUSELEAVE` → `Leave`。lParam・wParam は 0 なので、`pos` は最後に見た位置を呼び出し側が渡す。
pub(crate) fn leave_event(pos: PointDip, time_ms: u32) -> MouseEvent {
    MouseEvent {
        kind: MouseKind::Leave,
        button: MouseButton::Left,
        pos,
        ctrl: false,
        shift: false,
        time_ms,
    }
}

fn move_button(wp: usize) -> MouseButton {
    if wp & MK_RBUTTON != 0 && wp & MK_LBUTTON == 0 {
        MouseButton::Right
    } else if wp & MK_MBUTTON != 0 && wp & (MK_LBUTTON | MK_RBUTTON) == 0 {
        MouseButton::Middle
    } else {
        MouseButton::Left
    }
}

/// IME が処理中のキー（`VK_PROCESSKEY`）。エディタには渡さない（R-08）。
pub(crate) const VK_PROCESSKEY: u16 = 0xE5;

pub(crate) fn is_process_key(vk: u16) -> bool {
    vk == VK_PROCESSKEY
}

/// `WM_CHAR` の 1 コードユニットの処理（サロゲートの結合）。`high`＝保持中の上位サロゲート。
/// 戻り値＝(次に保持する上位サロゲート, 渡す文字)。0x20 未満・0x7F・対にならないサロゲートは捨てる（R-08）。
pub(crate) fn assemble_char(high: Option<u16>, unit: u16) -> (Option<u16>, Option<char>) {
    match unit {
        0xD800..=0xDBFF => (Some(unit), None),
        0xDC00..=0xDFFF => {
            let c =
                high.map(|h| 0x10000 + (((h as u32) - 0xD800) << 10) + ((unit as u32) - 0xDC00));
            (None, c.and_then(char::from_u32))
        }
        0x00..=0x1F | 0x7F => (None, None),
        _ => (None, char::from_u32(unit as u32)),
    }
}

/// `WM_MOUSEWHEEL`／`WM_MOUSEHWHEEL` の wParam の上位 16 ビット（符号付き。1 ノッチ＝120）。
pub(crate) fn wheel_delta(wp: usize) -> i16 {
    ((wp >> 16) & 0xFFFF) as u16 as i16
}

/// ホイールのメッセージ → `MouseEvent`。`pos`＝クライアント座標の DIP（lParam は画面座標なので、
/// 呼び出し側が `ScreenToClient` で変換してから渡す）。Shift＋縦ホイールは横（R-09）。
pub(crate) fn wheel_event(msg: u32, wp: usize, pos: PointDip, time_ms: u32) -> MouseEvent {
    let shift = wp & MK_SHIFT != 0;
    MouseEvent {
        kind: MouseKind::Wheel {
            delta: wheel_delta(wp),
            horizontal: msg == WM_MOUSEHWHEEL || shift,
        },
        button: MouseButton::Middle,
        pos,
        ctrl: wp & MK_CONTROL != 0,
        shift,
        time_ms,
    }
}

/// 現在のメッセージの時刻（ms）。
pub(crate) fn message_time() -> u32 {
    unsafe { GetMessageTime() as u32 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;

    #[test]
    fn key_parts() {
        let e = key_from_parts(0x41, 1 << 30, true, false, true);
        assert_eq!(e.vk, 0x41);
        assert!(e.ctrl && !e.shift && e.alt && e.repeat && !e.composing);
        let e = key_from_parts(0x41, 1, false, false, false);
        assert!(!e.repeat);
    }

    #[test]
    fn alt_and_f10_always_handled() {
        assert!(always_handled(VK_MENU.0));
        assert!(always_handled(VK_F10.0));
        assert!(!always_handled(0x73)); // F4
        assert!(!always_handled(0x20)); // Space
    }

    #[test]
    fn lparam_is_signed() {
        assert_eq!(lparam_point(0x0014_000A), (10, 20));
        let lp = (((-5i16) as u16 as isize) << 16) | ((-3i16) as u16 as isize);
        assert_eq!(lparam_point(lp), (-3, -5));
    }

    #[test]
    fn mouse_conversion() {
        let lp = LPARAM((60 << 16) | 30);
        let e = mouse_event(WM_LBUTTONDOWN, WPARAM(MK_LBUTTON | MK_SHIFT), lp, 1.5).unwrap();
        assert_eq!(e.kind, MouseKind::Down);
        assert_eq!(e.button, MouseButton::Left);
        assert_eq!(e.pos, PointDip { x: 20.0, y: 40.0 });
        assert!(e.shift && !e.ctrl);
        let e = mouse_event(WM_LBUTTONDBLCLK, WPARAM(0), lp, 1.0).unwrap();
        assert_eq!(e.kind, MouseKind::DoubleClick);
        let e = mouse_event(WM_MOUSEMOVE, WPARAM(MK_RBUTTON), lp, 1.0).unwrap();
        assert_eq!((e.kind, e.button), (MouseKind::Move, MouseButton::Right));
        let e = mouse_event(WM_MOUSEMOVE, WPARAM(0), lp, 1.0).unwrap();
        assert_eq!(e.button, MouseButton::Left);
        assert!(mouse_event(WM_PAINT, WPARAM(0), lp, 1.0).is_none());
        // WM_MOUSELEAVE は座標を持たないので mouse_event の対象外（leave_event を使う）
        assert!(mouse_event(WM_MOUSELEAVE, WPARAM(0), LPARAM(0), 1.0).is_none());
    }

    #[test]
    fn hover_conversion() {
        let lp = LPARAM((60 << 16) | 30);
        let e = mouse_event(WM_MOUSEHOVER, WPARAM(MK_CONTROL), lp, 1.5).unwrap();
        assert_eq!((e.kind, e.button), (MouseKind::Hover, MouseButton::Left));
        assert_eq!(e.pos, PointDip { x: 20.0, y: 40.0 });
        assert!(e.ctrl && !e.shift);
    }

    #[test]
    fn leave_conversion() {
        let p = PointDip { x: 7.0, y: 9.0 };
        let e = leave_event(p, 55);
        assert_eq!(
            (e.kind, e.button, e.pos),
            (MouseKind::Leave, MouseButton::Left, p)
        );
        assert!(!e.ctrl && !e.shift);
        assert_eq!(e.time_ms, 55);
    }
    #[test]
    fn char_assembly() {
        // 通常の文字
        assert_eq!(assemble_char(None, 'a' as u16), (None, Some('a')));
        assert_eq!(assemble_char(None, 'あ' as u16), (None, Some('あ')));
        // 制御文字（Enter・Tab・BackSpace・Ctrl+英字・DEL）は捨てる。空白は渡す
        for u in [0x00u16, 0x08, 0x09, 0x0D, 0x1A, 0x1F, 0x7F] {
            assert_eq!(assemble_char(None, u), (None, None), "{u:#x}");
        }
        assert_eq!(assemble_char(None, 0x20), (None, Some(' ')));
        // 😀 = U+1F600 = D83D DE00
        let (h, c) = assemble_char(None, 0xD83D);
        assert_eq!((h, c), (Some(0xD83D), None));
        assert_eq!(assemble_char(h, 0xDE00), (None, Some('😀')));
        // 上位サロゲートの後に通常の文字：上位は捨てて文字は渡す
        assert_eq!(assemble_char(Some(0xD83D), 'x' as u16), (None, Some('x')));
        // 上位サロゲートの後に制御文字：どちらも渡さない
        assert_eq!(assemble_char(Some(0xD83D), 0x0D), (None, None));
        // 上位が 2 連続：後のほうを保持
        assert_eq!(assemble_char(Some(0xD83D), 0xD83E), (Some(0xD83E), None));
        // 単独の下位サロゲートは捨てる
        assert_eq!(assemble_char(None, 0xDE00), (None, None));
    }

    #[test]
    fn process_key_is_recognised() {
        assert!(is_process_key(0xE5));
        assert!(!is_process_key(0x41));
    }

    #[test]
    fn wheel_conversion() {
        // 1 ノッチ上（+120）、Ctrl 押下
        let wp = (120usize << 16) | MK_CONTROL;
        let p = PointDip { x: 5.0, y: 6.0 };
        let e = wheel_event(WM_MOUSEWHEEL, wp, p, 77);
        assert_eq!(
            e.kind,
            MouseKind::Wheel {
                delta: 120,
                horizontal: false
            }
        );
        assert_eq!(
            (e.button, e.pos, e.ctrl, e.shift, e.time_ms),
            (MouseButton::Middle, p, true, false, 77)
        );
        // 下（-120：上位 16 ビットは 0xFF88）＋ Shift → 横
        let wp = (((-120i16) as u16 as usize) << 16) | MK_SHIFT;
        let e = wheel_event(WM_MOUSEWHEEL, wp, p, 0);
        assert_eq!(
            e.kind,
            MouseKind::Wheel {
                delta: -120,
                horizontal: true
            }
        );
        assert!(e.shift);
        // 横ホイール（Shift なし）
        let e = wheel_event(WM_MOUSEHWHEEL, 120usize << 16, p, 0);
        assert_eq!(
            e.kind,
            MouseKind::Wheel {
                delta: 120,
                horizontal: true
            }
        );
        assert_eq!(wheel_delta(0xFFFF_0000), -1);
        assert_eq!(wheel_delta(0x0001_FFFF), 1);
    }

    #[test]
    fn wheel_position_from_screen_point() {
        // lParam（画面座標）は符号付き 16 ビット：負の座標（副モニター）も正しく読める
        let lp = (((-30i16) as u16 as isize) << 16) | ((-1900i16) as u16 as isize);
        assert_eq!(lparam_point(lp), (-1900, -30));
        assert_eq!(point_dip(300, 150, 1.5), PointDip { x: 200.0, y: 100.0 });
    }
}
