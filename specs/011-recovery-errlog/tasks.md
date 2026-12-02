---
description: "Task list for 011-recovery-errlog（未保存内容の退避・復元とエラーログ）"
---

# Tasks: 未保存内容の退避・復元とエラーログ

**Input**: Design documents from `specs/011-recovery-errlog/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)、[assumptions.md](assumptions.md)。
**単位 #1〜#7 の全タスクが完了し `ulide-perf e2e` の E01〜E133 が合格していること**。単位 #8〜#10 は無くてよい（あれば E01〜E208 が合格していること）。
単位 #9 の `FsOps::create_dir`・`delete_permanent`・`Tab.missing` があればそれを使い、無ければこの単位が 009 の契約どおりに足す（T009、T027）。

**Tests**: 含める。憲章 原則 IV、spec FR-034（BRL-007・BRL-008 は NFR-019 の対象）。表駆動テストの正は [contracts/core-recovery-errlog.md](contracts/core-recovery-errlog.md)（SC01〜SC30、MF01〜MF20、ST01〜ST34、EL01〜EL24、CK01〜CK06）、
[contracts/platform-recovery.md](contracts/platform-recovery.md)（PF01〜PF10、PW01〜PW18）、[contracts/ui-app-recovery.md](contracts/ui-app-recovery.md)（MS01〜MS08、RF01〜RF46、LG01〜LG10、WK01〜WK05）。
画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ probe ＋ データ領域のファイル、**E209〜E232**）と `recoveryperf`（RP1〜RP9）・`recoverykill`（AC-096）で確かめる。

**Organization**: ユーザーストーリー（US1＝自動退避、US2＝起動時の復元、US3＝不要な退避内容の削除、US4＝退避の失敗の通知、US5＝エラーログ、US6＝ログの上限、US7＝起動時・アイドル時に何もしない、US8＝OS のシャットダウン）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32`（`fs.rs`・`fs/win32_steps.rs`・`paths.rs`・`diag.rs`・`window.rs`／`perf.rs` の追加分）と `ulide-perf` だけ。
- **新しい crate（dev-dependency を含む）と `windows` の feature を追加しない**（`toml`・`chrono`・`log`・`backtrace` を使わない：A-020・A-026・A-029）。
- **番号**：タイマー ID は 4（`TIMER_SNAPSHOT`）だけを足す。ダイアログの tag は 15、ボタンは 121・122、`WM_APP` は 0x54、E2E は E209〜E232。`layout_owner`・キーマップのテスト番号は使わない（A-030）。
- **起動時に退避フォルダ・ロック・ログ・ワーカー・タイマーを作らない**。最初の描画の後の属性の取得 1 回だけ（A-002・A-003）。タイマーは編集のたびに張り直さない（A-001）。
- UI スレッドでディスク I/O を呼ばない（例外は A-003 の属性の取得、R-13 のシャットダウンの同期の退避、R-15 の画面のパニックの同期の記録）。退避・削除・走査・復元のジョブは **必ず `Lane::Io`**（R-02）。
- **ファイルの内容・パニックの文言をログ・probe・測定記録に書かない**。`Detail` は `&'static str` と数値だけ（FR-025、A-009）。probe にパスを出さない（FR-035）。
- 利用者の本物の `%LOCALAPPDATA%\UltraLightIDE` を試験で使わない。手で起動するときも `LOCALAPPDATA` を一時のフォルダにする（A-018、quickstart §1）。
- 単位 #1〜#10 の既存の契約は変えない。トレイトへの追加は既定の実装つき（単位 #8 を実装中の別の作業を壊さない）。既存のテストが通ることを毎回確かめる。`specs/001`〜`010` のファイルは編集しない。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US8

---

## Phase 1: Setup（前提の確認・試験の分離・空のモジュール）

**Purpose**: 差し込み位置を確かめ、試験が利用者のデータ領域と互いの退避の跡に影響されないようにしてから、空のモジュールを用意する

