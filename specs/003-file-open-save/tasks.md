---
description: "Task list for 003-file-open-save（ファイルの新規・開く・保存と文字コードの維持）"
---

# Tasks: ファイルの新規・開く・保存と文字コードの維持

**Input**: Design documents from `specs/003-file-open-save/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1（`specs/001-app-shell-skeleton/tasks.md`）と単位 #2（`specs/002-text-editing-basics/tasks.md`）の全タスクが完了していること**。ただし Phase 2 の「先に作れるもの」（core の `count_eols`・`CoreError`、platform の `fs.rs` の型、platform-win32 の `atomic_save`・`map_error`）は単位 #2 と並行してよい。

**Tests**: 含める。憲章 原則 IV と NFR-019（BRL-001・002・003 の決定表の全条件列）、spec SC-005 が要求している。表駆動テストの正は [contracts/core-fileio.md](contracts/core-fileio.md)（L01〜L20、N01〜N12、S01〜S17、P01〜P05、F01〜F24）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ EditorProbe ＋ ファイルのハッシュ）で確かめる。

**Organization**: ユーザーストーリー（US1＝開いて編集し上書き保存、US2＝開けないファイルを断る、US3＝新規作成と別名保存、US4＝文字コード・改行の維持、US5＝保存の安全性、US6＝読み取り専用、US7＝大きなファイルの読み込み中の応答）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` と `ulide-perf` だけ。`ulide-core` は `ulide-platform`（トレイト）以外の OS・GUI に依存しない（R-02）。
- 単位 #1・#2 の既存の契約は変えない。トレイトへの追加はデフォルト実装付き（contracts/platform-fs-dialogs.md）。既存テストが通ることを毎回確かめる。
- UI スレッドでファイルの読み書き・存在確認をしない（ワーカーへ）。起動時・アイドル時にスレッド・COM・シェルを初期化しない（原則 III）。
- ファイルの内容をエラー表示・ログ・測定記録・probe に含めない（原則 V）。文言は `crates/ui/src/messages.rs` に置く。
- ファイルを開く・保存する経路で `ShellExecute*`・`CreateProcess*`・関連付け起動を使わない（FR-068）。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US7

---

## Phase 1: Setup（feature・依存・遅延ロードの確認）

**Purpose**: crate の依存と `windows` の feature の追加、遅延ロードの成立の確認（research R-02、R-09）

- [X] T001 `crates/core/Cargo.toml` に `ulide-platform = { workspace = true }` を、dev-dependencies に `ulide-platform = { workspace = true, features = ["fake"] }` を追加し、ルート `Cargo.toml` の `[workspace.dependencies]` に `ulide-core` が無ければ追加する。`cargo tree -p ulide-core -e normal` に `windows` が現れないことを確認する（原則 IV）
- [X] T002 [P] `crates/platform-win32/Cargo.toml` の `windows` の feature に `Win32_Storage_FileSystem`、`Win32_System_Com`、`Win32_UI_Shell`、`Win32_UI_Shell_Common`、`Win32_UI_Controls`、`Win32_Security_Cryptography`、`Win32_Globalization`、`Win32_System_IO` を追加する（contracts/platform-fs-dialogs.md §6。新しい crate は増やさない：A-013）
- [X] T003 `crates/app/build.rs` に `cargo:rustc-link-arg-bin=ulide=/DELAYLOAD:ole32.dll`・`shell32.dll`・`comctl32.dll`・`bcrypt.dll` と `delayimp.lib` を追加し、Release ビルドで `dumpbin /imports target/release/ulide.exe`（VS の開発者コマンドプロンプト）を実行して 4 つが遅延インポート側だけにあることを確認する。`raw-dylib` で効かない場合は A-014 の方式（`crates/platform-win32/src/delay.rs` に `LoadLibraryExW(LOAD_LIBRARY_SEARCH_SYSTEM32)`＋`GetProcAddress` で `CoInitializeEx`・`CoCreateInstance`・`CoTaskMemFree`・`SHCreateItemFromParsingName`・`TaskDialogIndirect`・`BCryptGenRandom` を初回に解決）に切り替え、結果を `specs/003-file-open-save/e2e-report.md` の冒頭に記録する（R-09）

---

## Phase 2: Foundational（型・OS 抽象・ワーカー・ダイアログ・流れの骨組み）

**Purpose**: すべてのストーリーが使う fs の型とトレイト、ダイアログの後回し実行、ワーカー、`Tab`、`FileFlow` の骨組み、表示の土台

**⚠️ CRITICAL**: この Phase の完了まで、ユーザーストーリーの作業を始めない

### platform（OS 抽象：contracts/platform-fs-dialogs.md §1〜§4）

- [X] T004 [P] `crates/platform/src/fs.rs` を新設し、`FileStat`・`Baseline`・`FileRead`・`SaveOutcome`（data-model §1）とトレイト `FsOps`（`read_file`・`stat`・`write_atomic` のみ：R-03）・`Paths`（`normalize`・`same_path`）を定義し、`crates/platform/src/lib.rs` で `pub mod fs;` と `PlatformError` に `backup: Option<PathBuf>` を追加する（既存の生成箇所は `backup: None`）
- [X] T005 `crates/platform/src/fake.rs` に `FakeFs`（`Mutex` で保護したメモリ上のファイル：内容・`readonly_attr`・`deny_read`・`deny_write`・`locked`・`is_dir`・`mtime`。パスごとの `ErrorKind` の注入、`read_file` の 1 MiB ごとの `progress`、`write_atomic` の「保存前 or 保存後」の記録と `expected` の比較）と `FakePaths`（`same_path` は ASCII の大小文字を無視して比較）を追加する（T004 に依存）
- [X] T006 [P] `crates/platform/src/ui.rs` に `TaskIcon`・`TaskSpec`・`PickKind`・`PickSpec`・`PickResult`（M-020 §5）、`DialogRequest`・`DialogResult`、トレイト `UiWaker`、`Window::request_dialog`・`Window::waker`・`Window::signal_opened`、`WindowHandler::dialog_done`・`WindowHandler::notified`（すべてデフォルト実装付き）を追加する（contracts/platform-fs-dialogs.md §2〜§4）
- [X] T007 `crates/platform/src/fake.rs` の `FakeWindow` に `request_dialog` の記録（`Vec<DialogRequest>`）、`waker()`（呼ばれた回数を数える `FakeWaker`）、`signal_opened` の記録を追加する（T006 に依存）

