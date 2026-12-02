---
description: "Task list for 002-text-editing-basics（テキスト編集の基本）"
---

# Tasks: テキスト編集の基本（入力・カーソル・選択・Undo・行番号・Unicode／高 DPI）

**Input**: Design documents from `specs/002-text-editing-basics/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1（`specs/001-app-shell-skeleton/tasks.md`）の全タスクが完了していること**（Phase 1 の core だけは単位 #1 と並行して作れる）。

**Tests**: 含める。憲章 原則 IV と NFR-019（編集バッファの操作は決定表の全条件列を表駆動テスト）、spec SC-003 が要求している。core は contracts/core-editor.md の E01〜E44・B01〜B08、ui は Fake（`FakeShaper`／`FakeWindow`／`RecordingRenderer`）で描画命令・当たり判定・無効化範囲を確かめる。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ EditorProbe）で確かめる。

**Organization**: ユーザーストーリー（US1＝入力・削除・移動、US2＝選択、US3＝Undo、US4＝行番号・現在行・自動インデント、US5＝Unicode、US6＝高 DPI）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` と `ulide-perf` だけ。`ulide-core` は OS・GUI・`ulide-platform` に依存しない（原則 IV）。
- 単位 #1 の既存の契約（`specs/001-app-shell-skeleton/contracts/`）は変えない。トレイトへの追加はデフォルト実装付き（contracts/platform-ui-ext.md）。
- 入力経路（`key_down`／`char_input`／`mouse` → `apply` → 無効化）でファイル I/O・内容全体の走査・全行のレイアウトをしない（FR-031）。アイドル時のタイマーを作らない（FR-033）。
- 移植元は `prototype/phase0/src/`（research.md R-14 の表）。計測用の分岐は持ち込まない。
- 画面の文言（「行 {l}, 列 {c}」）は `crates/ui/src/messages.rs` に置く。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US6

---

## Phase 1: Setup（ulide-core の新設）

**Purpose**: core crate と依存の追加（research R-01、R-02）

- [X] T001 ルートの `Cargo.toml` の `[workspace.dependencies]` に `ropey = { version = "1.6.1", default-features = false, features = ["simd"] }`、`unicode-segmentation = "1.12"`、`ulide-core = { path = "crates/core" }` を追加する（単位 #1 の行は変えない）
- [X] T002 `crates/core/Cargo.toml`（パッケージ名 `ulide-core`、`edition.workspace = true`、依存は `ropey`・`unicode-segmentation` の workspace 参照のみ）と `crates/core/src/lib.rs`（`#![forbid(unsafe_code)]`、`pub mod buffer; pub mod undo; pub mod editor;`）を作る
- [X] T003 `cargo build -p ulide-core` と `cargo tree -p ulide-core` を実行し、外部依存が ropey・unicode-segmentation（と推移的依存）だけで、ライセンスが MIT／Apache-2.0 であることを確認する（原則 II。結果は T066 の記録に含める）

---

## Phase 2: Foundational（バッファ・OS 抽象・エディタ表示の土台）

**Purpose**: すべてのストーリーが使う Buffer・Selection・TextShaper・EditorView の骨組みと、controller への接続

**⚠️ CRITICAL**: 単位 #1 の完了と、この Phase の完了まで、ユーザーストーリーの作業を始めない

### core

- [X] T004 [P] `crates/core/src/buffer.rs` に `Eol`・`EolSummary`・`Edit`・`BufferSnapshot`・`Buffer`（data-model §1）と `new_untitled`・`from_loaded`（BRL-002 の決定表）・`len`・`line_count`・`line_text`（CRLF の CR を除く）・`line_start`・`line_end`・`line_eol`・`line_of`・`insert`・`remove`（`Edit` を返し、`lf_count`／`crlf_count`／`revision` を更新）・`new_eol`・`eol_summary`・`revision`・`snapshot`・`content_hash`（FNV-1a）を実装する（M-004、contracts/core-editor.md §1）。範囲外は `debug_assert` ＋ リリースでは丸める
- [X] T005 [P] `crates/core/src/buffer.rs` の `#[cfg(test)]` に B01（`from_loaded` の new_eol）・B02（行と改行：空、`a`、`a\n`、`a\r\nb`、`a\rb`、`a\n\nb`）・B06（ランダムな 1,000 回の編集で eol_summary が全体の数え直しと一致）・B07（Edit の逆適用で元に戻る）・B08（revision の単調増加）を表駆動で書く
- [X] T006 `crates/core/src/editor.rs` に `Selection`・`MoveDir`・`EditCmd`・`ViewMetrics`・`EditOutcome`・`EditRejected`・`EditorState`（data-model §3・§5）の型と `new_untitled`・`cursor_line_col` を定義し、`apply` は空の `match` の雛形にする（T004 に依存）

### platform（OS 抽象への追加：contracts/platform-ui-ext.md）

