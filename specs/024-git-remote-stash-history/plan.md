# Implementation Plan: Git のリモート同期・Stash・ファイル履歴（明示 Fetch/Pull/Push・Stash・オンデマンド履歴／Blame）

**Branch**: `feature/024-git-remote-stash-history` | **Date**: 2026-12-18 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/024-git-remote-stash-history/spec.md`（単位 #24、GT-02 拡張）

## Summary

単位 #21〜#23 で構築した安全な `git.exe` 実行基盤（`GitRunner` / `Win32GitRunner` / `Lane::Git` / `GitFlow`）と既存 UI 部品（`SourceControlView` / `BranchPicker` 型オーバーレイ / `TextInput` / 仮想読み取り専用 `Tab` + `EditorView` / `TaskDialog`）を再利用し、ゼロ新規依存・起動/アイドル時コスト 0・未要求通信 0 で GT-02 拡張を実装する：
1. **明示的なリモート同期（Fetch / Pull / Push）**：`GitOp::Fetch` / `Pull`（`--ff-only`）/ `Push` を追加し、利用者が［Git(G)］メニューまたはソース管理パネル上部の同期ボタンを明示的に実行したときのみ `Lane::Git` で実行する（タイムアウト 30 秒・キャンセル可・`-c core.hooksPath=NUL -c credential.interactive=never`・`GIT_TERMINAL_PROMPT=0`・強制オプションなし）。実行中はステータスバーへ進行通知（`I-423`）を出して書き込み／同期を排他し、失敗時は原因別エラーダイアログ（`E-407`）を表示する。
2. **Stash（保存・一覧・適用・ポップ・確認付き削除）**：起動時未生成・閉鎖時即解放の軽量オーバーレイ `StashPicker`（`Option<StashPicker>`、`BranchPicker` と同一設計）を追加し、`GitOp::ListStashes` / `StashPush` / `StashApply` / `StashPop` / `StashDrop` を実行する。`Enter`＝適用（非破壊）、`Shift+Enter`＝ポップ、`Delete`＝警告アイコン確認ダイアログ `C-012`（既定＝キャンセル）経由で削除を行う。
3. **オンデマンドのファイル履歴・Blame・コミット差分**：既存の `DiffScope`・`DiffTabData`・`Tab` を拡張（`DiffScope::History`・`DiffScope::Blame`・`DiffScope::Commit(CommitOid)`、`line_oids: Vec<CommitOid>`）し、新規の専用パネルや行内常駐注釈を一切作らず、仮想読み取り専用タブとして表示する。`GitOp::FileLog`（`--follow --max-count=100`）、`GitOp::Blame`（`--porcelain`、元カーソル行へ自動移動）、`GitOp::ShowCommitDiff`（`git show --unified=3 <oid> -- <repo_rel>`）をオンデマンド実行し、履歴・Blame タブのコミット行で `Enter`／ダブルクリックすると該当コミットのファイル差分タブを開ける。

## Technical Context

**Language/Version**: Rust stable（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: 既存のみ（`windows`・`ropey`・`unicode-segmentation`・`unicode-width`・`vte`）。新規依存なし（憲章 II）

**Storage**: 新規設定ファイル項目なし（既存の `settings.toml` の `git.status` を継承）。利用者の明示操作時のみローカル／リモート Git 操作を行う（資格情報の保存なし、レジストリ書き込み 0）

**Testing**: `cargo xtask ci`（単体・結合・no_exec・deps-direction・audit）、`ulide-perf e2e --only git`（E359〜E410：52 件）、全 E2E、`ulide-perf gitperf`、`run --kind auto --quick --no-push`、`soak --minutes 3`、`termperf --only tm6,tm7`

**Target Platform**: Windows 11 x86_64

**Performance Goals**: コールド起動中央値 ≤ 100 ms（変更前 +10% 以内）、S2 Git リポジトリのアイドル PWS 増 ≤ 1 MB・アイドル CPU ≤ 0.1%（再描画 0）・入力遅延 p95 ≤ 16.7 ms（+10% 以内）、Stash／履歴／Blame のローカル応答 ≤ 2 秒

**Constraints**: 単位 #23 完了時点の exe（`2,593,792 B`）から増加 ≤ 120 KiB（全体 ≤ 10 MB）、未要求外部ネットワーク通信 0 件、IDE 終了 4 秒後に残存子プロセス 0 個、新規依存 0、定期ポーリング 0

**Scale/Scope**: 新規 UI モジュール 1 本（`overlays/stash_picker.rs`）＋既存モジュール拡張、E2E 12 件追加（E399〜E410）、設計書同期

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目 | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 性能予算の枠と見積もり（原則 I） | PASS | 起動予算 +0 ms（`StashPicker` は `Option` で未生成、履歴／Blame はオンデマンド仮想タブで起動・開ファイル時は未実行）。メモリ予算：未使用時 0 B、オーバーレイ閉鎖・仮想タブ閉鎖時に即解放。通常編集の入力遅延は編集経路未変更のため増分 ~0 ms。exe 増は見込み +40〜80 KiB（上限 ≤ 120 KiB、全体 ~2.67 MB ≪ 10 MB）。`gitperf` と `quick` で実測 |
| 2 | 依存と判定記録（原則 II） | PASS | 外部 crate 追加なし（既存の `windows` と利用者導入済み `git.exe` のみ使用、civil date 変換も純 Rust 20 行で実装） |
| 3 | 起動時・アイドル時に動くもの（原則 III） | PASS | 起動時・アイドル時に新たに動く処理・タイマー・ポーリングなし。Fetch / Pull / Push / Stash / History / Blame はすべて利用者の明示操作時のみ実行（CON-004〜CON-006） |
| 4 | 依存方向と `unsafe`（原則 IV） | PASS | `CommitOid`・`StashEntry`・`FileLogEntry`・`BlameLine`・各種パース／検証／整形は `core::git`（OS・GUI 非依存）。`GitOp` 拡張は `platform::git`、`unsafe` プロセス起動は既存の `platform-win32::git` に閉じ込め（新規 `unsafe` なし） |
| 5 | 通信・書き込み先・常駐物（原則 V） | PASS | 未要求通信 0 件（Fetch / Pull / Push は利用者の明示実行時のみ、自動フェッチなし：NFR-013）。全書き込み・同期系で `-c core.hooksPath=NUL`（同期系はさらに `-c credential.interactive=never`）と厳格検証（`stash@{n}`・16 進 OID・相対パス・メッセージ）を強制。`stash drop` は `C-012`（既定＝キャンセル）必須。Job Object＋タイムアウト（30 秒／5 秒）＋終了時キャンセルで残存プロセス 0 |
| 6 | 設計書の ID（原則 VI） | PASS | GT-02、BREQ-010、FR-001・002・010・039・048・061・063・068、NFR-001〜005・009・012〜015・017・018・020、CON-003〜006、ASM-031（改訂）・ASM-059（改訂）、BRL-005・006・017、SCR-001、M-002・010・020・029・031・033・034・036 |

**設計書との差分（実装と同じ変更で更新）**：
- `docs/01_Project_Design/01_Requirements.md`：§7.3 の GT-02 と §7.3.4（単位 #24：明示リモート同期・Stash・オンデマンドファイル履歴／Blame）を追記。`ASM-031` に (6) 利用者の明示操作による安全な `git.exe` でのリモート同期（Fetch / Pull `--ff-only` / Push、フック・対話認証無効）・Stash 操作・オンデマンド履歴／Blame 取得を追記。`ASM-059` に `Ctrl+Alt+H`・`Ctrl+Alt+B` を追加。
- `docs/01_Project_Design/02_Business_Process.md`：`BRL-017` を `ASM-031` に合わせて更新。
- `docs/01_Project_Design/04_Basic_Design.md`：§2.3 Out of Scope と §8.1 の `GT-02（拡張）`（単位 #24）を更新。
- `docs/02_Detailed_Design/07_Screen_Design/00_Screen_Common.md`：§3.2.2（`C-012`, `E-407`, `E-408`, `I-423`〜`I-435`）、§3.6（`Ctrl+Alt+H`, `Ctrl+Alt+B`）、§3.7（［Git(G)］メニュー 29 項目）、§5（新規 6 コマンド）。
- `docs/02_Detailed_Design/07_Screen_Design/SCR-001_メインウィンドウ.md`、`docs/test-records/AC-076_AC-105.md`。

**Post-design re-check（Phase 1 後）**：`research.md`・`data-model.md`・`contracts/`・`quickstart.md` を含めて 1〜6 を再確認し、すべて PASS。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/024-git-remote-stash-history/
├── spec.md
├── assumptions.md
├── plan.md                    # この文書
├── research.md                # R-01〜R-07
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── git-core.md            # CommitOid, StashEntry, FileLogEntry, BlameLine, DiffScope 拡張, テスト表
│   ├── git-platform.md        # GitOp 11 バリアント追加, 入力検証, stderr 合流, タイムアウト, FakeGitRunner
│   ├── ui-app.md              # コマンド 6 件, キー 2 件, メニュー, StashPicker, SourceControlView 同期ボタン, App 配線
│   └── perf-cli.md            # GitProbe 拡張, E399〜E410, gitperf
├── checklists/requirements.md
└── tasks.md                   # /feature-tasks が生成
```

