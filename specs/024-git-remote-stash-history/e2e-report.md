# E2E・性能の記録：Git のリモート同期・Stash・ファイル履歴（単位 #24）

| 項目 | 内容 |
| -- | -- |
| 実施日 | 2026-12-18 |
| 対象 | `target\release\ulide.exe` 2,704,384 B（`feature/024-git-remote-stash-history`） |
| 比較の相手 | 単位 #23 完了時点の Release ビルド 2,593,792 B（`target\ulide-perf\baseline-unit24-ulide.exe`、`main` `7b58d26`） |
| 環境 | 開発機（基準機ではない）：`RYUNOSUKENOWIND`、32,509 MB RAM、Windows 11 10.0.26300.10251、1920x1080@144 Hz 100%、12 論理 CPU、`dwrite_gdi` |

## 1. 結果のまとめ

- `cargo xtask ci`：**全 9 段合格**（`fmt` / `clippy` / `test` / `scan` 199 ファイル 0 件 / `deps-direction` 7 crate 0 件 / `decisions` 0 件 / `audit` 助言 0 件 / `build` / `package-check`）。
- `ulide-perf e2e --only git`：**52/52 合格**（既存 E359〜E398 全 40 件＋新規 E399〜E410 全 12 件）。
- `ulide-perf e2e`（全群）：**393/393 合格**（初回全群 0 失敗、`terminal` E263・`git` 52/52 を含む全件パス）。
- `ulide-perf gitperf --baseline target\ulide-perf\baseline-unit24-ulide.exe`：**GP1〜GP6 全 6 項目合格**（exe `2,704,384 B`、ベースライン比 **`+110,592 B` = `+108.0 KiB`** ≤ 上限 `120 KiB`、全体 `2.70 MB` ≪ `10 MB`）。
- `ulide-perf run --kind auto --quick --no-push`：予算超過・回帰 **0 件**（管理者権限が必要なコールド起動を除く全指標が基準目標以内）。
- 事前品質チェック（`quality-preflight`）関連ゲート確認：
  - `ulide-perf soak --minutes 3`：**PASS**（35 cycles、PWS `3.77 -> 3.76 MB`、比 `0.997 ≤ 1.10`、失敗 0、`INC-20261204-001`）。
  - `ulide-perf termperf --only tm6,tm7`：**PASS**（TM6 色付き `2.20 MB ≤ 3`、1 文字色 `5.15 MB ≤ 12`、閉じた後 `+0.07 MB ≤ +0.5`、`INC-20261203-003`；TM7 エディタ対照 `+0.28 MB ≤ +0.5`、ターミナル `-0.13 MB`、kill ×100 クラッシュ 0・入力落ち 0、`INC-20261204-001`）。
  - `e2e` の E263（`ping` 中の `Ctrl+C`）：**PASS**（`INC-20261203-001`）。

### 実装中に発見・対処した点

| 項目 | 原因 | 対処 |
| -- | -- | -- |
| E408 非 Git フォルダの `runner_calls` 検証 | 非 Git ワークスペース開始時に初期判定 `git rev-parse` が 1 回だけ走る（`runner_calls == 1`）仕様に対し、テストが `== 0` を期待していた | 初期判定完了時の `before_calls` を記録し、`Ctrl+Alt+H` 実行後も `runner_calls == before_calls`（追加呼び出し 0）であることを検証するよう修正 → 52/52 合格 |

## 2. E2E（新規 E399〜E410、および既存 E359〜E398 全 52/52 合格）

| ID | 結果 | 確かめた値 |
| -- | -- | -- |
| E359〜E398 | PASS (40/40) | 単位 #21（16 件）・単位 #22（12 件）・単位 #23（12 件）全 40 シナリオ回帰なし |
| E399 | PASS | アイドル 1000 ms 中 `remote_ops=0, behind=0`（未要求通信 0）；`Alt+G F`（フェッチ）→ `I-424`、`remote_ops=1, behind=1`（`41 ms`） |
| E400 | PASS | `Alt+G I`（早送りプル）→ `remote_ops=1, behind=0`、仮想差分タブ自動クローズ（`163 ms`）、`a.txt` 自動再読込ハッシュ一致、HEAD 一致 |
| E401 | PASS | `Alt+G O`（プッシュ）→ `I-426`、`remote_ops=1, ahead=0`（`41 ms`）、実 bare リモート HEAD 一致 |
| E402 | PASS | Detached HEAD の Pull/Push → `I-427`；初期コミット前 Push → `I-428`；分岐 Pull → `E-407`（HEAD・ファイルハッシュ非破壊）；上流未設定 Push → `E-407` |
| E403 | PASS | `Alt+G T` → メッセージ入力＋`Enter` → `I-429`、`stash_ops=1`、`dirty=0`（`41 ms`）、実 `git stash list` 1 件確認 |
| E404 | PASS | 絞り込み `2 -> 1`；`Enter` 適用（`I-430`, `41 ms`, Stash 2 件保持）；`Shift+Enter` ポップ（`I-431`, `41 ms`, Stash 1 件、ハッシュ一致） |
| E405 | PASS | `Delete` → `C-012` `Esc` キャンセル（Stash 1 件保持、`ops=0`）；再実行 `Alt+D` 承認 → `I-432`、`ops=1`、Stash 0 件 |
| E406 | PASS | 未追跡のみリポジトリ：`can_save=false`、`Enter` 無視；競合 Apply → `E-408`、`ops=0`、Stash 1 件保持、ローカルファイルハッシュ維持 |
| E407 | PASS | `Ctrl+Alt+H` → 読み取り専用履歴タブ（`0 ms`）、再実行で重複防止（タブ数 2 維持）；1 行目 `Enter` → `I-435`；4 行目 `Enter` → コミット差分（`0 ms`, `hunks=1`）、`Alt+F5` でハンク移動 |
| E408 | PASS | 未追跡ファイル → `I-433`（追加タブ 0）；無題タブ → `I-433`（追加タブ 0）；非 Git フォルダ → `I-404`（追加 `runner_calls` 0） |
| E409 | PASS | 6 行目から `Ctrl+Alt+B` → 読み取り専用 Blame タブが開き 6 行目へ自動移動（`0 ms`）；未コミット行 `Enter` → `I-435`；コミット済み 2 行目 `Enter` → コミット差分（`41 ms`）；未追跡 → `I-434` |
| E410 | PASS | ダークテーマ `StashPicker` 描画（`bg 23971, ink 545`）；ワークスペース切替で履歴タブ・`StashPicker` 自動閉鎖（`87 ms`）；SCR-019 非波及（`runner_calls=0`）；終了 4 秒後残存プロセス 0 |