- [X] T007 `crates/platform/src/ui.rs` に `FontRole::Editor`、`MouseKind::Wheel { delta, horizontal }`、`MouseEvent.time_ms`、`CursorShape::IBeam`、`TimerId`、`FontMetrics`、`ShapedLine`、`LayoutHandle`、`LayoutKey`、`ColorRun`、`EditorProbe`（contracts/perf-cli.md §3 の項目）、トレイト `TextShaper`（`font_metrics`・`shape_line`・`measure`）を追加し、`Window` に `shaper`・`set_timer`・`kill_timer`・`double_click_ms`・`double_click_size`・`wheel_scroll_lines`、`Renderer` に `draw_shaped`、`WindowHandler` に `char_input`・`dpi_changed`・`timer`・`capture_lost`・`probe`（デフォルト実装）を追加する。単位 #1 の既存のメソッド・テストは変えない
- [X] T008 `crates/platform/src/fake.rs` に `FakeShaper`（半角 8 DIP、CJK・かな・全角記号・絵文字の書記素は 16 DIP、`line_h` 20、`digit_w`／`space_w` 8、タブは次の 32 DIP の倍数、`stops` は書記素境界ごと。書記素の判定は文字種の簡易表で行い、ulide-platform に依存を増やさない）を追加し、`FakeWindow` に `shaper()`・タイマーの記録・`double_click_ms`=500・`wheel_scroll_lines`=3、`RecordingRenderer` に `draw_shaped` の記録を追加する（T007 に依存）

### platform-win32（TextShaper と描画）

- [X] T009 `crates/platform-win32/src/text.rs` に `TextCache`（`Rc<RefCell<..>>` で `GdiRenderer` と共有。`LayoutKey` → `(IDWriteTextLayout, 推定バイト)` の LRU、上限 4 MB：M-11）とエディタのテキスト形式（`Cascadia Mono` を `FindFamilyName` で確認し無ければ `Consolas`、11 pt＝14.667 DIP、`DWRITE_WORD_WRAPPING_NO_WRAP`、ロケール `ja-JP`、`SetIncrementalTabStop(4 × space_w)`）を作り、`TextShaper` を実装する：`shape_line` は `CreateTextLayout` → `GetClusterMetrics` → UTF-16 長さを UTF-8 オフセットへ変換しながら x を累積して `stops` を作る、`font_metrics` は `GetMetrics`（デザイン単位 → DIP、`line_h` は現在の DPI の物理ピクセルへ丸めて DIP に戻す：R-07）と「0」・空白の幅、`measure` は単位 #1 の `measure_text` と同じ値（← phase0 `init_dwrite`、research R-05）
- [X] T010 `crates/platform-win32/src/render.rs` に `draw_shaped`（キャッシュから `IDWriteTextLayout` を取り出して AddRef で複製してから借用を外し、`runs` を `SetDrawingEffect` で設定して単位 #1 の `GdiTextRenderer` で `Draw`。キャッシュに無ければ同じテキストで作り直す）を実装し、`Win32Window` に `shaper()`（`TextCache` を返す）を実装する（T009 に依存）
- [X] T011 `crates/platform-win32/src/window.rs` に `WM_CHAR`（上位サロゲートを保持して下位と結合、0x20 未満・0x7F は捨てる → `char_input`）、`VK_PROCESSKEY`（0xE5）の `WM_KEYDOWN` を `key_down` に渡さない処理、`WM_MOUSEWHEEL`／`WM_MOUSEHWHEEL`（画面座標 → クライアント DIP、Shift＋縦は横）、`WM_TIMER`、`WM_CAPTURECHANGED`、`MouseEvent.time_ms`（`GetMessageTime`）、`set_timer`／`kill_timer`／`double_click_ms`／`double_click_size`／`wheel_scroll_lines`（失敗は 3）を実装する（research R-08、R-09）

### ui（エディタ表示の骨組み）