- [X] T001 `cargo build --release`・`cargo test --workspace` が通り `ulide-perf e2e` が合格（E01〜E133、単位 #8〜#10 があれば E01〜E208）していることを確かめ、次の現在の形を読んで差し込み位置を決める：`crates/app/src/controller.rs` の `AppState`・`edit_tab_with`・`close_tab`・`close`・`close_requested`・`fire_perf_open`（最初の描画の後）・`timer`・`dialog_done`・`notified`／`on_notify`・`run_effect` の `ApplySaved`・`show_error`・`submit`、`crates/app/src/workers.rs` の `Job`・`Notify`・`internal_result`、`crates/app/src/file_flow.rs` の `on_saved`／読み込みの失敗の `ShowError`、`crates/core/src/tabs.rs` の `Tab`・`Tabs::open_loaded`・`is_replaceable_startup`・`UntitledCounter`（単位 #9 の `missing` の有無）、`crates/core/src/buffer.rs` の `fnv1a`・`from_loaded`・`BufferSnapshot`、`crates/platform/src/fs.rs` の `FsOps`（単位 #9 の `create_dir`・`delete_permanent` の有無）、`crates/platform-win32/src/fs/atomic.rs`・`win32_steps.rs`、`crates/platform-win32/src/paths.rs`、`crates/platform-win32/src/window.rs` のメッセージの振り分け、`crates/platform-win32/src/perf.rs` の `WM_APP` の表（0x54 が空いていること）、`crates/ui/src/editor_view.rs`・`shell.rs`・`overlays.rs` のタイマー ID（4 が空いていること）、`crates/perf/src/proc.rs` の `launch*`
- [X] T002 `crates/perf/src/proc.rs` の起動の入口（`launch`・`launch_with_env`・`launch_opts`・`launch_cmdline`・`launch_cmdline_opts`）で、呼び出し側が `LOCALAPPDATA` を渡さなければ `target\ulide-perf\data\appdata-<乱数 8 桁>\` を作って子プロセスにだけ `LOCALAPPDATA` として渡し、`Ide` の `Drop` の後に消す処理と、実行の始めに残った `appdata-*` を消す処理を足す。`crates/perf/src/fixtures.rs` に `DataArea`（同じフォルダを続けて渡す、`Drop` で消す）を足す。Release で `ulide-perf e2e`（既存のすべて）を実行して結果が変わらないことを確かめる（contracts/perf-cli.md §0、R-16、A-018）
- [X] T003 [P] 空のモジュールを作ってビルドを通す：`crates/platform/src/clock.rs`（`crates/platform/src/lib.rs` に `pub mod clock;`）、`crates/platform-win32/src/diag.rs`（`lib.rs` に `mod diag; pub use diag::{capture_frames, RawFrame, Win32Clock};`）、`crates/core/src/recovery.rs`＋`crates/core/src/recovery/{schedule,manifest,store}.rs`・`crates/core/src/errlog.rs`（`crates/core/src/lib.rs` に `pub mod recovery; pub mod errlog;`）、`crates/app/src/recovery_flow.rs`・`crates/app/src/diag.rs`（`crates/app/src/main.rs` に `mod`）、`crates/perf/src/e2e_recovery.rs`・`crates/perf/src/recoveryperf.rs`（`crates/perf/src/main.rs` に `mod`）

---

## Phase 2: Foundational（platform の追加・目録・ログの核・書き込み側の Store・ジョブの往復・文言）

**Purpose**: すべてのストーリーが使う OS の操作・形式・記録の仕組み・ワーカーの往復を用意する

**⚠️ CRITICAL**: このフェーズが終わるまでストーリーの作業に入らない

### Tests（先に書き、失敗することを確かめる）

- [X] T004 [P] `crates/platform/src/fake.rs` の tests に PF01〜PF10（[contracts/platform-recovery.md](contracts/platform-recovery.md) §1.1）、`crates/platform/src/clock.rs` の tests に CK01〜CK06（[contracts/core-recovery-errlog.md](contracts/core-recovery-errlog.md) §5）を書く
- [X] T005 [P] `crates/core/src/recovery/manifest.rs` の tests に MF01〜MF20（contracts/core-recovery-errlog.md §2）を書く
- [X] T006 [P] `crates/core/src/errlog.rs` の tests に EL01〜EL24（contracts/core-recovery-errlog.md §4。スレッドの有無は `ErrLog::stats().thread`、書いた行は `FakeFs::appended`）を書く
- [X] T007 [P] `crates/core/src/recovery/store.rs` の tests に ST01〜ST17（書き込み側：contracts/core-recovery-errlog.md §3）を書く

### Implementation

- [X] T008 `crates/platform/src/fs.rs` に `LockHandle`・`LockClaim`・`FsOps` の `create_dir`（単位 #9 が無ければ）・`delete_file`・`remove_dir`・`delete_permanent`（単位 #9 が無ければ）・`write_atomic_parts`（既定は連結して `write_atomic`）・`append_locked`・`create_lock`・`try_claim_lock`（既定は `Err(Io)`）と `Paths::data_dir()`（既定 `None`）を、`crates/platform/src/clock.rs` に `Clock`・`UtcClock`・`DateParts`・`utc_parts`・`iso8601_utc`・`parse_iso8601_utc`・FILETIME ⇔ unix ms の変換を、`crates/platform/src/ui.rs` に `Handler::session_ending`・`perf_fault`・`probe_recovery`・`probe_errlog`（既定は何もしない／`None`）と `RecoveryProbe`・`ErrlogProbe` を、`crates/platform/src/fake.rs` の `FakeFs` に共有なしのロック・`append_locked`（ローテーションつき）・`write_atomic_parts`・`deny_write`・`fail_next`・`appended` と `FakePaths::data_dir` を実装して T004 を通す（data-model §1、R-05・R-07・R-17）
- [X] T009 `crates/platform-win32/src/fs/atomic.rs` の `atomic_save` を部分の列を書く形に一般化して `write_atomic_parts` を実装し（既存の `write_atomic` は 1 部分で呼ぶ。単位 #3 の S01〜S17 が変わらず通ること）、`crates/platform-win32/src/fs.rs` に `delete_file`・`remove_dir`・`create_lock`・`try_claim_lock`・`append_locked`（M-028 §4.6）と、単位 #9 が無ければ `create_dir`・`delete_permanent`（009 contracts §1 の手順）を、`crates/platform-win32/src/paths.rs` に `data_dir`（`LOCALAPPDATA` → `SHGetKnownFolderPath`、`OnceLock`）を、`crates/platform-win32/src/diag.rs` に `capture_frames`（`RtlCaptureStackBackTrace`＋`GetModuleHandleExW`＋`GetModuleFileNameW`）と `Win32Clock`（`FileTimeToLocalFileTime`）を実装し、tests に PW01〜PW18（子プロセスの補助はテストの exe を引数つきで起動。ACL は必ず戻す）を書いて通す（contracts/platform-recovery.md §1.2・§2、R-05・R-07・R-14・R-15・R-17、A-021・A-023・A-026・A-027・A-029）
- [X] T010 [P] `crates/core/src/buffer.rs` に `fnv1a_update(h, bytes)`（増分。`fnv1a` と同じ値）と `Buffer::from_restored(text, bom, new_eol)`（改行を数え直す）を足し、tests に「チャンクごとの増分＝全体」「`from_restored` の改行の集計・`new_eol`・`bom`」を書く（data-model §3.4、A-019）
- [X] T011 `crates/core/src/recovery/manifest.rs` に `Manifest`・`SnapshotEntry`・`write_manifest`・`parse_manifest`・`ParseError`・`MANIFEST_LIMIT`（TOML の部分集合、`new_eol` のキー、`disk_mtime` の 7 桁の小数）を実装して T005 を通す（R-08、A-019・A-020）
- [X] T012 `crates/core/src/errlog.rs` に `Level`・`Detail`・`Frame`・`Record`・`format_record`・`Dedup`・`ErrLog`（`new` はチャネルだけ、最初の `record` で `ulide-errlog`（64 KiB）を作る、`write_sync`、`flush`、`stats`、スレッドの本体は `catch_unwind`、ローテーションは `size + len > GEN_LIMIT`）を実装して T006 を通す（data-model §2.4、R-14、A-024）
- [X] T013 `crates/core/src/recovery/store.rs` に書き込み側の `Store`（`new`・`snapshot_batch`（最初の 1 回で `instance_id`・フォルダ・ロックを作る、1 回の作り直し、部分の列とハッシュの増分、内容 → 目録 1 回）・`remove`・`finish`）・`SnapItem`・`EntryMeta`・`SnapOutcome`・`BatchResult` を実装して T007 を通す（data-model §2.3、R-02・R-03・R-06・R-07、A-002・A-021・A-022・A-028）
- [X] T014 `crates/app/src/workers.rs` に `RecoveryJob`（`SnapshotBatch`・`Remove`・`Finish`・`Scan`・`ReadEntry`・`Discard`・`Release`・`PerfPanic`）・`Job::Recovery { store, job }`（`Lane::Io`）・`RecoveryNote`・`Notify::Recovery` と `internal_result` の形を足し（`Scan` 以降の本体は US2 で中身を入れるまで空の結果）、tests に WK01〜WK05（contracts/ui-app-recovery.md §5）を書いて通す（R-02）
- [X] T015 [P] `crates/app/src/diag.rs` に `errlog() -> &'static ErrLog`（`OnceLock`、`Win32Fs`＋`Win32Paths::data_dir()` の `logs\error.log`）を、`crates/app/src/controller.rs` に `AppHandler::with_errlog(Arc<ErrLog>)`・`with_clock(Arc<dyn Clock>)`（既定は `diag::errlog()` と `UtcClock`。テストは `FakeFs` の ErrLog）を、`crates/app/src/main.rs` に `.with_clock(Arc::new(Win32Clock))` を足し、`close()` の最後でログのスレッドがあるときだけ `flush(200 ms)` を呼ぶ（data-model §3.3）
- [X] T016 [P] `crates/ui/src/messages.rs` に `NOTICE_W101`〜`NOTICE_W104`・`w101`・`w102`・`w103`・`w104`・`c003_task`・`restored_name`・`BTN_RESTORE = 121`・`BTN_DISCARD_RESTORE = 122` を実装し、tests に MS01〜MS08 を書いて通す（contracts/ui-app-recovery.md §1、00_Screen_Common C-003・W-101〜W-104）

