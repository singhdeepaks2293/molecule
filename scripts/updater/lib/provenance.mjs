// Independent provenance verification (plan D3, C-02).
// The canonical URL is hard-coded, never read from the manifest, the
// operation row, or the shared checkout. A test override exists for
// local fixtures and is refused outright when MOLECULE_PRODUCTION=1.
import fs from 'node:fs';
import path from 'node:path';
import { runArgv } from './compose.mjs';
import { isCommit } from './canonical.mjs';

export const CANONICAL_REMOTE_URL = 'https://github.com/singhdeepaks2293/molecule.git';
export const CANONICAL_BRANCH = 'main';
export const TEST_REMOTE_ENV = 'MOLECULE_UPDATER_TEST_REMOTE';

export function resolveRemoteUrl(env = process.env) {
  const override = env[TEST_REMOTE_ENV];
  if (override) {
    if (env.MOLECULE_PRODUCTION === '1') {
      throw new Error(`${TEST_REMOTE_ENV} override refused: MOLECULE_PRODUCTION=1 (canonical URL is hard-coded)`);
    }
    return { url: override, isTestOverride: true };
  }
  return { url: CANONICAL_REMOTE_URL, isTestOverride: false };
}

export class ProvenanceError extends Error {}

async function git(runner, cwd, args, { check = true, timeoutMs = 300000 } = {}) {
  // Build volume root may be root-owned while the sidecar runs as
  // its own UID; scope safe.directory to this checkout only, never
  // '*', so git does not refuse it as dubious ownership (#35).
  const r = await runner(['git', '-c', `safe.directory=${cwd}`, ...args], { cwd, timeoutMs, env: {
    PATH: process.env.PATH || '/usr/bin:/bin', HOME: process.env.HOME || '/tmp',
    GIT_CONFIG_NOSYSTEM: '1', GIT_TERMINAL_PROMPT: '0',
  } });
  if (check && r.code !== 0) {
    throw new ProvenanceError(`git ${args[0]} failed (${r.code}): ${r.stderr.slice(0, 1000)}`);
  }
  return r;
}

