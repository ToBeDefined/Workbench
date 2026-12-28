import fs from 'node:fs';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { Readable, Writable } from 'node:stream';
import {
  client,
  ndJsonStream,
  RequestError,
  type ClientCapabilities,
  type ClientConnection,
  type InitializeResponse,
  type McpServer,
  type NewSessionRequest,
  type LoadSessionRequest,
  type ResumeSessionRequest,
  type SessionNotification,
} from '@agentclientprotocol/sdk';
import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  DriverHealth,
  DriverInstanceConfig,
  McpServerSpec,
  OpenSessionSpec,
} from '@wb/contracts/agent';
import { mergeConservativeCapabilities } from '@wb/runtime-core/capabilities';
import {
  launchAcpProcess,
  resolveAcpCommand,
  type AcpManagedProcess,
} from './launch.js';
import {
  AcpRuntimeError,
  isMethodNotFoundError,
  toAcpRuntimeError,
} from './errors.js';
import {
  AcpSessionHandle,
  getRegisteredAcpHostBridge,
  type AcpHostRequestBridge,
} from './session.js';

export interface AcpV1DriverOptions {
  program?: string;
  args?: string[];
  command?: { program: string; args?: string[] };
  instance?: Partial<DriverInstanceConfig>;
  env?: Record<string, string>;
  hostTools?: boolean;
  hostBridge?: Partial<AcpHostRequestBridge>;
  autoApprovePermissions?: boolean;
  subagentCapabilities?: ClientCapabilities['subagents'];
  elicitation?: ClientCapabilities['elicitation'];
  onElicitation?: (params: unknown) => Promise<Record<string, unknown>>;
  mcpServers?: McpServerSpec[];
  initializeMeta?: Record<string, unknown>;
  resumePreference?: 'resume' | 'load';
  defaultModel?: string;
  fallbackModel?: string;
  initializeTimeoutMs?: number;
  openTimeoutMs?: number;
  interruptTimeoutMs?: number;
  configureTimeoutMs?: number;
  closeGraceMs?: number;
  maxMessageBytes?: number;
  now?: () => number;
}

function sessionCapAdvertised(sc: unknown, key: string): boolean {
  if (!sc || typeof sc !== 'object') return false;
  const v = (sc as Record<string, unknown>)[key];
  return v !== undefined && v !== null && v !== false;
}

export function buildInitializeClientCapabilities(opts: { hostToolsEnabled: boolean; subagents?: ClientCapabilities['subagents']; elicitation?: ClientCapabilities['elicitation'] }): ClientCapabilities {
  const caps: ClientCapabilities = {
    fs: { readTextFile: opts.hostToolsEnabled, writeTextFile: opts.hostToolsEnabled },
    terminal: opts.hostToolsEnabled,
    subagents: opts.subagents ?? {},
    session: { configOptions: { boolean: {} } },
  };
  if (opts.elicitation !== undefined) caps.elicitation = opts.elicitation;
  return caps;
}

export interface BuildMcpResult {
  servers: McpServer[];
  omitted: Array<{ name: string; reason: string }>;
}

export function buildAcpMcpServers(mcpSpecs: readonly McpServerSpec[] | undefined, ac: InitializeResponse['agentCapabilities']): BuildMcpResult {
  const servers: McpServer[] = [];
  const omitted: Array<{ name: string; reason: string }> = [];
  const seen = new Set<string>();
  for (const m of mcpSpecs ?? []) {
    if (seen.has(m.name)) {
      omitted.push({ name: m.name, reason: 'duplicate_name' });
      continue;
    }
    seen.add(m.name);
    const isHttp = m.type === 'http' || (m.url !== undefined && !m.command);
    if (isHttp) {
      if (ac?.mcpCapabilities?.http !== true) {
        omitted.push({ name: m.name, reason: 'mcp_http_not_advertised' });
        continue;
      }
      if (!m.url) {
        omitted.push({ name: m.name, reason: 'http_url_missing' });
        continue;
      }
      const headers = Object.entries(m.headers ?? {}).sort(([a], [b]) => a.localeCompare(b)).map(([name, value]) => ({ name, value }));
      servers.push({ type: 'http', name: m.name, url: m.url, headers });
    } else {
      if (!m.command) {
        omitted.push({ name: m.name, reason: 'stdio_command_missing' });
        continue;
      }
      const env = Object.entries(m.env ?? {}).sort(([a], [b]) => a.localeCompare(b)).map(([name, value]) => ({ name, value }));
      servers.push({ name: m.name, command: m.command, args: [...(m.args ?? [])], env });
    }
  }
  return { servers, omitted };
}

