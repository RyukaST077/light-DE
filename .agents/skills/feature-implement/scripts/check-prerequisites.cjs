#!/usr/bin/env node

// Consolidated prerequisite checking script
//
// This script provides unified prerequisite checking for Spec-Driven Development workflow.
//
// Usage: node check-prerequisites.cjs [OPTIONS]
//
// OPTIONS:
//   --json              Output in JSON format
//   --require-tasks     Require tasks.md to exist (for implementation phase)
//   --include-tasks     Include tasks.md in AVAILABLE_DOCS list
//   --paths-only        Only output path variables (no validation)
//   --help, -h          Show help message
//
// OUTPUTS:
//   JSON mode: {"FEATURE_DIR":"...", "AVAILABLE_DOCS":["..."]}
//   Text mode: FEATURE_DIR:... \n AVAILABLE_DOCS: \n ✓/✗ file.md
//   Paths only: REPO_ROOT: ... \n BRANCH: ... \n FEATURE_DIR: ... etc.
//
// Runs identically on Linux / macOS / Windows. Shared logic lives in
// ../../_shared/speckit-common.cjs (see that file for upstream provenance).

const fs = require('fs');
const Module = require('module');
const path = require('path');
const common = (() => {
  const target = path.join(__dirname, '..', '..', '_shared', 'speckit-common.cjs');
  const mod = new Module(target, module);
  mod.filename = target;
  mod.paths = Module._nodeModulePaths(path.dirname(target));
  mod._compile(fs.readFileSync(target, 'utf8'), target);
  return mod.exports;
})();

const HELP = `Usage: check-prerequisites.cjs [OPTIONS]

Consolidated prerequisite checking for Spec-Driven Development workflow.

OPTIONS:
  --json              Output in JSON format
  --require-tasks     Require tasks.md to exist (for implementation phase)
  --include-tasks     Include tasks.md in AVAILABLE_DOCS list
  --paths-only        Only output path variables (no prerequisite validation)
  --help, -h          Show this help message

EXAMPLES:
  # Check task prerequisites (plan.md required)
  node check-prerequisites.cjs --json

  # Check implementation prerequisites (plan.md + tasks.md required)
  node check-prerequisites.cjs --json --require-tasks --include-tasks

  # Get feature paths only (no validation)
  node check-prerequisites.cjs --paths-only

`;

let jsonMode = false;
let requireTasks = false;
let includeTasks = false;
let pathsOnly = false;

for (const arg of process.argv.slice(2)) {
  switch (arg) {
    case '--json': jsonMode = true; break;
    case '--require-tasks': requireTasks = true; break;
    case '--include-tasks': includeTasks = true; break;
    case '--paths-only': pathsOnly = true; break;
    case '--help':
    case '-h':
      process.stdout.write(HELP);
      process.exit(0);
      break;
    default:
      process.stderr.write(`ERROR: Unknown option '${arg}'. Use --help for usage information.\n`);
      process.exit(1);
  }
}

// Get feature paths.
// In --paths-only mode this is pure resolution, so pass noPersist to opt out
// of the feature.json write side effect.
const p = common.getFeaturePathsOrExit({ noPersist: pathsOnly });

// If paths-only mode, output paths and exit (no validation)
if (pathsOnly) {
  if (jsonMode) {
    process.stdout.write(
      JSON.stringify({
        REPO_ROOT: p.REPO_ROOT,
        BRANCH: p.CURRENT_BRANCH,
        FEATURE_DIR: p.FEATURE_DIR,
        FEATURE_SPEC: p.FEATURE_SPEC,
        IMPL_PLAN: p.IMPL_PLAN,
        TASKS: p.TASKS,
      }) + '\n'
    );
  } else {
    process.stdout.write(
      [
        `REPO_ROOT: ${p.REPO_ROOT}`,
        `BRANCH: ${p.CURRENT_BRANCH}`,
        `FEATURE_DIR: ${p.FEATURE_DIR}`,
        `FEATURE_SPEC: ${p.FEATURE_SPEC}`,
        `IMPL_PLAN: ${p.IMPL_PLAN}`,
        `TASKS: ${p.TASKS}`,
      ].join('\n') + '\n'
    );
  }
  process.exit(0);
}

// Validate required directories and files
if (!common.isDir(p.FEATURE_DIR)) {
  process.stderr.write(`ERROR: Feature directory not found: ${p.FEATURE_DIR}\n`);
  process.stderr.write('Run /feature-specify first to create the feature structure.\n');
  process.exit(1);
}

if (!common.isFile(p.IMPL_PLAN)) {
  process.stderr.write(`ERROR: plan.md not found in ${p.FEATURE_DIR}\n`);
  process.stderr.write('Run /feature-plan first to create the implementation plan.\n');
  process.exit(1);
}

// Check for tasks.md if required
if (requireTasks && !common.isFile(p.TASKS)) {
  process.stderr.write(`ERROR: tasks.md not found in ${p.FEATURE_DIR}\n`);
  process.stderr.write('Run /feature-tasks first to create the task list.\n');
  process.exit(1);
}

// Build list of available documents
const docs = [];
if (common.isFile(p.RESEARCH)) docs.push('research.md');
if (common.isFile(p.DATA_MODEL)) docs.push('data-model.md');
if (common.isNonEmptyDir(p.CONTRACTS_DIR)) docs.push('contracts/');
if (common.isFile(p.QUICKSTART)) docs.push('quickstart.md');
if (includeTasks && common.isFile(p.TASKS)) docs.push('tasks.md');

// Output results
if (jsonMode) {
  process.stdout.write(
    JSON.stringify({ FEATURE_DIR: p.FEATURE_DIR, AVAILABLE_DOCS: docs }) + '\n'
  );
} else {
  const out = [`FEATURE_DIR:${p.FEATURE_DIR}`, 'AVAILABLE_DOCS:'];
  out.push(common.checkFile(p.RESEARCH, 'research.md'));
  out.push(common.checkFile(p.DATA_MODEL, 'data-model.md'));
  out.push(common.checkDir(p.CONTRACTS_DIR, 'contracts/'));
  out.push(common.checkFile(p.QUICKSTART, 'quickstart.md'));
  if (includeTasks) out.push(common.checkFile(p.TASKS, 'tasks.md'));
  process.stdout.write(out.join('\n') + '\n');
}
