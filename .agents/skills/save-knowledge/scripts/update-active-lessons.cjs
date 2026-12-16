#!/usr/bin/env node
//
// update-active-lessons.cjs
//   Read lesson metadata from one knowledge report and atomically upsert its compact entry in
//   knowledge/ACTIVE_LESSONS.md. The report path is the only content-bearing argument, avoiding
//   shell quoting problems with Markdown, backticks, or user-provided text.
//
// Usage:
//   node update-active-lessons.cjs <knowledge-report-path> [<project-root>]
//
// Output: OK, UPDATE, REMOVE, SKIP, or STALE followed by knowledge/ACTIVE_LESSONS.md
// Exit codes: 0 success/skip, 2 invalid input/report, 3 lock timeout.

'use strict';

const fs = require('fs');
const path = require('path');

const LOCK_WAIT_MS = 5000;
const LOCK_STALE_MS = 30000;
const SLEEP_BUF = new Int32Array(new SharedArrayBuffer(4));
const sleep = (ms) => { Atomics.wait(SLEEP_BUF, 0, 0, ms); };

const reportArg = process.argv[2] || '';
const root = path.resolve(process.argv[3] || process.cwd());
const kdir = path.join(root, 'knowledge');
const lessonsPath = path.join(kdir, 'ACTIVE_LESSONS.md');
const lockDir = path.join(kdir, '.active-lessons.lock');

const TEMPLATE = [
  '# Active Lessons',
  '',
  'Compact index of lessons that must still influence implementation and completion checks.',
  'Route this file through quality-context.cjs; open reports only when DETAIL_REQUIRED is yes.',
  '',
  '## Entries',
  '',
  'No active lessons have been recorded yet.',
  '',
].join('\n');
const EMPTY_STATE = 'No active lessons have been recorded yet.';

if (!reportArg) {
  process.stderr.write('ERROR: report path is required. usage: update-active-lessons.cjs <report-path> [project-root]\n');
  process.exit(2);
}

const reportPath = path.resolve(root, reportArg);
const relativeReport = path.relative(kdir, reportPath);
if (relativeReport.startsWith('..') || path.isAbsolute(relativeReport) || !relativeReport.endsWith('.md')) {
  process.stderr.write('ERROR: report must be a Markdown file inside knowledge/\n');
  process.exit(2);
}

let report;
try {
  report = fs.readFileSync(reportPath, 'utf8').replace(/^\uFEFF/, '');
} catch (error) {
  process.stderr.write(`ERROR: cannot read report: ${error.message}\n`);
  process.exit(2);
}

const frontmatterMatch = /^---\r?\n([\s\S]*?)\r?\n---/.exec(report);
if (!frontmatterMatch) {
  process.stderr.write('ERROR: report has no YAML frontmatter\n');
  process.exit(2);
}

function parseScalar(raw, name) {
  const value = raw.trim();
  if (value.startsWith('"')) {
    // Parse the leading JSON-compatible YAML string, then allow only whitespace and a YAML
    // comment. This accepts the template form `"active" # active | archived` without treating
    // a `#` inside the quoted value as a comment delimiter.
    const quoted = /^"(?:[^"\\]|\\.)*"/.exec(value);
    if (!quoted) throw new Error(`invalid quoted value: ${name}`);
    const tail = value.slice(quoted[0].length).trim();
    if (tail && !tail.startsWith('#')) throw new Error(`unexpected content after ${name}`);
    try { return JSON.parse(quoted[0]); } catch { throw new Error(`invalid quoted value: ${name}`); }
  }
  return value.replace(/\s+#.*$/, '').trim();
}

function scalar(name, required = true) {
  const re = new RegExp(`^${name}:\\s*(.+?)\\s*$`, 'm');
  const match = re.exec(frontmatterMatch[1]);
  if (!match) {
    if (required) throw new Error(`missing frontmatter field: ${name}`);
    return '';
  }
  return parseScalar(match[1], name);
}

