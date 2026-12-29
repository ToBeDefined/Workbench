import fs from 'node:fs';
import path from 'node:path';
import { EXIT_CODES, asBooleanFlag, type FlagSpec, type ParsedArgs, type WbCommand, type CommandRunContext } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  repo: { type: 'string', description: 'Repository / workspace root directory', placeholder: '<dir>' },
  platform: { type: 'string', description: 'Target platform: ios | android | both (for verify run)', placeholder: 'ios' },
  gate: { type: 'string', description: 'Gate id(s): comma-separated or JSON array', placeholder: '<gateIds>' },
  scenario: { type: 'string', description: 'Scenario id(s): comma-separated or JSON array', placeholder: '<scenarioIds>' },
  'tree-hash': { type: 'string', description: 'Bind verification evidence to explicit treeHash', placeholder: '<treeHash>' },
  'argv-json': { type: 'string', description: 'JSON command argv array (or array of argv arrays) to run as verification jobs', placeholder: '["node","-e","..."]' },
  cmd: { type: 'string', description: 'Verification command line (tokenized locally into argv, never run via shell; separate multiple with ;;)', placeholder: 'pnpm test' },
  'mobile-spec-json': { type: 'string', description: 'Inline JSON MobileVerifySpec to run on device pool', placeholder: '{"platform":"ios",...}' },
  'mobile-spec-file': { type: 'string', description: 'Path to JSON file containing MobileVerifySpec', placeholder: '<file>' },
  wait: { type: 'boolean', description: 'Wait for verify run to reach terminal status (default true; use --no-wait to return immediately)', default: true },
  'task-id': { type: 'string', description: 'Associate verification run/evidence with taskId', placeholder: '<taskId>' },
  'work-unit-id': { type: 'string', description: 'Associate evidence with workUnitId', placeholder: '<workUnitId>' },
  'idempotency-key': { type: 'string', description: 'Idempotency key for verify.start', placeholder: '<key>' },
  limit: { type: 'string', description: 'Max items for evidence list (default 100)', placeholder: '100' },
};

const HELP = [
  'Usage: wb verify <subcommand> [args] [flags]',
  '',
  'Subcommands:',
  '  wb verify ios [--repo <dir>] (--mobile-spec-json <json> | --cmd "cmd" | --argv-json \'[...]\') [--no-wait] [--json]',
  '  wb verify android [same flags as verify ios]',
  '  wb verify run [--platform ios|android|both] [same flags as verify ios]',
  '  wb verify status <runId> [--json]',
  '  wb verify evidence [--tree-hash H] [--task-id ID] [--gate ID] [--limit N] [--json]',
  '  wb verify devices [--platform ios|android] [--json]',
].join('\n');

const TERMINAL_VERIFY = new Set(['passed', 'failed', 'inconclusive', 'infrastructure_error', 'cancelled']);

function str(args: ParsedArgs, key: string): string | undefined {
  const v = args.flags[key];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function usageFail(ctx: CommandRunContext, message: string): number {
  if (ctx.json) ctx.writeJson({ ok: false, error: { message, exitCode: EXIT_CODES.USAGE }, help: HELP });
  else {
    ctx.writeHuman(`error: ${message}`);
    ctx.writeHuman(HELP);
  }
  return EXIT_CODES.USAGE;
}

export function tokenizeCommandLine(input: string): string[] {
  const out: string[] = [];
  let cur = '';
  let quote: '"' | "'" | null = null;
  let hasToken = false;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote === "'") {
      if (ch === "'") quote = null;
      else cur += ch;
      continue;
    }
    if (quote === '"') {
      if (ch === '"') quote = null;
      else if (ch === '\\' && i + 1 < input.length && (input[i + 1] === '"' || input[i + 1] === '\\')) {
        cur += input[++i];
      } else cur += ch;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      hasToken = true;
      continue;
    }
    if (/\s/.test(ch)) {
      if (cur.length > 0 || hasToken) {
        out.push(cur);
        cur = '';
        hasToken = false;
      }
      continue;
    }
    cur += ch;
  }
  if (cur.length > 0 || hasToken) out.push(cur);
  return out;
}

function parseListFlag(raw: string | undefined): string[] {
  if (!raw) return [];
  const trimmed = raw.trim();
  if (trimmed.startsWith('[')) {
    const parsed = JSON.parse(trimmed) as unknown;
    if (Array.isArray(parsed)) return parsed.filter((x): x is string => typeof x === 'string' && x.length > 0);
    throw new Error(`expected JSON array of strings, got ${trimmed}`);
  }
  return trimmed.split(',').map((s) => s.trim()).filter(Boolean);
}

