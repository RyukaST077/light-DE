# Quickstart Validation Guide: Git のリモート同期・Stash・ファイル履歴（単位 #24）

## Prerequisites

- Windows 11 x86_64、Rust toolchain（`rust-toolchain.toml`）、`git.exe` が PATH に存在すること。
- ベースライン Release バイナリ：`target/ulide-perf/baseline-unit24-ulide.exe`（単位 #23 完了時点：`2,593,792 B`）。

## 1. 単体・結合テストおよび CI 全段

```powershell
cargo xtask ci
```

期待結果：全 9 段（`fmt` / `clippy` / `test` / `scan` / `deps-direction` / `decisions` / `audit` / `build` / `package-check`）が 0 エラーで合格すること。

## 2. Release ビルドと Git E2E（E359〜E410：52 件）

```powershell
cargo build --release -p ulide-app
cargo run --release -p ulide-perf -- e2e --only git
```

期待結果：
- 既存 E359〜E398（40 件）に回帰なし。
- 新規 E399〜E410（12 件：明示 Fetch / Pull / Push 正常・異常、Stash 保存／一覧／Apply／Pop／Drop 確認、ファイル履歴＋コミット差分、Blame＋元行移動＋未コミット行、ワークスペース切替・ダークテーマ・SCR-019 非波及・残存プロセス 0）が全件合格すること。

## 3. 全 E2E スイート

```powershell
cargo run --release -p ulide-perf -- e2e
```

期待結果：全件合格すること。

## 4. 性能・メモリ・サイズ検証

```powershell
cargo run --release -p ulide-perf -- gitperf --baseline target\ulide-perf\baseline-unit24-ulide.exe
cargo run --release -p ulide-perf -- run --kind auto --quick --no-push
cargo run --release -p ulide-perf -- soak --minutes 3
cargo run --release -p ulide-perf -- termperf --only tm6,tm7
```

期待結果：
- `gitperf` GP1〜GP6 全合格（起動 +10% 以内、S2 Git PWS 増 ≤ 1 MB、アイドル CPU ≤ 0.1%・再描画 0、入力遅延 p95 ≤ 16.7 ms・+10% 以内、自動更新 ≤ 2 秒、exe 増 ≤ 120 KiB・全体 ≤ 10 MB）。
- `run --kind auto --quick --no-push` で予算超過 0 件。
- `soak` 比 ≤ 1.10、`termperf` TM6/TM7 PASS。
