// Reconciliation transition table + recovery by stage (plan D6
// item 7 table, recovery-by-stage table). Pure decision functions:
// anything not provably legal ends in gated recovery, never inferred
// advancement. Neither record is silently rewritten to match the other.
import { isTerminal } from './attestation.mjs';

export const RECONCILE_ACTIONS = Object.freeze({
  RETRY_OR_ABORT: 'retry-or-abort',
  OBSERVE_AND_ADVANCE_LEGAL: 'observe-and-advance-legal',
  GATED_RECOVERY: 'gated-recovery',
  COMPLETE_CLEANUP: 'complete-cleanup-two-phase-clear',
  ISSUE_ATTESTATION_B: 'issue-attestation-b',
  AMBIGUOUS_CLEAR_OPERATOR: 'ambiguous-clear-operator-reconcile',
  RECREATE_GATE_RECOVERY: 'recreate-gate-recovery',
  COMPLETE_SET: 'complete-set-transition',
  STAY_GATED_RECOVERY: 'stay-gated-recovery',
  REFUSE_LIFECYCLE: 'refuse-lifecycle',
  RECONSTRUCT_FROM_JOURNAL: 'reconstruct-from-journal',
  MANUAL_ONLY: 'manual-operator-only',
  REFUSE_APPROVAL_MISMATCH: 'refuse-approval-mismatch',
  JOURNAL_UNAVAILABLE: 'journal-unavailable-gate-recovery',
  RETENTION_BREACH: 'retention-breach-per-role',
  CONSISTENT: 'consistent',
});

