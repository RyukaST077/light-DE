# Deviation log (#11)
1. T002: contracts/perf-cli.md §0 「消せなければ道具の終わりにもう一度」→ Drop 内で 5 回再試行（100 ms 間隔）＋次の実行の始めの appdata-* 掃除で代替。
2. T008: clock.rs に iso8601_utc_100ns / parse_iso8601_utc_100ns（FILETIME 100ns の往復用）を追加。FakeFs のロックは既存の locked フラグで表現（locks: HashSet の代わり）、FakeFs.state を Arc<Mutex<>> 化。
3. T011: SnapshotEntry.disk_mtime は FILETIME(100ns) の Option<u64>（data-model の disk_mtime_ms の代わり）。ルートの必須は instance_id のみ（app_version・written_at は省略時 ""・0）。file キーが tab-<id>.bin と違うエントリは無効（追加の安全策）。未知の表は読み飛ばす。MAX_ENTRIES を manifest にも定義。
4. T012: write_sync は重複抑止を通さない（パニックは必ず記録）。Record::new を追加。detail は 256 バイトで切る、Detail::Keys は keys=a,b。スレッドのパニック後は record を dropped に数える。
5. T019: on_written/on_failed は常に最早の期限から Set/Kill を再計算。on_edit は張られたタイマーが新しい期限より遅いとき（失敗後）Set(d-now)。DirState::Failed 中の編集で NotYet に戻す。with_max_wait・any_over_limit・dir_state を追加。
6. T013: Store::remove は失敗の数を返す（NotFound は数えない）。目録の書き込みに失敗したら内容の削除を飛ばす。instance_id()・entry_count() を追加。書き込みが NotFound ならフォルダの消失とみて 1 回作り直す。
7. T009: 新規 fs/lock.rs に append_locked・create_lock・try_claim_lock。build.rs で platform-win32 のテスト exe も shell32 を遅延ロード（PW14 のため）。回転の MoveFileExW の失敗はそのエラーを返して書かない。create_lock の書き込み失敗でファイルを消す。append_locked の親フォルダは PATH_NOT_FOUND のときだけ 1 段作る。PW02 の子は cmd /c を通さず直接起動。
8. T026: read_entry は NotFound・TooLarge を Invalid（W-103）に、それ以外の IO を Io に。有効 0・無効ありのフォルダは確保を解いて残す。Claimed に id・app_version・written_at_ms・unparsed を追加し、release は entries 空・left=0・unparsed=0 のときだけフォルダを消す。目録の読み込みの NotFound 以外の失敗は壊れた目録として数える。
9. T027: Tabs::open_restored(path, buffer, read_only, baseline, missing: bool, paths) — missing は呼び出し側が渡す（core は OS を見ない）。表示名「{名前}（復元）」は open_restored の中で作る。Tab に display_override を追加（名前を付けて保存で消える）。起動時の無題-1 は置き換えない（呼び出し側が全件の後に閉じる）。
10. T014: ReadEntry/Discard は { idx, cand: Candidate } を運ぶ（ワーカー側に候補の一覧を持たない）。SnapshotBatch は items を clone してから実行（パニック時のタブ ID 用。BufferSnapshot の複製は O(1)）。パニック時の entries は 0。Finish は通知なし。controller・file_flow の Notify の網羅に Recovery を追加。
11. T046: ulide-perf の依存に ulide-core（ワークスペース内）を追加。crashed(area, n, size) はデータ領域を引数で受ける。big10.txt は 10 MiB。post_perf_fault は PostMessage。
12. T020/T021: on_timer(win,tabs,now,now_ms) は Vec<Job> を返し controller が Lane::Io へ投入。on_note に now を渡す。Store は最初のジョブで遅延生成。既存の controller のテスト 4 件をタイマー 4 を無視する形に修正。RF01（最初の描画の後の stat 1 回）は US2 の after_first_paint で扱う。
13. T033: パニックフックは記録の後に前のフックを呼ぶ（既定の stderr 表示。windows サブシステムのため出力先なし）。テストは #[path] で diag.rs を取り込む。T035/T042 の Win32 側：probe の recovery/errlog は Some のときだけ出力（契約どおり）。
14. T028/T029: Schedule::on_submitted を追加（復元したタブのエントリの記録）。open_restored の missing は false（復元時にディスクを見ない：A-015。消えた元のファイルは既存の監視が後で拾う）。ReadEntry の失敗の W-103 の場所は <data>\recovery。RecoveryFlow は Out（Job/Dialog/Notice/Log/TabAdded/Activate/CloseTab）を返し controller の apply_recovery が実行。after_first_paint は win を取らない。
15. T031/T037/T034: on_saved は保存中に再編集され未保存なら何もしない。W-104 は失敗中のタブが無くなったときだけ消す、W-102 は上限超過のタブが残る間は消さない。復元の退避の失敗も共通の apply_result で通知（フォルダの失敗なら W-101）。before_close は 1 回だけ。on_timer は Vec<Out> を返す（W-102 のため）。Out::ClearNotice を追加。記録：treeops op_failed（種類とコードのみ、パスなし）、watch watch_overflow、clipboard alloc_failed（clip_set に集約）。LG04 は recovery_flow.rs、LG07 のワーカーのパニック部分は LG06 で担保。XEffect::DiscardRecovery（単位 #10 の再読み込み）で on_saved。
16. T040: Store::snapshot_batch(items: impl AsRef<[SnapItem]>) に変更し、ワーカーは items を複製せず参照で渡す（#10 の clone を撤回）。

