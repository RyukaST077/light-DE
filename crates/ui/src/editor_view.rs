//! エディタの表示と入力（M-030、FR-001〜FR-013・FR-019〜FR-026、R-05〜R-10）。
//!
//! 純ロジック：`Window`／`TextShaper`／`Renderer` は引数で受ける（`Shell` と同じく OS に依存しない）。
//! キー・文字・マウスを [`ulide_core::EditCmd`] に翻訳し（[`EditorView::on_key`]・[`EditorView::on_char`]・
//! [`EditorView::on_mouse`]）、実行・スクロール・無効化は [`EditorView::apply`] がまとめて行う。
//! 描画は表示行だけ（`dirty` に交差する行だけ）。アイドル時のタイマーも、内容全体の走査もしない
//! （FR-031、FR-033）。
//!
//! 寸法（data-model §6.1。`rect` は `Shell` のエディタ領域を 1 DIP 内側へ縮めたもの：フォーカス枠を残す）：
//! - ガター幅 `max(3, 桁数) × digit_w + 16`、番号は右寄せで右端から 8 DIP。
//! - 本文 `(rect.x + gutter_w, rect.y, rect.w − gutter_w − 10, rect.h − 10)`。
//! - 縦バー `(rect.right − 10, rect.y, 10, 本文の高さ)`、横バー `(本文の x, rect.bottom − 10, 本文の幅, 10)`。

mod line_cache;
mod syntax_runs;

pub use line_cache::{
    Ctx, KEEP_LINES, LineCache, LineEntry, OWNER_NUMBER, OWNER_TEXT, WINDOW_HALF, WINDOW_THRESHOLD,
    Want, Window, text_owner, to_display,
};
pub use syntax_runs::color_runs;

use crate::messages;
use crate::overlays::FindHighlights;
use crate::theme::Theme;
use std::cell::RefCell;
use std::time::{Duration, Instant};
use ulide_core::git::{
    ConflictBlock, ConflictRowKind, DiffHunk, DiffLineKind, HunkKind, conflict_row_kind,
};
use ulide_core::search::MatchRange;
use ulide_core::syntax::{Budget, Highlighter, Settle, Span};
use ulide_core::tabs::{TabId, TabView};
use ulide_core::{
    Buffer, EditCmd, EditOutcome, EditRejected, EditorState, MoveDir, Selection, ViewMetrics, fnv1a,
};
use ulide_platform::ui::{
    Color, ColorRun, Composition, FontMetrics, FontRole, ImeEvent, KeyEvent, LayoutKey,
    MouseButton, MouseEvent, MouseKind, PointDip, RectDip, Renderer, ShapedLine, SizeDip,
    TextShaper, TimerId, Window as UiWindow, layout_owner,
};

/// 仮想キーコード（`keymap::vk` に無いもの）。
mod key {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2E;
}

/// スクロールバーの太さ（DIP：A-013）。
pub const BAR_W: f32 = 10.0;
/// つまみの最小の長さ（DIP：A-013）。
pub const THUMB_MIN: f32 = 24.0;
/// ガターの余白の合計（番号の右 8 ＋ 左 8：data-model §6.1）。
pub const GUTTER_PAD: f32 = 16.0;
/// 番号の右の余白。
pub const NUMBER_RIGHT_PAD: f32 = 8.0;
/// Git ガター追加・変更帯の幅（DIP：単位 #21、contracts/ui-app.md §3.3）。
const GIT_BAR_W: f32 = 3.0;
/// Git ガター追加・変更帯のガター右端からのオフセット（DIP）。
const GIT_BAR_RIGHT_INSET: f32 = 4.0;
/// Git ガター削除境界印の幅（DIP）。
const GIT_DEL_W: f32 = 5.0;
/// Git ガター削除境界印の高さ（DIP）。
const GIT_DEL_H: f32 = 3.0;
/// Git ガター削除境界印のガター右端からのオフセット（DIP）。
const GIT_DEL_RIGHT_INSET: f32 = 6.0;
/// キャレットの幅（DIP）。
pub const CARET_W: f32 = 2.0;
/// 横スクロールで残す余白の桁数（FR-011）と、横ホイールの 1 行あたりの桁数（A-012）。
pub const H_MARGIN_COLS: f32 = 4.0;
/// ドラッグ中の自動スクロールのタイマー番号（platform-ui-ext.md §1）。
pub const AUTOSCROLL_TIMER: TimerId = 1;
/// 自動スクロールの間隔（ms：ASM-101）。
pub const AUTOSCROLL_MS: u32 = 50;
/// 続きの構文解析のタイマー番号（1＝自動スクロール、2＝`NOTICE_TIMER`）。入力待ちの間だけ使う（R-11、A-010）。
pub const TIMER_SYNTAX: TimerId = 3;
/// 1 回の描画・続きの 1 回分の構文解析の予算（ms：R-06、R-11）。
const SYNTAX_BUDGET_MS: u64 = 4;
/// 編集直後の後続行の確認の予算（ms：R-10）。
const SETTLE_BUDGET_MS: u64 = 1;

/// フォントの測定値（data-model §6 `EditorMetrics`）。
pub type EditorMetrics = FontMetrics;

/// 測定前の仮の値（`MonoShaper` と同じ）。
const FALLBACK: EditorMetrics = FontMetrics {
    line_h: 20.0,
    ascent: 15.0,
    digit_w: 8.0,
    space_w: 8.0,
};

/// クリック回数の判定（FR-008、R-09）。`count` 0＝直前のクリックなし。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClickTracker {
    last_ms: u32,
    last_pos: PointDip,
    count: u8,
}

impl Default for ClickTracker {
    fn default() -> Self {
        Self {
            last_ms: 0,
            last_pos: PointDip { x: 0.0, y: 0.0 },
            count: 0,
        }
    }
}

impl ClickTracker {
    /// 新しいクリックを登録して回数（1〜3）を返す。前のクリックから `interval_ms` 以内で、
    /// 位置が `size`（`double_click_size`＝最初のクリックを中心とする矩形の全幅・全高）の中なら続き。
    /// 3 の次は 1 に戻る。
    pub fn register(&mut self, ms: u32, pos: PointDip, interval_ms: u32, size: SizeDip) -> u8 {
        let near = self.count > 0
            && ms.wrapping_sub(self.last_ms) <= interval_ms
            && (pos.x - self.last_pos.x).abs() <= size.w / 2.0
            && (pos.y - self.last_pos.y).abs() <= size.h / 2.0;
        self.count = if near { self.count % 3 + 1 } else { 1 };
        self.last_ms = ms;
        self.last_pos = pos;
        self.count
    }
}

/// ドラッグ中の状態（本文・ガターから始めた選択のドラッグ）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct DragState {
    /// 最後のポインタの位置（自動スクロールの方向と量に使う）
    ptr: PointDip,
}

/// 編集の前の状態（無効化の差分用）。
#[derive(Clone, Copy, Debug)]
struct Snap {
    sel: Selection,
    head_line: usize,
    top_line: usize,
    x_offset: f32,
}

/// 領域ごとの矩形（DIP）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geo {
    gutter_w: f32,
    gutter: RectDip,
    text: RectDip,
    vbar: RectDip,
    hbar: RectDip,
}

const ZERO: RectDip = RectDip {
    x: 0.0,
    y: 0.0,
    w: 0.0,
    h: 0.0,
};

/// 桁数（0 は 1 桁）。
fn digits(n: usize) -> usize {
    n.max(1).ilog10() as usize + 1
}

/// `EditorView::on_ime` の結果（単位 #5：data-model §4.1）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeAction {
    /// 呼び出し側がすることはない。
    None,
    /// 確定文字列。呼び出し側が `owner` のタブへ `EditorState::commit_ime` で入れる
    /// （アクティブなら [`EditorView::edit_with`] 経由。タブが閉じていれば捨てる）。
    Commit { owner: TabId, text: String },
}

/// IME の変換中の文字列（単位 #5：data-model §4、R-08・R-09）。表示専用で、文書は変えない。
#[derive(Debug)]
pub struct ImeView {
    /// 最初の `Composition` を受けたときのアクティブなタブ。確定はこのタブに入る
    owner: TabId,
    /// 最新の変換中の文字列
    comp: Composition,
    /// 変換を始めたときの `owner` のカーソル（バイト位置）。表示の差し込み位置
    anchor: usize,
    /// `Composition` を受けるたびに +1（`LayoutKey.revision`）
    serial: u64,
    /// キャレットの行＋変換中の文字列の整形結果。`Composition` ごとに 1 回だけ作る
    shaped: Option<ShapedLine>,
    /// 画面の拡大率（DPI / 96。下線の太さを物理ピクセルへ丸めるため）
    scale: f32,
    /// `Commit` を受けた後（次の `Composition` で `anchor` を取り直す）
    stale: bool,
    // ---- `shape_ime` が決める、行の位置の対応 ----
    /// `anchor` の行
    line: usize,
    /// 行頭からの `anchor`（バイト）
    anchor_rel: usize,
    /// 整形した範囲（行頭からのバイト。長い行は窓だけ：A-014）
    win: (usize, usize),
    /// 整形した文字列の中の差し込み位置（バイト）
    disp_anchor: usize,
    /// 窓の左端の x と、窓より後ろの推定の幅
    left_x: f32,
    tail_x: f32,
}

impl ImeView {
    fn new(owner: TabId, comp: Composition, anchor: usize, scale: f32) -> Self {
        Self {
            owner,
            comp,
            anchor,
            serial: 1,
            shaped: None,
            scale,
            stale: false,
            line: 0,
            anchor_rel: 0,
            win: (0, 0),
            disp_anchor: 0,
            left_x: 0.0,
            tail_x: 0.0,
        }
    }

    /// 変換を受けたタブ。
    pub fn owner(&self) -> TabId {
        self.owner
    }

    /// 最新の変換中の文字列。
    pub fn comp(&self) -> &Composition {
        &self.comp
    }

    /// `Composition` を受けた回数（`LayoutKey.revision`）。
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// タブ `tab` の本文に差し込んで描くか（持ち主のタブで、文字列が空でない）。
    fn shown(&self, tab: u32) -> bool {
        self.owner.0 == tab && !self.comp.text.is_empty()
    }

    /// 変換中の行全体の幅（窓の外は半角幅の見積もり）。
    fn full_width(&self) -> Option<f32> {
        self.shaped
            .as_ref()
            .map(|s| self.left_x + s.width + self.tail_x)
    }

    /// 整形した文字列のバイト位置 `d` の x（行頭から。クラスタの内側なら左端）。
    fn x_disp(&self, d: usize) -> f32 {
        let Some(s) = &self.shaped else {
            return self.left_x;
        };
        let i = s.stops.partition_point(|st| st.0 as usize <= d);
        self.left_x + if i == 0 { 0.0 } else { s.stops[i - 1].1 }
    }

    /// 変換中のカーソル（IME の示すまま。書記素境界に丸めない）の x。
    fn caret_x(&self) -> f32 {
        self.x_disp(self.disp_anchor + self.comp.cursor.min(self.comp.text.len()))
    }

