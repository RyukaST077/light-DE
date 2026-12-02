//! DirectWrite のテキスト（T011、単位 #2 の T009）。phase0 の `GdiTextRenderer`・`init_dwrite` を移植し、
//! レイアウトのキャッシュ（推定コストの合計が上限を超えたら古い順に破棄：M-11）と、
//! エディタのテキスト形式・`TextShaper`（描画の外でも使える整形）を足したもの。
//!
//! `TextEngine` は `Rc<RefCell<..>>` で `GdiRenderer` と `Win32Window` が共有する（UI スレッド専用）。
//! 借用は 1 回の呼び出しの間だけにし、`IDWriteTextLayout::Draw` の前に必ず外す。

use crate::perf::{Count, Stage, prof_count, prof_time};
use std::borrow::Borrow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::hash::Hash;
use std::rc::Rc;

use ulide_platform::ui::{
    ColorRun, FontMetrics, FontRole, LayoutHandle, LayoutKey, ShapedLine, SizeDip, TextShaper,
};
use windows::Win32::Foundation::{COLORREF, DWRITE_E_NOCOLOR, E_FAIL};
use windows::Win32::Graphics::DirectWrite::*;
use windows_core::{
    BOOL, Error, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, Ref, Result, implement, interface, w,
};

use crate::render::scale_of;

/// `FontRole::Ui`＝Segoe UI 9 pt（12 DIP）。
const UI_FONT_DIP: f32 = 12.0;
/// `FontRole::Editor`＝11 pt（14.6667 DIP）。
const EDITOR_FONT_DIP: f32 = 11.0 * 96.0 / 72.0;
/// レイアウトの最大幅・高さ（折り返さないので位置合わせにも効かない大きめの値）。
const LAYOUT_MAX_W: f32 = 100_000.0;
const LAYOUT_MAX_H: f32 = 1_000.0;
/// レイアウトのキャッシュ上限の合計（推定バイト数。M-11）。
pub(crate) const CACHE_CAP_BYTES: usize = 4 * 1024 * 1024;
/// 内訳：Ui の文字列キー 1 MB・Editor の文字列キー（`draw_text`）512 KB・行のキー（`shape_line`）残り。
const UI_STR_CAP: usize = 1024 * 1024;
const EDITOR_STR_CAP: usize = 512 * 1024;
const KEYED_CAP: usize = CACHE_CAP_BYTES - UI_STR_CAP - EDITOR_STR_CAP;
const ROLES: usize = 2;
/// スタックに置くクラスタ情報の個数（超える行だけヒープ）。
const STACK_CLUSTERS: usize = 256;
/// メトリクスが取れなかったときの設計値（Consolas に近い）。
const FALLBACK_DESIGN: DesignMetrics = DesignMetrics {
    upem: 2048,
    ascent: 1670,
    descent: 626,
    line_gap: 0,
};

/// 0xRRGGBB → COLORREF（0x00BBGGRR）。
pub(crate) fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF))
}

pub(crate) fn colorref_f(c: &DWRITE_COLOR_F) -> COLORREF {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(ch(c.r) | (ch(c.g) << 8) | (ch(c.b) << 16))
}

/// レイアウト 1 個の推定コスト（バイト）：`256 + 64 × 文字数`（UTF-16 単位）。
pub(crate) fn layout_cost(utf16_len: usize) -> usize {
    256 + 64 * utf16_len
}

fn role_slot(font: FontRole) -> usize {
    match font {
        FontRole::Ui => 0,
        FontRole::Editor => 1,
    }
}

// ---------------------------------------------------------------------------
// 純粋な補助（単体テスト対象）

/// フォントのデザイン単位のメトリクス（`DWRITE_FONT_METRICS` の必要な分）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DesignMetrics {
    pub upem: u16,
    pub ascent: u16,
    pub descent: u16,
    pub line_gap: i16,
}

/// DIP を、その DPI の物理ピクセル（最低 1 px）に丸めて DIP に戻す（R-07）。
pub(crate) fn snap_dip(dip: f32, dpi: u32) -> f32 {
    let s = scale_of(dpi);
    (dip * s).round().max(1.0) / s
}

/// (行の高さ, アセント)（DIP）。どちらも現在の DPI の物理ピクセルに丸める。
pub(crate) fn scaled_line_metrics(d: &DesignMetrics, size_dip: f32, dpi: u32) -> (f32, f32) {
    let k = size_dip / d.upem.max(1) as f32;
    let total = (d.ascent as f32 + d.descent as f32 + d.line_gap.max(0) as f32) * k;
    (snap_dip(total, dpi), snap_dip(d.ascent as f32 * k, dpi))
}

/// クラスタ列（UTF-16 の長さ, 幅 DIP）→ `stops`（(UTF-8 オフセット, x DIP)）。
/// 0 と末尾を含む。UTF-16 → UTF-8 の変換は 1 回の走査で行う。空のテキストは `[(0, 0.0)]`。
pub(crate) fn stops_from_clusters(
    text: &str,
    clusters: impl Iterator<Item = (u16, f32)>,
    width: f32,
) -> Vec<(u32, f32)> {
    let mut stops = Vec::with_capacity(text.len().min(1024) + 2);
    stops.push((0u32, 0.0f32));
    let mut chars = text.char_indices();
    let (mut u16_done, mut u16_target) = (0usize, 0usize);
    let mut x = 0.0f32;
    let mut byte = 0usize;
    for (len, w) in clusters {
        if len == 0 {
            continue;
        }
        u16_target += len as usize;
        x += w;
        while u16_done < u16_target
            && let Some((i, c)) = chars.next()
        {
            u16_done += c.len_utf16();
            byte = i + c.len_utf8();
        }
        if stops.last().is_some_and(|s| s.0 as usize != byte) {
            stops.push((byte as u32, x));
        }
    }
    if byte != text.len() {
        // クラスタが全体を覆っていない（通常は起きない）：末尾を足す
        stops.push((text.len() as u32, width.max(x)));
    }
    stops
}

// ---------------------------------------------------------------------------
// キャッシュ

/// `order` に残る古い印（同じキーを入れ直した分）がこれを超えたら詰める（償却 O(1)）。
const STALE_SLACK: usize = 32;

/// 挿入順（古い順）に破棄するキャッシュ。コストの合計が `cap` を超えたら、直前に入れたもの以外を古い順に捨てる。
///
/// 同じキーを入れ直すと古い値はその場で捨てる（解放する）。`order` の古い印は消さずに残し
/// （通し番号が `map` と違えば古い）、破棄のときに読み飛ばす。古い印が増えたら `order` を詰める。
/// どちらも挿入 1 回あたり償却 O(1)（M-11、PO 判断 2026-11-30）。
pub(crate) struct FifoCache<K: Eq + Hash + Clone, V> {
    /// キー → (値, コスト, 入れたときの通し番号)
    map: HashMap<K, (V, usize, u64)>,
    /// 挿入順の (キー, 通し番号)。通し番号が `map` と違うものは入れ直す前の古い印
    order: VecDeque<(K, u64)>,
    seq: u64,
    total: usize,
    cap: usize,
}

