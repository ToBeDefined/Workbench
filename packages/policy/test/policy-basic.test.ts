import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { CommandAnalysisShape, CommandAnalyzerPort } from '../src/shell-guard.js';
import { createPolicyEngine } from '../src/engine.js';
import { checkPathInRoots } from '../src/path-guard.js';
import { redactSecrets } from '../src/redact.js';
import { assessShellRisk } from '../src/shell-guard.js';

const dirs: string[] = [];
function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-pol-test-'));
  dirs.push(d);
  return d;
}

afterEach(() => {
  while (dirs.length) fs.rmSync(dirs.pop()!, { recursive: true, force: true });
});

/** Minimal stand-in matching TsCommandAnalyzer behavior on tested cases without importing cross-layer package. */
class FixtureCommandAnalyzer implements CommandAnalyzerPort {
  analyze(cmd: string): CommandAnalysisShape {
    if (cmd.includes('$(') || cmd.includes('`')) {
      return { parseOk: false, invocations: [], redirectTargets: [], networkUrls: [], flags: [], riskSignals: [], reason: 'command substitution' };
    }
    const tokens = cmd.trim().split(/\s+/).filter(Boolean);
    return {
      parseOk: tokens.length > 0,
      invocations: tokens.length ? [{ program: tokens[0], argv: tokens }] : [],
      redirectTargets: cmd.includes('>') ? ['target'] : [],
      networkUrls: (cmd.match(/https?:\/\/\S+/g) ?? []),
      flags: tokens.filter((t) => t.startsWith('-')),
      riskSignals: cmd.includes('rm ') ? ['dangerous_program:rm'] : cmd.includes('&&') ? ['compound_command'] : [],
    };
  }
}

describe('checkPathInRoots realpath & component boundary guard', () => {
  it('rejects worktree/../outside and symlink pointing outside worktree, accepts in-worktree paths', () => {
    const base = tempDir();
    const worktree = path.join(base, 'work');
    const outside = path.join(base, 'outside');
    fs.mkdirSync(worktree);
    fs.mkdirSync(outside);
    fs.writeFileSync(path.join(outside, 'secret.txt'), 'secret');
    fs.symlinkSync(outside, path.join(worktree, 'escape-link'));
    fs.symlinkSync(path.join(outside, 'secret.txt'), path.join(worktree, 'leak-file.txt'));
    fs.writeFileSync(path.join(worktree, 'ok.txt'), 'inside');

    expect(checkPathInRoots(path.join(worktree, '..', 'outside', 'secret.txt'), [worktree], { mustExist: true, allowWrite: true }).ok).toBe(false);
    expect(checkPathInRoots(path.join(worktree, 'escape-link', 'secret.txt'), [worktree], { mustExist: true, allowWrite: true }).ok).toBe(false);
    expect(checkPathInRoots(path.join(worktree, 'leak-file.txt'), [worktree], { mustExist: true, allowWrite: true }).ok).toBe(false);

    // Non-existing leaf for write with symlinked parent escaping
    expect(checkPathInRoots(path.join(worktree, 'escape-link', 'new-file.txt'), [worktree], { mustExist: false, allowWrite: true }).ok).toBe(false);

    // Legitimate file inside worktree allowed
    expect(checkPathInRoots(path.join(worktree, 'ok.txt'), [worktree], { mustExist: true, allowWrite: true }).ok).toBe(true);
    expect(checkPathInRoots(path.join(worktree, 'new-sub', 'new.txt'), [worktree], { mustExist: false, allowWrite: true }).ok).toBe(true);

    // Sibling directory name sharing prefix (worktree2) must NOT pass string-prefix bug
    const worktree2 = path.join(base, 'worktree2');
    fs.mkdirSync(worktree2);
    fs.writeFileSync(path.join(worktree2, 'x.txt'), 'x');
    expect(checkPathInRoots(path.join(worktree2, 'x.txt'), [worktree], { mustExist: true, allowWrite: true }).ok).toBe(false);

    // Protected .git/hooks write rejected even inside worktree
    fs.mkdirSync(path.join(worktree, '.git', 'hooks'), { recursive: true });
    expect(checkPathInRoots(path.join(worktree, '.git', 'hooks', 'pre-commit'), [worktree], { mustExist: false, allowWrite: true }).ok).toBe(false);
  });
});

