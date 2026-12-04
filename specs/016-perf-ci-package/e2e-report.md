# 検証の記録：性能の自動測定・CI 品質ゲート・配布パッケージ（単位 #15）

実施日：2026-12-04。開発機（`is_reference=false`、Windows 10.0.26200、1920×1080 @144 Hz、論理 CPU 12）。
UI の無い開発用ツールのため、Playwright の代わりにコマンドを実際に実行して確かめた（tasks.md の Phase 9）。

## 1. 品質ゲート（US3：T016・T018、SC-004・SC-005・SC-010）

`cargo xtask ci`：9 段すべて `[ok]`、終了コード 0、全体 50.1 秒（SC-010：≤ 15 分）。

| 段 | 結果 | 時間 |
| -- | -- | --: |
| fmt | ok | 1.6 s |
| clippy | ok | 6.4 s |
| test | ok（2,678 件合格・失敗 0・ignored 11） | 37.8 s |
| scan | ok（178 ファイル、違反 0） | 0.3 s |
| deps-direction | ok（7 crate） | 0.0 s |
| decisions | ok（DEC 0 件） | 0.1 s |
| audit | ok（勧告 0 件、licenses・bans・sources 合格） | 1.5 s |
| build | ok | 0.1 s |
| package-check | ok（LICENSE 無しの警告：A-005） | 2.3 s |

禁止事項を一時的に入れたとき（すべて元に戻して再び合格を確認）：

| 入れたもの | 結果 |
| -- | -- |
| `core` に `unsafe {}` | `crates/core/src/lib.rs:30: unsafe-code unsafe`、exit 1 |
| コメント・文字列の中の `unsafe`・`std::net`・`RegSetValueExW`・`ShellExecuteW` | 検出なし、exit 0 |
| `ui` の `#![forbid(unsafe_code)]` を削除 | `forbid-unsafe`、exit 1 |
| `ui` に `std::net::TcpStream` | `network std::net`、exit 1 |
| `app` に `RegSetValueExW`・`ShellExecuteW`・`WinExec` | `registry-write` 1・`process-exec` 2、exit 1 |
| `core` → `ulide-ui` の依存 | `deps-direction ulide-core -> ulide-ui`、exit 1 |
| DEC（exception）の `approval_reason` 欠け | `missing key for type exception`、exit 1。補うと exit 0 |
| DEC の番号の重複 | `duplicate decision number`、exit 1 |
| `deny.toml` から MIT を外す | `error[rejected]: failed to satisfy license requirements`、exit 1 |

既存の DEC の変更・削除・名前変更（M・D・R）は単体テスト C07 で確かめた（既存の DEC が 0 件のため。A-010）。

## 2. 配布パッケージ（US4：T019、SC-006・SC-007）

- `cargo xtask package --check`：`ulide.exe` 2,438,144 B（≤ 10,000,000）、合計 2,453,842 B（≤ 20,000,000）、LICENSE 無しの警告で exit 0。
- `cargo xtask package`（LICENSE 無し）：exit 1、zip を作らない（FR-025）。
- 仮の LICENSE（試験用。終わってすぐ削除：A-005）で `cargo xtask package`：
  `target/ulide-0.1.0-x86_64-windows.zip` を作成。`tar -t` で `ulide.exe`・`LICENSE`・`THIRD_PARTY_LICENSES.txt`・`README.txt` の 4 つ、階層なし。
- 展開したフォルダ：合計 2,453,842 B。`README.txt`・`THIRD_PARTY_LICENSES.txt` は BOM（EF BB BF）＋ CRLF。
  一覧は 23 crate（`ropey`・`vte`・`unicode-*`・`windows*`、ビルド時の `proc-macro2`・`quote`・`syn`・`unicode-ident`：A-022）、`ulide-*`・開発用の crate は 0 件。見出しに生成日と `Cargo.lock` の SHA-256。
