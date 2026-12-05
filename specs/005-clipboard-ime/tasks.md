---
description: "Task list for 005-clipboard-ime（クリップボードと日本語 IME 入力）"
---

# Tasks: クリップボードと日本語 IME 入力

**Input**: Design documents from `specs/005-clipboard-ime/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1〜#4（`specs/001`〜`004` の tasks.md）の全タスクが完了し、`ulide-perf e2e` の E01〜E79 が合格していること**。Phase 2 の純関数（core の `normalize_eol`・`sanitize_ime`、platform-win32 の `to_crlf_utf16` 等）は単位 #2 の `Eol` ができた後なら並行してよい。

**Tests**: 含める。憲章 原則 IV と NFR-019（編集バッファの操作）、spec FR-028・SC-008 が要求している。表駆動テストの正は [contracts/core-ui-clipboard-ime.md](contracts/core-ui-clipboard-ime.md)（N01〜N07、S01〜S05、P01〜P15、I01〜I06、W01〜W06、U01〜U14、K01、G01〜G18）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ EditorProbe ＋ perf のクリップボード操作）で確かめる。

**Organization**: ユーザーストーリー（US1＝他のアプリとの間でコピー・貼り付け、US2＝日本語 IME で変換しながら入力、US3＝変換中に別の操作をしても入力を失わない、US4＝右クリック・メニューからコピー・貼り付け）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` と `ulide-perf` だけ。`ulide-core` は OS・GUI に依存しない。
- 単位 #1〜#4 の既存の契約は変えない。トレイトへの追加はデフォルト実装付き（contracts/platform-ime-clipboard.md）。既存テストが通ることを毎回確かめる。
- 新しい crate を追加しない（`windows` の feature の追加だけ：A-013）。スレッド・常駐の処理・タイマー・クリップボードの監視を足さない（FR-026）。
- `ImmNotifyIME` をハンドラーの借用中に呼ばない（単位 #1 の `with_handler` は再入時に何もしない：R-07、A-015）。
- probe・ログ・測定記録に変換中の文字列・クリップボードの内容・ファイルの内容を含めない（長さとハッシュのみ：原則 V）。
- 101 配列＋日本語 IME の環境では `VK_OEM_3`（Ctrl+@）を E2E で送らない（M-034 §4.2）。
- IMM32 の実装は `prototype/phase0/src/main.rs`（`ImeContext` 1181 行〜、`ime_set_windows` 1219 行〜、`on_ime_composition` 1257 行〜、`ime_query_char_position` 1317 行〜、`ime_open` 1351 行〜、`WM_IME_*` の振り分け 1882〜1913 行）、IME の測定は `prototype/phase0/src/bin/ime.rs`、結果は `prototype/phase0/RESULTS.md` 第 4 回を参照して移植する。
- `specs/001`〜`004` のファイルは編集しない。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US4

---

## Phase 1: Setup（前提の確認と feature の追加）

**Purpose**: 単位 #1〜#4 の到達点の確認と、`windows` の feature の追加（research R-01）

- [X] T001 `cargo test --workspace` と `cargo run -p ulide-perf --release -- e2e` を実行し、単位 #1〜#4 の全テスト・E01〜E79 が合格していることを確認する。結果の 1 行 JSON と `ulide.exe` のサイズを `specs/005-clipboard-ime/e2e-report.md`（新規）の「開始時点」に記録する
- [X] T002 [P] `crates/platform-win32/Cargo.toml` の `windows` の feature に `Win32_UI_Input_Ime`・`Win32_Globalization`・`Win32_System_DataExchange`（既にあれば不要）・`Win32_System_Memory`・`Win32_System_Ole` を追加し、`cargo build -p ulide-platform-win32` が通ることを確認する（新しい crate は追加しない：A-013）
- [X] T003 [P] `crates/perf/Cargo.toml` の `windows` の feature に `Win32_System_DataExchange`・`Win32_System_Memory`・`Win32_System_Ole` を追加する（perf のクリップボード操作：contracts/perf-cli.md §1）

---

## Phase 2: Foundational（純関数・OS 抽象・Fake・フォーカス通知・コマンド・perf の土台）

**Purpose**: 全ストーリーが使う core の改行の規則、platform のトレイトと型、Fake、`WM_SETFOCUS`／`WM_KILLFOCUS`、コマンドの有効化、perf のクリップボード操作

**⚠️ CRITICAL**: この Phase が終わるまでユーザーストーリーの作業を始めない

### Tests（先に書き、失敗することを確認する）

