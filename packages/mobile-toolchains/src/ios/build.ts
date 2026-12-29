import path from 'node:path';
import type { ProjectProfile } from '@wb/contracts/verification';
import type { BuildInvocation } from '../types.js';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';

export interface IosBuildInput {
  profile: ProjectProfile | { ios?: NonNullable<ProjectProfile['ios']> };
  worktreePath: string;
  derivedDataPath: string;
  udid?: string;
  extraArgs?: string[];
  treeHash?: string;
  scheme?: string;
  configuration?: string;
  appProductName?: string;
  productName?: string;
}

export function resolveIosProfileSection(profile: ProjectProfile | { ios?: NonNullable<ProjectProfile['ios']> }): NonNullable<ProjectProfile['ios']> {
  const ios = profile.ios;
  if (!ios) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'profile.ios section is required');
  return ios;
}

export function assertSafeUdid(udid: string): string {
  if (typeof udid !== 'string' || !/^[A-Za-z0-9-]{1,128}$/.test(udid)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'udid must be a non-empty identifier without whitespace or shell characters');
  }
  return udid;
}

export function buildContainerArgs(ios: NonNullable<ProjectProfile['ios']>): string[] {
  if (ios.workspace) return ['-workspace', ios.workspace];
  if (ios.project) return ['-project', ios.project];
  throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'ios.workspace or ios.project is required in profile');
}

export function simulatorDestination(ios: NonNullable<ProjectProfile['ios']>, udid?: string): string {
  if (udid !== undefined) return `platform=iOS Simulator,id=${assertSafeUdid(udid)}`;
  if (ios.destination) return ios.destination;
  throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'udid or profile.ios.destination is required for simulator destination');
}

export function computeExpectedAppPath(opts: { worktreePath: string; derivedDataPath: string; configuration: string; productName: string }): string {
  const ddAbs = path.resolve(opts.worktreePath, opts.derivedDataPath);
  return path.resolve(ddAbs, 'Build', 'Products', `${opts.configuration}-iphonesimulator`, `${opts.productName}.app`);
}

export function buildBaseSimulatorArgv(ios: NonNullable<ProjectProfile['ios']>, opts: { worktreePath: string; derivedDataPath: string; udid?: string; scheme?: string; configuration?: string }): string[] {
  const scheme = opts.scheme ?? ios.scheme;
  if (!scheme || typeof scheme !== 'string') {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'ios.scheme (or explicit scheme) is required');
  }
  if (!opts.worktreePath || !opts.derivedDataPath) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'worktreePath and derivedDataPath must be non-empty');
  }
  const configuration = opts.configuration ?? ios.configuration ?? 'Debug';
  return [
    'xcodebuild',
    ...buildContainerArgs(ios),
    '-scheme', scheme,
    '-configuration', configuration,
    '-destination', simulatorDestination(ios, opts.udid),
    '-derivedDataPath', opts.derivedDataPath,
  ];
}

export function defaultToolchainEnv(): Record<string, string> {
  const env: Record<string, string> = {};
  for (const k of ['PATH', 'HOME', 'USER', 'LOGNAME', 'TMPDIR', 'DEVELOPER_DIR', 'LANG', 'LC_ALL']) {
    const v = process.env[k];
    if (typeof v === 'string') env[k] = v;
  }
  return env;
}

export function buildIosSimulatorInvocation(input: IosBuildInput): BuildInvocation {
  const ios = resolveIosProfileSection(input.profile);
  const scheme = input.scheme ?? ios.scheme ?? '';
  const configuration = input.configuration ?? ios.configuration ?? 'Debug';
  const base = buildBaseSimulatorArgv(ios, {
    worktreePath: input.worktreePath,
    derivedDataPath: input.derivedDataPath,
    ...(input.udid !== undefined ? { udid: input.udid } : {}),
    ...(input.scheme !== undefined ? { scheme: input.scheme } : {}),
  });
  const argv = [
    ...base,
    'build',
    ...(ios.build?.args ?? []),
    ...(input.extraArgs ?? []),
  ];
  const productName = input.appProductName ?? input.productName ?? scheme.replace(/\.app$/, '');
  const appPath = computeExpectedAppPath({
    worktreePath: input.worktreePath,
    derivedDataPath: input.derivedDataPath,
    configuration,
    productName,
  });
  return {
    argv,
    cwd: input.worktreePath,
    env: defaultToolchainEnv(),
    expectedArtifacts: [appPath],
    treeHash: input.treeHash ?? '',
  };
}

export { computeExpectedAppPath as expectedAppBundlePath };
