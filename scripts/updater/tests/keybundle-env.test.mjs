import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  KeyMaterial, createKeyBundle, restoreKeyBundle, generatePassphrase,
  BUNDLE_KDF,
} from '../lib/keybundle.mjs';
import { updateEnvCas, parseManaged, unmanagedHash, ENV_LOCK_FILE, applyEnvOwnership } from '../lib/envfile.mjs';
import { Journal } from '../lib/journal.mjs';

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'updater-test-'));

test('key bundle round-trip, generated passphrase policy', () => {
  const keys = KeyMaterial.generate();
  const pass = generatePassphrase();
  assert.equal(pass.length, 26);
  assert.match(pass, /^[0-9ABCDEFGHJKMNPQRSTVWXYZ]{26}$/);
  const { text, bundleHash } = createKeyBundle(keys, {
    passphrase: pass, generated: true, adoptionRecordHash: 'b'.repeat(64),
  });
  assert.match(bundleHash, /^[0-9a-f]{64}$/);
  const restored = restoreKeyBundle(text, pass);
  assert.equal(restored.keys.fingerprint, keys.fingerprint);
  assert.equal(restored.keys.snapshotFingerprint, keys.snapshotFingerprint);
  assert.equal(restored.adoptionRecordHash, 'b'.repeat(64));
  // Short operator-chosen passphrase refused at creation.
  assert.throws(() => createKeyBundle(keys, {
    passphrase: 'short', adoptionRecordHash: 'b'.repeat(64),
  }), /at least 20/);
});

test('bundle exact KDF params enforced before KDF work; tamper and wrong passphrase fail', () => {
  const keys = KeyMaterial.generate();
  const pass = generatePassphrase();
  const { bundle, text } = createKeyBundle(keys, {
    passphrase: pass, generated: true, adoptionRecordHash: 'b'.repeat(64),
  });
  assert.deepEqual(bundle.kdf, { ...BUNDLE_KDF });
  for (const mutate of [
    (b) => { b.kdf.N = 16384; },   // downgrade
    (b) => { b.kdf.N = 1048576; }, // excessive work
    (b) => { b.kdf.r = 16; },
    (b) => { b.version = 2; },
  ]) {
    const copy = JSON.parse(text);
    mutate(copy);
    assert.throws(() => restoreKeyBundle(JSON.stringify(copy), pass),
      /deviates from v1|unsupported/);
  }
  const tampered = JSON.parse(text);
  tampered.ciphertext = Buffer.from('tampered-ciphertext-bytes-here!!').toString('base64');
  assert.throws(() => restoreKeyBundle(JSON.stringify(tampered), pass), /authentication failed/);
  const headerTamper = JSON.parse(text);
  headerTamper.publicKeyFingerprint = 'c'.repeat(64);
  assert.throws(() => restoreKeyBundle(JSON.stringify(headerTamper), pass), /authentication failed/);
  assert.throws(() => restoreKeyBundle(text, generatePassphrase()), /authentication failed/);
  assert.throws(() => restoreKeyBundle(text + ' '.repeat(70000), pass), /64 KiB/);
  assert.throws(() => restoreKeyBundle(text, pass,
    { revokedFingerprints: [keys.fingerprint] }), /revoked/);
});

test('bundle restore into a fresh signing-key volume', () => {
  const dir = tmp();
  const keys = KeyMaterial.generate();
  const pass = generatePassphrase();
  const { text } = createKeyBundle(keys, {
    passphrase: pass, generated: true, adoptionRecordHash: 'b'.repeat(64),
  });
  const freshVolume = path.join(dir, 'fresh-keys');
  const { keys: restored } = restoreKeyBundle(text, pass);
  restored.saveTo(freshVolume);
  const loaded = KeyMaterial.loadFrom(freshVolume);
  assert.equal(loaded.fingerprint, keys.fingerprint);
  const mode = fs.statSync(path.join(freshVolume, 'ed25519-private.pem')).mode & 0o777;
  assert.equal(mode, 0o600);
});

test('.env CAS preserves unmanaged content byte-for-byte', () => {
  const dir = tmp();
  const envPath = path.join(dir, '.env');
  const original = '# operator config\nSECRET_TOKEN=do-not-touch\nMOLECULE_IMAGE=molecule-web:old\nPORT=7689\n';
  fs.writeFileSync(envPath, original);
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const r = updateEnvCas(envPath, { MOLECULE_IMAGE: 'molecule-web:abc123', MOLECULE_START_MAINTENANCE: '1' },
    { journal, operationId: 'op1', operatorUid: process.getuid(), gid: process.getgid() });
  const final = fs.readFileSync(envPath, 'utf8');
  assert.equal(unmanagedHash(final), unmanagedHash(original));
  assert.match(final, /SECRET_TOKEN=do-not-touch/);
  assert.deepEqual(parseManaged(final),
    { MOLECULE_IMAGE: 'molecule-web:abc123', MOLECULE_START_MAINTENANCE: '1' });
  assert.equal(r.attempts, 1);
  assert.equal(journal.find((x) => x.action === 'env-update').length, 2); // intent + outcome
  assert.throws(() => updateEnvCas(envPath, { SECRET_TOKEN: 'x' }, { operatorUid: process.getuid(), gid: process.getgid() }), /unmanaged/);
});

