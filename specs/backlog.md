# Feature Backlog

Derived from `docs/`. One row per feature unit. Run `/feature-specify <unit>` to spec a unit.

機能 ID（FNC）は `docs/01_Project_Design/05_Feature_List.md` §3.1。各単位の要件（FR / AC / NFR）は同書 §3.2 と
`docs/01_Project_Design/01_Requirements.md`、画面・モジュールは `docs/02_Detailed_Design/` を参照する。
並びはおおむね実装の依存順（先の単位の上に後の単位が乗る）。

| # | Unit | Source docs | Spec | Plan | Tasks | Implement | Feature dir |
|---|------|-------------|------|------|-------|-----------|-------------|
| 1 | 起動・画面構成・キー操作の骨格（FNC-001、002、034） | 05 §3.1／01 FR-001、FR-002、FR-063、NFR-001〜004／SCR-001／M-001、M-020〜022、M-029、M-034、M-035 | ✅ | ✅ | ✅ | ✅ | specs/001-app-shell-skeleton |
| 2 | テキスト編集の基本：入力・カーソル・選択・Undo・行番号・Unicode／高 DPI（FNC-016、018、019、024） | 05 §3.1／01 FR-021、022、024〜026、040、041、NFR-005／M-004〜006、M-030 | ✅ | ✅ | ✅ | ✅ | specs/002-text-editing-basics |
| 3 | ファイルの新規・開く・保存と文字コードの維持（FNC-012〜015、036） | 05 §3.1／01 FR-015〜020、032〜037、068、BRL-001〜003、NFR-007／M-009、M-028／IF-007、IF-009 | ✅ | ✅ | ✅ | ✅ | specs/003-file-open-save |
| 4 | タブ管理（FNC-022） | 05 §3.1／01 FR-030、031、038、BRL-006／SCR-001、SCR-008／M-010 | ✅ | ✅ | ✅ | ✅ | specs/004-tab-management |
| 5 | クリップボードと日本語 IME 入力（FNC-017、023） | 05 §3.1／01 FR-023、039／IF-003、IF-005／M-023、M-024 | ✅ | ✅ | ✅ | ✅（T050 合格：2026-11-30、M-11 の修正の後 `ime --cycles 30` の PWS の増加 0.41 MB、E2E 103/103。人の確認 T046・T047・T049 は未了。e2e-report.md） | specs/005-clipboard-ime |
| 6 | 構文ハイライト（FNC-020） | 05 §3.1／01 FR-027／M-008 | ✅ | ✅ | ✅ | ✅（T032〜T038 合格：2026-11-30、E100〜E114 15/15・全体 103/103、exe +47.0 KB、synmem 0.98〜1.00 MB（行状態の確保を修正）。e2e-report.md） | specs/006-syntax-highlight |
| 7 | ファイル内検索・置換（FNC-021） | 05 §3.1／01 FR-028、029、BRL-012／SCR-003／M-007 | ✅ | ✅ | ✅ | ✅ E2E 122/122。SC-005（findperf sync p95 44.84〜53.41 ms ＞ 16.7）は全画面の描き直しの費用が原因のため #16 に引き継ぎ（PO 判断 2026-11-30） | specs/007-find-replace |
| 8 | ワークスペース・ファイルツリー・ファイル名検索（FNC-009〜011） | 05 §3.1／01 FR-010〜014、BRL-011／SCR-002、SCR-016／M-011、M-031 | ✅ | ✅ | ✅ | ✅（T053・T063〜T065 合格：2026-11-30、E134〜E158 25/25・全体 147/147、treeperf TP1〜TP5 PASS、idle/latency --s2 PASS、exe 1,385,472 B。e2e-report.md） | specs/008-workspace-file-tree |
| 9 | ツリーからのファイル操作：作成・名前変更・削除（FNC-025〜027） | 05 §3.1／01 FR-042〜047、BRL-009／SCR-012、SCR-013／IF-004 | ✅ | ✅ | ✅ | ✅ 62/62（2026-12-02）。全体 E2E 182/182、基準機で TO1〜TO9・S1/S2 idle・S2 入力遅延・コールド起動・exe サイズが合格。e2e-report.md 参照 | specs/009-tree-file-ops |
| 10 | 外部変更の検知・反映（FNC-028） | 05 §3.1／01 FR-048〜051、BRL-005／SCR-010、SCR-011／IF-002／M-012、M-027 | ✅ | ✅ | ✅ | ✅（E2E 207/207、watchperf 全 PASS。コールド起動 64.7 ms） | specs/010-external-change |
| 11 | 未保存内容の退避・復元とエラーログ（FNC-006〜008） | 05 §3.1／01 FR-006〜009、NFR-011／SCR-007／M-014、M-015／TBL-002〜004 | ✅ | ✅ | ✅ | ✅（E2E 231/231、recoveryperf RP1〜RP9 全 PASS、recoverykill 20/20。exe +235.5 KB（SC-015 は PO 判断で ≤ 250 KB）） | specs/011-recovery-errlog |
| 12 | ターミナル（FNC-004、029〜032） | 05 §3.1／01 FR-005、052〜060、NFR-008〜010／SCR-014／IF-001／M-017〜019、M-026、M-032 | ✅ | ✅ | ✅ | ✅ 2026-12-03 E2E 253/253（E243〜E264 22/22）、termperf TM1〜TM10 PASS（エコー p95 9.08 ms・IDE の中 0.31 ms、H2 の入力 0.61 ms、S4 +0.23 MB、スクロールバック +2.61 MB、強制終了 ×100 のターミナルの分 +0.91 MB、残存 0、入力の後退 +0.10 ms）、termbench 92 ms、exe +203,264 B。起動・idle は前のビルドと差なし（コールドの起動は未測定）。e2e-report.md §4・§5 | specs/013-integrated-terminal |
| 13 | 設定・テーマ・フォント（FNC-033、035） | 05 §3.1／01 FR-061、062、064〜067、BRL-016／SCR-004／IF-008／M-013／TBL-001 | ✅ | ✅ | ✅ | ✅ 2026-12-04 E2E 273/273（E265〜E284 20/20。全群の 1・2 回目は E181 のごみ箱への移動が間欠的に失敗、3 回目に全合格）、単体 2,544 件合格、settingsperf SP1〜SP6 PASS（load 中央値 0.31 ms、起動の差 ≤ +1.2 ms、idle の PWS −0.10 MB、［OK］→再描画 p95 51.1 ms、設定画面の表示 107 ms）、入力の後退なし、exe +164,352 B（上限を 170 KiB に改定）。e2e-report.md §3〜§5 | specs/014-settings-theme-font |
| 14 | 終了処理と複数起動（FNC-003、005） | 05 §3.1／01 FR-003、004、069、BRL-006、BRL-015／SCR-005、SCR-006／M-016 | ✅ | ✅ | ✅ | ✅ 2026-12-04 E2E 288/288（E285〜E299 15/15、既存の E79・E241・E225・E264 を終了の確認に合わせて直した）、単体 2,575 件合格、exitperf EX1 PASS（Alt+F4 → 消えるまで 5.9 ms・終了 34.6 ms）、AC-007 の 4 秒で残り 0、起動の差 −0.2 ms、idle の差なし、入力 p95 の差 +0.32 ms（latency、交互 2 組）、exe +13,312 B。e2e-report.md | specs/015-exit-multi-instance |
| 15 | 性能の自動測定・CI 品質ゲート・配布パッケージ（FNC-037〜040） | 05 §3.1／01 FR-070、071、NFR-003、006、016、019／M-037〜039／TBL-005、TBL-007 | ✅ | ✅ | ✅ | ✅ 2026-12-04 `cargo xtask ci` 9 段合格（テスト 2,678 件、50 秒）、禁止事項 9 種の検出を確認、`run --kind auto --quick` で 15 指標の判定・RPT-001・一時リポジトリへの追記（差分は追加行だけ）、回帰・判定不能・基準値の拒否・重複 id の拒否を確認、zip 4 ファイル（2,454,862 B。製品のライセンスは 2026-12-04 に MIT で決定し、ルートの LICENSE で zip を作成）、soak 3 分（比 1.10、周ごとの PWS の増加を調査項目に追記）、配布する exe は機械語が不変、E2E 288/288。GitHub 上での実行は push とランナーの登録の後（A-002・A-003）。e2e-report.md | specs/016-perf-ci-package |
| 16 | 全画面の描き直しの高速化（PO 判断 2026-11-30） | NFR-005、ADR-019（dwrite-gdi）／M-022、M-030／specs/004 e2e-report（タブ切替・PageDown）、specs/007 e2e-report §4.3（findperf SC-005） | ✅ | ✅ | ✅ | ✅ 2026-12-01（PO 判断 2026-12-01：描画の速さは CPU を温めて判定・冷えた値は参考）findperf sync p95 9.16〜12.29・PageDown 3.54〜4.02・タブ切替 3.94〜4.07 ms（冷えた CPU：52.5／21.2／25.4）。文字入力は同じ時間帯の A/B で +0.14 ms。idle CPU 0.00・PWS 1.42 MB・exe +15,360 B・起動 54 ms・E2E 157/157。e2e-report.md §7。アイドル復帰は DEP-001 で再確認 | specs/012-fast-full-repaint |
| 17 | VS Code に揃えたショートカット（PO 判断 2026-12-06、0.2.0） | 01 ASM-059、FR-063、AC-076、NFR-020／SCR-001、SCR-004／M-010、M-030、M-034／docs/test-records/AC-076_AC-105.md | ✅ | ✅ | ✅ | ✅ 2026-12-06 `cargo xtask ci` 合格、E2E 305/305（keys 17/17、E307〜E316 追加）、exe +43,008 B（≤ 64 KiB）、quick 測定：warm 起動 51.75 ms・idle PWS 1.64 MB・入力 p95 2.38 ms・H1 p95 6.84 ms（コールド起動は管理者権限なしのため未測定）、soak 3 分 比 0.987 | specs/017-vscode-keybindings |
| 18 | デジタル庁デザインシステムに沿った見た目（PO の依頼 2026-12-07） | 01 FR-061、AC-074、ASM-061、ASM-102、NFR-001〜008、NFR-020／00_Screen_Common §3.1、§3.8〜3.10／SCR-001〜003、SCR-010／M-022、M-029〜M-035 | ✅ | ✅ | ✅ | 中止 2026-12-07（PO 判断：DADS の配色は見づらいため不採用）。縦のつまみの描き方と、行へ移動の誤りの色だけを採用。e2e-report.md §7 | specs/018-dads-visual-design |
| 19 | 複数ターミナルのタブ（PO の依頼 2026-12-07） | 01 §7.3 TM-04（複数ターミナルだけ）、FR-004、005、052〜060、NFR-008〜010／04 §8.1、ASM-110／SCR-001、SCR-006、SCR-014／M-019、M-026、M-029、M-032、M-034 | ✅ | ✅ | ✅ | ✅ 2026-12-08 `cargo xtask ci` 合格、E2E 323/323（E323〜E340 追加）、termperf TM8・TM11〜TM15 PASS（1 つ追加 +0.14 MB、10 個 +1.26 MB、切り替え p95 0.71 ms、残存 0）、exe +35,328 B（≤ 64 KiB）。通常の起動・idle は前のビルドと差なし、入力 p95 +3.0%（受け取り → 描き終わり）。未測定：コールド起動（管理者権限なし）、画面に出るまでの入力の遅延。未確認：JIS 配列の Ctrl+Shift+@。e2e-report.md §3・§4 | specs/019-terminal-tabs |
| 20 | ターミナル専用のウィンドウ（PO の依頼 2026-12-07。別プロセスで起動し、実行中のターミナルの移動はしない：PO 判断 2026-12-07） | 01 FR-069、FR-052〜060、NFR-001、NFR-002（要件への追加が必要）／SCR-001／#19 の後 | ✅ | ✅ | ✅ | ✅ 2026-12-08 `cargo xtask ci` 合格、E2E 341/341（E341〜E358 追加）、termperf TM16〜TM19 PASS（開くまで 33.8 ms、2.08 MB、待機 CPU 0.000%、入力 p95 0.30 ms、開閉後の IDE +0.03 MB）、exe +25,088 B（≤ 32 KiB）。通常の起動・idle は前のビルドと差なし、入力 p95 −0.3%。未測定：コールド起動（管理者権限なし）。未確認：JIS 配列の Ctrl+Alt+Shift+@、100% 以外の表示倍率。e2e-report.md §3・§4 | specs/020-terminal-window |
| 21 | Git の状態表示：ブランチ・ツリー装飾・ガター差分（PO の依頼 2026-12-09、GT-01 基礎） | 01 §7.3 GT-01、BREQ-009、ASM-031（改訂）、ASM-042、ASM-059、CON-004〜006、NFR-001〜005・013・014・018・020／04 §8.1／SCR-001／M-011、M-012、M-029〜031、M-034 | ✅ | ✅ | ✅ | ✅ 2026-12-16 `cargo xtask ci` 全 9 段合格、E2E `--only git` 16/16（E359〜E374）・`--only watch` 25/25・`--only repaint` 10/10 合格（全群初回 350/357：E185・E191・E204 を修正解消、E252 は変更前ビルドでも同一再現の環境差）、gitperf GP2〜GP6 PASS（S2 Git PWS 2.91 vs 2.91 MB 差 -0.00 MB、アイドル CPU 0.0000%・画面更新 0、入力 p95 2.40 ms -7.7%、保存更新最大 397.8 ms・外部 checkout 最大 482.2 ms、exe +100,864 B ≤ 100 KiB）、GP1 起動・アイドル合格、quick 測定はコールド起動（管理者権限なし）以外の全 14 指標 PASS。未確認：コールド起動、他アプリ非占有環境での Alt+G 単発、基準機での全群通し。e2e-report.md | specs/021-git-status-indicators |
| 22 | Git の差分ビューとコンフリクト補助：インライン差分・コンフリクト強調／簡易解決・変更破棄（PO の依頼 2026-12-09、GT-01 完成） | 01 §7.3 GT-01、BREQ-009／04 §8.1／SCR-001／#21 の後 | ✅ | ✅ | ✅ | ✅ 2026-12-17 `cargo xtask ci` 全 9 段合格、E2E `--only git` 28/28（E375〜E386 追加）・`--only ops` 25/25（`ThreadCounts` に `ulide-worker-git` 反映して E181 解消）・全群 368/369＋ops 再確認 25/25 で実質 369/369 合格、gitperf GP1〜GP6 全 PASS（非 Git 起動 33.30 ms +1.99%・入力 p95 0.92 ms、S2 Git PWS 2.92 vs 2.91 MB 差 +0.01 MB、アイドル CPU 0.0000%・画面更新 0、変更ファイル入力 p95 3.10 ms +6.20%、保存更新最大 460.4 ms・外部 checkout 最大 539.3 ms、exe 2,732,032 B 増 +65,024 B ≤ 80 KiB）、soak 3 分比 0.998 PASS、TM6/TM7 PASS、quick 測定は予算超過 0 件（コールド起動のみ管理者権限なしのため未測定）。e2e-report.md | specs/022-git-diff-conflict |
| 23 | Git のソース管理パネルと基本操作：変更一覧・ステージング・コミット・ブランチ切替／作成（PO の依頼 2026-12-09、GT-02 基礎） | 01 §7.3 GT-02、BREQ-010／04 §8.1／SCR-001／#21・#22 の後 | ✅ | ✅ | ✅ | ✅ 2026-12-17 `cargo xtask ci` 全 9 段合格、E2E `--only git` 40/40（E387〜E398 追加）・全群 380/381（E337 はホスト常駐 `vgtray.exe` の PID 再利用誤検出）＋`--only termtabs` 18/18 再確認で実質 381/381 合格、gitperf GP1〜GP6 全 PASS（非 Git 起動 35.95 ms +2.17%・入力 p95 2.44 ms -7.82%、S2 Git PWS 2.95 vs 2.93 MB 差 +0.03 MB、アイドル CPU 0.0000%・画面更新 0、変更ファイル入力 p95 2.94 ms +1.84%、保存更新最大 442.3 ms・外部 checkout 最大 516.6 ms、exe 2,593,280 B 増 -138,752 B = -135.5 KiB ≤ 120 KiB：`ulide-app` のみ `opt-level = "s"`）、soak 3 分比 0.993 PASS、TM6/TM7 PASS、quick 測定は予算超過 0 件（コールド起動のみ管理者権限なしのため未測定）。e2e-report.md | specs/023-git-source-control |
| 24 | Git のリモート同期・Stash・ファイル履歴：明示 Fetch/Pull/Push・Stash・オンデマンド履歴／Blame（PO の依頼 2026-12-09、GT-02 拡張） | 01 §7.3 GT-02、BREQ-010、NFR-013／04 §8.1／#23 の後 | ✅ | ✅ | ✅ | ✅ 2026-12-18 `cargo xtask ci` 全 9 段合格、E2E `--only git` 52/52（E399〜E410 追加）・全群 393/393 合格、gitperf GP1〜GP6 全 PASS（非 Git 起動 34.05 ms -6.08%・入力 p95 2.61 ms +9.85%、S2 Git PWS 2.96 vs 2.96 MB 差 +0.01 MB、アイドル CPU 0.0000%・画面更新 0、変更ファイル入力 p95 2.70 ms -7.40%、保存更新最大 463.12 ms・外部 checkout 最大 473.03 ms、exe 2,704,384 B 増 +110,592 B = +108.0 KiB ≤ 120 KiB）、soak 3 分比 0.997 PASS、TM6/TM7 PASS、quick 測定は予算超過 0 件（コールド起動のみ管理者権限なしのため未測定）。e2e-report.md | specs/024-git-remote-stash-history |

