---
description: "Task list for 007-find-replace（ファイル内検索・置換）"
---

# Tasks: ファイル内検索・置換

**Input**: Design documents from `specs/007-find-replace/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/](contracts/)、[quickstart.md](quickstart.md)。**単位 #1〜#6 の全タスクが完了し、`ulide-perf e2e` の E01〜E114 が合格していること**（単位 #4 の `Tabs`・アクティブなタブ、#5 の `Window::clipboard`・`ImeEvent`・`WindowHandler::ime`、#6 の `EditorView::paint` の `Highlighter` 引数を使う）。Phase 2 の core（`search.rs`・`Buffer::replace`・`EditCmd` の追加）は単位 #2 のコードだけに依存するので、単位 #4〜#6 の完了を待たずに書いてよい（plan「実装の要点」1）。

**Tests**: 含める。憲章 原則 IV（BRL-012 は NFR-019 の対象）、spec FR-027・SC-004 が要求している。表駆動テストの正は [contracts/core-search.md](contracts/core-search.md)（S01〜S30、N01〜N16、B01〜B17）と [contracts/ui-findbar.md](contracts/ui-findbar.md)（K01〜K24、T01〜T16、F01〜F22、V01〜V12、M01〜M06）。画面の動作は最終フェーズの E2E（SendInput ＋ 画面取り込み ＋ probe）で確かめる。

**Organization**: ユーザーストーリー（US1＝ファイル内の文字列を探す、US2＝1 件ずつ・すべて置換する、US3＝読み取り専用のタブでは検索だけ、US4＝大きなファイルでも入力が止まらない、US5＝編集・タブの切り替えに一致が追従する、US6＝検索語・置換語の欄を普通の入力欄として使う）ごとに分ける。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace ルートで行う。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32` と `ulide-perf` だけ。`ulide-core::search` は std と `buffer`・`editor` 以外に依存しない。
- 新しい crate（dev-dependency を含む）・`windows` の feature を追加しない（A-013）。スレッドを足さない（既存の `Lane::Scan` を使う）。タイマーは 1 MB 超の入力中の 150 ms の一度だけ（`FIND_TIMER = 5`：A-020）。
- 置換・選択の移動は必ず controller の `edit()` を通す（R-04、A-011）。単位 #1〜#6 の既存の契約は変えない。トレイトへの追加は既定の実装付き。既存テストが通ることを毎回確かめる（V05：バーが無いときの描画の命令列は不変）。
- 起動時にバー・入力欄・一致の一覧を作らない。検索語・置換語・本文を probe・ログ・測定記録・ディスクに書かない（原則 V、FR-026）。
- `specs/001`〜`006` のファイルは編集しない。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US6

---

## Phase 1: Setup（前提の確認）

**Purpose**: 既存の構成と単位 #4〜#6 の実装状況を確かめ、空のモジュールを用意する

- [X] T001 `cargo build --release` と `cargo test --workspace` が通ること、`ulide-perf e2e` の E01〜E114 が合格していることを確かめ、次の現在の形を読んで差し込み位置を決める：`crates/app/src/controller.rs` の `edit()`・`key_down`・`char_input`・`mouse`・`timer`・`paint`・`notified`・`ime`／`ime_char_rect`（単位 #5）とアクティブなタブの取り方（単位 #4 の `tabs.active_mut()`、無ければ `AppState.doc`）、`crates/ui/src/editor_view.rs` の `paint` の引数（単位 #6 の `Highlighter`）、`crates/platform/src/ui.rs` の `Clipboard`・`ImeEvent`・`Composition`、`crates/app/src/workers.rs` の `submit`・`cancels`、単位 #6 の `TIMER_SYNTAX` の値（`FIND_TIMER = 5` と重ならないこと）
- [X] T002 [P] 空のモジュールを作ってビルドを通す：`crates/core/src/search.rs`（`crates/core/src/lib.rs` に `pub mod search;`）、`crates/ui/src/overlays.rs`・`crates/ui/src/overlays/text_input.rs`・`crates/ui/src/overlays/find_bar.rs`（`crates/ui/src/lib.rs` に `pub mod overlays;`）、`crates/app/src/find_flow.rs`（`crates/app/src/main.rs` に `mod find_flow;`）、`crates/perf/src/e2e_find.rs`・`crates/perf/src/findperf.rs`（`crates/perf/src/main.rs` に `mod`）

---

## Phase 2: Foundational（一致の判定・置換の編集・入力欄・測定の土台）

**Purpose**: すべてのストーリーが使う `ulide-core::search`、`EditCmd::Select`／`ReplaceRanges`、`TextInput` の基本、配色・文言、probe の `find`

