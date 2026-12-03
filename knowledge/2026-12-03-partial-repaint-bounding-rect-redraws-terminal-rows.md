---
title: "離れた 2 か所の無効化で間にあるターミナルの行まで描き直され、エディタの入力が遅くなる"
date: "2026-12-03"
incident_id: "INC-20261203-004"
cause_category: "Code/Logic"
tech: [rust, windows, gdi, win32]
error_type: [latency-regression, over-repaint]
library: [ulide-platform-win32]
keywords: [WM_PAINT, 無効領域, 外接矩形, rcPaint, COMPLEXREGION, 帯描画, 再描画, TM10, SC-014, 入力遅延]
status: "resolved"
distribution: "project"
lesson_key: "paint-by-bounding-rect-of-split-invalid-region-repaints-gap"
lesson_status: "active"
severity: "medium"
recurrence_count: 1
prevention_level: 3
related_paths: "crates/platform-win32/src/render.rs, crates/platform-win32/src/window.rs, docs/02_Detailed_Design/11_Module_Design/M-022_win32_render.md"
applies_when: "WM_PAINT の描画範囲・帯描画・無効化の矩形の扱いを変えるとき、または複数の領域（エディタとステータスバーとパネル）が同時に無効になる画面を作るとき"
lesson: "無効領域が離れた複数の矩形になるとき、rcPaint（外接矩形）で描画範囲を切ると間の領域まで描き直す。GetUpdateRgn で領域を取り、帯ごとに帯と無効領域の重なりだけを描く。"
preflight_check: "描画の範囲を決めるコードは、無効領域が複数の矩形のとき（COMPLEXREGION）に間の領域を描かないことを確かめる"
gate_check: "ターミナル表示中のエディタの入力で 1 打鍵あたりの整形行数が未起動と同じ（描画プロファイル）で、termperf TM10 が合格している証拠"
detection: "ulide-perf termperf（TM10）。描画ログ ULIDE_PERF_PAINT_LOG の bands・shaped の数"
promotion_condition: "別のパネルの追加で同じ過剰な描き直しが再発したとき、複数矩形の無効化を使った描画の単体テストを足す"
promotion_candidate: "render.rs の帯と無効領域の交差の計算の単体テスト、または 1 打鍵あたりの shaped 行数の上限を見る E2E"
---

# 開発ナレッジ報告書

## タイトル
離れた 2 か所の無効化で間にあるターミナルの行まで描き直され、エディタの入力が遅くなる

## 概要
ターミナルのパネルを表示したままエディタに文字を入力すると、入力の p95 が前のビルドより約 1.9 ms 悪化した。編集行とステータスバーの 2 か所が無効になるとき、帯描画の範囲を無効領域の外接矩形（`rcPaint`）で切っていたため、間にあるターミナルの行まで毎回描き直していた。`paint_impl` で帯ごとに「帯と無効領域の重なり」の外接矩形だけを描くようにして直した。

## 背景
- プロジェクト: light-DE（ulide。軽量 IDE）
- 機能 / 作業内容: 単位 #12 ターミナルの TM10（SC-014：入力の後退なし）
- 技術スタック: Rust 2024、Win32、GDI の帯描画（128 px）、DirectWrite
- 環境: Windows 11 26200、Release ビルド
- 発生タイミング: `ulide-perf termperf`（TM10）の測定中
- 関連ファイル: crates/platform-win32/src/render.rs（`paint_impl`）、crates/platform-win32/src/window.rs（WM_PAINT）、M-022_win32_render.md
- 関連コマンド: `ulide-perf termperf --only tm10`、描画ログは `ULIDE_PERF_PAINT_LOG`

## 問題
- 期待した挙動: ターミナル表示中のエディタの入力が、前のビルドから +1.0 ms 以内（SC-014）
- 実際の挙動: p95 が約 +1.9 ms 悪化（表示中 5.08 ms ／ 前のビルド 3.06 ms の測定）。描画プロファイルで 1 打鍵あたり 4 帯・9 行を整形（未起動は 2 帯・4 行）
- エラーメッセージ: なし（基準超過）
- 再現手順: ターミナルを開いてプロンプトで待たせ、エディタへ戻して 1 文字ずつ入力する（`termperf --only tm10`）

