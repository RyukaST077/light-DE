# Implementation Plan: Git の差分ビューとコンフリクト補助（インライン差分・コンフリクト強調／簡易解決・変更破棄）

**Branch**: `feature/022-git-diff-conflict` | **Date**: 2026-12-17 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/022-git-diff-conflict/spec.md`（単位 #22、GT-01 完成）

## Summary

単位 #21 で構築した安全な `git.exe` 実行基盤（`GitRunner` / `Win32GitRunner` / `Lane::Git` / `GitFlow`）と既存のエディタ・タブ・TaskDialog 基盤を再利用し、以下 3 つの機能をゼロ新規依存・起動/アイドル時コスト 0 で実装して GT-01 を完成させる：
1. **インライン差分ビュー（Unified Diff タブ）**：`GitOp::DiffUnifiedHead` で取得した `git diff --unified=3 HEAD` を既存の読み取り専用仮想タブ（`Tab.diff_view`）として表示し、追加・削除・ハンク見出し・ヘッダ行をテーマ色で強調、`Alt+F5` / `Shift+Alt+F5` でハンク間を循環移動できるようにする。
2. **マージコンフリクト強調・移動・簡易解決**：外部プロセスを使わない `core::git` の純粋線形走査（通常編集時は O(1) 早期スキップ）で 2-way / `diff3` コンフリクトを検出し、表示行のみ背景強調・`Alt+F7` / `Shift+Alt+F7` 移動・現在／取り込み／両方採用（改行コード維持・単一 Undo 復元可能）を提供する。
3. **確認付きのファイル変更破棄**：HEAD に存在する追跡済み変更ファイルのみを対象に、警告アイコン＋既定ボタン＝キャンセルの確認ダイアログ（`C-011`）を経て `Lane::Git` で `GitOp::DiscardFile`（`git checkout HEAD -- <repo_rel>`）＋再読み込みを一貫実行し、外部変更競合バー誤発火を抑止しながらタブ・差分タブ・Git 状態を同期する。

## Technical Context

**Language/Version**: Rust stable（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: 既存のみ（`windows`・`ropey`・`unicode-segmentation`・`unicode-width`・`vte`）。新規依存なし（憲章 II）

**Storage**: 新規設定ファイル項目なし（既存の `settings.toml` の `git.status` を継承）。変更破棄時のみ、利用者の確認承認後に対象リポジトリファイルを HEAD へ復元

**Testing**: `cargo xtask ci`（UD01〜08 / CF01〜14 / GP06〜08 / UI・App 結合）、`ulide-perf e2e --only git`（E359〜E386：28 件）、全 E2E、`ulide-perf gitperf`、`run --kind auto --quick`

**Target Platform**: Windows 11 x86_64

**Performance Goals**: コールド起動中央値 ≤ 100 ms（変更前 +10% 以内）、S2 Git リポジトリのアイドル PWS 増 ≤ 1 MB・アイドル CPU ≤ 0.1%（再描画 0）・入力遅延 p95 ≤ 16.7 ms（+10% 以内）、差分表示・変更破棄反映 ≤ 2 秒

**Constraints**: 単位 #21 完了時点の exe から増加 ≤ 80 KiB（全体 ≤ 10 MB）、外部ネットワーク通信 0 件、IDE 終了 4 秒後に残存子プロセス 0 個、新規依存 0、定期ポーリング 0

**Scale/Scope**: 新規ファイル作成なし（既存モジュールの拡張が中心）、E2E 12 件追加（E375〜E386）、設計書同期

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目 | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 性能予算の枠と見積もり（原則 I） | PASS | 起動予算 0 ms（起動時コード未変更）。メモリ予算：通常編集時は空キャッシュ（0 B）、差分タブは閉じた時点で即解放（予備 13 MB の範囲内）。通常編集の入力遅延は O(1) 早期スキップで増分 ~0 ms。exe 増は見込み +25〜55 KiB（上限 ≤ 80 KiB、全体 ~2.7 MB ≪ 10 MB）。`gitperf` と `quick` で実測 |
| 2 | 依存と判定記録（原則 II） | PASS | 外部 crate 追加なし（既存の `windows` と利用者導入済み `git.exe` のみ使用：基本設計 §8.1 GT-01） |
| 3 | 起動時・アイドル時に動くもの（原則 III） | PASS | 起動時・アイドル時に新たに動く処理・タイマーなし。差分取得・変更破棄は利用者の明示操作時のみ、コンフリクト強調は表示行のみ描画（CON-004） |
| 4 | 依存方向と `unsafe`（原則 IV） | PASS | 差分パース・コンフリクト解析・移動・解決計算・仮想タブ管理はすべて `core`（OS・GUI 非依存）。`GitOp` 拡張は `platform::git`、`unsafe` プロセス起動は既存の `platform-win32::git` に閉じ込め（新規 `unsafe` 不要） |
| 5 | 通信・書き込み先・常駐物（原則 V） | PASS | 外部通信 0 件。変更破棄は利用者が確認ダイアログ（既定＝キャンセル）で明示承認した追跡済みファイルのみを HEAD へ復元し、未追跡・新規追加・競合中は拒否。コンフリクト解決は単一 Undo 可能な非自動保存編集。Job Object＋タイムアウトで残存プロセス 0 |
| 6 | 設計書の ID（原則 VI） | PASS | GT-01、BREQ-009、FR-001・025・048・061・063・068、NFR-001〜005・009・012〜015・017・018・020、CON-004〜006、ASM-031（改訂）・ASM-059（改訂）、BRL-002・005・006・017、SCR-001、M-002・010・020・029・030・034・036 |

**設計書との差分（実装と同じ変更で更新）**：
- `docs/01_Project_Design/01_Requirements.md`：§7.3.2 に単位 #22（差分ビュー・コンフリクト補助・変更破棄：GT-01 完成）を追記。`ASM-031` に「利用者がメニュー操作と確認ダイアログで明示的に承認した場合の安全な `git.exe` によるファイル変更破棄」を追記。`ASM-059` に `Ctrl+Shift+D`・`Alt+F7`・`Shift+Alt+F7` を追加。
- `docs/01_Project_Design/02_Business_Process.md`：`BRL-017` を `ASM-031` に合わせて更新。
- `docs/01_Project_Design/04_Basic_Design.md`：§8.1 の `GT-01` を単位 #22 完成版へ更新。
- `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`：§3.2.2（`C-011`, `E-403`, `I-405`〜`I-413`）、§3.6（`Ctrl+Shift+D`, `Alt+F7`, `Shift+Alt+F7`）、§3.7（［Git(G)］メニュー 13 項目）、§3.8（インライン差分タブ・コンフリクト強調）、§3.10（配色 7 トークン追加）、§5（新規 7 コマンド）。
- `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`、`docs/test-records/AC-076_AC-105.md`。

**Post-design re-check（Phase 1 後）**：`research.md`・`data-model.md`・`contracts/`・`quickstart.md` を含めて 1〜6 を再確認し、すべて PASS。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/022-git-diff-conflict/
├── spec.md
├── assumptions.md
├── plan.md                    # この文書
├── research.md                # R-01〜R-08
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── git-core.md            # UD01〜08, CF01〜14, tabs diff
│   ├── git-platform.md        # GitOp 拡張, GP06〜08, FakeGitRunner
│   ├── ui-app.md              # コマンド・キー・メニュー・配色・メッセージ・App 連携
│   └── perf-cli.md            # GitProbe 拡張, E375〜E386, gitperf
├── checklists/requirements.md
└── tasks.md                   # /feature-tasks が生成
```