**⚠️ CRITICAL**: この Phase が終わるまでストーリーの作業を始めない

### Tests（先に書き、失敗することを確認する）

- [X] T003 [P] `crates/core/src/search.rs` の `#[cfg(test)] mod tests` に contracts/core-search.md §2 の S01〜S30 を表駆動で書く。テスト用の `chunks_of(text, n)`（n バイトごとに切り UTF-8 の境界に丸めたチャンク列）で S17・S18 を、テスト内の xorshift（種を固定）と素朴な非重複探索（`fold` 後の文字列で左から）で S25（2,000 通り）を、`Instant` で S26 の線形時間（10 ms 以内）を確かめる
- [X] T004 `crates/core/src/search.rs` の tests に contracts/core-search.md §3 の N01〜N16（`FindState` の `set_result`・`next`／`prev`・`count_label`・`plan_replace_one`・`shift_after_replace`）を書く（T003 と同じファイル）
- [X] T005 [P] `crates/core/src/editor.rs` の tests に contracts/core-search.md §4 の B01〜B14・B17（ランダムな「すべて置換 → Undo」500 通りが元の `content_hash` に戻る）を、`crates/core/src/buffer.rs` の tests に B15・B16（`replace` と `apply`／`unapply` の往復、改行を含む範囲の置換後の `eol_summary` が数え直した値と一致）を書く
- [X] T006 [P] `crates/ui/src/overlays/text_input.rs` の tests に contracts/ui-findbar.md §2 の T01〜T05・T09・T13・T16（入力・削除・移動・選択・書記素単位・1,000 文字の上限・制御文字を入れない・横のずれ）を `MonoShaper` で書く

### Implementation

- [X] T007 `crates/core/src/search.rs` に定数（`MATCH_LIMIT`・`SYNC_SEARCH_LIMIT`・`QUERY_MAX_CHARS`・`DEBOUNCE`・`CANCEL_STEP`）、`Query`・`MatchRange`・`Matches`・`fold`・`find_all`（チャンクを流す KMP：区別ありはバイト列＋状態 0 の間の先頭バイトの飛ばし読み、区別なしは `fold` 後の文字単位、一致の範囲は元の本文のバイト位置、重ならない、`limit` で `truncated`、1 MiB ごとの `cancel` の確認）を実装して T003 を通す（data-model §1、research R-01・R-02、A-012、A-013）
- [X] T008 `crates/core/src/search.rs` に `FindState`（`query`・`matches`・`key`・`current`・`pending`、`set_result`・`next`・`prev`・`current_range`・`first_at_or_after`・`count_label`・`shift_after_replace`・`plan_replace_one`）と `ReplaceStep`・`CountLabel` を実装して T004 を通す（data-model §1.1、research R-06、A-008、A-009、A-018）（T007 の後）
- [X] T009 [P] `crates/core/src/buffer.rs` に `Buffer::chunks()` と `Buffer::replace(range, text) -> Edit`（削除＋挿入を 1 つの `Edit` に、改行の内訳は既存の `insert`／`remove` と同じ方法で更新）を実装して B15・B16 を通す（data-model §1.2、research R-04）
- [X] T010 `crates/core/src/editor.rs` に `EditCmd::Select { anchor, head }`（`is_edit() == false`、範囲を丸め、`undo.seal()`、`preferred_x = None`）と `EditCmd::ReplaceRanges { ranges, text }`（読み取り専用は `ReadOnly`、空なら何もしない、`begin_group` → 末尾から `Buffer::replace` → `end_group`、`EditKind::Other`、選択は R-04・A-017：1 件は置換後の直後のカーソル、複数は元のカーソルを長さの差だけずらす、`EditOutcome::changed` は既存の `Span` で）を実装して T005 を通す（T009 の後）
- [X] T011 [P] `crates/ui/src/overlays/text_input.rs` に `TextInput` の基本（data-model §2.1：`new(owner, max_chars)`・`set_text`・`select_all`・`text`、`on_key` の BackSpace・Delete・←→・Home・End・Shift 選択・Ctrl+A、`on_char`（制御文字を捨てる、1,000 文字まで）、`TextInputResult`、`serial` が変わったときだけの `shape_line(LayoutKey { owner, line: 0, revision: serial }, FontRole::Ui)`、`stops` からのキャレットの x、`scroll_x`、`caret_rect`、`paint`（背景 `bg`・文字 `fg`・選択 `selection`・キャレット `caret`・枠の色は引数））を実装して T006 を通す。`OWNER_FIND_QUERY = 0xFFFF_FF01`・`OWNER_FIND_REPLACE = 0xFFFF_FF02` を `crates/ui/src/overlays.rs` に定義する（research R-08、A-021）
- [X] T012 [P] `crates/ui/src/theme.rs` に `Theme::find_match_bg(row_bg) -> Color`（selection と行の背景の各チャネルの 1:1 の平均、丸め）とライト・ダークの値のテスト（ライト・bg で `#D6EBFF`）を、`crates/ui/src/messages.rs` に `I004_NO_MATCH`（「一致する箇所はありません」）・`i008_replaced(n)`（「{n} 件を置換しました。」）・`NOTICE_I004`・`NOTICE_I008`・`FIND_SEARCHING`（「検索中…」）・`FIND_TRUNCATED`（「100,000+」）と文言のテストを足す（data-model §2.3・§2.4、research R-09、A-015）
- [X] T013 [P] `crates/ui/src/command.rs` の `is_available` に `EditFind`・`EditReplace` を足し、タブがあるときだけ有効・タブが無いと無効（K24）のテストと、メニュー［編集］→［検索］［置換］が有効になるテスト（`crates/ui/src/keymap.rs` の tests）を足す
- [X] T014 [P] `crates/platform/src/ui.rs` に `FindProbe`（data-model §5）と `WindowHandler::probe_find(&self) -> Option<FindProbe> { None }` を足し、`crates/platform-win32/src/perf.rs` の `probe_json_full` の末尾に `"find":{…}`／`"find":null`（contracts/perf-cli.md §4 のキーの順、座標は DIP）を足して、キーの順と `null` の単体テストを書く
- [X] T015 [P] `crates/perf/src/probe.rs` に `find` の読み取り（`FindProbe` 相当の構造体、`find:null` の扱い）を、`crates/perf/src/fixtures.rs` に `ac036.txt`・`ac037.txt`・`ro_find.txt`・`find_ja.txt`・`find_1mb.txt`・`find_10mb.txt`・`find_lines.txt`・`find_tab2.txt`（contracts/perf-cli.md §1）の生成を足す

