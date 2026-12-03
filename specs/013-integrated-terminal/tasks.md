---
description: "Task list for 013-integrated-terminal（ターミナル、backlog 単位 #12）"
---

# Tasks: ターミナル（内蔵ターミナル）

**Input**: Design documents from `specs/013-integrated-terminal/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、
[contracts/term-core.md](contracts/term-core.md)、[contracts/platform-pty.md](contracts/platform-pty.md)、[contracts/ui-app-terminal.md](contracts/ui-app-terminal.md)、
[contracts/perf-cli.md](contracts/perf-cli.md)、[quickstart.md](quickstart.md)、[assumptions.md](assumptions.md)。
単位 #1〜#11・#16 の全タスクが完了していること（`ulide-perf e2e` の既存の群が合格）。

**Tests**: 含める（憲章 原則 IV。表駆動テストの正は contracts の **VT01〜30・GR01〜26・KC01〜16・PS01〜08・SN01〜22**（term-core.md）、
**TC01〜08**（core）、**PF01〜03・PW01〜16**（platform-pty.md）、**TV01〜20・TF01〜32**（ui-app-terminal.md））。
画面の動作は最終フェーズの E2E（Release ＋ SendInput ＋ 画面の取り込み、**E243〜E264**、`--only terminal`）と測定（`termperf` TM1〜TM10、`termbench`、`idle`・`startup`）で確かめる。
Win32 ネイティブのデスクトップアプリでブラウザを使わないため、Playwright の代わりに既存の E2E の仕組み（`ulide-perf e2e`）を使う（単位 #1〜#16 と同じ）。

**Organization**: US1〜US10 は spec.md の User Story の番号。土台（`ulide-term`・`Pty` のトレイトと Win32 の実装・描画の追加）は全ストーリーが使うので Phase 2 に置いた。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace のルートで行う。
- `ulide-term`・`ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32`（`pty.rs`・`job.rs`・`text.rs`・`perf.rs`・`window.rs` の追加分）と `ulide-perf` だけ。
- **新しい crate は `vte`（`default-features = false`）と `unicode-width`（`default-features = false`）だけ**（依存の `arrayvec`・`memchr` を含む）。`windows` の feature は `Win32_System_Console`・`Win32_System_JobObjects`・`Win32_System_Pipes` の不足分だけ足す。
- **番号**：タイマー ID 6、ダイアログの tag 16・17、ボタン 131、`WM_APP + 0x55`、`layout_owner` 0x04、E2E は E243〜E264（次の単位は E265 から）。キーマップのテスト（K）は追加しない。
- **起動時・ターミナルを開くまで何も動かさない**（`AppState.terminal` は `None`、スレッド・ジョブ・タイマーを作らない：SC-009）。アイドル（プロンプト待機）でタイマー・知らせ・描き直し 0（SC-008）。
- シェルの入出力の文字列・作業フォルダ・環境変数を、ログ・probe・測定記録に出さない（FR-040、SC-015）。
- トレイトへの追加は必ず既定の実装つき。`specs/001`〜`012` のファイルは編集しない。
- コミットは利用者の指示があるときだけ。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US10

---

## Phase 1: Setup（前提の確認・基準値・依存の判定記録）

**Purpose**: 変更の前の基準値を取り、依存を入れる判定を記録し、新しい crate の枠を作る

- [X] T001 依存の判定記録（BP-102）を `docs/decisions/` に新規作成する：`vte` 0.15（no_std、OSC 1 KiB の切り詰めの理由）と `unicode-width` 0.2（no_std、上書きの表）。OS に無い理由・ライセンス（`cargo metadata` で確認）・大きさ・代案（依存なし：A-019・A-020）を書く
- [X] T002 `cargo test --workspace`・`cargo clippy --workspace --all-targets -- -D warnings` が通ることを確かめ、件数・`git rev-parse HEAD` を新しく作る `specs/013-integrated-terminal/e2e-report.md` の「§1 開始時点」に書く。変更の前の `cargo build --release -p ulide-app` の `ulide.exe` を `target/unit12-baseline/ulide.exe` に複製する（TM9・TM10・exe の比較用）
- [X] T003 workspace の `Cargo.toml` の `[workspace.dependencies]` に `vte = { version = "0.15", default-features = false }`・`unicode-width = { version = "0.2", default-features = false }`・`ulide-term = { path = "crates/term" }` を足し、新しい crate `crates/term`（`Cargo.toml`、`src/lib.rs` に `#![forbid(unsafe_code)]` とモジュールの宣言）を作る。`crates/platform-win32/Cargo.toml` の `windows` の feature の不足分を足す
- [X] T004 [P] 番号が既存と衝突しないことをコードで確かめ、e2e-report.md §1 に書く：タイマー ID（1・2・3・5 使用中）、ダイアログの tag（〜15）、ボタン（101〜122）、`WM_APP + 0x50〜0x54`、`layout_owner`、E2E の最大番号（E242）

