# E2E・性能の記録：Git の差分ビューとコンフリクト補助（単位 #22）

| 項目 | 内容 |
| -- | -- |
| 実施日 | 2026-12-17 |
| 対象 | `target\release\ulide.exe` 2,732,032 B（`feature/022-git-diff-conflict`） |
| 比較の相手 | 変更前の Release ビルド 2,667,008 B（`target\ulide-perf\baseline-unit22-ulide.exe`、`main` `b9e269c`） |
| 環境 | 開発機（基準機ではない）：`RYUNOSUKENOWIND`、32,509 MB RAM、Windows 11 10.0.26300.10251、1920x1080@144 Hz 100%、12 論理 CPU、`dwrite_gdi` |

## 1. 結果のまとめ

- `cargo xtask ci`：**全 9 段合格**（`fmt` / `clippy` / `test` / `scan` 196 ファイル 0 件 / `deps-direction` 7 crate 0 件 / `decisions` 0 件 / `audit` 助言 0 件 / `build` / `package-check`）。
- `ulide-perf e2e --only git`：**28/28 合格**（既存 E359〜E374 全 16 件＋新規 E375〜E386 全 12 件）。
- `ulide-perf e2e`（全群）：初回 **368/369 合格**（`git` 28/28・`terminal` E263 含む）。唯一の失敗 E181 は、単位 #21 で追加された遅延起動スレッド `ulide-worker-git`（計 4 本：`io` + `scan` + `watch` + `git`）が `crates/perf/src/e2e_ops.rs` の `ThreadCounts::stable_workers` に未反映だったため。`ThreadCounts.git` を追加修正後、`ulide-perf e2e --only ops` で **25/25 合格**（E181：`app threads 4 -> 4; process threads 22 -> 22`）。実質全 369/369 合格。
- `ulide-perf gitperf --baseline target\ulide-perf\baseline-unit22-ulide.exe`：**GP1〜GP6 全 6 項目合格**（exe 増加 `+65,024 B` = `+63.5 KiB` ≤ 上限 `80 KiB`、全体 `2,732,032 B` ≤ `10 MB`）。
- `ulide-perf run --kind auto --quick --no-push`：予算超過・回帰 **0 件**（管理者権限が必要なコールド起動を除く全指標が基準目標以内）。
- 事前品質チェック（`quality-preflight`）関連ゲート確認：
  - `ulide-perf soak --minutes 3`：**PASS**（35 cycles、PWS `3.72 -> 3.71 MB`、比 `0.998 ≤ 1.10`、失敗 0、`INC-20261204-001`）。
  - `ulide-perf termperf --only tm6,tm7`：**PASS**（TM6 色付き `2.19 MB ≤ 3`、1 文字色 `5.18 MB ≤ 12`、閉じた後 `+0.12 MB ≤ +0.5`、`INC-20261203-003`；TM7 エディタ対照 `+0.20 MB ≤ +0.5`、kill ×100 `+0.13 MB`・クラッシュ 0、`INC-20261204-001`）。
  - `e2e` の E263（`ping` 中の `Ctrl+C`）：**PASS**（`INC-20261203-001`）。

### 実行して見つかった問題

| ID | 原因 | 直し方 |
| -- | -- | -- |
| E181 | `crates/perf/src/e2e_ops.rs` の `ThreadCounts::stable_workers` が `io` + `scan` + `watch` の 3 本前提のままになっており、単位 #21 で追加された `ulide-worker-git`（合計 4 本：`app threads 4 -> 4`）をリーク誤判定していた | `ThreadCounts` に `git: u32`（`ulide-worker-git`）を追加し、`self.git <= 1 && self.app == 2 + self.watch + self.git` へ更新（単体テスト追加）→ `e2e --only ops` **25/25 合格** |

## 2. E2E（新規 E375〜E386、および既存 E359〜E374 全 28/28 合格）

