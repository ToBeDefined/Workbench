import fs from 'node:fs';
import path from 'node:path';
import type { McpServer } from '@agentclientprotocol/sdk';
import type { PolicyRequest } from '@wb/contracts/policy';

export const WORKBENCH_ACP_SERVER_NAME = 'workbench_ctx';

export interface WorkbenchShimMcpOptions {
  /** Absolute or PATH-resolvable runtime binary (defaults to process.execPath which is absolute). */
  command?: string;
  args?: string[];
  /** Path to standalone shim .mjs entry script (appended to args when command runs script). */
  entryScript?: string;
  shimScriptPath?: string;
  /** 0600 token file path passed via env WB_MCP_TOKEN_FILE (raw token NEVER passed in argv/env). */
  tokenFile?: string;
  tokenFilePath?: string;
  tokenFileEnvName?: string;
  socketPath?: string;
  env?: Record<string, string> | Array<{ name: string; value: string }>;
  serverName?: string;
}

export type UserMcpServerLike = Record<string, unknown> & {
  name: string;
  type?: string;
  command?: string;
  args?: string[];
  env?: Record<string, string> | Array<{ name: string; value: string }>;
  url?: string;
  headers?: Record<string, string> | Array<{ name: string; value: string }>;
};

export type AcpMcpPolicyHook =
  | ((server: McpServer) => boolean | { allowed: boolean; reason?: string })
  | { allowServer?: (server: McpServer) => boolean; evaluate?: (req: Partial<PolicyRequest> & { toolName?: string }) => { decision: string; reasonCode?: string } }
  | undefined;

export interface BuildAcpMcpServersInput {
  workbenchShim?: WorkbenchShimMcpOptions | null;
  userServers?: readonly UserMcpServerLike[] | readonly McpServer[];
  agentMcpCapabilities?: { http?: boolean; sse?: boolean; stdio?: boolean } | null;
  policy?: AcpMcpPolicyHook;
  builtInServerName?: string;
}

export interface BuildAcpMcpServersResult {
  servers: McpServer[];
  omitted: Array<{ name: string; reason: string }>;
}

export function resolveAbsoluteProgram(command: string): string {
  if (path.isAbsolute(command)) {
    try { return fs.realpathSync.native(command); } catch { return path.resolve(command); }
  }
  const pathEnv = process.env.PATH ?? '';
  for (const dir of pathEnv.split(path.delimiter)) {
    if (!dir) continue;
    const cand = path.join(dir, command);
    try {
      fs.accessSync(cand, fs.constants.X_OK);
      try { return fs.realpathSync.native(cand); } catch { return cand; }
    } catch {
      // continue
    }
  }
  return path.resolve(command);
}

function kvToArray(kv: Record<string, string> | Array<{ name: string; value: string }> | undefined): Array<{ name: string; value: string }> {
  if (!kv) return [];
  if (Array.isArray(kv)) {
    return kv
      .filter((e) => e && typeof e.name === 'string')
      .map((e) => ({ name: e.name, value: String(e.value ?? '') }))
      .sort((a, b) => a.name.localeCompare(b.name));
  }
  return Object.entries(kv)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, value]) => ({ name, value: String(value) }));
}

function mergeEnv(base: Array<{ name: string; value: string }>, overrides: Array<{ name: string; value: string }>): Array<{ name: string; value: string }> {
  const map = new Map<string, string>();
  for (const e of base) map.set(e.name, e.value);
  for (const e of overrides) map.set(e.name, e.value);
  return [...map.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([name, value]) => ({ name, value }));
}

function isHttpLike(raw: Record<string, unknown>): boolean {
  return raw.type === 'http' || (typeof raw.url === 'string' && typeof raw.command !== 'string' && raw.type !== 'sse');
}

function isSseLike(raw: Record<string, unknown>): boolean {
  return raw.type === 'sse';
}

function normalizeUserServer(raw: Record<string, unknown>): { server?: McpServer; http?: boolean; sse?: boolean } {
  const name = String(raw.name ?? '');
  if (isHttpLike(raw)) {
    const headers = kvToArray(raw.headers as Record<string, string> | Array<{ name: string; value: string }> | undefined);
    const httpObj = { type: 'http' as const, name, url: String(raw.url ?? ''), headers };
    return { server: httpObj as unknown as McpServer, http: true };
  }
  if (isSseLike(raw)) {
    const headers = kvToArray(raw.headers as Record<string, string> | Array<{ name: string; value: string }> | undefined);
    const sseObj = { type: 'sse' as const, name, url: String(raw.url ?? ''), headers };
    return { server: sseObj as unknown as McpServer, sse: true };
  }
  const env = kvToArray(raw.env as Record<string, string> | Array<{ name: string; value: string }> | undefined);
  const command = resolveAbsoluteProgram(String(raw.command ?? ''));
  const args = Array.isArray(raw.args) ? (raw.args as unknown[]).map((a) => String(a)) : [];
  const stdioObj = { name, command, args, env };
  return { server: stdioObj as unknown as McpServer };
}

