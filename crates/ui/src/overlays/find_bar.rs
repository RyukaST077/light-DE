//! 検索・置換バー `FindBar`（SCR-003、research R-07・R-09）。
//!
//! 表示・入力・当たり判定だけを持つ。検索そのもの・置換・選択の移動は `FindAction` として返し、app の
//! `find_flow` が実行する。バーは Ctrl+F／Ctrl+H で作り、閉じたら捨てる（起動時には何も作らない）。
//! 描画は色だけ配色トークンから引き、割り当ては入力欄の整形（内容が変わったときだけ）以外にしない。

use ulide_core::search::{CountLabel, FindState, QUERY_MAX_CHARS, Query};
use ulide_platform::ui::{
    Clipboard, CursorShape, FindProbe, FontRole, ImeEvent, KeyEvent, MouseButton, MouseEvent,
    MouseKind, PointDip, RectDip, Renderer, TextShaper,
};

use super::text_input::{TextInput, TextInputResult};
use super::{FindHighlights, OWNER_FIND_QUERY, OWNER_FIND_REPLACE};
use crate::keymap::vk;
use crate::messages::count_text;
use crate::theme::Theme;

/// バーの幅（DIP）。エディタ幅が `NARROW_BELOW` 未満なら「エディタ幅 − 20」。
pub const BAR_W: f32 = 420.0;
/// これ未満のエディタ幅ではバーを縮める（DIP）。
pub const NARROW_BELOW: f32 = 440.0;
/// 1 段の高さ（DIP）。置換モードは 2 段。
pub const ROW_H: f32 = 30.0;

const PAD: f32 = 4.0;
const GAP: f32 = 2.0;
const INPUT_H: f32 = 22.0;
const BTN_H: f32 = 24.0;
const ICON_W: f32 = 24.0;
const CASE_W: f32 = 28.0;
const COUNT_W: f32 = 150.0;
const REPLACE_W: f32 = 48.0;
const REPLACE_ALL_W: f32 = 84.0;

/// `Aa` ボタンの表示。
pub const LABEL_CASE: &str = "Aa";
/// `↑` ボタンの表示。
pub const LABEL_PREV: &str = "↑";
/// `↓` ボタンの表示。
pub const LABEL_NEXT: &str = "↓";
/// `×` ボタンの表示。
pub const LABEL_CLOSE: &str = "×";
/// ［置換］ボタンの表示。
pub const LABEL_REPLACE: &str = "置換";
/// ［すべて置換］ボタンの表示。
pub const LABEL_REPLACE_ALL: &str = "すべて置換";

const VK_C: u16 = 0x43;
const VK_F3: u16 = 0x72;

/// 1 段（検索のみ）か 2 段（置換つき）か。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindMode {
    /// 検索のみ（高さ 30）。
    Find,
    /// 置換つき（高さ 60）。
    Replace,
}

/// バーの部品。並びは Tab 順・`FindProbe::items` の順。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindItem {
    /// 検索語の入力欄
    Query,
    /// `Aa`（大文字小文字の区別）
    Case,
    /// `↑`
    Prev,
    /// `↓`
    Next,
    /// `×`
    Close,
    /// 置換語の入力欄
    Replace,
    /// ［置換］
    ReplaceOne,
    /// ［すべて置換］
    ReplaceAll,
}

impl FindItem {
    /// Tab 順（`FindProbe::items` の順でもある）。
    pub const ALL: [FindItem; 8] = [
        FindItem::Query,
        FindItem::Case,
        FindItem::Prev,
        FindItem::Next,
        FindItem::Close,
        FindItem::Replace,
        FindItem::ReplaceOne,
        FindItem::ReplaceAll,
    ];

    /// 2 段目（置換モードだけ）の部品か。
    pub fn is_replace_row(self) -> bool {
        matches!(
            self,
            FindItem::Replace | FindItem::ReplaceOne | FindItem::ReplaceAll
        )
    }

    /// 入力欄か。
    pub fn is_input(self) -> bool {
        matches!(self, FindItem::Query | FindItem::Replace)
    }

    fn probe_name(self) -> &'static str {
        match self {
            FindItem::Query => "query",
            FindItem::Case => "case",
            FindItem::Prev => "prev",
            FindItem::Next => "next",
            FindItem::Close => "close",
            FindItem::Replace => "replace",
            FindItem::ReplaceOne => "replace_one",
            FindItem::ReplaceAll => "replace_all",
        }
    }
}

/// controller が実行する動作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindAction {
    /// 検索語・区別が変わった：再検索して現在の一致を選択する（`move_selection = true`：A-006）
    Search,
    /// 次の一致へ
    SelectNext,
    /// 前の一致へ
    SelectPrev,
    /// 現在の一致を置換して次へ
    ReplaceOne,
    /// すべて置換
    ReplaceAll,
    /// バーを閉じる（エディタへフォーカス、選択はそのまま）
    Close,
    /// エディタへフォーカスを戻す（バーは開いたまま。`blur` と同じ）
    FocusEditor,
}

/// 入力 1 回の結果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FindOutcome {
    /// バーが処理した（false なら controller は従来の経路：Shell → エディタへ渡す）
    pub consumed: bool,
    /// 実行する動作（順に）
    pub actions: Vec<FindAction>,
    /// バーの矩形を無効化する
    pub repaint_bar: bool,
}

impl FindOutcome {
    fn done(repaint_bar: bool) -> Self {
        Self {
            consumed: true,
            actions: Vec::new(),
            repaint_bar,
        }
    }

    fn act(a: FindAction, repaint_bar: bool) -> Self {
        Self {
            consumed: true,
            actions: vec![a],
            repaint_bar,
        }
    }
}

/// `open` に渡す前回の値（app の `FindMemory` から写す。ui は app の型を知らない）。
#[derive(Clone, Copy, Debug, Default)]
pub struct FindInit<'a> {
    /// 前回の検索語
    pub query: &'a str,
    /// 前回の置換語
    pub replace: &'a str,
    /// 前回の大文字小文字の区別
    pub case_sensitive: bool,
}

/// 最後に配置した各部品の矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FindRects {
    /// バー全体
    pub bar: RectDip,
    /// `FindItem::ALL` の順。置換モードでない間の 2 段目は大きさ 0
    pub items: [RectDip; 8],
    /// 件数欄
    pub count: RectDip,
}

const ZERO: RectDip = RectDip {
    x: 0.0,
    y: 0.0,
    w: 0.0,
    h: 0.0,
};

/// 検索・置換バー（SCR-003）。
#[derive(Debug)]
pub struct FindBar {
    mode: FindMode,
    query: TextInput,
    replace: TextInput,
    /// 検索条件・結果・現在の一致（`query.text` は検索語の入力欄に追従する）。app が結果を入れる
    pub state: FindState,
    /// バーの中のフォーカス。`None`＝バーは開いているがエディタにフォーカス（R-07）
    pub focus: Option<FindItem>,
    /// 検索語の入力中の基準の位置（バイト：A-006）
    pub anchor: usize,
    /// アクティブなタブが読み取り専用（置換の部品を無効：FR-016）。`set_read_only` で変える
    pub read_only: bool,
    /// 最新のワーカーの依頼番号（0＝無し）
    pub req: u64,
    /// `FIND_TIMER` を張っているか
    pub debounce: bool,
    rects: FindRects,
    /// 最後の `layout` の引数（モード切り替えで配置し直す）
    area: (RectDip, f32),
    /// 入力欄のドラッグ選択中
    drag: bool,
}