---

## Phase 2: Foundational（画面のモデル・疑似コンソール・描画の土台）

**Purpose**: 全ストーリーが使う OS なしのモデル（`ulide-term`）、`Pty` のトレイトと Win32 の実装、桁の格子の描画を揃える

**⚠️ CRITICAL**: このフェーズが終わるまで US の配線に入らない

- [X] T005 [P] `crates/platform/src/pty.rs`（新規）に `PtySpec`・`SpawnInfo`・`EndReason`・`PtyEnd`・`PtySink`・`PtyControl`・`Pty`（data-model.md §3）を定義し、`crates/platform/src/lib.rs` で公開する。`crates/platform/src/fake.rs` に `FakePty`・`FakePtyHandle`（contracts/platform-pty.md §1.1）を足し、PF01〜03 を表駆動で書いて通す
- [X] T006 [P] `crates/platform/src/ui.rs` に `layout_owner::TERMINAL = 0x04`・`terminal_owner(n)` と衝突しないことのテスト、`TextShaper::shape_grid_line`（既定の実装は `shape_line`）、`WindowHandler::perf_term`・`probe_terminal`（既定の実装つき）、`TerminalProbe` を足す。`FakeShaper` に `shape_grid_line` の呼び出しの記録を足す
- [X] T007 [P] `crates/term/src/attr.rs`（`Color`・`Attr`・`PackedAttr`・`AttrTable`、最大 4,096）と `crates/term/src/width.rs`（`cells()`：`unicode-width` ＋ R-08 の上書きの表）を実装する（GR08・GR22 を同じファイルの tests に）
- [X] T008 `crates/term/src/grid.rs` に `Cell`・`Line`・`PackedLine`・`Grid`（行の通し番号、スクロールバック 10,000 行の輪、`RUNS_MAX` 32、`resize` のリフローなし、`DirtyRows`、`view_offset`、`visible_rows`／`RowView`、`Selection`・`selection_text`・`word_at`、`clear`、`approx_bytes`）を実装し、GR01〜GR25 を表駆動で書いて通す（T007 の後）
- [X] T009 `crates/term/src/model.rs` に `Model`（`vte::Perform` の実装：M-017 §4.2 の表、`Modes`、問い合わせの応答 `ESC[6n`・`ESC[c`、未対応のシーケンス・OSC・DCS を捨てる）を実装し、VT01〜VT29 と GR26（10 MB の流し込みでパニックしない）を書いて通す。VT30 は記録したバイト列（`crates/term/tests/data/`）と期待のテキストで書く（T008 の後）
- [X] T010 [P] `crates/term/src/keys.rs`（`encode`：M-032 §4.3 の表）と `crates/term/src/paste.rs`（`prepare`：R-13、A-011、1 MiB で UTF-8 の境界）を実装し、KC01〜KC16・PS01〜PS08 を書いて通す
- [X] T011 `crates/term/src/session.rs` に `Signal`・`TermEvent`・`Shared`・`TermSink`（16 KiB ずつロックして `feed`、知らせは `Idle` のときだけ `wake`）・`State`・`Session`（data-model.md §2.6 の状態の表、`is_running`・`running_children`・`close`・`wait`・`poll_events`・`input`・`resize`、ログの要求・I-301 の追記）を実装し、`FakePty` で SN01〜SN22 を書いて通す（T005・T009 の後）
- [X] T012 [P] `crates/core/src/close_flow.rs` に `TermCloseState`・`TermCloseStep`・`terminal_close()`（M-016 §4.6）を足し、TC01〜TC08 を書いて通す
- [X] T013 `crates/platform-win32/src/job.rs`（新規：`WindowJob`、`KILL_ON_JOB_CLOSE`、プロセスの一覧・数・名前）と `crates/platform-win32/src/pty.rs`（新規：`Win32Pty`、`resolve_shell`、制御スレッド・読み取りスレッド、`STARTF_USESTDHANDLES`、50 ms の大きさのまとめ、閉じる順序 R-04、`fail_next`、`catch_unwind`）を実装し、`lib.rs` で公開する。PW01〜PW12 を書いて通す（T005 の後）。**最初に** PW04・PW07 で `ClosePseudoConsole` がすぐ戻り EOF が来ることを確かめる（R-18）
- [X] T014 `crates/platform-win32/src/text.rs` に `shape_grid_line`（`SetFontWeight`・`SetCharacterSpacing`、キャッシュの項目の書式のハッシュ）を実装し、PW13〜PW16 を書いて通す。**最初に** PW14（CJK・絵文字が格子に合う）を書いて確かめる（R-18。合わなければ R-10 の (b) へ切り替え、plan を直す）（T006 の後）
- [X] T015 [P] `crates/ui/src/messages.rs` に `terminal_heading`・`TERMINAL_EXITED_TAG`・`i301`・`e301`・`C009_MAIN`・`C009_SUB`・`c009_running`・`BTN_TERM_CLOSE`（131）・`TERM_CLOSE_TAG`（16）・`TERM_ERROR_TAG`（17）・右クリックメニューの文言を足し、`TERMINAL_HINT` を削除する（使っている箇所は T017 で直す）