**Checkpoint**: platform・core の形式と記録の核・ワーカーの往復が揃い、既存のテストがすべて通る

---

## Phase 3: User Story 1 - 異常終了しても直前の数秒より前の編集は失われない (Priority: P1) 🎯 MVP

**Goal**: 未保存のタブを、最後の編集から 5 秒間編集が無かった時点で原子的に退避する。入力が続く間・変更が無い間は書かない

**Independent Test**: ファイルを開いて入力し、6 秒後に退避の内容がタブと一致すること、60 秒置いて書き込みが無いことを確かめる（E210〜E212）

### Tests for User Story 1

- [X] T017 [P] [US1] `crates/core/src/recovery/schedule.rs` の tests に SC01〜SC30（contracts/core-recovery-errlog.md §1。SC30 は `#[ignore]` の計測）を書く
- [X] T018 [P] [US1] `crates/app/src/controller.rs` の tests（または `crates/app/src/recovery_flow.rs` の tests）に RF01〜RF07・RF16・RF20〜RF22（contracts/ui-app-recovery.md §2。`FakeWindow` の `timer_log` で `set_timer(4, …)` の回数を数える）を書く

### Implementation for User Story 1

- [X] T019 [US1] `crates/core/src/recovery/schedule.rs` に `Schedule`・`TabSnap`・`DirState`・`Arm`・`TabView`・`Due` と定数（`SNAPSHOT_DELAY`・`SNAPSHOT_MAX_WAIT = Some(5 s)`（A-001 の PO 判断）・`TIMER_SLACK`・`RETRY_STEPS`・`MAX_ENTRIES`）を data-model §2.1 の遷移表のとおりに実装して T017 を通す（R-01、A-001・A-004）
- [X] T020 [US1] `crates/app/src/recovery_flow.rs` に `RecoveryFlow`（`Schedule`、`Arc<Mutex<Store>>`、`armed`、probe）と `on_edited(tab, now, win)`（`Arm::Set` のときだけ `set_timer(TIMER_SNAPSHOT=4, ms)`）・`on_timer(win, tabs)`（`kill_timer(4)` → `Due` → 書くタブの `BufferSnapshot` と `EntryMeta`（data-model §3.4）で `SnapItem` を作り 1 つの `SnapshotBatch` を `Lane::Io` へ、`remove` は `Remove`、張り直し）・`on_note(Batch)`（`on_written`、`rev` の比較、probe の `writes`・`worker_ms_last`・`key_to_done_ms_last`・`ui_us_last`）を実装する（R-01・R-02、A-017）
- [X] T021 [US1] `crates/app/src/controller.rs` に `AppState.recovery: RecoveryFlow` を足し、`edit_tab_with` の `Ok(_) if after != key` で `recovery.on_edited`、`timer` で `id == 4` を `recovery.on_timer` へ、`on_notify` で `Notify::Recovery` を `recovery` へ、`probe_recovery` を配線して T018 を通す。IME の変換中の更新・読み取り専用の拒否では呼ばれないことを確かめる（A-013）
- [X] T022 [P] [US1] `crates/ui/src/overlays.rs` のタイマー ID の衝突のテストに 4（`TIMER_SNAPSHOT`、`crates/app/src/recovery_flow.rs` に定義）を足し、1・2・3・5 と重ならないことを確かめる

