#!/usr/bin/env node
// auto-dev.cjs — run the Spec Kit flow (feature-* skills) unattended, unit by unit.
//
// For each unit in specs/backlog.md (top to bottom, skipping ⛔ rows) it runs
//   specify → clarify → plan → tasks → implement
// as separate headless `claude -p` sessions, reads the AUTO_RESULT line each one prints
// (see .claude/skills/_shared/auto-mode.md §6), retries FAILED steps, skips BLOCKED units,
// and commits after every step on a non-main branch.
//
// Usage: node scripts/auto-dev.cjs [options]
//   --max-units <n>        process at most n units (default: all)
//   --retries <n>          retries per step after FAILED (default: 2)
//   --budget-usd <n>       per-session spending cap (passed as --max-budget-usd)
//   --model <name>         one model for every step (default: per step, see STEPS[].model)
//   --permission-mode <m>  default: bypassPermissions (required for unattended runs)
//   --stop-on-blocked      stop the whole run when a unit gets BLOCKED
//   --allow-main           allow committing on main/master (default: switch to a new branch)
//   --allow-dirty          start even if the worktree has uncommitted changes
//   --no-commit            do not commit after each step
//   --dry-run              show what would run next, then exit
//
// Optional config: scripts/auto-dev.config.json
//   { "verify": [["cargo", "test"], ["cargo", "clippy", "--", "-D", "warnings"]],
//     "timeoutMinutes": { "implement": 180, "default": 30 } }
// `verify` commands run after implement reports DONE; a failure turns the step into FAILED.
//
// Exit code: 0 = nothing left / all processed, 1 = a step FAILED after retries or setup error,
//            2 = finished but some units are BLOCKED.

'use strict';
const fs = require('fs');
const path = require('path');
const { spawn, spawnSync } = require('child_process');

const ROOT = path.resolve(__dirname, '..');
const BACKLOG = path.join(ROOT, 'specs', 'backlog.md');
const FEATURE_JSON = path.join(ROOT, '.specify', 'feature.json');
const WORK = path.join(ROOT, '.auto-dev');
const LOGS = path.join(WORK, 'logs');
const STATE = path.join(WORK, 'state.json');
const CONFIG = path.join(__dirname, 'auto-dev.config.json');
const CLAUDE = process.env.CLAUDE_BIN || 'claude';

// model: evaluation/audit steps on Opus, execution steps on Sonnet. implement runs Opus as the
// orchestrator/reviewer; the skill itself dispatches Sonnet implementer subagents.
const STEPS = [
  { name: 'specify', col: 'Spec', model: 'sonnet', prompt: (u) => `/feature-specify --auto ${u}` },
  { name: 'clarify', col: null, model: 'opus', prompt: () => '/feature-clarify --auto' },
  { name: 'plan', col: 'Plan', model: 'opus', prompt: () => '/feature-plan --auto' },
  { name: 'tasks', col: 'Tasks', model: 'sonnet', prompt: () => '/feature-tasks' },
  { name: 'implement', col: 'Implement', model: 'opus', prompt: () => '/feature-implement --auto' },
];

const SYSTEM = [
  'This session runs unattended under scripts/auto-dev.cjs. No human is available:',
  'never ask questions and never wait for input.',
  'Follow .claude/skills/_shared/auto-mode.md even if the invoked skill has no Auto Mode section.',
  'Your final output line must be the AUTO_RESULT line defined in §6 of that file.',
].join(' ');

// ---------- args / config ----------
function parseArgs(argv) {
  const o = { maxUnits: Infinity, retries: 2, permissionMode: 'bypassPermissions', commit: true };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const next = () => {
      if (i + 1 >= argv.length) die(`missing value for ${a}`);
      return argv[++i];
    };
    if (a === '--max-units') o.maxUnits = toInt(next(), a);
    else if (a === '--retries') o.retries = toInt(next(), a);
    else if (a === '--budget-usd') o.budget = next();
    else if (a === '--model') o.model = next();
    else if (a === '--permission-mode') o.permissionMode = next();
    else if (a === '--stop-on-blocked') o.stopOnBlocked = true;
    else if (a === '--allow-main') o.allowMain = true;
    else if (a === '--allow-dirty') o.allowDirty = true;
    else if (a === '--no-commit') o.commit = false;
    else if (a === '--dry-run') o.dryRun = true;
    else if (a === '-h' || a === '--help') {
      process.stdout.write(fs.readFileSync(__filename, 'utf8').split('\n').slice(1, 29).join('\n') + '\n');
      process.exit(0);
    } else die(`unknown option: ${a}`);
  }
  return o;
}
function toInt(v, name) {
  const n = Number.parseInt(v, 10);
  if (!Number.isFinite(n) || n < 0) die(`${name} needs a non-negative integer`);
  return n;
}
function loadConfig() {
  if (!fs.existsSync(CONFIG)) return { verify: [], timeoutMinutes: {} };
  const c = JSON.parse(fs.readFileSync(CONFIG, 'utf8'));
  return { verify: c.verify || [], timeoutMinutes: c.timeoutMinutes || {} };
}