export interface SessionSetupRequestInput {
  method: 'session/new' | 'session/load' | 'session/resume';
  cwd: string;
  sessionId?: string;
  mcpServers: McpServer[];
  additionalDirectories?: readonly string[];
  systemPromptAppend?: string;
  initialConfigOptions?: Array<{ configId: string; value: string | number | boolean } | { configId: string; type: 'boolean'; value: boolean }>;
  agentCapabilities: InitializeResponse['agentCapabilities'];
}

/**
 * Capability-gated session setup params builder:
 * - additionalDirectories: only sent when agent advertises sessionCapabilities.additionalDirectories;
 *   session/load & session/resume ALWAYS re-send full resulting additionalDirectories array when advertised.
 * - systemPrompt: only sent when agent advertises sessionCapabilities.systemPrompt AND non-empty host text provided.
 * - configOptions: initial configOptions only sent when agent advertises sessionCapabilities.options.
 */
export function buildSessionSetupRequest(input: SessionSetupRequestInput): NewSessionRequest | LoadSessionRequest | ResumeSessionRequest {
  const sc = input.agentCapabilities?.sessionCapabilities;
  const addDirsCap = sessionCapAdvertised(sc, 'additionalDirectories');
  const sysPromptCap = sessionCapAdvertised(sc, 'systemPrompt');
  const optionsCap = sessionCapAdvertised(sc, 'options');

  const base: Record<string, unknown> = {
    cwd: input.cwd,
    mcpServers: input.mcpServers,
  };

  if (input.method === 'session/load' || input.method === 'session/resume') {
    base.sessionId = input.sessionId ?? '';
    if (addDirsCap) base.additionalDirectories = [...(input.additionalDirectories ?? [])];
  } else if (addDirsCap && input.additionalDirectories !== undefined && input.additionalDirectories.length > 0) {
    base.additionalDirectories = [...input.additionalDirectories];
  }

  if (sysPromptCap && input.systemPromptAppend && input.systemPromptAppend.trim().length > 0) {
    base.systemPrompt = { mode: 'append', content: [{ type: 'text', text: input.systemPromptAppend }] };
  }

  if (optionsCap && input.initialConfigOptions && input.initialConfigOptions.length > 0) {
    base.configOptions = input.initialConfigOptions;
  }

  return base as unknown as NewSessionRequest | LoadSessionRequest | ResumeSessionRequest;
}

export function resolveExecutableOnPath(program: string): string | null {
  if (!program) return null;
  if (program.includes(path.sep) || program.startsWith('.')) {
    const abs = path.resolve(program);
    return fs.existsSync(abs) ? abs : null;
  }
  const pathEnv = process.env.PATH ?? '';
  for (const dir of pathEnv.split(path.delimiter)) {
    if (!dir) continue;
    const cand = path.join(dir, program);
    try {
      fs.accessSync(cand, fs.constants.X_OK);
      return cand;
    } catch {
      // continue searching PATH
    }
  }
  return null;
}

interface RouterState {
  handle: AcpSessionHandle | null;
  buffered: Array<{ notification: SessionNotification; isReplay: boolean }>;
  extBuffered: Array<{ method: string; params: unknown }>;
  isLoading: boolean;
}

export class AcpV1Driver implements AgentDriver {
  readonly kind = 'acp-v1' as const;
  readonly capabilities = mergeConservativeCapabilities({
    modelSelection: true,
    modes: true,
    interrupt: 'immediate',
  });
  readonly options: AcpV1DriverOptions;

  constructor(options: AcpV1DriverOptions = {}) {
    this.options = { ...options };
  }

