---
description: "Task list for 001-app-shell-skeleton（起動・画面構成・キー操作の骨格）"
---

# Tasks: 起動・画面構成・キー操作の骨格

**Input**: Design documents from `specs/001-app-shell-skeleton/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)

**Tests**: 含める。spec FR-028（キー対応の表駆動テスト）と憲章 原則 IV（ロジックは GUI なしでテスト）が要求している。ui のロジック（レイアウト・フォーカス・メニュー状態・キー対応・コマンドの有効判定）は単体テスト、画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み）で確認する。

**Organization**: ユーザーストーリー（US1＝起動と画面、US2＝パネル、US3＝キーとメニュー）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-ui`・`ulide-platform`・`ulide-app` の各 `lib.rs`／`main.rs` 先頭に `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` と `ulide-perf` だけ（原則 IV）。
- 移植元は `prototype/phase0/src/main.rs`（以下 `phase0`）。行番号は research.md R-05 の表を参照。計測用の分岐（d2d・gdi・trace・open・term・ime・`--report`）は持ち込まない。
- アイドル時にタイマー・スレッド・ポーリングを作らない（原則 III）。ファイル・レジストリに書き込まない（原則 V）。
- 画面の文言はコードに直書きせず `crates/ui/src/messages.rs` に置く。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1／US2／US3

---

## Phase 1: Setup（ワークスペースの立ち上げ）

**Purpose**: 製品の Cargo workspace とビルド設定（ADR-015、CON-001）

- [X] T001 ルートの `Cargo.toml` を作る：`[workspace] members = ["crates/*"]`、`exclude = ["prototype"]`、`resolver = "3"`、`[workspace.package] edition = "2024"`・`version = "0.1.0"`・`publish = false`、`[workspace.dependencies] windows = { version = "0.61", default-features = false }`・`windows-core = "0.61"`・`ulide-platform = { path = "crates/platform" }` 等、`[profile.release] opt-level = 3, lto = "fat", codegen-units = 1, strip = true, panic = "unwind"`（`prototype/phase0/Cargo.toml` の `[profile.release]` と同一）
- [X] T002 [P] `rust-toolchain.toml` を作る：`[toolchain] channel = "1.100.0"`、`components = ["clippy", "rustfmt"]`、`targets = ["x86_64-pc-windows-msvc"]`（A-023）
- [X] T003 [P] `.cargo/config.toml` を作る：`prototype/phase0/.cargo/config.toml` の内容（`[target.x86_64-pc-windows-msvc] rustflags = ["-C", "target-feature=+crt-static"]`）をそのまま移す
- [X] T004 [P] `.gitignore` に `/target/` を追加する（`prototype/phase0/target` は既存の扱いのまま）
- [X] T005 5 つの crate の雛形を作る（plan.md の Source Code の構成どおり）：`crates/platform/Cargo.toml`（ulide-platform、依存なし、`[features] fake = []`）、`crates/platform-win32/Cargo.toml`（ulide-platform-win32、ulide-platform・windows・windows-core。windows の features は `Win32_Foundation`、`Win32_Graphics_DirectWrite`、`Win32_Graphics_Gdi`、`Win32_Graphics_Dwm`、`Win32_UI_WindowsAndMessaging`、`Win32_UI_HiDpi`、`Win32_UI_Input_KeyboardAndMouse`、`Win32_System_LibraryLoader`、`Win32_System_Registry`、`Win32_System_Threading`）、`crates/ui/Cargo.toml`（ulide-ui、依存は ulide-platform のみ。dev-dependencies に ulide-platform の `fake` feature）、`crates/app/Cargo.toml`（ulide-app、`[[bin]] name = "ulide" path = "src/main.rs"`、ulide-ui・ulide-platform・ulide-platform-win32）、`crates/perf/Cargo.toml`（ulide-perf、`[[bin]] name = "ulide-perf"`、windows・windows-core。features は T041 で追加）。各 `src/lib.rs`／`src/main.rs` は空の雛形
- [X] T006 [P] `crates/app/ulide.exe.manifest` を作る（`requestedExecutionLevel level="asInvoker"`、`<dpiAwareness>PerMonitorV2</dpiAwareness>`、`<activeCodePage>UTF-8</activeCodePage>`、Microsoft.Windows.Common-Controls 6.0.0.0 の dependency）と `crates/app/build.rs`（`cargo:rustc-link-arg-bin=ulide=/MANIFEST:EMBED`、`cargo:rustc-link-arg-bin=ulide=/MANIFESTINPUT:<CARGO_MANIFEST_DIR>\ulide.exe.manifest`、`cargo:rerun-if-changed=ulide.exe.manifest`）（research R-04、A-016）
- [X] T007 `cargo build --workspace` と `cargo build --release -p ulide-app` が通ることを確認する（`prototype/phase0` がルートのワークスペースに巻き込まれないこと）

