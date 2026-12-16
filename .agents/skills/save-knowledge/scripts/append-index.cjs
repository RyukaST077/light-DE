#!/usr/bin/env node
//
// append-index.cjs
//   Atomically insert one entry line at the top of knowledge/INDEX.md.
//
//   Why a script instead of an Edit: a knowledge report may now be written by a forked
//   background session while the main session is also working in this repo. Two concurrent
//   read-modify-writes on INDEX.md would silently lose one entry. This does the whole
//   read-modify-write under a lock, and writes via a temp file + rename (atomic swap).
//
// Usage:
//   node append-index.cjs "<entry-line>" [<project-root>]
//     <entry-line>    : the full markdown bullet, e.g.
//                       "- [2026-08-07] [Title](./2026-08-07-slug.md) — `config` / tags: a, b"
//     <project-root>  : project root (defaults to current directory)
//
// Output (stdout, one line):
//   OK <relative-index-path>        entry inserted
//   SKIP <relative-index-path>      that report is already indexed (idempotent re-run)
//
// Exit codes: 0 success/skip, 2 bad usage, 3 could not acquire the lock.
//
// Runs identically on Linux / macOS / Windows. Node built-ins only, no dependencies.
// .cjs so it stays CommonJS even under a package.json with "type": "module".

'use strict';

const fs = require('fs');
const path = require('path');

const LOCK_WAIT_MS = 5000;   // how long to wait for a competing writer
const LOCK_STALE_MS = 30000; // a lock older than this is considered abandoned

const TEMPLATE = [
  '# Knowledge Index',
  '',
  'Index of development troubles and resolutions (newest first).',
  'Search: `grep -ri "<keyword>" knowledge/`',
  '',
  '## Entries',
  '',
].join('\n');

const line = (process.argv[2] || '').trim();
const root = process.argv[3] || process.cwd();

if (!line) {
  process.stderr.write('ERROR: entry line is required. usage: append-index.cjs <entry-line> [project-root]\n');
  process.exit(2);
}

const kdir = path.join(root, 'knowledge');
const indexPath = path.join(kdir, 'INDEX.md');
const lockDir = path.join(kdir, '.index.lock');

// Blocking sleep without dependencies (a spin loop would burn a core per waiting writer).
const SLEEP_BUF = new Int32Array(new SharedArrayBuffer(4));
const sleep = (ms) => { Atomics.wait(SLEEP_BUF, 0, 0, ms); };

// Retry an atomic mkdir until the deadline. mkdir is the test-and-set.
function acquireLock() {
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      fs.mkdirSync(lockDir);
      return true;
    } catch (error) {
      if (!error || error.code !== 'EEXIST') throw error;
      try {
        if (Date.now() - fs.statSync(lockDir).mtimeMs > LOCK_STALE_MS) {
          fs.rmSync(lockDir, { recursive: true, force: true });
          continue;
        }
      } catch (statError) {
        if (statError && statError.code === 'ENOENT') continue;
        throw statError;
      }
      if (Date.now() > deadline) return false;
      sleep(25 + Math.floor(Math.random() * 50)); // jitter so writers don't sync up
    }
  }
}

function releaseLock() {
  try { fs.rmSync(lockDir, { recursive: true, force: true }); } catch { /* already gone */ }
}

// process.exit() skips `finally`, so every exit path must release the lock explicitly.
function finish(code, message) {
  releaseLock();
  if (message) process.stdout.write(message);
  process.exit(code);
}

(function mkdirp(dir) {
  const t = path.resolve(dir);
  if (fs.existsSync(t)) return;
  const p = path.dirname(t);
  if (p !== t && !fs.existsSync(p)) mkdirp(p);
  try { fs.mkdirSync(t); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
})(kdir);

let acquired;
try {
  acquired = acquireLock();
} catch (error) {
  process.stderr.write(`ERROR: cannot acquire ${path.relative(root, lockDir)}: ${error.message}\n`);
  process.exit(3);
}
if (!acquired) {
  process.stderr.write(`ERROR: could not acquire ${path.relative(root, lockDir)} within ${LOCK_WAIT_MS}ms\n`);
  process.exit(3);
}

let tmpPath = '';
try {
  let body;
  try {
    body = fs.readFileSync(indexPath, 'utf8');
  } catch {
    body = TEMPLATE;
  }

  // Idempotency: if this report is already linked, do nothing.
  const linked = /\]\(\.\/([^)]+)\)/.exec(line);
  if (linked && body.includes(`](./${linked[1]})`)) {
    finish(0, 'SKIP knowledge/INDEX.md\n');
  }

  const lines = body.split(/\r?\n/);
  let at = lines.findIndex((l) => /^##\s+Entries\s*$/.test(l));

  if (at === -1) {
    // No Entries section (hand-edited or unexpected shape): append one at the end.
    while (lines.length && lines[lines.length - 1].trim() === '') lines.pop();
    lines.push('', '## Entries', '', line, '');
  } else {
    at += 1;
    // Skip the blank line(s) right after the heading so the newest entry lands first.
    while (at < lines.length && lines[at].trim() === '') at += 1;
    lines.splice(at, 0, line);
    if (at + 1 < lines.length && lines[at + 1].trim() !== '' && !lines[at + 1].startsWith('- ')) {
      lines.splice(at + 1, 0, '');
    }
  }

  let out = lines.join('\n');
  if (!out.endsWith('\n')) out += '\n';

  // Atomic swap: never leave a half-written INDEX behind.
  tmpPath = path.join(kdir, `.INDEX.md.${process.pid}.tmp`);
  fs.writeFileSync(tmpPath, out, 'utf8');
  fs.renameSync(tmpPath, indexPath);
  tmpPath = '';

  process.stdout.write('OK knowledge/INDEX.md\n');
} finally {
  if (tmpPath) {
    try { fs.rmSync(tmpPath, { force: true }); } catch { /* best-effort cleanup */ }
  }
  releaseLock();
}
