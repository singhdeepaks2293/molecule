import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { execFileSync } from 'node:child_process';
import {
  resolveRemoteUrl, freshCloneAndVerify, CANONICAL_REMOTE_URL,
} from '../lib/provenance.mjs';
import { Journal } from '../lib/journal.mjs';
import { runArgv } from '../lib/compose.mjs';
import { KeyMaterial } from '../lib/keybundle.mjs';
import { ApprovalStore } from '../lib/approval.mjs';
import { EngineRpc, SequenceStore, payloadHashOf, maintenanceSigningString } from '../lib/engine-rpc.mjs';
import { verifyWithRawPublic } from '../lib/keybundle.mjs';

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'updater-test-'));
const git = (cwd, ...args) => execFileSync('git', args, {
  cwd, encoding: 'utf8',
  env: { ...process.env, GIT_AUTHOR_NAME: 't', GIT_AUTHOR_EMAIL: 't@t',
    GIT_COMMITTER_NAME: 't', GIT_COMMITTER_EMAIL: 't@t' },
}).trim();

test('canonical URL hard-coded; test override refused in production', () => {
  assert.equal(resolveRemoteUrl({}).url, CANONICAL_REMOTE_URL);
  assert.equal(resolveRemoteUrl({ MOLECULE_UPDATER_TEST_REMOTE: '/tmp/fixture' }).isTestOverride, true);
  assert.throws(() => resolveRemoteUrl({
    MOLECULE_UPDATER_TEST_REMOTE: '/tmp/fixture', MOLECULE_PRODUCTION: '1',
  }), /refused/);
});

test('fresh clone provenance: fast-forward ok, manifest mismatch and non-ancestor refused', async () => {
  const dir = tmp();
  const repo = path.join(dir, 'origin');
  fs.mkdirSync(repo);
  git(repo, 'init', '-b', 'main');
  fs.writeFileSync(path.join(repo, 'a.txt'), 'a');
  git(repo, 'add', '.'); git(repo, 'commit', '-m', 'A');
  const commitA = git(repo, 'rev-parse', 'HEAD');
  fs.writeFileSync(path.join(repo, 'b.txt'), 'b');
  git(repo, 'add', '.'); git(repo, 'commit', '-m', 'B');
  const commitB = git(repo, 'rev-parse', 'HEAD');
  const env = { MOLECULE_UPDATER_TEST_REMOTE: repo };

  const gitCalls = [];
  const recordingRunner = (argv, opts) => { gitCalls.push({ argv, cwd: opts.cwd }); return runArgv(argv, opts); };
  const ok = await freshCloneAndVerify({
    buildDir: path.join(dir, 'build1'), candidateCommit: commitB, deployedCommit: commitA,
    manifest: { commit: commitB, previousCommit: commitA }, env, runner: recordingRunner,
  });
  // Volume roots may be root-owned while the sidecar is its own UID:
  // every git call must scope safe.directory to its checkout (#35).
  assert.ok(gitCalls.length > 0);
  for (const { argv, cwd } of gitCalls) {
    assert.deepEqual(argv.slice(0, 3), ['git', '-c', `safe.directory=${cwd}`]);
  }
  assert.equal(ok.head, commitB);
  assert.equal(ok.clean, true);

  await assert.rejects(freshCloneAndVerify({
    buildDir: path.join(dir, 'build2'), candidateCommit: commitB, deployedCommit: commitA,
    manifest: { commit: commitB, previousCommit: commitB }, env,
  }), /manifest disagrees.*not an ancestor/);

  // Stale-previous tolerance (live 2026-12-07): manifest previous
  // is a strict ancestor of deployed (repo seeded 78b3a62, running
  // 7b384d2) — accepted, flagged, deployed truth unchanged.
  fs.writeFileSync(path.join(repo, 'c.txt'), 'c');
  git(repo, 'add', '.'); git(repo, 'commit', '-m', 'C');
  const commitC = git(repo, 'rev-parse', 'HEAD');
  const stale = await freshCloneAndVerify({
    buildDir: path.join(dir, 'build2b'), candidateCommit: commitC, deployedCommit: commitB,
    manifest: { commit: commitC, previousCommit: commitA }, env,
  });
  assert.equal(stale.deployedCommit, commitB);
  assert.equal(stale.manifestPreviousStale, commitA);

  // Not a fast-forward (candidate behind deployed).
  await assert.rejects(freshCloneAndVerify({
    buildDir: path.join(dir, 'build3'), candidateCommit: commitA, deployedCommit: commitB, env,
  }), /not a fast-forward/);

  await assert.rejects(freshCloneAndVerify({
    buildDir: path.join(dir, 'build4'), candidateCommit: 'f'.repeat(40),
    deployedCommit: commitA, env,
  }), /not in canonical clone/);
});

