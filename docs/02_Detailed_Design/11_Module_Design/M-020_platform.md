# M-020 platform

← ADR-001、ADR-005、CON-007、IF-001、IF-002、IF-003、IF-004、IF-005、IF-007、IF-008、IF-009、SCR-019、TBL-004 §2.1、08 共通 §2.3 ／ → 実装 [M-021](M-021_win32_window.md)〜[M-028](M-028_win32_fs.md)、利用 M-009、M-011、M-013、M-014、M-015、M-019、M-029〜M-033

## 1. 概要
OS の機能を抽象化したトレイト（インターフェース）と、共通のエラー型・偽実装を持つ crate。`core`・`term`・`ui` はこの crate のトレイトだけを使い、`platform-win32`（M-021〜M-028）が実装を提供する（ADR-001）。単体テストでは偽実装に差し替えて OS の失敗を再現する（00_Module_Common §1.7）。`unsafe` は書かない（`#![forbid(unsafe_code)]`）。
- 単位 #12 の注記（specs/013-integrated-terminal、A-021、A-022）：`pty` モジュールを足す（`PtySpec`・`SpawnInfo`・`PtyEnd`／`EndReason`・`PtySink`・`PtyControl`・`Pty: Send + Sync`。§の `PtyParts { reader, writer, control }` の代わり）。`TextShaper::shape_grid_line`（セルの格子にそろえた整形）、`layout_owner::TERMINAL = 0x04`（`terminal_owner(n)`）、`Paths::home_dir`（既定 `None`、Win32 は `%USERPROFILE%`）、測定用の `WindowHandler::probe_terminal`・`perf_term` と `TerminalProbe`（行は FNV-1a のハッシュだけ：FR-040）を足す。
- 単位 #13 の注記（specs/014-settings-theme-font、A-012、R-08）：`FontRole::Terminal` を足す（ターミナルは自前のフォントの枠を持つ）。`Window::set_fonts(&FontConfig)`、`Display::font_exists`・`font_families` を実装する。文字列のキャッシュは既存の予算の中で Ui 1 MB／Editor 384 KB／Terminal 128 KB に分ける。フォントの代替は Cascadia Mono → Consolas。

- 単位 #20 の注記（specs/020-terminal-window、R-02・R-03、data-model §2）：`launch` モジュールを足す。`WindowLauncher: Send + Sync`（`open_terminal_window(cwd: PathBuf, done: Box<dyn FnOnce(Result<(), PlatformError>) + Send>)`。待たずに戻り、結果は別のスレッドから `done` へ 1 回だけ）と、専用ウィンドウを示す引数名の定数 `TERMINAL_WINDOW_ARG = "--terminal-window"`（起動する側 M-026 と受け取る側 M-001 で共有する）。偽実装は `FakeLauncher`（依頼されたフォルダを記録し、設定した失敗かその場の成功を返す）。

## 2. パッケージ/配置
- **Package**：`ulide-platform`
- **File**：`crates/platform/src/lib.rs`（エラー型・共通型）、`fs.rs`、`watch.rs`、`pty.rs`、`launch.rs`（新しいターミナルウィンドウの起動：単位 #20）、`ui.rs`（Window／Renderer／Ime／Clipboard／Dialogs／Display）、`fake/`（偽実装。`feature = "fake"` で公開し、各 crate の dev-dependencies から使う）

## 3. 依存関係 (Dependencies)
- 外部 crate：なし（std のみ）
- 他の crate からの依存：`ulide-core`、`ulide-term`、`ulide-ui`、`ulide-platform-win32`、`ulide-app`

## 4. 公開メソッド/関数定義
### 4.1 トレイト一覧

