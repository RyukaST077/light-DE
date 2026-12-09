# AGENTS.md

エージェント（Antigravity / Gemini / Codex）向けのプロジェクトガイド。

<!-- agent-container:knowledge-loop:start -->
## 品質学習ループ（agent-container 自動生成）

- 実装前: `quality-preflight`で関連する過去の失敗だけを事前チェックにする。
- トラブル時: `consult-knowledge`で検索し、解決後の記録依頼は`record-trouble`へ渡す。
- 完了前: `quality-gate`で関連チェックと検証を確認し、`NOT READY`では完了しない。
- 記録本体と大規模gateは別セッション / サブエージェントへ移し、メインのコンテキストを守る。

手動検索: `node .agents/skills/consult-knowledge/scripts/search-knowledge.cjs "<語1>" "<語2>"`。詳細は `knowledge/README.md`。
<!-- agent-container:knowledge-loop:end -->

# このプロジェクトの目的
- できるだけ軽量のIDEを作成すること。
- すべての判断は軽量にするにはどうするべきかを基準に考える

# 開発のフロー
原則は `.specify/memory/constitution.md`（変更は feature-constitution）。進み具合は `specs/backlog.md`。

## 機能の追加・仕様の変更
1. feature-specify：docs/ をもとに、1 回に 1 機能の仕様書を作る
2. feature-clarify：省略しない（specify の中で質問した場合も実行する）。質問がなければ「曖昧な点なし」と spec.md の Clarifications に残す
3. feature-plan：実装計画を作る（現在の機能の参照先も、この中で更新される）
4. feature-tasks：計画を tasks.md に分解する
5. quality-preflight → feature-implement → quality-gate（`implement` スキルは使わない）

## 小さな変更（仕様・設計が変わらないバグ修正、CI、文書）
- spec は作らない。コード・設定の変更は quality-preflight → 修正 → 検証 → quality-gate の順に行う。
- 仕様・設計・性能予算に影響すると分かったら、上の流れに切り替える。

## 検証
- コードの変更：`cargo xtask ci`
- 画面・操作の変更：`cargo run --release -p ulide-perf -- e2e`（先に `cargo build --release -p ulide-app`。Playwright は使わない）。機能の追加では結果を `specs/<機能>/e2e-report.md` に残す
- 性能に関わる変更：`cargo run --release -p ulide-perf -- run --kind auto --quick`

<!-- SPECKIT START -->
## Active Spec Kit Feature

- Implementation plan: `.specify/feature.json` の `feature_directory` にある `plan.md`
<!-- SPECKIT END -->
