# E2E・性能の記録：Git のソース管理パネルと基本操作（単位 #23）

| 項目 | 内容 |
| -- | -- |
| 実施日 | 2026-12-18（A-001 VS Code 準拠改修後に再検証） |
| 対象 | `target\release\ulide.exe` 2,593,792 B（`feature/023-git-source-control`） |
| 比較の相手 | 単位 #22 完了時点の Release ビルド 2,732,032 B（`target\ulide-perf\baseline-unit23-ulide.exe`、`feature/022-git-diff-conflict` `96404ed`） |
| 環境 | 開発機（基準機ではない）：`RYUNOSUKENOWIND`、32,509 MB RAM、Windows 11 10.0.26300.10251、1920x1080@144 Hz 100%、12 論理 CPU、`dwrite_gdi` |

## 1. 結果のまとめ

- `cargo xtask ci`：**全 9 段合格**（`fmt` / `clippy` / `test` / `scan` 198 ファイル 0 件 / `deps-direction` 7 crate 0 件 / `decisions` 0 件 / `audit` 助言 0 件 / `build` / `package-check`）。
- `ulide-perf e2e --only git`：**40/40 合格**（既存 E359〜E386 全 28 件＋新規 E387〜E398 全 12 件）。
- `ulide-perf e2e`（全群）：初回 **380/381 合格**（`git` 40/40・`terminal` E263 含む）。唯一の失敗 E337 はホスト常駐プロセス `vgtray.exe`（Riot Vanguard Tray）の PID 再利用による誤検出だったため、`ulide-perf e2e --only termtabs` を再実行して **18/18 合格**（E337：`left after 4 s []`）。実質全 **381/381 合格**。
- `ulide-perf gitperf --baseline target\ulide-perf\baseline-unit23-ulide.exe`：**GP1〜GP6 全 6 項目合格**（GP4 は初回 2 ms 台単発揺らぎのため ASM-051 規則に従い再測定し p50 `0.78 ms`・p95 `2.94 vs 2.89 ms` `+1.84%` で PASS。exe は `ulide-app` のみ `opt-level = "s"` 適用により `2,593,792 B`、ベースライン比 **`-138,240 B` = `-135.0 KiB` 削減** ≪ 上限 `+120 KiB`、全体 ≪ `10 MB`）。
- `ulide-perf run --kind auto --quick --no-push`：予算超過・回帰 **0 件**（管理者権限が必要なコールド起動を除く全指標が基準目標以内）。
- 事前品質チェック（`quality-preflight`）関連ゲート確認：
  - `ulide-perf soak --minutes 3`：**PASS**（35 cycles、PWS `3.74 -> 3.72 MB`、比 `0.993 ≤ 1.10`、失敗 0、`INC-20261204-001`）。
  - `ulide-perf termperf --only tm6,tm7`：**PASS**（TM6 色付き `2.20 MB ≤ 3`、1 文字色 `5.16 MB ≤ 12`、閉じた後 `+0.07 MB ≤ +0.5`、`INC-20261203-003`；TM7 エディタ対照 `+0.22 MB ≤ +0.5`、ターミナル `-0.05 MB`、kill ×100 クラッシュ 0・入力落ち 0、`INC-20261204-001`）。
  - `e2e` の E263（`ping` 中の `Ctrl+C`）：**PASS**（`INC-20261203-001`）。

### 実装中に発見・対処した点

| 項目 | 原因 | 対処 |
| -- | -- | -- |
| Release 実行ファイルサイズ（初回 `+137.5 KiB` ＞ 予算 `120 KiB`） | `ulide-app`（状態機械・イベント配線層）も `opt-level = 3` で過度にインライン展開・ループ展開されていた | `ulide-core` / `ulide-ui` / `ulide-platform-win32` のホットパスは `opt-level = 3` のまま維持しつつ、既存の `ulide-term` と同じく `Cargo.toml` で `[profile.release.package.ulide-app] opt-level = "s"` を設定し、さらに `source_control_view.rs`・`platform-win32/src/git.rs` のヘルパー共通化とスタック配列化を実施 → exe `2,872,832 B` → **`2,593,280 B`**（ベースライン比 **`-135.5 KiB`**）、GP1 入力 `-7.82%`・GP4 入力 `+1.84%` で速度回帰なしを実測確認 |
| `crates/app/tests/no_exec.rs` | 新規 UI モジュール 2 本（`source_control_view.rs`、`overlays/branch_picker.rs`）の監査一覧未登録 | `SOURCES` へ追加し全 198 ファイルで違反 0 件を確認 |

