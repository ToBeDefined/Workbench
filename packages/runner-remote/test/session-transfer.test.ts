import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import type { AgentDriver, AgentSessionHandle, PromptAck, PromptInput } from '@wb/contracts/agent';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
import { RunnerSessionHost } from '../src/session-host.js';
import { openRunnerLocalDatabase } from '../src/fence.js';
import { openRemoteAgentSession } from '../src/remote-session-handle.js';
import { createMemoryHostChannelPair } from '../src/host-protocol.js';
import { RunnerSessionTransfer, SessionMovedError } from '../src/session-transfer.js';

const PREFIX = 'wb-session-xfer-';
const dirs: string[] = [];

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), PREFIX));
  dirs.push(d);
  return d;
}

afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length > 0) {
    const d = dirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === tmpReal && path.basename(real).startsWith(PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

let packOmpSession: (opts: Record<string, unknown>) => Promise<Record<string, unknown>>;
let unpackOmpSession: (opts: Record<string, unknown>) => Promise<Record<string, unknown>>;

beforeAll(async () => {
  const repoRoot = process.cwd();
  execFileSync('pnpm', ['--filter', '@wb/context', 'run', 'build'], { cwd: repoRoot, stdio: 'pipe' });
  // Load built context ESM modules via runtime URL variables (no cross-package source/layer import literals).
  const packUrl = pathToFileURL(path.join(repoRoot, 'packages/context/dist/migrate/pack-session.js')).href;
  const mod = await import(packUrl) as {
    packOmpSession: typeof packOmpSession;
    unpackOmpSession: typeof unpackOmpSession;
  };
  packOmpSession = mod.packOmpSession;
  unpackOmpSession = mod.unpackOmpSession;
}, 120_000);

function writeSyntheticJsonl(filePath: string, cwd: string, count = 25, withTornTail = false): void {
  const lines: string[] = [];
  for (let i = 0; i < count; i += 1) {
    lines.push(JSON.stringify({
      type: i % 3 === 0 ? 'user' : i % 3 === 1 ? 'assistant' : 'tool',
      seq: i + 1,
      cwd,
      content: [{ type: 'text', text: i === 2 ? `Edit file under ${cwd}/src/index.ts` : `message ${i}` }],
    }));
  }
  let content = lines.join('\n') + '\n';
  if (withTornTail) content += '{"type":"assistant","content":[{"type":"te';
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, content, 'utf8');
}

interface FakeLocalHandle extends AgentSessionHandle {
  sendCount: number;
  steerCount: number;
  closeCount: number;
  interruptCount: number;
  timeline: string[];
}

function makeFakeDriver(handlers?: { onEvent?: (ev: Record<string, unknown>) => void; unified?: string[] }): AgentDriver & { handles: FakeLocalHandle[] } {
  const handles: FakeLocalHandle[] = [];
  return {
    kind: 'omp-rpc',
    handles,
    async probe() { return { ok: true, status: 'healthy', checkedAt: Date.now() }; },
    async open(spec): Promise<AgentSessionHandle> {
      const bindingId = spec.bindingId ?? 'local-b';
      let stopped = false;
      const h: FakeLocalHandle = {
        bindingId,
        nativeRef: { sessionId: `native-${bindingId}` },
        capabilities: CONSERVATIVE_CAPABILITIES,
        sendCount: 0,
        steerCount: 0,
        closeCount: 0,
        interruptCount: 0,
        timeline: [],
        async send(_input: PromptInput): Promise<PromptAck> {
          this.sendCount += 1;
          this.timeline.push('local_send');
          return { localPromptId: 'lp' };
        },
        async steer() {
          this.steerCount += 1;
          this.timeline.push('local_steer');
          return { kind: 'injected' };
        },
        async interrupt() {
          this.interruptCount += 1;
          this.timeline.push('interrupt');
          handlers?.unified?.push('interrupt');
          await new Promise((r) => setTimeout(r, 20));
          this.timeline.push('interrupt_settled');
          handlers?.unified?.push('interrupt_settled');
        },
        async configure() { return { updatedAt: Date.now() }; },
        async respondToRequest() { return undefined; },
        async close() {
          this.closeCount += 1;
          this.timeline.push('close');
          handlers?.unified?.push('close');
          stopped = true;
        },
        subscribe() {
          handlers?.onEvent?.({ type: 'opened', bindingId });
          return {
            [Symbol.asyncIterator]() {
              return {
                next: (): Promise<IteratorResult<RuntimeEvent>> => {
                  if (stopped) return Promise.resolve({ value: undefined as unknown as RuntimeEvent, done: true });
                  return new Promise<IteratorResult<RuntimeEvent>>((resolve) => {
                    const check = () => {
                      if (stopped) resolve({ value: undefined as unknown as RuntimeEvent, done: true });
                      else setTimeout(check, 30);
                    };
                    setTimeout(check, 30);
                  });
                },
              };
            },
          };
        },
      };
      handles.push(h);
      return h;
    },
  };
}

describe('omp session migration pack/unpack and RunnerSessionTransfer', () => {
  it('fails writable pack immediately when write lease is not released (no dual-write bundle produced)', async () => {
    const root = makeTmp();
    const srcFile = path.join(root, 'session.jsonl');
    writeSyntheticJsonl(srcFile, '/src/ws', 10, false);
    const outDir = path.join(root, 'bundle-out');

    await expect(packOmpSession({
      sessionFilePath: srcFile,
      sourceCwd: '/src/ws',
      assertWriteLeaseReleased: async () => false,
      outDir,
    })).rejects.toMatchObject({ code: 'SESSION_LEASE_NOT_RELEASED' });

    expect(fs.existsSync(path.join(outDir, 'session-manifest.json'))).toBe(false);
    const entries = fs.existsSync(outDir) ? fs.readdirSync(outDir) : [];
    expect(entries).toEqual([]);
  });

  it('truncates torn half-JSON tail to last complete newline and sets truncatedTail:true', async () => {
    const root = makeTmp();
    const srcFile = path.join(root, 'torn.jsonl');
    writeSyntheticJsonl(srcFile, '/src/ws', 30, true);

    const res = await packOmpSession({
      sessionFilePath: srcFile,
      sourceCwd: '/src/ws',
      assertWriteLeaseReleased: () => true,
      outDir: path.join(root, 'pack'),
    }) as { manifest: { truncatedTail: boolean; files: Array<{ sizeBytes: number }> }; sessionOutPath: string };

    expect(res.manifest.truncatedTail).toBe(true);
    const packedText = fs.readFileSync(res.sessionOutPath, 'utf8');
    expect(packedText.endsWith('\n')).toBe(true);
    const lines = packedText.trim().split('\n');
    expect(lines).toHaveLength(30);
    for (const line of lines) expect(() => JSON.parse(line)).not.toThrow();
  });

  it('maps only structured cwd fields and preserves message body text, with verified sha256 on unpack', async () => {
    const root = makeTmp();
    const srcFile = path.join(root, 'map.jsonl');
    const sourceCwd = '/Users/alice/work/proj';
    writeSyntheticJsonl(srcFile, sourceCwd, 20, false);

    const packed = await packOmpSession({
      sessionFilePath: srcFile,
      sourceCwd,
      assertWriteLeaseReleased: async () => true,
      outDir: path.join(root, 'pack-map'),
      pathMappings: [{ from: sourceCwd, to: '/srv/runner/work/proj' }],
    }) as { outDir: string; manifestPath: string; manifest: { migrationNonce: string } };

    const unpacked = await unpackOmpSession({
      manifestPath: packed.manifestPath,
      targetDir: path.join(root, 'unpacked-map'),
    }) as { sessionFilePath: string; verifiedFiles: Array<{ relPath: string; sha256: string }> };

    expect(unpacked.verifiedFiles).toHaveLength(1);
    const lines = fs.readFileSync(unpacked.sessionFilePath, 'utf8').trim().split('\n').map((l) => JSON.parse(l) as Record<string, unknown>);
    expect(lines).toHaveLength(20);
    expect(lines[0].cwd).toBe('/srv/runner/work/proj');
    const textBlocks = lines[2].content as Array<{ text: string }>;
    expect(textBlocks[0].text).toBe(`Edit file under ${sourceCwd}/src/index.ts`); // body string NOT rewritten
  });

  it('serial handoff: interrupt settle -> close -> lease release -> pack -> moved mark -> target open; old handle rejects with SESSION_MOVED', async () => {
    const root = makeTmp();
    const sourceCwd = '/src/workspace';
    const targetCwd = path.join(root, 'target-ws');
    fs.mkdirSync(targetCwd, { recursive: true });
    const sessionFile = path.join(root, 'source-sessions', 'sess-42.jsonl');
    writeSyntheticJsonl(sessionFile, sourceCwd, 18, false);

    const dbPath = path.join(root, 'runner-receipts.db');
    const db1 = openRunnerLocalDatabase(dbPath);

    const unifiedTimeline: string[] = [];
    const localTimeline = unifiedTimeline;
    const driver = makeFakeDriver({ unified: unifiedTimeline, onEvent: (ev) => { if (ev.type === 'opened') unifiedTimeline.push('driver_opened'); } });

    let leaseHeld = true;
    const leaseManager = {
      releaseWriteLease: async () => {
        localTimeline.push('lease_release_called');
        leaseHeld = false;
        return true;
      },
      isWriteLeaseReleased: async () => !leaseHeld,
    };

    const directLink = createMemoryHostChannelPair();
    const srcHost2 = new RunnerSessionHost({ driverResolver: () => driver, principalId: 'principal-src', generation: 1, channel: directLink.host });
    const transfer2 = new RunnerSessionTransfer({
      sessionHost: srcHost2,
      db: db1,
      packSession: packOmpSession as never,
      unpackSession: unpackOmpSession as never,
      leaseManager,
      sendBundle: async () => { localTimeline.push('send_bundle'); },
    });
    const remote2 = await openRemoteAgentSession(directLink.control, {
      bindingId: 'bind-mig-2',
      driverKind: 'omp-rpc',
      sessionSpec: { cwd: sourceCwd },
      generation: 1,
      principalId: 'principal-src',
    });

    const localHandleBefore = driver.handles.find((h) => h.bindingId === 'bind-mig-2')!;
    expect(localHandleBefore).toBeDefined();

    const packed = await transfer2.prepareHandoff({
      bindingId: 'bind-mig-2',
      targetRunnerId: 'runner-target-9',
      sessionFilePath: sessionFile,
      sourceCwd,
      outDir: path.join(root, 'handoff-bundle'),
      assertWriteLeaseReleased: async () => {
        localTimeline.push('lease_assert');
        return !leaseHeld;
      },
    });
    expect(packed.manifest.sourceLeaseReleased).toBe(true);
    expect(transfer2.isBindingMoved('bind-mig-2')).toBe(true);

    // Order assertions on ONE unified timeline: interrupt_settled < close < lease_assert < send_bundle.
    const idxInt = unifiedTimeline.indexOf('interrupt_settled');
    const idxClose = unifiedTimeline.indexOf('close');
    const idxLease = unifiedTimeline.indexOf('lease_assert');
    const idxSend = unifiedTimeline.indexOf('send_bundle');
    expect(idxInt).toBeGreaterThanOrEqual(0);
    expect(idxClose).toBeGreaterThan(idxInt);
    expect(idxLease).toBeGreaterThan(idxClose);
    expect(idxSend).toBeGreaterThan(idxLease);

    // Writes via old RemoteAgentSessionHandle get SESSION_MOVED and do NOT wake local session.
    await expect(remote2.send({ text: 'write after move' }, new AbortController().signal)).rejects.toMatchObject({ code: 'SESSION_MOVED' });
    await expect(remote2.steer({ text: 'steer after move' }, new AbortController().signal)).rejects.toMatchObject({ code: 'SESSION_MOVED' });
    expect(localHandleBefore.sendCount).toBe(0);
    expect(localHandleBefore.steerCount).toBe(0);

    // Persisted moved mark survives new RunnerSessionTransfer instance (reopen DB).
    db1.close();
    const db2 = openRunnerLocalDatabase(dbPath);
    const srcHost3 = new RunnerSessionHost({ driverResolver: () => driver, principalId: 'principal-src', generation: 1 });
    const transferAfterRestart = new RunnerSessionTransfer({ sessionHost: srcHost3, db: db2 });
    expect(transferAfterRestart.getMovedMark('bind-mig-2')?.movedTo.runnerId).toBe('runner-target-9');

    // Target side accepts handoff and opens new binding via SessionHost with injected unpack verification.
    const targetDriver = makeFakeDriver();
    const targetHost = new RunnerSessionHost({ driverResolver: () => targetDriver, principalId: 'principal-dst', generation: 7 });
    const targetTransfer = new RunnerSessionTransfer({
      sessionHost: targetHost,
      unpackSession: unpackOmpSession as never,
    });
    const accepted = await targetTransfer.acceptHandoff({
      manifestPath: packed.manifestPath,
      targetStateDir: path.join(root, 'target-sessions'),
      targetWorkspaceCwd: targetCwd,
      targetBindingId: 'bind-target-resumed',
      driverKind: 'omp-rpc',
    });
    expect(accepted.ok).toBe(true);
    expect(accepted.bindingId).toBe('bind-target-resumed');
    expect(targetHost.getBindingStats('bind-target-resumed')?.closed).toBe(false);

    // Repeating handoff on an already-moved binding rejects with SESSION_MOVED without re-packing.
    await expect(transferAfterRestart.prepareHandoff({
      bindingId: 'bind-mig-2', targetRunnerId: 'runner-target-10', sessionFilePath: sessionFile, sourceCwd, outDir: path.join(root, 'repeat-pack'),
    })).rejects.toBeInstanceOf(SessionMovedError);

    await srcHost2.drain();
    await srcHost3.drain();
    await targetHost.drain();
    db2.close();
  }, 60_000);
});
