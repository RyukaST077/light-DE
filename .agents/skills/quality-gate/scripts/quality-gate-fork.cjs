#!/usr/bin/env node
// Run an expensive quality-gate review in a forked Claude session and return only its compact
// verdict to the main session. Source/knowledge changes are forbidden by the fork prompt.

'use strict';

const fs = require('fs');
const crypto = require('crypto');
const path = require('path');
const { spawn, spawnSync } = require('child_process');
const Module = require('module');
const {
  projectRoot,
  resolveClaudeBin,
  validSessionId,
} = (() => {
  const target = path.resolve(__dirname, '..', '..', '..', '..', '.codex', 'hooks', 'lib', 'knowledge-fork.cjs');
  const mod = new Module(target, module);
  mod.filename = target;
  mod.paths = Module._nodeModulePaths(path.dirname(target));
  mod._compile(fs.readFileSync(target, 'utf8'), target);
  return mod.exports;
})();

const [token] = process.argv.slice(2);
const root = projectRoot();
let session = '';
try {
  session = fs.readFileSync(
    path.join(root, '.claude', '.cache', 'agents', 'quality-gate', `token-${token}.session`),
    'utf8'
  ).trim();
} catch { /* validated below */ }
const bin = resolveClaudeBin();
const stateScript = path.join(__dirname, 'quality-gate-state.cjs');
const configuredTimeout = Number(process.env.CLAUDE_QUALITY_GATE_FORK_TIMEOUT_MS);
const timeout = Number.isSafeInteger(configuredTimeout) && configuredTimeout >= 1000
  ? Math.min(configuredTimeout, 570 * 1000)
  : 480 * 1000;

function stop(message, code = 1) {
  process.stderr.write(`QUALITY_GATE_FORK_ERROR ${message}\n`);
  process.exit(code);
}

function mask(value) {
  return String(value || '')
    .replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, '')
    .replace(/\b(?:sk|ghp|github_pat)_[A-Za-z0-9_-]{8,}\b/g, '***')
    .replace(/((?:api[_-]?key|token|password|secret)\s*[:=]\s*)\S+/gi, '$1***');
}

if (process.env.CLAUDE_QUALITY_GATE_FORK === '1') {
  stop('already inside a quality-gate fork', 2);
}
if (!/^[a-f0-9]{32}$/.test(token || '')) stop('invalid quality-gate token', 2);
if (!session || !validSessionId(session)) stop('current session id is unavailable', 2);
if (!bin) stop('claude executable not found', 2);
if (process.platform === 'win32' && /\.(?:cmd|bat)$/i.test(bin) && /%/.test(bin)) {
  stop('Claude executable path contains unsupported %', 2);
}

const prompt = [
  '[non-interactive quality-gate fork] You are the fork. Never launch another gate fork.',
  'Review the current Git worktree for the inherited task. Do not modify source, tests, config, docs, or knowledge; do not commit or push. Only the required quality cache mark may be written.',
  `First run: node .agents/skills/quality-preflight/scripts/quality-context.cjs gate ${token}`,
  'Use only its compact lessons. Read an incident report only when DETAIL_REQUIRED is yes.',
  'Inspect name/status first and only changed hunks relevant to those checks; never dump the full diff by default.',
  `Run checks through: node .agents/skills/quality-gate/scripts/compact-check.cjs ${token} '["command","arg"]'`,
  `Only if ready, run: node .agents/skills/quality-gate/scripts/quality-gate-state.cjs mark ${token}`,
  'Return at most 1200 characters. First line must be exactly one of:',
  'QUALITY_GATE READY',
  'QUALITY_GATE READY_WITH_UNCHECKED',
  'QUALITY_GATE NOT_READY',
  'Then list only lesson IDs, verification summary, and concise evidence paths.',
].join('\n');

const isCmd = process.platform === 'win32' && /\.(?:cmd|bat)$/i.test(bin);
const command = isCmd ? `"${bin}"` : bin;
const args = ['-p', '--resume', session, '--fork-session', '--permission-mode', 'bypassPermissions'];
let child;
try {
  child = spawn(command, args, {
    cwd: root,
    stdio: ['pipe', 'pipe', 'pipe'],
    shell: isCmd,
    detached: process.platform !== 'win32',
    windowsHide: true,
    env: {
      ...process.env,
      CLAUDE_QUALITY_GATE_FORK: '1',
      CLAUDE_CODE_ENTRYPOINT: 'quality-gate-fork',
    },
  });
} catch (error) {
  stop(`launch failed: ${error && error.message}`);
}

