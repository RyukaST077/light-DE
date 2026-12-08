//! キー → シェルへ送るバイト列（M-032 §4.3、R-12、contracts/term-core.md §4 の KC01〜KC16）。
//!
//! OS に依存しない。仮想キーは Win32 の `VK_*` の値（`ulide-ui` の `keymap` と同じ `u16`）。
//! 文字キー（修飾なし・Shift のみ）は `WM_CHAR` で送るので `None`（KC13）。

pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21;
pub const VK_NEXT: u16 = 0x22;
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_F1: u16 = 0x70;
pub const VK_F12: u16 = 0x7B;
/// `[` のキー（US 配列）。
pub const VK_OEM_4: u16 = 0xDB;
/// `\` のキー（US 配列）。
pub const VK_OEM_5: u16 = 0xDC;
/// `]` のキー（US 配列）。
pub const VK_OEM_6: u16 = 0xDD;

const ESC: u8 = 0x1B;

/// `ESC[1;{m}X`／`ESC[{n};{m}~`／`ESC[X`（m=1 のときは修飾なしの形）。
fn csi(num: Option<u8>, m: u8, fin: u8) -> Vec<u8> {
    let mut v = vec![ESC, b'['];
    match (num, m) {
        (Some(n), 1) => v.extend_from_slice(format!("{n}").as_bytes()),
        (None, 1) => {}
        (n, m) => v.extend_from_slice(format!("{};{m}", n.unwrap_or(1)).as_bytes()),
    }
    v.push(fin);
    v
}

