import {
  buildContextGetTool,
  buildDelegateTool,
  type ContextToolDef,
  type ContextToolsDeps,
  type ToolRegistryLike,
} from './capsule-tools.js';
import { buildEventQueryTool } from './event-tools.js';
import { buildArtifactReadTool } from './artifact-tools.js';
import { buildPlanProposeTool } from './plan-tools.js';
import { buildDecisionRecordTool, buildHypothesisNoteTool } from './decision-tools.js';
import { buildEvidenceQueryTool } from './evidence-tools.js';
import { buildOutcomeReportTool } from './outcome-tools.js';

export const CONTEXT_TOOL_NAMES = [
  'wb_context_get',
  'wb_event_query',
  'wb_artifact_read',
  'wb_plan_propose',
  'wb_decision_record',
  'wb_hypothesis_note',
  'wb_evidence_query',
  'wb_outcome_report',
] as const;

export function shouldRegisterDelegateTool(deps: ContextToolsDeps): boolean {
  if (deps.coordinator === true || deps.coordinatorScope === true) return true;
  if (Array.isArray(deps.coordinatorScope) && deps.coordinatorScope.includes('context:delegate')) return true;
  if (deps.callerScope) {
    const s = [...deps.callerScope.scopes, ...(deps.callerScope.grants ?? [])];
    return s.includes('context:delegate') || s.includes('scope:coordinator');
  }
  return false;
}

export function registerContextTools(registry: ToolRegistryLike, deps: ContextToolsDeps): string[] {
  const tools: ContextToolDef[] = [
    buildContextGetTool(deps),
    buildEventQueryTool(deps),
    buildArtifactReadTool(deps),
    buildPlanProposeTool(deps),
    buildDecisionRecordTool(deps),
    buildHypothesisNoteTool(deps),
    buildEvidenceQueryTool(deps),
    buildOutcomeReportTool(deps),
  ];
  if (shouldRegisterDelegateTool(deps)) {
    tools.push(buildDelegateTool(deps));
  }
  const names: string[] = [];
  for (const def of tools) {
    registry.register(def);
    names.push(def.name);
  }
  return names;
}
