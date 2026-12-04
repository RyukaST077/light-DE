---
title: "操作を繰り返すと IDE の PWS が増え続ける（変わり続ける文字列のレイアウトキャッシュと、従来ヒープの確保済みの増加）"
date: "2026-12-04"
incident_id: "INC-20261204-001"
cause_category: "Resource"
tech: [rust, windows, directwrite, win32-heap, segment-heap]
error_type: [memory-growth, PWS-growth, soak-failure]
library: [ulide-ui, ulide-platform, ulide-platform-win32, ulide-app]
keywords: [PWS, 長時間試験, soak, L1, NFR-012, レイアウトキャッシュ, 推定コスト, 代替フォント, ステータスバー, SegmentHeap, マニフェスト, HeapCompact]
status: "resolved"
distribution: "project"
lesson_key: "repeated-operation-pws-growth-check-volatile-cache-keys-cost-estimates-and-heap-type"
lesson_status: "active"
severity: "high"
recurrence_count: 1
prevention_level: 3
related_paths: "crates/ui/src/shell.rs, crates/app/src/controller.rs, crates/platform/src/ui.rs, crates/platform/src/fake.rs, crates/platform-win32/src/text.rs, crates/ui/src/overlays/find_bar.rs, crates/ui/src/overlays/quick_open.rs, crates/app/ulide.exe.manifest, crates/perf/src/soak.rs"
applies_when: "画面に出す文字列が頻繁に変わる部品（行・列、件数、進捗）を足すとき、レイアウトやグリフのキャッシュの推定コストを決める・変えるとき、または長時間試験（soak）で操作の繰り返しに比例して PWS が増えるとき"
lesson: "頻繁に変わる文字列を文字列キーのレイアウトキャッシュに入れない（枠 1 つを使い回すか、キャッシュしない描画にする）。推定コストは文字数だけでなく代替フォント（日本語・絵文字）を含めて実測で確かめる。使用中の量が一定で確保済みだけが増えるなら、従来ヒープの性質を疑い、マニフェストの heapType=SegmentHeap を試す。"
preflight_check: "頻繁に変わる文字列を描く部品を足すときは、その文字列をキャッシュに入れない（枠の使い回し／transient）設計にし、レイアウトの推定コストを日本語の文字列でも実測して決める"
gate_check: "ulide-perf soak --minutes 3 が比 ≤ 1.10 で合格し、termperf TM7 のエディタ入力の対照（100 打鍵）が +0.5 MB 以内である証拠"
detection: "ulide-perf soak（L1：比 ≤ 1.10）と termperf TM7 の対照。text.rs の単体テスト（fallback_fonts_add_to_the_cost_estimate）、shell.rs の単体テスト（shaped_status_cursor_reuses_one_slot_and_reshapes_only_on_change）"
promotion_condition: "別の変わり続ける文字列（件数・進捗・タイトル）で同じ増加が再発したとき、文字列キーのキャッシュへ入れる経路を限定する（描画 API の既定を transient にする）"
promotion_candidate: "UI の draw_text に渡す文字列の種類（固定ラベル／変わる値）を型で分けるか、soak を CI の週次に加えて検出を自動化する（perf.yml は設定済み）"
---

# 開発ナレッジ報告書

## タイトル
操作を繰り返すと IDE の PWS が増え続ける（変わり続ける文字列のレイアウトキャッシュと、従来ヒープの確保済みの増加）

## 概要
調査項目として残っていた PWS の増加 2 件を調べて直した。(1) エディタで 1 文字入力するたびに約 8.5 KB 増える件は、ステータスバーの「行 N, 列 M」を文字列キーのレイアウトキャッシュへ入れていたことと、日本語を含むレイアウトの推定コストが実測の約 1/6 だったことが原因。(2) 長時間試験で操作 1 周あたり約 10 KB 増える件は、使用中の量が一定のまま従来のヒープの確保済みの量だけが増えていたことが原因で、マニフェストの `heapType=SegmentHeap` で解消した。

## 背景
- プロジェクト: light-DE（ulide。軽量 IDE）
- 機能 / 作業内容: 単位 #15 の検証（長時間試験 L1）で見つかった調査項目の修正（PO の依頼：メモリ増加の調査と修正）
- 技術スタック: Rust 2024、Win32、DirectWrite（レイアウトのキャッシュ）、GDI
- 環境: Windows 11 26200、Release ビルド、開発機（基準機ではない）
- 発生タイミング: `ulide-perf soak`（L1）と `termperf` TM7 の対照の測定中
- 関連ファイル: crates/ui/src/shell.rs、crates/app/src/controller.rs、crates/platform/src/ui.rs、crates/platform/src/fake.rs、crates/platform-win32/src/text.rs、crates/ui/src/overlays/find_bar.rs、crates/ui/src/overlays/quick_open.rs、crates/app/ulide.exe.manifest
- 関連コマンド: `ulide-perf soak --minutes 3`、`ulide-perf termperf --only tm7`、`ulide-perf latency --samples 100`

