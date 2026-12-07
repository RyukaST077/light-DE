# Quickstart: 見た目と軽さの確かめ方

## 1. 自動の検査

```powershell
cargo test -p ulide-ui
cargo xtask ci
cargo build --release --workspace
target\release\ulide-perf.exe e2e --only theme
target\release\ulide-perf.exe e2e
```

期待：すべて合格。E2E は実アプリにキーを送るので、実行中は PC に触らない。

| E2E | 確かめること |
| -- | -- |
| E317 | 選択中のタブの上辺の線が、タブを替えると移る |
| E318 | F6 で、フォーカスのある領域だけに青い枠が付く |
| E319 | 検索バーの入力欄とボタンに二重の枠が付き、Tab で移る |
| E320 | ファイル名検索・行へ移動に影が無く、枠がある。行へ移動の誤りが赤い |
| E321 | ライトとダークを切り替えると、再起動せずに全領域が対応表の色になる |
| E322 | 60 秒放置して、描き直しが 0 回 |

## 2. 0.2.0 との比較（SC-001・SC-002）

基準機で行う。`v0.2.0` を別の作業ツリーでビルドし、**各版をその版の `ulide-perf` で測る**（research R-08）。順序は A・B・A を 5 組。

| 項目 | コマンド |
| -- | -- |
| コールド起動（管理者権限が要る） | `ulide-perf startup --cold --runs 20` |
| 文字入力 | `ulide-perf latency --samples 100` |
| PageDown | `ulide-perf latency --page --samples 100` |
| タブの切り替え | `ulide-perf latency --tab-switch --samples 100` |
| 検索語の入力 | `ulide-perf findperf` |
| アイドルのメモリと CPU、exe の大きさ | `ulide-perf idle`、`ulide-perf idle --s2` |

合格：各項目で B の中央値が A の 10 回の最大値以下。exe の増加が 16,384 B 以下。最後に正式測定（`ulide-perf run --kind formal`）で NFR-001〜008 を確かめる。
不合格なら、原因の変更を軽くするか外す。基準は緩めない。

## 3. 画面の確認（SC-006）

ライトとダーク × 表示スケール 100%・150%・200% の 6 通りで、ツリー・複数のタブ・`.rs` の選択と検索・ターミナル・競合バー・メニュー・ファイル名検索・行へ移動を撮り、PO が確かめる。特に見る点：ダークの黒い周り（R-03）、入力欄の文字と二重の枠の重なり（R-04）。

## 4. 配布物（FR-014・FR-015）

`cargo xtask package` の出力で、`THIRD_PARTY_LICENSES.txt` に design-tokens の MIT の全文、`README.txt` に出典と「デジタル庁の製品ではない」旨があることを確かめる。
