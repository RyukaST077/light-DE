# M-008 syntax

← FNC-020、FR-027、ADR-007、NFR-005、NFR-007、NFR-009 ／ 07 共通 §3.10（syntax_* の配色）、仮置き M-09 ／ → [M-004 buffer](M-004_buffer.md)、[M-030 ui_editor_view](M-030_ui_editor_view.md)、[M-035 ui_theme](M-035_ui_theme.md)

## 1. 概要
拡張子 `.rs` のファイルについて、キーワード・文字列リテラル・文字リテラル・コメント・数値リテラルを字句解析で見分け、行ごとの色分け情報を返す（FR-027）。それ以外のファイルはプレーンテキスト。手書きの字句解析器と「各行の開始状態」のキャッシュで、編集された行から状態が変わらなくなる行までだけを解析し直す（ADR-007）。解析は表示に必要な行だけを UI スレッドで行う。

## 2. パッケージ/配置
- **Package**：`ulide-core`
- **File**：`crates/core/src/syntax.rs`

## 3. 依存関係 (Dependencies)
- `buffer::Buffer`（M-004）：行の本文（`line_text`）
- 色は持たない。トークンの種類だけを返し、配色は M-035 が決める

## 4. 公開メソッド/関数定義
### 4.1 Highlighter::for_path
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| path | `Option<&Path>` | - | タブのパス。拡張子が `rs`（大文字小文字を区別しない）なら Rust、それ以外・新規タブはプレーン |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Highlighter` | `Plain` または `Rust { cache }` |

- 名前を付けて保存で拡張子が変わったら作り直す（M-010）。

### 4.2 Highlighter::invalidate
#### 概要
編集（`Edit`：M-004）を受けて、変更の始まった行以降のキャッシュを無効にする。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| first_line | `usize` | 〇 | 変更の始まった行 |
| line_delta | `isize` | 〇 | 増減した行数（キャッシュの配列を詰める・広げる） |

### 4.3 Highlighter::spans
#### 概要
1 行ぶんのトークン列を返す（描画時に表示行ごとに呼ぶ）。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| buf | `&Buffer` | 〇 | |
| line | `usize` | 〇 | 行番号 |
| budget | `&mut Budget` | 〇 | 今回の描画で使える解析時間（既定 4 ms） |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Option<SmallVec<[Span; 16]>>` | `Span { start_col_byte, len, kind }`。予算内に開始状態が求まらなければ `None`（その行はプレーンで描き、続きを後で解析する） |
#### 処理フロー/ロジック
1. `line` の開始状態が有効ならそれを使う。無効なら、手前で最後に有効な行から順に 1 行ずつ解析して開始状態を埋める（終了状態＝次の行の開始状態）。
2. 再解析した行の終了状態が、キャッシュに残っている次の行の開始状態と同じになったら、それ以降のキャッシュは有効のまま（伝播を止める）。
3. 予算を使い切ったら `None` を返し、M-030 が `PostMessageW` で続きの解析を予約する。続きは 1 回 4 ms ずつ、表示行が求まるまで行う（仮置き M-20: 10 MB のファイルの末尾へ飛んだ直後でも入力をふさがない（NFR-009）。表示範囲より後ろは解析しない）。

### 4.4 字句解析の規則（仮置き M-09）
| 種類 | 規則 |
| -- | -- |
| Keyword | `as async await break const continue crate dyn else enum extern false fn for gen if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while abstract become box do final macro override priv try typeof unsized virtual yield`。識別子として切り出した語が一致したとき。`r#` 付きの生識別子はキーワードにしない |
| String | `"…"`（`\` によるエスケープ、複数行可）、`b"…"`、`c"…"`、生文字列 `r#*"…"#*`・`br#*"…"#*`・`cr#*"…"#*`（`#` の数が一致する閉じ）。複数行にまたがる場合は行の状態で続きを表す |
| Char | `'x'`、`'\n'`、`'\u{1F600}'`、`b'x'`。`'` の後に識別子が続き、閉じの `'` が無ければライフタイム（Plain） |
| Comment | `//…`（行末まで、doc コメントを含む）、`/* … */`（ネスト可：深さを行の状態に持つ） |
| Number | 先頭が数字。`0x`・`0o`・`0b`、`_` 区切り、小数点・指数（`e`/`E`）、型接尾辞（`u8`〜`usize`、`i8`〜`isize`、`f32`、`f64`）。`1..2` の `..` は数値に含めない |
| Plain | 上記以外 |

