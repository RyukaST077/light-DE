# Quickstart: 外部変更の検知・反映の確認手順

前提：単位 #1〜#9 が実装済み（#8 のツリー・名前一覧・`reload_begin`・`ULIDE_PERF_WORKSPACE`、#9 の `Tab.missing` と IDE 自身の操作）。
単位 #9 が未実装なら A-001 のとおり `Tab.missing` をこの単位で作る。基準機（DEP-001）、Release ビルド、管理者権限なし。

## 1. 自動テスト

```powershell
cargo test -p ulide-core                        # EC01〜EC18（BRL-005）、TR01〜TR14、WT01〜WT12、SE01〜SE08、TP01〜TP14、IP01〜IP10
cargo test -p ulide-platform --features fake    # FW01〜FW04
cargo test -p ulide-platform-win32              # FW10〜FW26（一時フォルダを使い、終わったら消す）
cargo test -p ulide-ui                          # K68〜K71、CB01〜CB10
cargo test -p ulide-app                         # XF01〜XF20、AX01〜AX24
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

期待：全件合格（契約：[core-external.md](contracts/core-external.md)、[platform-fswatch.md](contracts/platform-fswatch.md)、[ui-app-external.md](contracts/ui-app-external.md)）。

## 2. E2E（実アプリ、SendInput ＋ 画面の取り込み）

```powershell
cargo build --release
cargo run -p ulide-perf --release -- e2e --only watch     # E184〜E208
cargo run -p ulide-perf --release -- e2e                  # E01〜E208（後退がないこと）
```

期待：E184〜E208 がすべて合格（[perf-cli.md](contracts/perf-cli.md) §2）。

## 3. 性能の測定（spec SC-001・SC-002・SC-005〜SC-011）

```powershell
cargo run -p ulide-perf --release -- watchperf            # WP1〜WP9
cargo run -p ulide-perf --release -- idle --s2            # NFR-002・004（後退なし。ワークスペースを開くので監視あり）
cargo run -p ulide-perf --release -- latency --s2         # NFR-005（後退なし）
cargo run -p ulide-perf --release -- startup              # NFR-001（後退なし。起動時に監視を作らない）
cargo run -p ulide-perf --release -- idle                 # S1（後退なし）
(Get-Item target\release\ulide.exe).Length                # NFR-003（≤ 10 MB、増分を記録）
```

| 確認 | 合格 |
| -- | -- |
| ツリー・タブへの反映 | 中央値 ≤ 500 ms、最大 ≤ 2,000 ms（ASM-064） |
| 大量の変更（10,000 ファイル） | 応答なし 0、入力 p95 ≤ 100 ms、変更が止んでから 5 秒以内に一致 |
| IDE 自身の保存 | 再読み込み 0、一時ファイルの行 0 |
| アイドル（監視中） | 5 秒の CPU 時間 ≤ 5 ms、変更の処理 0 回、CPU ≤ 0.1% |
| メモリ | 監視による増加 ≤ 0.5 MB、大量の変更 100 回の後の追加 ≤ 0.5 MB、S2 で ≤ 30 MB |
| スレッド | 監視の対象が無いとき 0、あるとき 1 |
| 後退なし | コールド起動の中央値 ≤ 100 ms、S1・S2 のアイドル ≤ 30 MB・≤ 0.1%、入力 p95 ≤ 16.7 ms、exe ≤ 10 MB |

結果は `specs/010-external-change/e2e-report.md` に記録する。超えたら憲章 原則 I の削減策の順で直す（基準を緩めない）。

## 4. 手動の確認（数分）

1. 試験用のフォルダを開き、`a.rs` を開く。メモ帳で `a.rs` を書き換えて保存 → 2 秒以内に IDE の内容が変わり、ステータスバーに「再読み込みしました」。
2. IDE で `a.rs` を編集（保存しない）→ メモ帳で書き換えて保存 → タブに `⚠`、競合のバー。Alt+K → Ctrl+S → 上書きの確認が出る → キャンセル。
3. もう一度競合を作り、［ディスクから再読み込み］→ メモ帳の内容になる。
4. エクスプローラーで `a.rs` を削除 → タブに `[ディスク上に無し]`。ごみ箱から元に戻す → 表示が消える。
5. エクスプローラーで新しいファイル・フォルダを作る・名前を変える・消す → ツリーが 2 秒以内に追従する。
6. `git checkout` などで大量のファイルを変える → IDE は止まらず、終わってからツリーとタブが追いつく。
7. タスクマネージャーで、何もしていないときの CPU が 0%。ワークスペースとタブをすべて閉じると、監視のスレッドが無くなる（詳細表示のスレッド数が減る）。
8. ネットワークドライブのフォルダを開く → W-201 が出る場合も編集・保存はでき、外部で変わったファイルの保存で上書きの確認が出る（RSK-103：通知の受信は受入の対象外）。
