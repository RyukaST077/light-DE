# M-015 errlog

← FNC-008、SCR-018、IF-009、TBL-004、FR-009、BRL-008、ADR-017、03 §6.4、§10.1 ／ → [M-028 win32_fs](M-028_win32_fs.md)、[M-003 workers](M-003_workers.md)、[M-001 app_main](M-001_app_main.md)

## 1. 概要
エラー・警告・パニックを TBL-004 の書式でエラーログに追記する。UI スレッドは記録をチャネルに送るだけで、ディスク I/O はログ専用スレッドが行う（00_Module_Common §1.5、§1.6）。ファイルの内容・編集内容・検索語・ターミナルの入出力・操作履歴は書かない（FR-009）。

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
3. チャネルに送る。ログ専用スレッドが未起動なら起動する。

### 4.3 ログ専用スレッドの処理 `write_one(rec)`
1. 1 行に整形する：`<ts> <LEVEL> [<module>] <event> kind=… code=0x%08X path="…" detail="…"`。`path` は `"` と改行をエスケープし 1,024 バイトで切る（末尾 `…`）。バックトレースは後続行 `  #<n> <モジュール名>+0x<オフセット>`（64 フレームまで）。全体が 2,048 バイトを超えたら切り詰めて ` truncated=1`（TBL-004 §2）。
2. ミューテックスを最大 200 ms 待つ。取れなければ捨てる。
3. `error.log` のサイズ＋記録のサイズ > 500,000 バイトなら、`error.1.log` を削除して `error.log` を `error.1.log` に名前変更（BRL-008、TBL-004 §4）。
4. `logs\` が無ければ作り、`FILE_APPEND_DATA` で開いて 1 回の `WriteFile`、閉じる。
5. ミューテックスを解放。どの段階で失敗しても何もしない（ログの失敗をログ・通知しない）。

### 4.4 `ErrLog::write_panic_sync(info, backtrace)`
パニックフック（M-001）から UI スレッドで同期に呼ぶ。4.3 と同じ手順を呼び出し元のスレッドで行う（チャネルを使わない）。`module=panic`、`event=ui_panic`／`worker_panic`、`kind=Internal`、`detail="thread=<スレッド名>"`。

### 4.5 `ErrLog::flush(timeout)`
正常終了時に、チャネルに残った記録を最大 200 ms 待って書き切る。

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
