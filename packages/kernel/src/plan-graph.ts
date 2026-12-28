import { z } from 'zod';
import {
  canTransitionWorkUnitStatus,
  WorkUnitSchema,
  WorkUnitSpecSchema,
  WorkUnitStatusSchema,
  type WorkUnit,
  type WorkUnitSpec,
} from '@wb/contracts/plan';

export const DEFAULT_PLAN_HOTSPOT_FILES: readonly string[] = Object.freeze([
  '*.pbxproj',
  'Package.resolved',
  'Podfile.lock',
  'package.json',
  'pnpm-lock.yaml',
]);

export type PlanPatchOp =
  | { type: 'add_unit'; unit: Record<string, unknown> }
  | { type: 'remove_unit'; unitId: string }
  | { type: 'set_deps'; unitId: string; dependsOn: string[] }
  | { type: 'set_status'; unitId: string; status: string; outcome?: string };

export const PlanPatchOpSchema: z.ZodType<PlanPatchOp> = z.discriminatedUnion('type', [
  z.object({ type: z.literal('add_unit'), unit: z.record(z.string(), z.unknown()) }).strict(),
  z.object({ type: z.literal('remove_unit'), unitId: z.string().min(1) }).strict(),
  z.object({ type: z.literal('set_deps'), unitId: z.string().min(1), dependsOn: z.array(z.string().min(1)).min(1) }).strict(),
  z
    .object({
      type: z.literal('set_status'),
      unitId: z.string().min(1),
      status: WorkUnitStatusSchema,
      outcome: z.string().max(2000).optional(),
    })
    .strict(),
]) as z.ZodType<PlanPatchOp>;