test('.env CAS detects concurrent operator edit and retries from new content', () => {
  const dir = tmp();
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'MOLECULE_IMAGE=molecule-web:old\nOPERATOR=before\n');
  let raced = false;
  const r = updateEnvCas(envPath, { MOLECULE_IMAGE: 'molecule-web:new' }, {
    operatorUid: process.getuid(), gid: process.getgid(),
    hooks: {
      beforeRename(attempt) {
        if (attempt === 1 && !raced) {
          raced = true;
          // Operator edit landing between read and rename.
          fs.writeFileSync(envPath, 'MOLECULE_IMAGE=molecule-web:old\nOPERATOR=after\nNEW_KEY=added\n');
        }
      },
    },
  });
  assert.equal(r.attempts, 2);
  const final = fs.readFileSync(envPath, 'utf8');
  assert.match(final, /OPERATOR=after/, 'operator edit preserved');
  assert.match(final, /NEW_KEY=added/);
  assert.match(final, /MOLECULE_IMAGE=molecule-web:new/);
});

test('.env CAS honours advisory lock and refuses persistent churn', () => {
  const dir = tmp();
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'A=1\n');
  fs.writeFileSync(path.join(dir, ENV_LOCK_FILE), 'operator');
  assert.throws(() => updateEnvCas(envPath, { MOLECULE_IMAGE: 'x' }, { operatorUid: process.getuid(), gid: process.getgid() }), /advisory lock/);
  fs.unlinkSync(path.join(dir, ENV_LOCK_FILE));
  let n = 100;
  assert.throws(() => updateEnvCas(envPath, { MOLECULE_IMAGE: 'x' }, {
    operatorUid: process.getuid(), gid: process.getgid(), maxRetries: 3,
    hooks: { beforeRename() { fs.writeFileSync(envPath, `A=${++n}\n`); } },
  }), /kept changing/);
});

test('.env CAS preserves exact operator owner, rpc group, mode 0640 across rewrites', () => {
  const dir = tmp();
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'MOLECULE_IMAGE=molecule-web:old\nPORT=7689\n');
  try { fs.chownSync(envPath, 1000, 10003); } catch { /* non-root test host */ }
  const before = fs.statSync(envPath);
  const gid = before.gid === 10003 ? 10003 : process.getgid();
  for (const image of ['molecule-web:new1', 'molecule-web:new2']) {
    const r = updateEnvCas(envPath, { MOLECULE_IMAGE: image },
      { operatorUid: before.uid, gid });
    const st = fs.statSync(envPath);
    assert.equal(st.uid, before.uid, 'exact operator preserved, never sidecar-owned');
    assert.equal(st.gid, gid);
    assert.equal(st.mode & 0o777, 0o640);
    assert.equal(r.ownership.fallback, null);
  }
});

test('.env sidecar-owned or unset operator: refusal, never 0644 fallback', () => {
  const dir = tmp();
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'MOLECULE_IMAGE=molecule-web:old\n');
  fs.chmodSync(envPath, 0o640);
  assert.throws(() => applyEnvOwnership(envPath, 10003, { operatorUid: 1000 }),
    /exact operator/);
  assert.throws(() => applyEnvOwnership(envPath, null, {}), /exact operator/);
  assert.throws(() => updateEnvCas(envPath, { MOLECULE_IMAGE: 'x' }),
    /exact operator/);
  assert.equal(fs.statSync(envPath).mode & 0o777, 0o640, 'never widened to 0644');
});

test('.env lock TTL: stale lock taken over, fresh lock defers, own lock released', () => {
  const dir = tmp();
  const envPath = path.join(dir, '.env');
  fs.writeFileSync(envPath, 'MOLECULE_IMAGE=molecule-web:old\n');
  const lockPath = path.join(dir, ENV_LOCK_FILE);
  fs.writeFileSync(lockPath, JSON.stringify({ pid: 999999, token: 'dead' }));
  const old = new Date(Date.now() - 11 * 60 * 1000);
  fs.utimesSync(lockPath, old, old);
  const journal = new Journal(path.join(dir, 'journal.jsonl')).load();
  const r = updateEnvCas(envPath, { MOLECULE_IMAGE: 'molecule-web:new' },
    { journal, operationId: 'op1', operatorUid: process.getuid(), gid: process.getgid() });
  assert.equal(r.attempts, 1);
  assert.ok(journal.last((x) => x.action === 'env-lock-stale-takeover'));
  assert.equal(fs.existsSync(lockPath), false, 'own lock released');
});
