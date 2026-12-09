# Tasks: Git の状態表示（ブランチ・ツリー・ガター差分）

**Input**: Design documents from `specs/021-git-status-indicators/`

**Prerequisites**: `plan.md`, `spec.md`, `research.md`, `data-model.md`, `contracts/`

**Organization**: Tasks are grouped by user story (US1〜US4) so each increment is independently testable.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies)
- **[Story]**: Which user story this task belongs to (`[US1]`, `[US2]`, `[US3]`, `[US4]`)
- Exact file paths are included in every task

---

## Phase 1: Setup (ベースライン確保と設定基盤)

**Purpose**: 変更前サイズ基準の記録と、`git.status` 設定項目の受け皿を用意する

- [X] T001 変更前の Release ビルド `target/release/ulide.exe` のバイト数を記録し、サイズ比較基準を確保する（`target/release/ulide.exe`：2,543,104 B、`target/ulide-perf/baseline-unit21-ulide.exe` に退避済み）
- [X] T002 [P] `Value::Bool(bool)` を自前 TOML 読み取り器へ追加し、単体テストを更新する（`crates/core/src/settings/toml.rs`）
- [X] T003 `Settings.git_status`（TOML キー `git.status`、既定 `true`、不正値 `W002`、`write_toml` 出力）と単体テスト SG01〜SG05 を実装する（`crates/core/src/settings.rs`, `crates/core/src/settings/tests.rs`）

---

## Phase 2: Foundational (コア・プラットフォーム・共通UI・ワーカー基盤)

**Purpose**: 全ユーザーストーリーが依存するコアロジック・安全な Git 実行基盤・テーマ・コマンド・ワーカーレーンを整備する

**⚠️ CRITICAL**: ユーザーストーリー実装前に完了すること

- [X] T004 [P] `ulide-core::git` を新規作成し、`RepoOperation`, `BranchInfo`, `FileStatus`, `DirStatus`, `RepoStatus`, `HunkKind`, `DiffHunk`、`parse_status`、`parse_diff_hunks`、`jump_target`、`shift_hunks`、`is_git_trigger_path`、`format_status_bar` と全テーブル駆動テスト（GS01〜16, GD01〜10, GT01〜06）を実装・公開する（`crates/core/src/git.rs`, `crates/core/src/lib.rs`）
- [X] T005 [P] `ulide-platform::git`（`GitOp`, `GitOutput`, `GitError`, `GitRunner`）と `FakeGitRunner`、`GitProbe` を実装・公開する（`crates/platform/src/git.rs`, `crates/platform/src/lib.rs`, `crates/platform/src/fake.rs`, `crates/platform/src/ui.rs`）
- [X] T006 [P] `Win32GitRunner`（カレントディレクトリ非参照の PATH 探索、安全固定引数、`GIT_TERMINAL_PROMPT=0` / `GIT_OPTIONAL_LOCKS=0`、非表示起動、パイプ読み取り、Job Object 割り当て、タイムアウト・キャンセル・出力上限）とテスト GP01〜GP04 を実装・公開する（`crates/platform-win32/src/git.rs`, `crates/platform-win32/src/lib.rs`）
- [X] T007 [P] セキュリティ静的検査へ新規ファイル一覧と `platform-win32/src/git.rs` の例外登録を追加する（`crates/app/tests/no_exec.rs`, `xtask/scan-rules.toml`）
- [X] T008 [P] Git 配色 5 トークン（`git_added`, `git_modified`, `git_gutter_modified`, `git_deleted`, `git_ignored`）と通知文言（`I-401`〜`I-404`）・メニュー文言を追加する（`crates/ui/src/theme.rs`, `crates/ui/src/messages.rs`）
- [X] T009 `Command::GitRefresh` / `GitNextChange` / `GitPrevChange`、`vk::F5`、`Alt+F5` / `Shift+Alt+F5`、6 つ目のメニュー［Git(G)］（専用ウィンドウ非影響）と単体テストを追加する（`crates/ui/src/command.rs`, `crates/ui/src/keymap.rs`）
- [X] T010 `Workers` に遅延起動レーン `Lane::Git`、`Job::GitStatus` / `Job::GitDiff`、`Notify::GitStatus` / `Notify::GitDiff` を追加し、`GitRunner` を注入・終了時キャンセルできるよう配線する（`crates/app/src/workers.rs`）

**Checkpoint**: コア・安全な `git.exe` 実行・ワーカーレーン・コマンド・テーマの基盤が完成

---

## Phase 3: User Story 1 - ステータスバーでブランチと変更概要を把握する (Priority: P1) 🎯 MVP

**Goal**: Git 管理下のワークスペースを開いたときに、ステータスバーにブランチ名・変更件数・先行/遅れ・進行中状態が表示され、非 Git・起動時・無効時は表示も実行も起きないこと