- 1 行が 10,000 バイトを超える場合は、その行の解析を表示範囲に入る先頭 10,000 バイトまでにとどめ、残りは直前の状態の色で描く（03 §6.2 長い行）。

## 5. 内部構造 (Struct/Member)
```rust
pub enum Highlighter { Plain, Rust(RustCache) }

pub struct RustCache {
    start: Vec<LineState>,   // 各行の開始状態
    valid_upto: usize,       // この行まで start が有効
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LineState {
    Normal,
    BlockComment { depth: u16 },
    Str { kind: StrKind },               // 通常の文字列が行をまたいでいる
    RawStr { kind: StrKind, hashes: u16 },
}

pub enum StrKind { Plain, Byte, C }

#[derive(Clone, Copy)]
pub struct Span { pub start: u32, pub len: u32, pub kind: TokenKind }

pub enum TokenKind { Keyword, String, Char, Comment, Number, Plain }
```
- メモリ：開始状態は 1 行 4 バイト（S3 の 10 MB・約 20 万行で約 0.8 MB）。`Plain` のファイルはキャッシュを持たない。

### 5.1 実装の注記（単位 #6：specs/006-syntax-highlight）
- §4.2 `invalidate` の引数は `(first, end, delta, revision)`（`end`＝変更範囲の終わりの行（編集後・排他）、`revision`＝`Buffer::revision`）。内容の丸ごとの置き換え（`EditOutcome.changed == None`）は `reset(revision)`（R-03、A-007）。
- §4.3 `spans` は `spans(buf, line, &mut Budget, &mut Vec<Span>) -> bool`（呼び出し側の `Vec` に書く。false＝予算内に開始状態が求まらない。`SmallVec` は使わない：R-05、A-006）。予算は開始状態を求めるための行の解析にだけ使い、開始状態が分かった行そのものは必ず解析する。要求した行の終了状態は保存しない。
- §4.3 に `advance(buf, upto_line, &mut Budget) -> bool`（続きの解析）、`settle(buf, &mut Budget) -> Settle { Stopped | Changed(line) | Unknown }`（編集直後の境界だけの解析、1 ms：R-10、A-011）、`reset(revision)` を足す。`spans`・`advance`・`settle` は入口で `buf.revision()` を照合し、違えば `reset` する（R-04）。
- §4.3 手順 3：続きの予約は `PostMessageW(WM_APP_NOTIFY)`（`Window::waker`）。入力がキューに待っている間（`Window::input_pending`）だけ一度だけの `SetTimer(TIMER_SYNTAX = 3, 1 ms)` にする（R-11、A-010）。
- §5 `RustCache` は `start`・`valid`・`trusted`・`dirty_end`・`revision`（R-02）と再利用の作業領域。伝播の打ち切りは変更範囲の後ろ（`k + 1 >= dirty_end`）でだけ判定する。解析が途中で止まって穴がある状態で、`valid` より手前を編集したときは古い候補（`valid..trusted`）を捨てる（ランダム編集の性質テストで見つかった食い違いの修正：A-016）。
- 1 行 10,000 バイト超の行（§4.4）：先頭 10,000 バイト（文字境界に丸める）までを解析し、行の終わりの状態はその時点の状態（FR-013、A-003）。

## 6. エラーハンドリング
- 字句解析は入力のどんなバイト列（UTF-8 として正しい文字列）でも失敗しない。閉じられていない文字列・コメントはファイル末尾まで続くものとして扱う。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| — | 2026-11-30 | 単位 #6（specs/006-syntax-highlight）の実装に合わせて注記（§5.1：`invalidate` の引数、`spans` の形、`advance`・`settle`・`reset`、続きの予約とタイマー、`RustCache` の項目） | — |