- [X] T012 `crates/ui/src/editor_view/line_cache.rs` に `LineCache`（キー `(line, revision)`、表示行 ± 64 行を超えたら捨てる）と `LineEntry`（data-model §6.2）を実装する。表示用テキストの作成は、まずそのまま（制御文字・長い行は US5・US1 の後続タスク）とし、`TextShaper::shape_line` を呼ぶ。`x_of(pos)`／`pos_at_x(x)` を `stops` の二分探索で実装する（書記素境界が DirectWrite のクラスタの内側なら、そのクラスタの左端に寄せる：R-05）（T007 に依存）
- [X] T013 `crates/ui/src/editor_view.rs` に `EditorView`（data-model §6）を作り、`paint(r, &EditorState, rect, focused)` で、背景 → 見えている行の本文（`draw_shaped`）→ キャレット（幅 2 DIP、`caret` 色、点滅なし）を描く。行の y・表示行数・本文の矩形は data-model §6.1 のとおり（ガターは US4、スクロールバーは US1 の後続で加えるため、ここではガター幅 0）。`metrics` は `shaper().font_metrics(FontRole::Editor)` で取得（T012 に依存）
- [X] T014 `crates/ui/src/command.rs` に `Command::EditorInput(EditInput)`・`Command::EditorMouse(MouseInput)` を追加し（`EditInput`／`MouseInput` は M-030 §5）、`is_available()` に `EditUndo`・`EditRedo`・`EditSelectAll` を加える。`is_enabled` は M-034 §4.5 のまま（タブ 0 個／読み取り専用の条件）。単位 #1 の `crates/ui` のコマンド・メニューのテストを更新して、［編集］の［元に戻す］［やり直し］［すべて選択］が有効になることを確認する（FR-018）
- [X] T015 `crates/ui/src/shell.rs` を変更し、エディタ領域の描画・入力（`PassToView` のキー、文字、エディタ領域のマウス）を `EditorView` に委ね、エディタ上の `cursor_at` で `CursorShape::IBeam` を返す。`WindowHandler::char_input` はフォーカスがエディタのときだけ `EditorView` に渡す（Edge：他の領域では入力しない）
- [X] T016 `crates/app/src/controller.rs` の `AppState` に `editor: ulide_core::EditorState`（`new_untitled`）を追加し、`dispatch` で `EditorInput`／`EditorMouse`／`EditUndo`／`EditRedo`／`EditSelectAll` を `EditCmd` に変換して `editor.apply(cmd, &view_metrics, Instant::now())` を呼び、結果を `EditorView::after_edit(outcome)`（ensure_visible と無効化：T020）へ渡す。`ViewMetrics` は `EditorView` が `LineCache` から作る（`crates/app/Cargo.toml` に `ulide-core` を追加）
- [X] T017 `cargo build --workspace`・`cargo test --workspace`・`cargo clippy --workspace --all-targets -- -D warnings` を通し、Release exe を起動して「無題-1」のエディタにキャレットが描かれること、単位 #1 の `ulide-perf e2e --only shell` が引き続き合格することを確認する

**Checkpoint**: 土台が揃った。ユーザーストーリーの作業を始められる

---

## Phase 3: User Story 1 - 文字を打ち、消し、カーソルを動かす (Priority: P1) 🎯 MVP

**Goal**: 文字の入力・BackSpace／Delete・Enter・Tab、矢印・Home・End・PageUp／Down・Ctrl+Home／End・Ctrl+←→、Ctrl+BackSpace／Delete、スクロール（ensure_visible・ホイール・スクロールバー）、ステータスバーのカーソル位置、入力遅延の記録

**Independent Test**: 「abc」→ BackSpace → Home → Delete で内容が「b」（AC-028）。100 行の内容で各移動キーのカーソル位置が期待どおり（AC-029 の移動部分）。`ulide-perf latency` で p95 ≤ 16.7 ms

### Tests for User Story 1

- [X] T018 [P] [US1] `crates/core/src/editor.rs` の `#[cfg(test)]` に contracts/core-editor.md の E01・E02・E05・E06・E11・E12・E17〜E19・E23〜E30・E43・E44 を表駆動で書く（等幅の `ViewMetrics`：x = 書記素数 × 8）
- [X] T019 [P] [US1] `crates/core/src/buffer.rs` の `#[cfg(test)]` に B03（`pos_to_line_col`／`line_col_to_pos`）と B05（`next_word`／`prev_word`：英数字・記号・空白の連続・行頭・行末）を書く
- [X] T020 [P] [US1] `crates/ui/src/editor_view.rs` の `#[cfg(test)]` に、`FakeWindow`／`RecordingRenderer` で (a) 1 文字入力の後に無効化されるのがカーソル行の矩形だけ (b) 表示範囲外へのカーソル移動で `top_line` が最小量だけ変わる・横は 4 桁分の余白 (c) ホイール 1 ノッチで 3 行スクロールしカーソルは不変 (d) PageDown で `top_line` もカーソルも 表示行数 − 1 だけ進む（A-009）(e) アイドル時（入力なし）にタイマーが 0 個、を確かめるテストを書く

### Implementation for User Story 1

