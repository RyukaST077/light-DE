---
name: record-trouble
description: When the user explicitly asks to save a resolved error or failure as project knowledge, launch the recording subagent/fork so the main session does not draft the report inline.
allowed-tools: Bash(node .codex/hooks/knowledge-fork-launch.cjs *)
---

# Record Trouble

Move expensive knowledge writing out of the working session.

## Action

- **In Antigravity** (recommended): call `invoke_subagent` with `TypeName: "self"` and `Role: "Knowledge Recorder"` so recording runs in an isolated subagent context instead of bloating the main conversation.
  - Start the subagent `Prompt` with `[非対話モード / knowledge 記録専用フォーク]` and tell it to read and execute `.agents/skills/save-knowledge/SKILL.md` in non-interactive mode.
  - Because a fresh subagent does not automatically inherit your chat messages, include a concise factual brief in `Prompt`: the symptom/error message, environment/context, failed attempts (if any), confirmed root cause, final fix & verification command/files, and any user target note. Do **not** draft the full Markdown report or touch `knowledge/` in the main session.
- **In CLI fork environments** (Codex / Claude CLI): run one command:

  ```bash
  node .codex/hooks/knowledge-fork-launch.cjs "<optional target trouble>"
  ```

Omit the target note for the latest unrecorded trouble. Use one short sentence only when several
troubles make the target ambiguous. Do not gather full diffs, read existing knowledge reports, or
draft the report inline in the main session.

## Result

- `FORKED <log>`: say that background recording started, name the log, and continue the main task.
- `NOT_FORKED <reason>`: report the reason verbatim. Never fall back to inline recording.

The fork updates one incident, `knowledge/INDEX.md`, and `knowledge/ACTIVE_LESSONS.md`. It never
commits or pushes. Recording remains user-triggered; a command failure alone only warrants a
consult hint and, after useful resolution, one offer to record.
