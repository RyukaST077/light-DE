# M-020 platform

← ADR-001、ADR-005、CON-007、IF-001、IF-002、IF-003、IF-004、IF-005、IF-007、IF-008、IF-009、TBL-004 §2.1、08 共通 §2.3 ／ → 実装 [M-021](M-021_win32_window.md)〜[M-028](M-028_win32_fs.md)、利用 M-009、M-011、M-013、M-014、M-015、M-019、M-029〜M-033

## 1. 概要
OS の機能を抽象化したトレイト（インターフェース）と、共通のエラー型・偽実装を持つ crate。`core`・`term`・`ui` はこの crate のトレイトだけを使い、`platform-win32`（M-021〜M-028）が実装を提供する（ADR-001）。単体テストでは偽実装に差し替えて OS の失敗を再現する（00_Module_Common §1.7）。`unsafe` は書かない（`#![forbid(unsafe_code)]`）。

## 2. パッケージ/配置
- **Package**：`ulide-platform`
- **File**：`crates/platform/src/lib.rs`（エラー型・共通型）、`fs.rs`、`watch.rs`、`pty.rs`、`ui.rs`（Window／Renderer／Ime／Clipboard／Dialogs／Display）、`fake/`（偽実装。`feature = "fake"` で公開し、各 crate の dev-dependencies から使う）

## 3. 依存関係 (Dependencies)
- 外部 crate：なし（std のみ）
- 他の crate からの依存：`ulide-core`、`ulide-term`、`ulide-ui`、`ulide-platform-win32`、`ulide-app`

## 4. 公開メソッド/関数定義
### 4.1 トレイト一覧
| トレイト | 主なメソッド | 実装 | 対応 IF |
| -- | -- | -- | -- |
| `Paths` | `data_dir()`、`home_dir()`、`normalize(&Path)` | M-028 | IF-009 §3.1 |
| `FsOps` | `read_file`、`stat`、`write_atomic`、`list_dir`、`create_file`、`create_dir`、`rename`、`delete_permanent`、`delete_file`、`remove_dir`、`append_locked`、`create_lock`、`try_claim_lock` | M-028 | IF-009 |
| `Recycle` | `move_to_recycle(path) -> RecycleOutcome` | M-028 | IF-004 |
| `FsWatch` | `watch(root, recursive, filter)`、`unwatch(id)` | M-027 | IF-002 |
| `Pty` | `spawn(&PtySpec) -> PtyParts`、`PtyControl::{resize, process_count, close}` | M-026 | IF-001 |
| `Clipboard` | `get_text()`、`set_text(&str)` | M-024 | IF-003 |
| `ImeControl` | `set_caret(rect)`、`complete()`、`enable(bool)` | M-023 | IF-005 |
| `Dialogs` | `task(&TaskSpec)`、`pick(&PickSpec)`、`settings(&mut dyn SettingsHandler)` | M-025 | IF-007、SCR-004〜009、011〜014、018 |
| `Window` | `invalidate(rect)`、`set_timer(id, ms)`、`kill_timer(id)`、`set_title`、`set_cursor`、`capture(bool)`、`dpi()`、`client_size()`、`set_dark_titlebar(bool)`、`track_popup_menu(&MenuDef, pt) -> Option<u32>`（オーナードロー：M-029） | M-021 | IF-008 |
| `Renderer` | `prerender(f)`、`paint_frame(dirty, f)`（無効領域を帯に分け、帯ごとに `f(&mut dyn Renderer, 帯の矩形)` を呼んで描き、転送する：M-022 §4.2）、`fill_rect`、`draw_text`、`draw_line`、`text_format`、`layout`、`hit_test_point`、`hit_test_position` | M-022 | — |
| `Display` | `apps_use_light_theme()`、`font_families()`、`font_exists(name)`、`wheel_scroll_lines()` | M-021、M-022 | IF-008 |
| `UiWaker` | `wake()`（UI スレッドを起こす：`PostMessageW(WM_APP_NOTIFY)`） | M-021 | — |
| `Clock` | `now_utc_ms()`（UTC のミリ秒）、`monotonic_ms()` | M-021 | — |
| 関数 `paths_equal(a, b)` | パスの比較（大文字小文字を区別しない。Unicode の単純大文字化で比較する OS 非依存の純関数。`CompareStringOrdinal` と同じ結果になることを M-028 の結合試験で確認） | — | 08 共通 §2.4 |

- 非同期の結果（監視の変更、ターミナルの出力など）は、呼び出し側が渡す `std::sync::mpsc::Sender<T>` に送り、続けて `UiWaker::wake()` を呼ぶ（ADR-005、00_Module_Common §1.6）。

### 4.2 `ErrorKind::from_win32_hint` は持たない
- Win32 エラーコードから `ErrorKind` への変換は `platform-win32` の 1 関数（M-028 §4.10 `map_error`）に置き、この crate は OS のコードの意味を知らない。

