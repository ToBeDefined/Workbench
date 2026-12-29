import {
  WorkflowIRSchema,
  WorkflowNodeSchema,
  WorkflowEdgeSchema,
  WorkflowLimitsSchema,
  WorkflowNodeKindSchema,
  WorkflowGraphIRFragmentSchema,
} from '@wb/contracts/workflow-ir';
import type {
  WorkflowIR,
  WorkflowNode,
  WorkflowEdge,
  WorkflowLimits,
  WorkflowNodeKind,
  WorkflowGraphIR,
  WorkflowGraphIRFragment,
} from '@wb/contracts/workflow-ir';

export {
  WorkflowIRSchema,
  WorkflowNodeSchema,
  WorkflowEdgeSchema,
  WorkflowLimitsSchema,
  WorkflowNodeKindSchema,
  WorkflowGraphIRFragmentSchema,
};
export type {
  WorkflowIR,
  WorkflowNode,
  WorkflowEdge,
  WorkflowLimits,
  WorkflowNodeKind,
  WorkflowGraphIR,
  WorkflowGraphIRFragment,
};

export interface IRCompileIssue {
  code: string;
  path: string;
  message: string;
}

export type CompileWorkflowIRResult =
  | { ok: true; ir: WorkflowIR; errors: [] }
  | { ok: false; ir?: undefined; errors: IRCompileIssue[] };

export class WorkflowIRCompileError extends Error {
  readonly issues: IRCompileIssue[];
  constructor(issues: IRCompileIssue[]) {
    super(`Invalid WorkflowIR: ${issues.map((i) => `${i.path}: ${i.message}`).join('; ')}`);
    this.name = 'WorkflowIRCompileError';
    this.issues = issues;
  }
}

export function compileWorkflowIR(input: unknown): CompileWorkflowIRResult {
  const parsed = WorkflowIRSchema.safeParse(input);
  if (parsed.success) return { ok: true, ir: parsed.data, errors: [] };
  const errors: IRCompileIssue[] = parsed.error.issues.map((issue) => ({
    code: `SCHEMA_${issue.code.toUpperCase()}`,
    path: issue.path.length > 0 ? issue.path.join('.') : '$',
    message: issue.message,
  }));
  return { ok: false, errors };
}

export function parseWorkflowIR(input: unknown): WorkflowIR {
  const r = compileWorkflowIR(input);
  if (!r.ok) throw new WorkflowIRCompileError(r.errors);
  return r.ir;
}