### Source Code (repository root)

```text
crates/core/src/git.rs                         # CommitOid・DiffScope 拡張・StashEntry・FileLogEntry・BlameLine・parse_stash_list・filter_stashes・validate_stash_ref・validate_stash_message・parse_file_log・format_file_history・parse_blame_porcelain・format_blame・unix_days_to_ymd
crates/core/src/tabs.rs                        # DiffTabData.line_oids・DiffScope::History/Blame/Commit の表示名/ツールチップ・open_or_update_diff 拡張
crates/platform/src/git.rs                     # GitOp 11 バリアント追加（Fetch/Pull/Push/ListStashes/StashPush/StashApply/StashPop/StashDrop/FileLog/Blame/ShowCommitDiff）
crates/platform/src/fake.rs                    # FakeGitRunner の新 Op 対応
crates/platform/src/ui.rs                      # layout_owner::STASH_PICKER_INPUT・GitProbe 拡張
crates/platform-win32/src/git.rs               # 新 GitOp コマンド構築・厳格検証・credential.interactive=never・stderr 合流・GP15〜22
crates/platform-win32/src/perf.rs              # GitProbe JSON 出力拡張
crates/ui/src/command.rs                       # 新規 6 コマンド（Command::ALL 74 件）
crates/ui/src/keymap.rs                        # Ctrl+Alt+H / Ctrl+Alt+B、［Git(G)］メニュー 29 項目
crates/ui/src/messages.rs                      # C-012・E-407〜408・I-423〜435・tag 27〜29・BTN_GIT_STASH_DROP・StashPicker/履歴/Blame 文言
crates/ui/src/source_control_view.rs           # ヘッダーに Pull/Push ボタン追加（ScAction::Pull / Push）
crates/ui/src/overlays.rs                      # stash_picker 公開
crates/ui/src/overlays/stash_picker.rs         # 新規：Stash 保存・一覧・Apply/Pop/Drop オーバーレイ UI
crates/app/src/workers.rs                      # GIT_REMOTE_TIMEOUT (30s)・新 Git ジョブ・Notify・リモート/Stash エラー分類
crates/app/src/git_flow.rs                     # リモート同期・Stash・履歴／Blame／コミット差分の状態機械とプローブ
crates/app/src/controller.rs                   # StashPicker 配線・リモート同期／履歴／Blame／Enter・ダブルクリック遷移・C-012・E-407/408
crates/app/src/controller/tests/git_tests.rs   # 結合テスト追加
crates/app/tests/no_exec.rs                    # ui/src/overlays/stash_picker.rs 登録
crates/perf/src/probe.rs                       # GitInfo 拡張
crates/perf/src/e2e_git.rs                     # E399〜E410 追加（全 52 件）
docs/                                          # 上記「設計書との差分」の更新
```