**Checkpoint**: 編集から 5 秒で退避され、入力が続く間・アイドルでは何も書かない（US1 単独で確かめられる）

---

## Phase 4: User Story 2 - 次の起動で、退避された内容を復元するか破棄するかを選ぶ (Priority: P1)

**Goal**: 起動後に異常終了したウィンドウの退避内容を見つけ、C-003 で 1 件ずつ復元・破棄・後で確認を選ばせる。実行中の他のウィンドウの内容は対象にしない

**Independent Test**: 編集して 6 秒後に強制終了 → 再起動 → 復元で内容が一致、破棄で次回出ない、実行中の A の内容が B に出ない（E213〜E219、E228）

### Tests for User Story 2

- [X] T023 [P] [US2] `crates/core/src/recovery/store.rs` の tests に ST18〜ST34（走査・読み込み・破棄・解放：contracts/core-recovery-errlog.md §3）を書く
- [X] T024 [P] [US2] `crates/app/src/recovery_flow.rs` の tests に RF30〜RF46（contracts/ui-app-recovery.md §3）を書く
- [X] T025 [P] [US2] `crates/core/src/tabs.rs` の tests に「復元したタブ：`is_dirty()=true`、Undo 履歴が空、`baseline`・`read_only`・`bom`・`new_eol` の引き継ぎ、同じパスのタブがあると `path=None`・表示名「{名前}（復元）」、新規は新しい無題の番号、元のパスが無いと単位 #9 の `missing`（あるとき）」を書く

### Implementation for User Story 2

- [X] T026 [US2] `crates/core/src/recovery/store.rs` に `scan`（data-model §2.3.1 の表）・`read_entry`（`read_file(limit=byte_len)`、大きさ・ハッシュ・UTF-8 の確認）・`discard`（目録 → 内容）・`release`・`Candidate`・`ScanResult`・`Restored`・`RestoreError` を実装して T023 を通す（R-09・R-11、A-007・A-027）
- [X] T027 [US2] `crates/core/src/tabs.rs` に `Tab::from_restored(id, path, untitled_no, display_override, buffer, read_only, baseline)`（`saved_state = u64::MAX`、`ever_edited = true`、`highlighter` はパスから）と `Tabs::open_restored(…) -> TabId`（S-42 の判定は `find_by_path`）を足して T025 を通す。単位 #9 の `missing` が無ければ何もしない（R-11、A-014・A-015）
- [X] T028 [US2] `crates/app/src/recovery_flow.rs` に `after_first_paint(win)`（`paths.data_dir()` と `fs.stat(<data>\recovery)` を 1 回。あれば `Scan` を `Lane::Io` へ、無ければ `scan_done=true`：A-003）・`on_note(Found)`（候補を持ち 1 件目の `c003_task`（`Clock::local_parts` の `yyyy/MM/dd HH:mm:ss`、`（i/n 件目）`）を tag 15 で要求、W-103）・`dialog_done(15, result)`（121→`ReadEntry`、122→`Discard`、取り消し→`Release`）・`on_note(EntryRead)`（`Buffer::from_restored` → `Tabs::open_restored` → 直ちにそのタブの `SnapshotBatch` → 次の C-003、`Invalid` は W-103 とログ）・`on_note(Batch)` の復元の続き（成功で `Discard`、失敗で W-104 を出し元を残す）・全件の後の `Release`・最後に復元したタブのアクティブ化・未編集の「無題-1」を閉じる処理を実装する（R-04・R-09・R-11、SCR-007 §4・§5）
- [X] T029 [US2] `crates/app/src/controller.rs` の `fire_perf_open` と同じ「最初の描画の後に 1 回」の位置で `recovery.after_first_paint` を呼び、`dialog_done` で tag 15 を `recovery` へ渡し（`PendingDialog` の `id="C-003"`）、復元のタブの追加では既存の `after_active_changed`／`tabs_changed` を使って T024 を通す。C-003 の表示中は他のダイアログの FIFO の順を保つ

**Checkpoint**: 強制終了 → 再起動 → 復元・破棄・後で確認が設計書どおりに動く

---

## Phase 5: User Story 3 - 不要になった退避内容は残らない (Priority: P1)

**Goal**: 保存の成功・保存せずに閉じる・保存済みへ戻る・正常終了で退避内容を消す。未保存が残ったまま閉じた場合は残す（A-005）

**Independent Test**: 退避済みのタブを保存・破棄・Undo・正常終了して、それぞれ退避内容が消えることを確かめる（E220、E222〜E225）

### Tests for User Story 3

- [X] T030 [P] [US3] `crates/app/src/recovery_flow.rs` の tests に RF08〜RF10・RF17・RF18（contracts/ui-app-recovery.md §2）を書く