### platform-win32（エラー・パス・ダイアログ・通知）

- [X] T008 [P] `crates/platform-win32/src/error.rs` に `map_error(code: u32, path: Option<&Path>) -> PlatformError` を実装する（R-11 の対応表。`HRESULT` の `FACILITY_WIN32` は下位 16 ビット）と、各コードの表駆動テスト（`ERROR_SHARING_VIOLATION`→Locked、`ERROR_ACCESS_DENIED`→PermissionDenied、`ERROR_DISK_FULL`→DiskFull、`ERROR_FILE_NOT_FOUND`→NotFound、`ERROR_FILE_EXISTS`→AlreadyExists、不明→Io）
- [X] T009 [P] `crates/platform-win32/src/paths.rs` に `Win32Paths`（`normalize`：`GetFullPathNameW` → `\\.\` や予約名（CON、NUL、COM1 等）を含む要素は `InvalidName` → 260 文字以上は `\\?\`／`\\?\UNC\` を付ける。`same_path`：`CompareStringOrdinal(…, TRUE)`）を実装し、予約名・長いパス・UNC のテストを書く（R-14、M-028 §4.1）
- [X] T010 `crates/platform-win32/src/dialogs.rs` に M-025 の `task(&TaskSpec) -> u32`（`TaskDialogIndirect`、`TDF_POSITION_RELATIVE_TO_WINDOW`、`on_cancel` があれば `TDF_ALLOW_DIALOG_CANCELLATION`、`IDCANCEL` → `on_cancel`、失敗時は `MessageBoxW` への縮退：M-025 §6）と `pick(&PickSpec) -> Result<PickResult, PlatformError>`（`CoCreateInstance(CLSID_FileOpenDialog／FileSaveDialog)`、`GetOptions` に `FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT`、Open は `FOS_FILEMUSTEXIST`、Save は `FOS_OVERWRITEPROMPT` を外す、`SetTitle`・`SetFileTypes`・`SetFolder`（`SHCreateItemFromParsingName` 失敗時は省略）・`SetFileName`、`SetClientGuid`・`SetDefaultExtension` は呼ばない、`ERROR_CANCELLED` → `Cancelled`、`GetDisplayName(SIGDN_FILESYSPATH)` → `CoTaskMemFree`）を実装する。COM は初回だけ `CoInitializeEx(COINIT_APARTMENTTHREADED)`（I-04）（T002・T003 に依存）
- [X] T011 `crates/platform-win32/src/window.rs` に、`request_dialog` の待ち行列（`RefCell<VecDeque<DialogRequest>>`）を各メッセージ処理でハンドラーから戻った直後に 1 件ずつ実行して `handler.dialog_done(tag, result)` を呼ぶ処理（単位 #1 の `popup_menu` の後回しと同じ場所：R-07）、`WM_APP_NOTIFY`（`WM_APP + 0x01`）→ `handler.notified`、`waker()`（`HWND` を持つ `Send + Sync` の `Win32Waker`、`PostMessageW` の失敗は無視）、`signal_opened`（次の `EndPaint` の直後に `<ULIDE_PERF_READY>.opened` を `SetEvent`。変数が無ければ何もしない）を実装する（T006・T010 に依存）

### core（型・Tab・Undo の状態番号）

- [X] T012 [P] `crates/core/src/error.rs` に `CoreError`（`Platform(PlatformError)`、`TooLarge { size }`、`InvalidEncoding`、`Conflict`、`Cancelled`、`Internal`。`From<PlatformError>`、`Display` は手書き：M-02）を作り、`crates/core/src/lib.rs` に `pub mod error; pub mod fileio; pub mod tabs;` を追加する
- [X] T013 `crates/core/src/undo.rs` に `Op.id`・`next_id`・`base_id`・`state_id()`（data-model §3、R-10）を追加し、`#[cfg(test)]` に「編集 → state_id が変わる」「Undo で前の値に戻る」「Redo で戻る」「上限超過で先頭を捨てた後、全部 Undo しても初期値（0）に戻らない」「`clear` 後は以前のどの値とも違う」を表駆動で書く（単位 #2 の undo.rs に依存）
- [X] T014 [P] `crates/core/src/buffer.rs` に `Buffer::bom()` と `BufferSnapshot::to_bytes()`（BOM なら `EF BB BF` ＋ rope のチャンクを順に連結、`Vec::with_capacity(len + 3)`）を、`crates/core/src/editor.rs` に `EditorState::from_loaded(buffer, read_only)` を追加する（M-004 §4.6、単位 #2 の型に依存）
- [X] T015 `crates/core/src/tabs.rs` に `UntitledCounter`、`Tab`（`new_untitled`・`from_loaded`・`on_saved`・`display`）、`TabDisplay`（`name`・`is_dirty`・`is_pristine`・`read_only`・`title`・`encoding_label`・`eol_label`）を data-model §4 のとおり実装し、表示値の表駆動テスト（無題-n、未保存の ●、BOM の表示、`EolSummary` の 5 通りの表示）を書く（T013・T014 に依存）

### app（ワーカー・流れ・controller への接続）

