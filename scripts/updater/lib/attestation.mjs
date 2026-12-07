// Startup-consistency attestation v1 + two-phase gate transitions
// (plan D6 v0.8/v0.9/v1.0, D9 item 1).
//
// Attestation file: /control/startup-attestation.json, exact fields,
// signed over "molecule-startup-attestation-v1\n" + canonicalJSON of
// every field except signature. Gate file: /control/update-gate.json.
//
// Clear transition: terminal record -> attestation A (gateState:set)
// -> journal intent gate-clear -> remove gate + dir fsync -> durable
// journal outcome gate-cleared -> attestation B (gateState:absent).
// B issues automatically ONLY on the durable outcome; intent plus
// observed absence is ambiguous (crash-after-removal vs external
// deletion are indistinguishable) and goes to gated recovery +
// operator reconciliation. Never backfill the outcome.
//
// Set transition: journal intent gate-set -> write gate file ->
// (begin_maintenance ack for maintenance entry) -> journal outcome
// gate-set -> attestation gateState:set. Completing a set on intent
// proof is safe (more restrictive); completing a clear is not.
import fs from 'node:fs';
import path from 'node:path';
import {
  canonicalJSON, sha256hex, atomicWriteFile, nowISO, parseStrictObject,
  exactFields, isHex64, fsyncDir,
} from './canonical.mjs';
import { verifyWithRawPublic } from './keybundle.mjs';

export const ATTESTATION_FILE = 'startup-attestation.json';
export const GATE_FILE = 'update-gate.json';
export const MARKER_FILE = 'adoption-marker.json';
export const ATTESTATION_FORMAT = 'molecule-startup-attestation';
export const TERMINAL_STATES = ['promoted', 'rolled_back', 'recovery', 'failed', 'cancelled'];
export const isTerminal = (s) => TERMINAL_STATES.includes(s);

export const ATTESTATION_FIELDS = [
  'format', 'version', 'attestationSeq', 'deploymentId', 'adoptionRecordHash',
  'publicKeyFingerprint', 'controlVolumeId', 'journalSeq', 'journalHeadHash',
  'operationId', 'operationState', 'operationTerminal', 'dbOperationEvidence',
  'gateState', 'issuedAt', 'signature',
];
export const DB_EVIDENCE_FIELDS = [
  'operationId', 'operationState', 'operationTerminal', 'schemaVersion',
  'instanceId', 'source', 'observedAt',
];

export function validateDbEvidence(ev) {
  if (ev === null || typeof ev !== 'object') throw new Error('dbOperationEvidence required');
  exactFields(ev, DB_EVIDENCE_FIELDS, 'dbOperationEvidence');
  if (!(ev.operationId === null || typeof ev.operationId === 'string')) throw new Error('dbOperationEvidence.operationId');
  if (typeof ev.operationState !== 'string') throw new Error('dbOperationEvidence.operationState');
  if (typeof ev.operationTerminal !== 'boolean') throw new Error('dbOperationEvidence.operationTerminal');
  if (!Number.isSafeInteger(ev.schemaVersion) || ev.schemaVersion < 0) throw new Error('dbOperationEvidence.schemaVersion');
  if (typeof ev.instanceId !== 'string') throw new Error('dbOperationEvidence.instanceId');
  if (!['signed-status', 'helper-readonly'].includes(ev.source)) throw new Error('dbOperationEvidence.source');
  if (typeof ev.observedAt !== 'string') throw new Error('dbOperationEvidence.observedAt');
  return ev;
}

export function validateAttestation(att) {
  exactFields(att, ATTESTATION_FIELDS, 'attestation');
  if (att.format !== ATTESTATION_FORMAT) throw new Error('attestation format');
  if (att.version !== 1) throw new Error('attestation version');
  if (!Number.isSafeInteger(att.attestationSeq) || att.attestationSeq < 1) throw new Error('attestationSeq');
  if (typeof att.deploymentId !== 'string' || !att.deploymentId) throw new Error('deploymentId');
  if (!isHex64(att.adoptionRecordHash)) throw new Error('adoptionRecordHash');
  if (!isHex64(att.publicKeyFingerprint)) throw new Error('publicKeyFingerprint');
  if (typeof att.controlVolumeId !== 'string' || !att.controlVolumeId) throw new Error('controlVolumeId');
  if (!Number.isSafeInteger(att.journalSeq) || att.journalSeq < 0) throw new Error('journalSeq');
  if (!isHex64(att.journalHeadHash)) throw new Error('journalHeadHash');
  if (!(att.operationId === null || typeof att.operationId === 'string')) throw new Error('operationId');
  if (typeof att.operationState !== 'string') throw new Error('operationState');
  if (typeof att.operationTerminal !== 'boolean') throw new Error('operationTerminal');
  validateDbEvidence(att.dbOperationEvidence);
  if (!['set', 'absent'].includes(att.gateState)) throw new Error('gateState');
  if (typeof att.issuedAt !== 'string') throw new Error('issuedAt');
  if (!/^[0-9a-f]{128}$/.test(att.signature)) throw new Error('signature');
  return att;
}

