//! M-007 search：本文の中から文字列を探す規則（単位 #7、specs/007-find-replace/research.md R-01・R-02・R-06）。
//!
//! - 正規表現ではなく文字列そのもの（ASM-044）。区別あり／なし（`fold` による単純な 1 対 1 の大文字小文字の変換）。
//! - `find_all` は rope のチャンク列を **流しながら** KMP で照合する（本文を連結して複製しない。最悪でも O(本文 + 検索語)）。
//! - 一致の範囲は元の本文の UTF-8 のバイト位置で、昇順・重ならない。
//! - OS・GUI に依存しない（std だけ）。置換そのものは `EditCmd::ReplaceRanges`（M-006）が行い、ここは「どこを」の計算だけを持つ。

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 件数の表示用の打ち切り（S-37）。
pub const MATCH_LIMIT: usize = 100_000;
/// これ以下のバイト数の本文は UI スレッドで検索する（S-18）。
pub const SYNC_SEARCH_LIMIT: usize = 1_000_000;
/// 検索語・置換語の文字数の上限（S-35）。
pub const QUERY_MAX_CHARS: usize = 1_000;
/// 1 MB を超える本文で、入力が止まってから検索を始めるまでの待ち（S-18）。
pub const DEBOUNCE: Duration = Duration::from_millis(150);
/// ワーカーで取り消しを確かめる間隔（バイト。1 MiB）。
pub const CANCEL_STEP: usize = 1 << 20;

/// 検索条件。`text` は改行を含まない 0〜`QUERY_MAX_CHARS` 文字（入力欄が保証する）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// 検索語（空なら何にも一致しない）
    pub text: String,
    /// 大文字小文字を区別するか
    pub case_sensitive: bool,
}

impl Query {
    /// 検索条件を作る。
    pub fn new(text: impl Into<String>, case_sensitive: bool) -> Query {
        Query {
            text: text.into(),
            case_sensitive,
        }
    }
}

/// 一致の範囲（バイト、`start < end`）。8 バイトで持つ（R-02、A-012：開けるファイルは 50 MB まで）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchRange {
    /// 一致の先頭（バイト）
    pub start: u32,
    /// 一致の終端（バイト、含まない）
    pub end: u32,
}

impl MatchRange {
    /// `start..end` を `usize` の範囲で返す。
    pub fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// `find_all` の結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matches {
    /// 昇順・重ならない一致
    pub ranges: Vec<MatchRange>,
    /// `limit` を超える一致があって途中で止めたとき真（ちょうど `limit` 件なら偽）
    pub truncated: bool,
}

/// 区別しない照合のための単純な大文字小文字の変換（R-01、S-36）。
///
/// 1 文字を 1 文字に写す。ASCII は `to_ascii_lowercase`、それ以外は `char::to_lowercase` が **ちょうど 1 文字** に
/// なるときだけその文字、2 文字以上になる文字（例：`İ`）は元の文字のまま。`ß` と `SS` のような複数文字にまたがる
/// 対応は扱わない。同じ変換を本文と検索語の両方に使うので、`fold(a) == fold(b)` が「区別しない一致」。
pub fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// 一致を集める入れ物。
struct Sink {
    ranges: Vec<MatchRange>,
    limit: usize,
    truncated: bool,
}

impl Sink {
    /// 一致を 1 件足す。`limit` 件ある状態でさらに見つかったら打ち切って真（走査をやめる）を返す。
    fn push(&mut self, start: usize, end: usize) -> bool {
        if self.ranges.len() >= self.limit {
            self.truncated = true;
            return true;
        }
        self.ranges.push(MatchRange {
            start: start as u32,
            end: end as u32,
        });
        false
    }
}

/// KMP の失敗関数（`fail[i]` = `p[..=i]` の真の接頭辞かつ接尾辞の最長の長さ）。
fn failure<T: PartialEq>(p: &[T]) -> Vec<usize> {
    let mut fail = vec![0; p.len()];
    let mut k = 0;
    for i in 1..p.len() {
        while k > 0 && p[k] != p[i] {
            k = fail[k - 1];
        }
        if p[k] == p[i] {
            k += 1;
        }
        fail[i] = k;
    }
    fail
}

/// チャンクを 1 つずつ流し込む照合器。状態（KMP の一致長）はチャンクをまたいで持ち越す。
trait Scan {
    /// `piece`（本文の `base` バイト目から始まる UTF-8 の断片）を処理する。打ち切りで真。
    fn feed(&mut self, piece: &str, base: usize, sink: &mut Sink) -> bool;
}

/// 区別あり：検索語のバイト列の KMP。状態 0 の間は先頭バイトまで飛ばし読みする。
struct ByteScan {
    pat: Vec<u8>,
    fail: Vec<usize>,
    k: usize,
}