  async probe(instance: DriverInstanceConfig): Promise<DriverHealth> {
    const checkedAt = this.options.now ? this.options.now() : Date.now();
    let program = '';
    try {
      program = resolveAcpCommand({
        command: instance?.command ?? this.options.command,
        program: instance?.program ?? this.options.program,
        args: instance?.args ?? this.options.args,
      }).program;
    } catch (err) {
      return { ok: false, status: 'unavailable', message: err instanceof Error ? err.message : String(err), checkedAt };
    }
    const resolved = resolveExecutableOnPath(program);
    if (!resolved) {
      return { ok: false, status: 'unavailable', message: `ACP binary not found: ${program}`, checkedAt };
    }

    const versionText = await new Promise<{ ok: boolean; out: string; err: string }>((resolve) => {
      execFile(resolved, ['--version'], { timeout: 5_000, killSignal: 'SIGKILL', maxBuffer: 256 * 1024, cwd: instance?.cwd ?? process.cwd() }, (error, stdout, stderr) => {
        resolve({ ok: !error, out: String(stdout ?? '').trim(), err: String(stderr ?? '').trim() });
      });
    });

    const firstLine = versionText.out.split('\n')[0]?.trim() ?? '';
    return {
      ok: versionText.ok,
      status: versionText.ok ? 'healthy' : 'degraded',
      ...(firstLine ? { version: firstLine } : {}),
      message: versionText.ok ? `ACP binary available (${firstLine || 'version ok'})` : `ACP binary --version failed: ${versionText.err.slice(0, 200)}`,
      capabilities: this.capabilities,
      details: { binaryPath: resolved, probeMode: 'passive_version_only' },
      checkedAt,
    };
  }

