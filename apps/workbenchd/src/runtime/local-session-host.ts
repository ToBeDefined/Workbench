import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import type { WorkbenchDb } from '@wb/storage/db';
import { inTransaction } from '@wb/storage/tx';
import { ensureThreadRowInTx } from '@wb/storage/projections';
import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  OpenSessionSpec,
  PermissionOrUserResponse,
} from '@wb/contracts/agent';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { createLocalOwnerCallerScope } from '@wb/contracts/policy';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import type { HostToolBridge } from '@wb/runtime-omp/host-port';
import { OmpRpcDriver } from '@wb/runtime-omp/driver';
import type { DaemonConfig } from '../config.js';
import { DomainErrorException } from '../router-loader.js';

export interface ManagedBinding {
  bindingId: string;
  threadId: string;
  taskId: string;
  runId: string;
  cwd: string;
  worktreeId?: string;
  driverKind: string;
  handle: AgentSessionHandle;
  pid?: number;
  pgid?: number;
  processStartToken?: string;
  nativeSessionId?: string;
  sessionFilePath?: string;
  lastNativeSeq: number;
  openedAt: number;
  closed: boolean;
}

export interface OpenManagedSessionInput {
  taskId: string;
  runId: string;
  threadId: string;
  cwd: string;
  worktreeId?: string;
  autonomyProfile?: string;
  model?: string;
  resumeSessionFile?: string;
  systemPromptAppend?: string;
}

export interface LocalSessionHostOptions {
  db: WorkbenchDb;
  cfg: DaemonConfig;
  driver?: AgentDriver;
  driverFactory?: (info: { taskId: string; runId: string; bindingId: string }) => AgentDriver;
  bridge?: HostToolBridge;
  onRuntimeEvent?: (binding: ManagedBinding, event: RuntimeEvent) => void;
  onSessionClosed?: (binding: ManagedBinding) => void;
  onDriverRequest?: (binding: { taskId: string; runId: string; bindingId: string }, req: import('@wb/contracts/agent').DriverHostRequest) => Promise<PermissionOrUserResponse>;
  onPolicyCheck?: (input: { cwd: string; autonomyProfile?: string; taskId?: string }, req: PolicyRequest) => PolicyDecision | Promise<PolicyDecision>;
  logger?: (level: 'info' | 'warn' | 'error', message: string) => void;
}

export function readProcessStartToken(pid: number): string | undefined {
  if (!Number.isInteger(pid) || pid <= 0) return undefined;
  try {
    const out = execFileSync('ps', ['-o', 'lstart=', '-p', String(pid)], {
      encoding: 'utf8',
      timeout: 2_000,
      env: { PATH: process.env.PATH || '/usr/bin:/bin', LANG: 'C' },
    }).trim();
    return out.length > 0 ? out : undefined;
  } catch {
    return undefined;
  }
}

export function isProcessAlive(pid: number | undefined): boolean {
  if (!pid || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return (err as NodeJS.ErrnoException).code === 'EPERM';
  }
}

/**
 * Holds omp session bindings inside Core process: CLI / UDS client disconnects NEVER close bindings.
 * Tracks writer lease key on session_bindings (active_writer_key non-null ONLY while lease held).
 */
export class LocalSessionHost {
  private readonly opts: LocalSessionHostOptions;
  private readonly db: WorkbenchDb;
  private readonly cfg: DaemonConfig;
  private readonly bindings = new Map<string, ManagedBinding>();
  private defaultDriver: AgentDriver | null = null;
  private closingAll = false;

  constructor(options: LocalSessionHostOptions) {
    this.opts = options;
    this.db = options.db;
    this.cfg = options.cfg;
    if (options.driver) this.defaultDriver = options.driver;
  }

  get activeCount(): number {
    let n = 0;
    for (const b of this.bindings.values()) if (!b.closed) n += 1;
    return n;
  }

  get managedBindingCount(): number {
    return this.bindings.size;
  }

  listActive(): ManagedBinding[] {
    return [...this.bindings.values()].filter((b) => !b.closed);
  }

  get(bindingId: string): ManagedBinding | undefined {
    const b = this.bindings.get(bindingId);
    return b && !b.closed ? b : undefined;
  }