- [X] T016 `crates/app/src/workers.rs` に M-003 の `Workers`（`Lane::Io`／`Scan`、レーンごとに最初の `submit` でスレッドを作る、スタック 256 KiB、名前 `ulide-worker-io`、`catch_unwind` → `CoreError::Internal`、`Notify` を `mpsc` で送って `UiWaker::wake`、`cancel(req)` は `Arc<AtomicBool>`、`shutdown` は最大 1 秒待つ）と `Job`・`Notify`（data-model §7：`Load`・`Save`・`Stat`）を実装し、`#[cfg(test)]` で「submit 前はスレッドが無い」「パニックは Internal になる」「cancel 済みの Load は Cancelled」を確かめる（R-06）
- [X] T017 `crates/app/src/file_flow.rs` に `FileFlow` の状態（data-model §6.1）、`FlowIn`・`Effect`・`DialogTag`・`AfterSave`・`Replace` の型と、`fn step(&mut self, doc: &TabSummary, input: FlowIn) -> Vec<Effect>` の雛形（すべての入力で空の `Vec`）を作る。`TabSummary` は `is_dirty`・`is_pristine`・`path`・`final_path`・`read_only` だけを持つ（FileFlow が `Tab` 全体に触れないように）
- [X] T018 `crates/app/src/controller.rs` の `AppState` の `editor: EditorState` を `doc: Tab`（`Tab::new_untitled(untitled.take(), Eol::Lf)`）と `untitled: UntitledCounter`・`flow: FileFlow`・`workers: Workers`・`fs: Arc<dyn FsOps>`・`paths: Arc<dyn Paths>` に置き換え、単位 #2 の `doc.editor` への参照を付け替える。`notified`（チャネルを空になるまで処理、8 ms を超えたら残りのために `wake`：M-16）・`dialog_done`・`Effect` の実行関数（`ShowPick`／`ShowTask` → `request_dialog`、`Submit*` → `workers.submit`、`Replace*` → `doc` の置き換えと `EditorView` のスクロール・キャッシュの初期化、`ApplySaved` → `doc.on_saved`、`ShowError` → messages で `TaskSpec`、`SetNotice`、`SignalOpened` → `signal_opened`）を作る（T011・T015・T016・T017 に依存）
- [X] T019 [P] `crates/ui/src/messages.rs` に E-101〜E-104・E-901・C-004〜C-006・I-002・I-006・I-009 の文言（00_Screen_Common §3.2）、`ErrorKind` → 原因文（§3.2.3）、`fn error_task(err: &CoreError, name: &str) -> TaskSpec`（主文・原因・補足、詳細「コード: E-xxx ／ 種別: {kind} ／ OS エラー: 0x{code:08X}」、`backup` があれば「元のファイルは {バックアップ名} に残っています。」）、`fn confirm_task(id: ConfirmId, name: &str, path: Option<&Path>) -> TaskSpec`（ボタン ID とアクセスキー、既定ボタン、`on_cancel`：M-025 §4.1 の表）を追加し、各メッセージの文言のテストを書く（ファイルの内容を受け取る引数を持たない）
- [X] T020 `crates/ui/src/command.rs` の `is_available()` に `FileNew`・`FileOpen`・`FileSave`・`FileSaveAs` を加え（メニュー［ファイル］の 4 項目が選べる：FR-031）、keymap の Ctrl+N／Ctrl+O／Ctrl+S／Ctrl+Shift+S が controller の `FlowIn::CmdNew／CmdOpen／CmdSave／CmdSaveAs` に届くことを `FakeWindow` のテストで確かめる
- [X] T021 `crates/ui/src/shell.rs` のステータスバーに、右から「カーソル位置（単位 #2）→ 文字コード → 改行コード → `● 未保存` → `読み取り専用`」と左端の通知（`Notice`）を描き、`set_status_doc(StatusDoc)`・`set_notice(Option<Notice>)` は前回と違う項目の矩形だけを無効化する。タブバーのタブに `doc` の表示名を描き、タイトルは `TabDisplay.title` が変わったときだけ `set_title` する（R-12、FR-027、FR-028）。`RecordingRenderer` で描画命令と無効化範囲のテストを書く

**Checkpoint**: `cargo test --workspace` が通り、IDE は単位 #2 と同じく起動・編集でき、メニュー［ファイル］の 4 項目が選べる（まだ何も起きない）

---

## Phase 3: User Story 1 - ファイルを開いて編集し、上書き保存する (Priority: P1) 🎯 MVP

**Goal**: Ctrl+O で選んだ UTF-8 のファイルを開き、編集して Ctrl+S で上書き保存できる。未保存の表示が付き、保存で消える

**Independent Test**: Release ビルドで Ctrl+O → パスを入力 → Enter で開き、1 文字入力 → Ctrl+S。ディスクのハッシュが期待値、probe の `dirty` が true → false

### Tests for User Story 1

- [X] T022 [P] [US1] `crates/core/src/fileio.rs` の `#[cfg(test)]` に L13・L15・L18（`FakeFs`）と P03 を書き、失敗することを確認する（contracts/core-fileio.md §2・§5.1）
- [X] T023 [P] [US1] `crates/app/src/file_flow.rs` の `#[cfg(test)]` に F01・F02・F03・F24 を書く（`Effect` の列を比べる）
- [X] T024 [P] [US1] `crates/platform-win32/src/fs/atomic.rs` の `#[cfg(test)]` に `ScriptedSteps`（メモリ上のフォルダ、段階ごとの失敗の注入、不変条件の検査）と S01・S02 を書く

### Implementation for User Story 1

