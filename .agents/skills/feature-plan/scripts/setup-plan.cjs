#!/usr/bin/env node

// Resolve feature paths and seed plan.md from the resolved plan template.
//
// Usage: node setup-plan.cjs [--json]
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
      'Usage: setup-plan.cjs [--json]\n' +
        '  --json    Output results in JSON format\n' +
        '  --help    Show this help message\n'
    );
    process.exit(0);
  }
  // Unrecognized args are ignored, matching the upstream bash behavior.
}

const p = common.getFeaturePathsOrExit();

// Ensure the feature directory exists (avoid Node v22.7.0 recursive mkdir crash on non-ASCII paths)
(function mkdirp(dir) {
  const target = path.resolve(dir);
  if (fs.existsSync(target)) return;
  const parent = path.dirname(target);
  if (parent !== target && !fs.existsSync(parent)) mkdirp(parent);
  try { fs.mkdirSync(target); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
})(p.FEATURE_DIR);

// In --json mode the progress notes go to stderr so stdout stays pure JSON.
const note = (msg) => (jsonMode ? process.stderr : process.stdout).write(msg + '\n');

// Copy plan template if plan doesn't already exist
if (common.isFile(p.IMPL_PLAN)) {
  note(`Plan already exists at ${p.IMPL_PLAN}, skipping template copy`);
} else {
  const template = common.resolveTemplate('plan-template', p.REPO_ROOT);
  if (template && common.isFile(template)) {
    fs.copyFileSync(template, p.IMPL_PLAN);
    note(`Copied plan template to ${p.IMPL_PLAN}`);
  } else {
    note('Warning: Plan template not found');
    // Create a basic plan file if template doesn't exist
    fs.writeFileSync(p.IMPL_PLAN, '', { flag: 'a' });
  }
}

// Output results
if (jsonMode) {
  process.stdout.write(
    JSON.stringify({
      FEATURE_SPEC: p.FEATURE_SPEC,
      IMPL_PLAN: p.IMPL_PLAN,
      SPECS_DIR: p.FEATURE_DIR,
      BRANCH: p.CURRENT_BRANCH,
    }) + '\n'
  );
} else {
  process.stdout.write(
    [
      `FEATURE_SPEC: ${p.FEATURE_SPEC}`,
      `IMPL_PLAN: ${p.IMPL_PLAN}`,
      `SPECS_DIR: ${p.FEATURE_DIR}`,
      `BRANCH: ${p.CURRENT_BRANCH}`,
    ].join('\n') + '\n'
  );
}