**Checkpoint**: core の表がすべて通り、ui に入力欄の部品と配色・文言、probe に `find` の口がある

---

## Phase 3: User Story 1 - ファイル内の文字列を探す (Priority: P1) 🎯 MVP

**Goal**: Ctrl+F でバーを開き、検索語の一致をすべて強調し、件数・次へ／前へ・区別の切り替え・一致なしの表示・閉じるができる

**Independent Test**: `Foo foo FOO` のファイルで Ctrl+F →「foo」で 3 件、Alt+C で 1 件、「bar」で I-004（E115〜E120）

### Tests

- [X] T016 [P] [US1] `crates/ui/src/overlays/find_bar.rs` の tests に contracts/ui-findbar.md の V08・V09（配置）、V11・V12（件数欄・`Aa`）、K05・K06・K09・K11・K15（検索モードの部品の Tab 順）を `FindOutcome` の比較で、M01・M03・M06 をマウスの当たり判定で書く
- [X] T017 [P] [US1] `crates/ui/src/editor_view/tests.rs` に V01〜V05（一致の背景の混色・現在行の混色・現在の一致の `stroke_rect`・表示範囲外の命令なし・`find == None` で単位 #2 の命令列と同じ）を `RecordingRenderer` で書く
- [X] T018 [P] [US1] `crates/app/src/controller.rs` の tests（または `crates/app/src/find_flow.rs` の tests）に K01・K03・K07〜K10・K24、F01〜F06、M01・M02（バーのフォーカスとエディタのクリック）を `FakeWindow` で書く

### Implementation

