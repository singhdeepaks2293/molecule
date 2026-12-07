// Bounded, secret-scrubbed live log tail for GUI update progress
// (#35). The sidecar captures docker build output lines here while a
// run executes; statusReport exposes the tail so the Updates panel
// can show a scrolling log instead of a silent stage label. Lines
// are scrubbed before they are stored anywhere (status or journal):
// build output must never carry a credential into either.

export const LIVE_LOG_MAX_LINES = 200;
export const LIVE_LOG_MAX_LINE_CHARS = 300;

// Conservative scrub: key=value / key: value secrets, bearer/basic
// auth, URL userinfo, and long opaque tokens. Ordinary build lines
// (step numbers, package names, hashes in labels) pass through.
const SCRUB_PATTERNS = [
  [/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]+/g, '$1 [redacted]'],
  [/\b([A-Za-z0-9_]*(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credential|auth)[A-Za-z0-9_]*)\s*[:=]\s*\S+/gi, '$1=[redacted]'],
  [/([a-z][a-z0-9+.-]*:\/\/)[^/@\s]+@/gi, '$1[redacted]@'],
  [/\bghp_[A-Za-z0-9]{20,}\b/g, '[redacted]'],
  [/\bgithub_pat_[A-Za-z0-9_]{20,}\b/g, '[redacted]'],
  [/-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)/g, '[redacted private key]'],
];

export function scrubLogLine(line) {
  let out = String(line ?? '')
    // Strip ANSI escapes + control chars (build progress redraws).
    .replace(/\x1b\[[0-9;?]*[A-Za-z]/g, '')
    .replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, '')
    .replace(/\s+$/, '');
  for (const [re, replacement] of SCRUB_PATTERNS) out = out.replace(re, replacement);
  if (out.length > LIVE_LOG_MAX_LINE_CHARS) {
    out = out.slice(0, LIVE_LOG_MAX_LINE_CHARS) + '…';
  }
  return out;
}

export class LiveLog {
  constructor({ maxLines = LIVE_LOG_MAX_LINES } = {}) {
    this.maxLines = maxLines;
    this.operationId = null;
    this.stage = null;
    this.lines = [];
  }

  begin(operationId) {
    this.operationId = operationId;
    this.stage = null;
    this.lines = [];
  }

  setStage(stage) {
    this.stage = stage;
    this.push(`— stage: ${stage} —`);
  }

  push(line) {
    const scrubbed = scrubLogLine(line);
    if (!scrubbed.trim()) return null;
    this.lines.push(scrubbed);
    if (this.lines.length > this.maxLines) {
      this.lines.splice(0, this.lines.length - this.maxLines);
    }
    return scrubbed;
  }

  // Snapshot for statusReport / journal. Always a copy.
  snapshot() {
    return {
      operationId: this.operationId,
      stage: this.stage,
      lines: [...this.lines],
    };
  }
}
