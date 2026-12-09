---
name: save-knowledge
description: Write a structured trouble report and Active Lesson only inside a recording fork. In the main session, delegate explicit recording requests to `record-trouble` instead.
allowed-tools: Bash(node .agents/skills/save-knowledge/scripts/new-knowledge.cjs *), Bash(node .agents/skills/save-knowledge/scripts/append-index.cjs *), Bash(node .agents/skills/save-knowledge/scripts/update-active-lessons.cjs *)
---

# STOP — are you in the main session?

**Check first: does your prompt include `[非対話モード / knowledge 記録専用フォーク]`, OR is `CLAUDE_KNOWLEDGE_FORK` set to `1`?**

- **Neither holds** → you are in the user's main working session. **Do not run this flow here.** It costs
  10–20k tokens and stays in context for the rest of the session. Instead follow the **`record-trouble`** skill
  (`.agents/skills/record-trouble/SKILL.md`): in Antigravity, delegate via `invoke_subagent` (`TypeName: "self"`,
  `Role: "Knowledge Recorder"`) with `[非対話モード / knowledge 記録専用フォーク]` in its prompt; in CLI fork environments, run
  `node .codex/hooks/knowledge-fork-launch.cjs "<what to record>"`. Never fall back to recording inline.

- **Either holds** → you ARE the recording subagent/fork. Do not launch another one. Follow this document
  in **non-interactive mode** (see below) and write the report.

---

# Purpose

Accumulate **troubles and how they were resolved** as reusable, structured knowledge under the
project's `knowledge/` folder, one file per trouble.

Goals:

- Make "I've seen this error before" instantly retrievable later via **grep / index / tags**
- Preserve the troubleshooting trail, including failed attempts
- **Auto-fill most fields** from conversation context to minimize human input

This skill does **not** handle:

- Generic how-to / design notes (non-troubles) → write those as normal docs
- Storing secrets (tokens, passwords, production connection info) → mask them in Phase 3

---

## Triggers

This flow runs in exactly one situation: **inside a forked recording session**, branched by the
**`record-trouble`** skill (`knowledge-fork-launch.cjs`) after the user asked to record a trouble.

Nothing is recorded automatically — a report is only ever written on an explicit request, so a
trouble is never written up while it is still unresolved. User phrasings like "save this trouble
to knowledge" / "record this error" / "write a trouble report" are handled by `record-trouble` in
the main session, and the fork lands here.

---

## Output

```
<project-root>/knowledge/
  ├── ACTIVE_LESSONS.md              ← compact index used before and after implementation
  ├── INDEX.md                       ← index of all knowledge (auto-updated)
  └── YYYY-MM-DD-<slug>.md           ← one file per trouble
```

Each file follows the structure of `templates/knowledge-report.md` (YAML frontmatter + fixed sections).
The frontmatter carries tags/category/date, duplicated with the body, so it can be retrieved via
both grep and metadata search. It also carries the compact lesson fields consumed by
`update-active-lessons.cjs`; keep those values single-line and YAML-safe.

**Language**: Write the report **body in Japanese** (section content and the Japanese headings in the
template). Keep these in English: error messages / logs / commands / code (verbatim), the search tags
`tech` / `error_type` / `library`, and the `cause_category` value. The filename slug stays English kebab-case.

---

## Flow

```
Phase 0: Identify target trouble  → decide "what to record" from this session's conversation history
Phase 1: Auto-collect context     → gather material from conversation, git, related files
Phase 2: Fill template fields     → auto-fill, then ask only for missing/uncertain fields
Phase 3: Draft & approve          → show full report, confirm secret masking → approve
Phase 4: Save                     → write the file into knowledge/
Phase 5: Update indexes & report  → update INDEX.md and ACTIVE_LESSONS.md, show the result
```

Do **not** write anything to disk (the report, INDEX, or ACTIVE_LESSONS) before approval in Phase 3.
(Exception: **non-interactive mode**, below — there is nobody to approve.)

---

## Non-interactive mode (forked session)

Recording a trouble inside the main working session eats context that the main task still
needs. So the `record-trouble` skill runs this flow in an isolated **subagent** (`invoke_subagent`
in Antigravity) or **forked CLI session** (`.codex/hooks/knowledge-fork-launch.cjs`). The main
session spends **minimal** context.

