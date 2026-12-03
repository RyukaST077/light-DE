//! attr：色・属性・属性の表（data-model §2.1、M-017 §5、R-09）。
//!
//! - [`Color`]・[`Attr`]：SGR の結果（BRL-014 の範囲：16／256／RGB、太字、下線、反転）。
//! - [`PackedAttr`]：属性を 8 バイトにしたもの（スクロールバックの行・属性の表のキー）。
//! - [`AttrTable`]：画面のセルが持つ属性の番号（`u16`）の表。番号 0＝既定。最大 [`ATTRS_MAX`]。

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// 属性の表の最大の種類数（番号 0 を含む）。仮置き M-36。
pub const ATTRS_MAX: usize = 4_096;

/// 色。`Indexed(0..=15)` はテーマの `term_ansi`、`16..=255` は 256 色の表（描画側が解決する）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// セルの属性（SGR の結果）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Attr {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
}

const KIND_SHIFT: u32 = 24;
const COLOR_BITS: u32 = 26;
const COLOR_MASK: u64 = (1 << COLOR_BITS) - 1;
const BG_SHIFT: u32 = COLOR_BITS;
const BOLD_BIT: u64 = 1 << 52;
const UNDERLINE_BIT: u64 = 1 << 53;
const INVERSE_BIT: u64 = 1 << 54;

fn pack_color(c: Color) -> u64 {
    match c {
        Color::Default => 0,
        Color::Indexed(n) => (1 << KIND_SHIFT) | u64::from(n),
        Color::Rgb(r, g, b) => {
            (2 << KIND_SHIFT) | (u64::from(r) << 16) | (u64::from(g) << 8) | u64::from(b)
        }
    }
}

fn unpack_color(bits: u64) -> Color {
    let v = (bits & 0x00ff_ffff) as u32;
    match (bits >> KIND_SHIFT) & 0b11 {
        1 => Color::Indexed(v as u8),
        2 => Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8),
        _ => Color::Default,
    }
}

/// [`Attr`] を 64 ビットにしたもの。fg：種類 2 ビット＋24 ビット（26 ビット）、bg：同じ（26 ビット）、
/// 太字・下線・反転の 3 ビット。既定の属性は 0。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PackedAttr(u64);

impl PackedAttr {
    pub const DEFAULT: PackedAttr = PackedAttr(0);

    pub fn pack(a: &Attr) -> PackedAttr {
        let mut v = pack_color(a.fg) | (pack_color(a.bg) << BG_SHIFT);
        if a.bold {
            v |= BOLD_BIT;
        }
        if a.underline {
            v |= UNDERLINE_BIT;
        }
        if a.inverse {
            v |= INVERSE_BIT;
        }
        PackedAttr(v)
    }

    pub fn unpack(self) -> Attr {
        let v = self.0;
        Attr {
            fg: unpack_color(v & COLOR_MASK),
            bg: unpack_color((v >> BG_SHIFT) & COLOR_MASK),
            bold: v & BOLD_BIT != 0,
            underline: v & UNDERLINE_BIT != 0,
            inverse: v & INVERSE_BIT != 0,
        }
    }

    pub fn bits(self) -> u64 {
        self.0
    }

    pub fn from_bits(bits: u64) -> PackedAttr {
        PackedAttr(bits)
    }

    /// 空白のセルでも目に見える属性か（既定でない背景・反転・下線）。行末の空白を除くかどうかの判定に使う。
    pub fn blank_visible(self) -> bool {
        (self.0 >> BG_SHIFT) & COLOR_MASK != 0 || self.0 & (UNDERLINE_BIT | INVERSE_BIT) != 0
    }
}

impl Attr {
    pub fn pack(&self) -> PackedAttr {
        PackedAttr::pack(self)
    }
}

/// `PackedAttr`（u64）用の軽いハッシュ（属性の切り替えのたびに引くので SipHash を避ける）。
#[derive(Default)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

