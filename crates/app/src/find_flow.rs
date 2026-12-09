//! 検索・置換の流れ（M-002 の部分集合：research R-03〜R-06、R-11、contracts/ui-findbar.md §1・§3）。
//!
//! バー（`ulide_ui::overlays::find_bar::FindBar`）は表示と入力だけを持ち、検索・置換・選択の移動は
//! `FindAction` として返す。ここがそれを実行する。置換も選択の移動も、必ず controller の `edit()` を通す
//! （未保存の印・`Tabs::on_edited`・構文ハイライト・行のキャッシュの後処理を共有するため：R-04）。
//!
//! - バーは Ctrl+F／Ctrl+H で作り、閉じたら捨てる（`AppState.find`。起動時には何も作らない：原則 III）。
//! - 検索語・置換語・区別はセッションの間だけ `FindMemory` に持つ。ディスク・ログ・probe には出さない（原則 V）。
//! - 1,000,000 バイト以下は UI スレッドで同期に探す。それを超える内容は 150 ms のデバウンスの後に既存のワーカー
//!   （`Lane::Scan`）で探し、依頼番号と `(TabId, revision)` の両方が合う結果だけを反映する（R-03、NFR-009）。

use std::ops::Range;

use ulide_core::search::{
    DEBOUNCE, MATCH_LIMIT, Matches, QUERY_MAX_CHARS, ReplaceStep, SYNC_SEARCH_LIMIT, find_all,
};
use ulide_core::tabs::Tabs;
use ulide_core::{EditCmd, EditorState};
use ulide_platform::ui::{KeyEvent, MouseEvent, MouseKind, Window};
use ulide_ui::messages::{self, NOTICE_I008};
use ulide_ui::overlays::FIND_TIMER;
use ulide_ui::overlays::find_bar::{FindAction, FindBar, FindInit, FindMode, FindOutcome};
use ulide_ui::{Area, NOTICE_MS, Notice};

use crate::controller::{AppHandler, AppState};
use crate::workers::{Job, Lane};

/// 前回の検索語・置換語・大文字小文字の区別（セッション中だけ：A-005）。バーを閉じても残る。
/// 起動時は空の `String` 2 つだけ（原則 III）。
#[derive(Debug, Default)]
pub struct FindMemory {
    pub query: String,
    pub replace: String,
    pub case_sensitive: bool,
}

/// ワーカーでの検索の依頼の状態（1 MB 超の内容だけ：R-03）。起動時はゼロだけ（原則 III）。
#[derive(Debug, Default)]
pub struct FindJob {
    /// 最後に振った通し番号（[`FIND_REQ_BASE`] からの差）。
    seq: u64,
    /// 結果を反映するときの基準の位置（`set_result` の `at`：A-006）。
    at: usize,
    /// 結果を反映したら現在の一致を選択するか（検索語・区別の変更による検索だけ：FR-010a）。
    move_selection: bool,
    /// 予約中（デバウンス中・ワーカーで実行中）の検索が対象にした `(TabId, revision)`。同じ内容への
    /// `sync` で予約をやり直さない（通知のたびにタイマーを張り直さない）。
    key: Option<(u32, u64)>,
}

/// 検索の依頼番号の始まり。ファイルの読み込み等の `req`（`FileFlow` が 1 から振る）と取り消しの表
/// （`Workers::cancels`）で重ならないように、別の域から振る。
const FIND_REQ_BASE: u64 = 1 << 62;

/// 選択範囲から検索語の初期値を作る（空でなく 1 行以内のときだけ。1,000 文字まで：FR-002）。
/// 巨大な選択でも本文を丸ごとは取り出さない（先頭の数 KB だけ）。
fn selection_prefill(ed: &EditorState) -> Option<String> {
    let r = ed.sel.range();
    if r.is_empty() || ed.buffer.line_of(r.start) != ed.buffer.line_of(r.end) {
        return None;
    }
    // 1 文字は最大 4 バイト。書記素の境界へ丸めて文字の途中で切らない
    let end = if r.len() > QUERY_MAX_CHARS * 4 {
        ed.buffer.grapheme_floor(r.start + QUERY_MAX_CHARS * 4)
    } else {
        r.end
    };
    let s = ed.buffer.text_range(r.start..end);
    if s.is_empty() || s.contains(['\n', '\r']) {
        return None;
    }
    Some(s.chars().take(QUERY_MAX_CHARS).collect())
}

