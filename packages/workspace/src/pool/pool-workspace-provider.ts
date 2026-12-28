import type { DatabaseSync } from 'node:sqlite';
import type { PoolSlotBaseline, PoolSelector, PoolCleanupPolicy } from '@wb/contracts/pool';
import type { WorkspaceSnapshot } from '@wb/contracts/workspace';
import { computeWorkspaceSnapshot } from '../multi/composite-tree.js';
import type { WorkspaceSetBaselineSummary, WorkspaceSetHandle } from '../multi/worktree-adapter.js';
import type { PoolCasLike } from './slot-snapshot-backup.js';
import type { LeaseCoordinator } from './lease-coordinator.js';
import type { DirectoryPoolBroker, PoolBrokerOptions } from './directory-pool-broker.js';

export interface PoolWorkspaceRepoEntry {
  id: string;
  repoId: string;
  relPath: string;
  originalRoot: string;
  isolatedDir: string;
  mode: 'pool';
  baseSha: string;
  branchName: string | null;
  baselineTreeHash: string;
  currentTreeHash: string | null;
  hasChanges: boolean;
}

export interface PoolSlotWorkspaceSetInit {
  workspaceSetId?: string;
  slotId: string;
  leaseId: string;
  fencingToken: number;
  taskId: string;
  runnerId: string;
  projectKey: string;
  canonicalPath: string;
  topology?: string;
  baseline: PoolSlotBaseline;
  repos: PoolWorkspaceRepoEntry[];
  createdAt: number;
  db?: DatabaseSync;
}

/**
 * PoolSlotWorkspaceSet exposes slot root as workspaceRoot, BoundRepo mode='pool', originalRoot/isolatedDir
 * pointing at real repo paths inside the slot, and computeSnapshot() via M0-WSM-03 computeWorkspaceSnapshot.
 */
export class PoolSlotWorkspaceSet implements WorkspaceSetHandle {
  readonly id: string;
  readonly workspaceSetId: string;
  readonly taskId: string;
  readonly runnerId: string;
  readonly rootDir: string;
  readonly workspaceRoot: string;
  readonly cwd: string;
  readonly topology: string;
  readonly isolationPolicy = 'directory-pool';
  readonly projectKey: string;
  readonly mode = 'pool' as const;
  readonly strategy = 'directory-pool' as const;
  readonly baseline: WorkspaceSetBaselineSummary & { slotBaseline: PoolSlotBaseline };
  readonly repos: PoolWorkspaceRepoEntry[];
  readonly createdAt: number;
  releasedAt: number | null = null;

  readonly slotId: string;
  readonly leaseId: string;
  readonly fencingToken: number;
  readonly env: Record<string, string>;
  readonly slotBaseline: PoolSlotBaseline;

  private readonly db?: DatabaseSync;
  private readonly handleForSnapshot: WorkspaceSetHandle;

  constructor(init: PoolSlotWorkspaceSetInit) {
    const wsId = init.workspaceSetId ?? `ws_pool_${init.slotId}_${init.createdAt}`;
    this.id = wsId;
    this.workspaceSetId = wsId;
    this.taskId = init.taskId;
    this.runnerId = init.runnerId;
    this.rootDir = init.canonicalPath;
    this.workspaceRoot = init.canonicalPath;
    this.cwd = init.canonicalPath;
    this.topology = init.topology ?? (init.repos.length > 1 ? 'multi-git' : 'single-git');
    this.projectKey = init.projectKey;
    this.createdAt = init.createdAt;
    this.slotId = init.slotId;
    this.leaseId = init.leaseId;
    this.fencingToken = init.fencingToken;
    this.slotBaseline = init.baseline;
    this.env = {
      WB_POOL_SLOT_ID: init.slotId,
      WB_POOL_FENCING_TOKEN: String(init.fencingToken),
      WB_POOL_LEASE_ID: init.leaseId,
    };
    this.repos = init.repos;
    this.baseline = {
      capturedAt: init.baseline.capturedAt,
      perRepo: Object.fromEntries(
        init.repos.map((r) => [
          r.repoId,
          {
            headSha: r.baseSha,
            patchBytes: 0,
            trackedPatchApplied: true,
            copiedUntrackedFiles: [],
            skippedFiles: [],
            warnings: [],
          },
        ]),
      ),
      slotBaseline: init.baseline,
    };
    if (init.db) this.db = init.db;

    this.handleForSnapshot = {
      id: this.id,
      workspaceSetId: this.workspaceSetId,
      taskId: this.taskId,
      runnerId: this.runnerId,
      rootDir: this.rootDir,
      topology: this.topology,
      isolationPolicy: this.isolationPolicy,
      projectKey: this.projectKey,
      baseline: this.baseline,
      repos: this.repos,
      createdAt: this.createdAt,
      releasedAt: this.releasedAt,
    };
  }