function fakeEngine({ permissions = ['update:admin'], candidate = 'c'.repeat(40) } = {}) {
  return {
    async authMe(token) {
      assert.equal(token, 'session-token');
      return { username: 'admin', permissions };
    },
    async status() {
      return { deployment: { commit: 'd'.repeat(40) }, operation: {
        operationId: 'op1', state: 'verifying', candidateCommit: candidate,
        previousCommit: 'a'.repeat(40),
        manifest: { commit: candidate, previousCommit: 'a'.repeat(40), version: '1.0' },
      } };
    },
  };
}

test('approval witnessing: signed, 30m expiry, single-use', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const keys = KeyMaterial.generate();
  let now = new Date('2026-12-07T00:00:00Z');
  const store = new ApprovalStore({ journal, keys, clock: () => now });
  const candidate = 'c'.repeat(40);
  const rec = await store.witness({
    operationId: 'op1', candidateCommit: candidate,
    sessionToken: 'session-token', engine: fakeEngine({ candidate }),
  });
  assert.equal(rec.approver, 'admin');
  // Approval binds running deployed commit, not stale manifest previous.
  assert.equal(rec.previousCommit, 'd'.repeat(40));
  assert.equal(Date.parse(rec.expiresAt) - Date.parse(rec.issuedAt), 30 * 60 * 1000);
  // Session token never journaled.
  assert.ok(!fs.readFileSync(journal.file, 'utf8').includes('session-token'));
  const valid = store.findValid('op1', candidate);
  assert.equal(valid.approvalId, rec.approvalId);
  store.consume(valid);
  assert.equal(store.findValid('op1', candidate), null, 'consumed approval not reusable');
  assert.throws(() => store.consume(valid), /already consumed/);

  // Expiry.
  const rec2 = await store.witness({
    operationId: 'op1', candidateCommit: candidate,
    sessionToken: 'session-token', engine: fakeEngine({ candidate }),
  });
  now = new Date(now.getTime() + 31 * 60 * 1000);
  assert.equal(store.findValid('op1', candidate), null);
  assert.throws(() => store.consume(rec2), /expired/);

  // No update:admin -> refused.
  await assert.rejects(store.witness({
    operationId: 'op1', candidateCommit: candidate, sessionToken: 'session-token',
    engine: fakeEngine({ permissions: ['workflow:read'], candidate }),
  }), /lacks update:admin/);
});

test('signed maintenance envelope: payload hash binds arguments, sequence monotonic', async () => {
  const dir = tmp();
  const keys = KeyMaterial.generate();
  const seen = [];
  const engine = new EngineRpc({
    keys, sequenceStore: new SequenceStore(path.join(dir, 'seq.json')),
    transport: async (req) => {
      seen.push(req);
      return JSON.stringify({ id: req.id, result: { ok: true } });
    },
  });
  await engine.setStage('op1', 'building', 'verifying');
  await engine.setStage('op1', 'preflight', 'building');
  assert.equal(seen[0].params.maintenanceAuth.sequence, 1);
  assert.equal(seen[1].params.maintenanceAuth.sequence, 2);
  const env1 = seen[0].params.maintenanceAuth;
  assert.equal(env1.payloadHash, payloadHashOf(seen[0].params));
  assert.ok(verifyWithRawPublic(keys.rawPublic,
    Buffer.from(maintenanceSigningString(env1), 'utf8'),
    Buffer.from(env1.signature, 'hex')));
  // Altering an argument under a captured envelope breaks payloadHash.
  const altered = { ...seen[0].params, stage: 'promoted' };
  assert.notEqual(payloadHashOf(altered), env1.payloadHash);
  assert.ok(Date.parse(env1.expiresAt) - Date.now() <= 120000);
});

test('auth.me nonce echo required', async () => {
  const noNonce = new EngineRpc({
    transport: async (req) => JSON.stringify({ id: req.id, result: { username: 'a' } }),
  });
  await assert.rejects(noNonce.authMe('tok'), /no nonce echo/);
  const wrongNonce = new EngineRpc({
    transport: async (req) => JSON.stringify({ id: req.id, result: { username: 'a', approvalNonce: 'other' } }),
  });
  await assert.rejects(wrongNonce.authMe('tok'), /nonce mismatch/);
});