- [X] T025 [US1] `crates/core/src/fileio.rs` に `OPEN_SIZE_LIMIT`・`Loaded`・`count_eols`（1 回の走査で `\n` を数え、直前が `\r` なら CRLF：R-04）・`load`（`read_file` → `cancel` の確認 → NUL の検査（`contains(&0)`）→ BOM なら `drain(..3)` → `String::from_utf8` → `count_eols` → `Buffer::from_loaded` → `Vec` の解放）を M-009 §4.1 のとおり実装し、T022 の L13・L15・L18 を通す
- [X] T026 [US1] `crates/core/src/fileio.rs` に `SaveTarget`・`SaveDecision`・`SaveJob`・`plan_save`（data-model §5.3 の表。`Ready` の前に `editor.undo.seal()`、`state_id` を `SaveJob` に入れる）・`save`（`snapshot.to_bytes()` → `write_atomic` → `SaveOutcome`）を実装し、P03 を通す
- [X] T027 [US1] `crates/platform-win32/src/fs.rs` に `Win32Fs::read_file`（IF-009 §3.2：`CreateFileW(GENERIC_READ, 共有すべて, OPEN_EXISTING, FILE_FLAG_SEQUENTIAL_SCAN)` → `GetFileSizeEx` → `Vec::with_capacity` に 1 MiB ずつ `ReadFile` → 読めた量とサイズが違えば最大 3 回やり直し → `GetFileInformationByHandle` で `Baseline` → `GetFinalPathNameByHandleW(FILE_NAME_NORMALIZED)` で `final_path`。読み取り専用の判定は US6 で足すので、ここでは属性だけ）と `stat`（`GetFileAttributesExW`、無ければ `exists=false`）を実装する（M-028 §4.2、§4.9）
- [X] T028 [US1] `crates/platform-win32/src/fs/atomic.rs` に `AtomicSteps` トレイト（`resolve_final`・`current_stat`・`create_temp`・`write_all`・`flush`・`close`・`replace`・`move_new`・`delete`・`random8`）と、成功経路の `atomic_save`（既存あり → 一時ファイル → 書き込み → flush → `replace`（バックアップ名を渡す）→ バックアップの削除 / 既存なし → `move_new`）を実装し、`crates/platform-win32/src/fs/win32_steps.rs` に Win32 実装（`CreateFileW(GENERIC_WRITE, 0, CREATE_NEW, FILE_ATTRIBUTE_NORMAL)`、`WriteFile` の続き書き、`FlushFileBuffers`、`ReplaceFileW(…, REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS)`、`MoveFileExW(MOVEFILE_WRITE_THROUGH)`、`BCryptGenRandom` 4 バイト → 16 進 8 桁）を置いて `Win32Fs::write_atomic` から呼ぶ。S01・S02 を通す（R-05、IF-009 §3.3）
- [X] T029 [US1] `crates/app/src/file_flow.rs` に開く・上書き保存の流れ（`CmdOpen` → `ShowPick(open)`、`Picked(p)` → 同じファイルなら何もしない（`same_path` で `path`／`final_path` と比較）→ `SubmitLoad`、`Loaded(ok)` → pristine／保存済みなら `ReplaceWithLoaded`、`CmdSave` → `plan_save` → `SubmitSave`、`Saved(ok Saved)` → `ApplySaved`、`OpenFrom::Perf` は `SignalOpened`）を実装し、F01〜F03・F24 を通す。`PickSpec` は SCR-015 §2（タイトル「ファイルを開く」、種類 3 つ、初期フォルダは文書のフォルダ）
- [X] T030 [US1] `crates/app/src/controller.rs` で `ReplaceWithLoaded` の後にエディタの表示（先頭行 0、カーソル 0、横スクロール 0、LineCache を空に）とステータスバー・タイトル・タブ名を更新し、編集のたびに `TabDisplay` の `is_dirty`・`title` が変わったときだけ `set_status_doc`・`set_title` を呼ぶ（FR-011、FR-027〜029）
- [X] T031 [US1] `crates/app/src/main.rs` で `ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_OPEN` を読み、最初の描画の後に `FlowIn::CmdOpenPath(normalize(p), OpenFrom::Perf)` を controller へ送る（M-54、M-001 §4 の手順 7）
- [X] T032 [US1] `crates/platform-win32/src/fs.rs` の `#[cfg(test)]` に実ファイルの統合テスト（`std::env::temp_dir()` の下：UTF-8 の日本語ファイルを `read_file` → `write_atomic` で 1 バイト変えて保存 → バイト列・作成日時・属性が引き継がれ、`.tmp-*`・`.bak-*` が残らない）を書いて通す
- [X] T033 [US1] Release ビルドで目視確認：Ctrl+O で日本語の UTF-8 ファイルを開く → 内容・タブ名・タイトル・「UTF-8」「LF」→ 1 文字入力で「● 未保存」とタイトルの「●」→ Ctrl+S で消え、ディスクの内容が一致する（quickstart §8 の 1）

**Checkpoint**: US1 だけで「既存のファイルを開いて直して保存する」エディタとして使える

---

## Phase 4: User Story 2 - 開けないファイルを安全に断る (Priority: P1)

**Goal**: UTF-8 以外・50 MB 超・読めないファイルを開かず、原因の分かるエラーを出す。ファイルは変わらず、実行もしない

**Independent Test**: Shift_JIS・`.exe`・50,000,001 バイト・読み取り拒否・ロック中のファイルを開こうとして E-101／E-102／E-103 が出て、ハッシュが変わらず、子プロセスが 0

### Tests for User Story 2

- [X] T034 [P] [US2] `crates/core/src/fileio.rs` の `#[cfg(test)]` に L01〜L12 を書く（判定順の L05 を含む）
- [X] T035 [P] [US2] `crates/app/src/file_flow.rs` の `#[cfg(test)]` に F09 と「エラーの後に文書・カーソル・未保存の状態が変わらない」テストを書く

### Implementation for User Story 2

- [X] T036 [US2] `crates/core/src/fileio.rs` の `load` に C1〜C3 のエラー（`read_file` のエラーをそのまま `Platform`、`TooLarge` なら `fs.stat` でサイズを取り `TooLarge { size }`、NUL・不正 UTF-8 は `InvalidEncoding`）を実装し、L01〜L12 を通す
- [X] T037 [US2] `crates/platform-win32/src/fs.rs` の `read_file` で、フォルダ・デバイス（`ERROR_ACCESS_DENIED` のとき `GetFileAttributesW` でフォルダを判別、`GetFileType` が `FILE_TYPE_DISK` 以外）を `InvalidName` にし、`limit` 超過を読む前に `TooLarge`（code 0）で返す。読み取り拒否（`icacls /deny`）・共有 0 のロック・存在しないファイルの統合テストを `#[cfg(test)]` に書く
- [X] T038 [US2] `crates/app/src/file_flow.rs` の `Loaded(err)` で `ShowError(err, name)` だけを返し（C-004 を出さない：A-008）、`crates/app/src/controller.rs` で `messages::error_task` の `TaskSpec` を `request_dialog` に渡す。同じコード・同じパスのエラーが待ち行列にあれば 1 件にまとめる（S-49）。F09 を通す
- [X] T039 [US2] `crates/app`・`crates/ui`・`crates/platform-win32` の製品コードに `ShellExecute`・`CreateProcess`・`WinExec`・`std::process::Command` が無いことを確かめる検査を `crates/app/tests/no_exec.rs`（ソースを `include_str!` で読んで文字列を探す単純な検査）として追加する（FR-068、BRL-017）