function parseCommandArrays(args: ParsedArgs): { commands?: string[][]; error?: string } {
  const argvJson = str(args, 'argv-json');
  const cmd = str(args, 'cmd');
  const out: string[][] = [];
  if (argvJson) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(argvJson);
    } catch (e) {
      return { error: `invalid --argv-json: ${String((e as Error).message)}` };
    }
    if (!Array.isArray(parsed)) return { error: '--argv-json must be a JSON array of strings or array of argv arrays' };
    if (parsed.every((x) => typeof x === 'string' && x.length > 0)) {
      out.push(parsed as string[]);
    } else if (parsed.every((c) => Array.isArray(c) && c.length > 0 && c.every((x) => typeof x === 'string'))) {
      for (const c of parsed as string[][]) out.push(c);
    } else {
      return { error: '--argv-json elements must be non-empty strings or non-empty argv arrays' };
    }
  }
  if (cmd) {
    for (const part of cmd.split(';;')) {
      const t = part.trim();
      if (!t) continue;
      const argv = tokenizeCommandLine(t);
      if (argv.length > 0) out.push(argv);
    }
  }
  return out.length > 0 ? { commands: out } : {};
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    t.unref?.();
  });
}

function printVerifyState(ctx: CommandRunContext, state: Record<string, unknown>): void {
  if (ctx.json) {
    ctx.writeJson(JSON.parse(JSON.stringify(state)));
    return;
  }
  ctx.writeHuman(`runId: ${String(state.runId ?? '')}`);
  ctx.writeHuman(`status: ${String(state.status ?? '')}${state.verdict ? ` (verdict=${String(state.verdict)})` : ''}`);
  if (state.treeHash) ctx.writeHuman(`treeHash: ${String(state.treeHash)}`);
  const ids = Array.isArray(state.evidenceIds) ? state.evidenceIds : [];
  ctx.writeHuman(`evidence: ${ids.length} item(s)${ids.length > 0 ? ` [${ids.slice(0, 5).join(', ')}]` : ''}`);
  const summary = typeof state.summary === 'string' ? state.summary : '';
  const m = /EvidencePack:\s*(\S+)/.exec(summary);
  if (m) ctx.writeHuman(`EvidencePack HTML: ${m[1]}`);
  if (summary) ctx.writeHuman(summary);
}

async function runVerifyExecution(args: ParsedArgs, ctx: CommandRunContext, forcedPlatform?: 'ios' | 'android'): Promise<number> {
  const spec: Record<string, unknown> = {
    gateIds: parseListFlag(str(args, 'gate')),
    scenarioIds: parseListFlag(str(args, 'scenario')),
  };
  const platform = forcedPlatform ?? str(args, 'platform');
  if (platform) {
    if (platform !== 'ios' && platform !== 'android' && platform !== 'both') {
      return usageFail(ctx, `invalid platform '${platform}' (expected ios|android|both)`);
    }
    spec.platform = platform;
  }
  const repo = str(args, 'repo') ? path.resolve(str(args, 'repo')!) : ctx.cwd;
  spec.repoRoot = repo;
  spec.workspaceRoot = repo;

  const treeHash = str(args, 'tree-hash');
  if (treeHash) spec.treeHash = treeHash;
  const taskId = str(args, 'task-id');
  if (taskId) spec.taskId = taskId;
  const workUnitId = str(args, 'work-unit-id');
  if (workUnitId) spec.workUnitId = workUnitId;
  const idem = str(args, 'idempotency-key');
  if (idem) spec.idempotencyKey = idem;

  const mobileJson = str(args, 'mobile-spec-json');
  const mobileFile = str(args, 'mobile-spec-file');
  if (mobileJson || mobileFile) {
    try {
      const text = mobileJson ?? fs.readFileSync(path.resolve(mobileFile!), 'utf8');
      spec.mobile = JSON.parse(text) as unknown;
    } catch (e) {
      return usageFail(ctx, `invalid mobile spec JSON: ${String((e as Error).message)}`);
    }
  }

  const cmdRes = parseCommandArrays(args);
  if (cmdRes.error) return usageFail(ctx, cmdRes.error);
  const profile: Record<string, unknown> = {};
  if (cmdRes.commands) profile.commands = cmdRes.commands;
  if (Object.keys(profile).length > 0) spec.profile = profile;

  const started = (await ctx.client.request('verify.start', { spec }, { timeoutMs: 20_000 })) as { runId: string; status: string };
  if (!asBooleanFlag(args.flags.wait, true)) {
    if (ctx.json) ctx.writeJson({ ok: true, runId: started.runId, status: started.status });
    else ctx.writeHuman(`started verify run ${started.runId} (${started.status})`);
    return EXIT_CODES.OK;
  }

  const timeoutRaw = str(args, 'timeout-ms');
  const timeoutMs = timeoutRaw ? Math.max(100, Number(timeoutRaw) || 30_000) : 30_000;
  const deadline = Date.now() + timeoutMs;
  let state = (await ctx.client.request('verify.status', { runId: started.runId })) as Record<string, unknown>;
  while (!TERMINAL_VERIFY.has(String(state.status)) && Date.now() < deadline) {
    await sleep(80);
    state = (await ctx.client.request('verify.status', { runId: started.runId })) as Record<string, unknown>;
  }

  printVerifyState(ctx, state);
  if (!TERMINAL_VERIFY.has(String(state.status))) return EXIT_CODES.BUSINESS;
  return state.status === 'passed' ? EXIT_CODES.OK : EXIT_CODES.BUSINESS;
}

