# Contract: ulide-perf への追加（外部変更の E2E と測定）

単位 #1〜#9 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON、終了コード 0／1／2、測定中は触らない、
テスト用ファイルは `target/ulide-perf/data/`、データ領域の退避と復元）は同じ。

**E2E の番号**：この単位は **E184〜E208**（25 ステップ）。E01〜E79 は単位 #1〜#4、E80〜E99 は #5、E100〜E114 は #6、E115〜E133 は #7、
E134〜E158 は #8、E159〜E183 は #9。次の単位は E209 から。

**試験用の入口**（`ULIDE_PERF_READY` があるときだけ。M-54、R-16、A-021）：`WM_APP + 0x53`（wParam 1＝次のまとまりを overflow にする）、
`ULIDE_PERF_WATCH_FAIL=1`（`watch` を常に失敗させる）、`ULIDE_PERF_WATCH_OFF=1`（監視を作らない）。`WM_APP` の 0x50〜0x52 は既存（probe・DPI・IME）。

## 1. 準備（`crates/perf/src/fixtures.rs`）

| 名前 | 内容 |
| -- | -- |
| `xw\` | 実行のたびに `xw-<乱数 8 桁>\` に作り直す：`src\a.rs`（20 行）、`src\b.rs`、`src\lib.rs`、`docs\`（1 ファイル）、`burst\`（空）、`big.txt`（2 MB の UTF-8）、`target\gen.rs`（除外対象の中）、`.git\index` |
| `outside\` | ワークスペースの外：`o1\x.txt`〜`o10\x.txt`（各フォルダ 1 ファイル） |
| S2 | 単位 #8 の S2（`ULIDE_PERF_WORKSPACE`） |

- 外部の変更は道具の中で `std::fs`（書き込み → 閉じる）で行い、その直後の QPC を起点にする（A-017）。メモ帳の代わり（同じ「書いて閉じる」の操作）。
- 2 つ目のウィンドウは同じ exe を `ULIDE_PERF_READY`（別の名前）で起動し、両方の probe を読む。

## 2. `ulide-perf e2e --only watch`（E184〜E208）

判定は probe（`tabs`・`conflict_bar`・`watch`・`tree`・`quick_open`・`dialog`・`notice`・`hash`・`cursor`）、ディスクの状態（ハッシュ）、画素（`capture`）。
「2 秒以内」は probe を 20 ms ごとに読み、条件を満たした時刻で判定する。

| ID | 手順 | 期待 | 対応 |
| -- | -- | -- | -- |
| E184 | 起動直後（ワークスペースなし、無題-1） | `watch.thread=false`、`watch.targets=0`、スレッドの数が単位 #9 の起動直後と同じ | US8-1、FR-028、SC-009 |
| E185 | `xw` を開き `src` を展開 → 道具が `src\new.rs` を作成 → 名前変更 `new2.rs` → 削除 | 各操作から 2 秒以内に `tree` の `src` の子がディスクと一致、`watch.thread=true`・`targets=1` | AC-059、US4-1、FR-018 |
| E186 | `src\lib.rs` を選択 → 道具が `src\zz.rs` を作成 | `zz.rs` が並び順の位置、選択は `lib.rs` | US4-2 |
| E187 | `docs` を展開 → 折りたたむ → 道具が `docs\x.md` を作成 → `docs` を展開 | 展開直後の行に `x.md`（`watch.dir_reloads` が増えている） | US4-3、A-004 |
| E188 | 未展開の `burst` の中に道具が 10 ファイル作成 | `tree.listings` が増えない | US4-4、A-004 |
| E189 | Ctrl+P で一覧を作成（完了まで）→ Esc → 道具が `src\found.rs` 作成、`src\b.rs` を `renamed.rs` に → Ctrl+P `found`／`renamed`／`b.rs` | 候補にそれぞれ 1 件／1 件／`b.rs` なし | US4-5、FR-019 |
| E190 | `src\a.rs` を開く（保存済み、カーソル 10 行 5 列）→ 道具が 30 行の内容に書き換え | 2 秒以内に `hash` がディスクと一致、`notice="I-001"`、`cursor=(10,5)`、`dirty=false` | AC-060、US1-1・3、FR-006 |
| E191 | `outside\o1\x.txt` を開く（保存済み）→ 道具が書き換え | 2 秒以内に一致、I-001、`watch.targets=2` | AC-060、US1-2、FR-002 |
| E192 | E190 の `a.rs` → 道具が 3 行に書き換え | `cursor=(3, 3 行目の長さ以下)` | US1-3 |
| E193 | `src\b.rs` を非アクティブのまま開いておき、道具が書き換え → タブを切り替え | 切り替え前に probe の `tabs[b].hash` が新しい内容、I-001 | US1-6 |
| E194 | `a.rs` を編集（未保存）→ 道具が書き換え | 2 秒以内に `tabs[a].conflict=true`、`conflict_bar.visible=true`、タブの `hash` とディスクのハッシュが変化なし、バーの位置に `conflict_bar_bg` と `warning` の線の画素 | AC-061 前半、US2-1、FR-008 |
| E195 | E194 → 道具がさらに 2 回書き換え | バーは 1 つ（`conflict_bar.visible=true` のまま）、タブの `hash` は不変 | US2-4 |
| E196 | E194 → Alt+K → Ctrl+S | バーが消え `conflict=false`・`confirm_next=true`、`dialog="C-006"` → Esc で保存されない（ディスクのハッシュ不変）→ Ctrl+S → Alt+O で保存（ディスクがタブの内容） | AC-061 (1)、US2-2、FR-009 |
| E197 | もう一度競合を作る → Alt+R | `hash` がディスクと一致、`dirty=false`・`conflict=false`、Ctrl+Z で内容が変わらない | AC-061 (2)、US2-3、FR-010 |
| E198 | 競合のまま Ctrl+S（バーを選ばない） | `dialog="C-006"` → Esc | US2-5 |
| E199 | `big.txt`（2 MB）を編集して競合 → ［再読み込み］をクリック | 読み込み中 `conflict_bar.busy=true` と `notice="I-002"`（取り込めた場合）、完了でディスクの内容 | US2-8、FR-010、A-016 |
| E200 | 競合中に道具が UTF-8 でない内容を書く → Alt+R | `dialog` が E-102 相当 → OK → `conflict=true` のまま、`busy=false` | US2-7、FR-010 |
| E201 | `a.rs` を編集（未保存）→ 道具が削除 | 2 秒以内に `tabs[a].missing=true`・`dirty=true`、タブの位置に `[ディスク上に無し]` の画素 → Ctrl+S → ディスクに `a.rs`（ハッシュ＝タブの内容）、`missing=false`、`dialog` なし | AC-062、US3-1・2、FR-012 |
| E202 | `src\lib.rs`・`src\b.rs` を開く → 道具が `src` を `src_old` に名前変更 → 戻す（同じ更新日時・大きさ） | 両方 `missing=true` → 戻した後 `missing=false`・内容不変・I-001 なし | US3-3・4・6、FR-013 |
| E203 | 未編集の `missing` のタブのパスに道具が別の内容で作成 | 2 秒以内に再読み込み、I-001、`missing=false` | US3-7、M-26 |
| E204 | `.git\index` と `target\x.o` を道具が 1,000 回書き換え（その間 `watch.batches` を記録）→ `target\gen.rs` を開いて道具が書き換え | 1,000 回の間 `batches` の増加 0 → `gen.rs` は 2 秒以内に再読み込み（`targets` に `target` のフォルダ） | US4-8、FR-003、A-003、SC-007 |
| E205 | 監視中に `a.rs` を 20 回保存（`big.txt` 3 回を含む）、ツリーで作成・名前変更・削除を各 2 回（単位 #9） | `watch.reloads` の増加 0、競合 0、`notice` に I-001 なし、`tree` に `.tmp-` の行が 0（20 ms ごとの probe で）、行・候補の重複 0、操作 1 回あたりの `dir_reloads` ≤ 1／保存の直後に道具が書き換え（5 回）→ 5 回とも再読み込み | US5-1〜5、FR-021〜023、SC-005 |
| E206 | 2 つ目のウィンドウで同じ `a.rs` を開く → 1 つ目で編集・保存 | 2 つ目が 2 秒以内に再読み込み（`hash` 一致） | AC-082、US1-4、FR-016 |
| E207 | `WM_APP + 0x53`（overflow を予約）→ 道具が `burst` を展開した状態で 200 ファイル作成、`a.rs` を書き換え | `watch.overflows` が 1 増、5 秒以内に `burst` の子がディスクと一致、`a.rs` が再読み込み | US6-2、FR-024 |
| E208 | `ULIDE_PERF_WATCH_FAIL=1` で起動して `xw` を開く → 道具が `src\a.rs` を書き換え → タブで編集して Ctrl+S | `notice="W-201"`（1 回）、ツリー・編集は使える、`dialog="C-006"` | US7-1・2、FR-026、SC-012 |

**実装時の注記（2026-12-02、A-022〜A-024）**：
- E184 の「単位 #9 の起動直後と同じスレッドの数」は、同じ exe を `ULIDE_PERF_WATCH_OFF=1` で起動した値と比べる（版の違う exe を残さないため）。
- E192 の列は probe の 1 始まりの値で、`col ≤ 3 行目の長さ + 1` で判定する。
- E197・E198・E200 の Alt+R は、別のアプリが Alt+R をグローバルなホットキーとして持っている環境（`RegisterHotKey` が失敗する）では競合のバーの［再読み込み］のクリックで代える（同じ `ConflictReload` のコマンド。A-023）。ステップの詳細にどちらで行ったかを書く。
- E200 のエラーは E-101〜E-103 のどれか（UTF-8 でない内容は E-101 になる。spec FR-010 の範囲）。
- E204 の `target` は除外の設定（単位 #8 の `ULIDE_PERF_EXCLUDES=target`）を渡して起動する。既定の除外は `.git` だけ（設定は単位 #13）。
- 単位 #9 の E178（外部の削除の後もツリーの行が残る前提）は `ULIDE_PERF_WATCH_OFF=1` で起動し、E181 のスレッドの数は監視のスレッド 1 本を許す（A-024）。

## 3. `ulide-perf watchperf [--exe <path>]`（spec SC-001・SC-002・SC-005〜SC-009）

Release exe、ファイルキャッシュが温まった状態。時間は道具の外部操作の完了（閉じた直後）の QPC から probe の `marks.fsapply`（反映後の最初の描画）まで。

| 項目 | 手順 | 合格 | 記録名 |
| -- | -- | -- | -- |
| WP1 ツリーへの反映 | `xw` の `src` を展開、作成・名前変更・削除を各 20 回（毎回 300 ms 空ける） | 中央値 ≤ 500 ms、最大 ≤ 2,000 ms | `tree_apply_p50_ms`・`tree_apply_max_ms` |
| WP2 タブの再読み込み | ワークスペース内・外の保存済みのタブ各 20 回、2 つ目のウィンドウからの保存 10 回 | 中央値 ≤ 500 ms、最大 ≤ 2,000 ms | `reload_in_p50_ms`・`reload_out_p50_ms`・`reload_win2_p50_ms`・`reload_max_ms` |
| WP3 大量の変更 | `burst` を展開、10,000 ファイルを作成して全部削除（道具は全速）。その間 20 ms ごとにエディタへ文字入力、100 ms ごとに `SendMessageTimeout(WM_NULL, 100 ms)` | タイムアウト 0、入力 p95 ≤ 100 ms、最後の変更から `burst` の子の一致まで ≤ 5,000 ms（自然な overflow の回数は記録） | `burst_input_p95_ms`・`hangs`・`burst_settle_ms`・`overflows` |
| WP4 echo | 監視中の保存 20 回（1 MB 超 5 回を含む） | 再読み込み 0、`.tmp-` の行の表示 0 | `self_reloads`・`temp_rows` |
| WP5 アイドル | S2 を開き、外のファイルを 3 つ開いて 10 秒後から 5 秒 | CPU 時間の増加 ≤ 5 ms、`watch.batches` の増加 0 | `idle_cpu_ms`・`idle_batches` |
| WP6 アイドル CPU 率 | WP5 の状態で 60 秒（単位 #1 の `idle` と同じ計算） | ≤ 0.1% | `idle_cpu_pct` |
| WP7 メモリ | `ULIDE_PERF_WATCH_OFF=1` で S2＋外の 10 フォルダのファイル → 10 秒後の PWS（基準）、同じ状態を監視ありで → 10 秒後の PWS、続けて `burst` に 1,000 ファイルの作成と削除を 100 回 → 10 秒後の PWS | 監視ありの増加 ≤ 0.5 MB、100 回の後の追加の増加 ≤ 0.5 MB、PWS ≤ 30 MB | `watch_off_mb`・`watch_on_delta_mb`・`burst100_delta_mb` |
| WP8 スレッド | 起動直後／外のタブ 1 つ／外のタブ 10 フォルダ＋ワークスペース／全部閉じた後 | 監視のスレッドが 0／1／1／0（全部閉じて 1 秒以内） | `watch_threads` |
| WP9 除外の静けさ | `.git\index` を 1,000 回書き換え | `watch.batches` の増加 0、その間の IDE の CPU 時間 ≤ 20 ms | `excluded_batches`・`excluded_cpu_ms` |

出力：`{"kind":"watchperf","tree_apply_p50_ms":..,"tree_apply_max_ms":..,"reload_in_p50_ms":..,"reload_out_p50_ms":..,"reload_win2_p50_ms":..,"reload_max_ms":..,"burst_input_p95_ms":..,"hangs":0,"burst_settle_ms":..,"overflows":..,"self_reloads":0,"temp_rows":0,"idle_cpu_ms":..,"idle_batches":0,"idle_cpu_pct":..,"watch_off_mb":..,"watch_on_delta_mb":..,"burst100_delta_mb":..,"watch_threads":[0,1,1,0],"excluded_batches":0,"excluded_cpu_ms":..,"pass":..}`

後退なし（SC-011）：`startup`・`idle`（S1）・`idle --s2`・`latency --s2`・exe の大きさを単位 #9 と同じ手順で測る。

**実装時の注記（2026-12-02、A-022）**：
- WP2 の 2 つ目のウィンドウからの保存は、保存の内容がディスクに現れたのを道具が確かめた時刻を起点にする（別プロセスの保存の完了は直接見えないため）。
- WP7 は監視なし・ありを交互に 3 回ずつ起動し、10 秒後の PWS の中央値どうしで増加を判定する（起動ごとのばらつきが ±0.5 MB あり、1 回ずつでは +0.82／+0.17／−0.21 MB と揺れた）。100 回の作成・削除は最後の監視ありの起動で行い、同じ起動の最初の値と比べる。「PWS ≤ 30 MB」は 100 回の後の PWS で判定する。
- WP5・WP9 の IDE の CPU 時間は `QueryProcessCycleTime` のサイクルを TSC の周波数で時間に直して測る（`GetProcessTimes` は 15.625 ms 刻みで、≤ 5 ms・≤ 20 ms の判定に粗すぎる。実測 14 ms が 15.6／31.3／46.9 ms と出た）。基準の値は変えない。
- WP8 の「全部閉じた後」は、ワークスペースを閉じる操作が無いため、ワークスペースなしの起動で外のタブを閉じた後に測る（3 つ目の状態はワークスペース付きの別の起動）。

## 4. 道具の後始末

`xw-<乱数>`・`outside` は実行の終わりに消す。2 つ目のウィンドウは必ず終了させる（`Drop`）。試験用の環境変数は子プロセスにだけ渡す。

## 5. probe の追加（`ULIDE_PERF_READY` があるときだけ）

```json
"tabs":[{…単位 #4・#9…, "conflict":true, "confirm_next":false}],
"conflict_bar":{"visible":true,"busy":false,"keep":[x,y,w,h],"reload":[x,y,w,h]},
"watch":{"thread":true,"targets":2,"root_ok":true,"batches":12,"overflows":0,"stat_jobs":7,"reloads":3,"dir_reloads":5},
"notice":"I-001",
"marks":{ …既存…, "fsapply":123456789 }
```

- パス・ファイル名・内容は返さない（原則 V）。`watch` は数だけ。
