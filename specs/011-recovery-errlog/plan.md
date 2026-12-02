# Implementation Plan: 未保存内容の退避・復元とエラーログ

**Branch**: `011-recovery-errlog` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/011-recovery-errlog/spec.md`

## Summary

未保存のタブを、最後の編集から 5 秒間編集が無かった時点で `%LOCALAPPDATA%\UltraLightIDE\recovery\<instance_id>\` に原子的に退避し（BRL-007・ADR-011・TBL-002／003）、
次の起動で異常終了したウィンドウの退避内容を 1 件ずつ C-003 で「復元する／破棄する」と確認する（SCR-007）。エラー・パニックは `logs\error.log`（2 世代 × 500,000 バイト）に
内容を含めずに 1 行ずつ記録する（ADR-017・TBL-004）。

軽さのための中心の決定：
- **タイマーは編集のたびに張り直さない**。最初の編集で 5 秒のワンショット（ID 4）を 1 回だけ設定し、発火のときに期限前のタブがあれば残りで張り直す。未保存の変更が無ければタイマーは無い（R-01）。
- **起動時に何も作らない**。自分のフォルダとロックは最初の退避のとき（A-002）。起動時は最初の描画の後に `recovery\` の有無を 1 回調べるだけで、跡が無ければワーカーも作らない（A-003）。データ領域は `LOCALAPPDATA` から求め、遅延ロードの shell32 を起動ごとに読まない（R-05）。
- **全体の複製を作らない**。rope のチャンクを部分の列のまま原子的に書く（`write_atomic_parts`、R-07）。
- **目録の正本はワーカー側**（`Arc<Mutex<Store>>`）に置き、退避・削除・走査・復元のジョブはすべて `Lane::Io` の FIFO（R-02）。期限を過ぎた複数のタブは 1 ジョブ・目録 1 回。
- **依存を足さない**。目録は TOML の部分集合を自前で読み書きし（R-08）、スタックの位置は `RtlCaptureStackBackTrace`（R-15）、現地時刻は `FileTimeToLocalFileTime`（R-17）。新しい crate・`windows` の feature なし。
- エラーログのスレッドは最初の記録で作る（エラーが無ければ 0：R-14）。

検証は表駆動テスト（SC・MF・ST・EL・CK・PF・PW・MS・RF・LG・WK）、`ulide-perf e2e --only recovery`（**E209〜E232**）、`recoveryperf`（RP1〜RP9）、`recoverykill`（AC-096）。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#10 と同じ）

**Primary Dependencies**: 新しい crate は追加しない（`toml`・`chrono`・`log`・`backtrace` を使わない：R-08・R-14・R-15・R-17、A-020）。`windows` の既存の feature
（`Win32_Storage_FileSystem`・`Win32_System_Threading`・`Win32_System_Diagnostics_Debug`・`Win32_System_LibraryLoader`・`Win32_UI_Shell`）で足りる。判定記録（`docs/decisions/`）は不要

**Storage**: `%LOCALAPPDATA%\UltraLightIDE\recovery\<instance_id>\{lock, manifest.toml, tab-<id>.bin}`（TBL-002・TBL-003。`manifest.toml` に `new_eol` を追加：A-019）、
`%LOCALAPPDATA%\UltraLightIDE\logs\{error.log, error.1.log}`（TBL-004）

**Testing**: `cargo test -p ulide-core`（SC01〜SC30、MF01〜MF20、ST01〜ST34、EL01〜EL24）、`cargo test -p ulide-platform --features fake`（PF01〜PF10、CK01〜CK06）、
`cargo test -p ulide-platform-win32`（PW01〜PW18）、`cargo test -p ulide-ui`（MS01〜MS08）、`cargo test -p ulide-app`（RF01〜RF46、LG01〜LG10、WK01〜WK05、`--test panic_hook`）、
`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only recovery`（E209〜E232）、`ulide-perf recoveryperf`・`recoverykill --runs 20`・`startup`・`idle`・`idle --tabs 3 --dirty 1`・`latency`・`open`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**（測り方は [contracts/perf-cli.md](contracts/perf-cli.md) §3・§4。spec の SC と NFR の対応）:

| 対象 | 基準 | NFR／SC | 測り方 | 見積もり |
| -- | -- | -- | -- | -- |
| 起動（跡なし） | コールド中央値 ≤ 100 ms、単位 #10 から +1 ms 以内、10 秒でデータ領域のファイル 0、ワーカー 0 | NFR-001、SC-008 | RP1（`startup` と同じ 20 回） | パニックフックの登録（数 µs）＋最初の描画の後の環境変数 1 つと属性の取得 1 回（≈20〜50 µs、READY の後） |
| 起動（跡あり） | READY の中央値が跡なしから +2 ms 以内、READY → C-003 の表示 中央値 ≤ 300 ms | NFR-001、ASM-108、SC-009 | RP2 | 走査（列挙・目録の読み込み・stat 3 回）≈ 2〜5 ms、Io のスレッドの作成 ≈ 0.2 ms、comctl32 の遅延ロードと TaskDialog の作成 ≈ 30〜80 ms |
| アイドル | CPU ≤ 0.1%、タイマーの発火 0、書き込み 0（退避済みの未保存のタブあり） | NFR-004、RSK-006、AC-009、SC-003・010 | RP3、E211、`idle --tabs 3 --dirty 1` | 退避の後はタイマーなし。ログのスレッドはエラーが無ければ無い |
| 入力 | 10 MB の退避の最中の入力 p95 ≤ 16.7 ms、発火 1 回の UI 側 ≤ 1 ms | NFR-005・009、SC-011 | RP4（M-05 の受信 → 転送完了） | キー 1 回の追加は `Instant::now()` と `TabMap`（線形探索の `Vec`）の更新（< 1 µs。実装：deviations.md #27）。発火時は `BufferSnapshot` の O(1) の複製と属性の写し（≈ 10 µs／タブ） |
| 退避の費用 | 10 MB：ワーカー中央値 ≤ 300 ms、最後の編集から完了まで ≤ 6 s。1 MB ≤ 40 ms、100 KB ≤ 15 ms | NFR-011、SC-013 | RP5 | FNV-1a ≈ 10 ms／10 MB、書き込み＋`FlushFileBuffers` ≈ 30〜150 ms、目録 ≈ 2〜5 ms |
| メモリ | 退避中の PWS の一時的な増加 ≤ 2 MB、完了 2 秒後 ≤ 0.2 MB、アイドル ≤ 30 MB | NFR-002、SC-012 | RP6 | チャンクの参照の配列 ≈ 160 KB／10 MB、目録の文字列 ≈ 1 KB／エントリ。全体の複製なし（R-07）。Io のスレッドのスタック（256 KiB の予約、使った分だけ） |
| 復元 | 1 MB 中央値 ≤ 200 ms、10 MB ≤ 500 ms | NFR-007 相当、SC-013 | RP7 | 読み込み＋ハッシュ＋UTF-8 の検証（ワーカー）＋rope の構築 |
| ログ | 依頼 ≤ 50 µs、書き込み中央値 ≤ 5 ms、エラーが無ければスレッド・ファイル 0 | SC-014 | RP8、E209 | 依頼は重複表の確認と待ち行列（`Mutex<VecDeque>`）への追加と `unpark`（実装：deviations.md #27）。書き込みはミューテックス＋追記 1 回 |
| exe | 増加 ≤ 250 KB、合計 ≤ 10 MB（PO 判断 2026-12-03 で 80 KB から改訂：deviations.md #27） | NFR-003、SC-015 | RP9 | 目録の読み書き・ログの整形・流れ・測定の入口 ≈ 40〜70 KB（見積もり。実装後は +274 KB、縮小後 +233 KB） |
| 信頼性 | 20 回中 20 回 | NFR-011、AC-096、SC-002 | `recoverykill` | A-012 の手順 |

**Constraints**: 起動時に退避フォルダ・ロック・ログ・ワーカー・タイマーを作らない（CON-005、原則 III）。UI スレッドでディスク I/O をしない（例外は最初の描画の後の
属性の取得 1 回：A-003、OS のシャットダウンの同期の退避：S-29、画面の処理のパニックの同期の記録：M-015 §4.4）。ファイルの内容をログ・probe・測定記録に出さない（FR-025・035）。
`unsafe` は platform-win32 だけ。

**Scale/Scope**: 1 ウィンドウの退避エントリ ≤ 1,000、タブの内容は 50 MB 超もありうる（TBL-003 §4）。表駆動テスト約 230 ケース、E2E 24 ステップ、測定 2 種（RP 9 項目・AC-096）

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動予算：「予備 12 ms」の中から ≈ 0.01 ms（パニックフックの登録）。退避フォルダの作成（M-001 手順 4 の 3 ms 枠）は起動から外した（A-002）。走査は READY の後で起動予算の外（ASM-108）。メモリ：退避の状態（数十バイト／タブ）と目録（≈ 300 バイト／エントリ）は「UI 状態 2 MB」の枠、Io のスレッド・ログのスレッド（64 KiB）は「プロセス基盤 5 MB」の枠。退避の一時的な確保は全体の複製なし（≤ 2 MB）。入力経路：キー 1 回で時刻の記録だけ。exe +40〜70 KB。すべて RP1〜RP9 で実測して記録 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい crate なし、`windows` の feature の追加なし。`toml`（目録）・`std::backtrace`／`backtrace`（スタック）・`chrono`（時刻）・`log`（ログ）を使わない理由は R-08・R-15・R-17・R-14、A-020 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | 起動時：パニックフックの登録だけ。最初の描画の後の属性の取得 1 回（跡があるときだけ走査のジョブ）。アイドル：退避のタイマーは未退避の変更がある間だけのワンショット（ADR-011）、失敗の間の再試行も間隔を広げる（A-006）。ログのスレッドは最初のエラーで作り、待機中は `park` で眠る（CPU 0。実装：deviations.md #27、当初はチャネルの受信）。E209・E211・RP1・RP3 で確かめる |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | 判定（BRL-007 のタイミング・削除、BRL-008 の上限・重複）・目録・走査・ログの整形は `ulide-core`（std と `ulide-platform` の型だけ）。`FsOps` の追加・`Clock`・`LockHandle` は `ulide-platform`、Win32 の実装（ロック・追記・ミューテックス・`RtlCaptureStackBackTrace`・`FileTimeToLocalFileTime`・`WM_QUERYENDSESSION`）は `ulide-platform-win32`、文言は `ulide-ui`、流れ・パニックフックは `ulide-app`（`#![forbid(unsafe_code)]`）。向きは `app → ui → core`、`app → platform-win32 → platform` のまま。BRL-007・BRL-008 の全条件を SC・ST・EL の表駆動テストで網羅（FR-034） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込み先は `%LOCALAPPDATA%\UltraLightIDE\{recovery,logs}` だけ（ADR-013、NFR-017）。退避は原子的（ADR-009・011）。退避内容は既定の ACL のまま。正常終了で自分のフォルダを消し（未保存が残る場合は A-005 で残す）、ロックはプロセスの終了で外れる。常駐物なし（ログのスレッドはプロセス内）。ミニダンプを書かない（ADR-017）。ログにファイルの内容・パニックの文言を書かない（`Detail` の型で保証：A-009）。測定の道具は本物のデータ領域に触れない（A-018） |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-006〜008、FR-006〜009、AC-008〜014・096、NFR-001〜005・007・009・011・017、BRL-007・008、EX-002・006、ASM-015・024・025・029・039・041・077・108・109、RSK-006、ADR-009・011・013・015・017、TBL-002〜004、SCR-007、SCR-001（S-29）、00_Screen_Common C-003・W-101〜W-104・E-901・S-02・S-42・S-43・S-47、00_Data_Common §2.1・§3.4、IF-009、M-001 §4.3、M-003、M-014、M-015、M-020、M-021、M-028 §4.5〜4.7、M-036、00_Module_Common M-05・M-06・M-54・M-56 |

