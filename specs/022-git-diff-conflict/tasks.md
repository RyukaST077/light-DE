# Tasks: Git の差分ビューとコンフリクト補助（インライン差分・コンフリクト強調／簡易解決・変更破棄）

**Input**: Design documents from `specs/022-git-diff-conflict/`

**Prerequisites**: `plan.md`, `spec.md`, `research.md`, `data-model.md`, `contracts/`

**Organization**: Tasks are grouped by user story (US1〜US4) so each increment is independently testable.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies)
- **[Story]**: Which user story this task belongs to (`[US1]`, `[US2]`, `[US3]`, `[US4]`)
- Exact file paths are included in every task

---

## Phase 1: Setup (ベースライン確保)

**Purpose**: 変更前の Release ビルド `target/release/ulide.exe` をビルド・退避し、exe サイズ増加（≤ 80 KiB）と性能比較の基準を確保する

- [X] T001 変更前の Release ビルド `cargo build --release -p ulide-app` を作成し、`target/ulide-perf/baseline-unit22-ulide.exe` に退避してバイト数を記録する（2,667,008 B）

---

## Phase 2: Foundational (コア・プラットフォーム・UI 共通・ワーカー基盤)

**Purpose**: 全ユーザーストーリーが依存するコア解析・単一 Undo 置換・仮想差分タブ・`GitOp` 拡張・配色・コマンド／キー／メニュー／メッセージ・ワーカーレーンを整備する

**⚠️ CRITICAL**: ユーザーストーリー実装前に完了すること

- [X] T002 [P] `ulide_core::git` に `DiffLineKind`, `UnifiedDiff`, `parse_unified_diff`, `jump_line_list`, `ConflictBlock`, `ConflictChoice`, `ConflictRowKind`, `line_might_be_conflict_marker`, `scan_conflicts`, `conflict_row_kind`, `conflict_at_line`, `jump_conflict`, `resolve_conflict_edit` とテーブル駆動単体テスト（UD01〜UD08, CF01〜CF14）を実装する（`crates/core/src/git.rs`）
- [X] T003 [P] `EditorState` に単一 Undo 可能な範囲置換・カーソル先頭配置・選択解除を行う `apply_replace_range` と単体テスト（Undo/Redo 復元含む）を追加し、`Tab` に `DiffTabData`・`diff_view`・`is_diff_view` と `Tabs::open_or_update_diff` / `find_diff_by_source` / `close_diff_for_source` / `close_all_diffs` および単体テストを実装する（`crates/core/src/editor.rs`, `crates/core/src/tabs.rs`）
- [X] T004 [P] `GitOp::DiffUnifiedHead`・`GitOp::DiscardFile` と `FakeGitRunner` 対応、`GitProbe` の 5 フィールド（`active_is_diff`, `diff_hunk_count`, `diff_truncated`, `active_conflict_count`, `discard_completed_count`）および JSON シリアライズを追加する（`crates/platform/src/git.rs`, `crates/platform/src/fake.rs`, `crates/platform/src/ui.rs`, `crates/platform-win32/src/perf.rs`）
- [X] T005 `Win32GitRunner` に `DiffUnifiedHead`（`--unified=3 HEAD`）・`DiscardFile`（`checkout HEAD -- <repo_rel>`）・`validate_repo_rel` パス検証を実装し、実 `git` 単体テスト GP06〜GP08 を追加する（`crates/platform-win32/src/git.rs`）
- [X] T006 [P] `Theme` に差分・コンフリクト配色 7 トークン（`git_diff_add_bg`, `git_diff_del_bg`, `git_diff_hunk_bg`, `git_conflict_current_bg`, `git_conflict_incoming_bg`, `git_conflict_base_bg`, `git_conflict_marker_bg`）を追加し、`messages.rs` に `C-011`・`E-403`・`I-405`〜`I-413`・`GIT_DISCARD_CONFIRM_TAG`（22）・`GIT_DISCARD_ERROR_TAG`（23）・`BTN_GIT_DISCARD`（151）を追加する（`crates/ui/src/theme.rs`, `crates/ui/src/messages.rs`）
- [X] T007 `Command` に新規 7 コマンド（`GitShowDiff`, `GitNextConflict`, `GitPrevConflict`, `GitAcceptCurrent`, `GitAcceptIncoming`, `GitAcceptBoth`, `GitDiscardFile`）と `CommandContext.active_is_diff` を追加し、`keymap.rs` にショートカット 3 種（`Ctrl+Shift+D`, `Alt+F7`, `Shift+Alt+F7`）と［Git(G)］メニュー 13 項目を反映して、`command.rs` / `keymap.rs` / `shell/menu.rs` の単体テストを更新する（`crates/ui/src/command.rs`, `crates/ui/src/keymap.rs`, `crates/ui/src/shell/menu.rs`）
- [X] T008 `Workers` の `Lane::Git` に `Job::GitDiffUnified` / `Job::GitDiscard`（復元直後の `fileio::load` 読み込み含む）および `Notify::GitDiffUnified` / `Notify::GitDiscard` を追加する（`crates/app/src/workers.rs`）

