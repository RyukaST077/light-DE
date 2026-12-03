---
title: "ConPTY の代替画面（?1049）の中で出した出力が画面に残らない"
date: "2026-12-03"
incident_id: "INC-20261203-002"
cause_category: "Environment"
tech: [rust, windows, conpty, vt]
error_type: [output-missing, alt-screen]
library: [ulide-term, ulide-perf]
keywords: [ConPTY, 代替画面, 1049, termchild, unsupported, OK が消える, E250]
status: "resolved"
distribution: "project"
lesson_key: "conpty-owns-alt-screen-test-output-after-return"
lesson_status: "active"
severity: "low"
recurrence_count: 1
prevention_level: 2
related_paths: "crates/perf/src/termchild.rs, crates/perf/src/e2e_term.rs, specs/013-integrated-terminal/contracts/perf-cli.md"
applies_when: "ConPTY 経由のターミナルで代替画面（ESC[?1049h/l）や画面の復元を伴う出力の E2E・試験用プログラムを書くとき"
lesson: "代替画面は ConPTY 自身が扱い、戻すときに元の画面を描き直すため、代替画面の中の出力は表示に残らない。IDE の VT 実装の不具合と決めつけず、判定したい出力は代替画面から戻した後に出す。"
preflight_check: "代替画面や画面の復元を含むテスト出力を設計するとき、ConPTY が元の画面を描き直すことを前提に、確認したい出力の位置（戻した後）を決める"
gate_check: "E250（termchild unsupported の後の行が OK、クリップボード・タイトル不変）が合格している証拠"
detection: "ulide-perf e2e --only terminal の E250"
promotion_condition: "代替画面を使う別のテスト（E2E・termchild の新しい種類）で同じ消え方に再び当たったとき"
promotion_candidate: "termchild の出力規約（確認したい出力は代替画面から戻した後）を contracts/perf-cli.md のチェックリストにして新しい種類を足すときに確認する"
---

# 開発ナレッジ報告書

## タイトル
ConPTY の代替画面（?1049）の中で出した出力が画面に残らない

## 概要
E250 で、試験用プログラム `termchild unsupported` が出す `OK` が IDE のターミナルの表示に残らなかった。代替画面（`ESC[?1049h/l`）は ConPTY 自身が扱い、戻すときに元の画面を描き直すため、代替画面の中で出した出力は残らない。IDE の VT 実装の不具合ではなく、`termchild` が `OK` を代替画面から戻した後に出すよう直した。

## 背景
- プロジェクト: light-DE（ulide。軽量 IDE）
- 機能 / 作業内容: 単位 #12 ターミナルの E2E E250（未対応のシーケンスが画面・クリップボード・タイトルを変えない）
- 技術スタック: Rust 2024、Win32、ConPTY、`ulide-term`（VT の解釈）、`ulide-perf`（`termchild`）
- 環境: Windows 11 26200、Release ビルド
- 発生タイミング: E2E の実行中（E250）
- 関連ファイル: crates/perf の termchild、specs/013-integrated-terminal/contracts/perf-cli.md §1
- 関連コマンド: `ulide-perf e2e --only terminal`、`ulide-perf termchild unsupported`

## 問題
- 期待した挙動: 未対応のシーケンスの後に出した `OK` が次の行に表示される
- 実際の挙動: 代替画面の中で出した `OK` が表示に残らない
- エラーメッセージ: なし
- 再現手順: `termchild unsupported` を IDE のターミナルで実行し、代替画面（`?1049`）の中で `OK` を出す

## 原因
- 推測した原因: 未確認（会話に推測の記録なし）
- 確定した原因: 代替画面（`?1049`）は ConPTY 自身が扱い、戻すときに元の画面を描き直す。そのため代替画面の中で出した出力は IDE の表示に残らない
- 原因カテゴリ: Environment
- 根拠: `OK` を代替画面から戻した後に出すよう `termchild` を直すと E250 が合格した

## 学習
- 間違った前提 (Wrong assumption): 画面に出したテキストは、代替画面に入っていても、戻した後にも残る
- 正しい判断 (Correct approach): ConPTY は代替画面の内容を戻すときに捨てて元の画面を描き直す。確認したい出力は代替画面を抜けた後に出す。表示が消えたとき、先に ConPTY の挙動を確かめてから IDE の VT 実装を疑う

## 解決策
- 試したこと: 会話に失敗した試行の記録なし
- 最終的な修正: `termchild unsupported` が `OK` を代替画面から戻した後に出すようにした。contracts/perf-cli.md §1 に注記した
- 変更ファイル: crates/perf の termchild、specs/013-integrated-terminal/contracts/perf-cli.md
- Before / After: Before＝代替画面の中で `OK` を出す。After＝代替画面から戻した後に `OK` を出す

## 検証
- 検証方法: `ulide-perf e2e --only terminal`（E250）
- テスト結果: E250 合格（コマンドの次の行が `OK`、クリップボード `keep` のまま、タイトル不変）。全体の E2E は 253/253 合格
- ビルド結果: success（Release）
- 残課題: なし

## 再発防止
- 防止策: 代替画面を使うテストでは、確認したい出力を代替画面から戻した後に出す
- 次回チェック手順: ConPTY 経由で出力が消えるときは、代替画面・画面の復元を伴っていないか先に確認する
- チェックリスト項目: [ ] 代替画面を使う試験用出力の確認対象は、戻した後に出している
- 機械的な検出 (Detection): E2E E250
- 完了前の確認 (Quality gate): E250 が合格している

## 再発・昇格
- Incident ID: INC-20261203-002
- Lesson key: conpty-owns-alt-screen-test-output-after-return
- 関連incident: なし
- 再発回数: 1
- 現在の防止レベル: 2（E250 は試験用プログラムの修正後の出力を確かめるが、新しい代替画面のテストへの規約は手順で守る）
- 次の昇格条件: 代替画面を使う別のテストで同じ消え方に当たったとき
- 昇格候補: termchild の出力規約を contracts/perf-cli.md のチェックリストにする

## 検索タグ
- Tech: rust, windows, conpty, vt
- Error Type: output-missing, alt-screen
- Library: ulide-term, ulide-perf
- Keywords: ConPTY, 代替画面, 1049, termchild, unsupported, OK が消える, E250