**Checkpoint**: 開けないファイルはすべてエラーになり、何も変わらない

---

## Phase 5: User Story 3 - 新規作成と名前を付けて保存 (Priority: P1)

**Goal**: Ctrl+N で無題-n、新規の保存と Ctrl+Shift+S で保存先を選び、同名なら上書きの確認。未保存の文書の置き換えは C-004 で確認

**Independent Test**: Ctrl+N → 2 行入力 → Ctrl+S → 保存先を入力して保存、バイト列が `a\nb`。既存ファイルの別名保存で元のハッシュが変わらない。同名への別名保存で C-005

### Tests for User Story 3

- [X] T040 [P] [US3] `crates/core/src/fileio.rs` の `#[cfg(test)]` に P01・P04 を、`crates/core/src/tabs.rs` に「`on_saved(save_as=true)` で path・表示名・read_only が変わる」テストを書く
- [X] T041 [P] [US3] `crates/app/src/file_flow.rs` の `#[cfg(test)]` に F04〜F08・F11・F12・F18〜F21 を書く

### Implementation for User Story 3

- [X] T042 [US3] `crates/app/src/file_flow.rs` に `CmdNew`（pristine・保存済みなら `ReplaceWithNew`、未保存なら C-004：A-009）と、`Loaded(ok)` で未保存なら `ShowTask(C-004)` → 「保存して閉じる」は保存の流れ（`then = Replace`）／「保存せずに閉じる」は置き換え／キャンセルは結果を捨てる、保存の失敗・保存先のキャンセルで置き換えを中止（S-21）を実装し、F04〜F08・F12 を通す
- [X] T043 [US3] `crates/app/src/file_flow.rs` に `CmdSaveAs` と `NeedPath` の流れ（`ShowPick(save)`：SCR-017 §2 のタイトル・初期フォルダ・ファイル名（新規は空）・種類、→ `Picked(p)` → `StatTarget(p)`（ワーカーの `Job::Stat`）→ 存在し自分以外なら C-005、フォルダなら E-104（AlreadyExists）、それ以外は `SubmitSave`、→ `Saved` で `ApplySaved(save_as=true)`）を実装し、F18〜F21 を通す。`crates/app/src/workers.rs` に `Job::Stat` を追加する
- [X] T044 [US3] `crates/app/src/controller.rs` で `ReplaceWithNew` を `Tab::new_untitled(untitled.take(), Eol::Lf)` にし（新規の改行は設定の既定値 LF：A-005）、`ApplySaved(save_as)` の後に表示名・タイトル・タブ名・ステータスバー・次回の初期フォルダを更新する。F11 は US7 で通す
- [X] T045 [US3] Release ビルドで目視確認：Ctrl+N → 「無題-2」→ 入力 → Ctrl+S → 保存ダイアログ（ファイル名が空、拡張子が付かない）→ 保存 → タブ名が変わる。同名へ Ctrl+Shift+S → C-005（既定はキャンセル）

**Checkpoint**: 新規作成から保存まで IDE だけで完結する

---

## Phase 6: User Story 4 - 文字コードと改行コードを壊さない (Priority: P1)

**Goal**: BOM の有無と既存の各行の改行を保ち、新しい改行は多い方（同数・新規は設定値）。ステータスバーで分かる

**Independent Test**: BOM 付き・BOM なし・CRLF・混在のファイルを 1 行編集・1 行追加して保存し、バイト列を期待値と比べる。編集なしの保存でバイト列が完全一致

### Tests for User Story 4

- [X] T046 [P] [US4] `crates/core/src/fileio.rs` の `#[cfg(test)]` に N01〜N12 を書く（N11 は固定の乱数種で 100 例の性質テスト：BOM 有無・LF・CRLF・混在・単独 CR・制御文字・絵文字を組み合わせた内容を `FakeFs` に置き、`load` → `to_bytes` が元のバイト列と一致）

### Implementation for User Story 4

- [X] T047 [US4] `crates/core/src/fileio.rs` の `count_eols` と `Buffer::from_loaded`・`BufferSnapshot::to_bytes` の組み合わせで N01〜N12 を通す（不足があれば `crates/core/src/buffer.rs` の `from_loaded` の BRL-002 の決定表を直す。単位 #2 の B01 も通ること）
- [X] T048 [US4] `crates/app/src/controller.rs` で文書の置き換え・編集（改行の追加・削除）・保存の後に `TabDisplay.eol_label`・`encoding_label` をステータスバーへ渡し、`混在 (LF)`／`混在 (CRLF)` の表示が編集で変わるときだけ無効化されることを `FakeWindow` のテストで確かめる（FR-027、R-12）

**Checkpoint**: 一部の編集で意図しない差分が出ない

---

## Phase 7: User Story 5 - 保存が失敗・中断してもファイルを失わない (Priority: P1)

**Goal**: どの段階で失敗・中断しても、ディスクは保存前か保存後の完全な内容。失敗は E-104、外部変更は C-006、保存中の再保存・置き換えは待たせる

**Independent Test**: 作成権限の無いフォルダのファイルへの保存で E-104・ハッシュ不変。保存中の強制終了を 20 回繰り返してハッシュが保存前か保存後

### Tests for User Story 5

