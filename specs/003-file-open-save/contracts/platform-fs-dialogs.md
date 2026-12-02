# Contract: OS 抽象への追加（FsOps・Paths・ダイアログ・ワーカーの通知）と Win32 実装

単位 #1 の `specs/001-app-shell-skeleton/contracts/platform-ui.md` と単位 #2 の `specs/002-text-editing-basics/contracts/platform-ui-ext.md` に **追加** する部分だけを書く。
既存のメソッドは変えない。トレイトの新しいメソッドはデフォルト実装を持たせ、後方互換にする（単位 #1・#2 の実装の上に足す）。
`ulide-platform` は std のみ・`#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` の中だけ。

## 1. `ulide_platform::fs`（新規モジュール）

型は data-model §1。トレイトは次のとおり（M-020 §5 のシグネチャのまま、この単位で使う 3 メソッドだけ：R-03）。

```rust
pub trait FsOps: Send + Sync {
    fn read_file(&self, p: &Path, limit: u64, progress: &dyn Fn(u64, u64)) -> Result<FileRead, PlatformError>;
    fn stat(&self, p: &Path) -> Result<FileStat, PlatformError>;
    fn write_atomic(&self, p: &Path, bytes: &[u8], expected: Option<Baseline>) -> Result<SaveOutcome, PlatformError>;
}
pub trait Paths: Send + Sync {
    fn normalize(&self, p: &Path) -> Result<PathBuf, PlatformError>;   // M-028 §4.1
    fn same_path(&self, a: &Path, b: &Path) -> bool;                    // CompareStringOrdinal(ignore case)
}
```

| 契約 | 内容 |
| -- | -- |
| `read_file` | IF-009 §3.2 の 1〜3・6・7。`limit` 超過は読む前に `TooLarge`（code 0）。1 MB 超は 1 MiB ごとに `progress(done, total)`。サイズの変化は最大 3 回やり直し → `Io`。フォルダ・デバイスは `InvalidName`。読み取り専用（I-19）は `FILE_ATTRIBUTE_READONLY`、または `CreateFileW(FILE_WRITE_DATA, 共有すべて, OPEN_EXISTING)` が `ERROR_ACCESS_DENIED`（開けたら即閉じる、書かない） |
| `stat` | `GetFileAttributesExW`。無ければ `exists=false`（エラーにしない） |
| `write_atomic` | IF-009 §3.3・§5、research R-05。手順の論理は `fs/atomic.rs` の `atomic_save`（OS 非依存、contracts/core-fileio.md §4 で網羅）、OS 呼び出しは `fs/win32_steps.rs` |
| エラー | すべて `map_error`（`error.rs`、R-11）で `PlatformError`。`path` に対象のパスを入れる |

`FakeFs`（`fake` feature）：メモリ上のファイル（内容・属性・ACL の可否・ロック・mtime）。パスごとに `ErrorKind` を注入できる。`write_atomic` は「保存前か保存後のどちらか」の不変条件を記録する（M-020 §4.3）。

## 2. ダイアログ（`ulide_platform::ui` への追加：R-07）

```rust
pub enum DialogRequest { Task { spec: TaskSpec, tag: u32 }, Pick { spec: PickSpec, tag: u32 } }
pub enum DialogResult { Button(u32), Picked(PathBuf), Cancelled, Failed(PlatformError) }

// Window への追加
fn request_dialog(&self, req: DialogRequest) {}   // 後回しの処理。ハンドラーから戻った後に 1 件ずつ実行
// WindowHandler への追加（デフォルト実装は何もしない）
fn dialog_done(&mut self, win: &dyn Window, tag: u32, r: DialogResult) {}
fn notified(&mut self, win: &dyn Window) {}       // WM_APP_NOTIFY（ワーカーの結果がチャネルにある）
// Window への追加
fn waker(&self) -> Arc<dyn UiWaker>;              // Send + Sync。PostMessageW(WM_APP_NOTIFY)
pub trait UiWaker: Send + Sync { fn wake(&self); } // M-020 §4.1
```

