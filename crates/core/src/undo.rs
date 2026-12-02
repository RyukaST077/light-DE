//! M-005 undo：差分（`Edit`）の履歴と「1 操作」へのまとめ方（data-model §4、research R-04）。
//!
//! 時刻は呼び出し側が `Instant` で渡す（テストで任意の時刻を注入できる）。
//! 履歴と内容が食い違ったら（不具合）、デバッグでは `debug_assert`、リリースでは履歴を捨てて内容を守る（M-005 §6）。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::buffer::{Buffer, Edit, Span};
use crate::editor::Selection;

/// 履歴に残す操作の上限（BRL-008、EX-016、AC-032）。超えたら古いものから捨てる。
pub const UNDO_LIMIT: usize = 10_000;

/// 同じ種類の入力を 1 つの操作にまとめる時間（M-07 C3、FR-015）。
pub const MERGE_WINDOW: Duration = Duration::from_secs(1);

/// 編集の種類。`Type`／`DeleteBack`／`DeleteForward` だけが直前の操作にまとまる。`Other` は常に新しい操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// 文字の入力
    Type,
    /// BackSpace
    DeleteBack,
    /// Delete
    DeleteForward,
    /// それ以外（改行・選択範囲の置き換え・単語削除・貼り付けなど）
    Other,
}

/// Undo の 1 操作（M-005 §5）。
#[derive(Clone, Debug)]
struct Op {
    /// 操作の識別子（単調増加、1 始まり。`state_id` の元：R-10）
    id: u64,
    edits: Vec<Edit>,
    kind: EditKind,
    cursor_before: Selection,
    last_at: Instant,
}

/// Undo／Redo の履歴（M-005）。
#[derive(Debug)]
pub struct UndoHistory {
    undo: VecDeque<Op>,
    redo: Vec<Op>,
    /// 次の `Op` に振る識別子（1 始まり）
    next_id: u64,
    /// 履歴が空のときの `state_id`。初期 0。上限超過で先頭を捨てたらその `Op` の `id`、`clear` で `next_id`
    base_id: u64,
    /// 直前の操作にまとめてよいか。`seal()` で false
    open: bool,
    group_depth: u32,
    /// `begin_group` の後、まだ 1 つも `record` されていない
    group_fresh: bool,
    /// 直近の `undo`／`redo` が触れた範囲（編集後のバイト位置）
    last_span: Span,
}

impl Default for UndoHistory {
    fn default() -> Self {
        UndoHistory {
            undo: VecDeque::new(),
            redo: Vec::new(),
            next_id: 1,
            base_id: 0,
            open: false,
            group_depth: 0,
            group_fresh: false,
            last_span: Span::default(),
        }
    }
}

impl UndoHistory {
    /// 空の履歴。
    pub fn new() -> UndoHistory {
        UndoHistory::default()
    }

    /// 「今の内容がどの操作の直後か」を表す値（M-005、R-10）。未保存の判定は保存時の値との比較（BRL-003 の dirty）。
    /// `undo` の最上段の `id`、履歴が空なら `base_id`。編集・Undo・Redo で変わり、Undo で前の値に戻る。
    /// 連続入力は直前の操作に統合されても `id` が変わらないため、保存の前に `seal()` して以降の入力を別の操作にする。
    pub fn state_id(&self) -> u64 {
        self.undo.back().map_or(self.base_id, |op| op.id)
    }

    /// 1 つの編集を記録する。決定表 C1〜C8（data-model §4.1）に従い、直前の操作にまとめるか新しい操作にする。
    /// 記録すると Redo の履歴は消える（FR-017）。`cursor_before` は編集の前の選択（Undo で戻す）。
    pub fn record(&mut self, edit: Edit, kind: EditKind, now: Instant, cursor_before: Selection) {
        self.redo.clear();

        // C6：グループ中は、グループの最初の編集で作った操作に追加する
        if self.group_depth > 0 {
            if !self.group_fresh
                && let Some(op) = self.undo.back_mut()
            {
                op.edits.push(edit);
                op.last_at = now;
                return;
            }
            self.group_fresh = false;
            self.push_op(edit, kind, now, cursor_before);
            return;
        }

        if self.open
            && let Some(op) = self.undo.back_mut()
            && Self::can_merge(op, &edit, kind, now)
        {
            Self::coalesce(op, edit, kind);
            op.last_at = now;
            self.open = true;
            return;
        }
        self.push_op(edit, kind, now, cursor_before);
        self.open = true;
    }

