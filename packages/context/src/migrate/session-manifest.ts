import { z } from 'zod';

/**
 * omp 19.x session storage rules (verified read-only against local omp 19.8.16 binary strings, no model invocation):
 * - Default session files live under `~/.omp/agent/sessions/<cwd-slug>/<file>.jsonl`, where `/work/pi` maps to `--work-pi--`
 *   (see `deriveOmpSessionSlug`).
 * - `--session-dir <dir>` overrides session storage and lookup directory.
 * - Resume supports `--resume <sessionId>` (looks up current cwd directory first, then other projects) or `--session <path>`
 *   (explicit session file path via sessionPath / sessionFile), and `--session-id` is mutually exclusive with `--resume`/`--continue`.
 * Migration placement rule: on the target runner, place the unpacked session JSONL under the target runner's dedicated
 * state/session directory and pass its absolute file path (`resumeSessionFile` / `resumeSessionPath`) together with the
 * target `cwd`; do not rely on source-cwd-slug directory lookup when cwd changes across machines.
 */

export const SessionBundleFileEntrySchema = z.object({
  relPath: z.string().min(1),
  sha256: z.string().length(64),
  sizeBytes: z.number().int().nonnegative(),
}).strict();

export const SessionPathMappingSchema = z.object({
  from: z.string().min(1),
  to: z.string().min(1),
}).strict();

export const SessionBundleManifestSchema = z.object({
  schemaVersion: z.literal(1),
  harnessKind: z.literal('omp'),
  sourceSessionId: z.string().min(1),
  sourceCwd: z.string().min(1),
  cwdRelativeToWorkspace: z.boolean().optional(),
  sourceWorkspaceTreeHash: z.string().optional(),
  files: z.array(SessionBundleFileEntrySchema),
  ompVersion: z.string().optional(),
  packedAt: z.number().int().nonnegative(),
  sourceLeaseReleased: z.boolean(),
  migrationNonce: z.string().min(8),
  truncatedTail: z.boolean().optional(),
  pathMappings: z.array(SessionPathMappingSchema).optional(),
}).strict();

export type SessionBundleFileEntry = z.infer<typeof SessionBundleFileEntrySchema>;
export type SessionPathMapping = z.infer<typeof SessionPathMappingSchema>;
export type SessionBundleManifest = z.infer<typeof SessionBundleManifestSchema>;

export function deriveOmpSessionSlug(cwd: string): string {
  const core = cwd.replace(/[^A-Za-z0-9._-]+/g, '-').replace(/^-+|-+$/g, '');
  return `--${core}--`;
}

export function mapStructuredCwdPrefix(value: string, mappings: readonly SessionPathMapping[]): string {
  let out = value;
  for (const m of mappings) {
    const from = m.from.replace(/\/+$/, '');
    const to = m.to.replace(/\/+$/, '');
    if (!from) continue;
    if (out === from) {
      out = to;
      break;
    }
    if (out.startsWith(from + '/')) {
      out = to + out.slice(from.length);
      break;
    }
  }
  return out;
}

/**
 * Rewrites ONLY structured `cwd` fields on session record objects (top-level and nested `session`/`meta` objects),
 * never touching free-form message text, tool input strings or code content.
 */
export function remapRecordCwdFields(entry: unknown, mappings?: readonly SessionPathMapping[]): unknown {
  if (!mappings || mappings.length === 0) return entry;
  if (!entry || typeof entry !== 'object' || Array.isArray(entry)) return entry;

  const obj = { ...(entry as Record<string, unknown>) };
  if (typeof obj.cwd === 'string') obj.cwd = mapStructuredCwdPrefix(obj.cwd, mappings);

  for (const nestKey of ['session', 'meta', 'metadata']) {
    const nested = obj[nestKey];
    if (nested && typeof nested === 'object' && !Array.isArray(nested) && typeof (nested as Record<string, unknown>).cwd === 'string') {
      obj[nestKey] = {
        ...(nested as Record<string, unknown>),
        cwd: mapStructuredCwdPrefix(String((nested as Record<string, unknown>).cwd), mappings),
      };
    }
  }
  return obj;
}
