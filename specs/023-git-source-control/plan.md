# Implementation Plan: Git のソース管理パネルと基本操作（変更一覧・ステージング・コミット・ブランチ切替／作成）

**Branch**: `feature/023-git-source-control` | **Date**: 2026-12-17 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/023-git-source-control/spec.md`（単位 #23、GT-02 基礎）

## Summary

単位 #21・#22 で構築した安全な `git.exe` 実行基盤（`GitRunner` / `Win32GitRunner` / `Lane::Git` / `GitFlow`）と既存の UI 部品（`Shell` / `TextInput` / `QuickOpen` 型オーバーレイ / 仮想差分タブ / `C-011` 確認ダイアログ）を再利用し、ゼロ新規依存・起動/アイドル時コスト 0 で GT-02 基礎を実装する：
1. **ソース管理パネル（左サイドバー切替・遅延生成）**：`SidebarMode::Explorer` / `SourceControl` を導入（起動時は常に `Explorer`、`SourceControlView` は `Option` で初回表示時のみ生成）。既存の `git status --porcelain=v2 -z` 出力から「マージの変更」「ステージ済みの変更」「変更」の 3 セクション一覧（`RepoStatus.changes`）をゼロ追加プロセス起動で構築し、仮想化描画・キーボード操作・ステージ／作業差分タブ表示（`DiffScope::Staged` / `Unstaged`）・元ファイル表示を提供する。
2. **ステージング／アンステージングおよび変更破棄連携**：`GitOp::StageFile` / `StageAll` / `UnstageFile` / `UnstageAll`（初期コミット前 `rm --cached` 対応、サブフォルダ時ワークスペース範囲限定、`-c core.hooksPath=NUL` 強制）をパネル行操作・キーボード・コンテキストメニュー・［Git(G)］メニューから実行できるようにし、パネルからの変更破棄は単位 #22 と同一の安全確認（`C-011`）経路を共有する。
3. **コミット作成**：ソース管理パネル上部の軽量 1 行 `TextInput`（IME・クリップボード・選択対応）＋［コミット］ボタン／`Ctrl+Enter` から、事前検証（空・ステージ 0 件・コンフリクト中拒否）と `-c core.hooksPath=NUL -c core.editor=true -c commit.gpgsign=false` で安全に `GitOp::Commit` を実行し、失敗時は入力内容を保持したまま原因別エラーダイアログ（`E-404`）を表示する。
4. **ローカルブランチ切替／作成**：`Ctrl+Shift+B`・［Git(G)］メニュー・ステータスバー／パネルのブランチ名クリックで軽量オーバーレイ `BranchPicker`（開いたとき生成、閉じたら即解放）を開き、`GitOp::ListBranches`（`for-each-ref refs/heads`）の一覧絞り込み・非強制切替（`SwitchBranch`）・厳格命名検証付き新規作成（`CreateBranch`）を行う。

## Technical Context

**Language/Version**: Rust stable（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: 既存のみ（`windows`・`ropey`・`unicode-segmentation`・`unicode-width`・`vte`）。新規依存なし（憲章 II）

**Storage**: 新規設定ファイル項目なし（既存の `settings.toml` の `git.status` を継承）。利用者の明示操作時のみローカル Git インデックス・コミット・ブランチへ書き込み（外部通信 0）

**Testing**: `cargo xtask ci`（SC01〜10 / BR01〜12 / GP09〜14 / UI・App 結合）、`ulide-perf e2e --only git`（E359〜E398：40 件）、全 E2E、`ulide-perf gitperf`、`run --kind auto --quick`

**Target Platform**: Windows 11 x86_64

**Performance Goals**: コールド起動中央値 ≤ 100 ms（変更前 +10% 以内）、S2 Git リポジトリのアイドル PWS 増 ≤ 1 MB・アイドル CPU ≤ 0.1%（再描画 0）・入力遅延 p95 ≤ 16.7 ms（+10% 以内）、ステージ／コミット／ブランチ切替反映 ≤ 2 秒

**Constraints**: 単位 #22 完了時点の exe（`2,732,032 B`）から増加 ≤ 120 KiB（全体 ≤ 10 MB）、外部ネットワーク通信 0 件、IDE 終了 4 秒後に残存子プロセス 0 個、新規依存 0、定期ポーリング 0

**Scale/Scope**: 新規 UI モジュール 2 本（`source_control_view.rs`、`overlays/branch_picker.rs`）＋既存モジュール拡張、E2E 12 件追加（E387〜E398）、設計書同期

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目 | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 性能予算の枠と見積もり（原則 I） | PASS | 起動予算 +0 ms（起動時は `Explorer` のまま、`SourceControlView`・`BranchPicker` は `Option` で未生成）。メモリ予算：非使用時 0 B、S2 クリーン Git 時は `changes` 空（0 B）、`BranchPicker` は閉鎖時即解放（予備 13 MB の範囲内）。通常編集の入力遅延は編集経路未変更のため増分 ~0 ms。exe 増は見込み +55〜105 KiB（上限 ≤ 120 KiB、全体 ~2.83 MB ≪ 10 MB）。`gitperf` と `quick` で実測 |
| 2 | 依存と判定記録（原則 II） | PASS | 外部 crate 追加なし（既存の `windows` と利用者導入済み `git.exe` のみ使用：基本設計 §8.1 GT-01/GT-02） |
| 3 | 起動時・アイドル時に動くもの（原則 III） | PASS | 起動時・アイドル時に新たに動く処理・タイマーなし。`parse_status` 拡張は既存ジョブ内で完結し追加 `git.exe` 起動 0。ステージ／コミット／ブランチ操作は利用者の明示操作時のみ、パネル描画は表示行のみ仮想化（CON-004） |
| 4 | 依存方向と `unsafe`（原則 IV） | PASS | 変更一覧抽出・ブランチ一覧解析・ブランチ名／メッセージ検証・`DiffScope` は `core`（OS・GUI 非依存）。`GitOp` 拡張は `platform::git`、`unsafe` プロセス起動は既存の `platform-win32::git` に閉じ込め（新規 `unsafe` なし、stderr 合流も既存ハンドル配列そのまま） |
| 5 | 通信・書き込み先・常駐物（原則 V） | PASS | 外部通信 0 件（ローカル `refs/heads` のみ）。全書き込み系で `-c core.hooksPath=NUL`（コミット時はさらに `-c core.editor=true -c commit.gpgsign=false`）と厳格なパス／ブランチ名検証を強制。ブランチ切替は非強制で未保存ファイル保護を維持。Job Object＋タイムアウトで残存プロセス 0 |
| 6 | 設計書の ID（原則 VI） | PASS | GT-02、BREQ-010、FR-001・002・010・039・048・061・063・068、NFR-001〜005・009・012〜015・017・018・020、CON-004〜006、ASM-031（改訂）・ASM-059（改訂）、BRL-005・006・017、SCR-001、M-002・010・020・029・031・033・034・036 |

**設計書との差分（実装と同じ変更で更新）**：
- `docs/01_Project_Design/01_Requirements.md`：§7.3 の GT-02 と §7.3.3（単位 #23：ソース管理パネル・ステージング・コミット・ブランチ切替／作成）を追記。`ASM-031` に「利用者の明示操作による安全な `git.exe` でのステージング・コミット・ローカルブランチ切替／作成（フック・エディタ・署名無効）」を追記。`ASM-059` に `Ctrl+Shift+G`・`Ctrl+Shift+E`・`Ctrl+Shift+B` を追加。
- `docs/01_Project_Design/02_Business_Process.md`：`BRL-017` を `ASM-031` に合わせて更新。
- `docs/01_Project_Design/04_Basic_Design.md`：§8.1 の `GT-02`（基礎：単位 #23）を更新。
- `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`：§3.2.2（`E-404`〜`E-406`, `I-414`〜`I-422`）、§3.3（ステータスバー Git 表示クリック）、§3.6（`Ctrl+Shift+G`, `Ctrl+Shift+E`, `Ctrl+Shift+B`）、§3.7（［表示(V)］・［Git(G)］メニュー 21 項目）、§5（新規 8 コマンド）。
- `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`、`docs/test-records/AC-076_AC-105.md`。

**Post-design re-check（Phase 1 後）**：`research.md`・`data-model.md`・`contracts/`・`quickstart.md` を含めて 1〜6 を再確認し、すべて PASS。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/023-git-source-control/
├── spec.md
├── assumptions.md
├── plan.md                    # この文書
├── research.md                # R-01〜R-08
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── git-core.md            # SC01〜10, BR01〜12, tabs DiffScope
│   ├── git-platform.md        # GitOp 拡張, GP09〜14, stderr 合流, FakeGitRunner
│   ├── ui-app.md              # コマンド・キー・メニュー・SourceControlView・BranchPicker・App 連携
│   └── perf-cli.md            # GitProbe 拡張, E387〜E398, gitperf
├── checklists/requirements.md
└── tasks.md                   # /feature-tasks が生成
```

