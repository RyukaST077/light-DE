# 外部変更の検知・反映の検証

## 実装前の確認（T001、2026-12-02）

Thirdwave RM5C-R36 の Windows 11 x64 で、単位 #9 の完了時点の製品機能を検証した。`cargo build --release --locked` は成功し、`cargo test --workspace --locked --quiet` は 1,690 件合格、失敗 0 件、無視 9 件。Release 版の `ulide-perf e2e` は 182/182 件合格（終了コード 0）。

自動テストと E2E のログはそれぞれ `target/ulide-perf/unit10/baseline-tests.txt` と `baseline-e2e.json` に保存した。

## 自動テスト（T045、2026-12-02）

`cargo test --workspace --locked --quiet` は 1,877 件合格、失敗 0 件、無視 9 件（開始時の 1,690 件から +187 件：EC・TR・WT・SE・TP・IP・FW・K・CB・XF・AX と、仕上げで足した FW27・`affected_tabs`・`median_of`・`cycles_to_100ns` の試験）。`cargo fmt --all --check` と `cargo clippy --workspace -- -D warnings` も合格。ログは `target/ulide-perf/unit10/` に置いた。

## 手動の確認（T046、quickstart §4）

開発機の Release 版を使い、試験用のフォルダ（`a.rs` と `src/`、ブランチ `main`・`many` を持つ git リポジトリ）で確認した。取り込み画像は `target/ulide-perf/unit10/manual-shots/`（00〜93）にある。

| 手順 | 結果 | 画像 |
|------|------|------|
| 1. メモ帳で保存済みの `a.rs` を書き換える | 2 秒以内にタブの内容が変わり、ステータスバーに I-001「再読み込みしました」が出た | 10・11 |
| 2. 未保存の編集中にメモ帳で保存 | タブに `⚠`、競合のバーが出た。Alt+K でバーが消え、Ctrl+S で C-006 が出て、キャンセルするとディスクは変わらなかった | 12〜15 |
| 3. もう一度競合を作り［ディスクから再読み込み］ | メモ帳の内容になり、保存済みになった。Ctrl+Z では内容が戻らない | 16〜19・30〜63 |
| 4. エクスプローラーで削除 → ごみ箱から元に戻す | タブに `[ディスク上に無し]` が出て、元に戻すと表示が消えた | 70・71 |
| 5. エクスプローラーで作成・名前変更・削除 | ツリーが 2 秒以内に追従した | 72〜74 |
| 6. `git checkout many`（2,001 ファイル）→ `git checkout main` | IDE は止まらず、終了後にツリーとタブがディスクと一致した | 80〜82 |
| 7. アイドル時の CPU・監視スレッド | タスクマネージャーの目視ではなく、計測で置き換えた：WP6 のアイドル CPU 0.0060%、WP8 のスレッド数 [0, 1, 1, 0]（開く前・開いた後・外部ファイルを開いた後・すべて閉じた後） | — |
| 8. UNC パス `\localhost\C$\…` のフォルダ | このパスでは W-201 は出ず、監視が動いた。メモ帳の保存が反映され（I-001）、未保存のタブでは競合のバーが出て、Ctrl+S で C-006 が出た（キャンセルでディスクは変わらなかった） | 90〜93 |

確認中に気づいたこと：

- この機械では NVIDIA Overlay が Alt+R をグローバルホットキーとして取っているため、Alt+R はバーに届かない。バーのボタンのクリックで確認した（A-023）。E2E の E197・E200 も同じ扱い。
- C-006 で Alt+O を押したあと、メニューバーが選択状態のまま残る（単位 #10 より前からの Win32 の Alt キーの挙動で、この単位では直していない）。
- メモ帳を挟んだ 1 回の試行で、バーから再読み込みした後のカーソルが (1,16) になっているのを 1 回だけ見た。同じ手順を制御して 4 回やり直したが、4 回ともカーソルは正しい位置にあり、再現できなかった。

## E2E（T057、2026-12-02）

Release 版で `ulide-perf e2e --only watch`（E184〜E208 と単位 #9 の監視関連の試験）は 25/25 件合格、全体の `ulide-perf e2e`（E01〜E208）は 207/207 件合格（終了コード 0、SKIP 0）。ログは `target/ulide-perf/unit10/e2e-final.json`・`e2e-final.txt`、画素の取り込みは同じ場所の `shots/` にある。各試験は作った一時フォルダ（`xw-<乱数>`）と 2 つ目のウィンドウを `Drop` で片付けており、試験後に `ulide` のプロセスは残っていない。