- [X] T004 [P] `crates/core/src/editor.rs` の `#[cfg(test)]` に N01〜N07（`normalize_eol`：data-model §1.2 の表の各行、Lf／CrLf の両方、改行なしで `Cow::Borrowed`）と S01〜S05（`sanitize_ime`：data-model §1.3）を表駆動で書く
- [X] T005 [P] `crates/ui/src/command.rs` の `#[cfg(test)]` に K01（`EditCut`・`EditCopy`・`EditPaste`・`TabCopyPath` の `is_available()` が true、read_only で `EditCut`・`EditPaste` が無効・`EditCopy` が有効、タブ 0 個で 3 つとも無効）を書く

### Implementation

- [X] T006 `crates/core/src/editor.rs` に `pub fn normalize_eol(text: &str, eol: Eol) -> Cow<'_, str>` と `pub fn sanitize_ime(text: &str, eol: Eol) -> String` を実装し、`crates/core/src/lib.rs` から公開して T004 を通す（data-model §1.2・§1.3、R-04、R-05）
- [X] T007 [P] `crates/platform/src/ui.rs` に `Clause`・`Composition`・`ImeEvent`、トレイト `Clipboard`・`ImeControl`、既定の実装 `NoClipboard`（get → `Ok(None)`、set → `Err(Internal)`）・`NoIme`（何もしない）、`Window::clipboard()`／`Window::ime()`（既定は No*）、`WindowHandler::ime`・`ime_char_rect`・`focus_changed`（既定は何もしない／None）を追加し、`EditorProbe` に `ime: ImeProbe { composing, comp_len, comp_hash, cursor, caret: [i32; 4], line: [i32; 4], enabled }`（`Default` 付き）を追加する（contracts/platform-ime-clipboard.md §1〜§3、data-model §3）
- [X] T008 `crates/platform/src/fake.rs` に `FakeClipboard`（`text`、`get_err`／`set_err` の注入、`set_calls` の記録。改行は変換しない）と `FakeIme`（`set_caret`・`complete`・`enable` の記録）を追加し、`FakeWindow::clipboard()`／`ime()` がそれらを返すようにする（contracts/platform-ime-clipboard.md §5。T007 に依存）
- [X] T009 `crates/platform-win32/src/window.rs` に `WM_SETFOCUS` → `focus_changed(true)`、`WM_KILLFOCUS` → `focus_changed(false)` を追加する（R-12。IME の確定の前処理は T032 で足す）
- [X] T010 [P] `crates/ui/src/command.rs` の `is_available` に `EditCut`・`EditCopy`・`EditPaste`・`TabCopyPath` を加え、T005 を通す。`crates/ui/src/keymap.rs` のメニューの有効項目のテストの期待値に［編集］→［切り取り］［コピー］［貼り付け］を加える（R-13、FR-011）
- [X] T011 [P] `crates/perf/src/clip.rs`（新規）に `clip_set_text`・`clip_set_raw`・`clip_get_text`・`clip_empty`・`clip_seq`・`clip_hold(ms)`（別スレッドで `OpenClipboard` を保持）と、開始時のテキストを保存して終了時（失敗時も、`Drop` で）戻す `ClipRestore` を実装し、`crates/perf/src/main.rs` に `mod clip;` を追加する（contracts/perf-cli.md §1、原則 V）
- [X] T012 [P] `crates/perf/src/probe.rs` の JSON の読み取りに `ime` オブジェクト（`composing`・`comp_len`・`comp_hash`・`cursor`・`caret`・`line`・`enabled`）を追加し、無いときは既定値にする（contracts/perf-cli.md §5）
- 各 Checkpoint で `cargo test --workspace` を通す

**Checkpoint**: 純関数・トレイト・Fake・コマンドの有効化ができ、既存の全テストが通る

---

## Phase 3: User Story 1 - 他のアプリとの間で文字列をコピー・貼り付けする (Priority: P1) 🎯 MVP

**Goal**: Ctrl+C／X／V・［編集］メニューで、日本語・絵文字・複数行を OS のクリップボード経由でやり取りできる（FR-001〜FR-011、AC-030）

**Independent Test**: E80〜E87（perf がクリップボードを読み書きして他のアプリの役を担う）と G01〜G09

### Tests for User Story 1

- [X] T013 [P] [US1] `crates/core/src/editor.rs` の `#[cfg(test)]` に P01〜P15（contracts/core-ui-clipboard-ime.md §2。P10 は `Instant` の基準時刻＋オフセットで 0.1 秒間隔）を表駆動で書く
- [X] T014 [P] [US1] `crates/platform-win32/src/clipboard.rs`（新規）の `#[cfg(test)]` に W01（`to_crlf_utf16`：data-model §1.1 の 6 行）、W02（`utf16_until_nul`）、W03（`from_utf16_lossy` の U+FFFD）を書く
- [X] T015 [P] [US1] `crates/app/src/controller.rs` の `#[cfg(test)]` に G01〜G09（`FakeWindow` ＋ `FakeClipboard`：contracts/core-ui-clipboard-ime.md §5）を書く