- [X] T019 [US1] `crates/ui/src/overlays.rs` に `FIND_TIMER: TimerId = 5`（既存の `AUTOSCROLL_TIMER`・`NOTICE_TIMER`・単位 #6 の `TIMER_SYNTAX` と重ならないことのテスト付き：A-020）と `FindHighlights<'a> { ranges: &'a [MatchRange], current: Option<usize> }` を、`crates/ui/src/overlays/find_bar.rs` に `FindBar` の検索モード（`open`・`layout`（幅 420／エディタ幅 440 未満は幅 − 20、右端はスクロールバーの左、上端 + 4、1 段 30）・`FindItem`・`focus`・`on_key`（research R-07 の 1・2：Enter・Shift+Enter・F3・Shift+F3・Esc・Alt+C・Tab・Shift+Tab・ボタンの Space／Enter）・`on_char`・`on_mouse`・`highlights`・`paint`（背景 `chrome_bg`、外枠、入力欄、`Aa` `↑` `↓` `×`、件数欄：data-model §2.3）・`probe`）と `FindOutcome`・`FindAction` を実装して T016 を通す
- [X] T020 [US1] `crates/ui/src/editor_view.rs` の `paint` に `find: Option<FindHighlights>` を足し（単位 #6 の引数と並べる）、行ごとに「現在行の背景 → 一致の背景（`partition_point` で行に掛かる一致を引き、`Theme::find_match_bg(row_bg)`、長い行は窓の範囲で切る）→ 選択 → 本文 → 現在の一致の枠（`stroke_rect` 1 DIP `focus_border`：A-014）」の順に描いて T017 を通す。既存の呼び出し（app・tests）には `None` を渡す（research R-09）
- [X] T021 [US1] `crates/app/src/find_flow.rs` に `FindMemory`、`open`（初期値：選択が空でなく 1 行以内ならその文字列（1,000 文字まで）、それ以外は `find_memory.query`。既に開いていればモードを合わせて検索語へフォーカス・全選択・`anchor` を取り直す：A-004、A-006）、`search_now`（1,000,000 バイト以下は `find_all(buffer.chunks(), limit=MATCH_LIMIT)` を同期で、`set_result(key=(TabId, revision), at=anchor)`、`move_selection` なら `edit(EditCmd::Select)`）、`run`（`SelectNext`／`SelectPrev` → `state.next()`／`prev()` → `edit(Select)`、`Close`、`FocusEditor`）、`close`（`find_memory` へ書き戻し → `find = None` → エディタの表示領域とバーの矩形を無効化）を実装する
- [X] T022 [US1] `crates/app/src/controller.rs` に `AppState.find: Option<FindBar>`・`find_memory` を足し、`dispatch` の `EditFind`／`EditReplace` → `find_flow::open`、`key_down` の先頭でバーへの振り分け（バーにフォーカス／バーが開いていてエディタにフォーカスの 2 通り、`composing` は渡さない、処理しなかったキーは従来どおり：K01〜K10・K21・K24）、`char_input`（バーにフォーカスがあれば入力欄、変わったら `search_now(move_selection=true)`）、`mouse`（バーの矩形ならバー、エディタの本文ならバーのフォーカスを外してエディタ）、`cursor_at`（入力欄で I ビーム）、`paint`（`view.paint(…, find.highlights())` → バー → `shell.paint_chrome`）、F6 でほかの領域へ移ったらバーのフォーカスを外す、`probe_find` を実装して T018 を通す

**Checkpoint**: US1 だけで「検索して一致を見る」が動く（MVP）

---

## Phase 4: User Story 2 - 1 件ずつ・すべて置換する (Priority: P1)

**Goal**: Ctrl+H の置換モードで、現在の一致の置換と次への移動、すべて置換（1 回の Undo で戻る）、I-008 の表示

**Independent Test**:「foo」3 箇所のファイルで 1 件置換 → すべて置換 → Ctrl+Z 1 回で、すべて置換の前に戻る（E121〜E123）

### Tests

- [X] T023 [P] [US2] `crates/ui/src/overlays/find_bar.rs` の tests に置換モードの K12・K13・K15（2 段目を含む Tab 順）・K16、M04 を、`crates/app/src/find_flow.rs` の tests に K02・K04・K19、F16〜F20 を書く

### Implementation

- [X] T024 [US2] `crates/ui/src/overlays/find_bar.rs` に置換モード（2 段目の置換語の `TextInput`、［置換］［すべて置換］、高さ 60、置換語での Enter → `ReplaceOne`、Ctrl+Alt+Enter → `ReplaceAll`、Ctrl+H／Ctrl+F のモードの切り替え：A-004）を実装して T023 の ui 部分を通す
- [X] T025 [US2] `crates/app/src/find_flow.rs` に `replace_one`（`plan_replace_one(sel)` → `Replace` なら `edit(EditCmd::ReplaceRanges { ranges: vec![r], text })` → 1 MB 以下は同期で再検索して置換後の終端以降の最初の一致（無ければ先頭）を `Select`、残っていなければ置換後の直後のカーソルと I-004：A-009／`SelectOnly` なら `Select`）と `replace_all`（`find_all(limit=None)` を UI スレッドで → 0 件なら内容・Undo を変えず I-008（0 件）：A-003 → `edit(ReplaceRanges)` → `show_notice_timed(I-008, NOTICE_MS)` → 再検索）を実装し、置換を行ったら両方の `TextInput::clear_history()`（A-010）。`edit()` が `ReplaceRanges` の `ReadOnly` で I-006 を出さないようにする（F21）。T023 の app 部分を通す

**Checkpoint**: US1 と US2 で AC-036・AC-037 の操作が通る

---

## Phase 5: User Story 3 - 読み取り専用のタブでは検索だけできる (Priority: P1)

