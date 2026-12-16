#!/usr/bin/env node
// Route compact Active Lesson checks into preflight/gate without putting the whole index or
// incident reports in the main model context. Node built-ins only; Linux/macOS/Windows compatible.

'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const [mode, token, ...rawArgs] = process.argv.slice(2);
const root = process.env.CLAUDE_PROJECT_DIR && process.env.CLAUDE_PROJECT_DIR.trim()
  ? process.env.CLAUDE_PROJECT_DIR
  : process.cwd();
const lessonsPath = path.join(root, 'knowledge', 'ACTIVE_LESSONS.md');
const cacheDir = path.join(root, '.claude', '.cache', 'agents', 'quality-gate');
const cachePath = /^[a-f0-9]{32}$/.test(token || '')
  ? path.join(cacheDir, `${token}.preflight.json`)
  : '';
const MAX_LESSONS = 3;
const DEFAULT_FORK_BYTES = 50 * 1024;
const configuredForkBytes = Number(process.env.CLAUDE_QUALITY_GATE_FORK_BYTES);
const FORK_BYTES = Number.isSafeInteger(configuredForkBytes) && configuredForkBytes >= 1024
  ? configuredForkBytes
  : DEFAULT_FORK_BYTES;

function fail(message) {
  process.stderr.write(`ERROR: ${message}\n`);
  process.exit(2);
}

function normalizePath(value) {
  return String(value || '').trim().replace(/\\/g, '/').replace(/\/{2,}/g, '/').replace(/^\.\//, '');
}

function parseList(value) {
  return String(value || '').split(',').map(normalizePath).filter(Boolean);
}

function options(args) {
  const result = { paths: [], terms: [] };
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === '--paths' && index + 1 < args.length) {
      result.paths.push(...parseList(args[++index]));
    } else if (args[index] === '--terms' && index + 1 < args.length) {
      result.terms.push(...parseList(args[++index]).map((value) => value.toLowerCase()));
    } else {
      fail(`unknown or incomplete argument: ${args[index]}`);
    }
  }
  result.paths = [...new Set(result.paths)];
  result.terms = [...new Set(result.terms)];
  return result;
}

function readLessonsBody() {
  try { return fs.readFileSync(lessonsPath, 'utf8').replace(/^\uFEFF/, ''); } catch { return ''; }
}

function bodyHash(body) {
  return crypto.createHash('sha256').update(body).digest('hex');
}

function parseLessons(body) {
  const lessons = [];
  const marker = /<!-- lesson:([a-z0-9-]+):start -->([\s\S]*?)<!-- lesson:\1:end -->/g;
  for (const match of body.matchAll(marker)) {
    const block = match[2];
    const heading = /^- \[(INC-\d{8}-\d{3}): (.*)\]\(\.\/([^\n)]+)\)$/m.exec(block);
    if (!heading) continue;
    const reportRelative = normalizePath(heading[3]);
    if (!reportRelative || reportRelative.startsWith('../') || path.isAbsolute(reportRelative)) continue;
    const fields = {};
    for (const line of block.split(/\r?\n/)) {
      const field = /^\s+- ([A-Za-z ]+):\s*(.*)$/.exec(line);
      if (field) fields[field[1].trim().toLowerCase().replace(/ /g, '_')] = field[2].trim();
    }
    const recurrence = Number(fields.recurrence || 1);
    const level = Number(fields.prevention_level || 1);
    const parsedRelatedPaths = parseList(fields.related_paths);
    const relatedPaths = parsedRelatedPaths.length === 0
      || parsedRelatedPaths.every((value) => /^(?:n\/?a|-|none)$/i.test(value))
      ? ['*']
      : parsedRelatedPaths;
    lessons.push({
      key: match[1],
      id: heading[1],
      title: heading[2],
      report: `knowledge/${reportRelative}`,
      severity: fields.severity || 'medium',
      relatedPaths,
      applies: fields.applies || '',
      lesson: fields.lesson || '',
      preflight: fields.preflight || '',
      gate: fields.gate || '',
      detection: fields.detection || '',
      recurrence: Number.isSafeInteger(recurrence) && recurrence > 0 ? recurrence : 1,
      level: Number.isSafeInteger(level) && level > 0 ? level : 1,
      promotionCondition: fields.promotion_condition || '',
      promotionCandidate: fields.promotion_candidate || '',
    });
  }
  return lessons;
}

