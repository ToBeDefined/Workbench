import { z } from 'zod';

export const DriverKindSchema = z.enum(['omp-rpc', 'acp-v1', 'replay']);
export type DriverKind = z.infer<typeof DriverKindSchema>;

export const CostReportingSchema = z.enum(['root_includes_descendants', 'own_only', 'none']);
export type CostReporting = z.infer<typeof CostReportingSchema>;

export const ActiveSteeringSchema = z.enum(['native', 'extension_prompt', 'none']);
export const InterruptKindSchema = z.enum(['immediate', 'cooperative']);
export const NativeForkSchema = z.enum(['whole', 'at_turn', 'none']);
export const PersistenceKindSchema = z.enum(['session_id', 'session_file', 'none']);
export const SubagentObservationSchema = z.enum(['child_sessions', 'native_events', 'summary_only', 'none']);
export const McpTransportSchema = z.enum(['stdio', 'http']);

export const AgentCapabilitiesSchema = z
  .object({
    modelSelection: z.boolean(),
    thinkingSelection: z.boolean(),
    modes: z.boolean(),
    activeSteering: ActiveSteeringSchema,
    steeringAcceptsImages: z.boolean(),
    queuedFollowUp: z.boolean(),
    interrupt: InterruptKindSchema,
    queuedMessagesNative: z.boolean(),
    nativeFork: NativeForkSchema,
    nativeConversationRewind: z.boolean(),
    fileOnlyCheckpointRevertSafeAlone: z.boolean(),
    persistence: PersistenceKindSchema,
    loadWithReplay: z.boolean(),
    resumeWithoutReplay: z.boolean(),
    hostFsTerminal: z.boolean(),
    mcpTransports: z.array(McpTransportSchema),
    hostTools: z.boolean(),
    hostUriSchemes: z.boolean(),
    subagentObservation: SubagentObservationSchema,
    activeChildCancel: z.boolean(),
    goalNativeContinuation: z.boolean(),
    costReporting: CostReportingSchema,
    usageTokensReporting: z.boolean(),
    imagePrompt: z.boolean(),
    embeddedContextPrompt: z.boolean(),
    systemPromptAppend: z.boolean(),
  })
  .strict();

export type AgentCapabilities = z.infer<typeof AgentCapabilitiesSchema>;
export type CapabilitiesInput = { [K in keyof AgentCapabilities]?: AgentCapabilities[K] | undefined };

export const CONSERVATIVE_CAPABILITIES: Readonly<AgentCapabilities> = Object.freeze({
  modelSelection: false,
  thinkingSelection: false,
  modes: false,
  activeSteering: 'none',
  steeringAcceptsImages: false,
  queuedFollowUp: false,
  interrupt: 'cooperative',
  queuedMessagesNative: false,
  nativeFork: 'none',
  nativeConversationRewind: false,
  fileOnlyCheckpointRevertSafeAlone: false,
  persistence: 'none',
  loadWithReplay: false,
  resumeWithoutReplay: false,
  hostFsTerminal: false,
  mcpTransports: [],
  hostTools: false,
  hostUriSchemes: false,
  subagentObservation: 'none',
  activeChildCancel: false,
  goalNativeContinuation: false,
  costReporting: 'none',
  usageTokensReporting: false,
  imagePrompt: false,
  embeddedContextPrompt: false,
  systemPromptAppend: false,
});

export const AgentCapabilitiesPartialSchema = AgentCapabilitiesSchema.partial();

export function normalizeCapabilities(partial?: CapabilitiesInput | null): AgentCapabilities {
  const merged: AgentCapabilities = { ...CONSERVATIVE_CAPABILITIES, mcpTransports: [] };
  if (partial) {
    for (const [k, v] of Object.entries(partial) as Array<[keyof AgentCapabilities, AgentCapabilities[keyof AgentCapabilities] | undefined]>) {
      if (v !== undefined) {
        (merged as Record<string, unknown>)[k] = Array.isArray(v) ? [...v] : v;
      }
    }
  }
  return AgentCapabilitiesSchema.parse(merged);
}

export const CapabilitiesInputSchema = AgentCapabilitiesPartialSchema.transform((p) => normalizeCapabilities(p));
