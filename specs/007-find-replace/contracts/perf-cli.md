# Contract: ulide-perf への追加（検索・置換の E2E と測定）

単位 #1〜#6 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON を標準出力、終了コード 0＝合格／1＝不合格／2＝測定失敗、測定中は触らない、テスト用ファイルは `target/ulide-perf/data/`、ファイルを開くのは `ULIDE_PERF_OPEN` と `X.opened` または Ctrl+O）は同じ。

## 1. 準備ファイル（`ulide-perf` が生成）

| 名前 | 内容 |
| -- | -- |
| `ac036.txt` | `Foo foo FOO\n`（AC-036。`foo` の区別なし 3 件・区別あり 1 件、`bar` は無い） |
| `ac037.txt` | `foo\nfoo\nfoo\n`（AC-037。3 件） |
| `ro_find.txt` | `ac037.txt` と同じ内容。単位 #3 の `ReadOnlyGuard` で読み取り専用属性を付ける（終了時に外す） |
| `find_ja.txt` | `日本語のテキスト\n日本の本\n`（「日本」2 件） |
| `find_1mb.txt` | 1,000,000 バイト、ASCII の行（`fixtures::ascii_lines`）、`needle` を 1,000 行ごとに含む |
| `find_10mb.txt` | 10,000,000 バイト（`fixtures::s3_bytes`）。`e` が 10 万回以上現れる（打ち切りの確認） |
| `find_lines.txt` | 1,000 行、10・500・990 行目だけに `mark`（スクロールバーの目印） |
| `find_tab2.txt` | `foo` を 5 件（タブの切り替え） |

## 2. `ulide-perf e2e --only find`（E115〜E133）

判定は probe（`find` と単位 #2〜#4 の `hash`・`sel`・`doc`・`notice`）と画素。画素の判定は単位 #2 の `capture`（`TOL`、文字の近くは `TEXT_TOL`）。
一致の背景の色は `mix(selection, bg, 0.5)` を各チャネルで丸めた値（ライト：`#D6EBFF`）に近いこと、現在の一致の枠は `focus_border`。
期待する内容の `hash` は perf 側で期待の内容の FNV-1a を計算して比べる（単位 #3 の E2E と同じ）。

| ID | 手順 | 期待 | 対応 |
| -- | -- | -- | -- |
| E115 | `ac036.txt` を開く → Ctrl+F → `foo` | `find.open`、`total=3`、`current=1`、`sel=(0,3)`、一致の位置の画素が一致の背景／枠、バーの矩形の画素が `chrome_bg` | AC-036 (1)、US1-1、FR-001・006・008・009、SC-001 |
| E116 | E115 → Alt+C | `total=1`、`case_sensitive`、`Aa` の矩形に `chrome_hover`、`Foo`・`FOO` の位置に一致の背景が無い | AC-036 (2)、US1-2、FR-007 |
| E117 | E116 → Alt+C（区別なしへ戻す）→ Ctrl+A → `bar` | `no_match`、件数欄の矩形に `error` 色の画素、検索語の枠が `error`、一致の背景が無い | AC-036 (3)、US1-3 |
| E118 | 区別なしで `foo`（3 件）→ Enter × 3 → Shift+Enter → F3 → Shift+F3 | `current` が 2→3→1→3→1→3、各回 `sel` がその一致 | US1-4、FR-011 |
| E119 | Esc → エディタで `foo`（1 行目の 4..7）を Shift+→ で選択 → Ctrl+F | `query_chars=3`、`focus="query"`、`total=3`、`current=2` | US1-5、FR-002 |
| E120 | E119 → Esc | `find.open=false`、バーの矩形がエディタの背景色、`sel=(4,7)` のまま、`focus` はエディタ | US1-6、FR-004 |
| E121 | `ac037.txt` → Ctrl+H → `foo` → Tab × 5（置換語）→ `bar` → Enter | 内容＝`bar\nfoo\nfoo\n` の `hash`、`total=2`、`doc.dirty` | AC-037 前半、US2-1、FR-012 |
| E122 | E121 → Ctrl+Alt+Enter | 内容＝`bar\nbar\nbar\n`、`notice="I-008"`、`no_match` → Ctrl+Z（置換語の欄のまま）× 1 → 内容＝E121 の後 | AC-037 後半、US2-2・3、FR-013、A-010、SC-002 |
| E123 | E122 → Ctrl+Y → Ctrl+Z → Esc → エディタで Ctrl+Z × 1 | E121 の 1 件の置換が戻り、元の内容の `hash` | US2-5 |
| E124 | `ro_find.txt` → Ctrl+H → `foo` → 置換語・［置換］・［すべて置換］の矩形（probe の `items`）をクリック → Ctrl+Alt+Enter | `replace_enabled=false`、`hash` 不変、`doc.dirty=false`、置換の部品の文字の画素が `line_number` 寄り、`total=3`、Enter で `current` が進む | US3-1〜3、FR-016、SC-003 |
| E125 | `find_10mb.txt` → Ctrl+F → `needle` を 1 文字ずつ（50 ms 間隔） | 入力中に `pending=true`（「検索中…」）、最後の入力から 1 秒以内に `pending=false`・`total` が期待値、`SendMessageTimeout(WM_NULL, 100 ms)` の失敗 0 回 | US4-2、FR-023、SC-006 |
| E126 | E125 → 検索語を `e` | `truncated=true`、`total=100000`、件数欄の画素が出る、応答なし 0 回 | US4-3、FR-024 |
| E127 | `ac037.txt`（Ctrl+F・`foo`・3 件）→ エディタをクリック → 行末で `foo` を入力 → Ctrl+Z | `total` が 4 → 3、`focus="editor"`、`sel` は入力の位置のまま（一致へ飛ばない） | US5-1・2、FR-010a、FR-018 |
| E128 | `ac037.txt` と `find_tab2.txt` を開いてバーを表示 → Ctrl+Tab | `total` が 3 ⇄ 5 に切り替わる | US5-3、FR-019 |
| E129 | `find_lines.txt` → Ctrl+F → `mark` | 縦スクロールバーの溝の左の 3 か所（行 10・500・990 に比例する y）に `focus_border` の画素 | US5-4、FR-008 |
| E130 | クリップボードに `abc\r\ndef`（単位 #5 の `clip.rs`。開始時の内容を保存し終了時に戻す）→ 検索語の欄で Ctrl+V | `query_chars=3`、エディタの `hash` 不変 | US6-2、FR-022 |
| E131 | `find_ja.txt` → Ctrl+F → IME オン（`WM_APP + 0x52`（0x51 は DPI の試験用メッセージ。ASSUMPTION A-027））→ `nihon` → Space → Enter → IME を戻す | `query_chars=2`、`total=2` | US6-1、FR-021 |
| E132 | 置換モード → Tab を 8 回、Shift+Tab を 1 回 | `focus` が query→case→prev→next→close→replace→replace_one→replace_all→query→replace_all | US6-5、FR-005 |
| E133 | バーを開いて `foo` を検索した状態で 5 秒放置 | CPU 時間の増加 ≤ 5 ms、`pending=false` | US4-5、FR-025、SC-008 |

