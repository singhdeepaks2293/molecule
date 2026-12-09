// Internal engine RPC over the rpc-volume Unix socket (plan D2).
//
// Peer authentication: Node stdlib has no SO_PEERCRED, so each RPC is
// proxied through peercred.py (bundled; the sidecar image includes
// python3), which connects, verifies SO_PEERCRED uid == expected
// engine UID, forwards one JSON line, and returns the response. Where
// peer verification is unavailable, approval and maintenance are
// refused, never degraded to socket-freshness checks. The only
// bypass is an injected transport (tests) or explicit
// allowUncheckedPeer, which is refused when MOLECULE_PRODUCTION=1.
//
// Wire format: one JSON line {id, method, params} ->
//              {id, result} | {id, error:{code,message}}
// Signed maintenance envelope in params.maintenanceAuth:
//   {alg:"ed25519", operationId, method, sequence, expectedState,
//    expiresAt, payloadHash, signature}
// payloadHash = SHA-256 of canonical JSON of params excluding
// maintenanceAuth; signature covers
//   method \n operationId \n sequence \n expectedState \n expiresAt \n payloadHash
// Expiry <= 120 s. Sequence is monotonic per operation and persisted
// (journal-dir file) before the call, so a sidecar restart cannot
// reuse a sequence the engine may already have consumed.
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { canonicalJSON, sha256hex, atomicWriteFile, randomId } from './canonical.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const PEERCRED_HELPER = path.join(HERE, '..', 'peercred.py');
export const ENGINE_UID = 10002;

export class EngineRpcError extends Error {
  constructor(message, code = null) { super(message); this.code = code; }
}