    /// 元の行の位置 `rel`（行頭からのバイト）の x。`anchor` の位置は、`after_at_anchor` なら
    /// 差し込んだ文字列の後ろ（選択の始まり）、そうでなければ前（選択の終わり）。
    fn x_orig(&self, ed: &EditorState, rel: usize, after_at_anchor: bool) -> f32 {
        let p = rel.clamp(self.win.0, self.win.1);
        let slice = ed.buffer.line_text(self.line);
        let before = p < self.anchor_rel || (p == self.anchor_rel && !after_at_anchor);
        let d = if before {
            to_display(slice.byte_slice(self.win.0..p)).0.len()
        } else {
            self.disp_anchor
                + self.comp.text.len()
                + to_display(slice.byte_slice(self.anchor_rel..p)).0.len()
        };
        self.x_disp(d)
    }
}

/// 変換中の行を作る：行の表示テキストの `anchor` の位置に `comp.text` を差し込み、1 回だけ整形する
/// （`LayoutKey { owner: IME, line, revision: serial }`）。文字列が空なら整形しない。
/// 長い行（4,096 バイト超）は `anchor` の前後 1,024 バイトだけ（A-014）。
fn shape_ime(i: &mut ImeView, ed: &EditorState, shaper: &dyn TextShaper, space_w: f32) {
    let buf = &ed.buffer;
    let anchor = buf.grapheme_floor(i.anchor.min(buf.len()));
    let line = buf.line_of(anchor);
    let (ls, le) = (buf.line_start(line), buf.line_end(line));
    let len = le - ls;
    let anchor_rel = anchor.clamp(ls, le) - ls;
    let (ws, we) = if len > WINDOW_THRESHOLD {
        let (lo, hi) = (
            anchor_rel.saturating_sub(WINDOW_HALF),
            (anchor_rel + WINDOW_HALF).min(len),
        );
        let ws = if lo == 0 {
            0
        } else {
            buf.grapheme_floor(ls + lo) - ls
        };
        let we = if hi >= len {
            len
        } else {
            (buf.grapheme_floor(ls + hi) - ls).max(anchor_rel)
        };
        (ws, we)
    } else {
        (0, len)
    };
    i.line = line;
    i.anchor_rel = anchor_rel;
    i.win = (ws, we);
    i.left_x = 0.0;
    i.tail_x = 0.0;
    i.disp_anchor = 0;
    i.shaped = None;
    if i.comp.text.is_empty() {
        return;
    }
    let slice = buf.line_text(line);
    let prefix = to_display(slice.byte_slice(ws..anchor_rel)).0;
    let suffix = to_display(slice.byte_slice(anchor_rel..we)).0;
    let mut text = String::with_capacity(prefix.len() + i.comp.text.len() + suffix.len());
    text.push_str(&prefix);
    text.push_str(&i.comp.text);
    text.push_str(&suffix);
    i.disp_anchor = prefix.len();
    if len > WINDOW_THRESHOLD {
        let before = slice.byte_to_char(ws);
        let after = slice.len_chars() - slice.byte_to_char(we);
        i.left_x = before as f32 * space_w;
        i.tail_x = after as f32 * space_w;
    }
    let key = LayoutKey {
        owner: layout_owner::IME,
        line: line as u64,
        revision: i.serial,
    };
    i.shaped = Some(shaper.shape_line(key, &text, FontRole::Editor));
}

/// 文節ごとの下線（`fg`。未変換 1 DIP・変換対象 2 DIP を物理ピクセルに丸め、最低 1。
/// 行の下端から 2 DIP 上を上端にする：R-09、A-010）。本文の矩形の外は描かない。
fn paint_underlines(
    r: &mut dyn Renderer,
    i: &ImeView,
    ox: f32,
    y: f32,
    line_h: f32,
    text: RectDip,
    c: Color,
) {
    let len = i.comp.text.len();
    let scale = i.scale.max(1.0);
    let mut one = |a: usize, b: usize, target: bool| {
        let x0 = (ox + i.x_disp(i.disp_anchor + a.min(len))).max(text.x);
        let x1 = (ox + i.x_disp(i.disp_anchor + b.min(len))).min(text.right());
        if x1 <= x0 {
            return;
        }
        let px = ((if target { 2.0 } else { 1.0 }) * scale).round().max(1.0);
        let h = px / scale;
        fill(r, x0, y + line_h - h.max(2.0), x1 - x0, h, c);
    };
    if i.comp.clauses.is_empty() {
        one(0, len, false);
    } else {
        for cl in &i.comp.clauses {
            one(cl.range.start, cl.range.end, cl.target);
        }
    }
}

/// エディタ描画へ渡す Git オーバーレイ情報（単位 #21・#22、contracts/ui-app.md §3）。
#[derive(Debug, Clone, Copy, Default)]
pub struct GitEditorOverlay<'a> {
    pub hunks: &'a [DiffHunk],
    pub diff_lines: Option<&'a [DiffLineKind]>,
    pub conflicts: &'a [ConflictBlock],
}

/// エディタの表示状態（M-030、data-model §6）。
#[derive(Debug)]
pub struct EditorView {
    rect: RectDip,
    top_line: usize,
    x_offset: f32,
    h_extent: f32,
    m: Option<EditorMetrics>,
    /// ガターの桁数（`max(3, digits)` の前の値）
    gutter_digits: usize,
    cache: RefCell<LineCache>,
    click: ClickTracker,
    drag: Option<DragState>,
    /// 縦つまみのドラッグ：つまみの上端からつかんだ位置までの距離
    vdrag: Option<f32>,
    hdrag: Option<f32>,
    /// 自動スクロールのタイマーが動いているか
    timer_on: bool,
    wheel_rem_v: i32,
    wheel_rem_h: i32,
    /// 画面に出ているつまみ（変わったときだけバーを無効化する）
    shown_vthumb: RectDip,
    shown_hthumb: RectDip,
    painted: bool,
    /// 本文を表示しているタブの番号（`LayoutKey.owner` に使う：単位 #4）
    owner_tab: u32,
    /// IME の変換中の文字列（単位 #5：R-08。表示専用で、文書は変えない）
    ime: Option<ImeView>,
    /// 行の色付きの範囲の作業用（`paint` で行ごとに再利用：data-model §5）
    spans_buf: Vec<Span>,
    /// 行の色の範囲の作業用（同上）
    runs_buf: Vec<ColorRun>,
    /// 予算切れでプレーンで描いた行の範囲（含む）。Some の間だけ続きを予約している（R-11）
    syntax_pending: Option<(usize, usize)>,
    /// `TIMER_SYNTAX` が動いているか
    syntax_timer: bool,
    /// 続きの予約（`wake` かタイマー）が出ているか（二重に予約しない）
    syntax_scheduled: bool,
    /// テスト用：構文解析の予算を行数で与える（None＝時間の予算）
    syntax_budget_lines: Option<u32>,
}

impl Default for EditorView {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorView {
    /// 空の表示状態（先頭行・左端）。矩形は [`EditorView::set_rect`] で与える。
    pub fn new() -> Self {
        Self {
            rect: ZERO,
            top_line: 0,
            x_offset: 0.0,
            h_extent: 0.0,
            m: None,
            gutter_digits: 3,
            cache: RefCell::new(LineCache::new()),
            click: ClickTracker::default(),
            drag: None,
            vdrag: None,
            hdrag: None,
            timer_on: false,
            wheel_rem_v: 0,
            wheel_rem_h: 0,
            shown_vthumb: ZERO,
            shown_hthumb: ZERO,
            painted: false,
            owner_tab: 1,
            ime: None,
            spans_buf: Vec::new(),
            runs_buf: Vec::new(),
            syntax_pending: None,
            syntax_timer: false,
            syntax_scheduled: false,
            syntax_budget_lines: None,
        }
    }

    // ---- 状態の参照 ----

    /// 表示領域（クライアント座標。`Shell` のエディタ領域を 1 DIP 内側へ縮めたもの）。
    pub fn rect(&self) -> RectDip {
        self.rect
    }

    /// 表示領域を設定する（リサイズ・パネルの開閉・分割線のドラッグごと）。無効化は呼び出し側。
    pub fn set_rect(&mut self, r: RectDip) {
        self.rect = RectDip {
            x: r.x,
            y: r.y,
            w: r.w.max(0.0),
            h: r.h.max(0.0),
        };
    }

    /// 先頭に見えている行（0 始まり）。
    pub fn top_line(&self) -> usize {
        self.top_line
    }

    /// 横スクロール量（DIP）。
    pub fn x_offset(&self) -> f32 {
        self.x_offset
    }

    /// 横スクロールの範囲の元（見えている行の最長の幅 ＋ 4 桁分：A-012）。
    pub fn h_extent(&self) -> f32 {
        self.h_extent
    }

    /// フォントの測定値（取得前は `None`）。
    pub fn metrics(&self) -> Option<EditorMetrics> {
        self.m
    }

    /// `LineCache` が持っている行の数（テスト・確認用）。
    pub fn cache_len(&self) -> usize {
        self.cache.borrow().len()
    }

    fn m(&self) -> EditorMetrics {
        self.m.unwrap_or(FALLBACK)
    }

    /// 測定値を取得していなければ取得する。
    pub fn ensure_metrics(&mut self, shaper: &dyn TextShaper) {
        if self.m.is_none() {
            self.m = Some(shaper.font_metrics(FontRole::Editor));
        }
    }

    /// 測定値を取り直し、行のキャッシュを空にする（DPI の変更：R-07）。
    /// `top_line`・カーソル・選択は変えない。
    pub fn refresh_metrics(&mut self, shaper: &dyn TextShaper) {
        self.m = Some(shaper.font_metrics(FontRole::Editor));
        self.cache.get_mut().clear();
        self.painted = false;
        // 変換中の行も作り直す（次の描画で 1 回だけ整形する）
        if let Some(i) = self.ime.as_mut() {
            i.shaped = None;
        }
    }

    /// 別の文書に置き換えた後（単位 #3）：先頭行・左端に戻し、行のキャッシュを空にし、ドラッグ・
    /// 自動スクロールを終える。フォントの測定値と表示領域は変えない。無効化は呼び出し側。
    pub fn reset_document(&mut self, win: &dyn UiWindow) {
        self.stop_timer(win);
        self.drag = None;
        self.vdrag = None;
        self.hdrag = None;
        self.top_line = 0;
        self.x_offset = 0.0;
        self.h_extent = 0.0;
        self.gutter_digits = 3;
        self.wheel_rem_v = 0;
        self.wheel_rem_h = 0;
        self.cache.get_mut().clear();
        self.painted = false;
        self.drop_syntax_pending(win);
    }

    /// アクティブなタブの表示位置の作業コピー（タブを切り替える直前に `Tab.view` へ書き戻す：R-06）。
    pub fn save_view(&self) -> TabView {
        TabView {
            top_line: self.top_line,
            scroll_x: self.x_offset,
        }
    }

    /// タブの切り替え後（単位 #4：R-06、R-07）：[`EditorView::reset_document`] と同じ後始末（ドラッグ・
    /// 自動スクロールを終え、行のキャッシュを空にし、ホイールの端数を捨てる）をして、`view` の
    /// 表示位置を復元する。`top_line` は `line_count − 1` で丸める。`owner_tab` は新しいタブの番号で、
    /// 以後の本文の `LayoutKey.owner`（[`text_owner`]）になる。フォントの測定値・表示領域は変えない。
    /// 無効化は呼び出し側。
    pub fn load_view(
        &mut self,
        win: &dyn UiWindow,
        view: TabView,
        line_count: usize,
        owner_tab: u32,
    ) {
        self.reset_document(win);
        self.top_line = view.top_line.min(line_count.saturating_sub(1));
        self.x_offset = view.scroll_x.max(0.0);
        self.owner_tab = owner_tab;
        self.cache.get_mut().set_owner(text_owner(owner_tab));
    }

