---
id: DEC-0002
type: release
date: 2026-12-06T06:30:00+09:00
decided_by: PO
target: 0.1.0（MVP）
result: release
rationale: 受入試験は自動 E2E と 2026-12-05 の実アプリでの確認で合格（JIS 配列の Ctrl+@ と拡大率の違うモニターへの移動は機器が無く、DEC-0001 の例外）。基準機での正式測定は 3 回とも pass（コールド起動の中央値 65〜91 ms ≤ 100 ms、入力遅延 p95 ≤ 2.7 ms、PWS ≤ 3.1 MB、exe 2,440,704 B）。8 時間の長時間試験は pass（5,798 サイクル、PWS 3.64 → 2.98 MB、比 0.82 ≤ 1.10、失敗 0）。依存の監査は CVSS 7.0 以上 0 件・ライセンスの問題 0 件。Critical／High の未解決の不具合 0 件。署名なしで配布する（DEP-006）。
measurement_ids: [MR-20261205T024105Z-bc1b2e3b, MR-20261205T031313Z-2f81a11d, MR-20261205T034547Z-ed108557, MR-20261205T133000Z-3341fd04]
refs: [BRL-021, DEP-005, DEP-006, DEC-0001, docs/test-records/AC-076_AC-105.md, docs/test-records/acceptance-2026-12-05.md]
app_version: 0.1.0
open_critical_high: 0
ac_result: all_pass
formal_measurement_id: MR-20261205T034547Z-ed108557
exceptions: [DEC-0001]
deps_audit:
  cvss_ge_7: 0
  cvss_lt_7: 0
  license_issues: 0
signing: unsigned
---

## 判定の根拠・議論

### 受入試験
- 自動 E2E：`ulide-perf e2e` の全群が合格（単位 #1〜#16。キー操作の網羅は E300〜E306 を含む：AC-076_AC-105.md）。
- 実アプリでの確認（2026-12-05、PO の指示で Claude が実施：acceptance-2026-12-05.md）：AC-065・AC-066（cargo・git、色・進捗の書き換え・ページャー）、AC-105 の設定のメニュー経路、T049（メモ帳との往復、表示スケール 100%・150%・200% の IME、変換中の Alt+Tab）がすべて合格。PO が 2026-12-06 に承認した。
- 基準機に無い機器が要る 2 項目は DEC-0001 の例外とした。

### 正式測定（基準機 inspiron14-5440）
- 時間をおいた 3 回の正式測定（commit 40f7ef7）がすべて全体 pass。その中央値を基準値 BL-20261205T040304Z-157e4a11 にした（ASM-051、2026-12-05 PO 判断）。
- コールド起動は同じ exe で 54〜91 ms と動く（PC の状態によると見られる）。上限 100 ms は満たしているが余裕は小さい。原因の調査はバックログに残す。

### 長時間試験（AC-097）
- run 47482316947（commit f759026）、MR-20261205T133000Z-3341fd04：480 分、5,798 サイクル、PWS 3.64 → 2.98 MB（比 0.82）、失敗 0 → pass。

### 依存の監査
- `cargo xtask ci` の audit：ライセンス・禁止 crate・取得元は合格、助言 0 件。

### 判定の時点の commit
- 判定の記録の直前の commit 14a7881 で `cargo xtask ci` が全段合格。f759026 からの差は測定ツール（`crates/perf`）の判定と文書だけで、製品（`ulide.exe`）は変わらない。
- 配布の zip は、タグ `v0.1.0` の push で `.github/workflows/release.yml` が作り直す（品質ゲート → `xtask package --version 0.1.0` → SHA-256 → 下書きのリリース）。

### 既知の事項（リリースを止めない）
- `cargo build`（MSVC）の後に残る `vctip.exe` のため、IDE を閉じるときに「ターミナルでコマンドが実行中です」の確認が出る（表示は事実どおり）。
- 単体テスト `ax22`（UI の処理 ≤ 8 ms）は負荷の高いときにまれに落ちる（8.1〜11.1 ms）。製品の動作ではなく試験の余裕の問題。

### 配布
- 署名なし（DEP-006）。GitHub リポジトリの公開と zip の公開は PO が行う（DEP-005）。
