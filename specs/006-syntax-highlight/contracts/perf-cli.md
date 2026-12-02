# Contract: ulide-perf への追加（構文ハイライトの E2E と測定）

単位 #1〜#5 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON を標準出力、終了コード 0＝合格／1＝不合格／2＝測定失敗、測定中は触らない、テスト用ファイルは `target/ulide-perf/data/`）は同じ。
ファイルを開くのは単位 #3 の `ULIDE_PERF_OPEN=<file>` と名前付きイベント `X.opened`、または Ctrl+O のダイアログ操作（単位 #3 の E2E と同じ）。

## 1. 準備ファイル（`ulide-perf` が生成）

| 名前 | 内容 |
| -- | -- |
| `ac035.rs` ／ `ac035.txt` | 同じ内容 9 行（LF）。1 行目 `fn main() {`、2 行目 `    let s = "abc";`、3 行目 `    let c = 'x';`、4 行目 `    // comment`、5 行目 `    let n = 12345;`、6 行目 `}`、7〜9 行目 空・`/* a`・`b */`。各トークンの行・列は固定（画素を調べる位置） |
| `caps/AC035.RS` | `ac035.rs` のコピー（大文字の拡張子：US1-3）。大文字小文字を区別しないファイルシステムで `ac035.rs` とぶつからないよう `data/caps/` に置く（A-020） |
| `edit_base.rs` | 40 行の Rust（各行 `let vNN = NN; // cNN` 形式。キーワード・数値・コメントが全行にある） |
| `s2_1000.rs` | S2 相当：1,000 行、Rust のコード（関数・文字列・コメント・数値・ブロックコメントを周期的に含む、平均 40 バイト/行。種を固定した生成） |
| `s3_10mb.rs` | 10,000,000 バイト、LF、`s2_1000.rs` の規則の繰り返し（約 20 万行）。100 行ごとに複数行のブロックコメント・複数行の文字列を含む |
| `long_line.rs` | 1 行目が 20,001 バイト（`let a = "` ＋ `x` × 19,990 ＋ `";`）、2 行目 `fn x() {}` |

## 2. `ulide-perf e2e --only syntax`（E100〜E114）

画素の判定：トークンの文字の位置（`probe` の `x_of` と行の y から求める矩形）の中で、`fg` 以外のいちばん多い色が期待の色に最も近い（各色との距離で最小）こと。プレーンの判定は「矩形の中の文字の画素が `fg` に最も近い」。ClearType の色にじみは許容（単位 #2 の `TOL` と同じ）。

| ID | 手順 | 期待 | 対応 |
| -- | -- | -- | -- |
| E100 | `ac035.rs` を開く（ライト） | `fn`=keyword、`"abc"`=string、`'x'`=char、`// comment`=comment、`12345`=number、8・9 行目=comment、`main`・`s`=fg | AC-035 前半、US1-1、FR-003、SC-001 |
| E101 | `ac035.txt` を開く | E100 のすべての位置が fg | AC-035 後半、US1-2 |
| E102 | `AC035.RS` を開く | E100 と同じ | US1-3、FR-001 |
| E103 | ダークテーマで起動（`ULIDE_PERF_THEME=dark`：この単位で足す測定用の上書き。`ULIDE_PERF_READY` があるときだけ読み、起動時のテーマの決定（単位 #1）の `System` の代わりに使う。OS の設定・レジストリは変えない）→ E100 | ダークの値で E100 と同じ判定 | US1-5、FR-012、SC-001 |
| E104 | Ctrl+N で新規タブ → `fn main() { let x = 1; }` を入力 | すべて fg | US1-4 |
| E105 | `edit_base.rs` を開く → 1 行目の行頭に `/*` を入力 | 1〜40 行目（表示中）の `let`・数値の位置が comment | US2-1 |
| E106 | E105 の後、10 行目の行末に `*/` を入力 | 11 行目以降が E105 の前と同じ色（`let`=keyword、`NN`=number）、1〜10 行目は comment | US2-2 |
| E107 | E106 の後、Ctrl+Z を 2 回 | 全行の画素の色が、`edit_base.rs` を新しく開いたとき（E105 の前の撮影）と一致（行ごとの色の集合） | US2-3、FR-014、SC-002 |
| E108 | 5 行目の行末に `"` を入力 → Enter → `abc` | 6 行目以降が string（閉じていない文字列） → Ctrl+Z × 3 で元に戻る | US2-4。実装は 5 行目の**行頭**に入力（行末は `// cNN` のコメントの中で文字列にならない）。Undo は内容の hash が元に戻るまで Ctrl+Z を繰り返し、回数を記録する（A-020） |
| E109 | E105〜E108 の各操作の後 | 別のタブに同じ内容（probe の `hash` が同じ）を保存→開いて撮影した画像と、表示中の行の画素が一致 | US2-5、SC-002 |
| E110 | 選択（Shift+↓ × 3）した状態の `ac035.rs` | 選択の背景の上でも `fn` の文字が keyword の色 | A-001、FR-010 |
| E111 | 新規タブに `fn main() {}` → 名前を付けて保存 `x.rs` | 保存の完了（`doc.saving == false`）の後、`fn` が keyword | US4-1、FR-002 |
| E112 | E111 のタブを `x.txt` として別名保存 ／ 上書き保存 | `fn` が fg ／ 上書き保存の前後で画素が同じ | US4-2、US4-3 |
| E113 | `s3_10mb.rs` を開く → Ctrl+End → すぐ `a` を入力 | 「応答なし」（`SendMessageTimeout(WM_NULL, 100 ms)` の失敗）が 0 回、`a` が入る（`hash` の変化）、1 秒以内に末尾の表示行の画素が色分けの色になる | US3-3、SC-006 |
| E114 | E113 の後、操作せずに 5 秒 | `probe` の `syntax_pending == false`、CPU 時間の増加 ≤ 5 ms（アイドル） | US3-4、FR-019 |