export const command: WbCommand = {
  name: 'verify',
  summary: 'Run verification (ios/android/run), query status/evidence/devices via Core RPC',
  flags,
  examples: [
    'wb verify run --platform ios --repo . --argv-json \'["pnpm","test"]\' --json',
    'wb verify ios --mobile-spec-file ./mobile-spec.json',
    'wb verify status vr_123',
    'wb verify evidence --tree-hash abcdef --json',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0];
    if (!sub || sub === 'help') return usageFail(ctx, 'verify requires a subcommand: ios | android | run | status | evidence | devices');

    if (sub === 'ios') return runVerifyExecution(args, ctx, 'ios');
    if (sub === 'android') return runVerifyExecution(args, ctx, 'android');
    if (sub === 'run') return runVerifyExecution(args, ctx, undefined);

    if (sub === 'status') {
      const runId = args.positionals[1] ?? str(args, 'run-id');
      if (!runId) return usageFail(ctx, 'wb verify status requires <runId>');
      const state = (await ctx.client.request('verify.status', { runId })) as Record<string, unknown>;
      printVerifyState(ctx, state);
      return EXIT_CODES.OK;
    }

    if (sub === 'evidence') {
      const params: Record<string, unknown> = {};
      const treeHash = str(args, 'tree-hash');
      if (treeHash) params.treeHash = treeHash;
      const taskId = str(args, 'task-id');
      if (taskId) params.taskId = taskId;
      const gate = str(args, 'gate');
      if (gate) params.gateId = parseListFlag(gate)[0] ?? gate;
      const wu = str(args, 'work-unit-id');
      if (wu) params.workUnitId = wu;
      const limitRaw = str(args, 'limit');
      if (limitRaw) params.limit = Math.max(1, Math.min(1000, Number(limitRaw) || 100));
      const res = (await ctx.client.request('evidence.list', params)) as { evidence?: Array<Record<string, unknown>> };
      if (ctx.json) ctx.writeJson(JSON.parse(JSON.stringify(res)));
      else {
        const items = res.evidence ?? [];
        ctx.writeHuman(`evidence items: ${items.length}`);
        for (const ev of items) {
          ctx.writeHuman(`  ${String(ev.id)} verdict=${String(ev.verdict)} kind=${String(ev.kind)} treeHash=${String(ev.treeHash)}`);
        }
      }
      return EXIT_CODES.OK;
    }

    if (sub === 'devices') {
      const params: Record<string, unknown> = {};
      const p = str(args, 'platform');
      if (p === 'ios' || p === 'android') params.platform = p;
      const res = (await ctx.client.request('device.list', params)) as { devices?: Array<Record<string, unknown>> };
      if (ctx.json) ctx.writeJson(JSON.parse(JSON.stringify(res)));
      else {
        const items = res.devices ?? [];
        ctx.writeHuman(`devices: ${items.length}`);
        for (const d of items) ctx.writeHuman(`  ${String(d.id)} ${String(d.platform)}/${String(d.kind)} ${String(d.name)}`);
      }
      return EXIT_CODES.OK;
    }

    return usageFail(ctx, `unknown verify subcommand '${sub}'`);
  },
};
