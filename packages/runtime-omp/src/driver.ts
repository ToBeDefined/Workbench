import os from 'node:os';
import path from 'node:path';
import fs from 'node:fs';
import { randomUUID } from 'node:crypto';
import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  DriverHealth,
  DriverInstanceConfig,
  OpenSessionSpec,
} from '@wb/contracts/agent';
import { normalizeCapabilities, type AgentCapabilities } from '@wb/contracts/capabilities';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { mergeConservativeCapabilities } from '@wb/runtime-core/capabilities';
import { OmpRpcClient } from './client.js';
import { OmpRpcError } from './errors.js';
import { OmpSessionHandle } from './session.js';
import {
  assertSessionLeaseFree,
  buildLaunchArgs,
  querySessionLease,
  readOmpVersion,
  resolveOmpBinaryPath,
  sanitizeOmpLaunchEnv,
  spawnOmpProcess,
  type ExecFileLike,
  type SpawnProcessImpl,
} from './launch.js';
import { buildOverlayObject, writeOverlayYamlFile, type OmpApprovalMode } from './overlay.js';
import { createDefaultHostBridge, type HostToolBridge } from './host-port.js';
import { createWireLogger, type WireLogger } from './wire-log.js';

export const OMP_RPC_CAPABILITIES: AgentCapabilities = normalizeCapabilities({
  modelSelection: true,
  thinkingSelection: true,
  modes: false,
  activeSteering: 'native',
  steeringAcceptsImages: true,
  queuedFollowUp: true,
  interrupt: 'immediate',
  queuedMessagesNative: true,
  nativeFork: 'whole',
  nativeConversationRewind: false,
  fileOnlyCheckpointRevertSafeAlone: false,
  persistence: 'session_file',
  loadWithReplay: true,
  resumeWithoutReplay: true,
  hostFsTerminal: false,
  mcpTransports: [],
  hostTools: true,
  hostUriSchemes: true,
  subagentObservation: 'summary_only',
  activeChildCancel: false,
  goalNativeContinuation: false,
  costReporting: 'own_only',
  usageTokensReporting: true,
  imagePrompt: true,
  embeddedContextPrompt: false,
  systemPromptAppend: true,
});

export interface OmpRpcDriverOptions {
  binaryPath?: string;
  ternManagedPath?: string;
  stateDir?: string;
  sessionDir?: string;
  ephemeralSession?: boolean;
  sessionId?: string;
  bridge?: HostToolBridge;
  policyEngine?: { evaluate(req: PolicyRequest): PolicyDecision };
  leaseChecker?: (input: { sessionId: string; cwd: string; ompPath: string }) => Promise<void>;
  skipLeaseCheck?: boolean;
  strictLeaseCheck?: boolean;
  spawnImpl?: SpawnProcessImpl;
  execFileImpl?: ExecFileLike;
  env?: Record<string, string>;
  defaultModel?: string;
  defaultThinkingLevel?: string;
  systemPromptAppend?: string;
  approvalMode?: OmpApprovalMode;
  allowNativeGoal?: boolean;
  overlayExtra?: Record<string, unknown>;
  overlayBudget?: { maxConcurrency?: number; maxRuntimeMs?: number; softRequestBudget?: number };
  maxCostUsd?: number;
  maxTime?: string;
  extraArgs?: string[];
  handshakeTimeoutMs?: number;
  interruptTimeoutMs?: number;
  closeGraceMs?: number;
  getStateConfirmOnSettled?: boolean;
  getStateConfirmTimeoutMs?: number;
  wireLogDir?: string;
  now?: () => number;
  nextEventId?: () => string;
}

function nowMs(opts: OmpRpcDriverOptions): number {
  return opts.now ? opts.now() : Date.now();
}

export class OmpRpcDriver implements AgentDriver {
  readonly kind = 'omp-rpc' as const;
  readonly capabilities: AgentCapabilities;
  private readonly opts: OmpRpcDriverOptions;

  constructor(options: OmpRpcDriverOptions = {}) {
    this.opts = options;
    this.capabilities = mergeConservativeCapabilities({
      ...OMP_RPC_CAPABILITIES,
      goalNativeContinuation: options.allowNativeGoal === true,
      subagentObservation: 'summary_only',
    });
  }

  private resolveBinaryForInstance(instance?: DriverInstanceConfig): string {
    const instProg = instance?.program || instance?.command?.program;
    return resolveOmpBinaryPath({
      ...(this.opts.binaryPath ? { explicitPath: this.opts.binaryPath } : (instProg ? { explicitPath: instProg } : {})),
      ...(this.opts.ternManagedPath ? { ternManagedPath: this.opts.ternManagedPath } : {}),
    });
  }

