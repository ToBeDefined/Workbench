import { z } from 'zod';

export const ALGORITHM_VERSION = 'ts-fallback-1';

export const ShellInvocationSchema = z
  .object({
    program: z.string(),
    argv: z.array(z.string()),
    subcommand: z.string().optional(),
  })
  .strict();

export type ShellInvocation = z.infer<typeof ShellInvocationSchema>;

export const ShellAnalysisSchema = z
  .object({
    parseOk: z.boolean(),
    invocations: z.array(ShellInvocationSchema),
    redirectTargets: z.array(z.string()),
    networkUrls: z.array(z.string()),
    flags: z.array(z.string()),
    riskSignals: z.array(z.string()),
    controlOperators: z.array(z.string()).optional(),
    reason: z.string().optional(),
    algorithmVersion: z.string(),
  })
  .strict();

export type ShellAnalysis = z.infer<typeof ShellAnalysisSchema>;

export interface CommandAnalyzer {
  analyze(cmd: string): ShellAnalysis;
}

export const TreeHashResultSchema = z
  .object({
    treeOid: z.string().min(40).max(64),
    fileCount: z.number().int().nonnegative(),
  })
  .strict();

export type TreeHashResult = z.infer<typeof TreeHashResultSchema>;

export interface TreeHasher {
  computeTreeHash(worktree: string): Promise<TreeHashResult>;
}

export const LogDiagnosticSchema = z
  .object({
    severity: z.enum(['error', 'warning', 'info']),
    file: z.string().optional(),
    line: z.number().int().positive().optional(),
    message: z.string(),
    code: z.string().optional(),
  })
  .strict();

export type LogDiagnostic = z.infer<typeof LogDiagnosticSchema>;

export const LogFailureSchema = z
  .object({
    name: z.string().optional(),
    message: z.string(),
    file: z.string().optional(),
  })
  .strict();

export type LogFailure = z.infer<typeof LogFailureSchema>;

export const LogDigestSchema = z
  .object({
    diagnostics: z.array(LogDiagnosticSchema),
    failures: z.array(LogFailureSchema),
    tail: z.array(z.string()),
    totalLines: z.number().int().nonnegative(),
    summary: z.string(),
    signatureHash: z.string().length(64),
    algorithmVersion: z.string(),
  })
  .strict();

export type LogDigest = z.infer<typeof LogDigestSchema>;

export interface LogDigester {
  digestText(text: string): LogDigest;
}