export function attestationSigningBytes(attWithoutSignature) {
  return Buffer.from('molecule-startup-attestation-v1\n' + canonicalJSON(attWithoutSignature), 'utf8');
}
export function verifyAttestation(att, rawPublic) {
  validateAttestation(att);
  const { signature, ...rest } = att;
  if (!verifyWithRawPublic(rawPublic, attestationSigningBytes(rest), Buffer.from(signature, 'hex'))) {
    throw new Error('attestation signature invalid');
  }
  return att;
}
export const attestationHash = (att) => sha256hex(canonicalJSON(att));

export class GateManager {
  // deps: journal, keys (KeyMaterial), controlDir, identity
  // {deploymentId, adoptionRecordHash, controlVolumeId}, clock
  constructor({ journal, keys, controlDir, identity, clock = () => new Date() }) {
    this.journal = journal;
    this.keys = keys;
    this.controlDir = controlDir;
    this.identity = identity;
    this.clock = clock;
  }
  gatePath() { return path.join(this.controlDir, GATE_FILE); }
  attestationPath() { return path.join(this.controlDir, ATTESTATION_FILE); }
  gatePresent() { return fs.existsSync(this.gatePath()); }

  readAttestation() {
    if (!fs.existsSync(this.attestationPath())) return null;
    const att = parseStrictObject(fs.readFileSync(this.attestationPath(), 'utf8'), 'attestation');
    return verifyAttestation(att, this.keys.rawPublic);
  }
  nextAttestationSeq() {
    let max = 0;
    for (const r of this.journal.records) {
      if ((r.kind === 'attestation-issued' || r.kind === 'attestation-reserved') &&
          r.attestationSeq > max) max = r.attestationSeq;
    }
    // A written attestation whose issuance record never landed
    // (crash between file write and journal append) still burns
    // its sequence: never reissue the same seq for a different
    // attestation.
    const existing = this.safeReadAttestation();
    if (existing && existing.attestationSeq > max) max = existing.attestationSeq;
    return max + 1;
  }

  // Durable sequence reservation BEFORE signing/writing: the
  // reservation record is fsynced by the journal append, so a
  // crash at any later point burns the seq instead of reusing it.
  reserveAttestationSeq(fields = {}) {
    const attestationSeq = this.nextAttestationSeq();
    this.journal.append('attestation-reserved', { ...fields, attestationSeq });
    return attestationSeq;
  }

  // Issue + atomically write an attestation binding the journal head
  // as of issuance, then append the issuance record (D6 ordering).
  issue({ operationId, operationState, operationTerminal, dbOperationEvidence, gateState }) {
    validateDbEvidence(dbOperationEvidence);
    assertAttestableOperation(operationId, operationState, dbOperationEvidence);
    const attestationSeq = this.reserveAttestationSeq({
      operationId, operationState, gateState,
    });
    const head = this.journal.head();
    const att = {
      format: ATTESTATION_FORMAT, version: 1,
      attestationSeq,
      deploymentId: this.identity.deploymentId,
      adoptionRecordHash: this.identity.adoptionRecordHash,
      publicKeyFingerprint: this.keys.fingerprint,
      controlVolumeId: this.identity.controlVolumeId,
      journalSeq: head.seq, journalHeadHash: head.headHash,
      operationId, operationState, operationTerminal,
      dbOperationEvidence, gateState,
      issuedAt: nowISO(this.clock()),
    };
    att.signature = this.keys.signHex(attestationSigningBytes(att));
    validateAttestation(att);
    atomicWriteFile(this.attestationPath(), canonicalJSON(att) + '\n', 0o644);
    this.journal.append('attestation-issued', {
      operationId,
      attestationSeq: att.attestationSeq,
      attestationHash: attestationHash(att),
      boundJournalSeq: att.journalSeq,
      gateState, operationState,
    });
    return att;
  }