### Source Code (repository root)

```text
crates/core/src/git.rs                    # UnifiedDiff・parse_unified_diff・ConflictBlock・scan_conflicts・resolve_conflict_edit・jump_line_list
crates/core/src/editor.rs                 # apply_replace_range（単一 Undo・カーソル移動・選択解除）
crates/core/src/tabs.rs                   # DiffTabData・Tab::diff_view・仮想差分タブ開閉/重複再利用
crates/platform/src/git.rs                # GitOp::DiffUnifiedHead / DiscardFile
crates/platform/src/fake.rs               # FakeGitRunner の新 Op 対応
crates/platform/src/ui.rs                 # GitProbe に 5 フィールド追加
crates/platform-win32/src/git.rs          # DiffUnifiedHead / DiscardFile・validate_repo_rel・GP06〜08
crates/platform-win32/src/perf.rs         # GitProbe JSON 出力拡張
crates/ui/src/theme.rs                    # 差分・コンフリクト配色 7 トークン
crates/ui/src/command.rs                  # 新規 7 コマンド・CommandContext.active_is_diff
crates/ui/src/keymap.rs                   # Ctrl+Shift+D / Alt+F7 / Shift+Alt+F7、［Git(G)］メニュー 13 項目
crates/ui/src/messages.rs                 # C-011, E-403, I-405〜I-413, tag 22/23, BTN_GIT_DISCARD
crates/ui/src/editor_view.rs              # 差分行背景/色・コンフリクト領域背景描画（表示行のみ）
crates/ui/src/shell/menu.rs               # メニュー単体テスト同期
crates/app/src/workers.rs                 # Job::GitDiffUnified / GitDiscard・Notify 拡張
crates/app/src/git_flow.rs                # 差分取得・コンフリクトキャッシュ（O(1)スキップ）・変更破棄状態機械
crates/app/src/controller.rs              # コマンド接続・確認ダイアログ応答・破棄再読込・WatchFlow 抑止・描画配線
crates/app/src/file_flow.rs               # 仮想差分タブの保存ガード確認
crates/app/src/controller/tests/git_tests.rs # 結合テスト追加
crates/perf/src/e2e_git.rs                # E375〜E386 追加（全 28 件）
crates/perf/src/gitperf.rs                # 単位 #22 ベースライン・exe 上限検証対応（必要に応じて）
docs/                                     # 上記「設計書との差分」の更新
```