impl ByteScan {
    fn new(text: &str) -> ByteScan {
        let pat = text.as_bytes().to_vec();
        let fail = failure(&pat);
        ByteScan { pat, fail, k: 0 }
    }
}

impl Scan for ByteScan {
    fn feed(&mut self, piece: &str, base: usize, sink: &mut Sink) -> bool {
        let seg = piece.as_bytes();
        let m = self.pat.len();
        let first = self.pat[0];
        let mut k = self.k;
        let mut i = 0;
        while i < seg.len() {
            if k == 0 {
                match seg[i..].iter().position(|&b| b == first) {
                    Some(p) => i += p,
                    None => break,
                }
            }
            let b = seg[i];
            while k > 0 && self.pat[k] != b {
                k = self.fail[k - 1];
            }
            if self.pat[k] == b {
                k += 1;
            }
            i += 1;
            if k == m {
                k = 0; // 重なる一致は数えない
                if sink.push(base + i - m, base + i) {
                    self.k = 0;
                    return true;
                }
            }
        }
        self.k = k;
        false
    }
}

/// 区別なし：`fold` した文字単位の KMP。一致の先頭は直近 `m` 文字のバイト位置（輪）から取る（`fold` で長さが変わる文字がある）。
struct FoldScan {
    pat: Vec<char>,
    fail: Vec<usize>,
    k: usize,
    ring: Vec<usize>,
    w: usize,
}

impl FoldScan {
    fn new(text: &str) -> FoldScan {
        let pat: Vec<char> = text.chars().map(fold).collect();
        let fail = failure(&pat);
        let ring = vec![0; pat.len()];
        FoldScan {
            pat,
            fail,
            k: 0,
            ring,
            w: 0,
        }
    }
}

impl Scan for FoldScan {
    fn feed(&mut self, piece: &str, base: usize, sink: &mut Sink) -> bool {
        let m = self.pat.len();
        for (i, c) in piece.char_indices() {
            let off = base + i;
            self.ring[self.w] = off;
            self.w += 1;
            if self.w == m {
                self.w = 0;
            }
            let f = fold(c);
            let mut k = self.k;
            while k > 0 && self.pat[k] != f {
                k = self.fail[k - 1];
            }
            if self.pat[k] == f {
                k += 1;
            }
            if k == m {
                self.k = 0;
                // 次に書く輪の位置には、ちょうど m 文字前（= 一致の先頭）のバイト位置が残っている
                if sink.push(self.ring[self.w], off + c.len_utf8()) {
                    return true;
                }
            } else {
                self.k = k;
            }
        }
        false
    }
}

/// チャンク列を `scan` に流し、`CANCEL_STEP` バイトごとに `cancel` を確かめる。
fn run<'a, S: Scan>(
    mut scan: S,
    chunks: impl Iterator<Item = &'a str>,
    limit: Option<usize>,
    cancel: Option<&AtomicBool>,
) -> Option<Matches> {
    let mut sink = Sink {
        ranges: Vec::new(),
        limit: limit.unwrap_or(usize::MAX),
        truncated: false,
    };
    let mut base = 0usize;
    let mut since_check = CANCEL_STEP; // 最初の断片の前に必ず確かめる
    for chunk in chunks {
        let mut rest = chunk;
        while !rest.is_empty() {
            if since_check >= CANCEL_STEP {
                since_check = 0;
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
            }
            // 1 つのチャンクが大きくても CANCEL_STEP ごとに確かめられるよう、文字の境界で切る
            let mut n = rest.len().min(CANCEL_STEP);
            while !rest.is_char_boundary(n) {
                n -= 1;
            }
            let (piece, tail) = rest.split_at(n);
            if scan.feed(piece, base, &mut sink) {
                return Some(Matches {
                    ranges: sink.ranges,
                    truncated: true,
                });
            }
            base += n;
            since_check += n;
            rest = tail;
        }
    }
    Some(Matches {
        ranges: sink.ranges,
        truncated: false,
    })
}

/// 本文（チャンク列。`Buffer::chunks()`・`BufferSnapshot::chunks()`）から `q` に一致する範囲を左から重ならないように集める。
///
/// - 範囲は元の本文のバイト位置（区別なしで `fold` により UTF-8 の長さが変わる文字があっても、元の本文の位置）。
/// - `limit = Some(n)`：`n` 件を超える一致があれば `n` 件で止めて `truncated = true`（ちょうど `n` 件は打ち切りではない）。
///   `None` は打ち切らない（すべて置換用：M-19）。
/// - `cancel` が立っていたら（`CANCEL_STEP` バイトごとに確かめる）`None`。
/// - 空の検索語は空の `Matches`。
pub fn find_all<'a>(
    chunks: impl Iterator<Item = &'a str>,
    q: &Query,
    limit: Option<usize>,
    cancel: Option<&AtomicBool>,
) -> Option<Matches> {
    if q.text.is_empty() {
        return Some(Matches::default());
    }
    if q.case_sensitive {
        run(ByteScan::new(&q.text), chunks, limit, cancel)
    } else {
        run(FoldScan::new(&q.text), chunks, limit, cancel)
    }
}

