// Append-only hash-chained journal (plan D6).
// Record: {seq, ts, operationId, kind, action?, ...payload, prevHash, recordHash}
// recordHash = SHA256("molecule-journal-v1\n" + prevHash + "\n" +
//              canonicalJSON(record without recordHash))
// Sequences start at 1; genesis prevHash is 64 zero hex digits.
// Every append is fsynced before returning: intent records are durable
// before the external action they describe is issued.
import fs from 'node:fs';
import path from 'node:path';
import { canonicalJSON, sha256hex, GENESIS_HASH, nowISO, fsyncDir } from './canonical.mjs';

export class JournalError extends Error {}

export function recordHashOf(recordWithoutHash) {
  return sha256hex('molecule-journal-v1\n' + recordWithoutHash.prevHash + '\n' +
    canonicalJSON(recordWithoutHash));
}

export function verifyRecords(records) {
  let prev = GENESIS_HASH;
  for (let idx = 0; idx < records.length; idx++) {
    const r = records[idx];
    if (r.seq !== idx + 1) throw new JournalError(`journal seq discontinuity at line ${idx + 1}: seq=${r.seq}`);
    if (r.prevHash !== prev) throw new JournalError(`journal prevHash linkage broken at seq ${r.seq}`);
    const { recordHash, ...rest } = r;
    if (recordHashOf(rest) !== recordHash) throw new JournalError(`journal recordHash mismatch at seq ${r.seq}`);
    prev = recordHash;
  }
  return { seq: records.length, headHash: prev };
}

export class Journal {
  constructor(file, { clock = () => new Date() } = {}) {
    this.file = file;
    this.clock = clock;
    this.records = [];
    this.headHash = GENESIS_HASH;
    this.verifiedMs = null;
    this.byteSize = 0;
  }

  // Load + verify the whole chain. A truncated/reordered/edited journal
  // throws JournalError and is treated as unavailable (gate + recovery);
  // it is never repaired by rewriting.
  load() {
    if (!fs.existsSync(this.file)) { this.records = []; this.headHash = GENESIS_HASH; return this; }
    const t0 = Date.now();
    const text = fs.readFileSync(this.file, 'utf8');
    this.byteSize = Buffer.byteLength(text);
    const lines = text.split('\n');
    if (lines.length && lines[lines.length - 1] === '') lines.pop();
    const records = lines.map((line, i) => {
      try { return JSON.parse(line); }
      catch { throw new JournalError(`journal line ${i + 1} is not valid JSON (truncated?)`); }
    });
    const { headHash } = verifyRecords(records);
    this.records = records;
    this.headHash = headHash;
    this.verifiedMs = Date.now() - t0;
    return this;
  }

  get seq() { return this.records.length; }
  head() { return { seq: this.seq, headHash: this.headHash }; }
  stats() {
    return { records: this.seq, byteSize: this.byteSize, headHash: this.headHash, verifiedMs: this.verifiedMs };
  }

  append(kind, fields = {}) {
    const { operationId = null, ...rest } = fields;
    const record = {
      seq: this.seq + 1,
      ts: nowISO(this.clock()),
      operationId,
      kind,
      ...rest,
      prevHash: this.headHash,
    };
    record.recordHash = recordHashOf(record);
    const line = canonicalJSON(record) + '\n';
    const dir = path.dirname(this.file);
    fs.mkdirSync(dir, { recursive: true });
    const existed = fs.existsSync(this.file);
    const fd = fs.openSync(this.file, 'a', 0o600);
    try {
      fs.writeSync(fd, line);
      fs.fsyncSync(fd);
    } finally { fs.closeSync(fd); }
    if (!existed) fsyncDir(dir);
    this.records.push(record);
    this.headHash = record.recordHash;
    this.byteSize += Buffer.byteLength(line);
    return record;
  }

  intent(action, fields = {}) { return this.append('intent', { action, ...fields }); }
  outcome(action, fields = {}) { return this.append('outcome', { action, ...fields }); }
  observation(action, fields = {}) { return this.append('observation', { action, ...fields }); }

  find(pred) { return this.records.filter(pred); }
  last(pred) { const r = this.find(pred); return r.length ? r[r.length - 1] : null; }
  forOperation(operationId) { return this.records.filter((r) => r.operationId === operationId); }

  // Intent/outcome pairing: an intent with no later outcome (or
  // observation resolving it) for the same action+operation is dangling
  // and must reconcile by inspection, never by assumption.
  danglingIntents() {
    const resolved = new Set();
    for (const r of this.records) {
      if ((r.kind === 'outcome' || r.kind === 'observation' || r.kind === 'retention') &&
          r.intentSeq != null) resolved.add(r.intentSeq);
    }
    return this.records.filter((r) => r.kind === 'intent' && !resolved.has(r.seq));
  }
}