### Implementation for User Story 3

- [X] T031 [US3] `crates/app/src/recovery_flow.rs` に `on_saved(tab)`・`on_tab_closed(tab)`（`Schedule::forget` が true なら `Remove`）・`before_close(tabs, workers)`（未保存が無ければ `Finish{keep:false}`、あれば未退避のタブの `SnapshotBatch` → `Finish{keep:true}`。ワーカーが無く未保存も無ければ何もしない）を実装し、`crates/app/src/controller.rs` の `run_effect` の `ApplySaved`・`close_tab`・`close()`（`workers.shutdown()` の前）から呼んで T030 を通す。単位 #10 の競合の再読み込みのコードがあれば、そこでも `on_saved` と同じ削除を呼ぶ（M-014 §4.5）（R-10、A-004・A-005）

**Checkpoint**: 正常に終われば退避の跡は残らず、利用者が破棄を選んでいない内容は残る

---

## Phase 6: User Story 5 - エラーとクラッシュは PC 内のログに残り、内容は含まない (Priority: P1)

**Goal**: 保存・読み込み・退避の失敗とパニックを内容なしで 1 行ずつ記録する

**Independent Test**: 固有の文字列を含むファイルの保存の失敗・内部エラーの後、ログに記録があり文字列が無いことを確かめる（E229・E230、E232 の追加の確認）

### Tests for User Story 5

- [X] T032 [P] [US5] `crates/app/src/controller.rs`（または `crates/app/src/file_flow.rs`）の tests に LG01〜LG05・LG07〜LG10 を、新しいテストバイナリ `crates/app/tests/panic_hook.rs` に LG06（パニックフックを入れ、ワーカーのパニックとスレッド名・フレームの行・文言が無いことを確かめる。1 テスト 1 プロセス）を書く（contracts/ui-app-recovery.md §4）

### Implementation for User Story 5

- [X] T033 [US5] `crates/app/src/diag.rs` に `install_panic_hook()`（ログのスレッド自身なら何もしない、`capture_frames(2, 64)`、UI（`main`）は `write_sync`・他は `record`、`module="panic"`・`event="ui_panic"|"worker_panic"`・`kind=Internal`・`detail=Text("thread=<固定の名前>")`、文言・場所を書かない）を実装し、`crates/app/src/main.rs` の `init_process()` の直後で呼ぶ（R-15、A-009・A-026）
- [X] T034 [US5] 記録の呼び出しを足す（A-010）：`crates/app/src/controller.rs`／`crates/app/src/file_flow.rs` の保存の失敗（`Notify::Saved` の `Err`、`Internal` を除く → `ERROR fileio save_failed`）・読み込みの失敗（`PermissionDenied`・`Locked`・`Io` → `WARN fileio load_failed`）、`crates/app/src/recovery_flow.rs` の `snapshot_failed`・`dir_failed`・`invalid_entry`・`restore_failed`、クリップボードの確保の失敗（単位 #5 の `Internal` → `WARN clipboard alloc_failed`）。単位 #9・#10 のコードがあれば、その計画どおりの事象（ツリーの操作の失敗は種類とコードだけ、監視のあふれ）を同じ形で記録する。T032 の LG01〜LG05・LG07〜LG10 を通す
- [X] T035 [US5] `crates/platform-win32/src/perf.rs` に `WM_PERF_FAULT = WM_APP + 0x54` と番号の表のテストを、`crates/platform-win32/src/window.rs` に `ULIDE_PERF_READY` のときだけ `handler.perf_fault(win, wParam)` を呼ぶ振り分けを、`crates/app/src/controller.rs` に `perf_fault`（1＝その場で `panic!`、2＝`RecoveryJob::PerfPanic` を `Lane::Io` へ）を、`crates/app/src/workers.rs` に `PerfPanic` の本体（`panic!`）を足し、T032 の LG06 を通す（contracts/platform-recovery.md §3、A-011）

**Checkpoint**: エラー・クラッシュが内容なしで記録され、IDE は（ワーカーのパニックでは）続く

---

## Phase 7: User Story 4 - 退避できないときは知らせ、編集は続けられる (Priority: P2)

**Goal**: 退避の失敗で W-104、フォルダを作れないと W-101、上限で W-102。再試行は間隔を広げ、成功で表示を消す

**Independent Test**: 退避先への書き込みを拒否して編集 → W-104、戻して編集 → 消える（E226・E227）

### Tests for User Story 4

- [X] T036 [P] [US4] `crates/app/src/recovery_flow.rs` の tests に RF11〜RF15（contracts/ui-app-recovery.md §2）を書く

### Implementation for User Story 4

- [X] T037 [US4] `crates/app/src/recovery_flow.rs` の `on_note(Batch)` に失敗の扱い（`Failed` → `Schedule::on_failed` と W-104（`cause_text(kind, code)`）、`DirFailed` → `on_dir_failed` と W-101・`probe.enabled=false`、`over_limit` → W-102、成功 → 自分の出した W-10x が表示中なら消す（`notice` の所有の記録）、ログは重複抑止に任せる）を実装して T036 を通す（R-12、A-006・A-008）

**Checkpoint**: 失敗しても編集は止まらず、回復すれば表示が消える

---

## Phase 8: User Story 6 - ログは合計 1 MB を超えない (Priority: P2)

**Goal**: 2 世代 × 500,000 バイト、1 件 2,048 バイトの上限を実ファイルでも守る

**Independent Test**: 1 MB を超える量を記録して合計 ≤ 1,000,000・最新が残ることを確かめる（E231）

