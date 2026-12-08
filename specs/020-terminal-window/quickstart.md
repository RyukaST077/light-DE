# Quickstart: ターミナル専用のウィンドウの確かめ方

## 前提

- `cargo build --release -p ulide-app`、`cargo build --release -p ulide-perf`
- 画面を操作できるデスクトップ（E2E・測定の間は触らない）

## 自動

```powershell
cargo test --workspace                                      # ST・LA・KW・MW・SW・TW
cargo run --release -p ulide-perf -- e2e --only termwin     # E341〜E358
cargo run --release -p ulide-perf -- e2e                    # 全群
cargo xtask ci
```

## 性能

```powershell
cargo run --release -p ulide-perf -- termperf --warm other --only tm16,tm17,tm18,tm19
cargo run --release -p ulide-perf -- run --kind auto --quick
```

期待：SC-002〜SC-007。表は [contracts/perf-cli.md](contracts/perf-cli.md)。結果は `e2e-report.md` に書く。

## 手で見る

1. フォルダを開き、［ターミナル］→［新しいターミナルウィンドウ］。`cd` でそのフォルダが出る。
2. 専用ウィンドウで `ping -t 127.0.0.1`。IDE を閉じても ping が続く。
3. 専用ウィンドウを閉じると確認が 1 回出る。
4. JIS 配列のキーボードがあれば、Ctrl+Shift+Alt+@ で開く。
