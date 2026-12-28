import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { OmpRpcDriver } from '@wb/runtime-omp/driver';
import { OmpRpcError } from '@wb/runtime-omp/errors';
import {
  assertSessionLeaseFree,
  buildLaunchArgs,
  querySessionLease,
  resolveOmpBinaryPath,
  resolveTernManagedOmpPath,
  sanitizeOmpLaunchEnv,
} from '@wb/runtime-omp/launch';
import { buildOverlayObject, serializeYaml, writeOverlayYamlFile } from '@wb/runtime-omp/overlay';

const tmpDirs: string[] = [];
function makeTmp(prefix = 'wb-omp-launch-test-'): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tmpDirs.push(d);
  return d;
}

afterEach(() => {
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try { fs.rmSync(d, { recursive: true, force: true }); } catch {}
  }
});

const REAL_TERN_OMP = '/Users/tbd/Library/Application Support/Tern/omp/bin/omp';

function writeFakeOmpBinary(dir: string): { binPath: string; logPath: string } {
  const binPath = path.join(dir, 'fake-omp');
  const logPath = path.join(dir, 'spawn-log.jsonl');
  const script = `#!/usr/bin/env node
const fs = require('node:fs');
const readline = require('node:readline');
const logPath = ${JSON.stringify(logPath)};
const argv = process.argv.slice(2);
fs.appendFileSync(logPath, JSON.stringify({ argv, pid: process.pid }) + '\\n');

if (argv.includes('--version')) {
  process.stdout.write('omp/19.8.15\\n');
  process.exit(0);
}
if (argv[0] === 'session' && argv[1] === 'lease') {
  const ids = argv.slice(argv.indexOf('--') + 1);
  const heldEnv = process.env.FAKE_HELD_SESSION || '';
  const held = heldEnv ? ids.filter((id) => id === heldEnv) : [];
  process.stdout.write(JSON.stringify({ held, unknown: [] }) + '\\n');
  process.exit(0);
}
const getIdx = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
const sessionId = getIdx('--session-id') || 'sess-fake-0001';
const rl = readline.createInterface({ input: process.stdin });
const send = (o) => process.stdout.write(JSON.stringify(o) + '\\n');
send({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864, supportsBashExcludeFromContext: true });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const f = JSON.parse(line);
  if (f.type === 'negotiate_protocol') {
    send({ type: 'response', id: f.id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
    return;
  }
  if (f.type === 'get_state') {
    send({ type: 'response', id: f.id, command: 'get_state', success: true, data: {
      sessionId, sessionFile: getIdx('--session-dir') ? getIdx('--session-dir') + '/' + sessionId + '.jsonl' : undefined,
      model: { id: 'demo', provider: 'demo' }, thinkingLevel: 'medium',
      isStreaming: false, isSettled: true, hasPendingAsyncWork: false, isCompacting: false, queuedMessageCount: 0,
    }});
    return;
  }
  if (f.type === 'prompt') {
    send({ type: 'response', id: f.id, command: 'prompt', success: true });
    send({ type: 'agent_start' });
    send({ type: 'message_end', message: { role: 'assistant', content: [{ type: 'text', text: 'fake reply' }], stopReason: 'stop' }, messageId: 'm1' });
    send({ type: 'agent_end', messages: [], isTerminal: true, yielded: true });
    send({ type: 'prompt_result', id: f.id, agentInvoked: true, status: 'completed', sessionSettled: true });
    send({ type: 'session_settled' });
    return;
  }
  send({ type: 'response', id: f.id, command: f.type, success: true, data: {} });
});
process.stdin.on('end', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
`;
  fs.writeFileSync(binPath, script, { mode: 0o755 });
  fs.chmodSync(binPath, 0o755);
  return { binPath, logPath };
}