    /// 本文を表示しているタブの番号（テスト・確認用）。
    pub fn owner_tab(&self) -> u32 {
        self.owner_tab
    }

    /// タブが 0 個のときの表示（単位 #4：A-006、data-model §8）：背景 `bg` に案内
    /// （[`messages::EMPTY_HINT`]）を領域の中央に `line_number` 色で描く。`dirty` に交差しなければ何もしない。
    pub fn paint_empty(&self, r: &mut dyn Renderer, theme: &Theme, dirty: RectDip) {
        let rect = self.rect;
        if !rect.intersects(&dirty) {
            return;
        }
        r.fill_rect(rect, theme.bg);
        let sz = r.measure_text(messages::EMPTY_HINT, FontRole::Ui);
        let o = PointDip {
            x: rect.x + ((rect.w - sz.w) / 2.0).max(0.0),
            y: rect.y + ((rect.h - sz.h) / 2.0).max(0.0),
        };
        r.draw_text(messages::EMPTY_HINT, FontRole::Ui, o, theme.line_number);
    }

    /// `WM_DPICHANGED` の後（T048）：測定値の取り直しと全体の無効化（FR-035、AC-052）。
    pub fn dpi_changed(&mut self, win: &dyn UiWindow) {
        self.refresh_metrics(win.shaper());
        win.invalidate(None);
    }

    fn geo(&self) -> Geo {
        let m = self.m();
        let r = self.rect;
        let gutter_w = self.gutter_digits.max(3) as f32 * m.digit_w + GUTTER_PAD;
        let text_w = (r.w - gutter_w - BAR_W).max(0.0);
        let text_h = (r.h - BAR_W).max(0.0);
        let text = RectDip {
            x: r.x + gutter_w,
            y: r.y,
            w: text_w,
            h: text_h,
        };
        Geo {
            gutter_w,
            gutter: RectDip {
                x: r.x,
                y: r.y,
                w: gutter_w.min(r.w),
                h: text_h,
            },
            text,
            vbar: RectDip {
                x: r.x + (r.w - BAR_W).max(0.0),
                y: r.y,
                w: BAR_W.min(r.w),
                h: text_h,
            },
            hbar: RectDip {
                x: text.x,
                y: r.y + (r.h - BAR_W).max(0.0),
                w: text_w,
                h: BAR_W.min(r.h),
            },
        }
    }

    /// ガターの幅（DIP）。
    pub fn gutter_width(&self) -> f32 {
        self.geo().gutter_w
    }

    /// 本文の矩形（ガター・スクロールバーを除く）。
    pub fn text_rect(&self) -> RectDip {
        self.geo().text
    }

    /// 縦スクロールバーの溝の矩形。
    pub fn vbar_rect(&self) -> RectDip {
        self.geo().vbar
    }

    /// 横スクロールバーの溝の矩形。
    pub fn hbar_rect(&self) -> RectDip {
        self.geo().hbar
    }

    /// 本文の左端（クライアント座標の DIP、横スクロール前。`probe` の `text_left`）。
    pub fn text_left(&self) -> f32 {
        self.geo().text.x
    }

    /// 本文の上端（`probe` の `text_top`）。
    pub fn text_top(&self) -> f32 {
        self.rect.y
    }

    /// 行の高さ（DIP。`probe` の `line_h`）。
    pub fn line_h(&self) -> f32 {
        self.m().line_h
    }

    /// 点が表示領域の中か（スクロールバーを含む）。
    pub fn contains(&self, p: PointDip) -> bool {
        self.rect.contains(p)
    }

    /// 点が本文の矩形の中か（I ビーム：FR-008。ガター・スクロールバーは含まない）。
    pub fn in_text_area(&self, p: PointDip) -> bool {
        self.geo().text.contains(p)
    }

    /// 選択・つまみ・スクロールバーのドラッグ中か（`Move`／`Up` を `Shell` でなくこちらへ送る）。
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some() || self.vdrag.is_some() || self.hdrag.is_some()
    }

    /// 自動スクロールのタイマーが動いているか。
    pub fn autoscroll_active(&self) -> bool {
        self.timer_on
    }

    fn full_rows(&self) -> usize {
        let m = self.m();
        ((self.geo().text.h / m.line_h).floor() as usize).max(1)
    }

    fn vis_rows(&self) -> usize {
        let m = self.m();
        (self.geo().text.h / m.line_h).ceil().max(0.0) as usize
    }

    /// PageUp／PageDown の量：`floor(本文の高さ / 行の高さ) − 1`（最小 1：A-009）。
    pub fn page_lines(&self) -> usize {
        self.full_rows().saturating_sub(1).max(1)
    }

    /// ガターの桁数を更新する。変わったら true（本文の位置が動くので全体を無効化する：R-10）。
    fn set_line_count(&mut self, lines: usize) -> bool {
        let d = digits(lines).max(3);
        let changed = d != self.gutter_digits.max(3);
        self.gutter_digits = d;
        changed
    }

    // ---- キー・文字 ----

    /// キー押下を編集コマンドへ翻訳する（M-030 §4.3）。`Shell` が処理しなかったキーだけを渡す。
    /// IME 変換中・割り当てのないキー（Insert、Ctrl+↑↓ など）は `None`。Alt は Alt+↑↓（行の移動・複製）
    /// だけ受ける。`Ctrl+]`／`Ctrl+[` は字下げの単位を知らないので `Indent::Tab` を仮に入れて返す
    /// （アプリ側が文書から決めた単位に差し替える：R-08）。
    pub fn on_key(&self, e: &KeyEvent) -> Option<EditCmd> {
        if e.composing {
            return None;
        }
        let (ctrl, shift) = (e.ctrl, e.shift);
        if e.alt {
            if ctrl {
                return None;
            }
            let down = match e.vk {
                key::UP => false,
                key::DOWN => true,
                _ => return None,
            };
            return Some(if shift {
                EditCmd::CopyLines { down }
            } else {
                EditCmd::MoveLines { down }
            });
        }
        if ctrl {
            match e.vk {
                0x4B if shift => return Some(EditCmd::DeleteLines),
                0x4C if !shift => return Some(EditCmd::SelectLine),
                key::RETURN => return Some(EditCmd::InsertLine { above: shift }),
                0xDD | 0xDB if !shift => {
                    return Some(EditCmd::Indent {
                        outdent: e.vk == 0xDB,
                        unit: ulide_core::editor::lines::Indent::Tab,
                    });
                }
                _ => {}
            }
        }
        let mv = |dir| Some(EditCmd::Move { dir, extend: shift });
        match e.vk {
            key::LEFT => mv(if ctrl {
                MoveDir::WordLeft
            } else {
                MoveDir::Left
            }),
            key::RIGHT => mv(if ctrl {
                MoveDir::WordRight
            } else {
                MoveDir::Right
            }),
            key::UP if !ctrl => mv(MoveDir::Up),
            key::DOWN if !ctrl => mv(MoveDir::Down),
            key::HOME => mv(if ctrl {
                MoveDir::DocStart
            } else {
                MoveDir::LineStart
            }),
            key::END => mv(if ctrl {
                MoveDir::DocEnd
            } else {
                MoveDir::LineEnd
            }),
            key::PRIOR if !ctrl => mv(MoveDir::PageUp),
            key::NEXT if !ctrl => mv(MoveDir::PageDown),
            key::RETURN if !ctrl => Some(EditCmd::Newline),
            key::TAB if !ctrl => Some(if shift {
                EditCmd::ShiftTab
            } else {
                EditCmd::Tab
            }),
            key::BACK => match (ctrl, shift) {
                (false, _) => Some(EditCmd::DeleteBack),
                (true, false) => Some(EditCmd::DeleteWordBack),
                _ => None,
            },
            key::DELETE => match (ctrl, shift) {
                (false, false) => Some(EditCmd::DeleteForward),
                (true, false) => Some(EditCmd::DeleteWordForward),
                _ => None,
            },
            _ => None,
        }
    }

    /// `WM_CHAR` の文字列 → 挿入（M-030 §4.3）。空なら `None`。
    pub fn on_char(&self, text: &str) -> Option<EditCmd> {
        (!text.is_empty()).then(|| EditCmd::Insert(text.to_owned()))
    }

    // ---- 編集コマンドの実行 ----

    fn snap(&self, ed: &EditorState) -> Snap {
        Snap {
            sel: ed.sel,
            head_line: ed.buffer.line_of(ed.sel.head),
            top_line: self.top_line,
            x_offset: self.x_offset,
        }
    }

    /// `cmd` を実行する。`ViewMetrics` を行のキャッシュから作って `EditorState::apply` を呼び、
    /// 結果に応じてスクロール（FR-011：カーソルが見える最小量。PageUp／Down は `top_line` も同じ
    /// 行数：A-009）と無効化（R-10）を行う。マウスのコマンドはスクロールしない。
    pub fn apply(
        &mut self,
        ed: &mut EditorState,
        cmd: EditCmd,
        win: &dyn UiWindow,
        now: Instant,
    ) -> Result<EditOutcome, EditRejected> {
        let shaper = win.shaper();
        self.ensure_metrics(shaper);
        let m = self.m();
        let mouse = matches!(cmd, EditCmd::Mouse { .. } | EditCmd::MouseDrag { .. });
        let page_dir = match cmd {
            EditCmd::Move {
                dir: MoveDir::PageUp,
                ..
            } => Some(true),
            EditCmd::Move {
                dir: MoveDir::PageDown,
                ..
            } => Some(false),
            _ => None,
        };
        let snap = self.snap(ed);
        let page_lines = self.page_lines();
        // Rope の複製は O(1)。closure が借りる間 `ed` を可変に使うため。
        let buf = ed.buffer.clone();
        let out = {
            let cache = &self.cache;
            let ctx = Ctx {
                buf: &buf,
                shaper,
                space_w: m.space_w,
            };
            let xf = |l: usize, p: usize| cache.borrow_mut().x_of(&ctx, l, p);
            let pf = |l: usize, x: f32| cache.borrow_mut().pos_at_x(&ctx, l, x);
            let vm = ViewMetrics {
                page_lines,
                x_of: &xf,
                pos_at_x: &pf,
            };
            ed.apply(cmd, &vm, now)?
        };
        self.after_apply(ed, &out, &snap, page_dir, !mouse, win);
        Ok(out)
    }