- [X] T049 [P] [US5] `crates/platform-win32/src/fs/atomic.rs` の `#[cfg(test)]` に S03〜S17 を書く（S17 は全段階の打ち切り点を列挙するループ）
- [X] T050 [P] [US5] `crates/app/src/file_flow.rs` の `#[cfg(test)]` に F13〜F17・F23 と P05 を書く

### Implementation for User Story 5

- [X] T051 [US5] `crates/platform-win32/src/fs/atomic.rs` の `atomic_save` に、最終パスの解決（存在すれば `GetFinalPathNameByHandleW` のパスのフォルダで置換：I-17）、`expected` の比較（存在するときだけ：R-05）→ `ExternallyModified`、一時ファイル名の衝突の再試行（3 回）、作成失敗で直接上書きしない、書き込み・flush の失敗で一時ファイルを削除、`replace` の 1175（Locked）・1176（Io）・1177（バックアップを `move_new` で戻す、戻せなければ `backup` を付けて Io）、成功後のバックアップ削除の失敗は成功扱い、保存先のフォルダが無ければ `NotFound`（作らない）を実装し、S03〜S17 を通す（IF-009 §5、I-17、I-18）
- [X] T052 [US5] `crates/app/src/file_flow.rs` に、保存の同時実行の禁止と `save_again`（A-011）、保存中の `Loaded`・`CmdNew` の `pending_replace` での保留と保存の確定後の再判定（A-012）、`Saved(ExternallyModified)` → C-006 → 「上書きする」で `plan_save(check_external=false)` の `SubmitSave`（A-004）、`Saved(err)` → E-104（文書は未保存のまま、`then = Replace` なら中止）、1 MB を超える文書の保存中の `SetNotice(I-009)` を実装し、F13〜F17・F23・P05 を通す
- [X] T053 [US5] `crates/platform-win32/src/fs.rs` の `#[cfg(test)]` に実ファイルの統合テストを足す：作成権限を外したフォルダ（`icacls <dir> /deny <user>:(WD,AD)`、テストの最後に `/remove:d` で戻す）のファイルへの `write_atomic` が `PermissionDenied` で内容が変わらない、`expected` が古いと `ExternallyModified` で何も書かない、保存先のフォルダが無いと `NotFound`（S16）。シンボリックリンク経由の保存（リンク先が置き換わりリンクが残る：I-17）は作成に権限が要るため `#[ignore]` 付きで書く

**Checkpoint**: 保存の失敗・中断でファイルが壊れない（BRL-003）

---

## Phase 8: User Story 6 - 読み取り専用のファイルを開く (Priority: P2)

**Goal**: 読み取り専用属性・書き込み権限の無いファイルを読み取り専用で開き、編集を受け付けず I-006、Ctrl+S は名前を付けて保存へ

**Independent Test**: 読み取り専用属性のファイルを開き、入力しても内容が変わらず「読み取り専用」と I-006。別名保存で元のハッシュ不変、以降は編集できる

### Tests for User Story 6

- [X] T054 [P] [US6] `crates/core/src/fileio.rs` の `#[cfg(test)]` に L16・L17・P02 を、`crates/ui/src/shell.rs` の `#[cfg(test)]` に「I-006 の表示で `set_timer(2, 5000)`、タイマーで消えて `kill_timer`」テストを書く

### Implementation for User Story 6

- [X] T055 [US6] `crates/platform-win32/src/fs.rs` の `read_file` に読み取り専用の判定（`FILE_ATTRIBUTE_READONLY`、または `CreateFileW(FILE_WRITE_DATA, 共有すべて, OPEN_EXISTING)` が `ERROR_ACCESS_DENIED`。開けたら即 `CloseHandle`、共有違反は読み取り専用にしない：I-19）を足し、属性の付いたファイル・`icacls /deny <user>:(W)` のファイルの統合テストを書く。`load` が `read_only` を `Loaded` に入れて L16・L17・P02 を通す
- [X] T056 [US6] `crates/app/src/controller.rs` で、エディタの `apply` が `EditRejected::ReadOnly` を返したら `shell.set_notice(I-006)`（5 秒のワンショット、`TimerId` 2、表示中だけタイマー：S-03、S-27）を出し、ステータスバーに「読み取り専用」を表示する。別名保存の成功で `read_only` を解除し表示を消す（FR-010、FR-018）

**Checkpoint**: 読み取り専用のファイルを誤って変えない

---

## Phase 9: User Story 7 - 大きなファイルの読み込み中も操作できる (Priority: P2)

**Goal**: 1 MB を超えるファイルの読み込み中は I-002（%）を表示し、UI は応答し続ける。読み込み中の新しい開く・新規作成は前の読み込みを取り消す

**Independent Test**: 50,000,000 バイトのファイルを開く間に文字入力を送り、入力遅延 p95 ≤ 100 ms・「応答なし」0

### Tests for User Story 7

- [X] T057 [P] [US7] `crates/core/src/fileio.rs` の `#[cfg(test)]` に L19・L20 を、`crates/app/src/file_flow.rs` の `#[cfg(test)]` に F10・F11・F22 を書く

### Implementation for User Story 7

- [X] T058 [US7] `crates/app/src/workers.rs` の `Load` ジョブで `progress` から 1 MiB ごとに `Notify::Progress` を送り（1 MB 以下のファイルでは送らない）、`crates/app/src/file_flow.rs` に `Progress` → `SetNotice(I-002 {%})`（% が変わったときだけ）、読み込みの完了・失敗で `SetNotice(None)`、読み込み中の `CmdOpenPath`・`CmdNew` で `CancelLoad(req)` と古い `req` の結果の破棄を実装し、L19・L20・F10・F11・F22 を通す（FR-013、FR-014）
- [X] T059 [US7] `crates/app/src/controller.rs` の `notified` の 8 ms の打ち切り（M-16）と、読み込み完了から置き換え・最初の描画までに UI スレッドで行う処理が「`Tab` の差し替え ＋ 見えている行のレイアウト」だけであること（内容全体の走査をしない）をコードで確かめ、`ULIDE_PERF_INPUT_LOG` があるときに読み込み結果を受け取った QPC を `load_done_qpc` として記録する（contracts/perf-cli.md §4）

