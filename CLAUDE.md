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

# このプロジェクトの目的
- できるだけ軽量のIDEを作成すること。
- すべての判断は軽量にするにはどうするべきかを基準に考える

# 開発のフロー
1. feature-constitution：プロジェクト全体の原則（憲章）を作成・更新します。以降のすべての工程がこのルールに従います。最初に1回作り、必要に応じて見直します。
2. feature-specify：docs/ の設計書を読んで機能単位に分け、1回の実行につき1機能の仕様書（spec）を作ります。機能を指定しなければ候補の一覧から選べます。
3. feature-clarify：仕様書の曖昧な点について最大5問質問し、回答を仕様書に書き戻します。
4. feature-plan：仕様書と元になった docs/ をもとに実装計画を作ります。技術方針の整理、調査、データモデル、API 契約などが含まれます。
5. feature-agent-context-update（補助）：CLAUDE.md の中の Spec Kit 管理部分を更新し、現在の機能の計画書を指すようにします。plan を作った後や、扱う機能を切り替えたときに使います。
6. feature-tasks：計画を、依存関係の順に並べた tasks.md に分解します。
7. feature-implement：tasks.md のタスクを順に実装します。


<!-- SPECKIT START -->
## Active Spec Kit Feature

- Implementation plan: `specs/014-settings-theme-font/plan.md`
<!-- SPECKIT END -->
