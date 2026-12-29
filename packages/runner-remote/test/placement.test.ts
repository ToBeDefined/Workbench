import { describe, expect, it } from 'vitest';
import { placeRunner, PlacementRequirementSchema, type PlaceableRunner } from '../src/placement/policy.js';
import { RunnerRegistry } from '../src/placement/registry.js';
import { normalizeGitProjectKey } from '../src/placement/project-key.js';

function runner(partial: Partial<PlaceableRunner> & { runnerId: string }): PlaceableRunner {
  return {
    status: 'online',
    ...partial,
    activeSlots: partial.activeSlots ?? 0,
    maxConcurrentJobs: partial.maxConcurrentJobs ?? 2,
    labels: { os: 'linux', platforms: ['android'], tags: [], capabilities: {}, projectKeys: [], ...partial.labels },
  };
}

describe('placement policy, registry generation guard and project key normalization', () => {
  it('returns queued (never local Linux fallback) when darwin/iOS required and remote Mac is full', () => {
    const localLinux = runner({
      runnerId: 'local-linux',
      labels: { os: 'linux', platforms: ['android'], tags: [], projectKeys: [] },
    });
    const remoteMacFull = runner({
      runnerId: 'remote-mac',
      activeSlots: 2,
      maxConcurrentJobs: 2,
      labels: { os: 'darwin', platforms: ['ios', 'android'], capabilities: { simctl: true }, tags: [] },
    });

    const d1 = placeRunner({
      requirement: { os: 'darwin', platforms: ['ios'], allowLocalFallback: false, preferLocal: true },
      runners: [localLinux, remoteMacFull],
      localRunnerId: 'local-linux',
    });
    expect(d1.decision).toBe('queued');

    // Even if caller explicitly passes allowLocalFallback: false default omitted, never silently falls back to non-matching local OS.
    const d2 = placeRunner({
      requirement: { os: 'darwin', platforms: ['ios'] },
      runners: [localLinux, remoteMacFull],
      localRunnerId: 'local-linux',
    });
    expect(d2.decision).toBe('queued');
    expect(PlacementRequirementSchema.parse({}).allowLocalFallback).toBe(false);

    // Free the remote Mac -> assigns remote Mac.
    remoteMacFull.activeSlots = 1;
    const d3 = placeRunner({
      requirement: { os: 'darwin', platforms: ['ios'] },
      runners: [localLinux, remoteMacFull],
      localRunnerId: 'local-linux',
    });
    expect(d3).toMatchObject({ decision: 'assigned', runnerId: 'remote-mac' });
  });

  it('normalizes scp/ssh/https URLs to credential-free host/path project keys and rejects file://', () => {
    const k1 = normalizeGitProjectKey('git@gitlab.example.com:group/sub/repo.git');
    const k2 = normalizeGitProjectKey('https://oauth2:secret@gitlab.example.com/group/sub/repo.git');
    expect(k1).toBe('gitlab.example.com/group/sub/repo');
    expect(k2).toBe('gitlab.example.com/group/sub/repo');
    expect(k2).not.toContain('secret');
    expect(normalizeGitProjectKey('ssh://git@GitLab.Example.com:22/group/sub/repo.git/')).toBe('gitlab.example.com/group/sub/repo');
    expect(normalizeGitProjectKey('ssh://git@gitlab.example.com:2222/group/repo.git')).toBe('gitlab.example.com:2222/group/repo');
    expect(normalizeGitProjectKey('file:///Users/tbd/Git/local-repo')).toBeNull();
    expect(normalizeGitProjectKey(null)).toBeNull();
    expect(normalizeGitProjectKey('')).toBeNull();
  });

  it('ignores late heartbeats from an older runnerGeneration', () => {
    let now = 1000;
    const reg = new RunnerRegistry({ now: () => now });
    const first = reg.upsertHeartbeat('principal-A', {
      runnerGeneration: 5,
      activeSlots: 0,
      labels: { os: 'darwin', platforms: ['ios'], tags: ['m3'] },
    });
    expect(first.applied).toBe(true);

    now = 2000;
    const stale = reg.upsertHeartbeat('principal-A', {
      runnerGeneration: 3,
      activeSlots: 4,
      labels: { os: 'linux', platforms: [], tags: ['old'] },
    });
    expect(stale.applied).toBe(false);
    expect(stale.reason).toBe('stale_generation');

    const current = reg.get('principal-A')!;
    expect(current.runnerGeneration).toBe(5);
    expect(current.labels.os).toBe('darwin');
    expect(current.activeSlots).toBe(0);

    reg.expireStaleRunners(now + 100_000, 30_000);
    expect(reg.get('principal-A')!.status).toBe('offline');
  });

  it('filters quarantined, draining, reconciling and offline runners before scoring', () => {
    const rs = [
      runner({ runnerId: 'r-quar', status: 'quarantined', labels: { os: 'darwin', platforms: ['ios'], tags: [] } }),
      runner({ runnerId: 'r-drain', status: 'draining', labels: { os: 'darwin', platforms: ['ios'], tags: [] } }),
      runner({ runnerId: 'r-rec', status: 'reconciling', labels: { os: 'darwin', platforms: ['ios'], tags: [] } }),
      runner({ runnerId: 'r-off', status: 'offline', labels: { os: 'darwin', platforms: ['ios'], tags: [] } }),
    ];
    const d = placeRunner({
      requirement: { os: 'darwin', platforms: ['ios'] },
      runners: rs,
    });
    expect(d.decision).toBe('queued');

    rs[1].status = 'online';
    const d2 = placeRunner({ requirement: { os: 'darwin', platforms: ['ios'] }, runners: rs });
    expect(d2).toMatchObject({ decision: 'assigned', runnerId: 'r-drain' });
  });

  it('scores projectKey affinity +20 and preferLocal +15 and capability/tag requirements on dual-platform pool', () => {
    const macA = runner({
      runnerId: 'mac-a',
      labels: { os: 'darwin', platforms: ['ios', 'android'], capabilities: { simctl: true, gradle: true }, tags: ['m3'], projectKeys: ['gitlab.example.com/g/r'] },
      activeSlots: 0,
      maxConcurrentJobs: 4,
    });
    const macB = runner({
      runnerId: 'mac-b',
      labels: { os: 'darwin', platforms: ['ios'], capabilities: { simctl: true }, tags: ['m3'], projectKeys: [] },
      activeSlots: 0,
      maxConcurrentJobs: 4,
    });
    const d = placeRunner({
      requirement: {
        os: 'darwin', platforms: ['ios', 'android'], requiredCapabilities: ['simctl'], requiredTags: ['m3'],
        projectKey: 'gitlab.example.com/g/r', preferLocal: true,
      },
      runners: [macB, macA],
      localRunnerId: 'mac-a',
    });
    expect(d.decision).toBe('assigned');
    if (d.decision === 'assigned') {
      expect(d.runnerId).toBe('mac-a');
      expect(d.score).toBeGreaterThanOrEqual(35);
      expect(d.reasons.join(' ')).toContain('project_cache_affinity');
    }
  });
});
