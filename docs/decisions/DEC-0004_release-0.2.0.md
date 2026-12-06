---
id: DEC-0004
type: release
date: 2026-12-06T10:50:00+09:00
decided_by: PO
target: 0.2.0（ショートカットを VS Code に揃える：specs/017）
result: release
rationale: 自動 E2E は全群 305/305 合格（キー操作の網羅 E300〜E316 の 17/17 を含む。VK_OEM_3 のキー 3 項目は DEC-0003 の例外）。基準機での正式測定 MR-20261206T013414Z-12ac507c は全体 pass（コールド起動の中央値 84.6 ms ≤ 100 ms、入力遅延 p95 1.88 ms、アイドル PWS 1.65 MB、ターミナルの増分 0.147 MB、exe 2,483,712 B）。依存の監査は CVSS 7.0 以上 0 件・ライセンスの問題 0 件。Critical／High の未解決の不具合 0 件。署名なしで配布する（DEP-006）。
measurement_ids: [MR-20261206T002124Z-ed7ce5cd, MR-20261206T011933Z-e3785ab1, MR-20261206T013414Z-12ac507c]
refs: [BRL-021, DEP-005, DEP-006, DEC-0002, DEC-0003, specs/017-vscode-keybindings/spec.md, docs/test-records/AC-076_AC-105.md, docs/release-notes/v0.2.0.md]
app_version: 0.2.0
open_critical_high: 0
ac_result: all_pass
formal_measurement_id: MR-20261206T013414Z-12ac507c
exceptions: [DEC-0003]
deps_audit:
  cvss_ge_7: 0
  cvss_lt_7: 0
  license_issues: 0
signing: unsigned
---

## 判定の根拠・議論

### 受入試験
- 自動 E2E：`ulide-perf e2e` の全群 305/305 合格。キー操作の網羅は E300〜E316 の 17/17（`docs/test-records/AC-076_AC-105.md` §4）。
- Ctrl+@・Ctrl+Shift+@ は基準機の 101 配列＋日本語 IME では IME の切り替えに変わるため、メニューの経路で合格とした（DEC-0003）。

### 正式測定（基準機 inspiron14-5440、基準値 BL-20261205T040304Z-157e4a11）
- 1 回目 MR-20261206T002124Z-ed7ce5cd（commit 27a21c5）は regression：S4 のターミナルのメモリ増分が 0.325 → 0.514 MB（+58%）。
  - 原因は測定の方法。0.2.0 で測定ツールがターミナルをメニュー［表示］から開くようにしたため、メニューを初めて出すメモリ（約 0.19 MB）が増分に入っていた。製品のメモリは増えていない（S1・S2 の PWS は基準値と同じ）。
  - commit 0d5e216 で、測る前にメニューを 1 回開いて閉じるように直した（`crates/perf/src/termperf.rs`）。
- 2 回目 MR-20261206T013414Z-12ac507c（commit 0d5e216）は全体 pass。これを 0.2.0 の正式測定とする。
- 同じ commit の自動測定 MR-20261206T011933Z-e3785ab1 は indeterminate：S2 の入力遅延の p95 1.66 ms が中央値 0.76 ms の 2 倍を超えた（ばらつきの判定）。値は基準値 1.78 ms より速く、上限 16.7 ms に遠い。正式測定では pass。

### 長時間試験
- 0.2.0 の変更はキーの割り当てと行の編集で、常に動く処理（描画・ターミナル・タイマー）を変えていない。3 分の短い長時間試験で比 0.987（pass）。8 時間の試験は 0.1.0（DEC-0002）の結果を引き継ぐ。

### 依存の監査
- `cargo xtask ci` の audit が合格。依存の追加は無い。

### 配布
- タグ `v0.2.0` の push で `.github/workflows/release.yml` が zip と SHA-256 を作り、下書きのリリースにする。
- 署名なし（DEP-006）。GitHub リポジトリの公開と zip の公開は PO が行う（DEP-005）。
