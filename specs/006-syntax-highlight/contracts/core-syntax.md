# Contract: ulide-core `syntax`（M-008）と ui の色分けの約束

`crates/core/src/syntax.rs`（`pub mod syntax;` を `lib.rs` に追加）。`#![forbid(unsafe_code)]` のまま、依存は std と `ulide-core::buffer` だけ。
表（§3〜§5）は表駆動テストの正で、テストの ID（L・C・V）はこの表の行と 1 対 1 に対応させる。

## 1. 公開 API

```rust
pub enum TokenKind { Keyword, String, Char, Comment, Number, Plain }
pub struct Span { pub start: u32, pub len: u32, pub kind: TokenKind }
pub enum StrKind { Plain, Byte, C }
pub enum LineState { Normal, BlockComment { depth: u16 }, Str { kind: StrKind }, RawStr { kind: StrKind, hashes: u16 } }

/// 1 行の解析（純関数）。`text` は改行を含まない行の本文。`out` は空にしてから書く。
pub fn lex_line(text: &str, start: LineState, out: &mut Vec<Span>) -> LineState;
/// 1 行の解析の上限（バイト）。M-008 §4.4、03 §6.2。
pub const LEX_LIMIT: usize = 10_000;

pub struct Budget { /* data-model §3.1 */ }
impl Budget {
    pub fn time(d: std::time::Duration) -> Self;
    pub fn lines(n: u32) -> Self;
    pub fn unlimited() -> Self;
}

pub enum Settle { Stopped, Changed(usize), Unknown }

pub enum Highlighter { Plain, Rust(RustCache) }
impl Highlighter {
    pub fn for_path(path: Option<&std::path::Path>, revision: u64) -> Self;
    pub fn is_rust(&self) -> bool;
    pub fn reset(&mut self, revision: u64);
    /// `first..end`＝編集後の変わった行（`EditOutcome::changed`）、`delta`＝`EditOutcome::lines_delta`。
    pub fn invalidate(&mut self, first: usize, end: usize, delta: isize, revision: u64);
    /// false＝予算内に開始状態が求まらない（`out` は空）。
    pub fn spans(&mut self, buf: &Buffer, line: usize, budget: &mut Budget, out: &mut Vec<Span>) -> bool;
    /// `upto_line` の開始状態まで求める。true＝求まった。
    pub fn advance(&mut self, buf: &Buffer, upto_line: usize, budget: &mut Budget) -> bool;
    /// `invalidate` の直後に、変わった行と次の行の境界だけを解析する（R-10）。
    pub fn settle(&mut self, buf: &Buffer, budget: &mut Budget) -> Settle;
}
```

- `spans`・`advance`・`settle` は入口で `buf.revision()` を照合し、違えば `reset` してから行う（R-04）。
- 予算は「開始状態を求めるための行の解析」にだけ使う。開始状態が分かった行は `spans` が必ず解析し、その終了状態は保存しない（C01）。`settle` は変更範囲の後ろに候補が無ければ `Stopped`、入口の revision の照合で `reset` したら `Unknown`（A-018）。
- `lex_line` の 10,000 バイトの打ち切りは文字境界に合わせる（10,000 バイト目が文字の途中なら、その文字の先頭まで）。

## 2. for_path（FR-001、M-008 §4.1）

| ID | パス | 結果 |
| -- | -- | -- |
| P01 | `None`（新規タブ） | Plain |
| P02 | `C:\a\main.rs` | Rust |
| P03 | `C:\a\MAIN.RS`／`x.Rs` | Rust |
| P04 | `x.txt`／`x.rs.txt`／`x.rsx`／`x`（拡張子なし）／`.rs`（名前が `.rs` だけ：拡張子なし扱い） | Plain |
| P05 | `C:\a.rs\x.txt`（フォルダ名だけが .rs） | Plain |

## 3. 字句の規則（FR-003〜FR-009、A-002〜A-005）

表記：`K`=Keyword、`S`=String、`C`=Char、`M`=Comment（コメント）、`N`=Number、空欄＝Plain。入力は 1 行、開始状態 `Normal`、期待は範囲（バイト）と終了状態。

