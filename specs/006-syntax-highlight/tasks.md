---
description: "Task list for 006-syntax-highlight（構文ハイライト）"
---

# Tasks: 構文ハイライト

**Input**: Design documents from `specs/006-syntax-highlight/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1〜#3 の全タスクが完了し、`ulide-perf e2e` の E01〜E59 が合格していること**（`Tab`・`FileFlow`・`ULIDE_PERF_OPEN` を使う）。単位 #4（タブ）・#5（クリップボード・IME）が入っていれば、その上に足す（入っていなくても動くように書く：plan「実装の要点」4）。Phase 2 の core の `syntax.rs` と platform-win32 の色の描画は、単位 #3 の完了を待たずに書いてよい。

**Tests**: 含める。憲章 原則 IV、spec FR-022・SC-003 が要求している。表駆動テストの正は [contracts/core-syntax.md](contracts/core-syntax.md)（P01〜P05、L01〜L45、C01〜C12、V01、V10〜V22）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ EditorProbe）で確かめる。

**Organization**: ユーザーストーリー（US1＝Rust のファイルを色分けして読む、US2＝編集しながら色分けが正しく追従する、US3＝大きなファイルでも軽快に動く、US4＝名前を付けて保存で色分けが切り替わる）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` と `ulide-perf` だけ。`ulide-core::syntax` は std と `buffer` 以外に依存しない。
- 新しい crate（dev-dependency を含む）・`windows` の feature を追加しない（A-013）。スレッドを足さない。タイマーは続きの解析の入力待ちの間だけ（A-010）。
- 単位 #1〜#5 の既存の契約は変えない。トレイトへの追加は既定の実装付き（contracts/platform-render-color.md）。既存テストが通ることを毎回確かめる。
- 起動時・ファイルを開いた時点で解析しない。表示行より後ろを解析しない（FR-017）。
- probe・ログ・測定記録にファイルの内容・トークンを含めない（原則 V）。
- `specs/001`〜`005` のファイルは編集しない。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US4

---

## Phase 1: Setup（前提の確認）

**Purpose**: 既存の構成と単位 #3（#4・#5）の実装状況を確かめる

- [X] T001 `cargo build --release` と `cargo test --workspace` が通ること、`ulide-perf e2e` の E01〜E59 が合格していることを確かめ、`crates/core/src/tabs.rs` の `Tab` と `crates/app/src/` の開く・別名保存の流れ（単位 #3 の `FileFlow`、単位 #4 の `Tabs`）の現在の形を読んで、`Tab.highlighter` を足す位置と `EditorView::paint`・`apply` の呼び出し箇所（`crates/app/src/controller.rs`）を確かめる
- [X] T002 [P] `windows-core` 0.61 の `#[interface]`／`#[implement]` が `crates/platform-win32` で追加の feature なしに使えることを、捨てる小さな試し（ビルドだけ）で確かめる。使えなければ research.md R-08 の代替 (2) に切り替えると決め、`specs/006-syntax-highlight/assumptions.md` に行を足す

---

## Phase 2: Foundational（字句解析・キャッシュ・色の描画の土台）

**Purpose**: すべてのストーリーが使う `ulide-core::syntax` と、`draw_shaped` の `runs` の描画

**⚠️ CRITICAL**: この Phase が終わるまでストーリーの作業を始めない

### Tests（先に書き、失敗することを確認する）

- [X] T003 [P] `crates/core/src/syntax.rs` の `#[cfg(test)] mod tests` に、contracts/core-syntax.md §2 の P01〜P05（`for_path`）と §3・§3.1 の L01〜L45（`lex_line` の範囲と終了状態。L28・L29 の 10,000 バイトの打ち切り、L30 の `size_of::<LineState>() == 4` を含む）を表駆動テストで書く
- [X] T004 [P] `crates/core/src/syntax.rs` の tests に、contracts/core-syntax.md §4 の C01〜C12（キャッシュの追従・打ち切り・revision の照合・予算の分割）と、解析した行数を数えるテスト用のカウンタを書く
- [X] T005 [P] `crates/core/src/syntax.rs` の tests に V01（research.md R-07：テスト内の xorshift、種を固定、1,000 列 × 50 回のランダム編集。`/*`・`*/`・`"`・`r#"`・改行を高い確率で含む挿入・削除・置き換え・逆編集。各回の後にランダムな表示範囲を `spans` で求め、`full_states` の基準と全行の開始状態・トークンが一致。失敗時に種と手順を表示）を書く