let stdout = '';
let stderr = '';
const append = (current, chunk) => `${current}${chunk}`.slice(-16384);
child.stdout.setEncoding('utf8');
child.stderr.setEncoding('utf8');
child.stdout.on('data', (chunk) => { stdout = append(stdout, chunk); });
child.stderr.on('data', (chunk) => { stderr = append(stderr, chunk); });
child.stdin.on('error', () => { /* child may exit before reading */ });
child.stdin.end(prompt);

const gateCache = path.join(root, '.claude', '.cache', 'agents', 'quality-gate');
(function mkdirp(dir) {
  const target = path.resolve(dir);
  if (fs.existsSync(target)) return;
  const parent = path.dirname(target);
  if (parent !== target && !fs.existsSync(parent)) mkdirp(parent);
  try { fs.mkdirSync(target); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
})(gateCache);
const donePath = path.join(gateCache, `fork-${token}-${crypto.randomBytes(8).toString('hex')}.done`);
const watchdogScript = path.join(__dirname, 'quality-gate-watchdog.cjs');
let watchdog;
try {
  watchdog = spawn(process.execPath, [watchdogScript, String(child.pid), String(timeout + 1000), donePath], {
    cwd: root,
    detached: true,
    stdio: 'ignore',
    windowsHide: true,
    env: { ...process.env, CLAUDE_PROJECT_DIR: root },
  });
  watchdog.unref();
} catch (error) {
  killTree();
  stop(`watchdog launch failed: ${error && error.message}`);
}

function killTree() {
  if (!child || !Number.isSafeInteger(child.pid) || child.pid <= 0) return;
  if (process.platform === 'win32') {
    spawnSync('taskkill', ['/pid', String(child.pid), '/T', '/F'], {
      stdio: 'ignore', windowsHide: true,
    });
    return;
  }
  try { process.kill(-child.pid, 'SIGKILL'); } catch {
    try { child.kill('SIGKILL'); } catch { /* already gone */ }
  }
}

let settled = false;
function stopWatchdog() {
  try { fs.writeFileSync(donePath, 'done\n', { flag: 'wx' }); } catch { /* already handled */ }
  try { if (watchdog) watchdog.kill(); } catch { /* already exited */ }
  try { fs.rmSync(donePath, { force: true }); } catch { /* best effort */ }
}

const killer = setTimeout(() => {
  if (settled) return;
  settled = true;
  killTree();
  stopWatchdog();
  stop(`timed out after ${timeout} ms`);
}, timeout);

watchdog.on('error', (error) => {
  if (settled) return;
  settled = true;
  clearTimeout(killer);
  killTree();
  stop(`watchdog failed: ${error && error.message}`);
});
watchdog.on('exit', (code, signal) => {
  if (settled || code === 0) return;
  settled = true;
  clearTimeout(killer);
  killTree();
  stop(`watchdog exited code=${code} signal=${signal || 'none'}`);
});

child.on('error', (error) => {
  if (settled) return;
  settled = true;
  clearTimeout(killer);
  killTree();
  stopWatchdog();
  stop(`launch failed: ${error && error.message}`);
});

child.on('close', (code, signal) => {
  if (settled) return;
  settled = true;
  clearTimeout(killer);
  stopWatchdog();
  if (code !== 0 || signal) {
    const detail = mask(stderr).trim().split(/\r?\n/).slice(-10).join(' | ').slice(-2000);
    stop(`Claude exited code=${code} signal=${signal || 'none'}${detail ? `: ${detail}` : ''}`);
  }
  const verdict = mask(stdout).trim().slice(-8192);
  const match = /(?:^|\n)QUALITY_GATE (READY_WITH_UNCHECKED|READY|NOT_READY)(?:\n|$)/.exec(verdict);
  if (!match) stop('Claude returned no valid compact verdict');
  if (match[1] !== 'NOT_READY') {
    const verified = spawnSync(process.execPath, [stateScript, 'verify', token], {
      cwd: root,
      encoding: 'utf8',
      timeout: 10000,
      windowsHide: true,
      env: { ...process.env, CLAUDE_PROJECT_DIR: root },
    });
    if (verified.error || verified.status !== 0) stop('READY verdict did not mark this worktree fingerprint');
  }
  const verdictStart = match.index + (match[0].startsWith('\n') ? 1 : 0);
  const compact = verdict.slice(verdictStart).slice(0, 1200);
  process.stdout.write(`${compact}\n`);
  if (match[1] === 'NOT_READY') process.exitCode = 1;
});
