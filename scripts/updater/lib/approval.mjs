// Sidecar-witnessed Admin approval (plan D2 correction 3, Option B).
// The operation row is never approval evidence: the sidecar verifies
// the live session itself via engine auth.me over the internal socket
// (nonce-bound, peer-verified), checks the operation is verifying
// with a matching candidate, and journals a signed approval record:
// 30-minute expiry, single-use (consumption journaled at acceptance).
import { canonicalJSON, sha256hex, nowISO, randomId } from './canonical.mjs';
import { verifyWithRawPublic } from './keybundle.mjs';
import { statusLive } from './engine-rpc.mjs';

export const APPROVAL_TTL_MS = 30 * 60 * 1000;
// Self-swap continuation authorization: witnessed with the live
// Admin session BEFORE the updater replaces itself, persisted
// signed in the journal so approval+run can complete after the
// swap even if the web process/session that started it is gone
// (#80 P1: web continuation was an in-memory Map). No session
// token is stored. 90m covers pull+build+swap; the approval it
// mints never outlives this authorization.
export const CONTINUATION_TTL_MS = 90 * 60 * 1000;
const CONTINUATION_FIELDS = ['authorizationId', 'operationId', 'candidateCommit',
  'previousCommit', 'manifestHash', 'approver', 'issuedAt', 'expiresAt'];
export function continuationSigningBytes(rec) {
  const picked = {};
  for (const f of CONTINUATION_FIELDS) picked[f] = rec[f];
  return Buffer.from('molecule-selfswap-continuation-v1\n' + canonicalJSON(picked), 'utf8');
}
export function verifyContinuationRecord(rec, rawPublic) {
  if (!rec || typeof rec.signature !== 'string') return false;
  return verifyWithRawPublic(rawPublic, continuationSigningBytes(rec), Buffer.from(rec.signature, 'hex'));
}
const APPROVAL_FIELDS = ['approvalId', 'operationId', 'candidateCommit', 'previousCommit',
  'manifestHash', 'approver', 'issuedAt', 'expiresAt'];

export function approvalSigningBytes(rec) {
  const picked = {};
  for (const f of APPROVAL_FIELDS) picked[f] = rec[f];
  return Buffer.from('molecule-approval-v1\n' + canonicalJSON(picked), 'utf8');
}
export function verifyApprovalRecord(rec, rawPublic) {
  if (!rec || typeof rec.signature !== 'string') return false;
  return verifyWithRawPublic(rawPublic, approvalSigningBytes(rec), Buffer.from(rec.signature, 'hex'));
}

export class ApprovalStore {
  constructor({ journal, keys, clock = () => new Date() }) {
    this.journal = journal;
    this.keys = keys;
    this.clock = clock;
  }

  // engine: EngineRpc (authMe + signed status). Session token used for
  // the one auth.me call, never stored or logged.
  async witness({ operationId, candidateCommit, sessionToken, engine }) {
    const me = await engine.authMe(sessionToken);
    const permissions = me.permissions || [];
    if (!permissions.includes('update:admin')) {
      throw new Error(`approver ${me.username} lacks update:admin`);
    }
    const status = await statusLive(engine, operationId, 'verifying');
    const op = status.operation || status;
    if (op.state !== 'verifying') throw new Error(`operation ${operationId} is ${op.state}, not verifying; it cannot be approved or retried — check for updates again to prepare a fresh operation`);
    if (!op.manifest) throw new Error(`operation ${operationId} has no manifest`);
    if (op.candidateCommit !== candidateCommit || op.manifest.commit !== candidateCommit) {
      throw new Error('candidate commit does not match operation/manifest');
    }
    const now = this.clock();
    const rec = {
      approvalId: randomId('appr-'),
      operationId,
      candidateCommit,
      // Bind the RUNNING deployed commit (signed status deployment
      // truth), not a possibly stale manifest previousCommit from
      // the shared repo HEAD (live 2026-12-07).
      previousCommit: status.deployment?.commit || op.previousCommit || op.manifest.previousCommit || null,
      manifestHash: sha256hex(canonicalJSON(op.manifest)),
      approver: me.username,
      issuedAt: nowISO(now),
      expiresAt: nowISO(new Date(now.getTime() + APPROVAL_TTL_MS)),
    };
    rec.signature = this.keys.signHex(approvalSigningBytes(rec));
    this.journal.append('approval', { operationId, ...rec });
    return rec;
  }

  async authorizeContinuation({ operationId, candidateCommit, approver, engine }) {
    const existing = this.findContinuation(operationId, candidateCommit);
    if (existing) return existing;
    const status = await statusLive(engine, operationId, 'verifying');
    const op = status.operation || status;
    if (op.state !== 'verifying' || !op.manifest) {
      throw new Error(`operation ${operationId} is ${op.state}${op.manifest ? '' : ' without manifest'}; refusing self-swap continuation authorization`);
    }
    if (op.candidateCommit !== candidateCommit || op.manifest.commit !== candidateCommit) {
      throw new Error('candidate commit does not match operation/manifest; refusing continuation authorization');
    }
    const now = this.clock();
    const rec = {
      authorizationId: randomId('cont-'), operationId, candidateCommit,
      previousCommit: status.deployment?.commit || op.previousCommit || op.manifest.previousCommit || null,
      manifestHash: sha256hex(canonicalJSON(op.manifest)), approver,
      issuedAt: nowISO(now),
      expiresAt: nowISO(new Date(now.getTime() + CONTINUATION_TTL_MS)),
    };
    rec.signature = this.keys.signHex(continuationSigningBytes(rec));
    this.journal.append('selfswap-continuation', { operationId, ...rec });
    return rec;
  }