**Checkpoint**: コア解析・仮想タブ・安全な `git` 実行・UI 定義・ワーカーレーンがすべて単体テスト付きで完成

---

## Phase 3: User Story 1 - 変更ファイルのインライン差分ビューを表示する (Priority: P1) 🎯 MVP

**Goal**: `Ctrl+Shift+D` または［Git(G)］→［差分を表示(D)］で追跡済み変更ファイルのユニファイド差分を仮想読み取り専用タブとして開き、追加・削除・ハンク・ヘッダを色分け描画、重複再利用、`Alt+F5`/`Shift+Alt+F5` ハンク移動、未保存通知・非対象通知・バイナリ/大容量防御・ワークスペース切替クローズを実現する

**Independent Test**: `FakeGitRunner` 結合テストで、差分タブ生成・重複再利用・`Alt+F5` 移動・`Ctrl+S` 保存不可・未保存通知 `I-406`・変更なし/バイナリ/未追跡/非 Git/`git.status=false` 通知・ワークスペース切替クローズを確認する

- [X] T009 [P] [US1] `EditorView::paint_with_git` を拡張し、仮想差分タブの行背景色（`Added` / `Deleted` / `Hunk`）および差分行テキスト色（`Added` / `Deleted` / `Hunk` / `Header` / `Context`）を表示行範囲のみ描画し、単体テストを追加する（`crates/ui/src/editor_view.rs`, `crates/ui/src/editor_view/tests.rs`）
- [X] T010 [US1] `GitFlow` にユニファイド差分要求管理（`plan_unified_diff`, `on_unified_diff_done`, キャンセル・世代検証）を実装する（`crates/app/src/git_flow.rs`）
- [X] T011 [US1] `AppHandler` へ `Command::GitShowDiff`、仮想差分タブの作成／重複再利用、差分タブ上での `Alt+F5` / `Shift+Alt+F5` ハンク移動、`Save`/`SaveAs` ガード（`active_is_diff`）、ワークスペース切替時の全差分タブ自動クローズ、および `Notify::GitDiffUnified` 処理を接続し、結合テストを追加する（`crates/app/src/controller.rs`, `crates/app/src/file_flow.rs`, `crates/app/src/controller/tests/git_tests.rs`）

**Checkpoint**: User Story 1（インライン差分ビュー）が単独で機能・結合テスト合格

---

## Phase 4: User Story 2 - マージコンフリクト箇所の強調表示と移動 (Priority: P1)

**Goal**: `git.status` 有効時に 2-way および `diff3` コンフリクト領域を外部 `git` 起動なしで検出し、表示行のみ背景強調するとともに、`Alt+F7` / `Shift+Alt+F7` でコンフリクト間を循環移動でき、通常編集時の入力遅延を悪化させないこと

**Independent Test**: `EditorView` 描画テストと `AppHandler` 結合テストで、2-way / `diff3` の行背景強調、`Alt+F7`/`Shift+Alt+F7` 循環移動、0 件時 `I-408`、不完全マーカー無視、通常編集時の O(1) 再走査スキップ、`git.status = false` 非強調を確認する

