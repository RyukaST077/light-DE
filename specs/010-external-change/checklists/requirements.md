# Specification Quality Checklist: 外部変更の検知・反映

**Purpose**: Validate specification completeness and quality before proceeding to planning
**Created**: 2026-11-30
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

- 設計書の ID（FR／BRL／SCR／C-・E-・I-・W-／仮置き I-・M-）の引用は憲章 原則 VI の追跡のため残している。OS の API 名・言語・crate は書いていない（「150 ms」「32 DIP」等は設計書が利用者に見える値として決めているもの）。
- FR-021 の一時ファイルは利用者に見える現象（ツリーに出ない）として書き、仕組みは assumptions A-002 と plan に回した。
- 範囲の境界：単位 #8・#9（前提）、#11（退避）、#13（設定）を Assumptions に明記。高リスク（データ損失）の判断は PO 承認済みの設計書（ASM-018・ASM-020・ASM-021、BRL-005、M-22・M-26・M-27）に従うだけで新たに決めていない。より保護的な判断（A-006：再読み込み中の編集は競合にする）だけを足した。
- Validation: 1 回目で全項目合格。
