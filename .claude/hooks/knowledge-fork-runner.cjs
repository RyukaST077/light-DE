#!/usr/bin/env node
// knowledge-fork-runner.cjs  —  supervisor for the knowledge-recording fork
//
//   Spawned (detached) by knowledge-fork-launch.cjs. Runs
//
//     claude -p --resume <session> --fork-session --model sonnet --permission-mode bypassPermissions
//
//   The prompt is written to stdin instead of becoming a command argument. This also lets a
//   Windows npm shim (`claude.cmd`) run through cmd.exe without exposing user text to shell parsing.
//
//   waits for it, writes a footer to the log, and — the reason this file exists —
//   RELEASES fork.lock when the fork finishes. Without a supervisor the lock could only
//   expire on a timer, so a second recording later in the same session would be refused
//   for 20 minutes. It also kills a fork that hangs, so the lock is never held forever.
//
//   The launcher cannot do this itself: it must return immediately (it runs inside the
//   user's session), long before a recording session completes.
//
// Usage (<note> optional, everything else required):
//   node knowledge-fork-runner.cjs <claude-bin> <session-id> <project-root> <log-file> <lock-dir> <owner-token> [note]
//
//   <note> narrows what to record when the user asked for something specific; without it
//   the fork picks the most recent unrecorded trouble from the inherited conversation.
//
// Inherits CLAUDE_KNOWLEDGE_FORK=1 from the hook, which the knowledge hooks check to avoid
// forking recursively. Node built-ins only, no dependencies.

'use strict';

const fs = require('fs');
const { spawn } = require('child_process');
const {
  LOCK_TTL_MS,
  markLockOwnerChild,
  markLockOwnerRunning,
  releaseLock: releaseOwnedLock,
  startupAckMs,
  windowsStopTree,
} = require('./lib/knowledge-fork.cjs');

const configuredTimeout = Number(process.env.CLAUDE_KNOWLEDGE_FORK_TIMEOUT_MS);
const MAX_TIMEOUT_MS = LOCK_TTL_MS - 60 * 1000;
const STARTUP_GRACE_MS = startupAckMs();
const requestedTimeout = process.env.CLAUDE_KNOWLEDGE_FORK_TIMEOUT_MS;
let HARD_TIMEOUT_MS = 15 * 60 * 1000; // a recording fork should never take this long
let timeoutWarning = '';
if (requestedTimeout !== undefined && requestedTimeout !== '') {
  if (Number.isSafeInteger(configuredTimeout) && configuredTimeout >= 100) {
    HARD_TIMEOUT_MS = Math.min(configuredTimeout, MAX_TIMEOUT_MS);
    if (configuredTimeout > MAX_TIMEOUT_MS) {
      timeoutWarning = `requested timeout ${configuredTimeout} ms was clamped to ${MAX_TIMEOUT_MS} ms`;
    }
  } else {
    timeoutWarning = `invalid timeout ${JSON.stringify(requestedTimeout)}; using ${HARD_TIMEOUT_MS} ms`;
  }
}

const FORK_PROMPT = [
  '[非対話モード / knowledge 記録専用フォーク]',
  '',
  'これは直前までの会話を引き継いだ分岐セッションです。ユーザは同席していないため、質問・承認待ちは一切できません。',
  'save-knowledge スキルを「非対話モード」で実行し、この会話で発生した未記録のトラブルを knowledge/ に 1 件記録してください。',
  '',
  '制約:',
  '- 質問しない / 承認を待たない。不明な項目は "Unknown (needs confirmation)" と記録する',
  '- knowledge/ 配下以外のファイルは変更しない。git commit / git push はしない',
  '- シークレット（トークン / パスワード / API キー / 本番接続情報）は必ず *** にマスクする',
  '- 記録に値するトラブルが会話に無ければ、何も書かずに NO_TROUBLE と出力して終了する',
].join('\n');

const [bin, session, root, logFile, lockDir, ownerToken, note] = process.argv.slice(2);
let terminating = false;