**Goal**: 読み取り専用のタブでは置換語・［置換］・［すべて置換］が無効で、どの操作でも内容が変わらない

**Independent Test**: 読み取り専用のファイルで置換の操作をすべて送っても `hash` 不変・未保存にならない（E124）

### Tests

- [X] T026 [P] [US3] `crates/ui/src/overlays/find_bar.rs` の tests に V10、M05、K14、無効な部品を Tab 順で飛ばすことを、`crates/app/src/find_flow.rs` の tests に F21 を書く

### Implementation

- [X] T027 [US3] `crates/ui/src/overlays/find_bar.rs` に `read_only`（置換語・［置換］・［すべて置換］の描画を `line_number`、キー・クリック・Tab 順で無効）を、`crates/app/src/find_flow.rs` の `open` と各操作の前に、アクティブなタブの `editor.read_only` を `FindBar.read_only` に写す処理を実装して T026 を通す（FR-016、BRL-012 5）

**Checkpoint**: BRL-012 の 5 つの規則がすべて実装された

---

## Phase 6: User Story 4 - 大きなファイルでも入力が止まらない (Priority: P1)

**Goal**: 1 MB を超えるタブではデバウンス＋ワーカーで検索し、古い結果を捨て、打ち切り・「検索中…」を表示し、放置で何も動かない

**Independent Test**: 10 MB のファイルで検索語を入力して応答なし 0 回・1 秒以内に結果、1 文字の検索語で「100,000+」、放置で CPU 0（E125・E126・E133、`findperf`）

### Tests

- [X] T028 [P] [US4] `crates/app/src/workers.rs` の tests に `Job::Find` の結果・取り消し（`cancel` の後は `result: None`）を、`crates/app/src/find_flow.rs` の tests に F07〜F11・F22（`FakeWindow` のタイマーの記録、古い `req`・違う `revision` の結果を捨てる、放置で無効化・タイマー・依頼が無い）と N08 の打ち切りの一覧での折り返しの表示を書く

### Implementation

- [X] T029 [US4] `crates/app/src/workers.rs` に `Job::Find { req, tab, snapshot, query, limit }`・`Notify::Found { req, tab, revision, result }` を足し、`submit` で `Find` の `req` も `cancels` に登録、`try_recv` で `Found` の `req` を外し、`run_job` で `find_all(snapshot.chunks(), …, Some(cancel))` を呼ぶ（`Lane::Scan`）。T028 の workers 部分を通す（research R-03、data-model §3.1）
- [X] T030 [US4] `crates/app/src/find_flow.rs` の `search_now` に 1,000,000 バイト超の経路（`pending = true`、`set_timer(FIND_TIMER, 150)` の張り直し）を、`on_timer`（`kill_timer` → 前の `req` を `cancel` → `submit(Lane::Scan, Job::Find)`）、`on_found`（`req` と `(TabId, revision)` が一致したときだけ `set_result`・`pending = false`・検索語の変更による検索なら `Select`、ほかは捨てる）を実装し、`crates/app/src/controller.rs` の `timer`（`FIND_TIMER` → `find_flow::on_timer`）と `on_notify`（`Notify::Found` → `find_flow::on_found`）に接続して T028 を通す。件数欄の「検索中…」「{i}/100,000+」は `count_label` から描く（FR-023、FR-024、A-008）
- [X] T031 [US4] `crates/app/src/find_flow.rs` の `replace_one` に 1 MB 超の経路（`shift_after_replace` で仮の一覧を作って次の一致を `Select` → デバウンスなしでワーカーへ再検索）を実装し、テスト（2 MB の内容で 1 件置換の後に次の一致が選ばれ、ワーカーの結果で件数が直る）を足す（research R-06、A-018）

**Checkpoint**: NFR-005・NFR-009 の経路がそろった（測定は最終フェーズ）

---

## Phase 7: User Story 5 - 編集・タブの切り替えに一致が追従する (Priority: P2)

**Goal**: バーを開いたままの編集・Undo・開き直し・タブの切り替えで一致を求め直し（選択は動かさない）、スクロールバーの横に目印を描く

**Independent Test**: バーを開いたまま一致の文字列を入力・Undo して件数が追従、Ctrl+Tab で件数が切り替わる、目印の画素（E127〜E129）

### Tests

- [X] T032 [P] [US5] `crates/app/src/find_flow.rs` の tests に F12〜F15・K21（F6 でバーのフォーカスが外れる）を、`crates/ui/src/editor_view/tests.rs` に V06・V07（目印の位置と描画回数の上限）を書く

### Implementation