type Index = HashMap<PackedAttr, u16, BuildHasherDefault<IdHasher>>;

/// 属性の表。番号 0＝既定（常に生きている）。番号は `u16`、最大 [`ATTRS_MAX`] 種類。
/// 満杯のとき、参照されていない番号を [`AttrTable::gc`] で回収する（参照の有無は呼び出し側が知っている）。
pub struct AttrTable {
    packed: Vec<PackedAttr>,
    index: Index,
    /// 回収されて空いた番号（再利用する）。
    free: Vec<u16>,
}

impl Default for AttrTable {
    fn default() -> Self {
        AttrTable::new()
    }
}

impl AttrTable {
    pub fn new() -> AttrTable {
        let mut index = Index::default();
        index.insert(PackedAttr::DEFAULT, 0);
        AttrTable {
            packed: vec![PackedAttr::DEFAULT],
            index,
            free: Vec::new(),
        }
    }

    /// 生きている番号の数（既定を含む）。
    pub fn len(&self) -> usize {
        self.packed.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// 番号から属性。範囲外・回収済みの番号は呼び出し側の誤りだが、パニックせず既定を返す。
    pub fn get(&self, id: u16) -> PackedAttr {
        self.packed
            .get(usize::from(id))
            .copied()
            .unwrap_or(PackedAttr::DEFAULT)
    }

    pub fn attr(&self, id: u16) -> Attr {
        self.get(id).unpack()
    }

    /// 属性の番号を返す（無ければ登録）。満杯なら `None`（回収は呼び出し側：[`AttrTable::gc`]）。
    pub fn intern(&mut self, p: PackedAttr) -> Option<u16> {
        if let Some(&id) = self.index.get(&p) {
            return Some(id);
        }
        let id = if let Some(id) = self.free.pop() {
            self.packed[usize::from(id)] = p;
            id
        } else if self.packed.len() < ATTRS_MAX {
            self.packed.push(p);
            (self.packed.len() - 1) as u16
        } else {
            return None;
        };
        self.index.insert(p, id);
        Some(id)
    }

    /// 参照されていない番号（`used(id) == false`、番号 0 を除く）を回収して空ける。回収した数を返す。
    pub fn gc(&mut self, used: impl Fn(u16) -> bool) -> usize {
        let mut freed = 0;
        for id in 1..self.packed.len() {
            let id16 = id as u16;
            // 生きている番号だけ（回収済みの番号は index から外れている）
            if self.index.get(&self.packed[id]) == Some(&id16) && !used(id16) {
                self.index.remove(&self.packed[id]);
                self.free.push(id16);
                freed += 1;
            }
        }
        freed
    }

    /// 満杯なら 1 回だけ回収し、それでも入らなければ既定（0）を返す。パニックしない（GR08）。
    pub fn intern_gc(&mut self, p: PackedAttr, used: impl Fn(u16) -> bool) -> u16 {
        if let Some(id) = self.intern(p) {
            return id;
        }
        self.gc(used);
        self.intern(p).unwrap_or(0)
    }

    /// メモリの見積もり（バイト）。
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<AttrTable>()
            + self.packed.capacity() * std::mem::size_of::<PackedAttr>()
            + self.index.capacity() * (std::mem::size_of::<PackedAttr>() + 2 + 1)
            + self.free.capacity() * 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(n: u32) -> PackedAttr {
        PackedAttr::pack(&Attr {
            fg: Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8),
            ..Attr::default()
        })
    }

