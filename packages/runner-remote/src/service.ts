import { createHash } from 'node:crypto';
import type { RunnerReceiptStore } from './receipts.js';
import { RunnerReceiptError } from './receipts.js';
import type { EventSpool } from './event-spool.js';
import { GenerationFence } from './fence.js';

export type CommandHandler = (params: unknown, ctx: CommandContext) => unknown | Promise<unknown>;

export interface CommandContext {
  commandId: string;
  method: string;
  fencingToken: number;
  runnerGeneration: number;
  service: RunnerRemoteService;
  signal?: AbortSignal | undefined;
}

export interface CommandEnvelope {
  commandId: string;
  method: string;
  params?: unknown;
  payload?: unknown;
  payloadHash?: string;
  fencingToken?: number;
  generation?: number;
  signal?: AbortSignal;
  [key: string]: unknown;
}

export interface CommandErrorBody {
  code: string;
  message: string;
}

export interface CommandResponse {
  commandId: string;
  method?: string;
  ok: boolean;
  result?: unknown;
  error?: CommandErrorBody;
  deduped?: boolean;
  inFlight?: boolean;
  [key: string]: unknown;
}

export interface RunnerRemoteServiceOptions {
  receipts: RunnerReceiptStore;
  spool: EventSpool;
  fence?: GenerationFence | undefined;
  handlers?: Map<string, CommandHandler> | Record<string, CommandHandler>;
  send?: ((msg: Record<string, unknown>) => void | boolean | Promise<void | boolean>) | undefined;
  sendEvent?: ((event: { seq?: number; eventId: string; channel: string; payload: unknown }) => void | boolean | Promise<void | boolean>) | undefined;
}

function canonicalize(value: unknown): string {
  if (value === null || typeof value !== 'object') return JSON.stringify(value ?? null);
  if (Array.isArray(value)) return `[${value.map(canonicalize).join(',')}]`;
  const keys = Object.keys(value as Record<string, unknown>).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalize((value as Record<string, unknown>)[k])}`).join(',')}}`;
}

export function computeCommandPayloadHash(method: string, params: unknown): string {
  return createHash('sha256').update(`${method}:${canonicalize(params)}`, 'utf8').digest('hex');
}

export class RunnerRemoteService {
  readonly receipts: RunnerReceiptStore;
  readonly spool: EventSpool;
  readonly fence: GenerationFence;
  readonly handlers: Map<string, CommandHandler>;
  private readonly inFlight = new Map<string, Promise<CommandResponse>>();
  private readonly opts: RunnerRemoteServiceOptions;

  constructor(options: RunnerRemoteServiceOptions) {
    this.opts = options;
    this.receipts = options.receipts;
    this.spool = options.spool;
    this.fence = options.fence ?? options.receipts.fence ?? new GenerationFence(options.receipts.db);
    this.handlers = options.handlers instanceof Map
      ? new Map(options.handlers)
      : new Map(Object.entries(options.handlers ?? {}));
  }

  registerHandler(method: string, handler: CommandHandler): void {
    this.handlers.set(method, handler);
  }

  get inFlightCount(): number {
    return this.inFlight.size;
  }

  handleCommand(envelope: CommandEnvelope): Promise<CommandResponse> {
    const commandId = String(envelope?.commandId ?? '');
    const method = String(envelope?.method ?? '');
    const params = envelope.params !== undefined ? envelope.params : envelope.payload;
    const payloadHash = envelope.payloadHash ?? computeCommandPayloadHash(method, params);

    if (!commandId || !method) {
      return Promise.resolve({
        commandId: commandId || 'unknown',
        method,
        ok: false,
        error: { code: 'INVALID_ENVELOPE', message: 'commandId and method are required' },
      });
    }

    // Coalesce concurrent identical commandId deliveries onto one in-flight execution.
    const existingPromise = this.inFlight.get(commandId);
    if (existingPromise) return existingPromise;

    const fencingToken = envelope.fencingToken !== undefined
      ? Number(envelope.fencingToken)
      : (envelope.generation !== undefined ? Number(envelope.generation) : this.fence.getMaxFencingToken());

    let claim;
    try {
      claim = this.receipts.claimOrGet(commandId, payloadHash, fencingToken);
    } catch (err) {
      if (err instanceof RunnerReceiptError) {
        const response: CommandResponse = {
          commandId,
          method,
          ok: false,
          error: { code: err.code, message: err.message },
        };
        return Promise.resolve(response);
      }
      return Promise.resolve({
        commandId,
        method,
        ok: false,
        error: { code: 'RECEIPT_ERROR', message: err instanceof Error ? err.message : String(err) },
      });
    }

    if (claim.deduped) {
      const response: CommandResponse = {
        commandId,
        method,
        ok: claim.state !== 'failed',
        ...(claim.state !== 'failed' ? { result: claim.result } : { error: extractError(claim.result) }),
        deduped: true,
      };
      return Promise.resolve(response);
    }

    if (claim.inFlight) {
      // Another worker owns the claim but not tracked in this map: poll receipt briefly until settled.
      return this.awaitExternalCompletion(commandId, method);
    }

    const execution = this.executeClaimed(commandId, method, params, fencingToken, envelope.signal);
    this.inFlight.set(commandId, execution);
    void execution.finally(() => {
      if (this.inFlight.get(commandId) === execution) this.inFlight.delete(commandId);
    }).catch(() => undefined);
    return execution;
  }

