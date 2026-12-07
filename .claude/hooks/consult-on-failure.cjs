#!/usr/bin/env node
// consult-on-failure.cjs  —  PostToolUseFailure / legacy PostToolUse hook (matcher: Bash|PowerShell)
//
//   After a shell command fails, inspect its result. If it looks like a real failure, inject —
//   once per distinct failure pattern in a session — a reminder to search knowledge/ with the
//   `consult-knowledge` skill before investigating from scratch. Repeated retries stay quiet,
//   while a later, unrelated trouble in the same session gets its own reminder.
//
//   This hook only *hints*. Nothing is recorded automatically: writing a report is always the
//   user's call, via the `record-trouble` skill (which branches a session to do the work).
//
//   Detection is two-stage and deliberately conservative, so the hint stays trustworthy:
//
//     stage 1 (did it fail?)      PostToolUseFailure event / legacy explicit failure signal
//     stage 2 (a real trouble?)   a high-precision failure signature in the command OUTPUT
//
//   Stage 1 is what keeps a *successful* command whose output merely happens to contain the
//   word "ERROR" (cat-ing a log, grepping for error strings, printing this very file) from
//   being reported as a trouble. Stage 2 keeps routine non-zero exits — `grep` with no
//   match, `test`, `diff --exit-code` — from counting.
//
//   Pure Node.js — no external dependencies. Always exits 0 (non-blocking).
//
// I/O contract (Claude Code hooks):
//   - current: JSON { hook_event_name:"PostToolUseFailure", error, is_interrupt, ... }
//   - legacy : JSON { hook_event_name:"PostToolUse", tool_response:{...}, ... }
//   - stdout: JSON { hookSpecificOutput: { additionalContext } } -> added to context

'use strict';

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

// High-precision failure signatures (Rust / MSVC linker / Maven / npm / Java / Python / Docker / shell).
const FAIL = /BUILD FAILURE|BUILD FAILED|npm ERR!|Traceback \(most recent call last\)|Exception in thread|\] ERROR|: error:|fatal:|command not found|No such file or directory|Cannot find|ModuleNotFoundError|ImportError|NoClassDefFoundError|ClassNotFoundException|EADDRINUSE|ECONNREFUSED|ENOENT|Connection refused|Port .* (is )?already in use|Permission denied|Tests run:.*Failures: [1-9]|Tests run:.*Errors: [1-9]|panic:|segmentation fault|error\[E\d{4}\]|error: could not compile|error: (?:\d+ targets? failed|test failed)|panicked at|test result: FAILED|fatal error (?:LNK|C)\d+|CommandNotFoundException|^\[fail\] \w+ \(/im;
const CONSULTED_MAX_FILES = 256;
const CONSULTED_MAX_AGE_MS = 30 * 24 * 60 * 60 * 1000;

function readStdin() {
  return new Promise((resolve) => {
    let data = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (chunk) => { data += chunk; });
    process.stdin.on('end', () => resolve(data));
    process.stdin.on('error', () => resolve(data));
  });
}

const str = (v) => (typeof v === 'string' ? v : '');

function pruneConsultedFailures(dir, maxFiles = CONSULTED_MAX_FILES, preserveTarget = '') {
  try {
    const now = Date.now();
    let files = fs.readdirSync(dir).map((name) => {
      const target = path.join(dir, name);
      return { target, mtimeMs: fs.statSync(target).mtimeMs };
    });
    for (const file of files) {
      if (file.target !== preserveTarget && now - file.mtimeMs > CONSULTED_MAX_AGE_MS) {
        try { fs.rmSync(file.target, { force: true }); } catch { /* best effort */ }
      }
    }
    files = files.filter((file) => fs.existsSync(file.target)).sort((a, b) => b.mtimeMs - a.mtimeMs);
    const preserved = preserveTarget && files.some((file) => file.target === preserveTarget);
    const removable = files.filter((file) => file.target !== preserveTarget);
    const removableLimit = Math.max(0, maxFiles - (preserved ? 1 : 0));
    for (const file of removable.slice(removableLimit)) {
      try { fs.rmSync(file.target, { force: true }); } catch { /* best effort */ }
    }
  } catch { /* cache maintenance must never block the hook */ }
}

function normalizeFailureText(value) {
  return str(value)
    .replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, '') // ANSI escape sequences
    .toLowerCase()
    .replace(/\b[0-9a-f]{8}-[0-9a-f-]{27,}\b/gi, '<uuid>')
    .replace(/\b0x[0-9a-f]+\b/gi, '<hex>')
    .replace(/\b\d{4}-\d{2}-\d{2}[t ]\d{2}:\d{2}:\d{2}(?:\.\d+)?z?\b/gi, '<time>')
    .replace(/\b\d+(?:\.\d+)?\s*(?:ms|msec|seconds?|secs?|minutes?|mins?)\b/gi, '<duration>')
    .replace(/:\d+(?::\d+)?\b/g, ':<n>') // ports and source line/column numbers
    .replace(/\b\d+\b/g, '<n>')
    .replace(/\s+/g, ' ')
    .trim();
}

