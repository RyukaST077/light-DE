//! ファイル名検索 `QuickOpen`（M-033 §4.1、SCR-002、research R-10）。
//!
//! 表示・入力・当たり判定だけを持つ。名前の一覧の検索は app が行い（件数が 100,000 以下なら UI スレッドで同期、
//! 超えたらワーカー：S-32）、結果を [`QuickOpen::set_results`] で受け取る。検索語の変更では
//! [`QuickOpenAction::QueryChanged`] を返し、新しい結果が届くまで前の候補を表示したままにする（A-012）。
//! 画面を開いたとき（Ctrl+P）に作り、閉じたら捨てる（起動時には何も作らない：原則 III）。
//! 描画は表示中の行（最大 12）だけ。タイマーは使わず、色は配色トークンから引く（A-007：太字ではなく
//! `focus_border` の色で一致部分を描く）。

use ulide_core::workspace::index::{CANDIDATE_LIMIT, QUERY_MAX_CHARS};
use ulide_core::workspace::{Candidate, IndexState, NameIndex, QueryResult, escape_display};
use ulide_platform::ui::{
    Clipboard, CursorShape, FontRole, ImeEvent, KeyEvent, MouseButton, MouseEvent, MouseKind,
    PointDip, QuickOpenProbe, RectDip, Renderer, SizeDip, TextShaper, layout_owner,
};

use super::text_input::{TextInput, TextInputResult};
use crate::keymap::vk;
use crate::messages::{I003_NO_FILE, count_label, i005_building};
use crate::shell::Area;
use crate::theme::Theme;

/// 画面の最大幅（DIP）。クライアント幅 − `SIDE_MARGIN` が上限（SCR-002 §1）。
pub const MAX_W: f32 = 600.0;
/// クライアントの左右に空ける幅の合計（DIP）。
pub const SIDE_MARGIN: f32 = 32.0;
/// エディタ領域の上端から画面の上端までの距離（DIP）。
pub const TOP_GAP: f32 = 8.0;
/// 検索語の段の高さ（DIP）。
pub const INPUT_ROW_H: f32 = 30.0;
/// 候補 1 行の高さ（DIP）。
pub const ROW_H: f32 = 26.0;
/// 表示する候補の最大行数。
pub const MAX_ROWS: usize = 12;
/// 件数欄の高さ（DIP）。
pub const COUNT_H: f32 = 22.0;
/// 影の大きさ（DIP：SCR-002 §1）。
pub const SHADOW: f32 = 2.0;

const PAD: f32 = 4.0;
const INPUT_H: f32 = 22.0;
const TEXT_PAD: f32 = 8.0;
const REL_GAP: f32 = 12.0;
/// ホイール 1 ノッチ（120）で動かす行数。
const WHEEL_ROWS: i32 = 3;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_P: u16 = 0x50;

/// `QuickOpen` が呼び出し側（app）へ返す動作（M-033 §4.1、SCR-002 §4）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickOpenAction {
    /// 候補を開く（Enter・クリック：QO07・QO10）。app は閉じて `CmdOpenPath(.., QuickOpen)` を出す。
    Open(Candidate),
    /// 何もせず閉じる（Esc・Ctrl+P：QO08）。`prev_area` へフォーカスを戻す。
    Close,
    /// 閉じて、同じマウスイベントを従来の経路へ渡す（画面外のクリック：QO09、A-010）。
    CloseAndPass,
    /// 検索語が変わった。app が検索して `set_results(.., QoRefresh::QueryChanged)` を呼ぶ（QO13、QO16）。
    QueryChanged,
}

/// `set_results` の契機（A-012：選択行の扱いが変わる）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QoRefresh {
    /// 検索語の変更：選択・スクロールを先頭へ戻す（QO13、A-012）。
    QueryChanged,
    /// 一覧の作成が進んだ：同じファイルを選択したままにする（無ければ先頭：QO12、A-012）。
    IndexGrew,
}

/// 件数欄の状態（data-model §3.2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// 検索語が空：候補・件数を出さない。
    Empty,
    /// 「{n} 件」。
    Count,
    /// 「200 件以上（上位 200 件を表示）」。
    Over,
    /// 一覧の作成中（I-005）：作成済みの件数。
    Building(usize),
    /// 0 件：候補の位置に I-003、件数欄なし。
    NoMatch,
}

impl Status {
    fn probe_name(self) -> &'static str {
        match self {
            Status::Empty => "empty",
            Status::Count => "count",
            Status::Over => "over",
            Status::Building(_) => "building",
            Status::NoMatch => "no_match",
        }
    }
}

/// 表示用の候補（名前・相対フォルダは S-13 の置き換え済み）。
#[derive(Debug)]
struct CandidateView {
    cand: Candidate,
    name: String,
    /// `\` 区切りの相対フォルダ（ルートは空）
    rel: String,
    /// 一致部分（`name` の中のバイト範囲。空なら強調しない）
    hit: (usize, usize),
}

/// 置き換え後の文字列での、元の文字列の `char_idx` 文字目の手前までのバイト数。
fn display_byte(orig: &str, char_idx: usize) -> usize {
    let b = orig
        .char_indices()
        .nth(char_idx)
        .map_or(orig.len(), |(b, _)| b);
    escape_display(&orig[..b]).len()
}

impl CandidateView {
    fn new(index: &NameIndex, cand: &Candidate) -> Self {
        let orig = index.name(cand);
        let name = escape_display(orig).into_owned();
        let start = display_byte(orig, cand.hit.0 as usize).min(name.len());
        let end = display_byte(orig, cand.hit.1 as usize).clamp(start, name.len());
        let rel: String = escape_display(index.rel_dir(cand))
            .chars()
            .map(|c| if c == '/' { '\\' } else { c })
            .collect();
        Self {
            cand: *cand,
            name,
            rel,
            hit: (start, end),
        }
    }
}

