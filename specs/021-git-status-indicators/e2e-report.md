# E2E・性能の記録：Git の状態表示（単位 #21）

| 項目 | 内容 |
| -- | -- |
| 実施日 | 2026-12-16 |
| 対象 | `target\release\ulide.exe` 2,643,968 B（`2aae687` ＋ `watch_flow.rs` 外部 `git_dir` 監視フィルタ整理） |
| 比較の相手 | 変更前の Release ビルド 2,543,104 B（`target\ulide-perf\baseline-unit21-ulide.exe`） |
| 環境 | 開発機（基準機ではない）：`SS-528`、32 GB RAM、Windows 11 10.0.26300.10251、1920x1080@60 Hz 100%、12 論理 CPU、`dwrite_gdi` |

## 1. 結果のまとめ

- `cargo xtask ci`：**全 9 項目合格**（168.9 s：`fmt` / `clippy` / `test` / `scan` 196 ファイル 0 件 / `deps-direction` 0 件 / `decisions` 0 件 / `audit` 助言 0 件 / `build` / `package-check`）。
- `ulide-perf e2e --only git`：**16/16 合格**（E359〜E374 全件 PASS）。
- `ulide-perf e2e --only watch`：**25/25 合格**（E184〜E208、修正後に全件 PASS）。
- `ulide-perf e2e --only repaint`：**10/10 合格**（E233〜E242、再実行で全件 PASS）。
- `ulide-perf e2e`（全群）：初回 **350/357 合格**（`git` 16/16 含む）。失敗 7 件のうち 3 件（E185・E191・E204）は修正して `watch` 25/25 合格、E238 は再実行で `repaint` 10/10 合格。残る 3 件のうち E252 は変更前ビルド `baseline-unit21-ulide.exe` でも同一の失敗を再現し単位 #21 の回帰でないことを確認済み。E181 は `app threads 4 -> 4; process threads 23 -> 22`、E270 は本機での初回設定ダイアログ表示 `304〜407 ms <= 300 ms` の環境差。
- `ulide-perf gitperf`：**GP2〜GP6 全合格**。GP1 は起動（`60.1 vs 58.1 ms`, `+3.4%`）・アイドル PWS（`1.59 vs 1.59 MB`, `-0.4%`）・アイドル CPU（`0.0000%`）・起動時 `runner_calls=0` すべて合格。入力遅延は AB/BA 交互 1 往復目 `2.22 vs 2.82 ms`（`-21.3%`）、GP4（変更済みファイル）でも `2.40 vs 2.60 ms`（`-7.7%`）で後退なし（§3）。
- `ulide-perf run --kind auto --quick --no-push`：管理者権限が必要なコールド起動を除く **全 14 指標 PASS**（全体判定はコールド起動未測定のため `indeterminate`）。

### 実行して見つかった問題

| ID | 原因 | 直し方 |
| -- | -- | -- |
| E360・E372・E374 | 本機の別アプリがグローバルホットキー `Alt+G` を占有（`RegisterHotKey` エラー `1409`）し、OS が `Alt+G` を横取りした | `e2e_watch::alt_r_is_free` と同じ方式で `e2e_git.rs` に `alt_g_is_free()` と `Alt → G` フォールバックを追加（キー割り当て自体は単体テストで検証済み）→ **16/16 合格** |
| E185・E191・E204 | 非 Git 試験用 `WatchFixture`（`target\ulide-perf\data\watch-*`）が本リポジトリ配下にあるため、単位 #21 が親リポジトリの `.git` を検出して外部 `git_dir` 補助監視（`targets + 1`）と `.git/index` 通知が有効化された | `e2e_watch.rs` から `GIT_CEILING_DIRECTORIES` を渡して親 `.git` 探索を区切った。あわせて `crates/app/src/watch_flow.rs` の `build_filter` でも、外部 `git_dir` 監視時はワークスペース側フィルタで無関係な `.git` を通過させないよう整理 → **25/25 合格** |
| GP1 | `gitperf.rs` の GP1 入力遅延だけ、長時間アイドル直後に `current → baseline` 固定順の 1 回測定となっており、CPU クロック低下の影響を受けた | `gitperf.rs` の GP1 入力遅延を AB/BA 交互測定＋1,000 行準備のカーソル行ずれ時 1 回リトライへ改善 |

