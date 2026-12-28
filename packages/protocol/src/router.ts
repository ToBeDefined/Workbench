import { z } from 'zod';
import { ERROR_CODES, makeDomainError, toDomainError } from '@wb/contracts/errors';
import { callerHasScope, type CallerScope } from '@wb/contracts/policy';
import { toRpcError, type RpcErrorObject } from '@wb/contracts/wire';
import type { ControlMethodSpec, ControlRouteContext } from '@wb/contracts/control/core';

export interface RpcRequestContext {
  callerScope?: CallerScope;
  connectionId?: string;
  signal?: AbortSignal;
  [key: string]: unknown;
}

export type RpcHandler<TReq = unknown, TRes = unknown> = (req: TReq, ctx: RpcRequestContext) => TRes | Promise<TRes>;

interface RegistryEntry {
  spec: ControlMethodSpec;
  handler: RpcHandler;
}

export interface RpcRouterOptions {
  defaultCallerScope?: CallerScope;
}

export interface RpcSuccessResponse {
  jsonrpc: '2.0';
  id: string | number | null;
  result: unknown;
}

export interface RpcFailureResponse {
  jsonrpc: '2.0';
  id: string | number | null;
  error: RpcErrorObject;
}

export type RpcResponseObject = RpcSuccessResponse | RpcFailureResponse;

export class RpcRouter {
  private readonly entries = new Map<string, RegistryEntry>();
  private readonly defaultCallerScope?: CallerScope;

  constructor(opts?: RpcRouterOptions) {
    if (opts?.defaultCallerScope) this.defaultCallerScope = opts.defaultCallerScope;
  }

  register(spec: ControlMethodSpec, handler: RpcHandler): void {
    if (!spec || typeof spec.name !== 'string' || !spec.name) throw new Error('spec.name required');
    if (this.entries.has(spec.name)) throw new Error(`Duplicate RPC method registration: ${spec.name}`);
    this.entries.set(spec.name, { spec, handler: handler as RpcHandler });
  }

  methods(): string[] {
    return [...this.entries.keys()].sort();
  }

  has(method: string): boolean {
    return this.entries.has(method);
  }

  getSpec(method: string): ControlMethodSpec | undefined {
    return this.entries.get(method)?.spec;
  }

  private resolveCallerScope(ctx?: RpcRequestContext): CallerScope | undefined {
    return ctx?.callerScope ?? this.defaultCallerScope;
  }

  private checkScope(spec: ControlMethodSpec, ctx?: RpcRequestContext): void {
    const scope = this.resolveCallerScope(ctx);
    if (!scope) {
      throw makeDomainError(ERROR_CODES.POLICY_DENIED, `missing caller scope for method ${spec.name}`, { reasonCode: 'missing_caller_scope' });
    }
    if (!callerHasScope(scope, spec.requiredScope)) {
      throw makeDomainError(ERROR_CODES.POLICY_DENIED, `caller lacks required scope '${spec.requiredScope}' for ${spec.name}`, {
        reasonCode: 'insufficient_scope',
        details: { requiredScope: spec.requiredScope },
      });
    }
  }

