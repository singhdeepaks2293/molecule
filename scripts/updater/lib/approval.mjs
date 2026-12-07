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