/// バーを返す。アクティブなタブの読み取り専用の状態を毎回写す（FR-016、FR-019、BRL-012 の 5）。
fn bar_of<'a>(find: &'a mut Option<FindBar>, tabs: &Tabs) -> Option<&'a mut FindBar> {
    let bar = find.as_mut()?;
    bar.set_read_only(tabs.active().is_some_and(|t| t.editor.read_only));
    Some(bar)
}

/// バーを配置し直す（エディタの表示領域の右上。リサイズ・分割線のドラッグ・開いたときに呼ぶ）。
pub(crate) fn layout_bar(st: &mut AppState) {
    if let Some(bar) = st.find.as_mut() {
        bar.layout(st.view.rect(), st.view.vbar_rect().w);
    }
}

/// エディタの表示領域（バー・一致の強調を含む）を無効化する。
fn invalidate_view(st: &AppState, win: &dyn Window) {
    win.invalidate(Some(st.view.rect()));
}

/// バーの矩形だけを無効化する。
fn invalidate_bar(st: &AppState, win: &dyn Window) {
    if let Some(bar) = st.find.as_ref() {
        win.invalidate(Some(bar.rect()));
    }
}

/// 検索の予約（デバウンスのタイマー・ワーカーの依頼）を取り消す。
fn drop_pending_search(st: &mut AppState, win: &dyn Window) {
    let Some(bar) = st.find.as_mut() else {
        return;
    };
    if bar.debounce {
        win.kill_timer(FIND_TIMER);
        bar.debounce = false;
    }
    if bar.req != 0 {
        if let Some(w) = st.workers.as_mut() {
            w.cancel(bar.req);
        }
        bar.req = 0;
    }
}

// ---- 開く・閉じる ------------------------------------------------------------------------------

/// Ctrl+F（`Find`）／Ctrl+H（`Replace`）。タブが無ければ何もしない（K24、FR-020）。
///
/// 開いていなければ作る：検索語の初期値は「選択が空でなく 1 行以内ならその文字列、そうでなければ前回の検索語」
/// （F05・F06）。基準の位置は選択の先頭（カーソルだけなら、そのカーソル。A-006）。既に開いていれば
/// モードを合わせて検索語へフォーカス・全選択・基準を取り直す（K03・K04、A-004）。最初の検索は、
/// 最初の描画の前に済ませる（検索語が空でなければ。件数欄が一瞬「一致なし」にならないように）。
pub(crate) fn open(h: &mut AppHandler, win: &dyn Window, mode: FindMode) {
    let st = &mut h.state;
    let Some(tab) = st.tabs.active() else {
        return;
    };
    let at = tab.editor.sel.range().start;
    // フォーカスはエディタ領域の副フォーカスなので、ほかの領域にあれば移す（R-07、A-016）
    if st.shell.focus() != Area::Editor {
        st.shell.set_focus(Area::Editor);
        win.invalidate(None);
    }
    let fresh = st.find.is_none();
    match st.find.as_mut() {
        Some(bar) => bar.reopen(mode, at),
        None => {
            let prefill = selection_prefill(&tab.editor);
            let m = &st.find_memory;
            let init = FindInit {
                query: &m.query,
                replace: &m.replace,
                case_sensitive: m.case_sensitive,
            };
            st.find = Some(FindBar::open(mode, prefill.as_deref(), init, at));
        }
    }
    if st.view.is_composing() {
        win.ime().complete(); // エディタの変換中の文字列は確定させてから入力欄へ
    }
    bar_of(&mut st.find, &st.tabs);
    layout_bar(st);
    invalidate_view(st, win);
    let has_query = st
        .find
        .as_ref()
        .is_some_and(|b| !b.state.query.text.is_empty());
    if fresh && has_query {
        search_at(h, win, at, true);
    }
}

/// バーを閉じる：前回の値を `find_memory` へ書き戻し → `find = None` → エディタの表示領域とバーの矩形を
/// 無効化 → デバウンスのタイマー・ワーカーの依頼を取り消す。選択はそのまま（K09、FR-004）。
pub(crate) fn close(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    drop_pending_search(st, win);
    let Some(bar) = st.find.take() else {
        return;
    };
    st.find_memory.query.clear();
    st.find_memory.query.push_str(bar.query_text());
    st.find_memory.replace.clear();
    st.find_memory.replace.push_str(bar.replace_text());
    st.find_memory.case_sensitive = bar.case_sensitive();
    win.invalidate(Some(bar.rect()));
    invalidate_view(st, win);
}

// ---- 検索 --------------------------------------------------------------------------------------