function runPolicyCheck(policy: AcpMcpPolicyHook, server: McpServer): { allowed: boolean; reason: string } {
  if (!policy) return { allowed: true, reason: 'no_policy' };
  try {
    if (typeof policy === 'function') {
      const r = policy(server);
      if (typeof r === 'boolean') return { allowed: r, reason: r ? 'policy_allowed' : 'policy_denied' };
      return { allowed: r.allowed, reason: r.reason ?? (r.allowed ? 'policy_allowed' : 'policy_denied') };
    }
    if (typeof policy.allowServer === 'function') {
      const ok = policy.allowServer(server);
      return { allowed: ok, reason: ok ? 'policy_allowed' : 'policy_denied' };
    }
    if (typeof policy.evaluate === 'function') {
      const d = policy.evaluate({ toolKind: 'mcp_connect', toolName: server.name });
      return { allowed: d.decision === 'allow', reason: d.reasonCode ?? `policy_${d.decision}` };
    }
  } catch {
    return { allowed: false, reason: 'policy_evaluation_error_fail_closed' };
  }
  return { allowed: true, reason: 'policy_default' };
}

/**
 * Pure construction of ACP mcpServers list. Starts ZERO processes. Deterministic and stateless so every
 * session/new, session/load, session/resume, session/fork rebuilds the complete list from scratch.
 */
export function buildAcpMcpServers(input: BuildAcpMcpServersInput): BuildAcpMcpServersResult {
  const servers: McpServer[] = [];
  const omitted: Array<{ name: string; reason: string }> = [];
  const seenNames = new Set<string>();
  const builtInName = input.builtInServerName ?? WORKBENCH_ACP_SERVER_NAME;

  const pushCandidate = (server: McpServer, kind: 'builtin' | 'user'): boolean => {
    if (seenNames.has(server.name)) {
      omitted.push({
        name: server.name,
        reason: kind === 'user' && server.name === builtInName ? 'builtin_name_reserved_collision' : 'duplicate_external_server_name',
      });
      return false;
    }
    const pol = runPolicyCheck(input.policy, server);
    if (!pol.allowed) {
      omitted.push({ name: server.name, reason: `policy_denied:${pol.reason}` });
      return false;
    }
    seenNames.add(server.name);
    servers.push(server);
    return true;
  };

  if (input.workbenchShim) {
    const shim = input.workbenchShim;
    const scriptPath = shim.entryScript ?? shim.shimScriptPath;
    const baseCmd = shim.command ?? process.execPath;
    const command = resolveAbsoluteProgram(baseCmd);
    const args = [...(shim.args ?? (scriptPath ? [scriptPath] : []))];

    // Token passed ONLY by file path env var — never raw token in argv or env
    const tokenFile = shim.tokenFile ?? shim.tokenFilePath;
    const tokenEnvName = shim.tokenFileEnvName ?? 'WB_MCP_TOKEN_FILE';
    const extraEnv: Array<{ name: string; value: string }> = [];
    if (tokenFile) extraEnv.push({ name: tokenEnvName, value: tokenFile });
    if (shim.socketPath) extraEnv.push({ name: 'WB_MCP_UDS_SOCKET', value: shim.socketPath });
    const env = mergeEnv(kvToArray(shim.env), extraEnv);

    const builtinObj = { name: shim.serverName ?? builtInName, command, args, env };
    pushCandidate(builtinObj as unknown as McpServer, 'builtin');
  }

  for (const raw of input.userServers ?? []) {
    const r = raw as unknown as Record<string, unknown>;
    const name = typeof r.name === 'string' ? r.name : String(r.name ?? 'unnamed');
    const norm = normalizeUserServer(r);
    if (!norm.server) {
      omitted.push({ name, reason: 'invalid_server_spec' });
      continue;
    }
    if (norm.http && input.agentMcpCapabilities?.http !== true) {
      omitted.push({ name, reason: 'http_transport_not_advertised' });
      continue;
    }
    if (norm.sse && input.agentMcpCapabilities?.sse !== true) {
      omitted.push({ name, reason: 'sse_transport_not_advertised' });
      continue;
    }
    pushCandidate(norm.server, 'user');
  }

  return { servers, omitted };
}

export function buildAcpMcpServersForSession(method: 'session/new' | 'session/load' | 'session/resume' | 'session/fork', input: BuildAcpMcpServersInput): BuildAcpMcpServersResult {
  void method;
  return buildAcpMcpServers(input);
}

/**
 * Deep-redacted preview for RuntimeEvent / logs: ALL env values and header values and URL query values
 * are masked as '<redacted>' — original objects are never mutated.
 */
export function redactMcpServersForPreview(servers: readonly McpServer[]): Array<Record<string, unknown>> {
  return servers.map((s) => {
    const rec = s as unknown as Record<string, unknown>;
    const out: Record<string, unknown> = { ...rec };
    if (Array.isArray(rec.env)) {
      out.env = (rec.env as Array<{ name?: unknown }>).map((e) => ({ name: String(e?.name ?? ''), value: '<redacted>' }));
    }
    if (Array.isArray(rec.headers)) {
      out.headers = (rec.headers as Array<{ name?: unknown }>).map((h) => ({ name: String(h?.name ?? ''), value: '<redacted>' }));
    }
    if (typeof rec.url === 'string') {
      try {
        const u = new URL(rec.url);
        for (const k of u.searchParams.keys()) u.searchParams.set(k, '<redacted>');
        out.url = u.toString();
      } catch {
        out.url = '<redacted-url>';
      }
    }
    return out;
  });
}

export const redactAcpMcpServersForLogging = redactMcpServersForPreview;