- [X] T021 [US1] `crates/core/src/buffer.rs` に `next_grapheme`／`prev_grapheme`（`GraphemeCursor` を rope のチャンクに対して使う：ropey の `graphemes_iter` の例と同じ方法、R-03）、`pos_to_line_col`／`line_col_to_pos`、`next_word`／`prev_word`／`word_at`（行の `RopeSlice` に `split_word_bound_indices`、R-03 の移動先の規則）、`leading_ws` を実装し、T005・T019 を通す
- [X] T022 [US1] `crates/core/src/editor.rs` の `apply` に `Insert`（選択があれば置き換え）・`Newline`（`new_eol`。自動インデントは US4 の T040）・`Tab`・`ShiftTab`（何もしない）・`DeleteBack`／`DeleteForward`（書記素、CRLF は 1 つ）・`DeleteWordBack`／`DeleteWordForward`・`Move`（`Left`／`Right`／`Up`／`Down`（`preferred_x` を保つ、1 行目の↑は行頭・最終行の↓は行末）／`LineStart`（空白の後 ⇄ 行頭）／`LineEnd`／`PageUp`／`PageDown`／`DocStart`／`DocEnd`／`WordLeft`／`WordRight`）を実装する。Undo の記録は US3 の T034 で加える（ここでは `undo` に触れない）。T018 を通す
- [X] T023 [US1] `crates/ui/src/editor_view.rs` に `on_key`（`PassToView` のキー → `EditInput`：矢印・Home・End・PageUp／Down・Ctrl+Home／End・Ctrl+←→・各＋Shift、Enter、Tab、Shift+Tab、BackSpace／Delete、Ctrl+BackSpace／Delete。それ以外（Insert、Ctrl+↑↓ など）は何もしない）と `on_char`（`Insert(String)`）を実装する（M-030 §4.3）
- [X] T024 [US1] `crates/ui/src/editor_view.rs` に `ensure_visible`（縦は最小量、横は左右 4 桁の余白：FR-011）と `after_edit(outcome)`（変わった行の矩形だけ無効化、行数が変わったら以降の表示行、スクロールしたらエディタ全体：R-10）を実装し、PageUp／PageDown では `top_line` も同じ行数だけ動かす（A-009）。T020 (a)(b)(d) を通す
- [X] T025 [US1] `crates/ui/src/editor_view.rs` にホイール（`wheel_scroll_lines` 行、`WHEEL_PAGESCROLL` は 1 画面、Shift／横ホイールは横に `space_w × 4 × 行数`）と、自前描画の縦・横スクロールバー（幅 10 DIP、つまみ最小 24 DIP、つまみのドラッグ、溝のクリックで 1 画面、配色は溝 `chrome_bg`・つまみ `line_number`、ホバー効果なし：A-013）を実装する。縦の範囲は最終行が先頭に来るまで、横の範囲は `h_extent`（見えている行の最長 ＋ 4 桁分、描画時に更新：A-012）。T020 (c)(e) を通す
- [X] T026 [US1] `crates/ui/src/editor_view/line_cache.rs` に長い行の窓（4,096 バイトを超える行は、表示位置の前後 1,024 バイトを書記素境界に合わせて整形し、窓の左端 x ＝ 窓より前の文字数 × `space_w`：M-49、A-014）を実装し、窓の中で `x_of`／`pos_at_x` が正しいことと、40,000 バイトの行で `shape_line` に渡すテキストが 2,048 バイト前後であることをテストする
- [X] T027 [US1] `crates/ui/src/shell.rs` と `crates/ui/src/messages.rs` に、ステータスバーのカーソル位置「行 {l}, 列 {c}」（`cursor_line_col` の 1 始まり、エディタにフォーカスがあるときだけ、文字列が変わったときだけその部分を無効化）を加える（FR-013、00_Screen_Common §3.3 No.6）
- [X] T028 [US1] `crates/platform-win32/src/perf.rs` に入力ログを実装する：`ULIDE_PERF_READY` と `ULIDE_PERF_INPUT_LOG` の両方があるときだけ `InputLog` を作り、`WM_KEYDOWN`／`WM_SYSKEYDOWN` の受信時の QPC を `pending` へ、`WM_PAINT` の `EndPaint` → `GdiFlush` の後の QPC と組にして `samples` へ（上限 100,000 組）、`WM_DESTROY` で `{"qpc_freq":..,"samples":[[recv,done],...]}` を書く（← phase0 `write_input_log`、research R-11、FR-032）。変数が無いときはメモリを確保しない
- [X] T029 [US1] Release exe を手で起動し、文字入力・削除・各移動キー・ホイール・スクロールバーの操作で表示とステータスバーが期待どおりに変わることを目視で確認する（MVP の確認）

**Checkpoint**: US1 だけで「軽いテキストエディタ」として使える

---

## Phase 4: User Story 2 - 範囲を選択する (Priority: P1)

**Goal**: Shift＋移動、クリック・ドラッグ・Shift+クリック・ダブル／トリプルクリック、ドラッグ中の自動スクロール、Ctrl+A、選択の置き換え・削除、選択の描画

**Independent Test**: Shift+↓ ×3、マウスで 3 行ドラッグ → 3 行分が `selection` 色（AC-029）。単語・行の選択、自動スクロール

### Tests for User Story 2

- [X] T030 [P] [US2] `crates/core/src/editor.rs` の `#[cfg(test)]` に E03・E04・E10・E20〜E22・E31〜E35 を書く
- [X] T031 [P] [US2] `crates/ui/src/editor_view.rs` の `#[cfg(test)]` に (a) 3 回目までのクリック回数の判定（`double_click_ms` 以内・`double_click_size` 以内） (b) ドラッグでエディタの下へ出るとタイマー（id 1、50 ms）が 1 つ設定され、戻る・離す・`capture_lost` で `kill_timer` される (c) 選択範囲の行に `selection` 色の `fill_rect` が出て、行末を越える選択は半角幅の分だけ伸びる、を書く

### Implementation for User Story 2

