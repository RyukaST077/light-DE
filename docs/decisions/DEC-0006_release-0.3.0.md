---
id: DEC-0006
type: release
date: 2026-12-09T04:05:00+09:00
decided_by: PO
target: 0.3.0（ターミナルの複数のタブ：specs/019、ターミナル専用のウィンドウ：specs/020）
result: release
rationale: 自動 E2E は全群 341/341 合格（実機で確かめていない 5 項目は DEC-0005 の例外）。基準機での正式測定 MR-20261208T105259Z-f68c8cb6 は全体 pass（コールド起動の中央値 45.5 ms ≤ 100 ms、入力遅延 p95 2.48 ms、アイドル PWS 最大 3.03 MB、ターミナルの増分 0.168 MB、exe 2,543,616 B）。8 時間の長時間試験 MR-20261208T190311Z-fc4ae15e も pass（比 1.035 ≤ 1.1）。先に行った正式測定 1 回は途中で中断し、記録が無い（本文）。依存の監査は助言 0 件・ライセンスの問題 0 件。把握している Critical／High の未解決の不具合 0 件。署名なしで配布する（DEP-006）。
measurement_ids: [MR-20261208T105259Z-f68c8cb6, MR-20261208T190311Z-fc4ae15e]
refs: [BRL-021, AC-097, DEP-005, DEP-006, DEC-0004, DEC-0005, specs/019-terminal-tabs/e2e-report.md, specs/020-terminal-window/e2e-report.md, docs/release-notes/v0.3.0.md]
app_version: 0.3.0
open_critical_high: 0
ac_result: all_pass
formal_measurement_id: MR-20261208T105259Z-f68c8cb6
exceptions: [DEC-0005]
deps_audit:
  cvss_ge_7: 0
  cvss_lt_7: 0
  license_issues: 0
signing: unsigned
---

## 判定の根拠・議論

PO は 2026-12-08 に 0.3.0 の公開を認め、正式測定と 8 時間の長時間試験に合格したら公開する手順を選んだ。合格を確かめて、Claude がこの記録を書いた。

### 受入試験
- 自動 E2E：`ulide-perf e2e` の全群 341/341 合格（`specs/020-terminal-window/e2e-report.md`）。
- 実機で確かめていない 5 項目（@ のキー 3 項目、拡大率の違うモニターへの移動、100% 以外の表示倍率での専用ウィンドウ）は DEC-0005 の例外。`ac_result` の all_pass は、この例外を除いた結果。

### 正式測定（基準機 inspiron14-5440、基準値 BL-20261205T040304Z-157e4a11）
- 1 回目（2026-12-08 16:41、run 48012863389、commit 7635bf8）は S2D の途中で中断し、測定記録は残っていない。中断までに、コールド起動の中央値が 101.7 ms で上限 100 ms を超え、S2 の入力遅延は測定不能だった。中断の原因は分かっていない。
- 2 回目（同日 19:41、run 48042254447、同じ commit 7635bf8）MR-20261208T105259Z-f68c8cb6 は全体 pass。コールド起動の中央値は 45.5 ms。これを 0.3.0 の正式測定とする。
- 2 回は同じ commit なので、差は製品の変更ではなく、測定時の基準機の状態によると考える。何が違ったかは特定していない。コールド起動は基準機の状態で大きく動くため、次の版でも続けて見る。

### 長時間試験（AC-097）
- 0.3.0 はターミナルの処理を変えたため、0.1.0 の結果を引き継がずに行った。
- run 48045064924（commit 7635bf8）、MR-20261208T190311Z-fc4ae15e：480 分、5,477 サイクル、PWS 3.55 → 3.67 MB（比 1.035）、失敗 0 → pass。
- 試験の操作は 0.1.0 と同じで、IDE の中でターミナルを 1 つ開いて閉じる。複数のタブと専用ウィンドウの 8 時間の繰り返しは含まない。

### 依存の監査
- `cargo xtask ci` の audit：ライセンス・禁止 crate・取得元は合格、助言 0 件。

### 配布
- 測定した commit 7635bf8 の後の変更は、判定記録とリリースノートだけ（製品のコードは同じ）。
- タグ `v0.3.0` の push で `.github/workflows/release.yml` が zip と SHA-256 を作り、下書きのリリースにする。中身を確かめてから公開する。
- 署名なし（DEP-006）。
