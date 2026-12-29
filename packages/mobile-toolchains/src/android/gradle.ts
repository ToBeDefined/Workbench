import type { BuildInvocation } from '../types.js';
import { assertValidBuildInvocation } from '../types.js';
import { MobileToolchainError, TOOLCHAIN_ERROR_CODES } from '../errors.js';

const GRADLE_TASK_RE = /^[a-zA-Z0-9:_.-]+$/;

export function assertValidGradleTask(task: string): string {
  if (typeof task !== 'string' || task.length === 0 || task.length > 240 || !GRADLE_TASK_RE.test(task) || task.startsWith('-')) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_GRADLE_TASK, `invalid Gradle task name (only [a-zA-Z0-9:_.-], must not start with '-'): ${JSON.stringify(task)}`);
  }
  return task;
}

export function capitalizeVariant(variantName: string): string {
  if (typeof variantName !== 'string' || !/^[A-Za-z][A-Za-z0-9_]*$/.test(variantName)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, `invalid variantName: ${JSON.stringify(variantName)}`);
  }
  return variantName.charAt(0).toUpperCase() + variantName.slice(1);
}

export function deriveVariantTasks(variantName: string): { variantName: string; assembleTask: string; unitTestTask: string } {
  const cap = capitalizeVariant(variantName);
  return {
    variantName,
    assembleTask: `assemble${cap}`,
    unitTestTask: `test${cap}UnitTest`,
  };
}

export function variantTaskNames(module: string | undefined, variantName: string): string[] {
  const t = deriveVariantTasks(variantName);
  return [qualifyTask(module, t.assembleTask), qualifyTask(module, t.unitTestTask)];
}

export function qualifyTask(module: string | undefined, task: string): string {
  const validTask = assertValidGradleTask(task);
  if (!module || module === '' || module === '.') return validTask;
  if (validTask.startsWith(':')) return validTask;
  const mod = module.startsWith(':') ? module : ':' + module.replace(/\//g, ':');
  if (!/^:[A-Za-z0-9:_.-]+$/.test(mod)) {
    throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_GRADLE_TASK, `invalid Gradle module path: ${JSON.stringify(module)}`);
  }
  return `${mod}:${validTask}`;
}

export interface GradleInvocationInput {
  wrapperPath?: string;
  module?: string | string[];
  taskNames?: string[];
  variantName?: string;
  taskMode?: 'assemble' | 'unitTest' | 'both';
  worktreePath: string;
  maxWorkers?: number;
  expectedArtifacts?: string[];
  treeHash?: string;
  extraArgs?: string[];
}

export function buildGradleInvocation(input: GradleInvocationInput): BuildInvocation {
  if (!input.worktreePath) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'worktreePath is required');
  const wrapper = input.wrapperPath ?? './gradlew';
  if (!wrapper || wrapper.includes('\0')) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_INPUT, 'invalid gradle wrapper path');

  const modules = Array.isArray(input.module) ? input.module : input.module !== undefined ? [input.module] : [];
  const rawTasks: string[] = [...(input.taskNames ?? [])];
  if (input.variantName && rawTasks.length === 0) {
    const t = deriveVariantTasks(input.variantName);
    if (input.taskMode === 'unitTest') rawTasks.push(t.unitTestTask);
    else if (input.taskMode === 'both') rawTasks.push(t.assembleTask, t.unitTestTask);
    else rawTasks.push(t.assembleTask);
  }
  if (rawTasks.length === 0) throw new MobileToolchainError(TOOLCHAIN_ERROR_CODES.INVALID_GRADLE_TASK, 'taskNames or variantName must yield at least one Gradle task');

  const qualifiedTasks: string[] = [];
  for (const rt of rawTasks) {
    if (modules.length === 0) qualifiedTasks.push(qualifyTask(undefined, rt));
    else for (const m of modules) qualifiedTasks.push(qualifyTask(m, rt));
  }

  const workersRaw = input.maxWorkers ?? 4;
  const workers = Number.isFinite(workersRaw) ? Math.max(1, Math.min(16, Math.floor(workersRaw))) : 4;
  const env: Record<string, string> = {};
  for (const k of ['PATH', 'HOME', 'JAVA_HOME', 'ANDROID_HOME', 'ANDROID_SDK_ROOT', 'GRADLE_USER_HOME', 'TMPDIR']) {
    const v = process.env[k];
    if (typeof v === 'string') env[k] = v;
  }

  const argv = [
    wrapper,
    ...qualifiedTasks,
    '--console=plain',
    `-Dorg.gradle.workers.max=${workers}`,
    ...(input.extraArgs ?? []),
  ];

  return assertValidBuildInvocation({
    argv,
    cwd: input.worktreePath,
    env,
    expectedArtifacts: input.expectedArtifacts ?? [],
    treeHash: input.treeHash ?? '',
  });
}