**Independent Test**: `FakeGitRunner` を用いた結合テストで、起動時 `runner_calls == 0`、ワークスペースを開いた後のステータスバー文字列表示、非 Git・無効時の非表示を確認する

- [X] T011 [US1] `Shell` に `StatusGit` と `set_status_git`、6 メニュー対応（`menu_ranges: [(f32, f32); 6]`）、通知優先・狭幅省略つきのステータスバー左端 Git 描画および単体テストを実装する（`crates/ui/src/shell.rs`, `crates/ui/src/shell/menu.rs`）
- [X] T012 [US1] `GitFlow` 状態機械（世代管理、キャンセル、リポジトリ検出結果の保持、重複排除、ステータスバー向け `StatusGit` 生成）を新規実装する（`crates/app/src/git_flow.rs`, `crates/app/src/main.rs`）
- [X] T013 [US1] `AppState` / `AppHandler` へ `GitFlow`・`GitRunner` を接続し、起動時未実行・ワークスペース展開時の `GitStatus` 要求・結果反映・ワークスペース切替時のクリア・設定 `git.status = false` 無効化・結合テストを実装する（`crates/app/src/controller.rs`, `crates/app/src/workspace_flow.rs`, `crates/app/src/main.rs`）

**Checkpoint**: User Story 1 が単独で機能・テスト可能

---

## Phase 4: User Story 2 - ファイルツリーで変更・無視された項目を見分ける (Priority: P1)

**Goal**: ファイルツリーの各ファイル行に `C`/`M`/`A`/`R`/`U` バッジと色分け、親フォルダに `●`/`C` 伝播表示、無視項目に控えめ色が表示されること

**Independent Test**: 変更・追加・未追跡・競合・無視を含む `RepoStatus` を `TreeView::paint_with` に渡した描画テストおよび結合テストで、各行の色・バッジ・省略幅を確認する

- [X] T014 [US2] `TreeView::paint_with` に `Option<&RepoStatus>` を受け取り、ファイル状態色・右端バッジ、祖先フォルダ伝播（`●`/`C`）、無視色（`git_ignored`）と幅調整・単体テストを実装する（`crates/ui/src/tree_view.rs`）
- [X] T015 [US2] `AppHandler` のツリー描画と無効化へ `GitFlow` の `RepoStatus` を接続し、状態更新・ワークスペース切替時にツリーが再描画されることを結合テストで確認する（`crates/app/src/controller.rs`）

**Checkpoint**: User Story 1 + 2 が機能

---

## Phase 5: User Story 3 - エディタのガターで行単位の差分を見て変更箇所へ移動する (Priority: P1)

**Goal**: 追跡済み変更ファイルのガターに既存幅のまま追加・変更・削除の目印を描画し、`Alt+F5` / `Shift+Alt+F5` とメニューで変更箇所間を往復・循環移動できること

**Independent Test**: `EditorView` の描画テストでガター幅不変・3 種ハンク描画を確認し、結合テストで変更ファイル表示時の差分取得・クリーン／未追跡スキップ・行編集追従・`Alt+F5`/`Shift+Alt+F5` 移動・0 件時 `I-402` 通知を確認する

- [X] T016 [US3] `EditorView` に `DiffHunk` 列の表示（既存ガター幅不変、追加／変更縦帯、削除境界印、表示行のみ描画）と単体テストを実装する（`crates/ui/src/editor_view.rs`）
- [X] T017 [US3] `GitFlow` にタブ別ハンクキャッシュ・世代チェック・`needs_diff` 判定・`shift_hunks` 呼び出しを追加する（`crates/app/src/git_flow.rs`）
- [X] T018 [US3] `AppHandler` にアクティブタブの `GitDiff` 要求（タブ切替・ファイル読込完了・状態更新時）、未保存編集の行増減追従、`GitNextChange` / `GitPrevChange` のカーソル移動・スクロール・0 件時 `I-402` 通知と結合テストを実装する（`crates/app/src/controller.rs`, `crates/app/src/file_flow.rs`）

**Checkpoint**: User Story 1 + 2 + 3 が機能

---

## Phase 6: User Story 4 - 変更に自動追従し、いつでも手動更新できる (Priority: P2)

**Goal**: ファイル保存・ツリー操作・外部変更・`.git` 主要状態ファイル変化を 200 ms ワンショットデバウンスで自動反映し、メニュー「状態の更新」からいつでも手動更新でき、IDE 終了時に残存プロセス 0 を保証すること

**Independent Test**: 結合テストで保存時・ツリー操作時・`.git/HEAD` や外部 `git_dir` 変更通知時の自動更新、多重起動防止、手動更新時の `I-401`/`I-403`/`I-404`、終了時キャンセルを確認する