test('peercred helper verifies SO_PEERCRED uid against a real unix socket', async () => {
  const dir = tmp();
  const sockPath = path.join(dir, 'engine.sock');
  const server = net.createServer((conn) => {
    let buf = '';
    conn.on('data', (d) => {
      buf += d;
      if (buf.includes('\n')) {
        const req = JSON.parse(buf.split('\n')[0]);
        conn.write(JSON.stringify({ id: req.id, result: { pong: true, method: req.method } }) + '\n');
      }
    });
  });
  await new Promise((r) => server.listen(sockPath, r));
  try {
    const ok = new EngineRpc({ socketPath: sockPath, expectedUid: process.getuid() });
    const result = await ok.ping();
    assert.equal(result.pong, true);
    const wrongUid = new EngineRpc({ socketPath: sockPath, expectedUid: process.getuid() + 4242 });
    await assert.rejects(wrongUid.ping(), /peer uid/);
  } finally {
    server.close();
  }
  // Unchecked peer refused in production.
  assert.throws(() => new EngineRpc({ allowUncheckedPeer: true, env: { MOLECULE_PRODUCTION: '1' } }),
    /refused in production/);
});

test('witness on failed operation: binds live state, clear re-prepare error', async () => {
  // Live 2026-12-07 GUI retry: prepared op had transitioned to
  // failed; witness signed expectedState 'verifying' and surfaced
  // the raw maintenanceAuth mismatch. Now statusLive re-signs with
  // the actual state and witness refuses with a re-prepare message.
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const store = new ApprovalStore({ journal, keys: KeyMaterial.generate() });
  const candidate = 'c'.repeat(40);
  const seenExpected = [];
  const engine = {
    async authMe() { return { username: 'admin', permissions: ['update:admin'] }; },
    async status(operationId, expectedState) {
      seenExpected.push(expectedState);
      if (expectedState !== 'failed') {
        throw new Error(`Signed maintenance auth refused: maintenanceAuth.expectedState '${expectedState}' does not match current state 'failed'`);
      }
      return { operation: { operationId, state: 'failed', candidateCommit: candidate,
        manifest: { commit: candidate } } };
    },
  };
  // statusLive helper path (fake has no statusLive method).
  const { statusLive } = await import('../lib/engine-rpc.mjs');
  engine.statusLive = (id, hint) => statusLive({ status: engine.status }, id, hint);
  await assert.rejects(store.witness({
    operationId: 'op-failed', candidateCommit: candidate,
    sessionToken: 'session-token', engine,
  }), /is failed, not verifying; it cannot be approved or retried — check for updates again to prepare a fresh operation/);
  assert.deepEqual(seenExpected, ['verifying', 'failed']);
});

test('EngineRpc.statusLive re-signs with live state on mismatch', async () => {
  const dir = tmp();
  const keys = KeyMaterial.generate();
  const seen = [];
  const engine = new EngineRpc({
    keys, sequenceStore: new SequenceStore(path.join(dir, 'seq.json')),
    transport: async (req) => {
      seen.push(req.params.maintenanceAuth.expectedState);
      if (req.params.maintenanceAuth.expectedState !== 'failed') {
        return JSON.stringify({ id: req.id, error: { code: 'DENIED',
          message: "Signed maintenance auth refused: maintenanceAuth.expectedState 'verifying' does not match current state 'failed'" } });
      }
      return JSON.stringify({ id: req.id, result: { apiVersion: 1, ok: true,
        data: { operation: { operationId: 'op1', state: 'failed' } } } });
    },
  });
  const status = await engine.statusLive('op1', 'verifying');
  assert.equal(status.operation.state, 'failed');
  assert.deepEqual(seen, ['verifying', 'failed']);
});

test('findValid: latest approval only, older never resurrects', async () => {
  const dir = tmp();
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const keys = KeyMaterial.generate();
  const store = new ApprovalStore({ journal, keys });
  const candidate = 'c'.repeat(40);
  const older = await store.witness({
    operationId: 'op1', candidateCommit: candidate,
    sessionToken: 'session-token', engine: fakeEngine({ candidate }),
  });
  const newer = await store.witness({
    operationId: 'op1', candidateCommit: candidate,
    sessionToken: 'session-token', engine: fakeEngine({ candidate }),
  });
  assert.equal(store.findValid('op1', candidate).approvalId, newer.approvalId);
  store.consume(newer);
  assert.equal(store.findValid('op1', candidate), null,
    'consumed latest must not fall back to older unconsumed approval');
  assert.ok(older.approvalId !== newer.approvalId);
  // Latest naming another candidate also blocks the older one.
  const other = 'e'.repeat(40);
  await store.witness({
    operationId: 'op1', candidateCommit: other,
    sessionToken: 'session-token', engine: fakeEngine({ candidate: other }),
  });
  assert.equal(store.findValid('op1', candidate), null);
});
