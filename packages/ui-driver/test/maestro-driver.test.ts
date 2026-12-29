import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { validateMaestroFlow } from '../src/maestro-flow.js';
import {
  MaestroFlowRunner,
  runMaestroFlow,
  buildMaestroTestArgv,
  inspectMaestroHelpText,
  maestroSummaryToGateEvidence,
} from '../src/maestro-driver.js';
import type { JobRunnerLike } from '../src/maestro-driver.js';
import type { DeviceLease } from '../src/types.js';

const dirs: string[] = [];
afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-maestro-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-maestro-'));
  dirs.push(d);
  return d;
}

function lease(): DeviceLease {
  return {
    leaseId: 'mq-l1',
    deviceId: 'mq-d1',
    nativeId: 'EMULATOR-LEASE-5556',
    platform: 'android',
    kind: 'emulator',
    ownedByWorkbench: true,
    fencingToken: 3,
    status: 'active',
    cleanupPolicy: 'L1',
    expiresAt: Date.now() + 60_000,
    acquiredAt: Date.now(),
  };
}

const GOOD_FLOW = `appId: com.example.wbtoy
---
- launchApp
- tapOn:
    id: "toggle_persist"
- assertVisible: "DETAIL_OK"
- inputText: "hello world"
`;

describe('validateMaestroFlow static whitelist & step/size caps', () => {
  it('accepts clean UI assertion flow and rejects runScript/evalScript and non-whitelist commands', () => {
    const ok = validateMaestroFlow(GOOD_FLOW);
    expect(ok.ok).toBe(true);
    expect(ok.appId).toBe('com.example.wbtoy');
    expect(ok.stepCount).toBe(4);

    const evil = validateMaestroFlow(`appId: com.example.wbtoy\n---\n- launchApp\n- runScript: "rm -rf /tmp/x"\n`);
    expect(evil.ok).toBe(false);
    expect(evil.errors.some((e) => e.code === 'DISALLOWED_SCRIPT_COMMAND')).toBe(true);

    const evalF = validateMaestroFlow(`appId: com.example.app\n---\n- evalScript: "cat ~/.ssh/id_rsa"\n`);
    expect(evalF.ok).toBe(false);
    expect(evalF.errors.some((e) => e.code === 'DISALLOWED_SCRIPT_COMMAND')).toBe(true);

    const shell = validateMaestroFlow(`appId: x\n---\n- shell: "id"\n`);
    expect(shell.ok).toBe(false);

    const clearState = validateMaestroFlow(`appId: x\n---\n- clearState\n`);
    expect(clearState.ok).toBe(false);
    expect(validateMaestroFlow(`appId: x\n---\n- clearState\n`, { allowClearState: true }).ok).toBe(true);
  });

  it('enforces step count limit and file byte limit', () => {
    const many = 'appId: a\n---\n' + Array.from({ length: 25 }, () => '- tapOn: "ok"').join('\n');
    const r = validateMaestroFlow(many, { maxSteps: 10 });
    expect(r.ok).toBe(false);
    expect(r.errors.some((e) => e.code === 'TOO_MANY_FLOW_STEPS')).toBe(true);

    const big = validateMaestroFlow('appId: a\n---\n- inputText: "' + 'x'.repeat(5000) + '"', { maxBytes: 1024 });
    expect(big.ok).toBe(false);
    expect(big.errors.some((e) => e.code === 'FLOW_FILE_TOO_LARGE')).toBe(true);
  });
});