### Implementation

- [X] T006 `crates/core/src/syntax.rs` を新規作成し、`crates/core/src/lib.rs` に `pub mod syntax;` を足す：`TokenKind`・`Span`・`StrKind`・`LineState`（4 バイト）・`LEX_LIMIT`・`lex_line`（data-model §1、M-008 §4.4、spec FR-003〜FR-009・FR-013、A-002〜A-005、R-01、R-13）を実装して T003 を通す
- [X] T007 `crates/core/src/syntax.rs` に `Budget`（`time`・`lines`・`unlimited`、32 行／64 KB ごとの時刻確認：R-06、A-012）、`RustCache`（`start`・`valid`・`trusted`・`dirty_end`・`revision`：data-model §2、R-02）、`Highlighter`（`for_path`・`is_rust`・`reset`・`invalidate`・`spans`・`advance`・`settle`・revision の照合：data-model §3、R-03〜R-05、R-10）と `Settle` を実装して T004・T005 を通す（T006 の後）
- [X] T008 [P] `crates/platform/src/ui.rs` に `Window::input_pending(&self) -> bool { false }` を足し、`ColorRun` の意味（表示用テキストの UTF-8 範囲、昇順・重ならない：contracts/platform-render-color.md §1）をドキュメントコメントに書く。`crates/platform/src/fake.rs` の `FakeRenderer` の `draw_shaped` の記録に `runs: Vec<ColorRun>` を、`FakeWindow` に設定できる `input_pending` を足す（既存のテストの記録の比較を合わせる）
- [X] T009 [P] `crates/platform-win32/src/text.rs` に `IColorEffect`（`#[interface]`、`fn color(&self) -> u32`）と `ColorEffect`（`#[implement(IColorEffect)]`）を定義し、`GdiTextRenderer::DrawGlyphRun` で `effect` を `IColorEffect` に `cast` できればその色（カラー絵文字の `paletteIndex == 0xFFFF` の層も同じ色）、できなければ `draw_context` の色で描くようにする。キーで引くレイアウトのキャッシュ項目に `runs_hash: u64` を足す（R-08、data-model §6、M-022 §4.3.1）
- [X] T010 `crates/platform-win32/src/render.rs` の `GdiRenderer::draw_shaped` で `runs` を使う：FNV-1a を `runs_hash` と比べ、違えば `SetDrawingEffect(None, 全体)` → 範囲ごとに UTF-8 → UTF-16 の位置に直して色オブジェクト（`GdiRenderer.effects`：`COLORREF` ごとに 1 つ、線形探索）を `SetDrawingEffect`。失敗は無視して既定の色（contracts/platform-render-color.md §1.1）。`render.rs`／`text.rs` の単体テストに、色オブジェクトの作成・同じキーで `runs` だけ変えたときにレイアウトを作り直さないこと・空の `runs` で色が外れることを足す（T009 の後）
- [X] T011 [P] `crates/platform-win32/src/window.rs` に `input_pending`（`GetQueueStatus(QS_INPUT)` の上位 16 ビットが 0 でなければ true）を実装する（contracts/platform-render-color.md §2）
- [X] T012 [P] `crates/ui/src/theme.rs` に `Theme::token_color(TokenKind) -> Option<Color>`（data-model §5.1：Plain は None）と、ライト・ダークの両方の値のテストを足す

**Checkpoint**: core の字句・キャッシュのテストがすべて合格し、`draw_shaped` が `runs` の色で描ける

---

## Phase 3: User Story 1 - Rust のファイルを色分けして読む (Priority: P1) 🎯 MVP

**Goal**: `.rs` を開くと 5 種類が色分けされ、`.txt`・新規タブは通常の色

**Independent Test**: `ac035.rs` と `ac035.txt` を開き、トークンの位置の画素の色を画面の取り込みで確かめる（E100〜E104）

### Tests

