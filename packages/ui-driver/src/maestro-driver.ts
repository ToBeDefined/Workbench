import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFile } from 'node:child_process';
import { GateEvidenceSchema } from '@wb/contracts/verification';
import type { GateEvidence } from '@wb/contracts/verification';
import type {
  UiAction,
  UiObservation,
  UiActionResult,
  UiCaptureKind,
  UiCaptureResult,
  DeviceTarget,
  DeviceLease,
  UiDriverKind,
} from '@wb/contracts/devices';
import { UiDriverError } from './types.js';
import { assertLeaseValid } from './capability-guard.js';
import { validateMaestroFlow, MAX_MAESTRO_FLOW_BYTES } from './maestro-flow.js';

export interface JobRunnerHandleLike {
  id: string;
  done: Promise<{ exitCode: number | null; status: string; durationMs?: number }>;
  cancel(reason: string): Promise<void>;
}

export interface JobRunnerLike {
  start(spec: {
    id: string;
    kind: string;
    argv: string[];
    cwd: string;
    env?: Record<string, string>;
    timeoutMs: number;
    maxInlineBytes?: number;
  }): JobRunnerHandleLike;
}

export interface MaestroBinaryInfo {
  looksLikeMobileMaestro: boolean;
  supportsDeviceFlag: boolean;
  supportsJunitFormat: boolean;
  reason?: string | undefined;
}

export function inspectMaestroHelpText(helpText: string): MaestroBinaryInfo {
  const t = String(helpText ?? '');
  if (/does not accept bare intent text|delegate\s+"prompt"|explore\s+"prompt"/i.test(t) && !/junit/i.test(t)) {
    return {
      looksLikeMobileMaestro: false,
      supportsDeviceFlag: false,
      supportsJunitFormat: false,
      reason: 'local `maestro` binary on PATH is a non-mobile-test CLI (AI orchestration wrapper), not mobile.dev Maestro',
    };
  }
  const supportsDeviceFlag = /--device\b/.test(t);
  const supportsJunitFormat = /--format\b/.test(t) && /junit/i.test(t);
  const looksLikeMobileMaestro = /\btest\b/.test(t) && supportsJunitFormat;
  return {
    looksLikeMobileMaestro,
    supportsDeviceFlag,
    supportsJunitFormat,
    ...(looksLikeMobileMaestro ? {} : { reason: 'help output does not advertise maestro test with JUnit --format support' }),
  };
}

export interface MaestroArgvOptions {
  maestroBin?: string;
  flowPath: string;
  nativeId: string;
  junitPath: string;
  extraArgs?: string[];
  deviceFlagBeforeTest?: boolean;
}

export function buildMaestroTestArgv(opts: MaestroArgvOptions): string[] {
  const bin = opts.maestroBin ?? 'maestro';
  const deviceFirst = opts.deviceFlagBeforeTest ?? true;
  const testTail = [
    'test',
    ...(deviceFirst ? [] : ['--device', opts.nativeId]),
    opts.flowPath,
    '--format', 'junit',
    '--output', opts.junitPath,
    ...(opts.extraArgs ?? []),
  ];
  return [bin, ...(deviceFirst ? ['--device', opts.nativeId] : []), ...testTail];
}

export interface MaestroRunInput {
  flowPath: string;
  deviceLease: DeviceLease;
  outputDir: string;
  treeHash?: string | undefined;
  timeoutMs?: number | undefined;
  maestroBin?: string | undefined;
  extraArgs?: string[] | undefined;
  deviceFlagBeforeTest?: boolean | undefined;
  jobRunner?: JobRunnerLike | undefined;
}

export interface JUnitCounts {
  totalTests: number;
  passedCount: number;
  failedCount: number;
  errorCount: number;
  skippedCount: number;
  failureMessages: string[];
}

export function parseMaestroJunitSummary(xml: string): JUnitCounts {
  const text = String(xml ?? '');
  const testcaseTags = text.match(/<(?:[\w.-]+:)?testcase\b/g) ?? [];
  const failureTags = text.match(/<(?:[\w.-]+:)?failure\b/g) ?? [];
  const errorTags = text.match(/<(?:[\w.-]+:)?error\b/g) ?? [];
  const skippedTags = text.match(/<(?:[\w.-]+:)?skipped\b/g) ?? [];

  let total = testcaseTags.length;
  let fCount = failureTags.length;
  let eCount = errorTags.length;
  let sCount = skippedTags.length;

  if (total === 0) {
    const attrNum = (name: string): number | null => {
      const m = new RegExp(`\\b${name}="(\\d+)"`).exec(text);
      return m ? Number(m[1]) : null;
    };
    const t = attrNum('tests');
    if (t !== null) {
      total = t;
      fCount = attrNum('failures') ?? fCount;
      eCount = attrNum('errors') ?? eCount;
      sCount = attrNum('skipped') ?? sCount;
    }
  }

  const msgs: string[] = [];
  const msgRe = /<(?:[\w.-]+:)?(?:failure|error)\b[^>]*?(?:message="([^"]*)")?[^>]*>([\s\S]*?)<\/(?:[\w.-]+:)?(?:failure|error)>/g;
  let mm: RegExpExecArray | null;
  while ((mm = msgRe.exec(text)) !== null && msgs.length < 20) {
    const raw = (mm[1] || mm[2] || '').replace(/<!\[CDATA\[|\]\]>/g, '').trim();
    if (raw) msgs.push(raw.slice(0, 1024));
  }

  return {
    totalTests: total,
    passedCount: Math.max(0, total - fCount - eCount - sCount),
    failedCount: fCount,
    errorCount: eCount,
    skippedCount: sCount,
    failureMessages: msgs,
  };
}

