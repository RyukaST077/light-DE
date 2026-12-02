# Contract: ulide-perf への追加（ツリーのファイル操作の E2E と測定）

単位 #1〜#8 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON、終了コード 0／1／2、測定中は触らない、
テスト用ファイルは `target/ulide-perf/data/`、データ領域の退避と復元）は同じ。

**E2E の番号**：この単位は **E159〜E183**（25 ステップ）。E01〜E79 は単位 #1〜#4、E80〜E99 は #5、E100〜E114 は #6、
E115〜E133 は #7、E134〜E158 は #8。次の単位は E184 から。

## 1. 準備（`crates/perf/src/fixtures.rs`）

| 名前 | 内容 |
| -- | -- |
| `ops\` | 実行のたびに `ops-<乱数 8 桁>\` に作り直す：`src\main.rs`、`src\lib.rs`、`a.rs`（`fn a() {}\n`）、`b.txt`、`many\`（30 ファイル）、`ro\r.txt`（読み取り専用）＋`ro\x.txt`、`locked.txt`、`nowrite\`（実行中だけ `DenyGuard(W)`） |
| `ops_big\` | `big20k\` に 20,000 ファイル（単位 #8 の `ws_100k\flat` を再利用してよい）、`del10k\` に 10,000 ファイル（毎回作り直す）、`del1k\` に 1,000 ファイル、E181 の準備用の `del10k_warm\` に 10,000 ファイル |
| `norecycle` | `subst <空きドライブ>: target\ulide-perf\data\norecycle`（`SubstGuard` で `subst /d`。T002 で再現できない場合は E172・E173 を SKIP として記録） |

- `RecycleGuard`：ごみ箱フォルダを列挙し、元の場所が `ops-<乱数>` の配下の項目を、試験の終わり（`Drop`）に完全に消す。
- **T002 結果**（`prototype/tree-ops/RESULTS.md`）：`norecycle` は `subst` で再現できる（`SHQueryRecycleBinW` が失敗し、
  `PreDeleteItem` にも `TSF_DELETE_RECYCLE_IF_POSSIBLE` が無い）→ **E172・E173 は実施**（SKIP にしない）。空きドライブは
  `GetLogicalDrives` で Z から探す。`RecycleGuard` の列挙は `<ドライブ>:\$Recycle.Bin\<SID>\$I*`（版 2：28 バイト目から UTF-16 の
  元の完全なパス、24 バイト目が文字数）を読み、元のパスが試験用のフォルダの配下の項目だけを対象にする。「元に戻す」は
  `MoveFileExW($R, 元のパス)` ＋ `$I` の削除、完全な削除は `$R`（フォルダなら再帰）と `$I` の削除（COM・シェルの feature は不要）。
- `LockGuard`：`locked.txt` を共有なしで開いて保持する。
- ワークスペースは `ULIDE_PERF_WORKSPACE`（M-54、単位 #8）で開く。

## 2. `ulide-perf e2e --only ops`（E159〜E183）

判定は probe（`tree`・`tabs`・`dialog`・`notice`・`hash`・`clipboard`）、ディスクの状態、画素（`capture`）。

| ID | 手順 | 期待 | 対応 |
| -- | -- | -- | -- |
| E159 | `ops` で `src` を選択 → Ctrl+Alt+N → `new.rs` → Enter | 名前入力の表示中 `tree.op="editing"`・`editing.kind="new_file"`・`editing.y` が `src` の行の直後、入力の位置に `focus_border` の画素／確定後：`src\new.rs` が 0 バイトで存在、行に `new.rs`（`lib.rs`・`main.rs` の後）・選択、`tabs` に `new.rs`（アクティブ）、フォーカスがエディタ | AC-053、US1-1・2、FR-001〜004、A-004 |
| E160 | ルートを選択 → Ctrl+Alt+Shift+N → `newdir` → Enter | `newdir` がフォルダで存在、ルート直下に表示・選択、`tree.focus=true` | AC-053、US1-3 |
| E161 | `src\main.rs` を選択 → Ctrl+Alt+N → Esc | 名前入力が `src` の子の先頭に出る → Esc で `op="none"`、ディスクに新しい項目なし | US1-4・5 |
| E162 | 未展開の `many` を選択 → Ctrl+Alt+N | `many` が展開され、`state="loaded"` の後に `editing` が出る | US1-6、FR-002、A-008 |
| E163 | `src` で新規の名前に `a:b`・`CON`・`con.txt`・`abc.`・空・`Main.rs` を順に Enter（各回 E-202 を Enter で閉じる） | 6 回とも `dialog="E-202"`・`dialog_reason` が `InvalidChar`／`Reserved`／`Reserved`／`Trailing`／`Empty`／`Duplicate`、閉じた後 `editing.chars` が入力の文字数のまま、ディスクに何も増えない | AC-055、US2-1・2、FR-010・011、A-016 |
| E164 | `src\main.rs` を F2 → `Main.rs` → Enter | ディスクの名前が `Main.rs`、行が `Main.rs` | AC-055 後半、US2-3 |
| E165 | 新規の名前に 256 文字を貼り付けて 1 文字足す → Enter、続けて 255 文字の `a` の名前（ルートのパスとの和が 32,767 以下）で Enter | 入力は 255 文字で止まり、`TooLong` にならず作成される（長い名前の確認）。E-202 `TooLong` は単体テスト（NV19〜NV22）で確かめる | US2-4、FR-008・010 |
| E166 | `a.rs` を開いて `x` を入力（未保存）→ ツリーで `a.rs` を F2 → `b.rs` → Enter → Ctrl+S | ディスクに `b.rs`・`a.rs` 無し、タブ名 `b.rs`・`dirty`・`hash` が編集後のまま／保存後 `b.rs` の内容が編集後、`a.rs` は作られない | AC-054、US3-1・2、FR-007 |
| E167 | `src\Main.rs`・`src\lib.rs` を開く → `src` を展開したまま `src` を `source` に名前変更 | 2 つのタブのツールチップ（probe `tabs[].tooltip_dir`）が `…\source`、`source` が展開済みで子が同じ | US3-3、FR-007 |
| E168 | `b.txt` を F2（選択 (0,1)）→ Enter（未変更）／ルートで F2 | `editing.sel=[0,1]` → 何も変わらず `op="none"`／ルートでは `op="none"` のまま | US3-4〜6、A-002・A-003 |
| E169 | `source\lib.rs` を開いて編集（未保存）→ `source` を Delete → 確認の内容を読む → Esc | `dialog="C-007"`・`dialog_folder=true`・`dialog_unsaved=1`、既定がキャンセル／Esc で何も変わらない | AC-056、US4-1・2、FR-012・013 |
| E170 | E169 → Delete → Alt+D | 実行中に `source` の行が `state="deleting"`（取り込めた場合）／完了で `source` が消え、選択が次の兄弟、`lib.rs` のタブが `missing`・`dirty`、タブの位置に `[ディスク上に無し]` の文字の画素／ごみ箱に元の場所 `…\source` の項目 → 道具が「元に戻す」→ `source\lib.rs` がディスクに戻る | AC-056、US4-3・4、FR-014・017・018 |
| E171 | `b.txt` を開く（保存済み）→ ツリーで削除（ごみ箱）→ タブで Ctrl+S → 再び削除 → タブを Ctrl+W | 保存で `b.txt` が作り直され `missing=false`／2 回目の削除後に Ctrl+W で閉じる前の確認（`dialog="C-004"`）が出る → キャンセル | US4-5・6、FR-018、A-005 |
| E172 | `norecycle` のワークスペースで `build.log` を削除 → Alt+D | `dialog="C-008"`、`build.log` はディスクに残っている → Esc → 残ったまま | AC-057、US5-1・2、FR-015 |
| E173 | E172 → 削除 → Alt+D → Alt+D | `build.log` が消え、ツリーから消える | AC-057、US5-3、FR-016 |
| E174 | `norecycle\ro\`（読み取り専用の `r.txt`）を削除 → Alt+D → Alt+D | `dialog="E-203"`・`dialog_kind="PermissionDenied"`、ディスクに `ro\r.txt` が残り、ツリーの `ro` の子がディスクと同じ | US5-4、FR-016・019 |
| E175 | `LockGuard` 中の `locked.txt` を F2 → `l2.txt` → Enter | `dialog="E-203"`・`Locked`、ディスク・ツリーとも `locked.txt` | AC-058、US6-1、FR-019 |
| E176 | E175 → `locked.txt` を Delete → Alt+D | `dialog="E-203"`・`Locked`、`locked.txt` が残る | AC-058、US6-2 |
| E177 | `nowrite` を選択 → Ctrl+Alt+N → `x.txt` → Enter | `dialog="E-203"`・`PermissionDenied`、`nowrite` の子は増えない | US6-3 |
| E178 | 道具が `many\f000.txt` を外部で削除 → ツリーで `f000.txt` を F2 → `y` → Enter | `dialog="E-203"`・`NotFound` → OK → 行が消え、選択が `many`、フォーカスがツリー | US6-4・5、FR-019・020 |
| E179 | `src` の行を右クリック → Esc／`a.rs` で Shift+F10 → ［パスのコピー］／ルートを右クリック → Esc／行の無い位置を右クリック → Esc | 各メニューの項目の有効・無効（probe `popup.items`：CM06・CM07）／クリップボードに `a.rs` のフルパス／空白でルートが選択される | US7-1〜6、FR-021・022、A-007 |
| E180 | Ctrl+B でツリーを隠し、エディタにフォーカス → メニュー［ワークスペース］→［名前の変更］ | ツリーが表示され `tree.focus=true`、`editing.kind="rename"` → Esc | FR-023a、A-019 |
| E181 | `del10k_warm` をごみ箱へ移動してシェルのワーカーを準備 → `del10k` を削除 → Alt+D（その間 50 ms ごとに `SendMessageTimeout(WM_NULL, 100 ms)`、F2・Delete を送る、エディタへ文字入力） | タイムアウト 0 回、実行中は `op="running"` のままで F2・Delete が無視される、エディタの入力は反映される／完了後の IDE ワーカー数が操作前と同じ。プロセス内総数も記録する | US8-1・3、FR-024・028、A-001・A-018、SC-011・013 |
| E182 | Ctrl+P で一覧を作成（完了まで）→ Esc → `src` に `zz_new.rs` を作成 → Ctrl+P `zz_new` → Esc → `zz_new.rs` を `zz_ren.rs` に → Ctrl+P `zz_` → Esc → `src` を削除 | 候補に `zz_new.rs`／`zz_ren.rs` だけ（`zz_new.rs` は無い）／削除後 `main` の候補に `src` の配下が無い | FR-026、A-010 |
| E183 | E182 の後 5 秒放置 → ツリーで Ctrl+Z → 5 秒放置 | CPU 時間の増加 ≤ 5 ms（2 回とも）、Ctrl+Z で何も変わらない（ディスク・ツリー） | US8-3、FR-029、A-017、SC-013 |

## 3. `ulide-perf treeopperf [--exe <path>]`（spec SC-008〜SC-013）

Release exe、ファイルキャッシュが温まった状態。時間は `SendInput` の直前の QPC から probe の `marks`（`tree`＝読み込み直しの反映後の
描画、`treeop`＝操作の結果の描画、`input`＝単位 #2 の入力の記録）まで。

| 項目 | 手順 | 合格 | 記録名 |
| -- | -- | -- | -- |
| TO1 名前入力の表示 | `ops` の読み込み済みのフォルダで F2 → Esc、Ctrl+Alt+N → Esc を各 20 回 | キー → 名前入力の描画の p95 ≤ 16.7 ms | `name_edit_show_p95_ms` |
| TO2 名前入力への入力 | 名前入力で文字 100 回（200 ms＋0〜16 ms のばらつき）。区間は ASM-082 | p95 ≤ 16.7 ms | `name_edit_input_p95_ms` |
| TO3 小さなフォルダでの作成・名前変更 | `many`（30 項目）で作成・名前変更を各 20 回（毎回名前を変える） | Enter → `marks.tree` の中央値 ≤ 100 ms・p95 ≤ 200 ms | `op_small_p50_ms`・`op_small_p95_ms` |
| TO4 大きなフォルダでの作成 | `big20k` で作成を 5 回。その間 20 ms ごとにエディタへ文字入力、50 ms ごとに `WM_NULL` | 中央値 ≤ 500 ms、入力 p95 ≤ 100 ms、失敗 0 | `op_big_create_ms`・`op_big_input_p95_ms`・`hangs` |
| TO5 ごみ箱への移動（1 ファイル） | 新しい 1 KB のファイルを作っては削除を 11 回（1 回目は別に記録） | 2 回目以降の承認 → `marks.tree` の中央値 ≤ 1,000 ms | `recycle_first_ms`・`recycle_p50_ms` |
| TO6 大きなフォルダのごみ箱への移動 | `del10k` を削除。その間の入力と `WM_NULL` | 入力 p95 ≤ 100 ms、失敗 0（時間は記録） | `recycle_10k_ms`・`recycle_10k_input_p95_ms`・`hangs` |
| TO7 完全削除 | `norecycle` の `del1k`（1,000 ファイル）を完全削除（`subst` が使えるときだけ） | 失敗 0（時間は記録） | `permanent_1k_ms`・`hangs` |
| TO8 メモリ | S2 を開いて 10 秒後 → 初回のごみ箱移動の 10 秒後 → 追加 20・40・60・80 回の各 3 秒後 → 作成・名前変更 100 回の 3 秒後の PWS。キー名の `_mb` は MiB（1 MiB = 1,048,576 B） | 初回 ≤ +3 MiB、初回後から 20 回 ≤ +2 MiB、80 回 ≤ +3 MiB、`max(0, max(PWS60, PWS80) - PWS40)` ≤ 0.75 MiB、80 回後から作成・名前変更 100 回 ≤ +0.5 MiB、最終 ≤ 30 MiB | `ops_base_mb`・`recycle_first_delta_mb`・`recycle_20_delta_mb`・`recycle_80_delta_mb`・`recycle_late_growth_mb`・`ops_100_delta_mb` |
| TO9 後始末 | 既存の Io・Scan レーンを起動してから、作成・名前変更・ごみ箱移動（単一ファイルと 10,000 件のフォルダ）・完全削除を測る。操作前と完了 1 秒後に、`GetThreadDescription` で `ulide-` から始まる IDE ワーカーを数える。続く 5 秒間はプロセス全体の CPU 時間を測る。プロセス内スレッド総数も記録する | Io・Scan が各 1 本でほかの IDE ワーカーは残らない、CPU 時間の増加 ≤ 5 ms。STA 自体の終了は RB08 でも確認する | `threads_after_delta`（IDE ワーカーの差）・`idle_cpu_ms` |

出力：`{"kind":"treeopperf","name_edit_show_p95_ms":..,"name_edit_input_p95_ms":..,"op_small_p50_ms":..,"op_small_p95_ms":..,"op_big_create_ms":..,"op_big_input_p95_ms":..,"recycle_first_ms":..,"recycle_p50_ms":..,"recycle_10k_ms":..,"recycle_10k_input_p95_ms":..,"permanent_1k_ms":..,"ops_base_mb":..,"recycle_first_delta_mb":..,"recycle_20_delta_mb":..,"recycle_80_delta_mb":..,"recycle_late_growth_mb":..,"ops_100_delta_mb":..,"threads_after_delta":0,"idle_cpu_ms":..,"hangs":0,"pass":..}`

後退なし（SC-014）：`startup`・`idle`（S1）・`idle --s2`・`latency --s2`・exe の大きさを単位 #8 と同じ手順で測る。

## 4. 道具の後始末

`RecycleGuard`（ごみ箱の試験用の項目を消す）・`SubstGuard`・`LockGuard`・`DenyGuard` は、合否・パニックに関わらず `Drop` で戻す。
実行の後に、利用者のごみ箱に `ops-` の項目が残っていないこと、`subst` の一覧に試験用のドライブが無いことを道具自身が確かめて
記録する（原則 V）。

## 5. probe の追加（`ULIDE_PERF_READY` があるときだけ）

```json
"tree":{ …単位 #8…, "op":"editing", "editing":{"kind":"rename","chars":7,"sel":[0,4],"y":92.0},
         "rows":[{…,"state":"deleting"}]},
"tabs":[{…単位 #4…, "missing":true, "tooltip_dir":"source"}],
"dialog":"C-007", "dialog_folder":true, "dialog_unsaved":1, "dialog_reason":"Reserved", "dialog_kind":"Locked",
"popup":{"owner":"tree","items":[{"id":1,"enabled":true},…]},
"clipboard_len":23,
"marks":{ …単位 #8…, "treeop":123456789 }
```

- 名前入力の文字列・パス・確認の文言そのものは返さない（原則 V）。`tooltip_dir` はタブのパスの親フォルダの名前（最後の 1 要素）だけ。
- クリップボードの中身は道具が OS から直接読む（probe は長さだけ）。