## 調査項目（単位の測定で見つけた、その単位の範囲外のもの）

- ✅ **解決（2026-12-04）**：エディタで行末に 1 文字ずつ足す入力を続けると、IDE の PWS が 1 文字あたり約 8.5 KB ずつ増え続ける（400 文字で +3.5 MB、横ばいにならない）。
  単位 #12 の TM7 の対照で発見（2026-12-03）。単位 #12 より前のビルドでも同じ。クリックだけ・測定用の要約の取得だけでは増えない。
  行のレイアウトの作り直し（1 文字ずつ長くなる）だけでは 1 文字あたり約 1.5 KB で、残りの原因は未調査。specs/013-integrated-terminal/e2e-report.md §4
  - 原因：ステータスバーの「行 N, 列 M」を文字列のレイアウトキャッシュに入れていた（打鍵ごとに新しい文字列＝新しい項目）。日本語は代替フォントを使うため 1 レイアウトが実測 約 6.5 KB だが推定は約 1 KB で、UI のキャッシュ（推定 1 MB）が実メモリで約 8 MB まで増えうる。
  - 修正：カーソル位置は枠 1 つ（`layout_owner::STATUS_CURSOR`）を使い回して整形し、検索バー・ファイル名検索の件数はキャッシュしない描画にした。レイアウトの推定に代替フォントの分（`FALLBACK_COST`＝6 KB）を足した。TM7 の対照（100 打鍵）+0.87 → +0.20 MB。入力遅延は変わらない（p50 1.14 → 1.26 ms・p95 4.08 → 3.96 ms、3 回の交互）。M-022・M-029