impl<K: Eq + Hash + Clone, V> FifoCache<K, V> {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            seq: 0,
            total: 0,
            cap,
        }
    }

    pub(crate) fn get_ref<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(key).map(|(v, _, _)| v)
    }

    pub(crate) fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get_mut(key).map(|(v, _, _)| v)
    }

    /// 入れる（同じキーがあれば置き換えて、古い値を捨てる）。
    pub(crate) fn insert(&mut self, key: K, value: V, cost: usize) {
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        if let Some((_, old, _)) = self.map.insert(key.clone(), (value, cost, seq)) {
            // 古い値はここで drop される。`order` の古い印は破棄・詰めるときに読み飛ばす
            self.total -= old;
        }
        self.total += cost;
        self.order.push_back((key, seq));
        while self.total > self.cap && self.map.len() > 1 {
            // map に 2 個以上あれば、直前に入れたものより前に生きている印が必ずある
            let Some((oldest, s)) = self.order.pop_front() else {
                break;
            };
            if self.map.get(&oldest).is_some_and(|e| e.2 == s)
                && let Some((_, c, _)) = self.map.remove(&oldest)
            {
                self.total -= c;
            }
        }
        if self.order.len() > 2 * self.map.len() + STALE_SLACK {
            self.retain(|_| true);
        }
    }

    /// `keep` が false のものを捨てる（順序は保つ）。古い印もここで消える。
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        let map = &mut self.map;
        let total = &mut self.total;
        self.order.retain(|(k, s)| {
            if !map.get(k).is_some_and(|e| e.2 == *s) {
                return false;
            }
            if keep(k) {
                return true;
            }
            if let Some((_, c, _)) = map.remove(k) {
                *total -= c;
            }
            false
        });
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.total = 0;
    }

    #[cfg(test)]
    pub(crate) fn total(&self) -> usize {
        self.total
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    pub(crate) fn order_len(&self) -> usize {
        self.order.len()
    }
}

/// 行のレイアウトのキャッシュのキー：`LayoutKey` から `revision` を除いた「同じ行」の枠。
/// 同じ枠に新しいレイアウトを入れると古いものを置き換えて捨てる（同じ行の古い revision を
/// 上限まで溜めない：M-11、PO 判断 2026-11-30）。レイアウトはテキストと役割だけで決まるので、
/// 当たりの判定は枠・役割・テキストで行う（revision は見ない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct LayoutSlot {
    owner: u32,
    line: u64,
}

impl From<&LayoutKey> for LayoutSlot {
    fn from(k: &LayoutKey) -> Self {
        Self {
            owner: k.owner,
            line: k.line,
        }
    }
}

/// `shape_line` のキャッシュの値：描画用のレイアウトと、返す整形結果
/// （`line.handle.text` が「同じテキストか」の判定に使う元のテキスト）。
struct CachedLine {
    layout: IDWriteTextLayout,
    line: ShapedLine,
    /// このレイアウトに最後に設定した色の範囲の FNV-1a（`runs_hash`）。作り直したレイアウトは空の範囲の値から始まる
    runs_hash: u64,
}

// ---------------------------------------------------------------------------
// テキストエンジン

/// 1 つの役割（Ui／Editor）のテキスト形式と測定値。
struct FontSlot {
    format: IDWriteTextFormat,
    design: DesignMetrics,
    size_dip: f32,
    /// 行の高さ・アセントは DPI ごとに更新する。幅は DIP なので DPI に依らない
    metrics: FontMetrics,
    /// Editor：行の高さを一様にする（代替フォントで高さが変わらないように）
    uniform: bool,
}

impl FontSlot {
    /// DPI に依存する値（行の高さ・アセント）を更新し、`uniform` なら書式に反映する。
    fn apply_dpi(&mut self, dpi: u32) -> Result<()> {
        let (line_h, ascent) = scaled_line_metrics(&self.design, self.size_dip, dpi);
        self.metrics.line_h = line_h;
        self.metrics.ascent = ascent;
        if self.uniform {
            unsafe {
                self.format
                    .SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line_h, ascent)?;
            }
        }
        Ok(())
    }
}

/// システムフォントコレクションでのファミリーの番号（無ければ None）。
fn find_family(collection: &IDWriteFontCollection, name: PCWSTR) -> Option<u32> {
    let (mut index, mut exists) = (0u32, BOOL(0));
    unsafe { collection.FindFamilyName(name, &mut index, &mut exists) }.ok()?;
    exists.as_bool().then_some(index)
}

fn design_metrics(collection: &IDWriteFontCollection, name: PCWSTR) -> Option<DesignMetrics> {
    let index = find_family(collection, name)?;
    unsafe {
        let family = collection.GetFontFamily(index).ok()?;
        let font = family
            .GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )
            .ok()?;
        let mut m = DWRITE_FONT_METRICS::default();
        font.GetMetrics(&mut m);
        (m.designUnitsPerEm != 0).then_some(DesignMetrics {
            upem: m.designUnitsPerEm,
            ascent: m.ascent,
            descent: m.descent,
            line_gap: m.lineGap,
        })
    }
}

/// 一時的なレイアウトの幅（末尾の空白を含む）。
fn text_width(factory: &IDWriteFactory2, format: &IDWriteTextFormat, s: &str) -> Result<f32> {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let layout = factory.CreateTextLayout(&wide, format, LAYOUT_MAX_W, LAYOUT_MAX_H)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        Ok(m.widthIncludingTrailingWhitespace)
    }
}

fn make_slot(
    factory: &IDWriteFactory2,
    collection: &IDWriteFontCollection,
    name: PCWSTR,
    size_dip: f32,
    uniform: bool,
    dpi: u32,
) -> Result<FontSlot> {
    unsafe {
        let format = factory.CreateTextFormat(
            name,
            collection,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size_dip,
            w!("ja-JP"),
        )?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let digit_w = text_width(factory, &format, "0")?;
        let space_w = text_width(factory, &format, " ")?;
        if uniform {
            // 表示幅 4 桁（S-06）
            format.SetIncrementalTabStop(4.0 * space_w)?;
        }
        let mut slot = FontSlot {
            format,
            design: design_metrics(collection, name).unwrap_or(FALLBACK_DESIGN),
            size_dip,
            metrics: FontMetrics {
                line_h: 0.0,
                ascent: 0.0,
                digit_w,
                space_w,
            },
            uniform,
        };
        slot.apply_dpi(dpi)?;
        Ok(slot)
    }
}

/// DirectWrite のファクトリ・書式・レイアウトのキャッシュ。
pub(crate) struct TextEngine {
    factory: IDWriteFactory2,
    slots: [FontSlot; ROLES],
    dpi: u32,
    /// `draw_text`／`measure_text` 用（文字列がキー）
    strs: [FifoCache<String, IDWriteTextLayout>; ROLES],
    /// `shape_line`／`draw_shaped` 用（`LayoutKey` の `(owner, line)` の枠がキー。1 枠に 1 個）
    keyed: FifoCache<LayoutSlot, CachedLine>,
}

fn measure_layout(layout: Result<IDWriteTextLayout>) -> SizeDip {
    let Ok(layout) = layout else {
        return SizeDip { w: 0.0, h: 0.0 };
    };
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: metrics は DirectWrite が書き込める構造体。
    if unsafe { layout.GetMetrics(&mut metrics) }.is_err() {
        return SizeDip { w: 0.0, h: 0.0 };
    }
    SizeDip {
        w: metrics.width,
        h: metrics.height,
    }
}

impl TextEngine {
    pub(crate) fn new(dpi: u32) -> Result<Self> {
        let dpi = if dpi == 0 { 96 } else { dpi };
        unsafe {
            let factory: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            // NFR-013：システムフォントコレクションを明示的に使う（ダウンロード可能フォントを含めない）
            let mut collection: Option<IDWriteFontCollection> = None;
            factory.GetSystemFontCollection(&mut collection, false)?;
            let collection = collection.ok_or_else(|| Error::from(E_FAIL))?;
            let ui = make_slot(
                &factory,
                &collection,
                w!("Segoe UI"),
                UI_FONT_DIP,
                false,
                dpi,
            )?;
            let editor_name = if find_family(&collection, w!("Cascadia Mono")).is_some() {
                w!("Cascadia Mono")
            } else {
                w!("Consolas")
            };
            let editor = make_slot(
                &factory,
                &collection,
                editor_name,
                EDITOR_FONT_DIP,
                true,
                dpi,
            )?;
            Ok(Self {
                factory,
                slots: [ui, editor],
                dpi,
                strs: [FifoCache::new(UI_STR_CAP), FifoCache::new(EDITOR_STR_CAP)],
                keyed: FifoCache::new(KEYED_CAP),
            })
        }
    }

    pub(crate) fn factory(&self) -> &IDWriteFactory2 {
        &self.factory
    }

