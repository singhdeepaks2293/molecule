// Signing-key + snapshot-key material and the encrypted key bundle
// (plan D2 key rotation / key-loss recovery, v0.6 correction 5,
// v0.7 clarification 2).
//
// Key files (signing-key volume, sidecar-only):
//   ed25519-private.pem   PKCS#8 PEM, 0600
//   snapshot-key.hex      32 random bytes hex, 0600
// Control volume (app RO):
//   update-public-key.hex raw 32-byte Ed25519 public key, lowercase hex
// Fingerprint = SHA-256 hex of the raw public key.
//
// Bundle v1: scrypt N=32768 r=8 p=1, 32-byte key, 16-byte salt,
// AES-256-GCM, 12-byte nonce, AAD = canonical header. Stored KDF
// parameters must equal the v1 values exactly; any deviation refuses
// before any KDF work. Input capped at 64 KiB.
import {
  generateKeyPairSync, createPrivateKey, createPublicKey, sign as cryptoSign,
  verify as cryptoVerify, randomBytes, scryptSync, createCipheriv, createDecipheriv,
  timingSafeEqual,
} from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { canonicalJSON, sha256hex, atomicWriteFile, nowISO, parseStrictObject, exactFields } from './canonical.mjs';

export const PRIVATE_KEY_FILE = 'ed25519-private.pem';
export const SNAPSHOT_KEY_FILE = 'snapshot-key.hex';
export const PUBLIC_KEY_FILE = 'update-public-key.hex';

export const BUNDLE_FORMAT = 'molecule-key-bundle';
export const BUNDLE_VERSION = 1;
export const BUNDLE_KDF = Object.freeze({ name: 'scrypt', N: 32768, r: 8, p: 1, keyLen: 32 });
export const BUNDLE_MAX_BYTES = 64 * 1024;

export function rawPublicKey(publicKeyObject) {
  const der = publicKeyObject.export({ type: 'spki', format: 'der' });
  return der.subarray(der.length - 32);
}
export function publicKeyFromRaw(raw) {
  const prefix = Buffer.from('302a300506032b6570032100', 'hex');
  return createPublicKey({ key: Buffer.concat([prefix, raw]), format: 'der', type: 'spki' });
}
export const fingerprintOf = (rawPub) => sha256hex(rawPub);

export class KeyMaterial {
  constructor(privateKeyObject, snapshotKey) {
    this.privateKey = privateKeyObject;
    this.publicKey = createPublicKey(privateKeyObject);
    this.rawPublic = rawPublicKey(this.publicKey);
    this.fingerprint = fingerprintOf(this.rawPublic);
    this.snapshotKey = snapshotKey; // Buffer 32
    this.snapshotFingerprint = sha256hex(snapshotKey);
  }
  sign(bytes) { return cryptoSign(null, bytes, this.privateKey); }
  signHex(bytes) { return this.sign(bytes).toString('hex'); }
  verify(bytes, sig) { return verifyWithRawPublic(this.rawPublic, bytes, sig); }

  static generate() {
    const { privateKey } = generateKeyPairSync('ed25519');
    return new KeyMaterial(privateKey, randomBytes(32));
  }
  static fromPem(pem, snapshotKey) {
    return new KeyMaterial(createPrivateKey(pem), snapshotKey);
  }
  privatePem() { return this.privateKey.export({ type: 'pkcs8', format: 'pem' }); }

  saveTo(keysDir) {
    fs.mkdirSync(keysDir, { recursive: true, mode: 0o700 });
    atomicWriteFile(path.join(keysDir, PRIVATE_KEY_FILE), this.privatePem(), 0o600);
    atomicWriteFile(path.join(keysDir, SNAPSHOT_KEY_FILE), this.snapshotKey.toString('hex') + '\n', 0o600);
  }
  static loadFrom(keysDir) {
    const pem = fs.readFileSync(path.join(keysDir, PRIVATE_KEY_FILE), 'utf8');
    const snapHex = fs.readFileSync(path.join(keysDir, SNAPSHOT_KEY_FILE), 'utf8').trim();
    if (!/^[0-9a-f]{64}$/.test(snapHex)) throw new Error('snapshot key file malformed');
    return KeyMaterial.fromPem(pem, Buffer.from(snapHex, 'hex'));
  }
  static existsIn(keysDir) {
    return fs.existsSync(path.join(keysDir, PRIVATE_KEY_FILE)) &&
      fs.existsSync(path.join(keysDir, SNAPSHOT_KEY_FILE));
  }
  writePublicTo(controlDir) {
    atomicWriteFile(path.join(controlDir, PUBLIC_KEY_FILE), this.rawPublic.toString('hex') + '\n', 0o644);
  }
}