- [X] T038 [US6] 新しいテストバイナリ `crates/app/tests/errlog_rotation.rs` で、一時フォルダの `Win32Fs` と `ErrLog` を使い (1) 6,000 件 × 約 200 バイトを記録して `error.log`・`error.1.log` が各 ≤ 500,000、合計 ≤ 1,000,000、最後の記録が `error.log` の最後の行 (2) 2,048 バイトを超える記録が切り詰められ ` truncated=1` (3) 2 つの `ErrLog`（2 つのウィンドウの模擬）を別スレッドで 1,000 件ずつ書いて行が混ざらない、を確かめる（AC-014、BRL-008、FR-026・028）

**Checkpoint**: 上限と複数ウィンドウの同時書き込みが実ファイルで守られる

---

## Phase 9: User Story 7 - 何も起きていない間・起動時は何もしない (Priority: P1)

**Goal**: 跡が無い起動・アイドルで処理・スレッド・タイマー・書き込みを足さない。退避が入力を遅らせない・全体の複製を作らない

**Independent Test**: 跡なしの起動でデータ領域が空・ワーカーなし、退避済みの 60 秒でタイマー・書き込み 0、10 MB の退避中の入力 p95（E209、RP1・RP3・RP4・RP6）

### Tests for User Story 7

- [X] T039 [P] [US7] `crates/app/src/recovery_flow.rs` の tests に「起動〜最初の描画の `FakeFs` の呼び出しが `stat` 1 回だけ（`recovery` が無いとき）、`workers=None`、タイマー 4 なし」「エラー無しでログのスレッド 0」「`SnapshotBatch` の `SnapItem` が内容の複製を持たない（`BufferSnapshot` の共有：`Arc` の参照数で確認）」を、`crates/core/src/recovery/store.rs` の tests に「10 MB の `snapshot_batch` で `FakeFs` に渡る部分の数＝チャンクの数、連結した `Vec` を作らない」を書く（RF01・RF06・LG09・ST07 の補強）

### Implementation for User Story 7