**設計書との差分（原則 VI。要件（FR／AC／NFR／BRL）と食い違うものは無い。実装と同じ変更で各設計書に注記する：T043）**：
- 退避フォルダ・ロックは起動時ではなく最初の退避のとき（M-001 §4.1 手順 4、M-014 §4.1、TBL-002 §4「作成」：A-002）。W-101 も最初の退避の機会で、以後も再試行（TBL-002 §4「ロックの取得失敗」：A-008）。
- 起動時の走査は `recovery\` があるときだけ（ASM-108 の具体化：A-003）。データ領域は `LOCALAPPDATA` を先に使う（ADR-013・M-028 §2 の `SHGetKnownFolderPath` は無いときの代わり：A-023）。
- タイマーは編集のたびに張り直さない（M-014 §4.2：A-001、R-01）。再試行の間隔を広げる（M-014 §6 の仮置き M-12：A-006）。
- 目録の正本はワーカー側、退避はまとめて目録 1 回（M-014 §4.4 の仮置き M-29 の問題の解決：A-028）。
- ハッシュは復元のときに確かめる（M-014 §4.7・TBL-002 §4「目録の検証」：A-007）。
- `try_claim_lock` はロックが無いとき作らずに `Missing`（M-028 §4.7：A-027）。
- 目録に `new_eol` のキーを追加（TBL-002 §2.3：A-019）。`disk_mtime` は 100 ns の端数を保つ 7 桁の小数（TBL-002 の ISO 8601 の範囲内）で、メモリでは `SnapshotEntry.disk_mtime: Option<u64>`（FILETIME）（実装：deviations.md #3）。
- 実装での追加の差分は [deviations.md](deviations.md)（#1〜#22）を正とする。
- `instance_id` の乱数は std の `RandomState`（00_Data_Common §3.4・D-05 の `BCryptGenRandom` の代わり：A-022）。
- `FsOps::write_atomic_parts` を追加（M-020 §5：A-021）。実装では本体を `write_atomic_stream`（イテレータ）にし、`write_atomic_parts` はこれを呼ぶ提供メソッドにした（deviations.md #25）。`Clock` トレイト（M-020 の `Clock` の具体化）。
- パニックの文言を記録しない・スタックは `RtlCaptureStackBackTrace`（M-001 §4.3・M-015 §4.4：A-009・A-026）。
- 番号：タイマー 4、ダイアログの tag 15、ボタン 121・122、`WM_APP + 0x54`、E209〜E232（A-030）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。起動時に動くものはパニックフックの登録と最初の描画の後の属性の
取得 1 回だけ。常駐物はエラーが起きた後のログのスレッド 1 本（プロセス内、眠ったまま）と、既存の Io のワーカー（最初の退避か走査で作られる）。通信・新しい依存・
アイドル時のタイマーは無い。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/011-recovery-errlog/
├── spec.md
├── plan.md               # このファイル
├── research.md           # R-01〜R-18
├── data-model.md         # 型・状態遷移
├── quickstart.md
├── assumptions.md
├── checklists/requirements.md
├── contracts/
│   ├── core-recovery-errlog.md   # SC・MF・ST・EL・CK
│   ├── platform-recovery.md      # FsOps の追加・PF・PW・capture_frames・WM_QUERYENDSESSION・WM_APP+0x54
│   ├── ui-app-recovery.md        # MS・RF・LG・WK
│   └── perf-cli.md               # E209〜E232、recoveryperf（RP1〜RP9）、recoverykill、データ領域の分離
└── tasks.md              # /feature-tasks の出力
```