export function maintenanceSigningString({ method, operationId, sequence, expectedState, expiresAt, payloadHash }) {
  return [method, operationId, String(sequence), expectedState ?? '', expiresAt, payloadHash].join('\n');
}
// The engine binds expectedState to the operation's CURRENT state
// and refuses (without consuming the sequence) on mismatch, naming
// the live state. A caller that guessed the state (approval witness
// assumed 'verifying' for an operation that had since failed) must
// re-sign against the actual state and then judge that state
// itself — never surface the raw maintenanceAuth mismatch as the
// user-facing error (live 2026-12-07 GUI retry).
export function parseExpectedStateMismatch(message) {
  const m = /expectedState '([^']+)' does not match current state '([^']+)'/.exec(message || '');
  return m ? { expected: m[1], current: m[2] } : null;
}
// Signed status bound to the operation's actual current state:
// try the caller's hint, on mismatch retry once signed with the
// live state the engine reported. Falls back to plain status for
// injected fakes without statusLive.
export async function statusLive(engine, operationId, hint = null) {
  if (engine.statusLive) return engine.statusLive(operationId, hint);
  try {
    return await engine.status(operationId, hint ?? 'none');
  } catch (e) {
    const mismatch = parseExpectedStateMismatch(e.message);
    if (!mismatch || mismatch.current === hint) throw e;
    return engine.status(operationId, mismatch.current);
  }
}

export function payloadHashOf(params) {
  const { maintenanceAuth, ...rest } = params;
  return sha256hex(canonicalJSON(rest));
}

export class SequenceStore {
  constructor(file) { this.file = file; this.map = {}; this.load(); }
  load() {
    try { this.map = JSON.parse(fs.readFileSync(this.file, 'utf8')); } catch { this.map = {}; }
  }
  next(operationId) {
    const seq = (this.map[operationId] || 0) + 1;
    this.map[operationId] = seq;
    atomicWriteFile(this.file, canonicalJSON(this.map) + '\n', 0o600);
    return seq;
  }
}

export class EngineRpc {
  constructor({
    socketPath = '/rpc/engine.sock', expectedUid = ENGINE_UID, keys = null,
    sequenceStore = null, transport = null, pythonBin = 'python3',
    peercredHelper = PEERCRED_HELPER, allowUncheckedPeer = false,
    // 90s default (#80 audit): a busy engine/daemon stalled single
    // RPCs past 30s; still inside the 120s signed-envelope expiry.
    // Polling callers (health) pass a shorter per-attempt budget
    // and retry idempotently inside their 180s deadline.
    env = process.env, timeoutMs = 90000, clock = () => new Date(),
  } = {}) {
    if (allowUncheckedPeer && env.MOLECULE_PRODUCTION === '1') {
      throw new Error('allowUncheckedPeer refused in production: SO_PEERCRED verification is mandatory');
    }
    this.socketPath = socketPath;
    this.expectedUid = expectedUid;
    this.keys = keys;
    this.sequenceStore = sequenceStore;
    this.transport = transport;
    this.pythonBin = pythonBin;
    this.peercredHelper = peercredHelper;
    this.allowUncheckedPeer = allowUncheckedPeer;
    this.timeoutMs = timeoutMs;
    this.clock = clock;
  }

  async rawCall(method, params, { timeoutMs = this.timeoutMs } = {}) {
    const request = { id: randomId(), method, params };
    let line;
    if (this.transport) {
      line = await this.transport(request);
    } else if (this.allowUncheckedPeer) {
      line = await this.directSocketCall(request, timeoutMs);
    } else {
      line = await this.peercredCall(request, timeoutMs);
    }
    const response = typeof line === 'string' ? JSON.parse(line) : line;
    if (response.error) {
      throw new EngineRpcError(response.error.message || `engine error on ${method}`,
        response.error.code || null);
    }
    const result = response.result;
    // Engine returns v1 ApiResult envelope {apiVersion, ok, data|error}
    // on every channel; unwrap here so callers see data directly.
    if (result && typeof result === 'object' && 'apiVersion' in result && 'ok' in result) {
      if (!result.ok) throw new EngineRpcError(result.error?.message || `engine error on ${method}`, result.error?.code || null);
      const data = result.data ?? {};
      if (result.approvalNonce && data && typeof data === 'object' && !data.approvalNonce) data.approvalNonce = result.approvalNonce;
      return data;
    }
    return result;
  }

  peercredCall(request, timeoutMs = this.timeoutMs) {
    return new Promise((resolve, reject) => {
      const child = spawn(this.pythonBin, [
        this.peercredHelper, '--socket', this.socketPath,
        '--expected-uid', String(this.expectedUid),
        '--timeout', String(timeoutMs / 1000),
      ], { stdio: ['pipe', 'pipe', 'pipe'] });
      let out = '', err = '';
      const timer = setTimeout(() => { child.kill('SIGKILL'); reject(new EngineRpcError(`engine RPC timed out after ${timeoutMs}ms`)); }, timeoutMs + 5000);
      child.stdout.on('data', (d) => {
        out += d;
        if (out.length > 4 * 1024 * 1024) {
          clearTimeout(timer); child.kill('SIGKILL');
          reject(new EngineRpcError('engine RPC response exceeded 4 MiB cap; refusing'));
        }
      });
      child.stderr.on('data', (d) => { err = (err + d).slice(-65536); });
      child.on('error', (e) => { clearTimeout(timer); reject(new EngineRpcError(`peercred helper unavailable: ${e.message} (refusing unverified peer)`)); });
      child.on('close', (code) => {
        clearTimeout(timer);
        if (code !== 0) {
          reject(new EngineRpcError(`peercred helper exit ${code}: ${err.trim()}`));
          return;
        }
        resolve(out.trim());
      });
      child.stdin.write(JSON.stringify(request) + '\n');
      child.stdin.end();
    });
  }

  directSocketCall(request, timeoutMs = this.timeoutMs) {
    // Test/dev only (guarded in constructor): no peer verification.
    return import('node:net').then(({ connect }) => new Promise((resolve, reject) => {
      const sock = connect(this.socketPath);
      let buf = '';
      sock.setTimeout(timeoutMs, () => { sock.destroy(); reject(new EngineRpcError(`engine RPC timed out after ${timeoutMs}ms`)); });
      sock.on('connect', () => sock.write(JSON.stringify(request) + '\n'));
      sock.on('data', (d) => {
        buf += d;
        if (buf.length > 4 * 1024 * 1024) {
          sock.destroy();
          reject(new EngineRpcError('engine RPC response exceeded 4 MiB cap; refusing'));
          return;
        }
        if (buf.includes('\n')) { sock.end(); resolve(buf.split('\n')[0]); }
      });
      sock.on('error', reject);
    }));
  }

  // auth.me with a fresh sidecar nonce echoed by the engine, binding
  // response to request. Session token is used once, never stored.
  async authMe(sessionToken) {
    const nonce = randomId('nonce-');
    const result = await this.rawCall('auth.me',
      { sessionId: sessionToken, _approvalNonce: nonce, nonce });
    const echoed = result.approvalNonce ?? result._approvalNonce ?? result.nonce;
    if (echoed !== undefined && echoed !== nonce) {
      throw new EngineRpcError('auth.me nonce mismatch: response not bound to request');
    }
    if (echoed === undefined) {
      throw new EngineRpcError('auth.me response carried no nonce echo; refusing approval witnessing');
    }
    return result;
  }
  ping() { return this.rawCall('app.ping', {}); }

  async signedCall(method, params, { operationId, expectedState = 'none', timeoutMs = this.timeoutMs } = {}) {
    if (expectedState === null) expectedState = 'none';
    if (!this.keys) throw new EngineRpcError('no signing key loaded');
    if (!this.sequenceStore) throw new EngineRpcError('no sequence store configured');
    const sequence = this.sequenceStore.next(operationId);
    const expiresAt = new Date(this.clock().getTime() + 120000).toISOString().replace(/\.\d{3}Z$/, 'Z');
    const payloadHash = payloadHashOf(params);
    const envelope = {
      alg: 'ed25519', operationId, method, sequence,
      expectedState, expiresAt, payloadHash,
    };
    envelope.signature = this.keys.signHex(Buffer.from(maintenanceSigningString(envelope), 'utf8'));
    return this.rawCall(method, { ...params, maintenanceAuth: envelope }, { timeoutMs });
  }

  status(operationId, expectedState = null) {
    return this.signedCall('update.status', operationId ? { operationId } : {},
      { operationId: operationId || 'none', expectedState });
  }
  async statusLive(operationId, hint = null) {
    try {
      return await this.status(operationId, hint ?? 'none');
    } catch (e) {
      const mismatch = parseExpectedStateMismatch(e.message);
      if (!mismatch || mismatch.current === hint) throw e;
      return this.status(operationId, mismatch.current);
    }
  }
  setStage(operationId, stage, expectedState, result = null, { timeoutMs = this.timeoutMs } = {}) {
    const params = { operationId, stage };
    if (result !== null) params.result = result;
    return this.signedCall('update.set_stage', params, { operationId, expectedState, timeoutMs });
  }
  beginMaintenance(operationId, expectedState = null) {
    return this.signedCall('update.begin_maintenance', { operationId }, { operationId, expectedState });
  }
  handover(operationId) {
    return this.signedCall('update.handover', { operationId }, { operationId, expectedState: 'maintenance' });
  }
  health(operationId, expectedCommit, expectedState = null, { timeoutMs = this.timeoutMs } = {}) {
    return this.signedCall('update.health', { operationId, expectedCommit },
      { operationId, expectedState, timeoutMs });
  }
  recordOutcome(operationId, outcome, expectedState = null, failureReason = null) {
    const params = { operationId, outcome };
    if (failureReason) params.failureReason = failureReason;
    return this.signedCall('update.record_outcome', params, { operationId, expectedState });
  }
}