export function verifyWithRawPublic(rawPub, bytes, sig) {
  try { return cryptoVerify(null, bytes, publicKeyFromRaw(rawPub), sig); }
  catch { return false; }
}
export function readPublicKeyHex(controlDir) {
  const hex = fs.readFileSync(path.join(controlDir, PUBLIC_KEY_FILE), 'utf8').trim();
  if (!/^[0-9a-f]{64}$/.test(hex)) throw new Error('public key file malformed');
  return Buffer.from(hex, 'hex');
}

// --- snapshot encryption (AES-256-GCM, snapshot key) -----------------
export function encryptWithSnapshotKey(snapshotKey, plaintext, aadObject) {
  const nonce = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', snapshotKey, nonce);
  cipher.setAAD(Buffer.from(canonicalJSON(aadObject), 'utf8'));
  const ct = Buffer.concat([cipher.update(plaintext), cipher.final()]);
  return {
    format: 'molecule-snapshot', version: 1,
    nonce: nonce.toString('base64'), ciphertext: ct.toString('base64'),
    tag: cipher.getAuthTag().toString('base64'), aad: aadObject,
  };
}
export function decryptWithSnapshotKey(snapshotKey, envelope) {
  const decipher = createDecipheriv('aes-256-gcm', snapshotKey, Buffer.from(envelope.nonce, 'base64'));
  decipher.setAAD(Buffer.from(canonicalJSON(envelope.aad), 'utf8'));
  decipher.setAuthTag(Buffer.from(envelope.tag, 'base64'));
  return Buffer.concat([decipher.update(Buffer.from(envelope.ciphertext, 'base64')), decipher.final()]);
}

// --- passphrase -------------------------------------------------------
// Generated by default: 26 Crockford-base32 chars (~130 bits), shown
// once, stored separately from the bundle. Operator-chosen alternative
// minimum 20 characters enforced at creation.
const CROCKFORD = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
export function generatePassphrase() {
  const bytes = randomBytes(26);
  let out = '';
  for (const b of bytes) out += CROCKFORD[b & 31]; // 256 % 32 == 0: unbiased
  return out;
}
export function assertPassphrasePolicy(passphrase, { generated = false } = {}) {
  if (typeof passphrase !== 'string' || passphrase.length === 0) throw new Error('passphrase required');
  if (!generated && passphrase.length < 20) {
    throw new Error('operator-chosen bundle passphrase must be at least 20 characters (generated default is 26 Crockford-base32)');
  }
}

// --- bundle create / restore ------------------------------------------
const HEADER_FIELDS = ['format', 'version', 'kdf', 'salt', 'nonce', 'publicKeyFingerprint',
  'snapshotKeyFingerprint', 'createdAt'];
const BUNDLE_FIELDS = [...HEADER_FIELDS, 'ciphertext', 'tag'];

export function createKeyBundle(keys, { passphrase, generated = false, adoptionRecordHash, clock = () => new Date() }) {
  assertPassphrasePolicy(passphrase, { generated });
  const salt = randomBytes(16);
  const nonce = randomBytes(12);
  const header = {
    format: BUNDLE_FORMAT, version: BUNDLE_VERSION,
    kdf: { ...BUNDLE_KDF }, salt: salt.toString('base64'), nonce: nonce.toString('base64'),
    publicKeyFingerprint: keys.fingerprint,
    snapshotKeyFingerprint: keys.snapshotFingerprint,
    createdAt: nowISO(clock()),
  };
  const plaintext = Buffer.from(canonicalJSON({
    privateKeyPem: keys.privatePem(),
    snapshotKeyHex: keys.snapshotKey.toString('hex'),
    publicKeyFingerprint: keys.fingerprint,
    snapshotKeyFingerprint: keys.snapshotFingerprint,
    adoptionRecordHash,
  }), 'utf8');
  const derived = scryptSync(passphrase, salt, BUNDLE_KDF.keyLen,
    { N: BUNDLE_KDF.N, r: BUNDLE_KDF.r, p: BUNDLE_KDF.p, maxmem: 128 * 1024 * 1024 });
  const cipher = createCipheriv('aes-256-gcm', derived, nonce);
  cipher.setAAD(Buffer.from(canonicalJSON(header), 'utf8'));
  const ct = Buffer.concat([cipher.update(plaintext), cipher.final()]);
  const bundle = { ...header, ciphertext: ct.toString('base64'), tag: cipher.getAuthTag().toString('base64') };
  const text = canonicalJSON(bundle) + '\n';
  return { bundle, text, bundleHash: sha256hex(text) };
}

