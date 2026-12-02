# M-015 errlog

← FNC-008、SCR-018、IF-009、TBL-004、FR-009、BRL-008、ADR-017、03 §6.4、§10.1 ／ → [M-028 win32_fs](M-028_win32_fs.md)、[M-003 workers](M-003_workers.md)、[M-001 app_main](M-001_app_main.md)

## 1. 概要
エラー・警告・パニックを TBL-004 の書式でエラーログに追記する。UI スレッドは記録をチャネル（実装は待ち行列：下記 §4.2 の注記、deviations.md #27）に送るだけで、ディスク I/O はログ専用スレッドが行う（00_Module_Common §1.5、§1.6）。ファイルの内容・編集内容・検索語・ターミナルの入出力・操作履歴は書かない（FR-009）。

## 2. パッケージ/配置
- **Package**: `ulide-core`
- **File**: `crates/core/src/errlog.rs`

## 3. 依存関係
- `platform::FsOps`：追記・サイズ取得・名前変更・削除（IF-009 §3.6）
- `platform::FsOps::append_locked`（M-020、実装 M-028）：名前付きミューテックス `Local\UltraLightIDE.ErrorLog` の取得・世代の切り替え・追記を 1 回で行う（§4.3 の手順 2〜5 は M-028 の実装が行い、本モジュールは整形済みの記録と切り替え条件を渡す）
- `platform::Clock`（M-020）：UTC 時刻

## 4. 公開メソッド/関数定義
### 4.1 `ErrLog::start(fs, data_dir) -> ErrLog`
ハンドル（`Sender<Record>`）だけを作る。ログ専用スレッドは最初の記録時に起動する（仮置き M-03 と同じ方針）。

### 4.2 `ErrLog::record(rec: Record)`
#### 概要
任意のスレッドから呼べる。ブロックしない。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| rec | `Record` | 〇 | level、module、event、kind、code、path、detail |
#### 処理フロー
1. 呼び出し側で `detail` は固定文言・数値だけを入れる（型 `Detail` を `&'static str` と数値の組に限定し、任意文字列を入れられないようにする）（仮置き M-30: FR-009 の禁止事項をコンパイル時に守る）。
2. 重複抑止：同じ `module`・`event`・`kind`・`path` を 1 分以内に記録済みなら捨てる（TBL-004 §4）。判定表はプロセス内に 256 件まで（古い順に忘れる）。
3. チャネルに送る（実装は `Mutex<VecDeque<Record>>` に足して `unpark`：deviations.md #27）。ログ専用スレッドが未起動なら起動する。

- 単位 #11 の注記（specs/011-recovery-errlog、R-14、A-010、A-024）：`ErrLog::new(fs, dir_fn)` はチャネル（実装では待ち行列。下の「実装での変更」を参照）を作るだけで、ログ専用スレッド `ulide-errlog`（スタック 64 KiB）は最初の `record` で作り、プロセスの終わりまで眠らせておく（エラーが一度も起きなければスレッドもファイルも作らない）。アプリ全体で 1 つ（`crates/app/src/diag.rs` の `OnceLock`）。手順 2 の重複抑止（`Dedup`）は `record` だけが通り、記録の依頼は UI スレッドで 50 µs 以内を目標にする（spec SC-013）。この単位で記録する事象は次のとおり（03 §10.1 の ERROR／WARN のうち、単位 #1〜#11 に存在するもの）：

  | module | event | level | 備考 |
  | -- | -- | -- | -- |
  | `fileio` | `save_failed` | ERROR | 保存の失敗。`Internal`（パニック）は `panic` 側に記録するのでここには入れない |
  | `fileio` | `load_failed` | WARN | 読み取りの失敗のうち `PermissionDenied`・`Locked`・`Io`（EX-015）。UTF-8 でない・大きすぎる・NUL は記録しない |
  | `recovery` | `snapshot_failed` | ERROR | `path` はそのタブの元のパス（新規タブは無し） |
  | `recovery` | `dir_failed` | ERROR | 退避フォルダ・ロックを作れない（W-101） |
  | `recovery` | `invalid_entry` | WARN | 目録・退避内容の検証の失敗（W-103） |
  | `recovery` | `restore_failed` | ERROR | 復元で読めなかった |
  | `clipboard` | `alloc_failed` | WARN | クリップボードのメモリ確保の失敗（単位 #5 の申し送り） |
  | `treeops` | `op_failed` | ERROR | ツリー操作の失敗（単位 #9）。`kind` とコードだけで **`path` は書かない**（利用者のファイル名を入れない） |
  | `watch` | `watch_overflow` | WARN | 監視のあふれ（単位 #10） |
  | `panic` | `ui_panic`／`worker_panic` | ERROR | §4.4 の注記 |

