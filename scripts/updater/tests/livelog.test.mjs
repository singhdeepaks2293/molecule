// Live GUI update/build logs (#35): bounded scrubbed tail captured
// by the sidecar, exposed via statusReport, journaled at build end.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { LiveLog, scrubLogLine, LIVE_LOG_MAX_LINES } from '../lib/livelog.mjs';
import { runArgv, ComposeDriver } from '../lib/compose.mjs';
import { statusReport } from '../sidecar.mjs';

test('scrub: secrets redacted, build lines pass through', () => {
  assert.equal(scrubLogLine('#12 [build 3/7] RUN npm ci'), '#12 [build 3/7] RUN npm ci');
  assert.ok(!scrubLogLine('PASSWORD=hunter2 done').includes('hunter2'));
  assert.ok(!scrubLogLine('api_key: abc123xyz').includes('abc123xyz'));
  assert.ok(!scrubLogLine('Authorization: Bearer abc.def.ghi').includes('abc.def'));
  assert.ok(!scrubLogLine('clone https://user:tok123@github.com/x/y').includes('tok123'));
  assert.ok(!scrubLogLine('token ghp_1234567890abcdefghij').includes('ghp_'));
  assert.equal(scrubLogLine('\x1b[36m#5\x1b[0m DONE'), '#5 DONE');
});

test('LiveLog: bounded tail, stage lines, snapshot copy', () => {
  const log = new LiveLog({ maxLines: 5 });
  log.begin('op-1');
  log.setStage('building');
  for (let i = 0; i < 10; i++) log.push(`line ${i}`);
  const snap = log.snapshot();
  assert.equal(snap.operationId, 'op-1');
  assert.equal(snap.stage, 'building');
  assert.equal(snap.lines.length, 5);
  assert.equal(snap.lines.at(-1), 'line 9');
  snap.lines.push('mutated');
  assert.equal(log.snapshot().lines.length, 5);
  assert.ok(LIVE_LOG_MAX_LINES >= 100);
  assert.equal(log.push('   '), null);
});

test('runArgv: onLine streams split lines incl. \\r progress + partial tail', async () => {
  const lines = [];
  const r = await runArgv(
    [process.execPath, '-e', "process.stdout.write('#1 a\\r#2 b\\n#3 partial')"],
    { onLine: (l) => lines.push(l) });
  assert.equal(r.code, 0);
  assert.deepEqual(lines, ['#1 a', '#2 b', '#3 partial']);
});

test('buildCandidate: no --progress flag (legacy builder), plain via env, onLine forwarded', async () => {
  let seen = null;
  const driver = new ComposeDriver({
    projectName: 'molecule', projectDirectory: '/tmp',
    runner: async (argv, opts) => { seen = { argv, opts }; opts.onLine('#1 building'); return { code: 0, stdout: '', stderr: '' }; },
  });
  const lines = [];
  const out = await driver.buildCandidate({
    checkoutDir: '/tmp', candidateCommit: 'a'.repeat(40),
    onLine: (l) => lines.push(l),
  });
  assert.ok(!seen.argv.some((a) => a.startsWith('--progress')),
    'legacy builder rejects --progress (exit 125)');
  assert.equal(seen.opts.env.BUILDKIT_PROGRESS, 'plain');
  assert.deepEqual(lines, ['#1 building']);
  assert.equal(out.tag, `molecule-web:${'a'.repeat(12)}`);
});

test('statusReport: stage + bounded logTail exposed for GUI poll', () => {
  const liveLog = new LiveLog();
  liveLog.begin('op-9');
  liveLog.setStage('building');
  liveLog.push('#7 [engine] RUN cargo build');
  liveLog.push('SECRET_TOKEN=should-not-appear');
  const report = statusReport({
    journal: { records: [], stats: () => ({}) },
    cfg: {}, gate: null, keys: null, adoption: null,
    reconciled: true, needsOperator: false, reconcileReport: null,
    approvals: null,
    orchestrator: {
      runningOperationId: 'op-9', lastResult: null, opState: 'building',
      liveLog, latestDeployedCommit: () => 'b'.repeat(40),
    },
  });
  assert.equal(report.stage, 'building');
  assert.equal(report.logOperationId, 'op-9');
  assert.ok(report.logTail.some((l) => l.includes('cargo build')));
  assert.ok(!report.logTail.join('\n').includes('should-not-appear'));
});

test('runArgv: output tail-capped with truncation reported; upService no-build/pull-never', async () => {
  const r = await runArgv(
    [process.execPath, '-e', "process.stdout.write('x'.repeat(10000) + 'TAIL')"],
    { maxOutputBytes: 100 });
  assert.equal(r.stdout.length, 100);
  assert.ok(r.stdout.endsWith('TAIL'));
  assert.equal(r.stdoutTruncated, true);
  assert.ok(r.stdoutDroppedBytes > 9000);

  let seen = null;
  const driver = new ComposeDriver({
    projectName: 'molecule', projectDirectory: '/tmp',
    runner: async (argv) => { seen = argv; return { code: 0, stdout: '', stderr: '' }; },
  });
  await driver.upService();
  assert.ok(seen.includes('--no-build'));
  assert.deepEqual(seen.slice(seen.indexOf('--pull'), seen.indexOf('--pull') + 2),
    ['--pull', 'never']);
});