// Input mirrors the D6 table rows. Fields (all optional booleans
// unless noted): journalOk, attestationAgrees, gatePresent,
// attestationGateState ('set'|'absent'|null), gateClearIntent,
// gateClearedOutcome, gateSetIntent, operationState,
// dockerAdvancedRowBehind, transitionLegal, actionDidNotOccur,
// actionOccurredOutcomeMissing, candidateMismatch, rowRestoredFromBackup,
// gateSetNoValidOperation, approvalRowMismatch, retainedImageMissingRole,
// cleanupRemains.
export function reconcileDecision(s) {
  if (s.journalOk === false || s.attestationAgrees === false) {
    return { action: RECONCILE_ACTIONS.JOURNAL_UNAVAILABLE, requiresOperator: true,
      reason: 'journal unavailable/chain-broken or attestation disagrees; set gate + recovery attestation, no new runs' };
  }
  if (s.retainedImageMissingRole) {
    const role = s.retainedImageMissingRole;
    return { action: RECONCILE_ACTIONS.RETENTION_BREACH, requiresOperator: role !== 'staged',
      consequence: role === 'historical-retained' ? 'breach-ack-required'
        : role === 'staged' ? 'run-refused' : 'gated-recovery',
      reason: `retained ${role} image missing (external deletion)` };
  }
  if (!s.gatePresent && s.attestationGateState === 'set') {
    if (s.gateClearIntent && s.gateClearedOutcome && isTerminal(s.operationState) && s.operationState !== 'recovery') {
      return { action: RECONCILE_ACTIONS.ISSUE_ATTESTATION_B, requiresOperator: false,
        reason: 'interrupted clear, removal proven by durable gate-cleared outcome; issue B on fresh DB evidence' };
    }
    if (s.gateClearIntent && !s.gateClearedOutcome) {
      return { action: RECONCILE_ACTIONS.AMBIGUOUS_CLEAR_OPERATOR, requiresOperator: true,
        reason: 'gate absent, intent present, durable outcome missing: crash-after-removal vs external deletion indistinguishable (v1.0)' };
    }
    return { action: RECONCILE_ACTIONS.RECREATE_GATE_RECOVERY, requiresOperator: true,
      reason: 'unexplained gate loss; never issue B' };
  }
  if (s.gatePresent && s.attestationGateState === 'absent') {
    if (s.gateSetIntent) {
      return { action: RECONCILE_ACTIONS.COMPLETE_SET, requiresOperator: false,
        reason: 'interrupted set transition proven by gate-set intent; complete it' };
    }
    return { action: RECONCILE_ACTIONS.STAY_GATED_RECOVERY, requiresOperator: true,
      reason: 'gate present, no journal proof; never delete gate to match attestation' };
  }
  if (s.candidateMismatch) {
    return { action: RECONCILE_ACTIONS.REFUSE_LIFECYCLE, requiresOperator: !!s.gatePresent,
      reason: 'journal and row disagree on candidate image/commit; exact IDs never guessed' };
  }
  if (s.approvalRowMismatch) {
    return { action: RECONCILE_ACTIONS.REFUSE_APPROVAL_MISMATCH, requiresOperator: false,
      reason: 'approval alone executes nothing without matching row + provenance' };
  }
  if (s.rowRestoredFromBackup) {
    return { action: RECONCILE_ACTIONS.RECONSTRUCT_FROM_JOURNAL, requiresOperator: false,
      reason: 'row restored from pre-candidate backup; one-transaction reconstruction, then terminal outcome from journal' };
  }
  if (s.gateSetNoValidOperation) {
    return { action: RECONCILE_ACTIONS.MANUAL_ONLY, requiresOperator: true,
      reason: 'gate set, no valid in-flight operation identified; never auto-clear' };
  }
  if (s.actionDidNotOccur) {
    return { action: RECONCILE_ACTIONS.RETRY_OR_ABORT, requiresOperator: false,
      reason: 'intent recorded, inspection proves action did not occur' };
  }
  if (s.actionOccurredOutcomeMissing) {
    if (s.transitionLegal) {
      return { action: RECONCILE_ACTIONS.OBSERVE_AND_ADVANCE_LEGAL, requiresOperator: false,
        reason: 'action occurred, outcome unjournaled; advance row only via legal signed transitions evidence proves' };
    }
    return { action: RECONCILE_ACTIONS.GATED_RECOVERY, requiresOperator: true,
      reason: 'Docker advanced, row did not, transition illegal or evidence insufficient' };
  }
  if (isTerminal(s.operationState) && s.cleanupRemains) {
    return { action: RECONCILE_ACTIONS.COMPLETE_CLEANUP, requiresOperator: false,
      reason: 'row terminal, journal cleanup remains; clear gate only by two-phase clear' };
  }
  return { action: RECONCILE_ACTIONS.CONSISTENT, requiresOperator: false, reason: 'records agree' };
}

// Recovery by stage (sidecar crash / host reboot / Docker restart).
export function recoveryByStage(operationState, ctx = {}) {
  switch (operationState) {
    case 'requested': case 'fetching': case 'verifying':
      return { action: 'mark-failed-or-reprepare', gate: 'never-set', oldContainer: 'untouched' };
    case 'preflight': case 'building':
      return { action: 'record-failed-retain-staged-per-retention', gate: 'never-set', oldContainer: 'serving' };
    case 'maintenance':
      return { action: ctx.drainConclusive ? 'resume-handover' : 'record-failed-then-two-phase-clear-after-health',
        gate: 'set', oldContainer: 'gated' };
    case 'old-stopped-candidate-not-started':
      return { action: 'restart-previous-gated-health-check-record-failed-or-rolled-back',
        gate: 'set', migrationCouldHaveRun: false };
    case 'migrating': case 'validating':
      return { action: 'resume-health-gate-to-persisted-deadline-then-promote-or-rollback',
        gate: 'set', deadline: ctx.persistedDeadline || null };
    case 'rolling_back':
      return { action: 'complete-rollback-from-journal-else-recovery', gate: 'set' };
    default:
      if (ctx.schemaBeyondPrevious && !ctx.verifiedBackup) {
        return { action: 'recovery-db-intact-gate-set', gate: 'set', requiresOperator: true };
      }
      return { action: 'gated-recovery', gate: 'set', requiresOperator: true };
  }
}
