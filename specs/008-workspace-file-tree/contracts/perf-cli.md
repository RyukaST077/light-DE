# Contract: ulide-perf への追加（ツリー・ファイル名検索の E2E と測定）

単位 #1〜#7 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON を標準出力、終了コード 0＝合格／1＝不合格／2＝測定失敗、測定中は触らない、テスト用ファイルは `target/ulide-perf/data/`、データ領域の退避と復元：M-56）は同じ。

**E2E の番号**：この単位は **E134〜E158**（25 ステップ）。E01〜E79 は単位 #1〜#4、E80〜E99 は #5、E100〜E114 は #6、E115〜E133 は #7。次の単位は E159 から。

## 1. 準備（`crates/perf/src/fixtures.rs` が生成。作成済みで内容のハッシュが同じなら作り直さない）

| 名前 | 内容 |
| -- | -- |
| `ws_a\` | `.git\HEAD`、`.git\objects\x`、`target\debug.txt`、`src\main.rs`（`fn main() {}\n`）、`src\lib.rs`、`src\model\domain.rs`、`docs\MAIN_notes.txt`、`README.md`、`readme2.txt`、`Cargo.toml`、`b2.txt`、`b10.txt`、`.hidden.txt`（隠し属性）、`Zeta\alpha.txt`、`many\f000.txt`〜`f299.txt`（300 個）、`bidi\a‮b.txt`（U+202E を含む名前） |
| `ws_b\` | `other.txt`、`sub\inner.txt` |
| `ws_deny\` | `open\x.txt`、`locked\secret_main.rs`。実行中だけ `locked` に `DenyGuard(R)`（単位 #3 の仕組み。終了時に外す） |
| `ws_noaccess\` | 実行中だけルートに `DenyGuard(R)` |
| `ws_link\` | `a.txt`、`sub\b.txt`、`loop`（`ws_link` を指すジャンクション。`mklink /J`） |
| `ws_100k\` | `flat\` に 20,000 ファイル、`d00\`〜`d79\` に各 1,000 ファイル（計 100,000 ファイル、名前は `f{連番}.txt` と `n{乱数 8 桁}.rs`）。初回だけ作る（数十秒） |
| `s2\` | M-037 §4.5：シード `0x5EED_0001`、`.rs` 100 個・約 10,000 行・3 階層・1,000 行のファイル 1 つ（`s2\src\big.rs`）。生成物のハッシュを記録し、変われば失敗 |

ワークスペースは、手順に「ダイアログ」とあるものは Ctrl+Shift+O と単位 #3 の `dialog::pick`（フォルダ選択で 500 ms 後もダイアログが残っていればもう一度 Enter：R-14）で、それ以外は `ULIDE_PERF_WORKSPACE`（M-54）で開く。

## 2. `ulide-perf e2e --only tree`（E134〜E158）

判定は probe（`tree`・`quick_open`・`marks` と単位 #2〜#4 の `doc`・`tabs`・`dialog`・`notice`・`hash`）と画素（単位 #2 の `capture`：`TOL`、文字の近くは `TEXT_TOL`）。

| ID | 手順 | 期待 | 対応 |
| -- | -- | -- | -- |
| E134 | ワークスペースなしで起動 → Ctrl+Shift+O（ダイアログ）→ `ws_a` | `tree.root="ws_a"`、行の名前の順＝`ws_a, bidi, docs, many, src, target, Zeta, .hidden.txt, b2.txt, b10.txt, Cargo.toml, README.md, readme2.txt`、`.git` が無い、`focus=true`、選択＝ルート、ツリー領域の行の位置に文字の画素 | AC-015 前半、AC-018 既定、US1-1・6、FR-001・002・006・008・010、A-011 |
| E135 | E134 → `src` を ↓ で選択 → → | `src` の `expanded`、子 `model, lib.rs, main.rs` が depth 2、`src` の行の ▾ の画素。もう一度 → で `model` を選択 | AC-015 後半、US1-2、US2-1、FR-007・017 |
| E136 | E135 → ←（`model` → 親 `src`）→ ← → Enter → Enter | 折りたたみ → 親の選択 → 展開（Enter）→ 折りたたみ（Enter）。`listings` は E135 から増えない | US1-3、US2-2、FR-009・017、A-008 |
| E137 | `many` を展開 → End → Home → PageDown ×2 → ↑ | 選択が最後の表示行（ファイルはフォルダの後に並ぶので `readme2.txt`。実装時の訂正：当初は `f299.txt`）→ ルート → 2 ページ先 → 1 つ上、毎回選択行の `y` が表示域の中 | US2-8、FR-014・016 |
| E138 | `src\main.rs` を選んで Enter | `tabs` に `main.rs`（アクティブ）、`hash` が内容の FNV-1a、フォーカスがエディタ（文字入力が `main.rs` に入る） | US2-3、FR-018、A-004 |
| E139 | `main.rs` の行をダブルクリック → `docs` の行をダブルクリック ×2 → `Zeta` の ▸ をクリック | タブの数が増えない・`main.rs` がアクティブ／`docs` が展開→折りたたみ／`Zeta` が展開 | US2-4、FR-017・018、TV11〜13 |
| E140 | ツリーで `Cargo.toml` を選択 → 文字 `r` → `r` → `r` | `README.md` → `readme2.txt` → `README.md`（折り返し） | US2-7、FR-019 |
| E141 | `many` 展開済みでホイール −120 ×3 → スクロールバーのつまみを下端へドラッグ | `tree.scroll` が 9 行 → 最大、選択は変わらない、表示行の描画が追従 | US2-8、FR-014 |
| E142 | Ctrl+P → `main` | `quick_open.open`、`items=["main.rs","MAIN_notes.txt","domain.rs"]`、`total=3`（実装時の訂正：`do-main` も一致）、`status="count"`、画面の矩形の枠が `focus_border`・背景が `chrome_bg`、`main` の位置の画素が `focus_border` 寄り | AC-019 (1)、US3-1、FR-021・024・025、A-007 |
| E143 | E142 → Ctrl+A → `src` → Ctrl+A → `zzz` | `src`：`items` に `main.rs` が無い（`status="no_match"`）／`zzz`：`status="no_match"`、候補の位置に文字の画素（I-003） | AC-019 (2)(3)、US3-2・3、FR-026 |
| E144 | Ctrl+A → `main` → ↓ → Enter | 画面が閉じる、`MAIN_notes.txt` のタブがアクティブ、フォーカスがエディタ | US3-4、FR-028、A-004 |
| E145 | ツリーにフォーカス → Ctrl+P → Esc ／ Ctrl+P → Ctrl+P ／ Ctrl+P → エディタの本文をクリック | 3 回とも何も開かずに閉じる。前の 2 回はフォーカスがツリーへ戻る。3 回目はキャレットがクリック位置へ移る（同じクリックが渡る） | US3-5、FR-028、A-010 |
| E146 | Ctrl+P → `debug` → Ctrl+A → `HEAD`、ツリーで `target` を展開 | `debug.txt` が候補／`HEAD` は `no_match`／`target` の子に `debug.txt` | AC-018 既定、US3-9、FR-010・023 |
| E147 | ワークスペースなしで起動 → Ctrl+P → ツリーの案内文をクリック → ダイアログで Esc | `notice="I-007"`、`quick_open.open=false`／フォルダ選択ダイアログが出る／キャンセルで `tree.root=null` のまま | US3-6、US1-4、FR-015・022 |
| E148 | `ws_a` で `main.rs` を開き `x` を入力（未保存）→ Ctrl+Shift+O（ダイアログ）→ `ws_b` → Ctrl+P → `main` | `tree.root="ws_b"`、`main.rs` のタブが `dirty` で `hash` が編集後のまま／`no_match`（一覧は `ws_b` で作り直し） | AC-016、US4-1・4、FR-002 |
| E149 | E148 → Ctrl+Shift+O → `ws_noaccess` | `dialog="E-201"`、`dialog_kind="PermissionDenied"` → Enter → `tree.root="ws_b"` | AC-017、US4-2、FR-003 |
| E150 | E149 → `sub` を展開 → Ctrl+Shift+O → `ws_b`（同じ）→ Ctrl+Shift+O → Esc | ツリーが作り直され `sub` は折りたたみ・`listings` が 1 に戻る／キャンセルで変化なし | US4-3、US1-4、FR-004 |
| E151 | `ws_deny` → `locked` を選んで → → Ctrl+P → `x` → Ctrl+A → `secret` | `locked` の `state="unreadable"`・`expanded=false`、行の文字の画素が `line_number` 寄り／`x.txt` が候補／`secret` は `no_match`、`index="complete"` | AC-020、US5-1・2、FR-012・023 |
| E152 | `ws_a` で `bidi` を展開 | 行の名前が `a\u{202E}b.txt` の表示文字列（U+202E そのものを含まない） | Edge（S-13）、FR-013 |
| E153 | `ws_link` → `loop` を展開 → `loop\loop` を展開 → Ctrl+P → `.txt`（一覧の完了まで待つ） | ツリーは `loop` の下に `a.txt`・`sub`・`loop` を表示／`index="complete"`、`total=2`（`a.txt`、`b.txt`。ジャンクションの中を数えない） | US6-5、FR-023 |
| E154 | `ws_a` で `src` を展開・Ctrl+P で一覧を作成済み → Ctrl+N →（実施時の訂正：Ctrl+N はフォーカスを動かさないので F6 でエディタへ）→ `y` → Ctrl+S → `src\new_file.rs`（ダイアログ） | ツリーの `src` の子に `new_file.rs`（自然順で `lib.rs`・`main.rs` の後ろ。実装時の訂正：当初は「`lib.rs` と `main.rs` の間」）／Ctrl+P → `new_file` が候補 | US7-1・2、FR-031 |
| E155 | `ws_100k` → `flat` を展開（その間 `SendMessageTimeout(WM_NULL, 100 ms)` を 50 ms ごと） | 最初の `marks.tree` が出た時点で `flat` の子 ≥ 5,000 で `state="loading"` → 最後に 20,000 で `loaded`（実施時の訂正：キャッシュが温かいと全件が最初の表示より前に届くことがある。その場合はキーから最初の `marks.tree` まで ≤ 100 ms と 20,000 件を確かめる）。タイムアウト 0 回 | US6-1、FR-007・032、NFR-009 |
| E156 | `ws_100k` → Ctrl+P → `n1`（作成中）→ Esc → 一覧の完了まで待つ | 作成中に `status="building"` で件数が増え、`items` が空でない（実施時の訂正：キャッシュが温かいと 10 万件が 1 区切り＝100 ms 以内に届き、作成中の候補は観測できない。その場合は作成中の観測と完了後の候補・件数だけを確かめ、作成中の候補は単体テストに任せる）／Esc の後も `index` が `complete` になり `index_len=100000`／タイムアウト 0 回 | US3-7、US6-2、FR-027・032、A-009 |
| E157 | `ws_a` で Ctrl+B（ツリーを隠す）→ Ctrl+Shift+O → `ws_b` → F6 | ツリーが表示され `focus=true`／F6 でエディタへ | A-011、FR-002 |
| E158 | `s2` を開いた直後に 5 秒放置 → Ctrl+P → `big` → Esc → `src` を展開 → 5 秒放置 | 1 回目：`index="none"`（一覧を作らない）、CPU 時間の増加 ≤ 5 ms／2 回目：CPU 時間の増加 ≤ 5 ms（ツリー・一覧の完了後は何もしない） | US6-3、FR-033、SC-014 |

## 3. `ulide-perf treeperf [--exe <path>]`（spec SC-008〜SC-012）

すべて Release exe、ファイルキャッシュが温まった状態（各ワークスペースを一度開いてから測る）。時間は `SendInput` の直前の QPC から probe の `marks` の QPC まで（＝キーから、その結果を描いた画面の転送の直後まで）。

| 項目 | 手順 | 合格 | 記録名 |
| -- | -- | -- | -- |
| TP1 小さなフォルダの展開 | `s2` を開き、未展開のフォルダ（≤ 50 項目）を順に選んで → （20 標本。足りなければ開き直して繰り返す） | `marks.tree` までの p95 ≤ 16.7 ms | `tree_expand_small_p50_ms`・`_p95_ms` |
| TP2 大きなフォルダの展開 | `ws_100k` を開いて `flat` を → （5 回。毎回開き直す）。最初の `marks.tree`（5,000 件）と `state="loaded"` の後の `marks.tree` を記録。その間 20 ms ごとに検索語の欄でない場所への文字入力（エディタ）を送り、単位 #2 の `ULIDE_PERF_INPUT_LOG` で遅延を測る | 最初の表示の中央値 ≤ 100 ms、全件の中央値 ≤ 500 ms、入力の p95 ≤ 100 ms、`SendMessageTimeout(WM_NULL, 100 ms)` の失敗 0 回 | `tree_first_chunk_ms`・`tree_full_ms`・`tree_input_p95_ms`・`hangs` |
| TP3 名前一覧の作成 | `ws_100k` を開いて Ctrl+P → `marks.index`（`complete`）まで（5 回。毎回開き直す）。作成中に検索語へ `n`／BackSpace を 20 ms ごとに送り遅延を測る。1 回目の前だけスタンバイリストを空にして冷えた値も記録（単位 #1 の `startup` と同じ方法。権限が無ければ記録なし） | 完了の中央値 ≤ 2,000 ms（温）、入力の p95 ≤ 100 ms、失敗 0 回 | `index_build_ms`・`index_build_cold_ms`・`index_input_p95_ms`・`hangs` |
| TP4 検索語の入力 | TP3 の完了後、検索語の欄で `n`／BackSpace を交互に 100 回（200 ms＋0〜16 ms のばらつき）。区間は ASM-082（単位 #2 の `latency` と同じ） | p95 ≤ 16.7 ms | `query_p50_ms`・`query_p95_ms` |
| TP5 メモリ | `ws_100k` を開いた直後（フォルダ選択ダイアログを一度開いて取り消してから 10 秒後。実施時の訂正：OS のダイアログは閉じた後も PWS を約 8 MB 残すので、置き換え後と条件を揃える）の PWS → `flat` 展開後 → 一覧の完了後 → `ws_b` へ置き換え後（10 秒後） | 展開の増加 ≤ 2 MB、一覧の増加 ≤ 8 MB、置き換え後 ≤ 開いた直後 + 2 MB | `ws_open_mb`・`tree_20k_delta_mb`・`index_100k_delta_mb`・`after_replace_mb` |

出力：`{"kind":"treeperf","tree_expand_small_p95_ms":..,"tree_first_chunk_ms":..,"tree_full_ms":..,"tree_input_p95_ms":..,"index_build_ms":..,"index_build_cold_ms":..,"index_input_p95_ms":..,"query_p95_ms":..,"tree_20k_delta_mb":..,"index_100k_delta_mb":..,"after_replace_mb":..,"hangs":0,"pass":..}`

## 4. 既存のサブコマンドの追加

- `ulide-perf idle --s2`：`ULIDE_PERF_WORKSPACE=s2`、`ULIDE_PERF_OPEN=s2\src\big.rs` で起動し、`.opened` から 10 秒後を起点に 60 秒（ASM-081）。合格：PWS の最大 ≤ 30 MB（NFR-002、AC-087 の S2）、CPU の平均 ≤ 0.1%（NFR-004、AC-089 の S2）。GPU メモリは内訳として記録。
- `ulide-perf latency --s2`：同じ起動で `big.rs` に文字入力 100 回（AC-090。区間は ASM-082）。合格：p95 ≤ 16.7 ms。
- `startup`・`idle`（S1）・exe の大きさは変更なし（後退がないことを確かめる）。

## 5. probe の追加（`ULIDE_PERF_READY` があるときだけ）

probe の JSON の末尾に足す（無いときは `null`）。

```json
"tree":{"root":"ws_a","focus":true,"selected":0,"scroll":0,"row_h":22,"rect":[x,y,w,h],"listings":2,
        "index":"none","index_len":0,
        "rows":[{"name":"ws_a","depth":0,"kind":"dir","state":"loaded","expanded":true,"y":26.0},…]},
"quick_open":{"open":true,"query_chars":4,"items":["main.rs","MAIN_notes.txt"],"total":2,"selected":0,
              "status":"count","rect":[x,y,w,h],"item_rects":[[x,y,w,h],…]},
"marks":{"tree":123456789,"index":0,"cands":123456790}
```

- `rows` は表示中の行だけ（最大 ⌈ツリーの高さ / 22⌉＋1）。`name` は表示用に置き換えた名前（S-13）。
- パス・検索語・ファイルの内容は返さない（原則 V。名前は単位 #4 の `tabs` と同じ扱い）。
- 座標はクライアントの DIP。

## 6. 設計書への注記

M-037 §3（`--only tree`、`treeperf`、`idle --s2`・`latency --s2`、probe の `tree`・`quick_open`・`marks`）、§4.5（S2 の生成をこの単位で実装）。
