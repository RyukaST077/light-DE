#!/usr/bin/env node
// antigravity-hooks.cjs — Antigravity lifecycle hooks adapter for the project's
// quality & knowledge learning loop (.claude/hooks/* equivalent).
//
// Supported modes (configured in .agents/hooks.json):
//   1. pre-invocation (PreInvocation):
//      - Consumes any pending command-failure nudge recorded by post-tool-use.
//      - On a new user prompt (once per distinct lastUserInput in a conversation):
//        a) Runs quality-gate-state.cjs baseline to snapshot the worktree fingerprint
//           and injects QG_TOKEN=<token> once per conversation.
//        b) Checks lastUserInput for trouble vocabulary and injects a consult-knowledge
//           reminder when matched.
//   2. post-tool-use (PostToolUse, matcher: run_command):
//      - When a command fails (`error` is non-empty), deduplicates per conversation +
//        command/error signature and queues a one-shot consult-knowledge reminder for
//        the immediately following PreInvocation step (never uses overwriteResult, so
//        tool output is preserved verbatim).
//
// All state lives under .claude/.cache/ (already gitignored and excluded from
// quality-gate-state.cjs worktree fingerprinting). Always exits 0 with valid JSON.

'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const mode = process.argv[2] || '';

const TROUBLE_PROMPT_RE =
  /error|errors|exception|traceback|stack ?trace|fail|failed|failing|cannot|can't|unable|crash|broken|not work|does ?n't work|won't start|refused|timeout|エラー|失敗|落ちる|起動しない|動かない|繋がら|つながら|例外|タイムアウト|権限|アクセスできない|ビルド/i;

const ROUTINE_PROBE_CMD_RE =
  /^\s*(?:git\s+diff\s+--(?:quiet|exit-code)|test\s+|diff\s+|grep\s+|rg\s+|Select-String\b)/i;

const PENDING_TTL_MS = 10 * 60 * 1000;
const CACHE_MAX_AGE_MS = 30 * 24 * 60 * 60 * 1000;
const CACHE_MAX_FILES = 256;

const str = (v) => (typeof v === 'string' ? v : '');
const sha256 = (v) => crypto.createHash('sha256').update(String(v)).digest('hex');

function mkdirp(dir) {
  const target = path.resolve(dir);
  if (fs.existsSync(target)) return;
  const parent = path.dirname(target);
  if (parent !== target && !fs.existsSync(parent)) mkdirp(parent);
  try {
    fs.mkdirSync(target);
  } catch (err) {
    if (!err || err.code !== 'EEXIST') throw err;
  }
}

function readStdin() {
  return new Promise((resolve) => {
    let data = '';
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      // Defer one timer turn so libuv finishes closing the stdin pipe handle before any
      // nested child_process.spawnSync call (avoids Node v22.7.0 Windows 0xC0000005 crash).
      setTimeout(() => resolve(data), 0);
    };
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (chunk) => { data += chunk; });
    process.stdin.on('end', finish);
    process.stdin.on('error', finish);
  });
}

function resolveProjectRoot(data) {
  const fromScript = path.resolve(__dirname, '..', '..');
  const candidates = [
    Array.isArray(data && data.workspacePaths) ? data.workspacePaths[0] : '',
    fromScript,
    data && data.cwd,
  ];
  for (const candidate of candidates) {
    const dir = str(candidate).trim();
    if (!dir) continue;
    try {
      if (
        fs.existsSync(path.join(dir, '.agents')) ||
        fs.existsSync(path.join(dir, '.git'))
      ) {
        return path.resolve(dir);
      }
    } catch {
      /* try next */
    }
  }
  return fromScript;
}

function pruneDir(dir, maxFiles = CACHE_MAX_FILES) {
  try {
    const now = Date.now();
    let entries = fs.readdirSync(dir).map((name) => {
      const target = path.join(dir, name);
      return { target, mtimeMs: fs.statSync(target).mtimeMs };
    });
    for (const entry of entries) {
      if (now - entry.mtimeMs > CACHE_MAX_AGE_MS) {
        try { fs.rmSync(entry.target, { force: true }); } catch { /* best effort */ }
      }
    }
    entries = entries
      .filter((entry) => fs.existsSync(entry.target))
      .sort((a, b) => b.mtimeMs - a.mtimeMs);
    for (const entry of entries.slice(maxFiles)) {
      try { fs.rmSync(entry.target, { force: true }); } catch { /* best effort */ }
    }
  } catch {
    /* cache maintenance must never block */
  }
}

function normalizeText(value) {
  return str(value)
    .replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, '')
    .toLowerCase()
    .replace(/\b[0-9a-f]{8}-[0-9a-f-]{27,}\b/gi, '<uuid>')
    .replace(/\b0x[0-9a-f]+\b/gi, '<hex>')
    .replace(/:\d+(?::\d+)?\b/g, ':<n>')
    .replace(/\b\d+\b/g, '<n>')
    .replace(/\s+/g, ' ')
    .trim();
}

