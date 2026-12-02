#!/usr/bin/env node
// lib/knowledge-fork.cjs  —  plumbing for branching a knowledge-recording session
//
//   Used by knowledge-fork-launch.cjs, which the `record-trouble` skill calls when the user
//   asks to record a trouble. Recording is never automatic: it always starts from an explicit
//   request, so that nothing is written while a trouble is still unresolved.
//
//   Ends up running, detached and unwaited:
//     knowledge-fork-runner.cjs -> claude -p --resume <id> --fork-session ...
//
//   Node built-ins only, no dependencies. Cross-platform (Linux / macOS / Windows).

'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { spawn, spawnSync } = require('child_process');

// Backstop only: the runner releases the lock when the fork exits. A live PID protects an old lock
// unless the absolute age proves it cannot belong to a normally bounded recording fork.
const LOCK_TTL_MS = 20 * 60 * 1000;
const ABSOLUTE_STALE_MS = 4 * LOCK_TTL_MS;
const STARTUP_ACK_DEFAULT_MS = 100;
const STARTUP_ACK_MAX_MS = 4000;
const STARTUP_ACK_BUFFER_MS = 4900;
const WAIT_BUFFER = new Int32Array(new SharedArrayBuffer(4));
const IS_WINDOWS = process.platform === 'win32';
// Windows keeps a deleted-but-still-open file listed in its directory until the last handle
// closes, so a concurrent owner.json read makes the following rmdir fail with ENOTEMPTY/EBUSY/
// EPERM. Those handles are short-lived, and Node's own retry loop covers exactly those codes.
const RM_RETRY = IS_WINDOWS ? { maxRetries: 20, retryDelay: 25 } : {};
const RENAME_RETRY_CODES = new Set(['EBUSY', 'EPERM', 'EACCES', 'ENOTEMPTY']);
const WINDOWS_EXIT_TIMEOUT_MS = 1500;

function sleepSync(ms) {
  Atomics.wait(WAIT_BUFFER, 0, 0, ms);
}

function removeTree(target) {
  fs.rmSync(target, { recursive: true, force: true, ...RM_RETRY });
}

// Windows refuses to rename a directory while another process still holds a handle below it.
function renameWithRetry(from, to) {
  const attempts = IS_WINDOWS ? 20 : 1;
  for (let attempt = 0; ; attempt += 1) {
    try {
      fs.renameSync(from, to);
      return true;
    } catch (error) {
      if (!error || !RENAME_RETRY_CODES.has(error.code) || attempt >= attempts - 1) return false;
      sleepSync(25);
    }
  }
}

function startupAckMs(env = process.env) {
  const requested = env.CLAUDE_KNOWLEDGE_FORK_ACK_MS;
  if (requested === undefined || requested.trim() === '') return STARTUP_ACK_DEFAULT_MS;
  const configured = Number(requested);
  return Number.isSafeInteger(configured) && configured >= 0 && configured <= STARTUP_ACK_MAX_MS
    ? configured
    : STARTUP_ACK_DEFAULT_MS;
}

function projectRoot() {
  return process.env.CLAUDE_PROJECT_DIR && process.env.CLAUDE_PROJECT_DIR.trim()
    ? process.env.CLAUDE_PROJECT_DIR
    : process.cwd();
}

function cacheDir(root) {
  return path.join(root, '.claude', '.cache', 'knowledge');
}

// True while running inside a knowledge fork. Every entry point must honour this, or a
// fork would spawn a fork would spawn a fork.
function insideFork() {
  return process.env.CLAUDE_KNOWLEDGE_FORK === '1';
}

function validSessionId(session) {
  return typeof session === 'string' && /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(session);
}

