# CLAUDE.md

Claude Code 向けのプロジェクトガイド。

<!-- agent-container:knowledge-loop:start -->
## 品質学習ループ（agent-container 自動生成）

- 実装前: `quality-preflight`で関連する過去の失敗だけを事前チェックにする。
- トラブル時: `consult-knowledge`で検索し、解決後の記録依頼は`record-trouble`へ渡す。
- 完了前: `quality-gate`で関連チェックと検証を確認し、`NOT READY`では完了しない。
- 記録本体と大規模gateは別Claudeセッションへ移し、メインのコンテキストを守る。

手動検索: `node .claude/skills/consult-knowledge/scripts/search-knowledge.cjs "<語1>" "<語2>"`。詳細は `knowledge/README.md`。
<!-- agent-container:knowledge-loop:end -->
