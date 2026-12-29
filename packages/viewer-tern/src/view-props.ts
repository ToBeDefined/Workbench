export const DEFAULT_MAX_INLINE_BYTES = 256 * 1024;
export const MAX_ALLOWED_INLINE_BYTES = 1024 * 1024;

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: false });

export function utf8ByteLength(text: string): number {
  return encoder.encode(text).length;
}

export function truncateUtf8ToBytes(text: string, maxBytes: number): { text: string; bytes: number; truncated: boolean } {
  const encoded = encoder.encode(text);
  if (maxBytes <= 0) return { text: '', bytes: 0, truncated: encoded.length > 0 };
  if (encoded.length <= maxBytes) return { text, bytes: encoded.length, truncated: false };
  const slice = encoded.subarray(0, maxBytes);
  let decoded = decoder.decode(slice);
  if (decoded.endsWith('�')) decoded = decoded.slice(0, -1);
  const bytes = encoder.encode(decoded).length;
  return { text: decoded, bytes, truncated: true };
}

export type TernNativeLeafKind = 'code' | 'diff' | 'markdown';

export interface TernNativeLeaf {
  kind: TernNativeLeafKind;
  text: string;
  lang?: string;
  truncated?: boolean;
  truncatedNote?: string;
  loadToken?: string;
  nextCursor?: string;
  totalBytes?: number;
  inlineBytes?: number;
}

export interface TernViewAction {
  intent: string;
  action: string;
  label?: string | undefined;
  confirm?: boolean | undefined;
  autoOpen?: boolean | undefined;
  params: Record<string, string | number | boolean>;
  findingId?: string | undefined;
  itemId?: string | undefined;
  artifactId?: string | undefined;
}

export interface TernViewNode {
  id: string;
  key: string;
  type: string;
  tag: string;
  props: Record<string, string | number | boolean>;
  children: TernViewNode[];
  text?: string | undefined;
  tone?: string | undefined;
  badge?: string | undefined;
  nativeToken?: string | undefined;
  embed?: { kind: 'native'; token: string } | undefined;
  action?: TernViewAction | undefined;
  actions?: TernViewAction[] | undefined;
  findingId?: string | undefined;
  discussionId?: string | undefined;
  rowId?: string | undefined;
  itemId?: string | undefined;
  nodeId?: string | undefined;
  filePath?: string | undefined;
  oldPath?: string | undefined;
  lang?: string | undefined;
  nextCursor?: string | undefined;
  truncated?: boolean | undefined;
  truncatedNote?: string | undefined;
  columns?: Array<{ key: string; title: string; align?: string | undefined }> | undefined;
  rows?: Array<{ id: string; cells: Record<string, { text: string; badge?: string | undefined; tone?: string | undefined }> }> | undefined;
  stats?: Array<{ label: string; value: string; tone?: string | undefined }> | undefined;
  series?: Array<{ name: string; points: number[][] }> | undefined;
  nodes?: Array<{ id: string; label: string; status: string; subtitle?: string | undefined }> | undefined;
  edges?: Array<{ from: string; to: string; label?: string | undefined }> | undefined;
  highlights?: Array<{ from: number; to: number; tone: string; note?: string | undefined }> | undefined;
  artifactId?: string | undefined;
  url?: string | undefined;
  layout?: string | undefined;
}

export function makeViewNode(
  id: string,
  type: string,
  tag: string,
  extra: Partial<TernViewNode> = {},
): TernViewNode {
  return {
    id,
    key: id,
    type,
    tag,
    props: {},
    children: [],
    ...extra,
  };
}

export function makeAction(
  intent: string,
  label: string,
  params: Record<string, string | number | boolean>,
  extra: Partial<TernViewAction> = {},
): TernViewAction {
  return { intent, action: intent, label, params, ...extra };
}

export function makeNativeEmbedNode(id: string, token: string, lang?: string): TernViewNode {
  return makeViewNode(id, 'native_embed', 'div', {
    nativeToken: token,
    embed: { kind: 'native', token },
    ...(lang !== undefined ? { lang, props: { lang } } : {}),
  });
}

export function sanitizeExternalHttpUrl(url: string): { safe: boolean; normalized: string; reason?: string } {
  try {
    const u = new URL(url);
    if (u.protocol !== 'https:' && u.protocol !== 'http:') {
      return { safe: false, normalized: '', reason: `unsupported protocol ${u.protocol}` };
    }
    return { safe: true, normalized: u.toString() };
  } catch {
    return { safe: false, normalized: '', reason: 'invalid URL' };
  }
}