// Resolve the `claude` executable without relying on a shell.
function resolveClaudeBin() {
  if (process.env.CLAUDE_BIN && fs.existsSync(process.env.CLAUDE_BIN)) {
    return process.env.CLAUDE_BIN;
  }

  const isWin = process.platform === 'win32';
  const names = isWin ? ['claude.cmd', 'claude.exe', 'claude.bat'] : ['claude'];
  const dirs = (process.env.PATH || '').split(path.delimiter).filter(Boolean);

  // Common install locations first, then whatever PATH says.
  const preferred = isWin ? [] : [
    path.join(os.homedir(), '.local', 'bin'),
    '/opt/homebrew/bin',
    '/usr/local/bin',
  ];

  for (const dir of [...preferred, ...dirs]) {
    for (const name of names) {
      const candidate = path.join(dir, name);
      try {
        if (fs.statSync(candidate).isFile()) return candidate;
      } catch { /* not here */ }
    }
  }
  return null;
}

function ownerPath(lockDir) {
  return path.join(lockDir, 'owner.json');
}

function writeOwner(lockDir, owner) {
  fs.writeFileSync(ownerPath(lockDir), `${JSON.stringify(owner)}\n`, { flag: 'wx' });
}

function readOwner(lockDir) {
  try {
    return JSON.parse(fs.readFileSync(ownerPath(lockDir), 'utf8'));
  } catch {
    return null;
  }
}

// `process.kill(pid, 0)` is an OpenProcess probe on Windows, and an exited process stays openable
// for as long as anyone still holds a handle to it — a launcher that has not yet released its
// child handle would see its own dead runner as alive forever. The process list is the only
// authority that reflects the actual exit. Returns null when tasklist itself cannot answer.
function windowsProcessIsListed(pid) {
  const result = spawnSync('tasklist', ['/FI', `PID eq ${pid}`, '/NH', '/FO', 'CSV'], {
    encoding: 'utf8',
    windowsHide: true,
  });
  if (result.error || result.status !== 0 || typeof result.stdout !== 'string') return null;
  // CSV rows are `"image","<pid>","session",...`; a filter that matches nothing prints an
  // INFO line instead, so the quoted pid field is a locale-independent liveness test.
  return result.stdout.includes(`"${pid}"`);
}

function processIsAlive(pid) {
  if (!Number.isSafeInteger(pid) || pid <= 0) return false;
  let openable;
  try {
    process.kill(pid, 0);
    openable = true;
  } catch (error) {
    // EPERM means the process exists but cannot be signalled by this user.
    openable = Boolean(error && error.code !== 'ESRCH');
  }
  if (!openable || !IS_WINDOWS) return openable;
  const listed = windowsProcessIsListed(pid);
  // An unusable tasklist must not turn a live owner into a reclaimable one.
  return listed === null ? true : listed;
}

function sameLockIdentity(left, right) {
  return left && right
    && left.dev === right.dev
    && left.ino === right.ino
    && left.birthtimeMs === right.birthtimeMs;
}

// Creating the .reclaim entry mutates the directory ctime. On systems where libuv cannot obtain
// a real birth time it reports ctime as birthtimeMs, so directory identity must use only dev/ino.
// The owner token below separately detects a lock directory that was removed and recreated.
function sameDirectoryIdentity(left, right) {
  return left && right
    && left.dev === right.dev
    && left.ino === right.ino;
}

function removeClaimIfOwned(claimPath, nonce) {
  try {
    if (fs.readFileSync(claimPath, 'utf8') === nonce) fs.rmSync(claimPath, { force: true });
  } catch { /* lock was replaced or the claim is already gone */ }
}