- ✅ **解決（2026-12-04）**：長時間試験（L1、`ulide-perf soak`）で、慣らしの 3 周の後も 1 周（ファイル名検索で開く・1 文字入力・保存・閉じる、ターミナルで `dir`・閉じる）あたり
  PWS が約 10 KB ずつ増え続ける（3 分・37 周で 4.07 → 4.46 MB）。8 時間では NFR-012（比 ≤ 1.10）を超える見込み。上の 1 文字ごとの増加と同じ現象とみられる。
  単位 #15 の検証で発見（2026-12-04）。週 1 回の長時間試験（perf.yml）で継続して検出される。specs/016-perf-ci-package/e2e-report.md §5
  - 原因：プロセスの既定のヒープ（従来のヒープ）で、使用中の量は一定（約 1.56 MB、Rust の確保も一定）なのに確保済みの量が 1 周あたり約 11 KB 増え続けた（ハンドル・GDI・USER オブジェクトは一定。`HeapCompact` では戻らない）。
  - 修正：マニフェストに `heapType=SegmentHeap` を加えた（Windows 10 2004 以降。コードの変更なし、exe +1,024 B）。`soak --minutes 3`：比 1.10〜1.11 → 1.003〜1.005（開始時 4.0 → 3.5 MB）。起動・アイドルの PWS・入力遅延は変わらない。M-001
