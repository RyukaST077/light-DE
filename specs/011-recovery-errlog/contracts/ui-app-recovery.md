# Contract: ui の文言と app の流れ（退避・復元・ログ）

`cargo test -p ulide-ui`（MS）、`cargo test -p ulide-app`（RF・LG・WK）。app のテストは既存の `FakeWindow`（`timers`・`timer_log`・`dialogs`）と
`FakeFs`・`FakePaths`（`data_dir = C:/d/UltraLightIDE`）、`UtcClock`。時刻は `RecoveryFlow` に注入する `now`（テスト用の `Instant` の基準）。

`RecoveryFlow` は作業を `Out`（`Job`／`Dialog`／`Notice`／`ClearNotice`／`Log`／`TabAdded`／`Activate`／`CloseTab`）の値で返し、controller の `apply_recovery` が実行する。RF の期待はその `Out` の列と、controller 経由の `FakeWindow`・`FakeFs` の呼び出しの両方で判定する（実装：deviations.md #14・15）。`Store` は最初のジョブで遅延生成する（実装：deviations.md #12）。既存の controller のテスト 4 件はタイマー 4 を無視する形に直した（実装：deviations.md #12）。

## 1. 文言（MS01〜MS08、`ui/src/messages.rs`）

| ID | 呼び出し | 期待 |
| -- | -- | -- |
| MS01 | `c003_task("C:\work\a.rs", "2026/11/27 10:30:12", 1, 3)` | 主文「前回、異常終了したウィンドウの未保存の内容が残っています。復元しますか？」、補足に `C:\work\a.rs` と `退避日時：2026/11/27 10:30:12（1/3 件目）`、情報アイコン、ボタン 121「復元する(R)」（既定）・122「破棄する(D)」、取り消しあり（Esc・×） |
| MS02 | パスに U+202E | 共通 §3.13 の `\u{202E}` の表示 |
| MS03 | `w101()` | 00_Screen_Common の W-101 の文言と一致 |
| MS04 | `w102()` | W-102 と一致 |
| MS05 | `w103(2, "C:\d\UltraLightIDE\recovery\X")` | 「復元できない退避内容がありました（2 件）。場所：C:\d\…\X」 |
| MS06 | `w104(cause_text(DiskFull, 0x70))` | 「未保存の内容を自動退避できませんでした。{原因}（再試行しています）」 |
| MS07 | `restored_name("main.rs")` | `main.rs（復元）` |
| MS08 | `BTN_RESTORE`・`BTN_DISCARD_RESTORE` | 121・122。既存の 101〜105 と重ならない |

## 2. 退避の流れ（RF01〜RF22）

