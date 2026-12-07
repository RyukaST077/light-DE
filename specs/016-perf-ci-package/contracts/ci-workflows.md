# Contract: CI の定義（BAT-001・BAT-003〜005、ADR-016）

## `.github/workflows/ci.yml`（品質ゲート：BAT-003・BAT-004）

- トリガー：`pull_request`（全ブランチ）、`push`（`main`）。
- `runs-on: windows-latest`、`permissions: contents: read`。
- 手順：`actions/checkout@v4`（`fetch-depth: 0`：判定記録の検査で基点が要る）→ `actions/cache@v4`（`~/.cargo/registry`・`~/.cargo/git`・`~/.cargo/bin/cargo-deny.exe`・`~/.cargo/bin/cargo-about.exe`・`target`、キーは `Cargo.lock` のハッシュ）→ ツールが無ければ `cargo install --locked cargo-deny` と `cargo install --locked cargo-about --features cli` → `cargo xtask ci` → `cargo xtask licenses` → `actions/upload-artifact@v4`（`target/package/THIRD_PARTY_LICENSES.txt`）。
- ツールチェーンは `rust-toolchain.toml` に従う（`rustup` が自動で入れる）。

## `.github/workflows/perf.yml`（自動測定：BAT-001、長時間試験：BAT-005）

- トリガー：`workflow_dispatch`（入力 `kind`：auto／formal／soak）だけ。`push`（`main`）と `schedule`（月曜 03:00 JST の soak）は 2026-12-07 の PO 判断で外した（基準機を普段の作業にも使うため）。
- `runs-on: [self-hosted, windows, perf]`、`permissions: contents: write`（`perf-records` への push だけに使う）、`concurrency: { group: perf, cancel-in-progress: false }`。
- 手順：checkout（`fetch-depth: 0`）→ `cargo build --release -p ulide-app -p ulide-perf` → `cargo xtask package --check` → `target/release/ulide-perf.exe run --kind <kind> --exe target/release/ulide.exe --package target/package --config $env:PERF_RUNNER_CONFIG --push --out target/ulide-perf/perf-record.jsonl` → 常に `actions/upload-artifact@v4`（`target/ulide-perf/perf-record.jsonl`）。
- 測定機の設定のパスはランナーの環境変数 `PERF_RUNNER_CONFIG`（リポジトリ外：M-037 §4.4）。
- タイムアウト：auto 60 分、soak 540 分。

## 実行の確認

GitHub 上での実行は、利用者が push してランナーを登録した後に確かめる（A-002、A-003）。この単位の受入では YAML の構文を確かめ（`xtask` のテストでファイルを読み、必須のキーがあることを確認）、手順のコマンドを手元で同じ順に実行する。