/// キーを押したときにシェルへ送るバイト列。送らない（IDE が処理する・`WM_CHAR` で送る）ときは `None`。
///
/// - Alt 付きは常に `None`（Alt＋英字は IDE のメニュー：M-034 §4.3）。
/// - Shift+PageUp／PageDown は `None`（スクロールバックの操作：view が処理）。
pub fn encode(vk: u16, ctrl: bool, shift: bool, alt: bool, app_cursor: bool) -> Option<Vec<u8>> {
    if alt {
        return None;
    }
    // 修飾コード（xterm）：1 + shift + 4*ctrl（alt は上で除外済み）。
    let m = 1 + u8::from(shift) + 4 * u8::from(ctrl);
    let plain = !ctrl && !shift;
    match vk {
        VK_RETURN | VK_BACK | VK_ESCAPE if !ctrl => Some(vec![match vk {
            VK_RETURN => b'\r',
            VK_BACK => 0x7F,
            _ => ESC,
        }]),
        VK_TAB if !ctrl => Some(if shift {
            csi(None, 1, b'Z')
        } else {
            vec![b'\t']
        }),
        // Ctrl＋英字（Ctrl+Shift+英字も同じ：KC15）。
        0x41..=0x5A if ctrl => Some(vec![(vk - 0x40) as u8]),
        // Ctrl+[ ／ Ctrl+\ ／ Ctrl+]（Shift 付きは `{ | }` なので送らない）。
        VK_OEM_4 | VK_OEM_5 | VK_OEM_6 if ctrl && !shift => {
            Some(vec![(vk - VK_OEM_4) as u8 + 0x1B])
        }
        VK_UP | VK_DOWN | VK_RIGHT | VK_LEFT => {
            let fin = match vk {
                VK_UP => b'A',
                VK_DOWN => b'B',
                VK_RIGHT => b'C',
                _ => b'D',
            };
            Some(if plain && app_cursor {
                vec![ESC, b'O', fin]
            } else if plain {
                csi(None, 1, fin)
            } else {
                csi(Some(1), m, fin)
            })
        }
        VK_HOME | VK_END => {
            let fin = if vk == VK_HOME { b'H' } else { b'F' };
            Some(if plain {
                csi(None, 1, fin)
            } else {
                csi(Some(1), m, fin)
            })
        }
        VK_PRIOR | VK_NEXT if shift && !ctrl => None,
        VK_INSERT | VK_DELETE | VK_PRIOR | VK_NEXT => {
            let n = match vk {
                VK_INSERT => 2,
                VK_DELETE => 3,
                VK_PRIOR => 5,
                _ => 6,
            };
            Some(csi(Some(n), m, b'~'))
        }
        // F1〜F4：`ESC O P`〜`S`（修飾付きは `ESC[1;mP`）。
        0x70..=0x73 => {
            let fin = b'P' + (vk - VK_F1) as u8;
            Some(if plain {
                vec![ESC, b'O', fin]
            } else {
                csi(Some(1), m, fin)
            })
        }
        // F5〜F9、F11、F12。IDE の F6・Shift+F6 は表（領域の移動）が先に処理し、ここへ来るのは専用ウィンドウ
        // （020 FR-007）。F10 はメニュー（KC10）。
        0x74..=0x78 | 0x7A | VK_F12 => {
            let n = match vk {
                0x74 => 15,
                0x75 => 17,
                0x76 => 18,
                0x77 => 19,
                0x78 => 20,
                0x7A => 23,
                _ => 24,
            };
            Some(csi(Some(n), m, b'~'))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ESCS: &[u8] = b"\x1b";

    fn e(vk: u16, c: bool, s: bool, a: bool, app: bool) -> Option<Vec<u8>> {
        encode(vk, c, s, a, app)
    }
    fn plain(vk: u16) -> Option<Vec<u8>> {
        e(vk, false, false, false, false)
    }
    fn some(s: &[u8]) -> Option<Vec<u8>> {
        Some(s.to_vec())
    }

    #[test]
    fn kc01_enter_back_tab_esc() {
        assert_eq!(plain(VK_RETURN), some(b"\r"));
        assert_eq!(plain(VK_BACK), some(&[0x7F]));
        assert_eq!(plain(VK_TAB), some(b"\t"));
        assert_eq!(plain(VK_ESCAPE), some(ESCS));
        assert_eq!(e(VK_RETURN, false, true, false, false), some(b"\r"));
        assert_eq!(e(VK_TAB, false, true, false, false), some(b"\x1b[Z"));
        assert_eq!(e(VK_RETURN, true, false, false, false), None);
    }

    #[test]
    fn kc02_ctrl_letters() {
        for (i, vk) in (0x41u16..=0x5A).enumerate() {
            assert_eq!(
                e(vk, true, false, false, false),
                some(&[i as u8 + 1]),
                "vk {vk:#x}"
            );
        }
        assert_eq!(e(0x43, true, false, false, false), some(&[0x03]));
    }

    #[test]
    fn kc03_ctrl_brackets() {
        assert_eq!(e(VK_OEM_4, true, false, false, false), some(&[0x1B]));
        assert_eq!(e(VK_OEM_5, true, false, false, false), some(&[0x1C]));
        assert_eq!(e(VK_OEM_6, true, false, false, false), some(&[0x1D]));
        assert_eq!(e(VK_OEM_4, false, false, false, false), None);
        assert_eq!(e(VK_OEM_4, true, true, false, false), None);
    }

    #[test]
    fn kc04_kc05_arrows() {
        for (vk, f) in [
            (VK_UP, b'A'),
            (VK_DOWN, b'B'),
            (VK_RIGHT, b'C'),
            (VK_LEFT, b'D'),
        ] {
            assert_eq!(e(vk, false, false, false, false), some(&[0x1B, b'[', f]));
            assert_eq!(e(vk, false, false, false, true), some(&[0x1B, b'O', f]));
        }
    }

    #[test]
    fn kc06_home_end() {
        assert_eq!(plain(VK_HOME), some(b"\x1b[H"));
        assert_eq!(plain(VK_END), some(b"\x1b[F"));
        assert_eq!(e(VK_HOME, false, false, false, true), some(b"\x1b[H"));
    }

    #[test]
    fn kc07_ins_del_pgup_pgdn() {
        assert_eq!(plain(VK_INSERT), some(b"\x1b[2~"));
        assert_eq!(plain(VK_DELETE), some(b"\x1b[3~"));
        assert_eq!(plain(VK_PRIOR), some(b"\x1b[5~"));
        assert_eq!(plain(VK_NEXT), some(b"\x1b[6~"));
        assert_eq!(e(VK_DELETE, true, false, false, false), some(b"\x1b[3;5~"));
    }

    #[test]
    fn kc08_f1_f4() {
        for (i, f) in b"PQRS".iter().enumerate() {
            assert_eq!(plain(VK_F1 + i as u16), some(&[0x1B, b'O', *f]));
        }
    }

    #[test]
    fn kc09_f5_to_f12() {
        let table: [(u16, &[u8]); 6] = [
            (0x74, b"\x1b[15~"),
            (0x76, b"\x1b[18~"),
            (0x77, b"\x1b[19~"),
            (0x78, b"\x1b[20~"),
            (0x7A, b"\x1b[23~"),
            (0x7B, b"\x1b[24~"),
        ];
        for (vk, want) in table {
            assert_eq!(plain(vk), some(want), "vk {vk:#x}");
        }
    }

    #[test]
    fn kc10_f6_is_encoded_and_f10_is_not() {
        assert_eq!(plain(0x75), some(b"\x1b[17~"));
        assert_eq!(e(0x75, false, true, false, false), some(b"\x1b[17;2~"));
        assert_eq!(plain(0x79), None);
    }

    #[test]
    fn kc11_modified_arrows() {
        assert_eq!(e(VK_UP, false, true, false, false), some(b"\x1b[1;2A"));
        assert_eq!(e(VK_RIGHT, true, false, false, false), some(b"\x1b[1;5C"));
        assert_eq!(e(VK_LEFT, true, true, false, true), some(b"\x1b[1;6D"));
        assert_eq!(e(VK_END, true, false, false, false), some(b"\x1b[1;5F"));
        assert_eq!(e(VK_F1, false, true, false, false), some(b"\x1b[1;2P"));
        assert_eq!(e(0x74, true, false, false, false), some(b"\x1b[15;5~"));
    }

    #[test]
    fn kc12_modifiers_alone_none() {
        for vk in [
            VK_SHIFT, VK_CONTROL, VK_MENU, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5,
        ] {
            assert_eq!(plain(vk), None);
            assert_eq!(e(vk, true, true, true, false), None);
        }
    }

    #[test]
    fn kc13_char_keys_none() {
        for vk in [0x41, 0x5A, 0x30, 0x39, VK_SPACE, 0xBA, 0xC0] {
            assert_eq!(plain(vk), None, "vk {vk:#x}");
            assert_eq!(e(vk, false, true, false, false), None, "shift vk {vk:#x}");
        }
    }

    #[test]
    fn kc14_shift_page_none() {
        assert_eq!(e(VK_PRIOR, false, true, false, false), None);
        assert_eq!(e(VK_NEXT, false, true, false, false), None);
    }

    #[test]
    fn kc15_ctrl_shift_letters() {
        for (i, vk) in (0x41u16..=0x5A).enumerate() {
            assert_eq!(e(vk, true, true, false, false), some(&[i as u8 + 1]));
        }
    }

    #[test]
    fn kc16_ctrl_digits_symbols_none() {
        for vk in [
            0x30u16, 0x31, 0x39, VK_SPACE, 0xBA, 0xBB, 0xBC, 0xBD, 0xBE, 0xBF, 0xC0,
        ] {
            assert_eq!(e(vk, true, false, false, false), None, "vk {vk:#x}");
        }
    }

    #[test]
    fn alt_is_always_none() {
        for vk in [0x41, VK_UP, VK_RETURN, VK_F1, VK_HOME, VK_DELETE] {
            assert_eq!(e(vk, false, false, true, false), None);
            assert_eq!(e(vk, true, true, true, true), None);
        }
    }
}
