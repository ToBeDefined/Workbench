import fs from 'node:fs';
import type { AgentSessionHandle } from '@wb/contracts/agent';
import {
  createOmpRpcBridge,
  querySessionModeSnapshot,
  enterPlanModeBestEffort,
  exitPlanModeBestEffort,
} from './goal-phase.js';
import type { OmpRpcBridge } from './goal-phase.js';

export const DEFAULT_PLAN_APPROVE_LABEL = 'Approve and execute';

export type ExecutionPromptBuilder = (planMarkdown: string, objective: string) => string;

export interface OmpPlanThenApproveOptions {
  handle?: AgentSessionHandle | Record<string, unknown>;
  objective: string;
  planModel?: string | undefined;
  executionModel?: string | undefined;
  signal?: AbortSignal | undefined;
  planPrompt?: string | undefined;
  executionPrompt?: string | ExecutionPromptBuilder | undefined;
  planTimeoutMs?: number | undefined;
  executionTimeoutMs?: number | undefined;
  requestTimeoutMs?: number | undefined;
  startExecution?: boolean | undefined;
  awaitExecution?: boolean | undefined;
  approveLabel?: string | undefined;
  readArtifact?: ((path: string) => Promise<string | undefined> | string | undefined) | undefined;
}

export interface OmpPlanThenApproveResult {
  approved: boolean;
  aborted?: boolean | undefined;
  reason?: string | undefined;
  planMarkdown: string;
  plan: string;
  artifactPath: string;
  planArtifactPath: string;
  planFilePath: string;
  approvedViaDialog: boolean;
  planModeExited: boolean;
  planModel?: string | undefined;
  executionModel?: string | undefined;
  executionStarted: boolean;
  executionAutoContinued: boolean;
  executionPromptSent: boolean;
  executionSettled?: boolean | undefined;
}

export class OmpPlanPhaseError extends Error {
  readonly reasonCode: string;
  readonly code: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'OmpPlanPhaseError';
    this.reasonCode = reasonCode;
    this.code = reasonCode;
  }
}

type AnyFn = (...args: unknown[]) => unknown;
type Rec = Record<string, unknown>;

function asRec(v: unknown): Rec | undefined {
  return v !== null && typeof v === 'object' ? (v as Rec) : undefined;
}

function getFn(obj: unknown, key: string): AnyFn | undefined {
  const r = asRec(obj);
  if (!r) return undefined;
  const v = r[key];
  return typeof v === 'function' ? (v as AnyFn) : undefined;
}

class WakeSignal {
  private listeners = new Set<() => void>();
  notify(): void {
    for (const l of Array.from(this.listeners)) l();
  }
  wait(timeoutMs: number): Promise<'notified' | 'timeout'> {
    return new Promise((resolve) => {
      let done = false;
      const finish = (v: 'notified' | 'timeout') => {
        if (done) return;
        done = true;
        this.listeners.delete(onN);
        clearTimeout(timer);
        resolve(v);
      };
      const onN = () => finish('notified');
      const timer = setTimeout(() => finish('timeout'), Math.max(0, timeoutMs));
      if (typeof timer.unref === 'function') timer.unref();
      this.listeners.add(onN);
    });
  }
}

function extractTextFromContent(content: unknown): string | undefined {
  if (typeof content === 'string') return content.trim() ? content : undefined;
  if (!Array.isArray(content)) return undefined;
  const parts: string[] = [];
  for (const block of content) {
    if (typeof block === 'string') parts.push(block);
    else {
      const b = asRec(block);
      if (b && b.type === 'text' && typeof b.text === 'string') parts.push(b.text);
    }
  }
  const joined = parts.join('\n').trim();
  return joined || undefined;
}