| ID | 入力 | 期待 |
| -- | -- | -- |
| L01 | `fn main() {}` | `fn`=K。終了 Normal |
| L02 | M-008 §4.4 の全キーワード（`as` … `yield`、`true`・`false`・`Self`・`self`）を空白区切りで | すべて K |
| L03 | `fnord _fn fn_ Fn SELF` | すべて Plain（完全一致だけ） |
| L04 | `union macro_rules raw safe` | すべて Plain（A-002） |
| L05 | `r#fn r#match` | Plain（生識別子） |
| L06 | `let s = "a\"b";` | `let`=K、`"a\"b"`=S |
| L07 | `b"x" c"y" br"z" cr#"w"#` | 4 つとも S（接頭辞・`#` を含む：A-004） |
| L08 | `r##"a"#b"##;` | `r##"a"#b"##`=S（`"#` では閉じない） |
| L09 | `"{}\n"` | 全体 1 つの S（A-004） |
| L10 | `'a' '\n' '\'' '\u{1F600}' b'x' '''` | 6 つとも C |
| L11 | `fn f<'a>(x: &'a str) -> &'static str` | `'a`・`'static` は Plain。`fn`=K、`str` は Plain |
| L12 | `'label: loop { break 'label; }` | `'label` は Plain、`loop`・`break`=K |
| L13 | `// doc` ／ `/// doc` ／ `//! x` | 行全体 M。終了 Normal |
| L14 | `a /* b */ c` | `/* b */`=M |
| L15 | `/* /* */ still */ x` | `/* /* */ still */`=M、`x` Plain |
| L16 | `0xFF_u8 1e10 1.5f32 0b1010 0o7 1_000 2.5E-3` | すべて全体が N |
| L17 | `1..2` ／ `1..=2` | `1`・`2`=N、`..`・`..=` Plain |
| L18 | `1.foo()` ／ `t.0` ／ `1.` | `1`=N（`.foo` 含まない）／`0`=N ／`1`=N（`.` は含まない：A-005） |
| L19 | `x1 a2b` | Plain（数字で始まらない語） |
| L20 | `"abc` | `"abc`=S。終了 `Str{Plain}` |
| L21 | `/* abc` ／ `/* /* x */` | M。終了 `BlockComment{1}` ／ `BlockComment{1}` |
| L22 | `r#"abc` ／ `br##"x` | S。終了 `RawStr{Plain,1}` ／ `RawStr{Byte,2}` |
| L23 | `"\␀"`（文字列内の NUL）、`/*\u{7F}*/` | S ／ M（制御文字も含めて 1 範囲：FR-011） |
| L24 | 空行 | 範囲なし、終了＝開始状態のまま（`Normal`／`BlockComment{2}`／`Str`） |
| L25 | `日本語 fn 変数 = "値";` | `fn`=K、`"値"`=S。範囲は UTF-8 の文字境界 |
| L26 | `'あ'` ／ `'あ` | C ／ Plain（ライフタイム扱い） |
| L27 | `\` だけ・`'` だけ・`"` だけ・`r#` だけ・`0x` だけ・`/` だけ | 失敗しない。`"`→S（終了 Str）、`0x`→N、他は Plain |
| L28 | 12,000 バイトの行：先頭 9,998 バイトが `a`、その後 `/*` と `xxxx…` | 10,000 バイトまでで `/*` から M、10,000 バイト以降は同じ M の色の範囲、終了 `BlockComment{1}` |
| L29 | 12,000 バイトの行：`a` × 10,005 の後に `/*` | 10,000 以降は範囲なし、終了 Normal（打ち切りの後の `/*` は無視：A-003） |
| L30 | `size_of::<LineState>()` | 4 |

### 3.1 複数行の状態（開始状態が Normal 以外）

| ID | 開始状態 | 入力 | 期待 |
| -- | -- | -- | -- |
| L40 | `Str{Plain}` | `abc" fn` | `abc"`=S、`fn`=K、終了 Normal |
| L41 | `Str{Plain}` | `a\" b` | 全体 S、終了 `Str` |
| L42 | `BlockComment{2}` | `*/ x */ fn` | `*/ x */`=M、`fn`=K、終了 Normal |
| L43 | `BlockComment{1}` | `/* */` | 全体 M、終了 `BlockComment{1}` |
| L44 | `RawStr{Plain,2}` | `"# "## fn` | `"# "##`=S、`fn`=K |
| L45 | `RawStr{C,1}` | `""#` | `""#`=S、終了 Normal |

## 4. キャッシュの追従（FR-014〜FR-017、R-02〜R-04、R-10）

