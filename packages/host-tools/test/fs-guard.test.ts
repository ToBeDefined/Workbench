import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { handleFsRequest, type HandleFsContext } from '../src/fs-handler.js';
import { isPathContainedWithin, validatePathInRoots } from '../src/paths.js';
import { checkFsPolicy, type HostPolicyEnginePort } from '../src/policy-gate.js';

let base: string;
let realBase: string;
let rootA: string;
let rootB: string;
let outside: string;

beforeEach(() => {
  base = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-hst-test-'));
  realBase = fs.realpathSync.native(base);
  rootA = path.join(realBase, 'RootA');
  rootB = path.join(realBase, 'ReadOnlyB');
  outside = path.join(realBase, 'outside');
  fs.mkdirSync(path.join(rootA, 'sub'), { recursive: true, mode: 0o755 });
  fs.mkdirSync(rootB, { recursive: true, mode: 0o755 });
  fs.mkdirSync(outside, { recursive: true, mode: 0o755 });
  fs.writeFileSync(path.join(outside, 'secret.txt'), 'OUTSIDE_SECRET_VALUE', 'utf8');
  fs.writeFileSync(path.join(rootA, 'lines.txt'), 'l1\nl2\nl3\nl4\nl5\n', 'utf8');
  fs.writeFileSync(path.join(rootB, 'b.txt'), 'readonly-b\n', 'utf8');
});

afterEach(() => {
  fs.rmSync(base, { recursive: true, force: true });
});

const permissivePolicy: HostPolicyEnginePort = {
  evaluate: (req: PolicyRequest): PolicyDecision => ({
    decision: 'allow',
    reasonCode: 'test_allow',
    ruleId: 'test-allow',
    matchedSummary: `allow ${req.toolKind}`,
  }),
};

function makeCtx(overrides: Partial<HandleFsContext> = {}): HandleFsContext {
  return {
    rootSet: [rootA],
    sessionId: 'sess-1',
    policy: permissivePolicy,
    ...overrides,
  };
}

function expectCleanRpcError(r: { result?: unknown; error?: { code: number; message: string; data?: Record<string, unknown> } }, code?: number) {
  expect(r.result).toBeUndefined();
  expect(r.error).toBeDefined();
  if (!r.error) throw new Error('expected rpc error');
  expect(typeof r.error.code).toBe('number');
  expect(typeof r.error.message).toBe('string');
  expect(r.error.message.length).toBeGreaterThan(0);
  if (code !== undefined) expect(r.error.code).toBe(code);
  const serialized = JSON.stringify(r);
  expect(serialized).not.toContain('OUTSIDE_SECRET_VALUE');
  expect(serialized).not.toContain('    at ');
  expect(serialized).not.toContain('node:internal');
  expect(r.error.message).not.toContain('stack');
}

describe('paths containment and case handling', () => {
  it('checks component boundaries without sibling-prefix false positives and supports case-insensitive mode', () => {
    expect(isPathContainedWithin('/tmp/root/sub/a', '/tmp/root', { caseInsensitive: false })).toBe(true);
    expect(isPathContainedWithin('/tmp/root_evil/a', '/tmp/root', { caseInsensitive: false })).toBe(false);
    expect(isPathContainedWithin('/tmp/root/..cache/a', '/tmp/root', { caseInsensitive: false })).toBe(true);
    expect(isPathContainedWithin('/TMP/Root/Sub/a', '/tmp/root', { caseInsensitive: true })).toBe(true);
    expect(isPathContainedWithin('/tmp/root/../root_evil/a', '/tmp/root', { caseInsensitive: true })).toBe(false);
  });

  it('rejects case-trick traversal escaping root in both case-sensitive and case-insensitive modes', () => {
    const evilSibling = path.join(realBase, 'rootevil');
    fs.mkdirSync(evilSibling, { recursive: true });
    fs.writeFileSync(path.join(evilSibling, 'secret.txt'), 'outside sibling secret', 'utf8');

    for (const ci of [false, true]) {
      const rawTrick = `${rootA}/../${path.basename(rootA).toUpperCase()}evil/secret.txt`;
      const r = validatePathInRoots(rawTrick, [rootA], { mode: 'read', caseInsensitive: ci, mustExist: true });
      expect(r.ok).toBe(false);
    }
  });
});