## 3. `ulide-perf findperf [--exe <path>] [--samples 100]`（SC-005〜SC-007）

1. **同期の入力**：`find_1mb.txt` → Ctrl+F → 検索語の欄で `n`／BackSpace を交互に 100 回。単位 #2 の `latency` と同じ区間（ASM-082）で p50・p95 を測る。合格：p95 ≤ 16.7 ms。
2. **ワーカーの入力**：`find_10mb.txt` → Ctrl+F → 同様に 100 回（20 ms 間隔）。合格：p95 ≤ 100 ms、`SendMessageTimeout(WM_NULL, 100 ms)` の失敗 0 回。最後の入力から `pending=false` までの時間（`settle_ms`）を記録（合格：≤ 1,000 ms）。
3. **すべて置換**：`find_10mb.txt` を開き直し → Ctrl+H → 検索語 `e`・置換語 `E` → Ctrl+Alt+Enter → `notice="I-008"` まで待つ。Ctrl+Alt+Enter の送信から I-008 までの時間（`replace_all_ms`）と件数（I-008 の n は probe から読めないので、送信前に perf 側で数えた件数と、置換後の `find.total=0`・`hash` で確かめる）、応答なしの回数を記録。続けて Ctrl+Z × 1 で元の `hash`。合格：応答なし 0 回、元に戻る。
   （ASSUMPTION A-029）すべて置換は検索語 `e` を区別ありにして（Alt+C）行う。区別なしでは置換後の `E` も一致し、`find.total=0` にならないため。
4. 出力：`{"kind":"findperf","sync_p50_ms":..,"sync_p95_ms":..,"async_p95_ms":..,"hangs":0,"settle_ms":..,"replace_all_ms":..,"replaced":..,"undo_ok":true,"pass":..}`

## 4. probe の追加（`ULIDE_PERF_READY` があるときだけ）

probe の JSON の末尾に `"find":{…}`（バーが無ければ `"find":null`）を足す。

```json
"find":{"open":true,"mode":"replace","focus":"query","total":3,"current":1,"truncated":false,
        "pending":false,"no_match":false,"case":false,"replace_enabled":true,
        "query_chars":3,"replace_chars":0,"bar":[x,y,w,h],"items":[[x,y,w,h],…8 個]}
```

座標はクライアントの DIP（`text_left` と同じ）。検索語・置換語・本文の文字列は返さない（原則 V）。

## 5. 設計書への注記

M-037 §3 に `--only find`・`findperf`・probe の `find` を、M-021 のメッセージの表は変更なし（新しいメッセージは無い）。