/// 検索語・区別が変わったときの検索（基準＝バーの `anchor`。A-006）。`move_selection` は現在の一致を選択する。
pub(crate) fn search_now(h: &mut AppHandler, win: &dyn Window, move_selection: bool) {
    let Some(at) = h.state.find.as_ref().map(|b| b.anchor) else {
        return;
    };
    search_at(h, win, at, move_selection);
}

/// アクティブなタブ全体から探し直し、現在の一致を「`at` 以降の最初（無ければ先頭）」にする（R-03）。
/// 1,000,000 バイト以下は UI スレッドで同期に。それを超えるときは探さず `defer_to_worker`。
fn search_at(h: &mut AppHandler, win: &dyn Window, at: usize, move_selection: bool) {
    let st = &mut h.state;
    let (Some(bar), Some(tab)) = (bar_of(&mut st.find, &st.tabs), st.tabs.active()) else {
        return;
    };
    let buf = &tab.editor.buffer;
    if buf.len() > SYNC_SEARCH_LIMIT && !bar.state.query.text.is_empty() {
        defer_to_worker(st, win, at, move_selection);
        return;
    }
    let key = (tab.id.0, buf.revision());
    // 空の検索語は空の結果（件数欄・強調なし）。`find_all` が空の `Matches` を返す
    let m = find_all(buf.chunks(), &bar.state.query, Some(MATCH_LIMIT), None).unwrap_or_default();
    bar.state.set_result(m, key, at);
    let sel = if move_selection {
        bar.state.current_range()
    } else {
        None
    };
    drop_pending_search(st, win);
    invalidate_view(st, win);
    if let Some(r) = sel {
        select(h, win, r);
    }
}

/// 1,000,000 バイトを超える内容は UI スレッドで探さない（NFR-009、F07・F08）。件数欄を「検索中…」にし
/// （強調は前の結果のまま）、`FIND_TIMER` を 150 ms で張り直す。満了で [`on_timer`] がワーカーへ出す。
/// 実行中の依頼があれば取り消す（条件・内容が変わったので、その結果は使わない）。
/// 張り直しの間に選択の移動を求める検索があれば、それを覚えておく（検索語の入力の後の編集で失わない）。
fn defer_to_worker(st: &mut AppState, win: &dyn Window, at: usize, move_selection: bool) {
    let (Some(bar), Some(tab)) = (st.find.as_mut(), st.tabs.active()) else {
        return;
    };
    let job = &mut st.find_job;
    let already = bar.debounce || bar.req != 0;
    job.move_selection = move_selection || (already && job.move_selection);
    job.at = at;
    job.key = Some((tab.id.0, tab.editor.buffer.revision()));
    // 実行中の依頼は古い条件・古い内容の検索なので、今ここで取り消す（結果が届いても `req` が合わず捨てる）
    if bar.req != 0 {
        if let Some(w) = st.workers.as_mut() {
            w.cancel(bar.req);
        }
        bar.req = 0;
    }
    bar.state.pending = true;
    bar.debounce = true;
    win.set_timer(FIND_TIMER, DEBOUNCE.as_millis() as u32); // 同じ id は張り直し
    invalidate_bar(st, win);
}

/// `FIND_TIMER` の満了（F09）：一度だけのタイマーを止め、ワーカーへ検索を出す。
pub(crate) fn on_timer(h: &mut AppHandler, win: &dyn Window) {
    win.kill_timer(FIND_TIMER);
    let st = &mut h.state;
    if let Some(bar) = st.find.as_mut() {
        bar.debounce = false;
    }
    submit_find(st, win);
}

/// アクティブなタブの今の内容の写し（`BufferSnapshot`：rope の参照を増やすだけ）を `Lane::Scan` へ出す。
/// 前の依頼は取り消す（F09）。ワーカーは最初の依頼で作る。
fn submit_find(st: &mut AppState, win: &dyn Window) {
    let (tab_id, snapshot, query, prev_req) = {
        let (Some(bar), Some(tab)) = (st.find.as_mut(), st.tabs.active()) else {
            return;
        };
        if bar.state.query.text.is_empty() {
            bar.state.pending = false;
            return;
        }
        (
            tab.id.0,
            tab.editor.buffer.snapshot(),
            bar.state.query.clone(),
            bar.req,
        )
    };
    st.find_job.seq += 1;
    let req = FIND_REQ_BASE + st.find_job.seq;
    if let Some(bar) = st.find.as_mut() {
        bar.req = req;
        bar.state.pending = true;
    }
    let workers = st.ensure_workers(win);
    if prev_req != 0 {
        workers.cancel(prev_req);
    }
    workers.submit(
        Lane::Scan,
        Job::Find {
            req,
            tab: tab_id,
            snapshot,
            query,
            limit: MATCH_LIMIT,
        },
    );
}