function reclaimStaleLock(lockDir, snapshot, expectedOwner) {
  const claimPath = path.join(lockDir, '.reclaim');
  const nonce = crypto.randomBytes(16).toString('hex');
  const createClaim = () => fs.writeFileSync(claimPath, nonce, { flag: 'wx' });
  try {
    // A fixed wx claim elects one reclaimer for this directory. A delayed contender may create a
    // claim in a newer replacement lock, so identity and owner are rechecked after claiming.
    createClaim();
  } catch (error) {
    if (!error || error.code !== 'EEXIST') return false;
    try {
      // A process can die after creating its claim but before finally removing it. Once the claim
      // itself is older than the lock TTL, no valid synchronous owner update can still need it.
      const staleClaim = fs.statSync(claimPath);
      if (Date.now() - staleClaim.mtimeMs <= LOCK_TTL_MS) return false;
      const staleNonce = fs.readFileSync(claimPath, 'utf8');
      const currentClaim = fs.statSync(claimPath);
      if (!sameLockIdentity(staleClaim, currentClaim)
        || fs.readFileSync(claimPath, 'utf8') !== staleNonce) return false;
      fs.rmSync(claimPath, { force: true });
      createClaim();
    } catch {
      return false;
    }
  }

  try {
    const currentStat = fs.statSync(lockDir);
    const currentOwner = readOwner(lockDir);
    const expectedToken = expectedOwner && expectedOwner.token;
    const currentToken = currentOwner && currentOwner.token;
    if (!sameDirectoryIdentity(snapshot, currentStat) || expectedToken !== currentToken) return false;

    const startedAt = currentOwner && Number.isFinite(currentOwner.startedAt)
      ? currentOwner.startedAt
      : snapshot.mtimeMs;
    const absolutelyStale = Date.now() - startedAt > ABSOLUTE_STALE_MS;
    if (currentOwner && processIsAlive(currentOwner.pid) && !absolutelyStale) return false;

    removeTree(lockDir);
    return true;
  } catch {
    return false;
  } finally {
    removeClaimIfOwned(claimPath, nonce);
  }
}

// mkdir is atomic: it doubles as a cross-platform test-and-set lock. The owner token prevents an
// old runner from deleting a newer runner's lock after stale recovery.
function acquireLock(lockDir, token) {
  if (typeof token !== 'string' || !/^[a-f0-9]{32}$/.test(token)) return false;
  try {
    fs.mkdirSync(lockDir, { recursive: false });
    try {
      writeOwner(lockDir, { token, pid: null, childPid: null, startedAt: Date.now() });
    } catch (error) {
      try { removeTree(lockDir); } catch { /* best effort */ }
      throw error;
    }
    return true;
  } catch (error) {
    if (!error || error.code !== 'EEXIST') return false;
    // Already held — reclaim only if it is clearly abandoned.
    try {
      const snapshot = fs.statSync(lockDir);
      const age = Date.now() - snapshot.mtimeMs;
      if (age > LOCK_TTL_MS) {
        const owner = readOwner(lockDir);
        const startedAt = owner && Number.isFinite(owner.startedAt) ? owner.startedAt : snapshot.mtimeMs;
        const absolutelyStale = Date.now() - startedAt > ABSOLUTE_STALE_MS;
        if (owner && processIsAlive(owner.pid) && !absolutelyStale) return false;
        if (!reclaimStaleLock(lockDir, snapshot, owner)) return false;
        return acquireLock(lockDir, token);
      }
    } catch { /* fall through */ }
    return false;
  }
}

function replaceOwner(lockDir, token, update) {
  const claimPath = path.join(lockDir, '.reclaim');
  const claimNonce = crypto.randomBytes(16).toString('hex');
  const deadline = Date.now() + 200;
  for (;;) {
    try {
      fs.writeFileSync(claimPath, claimNonce, { flag: 'wx' });
      break;
    } catch (error) {
      if (!error || error.code !== 'EEXIST' || Date.now() >= deadline) return false;
      Atomics.wait(WAIT_BUFFER, 0, 0, 5);
    }
  }

  const owner = readOwner(lockDir);
  if (!owner || owner.token !== token) {
    removeClaimIfOwned(claimPath, claimNonce);
    return false;
  }
  const tmp = path.join(lockDir, `owner.${process.pid}.${crypto.randomBytes(6).toString('hex')}.tmp`);
  try {
    fs.writeFileSync(tmp, `${JSON.stringify({ ...owner, ...update })}\n`, { flag: 'wx' });
    // The token is rechecked immediately before replacement so a stale runner cannot claim a
    // lock directory that was recovered and recreated by a newer launcher.
    const current = readOwner(lockDir);
    if (!current || current.token !== token) return false;
    fs.renameSync(tmp, ownerPath(lockDir));
    return true;
  } catch {
    return false;
  } finally {
    try { fs.rmSync(tmp, { force: true }); } catch { /* already renamed */ }
    removeClaimIfOwned(claimPath, claimNonce);
  }
}

