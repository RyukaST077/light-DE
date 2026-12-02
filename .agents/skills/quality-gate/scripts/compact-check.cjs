#!/usr/bin/env node
// Run a verification command while keeping successful output out of model context. Failures show
// only a bounded diagnostic tail. The command is an argv JSON array, so no shell parsing is needed.

'use strict';

const fs = require('fs');
const { spawnSync } = require('child_process');
const path = require('path');

const [token, commandJson] = process.argv.slice(2);
let command;
try { command = JSON.parse(commandJson || ''); } catch { command = null; }
if (!/^[a-f0-9]{32}$/.test(token || '') || !Array.isArray(command) || command.length === 0
  || command.some((value) => typeof value !== 'string' || value.includes('\0'))) {
  process.stderr.write('ERROR: usage: compact-check.cjs <quality-token> \'["command","arg"]\'\n');
  process.exit(2);
}

const configuredTimeout = Number(process.env.CLAUDE_QUALITY_CHECK_TIMEOUT_MS);
const timeout = Number.isSafeInteger(configuredTimeout) && configuredTimeout >= 1000
  ? configuredTimeout
  : 15 * 60 * 1000;
const started = Date.now();
function resolveWindowsCommand(name) {
  if (process.platform !== 'win32' || path.extname(name)) return name;
  const extensions = (process.env.PATHEXT || '.COM;.EXE;.BAT;.CMD').split(';').filter(Boolean);
  for (const dir of (process.env.PATH || '').split(path.delimiter).filter(Boolean)) {
    for (const extension of extensions) {
      const candidate = path.join(dir, `${name}${extension.toLowerCase()}`);
      try { if (fs.statSync(candidate).isFile()) return candidate; } catch { /* continue */ }
      const upper = path.join(dir, `${name}${extension.toUpperCase()}`);
      try { if (fs.statSync(upper).isFile()) return upper; } catch { /* continue */ }
    }
  }
  return name;
}

const executable = resolveWindowsCommand(command[0]);
const isCmd = process.platform === 'win32' && /\.(?:cmd|bat)$/i.test(executable);
if (isCmd && [executable, ...command.slice(1)].some((value) => /[%!^&|<>"\r\n]/.test(value))) {
  process.stderr.write('ERROR: unsafe cmd.exe metacharacter in compact check argv\n');
  process.exit(2);
}
const spawnCommand = isCmd ? (process.env.ComSpec || 'cmd.exe') : executable;
const spawnArgs = isCmd
  ? ['/d', '/s', '/c', `"${[`"${executable}"`, ...command.slice(1).map((value) => `"${value}"`)].join(' ')}"`]
  : command.slice(1);
const childEnv = { ...process.env };
delete childEnv.CLAUDE_QUALITY_GATE_FORK;
delete childEnv.CLAUDE_KNOWLEDGE_FORK;
delete childEnv.CLAUDE_CODE_ENTRYPOINT;
const result = spawnSync(spawnCommand, spawnArgs, {
  cwd: process.env.CLAUDE_PROJECT_DIR || process.cwd(),
  encoding: 'utf8',
  timeout,
  maxBuffer: 16 * 1024 * 1024,
  windowsHide: true,
  env: childEnv,
  windowsVerbatimArguments: isCmd,
});
const duration = Date.now() - started;
const rendered = `${JSON.stringify(path.basename(command[0]))} args=${command.length - 1}`;

if (!result.error && result.status === 0) {
  process.stdout.write(`CHECK PASS duration_ms=${duration} command=${rendered}\n`);
  process.exit(0);
}

const mask = (value) => value
  .replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, '')
  .replace(/\b(?:sk|ghp|github_pat)_[A-Za-z0-9_-]{8,}\b/g, '***')
  .replace(/((?:api[_-]?key|token|password|secret)\s*[:=]\s*)\S+/gi, '$1***');
const output = mask(`${result.stdout || ''}\n${result.stderr || ''}`).trim().split(/\r?\n/);
const tail = output.slice(-40).join('\n').slice(-8192);
const cause = result.error ? `${result.error.code || 'ERROR'}: ${result.error.message}`
  : `exit=${result.status} signal=${result.signal || 'none'}`;
process.stdout.write(`CHECK FAIL ${cause} duration_ms=${duration} command=${rendered}\n`);
if (tail) process.stdout.write(`${tail}\n`);
process.exitCode = result.status && result.status > 0 ? result.status : 1;