### 4.3 ログ専用スレッドの処理 `write_one(rec)`
1. 1 行に整形する：`<ts> <LEVEL> [<module>] <event> kind=… code=0x%08X path="…" detail="…"`。`path` は `"` と改行をエスケープし 1,024 バイトで切る（末尾 `…`）。バックトレースは後続行 `  #<n> <モジュール名>+0x<オフセット>`（64 フレームまで）。全体が 2,048 バイトを超えたら切り詰めて ` truncated=1`（TBL-004 §2）。
2. ミューテックスを最大 200 ms 待つ。取れなければ捨てる。
3. `error.log` のサイズ＋記録のサイズ > 500,000 バイトなら、`error.1.log` を削除して `error.log` を `error.1.log` に名前変更（BRL-008、TBL-004 §4）。
4. `logs\` が無ければ作り、`FILE_APPEND_DATA` で開いて 1 回の `WriteFile`、閉じる。
5. ミューテックスを解放。どの段階で失敗しても何もしない（ログの失敗をログ・通知しない）。

- 単位 #11 の注記（R-14、A-009）：手順 1 の整形は `format_record`（純関数）。`path` は `"`・LF・CR を `\"`・`\n`・`\r` にエスケープし、1,024 バイトで切る（超えたら末尾 `…`）。`detail` も同じエスケープで **256 バイトに切る**（TBL-004 §2）。`Detail::Keys` は `keys=a,b`（`Detail::Kv(k, v)` は `k=v`、`Text` はそのまま）。後続行のフレームのモジュール名は、行を増やせないように制御文字を `?` に置き換える。全体が 2,048 バイトを超えたら後ろのフレーム行から落とし、` truncated=1` を付ける。手順 2〜5 は `FsOps::append_locked`（M-028 §4.6）が行い、`rotate` の条件は「`size + len > 500_000`」（BRL-008。2 世代で合計 1,000,000 バイト以下）。`flush(200 ms)` は正常終了のときだけ呼び、チャネルに残った記録を書き切る。
- 単位 #11 の実装での変更（deviations.md #27、PO 判断 2026-12-03：SC-015 の exe の増加の上限 80 KB → 250 KB のための縮小）：上の「チャネル」は `std::sync::mpsc` ではなく、スレッドと共有する `Inner` の中の **`Mutex<VecDeque<Record>>` の待ち行列と `std::thread::park`／`unpark`** で実装した（待機中は `park` で眠り CPU 0、`record` は足して `unpark` するだけで UI をブロックしない）。ログ専用スレッドは `ErrLog` が drop されると終わる（`Drop` が `closed` を立てて起こし、残りの記録を書いてから抜ける。プロセスの終わりまで眠らせる動きは、アプリ全体で 1 つの `ErrLog` が `OnceLock` に残るので変わらない）。記録の内容・重複抑止・書き込みの手順は変わらない。

### 4.4 `ErrLog::write_panic_sync(info, backtrace)`
パニックフック（M-001）から UI スレッドで同期に呼ぶ。4.3 と同じ手順を呼び出し元のスレッドで行う（チャネルも待ち行列も使わない）。`module=panic`、`event=ui_panic`／`worker_panic`、`kind=Internal`、`detail="thread=<スレッド名>"`。

- 単位 #11 の注記（R-15、A-009、A-026）：メソッド名は `ErrLog::write_sync(rec)`（引数は `info`・`backtrace` ではなく整形前の `Record`）。**重複抑止（`Dedup`）を通さず**、呼んだスレッドで 4.3 の手順を行う（パニックの記録を落とさない）。スレッド名は `main`・`ulide-worker-io`・`ulide-worker-scan`・`other` の**固定の名前だけ**（`detail="thread=main"` など）で、パニックの文言・場所（ファイル名・行）は書かない（文言には切り出した対象の文字列＝ファイルの内容が入りうる：FR-009）。スタックは `std::backtrace` ではなく platform-win32 の `capture_frames(skip, max=64)`（`RtlCaptureStackBackTrace`＋`GetModuleHandleExW`＋`GetModuleFileNameW` のファイル名だけ）で `Frame { module, offset }` の列にする（記号の解決のコードを引き込まず、strip した exe でも同じ形になる）。ワーカーのパニックは `record`（非同期）で `worker_panic` を書く。ログ専用スレッド自身のパニックはフックが何もしない（再帰の防止）。

### 4.5 `ErrLog::flush(timeout)`
正常終了時に、チャネル（実装は待ち行列：deviations.md #27）に残った記録を最大 200 ms 待って書き切る。

## 5. 内部構造
```rust
pub struct Record {
    pub level: Level,                 // Error / Warn
    pub module: &'static str,         // "fileio" 等（英小文字・_・: 1〜32 文字）
    pub event: &'static str,          // snake_case 1〜48 文字
    pub kind: Option<ErrorKind>,
    pub code: Option<u32>,
    pub path: Option<PathBuf>,
    pub detail: Option<Detail>,
    pub backtrace: Option<Vec<Frame>>,
}
pub enum Detail { Text(&'static str), Kv(&'static str, u64), Keys(Vec<&'static str>) }
pub struct ErrLog { tx: Sender<Record>, recent: Mutex<RecentTable>, started: AtomicBool }
const GEN_LIMIT: u64 = 500_000;
const RECORD_LIMIT: usize = 2_048;
```
- `Detail::Keys` は設定の不正なキー名（TBL-004 §2.2 の例）。キー名は TBL-001 の定義済みキー名（`&'static str`）に照合できたものだけを入れ、未知のキーは `unknown` として数だけを書く（仮置き M-31: 利用者が書いた任意の文字列をログに入れない）。

## 6. エラーハンドリング
- すべての失敗を握りつぶす（TBL-004 §4「書けない場合」）。
- ログ専用スレッドのパニックは `catch_unwind` で捕捉し、そのスレッドを終了する（以降の記録は捨てる。IDE は続行）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（§4.2：スレッドの作り方と記録する事象の表 A-010・A-024、§4.3：整形の規則（エスケープ・256 バイト・`keys=`）、§4.4：`write_sync` は重複抑止を通さない・スタックは `capture_frames`・文言を書かない A-009・A-026） | — |
| 1.2 | 2026-12-03 | 単位 #11 の実装に合わせて追記（§1・§4.2・§4.3・§4.4・§4.5：チャネルは `Mutex<VecDeque>` の待ち行列と `park`／`unpark`、スレッドは `ErrLog` の drop で終わる。exe の増加の上限の見直しに伴う縮小：deviations.md #27） | — |
