# M-014 recovery

← FNC-001、FNC-003、FNC-006、FNC-007、BAT-002、SCR-001、SCR-007、IF-009、TBL-002、TBL-003、FR-006〜008、BRL-007、EX-002、EX-006、SC-004、ADR-011、ASM-108、NFR-011 ／ → [M-009 fileio](M-009_fileio.md)、[M-010 tabs](M-010_tabs.md)、[M-016 close_flow](M-016_close_flow.md)、[M-028 win32_fs](M-028_win32_fs.md)、[M-025 win32_dialogs](M-025_win32_dialogs.md)

## 1. 概要
未保存タブの退避（BAT-002：最後の編集から 5 秒後）、退避内容の削除、起動時の異常終了の検出と復元（SCR-007）を行う。自プロセスの退避フォルダ `recovery\<instance_id>\` とロックファイルを管理する（TBL-002、TBL-003、ADR-011）。

## 2. パッケージ/配置
- **Package**: `ulide-core`
- **File**: `crates/core/src/recovery.rs`（目録の読み書きは `recovery/manifest.rs`）
- 単位 #11 の注記（specs/011-recovery-errlog、R-02、A-020、A-028）：実装は 3 つに分かれる。UI スレッドの純粋な状態機械 `recovery/schedule.rs`（`Schedule`：タブごとの最後の編集・書き込み中の版・失敗の回数と次の再試行（表は `HashMap` ではなく線形探索の `Vec<(u32, TabSnap)>`＝`TabMap`：deviations.md #27）、タイマーの状態。以下の §4.1〜§4.3 の `Recovery` の UI 側）、ワーカーの `recovery/store.rs`（`Store`：データ領域・自分のフォルダ・ロック・**目録の正本**・確保した他のフォルダ。§4.1・§4.4〜§4.8 の書き込み・走査・読み込み）、目録の書き出し・読み込み `recovery/manifest.rs`（`toml` crate を使わず TBL-002 の形だけを扱う自前の実装：A-020）。controller 側の流れは `crates/app/src/recovery_flow.rs`（`RecoveryFlow`）。`Store` は `Arc<Mutex<Store>>` で、Io のワーカーだけが触る（M-003）。

## 3. 依存関係
- `platform::FsOps`：フォルダ作成、ロックの取得（共有なしで開く）、列挙、読み込み、削除（M-028）
- `platform::Window::set_timer`／`kill_timer`（M-020、実装 M-021。すべて 1 回だけ動くタイマー）
- `platform::FsOps::create_lock`／`try_claim_lock`（M-020）：自フォルダのロックの作成、他フォルダのロックの確保（TBL-002 §4）
- `fileio::write_atomic`（M-009）、`toml`（目録）
- `tabs`（M-010）：タブの状態、`dirty_since_snapshot`

## 4. 公開メソッド/関数定義
### 4.1 `Recovery::init(fs, data_dir, instance_id) -> Recovery`
起動時（FNC-001）に呼ぶ。`recovery\<instance_id>\` を作り、`lock` を `CREATE_NEW`・共有なしで開いて保持し、`pid=<PID> started=<UTC>` を書く（TBL-002 §2.1）。失敗したら退避を無効（`enabled=false`）にし、W-101 を通知して起動を続ける（TBL-002 §4）。

- 単位 #11 の注記（R-03、A-002、A-008、A-022）：起動時には呼ばない。`Recovery::init` に当たる処理は、最初の `SnapshotBatch` の中で `Store::ensure_dir` が行う：(1) `instance_id` を作る（乱数は std の `RandomState`：00_Data_Common §3.4）(2) `recovery\<id>\` を作る（`recovery\`・データ領域が無ければ先に作る）(3) `lock` を `create_lock`。(2)・(3) が失敗したら作りかけのフォルダを消して 1 回だけ作り直し、それでも失敗なら `DirFailed`（W-101）。**W-101 の後も退避を無効のままにせず**、次の退避の機会（間隔は §6 の注記）に作り直しを試み、作れたら W-101 を消す。一度も編集しない起動ではフォルダもロックも作らない。他のウィンドウの走査（§4.7）が (2) と (3) の間のフォルダを見つけても、ロックを作ってから消すことはしない（目録が無いフォルダは空として削除されるだけで、(3) が `NotFound` で失敗したときの作り直しで解決する）。

### 4.2 `on_edited(tab, now)`
#### 概要
未保存タブの内容が変わるたびに UI スレッドから呼ぶ（BRL-007 1）。
#### 処理フロー
1. `tab.snapshot_deadline = now + 5 秒`、`tab.dirty_since_snapshot = true`。
2. 全タブの期限の最小値にワンショットタイマーを設定し直す（`Window::set_timer(TIMER_SNAPSHOT, delay)`）。

- 単位 #11 の注記（R-01、A-001、A-004）：**手順 2 は編集のたびには張り直さない**（毎キーのシステムコールを避ける。結果は同じ：期限＝最後の編集＋5 秒）。`Schedule::on_edit` は最後の編集の時刻（`Instant`）と「前回の退避以降に変わったか」を記録するだけで、`TIMER_SNAPSHOT`（ID 4）が動いていないときだけ 5,000 ms のワンショットを設定する（`Arm`）。発火したら `kill_timer` してから期限（最後の編集＋5 秒。`WM_TIMER` の分解能の許容 16 ms）を過ぎたタブを退避し、期限前のタブが残っていれば最も早い期限までの残り時間で張り直す（入力が 5 秒未満の間隔で続く間も、下の最大待ちにより最初の未退避の編集から 5 秒で書く）。例外として、**失敗の後は編集で期限が早まる**：再試行の間隔（§6 の注記）で待っているタブでも、新しい編集があれば通常どおり最後の編集から 5 秒に早め、タイマーを張り直す。**連続入力の最大待ち時間は 5 秒**（PO 判断 2026-11-30、A-001）：期限は「最後の編集＋5 秒」と「前回の退避の開始以降の最初の編集＋5 秒」の早い方で、入力が途切れなくても失う編集は直前 5 秒以内になる（NFR-011・AC-096）。定数 `SNAPSHOT_MAX_WAIT: Option<Duration> = Some(5 s)`（`None` にすると BRL-007 1 のデバウンスだけになる）。Undo で保存済みの状態へ戻ったタブは、次の退避の時刻に「書かずにエントリを削除」する（A-004）。判定は `Instant` を引数で受ける純関数で、表駆動のテストにしている。

### 4.3 `on_timer(tabs, now) -> Vec<SnapshotJob>`
1. 期限を過ぎ、`dirty_since_snapshot` の未保存タブを選ぶ。
2. タブごとに rope の複製（O(1)：ADR-006）、`revision`、メタ情報（元のパス・表示名・BOM・改行の集計・新規か・読み取り専用・基準値）を取り、ジョブにする。
3. まだ期限前のタブがあれば次の期限でタイマーを設定、無ければタイマーを止める（NFR-004）。
4. 目録のエントリが 1,000 件に達している場合は、新しいタブの退避をしないで W-102（TBL-002 §2.2）。

- 単位 #11 の注記（R-01、R-02、A-028）：`on_timer` は `Schedule::on_timer(now, tabs) -> Due` で、期限を過ぎた複数のタブを **1 つのジョブ（`SnapshotBatch`）にまとめる**（手順 2 のタブごとのジョブにしない：目録の書き込みを 1 回にするため）。手順 3 のタイマーの張り直しと止め方は §4.2 の注記のとおり。手順 4 の上限に達したタブは「上限」として扱い（`Schedule` が持つ）、**1 つでも上限を超えているタブがある間は W-102 を出し続ける**。

### 4.4 `write_snapshot(job, fs) -> Result<SnapshotDone, CoreError>`（ワーカー）
1. rope をバイト列にし、FNV-1a 64 を計算する。
2. `tab-<tab_id>.bin` を原子的置換で書く（TBL-003）。
3. 目録を「メモリ上の目録の写し＋このエントリ」で作り直し、原子的置換で書く（順序：内容 → 目録：TBL-002 §4）。目録の写しは UI スレッドの `Recovery.manifest` からジョブに入れ、書き込みはワーカー 1 本に順に流す（仮置き M-29: 2 本のワーカーが同時に目録を書いて古い内容で上書きするのを防ぐため、退避と目録の書き込みは常にワーカー 0 に送る）。
4. UI で結果を受けたら、`revision` が変わっていなければ `dirty_since_snapshot = false`。W-104 を表示中なら消す。

- 単位 #11 の注記（R-02、R-07、A-021、A-028）：手順 3 の「目録の写しをジョブに入れる」は採らない（仮置き M-29 の問題の解決）。2 つのジョブが続くと、後の写しに前のジョブの結果（大きさ・ハッシュ）が無く、古い目録で上書きするため。**目録の正本をワーカー側の `Store` に置き**、Io の FIFO だけで順序（保存 → 削除、退避 → 削除）を守る。`Store::snapshot_batch(items, now_ms)` は複数のタブの内容（`tab-<id>.bin`）を全部書いてから**目録を 1 回だけ**書く（順序は内容 → 目録のまま）。手順 1・2 は `FsOps::write_atomic_parts`（M-020）で rope のチャンクを連結せずに原子的に書き、FNV-1a 64 も同じチャンクの順に増分で計算する（10 MB のタブでも一時的な確保はチャンクの参照の配列 ≈ 160 KB。`to_bytes()` は使わない）。**実装では `FsOps::write_atomic_stream`（イテレータ）に直接渡し、参照の配列も作らない**（書きながらハッシュ・長さを数える：deviations.md #25）。書き込み中に `NotFound` で失敗したときは、自分のフォルダが他のウィンドウの走査で消された可能性があるので、**自分のフォルダを 1 回だけ作り直して**やり直す。手順 4 の結果はタブごとの `Written { tab_id, rev }`／`Failed { tab_id, err }` と、全体の `DirFailed`（W-101）。
- 単位 #11 の注記（R-12）：`RecoveryFlow::on_saved`（保存の成功で呼ぶ）は、そのタブがまだ未保存のまま（保存中に編集された）なら何もしない（エントリを削除しない）。`RecoveryFlow::before_close`（終了の前に `Finish` を出す）は 1 回だけ実行する。

### 4.5 `remove_entry(tab_id) -> Job`
保存成功・「保存せずに閉じる／終了」・競合の再読み込みで呼ぶ（BRL-007 3）。目録からエントリを除いて書き → `tab-<id>.bin` を削除（TBL-002 §4）。

- 単位 #11 の注記（R-10）：`Store::remove(tabs) -> usize` は失敗した数を返す（0 なら全部成功）。**目録の書き込みに失敗したときは内容（`tab-<id>.bin`）を削除しない**（目録が指すファイルは必ず存在する、の不変条件を守る）。書き込み中のジョブの後に Io の FIFO で並ぶので順序は保たれる。

### 4.6 `shutdown_clean()`
正常終了（FNC-003）の最後に、`lock` を閉じて自フォルダごと削除する。

- 単位 #11 の注記（R-04、R-10、A-003、A-005）：`Store::finish(keep)`（`Job::Recovery(Finish { keep })`）。`keep=false`（未保存のタブが無い）：ロックを閉じ、自フォルダを削除し、`recovery\` が空なら `recovery\` も削除する（他のウィンドウのフォルダがあれば失敗するだけ）。`keep=true`：まだ退避していない未保存のタブを先に `SnapshotBatch` で出してから、ロックだけを閉じる（フォルダとエントリは残り、次の起動の復元確認の対象になる）。終了時の待ちは M-001 §4.2 の最大 1 秒の中で、間に合わなければプロセスの終了でロックが外れる（安全側）。

### 4.7 `scan(fs, data_dir, own_id) -> Job<ScanResult>`
#### 概要
起動後、初回描画の後にワーカーで行う（ASM-108）。
#### 処理フロー
1. `recovery\` 直下の自分以外のフォルダごとに、`lock` を共有なしで開く：
   - `ERROR_SHARING_VIOLATION` → 実行中のウィンドウ。対象外（SC-004、AC-011）。
   - 開けた、または `lock` が無い（無ければ作って開く）→ 異常終了したウィンドウ。ハンドルを保持して確保する（他のウィンドウの対象から外す：SCR-007 §4）。
2. `manifest.toml` を検証する：1 MiB 以下、TOML として解釈できる、`instance_id` がフォルダ名と一致。各エントリの `tab-<id>.bin` の存在・`byte_len`・`fnv1a64` を確認し、一致しないものは除いて件数を数える（W-103。ファイルは消さない）。
3. 有効なエントリが 0 件で、検証失敗も無いフォルダは削除する。
4. 有効なエントリを `saved_at` の古い順に並べ、`Notify::RecoveryFound` で返す（0 件なら返さない）。

- 単位 #11 の注記（R-04、R-09、A-003、A-007、A-027）：
  - **走査を出すのは `recovery\` があるときだけ**（最初の描画の後に `stat` を 1 回：M-001 §4.1）。結果は `Notify::Recovery(Found(ScanResult { candidates, invalid, invalid_dir }))`（`invalid` は無効なエントリの数。目録が壊れていれば 1。`invalid_dir` は無効なものがあった最初のフォルダ。W-103）。
  - 手順 1 の「`lock` が無い（無ければ作って開く）」は、`try_claim_lock` が `LockClaim::Missing` を返す形に変わった（M-028 §4.7）。**目録があるときだけ**呼び出し側が `create_lock`（`CREATE_NEW`）で確保して `Claimed` として扱い、目録も無ければフォルダを `delete_permanent` する（空のフォルダの後始末。作成途中の他のウィンドウのフォルダを守る：§4.1 の注記）。
  - 手順 2 のハッシュの確認は走査では行わない（**「復元する」で内容を読むときに確かめる**。走査は目録の形式・ファイルの有無・大きさ（`stat`）だけ：I/O が 2 倍にならず、確認の表示までが速い。TBL-002 §4「目録の検証」・TBL-003 の注記も同じ）。
  - 手順 3 は「有効が 0 件で検証失敗も 0 件」のフォルダだけを削除する。**有効が 0 件でも無効なエントリがあるフォルダは、ロックを解放して残す**（ファイルは利用者が手動で回収できる）。
  - `Store::release` は確保したフォルダを、**エントリが残っていないとき（解析できなかったものも含めて 0 件）だけ**削除してからロックを閉じる。
  - `Store::read_entry` は `NotFound`・`TooLarge`（走査の後に消えた・大きくなった）も無効（`RestoreError::Invalid`）として扱い、W-103 にする。

### 4.8 `restore(entry, tabs) -> Result<TabId, CoreError>` / `discard(entry)`
- `restore`（SCR-007「復元する」、仮置き D-10）：(1) 退避内容を読み、TBL-002 の属性（元のパス・BOM・改行の集計・新規か・読み取り専用・基準値）を持つ未保存のタブを作る。元のパスのタブが既にあれば、パスを持たない新規タブ「{表示名}（復元）」にする（仮置き S-42）。元のパスが存在しなければ「ディスク上に無し」 (2) 直ちに自フォルダへ退避（`write_snapshot`） (3) 成功したら元のエントリを削除（目録 → 内容）。(2) が失敗したら元のエントリを残し W-104（SCR-007 §5）。
- `discard`：元のエントリを削除。
- 全エントリの処理後、空になったフォルダを削除し、ロックのハンドルを閉じる。「後で確認する」（仮置き S-43）では処理せずハンドルを閉じる。

- 単位 #11 の注記（R-11、A-007、A-014、A-015、A-019）：`restore` は `Job::Recovery(ReadEntry { idx, cand })`（ワーカーで `read_file(limit = byte_len)` → 大きさ・ハッシュ・UTF-8 の確認）と、UI での `Buffer::from_restored(text, bom, new_eol)`（改行の集計は内容から数え直し、新しい改行は目録の `new_eol`）に分かれる。`discard` は `Discard { idx, cand }`（目録 → 内容の順）。(1) の「元のパスが存在しなければ『ディスク上に無し』」は、**復元の時点ではディスクを調べない**（`open_restored` は `missing=false`。余分な I/O を避ける。元のファイルが消えていれば、既存の監視（単位 #10）が後で検出する：A-015）。基準値（`disk_mtime`／`disk_size`）は引き継ぎ、保存の前の確認（C-006、ASM-109）に任せる。元のパスのタブが既にあるときは、パスを持たない新規タブ「{表示名}（復元）」にする（S-42）。復元したタブの Undo 履歴は空で、未保存（●）で始まる（A-014）。(2) の退避は、タブを作った直後にそのタブだけの `SnapshotBatch` を出し、結果が成功なら (3) の `Discard` を出す。次のエントリの確認は (2) の完了を待たずに出す。ハッシュが合わない・読めないときはタブを作らず W-103（ファイルは残す）。Esc・×（後で確認する）は残りを処理せず `Release`。全件の後、復元したタブがあれば最後のものをアクティブにし、起動時の未編集の「無題-1」を閉じる。

### 4.9 `snapshot_all_now(tabs, fs)`
OS のシャットダウン（`WM_QUERYENDSESSION`、仮置き S-29）で、未保存の全タブを UI スレッドで同期に退避する（期限を待たない）。

- 単位 #11 の注記（R-13）：`WindowHandler::session_ending`（M-020）→ controller が「変わったか」が true の未保存のタブについて、UI スレッドで `Store::snapshot_batch` を直接呼ぶ（`Store` のロックを取る。Io のワーカーが書き込み中ならその終わりを待つ）。ダイアログは出さない。`WM_ENDSESSION(TRUE)` では何もしない（ロックはプロセスの終了で外れ、フォルダは残る）。

## 5. 内部構造
```rust
pub struct Recovery {
    enabled: bool,
    dir: PathBuf,                       // recovery\<instance_id>
    lock: Option<FileHandle>,           // 共有なしで保持
    manifest: Manifest,                 // メモリ上の目録（正本）
    failing: bool,                      // W-104 表示中
    claimed: Vec<ClaimedFolder>,        // 復元確認中の他フォルダ（lock を保持）
}
pub struct Manifest { instance_id: String, app_version: String, entries: Vec<SnapshotEntry> }
pub struct SnapshotEntry {
    tab_id: u32, byte_len: u64, fnv1a64: u64, original_path: Option<String>,
    display_name: String, bom: bool, lf_count: u64, crlf_count: u64,
    new_file: bool, read_only: bool, disk_mtime: Option<String>, disk_size: Option<u64>,
    saved_at: String,
}
const SNAPSHOT_DELAY: Duration = Duration::from_secs(5);
const MAX_ENTRIES: usize = 1000;
```
- 単位 #11 の注記（specs/011-recovery-errlog data-model）：上の `Recovery` は UI 側の `Schedule`（`schedule.rs`）とワーカー側の `Store`（`store.rs`。目録 `manifest` の正本・自フォルダ・ロック・確保した他のフォルダ）に分けた（§2 の注記）。`SnapshotEntry` の `lf_count`／`crlf_count` は現在の内容の集計とし、`new_eol` を足し、`disk_mtime` は FILETIME（100 ns）のまま持つ（TBL-002 §2.3 の注記）。定数に `SNAPSHOT_MAX_WAIT`（`Option<Duration>`）・`TIMER_SLACK`（16 ms）・`RETRY_STEPS = [5, 10, 20, 40, 60]`（秒）を足す。

## 6. エラーハンドリング
- 退避の書き込み失敗（EX-006）：W-104、そのタブの期限を `now + 5 秒` にして再試行（仮置き M-12）。記録は TBL-004 の重複抑止で 1 回（TBL-003 §4）。編集は続けられる。
  - 単位 #11 の注記（R-12、A-006）：再試行の間隔は 5 → 10 → 20 → 40 → 60 秒（以降 60 秒。`RETRY_STEPS`）で、成功で戻す（M-12 の「5 秒ごと」は失敗が続く間に起き続けるので採らない）。新しい編集があればそのタブは通常どおり最後の編集から 5 秒（§4.2 の注記）。記録は `recovery snapshot_failed`（`path` はそのタブの元のパス）。**W-104 は、失敗中のタブが 1 つも無くなったときだけ消す**（1 つが成功しても、別のタブが失敗中なら残す）。
- ロック・フォルダの作成失敗：退避を無効にし W-101。
  - 単位 #11 の注記（A-008）：「無効にする」のではなく次の退避の機会に作り直す（§4.1 の注記）。記録は `recovery dir_failed`。
- 目録・退避内容の検証失敗：そのエントリを復元対象から外し W-103（ファイルは残す）。単位 #11 の注記：記録は `recovery invalid_entry`（WARN）、復元で読めなかったときは `recovery restore_failed`（ERROR）。内容のハッシュの検証は復元のとき（§4.7 の注記）。
- 他フォルダの削除失敗：WARN を記録し、次回起動時に再試行される（ロックが開けるため）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（§2：`Schedule`／`Store`／`manifest` の分割、§4.1：フォルダ・ロックは最初の退避で作る A-002・A-008、§4.2：タイマーは編集のたびに張り直さない A-001、§4.3・§4.4：まとめて 1 ジョブ・目録の正本はワーカー側 A-028・`write_atomic_parts`／`write_atomic_stream` A-021・deviations.md #25、§4.7：走査は `recovery\` があるときだけ A-003・ハッシュは復元のとき A-007・`LockClaim::Missing` A-027、§4.8：復元時にディスクを調べない A-015、§6：再試行の間隔 A-006） | — |