/// ファイル名検索の部品（SCR-002、M-033 §4.1、R-10）。
#[derive(Debug)]
pub struct QuickOpen {
    input: TextInput,
    results: Vec<CandidateView>,
    total: usize,
    selected: usize,
    scroll: usize,
    status: Status,
    prev_area: Area,
    rect: RectDip,
    /// 最後の `layout` の引数（結果が変わったときの配置し直しに使う）
    client: SizeDip,
    editor_top: f32,
    /// ホイールの端数（120 未満）
    wheel_rem: i32,
    /// 入力欄のドラッグ選択中
    drag: bool,
}

impl QuickOpen {
    /// 画面を作る（QO01）。検索語は空、候補・件数なし。`prev_area` は閉じたときに戻す領域（R-09、A-010）。
    pub fn open(prev_area: Area) -> Self {
        Self {
            input: TextInput::new(layout_owner::QUICK_OPEN_INPUT, QUERY_MAX_CHARS),
            results: Vec::new(),
            total: 0,
            selected: 0,
            scroll: 0,
            status: Status::Empty,
            prev_area,
            rect: RectDip {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            client: SizeDip { w: 0.0, h: 0.0 },
            editor_top: 0.0,
            wheel_rem: 0,
            drag: false,
        }
    }

    /// 開いたときの領域（閉じたら戻す：R-09、A-010）。
    pub fn prev_area(&self) -> Area {
        self.prev_area
    }

    /// 検索語。
    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// 選択中の候補。
    pub fn selected_candidate(&self) -> Option<Candidate> {
        self.results.get(self.selected).map(|v| v.cand)
    }

    /// 入力欄のドラッグ選択中か。
    pub fn is_dragging(&self) -> bool {
        self.drag
    }

    // ---- 配置 ----

    /// 表示する候補の行数（0 件の I-003 は含めない）。
    fn shown_rows(&self) -> usize {
        self.results.len().min(MAX_ROWS)
    }

    /// 候補の領域の高さ。0 件（I-003）は 1 行分。
    fn list_h(&self) -> f32 {
        if self.status == Status::NoMatch {
            ROW_H
        } else {
            self.shown_rows() as f32 * ROW_H
        }
    }

    /// 件数欄の高さ。検索語が空・0 件のときは出さない。
    fn count_h(&self) -> f32 {
        if matches!(self.status, Status::Empty | Status::NoMatch) {
            0.0
        } else {
            COUNT_H
        }
    }

    /// 配置する（SCR-002 §1、M-033 §4.1）。幅 = `min(600, client.w − 32)`、x は中央、y = `editor_top + 8`。
    /// 高さ = 検索語の段 30 ＋ 候補の領域（表示行数 × 26。0 件の I-003 は 1 行分 26）＋ 件数欄 22
    /// （検索語が空・0 件のときは 0）。結果・状態が変わったときも内部で配置し直す。
    pub fn layout(&mut self, client: SizeDip, editor_top: f32) {
        self.client = client;
        self.editor_top = editor_top;
        self.relayout();
    }

    fn relayout(&mut self) {
        let w = MAX_W.min(self.client.w - SIDE_MARGIN).max(0.0);
        self.rect = RectDip {
            x: ((self.client.w - w) / 2.0).max(0.0),
            y: self.editor_top + TOP_GAP,
            w,
            h: INPUT_ROW_H + self.list_h() + self.count_h(),
        };
    }

    /// 画面の矩形。
    pub fn rect(&self) -> RectDip {
        self.rect
    }

    /// 点が画面の中か。
    pub fn contains(&self, p: PointDip) -> bool {
        self.rect.contains(p)
    }

    /// 検索語の入力欄の矩形（`ImeControl::set_caret` の欄）。
    pub fn input_rect(&self) -> RectDip {
        RectDip {
            x: self.rect.x + PAD,
            y: self.rect.y + PAD,
            w: (self.rect.w - 2.0 * PAD).max(0.0),
            h: INPUT_H,
        }
    }

    /// 候補の領域の上端。
    fn list_top(&self) -> f32 {
        self.rect.y + INPUT_ROW_H
    }

    /// 画面上の `slot` 行目（0 始まり）の矩形。
    fn row_rect(&self, slot: usize) -> RectDip {
        RectDip {
            x: self.rect.x + 1.0,
            y: self.list_top() + slot as f32 * ROW_H,
            w: (self.rect.w - 2.0).max(0.0),
            h: ROW_H,
        }
    }

    fn count_rect(&self) -> RectDip {
        RectDip {
            x: self.rect.x + 1.0,
            y: self.list_top() + self.list_h(),
            w: (self.rect.w - 2.0).max(0.0),
            h: COUNT_H,
        }
    }

    /// 点の下の候補（`results` の添字）。
    fn row_at(&self, p: PointDip) -> Option<usize> {
        (0..self.shown_rows())
            .find(|&s| self.row_rect(s).contains(p))
            .map(|s| self.scroll + s)
    }

    // ---- 結果 ----

    fn status_of(&self, index: &NameIndex) -> Status {
        if index.state() == IndexState::Building {
            Status::Building(index.len())
        } else if self.input.text().is_empty() {
            Status::Empty
        } else if self.total == 0 {
            Status::NoMatch
        } else if self.total > CANDIDATE_LIMIT {
            Status::Over
        } else {
            Status::Count
        }
    }

    fn max_scroll(&self) -> usize {
        self.results.len().saturating_sub(MAX_ROWS)
    }

    /// 選択行が見える最小量だけスクロールする。
    fn ensure_visible(&mut self) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + MAX_ROWS {
            self.scroll = self.selected + 1 - MAX_ROWS;
        }
        self.scroll = self.scroll.min(self.max_scroll());
    }

    /// 検索結果を受け取る（A-012）。`QueryChanged` は選択・スクロールを先頭へ、`IndexGrew` は同じ候補
    /// （塊・項目が同じ）を選択したままにする（無ければ先頭）。件数欄は一覧の状態と結果から決める
    /// （作成中＝I-005、検索語が空＝なし、0 件＝I-003、200 件超＝「200 件以上」、それ以外＝「{n} 件」）。
    pub fn set_results(&mut self, res: &QueryResult, index: &NameIndex, reason: QoRefresh) {
        let keep = match reason {
            QoRefresh::IndexGrew => self.selected_candidate().map(|c| (c.chunk, c.entry)),
            QoRefresh::QueryChanged => None,
        };
        self.results.clear();
        self.results.extend(
            res.cands
                .iter()
                .take(CANDIDATE_LIMIT)
                .map(|c| CandidateView::new(index, c)),
        );
        self.total = res.total;
        let found = keep.and_then(|(ch, en)| {
            self.results
                .iter()
                .position(|v| v.cand.chunk == ch && v.cand.entry == en)
        });
        self.selected = found.unwrap_or(0);
        if found.is_none() {
            self.scroll = 0;
        }
        self.ensure_visible();
        self.status = self.status_of(index);
        self.relayout();
    }