**Checkpoint**: `cargo test -p ulide-term -p ulide-core -p ulide-platform --features fake -p ulide-platform-win32` が通る。UI にはまだ何も出ない

---

## Phase 3: User Story 1 - IDE の中でシェルを開き、コマンドを実行して結果を読む (Priority: P1) 🎯 MVP

**Goal**: Ctrl+@／Ctrl+Shift+T で cmd.exe がワークスペース（無ければホーム）で起動し、出力が描かれ、キー入力がシェルに届く

**Independent Test**: Ctrl+Shift+T → プロンプトが出る → `cd` Enter → ワークスペースのパスが出る（E244〜E247）

- [X] T016 [US1] `crates/ui/src/terminal_view.rs`（新規）に `TerminalView`（`grid_size`、セルのメトリクス、`paint` の土台：行ごとに `shape_grid_line`（owner＝`terminal_owner(0)`、line＝行の番号）→ `draw_shaped`、無効領域の行だけ描く、ロックは行の写しの間だけ）を実装し、TV01・TV08・TV09・TV20 を書いて通す
- [X] T017 [US1] `crates/ui/src/shell.rs` のターミナルの本体の描画を `TerminalView` へ委ね（案内文を外す。未起動は背景だけ）、見出しを `terminal_heading(name)` にする。`TERMINAL_HINT` を確かめている既存のテストを直し、TV02 を書く
- [X] T018 [US1] `crates/app/src/terminal_flow.rs`（新規）に `TerminalState { session, view }`、`open`（`cwd` はワークスペースのルート、無ければ `Paths::home_dir`、`cols/rows` は `grid_size`）、`notified`（`poll_events` と状態の遷移）、キー・文字の入力の配線、`paint` を実装し、`crates/app/src/controller.rs` の `dispatch`（`ViewToggleTerminal`・`TerminalOpen`）・`key_down`（`PassToShell`）・`char_input`・`notified`・`paint` から呼ぶ。`AppHandler::new` に `Arc<dyn Pty>` を渡す。TF01〜TF06・TF08 を書いて通す
- [X] T019 [US1] `crates/app/src/main.rs` で `Win32Pty` を作って渡す。`crates/ui/src/command.rs` の `is_available` に `TerminalOpen` 等を加え（`CommandContext.terminal_running`）、TF29 と `all()` の表駆動テストの期待を更新する