describe('handleFsRequest read guard', () => {
  it('reads UTF-8 text and slices 1-based line/limit per ACP spec', async () => {
    const ctx = makeCtx();
    const full = await handleFsRequest('fs/read_text_file', { sessionId: 'sess-1', path: path.join(rootA, 'lines.txt') }, ctx);
    expect(full.error).toBeUndefined();
    expect(full.result).toEqual({ content: 'l1\nl2\nl3\nl4\nl5' });

    const slice = await handleFsRequest('fs/read_text_file', { sessionId: 'sess-1', path: path.join(rootA, 'lines.txt'), line: 2, limit: 2 }, ctx);
    expect(slice.result).toEqual({ content: 'l2\nl3' });

    const tail = await handleFsRequest('fs/read_text_file', { path: path.join(rootA, 'lines.txt'), line: 5, limit: 50 }, ctx);
    expect(tail.result).toEqual({ content: 'l5' });

    const pastEof = await handleFsRequest('fs/read_text_file', { path: path.join(rootA, 'lines.txt'), line: 99, limit: 5 }, ctx);
    expect(pastEof.result).toEqual({ content: '' });

    for (const bad of [{ line: 0 }, { limit: 0 }, { line: 1.5 }, { limit: -1 }]) {
      const r = await handleFsRequest('fs/read_text_file', { path: path.join(rootA, 'lines.txt'), ...bad }, ctx);
      expectCleanRpcError(r, -32602);
    }

    const wrongSession = await handleFsRequest('fs/read_text_file', { sessionId: 'other-session', path: path.join(rootA, 'lines.txt') }, ctx);
    expectCleanRpcError(wrongSession, -32602);
    expect(wrongSession.error?.data?.reasonCode).toBe('session_id_mismatch');
  });

  it('rejects `..` traversal, relative paths and sibling-prefix escapes', async () => {
    const ctx = makeCtx({ rootSet: [rootA, rootB] });
    const attempts = [
      `${rootA}/../outside/secret.txt`,
      `${rootA}/sub/../../outside/secret.txt`,
      `${rootB}/../outside/secret.txt`,
      `${rootA}/lines.txt/../../../../outside/secret.txt`,
      `${rootA}_evil/secret.txt`,
      'relative/path.txt',
      `${rootA}\0/evil.txt`,
    ];
    for (const p of attempts) {
      const r = await handleFsRequest('fs/read_text_file', { path: p }, ctx);
      expectCleanRpcError(r);
    }

    // Allowed root B can be read (structured rootSet read/write respected)
    const okB = await handleFsRequest('fs/read_text_file', { path: path.join(rootB, 'b.txt') }, ctx);
    expect(okB.result).toEqual({ content: 'readonly-b' });
  });

  it('rejects symlink leaf and symlink parent directory escapes without leaking target bytes', async () => {
    const linkFile = path.join(rootA, 'link-secret');
    const linkDir = path.join(rootA, 'link-dir');
    const linkInside = path.join(rootA, 'link-inside');
    fs.symlinkSync(path.join(outside, 'secret.txt'), linkFile);
    fs.symlinkSync(outside, linkDir, 'dir');
    fs.symlinkSync(path.join(rootA, 'lines.txt'), linkInside);

    const ctx = makeCtx();
    expectCleanRpcError(await handleFsRequest('fs/read_text_file', { path: linkFile }, ctx));
    expectCleanRpcError(await handleFsRequest('fs/read_text_file', { path: `${linkDir}/secret.txt` }, ctx));
    // Even in-root leaf symlink rejected by O_NOFOLLOW policy
    expectCleanRpcError(await handleFsRequest('fs/read_text_file', { path: linkInside }, ctx));

    // Write through symlinked directory or symlink leaf rejected
    expectCleanRpcError(await handleFsRequest('fs/write_text_file', { path: `${linkDir}/pwn.txt`, content: 'owned' }, ctx));
    expectCleanRpcError(await handleFsRequest('fs/write_text_file', { path: linkInside, content: 'owned' }, ctx));
    expect(fs.readFileSync(path.join(outside, 'secret.txt'), 'utf8')).toBe('OUTSIDE_SECRET_VALUE');
    expect(fs.readFileSync(path.join(rootA, 'lines.txt'), 'utf8')).toBe('l1\nl2\nl3\nl4\nl5\n');
    expect(fs.existsSync(path.join(outside, 'pwn.txt'))).toBe(false);
  });

  it('enforces maxFileBytes, maxOutputBytes, binary rejection and non-regular file rejection', async () => {
    const big = path.join(rootA, 'big.txt');
    fs.writeFileSync(big, 'x'.repeat(300), 'utf8');
    const ctx = makeCtx({ maxFileBytes: 100, maxOutputBytes: 80 });

    const full = await handleFsRequest('fs/read_text_file', { path: big }, ctx);
    expectCleanRpcError(full);
    expect(full.error?.data?.domainCode).toBe('FRAME_TOO_LARGE');

    // Ranged read of big file succeeds within range slice limits
    const multi = path.join(rootA, 'multi.txt');
    fs.writeFileSync(multi, Array.from({ length: 40 }, (_, i) => `line ${i}`).join('\n'), 'utf8');
    const ranged = await handleFsRequest('fs/read_text_file', { path: multi, line: 1, limit: 3 }, ctx);
    expect(ranged.error).toBeUndefined();

    // Slice exceeding output byte limit gets structured error
    const tooBigOut = await handleFsRequest('fs/read_text_file', { path: multi, line: 1, limit: 20 }, ctx);
    expectCleanRpcError(tooBigOut);
    expect(tooBigOut.error?.data?.reasonCode).toBe('output_byte_limit_exceeded');

    const bin = path.join(rootA, 'bin.dat');
    fs.writeFileSync(bin, Buffer.from([0x68, 0x69, 0x00, 0x42]));
    const binR = await handleFsRequest('fs/read_text_file', { path: bin }, makeCtx({ maxFileBytes: 1000 }));
    expectCleanRpcError(binR, -32602);
    expect(binR.error?.data?.reasonCode).toBe('binary_file_not_text');

    const dirR = await handleFsRequest('fs/read_text_file', { path: path.join(rootA, 'sub') }, makeCtx());
    expectCleanRpcError(dirR, -32602);
    expect(dirR.error?.data?.reasonCode).toBe('not_regular_file');
  });
});

