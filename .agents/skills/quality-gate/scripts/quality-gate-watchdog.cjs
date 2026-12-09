#!/usr/bin/env node
// Independent timeout guard for a detached gate fork. It survives if the invoking Bash tool kills
// the wrapper process and ensures the privileged Claude child cannot become an orphan.

'use strict';

const fs = require('fs');
const path = require('path');
const Module = require('module');
const { processIsAlive, windowsStopTreeWithOrphans } = (() => {
  const target = path.resolve(__dirname, '..', '..', '..', '..', '.codex', 'hooks', 'lib', 'knowledge-fork.cjs');
  const mod = new Module(target, module);
  mod.filename = target;
  mod.paths = Module._nodeModulePaths(path.dirname(target));
  mod._compile(fs.readFileSync(target, 'utf8'), target);
  return mod.exports;
})();

const [pidText, timeoutText, donePath] = process.argv.slice(2);
const pid = Number(pidText);
const timeout = Number(timeoutText);
const root = process.env.CLAUDE_PROJECT_DIR || process.cwd();
const allowedDir = path.join(root, '.claude', '.cache', 'agents', 'quality-gate');
const relativeDone = donePath ? path.relative(allowedDir, path.resolve(donePath)) : '..';
if (!Number.isSafeInteger(pid) || pid <= 0
  || !Number.isSafeInteger(timeout) || timeout < 1000 || timeout > 10 * 60 * 1000
  || relativeDone.startsWith('..') || path.isAbsolute(relativeDone)) {
  process.exit(2);
}

function killTree() {
  if (process.platform === 'win32') {
    // The guarded pid is a cmd.exe shim whenever Claude is installed as claude.cmd. That shim can
    // die on its own while the Claude process it started survives, so the orphan sweep — not
    // taskkill /T alone — is what actually guarantees nothing outlives this fork.
    for (let attempt = 0; attempt < 3; attempt += 1) {
      if (windowsStopTreeWithOrphans(pid)) return;
    }
    return;
  }
  // The fork wrapper always launches its POSIX child detached and therefore as a process-group
  // leader. Do not fall back to killing the positive PID: after PID reuse that could be unrelated.
  try { process.kill(-pid, 'SIGKILL'); } catch { /* already gone, or no longer the original group */ }
}

// Captured before the wrapper can exit; it stays valid afterwards.
const wrapperPid = process.ppid;
const deadline = Date.now() + timeout;
function finish() {
  try { fs.rmSync(donePath, { force: true }); } catch { /* best effort */ }
  process.exit(0);
}

// A cheap probe is enough here: a Windows false "alive" only defers the exit to the deadline,
// where the kill path verifies the process list anyway. EPERM means the process is still there.
function guardedProcessGone() {
  try {
    process.kill(pid, 0);
    return false;
  } catch (error) {
    return !error || error.code !== 'EPERM';
  }
}

function poll() {
  if (fs.existsSync(donePath)) finish();
  if (guardedProcessGone()) {
    // A live wrapper does its own cleanup and will mark the done file, so there is nothing to
    // collect. A wrapper that is gone was killed externally: whatever the guarded process left
    // behind is exactly the orphan this watchdog exists to prevent.
    if (!processIsAlive(wrapperPid)) killTree();
    finish();
  }
  if (Date.now() >= deadline) {
    killTree();
    finish();
  }
  setTimeout(poll, 250);
}

poll();