**Checkpoint**: 実アプリでターミナルを開き、`echo hello` の結果が見える

---

## Phase 4: User Story 2 - 色・進捗表示が崩れずに表示される (Priority: P1)

**Goal**: 16・256・RGB の色、太字・下線・反転、全角の格子

**Independent Test**: `termchild colors`・`progress`・`unsupported`・`wide`（E248〜E251）

- [X] T020 [US2] `crates/ui/src/terminal_view.rs` に背景の連続の塗り、文字色の `ColorRun`（16 色は `theme.term_ansi`、256 色は xterm の表、RGB、既定は `fg`）、反転、下線（1 物理ピクセルの `fill_rect`）、太字の範囲を実装し、TV03〜TV07 を書いて通す。`crates/ui/src/theme.rs` に `term_ansi` が無ければ足す

---

## Phase 5: User Story 3 - 大量の出力の最中も IDE が固まらない (Priority: P1)

**Goal**: 知らせは 1 つまで、描き直しは 16 ms に 1 回まで、止まれば何も動かない

**Independent Test**: TM2（H2）・TM3（大量）

- [X] T021 [US3] `crates/app/src/terminal_flow.rs` に知らせの処理（`Posted` → `Held`、変化のあった行の矩形だけ `invalidate`、16 ms 未満ならタイマー 6 を残り時間で、`timer(6)` で `kill_timer` ＋ `invalidate`、描き終えたら `Idle`・`dirty` が残っていれば `wake`、パネル非表示なら `Held` のまま・表示で全体を無効化）を実装し、`controller.rs` の `timer` から呼ぶ。TF15〜TF19・TF31 を書いて通す

---

## Phase 6: User Story 4 - 出力をさかのぼり、選択してコピーし、貼り付ける (Priority: P1)

**Goal**: スクロールバック・選択・コピー・貼り付け・Ctrl+C は割り込み

**Independent Test**: E252〜E254

- [X] T022 [US4] `crates/ui/src/terminal_view.rs` にスクロール（ホイール 3 行／OS の設定、Shift+PageUp／PageDown）、スクロールバー（描画・つまみのドラッグ）、選択（ドラッグ・ダブルクリックの `word_at`）と選択の塗り、右クリックメニューを実装し、TV12・TV14〜TV17 を書いて通す
- [X] T023 [US4] `crates/app/src/terminal_flow.rs` と `controller.rs` のマウス・コマンドの分岐に、`TerminalCopy`（`selection_text` → `set_text`、選択なしは何もしない）・`TerminalPaste`（`get_text` → `paste::prepare` → `write`）を配線し、TF13・TF14 を書いて通す

---

## Phase 7: User Story 5 - ターミナルの大きさを変えると、シェルの桁数・行数が合う (Priority: P2)

**Goal**: 表示領域の変化でグリッドとシェルの大きさを合わせる

**Independent Test**: E255（`mode con` の桁数 ＝ probe の cols）

- [X] T024 [US5] `crates/app/src/terminal_flow.rs` に、レイアウトの変化（ウィンドウの大きさ、パネルの分割線、`ViewResizePanel`、ツリーの開閉、DPI の変更）で `grid_size` を計算し直して変われば `Session::resize` を呼ぶ処理を入れ、TF30・TV19 を書いて通す