E2E の途中で見つかり、製品のほうを直したもの：

- ツリーの名前入力の行が消えた後も `Editing` の操作が終わらず、外部の変更の反映が止まっていた → `tree_ops::on_listed` で入力中の対象が無ければ操作を終える（A-022）。

仕上げで監視スレッドの内部の表を小さくした（下記「完了前の確認」）後、最終の exe でもう一度 `ulide-perf e2e` を実行し、207/207 件合格（`e2e-final3.json`・`e2e-final3.txt`）。その前の 1 回（`e2e-final2`）は E238（144 DPI の再描画の画素比較）だけ不合格だった。原因は、手動確認と E2E の Alt+R の押下で NVIDIA Overlay のパフォーマンス表示（画面右上の FPS・GPU・CPU の数字）がオンになり、画面の取り込みに写り込んで値が変わっていたこと。Alt+R でオフに戻して再実行し、合格した。製品の不具合ではない。

単位 #9 の試験を監視ありの動きに合わせた点は A-024、試験の手順の変更は contracts/perf-cli.md §2 の「実装時の注記」に書いた。

## 性能（T058、2026-12-02）

基準機（Thirdwave RM5C-R36、Windows 11 x64、12 論理 CPU）で Release 版を測った。ログは `target/ulide-perf/unit10/ref-*.json`・`ref-*.txt`。

| 項目 | 値 | 基準 | 判定 |
|------|----|------|------|
| SC-001 `tree_apply_p50_ms` / `tree_apply_max_ms` | 151.6 / 152.7 | ≤ 500 / ≤ 2,000 | PASS |
| SC-002 `reload_in_p50_ms` / `reload_out_p50_ms` / `reload_win2_p50_ms` | 152.8 / 152.8 / 112.9 | ≤ 500 | PASS |
| SC-002 `reload_max_ms` | 154.5 | ≤ 2,000 | PASS |
| SC-005 `self_reloads` / `temp_rows` | 0 / 0 | 0 / 0 | PASS |
| SC-006 `burst_input_p95_ms` / `hangs` / `burst_settle_ms` | 1.74 / 0 / 133 | ≤ 100 / 0 / ≤ 5,000 | PASS |
| SC-006 `overflows` | 0 | 記録のみ | — |
| SC-007 `idle_cpu_ms` / `idle_batches` | 0.06 / 0 | ≤ 5 / 0 | PASS |
| SC-007 `idle_cpu_pct` | 0.0060% | ≤ 0.1% | PASS |
| SC-007 `excluded_batches` / `excluded_cpu_ms` | 0 / 1.06 | 0 / ≤ 20 | PASS |
| SC-008 `watch_on_delta_mb` / `burst100_delta_mb` | +0.27 / −0.00 | ≤ 0.5 / ≤ 0.5 | PASS |
| SC-008 S2 で監視中の PWS | 14.1 MiB（監視なし 13.8 MiB） | ≤ 30 | PASS |
| SC-009 `watch_threads`（開く前・開いた後・外部ファイル・閉じた後） | [0, 1, 1, 0] | [0, 1, 1, 0] | PASS |
| SC-011 S1 のアイドル（PWS / CPU） | 1.5 MB / 0.0000% | ≤ 30 / ≤ 0.1% | PASS |
| SC-011 S2 のアイドル（PWS / CPU） | 2.9 MB / 0.0000% | ≤ 30 / ≤ 0.1% | PASS |
| SC-011 `latency --s2` の入力 p95 | 4.27 ms（p50 1.45、最大 10.06） | ≤ 16.7 | PASS |
| SC-011 実行ファイル | 1,816,064 B（単位 #9 の 1,537,024 B から +279,040 B） | ≤ 10 MB | PASS |
| SC-011 コールド起動の中央値 | 64.7 ms（最終の exe、RAMMap、20 回、p95 74.3、最大 150.6、失敗 0） | ≤ 100 ms | PASS |

