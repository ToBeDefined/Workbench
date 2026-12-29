import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  AgentProfileError,
  composeRolePolicyFromProfile,
  loadAgentProfile,
  narrowToolsForRole,
} from '../src/agent-profiles.js';

const TMP_PREFIX = 'wb-cap2-prof-';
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

function writeProfileFile(name: string, content: string): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  const p = path.join(d, name);
  fs.writeFileSync(p, content, 'utf8');
  return p;
}

describe('M4-CAP-02 loadAgentProfile parsing and role policy narrowing', () => {
  it('parses Markdown YAML frontmatter + body instructions and validates name whitelist', () => {
    const file = writeProfileFile('reviewer.md', [
      '---',
      'name: strict-reviewer',
      'description: "Reviews iOS/Android diffs"',
      'tools: [read, grep, "*admin"]',
      'modelRole: deep',
      'thinking: high',
      '---',
      '',
      '# Instructions',
      'Check concurrency and memory management.',
      '',
    ].join('\n'));

    const profile = loadAgentProfile(file);
    expect(profile.name).toBe('strict-reviewer');
    expect(profile.description).toBe('Reviews iOS/Android diffs');
    expect(profile.instructions).toContain('Check concurrency and memory management.');
    expect(profile.modelRole).toBe('deep');
    expect(profile.thinking).toBe('high');
    expect(profile.format).toBe('markdown');
    expect(profile.rawTools).toEqual(['read', 'grep', '*admin']);
    expect(profile.tools).toEqual(['read', 'grep']);
    expect(profile.removedTools).toContain('*admin');
    expect(composeRolePolicyFromProfile(profile).allowedTools).toEqual(['read', 'grep']);

    const badName = writeProfileFile('bad.md', '---\nname: Bad_Name!\ndescription: x\n---\nbody');
    expect(() => loadAgentProfile(badName)).toThrowError(AgentProfileError);
    expect(() => loadAgentProfile(badName)).toThrowError(/name must match/);
  });

  it('parses JSON profiles including outputSchema and block YAML tools list', () => {
    const jsonFile = writeProfileFile('p.json', JSON.stringify({
      name: 'json-planner',
      description: 'JSON profile',
      instructions: 'Produce plan JSON',
      tools: ['wb_read_file'],
      modelRole: 'planner',
      outputSchema: { type: 'object', required: ['steps'] },
    }));
    const jp = loadAgentProfile(jsonFile);
    expect(jp.format).toBe('json');
    expect(jp.outputSchema).toEqual({ type: 'object', required: ['steps'] });

    const mdFile = writeProfileFile('block.md', [
      '---',
      'name: block-tools',
      'description: block list',
      'tools:',
      '  - read',
      '  - "*admin"',
      '  - grep',
      'outputSchema: {"type":"object"}',
      '---',
      'Do things.',
    ].join('\n'));
    const bp = loadAgentProfile(mdFile);
    expect(bp.rawTools).toEqual(['read', '*admin', 'grep']);
    expect(bp.tools).toEqual(['read', 'grep']);
    expect(bp.outputSchema).toEqual({ type: 'object' });
  });

  it('narrows profile tools to Workbench base allowlist and never widens privileges', () => {
    const base = ['wb_read_file', 'wb_search_text', 'wb_edit_file'];
    const narrow = narrowToolsForRole(['wb_read_file', '*admin', '*', 'wb_unknown_tool'], { baseAllowedTools: base });
    expect(narrow.tools).toEqual(['wb_read_file']);
    expect(narrow.tools).not.toContain('*admin');
    expect(narrow.tools).not.toContain('*');
    expect(narrow.removedTools).toEqual(['*admin', '*', 'wb_unknown_tool']);

    const globNarrow = narrowToolsForRole(['wb_*'], { baseAllowedTools: base });
    expect(globNarrow.tools.sort()).toEqual([...base].sort());

    const file = writeProfileFile('admin.md', [
      '---',
      'name: wants-admin',
      'description: escalate attempt',
      'tools:',
      '  - wb_read_file',
      '  - "*admin"',
      '---',
      'Try to escalate.',
    ].join('\n'));
    const loaded = loadAgentProfile(file, { baseAllowedTools: ['wb_read_file'] });
    expect(loaded.tools).toEqual(['wb_read_file']);
    expect(loaded.removedTools).toContain('*admin');

    const defaultRoleBase = narrowToolsForRole(['wb_edit_file', 'wb_run_command'], { role: 'reviewer' });
    expect(defaultRoleBase.tools).toEqual([]);
  });
});