---

## Phase 8: User Story 6 - シェルが終わっても IDE は影響を受けない (Priority: P1)

**Goal**: 「[終了済み]」と I-301、出力の保持、キーの無視、開き直し

**Independent Test**: E258〜E260、TM7

- [X] T025 [US6] `crates/app/src/terminal_flow.rs` の `Ended(Exited／ReadError／Panic)` の処理（見出しの「[終了済み]」、フォーカスは動かさない、以降のキーは捨てる、`join`）と、Exited の `TerminalOpen`（古い出力を捨てて起動）を確かめ、TF21・TV18 を書いて通す

---

## Phase 9: User Story 7 - ターミナルを閉じるとシェルと子プロセスが残らない (Priority: P1)

**Goal**: 実行中の確認（SCR-014）、3 秒＋強制終了、IDE の終了での後始末

**Independent Test**: E261・E264、TM8

- [X] T026 [US7] `crates/app/src/terminal_flow.rs` に `TerminalClose`（`terminal_close()` の判定、`Ask` なら tag 16 の `request_dialog`（C-009・実行中の名前・ボタン 131／103）、`CloseNow` なら `close`・パネルを閉じる・フォーカスをエディタへ）、`dialog_done(16)`、Closing 中の `open`（`reopen`）、`Ended(Closed／ForceKilled)`（`join`・`forget_owner`・モデルを捨てる・WARN `terminal.force_kill`）を実装する。TF22〜TF27 を書いて通す
- [X] T027 [US7] ウィンドウを閉じたときの `close` と、`crates/app/src/main.rs` のメッセージループの後の `AppHandler::shutdown_terminal`（`wait(3_500)`）を実装し、TF28 を書いて通す

---

## Phase 10: User Story 8 - シェルを起動できないときは理由が分かり、編集を続けられる (Priority: P2)

**Goal**: E-301、作りかけの資源を残さない、測定モードだけの失敗の模擬

**Independent Test**: E262

- [X] T028 [US8] `Spawned(Err)` の処理（tag 17 の E-301、パネルを閉じる、フォーカスをエディタへ、ERROR の記録）と、`crates/platform-win32/src/perf.rs`・`window.rs` の `WM_APP + 0x55`（`ULIDE_PERF_READY` のときだけ `perf_term(1)` → `Win32Pty::fail_next_spawn()`）を実装し、TF20 を書いて通す

---

## Phase 11: User Story 9 - 日本語の入力とキー操作がシェルに正しく届く (Priority: P2)

**Goal**: IME の確定文字列・変換中の表示、VT のキー、IDE のキーの振り分け、点滅しないカーソル

**Independent Test**: E257・E263

- [X] T029 [US9] `crates/app/src/controller.rs` の `sync_ime` にターミナルの分岐（ファイル名検索 → ターミナル → エディタ。値が変わったときだけ `set_caret`）、`ImeEvent::Commit` の行き先、`crates/ui/src/terminal_view.rs` の IME の変換中の描画・カーソル（塗り／枠／描かない）を実装し、TF07・TF09〜TF12・TV10・TV11・TV13 を書いて通す

---

## Phase 12: User Story 10 - 使わなければ何も増えない・静かなら何もしない (Priority: P1)

**Goal**: 起動・アイドルの影響 0、測定用の要約

**Independent Test**: E243、TM4・TM5・TM9・TM10

- [X] T030 [US10] `crates/app/src/terminal_flow.rs` に `probe_terminal`（`TerminalProbe`：行のハッシュ・状態・カーソル・回数・QPC 時刻。内容は出さない）を実装し、`crates/platform-win32/src/perf.rs` の probe の JSON に `"terminal"` を足す。TF32 を書いて通す

---

## Phase 13: Polish & Cross-Cutting Concerns