| ID | 操作 | 期待 |
| -- | -- | -- |
| RF01 | 起動（`AppHandler::new`）→ 最初の描画 | `FakeFs` の呼び出しは `stat(C:/d/UltraLightIDE/recovery)` の 1 回だけ（最初の描画の後の `after_first_paint` が 1 回、`win` を取らない）。ワーカーは作られない（`workers=None`）。タイマー 4 は無い（実装：deviations.md #12・14） |
| RF02 | 1 文字入力 | `set_timer(4, 5000)` が 1 回。`FakeFs` への書き込み 0 |
| RF03 | 続けて 10 文字（300 ms ごと） | `set_timer` の追加の呼び出し 0 回（A-001） |
| RF04 | `timer(4)` を最後の入力の 5 秒後に | `kill_timer(4)` → `Job::Recovery(SnapshotBatch{1 件})` が `Lane::Io` に 1 つ（`on_timer(win, tabs, now, now_ms)` は `Out::Job` を返し、controller が `Lane::Io` へ投入）（実装：deviations.md #12） |
| RF05 | RF04 の結果 `Batch(Done([Written]))` | `probe.writes=1`、`pending=0`、タイマー無し |
| RF06 | 退避の後に 60 秒（`timer` の呼び出し無し） | 書き込みのジョブ 0、タイマー無し（AC-009 の論理） |
| RF07 | 書き込み中に入力 → 結果（古い `rev`） | `pending=1`、`set_timer(4, ≈5000)` |
| RF08 | 保存（`ApplySaved`） | `Job::Recovery(Remove{[1]})`、`entries=0`。保存中に再編集され未保存なら `on_saved` は何もしない。単位 #10 の再読み込み（`XEffect::DiscardRecovery`）でも `on_saved` を呼ぶ（実装：deviations.md #15） |
| RF09 | タブを閉じる（C-004 の「保存せずに閉じる」） | `Remove{[id]}` |
| RF10 | 退避済み → Undo で保存済みへ → 5 秒 → `timer(4)` | `Remove{[1]}`（A-004） |
| RF11 | 結果 `Failed{DiskFull}` | 状態バーに W-104（原因つき）、`set_timer(4, 5000)`、ログに `recovery snapshot_failed`（1 件） |
| RF12 | RF11 の後に 2 回失敗 | 再試行の間隔 10 s・20 s、ログは 1 件のまま（重複抑止） |
| RF13 | RF11 の後に成功 | W-104 が消える（他の通知に置き換わっていれば何もしない）。失敗中のタブがすべて無くなったときだけ消す（`Out::ClearNotice`）（実装：deviations.md #15） |
| RF14 | `Batch(DirFailed)` | W-101、再試行、ログに `recovery dir_failed` |
| RF15 | 目録 1,000 件の状態で新しいタブ | 書かず W-102（上限超過のタブが残る間は消さない）（実装：deviations.md #15） |
| RF16 | 新規の無題のタブ | `SnapItem.meta.original_path=None`、`new_file=true`、表示名「無題-n」 |
| RF17 | 未保存のタブが無い状態で `close_requested` | `Finish{keep:false}` が `shutdown` の前に Io へ（ワーカーがあるときだけ。無ければ何もしない） |
| RF18 | 未保存のタブ（退避済み 1、未退避 1）で `close_requested` | 未退避のタブの `SnapshotBatch` → `Finish{keep:true}` の順（A-005）。`before_close` は 1 回だけ（実装：deviations.md #15） |
| RF19 | `session_ending` | 未退避の未保存のタブを UI スレッドで `Store::snapshot_batch`（同期）。ダイアログ 0 |
| RF20 | IME の変換中の文字の更新（`ImeEvent::Composition`） | タイマー・退避の状態は変わらない（A-013） |
| RF21 | 検索・置換の「すべて置換」 | 1 回の編集として `on_edit` 1 回 |
| RF22 | 読み取り専用のタブへの入力（拒否される） | 退避の状態は変わらない |

## 3. 復元の流れ（RF30〜RF46）

`Found` は `Notify::Recovery(Found(ScanResult))` をテストで直接渡す。

| ID | 操作 | 期待 |
| -- | -- | -- |
| RF30 | 最初の描画で `recovery` があると `stat` が返す | `Job::Recovery(Scan)` が Io に 1 つ |
| RF31 | `Found`（候補 3、古い順） | C-003（tag 15）を 1 つ要求、`（1/3 件目）`、時刻は `local_parts` の `yyyy/MM/dd HH:mm:ss` |
| RF32 | 復元する（121） | `ReadEntry{idx:0, cand}`（候補を運ぶ）（実装：deviations.md #10） |
| RF33 | `EntryRead(Ok)`（`a.rs`、`bom=true`、`new_eol=CrLf`、`read_only=false`、`disk_mtime` あり） | タブ：`path=a.rs`、内容一致、`is_dirty()=true`、`undo` 空、`bom`、`new_eol=CrLf`、`baseline` が目録の値。直ちに `SnapshotBatch{新しいタブ}`（`Tabs::open_restored(path, buffer, read_only, baseline, missing=false, paths)`、`Schedule::on_submitted` で記録）。続けて 2 件目の C-003（実装：deviations.md #9・14） |
| RF34 | RF33 の `Batch(Written)` | `Discard{idx:0, cand}` |
| RF35 | RF33 の `Batch(Failed)` | `Discard` を出さない、W-104（フォルダの失敗なら W-101。共通の `apply_result`）（実装：deviations.md #15） |
| RF36 | `EntryRead(Err(Invalid))` | タブを作らない、W-103（1 件・場所は `<data>\recovery`（実装：deviations.md #14））、ログ `recovery invalid_entry`、次の C-003 |
| RF37 | 破棄する（122） | `Discard{idx, cand}`、次の C-003 |
| RF38 | Esc（`DialogResult::Cancelled`） | 残りを出さず `Release`。`Discard` 0 |
| RF39 | 最後のエントリの後 | `Release`、最後に復元したタブがアクティブ、起動時の未編集の「無題-1」が閉じる（`Out::CloseTab`。`open_restored` は置き換えず、全件の後に呼び出し側が閉じる）（実装：deviations.md #9） |
| RF40 | 「無題-1」に入力済み | 閉じない |
| RF41 | 同じ元のパスの 2 件を両方復元 | 2 つ目は `path=None`、表示名「a.rs（復元）」（S-42。`open_restored` の中で作り、`Tab.display_override` に持つ。名前を付けて保存で消える）（実装：deviations.md #9） |
| RF42 | 新規の候補（`original_path` なし） | 新しい無題の番号のタブ、未保存 |
| RF43 | `read_only=true` の候補 | 読み取り専用のタブ |
| RF44 | 復元したタブを保存（ディスクの値が `disk_mtime` と違う） | 既存の C-006（tag 6）が出る（ASM-109） |
| RF45 | `Found` の `invalid=2`（候補 0） | ダイアログなし、W-103（2 件） |
| RF46 | 元のパスが無い | 復元時にディスクを見ない（A-015）：`open_restored` の `missing` は常に `false`（通常のパスつきタブ）。消えた元のファイルは既存の監視が後で拾う（実装：deviations.md #14） |