/// `FindState::plan_replace_one` の結果（R-06）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplaceStep {
    /// 選択が現在の一致：この範囲を置換する
    Replace(Range<usize>),
    /// 選択が現在の一致ではない：置換せず、この一致を選択するだけ
    SelectOnly(Range<usize>),
    /// 一致がない
    Nothing,
}

/// 件数欄の状態（文字列は ui が組み立てる：「検索中…」「一致する箇所はありません」「{i}/{n}」「{i}/100,000+」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CountLabel {
    /// 検索語が空：何も表示しない
    Empty,
    /// ワーカーで検索中・デバウンス中
    Searching,
    /// 一致が 0 件（I-004）
    NoMatch,
    /// `i`（1 始まり）／`n` 件
    Index {
        /// 現在の一致の番号（1 始まり）
        i: usize,
        /// 一致の件数
        n: usize,
    },
    /// `MATCH_LIMIT` で打ち切った一覧の中の番号（表示は `{i}/100,000+`）
    IndexTruncated {
        /// 現在の一致の番号（1 始まり）
        i: usize,
    },
}

/// 検索バーの状態（M-007）。検索の結果・現在の一致・「検索中」の印を持つ。メモリだけ。
#[derive(Clone, Debug)]
pub struct FindState {
    /// 現在の検索条件
    pub query: Query,
    /// 最後に反映した結果
    pub matches: Matches,
    /// 結果を求めたときの `(TabId, revision)`。`None` はまだ無い
    pub key: Option<(u32, u64)>,
    /// 現在の一致の添字（`matches.ranges` の中）
    pub current: Option<usize>,
    /// ワーカーで検索中・デバウンス中（件数欄は「検索中…」）
    pub pending: bool,
}

impl FindState {
    /// 結果のない状態（`current = None`、`pending = false`）。
    pub fn new(query: Query) -> FindState {
        FindState {
            query,
            matches: Matches::default(),
            key: None,
            current: None,
            pending: false,
        }
    }

    /// 結果を置き換える。`current` は「`start ≥ at` の最初の一致、無ければ先頭、空なら `None`」。`pending` は下ろす。
    pub fn set_result(&mut self, m: Matches, key: (u32, u64), at: usize) {
        self.matches = m;
        self.key = Some(key);
        self.pending = false;
        self.current = self.first_at_or_after(at);
    }

    /// `start ≥ pos` の最初の一致の添字。無ければ先頭（折り返し）、一致が空なら `None`。
    pub fn first_at_or_after(&self, pos: usize) -> Option<usize> {
        let r = &self.matches.ranges;
        if r.is_empty() {
            return None;
        }
        let i = r.partition_point(|m| (m.start as usize) < pos);
        Some(if i < r.len() { i } else { 0 })
    }

    /// 現在の一致の範囲。
    pub fn current_range(&self) -> Option<Range<usize>> {
        self.current
            .and_then(|i| self.matches.ranges.get(i))
            .map(MatchRange::range)
    }

    /// 次の一致へ進む（端で折り返す：A-008。打ち切った一覧の中で）。新しい `current` の範囲を返す。一致が空なら `None`。
    #[allow(clippy::should_implement_trait)] // 契約の名前（FindState は Iterator ではない）
    pub fn next(&mut self) -> Option<Range<usize>> {
        let n = self.matches.ranges.len();
        if n == 0 {
            return None;
        }
        let i = self.current.map_or(0, |c| (c + 1) % n);
        self.current = Some(i);
        self.current_range()
    }

    /// 前の一致へ戻る（端で折り返す）。新しい `current` の範囲を返す。一致が空なら `None`。
    pub fn prev(&mut self) -> Option<Range<usize>> {
        let n = self.matches.ranges.len();
        if n == 0 {
            return None;
        }
        let i = match self.current {
            Some(c) if c > 0 => c - 1,
            _ => n - 1,
        };
        self.current = Some(i);
        self.current_range()
    }

