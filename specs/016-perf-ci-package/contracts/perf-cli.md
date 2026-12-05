# Contract: `ulide-perf` の追加サブコマンド（単位 #15）

既存のサブコマンドの引数・出力・終了コードは変えない（項目の追加だけ：§4）。終了コードの約束は既存と同じ：0＝合格、1＝不合格あり、2＝測定できなかった。

## 1. `run`（FNC-037、M-037 §4.6）

```text
ulide-perf run [--kind auto|formal|soak] [--exe <ulide.exe>] [--package <dir>] [--config <perf-runner.toml>]
               [--records <remote>] [--no-push] [--push] [--quick] [--minutes <n>] [--baseline-file <jsonl>]
               [--out <file>]
```

| 引数 | 既定 | 説明 |
| -- | -- | -- |
| `--kind` | `auto` | `auto`／`formal`：L1 以外の全シナリオ。`soak`：L1 だけ |
| `--exe` | `target/release/ulide.exe` | 測る IDE |
| `--package` | `target/package` | 展開済みの配布物（`install_size_bytes`）。無ければその指標を失敗に数える |
| `--config` | なし | 測定機の設定（data-model §1.7） |
| `--records` | `origin` | 送信先（リモート名か bare リポジトリのパス） |
| `--no-push`／`--push` | CI（`GITHUB_ACTIONS=true`）なら送信、それ以外は送信しない | 送信の有無を明示する |
| `--quick` | なし | 試行数を減らす（起動 5 回、入力 30 標本、開く 5 回）。記録に `quick: true`（基準値にできない：A-013） |
| `--minutes` | 480 | `--kind soak` の時間 |
| `--baseline-file` | なし | 試験用：記録のブランチの代わりにこのファイルから基準値を選ぶ（追記はしない） |
| `--out` | なし | 作った記録の行をこのファイルにも書く（成果物用） |

**処理**：環境の収集 → サイズ → シナリオ（R-02 の表の順：S1 → S2 → S2D → S3 → S4 → H1 → H2）→ 判定（基準値は記録のブランチを `git fetch` して選ぶ。取れなければ基準値なし）→ 回帰の再測定（`regression` の指標のシナリオだけ 1 回測り直し、2 回続けて超えたときだけ `regression`：2026-12-04 PO）→ RPT-001 → 追記。

**出力**：標準出力の最後の行に記録の 1 行（TBL-005）。RPT-001 は `GITHUB_STEP_SUMMARY` があればそこへ追記、無ければ標準エラーへ。子のサブコマンドの標準エラーはそのまま流す。

**終了コード**：全体が `pass` で追記に成功 → 0。`over_budget`／`regression`／`indeterminate` → 1。追記の失敗（検査の失敗・3 回の送信失敗）・環境の収集の失敗・`--exe` が無い → 2（行は `target/ulide-perf/perf-record.jsonl` に残す）。

## 2. `append`（FNC-038、M-038 §4.7）

```text
ulide-perf append baseline   --source <MR-id>[,<MR-id>...] --machine <id> --reason <text> [--records <remote>] [--no-push]
ulide-perf append correction --target <id> --reason <text> [--records <remote>] [--no-push]
ulide-perf append raw <file>                                [--records <remote>] [--no-push]
```

- `baseline`：記録に `--source` のどの measurement もあり、`verdict.overall = pass`、`quick` でなく、無効化されていないこと（data-model §1.5）。同じ id を 2 度書くのも不可。違えば終了コード 1 で何もしない。2 つ以上なら `source_ids` に書き、基準値は指標ごとの中央値（標準は時間をおいた 3 回の正式測定：2026/12/05 PO）。
- `correction`：`reason` が空なら 1。`target_id` が記録に無ければ 1。
- `raw <file>`：ファイルの各行（空行を除く）を順に追記する。各行は JSON として解析でき、`type` と `id` を持つこと。
- `append` の既定は送信する（PO の手作業。`--no-push` で手元のコミットまで）。
- `reason` は 512 文字以内。

## 3. `soak`（BAT-005、M-037 §4.2 L1）

```text
ulide-perf soak [--minutes 480] [--exe <path>]
```

開始時の値は慣らしの 3 周の後に取る（A-024）。慣らしで失敗したら 2。