  async probe(instance: DriverInstanceConfig): Promise<DriverHealth> {
    const checkedAt = nowMs(this.opts);
    try {
      const ompPath = this.resolveBinaryForInstance(instance);
      const ver = await readOmpVersion({
        ompPath,
        ...(instance.cwd ? { cwd: instance.cwd } : {}),
        ...(this.opts.execFileImpl ? { execFileImpl: this.opts.execFileImpl } : {}),
      });
      return {
        ok: true,
        status: 'healthy',
        version: ver.version,
        message: `omp RPC available (${ver.rawVersion})`,
        capabilities: this.capabilities,
        details: { binaryPath: ompPath, rawVersion: ver.rawVersion },
        checkedAt,
      };
    } catch (err) {
      return {
        ok: false,
        status: 'unavailable',
        message: err instanceof Error ? err.message : String(err),
        capabilities: this.capabilities,
        checkedAt,
      };
    }
  }

  private resolveStateDir(): string {
    if (this.opts.stateDir) return path.resolve(this.opts.stateDir);
    const wbHome = process.env.WORKBENCH_HOME;
    if (wbHome) return path.join(path.resolve(wbHome), 'omp');
    return path.join(os.homedir(), '.workbench', 'omp');
  }

  private buildSessionOverlayExtra(spec: OpenSessionSpec): Record<string, unknown> | undefined {
    const extra: Record<string, unknown> = this.opts.overlayExtra ? { ...this.opts.overlayExtra } : {};
    const taskOverrides: Record<string, number> = {};
    for (const [k, v] of Object.entries(spec.configOptions ?? {})) {
      if (!k.startsWith('task.') || typeof v !== 'number' || !Number.isFinite(v) || v <= 0) continue;
      const sub = k.slice('task.'.length);
      if (sub === 'maxConcurrency' || sub === 'maxRuntimeMs' || sub === 'softRequestBudget') taskOverrides[sub] = v;
    }
    if (Object.keys(taskOverrides).length > 0) extra.task = taskOverrides;
    return Object.keys(extra).length ? extra : undefined;
  }