---

## Phase 2: Foundational（OS 抽象と描画基盤）

**Purpose**: 全ストーリーが使うトレイト・Win32 実装・テーマ・コマンド型

**⚠️ CRITICAL**: このフェーズが終わるまでユーザーストーリーに着手しない

- [X] T008 `crates/platform/src/lib.rs` に `ErrorKind`（M-020 §5 の 12 種）と `PlatformError { kind, code, path }` を定義し、`pub mod ui;`・`#[cfg(feature = "fake")] pub mod fake;` を宣言する
- [X] T009 `crates/platform/src/ui.rs` に [contracts/platform-ui.md](contracts/platform-ui.md) §1〜§5 の型とトレイトを定義する：`PointDip`・`SizeDip`・`RectDip`（`contains`・`intersects` を持つ）・`Color`・`FontRole`・`KeyEvent`・`MouseEvent`・`MouseKind`・`MouseButton`・`CursorShape`・`PopupMenu`・`PopupEntry`・`MenuStyle`・`MenuOutcome`、トレイト `Window`・`Renderer`・`Display`・`WindowHandler`（`&dyn Window` を引数に取る：A-017）
- [X] T010 [P] `crates/platform/src/fake.rs` に `FakeWindow`（`invalidate` の記録、`client_size`・`dpi` の設定、`popup_menu`・`close` の後回し要求の記録）と `RecordingRenderer`（`fill_rect`・`draw_text`・`draw_line`・`stroke_rect` の呼び出しを `Vec<DrawOp>` に記録し、`measure_text` は「文字数 × 7 DIP、高さ 16 DIP」を返す）を実装する
- [X] T011 [P] `crates/platform-win32/src/text.rs` を作る：phase0 の `GdiTextRenderer`（`#[implement(IDWriteTextRenderer)]`、`TranslateColorGlyphRun` の層ごとの描画）・`colorref`／`colorref_f`・`init_dwrite` を移植。フォントは `FontRole::Ui` → `Segoe UI`・12 DIP（9 pt）、ロケール `ja-JP`、`GetSystemFontCollection(false)`（NFR-013）、`DWRITE_WORD_WRAPPING_NO_WRAP`。`(文字列, FontRole)` をキーにした `IDWriteTextLayout` のキャッシュ（推定 `256 + 64 × 文字数` バイト、合計 4 MB を超えたら古い順に破棄：M-11）と `measure`（`GetMetrics` の幅・高さ）を持つ
- [X] T012 `crates/platform-win32/src/render.rs` に `GdiRenderer`（`Renderer` の実装）を作る：phase0 の `DwGdi`・`ensure_dw_target`・`render_dwgdi`・`paint_dwgdi` の `band` 分岐を移植し、`prerender(f)`（クライアント全体のメモリ DC に 1 枚目を描き `full_frame = true`）と `paint_frame(hdc, rcPaint, f)`（`full_frame` なら 1 枚目を `BitBlt` して解放、以降はクライアント幅 × 128 px の帯ごとに背景を塗り → 原点を帯の上端だけずらして `f(self, 帯の矩形 DIP)` → `BitBlt`）を実装する（M-022 §4.2、M-42）。`fill_rect`（色ごとの `HBRUSH` キャッシュ）、`draw_line`・`stroke_rect`（色・太さごとの `HPEN` キャッシュ）、`draw_text`（text.rs のレイアウトを `Draw`、文字色はレンダラーの `color` を差し替え）、`measure_text`。DIP→px は `dpi / 96`。`resize` の失敗は前の大きさのまま続け `OutputDebugStringW` に記録（M-43、A-012）。`SetPropW(hwnd, "ULIDE.RenderBackend", 1)`（M-40）
- [X] T013 `crates/platform-win32/src/window.rs` に `Win32Window` を作る：phase0 の `run()` を分解して移植。`create(handler, dark)`：クラス `ULIDE.Main`（`CS_DBLCLKS`、背景ブラシなし、`IDC_ARROW`）、カーソル位置のモニターの作業領域の 80%（最大 1,600 × 1,000 DIP を `GetDpiForMonitor` で px に）を中央に置いて `WS_OVERLAPPEDWINDOW` を **非表示** で作成、`DWMWA_USE_IMMERSIVE_DARK_MODE`、`GdiRenderer` の作成（失敗は `PlatformError{kind: Internal}`）。`show_and_first_paint()`：`prerender` → `DWMWA_TRANSITIONS_FORCEDISABLED=TRUE` → `ShowWindow(SW_SHOWNORMAL)` → `UpdateWindow` → TRANSITIONS を FALSE に戻す（M-021 §4.2、M-38）。`run_message_loop()`：`GetMessageW` ループ、終了後に描画器（COM）を明示的に drop（phase0 L2066〜2069 の注意）。ウィンドウプロシージャ：`WM_PAINT`（`BeginPaint` → `paint_frame` → `EndPaint` → 最初の 1 回だけ perf.rs の `signal_ready`）、`WM_ERASEBKGND`＝1、`WM_SIZE`（renderer.resize → `handler.resized`）、`WM_GETMINMAXINFO`（480 × 320 DIP）、`WM_SETCURSOR`、`WM_CLOSE`（`handler.close_requested`、`DefWindowProcW` に渡さない）、`WM_DESTROY`（`PostQuitMessage(0)`）。ハンドラーは `RefCell` に入れ、借用は 1 メッセージの処理の間だけにし（phase0 の `with_app` と同じ `try_borrow_mut`）、`popup_menu`・`close` の要求は借用を外した後に実行する（research R-07、A-019）。ハンドラー呼び出しは `catch_unwind` → パニックなら `std::process::abort()`（A-024）。`Window` トレイトの実装（`invalidate`→`InvalidateRect(FALSE)`、`client_size`、`dpi`、`set_title`、`set_cursor`、`capture`、`set_dark_titlebar`、`popup_menu`、`close`）
- [X] T014 [P] `crates/platform-win32/src/input.rs` を作る：`WM_KEYDOWN`／`WM_SYSKEYDOWN`／`WM_KEYUP`／`WM_SYSKEYUP` → `KeyEvent`（`GetKeyState` で Ctrl／Shift／Alt、`repeat` は lParam bit30、`composing` はこの単位では常に false）、マウスのメッセージ → `MouseEvent`（px → DIP）。window.rs から呼び、`key_down` が false を返したら `DefWindowProcW` へ（Alt+F4・Alt+Space が OS 標準どおり動くこと）。Alt・F10 は true を返して `DefWindowProcW` に渡さない（システムメニューのモードに入らない）
- [X] T015 [P] `crates/platform-win32/src/theme.rs` と `crates/platform-win32/src/lib.rs` を作る：`Win32Display::apps_use_light_theme()`（`RegGetValueW(HKCU, "Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme", RRF_RT_REG_DWORD)`、読み取りのみ、失敗は None：I-02）、`set_dark_titlebar`、`init_process()`（`SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`：I-01）、`fatal_message_box(text)`（`MessageBoxW`、E-901 の文言は呼び出し側から受け取る：I-23）
- [X] T016 [P] `crates/platform-win32/src/perf.rs` を作る：`signal_ready()`＝環境変数 `ULIDE_PERF_READY` があれば `OpenEventW(EVENT_MODIFY_STATE, false, 名前)` → `SetEvent` → `CloseHandle`、無ければ・開けなければ何もしない（M-06、contracts/platform-ui.md §7）
- [X] T017 [P] `crates/ui/src/theme.rs` を作る：`Theme` 構造体と `LIGHT`／`DARK`（00_Screen_Common §3.10 の全トークンと M-035 §5 のターミナル 16 色）、`resolve_theme(setting: Option<ThemeSetting>, os_light: impl FnOnce() -> Option<bool>) -> &'static Theme`。単体テスト：setting 優先、None で OS に従う、取得失敗でライト
- [X] T018 [P] `crates/ui/src/messages.rs` を作る：製品名「Ultra Lightweight IDE」、タイトルの書式「{name} — Ultra Lightweight IDE」、ツリーの案内「フォルダが開かれていません（Ctrl+Shift+O）」、ターミナルの見出し「ターミナル」と案内「ターミナルは起動していません。メニュー［ターミナル］→［ターミナルを開く］で起動します。」、新規タブ名「無題-{n}」、E-901 の文言（00_Screen_Common §3.2.2）
- [X] T019 [P] `crates/ui/src/command.rs` を作る：`Command`（data-model.md §5 の列挙子）、`name()`（07 共通 §5 の名前）、`is_available()`（ViewToggleTree・ViewToggleTerminal・ViewFocusNext・ViewFocusPrev・ViewResizePanel・AppExit だけ true：A-018）、`CommandContext`、`is_enabled(&CommandContext)`（`is_available()` かつ M-034 §4.5 の条件）。単体テスト：全列挙子の `name()` が一意、この単位の `CommandContext` で有効なコマンドの集合が上記 6 つと一致