**Checkpoint**: 50 MB の読み込み中も IDE が固まらない

---

## Phase 10: E2E・測定ツールの拡張（ulide-perf）

**Purpose**: 最終フェーズで使う E2E と測定（contracts/perf-cli.md、research R-13）。単位 #1・#2 の `crates/perf` に追加する

- [X] T060 `crates/app/src/controller.rs` の `probe()` に `doc`（`name`・`dirty`・`ro`・`enc`・`eol`・`loading`・`saving`）・`dialog`・`dialog_kind`・`notice`・`load_done_qpc` を加え、`crates/platform-win32/src/perf.rs` の JSON に出す（パス・内容は出さない：原則 V）。表示中のダイアログの ID は `request_dialog` の実行中に保持する
- [X] T061 [P] `crates/perf/src/fixtures.rs` に contracts/perf-cli.md §1 の準備ファイルの生成（S3 は Phase 0 `measure5.ps1` と同じ規則）と、`icacls` の deny の付与・`/remove:d` での除去、読み取り専用属性、共有 0 のロックを `Drop` で必ず戻すガード型を作る（管理者権限を使わない）
- [X] T062 [P] `crates/perf/src/dialog.rs` に「IDE のプロセスが持つ `#32770` クラスの最前面のウィンドウを最大 5 秒待つ → `KEYEVENTF_UNICODE` でフルパス → Enter」と、TaskDialog への応答（probe の `dialog` を待つ → Alt+アクセスキー／Enter／Esc）を実装する（A-007）
- [X] T063 `crates/perf/src/e2e_file.rs` に E40〜E59 を実装し、`crates/perf/src/main.rs` の `e2e` に `--only file` を追加する（`children` は Toolhelp で IDE を親に持つプロセスを数える）（T060〜T062 に依存）
- [X] T064 [P] `crates/perf/src/open.rs` に `open [--runs 20] [--file]`（contracts/perf-cli.md §3.1：READY → `.opened` の QPC、中央値で判定）を実装する
- [X] T065 [P] `crates/perf/src/savekill.rs` に `savekill [--runs 20]`（§3.2：0〜20 ms の乱数後に `TerminateProcess`、ハッシュが保存前・保存後のどちらか、`.tmp-*`・`.bak-*` の残りを数える）を実装する
- [X] T066 [P] `crates/perf/src/latency.rs` に `--during-open <path>`（§3.3：READY 直後から 10 ms 間隔で入力、C-004 に Alt+N、50 ms ごとの `IsHungAppWindow`、`load_done_qpc` までの標本だけを採る、100 個まで起動を繰り返す）を追加する

---

## Phase 11: Polish & Cross-Cutting Concerns

**Purpose**: 設計書の更新（原則 VI）と後退の確認

- [X] T067 [P] 設計書に注記を追記する（各 1〜2 行、改訂履歴に 1 行）：`docs/02_Detailed_Design/11_Module_Design/M-005_undo.md` §5（`state_id`：R-10）、`M-010_tabs.md` §5（`saved_rev` → `saved_state`、単一文書の段階：A-001）、`M-020_platform.md` §4.1・§5（`request_dialog`／`dialog_done`／`notified`／`waker`／`signal_opened`、`PlatformError.backup`、FsOps はメソッドを使う単位で足す：R-03、R-07）、`M-021_win32_window.md`（後回しのダイアログの待ち行列、`WM_APP_NOTIFY`）、`M-003_workers.md` §4.1（レーンごとの遅延作成：R-06）、`M-001_app_main.md` §2（遅延ロードに comctl32・bcrypt：R-09）、`M-009_fileio.md` §4.1（std での NUL・改行の集計、TooLarge のサイズは stat：R-04）、`M-037_perf_harness.md` §3（`open`・`savekill`・`latency --during-open`、probe の `doc`／`dialog`／`notice`：R-13）
- [X] T068 [P] `crates/core/src/fileio.rs`・`tabs.rs`、`crates/platform-win32/src/fs.rs`・`fs/atomic.rs`・`dialogs.rs`、`crates/app/src/file_flow.rs`・`workers.rs` の公開 API に、出典の設計書 ID（M-009、M-010、M-028、M-025、M-003、BRL-001〜003、FR／AC）を doc コメントで付ける
- [X] T069 `cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo build --release` を通し、`target/release/ulide.exe` のサイズを単位 #2 の値と比べて記録する（+0.12 MB 以内の見込み：plan の Constitution Check 1）。`cargo tree -p ulide-core -e normal` の結果も記録する
- [X] T070 quickstart.md の §1・§2・§8 を実行する（手動確認：ダーク／ライトのステータスバー、長いパス（260 文字以上）のファイルを開いて保存、ネットワーク上のフォルダがあれば開いて保存）

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを `SendInput` で操作し、画面の取り込み・EditorProbe・ファイルのハッシュ・プロセスの計測値で各ストーリーの受入シナリオを確かめる（憲章「開発フローと品質ゲート」。Playwright は使わない）。基準機（DEP-001）で実行する