function normalizeHint(raw: string): string {
  let p = raw.trim().replace(/\\/g, '/');
  while (p.startsWith('./')) p = p.slice(2);
  p = p.replace(/\/{2,}/g, '/');
  while (p.length > 1 && p.endsWith('/')) p = p.slice(0, -1);
  return p;
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function globToRegex(pattern: string): RegExp {
  const norm = normalizeHint(pattern);
  let out = '^';
  for (let i = 0; i < norm.length; i++) {
    const ch = norm[i]!;
    if (ch === '*') {
      if (norm[i + 1] === '*') {
        out += '.*';
        i += 1;
      } else {
        out += '[^/]*';
      }
    } else {
      out += escapeRegExp(ch);
    }
  }
  out += '$';
  return new RegExp(out);
}

export function matchesPathPattern(pattern: string, target: string): boolean {
  const re = globToRegex(pattern);
  const normTarget = normalizeHint(target);
  if (re.test(normTarget)) return true;
  const base = normTarget.split('/').pop() ?? normTarget;
  return re.test(base);
}

function basePrefixOf(pattern: string): string {
  const star = pattern.indexOf('*');
  const raw = star === -1 ? pattern : pattern.slice(0, star);
  const norm = normalizeHint(raw);
  if (norm.endsWith('/')) return norm.slice(0, -1);
  // If pattern had no slash and is a file name, base dir prefix is ''
  if (!norm.includes('/')) return '';
  return norm.slice(0, norm.lastIndexOf('/'));
}

function plainPrefixesOverlap(a: string, b: string): boolean {
  return a === b || a.startsWith(`${b}/`) || b.startsWith(`${a}/`);
}

export function writeHintsOverlap(hintA: string, hintB: string): boolean {
  const a = normalizeHint(hintA);
  const b = normalizeHint(hintB);
  if (!a || !b) return false;
  if (a.includes('*') || b.includes('*')) {
    if (matchesPathPattern(a, b.replace(/\*/g, 'x')) || matchesPathPattern(b, a.replace(/\*/g, 'x'))) return true;
    const pa = basePrefixOf(a);
    const pb = basePrefixOf(b);
    if (pa && pb) return plainPrefixesOverlap(pa, pb);
    return false;
  }
  return plainPrefixesOverlap(a, b);
}

function unitsConflict(a: WorkUnit, b: WorkUnit, hotspots: readonly string[]): boolean {
  const ha = a.spec.filesHint.map(normalizeHint).filter(Boolean);
  const hb = b.spec.filesHint.map(normalizeHint).filter(Boolean);
  if (ha.length === 0 || hb.length === 0) return false;
  for (const x of ha) {
    for (const y of hb) {
      if (writeHintsOverlap(x, y)) return true;
    }
  }
  // Both touch the same hotspot file pattern -> conflict even if patterns differ textually
  for (const h of hotspots) {
    const aHits = ha.some((x) => matchesPathPattern(h, x) || matchesPathPattern(x, h.replace(/\*/g, 'x')));
    const bHits = hb.some((x) => matchesPathPattern(h, x) || matchesPathPattern(x, h.replace(/\*/g, 'x')));
    if (aHits && bHits) return true;
  }
  return false;
}

function transitiveDependsOn(units: readonly WorkUnit[], unitId: string, targetDepId: string): boolean {
  const byId = new Map(units.map((u) => [u.id, u]));
  const visited = new Set<string>();
  const stack: string[] = [unitId];
  while (stack.length > 0) {
    const cur = stack.pop()!;
    const u = byId.get(cur);
    if (!u) continue;
    for (const dep of u.dependsOn) {
      if (dep === targetDepId) return true;
      if (!visited.has(dep)) {
        visited.add(dep);
        stack.push(dep);
      }
    }
  }
  return false;
}

export function applyWritePathAutoSerialization(
  units: readonly WorkUnit[],
  now: number,
  hotspotFiles: readonly string[] = DEFAULT_PLAN_HOTSPOT_FILES,
): { units: WorkUnit[]; autoSerialized: Array<[string, string]> } {
  const sorted = [...units].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  const work: WorkUnit[] = sorted.map((u) => ({
    ...u,
    dependsOn: [...u.dependsOn],
    spec: { ...u.spec, dependsOn: [...u.spec.dependsOn], filesHint: [...u.spec.filesHint] },
    updatedAt: now,
  }));

  const autoSerialized: Array<[string, string]> = [];
  for (let i = 0; i < work.length; i++) {
    for (let j = i + 1; j < work.length; j++) {
      const a = work[i]!;
      const b = work[j]!;
      if (!unitsConflict(a, b, hotspotFiles)) continue;
      // a.id < b.id (sorted). Adding edge a -> b (b.dependsOn a) creates a cycle iff a transitively depends on b.
      if (transitiveDependsOn(work, a.id, b.id)) continue;
      if (transitiveDependsOn(work, b.id, a.id)) continue;
      b.dependsOn = [...b.dependsOn, a.id].sort();
      b.spec = { ...b.spec, dependsOn: [...b.dependsOn] };
      autoSerialized.push([a.id, b.id]);
    }
  }
  return { units: work, autoSerialized };
}

function missingDependencyRefs(units: readonly WorkUnit[]): string[] {
  const ids = new Set(units.map((u) => u.id));
  const missing: string[] = [];
  for (const u of units) {
    for (const d of u.dependsOn) {
      if (!ids.has(d)) missing.push(`${u.id}->${d}`);
    }
  }
  return missing.sort();
}

export type BuildUnitsResult = { ok: true; units: WorkUnit[] } | { ok: false; reason: string };

export function buildWorkUnitsFromSpecs(taskId: string, rawUnits: unknown, now: number): BuildUnitsResult {
  if (!Array.isArray(rawUnits) || rawUnits.length === 0) {
    return { ok: false, reason: 'plan units must be a non-empty array' };
  }
  if (rawUnits.length > 64) {
    return { ok: false, reason: 'plan units count exceeds maximum 64 per plan' };
  }
  const seen = new Set<string>();
  const out: WorkUnit[] = [];
  for (const item of rawUnits) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) {
      return { ok: false, reason: 'each plan unit must be an object' };
    }
    const raw = item as Record<string, unknown>;
    const id = raw.id;
    if (typeof id !== 'string' || !/^[A-Za-z0-9_-]{1,64}$/.test(id)) {
      return { ok: false, reason: `invalid unit id ${JSON.stringify(id)} (must match [A-Za-z0-9_-]{1,64})` };
    }
    if (seen.has(id)) return { ok: false, reason: `duplicate unit id '${id}'` };
    seen.add(id);
    const specFields: Record<string, unknown> = { ...raw };
    delete specFields.id;
    delete specFields.status;
    delete specFields.parentId;
    const specParsed = WorkUnitSpecSchema.safeParse(specFields);
    if (!specParsed.success) {
      return { ok: false, reason: `unit '${id}' spec invalid: ${specParsed.error.issues.slice(0, 3).map((i) => `${i.path.join('.')}: ${i.message}`).join('; ')}` };
    }
    const spec: WorkUnitSpec = specParsed.data;
    const wu: WorkUnit = WorkUnitSchema.parse({
      id,
      taskId,
      title: spec.title,
      kind: spec.kind,
      status: 'pending',
      dependsOn: [...spec.dependsOn],
      generation: 1,
      spec: { ...spec, dependsOn: [...spec.dependsOn] },
      createdAt: now,
      updatedAt: now,
    });
    out.push(wu);
  }
  const missing = missingDependencyRefs(out);
  if (missing.length > 0) return { ok: false, reason: `plan units reference missing dependsOn: ${missing.join(', ')}` };
  return { ok: true, units: out };
}

