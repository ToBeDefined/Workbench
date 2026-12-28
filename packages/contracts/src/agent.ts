import { z } from 'zod';
import type { AgentCapabilities, DriverKind } from './capabilities.js';
import type { RuntimeEvent } from './runtime-event.js';
import type { Clock } from './clock.js';
import type { CallerScope, PolicyDecision, PolicyRequest } from './policy.js';
import type { ArtifactRef } from './evidence.js';

export const ContentBlockSchema = z.discriminatedUnion('type', [
  z.object({ type: z.literal('text'), text: z.string() }).strict(),
  z.object({ type: z.literal('image'), mimeType: z.string().min(1), data: z.string().optional(), artifactId: z.string().optional(), uri: z.string().optional() }).strict(),
  z.object({ type: z.literal('resource'), uri: z.string().min(1), text: z.string().optional(), mimeType: z.string().optional() }).strict(),
  z.object({ type: z.literal('thinking'), text: z.string() }).strict(),
]);

export type ContentBlock = z.infer<typeof ContentBlockSchema>;

export interface PromptInput {
  text?: string;
  prompt?: string;
  content?: ContentBlock[];
  images?: Array<{ data?: string; mimeType: string; artifactId?: string }>;
  attachments?: ArtifactRef[];
  localPromptId?: string;
  logicalTurnKey?: string;
  metadata?: Record<string, unknown>;
}

export function promptInputToBlocks(input: PromptInput): ContentBlock[] {
  if (input.content && input.content.length > 0) return [...input.content];
  const text = input.text ?? input.prompt ?? '';
  const blocks: ContentBlock[] = text ? [{ type: 'text', text }] : [];
  for (const img of input.images ?? []) {
    blocks.push({ type: 'image', mimeType: img.mimeType, ...(img.data !== undefined ? { data: img.data } : {}), ...(img.artifactId !== undefined ? { artifactId: img.artifactId } : {}) });
  }
  return blocks;
}

export function promptInputText(input: PromptInput): string {
  if (input.text !== undefined) return input.text;
  if (input.prompt !== undefined) return input.prompt;
  return (input.content ?? []).filter((b): b is Extract<ContentBlock, { type: 'text' }> => b.type === 'text').map((b) => b.text).join('\n');
}

export interface McpServerSpec {
  name: string;
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  url?: string;
  headers?: Record<string, string>;
  type?: 'stdio' | 'http';
}

export interface DriverInstanceConfig {
  id: string;
  driverKind: DriverKind;
  command?: { program: string; args: string[] };
  program?: string;
  args?: string[];
  env?: Record<string, string>;
  cwd?: string;
  profileDir?: string;
  versionConstraint?: string;
  metadata?: Record<string, unknown>;
}

export interface DriverHealth {
  ok: boolean;
  status: 'healthy' | 'degraded' | 'unavailable' | 'unauthenticated';
  version?: string;
  message?: string;
  capabilities?: Partial<AgentCapabilities>;
  details?: Record<string, unknown>;
  checkedAt: number;
}

export interface OpenSessionSpec {
  cwd: string;
  bindingId?: string;
  threadId?: string;
  taskId?: string;
  model?: string;
  thinkingLevel?: string;
  mode?: string;
  systemPromptAppend?: string;
  resumeSessionId?: string;
  resumeSessionFile?: string;
  mcpServers?: McpServerSpec[];
  additionalDirectories?: string[];
  configOptions?: Record<string, string | number | boolean>;
  metadata?: Record<string, unknown>;
}

export interface PermissionOption {
  optionId: string;
  label?: string;
  kind?: string;
}

export interface PermissionRequestInfo {
  requestId: string;
  kind?: string;
  title?: string;
  toolCallId?: string;
  toolCall?: unknown;
  options?: PermissionOption[];
  questions?: unknown[];
  riskClass?: 'low' | 'medium' | 'high';
  raw?: unknown;
}