### Source Code (repository root)

```text
crates/core/src/git.rs                         # DiffScope・ChangeSection/Kind/Entry・parse_status 変更一覧・BranchItem・validate_branch_name・parse_branches・filter_branches・validate_commit_message
crates/core/src/tabs.rs                        # DiffTabData.scope・(source_path, scope) 再利用・close_diff_tabs_for
crates/platform/src/git.rs                     # GitOp 10 バリアント追加
crates/platform/src/fake.rs                    # FakeGitRunner の新 Op 対応
crates/platform/src/ui.rs                      # layout_owner 2 定数・GitProbe 拡張
crates/platform-win32/src/git.rs               # 新 GitOp コマンド構築・validate_op・stderr 合流・GP09〜14
crates/platform-win32/src/perf.rs              # GitProbe JSON 出力拡張
crates/ui/src/lib.rs                           # source_control_view 公開
crates/ui/src/command.rs                       # 新規 8 コマンド（Command::ALL 68 件）
crates/ui/src/keymap.rs                        # Ctrl+Shift+G/E/B、［表示(V)］［Git(G)］メニュー更新
crates/ui/src/messages.rs                      # E-404〜406、I-414〜422、tag 24〜26、パネル/オーバーレイ文言
crates/ui/src/shell.rs                         # SidebarMode・status_git_rect クリック判定
crates/ui/src/shell/tabbar.rs                  # PopupOwner::SourceControl
crates/ui/src/shell/menu.rs                    # ソース管理コンテキストメニュー・メニューテスト同期
crates/ui/src/source_control_view.rs           # 新規：ソース管理パネル UI（仮想化・IME・キーボード・マウス）
crates/ui/src/overlays.rs                      # branch_picker 公開
crates/ui/src/overlays/branch_picker.rs        # 新規：ブランチ切替／作成オーバーレイ UI
crates/app/src/workers.rs                      # 新 Git ジョブ・Notify・stderr エラー分類
crates/app/src/git_flow.rs                     # 書き込み排他・ステージ/コミット/ブランチ状態機械・DiffScope 対応
crates/app/src/controller.rs                   # サイドバー切替・パネル/オーバーレイ描画＆イベント配線・ステータスバークリック・結合テスト
crates/app/src/controller/tests/git_tests.rs   # 結合テスト追加
crates/perf/src/probe.rs                       # GitInfo 拡張
crates/perf/src/e2e_git.rs                     # E387〜E398 追加（全 40 件）
crates/perf/src/gitperf.rs                     # exe 上限・ベースライン設定確認
docs/                                          # 上記「設計書との差分」の更新
```