  async open(spec: OpenSessionSpec, ctx: DriverContext): Promise<AgentSessionHandle> {
    const now = this.options.now ?? (() => Date.now());
    const cwd = path.resolve(spec.cwd);
    const hostToolsEnabled = this.options.hostTools ?? (typeof spec.metadata?.hostTools === 'boolean' ? Boolean(spec.metadata.hostTools) : false);

    const { program, args } = resolveAcpCommand({
      command: this.options.command,
      program: this.options.program ?? this.options.instance?.program ?? this.options.instance?.command?.program,
      args: this.options.args ?? this.options.instance?.command?.args ?? this.options.instance?.args,
    });

    const env = { ...this.options.instance?.env, ...this.options.env };
    const proc: AcpManagedProcess = launchAcpProcess({ program, args, cwd, env, scopeId: spec.bindingId ?? `acp_${Date.now()}` });

    const router: RouterState = { handle: null, buffered: [], extBuffered: [], isLoading: false };
    const initializeTimeoutMs = this.options.initializeTimeoutMs ?? 20_000;
    const openTimeoutMs = this.options.openTimeoutMs ?? 45_000;
    const closeGraceMs = this.options.closeGraceMs ?? 2_000;
    const maxMessageBytes = this.options.maxMessageBytes ?? 32 * 1024 * 1024;

    let fatalReject: ((err: unknown) => void) | null = null;
    const fatalPromise = new Promise<never>((_resolve, reject) => { fatalReject = reject; });
    fatalPromise.catch(() => {});

    const app = client({ name: 'workbench-acp-driver' });
    app.onNotification('session/update', (c) => {
      const params = c.params;
      if (router.handle) router.handle.handleSessionUpdate(params.update, router.isLoading);
      else router.buffered.push({ notification: params, isReplay: router.isLoading });
    });
    app.onNotification('*', (c) => {
      if (c.method === 'session/update') return;
      if (router.handle) router.handle.handleExtensionNotification(c.method, c.params);
      else router.extBuffered.push({ method: c.method, params: c.params });
    });
    app.onRequest('session/request_permission', async (c) => {
      if (!router.handle) return { outcome: { outcome: 'cancelled' as const } };
      return router.handle.handlePermissionRequest(c.params, String(c.requestId), c.signal);
    });

    if (hostToolsEnabled) {
      app.onRequest('fs/read_text_file', async (c) => {
        if (!router.handle) throw RequestError.methodNotFound('fs/read_text_file');
        return router.handle.handleFsReadTextFile(c.params);
      });
      app.onRequest('fs/write_text_file', async (c) => {
        if (!router.handle) throw RequestError.methodNotFound('fs/write_text_file');
        return (await router.handle.handleFsWriteTextFile(c.params)) as Record<string, never>;
      });
      app.onRequest('terminal/create', async (c) => router.handle ? router.handle.handleTerminalRequest('terminal/create', c.params) as Promise<never> : Promise.reject(RequestError.methodNotFound('terminal/create')));
      app.onRequest('terminal/output', async (c) => router.handle ? router.handle.handleTerminalRequest('terminal/output', c.params) as Promise<never> : Promise.reject(RequestError.methodNotFound('terminal/output')));
      app.onRequest('terminal/release', async (c) => router.handle ? router.handle.handleTerminalRequest('terminal/release', c.params) as Promise<never> : Promise.reject(RequestError.methodNotFound('terminal/release')));
      app.onRequest('terminal/wait_for_exit', async (c) => router.handle ? router.handle.handleTerminalRequest('terminal/wait_for_exit', c.params) as Promise<never> : Promise.reject(RequestError.methodNotFound('terminal/wait_for_exit')));
      app.onRequest('terminal/kill', async (c) => router.handle ? router.handle.handleTerminalRequest('terminal/kill', c.params) as Promise<never> : Promise.reject(RequestError.methodNotFound('terminal/kill')));
    }

    if (this.options.elicitation && this.options.onElicitation) {
      app.onRequest('elicitation/create', async (c) => (await this.options.onElicitation!(c.params)) as never);
    }

    const conn: ClientConnection = app.connect(ndJsonStream(
      Writable.toWeb(proc.child.stdin!) as unknown as WritableStream<Uint8Array>,
      Readable.toWeb(proc.child.stdout!) as unknown as ReadableStream<Uint8Array>,
      { maxMessageBytes },
    ));

    const exitedRef: { current: { code: number | null; signal: NodeJS.Signals | null } | null } = { current: null };
    void proc.exited.then((info) => {
      exitedRef.current = info;
      fatalReject?.(new AcpRuntimeError(`ACP agent process exited (code=${info.code}, signal=${info.signal ?? 'none'})`, {
        domainCode: 'INFRA_ERROR',
        reasonCode: 'agent_process_exited',
        details: { exitCode: info.code, signal: info.signal, stderrTail: proc.stderrRing.text().slice(-2_000) },
      }));
    });
    void conn.closed.then(() => {
      fatalReject?.(new AcpRuntimeError('ACP connection closed while request pending', { domainCode: 'INFRA_ERROR', reasonCode: 'acp_connection_closed' }));
    }).catch(() => {});

    const onContextAbort = () => {
      fatalReject?.(new AcpRuntimeError('ACP open aborted by DriverContext signal', { domainCode: 'CANCELLED', reasonCode: 'open_aborted' }));
      conn.close();
      void proc.terminate(closeGraceMs);
    };
    if (ctx.signal) {
      if (ctx.signal.aborted) onContextAbort();
      else ctx.signal.addEventListener('abort', onContextAbort, { once: true });
    }

    const guarded = <T>(p: Promise<T>, timeoutMs: number, label: string): Promise<T> => {
      const guardedBase = Promise.race([p, fatalPromise]);
      guardedBase.catch(() => {});
      p.catch(() => {});
      let timer: ReturnType<typeof setTimeout> | undefined;
      const withTimeout = new Promise<T>((resolve, reject) => {
        timer = setTimeout(() => reject(new AcpRuntimeError(`${label} timed out after ${timeoutMs}ms`, {
          domainCode: 'TIMEOUT',
          reasonCode: 'acp_rpc_timeout',
          retryable: true,
          details: { method: label, timeoutMs },
        })), timeoutMs);
        timer.unref?.();
      });
      return Promise.race([guardedBase, withTimeout]).finally(() => { if (timer) clearTimeout(timer); });
    };

    try {
      const clientCapabilities = buildInitializeClientCapabilities({
        hostToolsEnabled,
        ...(this.options.subagentCapabilities !== undefined ? { subagents: this.options.subagentCapabilities } : {}),
        ...(this.options.elicitation !== undefined && this.options.onElicitation ? { elicitation: this.options.elicitation } : {}),
      });

      const init = await guarded(conn.agent.request('initialize', {
        protocolVersion: 1,
        clientCapabilities,
        clientInfo: { name: 'workbench', title: 'Workbench', version: '0.1.0' },
        ...(this.options.initializeMeta ? { _meta: this.options.initializeMeta } : {}),
      }), initializeTimeoutMs, 'initialize');

      if (init.protocolVersion !== 1) {
        throw new AcpRuntimeError(`Unsupported ACP protocolVersion ${init.protocolVersion} (driver is strict ACP v1)`, {
          domainCode: 'UNSUPPORTED_CAPABILITY',
          reasonCode: 'unsupported_protocol_version',
        });
      }

      const ac = init.agentCapabilities;
      const sc = ac?.sessionCapabilities;
      const mcpSpecs = [...(this.options.mcpServers ?? []), ...(spec.mcpServers ?? [])];
      const { servers: mcpServers, omitted: omittedMcp } = buildAcpMcpServers(mcpSpecs, ac);

      const requestedSessionId = spec.resumeSessionId ?? (typeof spec.metadata?.nativeSessionId === 'string' ? spec.metadata.nativeSessionId : undefined);
      let method: 'session/new' | 'session/load' | 'session/resume' = 'session/new';
      if (requestedSessionId) {
        const canResume = sessionCapAdvertised(sc, 'resume') && this.options.resumePreference !== 'load';
        const canLoad = ac?.loadSession === true;
        if (canResume) method = 'session/resume';
        else if (canLoad) method = 'session/load';
      }

      const desiredModel = spec.model ?? this.options.defaultModel;
      const desiredConfig = {
        ...(desiredModel !== undefined ? { model: desiredModel } : {}),
        ...(spec.thinkingLevel !== undefined ? { thinkingLevel: spec.thinkingLevel } : {}),
        ...(spec.mode !== undefined ? { mode: spec.mode } : {}),
        ...(spec.configOptions !== undefined ? { configOptions: spec.configOptions } : {}),
      };

      const setupOnce = async (useMethod: 'session/new' | 'session/load' | 'session/resume') => {
        router.isLoading = useMethod === 'session/load';
        try {
          const initialEntries: Array<{ configId: string; value: string | number | boolean } | { configId: string; type: 'boolean'; value: boolean }> = [];
          for (const [k, v] of Object.entries(desiredConfig.configOptions ?? {})) {
            if (v === undefined) continue;
            initialEntries.push(typeof v === 'boolean' ? { configId: k, type: 'boolean' as const, value: v } : { configId: k, value: String(v) });
          }
          if (desiredConfig.model !== undefined && !initialEntries.some((e) => e.configId === 'model')) {
            initialEntries.push({ configId: 'model', value: desiredConfig.model });
          }
          if (desiredConfig.mode !== undefined && !initialEntries.some((e) => e.configId === 'mode')) {
            initialEntries.push({ configId: 'mode', value: desiredConfig.mode });
          }
          const req = buildSessionSetupRequest({
            method: useMethod,
            cwd,
            ...(requestedSessionId ? { sessionId: requestedSessionId } : {}),
            mcpServers,
            ...(spec.additionalDirectories !== undefined ? { additionalDirectories: spec.additionalDirectories } : {}),
            ...(spec.systemPromptAppend !== undefined ? { systemPromptAppend: spec.systemPromptAppend } : {}),
            initialConfigOptions: initialEntries,
            agentCapabilities: ac,
          });
          return (await guarded(conn.agent.request(useMethod, req as never), openTimeoutMs, useMethod)) as Record<string, unknown>;
        } finally {
          router.isLoading = false;
        }
      };

      let sessionMethod = method;
      let sessionResult: Record<string, unknown>;
      try {
        sessionResult = await setupOnce(sessionMethod);
      } catch (err) {
        if (sessionMethod === 'session/resume' && isMethodNotFoundError(err) && ac?.loadSession === true && requestedSessionId) {
          sessionMethod = 'session/load';
          sessionResult = await setupOnce('session/load');
        } else {
          throw err;
        }
      }

      const resultSid = typeof sessionResult.sessionId === 'string' ? sessionResult.sessionId : undefined;
      const nativeSessionId = resultSid ?? requestedSessionId ?? '';
      if (!nativeSessionId) {
        throw new AcpRuntimeError(`${sessionMethod} returned no sessionId and no requested session id available`, {
          domainCode: 'INFRA_ERROR',
          reasonCode: 'missing_native_session_id',
        });
      }

      const bindingId = spec.bindingId || `acp_bind_${Math.random().toString(36).slice(2, 10)}`;
      const handle = new AcpSessionHandle({
        conn,
        proc,
        initResponse: init,
        sessionMethod,
        sessionResult,
        nativeSessionId,
        bindingId,
        spec,
        ctx,
        hostToolsEnabled,
        autoApprovePermissions: this.options.autoApprovePermissions ?? false,
        interruptTimeoutMs: this.options.interruptTimeoutMs ?? 10_000,
        configureTimeoutMs: this.options.configureTimeoutMs ?? 5_000,
        closeGraceMs,
        now,
        ...(this.options.fallbackModel !== undefined ? { fallbackModel: this.options.fallbackModel } : {}),
        ...(this.options.hostBridge !== undefined ? { hostBridge: this.options.hostBridge } : getRegisteredAcpHostBridge() !== null ? { hostBridge: getRegisteredAcpHostBridge()! } : {}),
      });

      router.handle = handle;
      handle.setReplaying(sessionMethod === 'session/load');
      for (const item of router.buffered) handle.flushBufferedUpdate(item.notification, item.isReplay);
      handle.setReplaying(false);
      router.buffered = [];
      for (const e of router.extBuffered) handle.handleExtensionNotification(e.method, e.params);
      router.extBuffered = [];
      handle.handleSessionOpenedNotification();

      if (omittedMcp.length > 0) handle.emitNotice('wb/mcp_servers_omitted', { omitted: omittedMcp });

      // Apply initial desired config not reflected in session setup response (or unsupported initial configOptions)
      const desiredEffective = {
        ...desiredConfig,
      };
      const curState = handle.configStateSnapshot;
      const toApply: { model?: string; thinkingLevel?: string; mode?: string; configOptions?: Record<string, string | number | boolean> } = {
        ...(desiredEffective.model !== undefined && curState.model !== desiredEffective.model ? { model: desiredEffective.model } : {}),
        ...(desiredEffective.thinkingLevel !== undefined && curState.thinkingLevel !== desiredEffective.thinkingLevel ? { thinkingLevel: desiredEffective.thinkingLevel } : {}),
        ...(desiredEffective.mode !== undefined && curState.mode !== desiredEffective.mode ? { mode: desiredEffective.mode } : {}),
      };
      if (desiredEffective.configOptions) {
        for (const [k, v] of Object.entries(desiredEffective.configOptions)) {
          if (v !== undefined && curState.configOptions?.[k] !== v) {
            toApply.configOptions = { ...toApply.configOptions, [k]: v };
          }
        }
      }
      if (Object.keys(toApply).length > 0) {
        await this.applyInitialConfigWithFallback(handle, toApply, now);
      }

      handle.emitRuntimeReady();
      if (ctx.signal) ctx.signal.removeEventListener('abort', onContextAbort);

      return handle;
    } catch (err) {
      if (ctx.signal) ctx.signal.removeEventListener('abort', onContextAbort);
      try { router.handle?.handleProcessExited(exitedRef.current?.code ?? null, exitedRef.current?.signal ?? null); } catch {}
      if (router.handle) await router.handle.close({}).catch(() => {});
      try { conn.close(); } catch {}
      await proc.terminate(closeGraceMs);
      throw toAcpRuntimeError(err, 'INFRA_ERROR', exitedRef.current ? 'agent_exited_during_open' : 'acp_open_failed');
    }
  }