**Structure Decision**: 新規 crate を追加せず、UI に `overlays/stash_picker.rs` 1 本のみを新設し、履歴・Blame・コミット差分は既存の仮想読み取り専用 `Tab`（`DiffTabData`）を再利用する最小構成とする。

## 実装の順序と注意

1. **ベースライン確保（Phase 1）**：変更前の Release `ulide.exe`（単位 #23：`2,593,792 B`）は `target/ulide-perf/baseline-unit24-ulide.exe` に確保済み。
2. **Core & Platform（Phase 2）**：`core::git`（`CommitOid`, `DiffScope` 拡張, Stash/Log/Blame パース・整形・検証）・`core::tabs`（`line_oids`, 表示名拡張）・`platform::git` / `platform-win32::git`（新 `GitOp` 11 種, 厳格検証, `-c credential.interactive=never`, stderr 合流, 単体テスト）・`ui` 共通（`layout_owner`, コマンド 6 件, キー 2 件, メニュー, メッセージ, `workers.rs`）。
3. **User Story 1（Phase 3：明示リモート同期 Fetch / Pull / Push）**：`GitFlow` の同期状態機械、`SourceControlView` ヘッダー同期ボタン、`controller.rs` 配線・`I-423`〜`I-428`・`E-407`・結合テスト。
4. **User Story 2（Phase 4：Stash 保存・一覧・Apply / Pop / Drop）**：`StashPicker` オーバーレイ、`GitFlow` の Stash 状態機械・`C-012`・`E-408`・`I-429`〜`I-432`、`controller.rs` 配線・結合テスト。
5. **User Story 3（Phase 5：オンデマンドファイル履歴とコミット差分）**：`GitFlow` の履歴・コミット差分要求＆応答処理、`controller.rs` の履歴タブ表示と `Enter`／ダブルクリックによるコミット差分遷移・結合テスト。
6. **User Story 4（Phase 6：オンデマンド Blame とカーソル行同期・コミット差分）**：`GitFlow` の Blame 要求＆応答処理、`controller.rs` の Blame タブ表示・元カーソル行への移動・コミット行 `Enter`／ダブルクリック遷移・未コミット行 `I-435`・結合テスト。
7. **Polish（Phase 7）**：`GitProbe` 拡張、`no_exec.rs` 登録、設計書更新、`cargo xtask ci` 全段合格。
8. **Final Verification（Phase 8）**：`e2e_git.rs`（E399〜E410）・Release ビルド・`e2e --only git`・全 E2E・`gitperf`・`run --kind auto --quick --no-push`・`soak --minutes 3`・`termperf --only tm6,tm7`・`e2e-report.md` と `specs/backlog.md` 記録・`quality-gate`・commit & push。