    fn push_op(&mut self, edit: Edit, kind: EditKind, now: Instant, cursor_before: Selection) {
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push_back(Op {
            id,
            edits: vec![edit],
            kind,
            cursor_before,
            last_at: now,
        });
        if self.undo.len() > UNDO_LIMIT
            && let Some(dropped) = self.undo.pop_front()
        {
            // 捨てた操作の直後の状態へは、全部 Undo しても戻れない（初期値 0 と一致させない）
            self.base_id = dropped.id;
        }
    }

    /// C1・C8 の条件：同じ種類（`Other` 以外）・位置が連続・1 秒以内・挿入に改行を含まない。
    fn can_merge(op: &Op, edit: &Edit, kind: EditKind, now: Instant) -> bool {
        if kind == EditKind::Other || op.kind != kind {
            return false; // C5
        }
        let Some(last) = op.edits.last() else {
            return false;
        };
        let contiguous = match kind {
            EditKind::Type => {
                edit.removed.is_empty()
                    && last.removed.is_empty()
                    && last.at + last.inserted.len() == edit.at
            }
            EditKind::DeleteBack => {
                edit.inserted.is_empty()
                    && last.inserted.is_empty()
                    && last.at == edit.at + edit.removed.len()
            }
            EditKind::DeleteForward => {
                edit.inserted.is_empty() && last.inserted.is_empty() && last.at == edit.at
            }
            EditKind::Other => false,
        };
        if !contiguous {
            return false; // C2
        }
        let within = now
            .checked_duration_since(op.last_at)
            .is_some_and(|d| d <= MERGE_WINDOW);
        if !within {
            return false; // C3
        }
        !edit.inserted.contains('\n') // C4
    }

    /// 連続する同種の編集を 1 つの `Edit` にまとめる（長い入力でも Op の中身を小さく保つ）。
    fn coalesce(op: &mut Op, edit: Edit, kind: EditKind) {
        let last = op.edits.last_mut().expect("can_merge checked");
        last.revision = edit.revision;
        match kind {
            EditKind::Type => last.inserted.push_str(&edit.inserted),
            EditKind::DeleteBack => {
                last.at = edit.at;
                last.removed.insert_str(0, &edit.removed);
            }
            EditKind::DeleteForward => last.removed.push_str(&edit.removed),
            EditKind::Other => unreachable!("Other is never merged"),
        }
    }

    /// 以降の編集を直前の操作にまとめない（移動・クリック・Undo／Redo の後。FR-015）。
    pub fn seal(&mut self) {
        self.open = false;
    }

    /// 以降の `record` を 1 つの操作にまとめる（入れ子可）。直前の操作にも後続の入力にもまとめない。
    pub fn begin_group(&mut self) {
        if self.group_depth == 0 {
            self.open = false;
            self.group_fresh = true;
        }
        self.group_depth += 1;
    }

    /// `begin_group` に対応して閉じる。最も外側を閉じたら、その操作には何もまとめない。
    pub fn end_group(&mut self) {
        debug_assert!(self.group_depth > 0, "end_group without begin_group");
        self.group_depth = self.group_depth.saturating_sub(1);
        if self.group_depth == 0 {
            self.open = false;
            self.group_fresh = false;
        }
    }