// ---------- logging ----------
function stamp() {
  return new Date().toISOString().replace(/[-:]/g, '').replace(/\..+/, '').replace('T', '-');
}
function log(msg) {
  const line = `[${new Date().toISOString()}] ${msg}`;
  console.log(line);
  fs.appendFileSync(path.join(WORK, 'run.log'), line + '\n');
}
function die(msg) {
  console.error(`auto-dev: ${msg}`);
  process.exit(1);
}

// ---------- state ----------
function loadState() {
  return fs.existsSync(STATE) ? JSON.parse(fs.readFileSync(STATE, 'utf8')) : {};
}
function saveState(s) {
  fs.writeFileSync(STATE, JSON.stringify(s, null, 2) + '\n');
}

// ---------- backlog ----------
function cellStatus(v) {
  const t = (v || '').trim();
  if (t.includes('⛔')) return 'blocked';
  if (t === '' || t === '-' || t.includes('☐')) return 'todo';
  return 'done';
}
function readBacklog() {
  if (!fs.existsSync(BACKLOG)) return null;
  const lines = fs.readFileSync(BACKLOG, 'utf8').split(/\r?\n/);
  const split = (l) => l.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((c) => c.trim());
  const h = lines.findIndex((l) => l.trim().startsWith('|') && /\bUnit\b/.test(l) && /\bSpec\b/.test(l));
  if (h < 0) die('specs/backlog.md has no table header with Unit/Spec columns');
  const head = split(lines[h]);
  const idx = (name) => head.indexOf(name);
  const rows = [];
  for (const l of lines.slice(h + 2)) {
    if (!l.trim().startsWith('|')) break;
    const c = split(l);
    const fd = c[idx('Feature dir')];
    rows.push({
      num: c[idx('#')],
      unit: c[idx('Unit')],
      featureDir: fd && fd !== '-' ? fd : null,
      col: Object.fromEntries(['Spec', 'Plan', 'Tasks', 'Implement'].map((k) => [k, cellStatus(c[idx(k)])])),
    });
  }
  return rows;
}
const isBlocked = (r) => Object.values(r.col).includes('blocked');

// Reset one status cell to ☐ (used when a skill marked a step done but the step FAILED).
function resetCell(unit, colName) {
  const text = fs.readFileSync(BACKLOG, 'utf8');
  const lines = text.split(/(?<=\n)/);
  const h = lines.findIndex((l) => l.trim().startsWith('|') && /\bUnit\b/.test(l) && /\bSpec\b/.test(l));
  const head = lines[h].trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((c) => c.trim());
  const ui = head.indexOf('Unit') + 1;
  const ci = head.indexOf(colName) + 1; // +1: leading empty cell from the opening pipe
  const i = lines.findIndex((l, k) => k > h + 1 && l.trim().startsWith('|') && (l.split('|')[ui] || '').trim() === unit);
  if (i < 0) return false;
  const cells = lines[i].split('|');
  cells[ci] = ' ☐ ';
  lines[i] = cells.join('|');
  fs.writeFileSync(BACKLOG, lines.join(''));
  return true;
}

function stepDone(row, step, st) {
  const done = (st[row.unit] && st[row.unit].done) || [];
  if (done.includes(step.name)) return true;
  if (step.col) return row.col[step.col] === 'done';
  // clarify has no backlog column: treat it as done once a later step is done
  return row.col.Plan === 'done';
}

// ---------- processes ----------
function git(args, opts = {}) {
  const r = spawnSync('git', args, { cwd: ROOT, encoding: 'utf8' });
  if (r.status !== 0 && !opts.allowFail) die(`git ${args.join(' ')} failed:\n${r.stderr}`);
  return (r.stdout || '').trim();
}

function runProcess(cmd, args, logFile, timeoutMin) {
  return new Promise((resolve) => {
    const out = fs.createWriteStream(logFile);
    out.write(`$ ${cmd} ${args.map((a) => JSON.stringify(a)).join(' ')}\n\n`);
    let text = '';
    const child = spawn(cmd, args, { cwd: ROOT, stdio: ['ignore', 'pipe', 'pipe'] });
    const timer = setTimeout(() => {
      out.write(`\n[auto-dev] timeout after ${timeoutMin} min, killing\n`);
      child.kill();
    }, timeoutMin * 60_000);
    const onData = (d) => {
      text += d;
      out.write(d);
    };
    child.stdout.on('data', onData);
    child.stderr.on('data', onData);
    child.on('error', (e) => {
      clearTimeout(timer);
      out.end(`\n[auto-dev] spawn error: ${e.message}\n`);
      resolve({ code: -1, text: `spawn error: ${e.message}` });
    });
    child.on('close', (code) => {
      clearTimeout(timer);
      out.end();
      resolve({ code, text });
    });
  });
}