    /// 実行後の処理：キャッシュの無効化 → スクロール → 画面の無効化（R-10）。
    fn after_apply(
        &mut self,
        ed: &EditorState,
        out: &EditOutcome,
        snap: &Snap,
        page_dir: Option<bool>,
        ensure: bool,
        win: &dyn UiWindow,
    ) {
        let shaper = win.shaper();
        let lines = ed.buffer.line_count();
        if out.text_changed {
            let cache = self.cache.get_mut();
            match &out.changed {
                Some(ch) if out.lines_delta == 0 => cache.invalidate_lines(ch.start, Some(ch.end)),
                Some(ch) => cache.invalidate_lines(ch.start, None),
                None => cache.clear(),
            }
        }
        let head_line = ed.buffer.line_of(ed.sel.head);
        if let Some(up) = page_dir {
            let delta = head_line.abs_diff(snap.head_line);
            self.top_line = if up {
                self.top_line.saturating_sub(delta)
            } else {
                self.top_line + delta
            };
        }
        self.top_line = self.top_line.min(lines - 1);
        let digits_changed = self.set_line_count(lines);
        if ensure {
            self.ensure_vertical(head_line);
        }
        self.update_h_extent(ed, shaper);
        if ensure {
            self.ensure_horizontal(ed, shaper);
        }
        self.clamp_x();
        let vis = self.vis_rows();
        self.cache
            .get_mut()
            .trim(self.top_line, self.top_line + vis);

        let scrolled = self.top_line != snap.top_line || self.x_offset != snap.x_offset;
        if scrolled || digits_changed {
            win.invalidate(Some(self.rect));
            return;
        }
        self.invalidate_rows(ed, out, snap, head_line, win);
        if self.painted {
            let g = self.geo();
            let vt = self.vthumb(lines);
            if vt != self.shown_vthumb {
                self.shown_vthumb = vt;
                win.invalidate(Some(g.vbar));
            }
            let ht = self.hthumb();
            if ht != self.shown_hthumb {
                self.shown_hthumb = ht;
                win.invalidate(Some(g.hbar));
            }
        }
    }

