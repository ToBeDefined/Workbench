import { z } from 'zod';
import { ProjectProfileSchema } from '@wb/contracts/verification';
import type { ProjectProfile } from '@wb/contracts/verification';

export { ProjectProfileSchema };
export type { ProjectProfile };

export const WORKBENCH_REPO_CONFIG_NAME = '.workbench.yml';

export const DEFAULT_PROTECTED_PATHS: readonly string[] = [
  'Fastlane/**',
  'fastlane/**',
  '**/Fastlane/**',
  '**/fastlane/**',
  'Fastfile',
  '**/Fastfile',
  'Appfile',
  'Deliverfile',
  'Matchfile',
  '**/ExportOptions.plist',
  '**/*.mobileprovision',
  '**/*.p12',
  '**/*.p8',
  '**/*.keystore',
  '**/*.jks',
  '**/*.entitlements',
  '**/signing/**',
  '**/Signing/**',
  '.git/hooks/**',
  '.github/workflows/**',
];

export class ProjectProfileValidationError extends Error {
  readonly reasonCode: string;
  readonly issues: Array<{ path: string; message: string }>;
  constructor(reasonCode: string, issues: Array<{ path: string; message: string }>) {
    super(`ProjectProfile validation failed (${reasonCode}): ${issues.map((i) => `${i.path || '$'}: ${i.message}`).join('; ')}`);
    this.name = 'ProjectProfileValidationError';
    this.reasonCode = reasonCode;
    this.issues = issues;
  }
}

export function parseProjectProfile(raw: unknown): ProjectProfile {
  const r = ProjectProfileSchema.safeParse(raw ?? {});
  if (!r.success) {
    throw new ProjectProfileValidationError('INVALID_PROFILE', r.error.issues.map((i) => ({
      path: i.path.join('.'),
      message: i.message,
    })));
  }
  return withProtectedDefaults(r.data);
}

export function parseProjectProfilePartial(raw: unknown): Partial<ProjectProfile> {
  const r = ProjectProfileSchema.partial().safeParse(raw ?? {});
  if (!r.success) {
    throw new ProjectProfileValidationError('INVALID_PROFILE_OVERRIDE', r.error.issues.map((i) => ({
      path: i.path.join('.'),
      message: i.message,
    })));
  }
  return r.data as Partial<ProjectProfile>;
}

export function withProtectedDefaults(profile: ProjectProfile): ProjectProfile {
  const out: ProjectProfile = structuredClone(profile);
  const merged = new Set<string>([...DEFAULT_PROTECTED_PATHS, ...(out.safety?.protectedPaths ?? [])]);
  out.safety = {
    ...out.safety,
    protectedPaths: [...merged],
    ...(out.safety?.allowDeviceErase !== undefined ? {} : { allowDeviceErase: 'wb_owned_only' as const }),
  };
  return out;
}

function globToRegExp(glob: string): RegExp {
  let out = '^';
  let i = 0;
  while (i < glob.length) {
    const c = glob[i];
    if (c === '*') {
      if (glob[i + 1] === '*') {
        i += 2;
        if (glob[i] === '/') {
          i += 1;
          out += '(?:.*/)?';
        } else {
          out += '.*';
        }
        continue;
      }
      out += '[^/]*';
      i += 1;
      continue;
    }
    if ('\\.+?^${}()|[]'.includes(c)) out += '\\' + c;
    else out += c;
    i += 1;
  }
  out += '$';
  return new RegExp(out);
}

export function isProtectedPath(relPath: string, patterns: readonly string[] = DEFAULT_PROTECTED_PATHS): boolean {
  const normalized = relPath.replace(/\\/g, '/').replace(/^\.\//, '').replace(/^\//, '');
  for (const p of patterns) {
    if (globToRegExp(p).test(normalized)) return true;
  }
  return false;
}

export const ProjectProfileSectionKeys = [
  'project',
  'ios',
  'android',
  'verification',
  'safety',
] as const;

export const SecretRefStringSchema = z.string().min(1).max(1024);