  private async awaitExternalCompletion(commandId: string, method: string): Promise<CommandResponse> {
    for (let i = 0; i < 50; i += 1) {
      await new Promise((resolve) => {
        const t = setTimeout(resolve, 10);
        t.unref?.();
      });
      const row = this.receipts.get(commandId);
      if (row && (row.state === 'done' || row.state === 'failed')) {
        const result = row.resultJson ? JSON.parse(row.resultJson) : undefined;
        return {
          commandId,
          method,
          ok: row.state !== 'failed',
          ...(row.state !== 'failed' ? { result } : { error: extractError(result) }),
          deduped: true,
        };
      }
    }
    return { commandId, method, ok: false, inFlight: true, error: { code: 'COMMAND_IN_FLIGHT', message: 'command still running elsewhere' } };
  }

  private async executeClaimed(commandId: string, method: string, params: unknown, fencingToken: number, signal?: AbortSignal): Promise<CommandResponse> {
    const handler = this.handlers.get(method);
    let response: CommandResponse;
    let receiptState: 'done' | 'failed' = 'done';

    if (!handler) {
      receiptState = 'failed';
      response = {
        commandId,
        method,
        ok: false,
        error: { code: 'UNKNOWN_METHOD', message: `no handler registered for method '${method}'` },
      };
    } else {
      try {
        const result = await handler(params, {
          commandId,
          method,
          fencingToken,
          runnerGeneration: this.fence.getRunnerGeneration(),
          service: this,
          ...(signal ? { signal } : {}),
        });
        response = { commandId, method, ok: true, result };
      } catch (err) {
        receiptState = 'failed';
        response = {
          commandId,
          method,
          ok: false,
          error: {
            code: typeof (err as { code?: unknown })?.code === 'string' ? String((err as { code?: string }).code) : 'HANDLER_ERROR',
            message: err instanceof Error ? err.message : String(err),
          },
        };
      }
    }

    // Persist result receipt locally BEFORE attempting response delivery so network loss never re-executes.
    this.receipts.complete(commandId, response.ok ? (response.result ?? null) : { code: response.error?.code, message: response.error?.message }, receiptState);

    // Record outcome in durable EventSpool so status survives disconnects.
    this.spool.append({
      eventId: `cmd-result:${commandId}`,
      channel: 'runner.command.result',
      critical: true,
      payload: { commandId, method, ok: response.ok, response },
    });

    if (this.opts.send) {
      try {
        await this.opts.send({ kind: 'command_response', ...response });
      } catch {
        // Socket disconnected after side effects: receipt + spool already persisted, safe to dedupe on retry.
      }
    }
    return response;
  }

  async resendPendingEvents(limit = 200): Promise<number> {
    const pending = this.spool.pendingAfter(0, limit);
    if (!this.opts.sendEvent || pending.length === 0) return 0;
    for (const ev of pending) {
      try {
        await this.opts.sendEvent({ seq: ev.seq, eventId: ev.eventId, channel: ev.channel, payload: ev.payload });
      } catch {
        break;
      }
    }
    return pending.length;
  }
}

function extractError(result: unknown): CommandErrorBody {
  if (result && typeof result === 'object') {
    const r = result as Record<string, unknown>;
    if (typeof r.code === 'string' && typeof r.message === 'string') return { code: r.code, message: r.message };
  }
  return { code: 'COMMAND_FAILED', message: 'command previously failed' };
}
