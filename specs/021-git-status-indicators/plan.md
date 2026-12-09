# Implementation Plan: Git の状態表示（ブランチ・ツリー・ガター差分）

**Branch**: `021-git-status-indicators` | **Date**: 2026-12-09 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/021-git-status-indicators/spec.md`（単位 #21、GT-01 基礎）

## Summary

利用者が別途導入した `git.exe` を、安全な固定オプション（`--no-optional-locks`, `-c core.fsmonitor=false`, `-c diff.external=` 等）＋ Job Object 管理のもと、専用の遅延起動ワーカーレーン（`Lane::Git`）から必要時のみ起動し、ステータスバーのブランチ・変更件数・先行/遅れ表示、ファイルツリーの状態バッジ・親伝播・無視色、エディタガターの行差分インジケータと変更箇所移動（`Alt+F5` / `Shift+Alt+F5`）を実現する。起動時・非 Git フォルダ・設定無効時（`git.status = false`）は一切 `git` を起動せず、保存時・`.git` 主要ファイル変更時・手動更新時にイベント駆動で最新化する。

## Technical Context

**Language/Version**: Rust stable（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: 既存のみ（`windows`・`ropey`・`unicode-segmentation`・`unicode-width`・`vte`）。新規依存なし（憲章 II）

**Storage**: 既存の `settings.toml` に `git.status`（bool、既定 `true`）を追加。リポジトリへの書き込みなし

**Testing**: `cargo xtask ci`（GS01〜16 / GD01〜10 / GT01〜06 / SG01〜05 / GP01〜05 / UI・App 結合）、`ulide-perf e2e --only git`（E359〜E374）、全 E2E、`ulide-perf gitperf`、`run --kind auto --quick`

**Target Platform**: Windows 11 x86_64

**Performance Goals**: コールド起動中央値 ≤ 100 ms（変更前 +10% 以内）、Git リポジトリ（100 ファイル）でのアイドル PWS 増 ≤ 1 MB・アイドル CPU ≤ 0.1%・入力遅延 p95 ≤ 16.7 ms、保存／外部変更から 2 秒以内に自動更新

**Constraints**: 実行ファイル増 ≤ 100 KiB（全体 ≤ 10 MB。PO 判断 2026-12-09 で 80 → 100 KiB に改訂）、外部ネットワーク通信 0 件、IDE 終了 4 秒後に残存プロセス 0 個、新規依存 0、定期ポーリング 0

**Scale/Scope**: 新規製品ファイル 4 つ（`core/src/git.rs`, `platform/src/git.rs`, `platform-win32/src/git.rs`, `app/src/git_flow.rs`）、既存 UI/App/Perf/Docs の拡張、E2E 16 件、性能測定 6 項目

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目 | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 性能予算の枠と見積もり（原則 I） | PASS | 起動予算 0 ms（起動時未実行）。メモリ予算：非 Git は 0 MB、Git リポジトリ（S2 相当）は予備 13 MB のうち +0.1〜0.3 MB 見込み（上限 ≤ 1 MB）。exe 増は当初 +35〜65 KiB 見込み（上限 ≤ 80 KiB）だったが、実測 +124.5 KiB → コード削減後 +98.5 KiB のため、PO 判断（2026-12-09）で上限を ≤ 100 KiB に改訂。`gitperf` と `quick` で実測 |
| 2 | 依存と判定記録（原則 II） | PASS | 外部 crate の追加なし（OS の Win32 API と利用者導入済み `git.exe` のみ使用：基本設計 §8.1 GT-01） |
| 3 | 起動時・アイドル時に動くもの（原則 III） | PASS | 起動時は `git` 検出・スレッド作成を行わない。更新はイベント駆動＋200 ms ワンショットデバウンスのみでアイドル時タイマー 0・CPU 0%。打鍵経路で `git` を実行しない |
| 4 | 依存方向と `unsafe`（原則 IV） | PASS | パース・集約・ハンク移動・監視パス判定はすべて `core::git`（OS・GUI 非依存）。`GitRunner` trait は `platform::git`、`unsafe`（`CreateProcessW`・パイプ・Job）は `platform-win32::git` のみ |
| 5 | 通信・書き込み先・常駐物（原則 V） | PASS | ローカル読み取り専用コマンドのみ（通信 0 件）。`--no-optional-locks` でリポジトリ書き込みも抑止。Job Object（`KILL_ON_JOB_CLOSE`）＋タイムアウトで残存プロセス 0 |
| 6 | 設計書の ID（原則 VI） | PASS | GT-01、BREQ-009、FR-001・010・012・025・048・061・063・068、NFR-001〜005・009・012〜015・017・018・020、CON-004〜006、ASM-031（改訂）・042・059・064、BRL-011・016・017、SCR-001、M-011・012・029〜031・034 |

**設計書との差分（実装と同じ変更で更新。PO 2026-12-09 承認の方針による）**：
- `docs/01_Project_Design/01_Requirements.md`：§7.3.2 に GT-01 基礎（単位 #21）の規則を追加。`ASM-031` に「ワークスペースを開いた後に、安全な読み取り専用オプションを固定して PATH 上の `git.exe` を起動し状態を取得する場合（設定 `git.status` で無効化可）」を追記（ファイルを開く操作の非実行保証 FR-068 は維持）。`ASM-059` に `Alt+F5` / `Shift+Alt+F5` を追加。
- `docs/01_Project_Design/02_Business_Process.md`：`BRL-017` を `ASM-031` に合わせて更新。
- `docs/01_Project_Design/04_Basic_Design.md`：§8.1 の `GT-01` を更新。
- `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`：§3.2.2（`I-401〜404`）、§3.3（ステータスバー左端 Git 表示）、§3.6（`Alt+F5` / `Shift+Alt+F5`）、§3.7（［Git(G)］メニュー）、§3.8（ガター差分表示）、§3.10（Git 配色 5 トークン）、§5（`git.refresh` / `git.next_change` / `git.prev_change`）。
- `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`、`docs/02_Detailed_Design/06_Data_Design/TBL-001_設定ファイル.md`（`git.status`）、`docs/test-records/AC-076_AC-105.md`。

**Post-design re-check（Phase 1 後）**：`research.md`・`data-model.md`・`contracts/`・`quickstart.md` を含めて 1〜6 を再確認し、すべて PASS。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/021-git-status-indicators/
├── spec.md
├── plan.md                    # この文書
├── research.md                # R-01〜R-09
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── git-core.md            # GS01〜16, GD01〜10, GT01〜06, SG01〜05
│   ├── git-platform.md        # GitRunner trait, GP01〜05, FakeGitRunner
│   ├── ui-app.md              # メニュー・キー・描画・App連携
│   └── perf-cli.md            # GitProbe, E359〜E374, GP1〜GP6
├── checklists/requirements.md
└── tasks.md                   # /feature-tasks が生成
```