function markLockOwnerRunning(lockDir, token) {
  return replaceOwner(lockDir, token, { pid: process.pid });
}

function markLockOwnerChild(lockDir, token, childPid) {
  if (!Number.isSafeInteger(childPid) || childPid <= 0) return false;
  const owner = readOwner(lockDir);
  if (!owner || owner.token !== token || owner.pid !== process.pid) return false;
  return replaceOwner(lockDir, token, { childPid });
}

function releaseLock(lockDir, token) {
  const owner = readOwner(lockDir);
  if (!owner || owner.token !== token) return false;
  const releasedDir = `${lockDir}.released-${process.pid}-${crypto.randomBytes(6).toString('hex')}`;
  if (!renameWithRetry(lockDir, releasedDir)) {
    // Renaming first makes the release atomic against a new acquirer. When Windows keeps refusing
    // it, removing in place still beats leaving a lock nobody can clear until the TTL expires.
    try {
      removeTree(lockDir);
      return true;
    } catch {
      return false;
    }
  }
  try { removeTree(releasedDir); } catch { /* best effort */ }
  return true;
}

function releaseUnclaimedLock(lockDir, token) {
  const owner = readOwner(lockDir);
  if (!owner || owner.token !== token || owner.pid !== null) return false;
  return releaseLock(lockDir, token);
}

function posixDescendantPids(parentPid) {
  const result = spawnSync('ps', ['-eo', 'pid=,ppid='], { encoding: 'utf8' });
  if (result.error || result.status !== 0) return [];
  const children = new Map();
  for (const line of result.stdout.split(/\r?\n/)) {
    const match = /^\s*(\d+)\s+(\d+)\s*$/.exec(line);
    if (!match) continue;
    const pid = Number(match[1]);
    const ppid = Number(match[2]);
    if (!children.has(ppid)) children.set(ppid, []);
    children.get(ppid).push(pid);
  }
  const descendants = [];
  const queue = [parentPid];
  while (queue.length) {
    const parent = queue.shift();
    for (const pid of children.get(parent) || []) {
      descendants.push(pid);
      queue.push(pid);
    }
  }
  return descendants;
}

function killPosixPidOrGroup(pid) {
  try {
    process.kill(-pid, 'SIGKILL');
    return true;
  } catch (groupError) {
    try {
      process.kill(pid, 'SIGKILL');
      return true;
    } catch (processError) {
      return Boolean(
        groupError && groupError.code === 'ESRCH'
        && processError && processError.code === 'ESRCH'
      );
    }
  }
}

// taskkill exits 128 for a pid it cannot find and reports success as soon as the termination is
// requested, so neither exit code proves anything about the tree. Whether the process left the
// process list is the only usable verdict, which is also why an already-dead pid counts as stopped.
function windowsStopTree(pid) {
  spawnSync('taskkill', ['/pid', String(pid), '/T', '/F'], {
    stdio: 'ignore',
    windowsHide: true,
  });
  const deadline = Date.now() + WINDOWS_EXIT_TIMEOUT_MS;
  for (;;) {
    if (!processIsAlive(pid)) return true;
    if (Date.now() >= deadline) return false;
    sleepSync(50);
  }
}