- [X] T033 [US5] `crates/app/src/find_flow.rs` に `sync`（バーが開いていて検索語が空でなく、アクティブなタブの `(TabId, revision)` が `state.key` と違えば `search_now(move_selection=false)`、`read_only` を写す、タブが無ければ `close`：research R-11、FR-010a、FR-018〜FR-020）を実装し、`crates/app/src/controller.rs` の `edit()` の最後、ファイルの読み込み・置き換えの完了（単位 #3 の `after_replace`）、タブの切り替え・閉じる（単位 #4）、`notified` の後から呼んで T032 の app 部分を通す
- [X] T034 [US5] `crates/ui/src/editor_view.rs` の縦スクロールバーの描画に目印（溝の 2 DIP ごとの区間の行の範囲 → `line_start` のバイト範囲 → `partition_point` で一致の開始の有無 → 溝の左に 2 × 2 DIP の `focus_border`：research R-10、S-34）を足して V06・V07 を通す

**Checkpoint**: バーを開いたままの作業が自然に続けられる

---

## Phase 8: User Story 6 - 検索語・置換語の欄を普通の入力欄として使う (Priority: P2)

**Goal**: 入力欄のコピー・切り取り・貼り付け（最初の行だけ）・1 段の取り消し・IME・マウスの選択

**Independent Test**: IME で日本語を検索、改行を含む文字列の貼り付けで最初の行だけ（E130〜E132）

### Tests

- [X] T035 [P] [US6] `crates/ui/src/overlays/text_input.rs` の tests に T06〜T08・T10〜T12・T14・T15（`FakeClipboard` と `ImeEvent`）を、`crates/app/src/find_flow.rs`（または controller）の tests に K17・K18・K20・K22・K23 と IME の振り分け（バーにフォーカスがあるときの `ime(Commit)` は入力欄へ、`ime_char_rect` は入力欄の矩形）を書く

### Implementation

- [X] T036 [US6] `crates/ui/src/overlays/text_input.rs` に Ctrl+C／Ctrl+X／Ctrl+V（`&dyn Clipboard`、貼り付けは最初の `\r`／`\n` の前まで・1,000 文字まで、`Locked` 等の失敗は何もしない）、1 段の Undo／Redo（連続する文字入力は 1 段にまとめる、段が無ければ `Ignored`）、`clear_history`、マウスのクリック・Shift＋クリック・ドラッグ・ダブルクリック（単語）を実装して T035 の T06〜T08・T10〜T12 を通す（research R-08、A-010）
- [X] T037 [US6] `crates/ui/src/overlays/text_input.rs` に `on_ime`（`Composition` を欄の中に下線付きで描く・`serial` を増やす、`Commit` で挿入、変換中は検索しない）と `char_rect`（保持した整形結果から答え、再整形しない）を、`crates/app/src/controller.rs` の `ime`・`ime_char_rect` と `ImeControl::set_caret` の同期にバーのフォーカスでの振り分けを実装して T035 の残りを通す（contracts/ui-findbar.md §6）

**Checkpoint**: 全ストーリーの実装が終わった

---

## Phase 9: ulide-perf（E2E と測定の道具）

**Purpose**: 最終フェーズで使う E2E と測定を用意する（contracts/perf-cli.md）

- [X] T038 [P] `crates/perf/src/e2e_find.rs` に E115〜E133（contracts/perf-cli.md §2：probe の `find`・`hash`・`sel`・`doc`・`notice`、一致の背景・枠・バー・目印・`error` の画素、`ReadOnlyGuard`、単位 #5 の `clip.rs` の保存と復元、`WM_APP + 0x51` の IME の開始と終了、`SendMessageTimeout(WM_NULL, 100 ms)` の応答なしの数え）を書き、`crates/perf/src/main.rs` に `e2e --only find` を足す（引数の解析のテスト付き）
- [X] T039 [P] `crates/perf/src/findperf.rs` に `findperf`（同期の入力の遅延、ワーカーの入力の遅延・応答なし・`settle_ms`、すべて置換の時間・件数・Undo で戻ること：contracts/perf-cli.md §3）を書き、`crates/perf/src/main.rs` にサブコマンドを足す。入力の遅延の区間は単位 #2 の `latency.rs` の入力ログを流用する

---

## Phase 10: Polish & Cross-Cutting Concerns