function notifyLauncher(message, onSent) {
  const done = typeof onSent === 'function' ? onSent : () => {};
  if (typeof process.send !== 'function' || !process.connected) {
    // Direct invocation has no launcher waiting for an acknowledgement.
    done(true);
    return;
  }
  let completed = false;
  const complete = (delivered) => {
    if (completed) return;
    completed = true;
    clearTimeout(fallback);
    try { process.disconnect(); } catch { /* already disconnected */ }
    done(delivered);
  };
  const fallback = setTimeout(() => complete(false), 1000);
  try { process.send(message, (error) => complete(!error)); } catch { complete(false); }
}

function log(text) {
  try { fs.appendFileSync(logFile, text); } catch { /* best effort */ }
}

function releaseLock() {
  releaseOwnedLock(lockDir, ownerToken);
}

function finish(code, message) {
  if (terminating) return;
  terminating = true;
  releaseLock();
  if (message) process.stderr.write(message);
  if (code !== 0) {
    notifyLauncher(
      { ok: false, reason: message ? message.trim() : 'runner failed' },
      () => process.exit(code)
    );
    return;
  }
  process.exit(code);
}

const isWindowsCmdShim = process.platform === 'win32' && /\.(?:cmd|bat)$/i.test(bin);

function validateInputs() {
  if (!bin || !session || !root || !logFile || !lockDir || !ownerToken) {
    finish(2, 'ERROR: usage: knowledge-fork-runner.cjs <claude-bin> <session-id> <project-root> <log-file> <lock-dir> <owner-token> [note]\n');
    return false;
  }
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(session)) {
    finish(2, 'ERROR: session id contains unsupported characters\n');
    return false;
  }
  if (!/^[a-f0-9]{32}$/.test(ownerToken)) {
    finish(2, 'ERROR: lock owner token is invalid\n');
    return false;
  }
  if (isWindowsCmdShim && /%/.test(bin)) {
    finish(2, 'ERROR: Claude executable path contains %, which cmd.exe would expand\n');
    return false;
  }
  if (!markLockOwnerRunning(lockDir, ownerToken)) {
    finish(2, 'ERROR: recording fork lock is missing or owned by another process\n');
    return false;
  }
  return true;
}

if (validateInputs()) startFork();

