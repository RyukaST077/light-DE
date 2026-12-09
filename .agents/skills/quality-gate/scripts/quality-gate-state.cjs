#!/usr/bin/env node
// Track the worktree fingerprint seen at prompt start and the fingerprint approved by
// quality-gate. The Stop hook blocks once when this task changed files without a matching mark.

'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const mode = process.argv[2] || '';
const root = process.env.CLAUDE_PROJECT_DIR && process.env.CLAUDE_PROJECT_DIR.trim()
  ? process.env.CLAUDE_PROJECT_DIR
  : process.cwd();
const cache = path.join(root, '.claude', '.cache', 'agents', 'quality-gate');
const ownerPath = path.join(cache, 'owner.json');
const OWNER_TTL_MS = 2 * 60 * 60 * 1000;
const STATE_TTL_MS = 30 * 24 * 60 * 60 * 1000;
const STATE_MAX_FILES = 1024;
const PATHSPEC = ['--', '.', ':(exclude).claude/.cache/**', ':(exclude)knowledge/**'];

function readStdin() {
  return new Promise((resolve) => {
    let data = '';
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      // Defer past libuv uv__run_closing_handles before spawnSync (Node v22.7.0 Windows fix).
      setTimeout(() => resolve(data), 0);
    };
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (chunk) => { data += chunk; });
    process.stdin.on('end', finish);
    process.stdin.on('error', finish);
  });
}

function git(args) {
  return spawnSync('git', args, {
    cwd: root,
    encoding: null,
    maxBuffer: 16 * 1024 * 1024,
    windowsHide: true,
    env: { ...process.env, LC_ALL: 'C', LANGUAGE: '' },
  });
}

function worktreeFingerprint() {
  const inside = git(['rev-parse', '--is-inside-work-tree']);
  if (inside.error && inside.error.code === 'ENOENT') return undefined;
  if (inside.status !== 0) {
    const stderr = inside.stderr ? inside.stderr.toString('utf8') : '';
    if (/not a git repository|must be run in a work tree/i.test(stderr)) return undefined;
    return null;
  }
  if (inside.stdout.toString('utf8').trim() !== 'true') return undefined;

  // Exclude our own state and asynchronously written knowledge reports. Use raw metadata plus
  // bounded file samples instead of `git diff --binary`, whose output and latency scale with the
  // full size of changed binaries.
  const status = git(['status', '--porcelain=v1', '-z', '--untracked-files=all', ...PATHSPEC]);
  const unstagedRaw = git(['diff', '--no-ext-diff', '--raw', '-z', ...PATHSPEC]);
  const stagedRaw = git(['diff', '--cached', '--no-ext-diff', '--raw', '-z', ...PATHSPEC]);
  const unstagedNames = git(['diff', '--no-ext-diff', '--name-only', '-z', ...PATHSPEC]);
  const stagedNames = git(['diff', '--cached', '--no-ext-diff', '--name-only', '-z', ...PATHSPEC]);
  const untracked = git(['ls-files', '--others', '--exclude-standard', '-z', ...PATHSPEC]);
  const results = [status, unstagedRaw, stagedRaw, unstagedNames, stagedNames, untracked];
  if (results.some((result) => result.status !== 0)) return null;

  const hash = crypto.createHash('sha256');
  hash.update(status.stdout);
  hash.update(unstagedRaw.stdout);
  hash.update(stagedRaw.stdout);
  hash.update(untracked.stdout);

  const changedPaths = new Set();
  for (const result of [unstagedNames, stagedNames, untracked]) {
    for (const relative of result.stdout.toString('utf8').split('\0').filter(Boolean)) {
      changedPaths.add(relative);
    }
  }
  for (const relative of [...changedPaths].sort()) {
    const target = path.resolve(root, relative);
    const withinRoot = path.relative(root, target);
    if (withinRoot.startsWith('..') || path.isAbsolute(withinRoot)) continue;
    try {
      const stat = fs.lstatSync(target, { bigint: true });
      hash.update(relative);
      hash.update(`:${stat.mode}:${stat.size}:${stat.mtimeNs}`);
      if (stat.isSymbolicLink()) {
        hash.update(`symlink:${fs.readlinkSync(target)}`);
      } else if (stat.isFile()) {
        const fd = fs.openSync(target, 'r');
        try {
          const chunk = Buffer.allocUnsafe(64 * 1024);
          const first = fs.readSync(fd, chunk, 0, chunk.length, 0);
          hash.update(chunk.subarray(0, first));
          if (stat.size > BigInt(chunk.length)) {
            const offset = Number(stat.size - BigInt(chunk.length));
            const last = fs.readSync(fd, chunk, 0, chunk.length, offset);
            hash.update(chunk.subarray(0, last));
          }
        } finally {
          fs.closeSync(fd);
        }
      }
    } catch { hash.update('unreadable'); }
  }

  return hash.digest('hex');
}