- 展開した `ulide.exe` を `startup --runs 3` で起動：3/3 成功（中央値 37.8 ms）。
- **ライセンス決定後（2026-12-04 PO：MIT、著作権者 light-DE contributors）**：ルートに `LICENSE`、workspace の全 crate に `license = "MIT"`、
  `deny.toml` の `[licenses.private]` を削除。`cargo xtask audit` 合格（workspace の crate も MIT として検査）。
  `cargo xtask package`：exit 0、`target/ulide-0.1.0-x86_64-windows.zip`（4 ファイル、階層なし）、`ulide.exe` 2,438,144 B、`LICENSE` 1,078 B、合計 2,454,862 B。展開した `LICENSE` がルートのものと同じことを確認。

## 3. 自動測定（US1：T020、SC-001・SC-002）

`ulide-perf run --kind auto --quick --records <一時的な bare リポジトリ> --push`（終了コード 1、全体 `indeterminate`）：

| 指標 | シナリオ | 値 | 基準目標 | 判定 |
| -- | -- | --: | --: | -- |
| startup_cold_ms | S1 | 失敗 5/5（管理者権限なし：A-007） | 100 | indeterminate |
| startup_warm_ms | S1 | 34.81 | — | recorded |
| idle_private_ws_mb | S1／S2 | 1.625／2.842 | 30 | pass |
| idle_cpu_pct | S1／S2／S2D | 0／0／0 | 0.1 | pass |
| input_latency_ms (p95) | S2 | 3.17 | 16.7 | pass |
| input_latency_e2e_ms (median) | S2 | 9.33 | — | recorded |
| open_10mb_ms (median) | S3 | 18.85 | 500 | pass |
| terminal_mem_delta_mb | S4 | 0.199 | 10 | pass |
| heavy_input_latency_ms (p95) | H1／H2 | 2.58／0.65 | 100 | indeterminate（H1：p95 ＞ 中央値 × 2）／pass |
| not_responding_count | H1／H2 | 0／0 | 0 | pass |
| exe_size_bytes／install_size_bytes | - | 2,438,144／2,453,842 | 10,000,000／20,000,000 | pass |

（ほかに記録のみの指標：idle_commit_mb、gpu_mem_mb（この機械では取れず null）、shell_mem_mb 3.827、total_mem_mb）
RPT-001 の表を標準エラーに出し、記録 `MR-20261204T015001Z-32c47881` を bare リポジトリの `perf-records` へ送信した（63eb11f）。

- **回帰（AC-084 前半）**：S3 の開く時間と S1 の PWS を半分にした試験用の基準値（`--baseline-file`）で実行 →
  `idle_private_ws_mb (S1) +96.3% regression`、`open_10mb_ms (S3) +95.5% regression`。
- **判定不能（AC-084 後半）**：起動しない実行ファイル（`--exe` にテキストファイル）で実行 → 測定は最後まで続き（66 秒）、13 指標が `indeterminate`、全体 `indeterminate`、終了コード 1（FR-004）。
  初回の実行では環境の収集（描画方式を調べる起動）の失敗で全体が止まったため、描画方式を `unknown` として続けるように直した。
- BRL-018 の決定表：単体テスト V01〜V14・B01〜B05（`cargo test`）で全条件列を網羅（NFR-019）。

## 4. 測定記録の追記（US2：T021、SC-003）

一時的な bare リポジトリで：

| 操作 | 結果 |
| -- | -- |
| `append baseline`（全体が indeterminate の測定） | `verdict is not pass`、exit 1、追記なし |
| `append correction --reason ""` | `reason must not be empty`、exit 1 |
| `append correction --target MR-none` | `target MR-none not found`、exit 1 |
| `append correction`（正しい） | 追記、exit 0 |
| `append raw <成果物の行>` | 追記、exit 0 |
| 同じ `append raw` をもう一度 | `id already recorded`、exit 1（直した：最初は重複した id を追記していた） |