17. E2E の修正（E209）：AppHandler に probe_errlog を実装（抜けていた）。
18. E2E の修正（E229）：RecoveryNote::Panicked を追加。PerfPanic のパニックは internal_result で Panicked を返し、controller が E-901 を出す（他のジョブのパニックと同じ扱い。#10 の「PerfPanic は何も返さない」を撤回）。
19. E2E の修正（E230）：Win32 の append_locked は PATH_NOT_FOUND のとき親の 1 つ上（データ領域の UltraLightIDE\）と親（logs\）の 2 段を作る（#7 の「1 段だけ」を変更。LOCALAPPDATA は作らない）。PW08c を追加。
20. E2E の修正（E219）：試験側の誤り。probe の tooltip_dir は無題・パスなしのタブで空文字なので、空文字をパスなしとして判定。

21. T055: 単位 #10 の起動の基準値は target/ulide-perf/baseline/startup.json（median_ms・exe_bytes）から読み、無ければ startup_clean_delta_ms は null で判定しない（exe の基準は specs/010 の 1,816,064 B）。RP1・RP2 は ULIDE_PERF_RAMMAP があるときだけコールド。recoverykill は A-001 に合わせ連続入力 5 回（100 ms 間隔、8〜18 s で強制終了）も合否に含め、強制終了の 6 s 以上前の入力がすべて含まれることを判定（GUARANTEE_MARGIN_MS = 最大待ち 5 s ＋ 1 s）。追加のキー idle_files_changed・snap_input_samples・continuous_runs・continuous_failures・guarantee_margin_s。

22. E2E の修正（E230）：file_flow の with_path はエラーのパスを常に操作の対象（保存先・開くファイル）にする（従来は無いときだけ足していたため、原子的な保存の一時ファイルのパスが残り、重複抑止が効かず利用者の知らない名前がログに出た）。試験を追加。

23. 既存の E2E の修正（E79・E114）：アイドルの CPU の測定の直前の編集が、5 秒後の 1 回限りの退避（ADR-011、仕様どおり）を測定の窓に入れていた。probe に Full::recovery_settled（armed=false・in_flight=0）を足し、E79（e2e_tab.rs）・E114（e2e_syntax.rs）は退避が落ち着いてから測る。判定の基準は変えていない（修正後 CPU +0）。