- [X] T032 [US2] `crates/core/src/editor.rs` の `apply` に `Move { extend: true }` の選択の伸長、Shift なしの ←／→ で選択の始端／終端へ置く処理（A-010）、`Mouse`（1：位置、2：`word_at`、3：行全体（改行を含む）、Shift：選択の拡張）、`MouseDrag`、`SelectAll`、選択範囲の置き換え入力・削除を実装し、T030 を通す
- [X] T033 [US2] `crates/ui/src/editor_view.rs` に `ClickTracker`、マウスの押下（本文・行番号の欄：行番号の欄はその行の行頭、A-011）→ `capture(true)`、移動 → `MouseDrag`、離す → `capture(false)`、エディタ外にいる間の自動スクロール（`set_timer(1, 50)`、方向と量はエディタの端からの距離で 1〜3 行、離す・戻る・`capture_lost` で `kill_timer`：FR-009、ASM-101）と、選択範囲の描画（行ごとに `x_of` で左右端を出して `selection` 色で `fill_rect`）を実装し、T031 を通す

**Checkpoint**: US1 と US2 がそれぞれ単独で動く

---

## Phase 5: User Story 3 - 元に戻す・やり直す (Priority: P1)

**Goal**: Ctrl+Z／Ctrl+Y・Ctrl+Shift+Z、メニュー［元に戻す］［やり直し］、1 操作のまとめ方（M-07）、10,000 操作の上限

**Independent Test**: 3 回の区切られた編集 → Undo ×3 → Redo ×3（AC-031）。10,001 操作のテスト（AC-032）

### Tests for User Story 3

- [X] T034 [P] [US3] `crates/core/src/undo.rs` の `#[cfg(test)]` に data-model §4.1 の決定表 C1〜C8 を 1 列 1 ケース以上で書き、`undo`／`redo` の基本（逆順の逆適用、`cursor_before` の復元、Redo の後のカーソル）と E38（10,001 回 → 10,000 回まで戻る、内容は失われない）を書く
- [X] T035 [P] [US3] `crates/core/src/editor.rs` の `#[cfg(test)]` に E36・E37・E39・E40 と、E03・E07・E10 の Undo 後の状態を書く

### Implementation for User Story 3

- [X] T036 [US3] `crates/core/src/undo.rs` に `UndoHistory`・`Op`・`EditKind`・`UNDO_LIMIT`・`MERGE_WINDOW` と `record`・`seal`・`begin_group`／`end_group`・`undo`・`redo`・`clear`・`undo_len`／`redo_len` を実装する（M-005、research R-04）。食い違いの検出は `debug_assert`、リリースは `clear`。T034 を通す
- [X] T037 [US3] `crates/core/src/editor.rs` の各編集で `undo.record`（`Insert`＝`Type`、`DeleteBack`／`DeleteForward`、それ以外は `Other`）、選択範囲の置き換え・`Newline` を `begin_group`／`end_group` で 1 操作に、`Move`／`Mouse`／`SelectAll` の後で `seal`、`Undo`／`Redo` で `undo`／`redo` を呼んで選択を戻す処理を加える。`ui` の controller からの `EditUndo`／`EditRedo` で ensure_visible する。T035 を通す

**Checkpoint**: US1〜US3（P1）がそろい、編集の基本が完成

---

## Phase 6: User Story 4 - 行番号・現在行・自動インデント (Priority: P2)

**Goal**: 行番号の欄（幅＝max(3, 桁数) × 数字幅 + 16）、現在行の背景と行番号の強調、自動インデント

**Independent Test**: 100 行で 50 行目にカーソル → 行番号 1〜100、50 行目の背景が `current_line`、番号が `line_number_current`（AC-033）。スペース 4 つ・タブ 1 つの行末で改行（AC-034）

### Tests for User Story 4

- [X] T038 [P] [US4] `crates/core/src/editor.rs` の `#[cfg(test)]` に E07・E08・E09（A-008：先頭の空白全体）を書く
- [X] T039 [P] [US4] `crates/ui/src/editor_view.rs` の `#[cfg(test)]` に (a) 行数 1／999／1,000 でのガター幅（3 桁・3 桁・4 桁）(b) 現在行の背景 `current_line` と番号の色 `line_number_current`、他の行は `line_number` (c) 999 → 1,000 行になった編集でエディタ全体が無効化される (d) カーソルの行が変わったとき、前の行と新しい行の矩形だけが無効化される、を書く

### Implementation for User Story 4

- [X] T040 [US4] `crates/core/src/editor.rs` の `Newline` に、カーソルのある行の `leading_ws` 全体を改行の後に挿入する処理（`begin_group`／`end_group` で 1 操作：FR-021、A-008）を加え、T038 を通す
- [X] T041 [US4] `crates/ui/src/editor_view.rs` に行番号の欄（右寄せ、右端から 8 DIP、番号のレイアウトは `LayoutKey { owner: 2, line: 番号, revision: 0 }` でキャッシュ）、現在行の背景（ガターを含む行全体）、行番号の強調を描き、本文の左端をガター幅だけずらす。桁数が変わったらエディタ全体を無効化する（FR-019、FR-020、R-10）。T039 を通す

**Checkpoint**: US4 が単独で確認できる

---

## Phase 7: User Story 5 - 日本語・絵文字を 1 文字として扱う (Priority: P2)

**Goal**: 拡張書記素クラスタ単位の表示・移動・削除・列、制御文字の記号表示、フォントに無い文字の代替表示

