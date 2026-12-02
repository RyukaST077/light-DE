# Data Model: 構文ハイライト（単位 #6）

永続化するデータは無い。以下はすべて UI スレッドのメモリ上の状態。単位 #2〜#4 の data-model に **追加・変更** する部分だけを書く。
型の形は M-008 §5 に従い、違いは「設計書との差分」（plan.md）に挙げる。

## 1. 字句（ulide-core `syntax.rs`、M-008 §4.4・§5）

| 型 | 内容 | 規則 |
| -- | -- | -- |
| `TokenKind` | `Keyword`、`String`、`Char`、`Comment`、`Number`、`Plain` | `Copy, Eq, Debug`。色は持たない（M-035 が決める） |
| `Span` | `start: u32`、`len: u32`、`kind: TokenKind` | 行頭からのバッファのバイト位置（UTF-8 の文字境界）。1 行の中で昇順・重ならない。`Plain` の範囲は出さない（隙間が Plain） |
| `StrKind` | `Plain`、`Byte`、`C` | `"…"`／`b"…"`／`c"…"`（生文字列の `r`・`br`・`cr` も同じ 3 種） |
| `LineState` | `Normal`／`BlockComment { depth: u16 }`／`Str { kind: StrKind }`／`RawStr { kind: StrKind, hashes: u16 }` | `Copy, Eq`。**4 バイト**（`size_of` をテストで固定：FR-020）。`depth ≥ 1`。`depth`・`hashes` は 65,535 で飽和（Rust の生文字列の `#` は最大 255） |

### 1.1 状態遷移（1 行の解析 `lex_line`）

| 開始状態 | 行の中の出来事 | 終了状態 |
| -- | -- | -- |
| `Normal` | `/*` | `BlockComment{1}`（同じ行で閉じれば `Normal`） |
| `BlockComment{d}` | `/*` ／ `*/` | `{d+1}` ／ `d == 1` なら `Normal`、そうでなければ `{d-1}` |
| `Normal` | `"`・`b"`・`c"` が行末までに閉じない | `Str{kind}` |
| `Str{k}` | `\` の次の 1 文字は読み飛ばす。閉じの `"` | `Normal` |
| `Normal` | `r#…#"`・`br…`・`cr…`（`#` が n 個）が閉じない | `RawStr{k, n}` |
| `RawStr{k,n}` | `"` の後に `#` がちょうど n 個以上 | `Normal`（n 個で閉じ、残りの `#` は Plain） |
| 任意 | `//`（`Normal` のとき） | 行末までコメント。終了状態は `Normal` |
| 任意 | 行の 10,000 バイト目に達した | 解析をやめ、その時点の状態を終了状態とする。残りは状態に応じた 1 つの範囲（`BlockComment`→`Comment`、`Str`/`RawStr`→`String`、`Normal`→出さない）(A-003) |

- 行末の `'`・数値の途中・識別子の途中は行をまたがない（`Normal` に戻る）。
- 解析はどのバイト列でも失敗しない（`&str` なので UTF-8 は正しい：FR-009）。

### 1.2 トークンの規則（表駆動テストの正は contracts/core-syntax.md §3）

M-008 §4.4 の表と spec の FR-004〜FR-008、Clarifications（A-002〜A-005）のとおり。識別子の文字は R-13。

## 2. 行状態キャッシュ（ulide-core `syntax.rs`、M-008 §5：R-02）

| フィールド | 型 | 初期値 | 規則 |
| -- | -- | -- | -- |
| `start` | `Vec<LineState>` | `[Normal]`（行 0） | `start[i]`＝行 i の開始状態。解析した最も深い行＋1 までしか伸ばさない |
| `valid` | `usize` | 1 | `start[..valid]` は正しい |
| `trusted` | `usize` | 1 | `start[valid..trusted]` は打ち切りに使える候補（`valid == trusted` なら穴なし） |
| `dirty_end` | `usize` | 0 | 候補を計算した後に変わった行はすべて `dirty_end` より手前（R-02 の不変条件） |
| `revision` | `u64` | 作成時の `Buffer::revision` | R-04 の照合 |

| 操作 | 結果 |
| -- | -- |
| `invalidate(first, end, delta, revision)` | R-02 の手順。O(候補の数)（`splice`） |
| `reset(revision)` | `start = [Normal]`、`valid = trusted = 1`、`dirty_end = 0`（FR-016） |
| 行 k の開始状態を求める | `k < valid` ならそのまま。そうでなければ `valid - 1` 行目から k − 1 行目まで `lex_line` を当てる（予算を見ながら）。途中で R-02 の打ち切りが起きれば `valid = trusted` に飛ぶ |

メモリ：4 バイト × 解析した行数（S2 1,000 行で 4 KB、S3 20 万行で 0.8 MB：SC-007、FR-020）。

## 3. Highlighter（ulide-core `syntax.rs`、M-008 §4.1〜§4.3）

`enum Highlighter { Plain, Rust(RustCache) }`。

| 操作 | `Plain` | `Rust` |
| -- | -- | -- |
| `for_path(Option<&Path>, revision)` | 拡張子が `rs`（ASCII の大文字小文字を区別しない）以外・`None` | 拡張子が `rs` |
| `is_rust()` | false | true |
| `invalidate(first, end, delta, revision)`／`reset(revision)` | 何もしない | §2 |
| `spans(buf, line, &mut Budget, &mut Vec<Span>) -> bool` | `out` を空にして true | 開始状態が予算内に求まれば `lex_line` の結果を `out` に入れて true。求まらなければ `out` を空にして false |
| `advance(buf, upto_line, &mut Budget) -> bool` | true | `upto_line` の開始状態まで求める。求まれば true |
| `settle(buf, &mut Budget) -> Settle` | `Stopped` | R-10 |

