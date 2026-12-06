// Key-bundle format v1 tests (plan D2 correction 5, Testing):
// exact KDF parameters refused before KDF work, header tamper,
// oversized bundle, passphrase floor, standalone decrypt, and
// cross-compatibility with the sidecar library when present.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import {
  decryptBundle, encryptBundle, generateBundlePassphrase,
  validateBundleHeader, validateOperatorPassphrase,
} from "../../scripts/adopt/lib.mjs";

const PLAINTEXT = {
  privateKeyPem: "-----BEGIN PRIVATE KEY-----\nfixture\n-----END PRIVATE KEY-----\n",
  snapshotKeyHex: "ab".repeat(32),
  publicKeyFingerprint: "a".repeat(64),
  snapshotKeyFingerprint: "b".repeat(64),
  adoptionRecordHash: "c".repeat(64),
};
const PASS = generateBundlePassphrase();

test("generated passphrase is 26 Crockford-base32 chars", () => {
  assert.match(PASS, /^[0-9ABCDEFGHJKMNPQRSTVWXYZ]{26}$/);
  assert.notEqual(generateBundlePassphrase(), generateBundlePassphrase());
});

test("operator passphrase floor is 20 characters", () => {
  assert.equal(validateOperatorPassphrase("short").ok, false);
  assert.equal(validateOperatorPassphrase("x".repeat(20)).ok, true);
});

test("standalone encrypt/decrypt round-trip", () => {
  const bundle = encryptBundle(PLAINTEXT, PASS);
  const dec = decryptBundle(JSON.stringify(bundle), PASS);
  assert.equal(dec.plaintext.privateKeyPem, PLAINTEXT.privateKeyPem);
  assert.equal(dec.header.publicKeyFingerprint, PLAINTEXT.publicKeyFingerprint);
});

test("wrong passphrase refuses", () => {
  const bundle = encryptBundle(PLAINTEXT, PASS);
  assert.throws(() => decryptBundle(JSON.stringify(bundle), "wrong-passphrase-value"), /decryption failed/);
});

test("any scrypt parameter deviation refuses before KDF work", () => {
  const bundle = encryptBundle(PLAINTEXT, PASS);
  for (const mutate of [
    (b) => { b.kdf.N = 16384; },   // lower
    (b) => { b.kdf.N = 1048576; }, // higher / resource exhaustion
    (b) => { b.kdf.r = 16; },
    (b) => { b.kdf.p = 2; },
    (b) => { b.kdf.keyLen = 16; },
    (b) => { b.version = 2; },
    (b) => { b.format = "other"; },
    (b) => { b.extra = true; },
  ]) {
    const copy = JSON.parse(JSON.stringify(bundle));
    mutate(copy);
    assert.equal(validateBundleHeader(copy).ok, false);
    assert.throws(() => decryptBundle(JSON.stringify(copy), PASS), /refused/);
  }
});

test("header tamper fails GCM authentication (AAD)", () => {
  const bundle = encryptBundle(PLAINTEXT, PASS);
  bundle.publicKeyFingerprint = "d".repeat(64);
  assert.throws(() => decryptBundle(JSON.stringify(bundle), PASS), /decryption failed/);
});

test("oversized bundle refused before parse/KDF", () => {
  const big = JSON.stringify({ pad: "x".repeat(70 * 1024) });
  assert.throws(() => decryptBundle(big, PASS), /64 KiB|exceeds/);
});

test("cross-compatibility with sidecar library bundle format", async (t) => {
  const path = new URL("../../scripts/updater/lib/keybundle.mjs", import.meta.url);
  if (!existsSync(path)) {
    t.skip("scripts/updater/lib/keybundle.mjs not present yet");
    return;
  }
  const kb = await import(path.href);
  const keys = kb.KeyMaterial.generate();
  const pass = kb.generatePassphrase();
  const { text } = kb.createKeyBundle(keys, {
    passphrase: pass, generated: true, adoptionRecordHash: "a".repeat(64),
  });
  // Sidecar-produced bundle decrypts standalone (no app needed).
  const dec = decryptBundle(text, pass);
  assert.equal(dec.plaintext.publicKeyFingerprint, keys.fingerprint);
  // Standalone-produced bundle restores through the sidecar library.
  const bundle = encryptBundle({
    privateKeyPem: keys.privatePem(),
    snapshotKeyHex: keys.snapshotKey.toString("hex"),
    publicKeyFingerprint: keys.fingerprint,
    snapshotKeyFingerprint: keys.snapshotFingerprint,
    adoptionRecordHash: "b".repeat(64),
  }, pass);
  const restored = kb.restoreKeyBundle(JSON.stringify(bundle), pass);
  assert.equal(restored.keys.fingerprint, keys.fingerprint);
  // Revoked bundle refused by sidecar restore.
  assert.throws(
    () => kb.restoreKeyBundle(text, pass, { revokedFingerprints: [keys.fingerprint] }),
    /revoked/);
});