  async open(spec: OpenSessionSpec, ctx: DriverContext): Promise<AgentSessionHandle> {
    if (ctx.signal?.aborted) {
      throw new OmpRpcError({ domainCode: 'CANCELLED', reasonCode: 'open_aborted_before_spawn', retryable: false, message: 'open aborted before spawning omp' });
    }
    if (!spec.cwd || !path.isAbsolute(spec.cwd)) {
      throw new OmpRpcError({ domainCode: 'INVALID_INPUT', reasonCode: 'open_cwd_invalid', retryable: false, message: `open requires an absolute cwd, got ${spec.cwd}` });
    }

    const ompPath = this.resolveOmpBinaryPathForOpen();
    const stateDir = this.resolveStateDir();
    const sessionDir = this.opts.sessionDir ? path.resolve(this.opts.sessionDir) : path.join(stateDir, 'sessions');
    fs.mkdirSync(stateDir, { recursive: true, mode: 0o700 });
    try { fs.chmodSync(stateDir, 0o700); } catch {}
    if (!this.opts.ephemeralSession) {
      fs.mkdirSync(sessionDir, { recursive: true, mode: 0o700 });
    }

    const env = sanitizeOmpLaunchEnv(process.env, this.opts.env ?? {});

    // Session lease pre-check (resumeSessionId): never take over a session owned by another live omp.
    if (spec.resumeSessionId && !this.opts.skipLeaseCheck) {
      if (this.opts.leaseChecker) {
        await this.opts.leaseChecker({ sessionId: spec.resumeSessionId, cwd: spec.cwd, ompPath });
      } else {
        try {
          await assertSessionLeaseFree({
            ompPath,
            sessionId: spec.resumeSessionId,
            cwd: spec.cwd,
            env,
            ...(this.opts.execFileImpl ? { execFileImpl: this.opts.execFileImpl } : {}),
          });
        } catch (err) {
          if (err instanceof OmpRpcError && err.domainCode === 'SESSION_LEASED') throw err;
          if (this.opts.strictLeaseCheck) throw err;
          ctx.logger?.warn('omp session lease pre-check could not be completed; proceeding (DB writer lease still enforced)', {
            sessionId: spec.resumeSessionId,
          });
        }
      }
    }

    const sessionExtra = this.buildSessionOverlayExtra(spec);
    const overlayObj = buildOverlayObject({
      ...(this.opts.overlayBudget),
      ...(this.opts.approvalMode ? { approvalMode: this.opts.approvalMode } : {}),
      allowNativeGoal: this.opts.allowNativeGoal === true,
      ...(sessionExtra ? { extra: sessionExtra } : {}),
    });
    const bindingId = spec.bindingId || `bind_${randomUUID().slice(0, 12)}`;
    const overlayPath = writeOverlayYamlFile(stateDir, overlayObj, bindingId);

    const sessionIdFromMeta = typeof spec.metadata?.sessionId === 'string' ? spec.metadata.sessionId : this.opts.sessionId;
    const args = buildLaunchArgs({
      cwd: spec.cwd,
      overlayPath,
      ...(this.opts.ephemeralSession ? {} : { sessionDir }),
      ...(spec.model || this.opts.defaultModel ? { model: (spec.model || this.opts.defaultModel)! } : {}),
      ...(spec.thinkingLevel || this.opts.defaultThinkingLevel ? { thinkingLevel: (spec.thinkingLevel || this.opts.defaultThinkingLevel)! } : {}),
      ...(spec.systemPromptAppend || this.opts.systemPromptAppend ? { systemPromptAppend: (spec.systemPromptAppend || this.opts.systemPromptAppend)! } : {}),
      ...(spec.resumeSessionId ? { resumeSessionId: spec.resumeSessionId } : {}),
      ...(spec.resumeSessionFile ? { resumeSessionFile: spec.resumeSessionFile } : {}),
      ...(sessionIdFromMeta && !spec.resumeSessionId && !spec.resumeSessionFile ? { sessionId: sessionIdFromMeta } : {}),
      ...(this.opts.ephemeralSession ? { ephemeral: true } : {}),
      ...(spec.additionalDirectories ? { additionalDirectories: spec.additionalDirectories } : {}),
      ...(this.opts.maxCostUsd !== undefined ? { maxCostUsd: this.opts.maxCostUsd } : {}),
      ...(this.opts.maxTime ? { maxTime: this.opts.maxTime } : {}),
      ...(this.opts.extraArgs ? { extraArgs: this.opts.extraArgs } : {}),
    });

    const proc = spawnOmpProcess({
      program: ompPath,
      args,
      cwd: spec.cwd,
      env,
      ...(this.opts.spawnImpl ? { spawnImpl: this.opts.spawnImpl } : {}),
    });

    let wireLogger: WireLogger | undefined;
    let ownsWireLogger = false;
    if (this.opts.wireLogDir) {
      const wlDir = path.resolve(this.opts.wireLogDir);
      fs.mkdirSync(wlDir, { recursive: true, mode: 0o700 });
      wireLogger = createWireLogger({ filePath: path.join(wlDir, `${bindingId}-${randomUUID().slice(0, 8)}.ndjson`) });
      ownsWireLogger = true;
    }

    const bridge = this.opts.bridge ?? createDefaultHostBridge();
    let client: OmpRpcClient | null = null;
    let session: OmpSessionHandle | null = null;

    try {
      client = await OmpRpcClient.connect(
        {
          stdout: proc.stdout,
          stdin: proc.stdin,
          stderr: proc.stderr,
          exited: proc.exited.then((e) => ({
            code: e.code,
            ...(e.signal ? { signal: e.signal } : {}),
          })),
        },
        {
          ...(this.opts.handshakeTimeoutMs !== undefined ? { handshakeTimeoutMs: this.opts.handshakeTimeoutMs } : {}),
          ...(wireLogger ? { wireLogger } : {}),
        },
      );

      session = new OmpSessionHandle({
        bindingId,
        spec,
        ctx,
        client,
        proc,
        bridge,
        capabilities: this.capabilities,
        ...(this.opts.policyEngine ? { policyEngine: this.opts.policyEngine } : {}),
        ...(this.opts.getStateConfirmOnSettled !== undefined ? { getStateConfirmOnSettled: this.opts.getStateConfirmOnSettled } : {}),
        ...(this.opts.getStateConfirmTimeoutMs !== undefined ? { getStateConfirmTimeoutMs: this.opts.getStateConfirmTimeoutMs } : {}),
        ...(this.opts.interruptTimeoutMs !== undefined ? { interruptTimeoutMs: this.opts.interruptTimeoutMs } : {}),
        ...(this.opts.closeGraceMs !== undefined ? { closeGraceMs: this.opts.closeGraceMs } : {}),
        ...(this.opts.now ? { now: this.opts.now } : {}),
        ...(this.opts.nextEventId ? { nextEventId: this.opts.nextEventId } : {}),
        ...(wireLogger ? { wireLogger } : {}),
        ownsWireLogger,
      });

      await session.initialize();
      return session;
    } catch (err) {
      if (session) {
        try { await session.close({ park: false }); } catch {}
      }
      if (client) {
        try { await client.close({ endStdin: true }); } catch {}
      }
      try { await proc.terminate(800); } catch {}
      if (wireLogger && ownsWireLogger) {
        try { await wireLogger.close(); } catch {}
      }
      throw err;
    }
  }

  private resolveOmpBinaryPathForOpen(): string {
    return resolveOmpBinaryPath({
      ...(this.opts.binaryPath ? { explicitPath: this.opts.binaryPath } : {}),
      ...(this.opts.ternManagedPath ? { ternManagedPath: this.opts.ternManagedPath } : {}),
    });
  }
}

export { querySessionLease };