## 問題
- 期待した挙動: 操作を繰り返しても PWS が横ばい（長時間試験で終了時 ÷ 開始時 ≤ 1.10：NFR-012）。1 文字入力で PWS が増え続けない
- 実際の挙動: (1) 1 文字ごとに約 8.5 KB 増える（400 文字で +3.5 MB）。(2) 1 周（ファイル名検索で開く・1 文字入力・保存・閉じる、ターミナルで `dir`・閉じる）あたり約 10〜11 KB 増える（3 分・37 周で比 1.10〜1.11、25 分・304 周で 4.10 → 5.17 MB、比 1.26）
- エラーメッセージ: なし（測定値の基準超過。`soak: 3 min, 37 cycles, PWS 3.99 -> 4.43 MB, ratio 1.111 (<= 1.1) ... -> FAIL`）
- 再現手順: `ulide-perf soak --minutes 3`、`ulide-perf termperf --only tm7`

## 原因
- 推測した原因: 単位 #12 の調査では「行のレイアウトの作り直し」までしか分からず未特定だった
- 確定した原因:
  - (1) ステータスバーの「行 N, 列 M」を `draw_text`（文字列キーの `strs` キャッシュ）で描いていた。打鍵ごとに文字列が変わり、新しい項目が増えた。日本語を含むレイアウトは代替フォントを使い、温めた後の実測で 1 個あたり PWS 約 6.5 KB（private 約 20 KB）だが、推定コスト `256 + 64 × 文字数` は約 1 KB。UI のキャッシュ上限（推定 1 MiB）に達するまでに実メモリは約 8 MB まで増えうる。ASCII の短い文字列は約 1.2 KB で推定どおり
  - (2) プロセスの既定のヒープ（従来のヒープ）で、使用中の量は一定（allocated 約 1.56 MB）のまま、確保済みの量（committed）が 3.10 → 3.77 MB と 1 周あたり約 11 KB 増えた。Rust 側の生存確保（約 443 KB・560 個）・ハンドル（約 200）・GDI（27）・USER（15〜18）は一定で、リークではない。`HeapCompact` を 10 秒ごとに呼んでも戻らない
- 原因カテゴリ: Resource
- 根拠: 周回を分割した soak（クイックオープンのみ 比 1.26／開いて閉じるのみ 比 1.09）、一時的な `GlobalAlloc` の計数、`GetGuiResources`・ハンドル数の採取、`GetProcessHeaps` + `HeapSummary` の allocated と committed の比較、温めた後の文字列種類別のレイアウトの実測（ascii8 約 1.2 KB、jp8 約 6.5 KB、jp40 約 8.5 KB）、修正後の soak の比（1.003〜1.005）

## 学習
- 間違った前提 (Wrong assumption): 描く文字列はどれも同じようにキャッシュしてよい。レイアウトの推定コストは文字数で決まる。PWS が増え続けるのは使っている側のリークで、使用中の量が一定ならほかに原因はない
- 正しい判断 (Correct approach): 頻繁に変わる文字列はキャッシュに入れない（枠 1 つの使い回し）。推定コストは代替フォントを使う文字列でも実測する。使用中の量が一定で確保済みだけが増えるときは、従来ヒープの性質を疑い、ヒープの種類（SegmentHeap）を変えて比べる。切り分けは「周回を分割 → 生存確保の計数 → ハンドル・GDI → ヒープの allocated と committed」の順に、リークかヒープの性質かを分ける

## 解決策
- 試したこと:
  - 件数・行列を `draw_transient_text` にする案：毎回 `CreateTextLayout` が 2 回走り、入力遅延の中央値が約 +0.6 ms 悪化したため、行列は採用しなかった（件数の表示だけ transient）
  - 周期的な `HeapCompact`：効かなかった（INC-20261203-003 と同じ）
