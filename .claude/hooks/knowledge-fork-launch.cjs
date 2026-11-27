#!/usr/bin/env node
// knowledge-fork-launch.cjs  —  manual entry point for a knowledge-recording fork
//
//   Invoked by the record-trouble skill when the user asks to record something during a
//   normal session. Branches the current session and returns immediately, so the main
//   session spends one Bash call instead of the whole recording flow.
//
// Usage:
//   node .claude/hooks/knowledge-fork-launch.cjs ["what to record"]
//
//     The optional argument narrows what the fork should write up (e.g. "the port 8080
//     conflict, not the earlier build failure"). Omit it and the fork picks the most
//     recent unrecorded trouble from the inherited conversation.
//
// Output (stdout, one line):
//   FORKED <log-file>        recording started in the background
//   NOT_FORKED <reason>      nothing was started; the reason is human-readable
//
// Exit codes: 0 forked, 1 not forked (never a crash — the caller reports the reason).

'use strict';

const path = require('path');
const { projectRoot, currentSessionId, launchFork } = require(path.join(__dirname, 'lib', 'knowledge-fork.cjs'));

const note = process.argv.slice(2).join(' ');
const root = projectRoot();
const session = currentSessionId(root);

launchFork({ root, session, note }).then((result) => {
  if (result.ok) {
    process.stdout.write(`FORKED ${path.relative(root, result.logFile)}\n`);
    process.exit(0);
  }

  process.stdout.write(`NOT_FORKED ${result.reason}\n`);
  process.exit(1);
}).catch((error) => {
  process.stdout.write(`NOT_FORKED unexpected launcher error: ${error && error.message}\n`);
  process.exit(1);
});