### Implementation for User Story 1

- [X] T016 [US1] `crates/core/src/editor.rs` に `copy_text`（生の文字列：R-03、A-018）・`cut_commit`・`paste`（`normalize_eol` → `seal` → `begin_group` → 選択の削除 → 挿入 → `end_group` → `seal`、`EditKind::Other`）を実装し、T013 を通す（data-model §2、R-04、A-007）
- [X] T017 [US1] `crates/platform-win32/src/clipboard.rs` に `to_crlf_utf16`・`utf16_until_nul`・`open_with_retry`（`OpenClipboard` 最大 3 回、間に `Sleep(10)`：I-03）・`ClipboardGuard`（`Drop` で `CloseClipboard`）・`set_text`（`GlobalAlloc(GMEM_MOVEABLE)` → `GlobalLock` → コピー → `GlobalUnlock` → `EmptyClipboard` → `SetClipboardData(CF_UNICODETEXT)`、失敗時は `GlobalFree`）・`get_text`（`IsClipboardFormatAvailable` → `GetClipboardData` → `GlobalLock` → `GlobalSize / 2` の範囲で最初の 0 まで → `from_utf16_lossy` → `GlobalUnlock`）を実装し、`crates/platform-win32/src/lib.rs` に `mod clipboard;` を追加して T014 を通す（M-024、R-02）
- [X] T018 [US1] `crates/platform-win32/src/window.rs` の `Inner` に `Window::clipboard()` を実装する（所有ウィンドウ＝`inner.hwnd()`、T017 の関数を呼ぶ `Win32Clipboard` を返す）
- [X] T019 [US1] `crates/app/src/controller.rs` に `EditCopy`（`copy_text` が Some なら `set_text`、失敗は無視）・`EditCut`（read_only なら I-006 でクリップボードに触れない → `copy_text` → `set_text` が Ok のときだけ `cut_commit` → `after_edit`）・`EditPaste`（read_only なら I-006 → `get_text` が `Ok(Some)` なら `paste` → `after_edit`、他は何もしない）を実装し、タブ 0 個では何もしないことを含めて T015 を通す（data-model §7、FR-008〜FR-010、A-002）

**Checkpoint**: Ctrl+C／X／V と［編集］メニューのコピー・切り取り・貼り付けが動く。`cargo test --workspace` が通る

---

## Phase 4: User Story 2 - 日本語 IME で変換しながら入力する (Priority: P1)

**Goal**: 変換中の文字列をキャレットの位置に下線付きでインライン表示し、候補一覧をキャレットの行の直下に出し、確定文字列を 1 回だけ挿入する（FR-014〜FR-019、FR-021〜FR-025、AC-050）

**Independent Test**: E91〜E93・E96・E98・E99 と `ulide-perf ime --cycles 30`、U01〜U05・U07・U08、G14〜G17

### Tests for User Story 2

- [X] T020 [P] [US2] `crates/core/src/editor.rs` の `#[cfg(test)]` に I01〜I06（contracts/core-ui-clipboard-ime.md §2）を書く
- [X] T021 [P] [US2] `crates/platform-win32/src/ime.rs`（新規）の `#[cfg(test)]` に W04（`utf16_to_utf8_offsets`：ASCII・かな・サロゲートペアの途中の丸め・末尾）、W05（`clauses_from`：区切りなし・2 文節で 2 つ目が `ATTR_TARGET_CONVERTED`・`ATTR_TARGET_NOTCONVERTED`・範囲外の区切り）、W06（DIP → 物理ピクセル：96／144／192 DPI）を書く
- [X] T022 [P] [US2] `crates/ui/src/editor_view.rs` の `#[cfg(test)]` に U01〜U05・U07・U08（`FakeShaper`・`RecordingRenderer`：変換中の行の `draw_shaped` 1 回、下線の `fill_rect` の x と高さ 1／2、`ime_char_rect` で `shape_line` が増えないこと、A-006 の横スクロール、選択中の差し込み位置）を書く
- [X] T023 [P] [US2] `crates/app/src/controller.rs` の `#[cfg(test)]` に G14〜G17（read_only での確定と I-006、F6 による `enable(false)`／`enable(true)`、タブ 0 個での `enable(false)`、キャレットの矩形が変わったときだけ `set_caret`）を書く

### Implementation for User Story 2