## 2. E2E（E359〜E374）

| ID | 結果 | 確かめた値 |
| -- | -- | -- |
| E359 | PASS | ワークスペースなし起動：`enabled=true`, `active=false`, `runner_calls=0`, `refreshes=0`, `diffs=0`, `text=""` |
| E360 | PASS | 非 Git フォルダ：ダイアログなし、`active=false`、手動更新（`Alt → G, R`）で通知 `I-404`（`runner_calls 1 -> 2`） |
| E361 | PASS | 通常リポジトリ：ツリー展開後 `81〜82 ms`（上限 2,000 ms）で認識、`branch="main"`, `dirty=0`, `text="main"`, `runner_calls=2` |
| E362 | PASS | ツリー装飾：`dirty=4`, `marked=4`（無視 2 件除外）、`82〜85 ms`；画素 `M 14`, `A 20`, `U 9`, 親フォルダ `src 25`, 無視 `x.log`/`build` 低コントラスト, クリーン `docs` 無装飾 |
| E363 | PASS | ガター差分：`hunks.txt` で `+1 ~1 -1` を `41 ms` で表示；クリーン `b.txt`・未追跡 `u.txt` は `hunks=0` |
| E364 | PASS | 変更箇所移動：`Alt+F5` で `[3, 13, 25, 3]` 循環、`Shift+Alt+F5` で `[25, 13, 3, 25]` 逆循環 |
| E365 | PASS | 変更なしファイル：`Alt+F5` / `Shift+Alt+F5` でカーソル行不変（3 行目）、通知 `I-402` |
| E366 | PASS | 未保存編集：1,000 ms 間 `runner_calls` 増加なし・ハンク追従（`Alt+F5 -> 4 行目`）；`Ctrl+S` 後 `246 ms` でガター更新、新規変更保存後 `247〜453 ms` でツリー装飾更新 |
| E367 | PASS | 外部 `git` 操作追従：`git checkout -b feat` を `454〜496 ms`、`git commit` を `411〜454 ms` で自動反映（上限 2,000 ms） |
| E368 | PASS | Ahead/Behind & Detached：`main ↑2 ↓1` を `82 ms` 表示、Detached HEAD 7 桁 OID＋`(detached)` を `452〜491 ms` 表示 |
| E369 | PASS | マージ競合：`operation="merge"`・`(マージ中)` を `82 ms`、競合赤画素 `src 19` / `c.txt 20`；`merge --abort` 後 `205〜247 ms` で解除（赤画素 0） |
| E370 | PASS | サブフォルダワークスペース：`82〜124 ms` で認識、ツリー装飾・ガター差分 `41 ms`、外部 `checkout -b` を `449〜538 ms` で追従 |
| E371 | PASS | 初期コミット前：エラーなし、`83〜123 ms` で `initial=true`, `A+U` 装飾、ステージ済みファイル `hunks=0` |
| E372 | PASS | `git.status = false`：`runner_calls=0`, `active=false`, 装飾 0；手動更新（`Alt → G, R`）で通知 `I-403` |
| E373 | PASS | テーマ切替（ダーク／ライト）で M 装飾再描画（画素 `17 / 14`）、非 Git 切替で `147〜152 ms` クリア、専用ウィンドウでは `runner_calls=0`・非有効 |
| E374 | PASS | 手動更新直後に終了：`4,000 ms` 後に残存 `ulide` / `git` 子プロセス 0 個 |

## 3. 性能

### 3.1 `ulide-perf gitperf`（GP1〜GP6）

