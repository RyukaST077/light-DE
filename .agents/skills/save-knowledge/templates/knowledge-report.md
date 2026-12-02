---
title: "{{TITLE}}"
date: "{{DATE}}"
incident_id: "{{INCIDENT_ID}}"
cause_category: "{{CAUSE_CATEGORY}}"
tech: [{{TAG_TECH}}]
error_type: [{{TAG_ERROR_TYPE}}]
library: [{{TAG_LIBRARY}}]
keywords: [{{TAG_KEYWORDS}}]
status: "{{STATUS}}"   # resolved | workaround | unresolved
distribution: "{{DISTRIBUTION}}"   # project | source-only
lesson_key: "{{LESSON_KEY}}"
lesson_status: "{{LESSON_STATUS}}"   # active | archived
severity: "{{SEVERITY}}"   # low | medium | high | critical
recurrence_count: {{RECURRENCE_COUNT}}
prevention_level: {{PREVENTION_LEVEL}}   # 1 incident, 2 checklist, 3 automated check, 4 blocking control
related_paths: "{{RELATED_PATHS}}"
applies_when: "{{APPLIES_WHEN}}"
lesson: "{{LESSON}}"
preflight_check: "{{PREFLIGHT_CHECK}}"
gate_check: "{{GATE_CHECK}}"
detection: "{{DETECTION}}"
promotion_condition: "{{PROMOTION_CONDITION}}"
promotion_candidate: "{{PROMOTION_CANDIDATE}}"
---

# 開発ナレッジ報告書

## タイトル
{{TITLE}}

## 概要
{{SUMMARY}}

## 背景
- プロジェクト: {{CTX_PROJECT}}
- 機能 / 作業内容: {{CTX_FEATURE}}
- 技術スタック: {{CTX_TECH_STACK}}
- 環境: {{CTX_ENVIRONMENT}}
- 発生タイミング: {{CTX_TIMING}}
- 関連ファイル: {{CTX_RELATED_FILES}}
- 関連コマンド: {{CTX_RELATED_COMMAND}}

## 問題
- 期待した挙動: {{PROB_EXPECTED}}
- 実際の挙動: {{PROB_ACTUAL}}
- エラーメッセージ: {{PROB_ERROR_MESSAGE}}
- 再現手順: {{PROB_REPRODUCTION}}

## 原因
- 推測した原因: {{CAUSE_SUSPECTED}}
- 確定した原因: {{CAUSE_CONFIRMED}}
- 原因カテゴリ: {{CAUSE_CATEGORY}}
- 根拠: {{CAUSE_EVIDENCE}}

## 学習
- 間違った前提 (Wrong assumption): {{WRONG_ASSUMPTION}}
- 正しい判断 (Correct approach): {{CORRECT_APPROACH}}

## 解決策
- 試したこと: {{SOL_ATTEMPTS}}
- 最終的な修正: {{SOL_FINAL_FIX}}
- 変更ファイル: {{SOL_CHANGED_FILES}}
- Before / After: {{SOL_BEFORE_AFTER}}

## 検証
- 検証方法: {{VER_HOW}}
- テスト結果: {{VER_TEST}}
- ビルド結果: {{VER_BUILD}}
- 残課題: {{VER_REMAINING}}

## 再発防止
- 防止策: {{PREV_ACTIONS}}
- 次回チェック手順: {{PREV_NEXT_STEPS}}
- チェックリスト項目: {{PREV_CHECKLIST}}
- 機械的な検出 (Detection): {{DETECTION}}
- 完了前の確認 (Quality gate): {{GATE_CHECK}}

## 再発・昇格
- Incident ID: {{INCIDENT_ID}}
- Lesson key: {{LESSON_KEY}}
- 関連incident: {{RELATED_INCIDENTS}}
- 再発回数: {{RECURRENCE_COUNT}}
- 現在の防止レベル: {{PREVENTION_LEVEL}}
- 次の昇格条件: {{PROMOTION_CONDITION}}
- 昇格候補: {{PROMOTION_CANDIDATE}}

## 検索タグ
- Tech: {{TAG_TECH}}
- Error Type: {{TAG_ERROR_TYPE}}
- Library: {{TAG_LIBRARY}}
- Keywords: {{TAG_KEYWORDS}}