**Structure Decision**: 既存の Cargo workspace 構成とモジュール境界を維持し、新規 crate・新規製品ファイルを追加せず最小限のコード増分で実装する。

## 実装の順序と注意

1. **ベースライン確保（Phase 1）**：変更前の Release `ulide.exe` をビルドして `target/ulide-perf/baseline-unit22-ulide.exe` に退避し、正確なサイズ基準を控える。
2. **Core & Platform（Phase 2）**：`core::git`（UD01〜08, CF01〜14）・`core::editor`（単一 Undo 置換）・`core::tabs`（仮想差分タブ）・`platform::git` / `platform-win32::git`（`DiffUnifiedHead`, `DiscardFile`, パス検証, GP06〜08）・`ui` 共通（テーマ 7 トークン・コマンド 7 件・キー・メニュー・メッセージ・`workers.rs`）。
3. **User Story 1（Phase 3：インライン差分ビュー）**：`EditorView` 差分描画、`GitFlow` 差分取得要求・仮想タブ管理、`controller.rs` 接続・`Alt+F5` 差分ハンク移動・ワークスペース切替時クローズ・結合テスト。
4. **User Story 2（Phase 4：コンフリクト強調と移動）**：`GitFlow` コンフリクトキャッシュ（通常編集 O(1) スキップ）、`EditorView` コンフリクト背景描画、`Alt+F7` / `Shift+Alt+F7` 移動・結合テスト。
5. **User Story 3（Phase 5：コンフリクト簡易解決）**：`controller.rs` の 3 種解決実行・単一 Undo 復元・読み取り専用／範囲外ガード・結合テスト。
6. **User Story 4（Phase 6：確認付き変更破棄）**：`C-011` 確認ダイアログ・`Job::GitDiscard`・`WatchFlow` 競合抑止・再読み込み・差分タブ自動クローズ・エラー処理・結合テスト。
7. **Polish（Phase 7）**：`GitProbe` 拡張・設計書更新・`cargo xtask ci` 全段合格。
8. **Final Verification（Phase 8）**：`e2e_git.rs`（E375〜E386）・Release ビルド・`e2e --only git`・全 E2E・`gitperf`・`run --kind auto --quick`・`e2e-report.md` と `specs/backlog.md` 記録。