**Checkpoint**: 基盤が揃い、ストーリーの実装を始められる

---

## Phase 3: User Story 1 - 起動してすぐ作業画面が出る (Priority: P1) 🎯 MVP

**Goal**: 設定なしで起動し、メニューバー・ツリー（案内）・「無題-1」タブとエディタ・ステータスバーが白い画面なしで出て、キーを受け付ける。×／Alt+F4 で終了する。アイドル時は何もしない

**Independent Test**: Release の `ulide.exe` を起動して画面を取り込み、4 領域があり・ターミナルが無く・子プロセスが 0 であること、Alt+F4 で終了することを確かめる（E2E の E01・E13）

### Tests for User Story 1

- [X] T020 [P] [US1] `crates/ui/src/shell.rs` の `#[cfg(test)]` に `Layout` の単体テストを書く（data-model.md §2）：1200 × 800 DIP でツリー表示・ターミナル非表示の各矩形、ツリー幅の範囲（119→120、0.6 倍超え→0.6 倍）、ターミナル初回 30%・範囲 80〜80%、非表示時にエディタが左端・下端まで広がること、最小 480 × 320 で負の値が出ないこと
- [X] T021 [P] [US1] `crates/ui/tests/startup_paint.rs` に `RecordingRenderer` を使った描画テストを書く：起動直後の `Shell::paint` がメニューバー・ツリー・タブバー・エディタ・ステータスバーの矩形を `chrome_bg`／`bg` で塗り、「無題-1」とツリーの案内文を描き、ターミナルの見出しを描かないこと。`dirty` が一部の帯のとき、交差しない領域を描かないこと（CON-004）

