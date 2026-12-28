export const SCHEMA_VERSION = 1 as const;
export const MIN_SUPPORTED_SCHEMA_VERSION = 1 as const;
export const WIRE_VERSION = 1 as const;
export const WORKBENCH_CONTRACT_VERSION = 1 as const;

export function isSupportedSchemaVersion(v: unknown): v is number {
  return Number.isInteger(v) && (v as number) >= MIN_SUPPORTED_SCHEMA_VERSION && (v as number) <= SCHEMA_VERSION;
}

export function checkSchemaVersion(v: unknown): { supported: boolean; reason?: string } {
  if (!Number.isInteger(v) || typeof v !== 'number') {
    return { supported: false, reason: 'schemaVersion must be an integer' };
  }
  if (v > SCHEMA_VERSION) {
    return { supported: false, reason: `schemaVersion ${v} is newer than supported ${SCHEMA_VERSION}; upgrade required` };
  }
  if (v < MIN_SUPPORTED_SCHEMA_VERSION) {
    return { supported: false, reason: `schemaVersion ${v} is below minimum ${MIN_SUPPORTED_SCHEMA_VERSION}` };
  }
  return { supported: true };
}
