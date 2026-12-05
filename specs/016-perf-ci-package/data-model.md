# Data Model: 性能の自動測定・CI 品質ゲート・配布パッケージ

正本は TBL-005（測定記録）、TBL-006（判定記録）、TBL-007（第三者ライセンス一覧）。ここでは実装上の型と検証規則だけを書く。

## 1. 測定（`ulide-perf`）

### 1.1 `MetricDef`（`verdict.rs`、16 行の静的表：TBL-005 §2.6）

| metric | unit | value_of | budget | time_based |
| -- | -- | -- | -- | -- |
| startup_cold_ms | ms | Median | 100 | ✓ |
| startup_warm_ms | ms | Median | — | ✓ |
| idle_private_ws_mb | mb | Max | 30 | |
| idle_commit_mb | mb | Max | — | |
| gpu_mem_mb | mb | Max | — | |
| exe_size_bytes | bytes | Value | 10,000,000 | |
| idle_cpu_pct | pct | Value | 0.1 | |
| input_latency_ms | ms | P95 | 16.7 | ✓ |
| input_latency_e2e_ms | ms | P95 | — | ✓ |
| install_size_bytes | bytes | Value | 20,000,000 | |
| open_10mb_ms | ms | Median | 500 | ✓ |
| terminal_mem_delta_mb | mb | Value | 10 | |
| shell_mem_mb | mb | Value | — | |
| heavy_input_latency_ms | ms | P95 | 100 | ✓ |
| not_responding_count | count | Value | 0 | |
| total_mem_mb | mb | Max | — | |
| soak_mem_ratio | ratio | Value | 1.10 | |

（17 行目の `not_responding_count` の単位は TBL-005 §2.5 の列挙に無いため `count` を足す。TBL-005 に注記する。表は 17 行：M-038 §5 の `[MetricDef; 16]` は `soak_mem_ratio` を含めて 17 の誤記として扱い、M-038 に注記する。）

### 1.2 `RawMetric`（harness → verdict）

| 項目 | 型 | 規則 |
| -- | -- | -- |
| metric | `&'static str` | `METRICS` にあること |
| scenario | `&'static str` | `S1`・`S2`・`S2D`・`S3`・`S4`・`H1`・`H2`・`L1`・`-` |
| n | u32 | ≥ 1。時間系は既定 ≥ 20（`--quick` のときは少ない：A-013） |
| failures | u32 | 0..=n |
| median / p95 / max | `Option<f64>` | 時間系は median・p95 が必須（無ければ判定不能） |
| value | `Option<f64>` | 値系 |

### 1.3 `Metric`（判定後、TBL-005 §2.5）

RawMetric の項目に `result`（`pass`／`over_budget`／`regression`／`indeterminate`／`recorded`）、`budget`、`baseline`、`delta_pct` を加える。
数値は小数 3 桁（`delta_pct` は 1 桁）。

### 1.4 判定（`judge_metric`、BRL-018）

```
budget なし                               → recorded（baseline・delta_pct は記録する）
failures ≥ 1 / 判定値なし / 時間系で p95 > median×2 → indeterminate
判定値 > budget（not_responding_count は > 0）        → over_budget
baseline あり・≠0 で (v−b)/b > 0.10（時間系は median と p95 のどちらか。p95 は n ≥ 100 で、H1 でないときだけ） → regression
それ以外                                   → pass
```

`overall`：`recorded` を除いた最悪（indeterminate ＞ over_budget ＞ regression ＞ pass）。指標が 1 つも無ければ indeterminate。

### 1.5 記録の行（TBL-005 §2.1〜2.4）

- `measurement`：`schema_version`・`type`・`id`（`MR-…`）・`ts`・`recorded_by`（`auto`、`formal` は `po`）・`kind`・`app_version`・`commit`・`env{…}`・`build{…}`・`metrics[]`・`verdict{overall, baseline_id}`、加えて `quick`（真偽。試行数を減らしたとき `true`：A-013。TBL-005 に注記）。
- `baseline`：`source_id`・`machine_id`・`reason`（≤ 512 文字）、2 つ以上の測定から作るときは `source_ids`（先頭が `source_id`）。追記の前に「`source_id` の measurement があり、`verdict.overall = pass`、`quick` でない、無効化されていない」を確かめる。
- `correction`：`target_id`（既存の id）・`action = invalidate`・`reason`（必須、≤ 512 文字）。
- 1 行 ≤ 64 KiB、UTF-8、改行 LF。ID は `<種別>-<yyyyMMddTHHmmssZ>-<8 桁 16 進>`。

### 1.6 基準値の選択（`select_baseline`）