function extractAssistantTextFromFrame(frame: Rec): string | undefined {
  const type = String(frame.type ?? '');
  if (type === 'message_end' || type === 'message' || type === 'turn_end') {
    const msg = asRec(frame.message) ?? asRec(asRec(frame.data)?.message) ?? frame;
    const role = typeof msg.role === 'string' ? msg.role : (typeof frame.role === 'string' ? frame.role : undefined);
    if (role !== undefined && role !== 'assistant') return undefined;
    return extractTextFromContent(msg.content) ?? (typeof msg.text === 'string' ? msg.text : undefined);
  }
  if (type === 'message_completed') {
    if (frame.role !== undefined && frame.role !== 'assistant') return undefined;
    return extractTextFromContent(frame.blocks) ?? (typeof frame.text === 'string' ? frame.text : undefined);
  }
  return undefined;
}

function tryReadLocalFile(filePath: string | undefined): string | undefined {
  if (!filePath || filePath.includes('://')) return undefined;
  try {
    if (!fs.existsSync(filePath)) return undefined;
    const st = fs.statSync(filePath);
    if (!st.isFile() || st.size > 2 * 1024 * 1024 || st.size === 0) return undefined;
    const txt = fs.readFileSync(filePath, 'utf8');
    return txt.trim() ? txt : undefined;
  } catch {
    return undefined;
  }
}

async function applyModelBestEffort(handle: Rec, bridge: OmpRpcBridge, model: string, timeoutMs: number): Promise<void> {
  const cfg = getFn(handle, 'configure');
  if (cfg) {
    await cfg.call(handle, { model });
    return;
  }
  if (bridge.hasRawRpc) {
    const idx = model.indexOf('/');
    const cmd: Rec = { type: 'set_model' };
    if (idx > 0) {
      cmd.provider = model.slice(0, idx);
      cmd.modelId = model.slice(idx + 1);
    } else {
      cmd.modelId = model;
    }
    const resp = await bridge.request(cmd, { timeoutMs });
    if (!resp.success) throw new OmpPlanPhaseError('set_model_failed', `set_model failed: ${resp.error ?? 'unknown'}`);
    return;
  }
  throw new OmpPlanPhaseError('set_model_unsupported', 'handle cannot apply model selection (no configure or raw RPC)');
}

async function sendMessageToHandle(handle: Rec, bridge: OmpRpcBridge, text: string, signal: AbortSignal | undefined, timeoutMs: number): Promise<unknown> {
  if (bridge.hasRawRpc) {
    const resp = await bridge.request({ type: 'prompt', message: text }, { signal, timeoutMs });
    if (!resp.success) {
      throw new OmpPlanPhaseError('prompt_rejected', `omp prompt rejected: ${resp.error ?? 'unknown'}`);
    }
    return resp;
  }
  const sendFn = getFn(handle, 'send');
  if (sendFn) {
    return sendFn.call(handle, { text }, signal ?? new AbortController().signal);
  }
  throw new OmpPlanPhaseError('send_unsupported', 'handle cannot send prompt (no raw RPC or send method)');
}

function buildPlanObjectivePrompt(objective: string): string {
  return `Plan the implementation for the following objective. Analyze the codebase read-only and write a concrete, step-by-step Markdown plan (with file paths, contracts and verification commands) to the plan file, then submit the plan for approval.\n\nObjective:\n${objective}`;
}

function isPlanProposalFrame(frame: Rec): boolean {
  if (frame.type !== 'extension_ui_request') return false;
  if (typeof frame.planFilePath === 'string') return true;
  const opts = Array.isArray(frame.options) ? frame.options : [];
  const hasApprove = opts.some((o) => (typeof o === 'string' && o === DEFAULT_PLAN_APPROVE_LABEL) || (asRec(o) && (asRec(o)!.id === 'execute' || asRec(o)!.label === DEFAULT_PLAN_APPROVE_LABEL)));
  const title = typeof frame.title === 'string' ? frame.title : '';
  return hasApprove || title.startsWith('Approve plan');
}