impl FindBar {
    /// バーを作る。検索語は `prefill`（選択範囲）か前回の値、全選択して `focus = Some(Query)`。
    pub fn open(mode: FindMode, prefill: Option<&str>, init: FindInit<'_>, anchor: usize) -> Self {
        let mut query = TextInput::new(OWNER_FIND_QUERY, QUERY_MAX_CHARS);
        query.set_text(prefill.unwrap_or(init.query));
        query.select_all();
        let mut replace = TextInput::new(OWNER_FIND_REPLACE, QUERY_MAX_CHARS);
        replace.set_text(init.replace);
        let state = FindState::new(Query::new(query.text(), init.case_sensitive));
        Self {
            mode,
            query,
            replace,
            state,
            focus: Some(FindItem::Query),
            anchor,
            read_only: false,
            req: 0,
            debounce: false,
            rects: FindRects {
                bar: ZERO,
                items: [ZERO; 8],
                count: ZERO,
            },
            area: (ZERO, 0.0),
            drag: false,
        }
    }

    /// 既に開いているバーのモードを合わせ、検索語へフォーカスして全選択、`anchor` を取り直す（A-004、A-006）。
    pub fn reopen(&mut self, mode: FindMode, anchor: usize) {
        self.mode = mode;
        self.focus = Some(FindItem::Query);
        self.query.select_all();
        self.anchor = anchor;
        self.drag = false;
        let (area, vbar_w) = self.area;
        self.layout(area, vbar_w);
    }

    /// 読み取り専用かどうかを写す。置換の部品にあったフォーカスは検索語へ移す。
    pub fn set_read_only(&mut self, ro: bool) {
        self.read_only = ro;
        if ro && self.focus.is_some_and(FindItem::is_replace_row) {
            self.focus = Some(FindItem::Query);
        }
    }

    /// バーのフォーカスを外す（エディタをクリックしたとき・F6 で領域を移ったとき。バーは開いたまま：FR-003）。
    pub fn blur(&mut self) {
        self.focus = None;
        self.drag = false;
    }

    // ---- 状態の取り出し ----

    /// 現在のモード。
    pub fn mode(&self) -> FindMode {
        self.mode
    }

    /// 検索語（`state.query.text` と同じ）。
    pub fn query_text(&self) -> &str {
        self.query.text()
    }

    /// 置換語。
    pub fn replace_text(&self) -> &str {
        self.replace.text()
    }

    /// 大文字小文字を区別するか。
    pub fn case_sensitive(&self) -> bool {
        self.state.query.case_sensitive
    }

    /// 置換の部品が使えるか（置換モードで、読み取り専用でない）。
    pub fn replace_enabled(&self) -> bool {
        self.mode == FindMode::Replace && !self.read_only
    }

    /// 置換の実行後に両方の入力欄の取り消し履歴を捨てる（A-010）。
    pub fn clear_history(&mut self) {
        self.query.clear_history();
        self.replace.clear_history();
    }

    /// どちらかの入力欄が IME の変換中か。
    pub fn is_composing(&self) -> bool {
        self.query.is_composing() || self.replace.is_composing()
    }

    /// フォーカス中の入力欄とその矩形。
    fn focused_input(&self) -> Option<(&TextInput, RectDip)> {
        match self.focus? {
            FindItem::Query => Some((&self.query, self.rects.items[0])),
            FindItem::Replace => Some((&self.replace, self.rects.items[5])),
            _ => None,
        }
    }

    /// フォーカス中の入力欄の矩形（`ImeControl::set_caret` の欄）。入力欄にフォーカスが無ければ `None`。
    pub fn input_rect(&self) -> Option<RectDip> {
        self.focused_input().map(|(_, r)| r)
    }

    /// フォーカス中の入力欄のキャレットの矩形（クライアント座標。整形しない）。
    pub fn ime_caret_rect(&self) -> Option<RectDip> {
        self.focused_input().map(|(t, r)| t.caret_rect(r))
    }

    /// フォーカス中の入力欄の `byte` の文字の矩形（`ime_char_rect`。まだ整形していなければ `None`）。
    pub fn ime_char_rect(&self, byte: usize) -> Option<RectDip> {
        self.focused_input().and_then(|(t, r)| t.char_rect(byte, r))
    }