  findLiveForTaskRun(taskId: string, runId: string): ManagedBinding | undefined {
    for (const b of this.bindings.values()) {
      if (!b.closed && b.taskId === taskId && b.runId === runId) return b;
    }
    return undefined;
  }

  private isHandleUsable(b: ManagedBinding): boolean {
    const st = (b.handle as unknown as { state?: string }).state;
    return st !== 'exited' && st !== 'closed' && st !== 'closing' && b.handle !== undefined;
  }

  findReusableForTask(taskId: string, cwd: string): ManagedBinding | undefined {
    const list = [...this.bindings.values()]
      .filter((b) => !b.closed && b.taskId === taskId && b.cwd === cwd && this.isHandleUsable(b))
      .sort((a, b) => b.openedAt - a.openedAt);
    return list[0];
  }

  findLatestLiveForTask(taskId: string): ManagedBinding | undefined {
    const list = [...this.bindings.values()].filter((b) => !b.closed && b.taskId === taskId).sort((a, b) => b.openedAt - a.openedAt);
    return list[0];
  }

  findByRun(runId: string): ManagedBinding[] {
    return [...this.bindings.values()].filter((b) => !b.closed && b.runId === runId);
  }

  private getDefaultDriver(): AgentDriver {
    if (this.opts.driverFactory) {
      throw new DomainErrorException('INTERNAL_ERROR', 'driverFactory requires per-open resolution', { reasonCode: 'internal_use_driver_factory' });
    }
    if (!this.defaultDriver) {
      this.defaultDriver = new OmpRpcDriver({
        ...(this.cfg.ompBinaryPath !== undefined ? { binaryPath: this.cfg.ompBinaryPath } : {}),
        stateDir: this.cfg.ompOverlayDir,
        sessionDir: this.cfg.ompSessionDir,
        ephemeralSession: this.cfg.ompEphemeral,
        ...(this.cfg.ompEnv !== undefined ? { env: this.cfg.ompEnv } : {}),
        ...(this.cfg.ompExtraArgs !== undefined ? { extraArgs: this.cfg.ompExtraArgs } : {}),
        ...(this.cfg.ompApprovalMode !== undefined ? { approvalMode: this.cfg.ompApprovalMode } : {}),
        ...(this.cfg.ompMaxCostUsd !== undefined ? { maxCostUsd: this.cfg.ompMaxCostUsd } : {}),
        ...(this.opts.bridge !== undefined ? { bridge: this.opts.bridge } : {}),
        closeGraceMs: this.cfg.closeGraceMs,
        interruptTimeoutMs: this.cfg.interruptTimeoutMs,
      });
    }
    return this.defaultDriver;
  }