1. 解析できない行は飛ばして警告。
2. `type=baseline` かつ `machine_id` が同じ行を `ts` の新しい順に。
3. その `source_id`（`source_ids` があればそのどれか）が `correction(invalidate)` の `target_id` なら次へ。baseline 行そのものが無効化されていても次へ。
4. 見つかった baseline の id と、`source_id` の measurement 行の `metrics` を返す（`source_ids` が複数なら metric・scenario ごとに各値の中央値）。比べるときは `metric` と `scenario` の組で引く。

### 1.7 測定機の設定（`perf-runner.toml`、リポジトリ外）

```toml
machine_id = "perf-runner-01"   # ≤ 64 文字
is_reference = false
storage = "NVMe SSD"
```

無ければ `machine_id` ＝ 環境変数 `COMPUTERNAME`、`is_reference = false`、`storage = "unknown"`。

## 2. 品質ゲート（`xtask`）

### 2.1 `StepResult`

`name`（`fmt`・`clippy`・`test`・`scan`・`deps-direction`・`decisions`・`audit`・`build`・`package-check`）、`status`（`ok`／`fail`／`skip`／`error`）、`summary`（1 行）。全体の終了コード：fail が 1 つでもあれば 1、それ以外で error（外部ツール無し等）があれば 2、全部 ok／skip なら 0。CI では `GITHUB_STEP_SUMMARY` に表で追記。

### 2.2 ソース検査の規則（`xtask/scan-rules.toml`）

| id | 照合 | 対象 | 例外（ファイル） |
| -- | -- | -- | -- |
| `unsafe-code` | 識別子 `unsafe` | `crates/**/*.rs` | `crates/platform-win32/**`・`crates/perf/**`・`crates/term/tests/vt23_memory.rs` |
| `forbid-unsafe` | crate の入口（`src/lib.rs`／`src/main.rs`）に `#![forbid(unsafe_code)]` | 上の例外以外の crate | — |
| `registry-write` | 前方一致 `RegSet`・`RegCreate`・`RegDelete`・`RegRename`・`RegCopy`・`RegLoad`・`RegSave`・`RegReplace`・`RegRestore`・`RegUnload`・`RegFlush`・`SHSetValue`・`SHDeleteKey`・`SHRegSet` | `crates/**/*.rs`（perf を除く：測定ツールの設定の書き換えは無いが、配布物外のため対象外） | — |
| `process-exec` | 前方一致 `ShellExecute`・`CreateProcess`、完全一致 `WinExec` | 同上 | `crates/platform-win32/src/pty.rs` |
| `network` | パス `std::net`、前方一致 `WSAStartup`・`WinHttp`・`InternetOpen`・`InternetConnect`・`URLDownloadToFile` | 同上 | — |
| `net-features` | `Cargo.toml` の文字列 `Win32_Networking_`（前方一致）・`Win32_System_Com_Urlmon` | `crates/*/Cargo.toml`、ルートの `Cargo.toml` | — |

出力：`<path>:<line>: <rule-id> <識別子>`。

### 2.3 依存方向の禁止辺（00_Module_Common §3）

`ulide-core`／`ulide-term` → `ulide-ui`・`ulide-platform-win32`・`ulide-app`、`ulide-ui` → `ulide-platform-win32`・`ulide-app`、`ulide-platform` → workspace の他の crate、`ulide-core`／`ulide-term` → `windows`。

### 2.4 判定記録（TBL-006）

- 対象：`docs/decisions/DEC-*.md`。`_template_*.md` の変更は許可。
- 既存（基点に存在）の M・D・R → 失敗。
- 追加（A）：先頭のメタ情報（`---` で囲む `key: value` と `[a, b]`）に共通の必須項目（TBL-006 §2.1）と種類ごとの必須項目（§2.2〜2.4）、`id` ＝ ファイル名の語幹、連番の重複なし。

### 2.5 配布パッケージ

| ファイル | 由来 | 形式 |
| -- | -- | -- |
| `ulide.exe` | `target/release/ulide.exe` | — |
| `LICENSE` | リポジトリのルート（MIT、著作権者 light-DE contributors：DEP-005、2026-12-04 決定） | そのまま |
| `THIRD_PARTY_LICENSES.txt` | `cargo about generate` ＋ `about.hbs` | UTF-8（BOM）・CRLF、TBL-007 §2 |
| `README.txt` | `xtask/package/README.txt`（リポジトリに置く） | UTF-8（BOM）・CRLF |

サイズ：`ulide.exe` ≤ 10,000,000、4 ファイルの合計 ≤ 20,000,000（10 進バイト）。zip 名：`ulide-<版>-x86_64-windows.zip`（`target/package/` の外、`target/` 直下）。