  writeGateFile(operationId, cause) {
    atomicWriteFile(this.gatePath(), canonicalJSON({
      format: 'molecule-update-gate', version: 1, operationId, cause,
      setAt: nowISO(this.clock()),
    }) + '\n', 0o644);
  }
  removeGateFile() {
    fs.unlinkSync(this.gatePath());
    fsyncDir(this.controlDir);
  }

  readGateFile() {
    if (!this.gatePresent()) return null;
    const gate = parseStrictObject(fs.readFileSync(this.gatePath(), 'utf8'), 'update gate');
    if (gate.format !== 'molecule-update-gate' || gate.version !== 1 ||
        !(gate.operationId === null || typeof gate.operationId === 'string')) {
      throw new Error('update gate file malformed; refusing gate transition');
    }
    return gate;
  }

  // Two-phase set. beginMaintenance (optional async callback) runs
  // after the gate file is durable, before the outcome/attestation.
  // alreadySet is same-operation only: a gate naming another
  // operation is never adopted/hijacked, and a same-operation retry
  // still runs beginMaintenance (the engine may not have entered
  // maintenance before the interruption) and re-attests. If
  // beginMaintenance throws after THIS call wrote the gate file,
  // the gate file is rolled back (removed + dir fsync, journaled)
  // so a refused maintenance entry does not strand the deployment
  // gated; a pre-existing gate is never removed here.
  async setGate({ operationId = null, cause, operationState, operationTerminal = false,
                  dbOperationEvidence, beginMaintenance = null }) {
    assertOperationId(operationId, 'gate set');
    const att = this.safeReadAttestation();
    if (this.gatePresent()) {
      const gate = this.readGateFile();
      if (gate.operationId !== operationId) {
        throw new Error(`gate already set for operation ${gate.operationId}; refusing setGate for ${operationId}`);
      }
      if (att && att.gateState === 'set') {
        if (att.operationId !== operationId) {
          throw new Error(`gate attestation names operation ${att.operationId}; refusing setGate for ${operationId}`);
        }
        if (!beginMaintenance) return { alreadySet: true, attestation: att };
        await beginMaintenance();
        const issued = this.issue({
          operationId, operationState, operationTerminal, dbOperationEvidence, gateState: 'set',
        });
        return { alreadySet: true, attestation: issued };
      }
      // Same-operation gate file but attestation not gateState:set:
      // complete the interrupted set below (gate file already durable).
    }
    const intent = this.journal.intent('gate-set', { operationId, cause, operationState });
    let wroteGate = false;
    if (!this.gatePresent()) { this.writeGateFile(operationId, cause); wroteGate = true; }
    if (beginMaintenance) {
      try {
        await beginMaintenance();
      } catch (e) {
        // Lost-response (transient socket) may mean engine DID enter
        // maintenance: removing gate would strand gated-inconsistent.
        // Keep gate; same-op setGate retry completes. Explicit
        // refusals roll back as before.
        const transient = /ENOENT|ECONNREFUSED|ECONNRESET|No such file or directory|Connection refused|socket|timed out|timeout/i.test(e.message);
        let gateRolledBack = false;
        if (wroteGate && !transient) {
          try { this.removeGateFile(); gateRolledBack = true; } catch { /* surfaced below */ }
        }
        this.journal.outcome('gate-set', {
          operationId, intentSeq: intent.seq, cause,
          error: e.message, gateRolledBack, gateRetainedTransient: transient && wroteGate,
        });
        throw e;
      }
    }
    this.journal.outcome('gate-set', { operationId, intentSeq: intent.seq, cause });
    const issued = this.issue({
      operationId, operationState, operationTerminal, dbOperationEvidence, gateState: 'set',
    });
    return { alreadySet: false, attestation: issued };
  }