- [X] T024 [US2] `crates/core/src/editor.rs` に `commit_ime`（read_only → `Err(ReadOnly)`、`sanitize_ime` が空なら変化なし、それ以外は単位 #2 の文字入力と同じ経路で選択を置き換えて挿入、`EditKind::Type`）を実装し、T020 を通す（R-05、A-012）
- [X] T025 [US2] `crates/platform-win32/src/ime.rs` に、phase0 `main.rs` の `ImeContext`（`ImmGetContext`／`Drop` で `ImmReleaseContext`、`ImmGetCompositionStringW` の負の値は None）を移植し、`ImeState { caret_px, line_px, composing, enabled, last_comp }`、`utf16_to_utf8_offsets`、`clauses_from`、`handle_message(hwnd, msg, wp, lp, out: &mut dyn FnMut(ImeEvent), char_rect: &dyn Fn(usize) -> Option<RectDip>, scale) -> Option<LRESULT>`（`WM_IME_SETCONTEXT` の `ISC_SHOWUICOMPOSITIONWINDOW` 外し、`STARTCOMPOSITION` の位置合わせ、`COMPOSITION` の `Commit`／`Composition`（`DefWindowProcW` に渡さない）、`ENDCOMPOSITION` の `End`、`NOTIFY` は None、`REQUEST` の `IMR_QUERYCHARPOSITION`（`dwCharPos` → `last_comp` で UTF-8 → `char_rect` → 物理ピクセル → `ClientToScreen`、`cLineHeight`、`rcDocument`）と `IMR_RECONVERTSTRING` → 0）、`set_caret`（保持し、変換中だけ `ImmSetCompositionWindow(CFS_POINT)`・`ImmSetCandidateWindow(CFS_EXCLUDE)`）、`enable`（変わったときだけ `ImmAssociateContextEx`）を実装し、`crates/platform-win32/src/lib.rs` に `mod ime;` を追加して T021 を通す（M-023、R-06、R-10、R-11）
- [X] T026 [US2] `crates/platform-win32/src/window.rs` で `WM_IME_SETCONTEXT`・`WM_IME_STARTCOMPOSITION`・`WM_IME_COMPOSITION`・`WM_IME_ENDCOMPOSITION`・`WM_IME_NOTIFY`・`WM_IME_REQUEST` を `ImeState::handle_message` に委ね（`out` は `with_handler(|h, w| h.ime(w, ev))`、`char_rect` は `with_handler(|h, _| h.ime_char_rect(b))`）、`None` なら `DefWindowProcW` に渡す。`input::key_event` の結果の `composing` を `ImeState.composing` で埋める。`Inner` に `Window::ime()` を実装する（contracts/platform-ime-clipboard.md §4）
- [X] T027 [US2] `crates/ui/src/editor_view.rs` に `ImeView { owner, comp, anchor, serial, shaped }` と `on_ime(ev, active: TabId) -> ImeAction`（data-model §4.1 の遷移：`Commit` は `owner` を返して app が挿入する）、キャレットの行の描画（`comp.text` を `sel.head` の表示位置に差し込んだ文字列を `LayoutKey { owner: 3, line, revision: serial }` で `Composition` を受けたときだけ整形し、`draw_shaped`、文節ごとの下線を `fill_rect` で `fg`・1／2 DIP（物理ピクセルで最低 1）、キャレットは `comp.cursor`）、`ime_char_rect(byte)`（`shaped.stops` を引くだけ）、`caret_rects() -> (RectDip, RectDip)`、変換中のカーソルが見える最小量の横スクロール（A-006）、無効化はキャレットの行だけを実装し、T022 を通す（R-08、R-09、A-005、A-010）
- [X] T028 [US2] `crates/app/src/controller.rs` に `WindowHandler::ime`（`Composition`／`End` は `EditorView::on_ime`、`Commit` は `owner` のタブの `commit_ime` → `Err(ReadOnly)` なら I-006 → アクティブなら `after_edit`）・`ime_char_rect`（`EditorView` に委ねる）を実装し、各ハンドラーの呼び出しの終わりに、フォーカスがエディタでタブがあるとき `caret_rects()` が前回（`last_caret`）と違えば `win.ime().set_caret`、フォーカスの領域・タブ数が変わったら `win.ime().enable(focus == Editor && tabs.len() > 0)` を呼ぶ処理を足して T023 を通す（data-model §7、R-10、R-11、A-009）
- [X] T029 [US2] `crates/platform-win32/src/perf.rs` に、probe の `ime`（`ImeState` の `composing`・`caret_px`・`line_px`・`enabled` と、ハンドラーの `probe` が返す `comp_len`・`comp_hash`・`cursor`）、入力ログの `kind = 1`（`WM_IME_COMPOSITION` の受信 → その更新の描画完了）、`WM_APP + 0x51`（`ULIDE_PERF_READY` があるときだけ。`wParam` 1 で元の状態を保存して `ImmSetOpenStatus(true)`・`ImmSetConversionStatus(NATIVE|FULLSHAPE|ROMAN)`、0 で戻す ← phase0 `ime_open`）を追加し、`crates/ui/src/editor_view.rs`（または controller の `probe`）で `comp_len`・`comp_hash`（FNV-1a）・`cursor` を埋める（contracts/perf-cli.md §5、A-017）

