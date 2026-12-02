#!/usr/bin/env node
// consult-on-prompt.js  —  UserPromptSubmit hook (cross-platform Node port)
//
//   Two jobs, both cheap and non-blocking:
//     1. Stamp the live session id, so a manual `record-trouble` can branch THIS session
//        (`claude --resume <id> --fork-session`) without having to guess which one it is.
//     2. When the user's message looks like a development-trouble report, inject a one-line
//        reminder so Claude reaches for the `consult-knowledge` skill BEFORE investigating
//        from scratch. Only adds context (a hint); never blocks the prompt.
//
//   Pure Node.js — no external dependencies. Runs identically on Windows / macOS /
//   Linux because the hook command (`node .claude/hooks/consult-on-prompt.js`) contains
//   no shell-specific syntax. Always exits 0 (non-blocking).
//
// I/O contract (Claude Code hooks):
//   - stdin : JSON with at least { "prompt": "<user text>" }
//   - stdout: JSON { hookSpecificOutput: { additionalContext } } -> added to context

'use strict';

const fs = require('fs');
const path = require('path');

// Record which session is live, for knowledge-fork-launch.cjs to resume. Cheap enough to
// redo on every prompt, and always correct even with several sessions open at once.
function stampSession(sessionId) {
  if (!sessionId || process.env.CLAUDE_KNOWLEDGE_FORK === '1') return;
  try {
    const root = process.env.CLAUDE_PROJECT_DIR && process.env.CLAUDE_PROJECT_DIR.trim()
      ? process.env.CLAUDE_PROJECT_DIR
      : process.cwd();
    const cache = path.join(root, '.claude', '.cache', 'knowledge');
    fs.mkdirSync(cache, { recursive: true });
    fs.writeFileSync(path.join(cache, 'current-session'), sessionId);
  } catch { /* stamping is best effort; the launcher has a fallback */ }
}

function readStdin() {
  return new Promise((resolve) => {
    let data = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (chunk) => { data += chunk; });
    process.stdin.on('end', () => resolve(data));
    process.stdin.on('error', () => resolve(data));
  });
}

(async () => {
  try {
    const raw = await readStdin();
    if (!raw || !raw.trim()) return;

    let data;
    try { data = JSON.parse(raw); } catch { return; }

    if (process.env.CLAUDE_QUALITY_GATE_FORK === '1') return;
    stampSession(typeof data.session_id === 'string' ? data.session_id.trim() : '');

    const prompt = typeof data.prompt === 'string' ? data.prompt : '';
    if (!prompt.trim()) return;

    // Trouble vocabulary (English + Japanese). High-signal symptom words only.
    const pattern = /error|errors|exception|traceback|stack ?trace|fail|failed|failing|cannot|can't|unable|crash|broken|not work|does ?n't work|won't start|refused|timeout|エラー|失敗|落ちる|起動しない|動かない|繋がら|つながら|例外|タイムアウト|権限|アクセスできない|ビルド/i;

    if (pattern.test(prompt)) {
      const msg = 'Trouble detected: use **consult-knowledge** before investigating. If it is new and resolved, offer **record-trouble**; never record inline.';
      const out = { hookSpecificOutput: { hookEventName: 'UserPromptSubmit', additionalContext: msg } };
      process.stdout.write(JSON.stringify(out));
    }
  } catch {
    // Never block the prompt on hook failure.
  }
})();