    /// 件数欄だけを更新する（一覧が進んだ・終わったとき。候補は変えない）。
    pub fn set_index_status(&mut self, index: &NameIndex) {
        self.status = self.status_of(index);
        self.relayout();
    }

    // ---- 入力 ----

    fn from_input(r: TextInputResult) -> Option<QuickOpenAction> {
        (r == TextInputResult::Changed).then_some(QuickOpenAction::QueryChanged)
    }

    fn move_selection(&mut self, to: i64) {
        if self.results.is_empty() {
            return;
        }
        self.selected = to.clamp(0, self.results.len() as i64 - 1) as usize;
        self.ensure_visible();
    }

    /// キー押下（QO05〜QO08、QO15、QO17）。IME の変換中のキーは入力欄へ（Enter でも開かない）。
    /// 処理したが動作の無いキーは `None`（呼び出し側は処理済みとして捨てる）。
    pub fn on_key(&mut self, e: &KeyEvent, clip: &dyn Clipboard) -> Option<QuickOpenAction> {
        if e.composing {
            return Self::from_input(self.input.on_key(e, clip));
        }
        if vk::is_modifier(e.vk) {
            return None;
        }
        let plain = !e.ctrl && !e.alt;
        let page = self.shown_rows().saturating_sub(1).max(1) as i64;
        let sel = self.selected as i64;
        match e.vk {
            vk::UP if plain => self.move_selection(sel - 1),
            vk::DOWN if plain => self.move_selection(sel + 1),
            VK_PRIOR if plain => self.move_selection(sel - page),
            VK_NEXT if plain => self.move_selection(sel + page),
            vk::RETURN if plain => {
                return self.selected_candidate().map(QuickOpenAction::Open);
            }
            vk::ESCAPE if plain => return Some(QuickOpenAction::Close),
            VK_P if e.ctrl && !e.alt && !e.shift => return Some(QuickOpenAction::Close),
            _ => return Self::from_input(self.input.on_key(e, clip)),
        }
        None
    }

    /// WM_CHAR の文字列（入力欄へ。内容が変われば `QueryChanged`）。
    pub fn on_char(&mut self, s: &str) -> Option<QuickOpenAction> {
        Self::from_input(self.input.on_char(s))
    }

    /// IME の通知（確定で内容が変われば `QueryChanged`）。
    pub fn on_ime(&mut self, ev: &ImeEvent) -> Option<QuickOpenAction> {
        Self::from_input(self.input.on_ime(ev))
    }

    fn wheel(&mut self, delta: i16) {
        let total = self.wheel_rem + i32::from(delta) * WHEEL_ROWS;
        self.wheel_rem = total % 120;
        let n = total / 120;
        let top = if n >= 0 {
            self.scroll.saturating_sub(n as usize)
        } else {
            self.scroll.saturating_add(n.unsigned_abs() as usize)
        };
        self.scroll = top.min(self.max_scroll());
    }