`TaskSpec`・`PickSpec`・`PickKind`・`TaskIcon` は M-020 §5 のとおり（`ulide_platform::ui` に置く）。

| 契約 | 内容 |
| -- | -- |
| 実行の順序 | 待ち行列（FIFO）。1 件を閉じてから次を出す（S-49）。ハンドラーの中では実行しない |
| COM | 最初の `request_dialog` の実行直前に UI スレッドで `CoInitializeEx(COINIT_APARTMENTTHREADED)`（I-04）。起動時には呼ばない |
| Task | M-025 §4.1。`hwndParent` = メインウィンドウ、`TDF_POSITION_RELATIVE_TO_WINDOW`、`on_cancel` があれば `TDF_ALLOW_DIALOG_CANCELLATION`。Esc・× は `on_cancel` の ID。`TaskDialogIndirect` の失敗は `MessageBoxW` へ縮退（M-025 §6） |
| Pick | IF-007 §3・M-025 §4.2。`FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT`、Open は `FOS_FILEMUSTEXIST | FOS_NOVALIDATE`（読み取り拒否・ロックは IDE が E-103 で示す：ASSUMPTION A-023）、Save は `FOS_OVERWRITEPROMPT` を外す。`SetClientGuid`・`SetDefaultExtension` は呼ばない。`ERROR_CANCELLED` → `Cancelled`。その他の失敗 → `Failed(Internal)`（E-901） |
| モーダル中 | ダイアログのループが `WM_PAINT`・`WM_APP_NOTIFY`・`WM_APP + 0x50`（probe）を配送する。ハンドラーは借用されていないので応答できる |
| 測定用 | 表示中のダイアログの ID（`tag` に対応する C-／E- の ID を ui が登録）を probe が返す（contracts/perf-cli.md §4） |

`FakeWindow`：`request_dialog` を記録し、テストが `dialog_done` を台本どおりに呼ぶ。`waker()` は呼ばれた回数を数える。

## 3. ワーカーの通知（M-003、M-021）

| 項目 | 内容 |
| -- | -- |
| `WM_APP_NOTIFY` | `WM_APP + 0x01`（M-021）。`UiWaker::wake` が `PostMessageW`。ウィンドウ破棄後の失敗は無視 |
| 処理 | `WindowHandler::notified` → controller がチャネルを空になるまで処理（1 回 8 ms を超えたら残りのために自分で `wake`：M-16） |

## 4. 測定用の開く（M-54）と `.opened` イベント

| 項目 | 内容 |
| -- | -- |
| `Window::signal_opened(&self)` | 後回しの処理：次の `WM_PAINT` の `EndPaint` の直後に、`ULIDE_PERF_READY` の名前に `.opened` を付けた名前付きイベントを `OpenEventW` → `SetEvent` → `CloseHandle`。`ULIDE_PERF_READY` が無ければ何もしない |
| `ULIDE_PERF_OPEN` の読み取り | app の起動（M-001 §4 の手順 7）。`ULIDE_PERF_READY` があるときだけ読み、最初の描画の後に `CmdOpenPath(p, OpenFrom::Perf)` を controller へ |

## 5. 遅延ロード（R-09）

`crates/app/build.rs` に `/DELAYLOAD:ole32.dll`、`/DELAYLOAD:shell32.dll`、`/DELAYLOAD:comctl32.dll`、`/DELAYLOAD:bcrypt.dll` と `delayimp.lib` を追加する。
確認：`dumpbin /imports target/release/ulide.exe` の通常のインポートにこの 4 つが無く、遅延インポートにある。`raw-dylib` で効かない場合は、該当関数を `LoadLibraryExW(…, LOAD_LIBRARY_SEARCH_SYSTEM32)` ＋ `GetProcAddress` で初回に解決する（A-014）。

## 6. Win32 の `windows` crate の feature 追加

`Win32_Storage_FileSystem`、`Win32_System_Com`、`Win32_UI_Shell`、`Win32_UI_Shell_Common`、`Win32_UI_Controls`、`Win32_Security_Cryptography`、`Win32_Globalization`、`Win32_System_IO`（既存の feature に追加。依存の crate は増えない）。