    /// DPI の変更：行の高さ・アセントを取り直し、レイアウトのキャッシュをすべて捨てる。
    /// 同じ DPI なら何もしない。失敗しても前の書式のまま続ける。
    pub(crate) fn set_dpi(&mut self, dpi: u32) {
        let dpi = if dpi == 0 { 96 } else { dpi };
        if dpi == self.dpi {
            return;
        }
        self.dpi = dpi;
        for slot in &mut self.slots {
            if let Err(e) = slot.apply_dpi(dpi) {
                crate::debug_out(&format!("ULIDE: font metrics update failed: {e}"));
            }
        }
        for c in &mut self.strs {
            c.clear();
        }
        self.keyed.clear();
    }

    pub(crate) fn font_metrics(&self, font: FontRole) -> FontMetrics {
        self.slots[role_slot(font)].metrics
    }

    /// `(文字列, 役割)` のレイアウト。無ければ作ってキャッシュする。
    pub(crate) fn layout(&mut self, s: &str, font: FontRole) -> Result<IDWriteTextLayout> {
        let slot = role_slot(font);
        if let Some(l) = self.strs[slot].get_ref(s) {
            return Ok(l.clone());
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        let layout = self.uncached_layout(&wide, font)?;
        self.strs[slot].insert(s.to_owned(), layout.clone(), layout_cost(wide.len()));
        Ok(layout)
    }

    /// 再利用しない文字列のレイアウト。文字列キャッシュに登録しない。
    pub(crate) fn transient_layout(&self, s: &str, font: FontRole) -> Result<IDWriteTextLayout> {
        self.uncached_layout(&s.encode_utf16().collect::<Vec<_>>(), font)
    }

    fn uncached_layout(&self, wide: &[u16], font: FontRole) -> Result<IDWriteTextLayout> {
        prof_time(Stage::Layout, || unsafe {
            self.factory.CreateTextLayout(
                wide,
                &self.slots[role_slot(font)].format,
                LAYOUT_MAX_W,
                LAYOUT_MAX_H,
            )
        })
    }

    /// 幅・高さ（DIP）。失敗は 0。
    pub(crate) fn measure(&mut self, s: &str, font: FontRole) -> SizeDip {
        measure_layout(self.layout(s, font))
    }

    /// 再利用しない文字列の幅・高さを測る。
    pub(crate) fn measure_transient(&self, s: &str, font: FontRole) -> SizeDip {
        measure_layout(self.transient_layout(s, font))
    }

    /// レイアウトと `stops` を作る（キャッシュには入れない）。
    fn build_line(&self, key: LayoutKey, text: &str, font: FontRole) -> Result<CachedLine> {
        prof_time(Stage::Layout, || self.build_line_inner(key, text, font))
    }

    fn build_line_inner(&self, key: LayoutKey, text: &str, font: FontRole) -> Result<CachedLine> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = self.factory.CreateTextLayout(
                &wide,
                &self.slots[role_slot(font)].format,
                LAYOUT_MAX_W,
                LAYOUT_MAX_H,
            )?;
            let mut tm = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut tm)?;
            let width = tm.widthIncludingTrailingWhitespace;
            let mut n = 0u32;
            // 1 回目は個数だけ（バッファ不足のエラーは想定内）
            let _ = layout.GetClusterMetrics(None, &mut n);
            let mut stack = [DWRITE_CLUSTER_METRICS::default(); STACK_CLUSTERS];
            let mut heap;
            let buf: &mut [DWRITE_CLUSTER_METRICS] = if (n as usize) <= STACK_CLUSTERS {
                &mut stack[..n as usize]
            } else {
                heap = vec![DWRITE_CLUSTER_METRICS::default(); n as usize];
                &mut heap
            };
            let mut got = n;
            if n > 0 {
                layout.GetClusterMetrics(Some(&mut *buf), &mut got)?;
            }
            let stops = stops_from_clusters(
                text,
                buf[..(got as usize).min(buf.len())]
                    .iter()
                    .map(|c| (c.length, c.width)),
                width,
            );
            Ok(CachedLine {
                layout,
                runs_hash: EMPTY_RUNS_HASH,
                line: ShapedLine {
                    handle: LayoutHandle {
                        key,
                        font,
                        text: text.to_owned(),
                    },
                    width,
                    stops,
                },
            })
        }
    }

    /// 枠（`(owner, line)`）に入れる。同じ枠の古いレイアウトは置き換えて捨てる。
    fn insert_line(&mut self, key: LayoutKey, c: CachedLine, utf16_len: usize) {
        let cost = layout_cost(utf16_len) + 2 * c.line.handle.text.len() + 8 * c.line.stops.len();
        self.keyed.insert(LayoutSlot::from(&key), c, cost);
    }

    /// 枠のレイアウトが `font`・`text` のものならその項目。
    fn hit(&self, key: &LayoutKey, text: &str, font: FontRole) -> Option<&CachedLine> {
        self.keyed
            .get_ref(&LayoutSlot::from(key))
            .filter(|c| c.line.handle.font == font && c.line.handle.text == text)
    }

    /// 1 行の整形。同じ枠（`owner`・`line`）・同じ `text` ならキャッシュ（`revision` は問わない）、
    /// テキストが違えば作り直して枠の古いものと置き換える。返す `handle.key` は `key`。
    pub(crate) fn shape_line(&mut self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine {
        if let Some(c) = self.hit(&key, text, font) {
            let mut line = c.line.clone();
            line.handle.key = key;
            return line;
        }
        match self.build_line(key, text, font) {
            Ok(c) => {
                let line = c.line.clone();
                self.insert_line(key, c, text.encode_utf16().count());
                line
            }
            Err(e) => {
                crate::debug_out(&format!("ULIDE: shape_line failed: {e}"));
                ShapedLine::empty(key, font)
            }
        }
    }

    /// `draw_shaped` 用：キャッシュのレイアウト（同じテキストのとき）、無ければ作り直す。
    /// 返す `IDWriteTextLayout` は AddRef 済みの複製なので、呼び出し側は借用を外してから `Draw` できる。
    /// 2 つ目の値は、そのレイアウトに最後に設定した色の範囲のハッシュ（作り直したら `EMPTY_RUNS_HASH`）。
    pub(crate) fn keyed_layout(
        &mut self,
        key: LayoutKey,
        text: &str,
        font: FontRole,
    ) -> Result<(IDWriteTextLayout, u64)> {
        if let Some(c) = self.hit(&key, text, font) {
            return Ok((c.layout.clone(), c.runs_hash));
        }
        let c = self.build_line(key, text, font)?;
        let layout = c.layout.clone();
        self.insert_line(key, c, text.encode_utf16().count());
        Ok((layout, EMPTY_RUNS_HASH))
    }

    /// `keyed_layout` で得たレイアウトに色の範囲を設定し終えたら、そのハッシュを項目に記録する。
    /// 枠のレイアウトが別のテキストに置き換わっていたら何もしない。
    pub(crate) fn set_runs_hash(&mut self, key: &LayoutKey, text: &str, hash: u64) {
        if let Some(c) = self.keyed.get_mut(&LayoutSlot::from(key))
            && c.line.handle.text == text
        {
            c.runs_hash = hash;
        }
    }
}

/// `Window::shaper` が返す `TextShaper`。描画中にも使える（借用できなければ空・0 の値を返す）。
pub(crate) struct Shaper(pub(crate) Rc<RefCell<TextEngine>>);

impl TextShaper for Shaper {
    fn font_metrics(&self, font: FontRole) -> FontMetrics {
        match self.0.try_borrow() {
            Ok(e) => e.font_metrics(font),
            Err(_) => FontMetrics {
                line_h: 0.0,
                ascent: 0.0,
                digit_w: 0.0,
                space_w: 0.0,
            },
        }
    }

