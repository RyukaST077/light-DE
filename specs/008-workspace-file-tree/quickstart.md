# Quickstart: ワークスペース・ファイルツリー・ファイル名検索の確認手順

前提：単位 #1〜#7 が実装済み（この単位は #5 のクリップボード・IME、#7 の `TextInput` と `search::fold` を使う）。基準機（DEP-001）、Release ビルド。

## 1. 自動テスト

```powershell
cargo test -p ulide-core       # X01〜X20（除外）、O01〜O12（自然順）、W01〜W16（ツリー）、Q01〜Q22（名前一覧）
cargo test -p ulide-platform --features fake   # D01〜D06（FakeFs の list_dir）、layout_owner の重なり
cargo test -p ulide-platform-win32             # D07〜D12（実際のフォルダの列挙。D08 は icacls を使う）
cargo test -p ulide-ui         # TV01〜TV22、QO01〜QO17、K57〜K61、メニューの有効項目
cargo test -p ulide-app        # AW01〜AW22
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

期待：全件合格（契約：[core-workspace.md](contracts/core-workspace.md)、[platform-fs-listdir.md](contracts/platform-fs-listdir.md)、[ui-tree-quickopen.md](contracts/ui-tree-quickopen.md)）。

## 2. E2E（実アプリ、SendInput ＋ 画面の取り込み）

```powershell
cargo build --release
cargo run -p ulide-perf --release -- e2e --only tree     # E134〜E158（初回は ws_100k の作成で数十秒）
cargo run -p ulide-perf --release -- e2e                 # E01〜E158（後退がないこと）
```

期待：E134〜E158 がすべて合格（[perf-cli.md](contracts/perf-cli.md) §2）。`ws_deny`・`ws_noaccess` の ACL は終了時に元へ戻る（`icacls <path>` で deny が残っていないこと）。

## 3. 性能の測定（spec SC-008〜SC-014）

```powershell
cargo run -p ulide-perf --release -- treeperf            # TP1〜TP5
cargo run -p ulide-perf --release -- idle --s2           # NFR-002・NFR-004（S2）
cargo run -p ulide-perf --release -- latency --s2        # NFR-005（S2、AC-090）
cargo run -p ulide-perf --release -- startup             # NFR-001（後退なし）
cargo run -p ulide-perf --release -- idle                # S1（後退なし）
(Get-Item target\release\ulide.exe).Length               # NFR-003（≤ 10 MB、増分を記録）
```

| 確認 | 合格 |
| -- | -- |
| 小さなフォルダの展開 | p95 ≤ 16.7 ms |
| 20,000 項目の展開 | 最初の表示 ≤ 100 ms、全件 ≤ 500 ms（中央値）、入力 p95 ≤ 100 ms、応答なし 0 |
| 10 万ファイルの一覧の作成 | ≤ 2,000 ms（中央値・温）、入力 p95 ≤ 100 ms、応答なし 0 |
| 10 万件の検索語の入力 | p95 ≤ 16.7 ms |
| メモリ | 展開 +2 MB 以下、一覧 +8 MB 以下、置き換え後は開いた直後 +2 MB 以下 |
| S2 | PWS ≤ 30 MB、CPU ≤ 0.1%、入力 p95 ≤ 16.7 ms |
| 後退なし | コールド起動の中央値 ≤ 100 ms、S1 のアイドル ≤ 30 MB・≤ 0.1%、exe ≤ 10 MB |

結果は `specs/008-workspace-file-tree/e2e-report.md` に記録する。

## 4. 手動の確認（数分）

1. 起動 → ツリーに「フォルダが開かれていません（Ctrl+Shift+O）」。Ctrl+P → ステータスバーに I-007。
2. Ctrl+Shift+O でこのリポジトリを開く → ツリーにルートと直下、`.git` が無い、`target` はある。フォーカスがツリー。
3. ↓ で `crates` → → → → → ... で `core\src\lib.rs` へ → Enter → タブで開いてエディタで入力できる。
4. Ctrl+P → `tabs` → `tabs.rs` が候補、Enter で開く。`zzz` で「該当するファイルはありません」。
5. Ctrl+B でツリーを隠して Ctrl+Shift+O → 同じフォルダ → ツリーが表示され、展開状態がリセットされている。
6. タスクマネージャーで、何もしていないときの CPU が 0%（ワークスペースを開いたまま）。