### Implementation for User Story 1

- [X] T022 [US1] `crates/ui/src/shell.rs` に `PanelState`（初期値 data-model §1）、`Layout` と純関数 `Shell::layout(client, &PanelState) -> Layout`、`Area`（初期 Editor）、`Shell::new(theme)` を実装する
- [X] T023 [US1] `crates/ui/src/shell.rs` に `Shell::paint(&mut self, r, dirty)` を実装する：交差する領域だけ描く。メニューバー（`chrome_bg`、5 つの見出しを `chrome_fg` で。見出しの x 範囲を `measure_text` で測って保持＝後の当たり判定用）、ツリー（`chrome_bg`＋案内文）、分割線（`chrome_hover`）、タブバー（`chrome_bg`、アクティブなタブ「無題-1」を `tab_active_bg`、幅＝文字幅＋40 を 80〜240 に収める。閉じるボタンは描かない：A-013）、エディタ（`bg`）、ステータスバー（`chrome_bg`、項目なし：A-007）、フォーカス中の領域に 1 DIP の `focus_border`（`stroke_rect`）。`Shell::title()` が「無題-1 — Ultra Lightweight IDE」を返す
- [X] T024 [US1] `crates/app/src/controller.rs` に `AppState`（data-model §9）と `AppHandler`（`WindowHandler` の実装）を作る：`paint` → `shell.paint`、`resized` → `win.invalidate(None)`、`close_requested` → `win.close()`、`key_down`／`key_up`／`mouse`／`menu_result` はこの時点では false／何もしない（US2・US3 で実装）、`dispatch(cmd, win)` の骨格（後続単位のコマンドは何もしない：FR-027）
- [X] T025 [US1] `crates/app/src/main.rs` に起動手順を実装する（M-001 §4.1 の 1・2・5・6・7・9、plan.md「実装の要点」2）：`#![windows_subsystem = "windows"]`、`init_process()` → `resolve_theme(None, || Win32Display.apps_use_light_theme())` → `Shell::new` → `Win32Window::create(Box::new(AppHandler), theme.is_dark)`（失敗は `fatal_message_box(E-901)` → `exit(1)`）→ `set_title` → `show_and_first_paint()` → `run_message_loop()` → `exit(code)`。コマンドライン引数は読まない（M-14）
- [X] T026 [US1] `cargo build --release -p ulide-app` で `target\release\ulide.exe` を作り、起動して 4 領域・白い画面が出ないこと・Alt+F4 と × で終了することを目視で確認し、exe サイズ（≤ 10,000,000 バイト、目安 1 MB 未満）を記録する

**Checkpoint**: US1 だけで「軽い IDE の枠が起動する」状態（MVP）

---

## Phase 4: User Story 2 - パネルの開閉とサイズ変更 (Priority: P2)

**Goal**: Ctrl+B／Ctrl+@／メニューでパネルを開閉し、分割線のドラッグと Ctrl+Shift+←→ で大きさを変え、エディタの領域がその分だけ変わる

**Independent Test**: Ctrl+B を 2 回押すとツリーが消えて戻る、分割線のドラッグ・Ctrl+Shift+→ で分割線とエディタの左端が同じだけ動く（E2E の E02〜E07）

### Tests for User Story 2