When the launcher was given a target (`記録対象の指定（ユーザの依頼）:` appears in your prompt),
record **that** trouble rather than picking one yourself.

**You are in non-interactive mode when either holds:**

- the environment variable `CLAUDE_KNOWLEDGE_FORK` is `1` (check with `printenv CLAUDE_KNOWLEDGE_FORK`), or
- the prompt that invoked you says `[非対話モード / knowledge 記録専用フォーク]`

In that mode there is **no user present**. Adjust the flow:

| Phase | Interactive                       | Non-interactive                                                                              |
| ----- | --------------------------------- | -------------------------------------------------------------------------------------------- |
| 0     | Confirm the target with the user  | Pick the **most recent unrecorded trouble** yourself. If there is none, print `NO_TROUBLE` and exit without writing. |
| 2     | Batch-ask for missing fields      | **Ask nothing.** Unfillable → `Unknown (needs confirmation)`. Never guess as fact.            |
| 3     | Show full draft, wait for OK      | **No approval, no full-draft dump.** Still do the secret masking — mechanically, every time.  |
| 4     | Write after approval              | Write directly.                                                                               |
| 5     | Offer a commit                    | **Never commit.** Just print the path.                                                        |

Hard constraints in non-interactive mode:

- Touch **nothing outside `knowledge/`**. No source edits, no `git commit`, no `git push`,
  no restarting services, no destructive commands.
- Do not re-run the failing command to "reproduce" it. Work from the inherited conversation.
- If a near-duplicate report already exists (see Edge cases), still create the new file, and
  link the existing one in the related-knowledge section instead of asking which to merge.
- Keep it to **one** report per fork.

Both knowledge hooks bail out when `CLAUDE_KNOWLEDGE_FORK=1`, so a fork never spawns another
fork. Do not unset that variable.

---

## Phase 0: Identify the target trouble

This skill takes **no arguments**. The target is always derived from **this session's
conversation history** (a forked session inherits that history, so this works there too).

In non-interactive mode, skip the confirmation below: pick the most recent unrecorded trouble and
go straight to Phase 1 — or print `NO_TROUBLE` and stop if the conversation holds none.

1. Review the conversation history of the current session, phrase "which trouble to record" in one
   sentence, and confirm with the user:

   ```
   I'll turn the following trouble into knowledge. OK?
     → "<summary of the recently solved/discussed trouble>"
   If you meant a different trouble, tell me what it is.
   ```

2. If several troubles are candidates, list them and let the user pick one.
3. If no trouble is found in the conversation at all, ask: "Tell me the trouble you'd like to record."

> The trouble need not be resolved — it's still worth recording as `status: unresolved` / `workaround`.

---

## Phase 1: Auto-collect context

Gather the material to fill the report **before asking the user**.
See `reference/field-guide.md` for how to fill each field (sources, category list, tagging policy).

Collection actions (scoped to the target trouble):

- **Conversation history**: error messages, attempted steps, the fix that worked, commands run
- **Project info**:
  - `git rev-parse --show-toplevel` / `basename` (Project name)
  - `package.json` / `requirements.txt` / `pyproject.toml` / `go.mod` / `Dockerfile`, etc. (Tech Stack)
- **Changes**:
  - `git diff --name-only` / `git diff` (Changed Files / Before-After)
  - `git log --oneline -5` (related commits)
- **Related files**: `Read` file paths surfaced in stack traces or error messages
- **Related knowledge**: search `knowledge/` for the same wrong assumption or prevention lesson.
  Use the `LESSON_KEY` values printed by `consult-knowledge` as the candidate inventory. A recurrence
  uses the same stable `lesson_key`, increments `recurrence_count`, and links the previous incident;
  a merely similar symptom with a different root cause is a new lesson. Before minting any new key,
  explicitly state why none of the matching existing keys represents the same wrong assumption.

> Read-only. Change nothing in Phase 1.

---

## Phase 2: Fill template fields

Fill every `{{...}}` placeholder in `templates/knowledge-report.md`.

How:

1. **Confirm auto-fillable fields first** using material from Phase 1.
2. Ask the user **once, in a single batch**, only for fields that can't be filled or that you're
   unsure about (don't drip-feed questions).
   - Especially confirm: **Confirmed Cause** / **Final Fix** / **Verification results** / **Prevention**.
   - Use `ask_question` (or `AskUserQuestion`) or a concise bullet list.
3. For anything still unknown, put `N/A` or `Unknown (needs confirmation)` (**no blanks, no guessing
   stated as fact**).
4. Assign tags (Tech / Error Type / Library / Keywords) and `cause_category`.
   - Pick `cause_category` from the list in field-guide.
   - `status` is one of `resolved` / `workaround` / `unresolved`.
5. Derive the filename slug (English kebab-case) from the Title.
6. Assign an incident ID `INC-YYYYMMDD-NNN`, using the next unused sequence for that date. The index
   updater rejects a duplicate across `knowledge/*.md`; if it does, allocate a new ID and retry.
7. Fill the learning metadata:
   - `lesson_key`: stable lowercase kebab-case key for the underlying wrong assumption. Reuse it
     for a recurrence even if the symptom or technology wording changed.
   - `lesson_status`: normally `active`. Archive only when a dedicated Level 3/4 control covers the
     incident's regression, runs in the project's standard verification path (or a blocking hook),
     and its passing evidence is recorded. A numeric level by itself is not archive evidence.
   - `distribution`: normally `project`. Use `source-only` when the current repository is the
     distributable installer/template source and this incident is about that source itself, so it
     must not be copied into downstream projects. Inspect `package.json` and the installer layout;
     do not mark ordinary downstream project incidents as source-only.
   - `recurrence_count`: `1` for a new lesson; previous count + 1 for a confirmed recurrence.
   - `prevention_level`: `2` by default because the lesson enters the active checklist; use `3`
     when a test/linter/rule enforces it and `4` when a hook/permission blocks it.
   - `applies_when`, `lesson`, `preflight_check`, `gate_check`, `detection`: concise single-line
     values that turn the incident into actions. Do not put Markdown code fences in these fields.
   - `promotion_condition`, `promotion_candidate`: record when and how Level 2 should become a
     rule/test/linter or blocking hook. Use `N/A` only when no credible stronger control exists.
8. Write all filled-in content in **Japanese** (keep error messages/commands/code verbatim, and
   tag values / `cause_category` in English — see field-guide).

---

## Phase 3: Draft & approve

1. Show the **full filled report** on screen (Markdown).
2. Also show the proposed save path: `knowledge/YYYY-MM-DD-<slug>.md`.
3. **Secret check** (important): before showing, scan Error Message / commands / Before-After for
   tokens, passwords, API keys, production hostnames, or PII, and mask them (e.g. `***`).
   Tell the user what was masked.
4. Ask for approval:

   | User response   | Next action                        |
   | --------------- | ---------------------------------- |
   | "OK", "save it" | Go to Phase 4                      |
   | "change this"   | Apply the edit and re-show Phase 3 |
   | "cancel"        | Exit without writing anything      |

---

## Phase 4: Save

1. Generate the save path deterministically (handles `knowledge/` creation, date prefix, collisions):

   ```
   node .agents/skills/save-knowledge/scripts/new-knowledge.cjs "<slug>"
   ```

   - One command for all platforms (Linux / macOS / Windows). Works from either the Bash or the
     PowerShell tool — Node resolves paths and encoding identically on both.
   - It prints `knowledge/YYYY-MM-DD-<slug>.md` to stdout. Use that as the save path.
   - Optional second argument overrides the project root (defaults to the current directory).
   - If Node is unavailable, create `knowledge/` manually and build the filename as
     `YYYY-MM-DD-<slug>.md` using today's date, appending `-2`, `-3`, … if that name already exists.

2. `Write` the final content (all `{{...}}` replaced with real values) to that path.
   - Verify the YAML frontmatter is intact (two `---` lines, valid array syntax).

---

## Phase 5: Update indexes & report

1. Validate and update the active lesson from the saved report first:

   ```
   node .agents/skills/save-knowledge/scripts/update-active-lessons.cjs "knowledge/YYYY-MM-DD-<slug>.md"
   ```

   - This validates required metadata, including cross-report `incident_id` uniqueness. Resolve any
     validation error before adding the report to the general index.
   - `OK` adds a new lesson. `UPDATE` replaces the entry for the same `lesson_key` after a
     recurrence or stronger prevention. `REMOVE` archives it. `SKIP` means no change. `STALE`
     rejects an older report that would reduce recurrence, or reduce prevention at the same
     recurrence. A greater recurrence may reactivate an archived lesson at a lower actual level
     because the previous automated control demonstrably failed.
   - The script reads only the saved report's frontmatter and performs a locked atomic update.
     Do not edit `ACTIVE_LESSONS.md` by hand during the recording flow.

2. Update `knowledge/INDEX.md` by **script**, not by `Edit`:

   ```
   node .agents/skills/save-knowledge/scripts/append-index.cjs "- [YYYY-MM-DD] [<Title>](./YYYY-MM-DD-<slug>.md) — \`<cause_category>\` / tags: tech, error_type …"
   ```

   - Inserts the line at the **top of `## Entries`** (newest first), creates INDEX.md if absent.
   - Takes a lock and swaps the file atomically, so a forked recording session and the main
     session can never clobber each other's entries. **Always use this** instead of editing
     INDEX.md by hand.
   - Idempotent: prints `SKIP` if that report is already linked. `OK` means it was inserted.
   - Optional second argument overrides the project root (defaults to the current directory).

3. If `recurrence_count >= 2` and the prevention level is still `2`, call out that attention is
   no longer sufficient. Recommend a concrete Level 3 rule/test/linter. For critical operations
   that must be blocked, recommend Level 4 hook/permission enforcement. In the non-interactive
   fork, record the recommendation only; never implement it there.

   The recommendation is not ephemeral: keep it in both the incident frontmatter/body and the
   generated Active Lesson. The next matching `quality-preflight` must surface it, and
   `quality-gate` must report whether it remains pending or was implemented.

4. Completion message:

   ```
   ✅ Knowledge saved.

   📄 knowledge/YYYY-MM-DD-<slug>.md
   🧭 incident: <incident_id> / recurrence: <count> / prevention level: <1-4>
   🏷  category: <cause_category> / status: <status>
   🔎 tags: <key tags>
   📚 Updated INDEX.md and ACTIVE_LESSONS.md.

   Search: grep -ri "<keyword>" knowledge/
   ```

5. Offer the commit only if the user wants it (never auto-commit):

   ```
   git add knowledge/ && git commit -m "docs(knowledge): add <Title>"
   ```

   In non-interactive mode, skip this entirely — print the completion message and exit. The
   user reviews the new file with `git diff` / `git status` on their own schedule.

---

## Edge cases

- **Can't identify the trouble** → always confirm in Phase 0. Don't fabricate one.
- **Cause unconfirmed** → save with `Confirmed Cause: Unconfirmed` / `status: unresolved`. Can be
  appended later.
- **Secrets present** → must mask in Phase 3. Never store raw tokens/passwords.
- **A near-duplicate already exists** → compare the wrong assumption, not only the symptom. In
  interactive mode ask whether to update or create a recurrence incident. In non-interactive mode
  create a new report, reuse the lesson key only for the same underlying lesson, and link the prior
  incident.
- **knowledge/ is gitignored** → check `git check-ignore knowledge/`; if the user wants to commit,
  advise revising the ignore rule.
- **Huge error message** → trim to key lines + head/tail of the stack trace (full text can go in a
  collapsed code block).
- **Archiving a lesson** → only after a Level 3/4 control covers the original regression and runs in
  the default test/lint/build path or a blocking hook. Record the control path, regression case, and
  passing command under `## 再発・昇格`; then update the latest linked incident to
  `lesson_status: archived` and the actual `prevention_level`, and run
  `update-active-lessons.cjs`. This preserves the audit trail while replacing the compact entry with
  an invisible tombstone, so an older active report cannot resurrect it. Level 3 alone, age, or a
  one-off manual check is not enough.

---

## Mindset

- **Collect before asking**: auto-fill what you can from conversation/git/files; ask humans only the gaps.
- **Keep the trail of failures**: writing wrong hypotheses / attempts into Suspected Cause / Attempts
  is what creates value later.
- **No blanks**: unknown → `N/A` or `Unknown (needs confirmation)`. But **never state a guess as fact**.
- **Don't write before approval**: no `Write` / index update until Phase 3 passes — except in
  non-interactive mode, where nobody can approve and the constraints above apply instead.
- **Don't leak secrets**: always mask tokens/keys/production connection info before saving.
- **Searchability first**: choose Title/Summary/tags by "what would future-me search for?".
- **Record in Japanese**: fill the report body in Japanese; keep verbatim logs/commands/code and
  English tag values untouched.