describe('redactSecrets deep non-mutating redaction', () => {
  it('redacts MCP env/headers tokens to <redacted> without mutating input and hides secrets in JSON', () => {
    const secret1 = 'sk-live-supersecretkey1234567890';
    const secret2 = 'glpat-secretgitlabpat987654';
    const secret3 = 'jwt-header.payloadpart123456.sigpart123456789';
    const input = Object.freeze({
      mcpServers: {
        custom: {
          command: 'npx',
          env: Object.freeze({
            PATH: '/usr/bin',
            API_TOKEN: secret1,
            CUSTOM_PASS: secret2,
          }),
          headers: Object.freeze({
            Authorization: `Bearer ${secret1}`,
            'X-Custom-Auth-Header': secret3,
          }),
        },
      },
      nested: [{ note: `using key ${secret1}` }],
    });
    const frozenJson = JSON.stringify(input);
    const out = redactSecrets(input);
    const json = JSON.stringify(out);

    expect((out as any).mcpServers.custom.env.API_TOKEN).toBe('<redacted>');
    expect((out as any).mcpServers.custom.headers.Authorization).toBe('<redacted>');
    expect((out as any).mcpServers.custom.headers['X-Custom-Auth-Header']).toBe('<redacted>');
    expect(json).not.toContain(secret1);
    expect(json).not.toContain(secret2);
    expect(json).not.toContain(secret3);
    expect(JSON.stringify(input)).toBe(frozenJson); // original untouched
  });

  it('handles deep nesting and cycles without stack overflow', () => {
    const root: Record<string, unknown> = { a: {} };
    let cur = root.a as Record<string, unknown>;
    for (let i = 0; i < 50; i++) {
      cur.next = {};
      cur = cur.next as Record<string, unknown>;
    }
    cur.token = 'sk-abcdef123456';
    cur.self = root; // cycle
    const out = redactSecrets(root);
    expect(JSON.stringify(out)).not.toContain('sk-abcdef123456');
    expect(JSON.stringify(out)).toContain('[max-depth]');
  });
});

describe('PolicyEngine deterministic A0-A4 & shell fail-closed rules', () => {
  const analyzer = new FixtureCommandAnalyzer();

  it('never auto-allows $() obfuscated commands even at A2/A3', () => {
    const engine = createPolicyEngine({ commandAnalyzer: analyzer });
    for (const profile of ['A1', 'A2', 'A3'] as const) {
      const d = engine.evaluate({
        toolKind: 'bash',
        command: 'ls $(echo /etc/passwd)',
        autonomyProfile: profile,
        worktreeRoot: '/tmp/wt',
      });
      expect(d.decision).not.toBe('allow');
    }
    const risk = assessShellRisk('echo $(whoami)', analyzer);
    expect(risk.riskLevel).not.toBe('low');
    expect(risk.parseOk).toBe(false);
  });

  it('enforces A0 read-only, A1 safe test allow, path escapes denied, subagent push denied', () => {
    const engine = createPolicyEngine({ commandAnalyzer: analyzer });
    expect(engine.evaluate({ toolKind: 'read', paths: ['/tmp/wt/a.ts'], readRoots: ['/tmp/wt'], autonomyProfile: 'A0' }).decision).toBe('allow');
    expect(engine.evaluate({ toolKind: 'write', paths: ['/tmp/wt/a.ts'], writeRoots: ['/tmp/wt'], autonomyProfile: 'A0' }).decision).toBe('deny');
    expect(engine.evaluate({ toolKind: 'write', paths: ['/tmp/wt/../out.ts'], writeRoots: ['/tmp/wt'], autonomyProfile: 'A2' }).decision).toBe('deny');
    expect(engine.evaluate({ toolKind: 'bash', command: 'git push origin feature', autonomyProfile: 'A3', agentKind: 'sub' }).decision).toBe('deny');

    // Determinism: same request -> identical decision JSON
    const req = { toolKind: 'write' as const, paths: ['/tmp/wt/x'], writeRoots: ['/tmp/wt'], autonomyProfile: 'A1' as const };
    expect(JSON.stringify(engine.evaluate(req))).toBe(JSON.stringify(engine.evaluate(req)));
  });
});