    /// 変わった行・カーソルの行・選択の変わった行の矩形だけを無効化する（R-10）。
    fn invalidate_rows(
        &self,
        ed: &EditorState,
        out: &EditOutcome,
        snap: &Snap,
        head_line: usize,
        win: &dyn UiWindow,
    ) {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        if out.text_changed {
            match &out.changed {
                // 行数が変わったら、変わった行から下すべて（R-10）
                Some(ch) if out.lines_delta != 0 => ranges.push((ch.start, usize::MAX)),
                Some(ch) => ranges.push((ch.start, ch.end.saturating_sub(1).max(ch.start))),
                None => {
                    win.invalidate(Some(self.rect));
                    return;
                }
            }
        }
        if out.cursor_moved || out.text_changed {
            // 現在行の背景・行番号・キャレット
            ranges.push((snap.head_line, snap.head_line));
            ranges.push((head_line, head_line));
        }
        if out.cursor_moved && (!snap.sel.is_empty() || !ed.sel.is_empty()) {
            if snap.sel.anchor == ed.sel.anchor {
                // 起点が同じなら、頭の行の間だけが変わる
                ranges.push((snap.head_line.min(head_line), snap.head_line.max(head_line)));
            } else {
                for s in [snap.sel, ed.sel] {
                    if !s.is_empty() {
                        let r = s.range();
                        ranges.push((ed.buffer.line_of(r.start), ed.buffer.line_of(r.end)));
                    }
                }
            }
        }
        ranges.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (a, b) in ranges {
            match merged.last_mut() {
                Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        for (a, b) in merged {
            if let Some(r) = self.rows_rect(a, b) {
                win.invalidate(Some(r));
            }
        }
    }

    /// 行 `a..=b` のうち見えている部分の矩形（全幅）。見えなければ `None`。
    fn rows_rect(&self, a: usize, b: usize) -> Option<RectDip> {
        let m = self.m();
        let vis = self.vis_rows();
        if vis == 0 {
            return None;
        }
        let lo = a.max(self.top_line);
        let hi = b.min(self.top_line + vis - 1);
        if lo > hi {
            return None;
        }
        let y = self.rect.y + (lo - self.top_line) as f32 * m.line_h;
        let h = ((hi - lo + 1) as f32 * m.line_h).min(self.rect.bottom() - y);
        (h > 0.0).then_some(RectDip {
            x: self.rect.x,
            y,
            w: self.rect.w,
            h,
        })
    }

    // ---- スクロール ----

    /// 縦：カーソルの行が見える最小量だけ動かす（FR-011）。
    fn ensure_vertical(&mut self, head_line: usize) {
        let full = self.full_rows();
        if head_line < self.top_line {
            self.top_line = head_line;
        } else if head_line >= self.top_line + full {
            self.top_line = head_line + 1 - full;
        }
    }

    /// 横：カーソルの x が、左右に 4 桁分の余白を残して見えるように動かす（FR-011）。
    fn ensure_horizontal(&mut self, ed: &EditorState, shaper: &dyn TextShaper) {
        let m = self.m();
        let head = ed.sel.head;
        let line = ed.buffer.line_of(head);
        let ctx = Ctx {
            buf: &ed.buffer,
            shaper,
            space_w: m.space_w,
        };
        let x = self.cache.get_mut().x_of(&ctx, line, head);
        self.ensure_x(x);
    }

    /// 行頭からの x が、左右に 4 桁分の余白を残して見える最小量だけ `x_offset` を動かす。
    fn ensure_x(&mut self, x: f32) {
        let m = self.m();
        let text_w = self.geo().text.w;
        let margin = (H_MARGIN_COLS * m.space_w).min(text_w / 4.0);
        if x - margin < self.x_offset {
            self.x_offset = (x - margin).max(0.0);
        } else if x + margin > self.x_offset + text_w {
            self.x_offset = x + margin - text_w;
        }
    }

    /// 見えている行の最長の幅 ＋ 4 桁分（A-012）。内容全体は見ない。
    fn update_h_extent(&mut self, ed: &EditorState, shaper: &dyn TextShaper) {
        let m = self.m();
        let text_w = self.geo().text.w;
        let lines = ed.buffer.line_count();
        let last = (self.top_line + self.vis_rows()).min(lines);
        let ctx = Ctx {
            buf: &ed.buffer,
            shaper,
            space_w: m.space_w,
        };
        let (lo, hi) = (self.x_offset, self.x_offset + text_w);
        // 変換中の行は、差し込んだ文字列の分だけ広い
        let ime_w = self
            .ime
            .as_ref()
            .filter(|i| i.shown(self.owner_tab) && (self.top_line..last).contains(&i.line))
            .and_then(ImeView::full_width)
            .unwrap_or(0.0);
        let cache = self.cache.get_mut();
        let widest = (self.top_line..last)
            .map(|l| cache.entry(&ctx, l, Want::X(lo, hi)).full_width())
            .fold(ime_w, f32::max);
        self.h_extent = widest + H_MARGIN_COLS * m.space_w;
    }

    fn max_x(&self) -> f32 {
        (self.h_extent - self.geo().text.w).max(0.0)
    }

    fn clamp_x(&mut self) {
        self.x_offset = self.x_offset.clamp(0.0, self.max_x());
    }

    /// スクロール位置を設定する（範囲に収める）。変わったら表示領域を無効化する。
    /// カーソルは動かさない（FR-012）。
    pub fn scroll_to(
        &mut self,
        ed: &EditorState,
        win: &dyn UiWindow,
        top_line: usize,
        x_offset: f32,
    ) {
        let shaper = win.shaper();
        self.ensure_metrics(shaper);
        let (old_top, old_x) = (self.top_line, self.x_offset);
        self.top_line = top_line.min(ed.buffer.line_count() - 1);
        if self.top_line != old_top {
            // 見える行が変わるので範囲を更新する（A-012）
            self.x_offset = x_offset;
            self.update_h_extent(ed, shaper);
        }
        self.x_offset = x_offset;
        self.clamp_x();
        if self.top_line != old_top || self.x_offset != old_x {
            let vis = self.vis_rows();
            self.cache
                .get_mut()
                .trim(self.top_line, self.top_line + vis);
            win.invalidate(Some(self.rect));
        }
    }

    /// 縦に `delta` 行スクロールする（正＝下へ。Ctrl+↑↓。カーソルは動かさない）。範囲はホイールと同じ。
    pub fn scroll_lines(&mut self, delta: isize, ed: &EditorState, win: &dyn UiWindow) {
        let top = self.top_line.saturating_add_signed(delta);
        self.scroll_to(ed, win, top, self.x_offset);
    }

    /// ホイールの量（行数。`delta` と同じ向きが正）。`WHEEL_PAGESCROLL` は 1 画面。
    fn wheel_lines(rem: &mut i32, delta: i16, lines: u32, page: usize) -> i32 {
        let unit = if lines == u32::MAX {
            page.max(1) as i32
        } else {
            lines.min(1000) as i32
        };
        let total = *rem + i32::from(delta) * unit;
        *rem = total % 120;
        total / 120
    }

    fn wheel(
        &mut self,
        delta: i16,
        horizontal: bool,
        shift: bool,
        ed: &EditorState,
        win: &dyn UiWindow,
    ) {
        let m = self.m();
        if horizontal {
            // Shift＋縦ホイール（上＝正）は左へ、横ホイール（右へ倒す＝正）は右へ
            let dir = if shift { -1.0 } else { 1.0 };
            let lines = win.wheel_scroll_lines();
            let n = Self::wheel_lines(&mut self.wheel_rem_h, delta, lines, 1);
            let dx = dir * n as f32 * H_MARGIN_COLS * m.space_w;
            let x = (self.x_offset + dx).max(0.0);
            self.scroll_to(ed, win, self.top_line, x);
        } else {
            let lines = win.wheel_scroll_lines();
            let page = self.page_lines();
            let n = Self::wheel_lines(&mut self.wheel_rem_v, delta, lines, page);
            let top = if n >= 0 {
                self.top_line.saturating_sub(n as usize)
            } else {
                self.top_line.saturating_add(n.unsigned_abs() as usize)
            };
            self.scroll_to(ed, win, top, self.x_offset);
        }
    }

    // ---- スクロールバー ----

    /// 縦つまみの矩形。範囲は `0..=行数 − 1`（最終行が先頭に来るまで：SCR-001 §2.3 No.6）。
    fn vthumb(&self, lines: usize) -> RectDip {
        let m = self.m();
        let track = self.geo().vbar;
        let max_top = lines.saturating_sub(1);
        let rows = (track.h / m.line_h).max(0.0);
        let total = max_top as f32 + rows.max(1.0);
        let len = (track.h * rows / total).clamp(THUMB_MIN.min(track.h), track.h);
        let y = if max_top == 0 {
            track.y
        } else {
            track.y + (track.h - len) * self.top_line.min(max_top) as f32 / max_top as f32
        };
        RectDip {
            x: track.x,
            y,
            w: track.w,
            h: len,
        }
    }

    /// 横つまみの矩形。範囲は `0..=max(0, h_extent − 本文の幅)`。
    fn hthumb(&self) -> RectDip {
        let g = self.geo();
        let track = g.hbar;
        let max_x = self.max_x();
        let len = if max_x <= 0.0 || self.h_extent <= 0.0 {
            track.w
        } else {
            (track.w * g.text.w / self.h_extent).clamp(THUMB_MIN.min(track.w), track.w)
        };
        let x = if max_x <= 0.0 {
            track.x
        } else {
            track.x + (track.w - len) * (self.x_offset / max_x).clamp(0.0, 1.0)
        };
        RectDip {
            x,
            y: track.y,
            w: len,
            h: track.h,
        }
    }

    // ---- マウス ----

    /// マウスイベントを処理する。処理したら true（ホイール・本文／ガター／バー上の左ボタン・
    /// ドラッグ中の `Move`／`Up`）。左ボタンの押下は `Shell` がフォーカスを移した後に渡す。
    pub fn on_mouse(&mut self, e: &MouseEvent, ed: &mut EditorState, win: &dyn UiWindow) -> bool {
        self.ensure_metrics(win.shaper());
        match e.kind {
            MouseKind::Wheel { delta, horizontal } => {
                if !self.rect.contains(e.pos) {
                    return false;
                }
                self.wheel(delta, horizontal, e.shift, ed, win);
                true
            }
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                self.mouse_down(e, ed, win)
            }
            MouseKind::Move => self.mouse_move(e.pos, ed, win),
            MouseKind::Up if e.button == MouseButton::Left => self.mouse_up(win),
            _ => false,
        }
    }

    fn mouse_down(&mut self, e: &MouseEvent, ed: &mut EditorState, win: &dyn UiWindow) -> bool {
        let p = e.pos;
        let g = self.geo();
        let lines = ed.buffer.line_count();
        if g.vbar.contains(p) {
            let t = self.vthumb(lines);
            if t.contains(p) {
                self.vdrag = Some(p.y - t.y);
                win.capture(true);
            } else {
                // 溝のクリック：1 画面分（A-013）
                let page = self.page_lines();
                let top = if p.y < t.y {
                    self.top_line.saturating_sub(page)
                } else {
                    self.top_line + page
                };
                self.scroll_to(ed, win, top, self.x_offset);
            }
            true
        } else if g.hbar.contains(p) {
            let t = self.hthumb();
            if t.contains(p) {
                self.hdrag = Some(p.x - t.x);
                win.capture(true);
            } else {
                let page = g.text.w;
                let x = if p.x < t.x {
                    self.x_offset - page
                } else {
                    self.x_offset + page
                };
                self.scroll_to(ed, win, self.top_line, x.max(0.0));
            }
            true
        } else if g.text.contains(p) || g.gutter.contains(p) {
            let in_gutter = g.gutter.contains(p);
            let clicks =
                self.click
                    .register(e.time_ms, p, win.double_click_ms(), win.double_click_size());
            // 行番号の欄のクリックはその行の行頭（A-011）
            let clicks = if in_gutter { 1 } else { clicks };
            let pos = self.hit_pos(ed, win.shaper(), p, false);
            let cmd = EditCmd::Mouse {
                pos,
                clicks,
                shift: e.shift,
            };
            let _ = self.apply(ed, cmd, win, Instant::now());
            self.drag = Some(DragState { ptr: p });
            win.capture(true);
            true
        } else {
            false
        }
    }

    fn mouse_move(&mut self, p: PointDip, ed: &mut EditorState, win: &dyn UiWindow) -> bool {
        if let Some(grab) = self.vdrag {
            let lines = ed.buffer.line_count();
            let g = self.geo();
            let t = self.vthumb(lines);
            let span = (g.vbar.h - t.h).max(1.0);
            let ratio = ((p.y - grab - g.vbar.y) / span).clamp(0.0, 1.0);
            let top = (ratio * lines.saturating_sub(1) as f32).round() as usize;
            self.scroll_to(ed, win, top, self.x_offset);
            return true;
        }
        if let Some(grab) = self.hdrag {
            let g = self.geo();
            let t = self.hthumb();
            let span = (g.hbar.w - t.w).max(1.0);
            let ratio = ((p.x - grab - g.hbar.x) / span).clamp(0.0, 1.0);
            self.scroll_to(ed, win, self.top_line, ratio * self.max_x());
            return true;
        }
        if self.drag.is_none() {
            return false;
        }
        self.drag = Some(DragState { ptr: p });
        let pos = self.hit_pos(ed, win.shaper(), p, true);
        let _ = self.apply(ed, EditCmd::MouseDrag { pos }, win, Instant::now());
        // 本文の上下の外にいる間だけ自動スクロールのタイマーを動かす（FR-009、ASM-101）
        let t = self.geo().text;
        let outside = p.y < t.y || p.y >= t.bottom();
        if outside && !self.timer_on {
            win.set_timer(AUTOSCROLL_TIMER, AUTOSCROLL_MS);
            self.timer_on = true;
        } else if !outside {
            self.stop_timer(win);
        }
        true
    }

    fn mouse_up(&mut self, win: &dyn UiWindow) -> bool {
        let active = self.is_dragging();
        self.drag = None;
        self.vdrag = None;
        self.hdrag = None;
        self.stop_timer(win);
        if active {
            win.capture(false);
        }
        active
    }

    fn stop_timer(&mut self, win: &dyn UiWindow) {
        if self.timer_on {
            win.kill_timer(AUTOSCROLL_TIMER);
            self.timer_on = false;
        }
    }

    /// `WM_CAPTURECHANGED`：ドラッグと自動スクロールを終える。通常の解放の後に来ても無害。
    pub fn capture_lost(&mut self, win: &dyn UiWindow) {
        self.drag = None;
        self.vdrag = None;
        self.hdrag = None;
        self.stop_timer(win);
    }

    /// `WM_TIMER`：自動スクロールの 1 回分（本文の外の距離に応じて 1〜3 行）。処理したら true。
    pub fn on_timer(&mut self, id: TimerId, ed: &mut EditorState, win: &dyn UiWindow) -> bool {
        if id != AUTOSCROLL_TIMER {
            return false;
        }
        let Some(d) = self.drag else {
            self.stop_timer(win);
            return true;
        };
        let m = self.m();
        let t = self.geo().text;
        let p = d.ptr;
        let step = |dist: f32| (1 + (dist / (2.0 * m.line_h)) as usize).min(3);
        let lines = ed.buffer.line_count();
        let top = if p.y < t.y {
            self.top_line.saturating_sub(step(t.y - p.y))
        } else if p.y >= t.bottom() {
            (self.top_line + step(p.y - t.bottom())).min(lines - 1)
        } else {
            self.stop_timer(win);
            return true;
        };
        self.scroll_to(ed, win, top, self.x_offset);
        // 選択を、新しい端の行まで伸ばす
        let edge = PointDip {
            x: p.x,
            y: p.y.clamp(t.y, (t.bottom() - 1.0).max(t.y)),
        };
        let pos = self.hit_pos(ed, win.shaper(), edge, true);
        let _ = self.apply(ed, EditCmd::MouseDrag { pos }, win, Instant::now());
        true
    }

    /// 点 → バイト位置。ガターは行頭（A-011）。ドラッグ中は見えている行に収め、x は本文の左端で止める。
    fn hit_pos(&self, ed: &EditorState, shaper: &dyn TextShaper, p: PointDip, drag: bool) -> usize {
        let m = self.m();
        let g = self.geo();
        let lines = ed.buffer.line_count();
        let row = ((p.y - self.rect.y) / m.line_h).floor() as i64;
        let mut line = (self.top_line as i64 + row).clamp(0, lines as i64 - 1) as usize;
        if drag {
            let bottom = self.top_line + self.vis_rows().max(1) - 1;
            line = line.clamp(self.top_line.min(lines - 1), bottom.min(lines - 1));
        } else if p.x < g.text.x {
            return ed.buffer.line_start(line);
        }
        let x = (p.x - g.text.x).max(0.0) + self.x_offset;
        let ctx = Ctx {
            buf: &ed.buffer,
            shaper,
            space_w: m.space_w,
        };
        let pos = self.cache.borrow_mut().pos_at_x(&ctx, line, x);
        pos.clamp(ed.buffer.line_start(line), ed.buffer.line_end(line))
    }

    // ---- IME（単位 #5：data-model §4・§4.1、R-08・R-09） ----

    /// 変換中の文字列（なければ `None`）。
    pub fn ime(&self) -> Option<&ImeView> {
        self.ime.as_ref()
    }

    /// 変換中のタブ（確定が入る先）。
    pub fn ime_owner(&self) -> Option<TabId> {
        self.ime.as_ref().map(|i| i.owner)
    }

    /// 変換中か（`End`・フォーカスの喪失・持ち主のタブが閉じるまで true）。
    pub fn is_composing(&self) -> bool {
        self.ime.is_some()
    }

    /// 持ち主のタブが閉じた：変換中の文字列を捨てる（届く `Commit` は捨てられる）。表示は閉じた後の
    /// タブの切り替えで全体が描き直されるので、無効化はしない。
    pub fn ime_owner_closed(&mut self, tab: TabId) {
        if self.ime.as_ref().is_some_and(|i| i.owner == tab) {
            self.ime = None;
        }
    }

    /// 測定用（`EditorProbe.ime`）：(変換中の文字列のバイト数, その FNV-1a, 変換中のカーソル)。
    /// 変換中でなければ全部 0。文字列そのものは返さない（原則 V）。
    pub fn ime_probe(&self) -> (usize, u64, usize) {
        match &self.ime {
            None => (0, 0, 0),
            Some(i) => (
                i.comp.text.len(),
                fnv1a(i.comp.text.as_bytes()),
                i.comp.cursor,
            ),
        }
    }

    /// IME の通知を受ける（data-model §4.1）。`active` は今のアクティブなタブ、`ed` はその
    /// `EditorState`（タブが無いときは `Composition` を渡さない：IME が無効になっている）。
    ///
    /// - `Composition`：変換中の文字列を更新し、キャレットの行だけ無効化し、変換中のカーソルが
    ///   見える最小量だけ横へスクロールする（A-006）。整形は 1 回。最初の空の `Composition` は無視。
    /// - `Commit`：[`ImeAction::Commit`] を返す（変換中の表示は消し、`End` で `ime` を捨てる）。
    /// - `End`：`ime` を捨てて行を無効化する。
    pub fn on_ime(
        &mut self,
        ev: ImeEvent,
        active: TabId,
        ed: &EditorState,
        win: &dyn UiWindow,
    ) -> ImeAction {
        self.on_ime_with(ev, active, ed, win, win.shaper())
    }

    fn on_ime_with(
        &mut self,
        ev: ImeEvent,
        active: TabId,
        ed: &EditorState,
        win: &dyn UiWindow,
        shaper: &dyn TextShaper,
    ) -> ImeAction {
        match ev {
            ImeEvent::Composition(c) => {
                let scale = match win.dpi() {
                    0 => 1.0,
                    d => d as f32 / 96.0,
                };
                if let Some(i) = self.ime.as_mut() {
                    if i.stale {
                        // 確定の後に続けて始まった変換：確定した文字列の後ろから
                        i.owner = active;
                        i.anchor = ed.sel.head;
                        i.stale = false;
                    }
                    i.comp = c;
                    i.serial += 1;
                    i.scale = scale;
                } else if c.text.is_empty() {
                    return ImeAction::None;
                } else {
                    self.ime = Some(ImeView::new(active, c, ed.sel.head, scale));
                }
                self.ime_refresh(ed, win, shaper);
                ImeAction::None
            }
            ImeEvent::Commit(text) => {
                let tab = self.owner_tab;
                let owner = self.ime.as_ref().map_or(active, |i| i.owner);
                let mut row = None;
                if let Some(i) = self.ime.as_mut() {
                    if i.shown(tab) {
                        row = Some(i.line);
                    }
                    i.comp = Composition::default();
                    i.shaped = None;
                    i.stale = true;
                }
                if let Some(r) = row.and_then(|l| self.rows_rect(l, l)) {
                    win.invalidate(Some(r));
                }
                ImeAction::Commit { owner, text }
            }
            ImeEvent::End => {
                self.end_ime(Some(ed), win, shaper);
                ImeAction::None
            }
        }
    }

    /// `Composition` の後：行を作り（1 回だけ整形）、見える最小量だけスクロールし、無効化する。
    fn ime_refresh(&mut self, ed: &EditorState, win: &dyn UiWindow, shaper: &dyn TextShaper) {
        self.ensure_metrics(shaper);
        let m = self.m();
        let tab = self.owner_tab;
        let Some(i) = self.ime.as_mut().filter(|i| i.owner.0 == tab) else {
            return; // 持ち主でないタブが表示中：描かない
        };
        shape_ime(i, ed, shaper, m.space_w);
        let line = i.line;
        let cursor_x = i.shaped.is_some().then(|| i.caret_x());
        let old_x = self.x_offset;
        self.update_h_extent(ed, shaper);
        if let Some(x) = cursor_x {
            self.ensure_x(x);
        }
        self.clamp_x();
        self.invalidate_ime(line, old_x != self.x_offset, win);
    }

    /// 変換中の行の無効化：横スクロールしたら全体、そうでなければその行だけ（＋つまみが変わったら横バー）。
    fn invalidate_ime(&mut self, line: usize, scrolled: bool, win: &dyn UiWindow) {
        if scrolled {
            win.invalidate(Some(self.rect));
            return;
        }
        if let Some(r) = self.rows_rect(line, line) {
            win.invalidate(Some(r));
        }
        if self.painted {
            let ht = self.hthumb();
            if ht != self.shown_hthumb {
                self.shown_hthumb = ht;
                win.invalidate(Some(self.geo().hbar));
            }
        }
    }

    /// 変換の終わり（`End`・フォーカスの喪失）：`ime` を捨て、行を無効化する。変換中の文字列で広がっていた
    /// 横スクロールの範囲を元に戻す。`ed` が無ければ（タブが無い）全体を無効化する。
    fn end_ime(&mut self, ed: Option<&EditorState>, win: &dyn UiWindow, shaper: &dyn TextShaper) {
        let Some(i) = self.ime.take() else {
            return;
        };
        if i.owner.0 != self.owner_tab {
            return;
        }
        let Some(ed) = ed else {
            win.invalidate(Some(self.rect));
            return;
        };
        self.ensure_metrics(shaper);
        let old_x = self.x_offset;
        self.update_h_extent(ed, shaper);
        self.clamp_x();
        self.invalidate_ime(i.line, old_x != self.x_offset, win);
    }

    /// `WM_SETFOCUS`／`WM_KILLFOCUS`（`WindowHandler::focus_changed`）：失ったら変換中の文字列を捨てて
    /// キャレットの行を無効化する（確定は platform が先に済ませる：R-07、U06）。`ed` はアクティブな
    /// タブの `EditorState`（無ければ `None`）。
    pub fn focus_changed(&mut self, focused: bool, ed: Option<&EditorState>, win: &dyn UiWindow) {
        if !focused {
            self.end_ime(ed, win, win.shaper());
        }
    }

    /// `IMR_QUERYCHARPOSITION`：変換中の文字列の位置 `byte`（`comp.text` 内のバイト）の文字の左端の
    /// 矩形 `(x, 行の y, 1, 行の高さ)`（クライアント座標の DIP）。保持している `stops` を引くだけで
    /// 整形しない（FR-027）。変換中でない・描かない・行が見えないときは `None`。
    pub fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        let i = self.ime.as_ref().filter(|i| i.shown(self.owner_tab))?;
        i.shaped.as_ref()?;
        let m = self.m();
        let row = i.line.checked_sub(self.top_line)?;
        if row >= self.vis_rows() {
            return None;
        }
        let d = i.disp_anchor + byte.min(i.comp.text.len());
        Some(RectDip {
            x: self.geo().text.x - self.x_offset + i.x_disp(d),
            y: self.rect.y + row as f32 * m.line_h,
            w: 1.0,
            h: m.line_h,
        })
    }

