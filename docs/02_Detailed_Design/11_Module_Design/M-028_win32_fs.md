# M-028 win32_fs

← FNC-001、FNC-003、FNC-006、FNC-007、FNC-008、FNC-009、FNC-010、FNC-011、FNC-013、FNC-014、FNC-015、FNC-025、FNC-026、FNC-027、FNC-028、FNC-035、SCR-001、SCR-007、SCR-012、SCR-013、IF-004、IF-009、TBL-001、TBL-002、TBL-003、TBL-004、BRL-001、BRL-003、BRL-010、ADR-009、ADR-013、08 共通 §2.3・§2.4、仮置き I-12、I-13、I-17〜I-20 ／ → [M-020](M-020_platform.md)、M-009、M-011、M-013、M-014、M-015

## 1. 概要
IF-009（ファイルシステム入出力）と IF-004（ゴミ箱）、パスの解決を実装する（`FsOps`・`Recycle`・`Paths` トレイト）。OS のエラーを `ErrorKind` へ変換する唯一の関数（`map_error`）もここに置く（08 共通 §2.3）。判定（開けるか、改行の扱い等）は M-009 が行い、このモジュールは OS 操作の手順だけを持つ。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/fs.rs`（`FsOps`）、`recycle.rs`（`Recycle`）、`paths.rs`（`Paths`、長いパス）、`error.rs`（`map_error`）

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_Storage_FileSystem`、`Win32_UI_Shell`（`SHGetKnownFolderPath`、`IFileOperation`、`SHQueryRecycleBinW`）、`Win32_System_Com`、`Win32_Security_Cryptography`（`BCryptGenRandom`）、`Win32_System_Threading`（ミューテックス）、`Win32_Globalization`（`CompareStringOrdinal`））

