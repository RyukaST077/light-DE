# Quickstart: 終了処理と複数起動（単位 #14）の確認

## 前提

- Windows 11、Rust stable。比較用のビルド：`baseline/unit14/release/ulide.exe`（research.md「開始時点」）。
- 測定・E2E は使い捨てのデータ領域を使い、開発者の `%LOCALAPPDATA%\UltraLightIDE\` に触れない（contracts/perf-cli.md）。

## 1. 単体テスト・静的検査

```text
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

- `ulide-core` の `close_flow`：X01〜X16（contracts/core-exit.md）が合格する。
- `ulide-ui` の `messages`：C-001・C-002 の整形（contracts/ui-app-exit.md §1）。
- `ulide-app` の controller：EF テスト（contracts/ui-app-exit.md §2）。

## 2. E2E（Release）

```text
cargo build --release -p ulide-app -p ulide-perf
target\release\ulide-perf.exe e2e --only exit      # E285〜E299 が全合格
target\release\ulide-perf.exe e2e --only watch     # E206（2 つのウィンドウでの再読み込み）
target\release\ulide-perf.exe e2e                  # 全群（E01〜E299）
```

## 3. 測定

```text
target\release\ulide-perf.exe exitperf --baseline baseline\unit14\release\ulide.exe   # EX1・EX2
target\release\ulide-perf.exe startup --runs 20     # 前のビルドと交互（SC-006）
target\release\ulide-perf.exe idle                  # SC-007
target\release\ulide-perf.exe latency --samples 100 --warm none   # SC-008
```

結果は `specs/015-exit-multi-instance/e2e-report.md` に記録する。

## 4. 手で見る（任意）

1. ファイルを開いて編集し、× で閉じる → C-001 に「名前 — フォルダ」が出る。［キャンセル］で戻る。
2. ターミナルで `ping -n 60 127.0.0.1` → Alt+F4 → C-002 に `PING.EXE`。［終了する］でウィンドウがすぐ消え、ping も終わる。