- [X] T012 [P] [US2] `EditorView::paint_with_git` にコンフリクト行背景描画（`Marker` / `Current` / `Base` / `Incoming`、表示行のみ描画、`find_match_bg` と横スクロールガター上書き整合）と単体テストを追加する（`crates/ui/src/editor_view.rs`, `crates/ui/src/editor_view/tests.rs`）
- [X] T013 [US2] `GitFlow` にタブ別コンフリクトキャッシュ（`conflicts_for_tab`, `sync_conflicts_for_tab`, 通常編集時の O(1) 早期スキップ, `jump_conflict`）を実装する（`crates/app/src/git_flow.rs`）
- [X] T014 [US2] `AppHandler` に `Command::GitNextConflict` / `GitPrevConflict`（0 件時 `I-408`、`git.status = false` 時 `I-403`）、描画時コンフリクト引き渡し、ファイル読込・タブ切替・編集時の軽量キャッシュ更新を接続し、結合テストを追加する（`crates/app/src/controller.rs`, `crates/app/src/controller/tests/git_tests.rs`）

**Checkpoint**: User Story 1 + 2 が機能・結合テスト合格

---

## Phase 5: User Story 3 - コンフリクトの簡易解決（現在を採用／取り込みを採用／両方を採用） (Priority: P1)

**Goal**: コンフリクトブロック内にカーソルがあるときに現在／取り込み／両方採用を単一 Undo 可能な編集として適用し、改行コードを維持してカーソルを先頭へ配置、ブロック外・読み取り専用タブでは安全に拒否通知すること

**Independent Test**: `AppHandler` 結合テストで、3 種解決（2-way・`diff3`・CRLF）・直後の `Ctrl+Z` 1 回復元・ブロック外 `I-409`・読み取り専用 `I-006`・`git.status = false` 時 `I-403` を確認する

- [X] T015 [US3] `AppHandler` に `Command::GitAcceptCurrent` / `GitAcceptIncoming` / `GitAcceptBoth` の処理（読み取り専用 `I-006`、範囲外 `I-409`、`resolve_conflict_edit` → `EditorState::apply_replace_range`、コンフリクトキャッシュ＆ガター追従更新、自動保存なし）を実装し、結合テストを追加する（`crates/app/src/controller.rs`, `crates/app/src/controller/tests/git_tests.rs`）

**Checkpoint**: User Story 1 + 2 + 3 が機能・結合テスト合格

---

## Phase 6: User Story 4 - 確認付きでファイルの変更を破棄する (Priority: P2)

**Goal**: HEAD に存在する追跡済み変更ファイルのみを対象に、`C-011` 確認ダイアログ（警告アイコン・既定＝キャンセル）経由で `Job::GitDiscard` を実行し、ディスクとタブ内容を競合バー誤発火なしで同期、差分タブを自動クローズし、Git 状態を最新化すること

**Independent Test**: `FakeGitRunner` 結合テストで、`C-011` 表示・キャンセル時無変更・承認時 HEAD 復元＆未保存解除＆競合バー非表示＆差分タブ自動クローズ＆`I-411`・失敗時 `E-403`・未追跡/新規/変更なし/競合中 `I-410` を確認する

- [X] T016 [US4] `GitFlow` に変更破棄状態機械（`plan_discard`, `confirm_discard`, `cancel_discard`, `is_discarding`, `on_discard_done`）と `GitProbe` 5 フィールド出力を実装する（`crates/app/src/git_flow.rs`）
- [X] T017 [US4] `AppHandler` に `Command::GitDiscardFile`、`dialog_done` の `GIT_DISCARD_CONFIRM_TAG`（22）/ `GIT_DISCARD_ERROR_TAG`（23）処理、`Notify::GitDiscard` による `Loaded` 反映・差分タブ自動クローズ・`I-411`・Git 状態再取得、および `WatchFlow` 外部変更通知の破棄中タブ抑止を実装し、結合テストを追加する（`crates/app/src/controller.rs`, `crates/app/src/controller/tests/git_tests.rs`）

**Checkpoint**: 全 User Story（US1〜US4）がユニット・結合テストで動作

---

## Phase 7: Polish & Cross-Cutting Concerns (設計書更新・CI 品質ゲート)

**Purpose**: 設計書同期と `cargo xtask ci` 全段合格を確認する