    /// 最新の操作を取り消す。戻す選択（`cursor_before`）を返す。履歴が空なら `None`。
    pub fn undo(&mut self, buf: &mut Buffer) -> Option<Selection> {
        self.seal();
        self.last_span = Span::default();
        let op = self.undo.pop_back()?;
        for e in op.edits.iter().rev() {
            if !buf.unapply(e) {
                debug_assert!(false, "undo history is inconsistent with the buffer");
                self.clear();
                return None;
            }
            self.last_span.note(e.at, e.inserted.len(), e.removed.len());
        }
        let sel = op.cursor_before;
        self.redo.push(op);
        Some(sel)
    }

    /// 取り消した操作をやり直す。最後の `Edit` の挿入の終端にカーソルを置いた選択を返す。Redo が空なら `None`。
    pub fn redo(&mut self, buf: &mut Buffer) -> Option<Selection> {
        self.seal();
        self.last_span = Span::default();
        let op = self.redo.pop()?;
        for e in &op.edits {
            if !buf.apply(e) {
                debug_assert!(false, "redo history is inconsistent with the buffer");
                self.clear();
                return None;
            }
            self.last_span.note(e.at, e.removed.len(), e.inserted.len());
        }
        let end = op.edits.last().map_or(0, |e| e.at + e.inserted.len());
        self.undo.push_back(op);
        Some(Selection::caret(end))
    }

    /// 履歴をすべて捨てる（ファイルの再読み込み・不整合の検出時）。
    pub fn clear(&mut self) {
        // clear の前のどの `state_id` とも一致させない
        self.base_id = self.next_id;
        self.next_id += 1;
        self.undo.clear();
        self.redo.clear();
        self.open = false;
        self.group_depth = 0;
        self.group_fresh = false;
        self.last_span = Span::default();
    }

    /// Undo できる操作の数。
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Redo できる操作の数。
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// 直近の `undo`／`redo` が触れた範囲（編集後のバイト位置 `(下端, 上端)`）。なければ `None`。
    pub(crate) fn last_span(&self) -> Option<(usize, usize)> {
        self.last_span.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Eol;

    /// テストの基準時刻（`Instant` はゼロを作れないので 1 つだけ取って加算する）。
    fn base() -> Instant {
        Instant::now()
    }
    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }
    fn sel(p: usize) -> Selection {
        Selection::caret(p)
    }

    /// バッファに実際に挿入して記録するヘルパー。
    struct Rig {
        buf: Buffer,
        h: UndoHistory,
    }
    impl Rig {
        fn new(text: &str) -> Rig {
            Rig {
                buf: Buffer::from_text(text, Eol::Lf),
                h: UndoHistory::new(),
            }
        }
        fn ins(&mut self, at: usize, s: &str, kind: EditKind, now: Instant) {
            let e = self.buf.insert(at, s);
            self.h.record(e, kind, now, sel(at));
        }
        fn del(&mut self, r: std::ops::Range<usize>, kind: EditKind, now: Instant) {
            let at = r.start;
            let e = self.buf.remove(r);
            self.h.record(e, kind, now, sel(at));
        }
        fn text(&self) -> String {
            self.buf.text_range(0..self.buf.len())
        }
    }

    /// 決定表 C1〜C8：(名前, 結果として undo_len が何になるか) を 1 列 1 ケース以上。
    #[test]
    fn merge_decision_table() {
        let t0 = base();
        // C1：Type・連続・1 秒以内・改行なし → まとめる
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.ins(1, "b", EditKind::Type, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 1, "C1");
        assert_eq!(r.h.undo[0].edits.len(), 1, "coalesced into one edit");
        assert_eq!(r.h.undo[0].edits[0].inserted, "ab");

        // C1 の境界：ちょうど 1 秒はまとめる（「1 秒以内」）
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.ins(1, "b", EditKind::Type, t0 + MERGE_WINDOW);
        assert_eq!(r.h.undo_len(), 1, "C1 boundary: exactly 1s");

        // C2：位置が連続でない → 新しい Op
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.ins(0, "b", EditKind::Type, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 2, "C2 type");
        let mut r = Rig::new("abc");
        r.del(2..3, EditKind::DeleteBack, t0);
        r.del(0..1, EditKind::DeleteBack, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 2, "C2 delete-back");
        let mut r = Rig::new("abcd");
        r.del(0..1, EditKind::DeleteForward, t0);
        r.del(1..2, EditKind::DeleteForward, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 2, "C2 delete-forward");

        // C3：1 秒を超える → 新しい Op
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.ins(1, "b", EditKind::Type, ms(t0, 1001));
        assert_eq!(r.h.undo_len(), 2, "C3");

        // C4：挿入に改行を含む → 新しい Op
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.ins(1, "\n", EditKind::Type, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 2, "C4");

        // C5：種類が違う、または Other → 新しい Op
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.del(0..1, EditKind::DeleteBack, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 2, "C5 differing kind");
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Other, t0);
        r.ins(1, "b", EditKind::Other, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 2, "C5 Other never merges");

