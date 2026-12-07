import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { loadConfig, volumeName } from '../lib/config.mjs';
import { auditHelperSpec, demuxDockerLogs, helperSpec, HELPER_USER } from '../lib/docker.mjs';
import { UpdateOrchestrator } from '../lib/orchestrator.mjs';

const HELPER_ID = 'sha256:' + '3'.repeat(64);

test('volume names are project-prefixed (logical name = empty volume)', () => {
  const cfg = loadConfig({ COMPOSE_PROJECT_NAME: 'molecule' });
  assert.equal(cfg.dataVolumeName, 'molecule_molecule-data');
  assert.equal(cfg.backupsVolumeName, 'molecule_molecule-updater-backups');
  assert.equal(loadConfig({ MOLECULE_DATA_VOLUME: 'custom' }).dataVolumeName, 'custom');
  assert.equal(volumeName(null, null, 'molecule-data'), 'molecule-data');
  const compose = fs.readFileSync(new URL('../../../docker-compose.web.yml', import.meta.url), 'utf8');
  assert.match(compose, /MOLECULE_DATA_VOLUME: "\$\{COMPOSE_PROJECT_NAME:-molecule\}_molecule-data"/);
  assert.match(compose, /MOLECULE_COMPOSE_PROJECT:/);
});

test('helper one-off runs as engine uid, audit enforces it', () => {
  const spec = helperSpec({ helperImageId: HELPER_ID, cmd: ['--db-operation-evidence', '/data/molecule.db'],
    mounts: [{ Type: 'volume', Source: 'molecule_molecule-data', Target: '/data', ReadOnly: true }] });
  assert.equal(spec.User, '10002:10003');
  assert.equal(HELPER_USER, '10002:10003');
  assert.equal(auditHelperSpec(spec, { helperImageId: HELPER_ID }), true);
  spec.User = '0:0';
  assert.throws(() => auditHelperSpec(spec, { helperImageId: HELPER_ID }), /engine 10002:10003/);
});

test('docker log demux strips multiplex frame headers', () => {
  const frame = (stream, text) => {
    const body = Buffer.from(text);
    const head = Buffer.alloc(8); head[0] = stream; head.writeUInt32BE(body.length, 4);
    return Buffer.concat([head, body]);
  };
  const raw = Buffer.concat([frame(2, '{"ok":false,"error":"no db"}\n'), frame(1, 'out\n')]);
  assert.equal(demuxDockerLogs(raw), '{"ok":false,"error":"no db"}\nout\n');
  assert.equal(demuxDockerLogs(Buffer.from('plain\n')), 'plain\n');
});

test('dbEvidence helper failure surfaces volume, uid and helper output', async () => {
  const orch = Object.create(UpdateOrchestrator.prototype);
  orch.cfg = { helperImageId: HELPER_ID, dataVolumeName: 'molecule_molecule-data' };
  orch.engine = { status: async () => { throw new Error('engine gated'); } };
  orch.helperOneOff = async (op, action, { cmd, mounts }) => {
    assert.equal(action, 'db-evidence-read');
    assert.deepEqual(cmd, ['--db-operation-evidence', '/data/molecule.db']);
    assert.equal(mounts[0].Source, 'molecule_molecule-data');
    assert.equal(mounts[0].ReadOnly, true);
    return { exitCode: 1, logs: '{"ok":false,"error":"cannot open /data/molecule.db"}' };
  };
  await assert.rejects(() => orch.dbEvidence(null),
    /db evidence helper exit 1 \(volume molecule_molecule-data:\/data ro, user 10002:10003; engine status: engine gated\): \{"ok":false,"error":"cannot open \/data\/molecule\.db"\}/);
});