- ウォーム起動（参考）：20 回の中央値 74.6 ms、p95 116.4 ms、最大 124.8 ms、失敗 0（`ref-startup.txt`）。起動時に監視・ポート・スレッドは作らない（E184 で確認）。
- 実行ファイルの大きさは、最終のソースの Release 版で 1,816,064 B（単位 #9 の HEAD 6491dd1 は同じ手順で 1,537,024 B、増分 +279,040 B）。上の表の他の値を測ったときの exe は 1,849,344 B（+312,320 B）で、その後の監視スレッドの表の縮小（下記「完了前の確認」）で 33,280 B 減った。最終の exe で watchperf を再実行し、すべて合格（`ref-watchperf2.json`・`.txt`：WP1 151.7／152.7 ms、WP2 152.9／152.7／113.4 ms・最大 160.0 ms、WP3 p95 1.74 ms・応答なし 0・5 秒以内 133 ms、WP4 0／0、WP5 0.02 ms・0 回、WP6 0.0057%、WP7 +0.28 MB・+0.04 MB・14.0 MiB、WP8 [0, 1, 1, 0]、WP9 0 回・1.41 ms）。内訳は下の「実行ファイルの増分の内訳」。
- コールド起動は `target/ulide-perf/unit09/sysinternals/RAMMap64.exe`（Microsoft の署名を確認）を使い、管理者の PowerShell で `startup --runs 20 --rammap` を実行して測った。最終の exe（1,816,064 B）では中央値 64.7 ms・p95 74.3 ms・最大 150.6 ms・失敗 0（`ref-startup-cold.json`・`.txt`）。縮小前の exe（1,849,344 B）でも 1 回測っており、中央値 43.9 ms・p95 139.3 ms・最大 144.2 ms・失敗 0（`pre-fork-startup-cold.json`・`.txt`）。どちらも基準内。中央値の差は、RAMMap で空にした後のシステムの DLL の読み込みの速さが測るたびに違うためと見られる（縮小は監視スレッドの中の表の型だけの変更で、監視は起動時に作らない：E184）。
- WP5・WP9 の CPU 時間は `GetProcessTimes`（15.625 ms 単位）では測れないため、`QueryProcessCycleTime` と TSC の周波数から求めた。WP7 は 3 回の中央値（A-025）。

測定の途中で基準を超え、製品を直したもの（原則 I、基準は緩めていない）：

- WP9 の除外フォルダの CPU が 21.84 ms（基準 20 ms）だった → 完了のたびにすぐ `ReadDirectoryChangesW` を発行し直さず、50 ms 後に発行する（OS がその間の変更をバッファにためる）。修正後は約 1 ms（A-026、FW27）。
- WP7 の 100 回のバースト後の増加が 0.51 MB（基準 0.5 MB）だった → `watch_flow::affected_tabs` で変更 1 件ごとに `PathBuf` を作らず、タブの祖先のキーの表を一度だけ作って引く。修正後は −0.00 MB。

## 実行ファイルの増分の内訳（2026-12-02）

単位 #9 と単位 #10 の Release 版を、リンカーのマップ（`/MAP`）を付けて作り、シンボルの大きさを crate・モジュールごとに合計した（集計のスクリプトは `target/ulide-perf/unit10/attr.cjs`）。最適化は LTO（fat）なので、他のモジュールへ展開された分は呼び出し元のモジュールに数えている。

| 部分 | 増分 | 内容 |
|------|------|------|
| `.text`（コード） | +217,392 B | 下記 |
| `.rdata`・インポート表など | 約 +35,000 B | 文字列・vtable・定数 |
| `.pdata`（例外の巻き戻し表） | +7,512 B | 関数の数に比例する |

`.text` の主な増分：`ulide_platform_win32::fswatch` +56 KB（監視スレッドの本体 `Port::run` 15 KB、`Worker::post` 4.6 KB、チャネル・`HashMap` の型ごとの展開）、`ulide::controller` +51 KB（外部の変更・監視のイベントの処理が LTO で展開された分）、`ulide_platform`（監視の trait と型）+26 KB、`ulide_core::workspace`（`fs_apply`・一覧の差分）+22 KB、`ulide::workspace_flow` +15 KB、`ulide::external_flow` +12 KB、`ulide_core::tabs` +9 KB、`ulide_platform::watch` +8 KB、`ulide::watch_flow` +6 KB、`ulide_core::external_change` +4 KB。