- [X] T027 [P] [US2] `crates/ui/src/shell.rs` の `#[cfg(test)]` にパネル操作の単体テストを書く：`ViewToggleTree` 2 回で直前の幅に戻る、ツリーにフォーカスがあるとき閉じるとエディタへ、`ViewToggleTerminal` で表示するとフォーカスがターミナルへ（A-011）・`ViewToggleTree` で表示してもフォーカスは動かない、`ViewResizePanel(+16)`／`(-16)` がフォーカス中のパネル（ツリー：幅、ターミナル：高さ）に効き範囲で止まる（A-010）、エディタにフォーカスがあるとき `ViewResizePanel` は何もしない、ウィンドウを縮めても `tree_width` の値は変わらずレイアウトだけ収まる
- [X] T028 [P] [US2] `crates/ui/src/shell.rs` の `#[cfg(test)]` にマウスの単体テストを書く：分割線上で `cursor_at` が `SizeWE`（ツリー）／`SizeNS`（ターミナル）、分割線のドラッグ（Down → Move +80 → Up）でツリー幅が +80（範囲内）、各領域のクリックでフォーカスが移る（A-009）

### Implementation for User Story 2

- [X] T029 [US2] `crates/ui/src/shell.rs` に `Shell::apply(&mut self, cmd: &Command) -> bool`（状態が変わったら true）を実装する：`ViewToggleTree`・`ViewToggleTerminal`（data-model §3 のフォーカス規則）・`ViewResizePanel(d)`（フォーカスがツリーなら幅、ターミナルなら高さを d DIP 変えて範囲に収める）
- [X] T030 [US2] `crates/ui/src/shell.rs` にターミナルパネルの描画を追加する：分割線、見出し 22 DIP（`chrome_bg`、「ターミナル」）、本体（`bg`、案内文：A-004）。シェルは起動しない
- [X] T031 [US2] `crates/ui/src/shell.rs` に `Shell::on_mouse(&mut self, e: &MouseEvent) -> MouseResult`（`capture(bool)` の要否と再描画の要否を返す）と `cursor_at` を実装する：分割線の当たり判定（幅 4 DIP）、ドラッグ中は `SplitterDrag { which, start_pos, start_size }` を保持してパネルの大きさを更新、領域のクリックでフォーカス移動
- [X] T032 [US2] `crates/app/src/controller.rs` の `dispatch` に `ViewToggleTree`・`ViewToggleTerminal`・`ViewResizePanel` を実装し（`shell.apply` → 変化したら `win.invalidate(None)`）、`mouse`・`cursor_at` を `shell` に委ねる（ドラッグ開始・終了で `win.capture`）

**Checkpoint**: US1・US2 がそれぞれ単独で確認できる

---

## Phase 5: User Story 3 - キーボードだけで操作の入口に届く (Priority: P3)

**Goal**: ASM-059 の全キー対応、F6 のフォーカス巡回、Alt／F10／Alt＋英字のメニュー、5 メニューのポップアップ（後続単位の項目はグレー）

**Independent Test**: Alt でメニューバーに下線、Alt+V →「ファイルツリー」でツリーが閉じる、F6 でフォーカス枠が巡回、後続単位のキーでは何も起きない（E2E の E08〜E12）。キー対応の全行は表駆動テスト

### Tests for User Story 3

- [X] T033 [P] [US3] `crates/ui/tests/keymap.rs` に [contracts/keymap.md](contracts/keymap.md) §1 の K01〜K47 を 1 行 1 ケースの表駆動テストで書く（テスト名に K 番号を入れる。例 `k19_ctrl_oem3_toggles_terminal`）
- [X] T034 [P] [US3] `crates/ui/tests/menus.rs` にメニュー定義のテストを書く（contracts/keymap.md §3）：メニュー数 5・見出しとアクセスキー、各メニューの項目数と区切り線の位置、各項目のショートカット表示が `BINDINGS` と一致、この単位の `CommandContext` で有効な項目が「ファイルツリー・ターミナル・次の領域へ・前の領域へ・終了」の 5 つだけ
- [X] T035 [P] [US3] `crates/ui/src/shell/menu.rs` の `#[cfg(test)]` にメニューバーの状態遷移テストを書く（contracts/keymap.md §2 の M01〜M07、data-model §4）：Alt 単独（押下→離し、間に他のキーがあれば入らない）、F10、Alt+F/E/W/V/T、←→ の折り返し、Esc で `return_focus` に戻る、`MenuOutcome::MoveLeft/MoveRight` で隣を開く、`Cancelled` で `Focused` に戻る
- [X] T036 [P] [US3] `crates/ui/src/shell.rs` の `#[cfg(test)]` にフォーカス巡回のテストを書く：F6／Shift+F6 が表示中の [Tree, Editor, Terminal] だけを巡回（ターミナル非表示時は Tree ↔ Editor）、IME 変換中（`composing`）のキーはコマンドにならない

