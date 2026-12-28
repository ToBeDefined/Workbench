import { normalizeCapabilities, CONSERVATIVE_CAPABILITIES, type AgentCapabilities, type CapabilitiesInput } from '@wb/contracts/capabilities';

export type { AgentCapabilities, CapabilitiesInput } from '@wb/contracts/capabilities';
export { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';

export function mergeConservativeCapabilities(partial?: CapabilitiesInput | null): AgentCapabilities {
  return normalizeCapabilities(partial ?? null);
}

export { CONSERVATIVE_CAPABILITIES as DEFAULT_CONSERVATIVE_CAPABILITIES };
