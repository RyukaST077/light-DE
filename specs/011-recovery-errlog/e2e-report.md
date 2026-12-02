# E2E・測定の記録：未保存内容の退避・復元とエラーログ（単位 #11）

**Feature**: `specs/011-recovery-errlog` | **Date**: 2026-12-03

## 1. プライバシー（T045、FR-025・FR-035、AC-013）

### 1.1 エラーログの記録の呼び出し（`crates/app/src`・`crates/core/src` をすべて列挙）

| 呼び出し元 | module / event | level | kind・code | path | detail |
| -- | -- | -- | -- | -- | -- |
| `controller.rs` `log_file_error`（保存の失敗、`Internal` を除く） | `fileio` / `save_failed` | ERROR | あり | 保存先のパス（`PlatformError.path`、`file_flow` の `with_path`） | なし |
| 同（読み込みの失敗：`PermissionDenied`・`Locked`・`Io`） | `fileio` / `load_failed` | WARN | あり | 開くファイルのパス | なし |
| `controller.rs` `clip_set`（クリップボードの確保の失敗 `Internal`） | `clipboard` / `alloc_failed` | WARN | kind のみ | なし | なし |
| `controller.rs`（監視のあふれ） | `watch` / `watch_overflow` | WARN | なし | なし | なし |
| `tree_ops.rs` `show_op_error`（`Internal` を除く） | `treeops` / `op_failed` | ERROR | あり | なし（名前も載せない） | なし |
| `recovery_flow.rs`（退避の失敗） | `recovery` / `snapshot_failed` | ERROR | あり | タブのパス（無題なら無し。退避ファイルのパスではない） | なし |
| `recovery_flow.rs`（退避フォルダの作成の失敗） | `recovery` / `dir_failed` | ERROR | あり | データ領域の `recovery\`（利用者のファイルではない） | なし |
| `recovery_flow.rs`（壊れた退避内容） | `recovery` / `invalid_entry` | WARN | なし | データ領域の `recovery\` | 固定の文字列・件数 |
| `recovery_flow.rs`（復元の読み込み・破棄の失敗） | `recovery` / `restore_failed` | ERROR | なし | なし | `Text("discard")` または `Kv("code", n)` |
| `diag.rs` `on_panic` | `panic` / `ui_panic`・`worker_panic` | ERROR | `Internal` | なし | `Text("thread=<固定の名前>")`、フレーム（モジュールのファイル名＋オフセット） |

- `Detail` の型は `Text(&'static str)`・`Kv(&'static str, u64)`・`Keys(Vec<&'static str>)` だけで、実行時の任意の文字列（ファイルの内容・パニックの文言）を入れられない（型で保証）。
- `path` は利用者が開いた・保存しようとしたファイルのパスか、データ領域の中のフォルダだけ。`dir_failed`・`invalid_entry` の `recovery\` はタブ・保存先ではないが、データ領域のパスで内容を含まない（M-015 の記録する事象の表に注記）。
- パニックフック（`diag.rs` `on_panic`）は `PanicHookInfo` の文言・場所を読まない。元のフック（標準エラーへの表示）は呼ぶが、アプリは windows サブシステムで標準エラーの出力先が無く、ログのファイルには書かない。LG06（`crates/app/tests/panic_hook.rs`）で文言の目印・ソースのファイル名がログに無いことを確認。
- LG07（秘密の文字列を含むタブでの保存の失敗・退避の失敗）で `FakeFs::appended` に秘密の文字列が無いことを確認。

### 1.2 probe

- `RecoveryProbe`（enabled・dir・entries・armed・timer_fires・writes・removes・failures・pending・in_flight・ui_us_last・worker_ms_last・key_to_done_ms_last・candidates・scan_done）と `ErrlogProbe`（thread・records・written・dropped・suppressed・record_us_max・record_us_p95・write_ms_max・write_ms_last）は真偽値と数値だけで、パス・内容を持たない（`crates/platform/src/ui.rs` の型で保証）。`perf.rs` の出力も同じ名前の数値だけ。

### 1.3 判定

合格。ログ・probe・測定記録にファイルの内容・パニックの文言は出ない。

## 2. E2E（T047〜T054・T056、2026-12-03）

Release 版で `ulide-perf e2e`（E01〜E232、全グループ）を実行し、**231/231 合格**（12 分 1 秒。E01〜E208 の 207 ステップ＋この単位の 24 ステップ。番号の欠けは単位 #10 までと同じ）。
各起動は `target\ulide-perf\data\appdata-<乱数>\` を `LOCALAPPDATA` として受け取り（contracts/perf-cli.md §0）。`appdata-*`・`rc-*` は `Drop` で消し、残りは次の実行の始めに消す（この記録の作成時は `target\ulide-perf` の一覧を読む権限が無く、残りの有無は一覧では確かめていない）。
画面の取り込みは `--shots` を付けた実行のときだけ（今回は付けていない。判定は probe・データ領域のファイル・プロセスの状態）。

### 2.1 途中で直したもの

| 回 | 結果 | 原因と修正 |
| -- | -- | -- |
| 1（`--only recovery`） | 20/24 | E209：`AppHandler::probe_errlog` が無かった → 実装。E219：試験の誤り（無題の `tooltip_dir` は空文字）→ 判定を修正。E229：`PerfPanic` のパニックが結果を返さず E-901 が出ない → `RecoveryNote::Panicked` で E-901。E230：退避が無くデータ領域の `UltraLightIDE\` も無いと `append_locked` が `logs\` を作れない → 2 段まで作る（PW08c） |
| 2（`--only recovery`） | 23/24 | E230：保存の失敗のログのパスが原子的な保存の一時ファイル（毎回違う名前）で重複抑止が効かない → `with_path` は常に保存先のパス |
| 3（全体） | 229/231 | E79・E114（単位 #4・#6 のアイドルの CPU）：測る直前の編集の 5 秒後の 1 回限りの退避（ADR-011、仕様どおり）が測定の窓に入った → probe の `recovery_settled` で退避が終わってから測る（基準は変えていない。修正後 CPU +0） |
| 4（全体） | **231/231** | — |
| 5（全体、最終） | **231/231** | 性能の修正（deviations.md #24〜#27）と完了前のレビューの修正（#29：古い退避がシャットダウンの同期の退避を上書きしない）の後の Release 版（2,057,216 B）で再実行。1 回目の再実行は品質ゲートの別セッションの起動と重なりフォーカスを失って E79 で中断したため、何も並行させずにやり直した |

A-001（PO 判断：連続入力の最大待ち 5 秒）に合わせ、E212 は「入力の途中で最初の入力から 5.0〜6.0 秒に 1 回、やめた後は最後の入力から 6 秒以内にもう 1 回」を確かめる（実測 5,047 ms・2,328 ms）。

### 2.2 E209〜E232 の結果（4 回目。5 回目も同じく全件合格）

| ID | 判定 | 内容 |
| -- | -- | -- |
| E209 | PASS | after 10 s: area has 0 files, recovery.dir=false armed=false scan_done=true, errlog.thread=false; app threads 0 and process threads 4 equal the unit #10 startup |
| E210 | PASS | after 5 chars and 6 s: writes=1 (1 more), 1 tab-*.bin whose hash equals the tab, manifest has 1 entry for a.rs, lock is held, a.rs on disk unchanged |
| E211 | PASS | 60 s idle: timer_fires 1 (+0), writes 1 (+0), armed=false; tab-*.bin and manifest.toml keep their size and modification time |
| E212 | PASS | 27 chars at 300 ms intervals: +1 at 5047 ms after the first input while typing (5000..6000, max wait 5 s); +1 at 2328 ms after the last input (<= 6000); the .bin equals the content after the last input |
| E213 | PASS | C-003 (2 left) -> Alt+R -> C-003 (1 left) -> Alt+R -> 2 dirty tabs in the original order whose hashes equal the state at the kill; crlf.txt shows "UTF-8 (BOM)" / "CRLF"; crlf.txt on disk unchanged; no leftover startup untitled tab; scan_done=true |
| E214 | PASS | Ctrl+Z in each of the 2 restored tabs changed nothing (hash same, still dirty): the undo history is empty |
| E215 | PASS | restart -> C-003 -> Alt+D -> exit (no unsaved tab) -> restart: no dialog (scan_done=true, candidates=0), the original folder is gone |
| E216 | PASS | C-003 (1 left) -> Esc -> restart: C-003 again (1 left) -> Esc; the crashed folder's files are unchanged (size and hash) |
| E217 | PASS | B started beside A: no dialog in 5 s (scan_done), A's folder unchanged; after A was killed, C shows C-003 (1 left); B still has no dialog |
| E218 | PASS | 10 runs of two near-simultaneous windows on one crashed folder: exactly one C-003 each time (the other window finished its check without a dialog); slowest decision 37 ms |
| E219 | PASS | two windows edited the same a.rs: restore shows a.rs (path kept) and "a.rs（復元）" (no path); both contents equal the state at the kill; a.rs on disk unchanged |
| E220 | PASS | Ctrl+S on the restored a.rs: disk equals the tab; entries 2 -> 1 (0 ms after saving), .bin files 2 -> 1, manifest has 1 entr(ies); the other tab keeps its entry |
| E221 | PASS | a.rs rewritten by the tool after the snapshot -> kill -> restore -> Ctrl+S shows "C-006" -> Esc: the disk keeps the tool's content, the tab stays dirty |
| E222 | PASS | Ctrl+W -> C-004 -> discard: entries 0 and no .bin after 0 ms (removes=1) |
| E223 | PASS | 1 Ctrl+Z back to the saved state: entries 0 and no .bin 4744 ms after the last undo, dirty=false |
| E224 | PASS | close (x) with no unsaved tab: own folder removed, recovery\ removed (empty); next start: no dialog (candidates=0) |
| E225 | PASS | a backed-up tab (edited again afterwards) and a never-backed-up new tab, then x: restart shows C-003 (2); after two Alt+R both tabs equal the state just before the close |
| E226 | PASS | write-protected folder: W-104 5030 ms after the edit (failures=1), typing continued; after restoring access the next edit was backed up 4971 ms later, W-104 is gone and the .bin equals the tab |
| E227 | PASS | data area write-protected: W-101 5014 ms after the edit with recovery.enabled=false, typing continued; after restoring access the next edit was backed up 4986 ms later, W-101 is gone |
| E228 | PASS | 3 entries (2nd .bin altered by 1 byte, 3rd .bin deleted): W-103 (1 invalid entry logged) before the first C-003 (2 left); after two Alt+R, W-103 again for the hash mismatch (2 invalid_entry lines); only the first entry became a tab; the broken .bin stays |
| E229 | PASS | E-104 on the failed save, snapshot failure, worker panic -> E-901 and the IDE kept running; error.log has exactly 1 save_failed, 1 snapshot_failed, 1 worker_panic (with frames); 1 log file(s) contain no secret marker |
| E230 | PASS | 3 identical failed saves in 1.0 s: 1 save_failed line; errlog Some((3, 1, 2)) |
| E231 | PASS | error.log 1030 + error.1.log 499900 = 500930 bytes (<= 1,000,000); rotation happened (error.1.log starts with the old error.log); the last failure is the last line of error.log; errlog Some((5, 5, 0)) |
| E232 | PASS | QUERYENDSESSION answered TRUE (writes 1 -> 2), no dialog; kill -> restart -> Alt+R restored the content including the last 3 chars. UI panic: exit code 0xC0000409, error.log has ui_panic with frames, restart shows C-003 |

## 3. 性能（T057、2026-12-03、基準機 DEP-001、Release）

exe：`target\release\ulide.exe` 2,054,656 B（単位 #10 の 1,816,064 B から +238,592 B）で測った。すべて `ulide-perf` の出力（1 行の JSON）から転記した。最後の修正（deviations.md #29）の後の exe は 2,057,216 B（+241,152 B＝+235.5 KB、≤ 250 KB）で、E2E は 231/231（§2.1 の 5 回目）。#29 は古い revision の項目を書かないための比較だけで、測定の値には影響しない。

### 3.1 `recoveryperf`（RP1〜RP9）：**PASS**

| SC | 項目 | 値 | 基準 | 判定 |
| -- | -- | -- | -- | -- |
| SC-008 | `startup_clean_p50_ms`（ウォーム、20 回） | 34.30 ms | ≤ 100 ms | PASS |
| SC-008 | `startup_clean_delta_ms` | null | 単位 #10 から +1 ms 以内 | 判定なし（下の注） |
| SC-008 | `area_files_10s`・`worker_threads_10s` | 0・0 | 0・0 | PASS |
| SC-009 | `startup_crash_delta_ms` | −4.71 ms（`startup_crash_p50_ms` 29.59） | ≤ +2 ms | PASS |
| SC-009 | `dialog_after_ready_p50_ms` | 31.09 ms | ≤ 300 ms | PASS |
| SC-010 | `idle_dirty_cpu_pct`・`idle_timer_fires`・`idle_writes`・`idle_files_changed` | 0.00 %・0・0・0 | ≤ 0.1 %・0・0・0 | PASS |
| SC-011 | `snap_input_p95_ms`（100 標本）・`snap_ui_us_max` | 1.56 ms・261 µs | ≤ 16.7 ms・≤ 1,000 µs | PASS |
| SC-013 | `snap10m_worker_p50_ms`・`snap10m_key_to_done_max_ms` | 96.66 ms・5,184.74 ms | ≤ 300 ms・≤ 6,000 ms | PASS |
| SC-013 | `snap1m_worker_p50_ms`・`snap100k_worker_p50_ms` | 15.80 ms・9.01 ms | ≤ 40 ms・≤ 15 ms | PASS |
| SC-012 | `snap_peak_delta_mb`・`snap_after_delta_mb`・`idle_pws_mb` | +0.01 MB・+0.01 MB・14.65 MB | ≤ 2 MB・≤ 0.2 MB・≤ 30 MB | PASS |
| SC-013 | `restore1m_p50_ms`・`restore10m_p50_ms` | 13.66 ms・43.66 ms | ≤ 200 ms・≤ 500 ms | PASS |
| SC-014 | `log_record_us_p95`（直近 64 回）・`log_record_us_max`（記録のみ） | 16 µs・58 µs | p95 ≤ 50 µs | PASS |
| SC-014 | `log_write_p50_ms`・`log_thread_before` | 0.38 ms・false | ≤ 5 ms・false | PASS |
| SC-015 | `exe_delta_kb`・`exe_mb` | +233.0 KB・1.96 MB | ≤ 250 KB（PO 判断）・≤ 10 MB | PASS |
| — | `real_area_untouched` | true | true | PASS |

- SC-008 の単位 #10 との差：単位 #10 の起動の記録ファイル（`target\ulide-perf\baseline\startup.json`）が無く、単位 #10 の実装は未コミットで作り直せないため `startup_clean_delta_ms` は null（判定しない：deviations.md #21）。代わりに同じ `ulide-perf startup`（ウォーム、20 回）の中央値を単位 #10 の記録（74.6 ms、specs/010 e2e-report）と比べると 29.5 ms で、増えていない（同じ日の同じ条件の比較ではないので参考値）。コールド（RAMMap、管理者）は今回は測っていない。
- 当初の測定で不合格だった項目と直したもの（基準は SC-015 の PO 判断を除き変えていない）：
  - RP5 `snap100k_worker_p50_ms` 16.72 ms → 9.01 ms：退避用の簡素な原子的置換（deviations.md #24）。
  - RP6 `snap_after_delta_mb` +0.46〜0.48 MB → +0.01 MB：チャンクの配列を作らずに書く（#25）。
  - RP8：p95 と 1 件ずつの書き込み時間で測る（SC-014 の定義どおり。#26）。`log_write_p50_ms` は累積の最大の中央値だった 2.84〜5.22 ms → 1 件ずつの中央値 0.38 ms。
  - RP9 +274 KB → +233 KB：縮小（−42,496 B）と、SC-015 の上限の 80 KB → 250 KB の改訂（PO 判断、#27）。

### 3.2 `recoverykill --runs 20`（SC-001・SC-002）：**PASS**

- 20/20 合格（`failures` []）。
- A-001 の連続入力（100 ms 間隔、8〜18 s で強制終了）5/5 合格：強制終了の 6 s 以上前の入力はすべて復元された（`guarantee_margin_s` 6）。
- `continuous_lost_s`（参考、A-001 の PO の判断の材料）：0.05・1.66・2.07・1.44・3.43 s。最大待ち 5 秒により、打ち続けていても失うのは最後の約 5 秒以内（最大 3.43 s）。

### 3.3 既存の基準（退避・ログを入れた後も変わらないこと）

| コマンド | 値 | 基準 | 判定 |
| -- | -- | -- | -- |
| `startup --runs 20`（ウォーム） | 中央値 29.47 ms、p95 68.79 ms、最大 75.24 ms、失敗 0 | ≤ 100 ms | PASS（ウォームは参考） |
| `idle`（S1） | PWS 最大 1.52 MB、CPU 平均 0.00 %、子プロセス 0 | ≤ 30 MB・≤ 0.1 %・0 | PASS |
| `idle --tabs 3 --dirty 1` | PWS 最大 2.50 MB（記録のみ）、CPU 平均 0.00 %、子プロセス 0 | ≤ 0.1 %・0 | PASS |
| `latency` | 入力 p50 1.69 ms、p95 2.90 ms、最大 4.46 ms、失敗 0/100 | p95 ≤ 16.7 ms | PASS |
| `latency --s2` | p50 1.47 ms、p95 2.78 ms、失敗 0/100 | p95 ≤ 16.7 ms | PASS |
| `open`（10 MB、20 回） | p50 15.39 ms、p95 20.05 ms、最大 23.51 ms、失敗 0 | ≤ 500 ms | PASS |

### 3.4 実行ファイルの増分の内訳（リンカーのマップ、縮小の後）

単位 #10 の exe はマップ付きで作り直せないため、この単位の名前を持つ関数だけを数えた（LTO で他の関数へ展開された分は呼び出し元に数えられる）。

| 部分 | 大きさ（`.text`） |
| -- | -- |
| `ulide_core::recovery`（走査 `Store::scan` 18.7 KB、`ensure_own` 5.2 KB、目録の読み書き、`Schedule`） | 約 50 KB |
| `ulide_core::errlog`（`write_one` 6.0 KB、`record` 3.4 KB ほか） | 約 15 KB |
| `ulide::recovery_flow`・`controller`（`session_ending` 6.0 KB、`apply_recovery`）・`Tabs::open_restored` | 約 15 KB |
| Win32（`append_locked`・`create_lock`・`try_claim_lock`・`diag` のパニックフック・`atomic_replace_parts`） | 約 7 KB |
| 残り（`controller::on_notify`・`workers::worker_loop` などへ展開された退避・ログの処理、probe の出力、`.rdata` の文字列・表、`.pdata`） | 約 150 KB |

縮小（−42,496 B）：エラーログの待ち行列を `mpsc` から `Mutex<VecDeque>`＋`park`／`unpark` に（チャネルの 3 種の実装の展開 約 10 KB）、`Schedule` のタブの表を `HashMap` から線形探索の `Vec` に（`hashbrown` の展開）、候補の並べ替えを標準の安定ソートから挿入ソートに（約 7 KB）。

## 4. 完了前の確認（T058、2026-12-03）

- `quality-gate`：関連する過去の教訓は 0 件。`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked` は合格（2,183 件合格、0 件失敗）。
- 差分全体を別セッションで見る仕組み（`quality-gate-fork`）は 480 秒で時間切れになり結論を返さなかった（単位 #10 と同じ）。代わりに、この単位の製品のコード（`recovery/{schedule,store,manifest}.rs`・`errlog.rs`・`platform/src/fs.rs`・`fake.rs`・Win32 の `fs.rs`・`fs/atomic.rs`・`fs/lock.rs`・`diag.rs`・`recovery_flow.rs`・`workers.rs`・`file_flow.rs`・`controller.rs` の該当部分）を、新しい別のエージェント（Opus、読むだけ）が確かめた。
  - 欠陥 1 件（確認済み）：シャットダウンの同期の退避（`session_ending`）の後に、Io のキューに残っていた古い退避が新しい内容と目録を上書きしうる → `Store` がタブごとの書けた最新の revision より古い項目を書かないように修正（deviations.md #29、ST05b）。修正の後に fmt・clippy・テストと E2E 231/231 を再実行して合格。
  - 可能性の指摘（直していない。この単位の受入条件には影響しない）：
    - 走査でロックの無いフォルダを消す処理と、他のウィンドウのフォルダの作成がマイクロ秒の幅で重なると、そのウィンドウの新しい退避内容を消しうる（そのウィンドウが次に異常終了したときに W-103 になる）。
    - 自分のフォルダが消えて作り直した後（deviations.md #6）、そのまとまりに無かったタブは次に編集されるまで新しいフォルダに退避が無い。
    - ログのスレッドがパニックした瞬間と記録の依頼が重なると、`dropped` の数が 1 少なくなりうる（統計だけ。止まらない）。
- 結論：READY。
