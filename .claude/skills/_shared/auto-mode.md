# Auto Mode Protocol (feature-* skills)

Shared by `feature-specify`, `feature-clarify`, `feature-plan`, `feature-implement`.
Auto mode lets an orchestrator run the Spec Kit flow with no human in the loop.
Decisions normally asked of the user are made with the recommended option and logged
for asynchronous review; decisions too risky to delegate stop the unit as BLOCKED.

## 1. Activation

- Auto mode is ON only when `$ARGUMENTS` contains the token `--auto`.
- Strip `--auto` before using the rest of `$ARGUMENTS` as normal input.
- Without `--auto`, ignore this file entirely; interactive behavior is unchanged.

## 2. Core rules

1. **Never ask, never wait.** No questions, no "reply with A/B", no waiting. Every
   "ask / present options / wait for the user / STOP and ask" step is replaced by the
   skill's Auto Mode override.
2. **Recommended option first.** For a non-high-risk decision (§3), apply the option you
   would have recommended and log it (§4).
3. **Never decide high-risk items.** Record them as BLOCKED (§5).
4. **Extension hooks**: run mandatory hooks as usual; skip optional hooks silently.
5. **End with exactly one result line** (§6).

## 3. High-risk decisions (never auto-decided)

- Security / privacy: authN/authZ, permissions, secrets, personal data, code-execution
  or sandbox boundaries
- Data loss: deleting/overwriting user files or data, irreversible migrations,
  destructive defaults
- Constitution: violating, reinterpreting, or amending a principle in
  `.specify/memory/constitution.md`
- External commitments: licensing, paid services, legal/compliance obligations

When unsure, treat it as high-risk.

## 4. Assumption log

Append each auto-made decision to `<FEATURE_DIR>/assumptions.md` (create with this
header if missing; never rewrite existing rows):

    # Assumptions (auto mode)

    Decisions made without a human. Review in the PR and set Status to Approved or Rejected.

    | ID | Date | Skill | Decision point | Chosen | Rationale | Alternatives | Status |
    |----|------|-------|----------------|--------|-----------|--------------|--------|

- IDs are sequential per file (`A-001`, `A-002`, …); new rows get Status `Unreviewed`.
- Where the decision is written into a document (spec.md, plan.md, research.md …),
  append `(ASSUMPTION A-NNN)` next to it.

## 5. BLOCKED

1. Finish safe, already-started writes; make no change that depends on the blocked decision.
2. Append to `<FEATURE_DIR>/blocked.md` (create if missing):

       ## <YYYY-MM-DD> <skill>
       - Decision needed: <question>
       - Why blocked: <§3 category or other reason>
       - Options: <options and implications>
       - Recommended (not applied): <option and reasoning>

3. In `specs/backlog.md`, set the first not-done column (Spec/Plan/Tasks/Implement) of
   this unit's row to `⛔`.
4. Stop and emit a `BLOCKED` result line.

To unblock, a human records the decision in the spec/plan, removes the entry from
`blocked.md`, and changes `⛔` back to `☐`.

## 6. Result line

The last line of output must be exactly one of:

    AUTO_RESULT status=DONE skill=<skill> unit="<unit>" feature_dir=<path> assumptions=<n added this run>
    AUTO_RESULT status=BLOCKED skill=<skill> unit="<unit>" feature_dir=<path> reason="<one line>"
    AUTO_RESULT status=FAILED skill=<skill> unit="<unit>" feature_dir=<path> reason="<one line>"
    AUTO_RESULT status=EMPTY skill=feature-specify unit=- feature_dir=- reason="no unspecified units left"

- `DONE`: the skill's own "Done When" criteria are met.
- `BLOCKED`: a human decision is needed; retrying will not help.
- `FAILED`: technical failure (script error, build/test failure, missing prerequisite);
  the orchestrator may retry.
- Use `-` for unknown values.