// Use the command plus stable diagnostic lines. The error vocabulary distinguishes broad
// categories, while the final output lines retain useful detail for generic wrappers such as
// "BUILD FAILURE" and "Traceback". Volatile IDs, timestamps, ports, and line numbers are
// normalized so a retry of the same trouble does not create another reminder.
function failureFingerprint(command, output) {
  const lines = str(output).split(/\r?\n/).map((line) => line.trim()).filter((line) => (
    line && !/^exit\s+(?:code|status)\s+\d+$/i.test(line)
  ));
  const matching = lines.filter((line) => FAIL.test(line));
  const selected = [...matching.slice(0, 4), ...matching.slice(-4), ...lines.slice(-3)];
  const normalized = [];
  const seen = new Set();
  for (const line of selected) {
    const value = normalizeFailureText(line);
    if (value && !seen.has(value)) {
      seen.add(value);
      normalized.push(value);
    }
  }
  const material = [normalizeFailureText(command), ...normalized].join('\n');
  return crypto.createHash('sha256').update(material).digest('hex');
}

// Atomic create prevents two concurrent hook calls for the same failure from both nudging.
// Cache write failures are fail-open: missing a de-duplication marker is preferable to missing
// a genuinely new trouble.
function claimConsultedFailure(target) {
  if (!target) return true;
  try {
    fs.writeFileSync(target, '', { flag: 'wx' });
    return true;
  } catch (error) {
    return !(error && error.code === 'EEXIST');
  }
}

// Stage 1: normalize tool_response and decide whether the command actually failed.
// Returns the combined output text, or null when it did not fail (or was interrupted).
function inspectResponse(resp) {
  let stdout = '';
  let stderr = '';
  let errText = '';
  let explicit = false;

  if (typeof resp === 'string') {
    errText = resp;
  } else if (resp && typeof resp === 'object') {
    if (resp.interrupted === true) return null; // user-cancelled: not a trouble
    stdout = str(resp.stdout);
    stderr = str(resp.stderr);
    errText = [str(resp.error), str(resp.message), str(resp.content)].join('\n');
    if (resp.is_error === true || resp.isError === true) explicit = true;
    for (const key of ['exit_code', 'exitCode', 'returnCode', 'code', 'status']) {
      const v = resp[key];
      if (typeof v === 'number' && v !== 0) explicit = true;
    }
  } else {
    return null;
  }

  // Claude Code renders a failed Bash call with an "Exit code N" line.
  if (/exit\s+(code|status)\s+[1-9]/i.test(errText)) explicit = true;

  // stderr alone is a weak signal (git and many CLIs log progress there), so it counts
  // only when the stderr text itself carries a failure signature.
  const failed = explicit || (stderr.trim() !== '' && FAIL.test(stderr));
  if (!failed) return null;

  return [stdout, stderr, errText].join('\n');
}

// Current Claude Code sends command failures through PostToolUseFailure with top-level `error`
// and `is_interrupt` fields. Older releases exposed non-zero Bash results through PostToolUse's
// `tool_response`. Keep both paths so an installer upgrade does not create a version cliff.
function inspectPayload(data) {
  if (str(data && data.hook_event_name) === 'PostToolUseFailure') {
    if (data.is_interrupt === true) return null;
    const error = str(data.error);
    return error.trim() ? error : null;
  }
  return inspectResponse(data && data.tool_response);
}

(async () => {
  try {
    // Inside a knowledge-recording fork: stay completely silent (no markers, no nudges).
    if (process.env.CLAUDE_KNOWLEDGE_FORK === '1' || process.env.CLAUDE_QUALITY_GATE_FORK === '1') return;

    const raw = await readStdin();
    if (!raw || !raw.trim()) return;

    let data;
    try { data = JSON.parse(raw); } catch { return; }

    const output = inspectPayload(data);
    if (output === null) return;

    // Stage 2: require a real trouble signature in the output (not in the payload at large).
    if (!FAIL.test(output)) return;

    const session = str(data.session_id);
    const root = process.env.CLAUDE_PROJECT_DIR && process.env.CLAUDE_PROJECT_DIR.trim()
      ? process.env.CLAUDE_PROJECT_DIR
      : process.cwd();
    const cache = path.join(root, '.claude', '.cache', 'knowledge');
    fs.mkdirSync(cache, { recursive: true });

    // Nudge once per normalized failure pattern in this session. This suppresses repeated
    // retries without hiding a different trouble that happens later in the same session.
    const consultedDir = path.join(cache, 'consulted-failures');
    const sessionKey = session.trim()
      ? crypto.createHash('sha256').update(session).digest('hex')
      : '';
    const failureKey = failureFingerprint(
      data.tool_input && data.tool_input.command,
      output,
    );
    const consulted = sessionKey ? path.join(consultedDir, `${sessionKey}-${failureKey}`) : '';
    if (consulted) {
      fs.mkdirSync(consultedDir, { recursive: true });
    }
    const already = consulted && fs.existsSync(consulted);
    if (already) pruneConsultedFailures(consultedDir, CONSULTED_MAX_FILES, consulted);

    if (!already) {
      if (consulted) {
        pruneConsultedFailures(consultedDir, CONSULTED_MAX_FILES - 1);
      }
      if (claimConsultedFailure(consulted)) {
        if (consulted && fs.existsSync(consulted)) {
          pruneConsultedFailures(consultedDir, CONSULTED_MAX_FILES, consulted);
        }
        const msg = 'Command failure: use **consult-knowledge** before investigating. When a new trouble is resolved, offer **record-trouble**; never record inline.';
        const hookEventName = str(data.hook_event_name) === 'PostToolUseFailure'
          ? 'PostToolUseFailure'
          : 'PostToolUse';
        const out = { hookSpecificOutput: { hookEventName, additionalContext: msg } };
        process.stdout.write(JSON.stringify(out));
      }
    }
  } catch {
    // Never block on hook failure.
  }
})();