- [X] T031 `cargo test --workspace`・`cargo clippy --workspace --all-targets -- -D warnings`・`cargo fmt --all --check` を通す
- [X] T032 設計書に実装との差分の注記を入れる（plan.md「設計書との差分」：M-017〜M-020・M-022・M-026・M-030・M-032・IF-001、`docs/` の該当箇所）。`CLAUDE.md` の Active Spec Kit Feature をこの単位の plan に更新する

---

## Phase 14: Final Verification（E2E と測定。Playwright の代わりに `ulide-perf`）

**Purpose**: Release ビルドで実アプリを起動し、各ストーリーの受入を画面・probe・プロセス一覧で確かめる

- [X] T033 `crates/perf/src/termchild.rs`（新規：`colors`・`progress`・`unsupported`・`wide`・`seq`・`flood`・`ignore-close`・`echo-ready`）と `crates/perf/src/main.rs` の引数解析を実装する
- [X] T034 `crates/perf/src/e2e_term.rs`（新規）と `crates/perf/src/e2e.rs` の `--only terminal` に E243〜E264 を実装する。既存の E04・E05 の期待をプロンプトの表示に合わせて直す
- [X] T035 [US1] E243〜E247・E256 を実行して合格を確かめる（起動時に子 0、開く・`cd`・`echo`、隠す・表示で同じ PID）
- [X] T036 [US2] E248〜E251 を実行して合格を確かめる（色・進捗・未対応のシーケンス・全角）
- [X] T037 [US4] E252〜E254 を実行して合格を確かめる（スクロールバック 10,000 行・選択とコピー・貼り付け）
- [X] T038 [US5] E255 を実行して合格を確かめる（`mode con` の桁数）
- [X] T039 [US9] E257・E263 を実行して合格を確かめる（IME・Ctrl+C・F6）
- [X] T040 [US6] E258〜E260 を実行して合格を確かめる（`exit`・外部からの強制終了・開き直し）
- [X] T041 [US7] E261・E264 を実行して合格を確かめる（閉じる確認・IDE の終了で残らない）
- [X] T042 [US8] E262 を実行して合格を確かめる（E-301・測定モードの外では効かない）
- [X] T043 `crates/perf/src/termperf.rs`（新規：TM1〜TM10、`termbench`）を実装し、`termperf --warm other`・`--warm none`・`termbench`・`idle`・`startup --runs 20` を実行する [US3][US10] の判定（SC-002〜SC-011・SC-013・SC-014）を `specs/013-integrated-terminal/e2e-report.md` に記録する
- [X] T044 `ulide-perf e2e`（全群）を実行して既存の E01〜E242 と E243〜E264 が全合格することを確かめ、e2e-report.md に件数を書く。`specs/backlog.md` の単位 #12 の Implement を ✅ にする

---

## Dependencies & Execution Order

- Phase 1 → Phase 2 → US の各フェーズ → Polish → Final Verification。
- Phase 2 の中：T005・T006・T007・T010・T012・T015 は並行可。T008 → T009 → T011。T013 は T005 の後、T014 は T006 の後。
- US1（T016〜T019）が他のすべての US の前提（パネルと配線）。US2〜US10 は US1 の後なら互いに独立（同じファイル `terminal_flow.rs`・`terminal_view.rs` を触るので順に進めるのが安全）。
- Final Verification は T033・T034 → T035〜T042（並行可）→ T043 → T044。

## Parallel Example

```text
# Phase 2 の最初に並行で：
T005 platform/src/pty.rs ＋ FakePty
T006 platform/src/ui.rs の追加
T007 term/src/attr.rs・width.rs
T010 term/src/keys.rs・paste.rs
T012 core/src/close_flow.rs
T015 ui/src/messages.rs
```

## Implementation Strategy

- **MVP**：Phase 1・2 と US1（T001〜T019）。実アプリでシェルを開いてコマンドを実行できる。
- 次に P1 の US2・US3・US4・US6・US7・US10、続けて P2 の US5・US8・US9。
- 最後に E2E と測定で全体を判定し、e2e-report.md に記録する。
