---
title: "統合ターミナルで Ctrl+C が効かない（Ctrl+C 無視の印がシェルへ引き継がれる）"
date: "2026-12-03"
incident_id: "INC-20261203-001"
cause_category: "Environment"
tech: [rust, windows, conpty, win32]
error_type: [ctrl-c-ignored, SetConsoleCtrlHandler]
library: [ulide-platform-win32]
keywords: [Ctrl+C, 無視フラグ, 継承, ConPTY, ping, シェル, 起動元, E263]
status: "resolved"
distribution: "project"
lesson_key: "inherited-process-state-must-be-reset-before-spawning-child"
lesson_status: "active"
severity: "medium"
recurrence_count: 1
prevention_level: 3
related_paths: "crates/platform-win32/src/pty.rs, crates/perf/src/e2e_term.rs"
applies_when: "子プロセス（シェル等）を起動するコードを書く・直すとき、特に測定ツールやランチャー経由で起動された場合の挙動を確かめるとき"
lesson: "親プロセスの Ctrl+C 無視状態（SetConsoleCtrlHandler(NULL,TRUE) 相当）は子へ引き継がれる。子を作る前に自分で明示的に解除し、起動元の状態に頼らない。"
preflight_check: "子プロセスを起動する前に、親から引き継ぐ状態（Ctrl+C 無視・環境変数・ハンドル）を明示的に初期化しているか確認する"
gate_check: "測定ツール（ulide-perf）経由で起動した IDE でも E263（ping 中の Ctrl+C でプロンプトへ戻る）が合格している証拠"
detection: "ulide-perf e2e --only terminal の E263（ツールから IDE を起動するため、無視の印つきで起動された状態を毎回再現する）"
promotion_condition: "別の子プロセス起動経路（別のシェル・補助プロセス）で同じ継承の問題が再発したとき、子の起動を 1 か所にまとめて初期化を強制する"
promotion_candidate: "子プロセスの起動を 1 つの関数にまとめ、その関数の単体テストか E2E で引き継ぎ状態の解除を検査する"
---

# 開発ナレッジ報告書

## タイトル
統合ターミナルで Ctrl+C が効かない（Ctrl+C 無視の印がシェルへ引き継がれる）

## 概要
`ulide-perf`（測定ツール）や一部のランチャーから起動した IDE では、統合ターミナルのシェルで `ping` 中に Ctrl+C を押しても止まらなかった。IDE が「Ctrl+C を無視する」印つきで起動されると、その印が ConPTY のシェルと子プロセスに引き継がれるのが原因。シェルを作る前に `SetConsoleCtrlHandler(None, false)` で印を外して直した。

## 背景
- プロジェクト: light-DE（ulide。軽量 IDE）
- 機能 / 作業内容: 単位 #12 ターミナル（specs/013-integrated-terminal）の E2E E263
- 技術スタック: Rust 2024、Win32、ConPTY（ulide-platform-win32）
- 環境: Windows 11 26200、Release ビルド
- 発生タイミング: E2E（E263）の実行中
- 関連ファイル: crates/platform-win32/src/pty.rs
- 関連コマンド: `ulide-perf e2e --only terminal`

## 問題
- 期待した挙動: `ping` の実行中に Ctrl+C を押すと中断されてプロンプトへ戻る
- 実際の挙動: Ctrl+C を押しても `ping` が止まらない
- エラーメッセージ: なし（無視されるだけで出力は出ない）
- 再現手順: 測定ツールなど「Ctrl+C を無視する」印つきのプロセスから IDE を起動 → ターミナルを開く → `ping` を実行 → Ctrl+C を送る

## 原因
- 推測した原因: 未確認（会話に推測の記録なし）
- 確定した原因: 親が「Ctrl+C を無視する」印つきで起動されると、その印はシェルと子プロセスに引き継がれる。IDE 自身が印つきで起動されていたため、ConPTY のシェルも Ctrl+C を無視した
- 原因カテゴリ: Environment
- 根拠: シェルを作る前に `SetConsoleCtrlHandler(None, false)` で印を外すと E263 が合格した（修正前後の比較）

## 学習
- 間違った前提 (Wrong assumption): 新しく作る子プロセス（シェル）は、起動元がどうであっても通常の Ctrl+C の扱いで始まる
- 正しい判断 (Correct approach): 子を作る側が、引き継がれる状態（Ctrl+C の無視の印など）を作る前に明示的に初期化する。測定ツール・ランチャー経由でも同じに動くことを E2E で確かめる

## 解決策
- 試したこと: 会話に失敗した試行の記録なし
- 最終的な修正: シェルを作る前に `SetConsoleCtrlHandler(None, false)` で Ctrl+C の無視の印を外す
- 変更ファイル: crates/platform-win32/src/pty.rs
- Before / After: Before＝印を引き継いだままシェルを作る。After＝シェルを作る前に `SetConsoleCtrlHandler(None, false)`

## 検証
- 検証方法: `ulide-perf e2e --only terminal`（E263）
- テスト結果: E263 合格（`ping` 中の Ctrl+C でプロンプトへ戻る、F6 でフォーカスが移りシェルへは何も送らない）。全体の E2E は 253/253 合格
- ビルド結果: success（Release）
- 残課題: なし

## 再発防止
- 防止策: 子プロセスを起動する前に、親から引き継ぐ状態を明示的に初期化する
- 次回チェック手順: 子が Ctrl+C に反応しないときは、起動元（測定ツール・ランチャー）が付けた「無視」の印の継承を最初に疑う
- チェックリスト項目: [ ] 子の起動前に引き継ぎ状態を初期化した [ ] 測定ツール経由でも E263 が合格する
- 機械的な検出 (Detection): E2E E263（測定ツールから起動するので印つきの起動を毎回再現する）
- 完了前の確認 (Quality gate): `ulide-perf e2e --only terminal` で E263 が合格している

## 再発・昇格
- Incident ID: INC-20261203-001
- Lesson key: inherited-process-state-must-be-reset-before-spawning-child
- 関連incident: なし
- 再発回数: 1
- 現在の防止レベル: 3（E2E E263 が検出）
- 次の昇格条件: 別の起動経路で同じ継承の問題が再発したとき
- 昇格候補: 子の起動を 1 か所にまとめ、引き継ぎ状態の解除をそこで強制する

## 検索タグ
- Tech: rust, windows, conpty, win32
- Error Type: ctrl-c-ignored, SetConsoleCtrlHandler
- Library: ulide-platform-win32
- Keywords: Ctrl+C, 無視フラグ, 継承, ConPTY, ping, シェル, 起動元, E263