export const PermissionOrUserResponseSchema = z.discriminatedUnion('outcome', [
  z.object({ outcome: z.literal('selected'), optionId: z.string().min(1) }).strict(),
  z.object({ outcome: z.literal('cancelled') }).strict(),
  z.object({ outcome: z.literal('answered'), value: z.unknown() }).strict(),
]);

export type PermissionOrUserResponse = z.infer<typeof PermissionOrUserResponseSchema>;

export function cancelledResponse(): PermissionOrUserResponse {
  return { outcome: 'cancelled' };
}

export type DriverHostRequest =
  | { kind: 'permission'; request: PermissionRequestInfo }
  | { kind: 'user_input'; request: PermissionRequestInfo }
  | { kind: 'policy_check'; request: PolicyRequest };

export interface DriverContext {
  principalId: string;
  callerScope?: CallerScope;
  clock?: Clock;
  runnerId?: string;
  worktreeRoot?: string;
  signal?: AbortSignal;
  onRequest?: (req: DriverHostRequest) => Promise<PermissionOrUserResponse>;
  onPolicyCheck?: (req: PolicyRequest) => PolicyDecision | Promise<PolicyDecision>;
  logger?: {
    debug(message: string, meta?: unknown): void;
    info(message: string, meta?: unknown): void;
    warn(message: string, meta?: unknown): void;
    error(message: string, meta?: unknown): void;
  };
}

export interface PromptAck {
  localPromptId: string;
  nativePromptId?: string;
  queued?: boolean;
}

export type SteerAck =
  | { kind: 'injected' }
  | { kind: 'prompt_required'; reason: string }
  | { kind: 'unsupported' };

export const SteerAckSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('injected') }).strict(),
  z.object({ kind: z.literal('prompt_required'), reason: z.string().min(1) }).strict(),
  z.object({ kind: z.literal('unsupported') }).strict(),
]);

export interface SessionConfigPatch {
  model?: string;
  thinkingLevel?: string;
  mode?: string;
  configOptions?: Record<string, string | number | boolean>;
}

export interface SessionConfigState {
  model?: string;
  thinkingLevel?: string;
  mode?: string;
  configOptions?: Record<string, unknown>;
  updatedAt: number;
}

export interface NativeCursor {
  nativeSeq?: number;
  turnId?: string;
  leafId?: string;
}

export interface MessageEntry {
  role: string;
  content: ContentBlock[] | unknown;
  messageId?: string;
  nativeSeq?: number;
  timestamp?: number;
}

export interface MessagePage {
  messages: MessageEntry[];
  nextCursor?: string;
  hasMore: boolean;
}

export interface NativeSessionRef {
  sessionId?: string;
  sessionFile?: string;
}

export interface AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: NativeSessionRef;
  readonly capabilities: AgentCapabilities;
  send(input: PromptInput, signal: AbortSignal): Promise<PromptAck>;
  steer(input: PromptInput, signal: AbortSignal): Promise<SteerAck>;
  interrupt(reason: string): Promise<void>;
  configure(patch: SessionConfigPatch): Promise<SessionConfigState>;
  respondToRequest(requestId: string, response: PermissionOrUserResponse): Promise<void>;
  compact?(instructions?: string): Promise<void>;
  handoff?(instructions?: string): Promise<{ artifactId?: string }>;
  fork?(atCursor?: NativeCursor): Promise<OpenSessionSpec>;
  readMessages?(cursor?: string, limit?: number): Promise<MessagePage>;
  close(opts: { park?: boolean }): Promise<void>;
  subscribe(afterNativeSeq?: number): AsyncIterable<RuntimeEvent>;
}

export interface AgentDriver {
  readonly kind: DriverKind;
  probe(instance: DriverInstanceConfig): Promise<DriverHealth>;
  open(spec: OpenSessionSpec, ctx: DriverContext): Promise<AgentSessionHandle>;
}
