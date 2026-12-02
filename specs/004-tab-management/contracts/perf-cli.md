# Contract: ulide-perf への追加（タブの E2E・切り替えの遅延・タブのメモリ・タブありのアイドル）

単位 #1〜#3 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON を標準出力、終了コード 0＝合格／1＝不合格／2＝測定失敗、測定中は触らない、管理者権限を使わない、準備ファイルは `target/ulide-perf/data/`、作業フォルダは `target/ulide-perf/work/<run>/`）は同じ。

## 1. 準備ファイル（単位 #3 §1 に追加）

| 名前 | 内容 |
| -- | -- |
| `tab_a.txt` ／ `tab_b.txt` ／ `tab_c.txt` | 各 3 行の ASCII（内容が互いに異なる。LF） |
| `lines100.txt` | `line 001`〜`line 100`（LF） |
| `lines1000_a.rs` ／ `lines1000_b.rs` | 1,000 行（単位 #2 `latency` と同じ `fn f0001() { let x = 1; }` 形式。b は `x = 2`） |
| `dup\a\main.rs` ／ `dup\b\main.rs` | 1 行ずつ |
| `s3_10mb.txt` | 単位 #3 の S3（`tabmem` で使う） |

## 2. `ulide-perf e2e`（ステップの追加：`--only tab`）

IDE を起動し直して次を順に行う。「開く(p)」は単位 #3 と同じ（Ctrl+O → `#32770` → パス → Enter）。タブの位置は probe の `tabs[i].rect`（物理ピクセル、クライアント座標）から画面座標に直して `SendInput` のマウス操作を送る。各ステップの後は probe が期待の状態になるまで最大 5 秒待つ。「ダイアログが出ない」の判定は 1 秒待って `dialog` が null。