- 最終的な修正:
  - ステータスバーの行・列は `LayoutKey { owner: layout_owner::STATUS_CURSOR (0xFFFF_FF05), line: 0, revision }` の枠 1 つを `Shell::shape_status`（描画の前に controller から呼ぶ）で整形し、`draw_shaped` で描く（変わったときだけ整形し直す）
  - 検索バー・ファイル名検索の件数は `draw_transient_text`
  - text.rs：`FALLBACK_COST`（6 KB）と `text_cost` を足し、U+2E80 以降の文字（CJK・かな・ハングル・全角・絵文字）を含む文字列の推定に加える（文字列キャッシュ・キーで引くキャッシュの両方）
  - `crates/app/ulide.exe.manifest` の windowsSettings に `<heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>`（Windows 10 2004 以降）
  - 試験用に `RecordingRenderer.transient` を足した
- 変更ファイル: 上の関連ファイルに同じ。設計書 M-001・M-022・M-029、specs/backlog.md（調査項目を解決済みに）、specs/016-perf-ci-package/e2e-report.md §5
- Before / After:
  - Before：行・列は `draw_text`（文字列キャッシュ）、推定は文字数のみ、従来のヒープ
  - After：行・列は枠 1 つ、推定に代替フォントの分を加算、セグメントヒープ

## 検証
- 検証方法: `ulide-perf soak --minutes 3`、`termperf --only tm7`、`latency --samples 100`（旧ビルドと交互 3 回）、`startup --runs 20`（交互 3 回）、`idle`、`ulide-perf e2e`（全体）、`cargo test --workspace`
- テスト結果: soak 3 分 比 1.10〜1.11 → 1.003〜1.005（PWS 3.54 → 3.56 MB、開始時 4.0 → 3.5 MB）。TM7 の対照（100 打鍵）+0.87 → +0.20 MB。入力遅延 p50 1.14 → 1.26 ms・p95 4.08 → 3.96 ms（差なし）。起動の中央値 27.40 → 27.13 ms。アイドルの PWS 1.36／2.72 → 1.37／2.68 MB。TM6 の閉じた後 +0.34 → +0.07 MB。E2E 288/288、単体 2,683 件合格・失敗 0
- ビルド結果: success（exe 2,438,144 → 2,439,168 B：+1,024 B）
- 残課題: 長時間試験の 8 時間の本番は未実施（週 1 回の perf.yml で継続して確認）。TM8（b）の IDE の終了でターミナルの子プロセスが残る件と、TM3 の描画回数の上限超えが回によって出る件は、この修正と無関係の既存の問題で backlog の調査項目に記録した

## 再発防止
- 防止策: 変わり続ける文字列は枠の使い回しかキャッシュしない描画にする。レイアウトの推定コストは代替フォントを含めて実測で決める。PWS の増加は soak で比を見て、リークかヒープの性質かを切り分ける
- 次回チェック手順: ステータスバーやバーに数値・進捗など変わる文字列を足すとき、`draw_text` ではなく枠の使い回し（`shape_line` + `draw_shaped`）か `draw_transient_text` を使う。日本語を含む文字列で 400 件程度のレイアウトの PWS を測り、推定との差を確かめる。`soak --minutes 3` を回して比を見る
- チェックリスト項目: 変わる文字列をキャッシュに入れていないか／推定コストを日本語でも実測したか／soak の比が 1.10 以下か
- 機械的な検出 (Detection): `ulide-perf soak`（L1）、termperf TM7、text.rs の `fallback_fonts_add_to_the_cost_estimate`、shell.rs の `shaped_status_cursor_reuses_one_slot_and_reshapes_only_on_change`
- 完了前の確認 (Quality gate): soak 3 分の比 ≤ 1.10 と TM7 の対照 ≤ +0.5 MB の合格の証拠

## 再発・昇格
- Incident ID: INC-20261204-001
- Lesson key: repeated-operation-pws-growth-check-volatile-cache-keys-cost-estimates-and-heap-type
- 関連incident: INC-20261203-003（小さな確保が解放後も OS へ戻らない・レイアウトキャッシュの費用漏れ。同じ DirectWrite のキャッシュの推定コストと従来ヒープの性質に関わる）
- 再発回数: 1
- 現在の防止レベル: 3
- 次の昇格条件: 別の変わり続ける文字列（件数・進捗・タイトル）で同じ増加が再発したとき、文字列キーのキャッシュへ入れる経路を限定する
- 昇格候補: UI の描画 API で固定ラベルと変わる値を型で分ける、または soak の自動実行（perf.yml の週次）を検出の主にする

## 検索タグ
- Tech: rust, windows, directwrite, win32-heap, segment-heap
- Error Type: memory-growth, PWS-growth, soak-failure
- Library: ulide-ui, ulide-platform, ulide-platform-win32, ulide-app
- Keywords: PWS, 長時間試験, soak, L1, NFR-012, レイアウトキャッシュ, 推定コスト, 代替フォント, ステータスバー, SegmentHeap, マニフェスト, HeapCompact