- `ulide-perf termperf` の TM8（b）「IDE の終了」で、Alt+F4 の後もターミナルの子プロセス 3 つが残る（`ide exit: 3 of 3 left`）。単位 #15 の前のビルド（`baseline/unit15`）でも同じ。
  単位 #14 で加えた終了の確認（実行中のターミナルがあるときの確認：FR-004）に測定側が答えていない（C-004 だけ Alt+N で答える）ためとみられる。E2E の E264（終了で子が残らない）は合格。
  - ✅ 解決（2026-12-04）：測定側の不具合。Alt+F4 の後に C-001（未保存の無題タブ）と C-002（実行中のコマンド）が出るが、測定は Alt+N だけを送っていて C-002 に答えず、IDE が終わっていなかった。`termperf.rs` の TM8（b）を、C-001 には Alt+N、C-002 には Alt+E（終了する）で答え、C-002 に答えた時から 4 秒を数えるように直した。`termperf --only tm8`：`orphans 0`（close 0/3、ide exit 0/3、ide kill 0/3）。製品の変更なし
  2026-12-04、メモリの調査の確認で発見。TM3 の描画回数の上限超えは前のビルドでも出る（回によって変わる）

## MVP リリースまでの残り（2026-12-04 の PO 判断の結果）

PO の未決事項（TBD-004〜007、RSK-101、DEP-005 の名称・OSS 公開、DEP-006）と、各単位の仮決め（assumptions.md の Unreviewed 371 件）はすべて決定・承認済み。
リリース判定（BRL-021）までに残る作業：