    /// (キャレットの矩形, キャレットの行の本文の矩形)（クライアント座標の DIP）。変換中は
    /// `comp.cursor` の位置。ハンドラーの呼び出しの後に `ImeControl::set_caret` と Shift+F10 の
    /// メニューの位置（`Shell::set_caret_rect`）へ渡す。
    pub fn caret_rects(&self, ed: &EditorState, shaper: &dyn TextShaper) -> (RectDip, RectDip) {
        let m = self.m();
        let text = self.geo().text;
        let ime = self
            .ime
            .as_ref()
            .filter(|i| i.shown(self.owner_tab) && i.shaped.is_some());
        let (line, x) = match ime {
            Some(i) => (i.line, i.caret_x()),
            None => {
                let head = ed.sel.head;
                let line = ed.buffer.line_of(head);
                let ctx = Ctx {
                    buf: &ed.buffer,
                    shaper,
                    space_w: m.space_w,
                };
                (line, self.cache.borrow_mut().x_of(&ctx, line, head))
            }
        };
        let y = self.rect.y + (line as f32 - self.top_line as f32) * m.line_h;
        (
            RectDip {
                x: text.x - self.x_offset + x,
                y,
                w: CARET_W,
                h: m.line_h,
            },
            RectDip {
                x: text.x,
                y,
                w: text.w,
                h: m.line_h,
            },
        )
    }

    /// 右ボタンの押下が本文の上か（エディタの右クリックメニューを開く：U09）。
    pub fn wants_context_menu(&self, e: &MouseEvent) -> bool {
        e.kind == MouseKind::Down && e.button == MouseButton::Right && self.in_text_area(e.pos)
    }

    /// 編集コマンドを介さない編集（貼り付け・切り取り・IME の確定）：`f` が `ed` を直接変え、その結果に
    /// 応じてキャッシュの無効化・スクロール・画面の無効化を [`EditorView::apply`] と同じに行う。
    /// 例：`view.edit_with(ed, win, |e| e.paste(&text, Instant::now()))`。
    pub fn edit_with<F>(
        &mut self,
        ed: &mut EditorState,
        win: &dyn UiWindow,
        f: F,
    ) -> Result<EditOutcome, EditRejected>
    where
        F: FnOnce(&mut EditorState) -> Result<EditOutcome, EditRejected>,
    {
        self.ensure_metrics(win.shaper());
        let snap = self.snap(ed);
        let out = f(ed)?;
        self.after_apply(ed, &out, &snap, None, true, win);
        Ok(out)
    }

    // ---- 構文ハイライト（単位 #6：data-model §5、R-09〜R-11） ----

    /// 構文解析の予算：テストで行数が注入されていればそれ、なければ `ms` ミリ秒。
    fn syntax_budget(&self, ms: u64) -> Budget {
        match self.syntax_budget_lines {
            Some(n) => Budget::lines(n),
            None => Budget::time(Duration::from_millis(ms)),
        }
    }

    /// テスト用：構文解析の予算を行数で与える（`None` で時間の予算に戻す）。`paint`・`continue_syntax`・
    /// `after_edit_syntax` の予算が `Budget::lines(n)` になり、結果が実行速度によらず決まる。
    #[doc(hidden)]
    pub fn set_syntax_budget_lines(&mut self, n: Option<u32>) {
        self.syntax_budget_lines = n;
    }

    /// プレーンで描いた行の範囲（含む）。続きを予約している間だけ `Some`（probe の `syntax.pending`）。
    pub fn syntax_pending(&self) -> Option<(usize, usize)> {
        self.syntax_pending
    }

    /// `TIMER_SYNTAX` が動いているか（テスト・確認用）。
    pub fn syntax_timer_on(&self) -> bool {
        self.syntax_timer
    }

    /// `TIMER_SYNTAX` が動いていれば止める。
    fn stop_syntax_timer(&mut self, win: &dyn UiWindow) {
        if self.syntax_timer {
            win.kill_timer(TIMER_SYNTAX);
            self.syntax_timer = false;
        }
    }

    /// 続きの予約と印を捨てる（文書・`Highlighter` の差し替え）。
    fn drop_syntax_pending(&mut self, win: &dyn UiWindow) {
        self.syntax_pending = None;
        self.syntax_scheduled = false;
        self.stop_syntax_timer(win);
    }

    /// 続きを 1 回だけ予約する：入力が待っていれば `set_timer(TIMER_SYNTAX, 1)`（入力を先に処理させる）、
    /// なければ `waker().wake()`（R-11、A-010）。
    fn request_syntax(&mut self, win: &dyn UiWindow) {
        self.syntax_scheduled = true;
        if win.input_pending() {
            if !self.syntax_timer {
                win.set_timer(TIMER_SYNTAX, 1);
                self.syntax_timer = true;
            }
        } else {
            win.waker().wake();
        }
    }

    /// 描画（`paint`）の直後に呼ぶ：予算切れの行があり、まだ予約していなければ続きを予約する。
    /// `paint` は `Window` を受け取らないので、予約は呼び出し側がここで行う。
    pub fn schedule_syntax(&mut self, win: &dyn UiWindow) {
        if self.syntax_pending.is_some() && !self.syntax_scheduled {
            self.request_syntax(win);
        }
    }

    /// 続きの解析 1 回分（`notified` から）。印が無ければ何もしない（アイドル時に何も動かさない：FR-019）。
    /// 入力が待っているなら解析せずタイマーへ。そうでなければ表示の最下行まで `advance` し、終われば
    /// プレーンで描いた行を無効化して印を消す。終わらなければ再び予約する。
    pub fn continue_syntax(&mut self, hl: &mut Highlighter, ed: &EditorState, win: &dyn UiWindow) {
        self.syntax_scheduled = false;
        let Some((a, b)) = self.syntax_pending else {
            self.stop_syntax_timer(win);
            return;
        };
        if win.input_pending() {
            self.request_syntax(win);
            return;
        }
        self.stop_syntax_timer(win);
        let last =
            (self.top_line + self.vis_rows().saturating_sub(1)).min(ed.buffer.line_count() - 1);
        let mut budget = self.syntax_budget(SYNTAX_BUDGET_MS);
        if hl.advance(&ed.buffer, last, &mut budget) {
            self.syntax_pending = None;
            if let Some(r) = self.rows_rect(a, b) {
                win.invalidate(Some(r));
            }
        } else {
            self.request_syntax(win);
        }
    }

    /// `WM_TIMER`（`TIMER_SYNTAX`）：先に `kill_timer`（一度だけ使う）してから [`EditorView::continue_syntax`]。
    /// 処理したら true。
    pub fn on_syntax_timer(
        &mut self,
        id: TimerId,
        hl: &mut Highlighter,
        ed: &EditorState,
        win: &dyn UiWindow,
    ) -> bool {
        if id != TIMER_SYNTAX {
            return false;
        }
        win.kill_timer(TIMER_SYNTAX);
        self.syntax_timer = false;
        self.continue_syntax(hl, ed, win);
        true
    }

    /// 表示しているタブの `Highlighter` が替わった後（別名保存で Rust か否かが変わった）：本文を無効化し、
    /// 続きの印・予約を捨てる。
    pub fn set_highlighter_changed(&mut self, win: &dyn UiWindow) {
        self.drop_syntax_pending(win);
        let text = self.geo().text;
        if text.w > 0.0 && text.h > 0.0 {
            win.invalidate(Some(text));
        }
    }

