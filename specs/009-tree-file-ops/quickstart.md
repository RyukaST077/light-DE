# Quickstart: ツリーからのファイル操作の確認手順

前提は、単位 #1〜#8 の実装と Windows 11 x64 の Release ビルド。通常の機能確認は開発機でも行える。単位 #9 の正式な性能判定には、2026-12-02 に PO が承認した Thirdwave RM5C-R36 を使う（DEP-001 の単位 #9 の測定条件）。

## 1. 自動テスト

```powershell
cargo test -p ulide-core       # NV01〜NV26（名前の検証）、DL01〜DL12（削除の計画）、TT01〜TT12（タブ）、W17〜W20、Q23〜Q27
cargo test -p ulide-platform --features fake   # FX01〜FX06、RB01〜RB03、layout_owner の重なり
cargo test -p ulide-platform-win32             # FX07〜FX14、RB04〜RB08（RB04・RB05 はごみ箱の項目を後始末する）
cargo test -p ulide-ui         # K62〜K67、CM01〜CM09、TN01〜TN20
cargo test -p ulide-app        # WF01〜WF28
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

期待：全件合格（契約：[core-fileops.md](contracts/core-fileops.md)、[platform-fileops-recycle.md](contracts/platform-fileops-recycle.md)、[ui-app-fileops.md](contracts/ui-app-fileops.md)）。

## 2. E2E（実アプリ、SendInput ＋ 画面の取り込み）

```powershell
cargo build --release
cargo run -p ulide-perf --release -- e2e --only ops      # E159〜E183
cargo run -p ulide-perf --release -- e2e                 # E01〜E183（後退がないこと）
```

期待：E159〜E183 がすべて合格（`subst` でごみ箱を使えないドライブを再現できない環境では E172・E173 が SKIP と記録され、§4 の手動確認で代える）。
実行の後、ごみ箱に `ops-` の項目が残っていない、`subst` に試験用のドライブが無い、`icacls` の deny が残っていないことを道具が記録する。

## 3. 性能の測定（spec SC-008〜SC-014）

```powershell
cargo run -p ulide-perf --release -- treeopperf --warm other  # TO1〜TO9
cargo run -p ulide-perf --release -- idle --s2           # NFR-002・004（後退なし）
cargo run -p ulide-perf --release -- latency --s2        # NFR-005（後退なし）
.\target\release\ulide-perf.exe startup --runs 20 --rammap 'C:\tools\RAMMap64.exe'  # 管理者 PowerShell。RAMMap の配置先に置き換える
cargo run -p ulide-perf --release -- idle                # S1（後退なし）
(Get-Item target\release\ulide.exe).Length               # NFR-003（≤ 10 MB、増分を記録）
```

コールド起動の測定は、RAMMap を起動できる管理者権限の PowerShell で行う。各試行の前に RAMMap でスタンバイリストをクリアする。`--rammap` を省いた起動時間は参考値として記録する。

| 確認 | 合格 |
| -- | -- |
| 名前入力の表示・入力 | p95 ≤ 16.7 ms |
| 小さなフォルダでの作成・名前変更 | 中央値 ≤ 100 ms、p95 ≤ 200 ms |
| 20,000 項目のフォルダでの作成 | 中央値 ≤ 500 ms、入力 p95 ≤ 100 ms、応答なし 0 |
| ごみ箱への移動（1 ファイル、2 回目以降） | 中央値 ≤ 1,000 ms |
| 10,000 ファイルのごみ箱への移動・1,000 ファイルの完全削除 | 入力 p95 ≤ 100 ms、応答なし 0 |
| メモリ（TO8、PWS） | 初回の移動 +3 MiB 以下。初回後から追加 20 回で +2 MiB 以下・追加 80 回で +3 MiB 以下。40 回後から 60・80 回後の高い方まで +0.75 MiB 以下。続く作成・名前変更 100 回は +0.5 MiB 以下、最終値は 30 MiB 以下 |
| 後始末 | 操作の前後で IDE ワーカー数が同じ、プロセス全体の 5 秒の CPU 時間 ≤ 5 ms。プロセス内スレッド総数も記録 |
| 後退なし | コールド起動の中央値 ≤ 100 ms、S1・S2 のアイドル ≤ 30 MB・≤ 0.1%、入力 p95 ≤ 16.7 ms、exe ≤ 10 MB |

正式測定では、DEP-001 の機種・OS ビルド・表示条件・電源条件を控える。各コマンドが出す JSON と終了コードを使って合否を確認し、exe のバイト数と前回の基準ビルドからの増分も記録する。起動の結果は `mode="cold"` と `runs=20`・`failures=0` を確認する。詳細は `specs/009-tree-file-ops/e2e-report.md` に記録する。基準を超えたら憲章 原則 I の削減策の順で直す。

## 4. 手動の確認（数分）

1. 試験用のフォルダを開き、ツリーで右クリック → ［新しいファイル］→ `hello.rs` → Enter → タブで開いて入力できる。
2. `hello.rs` を F2 → `hello` だけが選択されていることを確認 → `world` を入力して Enter → タブ名が `world.rs`。
3. `world.rs` を Delete → 確認の文言とキャンセルを確認する。ごみ箱への移動、タブの `[ディスク上に無し]`、OS のごみ箱からの復元は E170 の実機結果と画面でも確認できる。
4. 完全削除の再確認とキャンセルで残ることを E172・E173 の実機結果で確認する。ごみ箱なしを再現できず SKIP の場合は、ごみ箱を使わない USB メモリで AC-057 を確かめる。
5. 操作の後に何もしていないときの CPU をタスクマネージャーまたは5秒間のプロセス CPU 時間で確認する。IDE ワーカーの前後差は TO9 の結果で確認する。