export interface MaestroRunSummary {
  ok: boolean;
  exitCode: number | null;
  status: 'pass' | 'fail' | 'infrastructure_error';
  treeHash: string;
  flowSha256: string;
  junitPath: string;
  jobIds: string[];
  totalTests: number;
  passedCount: number;
  failedCount: number;
  errorCount: number;
  skippedCount: number;
  summary: string;
  verdict: 'pass' | 'fail' | 'inconclusive' | 'infrastructure_error';
}

export function maestroSummaryToGateEvidence(summary: MaestroRunSummary, gateId = 'maestro-flow', now = Date.now()): GateEvidence {
  const evVerdict: GateEvidence['verdict'] = summary.verdict === 'pass'
    ? 'pass'
    : summary.verdict === 'fail'
      ? 'fail'
      : summary.verdict === 'infrastructure_error'
        ? 'infrastructure_error'
        : 'inconclusive';
  return GateEvidenceSchema.parse({
    id: 'ev_maestro_' + crypto.createHash('sha256').update(summary.flowSha256 + summary.treeHash + String(now)).digest('hex').slice(0, 16),
    gateId,
    kind: 'ui_test',
    treeHash: summary.treeHash,
    verdict: evVerdict,
    summary: summary.summary.slice(0, 8192),
    originalFailureSeen: summary.failedCount > 0,
    createdAt: now,
  });
}

export interface MaestroFlowRunnerOptions {
  jobRunner?: JobRunnerLike;
  maestroBin?: string;
  treeHash?: string;
  now?: () => number;
}

export class MaestroFlowRunner {
  private readonly opts: MaestroFlowRunnerOptions;

  constructor(opts: MaestroFlowRunnerOptions = {}) {
    this.opts = opts;
  }