- [ ] AC-076・AC-105（キー操作・メニューの網羅）を自動で確かめ、受入試験で PO が最終確認する（specs/001 A-003）
  - [X] 自動の確認（2026-12-04）：押していなかったキーを E300〜E306（`e2e --only keys` 7/7）で補い、全キーと E2E の対応を `docs/test-records/AC-076_AC-105.md` に記録。残りは受入試験（JIS 配列での Ctrl+@、設定のメニュー経路）
  - [X] 設定のメニュー経路（2026-12-05、Claude が実施）：Alt+F → T で設定の画面が開き、キーボードだけで変更・適用・取り消しができた
  - [ ] JIS 配列のキーボードで Ctrl+@（基準機は 101 配列で確かめられない。PO が JIS キーボードで 1 回押す）。0.1.0 は DEC-0001 の例外、0.2.0 までに確かめる
- [X] AC-065・AC-066 の `cargo`・`git` を使うターミナルの確認を受入試験で人が行う（specs/013 A-012）
  - 2026-12-05：PO の指示で Claude が実アプリを操作して実施し、合格（`cargo build`・`cargo run`・`git status`・`git log`・`git diff`、色と進捗の書き換え）。
    記録 `docs/test-records/acceptance-2026-12-05.md`、画面は `%USERPROFILE%\ulide-acceptance\2026-12-05\`。PO が記録で最終確認する
- [ ] 単位 #5 の T049（メモ帳との往復の目視、表示スケール 150%・200% の IME）。T046・T047（E95・E88・E89）は 2026-12-04 に再実行して合格、完了
  - [X] 2026-12-05（Claude が実施）：メモ帳との往復（日本語・絵文字・タブ、切り取り）、表示スケール 100%・150%・200% の IME（各 3/3）、変換中の Alt+Tab で確定、すべて合格
  - [ ] 変換中にウィンドウを拡大率の違うモニターへ移す（試験時はモニターが 1 枚。外部モニターをつないだときに PO が確かめる）。0.1.0 は DEC-0001 の例外、0.2.0 までに確かめる
  - 気づいた点：`cargo build` の後に残る `vctip.exe`（MSVC）のため、IDE を閉じるときに「ターミナルでコマンドが実行中です」の確認が出る。扱いは PO の判断
- [X] termperf TM8（IDE の終了後に子が残る）の原因を確かめる（上の調査項目）：測定側の不具合で、直して `orphans 0`（2026-12-04）
- [X] 基準機を自前ランナーとして登録（TBD-007：`perf-runner.toml` は `is_reference = true`、ラベル `self-hosted, windows, perf`）。登録までは main への push ごとに `perf` が待ちのまま残る（24 時間で GitHub が取り消す。`gh run cancel` で取り消してよい）
  - [X] 登録（2026-12-04）：Inspiron 14 5440 を `inspiron14-5440`（`self-hosted, Windows, X64, perf`）として登録。
    場所は `C:\actions-runner`（v2.338.2、SHA-256 を確認）、`.env` に `PERF_RUNNER_CONFIG=C:\Users\katayama\perf-runner.toml`。
    PO 判断：サービスにはしない。開発にも使う PC なので、離れるときだけ `C:\actions-runner\start-perf-runner.cmd` で管理者として起動する
    （コールド起動の測定に管理者権限が要るため）。止まっている間のジョブは最大 24 時間待つ。
    基準機に PowerShell 7 を入れないため、perf.yml の測定の手順を `shell: powershell` にした
  - [X] コミット・push と GitHub 上の CI（2026-12-04）：main に取り込み、`ci` 合格（run 47307515578）。初回はランナーの一時フォルダの ACL でテスト 1 件が失敗 → テストを直し、`xtask ci` の test に `--no-fail-fast`
- [ ] 基準機で正式測定（`run --kind formal`、コールド起動は管理者権限）と 8 時間の長時間試験
  - 試行（2026-12-04、Phase 0 の基準機 Inspiron 14 5440 を PO の指示で基準機として使用。設定はリポジトリ外の `perf-runner.toml`：`machine_id = "inspiron14-5440"`、`is_reference = true`）：
    `run --kind formal --no-push`（約 9 分、MR-20261204T110208Z-ff761c9c、手元の `perf-records` だけ）は全体 indeterminate。
    合格：アイドルの PWS S1 1.63・S2 3.11 MB、アイドルの CPU 0（S1・S2・S2D）、入力 p95 2.76 ms、10 MB を開く 17.7 ms、ターミナル +0.35 MB、H2 p95 1.22 ms、exe 2,440,704 B・配布物 2,457,422 B。
    起動（ウォーム）中央値 47.7 ms（記録のみ）
  - コールド起動：run の中では管理者権限がなく測れなかった。PO が管理者の PowerShell で `startup --cold --runs 20` を実行し、
    中央値 54.9 ms、p95 76.3 ms、max 299.3 ms、失敗 0/20 で PASS（予算 100 ms）
  - PO 判断（2026-12-04）：
    - H1：p95 8.09 ms、中央値 1.85 ms、予算 100 ms。p95 が中央値の 2 倍を超えるため、V03 の規則で indeterminate になっていた（単位 #15 でも同じ）。
      → H1 の `heavy_input_latency_ms` を「p95 ＞ 中央値 × 2」の対象から外した。失敗や値の欠けは判定不能のまま、H2 は対象のまま。
      ASM-052（01 v1.6）・02・TBL-005・M-038・contracts V03 と `verdict.rs` の `SPREAD_EXEMPT` に反映した
    - 主モニターが外部の 1920×1080（記録も 1920x1080@60 Hz）。DEP-001 の内蔵画面 1920×1200 とは違うが、この条件で測ってよい
  - [X] 正式測定 全体 pass（2026-12-04）：自前ランナー（管理者で起動）で `workflow_dispatch kind=formal`（run 47351697675、11 分 52 秒）。
    記録 MR-20261204T142522Z-8553ec9e（commit c2e85ae、`perf-records` に追記済み）。コールド起動 中央値 54.1・p95 65.0 ms、
    ウォーム 43.2 ms、PWS S1 1.64・S2 3.03 MB、CPU 0、入力 p95 2.76 ms、10 MB を開く 14.8 ms、ターミナル +0.32 MB、
    H1 p95 4.75・H2 p95 0.99 ms、応答なし 0、exe 2,440,704 B・配布物 2,457,422 B。
    その前の push の自動測定（run 47346223022）はランナーを `run.cmd` から直接起動したため管理者でなく、コールド起動だけ indeterminate
  - 基準値の登録の後の push の自動測定（run 47354193341、MR-20261204T143926Z-37c233de）が regression になった。
    コールド起動 +18.9%・10 MB を開く +19.2%・H1 中央値 +10.6% だが、基準値とは backlog.md だけの違いで exe はバイト単位で同じ。
    同じ exe でも測るたびに 10〜20% 動く（コールド起動 54.9／54.1／64.4 ms）ので、測定のばらつきによる誤検知と判断した
    - PO 判断（2026-12-04）：回帰になった指標のシナリオを 1 回だけ測り直し、2 回続けて +10% を超えたときだけ regression にする。
      ASM-051（01 v1.7）・02・TBL-005・M-037 §4.6・M-038・contracts（§1、V15）と、`harness.rs`（`regressed_steps`・`apply_retry`）・
      `verdict.rs`（`confirm_regression`）に反映した
  - 測り直しを入れた後の自動測定（run 47362087650、MR-20261204T152359Z-7266a582、commit f1c92dc）も regression だった。
    測り直しは動いたが、コールド起動 中央値 65.75 ms（+21.4%）・10 MB を開く p95 25.63 ms（+21.6%、中央値は +7.9%）で 2 回とも超えた。
    同じジョブの中で続けて測っても PC の状態は変わらず、基準値の 54.1 ms が 1 回だけよかった可能性が高い。20 回の p95 は 2 番目に遅い値で、外れ値 1 つで動く
    - PO 判断（2026-12-05）：標本 100 未満の時間系（起動・開くの 20 回）は回帰を中央値だけで見る（`verdict.rs` の `P95_REGRESSION_MIN_N`）。
      基準値は時間をおいた 3 回の正式測定の、指標ごとの中央値にする（`append baseline --source A,B,C` → `source_ids`。`record.rs` の `select_baseline`）。
      ASM-051（01 v1.8）・02・TBL-005（§2.3 `source_ids`）・M-038・contracts（V07、B06）・data-model に反映した
  - [X] 時間をおいた 3 回の正式測定で基準値を取り直した（2026-12-05、PO の指示）
    - 古い基準値のままの正式測定（run 47462027127、MR-20261205T014845Z-789a05a2）はコールド起動 +23.2% で regression になり、基準値にできなかった
      → BL-20261204T142730Z-6e299b13 を無効化した（CR-20261205T022905Z-b422ce89）
    - 20 分おきに 3 回（run 47467822802・47470887414・47473919428、commit 40f7ef7）。どれも全体 pass。
      コールド起動の中央値 83.73／91.43／65.46 ms、入力 p95 2.53／2.68／1.77 ms、10 MB を開く 16.27／16.40／16.75 ms
    - `append baseline --source MR-20261205T024105Z-bc1b2e3b,MR-20261205T031313Z-2f81a11d,MR-20261205T034547Z-ed108557`
      → BL-20261205T040304Z-157e4a11（コールド起動の基準値は 83.73 ms。回帰になるのは 92.1 ms 超）
  - 新しい基準値での最初の自動測定（run 47482258753、MR-20261205T052236Z-939efa49、commit f759026）は regression。
    H1 の p95 だけが 4.06 → 6.65 ms（+63%、2 回とも）。中央値は −7%。H1 は p95 のぶれが性質なのでばらつきの判定から外していたが、回帰の判定には p95 が残っていた
    - PO 判断（2026-12-05）：H1 は回帰も中央値だけで判定する（`verdict.rs` の `SPREAD_EXEMPT` を回帰にも適用）。ASM-051（01 v1.9）・02・TBL-005・M-038・contracts V07・data-model に反映
  - [ ] コールド起動が同じ exe で 54 → 91 ms と動く原因を調べる（測定中にメモリ不足が起きた。上限 100 ms との余裕が小さい）
  - [ ] 8 時間の長時間試験（`soak`）
  - [X] この記録を基準値にした（2026-12-04、PO の指示）：`append baseline --source MR-20261204T142522Z-8553ec9e --machine inspiron14-5440`
    → BL-20261204T142730Z-6e299b13（`perf-records` 20532f0、差分は +1 行）。以後の自動測定はこの値から +10% 超で regression
  - 測定の準備で見つけた問題：VT の録画（`crates/term/tests/data/dir.bin`・`git_diff.bin`）の CR が、コミットのときに改行の変換で消えていた。
    `core.autocrlf=input` の作業コピーでは vt30 が失敗し、GitHub のランナー（autocrlf=true）では合格していた。
    `.gitattributes` で `*.bin -text` にし、CRLF に戻した
- [ ] PO の受入試験と、判定記録（`docs/decisions/DEC-*.md`、release。署名なしを記録：DEP-006）
  - [X] 下書き（2026-12-05、Claude）：`docs/decisions/_draft_release_0.1.0.md`。判定の前に残る確認（soak・JIS の Ctrl+@・モニターの移動・記録の承認・zip の作り直し）を載せた。
    PO が判定したら `DEC-0001.md` として新しく作り、下書きは消す。zip の試作 `cargo xtask package --version 0.1.0` は合格
  - [X] 長時間試験 pass（2026-12-05、run 47482316947、MR-20261205T133000Z-3341fd04：480 分、比 0.82、失敗 0）
  - [X] 判定（2026-12-06、PO）：`DEC-0002_release-0.1.0.md`（release）。JIS の Ctrl+@ とモニターの移動は `DEC-0001_ac-unverified-hardware-0.1.0.md` の例外（有効期限 0.2.0）
- [ ] リリース時に GitHub リポジトリを公開する（DEP-005。操作は PO）
  - [X] 配布の仕組み（2026-12-05、PO 判断：CON-009 のとおり zip を GitHub Releases に置く。インストーラーは作らない）：
    `.github/workflows/release.yml`（`v<版>` のタグの push → 品質ゲート → `xtask package` → zip と `.sha256` を下書きのリリースに添付）、
    リリースノート `docs/release-notes/v0.1.0.md`（SHA-256 は自動で埋まる）
  - 手順：判定記録（DEC-0001）をコミット → `git tag v0.1.0` → `git push origin v0.1.0` → Releases の下書きを確かめる →
    リポジトリを公開（Settings → Danger Zone → Change visibility）→ 下書きを公開（Publish release）。
    非公開のリポジトリのリリースは他の人からダウンロードできないので、公開の順番はリポジトリが先