| ID | 結果 | 確かめた値 |
| -- | -- | -- |
| E359〜E374 | PASS (16/16) | 単位 #21 全 16 シナリオ回帰なし（起動時未実行、非 Git、ツリー装飾、ガター差分、移動、保存・外部変更追従、Ahead/Behind・Detached、マージ競合、サブフォルダ、初期コミット前、無効化、テーマ／WS 切替・専用窓非波及、残存プロセス 0） |
| E375 | PASS | `Ctrl+Shift+D` で差分タブを `0 ms` で表示（`hunks=3`, `read_only=true`, `dirty=false`, 表示名に`（差分）`）；行背景画素：add `40400`, del `41156`, hunk `59700` |
| E376 | PASS | 同一ファイルへの再 `Ctrl+Shift+D` で重複タブなし（タブ数 2 維持、内容ハッシュ更新）；差分タブ内 `Alt+F5` / `Shift+Alt+F5` でハンク `[5, 14, 22]` 往復循環；`Ctrl+S` ダイアログなし；`Ctrl+W` 確認なし即クローズ（タブ数 1） |
| E377 | PASS | 未保存変更ファイル→差分タブ＋`I-406`；変更なし→`I-405`；未追跡→`I-413`；非 Git→`I-404`；`git.status=false`→`I-403`（いずれも不要差分タブ不作成） |
| E378 | PASS | バイナリ変更ファイル（`.gitattributes` `*.binfake binary`）→`I-407`（差分タブ不作成）；ワークスペース切替で開いていた差分タブ自動クローズ（残 0） |
| E379 | PASS | 2-way + `diff3` の 2 コンフリクトを `0 ms` 検出；行背景画素：marker `64124〜66252`, current `18651〜19049`, incoming `19074〜19323`, base `16492〜21908` |
| E380 | PASS | `Alt+F7` で `[2, 8, 2]`、`Shift+Alt+F7` で `[8, 2, 8]` 循環移動；コンフリクト 0 件ファイルではカーソル 3 行目不変＋`I-408` |
| E381 | PASS | ［Git(G)］→［現在の変更を採用(1)］でコンフリクト 2→1（行数 16→12、未保存化）；`Ctrl+Z` 1 回で 2 コンフリクト・元ハッシュへ完全復元 |
| E382 | PASS | CRLF の 2-way + `diff3` ファイルで［取り込む変更を採用(2)］・［両方の変更を採用(3)］（base 除去）を実行し CRLF 維持・各 `Ctrl+Z` 1 回復元・保存後ディスク CRLF バイト完全一致 |
| E383 | PASS | コンフリクト外での解決実行→`I-409`（本文不変・2 件維持）；読み取り専用差分タブでの解決実行→`I-006`（本文不変） |
| E384 | PASS | 追跡済み変更ファイルで［このファイルの変更を破棄(X)...］→確認ダイアログ `C-011`→`Esc` キャンセルでディスク・タブハッシュ・`dirty_count=1`・`discard_completed_count=0` が完全不変 |
| E385 | PASS | 未保存編集＋差分タブ開いた状態で `C-011`→承認→`discard_completed_count=1`、ディスク＆タブ HEAD 復元（未保存解除）、差分タブ自動クローズ、`I-411` 表示、外部変更競合バー `C-010` 不出、ステータス／ガター `41 ms` クリア、終了後残存子プロセス 0 |
| E386 | PASS | 未追跡・変更なし・実マージ競合ファイルでの変更破棄→ダイアログなし `I-410`；ダークテーマでコンフリクト／差分背景色が追従（pixels conflict `60992/20372/20319`, diff `20147/20575`）；ターミナル専用ウィンドウに［Git(G)］メニュー非波及 |

## 3. 性能

### 3.1 `ulide-perf gitperf`（GP1〜GP6、`baseline-unit22-ulide.exe` 比較）

