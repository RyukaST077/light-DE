---
title: "スクロールバックを閉じても IDE のメモリが戻らない（小さな確保の残留とレイアウトキャッシュの費用漏れ）"
date: "2026-12-03"
incident_id: "INC-20261203-003"
cause_category: "Resource"
tech: [rust, windows, directwrite, win32-heap]
error_type: [memory-retention, PWS-growth]
library: [ulide-term, ulide-ui, ulide-platform-win32]
keywords: [スクロールバック, PWS, ヒープ, 解放後の残留, レイアウトキャッシュ, 色の範囲, TM6, SC-007]
status: "resolved"
distribution: "project"
lesson_key: "many-small-allocations-are-not-returned-to-os-use-large-chunks"
lesson_status: "active"
severity: "high"
recurrence_count: 1
prevention_level: 3
related_paths: "crates/term/src/scrollback.rs, crates/term/src/grid.rs, crates/term/src/session.rs, crates/ui/src/terminal_view.rs, crates/platform-win32/src/text.rs, crates/perf/src/termperf.rs"
applies_when: "数万個の小さな確保を長く保持して後でまとめて解放する構造（履歴・バッファ・キャッシュ）を作る・直すとき、またはキャッシュのキーや費用の計算を変えるとき"
lesson: "Windows のヒープは小さな確保を解放しても OS へ返さないことがあり、1 MiB 以上の確保は直接返る。大きな塊にまとめて詰め、閉じるときに塊ごと返す。キャッシュのキーは出力の通し番号ではなく表示位置にし、費用には色の範囲なども足す。"
preflight_check: "メモリを返す要件（閉じた後に元へ戻る）がある構造は、確保の単位を大きな塊にし、解放後の PWS を実測する計画を立てる"
gate_check: "termperf TM6（色付き 10,000 行 ≤ 3 MB、1 文字ごとの色 ≤ 12 MB、閉じた後 +0.5 MB 以内）の合格の証拠"
detection: "ulide-perf termperf（TM6）と scrollback.rs・text.rs の単体テスト"
promotion_condition: "別の履歴・バッファ（ターミナル以外）でも解放後の残留が出たとき、共通の塊の確保の仕組みにまとめる"
promotion_candidate: "解放後の PWS を見る測定を TM6 以外の履歴にも足す"
---

# 開発ナレッジ報告書

## タイトル
スクロールバックを閉じても IDE のメモリが戻らない（小さな確保の残留とレイアウトキャッシュの費用漏れ）

## 概要
10,000 行のスクロールバックを満たすと、ターミナルを閉じても IDE の PWS が戻らず、1 文字ごとに色を変える行では増加が 10 MB を超えた。行ごとの小さな `Vec` が数万個ヒープに残ること、行レイアウトのキャッシュのキーが出力の行番号で毎回新しい枠になること、色の範囲がキャッシュの費用に入っていないこと、色のオブジェクトが無制限に増えることが原因。1 MiB の塊にまとめる `scrollback.rs` などで直した。

## 背景
- プロジェクト: light-DE（ulide。軽量 IDE）
- 機能 / 作業内容: 単位 #12 ターミナルの TM6（SC-007：スクロールバックのメモリ）
- 技術スタック: Rust 2024、Win32、DirectWrite（行レイアウトのキャッシュ）、GDI
- 環境: Windows 11 26200、Release ビルド
- 発生タイミング: `ulide-perf termperf`（TM6）の測定中
- 関連ファイル: crates/term/src/scrollback.rs（新設）、crates/term/src/grid.rs、crates/term/src/session.rs、crates/ui/src/terminal_view.rs、crates/platform-win32/src/text.rs、crates/perf/src/termperf.rs
- 関連コマンド: `ulide-perf termperf --warm other`、`termchild flood <bytes> [--per-char]`

## 問題
- 期待した挙動: 色付き 10,000 行（120 桁）の増加が 3 MB 以下、1 文字ごとの色でも 12 MB 以下、閉じた後は開く前 +0.5 MB 以内に戻る
- 実際の挙動: ターミナルを閉じても PWS が戻らない。1 文字ごとの色の行で増加が 10 MB を超えた（修正前 10.07 MB）
- エラーメッセージ: なし（測定値の基準超過）
- 再現手順: `ulide-perf termperf --only tm6`