    /// 編集の後の構文解析の追従（R-10、FR-014・FR-015）。`out.text_changed` のときだけ：`changed == None` なら
    /// `hl.reset`、そうでなければ `hl.invalidate` → `hl.settle`（1 ms）→ `Stopped` 以外なら、色が変わった
    /// 行（`Unknown` は変更の先頭）から表示の下端までを無効化する。`Plain` は何もしない。
    /// [`EditorView::apply`]・[`EditorView::edit_with`] の直後に呼ぶ。
    pub fn after_edit_syntax(
        &mut self,
        hl: &mut Highlighter,
        ed: &EditorState,
        out: &EditOutcome,
        win: &dyn UiWindow,
    ) {
        if !out.text_changed || !hl.is_rust() {
            return;
        }
        let rev = ed.buffer.revision();
        let Some(ch) = &out.changed else {
            // 全体の無効化は `apply` が済ませている
            hl.reset(rev);
            return;
        };
        hl.invalidate(ch.start, ch.end, out.lines_delta, rev);
        let mut budget = self.syntax_budget(SETTLE_BUDGET_MS);
        let from = match hl.settle(&ed.buffer, &mut budget) {
            Settle::Stopped => return,
            Settle::Changed(k) => k,
            Settle::Unknown => ch.start,
        };
        if let Some(r) = self.rows_rect(from, usize::MAX) {
            win.invalidate(Some(r));
        }
    }

    // ---- 描画 ----

    /// 表示領域のうち `dirty` に交差する行だけを描く（M-030 §4.1、FR-019〜FR-024）。
    ///
    /// Git ガター差分なし版。差分インジケータを描く場合は [`EditorView::paint_with_git`] を使う。
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        ed: &EditorState,
        hl: &mut Highlighter,
        find: Option<FindHighlights<'_>>,
        theme: &Theme,
        dirty: RectDip,
        focused: bool,
    ) {
        self.paint_with_git(r, shaper, ed, hl, find, &[], theme, dirty, focused);
    }

    /// 表示領域のうち `dirty` に交差する行だけを描く（Git ガター差分付き：単位 #21、contracts/ui-app.md §3.3）。
    ///
    /// 仮想差分タブやコンフリクト強調も描く場合は [`EditorView::paint_with_git_overlay`] を使う。
    #[allow(clippy::too_many_arguments)]
    pub fn paint_with_git(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        ed: &EditorState,
        hl: &mut Highlighter,
        find: Option<FindHighlights<'_>>,
        git_hunks: &[DiffHunk],
        theme: &Theme,
        dirty: RectDip,
        focused: bool,
    ) {
        self.paint_with_git_overlay(
            r,
            shaper,
            ed,
            hl,
            find,
            GitEditorOverlay {
                hunks: git_hunks,
                ..Default::default()
            },
            theme,
            dirty,
            focused,
        );
    }

    /// 表示領域のうち `dirty` に交差する行だけを描く（Git ガター差分・仮想差分タブ・コンフリクト強調付き：
    /// 単位 #21・#22、contracts/ui-app.md §3）。
    ///
    /// 行ごとの順序：行背景（差分タブ／コンフリクト背景または現在行の背景。ガター＋本文）→ 検索の一致の背景 →
    /// 選択 → 本文（`draw_shaped`）→ 現在の一致の枠 →（横スクロール時のガター塗り直し）→ 行番号 →
    /// Git ガター差分印（仮想差分タブでは非表示）→ キャレット（`focused` のときだけ。点滅なし）。
    /// 最後にスクロールバー（溝 `chrome_bg`、つまみ `line_number`、検索の一致の目印）。
    /// 背景（`theme.bg`）は `Shell::paint_editor_base` が塗る。
    ///
    /// 構文ハイライト：仮想差分タブでなく `hl` が Rust のときだけ、1 回の描画で 1 つの予算（4 ms）を使って
    /// 行ごとに `spans` → [`color_runs`] → `draw_shaped(.., theme.fg, runs)`。予算切れの行はプレーンで描いて
    /// `syntax_pending` に足す（続きの予約は [`EditorView::schedule_syntax`]）。選択の上でも `runs` は同じ。
    /// 変換中の行は `runs` なし。`Plain` は構文の処理を一切しない。
    ///
    /// 検索の強調（`find`：R-09）：一致の背景は `theme.find_match_bg`（行の背景との平均）の `fill_rect`
    /// （本文より前）、現在の一致は `focus_border` 1 DIP の枠（本文より後）。一致は昇順なので
    /// `partition_point` で行の分だけを探し、長い行は窓（`Want::X`）の中だけ描く。変換中の行は強調しない。
    /// 縦スクロールバーの溝には、2 DIP の帯ごとに一致があれば左端に 2×2 DIP の目印を描く（`focus_border`）。
    /// `find` が `None` か一致が空なら、命令列は強調のない描画と同じ。
    ///
    /// Git オーバーレイ（`overlay`）：表示行範囲のみを評価・描画する（CON-004）。すべて空なら命令列は
    /// 通常描画と同じ。
    #[allow(clippy::too_many_arguments)]
    pub fn paint_with_git_overlay(
        &mut self,
        r: &mut dyn Renderer,
        shaper: &dyn TextShaper,
        ed: &EditorState,
        hl: &mut Highlighter,
        find: Option<FindHighlights<'_>>,
        overlay: GitEditorOverlay<'_>,
        theme: &Theme,
        dirty: RectDip,
        focused: bool,
    ) {
        if !self.rect.intersects(&dirty) {
            return;
        }
        self.ensure_metrics(shaper);
        let m = self.m();
        let lines = ed.buffer.line_count();
        self.set_line_count(lines);
        self.top_line = self.top_line.min(lines - 1);
        self.update_h_extent(ed, shaper);
        self.clamp_x();
        let vis = self.vis_rows();
        self.cache
            .get_mut()
            .trim(self.top_line, self.top_line + vis);

        let g = self.geo();
        let rect = self.rect;
        let (top, x_off) = (self.top_line, self.x_offset);
        let head = ed.sel.head;
        let head_line = ed.buffer.line_of(head);
        let sel = ed.sel.range();
        let find = find.filter(|f| !f.ranges.is_empty());
        let ox = g.text.x - x_off;
        let ctx = Ctx {
            buf: &ed.buffer,
            shaper,
            space_w: m.space_w,
        };
        // 変換中の行（持ち主のタブを表示しているときだけ。整形は `Composition` ごとに済んでいる。
        // 無ければここで 1 回：DPI の変更の後など）
        let tab = self.owner_tab;
        if let Some(i) = self
            .ime
            .as_mut()
            .filter(|i| i.shown(tab) && i.shaped.is_none())
        {
            shape_ime(i, ed, shaper, m.space_w);
        }
        let ime = self
            .ime
            .as_ref()
            .filter(|i| i.shown(tab) && i.shaped.is_some());
        // 構文ハイライトの予算は 1 回の描画で 1 つ（仮想差分タブ・Plain は何もしない）
        let mut budget = (overlay.diff_lines.is_none() && hl.is_rust())
            .then(|| self.syntax_budget(SYNTAX_BUDGET_MS));
        let show_gutter_hunks = overlay.diff_lines.is_none() && !overlay.hunks.is_empty();
        let mut hunk_cursor = if show_gutter_hunks {
            overlay.hunks.partition_point(|h| hunk_before_line(h, top))
        } else {
            0
        };
        let cache = self.cache.get_mut();
        for row in 0..vis {
            let line = top + row;
            if line >= lines {
                break;
            }
            let y = rect.y + row as f32 * m.line_h;
            // 下に収まらない行は描かない（描画器にクリップがなく、下の領域を汚すため）
            if y + m.line_h > rect.bottom() + 0.01 {
                break;
            }
            let row_rect = RectDip {
                x: rect.x,
                y,
                w: rect.w,
                h: m.line_h,
            };
            if !row_rect.intersects(&dirty) {
                continue;
            }
            let is_cur = line == head_line;
            let special_bg = overlay_row_bg(overlay, line, theme);
            let (row_bg, fill_row_bg) = match special_bg {
                Some(bg) => (bg, true),
                None if is_cur => (theme.current_line, true),
                None => (theme.bg, false),
            };
            if fill_row_bg {
                r.fill_rect(
                    RectDip {
                        x: rect.x,
                        y,
                        w: g.text.right() - rect.x,
                        h: m.line_h,
                    },
                    row_bg,
                );
            }
            let e = cache.entry(&ctx, line, Want::X(x_off, x_off + g.text.w));
            let ime_row = ime.filter(|i| i.line == line);
            let (ls, le) = (ed.buffer.line_start(line), ed.buffer.line_end(line));
            // 検索の一致：行に重なるものだけ（二分探索）。窓の左より前は x で二分探索して飛ばす
            let fx = |fm: &MatchRange| {
                let a = (fm.start as usize).max(ls) - ls;
                let b = (fm.end as usize).min(le) - ls;
                (ox + e.x_clamped(a), ox + e.x_clamped(b))
            };
            let mut cur_frame = None;
            if let (Some(f), None) = (find, ime_row) {
                let a = f.ranges.partition_point(|fm| fm.end as usize <= ls);
                let b = a + f.ranges[a..].partition_point(|fm| (fm.start as usize) < le);
                let c = a + f.ranges[a..b].partition_point(|fm| fx(fm).1 <= g.text.x);
                let bg = theme.find_match_bg(row_bg);
                for fm in &f.ranges[c..b] {
                    let (x0, x1) = fx(fm);
                    if x0 >= g.text.right() {
                        break;
                    }
                    let (x0, x1) = (x0.max(g.text.x), x1.min(g.text.right()));
                    if x1 > x0 {
                        fill(r, x0, y, x1 - x0, m.line_h, bg);
                    }
                }
                if let Some(fm) = f.current.and_then(|i| f.ranges.get(i))
                    && (fm.end as usize) > ls
                    && (fm.start as usize) < le
                {
                    let (x0, x1) = fx(fm);
                    let (x0, x1) = (x0.max(g.text.x), x1.min(g.text.right()));
                    if x1 > x0 {
                        cur_frame = Some((x0, x1));
                    }
                }
            }
            // 選択：行ごとに x_of で左右端を出す。行末の改行を含むなら半角 1 つ分伸ばす
            // （変換中の行は、差し込んだ文字列の分だけ後ろの位置がずれる：A-005）
            if !sel.is_empty() && sel.start <= le && sel.end > ls {
                let a = sel.start.max(ls) - ls;
                let b = sel.end.min(le) - ls;
                let (x0, x1) = match ime_row {
                    Some(i) => (i.x_orig(ed, a, true), i.x_orig(ed, b, false)),
                    None => (e.x_clamped(a), e.x_clamped(b)),
                };
                let x0 = ox + x0;
                let mut x1 = ox + x1;
                if sel.end > le {
                    x1 += m.space_w;
                }
                let (x0, x1) = (x0.max(g.text.x), x1.min(g.text.right()));
                if x1 > x0 {
                    fill(r, x0, y, x1 - x0, m.line_h, theme.selection);
                }
            }
            if let Some(i) = ime_row {
                if let Some(sh) = &i.shaped {
                    r.draw_shaped(
                        sh,
                        PointDip {
                            x: ox + i.left_x,
                            y,
                        },
                        theme.fg,
                        &[],
                    );
                }
                paint_underlines(r, i, ox, y, m.line_h, g.text, theme.fg);
            } else if !e.shaped.handle.text.is_empty() {
                let mut runs: &[ColorRun] = &[];
                if let Some(b) = budget.as_mut() {
                    if hl.spans(&ed.buffer, line, b, &mut self.spans_buf) {
                        color_runs(e, &self.spans_buf, theme, &mut self.runs_buf);
                        runs = &self.runs_buf;
                    } else {
                        // 開始状態が予算内に求まらない行はプレーンで描き、続きで描き直す（R-11）
                        self.syntax_pending = Some(match self.syntax_pending {
                            Some((a, z)) => (a.min(line), z.max(line)),
                            None => (line, line),
                        });
                    }
                }
                let text_fg = diff_line_fg(overlay, line, theme);
                r.draw_shaped(
                    &e.shaped,
                    PointDip {
                        x: ox + e.left_x(),
                        y,
                    },
                    text_fg,
                    runs,
                );
            }
            if let Some((x0, x1)) = cur_frame {
                r.stroke_rect(
                    RectDip {
                        x: x0,
                        y,
                        w: x1 - x0,
                        h: m.line_h,
                    },
                    theme.focus_border,
                    1.0,
                );
            }
            // 横スクロールで本文がガターへはみ出すので、ガターを塗り直す
            if x_off > 0.0 {
                r.fill_rect(
                    RectDip {
                        x: rect.x,
                        y,
                        w: g.gutter_w.min(rect.w),
                        h: m.line_h,
                    },
                    row_bg,
                );
            }
            let num = (line + 1).to_string();
            let nl = shaper.shape_line(
                LayoutKey {
                    owner: OWNER_NUMBER,
                    line: (line + 1) as u64,
                    revision: 0,
                },
                &num,
                FontRole::Editor,
            );
            let nx = (rect.x + g.gutter_w - NUMBER_RIGHT_PAD - nl.width).max(rect.x);
            let nc = if is_cur {
                theme.line_number_current
            } else {
                theme.line_number
            };
            r.draw_shaped(&nl, PointDip { x: nx, y }, nc, &[]);
            if show_gutter_hunks {
                let markers = line_git_markers(overlay.hunks, &mut hunk_cursor, line);
                paint_git_gutter(r, &g, y, m.line_h, markers, theme);
            }
            if focused && is_cur {
                let cx = ox
                    + match ime_row {
                        Some(i) => i.caret_x(),
                        None => e.x_clamped(head - ls),
                    };
                let (x0, x1) = (cx.max(g.text.x), (cx + CARET_W).min(g.text.right()));
                if x1 > x0 {
                    fill(r, x0, y, x1 - x0, m.line_h, theme.caret);
                }
            }
        }
        // スクロールバー（A-013）
        let vt = self.vthumb(lines);
        let ht = self.hthumb();
        if g.vbar.intersects(&dirty) {
            r.fill_rect(g.vbar, theme.chrome_bg);
            // 描くつまみは左の `MARKER_BAND` を空け、検索の目印が常に溝の色の上に載るようにする。
            // 当たり判定・ドラッグ・`shown_vthumb` は全幅の `vt` のまま。
            let inset = MARKER_BAND.min(vt.w);
            fill(r, vt.x + inset, vt.y, vt.w - inset, vt.h, theme.line_number);
            self.shown_vthumb = vt;
            if let Some(f) = find {
                find_markers(r, g.vbar, &ed.buffer, f.ranges, lines, theme.focus_border);
            }
        }
        if g.hbar.intersects(&dirty) {
            r.fill_rect(g.hbar, theme.chrome_bg);
            r.fill_rect(ht, theme.line_number);
            self.shown_hthumb = ht;
        }
        self.painted = true;
    }
}

