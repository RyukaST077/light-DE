# Contract: core の検索・置換（`ulide_core::search`、`Buffer`・`EditCmd` の追加）

BRL-012 の判定ロジック（NFR-019 の対象）。下の表の各行を表駆動テストの 1 ケースにする（憲章 原則 IV、FR-027）。
型は data-model.md §1。本文はテストでは `Buffer::from_text`、チャンクの境界は `chunks_of(text, n)`（n バイトごとに切ったテスト用のチャンク列。UTF-8 の境界に丸める）でも同じ結果になることを確かめる。

## 1. 公開 API

```rust
pub fn fold(c: char) -> char;
pub fn find_all<'a>(chunks: impl Iterator<Item = &'a str>, q: &Query, limit: Option<usize>,
                    cancel: Option<&AtomicBool>) -> Option<Matches>;
impl FindState {
    pub fn new(query: Query) -> FindState;
    pub fn set_result(&mut self, m: Matches, key: (u32, u64), at: usize);
    pub fn next(&mut self) -> Option<Range<usize>>;
    pub fn prev(&mut self) -> Option<Range<usize>>;
    pub fn current_range(&self) -> Option<Range<usize>>;
    pub fn first_at_or_after(&self, pos: usize) -> Option<usize>;   // 無ければ先頭（折り返し）、空なら None
    pub fn plan_replace_one(&self, sel: Range<usize>) -> ReplaceStep;
    pub fn shift_after_replace(&mut self, replaced: Range<usize>, new_len: usize);
    pub fn count_label(&self) -> CountLabel;   // Empty | Searching | NoMatch | Index{i,n} | IndexTruncated{i}
}
```

## 2. `find_all`（S01〜S30）

| ID | 本文 | 検索語 | 区別 | limit | 期待（バイト範囲） |
| -- | -- | -- | -- | -- | -- |
| S01 | `Foo foo FOO` | `foo` | なし | — | `0..3, 4..7, 8..11`（AC-036 (1)） |
| S02 | 同上 | `foo` | あり | — | `4..7`（AC-036 (2)） |
| S03 | 同上 | `bar` | なし | — | 空（AC-036 (3)） |
| S04 | `abc` | （空） | なし | — | 空 |
| S05 | `aaa` | `aa` | あり | — | `0..2`（重ならない） |
| S06 | `aaaa` | `aa` | あり | — | `0..2, 2..4` |
| S07 | `abababc` | `ababc` | あり | — | `2..7`（KMP の失敗の戻り） |
| S08 | `a.b*c` | `.b*` | あり | — | `1..4`（正規表現ではない：ASM-044） |
| S09 | `x\ny` | `x\ny` は入力欄で作れない → 検索語 `y` | あり | — | `2..3`（改行は文字として通常どおり） |
| S10 | `日本語の日本` | `日本` | あり | — | `0..6, 12..18` |
| S11 | `ÄÖÜ äöü` | `äöü` | なし | — | `0..6, 7..13` |
| S12 | `Straße STRASSE` | `straße` | なし | — | `0..7`（ß→SS は扱わない：S-36） |
| S13 | `\u{212A}elvin` | `kelvin` | なし | — | `0..8`（K の記号 3 バイト。位置は元の本文） |
| S14 | `İi` | `i` | なし | — | `2..3`（İ は小文字が 2 文字になるので変換しない） |
| S15 | `ＡＢＣ ａｂｃ` | `ａｂｃ` | なし | — | `0..9, 10..19`（全角英字も単純変換） |
| S16 | `e\u{301}` | `e` | あり | — | `0..1`（書記素の途中も一致：M-18） |
| S17 | 1,000 バイトごとのチャンク境界に `needle` がまたがる本文 | `needle` | あり／なし | — | チャンクに切らない場合と同じ |
| S18 | 3 バイト文字の途中で切ったチャンク（`chunks_of` は境界に丸める） | 任意 | — | — | 同上 |
| S19 | `a` × 200,000 | `a` | あり | 100,000 | 100,000 件、`truncated = true` |
| S20 | 同上 | `a` | あり | なし | 200,000 件、`truncated = false`（すべて置換用：M-19） |
| S21 | `a` × 99,999 | `a` | あり | 100,000 | 99,999 件、`truncated = false` |
| S22 | `a` × 100,000 | `a` | あり | 100,000 | 100,000 件、`truncated = false`（ちょうどは打ち切りではない） |
| S23 | `ab` × 10⁶ | `ab` | あり | — | `cancel` を先に立てる → `None` |
| S24 | 任意 | 1,000 文字の検索語 | なし | — | 素朴な全探索と一致 |
| S25 | 乱数の本文（ASCII＋日本語＋結合文字、1〜5,000 バイト）× 2,000 通り | 乱数の検索語（本文の部分文字列か無関係、1〜8 文字） | 両方 | — | 素朴な照合（`fold` 後の文字列での左からの非重複探索）と一致（SC-004） |
| S26 | `aaaa…ab`（10⁵ バイト） | `a` × 50 ＋ `b` | あり | — | 1 件。時間が線形（10 ms 以内：最悪計算量の確認） |
| S27 | 空の本文 | `a` | あり | — | 空 |
| S28 | `FOO` | `FOO` | あり | — | `0..3` |
| S29 | `\tfoo` | `\tfoo` | あり | — | `0..4`（Tab は文字として扱う） |
| S30 | `fOo` | `FoO` | なし | — | `0..3` |

S26 の 10 ms は Release のテストで判定する。Debug では 1 MB・1,000 文字の検索語の検索が 1 秒（区別なし 2 秒）以内という粗い線形性の確認に置き換える（ASSUMPTION A-022）。