    /// マウス。画面外の左ボタン `Down` は `CloseAndPass`（QO09、A-010）。中では候補の行のクリックで
    /// `Open`（QO10）、入力欄は `TextInput::on_mouse`、ホイールは候補のスクロール（選択は変えない）。
    pub fn on_mouse(&mut self, e: &MouseEvent, shaper: &dyn TextShaper) -> Option<QuickOpenAction> {
        let input = self.input_rect();
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick if e.button == MouseButton::Left => {
                if !self.contains(e.pos) {
                    return (e.kind == MouseKind::Down).then_some(QuickOpenAction::CloseAndPass);
                }
                if let Some(i) = self.row_at(e.pos) {
                    self.selected = i;
                    return self.selected_candidate().map(QuickOpenAction::Open);
                }
                if input.contains(e.pos) {
                    self.drag = self.input.on_mouse(e, input, shaper);
                }
                None
            }
            MouseKind::Move | MouseKind::Up if self.drag => {
                self.input.on_mouse(e, input, shaper);
                if e.kind == MouseKind::Up {
                    self.drag = false;
                }
                None
            }
            MouseKind::Wheel {
                delta,
                horizontal: false,
            } if self.contains(e.pos) => {
                self.wheel(delta);
                None
            }
            _ => None,
        }
    }

    /// 画面の上のカーソルの形（入力欄は I ビーム、ほかは矢印）。画面の外は `None`。
    pub fn cursor_at(&self, p: PointDip) -> Option<CursorShape> {
        if !self.contains(p) {
            return None;
        }
        Some(if self.input_rect().contains(p) {
            CursorShape::IBeam
        } else {
            CursorShape::Arrow
        })
    }

    /// キャレットの矩形（クライアント座標。整形しない）。
    pub fn ime_caret_rect(&self) -> RectDip {
        self.input.caret_rect(self.input_rect())
    }

    /// `byte` の文字の矩形（`ime_char_rect`。まだ整形していなければ `None`）。
    pub fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        self.input.char_rect(byte, self.input_rect())
    }

    // ---- 描画・測定 ----

    /// 描く（SCR-002 §1、A-007）。影 2 DIP・枠 `focus_border`・背景 `chrome_bg`。候補は `scroll` から最大 12 行
    /// だけ：名前（`chrome_fg`、一致部分は `focus_border`）と相対フォルダ（`line_number`）。選択行の背景は
    /// `tree_selected_bg`。0 件は候補の位置に I-003、件数欄は下端。
    pub fn paint(&mut self, r: &mut dyn Renderer, shaper: &dyn TextShaper, theme: &Theme) {
        let rect = self.rect;
        let lh = shaper.font_metrics(FontRole::Ui).line_h;
        r.fill_rect(
            RectDip {
                x: rect.x + SHADOW,
                y: rect.y + SHADOW,
                ..rect
            },
            theme.chrome_hover,
        );
        r.fill_rect(rect, theme.chrome_bg);
        let input = self.input_rect();
        self.input
            .paint(r, shaper, theme, input, true, theme.focus_border);
        let text_y = |row: RectDip| row.y + ((row.h - lh) / 2.0).max(0.0);
        if self.status == Status::NoMatch {
            let row = self.row_rect(0);
            let o = PointDip {
                x: row.x + TEXT_PAD,
                y: text_y(row),
            };
            r.draw_text(I003_NO_FILE, FontRole::Ui, o, theme.line_number);
        }
        for slot in 0..self.shown_rows() {
            let Some(v) = self.results.get(self.scroll + slot) else {
                break;
            };
            let row = self.row_rect(slot);
            if self.scroll + slot == self.selected {
                r.fill_rect(row, theme.tree_selected_bg);
            }
            let y = text_y(row);
            let mut x = row.x + TEXT_PAD;
            let (a, b) = v.hit;
            let parts = [
                (&v.name[..a], theme.chrome_fg),
                (&v.name[a..b], theme.focus_border),
                (&v.name[b..], theme.chrome_fg),
            ];
            for (s, c) in parts {
                if s.is_empty() {
                    continue;
                }
                r.draw_text(s, FontRole::Ui, PointDip { x, y }, c);
                x += r.measure_text(s, FontRole::Ui).w;
            }
            if !v.rel.is_empty() {
                let rel_x = (row.x + row.w / 2.0).max(x + REL_GAP);
                paint_rel(r, &v.rel, rel_x, row.right() - TEXT_PAD, y, theme);
            }
        }
        if self.count_h() > 0.0 {
            let c = self.count_rect();
            r.draw_line(
                PointDip { x: c.x, y: c.y },
                PointDip {
                    x: c.right(),
                    y: c.y,
                },
                theme.line_number,
                1.0,
            );
            let text = match self.status {
                Status::Building(n) => i005_building(n),
                _ => count_label(self.total),
            };
            let o = PointDip {
                x: c.x + TEXT_PAD,
                y: text_y(c),
            };
            // 件数は入力のたびに変わるのでキャッシュに入れない
            r.draw_transient_text(&text, FontRole::Ui, o, theme.chrome_fg);
        }
        if rect.h > INPUT_ROW_H {
            let y = rect.y + INPUT_ROW_H;
            r.draw_line(
                PointDip { x: rect.x, y },
                PointDip { x: rect.right(), y },
                theme.line_number,
                1.0,
            );
        }
        r.stroke_rect(rect, theme.focus_border, 1.0);
    }

    /// 測定用の要約（検索語・パスは含めない：原則 V）。`items`・`item_rects` は表示中の行だけ（最大 12）。
    pub fn probe(&self) -> QuickOpenProbe {
        let shown = self.shown_rows();
        QuickOpenProbe {
            open: true,
            query_chars: self.input.text().chars().count(),
            items: self.results[self.scroll..self.scroll + shown]
                .iter()
                .map(|v| v.name.clone())
                .collect(),
            total: self.total,
            selected: self.selected,
            status: self.status.probe_name(),
            rect: self.rect,
            item_rects: (0..shown).map(|s| self.row_rect(s)).collect(),
        }
    }
}

/// 相対フォルダを `x` から描く。右端（`limit`）に収まらなければ先頭を「…」に置き換えて末尾側を残す
/// （はみ出す行だけ 1 回確保する）。
fn paint_rel(r: &mut dyn Renderer, rel: &str, x: f32, limit: f32, y: f32, theme: &Theme) {
    let avail = limit - x;
    if avail < 16.0 {
        return;
    }
    let w = r.measure_text(rel, FontRole::Ui).w;
    let o = PointDip { x, y };
    if w <= avail {
        r.draw_text(rel, FontRole::Ui, o, theme.line_number);
        return;
    }
    let n = rel.chars().count();
    let keep = ((avail / w) * n as f32) as usize;
    let keep = keep.saturating_sub(1).min(n);
    let tail: String = std::iter::once('…')
        .chain(rel.chars().skip(n - keep))
        .collect();
    r.draw_text(&tail, FontRole::Ui, o, theme.line_number);
}

#[cfg(test)]
mod tests {
    use ulide_platform::fake::{DrawOp, FakeClipboard, RecordingRenderer};
    use ulide_platform::ui::{Color, Composition, MonoShaper};

    use super::*;
    use crate::theme::LIGHT;

    const CLIENT: SizeDip = SizeDip {
        w: 1024.0,
        h: 800.0,
    };
    const TOP: f32 = 56.0;

    /// 契約 §4 の Q01 のワークスペース（完了済みの一覧）。
    fn q01() -> NameIndex {
        let mut i = NameIndex::new();
        for (d, n) in [
            ("src", "main.rs"),
            ("src", "lib.rs"),
            ("src/model", "types.rs"),
            ("docs", "MAIN_notes.txt"),
            ("", "README.md"),
        ] {
            i.insert(d, n);
        }
        i.finish(false);
        i
    }

    /// `n` 件のファイル（`{prefix}{i:03}.rs`、フォルダ `d`）。`done` なら完了済み。
    fn many(prefix: &str, n: usize, done: bool) -> NameIndex {
        let mut i = NameIndex::new();
        for k in 0..n {
            i.insert("d", &format!("{prefix}{k:03}.rs"));
        }
        if done {
            i.finish(false);
        }
        i
    }

    fn key(vk: u16) -> KeyEvent {
        KeyEvent {
            vk,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
            composing: false,
        }
    }

    fn ctrl(vk: u16) -> KeyEvent {
        KeyEvent {
            ctrl: true,
            ..key(vk)
        }
    }

    fn press(q: &mut QuickOpen, e: KeyEvent) -> Option<QuickOpenAction> {
        q.on_key(&e, &FakeClipboard::default())
    }

