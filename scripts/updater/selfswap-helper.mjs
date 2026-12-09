#!/usr/bin/env node
// #80 self-swap helper: runs detached in the candidate updater
// image with docker.sock + journal volume. Performs the journaled
// state machine (lib/selfswap.mjs) and exits; it is never removed by
// orphan cleanup (distinct label) and never prunes.
import { DockerClient } from './lib/docker.mjs';
import { SelfSwapMachine } from './lib/selfswap.mjs';

const journalDir = process.env.MOLECULE_UPDATER_JOURNAL_DIR || '/journal';
const machine = new SelfSwapMachine({
  docker: new DockerClient({ socketPath: '/var/run/docker.sock' }),
  journalDir,
});
machine.run()
  .then((state) => {
    console.log(JSON.stringify({ msg: 'selfswap helper done', phase: state.phase, error: state.error || null }));
    process.exit(state.phase === 'complete' || state.phase === 'rolled-back' ? 0 : 1);
  })
  .catch((e) => {
    console.error(JSON.stringify({ msg: 'selfswap helper failed', error: e.message }));
    process.exit(1);
  });