| ID | 手順 | 期待 |
| -- | -- | -- |
| C01 | 100 行の .rs、`spans(line 50)` | `start.len() == 51`（行 50 より後ろを解析しない：FR-017） |
| C02 | C01 の後、行 10 に `/*` を挿入（delta 0）→ `spans(50)` | 行 11〜50 が M。基準と一致 |
| C03 | C02 の後、行 20 に `*/` を挿入 → `spans(50)` | 行 21〜50 が元の色。行 22 で打ち切り（解析した行数が 13 以下：計測用のカウンタ）。実装のテストは C02 の解析を挟まずに行 10 の `/*` と行 21 の `*/` を続けて入れてから `spans(50)`（C02 の解析は候補を上書きするので、その後の `*/` では打ち切りの機会が無い。その順序は正しさだけを `c03b` で確かめる：A-017） |
| C04 | 打ち切りの回数：行 30 の `fn` を `fx` に変更 → `settle` | `Stopped`。解析した行は 1 行 |
| C05 | 行 30 に `"`（閉じない）→ `settle` | `Changed(31)` |
| C06 | 行 5 に 3 行挿入 → 行 40 に 2 行削除 →（解析せずに）`spans(60)` | 基準と一致（穴の合成：R-02） |
| C07 | 行数が変わらない 3 行の置き換え（delta 0、`5..8`）で、行 5 の終了状態だけが偶然同じになる内容 | 基準と一致（変更範囲の内側では打ち切らない：R-03） |
| C08 | `invalidate` を呼ばずに内容を変える → `spans` | revision の照合で `reset` され、基準と一致（R-04） |
| C09 | `reset` | `start == [Normal]`、`valid == 1` |
| C10 | 20 万行、`Budget::lines(1000)` で `spans(199_999)` | false。`advance` を繰り返すと 200 回目までに true（予算の分割：FR-018） |
| C11 | 未解析の行より後ろの行の編集（`first >= start.len()`） | キャッシュは変わらない |
| C12 | `Plain` の `spans` | 範囲なし・true。`size_of` の追加の確保なし（FR-020） |
| V01 | ランダム編集（R-07）1,000 列 × 50 回 | 全行の開始状態とトークンが `full_states` と一致（SC-003） |

## 5. ui の約束（ulide-ui、M-030 §4.1、R-09〜R-11）

| ID | 条件 | 期待（`FakeRenderer` の記録・`FakeWindow` の呼び出し） |
| -- | -- | -- |
| V10 | .rs のタブの描画 | `draw_shaped` の `default`＝`fg`、`runs` に 5 種類の色（§5.1 の対応）。`Plain` の範囲は無い |
| V11 | Plain のタブ | `runs` が常に空（単位 #2 と同じ呼び出し） |
| V12 | 制御文字を含む文字列 `"a\0b"` | `runs` の S の範囲が記号（3 バイト）を含む（表示用テキストの位置） |
| V13 | 4,096 バイトを超える行（窓） | `runs` が窓の内側に切り詰められ、窓の先頭からの相対位置 |
| V14 | 選択範囲の上の .rs の行 | 背景は `selection`、`runs` は選択なしと同じ（A-001） |
| V15 | 行頭に `/*` を入力（`apply` → `after_edit_syntax`） | その行から表示の下端までの矩形が無効化される。`apply` がその行を無効化し、`after_edit_syntax` は `Settle::Changed(N+1)` で次の行から下端まで（`Unknown` ならその行から）を足す（A-019） |
| V16 | `fn` の途中に 1 文字入力 | 無効化はその行だけ（単位 #2 と同じ） |
| V17 | 予算 0 行（`Budget::lines(0)` を注入）で描画 | 該当行が `runs` 空、`waker().wake()` が 1 回。`notified` → `continue_syntax` で該当行が無効化され、`syntax_pending == None`。続きの予約は 0 回 |
| V18 | V17 で `input_pending() == true` | `wake` ではなく `set_timer(TIMER_SYNTAX, 1)`。`timer(TIMER_SYNTAX)` で `kill_timer` → 続き |
| V19 | 予約が終わった後のアイドル | `wake`・`set_timer`・`invalidate` の呼び出し 0 回（FR-019） |
| V20 | テーマを切り替えた後の描画 | `runs` の色が新しいテーマの値（FR-012） |
| V21 | 別名保存で `.txt` → `.rs` ／ `.rs` → `.txt` ／ `.rs` → `.rs`（別名） | 本文が無効化され、Rust ／ Plain ／ 解析の結果を残す（FR-002） |
| V22 | 上書き保存 | `Highlighter` は同じもの（作り直さない：US4-3） |
