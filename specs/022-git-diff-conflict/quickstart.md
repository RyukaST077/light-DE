# Quickstart Validation Guide: Git の差分ビューとコンフリクト補助（単位 #22）

**Feature**: `specs/022-git-diff-conflict`

## 前提条件
- Windows 11 x86_64、`git.exe` が PATH 上にあること
- Rust ツールチェーン（`rust-toolchain.toml`）

## 1. ベースライン確保（実装前）
```powershell
cargo build --release -p ulide-app
New-Item -ItemType Directory -Force target/ulide-perf | Out-Null
Copy-Item target/release/ulide.exe target/ulide-perf/baseline-unit22-ulide.exe -Force
(Get-Item target/ulide-perf/baseline-unit22-ulide.exe).Length
```

## 2. ユニット・結合テスト・CI 品質ゲート
```powershell
cargo xtask ci
```
- コアテスト（`ulide-core`：UD01〜UD08, CF01〜CF14, tabs diff テスト）
- プラットフォームテスト（`ulide-platform-win32`：GP06〜GP08）
- UI・App テスト（`ulide-ui`, `ulide-app`：コマンド・キー・メニュー・テーマ・描画・フロー結合・`no_exec`）
- 静的検査（`fmt`, `clippy`, `scan`, `deny`, バイナリサイズ）が全段 PASS すること。

## 3. Release ビルドと実アプリ E2E（Playwright 不使用）
```powershell
cargo build --release -p ulide-app
cargo run --release -p ulide-perf -- e2e --only git
cargo run --release -p ulide-perf -- e2e
```
- `--only git`（E359〜E386：全 28 件）および全 E2E 群が合格すること。

## 4. 性能・サイズ検証
```powershell
cargo run --release -p ulide-perf -- gitperf --baseline target/ulide-perf/baseline-unit22-ulide.exe
cargo run --release -p ulide-perf -- run --kind auto --quick
```
- GP1〜GP6（exe 増 ≤ 80 KiB、S2 アイドル PWS 増 ≤ 1 MB、アイドル CPU ≤ 0.1%、入力遅延 p95 ≤ 16.7 ms、更新遅延 ≤ 2 秒）および `quick` 指標が合格すること。
- 測定結果と E2E 結果を `specs/022-git-diff-conflict/e2e-report.md` と `specs/backlog.md` に記録する。
