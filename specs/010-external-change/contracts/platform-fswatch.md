# Contract: platform の `FsWatch`（`ulide-platform`・`ulide-platform-win32`）

## 1. トレイト（`crates/platform/src/watch.rs`）

data-model §1.1 のとおり。約束：

- `watch` は同期で結果を返す（ハンドルを開き、最初の `ReadDirectoryChangesW` の発行の成否まで）。失敗は `PlatformError`（kind は 08 共通 §2.3 の変換）。
- シンクは監視スレッドから呼ばれる。シンクの中で `FsWatch` を呼んではならない（呼び出し側の約束）。
- `unwatch(id)` の後、その `id` のイベントは届かない（まとめ中のものは捨てる）。
- 監視対象が 0 になったらスレッドは終わる。`shutdown` は最大 1 秒で戻る。
- フィルターが `false` を返した相対パスは、まとめ表に入れない（UI を起こさない：I-10）。`fs::is_atomic_temp_name` に当たる名前はフィルターに関係なく捨てる（R-10）。

## 2. `FakeWatch`（`cargo test -p ulide-platform --features fake`）— FW01〜FW04

| ID | 操作 | 期待 |
| -- | -- | -- |
| FW01 | `watch(C:\ws, true)`・`watch(C:\a, false)` | `active()` に 2 件、`calls` に記録 |
| FW02 | `fail_next(PermissionDenied)` → `watch` | `Err(PermissionDenied)`、`active()` は増えない |
| FW03 | `emit(Changed{…})` | シンクに同じイベントが 1 回届く |
| FW04 | `is_atomic_temp_name`：`a.rs.tmp-12345678`／`a.rs.tmp-1234567`／`a.tmp-1234567x`／`x.tmp-00000000`／`x.tmp-0123abcd` | true／false／false／true／true |

## 3. `Win32FsWatch`（`cargo test -p ulide-platform-win32`。テスト用の一時フォルダ、シンクは `mpsc`）— FW10〜FW26

時間の上限はテストの安定のための値（性能の合否は watchperf）。

| ID | 操作 | 期待 |
| -- | -- | -- |
| FW10 | 生成直後 | スレッドなし（`thread_running()=false`） |
| FW11 | `watch(dir, true)` → ファイル作成 | 1 秒以内に `Changed{changes=[Added f]}` が 1 回、`thread_running()=true` |
| FW12 | 100 ms 以内に 50 ファイルを作成 | `Changed` が 1 回（50 件）、最初の変更から 150〜400 ms で届く |
| FW13 | ファイルを書き換え | `Modified`（同じパスの連続は 1 件） |
| FW14 | 名前変更 `a → b` | `RenamedFrom a`・`RenamedTo b` が同じまとまり |
| FW15 | 作成してすぐ削除（150 ms 以内） | そのパスの項目なし（まとまり自体が空なら送らない） |
| FW16 | 削除してすぐ作成（削除して書き直す保存） | `Modified` 1 件 |
| FW17 | 再帰：`dir\sub\x.txt` の作成 | `rel = sub\x.txt` |
| FW18 | 非再帰の監視で `dir\sub\x.txt` の作成 | 届かない（`sub` 自体の変更は届いてよい） |
| FW19 | フィルターが `.git` を捨てる、`.git\index` を 1,000 回書き換え | シンクの呼び出し 0 回 |
| FW20 | `x.txt.tmp-12345678` を作成・名前変更で `x.txt` へ | `RenamedTo x.txt` だけ（一時ファイルの名前は届かない） |
| FW21 | 監視中のフォルダ自体を削除 | `Gone(id)`、その後その id のイベントなし |
| FW22 | `unwatch` で 0 件 | 1 秒以内にスレッドが終わる（`thread_running()=false`）、ハンドルが閉じてフォルダを削除できる |
| FW23 | 4 KiB のバッファの監視に 1,000 ファイルを一度に作成 | `overflow=true` のまとまりが届く（または全件。どちらでも取りこぼしの印が正しい） |
| FW24 | 4,097 個の異なるパスの変更（BATCH_CAP 超え） | `overflow=true`、`changes` は空 |
| FW25 | 存在しないフォルダの `watch` | `Err(NotFound)`、スレッドを作らない |
| FW26 | 監視中に `shutdown` | 1 秒以内に戻り、スレッドなし |
