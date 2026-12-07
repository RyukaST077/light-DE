# Quickstart: 複数ターミナルのタブの確かめ方

## 前提

- `cargo build --release -p ulide-app`、`cargo build --release -p ulide-perf`
- 画面を操作できるデスクトップ（E2E の間は触らない）

## 自動

```powershell
cargo test --workspace                                          # TL・SN・PW・TB・MT・キー表
cargo run --release -p ulide-perf -- e2e --only termtabs        # E323〜E340
cargo run --release -p ulide-perf -- e2e                        # 全群
cargo xtask ci
```

期待：すべて合格。E2E の表は [contracts/perf-cli.md](contracts/perf-cli.md)。

## 性能

```powershell
cargo run --release -p ulide-perf -- termperf --warm other --only tm8,tm11,tm12,tm13,tm14,tm15
cargo run --release -p ulide-perf -- run --kind auto --quick
```

期待：SC-002〜SC-008。結果は `e2e-report.md` に書く。

## 手で見る

1. Ctrl+J で開き、`ping -n 60 127.0.0.1`。＋ で 2 つ目を開いて `dir`。タブ 1 に戻ると ping が進んでいる。
2. 2 つ目を × で閉じる。1 つ目は動き続ける。
3. 1 つ目を × で閉じると確認が出る。
4. JIS 配列のキーボードがあれば、Ctrl+Shift+@ で新しいターミナルが開く。