**Independent Test**: 「が（か＋U+3099）」「👍🏽」「👨‍👩‍👧」「漢字」で → と BackSpace が 1 文字ずつ（AC-051）

### Tests for User Story 5

- [X] T042 [P] [US5] `crates/core/src/buffer.rs` と `crates/core/src/editor.rs` の `#[cfg(test)]` に B04（AC-051 の 4 種、CRLF、先頭・末尾、ropey のチャンク境界をまたぐ絵文字：1 KB を超える行の中ほどに置く）と E13〜E16 を書く
- [X] T043 [P] [US5] `crates/ui/src/editor_view/line_cache.rs` の `#[cfg(test)]` に (a) 0x01・0x7F・単独の CR が U+2401・U+2421・U+240D に置き換わり、位置の対応表で元のバイト位置と表示位置が往復できる (b) 制御文字の無い行は対応表を作らない (c) `FakeShaper` で全角・絵文字の `x_of` が 16 DIP 刻みになる、を書く

### Implementation for User Story 5

- [X] T044 [US5] `crates/ui/src/editor_view/line_cache.rs` に表示用テキストの変換（タブ以外の C0・0x7F・単独の CR → U+2400 台の記号、対応表は該当文字のある行だけ：S-09、R-06）を実装し、`x_of`／`pos_at_x`・選択・キャレットが対応表を通すようにする。T042・T043 を通す
- [X] T045 [US5] `crates/platform-win32/src/text.rs` で、DirectWrite のクラスタと UAX #29 の書記素が食い違う場合（書記素境界がクラスタの内側）に `stops` の上でクラスタの左端へ寄せられることを、Cascadia Mono／Consolas と絵文字（Segoe UI Emoji へのフォールバック）で手動確認し、フォントに無い文字（例：U+10FFFD の私用面）が □ で描かれ編集できることを確認する（FR-025、00_Screen_Common §3.8）（実施結果：stops のクラスタ境界への寄せは platform-win32 の単体テスト、Segoe UI Emoji へのフォールバックと 1 書記素の移動・削除は E29・E30 の取り込み画像と probe で確認。**私用面の文字（U+10FFFD）が □ で描かれることの目視は未実施**：e2e-report「未検証」）

**Checkpoint**: US5 が単独で確認できる

---

## Phase 8: User Story 6 - 表示スケールに合わせてくっきり描く (Priority: P2)

**Goal**: `WM_DPICHANGED` への追従（推奨矩形・フォント・行の高さ・ガター・各領域の作り直し、状態の保持）

**Independent Test**: 100〜200% の各表示スケールと表示中の変更で `ulide-perf dpi` が合格（AC-052）

### Tests for User Story 6

- [X] T046 [P] [US6] `crates/ui/src/editor_view.rs` の `#[cfg(test)]` に、`FakeWindow` の DPI を 96 → 144 に変えて `dpi_changed` を呼ぶと、`metrics` を取り直し `LineCache` が空になり、`top_line`・カーソル・選択が変わらず、エディタ全体が無効化される、を書く

### Implementation for User Story 6

- [X] T047 [US6] `crates/platform-win32/src/window.rs` に `WM_DPICHANGED` を実装する：保持 DPI を `wParam` で更新（`dpi()` はこの値）→ 推奨矩形（`lParam`）へ `SetWindowPos(SWP_NOZORDER | SWP_NOACTIVATE)` → `GdiRenderer::set_dpi`（`SetPixelsPerDip`、`CreateMonitorRenderingParams` の作り直し）と `TextCache` を空に → `handler.dpi_changed(dpi)` → 全体を無効化（M-021 §4.3、M-022 §4.5、research R-07）。描画面の作り直しに失敗したら前の描画面で描き続ける（Edge）
- [X] T048 [US6] `crates/ui/src/shell.rs` と `crates/ui/src/editor_view.rs` に `dpi_changed`（Shell は UI フォントの測定値・メニュー見出しの幅を取り直し、EditorView は `metrics` を取り直して `LineCache` を空にする）を実装し、T046 を通す

**Checkpoint**: すべてのユーザーストーリーが単独で動く

---

## Phase 9: E2E・測定ツールの拡張（ulide-perf）

**Purpose**: 最終フェーズで使う E2E と測定（contracts/perf-cli.md、research R-12）。単位 #1 の `crates/perf` に追加する