function regexEscape(value) {
  return value.replace(/[|\\{}()[\]^$+?.]/g, '\\$&');
}

function globRegex(pattern) {
  let source = '';
  const normalized = normalizePath(pattern);
  for (let index = 0; index < normalized.length; index += 1) {
    const char = normalized[index];
    if (char === '*' && normalized[index + 1] === '*') {
      source += '.*';
      index += 1;
    } else if (char === '*') source += '[^/]*';
    else if (char === '?') source += '[^/]';
    else source += regexEscape(char);
  }
  return new RegExp(`^${source}(?:/.*)?$`, 'i');
}

function staticPrefix(pattern) {
  return normalizePath(pattern).split(/[*?[]/, 1)[0].replace(/\/$/, '');
}

function pathsOverlap(left, right) {
  const a = normalizePath(left);
  const b = normalizePath(right);
  if (!a || !b) return false;
  if (globRegex(a).test(b) || globRegex(b).test(a)) return true;
  const pa = staticPrefix(a);
  const pb = staticPrefix(b);
  return Boolean(pa && pb && (pa.startsWith(`${pb}/`) || pb.startsWith(`${pa}/`) || pa === pb));
}

function pathMatchesLesson(candidate, lesson) {
  return lesson.relatedPaths.some((pattern) => pathsOverlap(candidate, pattern));
}

function isGlobalLesson(lesson) {
  return lesson.relatedPaths.some((pattern) => pattern === '*' || pattern === '**');
}

function scoreLesson(lesson, paths, terms) {
  let score = 0;
  const matchedPaths = paths.filter((candidate) => pathMatchesLesson(candidate, lesson)).length;
  if (matchedPaths > 0) {
    // A global lesson is relevant, but must not gain one full path score per changed file and
    // crowd a narrowly applicable lesson out of the compact three-lesson budget.
    score += isGlobalLesson(lesson) ? 4 : 10 + Math.min(matchedPaths - 1, 3);
  }
  const haystack = [lesson.id, lesson.key, lesson.title, lesson.applies, lesson.lesson,
    lesson.preflight, lesson.gate, lesson.detection, ...lesson.relatedPaths].join('\n').toLowerCase();
  for (const term of terms) if (term && haystack.includes(term)) score += 2;
  if (isGlobalLesson(lesson)) score += 1;
  return score;
}

function detailRequired(lesson) {
  return lesson.severity === 'critical' || lesson.recurrence >= 2;
}

function selectLessons(lessons, paths, terms) {
  const severity = { critical: 4, high: 3, medium: 2, low: 1 };
  const ranked = lessons.map((lesson) => ({ ...lesson, score: scoreLesson(lesson, paths, terms) }))
    .filter((lesson) => lesson.score > 0)
    .sort((left, right) => right.score - left.score
      || (severity[right.severity] || 0) - (severity[left.severity] || 0)
      || right.recurrence - left.recurrence
      || left.id.localeCompare(right.id));
  const selected = ranked.slice(0, MAX_LESSONS);
  const bestSpecific = ranked.find((lesson) => !isGlobalLesson(lesson)
    && paths.some((candidate) => pathMatchesLesson(candidate, lesson)));
  if (bestSpecific && !selected.some((lesson) => lesson.id === bestSpecific.id)) {
    selected[selected.length - 1] = bestSpecific;
  }
  return selected;
}

function mkdirp(dir) {
  const target = path.resolve(dir);
  if (fs.existsSync(target)) return;
  const parent = path.dirname(target);
  if (parent !== target && !fs.existsSync(parent)) mkdirp(parent);
  try { fs.mkdirSync(target); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
}

function writeCache(value) {
  if (!cachePath) return;
  mkdirp(cacheDir);
  const temporary = `${cachePath}.${process.pid}.${crypto.randomBytes(6).toString('hex')}.tmp`;
  try {
    fs.writeFileSync(temporary, `${JSON.stringify(value)}\n`, { flag: 'wx' });
    fs.renameSync(temporary, cachePath);
  } finally {
    try { fs.rmSync(temporary, { force: true }); } catch { /* already renamed */ }
  }
}

function readCache() {
  try {
    const parsed = JSON.parse(fs.readFileSync(cachePath, 'utf8'));
    return parsed && parsed.version === 1 ? parsed : null;
  } catch { return null; }
}

function emitLesson(lesson) {
  process.stdout.write(`LESSON ${lesson.id} key=${lesson.key} severity=${lesson.severity} recurrence=${lesson.recurrence} level=${lesson.level}\n`);
  process.stdout.write(`REPORT ${lesson.report}\n`);
  process.stdout.write(`PREFLIGHT ${lesson.preflight}\n`);
  process.stdout.write(`GATE ${lesson.gate}\n`);
  process.stdout.write(`DETECTION ${lesson.detection}\n`);
  if (lesson.recurrence >= 2 && lesson.level < 3 && lesson.promotionCandidate) {
    process.stdout.write(`PROMOTION ${lesson.promotionCandidate}\n`);
  }
  process.stdout.write(`DETAIL_REQUIRED ${detailRequired(lesson) ? 'yes' : 'no'}\n`);
}

function git(args, maxBuffer = 16 * 1024 * 1024) {
  return spawnSync('git', args, {
    cwd: root,
    encoding: null,
    maxBuffer,
    windowsHide: true,
    env: { ...process.env, LC_ALL: 'C', LANGUAGE: '' },
  });
}

function changedPaths() {
  const pathspec = ['--', '.', ':(exclude).claude/.cache/**', ':(exclude)knowledge/**'];
  const head = git(['rev-parse', '--verify', 'HEAD']);
  const trackedResults = head.status === 0
    ? [git(['diff', '--no-renames', '--name-only', '-z', 'HEAD', ...pathspec])]
    : [
      git(['diff', '--no-renames', '--name-only', '-z', ...pathspec]),
      git(['diff', '--cached', '--no-renames', '--name-only', '-z', ...pathspec]),
    ];
  if (trackedResults.some((result) => result.status !== 0)) return null;
  const untracked = git(['ls-files', '--others', '--exclude-standard', '-z', ...pathspec]);
  if (untracked.status !== 0) return null;
  return [...new Set([...trackedResults.map((result) => result.stdout), untracked.stdout]
    .map((buffer) => buffer.toString('utf8').split('\0').filter(Boolean))
    .flat()
    .map(normalizePath))].sort();
}

function estimatedDiffBytes(paths) {
  const pathspec = ['--', '.', ':(exclude).claude/.cache/**', ':(exclude)knowledge/**'];
  const head = git(['rev-parse', '--verify', 'HEAD']);
  const trackedResults = head.status === 0
    ? [git(['diff', '--no-renames', '--numstat', 'HEAD', ...pathspec], 1024 * 1024)]
    : [
      git(['diff', '--no-renames', '--numstat', ...pathspec], 1024 * 1024),
      git(['diff', '--cached', '--no-renames', '--numstat', ...pathspec], 1024 * 1024),
    ];
  if (trackedResults.some((result) => result.status !== 0)) return FORK_BYTES + 1;
  let total = 0;
  for (const result of trackedResults) {
    for (const line of result.stdout.toString('utf8').split(/\r?\n/).filter(Boolean)) {
      const [added, deleted] = line.split('\t', 2);
      if (/^\d+$/.test(added) && /^\d+$/.test(deleted)) total += (Number(added) + Number(deleted)) * 80;
      else total += FORK_BYTES;
    }
  }
  const trackedSet = new Set(git(['ls-files', '-z']).stdout.toString('utf8').split('\0').filter(Boolean));
  for (const relative of paths) {
    if (trackedSet.has(relative)) continue;
    try { total += Number(fs.lstatSync(path.join(root, relative)).size); } catch { /* disappeared */ }
  }
  return total;
}

function emitPreflight(parsedOptions) {
  const body = readLessonsBody();
  const selected = selectLessons(parseLessons(body), parsedOptions.paths, parsedOptions.terms);
  writeCache({
    version: 1,
    activeHash: bodyHash(body),
    plannedPaths: parsedOptions.paths,
    terms: parsedOptions.terms,
    lessons: selected,
  });
  process.stdout.write(`PREFLIGHT_CONTEXT lessons=${selected.length}\n`);
  if (selected.length === 0) process.stdout.write('NO_RELEVANT_LESSONS\n');
  for (const lesson of selected) emitLesson(lesson);
}

function mergeLessons(left, right) {
  const merged = new Map();
  for (const lesson of [...left, ...right]) if (!merged.has(lesson.key)) merged.set(lesson.key, lesson);
  return [...merged.values()].sort((a, b) => Number(detailRequired(b)) - Number(detailRequired(a))
    || (b.score || 0) - (a.score || 0)
    || a.id.localeCompare(b.id)).slice(0, MAX_LESSONS);
}

function emitGate() {
  const paths = changedPaths();
  if (paths === null) fail('cannot identify changed Git paths');
  const body = readLessonsBody();
  const hash = bodyHash(body);
  const cached = readCache();
  const planned = cached ? cached.plannedPaths : [];
  const newPaths = paths.filter((candidate) => !planned.some((pattern) => pathsOverlap(candidate, pattern)));
  const reusable = Boolean(cached && cached.activeHash === hash && newPaths.length === 0);
  let selected;
  if (reusable) selected = cached.lessons;
  else {
    const routed = selectLessons(parseLessons(body), paths, cached ? cached.terms : []);
    selected = cached && cached.activeHash === hash ? mergeLessons(cached.lessons, routed) : routed;
    writeCache({
      version: 1,
      activeHash: hash,
      plannedPaths: [...new Set([...planned, ...paths])],
      terms: cached ? cached.terms : [],
      lessons: selected,
    });
  }
  const diffBytes = estimatedDiffBytes(paths);
  const recommendFork = diffBytes >= FORK_BYTES || paths.length > 20 || selected.some(detailRequired);
  process.stdout.write(`GATE_CONTEXT lessons=${selected.length} changed=${paths.length} diff_estimate_bytes=${diffBytes}\n`);
  process.stdout.write(`CACHE_REUSED ${reusable ? 'yes' : 'no'}\n`);
  process.stdout.write(`RECOMMEND_FORK ${recommendFork ? 'yes' : 'no'}\n`);
  for (const relative of paths.slice(0, 20)) process.stdout.write(`CHANGED ${relative}\n`);
  if (paths.length > 20) process.stdout.write(`CHANGED_MORE ${paths.length - 20}\n`);
  if (selected.length === 0) process.stdout.write('NO_RELEVANT_LESSONS\n');
  for (const lesson of selected) emitLesson(lesson);
}

if (mode === 'preflight' && (token === '-' || cachePath)) emitPreflight(options(rawArgs));
else if (mode === 'gate') {
  if (!cachePath) fail('gate mode requires a 32-character quality-gate token');
  if (rawArgs.length > 0) fail('gate mode takes no additional arguments');
  emitGate();
} else fail('mode must be preflight or gate');