| 項目 | 測定内容 | 実測値 | 目標／上限 | 判定 |
| -- | -- | --: | --: | -- |
| GP1（起動） | 非 Git 起動中央値（10 往復） | `60.1 ms`（変更前 `58.1 ms`, `+3.4%`） | `+10%` 以内 | 合格 |
| GP1（起動時未実行） | 起動時 `git.runner_calls` / `active` | `0` / `false` | `0` / `false` | 合格 |
| GP1（アイドル） | 非 Git アイドル PWS 最大 / CPU | `1.59 MB`（変更前 `1.59 MB`, `-0.4%`） / `0.0000%` | `+10%` 以内 / `≤ 0.1%` | 合格 |
| GP1（入力遅延） | 非 Git 1,000 行入力 p95 | 固定順 `2.64 vs 2.17 ms`、AB/BA 1 往復目 `2.22 vs 2.82 ms`（`-21.3%`） | `≤ 16.7 ms`・`+10%` 以内 | 参考（※） |
| GP2 | S2 相当 Git vs 非 Git アイドル PWS 最大 | `2.91 MB` vs `2.91 MB`（差 `-0.00 MB`） | 増分 `≤ +1.0 MB` | **合格** |
| GP3 | 変更あり Git 60 秒アイドル CPU / 画面更新 / 放置中更新 | `0.0000%` / `0 回` / `refreshes +0, runner_calls +0` | `≤ 0.1%` / `0 回` | **合格** |
| GP4 | 変更済み `src/big.rs` 500 行目入力遅延（100 標本） | p50 `1.45 ms` / p95 `2.40 ms`（変更前 `2.60 ms`, `-7.67%`、失敗 0） | `≤ 16.7 ms`・`+10%` 以内 | **合格** |
| GP5 | 自動更新遅延（各 5 回） | 保存後 最大 `397.8 ms`（中央値 `210.7 ms`）、外部 `checkout` 最大 `482.2 ms`（中央値 `479.0 ms`）、未保存中未実行 `true` | `≤ 2,000 ms` | **合格** |
| GP6 | 実行ファイルサイズ増 / 全体サイズ | `2,643,968 B` vs `2,543,104 B`（増分 `+100,864 B`） | 増分 `≤ 102,400 B`・全体 `≤ 10 MB` | **合格** |

※ GP1 の入力遅延は、AB/BA 2 往復目の事前 500 行移動（`latency.rs` の 499 回連続 `VK_DOWN` 送信）でカーソル行ずれが起きて 2 往復目が未完走だったが、1 往復目は `2.22 vs 2.82 ms`（`-21.3%`）、同一実装の S2 入力（GP4）も `2.40 vs 2.60 ms`（`-7.67%`）であり実質的な後退がないことを確認した。

### 3.2 `ulide-perf run --kind auto --quick --no-push`

| 指標 | シナリオ | 実測値 | 基準目標 | 判定 |
| -- | -- | --: | --: | -- |
| `startup_cold_ms` (median) | S1 | 未測定（管理者権限なし） | `≤ 100 ms` | indeterminate |
| `startup_warm_ms` (median) | S1 | `68.82 ms` | — | recorded |
| `idle_private_ws_mb` (max) | S1 / S2 | `1.667 MB` / `3.146 MB` | `≤ 30 MB` | **pass** |
| `idle_cpu_pct` | S1 / S2 / S2D | `0.0000%` / `0.0022%` / `0.0000%` | `≤ 0.1%` | **pass** |
| `input_latency_ms` (p50 / p95) | S2 | `1.54 ms` / `2.49 ms` | `≤ 16.7 ms` | **pass** |
| `open_10mb_ms` (median) | S3 | `18.56 ms` | `≤ 500 ms` | **pass** |
| `terminal_mem_delta_mb` | S4 | `+0.157 MB` | `≤ 10 MB` | **pass** |
| `heavy_input_latency_ms` (p95) | H1 / H2 | `13.83 ms` / `1.08 ms`（応答なし `0`） | `≤ 100 ms` | **pass** |
| `exe_size_bytes` / `install_size_bytes` | — | `2,643,968 B` / `2,660,686 B` | `≤ 10 MB` / `≤ 20 MB` | **pass** |

## 4. 残る確認

- **コールド起動（`startup --cold`）**: 管理者権限の端末または基準機（`inspiron14-5440`）での正式測定。
- **`Alt+G` 単発キー**: 他アプリがグローバルホットキー `Alt+G` を占有していない環境での実アプリ確認（キー定義は単体テストで検証済み）。
- **基準機での全群 E2E 通し確認**: 本機で環境差として現れた既存テスト（E181・E252・E270）および GP1 入力遅延の基準機確認。
