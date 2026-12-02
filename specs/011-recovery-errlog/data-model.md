# Data Model: 未保存内容の退避・復元とエラーログ

**Feature**: `specs/011-recovery-errlog` | **Date**: 2026-11-30

ディスクの形式は設計書の TBL-002（目録・ロック）、TBL-003（退避内容）、TBL-004（エラーログ）のとおりで、この単位は変えない。ここでは実装の型と状態遷移を決める。
番号の R-xx は [research.md](research.md)、A-xxx は [assumptions.md](assumptions.md)。

## 1. platform（`crates/platform`）の追加

### 1.1 `FsOps` の追加（M-020 §5、M-028 §4.5〜4.7。すべて既定の実装を持ち、既存の実装者を壊さない）

| メソッド | 既定 | 用途 |
| -- | -- | -- |
| `create_dir(p)` | `Err(Io)` | 単位 #9 が先に入っていればそれを使う（同じ契約：009 contracts §1） |
| `delete_file(p)`／`remove_dir(p)` | `Err(Io)` | 退避内容・空のフォルダの削除 |
| `delete_permanent(p)` | `Err(Io)` | 単位 #9 が先に入っていればそれを使う。無ければこの単位で同じ契約で足す（空でない他のフォルダの後始末） |
| `write_atomic_stream(p, parts: &mut dyn Iterator<Item = &[u8]>) -> Result<(), PlatformError>` | 連結して `write_atomic(p, &all, None)`。Win32・`FakeFs` は上書きする | 退避内容・目録（R-07）。部分を配列に集めずに渡すため（実装：deviations.md #25） |
| `write_atomic_parts(p, parts: &[&[u8]]) -> Result<(), PlatformError>`（提供メソッド） | `write_atomic_stream(p, &mut parts.iter().copied())` を呼ぶだけ | 退避内容・目録（R-07）。目録など小さい配列用（実装：deviations.md #25） |
| `append_locked(p, rotate: &dyn Fn(u64) -> bool, rotated: &Path, line: &[u8], mutex: &str, wait_ms: u32) -> Result<(), PlatformError>` | `Err(Io)` | エラーログ（R-14）。Win32 は書き込みが `PATH_NOT_FOUND` のとき、親の 1 つ上（データ領域の `UltraLightIDE\`）と親（`logs\`）の 2 段まで作って 1 回だけやり直す（`LOCALAPPDATA` は作らない）。回転の `MoveFileExW` が失敗したらそのエラーを返して書かない（実装：deviations.md #7・19） |
| `create_lock(p, content: &[u8]) -> Result<LockHandle, PlatformError>` | `Err(Io)` | 自分のロック（`CREATE_NEW`・共有なし）。内容の書き込みに失敗したらファイルを消す（実装：deviations.md #7） |
| `try_claim_lock(p) -> Result<LockClaim, PlatformError>` | `Err(Io)` | 他のフォルダのロック。`LockClaim::{Claimed(LockHandle), InUse, Missing}` |

- `LockHandle`：`pub struct LockHandle(Box<dyn Send + Sync>)`。drop でハンドルを閉じる（Win32 は `CloseHandle`、フェイクは登録の解除）。
- Win32 の `append_locked`・`create_lock`・`try_claim_lock` は新規の `fs/lock.rs`。`build.rs` で platform-win32 のテスト exe も shell32 を遅延ロードする（PW14 のため）（実装：deviations.md #7）。
- `try_claim_lock` は M-028 §4.7 と違い、ロックが無いとき **作らずに** `Missing` を返す。作るかどうかは core（目録の有無）が決める（R-09）。作るときは `create_lock` を呼ぶ。
- `FakeFs`：既存の `locked` フラグ（開いているロック）で共有なしの振る舞いを再現する（`locks: HashSet` は持たない）。`FakeFs.state` を `Arc<Mutex<>>` にした（実装：deviations.md #2）。`deny_write(dir)`・`fail_next(op, kind)` で失敗を注入。`appended()` で書いた行を返す。`append_locked` は `rotate` が真なら `rotated` へ名前を変えてから追記。

### 1.2 `Paths::data_dir() -> Option<PathBuf>`（既定 `None`）

`Win32Paths`：`LOCALAPPDATA`（絶対パス）→ 無ければ `SHGetKnownFolderPath(FOLDERID_LocalAppData)`、＋`\UltraLightIDE`。`OnceLock` で 1 回だけ解決。作成しない（R-05）。

### 1.3 `clock` モジュール（R-17）

```rust
pub struct DateParts { pub year: u16, pub month: u8, pub day: u8, pub hour: u8, pub minute: u8, pub second: u8 }
pub trait Clock: Send + Sync {
    fn now_unix_ms(&self) -> u64;
    fn local_parts(&self, unix_ms: u64) -> DateParts;   // UtcClock は UTC のまま
}
pub struct UtcClock;                                     // std の SystemTime と暦の計算だけ
pub fn utc_parts(unix_ms: u64) -> DateParts;            // 1970〜9999 年
pub fn iso8601_utc(unix_ms: u64) -> String;             // "2026-11-27T01:30:12.004Z"
pub fn parse_iso8601_utc(s: &str) -> Option<u64>;
pub fn iso8601_utc_100ns(filetime: u64) -> String;      // FILETIME(100 ns) → "2026-11-27T01:30:12.0040000Z"（7 桁。目録の往復用）（実装：deviations.md #2）
pub fn parse_iso8601_utc_100ns(s: &str) -> Option<u64>; // 3 桁・7 桁の両方を読み FILETIME へ（実装：deviations.md #2）
```

### 1.4 `ui.rs` の追加

- `Handler::session_ending(&mut self, win: &dyn Window)`（既定は何もしない。M-021）。
- `Handler::probe_recovery(&self) -> Option<RecoveryProbe>`、`Handler::probe_errlog(&self) -> Option<ErrlogProbe>`（既定 `None`）。
- `Handler::perf_fault(&mut self, win: &dyn Window, kind: u32)`（既定は何もしない。`WM_APP + 0x54`、`ULIDE_PERF_READY` のときだけ win32 が呼ぶ）。

```rust
pub struct RecoveryProbe {
    pub enabled: bool,        // 退避が使える（W-101 でない）
    pub dir: bool,            // 自分のフォルダを作った
    pub entries: u32,         // 目録のエントリ数（UI 側の写し）
    pub armed: bool,          // TIMER_SNAPSHOT が動いている
    pub timer_fires: u64,     // TIMER_SNAPSHOT の発火の累計
    pub writes: u64,          // 退避の書き込みの成功の累計（タブ単位）
    pub removes: u64,         // エントリの削除の累計
    pub failures: u64,        // 退避の失敗の累計
    pub pending: u32,         // 退避が必要なタブの数（変わったか＝true）
    pub in_flight: u32,       // 書き込み中のタブの数
    pub ui_us_last: u32,      // 直前の発火の UI 側の処理時間（µs）
    pub worker_ms_last: f32,  // 直前の SnapshotBatch のワーカーの時間
    pub key_to_done_ms_last: f32, // 最後の編集の受信 → 結果の受信（A-017）
    pub candidates: u32,      // 復元確認の残り
    pub scan_done: bool,      // 起動時の確認（R-04）を終えた
}
pub struct ErrlogProbe { pub thread: bool, pub records: u64, pub written: u64, pub dropped: u64, pub suppressed: u64, pub record_us_max: u32, pub record_us_p95: u32, pub write_ms_max: f32, pub write_ms_last: f32 }
```

パス・内容は持たない（FR-035）。`probe_recovery`・`probe_errlog` の JSON は `Some` のときだけ出力する（契約どおり）（実装：deviations.md #13）。`AppHandler` は `probe_errlog` も実装する（抜けていたのを E209 で修正）（実装：deviations.md #17）。

## 2. core（`crates/core`）の追加

### 2.1 `recovery::schedule`（UI 側の純粋な状態機械：R-01、R-10、R-12）

```rust
pub const SNAPSHOT_DELAY: Duration = Duration::from_secs(5);
pub const SNAPSHOT_MAX_WAIT: Option<Duration> = Some(Duration::from_secs(5)); // A-001（PO 判断 2026-11-30：最初の未退避の編集から 5 秒）
pub const TIMER_SLACK: Duration = Duration::from_millis(16);
pub const RETRY_STEPS: [u64; 5] = [5, 10, 20, 40, 60];       // 秒（A-006）
pub const MAX_ENTRIES: usize = 1000;