### Implementation for User Story 3

- [X] T037 [US3] `crates/ui/src/keymap.rs` を作る：`KeyChord`、`Scope`、静的な `BINDINGS`（M-034 §4.2、VK_OEM_3＝0xC0）、`lookup(area, chord, composing) -> KeyAction`（data-model §6 の判定順、ターミナルで IDE が処理するキーは M-034 §4.3）、静的な `MENUS: [MenuDef; 5]`（00_Screen_Common §3.7）、ショートカット表示文字列の生成（`Ctrl+@` 表記）
- [X] T038 [US3] `crates/ui/src/shell/menu.rs` を作る：`MenuBarState`（Inactive／Focused／Open）、`return_focus`、Alt 単独の判定（`key_down(VK_MENU)` 後に他のキーが来たら取り消し、`key_up(VK_MENU)` で Focused）、見出しの描画（Focused・Open・Alt 押下中だけアクセスキーに下線、選択中の見出しは `chrome_hover`）、`MenuDef` → `PopupMenu` の変換（`id`＝項目の通し番号、`enabled`＝`is_enabled(ctx)`、`anchor`＝見出しの左下）、`MenuOutcome` の処理
- [X] T039 [US3] `crates/ui/src/shell.rs` に `Shell::on_key_down`／`on_key_up(&KeyEvent, &CommandContext) -> InputResult`（`commands: Vec<Command>`、`open_menu: Option<PopupMenu>`、`repaint: bool`）を実装する（M-029 §4.3）：IME 変換中は素通し → Alt+F4 は `AppExit` → メニューバーの処理（Alt／F10／Alt＋英字／MenuBar フォーカス中の ←→↓Enter Esc）→ `keymap::lookup` → `ViewFocusNext`／`Prev` は Shell 内で巡回 → `PassToView`／`PassToShell` は何もしない（シェルへの送信は単位 #12）。メニュー見出しのクリックで `Open`
- [X] T040 [US3] `crates/platform-win32/src/menu.rs` を作り window.rs に組み込む：`popup_menu` の後回し処理で `CreatePopupMenu` → 各項目を `MF_OWNERDRAW`（無効は `MF_GRAYED`）で追加 → `WH_MSGFILTER` フック（`SetWindowsHookExW`、スレッド ID 指定）を掛ける → `TrackPopupMenuEx(TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN)` → フックを外す → `DestroyMenu` → `handler.menu_result(Selected(id)／Cancelled／MoveLeft／MoveRight)`。フックは `MSGF_MENU` 中の `WM_KEYDOWN` の ←／→ で、サブメニューの無い位置なら方向を記録して `EndMenu`。`WM_MEASUREITEM`／`WM_DRAWITEM` は Segoe UI 9 pt の `HFONT`（DPI に合わせて作成）と `MenuStyle` の不透明色で、ラベル（`&` なしでアクセスキーに下線）・右寄せのショートカット・区切り線を GDI で描く（無効項目は `MenuStyle.disabled`＝`line_number` 色：A-020）（research R-08）
- [X] T041 [US3] `crates/app/src/controller.rs` の `key_down`／`key_up`／`menu_result` を実装する：`shell.on_key_*` の結果を `dispatch` に流し、`open_menu` があれば `win.popup_menu(menu, MenuStyle{chrome_bg, chrome_fg, chrome_hover, line_number})`、`repaint` なら `win.invalidate(None)`。`menu_result(Selected(id))` → 項目のコマンドを `dispatch`。`AppExit` → `win.close()`。`is_available()` が false のコマンドは何もしない（FR-027）。処理したキーは true を返す

**Checkpoint**: 3 つのストーリーがすべて単体で動く

---

## Phase 6: E2E・測定ツール（ulide-perf の最小版）

**Purpose**: 最終フェーズの E2E と NFR の測定に使う道具（配布物外。M-037 の部分集合：research R-09、A-021）