let meta;
try {
  meta = {
    id: scalar('incident_id'),
    key: scalar('lesson_key'),
    status: scalar('lesson_status').toLowerCase(),
    distribution: scalar('distribution', false) || 'project',
    severity: scalar('severity', false) || 'medium',
    title: scalar('title'),
    relatedPaths: scalar('related_paths', false) || 'N/A',
    applies: scalar('applies_when'),
    lesson: scalar('lesson'),
    preflight: scalar('preflight_check'),
    gate: scalar('gate_check'),
    detection: scalar('detection'),
    promotionCondition: scalar('promotion_condition', false) || 'N/A',
    promotionCandidate: scalar('promotion_candidate', false) || 'N/A',
    recurrence: scalar('recurrence_count'),
    level: scalar('prevention_level'),
  };
} catch (error) {
  process.stderr.write(`ERROR: ${error.message}\n`);
  process.exit(2);
}

if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(meta.key)) {
  process.stderr.write('ERROR: lesson_key must be lowercase kebab-case\n');
  process.exit(2);
}
if (!['active', 'archived'].includes(meta.status)) {
  process.stderr.write('ERROR: lesson_status must be active or archived\n');
  process.exit(2);
}
if (!['project', 'source-only'].includes(meta.distribution)) {
  process.stderr.write('ERROR: distribution must be project or source-only\n');
  process.exit(2);
}
if (!['low', 'medium', 'high', 'critical'].includes(meta.severity)) {
  process.stderr.write('ERROR: severity must be low, medium, high, or critical\n');
  process.exit(2);
}
for (const [name, value] of Object.entries(meta)) {
  if (typeof value === 'string' && /[\r\n]/.test(value)) {
    process.stderr.write(`ERROR: ${name} must be a single-line frontmatter value\n`);
    process.exit(2);
  }
}
for (const name of ['title', 'applies', 'lesson', 'preflight', 'gate', 'detection']) {
  if (!meta[name].trim()) {
    process.stderr.write(`ERROR: ${name} must not be empty\n`);
    process.exit(2);
  }
}
if (!/^INC-\d{8}-\d{3}$/.test(meta.id)) {
  process.stderr.write('ERROR: incident_id must match INC-YYYYMMDD-NNN\n');
  process.exit(2);
}

// The human-readable ID is a cross-report identity, so reject collisions instead of relying on
// concurrent recording forks to notice one another while choosing the next sequence number.
for (const name of fs.readdirSync(kdir)) {
  const candidate = path.join(kdir, name);
  if (candidate === reportPath || !name.endsWith('.md')) continue;
  let candidateBody;
  try { candidateBody = fs.readFileSync(candidate, 'utf8').replace(/^\uFEFF/, ''); } catch { continue; }
  const candidateFrontmatter = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(candidateBody);
  if (!candidateFrontmatter) continue;
  const candidateId = /^incident_id:\s*(.+?)\s*$/m.exec(candidateFrontmatter[1]);
  if (!candidateId) continue;
  let parsedId;
  try { parsedId = parseScalar(candidateId[1], 'incident_id'); } catch { continue; }
  if (parsedId === meta.id) {
    process.stderr.write(`ERROR: incident_id ${meta.id} is already used by knowledge/${name}\n`);
    process.exit(2);
  }
}
if (!/^\d+$/.test(meta.recurrence)) {
  process.stderr.write('ERROR: recurrence_count must contain digits only\n');
  process.exit(2);
}
if (!/^\d+$/.test(meta.level)) {
  process.stderr.write('ERROR: prevention_level must contain digits only\n');
  process.exit(2);
}
meta.recurrence = Number(meta.recurrence);
meta.level = Number(meta.level);
if (!Number.isSafeInteger(meta.recurrence) || meta.recurrence < 1) {
  process.stderr.write('ERROR: recurrence_count must be a positive integer\n');
  process.exit(2);
}
if (!Number.isSafeInteger(meta.level) || meta.level < 1 || meta.level > 4) {
  process.stderr.write('ERROR: prevention_level must be an integer from 1 to 4\n');
  process.exit(2);
}