function startFork() {

if (timeoutWarning) log(`\n[runner] ${timeoutWarning}\n`);

// What the user asked to record, when they named something specific.
const prompt = note && note.trim()
  ? `${FORK_PROMPT}\n\n記録対象の指定（ユーザの依頼）:\n${note.trim()}`
  : FORK_PROMPT;

let out;
try {
  out = fs.openSync(logFile, 'a');
} catch {
  out = 'ignore';
}

const claudeArgs = [
  '-p',
  '--resume', session,
  '--fork-session',
  // Recording is execution work (drafting a report from a resolved trouble): run it on Sonnet.
  '--model', 'sonnet',
  '--effort', 'medium',
  '--permission-mode', 'bypassPermissions',
];
// Node requires .cmd/.bat files to run through a Windows command shell. All shell-visible args are
// fixed flags plus a validated session id; the potentially user-provided prompt stays on stdin.
const command = isWindowsCmdShim ? `"${bin}"` : bin;
let child;
let startupConfirmed = false;
let startupTimer;
let childOwnerRecorded = false;
try {
  child = spawn(command, claudeArgs, {
    cwd: root,
    stdio: ['pipe', out, out],
    env: process.env, // already carries CLAUDE_KNOWLEDGE_FORK=1
    shell: isWindowsCmdShim,
    // The launcher already starts this runner as a POSIX process-group leader. Keep Claude in that
    // same group so the launcher can stop the whole fork even before childPid is persisted.
    detached: false,
    windowsHide: true,
  });
} catch (err) {
  finish(1, `ERROR: failed to launch ${bin}: ${err && err.message}\n`);
  return;
}
if (Number.isSafeInteger(child.pid) && child.pid > 0) {
  childOwnerRecorded = markLockOwnerChild(lockDir, ownerToken, child.pid);
  if (!childOwnerRecorded) {
    killForkProcessTree();
    finish(1, 'ERROR: recording fork lock changed before child startup\n');
    return;
  }
}

function killForkProcessTree(includeRunner = false) {
  try {
    if (process.platform === 'win32') {
      // With shell:true the direct child is cmd.exe. Kill its complete tree so the actual Claude
      // process cannot survive after the lock is released and overlap a later recording fork.
      // taskkill exits non-zero for a pid it can no longer find, so only a tree that is still
      // in the process list afterwards counts as a failure to kill.
      if (!windowsStopTree(child.pid)) {
        log(`\n[runner] taskkill did not stop the fork tree (pid ${child.pid})\n`);
        return false;
      }
    } else {
      if (includeRunner) {
        // Releasing first is safe because SIGKILL is delivered to this runner and all descendants
        // in one group operation. This path cannot rely on the child exit handler afterward.
        releaseLock();
        try {
          process.kill(-process.pid, 'SIGKILL');
          return true;
        } catch { /* direct invocation may not make the runner a group leader */ }
      }
      try {
        child.kill('SIGKILL');
      } catch { /* already dead */ }
    }
    return true;
  } catch (error) {
    log(`\n[runner] process-tree kill failed: ${error && error.message}\n`);
    return false;
  }
}

function acknowledgeStartup() {
  if (terminating || startupConfirmed) return;
  startupConfirmed = true;
  notifyLauncher({ ok: true }, (delivered) => {
    if (delivered || terminating) return;
    log('\n[runner] launcher disappeared before startup acknowledgement\n');
    killForkProcessTree(process.platform !== 'win32');
    finish(1, 'ERROR: launcher disappeared before startup acknowledgement\n');
  });
}

child.once('spawn', () => {
  // pid is normally available synchronously from spawn(); retain this fallback for runtimes that
  // populate it only when the spawn event arrives.
  if (!childOwnerRecorded) {
    childOwnerRecorded = Number.isSafeInteger(child.pid) && child.pid > 0
      && markLockOwnerChild(lockDir, ownerToken, child.pid);
  }
  if (!childOwnerRecorded) {
    killForkProcessTree();
    finish(1, 'ERROR: recording fork lock changed before child startup\n');
    return;
  }
  // A short grace period catches a broken .cmd shim or immediate authentication/argument failure.
  startupTimer = setTimeout(acknowledgeStartup, STARTUP_GRACE_MS);
});
child.stdin.on('error', () => { /* child may exit before consuming the prompt */ });
child.stdin.end(prompt);

const killer = setTimeout(() => {
  const duration = HARD_TIMEOUT_MS < 60 * 1000
    ? `${HARD_TIMEOUT_MS} ms`
    : `${Math.round(HARD_TIMEOUT_MS / 60000)} min`;
  log(`\n[runner] timed out after ${duration} — killing the fork\n`);
  killForkProcessTree(process.platform !== 'win32');
}, HARD_TIMEOUT_MS);

child.on('error', (err) => {
  clearTimeout(startupTimer);
  clearTimeout(killer);
  log(`\n[runner] failed to launch ${bin}: ${err && err.message}\n`);
  finish(1, `ERROR: failed to launch ${bin}: ${err && err.message}\n`);
});

child.on('exit', (code, signal) => {
  if (terminating) return;
  clearTimeout(startupTimer);
  if (!startupConfirmed) {
    if (code !== 0) {
      finish(1, `ERROR: Claude exited before startup confirmation (code ${code}, signal ${signal || 'none'})\n`);
      return;
    }
    // A fast successful command still counts as a confirmed invocation. Deliver the acknowledgement
    // before this supervisor exits so the launcher cannot mistake event ordering for a startup error.
    startupConfirmed = true;
    terminating = true;
    clearTimeout(killer);
    log(`\n[runner] fork exited code=${code} signal=${signal || 'none'}\n`);
    releaseLock();
    notifyLauncher({ ok: true }, () => process.exit(0));
    return;
  }
  terminating = true;
  clearTimeout(killer);
  log(`\n[runner] fork exited code=${code} signal=${signal || 'none'}\n`);
  releaseLock();
  process.exit(0);
});
}
