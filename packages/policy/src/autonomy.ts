import { z } from 'zod';
import { RiskClassSchema } from '@wb/contracts/policy';
import { AutonomyProfileSchema } from '@wb/contracts/task';
import type { AutonomyProfile } from '@wb/contracts/task';
import { defaultAllowedDownloadHosts } from './risk.js';

export { AutonomyProfileSchema };
export const AutonomyLevelSchema = AutonomyProfileSchema;
export type { AutonomyProfile };

export const AUTONOMY_PROFILES: readonly AutonomyProfile[] = Object.freeze(['A0', 'A1', 'A2', 'A3', 'A4']);

export const AUTONOMY_PROFILE_LABELS: Readonly<Record<AutonomyProfile, string>> = Object.freeze({
  A0: '只读观察与规划',
  A1: '工作区写入与测试',
  A2: '隔离环境自动验证（含 WB 自有模拟器）',
  A3: '限定外部协作（wb/* 分支与自有 Draft MR）',
  A4: '高爆炸半径（永远人工确认或拒绝）',
});

export const TimeoutActionSchema = z.enum(['pause_safe', 'deny', 'use_recommended']);
export type TimeoutAction = z.infer<typeof TimeoutActionSchema>;

export const ApprovalTimeoutPolicySchema = z
  .object({
    timeoutMs: z.number().int().positive().default(600_000),
    timeoutAction: TimeoutActionSchema.default('pause_safe'),
    riskClass: RiskClassSchema.default('medium'),
    lowRiskPreferenceConfirmed: z.boolean().optional(),
    recommendedChoice: z.string().min(1).optional(),
  })
  .strict()
  .superRefine((v, ctx) => {
    if (v.timeoutAction === 'use_recommended' && !(v.riskClass === 'low' && v.lowRiskPreferenceConfirmed === true)) {
      ctx.addIssue({
        code: 'custom',
        message: "timeoutAction 'use_recommended' is only allowed for riskClass='low' with lowRiskPreferenceConfirmed=true",
        path: ['timeoutAction'],
      });
    }
  });

export type ApprovalTimeoutPolicy = z.infer<typeof ApprovalTimeoutPolicySchema>;

export const CustomPolicyRuleSchema = z
  .object({
    id: z.string().min(1),
    toolKind: z.string().min(1).optional(),
    riskCategory: z.string().min(1).optional(),
    decision: z.enum(['deny', 'ask_user']),
    reasonCode: z.string().min(1).optional(),
  })
  .strict();

export type CustomPolicyRule = z.infer<typeof CustomPolicyRuleSchema>;

export const PolicyRuleSetSchema = z
  .object({
    allowedRepos: z.array(z.string().min(1)).default([]),
    allowedBranchPrefixes: z.array(z.string().min(1)).default(['wb/']),
    commentOnExistingMr: z.enum(['ask', 'allow', 'deny']).default('ask'),
    allowedDownloadHosts: z.array(z.string().min(1)).default(defaultAllowedDownloadHosts()),
    requireDeviceLease: z.boolean().default(true),
    allowNonWbDeviceOps: z.boolean().default(false),
    defaultTimeoutMs: z.number().int().positive().default(600_000),
    customRules: z.array(CustomPolicyRuleSchema).default([]),
  })
  .strict();

export type PolicyRuleSet = z.infer<typeof PolicyRuleSetSchema>;
export type PolicyRuleSetInput = z.input<typeof PolicyRuleSetSchema>;

export function resolvePolicyRuleSet(rules?: Partial<PolicyRuleSetInput> | PolicyRuleSet): PolicyRuleSet {
  return PolicyRuleSetSchema.parse(rules ?? {});
}