## 4. ログの呼び出し（LG01〜LG10）

`diag::errlog()` はテストでは `ErrLog::new(FakeFs, || Some(C:/d/UltraLightIDE/logs))`（`AppHandler::with_errlog` で差し替え）。

| ID | 操作 | 期待（`FakeFs::appended`） |
| -- | -- | -- |
| LG01 | 保存の失敗（`Saved(Err(PermissionDenied, 5))`） | `ERROR [fileio] save_failed kind=PermissionDenied code=0x00000005 path="…"` 1 行（`with_path` はエラーのパスを常に保存先にそろえる。原子的な保存の一時ファイルのパスを残さない。試験を追加）（実装：deviations.md #22） |
| LG02 | 読み込みの失敗 `Locked` | `WARN [fileio] load_failed kind=Locked …` |
| LG03 | 読み込みの失敗 `InvalidEncoding`・`TooLarge`・`NotFound` | 記録なし（03 §10.1） |
| LG04 | 退避の失敗 | `ERROR [recovery] snapshot_failed kind=DiskFull …`（パスは退避のファイルではなくタブのパス。テストは `recovery_flow.rs`）（実装：deviations.md #15） |
| LG05 | 同じ保存の失敗を 30 秒以内に 2 回 | 1 行 |
| LG06 | ワーカーのパニック（`Job::Recovery(PerfPanic)`） | `ERROR [panic] worker_panic kind=Internal detail="thread=ulide-worker-io"` とフレームの行。パニックの文言は無い。`internal_result` が `RecoveryNote::Panicked` を返し、controller が E-901 を出す（実装：deviations.md #18）。パニックフックは記録の後に前のフックを呼ぶ（テストは `#[path]` で `diag.rs` を取り込む）（実装：deviations.md #13） |
| LG07 | 秘密の文字列を含むタブで LG01・LG04・LG06 | `appended` のどこにも秘密の文字列が無い（AC-013。ワーカーのパニックの部分は LG06 で担保）（実装：deviations.md #15） |
| LG08 | クリップボードの確保の失敗（単位 #5 の `Internal`） | `WARN [clipboard] alloc_failed kind=Internal`（`clip_set` に集約）（実装：deviations.md #15） |
| LG09 | エラー無しで終了 | ログのスレッド 0、`appended` 0 |
| LG10 | 正常終了でスレッドあり | `flush` が呼ばれる |

追加の記録の呼び出し元：`treeops` の `op_failed`（種類とコードのみ、パスなし）、`watch` の `watch_overflow`（実装：deviations.md #15）。

## 5. ワーカー（WK01〜WK05、`workers.rs` の tests）

| ID | 操作 | 期待 |
| -- | -- | -- |
| WK01 | `Save` → `Recovery(Remove)` の順に依頼 | 結果も同じ順（FIFO） |
| WK02 | `Recovery(SnapshotBatch)` がパニック | `Batch(Done(全タブ Failed{Internal}, entries=0))`、ワーカーは続く。ワーカーは `items` を複製せず参照で渡す（実装：deviations.md #10・16） |
| WK03 | `ReadEntry` がパニック | `EntryRead(Err(Io(Internal)))`。`PerfPanic` は `Panicked`、`Finish` のパニックは通知なし（実装：deviations.md #10・18） |
| WK04 | `Store` の `Mutex` が毒された後の `Remove` | 続けて動く |
| WK05 | `Recovery` のジョブはどれも `Lane::Io` | `Lane::Scan` のスレッドを作らない |