/// 編集を `Highlighter` に知らせる（表示を持たないタブ向け：アクティブでないタブへの IME の確定など）。
/// アクティブなタブは [`EditorView::after_edit_syntax`]（こちらを含む）を使う。
pub fn notify_highlighter(hl: &mut Highlighter, revision: u64, out: &EditOutcome) {
    if !out.text_changed {
        return;
    }
    match &out.changed {
        Some(ch) => hl.invalidate(ch.start, ch.end, out.lines_delta, revision),
        None => hl.reset(revision),
    }
}

/// 検索の目印を描く溝の左端の帯の幅・高さ（DIP）。縦つまみの描画はこの幅だけ左を空ける。
const MARKER_BAND: f32 = 2.0;

/// 縦スクロールバーの溝の左端に、一致のある 2 DIP の帯ごとに 2×2 DIP の目印を描く（V06・V07）。
/// 帯は溝の高さに比例して行に割り当てる（`l0..l1` 行＝バイト `line_start(l0)..line_start(l1)`）。
/// 帯の数は溝の高さ ÷ 2 以下なので、一致が何件あっても描画は有界。
fn find_markers(
    r: &mut dyn Renderer,
    groove: RectDip,
    buf: &Buffer,
    ranges: &[MatchRange],
    lines: usize,
    c: Color,
) {
    const BAND: f32 = MARKER_BAND;
    let n = (groove.h / BAND).ceil() as usize;
    let start_of = |l: usize| {
        if l >= lines {
            buf.len()
        } else {
            buf.line_start(l)
        }
    };
    for k in 0..n {
        let l0 = k * lines / n;
        let l1 = (k + 1) * lines / n;
        if l1 <= l0 {
            continue;
        }
        let (b0, b1) = (start_of(l0), start_of(l1));
        let i = ranges.partition_point(|m| (m.start as usize) < b0);
        if ranges.get(i).is_some_and(|m| (m.start as usize) < b1) {
            let y = groove.y + k as f32 * BAND;
            let h = BAND.min(groove.bottom() - y);
            fill(r, groove.x, y, BAND.min(groove.w), h, c);
        }
    }
}

#[derive(Clone, Copy)]
enum GitBar {
    Added,
    Modified,
}

#[derive(Clone, Copy)]
struct LineGitMarkers {
    bar: Option<GitBar>,
    del_top: bool,
    del_bottom: bool,
}

/// ハンク `h` が `line` およびそれ以降の行に影響しないとき `true`（`partition_point` 用の単調述語）。
fn hunk_before_line(h: &DiffHunk, line: usize) -> bool {
    match h.kind {
        HunkKind::Added | HunkKind::Modified => h.start.saturating_add(h.count) <= line,
        HunkKind::Deleted => h.start.saturating_sub(1) < line,
    }
}

/// 表示行 `line` に描画する Git ガター印を `cursor` から進めて求める（アロケーションなし）。
fn line_git_markers(hunks: &[DiffHunk], cursor: &mut usize, line: usize) -> LineGitMarkers {
    while *cursor < hunks.len() && hunk_before_line(&hunks[*cursor], line) {
        *cursor += 1;
    }
    let mut markers = LineGitMarkers {
        bar: None,
        del_top: false,
        del_bottom: false,
    };
    let mut idx = *cursor;
    while idx < hunks.len() {
        let h = &hunks[idx];
        if h.start > line.saturating_add(1) {
            break;
        }
        match h.kind {
            HunkKind::Added => {
                if h.start <= line && line < h.start.saturating_add(h.count) {
                    markers.bar = Some(GitBar::Added);
                }
            }
            HunkKind::Modified => {
                if h.start <= line && line < h.start.saturating_add(h.count) {
                    markers.bar = Some(GitBar::Modified);
                }
            }
            HunkKind::Deleted => {
                if h.start == 0 && line == 0 {
                    markers.del_top = true;
                } else if h.start.checked_sub(1) == Some(line) {
                    markers.del_bottom = true;
                }
            }
        }
        idx += 1;
    }
    markers
}

/// 表示行の Git ガター印を `g.gutter` 内に収めて描く（削除境界印は追加・変更帯の後に描く）。
fn paint_git_gutter(
    r: &mut dyn Renderer,
    g: &Geo,
    y: f32,
    line_h: f32,
    markers: LineGitMarkers,
    theme: &Theme,
) {
    if let Some(bar) = markers.bar {
        let color = match bar {
            GitBar::Added => theme.git_added,
            GitBar::Modified => theme.git_gutter_modified,
        };
        let x = g.gutter.x + g.gutter_w - GIT_BAR_RIGHT_INSET;
        fill_clamped(r, g.gutter, x, y, GIT_BAR_W, line_h, color);
    }
    if markers.del_top || markers.del_bottom {
        let x = g.gutter.x + g.gutter_w - GIT_DEL_RIGHT_INSET;
        if markers.del_top {
            fill_clamped(r, g.gutter, x, y, GIT_DEL_W, GIT_DEL_H, theme.git_deleted);
        }
        if markers.del_bottom {
            fill_clamped(
                r,
                g.gutter,
                x,
                y + line_h - GIT_DEL_H,
                GIT_DEL_W,
                GIT_DEL_H,
                theme.git_deleted,
            );
        }
    }
}

fn overlay_row_bg(overlay: GitEditorOverlay<'_>, line: usize, theme: &Theme) -> Option<Color> {
    if let Some(kinds) = overlay.diff_lines {
        match kinds.get(line).copied() {
            Some(DiffLineKind::Added) => Some(theme.git_diff_add_bg),
            Some(DiffLineKind::Deleted) => Some(theme.git_diff_del_bg),
            Some(DiffLineKind::Hunk) => Some(theme.git_diff_hunk_bg),
            Some(DiffLineKind::Context | DiffLineKind::Header) | None => None,
        }
    } else if !overlay.conflicts.is_empty() {
        match conflict_row_kind(overlay.conflicts, line) {
            Some(ConflictRowKind::Marker) => Some(theme.git_conflict_marker_bg),
            Some(ConflictRowKind::Current) => Some(theme.git_conflict_current_bg),
            Some(ConflictRowKind::Base) => Some(theme.git_conflict_base_bg),
            Some(ConflictRowKind::Incoming) => Some(theme.git_conflict_incoming_bg),
            None => None,
        }
    } else {
        None
    }
}

fn diff_line_fg(overlay: GitEditorOverlay<'_>, line: usize, theme: &Theme) -> Color {
    match overlay
        .diff_lines
        .and_then(|kinds| kinds.get(line).copied())
    {
        Some(DiffLineKind::Added) => theme.git_added,
        Some(DiffLineKind::Deleted) => theme.git_deleted,
        Some(DiffLineKind::Hunk) => theme.git_gutter_modified,
        Some(DiffLineKind::Header) => theme.git_ignored,
        Some(DiffLineKind::Context) | None => theme.fg,
    }
}

fn fill_clamped(r: &mut dyn Renderer, bounds: RectDip, x: f32, y: f32, w: f32, h: f32, c: Color) {
    let x0 = x.max(bounds.x);
    let y0 = y.max(bounds.y);
    let x1 = (x + w).min(bounds.right());
    let y1 = (y + h).min(bounds.bottom());
    if x1 > x0 && y1 > y0 {
        fill(r, x0, y0, x1 - x0, y1 - y0, c);
    }
}

fn fill(r: &mut dyn Renderer, x: f32, y: f32, w: f32, h: f32, c: Color) {
    r.fill_rect(RectDip { x, y, w, h }, c);
}

#[cfg(test)]
mod tests;
