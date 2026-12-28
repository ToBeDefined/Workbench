import { z } from 'zod';
import { createDefaultHostBridge, type HostToolBridge, type HostToolDefinition } from '@wb/runtime-omp/host-port';

export const OutcomeReportSchema = z
  .object({
    status: z.enum(['implemented', 'blocked', 'needs_decision']),
    summary: z.string().min(1).max(4_000),
    claimedChangedFiles: z.array(z.string().min(1).max(500)).max(200).default([]),
    assumptionsMade: z.array(z.string().max(1_000)).max(50).default([]),
    remainingRisks: z.array(z.string().max(1_000)).max(50).default([]),
    testsAgentClaimsToHaveRun: z
      .array(z.object({ command: z.string().min(1).max(500), claimedExitCode: z.number().int() }).strict())
      .max(50)
      .default([]),
  })
  .strict();

export type OutcomeReport = z.infer<typeof OutcomeReportSchema>;

export const HypothesisToolInputSchema = z
  .object({
    statement: z.string().min(1).max(1_000),
    status: z.enum(['proposed', 'testing', 'supported', 'rejected']).default('proposed'),
  })
  .strict();

const OUTCOME_TOOL_DEF: HostToolDefinition = {
  name: 'wb_outcome_report',
  label: 'Report outcome to Workbench Core',
  description:
    'Report structured turn outcome (summary, claimed changed files, assumptions, claimed test runs) to Workbench Core. Core still verifies independently.',
  loadMode: 'essential',
  parameters: {
    type: 'object',
    additionalProperties: false,
    required: ['status', 'summary'],
    properties: {
      status: { type: 'string', enum: ['implemented', 'blocked', 'needs_decision'] },
      summary: { type: 'string', minLength: 1, maxLength: 4000 },
      claimedChangedFiles: { type: 'array', items: { type: 'string' } },
      assumptionsMade: { type: 'array', items: { type: 'string' } },
      remainingRisks: { type: 'array', items: { type: 'string' } },
      testsAgentClaimsToHaveRun: {
        type: 'array',
        items: {
          type: 'object',
          additionalProperties: false,
          required: ['command', 'claimedExitCode'],
          properties: { command: { type: 'string' }, claimedExitCode: { type: 'integer' } },
        },
      },
    },
  },
};

const HYPOTHESIS_TOOL_DEF: HostToolDefinition = {
  name: 'wb_hypothesis_record',
  label: 'Record hypothesis in Kernel ledger',
  description:
    'Record a technical hypothesis or approach in the Workbench Kernel ledger so current and future agents track proposed/testing/supported/rejected approaches.',
  loadMode: 'essential',
  parameters: {
    type: 'object',
    additionalProperties: false,
    required: ['statement'],
    properties: {
      statement: { type: 'string', minLength: 1, maxLength: 1000 },
      status: { type: 'string', enum: ['proposed', 'testing', 'supported', 'rejected'] },
    },
  },
};

export function createAutonomyHostBridge(handlers: {
  onOutcomeReport: (report: OutcomeReport, bindingId: string) => Promise<void> | void;
  onHypothesisRecord: (input: { statement: string; status: string }, bindingId: string) => Promise<string> | string;
}): HostToolBridge {
  return createDefaultHostBridge({
    listDefinitions: () => [OUTCOME_TOOL_DEF, HYPOTHESIS_TOOL_DEF],
    call: async (input, ctx) => {
      try {
        if (input.toolName === 'wb_outcome_report') {
          const parsed = OutcomeReportSchema.safeParse(input.arguments);
          if (!parsed.success) {
            return {
              content: [{ type: 'text', text: `Invalid wb_outcome_report arguments: ${parsed.error.issues.slice(0, 3).map((i) => i.message).join('; ')}` }],
              isError: true,
            };
          }
          await handlers.onOutcomeReport(parsed.data, ctx.bindingId);
          return { content: [{ type: 'text', text: 'Workbench Core recorded your outcome report. Core will independently run acceptance checks.' }] };
        }
        if (input.toolName === 'wb_hypothesis_record') {
          const parsed = HypothesisToolInputSchema.safeParse(input.arguments);
          if (!parsed.success) {
            return {
              content: [{ type: 'text', text: `Invalid wb_hypothesis_record arguments: ${parsed.error.issues.slice(0, 3).map((i) => i.message).join('; ')}` }],
              isError: true,
            };
          }
          const id = await handlers.onHypothesisRecord(parsed.data, ctx.bindingId);
          return { content: [{ type: 'text', text: `Hypothesis recorded in Workbench Kernel ledger (id: ${id}).` }] };
        }
        return { content: [{ type: 'text', text: `Unknown Workbench host tool '${input.toolName}'` }], isError: true };
      } catch (err) {
        return { content: [{ type: 'text', text: (err as Error).message.slice(0, 1_000) }], isError: true };
      }
    },
  });
}
