import { z } from 'zod';

export const PlacementRequirementSchema = z.object({
  os: z.enum(['darwin', 'linux', 'any']).optional(),
  platforms: z.array(z.enum(['ios', 'android'])).optional(),
  requiredTags: z.array(z.string().min(1)).optional(),
  requiredCapabilities: z.array(z.string().min(1)).optional(),
  projectKey: z.string().optional(),
  preferLocal: z.boolean().optional(),
  allowLocalFallback: z.boolean().optional().default(false),
  minFreeSlots: z.number().int().nonnegative().optional(),
});

export type PlacementRequirementInput = z.input<typeof PlacementRequirementSchema>;
export type PlacementRequirement = z.output<typeof PlacementRequirementSchema>;

export interface RunnerLabels {
  os?: string;
  arch?: string;
  platforms?: string[];
  capabilities?: Record<string, unknown>;
  tags?: string[];
  maxConcurrentJobs?: number;
  projectKeys?: string[];
  [key: string]: unknown;
}

export interface PlaceableRunner {
  runnerId: string;
  principalId?: string;
  status: string;
  labels: RunnerLabels;
  capabilities?: Record<string, unknown>;
  activeSlots: number;
  maxConcurrentJobs?: number;
  projectKeys?: string[];
  runnerGeneration?: number;
}

export type PlacementDecision =
  | { decision: 'assigned'; runnerId: string; score: number; reasons: string[] }
  | { decision: 'queued'; reason: string; missingRequirements: string[] }
  | { decision: 'rejected'; reason: string };

export function parsePlacementRequirement(input: PlacementRequirementInput | Record<string, unknown>): PlacementRequirement {
  return PlacementRequirementSchema.parse(input);
}

function freeSlotsOf(r: PlaceableRunner): { free: number; maxJobs: number } {
  const maxJobs = Number(r.maxConcurrentJobs ?? r.labels?.maxConcurrentJobs ?? 1);
  const active = Number(r.activeSlots ?? 0);
  return { free: maxJobs - active, maxJobs };
}

function capabilitiesOf(r: PlaceableRunner): Record<string, unknown> {
  return (r.labels?.capabilities ?? r.capabilities ?? {}) as Record<string, unknown>;
}

export function placeRunner(input: {
  requirement: PlacementRequirementInput | PlacementRequirement | Record<string, unknown>;
  runners: readonly PlaceableRunner[] | { listRunners(): PlaceableRunner[] } | Map<string, PlaceableRunner>;
  localRunnerId?: string | undefined;
  now?: number | undefined;
}): PlacementDecision {
  const parsed = PlacementRequirementSchema.safeParse(input.requirement);
  if (!parsed.success) {
    return { decision: 'rejected', reason: 'invalid_placement_requirement' };
  }
  const req = parsed.data;
  // Hard guarantee: allowLocalFallback defaults to false; localRunnerId is only ever considered via the normal pool.
  void input.now;

  const runners: PlaceableRunner[] = Array.isArray(input.runners)
    ? [...input.runners]
    : input.runners instanceof Map
      ? Array.from(input.runners.values())
      : typeof (input.runners as { listRunners?: unknown }).listRunners === 'function'
        ? (input.runners as { listRunners(): PlaceableRunner[] }).listRunners()
        : [];

  const missing = new Set<string>();
  const candidates: Array<{ runner: PlaceableRunner; score: number; reasons: string[] }> = [];
  const minFree = req.minFreeSlots ?? 1;

  for (const runner of runners) {
    if (runner.status !== 'online') {
      missing.add(`runner_status_online:${runner.status}`);
      continue;
    }

    const labels = runner.labels ?? {};
    if (req.os && req.os !== 'any' && labels.os !== req.os) {
      missing.add(`os:${req.os} (have ${labels.os ?? 'unknown'})`);
      continue;
    }

    const rPlatforms = labels.platforms ?? [];
    for (const p of req.platforms ?? []) {
      if (!rPlatforms.includes(p)) missing.add(`platform:${p}`);
    }
    if ((req.platforms ?? []).some((p) => !rPlatforms.includes(p))) continue;

    const rTags = labels.tags ?? [];
    for (const t of req.requiredTags ?? []) {
      if (!rTags.includes(t)) missing.add(`tag:${t}`);
    }
    if ((req.requiredTags ?? []).some((t) => !rTags.includes(t))) continue;

    const rCaps = capabilitiesOf(runner);
    const capMiss = (req.requiredCapabilities ?? []).filter((c) => {
      if (rCaps[c] === true) return false;
      if (c === 'ios' || c === 'android') return rPlatforms.includes(c);
      return false;
    });
    for (const c of capMiss) missing.add(`capability:${c}`);
    if (capMiss.length > 0) continue;

    const { free, maxJobs } = freeSlotsOf(runner);
    if (maxJobs <= 0 || free < minFree || runner.activeSlots >= maxJobs) {
      missing.add(`capacity:free_slots>=${minFree}`);
      continue;
    }

    let score = 0;
    const reasons: string[] = [`os_ok:${labels.os ?? 'any'}`, `free_slots:${free}`];
    const rProjectKeys = runner.projectKeys ?? labels.projectKeys ?? [];
    if (req.projectKey && rProjectKeys.includes(req.projectKey)) {
      score += 20;
      reasons.push('project_cache_affinity:+20');
    }
    if (req.preferLocal === true && input.localRunnerId && (runner.runnerId === input.localRunnerId || runner.principalId === input.localRunnerId)) {
      score += 15;
      reasons.push('prefer_local_registered_match:+15');
    }
    score += free * 2;
    score -= Math.max(0, Number(runner.activeSlots ?? 0));
    reasons.push(`free_slots_weight:+${free * 2}`);

    candidates.push({ runner, score, reasons });
  }

  if (candidates.length === 0) {
    return {
      decision: 'queued',
      reason: 'no_online_runner_satisfies_requirements',
      missingRequirements: Array.from(missing).sort(),
    };
  }

  candidates.sort((a, b) => (b.score !== a.score ? b.score - a.score : a.runner.runnerId.localeCompare(b.runner.runnerId)));
  const best = candidates[0];
  return { decision: 'assigned', runnerId: best.runner.runnerId, score: best.score, reasons: best.reasons };
}