    /// `EditorView::paint` に渡す一致の強調。検索語が空なら `None`。
    pub fn highlights(&self) -> Option<FindHighlights<'_>> {
        (!self.state.query.text.is_empty()).then(|| FindHighlights {
            ranges: &self.state.matches.ranges,
            current: self.state.current,
        })
    }

    // ---- 配置 ----

    /// バーの矩形。`layout` 前は大きさ 0。
    pub fn rect(&self) -> RectDip {
        self.rects.bar
    }

    /// 各部品の矩形。
    pub fn rects(&self) -> &FindRects {
        &self.rects
    }

    /// 点がバーの中か。
    pub fn contains(&self, p: PointDip) -> bool {
        self.rects.bar.contains(p)
    }

    /// 配置する。`editor` はエディタ領域、`vbar_w` は縦スクロールバーの幅。バーの矩形を返す。
    pub fn layout(&mut self, editor: RectDip, vbar_w: f32) -> RectDip {
        self.area = (editor, vbar_w);
        let w = if editor.w < NARROW_BELOW {
            (editor.w - 20.0).max(0.0)
        } else {
            BAR_W
        };
        let rows = if self.mode == FindMode::Replace {
            2.0
        } else {
            1.0
        };
        let bar = RectDip {
            x: editor.right() - vbar_w - w,
            y: editor.y + 4.0,
            w,
            h: ROW_H * rows,
        };
        let btn = |x: f32, y: f32, w: f32| RectDip {
            x,
            y: y + 3.0,
            w,
            h: BTN_H,
        };
        let mut it = [ZERO; 8];
        // 1 段目：右から × ↓ ↑ 件数 Aa、残りが検索語
        let right = bar.right() - PAD;
        it[FindItem::Close as usize] = btn(right - ICON_W, bar.y, ICON_W);
        it[FindItem::Next as usize] = btn(right - 2.0 * ICON_W - GAP, bar.y, ICON_W);
        it[FindItem::Prev as usize] = btn(right - 3.0 * ICON_W - 2.0 * GAP, bar.y, ICON_W);
        let count_x = right - 3.0 * ICON_W - 2.0 * GAP - PAD - COUNT_W;
        let case_x = count_x - PAD - CASE_W;
        let count = btn(count_x, bar.y, COUNT_W);
        it[FindItem::Case as usize] = btn(case_x, bar.y, CASE_W);
        it[FindItem::Query as usize] = RectDip {
            x: bar.x + PAD,
            y: bar.y + 4.0,
            w: (case_x - PAD - bar.x - PAD).max(0.0),
            h: INPUT_H,
        };
        if self.mode == FindMode::Replace {
            let y = bar.y + ROW_H;
            let all_x = right - REPLACE_ALL_W;
            let one_x = all_x - GAP - REPLACE_W;
            it[FindItem::ReplaceAll as usize] = btn(all_x, y, REPLACE_ALL_W);
            it[FindItem::ReplaceOne as usize] = btn(one_x, y, REPLACE_W);
            it[FindItem::Replace as usize] = RectDip {
                x: bar.x + PAD,
                y: y + 4.0,
                w: (one_x - PAD - bar.x - PAD).max(0.0),
                h: INPUT_H,
            };
        }
        self.rects = FindRects {
            bar,
            items: it,
            count,
        };
        bar
    }

    // ---- キー・文字・IME ----

    fn enabled(&self, it: FindItem) -> bool {
        !it.is_replace_row() || self.replace_enabled()
    }

    /// Tab で次／前の有効な部品へ（端で折り返す）。
    fn tab(&mut self, back: bool) -> FindOutcome {
        let n = FindItem::ALL.len();
        let from = self.focus.map_or(0, |f| f as usize);
        let step = if back { n - 1 } else { 1 };
        let mut i = from;
        for _ in 0..n {
            i = (i + step) % n;
            let it = FindItem::ALL[i];
            if self.enabled(it) {
                self.focus = Some(it);
                match it {
                    FindItem::Query => self.query.select_all(),
                    FindItem::Replace => self.replace.select_all(),
                    _ => {}
                }
                break;
            }
        }
        FindOutcome::done(true)
    }

    fn toggle_case(&mut self) -> FindOutcome {
        self.state.query.case_sensitive = !self.state.query.case_sensitive;
        FindOutcome::act(FindAction::Search, true)
    }

    /// ボタンの動作（Space／Enter／クリック）。
    fn activate(&mut self, it: FindItem) -> FindOutcome {
        match it {
            FindItem::Case => self.toggle_case(),
            FindItem::Prev => FindOutcome::act(FindAction::SelectPrev, true),
            FindItem::Next => FindOutcome::act(FindAction::SelectNext, true),
            FindItem::Close => FindOutcome::act(FindAction::Close, false),
            FindItem::ReplaceOne if self.replace_enabled() => {
                FindOutcome::act(FindAction::ReplaceOne, true)
            }
            FindItem::ReplaceAll if self.replace_enabled() => {
                FindOutcome::act(FindAction::ReplaceAll, true)
            }
            _ => FindOutcome::done(false),
        }
    }

    /// 検索語の入力欄の結果を `FindOutcome` にする（内容が変わったら `Search`）。
    fn query_result(&mut self, r: TextInputResult) -> FindOutcome {
        match r {
            TextInputResult::Changed => {
                self.state.query.text.clear();
                self.state.query.text.push_str(self.query.text());
                FindOutcome::act(FindAction::Search, true)
            }
            TextInputResult::Moved => FindOutcome::done(true),
            _ => FindOutcome::default(),
        }
    }

    fn replace_result(r: TextInputResult) -> FindOutcome {
        match r {
            TextInputResult::Changed | TextInputResult::Moved => FindOutcome::done(true),
            _ => FindOutcome::default(),
        }
    }

    /// キー押下（R-07 の 1・2）。処理しなかったキーは `consumed = false`（controller が Shell → エディタへ渡す。
    /// 取り消しの段が無い入力欄の Ctrl+Z もここ：A-010）。IME 変換中・修飾キー単独も処理しない（K23）。
    pub fn on_key(&mut self, e: &KeyEvent, clip: &dyn Clipboard) -> FindOutcome {
        if e.composing || vk::is_modifier(e.vk) {
            return FindOutcome::default();
        }
        let plain = !e.ctrl && !e.alt;
        // エディタにフォーカスがあっても効くキー（R-07 の 2）
        match e.vk {
            vk::ESCAPE if plain => return FindOutcome::act(FindAction::Close, false),
            VK_F3 if plain => {
                let a = if e.shift {
                    FindAction::SelectPrev
                } else {
                    FindAction::SelectNext
                };
                return FindOutcome::act(a, true);
            }
            VK_C if e.alt && !e.ctrl && !e.shift => return self.toggle_case(),
            _ => {}
        }
        let Some(f) = self.focus else {
            return FindOutcome::default();
        };
        if e.vk == vk::RETURN && e.ctrl && e.alt {
            return if self.replace_enabled() {
                FindOutcome::act(FindAction::ReplaceAll, true)
            } else {
                FindOutcome::done(false)
            };
        }
        if e.vk == vk::TAB && plain {
            return self.tab(e.shift);
        }
        match f {
            FindItem::Query => {
                if e.vk == vk::RETURN && plain {
                    let a = if e.shift {
                        FindAction::SelectPrev
                    } else {
                        FindAction::SelectNext
                    };
                    return FindOutcome::act(a, true);
                }
                let r = self.query.on_key(e, clip);
                self.query_result(r)
            }
            FindItem::Replace => {
                if e.vk == vk::RETURN && plain {
                    return if e.shift {
                        FindOutcome::done(false)
                    } else if self.replace_enabled() {
                        FindOutcome::act(FindAction::ReplaceOne, true)
                    } else {
                        FindOutcome::done(false)
                    };
                }
                if self.read_only {
                    return FindOutcome::default();
                }
                Self::replace_result(self.replace.on_key(e, clip))
            }
            _ => {
                if (e.vk == vk::SPACE || e.vk == vk::RETURN) && plain {
                    self.activate(f)
                } else {
                    FindOutcome::default()
                }
            }
        }
    }

    /// WM_CHAR の文字列。バーにフォーカスがあれば（ボタン上でも）必ず処理する（エディタへ文字を漏らさない）。
    pub fn on_char(&mut self, s: &str) -> FindOutcome {
        match self.focus {
            Some(FindItem::Query) => {
                let r = self.query.on_char(s);
                self.query_result(r).or_consumed()
            }
            Some(FindItem::Replace) if !self.read_only => {
                Self::replace_result(self.replace.on_char(s)).or_consumed()
            }
            Some(_) => FindOutcome::done(false),
            None => FindOutcome::default(),
        }
    }

    /// IME の通知（確定は `Commit` → 検索語なら `Search`）。
    pub fn on_ime(&mut self, ev: &ImeEvent) -> FindOutcome {
        match self.focus {
            Some(FindItem::Query) => {
                let r = self.query.on_ime(ev);
                self.query_result(r).or_consumed()
            }
            Some(FindItem::Replace) if !self.read_only => {
                Self::replace_result(self.replace.on_ime(ev)).or_consumed()
            }
            Some(_) => FindOutcome::done(false),
            None => FindOutcome::default(),
        }
    }

    // ---- マウス ----

    /// 点の下の部品（置換モードでない間の 2 段目・無効な部品は含めない）。
    fn item_at(&self, p: PointDip) -> Option<FindItem> {
        FindItem::ALL
            .into_iter()
            .find(|&it| self.rects.items[it as usize].contains(p))
    }

    /// マウス。バーの中の左ボタンは処理済み（`consumed`）。バーの外は `consumed = false`
    /// （controller がバーのフォーカスを `blur` してエディタへ渡す：M02）。
    pub fn on_mouse(&mut self, e: &MouseEvent, shaper: &dyn TextShaper) -> FindOutcome {
        match e.kind {
            MouseKind::Down | MouseKind::DoubleClick if self.contains(e.pos) => {
                if e.button != MouseButton::Left {
                    return FindOutcome::done(false);
                }
                let Some(it) = self.item_at(e.pos) else {
                    self.focus.get_or_insert(FindItem::Query);
                    return FindOutcome::done(true);
                };
                if !self.enabled(it) {
                    return FindOutcome::done(false);
                }
                let rect = self.rects.items[it as usize];
                match it {
                    FindItem::Query => {
                        self.focus = Some(it);
                        self.drag = self.query.on_mouse(e, rect, shaper);
                        FindOutcome::done(true)
                    }
                    FindItem::Replace => {
                        self.focus = Some(it);
                        self.drag = self.replace.on_mouse(e, rect, shaper);
                        FindOutcome::done(true)
                    }
                    _ => {
                        // 検索語に打ち込み続けられるよう、フォーカスが無ければ検索語へ（ボタンへは移さない）
                        self.focus.get_or_insert(FindItem::Query);
                        let mut o = self.activate(it);
                        o.repaint_bar = true;
                        o
                    }
                }
            }
            MouseKind::Move | MouseKind::Up if self.drag => {
                let input = match self.focus {
                    Some(FindItem::Query) => Some((&mut self.query, self.rects.items[0])),
                    Some(FindItem::Replace) => Some((&mut self.replace, self.rects.items[5])),
                    _ => None,
                };
                let moved = input.is_some_and(|(t, r)| t.on_mouse(e, r, shaper));
                if e.kind == MouseKind::Up {
                    self.drag = false;
                }
                FindOutcome {
                    consumed: moved,
                    actions: Vec::new(),
                    repaint_bar: moved,
                }
            }
            _ => FindOutcome::default(),
        }
    }

    /// バーの上のカーソルの形（入力欄は I ビーム、ほかは矢印）。バーの外は `None`（M06）。
    pub fn cursor_at(&self, p: PointDip) -> Option<CursorShape> {
        if !self.contains(p) {
            return None;
        }
        Some(match self.item_at(p) {
            Some(FindItem::Query) => CursorShape::IBeam,
            Some(FindItem::Replace) if !self.read_only => CursorShape::IBeam,
            _ => CursorShape::Arrow,
        })
    }

    // ---- 描画・測定 ----

    /// バーを描く（data-model §2.3）。
    pub fn paint(&mut self, r: &mut dyn Renderer, shaper: &dyn TextShaper, theme: &Theme) {
        let bar = self.rects.bar;
        let it = self.rects.items;
        let label = self.state.count_label();
        let no_match = label == CountLabel::NoMatch;
        let line_h = shaper.font_metrics(FontRole::Ui).line_h;
        r.fill_rect(bar, theme.chrome_bg);
        r.stroke_rect(bar, theme.line_number, 1.0);
        let frame = |focused: bool, err: bool| {
            if err {
                theme.error
            } else if focused {
                theme.focus_border
            } else {
                theme.line_number
            }
        };
        let f = self.focus;
        self.query.paint(
            r,
            shaper,
            theme,
            it[FindItem::Query as usize],
            f == Some(FindItem::Query),
            frame(f == Some(FindItem::Query), no_match),
        );
        button(
            r,
            line_h,
            it[FindItem::Case as usize],
            LABEL_CASE,
            theme.chrome_fg,
            self.state.query.case_sensitive,
            f == Some(FindItem::Case),
            theme,
        );
        if let Some(text) = count_text(label) {
            let c = self.rects.count;
            let color = if no_match {
                theme.error
            } else {
                theme.chrome_fg
            };
            let o = PointDip {
                x: c.x + PAD,
                y: c.y + ((c.h - line_h) / 2.0).max(0.0),
            };
            // 件数は検索のたびに変わるのでキャッシュに入れない
            r.draw_transient_text(&text, FontRole::Ui, o, color);
        }
        for (item, text) in [
            (FindItem::Prev, LABEL_PREV),
            (FindItem::Next, LABEL_NEXT),
            (FindItem::Close, LABEL_CLOSE),
        ] {
            button(
                r,
                line_h,
                it[item as usize],
                text,
                theme.chrome_fg,
                false,
                f == Some(item),
                theme,
            );
        }
        if self.mode == FindMode::Replace {
            let ro = self.read_only;
            let focused = f == Some(FindItem::Replace);
            let rect = it[FindItem::Replace as usize];
            if ro {
                // 無効：文字を `line_number` で描く（`fg` だけ差し替えた配色）
                let dim = Theme {
                    fg: theme.line_number,
                    ..*theme
                };
                self.replace
                    .paint(r, shaper, &dim, rect, false, theme.line_number);
            } else {
                self.replace
                    .paint(r, shaper, theme, rect, focused, frame(focused, false));
            }
            let color = if ro {
                theme.line_number
            } else {
                theme.chrome_fg
            };
            for (item, text) in [
                (FindItem::ReplaceOne, LABEL_REPLACE),
                (FindItem::ReplaceAll, LABEL_REPLACE_ALL),
            ] {
                button(
                    r,
                    line_h,
                    it[item as usize],
                    text,
                    color,
                    false,
                    f == Some(item),
                    theme,
                );
            }
        }
    }

    /// 測定用の要約（検索語・置換語は含めない：原則 V）。
    pub fn probe(&self) -> FindProbe {
        let s = &self.state;
        FindProbe {
            open: true,
            replace_mode: self.mode == FindMode::Replace,
            focus: self.focus.map_or("editor", FindItem::probe_name),
            total: s.matches.ranges.len(),
            current: s.current.map_or(0, |i| i + 1),
            truncated: s.matches.truncated,
            pending: s.pending,
            no_match: s.count_label() == CountLabel::NoMatch,
            case_sensitive: s.query.case_sensitive,
            replace_enabled: self.replace_enabled(),
            query_chars: self.query.text().chars().count(),
            replace_chars: self.replace.text().chars().count(),
            bar: self.rects.bar,
            items: self.rects.items,
        }
    }
}