**Checkpoint**: 日本語 IME の入力・変換・確定が、インライン表示・候補の位置・二重入力なしで動く。`cargo test --workspace` が通る

---

## Phase 5: User Story 3 - 変換中に別の操作をしても入力を失わない (Priority: P2)

**Goal**: 変換中のクリック・タブの切り替え・メニュー・フォーカスの喪失で、変換中の文字列を元のタブ・元の位置に確定してから操作する（FR-018、FR-020、I-22、A-004）

**Independent Test**: E94・E95・E97 と U06、G12・G13・G18

### Tests for User Story 3

- [X] T030 [P] [US3] `crates/ui/src/editor_view.rs` の `#[cfg(test)]` に U06（`focus_changed(false)` で `ime` が None になり行が無効化される）を書く
- [X] T031 [P] [US3] `crates/app/src/controller.rs` の `#[cfg(test)]` に G12（変換中にワーカーの完了でタブ B が開くと `FakeIme.complete` 1 回、続く `Commit` はタブ A へ）、G13（`owner` を閉じた後の `Commit` は捨てる）、G18（変換の一連の後 10 秒で `set_timer` 0 回）を書く

### Implementation for User Story 3

- [X] T032 [US3] `crates/platform-win32/src/window.rs` で、`WM_LBUTTONDOWN`／`WM_RBUTTONDOWN`／`WM_MBUTTONDOWN`（各 `DBLCLK` を含む）と `WM_KILLFOCUS` を受けたとき、`ImeState.composing` なら **`with_handler` を呼ぶ前に** `ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0)` を呼ぶ処理を足す。`Inner` に `ime_complete: Cell<bool>` を足し、`ImeControl::complete()` は印を立てるだけにして、`run_deferred` の先頭（popup・close より前）で `composing` なら `CPS_COMPLETE` を実行する（R-07、A-015）
- [X] T033 [US3] `crates/ui/src/editor_view.rs` に `focus_changed(false)` での `ime = None` と行の無効化を、`crates/app/src/controller.rs` に `WindowHandler::focus_changed`（`EditorView` へ渡す）と、`ime` があるときにアクティブなタブが変わる・`owner` のタブが閉じる経路（ワーカーの完了によるタブの追加・`TabActivate`・`TabClose*` の実行の直前）での `win.ime().complete()` の依頼、`Commit` の `owner` が存在しないときの破棄を実装し、T030・T031 を通す（data-model §4.1、R-08）
- [X] T034 [US3] 確定のタイミングを先に確かめる（plan「実装の要点」4）：`crates/perf/src/e2e_ime.rs`（新規）に E94（変換中に別の行をクリック）と E97（変換中に perf の可視のウィンドウを前面にする）を contracts/perf-cli.md §3 のとおり書き、`crates/perf/src/e2e.rs` の `--only ime` に登録して Release ビルドで実行する。`CPS_COMPLETE` の確定文字列が同期で届くか（E94・E97 の合否）を `specs/005-clipboard-ime/e2e-report.md` の「R-07 の確認」に記録する。`WM_KILLFOCUS` で届かない場合は「フォーカスの喪失ではインライン表示を消すだけ」に変え、`specs/005-clipboard-ime/assumptions.md` の A-004 の Status を `Rejected` にして理由を書く（2026-11-30：E94・E95・E97 とも同期で確定。A-004 は維持。e2e-report「R-07 の確認」）

**Checkpoint**: 変換中のクリック・タブの切り替え・フォーカスの喪失で入力が失われない（R-07 の確認結果が記録されている）

---

## Phase 6: User Story 4 - 右クリック・メニューからコピー・貼り付けする (Priority: P2)

**Goal**: エディタの右クリック・Shift+F10・アプリケーションキーのメニュー（切り取り／コピー／貼り付け／すべて選択）と、タブの右クリックメニューの「パスのコピー」（FR-012、FR-013、A-003）

**Independent Test**: E88・E89 と U09〜U14、G10・G11

### Tests for User Story 4