  // Two-phase clear. dbEvidenceProvider: async () => fresh evidence,
  // called for A and again for B. B is never issued on stale evidence.
  async clearGate({ operationId, operationState, dbEvidenceProvider, healthEvidence = null,
                    allowRecoveryState = false }) {
    assertOperationId(operationId, 'gate clear');
    // 'recovery' is terminal in the DB but not conclusive: the
    // orchestrator never clears on it. The operator terminal-gate
    // reconcile may, after verifying the running previous release
    // — attestation then binds operationState 'recovery' exactly as
    // the DB latest operation, so engine triple consistency holds.
    if (!isTerminal(operationState) ||
        (operationState === 'recovery' && !allowRecoveryState)) {
      throw new Error(`gate clear refused: operationState ${operationState} is not a conclusive terminal outcome`);
    }
    if (!this.gatePresent()) throw new Error('gate clear refused: gate file absent (ambiguous state; reconcile first)');
    const evA = validateDbEvidence(await dbEvidenceProvider());
    assertEvidenceTerminal(evA, operationId, operationState);
    const attA = this.issue({
      operationId, operationState, operationTerminal: true,
      dbOperationEvidence: evA, gateState: 'set',
    });
    const intent = this.journal.intent('gate-clear', {
      operationId, attestationSeqA: attA.attestationSeq, healthEvidence,
    });
    this.removeGateFile();
    // Durable outcome: the only record proving an authorized removal.
    this.journal.outcome('gate-cleared', {
      operationId, intentSeq: intent.seq, intentHash: intent.recordHash,
      attestationSeqA: attA.attestationSeq, removedBy: 'sidecar', dirFsync: true,
    });
    const evB = validateDbEvidence(await dbEvidenceProvider());
    assertEvidenceTerminal(evB, operationId, operationState);
    const attB = this.issue({
      operationId, operationState, operationTerminal: true,
      dbOperationEvidence: evB, gateState: 'absent',
    });
    return { attestationA: attA, attestationB: attB };
  }

  safeReadAttestation() {
    try { return this.readAttestation(); } catch { return null; }
  }

  // Reconcile gate/attestation/journal at startup. Returns a decision
  // object; performs only journal-proven completions. Ambiguous or
  // unexplained states recreate/keep the gate, issue a recovery
  // attestation, and require operator reconciliation.
  async reconcileGate({ dbEvidenceProvider }) {
    const gate = this.gatePresent();
    let att = null, attError = null;
    try { att = this.readAttestation(); } catch (e) { attError = e.message; }
    if (attError) {
      return this.enterRecovery(null, `attestation unreadable/invalid: ${attError}`, dbEvidenceProvider);
    }
    if (!att) {
      if (!gate) return { action: 'no-attestation-no-gate', requiresOperator: true };
      return this.enterRecovery(null, 'gate present but no attestation', dbEvidenceProvider);
    }
    if (gate && att.gateState === 'set') return { action: 'consistent-gated', attestation: att };
    if (!gate && att.gateState === 'absent') return { action: 'consistent-ungated', attestation: att };

    if (!gate && att.gateState === 'set') {
      // Interrupted clear transition window.
      const intent = this.journal.last((r) => r.kind === 'intent' && r.action === 'gate-clear' &&
        r.operationId === att.operationId && r.attestationSeqA === att.attestationSeq);
      const outcome = intent && this.journal.last((r) => r.kind === 'outcome' &&
        r.action === 'gate-cleared' && r.intentSeq === intent.seq);
      if (intent && outcome && att.operationTerminal && att.operationState !== 'recovery') {
        // Removal proven by durable outcome: issue B on fresh evidence.
        const ev = validateDbEvidence(await dbEvidenceProvider());
        assertEvidenceTerminal(ev, att.operationId, att.operationState);
        const attB = this.issue({
          operationId: att.operationId, operationState: att.operationState,
          operationTerminal: true, dbOperationEvidence: ev, gateState: 'absent',
        });
        return { action: 'completed-clear-issued-b', attestation: attB };
      }
      if (intent && !outcome) {
        // v1.0 ambiguous: never complete automatically, never backfill.
        this.journal.observation('ambiguous-gate-clear', {
          operationId: att.operationId, intentSeq: intent.seq,
          attestationSeqA: att.attestationSeq, missingOutcome: 'gate-cleared',
        });
        return this.enterRecovery(att.operationId,
          'ambiguous interrupted gate clear: intent present, durable gate-cleared outcome missing',
          dbEvidenceProvider);
      }
      return this.enterRecovery(att.operationId,
        'unexplained gate loss: no journal proof of authorized clear', dbEvidenceProvider);
    }

    // gate present, attestation absent-state: interrupted set or unexplained.
    const setIntent = this.journal.last((r) => r.kind === 'intent' && r.action === 'gate-set');
    const setOutcome = setIntent && this.journal.last((r) => r.kind === 'outcome' &&
      r.action === 'gate-set' && r.intentSeq === setIntent.seq);
    if (setIntent && !setOutcome) {
      this.journal.outcome('gate-set', {
        operationId: setIntent.operationId, intentSeq: setIntent.seq,
        cause: setIntent.cause, completedByReconciliation: true,
      });
      const ev = await this.evidenceOrRecovery(dbEvidenceProvider, setIntent.operationId);
      const issued = this.issue({
        operationId: setIntent.operationId,
        operationState: setIntent.operationState || 'recovery',
        operationTerminal: isTerminal(setIntent.operationState || ''),
        dbOperationEvidence: ev, gateState: 'set',
      });
      return { action: 'completed-set', attestation: issued };
    }
    return this.enterRecovery(att.operationId,
      'gate present with gateState:absent attestation and no gate-set intent proof',
      dbEvidenceProvider);
  }

