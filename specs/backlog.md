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
| 15 | 性能の自動測定・CI 品質ゲート・配布パッケージ（FNC-037〜040） | 05 §3.1／01 FR-070、071、NFR-003、006、016、019／M-037〜039／TBL-005、TBL-007 | ☐ | ☐ | ☐ | ☐ | - |
| 16 | 全画面の描き直しの高速化（PO 判断 2026-11-30） | NFR-005、ADR-019（dwrite-gdi）／M-022、M-030／specs/004 e2e-report（タブ切替・PageDown）、specs/007 e2e-report §4.3（findperf SC-005） | ✅ | ✅ | ✅ | ✅ 2026-12-01（PO 判断 2026-12-01：描画の速さは CPU を温めて判定・冷えた値は参考）findperf sync p95 9.16〜12.29・PageDown 3.54〜4.02・タブ切替 3.94〜4.07 ms（冷えた CPU：52.5／21.2／25.4）。文字入力は同じ時間帯の A/B で +0.14 ms。idle CPU 0.00・PWS 1.42 MB・exe +15,360 B・起動 54 ms・E2E 157/157。e2e-report.md §7。アイドル復帰は DEP-001 で再確認 | specs/012-fast-full-repaint |

## 調査項目（単位の測定で見つけた、その単位の範囲外のもの）

- エディタで行末に 1 文字ずつ足す入力を続けると、IDE の PWS が 1 文字あたり約 8.5 KB ずつ増え続ける（400 文字で +3.5 MB、横ばいにならない）。
  単位 #12 の TM7 の対照で発見（2026-12-03）。単位 #12 より前のビルドでも同じ。クリックだけ・測定用の要約の取得だけでは増えない。
  行のレイアウトの作り直し（1 文字ずつ長くなる）だけでは 1 文字あたり約 1.5 KB で、残りの原因は未調査。specs/013-integrated-terminal/e2e-report.md §4