- [X] T040 [US7] T039 を通す。`crates/app/src/recovery_flow.rs` の `after_first_paint` が `data_dir` の解決（`LOCALAPPDATA` の読み取り）と属性の取得 1 回だけであること、`finish(false)` の後に空の `recovery\` を消すこと、`crates/app/src/diag.rs` の `errlog()` の初期化がファイル・スレッドを作らないことを確かめ、違えば直す。`crates/platform-win32/src/paths.rs` の `data_dir` が `LOCALAPPDATA` があるとき shell32 を読み込まないこと（PW14）を再確認する（R-04・R-05、A-002・A-003・A-023）

**Checkpoint**: 跡の無い起動・アイドルは単位 #10 と同じ軽さ

---

## Phase 10: User Story 8 - OS のシャットダウンでも未保存の内容を守る (Priority: P3)

**Goal**: `WM_QUERYENDSESSION` で未退避の未保存のタブを直ちに退避してから終了を許す

**Independent Test**: 入力の直後にシャットダウンの問い合わせ → 強制終了 → 再起動で最後の入力まで復元（E232）

### Tests for User Story 8

- [X] T041 [P] [US8] `crates/app/src/recovery_flow.rs` の tests に RF19（`session_ending` で同期に `Store::snapshot_batch`、ダイアログ 0、未退避のタブだけ）を書く

### Implementation for User Story 8

- [X] T042 [US8] `crates/platform-win32/src/window.rs` に `WM_QUERYENDSESSION` → `handler.session_ending(win)`（借用できなければ何もしない）→ `TRUE`、`crates/app/src/controller.rs` に `session_ending`、`crates/app/src/recovery_flow.rs` に `session_ending(tabs)`（`Schedule::pending_now` のタブを UI スレッドで `store.lock()` → `snapshot_batch`、結果を `on_written`／`on_failed` に反映）を実装して T041 を通す（R-13、S-29、M-021）

**Checkpoint**: OS のシャットダウンで 5 秒を待たずに最新の内容が守られる

---

## Phase 11: Polish & Cross-Cutting Concerns

- [X] T043 [P] 設計書に実装の注記を足す（原則 VI、plan「設計書との差分」）：`docs/02_Detailed_Design/11_Module_Design/M-001_app_main.md`（§4.1 手順 4 の退避フォルダは最初の退避で作る・パニックフックの記録の内容：A-002・A-009）、`M-003_workers.md`（`Job::Recovery`・`Lane::Io`・目録の正本はワーカー側：A-028）、`M-014_recovery.md`（§4.1・§4.2・§4.4・§4.7・§6：A-001〜A-003・A-006〜A-008・A-028）、`M-015_errlog.md`（スタックの取り方・記録する事象：A-010・A-026）、`M-020_platform.md`（`write_atomic_parts`・`Clock`・`LockClaim::Missing`・`Handler` の追加：A-021・A-027）、`M-021_win32_window.md`（`WM_APP + 0x54`）、`M-028_win32_fs.md`（§2 の `data_dir`・§4.7 の `try_claim_lock`：A-023・A-027）、`docs/02_Detailed_Design/06_Data_Design/TBL-002_recovery_manifest.md`（`new_eol` のキー・`disk_mtime` の 7 桁・作成の時期：A-002・A-019）、`TBL-003_recovery_snapshot.md`（書き込みの契機の実装・ハッシュの確認の時期：A-001・A-007）、`00_Data_Common.md`（§2.1・§3.4 D-05：A-022・A-023）、`docs/02_Detailed_Design/11_Module_Design/00_Module_Common.md`（M-56 の代わりの `LOCALAPPDATA` の分離：A-018）。各ファイルの改訂履歴に「単位 #11（specs/011-recovery-errlog）」の行を足す
- [X] T044 [P] `cargo clippy --workspace -- -D warnings`・`cargo test --workspace` を通し、`unsafe` が `ulide-platform-win32` と `ulide-perf` の外に無いこと、`Cargo.lock` に新しい crate が無いこと、`crates/*/Cargo.toml` の `windows` の feature が変わっていないことを確かめる
- [X] T045 [P] プライバシーの点検：`crates/app/src`・`crates/core/src` の `errlog` の呼び出しをすべて列挙し、`Detail` に任意の文字列が入らないこと、`path` がタブ・保存先のパスだけであること、probe（`RecoveryProbe`・`ErrlogProbe`）にパス・内容が無いこと、パニックフックが文言を読まないことを確かめ、結果を `specs/011-recovery-errlog/e2e-report.md` の「プライバシー」の節に記録する（FR-025・035、AC-013）

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを起動し、`SendInput` で操作し、強制終了・再起動を行い、画面の取り込み・probe・データ領域のファイル・プロセスの計測値で受入条件を確かめる（憲章「開発フローと品質ゲート」：Playwright は使わない）。手順と期待は [contracts/perf-cli.md](contracts/perf-cli.md) §0〜§5。

- [X] T046 `crates/perf/src/fixtures.rs` に `rc\`（実行ごとの `rc-<乱数>`）・`crashed(n, size)`（core の `write_manifest` で目録を作る）・`nowrite(dir)`（単位 #9 の `DenyGuard`、無ければ同じ形で足す）を、`crates/perf/src/probe.rs` に `recovery`・`errlog` の読み取りを、`crates/perf/src/main.rs` に `e2e --only recovery`・`recoveryperf`・`recoverykill [--runs N]` の引数とその解析のテストを足す。`WM_APP + 0x54` と `WM_QUERYENDSESSION` を送る補助を `crates/perf/src/input.rs`（または `proc.rs`）に足す
- [X] T047 [P] [US7] `crates/perf/src/e2e_recovery.rs` に E209（跡なしの起動：データ領域が空・ワーカーなし・`errlog.thread=false`）を実装する
- [X] T048 [P] [US1] `crates/perf/src/e2e_recovery.rs` に E210〜E212（AC-008 前半・AC-009、BRL-007 1）を実装する
- [X] T049 [P] [US2] `crates/perf/src/e2e_recovery.rs` に E213〜E219・E221・E228（AC-008・AC-010・AC-011、S-42・S-43、A-007・A-014・A-015）を実装する
- [X] T050 [P] [US3] `crates/perf/src/e2e_recovery.rs` に E220・E222〜E225（BRL-007 3、A-004・A-005）を実装する
- [X] T051 [P] [US4] `crates/perf/src/e2e_recovery.rs` に E226・E227（AC-012、A-008。ACL は必ず戻す）を実装する
- [X] T052 [P] [US5] `crates/perf/src/e2e_recovery.rs` に E229・E230 と、E232 の後の UI のパニックの確認（`WM_APP + 0x54`(1) → 終了コード ≠ 0、`ui_panic` の記録、再起動で C-003）を実装する（AC-013、ADR-015）
- [X] T053 [P] [US6] `crates/perf/src/e2e_recovery.rs` に E231（AC-014）を実装する
- [X] T054 [P] [US8] `crates/perf/src/e2e_recovery.rs` に E232（S-29）を実装する
- [X] T055 [P] `crates/perf/src/recoveryperf.rs` に RP1〜RP9（contracts/perf-cli.md §3：`startup` と同じコールドの手順、READY → TaskDialog の表示（`EnumThreadWindows`）、`idle` の計算、`ULIDE_PERF_INPUT_LOG` の入力遅延、10 ms ごとの PWS、probe の `worker_ms_last`・`key_to_done_ms_last`・`ui_us_last`・`errlog`、exe の大きさ、本物のデータ領域が不変であることの確認 `real_area_untouched`）と `recoverykill`（§4、A-012。決まった乱数の種、`continuous_lost_s` の参考値）を実装する
- [X] T056 Release ビルドで `ulide-perf e2e --only recovery`（E209〜E232）と `ulide-perf e2e`（E01〜E232、単位 #8〜#10 が無ければその範囲は SKIP と理由）を実行し、すべて合格することを確かめる。失敗したら原因を直して再実行し、結果（各ステップの合否・取り込み画像の場所・データ領域の後始末の記録）を `specs/011-recovery-errlog/e2e-report.md` に記録する
- [X] T057 基準機（DEP-001）で `ulide-perf recoveryperf`・`recoverykill --runs 20`・`startup`・`idle`（S1）・`idle --tabs 3 --dirty 1`・`latency`・`latency --s2`・`open` と exe の大きさを測り、spec SC-001〜SC-015 の合否と値（`startup_clean_p50_ms`・`startup_clean_delta_ms`・`area_files_10s`・`worker_threads_10s`・`startup_crash_delta_ms`・`dialog_after_ready_p50_ms`・`idle_dirty_cpu_pct`・`idle_timer_fires`・`idle_writes`・`snap_input_p95_ms`・`snap_ui_us_max`・`snap10m_worker_p50_ms`・`snap10m_key_to_done_max_ms`・`snap1m_worker_p50_ms`・`snap100k_worker_p50_ms`・`snap_peak_delta_mb`・`snap_after_delta_mb`・`idle_pws_mb`・`restore1m_p50_ms`・`restore10m_p50_ms`・`log_record_us_max`・`log_write_p50_ms`・`exe_delta_kb`・`recoverykill` の `passed`・`continuous_lost_s`（参考））を `specs/011-recovery-errlog/e2e-report.md` に記録する。基準を超えたら憲章 原則 I の削減策の順で直す（基準を緩めない）。`continuous_lost_s` は A-001 の PO の判断の材料として e2e-report に明記する
- [X] T058 `quality-gate` を通し、`NOT READY` なら直して再実行する

**Checkpoint**: 全ストーリーの受入条件と性能の基準が実アプリで確かめられ、利用者の本物のデータ領域に痕跡が残っていない

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**: すぐ始められる。**T002（データ領域の分離）は US1 の実装（T020・T021）より前に必ず終える**（IDE が退避を始めると既存の E2E の強制終了の跡が次の起動に確認を出す）
- **Foundational (Phase 2)**: Setup の後。すべてのストーリーを止める
- **US1 (Phase 3)**: Foundational の後。MVP
- **US2 (Phase 4)**: Foundational の後。E2E（強制終了 → 復元）は US1 の退避が要る。単体テスト（T023〜T027）は US1 と並行できる
- **US3 (Phase 5)**: US1 の後（`RecoveryFlow` と `Schedule::forget`）
- **US5 (Phase 6)**: Foundational の後（ログの核 T012・T015）。US1・US2 と並行できる。T034 の `recovery_flow` の記録は US1・US2 の後
- **US4 (Phase 7)**: US1 の後
- **US6 (Phase 8)**: Foundational の後（T009・T012）
- **US7 (Phase 9)**: US1・US2 の後（起動の確認と退避の書き込みが揃ってから）
- **US8 (Phase 10)**: US1 の後
- **Polish (Phase 11)**: 望むストーリーがすべて終わった後
- **Verification (Final Phase)**: すべてのストーリーと Polish の後。最後の関門

### User Story Dependencies

- **US1 (P1)**: Foundational の後。他に依存しない
- **US2 (P1)**: 単体は Foundational の後。E2E は US1 の退避を使う
- **US3 (P1)**: US1 の `RecoveryFlow` に足す
- **US5 (P1)**: Foundational の後。独立に確かめられる（保存の失敗・内部エラー）
- **US4 (P2)**: US1 の結果の扱いに足す
- **US6 (P2)**: Foundational の後。独立
- **US7 (P1)**: US1・US2 の後（軽さの確認）
- **US8 (P3)**: US1 の後

### Within Each User Story

- テストを先に書き、失敗することを確かめる
- core（判定・形式）→ app（流れ）→ controller の配線 → E2E
- 各ストーリーの Checkpoint で既存のテスト・E2E が通ることを確かめる

### Parallel Opportunities

- Phase 1：T003 は T001・T002 と並行できる
- Phase 2 のテスト T004〜T007 はすべて並行。実装は T008 → T009（platform の型に依存）、T010・T011・T012 は並行、T013 は T008・T010・T011 の後、T014 は T013 の後、T015・T016 は並行
- US1 のテスト T017・T018、US2 のテスト T023〜T025 は並行
- US5（T032〜T035）と US6（T038）は US1〜US3 と並行して進められる
- 最終フェーズの T047〜T055 は別々の関数で並行して書ける（同じファイル `e2e_recovery.rs` の衝突に注意し、関数ごとに分ける）

---

## Parallel Example: Phase 2 のテスト

```text
Task: "T004 crates/platform/src/fake.rs と clock.rs の tests に PF01〜PF10・CK01〜CK06"
Task: "T005 crates/core/src/recovery/manifest.rs の tests に MF01〜MF20"
Task: "T006 crates/core/src/errlog.rs の tests に EL01〜EL24"
Task: "T007 crates/core/src/recovery/store.rs の tests に ST01〜ST17"
```

## Parallel Example: User Story 2 のテスト

```text
Task: "T023 crates/core/src/recovery/store.rs の tests に ST18〜ST34"
Task: "T024 crates/app/src/recovery_flow.rs の tests に RF30〜RF46"
Task: "T025 crates/core/src/tabs.rs の tests に復元したタブの属性"
```

---

## Implementation Strategy

### MVP First（User Story 1）

1. Phase 1（特に T002 のデータ領域の分離）→ Phase 2
2. Phase 3（US1）：編集から 5 秒で退避、アイドルで何もしない
3. **STOP and VALIDATE**：E210〜E212 と RP3（アイドル）を先に通す。単位 #1〜#10 の E2E が変わらないことを確かめる

### Incremental Delivery

1. US1（退避）→ US2（復元）で FR-006・FR-007 の価値が揃う（AC-008・010・011）
2. US3（削除）で痕跡を残さない（BRL-007 3）
3. US5（ログ）→ US6（上限）で FR-009（AC-013・014）
4. US4（失敗の通知）、US7（軽さの確認）、US8（シャットダウン）
5. 各段階で `cargo test --workspace` と E2E の既存の範囲が通ることを確かめる

---

## Notes

- [P] は別ファイル・未完了の依存なし。[Story] は追跡のため
- 各タスクの後か論理的なまとまりの後に確かめる（コミットは利用者の指示があるときだけ）
- A-001（連続入力中の強制終了）は PO 判断 2026-11-30 で最大待ち 5 秒（spec.md 冒頭）。実装済み（`SNAPSHOT_MAX_WAIT = Some(5 s)`、SC28・SC29・E212・`recoverykill` を合わせた）。値を変えるときは `SNAPSHOT_MAX_WAIT` の 1 行と SC28 の期待、`recoverykill` の判定を合わせて直す
- 同じファイルの同時の編集を避ける（`recovery_flow.rs`・`controller.rs`・`e2e_recovery.rs` は順に）