    fn opened() -> QuickOpen {
        let mut q = QuickOpen::open(Area::Editor);
        q.layout(CLIENT, TOP);
        q
    }

    /// 検索語を打って、`index` を引いた結果を渡す。
    fn search(q: &mut QuickOpen, index: &NameIndex, term: &str) {
        assert_eq!(q.on_char(term), Some(QuickOpenAction::QueryChanged));
        let res = index.query(q.query(), CANDIDATE_LIMIT);
        q.set_results(&res, index, QoRefresh::QueryChanged);
    }

    fn qo(index: &NameIndex, term: &str) -> QuickOpen {
        let mut q = opened();
        search(&mut q, index, term);
        q
    }

    fn click(p: PointDip) -> MouseEvent {
        MouseEvent {
            kind: MouseKind::Down,
            button: MouseButton::Left,
            pos: p,
            ctrl: false,
            shift: false,
            time_ms: 0,
        }
    }

    fn center(r: RectDip) -> PointDip {
        PointDip {
            x: r.x + r.w / 2.0,
            y: r.y + r.h / 2.0,
        }
    }

    fn ops(q: &mut QuickOpen) -> Vec<DrawOp> {
        let mut r = RecordingRenderer::new();
        q.paint(&mut r, &MonoShaper, &LIGHT);
        r.ops
    }

