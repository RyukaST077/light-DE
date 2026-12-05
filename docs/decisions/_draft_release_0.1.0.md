---
id: DEC-0001
type: release
date: （PO が判定した日時。例 2026-12-08T09:00:00+09:00）
decided_by: PO
target: 0.1.0（MVP）
result: （release | hold | reject。下の「判定の前に残る確認」がすべて済んでいれば release）
rationale: 受入試験は自動 E2E と 2026-12-05 の実アプリでの確認で合格（JIS 配列の Ctrl+@ と拡大率の違うモニターへの移動は PO が確認）。基準機での正式測定は 3 回とも pass（コールド起動の中央値 65〜91 ms ≤ 100 ms、入力遅延 p95 ≤ 2.7 ms、PWS ≤ 3.1 MB、exe 2,440,704 B）。8 時間の長時間試験は（結果を記入）。依存の監査は CVSS 7.0 以上 0 件・ライセンスの問題 0 件。Critical／High の未解決の不具合 0 件。署名なしで配布する（DEP-006）。
measurement_ids: [MR-20261205T024105Z-bc1b2e3b, MR-20261205T031313Z-2f81a11d, MR-20261205T034547Z-ed108557]
refs: [BRL-021, DEP-005, DEP-006, docs/test-records/AC-076_AC-105.md, docs/test-records/acceptance-2026-12-05.md]
app_version: 0.1.0
open_critical_high: 0
ac_result: all_pass
formal_measurement_id: MR-20261205T034547Z-ed108557
exceptions: []
deps_audit:
  cvss_ge_7: 0
  cvss_lt_7: 0
  license_issues: 0
signing: unsigned
---

<!-- これは下書き（Claude が 2026-12-05 に作成）。PO が判定したら、このファイルを docs/decisions/DEC-0001.md として
     新しく作り（内容を確かめ、括弧の部分を埋める）、この下書きは消す。DEC-*.md は一度コミットしたら変更できない（xtask decisions） -->

## 判定の前に残る確認（PO）

- [ ] 8 時間の長時間試験（`perf` を `kind=soak` で実行、または月曜 03:00 の自動実行）。`soak_mem_ratio` ≤ 1.10・応答なし 0 を rationale と measurement_ids に足す
- [ ] JIS 配列のキーボードで Ctrl+@ を押し、ターミナルが開閉すること（AC-076）
- [ ] 変換中のウィンドウを拡大率の違うモニターへ移し、変換中の文字列と候補が追従すること（T049、FR-019）
- [ ] `docs/test-records/acceptance-2026-12-05.md` と画面（`%USERPROFILE%\ulide-acceptance\2026-12-05\`）を見て、Claude が実施した受入の確認を承認する
- [ ] 判定の直前の commit で `cargo xtask ci` が合格し、`cargo xtask package --version 0.1.0` で zip を作り直す（2026-12-05 の試作：`ulide-0.1.0-x86_64-windows.zip`、exe 2,440,704 B、合計 2,457,422 B）

## 判定の根拠・議論

### 受入試験
- 自動 E2E：`ulide-perf e2e` の全群が合格（単位 #1〜#16。キー操作の網羅は E300〜E306 を含む：AC-076_AC-105.md）。
- 実アプリでの確認（2026-12-05、PO の指示で Claude が実施：acceptance-2026-12-05.md）：AC-065・AC-066（cargo・git、色・進捗の書き換え・ページャー）、AC-105 の設定のメニュー経路、T049（メモ帳との往復、表示スケール 100%・150%・200% の IME、変換中の Alt+Tab）がすべて合格。

### 正式測定（基準機 inspiron14-5440）
- 時間をおいた 3 回の正式測定（commit 40f7ef7）がすべて全体 pass。その中央値を基準値 BL-20261205T040304Z-157e4a11 にした（ASM-051、2026-12-05 PO 判断）。
- コールド起動は同じ exe で 54〜91 ms と動く（PC の状態によると見られる）。上限 100 ms は満たしているが余裕は小さい。原因の調査はバックログに残す。

### 依存の監査
- `cargo xtask ci` の audit：ライセンス・禁止 crate・取得元は合格、助言 0 件。

### 既知の事項（リリースを止めない）
- `cargo build`（MSVC）の後に残る `vctip.exe` のため、IDE を閉じるときに「ターミナルでコマンドが実行中です」の確認が出る（表示は事実どおり）。
- 単体テスト `ax22`（UI の処理 ≤ 8 ms）は負荷の高いときにまれに落ちる（8.1〜11.1 ms）。製品の動作ではなく試験の余裕の問題。

### 配布
- 署名なし（DEP-006）。GitHub リポジトリの公開と zip の公開は PO が行う（DEP-005）。