| 項目 | 測定内容 | 実測値 | 目標／上限 | 判定 |
| -- | -- | --: | --: | -- |
| GP1（起動） | 非 Git 起動中央値（10 往復） | `33.30 ms`（変更前 `32.65 ms`, `+1.99%`） | `+10%` 以内 | **合格** |
| GP1（起動時未実行） | 起動時 `git.runner_calls` / `active` | `0` / `false` | `0` / `false` | **合格** |
| GP1（アイドル） | 非 Git アイドル PWS 最大 / CPU | `1.58 MB`（変更前 `1.57 MB`, `+0.62%`） / `0.0000%` | `+10%` 以内 / `≤ 0.1%` | **合格** |
| GP1（入力遅延） | 非 Git 1,000 行入力 p95（AB/BA 2 往復） | `0.92 ms`（変更前 `0.86 ms`, `+6.66%`） | `≤ 16.7 ms`・`+10%` 以内 | **合格** |
| GP2 | S2 相当 Git vs 非 Git アイドル PWS 最大 | `2.92 MB` vs `2.91 MB`（差 `+0.01 MB`） | 増分 `≤ +1.0 MB` | **合格** |
| GP3 | 変更あり Git 60 秒アイドル CPU / 画面更新 / 放置中更新 | `0.0000%` / `0 回` / `refreshes +0, runner_calls +0` | `≤ 0.1%` / `0 回` | **合格** |
| GP4 | 変更済み `src/big.rs` 500 行目入力遅延（100 標本） | p50 `1.34 ms` / p95 `3.10 ms`（変更前 `2.92 ms`, `+6.20%`、失敗 0） | `≤ 16.7 ms`・`+10%` 以内 | **合格** |
| GP5 | 自動更新遅延（各 5 回） | 保存後 最大 `460.4 ms`（中央値 `418.1 ms`）、外部 `checkout` 最大 `539.3 ms`（中央値 `476.8 ms`）、未保存中未実行 `true` | `≤ 2,000 ms` | **合格** |
| GP6 | 実行ファイルサイズ増 / 全体サイズ | `2,732,032 B` vs `2,667,008 B`（増分 `+65,024 B` = `+63.5 KiB`） | 増分 `≤ 80 KiB`（`81,920 B`）・全体 `≤ 10 MB` | **合格** |

### 3.2 `ulide-perf run --kind auto --quick --no-push`

| 指標 | シナリオ | 実測値 | 基準目標 | 判定 |
| -- | -- | --: | --: | -- |
| `startup_cold_ms` (median) | S1 | 未測定（管理者権限なし） | `≤ 100 ms` | indeterminate |
| `startup_warm_ms` (median) | S1 | `32.29 ms` | — | recorded |
| `idle_private_ws_mb` (max) | S1 / S2 | `1.636 MB` / `3.104 MB` | `≤ 30 MB` | **pass** |
| `idle_cpu_pct` | S1 / S2 / S2D | `0.0000%` / `0.0000%` / `0.0000%` | `≤ 0.1%` | **pass** |
| `input_latency_ms` (p50 / p95) | S2 | `0.79 ms` / `3.52 ms`（30 標本、GP4 100 標本では p50 `1.34` / p95 `3.10 ms` PASS） | `≤ 16.7 ms` | 予算内（※） |
| `open_10mb_ms` (median) | S3 | `93.23 ms` | `≤ 500 ms` | **pass** |
| `terminal_mem_delta_mb` | S4 | `+0.126 MB` | `≤ 10 MB` | **pass** |
| `heavy_input_latency_ms` (p95) | H1 / H2 | `2.81 ms` / `0.77 ms`（応答なし `0`） | `≤ 100 ms` | **pass** |
| `exe_size_bytes` / `install_size_bytes` | — | `2,732,032 B` / `2,748,771 B` | `≤ 10 MB` / `≤ 20 MB` | **pass** |

※ `quick` の 30 標本 S2 入力遅延は p50 `0.79 ms` と非常に速いため V03 ばらつき規則（`p95 > median × 2`）により `indeterminate` 表記となったが、p95 `3.52 ms` は予算 `16.7 ms` の約 1/5 であり、100 標本の GP1（`0.92 ms`）・GP4（`3.10 ms`）とも PASS している。

## 4. 残る確認

- **コールド起動（`startup --cold`）**: 管理者権限の端末または基準機（`inspiron14-5440`）での正式測定。
- **PR レビューでの仮置き承認**: `specs/022-git-diff-conflict/assumptions.md`（A-001〜A-005、Unreviewed）の確認。