function parseResult(text) {
  const lines = text.split(/\r?\n/).filter((l) => /^\s*`?AUTO_RESULT\s/.test(l));
  if (!lines.length) return null;
  const r = {};
  for (const m of lines[lines.length - 1].matchAll(/(\w+)=("([^"]*)"|[^\s`]+)/g)) r[m[1]] = m[3] ?? m[2];
  return r;
}

const tail = (s, n = 1500) => (s.length > n ? '…' + s.slice(-n) : s);

async function runStep(step, row, opts, cfg, attempt, lastFailure) {
  const args = ['-p', step.prompt(row.unit), '--permission-mode', opts.permissionMode];
  let sys = SYSTEM;
  if (lastFailure) sys += ` The previous attempt of this step failed: ${lastFailure} — find and fix the cause, then continue.`;
  args.push('--append-system-prompt', sys);
  const model = opts.model || step.model;
  if (model) args.push('--model', model);
  if (opts.budget) args.push('--max-budget-usd', String(opts.budget));

  const tm = cfg.timeoutMinutes[step.name] || (step.name === 'implement' ? 180 : cfg.timeoutMinutes.default || 30);
  const logFile = path.join(LOGS, `${stamp()}_${row.num}_${step.name}_try${attempt}.log`);
  log(`  ▶ ${step.name} (try ${attempt}) → ${path.relative(ROOT, logFile)}`);
  // CLAUDE_BIN may point at a .cjs stub (used for dry testing without API calls)
  const [bin, binArgs] = /\.c?js$/.test(CLAUDE) ? [process.execPath, [CLAUDE, ...args]] : [CLAUDE, args];
  const { code, text } = await runProcess(bin, binArgs, logFile, tm);

  const res = parseResult(text);
  if (!res) return { status: 'FAILED', reason: `no AUTO_RESULT line (exit ${code}): ${tail(text, 300)}` };
  if (res.status === 'DONE' && step.name === 'implement') {
    for (const v of cfg.verify) {
      const vlog = path.join(LOGS, `${stamp()}_${row.num}_verify.log`);
      const r = await runProcess(v[0], v.slice(1), vlog, 30);
      if (r.code !== 0) return { status: 'FAILED', reason: `verify "${v.join(' ')}" failed: ${tail(r.text)}` };
      log(`    ✓ verify: ${v.join(' ')}`);
    }
  }
  return res;
}

function commit(row, step, status) {
  if (!git(['status', '--porcelain'])) return;
  git(['add', '-A']);
  git(['commit', '-q', '-m', `auto-dev(#${row.num} ${step}): ${status} — ${row.unit}`]);
  log(`    committed (${step} ${status})`);
}

// ---------- unit ----------
function syncClaudePlan(featureDir) {
  const plan = path.posix.join(featureDir.replace(/\\/g, '/'), 'plan.md');
  if (!fs.existsSync(path.join(ROOT, plan))) return;

  const file = path.join(ROOT, 'CLAUDE.md');
  const original = fs.readFileSync(file, 'utf8');
  const newline = original.includes('\r\n') ? '\r\n' : '\n';
  const block = [
    '<!-- SPECKIT START -->',
    '## Active Spec Kit Feature',
    '',
    '- Implementation plan: `' + plan + '`',
    '<!-- SPECKIT END -->',
  ].join(newline);
  const markers = /<!-- SPECKIT START -->[\s\S]*?<!-- SPECKIT END -->/;
  const updated = markers.test(original)
    ? original.replace(markers, () => block)
    : original.trimEnd() + newline + newline + block + newline;
  if (updated !== original) fs.writeFileSync(file, updated);
}

