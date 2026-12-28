import { z } from 'zod';
import { errResult, okResult, resolveAuthorizedArtifactSha, utf8Len, type ContextToolDef, type ContextToolsDeps } from './capsule-tools.js';

export function buildArtifactReadTool(deps: ContextToolsDeps): ContextToolDef {
  const schema = z
    .object({
      artifactId: z.string().min(1).max(256),
      threadId: z.string().min(1).optional(),
      byteOffset: z.number().int().nonnegative().optional(),
      textOffset: z.number().int().nonnegative().optional(),
      byteBudget: z.number().int().min(256).max(65_536).default(16_384),
    })
    .strict();

  return {
    name: 'wb_artifact_read',
    description: 'Read a slice of a CAS artifact by artifactId (sha256 or linked id) with byteOffset/textOffset pagination and hard byteBudget cap.',
    inputSchema: schema,
    requiredScopes: ['context:read'],
    destructive: false,
    maxInlineBytes: 128 * 1024,
    handler: async (rawArgs, ctx) => {
      const args = rawArgs as z.infer<typeof schema>;
      if (!deps.artifactStore) {
        return errResult('UNAVAILABLE', 'artifact store is not configured for context tools');
      }
      const auth = await resolveAuthorizedArtifactSha(deps, ctx, args.artifactId, args.threadId);
      if (!auth.ok) return auth.result;

      const offset = args.byteOffset ?? args.textOffset ?? 0;
      const budget = args.byteBudget;
      const slice = deps.artifactStore.readSlice({ sha256: auth.sha256, byteOffset: offset, byteLength: budget });

      const isBinary = slice.isBinary ?? slice.binary ?? false;
      const meta = deps.db.prepare('SELECT bytes, mime_type FROM artifacts WHERE sha256 = ?').get(auth.sha256) as { bytes: number; mime_type: string } | undefined;
      const totalBytes = meta?.bytes ?? 0;

      if (isBinary) {
        let b64 = slice.base64 ?? '';
        while (utf8Len(b64) > budget && b64.length > 0) {
          b64 = b64.slice(0, Math.max(0, b64.length - 8));
        }
        const bytesRead = slice.bytesRead;
        return okResult({
          ok: true,
          artifactId: args.artifactId,
          sha256: slice.sha256,
          mimeType: slice.mimeType || meta?.mime_type || 'application/octet-stream',
          binary: true,
          byteOffset: slice.byteOffset,
          byteLength: slice.bytesRead,
          bytesRead,
          byteBudget: budget,
          base64: b64,
          nextByteOffset: slice.byteOffset + bytesRead,
          totalBytes,
          truncated: slice.truncated || (b64.length > 0 && slice.bytesRead >= budget),
        });
      }

      let text = slice.text ?? '';
      while (utf8Len(text) > budget && text.length > 0) {
        const keep = Math.max(0, Math.floor(text.length * (budget / utf8Len(text))) - 1);
        text = text.slice(0, keep);
      }
      // Guarantee strict UTF-8 byte budget after trimming.
      let buf = Buffer.from(text, 'utf8');
      if (buf.length > budget) {
        buf = buf.subarray(0, budget);
        text = buf.toString('utf8');
        while (utf8Len(text) > budget) text = text.slice(0, -1);
      }
      const returnedBytes = utf8Len(text);
      return okResult({
        ok: true,
        artifactId: args.artifactId,
        sha256: slice.sha256,
        mimeType: slice.mimeType || meta?.mime_type || 'text/plain',
        binary: false,
        byteOffset: slice.byteOffset,
        text,
        returnedBytes,
        bytesRead: slice.bytesRead,
        byteBudget: budget,
        nextByteOffset: slice.byteOffset + slice.bytesRead,
        totalBytes,
        truncated: slice.truncated || slice.byteOffset + slice.bytesRead < totalBytes,
      });
    },
  };
}
