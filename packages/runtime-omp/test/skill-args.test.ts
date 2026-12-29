import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import {
  MAX_OMP_SKILLS,
  SkillArgsError,
  buildOmpSkillArgs,
  buildSkillLaunchPlan,
  createSkillResourceProvider,
} from '../src/skill-args.js';

const TMP_PREFIX = 'wb-cap2-skill-';
const tmpDirs: string[] = [];

afterEach(() => {
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    if (fs.existsSync(d)) {
      const real = fs.realpathSync(d);
      if (real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    }
  }
});

function setupSkillFixture() {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(root);

  const worktree = path.join(root, 'worktree');
  fs.mkdirSync(worktree);
  execFileSync('git', ['init', '-b', 'main'], { cwd: worktree, stdio: 'ignore' });
  execFileSync('git', ['config', 'user.email', 'test@example.invalid'], { cwd: worktree });
  execFileSync('git', ['config', 'user.name', 'Test'], { cwd: worktree });
  fs.writeFileSync(path.join(worktree, 'tracked.txt'), 'hello\n');
  execFileSync('git', ['add', '.'], { cwd: worktree });
  execFileSync('git', ['commit', '-m', 'init'], { cwd: worktree, stdio: 'ignore' });

  const skillDirA = path.join(root, 'external skills', 'ios skill');
  fs.mkdirSync(skillDirA, { recursive: true });
  fs.writeFileSync(path.join(skillDirA, 'SKILL.md'), '# iOS Skill\nUse baguette carefully.\n');

  const skillDirB = path.join(root, 'external skills', 'android skill');
  fs.mkdirSync(skillDirB, { recursive: true });
  fs.writeFileSync(path.join(skillDirB, 'SKILL.md'), '# Android Skill\nUse gradle wrapper.\n');

  const skillFile = path.join(root, 'external skills', 'single.md');
  fs.writeFileSync(skillFile, '# Single Skill\nContent.\n');

  return { root, worktree, skillDirA, skillDirB, skillFile };
}

describe('M4-CAP-02 omp --skill argv builder and read-only ACP skill resources', () => {
  it('returns flat [--skill, realpath1, --skill, realpath2] preserving spaces and order without --tools or --no-skills', () => {
    const fx = setupSkillFixture();
    const args = buildOmpSkillArgs([fx.skillDirB, fx.skillDirA, fx.skillFile]);
    const realB = fs.realpathSync(fx.skillDirB);
    const realA = fs.realpathSync(fx.skillDirA);
    const realF = fs.realpathSync(fx.skillFile);
    expect(args).toEqual(['--skill', realB, '--skill', realA, '--skill', realF]);
    expect(args).not.toContain('--tools');
    expect(args).not.toContain('--no-skills');
    expect(args).not.toContain('-t');
    expect(args.join(' ')).not.toContain('--tools');

    for (let i = 0; i < args.length; i += 2) {
      expect(args[i]).toBe('--skill');
      expect(path.isAbsolute(args[i + 1])).toBe(true);
    }

    const prevCwd = process.cwd();
    try {
      process.chdir(fx.worktree);
      buildOmpSkillArgs([fx.skillDirA]);
      createSkillResourceProvider([fx.skillDirA]);
    } finally {
      process.chdir(prevCwd);
    }
    const status = execFileSync('git', ['status', '--porcelain'], { cwd: fx.worktree, encoding: 'utf8' });
    expect(status).toBe('');
  });

  it('validates skill count cap, NUL bytes, non-existent paths and length cap', () => {
    const fx = setupSkillFixture();
    const many = Array.from({ length: MAX_OMP_SKILLS + 1 }, () => fx.skillDirA);
    expect(() => buildOmpSkillArgs(many)).toThrowError(SkillArgsError);
    expect(() => buildOmpSkillArgs(['/tmp/x\0evil'])).toThrowError(SkillArgsError);
    expect(() => buildOmpSkillArgs([path.join(fx.root, 'does-not-exist')])).toThrowError(SkillArgsError);
    expect(() => buildOmpSkillArgs(['x'.repeat(5000)])).toThrowError(SkillArgsError);
  });

  it('provides read-only on-demand ACP/MCP skill resources for drivers without --skill support without preloading content', async () => {
    const fx = setupSkillFixture();
    const plan = buildSkillLaunchPlan({ skillPaths: [fx.skillDirA, fx.skillDirB], supportsSkillFlag: false });
    expect(plan.usesSkillFlag).toBe(false);
    expect(plan.args).toEqual([]);
    expect(plan.resources).toHaveLength(2);
    expect(plan.provider?.readCount).toBe(0);

    const provider = plan.provider!;
    const firstUri = provider.resources[0].uri;
    const result = await provider.readResource(firstUri);
    expect(result.mimeType).toBe('text/markdown');
    expect(result.text).toContain('iOS Skill');
    expect(provider.readCount).toBe(1);
    for (const r of provider.resources) expect(r.readOnly).toBe(true);

    await expect(provider.readResource('workbench-skill://nonexistent/SKILL.md')).rejects.toThrowError(SkillArgsError);
    await expect(provider.readResource('workbench-skill://../../etc/passwd')).rejects.toThrowError(SkillArgsError);
    const status = execFileSync('git', ['status', '--porcelain'], { cwd: fx.worktree, encoding: 'utf8' });
    expect(status).toBe('');
  });
});