// Windows never reparents an orphan: it keeps reporting the pid of its dead parent. A .cmd shim
// forces an extra cmd.exe layer into every fork, and that shim can die while the Claude process
// it started keeps running — taskkill /T can no longer reach it, but this lookup still can.
// Only called while tearing a tree down, so one process enumeration is affordable.
function windowsChildPids(parentPid) {
  const result = spawnSync('powershell.exe', [
    '-NoProfile', '-NonInteractive', '-Command',
    `Get-CimInstance Win32_Process -Filter "ParentProcessId=${Number(parentPid)}" | ForEach-Object { $_.ProcessId }`,
  ], { encoding: 'utf8', timeout: 30000, windowsHide: true });
  if (result.error || result.status !== 0 || typeof result.stdout !== 'string') return [];
  return result.stdout.split(/\r?\n/)
    .map((line) => Number(line.trim()))
    .filter((child) => Number.isSafeInteger(child) && child > 0 && child !== parentPid);
}

// A pid could in principle be recycled between the parent's death and this sweep, but the two are
// one poll apart and the replacement would also have to own children for that to matter.
function windowsStopTreeWithOrphans(pid) {
  const stopped = windowsStopTree(pid);
  let swept = true;
  for (const child of windowsChildPids(pid)) swept = windowsStopTree(child) && swept;
  return stopped && swept;
}

function terminateOwnedFork(lockDir, token, runnerPid) {
  const owner = readOwner(lockDir);
  if (!owner || owner.token !== token || owner.pid !== runnerPid) return false;
  if (IS_WINDOWS) {
    // Killing the runner first lets /T reach Claude while it is still parented. The recorded
    // childPid is the fallback for a runner that already died and orphaned its tree.
    let stopped = windowsStopTree(runnerPid);
    if (Number.isSafeInteger(owner.childPid) && owner.childPid > 0 && owner.childPid !== runnerPid) {
      // The recorded child is the shim, so it is the layer that can leave an orphan behind.
      stopped = windowsStopTreeWithOrphans(owner.childPid) && stopped;
    }
    return stopped;
  }

  // Discover descendants from the OS before killing the runner. This closes the small window
  // between spawning Claude and persisting childPid in owner.json.
  const descendants = posixDescendantPids(runnerPid);
  if (Number.isSafeInteger(owner.childPid) && owner.childPid > 0
    && !descendants.includes(owner.childPid)) {
    descendants.push(owner.childPid);
  }
  let stopped = true;
  for (const pid of descendants.reverse()) stopped = killPosixPidOrGroup(pid) && stopped;
  stopped = killPosixPidOrGroup(runnerPid) && stopped;
  return stopped;
}

// The session id of the live session. UserPromptSubmit stamps it on every prompt; the
// transcript scan is only a fallback for a session that has not stamped yet.
function currentSessionId(root) {
  try {
    const stamped = fs.readFileSync(path.join(cacheDir(root), 'current-session'), 'utf8').trim();
    if (stamped) return stamped;
  } catch { /* not stamped yet */ }

  try {
    const dir = path.join(os.homedir(), '.claude', 'projects', root.replace(/[^a-zA-Z0-9]/g, '-'));
    const newest = fs.readdirSync(dir)
      .filter((f) => f.endsWith('.jsonl'))
      .map((f) => ({ id: f.slice(0, -6), mtime: fs.statSync(path.join(dir, f)).mtimeMs }))
      .sort((a, b) => b.mtime - a.mtime)[0];
    return newest ? newest.id : null;
  } catch {
    return null;
  }
}