- [X] T071 [P] [US1] `ulide-perf e2e --only file` の E41（新規の保存）・E42（AC-022 のダイアログ部分）・E43（AC-040、未保存の表示）・E59（キャンセル）が合格することを確認する（`crates/perf/src/e2e_file.rs`）
- [X] T072 [P] [US1] `ulide-perf open --runs 20` を実行し、`open_ms.p50 ≤ 500` を確認して p95・max とともに記録する（NFR-007、AC-092、SC-001）
- [X] T073 [P] [US2] 同じく E46（AC-023、AC-081 の .exe）・E47（AC-024）・E48（AC-025）・E49（AC-026）・E58（AC-081 の .bat・build.rs、子プロセス 0）が合格することを確認する（SC-008）
- [X] T074 [P] [US3] 同じく E40（AC-021）・E44（AC-041）・E45（AC-042）・E57（置き換えの確認 C-004）が合格することを確認する
- [X] T075 [P] [US4] 同じく E51（AC-045）・E52（AC-046）・E53（AC-048）・E54（編集なしの保存でバイト列が一致：SC-006）が合格することを確認する
- [X] T076 [P] [US5] 同じく E55（AC-043）・E56（C-006）が合格し、`ulide-perf savekill --runs 20` が `corrupt: 0` であることを確認する（AC-044、SC-004）
- [X] T077 [P] [US6] 同じく E50（AC-027：読み取り専用の表示、I-006、Ctrl+S で保存ダイアログ、別名保存で元のハッシュ不変）が合格することを確認する
- [X] T078 [P] [US7] `ulide-perf latency --during-open target/ulide-perf/data/max.txt --samples 100` を実行し、`input_latency_ms.p95 ≤ 100`・`hung: false` を確認して記録する（NFR-009、AC-094 のファイル部分、SC-002）
- [X] T079 [P] `ulide-perf startup --runs 20`（コールドは `--rammap`）・`ulide-perf idle`・`ulide-perf latency --samples 100 --lines 1000` を実行し、NFR-001〜005 が後退していない（コールド中央値 ≤ 100 ms、PWS ≤ 30 MB、CPU ≤ 0.1%、起動直後にワーカーのスレッドが無い、exe ≤ 10 MB、入力遅延 p95 ≤ 16.7 ms）ことを確認する（SC-007）
- [X] T080 `ulide-perf e2e`（E01〜E59 全部）を Release ビルドで実行して全件合格を確認し、T071〜T079 の出力（JSON）・実行日時・Windows のビルド番号・基準機かどうかを `specs/003-file-open-save/e2e-report.md` に記録する。`quality-gate` を通す

**Checkpoint**: すべてのユーザーストーリーの受入シナリオと NFR-007・NFR-009 を実アプリで確認済み

---

## Dependencies & Execution Order

### Phase Dependencies

- **単位 #1・#2 の完了**：Phase 2 の T013〜T015・T018 以降の前提（`Buffer`・`EditorState`・`UndoHistory`・`EditorView`・Shell・perf の土台）。T001・T002・T004〜T009・T012・T016・T017・T019 と、T024・T028 の `atomic_save`（OS 非依存部分）は単位 #2 と並行してよい
- **Setup (Phase 1)** → **Foundational (Phase 2)** → **US1〜US7 (Phase 3〜9)** → **E2E ツール (Phase 10)** → **Polish (Phase 11)** → **Final Verification**
- T003（遅延ロードの確認）は T010（ダイアログ）の前に必ず終える

### User Story Dependencies

- **US1 (P1)**：Foundational の後。他に依存しない（MVP）
- **US2 (P1)**：US1 の `load`（T025）・`read_file`（T027）の後にエラー経路を足す
- **US3 (P1)**：US1 の保存の流れ（T026・T029）の後
- **US4 (P1)**：US1 の `load`・`to_bytes` の後。判定は core だけで完結
- **US5 (P1)**：US1 の `atomic_save` の成功経路（T028）の後。US3 の C-004 の「保存して閉じる」（T042）と組み合わさる F15 は T042 の後
- **US6 (P2)**：US1 の `read_file` の後。単位 #2 の `EditRejected::ReadOnly` を使う
- **US7 (P2)**：US1 の流れの後。F11 は US3 の `CmdNew`（T042）の後

### Within Each User Story

- テスト（決定表）を先に書いて失敗を確認 → core → platform-win32 → app（FileFlow → controller）→ 目視
- FileFlow は副作用を持たない。controller は `Effect` を実行するだけ

### Parallel Opportunities

- Phase 2：T004・T006・T008・T009・T012・T019 は並行できる
- 各ストーリーのテストタスク（[P]）は並行できる
- US4（core のみ）は US2・US3 と並行できる
- Phase 10：T061・T062・T064・T065・T066 は並行できる
- Final Phase：T071〜T079 は準備が独立という意味の [P]（同じ画面・入力を使うため実際の実行は直列）

---

## Parallel Example: Phase 2

```bash
Task: "T004 platform/src/fs.rs に FsOps・Paths と型を定義"
Task: "T006 platform/src/ui.rs にダイアログの型と Window／WindowHandler の追加"
Task: "T008 platform-win32/src/error.rs に map_error と表駆動テスト"
Task: "T012 core/src/error.rs に CoreError"
```

## Parallel Example: User Story 5

```bash
Task: "T049 atomic.rs の S03〜S17（ScriptedSteps）"
Task: "T050 file_flow.rs の F13〜F17・F23・P05"
```

---

## Implementation Strategy

### MVP First（User Story 1 のみ）

1. Phase 1（依存・遅延ロードの確認）→ Phase 2（土台）
2. Phase 3（US1）→ T033 で目視確認 → 必要なら T072（NFR-007）だけ先に測る
3. ここで止めても「開いて直して保存する」エディタとして価値がある

### Incremental Delivery

1. US1 → US2 → US3 → US4 → US5（P1 がそろうと、開く・保存の安全条件まで完成）
2. US6 → US7（読み取り専用・大きなファイル）
3. Phase 10 の E2E ツール → Polish → Final Verification（全 AC と NFR を実アプリで確認）

---

## Notes

- [P] は別ファイルで未完了タスクに依存しないもの
- 各タスクの後にコミットするかは実装者の判断（この tasks.md はコミットを指示しない）
- 単位 #1・#2 のファイルを変更するタスクは、既存の契約とテストを壊さないことを毎回確かめる
- テストで作る ACL・読み取り専用属性・ロックは、失敗しても必ず元に戻す（`Drop` のガード）。利用者のフォルダには触れない（`temp_dir()` と `target/` の下だけ）
- 単位 #4（タブ管理）は `core/src/tabs.rs` に `Tabs` を足し、`AppState.doc` を置き換え、`FileFlow` の置き換え部分を「タブを開く／閉じる確認」に差し替える（R-01、R-08）