    fn shape_line(&self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine {
        match self.0.try_borrow_mut() {
            Ok(mut e) => e.shape_line(key, text, font),
            Err(_) => ShapedLine::empty(key, font),
        }
    }

    fn measure(&self, text: &str, font: FontRole) -> SizeDip {
        match self.0.try_borrow_mut() {
            Ok(mut e) => e.measure(text, font),
            Err(_) => SizeDip { w: 0.0, h: 0.0 },
        }
    }

    fn forget_owner(&self, owner: u32) {
        if let Ok(mut e) = self.0.try_borrow_mut() {
            e.keyed.retain(|s| s.owner != owner);
        }
    }
}

// ---------------------------------------------------------------------------
// 色の範囲（単位 #6：SetDrawingEffect と色オブジェクト。R-08）

/// 描画効果としてレイアウトに設定する色オブジェクトの COM インターフェース。
#[interface("6b0f6f2e-7c0b-4a55-9d3e-2f6a9d1c84a7")]
pub(crate) unsafe trait IColorEffect: IUnknown {
    /// COLORREF（0x00BBGGRR）。
    fn color(&self) -> u32;
}

#[implement(IColorEffect)]
struct ColorEffect {
    color: u32,
}

impl IColorEffect_Impl for ColorEffect_Impl {
    unsafe fn color(&self) -> u32 {
        self.color
    }
}

/// 色オブジェクトの一覧（COLORREF ごとに 1 つ。線形探索）。`SetDrawingEffect` が参照を持つので、
/// 一覧が破棄されるまで解放しない。
pub(crate) type ColorEffects = Vec<(u32, IColorEffect)>;

/// `colorref` の色オブジェクト（無ければ作って一覧に足す）。
pub(crate) fn effect_for(effects: &mut ColorEffects, colorref: u32) -> IColorEffect {
    if let Some((_, e)) = effects.iter().find(|(c, _)| *c == colorref) {
        return e.clone();
    }
    let e: IColorEffect = ColorEffect { color: colorref }.into();
    effects.push((colorref, e.clone()));
    e
}

/// 描画効果（`DrawGlyphRun` の `effect`）が色オブジェクトならその COLORREF。
pub(crate) fn effect_color(effect: Option<&IUnknown>) -> Option<COLORREF> {
    let e = effect?.cast::<IColorEffect>().ok()?;
    // SAFETY: `IColorEffect` はこの crate の `ColorEffect` だけが実装する。
    Some(COLORREF(unsafe { e.color() }))
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
/// 空の色の範囲のハッシュ（キャッシュ項目の初期値）。
pub(crate) const EMPTY_RUNS_HASH: u64 = FNV_OFFSET;

/// 色の範囲の FNV-1a（`from`・`to`・色を 4 バイトずつ）。空なら `EMPTY_RUNS_HASH`。
pub(crate) fn runs_hash(runs: &[ColorRun]) -> u64 {
    let mut h = FNV_OFFSET;
    for r in runs {
        for v in [r.from, r.to, r.color.0] {
            for b in v.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(FNV_PRIME);
            }
        }
    }
    h
}

/// `text` の UTF-8 バイト範囲の列を UTF-16 の `(開始, 長さ, 色)` に直して `f` に渡す（テキストを 1 回走査）。
/// 範囲外は `text.len()` に切り詰める。空になる範囲・前の範囲より手前に戻る範囲は飛ばす。
/// 文字の途中の位置は次の文字境界に寄せる。
pub(crate) fn for_each_utf16_range(
    text: &str,
    runs: &[ColorRun],
    mut f: impl FnMut(u32, u32, u32),
) {
    let mut chars = text.chars();
    let (mut byte, mut u16pos) = (0usize, 0u32);
    let mut advance = |to: usize| {
        while byte < to {
            let Some(c) = chars.next() else { break };
            byte += c.len_utf8();
            u16pos += c.len_utf16() as u32;
        }
        (byte, u16pos)
    };
    let mut last_end = 0usize;
    for r in runs {
        let (from, to) = (
            (r.from as usize).min(text.len()),
            (r.to as usize).min(text.len()),
        );
        if from >= to || from < last_end {
            continue;
        }
        let (_, start) = advance(from);
        let (end_byte, end) = advance(to);
        last_end = end_byte;
        if end > start {
            f(start, end - start, r.color.0);
        }
    }
}

/// レイアウト全体の描画効果を外してから、`runs` の各範囲に色オブジェクトを設定する。
/// 失敗は無視して既定の色で描く（`debug_out` に 1 行）。
pub(crate) fn apply_runs(
    layout: &IDWriteTextLayout,
    text: &str,
    runs: &[ColorRun],
    effects: &mut ColorEffects,
) {
    let all = DWRITE_TEXT_RANGE {
        startPosition: 0,
        length: text.encode_utf16().count() as u32,
    };
    prof_count(Count::EffectsSet, 1);
    if let Err(e) = unsafe { layout.SetDrawingEffect(None::<&IUnknown>, all) } {
        crate::debug_out(&format!("ULIDE: clear drawing effect failed: {e}"));
        return;
    }
    for_each_utf16_range(text, runs, |start, len, rgb| {
        let effect: IUnknown = effect_for(effects, colorref(rgb).0).into();
        let range = DWRITE_TEXT_RANGE {
            startPosition: start,
            length: len,
        };
        prof_count(Count::EffectsSet, 1);
        if let Err(e) = unsafe { layout.SetDrawingEffect(&effect, range) } {
            crate::debug_out(&format!("ULIDE: set drawing effect failed: {e}"));
        }
    });
}

// ---------------------------------------------------------------------------
// IDWriteTextLayout::Draw から呼ばれるレンダラー（phase0 L637〜733）

/// phase0 はレンダラー自身が文字色を持っていたが、呼び出しごとに色が変わるので
/// `Draw` の `clientdrawingcontext`（`draw_context`）で渡す。
#[implement(IDWriteTextRenderer)]
pub(crate) struct GdiTextRenderer {
    factory: IDWriteFactory2,
    target: IDWriteBitmapRenderTarget,
    params: IDWriteRenderingParams,
}

impl GdiTextRenderer {
    pub(crate) fn create(
        factory: IDWriteFactory2,
        target: IDWriteBitmapRenderTarget,
        params: IDWriteRenderingParams,
    ) -> IDWriteTextRenderer {
        GdiTextRenderer {
            factory,
            target,
            params,
        }
        .into()
    }
}

/// `Draw` に渡す文脈：文字色（COLORREF）へのポインタ。`Draw` の間だけ有効であればよい。
pub(crate) fn draw_context(color: &COLORREF) -> *const c_void {
    color as *const COLORREF as *const c_void
}

fn context_color(ctx: *const c_void) -> COLORREF {
    if ctx.is_null() {
        COLORREF(0)
    } else {
        // SAFETY: 呼び出し元（`draw_context`）が、`Draw` の間だけ有効な COLORREF を指す。
        unsafe { *(ctx as *const COLORREF) }
    }
}

impl IDWritePixelSnapping_Impl for GdiTextRenderer_Impl {
    fn IsPixelSnappingDisabled(&self, _ctx: *const c_void) -> Result<BOOL> {
        Ok(false.into())
    }
    fn GetCurrentTransform(
        &self,
        _ctx: *const c_void,
        transform: *mut DWRITE_MATRIX,
    ) -> Result<()> {
        unsafe { self.target.GetCurrentTransform(transform) }
    }
    fn GetPixelsPerDip(&self, _ctx: *const c_void) -> Result<f32> {
        Ok(unsafe { self.target.GetPixelsPerDip() })
    }
}

impl IDWriteTextRenderer_Impl for GdiTextRenderer_Impl {
    fn DrawGlyphRun(
        &self,
        ctx: *const c_void,
        x: f32,
        y: f32,
        mode: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        desc: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        // 範囲の色（色オブジェクト）があればそれ、無ければ `draw_context` の既定色
        let color = effect_color(effect.as_ref()).unwrap_or_else(|| context_color(ctx));
        unsafe {
            // カラーフォント（COLR）の字形は色の層に分けて、層ごとに単色で描く
            match prof_time(Stage::Xlate, || {
                self.factory
                    .TranslateColorGlyphRun(x, y, run, Some(desc), mode, None, 0)
            }) {
                Ok(layers) => {
                    while layers.MoveNext()?.as_bool() {
                        let layer = &*layers.GetCurrentRun()?;
                        let c = if layer.paletteIndex == 0xFFFF {
                            color
                        } else {
                            colorref_f(&layer.runColor)
                        };
                        prof_time(Stage::Glyph, || {
                            self.target.DrawGlyphRun(
                                layer.baselineOriginX,
                                layer.baselineOriginY,
                                mode,
                                &layer.glyphRun,
                                &self.params,
                                c,
                                None,
                            )
                        })?;
                    }
                    Ok(())
                }
                Err(e) if e.code() == DWRITE_E_NOCOLOR => prof_time(Stage::Glyph, || {
                    self.target
                        .DrawGlyphRun(x, y, mode, run, &self.params, color, None)
                }),
                Err(e) => Err(e),
            }
        }
    }
    fn DrawUnderline(
        &self,
        _ctx: *const c_void,
        _x: f32,
        _y: f32,
        _u: *const DWRITE_UNDERLINE,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(
        &self,
        _ctx: *const c_void,
        _x: f32,
        _y: f32,
        _s: *const DWRITE_STRIKETHROUGH,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(
        &self,
        _ctx: *const c_void,
        _x: f32,
        _y: f32,
        _obj: Ref<'_, IDWriteInlineObject>,
        _sideways: BOOL,
        _rtl: BOOL,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorref_swaps_rb() {
        assert_eq!(colorref(0x112233).0, 0x0033_2211);
        assert_eq!(colorref(0xFF0000).0, 0x0000_00FF);
        assert_eq!(colorref(0x000000).0, 0);
        assert_eq!(colorref(0xFFFFFF).0, 0x00FF_FFFF);
    }

    #[test]
    fn colorref_f_rounds_and_clamps() {
        let c = DWRITE_COLOR_F {
            r: 1.0,
            g: 0.5,
            b: -1.0,
            a: 1.0,
        };
        assert_eq!(colorref_f(&c).0, 0x0000_80FF);
    }

    #[test]
    fn cost_estimate() {
        assert_eq!(layout_cost(0), 256);
        assert_eq!(layout_cost(10), 896);
    }

    #[test]
    fn evicts_oldest_first_and_accounts() {
        let mut c: FifoCache<&'static str, u32> = FifoCache::new(1000);
        c.insert("a", 1, 400);
        c.insert("b", 2, 400);
        assert_eq!(c.total(), 800);
        c.insert("c", 3, 400); // 1200 > 1000 → a を捨てる
        assert_eq!(c.get_ref(&"a"), None);
        assert_eq!(c.get_ref(&"b"), Some(&2));
        assert_eq!(c.get_ref(&"c"), Some(&3));
        assert_eq!(c.total(), 800);
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn evicts_several_and_keeps_newest_even_if_over_cap() {
        let mut c: FifoCache<&'static str, u32> = FifoCache::new(1000);
        c.insert("a", 1, 300);
        c.insert("b", 2, 300);
        c.insert("c", 3, 300);
        c.insert("big", 4, 5000); // 他をすべて捨て、自分だけ残る
        assert_eq!(c.len(), 1);
        assert_eq!(c.get_ref(&"big"), Some(&4));
        assert_eq!(c.total(), 5000);
        c.insert("d", 5, 100); // big（古い）を捨てる
        assert_eq!(c.get_ref(&"big"), None);
        assert_eq!(c.total(), 100);
    }

    #[test]
    fn reinsert_same_key_does_not_double_count() {
        let mut c: FifoCache<&'static str, u32> = FifoCache::new(1000);
        c.insert("a", 1, 300);
        c.insert("a", 2, 200);
        assert_eq!(c.total(), 200);
        assert_eq!(c.len(), 1);
        assert_eq!(c.get_ref(&"a"), Some(&2));
    }

    #[test]
    fn clear_resets_total() {
        let mut c: FifoCache<String, u32> = FifoCache::new(1000);
        c.insert("a".into(), 1, 300);
        c.clear();
        assert_eq!((c.len(), c.total()), (0, 0));
        assert_eq!(c.get_ref("a"), None);
        c.insert("a".into(), 1, 300);
        assert_eq!(c.get_ref("a"), Some(&1)); // &str で引ける
    }

    // ---- stops ----

    fn cl(v: &[(u16, f32)]) -> impl Iterator<Item = (u16, f32)> + '_ {
        v.iter().copied()
    }

    #[test]
    fn stops_ascii() {
        let s = stops_from_clusters("abc", cl(&[(1, 8.0), (1, 8.0), (1, 8.0)]), 24.0);
        assert_eq!(s, vec![(0, 0.0), (1, 8.0), (2, 16.0), (3, 24.0)]);
    }

    #[test]
    fn stops_empty_text_is_single_origin() {
        assert_eq!(stops_from_clusters("", cl(&[]), 0.0), vec![(0, 0.0)]);
    }

    #[test]
    fn stops_convert_utf16_to_utf8() {
        // 'a'(1/1) 'あ'(1 UTF-16・3 UTF-8) '😀'(2 UTF-16・4 UTF-8) 'b'
        let s = stops_from_clusters(
            "aあ😀b",
            cl(&[(1, 8.0), (1, 16.0), (2, 16.0), (1, 8.0)]),
            48.0,
        );
        assert_eq!(s, vec![(0, 0.0), (1, 8.0), (4, 24.0), (8, 40.0), (9, 48.0)]);
    }

    #[test]
    fn stops_multi_char_cluster() {
        // 「e」＋結合アキュート（UTF-16 で 2、UTF-8 で 3）は 1 クラスタ
        let s = stops_from_clusters("e\u{301}x", cl(&[(2, 8.0), (1, 8.0)]), 16.0);
        assert_eq!(s, vec![(0, 0.0), (3, 8.0), (4, 16.0)]);
    }

    #[test]
    fn stops_skip_zero_length_and_cover_tail() {
        // 長さ 0 のクラスタは無視。クラスタが足りないときは末尾を (len, width) で補う
        let s = stops_from_clusters("abc", cl(&[(1, 8.0), (0, 5.0)]), 24.0);
        assert_eq!(s, vec![(0, 0.0), (1, 8.0), (3, 24.0)]);
    }

    #[test]
    fn stops_are_strictly_increasing_in_offset() {
        let s = stops_from_clusters("a\tb", cl(&[(1, 8.0), (1, 24.0), (1, 8.0)]), 40.0);
        assert!(s.windows(2).all(|p| p[0].0 < p[1].0 && p[0].1 <= p[1].1));
        assert_eq!(s.last(), Some(&(3, 40.0)));
    }

    // ---- line_h の丸め ----

    const CASCADIA: DesignMetrics = DesignMetrics {
        upem: 2048,
        ascent: 1900,
        descent: 480,
        line_gap: 0,
    };

    #[test]
    fn snap_to_physical_pixels() {
        assert_eq!(snap_dip(19.4, 96), 19.0);
        assert_eq!(snap_dip(19.6, 96), 20.0);
        // 150%：14.0 DIP = 21 px
        assert_eq!(snap_dip(14.0, 144), 14.0);
        // 150%：19.4 DIP = 29.1 px → 29 px = 19.333… DIP
        assert!((snap_dip(19.4, 144) - 29.0 / 1.5).abs() < 1e-5);
        // 最低 1 px
        assert_eq!(snap_dip(0.0, 96), 1.0);
    }

    #[test]
    fn line_metrics_are_whole_pixels() {
        for dpi in [96u32, 120, 144, 192] {
            let (line_h, ascent) = scaled_line_metrics(&CASCADIA, EDITOR_FONT_DIP, dpi);
            let s = scale_of(dpi);
            assert!(((line_h * s).round() - line_h * s).abs() < 1e-3, "{dpi}");
            assert!(((ascent * s).round() - ascent * s).abs() < 1e-3, "{dpi}");
            assert!(ascent <= line_h);
        }
        // 96 dpi：(1900 + 480) / 2048 × 14.6667 = 17.04 → 17 px
        let (h, a) = scaled_line_metrics(&CASCADIA, EDITOR_FONT_DIP, 96);
        assert_eq!(h, 17.0);
        assert_eq!(a, 14.0); // 13.607 → 14
    }

    #[test]
    fn line_gap_is_added_when_positive_only() {
        let d = DesignMetrics {
            line_gap: 200,
            ..CASCADIA
        };
        let (with_gap, _) = scaled_line_metrics(&d, 20.0, 96);
        let (no_gap, _) = scaled_line_metrics(&CASCADIA, 20.0, 96);
        assert!(with_gap > no_gap);
        let neg = DesignMetrics {
            line_gap: -50,
            ..CASCADIA
        };
        assert_eq!(
            scaled_line_metrics(&neg, 20.0, 96),
            (no_gap, scaled_line_metrics(&CASCADIA, 20.0, 96).1)
        );
    }

    // ---- DirectWrite を使う確認（Windows の実機・CI） ----

    fn key(line: u64, rev: u64) -> LayoutKey {
        LayoutKey {
            owner: 1,
            line,
            revision: rev,
        }
    }

    #[test]
    fn engine_shapes_ascii_with_cluster_stops() {
        let mut e = TextEngine::new(96).unwrap();
        let m = e.font_metrics(FontRole::Editor);
        assert!(m.digit_w > 0.0 && m.space_w > 0.0 && m.line_h >= m.ascent && m.ascent > 0.0);
        assert_eq!(m.line_h.fract(), 0.0); // 96 dpi では整数 DIP
        let l = e.shape_line(key(0, 1), "abc", FontRole::Editor);
        assert_eq!(l.stops.len(), 4);
        assert_eq!(l.stops[0], (0, 0.0));
        assert_eq!(l.stops[3].0, 3);
        assert!((l.stops[3].1 - l.width).abs() < 0.01);
        // 等幅：1 文字の幅は digit_w
        assert!((l.stops[1].1 - m.digit_w).abs() < 0.01);
    }

    #[test]
    fn engine_tab_stop_is_four_columns() {
        let mut e = TextEngine::new(96).unwrap();
        let m = e.font_metrics(FontRole::Editor);
        let l = e.shape_line(key(0, 1), "\tx", FontRole::Editor);
        assert!(
            (l.stops[1].1 - 4.0 * m.space_w).abs() < 0.01,
            "{:?}",
            l.stops
        );
        let l = e.shape_line(key(1, 1), "ab\tx", FontRole::Editor);
        assert!(
            (l.stops[3].1 - 4.0 * m.space_w).abs() < 0.01,
            "{:?}",
            l.stops
        );
    }

    #[test]
    fn engine_cache_hit_and_text_change() {
        let mut e = TextEngine::new(96).unwrap();
        let a = e.shape_line(key(0, 1), "abc", FontRole::Editor);
        let b = e.shape_line(key(0, 1), "abc", FontRole::Editor);
        assert_eq!(a, b);
        // 同じキーで別のテキスト：作り直す
        let c = e.shape_line(key(0, 1), "abcdef", FontRole::Editor);
        assert_eq!(c.stops.len(), 7);
        assert_eq!(c.handle.text, "abcdef");
        assert!(
            e.keyed_layout(key(0, 1), "abcdef", FontRole::Editor)
                .is_ok()
        );
        // 空の行
        let z = e.shape_line(key(9, 1), "", FontRole::Editor);
        assert_eq!((z.width, z.stops.clone()), (0.0, vec![(0, 0.0)]));
    }

    #[test]
    fn engine_wide_and_emoji_stops_use_utf8_offsets() {
        let mut e = TextEngine::new(96).unwrap();
        let l = e.shape_line(key(0, 1), "aあ😀b", FontRole::Editor);
        let offs: Vec<u32> = l.stops.iter().map(|s| s.0).collect();
        assert_eq!(offs, vec![0, 1, 4, 8, 9]);
        assert!(l.stops.windows(2).all(|p| p[0].1 < p[1].1));
        // 代替フォントでも行の高さは変わらない（一様な行の高さ）
        let h = e.measure("aあ😀b", FontRole::Editor).h;
        let h2 = e.measure("abcd", FontRole::Editor).h;
        assert_eq!(h, h2);
        assert_eq!(h, e.font_metrics(FontRole::Editor).line_h);
    }

    #[test]
    fn engine_dpi_change_updates_metrics_and_clears_cache() {
        let mut e = TextEngine::new(96).unwrap();
        let m96 = e.font_metrics(FontRole::Editor);
        e.shape_line(key(0, 1), "abc", FontRole::Editor);
        e.set_dpi(144);
        let m144 = e.font_metrics(FontRole::Editor);
        assert_eq!(m144.digit_w, m96.digit_w); // 幅は DIP
        let px = m144.line_h * 1.5;
        assert!((px.round() - px).abs() < 1e-3);
        assert_eq!(e.keyed.len(), 0);
        assert_eq!(e.strs[1].len(), 0);
    }

    #[test]
    fn transient_delete_labels_do_not_accumulate_in_the_ui_cache() {
        let mut engine = TextEngine::new(96).unwrap();
        let font = FontRole::Ui;
        let name = "del00.txt";
        let ordinary = engine.measure(name, font);
        assert!(ordinary.w > 0.0);
        for i in 0..80 {
            let label = format!("del{i:02}.txt 削除中…");
            assert!(engine.measure_transient(&label, font).w > ordinary.w);
            engine.transient_layout(&label, font).unwrap();
        }
        assert_eq!(engine.strs[role_slot(font)].len(), 1);
    }

    #[test]
    fn engine_cache_stays_within_cap() {
        let mut e = TextEngine::new(96).unwrap();
        let text = "x".repeat(200);
        for i in 0..2000u64 {
            e.shape_line(key(i, 1), &text, FontRole::Editor);
        }
        assert!(e.keyed.total() <= KEYED_CAP + layout_cost(200) + 2000);
        assert!(e.keyed.len() < 2000);
    }

    #[test]
    fn forget_owner_drops_only_that_owner() {
        let rc = Rc::new(RefCell::new(TextEngine::new(96).unwrap()));
        let sh = Shaper(rc.clone());
        let k = |owner: u32, line: u64| LayoutKey {
            owner,
            line,
            revision: 0,
        };
        for line in 0..5 {
            sh.shape_line(k(0x101, line), "abc", FontRole::Editor);
            sh.shape_line(k(0x201, line), "abc", FontRole::Editor);
        }
        let before = RefCell::borrow(&rc).keyed.total();
        sh.forget_owner(0x101);
        let e = RefCell::borrow(&rc);
        assert_eq!(e.keyed.len(), 5);
        assert!(e.keyed.get_ref(&LayoutSlot::from(&k(0x101, 0))).is_none());
        assert!(e.keyed.get_ref(&LayoutSlot::from(&k(0x201, 0))).is_some());
        assert_eq!(e.keyed.total() * 2, before);
    }

    #[test]
    fn shaper_wrapper_returns_empty_when_busy() {
        let rc = Rc::new(RefCell::new(TextEngine::new(96).unwrap()));
        let s = Shaper(rc.clone());
        let ok = s.shape_line(key(0, 1), "ab", FontRole::Editor);
        assert_eq!(ok.stops.len(), 3);
        let _g = rc.borrow_mut();
        let busy = s.shape_line(key(0, 2), "ab", FontRole::Editor);
        assert_eq!(busy, ShapedLine::empty(key(0, 2), FontRole::Editor));
        assert_eq!(s.font_metrics(FontRole::Editor).line_h, 0.0);
        assert_eq!(s.measure("ab", FontRole::Ui), SizeDip { w: 0.0, h: 0.0 });
    }

    // ---- 色の範囲（単位 #6） ----

    use ulide_platform::ui::Color;

    fn run(from: u32, to: u32, rgb: u32) -> ColorRun {
        ColorRun {
            from,
            to,
            color: Color(rgb),
        }
    }

    fn ranges(text: &str, runs: &[ColorRun]) -> Vec<(u32, u32, u32)> {
        let mut v = Vec::new();
        for_each_utf16_range(text, runs, |s, l, c| v.push((s, l, c)));
        v
    }

    /// レイアウトの UTF-16 位置 `pos` の色（COLORREF）。色の指定が無ければ None。
    fn effect_at(layout: &IDWriteTextLayout, pos: u32) -> Option<u32> {
        let mut e: Option<IUnknown> = None;
        let mut r = DWRITE_TEXT_RANGE::default();
        unsafe { layout.GetDrawingEffect(pos, &mut e, Some(&mut r)) }.unwrap();
        effect_color(e.as_ref()).map(|c| c.0)
    }

    #[test]
    fn empty_runs_hash_is_the_initial_value() {
        assert_eq!(runs_hash(&[]), EMPTY_RUNS_HASH);
        assert_eq!(EMPTY_RUNS_HASH, 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn runs_hash_depends_on_every_field_and_order() {
        let a = run(0, 3, 0x112233);
        let b = run(3, 5, 0x445566);
        let h = runs_hash(&[a, b]);
        assert_ne!(h, EMPTY_RUNS_HASH);
        assert_eq!(h, runs_hash(&[a, b]));
        assert_ne!(h, runs_hash(&[b, a]));
        assert_ne!(h, runs_hash(&[a]));
        assert_ne!(runs_hash(&[a]), runs_hash(&[run(0, 4, 0x112233)]));
        assert_ne!(runs_hash(&[a]), runs_hash(&[run(1, 3, 0x112233)]));
        assert_ne!(runs_hash(&[a]), runs_hash(&[run(0, 3, 0x112234)]));
    }

    #[test]
    fn utf16_ranges_ascii_and_clamping() {
        assert_eq!(
            ranges("let x", &[run(0, 3, 1), run(4, 99, 2)]),
            vec![(0, 3, 1), (4, 1, 2)]
        );
        // 空・範囲外・逆順・重なりは飛ばす
        assert_eq!(
            ranges(
                "abc",
                &[run(2, 2, 1), run(9, 12, 2), run(1, 3, 3), run(0, 2, 4)]
            ),
            vec![(1, 2, 3)]
        );
        assert!(ranges("", &[run(0, 1, 1)]).is_empty());
        assert!(ranges("abc", &[]).is_empty());
    }

    #[test]
    fn utf16_ranges_japanese_and_non_bmp() {
        // 'a'(1/1) 'あ'(1 UTF-16・3 UTF-8) '😀'(2 UTF-16・4 UTF-8) 'b'
        let t = "aあ😀b";
        assert_eq!(ranges(t, &[run(1, 4, 7)]), vec![(1, 1, 7)]);
        assert_eq!(ranges(t, &[run(4, 8, 7)]), vec![(2, 2, 7)]);
        assert_eq!(
            ranges(t, &[run(0, 1, 1), run(1, 8, 2), run(8, 9, 3)]),
            vec![(0, 1, 1), (1, 3, 2), (4, 1, 3)]
        );
        // 文字の途中は次の文字境界に寄せる（'あ' の 2 バイト目〜）
        assert!(ranges(t, &[run(2, 4, 5)]).is_empty());
        assert_eq!(ranges(t, &[run(2, 8, 5)]), vec![(2, 2, 5)]);
    }

    #[test]
    fn color_objects_are_shared_per_colorref_and_cast_back() {
        let mut fx = ColorEffects::new();
        let a = effect_for(&mut fx, 0x0033_2211);
        let a2 = effect_for(&mut fx, 0x0033_2211);
        let b = effect_for(&mut fx, 0x0000_00FF);
        assert_eq!(fx.len(), 2);
        assert_eq!(a.as_raw(), a2.as_raw());
        assert_ne!(a.as_raw(), b.as_raw());
        let u: IUnknown = a.into();
        assert_eq!(effect_color(Some(&u)), Some(COLORREF(0x0033_2211)));
        assert_eq!(effect_color(None), None);
        // 色オブジェクトではない IUnknown（レイアウト）は None
        let e = TextEngine::new(96).unwrap();
        let other: IUnknown = unsafe {
            e.factory
                .CreateTextLayout(&[0x61], &e.slots[1].format, 10.0, 10.0)
                .unwrap()
                .cast()
                .unwrap()
        };
        assert_eq!(effect_color(Some(&other)), None);
    }

    #[test]
    fn color_change_only_does_not_rebuild_the_layout() {
        let mut e = TextEngine::new(96).unwrap();
        let mut fx = ColorEffects::new();
        let text = "aあ😀b";
        let k = key(0, 1);
        let (l1, h1) = e.keyed_layout(k, text, FontRole::Editor).unwrap();
        assert_eq!(h1, EMPTY_RUNS_HASH);
        let runs = [run(0, 1, 0x0000FF), run(1, 8, 0x00FF00)];
        apply_runs(&l1, text, &runs, &mut fx);
        e.set_runs_hash(&k, text, runs_hash(&runs));
        assert_eq!(effect_at(&l1, 0), Some(colorref(0x0000FF).0));
        assert_eq!(effect_at(&l1, 1), Some(colorref(0x00FF00).0));
        assert_eq!(effect_at(&l1, 3), Some(colorref(0x00FF00).0)); // 😀 の後半
        assert_eq!(effect_at(&l1, 4), None); // 範囲の外は既定の色

        // 同じキー・同じテキスト：同じレイアウトと記録したハッシュが返る
        let (l2, h2) = e.keyed_layout(k, text, FontRole::Editor).unwrap();
        assert_eq!(l1.as_raw(), l2.as_raw());
        assert_eq!(h2, runs_hash(&runs));
        assert_eq!(e.keyed.len(), 1);

        // 色だけ違う範囲：同じレイアウトに設定し直す。前の色は残らない
        let runs2 = [run(8, 9, 0xFF0000)];
        apply_runs(&l2, text, &runs2, &mut fx);
        e.set_runs_hash(&k, text, runs_hash(&runs2));
        let (l3, h3) = e.keyed_layout(k, text, FontRole::Editor).unwrap();
        assert_eq!(l1.as_raw(), l3.as_raw());
        assert_eq!(h3, runs_hash(&runs2));
        assert_eq!(e.keyed.len(), 1);
        assert_eq!(effect_at(&l3, 0), None);
        assert_eq!(effect_at(&l3, 1), None);
        assert_eq!(effect_at(&l3, 4), Some(colorref(0xFF0000).0));
        assert_eq!(fx.len(), 3); // 色オブジェクトは COLORREF ごとに 1 つ

        // 空の範囲：色をすべて外し、ハッシュは初期値に戻る
        apply_runs(&l3, text, &[], &mut fx);
        e.set_runs_hash(&k, text, runs_hash(&[]));
        let (l4, h4) = e.keyed_layout(k, text, FontRole::Editor).unwrap();
        assert_eq!(h4, EMPTY_RUNS_HASH);
        assert!((0..5).all(|p| effect_at(&l4, p).is_none()));
    }

    #[test]
    fn rebuilt_layout_starts_from_the_empty_hash() {
        let mut e = TextEngine::new(96).unwrap();
        let mut fx = ColorEffects::new();
        let k = key(0, 1);
        let (l, _) = e.keyed_layout(k, "abc", FontRole::Editor).unwrap();
        let runs = [run(0, 3, 0x0000FF)];
        apply_runs(&l, "abc", &runs, &mut fx);
        e.set_runs_hash(&k, "abc", runs_hash(&runs));
        // テキストが変わると作り直す：新しいレイアウトは色なし・空のハッシュ
        let (l2, h2) = e.keyed_layout(k, "abcd", FontRole::Editor).unwrap();
        assert_ne!(l.as_raw(), l2.as_raw());
        assert_eq!(h2, EMPTY_RUNS_HASH);
        assert_eq!(effect_at(&l2, 0), None);
        // キャッシュに無いキーへの記録は無視される
        e.set_runs_hash(&key(5, 5), "abc", 1);
        assert_eq!(e.keyed.len(), 1);
    }

    // ---- 同じ枠の置き換え（M-11、PO 判断 2026-11-30） ----

    #[test]
    fn reinsert_moves_key_to_newest_and_eviction_skips_stale_marks() {
        let mut c: FifoCache<&'static str, u32> = FifoCache::new(1000);
        c.insert("a", 1, 400);
        c.insert("b", 2, 400);
        c.insert("a", 3, 400); // a の古い印は先頭に残るが、a は最新になる
        assert_eq!((c.len(), c.total()), (2, 800));
        c.insert("c", 4, 400); // 1200 > 1000 → 生きている最古の b を捨てる（a の古い印は読み飛ばす）
        assert_eq!(c.get_ref(&"b"), None);
        assert_eq!(c.get_ref(&"a"), Some(&3));
        assert_eq!(c.get_ref(&"c"), Some(&4));
        assert_eq!((c.len(), c.total()), (2, 800));
    }

    #[test]
    fn many_reinserts_keep_one_entry_and_bounded_order() {
        let mut c: FifoCache<u32, u32> = FifoCache::new(1 << 20);
        for i in 0..10_000u32 {
            c.insert(7, i, 100 + (i as usize % 5));
        }
        assert_eq!(c.len(), 1);
        assert_eq!(c.get_ref(&7), Some(&9_999));
        assert_eq!(c.total(), 100 + 9_999 % 5);
        assert!(c.order_len() <= 2 * c.len() + STALE_SLACK + 1);
        // 詰めた後も他のキーの順序と合計は正しい
        c.insert(8, 0, 10);
        c.retain(|&k| k != 7);
        assert_eq!((c.len(), c.total(), c.order_len()), (1, 10, 1));
    }

    fn line_cost(e: &TextEngine, k: &LayoutKey) -> usize {
        let c = e.keyed.get_ref(&LayoutSlot::from(k)).unwrap();
        let t = &c.line.handle.text;
        layout_cost(t.encode_utf16().count()) + 2 * t.len() + 8 * c.line.stops.len()
    }

    #[test]
    fn editing_the_same_line_keeps_one_layout_for_it() {
        let mut e = TextEngine::new(96).unwrap();
        e.shape_line(key(1, 1), "other line", FontRole::Editor);
        let other = line_cost(&e, &key(1, 1));
        let mut text = String::new();
        for rev in 2..202u64 {
            // 1 文字ずつ入力（revision も毎回変わる）
            text.push(if rev % 2 == 0 { 'a' } else { 'あ' });
            let l = e.shape_line(key(0, rev), &text, FontRole::Editor);
            assert_eq!(l.handle.key, key(0, rev));
            assert_eq!(l.handle.text, text);
        }
        // 行 0 は最新の 1 個だけ。合計は 2 行分のコストと一致する
        assert_eq!(e.keyed.len(), 2);
        assert_eq!(e.keyed.total(), other + line_cost(&e, &key(0, 0)));
        assert!(e.keyed.order_len() <= 2 * e.keyed.len() + STALE_SLACK + 1);
        // BackSpace で短くしても同じ（古い長いレイアウトは捨てられる）
        for rev in 202..205u64 {
            text.pop();
            e.shape_line(key(0, rev), &text, FontRole::Editor);
        }
        assert_eq!(e.keyed.len(), 2);
        assert_eq!(e.keyed.total(), other + line_cost(&e, &key(0, 0)));
        // 別の owner の同じ行番号は別の枠
        e.shape_line(
            LayoutKey {
                owner: 2,
                ..key(0, 1)
            },
            "n",
            FontRole::Editor,
        );
        assert_eq!(e.keyed.len(), 3);
    }

    #[test]
    fn same_text_at_a_new_revision_reuses_the_layout_and_its_hash() {
        let mut e = TextEngine::new(96).unwrap();
        let mut fx = ColorEffects::new();
        let (l1, _) = e.keyed_layout(key(0, 1), "abc", FontRole::Editor).unwrap();
        let runs = [run(0, 3, 0x0000FF)];
        apply_runs(&l1, "abc", &runs, &mut fx);
        e.set_runs_hash(&key(0, 1), "abc", runs_hash(&runs));
        // 別の行の編集で revision だけ進んだ：作り直さず、記録した色のハッシュも返る
        let (l2, h2) = e.keyed_layout(key(0, 9), "abc", FontRole::Editor).unwrap();
        assert_eq!(l1.as_raw(), l2.as_raw());
        assert_eq!(h2, runs_hash(&runs));
        let s = e.shape_line(key(0, 9), "abc", FontRole::Editor);
        assert_eq!(s.handle.key, key(0, 9));
        assert_eq!(e.keyed.len(), 1);
    }

    #[test]
    fn edited_line_layout_is_recoloured_from_the_empty_hash() {
        let mut e = TextEngine::new(96).unwrap();
        let mut fx = ColorEffects::new();
        let runs = [run(0, 3, 0x0000FF)];
        let (l1, _) = e.keyed_layout(key(0, 1), "let", FontRole::Editor).unwrap();
        apply_runs(&l1, "let", &runs, &mut fx);
        e.set_runs_hash(&key(0, 1), "let", runs_hash(&runs));
        // 行を編集（新しい revision・新しいテキスト）：古いものと置き換わり、空のハッシュから始まる
        let (l2, h2) = e
            .keyed_layout(key(0, 2), "let x", FontRole::Editor)
            .unwrap();
        assert_ne!(l1.as_raw(), l2.as_raw());
        assert_eq!(h2, EMPTY_RUNS_HASH);
        assert_ne!(h2, runs_hash(&runs)); // 描画側はここで色を設定し直す
        assert_eq!(e.keyed.len(), 1);
        // 置き換わった後に古いテキストで記録しようとしても、新しい項目には付かない
        e.set_runs_hash(&key(0, 1), "let", 42);
        assert_eq!(
            e.keyed_layout(key(0, 2), "let x", FontRole::Editor)
                .unwrap()
                .1,
            EMPTY_RUNS_HASH
        );
        apply_runs(&l2, "let x", &runs, &mut fx);
        e.set_runs_hash(&key(0, 2), "let x", runs_hash(&runs));
        let (l3, h3) = e
            .keyed_layout(key(0, 2), "let x", FontRole::Editor)
            .unwrap();
        assert_eq!(l2.as_raw(), l3.as_raw());
        assert_eq!(h3, runs_hash(&runs));
        assert_eq!(effect_at(&l3, 0), Some(colorref(0x0000FF).0));
    }

    #[test]
    fn forget_owner_after_many_edits_frees_everything_of_that_owner() {
        let rc = Rc::new(RefCell::new(TextEngine::new(96).unwrap()));
        let sh = Shaper(rc.clone());
        let k = |owner: u32, line: u64, revision: u64| LayoutKey {
            owner,
            line,
            revision,
        };
        for rev in 0..100u64 {
            let t = "x".repeat(1 + rev as usize % 7);
            for line in 0..3 {
                sh.shape_line(k(0x101, line, rev), &t, FontRole::Editor);
            }
            sh.shape_line(k(0x201, 0, rev), &t, FontRole::Editor);
        }
        {
            let e = RefCell::borrow(&rc);
            assert_eq!(e.keyed.len(), 4);
        }
        let kept = line_cost(&RefCell::borrow(&rc), &k(0x201, 0, 0));
        sh.forget_owner(0x101);
        let e = RefCell::borrow(&rc);
        assert_eq!(e.keyed.len(), 1);
        assert_eq!(e.keyed.total(), kept);
        assert_eq!(e.keyed.order_len(), 1); // 古い印も消える
        assert!(
            e.keyed
                .get_ref(&LayoutSlot::from(&k(0x101, 1, 0)))
                .is_none()
        );
    }
}