  get handle(): WorkspaceSetHandle {
    return this.handleForSnapshot;
  }

  toWorkspaceSetHandle(): WorkspaceSetHandle {
    return this.handleForSnapshot;
  }

  async computeSnapshot(): Promise<WorkspaceSnapshot> {
    this.handleForSnapshot.releasedAt = this.releasedAt;
    const snap = await computeWorkspaceSnapshot(this.handleForSnapshot, this.db ? { db: this.db } : {});
    for (const r of this.repos) {
      const th = snap.perRepo[r.repoId];
      if (th) {
        r.currentTreeHash = th;
        r.hasChanges = th !== r.baselineTreeHash;
      }
    }
    return snap;
  }
}

export interface PoolProviderAcquireInput {
  taskId: string;
  runnerId: string;
  projectKey: string;
  selector?: PoolSelector | Record<string, unknown>;
  cleanupPolicy?: PoolCleanupPolicy;
  maxWaitMs?: number;
}

export interface PoolProviderDeps {
  db: DatabaseSync;
  cas: PoolCasLike;
  leaseCoordinator?: LeaseCoordinator;
  broker?: DirectoryPoolBroker;
  stateDir?: string;
  now?: () => number;
  brokerOptions?: Partial<PoolBrokerOptions>;
}

/**
 * Factory for routing/workflow strategy='directory-pool'. Lazily constructs DirectoryPoolBroker only when needed
 * (avoids runtime module cycles and lets callers inject an existing configured broker).
 */
export function createPoolProvider(deps: PoolProviderDeps) {
  let brokerRef: DirectoryPoolBroker | undefined = deps.broker;
  const getBroker = async (): Promise<DirectoryPoolBroker> => {
    if (brokerRef) return brokerRef;
    const mod = await import('./directory-pool-broker.js');
    const stateDir = deps.stateDir ?? (await import('node:os')).tmpdir();
    brokerRef = new mod.DirectoryPoolBroker(deps.db, deps.cas, deps.leaseCoordinator, {
      stateDir,
      ...(deps.now !== undefined ? { now: deps.now } : {}),
      ...deps.brokerOptions,
    });
    return brokerRef;
  };

  return {
    strategy: 'directory-pool' as const,
    isolationPolicy: 'directory-pool' as const,
    mode: 'pool' as const,
    async getBroker(): Promise<DirectoryPoolBroker> {
      return getBroker();
    },
    async acquire(input: PoolProviderAcquireInput) {
      const b = await getBroker();
      const res = await b.acquireForTask({
        taskId: input.taskId,
        runnerId: input.runnerId,
        projectKey: input.projectKey,
        ...(input.selector !== undefined ? { selector: input.selector as PoolSelector } : {}),
        ...(input.cleanupPolicy !== undefined ? { cleanupPolicy: input.cleanupPolicy } : {}),
        ...(input.maxWaitMs !== undefined ? { maxWaitMs: input.maxWaitMs } : {}),
      });
      return res;
    },
    async acquireWorkspace(input: PoolProviderAcquireInput) {
      const res = await this.acquire(input);
      return res.workspaceSet;
    },
    async release(leaseIdOrHandle: string | { leaseId: string; fencingToken?: number }, opts?: { fencingToken?: number; cleanupPolicy?: PoolCleanupPolicy }) {
      const b = await getBroker();
      if (typeof leaseIdOrHandle === 'string') return b.releaseSlot(leaseIdOrHandle, opts);
      return b.releaseSlot(leaseIdOrHandle, opts);
    },
  };
}
