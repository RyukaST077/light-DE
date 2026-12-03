---
name: "feature-plan"
description: "Execute the implementation planning workflow using the plan template to generate design artifacts."
argument-hint: "Optional guidance for the planning phase"
compatibility: "Requires spec-kit project structure with .specify/ directory; a cross-platform Node script is bundled"
allowed-tools: Bash(node ${CLAUDE_SKILL_DIR}/scripts/setup-plan.cjs *)
metadata:
  author: "github-spec-kit"
  source: "templates/commands/plan.md"
user-invocable: true
disable-model-invocation: false
model: opus
effort: high
---


## User Input

```text
$ARGUMENTS
```

You **MUST** consider the user input before proceeding (if not empty).

## Auto Mode (`--auto`)

If `$ARGUMENTS` contains `--auto`, read `../_shared/auto-mode.md` (relative to this SKILL.md) and follow it. It overrides the interactive steps below:

- **Constitution Check (before and after design)**: never justify a violation yourself (no Complexity Tracking entries in auto mode). If a gate fails, BLOCKED with reason `constitution: <principle>`.
- **NEEDS CLARIFICATION that research cannot settle** (needs a product decision, not a fact): use the recommended option and log it; BLOCKED if high-risk.
- **New third-party dependency** (library, crate, package, external tool): log each one as an assumption, listing the alternatives considered (including "no dependency").
- **Completion Report**: brief, ending with the result line.

## Initial Input from `docs/` (this unit's design)

Planning runs for **one feature unit** (resolved by the setup-plan script → `FEATURE_SPEC`). Pull in
the project's design documents that back **this unit**:

- After loading `FEATURE_SPEC`, look for the "Source Documents" note recorded by
  `/feature-specify` (the `docs/` files/sections this unit was derived from) and read those
  specific documents.
- If the feature has a row in `specs/backlog.md`, use its `Source docs` column to locate the
  relevant `docs/` files.
- Treat these documents as authoritative design / architecture / spec context for **this unit**:
  use them to fill Technical Context, inform research (Phase 0), and constrain design &
  contracts (Phase 1). When `docs/` content conflicts with inferred defaults, prefer the
  documented decisions.
- This supplements — it does not replace — `FEATURE_SPEC` and the constitution.
- If no source docs are recorded and `docs/` is absent/empty, plan from the feature spec as before.

After planning completes, if `specs/backlog.md` exists, mark this unit's **Plan** column done.

## Pre-Execution Checks

**Check for extension hooks (before planning)**:
- Check if `.specify/extensions.yml` exists in the project root.
- If it exists, read it and look for entries under the `hooks.before_plan` key
- If the YAML cannot be parsed or is invalid, skip hook checking silently and continue normally
- Filter out hooks where `enabled` is explicitly `false`. Treat hooks without an `enabled` field as enabled by default.
- For each remaining hook, do **not** attempt to interpret or evaluate hook `condition` expressions:
  - If the hook has no `condition` field, or it is null/empty, treat the hook as executable
  - If the hook defines a non-empty `condition`, skip the hook and leave condition evaluation to the HookExecutor implementation
- When constructing slash commands from hook command names, replace dots (`.`) with hyphens (`-`). For example, `speckit.git.commit` → `/speckit-git-commit`.
- For each executable hook, output the following based on its `optional` flag:
  - **Optional hook** (`optional: true`):
    ```
    ## Extension Hooks

    **Optional Pre-Hook**: {extension}
    Command: `/{command}`
    Description: {description}

    Prompt: {prompt}
    To execute: `/{command}`
    ```
  - **Mandatory hook** (`optional: false`):
    ```
    ## Extension Hooks

    **Automatic Pre-Hook**: {extension}
    Executing: `/{command}`
    EXECUTE_COMMAND: {command}

    Wait for the result of the hook command before proceeding to the Outline.
    ```
    After emitting the block above you MUST actually invoke the hook and wait for it to finish before continuing. Run it the same way you would run the command yourself in this agent/session (the invocation may differ from the literal `{command}` id shown above, e.g. a skills-mode agent runs it as `/skill:speckit-...` or `$speckit-...`). Emitting the block alone does not run the hook.
