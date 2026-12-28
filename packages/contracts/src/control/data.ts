import { z } from 'zod';
import { LOCAL_CONTROL_SCOPE } from '../policy.js';
import type { ControlMethodSpec } from './core.js';

const PassthroughResponse = z.object({}).passthrough();

export const dataStatusSpec: ControlMethodSpec = {
  name: 'data.status',
  request: z.object({}).strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'query',
};

export const dataSweepSpec: ControlMethodSpec = {
  name: 'data.sweep',
  request: z.object({ dryRun: z.boolean().optional() }).strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const dataArchiveSpec: ControlMethodSpec = {
  name: 'data.archive',
  request: z.object({ olderThanMs: z.number().int().nonnegative().optional() }).strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const dataBackupSpec: ControlMethodSpec = {
  name: 'data.backup',
  request: z.object({}).strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const dataVerifyRestoreSpec: ControlMethodSpec = {
  name: 'data.verifyRestore',
  request: z
    .object({
      snapshotDir: z.string().min(1),
      targetDir: z.string().min(1),
      verifyArtifactHashes: z.enum(['all', 'size', 'sample']).optional(),
    })
    .strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const dataPurgeSpec: ControlMethodSpec = {
  name: 'data.purge',
  request: z.object({ taskId: z.string().min(1), confirm: z.literal(true) }).strict(),
  response: PassthroughResponse,
  requiredScope: LOCAL_CONTROL_SCOPE,
  kind: 'command',
};

export const dataControlSpecs: Record<string, ControlMethodSpec> = Object.freeze({
  [dataStatusSpec.name]: dataStatusSpec,
  [dataSweepSpec.name]: dataSweepSpec,
  [dataArchiveSpec.name]: dataArchiveSpec,
  [dataBackupSpec.name]: dataBackupSpec,
  [dataVerifyRestoreSpec.name]: dataVerifyRestoreSpec,
  [dataPurgeSpec.name]: dataPurgeSpec,
});
