# Implementation Plan: 性能の自動測定・CI 品質ゲート・配布パッケージ

**Branch**: `016-perf-ci-package` | **Date**: 2026-12-04 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/016-perf-ci-package/spec.md`（単位 #15、FNC-037〜040）

## Summary

開発用の 3 つの仕組みを足す。IDE 本体（配布物）は変えない。

1. **自動測定**（FNC-037・038）：`ulide-perf run` が既存の測定サブコマンドを子プロセスで順に呼び（R-01・R-02）、16 指標を
   BRL-018 で判定し（`verdict.rs`）、TBL-005 の 1 行を `perf-records` ブランチへ追記のみで記録する（`record.rs`、IF-006）。
   PO 用の `append`（基準値・訂正・手動）と長時間試験 `soak`（L1）を足す。
2. **品質ゲート**（FNC-039）：新しい crate `xtask`（外部の crate なし）の `cargo xtask ci` で、fmt・clippy・test・ソース検査・
   依存方向・判定記録・依存監査（cargo-deny）・ビルド・サイズ検査を行う。GitHub Actions の定義（`ci.yml`・`perf.yml`）を置く。
3. **配布パッケージ**（FNC-040）：`cargo xtask package` が `ulide.exe`・`LICENSE`・`THIRD_PARTY_LICENSES.txt`（cargo-about）・
   `README.txt` をそろえてサイズを検査し、Windows 標準の `tar.exe` で zip にする。製品のライセンスは MIT（DEP-005、2026-12-04 PO 決定）。
   `LICENSE` が無ければ zip を作らない（A-005）。

## Technical Context

**Language/Version**: Rust stable 1.100.0（edition 2024、`rust-toolchain.toml`）

**Primary Dependencies**: 追加の crate なし。`windows` の機能の追加もなし（`NtSetSystemInformation`・`RtlGetVersion` は perf の中で ntdll から直接宣言：A-021）。
外部ツール（開発機・CI のみ）：`git`、`cargo-deny` 0.22、`cargo-about`（`--features cli`）、Windows 標準の `tar.exe`（A-006）

**Storage**: `perf-records` ブランチの `records/measurements.jsonl`（JSON Lines、追記のみ）。成果物 `target/ulide-perf/perf-record.jsonl`、`target/package/`

**Testing**: `cargo test`（perf の V・B・R・A・J、xtask の S・D・C・V・P）、`cargo xtask ci`、`ulide-perf run --quick`、一時的な bare リポジトリでの追記、既存の `ulide-perf e2e`（回帰の確認）

**Target Platform**: Windows 11 x86_64（開発機・自前ランナー・`windows-latest`）

**Project Type**: デスクトップアプリ（Cargo workspace）の開発用ツール

**Performance Goals**: `cargo xtask ci` ≤ 15 分（キャッシュあり）、`run --kind auto` ≤ 30 分（SC-010）

**Constraints**: 配布する `ulide.exe` のバイト数が不変、起動・アイドルが前のビルドとばらつきの範囲（SC-009）

**Scale/Scope**: perf に 5 モジュール（`json`・`verdict`・`record`・`harness`・`soak`）と既存 3 サブコマンドへのオプション追加。xtask 1 crate（7 モジュール）。設定 4 ファイル（`deny.toml`・`about.toml`・`about.hbs`・`xtask/scan-rules.toml`）、README、判定記録のテンプレート 3 つ、ワークフロー 2 つ

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 配布物を変えない（IDE 本体のコード・依存・ビルド設定に触れない）。起動・メモリ・exe の枠を使わない。SC-009 で exe のバイト数の一致と起動・アイドルの差を確認 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | crate の追加なし（JSON・SHA-256・CVSS・時刻は自前の小さな実装、TOML は `ulide-core` の既存の読み取り）。外部ツール（cargo-deny・cargo-about）は M-039・ADR-014 で選定済みの開発用で、配布物に入らない（A-006）。依存監査そのものが原則 II の実装 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | IDE 本体に何も足さない |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `xtask` → `ulide-core`（開発用の crate から core への依存は許可された向き）。`unsafe` は `ulide-perf` の中だけ（`NtSetSystemInformation`・`RtlGetVersion`・`__cpuid`・`GetPropW`）。`xtask` は `#![forbid(unsafe_code)]`。BRL-018 の決定表を表駆動テスト V01〜V14 で網羅（NFR-019） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | IDE 本体は通信しない（変更なし）。通信するのは開発用のツール（git の push、cargo-deny の勧告 DB の取得）だけで、配布物外（ASM-066）。手元の測定は既定で送信しない（A-004）。測定は使い捨ての `LOCALAPPDATA` を使い、開発者のデータ領域に書かない（R-04）。測定記録に利用者のファイルの内容を書かない |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-037〜040、FR-070・071、NFR-001〜009・012・003・006・016・019、AC-083〜094・097・101・104、BRL-018、SOD-002・003、EX-029〜031、BAT-001・003〜005、RPT-001〜004、IF-006、TBL-005〜007、M-037〜039、ADR-014・016、ASM-014・051・052・066・081・082、DEP-005、TBD-006・007 |