- [X] T035 [P] [US4] `crates/ui/src/shell.rs` の `#[cfg(test)]` に U09〜U14（エディタの右クリックで `popup_menu` 1 回・4 項目＋区切り・anchor＝マウスの位置・カーソル不変、Shift+F10／`VK_APPS` で anchor＝キャレットの左下、ツリーでは開かない、read_only での `enabled`、タブの「パスのコピー」の `enabled`、変換中の Shift+F10 は開かない）を書く
- [X] T036 [P] [US4] `crates/app/src/controller.rs` の `#[cfg(test)]` に G10・G11（`TabCopyPath(id)`：パスがあればフルパス、新規タブは何もしない）を書く

### Implementation for User Story 4

- [X] T037 [US4] `crates/ui/src/shell.rs` に `PopupOwner::Editor` を足し、エディタの本文での右ボタンの押下でカーソル・選択を変えずに `popup_menu`（切り取り(T)＝1／コピー(C)＝2／貼り付け(P)＝3／──／すべて選択(A)＝4、ショートカットの表示は Ctrl+X／C／V／A、`enabled` は `Command::is_enabled`）、フォーカスがエディタで変換中でないときの Shift+F10・`VK_APPS`（0x5D）で同じメニューを anchor＝`caret_rects().0` の左下で開く処理（Alt の処理の後、`keymap::lookup` の前）、`menu_result` で `popup_owner == Editor` の id を `EditCut`／`EditCopy`／`EditPaste`／`EditSelectAll` に変換する処理を実装し、T035 を通す（R-13、data-model §5）
- [X] T038 [US4] `crates/ui/src/shell.rs`（単位 #4 のタブの右クリックメニュー）で「パスのコピー」の `enabled` を `tab.path.is_some()` にし、`crates/app/src/controller.rs` に `TabCopyPath(id)` の処理（`path` があれば `win.clipboard().set_text(&path.to_string_lossy())`）を実装して T036 を通す（FR-013、単位 #4 の A-004 の解除）

**Checkpoint**: 右クリック・キーボードのメニューと「パスのコピー」が動く。`cargo test --workspace` が通る

---

## Phase 7: Polish & Cross-Cutting Concerns

**Purpose**: 設計書の更新（原則 VI）、静的検査、軽さの確認

- [X] T039 [P] 設計書に plan.md「設計書との差分」を 1〜2 行ずつ追記する：`docs/02_Detailed_Design/11_Module_Design/M-006_editor.md`（§4.2 copy_text は生の文字列：M-44、§4.5 変換中の文字列は ui の EditorView）、`M-020_platform.md`（§4.1 `Window::clipboard()`／`ime()`、`WindowHandler::ime`／`ime_char_rect`／`focus_changed`）、`M-021_win32_window.md`（§4.3 ボタン押下・WM_KILLFOCUS の前の CPS_COMPLETE、WM_SETFOCUS／KILLFOCUS、`WM_APP + 0x51`）、`M-023_win32_ime.md`（§4.2 complete は後回し、R-07 の確認結果）、`M-030_ui_editor_view.md`（§4.1 ImeView・owner・`LayoutKey.owner = 3`・下線 1／2 DIP）、`M-034_ui_keymap.md`（エディタの Shift+F10・アプリケーションキー）、`M-037_perf_harness.md`（§3 `--only clip`／`--only ime`・`ime` サブコマンド・probe の `ime`）、`docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`（§4.4 エディタのコンテキストメニューの項目：A-003）。各文書の改訂履歴に 1 行足す
- [X] T040 [P] `cargo clippy --workspace -- -D warnings` を通し、`unsafe` が `crates/platform-win32` と `crates/perf` の外に無いこと、`SetTimer`・`CreateThread`／`std::thread::spawn`・`AddClipboardFormatListener` がこの単位の変更で増えていないこと（perf の `clip_hold` を除く）を grep で確かめる（FR-026、原則 III・IV）
- [X] T041 quickstart.md §1 の単体テスト一式（`cargo test -p ulide-core`／`ulide-ui`／`ulide-app`／`ulide-platform-win32`）を実行し、件数（P・I・N・S・W・U・K・G）を `specs/005-clipboard-ime/e2e-report.md` に記録する

---

## Final Phase: Verification（E2E）

**Purpose**: Release ビルドの実アプリを SendInput で操作し、画面の取り込み・EditorProbe・perf のクリップボード操作・プロセスの測定値で受入条件を確かめる（憲章「開発フローと品質ゲート」。Playwright は使わない）