function acquireLock() {
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      fs.mkdirSync(lockDir);
      return true;
    } catch (error) {
      // Only contention is retryable. Permission errors, a non-directory parent, etc. must fail
      // immediately; treating every error as EEXIST can spin forever before reaching the deadline.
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
      sleep(25 + Math.floor(Math.random() * 50));
    }
  }
}

function releaseLock() {
  try { fs.rmSync(lockDir, { recursive: true, force: true }); } catch { /* already gone */ }
}

function finish(code, message) {
  releaseLock();
  if (message) process.stdout.write(message);
  process.exit(code);
}

const startMarker = `<!-- lesson:${meta.key}:start -->`;
const endMarker = `<!-- lesson:${meta.key}:end -->`;
const archiveMarker = `<!-- lesson:${meta.key}:archived recurrence:${meta.recurrence} level:${meta.level} -->`;
const escapeEntryText = (value) => value
  .replace(/&/g, '&amp;')
  .replace(/</g, '&lt;')
  .replace(/>/g, '&gt;')
  .replace(/\\/g, '\\\\')
  .replace(/([\[\]])/g, '\\$1');
const escapedTitle = escapeEntryText(meta.title);
const block = [
  startMarker,
  `- [${meta.id}: ${escapedTitle}](./${relativeReport.replaceAll(path.sep, '/')})`,
  `  - Severity: ${escapeEntryText(meta.severity)}`,
  `  - Related paths: ${escapeEntryText(meta.relatedPaths)}`,
  `  - Applies: ${escapeEntryText(meta.applies)}`,
  `  - Lesson: ${escapeEntryText(meta.lesson)}`,
  `  - Preflight: ${escapeEntryText(meta.preflight)}`,
  `  - Gate: ${escapeEntryText(meta.gate)}`,
  `  - Detection: ${escapeEntryText(meta.detection)}`,
  `  - Recurrence: ${meta.recurrence}`,
  `  - Prevention level: ${meta.level}`,
  `  - Promotion condition: ${escapeEntryText(meta.promotionCondition)}`,
  `  - Promotion candidate: ${escapeEntryText(meta.promotionCandidate)}`,
  endMarker,
].join('\n');