## 3. 性能

### 3.1 `ulide-perf gitperf`（GP1〜GP6、`baseline-unit24-ulide.exe` 比較）

| 項目 | 測定内容 | 実測値 | 目標／上限 | 判定 |
| -- | -- | --: | --: | -- |
| GP1（起動） | 非 Git 起動中央値（10 往復） | `34.05 ms`（変更前 `36.25 ms`, `-6.08%`） | `+10%` 以内 | **合格** |
| GP1（起動時未実行） | 起動時 `git.runner_calls` / `active` | `0` / `false` | `0` / `false` | **合格** |
| GP1（アイドル） | 非 Git アイドル PWS 最大 / CPU | `1.58 MB`（変更前 `1.59 MB`, `-0.62%`） / `0.0011%` | `+10%` 以内 / `≤ 0.1%` | **合格** |
| GP1（入力遅延） | 非 Git 1,000 行入力 p95（AB/BA 2 往復） | `2.61 ms`（変更前 `2.38 ms`, `+9.85%`） | `≤ 16.7 ms`・`+10%` 以内 | **合格** |
| GP2 | S2 相当 Git vs 非 Git アイドル PWS 最大 | `2.96 MB` vs `2.96 MB`（差 `+0.01 MB`） | 増分 `≤ +1.0 MB` | **合格** |
| GP3 | 変更あり Git 60 秒アイドル CPU / 画面更新 / 放置中更新 | `0.0000%` / `0 回` / `refreshes +0, runner_calls +0` | `≤ 0.1%` / `0 回` | **合格** |
| GP4 | 変更済み `src/big.rs` 500 行目入力遅延（100 標本） | p50 `0.85 ms` / p95 `2.70 ms`（変更前 `2.91 ms`, `-7.40%`、失敗 0） | `≤ 16.7 ms`・`+10%` 以内 | **合格** |
| GP5 | 自動更新遅延（各 5 回） | 保存後 最大 `463.12 ms`（中央値 `431.16 ms`）、外部 `checkout` 最大 `473.03 ms`（中央値 `453.82 ms`）、未保存中未実行 `true` | `≤ 2,000 ms` | **合格** |
| GP6 | 実行ファイルサイズ増 / 全体サイズ | `2,704,384 B` vs `2,593,792 B`（増分 **`+110,592 B` = `+108.0 KiB`**） | 増分 `≤ 120 KiB`（`122,880 B`）・全体 `≤ 10 MB` | **合格** |

### 3.2 `ulide-perf run --kind auto --quick --no-push`

| 指標 | シナリオ | 実測値 | 基準目標 | 判定 |
| -- | -- | --: | --: | -- |
| `startup_cold_ms` (median) | S1 | 未測定（管理者権限なし） | `≤ 100 ms` | indeterminate |
| `startup_warm_ms` (median) | S1 | `35.63 ms` | — | recorded |
| `idle_private_ws_mb` (max) | S1 / S2 | `1.636 MB` / `3.146 MB` | `≤ 30 MB` | **pass** |
| `idle_cpu_pct` | S1 / S2 / S2D | `0.0000%` / `0.0000%` / `0.0000%` | `≤ 0.1%` | **pass** |
| `input_latency_ms` (p50 / p95) | S2 | `0.79 ms` / `2.85 ms`（30 標本、100 標本の GP1 `2.61 ms`・GP4 `2.70 ms` とも PASS） | `≤ 16.7 ms` | 予算内（※） |
| `open_10mb_ms` (median) | S3 | `96.01 ms` | `≤ 500 ms` | **pass** |
| `terminal_mem_delta_mb` | S4 | `+0.115 MB` | `≤ 10 MB` | **pass** |
| `heavy_input_latency_ms` (p95) | H1 / H2 | `4.01 ms` / `0.78 ms`（応答なし `0`） | `≤ 100 ms` | **pass** |
| `exe_size_bytes` / `install_size_bytes` | — | `2,704,384 B` / `2,721,123 B` | `≤ 10 MB` / `≤ 20 MB` | **pass** |

※ `quick` の 30 標本 S2 入力遅延は p50 `0.79 ms` と非常に速いため V03 ばらつき規則（`p95 > median × 2`）により `indeterminate` 表記となったが、p95 `2.85 ms` は予算 `16.7 ms` の約 1/6 であり、100 標本の GP1（`2.61 ms`）・GP4（`2.70 ms`）とも PASS している。

## 4. 残る確認

- **コールド起動（`startup --cold`）**: 管理者権限の端末または基準機（`inspiron14-5440`）での正式測定。
- **仮置き承認**: `specs/024-git-remote-stash-history/assumptions.md`（A-001〜A-005）の PR レビューでの確認。