export function applyPlanPatchOps(taskId: string, units: readonly WorkUnit[], rawOps: unknown, now: number): BuildUnitsResult {
  const opsParsed = z.array(PlanPatchOpSchema).min(1).max(64).safeParse(rawOps);
  if (!opsParsed.success) {
    return { ok: false, reason: `invalid plan patch ops: ${opsParsed.error.issues.slice(0, 3).map((i) => i.message).join('; ')}` };
  }
  let work: WorkUnit[] = units.map((u) => ({
    ...u,
    dependsOn: [...u.dependsOn],
    spec: { ...u.spec, dependsOn: [...u.spec.dependsOn], filesHint: [...u.spec.filesHint] },
  }));

  for (const op of opsParsed.data) {
    if (op.type === 'add_unit') {
      const built = buildWorkUnitsFromSpecs(taskId, [op.unit], now);
      if (!built.ok) return { ok: false, reason: built.reason };
      const wu = built.units[0]!;
      if (work.some((u) => u.id === wu.id)) return { ok: false, reason: `add_unit id '${wu.id}' already exists` };
      work.push(wu);
    } else if (op.type === 'remove_unit') {
      const target = work.find((u) => u.id === op.unitId);
      if (!target) return { ok: false, reason: `remove_unit target '${op.unitId}' not found` };
      if (target.status === 'running' || target.status === 'succeeded') {
        return { ok: false, reason: `cannot remove unit '${op.unitId}' in status '${target.status}'` };
      }
      work = work
        .filter((u) => u.id !== op.unitId)
        .map((u) => {
          const nextDeps = u.dependsOn.filter((d) => d !== op.unitId);
          return nextDeps.length === u.dependsOn.length
            ? u
            : { ...u, dependsOn: nextDeps, spec: { ...u.spec, dependsOn: [...nextDeps] }, updatedAt: now };
        });
    } else if (op.type === 'set_deps') {
      const idx = work.findIndex((u) => u.id === op.unitId);
      if (idx === -1) return { ok: false, reason: `set_deps target '${op.unitId}' not found` };
      if (op.dependsOn.includes(op.unitId)) return { ok: false, reason: `unit '${op.unitId}' cannot depend on itself` };
      const prev = work[idx]!;
      work[idx] = { ...prev, dependsOn: [...op.dependsOn], spec: { ...prev.spec, dependsOn: [...op.dependsOn] }, updatedAt: now };
    } else if (op.type === 'set_status') {
      const idx = work.findIndex((u) => u.id === op.unitId);
      if (idx === -1) return { ok: false, reason: `set_status target '${op.unitId}' not found` };
      const prev = work[idx]!;
      const nextStatus = op.status as WorkUnit['status'];
      if (!canTransitionWorkUnitStatus(prev.status, nextStatus)) {
        return { ok: false, reason: `illegal work unit status transition ${prev.status} -> ${nextStatus} for '${op.unitId}'` };
      }
      const next: WorkUnit = {
        ...prev,
        status: nextStatus,
        ...(op.outcome !== undefined ? { outcome: op.outcome } : {}),
        updatedAt: now,
      };
      work[idx] = WorkUnitSchema.parse(next);
    }
  }

  if (work.length === 0) return { ok: false, reason: 'plan must keep at least one unit' };
  const ids = new Set(work.map((u) => u.id));
  if (ids.size !== work.length) return { ok: false, reason: 'duplicate unit ids after patch' };
  const missing = missingDependencyRefs(work);
  if (missing.length > 0) return { ok: false, reason: `plan units reference missing dependsOn: ${missing.join(', ')}` };
  return { ok: true, units: work.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)) };
}