`FsWatch` は `WatchSink` に通知を渡す。テストでは、登録と通知を独立に操作できる `FakeWatch` を使う。保存の一時名（`.tmp-`＋16進数字8桁）は `is_atomic_temp_name` で判定し、監視側で捨てる（R-10）。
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
- 実装の注記（単位 #1：A-017）：`WindowHandler`（と `Window`・`Renderer`・`Display`）は本 crate の `ui` モジュールに置く。ハンドラーの各メソッドは `win: &dyn Window` を引数で受け取る（`ulide-ui` が `ulide-platform-win32` に依存しないため）。
- 実装の注記（単位 #1）：`Renderer::stroke_rect` は矩形の内側に枠を引く（矩形の外へはみ出さない）。
- 実装の注記（単位 #2）：`ui` モジュールに次を追加した（既定の実装付きで後方互換）。
  - `TextShaper`（`font_metrics`・`shape_line`・`measure`。`shape_line` はクラスタ境界の x の列 `stops` を返し、ui は `stops` だけで当たり判定・選択の矩形を求める：A-019）。`Window::shaper()` で描画の外からも使う。レイアウトの参照は `LayoutHandle { key, font, text }`（消えていたら `text` から作り直す。キャッシュは UI 文字列 1 MB・Editor 文字列 0.5 MB・行 2.5 MB に分けた古い順の破棄：A-022）。
  - `Window`：`set_timer`／`kill_timer`、`double_click_ms`／`double_click_size`、`wheel_scroll_lines`（いずれも既定の実装付き）。`MouseKind::Wheel { delta, horizontal }`、`MouseEvent.time_ms`、`CursorShape::IBeam`、`FontRole::Editor`。
  - `Renderer::draw_shaped(line, origin, default, runs)`：`runs`（色の範囲）は単位 #6 まで無視する（A-023）。
  - `WindowHandler`：`char_input`・`dpi_changed`・`timer`・`capture_lost`・`probe(line)`（既定は何もしない。`probe` は測定時だけ：A-019、A-021、A-022）。
- 実装の注記（単位 #3）：`ui` モジュールに次を追加した（既定の実装付き）。
  - `Window::request_dialog`：ダイアログの表示を後回しにして 1 件ずつ実行する（FIFO：M-021 §4.4）。結果は `WindowHandler::dialog_done` で受ける。非同期の結果の通知は `WindowHandler::notified`、起こす側は `Window::waker`（`UiWaker`）。
  - 測定用：`Window::signal_opened`（最初の描画後に `.opened` を出す）、`mark_load_done`（読み込み完了の時刻の記録）、`WindowHandler::probe_doc`（`DocProbe` を返す。測定時だけ呼ばれる）。
- 実装の注記（単位 #4：specs/004-tab-management）：`ui` モジュールに次を追加した（既定の実装付き）。
  - `MouseKind::Leave`・`Hover`、`Window::track_mouse(hover)`（既定は何もしない：M-021 §4.4）、`TextShaper::forget_owner(owner)`（既定は何もしない。タブを閉じたとき、そのタブの本文の owner を捨てる：A-019）、`WindowHandler::probe_tabs()`（測定時だけ）。
  - `LayoutKey.owner` の割り当て表は `ulide_platform::ui::layout_owner` に置く（A-017）。下位 8 ビット＝種別：0x01 本文 `(n<<8)|1`（n はタブ番号を 1..=0xFF_FFFE に折り返した値）、0x02 行番号、0x03 IME の変換中の行（単位 #5）。0xFFFF_FF00 以降は UI の入力欄用（0xFFFF_FF01 検索、0xFFFF_FF02 置換：単位 #7）。
- 実装の注記（単位 #5：specs/005-clipboard-ime）：`ui` モジュールに次を追加した（既定の実装付き）。
  - `Window::clipboard() -> &dyn Clipboard`・`Window::ime() -> &dyn ImeControl`（上表の `Clipboard`／`ImeControl` を `Window` から取り出す形に具体化：R-02、R-10）。
  - 型 `Clause { range, target }`・`Composition { text, clauses, cursor }`・`ImeEvent { Composition, Commit, End }`。`WindowHandler::ime(win, ev)`、`ime_char_rect(byte) -> Option<RectDip>`（保持した整形結果を引くだけで再整形しない）、`focus_changed(win, focused)`（false の前に platform が変換中の文字列を確定済み：M-021 §4.3）。測定用に `EditorProbe.ime`（変換中の文字列のハッシュと長さだけ：A-017）。
