#!/usr/bin/env node
//
// search-knowledge.cjs
//   Search the project's knowledge/ folder for past trouble reports relevant to the
//   current trouble, and print a ranked list of candidate files to stdout.
//
//   Ranking: each search term is matched case-insensitively (fixed string) against every
//   knowledge file; a file's score is the number of *distinct* terms it matches (higher =
//   better), tie-broken by total line-match count. Files matching zero terms are omitted.
//
// Usage:
//   node search-knowledge.cjs "<term1>" ["<term2>" ...] [--root <project-root>]
//     <termN>          : search terms (error type / tech / library / keyword). At least 1.
//     --root <path>    : project root (defaults to current directory)
//
// Output (one block per matching file, best first):
//   SCORE=<distinct-terms>/<total-terms>  HITS=<total-matches>  LESSON_KEY=<key|N/A>  knowledge/<file>.md
//     <matched term> | <first matching line, trimmed>
//     ...
//
// Exit codes:
//   0  matches found (or no knowledge dir / no matches — see stderr note)
//   2  usage error (no terms given)
//
// Runs identically on Linux / macOS / Windows. Node built-ins only, no dependencies
// (no grep / sed). .cjs so it stays CommonJS even under a package.json with "type": "module".

const fs = require('fs');
const path = require('path');

let root = process.cwd();
const terms = [];

// Parse args (support --root anywhere)
const argv = process.argv.slice(2);
for (let i = 0; i < argv.length; i += 1) {
  if (argv[i] === '--root') {
    if (i + 1 < argv.length) {
      root = argv[i + 1];
    }
    i += 1;
  } else {
    terms.push(argv[i]);
  }
}

if (terms.length === 0) {
  process.stderr.write(
    'ERROR: at least one search term is required. usage: search-knowledge.cjs <term> [<term> ...] [--root <path>]\n'
  );
  process.exit(2);
}

const kdir = path.join(root, 'knowledge');

if (!fs.existsSync(kdir) || !fs.statSync(kdir).isDirectory()) {
  process.stderr.write(
    `NO_KNOWLEDGE_DIR: ${kdir} does not exist yet (nothing saved). Proceed without past knowledge.\n`
  );
  process.exit(0);
}

// dirent.isFile() はシンボリックリンクに false を返し、リンクされた knowledge
// ファイルが不可視になるため、リンクを辿る statSync で判定する。リンク切れは
// statSync が投げるので自然に除外される。
const files = fs
  .readdirSync(kdir)
  .filter((name) => {
    if (!name.endsWith('.md')) return false;
    try {
      return fs.statSync(path.join(kdir, name)).isFile();
    } catch {
      return false;
    }
  })
  .sort();

if (files.length === 0) {
  process.stderr.write(
    `NO_KNOWLEDGE_FILES: ${kdir} has no .md files yet. Proceed without past knowledge.\n`
  );
  process.exit(0);
}

const totalTerms = terms.length;
const results = [];

for (const base of files) {
  // Skip meta docs that aren't trouble reports (indexes / folder readme).
  if (base === 'INDEX.md' || base === 'ACTIVE_LESSONS.md' || base === 'README.md') continue;

  let content;
  try {
    content = fs.readFileSync(path.join(kdir, base), 'utf8');
  } catch {
    continue;
  }

  // Strip a UTF-8 BOM and normalize CRLF so line matching is identical on all platforms.
  const lines = content.replace(/^﻿/, '').split(/\r?\n/);
  if (lines.length === 0) continue;
  const frontmatter = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(content.replace(/^﻿/, ''));
  const lessonKeyMatch = frontmatter && /^lesson_key:\s*["']?([^"'\s#]+)["']?(?:\s+#.*)?$/m.exec(frontmatter[1]);
  const lessonKey = lessonKeyMatch ? lessonKeyMatch[1] : 'N/A';

  let distinct = 0;
  let total = 0;
  let detail = '';

  for (const term of terms) {
    // Count lines containing this term (case-insensitive, fixed-string) — like grep -icF.
    const needle = term.toLowerCase();
    const matched = lines.filter((l) => l.toLowerCase().includes(needle));
    if (matched.length > 0) {
      distinct += 1;
      total += matched.length;
      let line = matched[0].trim();
      if (line.length > 120) line = line.slice(0, 120);
      detail += `\n    ${term} | ${line}`;
    }
  }

  if (distinct > 0) {
    results.push({ distinct, total, base, detail, lessonKey });
  }
}

if (results.length === 0) {
  process.stderr.write(
    'NO_MATCH: no knowledge file matched the given terms. Proceed without past knowledge (consider saving this one afterward).\n'
  );
  process.exit(0);
}

// Sort by distinct desc, then total desc, then filename desc.
// ファイル名は日付プレフィクス付きなので、同点時は新しい報告が先に並ぶ
// （旧 `sort -r` は同キー時に行全体を逆順比較しており、その挙動に合わせる）。
results.sort(
  (a, b) =>
    b.distinct - a.distinct ||
    b.total - a.total ||
    (a.base < b.base ? 1 : a.base > b.base ? -1 : 0)
);

let out = '';
for (const r of results) {
  out += `SCORE=${r.distinct}/${totalTerms}  HITS=${r.total}  LESSON_KEY=${r.lessonKey}  knowledge/${r.base}${r.detail}\n`;
}
process.stdout.write(out);
