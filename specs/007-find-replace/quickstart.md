# Quickstart: ファイル内検索・置換（単位 #7）の確認手順

前提：Windows 11 x86_64、`~/.cargo/bin` の cargo（`rust-toolchain.toml` の版）。単位 #1〜#6 が実装済み（単位 #4 のタブ、#5 のクリップボード・IME、#6 の `paint` の引数）。
詳細な期待値は [contracts/core-search.md](contracts/core-search.md)・[contracts/ui-findbar.md](contracts/ui-findbar.md)・[contracts/perf-cli.md](contracts/perf-cli.md)。

## 1. 自動テスト

```sh
cargo test -p ulide-core search     # S01〜S30、N01〜N16、B01〜B17
cargo test -p ulide-ui overlays     # T01〜T16、V01〜V12、M01〜M06、FIND_TIMER の値の重複なし
cargo test -p ulide-app find        # K01〜K24、F01〜F22
cargo test --workspace              # 単位 #1〜#6 のテストが変わらず通る（V05：バーなしの描画の命令列は不変）
cargo clippy --workspace -- -D warnings
```

期待：全件合格。`core`・`platform`・`ui` は `#![forbid(unsafe_code)]` のまま。

## 2. E2E（Release exe）

```sh
cargo build --release -p ulide-app -p ulide-perf
target/release/ulide-perf e2e --only find --shots target/ulide-perf/shots   # E115〜E133
target/release/ulide-perf e2e                                               # E01〜E133（後退がないこと）
```

- 測定中は PC に触らない。日本語 IME（0x0411）が無いと E131 は「測定失敗（2）」になる（単位 #5 と同じ扱い）。
- E124 は読み取り専用属性を付けたファイルを使い、終了時に外す。E130 はクリップボードの元の内容を戻す。

## 3. 性能・予算の記録

```sh
target/release/ulide-perf findperf          # SC-005（sync_p95 ≤ 16.7 ms）、SC-006（async_p95 ≤ 100 ms・hangs 0・settle ≤ 1 s）、SC-007（replace_all_ms・undo_ok）
target/release/ulide-perf startup           # NFR-001：中央値 ≤ 100 ms（後退なし）
target/release/ulide-perf idle              # NFR-002・004：PWS ≤ 30 MB、CPU ≤ 0.1 %
```

- exe の大きさ（`target/release/ulide.exe`）を単位 #6 の後と比べ、増分を記録する（見積もり +40〜80 KB：research R-14）。
- `findperf` の結果、R-01（検索の速さ）・R-05（すべて置換の時間・Undo のメモリ）の見積もりとの差を `e2e-report.md` に書く。すべて置換が 1 秒を超えた場合は R-05 の改善案（近い一致をまとめる）を検討事項として記録する（合否は「応答なし 0 回」と Undo で戻ること）。

## 4. 手動の確認（画面を見て）

1. `Foo foo FOO` のファイルで Ctrl+F → `foo`：3 か所の背景が薄い選択色、現在の一致に枠、右上のバーに `1/3`。
2. Alt+C で `1/1`、`bar` で「一致する箇所はありません」と検索語の赤い枠。
3. Ctrl+H、置換語 `bar` で Enter → 1 つ置換、Ctrl+Alt+Enter → ステータスバーに「2 件を置換しました。」、Ctrl+Z で戻る。
4. 読み取り専用のファイルで Ctrl+H：置換語・ボタンがグレーで押せない。
5. 10 MB のファイルで検索語を入力：入力は止まらず、「検索中…」の後に件数が出る。1 文字の検索語で「100,000+」。
6. 日本語 IME で検索語を入力：変換中の文字列が欄の中に表示され、確定で検索される。
7. バーを開いたまま 1 分放置：タスクマネージャーで CPU 0 %。

## 5. 設計書の更新（原則 VI、実装と同じ変更で）

plan.md「設計書との差分」の各項目を M-007・M-033・M-030・M-004・M-006・M-003・M-037、SCR-003 §1 に 1〜2 行ずつ注記する。
