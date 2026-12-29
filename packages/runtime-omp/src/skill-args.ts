import fs from 'node:fs';
import path from 'node:path';

export const MAX_OMP_SKILLS = 16;
export const MAX_SKILL_PATH_CHARS = 4096;

export interface SkillResourceDescriptor {
  uri: string;
  name: string;
  title: string;
  mimeType: string;
  readOnly: true;
  description?: string | undefined;
}

export interface SkillReadResult {
  uri: string;
  mimeType: string;
  text: string;
}

export class SkillArgsError extends Error {
  readonly code: string;
  readonly reasonCode: string;

  constructor(message: string, reasonCode: string, code = 'OMP_SKILL_ARGS_INVALID') {
    super(message);
    this.name = 'SkillArgsError';
    this.code = code;
    this.reasonCode = reasonCode;
  }
}

export function resolveSkillPaths(skillPaths: string[]): string[] {
  if (!Array.isArray(skillPaths)) {
    throw new SkillArgsError('skillPaths must be an array of strings', 'skill_paths_not_array');
  }
  if (skillPaths.length > MAX_OMP_SKILLS) {
    throw new SkillArgsError(`At most ${MAX_OMP_SKILLS} skills allowed, got ${skillPaths.length}`, 'too_many_skills');
  }
  const resolved: string[] = [];
  for (const p of skillPaths) {
    if (typeof p !== 'string' || p.trim().length === 0) {
      throw new SkillArgsError('Skill path must be a non-empty string', 'empty_skill_path');
    }
    if (p.includes('\0')) {
      throw new SkillArgsError('Skill path must not contain NUL bytes', 'nul_in_skill_path');
    }
    if (p.length > MAX_SKILL_PATH_CHARS) {
      throw new SkillArgsError(`Skill path exceeds ${MAX_SKILL_PATH_CHARS} characters`, 'skill_path_too_long');
    }
    const abs = path.resolve(p);
    let real: string;
    try {
      real = fs.realpathSync(abs);
    } catch {
      throw new SkillArgsError(`Skill path does not exist: ${p}`, 'skill_path_missing', 'OMP_SKILL_NOT_FOUND');
    }
    if (real.length > MAX_SKILL_PATH_CHARS || real.includes('\0')) {
      throw new SkillArgsError(`Resolved skill path is invalid or too long: ${p}`, 'resolved_skill_path_invalid');
    }
    const st = fs.statSync(real);
    if (!st.isFile() && !st.isDirectory()) {
      throw new SkillArgsError(`Skill path must be a regular file or directory: ${p}`, 'skill_path_not_file_or_dir');
    }
    resolved.push(real);
  }
  return resolved;
}

export function buildOmpSkillArgs(skillPaths: string[]): string[] {
  const resolved = resolveSkillPaths(skillPaths);
  const out: string[] = [];
  for (const p of resolved) {
    out.push('--skill', p);
  }
  return out;
}

export interface SkillResourceProvider {
  readonly resources: SkillResourceDescriptor[];
  readonly roots: string[];
  readonly readCount: number;
  listResources(): SkillResourceDescriptor[];
  readResource(uri: string): Promise<SkillReadResult>;
}

function safeSkillName(realPath: string, index: number): string {
  const base = path.basename(realPath).replace(/[^A-Za-z0-9._-]/g, '-');
  return `${index + 1}-${base || 'skill'}`;
}

function isInsideRoot(candidate: string, root: string): boolean {
  const rel = path.relative(root, candidate);
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

export function createSkillResourceProvider(skillPaths: string[]): SkillResourceProvider {
  const roots = resolveSkillPaths(skillPaths);
  const uriMap = new Map<string, { root: string; relPath: string }>();
  const resources: SkillResourceDescriptor[] = [];

  roots.forEach((root, i) => {
    const st = fs.statSync(root);
    const name = safeSkillName(root, i);
    if (st.isDirectory()) {
      const uri = `workbench-skill://${name}/SKILL.md`;
      uriMap.set(uri, { root, relPath: 'SKILL.md' });
      resources.push({ uri, name, title: path.basename(root), mimeType: 'text/markdown', readOnly: true, description: `Skill directory ${path.basename(root)} (read on demand)` });
      uriMap.set(`workbench-skill://${name}`, { root, relPath: '.' });
    } else {
      const uri = `workbench-skill://${name}`;
      uriMap.set(uri, { root: path.dirname(root), relPath: path.basename(root) });
      resources.push({ uri, name, title: path.basename(root), mimeType: 'text/markdown', readOnly: true, description: `Skill file ${path.basename(root)}` });
    }
  });

  let reads = 0;
  return {
    resources,
    roots: [...roots],
    get readCount(): number {
      return reads;
    },
    listResources(): SkillResourceDescriptor[] {
      return resources.map((r) => ({ ...r }));
    },
    async readResource(uri: string): Promise<SkillReadResult> {
      const hit = uriMap.get(uri);
      if (!hit) {
        throw new SkillArgsError(`Unknown or unauthorized skill resource uri: ${uri}`, 'skill_resource_not_found', 'OMP_SKILL_RESOURCE_DENIED');
      }
      const target = path.resolve(hit.root, hit.relPath);
      if (!isInsideRoot(target, hit.root)) {
        throw new SkillArgsError('Resource path escapes skill root', 'skill_resource_traversal', 'OMP_SKILL_RESOURCE_DENIED');
      }
      let realTarget: string;
      try {
        realTarget = fs.realpathSync(target);
      } catch {
        throw new SkillArgsError(`Skill entrypoint not found under ${hit.root}: ${hit.relPath}`, 'skill_entry_missing', 'OMP_SKILL_NOT_FOUND');
      }
      const realRoot = fs.realpathSync(hit.root);
      if (!isInsideRoot(realTarget, realRoot)) {
        throw new SkillArgsError('Resource realpath escapes skill root', 'skill_resource_symlink_escape', 'OMP_SKILL_RESOURCE_DENIED');
      }
      const st = fs.statSync(realTarget);
      let fileToRead = realTarget;
      if (st.isDirectory()) {
        fileToRead = path.join(realTarget, 'SKILL.md');
      }
      const text = await fs.promises.readFile(fileToRead, 'utf8');
      reads += 1;
      return { uri, mimeType: 'text/markdown', text };
    },
  };
}

export interface SkillLaunchPlan {
  args: string[];
  usesSkillFlag: boolean;
  resources: SkillResourceDescriptor[];
  provider?: SkillResourceProvider | undefined;
}

export function buildSkillLaunchPlan(input: { skillPaths: string[]; supportsSkillFlag?: boolean | undefined }): SkillLaunchPlan {
  const paths = input.skillPaths ?? [];
  if (paths.length === 0) {
    return { args: [], usesSkillFlag: input.supportsSkillFlag !== false, resources: [] };
  }
  if (input.supportsSkillFlag !== false) {
    return { args: buildOmpSkillArgs(paths), usesSkillFlag: true, resources: [] };
  }
  const provider = createSkillResourceProvider(paths);
  return { args: [], usesSkillFlag: false, resources: provider.resources, provider };
}