  async openOrGet(input: OpenManagedSessionInput): Promise<ManagedBinding> {
    if (this.closingAll) {
      throw new DomainErrorException('CANCELLED', 'session host is closing', { reasonCode: 'session_host_closing' });
    }
    const exact = this.findLiveForTaskRun(input.taskId, input.runId);
    if (exact && this.isHandleUsable(exact)) return exact;
    const reusable = this.findReusableForTask(input.taskId, input.cwd);
    if (reusable) {
      reusable.runId = input.runId;
      return reusable;
    }

    const bindingId = `bind_${crypto.randomUUID().slice(0, 12)}`;
    const driver = this.opts.driverFactory ? this.opts.driverFactory({ taskId: input.taskId, runId: input.runId, bindingId }) : this.getDefaultDriver();

    const spec: OpenSessionSpec = {
      cwd: input.cwd,
      bindingId,
      taskId: input.taskId,
      threadId: input.threadId,
      ...(input.model ? { model: input.model } : {}),
      ...(input.systemPromptAppend ? { systemPromptAppend: input.systemPromptAppend } : {}),
      ...(input.resumeSessionFile ? { resumeSessionFile: input.resumeSessionFile } : {}),
    };

    const ctx: DriverContext = {
      principalId: 'workbenchd-core',
      callerScope: createLocalOwnerCallerScope(`workbenchd:${bindingId}`),
      worktreeRoot: input.cwd,
      logger: {
        debug: () => {},
        info: (m) => this.opts.logger?.('info', m),
        warn: (m) => this.opts.logger?.('warn', m),
        error: (m) => this.opts.logger?.('error', m),
      },
      ...(this.opts.onDriverRequest
        ? {
          onRequest: (req) => this.opts.onDriverRequest!({ taskId: input.taskId, runId: input.runId, bindingId }, req),
        }
        : {}),
      ...(this.opts.onPolicyCheck
        ? {
          onPolicyCheck: (req) => this.opts.onPolicyCheck!({ cwd: input.cwd, ...(input.autonomyProfile ? { autonomyProfile: input.autonomyProfile } : {}), taskId: input.taskId }, req),
        }
        : {}),
    };

    const handle = await driver.open(spec, ctx);
    if (this.closingAll) {
      try { await handle.close({ park: false }); } catch {}
      throw new DomainErrorException('CANCELLED', 'session host closed while opening session', { reasonCode: 'session_host_closing' });
    }
    const now = Date.now();
    const rawProc = (handle as unknown as { proc?: { pid?: number; pgid?: number } }).proc;
    const pid = rawProc?.pid;
    const pgid = rawProc?.pgid;
    const startToken = pid ? readProcessStartToken(pid) : undefined;

    const managed: ManagedBinding = {
      bindingId: handle.bindingId || bindingId,
      threadId: input.threadId,
      taskId: input.taskId,
      runId: input.runId,
      cwd: input.cwd,
      ...(input.worktreeId !== undefined ? { worktreeId: input.worktreeId } : {}),
      driverKind: driver.kind,
      handle,
      ...(pid !== undefined ? { pid } : {}),
      ...(pgid !== undefined ? { pgid } : {}),
      ...(startToken !== undefined ? { processStartToken: startToken } : {}),
      ...(handle.nativeRef.sessionId ? { nativeSessionId: handle.nativeRef.sessionId } : {}),
      ...(handle.nativeRef.sessionFile ? { sessionFilePath: handle.nativeRef.sessionFile } : {}),
      lastNativeSeq: 0,
      openedAt: now,
      closed: false,
    };

    inTransaction(this.db, () => {
      ensureThreadRowInTx(this.db, input.threadId, now);
      const taskExists = this.db.prepare('SELECT id FROM tasks WHERE id = ?').get(input.taskId) as { id: string } | undefined;
      if (taskExists) {
        this.db.prepare('UPDATE threads SET task_id = COALESCE(task_id, ?), updated_at = ? WHERE id = ?').run(input.taskId, now, input.threadId);
      }
      this.db.prepare(`INSERT INTO session_bindings
        (id, thread_id, task_id, driver_kind, driver_instance_id, runner_id, native_session_id, session_file_path, worktree_id, pid, pgid, status, active_writer_key, fencing_generation, capabilities_json, config_json, last_native_seq, last_delivered_event_seq, created_at, updated_at)
        VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,0,0,?,?)`)
        .run(
          managed.bindingId,
          input.threadId,
          input.taskId,
          managed.driverKind,
          'default',
          this.cfg.runnerId,
          managed.nativeSessionId ?? null,
          managed.sessionFilePath ?? null,
          input.worktreeId ?? null,
          managed.pid ?? null,
          managed.pgid ?? null,
          'active',
          `writer_${managed.bindingId}`, // active_writer_key set ONLY while live writer lease held
          1,
          JSON.stringify(handle.capabilities),
          JSON.stringify({ cwd: input.cwd, model: input.model ?? null }),
          now,
          now,
        );

      if (managed.pid) {
        this.db.prepare(`INSERT INTO managed_processes
          (id, pid, pgid, process_start_token, kind, cwd, argv_json, owner_task_id, owner_binding_id, status, created_at, ended_at)
          VALUES (?,?,?,?,?,?,?,?,?,?,?,NULL)`)
          .run(
            `mp_${crypto.randomUUID().slice(0, 12)}`,
            managed.pid,
            managed.pgid ?? managed.pid,
            managed.processStartToken ?? 'unknown',
            'omp-rpc',
            input.cwd,
            JSON.stringify(['omp', '--mode', 'rpc']),
            input.taskId,
            managed.bindingId,
            'running',
            now,
          );
      }
    });

    this.bindings.set(managed.bindingId, managed);

    // Background stream consumer — lifetime tied to binding, NOT any UDS/CLI connection.
    void (async () => {
      try {
        for await (const ev of managed.handle.subscribe()) {
          if (managed.closed) break;
          managed.lastNativeSeq = Math.max(managed.lastNativeSeq, ev.nativeSeq);
          if (ev.nativeSessionId && !managed.nativeSessionId) managed.nativeSessionId = ev.nativeSessionId;
          if (ev.type === 'session_settled' || ev.type === 'runtime_exited' || ev.type === 'turn_completed') {
            this.db.prepare('UPDATE session_bindings SET last_native_seq = MAX(last_native_seq, ?), session_file_path = COALESCE(session_file_path, ?), updated_at = ? WHERE id = ?')
              .run(ev.nativeSeq, managed.sessionFilePath ?? null, Date.now(), managed.bindingId);
          }
          this.opts.onRuntimeEvent?.(managed, ev);
        }
      } catch (err) {
        this.opts.logger?.('warn', `session stream ended with error for ${managed.bindingId}: ${(err as Error).message}`);
      } finally {
        if (!managed.closed) {
          managed.closed = true;
          this.bindings.delete(managed.bindingId);
          try {
            inTransaction(this.db, () => {
              this.db.prepare("UPDATE session_bindings SET status = 'interrupted', active_writer_key = NULL, updated_at = ? WHERE id = ? AND active_writer_key IS NOT NULL")
                .run(Date.now(), managed.bindingId);
              if (managed.pid) {
                this.db.prepare("UPDATE managed_processes SET status = 'ended', ended_at = ? WHERE owner_binding_id = ? AND ended_at IS NULL")
                  .run(Date.now(), managed.bindingId);
              }
            });
          } catch {}
          this.opts.onSessionClosed?.(managed);
        }
      }
    })();

    return managed;
  }

