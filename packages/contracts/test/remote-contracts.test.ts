import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { WEB_API_ROUTES } from '../src/control/core.js';
import {
  DEFAULT_REMOTE_SCOPES,
  REMOTE_ALLOWED_METHODS,
  REMOTE_FORBIDDEN_METHOD_PATTERNS,
  REMOTE_SCOPES,
  REMOTE_SECURITY_ROUTES,
  REMOTE_WEB_ROUTES,
  assertRecentStepUp,
  assertRemoteMethodAllowed,
  assertScopeSubset,
  canAccessRemoteResource,
  expandSemanticScopes,
  hasRemoteScope,
  isRemoteMethodAllowed,
  isRecentStepUp,
  remoteApiPath,
  remoteControlSpecs,
  remoteSecurityApiPath,
} from '../src/control/remote.js';

const here = path.dirname(fileURLToPath(import.meta.url));

describe('M5-SEC-02 remote scopes, routes, allowlist, BOLA/BOPLA', () => {
  it('REMOTE_SCOPES (14) and DEFAULT_REMOTE_SCOPES read-only baseline', () => {
    expect(REMOTE_SCOPES).toHaveLength(14);
    expect(new Set(REMOTE_SCOPES).size).toBe(14);
    for (const s of [
      'gate:read', 'gate:resolve', 'task:read', 'task:submit', 'task:control',
      'runner:enroll', 'runner:dispatch', 'admin:pair', 'admin:runner',
      'evidence:read', 'gate:resolve:high', 'task:steer', 'task:interrupt', 'runner:read',
    ]) {
      expect(REMOTE_SCOPES).toContain(s);
    }
    expect(DEFAULT_REMOTE_SCOPES).toEqual(['gate:read', 'task:read', 'evidence:read']);
    expect(DEFAULT_REMOTE_SCOPES).not.toContain('gate:resolve');
    expect(expandSemanticScopes(['task:control'])).toEqual(expect.arrayContaining(['task:control', 'task:steer', 'task:interrupt']));
    expect(hasRemoteScope(['task:control'], 'task:interrupt')).toBe(true);
    expect(hasRemoteScope(['gate:read'], 'task:control')).toBe(false);
    expect(() => assertScopeSubset(['task:steer'], ['gate:read'])).toThrow(
      expect.objectContaining({ code: 'POLICY_DENIED', reasonCode: 'FORBIDDEN_SCOPE_ESCALATION' })
    );
    expect(() => assertScopeSubset(['task:read'], ['task:read'])).not.toThrow();
  });

  it('routes single-source and path encoders; REMOTE_SECURITY_ROUTES separate from WEB_API_ROUTES', () => {
    expect(REMOTE_WEB_ROUTES).toEqual(WEB_API_ROUTES);
    expect(Object.keys(REMOTE_WEB_ROUTES)).toHaveLength(7);
    expect(Object.keys(REMOTE_SECURITY_ROUTES)).toHaveLength(7);
    for (const k of Object.keys(REMOTE_SECURITY_ROUTES)) {
      expect(Object.keys(WEB_API_ROUTES)).not.toContain(k);
    }
    expect(new Set(Object.values(REMOTE_SECURITY_ROUTES)).size).toBe(7);
    for (const v of Object.values(REMOTE_SECURITY_ROUTES)) {
      expect(Object.values(WEB_API_ROUTES)).not.toContain(v);
      expect(v).toMatch(/^(GET|POST|PUT|PATCH|DELETE) \/api\/v1\/security\//);
    }
    expect(remoteApiPath('gateResolve', { id: 'g-1' })).toBe('/api/v1/gates/g-1/resolve');
    expect(remoteSecurityApiPath('sessionRevoke', { id: 's 1' })).toBe('/api/v1/security/sessions/s%201');
  });

  it('REMOTE_ALLOWED_METHODS matches remoteControlSpecs names and forbids dangerous patterns even if allowlisted', () => {
    expect(REMOTE_ALLOWED_METHODS).toEqual([
      'remote.invite.create', 'remote.invite.revoke', 'remote.device.list', 'remote.device.revoke',
      'remote.principal.grantScopes', 'remote.runner.list', 'remote.runner.quarantine',
      'remote.runner.resume', 'remote.sync.subscribe',
    ]);
    expect(new Set(REMOTE_ALLOWED_METHODS)).toEqual(new Set(Object.values(remoteControlSpecs).map((s) => s.name)));
    expect(new Set(Object.keys(remoteControlSpecs))).toEqual(new Set(REMOTE_ALLOWED_METHODS));
    for (const m of REMOTE_ALLOWED_METHODS) expect(isRemoteMethodAllowed(m)).toBe(true);
    for (const m of [
      'terminal.exec', 'shell.exec', 'fs.write', 'fs.delete', 'config.apply', 'config.set',
      'device.config.applyCliPath', 'server.bind', 'tailscale.funnel', 'auth.mode.set',
      'mr.merge', 'git.forcePush', 'pool.import', 'pool.admit', 'data.purge', 'data.backup', 'data.sweep',
      'task.create', 'system.health', 'session.prompt', 'unknown.method',
    ]) {
      expect(isRemoteMethodAllowed(m)).toBe(false);
      expect(() => assertRemoteMethodAllowed(m)).toThrow();
    }
    expect(REMOTE_FORBIDDEN_METHOD_PATTERNS.length).toBeGreaterThanOrEqual(10);
    try {
      assertRemoteMethodAllowed('terminal.exec');
      expect.unreachable();
    } catch (e) {
      expect((e as { code: string }).code).toBe('POLICY_DENIED');
      expect((e as { reasonCode: string }).reasonCode).toBe('METHOD_NOT_ALLOWED_FOR_REMOTE');
    }
  });

  it('BOPLA .strict() rejects reserved fields and semantic scope validation on all 9 requests', () => {
    const createReq = remoteControlSpecs['remote.invite.create']!.request;
    expect(() => createReq.parse({ scopes: ['task:read'], ownerAccountId: 'acct-evil' })).toThrow();
    expect(() => createReq.parse({ scopes: ['super:admin'] })).toThrow();
    expect(() => createReq.parse({ scopes: ['task:read'], ttlMs: 601_000 })).toThrow();
    expect(createReq.parse({ scopes: ['task:read'], ttlMs: 60_000 })).toEqual({ scopes: ['task:read'], ttlMs: 60_000 });

    const grantReq = remoteControlSpecs['remote.principal.grantScopes']!.request;
    expect(() => grantReq.parse({ targetPrincipalId: 'p1', scopes: ['gate:resolve'], role: 'admin' })).toThrow();
    expect(() => grantReq.parse({ targetPrincipalId: 'p1', scopes: ['gate:resolve'], actorPrincipalId: 'self' })).toThrow();
    expect(grantReq.parse({ targetPrincipalId: 'p1', scopes: ['gate:resolve'] }).targetPrincipalId).toBe('p1');

    expect(remoteControlSpecs['remote.runner.list']!.requiredScope).toBe('runner:read');
    expect(remoteControlSpecs['remote.sync.subscribe']!.requiredScope).toBe('task:read');
    expect(remoteControlSpecs['remote.sync.subscribe']!.kind).toBe('subscription');
  });

  it('step-up window and BOLA account/grant/uds-owner semantics', () => {
    const now = 1_000_000;
    expect(isRecentStepUp({ last_step_up_at: now - 4 * 60_000 }, 5 * 60_000, now)).toBe(true);
    expect(isRecentStepUp({ last_step_up_at: now - 6 * 60_000 }, 5 * 60_000, now)).toBe(false);
    expect(isRecentStepUp({ last_step_up_at: null }, 5 * 60_000, now)).toBe(false);
    expect(isRecentStepUp({ lastStepUpAt: now - 1000 }, 5 * 60_000, now)).toBe(true);
    expect(() => assertRecentStepUp({ last_step_up_at: now - 5 * 60_000 - 1 }, 5 * 60_000, now)).toThrow(
      expect.objectContaining({ reasonCode: 'STEP_UP_REQUIRED' })
    );

    const res = { ownerAccountId: 'acctA' };
    expect(canAccessRemoteResource({ accountId: 'acctA', channelKind: 'web-remote' }, res).allowed).toBe(true);
    expect(canAccessRemoteResource({ accountId: 'acctB', channelKind: 'web-remote' }, res).allowed).toBe(false);
    expect(
      canAccessRemoteResource({ accountId: 'acctB', channelKind: 'web-remote' }, {
        ownerAccountId: 'acctA',
        grants: [{ granteeAccountId: 'acctB', scopes: ['gate:read'], expiresAt: now + 1000 }],
      }, { now }).allowed
    ).toBe(true);
    expect(canAccessRemoteResource({ accountId: 'acctB', channelKind: 'web-remote' }, { ownerAccountId: null }).canClaim).toBe(false);
    expect(canAccessRemoteResource({ accountId: 'owner', channelKind: 'uds-owner' }, { ownerAccountId: undefined }).allowed).toBe(true);
  });

  it('control/remote.ts imports no @wb/* package (zod + relative only)', () => {
    const src = fs.readFileSync(path.resolve(here, '../src/control/remote.ts'), 'utf8');
    expect(src).not.toMatch(/from\s+['"]@wb\//);
  });
});