// Restore validates format/version, exact KDF parameters (before any
// KDF work), size cap, GCM tag, and fingerprints. Returns KeyMaterial
// plus the adoption record hash; caller compares fingerprints against
// journal/control before signing anything.
export function restoreKeyBundle(text, passphrase, { revokedFingerprints = [] } = {}) {
  if (Buffer.byteLength(text) > BUNDLE_MAX_BYTES) throw new Error('key bundle exceeds 64 KiB cap');
  const bundle = parseStrictObject(text, 'key bundle');
  exactFields(bundle, BUNDLE_FIELDS, 'key bundle');
  if (bundle.format !== BUNDLE_FORMAT) throw new Error('key bundle format not recognised');
  if (bundle.version !== BUNDLE_VERSION) throw new Error(`key bundle version ${bundle.version} unsupported`);
  exactFields(bundle.kdf, ['name', 'N', 'r', 'p', 'keyLen'], 'key bundle kdf');
  for (const k of Object.keys(BUNDLE_KDF)) {
    if (bundle.kdf[k] !== BUNDLE_KDF[k]) {
      throw new Error(`key bundle KDF parameter ${k}=${bundle.kdf[k]} deviates from v1 (${BUNDLE_KDF[k]}); refusing before KDF work`);
    }
  }
  const salt = Buffer.from(bundle.salt, 'base64');
  const nonce = Buffer.from(bundle.nonce, 'base64');
  if (salt.length !== 16) throw new Error('key bundle salt must be 16 bytes');
  if (nonce.length !== 12) throw new Error('key bundle nonce must be 12 bytes');
  if (revokedFingerprints.includes(bundle.publicKeyFingerprint)) {
    throw new Error('key bundle fingerprint is revoked (superseded by key replacement)');
  }
  const header = {};
  for (const f of HEADER_FIELDS) header[f] = bundle[f];
  const derived = scryptSync(passphrase, salt, BUNDLE_KDF.keyLen,
    { N: BUNDLE_KDF.N, r: BUNDLE_KDF.r, p: BUNDLE_KDF.p, maxmem: 128 * 1024 * 1024 });
  const decipher = createDecipheriv('aes-256-gcm', derived, nonce);
  decipher.setAAD(Buffer.from(canonicalJSON(header), 'utf8'));
  decipher.setAuthTag(Buffer.from(bundle.tag, 'base64'));
  let plaintext;
  try {
    plaintext = Buffer.concat([decipher.update(Buffer.from(bundle.ciphertext, 'base64')), decipher.final()]);
  } catch { throw new Error('key bundle authentication failed (wrong passphrase or tampered bundle)'); }
  const inner = JSON.parse(plaintext.toString('utf8'));
  const keys = KeyMaterial.fromPem(inner.privateKeyPem, Buffer.from(inner.snapshotKeyHex, 'hex'));
  const eq = (a, b) => a.length === b.length && timingSafeEqual(Buffer.from(a), Buffer.from(b));
  if (!eq(keys.fingerprint, bundle.publicKeyFingerprint) || !eq(keys.fingerprint, inner.publicKeyFingerprint)) {
    throw new Error('key bundle public-key fingerprint mismatch');
  }
  if (!eq(keys.snapshotFingerprint, bundle.snapshotKeyFingerprint) ||
      !eq(keys.snapshotFingerprint, inner.snapshotKeyFingerprint)) {
    throw new Error('key bundle snapshot-key fingerprint mismatch');
  }
  return { keys, adoptionRecordHash: inner.adoptionRecordHash, createdAt: bundle.createdAt };
}
