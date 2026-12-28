import type { CallerScope } from '@wb/contracts/policy';

export type ToolLoadMode = 'essential' | 'discoverable';

export interface HostToolDefinition {
  name: string;
  label?: string;
  description: string;
  parameters: Record<string, unknown>;
  hidden?: boolean;
  loadMode?: ToolLoadMode;
  readsSkillUris?: boolean;
}

export interface HostUriSchemeDefinition {
  scheme: string;
  description?: string;
  writable?: boolean;
  immutable?: boolean;
}

export type HostToolContentBlock =
  | { type: 'text'; text: string }
  | { type: 'image'; data: string; mimeType: string }
  | { type: 'audio'; data: string; mimeType: string };

export interface HostToolResultPayload {
  content: HostToolContentBlock[];
  details?: unknown;
  isError?: boolean;
  useless?: boolean;
  noop?: boolean;
  providerMetadata?: Record<string, unknown>;
}

export type HostToolResult = HostToolResultPayload;

export const OMP_URI_CONTENT_TYPES = ['text/markdown', 'application/json', 'text/plain'] as const;
export type OmpUriContentType = (typeof OMP_URI_CONTENT_TYPES)[number];

export interface HostUriResult {
  content?: string;
  contentType?: OmpUriContentType | string;
  notes?: string[];
  immutable?: boolean;
  isError?: boolean;
  error?: string;
}

export interface HostToolCallInput {
  id: string;
  toolCallId: string;
  toolName: string;
  arguments: Record<string, unknown>;
}

export interface HostToolCallContext {
  signal: AbortSignal;
  bindingId: string;
  toolCallId?: string;
  callerScope?: CallerScope;
  onUpdate?: (partial: HostToolResultPayload) => void;
}

export interface HostUriReadContext {
  signal: AbortSignal;
  bindingId: string;
  operation: 'read' | 'write';
  content?: string;
  callerScope?: CallerScope;
}

export interface HostToolBridge {
  listDefinitions(): HostToolDefinition[];
  listUriSchemes(): HostUriSchemeDefinition[];
  call(input: HostToolCallInput, ctx: HostToolCallContext): Promise<HostToolResult>;
  readUri(url: string, ctx: HostUriReadContext): Promise<HostUriResult>;
  cancel?(id: string): void;
  writeUri?(url: string, content: string, ctx: HostUriReadContext): Promise<HostUriResult>;
  cancelUri?(id: string): void;
}

export function normalizeUriContentType(value: unknown): OmpUriContentType {
  if (value === 'text/markdown' || value === 'application/json' || value === 'text/plain') return value;
  return 'text/plain';
}

export function createDefaultHostBridge(extra?: Partial<HostToolBridge>): HostToolBridge {
  const base: HostToolBridge = {
    listDefinitions: () => [],
    listUriSchemes: () => [{ scheme: 'wb', description: 'Workbench context resources', writable: false, immutable: true }],
    call: async (input) => ({
      content: [{ type: 'text', text: `Host tool "${input.toolName}" is not implemented by this bridge` }],
      isError: true,
    }),
    readUri: async (url) => ({
      isError: true,
      error: `Host URI not handled by bridge: ${url}`,
    }),
  };
  return { ...base, ...extra };
}
