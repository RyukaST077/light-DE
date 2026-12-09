---
name: quality-gate
description: Before completion, verify the current diff against cached prevention checks with targeted hunks and compact test output. Fork large or high-risk reviews and report READY or NOT READY with evidence.
---

# Quality Gate

Verify the work that changed without reloading history or dumping a large diff into main context.

## Workflow

1. Use the exact `QG_TOKEN` injected at prompt start. If none exists, enforcement is unavailable.
2. With a token, load the compact cached gate context:

   ```bash
   node .agents/skills/quality-preflight/scripts/quality-context.cjs gate "<token>"
   ```

   This reuses preflight when the Active Lesson hash and planned paths still cover the actual diff;
   otherwise it routes only the new paths. Do not read `ACTIVE_LESSONS.md` yourself.
3. If `RECOMMEND_FORK yes`, delegate the expensive review to a separate agent context and use its compact verdict:
   - **In Antigravity**: call `invoke_subagent` (`TypeName: "self"`, `Role: "Quality Gate Reviewer"`) instructing it to read `.agents/skills/quality-gate/SKILL.md`, run `gate "<token>"` (skipping fork recursion), inspect only relevant hunks, run `compact-check.cjs`, mark with `quality-gate-state.cjs mark "<token>"` only if ready, and return a concise `READY` / `READY WITH UNCHECKED ITEMS` / `NOT READY` summary. After it returns `READY`, verify the exact fingerprint in the main session via:

     ```bash
     node .agents/skills/quality-gate/scripts/quality-gate-state.cjs verify "<token>"
     ```

   - **In CLI fork environments**: run `node .agents/skills/quality-gate/scripts/quality-gate-fork.cjs "<token>"` (with a 600s timeout). Do not repeat the review inline.

   A READY subagent/fork verdict is accepted only when `verify` confirms that the exact current fingerprint was marked.
4. Otherwise inspect `git status --short`/name-status first. Read only hunks in changed files relevant
   to returned `GATE`/`DETECTION` checks. Never request the full diff by default.
5. Read a `REPORT` only when its `LESSON` block says `DETAIL_REQUIRED yes`, or for an ambiguous failed check.
6. Run supported checks with bounded output:

   ```bash
   node .agents/skills/quality-gate/scripts/compact-check.cjs "<token>" '["npm","test"]'
   ```

   PASS returns one line; FAIL returns only a bounded diagnostic tail.
7. Decide `READY`, `NOT READY`, or `READY WITH UNCHECKED ITEMS`. Mark only a ready state:

   ```bash
   node .agents/skills/quality-gate/scripts/quality-gate-state.cjs mark "<token>"
   ```

Any later edit invalidates the mark and requires the gate again.

## Output

```text
Quality Gate
Lessons: <IDs or none>
- <check>: PASS | FAIL | NOT CHECKED — <concise evidence>
Verification: <compact command results>
Overall: READY | NOT READY | READY WITH UNCHECKED ITEMS
```

## Guardrails

- Passing unrelated tests is not evidence for a lesson.
- Preserve unrelated user changes; never weaken controls to pass.
- Never run `mark` for a `NOT READY` state, and never hide failed or skipped checks.
- Report every returned `PROMOTION`; a pending promotion fails only when this task promised it.
- After any in-scope repair, rerun the compact gate context and affected verification before marking.
- Do not record a gate failure automatically; offer `record-trouble` only after useful resolution.
