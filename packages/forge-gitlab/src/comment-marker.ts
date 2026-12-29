import { createHash } from 'node:crypto';

export const COMMENT_MARKER_KIND = 'wb-report';
export const COMMENT_MARKER_VERSION = 'v1';

export interface CommentMarkerInput {
  projectId: string | number;
  mrIid: number;
  logicalKey: string;
  body?: string | undefined;
  contentHash?: string | undefined;
}

export interface CommentMarkerData {
  kind: string;
  version: string;
  projectId: string;
  mrIid: number;
  logicalKey: string;
  hash: string;
  raw: string;
}

export function hashReportContent(content: string): string {
  return createHash('sha256').update(content, 'utf8').digest('hex').slice(0, 16);
}

export function buildCommentMarker(input: CommentMarkerInput): string {
  const hash = input.contentHash ?? (input.body !== undefined ? hashReportContent(input.body) : '');
  const fields = [
    `${COMMENT_MARKER_KIND}:${COMMENT_MARKER_VERSION}`,
    `project=${encodeURIComponent(String(input.projectId))}`,
    `iid=${encodeURIComponent(String(input.mrIid))}`,
    `key=${encodeURIComponent(input.logicalKey)}`,
  ];
  if (hash) fields.push(`hash=${encodeURIComponent(hash)}`);
  return `<!-- ${fields.join(' ')} -->`;
}

export function parseCommentMarkers(text: string): CommentMarkerData[] {
  if (!text) return [];
  const out: CommentMarkerData[] = [];
  const re = /<!--\s*wb-report:v1\s+([^>]+?)\s*-->/g;
  for (const m of text.matchAll(re)) {
    const raw = m[0];
    const body = m[1];
    const parts = body.split(/\s+/);
    const kv: Record<string, string> = {};
    for (const p of parts) {
      const eq = p.indexOf('=');
      if (eq > 0) {
        const k = p.slice(0, eq);
        try {
          kv[k] = decodeURIComponent(p.slice(eq + 1));
        } catch {
          kv[k] = p.slice(eq + 1);
        }
      }
    }
    if (!kv.key) continue;
    out.push({
      kind: COMMENT_MARKER_KIND,
      version: COMMENT_MARKER_VERSION,
      projectId: kv.project ?? '',
      mrIid: Number(kv.iid ?? 0),
      logicalKey: kv.key,
      hash: kv.hash ?? '',
      raw,
    });
  }
  return out;
}

export function parseCommentMarker(text: string): CommentMarkerData | null {
  return parseCommentMarkers(text)[0] ?? null;
}

export function hasCommentMarkerFor(text: string, match: { logicalKey: string; projectId?: string | number | undefined; mrIid?: number | undefined }): boolean {
  const markers = parseCommentMarkers(text);
  return markers.some((m) => {
    if (m.logicalKey !== match.logicalKey) return false;
    if (match.mrIid !== undefined && m.mrIid !== 0 && m.mrIid !== match.mrIid) return false;
    if (match.projectId !== undefined && m.projectId !== '' && m.projectId !== String(match.projectId)) return false;
    return true;
  });
}

export function composeReportBodyWithMarker(body: string, marker: CommentMarkerInput): string {
  const markerLine = buildCommentMarker({ ...marker, body });
  const withoutExisting = stripCommentMarkers(body).trim();
  return `${markerLine}\n\n${withoutExisting}\n`;
}

export function stripCommentMarkers(text: string): string {
  return text.replace(/<!--\s*wb-report:v1\s+[^>]+?\s*-->/g, '').replace(/^\s*\n/, '');
}
