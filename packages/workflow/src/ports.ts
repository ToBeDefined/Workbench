import type { JobSpec, JobStatus } from '@wb/contracts/jobs';
import type { GateStatus, GateResolution, GateRecord } from '@wb/contracts/control/gates';
import type { WorkflowIR } from './ir.js';
import type { WorkflowRunState } from './director.js';

export type Awaitable<T> = T | Promise<T>;

export type AgentRunStatus =
  | 'queued'
  | 'running'
  | 'in_progress'
  | 'idle'
  | 'settled'
  | 'completed'
  | 'succeeded'
  | 'failed'
  | 'cancelled'
  | 'not_found'
  | 'unknown';

export interface ProfileBudgetSpec {
  maxCostUsd?: number | undefined;
  maxTokens?: number | undefined;
  maxTurns?: number | undefined;
}

export interface AgentStepStartRequest {
  runId: string;
  taskId?: string | undefined;
  nodeId: string;
  attemptId: string;
  executionId: string;
  generation: number;
  brief: string;
  prompt: string;
  role?: string | undefined;
  profileId?: string | undefined;
  modelRole?: string | undefined;
  outcomes: string[];
  outputSchema?: Record<string, unknown> | undefined;
  budget?: ProfileBudgetSpec | undefined;
  input?: unknown;
  context?: Record<string, unknown> | undefined;
  timeoutMs?: number | undefined;
  branchId?: string | undefined;
  parentFanOutId?: string | undefined;
}

export interface AgentStepStartResult {
  executionId: string;
  status: AgentRunStatus | string;
  outcome?: string | undefined;
  output?: unknown;
  lastReply?: string | undefined;
  sessionId?: string | undefined;
}

export interface AgentInspectResult {
  executionId?: string | undefined;
  status: AgentRunStatus | JobStatus | string;
  outcome?: string | undefined;
  output?: unknown;
  lastReply?: string | undefined;
  turnSettled?: boolean | undefined;
  generation?: number | undefined;
  error?: unknown;
}

export interface AgentStepRunnerPort {
  start(request: AgentStepStartRequest): Awaitable<AgentStepStartResult>;
  cancel(executionId: string): Awaitable<unknown>;
  inspect(executionId: string): Awaitable<AgentInspectResult | null | undefined>;
  followUp?(executionId: string, prompt: string): Awaitable<unknown>;
  wait?(executionId: string): Awaitable<AgentInspectResult>;
}

export interface JobStepStartRequest {
  runId: string;
  taskId?: string | undefined;
  nodeId: string;
  attemptId: string;
  executionId: string;
  jobKind?: string | undefined;
  commandRef?: string | undefined;
  argv?: string[] | undefined;
  cwd?: string | undefined;
  gateId?: string | undefined;
  spec?: JobSpec | undefined;
  context?: Record<string, unknown> | undefined;
  input?: unknown;
  branchId?: string | undefined;
  parentFanOutId?: string | undefined;
}

export interface JobStepStartResult {
  executionId: string;
  jobId?: string | undefined;
  status: JobStatus | string;
  outcome?: string | undefined;
  output?: unknown;
  exitCode?: number | null | undefined;
  error?: unknown;
}

export interface JobInspectResult {
  executionId?: string | undefined;
  jobId?: string | undefined;
  status: JobStatus | string;
  outcome?: string | undefined;
  output?: unknown;
  exitCode?: number | null | undefined;
  error?: unknown;
  timedOut?: boolean | undefined;
}

export interface JobStepRunnerPort {
  start(request: JobStepStartRequest): Awaitable<JobStepStartResult>;
  cancel(executionId: string): Awaitable<unknown>;
  inspect(executionId: string): Awaitable<JobInspectResult | null | undefined>;
  wait?(executionId: string): Awaitable<JobInspectResult>;
}

export interface MobileVerifyPort extends JobStepRunnerPort {
  releaseDeviceLease?(deviceLeaseId: string, reason?: string): Awaitable<void>;
  cancelDeviceSessions?(runId: string): Awaitable<void>;
}

export interface WorkspaceStepPort extends JobStepRunnerPort {
  releaseWorkspace?(runId: string, nodeId: string): Awaitable<void>;
}

export interface OpenGateRequest {
  runId: string;
  nodeId: string;
  attemptId: string;
  gateId: string;
  title?: string | undefined;
  choices: string[];
  recommended?: string | undefined;
  riskClass?: string | undefined;
  expiresAt?: number | undefined;
  timeoutMs?: number | undefined;
}

export interface OpenGateResult {
  gateId: string;
  status?: GateStatus | string | undefined;
  choice?: string | undefined;
  resolution?: GateResolution | null | undefined;
}

export interface GatePort {
  openGate?(request: OpenGateRequest): Awaitable<OpenGateResult | GateRecord | { id: string; status?: string }>;
  open?(request: OpenGateRequest): Awaitable<OpenGateResult | GateRecord | { id: string; status?: string }>;
  cancel?(gateId: string, reason?: string): Awaitable<unknown>;
  inspect?(gateId: string): Awaitable<{ gateId: string; status: GateStatus | string; choice?: string | undefined; resolution?: GateResolution | null | undefined } | null | undefined>;
}

export interface RunPersistencePort {
  saveRun(state: WorkflowRunState): Awaitable<void>;
  loadRun?(runId: string): Awaitable<WorkflowRunState | null | undefined>;
}

export interface DeviceLeaseReleasePort {
  releaseForAttempt?(attemptId: string, reason?: string): Awaitable<void>;
  releaseForRun?(runId: string, reason?: string): Awaitable<void>;
}

export interface WorkflowPorts {
  agentRunner: AgentStepRunnerPort;
  jobRunner: JobStepRunnerPort;
  mobileVerify?: MobileVerifyPort | undefined;
  workspace?: WorkspaceStepPort | undefined;
  gates?: GatePort | undefined;
  persistence?: RunPersistencePort | undefined;
  deviceLeases?: DeviceLeaseReleasePort | undefined;
}

export interface OutcomeReportEvent {
  tool?: string | undefined;
  runId?: string | undefined;
  attemptId?: string | undefined;
  executionId?: string | undefined;
  nodeId?: string | undefined;
  generation?: number | undefined;
  outcome: string;
  output?: unknown;
  reportedAt?: number | undefined;
}

export interface ExecutorStartOptions {
  runId?: string | undefined;
  taskId?: string | undefined;
  context?: Record<string, unknown> | undefined;
  workflowId?: string | undefined;
}

export type WorkflowIrInput = WorkflowIR;