  /** Responds to an extension UI / permission request on whichever live binding owns it (non-owners safely no-op). */
  async respondToRequestAnywhere(requestId: string, response: PermissionOrUserResponse, bindingIdHint?: string): Promise<void> {
    const ordered: ManagedBinding[] = [];
    const hinted = bindingIdHint ? this.get(bindingIdHint) : undefined;
    if (hinted) ordered.push(hinted);
    for (const b of this.bindings.values()) {
      if (!b.closed && (!hinted || b.bindingId !== hinted.bindingId)) ordered.push(b);
    }
    for (const b of ordered) {
      try { await b.handle.respondToRequest(requestId, response); } catch {}
    }
  }

  async interruptRun(runId: string, reason: string): Promise<void> {
    const targets = this.findByRun(runId);
    await Promise.allSettled(targets.map((b) => b.handle.interrupt(reason)));
  }

  async closeBinding(bindingId: string, opts: { park?: boolean } = {}): Promise<void> {
    const b = this.bindings.get(bindingId);
    if (!b || b.closed) return;
    b.closed = true;
    this.bindings.delete(bindingId);
    try {
      await Promise.race([
        b.handle.close({ park: opts.park === true }),
        new Promise<void>((r) => { const t = setTimeout(r, 5_000); t.unref?.(); }),
      ]);
    } catch {}
    inTransaction(this.db, () => {
      this.db.prepare('UPDATE session_bindings SET status = ?, active_writer_key = NULL, updated_at = ? WHERE id = ?')
        .run(opts.park ? 'parked' : 'closed', Date.now(), bindingId);
      this.db.prepare("UPDATE managed_processes SET status = ?, ended_at = ? WHERE owner_binding_id = ? AND ended_at IS NULL")
        .run(opts.park ? 'parked' : 'ended', Date.now(), bindingId);
    });
  }

  async closeAll(opts: { park?: boolean } = {}): Promise<void> {
    this.closingAll = true;
    const ids = [...this.bindings.keys()];
    await Promise.allSettled(ids.map((id) => this.closeBinding(id, opts)));
  }
}
