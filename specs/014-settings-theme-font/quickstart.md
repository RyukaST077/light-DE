# Quickstart: 設定・テーマ・フォント（単位 #13）の確かめ方

## 前提

- Windows 11 x86_64、Rust（`rust-toolchain.toml`）、基準機（DEP-001）。
- E2E・測定は `%LOCALAPPDATA%\UltraLightIDE\settings.toml` を自動で退避・復元する（[contracts/perf-cli.md](contracts/perf-cli.md) §0）。手で試すときは自分の設定ファイルを先に控えておく。

## 1. 自動テスト

```powershell
cargo test -p ulide-core settings          # TR01〜30・ST01〜30・SV01〜16（contracts/core-settings.md）
cargo test -p ulide-platform --features fake  # PF01〜03
cargo test -p ulide-platform-win32         # PW01〜06（フォント・設定画面のテンプレート）
cargo test -p ulide-ui                     # UI01〜06
cargo test -p ulide-app settings           # SF01〜26
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

## 2. 手で確かめる（Release）

```powershell
cargo build --release
.\target\release\ulide.exe
```

1. メニュー［ファイル］→［設定(T)…］で設定画面が開く（OS 標準の見た目）。
2. テーマ「ダーク」→［OK］：全体とタイトルバーがダークに。閉じて起動し直してもダーク。`%LOCALAPPDATA%\UltraLightIDE\settings.toml` をメモ帳で開くと `theme = "dark"`。
3. エディタの文字サイズ 6・72 →［適用］：エディタの文字が変わる。5・73 → E-401。
4. ターミナルを開いたままターミナルの文字サイズを変える → `mode con` の桁数が合う。
5. 改行 CRLF・シェル `powershell.exe`・除外 `target` → 新規ファイルの改行、PowerShell の起動、ツリーの `target` が消える。
6. ［既定に戻す］→ 既定値に戻り、ファイルから `[appearance]` が消える。
7. `settings.toml` を `[editor` に壊して起動 → ステータスバーに W-001、ファイルは変わらない。`font_size = 999` → W-002。

## 3. E2E・測定

```powershell
cargo build --release -p ulide -p ulide-perf
.\target\release\ulide-perf.exe e2e --only settings     # E265〜E284
.\target\release\ulide-perf.exe e2e                     # 全群（既存 253 件＋20 件）
.\target\release\ulide-perf.exe settingsperf            # SP1〜SP6
.\target\release\ulide-perf.exe latency --samples 100   # SC-008（前のビルドと交互）
.\target\release\ulide-perf.exe idle                    # SC-004・SC-009（exe_bytes）
```

結果は `specs/014-settings-theme-font/e2e-report.md` に記録する。