- 単位 #11 の注記（specs/011-recovery-errlog、R-05、R-07、R-13、R-17、A-021、A-023、A-027）：
  - `FsOps::write_atomic_parts(p, parts: &[&[u8]]) -> Result<(), PlatformError>` を足す（`expected` なしの原子的置換。rope のチャンクを連結せずに渡すため）。既定の実装は部分を連結して `write_atomic` に落とす。**実装では本体を `write_atomic_stream(p, parts: &mut dyn Iterator<Item = &[u8]>) -> Result<(), PlatformError>` にし**（既定の実装は連結して `write_atomic(p, &all, None)`。Win32 と `FakeFs` は上書きする）、`write_atomic_parts` はこれに `parts.iter().copied()` を渡すだけの提供メソッドにした（rope のチャンクを `Vec<&[u8]>` に集めずに渡すため。10 MB の退避で PWS の増加 +0.48 MB → +0.01 MB：単位 #11 の deviations.md #25）。`FsOps` の `create_lock`・`try_claim_lock`・`append_locked` は既定の実装つき（未対応エラー）。
  - `LockClaim` に `Missing` を足した（`Claimed(LockHandle)`・`InUse`・`Missing`）。ロックのファイルが無いときは作らずに `Missing` を返す（M-028 §4.7）。
  - `Clock` は上表の `now_utc_ms()`・`monotonic_ms()` ではなく、`ulide_platform::clock::Clock { now_unix_ms(), local_parts(unix_ms) -> DateParts }`（`clock.rs`。std のみ）。既定の `UtcClock`（現地時刻は UTC のまま。テスト用）と、platform-win32 の `FileTimeToLocalFileTime` による実装。暦の計算（1970〜9999 年）は自前で、FILETIME（100 ns）の ISO 8601 UTC（7 桁の小数）の変換も持つ（`disk_mtime`：TBL-002 §2.3）。退避日時の表示（SCR-007）に使う。
  - `Paths::data_dir() -> Option<PathBuf>` の実装は `LOCALAPPDATA` を先に使う（M-028 §4.1）。偽実装 `FakeFs`・`FakePaths` は任意のフォルダを返せる。
  - `WindowHandler`（既定は何もしない）に `session_ending(win)`（`WM_QUERYENDSESSION`：未保存の退避を済ませる機会。M-014 §4.9）・`perf_fault(win, kind)`（測定時だけ。`WM_APP + 0x54`：M-021）・`probe_recovery()`・`probe_errlog()`（測定時だけ。probe の JSON に `recovery`・`errlog` を足す。**`Some` のときだけ出力**する）を足した。偽実装 `FakeFs` は書き込み先ごとの失敗の注入と `write_atomic_parts`・`append_locked` の記録を持つ。
  - タイマー番号 4 ＝退避（`TIMER_SNAPSHOT`）。
- 単位 #9 では `Recycle::move_to_recycle` と、`FsOps` の `create_file`・`create_dir`・`rename`・`delete_permanent` を追加した。ワーカーが正規化済みパスを渡す。`FsOps` の追加メソッドの既定の結果は未対応エラー（IF-004、IF-009 §3.5）。

### 4.2 `ErrorKind::from_win32_hint` は持たない
- Win32 エラーコードから `ErrorKind` への変換は `platform-win32` の 1 関数（M-028 §4.10 `map_error`）に置き、この crate は OS のコードの意味を知らない。

### 4.3 偽実装（`fake` モジュール）
| 偽実装 | 内容 |
| -- | -- |
| `FakeFs` | メモリ上のファイルツリー。パスごとに失敗（`ErrorKind`）・遅延・途中失敗（置換段階の失敗）を注入できる。`write_atomic` は「保存前か保存後のどちらか」の不変条件を検査用に記録 |
| `FakeRecycle` | 結果（移動した／移動できない／エラー）を台本どおり返す |
| `FakeWatch` | テストから変更通知を送れる |
| `FakePty` | 出力バイト列を台本どおり返し、入力を記録する。`process_count` を設定できる |
| `FakeLauncher` | 新しいターミナルウィンドウの依頼（フォルダ）を記録し、設定した失敗かその場の成功を返す（単位 #20） |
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