- [X] T049 `crates/platform-win32/src/perf.rs` と `crates/platform-win32/src/window.rs` に `EditorProbe` の応答を実装する：`ULIDE_PERF_READY` があるときだけ `SetPropW("ULIDE.EditorProbe", 1)`、`WM_APP + 0x50` で `handler.probe()` を呼び、`WM_COPYDATA`（`dwData = 0x554C4944`、UTF-8 JSON 1 行）で `wParam` のウィンドウへ返す。`crates/app/src/controller.rs` の `probe()` は `content_hash`・行数・カーソル・選択・先頭行・DPI・`lParam` の行のバイト数とハッシュを返す（内容そのものは返さない：原則 V）。`windows` の feature に `Win32_System_DataExchange` を追加
- [X] T050 [P] `crates/perf/src/input.rs` に `type_text(&str)`（`KEYEVENTF_UNICODE` で 1 回 64 文字まで、サロゲートは 2 単位、改行は `VK_RETURN`）と `key(vk, mods)`・マウスのドラッグ（押下・移動・離し、DIP → 画面座標）を追加する（← phase0 `bin/latency.rs` の `SendInput`）。`crates/perf/src/probe.rs` にメッセージ専用ウィンドウと `probe(line) -> ProbeResult`（`SendMessageTimeoutW` 1,000 ms、`WM_COPYDATA` の受信、JSON の最小限の読み取り）を作る
- [X] T051 `crates/perf/src/e2e_edit.rs` に contracts/perf-cli.md §1 の E20〜E34 を実装し、`crates/perf/src/main.rs` の `e2e` に `--only edit|shell` を追加する（T049・T050 に依存）
- [X] T052 [P] `crates/perf/src/latency.rs` に `latency [--samples 100] [--lines 1000]` を実装する（← phase0 `bin/latency.rs` の Desktop Duplication・標本と入力ログの対応付け。出力形式は contracts/perf-cli.md §2）。`windows` の feature に `Win32_Graphics_Direct3D`・`Win32_Graphics_Direct3D11`・`Win32_Graphics_Dxgi`・`Win32_Graphics_Dxgi_Common`・`Win32_System_Performance` を追加（perf のみ）
- [X] T053 [P] `crates/perf/src/dpi.rs` に `dpi [--attach]` を実装する（contracts/perf-cli.md §4：`GetDpiForWindow`、`GetWindowDpiAwarenessContext` と PMv2 の比較、行番号の文字の上端の間隔、輪郭のコントラスト、100% の基準値は `target/ulide-perf/dpi-baseline.json` に保存する（`target/` 配下なのでコミットされない））

---

## Phase 10: Polish & Cross-Cutting Concerns

**Purpose**: 設計書の更新（原則 VI）と後退の確認

- [X] T054 [P] 設計書に注記を追記する：`docs/02_Detailed_Design/11_Module_Design/M-004_buffer.md` §4.5（単語の移動先：R-03）、`M-006_editor.md` §5（`preferred_x`：表示上の x）、`M-020_platform.md` §4.1（`TextShaper`・`Window::shaper`・タイマー・ホイール・`double_click_*`）、`M-030_ui_editor_view.md` §4.2（窓の左端の近似 A-014、横スクロールの範囲 A-012、スクロールバー A-013、行番号の欄のクリック A-011、PageUp／Down A-009）、`M-021_win32_window.md` §4.3 と `M-037_perf_harness.md` §3（`ULIDE.EditorProbe`・`WM_APP + 0x50`：A-017）。各 1〜2 行、改訂履歴に 1 行
- [X] T055 [P] `crates/ui/src/editor_view.rs`・`crates/core/src/*.rs` の公開 API に、出典の設計書 ID（M-004〜006、M-030、FR／AC）を doc コメントで付ける
- [X] T056 `cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo build --release` を通し、`target/release/ulide.exe` のサイズを単位 #1 の値と比べて記録する（+0.3 MB 以内の見込み：R-02）
- [X] T057 quickstart.md の §1・§6 を実行する（手動確認：IME の確定文字の入力、長い行、Ctrl+A → 入力 → Undo、ダーク／ライト）（実施結果：§1〜§5 は自動で実行し合格。§6 のうち Ctrl+A → 入力 → Undo は core の E03・E10、長い行は line_cache の単体テスト（40,000 バイトの行）で代替確認。**日本語 IME の確定入力・ライトテーマの目視は人の操作が要り未実施**：e2e-report「未検証」）

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを `SendInput` で操作し、画面の取り込みと EditorProbe・プロセスの計測値で各ストーリーの受入シナリオを確かめる（憲章「開発フローと品質ゲート」。Playwright は使わない）