    #[test]
    fn pack_unpack_roundtrip() {
        let table = [
            Attr::default(),
            Attr {
                fg: Color::Indexed(1),
                ..Attr::default()
            },
            Attr {
                fg: Color::Indexed(255),
                bg: Color::Indexed(0),
                ..Attr::default()
            },
            Attr {
                fg: Color::Rgb(1, 2, 3),
                bg: Color::Rgb(255, 255, 255),
                bold: true,
                underline: true,
                inverse: true,
            },
            Attr {
                bg: Color::Rgb(9, 9, 9),
                ..Attr::default()
            },
            Attr {
                bold: true,
                ..Attr::default()
            },
            Attr {
                underline: true,
                ..Attr::default()
            },
            Attr {
                inverse: true,
                ..Attr::default()
            },
        ];
        for a in table {
            assert_eq!(PackedAttr::pack(&a).unpack(), a, "{a:?}");
        }
        assert_eq!(PackedAttr::pack(&Attr::default()), PackedAttr::DEFAULT);
        assert_eq!(PackedAttr::DEFAULT.bits(), 0);
    }

    #[test]
    fn blank_visible_table() {
        let table = [
            (Attr::default(), false),
            (
                Attr {
                    fg: Color::Indexed(1),
                    ..Attr::default()
                },
                false,
            ),
            (
                Attr {
                    bold: true,
                    ..Attr::default()
                },
                false,
            ),
            (
                Attr {
                    bg: Color::Indexed(4),
                    ..Attr::default()
                },
                true,
            ),
            (
                Attr {
                    inverse: true,
                    ..Attr::default()
                },
                true,
            ),
            (
                Attr {
                    underline: true,
                    ..Attr::default()
                },
                true,
            ),
        ];
        for (a, want) in table {
            assert_eq!(a.pack().blank_visible(), want, "{a:?}");
        }
    }

    #[test]
    fn intern_is_stable_and_default_is_zero() {
        let mut t = AttrTable::new();
        assert_eq!(t.intern(PackedAttr::DEFAULT), Some(0));
        let a = t.intern(rgb(1)).unwrap();
        assert_eq!(a, 1);
        assert_eq!(t.intern(rgb(1)), Some(a));
        assert_eq!(t.get(a), rgb(1));
        assert_eq!(t.len(), 2);
    }

    /// GR08：属性の表が満杯（4,097 種目）→ 参照されていない番号を回収、それも無ければ既定（パニックしない）。
    #[test]
    fn gr08_full_table_reclaims_unused_then_falls_back_to_default() {
        let mut t = AttrTable::new();
        for n in 1..ATTRS_MAX as u32 {
            assert!(t.intern(rgb(n)).is_some(), "{n}");
        }
        assert_eq!(t.len(), ATTRS_MAX);
        let extra = rgb(0xff_ffff);
        assert_eq!(t.intern(extra), None, "4,097 種目は入らない");

        // すべて参照中 → 回収できず既定（0）
        assert_eq!(t.intern_gc(extra, |_| true), 0);
        assert_eq!(t.len(), ATTRS_MAX);

        // 参照されているのは番号 < 10 だけ → 回収して入る
        let id = t.intern_gc(extra, |id| id < 10);
        assert!(id >= 10 && usize::from(id) < ATTRS_MAX, "{id}");
        assert_eq!(t.get(id), extra);
        // 参照中の番号は壊れていない
        for n in 1..10u16 {
            assert_eq!(t.get(n), rgb(u32::from(n)));
        }
        // 回収後も同じ属性は同じ番号、番号 0 は常に既定
        assert_eq!(t.intern(extra), Some(id));
        assert_eq!(t.get(0), PackedAttr::DEFAULT);
        // 空いた番号が再利用できる（満杯の後でも続けて入る）
        assert!(t.intern(rgb(0xab_cdef)).is_some());
    }

    #[test]
    fn gc_never_frees_zero_and_reports_count() {
        let mut t = AttrTable::new();
        for n in 1..=5 {
            t.intern(rgb(n));
        }
        assert_eq!(t.gc(|_| false), 5);
        assert_eq!(t.len(), 1);
        assert_eq!(t.gc(|_| false), 0, "回収済みを二重に回収しない");
        // 回収後の番号が再利用される
        let id = t.intern(rgb(100)).unwrap();
        assert!((1..=5).contains(&id));
    }
}