- [X] T013 [P] [US1] `crates/ui/src/editor_view/tests.rs` に contracts/core-syntax.md §5 の V10〜V14・V20（.rs の `runs` の 5 色、Plain のタブで `runs` が空、制御文字の記号を含む範囲、長い行の窓の内側への切り詰め、選択範囲の上でも `runs` が同じ、テーマ切り替え後の色）を `FakeRenderer` の記録で書く

### Implementation

- [X] T014 [P] [US1] `crates/ui/src/editor_view/syntax_runs.rs` を新規作成し、`color_runs(entry: &LineEntry, spans: &[Span], theme: &Theme, out: &mut Vec<ColorRun>)`（`LineEntry.map` の制御文字の記号と `LineEntry.window` の窓で表示用テキストの位置に直し、窓の外を切り捨て、Plain を出さず、同じ色の隣り合う範囲をまとめる：R-09、FR-010・FR-011）と単体テストを実装する
- [X] T015 [US1] `crates/ui/src/editor_view.rs` の `paint` に `hl: &mut Highlighter` を足し、1 回の描画で `Budget::time(4 ms)` を 1 つ使って、行ごとに `hl.spans` → `color_runs` → `draw_shaped(.., theme.fg, &runs)` にする。`spans_buf`・`runs_buf` を `EditorView` に持って再利用する（data-model §5）。予算切れの行はプレーンで描いて `syntax_pending` に範囲を足す（予約は T022）。既存のテストの `paint` の呼び出しは `Highlighter::Plain` を渡す補助に変え、結果が変わらないこと（V11）を確かめる（T014 の後）
- [X] T016 [US1] `crates/core/src/tabs.rs` の `Tab` に `highlighter: Highlighter` を足し（新規＝Plain、開いた＝`for_path(Some(path), revision)`：data-model §4、R-12、FR-001・FR-016）、`crates/app/src/controller.rs` の描画でアクティブなタブ（単位 #4 が無ければ `AppState.doc`）の `highlighter` を `EditorView::paint` に渡す。開く・開き直しで内容を置き換えるときは新しい `Highlighter` にする（`crates/app/src/file_flow.rs` の置き換えの処理）
- [X] T017 [US1] `crates/platform-win32/src/perf.rs` の probe に `syntax.lang`（`"rust"`／`"plain"`）を足し（contracts/perf-cli.md §4）、`ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_THEME=light|dark` を読んで起動時のテーマの `System` の代わりに使う（A-014。読み取りの位置は単位 #1 のテーマの決定の呼び出し側）

**Checkpoint**: `.rs` を開くと色分けされ、`.txt`・新規タブは単位 #2 と同じ表示

---

## Phase 4: User Story 2 - 編集しながら色分けが正しく追従する (Priority: P1)

**Goal**: 文字入力・削除・Undo・貼り付けのすべての後で、表示中の行の色が開き直したときと一致する

**Independent Test**: `edit_base.rs` で `/*`・`*/`・`"` の入力と Undo を行い、各操作の後の画面を「同じ内容を新しく開いた画面」と比べる（E105〜E109）

### Tests

- [X] T018 [P] [US2] `crates/ui/src/editor_view/tests.rs` に V15・V16（行頭の `/*` で表示の下端までの無効化、`fn` の途中の 1 文字では その行だけ）と、Undo・Redo・複数行の貼り付け（`EditCmd` 経由）の後に `FakeRenderer` の `runs` が、同じ内容の新しい `Highlighter` で描いたものと一致するテストを書く

### Implementation

- [X] T019 [US2] `crates/ui/src/editor_view.rs` に `after_edit_syntax(hl, ed, out, win)` を実装する：`out.text_changed` のとき、`changed == None` なら `hl.reset`、それ以外は `hl.invalidate(ch.start, ch.end, out.lines_delta, rev)` → `hl.settle(Budget::time(1 ms))` → `Stopped` 以外なら該当行（`Unknown` なら変更の先頭）から表示の下端までを無効化（R-10、A-011、FR-014・FR-015）
- [X] T020 [US2] `crates/app/src/controller.rs` の編集の経路（`edit()` の `view.apply` の直後。単位 #5 の貼り付け・IME の確定が別の経路で `apply` を呼んでいればそこも）で、アクティブなタブの `highlighter` を渡して `after_edit_syntax` を呼ぶ。`grep "\.apply("` で `EditorView::apply` の呼び出しがすべて通ることを確かめ、通知漏れは revision の照合（R-04）で救われることを `crates/app` のテストで 1 つ確かめる（T019 の後）