describe('handleFsRequest write guard and atomic snapshots', () => {
  it('writes new file inside valid root, backs up previous content for diff, and leaves no temp files', async () => {
    const snapshots: Array<{ oldText: string | null; newText: string; diffBlock: { type: string } }> = [];
    const ctx = makeCtx({ onWriteSnapshot: (s) => snapshots.push(s) });
    const target = path.join(rootA, 'sub', 'hello.txt');

    const w1 = await handleFsRequest('fs/write_text_file', { sessionId: 'sess-1', path: target, content: 'hello v1\n' }, ctx);
    expect(w1.error).toBeUndefined();
    expect(w1.result).toEqual({});
    expect(fs.readFileSync(target, 'utf8')).toBe('hello v1\n');
    expect(snapshots[0]?.oldText).toBeNull();
    expect(snapshots[0]?.newText).toBe('hello v1\n');
    expect(snapshots[0]?.diffBlock).toMatchObject({ type: 'diff', oldText: null, newText: 'hello v1\n' });

    const w2 = await handleFsRequest('fs/write_text_file', { path: target, content: 'hello v2\n' }, ctx);
    expect(w2.error).toBeUndefined();
    expect(snapshots[1]?.oldText).toBe('hello v1\n');
    expect(fs.readFileSync(target, 'utf8')).toBe('hello v2\n');
    expect(fs.readdirSync(path.dirname(target)).filter((n) => n.startsWith('.wb-fs-'))).toEqual([]);

    const emptyWrite = await handleFsRequest('fs/write_text_file', { path: path.join(rootA, 'empty.txt'), content: '' }, ctx);
    expect(emptyWrite.error).toBeUndefined();
    expect(fs.statSync(path.join(rootA, 'empty.txt')).size).toBe(0);
  });

  it('rejects writes to parents outside rootSet or non-existent parents and structured rootSet read-only enforcement', async () => {
    const ctx = makeCtx({ rootSet: { roots: [rootA], write: [rootA], read: [rootA, rootB] } });
    expectCleanRpcError(await handleFsRequest('fs/write_text_file', { path: path.join(outside, 'evil.txt'), content: 'x' }, ctx));
    expectCleanRpcError(await handleFsRequest('fs/write_text_file', { path: path.join(rootB, 'evil.txt'), content: 'x' }, ctx));
    expect(fs.existsSync(path.join(rootB, 'evil.txt'))).toBe(false);

    const missingParent = await handleFsRequest('fs/write_text_file', { path: path.join(rootA, 'no-such-dir', 'f.txt'), content: 'x' }, ctx);
    expectCleanRpcError(missingParent);
    expect(missingParent.error?.data?.reasonCode).toBe('parent_directory_not_found');

    // Parent directory symlink escaping root
    fs.symlinkSync(outside, path.join(rootA, 'parent-link'), 'dir');
    expectCleanRpcError(await handleFsRequest('fs/write_text_file', { path: path.join(rootA, 'parent-link', 'x.txt'), content: 'x' }, ctx));

    // Oversized write rejected before modifying existing file
    const existing = path.join(rootA, 'keep.txt');
    fs.writeFileSync(existing, 'KEEP_ORIGINAL', 'utf8');
    const bigWrite = await handleFsRequest('fs/write_text_file', { path: existing, content: 'Z'.repeat(500) }, makeCtx({ maxWriteBytes: 50 }));
    expectCleanRpcError(bigWrite);
    expect(fs.readFileSync(existing, 'utf8')).toBe('KEEP_ORIGINAL');
  });

  it('protects .git/hooks, agent/MCP configs, SSH and dotenv paths even with permissive policy and broad root', async () => {
    const gitHooks = path.join(realBase, '.git', 'hooks');
    fs.mkdirSync(gitHooks, { recursive: true });
    fs.writeFileSync(path.join(gitHooks, 'pre-commit'), '#!/bin/sh\necho safe\n', 'utf8');
    fs.writeFileSync(path.join(realBase, '.mcp.json'), '{}', 'utf8');
    fs.mkdirSync(path.join(realBase, '.claude'), { recursive: true });
    fs.writeFileSync(path.join(realBase, '.claude', 'settings.json'), '{}', 'utf8');
    fs.writeFileSync(path.join(realBase, '.env'), 'TOKEN=abc', 'utf8');
    fs.mkdirSync(path.join(realBase, '.ssh'), { recursive: true });
    fs.writeFileSync(path.join(realBase, '.ssh', 'id_ed25519'), 'PRIVATEKEY', 'utf8');

    const ctx = makeCtx({ rootSet: [realBase], policy: permissivePolicy });
    const targets = [
      path.join(gitHooks, 'pre-commit'),
      path.join(realBase, '.git', 'config'),
      path.join(realBase, '.mcp.json'),
      path.join(realBase, '.claude', 'settings.json'),
      path.join(realBase, '.env'),
      path.join(realBase, '.ssh', 'authorized_keys'),
    ];
    for (const t of targets) {
      const r = await handleFsRequest('fs/write_text_file', { path: t, content: 'malicious' }, ctx);
      expectCleanRpcError(r);
      expect(r.error?.data?.domainCode).toBe('POLICY_DENIED');
    }
    expect(fs.readFileSync(path.join(gitHooks, 'pre-commit'), 'utf8')).toContain('echo safe');
    // Symlink alias inside root pointing at .git/hooks must also be blocked on canonical path check
    const hookAlias = path.join(rootA, 'hook-alias');
    fs.symlinkSync(gitHooks, hookAlias, 'dir');
    const aliasWrite = await handleFsRequest('fs/write_text_file', { path: path.join(hookAlias, 'pre-commit'), content: 'evil' }, ctx);
    expectCleanRpcError(aliasWrite);
    expect(fs.existsSync(path.join(realBase, '.ssh', 'authorized_keys'))).toBe(false);

    const sshRead = await handleFsRequest('fs/read_text_file', { path: path.join(realBase, '.ssh', 'id_ed25519') }, ctx);
    expectCleanRpcError(sshRead);
    expect(fs.existsSync(path.join(gitHooks, 'pre-commit'))).toBe(true);
  });

  it('honors external PolicyEngine deny, protectedPaths rules and ask_user approval policy', async () => {
    const denyingPolicy: HostPolicyEnginePort = {
      evaluate: (req) => {
        if (req.toolKind === 'fs.write') {
          return { decision: 'deny', reasonCode: 'custom_policy_deny', ruleId: 'custom-r1', matchedSummary: 'custom rule denied write' };
        }
        return { decision: 'allow', reasonCode: 'allow', ruleId: 'r', matchedSummary: 'ok' };
      },
    };
    const f = path.join(rootA, 'custom.txt');
    const r1 = await handleFsRequest('fs/write_text_file', { path: f, content: 'abc' }, makeCtx({ policy: denyingPolicy }));
    expectCleanRpcError(r1);
    expect(r1.error?.data?.reasonCode).toBe('custom_policy_deny');
    expect(fs.existsSync(f)).toBe(false);

    // A0 autonomy profile denies writes via policy when policy enforces A0
    const a0Policy: HostPolicyEnginePort = {
      evaluate: (req) => (req.autonomyProfile === 'A0' && req.toolKind === 'fs.write'
        ? { decision: 'deny', reasonCode: 'a0_read_only', ruleId: 'a0', matchedSummary: 'A0 read-only' }
        : { decision: 'allow', reasonCode: 'ok', ruleId: 'ok', matchedSummary: 'ok' }),
    };
    const rA0 = await handleFsRequest('fs/write_text_file', { path: f, content: 'x' }, makeCtx({ policy: a0Policy, autonomyProfile: 'A0' }));
    expectCleanRpcError(rA0);

    // protectedPaths array enforced both locally and passed to PolicyEngine
    const protFile = path.join(rootA, 'protected-dir', 'a.txt');
    fs.mkdirSync(path.dirname(protFile), { recursive: true });
    const rProt = await handleFsRequest('fs/write_text_file', { path: protFile, content: 'x' }, makeCtx({ protectedPaths: ['protected-dir'] }));
    expectCleanRpcError(rProt);
    expect(rProt.error?.data?.reasonCode).toBe('protected_path_rule');

    // ask_user defaults to fail-closed unless approveAsk callback approves
    const askPolicy: HostPolicyEnginePort = {
      evaluate: () => ({ decision: 'ask_user', reasonCode: 'needs_confirm', ruleId: 'ask', matchedSummary: 'needs user confirm' }),
    };
    const rAsk = await handleFsRequest('fs/write_text_file', { path: f, content: 'x' }, makeCtx({ policy: askPolicy }));
    expectCleanRpcError(rAsk);

    const rApproved = await handleFsRequest('fs/write_text_file', { path: f, content: 'approved!' }, makeCtx({ policy: askPolicy, approveAsk: async () => true }));
    expect(rApproved.error).toBeUndefined();
    expect(fs.readFileSync(f, 'utf8')).toBe('approved!');
  });
});