- 実装の注記（単位 #3）：`PlatformError` に `backup: Option<PathBuf>` を加えた（保存の後始末でバックアップを戻せなかった場合のパス：M-028 §4.3。PO 判断 2026-11-29 でバックアップを作らなくなったため常に `None`）。`TaskSpec` に `title` を加えた（`platform-win32` が ui の文言に依存しないため）。
- 実装の注記（単位 #3）：`FsOps` にはこの単位で使う 3 メソッド（`read_file`・`stat`・`write_atomic`）だけを置き、残りは使う単位で足す（R-03、R-07）。上の定義は完成形。

- 単位 #8 の注記（specs/008-workspace-file-tree、R-02、R-14）：`DirEntry { name, is_dir, is_reparse }`（`unreadable` は持たない：子の読み取り不可は展開時の `PermissionDenied`）、`FsOps::list_dir(path, chunk)`（5,000 件ごと）、`Window::mark_perf(PerfMark)`（既定は何もしない）、`WindowHandler::probe_tree`／`probe_quick_open` を足した。
- 単位 #9 の `FakeRecycle` は指定された `RecycleOutcome` または `PlatformError` を返し、呼び出しを記録する。名前入力の描画には `layout_owner::TREE_NAME_INPUT = 0xFFFF_FF04` を割り当てる。

## 6. エラーハンドリング
- すべての失敗は `PlatformError` で返す。利用者の取り消しはエラーにせず `PickResult::Cancelled` 等で返す（08 共通 §2.3）。
- トレイトのメソッドはパニックしない契約とする。実装側でパニックが起きた場合は呼び出し側（M-003）の `catch_unwind` で `Internal` に変換される。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #1（001-app-shell-skeleton）の実装に合わせて具体化を注記（ui モジュールの置き場所 A-017、stroke_rect） | — |
| 1.2 | 2026-11-28 | 単位 #2 の実装に合わせた注記（TextShaper・タイマー・ホイール・draw_shaped・WindowHandler の追加） | — |
| 1.3 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（request_dialog・dialog_done・notified・waker、probe_doc、PlatformError.backup、FsOps の範囲、TaskSpec.title） | — |
| 1.4 | 2026-11-29 | 単位 #5（specs/005-clipboard-ime）の実装に合わせて注記（`Window::clipboard()`／`ime()`、`WindowHandler::ime`／`ime_char_rect`／`focus_changed`、Clause／Composition／ImeEvent、`EditorProbe.ime`） | — |
| 1.5 | 2026-11-30 | 単位 #6（specs/006-syntax-highlight）の実装に合わせて注記：`Window::input_pending()`（既定 false。win32 は `GetQueueStatus(QS_INPUT)` の上位 16 ビット）、`ColorRun` の意味（表示用テキストの UTF-8 範囲・昇順・重ならない）、`EditorProbe.syntax: SyntaxProbe { rust, pending }`、偽実装の `FakeWindow.input_pending`・`DrawOp::DrawShaped.runs`、タイマー番号 3＝続きの構文解析 | — |
| 1.6 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（`FsOps::write_atomic_parts` A-021・`write_atomic_stream` deviations.md #25、`LockClaim::Missing` A-027、`Clock`（`now_unix_ms`・`local_parts`）、`WindowHandler` の `session_ending`・`perf_fault`・`probe_recovery`・`probe_errlog`、タイマー番号 4＝退避） | — |
| 1.7 | 2026-12-03 | 単位 #12：`pty` モジュール・`shape_grid_line`・`layout_owner::TERMINAL`・`home_dir`・`TerminalProbe`（A-021・A-022） | — |
| 1.8 | 2026-12-03 | 単位 #13（specs/014-settings-theme-font）の実装に合わせて注記（`FontRole::Terminal`・`set_fonts`・`Display::font_exists`／`font_families`・キャッシュの分割） | — |
| 1.9 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：`launch` モジュール（`WindowLauncher`、`TERMINAL_WINDOW_ARG`）と `FakeLauncher` | PO（2026-12-08、specs/020 の承認） |
