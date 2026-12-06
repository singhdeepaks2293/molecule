// Canonical JSON + hashing + durable file helpers (plan D2/D6).
// Canonical form: UTF-8, keys sorted lexicographically at every level,
// no whitespace, integers in decimal, strings JSON-escaped minimally,
// hashes lowercase hex. This is the one canonicalisation used for the
// journal hash chain, attestation signing, maintenance payload hashes,
// approval records and snapshot/bundle associated data.
import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

export function canonicalJSON(value) {
  if (value === null) return 'null';
  const t = typeof value;
  if (t === 'boolean') return value ? 'true' : 'false';
  if (t === 'number') {
    if (!Number.isFinite(value)) throw new TypeError('canonical JSON: non-finite number');
    if (Number.isInteger(value)) {
      if (!Number.isSafeInteger(value)) throw new TypeError('canonical JSON: unsafe integer');
      return String(value);
    }
    throw new TypeError('canonical JSON: non-integer number (integer-only, Qwen obs 1)');
  }
  if (t === 'string') return JSON.stringify(value);
  if (Array.isArray(value)) return '[' + value.map(canonicalJSON).join(',') + ']';
  if (t === 'object') {
    const keys = Object.keys(value).sort();
    const parts = [];
    for (const k of keys) {
      if (value[k] === undefined) throw new TypeError(`canonical JSON: undefined field ${k}`);
      parts.push(JSON.stringify(k) + ':' + canonicalJSON(value[k]));
    }
    return '{' + parts.join(',') + '}';
  }
  throw new TypeError(`canonical JSON: unsupported type ${t}`);
}

export function sha256hex(data) {
  return createHash('sha256').update(data).digest('hex');
}

export function sha256File(file) {
  return sha256hex(fs.readFileSync(file));
}

export const GENESIS_HASH = '0'.repeat(64);
export const isHex64 = (s) => typeof s === 'string' && /^[0-9a-f]{64}$/.test(s);
export const isCommit = (s) => typeof s === 'string' && /^[0-9a-f]{40}$/.test(s);
export const nowISO = (d = new Date()) => d.toISOString().replace(/\.\d{3}Z$/, 'Z');
export const randomId = (prefix = '') => prefix + randomBytes(16).toString('hex');

export function fsyncDir(dir) {
  const fd = fs.openSync(dir, 'r');
  try { fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
}

// Atomic durable write: temp in same dir, fsync, rename, fsync dir.
export function atomicWriteFile(file, data, mode = 0o644) {
  const dir = path.dirname(file);
  fs.mkdirSync(dir, { recursive: true });
  const tmp = path.join(dir, `.tmp-${path.basename(file)}-${randomBytes(6).toString('hex')}`);
  const fd = fs.openSync(tmp, 'w', mode);
  try {
    fs.writeSync(fd, data);
    fs.fsyncSync(fd);
  } finally { fs.closeSync(fd); }
  fs.renameSync(tmp, file);
  fsyncDir(dir);
}

export function readJSONFile(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

// Strict top-level duplicate-key detection for security objects
// (attestation, marker, bundle header): JSON.parse silently keeps the
// last duplicate, which the plan defines as invalid, never ignored.
export function parseStrictObject(text, what = 'object') {
  const obj = JSON.parse(text);
  if (obj === null || typeof obj !== 'object' || Array.isArray(obj)) {
    throw new Error(`${what}: not a JSON object`);
  }
  const keys = topLevelKeys(text);
  const seen = new Set();
  for (const k of keys) {
    if (seen.has(k)) throw new Error(`${what}: duplicate field ${k}`);
    seen.add(k);
  }
  return obj;
}

function topLevelKeys(text) {
  const keys = [];
  let i = 0, depth = 0;
  const n = text.length;
  const skipWs = () => { while (i < n && /\s/.test(text[i])) i++; };
  const readString = () => {
    let j = i + 1, out = '';
    while (j < n) {
      const c = text[j];
      if (c === '\\') { out += JSON.parse(text.slice(i, j + 2)); j += 2; continue; }
      if (c === '"') { i = j + 1; return out; }
      out += c; j++;
    }
    throw new Error('unterminated string');
  };
  skipWs();
  if (text[i] !== '{') return keys;
  i++; depth = 1;
  while (i < n && depth > 0) {
    skipWs();
    const c = text[i];
    if (c === '"') {
      const s = readString();
      skipWs();
      if (depth === 1 && text[i] === ':') keys.push(s);
      continue;
    }
    if (c === '{' || c === '[') depth++;
    else if (c === '}' || c === ']') depth--;
    i++;
  }
  return keys;
}

export function exactFields(obj, fields, what) {
  const got = Object.keys(obj).sort();
  const want = [...fields].sort();
  if (got.length !== want.length || got.some((k, idx) => k !== want[idx])) {
    throw new Error(`${what}: fields must be exactly [${want.join(',')}], got [${got.join(',')}]`);
  }
}
