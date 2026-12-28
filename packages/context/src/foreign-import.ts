import type { ContextStore } from './store.js';
import type { Provenance } from './blocks.js';
import { importClaudeToOmp, type ImportClaudeToOmpInput, type ImportClaudeToOmpResult } from './import-claude.js';

export interface ForeignSessionImportInput {
  sourceHarness: 'claude' | 'codex' | 'agy' | 'antigravity' | 'gemini' | string;
  sourceJsonlPath?: string;
  targetCwd: string;
  sessionDir?: string;
  profileDir?: string;
  ompBinaryPath?: string;
  timeoutMs?: number;
  env?: Record<string, string>;
  contextStore?: ContextStore;
  threadId?: string;
  targetBindingId?: string;
  sourceSessionId?: string;
  provenanceAuthorKind?: Provenance['authorKind'];
}

export type ForeignSessionImportResult =
  | (ImportClaudeToOmpResult & { sourceHarness: 'claude'; action: 'imported_native_session'; spawnedProcess: true })
  | {
      ok: false;
      action: 'use_portable_capsule';
      fallback: 'use_portable_capsule';
      usePortableCapsule: true;
      strategy: 'structured_capsule_delta';
      code: 'PORTABLE_CAPSULE_RECOMMENDED';
      reasonCode: 'interactive_foreign_import_flags_forbidden';
      sourceHarness: string;
      spawnedProcess: false;
      message: string;
    };

/**
 * Routes foreign session import:
 * - Claude -> official non-interactive `omp session import-claude <path> --cwd <dir>` ONLY.
 * - Codex / Agy / Antigravity / others -> NEVER spawn omp with interactive picker flags (--from-codex/--from-agy).
 *   Returns use_portable_capsule fallback so caller compiles structured Capsule instead.
 */
export async function importForeignSession(input: ForeignSessionImportInput): Promise<ForeignSessionImportResult> {
  const harness = (input.sourceHarness || 'unknown').toLowerCase();
  if (harness === 'claude') {
    if (!input.sourceJsonlPath) {
      throw new Error('sourceJsonlPath is required for Claude foreign import');
    }
    const args: ImportClaudeToOmpInput = {
      sourceJsonlPath: input.sourceJsonlPath,
      targetCwd: input.targetCwd,
      ...(input.sessionDir !== undefined ? { sessionDir: input.sessionDir } : {}),
      ...(input.profileDir !== undefined ? { profileDir: input.profileDir } : {}),
      ...(input.ompBinaryPath !== undefined ? { ompBinaryPath: input.ompBinaryPath } : {}),
      ...(input.timeoutMs !== undefined ? { timeoutMs: input.timeoutMs } : {}),
      ...(input.env !== undefined ? { env: input.env } : {}),
      ...(input.contextStore !== undefined ? { contextStore: input.contextStore } : {}),
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
      ...(input.targetBindingId !== undefined ? { targetBindingId: input.targetBindingId } : {}),
      ...(input.sourceSessionId !== undefined ? { sourceSessionId: input.sourceSessionId } : {}),
      ...(input.provenanceAuthorKind !== undefined ? { provenanceAuthorKind: input.provenanceAuthorKind } : {}),
    };
    const r = await importClaudeToOmp(args);
    return { ...r, sourceHarness: 'claude', action: 'imported_native_session', spawnedProcess: true };
  }

  return {
    ok: false,
    action: 'use_portable_capsule',
    fallback: 'use_portable_capsule',
    usePortableCapsule: true,
    strategy: 'structured_capsule_delta',
    code: 'PORTABLE_CAPSULE_RECOMMENDED',
    reasonCode: 'interactive_foreign_import_flags_forbidden',
    sourceHarness: harness,
    spawnedProcess: false,
    message: `${harness} 来源默认返回 use_portable_capsule 走结构化 Capsule；严禁在无头环境传 --from-codex / --from-agy 等交互选择器 flag`,
  };
}

export const importForeignSessionToOmp = importForeignSession;