### Source Code (repository root)

```text
crates/
├── platform/src/
│   ├── fs.rs                 # FsOps の追加（既定の実装つき）、LockHandle、LockClaim、Paths::data_dir
│   ├── clock.rs              # 新規：Clock、UtcClock、DateParts、iso8601_utc、iso8601_utc_100ns・parse_iso8601_utc_100ns（FILETIME の往復）、FILETIME の変換（実装：deviations.md #2）
│   ├── ui.rs                 # Handler::session_ending・perf_fault・probe_recovery・probe_errlog、RecoveryProbe、ErrlogProbe
│   └── fake.rs               # FakeFs のロック・追記・deny_write・fail_next、FakePaths::data_dir
├── platform-win32/src/
│   ├── fs.rs / fs/atomic.rs  # write_atomic_stream／write_atomic_parts（専用の atomic_replace_parts。deviations.md #24・25）、delete_file・remove_dir・append_locked・create_lock・try_claim_lock
│   ├── paths.rs              # data_dir（LOCALAPPDATA → SHGetKnownFolderPath、OnceLock）
│   ├── diag.rs               # 新規：capture_frames、Win32Clock
│   ├── window.rs             # WM_QUERYENDSESSION → session_ending、WM_APP+0x54 → perf_fault
│   └── perf.rs               # WM_PERF_FAULT、probe の recovery・errlog
├── core/src/
│   ├── recovery.rs           # 新規（mod）：schedule.rs・manifest.rs・store.rs
│   ├── recovery/{schedule,manifest,store}.rs
│   ├── errlog.rs             # 新規：Record・Detail・format_record・Dedup・ErrLog
│   └── buffer.rs             # fnv1a_update（増分）、Buffer::from_restored、BufferSnapshot の BOM なしのチャンク
├── ui/src/
│   └── messages.rs           # C-003・W-101〜W-104・（復元）・BTN_RESTORE／BTN_DISCARD_RESTORE
├── app/src/
│   ├── recovery_flow.rs      # 新規：RecoveryFlow（タイマー 4、tag 15、復元の流れ、通知、probe）。作業は `Out` を返し controller の `apply_recovery` が実行（実装：deviations.md #14・#15）
│   ├── diag.rs               # 新規：errlog()、install_panic_hook()
│   ├── workers.rs            # Job::Recovery、Notify::Recovery、RecoveryJob::PerfPanic、RecoveryNote::Panicked（PerfPanic → E-901）（実装：deviations.md #18）
│   ├── controller.rs         # 編集・保存・閉じる・終了・最初の描画・timer・dialog_done・notified・session_ending・perf_fault・probe の配線
│   ├── file_flow.rs          # 保存・読み込みの失敗の記録（LG01〜LG03）
│   ├── main.rs               # install_panic_hook、with_clock(Win32Clock)
│   └── tests/panic_hook.rs   # LG06（別のテストバイナリ）
└── perf/src/
    ├── proc.rs               # 起動ごとの LOCALAPPDATA（§0）
    ├── fixtures.rs           # rc\、crashed(area,n,size)、DataArea（Cargo.toml：ulide-core に依存。実装：deviations.md #11）
    ├── e2e_recovery.rs       # 新規：E209〜E232
    ├── recoveryperf.rs       # 新規：RP1〜RP9、recoverykill
    └── main.rs               # --only recovery、recoveryperf、recoverykill
```