- [X] T042 `crates/perf/Cargo.toml` に windows の features（`Win32_Foundation`、`Win32_System_Threading`、`Win32_System_ProcessStatus`、`Win32_System_Diagnostics_ToolHelp`、`Win32_System_Performance`、`Win32_System_SystemInformation`、`Win32_UI_Input_KeyboardAndMouse`、`Win32_UI_WindowsAndMessaging`、`Win32_UI_HiDpi`、`Win32_Graphics_Gdi`、`Win32_System_Registry`、`Win32_Security`）を追加し、`crates/perf/src/proc.rs` を作る：名前付きイベントの作成と `ULIDE_PERF_READY` を付けた `CreateProcessW`（直前の QPC＝t0）、READY 待ち（最大 10 秒、QPC＝t1）、`EnumWindows`＋`GetWindowThreadProcessId`＋クラス名 `ULIDE.Main` でウィンドウ検索、PWS・コミット（phase0 `src/bin/ime.rs` の `private_ws` L153 を `PROCESS_MEMORY_COUNTERS_EX2` に）、`GetProcessTimes`、Toolhelp で子プロセス数、`WM_CLOSE` → 最大 5 秒待ち → 超えたら `TerminateProcess`
- [X] T043 [P] `crates/perf/src/input.rs` を作る：phase0 `src/bin/ime.rs` の `key`（L134）・`ensure_foreground`（L306）と `src/bin/latency.rs` の `key_inputs`（L177）を移植し、修飾キー付きの和音（Ctrl／Shift／Alt の押下 → キー → 離す）とマウスのドラッグ（`MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` で移動・押下・移動・離す）を送る関数にする
- [X] T044 [P] `crates/perf/src/capture.rs` を作る：phase0 `src/bin/ime.rs` の `capture`（L196、GDI の画面取り込み）と `screenshot`（L256、BMP 保存）を移植し、`pixel(x, y) -> u32` と `near(a, b, tol=8)` の比較、テーマ色の決定（`AppsUseLightTheme` の読み取り。ui の配色表と同じ値を定数で持つ）を加える
- [X] T045 `crates/perf/src/main.rs` に [contracts/perf-cli.md](contracts/perf-cli.md) のサブコマンド `startup`（`--runs`、`--rammap`：各回の前に `<path> -Et`）・`idle`（READY＋10 秒から 60 秒、1 秒ごと）・`e2e`（E01〜E13、`--shots`）を実装する。座標は data-model §2 のレイアウトとウィンドウの DPI（`GetDpiForWindow`）・`ClientToScreen` から求める。p95 は最近傍順位法（M-58）。出力は 1 行 JSON（手書き）を標準出力、要約を標準エラー。終了コード 0／1／2

---

## Phase 7: Polish & Cross-Cutting Concerns

