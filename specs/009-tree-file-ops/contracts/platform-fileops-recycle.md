# Contract: platform の追加（作成・名前変更・完全削除・ごみ箱）

## 1. `FsOps` の追加（M-020 §5、M-028 §4.5、IF-009 §3.5、I-13）

| メソッド | platform-win32 の実装 |
| -- | -- |
| `create_file(p)` | `CreateFileW(GENERIC_WRITE, 0, CREATE_NEW, FILE_ATTRIBUTE_NORMAL)` → 閉じる |
| `create_dir(p)` | `CreateDirectoryW(p, NULL)` |
| `rename(from, to)` | `MoveFileExW(from, to, 0)`（置き換えない。同じフォルダ内の名前の変更だけに使う） |
| `delete_permanent(p)` | ファイルは `DeleteFileW`。フォルダは明示的なスタックで深さ優先（`list_dir` と同じ列挙）、ファイルは `DeleteFileW`、空になったフォルダは `RemoveDirectoryW`。再解析ポイントは中へ進まず、ファイルのリンクは `DeleteFileW`、フォルダのリンク・ジャンクションは `RemoveDirectoryW`。読み取り専用の属性は外さない。最初の失敗でそのエラー |

- パスは呼び出し側が `Paths::normalize` 済み（260 文字超は `\\?\`）。ワーカーから呼ぶ。
- エラー：`ERROR_FILE_EXISTS`・`ERROR_ALREADY_EXISTS` → `AlreadyExists`、`ERROR_SHARING_VIOLATION`・`ERROR_LOCK_VIOLATION` → `Locked`、
  `ERROR_ACCESS_DENIED` → `PermissionDenied`、`ERROR_FILE_NOT_FOUND`・`ERROR_PATH_NOT_FOUND` → `NotFound`、`ERROR_INVALID_NAME` → `InvalidName`、
  `ERROR_DISK_FULL` → `DiskFull`、他 → `Io`（`map_error`）。

| ID | 環境 | 操作 | 期待 |
| -- | -- | -- | -- |
| FX01 | FakeFs | `create_file(a/new.rs)` | 空のファイル、既存なら `AlreadyExists`（内容は変わらない） |
| FX02 | FakeFs | `create_dir(a/d)` | フォルダ、既存なら `AlreadyExists` |
| FX03 | FakeFs | `rename(a/x, a/y)`、`y` が既存 | `AlreadyExists`、`x` は残る |
| FX04 | FakeFs | `rename(a/x, a/X)` | 成功（大文字小文字だけ） |
| FX05 | FakeFs | `delete_permanent(a)`（`a/r.txt` に `set_readonly`） | `PermissionDenied`、`r.txt` と `a` は残り、先に処理した他の項目は消えている |
| FX06 | FakeFs | `lock(x)` → `rename`・`delete_permanent` | `Locked` |
| FX07 | win32（一時フォルダ） | `create_file`×2 | 2 回目 `AlreadyExists` |
| FX08 | win32 | `rename(main.rs, Main.rs)` | ディレクトリの列挙で `Main.rs` |
| FX09 | win32 | 共有なしで開いた `x` の `rename` | `Locked` |
| FX10 | win32 | 3 階層のフォルダ（ジャンクション `j` → 外のフォルダ `keep\k.txt`）の `delete_permanent` | フォルダが消え、`keep\k.txt` は残る（I-13） |
| FX11 | win32 | 読み取り専用のファイルを含むフォルダの `delete_permanent` | `PermissionDenied`、そのファイルと親は残る、属性は読み取り専用のまま |
| FX12 | win32 | パス 300 文字（`\\?\`）の作成・名前変更・削除 | 成功 |
| FX13 | win32 | 無いパスの `rename`・`delete_permanent` | `NotFound` |
| FX14 | win32 | 書き込み拒否（`icacls /deny (W)`）のフォルダへの `create_file` | `PermissionDenied`（ACL は必ず戻す） |

## 2. `Recycle`（IF-004、M-028 §4.8、I-12、R-01・R-02）

```rust
pub enum RecycleOutcome { Recycled, CannotRecycle }
pub trait Recycle: Send + Sync { fn move_to_recycle(&self, p: &Path) -> Result<RecycleOutcome, PlatformError>; }
```

`Win32Recycle::move_to_recycle(p)`：
1. `SHQueryRecycleBinW(<p のドライブのルート>)` が失敗 → `CannotRecycle`（何もしない）。
2. スタック 256 KiB（R-02）のスレッドを作り、`CoInitializeEx(COINIT_APARTMENTTHREADED)` → `CoCreateInstance(CLSID_FileOperation)` →
   `SetOperationFlags(FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_EARLYFAILURE)` →
   `SHCreateItemFromParsingName(p)` → `DeleteItem(item, sink)` → `PerformOperations` → `GetAnyOperationsAborted` → `CoUninitialize`。
3. `ProgressSink`（`#[implement(IFileOperationProgressSink)]`）：`PreDeleteItem(flags, _)` で `flags & TSF_DELETE_RECYCLE_IF_POSSIBLE == 0`
   なら `cannot = true` にして `HRESULT_FROM_WIN32(ERROR_CANCELLED)`。他のメソッドは `S_OK`。
4. `cannot` → `CannotRecycle`。成功かつ中止なし → `Recycled`。他は `map_error`（`COPYENGINE_E_SHARING_VIOLATION_SRC` → `Locked`、
   `COPYENGINE_E_ACCESS_DENIED_SRC`・`COPYENGINE_E_REQUIRES_ELEVATION`・`E_ACCESSDENIED` → `PermissionDenied`、
   `ERROR_FILE_NOT_FOUND` → `NotFound`、`CoCreateInstance` の失敗 → `Internal`）。スレッドのパニックは `Internal`。
5. スレッドを `join` して返す（スレッドも apartment も残らない）。

| ID | 環境 | 期待 |
| -- | -- | -- |
| RB01 | FakeRecycle：`Recycled` | `FakeFs` から消え、`recycled()` に記録 |
| RB02 | FakeRecycle：`CannotRecycle` | `FakeFs` は不変 |
| RB03 | FakeRecycle：`Err(Locked)` | そのまま返る |
| RB04 | win32：一時フォルダのファイル | `Recycled`、ディスクから消え、ごみ箱に元の場所の項目がある（試験の後に後始末） |
| RB05 | win32：10 ファイルのフォルダ | `Recycled` |
| RB06 | win32：共有なしで開いたファイル | `Err(Locked)`、ファイルは残る |
| RB07 | win32：`subst` のドライブ（T002 で再現できた場合だけ） | `CannotRecycle`、ファイルは残る |
| RB08 | win32：ごみ箱に 3 回移動し、呼び出しごとに STA のスレッド ID を追跡 | 各操作から戻った時点で、起動した STA スレッドが存在しない |

## 3. 測定の窓口の追加（`ULIDE_PERF_READY` のときだけ）

- `PerfMark::TreeOp`。`TreeProbe.op`・`editing`、`TreeRowProbe.state = "deleting"`、`TabProbe.missing`（data-model §1.4）。
- `layout_owner::TREE_NAME_INPUT = 0xFFFF_FF04` を定数にし、`text_owners_never_collide_with_other_owners` に足す。
- probe の JSON の書き出しは contracts/perf-cli.md §5。

## 4. 設計書への注記

M-020 §4.1・§5（`Recycle` の実装、`FsOps` の 4 メソッドをこの単位で追加、`FakeRecycle`）、M-028 §4.5・§4.8（スタック、エラーの対応）。