function runQualityBaseline(root, session) {
  const script = path.join(
    root,
    '.agents',
    'skills',
    'quality-gate',
    'scripts',
    'quality-gate-state.cjs',
  );
  if (!fs.existsSync(script)) return '';
  try {
    const res = spawnSync(process.execPath, [script, 'baseline'], {
      cwd: root,
      input: JSON.stringify({ session_id: session }),
      encoding: 'utf8',
      timeout: 8000,
      windowsHide: true,
      env: { ...process.env, CLAUDE_PROJECT_DIR: root },
    });
    if (res.status !== 0 || !res.stdout) return '';
    const parsed = JSON.parse(res.stdout);
    const ctx = str(
      parsed &&
        parsed.hookSpecificOutput &&
        parsed.hookSpecificOutput.additionalContext,
    );
    const match = ctx.match(/QG_TOKEN=([a-f0-9]{32})/);
    return match ? match[1] : '';
  } catch {
    return '';
  }
}

function handlePostToolUse(data, root) {
  const session = str(data.conversationId || data.session_id).trim();
  const errorText = str(data.error).trim();
  if (!session || !errorText) return {};
  if (/cancel|interrupt|aborted/i.test(errorText)) return {};

  const args = (data.toolCall && data.toolCall.args) || data.tool_input || {};
  const command = str(args.CommandLine || args.command).trim();
  if (command && ROUTINE_PROBE_CMD_RE.test(command)) return {};

  const agyCache = path.join(root, '.claude', '.cache', 'agents', 'hooks');
  const consultedDir = path.join(root, '.claude', '.cache', 'agents', 'consulted-failures');
  mkdirp(agyCache);
  mkdirp(consultedDir);

  const sessionKey = sha256(session);
  const failureKey = sha256(`${normalizeText(command)}\n${normalizeText(errorText)}`);
  const marker = path.join(consultedDir, `${sessionKey}-${failureKey}`);

  let isNew = false;
  try {
    fs.writeFileSync(marker, '', { flag: 'wx' });
    isNew = true;
  } catch (err) {
    isNew = !(err && err.code === 'EEXIST');
  }
  pruneDir(consultedDir);

  if (isNew) {
    const pendingPath = path.join(agyCache, `pending-failure-${sessionKey}.json`);
    fs.writeFileSync(
      pendingPath,
      JSON.stringify({ createdAt: Date.now() }),
      'utf8',
    );
  }
  return {};
}

function handlePreInvocation(data, root) {
  const session = str(data.conversationId || data.session_id).trim();
  if (!session) return {};

  const agyCache = path.join(root, '.claude', '.cache', 'agents', 'hooks');
  mkdirp(agyCache);
  const sessionKey = sha256(session);
  const statePath = path.join(agyCache, `session-${sessionKey}.json`);
  const pendingPath = path.join(agyCache, `pending-failure-${sessionKey}.json`);

  const messages = [];

  // 1. Consume one-shot command failure hint queued by PostToolUse.
  if (fs.existsSync(pendingPath)) {
    try {
      const pending = JSON.parse(fs.readFileSync(pendingPath, 'utf8'));
      fs.rmSync(pendingPath, { force: true });
      if (pending && Date.now() - Number(pending.createdAt || 0) <= PENDING_TTL_MS) {
        messages.push(
          'Command failure: use **consult-knowledge** before investigating. When a new trouble is resolved, offer **record-trouble**; never record inline.',
        );
      }
    } catch {
      try { fs.rmSync(pendingPath, { force: true }); } catch { /* ignore */ }
    }
  }

  // 2. Detect new user prompt (fires once per distinct lastUserInput in this conversation).
  let state = { lastPromptHash: '', tokenInjected: '', updatedAt: 0 };
  try {
    if (fs.existsSync(statePath)) {
      state = { ...state, ...JSON.parse(fs.readFileSync(statePath, 'utf8')) };
    }
  } catch {
    /* start fresh */
  }

  const prompt = str(data.lastUserInput || data.prompt).trim();
  const promptHash = prompt ? sha256(prompt) : '';

  if (promptHash && promptHash !== state.lastPromptHash) {
    const token = runQualityBaseline(root, session);
    if (token && state.tokenInjected !== token) {
      messages.push(`QG_TOKEN=${token}`);
      state.tokenInjected = token;
    }

    if (TROUBLE_PROMPT_RE.test(prompt)) {
      messages.push(
        'Trouble detected: use **consult-knowledge** before investigating. If it is new and resolved, offer **record-trouble**; never record inline.',
      );
    }

    state.lastPromptHash = promptHash;
    state.updatedAt = Date.now();
    fs.writeFileSync(statePath, JSON.stringify(state), 'utf8');
    pruneDir(agyCache);
  }

  if (messages.length === 0) return {};

  return {
    injectSteps: [
      {
        systemMessage: {
          systemMessage: messages.join('\n'),
        },
      },
    ],
  };
}

(async () => {
  try {
    if (
      process.env.CLAUDE_KNOWLEDGE_FORK === '1' ||
      process.env.CLAUDE_QUALITY_GATE_FORK === '1'
    ) {
      process.stdout.write('{}');
      return;
    }

    const raw = await readStdin();
    if (!raw || !raw.trim()) {
      process.stdout.write('{}');
      return;
    }

    let data;
    try {
      data = JSON.parse(raw);
    } catch {
      process.stdout.write('{}');
      return;
    }

    const root = resolveProjectRoot(data);
    let out = {};
    if (mode === 'pre-invocation') {
      out = handlePreInvocation(data, root);
    } else if (mode === 'post-tool-use') {
      out = handlePostToolUse(data, root);
    }
    process.stdout.write(JSON.stringify(out));
  } catch {
    process.stdout.write('{}');
  }
})();