- `long_line.rs` は E100 と同じ方法で、1 行目の画面内の文字が string、2 行目の `fn` も string（1 行目は 10,000 バイト目で文字列の途中で、FR-013 により行の終わりの状態＝文字列。元の記載「2 行目の `fn` が keyword」は FR-013 と食い違っていたので直した：A-015）。旧記載：2 行目の `fn` が keyword であることも確かめる（E100 に含める：FR-013）。

## 3. 測定の追加

### 3.1 `ulide-perf latency --file <path> [--samples 100]`（NFR-005、SC-004、AC-090）

1. `<path>`（既定 `s2_1000.rs`）を `ULIDE_PERF_OPEN` で開き、`X.opened` を待つ。
2. 500 行目の行頭へ移動（Ctrl+G が無いので Ctrl+Home → ↓ × 499。`probe` の `line` で確かめる）。
3. 単位 #2 の `latency` と同じ手順で `a` の入力 100 回の区間（ASM-082）を測る。
4. 出力：`{"kind":"latency","file":"s2_1000.rs","samples":100,"p50_ms":..,"p95_ms":..,"budget_ms":16.7,"pass":p95<=16.7}`。

### 3.2 `ulide-perf open --file s3_10mb.rs`（NFR-007、SC-005）

単位 #3 の §3.1 をそのまま使う（`--file` で `.rs` を渡すだけ）。比較のため `s3_10mb.txt` と続けて測り、quickstart で両方の中央値を記録する（US3-2）。

### 3.3 `ulide-perf synmem [--exe <path>]`（SC-007）

1. `s3_10mb.rs` を開き、`X.opened` を待ってから 2 秒待ち、PWS を記録（`a`）。
2. Ctrl+End → `syntax_pending == false` になるまで待つ（10 秒で失敗）→ 2 秒待ち、PWS を記録（`b`）。
3. 同じ手順を `s3_10mb_syn.txt`（`s3_10mb.rs` と同じバイト列。単位 #3 の `s3_10mb.txt` は内容が違い、既存の測定の基準を変えないため別名：A-020）で行い、`a'`・`b'` を記録。
4. 出力：`{"kind":"synmem","rs_delta_mb":b-a,"txt_delta_mb":b'-a',"syntax_mb":(b-a)-(b'-a'),"budget_mb":1.0,"pass":syntax_mb<=1.0}`。

## 4. EditorProbe の追加

```json
{"…既存のフィールド…", "syntax":{"lang":"rust","pending":false}}
```

| フィールド | 内容 |
| -- | -- |
| `syntax.lang` | `"rust"`／`"plain"`（アクティブなタブの `Highlighter`） |
| `syntax.pending` | 続きの解析を予約中か（`EditorView.syntax_pending.is_some()`） |

`syntax` は probe の JSON の**最後のキー**（doc・tabs の後ろ）に置く（既存のキーの検索に影響させない：A-022）。

内容の文字列・トークンは返さない（原則 V）。
