---
name: record-trouble
model: haiku
effort: low
description: When the user explicitly asks to save a resolved error or failure as project knowledge, launch the recording fork so the main session does not draft the report inline.
allowed-tools: Bash(node ${CLAUDE_PROJECT_DIR}/.claude/hooks/knowledge-fork-launch.cjs *)
---

# Record Trouble

Move expensive knowledge writing out of the working session.

## Action

Run exactly one command:

```bash
node ${CLAUDE_PROJECT_DIR}/.claude/hooks/knowledge-fork-launch.cjs "<optional target trouble>"
```

Omit the argument for the latest unrecorded trouble. Use one short sentence only when several
troubles make the target ambiguous. The fork inherits the conversation: do not gather diffs, read
reports, summarize the failure, or draft anything here.

## Result

- `FORKED <log>`: say that background recording started, name the log, and continue the main task.
- `NOT_FORKED <reason>`: report the reason verbatim. Never fall back to inline recording.

The fork updates one incident, `knowledge/INDEX.md`, and `knowledge/ACTIVE_LESSONS.md`. It never
commits or pushes. Recording remains user-triggered; a command failure alone only warrants a
consult hint and, after useful resolution, one offer to record.