出力：`{"kind":"soak","minutes":M,"cycles":C,"start_pws_mb":a,"end_pws_mb":b,"ratio":r,"failures":f,"pass":…}`（MB ＝ 10^6）。比 ≤ 1.10 かつ失敗 0 で 0、それ以外 1、起動できなければ 2。

## 4. 既存のサブコマンドへの追加

| サブコマンド | 追加 | 内容 |
| -- | -- | -- |
| `startup` | `--cold` | 各試行の前にスタンバイリストを破棄する（R-03）。`--rammap` と同時は不可。権限が無ければ 2 |
| `idle` | `--s2d` | S2 ＋ 1 文字入力 → 6 秒 → 測定（S2D）。出力の `workspace` は `"s2d"` |
| `idle` | （出力） | S1 でも `gpu_dedicated_mb`・`gpu_shared_mb` を出す。全モードで `total_ws_mb`（IDE ＋ 子孫の PWS、MiB）を足す |
| `termperf` | （出力） | TM4 に `s4_total_mb`（IDE ＋ 子孫の PWS、MiB）、TM2 に `h2_input_p50_ms`・`h2_input_max_ms` を足す（A-019） |
| `termperf` | `--exe <path>` | 測る IDE（run の子として呼ぶため。A-019） |
| `latency --s2` | （出力） | `input_latency_ms{p50,p95,max}`・`input_latency_e2e_ms{p50,p95}`・`failures` を足す（A-019） |

## 5. RPT-001（TBL-005 §4）

```markdown
## 性能測定結果: <overall>（<commit 先頭 7 桁>、<machine_id>）
| 指標 | シナリオ | 値 | 基準目標 | 基準値 | 変化率 | 判定 |
| -- | -- | --: | --: | --: | --: | -- |
| startup_cold_ms (median) | S1 | 61.2 | 100 | 59.8 | +2.3% | pass |
```

値の列は「判定に使う値」（記録のみの指標は median・max・value のうち有るもの）。失敗があれば値の後に `（失敗 f/n）`。最後に `記録: <id>（<送信の結果>）`。

## 6. 単体テスト（NFR-019：BRL-018）

| ID | 内容 |
| -- | -- |
| V01 | 記録のみの指標 → `recorded` |
| V02 | failures ≥ 1 → `indeterminate` |
| V03 | 時間系で p95 > median × 2 → `indeterminate`（= 2 倍ちょうどは対象外）。H1 の `heavy_input_latency_ms` は対象外（失敗・欠けは判定不能のまま、H2 は対象：2026-12-04 PO） |
| V04 | 判定値 ＞ budget → `over_budget`（= budget は pass） |
| V05 | `not_responding_count` が 1 → `over_budget` |
| V06 | median が基準値から +10% 超 → `regression`（+10% ちょうどは pass） |
| V07 | p95 だけが +10% 超 → 標本 100 以上なら `regression`、100 未満（起動・開くの 20 回）と H1（`SPREAD_EXEMPT`）なら `pass`（2026/12/05 PO） |
| V08 | 値系の +10% 超 → `regression` |
| V09 | 基準値なし → pass、`baseline`・`delta_pct` は null |
| V10 | 基準値 0 → 回帰の判定なし |
| V11 | 判定値が無い（時間系の median が None）→ `indeterminate` |
| V12 | overall：最悪を選ぶ、`recorded` は無視、空は `indeterminate` |
| V13 | stats：奇数・偶数の中央値、p95 の最近傍順位、小数 3 桁 |
| V14 | delta_pct は時間系で median から、小数 1 桁 |
| V15 | 回帰の再測定：1 回目・2 回目とも回帰 → 回帰、2 回目が合格 → 合格、2 回目だけ回帰 → 1 回目のまま、2 回目が判定不能・超過 → その結果 |
| B01〜B06 | select_baseline：最新、機械違いを無視、source の無効化で 1 つ前、baseline 行自体の無効化、壊れた行を飛ばす、複数の測定（`source_ids`）は指標ごとの中央値で 1 つでも無効化なら 1 つ前 |
| R01〜R06 | 記録の行：ID の形式、ts の形式、1 行 64 KiB 超で失敗、JSON の往復（自前の解析器で読める）、RPT-001 の表、`quick` |
| A01〜A05 | 追記のみの検査：末尾が LF でない、既存部分の変化、正常、空ファイル、ブランチなし（一時的な git リポジトリで） |
| J01〜J06 | json.rs：各型、エスケープ・サロゲート、入れ子の上限、不正な入力で panic しない |