## 3. `FindState`（N01〜N16）

| ID | 前提 | 操作 | 期待 |
| -- | -- | -- | -- |
| N01 | 一致 `[0..3, 4..7, 8..11]` | `set_result(at=5)` | `current = 2`（`8..11`） |
| N02 | 同上 | `set_result(at=4)` | `current = 1`（start ≥ at） |
| N03 | 同上 | `set_result(at=20)` | `current = 0`（折り返し） |
| N04 | 空 | `set_result` | `current = None`、`count_label = NoMatch` |
| N05 | `current = 2` | `next()` | `0`（折り返し）、`0..3` を返す |
| N06 | `current = 0` | `prev()` | `2` |
| N07 | 空 | `next()`／`prev()` | `None` |
| N08 | 打ち切り 100,000 件、`current = 99,999` | `next()` | `0`（A-008） |
| N09 | 3 件・`current = 1` | `count_label` | `Index{i:2, n:3}`（表示 `2/3`） |
| N10 | 打ち切り・`current = 4` | `count_label` | `IndexTruncated{i:5}`（表示 `5/100,000+`） |
| N11 | `pending = true` | `count_label` | `Searching`（「検索中…」） |
| N12 | 検索語が空 | `count_label` | `Empty`（表示しない） |
| N13 | 選択 `4..7`＝現在の一致 | `plan_replace_one` | `Replace(4..7)` |
| N14 | 選択 `5..5`（カーソル）、一致 `[0..3, 8..11]` | `plan_replace_one` | `SelectOnly(8..11)`（カーソル以降の最初） |
| N15 | 一致なし | `plan_replace_one` | `Nothing` |
| N16 | 一致 `[0..3, 4..7, 8..11]`、`4..7` を長さ 5 で置換 | `shift_after_replace` | `[0..3, 10..13]`、`current` は置換した一致の次（`10..13`）を指す（仮の一覧：外側の一致は文字列が変わらないので残す） |

`count_label` の判定の順は「検索語が空 → `pending`（検索中）→ 一致なし → `{i}/{n}`／`{i}/100,000+`」（ASSUMPTION A-025）。

## 4. `Buffer::replace` と `EditCmd`（B01〜B14）

| ID | 前提 | コマンド | 期待 |
| -- | -- | -- | -- |
| B01 | `foo foo foo`、カーソル 0 | `ReplaceRanges([0..3], "bar")` | `bar foo foo`、カーソル 3、Undo 1 件、`changed = 0..1` |
| B02 | `foo foo foo` | `ReplaceRanges([0..3,4..7,8..11], "bar")` | `bar bar bar`、Undo 1 件（FR-013） |
| B03 | B02 の後 | `Undo` 1 回 | `foo foo foo`、選択は B02 の前（AC-037 後半） |
| B04 | B03 の後 | `Redo` | `bar bar bar` |
| B05 | `a a a` | `ReplaceRanges([0..1,2..3,4..5], "aa")` | `aa aa aa`（置換でできた文字列を再び置換しない：FR-014） |
| B06 | `foo` | `ReplaceRanges([0..3], "")` | 空（削除：FR-015） |
| B07 | 読み取り専用 | `ReplaceRanges(…)` | `Err(ReadOnly)`、内容・履歴・選択は不変（FR-016） |
| B08 | 任意 | `ReplaceRanges([], "x")` | 何もしない、Undo 0 件、`text_changed = false`（A-003） |
| B09 | `x foo y foo z`、カーソル 12（最後の `z` の前） | `ReplaceRanges([2..5, 8..11], "ab")` | カーソル 10（差 −1 × 2 でずらす：R-04） |
| B10 | `xfooy`、カーソル 2（範囲の中） | `ReplaceRanges([1..4], "Q")` | カーソル 2（置換後の直後） |
| B11 | 直前に文字入力（`Type` の操作が開いている） | `ReplaceRanges` → 文字入力 | 置換は独立した 1 操作、後の入力は別の操作 |
| B12 | 任意 | `Select{anchor:4, head:7}` | 選択 `4..7`、`text_changed = false`、Undo の開いた操作を閉じる（`seal`） |
| B13 | 読み取り専用 | `Select{…}` | 受け付ける（移動と同じ） |
| B14 | 長さ 5 | `Select{anchor:3, head:99}` | `head = 5` に丸める |

`Buffer::replace` は `apply`／`unapply` と往復すること（`replace` → `unapply` で元の内容・改行の内訳、`apply` で戻る）と、改行を含む範囲の置換で `eol_summary` が全体を数え直した値と一致することも確かめる（B15、B16）。
ランダムな本文・検索語・置換語で「すべて置換 → Undo」が元の内容の `content_hash` に戻ることを 500 通り確かめる（B17、SC-004）。

### 実装の注記（feature-implement）

- `EditCmd::Select` は文書の長さと文字の境界に丸める（書記素の境界には丸めない：ASSUMPTION A-023）。
- `Buffer::replace` は `remove` → `insert` で行い、`revision` は 2 進むことがある。`Edit.revision` は最後の値（ASSUMPTION A-024）。
- `EditCmd::ReplaceRanges` は、一致が 64 件以上で、先頭の一致から末尾の一致までが 1 件あたり 48 バイト以下なら、その区間を 1 つの `Edit` で置き換える（`DENSE_MIN`・`DENSE_BYTES`）。結果（内容・改行の内訳・選択・Undo／Redo）は 1 件ずつと同じ。テスト `dense_replace_all_matches_the_per_range_result`（ASSUMPTION A-030）。