- If no hooks are registered or `.specify/extensions.yml` does not exist, skip silently

## Outline

1. **Setup**: Run the setup-plan script from repo root and parse JSON for FEATURE_SPEC, IMPL_PLAN, SPECS_DIR, BRANCH.

   Prefer the project's own script when the project ships one, picking the variant that matches
   your shell; otherwise fall back to the script bundled with this skill, which runs on every
   platform. (The bundled script requires the shared module at `.claude/skills/_shared/speckit-common.cjs`
   — when installing this skill into another project, copy `_shared/` along with it.)
   - Project (bash): `.specify/scripts/bash/setup-plan.sh --json`
   - Project (PowerShell): `.specify/scripts/powershell/setup-plan.ps1 -Json`
   - **Bundled fallback (any OS)**: `node ${CLAUDE_SKILL_DIR}/scripts/setup-plan.cjs --json`

   (All variants resolve per-project state — `.specify/feature.json`, templates — via the project's `.specify/` directory.) For single quotes in args like "I'm Groot", use escape syntax: e.g 'I'\''m Groot' (or double-quote if possible: "I'm Groot").

2. **Load context**: Read FEATURE_SPEC, `.specify/memory/constitution.md`, and the `docs/` design documents backing this unit (see "Initial Input from `docs/`" above). Load the IMPL_PLAN template (the setup script copies it into IMPL_PLAN). If IMPL_PLAN is empty or missing (template could not be resolved), seed it from the plan template bundled with this skill at `reference/plan-template.md` (relative to this SKILL.md).

3. **Execute plan workflow**: Follow the structure in IMPL_PLAN template to:
   - Fill Technical Context (mark unknowns as "NEEDS CLARIFICATION")
   - Fill Constitution Check section from constitution
   - Evaluate gates (ERROR if violations unjustified)
     > **Auto mode (`--auto`)**: do not ask — see "Auto Mode" above.
   - Phase 0: Generate research.md (resolve all NEEDS CLARIFICATION)
   - Phase 1: Generate data-model.md, contracts/, quickstart.md
   - Phase 1: Update agent context by invoking `/feature-agent-context-update` (see Phase 1, step 4)
   - Re-evaluate Constitution Check post-design

## Mandatory Post-Execution Hooks

**You MUST complete this section before reporting completion to the user.**

Check if `.specify/extensions.yml` exists in the project root.
- If it does not exist, or no hooks are registered under `hooks.after_plan`, skip to the Completion Report.
- If it exists, read it and look for entries under the `hooks.after_plan` key.
- If the YAML cannot be parsed or is invalid, skip hook checking silently and continue to the Completion Report.
- Filter out hooks where `enabled` is explicitly `false`. Treat hooks without an `enabled` field as enabled by default.
- For each remaining hook, do **not** attempt to interpret or evaluate hook `condition` expressions:
  - If the hook has no `condition` field, or it is null/empty, treat the hook as executable
  - If the hook defines a non-empty `condition`, skip the hook and leave condition evaluation to the HookExecutor implementation
- When constructing slash commands from hook command names, replace dots (`.`) with hyphens (`-`). For example, `speckit.git.commit` → `/speckit-git-commit`.
- For each executable hook, output the following based on its `optional` flag:
  - **Mandatory hook** (`optional: false`) — **You MUST emit `EXECUTE_COMMAND:` for each mandatory hook**:
    ```
    ## Extension Hooks

    **Automatic Hook**: {extension}
    Executing: `/{command}`
    EXECUTE_COMMAND: {command}
    ```
    After emitting the block above you MUST actually invoke the hook and wait for it to finish before continuing. Run it the same way you would run the command yourself in this agent/session (the invocation may differ from the literal `{command}` id shown above, e.g. a skills-mode agent runs it as `/skill:speckit-...` or `$speckit-...`). Emitting the block alone does not run the hook.
  - **Optional hook** (`optional: true`):
    ```
    ## Extension Hooks

    **Optional Hook**: {extension}
    Command: `/{command}`
    Description: {description}

    Prompt: {prompt}
    To execute: `/{command}`
    ```

## Completion Report

Command ends after Phase 1 (Design & Contracts) and the post-design Constitution Check. tasks.md is Phase 2 output and is generated by `/feature-tasks` — do NOT create it here. Report branch, IMPL_PLAN path, and generated artifacts.

## Phases

### Phase 0: Outline & Research

1. **Extract unknowns from Technical Context** above:
   - For each NEEDS CLARIFICATION → research task
   - For each dependency → best practices task
   - For each integration → patterns task

2. **Generate and dispatch research agents**:

   Spawn each research task via the Agent tool with `subagent_type: "general-purpose"` and
   `model: "sonnet"` (never `fork`, which ignores `model`). Research is information gathering;
   the decisions recorded in research.md stay with this Opus session. Independent tasks MAY be
   dispatched in parallel in one message. Each prompt must be self-contained (the unknown, the
   feature context, relevant constraints) and ask for a short report: findings, options, sources.

   ```text
   For each unknown in Technical Context:
     Task: "Research {unknown} for {feature context}"
   For each technology choice:
     Task: "Find best practices for {tech} in {domain}"
   ```

3. **Consolidate findings** in `research.md` using format:
   - Decision: [what was chosen]
   - Rationale: [why chosen]
   - Alternatives considered: [what else evaluated]

**Output**: research.md with all NEEDS CLARIFICATION resolved

### Phase 1: Design & Contracts

**Prerequisites:** `research.md` complete

1. **Extract entities from feature spec** → `data-model.md`:
   - Entity name, fields, relationships
   - Validation rules from requirements
   - State transitions if applicable

2. **Define interface contracts** (if project has external interfaces) → `/contracts/`:
   - Identify what interfaces the project exposes to users or other systems
   - Document the contract format appropriate for the project type
   - Examples: public APIs for libraries, command schemas for CLI tools, endpoints for web services, grammars for parsers, UI contracts for applications
   - Skip if project is purely internal (build scripts, one-off tools, etc.)

3. **Create quickstart validation guide** → `quickstart.md`:
   - Document runnable validation scenarios that prove the feature works end-to-end
   - Include prerequisites, setup commands, test/run commands, and expected outcomes
   - Use links or references to contracts and data model details instead of duplicating them
   - Do not include full implementation code, model/service/controller bodies, migrations, or complete test suites
   - Keep this artifact as a validation/run guide; implementation details belong in `tasks.md` and the implementation phase

4. **Agent context update**:
   - Invoke `/feature-agent-context-update <IMPL_PLAN path>` (run it the same way this agent/session invokes skills, e.g. `/skill:feature-agent-context-update` or `$feature-agent-context-update`). That skill owns the resolution of the context file and markers and updates the managed block.
   - Fallback (only if that skill is not available in this session): update the block between the `<!-- SPECKIT START -->` and `<!-- SPECKIT END -->` markers in the agent's context file at the project root (e.g. `CLAUDE.md` for Claude Code, `AGENTS.md` for agents that use it) to point to the IMPL_PLAN path, appending the block if the markers do not exist yet.

**Output**: data-model.md, /contracts/*, quickstart.md, updated agent context file

## Key rules

- Use absolute paths for filesystem operations; use project-relative paths for references in documentation and agent context files
- ERROR on gate failures or unresolved clarifications

## Done When

- [ ] Plan workflow executed and design artifacts generated
- [ ] Extension hooks dispatched or skipped according to the rules in Mandatory Post-Execution Hooks above
- [ ] Completion reported to user with branch, plan path, and generated artifacts