3 つのコミットの差分はどれも `+1 −0`（`git show --numstat`）。既存の行の変更・削除は 0（AC-085）。
送信したときに手元の `perf-records` ブランチを進めていたのを、送信しないときだけ進めるように直した（試験の記録が手元に混ざらないように）。

## 5. 長時間試験（US5：T022、SC-008）

- `soak --minutes 3`（慣らし 3 周の後に開始時の値：A-024）：37 周、失敗 0、PWS 4.07 → 4.46 MB、比 1.10、exit 0。
- `run --kind soak --minutes 3`：`soak_mem_ratio` を判定・記録（慣らし前の版で 1.48 → `over_budget`。判定と記録の流れを確認）。
- **見つかった製品の課題（この単位の範囲外）**：慣らしの後も 1 周（ファイルを開く・1 文字入力・保存・閉じる、ターミナルで `dir`・閉じる）あたり約 10 KB ずつ PWS が増え続ける。
  8 時間（約 5,900 周）続くと NFR-012（比 ≤ 1.10）を大きく超える見込み。backlog の調査項目「1 文字ごとに PWS が約 8.5 KB 増え続ける」と同じ現象とみられる。
  週 1 回の長時間試験（perf.yml の schedule）で継続して検出される。backlog の調査項目に追記した。
- **その後の修正（2026-12-04）**：原因は (1) ステータスバーの行・列の文字列を打鍵ごとに UI のレイアウトキャッシュへ入れていたこと（日本語は 1 レイアウト約 6.5 KB）と、(2) 従来のヒープで使用中の量は一定のまま確保済みの量が増え続けたこと。
  行・列は枠 1 つを使い回し、推定に代替フォントの分を足し、マニフェストでセグメントヒープにした。`soak --minutes 3`：比 1.003〜1.005（PWS 3.54 → 3.56 MB）、E2E 288/288。backlog の調査項目を参照

## 6. 重くしない（US6：T023、SC-009）

- 配布する `ulide.exe`：単位の前のビルド（`baseline/unit15`）と今のソースからのビルドはどちらも 2,438,144 B。
  違いは 24 バイトだけで、PE ヘッダーのビルド時刻・デバッグ情報の時刻 3 か所・PDB の GUID（ビルドのたびに変わる値）。機械語は同じ。
- 起動（`startup --runs 20`、交互に 2 回）：前 34.16／33.50 ms、今 33.61／33.76 ms（差 −0.15 ms）。
- アイドル（`idle`）：PWS 1.53／1.56 MiB、CPU 0.00％／0.00％。

## 7. 既存の E2E（T024、SC-011）

`ulide-perf e2e`（全群、2026-12-04 11:27 開始）：**288/288 合格**、終了コード 0（E01〜E299 の全群。単位 #14 の完了時と同じ件数）。
IDE 本体のコードは変えていないため、回帰の確認として実行した。

再実行（2026-12-04、PWS の増加の修正と AC-076・AC-105 の補いの後）：**295/295 合格**、終了コード 0（E01〜E306。`--only keys` の E300〜E306 の 7 件を追加）。
`termperf --only tm8`：`orphans 0`（TM8（b）の測定側の不具合を直した。backlog の調査項目）。単体テスト 2,686 件合格、clippy（`-D warnings`）・fmt 問題なし。

## 8. 未確認・利用者の判断が要るもの

- GitHub 上での CI・自動測定の実行（push と自前ランナーの登録が要る：A-002・A-003・TBD-007）。
- ~~製品のライセンス（DEP-005）~~ → 2026-12-04 に MIT で決定、zip の作成まで確認（§2）。名称・OSS として公開するかは引き続き未定。
- コールドスタートの測定は管理者権限が要る（A-007）。自前ランナーで権限を与えるかは PO の判断。
- 長時間試験の 8 時間の本番（A-008）。§5 の PWS の増加は修正済み（§5）。
