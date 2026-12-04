# Quickstart: 性能の自動測定・CI 品質ゲート・配布パッケージ

前提：Windows 11、`rust-toolchain.toml` のツールチェーン、`cargo install --locked cargo-deny`、`cargo install --locked cargo-about --features cli`。
Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。測定中はマウス・キーボードに触らない。

## 1. 品質ゲート（US3、SC-004・SC-005）

```sh
cargo xtask ci          # 全段 [ok]、終了コード 0
cargo xtask scan        # 0
```

禁止事項の確認（作業用のブランチで入れて、確認したら戻す）：`crates/core/src/lib.rs` に `fn f(){ unsafe {} }` → scan が `unsafe-code` で 1。
`std::net::TcpStream` を `crates/ui` に → `network`。`crates/core/Cargo.toml` に `ulide-ui` → deps-direction が 1。
判定記録は一時的なリポジトリ（tasks の手順）で確かめる。

## 2. 配布パッケージ（US4、SC-006・SC-007）

```sh
cargo build --release -p ulide-app
cargo xtask package --check     # サイズの合否（LICENSE が無ければ [warn]）
# ルートの LICENSE（MIT：DEP-005）を同梱
cargo xtask package             # target/ulide-0.1.0-x86_64-windows.zip
tar -t -f target/ulide-0.1.0-x86_64-windows.zip   # 4 ファイル、階層なし
```

展開して `ulide.exe` を起動 → 編集可能になる。`THIRD_PARTY_LICENSES.txt` に `ropey`・`windows` 等があり、`ulide-perf`・`xtask` の依存が無い。

## 3. 自動測定（US1、SC-001・SC-002）

```sh
cargo build --release -p ulide-app -p ulide-perf
cargo xtask package --check
target/release/ulide-perf run --kind auto --quick --no-push        # 15 指標・判定・RPT-001
```

- 「回帰」の確認：記録の行を `base.jsonl` に保存し、`startup_warm_ms`・`startup_cold_ms` の値を 0.8 倍にした baseline を作って `--baseline-file base.jsonl` で実行 → `regression`。
- 「判定不能」の確認：`--exe` に起動しない実行ファイル（例：`cmd.exe` のコピー）→ `indeterminate`。

## 4. 測定記録の追記（US2、SC-003）

```sh
git init --bare "$TMP/rec.git"
target/release/ulide-perf run --kind auto --quick --records "$TMP/rec.git" --push   # 1 行目
target/release/ulide-perf append correction --target <id> --reason "試験" --records "$TMP/rec.git"
git --git-dir "$TMP/rec.git" log -p perf-records -- records/measurements.jsonl     # 差分は + 行だけ
```

## 5. 長時間試験（US5、SC-008）

```sh
target/release/ulide-perf soak --minutes 3
target/release/ulide-perf run --kind soak --minutes 3 --no-push
```

## 6. 重くしない（US6、SC-009）

`baseline/unit15/release/ulide.exe` と `target/release/ulide.exe` のバイト数が同じ。`startup --runs 20`・`idle` を交互に。