**Checkpoint**: 編集・Undo の後の色が、開き直したときの色と一致する（T005 の V01 と T018 が合格）

---

## Phase 5: User Story 3 - 大きなファイルでも軽快に動く (Priority: P1)

**Goal**: 1,000 行の .rs で入力遅延 p95 ≤ 16.7 ms、10 MB の .rs の末尾へ飛んでも入力をふさがず、アイドル時に何も動かない

**Independent Test**: `latency --file s2_1000.rs`、`open --file s3_10mb.rs`、E113・E114、`synmem`

### Tests

- [X] T021 [P] [US3] `crates/ui/src/editor_view/tests.rs` に V17〜V19（予算 0 行の描画で `wake` が 1 回 → `continue_syntax` で該当行の無効化と `syntax_pending == None`、`input_pending == true` で `set_timer(TIMER_SYNTAX, 1)` → `timer` で `kill_timer` → 続き、予約が終わった後のアイドルで `wake`・`set_timer`・`invalidate` が 0 回）を `FakeWindow` で書く。予算はテスト用に注入できるようにする（`EditorView` のテスト用の予算の上書き）

### Implementation

- [X] T022 [US3] `crates/ui/src/editor_view.rs` に `TIMER_SYNTAX`（自動スクロールのタイマーと別の値）、`syntax_timer`、`continue_syntax(hl, ed, win)` を実装する：`paint`・`after_edit_syntax` で `syntax_pending` が新しく Some になったら `win.waker().wake()`。`continue_syntax` は `win.input_pending()` なら解析せず一度だけ `set_timer(TIMER_SYNTAX, 1)`、そうでなければ `Budget::time(4 ms)` で表示の最下行まで `hl.advance`、終われば `syntax_pending` の行を無効化して None、終わらなければ再び `wake`（R-11、A-010、FR-018・FR-019）。タブの切り替え・`Highlighter` の差し替えでは `syntax_pending` を捨てて本文を無効化する
- [X] T023 [US3] `crates/app/src/controller.rs` の `notified`（ワーカーの結果の処理の後）と `timer`（`TIMER_SYNTAX` のとき `kill_timer` の後）から `continue_syntax` を呼ぶ。`crates/platform-win32/src/perf.rs` の probe に `syntax.pending` を足す（contracts/perf-cli.md §4）（T022 の後）

**Checkpoint**: 10 MB の .rs の末尾へ飛んでも入力が通り、続きの解析は終われば止まる

---

## Phase 6: User Story 4 - 名前を付けて保存で色分けが切り替わる (Priority: P2)

**Goal**: 別名保存で拡張子が変わったら、保存の完了後に色分けの有無が切り替わる

**Independent Test**: 新規タブ → `x.rs` で保存 → 色分け、`x.txt` で別名保存 → プレーン、上書き保存 → 変わらない（E111・E112）

### Tests

- [X] T024 [P] [US4] `crates/app` のテスト（単位 #3 の `FileFlow` のテストの場所）に V21・V22（`.txt`→`.rs`／`.rs`→`.txt`／`.rs`→別の `.rs`／上書き保存で、`Highlighter` が Rust／Plain／解析の結果を残す／同じもの、本文の無効化）を書く

### Implementation

- [X] T025 [US4] `crates/app/src/file_flow.rs`（単位 #3 の別名保存の結果の反映 `ApplySaved { save_as: true }`）で、新旧のパスで `Highlighter::for_path(..).is_rust()` が変わったときだけ `tab.highlighter` を作り直し、`EditorView` に差し替えを知らせて本文を無効化する。上書き保存では何もしない（data-model §4、FR-002、US4-3）

**Checkpoint**: 4 つのストーリーがすべて動く

---

## Phase 7: E2E・測定ツールの拡張（ulide-perf）

**Purpose**: 最終フェーズで使う E2E と測定を `crates/perf` に足す（配布物に含めない）

