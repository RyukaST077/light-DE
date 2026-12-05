# Quickstart: VS Code に揃えたショートカットの確かめ方

## 前提

- `cargo build --release -p ulide-app`、`cargo build --release -p ulide-perf`
- 画面を操作できるデスクトップ（E2E はキー入力を送る）

## 自動

```powershell
cargo test --workspace                     # core の行の編集・ui のキー表・app の履歴
cargo run --release -p ulide-perf -- e2e --only keys   # E300〜E316：全キーを実アプリに送って確かめる
cargo xtask ci                             # 品質ゲート 9 段
```

期待：全テスト合格、`e2e --only keys` が 17/17。

## 手で見る（任意）

1. 3 行のファイルで Alt+↑／↓、Shift+Alt+↓、Ctrl+Shift+K、Ctrl+L、Ctrl+Enter、Ctrl+]、Ctrl+/ を押し、Ctrl+Z 1 回ずつで戻ること（spec の US3）。
2. Ctrl+G → 「50」→ Enter（US4）。
3. タブを閉じて Ctrl+Shift+T（US5）。Ctrl+K → Ctrl+O（US1）。Ctrl+Shift+@ を 2 回（US2）。

## 性能（SC-004・SC-005）

```powershell
cargo run --release -p ulide-perf -- run --kind auto --quick   # 起動・idle・入力遅延が基準値から +10% 以内
```

exe の大きさは `cargo xtask package` の出力（0.1.0 の 2,440,704 B から +64 KiB 以内）。