- [X] T058 [P] [US1] `ulide-perf e2e --only edit` の E20（AC-028）・E22（AC-029 の移動）・E33（ホイール）・E34（アイドル時の CPU 増加 0）が合格することを確認する（`crates/perf/src/e2e_edit.rs`）
- [X] T059 [P] [US2] 同じく E23（Shift+↓ ×3）・E24（3 行のドラッグ）・E32（自動スクロールと停止）が合格することを確認する（AC-029、FR-008、FR-009）
- [X] T060 [P] [US3] 同じく E28（Undo ×3 → Redo ×3）が合格し、`cargo test -p ulide-core` の E38（AC-032）が合格していることを確認する
- [X] T061 [P] [US4] 同じく E25（AC-033）・E26・E27（AC-034）・E31（ガターの桁の変化）が合格することを確認する
- [X] T062 [P] [US5] 同じく E29・E30（AC-051 の表示・移動・削除）が合格し、取り込み画像でカラー絵文字が 1 文字として描かれていることを確認する
- [X] T063 [US6] 表示スケール 100%・125%・150%・175%・200% のそれぞれで `ulide-perf dpi` を、150% への表示中の変更で `ulide-perf dpi --attach` を実行し、すべて合格することを確認する（AC-052、quickstart §4。切り替えは人が行う：A-018）（実施結果：100% で `ulide-perf dpi` 合格。125〜200% は表示設定を変えずに `ulide-perf dpi --simulate 120／144／168／192`（A-032）で WM_DPICHANGED の処理全体を確認し全合格。**OS の表示スケールを実際に切り替えた確認と `--attach` は人の操作が要り未実施**：e2e-report「未検証」）
- [X] T064 [US1] `ulide-perf latency --samples 100 --lines 1000` を基準機で実行し、`input_latency_ms.p95 ≤ 16.7` を確認して `input_latency_e2e_ms` とともに記録する（NFR-005、SC-001。暫定記録：A-001）
- [X] T065 [P] `ulide-perf startup --runs 20`（コールドは `--rammap`）・`ulide-perf idle` を実行し、NFR-001〜004 が後退していない（コールド中央値 ≤ 100 ms、PWS ≤ 30 MB、CPU ≤ 0.1%、子プロセス 0、exe ≤ 10 MB）ことを確認する（SC-005）
- [X] T066 `ulide-perf e2e`（E01〜E34 全部）を Release ビルドで実行して全件合格を確認し、T058〜T065 の出力（JSON）・実行日時・Windows のビルド番号・表示スケールを `specs/002-text-editing-basics/e2e-report.md` に記録する。`quality-gate` を通す（実施結果：E01〜E13・E20〜E34 の 28/28 合格。quality-gate は e2e-report に記録）

**Checkpoint**: すべてのユーザーストーリーの受入シナリオを実アプリで確認済み

---

## Dependencies & Execution Order

### Phase Dependencies

- **単位 #1 の完了**：Phase 2 以降（platform・ui・app・perf を触るもの）の前提。Phase 1 と、Phase 2 の core（T004〜T006）・core のテストは単位 #1 と並行してよい
- **Setup (Phase 1)** → **Foundational (Phase 2)** → **US1〜US6 (Phase 3〜8)** → **E2E ツール (Phase 9)** → **Polish (Phase 10)** → **Final Verification**
- Phase 9 の T049・T050 は US1 の完了後なら、他のストーリーと並行して始めてよい

### User Story Dependencies

- **US1 (P1)**：Foundational の後。他に依存しない（MVP）
- **US2 (P1)**：Foundational の後。カーソル移動（T022）の上に選択の伸長を足すため、T022 の後が楽
- **US3 (P1)**：Foundational の後。`apply` の各編集に記録を足すため、T022・T032 の後
- **US4 (P2)**：Foundational の後。`Newline`（T022）の後に自動インデント
- **US5 (P2)**：Foundational の後。書記素の境界は T021 で入るため、US5 は表示の変換と検証が中心
- **US6 (P2)**：Foundational の後。他のストーリーと独立

### Within Each User Story

- テスト（決定表）を先に書いて失敗を確認 → core → ui → 目視
- core のタスクは ui より先（ui は core の結果を描くだけ）

### Parallel Opportunities

- Phase 2：T004・T005（core）と T007・T008（platform）は並行できる
- 各ストーリーのテストタスク（[P]）は並行できる
- Phase 9：T050・T052・T053 は並行できる
- Final Phase：T058〜T062・T065 は同じ Release exe に対して順に実行する（画面・入力を共有するため実際の実行は直列。[P] は準備が独立という意味）

---

## Parallel Example: Phase 2

```bash
Task: "T004 Buffer の基本を crates/core/src/buffer.rs に実装"
Task: "T005 Buffer の B01・B02・B06〜B08 のテストを書く"
Task: "T007 platform/src/ui.rs に TextShaper 等を追加"
```

## Parallel Example: User Story 3

```bash
Task: "T034 undo.rs の決定表 C1〜C8 と E38 のテスト"
Task: "T035 editor.rs の E36・E37・E39・E40 のテスト"
```

---

## Implementation Strategy

### MVP First（User Story 1 のみ）

1. Phase 1（core の新設）→ Phase 2（土台）
2. Phase 3（US1）→ T029 で目視確認 → 必要なら T064（入力遅延）だけ先に測る
3. ここで止めても「打てて消せて動ける」エディタとして価値がある

### Incremental Delivery

1. US1 → US2 → US3（P1 がそろうと編集の基本が完成）
2. US4 → US5 → US6（表示の補助・Unicode・高 DPI）
3. Phase 9 の E2E ツール → Polish → Final Verification（全 AC と NFR を実アプリで確認）

---

## Notes

- [P] は別ファイルで未完了タスクに依存しないもの
- 各タスクの後にコミットするかは実装者の判断（この tasks.md はコミットを指示しない）
- 単位 #1 のファイル（`crates/platform`・`ui`・`app`・`perf`）を変更するタスクは、単位 #1 の契約を壊さないこと（既存テストが通ること）を毎回確かめる
- 内容（ファイルのテキスト）をログ・測定記録・EditorProbe の応答に書き出さない（原則 V）
