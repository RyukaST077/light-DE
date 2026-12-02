# Contract: platform の追加（ロック・追記・部分の原子的書き込み・データ領域・スタック・シャットダウン）

型は [data-model.md](../data-model.md) §1。`unsafe` は `ulide-platform-win32` だけ。`windows` の feature は追加しない
（`Win32_Storage_FileSystem`・`Win32_System_Threading`・`Win32_System_Diagnostics_Debug`・`Win32_System_LibraryLoader`・`Win32_UI_Shell` は既存）。

## 1. `FsOps` の追加（M-020 §5、M-028 §4.5〜4.7）

| メソッド | `Win32Fs` の実装 |
| -- | -- |
| `create_dir(p)` | 単位 #9 のもの（`CreateDirectoryW`）。無ければ同じ契約で足す |
| `delete_file(p)` | `DeleteFileW` |
| `remove_dir(p)` | `RemoveDirectoryW`（空でなければ `ERROR_DIR_NOT_EMPTY` → `Io`） |
| `delete_permanent(p)` | 単位 #9 のもの。無ければ 009 contracts §1 の手順で足す |
| `write_atomic_stream(p, parts)`（`write_atomic_parts(p, &[&[u8]])` はこれを呼ぶだけの提供メソッド） | Win32 は `fs/atomic.rs` の専用の `atomic_replace_parts`：一時ファイル → 全部分を `write_all` → `flush` → 閉じる → `MoveFileExW(REPLACE_EXISTING \| WRITE_THROUGH)`（失敗したら一時ファイルを消す）。書き先はデータ領域の中だけなので、リンクの解決・保存前後の `stat`・作成日時・属性・ACL の複写は行わない（実装：deviations.md #24・25）。利用者のファイルの保存（`atomic_save`・`write_atomic`、単位 #3 の S01〜S17）は変えない。既定の実装は連結して `write_atomic(p, &all, None)` |
| `append_locked(p, rotate, rotated, line, mutex, wait_ms)` | M-028 §4.6：`CreateMutexW(NULL, FALSE, mutex)` → `WaitForSingleObject(wait_ms)`（`WAIT_ABANDONED` も取得扱い、`WAIT_TIMEOUT` → `Locked`）→ `GetFileAttributesExW(p)` の大きさで `rotate(size)` が真なら `MoveFileExW(p, rotated, MOVEFILE_REPLACE_EXISTING)` → `CreateFileW(FILE_APPEND_DATA, FILE_SHARE_READ\|WRITE\|DELETE, OPEN_ALWAYS)` → `WriteFile` 1 回 → `CloseHandle` → `ReleaseMutex` → ミューテックスのハンドルを閉じる。`CreateFileW` が `ERROR_PATH_NOT_FOUND` のときだけ、親の 1 つ上（データ領域の `UltraLightIDE\`）と親（`logs\`）の 2 段を `CreateDirectoryW` で作って 1 回やり直す（`LOCALAPPDATA` は作らない）。回転の `MoveFileExW` が失敗したらそのエラーを返して書かない（実装：deviations.md #7・19） |
| `create_lock(p, content)` | `CreateFileW(GENERIC_WRITE, 0, CREATE_NEW, FILE_ATTRIBUTE_NORMAL)` → `WriteFile(content)` → ハンドルを `LockHandle` に入れて返す（drop で `CloseHandle`）。`WriteFile` が失敗したらファイルを消す（実装：deviations.md #7） |
| `try_claim_lock(p)` | `CreateFileW(GENERIC_READ, 0, OPEN_EXISTING)`：成功 → `Claimed`、`ERROR_SHARING_VIOLATION` → `InUse`、`ERROR_FILE_NOT_FOUND`・`ERROR_PATH_NOT_FOUND` → `Missing`、他 → `Err(map_error)` |

`append_locked`・`create_lock`・`try_claim_lock` は新規の `fs/lock.rs`、`build.rs` で platform-win32 のテスト exe も shell32 を遅延ロードする（PW14 のため）（実装：deviations.md #7）。

エラーの対応は既存の `map_error`（`ERROR_ACCESS_DENIED` → `PermissionDenied`、`ERROR_DISK_FULL`・`ERROR_HANDLE_DISK_FULL` → `DiskFull`、`ERROR_FILE_EXISTS`・`ERROR_ALREADY_EXISTS` → `AlreadyExists` 等）。

### 1.1 FakeFs（PF01〜PF10、`cargo test -p ulide-platform --features fake`）

ロックは既存の `locked` フラグで表し、`FakeFs.state` は `Arc<Mutex<>>`（`locks: HashSet` は持たない）（実装：deviations.md #2）。

| ID | 操作 | 期待 |
| -- | -- | -- |
| PF01 | `create_lock(x)` → もう一度 `create_lock(x)` | 2 回目 `AlreadyExists` |
| PF02 | `create_lock(x)` を保持 → `try_claim_lock(x)` | `InUse` |
| PF03 | PF02 のハンドルを drop → `try_claim_lock(x)` | `Claimed` |
| PF04 | 無いファイル → `try_claim_lock` | `Missing`（作らない） |
| PF05 | `append_locked`、`rotate` が真 | `rotated` に元の内容、`p` に新しい行だけ |
| PF06 | `deny_write(dir)` の下で `write_atomic_parts` | `PermissionDenied`、何も変わらない |
| PF07 | `write_atomic_parts(p, [a, b, c])` | 内容が `a+b+c` |
| PF08 | `fail_next(Append, Locked)` | 1 回だけ `Locked` |
| PF09 | 開いているロックのあるフォルダの `delete_permanent` | `Locked`、フォルダは残る |
| PF10 | `remove_dir` に中身のあるフォルダ | `Io`、残る |

### 1.2 Win32（PW01〜PW18、`cargo test -p ulide-platform-win32`。一時フォルダは `std::env::temp_dir()` の下、テストの終わりに消す）

| ID | 操作 | 期待 |
| -- | -- | -- |
| PW01 | `create_lock` を保持 → 同じプロセスで `try_claim_lock` | `InUse` |
| PW02 | 子プロセス（`cmd /c` を通さず同じテストの exe を直接 `--hold-lock` で起動）（実装：deviations.md #7）が `create_lock` を保持 → 親が `try_claim_lock` | `InUse`。子を `TerminateProcess` → `Claimed`（OS がロックを外す：ADR-011） |
| PW03 | `try_claim_lock` が `Claimed` を保持 → 別のハンドルで `try_claim_lock` | `InUse`（二重の確保をしない） |
| PW04 | 無いロック | `Missing` |
| PW05 | `create_lock` の内容 | ファイルに `pid=` で始まる 1 行（読み取りは共有なしのため保持の解除後に読む） |
| PW06 | `write_atomic_parts`（1,000 部分、合計 10 MB） | 内容が連結と同じ、一時ファイルが残らない |
| PW07 | 書き込み拒否のフォルダ（`icacls /deny (W)`）への `write_atomic_parts` | `PermissionDenied`、ACL は必ず戻す |
| PW08 | `append_locked`（無い `logs\`） | フォルダを作って 1 行 |
| PW08c | `append_locked`（`LOCALAPPDATA` はあるが `UltraLightIDE\` も `logs\` も無い） | 2 段を作って 1 行、`LOCALAPPDATA` は作らない（実装：deviations.md #19） |
| PW09 | `append_locked` を 2 スレッド × 2,000 回（各 200 バイト、`rotate` は 500,000） | すべての行が完全（行の途中で混ざらない）、`error.log`・`error.1.log` が各 ≤ 500,000 |
| PW10 | PW09 を 2 プロセス（子プロセス） | 同じ |
| PW11 | ミューテックスを他のスレッドが保持したまま `append_locked(wait 200)` | 約 200 ms で `Locked` |
| PW12 | ミューテックスの持ち主のスレッドが解放せずに終了（`WAIT_ABANDONED`） | 取得できて書ける |
| PW13 | `delete_file`・`remove_dir`（空）・`remove_dir`（空でない） | 成功・成功・`Io` |
| PW14 | `Win32Paths::data_dir()`（`LOCALAPPDATA=C:\x\y`） | `C:\x\y\UltraLightIDE`、shell32 が読み込まれていない（`GetModuleHandleW("shell32.dll")` が NULL のまま：子プロセスで確かめる。テスト exe は `build.rs` の遅延ロードで shell32 を引かない）（実装：deviations.md #7） |
| PW15 | `LOCALAPPDATA` が無い・相対パス | `SHGetKnownFolderPath(FOLDERID_LocalAppData)` ＋ `\UltraLightIDE` |
| PW16 | `capture_frames(0, 64)` | 1 個以上、最初のモジュール名がテストの exe のファイル名、オフセット > 0、フォルダの部分を含まない |
| PW17 | `capture_frames(0, 3)` | ≤ 3 個 |
| PW18 | `Win32Clock::local_parts(UTC の ms)` | `FileTimeToLocalFileTime` と同じ現地時刻 |

## 2. `capture_frames`（R-15）

```rust
pub struct RawFrame { pub module: String, pub offset: u64 }
pub fn capture_frames(skip: u32, max: u32) -> Vec<RawFrame>;
```

`RtlCaptureStackBackTrace(skip + 1, max, …)` → 各アドレスで `GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT)` → `GetModuleFileNameW` の最後の `\` の後だけ、`offset = addr - module_base`。モジュールが分からないアドレスは `module="?"`、`offset=addr`。確保は `Vec` 1 つと名前の `String` だけ（パニックフックの中で呼ぶ）。

## 3. ウィンドウ（M-021）

| メッセージ | 処理 |
| -- | -- |
| `WM_QUERYENDSESSION` | `handler.session_ending(win)`（借用できなければ何もしない）→ `TRUE` を返す |
| `WM_ENDSESSION` | `DefWindowProcW` のまま（何もしない） |
| `WM_APP + 0x54`（`ULIDE_PERF_READY` のときだけ。`perf.rs` の `WM_PERF_FAULT`） | `handler.perf_fault(win, wParam)` |

`WM_APP` の番号の表（`perf.rs` の先頭のコメント）に 0x54 を足し、`0x50`〜`0x54` が重ならないことのテスト（既存の `probe_message_number_is_app_plus_0x50` の並び）に 1 行足す。

## 4. probe（`perf.rs`）

既存の probe の JSON に、`Handler::probe_recovery()`・`probe_errlog()` が `Some` のときだけ `"recovery":{…}`・`"errlog":{…}` を足す（data-model §1.4 の項目名を snake_case のまま）。パス・内容を含めない（実装：deviations.md #13）。