describe('OmpRpcDriver launch binary/args/overlay/env/lease helpers', () => {
  it('resolves binary with explicit override > Tern managed path > PATH priority', () => {
    const dir = makeTmp();
    const fakeA = path.join(dir, 'a', 'omp');
    const fakeB = path.join(dir, 'b', 'omp');
    const ternDir = path.join(dir, 'tern-home');
    const ternManaged = resolveTernManagedOmpPath(ternDir);
    fs.mkdirSync(path.dirname(fakeA), { recursive: true });
    fs.mkdirSync(path.dirname(fakeB), { recursive: true });
    fs.mkdirSync(path.dirname(ternManaged), { recursive: true });
    for (const p of [fakeA, fakeB, ternManaged]) fs.writeFileSync(p, '#!/bin/sh\nexit 0\n', { mode: 0o755 });

    expect(resolveOmpBinaryPath({ explicitPath: fakeA, ternManagedPath: ternManaged, pathEnv: path.dirname(fakeB) })).toBe(fakeA);
    expect(resolveOmpBinaryPath({ ternManagedPath: ternManaged, pathEnv: path.dirname(fakeB) })).toBe(ternManaged);
    expect(resolveOmpBinaryPath({ ternManagedPath: path.join(dir, 'missing-omp'), pathEnv: path.dirname(fakeB) })).toBe(fakeB);
    expect(resolveOmpBinaryPath({ explicitPath: 'omp', pathEnv: path.dirname(fakeB) })).toBe(fakeB);
    expect(() => resolveOmpBinaryPath({ explicitPath: path.join(dir, 'nope') })).toThrowError(OmpRpcError);
  });

  it('buildLaunchArgs enforces session/resume XOR, never passes --tools, validates UUID', () => {
    const base = { cwd: '/tmp/repo', overlayPath: '/tmp/state/overlay.yml' };
    const fresh = buildLaunchArgs({ ...base, sessionId: '018E0000-0000-7000-8000-000000000001' });
    expect(fresh).toContain('--mode');
    expect(fresh).toContain('--cwd');
    expect(fresh).toContain('--config');
    expect(fresh[fresh.indexOf('--session-id') + 1]).toBe('018e0000-0000-7000-8000-000000000001');

    const resumeFile = buildLaunchArgs({ ...base, resumeSessionFile: '/tmp/sessions/abc.jsonl' });
    expect(resumeFile[resumeFile.indexOf('--resume') + 1]).toBe('/tmp/sessions/abc.jsonl');
    expect(resumeFile).not.toContain('--session-id');
    expect(resumeFile).not.toContain('--no-session');

    const resumeId = buildLaunchArgs({ ...base, resumeSessionId: '018e0000-0000-7000-8000-000000000001' });
    expect(resumeId).toContain('--session-id');
    expect(resumeId).not.toContain('--resume');
    expect(resumeId).not.toContain('--no-session');

    expect(() => buildLaunchArgs({ ...base, resumeSessionId: 'a', resumeSessionFile: 'b' })).toThrowError(OmpRpcError);
    expect(() => buildLaunchArgs({ ...base, ephemeral: true, resumeSessionId: '018e0000-0000-7000-8000-000000000001' })).toThrowError(OmpRpcError);
    expect(() => buildLaunchArgs({ ...base, extraArgs: ['--tools', 'read'] })).toThrowError(OmpRpcError);
    expect(fresh).not.toContain('--tools');
    expect(fresh).not.toContain('--no-tools');
  });

  it('buildOverlayObject writes finite task budgets and goal.continuationModes only when allowNativeGoal', () => {
    const def = buildOverlayObject();
    const task = def.task as Record<string, number>;
    expect(task.maxConcurrency).toBeGreaterThan(0);
    expect(task.maxRuntimeMs).toBeGreaterThan(0);
    expect(task.softRequestBudget).toBeGreaterThan(0);
    expect(def.goal).toBeUndefined();

    const withGoal = buildOverlayObject({ allowNativeGoal: true, approvalMode: 'always-ask' });
    expect(withGoal.goal).toEqual({ continuationModes: ['rpc'] });
    expect((withGoal.tools as Record<string, string>).approvalMode).toBe('always-ask');
    const yaml = serializeYaml(withGoal);
    expect(yaml).toContain('continuationModes:');
    expect(yaml).toContain('"rpc"');
    expect(yaml).toContain('approvalMode: "always-ask"');

    const dir = makeTmp();
    const file = writeOverlayYamlFile(path.join(dir, 'state'), withGoal, 'bind/unsafe');
    expect(file.startsWith(path.join(dir, 'state'))).toBe(true);
    expect(fs.statSync(file).mode & 0o777).toBe(0o600);
    expect(fs.statSync(path.dirname(file)).mode & 0o777).toBe(0o700);
    expect(fs.readFileSync(file, 'utf8')).toBe(yaml);
  });

  it('sanitizeOmpLaunchEnv strips ambient PI_*/OMP_* overrides but preserves model API keys', () => {
    const env = sanitizeOmpLaunchEnv(
      { PATH: '/bin', HOME: '/h', PI_APPROVAL_MODE: 'yolo', PI_MODEL: 'evil', OMP_AGENT_DIR: '/evil', OPENAI_API_KEY: 'keep-key', ANTHROPIC_API_KEY: 'keep-ant' },
      { CUSTOM_FLAG: '1' },
    );
    expect(env.PI_APPROVAL_MODE).toBeUndefined();
    expect(env.PI_MODEL).toBeUndefined();
    expect(env.OMP_AGENT_DIR).toBeUndefined();
    expect(env.OPENAI_API_KEY).toBe('keep-key');
    expect(env.ANTHROPIC_API_KEY).toBe('keep-ant');
    expect(env.CUSTOM_FLAG).toBe('1');
    expect(env.GIT_TERMINAL_PROMPT).toBe('0');
  });

  it('querySessionLease / assertSessionLeaseFree parses held list and throws SESSION_LEASED when held', async () => {
    const execFake: import('@wb/runtime-omp/launch').ExecFileLike = (_file, _args, _opts, cb) => {
      cb(null, JSON.stringify({ held: ['sess-busy'], unknown: ['sess-unknown'] }), '');
      return undefined;
    };
    const lease = await querySessionLease({ ompPath: '/fake/omp', sessionId: 'sess-busy', execFileImpl: execFake });
    expect(lease.held).toEqual(['sess-busy']);
    await expect(assertSessionLeaseFree({ ompPath: '/fake/omp', sessionId: 'sess-busy', execFileImpl: execFake })).rejects.toMatchObject({
      domainCode: 'SESSION_LEASED',
      reasonCode: 'session_lease_held',
    });

    const execFree: import('@wb/runtime-omp/launch').ExecFileLike = (_f, _a, _o, cb) => {
      cb(null, JSON.stringify({ held: [], unknown: [] }), '');
      return undefined;
    };
    await expect(assertSessionLeaseFree({ ompPath: '/fake/omp', sessionId: 'sess-free', execFileImpl: execFree })).resolves.toBeUndefined();
  });
});