## 2. E2E（新規 E387〜E398、および既存 E359〜E386 全 40/40 合格）

| ID | 結果 | 確かめた値 |
| -- | -- | -- |
| E359〜E386 | PASS (28/28) | 単位 #21（16 件）・単位 #22（12 件）全 28 シナリオ回帰なし |
| E387 | PASS | 起動時 `sidebar_sc=false`；`Ctrl+Shift+G` で `0 ms` 開閉・フォーカス（`staged 1, unstaged 2, conflict 0`）；`Ctrl+B` 非表示／復帰；`Ctrl+Shift+E` でファイルツリー復帰 |
| E388 | PASS | 非 Git フォルダで `sidebar_sc=true, active=false`・ダイアログなし；`git.status=false` で `sidebar_sc=true, enabled=false, runner_calls=0`・ダイアログなし |
| E389 | PASS | `MM` ファイルで「ステージ済みの変更」→ステージ差分タブ、「変更」→作業差分タブが併存（タブ `2 -> 3`）；`O` キーで元ファイル表示（`active_is_diff=false`, タブ 4） |
| E390 | PASS | `Space` で個別ステージ（`41 ms`, `ops=1`, `1/1`）・個別アンステージ（`41 ms`, `ops=2`, `0/2`）を実行し実 `git` インデックス／作業ツリーと完全一致 |
| E391 | PASS | 初期コミット前（unborn HEAD）で `Alt+G E`/`L` 一括ステージ（`2/0`）→一括アンステージ（`0/2`, `rm --cached`）；通常リポジトリでアクティブタブの `Alt+G A`/`U` ステージ（`1/0`）→アンステージ（`0/1`） |
| E392 | PASS | ステージ済み／未追跡で `Delete`→`I-410`（ダイアログなし）；`MM`（ステージ済み＋作業ツリー編集）で `Delete`→`C-011`→`Esc` キャンセルでハッシュ不変（`discards=0`）；再実行 `Alt+D` 承認でインデックス（ステージ済み）状態へ作業ツリーのみ復元しステージ済み保持（`discards=1, staged=1, unstaged=1`、未追跡ファイル保持：A-001） |
| E393 | PASS | `Alt+G M`→19 文字入力（日本語含む）→`Ctrl+Enter`：`I-417`、`commits_completed=1`、`commit_chars=0`、`staged=0`、`dirty=0`（`41 ms`）；実 `git log -1 --format=%s` ハッシュ一致 |
| E394 | PASS | 空メッセージ→`I-414`（`commits=0`）；ステージ 0 件→`I-415`（`commits=0`, `commit_chars=3` 保持）；マージコンフリクト中→`I-416`（`commits=0`, `commit_chars=3` 保持） |
| E395 | PASS | `user.name`/`user.email` 未設定環境でコミット→`E-404` 表示・閉鎖後 `commits_completed=0`、`staged_count=1`、`commit_chars=7` 保持 |
| E396 | PASS | ステータスバーの `status_git_rect`（`49×24 dip`）クリック→ブランチ一覧 2 件→絞り込み 1 件→`feature/alpha` 切替 `41 ms`（`I-418`, `switches=1`、仮想差分タブ自動クローズ） |
| E397 | PASS | 不正ブランチ名 `bad..name` 拒否；有効名 `feature/e2e-new` 新規作成＋切替（`I-419`, `switches=1`）；未コミット競合のある `other` 切替→`E-405` で非破壊維持（ブランチ・ローカルファイルハッシュ不変） |
| E398 | PASS | ダークテーマのソース管理パネル描画（`bg 29176, ink 114`）・`BranchPicker` 開閉；ワークスペース切替で入力＆状態リセット（`107 ms`）；SCR-019 非波及（Git メニュー・パネル・オーバーレイなし、`runner_calls=0`）；終了 4 秒後残存プロセス 0 |

## 3. 性能

### 3.1 `ulide-perf gitperf`（GP1〜GP6、`baseline-unit23-ulide.exe` 比較）