## 原因
- 推測した原因: ターミナルの再描画の合図が打鍵のたびに出ている、エディタが全画面を無効にしている
- 確定した原因: 無効領域が編集行とステータスバーの 2 か所のとき、帯ごとの描画範囲を無効領域の外接矩形で切っていた。そのため間にあるターミナルの行まで毎回塗り・描き・転送していた。invalidate の記録で、打鍵ごとの無効化は編集行とステータスバーの 2 か所だけだったことを確認した
- 原因カテゴリ: Code/Logic
- 根拠: 修正後は同じ打鍵で整形が 4 行（未起動と同じ）になり、p95 が基準内に入った

## 学習
- 間違った前提 (Wrong assumption): 描く範囲は WM_PAINT の `rcPaint`（無効領域の外接矩形）で十分である
- 正しい判断 (Correct approach): 無効領域が離れた複数の矩形のときは、`GetUpdateRgn` で領域を取り、帯ごとに領域との交差だけを描く。画面に新しい要素（パネル）を足したら、その要素が無効にされていなくても描き直されていないかを、整形行数・帯の数で確かめる

## 解決策
- 試したこと:
  - 無効化の呼び出しを記録して調べた（エディタの全体を無効にしている箇所はなかった）。最初のログ取りは遅くて準備が失敗したので、矩形だけを記録する形に変えた
  - 帯の数・整形行数を描画ログで比べた（未起動 2 帯・4 行、ターミナル表示中 4 帯・9 行）
- 最終的な修正: `window.rs` の WM_PAINT で `GetUpdateRgn` が `COMPLEXREGION` のときだけ領域を渡し、`render.rs` の `paint_impl` で帯ごとに `SetRectRgn` と `CombineRgn(RGN_AND)` と `GetRgnBox` で「帯 ∩ 無効領域」の外接矩形を求めて、その範囲だけを塗り・描き・転送する。`NULLREGION` の帯は飛ばす。作業用の領域は `Drop` で解放する。帯の原点（128 px の格子）は変えない（E238 の画素の一致のため）。M-022 に注記
- 変更ファイル: crates/platform-win32/src/render.rs、crates/platform-win32/src/window.rs、M-022_win32_render.md
- Before / After: Before＝帯の範囲を無効領域の外接矩形で切る。After＝帯ごとに「帯 ∩ 無効領域」の外接矩形だけ

## 検証
- 検証方法: `ulide-perf termperf --only tm10`、描画ログで 1 打鍵あたりの帯・整形行数
- テスト結果: 描画プロファイルで 1 打鍵あたり 4 行の整形（未起動と同じ）。TM10：未起動 2.68 ms、表示中 3.70 ms、前のビルド 3.60 ms（差 +0.10 ms、基準 ≤ +1.0）。E238 を含む全体の E2E は 253/253 合格。cargo test は 2,410 件合格
- ビルド結果: success。exe は +203,264 B（上限 204,800 B）
- 残課題: なし

## 再発防止
- 防止策: 複数矩形の無効領域では帯と領域の交差だけを描く。新しいパネルを足したとき、1 打鍵あたりの整形行数を未起動と比べる
- 次回チェック手順: 入力の遅延が悪化したら、描画ログ（`ULIDE_PERF_PAINT_LOG`）の bands と shaped を、条件ごとに比べる。次に無効化の矩形を記録する
- チェックリスト項目: [ ] 無効領域が 2 か所以上でも間の領域を描かない [ ] パネル表示中の 1 打鍵の shaped 行数が未起動と同じ
- 機械的な検出 (Detection): TM10 と描画ログの bands・shaped
- 完了前の確認 (Quality gate): TM10 が合格し、E238 を含む E2E が全合格している

## 再発・昇格
- Incident ID: INC-20261203-004
- Lesson key: paint-by-bounding-rect-of-split-invalid-region-repaints-gap
- 関連incident: INC-20261203-005（TM10 の測定の不具合。同じ測定で別の原因）
- 再発回数: 1
- 現在の防止レベル: 3（TM10 が検出）
- 次の昇格条件: 別のパネルで同じ過剰な描き直しが再発したとき
- 昇格候補: 帯と無効領域の交差の単体テスト、または 1 打鍵あたりの shaped 行数を見る E2E

## 検索タグ
- Tech: rust, windows, gdi, win32
- Error Type: latency-regression, over-repaint
- Library: ulide-platform-win32
- Keywords: WM_PAINT, 無効領域, 外接矩形, rcPaint, COMPLEXREGION, 帯描画, 再描画, TM10, SC-014, 入力遅延