describe('OmpRpcDriver.probe and open/close against fake executable and lease guard', () => {
  it('probe returns healthy version without calling model, open writes overlay outside repo and closes cleanly', async () => {
    const dir = makeTmp();
    const repoCwd = path.join(dir, 'repo');
    fs.mkdirSync(repoCwd, { recursive: true });
    const stateDir = path.join(dir, 'state');
    const { binPath, logPath } = writeFakeOmpBinary(dir);

    const driver = new OmpRpcDriver({
      binaryPath: binPath,
      stateDir,
      ephemeralSession: true,
      skipLeaseCheck: false,
      interruptTimeoutMs: 2000,
      closeGraceMs: 2000,
      env: { FAKE_HELD_SESSION: '' },
    });

    const health = await driver.probe({ id: 'inst1', driverKind: 'omp-rpc' });
    expect(health.ok).toBe(true);
    expect(health.status).toBe('healthy');
    expect(health.version).toBe('19.8.15');
    expect(health.capabilities?.hostTools).toBe(true);
    expect(health.capabilities?.hostUriSchemes).toBe(true);

    const handle = await driver.open({ cwd: repoCwd, model: 'demo/demo', systemPromptAppend: 'WB managed rules' }, { principalId: 'p1' });
    expect(handle.bindingId).toBeTruthy();
    expect(handle.nativeRef.sessionId).toBeTruthy();
    expect(handle.capabilities.hostTools).toBe(true);

    // Subscribe receives runtime_ready from history replay
    const seenTypes: string[] = [];
    const subDone = (async () => {
      for await (const ev of handle.subscribe()) {
        seenTypes.push(ev.type);
        if (ev.type === 'runtime_exited') break;
      }
    })();

    const overlays = fs.readdirSync(stateDir).filter((f) => f.startsWith('omp-overlay-'));
    expect(overlays.length).toBe(1);
    expect(fs.readdirSync(repoCwd)).not.toContain(overlays[0]);

    await handle.close({ park: false });
    await subDone;
    expect(seenTypes).toContain('runtime_ready');
    expect(seenTypes).toContain('runtime_exited');

    const logLines = fs.readFileSync(logPath, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as { argv: string[] });
    const modeRpcCalls = logLines.filter((l) => l.argv.includes('--mode') && l.argv.includes('rpc'));
    expect(modeRpcCalls.length).toBe(1);
    const argv = modeRpcCalls[0]!.argv;
    expect(argv).not.toContain('--tools');
    expect(argv).not.toContain('--no-tools');
    expect(argv[argv.indexOf('--append-system-prompt') + 1]).toBe('WB managed rules');
    expect(argv).not.toContain('--session-dir'); // ephemeralSession true
  });

  it('rejects open when session lease is held by another omp BEFORE spawning --mode rpc process', async () => {
    const dir = makeTmp();
    const repoCwd = path.join(dir, 'repo');
    fs.mkdirSync(repoCwd, { recursive: true });
    const stateDir = path.join(dir, 'state');
    const { binPath, logPath } = writeFakeOmpBinary(dir);
    const heldUuid = '018e0000-0000-7000-8000-00000000abcd';

    const driver = new OmpRpcDriver({
      binaryPath: binPath,
      stateDir,
      ephemeralSession: true,
      env: { FAKE_HELD_SESSION: heldUuid },
    });

    await expect(driver.open({ cwd: repoCwd, resumeSessionId: heldUuid }, { principalId: 'p1' })).rejects.toMatchObject({
      domainCode: 'SESSION_LEASED',
    });

    const logLines = fs.existsSync(logPath) ? fs.readFileSync(logPath, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as { argv: string[] }) : [];
    const leaseChecks = logLines.filter((l) => l.argv[0] === 'session' && l.argv[1] === 'lease');
    const rpcSpawns = logLines.filter((l) => l.argv.includes('--mode'));
    expect(leaseChecks.length).toBe(1);
    expect(rpcSpawns.length).toBe(0);
  });
});