/// ワーカーの結果（F10・F11）。最新の依頼で、アクティブなタブの今の `(TabId, revision)` で探した結果だけを
/// 反映する。古い依頼・違うタブ・違う版・取り消し（`None`）は捨てる（状態は変えない）。
pub(crate) fn on_found(
    h: &mut AppHandler,
    win: &dyn Window,
    req: u64,
    tab: u32,
    revision: u64,
    result: Option<Matches>,
) {
    let st = &mut h.state;
    let (Some(bar), Some(active)) = (st.find.as_mut(), st.tabs.active()) else {
        return;
    };
    if req == 0 || bar.req != req {
        return;
    }
    bar.req = 0;
    let key = (active.id.0, active.editor.buffer.revision());
    let Some(m) = result.filter(|_| key == (tab, revision)) else {
        // 取り消し・失敗・古い版。古い版なら、その後の編集の `sync` が探し直しを予約している
        if !bar.debounce {
            bar.state.pending = false;
            invalidate_bar(st, win);
        }
        return;
    };
    let at = st.find_job.at;
    bar.state.set_result(m, key, at);
    let sel = if std::mem::take(&mut st.find_job.move_selection) {
        bar.state.current_range()
    } else {
        None
    };
    invalidate_view(st, win);
    if let Some(r) = sel {
        select(h, win, r);
    }
}

/// 検索し直しの契機（R-11）。`edit()` の後・タブの切り替え・ワーカーの通知の後に呼ぶ。バーが開いていて検索語が
/// 空でなく、アクティブなタブの `(TabId, revision)` が一致の鍵と違えば探し直す。選択・スクロールは動かさない
/// （FR-010a）。タブが無くなったらバーを閉じる（F15、FR-020）。読み取り専用の状態も写す（F14、FR-019）。
/// 変わっていなければ O(1) で何もしない（アイドル時 0：F22）。
pub(crate) fn sync(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    if st.find.is_none() {
        return;
    }
    let Some(tab) = st.tabs.active() else {
        close(h, win);
        return;
    };
    let key = (tab.id.0, tab.editor.buffer.revision());
    let at = tab.editor.sel.range().start;
    let was_ro = st.find.as_ref().is_some_and(|b| b.read_only);
    let Some(bar) = bar_of(&mut st.find, &st.tabs) else {
        return;
    };
    let ro_changed = bar.read_only != was_ro;
    let reserved = bar.state.pending && st.find_job.key == Some(key);
    let stale = !bar.state.query.text.is_empty() && bar.state.key != Some(key) && !reserved;
    if ro_changed {
        invalidate_bar(st, win);
    }
    if stale {
        search_at(h, win, at, false);
    }
}

// ---- 動作の実行 --------------------------------------------------------------------------------

/// バーの結果（動作・再描画）を実行する。バーが処理したか（`consumed`）を返す。
fn finish(h: &mut AppHandler, win: &dyn Window, out: FindOutcome) -> bool {
    if !out.actions.is_empty() {
        run(h, win, &out.actions);
    }
    if out.repaint_bar {
        invalidate_bar(&h.state, win);
    }
    out.consumed
}

/// `FindAction` を順に実行する（K05〜K07・K09・K11〜K13、M03・M04）。
pub(crate) fn run(h: &mut AppHandler, win: &dyn Window, actions: &[FindAction]) {
    for a in actions {
        match a {
            FindAction::Search => search_now(h, win, true),
            FindAction::SelectNext => select_step(h, win, true),
            FindAction::SelectPrev => select_step(h, win, false),
            FindAction::ReplaceOne => replace_one(h, win),
            FindAction::ReplaceAll => replace_all(h, win),
            FindAction::Close => close(h, win),
            FindAction::FocusEditor => blur(h, win),
        }
        if h.state.find.is_none() {
            break; // 閉じたら残りの動作は無い
        }
    }
}

/// バーのフォーカスを外す（バーは開いたまま：FR-003）。キャレットの表示が変わるのでエディタの領域を無効化する。
fn blur(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    if let Some(bar) = st.find.as_mut()
        && bar.focus.is_some()
    {
        bar.blur();
        invalidate_view(st, win);
    }
}