## 4. 公開メソッド/関数定義
### 4.1 `Paths`
| メソッド | 処理 |
| -- | -- |
| `data_dir()` | `SHGetKnownFolderPath(FOLDERID_LocalAppData)` ＋ `\UltraLightIDE`（00_Data_Common §2.1）。作成はしない |
| `home_dir()` | `SHGetKnownFolderPath(FOLDERID_Profile)` |
| `normalize(p)` | `GetFullPathNameW` → デバイスパス（`\\.\`、予約名を含む要素）なら `InvalidName` → 260 文字以上なら `\\?\`（UNC は `\\?\UNC\`）を付けた API 用のパスを作る（I-05）。表示用はプレフィックスなし |
| `same_path(a, b)` | `CompareStringOrdinal(..., TRUE)`（08 共通 §2.4） |

### 4.2 `read_file(path, limit, progress)`
#### 処理フロー（IF-009 §3.2）
1. `CreateFileW(GENERIC_READ, 共有すべて, OPEN_EXISTING, FILE_FLAG_SEQUENTIAL_SCAN)`。フォルダなら `InvalidName`（`ERROR_ACCESS_DENIED` が返るため `GetFileAttributesW` で判別）。
2. `GetFileSizeEx` > `limit`（50,000,000）なら `TooLarge`（code=0）。
3. `Vec::with_capacity(size)` に 1 MiB ずつ `ReadFile`。1 MB を超えるファイルは 1 MiB ごとに `progress(読んだ量, 全体)`。読み終えた量がサイズと違えば最初からやり直す（最大 3 回、だめなら `Io`）。
4. 読み取り専用の判定（I-19）：属性 `FILE_ATTRIBUTE_READONLY`、または `CreateFileW(FILE_WRITE_DATA, 共有すべて, OPEN_EXISTING)` が `ERROR_ACCESS_DENIED`（開けたらすぐ閉じる）。
5. `GetFileInformationByHandle` の更新日時・サイズを `Baseline`、`GetFinalPathNameByHandleW(FILE_NAME_NORMALIZED)` を `final_path` として返す。

### 4.3 `write_atomic(path, bytes, expected)`
#### 処理フロー（IF-009 §3.3、ADR-009、I-17、I-18）
1. 保存先が存在すれば `GetFinalPathNameByHandleW` で最終的なパスへ解決（リンク先のフォルダで置換する）。
2. `expected` があれば現在の更新日時・サイズと比べ、違えば書かずに `ExternallyModified(stat)`。
3. 一時ファイル `<名前>.tmp-<乱数 8 桁>`（乱数は `BCryptGenRandom` 4 バイトの 16 進：00_Data_Common §3.4）を `CREATE_NEW` で作る。`ERROR_FILE_EXISTS` なら乱数を変えて最大 3 回。作れなければそのエラー（フォールバックしない）。
4. `WriteFile`（全量、短い書き込みは続きを書く）→ `FlushFileBuffers` → `CloseHandle`。
5. 既存あり：`ReplaceFileW(最終パス, 一時, <名前>.bak-<乱数 8 桁>, REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS)` → 成功ならバックアップを `DeleteFileW`（失敗は WARN のみ）。既存なし：`MoveFileExW(一時, パス, MOVEFILE_WRITE_THROUGH)`。
6. 保存後の `Baseline` を返す。
7. 失敗時の後始末は IF-009 §5（1175／1176／1177 の扱い、一時ファイルの削除）。1177 でバックアップを戻せなかった場合は `PlatformError` に加えてバックアップのパスを返す（E-104 の補足用）。

- データ領域の設定・退避（TBL-001〜003）にも同じ関数を使う。データ領域のファイルの `expected` は常に `None`。

### 4.4 `list_dir(path, chunk)`
- `FindFirstFileExW(<path>\*, FindExInfoBasic, FindExSearchNameMatch, FIND_FIRST_EX_LARGE_FETCH)` → `FindNextFileW`。`.`・`..` を除き、5,000 項目たまるごとに `chunk(Vec<DirEntry>)`（I-20）。`is_reparse` は `FILE_ATTRIBUTE_REPARSE_POINT`。
- 子フォルダの読み取り可否は列挙時には調べない（展開時に `ERROR_ACCESS_DENIED` なら `unreadable`：M-011 が FR-014 の表示に使う）。
- 除外の適用は呼び出し側（M-011）が `chunk` の中で行う。

### 4.5 作成・名前変更・削除
| メソッド | 実装 |
| -- | -- |
| `create_file` | `CreateFileW(GENERIC_WRITE, 0, CREATE_NEW, FILE_ATTRIBUTE_NORMAL)` → 閉じる |
| `create_dir` | `CreateDirectoryW(path, NULL)` |
| `rename` | `MoveFileExW(from, to, 0)`（置き換えない） |
| `delete_file`／`remove_dir` | `DeleteFileW`／`RemoveDirectoryW` |
| `delete_permanent` | ファイルは `DeleteFileW`。フォルダは明示的なスタックで深さ優先に列挙し、ファイルを `DeleteFileW`、空になったフォルダを `RemoveDirectoryW`。再解析ポイントは中へ進まず、ファイルのリンクは `DeleteFileW`、フォルダのリンク・ジャンクションは `RemoveDirectoryW`（I-13）。最初の失敗でそのエラーを返す（読み取り専用属性は外さない） |

### 4.6 `append_locked`（エラーログ、TBL-004）
1. `CreateMutexW(NULL, FALSE, "Local\UltraLightIDE.ErrorLog")` → `WaitForSingleObject(200 ms)`（`WAIT_ABANDONED` も取得できたものとして続ける）。時間切れなら `Locked`。
2. 現在のサイズ（`GetFileAttributesExW`）で `rotate(size)` が真なら、`MoveFileExW(error.log, error.1.log, MOVEFILE_REPLACE_EXISTING)`。
3. `CreateFileW(FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_ALWAYS)` → 1 回の `WriteFile` → 閉じる → `ReleaseMutex`。
- フォルダ（`logs`）が無ければ `CreateDirectoryW` で作る（データ領域のフォルダは必要時に作る：00_Data_Common §2.1）。

### 4.7 ロックファイル（TBL-002）
| メソッド | 実装 |
| -- | -- |
| `create_lock(path, content)` | `CreateFileW(GENERIC_WRITE, 0, CREATE_NEW)` → 診断情報（`pid= started=`）を書き、ハンドルを `LockHandle` として返す（プロセス終了まで保持） |
| `try_claim_lock(path)` | `CreateFileW(GENERIC_READ, 0, OPEN_EXISTING)`：成功 → `Claimed`（そのまま保持して他ウィンドウからの二重復元を防ぐ：SCR-007）、`ERROR_SHARING_VIOLATION` → `InUse`、`ERROR_FILE_NOT_FOUND` → `CREATE_NEW` で作って `Claimed` |

### 4.8 `move_to_recycle(path)`（IF-004）
#### 処理フロー
1. `SHQueryRecycleBinW(ドライブのルート)` が失敗なら `CannotRecycle`（I-12 の 1 段目）。
2. 呼び出し元のワーカーではなく、専用の STA スレッドを作り（`CoInitializeEx(COINIT_APARTMENTTHREADED)`）、そこで `IFileOperation` を作って IF-004 §3 のフラグを設定、`ProgressSink` を `Advise`、`DeleteItem` → `PerformOperations`。
3. `ProgressSink::PreDeleteItem(dwFlags, item)`：`dwFlags & TSF_DELETE_RECYCLE_IF_POSSIBLE == 0` なら `cannot_recycle = true` にして `HRESULT_FROM_WIN32(ERROR_CANCELLED)` を返す（I-12 の 2 段目）。それ以外は `S_OK`。
4. `cannot_recycle` なら `CannotRecycle`、`PerformOperations` 成功かつ `GetAnyOperationsAborted` が偽なら `Recycled`、その他は `map_error`。スレッドを終了し、結果を返す。

### 4.9 `stat(path)`
- `GetFileAttributesExW(GetFileExInfoStandard)`。`ERROR_FILE_NOT_FOUND`／`ERROR_PATH_NOT_FOUND` はエラーではなく `exists=false`。

### 4.10 `map_error(code_or_hresult, path) -> PlatformError`
- `HRESULT` で `FACILITY_WIN32` なら下位 16 ビットを Win32 コードとして扱い、08 共通 §2.3 の表で `ErrorKind` を決める。`COPYENGINE_E_*` は IF-004 §4 の表に従う。表に無いものは `Io`。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Win32Fs;                    // 状態を持たない（Send + Sync）
pub struct Win32Recycle;
pub struct Win32Paths { data_dir: OnceLock<PathBuf>, home: OnceLock<PathBuf> }

pub struct LockHandle(OwnedHandle);    // Drop で CloseHandle

#[implement(IFileOperationProgressSink)]
struct ProgressSink { cannot_recycle: Cell<bool> }

fn rand8() -> String;                  // BCryptGenRandom（BCRYPT_USE_SYSTEM_PREFERRED_RNG）4 バイト → 16 進 8 桁
fn temp_name(target: &Path) -> PathBuf;    // <名前>.tmp-<rand8>
fn backup_name(target: &Path) -> PathBuf;  // <名前>.bak-<rand8>
```

## 6. エラーハンドリング
- すべて `map_error` で `PlatformError` にして返す。画面との対応は IF-009 §4 のエラー系の表。
- 保存の失敗時は、どの段階でも元のファイルを保存前の内容のまま残す（BRL-003。IF-009 §5 の後始末）。後始末自体の失敗はエラーログに WARN を記録し、呼び出し元には元の失敗を返す。
- STA スレッド内のパニックは捕捉して `Internal` を返す（E-901）。
