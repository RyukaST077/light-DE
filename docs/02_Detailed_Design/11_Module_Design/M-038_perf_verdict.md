# M-038 perf_verdict

← FNC-037、FNC-038、RPT-001、RPT-002、BAT-001、BAT-005、IF-006、TBL-005、FR-070、FR-071、BRL-018、SOD-002、SOD-003、ASM-051、ASM-052、AC-085 ／ データ → [TBL-005](../06_Data_Design/TBL-005_measurement_record.md) §2、§4 ／ IF → [IF-006](../08_Interface_Design/IF-006_測定記録の追記.md) ／ → M-037、M-039

## 1. 概要
M-037 の測定値から統計値を求め、BRL-018 で指標ごと・全体の判定を出し、測定記録（TBL-005、RPT-002 の正本）を作って IF-006 の手順で `perf-records` ブランチへ追記する。RPT-001（測定結果サマリ）を GitHub Actions のジョブサマリーに出す。PO の基準値・訂正の追記（`append` サブコマンド）も担う。

## 2. パッケージ/配置
- **Package**: `ulide-perf`
- **File**: `crates/perf/src/verdict.rs`（統計・判定）、`crates/perf/src/record.rs`（JSON 行の作成・追記・RPT-001）

## 3. 依存関係
- `serde_json`（開発用のみ）
- `git`（外部コマンド、`std::process::Command`）
- M-037：`RawMetric`

## 4. 公開メソッド/関数定義
### 4.1 `stats`
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| samples | `&[f64]` | 〇 | 標本 |

- 返り値 `Stats { median, p95, max, mean }`（小数 3 桁に丸める）。
- 中央値：昇順に並べ、奇数は中央、偶数は中央 2 つの平均。p95：最近傍順位法（順位 ＝ `ceil(0.95 × n)`）（仮置き M-58: 標本数 20〜100 で補間の流儀による差を避け、実測値のどれかを返す）。

### 4.2 `judge_metric`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| def | `&MetricDef` | 〇 | TBL-005 §2.6 の定義（判定に使う値・基準目標・時間系か） |
| raw | `&RawMetric` | 〇 | 測定値 |
| baseline | `Option<&Metric>` | - | 基準値の行の同じ指標・シナリオ |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `Metric` | TBL-005 §2.5 の要素（`result`・`budget`・`baseline`・`delta_pct` を含む） |

#### 処理フロー（BRL-018、TBL-005 §4 の順）
1. 記録のみの指標（`budget` が null）→ `recorded`。
2. `failures ≥ 1`、または時間系で `p95 > median × 2` → `indeterminate`。p95 の条件は（指標, シナリオ）が `SPREAD_EXEMPT`（`heavy_input_latency_ms`, H1）なら適用しない（ASM-052 の例外、2026/12/04 PO）。median・p95 の欠けは判定不能のまま。
3. 判定に使う値（median／p95／max／value：TBL-005 §2.6）が基準目標を超える → `over_budget`（`not_responding_count` は 0 を超えたら）。
4. 基準値があり、`(値 − 基準値) / 基準値 > 0.10`（時間系は median と p95 の両方で調べ、どちらかが超えたら。p95 は `n ≥ 100`（`P95_REGRESSION_MIN_N`）かつ `SPREAD_EXEMPT` でないときだけ使い、起動・開く（20 回）と H1 は median だけ：2026/12/05 PO）→ `regression`（回帰になった指標のシナリオは M-037 §4.6 で 1 回測り直し、`confirm_regression` で 2 回続けて超えたときだけ `regression` にする：2026/12/04 PO）。基準値が 0 の指標は回帰の判定をしない（仮置き M-59: 0 での割り算を避ける。0 が基準の指標（応答なし回数）は手順 3 で判定済み）。
5. それ以外 → `pass`。
- `delta_pct` ＝ `(値 − 基準値) / 基準値 × 100`（小数 1 桁、時間系は median で計算）。

### 4.3 `overall`
- 指標の結果のうち最も悪いもの（`indeterminate` ＞ `over_budget` ＞ `regression` ＞ `pass`。`recorded` は除く）。

### 4.4 `select_baseline`
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| lines | `&[Record]` | 〇 | `records/measurements.jsonl` の全行 |
| machine_id | `&str` | 〇 | 測定機 |

1. `type=baseline` かつ同じ `machine_id` の行を `ts` の新しい順に見る。
2. その `source_id`（`source_ids` があればそのどれか）の測定行が無いか `correction(invalidate)` の対象なら次（1 つ前）へ（TBL-005 §4）。
3. 見つかった基準値の測定行の指標を返す。`source_ids` が複数なら（metric, scenario）ごとに各値の中央値（無ければ `None`、`verdict.baseline_id` は null）。

