# Quickstart: 構文ハイライト（単位 #6）の確認手順

実装が終わった後に、受入条件（AC-035、SC-001〜SC-008）を確かめる手順。詳細な判定は contracts/ を参照する。
前提：単位 #1〜#3 が実装済み（ファイルを開く・別名保存・`ULIDE_PERF_OPEN`）。単位 #4（タブ）が入っていれば E104・E109・E111 は新しいタブで行い、入っていなければ同じタブで開き直す。

## 1. ビルドと自動テスト

```powershell
cargo build --release
cargo test -p ulide-core syntax       # L01〜L45、P01〜P05、C01〜C12、V01（contracts/core-syntax.md §2〜§4）
cargo test -p ulide-ui                 # V10〜V22（同 §5）
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

期待：すべて合格。V01（ランダム編集 1,000 列）は失敗したら種を表示する。

## 2. E2E（実アプリを SendInput と画面の取り込みで操作）

```powershell
target\release\ulide-perf.exe e2e --only syntax --shots target\ulide-perf\shots
```

期待：E100〜E114 がすべて PASS（contracts/perf-cli.md §2）。`--shots` に各ステップの画像が残る（E107・E109 の比較画像を含む）。

## 3. 性能（基準機 DEP-001、Release）

```powershell
target\release\ulide-perf.exe latency --file target\ulide-perf\data\s2_1000.rs --samples 100   # SC-004：p95 ≤ 16.7 ms
target\release\ulide-perf.exe open --runs 20 --file target\ulide-perf\data\s3_10mb.rs           # SC-005：中央値 ≤ 500 ms
target\release\ulide-perf.exe open --runs 20 --file target\ulide-perf\data\s3_10mb.txt          # 比較（US3-2）
target\release\ulide-perf.exe synmem                                                            # SC-007：≤ 1 MB
target\release\ulide-perf.exe startup --runs 20                                                 # SC-008：中央値 ≤ 100 ms
target\release\ulide-perf.exe idle                                                              # SC-008：PWS ≤ 30 MB、CPU ≤ 0.1%
```

- exe のサイズ：この単位の前後の `target\release\ulide.exe` のバイト数の差が 100 KB 以下（SC-008）。
- 結果は `specs/006-syntax-highlight/` の tasks.md の最終タスクに数値で記録する（原則 I：推測で「軽い」と言わない）。research.md R-14 の見積もりと大きく違えば R-14 を実測値で直す。

## 4. 目視の確認（任意）

1. `target\ulide-perf\data\ac035.rs` を開き、5 種類の色を目で確かめる。同じフォルダの `ac035.txt` は色が付かない。
2. `s3_10mb.rs` を開いて Ctrl+End → すぐに入力し、固まらないこと、末尾が少し遅れて色分けされることを確かめる。
3. タスクマネージャーで、放置中の CPU が 0% のままであることを確かめる（E114 と同じ）。