async function runUnit(row, opts, cfg, st) {
  log(`■ unit #${row.num} ${row.unit}`);
  for (const step of STEPS) {
    if (stepDone(row, step, st)) continue;
    const s = (st[row.unit] = st[row.unit] || { done: [] });
    const fd = s.featureDir || row.featureDir;
    if (step.name !== 'specify') {
      if (!fd) return { status: 'FAILED', reason: 'feature dir unknown (Feature dir column empty)' };
      fs.writeFileSync(FEATURE_JSON, JSON.stringify({ feature_directory: fd }, null, 2) + '\n');
      syncClaudePlan(fd);
    }

    let res;
    let lastFailure = null;
    for (let attempt = 1; attempt <= opts.retries + 1; attempt++) {
      res = await runStep(step, row, opts, cfg, attempt, lastFailure);
      log(`    ${res.status}${res.reason ? ': ' + tail(res.reason, 200) : ''}`);
      if (res.status !== 'FAILED') break;
      lastFailure = res.reason;
    }

    if (res.status === 'DONE') {
      if (step.name === 'plan') syncClaudePlan(fd);
      s.done.push(step.name);
      if (res.feature_dir && res.feature_dir !== '-') s.featureDir = res.feature_dir;
      saveState(st);
      if (step.col) {
        const fresh = (readBacklog() || []).find((r) => r.unit === row.unit);
        if (fresh && fresh.col[step.col] !== 'done') log(`    ⚠ backlog ${step.col} column was not marked done by the skill`);
      }
    }
    if (res.status === 'FAILED' && step.col) {
      const fresh = (readBacklog() || []).find((r) => r.unit === row.unit);
      if (fresh && fresh.col[step.col] === 'done' && resetCell(row.unit, step.col)) {
        log(`    reset backlog ${step.col} → ☐ (step failed)`);
      }
    }
    if (opts.commit) commit(row, step.name, res.status);
    if (res.status !== 'DONE') return res;
  }
  return { status: 'DONE' };
}

// ---------- main ----------
async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const cfg = loadConfig();
  fs.mkdirSync(LOGS, { recursive: true });

  const st = loadState();
  let rows = readBacklog();

  if (opts.dryRun) {
    if (!rows) return console.log('backlog missing → would run: /feature-specify --auto (creates specs/backlog.md)');
    const row = rows.find((r) => !isBlocked(r) && STEPS.some((s) => !stepDone(r, s, st)));
    if (!row) return console.log('nothing left to do');
    console.log(`next unit: #${row.num} ${row.unit}`);
    for (const s of STEPS.filter((x) => !stepDone(row, x, st))) console.log(`  ${s.prompt(row.unit)}`);
    return;
  }

  if (opts.commit) {
    if (!opts.allowDirty && git(['status', '--porcelain'])) die('worktree is dirty; commit/stash first, use a separate worktree, or pass --allow-dirty');
    const branch = git(['branch', '--show-current']);
    if (['main', 'master'].includes(branch) && !opts.allowMain) {
      const b = `auto-dev/${stamp()}`;
      git(['switch', '-q', '-c', b]);
      log(`switched to branch ${b}`);
    }
  }

  if (!rows) {
    log('backlog missing → bootstrapping with /feature-specify --auto');
    const boot = { num: '0', unit: '', featureDir: null, col: {} };
    const res = await runStep({ ...STEPS[0], prompt: () => '/feature-specify --auto' }, boot, opts, cfg, 1, null);
    if (opts.commit) commit(boot, 'specify', res.status);
    rows = readBacklog();
    if (!rows) die(`bootstrap did not create specs/backlog.md (${res.status} ${res.reason || ''})`);
    // Mode A specified one unit already; remember its feature dir so later steps can find it
    if (res.status === 'DONE' && res.unit) {
      const r = rows.find((x) => x.unit === res.unit);
      if (r) {
        st[r.unit] = { done: ['specify'], featureDir: res.feature_dir };
        saveState(st);
      }
    }
  }

  const skipped = new Set();
  const blocked = [];
  let processed = 0;
  while (processed < opts.maxUnits) {
    rows = readBacklog();
    const row = rows.find((r) => !isBlocked(r) && !skipped.has(r.unit) && STEPS.some((s) => !stepDone(r, s, st)));
    if (!row) break;
    const res = await runUnit(row, opts, cfg, st);
    processed++;
    if (res.status === 'BLOCKED') {
      blocked.push(row.unit);
      skipped.add(row.unit);
      log(`  ⛔ unit BLOCKED: ${res.reason || ''} (see ${res.feature_dir || 'feature dir'}/blocked.md)`);
      if (opts.stopOnBlocked) break;
    } else if (res.status === 'EMPTY') {
      break;
    } else if (res.status !== 'DONE') {
      log(`✗ stopping: unit #${row.num} ${res.status} after retries — ${tail(res.reason || '', 300)}`);
      process.exitCode = 1;
      return;
    } else {
      log(`  ✓ unit done`);
    }
  }
  log(`finished: ${processed} unit(s) processed${blocked.length ? `, blocked: ${blocked.join(' / ')}` : ''}`);
  if (blocked.length) process.exitCode = 2;
}

if (require.main === module) main().catch((e) => die(e.stack || String(e)));
module.exports = { parseResult, cellStatus, readBacklog, stepDone, STEPS };
