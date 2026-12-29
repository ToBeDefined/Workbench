import { WorkflowIRSchema } from '@wb/contracts/workflow-ir';
import type { WorkflowIR, WorkflowNode, WorkflowEdge } from '@wb/contracts/workflow-ir';

export interface ValidationError {
  code: string;
  path: string;
  message: string;
}

export interface ValidationReport {
  ok: boolean;
  errors: ValidationError[];
}

export interface ValidateWorkflowIROptions {
  knownOutcomes?: Iterable<string>;
  integrationIds?: Iterable<string>;
}

interface ScopeInput {
  id?: string | undefined;
  entryNodeId?: string | undefined;
  nodes: WorkflowNode[];
  edges: WorkflowEdge[];
  outcomes?: string[] | undefined;
  limits?: { maxFanOutItems?: number | undefined } | undefined;
  pathPrefix: string;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function buildAdjacency(scope: ScopeInput, nodeById: Map<string, WorkflowNode>): Map<string, Set<string>> {
  const adj = new Map<string, Set<string>>();
  for (const n of scope.nodes) adj.set(n.id, new Set());
  const link = (from: string, to: string) => {
    if (!adj.has(from)) adj.set(from, new Set());
    adj.get(from)!.add(to);
  };
  for (const e of scope.edges) {
    if (nodeById.has(e.from) && nodeById.has(e.to)) link(e.from, e.to);
  }
  for (const n of scope.nodes) {
    for (const dep of n.dependsOn ?? []) {
      if (nodeById.has(dep)) link(dep, n.id);
    }
    for (const nx of n.next ?? []) {
      if (nodeById.has(nx)) link(n.id, nx);
    }
  }
  return adj;
}

function findCyclicSccs(adj: Map<string, Set<string>>): string[][] {
  let index = 0;
  const indices = new Map<string, number>();
  const low = new Map<string, number>();
  const onStack = new Set<string>();
  const stack: string[] = [];
  const out: string[][] = [];

  for (const start of adj.keys()) {
    if (indices.has(start)) continue;
    const callStack: Array<{ node: string; neighbors: Iterator<string> }> = [{ node: start, neighbors: adj.get(start)!.values() }];
    indices.set(start, index);
    low.set(start, index);
    index += 1;
    stack.push(start);
    onStack.add(start);

    while (callStack.length > 0) {
      const frame = callStack[callStack.length - 1];
      const step = frame.neighbors.next();
      if (!step.done) {
        const next = step.value;
        if (!indices.has(next)) {
          indices.set(next, index);
          low.set(next, index);
          index += 1;
          stack.push(next);
          onStack.add(next);
          callStack.push({ node: next, neighbors: adj.get(next)!.values() });
        } else if (onStack.has(next)) {
          low.set(frame.node, Math.min(low.get(frame.node)!, indices.get(next)!));
        }
      } else {
        callStack.pop();
        if (callStack.length > 0) {
          const parent = callStack[callStack.length - 1].node;
          low.set(parent, Math.min(low.get(parent)!, low.get(frame.node)!));
        }
        if (low.get(frame.node) === indices.get(frame.node)) {
          const scc: string[] = [];
          let w = '';
          do {
            w = stack.pop()!;
            onStack.delete(w);
            scc.push(w);
          } while (w !== frame.node);
          const selfLoop = scc.length === 1 && (adj.get(scc[0])?.has(scc[0]) ?? false);
          if (scc.length > 1 || selfLoop) out.push(scc);
        }
      }
    }
  }
  return out;
}

function extractSubgraphFragments(ir: WorkflowIR): Map<string, ScopeInput> {
  const out = new Map<string, ScopeInput>();
  if (!ir.subgraphs || !isRecord(ir.subgraphs)) return out;
  for (const [key, raw] of Object.entries(ir.subgraphs)) {
    if (!isRecord(raw) || !Array.isArray(raw.nodes)) continue;
    const nodes: WorkflowNode[] = [];
    let ok = true;
    for (const n of raw.nodes) {
      if (!isRecord(n) || typeof n.id !== 'string' || typeof n.kind !== 'string') { ok = false; break; }
      nodes.push(n as unknown as WorkflowNode);
    }
    if (!ok) continue;
    const edges: WorkflowEdge[] = [];
    if (Array.isArray(raw.edges)) {
      for (const e of raw.edges) {
        if (isRecord(e) && typeof e.from === 'string' && typeof e.to === 'string' && typeof e.on === 'string') edges.push(e as unknown as WorkflowEdge);
      }
    }
    out.set(key, {
      id: typeof raw.id === 'string' ? raw.id : key,
      entryNodeId: typeof raw.entryNodeId === 'string' ? raw.entryNodeId : undefined,
      nodes,
      edges,
      outcomes: Array.isArray(raw.outcomes) ? (raw.outcomes.filter((x): x is string => typeof x === 'string')) : undefined,
      pathPrefix: `subgraphs.${key}`,
    });
  }
  return out;
}

function subgraphRefsInScope(scope: ScopeInput): Array<{ from: string; target: string; path: string }> {
  const refs: Array<{ from: string; target: string; path: string }> = [];
  scope.nodes.forEach((n, i) => {
    if (n.kind === 'subgraph') {
      const t = n.subgraphId ?? n.workflowId ?? n.ref;
      if (t) refs.push({ from: scope.pathPrefix || '$', target: t, path: `${scope.pathPrefix}.nodes[${i}]` });
    }
    if (n.kind === 'fan_out' && n.subgraphId) {
      refs.push({ from: scope.pathPrefix || '$', target: n.subgraphId, path: `${scope.pathPrefix}.nodes[${i}].subgraphId` });
    }
  });
  return refs;
}

function validateScope(scope: ScopeInput, opts: ValidateWorkflowIROptions, namedSubgraphs: Map<string, ScopeInput>, visitedSubgraphs: Set<string>): ValidationError[] {
  const errors: ValidationError[] = [];
  const p = (rel: string) => (scope.pathPrefix ? `${scope.pathPrefix}.${rel}` : rel);
  const push = (code: string, rel: string, message: string) => errors.push({ code, path: p(rel), message });

  const nodeById = new Map<string, WorkflowNode>();
  scope.nodes.forEach((n, i) => {
    if (nodeById.has(n.id)) push('DUPLICATE_NODE_ID', `nodes[${i}].id`, `duplicate node id '${n.id}'`);
    else nodeById.set(n.id, n);
  });

  if (scope.entryNodeId !== undefined && !nodeById.has(scope.entryNodeId)) {
    push('ENTRY_NOT_FOUND', 'entryNodeId', `entryNodeId '${scope.entryNodeId}' is not an existing node`);
  }

  scope.edges.forEach((e, i) => {
    if (!nodeById.has(e.from)) push('EDGE_FROM_NOT_FOUND', `edges[${i}].from`, `edge from references missing node '${e.from}'`);
    if (!nodeById.has(e.to)) push('EDGE_TO_NOT_FOUND', `edges[${i}].to`, `edge to references missing node '${e.to}'`);
  });

  const knownOutcomes = opts.knownOutcomes ? new Set(opts.knownOutcomes) : undefined;
  const globalOutcomes = scope.outcomes && scope.outcomes.length > 0 ? new Set(scope.outcomes) : undefined;

  scope.nodes.forEach((n, i) => {
    const base = `nodes[${i}]`;
    for (const dep of n.dependsOn ?? []) {
      if (!nodeById.has(dep)) push('DEPENDS_ON_NOT_FOUND', `${base}.dependsOn`, `dependsOn references missing node '${dep}'`);
      else if (dep === n.id) push('SELF_DEPENDENCY', `${base}.dependsOn`, `node '${n.id}' cannot depend on itself`);
    }
    for (const nx of n.next ?? []) {
      if (!nodeById.has(nx)) push('NEXT_NOT_FOUND', `${base}.next`, `next references missing node '${nx}'`);
    }

    const declared = Array.isArray(n.outcomes) && n.outcomes.length > 0 ? n.outcomes : undefined;
    const outgoingEdges = scope.edges.filter((e) => e.from === n.id);
    for (const e of outgoingEdges) {
      if (e.on === '*') continue;
      if (declared) {
        if (!declared.includes(e.on)) {
          push('OUTCOME_NOT_DECLARED', `edges.from(${n.id})`, `edge on='${e.on}' is not in declared outcomes of node '${n.id}'`);
        }
      } else if (globalOutcomes && !globalOutcomes.has(e.on) && !(knownOutcomes && knownOutcomes.has(e.on))) {
        push('OUTCOME_NOT_DECLARED', `edges.from(${n.id})`, `edge on='${e.on}' is not a declared workflow outcome`);
      } else if (!declared && !globalOutcomes && knownOutcomes && knownOutcomes.size > 0 && !knownOutcomes.has(e.on)) {
        push('OUTCOME_NOT_DECLARED', `edges.from(${n.id})`, `edge on='${e.on}' is not a known outcome`);
      }
    }

    if (declared && !(n.next && n.next.length > 0)) {
      const covered = new Set(outgoingEdges.map((e) => e.on));
      if (n.onMaxLoopsExceeded) covered.add(n.onMaxLoopsExceeded);
      if (n.onTimeout) covered.add(n.onTimeout);
      const hasCatchAll = covered.has('*');
      const hasExplicitFailRoute = covered.has('fail');
      const unrouted = declared.filter((o) => !covered.has(o));
      if (!hasCatchAll && unrouted.length > 0 && !(hasExplicitFailRoute && unrouted.every((o) => o === 'fail'))) {
        push('OUTCOME_UNROUTED', `${base}.outcomes`, `node '${n.id}' has unrouted outcomes [${unrouted.join(', ')}] without '*' or explicit fail fallback`);
      }
    }

    if (n.kind === 'gate') {
      const hasTimeout = typeof n.timeoutMs === 'number' && Number.isFinite(n.timeoutMs) && n.timeoutMs > 0;
      const hasExpiry = typeof n.expiresAt === 'number' && Number.isFinite(n.expiresAt) && n.expiresAt > 0;
      if (!hasTimeout && !hasExpiry) push('TIMEOUT_POLICY_MISSING', base, `gate node '${n.id}' requires timeoutMs or expiresAt safety policy`);
    }
    if (n.kind === 'wait_event') {
      if (!(typeof n.timeoutMs === 'number' && Number.isFinite(n.timeoutMs) && n.timeoutMs > 0)) {
        push('TIMEOUT_POLICY_MISSING', `${base}.timeoutMs`, `wait_event node '${n.id}' requires a positive timeoutMs`);
      }
    }
    if (n.kind === 'sleep') {
      const hasDuration = typeof n.durationMs === 'number' && n.durationMs >= 0;
      const hasWakeAt = typeof n.wakeAt === 'number' && n.wakeAt > 0;
      if (!hasDuration && !hasWakeAt) push('SLEEP_DURATION_MISSING', base, `sleep node '${n.id}' requires durationMs or wakeAt`);
    }
    if (n.onTimeout !== undefined) {
      const hasTimeoutMs = typeof n.timeoutMs === 'number' && n.timeoutMs > 0;
      const isOutcomeLabel = (declared && declared.includes(n.onTimeout)) || outgoingEdges.some((e) => e.on === n.onTimeout);
      if (!hasTimeoutMs && n.kind !== 'gate') push('TIMEOUT_POLICY_MISSING', `${base}.timeoutMs`, `onTimeout specified without timeoutMs on '${n.id}'`);
      if (!nodeById.has(n.onTimeout) && !isOutcomeLabel && !outgoingEdges.some((e) => e.to === n.onTimeout)) {
        push('ON_TIMEOUT_UNRESOLVED', `${base}.onTimeout`, `onTimeout '${n.onTimeout}' is neither a node id nor a declared outcome of '${n.id}'`);
      }
    }

    if (n.kind === 'fan_out') {
      if (!(typeof n.maxItems === 'number' && Number.isFinite(n.maxItems) && Number.isInteger(n.maxItems) && n.maxItems > 0)) {
        push('FAN_OUT_MAX_ITEMS_MISSING', `${base}.maxItems`, `fan_out node '${n.id}' requires a finite positive integer maxItems`);
      } else if (scope.limits?.maxFanOutItems !== undefined && n.maxItems > scope.limits.maxFanOutItems) {
        push('FAN_OUT_MAX_ITEMS_EXCEEDS_LIMIT', `${base}.maxItems`, `fan_out maxItems ${n.maxItems} exceeds limits.maxFanOutItems ${scope.limits.maxFanOutItems}`);
      }
    }

    if (n.kind === 'join') {
      if (n.strategy !== 'all' && n.strategy !== 'quorum') {
        push('JOIN_STRATEGY_MISSING', `${base}.strategy`, `join node '${n.id}' requires strategy 'all' or 'quorum'`);
      }
      if (n.strategy === 'quorum' && !(typeof n.quorum === 'number' && Number.isInteger(n.quorum) && n.quorum > 0)) {
        push('JOIN_QUORUM_MISSING', `${base}.quorum`, `quorum join node '${n.id}' requires positive integer quorum`);
      }
      const hasFanOut = typeof n.fanOutId === 'string' && n.fanOutId.length > 0;
      const hasUpstream = Array.isArray(n.upstreamIds) && n.upstreamIds.length > 0;
      if (!hasFanOut && !hasUpstream) {
        push('JOIN_SOURCE_MISSING', base, `join node '${n.id}' requires fanOutId or non-empty upstreamIds`);
      }
      if (hasFanOut) {
        const target = nodeById.get(n.fanOutId!);
        if (!target) push('JOIN_FAN_OUT_NOT_FOUND', `${base}.fanOutId`, `join fanOutId '${n.fanOutId}' does not reference an existing node`);
        else if (target.kind !== 'fan_out') push('JOIN_FAN_OUT_KIND_MISMATCH', `${base}.fanOutId`, `join fanOutId '${n.fanOutId}' targets '${target.kind}', expected fan_out`);
      }
      for (const up of n.upstreamIds ?? []) {
        if (!nodeById.has(up)) push('JOIN_UPSTREAM_NOT_FOUND', `${base}.upstreamIds`, `join upstreamIds references missing node '${up}'`);
      }
    }

    if (n.kind === 'subgraph') {
      const refId = n.subgraphId ?? n.workflowId ?? n.ref;
      if (refId && scope.id && refId === scope.id) {
        push('SUBGRAPH_SELF_RECURSION', base, `subgraph node '${n.id}' references its own workflow '${refId}'`);
      }
    }
  });

  const adj = buildAdjacency(scope, nodeById);
  const sccs = findCyclicSccs(adj);
  for (const scc of sccs) {
    const members = scc.map((id) => nodeById.get(id)).filter((x): x is WorkflowNode => Boolean(x));
    const bounded = members.filter((n) => typeof n.maxLoops === 'number' && Number.isFinite(n.maxLoops) && n.maxLoops > 0);
    const label = [...scc].sort().join(' -> ');
    if (bounded.length === 0) {
      push('LOOP_LIMIT_MISSING', 'nodes', `cycle [${label}] has no node with a finite positive maxLoops bound`);
    }
    for (const n of bounded) {
      if (n.onMaxLoopsExceeded !== undefined) {
        const outgoingLabels = new Set(scope.edges.filter((e) => e.from === n.id).map((e) => e.on));
        const declared = new Set(n.outcomes ?? []);
        if (!nodeById.has(n.onMaxLoopsExceeded) && !outgoingLabels.has(n.onMaxLoopsExceeded) && !declared.has(n.onMaxLoopsExceeded)) {
          push('LOOP_EXIT_NOT_FOUND', `nodes(${n.id}).onMaxLoopsExceeded`, `onMaxLoopsExceeded '${n.onMaxLoopsExceeded}' is not a node or declared outcome`);
        }
      }
    }
  }

  for (const r of subgraphRefsInScope(scope)) {
    const targetScope = namedSubgraphs.get(r.target);
    if (!targetScope || visitedSubgraphs.has(r.target)) continue;
    visitedSubgraphs.add(r.target);
    errors.push(...validateScope(targetScope, opts, namedSubgraphs, visitedSubgraphs));
  }

  return errors;
}

function toBestEffortScope(raw: Record<string, unknown>, pathPrefix: string): ScopeInput {
  const rawNodes = Array.isArray(raw.nodes) ? raw.nodes : [];
  const nodes: WorkflowNode[] = [];
  rawNodes.forEach((item, i) => {
    if (!isRecord(item)) return;
    const id = typeof item.id === 'string' && item.id !== '' ? item.id : `__anon_${i}`;
    const kind = typeof item.kind === 'string' ? item.kind : 'job';
    nodes.push({ ...item, id, kind } as unknown as WorkflowNode);
  });
  const edges: WorkflowEdge[] = [];
  if (Array.isArray(raw.edges)) {
    for (const e of raw.edges) {
      if (isRecord(e) && typeof e.from === 'string' && typeof e.to === 'string' && typeof e.on === 'string') edges.push(e as unknown as WorkflowEdge);
    }
  }
  return {
    ...(typeof raw.id === 'string' ? { id: raw.id } : {}),
    ...(typeof raw.entryNodeId === 'string' ? { entryNodeId: raw.entryNodeId } : {}),
    nodes,
    edges,
    ...(Array.isArray(raw.outcomes) ? { outcomes: raw.outcomes.filter((x): x is string => typeof x === 'string') } : {}),
    ...(isRecord(raw.limits) && typeof raw.limits.maxFanOutItems === 'number' ? { limits: { maxFanOutItems: raw.limits.maxFanOutItems } } : {}),
    pathPrefix,
  };
}

export function validateWorkflowIR(irInput: unknown, opts: ValidateWorkflowIROptions = {}): ValidationReport {
  const parsed = WorkflowIRSchema.safeParse(irInput);
  if (!parsed.success) {
    const schemaErrors: ValidationError[] = parsed.error.issues.map((issue) => ({
      code: `SCHEMA_${issue.code.toUpperCase()}`,
      path: issue.path.length > 0 ? issue.path.join('.') : '$',
      message: issue.message,
    }));
    const semanticErrors: ValidationError[] = [];
    if (isRecord(irInput) && Array.isArray(irInput.nodes)) {
      const rawRoot = toBestEffortScope(irInput, '');
      semanticErrors.push(...validateScope(rawRoot, opts, new Map(), new Set()));
    }
    const merged = new Map<string, ValidationError>();
    for (const e of [...semanticErrors, ...schemaErrors]) {
      const k = `${e.code}|${e.path}|${e.message}`;
      if (!merged.has(k)) merged.set(k, e);
    }
    const list = [...merged.values()];
    return { ok: false, errors: list };
  }

  const ir = parsed.data;
  const namedSubgraphs = extractSubgraphFragments(ir);
  const visited = new Set<string>();

  const rootScope: ScopeInput = {
    id: ir.id,
    entryNodeId: ir.entryNodeId,
    nodes: ir.nodes,
    edges: ir.edges,
    outcomes: ir.outcomes,
    limits: { maxFanOutItems: ir.limits.maxFanOutItems },
    pathPrefix: '',
  };

  const errors = validateScope(rootScope, opts, namedSubgraphs, visited);

  // Global subgraph call-graph cycle detection (covers mutual recursion A -> B -> A).
  const graph = new Map<string, Set<string>>();
  graph.set('$root', new Set());
  for (const r of subgraphRefsInScope(rootScope)) {
    if (namedSubgraphs.has(r.target)) graph.get('$root')!.add(r.target);
  }
  for (const [key, scope] of namedSubgraphs) {
    graph.set(key, new Set());
    for (const r of subgraphRefsInScope(scope)) {
      if (namedSubgraphs.has(r.target)) graph.get(key)!.add(r.target);
    }
  }
  for (const scc of findCyclicSccs(graph)) {
    errors.push({
      code: 'SUBGRAPH_RECURSION_CYCLE',
      path: `subgraphs(${[...scc].sort().join('->')})`,
      message: `recursive subgraph call cycle among: ${[...scc].sort().join(', ')}`,
    });
  }

  const dedup = new Map<string, ValidationError>();
  for (const e of errors) {
    const k = `${e.code}|${e.path}|${e.message}`;
    if (!dedup.has(k)) dedup.set(k, e);
  }
  const finalErrors = [...dedup.values()];
  return { ok: finalErrors.length === 0, errors: finalErrors };
}
