// Image alias table + retention (plan D5 incl. v0.6 correction 6,
// v0.7 clarification 3). Exact image IDs in the journal are
// authoritative; aliases are operator conveniences. Losing an alias
// never makes an image deletion-eligible: eligibility is deadline
// based only. Retained images carry molecule-web:retained-<id12>.
// External deletion is detected, never assumed away, with
// role-specific consequences.
export const IMAGE_REPO = 'molecule-web';
export const commitTag = (commit) => `${IMAGE_REPO}:${commit.slice(0, 12)}`;
export const aliasTag = (alias) => `${IMAGE_REPO}:${alias}`;
export const retainedTag = (imageId) =>
  `${IMAGE_REPO}:retained-${imageId.replace(/^sha256:/, '').slice(0, 12)}`;

// Alias-state transition table (D5). A=deployed, B=candidate, P=prior previous.
export const ALIAS_TABLE = Object.freeze({
  adoption:            { current: 'A', previous: 'A', staged: null },
  'pre-build':         { current: 'A', previous: 'P', staged: 'prior-or-null' },
  'candidate-built':   { current: 'A', previous: 'A', staged: 'B' },
  maintenance:         { current: 'A', previous: 'A', staged: 'B' },
  'candidate-running': { current: 'A', previous: 'A', staged: 'B' },
  'final-promotion':   { current: 'B', previous: 'A', staged: 'B' },
  'health-failure':    { current: 'A', previous: 'A', staged: 'B' },
  'rolled-back':       { current: 'A', previous: 'A', staged: 'B' },
  recovery:            { current: 'A', previous: 'A', staged: 'B' },
});

export class Retention {
  constructor({ journal, docker, clock = () => new Date() }) {
    this.journal = journal;
    this.docker = docker;
    this.clock = clock;
  }

  // Journal intent/outcome around every tag move; idempotent.
  async moveAlias(alias, imageId, operationId = null) {
    const intent = this.journal.intent('alias-move', { operationId, alias, imageId, ref: aliasTag(alias) });
    try {
      await this.docker.tagImage(imageId, IMAGE_REPO, alias);
      await this.docker.verifyTagResolvesTo(aliasTag(alias), imageId);
    } catch (e) {
      // Resolve the intent: a dangling alias-move is indistinguishable
      // from a crash mid-move at startup reconciliation.
      this.journal.outcome('alias-move', { operationId, intentSeq: intent.seq, alias, imageId, error: e.message });
      throw e;
    }
    this.journal.outcome('alias-move', { operationId, intentSeq: intent.seq, alias, imageId });
  }

  async recordRetained({ imageId, role, deadlineISO, operationId = null }) {
    const tag = retainedTag(imageId);
    const intent = this.journal.intent('retention-record', {
      operationId, imageId, role, deadline: deadlineISO, retentionTag: tag,
    });
    try {
      await this.docker.tagImage(imageId, IMAGE_REPO, tag.split(':')[1]);
    } catch (e) {
      this.journal.outcome('retention-record', {
        operationId, intentSeq: intent.seq, imageId, role, error: e.message,
      });
      throw e;
    }
    this.journal.append('retention', {
      operationId, intentSeq: intent.seq, imageId, role,
      deadline: deadlineISO, retentionTag: tag,
    });
  }

  // Latest retention record per image ID.
  retainedImages() {
    const byId = new Map();
    const resolvedIntents = new Set();
    for (const r of this.journal.records) {
      if ((r.kind === 'outcome' || r.kind === 'observation' || r.kind === 'retention') &&
          r.intentSeq != null) resolvedIntents.add(r.intentSeq);
    }
    for (const r of this.journal.records) {
      if (r.kind === 'retention') byId.set(r.imageId, r);
      // A dangling retention-record intent (crash after intent/tag,
      // before the retention record) still protects the image: the
      // intent carries role+deadline, so synthesize the record
      // rather than leaving the image unprotected/unverified.
      if (r.kind === 'intent' && r.action === 'retention-record' &&
          !resolvedIntents.has(r.seq) && r.imageId && !byId.has(r.imageId)) {
        byId.set(r.imageId, { ...r, kind: 'retention', danglingIntentSeq: r.seq });
      }
      // Only a successful (or already-absent) delete drops the
      // record; an error outcome must stay eligible for retry and
      // visible to verifyRetained, not silently forgotten.
      if (r.kind === 'outcome' && r.action === 'image-delete' && !r.error) byId.delete(r.imageId);
    }
    return [...byId.values()];
  }