### 4.3 偽実装（`fake` モジュール）
| 偽実装 | 内容 |
| -- | -- |
| `FakeFs` | メモリ上のファイルツリー。パスごとに失敗（`ErrorKind`）・遅延・途中失敗（置換段階の失敗）を注入できる。`write_atomic` は「保存前か保存後のどちらか」の不変条件を検査用に記録 |
| `FakeRecycle` | 結果（移動した／移動できない／エラー）を台本どおり返す |
| `FakeWatch` | テストから変更通知を送れる |
| `FakePty` | 出力バイト列を台本どおり返し、入力を記録する。`process_count` を設定できる |
| `FakeClipboard`、`FakeDialogs` | 応答を台本どおり返し、呼び出しを記録（確認ダイアログの順序の検査：BRL-006） |
| `FakeWindow`、`NullRenderer` | タイマー・無効化の記録、描画は何もしない |

## 5. 内部構造 (Struct/Member)
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {               // TBL-004 §2.1
    NotFound, PermissionDenied, Locked, DiskFull, InvalidName, AlreadyExists,
    TooLarge, InvalidEncoding, Format, Spawn, Io, Internal,
}

#[derive(Clone, Debug)]
pub struct PlatformError {
    pub kind: ErrorKind,
    pub code: u32,                  // OS のエラーコード（HRESULT は 32 ビット値のまま）
    pub path: Option<PathBuf>,
}

pub struct FileStat { pub exists: bool, pub is_dir: bool, pub readonly_attr: bool,
                      pub mtime: u64 /* FILETIME */, pub size: u64 }
pub struct Baseline { pub mtime: u64, pub size: u64 }

pub struct FileRead {               // IF-009 §4 開く
    pub bytes: Vec<u8>,             // BOM を含む生バイト列（BOM の判定は M-009）
    pub read_only: bool,            // 属性、または書き込みで開けない（I-19）
    pub baseline: Baseline,
    pub final_path: PathBuf,
}

pub enum SaveOutcome { Saved(Baseline), ExternallyModified(FileStat) }

pub struct DirEntry { pub name: OsString, pub is_dir: bool, pub is_reparse: bool,
                      pub unreadable: bool }

pub enum RecycleOutcome { Recycled, CannotRecycle }   // CannotRecycle → SCR-013

pub enum LockClaim { Claimed(LockHandle), InUse }     // TBL-002 §4

pub trait FsOps: Send + Sync {
    fn read_file(&self, p: &Path, limit: u64, progress: &dyn Fn(u64, u64))
        -> Result<FileRead, PlatformError>;
    fn stat(&self, p: &Path) -> Result<FileStat, PlatformError>;
    fn write_atomic(&self, p: &Path, bytes: &[u8], expected: Option<Baseline>)
        -> Result<SaveOutcome, PlatformError>;
    fn list_dir(&self, p: &Path, chunk: &mut dyn FnMut(Vec<DirEntry>))
        -> Result<(), PlatformError>;
    fn create_file(&self, p: &Path) -> Result<(), PlatformError>;
    fn create_dir(&self, p: &Path) -> Result<(), PlatformError>;
    fn rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError>;
    fn delete_permanent(&self, p: &Path) -> Result<(), PlatformError>;
    fn delete_file(&self, p: &Path) -> Result<(), PlatformError>;
    fn remove_dir(&self, p: &Path) -> Result<(), PlatformError>;
    fn append_locked(&self, p: &Path, rotate: &dyn Fn(u64) -> bool, rotated: &Path,
                     line: &[u8], mutex: &str, wait_ms: u32) -> Result<(), PlatformError>;
    fn create_lock(&self, p: &Path, content: &[u8]) -> Result<LockHandle, PlatformError>;
    fn try_claim_lock(&self, p: &Path) -> Result<LockClaim, PlatformError>;
}

pub struct PtySpec { pub shell: String, pub cwd: PathBuf, pub cols: u16, pub rows: u16 }
pub struct PtyParts {
    pub reader: Box<dyn std::io::Read + Send>,
    pub writer: Box<dyn std::io::Write + Send>,
    pub control: Box<dyn PtyControl>,
}
pub trait PtyControl: Send {
    fn resize(&self, cols: u16, rows: u16) -> Result<(), PlatformError>;
    fn process_count(&self) -> u32;            // ジョブ内のプロセス数（シェルを含む）
    fn child_names(&self, max: usize) -> Vec<String>;   // S-40
    fn close(&mut self, wait_ms: u32) -> CloseResult;   // Exited / ForceKilled
    fn exit_code(&self) -> Option<u32>;
}

pub enum TaskIcon { Info, Warning, Error }
pub struct TaskSpec { pub icon: TaskIcon, pub main: String, pub content: String,
                      pub expanded: Option<String>, pub buttons: Vec<(u32, String)>,
                      pub default: u32, pub on_cancel: Option<u32> }
pub enum PickKind { OpenFile, OpenFolder, SaveFile }
pub struct PickSpec { pub kind: PickKind, pub title: String, pub initial_folder: Option<PathBuf>,
                      pub file_name: Option<String>, pub types: Vec<(String, String)> }
pub enum PickResult { Selected(PathBuf), Cancelled }
```

## 6. エラーハンドリング
- すべての失敗は `PlatformError` で返す。利用者の取り消しはエラーにせず `PickResult::Cancelled` 等で返す（08 共通 §2.3）。
- トレイトのメソッドはパニックしない契約とする。実装側でパニックが起きた場合は呼び出し側（M-003）の `catch_unwind` で `Internal` に変換される。
