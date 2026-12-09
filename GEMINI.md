# GEMINI.md

Antigravity (Gemini) 向けの軽量補足ルール（共通ルールは `AGENTS.md` を参照、重複記載なし）。

## スキル・ツールの対応（`.agents/skills/`）
- **質問・確認ゲート**: スキル内の確認ゲートや複数選択の質問には `ask_question` ツールを使う。
- **タスク進捗管理**: `implement` 等でのタスクリスト管理には `update_steps`（および `update_focus`）を使う。
- **サブエージェント委譲**:
  - `feature-implement` のタスク実装委譲には `invoke_subagent`（`TypeName: "feature-implementer"` または `"self"`, `Model: "inherit"`）を使う。
  - `record-trouble` や大規模 `quality-gate`（`RECOMMEND_FORK yes`）は、メインコンテキスト保護のため `invoke_subagent`（`TypeName: "self"`）へ委譲する。
- **品質ゲート連携**: `.agents/hooks.json` が注入する `QG_TOKEN` があれば `quality-preflight` / `quality-gate` に渡し、未注入時は `-` を使う。