  findContinuation(operationId, candidateCommit = null) {
    const recs = this.journal.find((r) => r.kind === 'selfswap-continuation' &&
      r.operationId === operationId &&
      (!candidateCommit || r.candidateCommit === candidateCommit));
    if (!recs.length) return null;
    const rec = recs[recs.length - 1];
    const consumed = this.journal.find((x) => x.kind === 'selfswap-continuation-consumed' &&
      x.authorizationId === rec.authorizationId).length > 0;
    if (consumed || !verifyContinuationRecord(rec, this.keys.rawPublic)) return null;
    if (Date.parse(rec.expiresAt) <= this.clock().getTime()) return null;
    return rec;
  }

  // Mint the single-use approval from a persisted continuation
  // authorization, re-proving live operation/manifest/deployment
  // still match what the Admin authorized before the swap.
  async witnessFromContinuation(rec, { engine }) {
    if (!rec || !verifyContinuationRecord(rec, this.keys.rawPublic)) {
      throw new Error('self-swap continuation authorization signature invalid; refusing approval');
    }
    const now = this.clock();
    if (Date.parse(rec.expiresAt) <= now.getTime() + 60000) {
      throw new Error('self-swap continuation authorization expired; re-confirm the update');
    }
    const status = await statusLive(engine, rec.operationId, 'verifying');
    const op = status.operation || status;
    if (op.state !== 'verifying' || !op.manifest) {
      throw new Error(`operation ${rec.operationId} is ${op.state}; continuation approval refused`);
    }
    if (op.candidateCommit !== rec.candidateCommit || op.manifest.commit !== rec.candidateCommit) {
      throw new Error('candidate commit changed since continuation authorization; refusing approval');
    }
    if (sha256hex(canonicalJSON(op.manifest)) !== rec.manifestHash) {
      throw new Error('manifest changed since continuation authorization; refusing approval');
    }
    const livePrevious = status.deployment?.commit || op.previousCommit || null;
    if (rec.previousCommit && livePrevious && rec.previousCommit !== livePrevious) {
      throw new Error(`deployed commit changed since continuation authorization (${rec.previousCommit} != ${livePrevious}); refusing approval`);
    }
    const approval = {
      approvalId: randomId('appr-'), operationId: rec.operationId,
      candidateCommit: rec.candidateCommit, previousCommit: rec.previousCommit,
      manifestHash: rec.manifestHash, approver: rec.approver,
      issuedAt: nowISO(now),
      expiresAt: nowISO(new Date(Math.min(now.getTime() + APPROVAL_TTL_MS,
        Date.parse(rec.expiresAt)))),
    };
    approval.signature = this.keys.signHex(approvalSigningBytes(approval));
    this.journal.append('approval', { operationId: rec.operationId,
      viaContinuationId: rec.authorizationId, ...approval });
    return approval;
  }

  consumeContinuation(rec, outcome = 'run-accepted') {
    const already = this.journal.find((x) => x.kind === 'selfswap-continuation-consumed' &&
      x.authorizationId === rec.authorizationId);
    if (already.length) return already[already.length - 1];
    return this.journal.append('selfswap-continuation-consumed', {
      operationId: rec.operationId, authorizationId: rec.authorizationId, outcome });
  }

  latest() {
    const recs = this.journal.find((r) => r.kind === 'approval');
    if (!recs.length) return null;
    const r = recs[recs.length - 1];
    const consumed = this.journal.find((x) => x.kind === 'approval-consumed' && x.approvalId === r.approvalId).length > 0;
    return { operationId: r.operationId, candidateCommit: r.candidateCommit, approver: r.approver,
      issuedAt: r.issuedAt, expiresAt: r.expiresAt, consumed,
      expired: Date.parse(r.expiresAt) <= this.clock().getTime() };
  }

  // Latest approval for the operation ONLY: an older approval never
  // becomes valid again because the newest one expired, was
  // consumed, names another candidate, or fails signature checks.
  // Falling back would resurrect a superseded approval.
  findValid(operationId, candidateCommit) {
    const recs = this.journal.find((r) => r.kind === 'approval' &&
      r.operationId === operationId);
    if (!recs.length) return null;
    const rec = recs[recs.length - 1];
    if (rec.candidateCommit !== candidateCommit) return null;
    const consumed = this.journal.find((r) => r.kind === 'approval-consumed' &&
      r.approvalId === rec.approvalId).length > 0;
    if (consumed) return null;
    if (!verifyApprovalRecord(rec, this.keys.rawPublic)) return null;
    if (Date.parse(rec.expiresAt) <= this.clock().getTime()) return null;
    return rec;
  }

  // Acceptance consumes the approval (journaled before execution).
  consume(approval) {
    const already = this.journal.find((r) => r.kind === 'approval-consumed' &&
      r.approvalId === approval.approvalId);
    if (already.length) throw new Error(`approval ${approval.approvalId} already consumed (single-use)`);
    if (Date.parse(approval.expiresAt) <= this.clock().getTime()) {
      throw new Error(`approval ${approval.approvalId} expired`);
    }
    return this.journal.append('approval-consumed', {
      operationId: approval.operationId, approvalId: approval.approvalId,
      candidateCommit: approval.candidateCommit, approver: approval.approver,
    });
  }
}
