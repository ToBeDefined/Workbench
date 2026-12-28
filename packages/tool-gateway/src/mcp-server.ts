import type { Readable, Writable } from 'node:stream';
import { Server } from '@modelcontextprotocol/sdk/server/index.js';
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import { ListToolsRequestSchema, CallToolRequestSchema, type Tool, type CallToolResult } from '@modelcontextprotocol/sdk/types.js';
import type { CallerScope } from '@wb/contracts/policy';
import {
  ShimClient,
  toMcpCallToolResult,
  toMcpToolDescriptor,
  type McpToolDescriptor,
  type ToolRegistryBridgePort,
  type ToolResultLikeLocal,
} from './shim-protocol.js';

export interface McpBridgeCallResult {
  content: Array<Record<string, unknown>>;
  isError?: boolean;
}

export interface WorkbenchMcpServerOptions {
  registry?: ToolRegistryBridgePort;
  callerScope?: CallerScope & { grants?: readonly string[] };
  role?: string;
  filter?: unknown;
  shimClient?: ShimClient;
  callBridge?: (
    name: string,
    args: Record<string, unknown>,
    opts: { signal: AbortSignal; onProgress?: (p: string | Record<string, unknown>) => void },
  ) => Promise<McpBridgeCallResult | ToolResultLikeLocal>;
  name?: string;
  version?: string;
  defaultTimeoutMs?: number;
}

function normalizeToMcpCallResult(v: ToolResultLikeLocal | McpBridgeCallResult): CallToolResult {
  if (v && Array.isArray(v.content)) {
    // If blocks already look like MCP content blocks (text/image/audio), pass through cleanly
    const hasNonTextMcp = v.content.some((b) => b && typeof b === 'object' && (b as { type?: string }).type && (b as { type: string }).type !== 'text');
    if (hasNonTextMcp || v.content.every((b) => b && typeof (b as { type?: unknown }).type === 'string')) {
      const blocks = v.content.map((b) => {
        const rec = b as Record<string, unknown>;
        if (rec.type === 'text') return { type: 'text' as const, text: String(rec.text ?? '') };
        if (rec.type === 'image' && typeof rec.data === 'string') return { type: 'image' as const, data: rec.data, mimeType: String(rec.mimeType ?? 'image/png') };
        if (rec.type === 'resource' && typeof rec.uri === 'string') {
          return { type: 'text' as const, text: String(rec.text ?? rec.uri) };
        }
        return { type: 'text' as const, text: String(rec.text ?? '') };
      });
      return {
        content: blocks.length > 0 ? blocks : [{ type: 'text' as const, text: '' }],
        isError: v.isError === true,
      } as CallToolResult;
    }
  }
  const r = toMcpCallToolResult(v as ToolResultLikeLocal);
  return r as unknown as CallToolResult;
}

/**
 * Official MCP stdio Server (@modelcontextprotocol/sdk Server + StdioServerTransport)
 * exposing ToolRegistry tools (catalog = registry.listForRole) and routing tools/call through
 * shimClient (with scoped token over UDS), callBridge or local registry.execute.
 */
export function createWorkbenchMcpServer(options: WorkbenchMcpServerOptions = {}): Server {
  const server = new Server(
    { name: options.name ?? 'workbench-tool-gateway', version: options.version ?? '0.1.0' },
    {
      capabilities: { tools: { listChanged: false } },
      instructions: 'Workbench static tool catalog for the current role/scope; permissions are enforced on every tools/call execution.',
    },
  );

  server.setRequestHandler(ListToolsRequestSchema, async () => {
    const items: McpToolDescriptor[] = options.shimClient
      ? await options.shimClient.listTools(options.defaultTimeoutMs ?? 10_000)
      : options.registry
        ? options.registry.listForRole(options.filter, options.role).map(toMcpToolDescriptor)
        : [];
    return {
      tools: items.map((t) => ({
        name: t.name,
        description: t.description,
        inputSchema: t.inputSchema as Tool['inputSchema'],
        ...(t.annotations !== undefined ? { annotations: t.annotations as Tool['annotations'] } : {}),
      })),
    };
  });

  server.setRequestHandler(CallToolRequestSchema, async (req, extra) => {
    const name = req.params.name;
    const args = (req.params.arguments ?? {}) as Record<string, unknown>;
    const timeoutMs = options.defaultTimeoutMs ?? 30_000;

    const timeoutController = new AbortController();
    const timer = setTimeout(() => timeoutController.abort(new Error(`MCP tools/call timeout after ${timeoutMs}ms`)), timeoutMs);
    timer.unref?.();
    const signal = extra.signal ? AbortSignal.any([extra.signal, timeoutController.signal]) : timeoutController.signal;

    const progressToken = req.params._meta?.progressToken;
    const onProgress = (p: string | Record<string, unknown>) => {
      if (progressToken === undefined) return;
      try {
        void extra.sendNotification({
          method: 'notifications/progress',
          params: {
            progressToken,
            progress: 0,
            message: typeof p === 'string' ? p : JSON.stringify(p),
          },
        }).catch(() => {});
      } catch {}
    };

    try {
      if (signal.aborted) {
        return { content: [{ type: 'text', text: 'Tool call cancelled before execution' }], isError: true } as CallToolResult;
      }

      if (options.shimClient) {
        const res = await options.shimClient.callTool(name, args, { signal, timeoutMs, ...(progressToken !== undefined ? { onProgress: (p) => onProgress(p as Record<string, unknown>) } : {}) });
        return normalizeToMcpCallResult(res);
      }
      if (options.callBridge) {
        const res = await options.callBridge(name, args, { signal, ...(progressToken !== undefined ? { onProgress } : {}) });
        return normalizeToMcpCallResult(res);
      }
      if (options.registry) {
        if (!options.callerScope) {
          return { content: [{ type: 'text', text: 'FORBIDDEN: callerScope must be provided for direct MCP registry execution' }], isError: true } as CallToolResult;
        }
        const result = await options.registry.execute(name, args, {
          callerScope: options.callerScope,
          signal,
          reportProgress: onProgress,
        });
        return normalizeToMcpCallResult(result);
      }
      return { content: [{ type: 'text', text: 'MCP server has no registry, shimClient or callBridge configured' }], isError: true } as CallToolResult;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      return { content: [{ type: 'text', text: msg.slice(0, 1_000) }], isError: true } as CallToolResult;
    } finally {
      clearTimeout(timer);
    }
  });

  return server;
}

export interface StartedMcpStdioServer {
  server: Server;
  transport: StdioServerTransport;
  close(): Promise<void>;
}

export async function startMcpStdioServer(
  options: WorkbenchMcpServerOptions & { stdin?: Readable; stdout?: Writable } = {},
): Promise<StartedMcpStdioServer> {
  const server = createWorkbenchMcpServer(options);
  const transport = new StdioServerTransport(options.stdin, options.stdout);
  await server.connect(transport);
  return {
    server,
    transport,
    close: async () => {
      try { await server.close(); } catch {}
      try { await transport.close(); } catch {}
    },
  };
}

export const createMcpToolServer = createWorkbenchMcpServer;