impl FindOutcome {
    /// 入力欄が処理しなかった結果でも、バーにフォーカスがある文字入力は処理済みにする。
    fn or_consumed(mut self) -> Self {
        self.consumed = true;
        self
    }
}

/// ボタン 1 つ（文字は中央。`on`＝`Aa` オン：背景 `chrome_hover`＋枠 `focus_border`、`focused`＝枠 `focus_border`）。
#[allow(clippy::too_many_arguments)] // 描画の都合の引数（呼び出しは paint の中だけ）
fn button(
    r: &mut dyn Renderer,
    line_h: f32,
    rect: RectDip,
    text: &str,
    color: ulide_platform::ui::Color,
    on: bool,
    focused: bool,
    theme: &Theme,
) {
    if on {
        r.fill_rect(rect, theme.chrome_hover);
    }
    if on || focused {
        r.stroke_rect(rect, theme.focus_border, 1.0);
    }
    let w = r.measure_text(text, FontRole::Ui).w;
    let o = PointDip {
        x: rect.x + ((rect.w - w) / 2.0).max(0.0),
        y: rect.y + ((rect.h - line_h) / 2.0).max(0.0),
    };
    r.draw_text(text, FontRole::Ui, o, color);
}

#[cfg(test)]
mod tests {
    use ulide_core::search::{MatchRange, Matches};
    use ulide_platform::fake::{DrawOp, FakeClipboard, RecordingRenderer};
    use ulide_platform::ui::{Color, MonoShaper};

    use super::*;
    use crate::theme::LIGHT;

    const EDITOR: RectDip = RectDip {
        x: 100.0,
        y: 60.0,
        w: 1000.0,
        h: 600.0,
    };
    const VBAR: f32 = 14.0;
    const ENTER: u16 = vk::RETURN;
    const TAB: u16 = vk::TAB;