function sessionFile(session, suffix) {
  const key = crypto.createHash('sha256').update(session).digest('hex');
  return path.join(cache, `${key}.${suffix}`);
}

function mkdirp(dir) {
  const target = path.resolve(dir);
  if (fs.existsSync(target)) return;
  const parent = path.dirname(target);
  if (parent !== target && !fs.existsSync(parent)) mkdirp(parent);
  try { fs.mkdirSync(target); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
}

function writeState(session, suffix, fingerprint) {
  mkdirp(cache);
  fs.writeFileSync(sessionFile(session, suffix), `${fingerprint}\n`, 'utf8');
}

function readState(session, suffix) {
  try { return fs.readFileSync(sessionFile(session, suffix), 'utf8').trim(); } catch { return ''; }
}

function pruneStateCache(preserve = []) {
  try {
    const keep = new Set(preserve);
    const now = Date.now();
    let files = fs.readdirSync(cache).map((name) => {
      const target = path.join(cache, name);
      return { target, mtimeMs: fs.statSync(target).mtimeMs };
    }).filter((file) => file.target !== ownerPath);
    for (const file of files) {
      if (!keep.has(file.target) && now - file.mtimeMs > STATE_TTL_MS) {
        try { fs.rmSync(file.target, { force: true }); } catch { /* best effort */ }
      }
    }
    files = files.filter((file) => fs.existsSync(file.target)).sort((a, b) => b.mtimeMs - a.mtimeMs);
    const removable = files.filter((file) => !keep.has(file.target));
    const available = Math.max(0, STATE_MAX_FILES - (files.length - removable.length));
    for (const file of removable.slice(available)) {
      try { fs.rmSync(file.target, { force: true }); } catch { /* best effort */ }
    }
  } catch { /* cache maintenance must never block a hook */ }
}

function ensureSessionToken(session) {
  let token = readState(session, 'token');
  if (!/^[a-f0-9]{32}$/.test(token)) {
    token = crypto.randomBytes(16).toString('hex');
    writeState(session, 'token', token);
  }
  fs.writeFileSync(path.join(cache, `token-${token}.session`), `${session}\n`, 'utf8');
  return token;
}

function sessionForToken(token) {
  if (!/^[a-f0-9]{32}$/.test(token)) return '';
  try {
    return fs.readFileSync(path.join(cache, `token-${token}.session`), 'utf8').trim();
  } catch { return ''; }
}

function emitSessionToken(session) {
  const token = ensureSessionToken(session);
  pruneStateCache([
    sessionFile(session, 'baseline'),
    sessionFile(session, 'approved'),
    sessionFile(session, 'token'),
    path.join(cache, `token-${token}.session`),
    path.join(cache, `${token}.preflight.json`),
  ]);
  process.stdout.write(JSON.stringify({
    hookSpecificOutput: {
      hookEventName: 'UserPromptSubmit',
      additionalContext: `QG_TOKEN=${token}`,
    },
  }));
}

function readOwner() {
  try {
    const owner = JSON.parse(fs.readFileSync(ownerPath, 'utf8'));
    if (!owner.session || Date.now() - owner.updatedAt > OWNER_TTL_MS) {
      fs.rmSync(ownerPath, { force: true });
      return '';
    }
    return owner.session;
  } catch { return ''; }
}

function claimOwner(session) {
  mkdirp(cache);
  const owner = readOwner();
  if (owner && owner !== session) return owner;
  fs.writeFileSync(ownerPath, JSON.stringify({ session, updatedAt: Date.now() }), 'utf8');
  return session;
}

function releaseOwner(session) {
  if (readOwner() !== session) return;
  try { fs.rmSync(ownerPath, { force: true }); } catch { /* already released */ }
}

function stampCurrentSession(session) {
  try {
    const dir = path.join(root, '.claude', '.cache', 'agents', 'knowledge');
    mkdirp(dir);
    fs.writeFileSync(path.join(dir, 'current-session'), session, 'utf8');
  } catch { /* quality state still works from the hook payload */ }
}

(async () => {
  try {
    if (process.env.CLAUDE_KNOWLEDGE_FORK === '1'
      || (process.env.CLAUDE_QUALITY_GATE_FORK === '1' && mode !== 'mark' && mode !== 'verify')) return;

    if (mode === 'verify') {
      const token = process.argv[3] || '';
      const session = sessionForToken(token);
      if (!session) {
        process.stderr.write('ERROR: verify requires a valid quality-gate token\n');
        process.exitCode = 2;
        return;
      }
      const fingerprint = worktreeFingerprint();
      if (!fingerprint || fingerprint !== readState(session, 'approved')) {
        process.stderr.write('ERROR: current worktree fingerprint is not approved\n');
        process.exitCode = 2;
        return;
      }
      process.stdout.write('VERIFIED quality-gate worktree fingerprint\n');
      return;
    }

    if (mode === 'mark') {
      const token = process.argv[3] || '';
      const session = sessionForToken(token);
      if (!session) {
        process.stderr.write('ERROR: mark requires the quality-gate session token supplied at prompt start\n');
        process.exitCode = 2;
        return;
      }
      const fingerprint = worktreeFingerprint();
      if (fingerprint === undefined) {
        process.stdout.write('SKIP quality-gate mark: Git worktree unavailable\n');
        return;
      }
      if (fingerprint === null) {
        process.stderr.write('ERROR: cannot identify the Git worktree\n');
        process.exitCode = 2;
        return;
      }
      writeState(session, 'approved', fingerprint);
      process.stdout.write('MARKED quality-gate worktree fingerprint\n');
      return;
    }

    const raw = await readStdin();
    let data;
    try { data = JSON.parse(raw); } catch { return; }
    const session = typeof data.session_id === 'string' ? data.session_id.trim() : '';
    if (!session) return;

    if (mode === 'baseline') {
      const fingerprint = worktreeFingerprint();
      if (fingerprint === undefined) return;
      if (fingerprint === null) {
        process.stderr.write('quality-gate baseline could not fingerprint this Git worktree\n');
        return;
      }
      stampCurrentSession(session);
      const previous = readState(session, 'baseline');
      // A follow-up user message can arrive while implementation is still in progress. Do not let
      // that message silently redefine unapproved work as the new clean baseline. Re-baseline only
      // when the prior state was unchanged or already approved.
      if (!previous || fingerprint === previous || fingerprint === readState(session, 'approved')) {
        writeState(session, 'baseline', fingerprint);
      }
      // Even when preserving an older baseline, refresh this session's ownership heartbeat and
      // re-inject its token. Follow-up prompts and compaction must not make the eventual mark
      // impossible or silently convert in-progress work into a clean baseline.
      claimOwner(session);
      emitSessionToken(session);
      return;
    }

    if (mode !== 'hook') return;
    if (data.stop_hook_active === true) {
      releaseOwner(session);
      return;
    }
    const current = worktreeFingerprint();
    if (current === undefined) return;
    if (current === null) {
      process.stdout.write(JSON.stringify({
        decision: 'block',
        reason: 'QUALITY_GATE_ERROR: fingerprint failed; inspect the hook error before completion.',
      }));
      return;
    }
    const baseline = readState(session, 'baseline');
    if (!baseline || current === baseline || current === readState(session, 'approved')) {
      releaseOwner(session);
      return;
    }
    const owner = claimOwner(session);
    if (owner !== session) {
      process.stdout.write(JSON.stringify({
        decision: 'block',
        reason: 'QUALITY_GATE_BUSY: another session owns this worktree; retry quality-gate afterward.',
      }));
      return;
    }
    process.stdout.write(JSON.stringify({
      decision: 'block',
      reason: 'QUALITY_GATE_REQUIRED: run quality-gate for the current diff before completion.',
    }));
  } catch (error) {
    process.stderr.write(`quality-gate state error: ${error && error.message}\n`);
    if (mode === 'hook') {
      process.stdout.write(JSON.stringify({
        decision: 'block',
        reason: 'QUALITY_GATE_ERROR: state tracking failed; inspect the hook error before completion.',
      }));
    }
  }
})();