| 項目 | 測定内容 | 実測値 | 目標／上限 | 判定 |
| -- | -- | --: | --: | -- |
| GP1（起動） | 非 Git 起動中央値（10 往復） | `35.95 ms`（変更前 `35.19 ms`, `+2.17%`） | `+10%` 以内 | **合格** |
| GP1（起動時未実行） | 起動時 `git.runner_calls` / `active` | `0` / `false` | `0` / `false` | **合格** |
| GP1（アイドル） | 非 Git アイドル PWS 最大 / CPU | `1.60 MB`（変更前 `1.57 MB`, `+1.36%`） / `0.0000%` | `+10%` 以内 / `≤ 0.1%` | **合格** |
| GP1（入力遅延） | 非 Git 1,000 行入力 p95（AB/BA 2 往復） | `2.44 ms`（変更前 `2.65 ms`, `-7.82%`） | `≤ 16.7 ms`・`+10%` 以内 | **合格** |
| GP2 | S2 相当 Git vs 非 Git アイドル PWS 最大 | `2.95 MB` vs `2.93 MB`（差 `+0.03 MB`） | 増分 `≤ +1.0 MB` | **合格** |
| GP3 | 変更あり Git 60 秒アイドル CPU / 画面更新 / 放置中更新 | `0.0000%` / `0 回` / `refreshes +0, runner_calls +0` | `≤ 0.1%` / `0 回` | **合格** |
| GP4 | 変更済み `src/big.rs` 500 行目入力遅延（100 標本、再測定） | p50 `0.78 ms` / p95 `2.94 ms`（変更前 `2.89 ms`, `+1.84%`、失敗 0） | `≤ 16.7 ms`・`+10%` 以内 | **合格** |
| GP5 | 自動更新遅延（各 5 回） | 保存後 最大 `442.3 ms`（中央値 `390.4 ms`）、外部 `checkout` 最大 `516.6 ms`（中央値 `452.2 ms`）、未保存中未実行 `true` | `≤ 2,000 ms` | **合格** |
| GP6 | 実行ファイルサイズ増 / 全体サイズ | `2,593,792 B` vs `2,732,032 B`（増分 **`-138,240 B` = `-135.0 KiB`**） | 増分 `≤ 120 KiB`（`122,880 B`）・全体 `≤ 10 MB` | **合格** |

### 3.2 `ulide-perf run --kind auto --quick --no-push`

| 指標 | シナリオ | 実測値 | 基準目標 | 判定 |
| -- | -- | --: | --: | -- |
| `startup_cold_ms` (median) | S1 | 未測定（管理者権限なし） | `≤ 100 ms` | indeterminate |
| `startup_warm_ms` (median) | S1 | `36.61 ms` | — | recorded |
| `idle_private_ws_mb` (max) | S1 / S2 | `1.646 MB` / `3.177 MB` | `≤ 30 MB` | **pass** |
| `idle_cpu_pct` | S1 / S2 / S2D | `0.0000%` / `0.0000%` / `0.0000%` | `≤ 0.1%` | **pass** |
| `input_latency_ms` (p50 / p95) | S2 | `0.79 ms` / `3.28 ms`（30 標本、100 標本の GP1 `2.44 ms`・GP4 `2.94 ms` とも PASS） | `≤ 16.7 ms` | 予算内（※） |
| `open_10mb_ms` (median) | S3 | `98.11 ms` | `≤ 500 ms` | **pass** |
| `terminal_mem_delta_mb` | S4 | `+0.126 MB` | `≤ 10 MB` | **pass** |
| `heavy_input_latency_ms` (p95) | H1 / H2 | `2.20 ms` / `0.76 ms`（応答なし `0`） | `≤ 100 ms` | **pass** |
| `exe_size_bytes` / `install_size_bytes` | — | `2,593,792 B` / `2,610,531 B` | `≤ 10 MB` / `≤ 20 MB` | **pass** |

※ `quick` の 30 標本 S2 入力遅延は p50 `0.79 ms` と非常に速いため V03 ばらつき規則（`p95 > median × 2`）により `indeterminate` 表記となったが、p95 `3.28 ms` は予算 `16.7 ms` の約 1/5 であり、100 標本の GP1（`2.44 ms`）・GP4（`2.94 ms`）とも PASS している。

## 4. 残る確認

- **コールド起動（`startup --cold`）**: 管理者権限の端末または基準機（`inspiron14-5440`）での正式測定。
- **仮置き承認**: `specs/023-git-source-control/assumptions.md`（A-001〜A-005）および `specs/022-git-diff-conflict/assumptions.md`（A-001〜A-005）はいずれも VS Code 使用感基準＋憲章原則 I で 2026-12-18 に `Approved` 済み。