pub struct TabSnap {
    last_edit: Instant,
    first_unsaved_edit: Option<Instant>,   // SNAPSHOT_MAX_WAIT 用（前回の退避の開始以降の最初の編集）
    changed: bool,              // 前回の退避以降に変わったか（dirty_since_snapshot）
    in_flight: Option<u64>,     // 書き込み中の revision
    has_entry: bool,            // 目録にエントリがある（書き込み中の初回を含む）
    fail: u8,                   // 連続の失敗回数（0＝成功中）
    retry_at: Option<Instant>,
    over_limit: bool,           // W-102 の対象
}
pub struct Schedule { tabs: TabMap, armed_until: Option<Instant>, entries: usize, dir_state: DirState }
pub enum DirState { NotYet, Ready, Failed { fail: u8, retry_at: Instant } }

pub enum Arm { Keep, Set(u32 /*ms*/), Kill }

pub struct TabView { pub id: u32, pub dirty: bool, pub revision: u64 }  // controller が Tab から作る
pub struct Due { pub write: Vec<u32>, pub remove: Vec<u32>, pub arm: Arm }

impl Schedule {
    pub fn on_edit(&mut self, tab: u32, now: Instant) -> Arm;               // armed_until が None なら Set(5000)。張られたタイマーが新しい期限より遅いとき（失敗後）は Set(期限-now)（実装：deviations.md #5）
    pub fn on_timer(&mut self, now: Instant, tabs: &[TabView]) -> Due;      // 期限の判定・書くか消すか・張り直し
    pub fn on_written(&mut self, tab: u32, rev: u64, cur_rev: Option<u64>, now: Instant) -> Arm;
    pub fn on_failed(&mut self, tab: u32, now: Instant) -> Arm;            // 再試行の時刻（RETRY_STEPS）
    pub fn on_dir_failed(&mut self, now: Instant) -> Arm;
    pub fn forget(&mut self, tab: u32) -> bool;                             // 戻り値：エントリの削除が要るか
    pub fn pending_now(&self, tabs: &[TabView]) -> Vec<u32>;                // 終了・シャットダウン用：changed かつ dirty
    pub fn set_entries(&mut self, n: usize);
    pub fn with_max_wait(max_wait: Option<Duration>) -> Schedule;           // new() は SNAPSHOT_MAX_WAIT。A-001 の切り替えの検証用（実装：deviations.md #5）
    pub fn on_submitted(&mut self, tab: u32, rev: u64, now: Instant);        // 復元したタブの退避をタイマーを介さず出したとき、書き込み中・エントリありとして記録（実装：deviations.md #14）
    pub fn any_over_limit(&self) -> bool;                                   // W-102 の対象のタブがあるか（実装：deviations.md #5）
    pub fn dir_state(&self) -> DirState;（実装：deviations.md #5）
}
```

**タブごとの遷移**（`changed`／`in_flight`／`has_entry`）：

| 現在 | 事象 | 次 | 出力 |
| -- | -- | -- | -- |
| 任意 | `on_edit` | `changed=true`、`last_edit=now` | タイマー未設定なら `Set(5000)` |
| `changed`、期限到来、`dirty`、`in_flight=None`、上限内 | `on_timer` | `in_flight=Some(rev)`、`has_entry=true` | `write` に入れる |
| `changed`、期限到来、`!dirty` | `on_timer` | `changed=false`、`has_entry=false` | `has_entry` だったなら `remove` に入れる（A-004） |
| `changed`、期限到来、`in_flight=Some` | `on_timer` | そのまま | 書き込みの完了後に判定（張り直し） |
| `changed`、期限前 | `on_timer` | そのまま | 最も早い期限で `Set(残り)` |
| `in_flight=Some(r)` | `on_written(r, cur)` | `in_flight=None`、`fail=0`、`cur==r` なら `changed=false` | `changed` が残れば期限で `Set` |
| `in_flight=Some(r)` | `on_failed` | `in_flight=None`、`fail+=1`、`retry_at=now+RETRY_STEPS[min(fail-1,4)]` | `Set(retry_at-now)` |
| `fail>0` | `on_edit` | `retry_at=None`（通常の 5 秒に戻る） | 同上 |
| 任意 | `forget` | 削除 | `has_entry` なら true（削除のジョブ） |
| 目録が `MAX_ENTRIES`、`has_entry=false` | `on_timer` | `over_limit=true` | 書かない（W-102） |

- `TabView` に無いタブ（閉じた）は `on_timer` で `forget` と同じ扱い。期限：`max(last_edit, retry_at) + SNAPSHOT_DELAY`（`retry_at` があるときは `retry_at`）。`SNAPSHOT_MAX_WAIT=Some(w)` のときは `min(期限, first_unsaved_edit + w)`。
- `on_written`・`on_failed` は常に最早の期限から `Set`／`Kill` を再計算する。`DirState::Failed` 中の編集は `NotYet` に戻す（通常の 5 秒に戻る）（実装：deviations.md #5）。
- テスト：contracts/core-recovery-errlog.md §1（SC01〜SC30）。

### 2.2 `recovery::manifest`（R-08）

```rust
pub struct Manifest { pub instance_id: String, pub app_version: String, pub written_at_ms: u64, pub entries: Vec<SnapshotEntry> }
pub struct SnapshotEntry {
    pub tab_id: u32, pub byte_len: u64, pub fnv1a64: u64,
    pub original_path: Option<String>, pub display_name: String,
    pub bom: bool, pub lf_count: u64, pub crlf_count: u64,
    pub new_eol: Option<Eol>,                       // 追加のキー（A-019）
    pub new_file: bool, pub read_only: bool,
    pub disk_mtime: Option<u64> /* FILETIME 100 ns（`Baseline.mtime` と同じ値）*/, pub disk_size: Option<u64>,  // （実装：deviations.md #3）
    pub saved_at_ms: u64,
}
pub fn write_manifest(m: &Manifest) -> String;                         // TBL-002 §2.4 の形
pub enum ParseError { TooLarge, Syntax { line: u32 }, MissingRoot(&'static str), IdMismatch }
pub fn parse_manifest(bytes: &[u8], folder_id: &str) -> Result<(Manifest, u32 /*invalid entries*/), ParseError>;
pub const MANIFEST_LIMIT: usize = 1 << 20;
```

- `disk_mtime` は TBL-002 の ISO 8601 の文字列。メモリでは `SnapshotEntry.disk_mtime` が FILETIME（100 ns）の `Option<u64>` のまま（`disk_mtime_ms` は持たない）で、文字列との変換は `clock::iso8601_utc_100ns`／`parse_iso8601_utc_100ns`（実装：deviations.md #2・3）。往復で同じ値になるよう、ISO 8601 は 100 ns の端数を落とさない拡張（`.0040000Z` の 7 桁）で書き、読むときは 3 桁・7 桁の両方を受け付ける（基準値の比較が一致するため。TBL-002 の「ISO 8601 UTC」の範囲内）。
- 読み込みの規則：ルートの必須は `instance_id` のみ（`app_version`・`written_at` は省略時 `""`・0）。`file` キーが `tab-<id>.bin` と違うエントリは無効（追加の安全策）。未知の表は読み飛ばす。`MAX_ENTRIES`（1,000）は manifest にも定義する（実装：deviations.md #3）。
- 文字列のエスケープ：`\\`・`\"`・`\uXXXX`（制御文字）。読み込みは加えて `\n`・`\t`・`\r`。`original_path` は UTF-8 でないパス（`to_str` が `None`）は退避しない（`original_path` を省略し、表示名だけ。D-01 のパス不明と同じ）。

### 2.3 `recovery::store`（ワーカー側：R-02、R-03、R-09〜R-11、R-13）

```rust
pub struct Store {
    fs: Arc<dyn FsOps>, data_dir: Option<PathBuf>, app_version: &'static str,
    me: Option<Own>,                 // 自分のフォルダ（最初の退避で作る）
    manifest: Vec<SnapshotEntry>,    // 目録の正本
    claimed: Vec<Claimed>,           // 走査で確保した他のフォルダ
    written_rev: Vec<(u32, u64)>,    // タブごとの書けた最新の revision。これより古い項目は書かない（実装：deviations.md #29）
}
struct Own { id: String, dir: PathBuf, lock: LockHandle }
pub struct Claimed { id: String, dir: PathBuf, lock: Option<LockHandle>, app_version: String, written_at_ms: u64, entries: Vec<SnapshotEntry>, left: usize, unparsed: u32 }  // id・app_version・written_at_ms・unparsed を追加（実装：deviations.md #8）

pub struct SnapItem { pub tab_id: u32, pub rev: u64, pub snapshot: BufferSnapshot, pub meta: EntryMeta }
pub struct EntryMeta { pub original_path: Option<String>, pub display_name: String, pub lf_count: u64, pub crlf_count: u64, pub new_eol: Eol, pub new_file: bool, pub read_only: bool, pub baseline: Option<Baseline> }
pub enum SnapOutcome { Written { tab_id: u32, rev: u64 }, Failed { tab_id: u32, err: PlatformError } }
pub enum BatchResult { Done(Vec<SnapOutcome>, usize /*entries*/), DirFailed(PlatformError) }

pub struct Candidate { pub folder: usize, pub entry: SnapshotEntry }
pub struct ScanResult { pub candidates: Vec<Candidate>, pub invalid: u32, pub invalid_dir: Option<PathBuf> }
pub struct Restored { pub text: String, pub entry: SnapshotEntry }

impl Store {
    pub fn new(fs: Arc<dyn FsOps>, data_dir: Option<PathBuf>, app_version: &'static str) -> Store;
    pub fn snapshot_batch(&mut self, items: impl AsRef<[SnapItem]>, now_ms: u64) -> BatchResult;  // 内容 → 目録（1 回）。`Vec`・スライスのどちらでも渡せる（ワーカーは複製せず参照で渡す）（実装：deviations.md #16）
    pub fn remove(&mut self, tabs: &[u32]) -> usize;           // 目録 → 内容。戻り値は失敗の数（NotFound は数えない）。失敗は WARN の記録だけ。目録の書き込みに失敗したら内容の削除は飛ばす（実装：deviations.md #6）
    pub fn instance_id(&self) -> Option<&str>;                  // 追加（実装：deviations.md #6）
    pub fn entry_count(&self) -> usize;                         // 追加（同上）
    pub fn finish(&mut self, keep: bool);                       // keep=false：ロックを閉じフォルダ・空の recovery\ を削除
    pub fn scan(&mut self) -> ScanResult;                       // §2.3.1
    pub fn read_entry(&mut self, c: &Candidate) -> Result<Restored, RestoreError>;   // 大きさ・ハッシュ・UTF-8
    pub fn discard(&mut self, c: &Candidate) -> Result<(), PlatformError>;          // 目録 → 内容
    pub fn release(&mut self);                                   // 空になったフォルダを削除、ロックを閉じる
}
pub enum RestoreError { Invalid, Io(PlatformError) }   // Invalid → W-103。`read_entry` は NotFound・TooLarge も Invalid、それ以外の IO を Io（実装：deviations.md #8）
```

- 退避のバイト列：`snapshot.chunks()`（BOM なし）を部分の列（配列に集めず、イテレータ）として `write_atomic_stream(tab-<id>.bin)` に渡し、ハッシュと長さは書きながら `fnv1a_update` で同じ順に計算する（`inspect`。実装：deviations.md #25）。目録は `write_manifest` を `write_atomic_parts(manifest.toml, &[bytes])`。
- 1 つの `SnapItem` の失敗は他のタブを止めない。目録は成功したタブだけ更新して 1 回書く。目録の書き込みの失敗は、その回に書いたタブすべての `Failed`（内容は残るが目録が古いまま：次回の成功で揃う）。
- `instance_id` は R-06、ロックの内容は `pid=<PID> started=<ISO8601>`。
- 書き込みが `NotFound` ならフォルダの消失とみて 1 回だけ作り直す（実装：deviations.md #6）。
- `release` は `entries` が空・`left=0`・`unparsed=0` のときだけフォルダを消す。有効 0・無効ありのフォルダは確保を解いて残す。目録の読み込みの NotFound 以外の失敗は壊れた目録として数える（実装：deviations.md #8）。

#### 2.3.1 走査の結果の状態

| フォルダの状態 | 判定 | 処理 |
| -- | -- | -- |
| 名前が自分の `instance_id` | 対象外 | — |
| `try_claim_lock` → `InUse` | 実行中（AC-011） | 触らない |
| `Claimed`、目録なし | 空 | ロックを閉じて `delete_permanent` |
| `Missing`、目録なし | 作成途中か空 | `delete_permanent`（失敗は無視：R-03） |
| `Missing`、目録あり | 異常終了 | `create_lock` で確保（`AlreadyExists` なら他が確保：対象外） |
| `Claimed`、目録が壊れている | 無効 | 確保を解き、`invalid += 1`（エントリ数が分からないので 1）、`invalid_dir` を記録。消さない |
| `Claimed`、目録が正しい | 異常終了 | 各エントリの `.bin` の存在・大きさ。合わないものは `invalid` に数える。有効 0・無効 0 ならフォルダを削除 |

### 2.4 `errlog`（R-14、TBL-004）

```rust
pub enum Level { Error, Warn }
pub enum Detail { Text(&'static str), Kv(&'static str, u64), Keys(Vec<&'static str>) }   // Keys は `keys=a,b`、detail は 256 バイトで切る（実装：deviations.md #4）
pub struct Frame { pub module: String, pub offset: u64 }     // モジュール名は OS が返すファイル名だけ
pub struct Record {
    pub level: Level, pub module: &'static str, pub event: &'static str,
    pub kind: Option<ErrorKind>, pub code: Option<u32>, pub path: Option<PathBuf>,
    pub detail: Option<Detail>, pub frames: Vec<Frame>, pub at_ms: u64,
}
pub const GEN_LIMIT: u64 = 500_000;
pub const RECORD_LIMIT: usize = 2_048;
pub const PATH_LIMIT: usize = 1_024;
pub const DEDUP_WINDOW: Duration = Duration::from_secs(60);
pub const DEDUP_CAP: usize = 256;
pub const MUTEX_NAME: &str = "Local\\UltraLightIDE.ErrorLog";

pub fn format_record(r: &Record) -> Vec<u8>;                 // 1 行（＋後続のフレーム行）、LF、2,048 で切り詰め
pub struct Dedup { /* (module, event, kind, path) → Instant、256 件の環 */ }
impl Dedup { pub fn admit(&mut self, r: &Record, now: Instant) -> bool; }

pub struct ErrLog { inner: Arc<Inner>, chan: Mutex<Chan>, dedup: Mutex<Dedup> }
struct Inner { fs: Arc<dyn FsOps>, dir: Box<dyn Fn() -> Option<PathBuf> + Send + Sync>, stats: Stats, queue: Mutex<Queue> }
struct Queue { items: VecDeque<Record>, closed: bool }
enum Chan { NotStarted, Running(std::thread::Thread), Failed }
impl ErrLog {
    pub fn new(fs: Arc<dyn FsOps>, dir: impl Fn() -> Option<PathBuf> + Send + Sync + 'static) -> ErrLog;   // スレッドを作らない
    pub fn record(&self, r: Record);                          // 重複抑止 → 送信（最初の 1 件でスレッド）
    pub fn write_sync(&self, r: Record);                      // パニックフック（UI）用。重複抑止を通さない（パニックは必ず記録）（実装：deviations.md #4）
    pub fn flush(&self, timeout: Duration);
    pub fn stats(&self) -> ErrlogProbe;
}
```

- 実装では `tx: Mutex<Option<Sender<Record>>>`（`mpsc` のチャネル）を持たず、スレッドと共有する `Inner` の中の `Mutex<VecDeque<Record>>` の待ち行列と `std::thread::park`／`unpark` で受け渡す。`ErrLog` の `Drop` が `closed` を立ててスレッドを起こし、スレッドは残りを書いてから終わる（実装：deviations.md #27）。
- `Record::new(level, module, event, at_ms) -> Record` を追加。ログのスレッドがパニックした後の `record` は `dropped` に数える（実装：deviations.md #4）。
- `Record` は `Display`／`Debug` で内容を出さない型だけを持つ（`String` を持つのは `Frame.module` と `path` だけで、どちらも OS・利用者のパスであり内容ではない）。
- 1 行の形：`<ts> <LEVEL> [<module>] <event>[ kind=<Kind>][ code=0x%08X][ path="<esc>"][ detail="<text>"][ truncated=1]\n`、フレームは `  #<n> <module>+0x<hex>\n`。`kind` は `ErrorKind` の名前（TBL-004 §2.1）。

## 3. app（`crates/app`）の追加

### 3.1 `recovery_flow.rs`：`RecoveryFlow`

```rust
pub struct RecoveryFlow {
    schedule: Schedule,
    store: Arc<Mutex<Store>>,          // ジョブに Arc を入れる
    armed: bool,
    notice: Option<&'static str>,      // 自分が出した W-10x
    candidates: VecDeque<Candidate>, restore_total: u32, restore_index: u32,
    restoring: Option<RestoreStep>,    // ReadEntry 待ち／自分の側への退避待ち
    last_restored: Option<TabId>,
    probe: RecoveryProbe,
}
```

- `controller` から：`on_edited(tab, now, win)`、`on_timer(win, tabs, now, now_ms) -> Vec<Out>`、`on_note(RecoveryNote, now, tabs, win, clock) -> Vec<Out>`、`on_saved(tab, tabs) -> Vec<Out>`、`on_tab_closed(tab) -> Vec<Out>`、`after_first_paint() -> Vec<Out>`（`win` を取らない）、`dialog_done(tag 15, result)`、`before_close(tabs, …)`（1 回だけ）、`session_ending(tabs)`（実装：deviations.md #12・14・15）。
- `RecoveryFlow` は作業を `Out` の値で返し、controller の `apply_recovery` が実行する（タブ・ダイアログ・通知・ログは controller の持ち物）（実装：deviations.md #14・15）：

```rust
pub(crate) enum Out { Job(Job) /* Lane::Io へ */, Dialog(TaskSpec), Notice(Notice), ClearNotice(&'static str) /* 自分が出した W-10x を表示中なら消す */, Log(Record), TabAdded, Activate(TabId), CloseTab(TabId) /* 起動時の無題-1 */ }
```

- `store` は `Option<Arc<Mutex<Store>>>`：最初のジョブで遅延生成する（作るだけでファイルシステムには触れない）（実装：deviations.md #12）。W-104 は失敗中のタブが無くなったときだけ、W-102 は上限超過のタブが残る間は消さない。復元の退避の失敗も共通の `apply_result` で通知する（フォルダの失敗なら W-101）（実装：deviations.md #15）。

### 3.2 `workers.rs` の追加

```rust
pub enum RecoveryJob {
    SnapshotBatch { items: Vec<SnapItem>, now_ms: u64 },
    Remove { tabs: Vec<u32> },
    Finish { keep: bool },
    Scan,
    ReadEntry { idx: usize, cand: Candidate },   // ワーカー側に候補の一覧を持たず、候補を運ぶ（実装：deviations.md #10）
    Discard { idx: usize, cand: Candidate },
    Release,
    PerfPanic,                          // WM_APP + 0x54 wParam 2（試験のみ）
}
Job::Recovery { store: Arc<Mutex<Store>>, job: RecoveryJob }      // 必ず Lane::Io
pub enum RecoveryNote { Batch { result: BatchResult, worker_ms: f32 }, Removed(usize /*失敗の数*/), Found(ScanResult), EntryRead { idx: usize, result: Result<Restored, RestoreError> }, Discarded { idx: usize, ok: bool }, Released, Panicked /* PerfPanic のパニック → controller が E-901 */ }   // （実装：deviations.md #6・18）
Notify::Recovery(RecoveryNote)
```

- パニックは既存の `catch_unwind` で `internal_result` に `Recovery` の失敗の形（`Batch` は全タブ `Failed{Internal}`（このときの `entries` は 0）、`EntryRead` は `Io(Internal)`、`PerfPanic` は `Panicked`）を足す。`Finish` は通知なし（実装：deviations.md #10・18）。`Panicked` は controller が他のジョブのパニックと同じく E-901 を出す（`PerfPanic` は何も返さないとした当初の方針を撤回）（実装：deviations.md #18）。
- `SnapshotBatch` はワーカーが `items` を複製せず参照で `snapshot_batch` へ渡す（パニック時のタブ ID は `items` から取る。`BufferSnapshot` の複製は O(1) だが、clone 自体を撤回）（実装：deviations.md #10・16）。controller・`file_flow` の `Notify` の網羅に `Recovery` を足す（実装：deviations.md #10）。
- `Store` の `Mutex` が毒されていたら `into_inner` で続ける。

### 3.3 `diag.rs`：エラーログとパニックフック

- `pub fn errlog() -> &'static ErrLog`（`OnceLock`。`Win32Fs` と `Win32Paths::data_dir` の `logs` を使う。作るのは最初の利用時）。
- `pub fn install_panic_hook()`（`main` の最初）。UI スレッドの判定は `std::thread::current().name()` が `Some("main")`。フックは記録の後に前のフックを呼ぶ（既定の stderr 表示。windows サブシステムのため出力先なし）。テストは `#[path]` で `diag.rs` を取り込む（実装：deviations.md #13）。
- 記録の呼び出し元（A-010）：`file_flow`／`controller` の保存の失敗（`Notify::Saved` の `Err`、`Internal` 以外）、読み込みの失敗（`PermissionDenied`・`Locked`・`Io`）、`RecoveryFlow` の失敗、クリップボードの確保の失敗（単位 #5 の `Internal`。`clip_set` に集約して `alloc_failed`）、ツリー操作の失敗（`treeops` の `op_failed`：種類とコードのみ、パスなし）、監視のあふれ（`watch_overflow`）（実装：deviations.md #15）。`file_flow` の `with_path` はエラーのパスを常に操作の対象（保存先・開くファイル）にする（原子的な保存の一時ファイルのパスを残さない。残ると重複抑止が効かず、利用者の知らない名前がログに出る）（実装：deviations.md #22）。
- 正常終了：`close()` の最後に `errlog().flush(200 ms)`（スレッドがあるときだけ）。

### 3.4 タブの属性の取り出し（`EntryMeta` の作り方）

| 項目 | 取り出し元 |
| -- | -- |
| `original_path` | `tab.path`（UTF-8 にできなければ `None`） |
| `display_name` | `tab.display().name` |
| `lf_count`／`crlf_count` | `Buffer::eol_summary()`（現在の内容の集計。編集で増減する値で、退避内容と一致する） |
| `new_eol`（追加のキー） | `Buffer::new_eol()`（開いたときに BRL-002 で決めた新しい改行。編集では変わらない） |
| `new_file` | `tab.path.is_none()` |
| `read_only` | `tab.editor.read_only` |
| `baseline` | `tab.baseline` |

- 現在の `Buffer` は開いたときの集計を保持しない（`lf_count`／`crlf_count` は編集で増減する）。開いたときの集計から BRL-002 で決めた結果は `new_eol` に残っているので、目録に `new_eol = "lf"|"crlf"` を足して保存する（TBL-002 への追加。未知のキーは読み飛ばす規則なので古い読み手とも両立：A-019）。
- タブの復元（core）：`Tabs::open_restored(path: Option<PathBuf>, buffer, read_only, baseline, missing: bool, paths)`。`missing` は呼び出し側が渡す（core は OS を見ない）。表示名「{名前}（復元）」は `open_restored` の中で作り、`Tab.display_override` に持つ（名前を付けて保存で消える）。起動時の「無題-1」は置き換えない（呼び出し側が全件の後に閉じる）（実装：deviations.md #9）。復元時にディスクを見ないので `missing` は常に `false`（A-015。消えた元のファイルは既存の監視が後で拾う）（実装：deviations.md #14）。
- 復元：`Buffer::from_restored(text, bom, new_eol)`（改行は `text` から数え直す。`new_eol` は目録の値、無ければ `lf_count`／`crlf_count` と設定の改行から BRL-002 の規則）を足す。

## 4. ui（`crates/ui`）の追加

- `messages.rs`：`NOTICE_W101`〜`NOTICE_W104`（ID）、`w101()`、`w102()`、`w103(n, dir)`、`w104(cause)`、`c003_task(path_or_name, local_time, i, n) -> TaskSpec`（主文・補足・情報アイコン・ボタン 121「復元する(R)」既定／122「破棄する(D)」・Esc は取り消し）、`restored_name(display) -> "{display}（復元）"`、`BTN_RESTORE = 121`、`BTN_DISCARD_RESTORE = 122`。パスは共通 §3.13 の制御文字のエスケープを通す（既存の関数）。
- 新しいタイマーは app の `TIMER_SNAPSHOT: TimerId = 4`（`ui/overlays.rs` の衝突のテストに 4 を足す）。

## 5. 状態遷移：復元確認（SCR-007）

```text
Idle ──first paint── Probe(stat recovery\) ──無い──> Done
                         │あり
                         v
                     Scanning(Io) ──Found 0 件──> Done（W-103 があれば表示）
                         │1 件以上
                         v
          ┌──────> Asking(i/n)  ──Esc/×──> Releasing ──> Done
          │            │復元する                │破棄する
          │            v                       v
          │        Reading(Io) ──Invalid──> W-103 ──┐
          │            │Ok                          │
          │            v                            │
          │   タブを作る → SnapshotBatch(自分) ─────┤（完了で Discard(元)／失敗で W-104 を出し元を残す）
          │            │                            │
          └────────────┴──── Discarding(Io) <───────┘（次があれば Asking、無ければ Releasing）
```

`ReadEntry`・`Discard` は候補（`Candidate`）を運ぶ（実装：deviations.md #10）。`ReadEntry` の失敗の W-103 の場所は `<data>\recovery`（実装：deviations.md #14）。`SnapshotBatch(自分)` の結果の記録は `Schedule::on_submitted`（実装：deviations.md #14）。