  private async applyInitialConfigWithFallback(
    handle: AcpSessionHandle,
    desired: { model?: string; thinkingLevel?: string; mode?: string; configOptions?: Record<string, string | number | boolean> },
    _now: () => number,
  ): Promise<void> {
    try {
      await handle.configure(desired);
    } catch (err) {
      if (desired.model !== undefined) {
        // Resume/initial model fallback: try configured fallbackModel or first option in model configOption
        let fbModel = this.options.fallbackModel;
        if (!fbModel) {
          const opts = handle.configOptionsSnapshot;
          const modelOpt = opts.find((o) => o.category === 'model' || o.id === 'model');
          const values = modelOpt && modelOpt.type === 'select'
            ? (Array.isArray(modelOpt.options) ? modelOpt.options.flatMap((it) => ('value' in it ? [String((it as { value: unknown }).value)] : [])) : [])
            : [];
          fbModel = values.find((v) => v !== desired.model);
        }
        if (fbModel && fbModel !== desired.model) {
          const retry = { ...desired, model: fbModel };
          await handle.configure(retry);
          handle.emitNotice('wb/model_fallback_applied', { requestedModel: desired.model, appliedModel: fbModel, reason: err instanceof Error ? err.message.slice(0, 200) : String(err) });
          return;
        }
      }
      throw err;
    }
  }
}

export function createAcpV1Driver(options: AcpV1DriverOptions = {}): AcpV1Driver {
  return new AcpV1Driver(options);
}
