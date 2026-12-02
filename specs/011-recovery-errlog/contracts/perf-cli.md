# Contract: ulide-perf への追加（退避・復元・エラーログの E2E と測定）

単位 #1〜#10 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON、終了コード 0／1／2、測定中は触らない、
テスト用ファイルは `target/ulide-perf/data/`）は同じ。

**E2E の番号**：この単位は **E209〜E232**（24 ステップ）。E01〜E79 は単位 #1〜#4、E80〜E99 は #5、E100〜E114 は #6、E115〜E133 は #7、
E134〜E158 は #8、E159〜E183 は #9、E184〜E208 は #10。次の単位は E233 から。

**試験用の入口**（`ULIDE_PERF_READY` があるときだけ。M-54、A-011。perf 側の送信 `post_perf_fault` は `PostMessage`（実装：deviations.md #11））：`WM_APP + 0x54`（wParam 1＝UI のハンドラーの中でパニック、2＝Io のワーカーで
パニックするジョブ）。`WM_APP` の 0x50〜0x53 は既存（probe・DPI・IME・単位 #10 の overflow）。

## 0. データ領域の分離（全コマンド共通：R-16、A-018）

- `proc.rs` の起動の入口（`launch`・`launch_with_env`・`launch_opts`・`launch_cmdline*`）は、呼び出し側が `LOCALAPPDATA` を渡さなければ、毎回
  `target\ulide-perf\data\appdata-<乱数 8 桁>\` を作って `LOCALAPPDATA` として子プロセスにだけ渡す。`Ide` の `Drop` で IDE を終わらせた後に消す
  （消せなければ `Drop` の中で 5 回再試行する（100 ms 間隔）。それでも残る `appdata-*` は次の実行の始めに消す（実装：deviations.md #1））。
- 復元の試験は `DataArea::new()`（同じフォルダを続けて渡す。`Drop` で消す）を使う。
- 単位 #1〜#10 の E2E（E01〜E208）と測定がこの変更の後も同じ結果で合格すること（IDE の強制終了で残った退避内容が次の起動に影響しない）。
- 利用者の本物の `%LOCALAPPDATA%\UltraLightIDE` を読まない・書かない・消さない（道具の起動の前後で、そのフォルダの一覧と更新日時が変わらないことを
  `recoveryperf` の最後に確かめて `real_area_untouched` に記録する）。

## 1. 準備（`crates/perf/src/fixtures.rs`）

| 名前 | 内容 |
| -- | -- |
| `rc\` | 実行のたびに `rc-<乱数 8 桁>\` に作り直す：`a.rs`（20 行、LF）、`crlf.txt`（CRLF、BOM 付き）、`ro.txt`（読み取り専用の属性）、`secret.txt`（固有の文字列 `ZQX-SECRET-<乱数 8 桁>` を 3 行に含む）、`big10.txt`（10 MiB の UTF-8、LF）、`one.txt`（1 MB） |
| `crashed(area, n, size)` | データ領域 `area`（引数で受ける）に、異常終了したウィンドウのフォルダ（`<id>`、ロックなし＝開ける、`manifest.toml`、`tab-<i>.bin` を n 個・各 `size` バイト）を作る。目録は core の `write_manifest` で作る |
| `nowrite(dir)` | 単位 #9 の `DenyGuard(W)`（`icacls /deny`。`Drop` で必ず戻す） |

`ulide-perf` は `ulide-core`（ワークスペース内）に依存する（`write_manifest`・`fnv1a` を使うため。外部ライブラリの追加ではない）（実装：deviations.md #11）。ハッシュは FNV-1a 64（`ulide_core::buffer::fnv1a`）。タブの内容は probe の `hash`（既存）。

## 2. `ulide-perf e2e --only recovery`（E209〜E232）

判定は probe（`recovery`・`errlog`・`tabs`・`dialog`・`notice`・`hash`・`dirty`）、データ領域のファイル（一覧・内容のハッシュ・更新日時・`error*.log` の内容）、
プロセスの状態（スレッドの数・終了コード）。「N 秒以内」は probe を 20 ms ごとに読んで判定する。強制終了は `TerminateProcess`。

| ID | 手順 | 期待 | 対応 |
| -- | -- | -- | -- |
| E209 | 新しいデータ領域で起動 → 10 秒待つ → probe | データ領域にファイル・フォルダが 0、`recovery.dir=false`・`armed=false`・`scan_done=true`、ワーカーのスレッドなし（スレッドの数が単位 #10 の起動直後と同じ）、`errlog.thread=false`（`AppHandler` が `probe_errlog` を実装している前提）（実装：deviations.md #17） | US7-1、SC-008、FR-007・031、A-002・A-003 |
| E210 | `rc\a.rs` を開いて 5 文字入力 → 入力をやめて 6 秒 | `recovery.writes=1`、`<id>\tab-<n>.bin` のハッシュ＝タブの `hash`、`manifest.toml` のエントリ 1（`original_path` が a.rs）、`lock` は共有なしで開けない、`a.rs` のハッシュは不変 | US1-1、AC-008 前半、FR-001・004・005 |
| E211 | E210 の後 60 秒操作しない | `tab-*.bin`・`manifest.toml` の更新日時が不変、`recovery.timer_fires` の増加 0、`armed=false` | US1-2、AC-009、SC-003 |
| E212 | 300 ms ごとに 1 文字を 8 秒入力 → やめる | 入力の途中で最初の入力から 5.0〜6.0 秒に `writes` が 1 増える（最大待ち 5 秒：A-001 の PO 判断）、入力の間の増加はその 1 回だけ。やめた後、最後の入力から 6 秒以内にもう 1 回増え、内容が最後の入力まで含む | US1-3、BRL-007 1、A-001、SC28 |
| E213 | `crlf.txt`（BOM・CRLF）と新規タブに入力 → 6 秒 → 強制終了 → 同じデータ領域で再起動 | 編集可能状態の後に `dialog="C-003"`、`（1/2 件目）`（古い順）→ Alt+R → 2 件目 → Alt+R → タブ 2 つ（`dirty=true`、`hash` が強制終了直前の値と一致、`crlf.txt` は `UTF-8 (BOM)`・`CRLF` の表示、新規は「無題-n」）、`crlf.txt` のハッシュは不変、起動時の「無題-1」は無い | US2-1・5・8、AC-008、AC-010 (1)、SC-001 |
| E214 | E213 の後に Ctrl+Z | 内容が変わらない（Undo 履歴が空：A-014） | A-014 |
| E215 | 編集して 6 秒 → 強制終了 → 再起動 → Alt+D → 終了（未保存なし）→ 再起動 | 2 回目の起動で `dialog` なし、元のフォルダが無い | US2-2、AC-010 (2) |
| E216 | 編集して 6 秒 → 強制終了 → 再起動 → Esc → 再起動 | 2 回目も `dialog="C-003"`（同じ件数）、ファイルは消えていない | US2-4、S-43 |
| E217 | ウィンドウ A で編集して 6 秒（退避済み）→ 同じデータ領域でウィンドウ B を起動して 5 秒 → A を強制終了 → ウィンドウ C を起動 | B に `dialog` なし・A のフォルダは不変、C に `dialog="C-003"` | US2-3、AC-011、SC-004 |
| E218 | 異常終了のフォルダ 1 つ（`crashed(1, 1KB)`）で 2 つのウィンドウをほぼ同時に起動（10 回） | 毎回、`dialog="C-003"` は一方だけ | US2-7、SC-004、FR-012 |
| E219 | ウィンドウ 2 つで同じ `a.rs` を編集して退避 → 両方を強制終了 → 再起動 → Alt+R × 2 | 1 つ目は `a.rs`、2 つ目は表示名「a.rs（復元）」・パスなし（probe の `tooltip_dir` は無題・パスなしのタブで空文字なので、空文字をパスなしと判定する：試験側の修正。実装：deviations.md #20）、どちらの内容も一致 | US2-6、S-42 |
| E220 | 復元した `a.rs` を Ctrl+S | ディスクの `a.rs`＝タブの内容、そのタブの退避エントリが無くなる（`entries` が減る、`.bin` が無い） | US2-9、US3-1、BRL-007 3 |
| E221 | 退避の後に道具が元の `a.rs` を書き換え → 強制終了 → 復元 → Ctrl+S | `dialog="C-006"` → Esc でディスクは道具の内容のまま | US2-9、A-015、ASM-109 |
| E222 | 退避済みのタブを Ctrl+W →「保存せずに閉じる」(Alt+N 相当の C-004 のボタン) | そのタブの `.bin` とエントリが無くなる | US3-2 |
| E223 | 退避済みのタブで Ctrl+Z を保存済みまで → 6 秒 | `.bin` とエントリが無くなる、`dirty=false` | US3-3、A-004 |
| E224 | 未保存なしで正常終了（×） | 自分のフォルダが無い、`recovery\` が空なら無い。次の起動で `dialog` なし | US3-4、FR-010 |
| E225 | 退避済み＋未退避（入力の直後）の未保存のタブがあるまま × で閉じる → 再起動 | `dialog="C-003"`、復元した内容が × の直前の内容と一致（A-005） | US3-5、A-005 |
| E226 | `nowrite(<id>)` の状態で編集して 6 秒 | `notice="W-104"`、入力を続けられる（5 文字入力して `hash` が変わる）→ ガードを外して編集 → 6 秒以内に `notice` が W-104 でなくなり、`.bin` がタブの内容 | US4-1・2、AC-012、SC-005 |
| E227 | データ領域（`UltraLightIDE` の親）に `nowrite` → 起動して編集して 6 秒 | `notice="W-101"`、編集できる、`recovery.enabled=false` → ガードを外して編集 → 退避が成功し W-101 が消える | US4-3、A-008 |
| E228 | `crashed(3, 1KB)` で、2 件目の `.bin` を 1 バイト壊し、3 件目の `.bin` を消す → 起動 | 確認は 2 件（1・2 件目）、1 件目 Alt+R → 2 件目 Alt+R → 確認の前（走査の後）に `notice="W-103"`（3 件目の 1 件）、2 件目の復元で再び `notice="W-103"`（ハッシュの不一致 1 件）、1 件目だけタブになる、壊れた `.bin` は残る | US2-10、FR-017、A-007 |
| E229 | `secret.txt` を開いて編集 → 保存先を `nowrite` にして Ctrl+S（E-104）→ 退避先も `nowrite` にして 6 秒 → `WM_APP+0x54`(2) | `error.log` に `save_failed`・`snapshot_failed`・`worker_panic`（フレーム行あり）が各 1 行、`logs\` のすべてのファイルに `ZQX-SECRET-` が 0 件、`dialog="E-901"`（`RecoveryNote::Panicked` を受けた controller が出す（実装：deviations.md #18））、IDE は続く（入力できる） | US5-1・2、AC-013、SC-006、A-009 |
| E230 | 同じ保存の失敗を 30 秒の内に 3 回 | `save_failed` の行は 1（エラーのパスを常に保存先にそろえる `with_path` による。原子的な保存の一時ファイルのパスが残ると重複抑止が効かない）（実装：deviations.md #22） | US5-4、FR-027 |
| E231 | `error.log` を 499,900 バイト・`error.1.log` を 500,000 バイトの既存の行で埋める → 別々のパスの保存の失敗を 5 回 | `error.log`＋`error.1.log` ≤ 1,000,000、最後の失敗の行が `error.log` の最後、ローテーションが起きた（`error.1.log` の先頭が以前の `error.log` の先頭） | US6-1、AC-014、SC-007 |
| E232 | `a.rs` に入力して 6 秒（退避）→ さらに 3 文字入力 → 1 秒後に `WM_QUERYENDSESSION`（`SendMessageTimeout`）→ `TerminateProcess` → 再起動 → Alt+R | 復元した内容が最後の 3 文字まで含む、`dialog` は出なかった（シャットダウンの間） | US8-1、FR-022、S-29 |

E232 の後に、UI スレッドのパニック（`WM_APP+0x54`(1)）を 1 回：入力して 6 秒 → パニック → プロセスが終わる（終了コード ≠ 0）→ `error.log` に `ui_panic` とフレーム、再起動で `dialog="C-003"`（US5-3、ADR-015）を **E232 の追加の確認** として行う。

## 3. `ulide-perf recoveryperf [--exe <path>]`（spec SC-008〜SC-015）

Release exe、基準機（DEP-001）。各項目は独立に IDE を起動する（データ領域は毎回新しい）。

| 項目 | 手順 | 合格 | 記録名 |
| -- | -- | -- | -- |
| RP1 起動（跡なし） | `startup` と同じ手順（コールド 20 回）を新しいデータ領域で。単位 #10 の基準値（`target\ulide-perf\baseline\startup.json` の `median_ms`・`exe_bytes`）と比べる。ファイルが無ければ `startup_clean_delta_ms` は null で判定しない（実装：deviations.md #21） | 中央値 ≤ 100 ms、単位 #10 の中央値 +1 ms 以内、起動から 10 秒でデータ領域のファイル 0、ワーカーのスレッド 0 | `startup_clean_p50_ms`・`startup_clean_delta_ms`・`area_files_10s`・`worker_threads_10s` |
| RP2 起動（跡あり） | `crashed(3, 1 MB)` を毎回作り直してコールド 20 回。READY のイベント → `dialog="C-003"` かつ TaskDialog のウィンドウが見える（`EnumThreadWindows`）まで。毎回 Esc で閉じて終了 | READY の中央値が RP1 の +2 ms 以内、確認まで中央値 ≤ 300 ms | `startup_crash_p50_ms`・`startup_crash_delta_ms`・`dialog_after_ready_p50_ms` |
| RP3 アイドル | `rc\a.rs` を開いて入力 → 退避の完了 → 10 秒後から 60 秒（単位 #1 の `idle` の計算） | CPU ≤ 0.1%、`timer_fires` の増加 0、`writes` の増加 0、`.bin`・目録の更新日時が不変 | `idle_dirty_cpu_pct`・`idle_timer_fires`・`idle_writes` |
| RP4 入力の遅延 | `big10.txt` を開く（`ULIDE_PERF_OPEN`）。10 回：1 文字入力 → 5.2 秒待つ（退避が始まる）→ `recovery.in_flight=1` を確かめて 20 ms ごとに 10 文字。`ULIDE_PERF_INPUT_LOG`（M-05）の受信 → 転送完了 | 100 標本の p95 ≤ 16.7 ms、発火 1 回の UI 側の処理 `ui_us_last` の最大 ≤ 1,000 µs | `snap_input_p95_ms`・`snap_ui_us_max` |
| RP5 退避の費用 | 10 MB・1 MB・100 KB のタブで各 10 回：入力 → 退避の完了まで（`key_to_done_ms_last`）とワーカーの時間（`worker_ms_last`） | 10 MB：ワーカーの中央値 ≤ 300 ms、入力から完了まで最大 ≤ 6,000 ms。1 MB ≤ 40 ms、100 KB ≤ 15 ms（ワーカーの中央値） | `snap10m_worker_p50_ms`・`snap10m_key_to_done_max_ms`・`snap1m_worker_p50_ms`・`snap100k_worker_p50_ms` |
| RP6 メモリ | `big10.txt` で退避の前後の PWS を 10 ms ごと（退避の開始の 1 秒前〜完了の 2 秒後）、終わってから 10 秒後のアイドルの PWS | 一時的な増加の最大 ≤ 2 MB、完了の 2 秒後の差 ≤ 0.2 MB、アイドルの PWS ≤ 30 MB | `snap_peak_delta_mb`・`snap_after_delta_mb`・`idle_pws_mb` |
| RP7 復元 | `crashed(1, 1 MB)`・`crashed(1, 10 MB)` で各 10 回：Alt+R の送信 → probe の `tabs` に復元したタブが現れ最初の描画を終えるまで | 1 MB 中央値 ≤ 200 ms、10 MB 中央値 ≤ 500 ms（NFR-007 と同じ値） | `restore1m_p50_ms`・`restore10m_p50_ms` |
| RP8 ログの費用 | 別々のパスの保存の失敗を 50 回（`nowrite` のフォルダ）。probe の `errlog` | `record_us_p95` ≤ 50 µs（直近 64 回。最大は記録だけ）、各回の `write_ms_last` の中央値 ≤ 5 ms、エラー前は `errlog.thread=false`（実装：deviations.md #26） | `log_record_us_max`・`log_record_us_p95`・`log_write_p50_ms`・`log_thread_before` |
| RP9 大きさ | `ulide.exe` の大きさを単位 #10 の記録と比べる | 増加 ≤ 250 KB（PO 判断で 80 KB から改訂：deviations.md #27）、合計 ≤ 10 MB | `exe_delta_kb`・`exe_mb` |

出力：`{"kind":"recoveryperf","startup_clean_p50_ms":..,"startup_clean_delta_ms":..,"area_files_10s":0,"worker_threads_10s":0,"startup_crash_p50_ms":..,"startup_crash_delta_ms":..,"dialog_after_ready_p50_ms":..,"idle_dirty_cpu_pct":..,"idle_timer_fires":0,"idle_writes":0,"snap_input_p95_ms":..,"snap_ui_us_max":..,"snap10m_worker_p50_ms":..,"snap10m_key_to_done_max_ms":..,"snap1m_worker_p50_ms":..,"snap100k_worker_p50_ms":..,"snap_peak_delta_mb":..,"snap_after_delta_mb":..,"idle_pws_mb":..,"restore1m_p50_ms":..,"restore10m_p50_ms":..,"log_record_us_max":..,"log_record_us_p95":..,"log_write_p50_ms":..,"log_thread_before":false,"exe_delta_kb":..,"exe_mb":..,"real_area_untouched":true,"idle_files_changed":..,"snap_input_samples":..,"pass":..}`（`idle_files_changed`〔RP3 の更新日時の変化数、0 で合格〕・`snap_input_samples`〔RP4 の標本数〕は `pass` の直前に追加のキー）（実装：deviations.md #21）

RP1・RP2 のコールドは `ULIDE_PERF_RAMMAP` があるときだけ。環境変数 `ULIDE_PERF_ONLY=RP6,RP8` のように項目名をコンマで並べると、`recoveryperf` は指定の項目だけを測る（他は「測っていない」になり合否は出ない。原因の調査用：実装：deviations.md #28）。RP9 の exe の基準は specs/010 の 1,816,064 B（実装：deviations.md #21）。

後退なし：`startup`・`idle`（S1）・`idle --tabs 3 --dirty 1`・`latency`・`latency --s2`・`open`（S3）を単位 #10 と同じ手順で測る。

## 4. `ulide-perf recoverykill [--runs 20] [--exe <path>]`（AC-096、SC-002、A-012）

1 回の試行（データ領域は試行ごとに新しい）：`rc\a.rs` のコピーを開く → 「1〜3 秒の連続入力（50〜150 ms ごとに 1 文字、試行ごとに決まった乱数の種）→ 5.5〜8 秒の間」を 2〜4 回 → 最後の間の後 0〜4.5 秒のランダムな時刻（この間も入力を続ける）に `TerminateProcess` → 再起動 → Alt+R → probe の内容を取る。
道具は送った文字と時刻を記録し、「強制終了の 5 秒以上前に送り、その後 5 秒以上の間があった文字」の列が復元した内容の接頭辞として含まれるかを判定する。

連続入力の試行（A-001 の PO 判断で合否に含める）：20 秒の連続入力（100 ms ごと）の途中（8〜18 秒）で強制終了 × 5 回。強制終了の `GUARANTEE_MARGIN_MS`（最大待ち 5 秒＋余裕 1 秒＝6 秒）以上前に送った入力がすべて復元した内容に含まれることを判定し、失われた入力の秒数は `continuous_lost_s` に記録する（実装：deviations.md #21）。

出力：`{"kind":"recoverykill","runs":20,"passed":20,"failures":[],"continuous_lost_s":[..],"continuous_runs":5,"continuous_failures":[],"guarantee_margin_s":6,"pass":true}`

## 5. probe の追加（`ULIDE_PERF_READY` があるときだけ）

`"recovery":{"enabled":..,"dir":..,"entries":..,"armed":..,"timer_fires":..,"writes":..,"removes":..,"failures":..,"pending":..,"in_flight":..,"ui_us_last":..,"worker_ms_last":..,"key_to_done_ms_last":..,"candidates":..,"scan_done":..}`、
`"errlog":{"thread":..,"records":..,"written":..,"dropped":..,"suppressed":..,"record_us_max":..,"record_us_p95":..,"write_ms_max":..,"write_ms_last":..}`（`record_us_p95`＝直近 64 回の `record` の時間の p95〔最も近い順位、64 個の環〕、`write_ms_last`＝最後の書き込みの時間。実装：deviations.md #26）。パス・内容を含めない。既存の `dialog` は C-003 のとき `"C-003"`、`notice` は W-101〜W-104 の ID。
