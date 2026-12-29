import { z } from 'zod';
import { LOCAL_CONTROL_SCOPE, LOCAL_READ_SCOPE } from '../policy.js';
import type { ControlMethodSpec } from './core.js';

const PassthroughResponse = z.object({}).passthrough();

export const poolListSpec: ControlMethodSpec = {
  name: 'pool.list',
  request: z
    .object({
      poolId: z.string().min(1).optional(),
      poolIds: z.array(z.string().min(1)).optional(),
      all: z.boolean().optional(),
      includeAdmissionPending: z.boolean().optional(),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const poolImportSpec: ControlMethodSpec = {
  name: 'pool.import',
  request: z
    .object({
      dir: z.string().min(1),
      ownership: z.enum(['dedicated', 'borrowed']),
      name: z.string().min(1).optional(),
      poolId: z.string().min(1).optional(),
      projectKey: z.string().min(1).optional(),
      slotDirs: z.array(z.string().min(1)).optional(),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const poolAdmitSpec: ControlMethodSpec = {
  name: 'pool.admit',
  request: z
    .object({
      slotId: z.string().min(1),
      confirmDirtyBaseline: z.boolean().optional(),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const poolDisableSpec: ControlMethodSpec = {
  name: 'pool.disable',
  request: z
    .object({
      slotId: z.string().min(1),
      reason: z.string().optional(),
      quarantine: z.boolean().optional(),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const poolDrainSpec: ControlMethodSpec = {
  name: 'pool.drain',
  request: z
    .object({
      slotId: z.string().min(1),
      drainAfterRelease: z.boolean().optional(),
      undrain: z.boolean().optional(),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const poolReconcileSpec: ControlMethodSpec = {
  name: 'pool.reconcile',
  request: z
    .object({
      slotId: z.string().min(1),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const poolInspectSpec: ControlMethodSpec = {
  name: 'pool.inspect',
  request: z
    .object({
      slotId: z.string().min(1),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_READ_SCOPE,
  kind: 'query',
};

export const poolControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [poolListSpec.name]: poolListSpec,
  [poolImportSpec.name]: poolImportSpec,
  [poolAdmitSpec.name]: poolAdmitSpec,
  [poolDisableSpec.name]: poolDisableSpec,
  [poolDrainSpec.name]: poolDrainSpec,
  [poolReconcileSpec.name]: poolReconcileSpec,
  [poolInspectSpec.name]: poolInspectSpec,
});