**Structure Decision**: 既存の 6 crate のまま。新しいモジュールは core の `recovery`・`errlog`、platform の `clock`、platform-win32 の `diag`、app の `recovery_flow`・`diag`、perf の 2 つ。

## 実装の要点（順序と注意）

1. **データ領域の分離が最初**（perf の `proc.rs`）。IDE が退避を始めると、単位 #1〜#10 の E2E の強制終了が次の起動に確認を出してしまう。退避の書き込みを有効にする前に、すべての起動が新しい `LOCALAPPDATA` を使うようにして、既存の E2E が通ることを確かめる。
2. platform の追加はすべて既定の実装つき（単位 #8 を実装中の別の作業と、#9・#10 の追加を壊さない）。単位 #9 の `create_dir`・`delete_permanent` が先にあればそれを使う。
3. core は OS なしで完結させる（`Schedule` は `Instant` を引数で受ける、`Store` は `FsOps` 越し）。表駆動テストを先に書く。
4. controller への配線は 1 か所ずつ：`edit_tab_with`（編集）、`ApplySaved`（保存）、`close_tab`（閉じる）、`close`（終了）、`fire_perf_open` の位置（最初の描画の後）、`timer`、`dialog_done`（tag 15）、`on_notify`（`Notify::Recovery`）。controller.rs は大きいので、判断は `RecoveryFlow` に置き、controller は呼ぶだけにする。
5. ログの呼び出しは `diag::errlog().record(...)` の 1 行。`Detail` は `&'static str` と数値だけ。パスは `Option<PathBuf>`。
6. パニックフックは `main` の最初。`catch_unwind` → `abort()`（001 A-024）はそのまま。フックのテストは別のテストバイナリ。
7. 文言・番号は既存と衝突しないことをテストで確かめる（タイマー 4、tag 15、ボタン 121・122、`WM_APP+0x54`）。

## Complexity Tracking

違反なし（記入不要）。