### Source Code (repository root)

```text
crates/core/src/git.rs                    # 新規：porcelain=v2・diff・監視パス・ハンク移動/追従
crates/core/src/lib.rs                    # pub mod git;
crates/core/src/settings/toml.rs          # Value::Bool 追加
crates/core/src/settings.rs               # Settings.git_status ("git.status")
crates/platform/src/git.rs                # 新規：GitRunner trait・GitOp・GitOutput・GitError
crates/platform/src/lib.rs・fake.rs・ui.rs # git 公開、FakeGitRunner、GitProbe
crates/platform-win32/src/git.rs          # 新規：Win32GitRunner（安全PATH探索・パイプ・Job・タイムアウト）
crates/platform-win32/src/lib.rs・perf.rs # Win32GitRunner 公開、GitProbe JSON 出力
crates/ui/src/theme.rs                    # Git 配色 5 トークン
crates/ui/src/command.rs・keymap.rs・messages.rs # GitRefresh/Next/Prev、Alt+F5、［Git(G)］、I-401〜404
crates/ui/src/shell.rs・shell/menu.rs     # StatusGit 描画、6 メニュー対応
crates/ui/src/tree_view.rs                # ツリーの Git バッジ・色・親伝播・無視色
crates/ui/src/editor_view.rs              # ガター差分描画（幅不変）
crates/app/src/git_flow.rs                # 新規：状態管理・デバウンス・重複排除・タブ別ハンクキャッシュ
crates/app/src/workers.rs                 # Lane::Git・Job::GitStatus / GitDiff・Notify::Git*
crates/app/src/watch_flow.rs・external_flow.rs # .git 主要パス許可・外部 git_dir 補助監視
crates/app/src/controller.rs・main.rs・settings_flow.rs # 配線・タイマー・プローブ・設定保持
crates/app/tests/no_exec.rs               # 新規ファイル一覧追加＋git.rs 例外登録
xtask/scan-rules.toml                     # process-exec に git.rs 例外追加
crates/perf/src/e2e_git.rs                # 新規：E359〜E374
crates/perf/src/gitperf.rs                # 新規：GP1〜GP6
crates/perf/src/main.rs                   # e2e --only git・gitperf サブコマンド
docs/                                     # 上記「設計書との差分」の更新
```

**Structure Decision**: 既存の Cargo workspace 構成を維持し、新規 crate は追加しない。

## 実装の順序と注意

1. **比較用のベースライン**：変更前の Release `ulide.exe` のサイズ（および必要ならコピー）を控えて exe 増 ≤ 100 KiB を確実に測る。
2. **Core（`ulide-core`）**：`settings/toml.rs` (`Value::Bool`)・`settings.rs` (`git.status`)・`core/src/git.rs`（パース・集約・ハンク移動/追従・監視パス判定）＋全テーブル駆動単体テスト。
3. **Platform（`ulide-platform` / `platform-win32`）**：`GitRunner` trait・`FakeGitRunner`・`GitProbe`・`Win32GitRunner`＋`no_exec.rs` / `scan-rules.toml` 更新＋実 `git` テスト。
4. **UI（`ulide-ui`）**：テーマ 5 トークン・コマンド/キー/メニュー［Git(G)］・ステータスバー `StatusGit`・ツリー装飾・エディタガター差分＋単体テスト（既存メニュー数・レイアウトのテストも同期）。
5. **App（`ulide-app`）**：`Lane::Git`・`WatchFlow`（`.git` 主要パス＋外部 `git_dir`）・`git_flow.rs`・`controller.rs`・`settings_flow.rs`（`git_status` 保存引き継ぎ）・`main.rs` 配線＋結合テスト。
6. **検証・測定（`ulide-perf`）**：`e2e_git.rs`（E359〜E374）・`gitperf.rs`（GP1〜GP6）実装 → `cargo xtask ci` → `ulide-perf e2e --only git` → 全 E2E → `gitperf` → `run --kind auto --quick`。
7. **記録と設計書更新**：`specs/021-git-status-indicators/e2e-report.md` と `docs/` の設計書・`specs/backlog.md` を更新。