        // C6：グループ中は直前の Op（グループの Op）に追加。種類・位置・時間は問わない
        let mut r = Rig::new("");
        r.h.begin_group();
        r.ins(0, "a", EditKind::Other, t0);
        r.ins(0, "zz", EditKind::Type, ms(t0, 5000));
        r.del(0..1, EditKind::DeleteForward, ms(t0, 9000));
        r.h.end_group();
        assert_eq!(r.h.undo_len(), 1, "C6");
        assert_eq!(r.h.undo[0].edits.len(), 3);

        // C6：グループは直前の open な Op にも、直後の入力にもまとめない
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.h.begin_group();
        r.ins(1, "b", EditKind::Type, ms(t0, 10));
        r.h.end_group();
        r.ins(2, "c", EditKind::Type, ms(t0, 20));
        assert_eq!(r.h.undo_len(), 3, "group is isolated");

        // C6：入れ子
        let mut r = Rig::new("");
        r.h.begin_group();
        r.h.begin_group();
        r.ins(0, "a", EditKind::Other, t0);
        r.h.end_group();
        r.ins(1, "b", EditKind::Other, t0);
        r.h.end_group();
        assert_eq!(r.h.undo_len(), 1, "C6 nested");

        // C7：open でない（seal 済み）→ 新しい Op
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.h.seal();
        r.ins(1, "b", EditKind::Type, ms(t0, 100));
        assert_eq!(r.h.undo_len(), 2, "C7");

        // C7：直前の Op が無い
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        assert_eq!(r.h.undo_len(), 1, "C7 first op");

