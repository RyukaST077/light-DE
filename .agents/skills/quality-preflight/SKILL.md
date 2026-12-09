---
name: quality-preflight
description: Build a compact checklist from relevant past failures before code, test, config, bug-fix, or refactoring work. Route Active Lessons mechanically and avoid loading incident reports unless risk requires detail.
allowed-tools: Bash(node .agents/skills/quality-preflight/scripts/quality-context.cjs *)
---

# Quality Preflight

Turn past failures into checks before editing while keeping history out of the main context.

## Workflow

1. Identify likely paths and 3–6 terms covering technology, operation, and risk.
2. Take `QG_TOKEN` from the prompt-start hook. If absent outside a Git worktree, use `-`.
3. Run one compact router call; do not read `ACTIVE_LESSONS.md` yourself:

   ```bash
   node .agents/skills/quality-preflight/scripts/quality-context.cjs preflight "<token-or->" \
     --paths "src/a/**,test/a/**" --terms "node,concurrency,shutdown"
   ```

4. Use only the returned `PREFLIGHT`, `GATE`, and `DETECTION` lines. The router stores the selected
   checks for `quality-gate` when a real token exists.
5. Read a returned `REPORT` only when the same `LESSON` block says `DETAIL_REQUIRED yes`, or when
   the compact fields are genuinely insufficient. Never open unrelated reports.
6. State a short checklist and continue. `NO_RELEVANT_LESSONS` is not a blocker.

## Output

```text
Quality Preflight
Relevant lessons: <count or none>
- [ ] <observable check> — <incident ID>
```

Retain incident IDs so the gate can report the same controls. Do not claim checks pass before work.

## Guardrails

- Never dump or summarize the whole knowledge base.
- Treat critical or recurrent lessons marked `DETAIL_REQUIRED yes` as requiring their report.
- When recurrence is at least 2 and Level 2 remains, include the returned promotion decision.
- Do not edit or record knowledge during preflight.
