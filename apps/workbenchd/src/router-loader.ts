import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import type { ErrorCode } from '@wb/contracts/errors';
import { callerHasScope, type CallerScope } from '@wb/contracts/policy';
import { toRpcError } from '@wb/contracts/wire';
import type {
  ControlHandler,
  ControlMethodSpec,
  ControlRouteContext,
  ControlRouter,
} from '@wb/contracts/control/core';
import {
  assertRegistryMatchesRouterMethods,
  registry as defaultRegistry,
  type ControlSpecRegistry,
} from '@wb/contracts/control/registry';
import type { RpcRequestContext, RpcResponseObject } from '@wb/protocol/router';

export class DomainErrorException extends Error {
  readonly code: ErrorCode;
  readonly domainCode: ErrorCode;
  readonly reasonCode: string | undefined;
  readonly retryable: boolean | undefined;
  readonly details: Record<string, unknown> | undefined;

  constructor(code: ErrorCode, message: string, opts: { reasonCode?: string; retryable?: boolean; details?: Record<string, unknown> } = {}) {
    super(message);
    this.name = 'DomainErrorException';
    this.code = code;
    this.domainCode = code;
    this.reasonCode = opts.reasonCode;
    this.retryable = opts.retryable;
    this.details = opts.details;
  }

  toDomainError() {
    return {
      code: this.code,
      message: this.message,
      ...(this.reasonCode !== undefined ? { reasonCode: this.reasonCode } : {}),
      ...(this.retryable !== undefined ? { retryable: this.retryable } : {}),
      ...(this.details !== undefined ? { details: this.details } : {}),
    };
  }
}

interface RouteEntry {
  spec: ControlMethodSpec;
  handler: ControlHandler;
}

function isAsyncIterable(v: unknown): v is AsyncIterable<unknown> {
  return !!v && typeof v === 'object' && typeof (v as AsyncIterable<unknown>)[Symbol.asyncIterator] === 'function';
}

/**
 * ControlRouter implementation with fixed invocation chain:
 *   CallerScope check -> spec.request.parse -> handler(req, ctx) -> spec.response.parse
 * Duplicate names throw. Missing/insufficient scope returns POLICY_DENIED; bad params INVALID_PARAMS.
 */
export class DefaultControlRouter implements ControlRouter {
  private readonly entries = new Map<string, RouteEntry>();
  private inFlight = 0;
  private activeSubscriptionCount = 0;

  register<TReq = unknown, TRes = unknown>(spec: ControlMethodSpec, handler: ControlHandler<TReq, TRes>): void {
    if (!spec || typeof spec.name !== 'string' || !spec.name) {
      throw new Error('ControlMethodSpec requires a non-empty name');
    }
    if (!spec.request || typeof spec.request.parse !== 'function' || !spec.response || typeof spec.response.parse !== 'function') {
      throw new Error(`ControlMethodSpec ${spec.name} requires Zod request and response schemas`);
    }
    if (this.entries.has(spec.name)) {
      throw new Error(`Duplicate control method registration: '${spec.name}'`);
    }
    this.handlersSet(spec, handler as ControlHandler);
  }

  private handlersSet(spec: ControlMethodSpec, handler: ControlHandler): void {
    this.entries.set(spec.name, { spec, handler });
  }

  methods(): string[] {
    return [...this.entries.keys()].sort();
  }

  get size(): number {
    return this.entries.size;
  }

  getSpec(method: string): ControlMethodSpec | undefined {
    return this.entries.get(method)?.spec;
  }

  get inFlightCallCount(): number {
    return this.inFlight;
  }

  get activeSubscriptions(): number {
    return this.activeSubscriptionCount;
  }

  private checkScope(spec: ControlMethodSpec, callerScope: CallerScope | undefined): CallerScope {
    if (!spec.requiredScope || typeof spec.requiredScope !== 'string') {
      throw new DomainErrorException('POLICY_DENIED', `method ${spec.name} has no requiredScope configured`, { reasonCode: 'missing_required_scope_config' });
    }
    if (!callerScope) {
      throw new DomainErrorException('POLICY_DENIED', `missing callerScope for method ${spec.name}`, { reasonCode: 'missing_caller_scope' });
    }
    if (!callerHasScope(callerScope, spec.requiredScope)) {
      throw new DomainErrorException('POLICY_DENIED', `caller lacks required scope '${spec.requiredScope}' for ${spec.name}`, {
        reasonCode: 'insufficient_scope',
        details: { requiredScope: spec.requiredScope },
      });
    }
    return callerScope;
  }

