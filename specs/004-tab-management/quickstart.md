# Quickstart: タブ管理（単位 #4）の確認手順

前提：単位 #1〜#3 が実装済み（`cargo test --workspace` が通り、`ulide-perf e2e` の E01〜E59 が合格）。基準機（DEP-001）で行う。PowerShell の例。

## 1. ビルドと単体テスト

```powershell
$env:PATH = "$HOME\.cargo\bin;$env:PATH"
cargo test -p ulide-core      # T01〜T26（tabs）、C01〜C09（close_flow）
cargo test -p ulide-ui        # B01〜B20（tabbar）、K48〜K51（keymap）、メニューの有効項目
cargo test -p ulide-app       # G01〜G16（file_flow）、H01〜H08（controller）
cargo test -p ulide-platform-win32
cargo clippy --workspace -- -D warnings
cargo tree -p ulide-core      # windows / ulide-platform-win32 が出てこないこと（原則 IV）
cargo build --release
```

期待：すべて合格。表の行と ID の対応は [contracts/core-tabs.md](contracts/core-tabs.md)。

## 2. E2E（実アプリ：SendInput＋画面の取り込み）

```powershell
cargo run -p ulide-perf --release -- e2e --only tab --shots target\ulide-perf\shots
cargo run -p ulide-perf --release -- e2e            # E01〜E79 の通し（後退がないこと）
```

期待：`steps` の E60〜E79 がすべて `pass`。AC-038（E60〜E62）、AC-039（E65）、AC-049（E67〜E70）。手順の詳細は [contracts/perf-cli.md](contracts/perf-cli.md) §2。

## 3. 性能

```powershell
cargo run -p ulide-perf --release -- latency --tab-switch --samples 100   # SC-002：p95 ≤ 16.7 ms
cargo run -p ulide-perf --release -- tabmem                               # SC-006：+2 MB 以下 / 増え続けない
cargo run -p ulide-perf --release -- idle --tabs 10 --dirty 3             # SC-004：CPU ≤ 0.1%
cargo run -p ulide-perf --release -- idle                                 # SC-005：PWS ≤ 30 MB
cargo run -p ulide-perf --release -- startup --runs 20                    # SC-005：中央値 ≤ 100 ms
(Get-Item target\release\ulide.exe).Length / 1MB                          # SC-005：≤ 10 MB
```

## 4. 手で見る確認（任意）

1. 起動 → Ctrl+O で 2 つのファイルを開く → タブが 2 つ並び、「無題-1」が消えている。
2. 片方に入力 → タブに `●`、ステータスバーに「● 未保存」、タイトルに「●」。マウスを乗せると `×` に替わり、止めるとフルパスのツールチップ。
3. Ctrl+W → 「「{名前}」の変更を保存しますか？」→ キャンセルで残る。
4. 全部閉じる → エディタ領域に案内。Ctrl+N で「無題-n」。

## 5. 記録

結果（各コマンドの 1 行 JSON、E2E のスクリーンショットの場所、測定値）を `specs/004-tab-management/e2e-report.md` に残し、`quality-gate` を通す。