        // C8：DeleteBack／DeleteForward の連続・1 秒以内 → まとめる
        let mut r = Rig::new("abc");
        r.del(2..3, EditKind::DeleteBack, t0);
        r.del(1..2, EditKind::DeleteBack, ms(t0, 100));
        r.del(0..1, EditKind::DeleteBack, ms(t0, 200));
        assert_eq!(r.h.undo_len(), 1, "C8 delete-back");
        assert_eq!(r.h.undo[0].edits[0].removed, "abc");
        assert_eq!(r.h.undo[0].edits[0].at, 0);
        let mut r = Rig::new("abc");
        r.del(0..1, EditKind::DeleteForward, t0);
        r.del(0..1, EditKind::DeleteForward, ms(t0, 100));
        r.del(0..1, EditKind::DeleteForward, ms(t0, 200));
        assert_eq!(r.h.undo_len(), 1, "C8 delete-forward");
        assert_eq!(r.h.undo[0].edits[0].removed, "abc");
    }

    #[test]
    fn merge_window_slides_with_last_edit() {
        // 前回から 1 秒以内なら、最初の入力から 1 秒を超えてもまとめ続ける（"hello" を 0.1 秒間隔：M-07）
        let t0 = base();
        let mut r = Rig::new("");
        for i in 0..30 {
            r.ins(i, "x", EditKind::Type, ms(t0, 100 * i as u64));
        }
        assert_eq!(r.h.undo_len(), 1);
        assert_eq!(r.text().len(), 30);
    }

    #[test]
    fn undo_redo_basics() {
        let t0 = base();
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Other, t0);
        r.ins(1, "b", EditKind::Other, ms(t0, 10));
        r.ins(2, "c", EditKind::Other, ms(t0, 20));
        assert_eq!(r.text(), "abc");
        // 逆順に取り消し、cursor_before を返す
        assert_eq!(r.h.undo(&mut r.buf), Some(sel(2)));
        assert_eq!(r.text(), "ab");
        assert_eq!(r.h.undo(&mut r.buf), Some(sel(1)));
        assert_eq!(r.h.undo(&mut r.buf), Some(sel(0)));
        assert_eq!(r.text(), "");
        assert_eq!(r.h.undo(&mut r.buf), None);
        assert_eq!((r.h.undo_len(), r.h.redo_len()), (0, 3));
        // Redo は順に適用し、挿入の終端にカーソル
        assert_eq!(r.h.redo(&mut r.buf), Some(sel(1)));
        assert_eq!(r.h.redo(&mut r.buf), Some(sel(2)));
        assert_eq!(r.h.redo(&mut r.buf), Some(sel(3)));
        assert_eq!(r.text(), "abc");
        assert_eq!(r.h.redo(&mut r.buf), None);
        assert_eq!((r.h.undo_len(), r.h.redo_len()), (3, 0));
    }

    #[test]
    fn undo_group_reverses_edits_and_redo_cursor_is_last_insert_end() {
        let t0 = base();
        let mut r = Rig::new("hello");
        // 置き換え：削除 → 挿入 を 1 グループ
        r.h.begin_group();
        let e = r.buf.remove(1..3);
        r.h.record(e, EditKind::Other, t0, Selection { anchor: 1, head: 3 });
        let e = r.buf.insert(1, "XYZ");
        r.h.record(e, EditKind::Other, t0, Selection { anchor: 1, head: 3 });
        r.h.end_group();
        assert_eq!(r.text(), "hXYZlo");
        assert_eq!(r.h.undo(&mut r.buf), Some(Selection { anchor: 1, head: 3 }));
        assert_eq!(r.text(), "hello");
        assert_eq!(r.h.redo(&mut r.buf), Some(sel(4)));
        assert_eq!(r.text(), "hXYZlo");
        // 削除だけの Op の Redo は削除位置
        r.h.seal();
        let e = r.buf.remove(0..1);
        r.h.record(e, EditKind::Other, t0, sel(1));
        r.h.undo(&mut r.buf);
        assert_eq!(r.h.redo(&mut r.buf), Some(sel(0)));
    }

    #[test]
    fn record_clears_redo() {
        let t0 = base();
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Other, t0);
        r.h.undo(&mut r.buf);
        assert_eq!(r.h.redo_len(), 1);
        r.ins(0, "z", EditKind::Other, ms(t0, 5));
        assert_eq!(r.h.redo_len(), 0);
        assert_eq!(r.h.redo(&mut r.buf), None);
    }

    #[test]
    fn undo_seals_so_next_edit_is_a_new_op() {
        let t0 = base();
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        r.ins(1, "b", EditKind::Type, ms(t0, 10));
        r.h.undo(&mut r.buf);
        r.h.redo(&mut r.buf);
        r.ins(2, "c", EditKind::Type, ms(t0, 20));
        assert_eq!(r.h.undo_len(), 2);
    }

    /// E38：10,001 回の区切られた編集 → Undo は 10,000 回まで。内容は 1 回目の編集後。
    #[test]
    fn e38_limit() {
        let t0 = base();
        let mut r = Rig::new("");
        for i in 0..UNDO_LIMIT + 1 {
            r.ins(i, "x", EditKind::Other, ms(t0, i as u64));
        }
        assert_eq!(r.h.undo_len(), UNDO_LIMIT);
        let mut n = 0;
        while r.h.undo(&mut r.buf).is_some() {
            n += 1;
        }
        assert_eq!(n, UNDO_LIMIT);
        assert!(r.h.undo(&mut r.buf).is_none());
        assert_eq!(r.text(), "x", "content after the first edit is kept");
    }

    #[test]
    fn inconsistency_clears_history_in_release() {
        // デバッグでは debug_assert で止まるので、リリース相当の経路は clear の直接確認で代える
        let t0 = base();
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Other, t0);
        r.h.undo(&mut r.buf);
        r.h.clear();
        assert_eq!((r.h.undo_len(), r.h.redo_len()), (0, 0));
        assert!(r.h.last_span().is_none());
    }

    #[test]
    fn last_span_tracks_undo_and_redo() {
        let t0 = base();
        let mut r = Rig::new("ab\ncd");
        r.ins(2, "X\nY", EditKind::Other, t0);
        r.h.undo(&mut r.buf);
        assert_eq!(r.h.last_span(), Some((2, 2)));
        r.h.redo(&mut r.buf);
        assert_eq!(r.h.last_span(), Some((2, 5)));
    }

    /// `state_id`（R-10）：編集・Undo・Redo・上限超過・clear での値の変化を表で確かめる。
    #[test]
    fn state_id_table() {
        let t0 = base();
        // 初期値は 0
        let mut r = Rig::new("");
        assert_eq!(r.h.state_id(), 0, "initial");

        // 編集で変わり、Undo で前の値、Redo で後の値
        r.ins(0, "a", EditKind::Other, t0);
        let s1 = r.h.state_id();
        assert_ne!(s1, 0, "edit changes");
        r.ins(1, "b", EditKind::Other, ms(t0, 10));
        let s2 = r.h.state_id();
        assert!(s2 > s1);
        r.h.undo(&mut r.buf);
        assert_eq!(r.h.state_id(), s1, "undo returns to the previous value");
        r.h.undo(&mut r.buf);
        assert_eq!(r.h.state_id(), 0, "undo to the start returns to 0");
        r.h.redo(&mut r.buf);
        assert_eq!(r.h.state_id(), s1, "redo");
        r.h.redo(&mut r.buf);
        assert_eq!(r.h.state_id(), s2, "redo again");

        // Undo の後の新しい編集は、取り消した操作の値とは別になる
        r.h.undo(&mut r.buf);
        r.ins(1, "c", EditKind::Other, ms(t0, 20));
        assert_ne!(
            r.h.state_id(),
            s2,
            "new edit after undo differs from the undone state"
        );
        assert_ne!(r.h.state_id(), s1);

        // 連続入力は 1 つの操作にまとまり id が変わらない。seal の後は別の id
        let mut r = Rig::new("");
        r.ins(0, "a", EditKind::Type, t0);
        let a = r.h.state_id();
        r.ins(1, "b", EditKind::Type, ms(t0, 10));
        assert_eq!(r.h.state_id(), a, "coalesced typing keeps the id");
        r.h.seal();
        r.ins(2, "c", EditKind::Type, ms(t0, 20));
        assert_ne!(r.h.state_id(), a, "after seal a new op is created");

        // 上限超過で先頭を捨てた後、全部 Undo しても 0 に戻らない
        let mut r = Rig::new("");
        for i in 0..=UNDO_LIMIT {
            r.ins(i, "x", EditKind::Other, t0);
        }
        assert_eq!(r.h.undo_len(), UNDO_LIMIT);
        while r.h.undo(&mut r.buf).is_some() {}
        assert_ne!(
            r.h.state_id(),
            0,
            "overflow-dropped history never returns to 0"
        );

        // clear の後は以前のどの値とも違う
        let mut r = Rig::new("");
        let mut seen = vec![r.h.state_id()];
        r.ins(0, "a", EditKind::Other, t0);
        seen.push(r.h.state_id());
        r.ins(1, "b", EditKind::Other, ms(t0, 10));
        seen.push(r.h.state_id());
        r.h.undo(&mut r.buf);
        seen.push(r.h.state_id());
        r.h.clear();
        let after = r.h.state_id();
        assert!(!seen.contains(&after), "clear: {after} not in {seen:?}");
        // clear の後の編集も以前の値と重ならない
        r.ins(1, "z", EditKind::Other, ms(t0, 20));
        assert!(!seen.contains(&r.h.state_id()));
        assert_ne!(r.h.state_id(), after);
    }
}