| ステップ | 操作 | 判定 | 対応 |
| -- | -- | -- | -- |
| E60 | 起動 → 開く(`tab_a`) → 開く(`tab_b`) → 開く(`tab_c`) | `tabs` の名前が [tab_a, tab_b, tab_c]（無題-1 は置き換え済み）、`active`=tab_c、`hash`=tab_c の内容。画面：tab_c の矩形に `tab_active_bg` の画素 | AC-038 前半、S-04 |
| E61 | tab_a の矩形の中央をクリック ／ tab_b をクリック | それぞれ `active` と `hash` がそのファイル | AC-038 前半 |
| E62 | 開く(`TAB_A.TXT`：大文字のパス) | `tabs` の数 3 のまま、`active`=tab_a | AC-038 後半、FR-003 |
| E63 | tab_c をクリック → Ctrl+Tab ／ Ctrl+Shift+Tab | Ctrl+Tab で tab_a（折り返し）、Ctrl+Shift+Tab で tab_c | FR-005 |
| E64 | 開く(`lines100`) → Ctrl+Home → ↓×49 → Shift+↓×2 → ホイール下 2 ノッチ →「x」→ tab_a をクリック → lines100 をクリック → Ctrl+Z | 戻った直後の `line`・`sel`・`top` が切り替える前と同じ。Ctrl+Z で lines100 の「x」だけが消え（`hash` が開いた直後と一致）、tab_a の `hash` は不変 | FR-006 |
| E65 | tab_a で End →「y」→ タイトルを `GetWindowTextW` → Ctrl+S | 入力後：tab_a の `dirty` true、タイトル「tab_a.txt● — …」、`doc` の表示に「● 未保存」、画面：tab_a の閉じるボタンの位置に `chrome_fg` の画素（●）。保存後：`dirty` false、タイトルに ● なし | AC-039 |
| E66 | tab_a に「z」→ tab_b をクリック → マウスを tab_a の上へ → 2 秒待つ → マウスをエディタの中へ | tab_b 表示中も tab_a の `dirty` true・画面の ● が残る。タイトル・ステータスバーは tab_b（● なし）。ホバー中：`hover`={tab_a, close} かつ `tooltip`=tab_a（2 秒以内）。離した後：`tooltip` null | FR-008、FR-009、FR-020、A-010 |
| E67 | tab_a をクリック → Ctrl+W → `dialog`＝C-004 → Esc | tab_a は残り `dirty` true、`tabs` の数不変、ファイルのハッシュ不変 | AC-049 (3) |
| E68 | Ctrl+W → C-004 → Alt+N | tab_a が閉じ、ファイルのハッシュが E65 の保存後と同じ。アクティブは右隣（tab_b） | AC-049 (2)、FR-016 |
| E69 | tab_b に「w」→ Ctrl+W → C-004 → Enter（保存して閉じる） | tab_b が閉じ、ファイル＝IDE の内容（期待のバイト列） | AC-049 (1) |
| E70 | 保存済みの tab_c で Ctrl+W | ダイアログが出ずに閉じる | AC-049 後半 |
| E71 | Ctrl+N →「n」→ Ctrl+W → Enter → 保存ダイアログ → Esc ／ もう一度 Ctrl+W → Enter → 保存先(`work/n1.txt`) | Esc：タブは残り `dirty` true（S-21）。2 回目：`n1.txt`＝「n」、タブが閉じる | FR-014、S-21 |
| E72 | 開く(`tab_a`)・開く(`tab_b`)・開く(`tab_c`) → tab_b に「v」→ tab_a をクリック → tab_b を中クリック → `dialog`＝C-004、`dialog_target`=tab_b → Esc → tab_c の × をクリック（ホバーで × を出してから） | 中クリック：確認の対象が tab_b、`active` は tab_a のまま。× ：tab_c が確認なしで閉じ、`active` は tab_a のまま | FR-012、FR-016、A-012 |
| E73 | tab_b を右クリック → メニュー → S（保存） | tab_b の `dirty` false、ファイル＝内容、`active` は tab_a のまま | FR-023 |
| E74 | すべてのタブを Ctrl+W で閉じる（確認には Alt+N） | `tabs` 空、タイトル「Ultra Lightweight IDE」、画面：エディタ領域の中央付近に `line_number` 色の文字の画素。Ctrl+S・Ctrl+W・Ctrl+Tab でダイアログ・変化なし。Ctrl+N で `tabs` が 1 つ | A-006、FR-022 |
| E75 | Ctrl+N ×30 | `tabbar.arrows` true、各 Ctrl+Tab（30 回）の後で `tabs[active].rect` が表示域の内側。› を 1 回クリック → `scroll` が増え、B07 の規則の値 | FR-021、A-011 |
| E76 | 開く(`dup\a\main.rs`) → 開く(`dup\b\main.rs`) → Ctrl+W | 2 つの時：名前が「main.rs — a」「main.rs — b」。1 つ閉じた後：「main.rs」 | FR-019、S-16 |
| E77 | F6 でフォーカスをツリーへ → Ctrl+W | アクティブなタブが閉じる（保存済み） | A-009 |
| E78 | 開く(`max.txt`：50 MB) の Enter の直後に 開く(`tab_a`) | 両方のタブができる（max.txt の読み込みが取り消されない）。`tabs` に max.txt と tab_a | A-005、FR-026 |
| E79 | 未保存 3 つを含む 10 個のタブの状態で 10 秒何もしない | IDE の CPU 時間の増加 0、描画ログの `WM_PAINT` の回数 0 | FR-028、SC-004 |

出力は単位 #1 と同じ形式（`steps` に E60〜E79 を追加）。`--only tab` で E60〜E79 だけ。

## 3. 追加のサブコマンド・オプション

### 3.1 `ulide-perf latency --tab-switch [--samples 100]`（SC-002）

1. 単位 #2 の `latency` と同じ起動（`ULIDE_PERF_READY`、`ULIDE_PERF_INPUT_LOG`）。開く(`lines1000_a.rs`) → 開く(`lines1000_b.rs`)。各タブで Ctrl+Home → ↓×499（表示する行を同じ位置にする）。2 秒待つ。
2. 監視領域：エディタ領域の本文（ガターの右端からエディタの右端、上から 10 行分）。2 つのファイルは各行の数字が異なるので、切り替えで必ず画素が変わる。
3. 標本：QPC `t0` → Ctrl+Tab（押下・離し）→ 監視領域が変わった最初のフレームの `LastPresentTime` を `t1`。間隔 200 ms ＋ 0〜16 ms の乱数。1,000 ms 以内に変化が無ければ失敗 1 回。
4. 入力ログ（`recv`＝Tab の `WM_KEYDOWN`、`done`＝次の `EndPaint`）と対応付け、`--samples` 個を採る。
5. 出力：`{"kind":"latency_tab_switch","samples":100,"input_latency_ms":{"p50":..,"p95":..,"max":..},"input_latency_e2e_ms":{"p50":..,"p95":..},"failures":k,"budget_ms":16.7,"pass":p95<=16.7 && failures==0}`（ASSUMPTION A-007）。

