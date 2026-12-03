# M-018 grid

← FNC-030、FNC-031、SCR-001、IF-001、IF-003、FR-054〜057、BRL-008、BRL-014、EX-027、03 §6.2（ターミナル） ／ → [M-017 vt](M-017_vt.md)、[M-019 session](M-019_session.md)、[M-032 ui_terminal_view](M-032_ui_terminal_view.md)

## 1. 概要
ターミナルの画面（表示中の行のセル配列）とスクロールバック（最大 10,000 行、圧縮表現）を持つ。変更のあった行を記録して、描画（M-032）が必要な行だけを描けるようにする。選択範囲のテキストを取り出す（コピー：FR-056）。
- 単位 #12 の注記（specs/013-integrated-terminal、A-010、A-027）：行は 1 本のバイト列（`PackedLine`：セル 8 バイト＋結合文字の表）で持ち、行ごとに通し番号（`line_id`）を付ける。選択は `GridPos { line_id, col }` で持ち、スクロールしても内容と一緒に動く。属性の切り替えは 1 行 32 まで。表示の上限は 1,000 桁 × 500 行。**スクロールバック 10,000 行は画面の行とは別に数える**（画面から押し出された行だけが入る。`seq 15000` の後に表示を最古まで戻したときの先頭の行は `15000 −（10,000 ＋ 画面内の位置）`：E252）。行末は見えない空白だけを詰め、折り返しの埋め草は `WRAP_PAD` の印で区別する。`visible_lines` は `visible_rows(view_offset) -> Vec<RowView>`、`take_dirty` は `DirtyRows` を返す。**スクロールバックの行の中身は行ごとに確保せず、大きな塊（最初 64 KiB、以降 1 MiB）に続けて詰める**（`crates/term/src/scrollback.rs`）。古い行から捨てるので塊は先頭から空になり、空いた塊はまるごと解放する（1 万個の小さな確保は解放してもヒープが作業領域に残り、閉じた後にメモリが戻らなかった：SC-007・TM6）。行の表の容量も 10,000 で止める。

## 2. パッケージ/配置
- **Package**: `ulide-term`
- **File**: `crates/term/src/grid.rs`

## 3. 依存関係
- `unicode-segmentation`（結合文字の扱いは M-017 から）
- なし（OS 非依存）

## 4. 公開メソッド/関数定義
### 4.1 `Grid::new(cols, rows) -> Grid`
`cols ≥ 20`、`rows ≥ 2`（仮置き S-28）。

### 4.2 `put_char(c, attr) / newline() / carriage_return() / erase_*() / move_cursor(…)`
M-017 から呼ぶ編集操作。行末を超える文字は次の行へ自動改行する（行に `wrapped=true` を付ける）。全角文字が行末の 1 セルに収まらない場合は空白を置いて次の行へ。

### 4.3 `scroll_up()`
最上行をスクロールバックへ押し出す。
1. 行を圧縮表現（UTF-8 テキスト＋属性のランレングス列：03 §6.2）に変換して `scrollback` の末尾へ追加。
2. 10,000 行を超えたら先頭（最も古い行）から捨てる（BRL-008、EX-027）。リングバッファで O(1)。
3. 表示位置がスクロールバック内（利用者が遡っている）の場合は、表示している行がずれないよう `view_offset` を 1 増やす（SCR-001 §4.5）。

### 4.4 `resize(cols, rows)`
リフローしない（仮置き M-08）：桁が減った行は切り詰め、増えた行は空白で埋める。行が減ったら上の行をスクロールバックへ押し出し（カーソル行が残るように）、増えたらスクロールバックからは戻さず下に空行を足す。カーソルは範囲内に収める。全行を変更ありにする。

### 4.5 `take_dirty() -> DirtyRange`
前回の取得以降に変更された行の範囲（表示行の番号）を返して消す。M-019 の読み取りスレッドが 16 ms ごとの通知に使う（仮置き I-07）。

### 4.6 `visible_lines(view_offset) -> impl Iterator<Item = LineView>`
描画用。`view_offset = 0` が最新の画面、正の値はスクロールバックを遡った位置。圧縮行は表示時だけ展開する。

### 4.7 `selection_text(sel) -> String`
選択範囲（行単位の連続選択：SCR-001 §2.4）の文字列。各行の末尾の空白を除き、`wrapped=true` の行は改行を入れずにつなぐ。行の区切りは LF で返し、CRLF への変換は M-024 が行う（仮置き I-11）。

### 4.8 `word_at(pos) -> Range`
ダブルクリックの単語選択。空白・記号（`()[]{}<>"'` と ASCII 制御文字）で区切る（仮置き M-35: パスや URL をひとまとまりで選べるよう、`\ / . : - _` は単語の一部とする）。

### 4.9 `clear_scrollback()`
CSI `3J`、および「ターミナルを閉じる」時の破棄。

## 5. 内部構造
```rust
pub struct Grid {
    cols: u16, rows: u16,
    lines: Vec<Line>,                    // 表示中の rows 行
    cursor: Cursor,
    attr: Attr,                          // 現在の SGR
    scrollback: Ring<PackedLine>,        // 最大 10_000
    view_offset: usize,
    dirty: DirtyRange,
}
pub struct Line { cells: Vec<Cell>, wrapped: bool }
pub struct Cell { ch: char, extra: Option<Box<str>>, attr_id: u16, wide: WideFlag }   // extra は結合文字
pub struct PackedLine { text: Box<str>, runs: Box<[(u16, Attr)]>, wrapped: bool }      // 1 行約 150 バイト
const SCROLLBACK_MAX: usize = 10_000;
```
- 属性は `attr_id` で表の添字にし、セルを小さく保つ（属性表は画面ごとに最大 4,096 種、超えたら最も使われていないものを既定色に戻す）（仮置き M-36: 24 ビット色を多用する出力でもメモリを一定に保つ）。

## 6. エラーハンドリング
- 失敗する操作は無い。範囲外の座標は端に丸める。
- メモリの上限：画面のセル（例 200 × 60）＋スクロールバック約 1.5 MB（03 §6.2、NFR-008）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-12-03 | 単位 #12：行の表現・通し番号・上限、スクロールバックは画面の行と別（A-010・A-027） | — |
