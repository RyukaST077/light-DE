# Quickstart: 未保存内容の退避・復元とエラーログの確かめ方

## 1. 前提

- 単位 #1〜#7 が実装済みで `ulide-perf e2e`（E01〜E133）が合格していること。単位 #8〜#10 が入っていれば E01〜E208。
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。workspace のルートで実行する。
- 測定の道具は IDE を起動するたびに新しい `LOCALAPPDATA` を渡す（[contracts/perf-cli.md](contracts/perf-cli.md) §0）。手で確かめるときも、本物のデータ領域を汚さないよう一時のフォルダを使う：
  `LOCALAPPDATA=$(cygpath -w "$PWD/target/manual-appdata") target/release/ulide.exe`

## 2. 自動テスト

```bash
cargo test -p ulide-core                      # SC01〜SC30、MF01〜MF20、ST01〜ST34、EL01〜EL24
cargo test -p ulide-platform --features fake  # PF01〜PF10、CK01〜CK06
cargo test -p ulide-platform-win32            # PW01〜PW18（単位 #3 の S01〜S17 も通ること）
cargo test -p ulide-ui                        # MS01〜MS08
cargo test -p ulide-app                       # RF01〜RF46、LG01〜LG10、WK01〜WK05
cargo test -p ulide-app --test panic_hook     # LG06（パニックフックはプロセス全体の設定なので別のテストバイナリで 1 本ずつ）
cargo clippy --workspace -- -D warnings
```

## 3. E2E と測定（Release）

```bash
cargo build --release
target/release/ulide-perf e2e --only recovery      # E209〜E232
target/release/ulide-perf e2e                      # E01〜E232 全体（データ領域の分離の後も既存が合格）
target/release/ulide-perf recoveryperf             # RP1〜RP9
target/release/ulide-perf recoverykill --runs 20   # AC-096
target/release/ulide-perf startup; target/release/ulide-perf idle; target/release/ulide-perf idle --tabs 3 --dirty 1
target/release/ulide-perf latency; target/release/ulide-perf open
```

期待：E209〜E232 がすべて `pass`、`recoveryperf` の `pass=true`、`recoverykill` の `passed=20`。結果は `specs/011-recovery-errlog/e2e-report.md` に記録する
（各値・基準機かどうか・`continuous_lost_s` の値・連続入力の合否）。

## 4. 手で確かめる（5 分）

1. 上の一時の `LOCALAPPDATA` で起動 → 何も書かれていないこと（`target/manual-appdata` が空）。
2. ファイルを開いて入力し 6 秒待つ → `target/manual-appdata/UltraLightIDE/recovery/<id>/` に `lock`・`manifest.toml`・`tab-<n>.bin`。
3. タスクマネージャーで `ulide.exe` を終了 → もう一度起動 → 「前回、異常終了したウィンドウの未保存の内容が残っています。復元しますか？」→ ［復元する(R)］→ 未保存（●）のタブで内容が戻る。
4. 保存する → `tab-<n>.bin` が消える。× で閉じる → `recovery/` が消える。
5. 読み取り専用のフォルダへの保存を失敗させる → `target/manual-appdata/UltraLightIDE/logs/error.log` に `save_failed` の 1 行（内容は含まれない）。

## 5. 記録する値（e2e-report.md）

| 区分 | 値 |
| -- | -- |
| 起動 | RP1・RP2（単位 #10 との差）、`startup` |
| アイドル | RP3、`idle`、`idle --tabs 3 --dirty 1` |
| 入力 | RP4、`latency`、`latency --s2` |
| 退避の費用・メモリ | RP5・RP6 |
| 復元 | RP7 |
| ログ | RP8 |
| exe | RP9 |
| 信頼性 | `recoverykill`（20/20、連続入力 5 回も合否に含む：A-001 の PO 判断）、`continuous_lost_s`（記録） |
