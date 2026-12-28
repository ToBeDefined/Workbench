import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  WORKBENCH_ACP_SERVER_NAME,
  buildAcpMcpServers,
  buildAcpMcpServersForSession,
  redactMcpServersForPreview,
} from '../src/mcp-inject.js';

const RAW_SECRET_TOKEN = 'wbtok_top_secret_raw_value_should_never_appear_999';

describe('buildAcpMcpServers capability filtering and conflict handling', () => {
  it('injects workbench_ctx stdio shim with absolute command and token FILE env only (never token in argv)', () => {
    const r = buildAcpMcpServers({
      workbenchShim: {
        entryScript: '/tmp/wb-shim.mjs',
        tokenFile: '/tmp/token0600.path',
        socketPath: '/tmp/core.sock',
      },
      agentMcpCapabilities: { http: true },
    });
    expect(r.omitted).toEqual([]);
    expect(r.servers).toHaveLength(1);
    const s = r.servers[0] as unknown as Record<string, unknown>;
    expect(s.name).toBe(WORKBENCH_ACP_SERVER_NAME);
    expect(s.name).toBe('workbench_ctx');
    expect(path.isAbsolute(s.command as string)).toBe(true);
    expect(s.args).toContain('/tmp/wb-shim.mjs');
    const envArr = s.env as Array<{ name: string; value: string }>;
    expect(envArr).toEqual(expect.arrayContaining([
      { name: 'WB_MCP_TOKEN_FILE', value: '/tmp/token0600.path' },
      { name: 'WB_MCP_UDS_SOCKET', value: '/tmp/core.sock' },
    ]));
    expect(JSON.stringify(s.args)).not.toContain('token0600'); // only path env, never in argv
    expect(JSON.stringify(r)).not.toContain(RAW_SECRET_TOKEN);
  });

  it('filters http servers when mcpCapabilities.http !== true and always keeps stdio with omitted reasons', () => {
    const userServers = [
      { name: 'user_stdio', command: 'node', args: ['server.js'], env: { USER_VAR: 'ok' } },
      { name: 'user_http', type: 'http', url: 'http://127.0.0.1:8080/mcp', headers: { Authorization: 'Bearer secret-bearer-123' } },
      { name: 'user_http_2', url: 'http://127.0.0.1:8081/mcp' }, // inferred http via url without command
    ];
    const r = buildAcpMcpServers({
      workbenchShim: { entryScript: '/tmp/shim.mjs', tokenFile: '/tmp/t' },
      userServers,
      agentMcpCapabilities: { http: false, stdio: true },
    });
    const names = r.servers.map((s) => s.name).sort();
    expect(names).toEqual(['user_stdio', 'workbench_ctx'].sort());
    expect(r.omitted).toEqual(expect.arrayContaining([
      { name: 'user_http', reason: 'http_transport_not_advertised' },
      { name: 'user_http_2', reason: 'http_transport_not_advertised' },
    ]));
    // Also when agentMcpCapabilities omitted entirely http is dropped
    const r2 = buildAcpMcpServers({ userServers });
    expect(r2.servers.map((s) => s.name)).toEqual(['user_stdio']);
    expect(r2.omitted).toHaveLength(2);

    // When http === true http server included in ACP wire shape
    const r3 = buildAcpMcpServers({ userServers, agentMcpCapabilities: { http: true } });
    const httpS = r3.servers.find((s) => s.name === 'user_http') as unknown as Record<string, unknown>;
    expect(httpS).toMatchObject({ type: 'http', url: 'http://127.0.0.1:8080/mcp' });
    expect(httpS.headers).toEqual([{ name: 'Authorization', value: 'Bearer secret-bearer-123' }]);
  });

  it('handles name collisions without silently overwriting user server and dedups external duplicates with report', () => {
    const userServers = [
      { name: 'workbench_ctx', command: '/bin/true', args: ['USER_ARG'] },
      { name: 'ext_a', command: '/bin/true' },
      { name: 'ext_a', command: '/bin/false' },
    ];
    const r = buildAcpMcpServers({
      workbenchShim: { entryScript: '/tmp/shim.mjs' },
      userServers,
      agentMcpCapabilities: {},
    });
    expect(r.servers.map((s) => s.name).sort()).toEqual(['ext_a', 'workbench_ctx'].sort());
    const builtin = r.servers.find((s) => s.name === 'workbench_ctx')!;
    // Built-in was NOT overwritten by user's 'workbench_ctx' (and user's conflicting entry explicitly reported, not silent)
    expect((builtin as unknown as { args: string[] }).args).not.toContain('USER_ARG');
    expect(r.omitted).toEqual(expect.arrayContaining([
      { name: 'workbench_ctx', reason: 'builtin_name_reserved_collision' },
      { name: 'ext_a', reason: 'duplicate_external_server_name' },
    ]));
  });

  it('supports policy hook allowing or denying servers with explicit omitted reason', () => {
    const r = buildAcpMcpServers({
      workbenchShim: { entryScript: '/tmp/shim.mjs' },
      userServers: [{ name: 'blocked_srv', command: '/bin/true' }],
      policy: (srv) => srv.name !== 'blocked_srv',
    });
    expect(r.servers.map((s) => s.name)).toEqual(['workbench_ctx']);
    expect(r.omitted).toEqual([{ name: 'blocked_srv', reason: expect.stringContaining('policy_denied') }]);
  });

  it('redacts all env and header values and URL query values in preview and never mutates original', () => {
    const secretEnvVal = 'sk-live-super-secret-env-value-123456';
    const secretHeaderVal = 'glpat-gitlabtoken99999999';
    const r = buildAcpMcpServers({
      userServers: [
        { name: 's_stdio', command: '/bin/true', env: [{ name: 'OPENAI_API_KEY', value: secretEnvVal }] },
        { name: 's_http', type: 'http', url: 'https://example.invalid/mcp?api_key=querysecret123', headers: [{ name: 'PRIVATE-TOKEN', value: secretHeaderVal }] },
      ],
      agentMcpCapabilities: { http: true },
    });
    const preview = redactMcpServersForPreview(r.servers);
    const pStr = JSON.stringify(preview);
    expect(pStr).not.toContain(secretEnvVal);
    expect(pStr).not.toContain(secretHeaderVal);
    expect(pStr).not.toContain('querysecret123');
    expect(pStr).toContain('<redacted>');
    // Originals unchanged
    expect(JSON.stringify(r.servers)).toContain(secretEnvVal);
    expect(JSON.stringify(r.servers)).toContain(secretHeaderVal);
  });

  it('rebuilds complete fresh list on every session/load without relying on server memory and spawns zero processes', async () => {
    const input = {
      workbenchShim: { entryScript: '/tmp/shim.mjs', tokenFile: '/tmp/t0600' },
      userServers: [{ name: 'external_u', command: '/bin/true' }],
      agentMcpCapabilities: { http: false },
    };
    const first = buildAcpMcpServersForSession('session/load', input);
    // Mutate first result deeply
    (first.servers[0] as unknown as { args: string[] }).args.push('MUTATED');

    const second = buildAcpMcpServersForSession('session/load', input);
    expect(second.servers).toHaveLength(2);
    expect(JSON.stringify(second.servers)).not.toContain('MUTATED');
    expect(second.servers.map((s) => s.name)).toEqual(first.servers.map((s) => s.name));

    // Static source check: module contains no child_process spawn calls at all
    const src = fs.readFileSync(path.resolve(process.cwd(), 'packages/runtime-acp/src/mcp-inject.ts'), 'utf8');
    expect(src).not.toContain('child_process');
  });
});