/// `r` を選択する（`EditCmd::Select`：内容は変えない。カーソルが見えるようにスクロールする）。
fn select(h: &mut AppHandler, win: &dyn Window, r: Range<usize>) {
    h.edit(
        EditCmd::Select {
            anchor: r.start,
            head: r.end,
        },
        win,
    );
}

/// 次へ（`forward`）／前へ。一致が無い・結果が古い（検索中）ときは何もしない。
fn select_step(h: &mut AppHandler, win: &dyn Window, forward: bool) {
    let st = &mut h.state;
    let (Some(bar), Some(tab)) = (bar_of(&mut st.find, &st.tabs), st.tabs.active()) else {
        return;
    };
    if bar.state.key != Some((tab.id.0, tab.editor.buffer.revision())) {
        return;
    }
    let r = if forward {
        bar.state.next()
    } else {
        bar.state.prev()
    };
    invalidate_view(st, win);
    if let Some(r) = r {
        select(h, win, r);
    }
}

// ---- 置換 --------------------------------------------------------------------------------------

/// 1 件置換（FR-012、R-06、A-009）：選択が現在の一致なら置換して次の一致を選ぶ、違えばその一致を選ぶだけ。
/// 読み取り専用・検索モード・一致なしは何もしない（F21：I-006 も出さない。部品が無効の表示で分かる）。
pub(crate) fn replace_one(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    let (Some(bar), Some(tab)) = (bar_of(&mut st.find, &st.tabs), st.tabs.active()) else {
        return;
    };
    // 結果が古い（検索中）ときの一致は、今の内容の範囲ではない
    if !bar.replace_enabled() || bar.state.key != Some((tab.id.0, tab.editor.buffer.revision())) {
        return;
    }
    match bar.state.plan_replace_one(tab.editor.sel.range()) {
        ReplaceStep::Nothing => {}
        ReplaceStep::SelectOnly(r) => {
            let start = r.start as u32;
            bar.state.current = bar
                .state
                .matches
                .ranges
                .binary_search_by_key(&start, |m| m.start)
                .ok();
            invalidate_view(st, win);
            select(h, win, r);
        }
        ReplaceStep::Replace(r) => {
            let text = bar.replace_text().to_owned();
            let new_len = text.len();
            h.edit(
                EditCmd::ReplaceRanges {
                    ranges: vec![r.clone()],
                    text,
                },
                win,
            );
            after_replace_one(h, win, r, new_len);
        }
    }
}

/// 1 件置換の後：次の一致を選ぶ（置換後の直後から。無ければ先頭へ折り返す）。残っていなければ、置換が置いた
/// 直後のカーソルのまま（件数欄は I-004：A-009）。
fn after_replace_one(h: &mut AppHandler, win: &dyn Window, replaced: Range<usize>, new_len: usize) {
    let st = &mut h.state;
    let (Some(bar), Some(tab)) = (bar_of(&mut st.find, &st.tabs), st.tabs.active()) else {
        return;
    };
    let key = (tab.id.0, tab.editor.buffer.revision());
    bar.clear_history(); // 置換の後は入力欄の取り消しの段を消す（A-010）
    let deferred = bar.state.key != Some(key);
    if deferred {
        // 1 MB 超：`edit()` の後の `sync` は探さず「検索中」にした。手元の一覧をずらして次を選ぶ
        // （R-06、A-018）。ずらした一覧は今の内容に合っている（置換でできた新しい一致は含まない）。
        // 件数はデバウンスなしのワーカーの再検索で直す（選択は動かさない）
        bar.state.shift_after_replace(replaced.clone(), new_len);
        bar.state.key = Some(key);
        bar.state.pending = true;
        if bar.debounce {
            win.kill_timer(FIND_TIMER);
            bar.debounce = false;
        }
    }
    let next = bar.state.current_range();
    if deferred {
        st.find_job.at = next.as_ref().map_or(replaced.start + new_len, |r| r.start);
        st.find_job.move_selection = false;
        submit_find(st, win);
    }
    invalidate_view(st, win);
    if let Some(r) = next {
        select(h, win, r);
    }
}