## 原因
- 推測した原因: 行のデータの確保の仕方、レイアウトのキャッシュの大きさ
- 確定した原因:
  - (a) 行ごとの小さな `Vec` 数万個を、Windows のヒープが解放後も OS へ返さない（1 MiB 以上の確保は OS へ直接返る）
  - (b) DirectWrite の行レイアウトのキャッシュのキーが出力の行番号で、出力のたびに新しい枠になった
  - (c) 色の範囲がキャッシュの費用に入っていなかった（1 範囲あたり約 127 B）
  - (d) 色のオブジェクトが無制限に増えた
- 原因カテゴリ: Resource
- 根拠: 計測（普通の 120 文字のレイアウトは約 4.8 KB、色の範囲 1 つにつき約 127 B）と、塊にまとめた後の TM6 の改善（10.07 → 5.91 MB）

## 学習
- 間違った前提 (Wrong assumption): 確保したメモリは解放すれば PWS に反映されて下がる。キャッシュの費用は文字数だけで足りる。キャッシュのキーは出力の行番号でよい
- 正しい判断 (Correct approach): 戻す要件があるなら大きな塊（1 MiB 以上）でまとめて確保し、閉じるときに塊ごと返す。キャッシュのキーは表示位置にして枠を使い回し、費用には色の範囲も数える。測るのは解放後の PWS

## 解決策
- 試したこと: `HeapCompact` を試したが効かず元に戻した（会話の記録）
- 最終的な修正:
  - crates/term/src/scrollback.rs を新設。1 MiB の塊（最初だけ 64 KiB）に行を詰め、先頭の空いた塊を解放し、閉じるときに全部返す
  - レイアウトのキーを表示の行（`line: u64::from(row)`）に変更（terminal_view.rs）
  - 色の範囲の費用 `EFFECT_RANGE_COST=128` を `FifoCache::update_cost` で足す（text.rs）
  - 色のオブジェクトを 256 個までに制限（text.rs の `EFFECTS_MAX`）
  - ターミナルを開き直すとき `SessionOut::ForgetLayouts` を出す（session.rs）
  - TM6 は［ターミナル］メニューを先に 1 回開いて閉じてから測る（メニューの初回表示は約 0.3 MB を残すため）
- 変更ファイル: 上の関連ファイルに同じ
- Before / After: Before＝行ごとの `Vec`、キーは出力の行番号、費用は文字数のみ。After＝1 MiB の塊、キーは表示の行、費用に色の範囲を加算

## 検証
- 検証方法: `ulide-perf termperf --warm other`（TM6）。scrollback.rs の単体テスト（往復・輪の容量・塊の解放）と text.rs のテスト 2 件
- テスト結果: TM6 色付き +2.61 MB（≤ 3）、1 文字ごとの色 +5.91 MB（≤ 12、修正前 10.07）、閉じた後 +0.30 MB（≤ 0.5）。全体の cargo test は 2,410 件合格
- ビルド結果: success
- 残課題: エディタで 1 文字ずつ入力すると PWS が約 8.5 KB／文字で増え続ける件は原因未特定で、specs/backlog.md の「調査項目」で調査を継続する（この件の範囲外）

## 再発防止
- 防止策: メモリを返す要件のある履歴・バッファは大きな塊で確保する。キャッシュのキーと費用の計算を、実際の保持量に合わせる
- 次回チェック手順: 閉じた後の PWS が戻らないときは、小さな確保の数、キャッシュのキー、費用の計算、無制限に増えるオブジェクトを順に確認する
- チェックリスト項目: [ ] 解放後の PWS を実測した [ ] キャッシュのキーが出力の通し番号でない [ ] 費用に色の範囲などが入っている
- 機械的な検出 (Detection): TM6 と scrollback.rs・text.rs の単体テスト
- 完了前の確認 (Quality gate): TM6 の 3 つの基準（色付き、1 文字ごと、閉じた後）が合格している

## 再発・昇格
- Incident ID: INC-20261203-003
- Lesson key: many-small-allocations-are-not-returned-to-os-use-large-chunks
- 関連incident: なし
- 再発回数: 1
- 現在の防止レベル: 3（TM6 と単体テストが検出）
- 次の昇格条件: ターミナル以外の履歴・バッファで同じ残留が出たとき
- 昇格候補: 解放後の PWS を見る測定を他の履歴にも足す

## 検索タグ
- Tech: rust, windows, directwrite, win32-heap
- Error Type: memory-retention, PWS-growth
- Library: ulide-term, ulide-ui, ulide-platform-win32
- Keywords: スクロールバック, PWS, ヒープ, 解放後の残留, レイアウトキャッシュ, 色の範囲, TM6, SC-007
