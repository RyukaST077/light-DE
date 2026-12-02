# Quickstart: ターミナル（単位 #12）の確認手順

詳細な判定は [contracts/perf-cli.md](contracts/perf-cli.md)、型は [data-model.md](data-model.md)。

## 前提

- Windows 11 x86_64（基準機 DEP-001 で判定）。Rust 1.100.0（`rust-toolchain.toml`）。
- `cmd.exe` が使える。`cargo`・`git` は任意（人の確認だけで使う：A-012）。
- 比較用に、この単位の前のビルドを `target/unit12-baseline/ulide.exe` に置く（TM9・TM10・exe の比較）。

## 1. 単体テスト（画面なし）

```powershell
cargo test -p ulide-term                       # VT01〜30、GR01〜26、KC01〜16、PS01〜08、SN01〜22
cargo test -p ulide-core close_flow            # TC01〜08
cargo test -p ulide-platform --features fake   # PF01〜03
cargo test -p ulide-platform-win32 pty         # PW01〜12（実際の cmd.exe を起動する）
cargo test -p ulide-platform-win32 text        # PW13〜16
cargo test -p ulide-ui terminal                # TV01〜20
cargo test -p ulide-app terminal               # TF01〜32
cargo test --workspace                         # 既存の全テストが通る（E04・E05 の期待の変更を含む）
cargo clippy --workspace -- -D warnings
```

期待：すべて合格。`ulide-term` に `unsafe` が無い（`#![forbid(unsafe_code)]`）。

## 2. Release ビルドと E2E

```powershell
cargo build --release -p ulide-app -p ulide-perf
target\release\ulide-perf.exe e2e --only terminal   # E243〜E264
target\release\ulide-perf.exe e2e                   # 既存の全群（E01〜E242）も合格
```

期待：E243〜E264 が全合格。既存の E2E も全合格（E04・E05 はプロンプトの表示に合わせた期待）。

## 3. 性能（基準機）

```powershell
target\release\ulide-perf.exe termperf --warm other   # TM1〜TM10（判定）
target\release\ulide-perf.exe termperf --warm none    # 冷えた CPU の値（参考として記録）
target\release\ulide-perf.exe termbench               # SC-005
target\release\ulide-perf.exe idle                    # exe_bytes（SC-013）・アイドル（SC-009）
```

期待（SC）：エコー p95 ≤ 50 ms（IDE の中 ≤ 16.7 ms）、H2 の入力 p95 ≤ 100 ms・応答なし 0、S4 の増加 ≤ 10 MB、プロンプト待機のアイドル CPU ≤ 0.1%・タイマー 0、スクロールバック ≤ 3 MB（最悪 ≤ 12 MB）、起動 +1 ms 以内、exe +200 KiB 以内、10 MB の解釈 ≤ 500 ms。結果は `specs/013-integrated-terminal/e2e-report.md` に、温めた値と冷えた値を並べて記録する。

## 4. 人の確認（任意、ツールチェーンがあるとき）

1. テスト用の Rust プロジェクトをワークスペースとして開き、Ctrl+Shift+T。
2. `cargo build`（色・進捗の書き換えが崩れない）、`cargo run`、`git status`、`git log`、`git diff`（色付き）を実行（AC-065・AC-066）。
3. 日本語のファイル名を含むフォルダで `dir`（全角の桁がずれない）。
4. `ping -n 60 127.0.0.1` 中に［ターミナル］→［ターミナルを閉じる］→ C-009 →［閉じる(C)］、タスクマネージャーで ping・cmd が消えていること（AC-071）。

## 5. 測定モードの安全（SC-015）

- `ULIDE_PERF_READY` なしで起動し、`WM_APP+0x55` を送っても次の起動が失敗しないこと（E262 の対照：`e2e --only terminal` の中で確かめる）。
- 測定記録（`termperf` の JSON）・probe の出力に、ターミナルで打った文字列（`echo` の引数）が含まれないこと（`findstr` で確かめる）。