describe('runMaestroFlow via injected JobRunner', () => {
  function makeFakeJobRunner(opts: { exitCode: number; writeJunit?: string; onStart?: (spec: { argv: string[] }) => void }): JobRunnerLike & { started: Array<{ id: string; kind: string; argv: string[] }> } {
    const started: Array<{ id: string; kind: string; argv: string[] }> = [];
    return {
      started,
      start(spec) {
        started.push(spec);
        opts.onStart?.(spec);
        const junitPath = spec.argv[spec.argv.indexOf('--output') + 1];
        if (opts.writeJunit !== undefined) fs.writeFileSync(junitPath, opts.writeJunit, 'utf8');
        return {
          id: spec.id,
          done: Promise.resolve({ exitCode: opts.exitCode, status: opts.exitCode === 0 ? 'succeeded' : 'failed', durationMs: 10 }),
          cancel: async () => {},
        };
      },
    };
  }

  it('builds argv with --device <nativeId>, test, --format junit and --output and converts passing JUnit to Evidence with treeHash', async () => {
    const dir = tempDir();
    const flowPath = path.join(dir, 'flow.yaml');
    fs.writeFileSync(flowPath, GOOD_FLOW);
    const outDir = path.join(dir, 'out');
    const l = lease();

    const junitPass = '<testsuite name="m" tests="2" failures="0" errors="0" skipped="0"><testcase name="a"/><testcase name="b"/></testsuite>';
    const jr = makeFakeJobRunner({ exitCode: 0, writeJunit: junitPass });

    const summary = await runMaestroFlow({ flowPath, deviceLease: l, outputDir: outDir, jobRunner: jr, treeHash: 'abc123treehash' });
    expect(jr.started.length).toBe(1);
    const argv = jr.started[0].argv;
    expect(argv).toContain('--device');
    expect(argv[argv.indexOf('--device') + 1]).toBe(l.nativeId);
    expect(argv).toContain('test');
    expect(argv[argv.indexOf('--format') + 1]).toBe('junit');
    expect(argv).toContain('--output');

    expect(summary.ok).toBe(true);
    expect(summary.status).toBe('pass');
    expect(summary.treeHash).toBe('abc123treehash');
    expect(summary.jobIds).toEqual([summary.jobIds[0]]);

    const ev = maestroSummaryToGateEvidence(summary, 'maestro-regression');
    expect(ev.treeHash).toBe('abc123treehash');
    expect(ev.gateId).toBe('maestro-regression');
    expect(ev.verdict).toBe('pass');
    expect(ev.kind).toBe('ui_test');

    const alt = buildMaestroTestArgv({ flowPath, nativeId: 'UDID2', junitPath: '/tmp/j.xml', deviceFlagBeforeTest: false });
    expect(alt.indexOf('test')).toBeLessThan(alt.indexOf('--device'));
  });

  it('refuses malicious runScript flow before calling JobRunner at all', async () => {
    const dir = tempDir();
    const flowPath = path.join(dir, 'evil.yaml');
    fs.writeFileSync(flowPath, 'appId: com.bad\n---\n- runScript: "touch /tmp/pwned"\n');
    const jr = makeFakeJobRunner({ exitCode: 0 });
    await expect(runMaestroFlow({ flowPath, deviceLease: lease(), outputDir: path.join(dir, 'out'), jobRunner: jr })).rejects.toThrow(/whitelist validation|DISALLOWED_SCRIPT_COMMAND/);
    expect(jr.started.length).toBe(0);
  });

  it('maps test failure JUnit and infra non-zero exit to appropriate statuses and Evidence verdicts', async () => {
    const dir = tempDir();
    const flowPath = path.join(dir, 'flow.yaml');
    fs.writeFileSync(flowPath, GOOD_FLOW);

    const jrFail = makeFakeJobRunner({
      exitCode: 1,
      writeJunit: '<testsuite tests="1" failures="1" errors="0"><testcase name="x"><failure message="assert failed">boom</failure></testcase></testsuite>',
    });
    const sFail = await new MaestroFlowRunner({ jobRunner: jrFail }).runMaestroFlow({ flowPath, deviceLease: lease(), outputDir: path.join(dir, 'o1'), treeHash: 'treeXYZ' });
    expect(sFail.ok).toBe(false);
    expect(sFail.status).toBe('fail');
    expect(sFail.failedCount).toBe(1);
    expect(maestroSummaryToGateEvidence(sFail).verdict).toBe('fail');

    const jrInfra = makeFakeJobRunner({ exitCode: 2 });
    const sInfra = await runMaestroFlow({ flowPath, deviceLease: lease(), outputDir: path.join(dir, 'o2'), jobRunner: jrInfra, treeHash: 'treeInfra' });
    expect(sInfra.status).toBe('infrastructure_error');
    expect(maestroSummaryToGateEvidence(sInfra).verdict).toBe('infrastructure_error');
  });
});

describe('local maestro binary recognition', () => {
  it('detects that AI orchestration maestro wrapper is NOT mobile Maestro and recognizes mobile JUnit help', () => {
    const aiHelp = '[maestro] Unknown command: "test"\nThe maestro CLI does not accept bare intent text.\nmaestro run next|brief|check|complete\nmaestro delegate "prompt" --to <tool>\n';
    const info = inspectMaestroHelpText(aiHelp);
    expect(info.looksLikeMobileMaestro).toBe(false);
    expect(info.reason).toMatch(/non-mobile-test/);

    const mobileHelp = 'Usage: maestro test [options] <flow>\nOptions:\n  --device <id>\n  --format <format>  (junit)\n  --output <file>\n';
    expect(inspectMaestroHelpText(mobileHelp).looksLikeMobileMaestro).toBe(true);
  });
});
