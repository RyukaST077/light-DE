# Quickstart Validation: Git の状態表示（単位 #21）

**Feature**: `specs/021-git-status-indicators`

## 前提条件

- Windows 11 x86_64、Rust ツールチェーン（`rust-toolchain.toml`）、Git for Windows（`git.exe` が `PATH` にあること）

## 1. 自動テスト・CI ゲート（コア・UI・プラットフォーム・セキュリティ検査）

```powershell
# 全ワークスペースのユニットテスト・no_exec 検査・clippy・rustfmt・deny・サイズ検査
cargo xtask ci
```

主な確認内容：
- `ulide-core::git`：`porcelain=v2`（GS01〜GS16）、`diff --unified=0`（GD01〜GD10）、`.git` 監視トリガー（GT01〜GT06）、`settings::git_status`（SG01〜SG05）
- `ulide-platform-win32::git`：安全 PATH 探索、タイムアウト・キャンセル・Job Object 終了（GP01〜GP04）
- `ulide-app::tests::no_exec`：`git.rs` 以外の製品コードに外部プロセス起動がないこと

## 2. Release ビルドと実アプリ E2E

```powershell
# Release ビルド
cargo build --release -p ulide-app

# Git 状態表示の E2E（E359〜E374）
cargo run --release -p ulide-perf -- e2e --only git

# 既存を含む全 E2E 回帰確認
cargo run --release -p ulide-perf -- e2e
```

## 3. 性能・軽量性の検証

```powershell
# Git 固有の性能計測（GP1〜GP6：S2 相当 Git リポジトリのメモリ・CPU・入力遅延・更新速度）
cargo run --release -p ulide-perf -- gitperf

# 全体の性能クイック回帰検査
cargo run --release -p ulide-perf -- run --kind auto --quick
```

## 4. 手動目視チェック（任意）

1. `target\release\ulide.exe` を起動し、ワークスペース未選択時にステータスバーへ Git 表示が出ないことを確認。
2. 本リポジトリを `Ctrl+K Ctrl+O` で開き、ステータスバーにブランチ名・変更件数が出ること、ファイルツリーに状態バッジ・無視色が出ること、変更済みファイルのガターに色帯が出て `Alt+F5` / `Shift+Alt+F5` で移動できることを確認。
3. 統合ターミナル（`Ctrl+@`）でファイル変更やブランチ切替を行い、2 秒以内に表示が自動更新されることを確認。
4. 設定（`%LOCALAPPDATA%\UltraLightIDE\settings.toml`）に `[git]\nstatus = false` を追記して再起動し、Git 表示が完全に無効化されることを確認。
