---
id: DEC-0001
type: exception
date: 2026-12-06T06:30:00+09:00
decided_by: PO
target: 0.1.0（MVP）の受入試験のうち、基準機に無い機器が要る 2 項目
result: approved
rationale: 基準機（inspiron14-5440）はキーボードが 101 配列で、モニターが内蔵画面の 1 枚だけのため、(1) JIS 配列のキーボードで Ctrl+@ を押してターミナルを開閉すること（AC-076）、(2) 変換中のウィンドウを拡大率の違うモニターへ移すこと（T049、FR-019）を実機で確かめられなかった。(1) は同じコマンドの Ctrl+Shift+T とメニューの経路が合格しており、効かなくても使えなくなる機能は無い。(2) は DPI の変化の処理が `ulide-perf dpi --simulate` で合格し、表示スケール 100%・150%・200% での IME も合格している。どちらも起きても重大度は Medium 以下（回避策あり）と見込まれ、リリースを止めない。
measurement_ids: []
refs: [AC-076, T049, FR-019, BRL-021, docs/test-records/AC-076_AC-105.md, docs/test-records/acceptance-2026-12-05.md]
metric: 受入試験の実機での確認（数値の指標ではない）
measured: null
budget: null
baseline: null
cause: 確認に要る機器（JIS 配列のキーボード、拡大率の違う 2 枚目のモニター）が基準機に無い
approval_reason: 代わりの経路と自動試験で機能は確かめられており、残る危険は小さい。機器が手に入ったときに確かめる
resolve_by: 0.2.0
valid_until_release: 0.2.0
---

## 判定の根拠・議論

- 2026-12-06、PO の指示（「例外として記録」）で Claude が記録した。
- 確かめられた範囲：`docs/test-records/AC-076_AC-105.md`（キー操作の網羅、E300〜E306）、`docs/test-records/acceptance-2026-12-05.md` §5。
- 0.2.0 のリリースまでに、JIS 配列のキーボードと外部モニターで確かめる（`specs/backlog.md`）。確かめられなければ、0.2.0 の判定で改めて扱う。