- [X] T026 [P] `crates/perf/src/fixtures.rs` に contracts/perf-cli.md §1 の準備ファイル（`ac035.rs`／`.txt`、`AC035.RS`、`edit_base.rs`、`s2_1000.rs`、`s3_10mb.rs`、`long_line.rs`。種を固定した生成）を足す
- [X] T027 `crates/perf/src/e2e_syntax.rs` を新規作成し、`crates/perf/src/main.rs` の `e2e --only syntax` に E100〜E114（contracts/perf-cli.md §2：トークンの矩形の中の `fg` 以外の最多色が期待の色に最も近いことの判定、開き直した画面との比較、応答なしの検出、アイドルの CPU 時間）を実装する（T026 の後）
- [X] T028 [P] `crates/perf/src/latency.rs` に `--file <path>`（`ULIDE_PERF_OPEN` で開いて `X.opened` を待ち、500 行目で `a` を 100 回：contracts/perf-cli.md §3.1）を足し、`crates/perf/src/main.rs` の引数の解析と USAGE とそのテストを更新する
- [X] T029 [P] `crates/perf/src/synmem.rs` を新規作成し、`synmem`（contracts/perf-cli.md §3.3）を `crates/perf/src/main.rs` に足す

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T030 [P] 設計書の注記（plan.md「設計書との差分」）：`docs/02_Detailed_Design/11_Module_Design/M-008_syntax.md`（§4.2 の引数、§4.3 の戻り値・`advance`・`settle`・入力待ちのタイマー、§5 の `trusted`・`dirty_end`・`revision`）、`M-020_platform.md`（`Window::input_pending`）、`M-022_win32_render.md`（§4.3.1 の色オブジェクト `IColorEffect`、§4.4 の `runs_hash`）、`M-030_ui_editor_view.md`（§4.1 の手順 4 の予算・続きの予約、タイマーの用途）を更新する
- [X] T031 [P] `cargo clippy --workspace -- -D warnings` と `cargo fmt --check` を通し、`crates/core/src/syntax.rs` の公開項目にドキュメントコメントがあることを確かめる
- [X] T032 exe の大きさ（この単位の前後の `target/release/ulide.exe` のバイト数）を比べ、増加が 100 KB 以下であることを確かめる（SC-008）。超えたら `lex_line` の表・`IColorEffect` の実装を見直す（2026-11-30：1,076,224 → 1,124,352 バイト、+48,128 B ＝ 47.0 KB ≤ 100 KB で合格。`idle` の `exe_bytes`）

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: 実アプリ（Release ビルド）を `SendInput` で操作し、画面の取り込みと計測値で受入条件を確かめる（Playwright は使わない：憲章「開発フローと品質ゲート」）

- [X] T033 [P] [US1] `ulide-perf e2e --only syntax` の E100〜E104 で、`ac035.rs` の 5 種類の色（ライト・ダーク）、`ac035.txt`・新規タブの `fg`、`AC035.RS`、`long_line.rs` を確かめる（AC-035、SC-001）（`crates/perf/src/e2e_syntax.rs`）
- [X] T034 [P] [US2] E105〜E110 で、`/*`・`*/`・`"` の入力と Undo の後の画面が開き直した画面と一致すること、選択範囲の上の色を確かめる（SC-002）（`crates/perf/src/e2e_syntax.rs`）
- [X] T035 [P] [US3] E113・E114 と `ulide-perf latency --file target/ulide-perf/data/s2_1000.rs --samples 100`（p95 ≤ 16.7 ms：SC-004）、`open --runs 20 --file s3_10mb.rs` と `.txt` の比較（中央値 ≤ 500 ms：SC-005）、`synmem`（≤ 1 MB：SC-007）を基準機で測り、値を記録する（2026-11-30、開発機：E113 109 ms・E114 CPU +0.00 ms、latency p95 4.07 ms、open 中央値 10.3 ms（.txt 9.8 ms）、synmem 0.98〜1.00 MB（行状態の確保を倍々から残りの行数ちょうどに変えた後。変更前 1.91 MB で不合格）。e2e-report）（`crates/perf/src/e2e_syntax.rs`、`crates/perf/src/latency.rs`、`crates/perf/src/synmem.rs`）
- [X] T036 [P] [US4] E111・E112 で、別名保存 `x.rs` の後の色分け、`x.txt` の後のプレーン、上書き保存の前後で画素が同じことを確かめる（`crates/perf/src/e2e_syntax.rs`）
- [X] T037 [P] `ulide-perf startup --runs 20`（中央値 ≤ 100 ms）と `ulide-perf idle`（PWS ≤ 30 MB、CPU ≤ 0.1%）を測り、SC-008 の値と T032 の exe の増加を記録する。research.md R-14 の見積もりを実測値で直す（`specs/006-syntax-highlight/research.md`）（2026-11-30：起動中央値 31.0 ms（ウォーム）、PWS 1.53 MB、CPU 0.00%）
- [X] T038 Release ビルドで `ulide-perf e2e`（全範囲：E01〜E59 と、入っていれば単位 #4・#5 の範囲、E100〜E114）と `cargo test --workspace` を実行してすべて合格することを確かめ、結果（各 SC の値）を quickstart.md §3 の手順どおりに記録し、`quality-gate` を通す（2026-11-30：e2e 103/103、`cargo test --workspace` 1,085 件合格。gate の結果は e2e-report）