  isEligible(record, now = this.clock()) {
    return Date.parse(record.deadline) <= now.getTime();
  }

  // Verify every retained ID still exists and its retention tag
  // resolves to it. Returns breaches with D5 consequences:
  // historical -> recorded breach, preflight refuses until operator
  // acknowledgement; staged -> run refused; current/rollback ->
  // gated recovery, no substitute.
  async verifyRetained() {
    const breaches = [];
    for (const rec of this.retainedImages()) {
      // Deadline elapsed = deletion-eligible: a missing/drifted
      // expired image is expected, not a breach (current serving
      // image excepted: its loss is gated recovery at any age).
      if (rec.role !== 'current' && this.isEligible(rec)) continue;
      const img = await this.docker.inspectImage(rec.imageId);
      if (!img) {
        const consequence = rec.role === 'historical-retained' ? 'breach-ack-required'
          : rec.role === 'staged' ? 'run-refused'
          : 'gated-recovery';
        breaches.push({ imageId: rec.imageId, role: rec.role, deadline: rec.deadline, consequence });
        continue;
      }
      const tagId = await this.docker.imageIdOf(rec.retentionTag);
      if (tagId !== rec.imageId) {
        breaches.push({ imageId: rec.imageId, role: rec.role, deadline: rec.deadline,
          consequence: 'tag-drift', tagResolvesTo: tagId });
      }
    }
    return breaches;
  }

  async journalBreaches(breaches, operationId = null) {
    for (const b of breaches) {
      this.journal.observation('retention-breach', { operationId, ...b });
    }
  }

  breachAcknowledged(imageId) {
    return this.journal.find((r) => r.kind === 'operator-acknowledge' &&
      r.action === 'retention-breach' && r.imageId === imageId).length > 0;
  }

  // Delete only exact journaled IDs whose deadline has elapsed.
  // Never by tag, never broad membership, never a global prune.
  async pruneEligible(operationId = null, { protectedIds = [] } = {}) {
    const deleted = [];
    const protectedSet = new Set(protectedIds.filter(Boolean));
    for (const rec of this.retainedImages()) {
      if (!this.isEligible(rec)) continue;
      if (rec.role === 'current') continue; // serving image is never pruned here
      // Explicit references (deployed/rollback target, candidate)
      // are never pruned, whatever the deadline says.
      if (protectedSet.has(rec.imageId)) {
        this.journal.observation('image-prune-skipped-protected', {
          operationId, imageId: rec.imageId, role: rec.role,
        });
        continue;
      }
      // Never prune an image an alias still names as
      // current/staged/previous, whatever the latest retention
      // role says (roles are per-record, aliases are live pointers;
      // previous is the rollback target after a promotion).
      let aliased = false;
      for (const alias of ['current', 'staged', 'previous']) {
        if (await this.docker.imageIdOf(aliasTag(alias)).catch(() => null) === rec.imageId) {
          aliased = true; break;
        }
      }
      if (aliased) {
        this.journal.observation('image-prune-skipped-aliased', {
          operationId, imageId: rec.imageId, role: rec.role,
        });
        continue;
      }
      const intent = this.journal.intent('image-delete', {
        operationId, imageId: rec.imageId, role: rec.role, deadline: rec.deadline,
      });
      try {
        await this.docker.deleteImage(rec.imageId);
        this.journal.outcome('image-delete', { operationId, intentSeq: intent.seq, imageId: rec.imageId });
        deleted.push(rec.imageId);
      } catch (e) {
        if (e.status === 404) {
          this.journal.observation('image-already-absent', {
            operationId, intentSeq: intent.seq, imageId: rec.imageId,
          });
          this.journal.outcome('image-delete', { operationId, intentSeq: intent.seq, imageId: rec.imageId, alreadyAbsent: true });
          deleted.push(rec.imageId);
        } else {
          // One undeletable image (e.g. still tagged/referenced)
          // must not abort pruning of the rest; journal + continue.
          this.journal.observation('image-delete-failed', {
            operationId, intentSeq: intent.seq, imageId: rec.imageId, error: e.message,
          });
          this.journal.outcome('image-delete', {
            operationId, intentSeq: intent.seq, imageId: rec.imageId, error: e.message,
          });
        }
      }
    }
    return deleted;
  }
}
