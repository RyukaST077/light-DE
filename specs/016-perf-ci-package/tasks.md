---
description: "Task list for 016-perf-ci-package（性能の自動測定・CI 品質ゲート・配布パッケージ、backlog 単位 #15）"
---

# Tasks: 性能の自動測定・CI 品質ゲート・配布パッケージ

**Input**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、
[contracts/perf-cli.md](contracts/perf-cli.md)、[contracts/xtask-cli.md](contracts/xtask-cli.md)、[contracts/ci-workflows.md](contracts/ci-workflows.md)、[quickstart.md](quickstart.md)

**Tests**: 含める（憲章 原則 IV・NFR-019：BRL-018 の決定表を表駆動で網羅）。UI の無い開発用ツールのため Playwright は使わず、
最終検証はコマンドの実行（`cargo xtask …`・`ulide-perf run/append/soak`）と既存の `ulide-perf e2e` で行う。

**共通の注意**：Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。`/target` の読み取りは禁止のため比較用は `baseline/unit15`。
新しい crate は入れない。IDE 本体（app・ui・core・term・platform・platform-win32）のコードは変えない。push しない。

## Phase 1: Setup

- [X] T001 比較用のビルドを `baseline/unit15/release/ulide.exe` に作る
- [X] T002 `Cargo.toml` の members に `xtask`、`.cargo/config.toml` に `[alias] xtask`、`xtask/Cargo.toml`（依存 ulide-core）と `xtask/src/main.rs` の骨格

## Phase 2: Foundational

- [X] T003 `crates/perf/src/json.rs`：JSON の読み取り（J01〜J06）
- [X] T004 `crates/perf/src/verdict.rs`：stats・METRICS・judge_metric・overall・select_baseline（V01〜V14、B01〜B05）

## Phase 3: US1 自動測定 (P1)

- [X] T005 [US1] `crates/perf/src/main.rs`：`startup --cold`、`idle --s2d`・`total_ws_mb`・S1 の GPU、`crates/perf/src/termperf.rs` の `s4_total_mb`
- [X] T006 [US1] `crates/perf/src/harness.rs`：環境の収集・子の起動・RawMetric・`run` の登録
- [X] T007 [US1] `crates/perf/src/record.rs`：行の作成・RPT-001（R01〜R06）

## Phase 4: US2 測定記録 (P1)

- [X] T008 [US2] `crates/perf/src/record.rs`：append（IF-006、A01〜A05）と `append baseline|correction|raw`

## Phase 5: US3 品質ゲート (P1)

- [X] T009 [P] [US3] `xtask/src/scan.rs`・`xtask/scan-rules.toml`（S01〜）
- [X] T010 [P] [US3] `xtask/src/deps.rs`（D01〜）
- [X] T011 [P] [US3] `xtask/src/decisions.rs` とテンプレート 3 つ `docs/decisions/_template_*.md`（C01〜）
- [X] T012 [P] [US3] `xtask/src/audit.rs`・`xtask/src/cvss.rs`・`deny.toml`（V01〜）
- [X] T013 [US3] `xtask/src/ci.rs`、`.github/workflows/ci.yml`・`perf.yml`

## Phase 6: US4 配布パッケージ (P2)

- [X] T014 [US4] `xtask/src/licenses.rs`・`sha256.rs`・`about.toml`・`about.hbs`、`xtask/src/package.rs`・`xtask/package/README.txt`（P01〜）

## Phase 7: US5 長時間試験 (P3)

- [X] T015 [US5] `crates/perf/src/soak.rs` と `run --kind soak`

## Phase 8: Polish

- [X] T016 `cargo fmt`・`clippy -D warnings`・`cargo test --workspace` を通す
- [X] T017 設計書に差分の注記（M-037・M-038・M-039・TBL-005、plan.md「設計書との差分」）、`perf-runner.example.toml`

## Phase 9: Final Verification（コマンドの実行で確かめる）

- [X] T018 [US3] `cargo xtask ci` 全段合格。禁止事項（unsafe・net・依存方向・判定記録の変更）を一時的に入れて該当の段だけ失敗
- [X] T019 [US4] 仮の LICENSE を置いた作業用コピーで `cargo xtask package` → zip 4 ファイル・サイズ・展開した exe の起動
- [X] T020 [US1] `ulide-perf run --kind auto --quick --no-push`、回帰（`--baseline-file`）・判定不能の確認
- [X] T021 [US2] 一時的な bare リポジトリへ 3 回追記して差分が追加行だけ、baseline の拒否・correction
- [X] T022 [US5] `soak --minutes 3` と `run --kind soak`
- [X] T023 [US6] exe のバイト数の一致、`startup`・`idle` の交互の比較
- [X] T024 `ulide-perf e2e`（全群）で回帰が無いことを確かめ、`e2e-report.md` に結果を書き、backlog の Implement を ✅

## Dependencies

T001・T002 → T003 → T004 → US1（T005→T006→T007）→ US2 → US5。US3・US4 は T002 の後なら独立（T009〜T012 は並行可）。最終検証は全実装の後。

## Implementation Strategy

MVP は US1〜US3。US4 はリリース前、US5 は定期実行。
