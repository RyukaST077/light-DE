#!/usr/bin/env node

// Validate tasks prerequisites and resolve the tasks template.
//
// Usage: node setup-tasks.cjs [--json]
//   --json    Output results in JSON format
//   --help    Show this help message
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

let jsonMode = false;

for (const arg of process.argv.slice(2)) {
  if (arg === '--json') {
    jsonMode = true;
  } else if (arg === '--help' || arg === '-h') {
    process.stdout.write(
      'Usage: setup-tasks.cjs [--json]\n' +
        '  --json    Output results in JSON format\n' +
        '  --help    Show this help message\n'
    );
    process.exit(0);
  } else {
    process.stderr.write(`ERROR: Unknown option '${arg}'\n`);
    process.exit(1);
  }
}

const p = common.getFeaturePathsOrExit();

// Validate required files
if (!common.isFile(p.IMPL_PLAN)) {
  process.stderr.write(`ERROR: plan.md not found in ${p.FEATURE_DIR}\n`);
  process.stderr.write('Run /feature-plan first to create the implementation plan.\n');
  process.exit(1);
}

if (!common.isFile(p.FEATURE_SPEC)) {
  process.stderr.write(`ERROR: spec.md not found in ${p.FEATURE_DIR}\n`);
  process.stderr.write('Run /feature-specify first to create the feature structure.\n');
  process.exit(1);
}

// Build available docs list
const docs = [];
if (common.isFile(p.RESEARCH)) docs.push('research.md');
if (common.isFile(p.DATA_MODEL)) docs.push('data-model.md');
if (common.isNonEmptyDir(p.CONTRACTS_DIR)) docs.push('contracts/');
if (common.isFile(p.QUICKSTART)) docs.push('quickstart.md');

// Resolve tasks template through the override stack.
// Not fatal when missing: TASKS_TEMPLATE is reported as empty and the caller
// (SKILL.md) falls back to the skill-bundled reference/tasks-template.md.
let tasksTemplate = common.resolveTemplate('tasks-template', p.REPO_ROOT) || '';
if (!tasksTemplate || !common.isFile(tasksTemplate)) {
  process.stderr.write(
    `Warning: tasks template not found for ${p.REPO_ROOT}; caller should fall back to the skill-bundled reference/tasks-template.md\n`
  );
  tasksTemplate = '';
}

// Output results
if (jsonMode) {
  process.stdout.write(
    JSON.stringify({
      FEATURE_DIR: p.FEATURE_DIR,
      AVAILABLE_DOCS: docs,
      TASKS_TEMPLATE: tasksTemplate,
    }) + '\n'
  );
} else {
  const out = [
    `FEATURE_DIR: ${p.FEATURE_DIR}`,
    `TASKS_TEMPLATE: ${tasksTemplate || 'not found'}`,
    'AVAILABLE_DOCS:',
    common.checkFile(p.RESEARCH, 'research.md'),
    common.checkFile(p.DATA_MODEL, 'data-model.md'),
    common.checkDir(p.CONTRACTS_DIR, 'contracts/'),
    common.checkFile(p.QUICKSTART, 'quickstart.md'),
  ];
  process.stdout.write(out.join('\n') + '\n');
}