**Checkpoint**: 全ストーリーの受入条件が実アプリで確かめられた

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**：単位 #1〜#3 の完了が前提
- **Foundational (Phase 2)**：Setup の後。すべてのストーリーをブロックする。T006 → T007、T009 → T010。T008・T011・T012 は並行可
- **US1 (Phase 3)**：Phase 2 の後。T014 → T015 → T016、T017 は並行可
- **US2 (Phase 4)**：US1 の T015・T016 の後（`paint` と `Tab.highlighter` を使う）
- **US3 (Phase 5)**：US1 の T015 の後（`syntax_pending` を使う）。US2 とは独立
- **US4 (Phase 6)**：US1 の T016 の後。US2・US3 とは独立
- **Phase 7（ulide-perf）**：T026 は Phase 2 と並行可。T027 は US1〜US4 の実装の後に通る
- **Polish (Phase 8)**：全ストーリーの後
- **Final Verification**：Polish の後（最後の関門）

### User Story Dependencies

- **US1 (P1)**：Phase 2 の後。他のストーリーに依存しない（MVP）
- **US2 (P1)**：US1 の描画の接続（T015・T016）に乗る
- **US3 (P1)**：US1 の描画の予算（T015）に乗る
- **US4 (P2)**：US1 の `Tab.highlighter`（T016）に乗る

### Within Each User Story

- テストを先に書き、失敗することを確かめてから実装する
- core → ui → app の順（依存の向き）

### Parallel Opportunities

- Phase 2：T003・T004・T005（同じファイルの tests だが別のテスト関数。1 人ずつなら順に）、T008・T009・T011・T012 は別ファイル
- Phase 3 以降：US3（T021〜T023）と US4（T024・T025）は US1 の後に並行可
- Phase 7：T026・T028・T029 は並行可

---

## Parallel Example: Phase 2

```bash
Task: "T008 Window::input_pending と FakeRenderer の runs の記録 in crates/platform/src/ui.rs, fake.rs"
Task: "T009 IColorEffect と DrawGlyphRun の効果の色 in crates/platform-win32/src/text.rs"
Task: "T011 input_pending の GetQueueStatus in crates/platform-win32/src/window.rs"
Task: "T012 Theme::token_color in crates/ui/src/theme.rs"
```

## Parallel Example: User Story 3 と User Story 4

```bash
Task: "T021〜T023 続きの解析の予約 in crates/ui/src/editor_view.rs, crates/app/src/controller.rs"
Task: "T024〜T025 別名保存での作り直し in crates/app/src/file_flow.rs"
```

---

## Implementation Strategy

### MVP First (User Story 1 Only)

1. Phase 1・2（core の字句とキャッシュ、色の描画）
2. Phase 3（US1）：.rs を開くと色分け
3. **STOP and VALIDATE**：E100〜E104 と `latency --file s2_1000.rs`（色分けを足しても NFR-005 を守るかを早めに確かめる）

### Incremental Delivery

1. US1 → US2（編集の追従。V01 と E105〜E109）→ US3（大きなファイル。E113・E114、測定）→ US4（別名保存）
2. 各ストーリーの後に `cargo test --workspace` と既存の E2E（E01〜E59）を通し、後退が無いことを確かめる