- [X] T040 [P] 設計書の注記（plan.md「設計書との差分」）：`docs/02_Detailed_Design/11_Module_Design/M-004_buffer.md`（`chunks`・`replace`）、`M-006_editor.md` §3（`EditCmd::Select`・`ReplaceRanges`）、`M-007_search.md` §4・§5（チャンクの KMP、`MatchRange`、`key`、置換は `EditCmd` 経由、1 MB 超の 1 件置換の仮の一覧）、`M-030_ui_editor_view.md` §4.1（一致の背景の混色・枠の色・目印の方式、`FIND_TIMER`）、`M-033_ui_overlays.md` §4.2・§4.4・§5（副フォーカス、`owner` の値、F3・Esc の扱い）、`M-003_workers.md` §4（`Job::Find` の取り消しの登録）、`M-037_perf_harness.md` §3（`--only find`・`findperf`・probe の `find`）、`docs/02_Detailed_Design/07_Screen_Design/SCR-003_検索・置換バー.md` §1（現在の一致の枠の色）を更新する
- [X] T041 [P] `cargo clippy --workspace -- -D warnings` と `cargo fmt --check` を通し、`crates/core/src/search.rs`・`crates/ui/src/overlays/*.rs` の公開項目にドキュメントコメントがあることを確かめる
- [X] T042 exe の大きさ（この単位の前後の `target/release/ulide.exe` のバイト数）を比べ、増分を記録する（見積もり +40〜80 KB：research R-14、SC-008）。100 KB を超えたら FindBar の描画・TextInput の重複を見直す

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: 実アプリ（Release ビルド）を `SendInput` で操作し、画面の取り込みと計測値で受入条件を確かめる（Playwright は使わない：憲章「開発フローと品質ゲート」）

- [X] T043 [P] [US1] `ulide-perf e2e --only find` の E115〜E120 で、AC-036 の (1) 3 件 (2) 区別ありで 1 件 (3) 一致なし（I-004・`error` の枠）、次へ／前へ・F3 の折り返し、選択からの初期値、Esc で閉じて選択が残ることを確かめる（SC-001）（`crates/perf/src/e2e_find.rs`）
- [X] T044 [P] [US2] E121〜E123 で、AC-037 の 1 件置換・すべて置換（I-008）・Ctrl+Z 1 回で戻ること（置換語の欄から：A-010）を `hash` と画面で確かめる（SC-002）（`crates/perf/src/e2e_find.rs`）
- [X] T045 [P] [US3] E124 で、読み取り専用のタブの置換の部品が無効で、クリック・Ctrl+Alt+Enter の後も `hash` 不変・未保存にならないことを確かめる（SC-003）（`crates/perf/src/e2e_find.rs`）
- [X] T046 [P] [US4] （SC-005 は PO 判断 2026-11-30 で単位 #16 に引き継ぎ。SC-006・SC-007 は合格） E125・E126・E133 と `ulide-perf findperf`（sync_p95 ≤ 16.7 ms：SC-005、async_p95 ≤ 100 ms・hangs 0・settle ≤ 1,000 ms：SC-006、replace_all_ms・undo_ok：SC-007）を基準機で測り、値を記録する（`crates/perf/src/e2e_find.rs`、`crates/perf/src/findperf.rs`）
  - 2026-11-30：E125・E126・E133 と async p95（14.97〜30.13 ms）・hangs 0・settle（176〜196 ms）・すべて置換（194〜218 ms、`undo_ok`）は合格。**sync p95 が 44.84〜53.41 ms で SC-005（16.7 ms）未達 → PO 判断待ち**（e2e-report.md §4.3。1 画面の描き直しの PageDown も p95 23.00 ms）
- [X] T047 [P] [US5] E127〜E129 で、バーを開いたままの入力・Undo で件数が追従し選択が動かないこと、Ctrl+Tab で件数が切り替わること、スクロールバーの目印の画素を確かめる（`crates/perf/src/e2e_find.rs`）
- [X] T048 [P] [US6] E130〜E132 で、改行を含む貼り付けが最初の行だけになること、IME の日本語で検索できること、Tab／Shift+Tab の順を確かめる（`crates/perf/src/e2e_find.rs`）
- [X] T049 [P] `ulide-perf startup --runs 20`（中央値 ≤ 100 ms）と `ulide-perf idle`（PWS ≤ 30 MB、CPU ≤ 0.1%）を測り、SC-008 の値と T042 の exe の増分を記録する。research.md R-14・R-01・R-05 の見積もりを実測値で直す（`specs/007-find-replace/research.md`）
- [X] T050 Release ビルドで `ulide-perf e2e`（全範囲：E01〜E133）と `cargo test --workspace` を実行してすべて合格することを確かめ、結果（各 SC の値、E2E の合否、測定値）を `specs/007-find-replace/e2e-report.md` に quickstart.md §3 の手順どおりに記録し、`quality-gate` を通す
  - 2026-11-30：E2E 122/122（tree の群は単位 #8 の UI 未接続のため群ごとに `--only` で実行）、`cargo test --workspace` 1,380 件合格。SC-005 の未達（T046）は PO 判断 2026-11-30 で単位 #16（全画面の描き直しの高速化）に引き継ぎ、単位 #7 は完了とする

