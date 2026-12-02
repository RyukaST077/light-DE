# M-027 win32_fswatch

← FNC-005、FNC-010、FNC-011、FNC-028、SCR-001、SCR-002、SCR-010、IF-002、FR-048、FR-049、FR-050、FR-051、FR-069、BRL-005、ADR-010、ASM-064、NFR-004、RSK-103、仮置き I-09、I-10 ／ → [M-020](M-020_platform.md)、M-011、M-012、M-002

## 1. 概要
IF-002 のファイル変更通知を実装する（`FsWatch` トレイト）。監視専用スレッド 1 本が I/O 完了ポートで全監視対象を待ち、通知を 150 ms まとめて（I-09）呼び出し側のチャネルへ送る。内容の変更かどうかの判定（更新日時・サイズの比較）は M-012 が行う。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/fswatch.rs`

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_Storage_FileSystem`、`Win32_System_IO`）
- 呼び出し側から受け取る除外関数（M-011 の除外規則：`.git`・設定の除外対象）

## 4. 公開メソッド/関数定義
### 4.1 `Win32FsWatch::new(tx, waker, filter)`

製品の初期化は `Win32FsWatch::new(sink, filter)`（`tx`＋`waker` を `WatchSink` のクロージャに一般化：R-03）。親のディレクトリ名の補助監視も同じ完了ポートと監視スレッドに登録する（R-14）。
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| tx | `Sender<WatchEvent>` | 〇 | 結果の送り先（M-002 が `Notify::FsChanged` に包む） |
| waker | `Arc<dyn UiWaker>` | 〇 | 送ったあとに UI を起こす |
| filter | `Arc<dyn Fn(WatchId, &Path) -> bool + Send + Sync>` | 〇 | `false` の相対パスは捨てる（I-10）。設定の除外対象が変わったら `set_filter` で差し替える |

- 監視スレッドは最初の `watch` で起動し、監視対象が 0 になったら終了する（仮置き M-48: ワークスペースもワークスペース外のタブも無い間はスレッドを持たない）。

### 4.2 `watch(path, recursive) -> Result<WatchId, PlatformError>`
#### 処理フロー
1. `CreateFileW(path, FILE_LIST_DIRECTORY, FILE_SHARE_READ | WRITE | DELETE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED)`。
2. 監視スレッドへ「追加」を `PostQueuedCompletionStatus(key=CMD_ADD)` で送り、スレッド側で `CreateIoCompletionPort(handle, port, key=WatchId)` → 最初の `ReadDirectoryChangesW`（64 KiB の `DWORD` 境界のバッファ、`bWatchSubtree=recursive`、フィルター `FILE_NAME | DIR_NAME | SIZE | LAST_WRITE`：IF-002 §3）。
3. 失敗したら `PlatformError` を返す（呼び出し側は W-201 を 1 回だけ表示）。

- ワークスペース外のファイルの親フォルダは、呼び出し側（M-012）がフォルダごとの参照数を持ち、0→1 で `watch(親, false)`、1→0 で `unwatch` する。

### 4.3 `unwatch(id)`
- 監視スレッドへ「削除」を送り、スレッド側で `CancelIoEx` → 完了（`ERROR_OPERATION_ABORTED`）を待ってからハンドルとバッファを解放する。

### 4.4 監視スレッドの処理
1. `GetQueuedCompletionStatus(port, timeout)`：まとめ中の通知が無ければ `INFINITE`、あれば「最初の通知から 150 ms」までの残り時間（I-09）。
2. 監視対象からの完了：
   - 転送バイト数 > 0：バッファの `FILE_NOTIFY_INFORMATION` を読み、**先に次の `ReadDirectoryChangesW` を発行してから**（IF-002 §3）、`filter` を通った項目をまとめ表（相対パス → 最後の種類）へ入れる。
     > 注記（単位 #10、A-026）：次の発行は完了から 50 ms 後（`REARM_DELAY`）。その間の変更は OS のバッファにたまり次の発行で返る。連続する変更の間に監視のスレッドが起きる回数を 50 ms に 1 回までにする（除外対象への 1,000 回の書き込みで CPU 約 14 ms → 約 0.8 ms）。`RENAMED_OLD_NAME`／`NEW_NAME` は組にする。
   - 転送バイト数 = 0、または `ERROR_NOTIFY_ENUM_DIR`(1022)：あふれ。まとめ表を捨て、`Overflow` の印を立てる。
   - `ERROR_ACCESS_DENIED`(5)、`ERROR_NOTIFY_CLEANUP`：監視対象のフォルダが消えた。`Gone(id)` を送って監視を外す。
3. 150 ms が経ったら、まとめ表を `WatchEvent::Changed { id, changes, overflow }` として `tx` に送り、`waker.wake()`。
4. 「終了」の指示で全監視を `CancelIoEx` して閉じ、スレッドを終える。

## 5. 内部構造 (Struct/Member)

保存処理の `.tmp-`＋16進数字8桁の一時名は除外する。通知のまとまりは監視対象ごとに 4,096 項目を上限とし、超えた場合はあふれを伝える。
```rust
pub struct Win32FsWatch { port: OwnedHandle, thread: Option<JoinHandle<()>>, next_id: AtomicU32 }

struct Watch {                       // 監視スレッドだけが持つ
    id: WatchId, dir: OwnedHandle, root: PathBuf, recursive: bool,
    overlapped: Box<OVERLAPPED>, buffer: Box<[u32; 16 * 1024]>,   // 64 KiB、DWORD 境界
}

pub enum ChangeKind { Added, Removed, Modified, RenamedFrom, RenamedTo }
pub struct Change { pub rel: PathBuf, pub kind: ChangeKind }
pub enum WatchEvent {
    Changed { id: WatchId, changes: Vec<Change>, overflow: bool },
    Gone(WatchId),
    Failed(WatchId, PlatformError),
}
```

## 6. エラーハンドリング
- 監視の開始失敗：`watch` がエラーを返す（W-201）。保存前の再確認（ASM-109）で補う。
- 次の `ReadDirectoryChangesW` の発行に失敗：`Failed` を送り、その監視を外す（W-201）。
- あふれ：`overflow=true` を受けた M-011・M-012 が再走査・全タブの再確認を行う（IF-002 §5）。
- 監視スレッドのパニックは捕捉して `Failed` を送り、スレッドを作り直さない（W-201。エラーログに ERROR）。
