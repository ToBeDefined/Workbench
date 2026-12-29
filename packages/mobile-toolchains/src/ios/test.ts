import fs from 'node:fs';
import path from 'node:path';
import type { ProjectProfile } from '@wb/contracts/verification';
import type { BuildInvocation } from '../types.js';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';
import { resolveIosProfileSection, buildBaseSimulatorArgv, defaultToolchainEnv } from './build.js';

const TEST_IDENTIFIER_RE = /^[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+(?:\(\))?){0,2}$/;

export function assertValidTestIdentifier(id: string): string {
  if (typeof id !== 'string' || !TEST_IDENTIFIER_RE.test(id)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, `invalid -only-testing/-skip-testing identifier (allowed A-Za-z0-9_.-/ and optional trailing ()): ${JSON.stringify(id)}`);
  }
  return id;
}

export interface IosTestInput {
  profile: ProjectProfile | { ios?: NonNullable<ProjectProfile['ios']> };
  worktreePath: string;
  derivedDataPath: string;
  resultBundlePath: string;
  udid?: string;
  onlyTesting?: string[];
  skipTesting?: string[];
  testTargets?: Array<{ target: string; tests?: string[] }>;
  extraArgs?: string[];
  treeHash?: string;
  scheme?: string;
  configuration?: string;
}

export function testIosInvocation(input: IosTestInput): BuildInvocation {
  const ios = resolveIosProfileSection(input.profile);
  if (!input.resultBundlePath || typeof input.resultBundlePath !== 'string') {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'resultBundlePath is required for every test invocation');
  }
  const resolvedResultBundle = path.resolve(input.worktreePath, input.resultBundlePath);
  if (fs.existsSync(resolvedResultBundle)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.RESULT_BUNDLE_EXISTS, `resultBundlePath already exists (must be fresh per test run): ${resolvedResultBundle}`);
  }

  const selectionArgs: string[] = [];
  for (const id of input.onlyTesting ?? []) {
    selectionArgs.push('-only-testing:' + assertValidTestIdentifier(id));
  }
  for (const id of input.skipTesting ?? []) {
    selectionArgs.push('-skip-testing:' + assertValidTestIdentifier(id));
  }
  for (const t of input.testTargets ?? []) {
    const target = assertValidTestIdentifier(t.target);
    if (!t.tests || t.tests.length === 0) {
      selectionArgs.push('-only-testing:' + target);
    } else {
      for (const name of t.tests) {
        selectionArgs.push('-only-testing:' + assertValidTestIdentifier(`${target}/${name}`));
      }
    }
  }

  const base = buildBaseSimulatorArgv(ios, {
    worktreePath: input.worktreePath,
    derivedDataPath: input.derivedDataPath,
    ...(input.udid !== undefined ? { udid: input.udid } : {}),
    ...(input.scheme !== undefined ? { scheme: input.scheme } : {}),
  });

  const argv = [
    ...base,
    '-resultBundlePath', resolvedResultBundle,
    ...selectionArgs,
    ...(ios.test?.args ?? []),
    ...(input.extraArgs ?? []),
    'test',
  ];

  fs.mkdirSync(path.dirname(resolvedResultBundle), { recursive: true, mode: 0o700 });

  return {
    argv,
    cwd: input.worktreePath,
    env: defaultToolchainEnv(),
    expectedArtifacts: [resolvedResultBundle],
    treeHash: input.treeHash ?? '',
  };
}

export const buildIosTestInvocation = testIosInvocation;