- [X] T042 [P] [US1] `crates/perf/src/e2e_clip.rs`（新規）に E80〜E87（contracts/perf-cli.md §2：AC-030 の両方向・CRLF のそろえ・切り取りと Undo・選択の置き換え・不正なサロゲートと NUL・`clip_hold` 中の貼り付けで UI が止まらない・テキストなし・読み取り専用）を書き、`crates/perf/src/e2e.rs` に `--only clip` を登録する。開始時に `ClipRestore` を作り、終了時にクリップボードを戻す
- [X] T043 [P] [US1] `crates/perf/src/e2e_clip.rs` に E90（1 MB・20,000 行・CRLF の貼り付けとコピーの時間をそれぞれ QPC で測り ≤ 500 ms、内容の一致）を書く（SC-004、A-008）
- [X] T044 [P] [US2] `crates/perf/src/e2e_ime.rs` に E91〜E93・E96・E98・E99（contracts/perf-cli.md §3：日本語 IME の有無の確認 → `WM_APP + 0x51`(1) → 変換中の表示と下線の画素・本文不変 → 候補一覧の画素判定（phase0 `ime.rs` のキャレット行の下の帯）と確定 1 回 → 選択の置き換え → Esc → 読み取り専用 → F6・タブ 0 個での `ime.enabled` → 最後に `WM_APP + 0x51`(0)）を書く（2026-11-30：E91〜E93・E96・E98・E99 合格、E92 の直した判定も合格）
- [X] T045 [P] [US2] `crates/perf/src/ime.rs`（新規）に `ulide-perf ime [--cycles 30] [--shots <dir>]` を phase0 `src/bin/ime.rs` から移植し（`nihongo` → Space → Space → 候補の画素判定 → 1 → Enter → probe → BackSpace ×3、PWS の前後、10 秒のアイドル CPU、入力ログの `kind = 1` からアプリ内の遅延）、`crates/perf/src/main.rs` にサブコマンドを登録する（contracts/perf-cli.md §4、SC-002、SC-003、SC-005）（2026-11-30：実装済み・実行済み。結果は SC-002・SC-003 合格、SC-005 の PWS の増加が不合格で T050 に残す）
- [X] T046 [P] [US3] `crates/perf/src/e2e_ime.rs` に E95（変換中に別のタブをクリック → 元のタブに確定、切り替え先は不変）を足し、T034 の E94・E97 と合わせて US3 の 3 ステップを揃える（2026-11-30：自動の E95 は合格。2026-12-04 再実行：`e2e --only ime` 9/9 合格で完了とする。人の確認は T049 に残す）
- [X] T047 [P] [US4] `crates/perf/src/e2e_clip.rs` に E88（エディタの右クリック → C、Shift+F10 → P、Alt+E → C）と E89（タブの右クリック → パスのコピー、新規タブではグレー）を書く（2026-11-30：自動の E88・E89 は合格。2026-12-04 再実行：`e2e --only clip` 11/11 合格で完了とする。人の確認は T049 に残す）
- [X] T048 [P] 後退の確認：`ulide-perf startup --runs 20`（中央値 ≤ 100 ms）、`ulide-perf idle`（PWS ≤ 30 MB、CPU ≤ 0.1%）、`target/release/ulide.exe` のサイズ（≤ 10 MB、T001 からの増加）を測り、`specs/005-clipboard-ime/e2e-report.md` に記録する（SC-006、NFR-001〜003）
- [ ] T049 （2026-12-05：拡大率の違うモニターへの移動を除いて実施・合格。モニターが 1 枚のため移動だけ残る：docs/test-records/acceptance-2026-12-05.md §4・§5）quickstart.md §4 の手動確認（メモ帳との往復、表示スケール 100%・150%・200% での `ulide-perf ime --cycles 3 --shots`、拡大率の違うモニターへの移動、変換中の Alt+Tab）を行い、`specs/005-clipboard-ime/e2e-report.md` に結果と画面の保存先を記録する（AC-030 の目視、SC-009、FR-019、A-004）
- [X] T050 Release ビルドで `ulide-perf e2e`（E01〜E99 の全体）と `ulide-perf ime --cycles 30` を実行し、すべて合格（`ime`：`commit_ok` 30・`double_insert` 0・`candidate_below_line` 30・`ime_latency_ms.p95 ≤ 16.7`・`pws_mb.delta ≤ 1.0`・`idle_cpu_pct ≤ 0.1`）であることを確かめて JSON を `specs/005-clipboard-ime/e2e-report.md` に記録する。`quality-gate` を通し、`NOT READY` なら完了としない（2026-11-30：`e2e` 88/88 合格。`ime --cycles 30` は `pws_mb.delta` 1.04〜1.07 ＞ 1.0 で不合格 → PO の判断待ち。e2e-report「再実行」）（2026-11-30 再測定：PO 判断 2026-11-30 の M-11 の修正の後、`ime --cycles 30` は `pws_mb.delta` 0.41 MB で合格、3・60 回も 0.31・0.45 MB で平ら。`commit_ok` 30・`double_insert` 0・`candidate_below_line` 30・p95 7.03 ms・アイドル CPU 0.0000%。`e2e` 全体も合格。e2e-report「M-11 の修正の後の再測定」。T046・T047・T049 の人の確認は別に残る）