    /// 件数欄の状態。検索語が空 → `Empty`、`pending` → `Searching`、一致なし → `NoMatch`、
    /// それ以外は番号（`current` が無ければ 1）。打ち切りのときは `IndexTruncated`。
    pub fn count_label(&self) -> CountLabel {
        if self.query.text.is_empty() {
            return CountLabel::Empty;
        }
        if self.pending {
            return CountLabel::Searching;
        }
        let n = self.matches.ranges.len();
        if n == 0 {
            return CountLabel::NoMatch;
        }
        let i = self.current.unwrap_or(0) + 1;
        if self.matches.truncated {
            CountLabel::IndexTruncated { i }
        } else {
            CountLabel::Index { i, n }
        }
    }

    /// 1 件の置換の計画（R-06）。選択が現在の一致と同じなら `Replace`、違えば選択の先頭以降の最初の一致
    /// （無ければ先頭）を `SelectOnly`、一致が空なら `Nothing`。
    pub fn plan_replace_one(&self, sel: Range<usize>) -> ReplaceStep {
        if self.current_range().is_some_and(|c| c == sel) {
            return ReplaceStep::Replace(sel);
        }
        match self.first_at_or_after(sel.start) {
            Some(i) => ReplaceStep::SelectOnly(self.matches.ranges[i].range()),
            None => ReplaceStep::Nothing,
        }
    }