describe('Real omp 19.8.15 binary via OmpRpcDriver ($0 local mock LLM)', () => {
  it('runs driver.open + send -> settled + close end-to-end without touching ~/.omp/agent/config.yml or mcp.json', async () => {
    if (!fs.existsSync(REAL_TERN_OMP)) return; // skip gracefully if Tern omp absent on host
    const tmp = makeTmp('wb-omp-real-driver-');
    const home = path.join(tmp, 'home');
    const agentDir = path.join(home, '.omp', 'agent');
    const repoCwd = path.join(tmp, 'repo');
    const stateDir = path.join(tmp, 'wb-state');
    fs.mkdirSync(agentDir, { recursive: true });
    fs.mkdirSync(repoCwd, { recursive: true });
    execFileSync('git', ['init', '-q'], { cwd: repoCwd });

    const configYmlPath = path.join(agentDir, 'config.yml');
    const mcpJsonPath = path.join(agentDir, 'mcp.json');
    fs.writeFileSync(configYmlPath, 'userCustomSetting: keep-me-exact\n');
    fs.writeFileSync(mcpJsonPath, JSON.stringify({ mcpServers: { userServer: { command: '/usr/bin/true' } } }));
    const cfgBefore = fs.readFileSync(configYmlPath, 'utf8');
    const mcpBefore = fs.readFileSync(mcpJsonPath, 'utf8');
    const mtimeBefore = fs.statSync(configYmlPath).mtimeMs;

    let llmCalls = 0;
    const server = http.createServer(async (req, res) => {
      if (req.method === 'GET' && req.url?.endsWith('/models')) {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ object: 'list', data: [{ id: 'demo', object: 'model', owned_by: 'demo' }] }));
        return;
      }
      if (req.method === 'POST' && req.url?.endsWith('/chat/completions')) {
        let _body = '';
        for await (const d of req) _body += d;
        llmCalls++;
        const text = `Real driver reply #${llmCalls}`;
        res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
        const id = 'chatcmpl-realdrv-1';
        const c = (delta: Record<string, unknown>, finish: string | null = null) =>
          `data: ${JSON.stringify({ id, object: 'chat.completion.chunk', created: 1790000000, model: 'demo', choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`;
        res.write(c({ role: 'assistant', content: '' }));
        res.write(c({ content: text }));
        res.write(c({}, 'stop'));
        res.write(`data: ${JSON.stringify({ id, object: 'chat.completion.chunk', created: 1790000000, model: 'demo', choices: [{ index: 0, delta: {}, finish_reason: null }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })}\n\n`);
        res.write('data: [DONE]\n\n');
        res.end();
        return;
      }
      res.writeHead(404);
      res.end();
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = (server.address() as { port: number }).port;

    fs.writeFileSync(path.join(agentDir, 'models.yml'), [
      'providers:',
      '  demo:',
      `    baseUrl: http://127.0.0.1:${port}/v1`,
      '    api: openai-completions',
      '    auth: none',
      '    models:',
      '      - id: demo',
      '        name: Demo Model',
      '        reasoning: false',
      '        input: [text]',
      '        contextWindow: 200000',
      '        maxTokens: 16384',
      '        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }',
      '',
    ].join('\n'), { mode: 0o600 });

    // Driver spawns omp with env from process.env + opts.env; point HOME at isolated temp home and
    // explicitly pass --no-extensions? Driver uses default launch args with --config overlay only, and
    // models.yml in isolated HOME provides demo/demo. Avoid user extension discovery via HOME temp dir (agentDir under HOME).
    const driver = new OmpRpcDriver({
      binaryPath: REAL_TERN_OMP,
      stateDir,
      sessionDir: path.join(stateDir, 'sessions'),
      defaultModel: 'demo/demo',
      env: {
        HOME: home,
        TMPDIR: tmp,
        PI_CODING_AGENT_DIR: agentDir,
        OMP_AGENT_DIR: agentDir,
      },
      getStateConfirmOnSettled: true,
      closeGraceMs: 3000,
    });

    const handle = await driver.open({ cwd: repoCwd, model: 'demo/demo' }, { principalId: 'test-user' });
    try {
      const events: Array<{ type: string }> = [];
      const done = (async () => {
        for await (const ev of handle.subscribe()) {
          events.push(ev);
          if (ev.type === 'session_settled' && ev.reason !== undefined) {
            // first session_settled after our prompt completes logical turn
            break;
          }
        }
      })();

      const ack = await handle.send({ text: 'Say hello to workbench' }, new AbortController().signal);
      expect(ack.nativePromptId).toBeTruthy();
      await done;
      const types = events.map((e) => e.type);
      expect(types).toContain('runtime_ready');
      expect(types).toContain('turn_started');
      expect(types).toContain('message_completed');
      expect(types).toContain('turn_completed');
      expect(types[types.length - 1]).toBe('session_settled');
      expect(llmCalls).toBe(1);
    } finally {
      await handle.close({ park: false });
      server.closeAllConnections?.();
      await new Promise<void>((r) => server.close(() => r()));
    }

    expect(fs.readFileSync(configYmlPath, 'utf8')).toBe(cfgBefore);
    expect(fs.readFileSync(mcpJsonPath, 'utf8')).toBe(mcpBefore);
    expect(fs.statSync(configYmlPath).mtimeMs).toBe(mtimeBefore);
    // Session files written under workbench sessionDir, never ~/.omp/agent/sessions
    expect(fs.existsSync(path.join(agentDir, 'sessions'))).toBe(false);
    expect(fs.readdirSync(path.join(stateDir, 'sessions')).length).toBeGreaterThanOrEqual(1);
    // Repo cwd contains only .git (no overlay or session files written into repo)
    expect(fs.readdirSync(repoCwd).sort()).toEqual(['.git']);
  }, 40_000);
});