/// すべて置換（FR-013、A-003、A-017）：全体から一致をすべて求め（UI スレッドで。利用者が完了を待つ
/// 明示的な一括操作：M-19）、1 つの Undo の操作で置換し、I-008 を出す。一致が 0 件なら内容も Undo も変えず
/// 「0 件を置換しました。」を出す。
pub(crate) fn replace_all(h: &mut AppHandler, win: &dyn Window) {
    let st = &mut h.state;
    let (Some(bar), Some(tab)) = (bar_of(&mut st.find, &st.tabs), st.tabs.active()) else {
        return;
    };
    if !bar.replace_enabled() || bar.state.query.text.is_empty() {
        return;
    }
    let text = bar.replace_text().to_owned();
    let found =
        find_all(tab.editor.buffer.chunks(), &bar.state.query, None, None).unwrap_or_default();
    let n = found.ranges.len();
    if n > 0 {
        let ranges = found.ranges.iter().map(|m| m.range()).collect();
        h.edit(EditCmd::ReplaceRanges { ranges, text }, win);
    }
    let st = &mut h.state;
    if let Some(bar) = st.find.as_mut() {
        bar.clear_history(); // A-010
    }
    let notice = Notice {
        warning: false,
        id: NOTICE_I008,
        text: messages::i008_replaced(n),
    };
    st.shell.show_notice_timed(win, notice, NOTICE_MS);
    // 再検索は `edit()` の後の `sync` が済ませている（0 件のときは内容が同じなので不要）
}

// ---- 入力の振り分け（controller から。R-07） ----------------------------------------------------

/// キー押下。バーが開いていてエディタ領域にいるとき、`Shell` より先にバーへ渡す。バーが処理したら true。
/// 変換中のキーは渡さない（K23）。処理しなかったキーは従来の経路（`Shell` → エディタ：K21 など）。
pub(crate) fn on_key(h: &mut AppHandler, win: &dyn Window, e: &KeyEvent) -> bool {
    let st = &mut h.state;
    if e.composing || st.shell.focus() != Area::Editor {
        return false;
    }
    let Some(bar) = bar_of(&mut st.find, &st.tabs) else {
        return false;
    };
    let out = bar.on_key(e, win.clipboard());
    finish(h, win, out)
}

/// WM_CHAR。バーに（入力欄に）フォーカスがあれば入力欄へ。変わったら検索語なら `Search`（バーが返す）。
pub(crate) fn on_char(h: &mut AppHandler, win: &dyn Window, text: &str) -> bool {
    let st = &mut h.state;
    if st.shell.focus() != Area::Editor {
        return false;
    }
    let Some(bar) = bar_of(&mut st.find, &st.tabs) else {
        return false;
    };
    let out = bar.on_char(text);
    finish(h, win, out)
}

/// IME の通知。バーにフォーカスがあれば入力欄へ（確定は `Search`）。エディタが変換中ならエディタへ（確定がバーへ
/// 流れ込まないように）。
pub(crate) fn on_ime(
    h: &mut AppHandler,
    win: &dyn Window,
    ev: &ulide_platform::ui::ImeEvent,
) -> bool {
    let st = &mut h.state;
    if st.shell.focus() != Area::Editor || st.view.is_composing() {
        return false;
    }
    let Some(bar) = bar_of(&mut st.find, &st.tabs) else {
        return false;
    };
    let out = bar.on_ime(ev);
    finish(h, win, out)
}

/// マウス。バーの上ならバー（フォーカスはバーへ）、エディタの表示領域のクリックならバーのフォーカスを外して
/// 呼び出し側（エディタ）へ（M02、FR-003）。バーが処理したら true。
pub(crate) fn on_mouse(h: &mut AppHandler, win: &dyn Window, e: &MouseEvent) -> bool {
    let st = &mut h.state;
    let Some(bar) = bar_of(&mut st.find, &st.tabs) else {
        return false;
    };
    let out = bar.on_mouse(e, win.shaper());
    let press = matches!(e.kind, MouseKind::Down | MouseKind::DoubleClick);
    if out.consumed {
        if press {
            if st.view.is_composing() {
                win.ime().complete(); // エディタの変換中の文字列は確定してからバーへ
            }
            if st.shell.focus() != Area::Editor {
                st.shell.set_focus(Area::Editor);
                win.invalidate(None);
            }
        }
        return finish(h, win, out);
    }
    if press && bar.focus.is_some() && !bar.contains(e.pos) && st.view.contains(e.pos) {
        blur(h, win);
    }
    false
}

/// `Shell` の処理（F6・クリック・Alt）でエディタ領域の外へフォーカスが移ったら、バーのフォーカスを外す
/// （バーは開いたまま。K21）。
pub(crate) fn after_focus_change(h: &mut AppHandler, win: &dyn Window) {
    if h.state.shell.focus() != Area::Editor {
        blur(h, win);
    }
}