  async call<T = unknown>(method: string, body: unknown, ctx?: Partial<ControlRouteContext> & { callerScope?: CallerScope }): Promise<T> {
    const entry = this.entries.get(method);
    if (!entry) {
      throw new DomainErrorException('METHOD_NOT_FOUND', `unknown control method '${method}'`, { reasonCode: 'method_not_found' });
    }
    const { spec, handler } = entry;
    const scope = this.checkScope(spec, ctx?.callerScope);

    const reqParsed = spec.request.safeParse(body === undefined ? {} : body);
    if (!reqParsed.success) {
      throw new DomainErrorException('INVALID_PARAMS', `invalid request params for ${method}`, {
        reasonCode: 'zod_validation_failed',
        details: { issues: reqParsed.error.issues.slice(0, 5).map((i) => `${i.path.join('.') || '<root>'}: ${i.message}`) },
      });
    }

    this.inFlight += 1;
    let result: unknown;
    try {
      const routeCtx: ControlRouteContext = {
        ...ctx,
        callerScope: scope,
      };
      result = await handler(reqParsed.data, routeCtx);
    } catch (err) {
      if (err instanceof DomainErrorException) throw err;
      if (err && typeof err === 'object' && typeof (err as { code?: unknown }).code === 'string' && typeof (err as { message?: unknown }).message === 'string') {
        const e = err as { code: string; message: string; reasonCode?: string; retryable?: boolean; details?: Record<string, unknown> };
        throw new DomainErrorException(e.code as ErrorCode, e.message, {
          ...(e.reasonCode !== undefined ? { reasonCode: e.reasonCode } : {}),
          ...(e.retryable !== undefined ? { retryable: e.retryable } : {}),
          ...(e.details !== undefined ? { details: e.details } : {}),
        });
      }
      throw new DomainErrorException('INTERNAL_ERROR', err instanceof Error ? err.message : String(err));
    } finally {
      this.inFlight -= 1;
    }

    if (spec.kind === 'subscription' || isAsyncIterable(result)) {
      return this.wrapSubscriptionStream(spec, result as AsyncIterable<unknown>) as T;
    }

    const resParsed = spec.response.safeParse(result);
    if (!resParsed.success) {
      throw new DomainErrorException('INTERNAL_ERROR', `handler response failed response schema for ${method}`, {
        reasonCode: 'response_schema_mismatch',
        details: { issues: resParsed.error.issues.slice(0, 5).map((i) => `${i.path.join('.') || '<root>'}: ${i.message}`) },
      });
    }
    return resParsed.data as T;
  }

  private wrapSubscriptionStream(spec: ControlMethodSpec, source: AsyncIterable<unknown>): AsyncIterable<unknown> {
    return {
      [Symbol.asyncIterator]: () => {
        const it = source[Symbol.asyncIterator]();
        let registered = false;
        let finished = false;
        const finish = async () => {
          if (finished) return;
          finished = true;
          if (registered) {
            this.activeSubscriptionCount = Math.max(0, this.activeSubscriptionCount - 1);
            registered = false;
          }
          if (it.return) {
            try { await it.return(undefined); } catch {}
          }
        };
        return {
          next: async () => {
            if (!registered && !finished) {
              registered = true;
              this.activeSubscriptionCount += 1;
            }
            try {
              const r = await it.next();
              if (r.done) {
                await finish();
                return { done: true, value: undefined };
              }
              const parsed = spec.response.safeParse(r.value);
              if (!parsed.success) {
                await finish();
                throw new DomainErrorException('INTERNAL_ERROR', `subscription item failed response schema for ${spec.name}`, {
                  reasonCode: 'subscription_item_schema_mismatch',
                });
              }
              return { done: false, value: parsed.data };
            } catch (err) {
              await finish();
              throw err;
            }
          },
          return: async () => {
            await finish();
            return { done: true, value: undefined };
          },
        };
      },
    };
  }

  async handleRequest(
    id: string | number | null,
    method: string,
    params: unknown,
    ctx?: RpcRequestContext,
  ): Promise<RpcResponseObject | AsyncIterable<unknown>> {
    try {
      const result = await this.call(method, params ?? {}, ctx);
      if (isAsyncIterable(result)) return result;
      return { jsonrpc: '2.0', id, result };
    } catch (err) {
      return { jsonrpc: '2.0', id, error: toRpcError(err) };
    }
  }

}

export interface LoadRouteModulesOptions {
  router?: ControlRouter;
  context?: Record<string, unknown>;
  importer?: (absPath: string) => Promise<Record<string, unknown>>;
}

export interface LoadedRouteModule {
  fileName: string;
  filePath: string;
  module: Record<string, unknown>;
  registered: boolean;
}

/**
 * Scans `dir` for non-test `.ts` / `.js` files sorted by filename, dynamically imports each and (when router
 * provided) invokes `register(router, ctx)` in sorted order. Directories and test files are skipped.
 */
export async function loadRouteModules(dir: string, opts: LoadRouteModulesOptions = {}): Promise<LoadedRouteModule[]> {
  if (!fs.existsSync(dir)) return [];
  const names = fs.readdirSync(dir).filter((name) => {
    const full = path.join(dir, name);
    let st;
    try { st = fs.statSync(full); } catch { return false; }
    if (!st.isFile()) return false;
    if (name.endsWith('.d.ts')) return false;
    if (!/\.(?:ts|js)$/.test(name)) return false;
    if (name.includes('.test.') || name.includes('.spec.')) return false;
    return true;
  });
  names.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

  const out: LoadedRouteModule[] = [];
  for (const fileName of names) {
    const filePath = path.join(dir, fileName);
    const mod = opts.importer
      ? await opts.importer(filePath)
      : (await import(pathToFileURL(filePath).href)) as Record<string, unknown>;
    const fn = (typeof mod.register === 'function' ? mod.register : undefined)
      ?? (mod.default && typeof (mod.default as { register?: unknown }).register === 'function'
        ? (mod.default as { register: (r: ControlRouter, c: unknown) => unknown }).register
        : undefined);
    if (!fn) {
      throw new Error(`Route module '${filePath}' must export register(router, ctx)`);
    }
    let registered = false;
    if (opts.router) {
      await (fn as (r: ControlRouter, c: unknown) => unknown | Promise<unknown>)(opts.router, opts.context ?? {});
      registered = true;
    }
    out.push({ fileName, filePath, module: mod, registered });
  }
  return out;
}

export function assertRouterRegistryParity(router: { methods(): string[] }, reg: ControlSpecRegistry = defaultRegistry): void {
  assertRegistryMatchesRouterMethods(reg, router.methods());
}