**Structure Decision**: 既存の Cargo workspace 構成とモジュール境界を維持し、新規 crate を追加せず UI の 2 部品（`source_control_view.rs`・`overlays/branch_picker.rs`）のみ新設する最小構成とする。

## 実装の順序と注意

1. **ベースライン確保（Phase 1）**：変更前の Release `ulide.exe`（単位 #22：`2,732,032 B`）を `target/ulide-perf/baseline-unit23-ulide.exe` に退避し、サイズ・性能基準を固定する。
2. **Core & Platform（Phase 2）**：`core::git`（`DiffScope`, `ChangeEntry`, `BranchItem`, 検証, SC01〜10, BR01〜12）・`core::tabs`（`DiffScope` 対応）・`platform::git` / `platform-win32::git`（新 `GitOp`, `validate_op`, stderr 合流, GP09〜14）・`ui` 共通（`layout_owner`, コマンド 8 件, キー, メニュー, メッセージ, `SidebarMode`, `PopupOwner::SourceControl`, `workers.rs`）。
3. **User Story 1（Phase 3：ソース管理パネル表示・切替・差分/ファイル表示）**：`SourceControlView` 実装、`Shell` サイドバー切替、`GitFlow` `DiffScope::Staged`/`Unstaged` 対応、`controller.rs` 配線・結合テスト。
4. **User Story 2（Phase 4：ステージング／アンステージング・変更破棄連携）**：行ボタン/`Space`/一括/コンテキストメニュー/［Git(G)］メニューのステージ・アンステージ（初期コミット前・サブフォルダ含む）、パネルからの `C-011` 変更破棄連携・結合テスト。
5. **User Story 3（Phase 5：コミット作成）**：コミットメッセージ入力・事前検証（空/ステージ 0 件/コンフリクト中）・`Job::GitCommit`・完了時クリア＆同期・失敗時入力保持＆`E-404` 表示・結合テスト。
6. **User Story 4（Phase 6：ローカルブランチ切替／作成）**：`BranchPicker` オーバーレイ、`Shell` ステータスバー Git 表示クリック、`Job::GitListBranches` / `GitSwitchBranch` / `GitCreateBranch`・成功時差分タブ自動クローズ＆同期・失敗時 `E-405`・結合テスト。
7. **Polish（Phase 7）**：`GitProbe` 拡張・設計書更新・`cargo xtask ci` 全段合格。
8. **Final Verification（Phase 8）**：`e2e_git.rs`（E387〜E398）・Release ビルド・`e2e --only git`・全 E2E・`gitperf`・`run --kind auto --quick`・`soak`・`termperf`・`e2e-report.md` と `specs/backlog.md` 記録・`quality-gate`・commit & push。
