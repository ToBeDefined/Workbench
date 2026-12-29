import fs from 'node:fs';
import { z } from 'zod';
import { MOBILE_TOOL_NAMES } from './ui-tools.js';

export const UiVerifierProfileSchema = z
  .object({
    id: z.literal('ui-verifier'),
    role: z.literal('verifier'),
    modelRole: z.enum(['plan', 'slow', 'task', 'smol']),
    maxTurns: z.number().int().positive(),
    maxUiSteps: z.number().int().positive(),
    instructions: z.string().min(100),
    allowedTools: z.array(z.string()),
    outputSchema: z
      .object({
        type: z.literal('object'),
        required: z.array(z.string()),
        properties: z
          .object({
            outcome: z
              .object({
                type: z.literal('string'),
                enum: z.tuple([z.literal('pass'), z.literal('fail'), z.literal('inconclusive')]),
              })
              .strict(),
          })
          .passthrough(),
      })
      .passthrough(),
  })
  .passthrough();

export type UiVerifierProfile = z.infer<typeof UiVerifierProfileSchema>;

export function loadUiVerifierProfile(profilePath?: string): UiVerifierProfile {
  const url = profilePath
    ? undefined
    : new URL('../config/agent-profiles/ui-verifier.json', import.meta.url);
  const pathOrUrl = profilePath ?? url;
  const raw = fs.readFileSync(pathOrUrl!, 'utf8');
  return UiVerifierProfileSchema.parse(JSON.parse(raw));
}

export function buildUiVerifierSystemPrompt(opts: { successCriteria?: string[] | undefined; scenarioId?: string | undefined; maxSteps?: number | undefined } = {}): string {
  const profile = loadUiVerifierProfile();
  const lines = [profile.instructions, '', `Session limits: maxTurns=${profile.maxTurns}, maxUiSteps=${opts.maxSteps ?? profile.maxUiSteps}.`];
  if (opts.scenarioId) lines.push(`Scenario ID: ${opts.scenarioId}`);
  if (opts.successCriteria && opts.successCriteria.length > 0) {
    lines.push('Written successCriteria (must be verified before reporting pass):');
    for (const c of opts.successCriteria) lines.push(`- ${c}`);
  }
  lines.push('Required final output via mobile_finish and final response JSON: {"outcome":"pass"|"fail"|"inconclusive","summary":"...","findings":[...],"unverifiedCriteria":[...]}');
  return lines.join('\n');
}

export function getUiVerifierAllowedTools(profile: UiVerifierProfile = loadUiVerifierProfile()): string[] {
  const set = new Set(profile.allowedTools);
  return MOBILE_TOOL_NAMES.filter((t) => set.has(t));
}