`Settle = Stopped | Changed(usize) | Unknown`。

### 3.1 予算

`Budget { deadline: Option<Instant>, lines_left: u32, since_check: u32 }`。`time(d)`・`lines(n)`・`unlimited()`。`spend_line(bytes) -> bool`（false＝使い切った）。時刻の確認は 32 行または 64 KB ごと（R-06）。

## 4. Tab への追加（ulide-core `tabs.rs`、M-010 §5：R-12）

| フィールド | 型 | 新規 | 開いた後 | 別名保存の後 | 上書き保存の後 |
| -- | -- | -- | -- | -- | -- |
| `highlighter` | `Highlighter` | `Plain` | `for_path(Some(path))` | 新旧のパスで `is_rust` が変わったときだけ `for_path(Some(new))`（FR-002） | 変えない（US4-3） |

- 内容を丸ごと置き換える経路（開き直し、外部変更の反映：単位 #10）は新しい `Highlighter` にする（FR-016）。
- 読み取り専用でも色分けする（Edge）。
- 別名保存の作り直しは `Tab::on_saved(..) -> bool`（作り直したら true）で行い、app はアクティブなタブなら `EditorView::set_highlighter_changed` を呼ぶ（`file_flow.rs` は変えない：A-019）。

## 5. EditorView への追加（ulide-ui `editor_view.rs`、M-030 §4.1）

| フィールド | 型 | 初期値 | 規則 |
| -- | -- | -- | -- |
| `spans_buf` | `Vec<Span>` | 空 | `paint` で行ごとに再利用 |
| `runs_buf` | `Vec<ColorRun>` | 空 | 同上 |
| `syntax_pending` | `Option<(usize, usize)>` | None | 予算切れでプレーンで描いた行の範囲（含む）。Some の間だけ続きを予約している（R-11） |
| `syntax_timer` | `bool` | false | `TIMER_SYNTAX` を動かしているか |

| 操作 | 内容 |
| -- | -- |
| `paint(.., hl: &mut Highlighter, ..)` | 1 回の描画で `Budget::time(4 ms)` を 1 つ使う。行ごとに `spans` → `color_runs`（R-09）→ `draw_shaped(.., theme.fg, &runs)`。false の行はプレーンで描き `syntax_pending` に足す。描画の終わりに `syntax_pending` が新しく Some になったら予約する |
| `after_edit_syntax(hl, ed, out, win)` | `out.text_changed` のとき：`changed == None` → `hl.reset`、それ以外 → `hl.invalidate(ch.start, ch.end, out.lines_delta, rev)` → `hl.settle(Budget::time(1 ms))` → `Stopped` 以外なら該当行から表示の下端までを無効化（R-10） |
| `schedule_syntax(win)` | `paint` の直後に呼ぶ（`paint` は `Window` を受け取らない）。`syntax_pending` が Some で未予約なら、`waker().wake()`（入力待ちなら `set_timer(TIMER_SYNTAX, 1)`）を 1 回（A-019） |
| `continue_syntax(hl, ed, win)` | R-11 の 1 回分。`syntax_pending` が None なら何もしない |
| `on_syntax_timer(id, hl, ed, win)` | `TIMER_SYNTAX` のとき `kill_timer` → `continue_syntax`（`on_timer` は `Highlighter` を受け取らないので別の入口：A-019） |
| `set_highlighter_changed(win)` | タブの切り替え・別名保存で `Highlighter` が替わったとき：本文の領域を無効化し、`syntax_pending` を捨てる |

### 5.1 TokenKind → 色（ulide-ui `theme.rs`、M-035）

| TokenKind | 色 |
| -- | -- |
| Keyword | `syntax_keyword` |
| String | `syntax_string` |
| Char | `syntax_char` |
| Comment | `syntax_comment` |
| Number | `syntax_number` |
| Plain | 範囲を作らない（`fg`） |

値は 00_Screen_Common §3.10（ライト `#0000FF`・`#A31515`・`#811F3F`・`#008000`・`#098658`、ダーク `#569CD6`・`#CE9178`・`#D7BA7D`・`#6A9955`・`#B5CEA8`）。既に `Theme` にある（単位 #1）。

## 6. 描画（ulide-platform-win32、M-022 §4.3：R-08）

| 型・項目 | 内容 |
| -- | -- |
| `IColorEffect`（`#[interface]`） | `fn color(&self) -> u32`（`COLORREF` の値） |
| `ColorEffect`（`#[implement(IColorEffect)]`） | `color: u32` |
| `GdiRenderer.effects` | `Vec<(u32, IColorEffect)>`（線形探索、≤ 10 個）。テーマ変更・メモリ DC の作り直しでは捨てない（色が同じなら同じオブジェクト） |
| レイアウトのキャッシュ項目への追加 | `runs_hash: u64`（最後に `SetDrawingEffect` した `ColorRun` 列の FNV-1a。初期値＝空の列のハッシュ） |

`ColorRun { from, to, color }`（単位 #2 で定義済み、表示用テキストの UTF-8 範囲）は変えない。`FakeRenderer`（ulide-platform `fake`）は `draw_shaped` の記録に `runs` を足す（ui のテスト用）。