**Checkpoint**: 全ストーリーの受入条件が実アプリで確かめられた

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**：単位 #1〜#6 の完了が前提（core の T003〜T010 だけは単位 #2 の上で先に進めてよい）
- **Foundational (Phase 2)**：Setup の後。すべてのストーリーをブロックする。T007 → T008、T009 → T010。T011〜T015 は並行可
- **US1 (Phase 3)**：Phase 2 の後。T019 → T021 → T022、T020 は T019 と並行可
- **US2 (Phase 4)**：US1 の T019・T021・T022 の後（バー・`edit(Select)` の経路を使う）
- **US3 (Phase 5)**：US2 の T024・T025 の後（置換の部品があること）
- **US4 (Phase 6)**：US1 の T021 の後。T029 → T030 → T031（T031 は US2 の T025 の後）。US3 とは独立
- **US5 (Phase 7)**：US1 の T021・T022 の後。T034 は T020 の後。US2〜US4 とは独立
- **US6 (Phase 8)**：Phase 2 の T011 と US1 の T022 の後。US2〜US5 とは独立
- **Phase 9（ulide-perf）**：T038・T039 は Phase 2 の T014・T015 の後に書き始められる。通るのは US1〜US6 の実装の後
- **Polish (Phase 10)**：全ストーリーの後
- **Final Verification**：Polish の後（最後の関門）

### User Story Dependencies

- **US1 (P1)**：Phase 2 の後。他のストーリーに依存しない（MVP）
- **US2 (P1)**：US1 のバーと選択の経路に乗る
- **US3 (P1)**：US2 の置換の部品に乗る
- **US4 (P1)**：US1 の `search_now` に乗る（1 件置換の 1 MB 超の経路だけ US2 に乗る）
- **US5 (P2)**：US1 に乗る
- **US6 (P2)**：Phase 2 の `TextInput` と US1 の振り分けに乗る

### Within Each User Story

- テストを先に書き、失敗することを確かめてから実装する
- core → ui → app の順（依存の向き）

### Parallel Opportunities

- Phase 2：T003（search.rs）・T005（editor.rs／buffer.rs）・T006（text_input.rs）のテストは別ファイルで並行可。T009・T011・T012・T013・T014・T015 は別ファイルで並行可
- Phase 3 以降：US4（T029〜T030）・US5（T033〜T034）・US6（T036〜T037）は US1 の後に並行可（触るファイルが重なる `find_flow.rs`・`controller.rs` は 1 人ずつ順に）
- Phase 9：T038・T039 は並行可

---

## Parallel Example: Phase 2

```bash
Task: "T003 S01〜S30 の表駆動テスト in crates/core/src/search.rs"
Task: "T005 B01〜B17 のテスト in crates/core/src/editor.rs, crates/core/src/buffer.rs"
Task: "T006 T01〜T05・T09・T13・T16 のテスト in crates/ui/src/overlays/text_input.rs"
Task: "T012 find_match_bg と I-004・I-008 の文言 in crates/ui/src/theme.rs, crates/ui/src/messages.rs"
Task: "T014 FindProbe と probe の JSON in crates/platform/src/ui.rs, crates/platform-win32/src/perf.rs"
```

## Parallel Example: User Story 4・5・6（US1 の後）

```bash
Task: "T029 Job::Find・Notify::Found in crates/app/src/workers.rs"
Task: "T034 スクロールバーの目印 in crates/ui/src/editor_view.rs"
Task: "T036 TextInput のクリップボード・Undo・マウス in crates/ui/src/overlays/text_input.rs"
```

---

## Implementation Strategy

### MVP First (User Story 1 Only)

1. Phase 1・2（core の検索・置換の編集、入力欄の基本、probe の口）
2. Phase 3（US1）：Ctrl+F で探して強調・件数・次へ／前へ
3. **STOP and VALIDATE**：E115〜E120 と、`findperf` の同期の入力（1 MB で p95 ≤ 16.7 ms）を早めに測り、R-01 の検索の速さの見積もりを確かめる

### Incremental Delivery

1. US1 → US2（置換。E121〜E123）→ US3（読み取り専用。E124）→ US4（大きなファイル。E125・E126・E133、`findperf`）→ US5（追従。E127〜E129）→ US6（入力欄。E130〜E132）
2. 各ストーリーの後に `cargo test --workspace` と既存の E2E（E01〜E114）を通し、後退が無いことを確かめる