- [X] T018 [P] 設計書を単位 #22（GT-01 完成）に合わせて更新する（`docs/01_Project_Design/01_Requirements.md`, `docs/01_Project_Design/02_Business_Process.md`, `docs/01_Project_Design/04_Basic_Design.md`, `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`, `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`, `docs/test-records/AC-076_AC-105.md`）
- [X] T019 `cargo xtask ci`（fmt・clippy・全テスト・`no_exec`・scan・deny・サイズ検査）を実行し全 9 段合格を確認する

---

## Phase 8: Final Verification (E2E & Performance) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを `SendInput`・実 Git リポジトリ・プローブ・画面画素検証・プロセス計測で検証し、全受け入れシナリオと性能予算達成を証明する（Playwright 不使用）

- [X] T020 [US1] `crates/perf/src/e2e_git.rs` に US1 の E2E 検証（E375 差分タブ開閉と行色描画、E376 重複再利用・`Alt+F5` 移動・`Ctrl+W` 即閉じ、E377 未保存 `I-406`・変更なし/未追跡/非 Git/無効通知、E378 バイナリ `I-407`・ワークスペース切替クローズ）を追加する
- [X] T021 [US2] `crates/perf/src/e2e_git.rs` に US2 の E2E 検証（E379 2-way/`diff3` コンフリクト強調表示、E380 `Alt+F7`/`Shift+Alt+F7` 循環移動と 0 件 `I-408`）を追加する
- [X] T022 [US3] `crates/perf/src/e2e_git.rs` に US3 の E2E 検証（E381 現在を採用＋`Ctrl+Z` 復元、E382 取り込み／両方採用＋CRLF 維持＋`Ctrl+Z` 復元、E383 コンフリクト外 `I-409`・読み取り専用 `I-006`）を追加する
- [X] T023 [US4] `crates/perf/src/e2e_git.rs` に US4 の E2E 検証（E384 変更破棄確認ダイアログ `C-011` と `Esc` キャンセル、E385 破棄承認による HEAD 復元・未保存解除・競合バー非表示・差分タブ自動閉じ・残存プロセス 0、E386 非対象 `I-410`・テーマ切替・専用ウィンドウ非波及）を追加する
- [X] T024 Release ビルド（`cargo build --release -p ulide-app`）を作成し、`ulide-perf e2e --only git`（28 件）、全群 `ulide-perf e2e`、`ulide-perf gitperf --baseline target/ulide-perf/baseline-unit22-ulide.exe`（exe 増 ≤ 80 KiB 含む）、`ulide-perf run --kind auto --quick`、最終 `cargo xtask ci` を実行して全合格を確認し、結果を `specs/022-git-diff-conflict/e2e-report.md` と `specs/backlog.md` に記録する

---

## Dependencies & Execution Order

- **Phase 1 (Setup)** → **Phase 2 (Foundational)** → **Phase 3 (US1)** → **Phase 4 (US2)** → **Phase 5 (US3)** → **Phase 6 (US4)** → **Phase 7 (Polish)** → **Phase 8 (Final Verification)**
- Phase 2 の T002・T003・T004・T006 は互いに異なるファイルのため並列実行可能。T005 は T004 に依存、T007 は T006 の後または並列（ファイル非重複だがコマンド/メッセージの連動確認）、T008 は T002・T004 に依存。
- Phase 3 の T009（`editor_view.rs`）と T010（`git_flow.rs`）は並列実行可能。
- Phase 4 の T012（`editor_view.rs`）と T013（`git_flow.rs`）は並列実行可能。
- Phase 8 の E2E 実装（T020〜T023）はすべて `crates/perf/src/e2e_git.rs` のため 1 つずつまたは一貫したバッチで確実に実装し、T024 で全群・性能・CI を通して証明する。

## Implementation Strategy

- **MVP 優先**: Phase 1〜3 完了時点で US1（インライン差分ビュー）が単独動作・テスト可能。
- **インクリメンタル検証**: 各 Phase の Checkpoint ごとに `cargo test` で回帰がないことを確認しながら進め、最終 Phase 8 で実アプリ Release ビルドの E2E と性能予算（exe 増 ≤ 80 KiB・S2 PWS・CPU・入力遅延）を実測保証する。