- [X] T046 [P] 設計書に具体化を追記する（原則 VI）：`docs/02_Detailed_Design/11_Module_Design/M-020_platform.md`（`WindowHandler` を `ulide-platform` に置き、各メソッドに `&dyn Window` を渡す：A-017）、`M-021_win32_window.md` §5（同、後回し処理：A-019、クラス名 `ULIDE.Main`）、`M-034_ui_keymap.md` §4.5（`CommandContext` と `is_available`：A-018）、`M-029_ui_shell.md`（`on_key_*` が返す `InputResult`）。各 1〜2 行、改訂履歴に 1 行
- [X] T047 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` をすべて通す
- [X] T048 依存方向を確認する：`cargo tree -p ulide-ui -e normal` に ulide-platform 以外の ulide-* と windows が出ない、`cargo tree -p ulide-platform -e normal` が依存なし。`unsafe` が `crates/platform-win32` と `crates/perf` 以外に無いことを `grep -rn "unsafe" crates/ui crates/app crates/platform` で確認する
- [X] T049 [quickstart.md](quickstart.md) の §1・§2 を実行し、期待どおりであることを確認する（OS のアプリモードをダークにした起動も含む）

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを SendInput と画面取り込みで操作し、各ストーリーの受入条件と性能予算を確かめる（憲章「開発フローと品質ゲート」。Playwright は使わない）

- [X] T050 [P] [US1] `cargo build --release -p ulide-app -p ulide-perf` の後、`target\release\ulide-perf.exe e2e --shots target\e2e-shots` の E01（起動直後の 4 領域・ターミナル無し・子プロセス 0：AC-001）と E13（Alt+F4 で終了・残存プロセス無し）が合格することを確認する（`crates/perf/src/main.rs`）
- [X] T051 [P] [US2] 同じ実行の E02〜E07（Ctrl+B の開閉、Ctrl+@ の開閉とフォーカス、Ctrl+Shift+→ と分割線のドラッグでエディタの左端が同じだけ動く：AC-002、SC-006）が合格することを確認する
- [X] T052 [P] [US3] 同じ実行の E08〜E12（F6 の巡回、Alt の下線、Alt+V からツリーを閉じる、無効項目のグレー、後続単位のキーで何も起きない：FR-020〜027、AC-076・AC-105 のこの単位の部分）が合格することを確認する
- [X] T053 [P] [US1] 性能を測る（基準機 DEP-001）：`ulide-perf startup --runs 20`（ウォーム）、管理者権限があれば `ulide-perf startup --runs 20 --rammap <RAMMap64.exe>`（コールド、NFR-001 ≤ 100 ms）、`ulide-perf idle`（NFR-002 PWS ≤ 30 MB、NFR-004 CPU ≤ 0.1%、子プロセス 0）、exe サイズ（NFR-003）。結果の JSON・日時・機器・条件を `specs/001-app-shell-skeleton/e2e-report.md` に記録する（コールドを測れなかった場合はその理由とウォームの値を記録）
- [X] T054 E2E（E01〜E13）と測定をすべて Release ビルドで通し、`e2e-report.md` に合否をまとめ、`quality-gate` を実行して READY を得る（NOT READY のまま完了にしない）

**Checkpoint**: 全ストーリーの受入条件と NFR-001〜004 を実アプリで確認済み

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup（Phase 1）**：依存なし。T001 → T005 → T007 の順。T002・T003・T004・T006 は並行可
- **Foundational（Phase 2）**：Setup の完了が前提。T008 → T009 → {T010, T011, T014, T015, T016, T017, T018, T019} → T012（T011 を使う）→ T013（T012・T014・T016 を使う）
- **US1（Phase 3）**：Foundational の完了が前提
- **US2（Phase 4）**：US1 の `Shell`・`Layout`・`AppHandler`（T022〜T024）が前提（同じファイルを拡張するため）
- **US3（Phase 5）**：US1 が前提。US2 とは独立（ただし shell.rs・controller.rs を共有するので、同時に進める場合は編集の衝突に注意）
- **E2E ツール（Phase 6）**：Setup の完了だけが前提（IDE のコードに依存しない）。Phase 3〜5 と並行して進められる
- **Polish（Phase 7）**：Phase 3〜6 の完了が前提
- **Final（Verification）**：すべての完了が前提。最後の関門

### User Story Dependencies

- **US1（P1）**：Foundational の後すぐ。他のストーリーに依存しない
- **US2（P2）**：US1 の Shell の土台の上に乗る。US3 には依存しない（パネルの開閉はキー Ctrl+B／Ctrl+@ の仮の経路として、T032 の時点では controller から直接 `dispatch` してテストしてよい。キー経路は US3 の T041 で完成）
- **US3（P3）**：US1 の上に乗る。US2 のコマンドが無くてもメニュー・キー対応は検証できる（表駆動テスト）

### Within Each User Story

- テスト（T020・T021、T027・T028、T033〜T036）を先に書き、失敗を確認してから実装する
- ui のロジック → app の controller の順

### Parallel Opportunities

- Phase 1：T002・T003・T004・T006
- Phase 2：T010・T011・T014・T015・T016・T017・T018・T019（すべて別ファイル）
- Phase 3〜5：各フェーズのテストタスク（[P]）
- Phase 6（E2E ツール）全体を Phase 3〜5 と並行
- Final：T050〜T053 は同じツールの別項目なので並行して確認可

---

## Parallel Example: Phase 2

```text
Task: "T011 text.rs（GdiTextRenderer の移植）in crates/platform-win32/src/text.rs"
Task: "T014 input.rs in crates/platform-win32/src/input.rs"
Task: "T017 theme.rs in crates/ui/src/theme.rs"
Task: "T019 command.rs in crates/ui/src/command.rs"
```

## Parallel Example: User Story 3

```text
Task: "T033 K01〜K47 の表駆動テスト in crates/ui/tests/keymap.rs"
Task: "T034 メニュー定義のテスト in crates/ui/tests/menus.rs"
Task: "T035 メニューバーの状態遷移テスト in crates/ui/src/shell/menu.rs"
```

---

## Implementation Strategy

### MVP First（User Story 1 のみ）

1. Phase 1（Setup）→ Phase 2（Foundational）
2. Phase 3（US1）→ T026 で起動・終了・exe サイズを確認
3. ここで Phase 6 の `ulide-perf startup`／`idle` を先に作れば、NFR-001〜004 を早期に確認できる（推奨：予算超過を早く見つける）

### Incremental Delivery

1. Setup ＋ Foundational → 描画基盤
2. US1 → 起動して枠が出る（MVP）
3. US2 → パネルの開閉・サイズ変更
4. US3 → キー対応・メニュー
5. E2E ツール → Polish → Final Verification

---

## Notes

- 予算を超えたら基準目標を緩めない。対処は 03 §6.2 の順（遅延初期化 → キャッシュ縮小 → 依存の削除 → 機能の分離 → スコープ縮小）
- Phase 0 で踏んだ落とし穴：COM オブジェクトを thread_local に残したままプロセスを終えると終了コードが壊れる（ループ後に明示的に drop）、ShowWindow 中の再入（借用は 1 メッセージの間だけ）、RAMMap は `-Et`（`-Es` ではキャッシュが空にならない）
- この単位で作らないもの：設定ファイル、退避・ロック、エラーログ、ターミナルのシェル、文字入力、タブ操作、`WM_DPICHANGED` への追従（各後続単位）