    /// 1 MB 超の 1 件置換の後の仮の更新（R-06、A-018）。`replaced` と重なる一致を除き、それより後ろの一致を
    /// `new_len - replaced.len()` だけずらす（範囲の外の一致は文字列が変わらないので残す。置換でできた新しい一致は含まない）。
    /// `current` は置換した一致の次（無ければ先頭、空なら `None`）。`key` は変えない（ワーカーの再検索の結果で置き換わる）。
    pub fn shift_after_replace(&mut self, replaced: Range<usize>, new_len: usize) {
        let delta = new_len as i64 - replaced.len() as i64;
        let old = std::mem::take(&mut self.matches.ranges);
        let mut kept = Vec::with_capacity(old.len());
        let mut next = None;
        for m in old {
            let r = m.range();
            if r.end <= replaced.start {
                kept.push(m);
            } else if r.start >= replaced.end {
                next.get_or_insert(kept.len());
                kept.push(MatchRange {
                    start: (i64::from(m.start) + delta) as u32,
                    end: (i64::from(m.end) + delta) as u32,
                });
            }
            // それ以外（置換した範囲と重なる）は除く
        }
        // 置換した一致の次 = 最初にずらした一致。後ろに無ければ先頭へ折り返す
        self.current = match next {
            Some(i) => Some(i),
            None if kept.is_empty() => None,
            None => Some(0),
        };
        self.matches.ranges = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    // ---- テスト用の道具 -------------------------------------------------------------

    /// `n` バイトごとに切ったチャンク列（UTF-8 の文字の境界に丸める：`&str` は文字の途中で切れない）。
    fn chunks_of(text: &str, n: usize) -> Vec<&str> {
        let mut out = Vec::new();
        let mut start = 0;
        while start < text.len() {
            let mut end = (start + n).min(text.len());
            while !text.is_char_boundary(end) {
                end += 1;
            }
            out.push(&text[start..end]);
            start = end;
        }
        out
    }

    fn q(text: &str, case_sensitive: bool) -> Query {
        Query::new(text, case_sensitive)
    }

    fn find(text: &str, query: &Query, limit: Option<usize>) -> Matches {
        find_all(std::iter::once(text), query, limit, None).expect("not cancelled")
    }

    fn pairs(m: &Matches) -> Vec<(usize, usize)> {
        m.ranges
            .iter()
            .map(|r| (r.start as usize, r.end as usize))
            .collect()
    }

    /// 固定シードの xorshift64（外部の乱数 crate を使わない）。
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    // ---- fold --------------------------------------------------------------------

    #[test]
    fn fold_is_simple_one_to_one() {
        let cases = [
            ('A', 'a'),
            ('z', 'z'),
            ('1', '1'),
            ('Ä', 'ä'),
            ('\u{212A}', 'k'), // KELVIN SIGN
            ('Ａ', 'ａ'),
            ('ß', 'ß'),
            ('İ', 'İ'), // 小文字が 2 文字になる文字は元のまま
            ('日', '日'),
            ('\u{301}', '\u{301}'),
        ];
        for (c, want) in cases {
            assert_eq!(fold(c), want, "fold({c:?})");
        }
    }

    // ---- S01〜S30 ----------------------------------------------------------------

    struct S {
        id: &'static str,
        text: &'static str,
        query: &'static str,
        cs: bool,
        want: &'static [(usize, usize)],
    }

    const fn s(
        id: &'static str,
        text: &'static str,
        query: &'static str,
        cs: bool,
        want: &'static [(usize, usize)],
    ) -> S {
        S {
            id,
            text,
            query,
            cs,
            want,
        }
    }

    /// 小さな本文の表（S01〜S16、S27〜S30）。チャンクの切り方を変えても同じ結果になることも確かめる。
    #[test]
    fn s_table() {
        let table = [
            s(
                "S01",
                "Foo foo FOO",
                "foo",
                false,
                &[(0, 3), (4, 7), (8, 11)],
            ),
            s("S02", "Foo foo FOO", "foo", true, &[(4, 7)]),
            s("S03", "Foo foo FOO", "bar", false, &[]),
            s("S04", "abc", "", false, &[]),
            s("S05", "aaa", "aa", true, &[(0, 2)]),
            s("S06", "aaaa", "aa", true, &[(0, 2), (2, 4)]),
            s("S07", "abababc", "ababc", true, &[(2, 7)]),
            s("S08", "a.b*c", ".b*", true, &[(1, 4)]),
            s("S09", "x\ny", "y", true, &[(2, 3)]),
            s("S10", "日本語の日本", "日本", true, &[(0, 6), (12, 18)]),
            s("S11", "ÄÖÜ äöü", "äöü", false, &[(0, 6), (7, 13)]),
            s("S12", "Straße STRASSE", "straße", false, &[(0, 7)]),
            s("S13", "\u{212A}elvin", "kelvin", false, &[(0, 8)]),
            s("S14", "İi", "i", false, &[(2, 3)]),
            s("S15", "ＡＢＣ ａｂｃ", "ａｂｃ", false, &[(0, 9), (10, 19)]),
            s("S16", "e\u{301}", "e", true, &[(0, 1)]),
            s("S27", "", "a", true, &[]),
            s("S28", "FOO", "FOO", true, &[(0, 3)]),
            s("S29", "\tfoo", "\tfoo", true, &[(0, 4)]),
            s("S30", "fOo", "FoO", false, &[(0, 3)]),
        ];
        for c in &table {
            let query = q(c.query, c.cs);
            let want: Vec<(usize, usize)> = c.want.to_vec();
            let m = find(c.text, &query, None);
            assert_eq!(pairs(&m), want, "{}", c.id);
            assert!(!m.truncated, "{} truncated", c.id);
            for n in [1, 2, 3, 4, 7] {
                let m = find_all(chunks_of(c.text, n).into_iter(), &query, None, None).unwrap();
                assert_eq!(pairs(&m), want, "{} chunk={n}", c.id);
            }
        }
    }

    /// S17：1,000 バイトごとのチャンクの境界に `needle` がまたがる。
    #[test]
    fn s17_needle_across_chunk_boundaries() {
        let mut text = vec![b'x'; 5_000];
        let mut expect = Vec::new();
        for at in [997, 1_998, 2_999, 4_000, 4_994] {
            text[at..at + 6].copy_from_slice(b"needle");
            expect.push((at, at + 6));
        }
        let text = String::from_utf8(text).unwrap();
        for query in ["needle", "NEEDLE"] {
            for cs in [true, false] {
                let want: Vec<(usize, usize)> = if cs && query == "NEEDLE" {
                    vec![]
                } else {
                    expect.clone()
                };
                let whole = find(&text, &q(query, cs), None);
                assert_eq!(pairs(&whole), want, "whole {query} cs={cs}");
                for n in [1_000, 999, 1_001, 500, 3] {
                    let m = find_all(chunks_of(&text, n).into_iter(), &q(query, cs), None, None)
                        .unwrap();
                    assert_eq!(m, whole, "chunk={n} {query} cs={cs}");
                }
            }
        }
    }

    /// S18：3 バイト文字の途中で切りたいチャンク（`chunks_of` は境界に丸める）でも同じ。
    #[test]
    fn s18_multibyte_chunk_boundaries() {
        let text = "日本語の日本語を検索する。日本語の日本語。\u{212A}elvin KELVIN 日本";
        let queries = [
            ("日本語", true),
            ("日本語", false),
            ("語の日", true),
            ("kelvin", false),
            ("日本", true),
            ("。", true),
        ];
        for (query, cs) in queries {
            let whole = find(text, &q(query, cs), None);
            assert!(!whole.ranges.is_empty(), "{query}");
            for n in 1..=9 {
                let m =
                    find_all(chunks_of(text, n).into_iter(), &q(query, cs), None, None).unwrap();
                assert_eq!(m, whole, "chunk={n} {query} cs={cs}");
            }
        }
    }

    /// S19〜S22：`limit` と `truncated`。
    #[test]
    fn s19_to_s22_limit_and_truncation() {
        let query = q("a", true);
        let t200k = "a".repeat(200_000);
        let m = find(&t200k, &query, Some(MATCH_LIMIT));
        assert_eq!(m.ranges.len(), 100_000, "S19");
        assert!(m.truncated, "S19");
        assert_eq!(
            m.ranges[99_999],
            MatchRange {
                start: 99_999,
                end: 100_000
            }
        );

        let m = find(&t200k, &query, None);
        assert_eq!(m.ranges.len(), 200_000, "S20");
        assert!(!m.truncated, "S20");

        let m = find(&"a".repeat(99_999), &query, Some(MATCH_LIMIT));
        assert_eq!(m.ranges.len(), 99_999, "S21");
        assert!(!m.truncated, "S21");

        let m = find(&"a".repeat(100_000), &query, Some(MATCH_LIMIT));
        assert_eq!(m.ranges.len(), 100_000, "S22");
        assert!(!m.truncated, "S22");

        // 区別なしの経路も同じ
        let m = find(&t200k, &q("A", false), Some(MATCH_LIMIT));
        assert_eq!((m.ranges.len(), m.truncated), (100_000, true), "S19 fold");
        let m = find(&"a".repeat(100_000), &q("A", false), Some(MATCH_LIMIT));
        assert_eq!((m.ranges.len(), m.truncated), (100_000, false), "S22 fold");
    }

    /// S23：`cancel` を先に立てると `None`（1 つの大きなチャンクでも、小さなチャンクの列でも）。
    #[test]
    fn s23_cancel() {
        let text = "ab".repeat(1_000_000);
        let flag = AtomicBool::new(true);
        for cs in [true, false] {
            let query = q("ab", cs);
            assert_eq!(
                find_all(std::iter::once(text.as_str()), &query, None, Some(&flag)),
                None,
                "S23 one chunk cs={cs}"
            );
            assert_eq!(
                find_all(
                    chunks_of(&text, 1_000).into_iter(),
                    &query,
                    None,
                    Some(&flag)
                ),
                None,
                "S23 chunks cs={cs}"
            );
        }
        // 立てていなければ最後まで探す
        let flag = AtomicBool::new(false);
        let m = find_all(
            std::iter::once(text.as_str()),
            &q("ab", true),
            None,
            Some(&flag),
        )
        .unwrap();
        assert_eq!(m.ranges.len(), 1_000_000);
        // 空の検索語は取り消しを見ずに空の結果
        let flag = AtomicBool::new(true);
        assert_eq!(
            find_all(std::iter::once("abc"), &q("", true), None, Some(&flag)),
            Some(Matches::default())
        );
    }

    /// 素朴な全探索（`fold` した文字列の上での左からの非重複探索）。区別ありは恒等変換。
    fn naive(text: &str, query: &Query) -> Vec<(usize, usize)> {
        if query.text.is_empty() {
            return Vec::new();
        }
        let f = |c: char| if query.case_sensitive { c } else { fold(c) };
        let t: Vec<(usize, char)> = text.char_indices().map(|(i, c)| (i, f(c))).collect();
        let p: Vec<char> = query.text.chars().map(f).collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i + p.len() <= t.len() {
            if t[i..i + p.len()].iter().map(|x| x.1).eq(p.iter().copied()) {
                let last = t[i + p.len() - 1];
                out.push((
                    t[i].0,
                    last.0 + text[last.0..].chars().next().unwrap().len_utf8(),
                ));
                i += p.len();
            } else {
                i += 1;
            }
        }
        out
    }

    /// S24：1,000 文字の検索語は素朴な全探索と一致する。
    #[test]
    fn s24_long_query() {
        let unit = "abc日本Xy";
        let query_text: String = unit.repeat(1_000 / unit.chars().count() + 1);
        let query_text: String = query_text.chars().take(QUERY_MAX_CHARS).collect();
        assert_eq!(query_text.chars().count(), 1_000);
        let mut text = String::from("先頭");
        for _ in 0..3 {
            text.push_str(&query_text);
            text.push_str("ab");
        }
        text.push_str(&query_text.to_uppercase());
        text.push_str(&query_text[..query_text.len() - 1]);
        for cs in [true, false] {
            let query = q(&query_text, cs);
            let m = find(&text, &query, None);
            assert_eq!(pairs(&m), naive(&text, &query), "S24 cs={cs}");
            assert_eq!(m.ranges.len(), if cs { 3 } else { 4 }, "S24 count cs={cs}");
        }
    }

    /// S25：乱数の本文・検索語で素朴な照合と一致する（SC-004）。チャンクの切り方でも同じ。
    #[test]
    fn s25_random_matches_naive() {
        const ALPHABET: &[char] = &[
            'a', 'A', 'b', 'B', 'k', 'K', '\u{212A}', ' ', '\n', 'é', 'É', '日', '本', '語', 'の',
            '\u{301}', 'ß', 'İ', 'ａ', 'Ａ',
        ];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for case in 0..2_000 {
            let target = 1 + rng.below(5_000);
            // 小さな字種で一致が起きやすい本文と、全字種の本文を混ぜる
            let width = if case % 2 == 0 { 4 } else { ALPHABET.len() };
            let mut text = String::new();
            while text.len() < target {
                let c = ALPHABET[rng.below(width)];
                if text.len() + c.len_utf8() > 5_000 {
                    break;
                }
                text.push(c);
            }
            if text.is_empty() {
                text.push('a');
            }
            let qlen = 1 + rng.below(8);
            let query_text: String = if rng.below(2) == 0 {
                let chars: Vec<char> = text.chars().collect();
                let from = rng.below(chars.len());
                chars[from..].iter().take(qlen).collect()
            } else {
                (0..qlen).map(|_| ALPHABET[rng.below(width)]).collect()
            };
            for cs in [true, false] {
                let query = q(&query_text, cs);
                let want = naive(&text, &query);
                let m = find(&text, &query, None);
                assert_eq!(pairs(&m), want, "S25 case={case} cs={cs} q={query_text:?}");
                let n = 1 + rng.below(64);
                let chunked =
                    find_all(chunks_of(&text, n).into_iter(), &query, None, None).unwrap();
                assert_eq!(chunked, m, "S25 chunked case={case} n={n}");
            }
        }
    }

    /// S26：`aaaa…ab` で `a`×50＋`b` を探しても時間が線形（最悪計算量の確認）。
    /// 10 ms の制限はリリースの値。デバッグビルドは最適化されないので、同じ形で桁違いの入力
    /// （検索語 1,000 文字・本文 1 MB：素朴な照合なら 10⁹ 回の比較）を 1 秒以内、で線形であることを確かめる。
    #[test]
    fn s26_linear_time() {
        let mut text = "a".repeat(99_999);
        text.push('b');
        let query = q(&format!("{}b", "a".repeat(50)), true);
        let t = Instant::now();
        let m = find(&text, &query, None);
        let took = t.elapsed();
        assert_eq!(pairs(&m), vec![(99_999 - 50, 100_000)], "S26");
        if !cfg!(debug_assertions) {
            assert!(took.as_millis() <= 10, "S26 took {took:?}");
        }

        let mut big = "a".repeat(999_999);
        big.push('b');
        let query = q(&format!("{}b", "a".repeat(1_000)), true);
        let t = Instant::now();
        let m = find(&big, &query, None);
        let took = t.elapsed();
        assert_eq!(pairs(&m), vec![(999_999 - 1_000, 1_000_000)], "S26 big");
        assert!(took.as_secs_f64() < 1.0, "S26 big took {took:?}");
        // 区別なしの経路も線形
        let t = Instant::now();
        let m = find(&big, &q(&format!("{}B", "a".repeat(1_000)), false), None);
        assert_eq!(m.ranges.len(), 1, "S26 fold");
        assert!(
            t.elapsed().as_secs_f64() < 2.0,
            "S26 fold took {:?}",
            t.elapsed()
        );
    }

    // ---- N01〜N16 ----------------------------------------------------------------

    fn matches_of(v: &[(u32, u32)], truncated: bool) -> Matches {
        Matches {
            ranges: v
                .iter()
                .map(|&(start, end)| MatchRange { start, end })
                .collect(),
            truncated,
        }
    }

    fn state_with(v: &[(u32, u32)], at: usize) -> FindState {
        let mut s = FindState::new(q("foo", false));
        s.set_result(matches_of(v, false), (1, 1), at);
        s
    }

    const THREE: &[(u32, u32)] = &[(0, 3), (4, 7), (8, 11)];

    #[test]
    fn n01_to_n03_set_result_picks_first_at_or_after() {
        assert_eq!(state_with(THREE, 5).current, Some(2), "N01");
        assert_eq!(state_with(THREE, 4).current, Some(1), "N02");
        assert_eq!(state_with(THREE, 20).current, Some(0), "N03");
        assert_eq!(state_with(THREE, 0).current, Some(0));
        let s = state_with(THREE, 5);
        assert_eq!(s.key, Some((1, 1)));
        assert_eq!(s.current_range(), Some(8..11));
        assert_eq!(s.first_at_or_after(1), Some(1));
        assert_eq!(s.first_at_or_after(12), Some(0));
    }

    #[test]
    fn n04_empty_result() {
        let mut s = FindState::new(q("foo", false));
        s.pending = true;
        s.set_result(Matches::default(), (1, 1), 0);
        assert_eq!(s.current, None, "N04");
        assert!(!s.pending);
        assert_eq!(s.count_label(), CountLabel::NoMatch, "N04");
        assert_eq!(s.first_at_or_after(0), None);
        assert_eq!(s.current_range(), None);
    }

    #[test]
    fn n05_to_n08_next_prev() {
        let mut s = state_with(THREE, 8);
        assert_eq!(s.current, Some(2));
        assert_eq!(s.next(), Some(0..3), "N05");
        assert_eq!(s.current, Some(0), "N05");
        assert_eq!(s.prev(), Some(8..11), "N06");
        assert_eq!(s.current, Some(2), "N06");
        assert_eq!(s.prev(), Some(4..7));
        assert_eq!(s.next(), Some(8..11));

        let mut e = FindState::new(q("foo", false));
        e.set_result(Matches::default(), (1, 1), 0);
        assert_eq!((e.next(), e.prev()), (None, None), "N07");

        // N08：打ち切った 100,000 件の中で折り返す
        let big: Vec<(u32, u32)> = (0..MATCH_LIMIT as u32)
            .map(|i| (i * 2, i * 2 + 1))
            .collect();
        let mut t = FindState::new(q("a", true));
        t.set_result(matches_of(&big, true), (1, 1), 0);
        t.current = Some(99_999);
        assert_eq!(t.next(), Some(0..1), "N08");
        assert_eq!(t.current, Some(0), "N08");
    }

    #[test]
    fn n09_to_n12_count_label() {
        let mut s = state_with(THREE, 4);
        assert_eq!(s.count_label(), CountLabel::Index { i: 2, n: 3 }, "N09");

        let big: Vec<(u32, u32)> = (0..MATCH_LIMIT as u32)
            .map(|i| (i * 2, i * 2 + 1))
            .collect();
        let mut t = FindState::new(q("a", true));
        t.set_result(matches_of(&big, true), (1, 1), 0);
        t.current = Some(4);
        assert_eq!(t.count_label(), CountLabel::IndexTruncated { i: 5 }, "N10");

        s.pending = true;
        assert_eq!(s.count_label(), CountLabel::Searching, "N11");

        s.query.text.clear();
        assert_eq!(s.count_label(), CountLabel::Empty, "N12");
        // 空の検索語は「検索中」より優先して何も表示しない
        assert_eq!(FindState::new(q("", true)).count_label(), CountLabel::Empty);
    }

    #[test]
    fn n13_to_n15_plan_replace_one() {
        // N13：選択 = 現在の一致
        let mut s = state_with(THREE, 4);
        assert_eq!(s.plan_replace_one(4..7), ReplaceStep::Replace(4..7), "N13");
        // 現在の一致と違う選択 → 選択するだけ
        assert_eq!(s.plan_replace_one(0..3), ReplaceStep::SelectOnly(0..3));
        // N14：カーソル 5、一致 [0..3, 8..11]
        let s14 = state_with(&[(0, 3), (8, 11)], 0);
        assert_eq!(
            s14.plan_replace_one(5..5),
            ReplaceStep::SelectOnly(8..11),
            "N14"
        );
        // カーソルが最後の一致より後ろなら先頭へ折り返す
        assert_eq!(s14.plan_replace_one(20..20), ReplaceStep::SelectOnly(0..3));
        // N15：一致なし
        s.matches = Matches::default();
        s.current = None;
        assert_eq!(s.plan_replace_one(0..0), ReplaceStep::Nothing, "N15");
        assert_eq!(s.plan_replace_one(4..7), ReplaceStep::Nothing, "N15");
    }

    #[test]
    fn n16_shift_after_replace() {
        let mut s = state_with(THREE, 4);
        s.shift_after_replace(4..7, 5);
        assert_eq!(pairs(&s.matches), vec![(0, 3), (10, 13)], "N16");
        assert_eq!(s.current_range(), Some(10..13), "N16");
        assert_eq!(s.key, Some((1, 1)));

        // 長さが縮む
        let mut s = state_with(THREE, 0);
        s.shift_after_replace(0..3, 1);
        assert_eq!(pairs(&s.matches), vec![(2, 5), (6, 9)]);
        assert_eq!(s.current_range(), Some(2..5));

        // 最後の一致を置換 → 次は先頭へ折り返す
        let mut s = state_with(THREE, 8);
        s.shift_after_replace(8..11, 0);
        assert_eq!(pairs(&s.matches), vec![(0, 3), (4, 7)]);
        assert_eq!(s.current_range(), Some(0..3));

        // 唯一の一致を置換 → 空
        let mut s = state_with(&[(4, 7)], 0);
        s.shift_after_replace(4..7, 3);
        assert!(s.matches.ranges.is_empty());
        assert_eq!(s.current, None);
    }
}