**Checkpoint**: 全ユーザーストーリーの受入条件（AC-030、AC-050）と SC-001〜SC-009 が実アプリで確かめられ、記録されている

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup（Phase 1）**：単位 #1〜#4 の完了が前提。T002・T003 は並行可
- **Foundational（Phase 2）**：Phase 1 の後。全ストーリーをブロックする
- **US1（Phase 3）**：Phase 2 の後。他のストーリーに依存しない（MVP）
- **US2（Phase 4）**：Phase 2 の後。US1 と並行可（触るファイルは core の `editor.rs`・controller が重なるため、同じファイルのタスクは順に）
- **US3（Phase 5）**：US2 の後（`ImeState`・`ImeView`・`Window::ime()` を使う）
- **US4（Phase 6）**：US1 の後（`EditCut`／`EditCopy`／`EditPaste` の処理と `Window::clipboard()` を使う）。US2・US3 とは独立（U14 の「変換中は開かない」は `KeyEvent.composing` だけを見る）
- **Polish（Phase 7）**：全ストーリーの後
- **Final**：Polish の後。T034（US3 の早期確認）だけは Phase 5 の中で先に行う

### Within Each User Story

- テスト（表駆動）を先に書いて失敗を確かめる → core → platform-win32 → ui → app の順に通す
- 各 Checkpoint で `cargo test --workspace` を通す

### Parallel Opportunities

- Phase 1：T002・T003
- Phase 2：T004・T005（テスト）、T007・T010・T011・T012（別 crate）
- Phase 3：T013・T014・T015（テスト）
- Phase 4：T020・T021・T022・T023（テスト）
- Phase 5：T030・T031（テスト）
- Phase 6：T035・T036（テスト）
- Phase 7：T039・T040
- Final：T042〜T048（別ファイル。e2e_clip.rs を触る T042・T043・T047、e2e_ime.rs を触る T044・T046 は同じファイル内で順に）

---

## Parallel Example: Phase 2

```text
Task: "T004 [P] crates/core/src/editor.rs に N01〜N07・S01〜S05"
Task: "T007 [P] crates/platform/src/ui.rs に Clipboard・ImeControl・ImeEvent と Window／WindowHandler の追加"
Task: "T010 [P] crates/ui/src/command.rs の is_available"
Task: "T011 [P] crates/perf/src/clip.rs"
```

## Parallel Example: User Story 2

```text
Task: "T020 [P] [US2] crates/core/src/editor.rs に I01〜I06"
Task: "T021 [P] [US2] crates/platform-win32/src/ime.rs に W04〜W06"
Task: "T022 [P] [US2] crates/ui/src/editor_view.rs に U01〜U05・U07・U08"
Task: "T023 [P] [US2] crates/app/src/controller.rs に G14〜G17"
```

---

## Implementation Strategy

### MVP First（User Story 1 のみ）

1. Phase 1・2 を終える（純関数・トレイト・Fake・コマンドの有効化）
2. Phase 3（US1）：コピー・切り取り・貼り付け
3. **止めて確認**：E80〜E87・E90

### Incremental Delivery

1. US1 → 他のアプリとのやり取り（AC-030）
2. US2 → 日本語 IME のインライン入力（AC-050。US1 と合わせて FNC-017・023 の必須部分が揃う）
3. US3 → 変換中の入力の保護（I-22。T034 で `CPS_COMPLETE` の同期性を最初に確かめる）
4. US4 → 右クリック・キーボードのメニューと「パスのコピー」
5. Phase 7・Final で設計書の更新・測定・記録、`quality-gate`

---

## Notes

- 1 行入力（SCR-002・SCR-003・ツリーの名前入力：単位 #7〜#9）は、この単位の `Window::clipboard()`・`ImeEvent`・`normalize_eol`（貼り付けは最初の改行まで）を使い、IME の有効化の条件（R-11）に自分の領域を足す（A-001）
- ターミナル（単位 #12）は Ctrl+Shift+C／V（FNC-031、行末の空白の除去・CR への変換）と、IME の確定文字列のシェルへの送信（UTF-8）を足す。IME の有効化の条件にターミナルを足す
- エラーログ（単位 #11）が入ったら、クリップボードのメモリ確保の失敗（`Internal`）を WARN で記録する（1 分に 1 回まで：TBL-004）
- タスクの完了ごとにチェックを付け、Checkpoint で止めて確かめる