**設計書との差分（原則 VI。要件（FR／AC／BRL）と食い違うものは無い。実装と同じ変更で設計書に注記する）**：
- M-037 §4.1：データ領域を「移して戻す」のではなく、試行ごとに使い捨ての `LOCALAPPDATA` を渡す（R-04）。
- M-037 §2・§4.6：`run` は既存のサブコマンドを子プロセスで呼ぶ（`harness.rs` は組み立てだけ）。ファイル構成は `harness.rs`・`verdict.rs`・`record.rs`・`soak.rs`・`json.rs`（R-01）。
- M-037 §4.3：H1・H2 の入力遅延は既存の入力ログの区間（受信 → 転送完了）の値を使う（R-02）。
- M-037 §4.4：測定機の設定が無いときの既定値（R-09）。
- M-038 §3：`serde_json` を使わず自前の JSON の読み取り（R-06）。§5 の `[MetricDef; 16]` は 17 行（data-model §1.1）。記録に `quick` を足す（A-013）。
- TBL-005 §2.5：単位 `count`（`not_responding_count`）、measurement に `quick`。
- M-039 §2・§4.2：`regex` を使わず識別子の照合（R-11）。`RegGetValueW` の許可のファイルは `theme.rs`（実装の位置）。テスト専用の `term/tests/vt23_memory.rs` の `unsafe` を例外にする。
- M-039 §4.4：CVSS はベクトルから計算（R-11）。`deny.toml` の `[licenses.private] ignore = true`。
- M-039 §4.5：zip は `tar.exe`。`LICENSE` が無い間の扱い（A-005）。
- M-039 §4.6：基点は分岐点、差分なしは合格（A-014）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/016-perf-ci-package/
├── spec.md
├── plan.md              # この文書
├── research.md          # R-01〜R-13
├── data-model.md        # 指標の定義・判定・記録・ゲート・パッケージ
├── quickstart.md
├── contracts/
│   ├── perf-cli.md      # run・append・soak・既存への追加、テスト V/B/R/A/J
│   ├── xtask-cli.md     # ci・scan・deps-direction・decisions・audit・licenses・package、テスト S/D/C/V/P
│   └── ci-workflows.md  # ci.yml・perf.yml
├── assumptions.md
└── checklists/requirements.md
```

### Source Code (repository root)

```text
Cargo.toml                      # members に "xtask"
.cargo/config.toml              # [alias] xtask
.github/workflows/ci.yml        # 新規
.github/workflows/perf.yml      # 新規
deny.toml  about.toml  about.hbs  # 新規
perf-runner.example.toml        # 新規（測定機の設定の見本）
docs/decisions/_template_feature_adoption.md  _template_release.md  _template_exception.md  # 新規
crates/perf/
└── src/
    ├── main.rs                 # run・append・soak の登録、startup --cold、idle --s2d・出力の追加
    ├── json.rs                 # 新規：JSON の読み取り（xtask と共有）
    ├── verdict.rs              # 新規：統計・BRL-018・基準値の選択（M-038）
    ├── record.rs               # 新規：行の作成・RPT-001・追記（IF-006）
    ├── harness.rs              # 新規：環境の収集・子の起動・RawMetric の組み立て（M-037 §4.6）
    ├── soak.rs                 # 新規：L1
    ├── coldstart.rs            # 新規：スタンバイリストの破棄（startup --cold）
    ├── latency.rs・fixtures.rs # latency --s2 の出力の追加、ensure_h1（A-019）
    └── termperf.rs             # TM4 の s4_total_mb
xtask/
├── Cargo.toml                  # 依存：ulide-core のみ
├── scan-rules.toml
├── package/README.txt
└── src/ main.rs ci.rs scan.rs deps.rs audit.rs licenses.rs package.rs decisions.rs sha256.rs cvss.rs
```

**Structure Decision**: 設計書 M-037〜039 の配置に従う。`xtask` はワークスペースのルート直下（M-039 §2）。

## Phases

- Phase 0：research.md（R-01〜R-13）— 完了
- Phase 1：data-model.md、contracts/（3 つ）、quickstart.md — 完了
- Phase 2：`/feature-tasks` で tasks.md

## Complexity Tracking

なし。
