import { z } from 'zod';
import { AutonomyProfileSchema } from './task.js';

export const CallerScopeKindSchema = z.enum(['local-owner', 'user', 'device', 'runner', 'service']);
export const ChannelKindSchema = z.enum(['uds-owner', 'tcp-local', 'web-remote', 'wss-remote', 'internal']);

export const CallerScopeSchema = z
  .object({
    principalId: z.string().min(1),
    scopes: z.array(z.string().min(1)),
    kind: CallerScopeKindSchema.optional(),
    channelKind: ChannelKindSchema.optional(),
    accountId: z.string().min(1).optional(),
    sessionId: z.string().min(1).optional(),
  })
  .strict();

export type CallerScope = z.infer<typeof CallerScopeSchema>;

export const LOCAL_ALL_SCOPE = 'local:all';
export const LOCAL_CONTROL_SCOPE = 'local:control';
export const LOCAL_READ_SCOPE = 'local:read';

export function createLocalOwnerCallerScope(principalId = 'local-owner'): CallerScope {
  return {
    principalId,
    scopes: [LOCAL_ALL_SCOPE, LOCAL_CONTROL_SCOPE],
    kind: 'local-owner',
    channelKind: 'uds-owner',
  };
}

export function callerHasScope(caller: CallerScope, requiredScope: string): boolean {
  if (caller.scopes.includes(requiredScope)) return true;
  return caller.scopes.includes(LOCAL_ALL_SCOPE) && caller.channelKind === 'uds-owner';
}

export const PolicyDecisionSchema = z
  .object({
    decision: z.enum(['allow', 'deny', 'ask_user']),
    reasonCode: z.string().min(1),
    ruleId: z.string().min(1),
    matchedSummary: z.string(),
  })
  .strict();

export type PolicyDecision = z.infer<typeof PolicyDecisionSchema>;

export const PolicyRequestSchema = z
  .object({
    toolKind: z.string().min(1),
    toolName: z.string().optional(),
    command: z.string().optional(),
    argv: z.array(z.string()).optional(),
    cwd: z.string().optional(),
    worktreeRoot: z.string().optional(),
    paths: z.array(z.string()).optional(),
    readRoots: z.array(z.string()).optional(),
    writeRoots: z.array(z.string()).optional(),
    url: z.string().optional(),
    input: z.record(z.string(), z.unknown()).optional(),
    autonomyProfile: AutonomyProfileSchema.default('A2'),
    agentKind: z.enum(['main', 'sub', 'writer']).optional(),
    callerScope: CallerScopeSchema.optional(),
    taskId: z.string().optional(),
    bindingId: z.string().optional(),
    sessionId: z.string().optional(),
    metadata: z.record(z.string(), z.unknown()).optional(),
    protectedPaths: z.array(z.string().min(1)).optional(),
    role: z.enum(['writer', 'scout', 'planner', 'critic', 'verifier', 'test_author']).optional(),
  })
  .strict();

export type PolicyRequest = z.infer<typeof PolicyRequestSchema>;

export const RiskClassSchema = z.enum(['low', 'medium', 'high']);
export type RiskClass = z.infer<typeof RiskClassSchema>;