  async runMaestroFlow(input: MaestroRunInput): Promise<MaestroRunSummary> {
    assertLeaseValid(input.deviceLease, { now: this.opts.now ? this.opts.now() : Date.now() });
    const jobRunner = input.jobRunner ?? this.opts.jobRunner;
    if (!jobRunner) {
      throw new UiDriverError('JOB_RUNNER_REQUIRED', 'MaestroFlowRunner requires injected JobRunner port (no implicit child_process spawn)');
    }
    if (!input.flowPath || !fs.existsSync(input.flowPath) || !fs.statSync(input.flowPath).isFile()) {
      throw new UiDriverError('FLOW_FILE_NOT_FOUND', `Maestro flow file does not exist: ${input.flowPath}`);
    }
    const st = fs.statSync(input.flowPath);
    if (st.size > MAX_MAESTRO_FLOW_BYTES) {
      throw new UiDriverError('FLOW_FILE_TOO_LARGE', `Maestro flow file exceeds ${MAX_MAESTRO_FLOW_BYTES} bytes`);
    }
    const content = fs.readFileSync(input.flowPath, 'utf8');
    const validation = validateMaestroFlow(content);
    if (!validation.ok) {
      throw new UiDriverError('MAESTRO_FLOW_VALIDATION_FAILED', `Maestro flow failed static whitelist validation: ${validation.errors.map((e) => e.code + ': ' + e.message).join('; ')}`, { errors: validation.errors });
    }

    fs.mkdirSync(input.outputDir, { recursive: true, mode: 0o700 });
    const junitPath = path.join(input.outputDir, `maestro-junit-${crypto.randomUUID()}.xml`);
    const maestroBin = input.maestroBin ?? this.opts.maestroBin ?? 'maestro';
    const argv = buildMaestroTestArgv({
      maestroBin,
      flowPath: path.resolve(input.flowPath),
      nativeId: input.deviceLease.nativeId,
      junitPath,
      ...(input.extraArgs ? { extraArgs: input.extraArgs } : {}),
      ...(input.deviceFlagBeforeTest !== undefined ? { deviceFlagBeforeTest: input.deviceFlagBeforeTest } : {}),
    });

    const flowSha256 = crypto.createHash('sha256').update(content, 'utf8').digest('hex');
    const treeHash = input.treeHash ?? this.opts.treeHash ?? flowSha256;
    const jobId = `maestro-${crypto.randomUUID().slice(0, 8)}`;

    const handle = jobRunner.start({
      id: jobId,
      kind: 'maestro-flow',
      argv,
      cwd: input.outputDir,
      timeoutMs: input.timeoutMs ?? 180_000,
      maxInlineBytes: 16 * 1024,
    });
    const jobRes = await handle.done;
    const exitCode = jobRes.exitCode;

    let junitXml = '';
    if (fs.existsSync(junitPath) && fs.statSync(junitPath).isFile()) {
      junitXml = fs.readFileSync(junitPath, 'utf8');
    }
    const counts = junitXml ? parseMaestroJunitSummary(junitXml) : null;
    const failedCount = counts ? counts.failedCount + counts.errorCount : 0;
    const pass = exitCode === 0 && (counts ? failedCount === 0 : true);
    const hasTestFailure = exitCode !== 0 && counts !== null && counts.totalTests > 0 && failedCount > 0;

    const status: MaestroRunSummary['status'] = pass
      ? 'pass'
      : hasTestFailure
        ? 'fail'
        : exitCode !== 0 && (!counts || counts.totalTests === 0)
          ? 'infrastructure_error'
          : 'fail';

    const verdict: MaestroRunSummary['verdict'] = status === 'pass' ? 'pass' : status === 'fail' ? 'fail' : 'infrastructure_error';
    const totalTests = counts ? counts.totalTests : 0;
    const passedCount = counts ? counts.passedCount : pass ? 0 : 0;
    const summaryText = pass
      ? `Maestro flow passed (${totalTests} test(s), treeHash=${treeHash.slice(0, 12)}...)`
      : `Maestro flow ${status} (exit=${exitCode}, tests=${totalTests}, failures=${failedCount}, treeHash=${treeHash.slice(0, 12)}...)${counts?.failureMessages.length ? ': ' + counts.failureMessages[0] : ''}`;

    return {
      ok: pass,
      exitCode,
      status,
      treeHash,
      flowSha256,
      junitPath,
      jobIds: [handle.id || jobId],
      totalTests,
      passedCount: counts ? counts.passedCount : passedCount,
      failedCount,
      errorCount: counts ? counts.errorCount : 0,
      skippedCount: counts ? counts.skippedCount : 0,
      summary: summaryText.slice(0, 8192),
      verdict,
    };
  }
}

export async function runMaestroFlow(input: MaestroRunInput): Promise<MaestroRunSummary> {
  return new MaestroFlowRunner({
    ...(input.jobRunner ? { jobRunner: input.jobRunner } : {}),
    ...(input.maestroBin ? { maestroBin: input.maestroBin } : {}),
    ...(input.treeHash ? { treeHash: input.treeHash } : {}),
  }).runMaestroFlow(input);
}

export class MaestroDriver {
  readonly kind: UiDriverKind = 'maestro';
  private readonly runner: MaestroFlowRunner;

  constructor(opts: MaestroFlowRunnerOptions = {}) {
    this.runner = new MaestroFlowRunner(opts);
  }

  supports(target: DeviceTarget): boolean {
    return target.platform === 'ios' || target.platform === 'android';
  }

  runMaestroFlow(input: MaestroRunInput): Promise<MaestroRunSummary> {
    return this.runner.runMaestroFlow(input);
  }

  async observe(_lease: DeviceLease): Promise<UiObservation> {
    throw new UiDriverError('MAESTRO_FLOW_RUNNER_ONLY', 'Maestro is a deterministic flow runner; use BaguetteDriver/SimUseDriver for exploratory observe');
  }

  async act(_lease: DeviceLease, _action: UiAction): Promise<UiActionResult> {
    throw new UiDriverError('MAESTRO_FLOW_RUNNER_ONLY', 'Maestro does not drive ad-hoc single UI actions; submit a validated flow via runMaestroFlow');
  }

  async capture(_lease: DeviceLease, _kind: UiCaptureKind): Promise<UiCaptureResult> {
    throw new UiDriverError('MAESTRO_FLOW_RUNNER_ONLY', 'Maestro captures artifacts via takeScreenshot inside validated flows');
  }
}

export async function probeLocalMaestroCli(execFn?: (argv: string[]) => Promise<{ stdout: string }>): Promise<MaestroBinaryInfo> {
  if (execFn) {
    const r = await execFn(['maestro', '--help']);
    return inspectMaestroHelpText(r.stdout);
  }
  return new Promise((resolve) => {
    execFile('maestro', ['--help'], { timeout: 10_000, shell: false }, (err, stdout) => {
      resolve(inspectMaestroHelpText(String(stdout || '')));
    });
  });
}