### 4.5 `judge_and_record`
1. `git fetch` 後の最新の `records/measurements.jsonl` を読み、§4.4 で基準値を選ぶ。
2. 各 `RawMetric` を §4.2 で判定し、§4.3 で全体の判定を出す。
3. `measurement` 行を作る（`id` ＝ `MR-<yyyyMMddTHHmmssZ>-<乱数 8 桁>`、`recorded_by` ＝ `auto`（`formal` は `po`））。1 行 64 KiB を超えたら失敗。
4. RPT-001 を作り、環境変数 `GITHUB_STEP_SUMMARY` のファイルへ追記する（TBL-005 §4 の Markdown。無ければ標準出力）。
5. §4.6 で追記する。
6. 終了コード：`pass`＝0、`regression`／`over_budget`＝1（ジョブを失敗にして PO に知らせる：EX-029、EX-030）、`indeterminate`＝1（再測定：EX-031）。

### 4.6 `append`（IF-006 §3 の手順）
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| line | `&str` | 〇 | 追記する 1 行（改行なし） |

1. `git fetch origin perf-records`（無ければ orphan ブランチを作る）→ `git worktree add --detach <tmp> origin/perf-records`。
2. 既存の `records/measurements.jsonl` のバイト列と SHA-256 を保持。末尾が LF でなければ中止。
3. 末尾に `line + "\n"` を追加。先頭から既存の長さまでのバイト列が保持したものと一致することを確認（追記のみの検査：AC-085）。
4. `git commit`（対象はこのファイルだけ）→ `git push origin HEAD:perf-records`（60 秒）。non-fast-forward なら 1 から最大 3 回やり直す（仮置き I-15）。
5. worktree を削除。3 回失敗、または検査失敗の場合は、行を `perf-record.jsonl` としてジョブの成果物に出力して終了コード 2。
- リポジトリ未作成（`origin` が無い）の間は手順 4 の push を行わない（IF-006 §5）。

### 4.7 `append` サブコマンド（PO 用）
- `ulide-perf append baseline --source <MR-id>[,<MR-id>...] --machine <id> --reason <文>`：どの行も存在し `verdict.overall=pass` であることを確認してから baseline 行を追記（BRL-018 C4、SOD-002）。2 つ以上なら `source_ids` に書く。標準は時間をおいた 3 回の正式測定（ASM-051、2026/12/05 PO）。
- `ulide-perf append correction --target <id> --reason <文>`：`reason` 必須（SOD-003）。
- `ulide-perf append raw <file>`：成果物に残った行の手動追記（IF-006 §5）。`xtask perf append` から呼ぶ（M-039）。

## 5. 内部構造
```rust
pub enum Result_ { Pass, OverBudget, Regression, Indeterminate, Recorded }
pub struct MetricDef { pub metric: &'static str, pub value_of: ValueOf, pub budget: Option<f64>, pub time_based: bool }
pub enum ValueOf { Median, P95, Max, Value }
pub static METRICS: [MetricDef; 16] = [ /* TBL-005 §2.6 の 16 行 */ ];
pub struct Metric { pub metric: String, pub scenario: String, pub unit: Unit, pub n: u32, pub failures: u32,
                    pub median: Option<f64>, pub p95: Option<f64>, pub max: Option<f64>, pub value: Option<f64>,
                    pub result: Result_, pub budget: Option<f64>, pub baseline: Option<f64>, pub delta_pct: Option<f64> }
```

## 6. エラーハンドリング
- 既存行の解析失敗：その行を飛ばして基準値の選択を続け、ジョブのログに警告を出す（記録の正本は変更しない）。
- 追記のみの検査の失敗・push の失敗：§4.6 の 5。
- 判定の単体テスト：BRL-018 の各条件列（`indeterminate`（失敗・ばらつき）、`over_budget`、`regression`（median・p95 それぞれ）、`pass`、基準値なし、基準値 0）を 1 列 1 テストで用意する（NFR-019）。

## 7. 実装の注記（単位 #15：specs/016-perf-ci-package）
- §3：`serde_json` は使わず、自前の小さな JSON の読み取り（`crates/perf/src/json.rs`。`xtask` と共有）で記録の行を読む（R-06、A-016）。
- §5：指標の表は `soak_mem_ratio` を含めて 17 行（`[MetricDef; 17]`）。`not_responding_count` の単位は `count`（TBL-005 §2.5 に追記）。
- §4.5：記録に `quick`（試行数を減らした手元の確認用の測定。基準値に指定できない：A-013）を足す。手元の実行は既定で送信しない（CI の `GITHUB_ACTIONS=true` のときだけ送信：A-004）。`--records <remote>`・`--no-push`・`--push`・`--baseline-file` を足す（contracts/perf-cli.md §1）。
- §4.6：worktree は `target/ulide-perf/` の下の一時フォルダ。送信しないときはローカルの `perf-records` ブランチを進める（次の追記がつながるように）。
- 判定の単体テスト：V01〜V15（V15：回帰の再測定の選び方）、基準値の選択 B01〜B06（B06：複数の測定の中央値）、記録の行 R01〜R06、追記のみの検査 A01〜A05（contracts/perf-cli.md §6）。
- 2026/12/05 PO 判断（ASM-051 の補足）：時間系の回帰で p95 を使うのは `n ≥ 100`（`P95_REGRESSION_MIN_N`）のときだけ（20 回の p95 は 2 番目に遅い値で、外れ値 1 つで +20% 動いた）。基準値は `append baseline --source` に時間をおいた 3 回の正式測定を並べ、指標ごとの中央値にする（`select_baseline`）。
