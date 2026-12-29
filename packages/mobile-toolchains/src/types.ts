import { z } from 'zod';

export const BuildInvocationSchema = z
  .object({
    argv: z
      .array(z.string().min(1).refine((s) => !s.includes('\0'), 'argv element must not contain NUL'))
      .min(1)
      .refine((arr) => arr[0].trim().length > 0, 'argv[0] executable must be non-empty'),
    cwd: z.string().min(1),
    env: z.record(z.string(), z.string()),
    expectedArtifacts: z.array(z.string()),
    treeHash: z.string(),
  })
  .strict();

export type BuildInvocation = z.infer<typeof BuildInvocationSchema>;

export const ToolchainArtifactSchema = z
  .object({
    path: z.string().min(1),
    sha256: z.string().optional(),
    sizeBytes: z.number().int().nonnegative(),
  })
  .strict();

export type ToolchainArtifact = z.infer<typeof ToolchainArtifactSchema>;

export const ToolchainResultSchema = z
  .object({
    ok: z.boolean(),
    exitCode: z.number().int(),
    artifacts: z.array(ToolchainArtifactSchema),
    diagnosticsSummary: z.string(),
    jobIds: z.array(z.string()),
  })
  .strict();

export type ToolchainResult = z.infer<typeof ToolchainResultSchema>;

export interface JobRunResultLike {
  status: string;
  exitCode: number | null;
  signal: string | null;
  timedOut: boolean;
  spoolPaths?: { stdout: string; stderr: string };
  stdoutSha256?: string;
  stderrSha256?: string;
  stdoutBytes?: number;
  stderrBytes?: number;
  tail?: { stdout: string; stderr: string };
  headTailSummary?: string;
}

export interface JobRunSpecLike {
  id: string;
  kind: string;
  argv: string[];
  cwd: string;
  env?: Record<string, string>;
  timeoutMs: number;
  maxInlineBytes?: number;
  ownerTaskId?: string;
  ownerBindingId?: string;
}

export interface JobRunnerPort {
  start(spec: JobRunSpecLike): {
    id: string;
    done: Promise<JobRunResultLike>;
    cancel(reason: string): Promise<void>;
  };
}

export type ToolchainExecFn = (
  argv: string[],
  opts: { cwd: string; env?: Record<string, string>; timeoutMs?: number; input?: string },
) => Promise<{ exitCode: number; stdout: string; stderr: string; signal?: string | null }>;

export interface ToolchainExecContext {
  exec: ToolchainExecFn;
  cwd?: string;
  env?: Record<string, string>;
}

export function assertValidBuildInvocation(inv: unknown): BuildInvocation {
  return BuildInvocationSchema.parse(inv);
}