24. T055（RP5 の修正）：退避・目録の書き込み（Win32 の `write_atomic_parts`）は利用者のファイルの保存と同じ手順をやめ、専用の `atomic_replace_parts`（一時ファイルに全量 → フラッシュ → `MoveFileEx(REPLACE_EXISTING | WRITE_THROUGH)`）にした。書き先はデータ領域の中だけなので、リンクの解決・保存前後の stat・作成日時・属性・ACL の複写は行わない。100 KB の退避のワーカーの中央値 16.7 ms → 9.8 ms（基準 15 ms）。原子性（名前は常に前か後の完全な内容）は変わらない。

25. T055（RP6 の修正）：`FsOps::write_atomic_stream(p, &mut dyn Iterator<Item = &[u8]>)` を追加し（`write_atomic_parts` はこれに渡すだけの既定の実装）、`Store::write_items` は rope のチャンクを `Vec<&[u8]>` に集めずに渡して、書きながら同じ順でハッシュ・長さを数える。10 MB で約 1 万個の配列（倍々の確保で計約 512 KB）がヒープに残り PWS が +0.48 MB のままだった → +0.01 MB（基準 0.2 MB）。data-model.md §1.1 の FsOps の表に追記。

26. T055（RP8 の測り方、SC-014 に合わせる）：probe の `errlog` に `record_us_p95`（直近 64 回の `record` の時間の p95、最も近い順位）と `write_ms_last`（最後の書き込みの時間）を追加。RP8 は `record_us_p95 ≤ 50 µs` で判定し（最大はスレッドを作る最初の 1 回を含むので記録だけ。従来は p95 の代わりに最大で判定していた）、書き込みの中央値は各回の `write_ms_last` から取る（従来は `write_ms_max` の累積の最大の中央値で、1 件ずつの値ではなかった）。基準値は変えていない。出力に `log_record_us_p95` を追加。

27. T055（RP9、PO 判断 2026-12-03）：SC-015 の exe の増加の上限を 80 KB → 250 KB に改訂。80 KB は plan の見積もり（A-025、Unreviewed）で、実装後のリンカーのマップの内訳では、この単位の新しいコード（目録・走査・保存 約 70 KB、ログ 約 40 KB、流れ 約 15 KB）に、制御・ワーカーへ展開された分・probe・`.rdata` が加わり +274 KB だった（単位 #10 も見積もりの約 4 倍）。機能を削らずにできる縮小を行った：エラーログの待ち行列を `mpsc` から `Mutex<VecDeque>`＋`park`／`unpark` に、`Schedule` のタブの表を `HashMap` から線形探索の `Vec`（`TabMap`）に、候補の並べ替えを標準の安定ソートから挿入ソートに（計 −42,496 B、+233 KB）。NFR-003（10 MB 以下）は変えていない。

28. 測定の補助：`ULIDE_PERF_ONLY=RP6,RP8` のように指定すると recoveryperf は指定の項目だけを測る（他は「測っていない」になり合否は出ない。調べるとき用）。

29. T058（完了前のレビューの指摘）：`Store` にタブごとの書けた最新の revision（`written_rev`）を持ち、`snapshot_batch` はそれより古い revision の項目を書かずに `Written` として返す。シャットダウンの同期の退避（`session_ending`、rev 12）の後に、Io のキューに残っていた古い退避（rev 10）が新しい内容と目録を上書きし、再起動後の復元で最後の編集が欠ける恐れがあった。同じ revision は書き直す（フォルダの作り直しの後など）。エントリを消したタブ・フォルダを手放したときは忘れる。ST05b を追加。data-model.md §3（Store）に注記。

## 未解決
- （解決）A-001：spec.md 冒頭の PO 判断（最大待ち 5 秒）を正として SNAPSHOT_MAX_WAIT = Some(5 s) に変更。SC02〜SC04 は with_max_wait(None) で規則を確認、SC03b・SC28（既定）・SC29（None）を更新、E212 の期待と recoverykill の判定を PO 判断に合わせた。data-model・contracts（SC28・SC29・E212）・tasks を修正。
