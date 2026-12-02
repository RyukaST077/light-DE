# Quickstart: ファイルの新規・開く・保存（単位 #3）の確認手順

前提：単位 #1・#2（`specs/001-app-shell-skeleton`、`specs/002-text-editing-basics`）の実装が完了し、それぞれの quickstart が通っていること。
基準機（DEP-001）、表示スケール 100%、他のアプリを閉じた状態、標準ユーザー（管理者権限なし）。コマンドは Git Bash（`export PATH="$HOME/.cargo/bin:$PATH"`）。

## 1. ビルドと静的検査

```bash
cargo build --release
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo tree -p ulide-core -e normal
```

期待：すべて成功。`cargo test` に contracts/core-fileio.md の L01〜L20、N01〜N12、S01〜S17、P01〜P05、F01〜F24 が含まれ全件合格（SC-005）。
`ulide-core` の依存は `ulide-platform`・`ropey`・`unicode-segmentation` だけ（`windows` を含まない：原則 IV）。

## 2. 遅延ロードの確認（R-09）

```bash
dumpbin /imports target/release/ulide.exe | grep -iE "ole32|shell32|comctl32|bcrypt"
```

期待：4 つの DLL は「Section contains the following delay load imports」の側にだけ現れる（`dumpbin` は VS の開発者コマンドプロンプトから。無ければ `ulide-perf` の PE 検査で代用）。

## 3. ファイルの E2E（SC-003、SC-008）

```bash
target/release/ulide-perf e2e --only file --shots target/e2e-shots
```

期待：E40〜E59 がすべて `pass: true`（contracts/perf-cli.md §2）。終了コード 0。実行後、`target/ulide-perf/work/` の ACL・読み取り専用属性が元に戻っている。
単位 #1・#2 の E01〜E34 も続けて通ること：`ulide-perf e2e`（`--only` なし）。

## 4. 10 MB を開く（SC-001、NFR-007、AC-092）

```bash
target/release/ulide-perf open --runs 20
```

期待：`open_ms.p50 ≤ 500`、`failures` 0（Phase 0 では基準機ではない PC で 22.2 ms）。コールドの確認は Phase 0 `measure5.ps1 -RamMap` と同じ手順で、ファイルキャッシュを空にしてから 1 回ずつ実行する（記録のみ）。

## 5. 読み込み中の応答性（SC-002、NFR-009、AC-094 のファイル部分）

```bash
target/release/ulide-perf latency --during-open target/ulide-perf/data/max.txt --samples 100
```

期待：`input_latency_ms.p95 ≤ 100`、`hung: false`。

## 6. 保存中の強制終了（SC-004、AC-044）

```bash
target/release/ulide-perf savekill --runs 20
```

期待：`corrupt: 0`。`before`＋`after`＝20。

## 7. 後退がないこと（SC-007）

```bash
target/release/ulide-perf startup --runs 20 --cold
target/release/ulide-perf idle
```

期待：コールド起動の中央値 ≤ 100 ms、アイドル PWS ≤ 30 MB、アイドル CPU ≤ 0.1%、exe ≤ 10 MB。起動直後のスレッド数が単位 #2 と同じ（ワーカーが作られていない：`idle` の出力の `threads`）。

## 8. 目視（任意）

1. IDE を起動 → Ctrl+O → 日本語を含むファイルを開く → ステータスバー右に「UTF-8」「LF」。1 文字入力 → 「● 未保存」とタイトルの「●」→ Ctrl+S で消える。
2. 読み取り専用のファイルを開く → 「読み取り専用」→ 文字を打つと左端に I-006 が 5 秒表示される。

結果（各コマンドの JSON）は `specs/003-file-open-save/e2e-report.md` に記録する。