(function mkdirp(dir) {
  const t = path.resolve(dir);
  if (fs.existsSync(t)) return;
  const p = path.dirname(t);
  if (p !== t && !fs.existsSync(p)) mkdirp(p);
  try { fs.mkdirSync(t); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
})(kdir);
let acquired;
let tmpPath = '';
try {
  acquired = acquireLock();
} catch (error) {
  process.stderr.write(`ERROR: cannot acquire knowledge/.active-lessons.lock: ${error.message}\n`);
  process.exit(3);
}
if (!acquired) {
  process.stderr.write(`ERROR: could not acquire knowledge/.active-lessons.lock within ${LOCK_WAIT_MS}ms\n`);
  process.exit(3);
}

try {
  let body;
  try { body = fs.readFileSync(lessonsPath, 'utf8'); } catch { body = TEMPLATE; }

  const start = body.indexOf(startMarker);
  const end = body.indexOf(endMarker);
  const hasBlock = start !== -1 && end !== -1 && end >= start;
  const archivedPattern = new RegExp(`<!-- lesson:${meta.key}:archived recurrence:(\\d+) level:(\\d+) -->`);
  const archivedMatch = archivedPattern.exec(body);
  const hasArchive = Boolean(archivedMatch);
  const oldBlock = hasBlock ? body.slice(start, end + endMarker.length) : '';
  const oldRecurrenceMatch = /^  - Recurrence:\s*(\d+)\s*$/m.exec(oldBlock);
  const oldLevelMatch = /^  - Prevention level:\s*(\d+)\s*$/m.exec(oldBlock);
  const oldRecurrence = oldRecurrenceMatch
    ? Number.parseInt(oldRecurrenceMatch[1], 10)
    : archivedMatch ? Number.parseInt(archivedMatch[1], 10) : 0;
  const oldLevel = oldLevelMatch
    ? Number.parseInt(oldLevelMatch[1], 10)
    : archivedMatch ? Number.parseInt(archivedMatch[2], 10) : 0;
  let next = body;
  let action;

  // Incident order is monotonic. At the same recurrence a delayed fork cannot reduce prevention,
  // but a greater recurrence may lower the actual level because it proves the old control failed.
  // An old archive record must never remove a newer active lesson.
  if ((hasBlock || hasArchive) && (
    meta.recurrence < oldRecurrence
    || (meta.recurrence === oldRecurrence && meta.level < oldLevel)
  )) {
    finish(0, 'STALE knowledge/ACTIVE_LESSONS.md\n');
  }

  if (hasArchive && meta.status === 'active' && meta.recurrence <= oldRecurrence) {
    finish(0, 'STALE knowledge/ACTIVE_LESSONS.md\n');
  }

  if (meta.status === 'archived') {
    if (hasBlock) {
      next = body.slice(0, start) + archiveMarker + body.slice(end + endMarker.length);
      action = 'REMOVE';
    } else if (hasArchive) {
      if (archivedMatch[0] === archiveMarker) finish(0, 'SKIP knowledge/ACTIVE_LESSONS.md\n');
      next = body.slice(0, archivedMatch.index) + archiveMarker
        + body.slice(archivedMatch.index + archivedMatch[0].length);
      action = 'REMOVE';
    } else {
      const lines = body.split(/\r?\n/);
      let at = lines.findIndex((line) => /^##\s+Entries\s*$/.test(line));
      if (at === -1) {
        while (lines.length && lines[lines.length - 1].trim() === '') lines.pop();
        lines.push('', '## Entries', '', archiveMarker, '');
      } else {
        at += 1;
        while (at < lines.length && lines[at].trim() === '') at += 1;
        if (lines[at] === EMPTY_STATE) lines.splice(at, 1);
        lines.splice(at, 0, archiveMarker, '');
      }
      next = lines.join('\n');
      action = 'REMOVE';
    }
  } else if (hasBlock) {
    if (oldBlock === block) finish(0, 'SKIP knowledge/ACTIVE_LESSONS.md\n');
    next = body.slice(0, start) + block + body.slice(end + endMarker.length);
    action = 'UPDATE';
  } else {
    if (hasArchive) body = body.replace(archivedMatch[0], '').replace(/\n{3,}/g, '\n\n');
    const lines = body.split(/\r?\n/);
    let at = lines.findIndex((line) => /^##\s+Entries\s*$/.test(line));
    if (at === -1) {
      while (lines.length && lines[lines.length - 1].trim() === '') lines.pop();
      lines.push('', '## Entries', '', block, '');
    } else {
      at += 1;
      while (at < lines.length && lines[at].trim() === '') at += 1;
      if (lines[at] === EMPTY_STATE) lines.splice(at, 1);
      lines.splice(at, 0, block, '');
    }
    next = lines.join('\n');
    action = 'OK';
  }

  // Tombstones preserve monotonic history but are invisible in rendered Markdown. Keep the visible
  // empty-state accurate when the final active block is archived, and remove it on reactivation.
  let lines = next.split(/\r?\n/).filter((line) => line !== EMPTY_STATE);
  if (!lines.some((line) => /^<!-- lesson:[a-z0-9-]+:start -->$/.test(line))) {
    let at = lines.findIndex((line) => /^##\s+Entries\s*$/.test(line));
    if (at !== -1) {
      at += 1;
      while (at < lines.length && lines[at].trim() === '') at += 1;
      lines.splice(at, 0, EMPTY_STATE, '');
    }
  }
  next = lines.join('\n');
  if (!next.endsWith('\n')) next += '\n';
  tmpPath = path.join(kdir, `.ACTIVE_LESSONS.md.${process.pid}.tmp`);
  fs.writeFileSync(tmpPath, next, 'utf8');
  fs.renameSync(tmpPath, lessonsPath);
  tmpPath = '';
  process.stdout.write(`${action} knowledge/ACTIVE_LESSONS.md\n`);
} finally {
  if (tmpPath) {
    try { fs.rmSync(tmpPath, { force: true }); } catch { /* best-effort cleanup */ }
  }
  releaseLock();
}