  async dispatch<T = unknown>(method: string, params: unknown, ctx?: RpcRequestContext): Promise<T> {
    const entry = this.entries.get(method);
    if (!entry) {
      throw makeDomainError(ERROR_CODES.METHOD_NOT_FOUND, `unknown method '${method}'`, { reasonCode: 'method_not_found' });
    }
    this.checkScope(entry.spec, ctx);

    let parsedReq: unknown;
    try {
      parsedReq = entry.spec.request.parse(params === undefined ? {} : params);
    } catch (err) {
      if (err instanceof z.ZodError) {
        throw makeDomainError(ERROR_CODES.INVALID_PARAMS, 'invalid request params', {
          reasonCode: 'zod_validation_failed',
          details: { issues: err.issues.slice(0, 5).map((i: { path: ReadonlyArray<PropertyKey>; message: string }) => `${i.path.join('.') || '<root>'}: ${i.message}`) },
        });
      }
      throw err;
    }

    const handlerCtx: ControlRouteContext = {
      callerScope: this.resolveCallerScope(ctx)!,
      ...(ctx ?? {}),
    };
    const result = await entry.spec ? (entry.handler as RpcHandler)(parsedReq, handlerCtx as unknown as RpcRequestContext) : undefined;

    // Subscription results are AsyncIterable: validate each item lazily in subscribe()
    if (entry.spec.kind === 'subscription' || isAsyncIterable(result)) {
      return result as T;
    }

    try {
      return entry.spec.response.parse(result) as T;
    } catch (err) {
      throw makeDomainError(ERROR_CODES.INTERNAL_ERROR, `handler response failed response schema for ${method}`, {
        reasonCode: 'response_schema_mismatch',
        details: { message: toDomainError(err).message },
      });
    }
  }

  async *subscribe<T = unknown>(method: string, params: unknown, ctx?: RpcRequestContext): AsyncIterable<T> {
    const result = await this.dispatch<AsyncIterable<unknown> | unknown>(method, params, ctx);
    if (!isAsyncIterable(result)) {
      throw makeDomainError(ERROR_CODES.INVALID_PARAMS, `method ${method} is not a subscription/AsyncIterable`, { reasonCode: 'not_a_subscription' });
    }
    const spec = this.entries.get(method)!.spec;
    for await (const item of result as AsyncIterable<unknown>) {
      yield spec.response.parse(item) as T;
    }
  }

  async handleRequest(
    id: string | number | null,
    method: string,
    params: unknown,
    ctx?: RpcRequestContext
  ): Promise<RpcResponseObject | AsyncIterable<unknown>> {
    const entry = this.entries.get(method);
    if (!entry) {
      const errObj = toRpcError(makeDomainError(ERROR_CODES.METHOD_NOT_FOUND, `unknown method '${method}'`));
      return { jsonrpc: '2.0', id, error: errObj };
    }

    try {
      this.checkScope(entry.spec, ctx);
    } catch (err) {
      return { jsonrpc: '2.0', id, error: toRpcError(err) };
    }

    const parsed = entry.spec.request.safeParse(params === undefined ? {} : params);
    if (!parsed.success) {
      const errObj = toRpcError(
        makeDomainError(ERROR_CODES.INVALID_PARAMS, 'invalid request params', {
          reasonCode: 'zod_validation_failed',
          details: { issues: parsed.error.issues.slice(0, 5).map((i: { path: ReadonlyArray<PropertyKey>; message: string }) => `${i.path.join('.') || '<root>'}: ${i.message}`) },
        })
      );
      errObj.code = -32602;
      return { jsonrpc: '2.0', id, error: errObj };
    }

    try {
      const handlerCtx: ControlRouteContext = {
        callerScope: this.resolveCallerScope(ctx)!,
        ...(ctx ?? {}),
      };
      const result = await (entry.handler as RpcHandler)(parsed.data, handlerCtx as unknown as RpcRequestContext);

      if (isAsyncIterable(result)) {
        return result;
      }
      const parsedRes = entry.spec.response.safeParse(result);
      if (!parsedRes.success) {
        return {
          jsonrpc: '2.0',
          id,
          error: toRpcError(
            makeDomainError(ERROR_CODES.INTERNAL_ERROR, `response schema mismatch for ${method}`, { reasonCode: 'response_schema_mismatch' })
          ),
        };
      }
      return { jsonrpc: '2.0', id, result: parsedRes.data };
    } catch (err) {
      return { jsonrpc: '2.0', id, error: toRpcError(err) };
    }
  }
}

export function isAsyncIterable(v: unknown): v is AsyncIterable<unknown> {
  return !!v && typeof v === 'object' && typeof (v as AsyncIterable<unknown>)[Symbol.asyncIterator] === 'function';
}