function extractProposalPath(proposal: Rec | undefined): string | undefined {
  if (!proposal) return undefined;
  if (typeof proposal.planFilePath === 'string' && proposal.planFilePath) return proposal.planFilePath;
  const d = asRec(proposal.data);
  if (d && typeof d.planFilePath === 'string') return d.planFilePath;
  if (typeof proposal.artifactPath === 'string') return proposal.artifactPath;
  return undefined;
}

export async function runOmpPlanThenApprove(
  args: OmpPlanThenApproveOptions & { handle: AgentSessionHandle | Record<string, unknown> },
): Promise<OmpPlanThenApproveResult>;
export async function runOmpPlanThenApprove(args: OmpPlanThenApproveOptions): Promise<OmpPlanThenApproveResult>;
export async function runOmpPlanThenApprove(args: OmpPlanThenApproveOptions): Promise<OmpPlanThenApproveResult> {
  if (!args || !args.handle) throw new OmpPlanPhaseError('missing_handle', 'runOmpPlanThenApprove requires handle');
  const objective = typeof args.objective === 'string' ? args.objective.trim() : '';
  if (!objective) throw new OmpPlanPhaseError('invalid_objective', 'plan phase objective must be a non-empty string');

  const handle = args.handle as Rec;
  const bridge = createOmpRpcBridge(handle);
  const planTimeoutMs = args.planTimeoutMs ?? 180_000;
  const reqTimeoutMs = args.requestTimeoutMs ?? 30_000;
  const approveLabel = args.approveLabel ?? DEFAULT_PLAN_APPROVE_LABEL;
  const wake = new WakeSignal();

  const assistantTexts = new Set<string>();
  let proposalFrame: Rec | undefined;
  let sessionSettledCount = 0;
  let lastPlanFilePathFromEvent: string | undefined;
  let modeChangedAwayFromPlan = false;

  const ingestText = (t: string | undefined) => {
    if (t && t.trim()) assistantTexts.add(t.trim());
  };

  const offFrame = bridge.onFrame((frame) => {
    if (isPlanProposalFrame(frame)) {
      proposalFrame = frame;
      wake.notify();
      return;
    }
    const ft = String(frame.type ?? '');
    if (ft === 'session_settled') {
      sessionSettledCount += 1;
      wake.notify();
    } else if (ft === 'mode_change' || ft === 'mode_changed') {
      const m = typeof frame.mode === 'string' ? frame.mode : undefined;
      if (m === 'none' || m === 'default') modeChangedAwayFromPlan = true;
      if (typeof frame.planFilePath === 'string') lastPlanFilePathFromEvent = frame.planFilePath;
      wake.notify();
    } else {
      ingestText(extractAssistantTextFromFrame(frame));
    }
  });

  const offRt = bridge.onRuntimeEvent((ev) => {
    if (ev.type === 'session_settled') {
      sessionSettledCount += 1;
      wake.notify();
    } else if (ev.type === 'mode_changed') {
      const m = typeof ev.mode === 'string' ? ev.mode : undefined;
      if (m === 'none' || m === 'default') modeChangedAwayFromPlan = true;
      wake.notify();
    } else if (ev.type === 'message_completed') {
      if (ev.role === 'assistant') ingestText(extractTextFromContent(ev.blocks));
    }
  });

  let planModeExited = false;

  try {
    // Pre-check: goal mode and plan mode are mutually exclusive in omp.
    const snap0 = await querySessionModeSnapshot(handle, bridge);
    if (snap0.goalModeEnabled && snap0.goalStatus === 'active') {
      throw new OmpPlanPhaseError('goal_active_conflict', 'Cannot enter plan mode while a native goal is active; pause/drop the goal first');
    }

    if (args.planModel) {
      await applyModelBestEffort(handle, bridge, args.planModel, reqTimeoutMs);
    }

    await enterPlanModeBestEffort(handle, bridge, reqTimeoutMs);

    const planPromptText = args.planPrompt ?? buildPlanObjectivePrompt(objective);
    const promptBaseSettled = sessionSettledCount;
    let sendError: unknown;
    let promptSentResolved = false;

    // Fire prompt without serial-blocking proposal/select UI handling (proposal blocks turn until responded).
    const promptP = sendMessageToHandle(handle, bridge, planPromptText, args.signal, reqTimeoutMs)
      .then(() => {
        promptSentResolved = true;
        wake.notify();
      })
      .catch((err: unknown) => {
        sendError = err;
        wake.notify();
      });
    void promptP;

    const deadline = Date.now() + planTimeoutMs;
    while (Date.now() < deadline) {
      if (args.signal?.aborted) {
        if (bridge.hasRawRpc) {
          try { await bridge.request({ type: 'abort' }, { timeoutMs: 5_000 }); } catch { /* ignore */ }
        } else {
          const interrupt = getFn(handle, 'interrupt');
          if (interrupt) await interrupt.call(handle, 'plan_phase_aborted');
        }
        return {
          approved: false,
          aborted: true,
          reason: 'external_signal_aborted_during_plan',
          planMarkdown: '',
          plan: '',
          artifactPath: lastPlanFilePathFromEvent ?? 'local://PLAN.md',
          planArtifactPath: lastPlanFilePathFromEvent ?? 'local://PLAN.md',
          planFilePath: lastPlanFilePathFromEvent ?? 'local://PLAN.md',
          approvedViaDialog: false,
          planModeExited: false,
          planModel: args.planModel,
          executionModel: args.executionModel,
          executionStarted: false,
          executionAutoContinued: false,
          executionPromptSent: false,
        };
      }
      if (proposalFrame) break;
      if (sessionSettledCount > promptBaseSettled && promptSentResolved) break;
      if (sendError) {
        throw sendError instanceof Error ? sendError : new OmpPlanPhaseError('plan_prompt_failed', String(sendError));
      }
      await wake.wait(Math.min(250, Math.max(10, deadline - Date.now())));
    }

    if (!proposalFrame && sessionSettledCount === promptBaseSettled && sendError) {
      throw sendError instanceof Error ? sendError : new OmpPlanPhaseError('plan_prompt_failed', String(sendError));
    }

    const artifactPath = extractProposalPath(proposalFrame) ?? lastPlanFilePathFromEvent ?? 'local://PLAN.md';

    // Extract full plan Markdown from authoritative artifact first, then embedded content, then assistant plan messages.
    let planMarkdown: string | undefined = tryReadLocalFile(artifactPath);
    if (!planMarkdown && args.readArtifact) {
      const viaHook = await args.readArtifact(artifactPath);
      if (viaHook && viaHook.trim()) planMarkdown = viaHook;
    }
    const readArtifactFn = getFn(handle, 'readArtifact');
    if (!planMarkdown && readArtifactFn) {
      try {
        const viaHandle = (await readArtifactFn.call(handle, artifactPath)) as string | undefined;
        if (viaHandle && viaHandle.trim()) planMarkdown = viaHandle;
      } catch {
        // Continue to other sources.
      }
    }
    if (!planMarkdown && proposalFrame && typeof proposalFrame.planContent === 'string' && proposalFrame.planContent.trim()) {
      planMarkdown = proposalFrame.planContent;
    }
    if (!planMarkdown && assistantTexts.size > 0) {
      const sorted = [...assistantTexts].sort((a, b) => b.length - a.length);
      planMarkdown = sorted[0];
    }
    if (!planMarkdown || !planMarkdown.trim()) {
      throw new OmpPlanPhaseError('plan_markdown_missing', `No plan Markdown artifact or assistant plan text found for ${artifactPath}`);
    }
    planMarkdown = planMarkdown.trim();

    // Approve native proposal dialog if omp presented one; otherwise plan is approved via explicit workflow transition.
    let approvedViaDialog = false;
    if (proposalFrame && typeof proposalFrame.id === 'string') {
      if (bridge.hasRawRpc) {
        const resp = await bridge.request(
          { type: 'extension_ui_response', id: proposalFrame.id, value: approveLabel },
          { timeoutMs: reqTimeoutMs },
        );
        if (!resp.success) {
          throw new OmpPlanPhaseError('plan_approval_response_failed', `extension_ui_response failed: ${resp.error ?? 'unknown'}`);
        }
        approvedViaDialog = true;
      } else {
        const respondFn = getFn(handle, 'respondToPlanProposal');
        if (respondFn) {
          await respondFn.call(handle, proposalFrame.id, approveLabel);
          approvedViaDialog = true;
        }
      }
    }

    // Ensure plan mode is exited before switching to execution model / sending execution prompt.
    const snapAfterApprove = await querySessionModeSnapshot(handle, bridge);
    const rawPlanFlag = asRec(snapAfterApprove.raw)?.planModeEnabled;
    if (rawPlanFlag === false || modeChangedAwayFromPlan) {
      planModeExited = true;
    } else if (!approvedViaDialog || rawPlanFlag === true) {
      await exitPlanModeBestEffort(handle, bridge, reqTimeoutMs);
      if (rawPlanFlag === true) {
        const snapCheck = await querySessionModeSnapshot(handle, bridge);
        if (asRec(snapCheck.raw)?.planModeEnabled === true) {
          throw new OmpPlanPhaseError('plan_exit_failed', 'Plan mode still active after exit command');
        }
      }
      planModeExited = true;
    }

    if (args.executionModel) {
      await applyModelBestEffort(handle, bridge, args.executionModel, reqTimeoutMs);
    }

    let executionStarted = false;
    let executionAutoContinued = false;
    let executionPromptSent = false;
    let executionSettled: boolean | undefined;

    if (args.startExecution !== false) {
      const settledBeforeExec = sessionSettledCount;
      const snapExec = await querySessionModeSnapshot(handle, bridge);
      if (approvedViaDialog && snapExec.isStreaming === true) {
        // Native omp approval tool result already resumed the agent with approved plan context.
        executionStarted = true;
        executionAutoContinued = true;
      } else {
        const execPrompt = typeof args.executionPrompt === 'function'
          ? args.executionPrompt(planMarkdown, objective)
          : (typeof args.executionPrompt === 'string' && args.executionPrompt.trim()
            ? args.executionPrompt
            : `Execute the approved plan for objective: ${objective}\n\nApproved plan (${artifactPath}):\n\n${planMarkdown}\n\nImplement the plan, run verification, and report concrete results.`);

        if (!approvedViaDialog || snapExec.isStreaming !== true || !bridge.hasRawRpc) {
          // Send explicit execution prompt when approval did not already resume streaming.
          await sendMessageToHandle(handle, bridge, execPrompt, args.signal, reqTimeoutMs);
          executionPromptSent = true;
          executionStarted = true;
        }
      }

      if (args.awaitExecution === true) {
        const execDeadline = Date.now() + (args.executionTimeoutMs ?? 600_000);
        while (sessionSettledCount <= settledBeforeExec && Date.now() < execDeadline && !args.signal?.aborted) {
          await wake.wait(Math.min(500, Math.max(10, execDeadline - Date.now())));
        }
        executionSettled = sessionSettledCount > settledBeforeExec;
      }
    }

    const result: OmpPlanThenApproveResult = {
      approved: true,
      planMarkdown,
      plan: planMarkdown,
      artifactPath,
      planArtifactPath: artifactPath,
      planFilePath: artifactPath,
      approvedViaDialog,
      planModeExited,
      planModel: args.planModel,
      executionModel: args.executionModel,
      executionStarted,
      executionAutoContinued,
      executionPromptSent,
    };
    if (executionSettled !== undefined) result.executionSettled = executionSettled;
    return result;
  } finally {
    offFrame();
    offRt();
    bridge.close();
  }
}
