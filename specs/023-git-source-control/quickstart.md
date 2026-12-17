# Quickstart Validation Guide: Git のソース管理パネルと基本操作（単位 #23）

## Prerequisites

- Rust stable（`rust-toolchain.toml` に固定）
- Windows 11 x86_64、PATH に `git.exe`
- ベースライン保存（変更前の Release ビルド）：
  ```powershell
  New-Item -ItemType Directory -Force target\ulide-perf | Out-Null
  Copy-Item target\release\ulide.exe target\ulide-perf\baseline-unit23-ulide.exe
  ```

## 1. CI 全段（フォーマット・Lint・単体/結合テスト・依存方向・サイズ検査）

```powershell
cargo xtask ci
```

期待結果：全 9 段合格、SC01〜10・BR01〜12・GP09〜14・UI/App 結合テスト全件合格。

## 2. 実アプリ E2E（Git 群 40 件 ＋ 全群）

```powershell
cargo build --release -p ulide-app
cargo run --release -p ulide-perf -- e2e --only git
cargo run --release -p ulide-perf -- e2e
```

期待結果：`e2e --only git` が 40/40（E359〜E398）合格、全 E2E が回帰なく合格。

## 3. 性能・サイズ・安定性検証

```powershell
cargo run --release -p ulide-perf -- gitperf --baseline target\ulide-perf\baseline-unit23-ulide.exe
cargo run --release -p ulide-perf -- run --kind auto --quick --no-push
cargo run --release -p ulide-perf -- soak --minutes 3
cargo run --release -p ulide-perf -- termperf --only tm6,tm7
```

期待結果：
- `gitperf`：GP1〜GP6 全項目合格（exe 増加 ≤ 120 KiB、全体 ≤ 10 MB）
- `run --kind auto --quick --no-push`：予算超過・回帰 0 件
- `soak`：比 ≤ 1.10、失敗 0
- `termperf`：TM6・TM7 合格
