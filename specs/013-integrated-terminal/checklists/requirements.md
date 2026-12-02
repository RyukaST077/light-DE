# Specification Quality Checklist: ターミナル（内蔵ターミナル）

**Purpose**: Validate specification completeness and quality before proceeding to planning
**Created**: 2026-12-01
**Feature**: [spec.md](../spec.md)

## Content Quality

- [x] No implementation details (languages, frameworks, APIs)
- [x] Focused on user value and business needs
- [x] Written for non-technical stakeholders
- [x] All mandatory sections completed

## Requirement Completeness

- [x] No [NEEDS CLARIFICATION] markers remain
- [x] Requirements are testable and unambiguous
- [x] Success criteria are measurable
- [x] Success criteria are technology-agnostic (no implementation details)
- [x] All acceptance scenarios are defined
- [x] Edge cases are identified
- [x] Scope is clearly bounded
- [x] Dependencies and assumptions identified

## Feature Readiness

- [x] All functional requirements have clear acceptance criteria
- [x] User scenarios cover primary flows
- [x] Feature meets measurable outcomes defined in Success Criteria
- [x] No implementation details leak into specification

## Notes

- 憲章 原則 VI により、仕様は設計書の ID（FR／NFR／BRL／AC／ADR／M）と、測定の手順（測定ツールのコマンド名・測定モードの名前）を引用する。これはこのプロジェクトの既存の仕様（specs/011・012）と同じ書き方で、実装の方式（crate・API の選択）は plan に置く。外部ライブラリ名 `vte` は ADR-008 で決定済みの事項として、依存の上限（SC-013・FR-042）の文脈でだけ挙げている。
- 境界：シェル・フォントの設定は単位 #13、終了時の確認（SCR-006）は単位 #14（A-002・A-003・A-006）。
- 検証 1 回目で全項目合格。