    fn init(q: &str) -> FindInit<'_> {
        FindInit {
            query: q,
            replace: "rep",
            case_sensitive: false,
        }
    }

    fn bar(mode: FindMode) -> FindBar {
        let mut b = FindBar::open(mode, None, init("foo"), 5);
        b.layout(EDITOR, VBAR);
        b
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

    fn press(b: &mut FindBar, e: KeyEvent) -> FindOutcome {
        b.on_key(&e, &FakeClipboard::default())
    }

    fn only(a: FindAction) -> FindOutcome {
        FindOutcome::act(a, true)
    }

    fn shift(vk: u16) -> KeyEvent {
        KeyEvent {
            shift: true,
            ..key(vk)
        }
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

    fn item_center(b: &FindBar, it: FindItem) -> PointDip {
        center(b.rects().items[it as usize])
    }

    fn click_item(b: &mut FindBar, it: FindItem) -> FindOutcome {
        let p = item_center(b, it);
        b.on_mouse(&click(p), &MonoShaper)
    }

    fn tab_order(b: &mut FindBar, back: bool) -> Vec<FindItem> {
        let mut seen = vec![b.focus.unwrap()];
        for _ in 0..8 {
            press(b, if back { shift(TAB) } else { key(TAB) });
            seen.push(b.focus.unwrap());
            if seen.last() == seen.first() {
                break;
            }
        }
        seen
    }

    fn paint(b: &mut FindBar) -> Vec<DrawOp> {
        let mut r = RecordingRenderer::new();
        b.paint(&mut r, &MonoShaper, &LIGHT);
        r.ops
    }

    fn no_match(b: &mut FindBar) {
        b.state.set_result(Matches::default(), (1, 1), 0);
    }

    // ---- V08・V09（配置） ----

    #[test]
    fn v08_bar_is_420_wide_at_the_scrollbar_left_and_4_below_the_editor_top() {
        let b = bar(FindMode::Find);
        let r = b.rect();
        assert_eq!(r.w, 420.0);
        assert_eq!(r.right(), EDITOR.right() - VBAR);
        assert_eq!(r.y, EDITOR.y + 4.0);
        assert_eq!(r.h, 30.0);
    }

    #[test]
    fn v09_narrow_editor_shrinks_the_bar_by_20() {
        let mut b = FindBar::open(FindMode::Find, None, init(""), 0);
        let e = RectDip { w: 400.0, ..EDITOR };
        assert_eq!(b.layout(e, VBAR).w, 380.0);
        let e = RectDip { w: 440.0, ..EDITOR };
        assert_eq!(b.layout(e, VBAR).w, 420.0, "440 ちょうどは縮めない");
    }

    #[test]
    fn replace_mode_is_two_rows_and_parts_stay_inside_the_bar() {
        let b = bar(FindMode::Replace);
        let r = b.rect();
        assert_eq!(r.h, 60.0);
        for it in FindItem::ALL {
            let p = b.rects().items[it as usize];
            assert!(p.w > 0.0 && p.h > 0.0, "{it:?}");
            assert!(p.x >= r.x && p.right() <= r.right(), "{it:?}");
            assert!(p.y >= r.y && p.bottom() <= r.bottom(), "{it:?}");
        }
        let f = bar(FindMode::Find);
        assert_eq!(f.rects().items[FindItem::Replace as usize].w, 0.0);
        let q = f.rects().items[FindItem::Query as usize];
        assert!(q.w > 100.0, "検索語の欄が潰れない: {}", q.w);
    }

    #[test]
    fn reopen_switches_mode_relayouts_and_refocuses_the_query() {
        let mut b = bar(FindMode::Find);
        b.focus = Some(FindItem::Next);
        b.reopen(FindMode::Replace, 9);
        assert_eq!(
            (b.mode(), b.focus, b.anchor),
            (FindMode::Replace, Some(FindItem::Query), 9)
        );
        assert_eq!(b.rect().h, 60.0);
        b.reopen(FindMode::Find, 9);
        assert_eq!(b.rect().h, 30.0);
        assert_eq!(b.rects().items[FindItem::Replace as usize].w, 0.0);
    }

    #[test]
    fn open_prefers_the_selection_and_selects_all() {
        let b = FindBar::open(FindMode::Find, Some("sel"), init("mem"), 3);
        assert_eq!(b.query_text(), "sel");
        assert_eq!(b.state.query.text, "sel");
        assert_eq!(b.focus, Some(FindItem::Query));
        assert_eq!(b.replace_text(), "rep");
        let b = FindBar::open(FindMode::Find, None, init("mem"), 3);
        assert_eq!(b.query_text(), "mem");
        assert_eq!(
            (b.anchor, b.req, b.debounce, b.read_only),
            (3, 0, false, false)
        );
    }

    // ---- キー（検索モード） ----

    #[test]
    fn k05_enter_f3_and_the_down_button_select_next() {
        let mut b = bar(FindMode::Find);
        assert_eq!(press(&mut b, key(ENTER)), only(FindAction::SelectNext));
        assert_eq!(press(&mut b, key(VK_F3)), only(FindAction::SelectNext));
        b.focus = None;
        assert_eq!(
            press(&mut b, key(VK_F3)),
            only(FindAction::SelectNext),
            "エディタにフォーカスでも F3（K07）"
        );
        let o = click_item(&mut b, FindItem::Next);
        assert_eq!(o, only(FindAction::SelectNext));
    }

    #[test]
    fn k06_shift_enter_and_shift_f3_select_prev() {
        let mut b = bar(FindMode::Find);
        assert_eq!(press(&mut b, shift(ENTER)), only(FindAction::SelectPrev));
        assert_eq!(press(&mut b, shift(VK_F3)), only(FindAction::SelectPrev));
        b.focus = None;
        assert_eq!(press(&mut b, shift(VK_F3)), only(FindAction::SelectPrev));
    }

    #[test]
    fn enter_in_the_editor_focus_is_not_taken_by_the_bar() {
        let mut b = bar(FindMode::Find);
        b.focus = None;
        assert_eq!(press(&mut b, key(ENTER)), FindOutcome::default());
        assert!(!press(&mut b, key(TAB)).consumed);
    }

    #[test]
    fn k09_esc_closes_from_the_bar_and_from_the_editor() {
        let mut b = bar(FindMode::Find);
        let want = FindOutcome::act(FindAction::Close, false);
        assert_eq!(press(&mut b, key(vk::ESCAPE)), want);
        b.focus = None;
        assert_eq!(press(&mut b, key(vk::ESCAPE)), want);
        b.focus = Some(FindItem::Next);
        assert_eq!(press(&mut b, key(vk::ESCAPE)), want);
    }

    #[test]
    fn k11_alt_c_toggles_case_and_searches() {
        let mut b = bar(FindMode::Find);
        let alt_c = KeyEvent {
            alt: true,
            ..key(VK_C)
        };
        assert_eq!(press(&mut b, alt_c), only(FindAction::Search));
        assert!(b.case_sensitive());
        b.focus = None;
        assert_eq!(press(&mut b, alt_c), only(FindAction::Search));
        assert!(!b.case_sensitive());
    }

    #[test]
    fn k15_tab_cycles_the_find_mode_parts_and_wraps() {
        use FindItem::*;
        let mut b = bar(FindMode::Find);
        assert_eq!(
            tab_order(&mut b, false),
            [Query, Case, Prev, Next, Close, Query]
        );
        assert_eq!(
            tab_order(&mut b, true),
            [Query, Close, Next, Prev, Case, Query]
        );
        assert_eq!(press(&mut b, key(TAB)), FindOutcome::done(true));
    }

    #[test]
    fn k16_space_and_enter_activate_the_focused_button() {
        let mut b = bar(FindMode::Find);
        let cases = [
            (FindItem::Case, FindAction::Search),
            (FindItem::Prev, FindAction::SelectPrev),
            (FindItem::Next, FindAction::SelectNext),
            (FindItem::Close, FindAction::Close),
        ];
        for (it, a) in cases {
            for k in [vk::SPACE, ENTER] {
                b.focus = Some(it);
                let o = press(&mut b, key(k));
                assert!(o.consumed, "{it:?}");
                assert_eq!(o.actions, [a], "{it:?}");
            }
        }
        b.focus = Some(FindItem::Next);
        assert!(!press(&mut b, key(vk::LEFT)).consumed);
    }

    #[test]
    fn typing_updates_the_state_and_searches() {
        let mut b = bar(FindMode::Find);
        let o = b.on_char("x");
        assert_eq!(o, only(FindAction::Search));
        assert_eq!(b.query_text(), "x", "全選択を置き換える");
        assert_eq!(b.state.query.text, "x");
        b.on_char("y");
        assert_eq!(b.state.query.text, "xy");
        b.focus = Some(FindItem::Next);
        let o = b.on_char("z");
        assert!(
            o.consumed && o.actions.is_empty(),
            "ボタン上の文字も漏らさない"
        );
        b.focus = None;
        assert!(!b.on_char("z").consumed);
        assert_eq!(b.query_text(), "xy");
    }

    #[test]
    fn editing_keys_edit_the_input_and_search() {
        let mut b = bar(FindMode::Find);
        b.on_char("a");
        b.on_char("b");
        let o = press(&mut b, key(0x08));
        assert_eq!(o, only(FindAction::Search));
        assert_eq!(b.state.query.text, "a");
        let o = press(&mut b, key(vk::LEFT));
        assert_eq!(o, FindOutcome::done(true), "移動だけなら検索しない（K22）");
    }

    #[test]
    fn k17_k18_ctrl_z_undoes_the_input_only_when_it_has_a_step() {
        let mut b = bar(FindMode::Find);
        let z = KeyEvent {
            ctrl: true,
            ..key(0x5A)
        };
        assert!(!press(&mut b, z).consumed, "段なしはエディタへ（K18）");
        b.on_char("a");
        let o = press(&mut b, z);
        assert_eq!(o, only(FindAction::Search));
        assert_eq!(b.state.query.text, "foo", "入力欄を戻す（K17）");
    }

    #[test]
    fn k20_clipboard_keys_work_on_the_input() {
        let mut b = bar(FindMode::Find);
        let clip = FakeClipboard::default();
        let c = KeyEvent {
            ctrl: true,
            ..key(0x43)
        };
        assert!(b.on_key(&c, &clip).consumed);
        assert_eq!(clip.set_calls.borrow().as_slice(), ["foo"]);
        *clip.text.borrow_mut() = Some("bar\r\nbaz".into());
        let v = KeyEvent {
            ctrl: true,
            ..key(0x56)
        };
        let o = b.on_key(&v, &clip);
        assert_eq!(o.actions, [FindAction::Search]);
        assert_eq!(b.state.query.text, "bar");
    }

    #[test]
    fn k21_global_keys_are_not_consumed() {
        let mut b = bar(FindMode::Find);
        let s = KeyEvent {
            ctrl: true,
            ..key(0x53)
        };
        assert!(!press(&mut b, s).consumed);
        let ctab = KeyEvent {
            ctrl: true,
            ..key(TAB)
        };
        assert!(!press(&mut b, ctab).consumed);
        assert!(!press(&mut b, key(vk::F6)).consumed);
        assert!(!press(&mut b, key(vk::MENU)).consumed);
        let ctrl_f = KeyEvent {
            ctrl: true,
            ..key(0x46)
        };
        assert!(!press(&mut b, ctrl_f).consumed);
    }

    #[test]
    fn k23_composing_keys_are_left_alone() {
        let mut b = bar(FindMode::Find);
        for k in [ENTER, vk::ESCAPE, TAB, VK_F3] {
            let e = KeyEvent {
                composing: true,
                ..key(k)
            };
            assert_eq!(press(&mut b, e), FindOutcome::default());
        }
    }

    #[test]
    fn ime_commit_searches_and_composition_only_repaints() {
        use ulide_platform::ui::Composition;
        let mut b = bar(FindMode::Find);
        let c = Composition {
            text: "にほん".into(),
            clauses: vec![],
            cursor: 9,
        };
        assert_eq!(b.on_ime(&ImeEvent::Composition(c)), FindOutcome::done(true));
        assert!(b.is_composing());
        assert_eq!(b.query_text(), "foo");
        let o = b.on_ime(&ImeEvent::Commit("日本".into()));
        assert_eq!(o, only(FindAction::Search));
        assert_eq!(b.state.query.text, "日本");
        assert!(!b.is_composing());
        b.focus = None;
        assert!(!b.on_ime(&ImeEvent::End).consumed);
    }

    // ---- マウス ----

    #[test]
    fn m01_clicking_the_query_focuses_it_and_places_the_caret() {
        let mut b = bar(FindMode::Find);
        b.focus = None;
        let q = b.rects().items[FindItem::Query as usize];
        // MonoShaper は 1 文字 8 DIP、欄の左余白 4 DIP：x = q.x + 4 + 16 は 2 文字目の後ろ
        let o = b.on_mouse(
            &click(PointDip {
                x: q.x + 4.0 + 16.0,
                y: q.y + 5.0,
            }),
            &MonoShaper,
        );
        assert_eq!(o, FindOutcome::done(true));
        assert_eq!(b.focus, Some(FindItem::Query));
        // ensure_shaped 済みの欄のキャレット
        let c = b.ime_caret_rect().unwrap();
        assert_eq!(c.x, q.x + 4.0 + 16.0);
        assert_eq!(b.probe().focus, "query");
    }

    #[test]
    fn m03_buttons_dispatch_their_actions() {
        let mut b = bar(FindMode::Find);
        assert_eq!(
            click_item(&mut b, FindItem::Prev),
            only(FindAction::SelectPrev)
        );
        assert_eq!(
            click_item(&mut b, FindItem::Next),
            only(FindAction::SelectNext)
        );
        assert_eq!(
            click_item(&mut b, FindItem::Close),
            FindOutcome::act(FindAction::Close, true)
        );
        assert_eq!(click_item(&mut b, FindItem::Case), only(FindAction::Search));
        assert!(b.case_sensitive());
        assert_eq!(
            b.focus,
            Some(FindItem::Query),
            "ボタンへはフォーカスを移さない"
        );
    }

    #[test]
    fn clicking_a_button_while_the_editor_has_focus_takes_the_bar_focus() {
        let mut b = bar(FindMode::Find);
        b.focus = None;
        click_item(&mut b, FindItem::Next);
        assert_eq!(b.focus, Some(FindItem::Query));
    }

    #[test]
    fn clicks_outside_the_bar_are_not_consumed_and_inside_are() {
        let mut b = bar(FindMode::Find);
        let out = b.on_mouse(&click(PointDip { x: 110.0, y: 300.0 }), &MonoShaper);
        assert_eq!(out, FindOutcome::default());
        let r = b.rect();
        let gap = PointDip {
            x: r.x + 1.0,
            y: r.y + 1.0,
        };
        assert!(b.on_mouse(&click(gap), &MonoShaper).consumed, "バーの余白");
        let right = MouseEvent {
            button: MouseButton::Right,
            ..click(item_center(&b, FindItem::Next))
        };
        let o = b.on_mouse(&right, &MonoShaper);
        assert!(o.consumed && o.actions.is_empty());
    }

    #[test]
    fn m06_cursor_is_an_ibeam_over_inputs_and_an_arrow_elsewhere() {
        let b = bar(FindMode::Replace);
        assert_eq!(
            b.cursor_at(item_center(&b, FindItem::Query)),
            Some(CursorShape::IBeam)
        );
        assert_eq!(
            b.cursor_at(item_center(&b, FindItem::Replace)),
            Some(CursorShape::IBeam)
        );
        assert_eq!(
            b.cursor_at(item_center(&b, FindItem::Next)),
            Some(CursorShape::Arrow)
        );
        let r = b.rect();
        let pad = PointDip {
            x: r.x + 1.0,
            y: r.y + 1.0,
        };
        assert_eq!(b.cursor_at(pad), Some(CursorShape::Arrow));
        assert_eq!(b.cursor_at(PointDip { x: 5.0, y: 5.0 }), None);
        assert!(b.contains(pad) && !b.contains(PointDip { x: 5.0, y: 5.0 }));
    }

    #[test]
    fn dragging_in_the_input_selects_text() {
        let mut b = bar(FindMode::Find);
        let q = b.rects().items[FindItem::Query as usize];
        let y = q.y + 5.0;
        let at = |kind, x| MouseEvent {
            kind,
            pos: PointDip { x, y },
            ..click(PointDip { x, y })
        };
        b.on_mouse(&at(MouseKind::Down, q.x + 4.0), &MonoShaper);
        let o = b.on_mouse(&at(MouseKind::Move, q.x + 4.0 + 24.0), &MonoShaper);
        assert!(o.consumed && o.repaint_bar);
        b.on_mouse(&at(MouseKind::Up, q.x + 4.0 + 24.0), &MonoShaper);
        let o = b.on_mouse(&at(MouseKind::Move, q.x + 40.0), &MonoShaper);
        assert!(!o.consumed, "離した後の移動は何もしない");
    }

    // ---- 表示 ----

    fn fills(ops: &[DrawOp], c: Color) -> Vec<RectDip> {
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::FillRect { r, c: cc } if *cc == c => Some(*r),
                _ => None,
            })
            .collect()
    }

    fn strokes(ops: &[DrawOp], c: Color) -> Vec<RectDip> {
        ops.iter()
            .filter_map(|o| match o {
                DrawOp::StrokeRect { r, c: cc, .. } if *cc == c => Some(*r),
                _ => None,
            })
            .collect()
    }

    fn text_color(ops: &[DrawOp], s: &str) -> Option<Color> {
        ops.iter().find_map(|o| match o {
            DrawOp::DrawText { s: t, c, .. } if t == s => Some(*c),
            _ => None,
        })
    }

    #[test]
    fn paint_draws_background_border_and_buttons() {
        let mut b = bar(FindMode::Find);
        b.state.set_result(
            Matches {
                ranges: vec![MatchRange { start: 0, end: 3 }],
                truncated: false,
            },
            (1, 1),
            0,
        );
        let ops = paint(&mut b);
        assert_eq!(fills(&ops, LIGHT.chrome_bg), [b.rect()]);
        assert!(strokes(&ops, LIGHT.line_number).contains(&b.rect()));
        for s in [LABEL_CASE, LABEL_PREV, LABEL_NEXT, LABEL_CLOSE] {
            assert_eq!(text_color(&ops, s), Some(LIGHT.chrome_fg), "{s}");
        }
        assert!(
            text_color(&ops, LABEL_REPLACE).is_none(),
            "検索モードに置換は無い"
        );
        let q = b.rects().items[0];
        assert!(
            strokes(&ops, LIGHT.focus_border).contains(&q),
            "フォーカス中の検索語は focus_border の枠"
        );
    }

    #[test]
    fn v11_no_match_draws_the_count_and_the_query_frame_in_error() {
        let mut b = bar(FindMode::Find);
        b.state.set_result(
            Matches {
                ranges: vec![MatchRange { start: 0, end: 3 }],
                truncated: false,
            },
            (1, 1),
            0,
        );
        let ops = paint(&mut b);
        assert_eq!(text_color(&ops, "1/1"), Some(LIGHT.chrome_fg));
        assert!(strokes(&ops, LIGHT.error).is_empty());
        no_match(&mut b);
        let ops = paint(&mut b);
        assert_eq!(
            text_color(&ops, crate::messages::I004_NO_MATCH),
            Some(LIGHT.error)
        );
        assert_eq!(strokes(&ops, LIGHT.error), [b.rects().items[0]]);
        assert!(b.probe().no_match);
    }

    #[test]
    fn count_is_drawn_without_caching_its_layout() {
        // 件数は検索のたびに変わる。キャッシュに入れると値ごとに UI のキャッシュが増える
        let mut b = bar(FindMode::Find);
        b.state.set_result(
            Matches {
                ranges: vec![MatchRange { start: 0, end: 3 }],
                truncated: false,
            },
            (1, 1),
            0,
        );
        let mut r = RecordingRenderer::new();
        b.paint(&mut r, &MonoShaper, &LIGHT);
        assert_eq!(r.transient, ["1/1"]);
    }

    #[test]
    fn empty_query_draws_no_count() {
        let mut b = FindBar::open(FindMode::Find, None, init(""), 0);
        b.layout(EDITOR, VBAR);
        let ops = paint(&mut b);
        assert!(
            !ops.iter()
                .any(|o| matches!(o, DrawOp::DrawText { s, .. } if s.contains('/'))),
        );
        assert!(b.highlights().is_none());
        assert_eq!(b.probe().total, 0);
    }

    #[test]
    fn v12_case_on_has_hover_background_and_focus_border() {
        let mut b = bar(FindMode::Find);
        let case = b.rects().items[FindItem::Case as usize];
        let ops = paint(&mut b);
        assert!(fills(&ops, LIGHT.chrome_hover).is_empty());
        assert!(!strokes(&ops, LIGHT.focus_border).contains(&case));
        press(
            &mut b,
            KeyEvent {
                alt: true,
                ..key(VK_C)
            },
        );
        let ops = paint(&mut b);
        assert_eq!(fills(&ops, LIGHT.chrome_hover), [case]);
        assert!(strokes(&ops, LIGHT.focus_border).contains(&case));
        assert!(b.probe().case_sensitive);
    }

    #[test]
    fn focused_button_gets_a_focus_border() {
        let mut b = bar(FindMode::Find);
        b.focus = Some(FindItem::Next);
        let next = b.rects().items[FindItem::Next as usize];
        let ops = paint(&mut b);
        assert!(strokes(&ops, LIGHT.focus_border).contains(&next));
        assert!(fills(&ops, LIGHT.chrome_hover).is_empty(), "枠だけ");
    }

    #[test]
    fn highlights_follow_the_matches() {
        let mut b = bar(FindMode::Find);
        b.state.set_result(
            Matches {
                ranges: vec![
                    MatchRange { start: 0, end: 3 },
                    MatchRange { start: 4, end: 7 },
                ],
                truncated: false,
            },
            (1, 1),
            4,
        );
        let h = b.highlights().unwrap();
        assert_eq!((h.ranges.len(), h.current), (2, Some(1)));
        let p = b.probe();
        assert_eq!(
            (p.total, p.current, p.no_match, p.pending),
            (2, 2, false, false)
        );
    }

    // ---- 置換モード（T023） ----

    #[test]
    fn k15_replace_mode_tab_order_includes_row_two() {
        use FindItem::*;
        let mut b = bar(FindMode::Replace);
        assert_eq!(
            tab_order(&mut b, false),
            [
                Query, Case, Prev, Next, Close, Replace, ReplaceOne, ReplaceAll, Query
            ]
        );
        assert_eq!(
            tab_order(&mut b, true),
            [
                Query, ReplaceAll, ReplaceOne, Replace, Close, Next, Prev, Case, Query
            ]
        );
    }

    #[test]
    fn k12_enter_in_the_replace_input_replaces_one() {
        let mut b = bar(FindMode::Replace);
        b.focus = Some(FindItem::Replace);
        assert_eq!(press(&mut b, key(ENTER)), only(FindAction::ReplaceOne));
        let o = press(&mut b, shift(ENTER));
        assert!(o.consumed && o.actions.is_empty());
    }

    #[test]
    fn k13_ctrl_alt_enter_replaces_all_from_the_bar() {
        let mut b = bar(FindMode::Replace);
        let e = KeyEvent {
            ctrl: true,
            alt: true,
            ..key(ENTER)
        };
        for f in [FindItem::Replace, FindItem::Query, FindItem::Next] {
            b.focus = Some(f);
            assert_eq!(press(&mut b, e), only(FindAction::ReplaceAll), "{f:?}");
        }
        b.focus = None;
        assert_eq!(
            press(&mut b, e),
            FindOutcome::default(),
            "エディタでは効かない"
        );
        let mut f = bar(FindMode::Find);
        let o = press(&mut f, e);
        assert!(o.consumed && o.actions.is_empty(), "検索モードに置換は無い");
    }

    #[test]
    fn k16_space_and_enter_on_the_replace_buttons() {
        let mut b = bar(FindMode::Replace);
        for (it, a) in [
            (FindItem::ReplaceOne, FindAction::ReplaceOne),
            (FindItem::ReplaceAll, FindAction::ReplaceAll),
        ] {
            for k in [vk::SPACE, ENTER] {
                b.focus = Some(it);
                assert_eq!(press(&mut b, key(k)).actions, [a], "{it:?}");
            }
        }
    }

    #[test]
    fn replace_input_edits_do_not_search() {
        let mut b = bar(FindMode::Replace);
        b.focus = Some(FindItem::Replace);
        let o = b.on_char("x");
        assert_eq!(o, FindOutcome::done(true));
        assert_eq!(b.replace_text(), "repx");
        assert_eq!(b.state.query.text, "foo");
    }

    #[test]
    fn m04_replace_buttons_dispatch_their_actions() {
        let mut b = bar(FindMode::Replace);
        assert_eq!(
            click_item(&mut b, FindItem::ReplaceOne),
            only(FindAction::ReplaceOne)
        );
        assert_eq!(
            click_item(&mut b, FindItem::ReplaceAll),
            only(FindAction::ReplaceAll)
        );
        let o = click_item(&mut b, FindItem::Replace);
        assert_eq!(
            (o, b.focus),
            (FindOutcome::done(true), Some(FindItem::Replace))
        );
    }

    #[test]
    fn paint_replace_row_in_chrome_fg() {
        let mut b = bar(FindMode::Replace);
        let ops = paint(&mut b);
        for s in [LABEL_REPLACE, LABEL_REPLACE_ALL] {
            assert_eq!(text_color(&ops, s), Some(LIGHT.chrome_fg), "{s}");
        }
        assert!(b.probe().replace_enabled && b.probe().replace_mode);
    }

    #[test]
    fn clear_history_drops_both_input_undo_steps() {
        let mut b = bar(FindMode::Replace);
        b.on_char("a");
        b.clear_history();
        let z = KeyEvent {
            ctrl: true,
            ..key(0x5A)
        };
        assert!(!press(&mut b, z).consumed);
    }

    // ---- 読み取り専用（T026・T027） ----

    #[test]
    fn v10_read_only_draws_the_replace_parts_in_line_number() {
        let mut b = bar(FindMode::Replace);
        b.set_read_only(true);
        let ops = paint(&mut b);
        for s in [LABEL_REPLACE, LABEL_REPLACE_ALL] {
            assert_eq!(text_color(&ops, s), Some(LIGHT.line_number), "{s}");
        }
        let shaped = ops.iter().find_map(|o| match o {
            DrawOp::DrawShaped { text, c, .. } if text == "rep" => Some(*c),
            _ => None,
        });
        assert_eq!(shaped, Some(LIGHT.line_number), "置換語の欄の文字");
        assert_eq!(text_color(&ops, LABEL_NEXT), Some(LIGHT.chrome_fg));
        let p = b.probe();
        assert!(p.replace_mode && !p.replace_enabled);
    }

    #[test]
    fn m05_disabled_buttons_do_nothing() {
        let mut b = bar(FindMode::Replace);
        b.set_read_only(true);
        for it in [FindItem::ReplaceOne, FindItem::ReplaceAll] {
            let o = click_item(&mut b, it);
            assert!(
                o.consumed && o.actions.is_empty() && !o.repaint_bar,
                "{it:?}"
            );
        }
        let o = click_item(&mut b, FindItem::Replace);
        assert_eq!(
            b.focus,
            Some(FindItem::Query),
            "置換語の欄へフォーカスしない"
        );
        assert!(o.consumed && o.actions.is_empty());
        assert_eq!(
            b.cursor_at(item_center(&b, FindItem::Replace)),
            Some(CursorShape::Arrow)
        );
    }

    #[test]
    fn k14_read_only_enter_and_ctrl_alt_enter_do_nothing() {
        let mut b = bar(FindMode::Replace);
        b.focus = Some(FindItem::Replace);
        b.read_only = true; // タブの切り替えで読み取り専用になった直後のようにフォーカスを残したまま
        for e in [
            key(ENTER),
            KeyEvent {
                ctrl: true,
                alt: true,
                ..key(ENTER)
            },
        ] {
            let o = press(&mut b, e);
            assert!(o.consumed && o.actions.is_empty());
        }
        assert!(b.on_char("x").actions.is_empty());
        assert_eq!(b.replace_text(), "rep", "編集もしない");
        b.focus = Some(FindItem::ReplaceAll);
        assert!(press(&mut b, key(vk::SPACE)).actions.is_empty());
    }

    #[test]
    fn read_only_parts_are_skipped_in_tab_order() {
        use FindItem::*;
        let mut b = bar(FindMode::Replace);
        b.set_read_only(true);
        assert_eq!(
            tab_order(&mut b, false),
            [Query, Case, Prev, Next, Close, Query]
        );
        assert_eq!(
            tab_order(&mut b, true),
            [Query, Close, Next, Prev, Case, Query]
        );
    }

    #[test]
    fn set_read_only_moves_focus_off_the_replace_row() {
        let mut b = bar(FindMode::Replace);
        b.focus = Some(FindItem::ReplaceOne);
        b.set_read_only(true);
        assert_eq!(b.focus, Some(FindItem::Query));
        b.focus = Some(FindItem::Next);
        b.set_read_only(false);
        assert_eq!(b.focus, Some(FindItem::Next));
    }

    // ---- probe ----

    #[test]
    fn probe_reports_focus_counts_and_rects_without_text() {
        let mut b = bar(FindMode::Replace);
        let p = b.probe();
        assert_eq!(
            (
                p.open,
                p.replace_mode,
                p.focus,
                p.query_chars,
                p.replace_chars
            ),
            (true, true, "query", 3, 3)
        );
        assert_eq!((p.bar, p.items), (b.rect(), b.rects().items));
        let names: Vec<_> = FindItem::ALL
            .into_iter()
            .map(|i| {
                b.focus = Some(i);
                b.probe().focus
            })
            .collect();
        assert_eq!(
            names,
            [
                "query",
                "case",
                "prev",
                "next",
                "close",
                "replace",
                "replace_one",
                "replace_all"
            ]
        );
        b.blur();
        assert_eq!(b.probe().focus, "editor");
    }

    #[test]
    fn ime_rects_follow_the_focused_input() {
        let mut b = bar(FindMode::Replace);
        assert!(b.ime_char_rect(0).is_none(), "整形前は答えない");
        paint(&mut b);
        let q = b.rects().items[FindItem::Query as usize];
        assert_eq!(b.input_rect(), Some(q));
        let r = b.ime_char_rect(3).unwrap();
        assert_eq!(r.x, q.x + 4.0 + 24.0);
        b.focus = Some(FindItem::Replace);
        assert_eq!(
            b.input_rect(),
            Some(b.rects().items[FindItem::Replace as usize])
        );
        b.focus = Some(FindItem::Next);
        assert_eq!((b.input_rect(), b.ime_caret_rect()), (None, None));
    }
}