### 3.2 `ulide-perf tabmem [--exe <path>]`（SC-006）

1. `ULIDE_PERF_READY` で起動し READY を待つ。5 秒待って PWS（`PrivateWorkingSetSize`）`m0`。
2. Ctrl+N ×100（各 50 ms 間隔）→ 5 秒待って `m1`。Ctrl+W ×100（保存済みなので確認なし）。
3. 開く(`s3_10mb.txt`) → probe で開いたことを確認 → Ctrl+W → これを 10 回。1 回目の後と 10 回目の後に 5 秒待って `m2`・`m3`。
4. 出力：`{"kind":"tabmem","new100_mb":m1-m0,"reopen_growth_mb":m3-m2,"pass":(m1-m0)<=2 && (m3-m2)<5}`。

### 3.3 `ulide-perf idle --tabs <n> --dirty <k>`（SC-004）

単位 #1 の `idle` の手順 1 の後に、Ctrl+N で `n` 個のタブを作り（起動時の「無題-1」を含めて n 個）、先頭から `k` 個に「a」を入力して未保存にしてから、手順 2 以降を行う。出力に `"tabs":n,"dirty":k` を足す。合否は単位 #1 と同じ（CPU ≤ 0.1%、children 0）。PWS の基準（30 MB）はタブなしの `idle` で判定し、タブありの値は記録のみ。

## 4. EditorProbe の追加（単位 #2 §3・単位 #3 §4 の JSON にフィールドを足す）

```json
{"…既存のフィールド…",
 "tabs":[{"id":1,"name":"tab_a.txt","dirty":false,"ro":false,"rect":[x,y,w,h]}],
 "active":1,
 "tabbar":{"scroll":0.0,"max_scroll":0.0,"arrows":false,"view":[x,y,w,h]},
 "hover":{"id":1,"close":true},
 "tooltip":1,
 "dialog_target":2}
```

| フィールド | 内容 |
| -- | -- |
| `tabs[].rect` ／ `tabbar.view` | 物理ピクセルのクライアント座標（表示域の外のタブも計算上の位置を返す） |
| `active` ／ `tooltip` ／ `dialog_target` | `TabId` の値。無ければ null |
| `hover` | マウスが乗っているタブと、閉じるボタンの上か。無ければ null |
| `doc` | 単位 #3 のまま（アクティブなタブ。タブ 0 個なら null） |

`name` は表示名（パスは返さない：原則 V）。`ULIDE_PERF_READY` が無いときは応答しない（単位 #2 と同じ）。

## 5. 実装時の差分（feature-implement、2026-11-29）

- probe の `tabbar` に `arrow_left`／`arrow_right`（物理ピクセルの矩形、無ければ null）を足した。
- E12（単位 #1：未割り当てのキーで何も起きない）の対象キーから Ctrl+W を外した（この単位でタブを閉じるコマンドになったため。Ctrl+P・Ctrl+Shift+O は残す）。
- E57（単位 #3）の期待値は「未保存のタブがあるときに別のファイルを開くと新しいタブで開き、C-004 は出ない。未保存のタブは残る」（A-016）。
- E79 は `ULIDE_PERF_PAINT_LOG` で IDE 自体の `WM_PAINT` を記録する。10 秒のアイドル区間に描画が無いことと、対照の 1 文字入力が本文に入って同じログに描画が現れることを確認する。
- `idle --tabs/--dirty` は `crates/perf/src/main.rs`（`idle` の実装の場所。`idle.rs` は無い）。PWS の合否は記録のみ（`pass.pws` は null）。