- [X] T019 [US4] `WatchFlow` と `external_flow` を拡張し、`git_status` 有効時のみ `.git` 主要状態パスを監視フィルタで通過させ、サブフォルダワークスペース用の外部 `git_dir` 補助監視を登録・解除できるようにする（ツリー・名前索引には `.git` を混入させない）（`crates/app/src/watch_flow.rs`, `crates/app/src/external_flow.rs`）
- [X] T020 [US4] `controller.rs` へ `TIMER_GIT_REFRESH`（200 ms ワンショットデバウンス）、保存・ツリー操作・監視通知からの更新予約、手動 `Command::GitRefresh`（未導入 `I-401`・無効 `I-403`・非 Git `I-404`）、専用ウィンドウ非波及、終了時キャンセルと結合テストを実装する（`crates/app/src/controller.rs`, `crates/app/src/exit_flow.rs`, `crates/app/src/tree_ops.rs`）

**Checkpoint**: 全 User Story（US1〜US4）がユニット・結合テストで動作

---

## Phase 7: Polish & Cross-Cutting Concerns (プローブ・設定保持・設計書更新・CI)

**Purpose**: E2E プローブ、設定ダイアログ保存時の `git_status` 維持、設計書同期、CI 品質ゲート通過

- [X] T021 [P] テスト用プローブ `GitProbe` の生成（`controller.rs`）と JSON シリアライズ（`crates/platform-win32/src/perf.rs`）を実装する
- [X] T022 [P] 設定ダイアログ保存時に既存の `settings.git_status` を保持して書き出す処理とテストを確認・追加する（`crates/app/src/settings_flow.rs`）
- [X] T023 [P] 設計書を本仕様に合わせて更新する（`docs/01_Project_Design/01_Requirements.md`, `docs/01_Project_Design/02_Business_Process.md`, `docs/01_Project_Design/04_Basic_Design.md`, `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`, `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`, `docs/02_Detailed_Design/06_Data_Design/TBL-001_設定ファイル.md`, `docs/test-records/AC-076_AC-105.md`）
- [X] T024 `cargo xtask ci`（fmt・clippy・全テスト・`no_exec`・scan・deny・サイズ検査）を実行し全段合格を確認する

---

## Phase 8: Final Verification (E2E & Performance) — ALWAYS INCLUDED

**Purpose**: Release ビルドの実アプリを `SendInput`・実 Git リポジトリ・プローブ・プロセス計測で検証し、全受け入れシナリオと性能予算の達成を証明する（Playwright 不使用）

- [ ] T025 [US1] `crates/perf/src/e2e_git.rs` に US1 の E2E 検証（E359 起動時未実行、E360 非 Git フォルダ、E361 通常リポジトリ、E368 Detached HEAD・Ahead/Behind、E371 初期コミット前、E372 設定無効化）を実装する
- [ ] T026 [US2] `crates/perf/src/e2e_git.rs` に US2 の E2E 検証（E362 変更・追加・未追跡・無視・親フォルダ伝播、E369 マージ中と競合 `C`、E373 ワークスペース切替・テーマ切替・専用ウィンドウ非波及）を実装する
- [ ] T027 [US3] `crates/perf/src/e2e_git.rs` に US3 の E2E 検証（E363 追加・変更・削除ガター差分とクリーン／未追跡除外、E364 `Alt+F5`/`Shift+Alt+F5` 移動・循環、E365 変更なし時の `I-402`）を実装する
- [ ] T028 [US4] `crates/perf/src/e2e_git.rs` に US4 の E2E 検証（E366 未保存編集追従と保存時自動更新、E367 外部 `git` 操作自動追従、E370 サブフォルダワークスペース、E374 終了後残存プロセス 0）を実装し、`crates/perf/src/main.rs` に `--only git` を登録する
- [X] T029 [P] `crates/perf/src/gitperf.rs`（GP1〜GP6：S2 相当 Git リポジトリのアイドル PWS 増・アイドル CPU・入力遅延 p95・更新遅延・exe サイズ増）を実装し、`crates/perf/src/main.rs` へ登録する
- [ ] T030 Release ビルド（`cargo build --release -p ulide-app`）を作成し、`ulide-perf e2e --only git`、全群 `ulide-perf e2e`、`ulide-perf gitperf`、`ulide-perf run --kind auto --quick`、最終 `cargo xtask ci` を実行して全合格を確認し、結果を `specs/021-git-status-indicators/e2e-report.md` と `specs/backlog.md` に記録する

---

## Dependencies & Execution Order

- **Phase 1 (Setup)** → **Phase 2 (Foundational)** → **Phase 3 (US1)** → **Phase 4 (US2)** / **Phase 5 (US3)** → **Phase 6 (US4)** → **Phase 7 (Polish)** → **Phase 8 (Final Verification)**
- Phase 2 の T004・T005・T006・T007・T008 は互いに異なるファイルのため並列実行可能。
- Phase 7 の T021・T022・T023 は並列実行可能。
- Phase 3（US1）完了時点で、最小 MVP（ステータスバーでの Git 状態表示）が単独で検証可能。