// Fresh clone per run into buildDir (wiped first), then verify:
// remote is canonical, candidate reachable from origin/main,
// fast-forward from the deployed commit (sidecar's own record),
// tag resolves to candidate, HEAD == candidate, tree clean, and the
// manifest agrees with independently verified values.
export async function freshCloneAndVerify({
  buildDir, candidateCommit, deployedCommit, manifest = null, tag = null,
  env = process.env, runner = runArgv,
}) {
  if (!isCommit(candidateCommit)) throw new ProvenanceError(`candidate commit malformed: ${candidateCommit}`);
  if (!isCommit(deployedCommit)) throw new ProvenanceError('deployed commit unknown/malformed; refusing (manifest is never the source)');
  const { url, isTestOverride } = resolveRemoteUrl(env);
  fs.rmSync(buildDir, { recursive: true, force: true });
  fs.mkdirSync(path.dirname(buildDir), { recursive: true });
  await git(runner, path.dirname(buildDir),
    ['clone', '--no-checkout', '--branch', CANONICAL_BRANCH, url, buildDir]);
  const remote = (await git(runner, buildDir, ['remote', 'get-url', 'origin'])).stdout.trim();
  if (remote !== url) throw new ProvenanceError(`clone remote ${remote} != canonical ${url}`);
  await git(runner, buildDir, ['fetch', '--tags', 'origin', CANONICAL_BRANCH]);
  const exists = await git(runner, buildDir, ['cat-file', '-e', `${candidateCommit}^{commit}`], { check: false });
  if (exists.code !== 0) throw new ProvenanceError(`candidate ${candidateCommit} not in canonical clone`);
  const reachable = await git(runner, buildDir,
    ['merge-base', '--is-ancestor', candidateCommit, `origin/${CANONICAL_BRANCH}`], { check: false });
  if (reachable.code !== 0) throw new ProvenanceError(`candidate ${candidateCommit} not reachable from origin/${CANONICAL_BRANCH}`);
  const ff = await git(runner, buildDir,
    ['merge-base', '--is-ancestor', deployedCommit, candidateCommit], { check: false });
  if (ff.code !== 0) {
    throw new ProvenanceError(`candidate ${candidateCommit} is not a fast-forward from deployed ${deployedCommit}`);
  }
  if (tag) {
    const resolved = (await git(runner, buildDir, ['rev-list', '-n', '1', tag])).stdout.trim();
    if (resolved !== candidateCommit) {
      throw new ProvenanceError(`tag ${tag} resolves to ${resolved}, not candidate ${candidateCommit}`);
    }
  }
  await git(runner, buildDir, ['checkout', '--detach', candidateCommit]);
  const head = (await git(runner, buildDir, ['rev-parse', 'HEAD'])).stdout.trim();
  if (head !== candidateCommit) throw new ProvenanceError(`HEAD ${head} != candidate ${candidateCommit}`);
  const status = (await git(runner, buildDir, ['status', '--porcelain'])).stdout.trim();
  if (status) throw new ProvenanceError('fresh clone tree is not clean after checkout');
  let manifestPreviousStale = null;
  if (manifest) {
    const mismatches = [];
    if (manifest.commit !== candidateCommit) mismatches.push('manifest.commit');
    if (manifest.previousCommit !== deployedCommit) {
      // Stale-previous tolerance (live 2026-12-07): an engine
      // predating the deployed-commit manifest fix prepares
      // previousCommit from the shared /repo HEAD, which lags a
      // manually bootstrap-promoted running image (repo 78b3a62,
      // running/journal deployed 7b384d2). The deployed truth here
      // is already independently verified (running image label ==
      // journal deployed record, checked by the caller) and the
      // candidate is a verified fast-forward from deployed.
      // Accept only when the manifest previous is a strict
      // ancestor of deployed (the stale-seed shape); anything
      // else still refuses. Rollback always targets the deployed
      // image, never manifest.previousCommit.
      const stale = isCommit(manifest.previousCommit)
        ? await git(runner, buildDir,
            ['merge-base', '--is-ancestor', manifest.previousCommit, deployedCommit],
            { check: false })
        : { code: 1 };
      if (stale.code === 0) {
        manifestPreviousStale = manifest.previousCommit;
      } else {
        mismatches.push(
          `manifest.previousCommit ${manifest.previousCommit} != deployed ${deployedCommit} (not an ancestor)`);
      }
    }
    if (mismatches.length) {
      throw new ProvenanceError(`manifest disagrees with independently verified values: ${mismatches.join(', ')}`);
    }
  }
  return {
    remoteUrl: url, isTestOverride, branch: CANONICAL_BRANCH,
    candidateCommit, deployedCommit, head, clean: true,
    manifestPreviousStale,
  };
}

// Deployed commit from sidecar records: running container image label
// cross-checked against the journal/adoption exact deployed image ID.
// Disagreement or absence refuses; the manifest is never the source.
export function deployedCommitFromRecords({ containerImageLabel, journalDeployedCommit, journalDeployedImageId, runningImageId }) {
  if (!journalDeployedCommit || !isCommit(journalDeployedCommit)) {
    throw new ProvenanceError('no journal/adoption record of deployed commit; refusing');
  }
  if (journalDeployedImageId && runningImageId && journalDeployedImageId !== runningImageId) {
    throw new ProvenanceError(`running image ${runningImageId} != journal deployed image ${journalDeployedImageId}`);
  }
  if (containerImageLabel && containerImageLabel !== journalDeployedCommit) {
    throw new ProvenanceError(`image revision label ${containerImageLabel} != journal deployed commit ${journalDeployedCommit}`);
  }
  return journalDeployedCommit;
}
