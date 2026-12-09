#!/usr/bin/env node
//
// new-knowledge.cjs
//   Deterministically generate the save path for a knowledge file.
//   - Create knowledge/ under the project root (if absent)
//   - Print a unique path knowledge/YYYY-MM-DD-<slug>.md to stdout (appends -2, -3 ... on collision)
//   - Does NOT touch INDEX (INDEX update is handled by the SKILL.md flow)
//
// Usage:
//   node new-knowledge.cjs "<slug>" [<project-root>]
//     <slug>          : short kebab-case slug for the filename (required)
//     <project-root>  : project root (defaults to current directory)
//
// Output:
//   Relative path of the file to create (one line, forward slashes, LF).
//   The caller Writes to this path.
//
// Runs identically on Linux / macOS / Windows. Node built-ins only, no dependencies.
// .cjs so it stays CommonJS even under a package.json with "type": "module".

const fs = require('fs');
const path = require('path');

const slug = process.argv[2] || '';
const root = process.argv[3] || process.cwd();

if (!slug) {
  process.stderr.write('ERROR: slug is required. usage: new-knowledge.cjs <slug> [project-root]\n');
  process.exit(2);
}

// Sanitize slug: lowercase, non-alnum -> hyphen, collapse repeats, trim leading/trailing hyphens
let safeSlug = slug
  .toLowerCase()
  .replace(/[^a-z0-9]+/g, '-')
  .replace(/-+/g, '-')
  .replace(/^-|-$/g, '');

if (!safeSlug) {
  safeSlug = 'knowledge';
}

// Local date as YYYY-MM-DD (toISOString would use UTC and can be off by a day)
const now = new Date();
const date = [
  now.getFullYear(),
  String(now.getMonth() + 1).padStart(2, '0'),
  String(now.getDate()).padStart(2, '0'),
].join('-');

const kdir = path.join(root, 'knowledge');

(function mkdirp(dir) {
  const t = path.resolve(dir);
  if (fs.existsSync(t)) return;
  const p = path.dirname(t);
  if (p !== t && !fs.existsSync(p)) mkdirp(p);
  try { fs.mkdirSync(t); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
})(kdir);

const base = `${date}-${safeSlug}`;
let target = path.join(kdir, `${base}.md`);

// Avoid filename collisions
if (fs.existsSync(target)) {
  let i = 2;
  while (fs.existsSync(path.join(kdir, `${base}-${i}.md`))) {
    i += 1;
  }
  target = path.join(kdir, `${base}-${i}.md`);
}

// Return a path relative to ROOT (forward slash, LF only)
process.stdout.write(`knowledge/${path.basename(target)}\n`);