    fn texts(ops: &[DrawOp]) -> Vec<(String, Color)> {
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::DrawText { s, c, .. } => Some((s.clone(), *c)),
                _ => None,
            })
            .collect()
    }

    fn has_text(ops: &[DrawOp], s: &str) -> bool {
        texts(ops).iter().any(|(t, _)| t == s)
    }

    // ---- QO01〜QO04（配置・件数欄） ----

    #[test]
    fn qo01_open_places_the_box_centred_below_the_editor_top_with_nothing_listed() {
        let mut q = opened();
        let r = q.rect();
        assert_eq!((r.x, r.y, r.w), (212.0, TOP + 8.0, 600.0));
        assert_eq!(r.h, INPUT_ROW_H, "Empty は検索語の段だけ");
        assert_eq!(q.query(), "");
        assert_eq!(q.prev_area(), Area::Editor);
        let p = q.probe();
        assert!(p.open);
        assert_eq!((p.status, p.total, p.items.len()), ("empty", 0, 0));
        assert_eq!(q.selected_candidate(), None);
        // 件数・候補の文字は描かない（検索語の欄は draw_shaped）
        assert!(texts(&ops(&mut q)).is_empty());
    }

    #[test]
    fn qo01_width_shrinks_with_a_narrow_client() {
        let mut q = QuickOpen::open(Area::Tree);
        q.layout(SizeDip { w: 400.0, h: 600.0 }, 30.0);
        let r = q.rect();
        assert_eq!((r.x, r.w, r.y), (16.0, 368.0, 38.0));
        assert!(q.contains(center(r)));
        assert!(!q.contains(PointDip { x: 5.0, y: 5.0 }));
    }

    #[test]
    fn qo02_two_hits_show_two_rows_selected_first_and_the_count() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let p = q.probe();
        assert_eq!(p.items, ["main.rs", "MAIN_notes.txt"]);
        assert_eq!((p.status, p.total, p.selected), ("count", 2, 0));
        assert_eq!(p.item_rects.len(), 2);
        // 高さ = 30 + 2 × 26 + 22
        assert_eq!(q.rect().h, 30.0 + 52.0 + 22.0);
        let o = ops(&mut q);
        assert!(has_text(&o, "2 件"));
        assert!(has_text(&o, "src"));
        assert!(has_text(&o, "docs"));
        // 件数は入力のたびに変わるのでキャッシュに入れない（ファイル名はキャッシュする）
        let mut r = RecordingRenderer::new();
        q.paint(&mut r, &MonoShaper, &LIGHT);
        assert_eq!(r.transient, ["2 件"]);
    }

    #[test]
    fn qo03_no_match_shows_i003_in_the_list_area_and_no_count() {
        let idx = q01();
        let mut q = qo(&idx, "zzz");
        let p = q.probe();
        assert_eq!((p.status, p.total, p.items.len()), ("no_match", 0, 0));
        assert_eq!(
            q.rect().h,
            INPUT_ROW_H + ROW_H,
            "I-003 は 1 行分・件数欄なし"
        );
        let o = ops(&mut q);
        let t = texts(&o);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].0, I003_NO_FILE);
        // 候補の位置（検索語の段より下）に描く
        let at = o
            .iter()
            .find_map(|o| match o {
                DrawOp::DrawText { origin, .. } => Some(*origin),
                _ => None,
            })
            .unwrap();
        assert!(at.y >= q.rect().y + INPUT_ROW_H && at.y < q.rect().bottom());
        assert_eq!(q.selected_candidate(), None);
        assert_eq!(
            press(&mut q, key(vk::RETURN)),
            None,
            "候補が無いと Enter は何もしない"
        );
    }

    #[test]
    fn qo04_three_hundred_hits_show_12_rows_and_the_over_label() {
        let idx = many("a", 300, true);
        let mut q = qo(&idx, "a");
        let p = q.probe();
        assert_eq!((p.status, p.total), ("over", 201));
        assert_eq!(p.items.len(), 12);
        assert_eq!(p.item_rects.len(), 12);
        assert_eq!(q.rect().h, 30.0 + 12.0 * 26.0 + 22.0);
        assert!(has_text(&ops(&mut q), "200 件以上（上位 200 件を表示）"));
        assert_eq!(q.results.len(), 200);
        // 描くのは表示中の 12 行だけ（相対フォルダ 12 ＋ 一致部分 12）
        let t = texts(&ops(&mut q));
        assert_eq!(t.iter().filter(|(s, _)| s == "d").count(), 12);
        assert_eq!(t.iter().filter(|(s, _)| s == "a").count(), 12);
    }

    // ---- QO05〜QO10（キー・マウス） ----

    #[test]
    fn qo05_up_down_move_the_selection_and_stop_at_the_ends() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        assert_eq!(press(&mut q, key(vk::DOWN)), None);
        assert_eq!(q.probe().selected, 1);
        assert_eq!(press(&mut q, key(vk::DOWN)), None);
        assert_eq!(q.probe().selected, 1, "端で止まる");
        assert_eq!(press(&mut q, key(vk::UP)), None);
        assert_eq!(q.probe().selected, 0);
        assert_eq!(press(&mut q, key(vk::UP)), None);
        assert_eq!(q.probe().selected, 0);
    }

    #[test]
    fn qo06_page_keys_move_by_visible_rows_minus_one_and_the_scroll_follows() {
        let idx = many("n", 200, true);
        let mut q = qo(&idx, "n");
        assert_eq!(q.probe().status, "count");
        assert_eq!(press(&mut q, key(VK_NEXT)), None);
        assert_eq!((q.selected, q.scroll), (11, 0));
        press(&mut q, key(VK_NEXT));
        assert_eq!(
            (q.selected, q.scroll),
            (22, 11),
            "選択が見える位置までスクロール"
        );
        assert_eq!(q.probe().items[0], "n011.rs");
        assert_eq!(q.probe().items[11], "n022.rs");
        press(&mut q, key(VK_PRIOR));
        assert_eq!((q.selected, q.scroll), (11, 11));
        for _ in 0..30 {
            press(&mut q, key(VK_NEXT));
        }
        assert_eq!((q.selected, q.scroll), (199, 188), "最後で止まる");
        for _ in 0..30 {
            press(&mut q, key(VK_PRIOR));
        }
        assert_eq!((q.selected, q.scroll), (0, 0));
        // 選択が常に見えている行の中
        let p = q.probe();
        assert_eq!(p.items.len(), 12);
    }

    #[test]
    fn qo07_enter_returns_open_for_the_selected_candidate() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let first = idx.query("main", CANDIDATE_LIMIT).cands[0];
        assert_eq!(
            press(&mut q, key(vk::RETURN)),
            Some(QuickOpenAction::Open(first))
        );
        press(&mut q, key(vk::DOWN));
        let second = idx.query("main", CANDIDATE_LIMIT).cands[1];
        assert_eq!(q.selected_candidate(), Some(second));
        assert_eq!(
            press(&mut q, key(vk::RETURN)),
            Some(QuickOpenAction::Open(second))
        );
    }

    #[test]
    fn qo08_esc_and_ctrl_p_close_and_prev_area_is_kept() {
        let mut q = QuickOpen::open(Area::Tree);
        q.layout(CLIENT, TOP);
        assert_eq!(press(&mut q, key(vk::ESCAPE)), Some(QuickOpenAction::Close));
        assert_eq!(press(&mut q, ctrl(VK_P)), Some(QuickOpenAction::Close));
        assert_eq!(q.prev_area(), Area::Tree);
        // 修飾キー単独は何もしない
        assert_eq!(press(&mut q, key(vk::CONTROL)), None);
    }

    #[test]
    fn qo09_a_click_outside_closes_and_passes_it_on() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let out = PointDip { x: 5.0, y: 5.0 };
        assert_eq!(
            q.on_mouse(&click(out), &MonoShaper),
            Some(QuickOpenAction::CloseAndPass)
        );
        let right = MouseEvent {
            button: MouseButton::Right,
            ..click(out)
        };
        assert_eq!(q.on_mouse(&right, &MonoShaper), None);
        let mv = MouseEvent {
            kind: MouseKind::Move,
            ..click(out)
        };
        assert_eq!(q.on_mouse(&mv, &MonoShaper), None);
    }

    #[test]
    fn qo10_clicking_a_row_opens_that_candidate() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let p = q.probe();
        let second = idx.query("main", CANDIDATE_LIMIT).cands[1];
        assert_eq!(
            q.on_mouse(&click(center(p.item_rects[1])), &MonoShaper),
            Some(QuickOpenAction::Open(second))
        );
        // 検索語の欄のクリックは開かない
        let mut q = qo(&idx, "main");
        assert_eq!(
            q.on_mouse(&click(center(q.input_rect())), &MonoShaper),
            None
        );
        assert!(q.is_dragging());
    }

    // ---- QO11〜QO13（作成中・選択の維持） ----

    #[test]
    fn qo11_building_shows_i005_with_the_candidates_built_so_far() {
        let idx = many("f", 1234, false);
        let mut q = qo(&idx, "f1");
        let p = q.probe();
        assert_eq!(p.status, "building");
        assert_eq!(p.items.len(), 12);
        let o = ops(&mut q);
        assert!(has_text(&o, "ファイル一覧を作成しています…（1,234 件）"));
        assert_eq!(q.rect().h, 30.0 + 12.0 * 26.0 + 22.0);
        // 作成が終われば件数欄だけが変わる（候補はそのまま）
        let mut done = idx;
        done.finish(false);
        q.set_index_status(&done);
        let p2 = q.probe();
        assert_eq!((p2.status, p2.items.clone()), ("over", p.items));
        assert!(has_text(&ops(&mut q), "200 件以上（上位 200 件を表示）"));
    }

    #[test]
    fn qo11_building_with_an_empty_query_shows_only_the_count_line() {
        let idx = many("f", 5, false);
        let mut q = opened();
        q.set_results(&QueryResult::default(), &idx, QoRefresh::QueryChanged);
        assert_eq!(q.probe().status, "building");
        assert_eq!(q.rect().h, INPUT_ROW_H + COUNT_H);
        assert!(has_text(
            &ops(&mut q),
            "ファイル一覧を作成しています…（5 件）"
        ));
    }

    #[test]
    fn qo12_index_growth_keeps_the_same_file_selected() {
        let mut idx = NameIndex::new();
        idx.insert("d", "a1.rs");
        idx.insert("d", "a22.rs");
        let mut q = qo(&idx, "a");
        let chosen = q.selected_candidate().unwrap();
        assert_eq!(idx.name(&chosen), "a1.rs");
        // 先頭に割り込む短い名前が増える（a1.rs は 2 番目へ）
        idx.insert("d", "a.rs");
        let res = idx.query("a", CANDIDATE_LIMIT);
        q.set_results(&res, &idx, QoRefresh::IndexGrew);
        assert_eq!(q.selected_candidate(), Some(chosen));
        let p = q.probe();
        assert_eq!((p.selected, p.items[1].as_str()), (1, "a1.rs"));
        // 選んだファイルが結果から消えたら先頭
        let res = idx.query("a2", CANDIDATE_LIMIT);
        q.set_results(&res, &idx, QoRefresh::IndexGrew);
        assert_eq!(q.probe().selected, 0);
    }

    #[test]
    fn qo13_a_new_query_resets_selection_and_scroll() {
        let idx = many("n", 200, true);
        let mut q = qo(&idx, "n");
        for _ in 0..3 {
            press(&mut q, key(VK_NEXT));
        }
        assert_eq!((q.selected, q.scroll), (33, 22));
        assert_eq!(q.on_char("0"), Some(QuickOpenAction::QueryChanged));
        let res = idx.query(q.query(), CANDIDATE_LIMIT);
        q.set_results(&res, &idx, QoRefresh::QueryChanged);
        assert_eq!((q.selected, q.scroll), (0, 0));
    }

    // ---- QO14（描画） ----

    #[test]
    fn qo14_the_hit_is_painted_with_the_focus_border_colour() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let t = texts(&ops(&mut q));
        // 1 行目：main.rs（hit = 0..4）、相対フォルダ src
        assert_eq!(t[0], ("main".to_string(), LIGHT.focus_border));
        assert_eq!(t[1], (".rs".to_string(), LIGHT.chrome_fg));
        assert_eq!(t[2], ("src".to_string(), LIGHT.line_number));
        // 2 行目：MAIN_notes.txt（fold で一致）、docs
        assert_eq!(t[3], ("MAIN".to_string(), LIGHT.focus_border));
        assert_eq!(t[4], ("_notes.txt".to_string(), LIGHT.chrome_fg));
        assert_eq!(t[5], ("docs".to_string(), LIGHT.line_number));
        // 件数欄
        assert_eq!(t[6].0, "2 件");
    }

    #[test]
    fn qo14_mid_name_hit_and_nested_folder_use_backslashes() {
        let mut idx = NameIndex::new();
        idx.insert("src/model", "domain.rs");
        idx.finish(false);
        let mut q = qo(&idx, "oma");
        let t = texts(&ops(&mut q));
        assert_eq!(t[0], ("d".to_string(), LIGHT.chrome_fg));
        assert_eq!(t[1], ("oma".to_string(), LIGHT.focus_border));
        assert_eq!(t[2], ("in.rs".to_string(), LIGHT.chrome_fg));
        assert!(t.iter().any(|(s, _)| s == "src\\model"));
    }

    #[test]
    fn qo14_selected_row_has_the_selected_background_and_frame_is_focus_border() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let o = ops(&mut q);
        let sel = q.probe().item_rects[0];
        assert!(o.iter().any(|d| matches!(d,
            DrawOp::FillRect { r, c } if *r == sel && *c == LIGHT.tree_selected_bg)));
        let rect = q.rect();
        assert!(o.iter().any(|d| matches!(d,
            DrawOp::StrokeRect { r, c, .. } if *r == rect && *c == LIGHT.focus_border)));
        assert!(o.iter().any(|d| matches!(d,
            DrawOp::FillRect { r, c } if r.w == rect.w && r.h == rect.h
                && *c == LIGHT.chrome_bg)));
        // 影（2 DIP ずらした矩形）が背景より先
        let shadow = o.iter().position(|d| {
            matches!(d,
            DrawOp::FillRect { r, .. } if r.x == rect.x + SHADOW && r.y == rect.y + SHADOW)
        });
        let bg = o.iter().position(|d| {
            matches!(d,
            DrawOp::FillRect { r, c } if *r == rect && *c == LIGHT.chrome_bg)
        });
        assert!(shadow.unwrap() < bg.unwrap());
    }

    #[test]
    fn control_characters_in_names_are_escaped_and_the_hit_follows() {
        let mut idx = NameIndex::new();
        idx.insert("a\u{1}d/e", "x\u{7}b.rs");
        idx.finish(false);
        let mut q = qo(&idx, "b");
        let p = q.probe();
        assert_eq!(p.items, ["x\\u{0007}b.rs"]);
        let t = texts(&ops(&mut q));
        assert_eq!(t[0], ("x\\u{0007}".to_string(), LIGHT.chrome_fg));
        assert_eq!(t[1], ("b".to_string(), LIGHT.focus_border));
        assert!(t.iter().any(|(s, _)| s == "a\\u{0001}d\\e"));
    }

    #[test]
    fn a_long_folder_is_shortened_from_the_front_to_fit() {
        let mut idx = NameIndex::new();
        let dir = "very_long_folder_name/".repeat(12);
        idx.insert(dir.trim_end_matches('/'), "m.rs");
        idx.finish(false);
        let mut q = qo(&idx, "m");
        let t = texts(&ops(&mut q));
        let rel = &t[2].0;
        assert!(rel.starts_with('…') && rel.chars().count() < dir.chars().count());
    }

    // ---- QO15〜QO17（入力） ----

    #[test]
    fn qo15_pasting_261_chars_keeps_260() {
        let mut q = opened();
        let clip = FakeClipboard::default();
        *clip.text.borrow_mut() = Some("a".repeat(261));
        assert_eq!(
            q.on_key(&ctrl(0x56), &clip),
            Some(QuickOpenAction::QueryChanged)
        );
        assert_eq!(q.query().chars().count(), 260);
        assert_eq!(q.probe().query_chars, 260);
        // Ctrl+A は内容を変えない
        assert_eq!(q.on_key(&ctrl(0x41), &clip), None);
    }

    #[test]
    fn qo16_a_query_change_is_reported_and_the_old_results_stay_until_set_results() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let before = q.probe();
        assert_eq!(q.on_char("x"), Some(QuickOpenAction::QueryChanged));
        assert_eq!(
            q.on_key(&key(0x08), &FakeClipboard::default()),
            Some(QuickOpenAction::QueryChanged)
        );
        let after = q.probe();
        assert_eq!(after.items, before.items);
        assert_eq!((after.total, after.status), (before.total, before.status));
        assert_eq!(after.query_chars, before.query_chars);
        // 入力欄の移動だけのキーは動作なし
        assert_eq!(press(&mut q, key(vk::LEFT)), None);
        assert_eq!(press(&mut q, key(vk::UP)), None);
    }

    #[test]
    fn qo17_enter_while_composing_goes_to_the_input() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let ev = ImeEvent::Composition(Composition {
            text: "に".into(),
            clauses: Vec::new(),
            cursor: 3,
        });
        assert_eq!(q.on_ime(&ev), None);
        assert!(q.input.is_composing());
        let enter = KeyEvent {
            composing: true,
            ..key(vk::RETURN)
        };
        assert_eq!(press(&mut q, enter), None, "候補を開かない");
        let esc = KeyEvent {
            composing: true,
            ..key(vk::ESCAPE)
        };
        assert_eq!(press(&mut q, esc), None, "変換中の Esc は閉じない");
        // 確定は検索語の変更
        assert_eq!(
            q.on_ime(&ImeEvent::Commit("日本".into())),
            Some(QuickOpenAction::QueryChanged)
        );
        assert!(q.query().ends_with("日本"));
        assert_eq!(q.on_ime(&ImeEvent::End), None);
    }

    // ---- そのほか（マウス・IME の矩形・測定） ----

    #[test]
    fn wheel_scrolls_the_list_without_moving_the_selection() {
        let idx = many("n", 200, true);
        let mut q = qo(&idx, "n");
        let inside = center(q.rect());
        let wheel = |delta: i16, horizontal: bool, pos: PointDip| MouseEvent {
            kind: MouseKind::Wheel { delta, horizontal },
            button: MouseButton::Middle,
            pos,
            ctrl: false,
            shift: false,
            time_ms: 0,
        };
        assert_eq!(q.on_mouse(&wheel(-120, false, inside), &MonoShaper), None);
        assert_eq!((q.scroll, q.selected), (3, 0));
        assert_eq!(q.probe().items[0], "n003.rs");
        q.on_mouse(&wheel(120, false, inside), &MonoShaper);
        assert_eq!(q.scroll, 0);
        q.on_mouse(&wheel(120, false, inside), &MonoShaper);
        assert_eq!(q.scroll, 0, "先頭で止まる");
        q.on_mouse(&wheel(-120, true, inside), &MonoShaper);
        assert_eq!(q.scroll, 0, "横ホイールは無視");
        q.on_mouse(
            &wheel(-120, false, PointDip { x: 5.0, y: 5.0 }),
            &MonoShaper,
        );
        assert_eq!(q.scroll, 0, "画面の外は無視");
        for _ in 0..100 {
            q.on_mouse(&wheel(-120, false, inside), &MonoShaper);
        }
        assert_eq!(q.scroll, 188, "最後で止まる");
        // 見えていない選択行は Enter で開く対象のまま
        assert_eq!(q.selected, 0);
    }

    #[test]
    fn dragging_in_the_input_selects_text_and_ends_on_up() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        let ir = q.input_rect();
        let down = click(PointDip {
            x: ir.x + 5.0,
            y: ir.y + 5.0,
        });
        assert_eq!(q.on_mouse(&down, &MonoShaper), None);
        assert!(q.is_dragging());
        let mv = MouseEvent {
            kind: MouseKind::Move,
            pos: PointDip {
                x: ir.x + 60.0,
                y: ir.y + 5.0,
            },
            ..down
        };
        assert_eq!(q.on_mouse(&mv, &MonoShaper), None);
        assert!(q.is_dragging());
        let up = MouseEvent {
            kind: MouseKind::Up,
            ..mv
        };
        assert_eq!(q.on_mouse(&up, &MonoShaper), None);
        assert!(!q.is_dragging());
        assert!(!q.input.selection().is_empty());
    }

    #[test]
    fn cursor_is_an_ibeam_over_the_input_an_arrow_elsewhere_and_none_outside() {
        let idx = q01();
        let q = qo(&idx, "main");
        assert_eq!(
            q.cursor_at(center(q.input_rect())),
            Some(CursorShape::IBeam)
        );
        assert_eq!(
            q.cursor_at(center(q.probe().item_rects[0])),
            Some(CursorShape::Arrow)
        );
        assert_eq!(q.cursor_at(PointDip { x: 5.0, y: 5.0 }), None);
    }

    #[test]
    fn ime_rects_follow_the_input_after_it_is_shaped() {
        let idx = q01();
        let mut q = qo(&idx, "main");
        assert!(q.ime_char_rect(0).is_none(), "整形前は None");
        ops(&mut q);
        let ir = q.input_rect();
        let c = q.ime_caret_rect();
        assert!(c.x > ir.x && c.right() <= ir.right() && c.y >= ir.y && c.bottom() <= ir.bottom());
        let ch = q.ime_char_rect(2).unwrap();
        assert!(ch.x > ir.x && ch.x < c.x);
    }

    #[test]
    fn probe_has_counts_and_names_only() {
        let idx = q01();
        let q = qo(&idx, "main");
        let p = q.probe();
        assert_eq!(p.query_chars, 4);
        assert_eq!(p.rect, q.rect());
        let dump = format!("{p:?}");
        assert!(
            !dump.contains("src") && !dump.contains("docs"),
            "パスは含めない"
        );
        for r in &p.item_rects {
            assert!(r.x >= p.rect.x && r.right() <= p.rect.right());
            assert!(r.y >= p.rect.y && r.bottom() <= p.rect.bottom());
        }
    }

    #[test]
    fn rect_is_recomputed_when_results_change() {
        let idx = many("n", 200, true);
        let mut q = qo(&idx, "n");
        assert_eq!(q.rect().h, 364.0);
        let res = idx.query("n00", CANDIDATE_LIMIT);
        q.set_results(&res, &idx, QoRefresh::QueryChanged);
        assert_eq!(q.rect().h, 30.0 + 10.0 * 26.0 + 22.0);
        q.layout(CLIENT, 100.0);
        assert_eq!(q.rect().y, 108.0);
    }
}