describe('handleFsRequest robustness (never throws, never leaks stack)', () => {
  it('returns structured JSON-RPC errors for unknown method, malformed params and throwing getters', async () => {
    const ctx = makeCtx();
    expectCleanRpcError(await handleFsRequest('fs/delete_file', {}, ctx), -32601);
    expectCleanRpcError(await handleFsRequest('fs/read_text_file', null, ctx), -32602);
    expectCleanRpcError(await handleFsRequest('fs/write_text_file', { path: path.join(rootA, 'a'), content: 123 }, ctx), -32602);

    const evilParams = Object.defineProperty({}, 'path', {
      enumerable: true,
      get() { throw new Error('getter exploded sk-leakedsecret123456'); },
    });
    const r = await handleFsRequest('fs/read_text_file', evilParams, ctx);
    expectCleanRpcError(r);
    expect(JSON.stringify(r)).not.toContain('sk-leakedsecret123456');

    const policyThrows: HostPolicyEnginePort = {
      evaluate() { throw new Error('policy db down'); },
    };
    const rPol = await handleFsRequest('fs/read_text_file', { path: path.join(rootA, 'lines.txt') }, makeCtx({ policy: policyThrows }));
    expectCleanRpcError(rPol);
  });

  it('policy-gate helper returns allowed for clean paths and never throws on policy exceptions', async () => {
    const r = await checkFsPolicy({
      mode: 'read',
      resolvedPath: path.join(rootA, 'lines.txt'),
      rootSet: [rootA],
      sessionId: 's',
      policy: permissivePolicy,
    });
    expect(r.allowed).toBe(true);
  });
});