// Branch a recording session. Resolves to { ok, reason, logFile } after the detached runner
// confirms that Claude itself spawned, rather than reporting success optimistically.
async function launchFork({ root, session, note }) {
  if (insideFork()) return { ok: false, reason: 'already inside a knowledge fork' };
  if (!session) return { ok: false, reason: 'could not determine the current session id' };
  // Validate before constructing a log path or acquiring the fork lock. The runner validates again
  // at the process boundary, but rejecting here prevents path traversal and an avoidable lock handoff.
  if (!validSessionId(session)) return { ok: false, reason: 'session id contains unsupported characters' };

  const cache = cacheDir(root);
  fs.mkdirSync(cache, { recursive: true });

  const bin = resolveClaudeBin();
  if (!bin) return { ok: false, reason: 'the `claude` executable was not found (set CLAUDE_BIN)' };
  if (process.platform === 'win32' && /\.(?:cmd|bat)$/i.test(bin) && /%/.test(bin)) {
    return { ok: false, reason: 'the Claude executable path contains %, which cmd.exe would expand' };
  }

  const runner = path.join(__dirname, '..', 'knowledge-fork-runner.cjs');
  if (!fs.existsSync(runner)) return { ok: false, reason: `missing runner: ${runner}` };

  const lockDir = path.join(cache, 'fork.lock');
  const ownerToken = crypto.randomBytes(16).toString('hex');
  if (!acquireLock(lockDir, ownerToken)) {
    return { ok: false, reason: `a recording fork is already in flight (lock: ${lockDir})` };
  }

  const logFile = path.join(cache, `fork-${session}.log`);
  const args = [runner, bin, session, root, logFile, lockDir, ownerToken];
  if (note && note.trim()) args.push(note.trim());

  let child;
  try {
    // The IPC channel exists only for startup acknowledgement. The runner disconnects as soon as
    // Claude emits spawn, then outlives this launcher and releases the lock when Claude exits.
    child = spawn(process.execPath, args, {
      cwd: root,
      detached: true,
      stdio: ['ignore', 'ignore', 'ignore', 'ipc'],
      env: {
        ...process.env,
        CLAUDE_KNOWLEDGE_FORK: '1',
        // The child must not inherit the parent's hook-invocation identity.
        CLAUDE_CODE_ENTRYPOINT: 'knowledge-fork',
      },
    });
  } catch (err) {
    releaseLock(lockDir, ownerToken);
    return { ok: false, reason: `failed to spawn the runner: ${err && err.message}` };
  }

  return new Promise((resolve) => {
    let settled = false;
    const settle = (result) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.removeAllListeners();
      child.unref();
      if (!result.ok) releaseUnclaimedLock(lockDir, ownerToken);
      resolve(result.ok ? { ok: true, logFile } : result);
    };
    const timer = setTimeout(() => {
      if (terminateOwnedFork(lockDir, ownerToken, child.pid)) {
        releaseLock(lockDir, ownerToken);
      } else {
        try { child.kill('SIGKILL'); } catch { /* already gone */ }
        releaseUnclaimedLock(lockDir, ownerToken);
      }
      settle({ ok: false, reason: 'the recording runner did not confirm startup' });
    }, startupAckMs() + STARTUP_ACK_BUFFER_MS);
    child.once('message', (message) => {
      if (message && message.ok === true) settle({ ok: true });
      else settle({ ok: false, reason: (message && message.reason) || 'the recording fork failed to start' });
    });
    child.once('error', (err) => settle({
      ok: false,
      reason: `failed to spawn the runner: ${err && err.message}`,
    }));
    child.once('exit', (code) => {
      // An IPC message written immediately before process.exit can be delivered just after the
      // exit event. Give that queued failure reason a brief chance to arrive.
      setTimeout(() => {
        if (settled) return;
        // A signal-killed runner cannot release its own lock. Claude shares the runner's POSIX
        // process group (and is in its Windows task tree), so stop the remainder before unlocking.
        if (terminateOwnedFork(lockDir, ownerToken, child.pid)) {
          releaseLock(lockDir, ownerToken);
        }
        settle({
          ok: false,
          reason: `the recording runner exited before startup confirmation (code ${code})`,
        });
      }, 100);
    });
  });
}

module.exports = {
  LOCK_TTL_MS,
  ABSOLUTE_STALE_MS,
  startupAckMs,
  projectRoot,
  cacheDir,
  insideFork,
  validSessionId,
  resolveClaudeBin,
  acquireLock,
  markLockOwnerRunning,
  markLockOwnerChild,
  releaseLock,
  releaseUnclaimedLock,
  processIsAlive,
  terminateOwnedFork,
  windowsStopTree,
  windowsStopTreeWithOrphans,
  currentSessionId,
  launchFork,
};