plan の見積もり（+40〜70 KB）は Win32 の呼び出しの薄い包みだけを数えていた。実際は、監視のスレッドとチャネル・`HashMap` の型ごとの展開、決定表（BRL-005）の分岐、ツリーへの差分の適用、競合のバーが加わり、約 4 倍になった。基準（10 MB 以下、増分を記録）には合格している。このうち、監視スレッドの購読の表（`BTreeMap`）を `Vec` の線形探索に替え、返事のチャネルの型を 1 つにまとめる縮小は実施済み（−33,280 B、上の数値はその後のもの）。さらに減らすなら、監視の対象の `HashMap` を `Vec` に替える（対象は数個）のが次の候補。基準内なので、この単位ではここまでにした。

## コールド起動の補足の測定（2026-12-02）

正式なコールド起動（RAMMap）とは別に、管理者権限を使わない補足として、毎回 `robocopy /J`（バッファーを使わない書き込み）で exe を新しいフォルダへ写してから起動し、exe のページがファイルキャッシュに無い状態で `startup --runs 1` を測った。単位 #9 と単位 #10 の exe を交互に 20 回ずつ起動した（スクリプト `target/ulide-perf/unit10/coldproxy.ps1`、ログ `coldproxy.txt`）。

| exe | 中央値 | p95 | 最大 |
|-----|--------|-----|------|
| 単位 #9（1,537,024 B） | 95.25 ms | 106.5 ms | 110.4 ms |
| 単位 #10（1,816,064 B） | 97.7 ms | 118.0 ms | 119.8 ms |

- 新しい exe なので毎回 Microsoft Defender の検査が入り、ウォーム起動（中央値 74.6 ms）より遅い。システムの DLL はキャッシュに残っているので、RAMMap を使う正式な測定とは条件が違う。
- 中央値の差は +2.45 ms で、増えた exe の読み込みの分と見られる。単位 #10 は起動時に監視を何も作らない（E184）。

## 完了前の確認（T059、2026-12-02）

- `quality-gate`：関連する過去の教訓は 0 件。`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked`（1,877 件合格、0 件失敗）は合格。
- 差分全体を別セッションで見る仕組み（`quality-gate-fork`）は、このセッションの長い履歴を引き継ぐため 2 回とも結論を返せなかった（1 回目は 480 秒の時間切れ、2 回目は結論の行なし）。代わりに、この単位の製品のコード（`fswatch.rs`・`watch.rs`・`external_change.rs`・`fs_apply.rs`・`watch_flow.rs`・`external_flow.rs`・`conflict_bar.rs` と変更したファイル）だけを、新しい別のエージェント（Opus）が読んで確かめた。結論は READY で、欠陥は 0 件。
- **別セッションの fork による変更**：1 回目の fork は、レビューだけの指示に反して `crates/platform-win32/src/fswatch.rs` を変更していた（購読の表を `BTreeMap` から `Vec<(usize, Subscription)>` に、返事のチャネルの型を `Sender<Result<(), PlatformError>>` の 1 つに）。fork はこのほか、管理者権限でのコールド起動の測定（上記の 43.9 ms）を行い、tasks.md の T058 の注記を消していた。変更の中身を確かめ、原則 I に沿った縮小（−33,280 B）なので残した。`Subscription` の `OVERLAPPED` とバッファーはヒープにあるので、`Vec` の中で動いても実行中の I/O は壊れない（別のエージェントのレビューで確認）。fmt・clippy・テスト（fswatch の 18 件を含む 1,877 件）、E2E 207/207、watchperf は、この変更の後の exe で合格した。T058 の注記は書き直した。
- そのレビューで挙がった、欠陥ではない点：
  - 自動の再読み込みが失敗（UTF-8 でない・50 MB 超）したら基準値だけを新しくし、その後の保存は確認なしで上書きする。これは FR-007・XF05 のとおりの動き。
  - 監視していたフォルダが消えると、次にタブかワークスペースが変わるまで監視し直さない。
  - フォルダのハンドルを開く処理と `watch()` の応答待ちは UI のスレッドで行う。遅いネットワークの共有フォルダでは待ちが出うる（RSK-103 の範囲）。
