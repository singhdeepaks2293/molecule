#!/usr/bin/env node
// #80 self-swap helper: runs detached in the candidate updater
// image with docker.sock + journal volume. Performs the journaled
// state machine (lib/selfswap.mjs) and exits; it is never removed by
// orphan cleanup (distinct label) and never prunes.
//
// Restart contract (#80 round 2): the helper container carries
// RestartPolicy unless-stopped, so a kill/OOM/daemon-or-host
// restart while it was running resumes the idempotent machine
// even when no sidecar is alive to relaunch it. To stop that
// policy looping a finished helper, the helper disarms its own
// policy to 'no' before exiting 0 on EVERY terminal phase —
// complete, rolled-back, operator-recovery, failed, skipped
// (operator-recovery is terminal: retrying the same state cannot
// help, an operator must act). If disarm fails, the restart only
// re-reads the terminal state and retries the disarm; no Docker
// mutations re-run. Non-terminal/unexpected exceptions exit
// non-zero and resume, bounded by an attempt counter in the
// journal dir: after HELPER_MAX_EXCEPTION_ATTEMPTS the helper
// disarms and exits instead of crash-looping.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DockerClient } from './lib/docker.mjs';
import {
  SelfSwapMachine, SELFSWAP_TERMINAL_PHASES, readSelfSwapState,
  disarmHelperRestartPolicy, HELPER_MAX_EXCEPTION_ATTEMPTS,
  recordHelperExceptionAttempt, resetHelperAttempts,
} from './lib/selfswap.mjs';

const journalDir = process.env.MOLECULE_UPDATER_JOURNAL_DIR || '/journal';
const docker = new DockerClient({ socketPath: '/var/run/docker.sock' });
const machine = new SelfSwapMachine({ docker, journalDir });

async function disarm() {
  // Hostname defaults to the container ID (short form accepted by
  // the Docker API); helperSpec sets no custom hostname.
  try {
    const out = await disarmHelperRestartPolicy(docker, os.hostname());
    if (!out.disarmed) {
      console.error(JSON.stringify({ msg: 'selfswap helper disarm unavailable', reason: out.reason }));
    }
    return out.disarmed;
  } catch (e) {
    console.error(JSON.stringify({ msg: 'selfswap helper disarm failed; restart will retry disarm only', error: e.message }));
    return false;
  }
}

machine.run()
  .then(async (state) => {
    const terminal = SELFSWAP_TERMINAL_PHASES.includes(state.phase);
    console.log(JSON.stringify({ msg: 'selfswap helper done', phase: state.phase, terminal, error: state.error || null }));
    if (terminal) {
      // Keyed reset (#80 round 3): clear this operation's counter
      // (and legacy unkeyed); never another operation's.
      try {
        const prev = JSON.parse(fs.readFileSync(
          path.join(journalDir, 'selfswap-helper-attempts.json'), 'utf8'));
        if (!prev.operationId || prev.operationId === state.operationId) {
          resetHelperAttempts(journalDir);
        }
      } catch { resetHelperAttempts(journalDir); }
      await disarm();
      process.exit(0);
    }
    process.exit(1);
  })
  .catch(async (e) => {
    // Keyed by operation (#80 round 3): a previous operation's
    // exhausted counter must not disarm this helper on its first
    // exception; same-operation restarts keep counting.
    const operationId = readSelfSwapState(journalDir)?.operationId || null;
    const attempts = recordHelperExceptionAttempt(journalDir, operationId, e.message);
    console.error(JSON.stringify({ msg: 'selfswap helper failed', attempts, error: e.message }));
    if (attempts >= HELPER_MAX_EXCEPTION_ATTEMPTS) {
      console.error(JSON.stringify({ msg: 'selfswap helper exception attempts exhausted; disarming', attempts }));
      await disarm();
      process.exit(0);
    }
    process.exit(1);
  });