  async evidenceOrRecovery(provider, operationId) {
    try { return validateDbEvidence(await provider()); }
    catch {
      return {
        operationId: operationId ?? null, operationState: 'recovery',
        operationTerminal: true, schemaVersion: 0, // 0 = unverified (recovery only; engine requires integer)
        instanceId: this.identity.deploymentId, source: 'helper-readonly',
        observedAt: nowISO(this.clock()),
      };
    }
  }

  async enterRecovery(operationId, reason, dbEvidenceProvider) {
    if (!this.gatePresent()) {
      const intent = this.journal.intent('gate-set', { operationId, cause: 'recovery', operationState: 'recovery' });
      this.writeGateFile(operationId, 'recovery');
      this.journal.outcome('gate-set', { operationId, intentSeq: intent.seq, cause: 'recovery' });
    }
    this.journal.observation('recovery-entered', { operationId, reason });
    const ev = await this.evidenceOrRecovery(dbEvidenceProvider, operationId);
    const att = this.issue({
      operationId, operationState: 'recovery', operationTerminal: true,
      dbOperationEvidence: ev, gateState: 'set',
    });
    return { action: 'recovery', reason, attestation: att, requiresOperator: true };
  }

  // Operator path for the ambiguous clear (and manual procedure):
  // acknowledgement is journaled, evidence re-verified, then a FRESH
  // two-phase clear runs from the (recreated) gate. The old missing
  // outcome is never backfilled and B never issues against old A.
  async operatorReconcileClear({ acknowledge, operationId, operationState, dbEvidenceProvider, healthEvidence = null,
                                 allowRecoveryState = false, alreadyAcknowledged = false }) {
    if (acknowledge !== true) throw new Error('operator acknowledgement required');
    assertOperationId(operationId, 'operator reconcile-clear');
    if (!alreadyAcknowledged) {
      this.journal.append('operator-acknowledge', { operationId, action: 'reconcile-clear' });
    }
    if (!this.gatePresent()) {
      const intent = this.journal.intent('gate-set', { operationId, cause: 'operator-reconcile', operationState: 'recovery' });
      this.writeGateFile(operationId, 'operator-reconcile');
      this.journal.outcome('gate-set', { operationId, intentSeq: intent.seq, cause: 'operator-reconcile' });
    }
    return this.clearGate({ operationId, operationState, dbEvidenceProvider, healthEvidence, allowRecoveryState });
  }
}

function assertEvidenceTerminal(ev, operationId, operationState = null) {
  if (ev.operationId !== operationId || !ev.operationTerminal ||
      (operationState && ev.operationState !== operationState)) {
    throw new Error(`database evidence does not show terminal operation ${operationId} in state ${operationState} (evidence: ${ev.operationId}/${ev.operationState}/terminal=${ev.operationTerminal}); refusing gate transition`);
  }
}

export function assertOperationId(operationId, what = 'operation') {
  if (typeof operationId !== 'string' || !operationId) {
    throw new Error(`${what} requires a non-empty operationId; refusing null operation`);
  }
  return operationId;
}

function assertAttestableOperation(operationId, operationState, ev) {
  // Null operation is attestable only for the initial no-operation
  // state and for gated recovery when no operation could be
  // identified (journal unavailable); every real transition binds
  // an exact operation, and evidence must agree.
  if (operationId === null || operationId === undefined) {
    if (!['none', 'recovery'].includes(operationState)) {
      throw new Error(`attestation for ${operationState} requires a non-empty operationId; refusing null operation`);
    }
    if (ev.operationId !== null && ev.operationId !== undefined) {
      throw new Error('attestation operationId null but evidence names an operation; refusing');
    }
    return;
  }
  assertOperationId(operationId, 'attestation');
  if (ev.operationId !== operationId) {
    throw new Error(`attestation operation ${operationId} != evidence operation ${ev.operationId}; refusing`);
  }
}
