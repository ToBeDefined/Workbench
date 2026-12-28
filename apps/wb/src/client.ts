import os from 'node:os';
import path from 'node:path';
import { UdsClient, RpcRemoteError } from '@wb/protocol/uds-client';
import { DaemonUnreachableError, type WbRpcClientLike } from './cli-kit.js';

export interface ClientPathOptions {
  socketPath?: string;
  workbenchHome?: string;
  env?: NodeJS.ProcessEnv;
}

export function resolveWorkbenchHome(opts: ClientPathOptions = {}): string {
  const env = opts.env ?? process.env;
  return path.resolve(opts.workbenchHome ?? env.WORKBENCH_HOME ?? path.join(os.homedir(), '.workbench'));
}

export function resolveSocketPath(opts: ClientPathOptions = {}): string {
  const env = opts.env ?? process.env;
  if (opts.socketPath) return path.resolve(opts.socketPath);
  if (env.WORKBENCH_SOCKET_PATH) return path.resolve(env.WORKBENCH_SOCKET_PATH);
  return path.join(resolveWorkbenchHome(opts), 'd.sock');
}

export class WbClient implements WbRpcClientLike {
  private readonly uds: UdsClient;
  readonly socketPath: string;

  constructor(uds: UdsClient, socketPath: string) {
    this.uds = uds;
    this.socketPath = socketPath;
  }

  static async connect(opts: { socketPath: string; connectTimeoutMs?: number; requestTimeoutMs?: number }): Promise<WbClient> {
    const uds = new UdsClient({
      socketPath: opts.socketPath,
      requestTimeoutMs: opts.requestTimeoutMs ?? 15_000,
    });
    try {
      await uds.connect(opts.connectTimeoutMs ?? 3_000);
    } catch (err) {
      try { await uds.close(); } catch {}
      throw new DaemonUnreachableError(
        `cannot connect to workbenchd socket ${opts.socketPath}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
    return new WbClient(uds, opts.socketPath);
  }

  get isConnected(): boolean {
    return this.uds.isConnected;
  }

  get rawUds(): UdsClient {
    return this.uds;
  }

  async request<T = unknown>(method: string, params?: unknown, opts?: { timeoutMs?: number }): Promise<T> {
    try {
      return await this.uds.request<T>(method, params, { timeoutMs: opts?.timeoutMs ?? 15_000 });
    } catch (err) {
      throw normalizeClientError(err, method);
    }
  }

  async subscribe<T = unknown>(
    method: string,
    params: unknown,
    onEvent: (ev: T) => void,
    opts?: { timeoutMs?: number },
  ): Promise<{ subscriptionId: string; unsubscribe(): Promise<void> }> {
    try {
      return await this.uds.subscribe<T>(method, params, onEvent, { timeoutMs: opts?.timeoutMs ?? 10_000 });
    } catch (err) {
      throw normalizeClientError(err, method);
    }
  }

  async close(): Promise<void> {
    try { await this.uds.close(); } catch {}
  }
}

export function normalizeClientError(err: unknown, method?: string): Error {
  if (err instanceof RpcRemoteError) return err;
  if (err instanceof DaemonUnreachableError) return err;
  if (err && typeof err === 'object') {
    const code = (err as { code?: unknown }).code;
    const msg = (err as { message?: unknown }).message;
    if (code === 'INFRA_ERROR' || code === 'ECONNREFUSED' || code === 'ENOENT' || code === 'EPIPE') {
      return new DaemonUnreachableError(`UDS transport error during ${method ?? 'rpc'}: ${String(msg ?? code)}`);
    }
    if (code === 'TIMEOUT') {
      return new DaemonUnreachableError(`RPC timeout during ${method ?? 'request'}: ${String(msg ?? 'timeout')}`);
    }
    if (code === 'CANCELLED') {
      return new DaemonUnreachableError(`request cancelled: ${String(msg ?? 'cancelled')}`);
    }
  }
  if (err instanceof Error) return err;
  return new Error(String(err));
}

export { RpcRemoteError };
